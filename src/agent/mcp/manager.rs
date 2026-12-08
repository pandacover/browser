//! The connected servers, as the browser sees them: each one's status and tools, and its
//! connection, shared with the worker threads that list and call tools. Everything that waits
//! on a server (starting it, the handshake, a listing, a call, a sign-in) runs on a worker
//! thread and reports back through `post` as `WorkerEvent::Mcp`.
//!
//! A connection is made on first use and kept. If the server went away it's made again on
//! the next use (a listing retries at once; a call doesn't, since it may have done something).
//! Secrets are read from the credential store here, on the worker thread, and only ever go to
//! the transport.

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use serde_json::{Value, json};

use super::{
    Kind, ServerConfig, ToolSpec,
    auth::{self, Secret},
    http::{self as mcp_http, Http},
    parse_tools,
    rpc::{Client, RpcError, Wait},
    stdio::Stdio,
};
use crate::agent::{
    creds, google,
    oauth::RefreshError,
    types::ToolOutput,
    worker::{Post, WorkerEvent},
};

/// A handshake or listing may take this long (a local server started with `npx` may first
/// download itself).
const CONNECT_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    /// Not connected yet.
    Idle,
    Connecting,
    Ready,
    /// The server wants a sign-in (its `WWW-Authenticate`, which says where).
    NeedsSignIn(String),
    SigningIn,
    Failed(String),
}

impl Status {
    pub fn name(&self) -> &'static str {
        match self {
            Status::Idle => "idle",
            Status::Connecting => "connecting",
            Status::Ready => "ready",
            Status::NeedsSignIn(_) => "signin",
            Status::SigningIn => "signingIn",
            Status::Failed(_) => "failed",
        }
    }
}

/// Why a connection couldn't be made.
#[derive(Clone, Debug, PartialEq)]
pub enum Failure {
    SignIn(String),
    Failed(String),
}

pub enum Event {
    Listed { server: String, generation: u64, result: Result<Vec<Value>, Failure> },
    /// `text`: what the step says now, if not the usual; `undo`: how to put it back (Google).
    Called { run: u64, call_id: String, output: ToolOutput, is_error: bool, text: Option<String>, undo: Option<google::Inverse> },
    /// A sign-in page to open in a sign-in tab.
    SignInPage { server: String, url: String },
    SignedIn { server: String, result: Result<(), String> },
    /// A Google undo didn't go through.
    UndoFailed(String),
}

type Conn = Arc<Mutex<Option<Client>>>;

pub struct ServerState {
    pub status: Status,
    /// Its tools from the last listing (not yet named for a chat).
    pub tools: Vec<ToolSpec>,
    /// Tools left out (a schema that isn't an object, invalid headers).
    pub skipped: Vec<String>,
    generation: u64,
    listing: bool,
    conn: Conn,
}

impl Default for ServerState {
    fn default() -> Self {
        ServerState { status: Status::Idle, tools: Vec::new(), skipped: Vec::new(), generation: 0, listing: false, conn: Arc::new(Mutex::new(None)) }
    }
}

#[derive(Default)]
pub struct Manager {
    pub states: HashMap<String, ServerState>,
}

impl Manager {
    pub fn state(&self, id: &str) -> Option<&ServerState> {
        self.states.get(id)
    }

    /// List `cfg`'s tools (connecting first if needed), unless a listing is already going.
    pub fn refresh(&mut self, cfg: &ServerConfig, post: Post) {
        let st = self.states.entry(cfg.id.clone()).or_default();
        if st.listing || !cfg.enabled {
            return;
        }
        st.listing = true;
        st.generation += 1;
        if st.status != Status::Ready {
            st.status = Status::Connecting;
        }
        let (generation, conn, cfg) = (st.generation, st.conn.clone(), cfg.clone());
        std::thread::spawn(move || {
            let result = list(&cfg, &conn);
            post(WorkerEvent::Mcp(Event::Listed { server: cfg.id.clone(), generation, result }));
        });
    }

    /// Whether any listing is still going (a new chat waits for them, a while).
    pub fn listing(&self) -> bool {
        self.states.values().any(|s| s.listing)
    }

    /// A listing came back. Returns true if it was the latest for its server.
    pub fn on_listed(&mut self, server: &str, generation: u64, result: Result<Vec<Value>, Failure>, cfg: Option<&ServerConfig>) -> bool {
        let Some(st) = self.states.get_mut(server).filter(|s| s.generation == generation) else { return false };
        st.listing = false;
        let Some(cfg) = cfg else { return false };
        match result {
            Ok(raw) => {
                let (tools, skipped) = tools_for(cfg, &raw);
                st.tools = tools;
                st.skipped = skipped;
                st.status = Status::Ready;
            }
            Err(Failure::SignIn(www)) => {
                st.tools.clear();
                st.status = Status::NeedsSignIn(www);
            }
            Err(Failure::Failed(m)) => {
                st.status = Status::Failed(m);
            }
        }
        true
    }

    /// Stop using a server (turned off, removed, or its settings or sign-in changed): its
    /// connection closes (a local server is stopped) on a worker thread, since that may wait.
    pub fn disconnect(&mut self, id: &str) {
        if let Some(mut st) = self.states.remove(id) {
            st.generation += 1;
            let conn = st.conn.clone();
            std::thread::spawn(move || drop(conn.lock().unwrap_or_else(|e| e.into_inner()).take()));
        }
    }

    /// The browser is quitting: stop every local server (closing its stdin, then ending it),
    /// all at once, for a few seconds at most.
    pub fn shutdown(&mut self) {
        let threads: Vec<_> = self
            .states
            .drain()
            .map(|(_, st)| std::thread::spawn(move || drop(st.conn.lock().unwrap_or_else(|e| e.into_inner()).take())))
            .collect();
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        for t in threads {
            while !t.is_finished() && std::time::Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }

    /// Call a tool; the result comes back as `Event::Called`.
    pub fn call(&mut self, cfg: &ServerConfig, spec: &ToolSpec, input: Value, run: u64, call_id: String, cancel: Arc<AtomicBool>, post: Post) {
        let conn = self.states.entry(cfg.id.clone()).or_default().conn.clone();
        let (cfg, spec) = (cfg.clone(), spec.clone());
        std::thread::spawn(move || {
            let (output, is_error, text, undo) = match cfg.kind {
                Kind::Google => google::Session::google().call(&spec, &input, cancel),
                _ => {
                    let (output, is_error) = call(&cfg, &spec, &input, &conn, &cancel);
                    (output, is_error, None, None)
                }
            };
            post(WorkerEvent::Mcp(Event::Called { run, call_id, output, is_error, text, undo }));
        });
    }

    /// Sign in to a remote server: opens its page (`Event::SignInPage`), then waits for it.
    pub fn sign_in(&mut self, cfg: &ServerConfig, cancel: Arc<AtomicBool>, post: Post) {
        if cfg.kind == Kind::Google {
            self.states.entry(cfg.id.clone()).or_default().status = Status::SigningIn;
            let id = cfg.id.clone();
            std::thread::spawn(move || {
                let page = |url| post(WorkerEvent::Mcp(Event::SignInPage { server: id.clone(), url }));
                let result = google::Session::google().sign_in(&cancel, page);
                if !cancel.load(Ordering::Relaxed) {
                    post(WorkerEvent::Mcp(Event::SignedIn { server: id, result }));
                }
            });
            return;
        }
        let Kind::Remote { url } = &cfg.kind else { return };
        let st = self.states.entry(cfg.id.clone()).or_default();
        let www = match &st.status {
            Status::NeedsSignIn(w) => w.clone(),
            _ => String::new(),
        };
        st.status = Status::SigningIn;
        let (id, url) = (cfg.id.clone(), url.clone());
        std::thread::spawn(move || {
            let result = sign_in(&id, &url, &www, &cancel, post);
            if !cancel.load(Ordering::Relaxed) {
                post(WorkerEvent::Mcp(Event::SignedIn { server: id, result }));
            }
        });
    }

    /// The panel's view of each server.
    pub fn to_json(&self, servers: &[ServerConfig]) -> Vec<Value> {
        servers
            .iter()
            .map(|cfg| {
                let st = self.states.get(&cfg.id);
                let status = st.map_or(Status::Idle, |s| s.status.clone());
                // A sign-in shows even while it's off (Google is, until it's connected).
                let shown = cfg.enabled || status == Status::SigningIn;
                let status = if shown { status } else { Status::Idle };
                let mut v = cfg.to_json();
                v["status"] = json!(if shown { status.name() } else { "off" });
                v["error"] = json!(match &status {
                    Status::Failed(m) => m.clone(),
                    _ => String::new(),
                });
                let tools = st.map(|s| s.tools.as_slice()).unwrap_or_default();
                v["tools"] = tools
                    .iter()
                    .map(|t| json!({ "name": t.tool, "title": t.title, "on": !cfg.disabled_tools.contains(&t.tool), "readOnly": t.read_only, "destructive": t.destructive }))
                    .collect();
                v["toolCount"] = json!(tools.iter().filter(|t| !cfg.disabled_tools.contains(&t.tool)).count());
                v["skipped"] = json!(st.map(|s| s.skipped.clone()).unwrap_or_default());
                v
            })
            .collect()
    }
}

/// A listing's tools for the chat: object schemas only, and over HTTP no invalid
/// `x-mcp-header` (the spec says such tools must be left out).
pub fn tools_for(cfg: &ServerConfig, raw: &[Value]) -> (Vec<ToolSpec>, Vec<String>) {
    let remote = matches!(cfg.kind, Kind::Remote { .. });
    let (ok, bad): (Vec<&Value>, Vec<&Value>) = raw.iter().partition(|t| !remote || mcp_http::param_headers(&t["inputSchema"]).is_ok());
    let ok: Vec<Value> = ok.into_iter().cloned().collect();
    let (tools, mut skipped) = parse_tools(&cfg.id, &cfg.name, &ok);
    skipped.extend(bad.iter().filter_map(|t| t["name"].as_str().map(str::to_string)));
    (tools, skipped)
}

fn failed(e: RpcError) -> Failure {
    match e {
        RpcError::Auth { www_authenticate } => Failure::SignIn(www_authenticate),
        e => Failure::Failed(e.message()),
    }
}

/// Connect: start a local server with its environment, or reach a remote one with its token
/// (refreshed first if it's due, and once more if the server turns it down).
fn connect(cfg: &ServerConfig) -> Result<Client, Failure> {
    let wait = Wait::new(CONNECT_TIMEOUT, None);
    match &cfg.kind {
        Kind::Local { command, args, env } => {
            let env: Vec<(String, String)> = env.iter().filter_map(|n| creds::load(&super::env_secret_name(&cfg.id, n)).map(|v| (n.clone(), v))).collect();
            let t = Stdio::spawn(command, args, &env).map_err(Failure::Failed)?;
            Client::connect(Box::new(t), &wait).map_err(failed)
        }
        Kind::Google => Err(Failure::Failed("Google isn't a server to connect to.".into())),
        Kind::Remote { url } => {
            let mut secret = Secret::load(&cfg.id);
            let mut refreshed = false;
            loop {
                if let Secret::OAuth { client, tokens } = &secret {
                    if tokens.needs_refresh() && !refreshed {
                        refreshed = true;
                        secret = match auth::refresh(&cfg.id, client, tokens) {
                            Ok(t) => Secret::OAuth { client: client.clone(), tokens: t },
                            Err(RefreshError::SignedOut) => return Err(Failure::SignIn(String::new())),
                            Err(RefreshError::Failed(m)) => return Err(Failure::Failed(format!("Couldn't renew the sign-in: {m}"))),
                        };
                    }
                }
                match Client::connect(Box::new(Http::new(url, secret.authorization())), &wait) {
                    // A token turned down before it expired: renew it once.
                    Err(RpcError::Auth { .. }) if !refreshed && matches!(secret, Secret::OAuth { .. }) => {
                        if let Secret::OAuth { tokens, .. } = &mut secret {
                            tokens.expires_at = 0;
                        }
                    }
                    r => return r.map_err(failed),
                }
            }
        }
    }
}

fn list(cfg: &ServerConfig, conn: &Conn) -> Result<Vec<Value>, Failure> {
    if cfg.kind == Kind::Google {
        return google::Session::google().list();
    }
    let mut slot = conn.lock().unwrap_or_else(|e| e.into_inner());
    for attempt in 0..2 {
        if slot.is_none() {
            *slot = Some(connect(cfg)?);
        }
        let client = slot.as_mut().expect("connected above");
        match client.list_tools(&Wait::new(CONNECT_TIMEOUT, None)) {
            Ok(tools) => return Ok(tools),
            // The server restarted, or forgot the session: once more, from the start.
            Err(RpcError::Closed(_) | RpcError::SessionExpired) if attempt == 0 => *slot = None,
            Err(e) => {
                *slot = None;
                return Err(failed(e));
            }
        }
    }
    unreachable!("the second attempt returns")
}

fn call(cfg: &ServerConfig, spec: &ToolSpec, input: &Value, conn: &Conn, cancel: &Arc<AtomicBool>) -> (ToolOutput, bool) {
    let error = |m: String| (ToolOutput::Text(m), true);
    let mut slot = conn.lock().unwrap_or_else(|e| e.into_inner());
    let mut wait = Wait::new(Duration::from_secs(cfg.timeout_secs), Some(cancel));
    if matches!(cfg.kind, Kind::Remote { .. }) {
        wait.headers = mcp_http::param_values(&mcp_http::param_headers(&spec.input_schema).unwrap_or_default(), input);
    }
    for attempt in 0..2 {
        if cancel.load(Ordering::Relaxed) {
            return error("Stopped.".into());
        }
        if slot.is_none() {
            match connect(cfg) {
                Ok(c) => *slot = Some(c),
                Err(Failure::SignIn(_)) => return error(format!("{} needs the user to sign in again (Tools and connections).", cfg.name)),
                Err(Failure::Failed(m)) => return error(format!("Couldn't reach {}: {m}", cfg.name)),
            }
        }
        let client = slot.as_mut().expect("connected above");
        match client.call_tool(&spec.tool, input, &wait) {
            Ok(result) => return super::call_output(&cfg.name, &spec.title, &result),
            // Nothing ran on a forgotten session: once more on a new one.
            Err(RpcError::SessionExpired) if attempt == 0 => *slot = None,
            Err(e) => {
                if matches!(e, RpcError::Closed(_) | RpcError::SessionExpired | RpcError::Auth { .. }) {
                    *slot = None;
                }
                return error(e.message());
            }
        }
    }
    unreachable!("the second attempt returns")
}

fn sign_in(id: &str, url: &str, www: &str, cancel: &Arc<AtomicBool>, post: Post) -> Result<(), String> {
    let mut www = www.to_string();
    if www.is_empty() {
        // Ask the server what it wants (it may not want a sign-in at all).
        match Client::connect(Box::new(Http::new(url, None)), &Wait::new(CONNECT_TIMEOUT, Some(cancel))) {
            Ok(_) => return Ok(()),
            Err(RpcError::Auth { www_authenticate }) => www = www_authenticate,
            Err(e) => return Err(e.message()),
        }
    }
    let earlier = match Secret::load(id) {
        Secret::OAuth { client, .. } => Some(client),
        _ => None,
    };
    let (pending, client) = auth::begin(url, &www, earlier.as_ref())?;
    post(WorkerEvent::Mcp(Event::SignInPage { server: id.to_string(), url: pending.url.clone() }));
    let tokens = pending.finish(cancel)?;
    creds::save(&super::secret_name(id), &Secret::OAuth { client, tokens }.to_json()).map_err(|e| format!("Couldn't save the sign-in: {e}"))
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;
    use crate::agent::mcp::{DEFAULT_TIMEOUT_SECS, stdio};

    static EVENTS: Mutex<Option<mpsc::Sender<Event>>> = Mutex::new(None);

    fn post(ev: WorkerEvent) {
        if let WorkerEvent::Mcp(e) = ev {
            if let Some(tx) = EVENTS.lock().unwrap().as_ref() {
                let _ = tx.send(e);
            }
        }
    }

    fn local(id: &str, flags: &[&str]) -> Option<ServerConfig> {
        let (node, script) = stdio::tests::fake_server()?;
        let mut args = vec![script.to_string_lossy().into_owned()];
        args.extend(flags.iter().map(|s| s.to_string()));
        Some(ServerConfig {
            id: id.into(),
            name: "Notes".into(),
            kind: Kind::Local { command: node, args, env: vec![] },
            enabled: true,
            disabled_tools: vec![],
            ask_every: false,
            timeout_secs: DEFAULT_TIMEOUT_SECS,
        })
    }

    #[test]
    fn a_server_is_listed_called_restarted_and_stopped() {
        let Some(cfg) = local("mgrtest", &["--modern"]) else { return eprintln!("no node: skipped") };
        let (tx, rx) = mpsc::channel();
        *EVENTS.lock().unwrap() = Some(tx);
        let next = || rx.recv_timeout(Duration::from_secs(20)).unwrap();
        let mut m = Manager::default();
        m.refresh(&cfg, post);
        assert!(m.listing());
        assert_eq!(m.state("mgrtest").unwrap().status, Status::Connecting);
        // A second refresh while one is going does nothing.
        m.refresh(&cfg, post);
        let Event::Listed { server, generation, result } = next() else { panic!() };
        assert!(m.on_listed(&server, generation, result, Some(&cfg)));
        let st = m.state("mgrtest").unwrap();
        assert_eq!(st.status, Status::Ready);
        assert!(st.tools.iter().any(|t| t.tool == "search_notes" && t.read_only));
        assert_eq!(st.skipped, ["text_tool"], "a tool whose input isn't an object");
        // Over stdio x-mcp-header doesn't matter, so "bad_header" stays.
        assert!(st.tools.iter().any(|t| t.tool == "bad_header"));
        let view = m.to_json(&[cfg.clone()]);
        assert_eq!(view[0]["status"], "ready");
        assert_eq!(view[0]["toolCount"], st.tools.len());
        let spec = st.tools.iter().find(|t| t.tool == "add_note").unwrap().clone();
        let cancel = Arc::new(AtomicBool::new(false));
        m.call(&cfg, &spec, json!({ "text": "milk" }), 7, "c1".into(), cancel.clone(), post);
        let Event::Called { run, call_id, output, is_error, text, undo } = next() else { panic!() };
        assert!(text.is_none() && undo.is_none());
        assert_eq!((run, call_id.as_str(), is_error), (7, "c1", false));
        assert!(matches!(&output, ToolOutput::Text(t) if t.contains("<tool-result server=\"Notes\" tool=\"Adding a note\">\nAdded note 1: milk")));
        // The server crashes mid-call: the call fails, and the next use starts it again.
        let crash = m.state("mgrtest").unwrap().tools.iter().find(|t| t.tool == "crash").unwrap().clone();
        m.call(&cfg, &crash, json!({}), 7, "c2".into(), cancel.clone(), post);
        let Event::Called { output, is_error, .. } = next() else { panic!() };
        assert!(is_error && matches!(&output, ToolOutput::Text(t) if t.contains("crashed on purpose")), "{output:?}");
        m.call(&cfg, &spec, json!({ "text": "eggs" }), 7, "c3".into(), cancel.clone(), post);
        let Event::Called { output, is_error, .. } = next() else { panic!() };
        assert!(!is_error && matches!(&output, ToolOutput::Text(t) if t.contains("Added note 1: eggs")), "a new process: {output:?}");
        // A stale listing is ignored once the server is disconnected.
        m.refresh(&cfg, post);
        m.disconnect("mgrtest");
        let Event::Listed { server, generation, result } = next() else { panic!() };
        assert!(!m.on_listed(&server, generation, result, Some(&cfg)));
        assert!(m.state("mgrtest").is_none());
        *EVENTS.lock().unwrap() = None;
    }

    #[test]
    fn failures_show_why() {
        let cfg = ServerConfig {
            id: "nothere".into(),
            name: "Nothing".into(),
            kind: Kind::Local { command: "surely-not-a-command-here".into(), args: vec![], env: vec![] },
            enabled: true,
            disabled_tools: vec![],
            ask_every: false,
            timeout_secs: DEFAULT_TIMEOUT_SECS,
        };
        let conn: Conn = Arc::default();
        assert!(matches!(list(&cfg, &conn), Err(Failure::Failed(m)) if m.contains("Couldn't find")));
        let mut m = Manager::default();
        assert!(m.on_listed("nothere", 0, Ok(vec![]), Some(&cfg)) == false, "nothing was asked");
        m.states.insert("nothere".into(), ServerState { generation: 1, listing: true, ..Default::default() });
        assert!(m.on_listed("nothere", 1, Err(Failure::SignIn("Bearer".into())), Some(&cfg)));
        assert_eq!(m.to_json(&[cfg.clone()])[0]["status"], "signin");
        let off = ServerConfig { enabled: false, ..cfg };
        assert_eq!(m.to_json(&[off.clone()])[0]["status"], "off");
        m.states.get_mut("nothere").unwrap().status = Status::SigningIn;
        assert_eq!(m.to_json(&[off])[0]["status"], "signingIn", "a sign-in shows while it's off");
    }

    #[test]
    fn remote_tools_with_bad_headers_are_left_out() {
        let cfg = ServerConfig {
            id: "r".into(),
            name: "R".into(),
            kind: Kind::Remote { url: "https://r.example/mcp".into() },
            enabled: true,
            disabled_tools: vec![],
            ask_every: false,
            timeout_secs: DEFAULT_TIMEOUT_SECS,
        };
        let raw = vec![
            json!({ "name": "fine", "inputSchema": { "type": "object", "properties": { "a": { "type": "string", "x-mcp-header": "A" } } } }),
            json!({ "name": "bad", "inputSchema": { "type": "object", "properties": { "a": { "type": "string", "x-mcp-header": "B a d" } } } }),
        ];
        let (tools, skipped) = tools_for(&cfg, &raw);
        assert_eq!((tools.len(), skipped), (1, vec!["bad".to_string()]));
    }
}
