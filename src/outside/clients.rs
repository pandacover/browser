//! The apps the user let use the browser (or turned down), in `clients.json` in the profile:
//! `{name, exe, first_seen, last_used, allowed}` each, and the switch (`on`). An app is known by the name it gives and
//! the program that connected (the executable's path), so another program giving the same name,
//! or the same app moved or replaced, is asked about again. No keys or tokens are kept here.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

#[derive(Clone, Debug, PartialEq)]
pub struct Client {
    pub id: String,
    pub name: String,
    /// The connecting program's path ("" when it couldn't be read).
    pub exe: String,
    pub first_seen: u64,
    pub last_used: u64,
    pub allowed: bool,
}

/// What the browser knows about an app that says hello.
#[derive(Clone, Debug, PartialEq)]
pub enum Known {
    /// Allowed before: its id.
    Allowed(String),
    /// Turned down before.
    Denied,
    /// Never seen (or its program changed): ask.
    Unknown,
}

#[derive(Default)]
pub struct Clients {
    path: Option<PathBuf>,
    /// The switch: whether other apps may use the browser at all (off until the user turns it on).
    pub on: bool,
    pub list: Vec<Client>,
}

/// Paths compare without case on Windows (`C:\Tools` and `c:\tools` are one program).
fn same_exe(a: &str, b: &str) -> bool {
    if cfg!(windows) { a.eq_ignore_ascii_case(b) } else { a == b }
}

fn new_id() -> String {
    let mut b = [0u8; 6];
    let _ = getrandom::fill(&mut b);
    format!("c{}", b.iter().map(|x| format!("{x:02x}")).collect::<String>())
}

impl Clients {
    /// The list kept at `path` (empty if there's none or it can't be read).
    pub fn load(path: &Path) -> Clients {
        let kept = std::fs::read_to_string(path).ok().and_then(|raw| serde_json::from_str::<Value>(&raw).ok()).unwrap_or_default();
        let on = kept["on"].as_bool().unwrap_or(false);
        let list = kept["clients"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .filter_map(|c| {
                Some(Client {
                    id: c["id"].as_str().filter(|s| !s.is_empty())?.to_string(),
                    name: c["name"].as_str()?.to_string(),
                    exe: c["exe"].as_str().unwrap_or_default().to_string(),
                    first_seen: c["first_seen"].as_u64().unwrap_or(0),
                    last_used: c["last_used"].as_u64().unwrap_or(0),
                    allowed: c["allowed"].as_bool().unwrap_or(false),
                })
            })
            .collect();
        Clients { path: Some(path.to_path_buf()), on, list }
    }

    /// A list kept nowhere (tests).
    #[cfg(test)]
    pub fn in_memory() -> Clients {
        Clients::default()
    }

    pub fn save(&self) {
        let Some(path) = &self.path else { return };
        let list: Vec<Value> = self
            .list
            .iter()
            .map(|c| json!({ "id": c.id, "name": c.name, "exe": c.exe, "first_seen": c.first_seen, "last_used": c.last_used, "allowed": c.allowed }))
            .collect();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let text = serde_json::to_string_pretty(&json!({ "on": self.on, "clients": list })).unwrap_or_default();
        // Written whole, then moved over the old file, so a crash never leaves half a list.
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, path);
        }
    }

    fn find(&self, name: &str, exe: &str) -> Option<&Client> {
        // An unread path ("") never matches: an app is only known by a program that was read.
        self.list.iter().find(|c| c.name == name && !exe.is_empty() && same_exe(&c.exe, exe))
    }

    pub fn decide(&self, name: &str, exe: &str) -> Known {
        match self.find(name, exe) {
            Some(c) if c.allowed => Known::Allowed(c.id.clone()),
            Some(_) => Known::Denied,
            None => Known::Unknown,
        }
    }

    /// Remember the user's answer for this app (replacing what was kept for it). Returns its id.
    pub fn remember(&mut self, name: &str, exe: &str, allowed: bool, now: u64) -> String {
        let first_seen = self.find(name, exe).map_or(now, |c| c.first_seen);
        self.list.retain(|c| !(c.name == name && same_exe(&c.exe, exe)));
        let id = new_id();
        self.list.push(Client { id: id.clone(), name: name.to_string(), exe: exe.to_string(), first_seen, last_used: now, allowed });
        id
    }

    pub fn touch(&mut self, id: &str, now: u64) {
        if let Some(c) = self.list.iter_mut().find(|c| c.id == id) {
            c.last_used = now;
        }
    }

    pub fn remove(&mut self, id: &str) -> bool {
        let before = self.list.len();
        self.list.retain(|c| c.id != id);
        self.list.len() != before
    }

    #[cfg(test)]
    pub fn get(&self, id: &str) -> Option<&Client> {
        self.list.iter().find(|c| c.id == id)
    }

    /// For the Connected apps list: most recently used first.
    pub fn to_json(&self) -> Value {
        let mut list: Vec<&Client> = self.list.iter().collect();
        list.sort_by_key(|c| std::cmp::Reverse(c.last_used));
        let exe_name = |exe: &str| Path::new(exe).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
        Value::Array(
            list.into_iter()
                .map(|c| json!({ "id": c.id, "name": c.name, "exe": exe_name(&c.exe), "lastUsed": c.last_used, "allowed": c.allowed }))
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::outside::fake::CLAUDE_EXE;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("browser-clients-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("clients.json")
    }

    #[test]
    fn an_allowed_app_is_known_by_its_name_and_program() {
        let mut c = Clients::in_memory();
        let (exe, _) = CLAUDE_EXE;
        assert_eq!(c.decide("Claude Code", exe), Known::Unknown);
        let id = c.remember("Claude Code", exe, true, 100);
        assert_eq!(c.decide("Claude Code", exe), Known::Allowed(id.clone()));
        if cfg!(windows) {
            assert_eq!(c.decide("Claude Code", r"c:\tools\CLAUDE.EXE"), Known::Allowed(id.clone()), "one program, any case");
        }
        // Another name from the same program, or the same name from another program: ask again.
        assert_eq!(c.decide("Cursor", exe), Known::Unknown);
        assert_eq!(c.decide("Claude Code", r"C:\Users\me\Downloads\claude.exe"), Known::Unknown, "a changed executable path asks again");
        // An unreadable path never matches one that was read.
        assert_eq!(c.decide("Claude Code", ""), Known::Unknown);
    }

    #[test]
    fn a_turned_down_app_stays_turned_down_until_removed() {
        let mut c = Clients::in_memory();
        let id = c.remember("Spammy", "/usr/bin/spammy", false, 5);
        assert_eq!(c.decide("Spammy", "/usr/bin/spammy"), Known::Denied);
        // Allowing it later replaces the answer (one entry).
        let again = c.remember("Spammy", "/usr/bin/spammy", true, 6);
        assert_eq!(c.list.len(), 1);
        assert_eq!(c.decide("Spammy", "/usr/bin/spammy"), Known::Allowed(again.clone()));
        assert!(c.remove(&again));
        assert!(!c.remove(&id), "already gone");
        assert_eq!(c.decide("Spammy", "/usr/bin/spammy"), Known::Unknown);
    }

    #[test]
    fn the_list_is_kept_in_clients_json_without_secrets() {
        let path = temp("keep");
        let mut c = Clients::load(&path);
        assert!(c.list.is_empty(), "nothing there yet");
        let (exe, filename) = CLAUDE_EXE;
        let id = c.remember("Claude Code", exe, true, 100);
        c.touch(&id, 250);
        c.save();
        let raw = std::fs::read_to_string(&path).unwrap();
        let v: Value = serde_json::from_str(&raw).unwrap();
        let kept = &v["clients"][0];
        assert_eq!(kept["name"], "Claude Code");
        assert_eq!((kept["first_seen"].as_u64(), kept["last_used"].as_u64(), kept["allowed"].as_bool()), (Some(100), Some(250), Some(true)));
        let again = Clients::load(&path);
        assert_eq!(again.list, c.list);
        assert_eq!(again.to_json()[0]["exe"], filename, "the list shows the program's file name");
        // A broken file is an empty list, not a crash.
        std::fs::write(&path, "{nope").unwrap();
        assert!(Clients::load(&path).list.is_empty());
    }

    #[test]
    fn the_switch_is_kept_and_off_until_turned_on() {
        let path = temp("switch");
        assert!(!Clients::load(&path).on, "off by default");
        let mut c = Clients::load(&path);
        c.on = true;
        c.save();
        assert!(Clients::load(&path).on);
        std::fs::write(&path, "{nope").unwrap();
        assert!(!Clients::load(&path).on, "a broken file is off");
    }
}
