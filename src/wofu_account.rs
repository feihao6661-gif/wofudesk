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
    if args[0] == "--wofu-ui" {
        return ui(args);
    }
    match run(args) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("错误：{e}");
            1
        }
    }
}

// ------------------------------------------------------------ GUI protocol
//
// The Flutter UI runs `WofuDesk --wofu-ui <cmd>` as a child process and reads
// one JSON object per line from stdout:
//   {"event":"open","url":...}            login: browser opened
//   {"event":"model","model":...}         chat: model in use
//   {"event":"delta","text":...}          chat: streamed fragment
//   {"event":"done", ...result}           success (last line)
//   {"event":"error","kind":...,"message":...}
// `chat` reads {"model":optional,"messages":[...]} from stdin.
// No bridge regeneration is needed and a stuck request can be cancelled by
// killing the child.

fn emit(v: serde_json::Value) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{v}");
    let _ = out.flush();
}

fn error_kind(e: &Error) -> &'static str {
    match e {
        Error::NotLoggedIn(_) => "not_logged_in",
        Error::Denied(_) => "denied",
        Error::RateLimited { .. } => "rate_limited",
        Error::Network(_) => "network",
        Error::Timeout => "timeout",
        Error::Uncertain(_) => "uncertain",
        Error::Server { status: 404, .. } => "not_available",
        _ => "other",
    }
}

fn account_json(a: &wofu_auth::Account) -> serde_json::Value {
    json!({"logged_in": true, "name": a.display_name(), "username": a.username, "sub": a.sub, "scope": a.scope})
}

fn ui(args: &[String]) -> i32 {
    let cmd = args.get(1).map(String::as_str).unwrap_or("");
    let r = client().and_then(|c| match cmd {
        "status" => {
            let mut v = c.account().map(|a| account_json(&a)).unwrap_or_else(|| json!({"logged_in": false}));
            v["event"] = json!("done");
            emit(v);
            Ok(())
        }
        "login" => {
            let a = c.login(&|u| {
                emit(json!({"event": "open", "url": u}));
                wofu_auth::open_browser(u)
            })?;
            let mut v = account_json(&a);
            v["event"] = json!("done");
            emit(v);
            Ok(())
        }
        "logout" => c.logout().map(|_| emit(json!({"event": "done"}))),
        "models" => c.models().map(|m| emit(json!({"event": "done", "models": m}))),
        "usage" => c.usage().map(|u| emit(json!({"event": "done", "usage": u}))),
        "chat" => {
            let mut input = String::new();
            std::io::Read::read_to_string(&mut std::io::stdin(), &mut input).map_err(|e| Error::Io(e.to_string()))?;
            let req: serde_json::Value = serde_json::from_str(&input).map_err(|e| Error::Invalid(format!("请求格式错误：{e}")))?;
            let model = match req["model"].as_str().filter(|s| !s.is_empty()) {
                Some(m) => m.to_string(),
                None => c.models()?.into_iter().next().ok_or_else(|| Error::Invalid("管理员没有开放可用模型".into()))?,
            };
            emit(json!({"event": "model", "model": model}));
            c.chat_stream(&json!({"model": model, "messages": req["messages"]}), &mut |d| {
                emit(json!({"event": "delta", "text": d}))
            })?;
            emit(json!({"event": "done"}));
            Ok(())
        }
        other => Err(Error::Invalid(format!("未知命令 {other}"))),
    });
    match r {
        Ok(()) => 0,
        Err(e) => {
            emit(json!({"event": "error", "kind": error_kind(&e), "message": e.to_string()}));
            1
        }
    }
}

// ------------------------------------------------------------ human CLI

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
