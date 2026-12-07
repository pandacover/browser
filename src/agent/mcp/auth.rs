//! Signing in to a remote server, as the 2026-07-28 authorization spec has it:
//!
//! 1. The server answers 401 with `WWW-Authenticate: Bearer resource_metadata="…", scope="…"`.
//! 2. Its protected-resource metadata (RFC 9728) names the authorization server: from the
//!    header's URL, else `/.well-known/oauth-protected-resource/<path>`, then at the root.
//! 3. The authorization server's metadata (RFC 8414, or OpenID discovery), whose `issuer` must
//!    be the one asked for. Without S256 in `code_challenge_methods_supported` the client must
//!    refuse.
//! 4. A client ID: dynamic registration (RFC 7591) with this computer's loopback address.
//!    (Client ID metadata documents need a URL this browser doesn't have; with neither, the
//!    user can paste a token instead.)
//! 5. The sign-in page in a sign-in tab, with PKCE and `resource` (RFC 8707); `iss` on the reply
//!    is checked (RFC 9207). Then the code for tokens, with `resource` again.
//!
//! What's saved under `mcp:<id>` in the credential store: `{"token": "…"}` for a pasted token,
//! or `{"oauth": {"client": …, "tokens": …}}`.

use serde_json::{Value, json};

use crate::agent::{
    creds, http,
    oauth::{self, Client, Loopback, RefreshError, Tokens},
    policy,
};

const CALLBACK_PATH: &str = "/callback";
const APP_NAME: &str = "Browser";

/// A server's secret, as the credential store keeps it.
#[derive(Clone, Debug, PartialEq)]
pub enum Secret {
    None,
    /// Pasted by the user: sent as `Authorization: Bearer …` (or as typed, if it names a scheme).
    Token(String),
    OAuth { client: Client, tokens: Tokens },
}

impl Secret {
    pub fn to_json(&self) -> String {
        match self {
            Secret::None => "{}".into(),
            Secret::Token(t) => json!({ "token": t }).to_string(),
            Secret::OAuth { client, tokens } => {
                let tokens: Value = serde_json::from_str(&tokens.to_json()).unwrap_or(Value::Null);
                json!({ "oauth": { "client": client.to_json(), "tokens": tokens } }).to_string()
            }
        }
    }

    pub fn from_json(s: &str) -> Secret {
        let v: Value = serde_json::from_str(s).unwrap_or(Value::Null);
        if let Some(t) = v["token"].as_str().filter(|t| !t.trim().is_empty()) {
            return Secret::Token(t.trim().to_string());
        }
        let client = Client::from_json(&v["oauth"]["client"]);
        let tokens = Tokens::from_json(&v["oauth"]["tokens"].to_string());
        match (client, tokens) {
            (Some(client), Some(tokens)) => Secret::OAuth { client, tokens },
            _ => Secret::None,
        }
    }

    pub fn load(id: &str) -> Secret {
        creds::load(&super::secret_name(id)).map_or(Secret::None, |s| Secret::from_json(&s))
    }

    /// The `Authorization` header it gives.
    pub fn authorization(&self) -> Option<String> {
        match self {
            Secret::None => None,
            Secret::Token(t) if t.contains(' ') => Some(t.clone()),
            Secret::Token(t) => Some(format!("Bearer {t}")),
            Secret::OAuth { tokens, .. } => Some(format!("Bearer {}", tokens.access)),
        }
    }
}

/// Refresh a server's OAuth tokens (one refresh at a time per server), saving the new set.
pub fn refresh(id: &str, client: &Client, tokens: &Tokens) -> Result<Tokens, RefreshError> {
    let name = super::secret_name(id);
    let load = || match Secret::load(id) {
        Secret::OAuth { tokens, .. } => Some(tokens),
        _ => None,
    };
    let save = |t: &Tokens| {
        let _ = creds::save(&name, &Secret::OAuth { client: client.clone(), tokens: t.clone() }.to_json());
    };
    oauth::refresh_shared(&name, tokens, load, save, |t| oauth::refresh_with(client, t))
}

/// What a 401's `WWW-Authenticate` says.
#[derive(Debug, Default, PartialEq)]
pub struct Challenge {
    pub resource_metadata: Option<String>,
    pub scope: Option<String>,
    pub error: Option<String>,
}

/// The Bearer challenge's parameters (quoted or bare values).
pub fn parse_challenge(header: &str) -> Challenge {
    let mut c = Challenge::default();
    let Some(start) = header.to_ascii_lowercase().find("bearer") else { return c };
    let mut rest = &header[start + 6..];
    loop {
        rest = rest.trim_start_matches([' ', ',', '\t']);
        let Some(eq) = rest.find('=') else { break };
        let key = rest[..eq].trim().to_ascii_lowercase();
        // A new scheme ("Basic realm=…") ends Bearer's parameters.
        if key.contains(' ') {
            break;
        }
        rest = &rest[eq + 1..];
        let value;
        if let Some(q) = rest.strip_prefix('"') {
            let mut out = String::new();
            let mut chars = q.char_indices();
            let mut end = q.len();
            while let Some((i, ch)) = chars.next() {
                match ch {
                    '\\' => {
                        if let Some((_, n)) = chars.next() {
                            out.push(n);
                        }
                    }
                    '"' => {
                        end = i + 1;
                        break;
                    }
                    other => out.push(other),
                }
            }
            value = out;
            rest = &q[end.min(q.len())..];
        } else {
            let end = rest.find([',', ' ']).unwrap_or(rest.len());
            value = rest[..end].to_string();
            rest = &rest[end..];
        }
        match key.as_str() {
            "resource_metadata" => c.resource_metadata = Some(value),
            "scope" => c.scope = Some(value),
            "error" => c.error = Some(value),
            _ => {}
        }
    }
    c
}

/// `https://host[:port]` and the path (no query or fragment, no trailing slash).
fn split(url: &str) -> Option<(String, String)> {
    let u = policy::parse_url(url)?;
    let path = u.rest.split(['?', '#']).next().unwrap_or_default().trim_end_matches('/').to_string();
    Some((u.origin, path))
}

/// Where to look for the protected-resource metadata, in order.
pub fn resource_metadata_urls(server_url: &str, from_header: Option<&str>) -> Vec<String> {
    let mut out: Vec<String> = from_header.filter(|u| super::remote_url_ok(u)).map(str::to_string).into_iter().collect();
    if let Some((origin, path)) = split(server_url) {
        if !path.is_empty() {
            out.push(format!("{origin}/.well-known/oauth-protected-resource{path}"));
        }
        out.push(format!("{origin}/.well-known/oauth-protected-resource"));
    }
    out.dedup();
    out
}

/// Where to look for an authorization server's metadata, in order.
pub fn auth_server_metadata_urls(issuer: &str) -> Vec<String> {
    let Some((origin, path)) = split(issuer) else { return vec![] };
    if path.is_empty() {
        vec![format!("{origin}/.well-known/oauth-authorization-server"), format!("{origin}/.well-known/openid-configuration")]
    } else {
        vec![
            format!("{origin}/.well-known/oauth-authorization-server{path}"),
            format!("{origin}/.well-known/openid-configuration{path}"),
            format!("{origin}{path}/.well-known/openid-configuration"),
        ]
    }
}

/// What's needed to sign in to a server.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub issuer: String,
    pub authorize_url: String,
    pub token_url: String,
    pub registration_url: Option<String>,
    pub scopes: String,
    pub resource: String,
    pub iss_required: bool,
}

fn get_json(url: &str) -> Option<Value> {
    match http::get(url, &[("Accept".into(), "application/json".into())]) {
        Ok((200, body)) => serde_json::from_str(&body).ok().filter(Value::is_object),
        _ => None,
    }
}

/// Find how to sign in to `server_url`, from its 401's `WWW-Authenticate`. `fetch` gets JSON
/// (a parameter for tests).
pub fn plan(server_url: &str, www_authenticate: &str, fetch: &dyn Fn(&str) -> Option<Value>) -> Result<Plan, String> {
    let challenge = parse_challenge(www_authenticate);
    let prm = resource_metadata_urls(server_url, challenge.resource_metadata.as_deref())
        .iter()
        .find_map(|u| fetch(u))
        .ok_or("This server needs a sign-in but doesn't say where. Paste a token instead.")?;
    // RFC 9728: the metadata must be for this server.
    let resource = match prm["resource"].as_str() {
        Some(r) if split(r).map(|(o, _)| o) == split(server_url).map(|(o, _)| o) => r.to_string(),
        Some(_) => return Err("The server's sign-in details are for a different server.".into()),
        None => server_url.to_string(),
    };
    let issuer = prm["authorization_servers"][0].as_str().filter(|u| super::remote_url_ok(u)).ok_or("The server doesn't name a sign-in server it can use.")?;
    let meta = auth_server_metadata_urls(issuer)
        .iter()
        .find_map(|u| fetch(u))
        .ok_or("Couldn't read the sign-in server's details.")?;
    if meta["issuer"].as_str().map(|i| i.trim_end_matches('/')) != Some(issuer.trim_end_matches('/')) {
        return Err("The sign-in server's details don't match it.".into());
    }
    if !meta["code_challenge_methods_supported"].as_array().is_some_and(|m| m.iter().any(|x| x == "S256")) {
        return Err("This server's sign-in doesn't support PKCE, so the browser won't use it. Paste a token instead.".into());
    }
    let endpoint = |k: &str| meta[k].as_str().filter(|u| super::remote_url_ok(u)).map(str::to_string);
    let scopes = challenge.scope.clone().unwrap_or_else(|| {
        prm["scopes_supported"].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join(" ")
    });
    Ok(Plan {
        issuer: meta["issuer"].as_str().unwrap_or(issuer).to_string(),
        authorize_url: endpoint("authorization_endpoint").ok_or("The sign-in server has no sign-in page.")?,
        token_url: endpoint("token_endpoint").ok_or("The sign-in server has no token address.")?,
        registration_url: endpoint("registration_endpoint"),
        scopes,
        resource,
        iss_required: meta["authorization_response_iss_parameter_supported"] == true,
    })
}

/// The registration request (RFC 7591) for this browser at `redirect_uri`.
pub fn registration(redirect_uri: &str, scopes: &str) -> Value {
    let mut body = json!({
        "client_name": APP_NAME,
        "redirect_uris": [redirect_uri],
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"],
        "token_endpoint_auth_method": "none",
        "application_type": "native",
    });
    if !scopes.is_empty() {
        body["scope"] = json!(scopes);
    }
    body
}

/// Register, or reuse the client from an earlier sign-in if its address is free again.
fn client_for(plan: &Plan, earlier: Option<&Client>) -> Result<(Client, Loopback), String> {
    if let Some(c) = earlier.filter(|c| c.token_url == plan.token_url && c.authorize_url == plan.authorize_url) {
        if let Some(port) = c.extra.iter().find(|(k, _)| k == "_port").and_then(|(_, p)| p.parse::<u16>().ok()) {
            if let Ok(lb) = oauth::listen(port, CALLBACK_PATH) {
                if lb.redirect_uri.contains(&format!(":{port}/")) {
                    return Ok((Client { scopes: plan.scopes.clone(), ..c.clone() }, lb));
                }
            }
        }
    }
    let lb = oauth::listen(0, CALLBACK_PATH)?;
    let url = plan.registration_url.as_deref().ok_or("This server needs the browser registered with it first, which it can't do on its own. Paste a token instead.")?;
    let resp = crate::agent::http::agent()
        .post(url)
        .header("Content-Type", "application/json")
        .header("Accept", "application/json")
        .send(registration(&lb.redirect_uri, &plan.scopes).to_string())
        .map_err(|e| format!("Couldn't register with the sign-in server: {e}"))?;
    let status = resp.status().as_u16();
    let body = resp.into_body().read_to_string().unwrap_or_default();
    let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    let client_id = v["client_id"].as_str().filter(|_| (200..300).contains(&status)).ok_or(format!("The sign-in server didn't register the browser ({status})."))?;
    let port = lb.redirect_uri.rsplit(':').next().and_then(|p| p.split('/').next()).unwrap_or_default().to_string();
    let client = Client {
        authorize_url: plan.authorize_url.clone(),
        token_url: plan.token_url.clone(),
        client_id: client_id.to_string(),
        client_secret: v["client_secret"].as_str().map(str::to_string),
        scopes: plan.scopes.clone(),
        resource: Some(plan.resource.clone()),
        // The port it was registered with (not sent: `_` names are kept out of the URL).
        extra: vec![("_port".into(), port)],
        issuer: Some(plan.issuer.clone()),
        iss_required: plan.iss_required,
    };
    Ok((client, lb))
}

/// Get ready to sign in to a server: the sign-in to open, and the client it uses. Blocks (a
/// worker thread).
pub fn begin(server_url: &str, www_authenticate: &str, earlier: Option<&Client>) -> Result<(oauth::SignIn, Client), String> {
    let plan = plan(server_url, www_authenticate, &get_json)?;
    let (client, lb) = client_for(&plan, earlier)?;
    let url_client = Client { extra: client.extra.iter().filter(|(k, _)| !k.starts_with('_')).cloned().collect(), ..client.clone() };
    Ok((oauth::begin_with(url_client, lb), client))
}

#[cfg(test)]
mod tests {
    use std::{
        sync::{Arc, atomic::AtomicBool},
        time::Duration,
    };

    use super::*;
    use crate::agent::mcp::{
        http::{Http, tests::start},
        rpc::{Client as Rpc, Era, Wait},
    };

    #[test]
    fn challenges_are_read() {
        let c = parse_challenge(r#"Bearer resource_metadata="https://mcp.example/.well-known/oauth-protected-resource/mcp", scope="read write", error="invalid_token""#);
        assert_eq!(c.resource_metadata.as_deref(), Some("https://mcp.example/.well-known/oauth-protected-resource/mcp"));
        assert_eq!(c.scope.as_deref(), Some("read write"));
        assert_eq!(c.error.as_deref(), Some("invalid_token"));
        let c = parse_challenge(r#"Basic realm="x", Bearer scope=files, error="insufficient_scope", error_description="say \"more\"""#);
        assert_eq!((c.scope.as_deref(), c.error.as_deref()), (Some("files"), Some("insufficient_scope")));
        assert_eq!(parse_challenge("Basic realm=\"x\""), Challenge::default());
        assert_eq!(parse_challenge(""), Challenge::default());
    }

    #[test]
    fn metadata_is_looked_for_in_order() {
        assert_eq!(resource_metadata_urls("https://mcp.example/v1/mcp/", Some("https://mcp.example/meta")), [
            "https://mcp.example/meta",
            "https://mcp.example/.well-known/oauth-protected-resource/v1/mcp",
            "https://mcp.example/.well-known/oauth-protected-resource"
        ]);
        // A header pointing at plain http on another computer is ignored.
        assert_eq!(resource_metadata_urls("https://mcp.example", Some("http://evil.example/m")), ["https://mcp.example/.well-known/oauth-protected-resource"]);
        assert_eq!(auth_server_metadata_urls("https://auth.example/tenant1"), [
            "https://auth.example/.well-known/oauth-authorization-server/tenant1",
            "https://auth.example/.well-known/openid-configuration/tenant1",
            "https://auth.example/tenant1/.well-known/openid-configuration"
        ]);
        assert_eq!(auth_server_metadata_urls("https://auth.example"), [
            "https://auth.example/.well-known/oauth-authorization-server",
            "https://auth.example/.well-known/openid-configuration"
        ]);
    }

    fn fake(docs: Vec<(&'static str, Value)>) -> impl Fn(&str) -> Option<Value> {
        move |u: &str| docs.iter().find(|(k, _)| *k == u).map(|(_, v)| v.clone())
    }

    #[test]
    fn plans_follow_the_metadata_and_refuse_what_is_unsafe() {
        let prm = json!({ "resource": "https://mcp.example/mcp", "authorization_servers": ["https://auth.example"], "scopes_supported": ["a", "b"] });
        let asm = json!({
            "issuer": "https://auth.example", "authorization_endpoint": "https://auth.example/authorize", "token_endpoint": "https://auth.example/token",
            "registration_endpoint": "https://auth.example/register", "code_challenge_methods_supported": ["S256"],
            "authorization_response_iss_parameter_supported": true,
        });
        let ok = fake(vec![
            ("https://mcp.example/.well-known/oauth-protected-resource/mcp", prm.clone()),
            ("https://auth.example/.well-known/openid-configuration", asm.clone()),
        ]);
        let p = plan("https://mcp.example/mcp", "Bearer", &ok).unwrap();
        assert_eq!(p.scopes, "a b", "scopes_supported when the challenge has none");
        assert_eq!((p.resource.as_str(), p.iss_required), ("https://mcp.example/mcp", true));
        assert_eq!(plan("https://mcp.example/mcp", "Bearer scope=\"a\"", &ok).unwrap().scopes, "a");
        let refused = |docs: Vec<(&'static str, Value)>| plan("https://mcp.example/mcp", "Bearer", &fake(docs)).unwrap_err();
        let at = "https://mcp.example/.well-known/oauth-protected-resource/mcp";
        let as_at = "https://auth.example/.well-known/oauth-authorization-server";
        let mut no_s256 = asm.clone();
        no_s256.as_object_mut().unwrap().remove("code_challenge_methods_supported");
        assert!(refused(vec![(at, prm.clone()), (as_at, no_s256)]).contains("PKCE"));
        let mut plain = asm.clone();
        plain["code_challenge_methods_supported"] = json!(["plain"]);
        assert!(refused(vec![(at, prm.clone()), (as_at, plain)]).contains("PKCE"));
        let mut other_issuer = asm.clone();
        other_issuer["issuer"] = json!("https://evil.example");
        assert!(refused(vec![(at, prm.clone()), (as_at, other_issuer)]).contains("don't match"));
        let mut other_resource = prm.clone();
        other_resource["resource"] = json!("https://other.example/mcp");
        assert!(refused(vec![(at, other_resource), (as_at, asm.clone())]).contains("different server"));
        let mut http_token = asm.clone();
        http_token["token_endpoint"] = json!("http://auth.example/token");
        assert!(refused(vec![(at, prm.clone()), (as_at, http_token)]).contains("token address"));
        assert!(refused(vec![]).contains("Paste a token"));
    }

    #[test]
    fn secrets_round_trip_and_make_headers() {
        assert_eq!(Secret::from_json(&Secret::Token("abc".into()).to_json()), Secret::Token("abc".into()));
        assert_eq!(Secret::Token("abc".into()).authorization().as_deref(), Some("Bearer abc"));
        assert_eq!(Secret::Token("Token xyz".into()).authorization().as_deref(), Some("Token xyz"));
        assert_eq!(Secret::from_json("garbage"), Secret::None);
        let tokens = Tokens { access: "A".into(), refresh: "R".into(), expires_at: 9, scope: "s".into(), id_token: String::new(), client_id: "c".into(), email: String::new() };
        let s = Secret::OAuth { client: Client { authorize_url: "https://a/x".into(), token_url: "https://a/t".into(), client_id: "c".into(), ..Default::default() }, tokens };
        assert_eq!(Secret::from_json(&s.to_json()), s);
        assert_eq!(s.authorization().as_deref(), Some("Bearer A"));
    }

    /// The whole sign-in against the fake server: 401 → metadata → registration → the sign-in
    /// page (which redirects straight back, as a signed-in user's would) → tokens → a session.
    #[test]
    fn sign_in_to_a_fake_server() {
        let Some(server) = start(&["--modern", "--auth"]) else { return eprintln!("no node: skipped") };
        let wait = || Wait::new(Duration::from_secs(10), None);
        let www = match Rpc::connect(Box::new(Http::new(&server.url, None)), &wait()) {
            Err(crate::agent::mcp::rpc::RpcError::Auth { www_authenticate }) => www_authenticate,
            other => panic!("{:?}", other.err()),
        };
        let (signin, client) = begin(&server.url, &www, None).unwrap();
        assert!(client.client_id.starts_with("client-") && client.iss_required);
        assert!(!signin.url.contains("_port"));
        let page = signin.url.clone();
        // The browser's part: open the page, which comes back to the listener.
        std::thread::spawn(move || {
            let _ = http::get(&page, &[]);
        });
        let tokens = signin.finish(&Arc::new(AtomicBool::new(false))).unwrap();
        assert!(tokens.access.starts_with("access-"));
        let secret = Secret::OAuth { client: client.clone(), tokens: tokens.clone() };
        let mut c = Rpc::connect(Box::new(Http::new(&server.url, secret.authorization())), &wait()).unwrap();
        assert_eq!(c.era, Era::Modern);
        assert!(!c.list_tools(&wait()).unwrap().is_empty());
        // A refresh with the registered client works too.
        let new = oauth::refresh_with(&client, &tokens).unwrap();
        assert_ne!(new.access, tokens.access);
        // The next sign-in reuses the registration when its port is free.
        drop(c);
        let (again, same) = begin(&server.url, &www, Some(&client)).unwrap();
        assert_eq!(same.client_id, client.client_id);
        drop(again);
        // A server whose sign-in server lacks S256 is refused before any page opens.
        let Some(weak) = start(&["--modern", "--auth", "--no-s256"]) else { return };
        assert!(begin(&weak.url, &www.replace(&server.url.replace("/mcp", ""), &weak.url.replace("/mcp", "")), None).err().unwrap().contains("PKCE"));
    }
}
