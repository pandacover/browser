//! Chats kept between runs, in the profile's `chats/` folder:
//!
//! ```text
//! chats/index.json               [{ id, title, provider, model, updated, rows }], newest first
//! chats/<id>.json                one chat: what was sent to the model and what the panel showed
//! chats/<id>/shot-<call>.jpg     its screenshots, named in the chat instead of kept as base64
//! ```
//!
//! Each model turn is stored exactly as the provider sent it (thinking signatures, compaction
//! blocks, encrypted reasoning): without them a continued chat would be refused. Nothing from
//! the credential store is ever written: requests are built when they're sent, and their
//! headers aren't kept.
//!
//! Saved chats hold what pages said (email subjects, documents), so they follow the user's
//! retention setting, and deleting one removes its files.

use std::path::PathBuf;

use base64::Engine;
use serde_json::{Value, json};

use super::{
    Chat, Row, RowKind, StepState,
    types::{Item, Provider, ToolOutput, ToolResult},
};
use crate::session::write_atomic;

/// How long chats are kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keep {
    Days(u32),
    Forever,
    /// Nothing is written, and what was kept is deleted.
    Never,
}

impl Default for Keep {
    fn default() -> Self {
        Keep::Days(30)
    }
}

impl Keep {
    pub const CHOICES: [Keep; 4] = [Keep::Days(7), Keep::Days(30), Keep::Forever, Keep::Never];

    pub fn from_json(v: &Value) -> Keep {
        match v {
            Value::Number(n) => n.as_u64().filter(|d| *d > 0).map_or(Keep::default(), |d| Keep::Days(d.min(36_500) as u32)),
            Value::String(s) if s == "forever" => Keep::Forever,
            Value::String(s) if s == "never" => Keep::Never,
            _ => Keep::default(),
        }
    }

    pub fn to_json(self) -> Value {
        match self {
            Keep::Days(d) => json!(d),
            Keep::Forever => json!("forever"),
            Keep::Never => json!("never"),
        }
    }

    /// What the panel says.
    pub fn label(self) -> String {
        match self {
            Keep::Days(d) => format!("{d} days"),
            Keep::Forever => "Forever".into(),
            Keep::Never => "Don't keep".into(),
        }
    }
}

/// A chat in the index: enough for the chat menu without reading the chat.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub id: u64,
    pub title: String,
    pub provider: Provider,
    pub model: String,
    /// Unix seconds.
    pub updated: u64,
    pub rows: usize,
}

impl Entry {
    fn to_json(&self) -> Value {
        json!({ "id": self.id, "title": self.title, "provider": self.provider.name(), "model": self.model, "updated": self.updated, "rows": self.rows })
    }

    fn from_json(v: &Value) -> Option<Entry> {
        Some(Entry {
            id: v["id"].as_u64()?,
            title: v["title"].as_str().unwrap_or_default().into(),
            provider: Provider::from_name(v["provider"].as_str()?)?,
            model: v["model"].as_str().unwrap_or_default().into(),
            updated: v["updated"].as_u64().unwrap_or(0),
            rows: v["rows"].as_u64().unwrap_or(0) as usize,
        })
    }
}

/// A new chat's id: random, so ids from earlier runs never collide, and under 2^53 so the panel's
/// JavaScript reads it exactly.
pub fn new_id() -> u64 {
    let mut b = [0u8; 8];
    let _ = getrandom::fill(&mut b);
    (u64::from_le_bytes(b) & ((1 << 53) - 1)).max(1)
}

pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// What the model was told about calls the browser closed on.
pub const CLOSED_CALL: &str = "The browser was closed before this ran.";
/// The row a chat the browser closed mid-task gets.
pub const CLOSED_ROW: &str = "Stopped: the browser closed.";

/// A chat that was running when the browser closed: its open calls get results (so the history
/// is valid for both providers), steps still running are marked failed, and a row offers
/// Continue. Nothing runs by itself. Returns whether it was running.
pub fn settle(chat: &mut Chat, next_row: &mut u64) -> bool {
    if !chat.running {
        return false;
    }
    chat.running = false;
    chat.close_calls(CLOSED_CALL);
    for r in &mut chat.rows {
        if let RowKind::Step { state: state @ StepState::Running, .. } = &mut r.kind {
            *state = StepState::Failed;
            r.detail = "The browser closed.".into();
        }
    }
    *next_row += 1;
    chat.rows.push(Row { id: *next_row, kind: RowKind::Resume, text: CLOSED_ROW.into(), detail: String::new() });
    true
}

pub struct ChatStore {
    dir: PathBuf,
}

impl ChatStore {
    pub fn new(dir: impl Into<PathBuf>) -> ChatStore {
        ChatStore { dir: dir.into() }
    }

    fn chat_path(&self, id: u64) -> PathBuf {
        self.dir.join(format!("{id}.json"))
    }

    fn shots_dir(&self, id: u64) -> PathBuf {
        self.dir.join(id.to_string())
    }

    fn index_path(&self) -> PathBuf {
        self.dir.join("index.json")
    }

    /// The saved chats, newest first. Rebuilt from the chat files if the index is missing or
    /// damaged; an entry whose file is gone is dropped.
    pub fn index(&self) -> Vec<Entry> {
        let parsed = std::fs::read_to_string(self.index_path())
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .and_then(|v| v.as_array().map(|a| a.iter().filter_map(Entry::from_json).collect::<Vec<_>>()));
        let mut entries = match parsed {
            Some(list) => list.into_iter().filter(|e| self.chat_path(e.id).is_file()).collect(),
            None => self.rebuild(),
        };
        entries.sort_by(|a, b| b.updated.cmp(&a.updated));
        entries
    }

    /// Every chat file that reads, as index entries.
    fn rebuild(&self) -> Vec<Entry> {
        let Ok(dir) = std::fs::read_dir(&self.dir) else { return Vec::new() };
        dir.flatten()
            .filter_map(|f| {
                let name = f.file_name().into_string().ok()?;
                let id: u64 = name.strip_suffix(".json")?.parse().ok()?;
                let v: Value = serde_json::from_str(&std::fs::read_to_string(f.path()).ok()?).ok()?;
                let chat = chat_from_json(&v, |_| None)?;
                (chat.id == id).then(|| entry(&chat, v["updated"].as_u64().unwrap_or(0)))
            })
            .collect()
    }

    fn write_index(&self, entries: &[Entry]) {
        write_atomic(&self.index_path(), Value::Array(entries.iter().map(Entry::to_json).collect()).to_string());
    }

    /// Write a chat (and any screenshot not written yet), and put it first in the index.
    pub fn save(&self, chat: &Chat, updated: u64) {
        let shots = self.shots_dir(chat.id);
        let mut store_shot = |call_id: &str, base64: &str| -> String {
            let name = shot_name(call_id);
            let path = shots.join(&name);
            if !path.exists() {
                if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(base64) {
                    write_atomic(&path, bytes);
                }
            }
            name
        };
        let mut v = chat_to_json(chat, &mut store_shot);
        v["updated"] = json!(updated);
        write_atomic(&self.chat_path(chat.id), v.to_string());
        let mut entries = self.index();
        entries.retain(|e| e.id != chat.id);
        entries.insert(0, entry(chat, updated));
        self.write_index(&entries);
    }

    /// A saved chat, with its screenshots read back. None if it's missing or damaged.
    pub fn load(&self, id: u64) -> Option<Chat> {
        let v: Value = serde_json::from_str(&std::fs::read_to_string(self.chat_path(id)).ok()?).ok()?;
        let shots = self.shots_dir(id);
        let chat = chat_from_json(&v, |name| {
            // Only a plain file name in the chat's own folder.
            if name.is_empty() || name.contains(['/', '\\']) || name.contains("..") {
                return None;
            }
            std::fs::read(shots.join(name)).ok().map(|b| base64::engine::general_purpose::STANDARD.encode(b))
        })?;
        (chat.id == id).then_some(chat)
    }

    /// Delete a chat's files, not just its index entry.
    pub fn delete(&self, id: u64) {
        let _ = std::fs::remove_file(self.chat_path(id));
        let _ = std::fs::remove_dir_all(self.shots_dir(id));
        let mut entries = self.index();
        entries.retain(|e| e.id != id);
        self.write_index(&entries);
    }

    /// Delete every saved chat (the whole folder).
    pub fn delete_all(&self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }

    /// Delete what the retention setting no longer keeps. Returns the ids deleted.
    pub fn purge(&self, keep: Keep, now: u64) -> Vec<u64> {
        let entries = self.index();
        let gone: Vec<u64> = match keep {
            Keep::Forever => Vec::new(),
            Keep::Never => entries.iter().map(|e| e.id).collect(),
            Keep::Days(d) => entries.iter().filter(|e| e.updated + u64::from(d) * 86_400 < now).map(|e| e.id).collect(),
        };
        if keep == Keep::Never {
            self.delete_all();
        } else {
            for id in &gone {
                self.delete(*id);
            }
        }
        gone
    }

    #[cfg(test)]
    pub fn dir(&self) -> &std::path::Path {
        &self.dir
    }
}

fn entry(chat: &Chat, updated: u64) -> Entry {
    Entry { id: chat.id, title: chat.title.clone(), provider: chat.provider, model: chat.model.clone(), updated, rows: chat.rows.len() }
}

/// A screenshot's file name, from its call id (letters, digits, `-` and `_` only).
fn shot_name(call_id: &str) -> String {
    let safe: String = call_id.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').take(80).collect();
    format!("shot-{safe}.jpg")
}

fn media_type(s: &str) -> &'static str {
    match s {
        "image/png" => "image/png",
        "image/webp" => "image/webp",
        _ => "image/jpeg",
    }
}

fn result_to_json(r: &ToolResult, store_shot: &mut dyn FnMut(&str, &str) -> String) -> Value {
    match &r.output {
        ToolOutput::Text(t) => json!({ "id": r.call_id, "error": r.is_error, "text": t }),
        ToolOutput::Image { base64, media_type, note } => {
            json!({ "id": r.call_id, "error": r.is_error, "image": store_shot(&r.call_id, base64), "mediaType": media_type, "note": note })
        }
    }
}

fn result_from_json(v: &Value, shot: &dyn Fn(&str) -> Option<String>) -> Option<ToolResult> {
    let call_id = v["id"].as_str()?.to_string();
    let is_error = v["error"].as_bool().unwrap_or(false);
    let output = match v["image"].as_str() {
        Some(name) => match shot(name) {
            Some(base64) => ToolOutput::Image {
                base64,
                media_type: media_type(v["mediaType"].as_str().unwrap_or_default()),
                note: v["note"].as_str().unwrap_or_default().into(),
            },
            None => ToolOutput::Text("[This screenshot is no longer saved.]".into()),
        },
        None => ToolOutput::Text(v["text"].as_str().unwrap_or_default().into()),
    };
    Some(ToolResult { call_id, output, is_error })
}

/// A chat as saved. Screenshots go through `store_shot` (call id, base64) -> file name.
pub fn chat_to_json(chat: &Chat, store_shot: &mut dyn FnMut(&str, &str) -> String) -> Value {
    let history: Vec<Value> = chat
        .history
        .iter()
        .map(|item| match item {
            Item::User(t) => json!({ "user": t }),
            Item::Assistant(raw) => json!({ "assistant": raw }),
            Item::ToolResults(rs) => json!({ "results": rs.iter().map(|r| result_to_json(r, store_shot)).collect::<Vec<_>>() }),
        })
        .collect();
    json!({
        "version": 1,
        "id": chat.id,
        "provider": chat.provider.name(),
        "model": chat.model,
        "effort": chat.effort,
        "title": chat.title,
        "running": chat.running,
        "trimHere": chat.trim_here,
        "notesSent": chat.notes_sent.iter().collect::<Vec<_>>(),
        "tools": chat.tools.as_ref().map(|t| t.iter().map(super::mcp::ToolSpec::to_json).collect::<Vec<_>>()),
        "research": chat.research.as_ref().map(super::research::Research::to_json),
        "history": history,
        "openCalls": chat.open_calls,
        "results": chat.results.iter().map(|r| result_to_json(r, store_shot)).collect::<Vec<_>>(),
        "rows": chat.rows.iter().map(Row::to_json).collect::<Vec<_>>(),
    })
}

/// A saved chat. `shot` reads a screenshot back by file name, as base64.
pub fn chat_from_json(v: &Value, shot: impl Fn(&str) -> Option<String>) -> Option<Chat> {
    let id = v["id"].as_u64()?;
    let provider = Provider::from_name(v["provider"].as_str()?)?;
    let mut chat = Chat::new(id, provider, v["model"].as_str()?.to_string());
    chat.effort = v["effort"].as_str().filter(|e| super::EFFORTS.contains(e)).map(str::to_string);
    chat.title = v["title"].as_str().unwrap_or_default().into();
    chat.running = v["running"].as_bool().unwrap_or(false);
    chat.trim_here = v["trimHere"].as_bool().unwrap_or(false);
    chat.notes_sent = v["notesSent"].as_array().into_iter().flatten().filter_map(|n| n.as_str().map(str::to_string)).collect();
    chat.tools = v["tools"].as_array().map(|t| t.iter().filter_map(super::mcp::ToolSpec::from_json).collect());
    chat.research = v.get("research").filter(|r| r.is_object()).map(super::research::Research::from_json);
    for item in v["history"].as_array()? {
        chat.history.push(if let Some(t) = item["user"].as_str() {
            Item::User(t.into())
        } else if let Some(raw) = item.get("assistant") {
            Item::Assistant(raw.clone())
        } else {
            Item::ToolResults(item["results"].as_array()?.iter().map(|r| result_from_json(r, &shot)).collect::<Option<_>>()?)
        });
    }
    chat.open_calls = v["openCalls"].as_array().into_iter().flatten().filter_map(|c| c.as_str().map(str::to_string)).collect();
    chat.results = v["results"].as_array().into_iter().flatten().filter_map(|r| result_from_json(r, &shot)).collect();
    chat.rows = v["rows"].as_array().into_iter().flatten().filter_map(Row::from_json).collect();
    Some(chat)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::{anthropic, openai, system_prompt};

    /// A fresh folder under the system's temp folder (never the real profile).
    pub fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("browser-test-{name}-{}-{}", std::process::id(), new_id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn shot_base64() -> String {
        base64::engine::general_purpose::STANDARD.encode(include_bytes!("../../tests/fixtures/screenshot.jpg"))
    }

    /// A chat with every kind of entry: thinking with its signature, a compaction block, a
    /// screenshot, an error, encrypted reasoning, open calls and a partial result.
    fn sample(id: u64) -> Chat {
        let mut c = Chat::new(id, Provider::Anthropic, "claude-opus-5-5".into());
        c.effort = Some("high".into());
        c.title = "Label my “emails”".into();
        c.history = vec![
            Item::User("Label my emails.\n\n<page url=\"https://mail.example/\">…</page>".into()),
            Item::Assistant(json!([
                { "type": "compaction", "content": "Earlier: 40 emails labelled." },
                { "type": "thinking", "thinking": "Reading the inbox.", "signature": "EqQBCkYIARgCKkA+/=" },
                { "type": "tool_use", "id": "toolu_01", "name": "screenshot", "input": {} },
                { "type": "tool_use", "id": "toolu_02", "name": "read_page", "input": { "tab_id": 3 } },
            ])),
            Item::ToolResults(vec![
                ToolResult { call_id: "toolu_01".into(), output: ToolOutput::Image { base64: shot_base64(), media_type: "image/jpeg", note: "Screenshot of tab 3.".into() }, is_error: false },
                ToolResult::error("toolu_02", "The page couldn't run that."),
            ]),
            Item::Assistant(json!([
                { "type": "reasoning", "summary": [], "encrypted_content": "gAAAAB…==" },
                { "type": "function_call", "call_id": "call_9", "name": "click", "arguments": "{\"ref\":\"e1\"}" },
                { "type": "function_call", "call_id": "call_10", "name": "click", "arguments": "{\"ref\":\"e2\"}" },
            ])),
        ];
        c.open_calls = vec!["call_9".into(), "call_10".into()];
        c.results = vec![ToolResult { call_id: "call_9".into(), output: ToolOutput::Text("Clicked.".into()), is_error: false }];
        c.rows = vec![
            Row { id: 1, kind: RowKind::User, text: "Label my emails.".into(), detail: String::new() },
            Row { id: 2, kind: RowKind::Step { state: StepState::Done, undo: false }, text: "Took a screenshot".into(), detail: String::new() },
            Row { id: 3, kind: RowKind::Step { state: StepState::Running, undo: false }, text: "Clicking".into(), detail: String::new() },
        ];
        c.running = true;
        c.notes_sent.insert("gmail".into());
        c.tools = Some(vec![super::super::mcp::ToolSpec {
            server: "files".into(),
            server_name: "Files".into(),
            tool: "read_file".into(),
            title: "Read file".into(),
            description: "Reads a file.".into(),
            input_schema: json!({ "type": "object", "properties": { "path": { "type": "string" } } }),
            schema: json!({ "type": "object", "properties": { "path": { "type": "string" } } }),
            read_only: true,
            destructive: false,
            flat: "mcp_files__read_file".into(),
            short: "read_file".into(),
        }]);
        c
    }

    fn same(a: &Chat, b: &Chat) {
        assert_eq!((a.id, a.provider, &a.model, &a.title, a.running, a.trim_here), (b.id, b.provider, &b.model, &b.title, b.running, b.trim_here));
        assert_eq!(a.history, b.history);
        assert_eq!(a.open_calls, b.open_calls);
        assert_eq!(a.results, b.results);
        assert_eq!(a.rows, b.rows);
        assert_eq!(a.notes_sent, b.notes_sent);
        assert_eq!(a.tools, b.tools);
    }

    #[test]
    fn a_chat_round_trips_byte_for_byte() {
        let store = ChatStore::new(temp_dir("roundtrip"));
        let c = sample(7);
        store.save(&c, 1000);
        let back = store.load(7).unwrap();
        same(&c, &back);
        assert_eq!(back.effort.as_deref(), Some("high"));
        // The turns that must go back unchanged are identical once serialized.
        let (Item::Assistant(raw), Item::Assistant(before)) = (&back.history[1], &c.history[1]) else { panic!() };
        assert_eq!(raw.to_string(), before.to_string());
        assert_eq!(raw[0]["type"], "compaction");
        assert_eq!(raw[1]["signature"], "EqQBCkYIARgCKkA+/=");
        let Item::Assistant(raw) = &back.history[3] else { panic!() };
        assert_eq!(raw[0]["encrypted_content"], "gAAAAB…==");
        let _ = std::fs::remove_dir_all(store.dir());
    }

    #[test]
    fn screenshots_are_files_not_base64() {
        let store = ChatStore::new(temp_dir("shots"));
        store.save(&sample(8), 1000);
        let text = std::fs::read_to_string(store.dir().join("8.json")).unwrap();
        assert!(!text.contains(&shot_base64()[..200]), "no base64 in the chat file");
        assert!(text.contains("\"image\":\"shot-toolu_01.jpg\""));
        let file = std::fs::read(store.dir().join("8").join("shot-toolu_01.jpg")).unwrap();
        assert_eq!(file, include_bytes!("../../tests/fixtures/screenshot.jpg"));
        // A screenshot someone deleted: the chat still loads, with a note in its place.
        std::fs::remove_file(store.dir().join("8").join("shot-toolu_01.jpg")).unwrap();
        let back = store.load(8).unwrap();
        let Item::ToolResults(r) = &back.history[2] else { panic!() };
        assert_eq!(r[0].output, ToolOutput::Text("[This screenshot is no longer saved.]".into()));
        assert_eq!(shot_name("../../evil\\x"), "shot-evilx.jpg");
        let _ = std::fs::remove_dir_all(store.dir());
    }

    #[test]
    fn the_index_lists_newest_first_and_survives_damage() {
        let store = ChatStore::new(temp_dir("index"));
        assert!(store.index().is_empty(), "no folder yet: nothing saved");
        assert!(store.load(1).is_none());
        let mut a = sample(1);
        a.title = "A".into();
        store.save(&a, 100);
        let mut b = sample(2);
        b.title = "B".into();
        store.save(&b, 200);
        store.save(&a, 300);
        let titles = |s: &ChatStore| s.index().iter().map(|e| e.title.clone()).collect::<Vec<_>>();
        assert_eq!(titles(&store), ["A", "B"]);
        assert_eq!(store.index()[0], Entry { id: 1, title: "A".into(), provider: Provider::Anthropic, model: "claude-opus-5-5".into(), updated: 300, rows: 3 });
        // A damaged index is rebuilt from the chats.
        std::fs::write(store.dir().join("index.json"), "{not json").unwrap();
        assert_eq!(titles(&store), ["A", "B"]);
        std::fs::remove_file(store.dir().join("index.json")).unwrap();
        assert_eq!(titles(&store), ["A", "B"]);
        // A chat file that's gone or damaged: dropped from the list, and doesn't load.
        std::fs::remove_file(store.dir().join("2.json")).unwrap();
        assert_eq!(titles(&store), ["A"]);
        std::fs::write(store.dir().join("1.json"), "{\"id\":1,\"provider\":").unwrap();
        assert!(store.load(1).is_none());
        let _ = std::fs::remove_file(store.dir().join("index.json"));
        assert!(store.index().is_empty());
        let _ = std::fs::remove_dir_all(store.dir());
    }

    #[test]
    fn a_chat_saved_without_the_newer_fields_still_loads() {
        // The first format: no version, running, trimHere, openCalls or results.
        let v = json!({ "id": 5, "provider": "chatgpt", "model": "gpt-6.2-sol", "title": "Old", "history": [{ "user": "hi" }], "rows": [{ "id": 1, "kind": "user", "text": "hi", "detail": "" }] });
        let c = chat_from_json(&v, |_| None).unwrap();
        assert_eq!(c.effort, None);
        assert_eq!((c.provider, c.running, c.trim_here, c.history.len(), c.rows.len()), (Provider::ChatGpt, false, false, 1, 1));
        assert!(chat_from_json(&json!({ "id": 5, "provider": "nobody", "model": "m", "history": [] }), |_| None).is_none());
        assert!(chat_from_json(&json!({ "id": 5, "provider": "openai", "model": "m", "history": [{ "results": [{ "text": "no id" }] }] }), |_| None).is_none());
    }

    #[test]
    fn a_chat_the_browser_closed_on_is_settled_not_restarted() {
        let mut c = sample(9);
        let mut next = 50;
        assert!(settle(&mut c, &mut next));
        assert!(!c.running && c.open_calls.is_empty() && c.results.is_empty());
        let Some(Item::ToolResults(r)) = c.history.last() else { panic!("the open calls got results") };
        assert_eq!(r.iter().map(|r| r.call_id.as_str()).collect::<Vec<_>>(), ["call_9", "call_10"]);
        assert!(!r[0].is_error, "the result it had is kept");
        assert_eq!((r[1].is_error, &r[1].output), (true, &ToolOutput::Text(CLOSED_CALL.into())));
        assert_eq!(c.rows[2].kind, RowKind::Step { state: StepState::Failed, undo: false });
        let last = c.rows.last().unwrap();
        assert_eq!((last.id, &last.kind, last.text.as_str()), (51, &RowKind::Resume, CLOSED_ROW));
        // Valid for both providers: every call has its result.
        let a = anthropic::body("claude-opus-5-5", "low", "s", &[], &c.history);
        assert_eq!(a["messages"].as_array().unwrap().last().unwrap()["content"].as_array().unwrap().len(), 2);
        let o = openai::body("m", "s", &[], &c.history);
        assert_eq!(o["input"].as_array().unwrap().iter().filter(|i| i["type"] == "function_call_output").count(), 4);
        // A chat that wasn't running is left alone.
        let before = c.rows.len();
        assert!(!settle(&mut c, &mut next));
        assert_eq!(c.rows.len(), before);
    }

    #[test]
    fn retention_deletes_old_chats_files_and_all() {
        let store = ChatStore::new(temp_dir("purge"));
        let day = 86_400;
        let now = 100 * day;
        store.save(&sample(1), now - 31 * day);
        store.save(&sample(2), now - 29 * day);
        store.save(&sample(3), now - 8 * day);
        assert!(store.dir().join("1").join("shot-toolu_01.jpg").exists());
        assert!(store.purge(Keep::Forever, now).is_empty());
        assert_eq!(store.purge(Keep::Days(30), now), vec![1]);
        assert!(!store.dir().join("1.json").exists() && !store.dir().join("1").exists(), "files go, not just the entry");
        assert_eq!(store.index().iter().map(|e| e.id).collect::<Vec<_>>(), [3, 2]);
        assert_eq!(store.purge(Keep::Days(7), now), vec![3, 2]);
        store.save(&sample(4), now);
        assert_eq!(store.purge(Keep::Never, now), vec![4]);
        assert!(!store.dir().exists(), "don't keep: the folder goes");
    }

    #[test]
    fn delete_removes_the_files() {
        let store = ChatStore::new(temp_dir("delete"));
        store.save(&sample(1), 10);
        store.save(&sample(2), 20);
        store.delete(1);
        assert!(!store.dir().join("1.json").exists() && !store.dir().join("1").exists());
        assert_eq!(store.index().len(), 1);
        store.delete_all();
        assert!(!store.dir().exists());
    }

    #[test]
    fn no_key_or_token_is_ever_saved() {
        let store = ChatStore::new(temp_dir("nokey"));
        let key = "sk-ant-api03-SECRETSECRETSECRET";
        let mut c = sample(11);
        // Build the request as the browser would, with the key, then save the chat.
        let body = anthropic::body(&c.model, "low", &system_prompt("Anthropic", false, false), &[], &c.history).to_string();
        let headers = anthropic::headers(key, &c.model, &body);
        assert!(headers.iter().any(|(_, v)| v == key));
        c.history.push(Item::User("thanks".into()));
        store.save(&c, 5);
        for f in walk(store.dir()) {
            let bytes = std::fs::read(&f).unwrap();
            assert!(!String::from_utf8_lossy(&bytes).contains("SECRETSECRET"), "{f:?}");
        }
        let _ = std::fs::remove_dir_all(store.dir());
    }

    fn walk(dir: &std::path::Path) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for f in std::fs::read_dir(dir).unwrap().flatten() {
            if f.path().is_dir() { out.extend(walk(&f.path())) } else { out.push(f.path()) }
        }
        out
    }

    #[test]
    fn ids_are_random_and_fit_in_javascript() {
        let ids: Vec<u64> = (0..100).map(|_| new_id()).collect();
        assert!(ids.iter().all(|&id| id > 0 && id < (1 << 53)));
        let mut unique = ids.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), ids.len());
    }
}
