use super::*;
use serde_json::json;

const NOW: u64 = 1_800_000_000;

fn vectors() -> Value {
    serde_json::from_str(include_str!("testdata/jwt_vectors.json")).unwrap()
}

fn jwks(v: &Value) -> Value {
    json!({"keys": [
        {"kty": "RSA", "kid": "unrelated", "use": "enc", "n": v["n"], "e": v["e"]},
        {"kty": "RSA", "kid": "k1", "use": "sig", "alg": "RS256", "n": v["n"], "e": v["e"]}
    ]})
}

fn disc(iss_param: bool) -> Discovery {
    Discovery {
        issuer: "https://issuer.test".into(),
        authorization_endpoint: "https://issuer.test/oauth/authorize".into(),
        token_endpoint: "https://issuer.test/oauth/token".into(),
        userinfo_endpoint: None,
        jwks_uri: None,
        revocation_endpoint: None,
        code_challenge_methods_supported: vec!["S256".into()],
        authorization_response_iss_parameter_supported: iss_param,
        id_token_signing_alg_values_supported: vec![],
    }
}

#[test]
fn pkce_rfc7636_vector() {
    let p = Pkce::from_verifier("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk".into());
    assert_eq!(p.challenge, "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
}

#[test]
fn random_values_are_valid_verifiers() {
    let a = random_token();
    assert_eq!(a.len(), 43);
    assert!(a.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
    assert_ne!(a, random_token());
}

#[test]
fn authorize_url_has_everything() {
    let cfg = Config::new("wofudesk", "/tmp/x.json");
    let p = Pkce::new();
    let u = url::Url::parse(&authorize_url(&disc(true), &cfg, "S", "N", &p).unwrap()).unwrap();
    let q: HashMap<_, _> = u.query_pairs().into_owned().collect();
    assert_eq!(q["response_type"], "code");
    assert_eq!(q["client_id"], "wofudesk");
    assert_eq!(q["redirect_uri"], "http://127.0.0.1:21190/oauth/callback");
    assert_eq!(q["scope"], DEFAULT_SCOPE);
    assert_eq!(q["state"], "S");
    assert_eq!(q["nonce"], "N");
    assert_eq!(q["code_challenge"], p.challenge);
    assert_eq!(q["code_challenge_method"], "S256");
    assert!(!q.contains_key("code_verifier"));
}

#[test]
fn discovery_validation() {
    let d = disc(true);
    assert!(d.validate("https://issuer.test").is_ok());
    assert!(d.validate("https://other.test").is_err(), "issuer must match exactly");
    let mut bad = disc(true);
    bad.token_endpoint = "http://issuer.test/oauth/token".into();
    assert!(bad.validate("https://issuer.test").is_err(), "remote http endpoint");
    let mut plain = disc(true);
    plain.code_challenge_methods_supported = vec!["plain".into()];
    assert!(plain.validate("https://issuer.test").is_err(), "no S256");
    assert!(check_endpoint("http://127.0.0.1:8080/x").is_ok());
    assert!(check_endpoint("http://[::1]:8080/x").is_ok());
}

fn params(kv: &[(&str, &str)]) -> HashMap<String, String> {
    kv.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

#[test]
fn callback_checks_in_order() {
    let d = disc(true);
    let ok = params(&[("state", "S"), ("iss", "https://issuer.test"), ("code", "C")]);
    assert_eq!(check_callback(&ok, "S", &d).unwrap(), "C");
    // state first: wrong state wins even over an error response
    let forged = params(&[("state", "X"), ("iss", "https://issuer.test"), ("error", "access_denied")]);
    assert!(matches!(check_callback(&forged, "S", &d), Err(Error::Invalid(_))));
    // iss mismatch (mix-up attack)
    let mixup = params(&[("state", "S"), ("iss", "https://evil.test"), ("code", "C")]);
    assert!(matches!(check_callback(&mixup, "S", &d), Err(Error::Invalid(_))));
    // iss required when advertised
    let no_iss = params(&[("state", "S"), ("code", "C")]);
    assert!(check_callback(&no_iss, "S", &d).is_err());
    assert_eq!(check_callback(&no_iss, "S", &disc(false)).unwrap(), "C");
    // user declined
    let denied = params(&[("state", "S"), ("iss", "https://issuer.test"), ("error", "access_denied")]);
    assert!(matches!(check_callback(&denied, "S", &d), Err(Error::Denied(_))));
}

#[test]
fn id_token_valid() {
    let v = vectors();
    let c = verify_id_token(v["good"].as_str().unwrap(), &jwks(&v), "https://issuer.test", "wofudesk", Some("n-123"), NOW).unwrap();
    assert_eq!(c["sub"], "u-42");
    assert_eq!(c["name"], "Alice");
    // aud array with matching azp
    verify_id_token(v["aud_array_azp"].as_str().unwrap(), &jwks(&v), "https://issuer.test", "wofudesk", Some("n-123"), NOW).unwrap();
}

#[test]
fn id_token_rejections() {
    let v = vectors();
    let k = jwks(&v);
    let good = v["good"].as_str().unwrap();
    let chk = |jwt: &str, iss: &str, aud: &str, nonce: &str, now: u64| verify_id_token(jwt, &k, iss, aud, Some(nonce), now);
    assert!(chk(good, "https://issuer.test", "wofudesk", "wrong", NOW).is_err(), "nonce");
    assert!(chk(good, "https://issuer.test", "someone-else", "n-123", NOW).is_err(), "aud");
    assert!(chk(good, "https://evil.test", "wofudesk", "n-123", NOW).is_err(), "iss");
    assert!(chk(v["expired"].as_str().unwrap(), "https://issuer.test", "wofudesk", "n-123", NOW).is_err(), "exp");
    assert!(chk(v["hs256"].as_str().unwrap(), "https://issuer.test", "wofudesk", "n-123", NOW).is_err(), "alg");
    assert!(chk(v["other_kid"].as_str().unwrap(), "https://issuer.test", "wofudesk", "n-123", NOW).is_err(), "kid");
    assert!(chk(v["aud_array_no_azp"].as_str().unwrap(), "https://issuer.test", "wofudesk", "n-123", NOW).is_err(), "azp");
    // issued in the future (clock skew beyond tolerance)
    assert!(chk(good, "https://issuer.test", "wofudesk", "n-123", 1_600_000_000).is_err(), "iat");
    // tampered payload: swap sub but keep the signature
    let p: Vec<&str> = good.split('.').collect();
    let mut claims: Value = serde_json::from_slice(&b64d(p[1]).unwrap()).unwrap();
    claims["sub"] = json!("admin");
    let forged = format!("{}.{}.{}", p[0], B64.encode(serde_json::to_vec(&claims).unwrap()), p[2]);
    assert!(chk(&forged, "https://issuer.test", "wofudesk", "n-123", NOW).is_err(), "tampered");
    // decoding alone is not enough: unsigned token
    let none = format!("{}.{}.", B64.encode(br#"{"alg":"none"}"#), p[1]);
    assert!(chk(&none, "https://issuer.test", "wofudesk", "n-123", NOW).is_err(), "alg none");
}

#[test]
fn callback_listener_serves_only_its_path() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let h = thread::spawn(move || {
        let get = |target: &str| {
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            write!(s, "GET {target} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
            let mut r = String::new();
            s.read_to_string(&mut r).unwrap();
            r
        };
        let a = get("/favicon.ico");
        let b = get("/oauth/callback?code=abc&state=xyz&iss=https%3A%2F%2Fissuer.test");
        (a, b)
    });
    let q = wait_callback(&l, "/oauth/callback", Instant::now() + Duration::from_secs(10)).unwrap();
    let (a, b) = h.join().unwrap();
    assert!(a.starts_with("HTTP/1.1 404"));
    assert!(b.starts_with("HTTP/1.1 200") && b.contains("WofuDesk"));
    assert_eq!(q["code"], "abc");
    assert_eq!(q["iss"], "https://issuer.test");
}

#[test]
fn callback_times_out() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let r = wait_callback(&l, "/cb", Instant::now() + Duration::from_millis(300));
    assert_eq!(r, Err(Error::Timeout));
}

#[test]
fn store_roundtrip_private_and_locked() {
    let dir = std::env::temp_dir().join(format!("wofu_auth_test_{}", random_token()));
    let p = dir.join("auth.json");
    let a = Account {
        issuer: "https://issuer.test".into(),
        client_id: "wofudesk".into(),
        sub: "u".into(),
        name: None,
        username: Some("alice".into()),
        scope: DEFAULT_SCOPE.into(),
        access_token: "at".into(),
        access_expires_at: 1,
        refresh_token: Some("rt".into()),
        updated_at: 1,
    };
    save_store(&p, &a).unwrap();
    assert_eq!(load_store(&p).unwrap(), a);
    assert_eq!(a.display_name(), "alice");
    assert!(a.has_scope("models:invoke") && !a.has_scope("admin"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
    }
    // lock is exclusive and released on drop
    let g = StoreLock::acquire(&p).unwrap();
    let p2 = p.clone();
    let t0 = Instant::now();
    let h = thread::spawn(move || {
        let _g2 = StoreLock::acquire(&p2).unwrap();
        t0.elapsed()
    });
    thread::sleep(Duration::from_millis(300));
    drop(g);
    assert!(h.join().unwrap() >= Duration::from_millis(250));
    fs::remove_dir_all(dir).ok();
}
