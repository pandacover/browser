//! Sign in with ChatGPT: OAuth with PKCE through a loopback listener, so a ChatGPT Plus or
//! Pro plan pays for the agent instead of an API key.
//!
//! 1. A listener starts on 127.0.0.1 (`/auth/callback`) before the sign-in page opens.
//! 2. The sign-in page opens in a tab the agent can't touch, with a fresh `state`, `nonce` and
//!    PKCE verifier. The first sign-in registers this app (`dynamic_agent_client`); OpenAI then
//!    issues a client ID, which every later sign-in uses.
//! 3. The code is exchanged for tokens, and they only count if `chatgpt.tokens.use.direct` was
//!    granted.
//! Refresh tokens rotate: each refresh replaces the whole set.
//!
//! The same loopback sign-in serves other authorization servers (`Client`: an MCP server's, or
//! Google's), and `refresh_shared` keeps refreshes one at a time per account.

use std::{
    collections::HashMap,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::http;

pub const AUTHORIZE_URL: &str = "https://auth.openai.com/api/accounts/authorize";
const TOKEN_URL: &str = "https://auth.openai.com/api/accounts/oauth/token";
const REGISTER_CLIENT: &str = "dynamic_agent_client";
const RESOURCE: &str = "https://api.openai.com/v1";
const SCOPES: &str = "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";
/// The scope that lets the ChatGPT plan pay for requests.
pub const PLAN_SCOPE: &str = "chatgpt.tokens.use.direct";
const CALLBACK_PATH: &str = "/auth/callback";
const PREFERRED_PORT: u16 = 1455;
/// How long the listener waits for the sign-in to come back.
const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(15 * 60);
/// The name this app registers under (the product has no other name).
const APP_NAME: &str = "Browser";

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

pub fn random_token(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    let _ = getrandom::fill(&mut buf);
    URL_SAFE_NO_PAD.encode(buf)
}

/// A random `urn:uuid:` for `ext_agent_host_id` (made once and kept).
pub fn new_host_id() -> String {
    let mut b = [0u8; 16];
    let _ = getrandom::fill(&mut b);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: Vec<String> = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("urn:uuid:{}-{}-{}-{}-{}", h[..4].concat(), h[4..6].concat(), h[6..8].concat(), h[8..10].concat(), h[10..].concat())
}

pub fn challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tokens {
    pub access: String,
    pub refresh: String,
    /// Unix seconds.
    pub expires_at: u64,
    pub scope: String,
    pub id_token: String,
    /// The client ID OpenAI issued to this app.
    pub client_id: String,
    /// For "Signed in as …" only.
    pub email: String,
}

impl Tokens {
    pub fn to_json(&self) -> String {
        json!({
            "access": self.access, "refresh": self.refresh, "expiresAt": self.expires_at, "scope": self.scope,
            "idToken": self.id_token, "clientId": self.client_id, "email": self.email,
        })
        .to_string()
    }

    pub fn from_json(s: &str) -> Option<Tokens> {
        let v: Value = serde_json::from_str(s).ok()?;
        let s = |k: &str| v[k].as_str().unwrap_or_default().to_string();
        Some(Tokens {
            access: s("access"),
            refresh: s("refresh"),
            expires_at: v["expiresAt"].as_u64()?,
            scope: s("scope"),
            id_token: s("idToken"),
            client_id: s("clientId"),
            email: s("email"),
        })
    }

    pub fn has_plan_scope(&self) -> bool {
        self.scope.split_whitespace().any(|s| s == PLAN_SCOPE)
    }

    /// Refresh a minute before it runs out.
    pub fn needs_refresh(&self) -> bool {
        now() + 60 >= self.expires_at
    }
}

/// The email in an ID token, read only to show who's signed in (its signature isn't checked,
/// so it's never used to decide anything).
fn email_of(id_token: &str) -> String {
    let payload = id_token.split('.').nth(1).unwrap_or_default();
    let bytes = URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')).unwrap_or_default();
    let v: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    v["email"].as_str().unwrap_or_default().to_string()
}

/// Tokens from a token endpoint response.
fn parse_tokens(body: &str, client_id: &str, old_refresh: Option<&str>) -> Result<Tokens, String> {
    let v: Value = serde_json::from_str(body).map_err(|_| "The sign-in server sent something unexpected.".to_string())?;
    let access = v["access_token"].as_str().ok_or("No access token came back.")?.to_string();
    let id_token = v["id_token"].as_str().unwrap_or_default().to_string();
    Ok(Tokens {
        access,
        refresh: v["refresh_token"].as_str().or(old_refresh).unwrap_or_default().to_string(),
        expires_at: now() + v["expires_in"].as_u64().unwrap_or(3600),
        scope: v["scope"].as_str().unwrap_or_default().to_string(),
        email: email_of(&id_token),
        id_token,
        client_id: client_id.to_string(),
    })
}

/// An OAuth client other than ChatGPT's: an MCP server's authorization server, or Google's.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Client {
    pub authorize_url: String,
    pub token_url: String,
    pub client_id: String,
    /// Only for clients that were issued one (installed-app secrets aren't really secret, but
    /// they're still kept in the credential store).
    pub client_secret: Option<String>,
    pub scopes: String,
    /// RFC 8707: the resource the tokens are for (an MCP server's URL).
    pub resource: Option<String>,
    /// Extra sign-in page parameters (Google: `access_type=offline`).
    pub extra: Vec<(String, String)>,
    /// The authorization server's issuer, compared with `iss` on the reply (RFC 9207).
    pub issuer: Option<String>,
    /// The server says it always sends `iss`: a reply without it is refused.
    pub iss_required: bool,
}

impl Client {
    pub fn to_json(&self) -> Value {
        json!({
            "authorizeUrl": self.authorize_url, "tokenUrl": self.token_url, "clientId": self.client_id,
            "clientSecret": self.client_secret, "scopes": self.scopes, "resource": self.resource,
            "extra": self.extra.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>(),
            "issuer": self.issuer, "issRequired": self.iss_required,
        })
    }

    pub fn from_json(v: &Value) -> Option<Client> {
        let s = |k: &str| v[k].as_str().map(str::to_string);
        Some(Client {
            authorize_url: s("authorizeUrl")?,
            token_url: s("tokenUrl")?,
            client_id: s("clientId")?,
            client_secret: s("clientSecret"),
            scopes: s("scopes").unwrap_or_default(),
            resource: s("resource"),
            extra: v["extra"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|p| Some((p[0].as_str()?.to_string(), p[1].as_str()?.to_string())))
                .collect(),
            issuer: s("issuer"),
            iss_required: v["issRequired"] == true,
        })
    }
}

/// Whose sign-in it is.
enum Kind {
    /// ChatGPT, with the client ID OpenAI issued at an earlier sign-in, if any.
    ChatGpt { client_id: Option<String> },
    Other(Client),
}

/// A listener on 127.0.0.1 for a sign-in to come back to.
pub struct Loopback {
    listener: TcpListener,
    pub redirect_uri: String,
    path: String,
}

/// Listen on `port` if it's free (0: any), else on any port.
pub fn listen(port: u16, path: &str) -> Result<Loopback, String> {
    let listener = TcpListener::bind(("127.0.0.1", port))
        .or_else(|_| TcpListener::bind(("127.0.0.1", 0)))
        .map_err(|e| format!("Couldn't start the sign-in listener: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    Ok(Loopback { listener, redirect_uri: format!("http://127.0.0.1:{port}{path}"), path: path.into() })
}

/// A sign-in under way.
pub struct SignIn {
    /// The page to open.
    pub url: String,
    listener: TcpListener,
    path: String,
    redirect_uri: String,
    verifier: String,
    state: String,
    kind: Kind,
}

/// Start listening and make the sign-in URL. `client_id` is the issued one from an earlier
/// sign-in (None registers this app).
pub fn begin(client_id: Option<&str>, host_id: &str) -> Result<SignIn, String> {
    let lb = listen(PREFERRED_PORT, CALLBACK_PATH)?;
    let mut params: Vec<(&str, String)> = vec![("client_id", client_id.unwrap_or(REGISTER_CLIENT).to_string())];
    if client_id.is_none() {
        params.push(("agent_name_hint", APP_NAME.into()));
    }
    params.extend([
        ("ext_agent_host_id", host_id.to_string()),
        ("response_type", "code".into()),
        ("redirect_uri", lb.redirect_uri.clone()),
        ("scope", SCOPES.into()),
        ("resource", RESOURCE.into()),
    ]);
    Ok(signin(AUTHORIZE_URL, params, lb, Kind::ChatGpt { client_id: client_id.map(str::to_string) }))
}

/// Start a sign-in with another authorization server, on a listener from `listen` (whose
/// redirect URI the client may have been registered with).
pub fn begin_with(client: Client, lb: Loopback) -> SignIn {
    let mut params: Vec<(&str, String)> =
        vec![("client_id", client.client_id.clone()), ("response_type", "code".into()), ("redirect_uri", lb.redirect_uri.clone())];
    if !client.scopes.is_empty() {
        params.push(("scope", client.scopes.clone()));
    }
    if let Some(r) = &client.resource {
        params.push(("resource", r.clone()));
    }
    let extra: Vec<(String, String)> = client.extra.clone();
    let mut s = signin(&client.authorize_url.clone(), params, lb, Kind::Other(client));
    for (k, v) in extra {
        s.url.push_str(&format!("&{}={}", http::encode(&k), http::encode(&v)));
    }
    s
}

fn signin(authorize_url: &str, mut params: Vec<(&str, String)>, lb: Loopback, kind: Kind) -> SignIn {
    let verifier = random_token(48);
    let state = random_token(24);
    params.extend([
        ("state", state.clone()),
        ("nonce", random_token(24)),
        ("code_challenge_method", "S256".into()),
        ("code_challenge", challenge(&verifier)),
    ]);
    let query = params.iter().map(|(k, v)| format!("{k}={}", http::encode(v))).collect::<Vec<_>>().join("&");
    let sep = if authorize_url.contains('?') { '&' } else { '?' };
    SignIn {
        url: format!("{authorize_url}{sep}{query}"),
        listener: lb.listener,
        path: lb.path,
        redirect_uri: lb.redirect_uri,
        verifier,
        state,
        kind,
    }
}

const DONE_PAGE: &str = "<!doctype html><meta charset=utf-8><title>Signed in</title>\
<body style=\"font:15px system-ui;margin:20vh auto;max-width:28em;text-align:center\">\
<h1 style=\"font-size:20px\">You're signed in</h1><p>You can close this tab.</p>";
const FAILED_PAGE: &str = "<!doctype html><meta charset=utf-8><title>Sign-in failed</title>\
<body style=\"font:15px system-ui;margin:20vh auto;max-width:28em;text-align:center\">\
<h1 style=\"font-size:20px\">Sign-in didn't finish</h1><p>Close this tab and try again from the agent panel.</p>";

impl SignIn {
    /// Wait for the sign-in page to come back, then exchange the code. Blocks (a worker thread).
    pub fn finish(self, cancel: &Arc<AtomicBool>) -> Result<Tokens, String> {
        self.listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let deadline = Instant::now() + SIGN_IN_TIMEOUT;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err("Sign-in cancelled.".into());
            }
            if Instant::now() > deadline {
                return Err("Sign-in timed out.".into());
            }
            match self.listener.accept() {
                Ok((stream, _)) => {
                    if let Some(result) = self.on_connection(stream) {
                        return result;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(100)),
                Err(e) => return Err(e.to_string()),
            }
        }
    }

    /// One request to the listener; None if it wasn't the callback (keep waiting).
    fn on_connection(&self, mut stream: TcpStream) -> Option<Result<Tokens, String>> {
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let mut buf = [0u8; 8192];
        let n = stream.read(&mut buf).unwrap_or(0);
        let request = String::from_utf8_lossy(&buf[..n]);
        let target = request.lines().next().and_then(|l| l.split_whitespace().nth(1)).unwrap_or_default();
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        // An empty path is a redirect URI with none (Google's desktop clients): the request is for "/".
        if path != self.path && !(self.path.is_empty() && path == "/") {
            let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            return None;
        }
        let result = self.on_callback(&http::query_pairs(query));
        let page = if result.is_ok() { DONE_PAGE } else { FAILED_PAGE };
        let _ = write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n{page}",
            page.len()
        );
        Some(result)
    }

    fn on_callback(&self, q: &[(String, String)]) -> Result<Tokens, String> {
        let get = |k: &str| q.iter().find(|(key, _)| key == k).map(|(_, v)| v.as_str());
        if get("state") != Some(self.state.as_str()) {
            return Err("The sign-in reply didn't match this sign-in.".into());
        }
        if let Some(e) = get("error") {
            return Err(if e == "access_denied" { "Sign-in was cancelled.".into() } else { format!("Sign-in failed ({e}).") });
        }
        let code = get("code").ok_or("The sign-in reply had no code.")?;
        let client = match &self.kind {
            Kind::Other(c) => c,
            Kind::ChatGpt { client_id } => return self.chatgpt_code(client_id.as_deref(), get("client_id"), code),
        };
        // RFC 9207: a reply from another authorization server (a mix-up) is refused.
        match (get("iss"), &client.issuer) {
            (Some(iss), Some(issuer)) if iss != issuer => return Err("The sign-in came back from a different server.".into()),
            (None, Some(_)) if client.iss_required => return Err("The sign-in reply didn't say which server sent it.".into()),
            _ => {}
        }
        let mut form = vec![
            ("grant_type", "authorization_code"),
            ("client_id", client.client_id.as_str()),
            ("code", code),
            ("code_verifier", &self.verifier),
            ("redirect_uri", &self.redirect_uri),
        ];
        if let Some(secret) = &client.client_secret {
            form.push(("client_secret", secret));
        }
        if let Some(r) = &client.resource {
            form.push(("resource", r));
        }
        let (status, body) = http::post_form(&client.token_url, &form)?;
        if status != 200 {
            return Err(format!("The sign-in code wasn't accepted ({status})."));
        }
        parse_tokens(&body, &client.client_id, None)
    }

    fn chatgpt_code(&self, saved: Option<&str>, got: Option<&str>, code: &str) -> Result<Tokens, String> {
        let client_id = match (saved, got) {
            (Some(saved), Some(got)) if saved != got => return Err("The sign-in came back for a different app.".into()),
            (Some(saved), _) => saved.to_string(),
            (None, Some(issued)) if issued != REGISTER_CLIENT => issued.to_string(),
            (None, _) => return Err("Registering this app with OpenAI didn't finish.".into()),
        };
        let (status, body) = http::post_form(TOKEN_URL, &[
            ("grant_type", "authorization_code"),
            ("client_id", &client_id),
            ("code", code),
            ("code_verifier", &self.verifier),
            ("redirect_uri", &self.redirect_uri),
            ("resource", RESOURCE),
        ])?;
        if status != 200 {
            return Err(format!("The sign-in code wasn't accepted ({status})."));
        }
        parse_tokens(&body, &client_id, None)
    }
}

#[derive(Debug, PartialEq)]
pub enum RefreshError {
    /// Signed out for good: sign in again.
    SignedOut,
    /// The network or server failed; keep the tokens and try later.
    Failed(String),
}

const TERMINAL: [&str; 6] =
    ["invalid_grant", "invalid_refresh_token", "token_expired", "refresh_token_expired", "refresh_token_invalidated", "refresh_token_reused"];

pub fn refresh(t: &Tokens) -> Result<Tokens, RefreshError> {
    let (status, body) = http::post_form_with_timeout(TOKEN_URL, &[
        ("grant_type", "refresh_token"),
        ("client_id", &t.client_id),
        ("refresh_token", &t.refresh),
        ("resource", RESOURCE),
    ], Some(Duration::from_secs(60)))
    .map_err(RefreshError::Failed)?;
    refreshed(t, status, &body)
}

/// Refresh with another authorization server.
pub fn refresh_with(client: &Client, t: &Tokens) -> Result<Tokens, RefreshError> {
    if t.refresh.is_empty() {
        return Err(RefreshError::SignedOut);
    }
    let mut form = vec![("grant_type", "refresh_token"), ("client_id", client.client_id.as_str()), ("refresh_token", t.refresh.as_str())];
    if let Some(secret) = &client.client_secret {
        form.push(("client_secret", secret));
    }
    if let Some(r) = &client.resource {
        form.push(("resource", r));
    }
    let (status, body) = http::post_form(&client.token_url, &form).map_err(RefreshError::Failed)?;
    refreshed(t, status, &body)
}

fn refreshed(t: &Tokens, status: u16, body: &str) -> Result<Tokens, RefreshError> {
    if status == 200 {
        let mut new = parse_tokens(body, &t.client_id, Some(&t.refresh)).map_err(RefreshError::Failed)?;
        if new.email.is_empty() {
            new.email = t.email.clone();
        }
        if new.scope.is_empty() {
            new.scope = t.scope.clone();
        }
        return Ok(new);
    }
    Err(refresh_error(status, body))
}

/// The lock refreshes of one account take turns on. Refresh tokens may work only once (a
/// second refresh with the same one can end the sign-in), so two refreshes of one account
/// never run together; different accounts don't wait for each other.
pub fn refresh_lock(account: &str) -> Arc<Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<String, Arc<Mutex<()>>>>> = OnceLock::new();
    let mut locks = LOCKS.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    locks.entry(account.to_string()).or_default().clone()
}

/// Refresh `current` for `account`, one at a time: first look at the saved set (`load`), and
/// if another request (or window) already refreshed, use that; otherwise refresh and `save`
/// before anything else can refresh with the old one.
pub fn refresh_shared(
    account: &str,
    current: &Tokens,
    load: impl Fn() -> Option<Tokens>,
    save: impl Fn(&Tokens),
    refresh: impl FnOnce(&Tokens) -> Result<Tokens, RefreshError>,
) -> Result<Tokens, RefreshError> {
    let lock = refresh_lock(account);
    let _turn = lock.lock().unwrap_or_else(|e| e.into_inner());
    let saved = load().filter(|s| s.refresh != current.refresh || s.access != current.access);
    if let Some(s) = saved.as_ref().filter(|s| !s.needs_refresh()) {
        return Ok(s.clone());
    }
    let new = refresh(saved.as_ref().unwrap_or(current))?;
    save(&new);
    Ok(new)
}

fn refresh_error(status: u16, body: &str) -> RefreshError {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let code = v["error"].as_str().or(v["error"]["code"].as_str()).unwrap_or_default();
    if TERMINAL.contains(&code) { RefreshError::SignedOut } else { RefreshError::Failed(format!("{status} {code}")) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_challenge_matches_rfc7636() {
        // S256 = base64url(sha256(verifier)), checked against Python's hashlib.
        assert_eq!(challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFrWVi4Kmvs2c"), "G71GKIkFwJ0Y7_79il6aRNrw0fPtX-4FvmXqhaPcTRA");
        assert_ne!(random_token(16), random_token(16));
        let id = new_host_id();
        assert!(id.starts_with("urn:uuid:") && id.len() == 45, "{id}");
    }

    #[test]
    fn sign_in_url_and_callback() {
        let s = begin(None, "urn:uuid:x").unwrap();
        assert!(s.url.starts_with(AUTHORIZE_URL));
        for part in ["client_id=dynamic_agent_client", "agent_name_hint=Browser", "code_challenge_method=S256", "scope=openid%20profile", "chatgpt.tokens.use.direct"] {
            assert!(s.url.contains(part), "{part} in {}", s.url);
        }
        assert!(s.url.contains("redirect_uri=http%3A%2F%2F127.0.0.1%3A"));
        // A reply for another sign-in, a refusal, or a missing issued client ID never counts.
        let pairs = |v: &[(&str, &str)]| v.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<Vec<_>>();
        assert!(s.on_callback(&pairs(&[("state", "other"), ("code", "c")])).is_err());
        let st = s.state.clone();
        assert_eq!(s.on_callback(&pairs(&[("state", &st), ("error", "access_denied")])), Err("Sign-in was cancelled.".into()));
        assert!(s.on_callback(&pairs(&[("state", &st), ("code", "c")])).unwrap_err().contains("Registering"));
        // Later sign-ins use the issued ID, and don't register again.
        let again = begin(Some("oaiapp_1"), "urn:uuid:x").unwrap();
        assert!(again.url.contains("client_id=oaiapp_1") && !again.url.contains("agent_name_hint"));
        let st = again.state.clone();
        assert!(again.on_callback(&pairs(&[("state", &st), ("code", "c"), ("client_id", "oaiapp_2")])).unwrap_err().contains("different"));
    }

    #[test]
    fn tokens_and_refresh_errors() {
        let id = format!("h.{}.s", URL_SAFE_NO_PAD.encode(br#"{"email":"a@b.c"}"#));
        let body = format!(r#"{{"access_token":"A","refresh_token":"R","id_token":"{id}","expires_in":3600,"scope":"openid chatgpt.tokens.use.direct"}}"#);
        let t = parse_tokens(&body, "oaiapp_1", None).unwrap();
        assert_eq!((t.access.as_str(), t.refresh.as_str(), t.email.as_str()), ("A", "R", "a@b.c"));
        assert!(t.has_plan_scope() && !t.needs_refresh());
        assert_eq!(Tokens::from_json(&t.to_json()), Some(t.clone()));
        let no_plan = Tokens { scope: "openid email".into(), ..t };
        assert!(!no_plan.has_plan_scope());
        assert_eq!(refresh_error(400, r#"{"error":"refresh_token_reused"}"#), RefreshError::SignedOut);
        assert!(matches!(refresh_error(503, "x"), RefreshError::Failed(_)));
    }

    #[test]
    fn other_servers_sign_in_with_their_own_client() {
        let client = Client {
            authorize_url: "https://as.example/authorize?tenant=a".into(),
            token_url: "https://as.example/token".into(),
            client_id: "c1".into(),
            client_secret: None,
            scopes: "notes".into(),
            resource: Some("https://mcp.example/mcp".into()),
            extra: vec![("access_type".into(), "offline".into())],
            issuer: Some("https://as.example".into()),
            iss_required: true,
        };
        assert_eq!(Client::from_json(&client.to_json()), Some(client.clone()));
        let s = begin_with(client.clone(), listen(0, "/callback").unwrap());
        assert!(s.url.starts_with("https://as.example/authorize?tenant=a&client_id=c1&"), "{}", s.url);
        for part in ["scope=notes", "resource=https%3A%2F%2Fmcp.example%2Fmcp", "code_challenge_method=S256", "&access_type=offline", "redirect_uri=http%3A%2F%2F127.0.0.1%3A"] {
            assert!(s.url.contains(part), "{part} in {}", s.url);
        }
        assert!(s.redirect_uri.ends_with("/callback"));
        let pairs = |v: &[(&str, &str)]| v.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<Vec<_>>();
        let st = s.state.clone();
        // RFC 9207: another server's reply, or none named when the server always names itself.
        assert!(s.on_callback(&pairs(&[("state", &st), ("code", "c"), ("iss", "https://evil.example")])).unwrap_err().contains("different server"));
        assert!(s.on_callback(&pairs(&[("state", &st), ("code", "c")])).unwrap_err().contains("didn't say"));
        assert!(s.on_callback(&pairs(&[("state", "x"), ("code", "c"), ("iss", "https://as.example")])).is_err());
        // A server that doesn't promise iss may leave it out.
        let lax = begin_with(Client { iss_required: false, ..client }, listen(0, "/callback").unwrap());
        let st = lax.state.clone();
        assert!(!lax.on_callback(&pairs(&[("state", &st), ("code", "c")])).unwrap_err().contains("didn't say"));
    }

    #[test]
    fn refreshes_take_turns_per_account() {
        use std::sync::atomic::AtomicUsize;
        let old = Tokens { access: "A0".into(), refresh: "R0".into(), expires_at: 0, scope: String::new(), id_token: String::new(), client_id: "c".into(), email: String::new() };
        // Two requests of one account find the tokens due at once: one refresh, both get its set.
        let store: Arc<Mutex<Option<Tokens>>> = Arc::new(Mutex::new(Some(old.clone())));
        let calls = Arc::new(AtomicUsize::new(0));
        let threads: Vec<_> = (0..2)
            .map(|_| {
                let (store, calls, old) = (store.clone(), calls.clone(), old.clone());
                std::thread::spawn(move || {
                    refresh_shared("test-account-a", &old, || store.lock().unwrap().clone(), |t| *store.lock().unwrap() = Some(t.clone()), |t| {
                        calls.fetch_add(1, Ordering::SeqCst);
                        std::thread::sleep(Duration::from_millis(100));
                        Ok(Tokens { access: "A1".into(), refresh: format!("{}+", t.refresh), expires_at: now() + 3600, ..t.clone() })
                    })
                    .unwrap()
                })
            })
            .collect();
        let got: Vec<Tokens> = threads.into_iter().map(|t| t.join().unwrap()).collect();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!((got[0].refresh.as_str(), got[1].refresh.as_str()), ("R0+", "R0+"));
        // Another account doesn't wait for this one.
        let held = refresh_lock("test-account-b");
        let _hold = held.lock().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let o = old.clone();
        std::thread::spawn(move || {
            let r = refresh_shared("test-account-c", &o, || None, |_| {}, |t| Ok(Tokens { expires_at: now() + 3600, ..t.clone() }));
            tx.send(r.is_ok()).unwrap();
        });
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)), Ok(true));
        // A failed refresh saves nothing.
        let saved = Mutex::new(false);
        let r = refresh_shared("test-account-d", &old, || None, |_| *saved.lock().unwrap() = true, |_| Err(RefreshError::SignedOut));
        assert_eq!(r, Err(RefreshError::SignedOut));
        assert!(!*saved.lock().unwrap());
    }
}
