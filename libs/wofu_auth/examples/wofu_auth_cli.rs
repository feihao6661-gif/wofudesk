//! Manual / end-to-end test tool for wofu_auth.
//!
//!   wofu_auth_cli [--issuer URL] [--client-id ID] [--port N] [--store FILE] [--no-browser] <command>
//!
//! commands: login | whoami | models | chat <text> | stream <text> | usage | token | logout
use serde_json::json;
use std::{env, path::PathBuf, process::exit};
use wofu_auth::*;

fn main() {
    let mut args: Vec<String> = env::args().skip(1).collect();
    let mut take = |flag: &str| -> Option<String> {
        let i = args.iter().position(|a| a == flag)?;
        let v = args.get(i + 1).cloned();
        args.drain(i..(i + 2).min(args.len()));
        v
    };
    let issuer = take("--issuer");
    let client_id = take("--client-id").or_else(|| env::var("WOFU_OAUTH_CLIENT_ID").ok()).unwrap_or_else(|| "wofudesk".into());
    let port = take("--port");
    let store = take("--store").map(PathBuf::from).unwrap_or_else(|| env::temp_dir().join("wofu_auth_cli.json"));
    let no_browser = if let Some(i) = args.iter().position(|a| a == "--no-browser") {
        args.remove(i);
        true
    } else {
        false
    };
    let mut cfg = Config::new(client_id, store);
    if let Some(i) = issuer {
        cfg.issuer = i;
    }
    if let Some(p) = port {
        cfg.redirect_port = p.parse().expect("port");
    }
    let c = Client::new(cfg).unwrap_or_else(|e| die(e));
    let cmd = args.first().cloned().unwrap_or_default();
    let text = args[1.min(args.len())..].join(" ");
    let r: Result<()> = (|| {
        match cmd.as_str() {
            "login" => {
                let open = |u: &str| -> std::io::Result<()> {
                    if no_browser {
                        // headless test: follow the authorization redirect ourselves
                        let u = u.to_string();
                        std::thread::spawn(move || {
                            let _ = reqwest::blocking::get(u);
                        });
                        Ok(())
                    } else {
                        eprintln!("在浏览器中完成授权：{u}");
                        open_browser(u)
                    }
                };
                let a = c.login(&open)?;
                println!("登录成功：{}（sub {}）scope: {}", a.display_name(), a.sub, a.scope);
            }
            "whoami" => match c.account() {
                Some(a) => println!("{}（sub {}）access 剩余 {}s", a.display_name(), a.sub, a.access_expires_at as i64 - now_secs() as i64),
                None => println!("未登录"),
            },
            "models" => println!("{}", c.models()?.join("\n")),
            "chat" => {
                let model = c.models()?.into_iter().next().ok_or(Error::Invalid("没有可用模型".into()))?;
                let v = c.chat(&json!({"model": model, "messages": [{"role": "user", "content": text}]}))?;
                println!("[{model}] {}", v["choices"][0]["message"]["content"].as_str().unwrap_or_default());
            }
            "stream" => {
                let model = c.models()?.into_iter().next().ok_or(Error::Invalid("没有可用模型".into()))?;
                print!("[{model}] ");
                c.chat_stream(&json!({"model": model, "messages": [{"role": "user", "content": text}]}), &mut |d| {
                    print!("{d}");
                    use std::io::Write;
                    std::io::stdout().flush().ok();
                })?;
                println!();
            }
            "usage" => println!("{}", c.usage()?),
            "token" => {
                let t = c.access_token()?;
                println!("access token ok ({}…)", &t[..8.min(t.len())]);
            }
            "logout" => {
                c.logout()?;
                println!("已退出并撤销授权");
            }
            _ => {
                eprintln!("commands: login | whoami | models | chat <text> | stream <text> | usage | token | logout");
                exit(2)
            }
        }
        Ok(())
    })();
    if let Err(e) = r {
        die(e)
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()
}

fn die(e: Error) -> ! {
    eprintln!("错误：{e}");
    exit(1)
}
