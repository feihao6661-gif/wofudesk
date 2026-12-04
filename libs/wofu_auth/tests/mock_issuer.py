#!/usr/bin/env python3
"""Local mock of the Studio OAuth issuer, following its documented contract.

  python3 mock_issuer.py PORT CLIENT_ID REDIRECT_URI [ACCESS_TTL]

Checks enforced (each failure is logged as VIOLATION and answered with an
error, so the client test fails): S256 PKCE, exact redirect_uri, single-use
authorization codes (5 min), refresh token rotation, refresh replay revokes
the whole chain, form-encoded token requests, no client secret, Bearer auth.
RS256 ID tokens are signed with a throwaway key via the openssl CLI.
"""
import base64, hashlib, json, os, secrets, subprocess, sys, tempfile, threading, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlencode, urlparse

PORT, CLIENT_ID, REDIRECT = int(sys.argv[1]), sys.argv[2], sys.argv[3]
ACCESS_TTL = int(sys.argv[4]) if len(sys.argv) > 4 else 600
ISS = f"http://127.0.0.1:{PORT}"
KEY = os.path.join(tempfile.mkdtemp(), "k.pem")
subprocess.run(["openssl", "genrsa", "-out", KEY, "2048"], check=True, capture_output=True)
b64 = lambda b: base64.urlsafe_b64encode(b).rstrip(b"=").decode()
MOD = subprocess.check_output(["openssl", "rsa", "-in", KEY, "-noout", "-modulus"]).decode().strip().split("=")[1]
JWK = {"kty": "RSA", "kid": "mock1", "use": "sig", "alg": "RS256", "n": b64(bytes.fromhex(MOD)), "e": b64((65537).to_bytes(3, "big"))}

lock = threading.Lock()
codes, access, refresh, chains = {}, {}, {}, {}  # chain id -> alive
stats = {"refresh_ok": 0, "replay": 0, "violations": 0, "revoked": 0, "chat": 0}


def jwt(claims):
    s = b64(json.dumps({"alg": "RS256", "kid": "mock1", "typ": "JWT"}).encode()) + "." + b64(json.dumps(claims).encode())
    sig = subprocess.run(["openssl", "dgst", "-sha256", "-sign", KEY], input=s.encode(), capture_output=True).stdout
    return s + "." + b64(sig)


def violation(msg):
    stats["violations"] += 1
    print("VIOLATION:", msg, flush=True)


def issue(chain, scope, nonce=None, with_id=False):
    at, rt = secrets.token_urlsafe(24), secrets.token_urlsafe(24)
    access[at] = (chain, time.time() + ACCESS_TTL, scope)
    out = {"access_token": at, "token_type": "Bearer", "expires_in": ACCESS_TTL, "scope": scope}
    if "offline_access" in scope.split():
        refresh[rt] = {"chain": chain, "used": False, "scope": scope}
        out["refresh_token"] = rt
    if with_id:
        now = int(time.time())
        out["id_token"] = jwt({"iss": ISS, "aud": CLIENT_ID, "sub": "user-7", "iat": now, "exp": now + 600,
                               "nonce": nonce, "name": "测试用户", "preferred_username": "tester"})
    return out


class H(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def send(self, code, body, headers=None):
        b = body if isinstance(body, bytes) else json.dumps(body, ensure_ascii=False).encode()
        self.send_response(code)
        for k, v in (headers or {"Content-Type": "application/json"}).items():
            self.send_header(k, v)
        self.send_header("Content-Length", str(len(b)))
        self.end_headers()
        self.wfile.write(b)

    def bearer(self):
        a = self.headers.get("Authorization", "")
        if not a.startswith("Bearer "):
            return None
        with lock:
            t = access.get(a[7:])
            if not t or t[1] < time.time() or not chains.get(t[0]):
                return None
            return t

    def do_GET(self):
        u = urlparse(self.path)
        q = {k: v[0] for k, v in parse_qs(u.query).items()}
        if u.path == "/.well-known/openid-configuration":
            return self.send(200, {"issuer": ISS, "authorization_endpoint": ISS + "/oauth/authorize",
                                   "token_endpoint": ISS + "/oauth/token", "userinfo_endpoint": ISS + "/oauth/userinfo",
                                   "jwks_uri": ISS + "/oauth/jwks", "revocation_endpoint": ISS + "/oauth/revoke",
                                   "code_challenge_methods_supported": ["S256"],
                                   "authorization_response_iss_parameter_supported": True,
                                   "id_token_signing_alg_values_supported": ["RS256"]})
        if u.path == "/oauth/jwks":
            return self.send(200, {"keys": [JWK]})
        if u.path == "/oauth/authorize":
            for k in ["response_type", "client_id", "redirect_uri", "scope", "state", "nonce", "code_challenge", "code_challenge_method"]:
                if k not in q:
                    violation(f"authorize missing {k}")
                    return self.send(400, {"error": "invalid_request"})
            if q["code_challenge_method"] != "S256" or q["client_id"] != CLIENT_ID or q["redirect_uri"] != REDIRECT:
                violation("authorize params")
                return self.send(400, {"error": "invalid_request"})
            code = secrets.token_urlsafe(16)
            with lock:
                codes[code] = {"challenge": q["code_challenge"], "nonce": q["nonce"], "scope": q["scope"], "exp": time.time() + 300, "used": False}
            return self.send(302, b"", {"Location": REDIRECT + "?" + urlencode({"code": code, "state": q["state"], "iss": ISS})})
        if u.path in ("/oauth/userinfo", "/v1/models", "/oauth/usage"):
            t = self.bearer()
            if not t:
                return self.send(401, {"error": "invalid_token"})
            if u.path == "/oauth/userinfo":
                return self.send(200, {"sub": "user-7", "name": "测试用户", "preferred_username": "tester"})
            if u.path == "/v1/models":
                return self.send(200, {"object": "list", "data": [{"id": "qwen-mock"}, {"id": "deepseek-mock"}]})
            return self.send(200, {"requests": stats["chat"], "prompt_tokens": 3 * stats["chat"], "completion_tokens": 5 * stats["chat"]})
        if u.path == "/stats":
            return self.send(200, stats)
        self.send(404, {"error": "未找到"})

    def do_POST(self):
        u = urlparse(self.path)
        n = int(self.headers.get("Content-Length", 0))
        raw = self.rfile.read(n)
        if u.path in ("/oauth/token", "/oauth/revoke"):
            if self.headers.get("Content-Type", "").split(";")[0] != "application/x-www-form-urlencoded" or u.query:
                violation("token/revoke must be a form body without query")
                return self.send(400, {"error": "invalid_request"})
            f = {k: v[0] for k, v in parse_qs(raw.decode()).items()}
            if "client_secret" in f or "Authorization" in self.headers:
                violation("public client sent a secret")
            if u.path == "/oauth/revoke":
                with lock:
                    tok = f.get("token")
                    c = (refresh.get(tok) or {}).get("chain") or (access.get(tok) or (None,))[0]
                    if c:
                        chains[c] = False
                        stats["revoked"] += 1
                return self.send(200, {})
            with lock:
                if f.get("grant_type") == "authorization_code":
                    c = codes.get(f.get("code"))
                    if not c or c["used"] or c["exp"] < time.time():
                        violation("code reuse/unknown")
                        return self.send(400, {"error": "invalid_grant"})
                    c["used"] = True
                    if f.get("redirect_uri") != REDIRECT or f.get("client_id") != CLIENT_ID:
                        violation("exchange redirect/client mismatch")
                        return self.send(400, {"error": "invalid_grant"})
                    if b64(hashlib.sha256(f.get("code_verifier", "").encode()).digest()) != c["challenge"]:
                        violation("PKCE verifier mismatch")
                        return self.send(400, {"error": "invalid_grant"})
                    chain = secrets.token_hex(4)
                    chains[chain] = True
                    return self.send(200, issue(chain, c["scope"], c["nonce"], "openid" in c["scope"].split()))
                if f.get("grant_type") == "refresh_token":
                    r = refresh.get(f.get("refresh_token"))
                    if not r or not chains.get(r["chain"]):
                        return self.send(400, {"error": "invalid_grant"})
                    if r["used"]:
                        stats["replay"] += 1
                        chains[r["chain"]] = False
                        violation("refresh token replayed -> chain revoked")
                        return self.send(400, {"error": "invalid_grant"})
                    r["used"] = True
                    stats["refresh_ok"] += 1
                    time.sleep(0.3)  # widen the race window for concurrent refreshers
                    return self.send(200, issue(r["chain"], r["scope"]))
            return self.send(400, {"error": "unsupported_grant_type"})
        if u.path == "/v1/chat/completions":
            if not self.bearer():
                return self.send(401, {"error": {"message": "invalid token", "code": "invalid_token"}})
            body = json.loads(raw)
            stats["chat"] += 1
            text = "你好！你说的是：" + body["messages"][-1]["content"]
            if body.get("stream"):
                chunks = [text[i:i + 4] for i in range(0, len(text), 4)]
                out = b"".join(b"data: " + json.dumps({"choices": [{"delta": {"content": c}}]}, ensure_ascii=False).encode() + b"\n\n" for c in chunks)
                return self.send(200, out + b"data: [DONE]\n\n", {"Content-Type": "text/event-stream"})
            return self.send(200, {"model": body["model"], "choices": [{"message": {"role": "assistant", "content": text}}]})
        self.send(404, {"error": "未找到"})


print(f"mock issuer on {ISS}", flush=True)
ThreadingHTTPServer(("127.0.0.1", PORT), H).serve_forever()
