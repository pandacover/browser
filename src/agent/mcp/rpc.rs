//! The protocol over any transport, for servers of both eras:
//!
//! - **2026-07-28** (the current revision): stateless. No `initialize`; every request carries
//!   `params._meta` with the protocol version and the client's capabilities, and
//!   `server/discover` says what the server supports.
//! - **2025-11-25 and before**: `initialize`, then `notifications/initialized`, and over HTTP an
//!   `Mcp-Session-Id`.
//!
//! A client that talks to both probes with `server/discover` first. Any error or no answer
//! means an older server, so it falls back to `initialize` (the spec says the fallback must not
//! depend on one error code).

use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use serde_json::{Value, json};

/// The revision this client speaks first.
pub const MODERN: &str = "2026-07-28";
/// Older revisions it still speaks, newest first (offered in `initialize`).
pub const LEGACY: [&str; 3] = ["2025-11-25", "2025-06-18", "2025-03-26"];
/// How long a server gets to answer `server/discover` before it's taken as an older server.
/// The spec gives no number ("a reasonable timeout").
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
/// Most pages of `tools/list` read (a server that keeps paging is cut off).
const MAX_PAGES: usize = 50;

#[derive(Clone, Debug, PartialEq)]
pub enum RpcError {
    Timeout,
    Cancelled,
    /// The server went away (the process ended, or the connection broke), with what it last said.
    Closed(String),
    /// The server answered with a JSON-RPC error.
    Server { code: i64, message: String, data: Value },
    /// An HTTP status with no JSON-RPC error in it.
    Status(u16, String),
    /// The server wants a sign-in (401, or 403 for more scopes), with its `WWW-Authenticate`.
    Auth { www_authenticate: String },
    /// An older HTTP server forgot the session: start again.
    SessionExpired,
    /// Something it sent wasn't JSON-RPC.
    Bad(String),
}

impl RpcError {
    /// For the panel and the model.
    pub fn message(&self) -> String {
        match self {
            RpcError::Timeout => "The server didn't answer in time.".into(),
            RpcError::Cancelled => "Stopped.".into(),
            RpcError::Closed(last) if last.is_empty() => "The server stopped.".into(),
            RpcError::Closed(last) => format!("The server stopped: {last}"),
            RpcError::Server { message, code, .. } => format!("The server said: {} ({code}).", super::super::policy::short(message, 300)),
            RpcError::Status(status, body) if body.is_empty() => format!("The server answered {status}."),
            RpcError::Status(status, body) => format!("The server answered {status}: {}", super::super::policy::short(body, 200)),
            RpcError::Auth { .. } => "The server needs a sign-in.".into(),
            RpcError::SessionExpired => "The server ended the session.".into(),
            RpcError::Bad(what) => format!("The server sent something unexpected ({what})."),
        }
    }
}

/// How long a request may take, and what stops it early.
pub struct Wait<'a> {
    pub timeout: Duration,
    pub cancel: Option<&'a AtomicBool>,
    /// Extra HTTP headers for this request (`Mcp-Param-…`).
    pub headers: Vec<(String, String)>,
}

impl<'a> Wait<'a> {
    pub fn new(timeout: Duration, cancel: Option<&'a AtomicBool>) -> Wait<'a> {
        Wait { timeout, cancel, headers: Vec::new() }
    }

    pub fn deadline(&self) -> Instant {
        Instant::now() + self.timeout
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.is_some_and(|c| c.load(Ordering::Relaxed))
    }
}

/// Where JSON-RPC messages go: a local process (`stdio.rs`) or a URL (`http.rs`).
pub trait Transport: Send {
    /// Send a request and wait for the message that answers it (with the same id). Requests the
    /// server makes meanwhile are answered by the transport (`answer_server_request`).
    fn request(&mut self, msg: &Value, wait: &Wait) -> Result<Value, RpcError>;
    fn notify(&mut self, msg: &Value) -> Result<(), RpcError>;
    /// The revision agreed on, for the transport's headers. `modern` is 2026-07-28 or later.
    fn set_protocol(&mut self, version: &str, modern: bool);
    /// Over HTTP a 2026 request is cancelled by closing its stream, which the transport does on
    /// its own; everything else needs `notifications/cancelled`.
    fn cancels_by_closing(&self) -> bool;
    /// Stop the server (a process) or end the session (a URL).
    fn close(&mut self);
}

/// The `_meta` every 2026 request carries.
pub fn request_meta() -> Value {
    json!({
        "io.modelcontextprotocol/protocolVersion": MODERN,
        "io.modelcontextprotocol/clientCapabilities": {},
        "io.modelcontextprotocol/clientInfo": client_info(),
    })
}

fn client_info() -> Value {
    json!({ "name": "browser-agent", "version": env!("CARGO_PKG_VERSION") })
}

/// A request: in the 2026 revision with `_meta` added to its params.
pub fn request(id: u64, method: &str, params: Value, modern: bool) -> Value {
    let mut params = if params.is_object() { params } else { json!({}) };
    if modern {
        params["_meta"] = request_meta();
    }
    json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
}

pub fn notification(method: &str, params: Value) -> Value {
    if params.is_null() { json!({ "jsonrpc": "2.0", "method": method }) } else { json!({ "jsonrpc": "2.0", "method": method, "params": params }) }
}

/// The result of a response, or its error.
pub fn result_of(msg: &Value) -> Result<Value, RpcError> {
    if let Some(e) = msg.get("error") {
        return Err(RpcError::Server {
            code: e["code"].as_i64().unwrap_or(0),
            message: e["message"].as_str().unwrap_or("(no message)").to_string(),
            data: e.get("data").cloned().unwrap_or(Value::Null),
        });
    }
    match msg.get("result") {
        Some(r) if r.is_object() => Ok(r.clone()),
        _ => Err(RpcError::Bad("a response with no result".into())),
    }
}

/// What a message from the server is.
#[derive(Debug, PartialEq)]
pub enum Incoming {
    /// The answer to a request of ours (by id).
    Response(Value),
    /// The server asks something of us: answer this.
    Request(Value),
    Notification,
    Invalid,
}

pub fn classify(msg: &Value) -> Incoming {
    let has_id = msg.get("id").is_some_and(|i| i.is_string() || i.is_number());
    match (msg.get("method").and_then(Value::as_str), has_id) {
        (Some(_), true) => Incoming::Request(msg.clone()),
        (Some(_), false) => Incoming::Notification,
        (None, true) if msg.get("result").is_some() || msg.get("error").is_some() => Incoming::Response(msg.clone()),
        _ => Incoming::Invalid,
    }
}

/// Our answer to a request from the server: `ping` is answered, anything else (sampling,
/// roots, elicitation) isn't something this client offers.
pub fn answer_server_request(req: &Value) -> Value {
    let id = req["id"].clone();
    match req["method"].as_str() {
        Some("ping") => json!({ "jsonrpc": "2.0", "id": id, "result": {} }),
        _ => json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": "Method not found" } }),
    }
}

/// Whether a message answers request `id`.
pub fn answers(msg: &Value, id: u64) -> bool {
    msg["id"].as_u64() == Some(id) || msg["id"].as_str() == Some(id.to_string().as_str())
}

#[derive(Clone, Debug, PartialEq)]
pub enum Era {
    Modern,
    Legacy(String),
}

/// A server, once the handshake is done. (Its name and `instructions` aren't kept: the user
/// names the server, and instructions would be the server's text in the system prompt.)
pub struct Client {
    transport: Box<dyn Transport>,
    pub era: Era,
    next_id: u64,
}

impl Client {
    /// Find out which revision the server speaks, and start talking.
    pub fn connect(mut transport: Box<dyn Transport>, wait: &Wait) -> Result<Client, RpcError> {
        transport.set_protocol(MODERN, true);
        let probe = Wait { timeout: wait.timeout.min(PROBE_TIMEOUT), cancel: wait.cancel, headers: vec![] };
        let mut next_id = 1;
        let discovered = transport.request(&request(next_id, "server/discover", json!({}), true), &probe).and_then(|m| result_of(&m));
        next_id += 1;
        match discovered {
            Ok(r) if r["supportedVersions"].as_array().is_some_and(|v| v.iter().any(|x| x == MODERN)) => {
                return Ok(Client {
                    transport,
                    era: Era::Modern,
                    next_id,
                });
            }
            // These aren't about the revision: no fallback helps.
            Err(e @ (RpcError::Auth { .. } | RpcError::Cancelled | RpcError::Closed(_))) => return Err(e),
            _ => {}
        }
        transport.set_protocol(LEGACY[0], false);
        let params = json!({ "protocolVersion": LEGACY[0], "capabilities": {}, "clientInfo": client_info() });
        let init = transport.request(&request(next_id, "initialize", params, false), wait).and_then(|m| result_of(&m))?;
        next_id += 1;
        let version = init["protocolVersion"].as_str().unwrap_or_default();
        if !LEGACY.contains(&version) {
            transport.close();
            return Err(RpcError::Bad(format!("protocol version \"{}\" isn't one this browser speaks", super::super::policy::short(version, 40))));
        }
        transport.set_protocol(version, false);
        transport.notify(&notification("notifications/initialized", Value::Null))?;
        Ok(Client {
            transport,
            era: Era::Legacy(version.to_string()),
            next_id,
        })
    }

    fn modern(&self) -> bool {
        self.era == Era::Modern
    }

    /// One request; on a cancel or a timeout the server is told (or, over 2026 HTTP, its stream
    /// is closed).
    pub fn call(&mut self, method: &str, params: Value, wait: &Wait) -> Result<Value, RpcError> {
        let id = self.next_id;
        self.next_id += 1;
        let msg = request(id, method, params, self.modern());
        match self.transport.request(&msg, wait) {
            Ok(m) => result_of(&m),
            Err(e @ (RpcError::Cancelled | RpcError::Timeout)) => {
                if !self.transport.cancels_by_closing() {
                    let reason = if e == RpcError::Cancelled { "The user stopped it." } else { "Timed out." };
                    let _ = self.transport.notify(&notification("notifications/cancelled", json!({ "requestId": id, "reason": reason })));
                }
                Err(e)
            }
            Err(e) => Err(e),
        }
    }

    /// Every tool, following `nextCursor`.
    pub fn list_tools(&mut self, wait: &Wait) -> Result<Vec<Value>, RpcError> {
        let deadline = wait.deadline();
        let mut tools = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let params = match &cursor {
                Some(c) => json!({ "cursor": c }),
                None => json!({}),
            };
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(RpcError::Timeout);
            }
            let page = self.call("tools/list", params, &Wait { timeout: left, cancel: wait.cancel, headers: vec![] })?;
            tools.extend(page["tools"].as_array().cloned().unwrap_or_default());
            match page["nextCursor"].as_str() {
                Some(c) if !c.is_empty() && cursor.as_deref() != Some(c) => cursor = Some(c.to_string()),
                _ => return Ok(tools),
            }
        }
        Ok(tools)
    }

    pub fn call_tool(&mut self, name: &str, arguments: &Value, wait: &Wait) -> Result<Value, RpcError> {
        self.call("tools/call", json!({ "name": name, "arguments": arguments }), wait)
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.transport.close();
    }
}

#[cfg(test)]
pub mod tests {
    use std::{
        collections::VecDeque,
        sync::{Arc, Mutex},
    };

    use super::*;

    /// A transport that answers from a script, and records what was sent.
    pub struct Scripted {
        pub sent: Arc<Mutex<Vec<Value>>>,
        pub answers: VecDeque<Result<Value, RpcError>>,
        pub by_closing: bool,
        pub protocol: Arc<Mutex<String>>,
    }

    impl Scripted {
        pub fn new(answers: Vec<Result<Value, RpcError>>) -> (Scripted, Arc<Mutex<Vec<Value>>>) {
            let sent = Arc::new(Mutex::new(Vec::new()));
            (Scripted { sent: sent.clone(), answers: answers.into(), by_closing: false, protocol: Arc::default() }, sent)
        }
    }

    impl Transport for Scripted {
        fn request(&mut self, msg: &Value, _: &Wait) -> Result<Value, RpcError> {
            self.sent.lock().unwrap().push(msg.clone());
            let id = msg["id"].clone();
            self.answers.pop_front().unwrap_or(Err(RpcError::Timeout)).map(|mut r| {
                r["jsonrpc"] = json!("2.0");
                r["id"] = id;
                r
            })
        }
        fn notify(&mut self, msg: &Value) -> Result<(), RpcError> {
            self.sent.lock().unwrap().push(msg.clone());
            Ok(())
        }
        fn set_protocol(&mut self, version: &str, _: bool) {
            *self.protocol.lock().unwrap() = version.into();
        }
        fn cancels_by_closing(&self) -> bool {
            self.by_closing
        }
        fn close(&mut self) {}
    }

    fn wait() -> Wait<'static> {
        Wait::new(Duration::from_secs(1), None)
    }

    fn methods(sent: &Arc<Mutex<Vec<Value>>>) -> Vec<String> {
        sent.lock().unwrap().iter().map(|m| m["method"].as_str().unwrap_or_default().to_string()).collect()
    }

    #[test]
    fn a_2026_server_is_found_by_discover() {
        let (t, sent) = Scripted::new(vec![
            Ok(json!({ "result": { "supportedVersions": ["2025-11-25", MODERN], "capabilities": { "tools": {} }, "ttlMs": 0, "cacheScope": "private", "resultType": "complete",
                "_meta": { "io.modelcontextprotocol/serverInfo": { "name": "notes", "version": "1" } } } })),
            Ok(json!({ "result": { "tools": [{ "name": "a" }], "nextCursor": "p2" } })),
            Ok(json!({ "result": { "tools": [{ "name": "b" }] } })),
        ]);
        let mut c = Client::connect(Box::new(t), &wait()).unwrap();
        assert_eq!(c.era, Era::Modern);
        let tools = c.list_tools(&wait()).unwrap();
        assert_eq!(tools.len(), 2);
        let sent = sent.lock().unwrap();
        // Every request carries the revision and capabilities in _meta; never initialize.
        for m in sent.iter() {
            assert_eq!(m["params"]["_meta"]["io.modelcontextprotocol/protocolVersion"], MODERN, "{m}");
            assert!(m["params"]["_meta"]["io.modelcontextprotocol/clientCapabilities"].is_object());
            assert_eq!(m["params"]["_meta"]["io.modelcontextprotocol/clientInfo"]["name"], "browser-agent");
        }
        assert_eq!(sent[2]["params"]["cursor"], "p2");
        let ids: Vec<_> = sent.iter().map(|m| m["id"].as_u64().unwrap()).collect();
        assert_eq!(ids, [1, 2, 3]);
    }

    #[test]
    fn older_servers_get_initialize_whatever_discover_says() {
        for probe in [
            Err(RpcError::Server { code: -32601, message: "Method not found".into(), data: Value::Null }),
            Err(RpcError::Timeout),
            Err(RpcError::Status(400, String::new())),
            Err(RpcError::Server { code: -32022, message: "Unsupported".into(), data: json!({ "supported": ["2025-11-25"] }) }),
            Ok(json!({ "result": { "supportedVersions": ["2025-11-25"] } })),
        ] {
            let (t, sent) = Scripted::new(vec![
                probe,
                Ok(json!({ "result": { "protocolVersion": "2025-06-18", "capabilities": {}, "serverInfo": { "name": "old" } } })),
                Ok(json!({ "result": { "tools": [] } })),
            ]);
            let protocol = t.protocol.clone();
            let mut c = Client::connect(Box::new(t), &wait()).unwrap();
            assert_eq!(c.era, Era::Legacy("2025-06-18".into()));
            assert_eq!(*protocol.lock().unwrap(), "2025-06-18");
            c.list_tools(&wait()).unwrap();
            assert_eq!(methods(&sent), ["server/discover", "initialize", "notifications/initialized", "tools/list"]);
            let sent = sent.lock().unwrap();
            assert_eq!(sent[1]["params"]["protocolVersion"], LEGACY[0]);
            assert!(sent[1]["params"].get("_meta").is_none() && sent[3]["params"].get("_meta").is_none());
            assert!(sent[2].get("id").is_none(), "a notification has no id");
        }
    }

    #[test]
    fn handshakes_that_cannot_work() {
        // A sign-in, a stop or a dead server ends it at once, without trying initialize.
        for e in [RpcError::Auth { www_authenticate: "Bearer".into() }, RpcError::Cancelled, RpcError::Closed("boom".into())] {
            let (t, sent) = Scripted::new(vec![Err(e.clone())]);
            assert_eq!(Client::connect(Box::new(t), &wait()).err(), Some(e));
            assert_eq!(methods(&sent), ["server/discover"]);
        }
        // A revision this client doesn't speak.
        let (t, _) = Scripted::new(vec![Err(RpcError::Timeout), Ok(json!({ "result": { "protocolVersion": "2024-11-05" } }))]);
        assert!(matches!(Client::connect(Box::new(t), &wait()), Err(RpcError::Bad(m)) if m.contains("2024-11-05")));
    }

    #[test]
    fn stopped_calls_tell_the_server() {
        let probe = || Ok(json!({ "result": { "supportedVersions": [MODERN] } }));
        let (t, sent) = Scripted::new(vec![probe(), Err(RpcError::Cancelled)]);
        let mut c = Client::connect(Box::new(t), &wait()).unwrap();
        assert_eq!(c.call_tool("slow", &json!({}), &wait()), Err(RpcError::Cancelled));
        let sent = sent.lock().unwrap();
        assert_eq!(sent[1]["params"]["name"], "slow");
        assert_eq!(sent[2]["method"], "notifications/cancelled");
        assert_eq!(sent[2]["params"]["requestId"], sent[1]["id"]);
        drop(sent);
        // Over 2026 HTTP closing the stream is the cancel: nothing more is sent.
        let (mut t, sent) = Scripted::new(vec![probe(), Err(RpcError::Timeout)]);
        t.by_closing = true;
        let mut c = Client::connect(Box::new(t), &wait()).unwrap();
        assert_eq!(c.call_tool("slow", &json!({}), &wait()), Err(RpcError::Timeout));
        assert_eq!(methods(&sent), ["server/discover", "tools/call"]);
    }

    #[test]
    fn messages_are_told_apart() {
        assert!(matches!(classify(&json!({ "jsonrpc": "2.0", "id": 3, "result": {} })), Incoming::Response(_)));
        assert!(matches!(classify(&json!({ "jsonrpc": "2.0", "id": "a", "method": "ping" })), Incoming::Request(_)));
        assert_eq!(classify(&json!({ "jsonrpc": "2.0", "method": "notifications/progress" })), Incoming::Notification);
        assert_eq!(classify(&json!({ "jsonrpc": "2.0", "id": null, "result": {} })), Incoming::Invalid);
        assert_eq!(answer_server_request(&json!({ "id": 9, "method": "ping" }))["result"], json!({}));
        assert_eq!(answer_server_request(&json!({ "id": 9, "method": "sampling/createMessage" }))["error"]["code"], -32601);
        assert!(answers(&json!({ "id": 4 }), 4) && answers(&json!({ "id": "4" }), 4) && !answers(&json!({ "id": 5 }), 4));
        assert!(matches!(result_of(&json!({ "error": { "code": -32602, "message": "bad" } })), Err(RpcError::Server { code: -32602, .. })));
        assert!(matches!(result_of(&json!({ "result": 3 })), Err(RpcError::Bad(_))));
        // A cursor that repeats stops the paging.
        let (t, _) = Scripted::new(vec![
            Ok(json!({ "result": { "supportedVersions": [MODERN] } })),
            Ok(json!({ "result": { "tools": [{ "name": "a" }], "nextCursor": "same" } })),
            Ok(json!({ "result": { "tools": [{ "name": "b" }], "nextCursor": "same" } })),
        ]);
        let mut c = Client::connect(Box::new(t), &wait()).unwrap();
        assert_eq!(c.list_tools(&wait()).unwrap().len(), 2);
    }
}
