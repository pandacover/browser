//! Remote servers over Streamable HTTP: every message is a POST to the server's URL, answered
//! with JSON or an event stream (`text/event-stream`, one JSON-RPC message per event).
//!
//! Headers, per revision:
//! - 2026-07-28: `MCP-Protocol-Version` and `Mcp-Method` on every request, `Mcp-Name` on
//!   `tools/call` (the tool), and `Mcp-Param-{Name}` for arguments the tool's schema marks with
//!   `x-mcp-header`. Values that aren't plain visible ASCII go as `=?base64?…?=`. A request is
//!   cancelled by closing its stream.
//! - 2025-11-25 and before: `MCP-Protocol-Version` after `initialize`, and `Mcp-Session-Id` if
//!   the server gave one (a 404 then means it forgot the session).
//!
//! Each request runs on its own thread, so a stop or timeout returns at once; an event stream
//! is dropped (closing the connection) at its next line.

use std::{
    io::{BufRead, BufReader, Read},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::Value;

use super::rpc::{self, Incoming, RpcError, Transport, Wait};
use crate::agent::sse::SseParser;

/// A response (or event) bigger than this isn't read.
const MAX_BODY: u64 = 16 * 1024 * 1024;

pub struct Http {
    url: String,
    /// `Authorization` (a bearer token, from sign-in or pasted), added here and nowhere else.
    authorization: Option<String>,
    version: String,
    modern: bool,
    session: Option<String>,
}

impl Http {
    pub fn new(url: &str, authorization: Option<String>) -> Http {
        Http { url: url.into(), authorization, version: rpc::MODERN.into(), modern: true, session: None }
    }

    fn headers(&self, msg: &Value, extra: &[(String, String)]) -> Vec<(String, String)> {
        let mut h = vec![
            ("Accept".to_string(), "application/json, text/event-stream".to_string()),
            ("Content-Type".to_string(), "application/json".to_string()),
        ];
        let method = msg["method"].as_str().unwrap_or_default();
        // 2025 servers get the version once it's agreed (not on `initialize` itself).
        if self.modern || method != "initialize" {
            h.push(("MCP-Protocol-Version".into(), self.version.clone()));
        }
        if self.modern {
            h.push(("Mcp-Method".into(), header_value(method)));
            if matches!(method, "tools/call" | "resources/read" | "prompts/get") {
                h.push(("Mcp-Name".into(), header_value(msg["params"]["name"].as_str().unwrap_or_default())));
            }
            h.extend(extra.iter().cloned());
        }
        if let Some(s) = &self.session {
            h.push(("Mcp-Session-Id".into(), s.clone()));
        }
        if let Some(a) = &self.authorization {
            h.push(("Authorization".into(), a.clone()));
        }
        h
    }
}

/// A header value as the 2026 revision sends it: as is if it's visible ASCII (and spaces or
/// tabs inside), else `=?base64?…?=`; also anything that already looks like that.
pub fn header_value(s: &str) -> String {
    let plain = s.bytes().all(|b| (0x20..=0x7e).contains(&b) || b == b'\t')
        && !s.starts_with([' ', '\t'])
        && !s.ends_with([' ', '\t'])
        && !(s.starts_with("=?base64?") && s.ends_with("?="));
    if plain { s.to_string() } else { format!("=?base64?{}?=", STANDARD.encode(s.as_bytes())) }
}

fn tchar(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b)
}

/// The `x-mcp-header` names a tool's schema gives (property → header name), or an error if
/// any is invalid (then the tool is left out over HTTP, as the spec requires): only on
/// top-level properties, string/integer/boolean ones, valid header tokens, no two the same
/// (ignoring case).
pub fn param_headers(schema: &Value) -> Result<Vec<(String, String)>, String> {
    let mut out: Vec<(String, String)> = Vec::new();
    let props = schema["properties"].as_object();
    for (prop, s) in props.into_iter().flatten() {
        let Some(h) = s.get("x-mcp-header") else { continue };
        let name = h.as_str().ok_or("x-mcp-header isn't a string")?;
        if name.is_empty() || !name.bytes().all(tchar) {
            return Err(format!("x-mcp-header \"{name}\" isn't a valid header name"));
        }
        if out.iter().any(|(_, n)| n.eq_ignore_ascii_case(name)) {
            return Err(format!("x-mcp-header \"{name}\" is used twice"));
        }
        if !matches!(s["type"].as_str(), Some("string" | "integer" | "boolean")) {
            return Err(format!("x-mcp-header \"{name}\" is on a {} parameter", s["type"]));
        }
        out.push((prop.clone(), name.to_string()));
    }
    // Any other x-mcp-header (nested, in items, in anyOf, …) is one the spec forbids.
    if count_annotations(schema, false) != out.len() {
        return Err("x-mcp-header is only allowed on top-level parameters".into());
    }
    Ok(out)
}

/// How many `x-mcp-header` keywords a schema has anywhere. In maps of names (`properties`,
/// `$defs`, …) the keys are names, not keywords.
fn count_annotations(v: &Value, names: bool) -> usize {
    match v {
        Value::Object(m) => m
            .iter()
            .map(|(k, val)| {
                let here = usize::from(!names && k == "x-mcp-header");
                let map = !names && matches!(k.as_str(), "properties" | "patternProperties" | "$defs" | "definitions" | "dependentSchemas");
                here + count_annotations(val, map)
            })
            .sum(),
        Value::Array(a) => a.iter().map(|x| count_annotations(x, false)).sum(),
        _ => 0,
    }
}

/// The `Mcp-Param-…` headers for a call's arguments. Missing or null ones are left out.
pub fn param_values(names: &[(String, String)], args: &Value) -> Vec<(String, String)> {
    names
        .iter()
        .filter_map(|(prop, name)| {
            let v = match &args[prop.as_str()] {
                Value::String(s) => s.clone(),
                Value::Bool(b) => b.to_string(),
                Value::Number(n) if n.is_i64() || n.is_u64() => n.to_string(),
                _ => return None,
            };
            Some((format!("Mcp-Param-{name}"), header_value(&v)))
        })
        .collect()
}

/// What a request's thread hands back: the answer, and a session id if the server gave one.
type Outcome = Result<(Value, Option<String>), RpcError>;

fn post(url: &str, headers: &[(String, String)], body: &str, timeout: Duration) -> Result<ureq::http::Response<ureq::Body>, RpcError> {
    let mut req = crate::agent::http::agent().post(url).config().timeout_global(Some(timeout)).max_redirects(0).build();
    for (k, v) in headers {
        req = req.header(k, v);
    }
    req.send(body).map_err(|e| match e {
        ureq::Error::Timeout(_) => RpcError::Timeout,
        e => RpcError::Closed(e.to_string()),
    })
}

/// Read a response to request `id`: JSON, or an event stream (answering any request the server
/// makes on it through `answer`).
fn read(resp: ureq::http::Response<ureq::Body>, id: u64, had_session: bool, stop: &AtomicBool, answer: &dyn Fn(&Value)) -> Outcome {
    let status = resp.status().as_u16();
    let header = |k: &str| resp.headers().get(k).and_then(|v| v.to_str().ok()).map(str::to_string);
    let session = header("mcp-session-id");
    let www = header("www-authenticate").unwrap_or_default();
    if status == 401 || (status == 403 && www.contains("insufficient_scope")) {
        return Err(RpcError::Auth { www_authenticate: www });
    }
    if status == 404 && had_session {
        return Err(RpcError::SessionExpired);
    }
    let stream = (200..300).contains(&status) && header("content-type").is_some_and(|c| c.to_ascii_lowercase().starts_with("text/event-stream"));
    let mut body = resp.into_body();
    if !stream {
        let mut text = String::new();
        body.as_reader().take(MAX_BODY).read_to_string(&mut text).map_err(|e| RpcError::Closed(e.to_string()))?;
        return match serde_json::from_str::<Value>(&text) {
            Ok(v) if v.get("result").is_some() || v.get("error").is_some() => Ok((v, session)),
            _ if status == 202 => Err(RpcError::Bad("no answer to a request".into())),
            _ if (200..300).contains(&status) => Err(RpcError::Bad("not JSON-RPC".into())),
            _ => Err(RpcError::Status(status, text.trim().chars().take(300).collect())),
        };
    }
    let mut reader = BufReader::new(body.as_reader().take(MAX_BODY));
    let mut parser = SseParser::default();
    let mut line = String::new();
    loop {
        if stop.load(Ordering::Relaxed) {
            // Dropping the reader closes the stream: the 2026 way to cancel.
            return Err(RpcError::Cancelled);
        }
        line.clear();
        let n = reader.read_line(&mut line).map_err(|e| if e.kind() == std::io::ErrorKind::TimedOut { RpcError::Timeout } else { RpcError::Closed(e.to_string()) })?;
        let event = if n == 0 { parser.finish() } else { parser.line(&line) };
        if let Some(ev) = event.filter(|e| e.event == "message") {
            if let Ok(msg) = serde_json::from_str::<Value>(&ev.data) {
                match rpc::classify(&msg) {
                    Incoming::Response(r) if rpc::answers(&r, id) => return Ok((r, session)),
                    Incoming::Request(req) => answer(&req),
                    _ => {}
                }
            }
        }
        if n == 0 {
            return Err(RpcError::Closed("the stream ended without an answer".into()));
        }
    }
}

impl Transport for Http {
    fn request(&mut self, msg: &Value, wait: &Wait) -> Result<Value, RpcError> {
        let id = msg["id"].as_u64().unwrap_or_default();
        let headers = self.headers(msg, &wait.headers);
        let body = msg.to_string();
        let url = self.url.clone();
        let had_session = self.session.is_some();
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel::<Outcome>();
        let timeout = wait.timeout;
        // What the server's own requests are answered with goes back on the same session.
        let answer_headers: Vec<(String, String)> = headers.iter().filter(|(k, _)| !k.starts_with("Mcp-")).cloned().collect();
        let thread_stop = stop.clone();
        std::thread::spawn(move || {
            let answer = |req: &Value| {
                let _ = post(&url, &answer_headers, &rpc::answer_server_request(req).to_string(), Duration::from_secs(10));
            };
            let outcome = post(&url, &headers, &body, timeout + Duration::from_secs(1)).and_then(|resp| read(resp, id, had_session, &thread_stop, &answer));
            let _ = tx.send(outcome);
        });
        let deadline = Instant::now() + timeout;
        let result = loop {
            if wait.cancelled() {
                break Err(RpcError::Cancelled);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break Err(RpcError::Timeout);
            }
            match rx.recv_timeout(left.min(Duration::from_millis(50))) {
                Ok(outcome) => break outcome,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break Err(RpcError::Closed(String::new())),
            }
        };
        if result.is_err() {
            stop.store(true, Ordering::Relaxed);
        }
        let (msg_back, session) = result?;
        if msg["method"] == "initialize" {
            self.session = session;
        }
        Ok(msg_back)
    }

    fn notify(&mut self, msg: &Value) -> Result<(), RpcError> {
        // The 2026 revision has no client notifications over HTTP.
        if self.modern {
            return Ok(());
        }
        let resp = post(&self.url, &self.headers(msg, &[]), &msg.to_string(), Duration::from_secs(10))?;
        match resp.status().as_u16() {
            200..=299 => Ok(()),
            404 if self.session.is_some() => Err(RpcError::SessionExpired),
            s => Err(RpcError::Status(s, String::new())),
        }
    }

    fn set_protocol(&mut self, version: &str, modern: bool) {
        self.version = version.into();
        self.modern = modern;
        if modern {
            self.session = None;
        }
    }

    fn cancels_by_closing(&self) -> bool {
        self.modern
    }

    fn close(&mut self) {
        // Ending a 2025 session is optional (DELETE); a server that doesn't want it answers 405.
        if let Some(s) = self.session.take() {
            let mut req = crate::agent::http::agent().delete(&self.url).config().timeout_global(Some(Duration::from_secs(3))).build();
            req = req.header("Mcp-Session-Id", &s).header("MCP-Protocol-Version", &self.version);
            if let Some(a) = &self.authorization {
                req = req.header("Authorization", a);
            }
            let _ = req.call();
        }
    }
}

#[cfg(test)]
pub mod tests {
    use std::process::{Child, Command, Stdio as Pipe};

    use serde_json::json;

    use super::*;
    use crate::agent::mcp::rpc::{Client, Era};

    /// The fake server over HTTP: the child (ended when dropped) and its URL.
    pub struct FakeHttp {
        pub child: Child,
        pub url: String,
    }

    impl Drop for FakeHttp {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    pub fn start(flags: &[&str]) -> Option<FakeHttp> {
        let (node, script) = crate::agent::mcp::stdio::tests::fake_server()?;
        let program = crate::agent::mcp::stdio::resolve(&node, &crate::agent::mcp::stdio::search_path(), &if cfg!(windows) { vec![".exe".into()] } else { vec![] })?;
        let mut child = Command::new(program).arg(script).arg("--http").args(flags).stdin(Pipe::piped()).stdout(Pipe::piped()).stderr(Pipe::null()).spawn().ok()?;
        let mut line = String::new();
        BufReader::new(child.stdout.as_mut()?).read_line(&mut line).ok()?;
        let port = line.trim().strip_prefix("PORT ")?.to_string();
        Some(FakeHttp { child, url: format!("http://127.0.0.1:{port}/mcp") })
    }

    fn wait() -> Wait<'static> {
        Wait::new(Duration::from_secs(10), None)
    }

    #[test]
    fn header_values_and_param_headers() {
        assert_eq!(header_value("tools/call"), "tools/call");
        assert_eq!(header_value("a b"), "a b");
        assert_eq!(header_value("日本"), format!("=?base64?{}?=", STANDARD.encode("日本")));
        assert_eq!(header_value(" lead"), "=?base64?IGxlYWQ=?=");
        assert_eq!(header_value("line\nbreak"), format!("=?base64?{}?=", STANDARD.encode("line\nbreak")));
        // Something that looks encoded already is encoded again, so it can't be misread.
        assert_eq!(header_value("=?base64?eA==?="), format!("=?base64?{}?=", STANDARD.encode("=?base64?eA==?=")));
        let s = json!({ "type": "object", "properties": {
            "region": { "type": "string", "x-mcp-header": "Region" },
            "count": { "type": "integer", "x-mcp-header": "Count" },
            "loud": { "type": "boolean", "x-mcp-header": "Loud" },
            "plain": { "type": "string" },
        } });
        let names = param_headers(&s).unwrap();
        assert_eq!(names.len(), 3);
        let vals = param_values(&names, &json!({ "region": "東京", "count": 3, "loud": false, "plain": "x" }));
        assert!(vals.contains(&("Mcp-Param-Region".into(), header_value("東京"))));
        assert!(vals.contains(&("Mcp-Param-Count".into(), "3".into())));
        assert!(vals.contains(&("Mcp-Param-Loud".into(), "false".into())));
        assert_eq!(param_values(&names, &json!({ "region": null })), vec![]);
        // Invalid ones make the whole tool invalid.
        for bad in [
            json!({ "properties": { "a": { "type": "string", "x-mcp-header": "Bad Header" } } }),
            json!({ "properties": { "a": { "type": "string", "x-mcp-header": "" } } }),
            json!({ "properties": { "a": { "type": "number", "x-mcp-header": "N" } } }),
            json!({ "properties": { "a": { "type": "string", "x-mcp-header": "X" }, "b": { "type": "string", "x-mcp-header": "x" } } }),
            json!({ "properties": { "a": { "type": "object", "properties": { "b": { "type": "string", "x-mcp-header": "B" } } } } }),
            json!({ "properties": { "a": { "type": "array", "items": { "type": "string", "x-mcp-header": "B" } } } }),
            json!({ "anyOf": [{ "properties": { "a": { "type": "string", "x-mcp-header": "A" } } }] }),
        ] {
            assert!(param_headers(&bad).is_err(), "{bad}");
        }
        assert_eq!(param_headers(&json!({ "type": "object" })).unwrap(), vec![]);
    }

    #[test]
    fn remote_servers_of_both_eras() {
        for flags in [&["--modern"][..], &["--modern", "--sse"], &["--legacy"], &["--legacy", "--session"], &["--legacy", "--session", "--sse"]] {
            let Some(fake) = start(flags) else { return eprintln!("no node: skipped") };
            let mut c = Client::connect(Box::new(Http::new(&fake.url, None)), &wait()).unwrap_or_else(|e| panic!("{flags:?}: {e:?}"));
            assert_eq!(c.era == Era::Modern, flags[0] == "--modern", "{flags:?}");
            let tools = c.list_tools(&wait()).unwrap();
            assert!(tools.len() > 8, "{flags:?}");
            let r = c.call_tool("add_note", &json!({ "text": "café ☕" }), &wait()).unwrap();
            assert_eq!(r["content"][0]["text"], "Added note 1: café ☕", "{flags:?}");
            let r = c.call_tool("delete_note", &json!({ "id": 7 }), &wait()).unwrap();
            assert_eq!(r["isError"], true);
            assert!(matches!(c.call_tool("nope", &json!({}), &wait()), Err(RpcError::Server { code: -32602, .. })));
        }
    }

    #[test]
    fn param_headers_reach_a_2026_server() {
        let Some(fake) = start(&["--modern"]) else { return };
        let mut c = Client::connect(Box::new(Http::new(&fake.url, None)), &wait()).unwrap();
        let tools = c.list_tools(&wait()).unwrap();
        let regional = tools.iter().find(|t| t["name"] == "regional").unwrap();
        let names = param_headers(&regional["inputSchema"]).unwrap();
        let args = json!({ "region": "東京", "count": 2, "loud": true });
        let mut w = wait();
        w.headers = param_values(&names, &args);
        let r = c.call_tool("regional", &args, &w).unwrap();
        let seen: Value = serde_json::from_str(r["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(seen["mcp-param-count"], "2");
        assert_eq!(seen["mcp-param-loud"], "true");
        assert_eq!(seen["mcp-param-region"], header_value("東京"));
        // Without them the server refuses the call (the headers must mirror the arguments).
        assert!(matches!(c.call_tool("regional", &args, &wait()), Err(RpcError::Server { code: -32020, .. })));
        // A tool's name that isn't ASCII still matches its header.
        assert!(param_headers(&tools.iter().find(|t| t["name"] == "bad_header").unwrap()["inputSchema"]).is_err());
    }

    #[test]
    fn a_forgotten_session_and_stopped_calls() {
        let Some(fake) = start(&["--legacy", "--session"]) else { return };
        let mut c = Client::connect(Box::new(Http::new(&fake.url, None)), &wait()).unwrap();
        c.call_tool("expire_session", &json!({}), &wait()).unwrap();
        assert_eq!(c.call_tool("add_note", &json!({ "text": "x" }), &wait()), Err(RpcError::SessionExpired));
        // A stopped call returns at once; a 2025 server is told with a notification.
        let mut c = Client::connect(Box::new(Http::new(&fake.url, None)), &wait()).unwrap();
        let started = Instant::now();
        assert_eq!(c.call_tool("slow", &json!({ "ms": 3000 }), &Wait::new(Duration::from_millis(300), None)), Err(RpcError::Timeout));
        assert!(started.elapsed() < Duration::from_secs(1));
        let r = c.call_tool("cancelled_count", &json!({}), &wait()).unwrap();
        assert_eq!(r["content"][0]["text"], "1");
        // A 2026 server streaming its answer sees the stream close.
        let Some(fake) = start(&["--modern", "--sse"]) else { return };
        let mut c = Client::connect(Box::new(Http::new(&fake.url, None)), &wait()).unwrap();
        let cancel = AtomicBool::new(true);
        assert_eq!(c.call_tool("slow", &json!({ "ms": 3000 }), &Wait::new(Duration::from_secs(5), Some(&cancel))), Err(RpcError::Cancelled));
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let r = c.call_tool("cancelled_count", &json!({}), &wait()).unwrap();
            if r["content"][0]["text"] == "1" {
                break;
            }
            assert!(Instant::now() < deadline, "the server never saw the stream close");
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    #[test]
    fn a_server_behind_sign_in_says_so() {
        let Some(fake) = start(&["--modern", "--auth"]) else { return };
        match Client::connect(Box::new(Http::new(&fake.url, None)), &wait()) {
            Err(RpcError::Auth { www_authenticate }) => assert!(www_authenticate.contains("resource_metadata=")),
            other => panic!("{:?}", other.err()),
        }
        // A wrong token is the same.
        assert!(matches!(Client::connect(Box::new(Http::new(&fake.url, Some("Bearer nope".into()))), &wait()), Err(RpcError::Auth { .. })));
        // Nothing listening.
        let dead = Http::new("http://127.0.0.1:9/mcp", None);
        assert!(matches!(Client::connect(Box::new(dead), &wait()), Err(RpcError::Closed(_))));
    }
}
