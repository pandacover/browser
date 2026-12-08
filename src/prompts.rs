//! Saved prompts: text the user runs often, picked from the composer's `/` menu. Kept in
//! `prompts.json` in the profile, most recently used first. They're the user's own text, so the
//! panel gets them in full. Shared as plain text:
//!
//! ```text
//! /prompt Triage inbox
//! Go through my unread email from {when}…
//! ```

use serde_json::{Value, json};

/// Longest name, in characters.
pub const MAX_NAME: usize = 60;
/// Longest text, in characters.
pub const MAX_TEXT: usize = 20_000;
const TEXT_HEADER: &str = "/prompt ";

#[derive(Clone, Debug, PartialEq)]
pub struct Prompt {
    pub id: String,
    pub name: String,
    pub text: String,
    /// Last used (or saved), in Unix seconds.
    pub used: u64,
}

#[derive(Debug, Default, PartialEq)]
pub struct Prompts {
    /// Most recently used first.
    pub list: Vec<Prompt>,
}

impl Prompts {
    /// None if the file isn't a list of prompts (it's then set aside, not overwritten).
    /// Entries without a name or text are dropped; repeated ids or names are made unique.
    pub fn from_json(text: &str) -> Option<Prompts> {
        let v: Value = serde_json::from_str(text).ok()?;
        let mut p = Prompts::default();
        for e in v.as_array()? {
            let (Some(name), Some(body)) = (e["name"].as_str().and_then(clean_name), e["text"].as_str().and_then(clean_text)) else { continue };
            let id = e["id"].as_str().filter(|id| valid_id(id) && !p.list.iter().any(|q| q.id == *id)).map(str::to_string).unwrap_or_else(|| p.new_id());
            let name = p.unique_name(&name, None);
            p.list.push(Prompt { id, name, text: body, used: e["used"].as_u64().unwrap_or(0) });
        }
        p.sort();
        Some(p)
    }

    pub fn to_json(&self) -> String {
        Value::Array(self.list.iter().map(|p| json!({ "id": p.id, "name": p.name, "text": p.text, "used": p.used })).collect()).to_string()
    }

    /// For the panel and the composers: `[{id, name, text}]`, most recently used first.
    pub fn to_ui(&self) -> Value {
        Value::Array(self.list.iter().map(|p| json!({ "id": p.id, "name": p.name, "text": p.text })).collect())
    }

    /// Save a new prompt. Returns its id, or None if the name or text is empty. A name that's
    /// taken gets a number: "Triage inbox (2)".
    pub fn add(&mut self, name: &str, text: &str, now: u64) -> Option<String> {
        let (name, text) = (clean_name(name)?, clean_text(text)?);
        let id = self.new_id();
        let name = self.unique_name(&name, None);
        self.list.push(Prompt { id: id.clone(), name, text, used: now });
        self.sort();
        Some(id)
    }

    /// Rename or rewrite one. False if there's no such prompt or the new name or text is empty.
    pub fn edit(&mut self, id: &str, name: &str, text: &str) -> bool {
        let (Some(name), Some(text)) = (clean_name(name), clean_text(text)) else { return false };
        let Some(i) = self.list.iter().position(|p| p.id == id) else { return false };
        let name = self.unique_name(&name, Some(id));
        let p = &mut self.list[i];
        p.name = name;
        p.text = text;
        true
    }

    pub fn delete(&mut self, id: &str) -> bool {
        let before = self.list.len();
        self.list.retain(|p| p.id != id);
        self.list.len() != before
    }

    /// It was run: it moves to the top.
    pub fn used(&mut self, id: &str, now: u64) -> bool {
        let Some(p) = self.list.iter_mut().find(|p| p.id == id) else { return false };
        p.used = now;
        self.sort();
        true
    }

    /// Paste a prompt copied as text. Returns its id.
    pub fn import(&mut self, text: &str, now: u64) -> Option<String> {
        let (name, body) = from_text(text)?;
        self.add(&name, &body, now)
    }

    #[cfg(test)]
    pub fn get(&self, id: &str) -> Option<&Prompt> {
        self.list.iter().find(|p| p.id == id)
    }

    fn sort(&mut self) {
        // Stable: equal times keep their order.
        self.list.sort_by(|a, b| b.used.cmp(&a.used));
    }

    fn new_id(&self) -> String {
        let max = self.list.iter().filter_map(|p| p.id.strip_prefix('p')?.parse::<u64>().ok()).max().unwrap_or(0);
        format!("p{}", max + 1)
    }

    /// `name`, or "name (2)", "name (3)"… if another prompt (not `except`) has it. Names are
    /// compared ignoring case.
    fn unique_name(&self, name: &str, except: Option<&str>) -> String {
        let taken = |n: &str| self.list.iter().any(|p| Some(p.id.as_str()) != except && p.name.to_lowercase() == n.to_lowercase());
        if !taken(name) {
            return name.to_string();
        }
        (2..).map(|i| format!("{name} ({i})")).find(|n| !taken(n)).expect("some number is free")
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 32 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// A name on one line, trimmed, at most `MAX_NAME` characters; None if empty.
fn clean_name(name: &str) -> Option<String> {
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    let name: String = name.chars().take(MAX_NAME).collect();
    let name = name.trim().to_string();
    (!name.is_empty()).then_some(name)
}

/// Text with Windows line ends made plain, trimmed, at most `MAX_TEXT` characters.
fn clean_text(text: &str) -> Option<String> {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let text: String = text.trim().chars().take(MAX_TEXT).collect();
    (!text.trim().is_empty()).then(|| text.trim_end().to_string())
}

/// A prompt as text to share: "/prompt <name>\n<text>".
#[cfg(test)]
pub fn to_text(name: &str, text: &str) -> String {
    format!("{TEXT_HEADER}{name}\n{text}")
}

/// A prompt shared as text, also when it's been pasted inside a ``` fence, with Windows line
/// ends, or with blank lines around it. None if it isn't one.
pub fn from_text(text: &str) -> Option<(String, String)> {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut body = text.trim();
    if let Some(inner) = body.strip_prefix("```") {
        // ```, or ```text, up to the line end; then everything up to the closing fence.
        let inner = inner.split_once('\n').map_or("", |(_, rest)| rest);
        body = inner.trim_end().strip_suffix("```").unwrap_or(inner).trim();
    }
    let (head, rest) = body.split_once('\n').unwrap_or((body, ""));
    let name = clean_name(head.strip_prefix(TEXT_HEADER)?)?;
    let text = clean_text(rest)?;
    Some((name, text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_most_recently_used_first() {
        let mut p = Prompts::default();
        let a = p.add("Triage inbox", "Go through my unread email from {when}", 10).unwrap();
        let b = p.add("Summarise", "Summarise this page", 20).unwrap();
        assert_eq!((a.as_str(), b.as_str()), ("p1", "p2"));
        assert_eq!(p.list.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), ["Summarise", "Triage inbox"]);
        assert!(p.used(&a, 30));
        assert_eq!(p.list[0].id, a);
        assert!(!p.used("p9", 40));
        assert_eq!(p.to_ui(), json!([
            { "id": "p1", "name": "Triage inbox", "text": "Go through my unread email from {when}" },
            { "id": "p2", "name": "Summarise", "text": "Summarise this page" },
        ]));
    }

    #[test]
    fn names_are_one_line_and_unique() {
        let mut p = Prompts::default();
        p.add("  Café\n  ☕ ", "x", 1).unwrap();
        assert_eq!(p.list[0].name, "Café ☕");
        p.add("café ☕", "y", 2).unwrap();
        p.add("CAFÉ ☕", "z", 3).unwrap();
        let names: Vec<&str> = p.list.iter().map(|x| x.name.as_str()).collect();
        assert_eq!(names, ["CAFÉ ☕ (3)", "café ☕ (2)", "Café ☕"]);
        assert!(p.add("   ", "text", 4).is_none());
        assert!(p.add("Name", " \n ", 4).is_none());
        let long = "名".repeat(MAX_NAME + 5);
        let id = p.add(&long, "t", 5).unwrap();
        assert_eq!(p.get(&id).unwrap().name.chars().count(), MAX_NAME);
    }

    #[test]
    fn edit_keeps_its_own_name_and_refuses_another() {
        let mut p = Prompts::default();
        let a = p.add("One", "1", 1).unwrap();
        let b = p.add("Two", "2", 2).unwrap();
        assert!(p.edit(&a, "One", "first\r\nline"));
        assert_eq!(p.get(&a).unwrap().text, "first\nline");
        assert_eq!(p.get(&a).unwrap().name, "One", "its own name isn't a clash");
        assert!(p.edit(&b, "one", "2"));
        assert_eq!(p.get(&b).unwrap().name, "one (2)");
        assert!(!p.edit(&a, "", "x"));
        assert!(!p.edit("p9", "Nine", "9"));
        assert!(p.delete(&a));
        assert!(!p.delete(&a));
        assert_eq!(p.list.len(), 1);
    }

    #[test]
    fn ids_never_repeat_after_a_delete() {
        let mut p = Prompts::default();
        p.add("A", "a", 1).unwrap();
        let b = p.add("B", "b", 2).unwrap();
        p.delete("p1");
        let c = p.add("C", "c", 3).unwrap();
        assert_ne!(b, c);
    }

    #[test]
    fn file_round_trip() {
        let mut p = Prompts::default();
        p.add("Triage inbox", "Go through {when}", 10).unwrap();
        p.add("Ünïcødé ✓", "multi\nline", 20).unwrap();
        assert_eq!(Prompts::from_json(&p.to_json()), Some(p));
    }

    #[test]
    fn a_corrupt_or_odd_file() {
        assert_eq!(Prompts::from_json("{not json"), None);
        assert_eq!(Prompts::from_json("{\"name\":\"x\"}"), None, "not a list");
        assert_eq!(Prompts::from_json("[]"), Some(Prompts::default()));
        let p = Prompts::from_json(
            r#"[{"id":"p1","name":"A","text":"a","used":5},{"id":"p1","name":"a","text":"b","used":9},
                {"name":"","text":"no name"},{"name":"No text"},{"id":"bad id!","name":"C","text":"c"},7]"#,
        )
        .unwrap();
        let got: Vec<(&str, &str)> = p.list.iter().map(|x| (x.id.as_str(), x.name.as_str())).collect();
        assert_eq!(got, [("p2", "a (2)"), ("p1", "A"), ("p3", "C")]);
    }

    #[test]
    fn sharing_as_text_round_trips() {
        let text = to_text("Triage inbox ✉", "Go through my unread email from {when}.\n\n- label it\n- archive it");
        assert_eq!(text, "/prompt Triage inbox ✉\nGo through my unread email from {when}.\n\n- label it\n- archive it");
        let back = from_text(&text).unwrap();
        assert_eq!(back, ("Triage inbox ✉".to_string(), "Go through my unread email from {when}.\n\n- label it\n- archive it".to_string()));
        // Pasted from a chat: fenced, with Windows line ends and blank lines around.
        let pasted = format!("\r\n```text\r\n{}\r\n```\r\n", text.replace('\n', "\r\n"));
        assert_eq!(from_text(&pasted), Some(back.clone()));
        assert_eq!(from_text(&format!("```\n{text}\n```")), Some(back));
        let mut p = Prompts::default();
        let id = p.import(&text, 1).unwrap();
        assert_eq!(p.get(&id).unwrap().name, "Triage inbox ✉");
    }

    #[test]
    fn text_that_isnt_a_prompt() {
        assert_eq!(from_text(""), None);
        assert_eq!(from_text("hello\nworld"), None);
        assert_eq!(from_text("/prompt \ntext"), None, "no name");
        assert_eq!(from_text("/prompt Name"), None, "no text");
        assert_eq!(from_text("/prompt Name\n   \n"), None);
        assert_eq!(from_text("/promptName\ntext"), None);
    }
}
