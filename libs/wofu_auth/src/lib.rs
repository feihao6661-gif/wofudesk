//! Studio account login and model API access for WofuDesk.
//!
//! Implements the subset of OAuth 2.0 / OpenID Connect the Studio issuer
//! supports, for a *public* desktop client:
//!
//! * discovery (`/.well-known/openid-configuration`), issuer must match exactly;
//! * authorization code flow with S256 PKCE, `state` and `nonce`, opened in
//!   the system browser and received on a fixed loopback redirect
//!   (`http://127.0.0.1:<port>/<path>`);
//! * callback checks: `state`, then `iss` (RFC 9207), then `code` / `error`;
//! * code exchange (form POST, `client_id` in the body, no secret);
//! * ID token verification: RS256 signature against the JWKS, `iss`, `aud`,
//!   `exp`, `nonce`;
//! * refresh with rotation, serialized across processes with a lock file, and
//!   never replaying a refresh token whose result is unknown (a replay would
//!   revoke the whole token chain);
//! * revocation, userinfo, `/v1/models`, `/v1/chat/completions` (plain and
//!   streaming), `/oauth/usage`.
//!
//! Tokens are stored in one JSON file (mode 0600 on Unix) chosen by the caller.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fmt, fs,
    io::{self, BufRead, BufReader, Read, Write},
    net::{IpAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::Mutex,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub const DEFAULT_ISSUER: &str = "https://studio-next.edu.bar";
pub const DEFAULT_REDIRECT_PORT: u16 = 21190;
pub const DEFAULT_REDIRECT_PATH: &str = "/oauth/callback";
pub const DEFAULT_SCOPE: &str = "openid profile models:read models:invoke usage:read offline_access";

/// Refresh the access token when it has less than this many seconds left.
const EXPIRY_MARGIN: u64 = 60;
/// Allowed clock skew when checking ID token times.
const CLOCK_SKEW: u64 = 120;

// ------------------------------------------------------------ errors

#[derive(Debug, Clone, PartialEq)]
pub enum Error {
    /// The request certainly did not reach the server (connect failure); safe to retry.
    Network(String),
    /// The request may have been processed; it must not be replayed blindly.
    Uncertain(String),
    /// The server answered with an OAuth / API error.
    Server { status: u16, error: String, description: String },
    /// The user declined the authorization.
    Denied(String),
    RateLimited { retry_after: Option<u64> },
    /// Protocol or verification failure (bad state, issuer, signature ...).
    Invalid(String),
    /// No usable login; the user has to sign in (again).
    NotLoggedIn(String),
    Timeout,
    Io(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Network(m) => write!(f, "网络不通：{m}"),
            Error::Uncertain(m) => write!(f, "请求结果未知（可能已被服务器处理）：{m}"),
            Error::Server { status, error, description } => {
                write!(f, "服务器返回 {status} {error}")?;
                if !description.is_empty() {
                    write!(f, "：{description}")?;
                }
                Ok(())
            }
            Error::Denied(m) => write!(f, "已拒绝授权{}", if m.is_empty() { String::new() } else { format!("：{m}") }),
            Error::RateLimited { retry_after: Some(s) } => write!(f, "请求太频繁，请 {s} 秒后再试"),
            Error::RateLimited { retry_after: None } => write!(f, "请求太频繁，请稍后再试"),
            Error::Invalid(m) => write!(f, "校验失败：{m}"),
            Error::NotLoggedIn(m) => write!(f, "未登录：{m}"),
            Error::Timeout => write!(f, "等待浏览器授权超时"),
            Error::Io(m) => write!(f, "{m}"),
        }
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

fn invalid(m: impl Into<String>) -> Error {
    Error::Invalid(m.into())
}

// ------------------------------------------------------------ config

#[derive(Clone, Debug)]
pub struct Config {
    pub issuer: String,
    pub client_id: String,
    pub redirect_port: u16,
    pub redirect_path: String,
    pub scope: String,
    /// Where tokens are kept (JSON, 0600). A `.lock` file is created next to it.
    pub store_path: PathBuf,
    pub login_timeout: Duration,
    pub user_agent: String,
}

impl Config {
    pub fn new(client_id: impl Into<String>, store_path: impl Into<PathBuf>) -> Self {
        Config {
            issuer: DEFAULT_ISSUER.into(),
            client_id: client_id.into(),
            redirect_port: DEFAULT_REDIRECT_PORT,
            redirect_path: DEFAULT_REDIRECT_PATH.into(),
            scope: DEFAULT_SCOPE.into(),
            store_path: store_path.into(),
            login_timeout: Duration::from_secs(300),
            user_agent: "WofuDesk".into(),
        }
    }

    pub fn redirect_uri(&self) -> String {
        format!("http://127.0.0.1:{}{}", self.redirect_port, self.redirect_path)
    }

    fn issuer(&self) -> &str {
        self.issuer.trim_end_matches('/')
    }
}

// ------------------------------------------------------------ discovery

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Discovery {
    pub issuer: String,
    pub authorization_endpoint: String,
    pub token_endpoint: String,
    #[serde(default)]
    pub userinfo_endpoint: Option<String>,
    #[serde(default)]
    pub jwks_uri: Option<String>,
    #[serde(default)]
    pub revocation_endpoint: Option<String>,
    #[serde(default)]
    pub code_challenge_methods_supported: Vec<String>,
    #[serde(default)]
    pub authorization_response_iss_parameter_supported: bool,
    #[serde(default)]
    pub id_token_signing_alg_values_supported: Vec<String>,
}

/// Endpoints must be HTTPS; plain HTTP is accepted only on loopback (tests).
fn check_endpoint(u: &str) -> Result<()> {
    let url = url::Url::parse(u).map_err(|e| invalid(format!("地址无效 {u}: {e}")))?;
    let loopback = match url.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        Some(url::Host::Domain(d)) => d == "localhost",
        None => false,
    };
    match url.scheme() {
        "https" => Ok(()),
        "http" if loopback => Ok(()),
        _ => Err(invalid(format!("不安全的地址（必须是 https）：{u}"))),
    }
}

impl Discovery {
    fn validate(&self, expected_issuer: &str) -> Result<()> {
        if self.issuer.trim_end_matches('/') != expected_issuer {
            return Err(invalid(format!("issuer 不一致：期望 {expected_issuer}，发现文档为 {}", self.issuer)));
        }
        for u in [Some(&self.authorization_endpoint), Some(&self.token_endpoint), self.userinfo_endpoint.as_ref(),
            self.jwks_uri.as_ref(), self.revocation_endpoint.as_ref()]
        .into_iter()
        .flatten()
        {
            check_endpoint(u)?;
        }
        if !self.code_challenge_methods_supported.is_empty()
            && !self.code_challenge_methods_supported.iter().any(|m| m == "S256")
        {
            return Err(invalid("服务器不支持 S256 PKCE"));
        }
        Ok(())
    }
}

// ------------------------------------------------------------ PKCE & randomness

pub fn random_token() -> String {
    let mut b = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut b);
    B64.encode(b) // 43 chars of [A-Za-z0-9_-]
}

#[derive(Clone, Debug)]
pub struct Pkce {
    pub verifier: String,
    pub challenge: String,
}

impl Pkce {
    pub fn new() -> Self {
        Self::from_verifier(random_token())
    }

    /// challenge = BASE64URL(SHA256(verifier)) without padding (RFC 7636 S256).
    pub fn from_verifier(verifier: String) -> Self {
        let challenge = B64.encode(Sha256::digest(verifier.as_bytes()));
        Pkce { verifier, challenge }
    }
}

impl Default for Pkce {
    fn default() -> Self {
        Self::new()
    }
}

pub fn authorize_url(d: &Discovery, cfg: &Config, state: &str, nonce: &str, pkce: &Pkce) -> Result<String> {
    let mut u = url::Url::parse(&d.authorization_endpoint).map_err(|e| invalid(e.to_string()))?;
    u.query_pairs_mut()
        .append_pair("response_type", "code")
        .append_pair("client_id", &cfg.client_id)
        .append_pair("redirect_uri", &cfg.redirect_uri())
        .append_pair("scope", &cfg.scope)
        .append_pair("state", state)
        .append_pair("nonce", nonce)
        .append_pair("code_challenge", &pkce.challenge)
        .append_pair("code_challenge_method", "S256");
    Ok(u.into())
}

// ------------------------------------------------------------ loopback redirect receiver

const PAGE_DONE: &str = "<!doctype html><meta charset=utf-8><title>WofuDesk</title>\
<body style=\"font-family:-apple-system,system-ui,sans-serif;text-align:center;padding-top:15vh;color:#1f2937\">\
<h2>已收到登录结果</h2><p>可以关闭此页面，回到 WofuDesk。</p></body>";

/// Reads one HTTP request from `s`; if it targets `path`, answers with a
/// short page and returns the query parameters.
fn handle_callback(mut s: TcpStream, path: &str) -> Option<HashMap<String, String>> {
    s.set_read_timeout(Some(Duration::from_secs(5))).ok();
    let mut line = String::new();
    {
        let mut r = BufReader::new((&s).take(16 * 1024));
        r.read_line(&mut line).ok()?;
        // drain headers
        let mut h = String::new();
        loop {
            h.clear();
            match r.read_line(&mut h) {
                Ok(0) | Err(_) => break,
                Ok(_) if h == "\r\n" || h == "\n" => break,
                Ok(_) => {}
            }
        }
    }
    let mut parts = line.split_whitespace();
    let (method, target) = (parts.next()?, parts.next()?);
    let url = url::Url::parse(&format!("http://127.0.0.1{target}")).ok();
    let hit = method == "GET" && url.as_ref().map(|u| u.path() == path).unwrap_or(false);
    let (status, body) = if hit { ("200 OK", PAGE_DONE) } else { ("404 Not Found", "not found") };
    let resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    s.write_all(resp.as_bytes()).ok();
    s.flush().ok();
    if !hit {
        return None;
    }
    Some(url?.query_pairs().into_owned().collect())
}

fn wait_callback(listener: &TcpListener, path: &str, deadline: Instant) -> Result<HashMap<String, String>> {
    listener.set_nonblocking(true).map_err(|e| Error::Io(e.to_string()))?;
    loop {
        if Instant::now() > deadline {
            return Err(Error::Timeout);
        }
        match listener.accept() {
            Ok((s, peer)) => {
                if !peer.ip().is_loopback() {
                    continue;
                }
                s.set_nonblocking(false).ok();
                if let Some(q) = handle_callback(s, path) {
                    return Ok(q);
                }
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => thread::sleep(Duration::from_millis(100)),
            Err(e) => return Err(Error::Io(e.to_string())),
        }
    }
}

/// Validates the redirect parameters in the required order: state, iss,
/// then error/code. Returns the authorization code.
pub fn check_callback(params: &HashMap<String, String>, state: &str, d: &Discovery) -> Result<String> {
    if params.get("state").map(String::as_str) != Some(state) {
        return Err(invalid("state 不匹配（可能是伪造的回调），已停止"));
    }
    match params.get("iss") {
        Some(iss) if iss.trim_end_matches('/') != d.issuer.trim_end_matches('/') => {
            return Err(invalid(format!("回调中的 iss 不一致：{iss}")))
        }
        None if d.authorization_response_iss_parameter_supported => return Err(invalid("回调缺少 iss")),
        _ => {}
    }
    if let Some(err) = params.get("error") {
        let desc = params.get("error_description").cloned().unwrap_or_default();
        if err == "access_denied" {
            return Err(Error::Denied(desc));
        }
        return Err(Error::Server { status: 0, error: err.clone(), description: desc });
    }
    params.get("code").filter(|c| !c.is_empty()).cloned().ok_or_else(|| invalid("回调缺少 code"))
}

pub fn open_browser(url: &str) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    std::process::Command::new("open").arg(url).spawn()?;
    #[cfg(windows)]
    std::process::Command::new("rundll32").args(["url.dll,FileProtocolHandler", url]).spawn()?;
    #[cfg(all(unix, not(target_os = "macos")))]
    std::process::Command::new("xdg-open").arg(url).spawn()?;
    Ok(())
}

// ------------------------------------------------------------ JWT (RS256)

fn b64d(s: &str) -> Result<Vec<u8>> {
    B64.decode(s.trim_end_matches('=')).map_err(|_| invalid("base64 解码失败"))
}

/// Verifies an ID token: RS256 signature against `jwks`, then iss / aud /
/// exp / iat / nonce. Returns the claims.
pub fn verify_id_token(jwt: &str, jwks: &Value, issuer: &str, client_id: &str, nonce: Option<&str>, now: u64) -> Result<Value> {
    let parts: Vec<&str> = jwt.split('.').collect();
    if parts.len() != 3 {
        return Err(invalid("ID Token 格式错误"));
    }
    let header: Value = serde_json::from_slice(&b64d(parts[0])?).map_err(|_| invalid("ID Token 头无效"))?;
    if header["alg"] != "RS256" {
        return Err(invalid(format!("不接受的签名算法 {}", header["alg"])));
    }
    let kid = header["kid"].as_str();
    let keys = jwks["keys"].as_array().ok_or_else(|| invalid("JWKS 无 keys"))?;
    let key = keys
        .iter()
        .find(|k| {
            k["kty"] == "RSA"
                && (kid.is_none() || k["kid"].as_str() == kid)
                && (k["use"].is_null() || k["use"] == "sig")
                && (k["alg"].is_null() || k["alg"] == "RS256")
        })
        .ok_or_else(|| invalid("JWKS 中找不到对应公钥"))?;
    let n = b64d(key["n"].as_str().unwrap_or_default())?;
    let e = b64d(key["e"].as_str().unwrap_or_default())?;
    let sig = b64d(parts[2])?;
    let signed = format!("{}.{}", parts[0], parts[1]);
    ring::signature::RsaPublicKeyComponents { n: &n, e: &e }
        .verify(&ring::signature::RSA_PKCS1_2048_8192_SHA256, signed.as_bytes(), &sig)
        .map_err(|_| invalid("ID Token 签名无效"))?;

    let c: Value = serde_json::from_slice(&b64d(parts[1])?).map_err(|_| invalid("ID Token 内容无效"))?;
    if c["iss"].as_str().map(|s| s.trim_end_matches('/')) != Some(issuer.trim_end_matches('/')) {
        return Err(invalid("ID Token iss 不一致"));
    }
    let aud_ok = match &c["aud"] {
        Value::String(a) => a == client_id,
        Value::Array(a) => {
            a.iter().any(|x| x == client_id) && (a.len() == 1 || c["azp"].as_str() == Some(client_id))
        }
        _ => false,
    };
    if !aud_ok {
        return Err(invalid("ID Token aud 不是本应用"));
    }
    let exp = c["exp"].as_u64().ok_or_else(|| invalid("ID Token 缺少 exp"))?;
    if exp + CLOCK_SKEW < now {
        return Err(invalid("ID Token 已过期"));
    }
    if let Some(iat) = c["iat"].as_u64() {
        if iat > now + CLOCK_SKEW {
            return Err(invalid("ID Token 签发时间在未来（本机时钟可能不准）"));
        }
    }
    if let Some(n) = nonce {
        if c["nonce"].as_str() != Some(n) {
            return Err(invalid("ID Token nonce 不匹配"));
        }
    }
    if c["sub"].as_str().map(str::is_empty).unwrap_or(true) {
        return Err(invalid("ID Token 缺少 sub"));
    }
    Ok(c)
}

// ------------------------------------------------------------ token store

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Account {
    pub issuer: String,
    pub client_id: String,
    pub sub: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub username: Option<String>,
    pub scope: String,
    pub access_token: String,
    pub access_expires_at: u64,
    #[serde(default)]
    pub refresh_token: Option<String>,
    pub updated_at: u64,
}

impl Account {
    pub fn display_name(&self) -> &str {
        self.name.as_deref().or(self.username.as_deref()).unwrap_or(&self.sub)
    }
    pub fn has_scope(&self, s: &str) -> bool {
        self.scope.split_whitespace().any(|x| x == s)
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn load_store(path: &Path) -> Option<Account> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

fn save_store(path: &Path, a: &Account) -> Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| Error::Io(e.to_string()))?;
    }
    let tmp = path.with_extension("tmp");
    {
        let mut o = fs::OpenOptions::new();
        o.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o600);
        }
        let mut f = o.open(&tmp).map_err(|e| Error::Io(e.to_string()))?;
        f.write_all(&serde_json::to_vec_pretty(a).unwrap()).map_err(|e| Error::Io(e.to_string()))?;
        f.sync_all().ok();
    }
    fs::rename(&tmp, path).map_err(|e| Error::Io(e.to_string()))
}

fn delete_store(path: &Path) {
    fs::remove_file(path).ok();
}

/// Cross-process lock (lock file created exclusively). Stale locks older
/// than 60s are broken. Released on drop.
struct StoreLock(PathBuf);

impl StoreLock {
    fn acquire(store: &Path) -> Result<StoreLock> {
        let p = store.with_extension("lock");
        if let Some(dir) = p.parent() {
            fs::create_dir_all(dir).ok();
        }
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            match fs::OpenOptions::new().write(true).create_new(true).open(&p) {
                Ok(mut f) => {
                    let _ = write!(f, "{}", std::process::id());
                    return Ok(StoreLock(p));
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    let stale = fs::metadata(&p)
                        .and_then(|m| m.modified())
                        .map(|t| t.elapsed().unwrap_or_default() > Duration::from_secs(60))
                        .unwrap_or(false);
                    if stale {
                        fs::remove_file(&p).ok();
                        continue;
                    }
                    if Instant::now() > deadline {
                        return Err(Error::Io("等待令牌锁超时".into()));
                    }
                    thread::sleep(Duration::from_millis(50));
                }
                Err(e) => return Err(Error::Io(e.to_string())),
            }
        }
    }
}

impl Drop for StoreLock {
    fn drop(&mut self) {
        fs::remove_file(&self.0).ok();
    }
}

// ------------------------------------------------------------ HTTP helpers

#[derive(Debug, Deserialize)]
struct TokenResponse {
    access_token: String,
    #[serde(default)]
    token_type: String,
    #[serde(default)]
    expires_in: Option<u64>,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    id_token: Option<String>,
}

fn classify(e: reqwest::Error) -> Error {
    if e.is_connect() || e.is_builder() {
        Error::Network(e.to_string())
    } else {
        Error::Uncertain(e.to_string())
    }
}

fn retry_after(r: &reqwest::blocking::Response) -> Option<u64> {
    r.headers().get("retry-after")?.to_str().ok()?.trim().parse().ok()
}

/// Maps a non-2xx response to an error.
fn error_from(r: reqwest::blocking::Response) -> Error {
    let status = r.status().as_u16();
    if status == 429 {
        return Error::RateLimited { retry_after: retry_after(&r) };
    }
    let body: Value = r.json().unwrap_or(Value::Null);
    let (error, description) = match &body["error"] {
        Value::String(s) => (s.clone(), body["error_description"].as_str().unwrap_or_default().to_string()),
        Value::Object(o) => (
            o.get("code").or(o.get("type")).and_then(Value::as_str).unwrap_or("error").to_string(),
            o.get("message").and_then(Value::as_str).unwrap_or_default().to_string(),
        ),
        _ => ("http_error".to_string(), String::new()),
    };
    Error::Server { status, error, description }
}

// ------------------------------------------------------------ client

pub struct Client {
    cfg: Config,
    http: reqwest::blocking::Client,
    disc: Mutex<Option<Discovery>>,
}

impl Client {
    pub fn new(cfg: Config) -> Result<Client> {
        check_endpoint(cfg.issuer())?;
        let http = reqwest::blocking::Client::builder()
            .user_agent(cfg.user_agent.clone())
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(120))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| Error::Io(e.to_string()))?;
        Ok(Client { cfg, http, disc: Mutex::new(None) })
    }

    pub fn config(&self) -> &Config {
        &self.cfg
    }

    fn endpoint(&self, path: &str) -> String {
        format!("{}{}", self.cfg.issuer(), path)
    }

    pub fn discovery(&self) -> Result<Discovery> {
        if let Some(d) = self.disc.lock().unwrap().clone() {
            return Ok(d);
        }
        let mut last = None;
        for p in ["/.well-known/openid-configuration", "/.well-known/oauth-authorization-server"] {
            let r = self.http.get(self.endpoint(p)).send().map_err(classify)?;
            if !r.status().is_success() {
                last = Some(error_from(r));
                continue;
            }
            let d: Discovery = r.json().map_err(|e| invalid(format!("发现文档无效：{e}")))?;
            d.validate(self.cfg.issuer())?;
            *self.disc.lock().unwrap() = Some(d.clone());
            return Ok(d);
        }
        Err(last.unwrap_or_else(|| invalid("无法获取发现文档")))
    }

    fn token_request(&self, d: &Discovery, form: &[(&str, &str)]) -> Result<TokenResponse> {
        let r = self.http.post(&d.token_endpoint).form(form).send().map_err(classify)?;
        if !r.status().is_success() {
            return Err(error_from(r));
        }
        let t: TokenResponse = r.json().map_err(|e| Error::Uncertain(format!("令牌响应无法解析：{e}")))?;
        if !t.token_type.eq_ignore_ascii_case("bearer") {
            return Err(invalid(format!("不支持的令牌类型 {}", t.token_type)));
        }
        Ok(t)
    }

    /// Current login, if any (for this issuer and client).
    pub fn account(&self) -> Option<Account> {
        load_store(&self.cfg.store_path).filter(|a| a.issuer == self.cfg.issuer() && a.client_id == self.cfg.client_id)
    }

    /// Full browser login. `open` is called with the authorization URL (use
    /// [`open_browser`]). Blocks until the redirect arrives or times out.
    pub fn login(&self, open: &dyn Fn(&str) -> io::Result<()>) -> Result<Account> {
        let d = self.discovery()?;
        let listener = TcpListener::bind((IpAddr::from([127, 0, 0, 1]), self.cfg.redirect_port))
            .map_err(|e| Error::Io(format!("无法监听 127.0.0.1:{}（端口被占用？）：{e}", self.cfg.redirect_port)))?;
        let (state, nonce, pkce) = (random_token(), random_token(), Pkce::new());
        let url = authorize_url(&d, &self.cfg, &state, &nonce, &pkce)?;
        open(&url).map_err(|e| Error::Io(format!("无法打开浏览器：{e}")))?;
        let params = wait_callback(&listener, &self.cfg.redirect_path, Instant::now() + self.cfg.login_timeout)?;
        drop(listener);
        let code = check_callback(&params, &state, &d)?;

        let redirect_uri = self.cfg.redirect_uri();
        let t = self.token_request(
            &d,
            &[
                ("grant_type", "authorization_code"),
                ("client_id", &self.cfg.client_id),
                ("code", &code),
                ("redirect_uri", &redirect_uri),
                ("code_verifier", &pkce.verifier),
            ],
        )?;
        let scope = t.scope.clone().unwrap_or_else(|| self.cfg.scope.clone());
        let claims = match &t.id_token {
            Some(idt) => {
                let jwks = self.jwks(&d)?;
                verify_id_token(idt, &jwks, &d.issuer, &self.cfg.client_id, Some(&nonce), now())?
            }
            None if scope.split_whitespace().any(|s| s == "openid") => return Err(invalid("申请了 openid 但没有返回 ID Token")),
            None => Value::Null,
        };
        let mut a = Account {
            issuer: self.cfg.issuer().to_string(),
            client_id: self.cfg.client_id.clone(),
            sub: claims["sub"].as_str().unwrap_or_default().to_string(),
            name: claims["name"].as_str().map(String::from),
            username: claims["preferred_username"].as_str().map(String::from),
            scope,
            access_expires_at: now() + t.expires_in.unwrap_or(600),
            access_token: t.access_token,
            refresh_token: t.refresh_token,
            updated_at: now(),
        };
        if a.name.is_none() && a.username.is_none() {
            // profile may come only from userinfo
            if let Ok(u) = self.userinfo_with(&d, &a.access_token) {
                if a.sub.is_empty() {
                    a.sub = u["sub"].as_str().unwrap_or_default().to_string();
                } else if u["sub"].as_str() != Some(a.sub.as_str()) {
                    return Err(invalid("userinfo 的 sub 与 ID Token 不一致"));
                }
                a.name = u["name"].as_str().map(String::from);
                a.username = u["preferred_username"].as_str().map(String::from);
            }
        }
        let _g = StoreLock::acquire(&self.cfg.store_path)?;
        save_store(&self.cfg.store_path, &a)?;
        Ok(a)
    }

    fn jwks(&self, d: &Discovery) -> Result<Value> {
        let u = d.jwks_uri.clone().unwrap_or_else(|| self.endpoint("/oauth/jwks"));
        let r = self.http.get(u).send().map_err(classify)?;
        if !r.status().is_success() {
            return Err(error_from(r));
        }
        r.json().map_err(|e| invalid(format!("JWKS 无效：{e}")))
    }

    /// A valid access token, refreshing it if needed. Refreshes are
    /// serialized across processes; whoever holds the lock re-reads the
    /// store first, so a token refreshed by another process is reused and an
    /// old refresh token is never sent twice.
    pub fn access_token(&self) -> Result<String> {
        self.access_token_inner(false)
    }

    fn access_token_inner(&self, force: bool) -> Result<String> {
        let a = self.account().ok_or_else(|| Error::NotLoggedIn("请先登录".into()))?;
        if !force && a.access_expires_at > now() + EXPIRY_MARGIN {
            return Ok(a.access_token);
        }
        let _g = StoreLock::acquire(&self.cfg.store_path)?;
        let a = self.account().ok_or_else(|| Error::NotLoggedIn("请先登录".into()))?;
        let fresh_enough = if force { a.updated_at + 5 > now() } else { a.access_expires_at > now() + EXPIRY_MARGIN };
        if fresh_enough {
            return Ok(a.access_token); // another process just refreshed
        }
        let rt = match a.refresh_token.clone() {
            Some(rt) => rt,
            None => {
                delete_store(&self.cfg.store_path);
                return Err(Error::NotLoggedIn("登录已过期，请重新登录".into()));
            }
        };
        let d = self.discovery()?;
        match self.token_request(&d, &[("grant_type", "refresh_token"), ("refresh_token", &rt), ("client_id", &self.cfg.client_id)]) {
            Ok(t) => {
                let mut n = a.clone();
                n.access_expires_at = now() + t.expires_in.unwrap_or(600);
                n.access_token = t.access_token;
                // rotation: the old refresh token is spent either way
                n.refresh_token = t.refresh_token;
                if let Some(s) = t.scope {
                    n.scope = s; // may only stay the same or shrink
                }
                n.updated_at = now();
                save_store(&self.cfg.store_path, &n)?;
                Ok(n.access_token)
            }
            Err(Error::Server { error, .. }) if error == "invalid_grant" => {
                delete_store(&self.cfg.store_path);
                Err(Error::NotLoggedIn("登录已失效（可能已被撤销），请重新登录".into()))
            }
            Err(e @ Error::Uncertain(_)) => {
                // The server may have rotated the token already; sending the
                // old one again would revoke the whole chain. Start over.
                delete_store(&self.cfg.store_path);
                Err(e)
            }
            Err(e) => Err(e), // connect failure / 5xx etc: token untouched, retry later
        }
    }

    /// Sends an authorized request; on 401 refreshes once and repeats (a
    /// 401 was not processed, so repeating is safe even for billed calls).
    fn authed(&self, build: &dyn Fn(&str) -> reqwest::blocking::RequestBuilder) -> Result<reqwest::blocking::Response> {
        let mut force = false;
        loop {
            let tok = self.access_token_inner(force)?;
            let r = build(&tok).send().map_err(classify)?;
            if r.status().as_u16() == 401 && !force {
                force = true;
                continue;
            }
            if !r.status().is_success() {
                return Err(error_from(r));
            }
            return Ok(r);
        }
    }

    fn get_json(&self, url: &str) -> Result<Value> {
        let r = self.authed(&|t| self.http.get(url).bearer_auth(t))?;
        r.json().map_err(|e| Error::Uncertain(e.to_string()))
    }

    fn userinfo_with(&self, d: &Discovery, token: &str) -> Result<Value> {
        let u = d.userinfo_endpoint.clone().unwrap_or_else(|| self.endpoint("/oauth/userinfo"));
        let r = self.http.get(u).bearer_auth(token).send().map_err(classify)?;
        if !r.status().is_success() {
            return Err(error_from(r));
        }
        r.json().map_err(|e| invalid(e.to_string()))
    }

    pub fn userinfo(&self) -> Result<Value> {
        let d = self.discovery()?;
        let u = d.userinfo_endpoint.clone().unwrap_or_else(|| self.endpoint("/oauth/userinfo"));
        self.get_json(&u)
    }

    /// Model IDs the administrator has opened (`models:read`).
    pub fn models(&self) -> Result<Vec<String>> {
        let v = self.get_json(&self.endpoint("/v1/models"))?;
        Ok(v["data"].as_array().map(|a| a.iter().filter_map(|m| m["id"].as_str().map(String::from)).collect()).unwrap_or_default())
    }

    /// OpenAI-compatible chat completion (`models:invoke`). Never retried
    /// automatically except after a 401 (billing safety).
    pub fn chat(&self, body: &Value) -> Result<Value> {
        let url = self.endpoint("/v1/chat/completions");
        let mut b = body.clone();
        b["stream"] = Value::Bool(false);
        let r = self.authed(&|t| self.http.post(&url).bearer_auth(t).json(&b))?;
        r.json().map_err(|e| Error::Uncertain(e.to_string()))
    }

    /// Streaming chat: `on_delta` gets each content fragment as it arrives.
    pub fn chat_stream(&self, body: &Value, on_delta: &mut dyn FnMut(&str)) -> Result<()> {
        let url = self.endpoint("/v1/chat/completions");
        let mut b = body.clone();
        b["stream"] = Value::Bool(true);
        let r = self.authed(&|t| self.http.post(&url).bearer_auth(t).header("accept", "text/event-stream").json(&b))?;
        for line in BufReader::new(r).lines() {
            let line = line.map_err(|e| Error::Uncertain(e.to_string()))?;
            let Some(data) = line.strip_prefix("data:") else { continue };
            let data = data.trim();
            if data == "[DONE]" {
                break;
            }
            if let Ok(v) = serde_json::from_str::<Value>(data) {
                if let Some(s) = v["choices"][0]["delta"]["content"].as_str() {
                    on_delta(s);
                }
            }
        }
        Ok(())
    }

    /// This user's usage through this application (`usage:read`).
    pub fn usage(&self) -> Result<Value> {
        self.get_json(&self.endpoint("/oauth/usage"))
    }

    /// Revokes the refresh and access tokens (best effort) and forgets the login.
    pub fn logout(&self) -> Result<()> {
        let _g = StoreLock::acquire(&self.cfg.store_path)?;
        let Some(a) = self.account() else { return Ok(()) };
        if let Ok(d) = self.discovery() {
            let u = d.revocation_endpoint.clone().unwrap_or_else(|| self.endpoint("/oauth/revoke"));
            for (tok, hint) in [(a.refresh_token.as_deref(), "refresh_token"), (Some(a.access_token.as_str()), "access_token")] {
                if let Some(tok) = tok {
                    let _ = self.http.post(&u).form(&[("token", tok), ("token_type_hint", hint), ("client_id", &self.cfg.client_id)]).send();
                }
            }
        }
        delete_store(&self.cfg.store_path);
        Ok(())
    }
}

#[cfg(test)]
mod tests;
