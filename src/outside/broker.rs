//! Who may use the browser from outside, decided on the browser's own thread with no window
//! needed (so it's tested on its own): the Off/On switch, each app's approval (asked once in
//! the browser, kept in `clients.json`), "Allow once", the per-app rate limit, the cool-down
//! after the user stops an app's task, and which connections end when the user removes an app
//! or turns this off. Nothing an app sends can answer a question or change any of it.

use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

use serde_json::{Value, json};

use super::{
    clients::{Clients, Known},
    tools,
};

/// A connection from an app (the server numbers them).
pub type ConnId = u64;

/// Calls an app may make each second (a runaway loop is slowed, and shows in its task).
pub const RATE: f64 = 10.0;
/// After the user stops an app's task, its calls are turned away this long.
pub const STOP_COOLDOWN: Duration = Duration::from_secs(60);
/// Apps waiting for the user's answer at once; more are turned away.
pub const MAX_ASKING: usize = 3;

pub const OFF: &str = "Other apps can't use this browser right now. The user can turn it on in the browser's agent panel: model menu, Let other apps use the browser.";
pub const DENIED: &str = "The user didn't allow this app to use the browser.";
pub const BUSY_ASKING: &str = "Other apps are waiting for the user's answer. Try again in a moment.";
pub const NOT_READY: &str = "The user hasn't allowed this app to use the browser yet.";
pub const TOO_FAST: &str = "Too many calls: at most 10 a second. Slow down.";
pub const STOPPED: &str = "The user stopped your browser task. Don't use the browser again unless they ask you to.";
pub const REMOVED: &str = "The user removed this app from the browser's connected apps.";

/// The user's answer to "… wants to use your browser".
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Answer {
    /// Kept in `clients.json`.
    Allow,
    /// This connection only.
    Once,
    /// Kept as turned down.
    Deny,
}

impl Answer {
    pub fn from_name(s: &str) -> Option<Answer> {
        match s {
            "allow" => Some(Answer::Allow),
            "once" => Some(Answer::Once),
            "deny" => Some(Answer::Deny),
            _ => None,
        }
    }
}

/// What to tell an app that said hello (or that the user answered for).
#[derive(Clone, Debug, PartialEq)]
pub enum Hello {
    Welcome(String),
    Refused(String),
    /// Ask the user (the card shows; the panel opens).
    Ask,
}

/// One connection.
#[derive(Clone, Debug)]
pub struct Conn {
    /// The name it gave (unverified).
    pub name: String,
    pub version: String,
    /// The program that connected.
    pub exe: String,
    /// Allowed: its id in `clients.json`, or a one-off id ("Allow once").
    pub client: Option<String>,
    /// Kept in `clients.json` (not "Allow once").
    pub kept: bool,
    tokens: f64,
    refilled: Option<Instant>,
    stopped_until: Option<Instant>,
}

impl Conn {
    pub fn ready(&self) -> bool {
        self.client.is_some()
    }
}

pub struct Broker {
    pub on: bool,
    pub clients: Clients,
    pub conns: BTreeMap<ConnId, Conn>,
}

impl Broker {
    pub fn new(on: bool, mut clients: Clients) -> Broker {
        clients.on = on;
        Broker { on, clients, conns: BTreeMap::new() }
    }

    /// An app said hello on connection `conn`.
    pub fn hello(&mut self, conn: ConnId, name: &str, version: &str, exe: &str, now_secs: u64) -> Hello {
        if !self.on {
            return Hello::Refused(OFF.into());
        }
        let (client, kept) = match self.clients.decide(name, exe) {
            Known::Denied => return Hello::Refused(DENIED.into()),
            Known::Allowed(id) => {
                self.clients.touch(&id, now_secs);
                self.clients.save();
                (Some(id), true)
            }
            Known::Unknown if self.asking().len() >= MAX_ASKING => return Hello::Refused(BUSY_ASKING.into()),
            Known::Unknown => (None, false),
        };
        let welcome = client.clone();
        self.conns.insert(
            conn,
            Conn { name: name.to_string(), version: version.to_string(), exe: exe.to_string(), client, kept, tokens: RATE, refilled: None, stopped_until: None },
        );
        match welcome {
            Some(id) => Hello::Welcome(id),
            None => Hello::Ask,
        }
    }

    /// The user answered the card for `conn`. None if it isn't waiting (gone, or answered).
    pub fn answer(&mut self, conn: ConnId, answer: Answer, now_secs: u64) -> Option<Hello> {
        let c = self.conns.get(&conn).filter(|c| !c.ready())?;
        let (name, exe) = (c.name.clone(), c.exe.clone());
        match answer {
            Answer::Deny => {
                self.conns.remove(&conn);
                self.clients.remember(&name, &exe, false, now_secs);
                self.clients.save();
                Some(Hello::Refused(DENIED.into()))
            }
            Answer::Allow => {
                let id = self.clients.remember(&name, &exe, true, now_secs);
                self.clients.save();
                let c = self.conns.get_mut(&conn)?;
                c.client = Some(id.clone());
                c.kept = true;
                Some(Hello::Welcome(id))
            }
            Answer::Once => {
                let id = format!("once{conn}");
                self.conns.get_mut(&conn)?.client = Some(id.clone());
                Some(Hello::Welcome(id))
            }
        }
    }

    /// May `conn` call `tool` now? An error says why not, for the app.
    pub fn check_call(&mut self, conn: ConnId, tool: &str, now: Instant) -> Result<(), String> {
        let Some(c) = self.conns.get_mut(&conn).filter(|c| c.ready()) else { return Err(NOT_READY.into()) };
        if !tools::exposed(tool) {
            let name: String = tool.chars().take(40).collect();
            return Err(format!("There's no tool called {name} here."));
        }
        if c.stopped_until.is_some_and(|until| now < until) {
            return Err(STOPPED.into());
        }
        // A bucket of RATE calls, refilled at RATE a second.
        if let Some(at) = c.refilled {
            c.tokens = (c.tokens + now.saturating_duration_since(at).as_secs_f64() * RATE).min(RATE);
        }
        c.refilled = Some(now);
        if c.tokens < 1.0 {
            return Err(TOO_FAST.into());
        }
        c.tokens -= 1.0;
        Ok(())
    }

    /// The user stopped this app's task: its calls are turned away for a while.
    pub fn user_stopped(&mut self, conn: ConnId, now: Instant) {
        if let Some(c) = self.conns.get_mut(&conn) {
            c.stopped_until = Some(now + STOP_COOLDOWN);
        }
    }

    pub fn closed(&mut self, conn: ConnId) {
        self.conns.remove(&conn);
    }

    /// The user removed an app from the list: the connections to end.
    pub fn remove_client(&mut self, id: &str) -> Vec<ConnId> {
        if self.clients.remove(id) {
            self.clients.save();
        }
        let ended: Vec<ConnId> = self.conns.iter().filter(|(_, c)| c.client.as_deref() == Some(id)).map(|(k, _)| *k).collect();
        for k in &ended {
            self.conns.remove(k);
        }
        ended
    }

    /// The switch. Turned off: every connection ends (returned).
    pub fn set_on(&mut self, on: bool) -> Vec<ConnId> {
        self.on = on;
        // Kept with the list.
        self.clients.on = on;
        self.clients.save();
        if on {
            return Vec::new();
        }
        std::mem::take(&mut self.conns).into_keys().collect()
    }

    /// Connections waiting for the user's answer, oldest first.
    pub fn asking(&self) -> Vec<(ConnId, &Conn)> {
        self.conns.iter().filter(|(_, c)| !c.ready()).map(|(id, c)| (*id, c)).collect()
    }

    pub fn conn(&self, conn: ConnId) -> Option<&Conn> {
        self.conns.get(&conn)
    }

    /// For the panel: the switch, the Connected apps list (with which are connected now), the
    /// cards waiting, and the setup snippets for `exe` (the running browser).
    pub fn to_json(&self, exe: &str) -> Value {
        let mut apps = self.clients.to_json();
        for app in apps.as_array_mut().into_iter().flatten() {
            let id = app["id"].as_str().unwrap_or_default().to_string();
            app["connected"] = json!(self.conns.values().any(|c| c.client.as_deref() == Some(id.as_str())));
        }
        let file = |exe: &str| std::path::Path::new(exe).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
        let asks: Vec<Value> = self.asking().into_iter().map(|(id, c)| json!({ "id": id, "name": c.name, "version": c.version, "exe": file(&c.exe), "path": c.exe })).collect();
        json!({ "on": self.on, "apps": apps, "asks": asks, "setup": setup(exe) })
    }
}

/// How to add the browser to Claude Code (a command), Codex and Cursor (their config).
pub fn setup(exe: &str) -> Value {
    // TOML: a literal string unless the path has a quote in it.
    let toml = if exe.contains('\'') { json!(exe).to_string() } else { format!("'{exe}'") };
    let cursor = json!({ "mcpServers": { "browser": { "command": exe, "args": ["--mcp"] } } });
    json!({
        "claude": format!("claude mcp add browser -- \"{exe}\" --mcp"),
        "codex": format!("[mcp_servers.browser]\ncommand = {toml}\nargs = [\"--mcp\"]"),
        "cursor": serde_json::to_string_pretty(&cursor).unwrap_or_default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::outside::fake::CLAUDE_EXE;

    const EXE: &str = CLAUDE_EXE.0;

    fn on() -> Broker {
        Broker::new(true, Clients::in_memory())
    }

    /// Claude Code connects on `conn`, and is allowed (asked the first time only).
    fn allowed(b: &mut Broker, conn: ConnId) {
        match b.hello(conn, "Claude Code", "2.1", EXE, 1) {
            Hello::Ask => assert!(matches!(b.answer(conn, Answer::Allow, 1), Some(Hello::Welcome(_)))),
            Hello::Welcome(_) => {}
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn off_by_default_turns_every_app_away() {
        let mut b = Broker::new(false, Clients::in_memory());
        assert_eq!(b.hello(1, "Claude Code", "", EXE, 1), Hello::Refused(OFF.into()));
        assert!(b.asking().is_empty(), "no card while it's off");
        assert_eq!(b.check_call(1, "read_page", Instant::now()), Err(NOT_READY.into()));
    }

    #[test]
    fn an_app_is_asked_about_once_and_known_after() {
        let mut b = on();
        assert_eq!(b.hello(1, "Claude Code", "2.1", EXE, 10), Hello::Ask);
        assert_eq!(b.asking().len(), 1);
        // Until the user answers, its calls are turned away (and can't answer for it).
        assert_eq!(b.check_call(1, "read_page", Instant::now()), Err(NOT_READY.into()));
        let Some(Hello::Welcome(id)) = b.answer(1, Answer::Allow, 11) else { panic!() };
        assert!(b.asking().is_empty());
        assert_eq!(b.answer(1, Answer::Deny, 12), None, "answered already");
        assert_eq!(b.check_call(1, "read_page", Instant::now()), Ok(()));
        // Next time: no question.
        assert_eq!(b.hello(2, "Claude Code", "2.2", EXE, 20), Hello::Welcome(id.clone()));
        assert_eq!(b.clients.get(&id).unwrap().last_used, 20);
        // The same name from another program: asked again.
        assert_eq!(b.hello(3, "Claude Code", "2.2", r"C:\Temp\claude.exe", 21), Hello::Ask);
    }

    #[test]
    fn allow_once_is_for_this_connection_only() {
        let mut b = on();
        assert_eq!(b.hello(1, "Script", "", "/bin/zsh", 1), Hello::Ask);
        assert!(matches!(b.answer(1, Answer::Once, 1), Some(Hello::Welcome(_))));
        assert!(b.clients.list.is_empty(), "nothing kept");
        assert!(!b.conn(1).unwrap().kept);
        assert_eq!(b.check_call(1, "get_browser_state", Instant::now()), Ok(()));
        assert_eq!(b.hello(2, "Script", "", "/bin/zsh", 2), Hello::Ask);
    }

    #[test]
    fn dont_allow_is_kept_and_ends_the_connection() {
        let mut b = on();
        assert_eq!(b.hello(1, "Spammy", "", "/usr/bin/spammy", 1), Hello::Ask);
        assert_eq!(b.answer(1, Answer::Deny, 1), Some(Hello::Refused(DENIED.into())));
        assert!(b.conn(1).is_none());
        assert_eq!(b.hello(2, "Spammy", "", "/usr/bin/spammy", 2), Hello::Refused(DENIED.into()), "no card again");
    }

    #[test]
    fn an_unknown_or_unpaired_connection_cant_call() {
        let mut b = on();
        assert_eq!(b.check_call(99, "read_page", Instant::now()), Err(NOT_READY.into()));
        b.hello(1, "X", "", "", 1);
        assert_eq!(b.check_call(1, "read_page", Instant::now()), Err(NOT_READY.into()));
    }

    #[test]
    fn tools_the_app_isnt_given_are_refused() {
        let mut b = on();
        allowed(&mut b, 1);
        let now = Instant::now();
        for tool in ["activate_tab", "delete_space", "save_file", "toggle_agent"] {
            let err = b.check_call(1, tool, now).unwrap_err();
            assert!(err.contains("no tool called"), "{tool}: {err}");
        }
        assert_eq!(b.check_call(1, "run_task", now), Ok(()));
    }

    #[test]
    fn calls_are_limited_to_ten_a_second() {
        let mut b = on();
        allowed(&mut b, 1);
        let t0 = Instant::now();
        for i in 0..10 {
            assert_eq!(b.check_call(1, "click", t0), Ok(()), "call {i}");
        }
        assert_eq!(b.check_call(1, "click", t0), Err(TOO_FAST.into()));
        assert_eq!(b.check_call(1, "click", t0 + Duration::from_millis(150)), Ok(()), "one more after a tenth of a second");
        assert_eq!(b.check_call(1, "click", t0 + Duration::from_millis(150)), Err(TOO_FAST.into()));
        assert_eq!(b.check_call(1, "click", t0 + Duration::from_secs(2)), Ok(()));
        // Each app has its own allowance.
        allowed(&mut b, 2);
        assert_eq!(b.check_call(2, "click", t0), Ok(()));
    }

    #[test]
    fn after_the_user_stops_it_an_app_waits_a_minute() {
        let mut b = on();
        allowed(&mut b, 1);
        let t0 = Instant::now();
        b.user_stopped(1, t0);
        assert_eq!(b.check_call(1, "read_page", t0 + Duration::from_secs(5)), Err(STOPPED.into()));
        assert_eq!(b.check_call(1, "read_page", t0 + STOP_COOLDOWN), Ok(()));
    }

    #[test]
    fn removing_an_app_ends_its_connections_mid_task() {
        let mut b = on();
        allowed(&mut b, 1);
        allowed(&mut b, 2);
        assert_eq!(b.hello(3, "Cursor", "", r"C:\Cursor\cursor.exe", 1), Hello::Ask);
        let id = b.conn(1).unwrap().client.clone().unwrap();
        assert_eq!(b.to_json(EXE)["apps"][0]["connected"], true);
        assert_eq!(b.remove_client(&id), vec![1, 2]);
        assert_eq!(b.check_call(1, "read_page", Instant::now()), Err(NOT_READY.into()));
        assert!(b.conn(3).is_some(), "another app's card stays");
        assert_eq!(b.hello(4, "Claude Code", "", EXE, 2), Hello::Ask, "asked again next time");
    }

    #[test]
    fn turning_it_off_ends_every_connection() {
        let mut b = on();
        allowed(&mut b, 1);
        b.hello(2, "Cursor", "", "", 1);
        assert_eq!(b.set_on(false), vec![1, 2]);
        assert!(b.conns.is_empty());
        assert_eq!(b.hello(3, "Claude Code", "", EXE, 2), Hello::Refused(OFF.into()));
        assert!(b.set_on(true).is_empty());
        assert!(matches!(b.hello(4, "Claude Code", "", EXE, 3), Hello::Welcome(_)), "still allowed when turned back on");
    }

    #[test]
    fn two_apps_at_once_get_their_own_cards() {
        let mut b = on();
        assert_eq!(b.hello(1, "Claude Code", "", EXE, 1), Hello::Ask);
        assert_eq!(b.hello(2, "Cursor", "", r"C:\Cursor\cursor.exe", 1), Hello::Ask);
        let asks = b.to_json(EXE)["asks"].clone();
        assert_eq!((asks[0]["name"].as_str(), asks[1]["name"].as_str()), (Some("Claude Code"), Some("Cursor")));
        assert_eq!(asks[0]["exe"], CLAUDE_EXE.1);
        assert_eq!(asks[0]["path"], b.conn(1).unwrap().exe.as_str(), "the card shows where the program is");
        assert!(matches!(b.answer(2, Answer::Allow, 2), Some(Hello::Welcome(_))));
        assert_eq!(b.asking().len(), 1, "the other still waits");
        assert_eq!(b.check_call(1, "read_page", Instant::now()), Err(NOT_READY.into()));
        // A card goes when its app goes.
        b.closed(1);
        assert!(b.asking().is_empty());
    }

    #[test]
    fn too_many_cards_at_once_are_turned_away() {
        let mut b = on();
        for i in 0..MAX_ASKING as u64 {
            assert_eq!(b.hello(i, &format!("App {i}"), "", "", 1), Hello::Ask);
        }
        assert_eq!(b.hello(9, "One more", "", "", 1), Hello::Refused(BUSY_ASKING.into()));
    }

    #[test]
    fn setup_shows_the_real_path_for_each_tool() {
        let s = setup(r"C:\Program Files\Browser\browser.exe");
        assert_eq!(s["claude"], r#"claude mcp add browser -- "C:\Program Files\Browser\browser.exe" --mcp"#);
        let codex = s["codex"].as_str().unwrap();
        assert!(codex.contains("[mcp_servers.browser]") && codex.contains(r"command = 'C:\Program Files\Browser\browser.exe'") && codex.contains(r#"args = ["--mcp"]"#), "{codex}");
        let cursor: Value = serde_json::from_str(s["cursor"].as_str().unwrap()).unwrap();
        assert_eq!(cursor["mcpServers"]["browser"]["command"], r"C:\Program Files\Browser\browser.exe");
        assert_eq!(cursor["mcpServers"]["browser"]["args"], json!(["--mcp"]));
        // A Mac path, and one TOML can't hold in single quotes.
        let mac = setup("/Applications/Browser.app/Contents/MacOS/browser");
        assert_eq!(mac["claude"], r#"claude mcp add browser -- "/Applications/Browser.app/Contents/MacOS/browser" --mcp"#);
        let odd = setup(r"C:\it's\browser.exe");
        assert!(odd["codex"].as_str().unwrap().contains(r#"command = "C:\\it's\\browser.exe""#));
    }
}
