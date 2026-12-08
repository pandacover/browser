//! Connected MCP servers in the agent: their tools in a chat (fixed at its first request), a
//! call through the rules and on to the server, the "Tools and connections" view's messages,
//! and a server's sign-in in a sign-in tab. Google (built in) goes the same way, with its own
//! setup and an offer to connect it when the agent works in Gmail's or Calendar's pages.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use serde_json::{Value, json};

use super::{AgentUi, Phase, SignIn, SignInFor};
use crate::{
    actions,
    agent::{
        RowKind, creds,
        google::{self, Session},
        mcp::{
            self, Kind, ServerConfig, ToolSpec,
            manager::{Event, Status},
        },
        policy::{self, Decision},
        types::{ToolCall, ToolOutput},
    },
    browser::{
        Browser, TIMER_AGENT, TabId, post_from_worker,
        tools::{Done, Outcome, TICK_MS, Undo},
    },
};

/// How long a chat's first request waits for its servers' listings.
const LISTING_WAIT: Duration = Duration::from_secs(10);

/// "Add note — text “milk”": a call as the question and the step's detail show it.
pub(super) fn describe_call(spec: &ToolSpec, input: &Value) -> String {
    let mut parts = Vec::new();
    for (k, v) in input.as_object().into_iter().flatten().take(4) {
        let v = match v {
            Value::String(s) => format!("“{}”", policy::short(s, 60)),
            Value::Number(_) | Value::Bool(_) => v.to_string(),
            Value::Null => continue,
            other => policy::short(&other.to_string(), 60),
        };
        parts.push(format!("{k} {v}"));
    }
    if parts.is_empty() { spec.title.clone() } else { format!("{} — {}", spec.title, parts.join(", ")) }
}

/// Environment values typed one per line as NAME=value.
pub(super) fn parse_env(text: &str) -> Result<Vec<(String, String)>, String> {
    let mut out: Vec<(String, String)> = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let (name, value) = line.split_once('=').ok_or_else(|| format!("“{}” needs a NAME=value form.", policy::short(line, 30)))?;
        let name = name.trim();
        if !mcp::valid_env_name(name) {
            return Err(format!("“{}” isn't a valid environment name.", policy::short(name, 30)));
        }
        out.retain(|(n, _)| n != name);
        out.push((name.to_string(), value.trim().to_string()));
    }
    Ok(out)
}

impl AgentUi {
    /// The current chat's connected tools.
    pub(in crate::browser) fn chat_tools(&self) -> &[ToolSpec] {
        self.t.chat.mcp_tools()
    }

    pub(super) fn mcp_server(&self, id: &str) -> Option<&ServerConfig> {
        self.settings.mcp_servers.iter().find(|s| s.id == id)
    }

    /// The view's servers, and a note when the current chat started with other tools.
    pub(super) fn mcp_json(&self) -> Value {
        let mut servers = self.mcp.to_json(&self.settings.mcp_servers);
        for s in servers.iter_mut().filter(|s| s["kind"] == "google") {
            s["google"] = if self.google.is_null() { json!({ "clientSet": false, "connected": false }) } else { self.google.clone() };
        }
        json!({
            "servers": servers,
            "error": self.mcp_error,
            "changed": self.mcp_changed && self.t.chat.tools.is_some(),
        })
    }

    /// Fix the chat's connected tools from each enabled server's last listing, after listing
    /// them all again (a new chat). Returns false while listings are still going, until `now`
    /// passes the wait.
    pub(super) fn fix_tools(&mut self, now: Instant, post: crate::agent::worker::Post) -> bool {
        if self.t.chat.tools.is_some() {
            return true;
        }
        let enabled: Vec<ServerConfig> = self.settings.mcp_servers.iter().filter(|s| s.enabled).cloned().collect();
        match self.t.tools_wait {
            None if !enabled.is_empty() => {
                for cfg in &enabled {
                    self.mcp.refresh(cfg, post);
                }
                if self.mcp.listing() {
                    self.t.tools_wait = Some(now + LISTING_WAIT);
                    return false;
                }
            }
            Some(until) if self.mcp.listing() && now < until => return false,
            _ => {}
        }
        self.t.tools_wait = None;
        let lists: Vec<(ServerConfig, Vec<ToolSpec>)> =
            enabled.iter().map(|c| (c.clone(), self.mcp.state(&c.id).map(|s| s.tools.clone()).unwrap_or_default())).collect();
        let reserved: Vec<&str> = actions::ACTIONS.iter().filter(|x| x.tool).map(|x| x.name).collect();
        let (tools, total) = mcp::chat_tools(&lists, &reserved);
        for cfg in &enabled {
            let why = match self.mcp.state(&cfg.id).map(|s| &s.status) {
                Some(Status::NeedsSignIn(_)) => "needs you to sign in".to_string(),
                Some(Status::Failed(m)) => format!("isn't connected: {m}"),
                Some(Status::Ready) => continue,
                _ => "didn't answer in time".to_string(),
            };
            self.add_row(RowKind::Notice, format!("{} {why} (Tools and connections).", cfg.name), "");
        }
        if total > tools.len() {
            self.add_row(RowKind::Notice, format!("Too many tools ({total}). Turn some off in Tools and connections."), "");
        }
        self.t.chat.tools = Some(tools);
        self.mcp_changed = false;
        true
    }

    /// What to offer before the agent works on `url`: connecting Google, once a chat, when it's
    /// Gmail's or Calendar's page and Google isn't connected.
    pub(super) fn google_offer(&self, url: &str) -> Option<String> {
        let offered = self.t.chat.rows.iter().any(|r| matches!(r.kind, RowKind::Offer { .. }));
        if offered || self.google["connected"] == true || self.t.chat.mcp_tools().iter().any(|t| t.server == google::ID) {
            return None;
        }
        let way = match policy::parse_url(url)?.host.as_str() {
            "mail.google.com" => "email by email",
            "calendar.google.com" => "event by event",
            _ => return None,
        };
        Some(format!("Connect Google to do this in one step instead of {way}."))
    }

    /// The servers changed: a chat under way keeps its tools ("New tools apply to your next chat").
    fn mcp_edited(&mut self) {
        self.mcp_changed = true;
        self.mcp_error.clear();
        self.save_settings();
        self.dirty = true;
    }
}

impl Browser {
    /// Fix the chat's connected tools before its first request. Returns false while it should
    /// wait for listings still going (a while at most).
    pub(super) fn mcp_tools_ready(&mut self) -> bool {
        let waiting = self.agent.t.tools_wait.is_some();
        if self.agent.fix_tools(Instant::now(), post_from_worker) {
            return true;
        }
        if !waiting {
            self.agent.t.phase = Phase::Thinking;
            self.host.set_timer(TIMER_AGENT, TICK_MS);
            self.agent_changed();
        }
        false
    }

    /// A call the browser's actions don't know: a connected tool of this chat, or nothing.
    /// Returns None if there's no such tool; else whether the call is still going.
    pub(in crate::browser) fn start_mcp_call(&mut self, call: &ToolCall, row: u64, input: &Value) -> Option<bool> {
        let spec = mcp::find(self.agent.t.chat.mcp_tools(), &call.name)?.clone();
        let Some(cfg) = self.agent.mcp_server(&spec.server).cloned().filter(|c| c.enabled) else {
            self.finish_call(&call.id, row, Outcome::Failed(format!("{} is turned off. Tell the user.", spec.server_name)));
            return Some(false);
        };
        if let Err(e) = mcp::check_input(&spec.schema, input) {
            self.finish_call(&call.id, row, Outcome::Failed(e));
            return Some(false);
        }
        // Google says who a send or a change reaches, or refuses one it can't say that for.
        let google = cfg.kind == Kind::Google;
        let said = if google { google::describe(&spec.tool, input, &Session::google().state.lock().unwrap_or_else(|e| e.into_inner())) } else { None };
        let what = match said {
            Some(Ok(w)) => w,
            Some(Err(e)) => {
                self.finish_call(&call.id, row, Outcome::Failed(e));
                return Some(false);
            }
            None => describe_call(&spec, input),
        };
        if let Some(r) = self.agent.row_mut(row) {
            r.detail = policy::short(&what, 200);
        }
        let every = cfg.ask_every || (google && google::asks_every(&spec.tool));
        match policy::check_mcp(&cfg.id, &cfg.name, &what, spec.read_only, spec.destructive, every, &self.agent.grants) {
            Decision::Run => Some(self.run_mcp_call(call.clone(), row)),
            Decision::Ask(approval) => Some(self.agent_ask(call.clone(), row, approval, None)),
            Decision::Deny(m) => {
                self.finish_call(&call.id, row, Outcome::Failed(m));
                Some(false)
            }
        }
    }

    /// Send the call to its server (approved, or needing no approval).
    pub(in crate::browser) fn run_mcp_call(&mut self, call: ToolCall, row: u64) -> bool {
        let input = call.input.clone().unwrap_or_default();
        let found = mcp::find(self.agent.t.chat.mcp_tools(), &call.name).cloned();
        let Some((spec, cfg)) = found.and_then(|s| self.agent.mcp_server(&s.server).cloned().map(|c| (s, c))) else {
            self.finish_call(&call.id, row, Outcome::Failed(format!("There's no tool called {}.", call.name)));
            return false;
        };
        let a = &mut self.agent;
        a.t.mcp_call = Some((call.id.clone(), row));
        a.mcp.call(&cfg, &spec, input, a.t.run, call.id, a.t.cancel.clone(), post_from_worker);
        self.host.set_timer(TIMER_AGENT, TICK_MS);
        true
    }

    pub(super) fn on_mcp(&mut self, ev: Event) {
        match ev {
            Event::Listed { server, generation, result } => {
                let cfg = self.agent.mcp_server(&server).cloned();
                if self.agent.mcp.on_listed(&server, generation, result, cfg.as_ref()) {
                    self.agent.dirty = true;
                }
                // A chat's first request was waiting for this (in any task).
                if !self.agent.mcp.listing() {
                    let waiting: Vec<_> = self.agent.tasks_iter().filter(|t| t.tools_wait.is_some() && t.phase == Phase::Thinking).map(|t| t.id).collect();
                    for id in waiting {
                        self.with_task(id, |b| b.send_request());
                    }
                }
            }
            Event::Called { run, call_id, output, is_error, text, undo } => {
                // The task that made the call (by its run).
                match self.agent.by_run(run) {
                    Some(id) if id != self.agent.t.id => {
                        self.with_task(id, |b| b.on_mcp(Event::Called { run, call_id, output, is_error, text, undo }));
                        return;
                    }
                    Some(_) => {}
                    None => return,
                }
                if self.agent.t.mcp_call.as_ref().is_none_or(|(id, _)| *id != call_id) {
                    return;
                }
                let (_, row) = self.agent.t.mcp_call.take().expect("checked above");
                let (label, detail) = self.agent.t.chat.rows.iter().rev().find(|r| r.id == row).map(|r| (r.text.clone(), r.detail.clone())).unwrap_or_default();
                let outcome = match output {
                    ToolOutput::Text(t) if is_error => Outcome::Failed(t),
                    // "Google · Searching mail — 64 emails", with an Undo for a change.
                    output => Outcome::Ok(Done { output, text: text.map(|t| format!("{label} — {t}")), detail, undo: undo.map(Undo::Google) }),
                };
                self.finish_call(&call_id, row, outcome);
                self.next_call();
            }
            Event::SignInPage { server, url } => {
                let ours = self.agent.signin.as_ref().is_some_and(|s| s.purpose == SignInFor::Mcp(server.clone()) && s.tab.is_none());
                if ours {
                    // Sign-in tabs (MCP servers, Google) are always in the main profile (16).
                    let profile = self.profile_for(crate::browser::profiles::Opened::SignIn, None);
                    let tab = self.open_tab_in(url, true, self.active, profile);
                    if let Some(s) = self.agent.signin.as_mut() {
                        s.tab = Some(tab);
                    }
                }
            }
            Event::SignedIn { server, result } => {
                if self.agent.signin.as_ref().is_some_and(|s| s.purpose == SignInFor::Mcp(server.clone())) {
                    if let Some(tab) = self.agent.signin.take().and_then(|s| s.tab) {
                        self.discard_tab(tab);
                    }
                }
                let Some(mut cfg) = self.agent.mcp_server(&server).cloned() else { return };
                self.agent.mcp.disconnect(&server);
                match result {
                    Ok(()) => {
                        self.agent.mcp_error.clear();
                        self.agent.mcp_changed = true;
                        // Connecting Google turns it on.
                        if cfg.kind == Kind::Google && !cfg.enabled {
                            cfg.enabled = true;
                            if let Some(s) = self.agent.settings.mcp_servers.iter_mut().find(|s| s.id == server) {
                                s.enabled = true;
                            }
                            self.agent.mcp_edited();
                        }
                    }
                    Err(e) => self.agent.mcp_error = format!("{}: {e}", cfg.name),
                }
                if cfg.kind == Kind::Google {
                    self.agent.google = Session::google().summary();
                }
                self.agent.mcp.refresh(&cfg, post_from_worker);
                self.set_agent_open(true);
                self.agent_changed();
            }
            Event::UndoFailed(e) => {
                self.agent.add_row(RowKind::Error { link: None }, format!("Couldn't undo that: {e}"), "");
                self.agent_changed();
            }
        }
    }

    /// The view's messages. Returns false for a command that isn't one of them.
    pub(super) fn on_mcp_message(&mut self, cmd: &str, msg: &Value) -> bool {
        let text = |k: &str| msg[k].as_str().unwrap_or_default().trim().to_string();
        let id = text("id");
        match cmd {
            // The view opened: servers never tried get tried.
            "mcpRefresh" => {
                let idle: Vec<ServerConfig> = self
                    .agent
                    .settings
                    .mcp_servers
                    .iter()
                    .filter(|s| s.enabled && self.agent.mcp.state(&s.id).is_none_or(|st| st.status == Status::Idle))
                    .cloned()
                    .collect();
                for cfg in idle {
                    self.agent.mcp.refresh(&cfg, post_from_worker);
                }
                self.agent.dirty = true;
            }
            "mcpAdd" => match self.add_server(msg) {
                Ok(cfg) => {
                    self.agent.settings.mcp_servers.push(cfg.clone());
                    self.agent.mcp_edited();
                    self.agent.mcp.refresh(&cfg, post_from_worker);
                }
                Err(e) => {
                    self.agent.mcp_error = e;
                    self.agent.dirty = true;
                }
            },
            "mcpSet" => {
                let Some(i) = self.agent.settings.mcp_servers.iter().position(|s| s.id == id) else { return true };
                let s = &mut self.agent.settings.mcp_servers[i];
                if let Some(on) = msg["enabled"].as_bool() {
                    s.enabled = on;
                }
                if let Some(every) = msg["askEveryTime"].as_bool() {
                    s.ask_every = every;
                }
                let cfg = s.clone();
                if cfg.enabled {
                    self.agent.mcp.refresh(&cfg, post_from_worker);
                } else {
                    self.agent.mcp.disconnect(&cfg.id);
                }
                self.agent.mcp_edited();
            }
            "mcpTool" => {
                let tool = text("tool");
                let on = msg["on"].as_bool().unwrap_or(true);
                if let Some(s) = self.agent.settings.mcp_servers.iter_mut().find(|s| s.id == id) {
                    s.disabled_tools.retain(|t| *t != tool);
                    if !on {
                        s.disabled_tools.push(tool);
                    }
                    self.agent.mcp_edited();
                }
            }
            "mcpRemove" => {
                // Google is built in: it's disconnected, not removed.
                let Some(i) = self.agent.settings.mcp_servers.iter().position(|s| s.id == id && s.kind != Kind::Google) else { return true };
                let cfg = self.agent.settings.mcp_servers.remove(i);
                self.agent.mcp.disconnect(&cfg.id);
                creds::delete(&mcp::secret_name(&cfg.id));
                if let Kind::Local { env, .. } = &cfg.kind {
                    for name in env {
                        creds::delete(&mcp::env_secret_name(&cfg.id, name));
                    }
                }
                self.agent.mcp_edited();
            }
            "mcpSignIn" => {
                let Some(cfg) = self.agent.mcp_server(&id).cloned() else { return true };
                if cfg.kind == Kind::Google && Session::google().account().is_none() {
                    self.agent.mcp_error = "Set up your Google OAuth client first.".into();
                    self.agent.dirty = true;
                    return true;
                }
                if let Some(tab) = self.agent.signin.as_ref().and_then(|s| s.tab) {
                    // One sign-in at a time: show the one that's open.
                    self.activate(tab);
                    return true;
                }
                self.cancel_sign_in();
                let cancel = Arc::new(AtomicBool::new(false));
                self.agent.signin = Some(SignIn { tab: None, cancel: cancel.clone(), purpose: SignInFor::Mcp(cfg.id.clone()) });
                self.agent.mcp.sign_in(&cfg, cancel, post_from_worker);
                self.agent.mcp_error.clear();
                self.agent.dirty = true;
            }
            "mcpSignOut" if id == google::ID => {
                self.disconnect_google();
                self.agent.mcp_edited();
            }
            // The user's own OAuth client, then straight on to Google's consent page.
            "googleSetup" => {
                let s = Session::google();
                match s.set_client(&text("clientId"), &text("clientSecret")) {
                    Ok(old) => {
                        if let Some(t) = old {
                            std::thread::spawn(move || drop(s.revoke(&t)));
                        }
                        self.agent.google = Session::google().summary();
                        self.agent.mcp.disconnect(google::ID);
                        return self.on_mcp_message("mcpSignIn", &json!({ "id": google::ID }));
                    }
                    Err(e) => self.agent.mcp_error = e,
                }
                self.agent.dirty = true;
            }
            "mcpSignOut" => {
                let Some(cfg) = self.agent.mcp_server(&id).cloned() else { return true };
                creds::delete(&mcp::secret_name(&cfg.id));
                self.agent.mcp.disconnect(&cfg.id);
                if cfg.enabled {
                    self.agent.mcp.refresh(&cfg, post_from_worker);
                }
                self.agent.mcp_edited();
            }
            _ => return false,
        }
        true
    }

    /// A server from the add form. Its secrets go to the credential store here.
    fn add_server(&mut self, msg: &Value) -> Result<ServerConfig, String> {
        let text = |k: &str| msg[k].as_str().unwrap_or_default().trim().to_string();
        let mut taken: Vec<String> = self.agent.settings.mcp_servers.iter().map(|s| s.id.clone()).collect();
        taken.push(google::ID.into());
        let (kind, name, secrets) = match text("kind").as_str() {
            "remote" => {
                let url = text("url");
                if !mcp::remote_url_ok(&url) {
                    return Err("Type the server's address, starting with https://.".into());
                }
                let host = policy::site_name(&policy::origin_of(&url));
                let token = text("token");
                let secret = (!token.is_empty()).then(|| mcp::auth::Secret::Token(token).to_json());
                (Kind::Remote { url }, if text("name").is_empty() { host } else { text("name") }, secret.map(|s| vec![(String::new(), s)]).unwrap_or_default())
            }
            "local" => {
                let command = text("command");
                if command.is_empty() {
                    return Err("Type the command that starts the server.".into());
                }
                let args = mcp::split_args(&text("args"))?;
                let env = parse_env(msg["env"].as_str().unwrap_or_default())?;
                let base = std::path::Path::new(&command).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                let name = if text("name").is_empty() { args.iter().rev().find(|a| !a.starts_with('-')).cloned().unwrap_or(base) } else { text("name") };
                let names = env.iter().map(|(n, _)| n.clone()).collect();
                (Kind::Local { command, args, env: names }, name, env)
            }
            _ => return Err("Choose a remote server or a local command.".into()),
        };
        let id = mcp::new_id(&name, &taken);
        for (var, value) in &secrets {
            let key = if var.is_empty() { mcp::secret_name(&id) } else { mcp::env_secret_name(&id, var) };
            creds::save(&key, value).map_err(|e| format!("Couldn't save the secret: {e}"))?;
        }
        Ok(ServerConfig { id, name: policy::short(&name, 40), kind, enabled: true, disabled_tools: vec![], ask_every: false, timeout_secs: mcp::DEFAULT_TIMEOUT_SECS })
    }

    /// Disconnect Google: forget the tokens here and revoke them at Google (on a worker thread),
    /// and turn it off. The client stays set up.
    fn disconnect_google(&mut self) {
        let s = Session::google();
        if let Some(t) = s.forget() {
            std::thread::spawn(move || drop(s.revoke(&t)));
        }
        if let Some(g) = self.agent.settings.mcp_servers.iter_mut().find(|s| s.kind == Kind::Google) {
            g.enabled = false;
        }
        self.agent.mcp.disconnect(google::ID);
        self.agent.google = Session::google().summary();
    }

    /// The agent is about to work in Gmail's or Calendar's pages and Google isn't connected:
    /// once a chat, offer to connect it.
    pub(in crate::browser) fn offer_google(&mut self, input: &Value) {
        let url = match input["url"].as_str() {
            Some(u) => u.to_string(),
            None => {
                let id = input["tab_id"].as_u64().map(|v| v as TabId).or(self.default_tab());
                id.and_then(|id| self.tab(id)).map(|t| t.url.clone()).unwrap_or_default()
            }
        };
        if let Some(text) = self.agent.google_offer(&url) {
            self.agent.add_row(RowKind::Offer { link: ("Connect".into(), "#google".into()) }, text, "");
        }
    }

    /// End a sign-in under way (another one starts, or its tab closed).
    pub(super) fn cancel_sign_in(&mut self) {
        if let Some(s) = self.agent.signin.take() {
            s.cancel.store(true, Ordering::Relaxed);
            if let SignInFor::Mcp(id) = &s.purpose {
                if let Some(cfg) = self.agent.mcp_server(id).cloned() {
                    self.agent.mcp.disconnect(id);
                    self.agent.mcp.refresh(&cfg, post_from_worker);
                }
            }
            if let Some(tab) = s.tab {
                self.discard_tab(tab);
            }
        }
        self.agent.dirty = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calls_are_described_briefly() {
        let (mut tools, _) = mcp::parse_tools("linear", "Linear", &[json!({ "name": "create_issue", "title": "Create issue", "inputSchema": { "type": "object" } })]);
        let spec = tools.remove(0);
        assert_eq!(describe_call(&spec, &json!({})), "Create issue");
        assert_eq!(describe_call(&spec, &json!({ "title": "Crash on save", "team": "Mobile", "priority": 2, "x": null })), "Create issue — priority 2, team “Mobile”, title “Crash on save”");
        assert!(describe_call(&spec, &json!({ "body": "x".repeat(500) })).chars().count() < 100);
    }

    fn quiet(_: crate::agent::worker::WorkerEvent) {}

    fn ready_server(a: &mut AgentUi, id: &str, names: &[&str]) {
        let cfg = ServerConfig {
            id: id.into(),
            name: id.to_uppercase(),
            kind: Kind::Remote { url: format!("https://{id}.example/mcp") },
            enabled: true,
            disabled_tools: vec![],
            ask_every: false,
            timeout_secs: mcp::DEFAULT_TIMEOUT_SECS,
        };
        let raw: Vec<Value> = names.iter().map(|n| json!({ "name": n, "inputSchema": { "type": "object" } })).collect();
        a.mcp.states.insert(id.into(), Default::default());
        a.mcp.on_listed(id, 0, Ok(raw), Some(&cfg));
        a.settings.mcp_servers.push(cfg);
    }

    #[test]
    fn a_chat_keeps_the_tools_it_started_with() {
        let mut a = super::super::tests::agent();
        // No servers: nothing to wait for.
        assert!(a.fix_tools(Instant::now(), quiet));
        assert_eq!(a.t.chat.tools.as_deref(), Some(&[][..]));
        a.new_chat(a.t.chat.provider, a.t.chat.model.clone());
        ready_server(&mut a, "notes", &["search", "navigate"]);
        // A listing is going (a new chat lists again): the first request waits for it...
        a.settings.mcp_servers[0].kind = Kind::Local { command: "surely-not-a-command-here".into(), args: vec![], env: vec![] };
        let now = Instant::now();
        assert!(!a.fix_tools(now, quiet));
        assert!(!a.fix_tools(now + Duration::from_secs(1), quiet));
        // ...a while at most; then the last listing counts.
        assert!(a.fix_tools(now + LISTING_WAIT, quiet));
        let tools = a.t.chat.tools.clone().unwrap();
        assert_eq!(tools.iter().map(|t| t.short.as_str()).collect::<Vec<_>>(), ["search", "notes_navigate"]);
        // It had answered before, so its earlier tools count and nothing needs saying.
        assert!(!a.t.chat.rows.iter().any(|r| r.kind == RowKind::Notice), "{:?}", a.t.chat.rows);
        // Changing servers mid-chat leaves this chat's tools alone, and says so. (What
        // `mcp_edited` does, without saving to the profile.)
        a.settings.mcp_servers[0].disabled_tools.push("search".into());
        a.mcp_changed = true;
        assert_eq!(a.t.chat.tools.as_ref(), Some(&tools));
        assert_eq!(a.mcp_json()["changed"], true);
        // The next chat gets the change.
        a.new_chat(a.t.chat.provider, a.t.chat.model.clone());
        a.mcp.disconnect("notes");
        ready_server(&mut a, "jira", &["search"]);
        a.settings.mcp_servers.retain(|s| s.id == "jira");
        a.t.tools_wait = Some(now);
        assert!(a.fix_tools(now, quiet));
        assert_eq!(a.t.chat.mcp_tools().len(), 1);
        assert_eq!(a.mcp_json()["changed"], false);
    }

    #[test]
    fn servers_that_failed_are_named_when_a_chat_starts() {
        let mut a = super::super::tests::agent();
        ready_server(&mut a, "linear", &[]);
        a.mcp.states.get_mut("linear").unwrap().status = Status::NeedsSignIn("Bearer".into());
        let many: Vec<String> = (0..90).map(|i| format!("t{i}")).collect();
        ready_server(&mut a, "big", &many.iter().map(String::as_str).collect::<Vec<_>>());
        a.t.tools_wait = Some(Instant::now());
        assert!(a.fix_tools(Instant::now(), quiet));
        let notices: Vec<&str> = a.t.chat.rows.iter().filter(|r| r.kind == RowKind::Notice).map(|r| r.text.as_str()).collect();
        assert_eq!(notices, ["LINEAR needs you to sign in (Tools and connections).", "Too many tools (90). Turn some off in Tools and connections."]);
        assert_eq!(a.t.chat.mcp_tools().len(), mcp::MAX_TOOLS);
    }

    #[test]
    fn gmail_pages_offer_google_once_a_chat_until_it_is_connected() {
        let mut a = super::super::tests::agent();
        a.google = json!({ "connected": false });
        assert_eq!(a.google_offer("https://mail.google.com/mail/u/0/#inbox").as_deref(), Some("Connect Google to do this in one step instead of email by email."));
        assert_eq!(a.google_offer("https://calendar.google.com/calendar/r/week").as_deref(), Some("Connect Google to do this in one step instead of event by event."));
        assert_eq!(a.google_offer("https://www.google.com/search?q=mail.google.com"), None);
        assert_eq!(a.google_offer("https://mail.google.com.evil.example/"), None);
        assert_eq!(a.google_offer(""), None);
        // Once a chat.
        a.add_row(RowKind::Offer { link: ("Connect".into(), "#google".into()) }, "Connect Google…", "");
        assert_eq!(a.google_offer("https://mail.google.com/"), None);
        assert_eq!(a.t.chat.rows.last().unwrap().to_json()["link"], json!({ "label": "Connect", "url": "#google" }));
        assert_eq!(a.t.chat.rows.last().unwrap().to_json()["kind"], "notice");
        // Connected (or with its tools in the chat): nothing to offer.
        a.new_chat(a.t.chat.provider, a.t.chat.model.clone());
        assert!(a.google_offer("https://mail.google.com/").is_some());
        a.google = json!({ "connected": true });
        assert_eq!(a.google_offer("https://mail.google.com/"), None);
        a.google = Value::Null;
        let (specs, _) = mcp::parse_tools(google::ID, google::NAME, &google::tools(true, false));
        a.t.chat.tools = Some(specs);
        assert_eq!(a.google_offer("https://mail.google.com/"), None);
    }

    #[test]
    fn google_is_listed_with_its_account() {
        let mut a = super::super::tests::agent();
        a.settings.mcp_servers.push(mcp::google_server());
        a.google = json!({ "clientSet": true, "connected": true, "account": "tester@example.com", "granted": ["Gmail"] });
        let view = a.mcp_json();
        assert_eq!(view["servers"][0]["kind"], "google");
        assert_eq!(view["servers"][0]["google"]["account"], "tester@example.com");
        assert_eq!(view["servers"][0]["status"], "off", "off until it's connected and turned on");
        // Not read yet: shown as not set up.
        a.google = Value::Null;
        assert_eq!(a.mcp_json()["servers"][0]["google"], json!({ "clientSet": false, "connected": false }));
    }

    #[test]
    fn environment_lines() {
        assert_eq!(parse_env("API_TOKEN=abc=def\n\n  REGION = eu\nAPI_TOKEN=new").unwrap(), vec![("REGION".into(), "eu".into()), ("API_TOKEN".into(), "new".into())]);
        assert!(parse_env("just text").is_err());
        assert!(parse_env("1BAD=x").is_err());
        assert_eq!(parse_env("").unwrap(), vec![]);
    }
}
