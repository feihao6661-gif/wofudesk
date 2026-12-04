//! Studio account (OAuth 2.0 / OpenID Connect) for WofuDesk.
//!
//! Command line (the GUI will call the same functions):
//!   WofuDesk --wofu-login        sign in through the browser
//!   WofuDesk --wofu-whoami       show the signed-in account
//!   WofuDesk --wofu-models       list models the admin opened
//!   WofuDesk --wofu-ai <text>    ask the first model (streamed)
//!   WofuDesk --wofu-usage        this account's usage through WofuDesk
//!   WofuDesk --wofu-logout       revoke and forget the login
use hbb_common::config::Config as HbbConfig;
use serde_json::json;
use std::io::Write;
use wofu_auth::{Client, Config, Error};

/// Public client id registered in Studio ("应用授权"). Set at build time
/// with WOFU_OAUTH_CLIENT_ID, or at run time with the same variable.
pub const BUILT_IN_CLIENT_ID: &str = match option_env!("WOFU_OAUTH_CLIENT_ID") {
    Some(s) => s,
    None => "wofudesk",
};

pub fn client() -> wofu_auth::Result<Client> {
    let id = std::env::var("WOFU_OAUTH_CLIENT_ID").unwrap_or_else(|_| BUILT_IN_CLIENT_ID.to_string());
    let mut cfg = Config::new(id, HbbConfig::path("wofu_account.json"));
    // Test hook: a local mock issuer only. The production issuer is fixed.
    if let Ok(i) = std::env::var("WOFU_OAUTH_TEST_ISSUER") {
        if i.starts_with("http://127.0.0.1:") {
            cfg.issuer = i;
        }
    }
    Client::new(cfg)
}

pub fn is_cli(arg: &str) -> bool {
    arg.starts_with("--wofu-")
}

/// Runs a `--wofu-*` command and returns the process exit code.
pub fn cli(args: &[String]) -> i32 {
    match run(args) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("错误：{e}");
            1
        }
    }
}

fn run(args: &[String]) -> wofu_auth::Result<()> {
    let c = client()?;
    let text = args[1..].join(" ");
    match args[0].as_str() {
        "--wofu-login" => {
            println!("正在打开浏览器登录小助手账号……");
            let a = c.login(&|u| {
                println!("如果浏览器没有自动打开，请访问：\n{u}");
                wofu_auth::open_browser(u)
            })?;
            println!("登录成功：{}", a.display_name());
        }
        "--wofu-whoami" => match c.account() {
            Some(a) => println!("{}（{}）", a.display_name(), a.scope),
            None => println!("未登录"),
        },
        "--wofu-models" => println!("{}", c.models()?.join("\n")),
        "--wofu-ai" => {
            if text.trim().is_empty() {
                return Err(Error::Invalid("用法：--wofu-ai <问题>".into()));
            }
            let model = c.models()?.into_iter().next().ok_or_else(|| Error::Invalid("管理员没有开放可用模型".into()))?;
            c.chat_stream(&json!({"model": model, "messages": [{"role": "user", "content": text}]}), &mut |d| {
                print!("{d}");
                std::io::stdout().flush().ok();
            })?;
            println!();
        }
        "--wofu-usage" => println!("{}", c.usage()?),
        "--wofu-logout" => {
            c.logout()?;
            println!("已退出并撤销授权");
        }
        other => return Err(Error::Invalid(format!("未知命令 {other}"))),
    }
    Ok(())
}
