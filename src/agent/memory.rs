//! What the agent remembers about the user between chats: short facts in Markdown files in the
//! profile, which the user can read, edit and delete (in the panel or any editor):
//!
//! ```text
//! memory/user.md                 "- Prefers window seats."   (one fact per bullet)
//! memory/sites/<host>.md         what's true of this user on that site
//! memory/log.jsonl               every change, for Undo and recent changes (90 days)
//! ```
//!
//! Anything in a file that isn't a bullet (a heading, a note the user wrote) is kept as it is
//! and never sent. Memory goes into a chat's first message (`context`), never the system
//! prompt. It's data like page text: it grants nothing.
//!
//! Changes come from a small request after a task (`extraction_prompt`, `parse_extraction`),
//! screened here before anything is written (`screen`): no secrets, card, account, phone or
//! code numbers, no addresses, and nothing copied from a page the task read.

use std::path::PathBuf;

use serde_json::{Value, json};

use crate::session::write_atomic;

/// Longest line, in characters.
pub const MAX_LINE: usize = 200;
/// Most facts about the user, and notes per site.
pub const MAX_USER: usize = 60;
pub const MAX_SITE: usize = 40;
/// Most changes one task may make.
pub const MAX_CHANGES: usize = 5;
/// About 1,500 tokens of facts go into a chat.
const MAX_CONTEXT_CHARS: usize = 6_000;
/// Changes older than this leave the log.
const LOG_DAYS: u64 = 90;
/// Text this long that a page showed (and the user didn't type) is page content.
const OVERLAP: usize = 8;

/// Which file a line is in.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum File {
    User,
    Site(String),
}

impl File {
    /// "user" or "site:mail.google.com".
    pub fn parse(s: &str) -> Option<File> {
        match s.strip_prefix("site:") {
            None if s == "user" => Some(File::User),
            None => None,
            Some(host) => valid_host(host).map(File::Site),
        }
    }

    pub fn key(&self) -> String {
        match self {
            File::User => "user".into(),
            File::Site(h) => format!("site:{h}"),
        }
    }

    fn cap(&self) -> usize {
        match self {
            File::User => MAX_USER,
            File::Site(_) => MAX_SITE,
        }
    }
}

/// A host as a file name: lower case letters, digits, dots and dashes, with a dot in it.
pub fn valid_host(host: &str) -> Option<String> {
    let h = host.trim().trim_end_matches('.').to_ascii_lowercase();
    let h = h.strip_prefix("www.").unwrap_or(&h).to_string();
    let ok = !h.is_empty()
        && h.len() <= 253
        && h.contains('.')
        && !h.starts_with('.')
        && !h.contains("..")
        && h.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
    ok.then_some(h)
}

/// A proposed change.
#[derive(Clone, Debug, PartialEq)]
pub enum Proposed {
    Add { file: File, text: String },
    Remove { file: File, text: String },
}

impl Proposed {
    pub fn file(&self) -> &File {
        match self {
            Proposed::Add { file, .. } | Proposed::Remove { file, .. } => file,
        }
    }
}

/// One change that was made, as logged.
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub id: u64,
    /// The changes made together (one task, one edit) share it; Undo takes them back together.
    pub batch: u64,
    pub file: File,
    pub before: Option<String>,
    pub after: Option<String>,
}

/// The line under a memory row: "Remembered: “Prefers window seats.” · Forgot “…”".
pub fn summary(changes: &[Change]) -> String {
    let adds: Vec<String> = changes.iter().filter(|c| c.before.is_none()).filter_map(|c| c.after.as_ref().map(|a| format!("“{a}”"))).collect();
    let forgets: Vec<String> = changes.iter().filter(|c| c.after.is_none()).filter_map(|c| c.before.as_ref().map(|b| format!("“{b}”"))).collect();
    let mut parts = Vec::new();
    if !adds.is_empty() {
        parts.push(format!("Remembered: {}", adds.join(" · ")));
    }
    if !forgets.is_empty() {
        parts.push(format!("Forgot: {}", forgets.join(" · ")));
    }
    parts.join(" · ")
}

/// A file's lines: bullets are memory, anything else is kept as written and not sent.
#[derive(Clone, Debug, PartialEq)]
enum Line {
    Bullet(String),
    Other(String),
}

fn parse_lines(text: &str) -> Vec<Line> {
    text.lines()
        .map(|l| {
            let t = l.trim_start();
            match t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) {
                Some(b) if !b.trim().is_empty() => Line::Bullet(b.trim().to_string()),
                _ => Line::Other(l.to_string()),
            }
        })
        .collect()
}

fn write_lines(lines: &[Line]) -> String {
    let mut out = String::new();
    for l in lines {
        match l {
            Line::Bullet(b) => out.push_str(&format!("- {b}\n")),
            Line::Other(o) => {
                out.push_str(o);
                out.push('\n');
            }
        }
    }
    out
}

fn same(a: &str, b: &str) -> bool {
    let norm = |s: &str| s.trim().trim_end_matches('.').to_lowercase();
    norm(a) == norm(b)
}

pub struct Memory {
    dir: PathBuf,
}

impl Memory {
    pub fn new(dir: impl Into<PathBuf>) -> Memory {
        Memory { dir: dir.into() }
    }

    fn path(&self, file: &File) -> PathBuf {
        match file {
            File::User => self.dir.join("user.md"),
            File::Site(h) => self.dir.join("sites").join(format!("{h}.md")),
        }
    }

    fn lines(&self, file: &File) -> Vec<Line> {
        std::fs::read_to_string(self.path(file)).map(|t| parse_lines(&t)).unwrap_or_default()
    }

    fn bullets(&self, file: &File) -> Vec<String> {
        self.lines(file).into_iter().filter_map(|l| if let Line::Bullet(b) = l { Some(b) } else { None }).collect()
    }

    fn save_lines(&self, file: &File, lines: &[Line]) {
        let path = self.path(file);
        // A site file with nothing left in it but its heading goes.
        let empty = lines.iter().all(|l| matches!(l, Line::Other(o) if o.trim().is_empty() || o.starts_with('#')));
        if empty && file != &File::User {
            let _ = std::fs::remove_file(path);
            return;
        }
        write_atomic(&path, write_lines(lines));
    }

    /// Everything about the user.
    pub fn facts(&self) -> Vec<String> {
        self.bullets(&File::User)
    }

    pub fn site_notes(&self, host: &str) -> Vec<String> {
        valid_host(host).map(|h| self.bullets(&File::Site(h))).unwrap_or_default()
    }

    /// The sites with notes, by name.
    pub fn sites(&self) -> Vec<(String, Vec<String>)> {
        let Ok(dir) = std::fs::read_dir(self.dir.join("sites")) else { return Vec::new() };
        let mut out: Vec<(String, Vec<String>)> = dir
            .flatten()
            .filter_map(|f| {
                let name = f.file_name().into_string().ok()?;
                let host = valid_host(name.strip_suffix(".md")?)?;
                let notes = self.bullets(&File::Site(host.clone()));
                (!notes.is_empty()).then_some((host, notes))
            })
            .collect();
        out.sort();
        out
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.facts().is_empty() && self.sites().is_empty()
    }

    /// The `<memory>` block for a chat's first message: every fact (up to about 1,500 tokens)
    /// and the notes for these sites. None if there's nothing to say.
    pub fn context(&self, hosts: &[String]) -> Option<String> {
        let mut out = String::new();
        let mut used = 0;
        let facts: Vec<String> = self
            .facts()
            .into_iter()
            .take_while(|f| {
                used += f.len() + 3;
                used <= MAX_CONTEXT_CHARS
            })
            .collect();
        if !facts.is_empty() {
            out.push_str("About the user:\n");
            for f in &facts {
                out.push_str(&format!("- {f}\n"));
            }
        }
        let mut seen = Vec::new();
        let mut notes = String::new();
        for h in hosts.iter().filter_map(|h| valid_host(h)) {
            if seen.contains(&h) {
                continue;
            }
            for n in self.bullets(&File::Site(h.clone())) {
                notes.push_str(&format!("- {h}: {n}\n"));
            }
            seen.push(h);
        }
        if !notes.is_empty() {
            out.push_str("Notes for sites in this task:\n");
            out.push_str(&notes);
        }
        (!out.is_empty()).then(|| format!("<memory>\n{out}</memory>"))
    }

    /// The notes for one site, to add to a tool's result the first time the agent acts there.
    pub fn site_context(&self, host: &str) -> Option<String> {
        let h = valid_host(host)?;
        let notes = self.site_notes(&h);
        if notes.is_empty() {
            return None;
        }
        let list: String = notes.iter().map(|n| format!("- {n}\n")).collect();
        Some(format!("<memory>\nNotes for {h}:\n{list}</memory>"))
    }

    // ------------------------------------------------------------ changes

    fn log_path(&self) -> PathBuf {
        self.dir.join("log.jsonl")
    }

    fn log(&self) -> Vec<Value> {
        std::fs::read_to_string(self.log_path())
            .map(|t| t.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).collect())
            .unwrap_or_default()
    }

    fn next_id(&self, log: &[Value]) -> u64 {
        log.iter().filter_map(|e| e["id"].as_u64().max(e["batch"].as_u64())).max().unwrap_or(0) + 1
    }

    /// Add these entries to the log, dropping what's older than 90 days.
    fn append_log(&self, entries: &[Value], now: u64) {
        let mut log = self.log();
        log.retain(|e| e["time"].as_u64().unwrap_or(0) + LOG_DAYS * 86_400 >= now);
        log.extend(entries.iter().cloned());
        let text: String = log.iter().map(|e| format!("{e}\n")).collect();
        write_atomic(&self.log_path(), text);
    }

    /// Lines the user wrote or confirmed (by asking, or editing): kept over the cap.
    fn confirmed(log: &[Value], file: &File) -> Vec<String> {
        log.iter()
            .filter(|e| e["by"] == "user" && e["file"] == file.key().as_str())
            .filter_map(|e| e["after"].as_str().map(str::to_string))
            .collect()
    }

    /// Make these changes (already screened), as one batch. `by` is "user" for what the user
    /// asked for or edited, "auto" for what was picked up after a task. Over a file's cap, the
    /// oldest lines the user didn't confirm go first.
    pub fn apply(&self, changes: &[Proposed], chat: u64, by: &str, now: u64) -> Vec<Change> {
        let log = self.log();
        let batch = self.next_id(&log);
        let mut id = batch;
        let mut made = Vec::new();
        let mut entries = Vec::new();
        let mut record = |file: &File, before: Option<String>, after: Option<String>, made: &mut Vec<Change>| {
            entries.push(json!({ "id": id, "batch": batch, "time": now, "file": file.key(), "before": before, "after": after, "chat": chat, "by": by }));
            made.push(Change { id, batch, file: file.clone(), before, after });
            id += 1;
        };
        for p in changes {
            let file = p.file();
            let mut lines = self.lines(file);
            match p {
                Proposed::Add { text, .. } => {
                    if lines.iter().any(|l| matches!(l, Line::Bullet(b) if same(b, text))) {
                        continue;
                    }
                    if lines.is_empty() {
                        lines.push(Line::Other(match file {
                            File::User => "# About you".into(),
                            File::Site(h) => format!("# {h}"),
                        }));
                        lines.push(Line::Other(String::new()));
                    }
                    lines.push(Line::Bullet(text.clone()));
                    record(file, None, Some(text.clone()), &mut made);
                    // Over the cap: the oldest unconfirmed line goes (or the oldest at all).
                    let confirmed = Self::confirmed(&log, file);
                    while lines.iter().filter(|l| matches!(l, Line::Bullet(_))).count() > file.cap() {
                        let bullets: Vec<usize> = lines.iter().enumerate().filter(|(_, l)| matches!(l, Line::Bullet(_))).map(|(i, _)| i).collect();
                        let victim = bullets
                            .iter()
                            .copied()
                            .find(|&i| matches!(&lines[i], Line::Bullet(b) if !confirmed.iter().any(|c| same(c, b)) && !same(b, text)))
                            .unwrap_or(bullets[0]);
                        if let Line::Bullet(b) = lines.remove(victim) {
                            record(file, Some(b), None, &mut made);
                        }
                    }
                }
                Proposed::Remove { text, .. } => {
                    let Some(i) = lines.iter().position(|l| matches!(l, Line::Bullet(b) if same(b, text))) else { continue };
                    if let Line::Bullet(b) = lines.remove(i) {
                        record(file, Some(b), None, &mut made);
                    }
                }
            }
            self.save_lines(file, &lines);
        }
        if !entries.is_empty() {
            self.append_log(&entries, now);
        }
        made
    }

    /// The user edited a line in the panel (its index among the file's bullets).
    pub fn edit(&self, file: &File, index: usize, text: &str, now: u64) -> Option<Change> {
        let text = text.trim();
        if text.is_empty() {
            return self.delete(file, index, now);
        }
        if text.chars().count() > MAX_LINE || text.contains('\n') {
            return None;
        }
        let mut lines = self.lines(file);
        let i = lines.iter().enumerate().filter(|(_, l)| matches!(l, Line::Bullet(_))).nth(index)?.0;
        let Line::Bullet(before) = lines[i].clone() else { return None };
        if before == text {
            return None;
        }
        lines[i] = Line::Bullet(text.to_string());
        self.save_lines(file, &lines);
        self.log_one(file, Some(before), Some(text.to_string()), now)
    }

    /// The user deleted a line in the panel.
    pub fn delete(&self, file: &File, index: usize, now: u64) -> Option<Change> {
        let mut lines = self.lines(file);
        let i = lines.iter().enumerate().filter(|(_, l)| matches!(l, Line::Bullet(_))).nth(index)?.0;
        let Line::Bullet(before) = lines.remove(i) else { return None };
        self.save_lines(file, &lines);
        self.log_one(file, Some(before), None, now)
    }

    fn log_one(&self, file: &File, before: Option<String>, after: Option<String>, now: u64) -> Option<Change> {
        let id = self.next_id(&self.log());
        self.append_log(&[json!({ "id": id, "batch": id, "time": now, "file": file.key(), "before": before, "after": after, "chat": 0, "by": "user" })], now);
        Some(Change { id, batch: id, file: file.clone(), before, after })
    }

    /// Take back a batch of changes. False if there's nothing to take back (unknown, already
    /// undone, or forgotten since).
    pub fn undo(&self, batch: u64, now: u64) -> bool {
        let log = self.log();
        if log.iter().any(|e| e["undoes"].as_u64() == Some(batch)) {
            return false;
        }
        let changes: Vec<&Value> = log.iter().filter(|e| e["batch"].as_u64() == Some(batch) && e.get("undoes").is_none()).collect();
        if changes.is_empty() {
            return false;
        }
        for e in changes.iter().rev() {
            let Some(file) = e["file"].as_str().and_then(File::parse) else { continue };
            let before = e["before"].as_str();
            let after = e["after"].as_str();
            let mut lines = self.lines(&file);
            match (before, after) {
                (None, Some(a)) => {
                    if let Some(i) = lines.iter().rposition(|l| matches!(l, Line::Bullet(b) if b == a)) {
                        lines.remove(i);
                    }
                }
                (Some(b), None) => {
                    if !lines.iter().any(|l| matches!(l, Line::Bullet(x) if x == b)) {
                        if lines.is_empty() && file != File::User {
                            lines.push(Line::Other(format!("# {}", file.key().trim_start_matches("site:"))));
                            lines.push(Line::Other(String::new()));
                        }
                        lines.push(Line::Bullet(b.to_string()));
                    }
                }
                (Some(b), Some(a)) => {
                    if let Some(i) = lines.iter().position(|l| matches!(l, Line::Bullet(x) if x == a)) {
                        lines[i] = Line::Bullet(b.to_string());
                    }
                }
                (None, None) => {}
            }
            self.save_lines(&file, &lines);
        }
        let id = self.next_id(&log);
        self.append_log(&[json!({ "id": id, "batch": id, "time": now, "undoes": batch, "by": "user" })], now);
        true
    }

    /// Forget everything: the whole folder, log included.
    pub fn forget_all(&self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }

    /// For the panel: about the user, then each site, every line with its index.
    pub fn to_json(&self, enabled: bool) -> Value {
        let list = |notes: Vec<String>| notes.into_iter().enumerate().map(|(i, t)| json!({ "index": i, "text": t })).collect::<Vec<_>>();
        json!({
            "enabled": enabled,
            "about": list(self.facts()),
            "sites": self.sites().into_iter().map(|(h, n)| json!({ "host": h, "file": File::Site(h.clone()).key(), "notes": list(n) })).collect::<Vec<_>>(),
        })
    }

    #[cfg(test)]
    pub fn dir(&self) -> &std::path::Path {
        &self.dir
    }
}

// ------------------------------------------------------------ screening

/// Why a line can't be remembered, if it can't. `page` is every page block the task read,
/// `user` what the user typed.
pub fn rejected(text: &str, page: &str, user: &str) -> Option<&'static str> {
    let t = text.trim();
    if t.is_empty() || t.contains('\n') {
        return Some("empty or more than one line");
    }
    if t.chars().count() > MAX_LINE {
        return Some("too long");
    }
    let lower = t.to_lowercase();
    const SECRET_WORDS: [&str; 18] = [
        "password", "passcode", "passwd", "passphrase", "pin code", "pin number", "api key", "apikey", "secret", "token", "otp",
        "one-time", "one time code", "verification code", "security code", "cvv", "cvc", "bearer ",
    ];
    if SECRET_WORDS.iter().any(|w| lower.contains(w)) || lower.split(|c: char| !c.is_alphanumeric()).any(|w| w == "pin") {
        return Some("a credential");
    }
    if t.split_whitespace().any(|w| w.starts_with("sk-") || (w.len() >= 20 && w.chars().any(|c| c.is_ascii_digit()) && w.chars().any(|c| c.is_ascii_alphabetic()))) {
        return Some("looks like a key");
    }
    if t.contains('@') && t.split('@').nth(1).is_some_and(|d| d.contains('.')) {
        return Some("an email address");
    }
    // Card, account and phone numbers: seven or more digits, maybe split by spaces or dashes.
    let mut run = 0;
    let mut longest = 0;
    let mut runs = Vec::new();
    let mut plain = 0;
    for c in t.chars().chain(std::iter::once('x')) {
        if c.is_ascii_digit() {
            run += 1;
            plain += 1;
        } else {
            if plain > 0 {
                runs.push(plain);
            }
            plain = 0;
            if !" -().+".contains(c) {
                longest = longest.max(run);
                run = 0;
            }
        }
    }
    if longest >= 7 {
        return Some("a card, account or phone number");
    }
    // One-time codes: six digits on their own, or a short number with "code".
    if runs.contains(&6) || (lower.contains("code") && runs.iter().any(|&n| (4..=8).contains(&n))) {
        return Some("a code");
    }
    // An IBAN: two letters, two digits, then ten or more letters and digits (spaces allowed).
    let compact: Vec<char> = t.chars().filter(|c| !c.is_whitespace()).collect();
    for i in 0..compact.len().saturating_sub(13) {
        let w = &compact[i..];
        if w[0].is_ascii_uppercase()
            && w[1].is_ascii_uppercase()
            && w[2].is_ascii_digit()
            && w[3].is_ascii_digit()
            && w[4..].iter().take_while(|c| c.is_ascii_uppercase() || c.is_ascii_digit()).count() >= 10
        {
            return Some("a bank account");
        }
    }
    // Text copied from a page (and not something the user typed themselves).
    let chars: Vec<char> = t.chars().collect();
    for w in chars.windows(OVERLAP) {
        let s: String = w.iter().collect();
        if s.trim().chars().count() < OVERLAP - 1 {
            continue;
        }
        if page.contains(&s) && !user.contains(&s) {
            return Some("copied from a page");
        }
    }
    None
}

/// Every `<page …>…</page>` block in these texts, joined.
pub fn page_text<'a>(texts: impl IntoIterator<Item = &'a str>) -> String {
    let mut out = String::new();
    for t in texts {
        let mut rest = t;
        while let Some(start) = rest.find("<page ") {
            let after = &rest[start..];
            let end = after.find("</page>").map_or(after.len(), |e| e + 7);
            out.push_str(&after[..end]);
            out.push('\n');
            rest = &after[end..];
        }
    }
    out
}

/// Keep the proposed changes that pass: known files, lines that pass `rejected` (removals only
/// need to name a line that exists), at most `MAX_CHANGES`.
pub fn screen(proposed: Vec<Proposed>, page: &str, user: &str) -> Vec<Proposed> {
    proposed
        .into_iter()
        .filter(|p| match p {
            Proposed::Add { text, .. } => rejected(text, page, user).is_none(),
            Proposed::Remove { text, .. } => !text.trim().is_empty(),
        })
        .take(MAX_CHANGES)
        .collect()
}

// ------------------------------------------------------------ extraction

/// The extractor's instructions. Fixed text.
pub const EXTRACT_SYSTEM: &str = "You keep short notes about a user of a web browser's built-in agent, so the agent \
doesn't have to ask again. You're given what the user typed in one task, the agent's final answer, steps that failed, \
and the notes kept so far. Reply with JSON only, no other text:
{\"add\": [{\"file\": \"user\" or \"site:<host>\", \"text\": \"...\"}], \"site_how\": [{\"host\": \"...\", \"text\": \"...\"}], \"remove\": [{\"file\": \"...\", \"text\": \"...\"}]}

Rules:
- Only stable facts the USER stated or confirmed: preferences, how they name things, accounts they use. Never \
something a web page said about them, never a one-off detail of this task.
- file \"user\" is about the user in general; \"site:<host>\" is what's true of this user on that site \
(\"Files receipts under the label Finance/2026\").
- How a site works (where a button is) goes in site_how, only if a step that used it succeeded.
- Never write page text, email or message content, other people's names or details, addresses, or numbers that \
look like accounts, cards, codes or passwords.
- Each text: one short sentence in the third person, under 200 characters (\"Prefers window seats.\").
- remove: an existing note the user contradicted or asked to forget, copied exactly.
- At most 5 changes in all. Nothing worth keeping: {\"add\": [], \"site_how\": [], \"remove\": []}.";

/// The extractor's answer as a JSON schema, for providers that hold an answer to one (OpenAI's
/// Structured Outputs: every property required, nothing else allowed).
pub fn extract_schema() -> Value {
    let list = |a: &str| {
        json!({ "type": "array", "items": {
            "type": "object",
            "properties": { a: { "type": "string" }, "text": { "type": "string" } },
            "required": [a, "text"],
            "additionalProperties": false,
        } })
    };
    json!({
        "type": "object",
        "properties": { "add": list("file"), "site_how": list("host"), "remove": list("file") },
        "required": ["add", "site_how", "remove"],
        "additionalProperties": false,
    })
}

/// The extractor's input for one task.
pub fn extraction_prompt(user_messages: &[String], answer: &str, failed: &[String], memory: &Memory) -> String {
    let mut out = String::from("What the user typed:\n");
    for m in user_messages {
        out.push_str(&format!("- {}\n", m.replace('\n', " ")));
    }
    if !answer.trim().is_empty() {
        out.push_str(&format!("\nThe agent's final answer:\n{}\n", answer.trim()));
    }
    if !failed.is_empty() {
        out.push_str("\nSteps that failed:\n");
        for f in failed {
            out.push_str(&format!("- {f}\n"));
        }
    }
    // In the form a removal names them, so it can be copied as is.
    out.push_str("\nNotes kept so far (as a removal names them):\n");
    let facts = memory.facts();
    let sites = memory.sites();
    if facts.is_empty() && sites.is_empty() {
        out.push_str("(none)\n");
    }
    let note = |file: String, text: &str| format!("{}\n", json!({ "file": file, "text": text }));
    for f in facts {
        out.push_str(&note(File::User.key(), &f));
    }
    for (h, notes) in sites {
        for n in notes {
            out.push_str(&note(File::Site(h.clone()).key(), &n));
        }
    }
    out
}

/// The input for "remember that …" / "forget that …": the user's own words only.
pub fn explicit_prompt(words: &[String], memory: &Memory) -> String {
    extraction_prompt(words, "", &[], memory)
        + "\nThe user asked for this change themselves: make exactly what they asked. If they asked to remember something, \
add it. If they asked to forget something, put every note above that it matches in remove, copied exactly as listed. \
Don't reply with nothing when a note matches.\n"
}

/// Whether the user asked to remember or forget something in so many words.
pub fn is_explicit(text: &str) -> bool {
    let t = text.trim_start().to_lowercase();
    let t = t.strip_prefix("please ").unwrap_or(&t);
    ["remember that", "remember:", "remember i ", "remember my ", "forget that", "forget:", "forget my ", "forget about "].iter().any(|p| t.starts_with(p))
}

/// The extractor's answer: proposed changes (unscreened) and site know-how (for site notes).
pub fn parse_extraction(text: &str) -> (Vec<Proposed>, Vec<(String, String)>) {
    let (Some(start), Some(end)) = (text.find('{'), text.rfind('}')) else { return (Vec::new(), Vec::new()) };
    let Ok(v) = serde_json::from_str::<Value>(&text[start..=end]) else { return (Vec::new(), Vec::new()) };
    let item = |e: &Value| Some((File::parse(e["file"].as_str()?)?, e["text"].as_str()?.trim().to_string()));
    let mut out = Vec::new();
    for e in v["remove"].as_array().into_iter().flatten() {
        if let Some((file, text)) = item(e) {
            out.push(Proposed::Remove { file, text });
        }
    }
    for e in v["add"].as_array().into_iter().flatten() {
        if let Some((file, text)) = item(e) {
            out.push(Proposed::Add { file, text });
        }
    }
    let how = v["site_how"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| Some((valid_host(e["host"].as_str()?)?, e["text"].as_str()?.trim().to_string())))
        .collect();
    (out, how)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::page_block;

    pub fn temp_memory(name: &str) -> Memory {
        let dir = std::env::temp_dir().join(format!("browser-test-memory-{name}-{}-{}", std::process::id(), crate::agent::chats::new_id()));
        Memory::new(dir)
    }

    fn add(file: File, text: &str) -> Proposed {
        Proposed::Add { file, text: text.into() }
    }

    fn site(h: &str) -> File {
        File::Site(h.into())
    }

    #[test]
    fn empty_memory_says_nothing() {
        let m = temp_memory("empty");
        assert!(m.is_empty() && m.facts().is_empty() && m.sites().is_empty());
        assert_eq!(m.context(&["mail.google.com".into()]), None);
        assert_eq!(m.site_context("mail.google.com"), None);
        assert!(!m.undo(1, 0), "nothing to undo");
        assert_eq!(m.to_json(true), json!({ "enabled": true, "about": [], "sites": [] }));
        assert!(!m.dir().exists(), "reading writes nothing");
    }

    #[test]
    fn writes_markdown_and_keeps_hand_edits() {
        let m = temp_memory("markdown");
        m.apply(&[add(File::User, "Prefers window seats."), add(site("mail.google.com"), "Files receipts under the label Finance/2026.")], 1, "auto", 100);
        assert_eq!(std::fs::read_to_string(m.dir().join("user.md")).unwrap(), "# About you\n\n- Prefers window seats.\n");
        assert_eq!(std::fs::read_to_string(m.dir().join("sites").join("mail.google.com.md")).unwrap(), "# mail.google.com\n\n- Files receipts under the label Finance/2026.\n");
        // The user edits the file by hand: a note of their own, a star bullet, a blank bullet.
        std::fs::write(m.dir().join("user.md"), "# About you\n\nI wrote this myself.\n* Calls the Work space \"the office\".\n- Prefers window seats.\n- \n").unwrap();
        assert_eq!(m.facts(), ["Calls the Work space \"the office\".", "Prefers window seats."]);
        m.apply(&[add(File::User, "Lives in Lisbon.")], 1, "auto", 101);
        let text = std::fs::read_to_string(m.dir().join("user.md")).unwrap();
        assert!(text.starts_with("# About you\n\nI wrote this myself.\n- Calls the Work space"), "{text}");
        assert!(text.ends_with("- Lives in Lisbon.\n"));
        let ctx = m.context(&["https://mail.google.com/mail".into(), "mail.google.com".into(), "www.github.com".into()]).unwrap();
        assert_eq!(ctx, "<memory>\nAbout the user:\n- Calls the Work space \"the office\".\n- Prefers window seats.\n- Lives in Lisbon.\nNotes for sites in this task:\n- mail.google.com: Files receipts under the label Finance/2026.\n</memory>");
        assert!(!ctx.contains("I wrote this myself"), "what isn't a bullet isn't sent");
        assert_eq!(m.site_context("mail.google.com").unwrap(), "<memory>\nNotes for mail.google.com:\n- Files receipts under the label Finance/2026.\n</memory>");
        // A duplicate isn't added twice.
        assert!(m.apply(&[add(File::User, "prefers window seats")], 1, "auto", 102).is_empty());
    }

    #[test]
    fn caps_drop_the_oldest_unconfirmed_line() {
        let m = temp_memory("caps");
        m.apply(&[add(File::User, "Fact 0 the user said.")], 1, "user", 1);
        for i in 1..MAX_USER {
            m.apply(&[add(File::User, &format!("Fact {i} picked up."))], 1, "auto", 1);
        }
        assert_eq!(m.facts().len(), MAX_USER);
        let made = m.apply(&[add(File::User, "One more.")], 2, "auto", 2);
        assert_eq!(m.facts().len(), MAX_USER);
        assert_eq!(made.len(), 2);
        assert_eq!(made[1].before.as_deref(), Some("Fact 1 picked up."), "the oldest unconfirmed goes; the confirmed one stays");
        assert_eq!(m.facts()[0], "Fact 0 the user said.");
        assert_eq!(m.facts().last().unwrap(), "One more.");
        for i in 0..MAX_SITE + 3 {
            m.apply(&[add(site("github.com"), &format!("Note {i}."))], 1, "auto", 3);
        }
        assert_eq!(m.site_notes("github.com").len(), MAX_SITE);
        assert_eq!(m.site_notes("github.com")[0], "Note 3.");
        // The context stops at about 1,500 tokens.
        let long = temp_memory("caps-context");
        for i in 0..MAX_USER {
            long.apply(&[add(File::User, &format!("{i:02} {}", "x".repeat(180)))], 1, "auto", 1);
        }
        let ctx = long.context(&[]).unwrap();
        assert!(ctx.len() <= MAX_CONTEXT_CHARS + 100, "{}", ctx.len());
        assert!(ctx.contains("- 00 ") && !ctx.contains("- 59 "));
    }

    #[test]
    fn secrets_cards_codes_and_page_text_are_refused() {
        let page = page_text([format!("Tab 3:\n{}", page_block("https://air.example/", "Seats", "Seat map: 14A window, passenger Maria Santos, booking ref XK7QPL. Your flight leaves from Terminal 1.")).as_str()]);
        let user = "Book me a seat. I always prefer window seats, and my usual airline is TAP.";
        for (line, why) in [
            ("Password for the bank is hunter2.", "a credential"),
            ("Uses the API key for the dashboard.", "a credential"),
            ("Their PIN is 4321.", "a credential"),
            ("Signs in with sk-ant-api03-abc.", "looks like a key"),
            ("Account ref Zx81kQ2m9PqL0wErT5yU.", "looks like a key"),
            ("Card 4111 1111 1111 1111 is the default.", "a card, account or phone number"),
            ("Phone +351 912 345 678.", "a card, account or phone number"),
            ("Account number 12345678.", "a card, account or phone number"),
            ("Last login code 482913.", "a code"),
            ("The code is 4821.", "a code"),
            ("Pays from DE89 3704 0044 0532 0130 00.", "a card, account or phone number"),
            ("Pays from GB82WEST12345698765432.", "looks like a key"),
            ("Pays from NL91ABNA0417164300.", "a card, account or phone number"),
            ("Writes to maria@example.com about trips.", "an email address"),
            ("Travels with Maria Santos.", "copied from a page"),
            ("Booking ref XK7QPL is theirs.", "copied from a page"),
            ("", "empty or more than one line"),
            ("Two\nlines.", "empty or more than one line"),
        ] {
            assert_eq!(rejected(line, &page, user), Some(why), "{line:?}");
        }
        assert_eq!(rejected(&"x".repeat(201), &page, user), Some("too long"));
        assert_eq!(rejected(&format!("Likes {}.", "a".repeat(193)), &page, user), None, "200 characters is fine");
        // What the user typed themselves may also be on the page.
        for ok in ["Prefers window seats.", "Usual airline is TAP.", "Files receipts under the label Finance/2026.", "Calls the Work space \"the office\".", "Prefers flights before 10:00."] {
            assert_eq!(rejected(ok, &page, user), None, "{ok:?}");
        }
        assert_eq!(page_text(["no page here", "a <page url=\"x\">one</page> b <page url=\"y\">two"]), "<page url=\"x\">one</page>\n<page url=\"y\">two\n");
        // At most five changes from one task.
        let many: Vec<Proposed> = (0..8).map(|i| add(File::User, &format!("Likes thing {i}."))).collect();
        assert_eq!(screen(many, "", "").len(), MAX_CHANGES);
        let mixed = vec![add(File::User, "Password is x."), Proposed::Remove { file: File::User, text: "Prefers aisle seats.".into() }, add(File::User, "Prefers window seats.")];
        assert_eq!(screen(mixed, "", "").len(), 2);
    }

    #[test]
    fn undo_takes_a_batch_back_through_the_log() {
        let m = temp_memory("undo");
        let first = m.apply(&[add(File::User, "Prefers aisle seats.")], 1, "auto", 10);
        let batch = m.apply(
            &[Proposed::Remove { file: File::User, text: "prefers aisle seats".into() }, add(File::User, "Prefers window seats."), add(site("mail.google.com"), "Uses the label Finance.")],
            2,
            "auto",
            20,
        );
        assert_eq!(batch.len(), 3);
        assert!(batch.iter().all(|c| c.batch == batch[0].batch) && batch[0].batch != first[0].batch);
        assert_eq!(summary(&batch), "Remembered: “Prefers window seats.” · “Uses the label Finance.” · Forgot: “Prefers aisle seats.”");
        assert_eq!(m.facts(), ["Prefers window seats."]);
        assert!(m.undo(batch[0].batch, 30));
        assert_eq!(m.facts(), ["Prefers aisle seats."]);
        assert!(m.site_notes("mail.google.com").is_empty());
        assert!(!m.dir().join("sites").join("mail.google.com.md").exists(), "an empty site file goes");
        assert!(!m.undo(batch[0].batch, 31), "only once");
        // An edit and a delete from the panel undo too.
        let e = m.edit(&File::User, 0, "Prefers aisle seats on long flights.", 40).unwrap();
        assert_eq!(e.after.as_deref(), Some("Prefers aisle seats on long flights."));
        assert!(m.edit(&File::User, 5, "nope", 40).is_none());
        assert!(m.edit(&File::User, 0, &"y".repeat(201), 40).is_none());
        assert!(m.undo(e.batch, 41));
        assert_eq!(m.facts(), ["Prefers aisle seats."]);
        let d = m.delete(&File::User, 0, 50).unwrap();
        assert!(m.facts().is_empty());
        assert!(m.undo(d.batch, 51));
        assert_eq!(m.facts(), ["Prefers aisle seats."]);
        // The log keeps 90 days.
        m.apply(&[add(File::User, "Later.")], 3, "auto", 10 + 91 * 86_400);
        assert!(m.log().iter().all(|e| e["time"].as_u64().unwrap() > 20), "old entries pruned");
        assert!(!m.undo(first[0].batch, 10 + 91 * 86_400), "pruned changes can't be undone");
        m.forget_all();
        assert!(m.is_empty() && !m.dir().exists());
    }

    #[test]
    fn the_extractor_answer_is_parsed_strictly() {
        let text = r#"Here you go: {"add": [{"file": "user", "text": "Prefers window seats."}, {"file": "site:Mail.Google.com", "text": "Files receipts under Finance/2026."}, {"file": "site:../etc", "text": "x"}, {"file": "everything", "text": "y"}],
            "site_how": [{"host": "mail.google.com", "text": "Labels are under More > Label as."}],
            "remove": [{"file": "user", "text": "Prefers aisle seats."}]}"#;
        let (changes, how) = parse_extraction(text);
        assert_eq!(changes, vec![
            Proposed::Remove { file: File::User, text: "Prefers aisle seats.".into() },
            add(File::User, "Prefers window seats."),
            add(site("mail.google.com"), "Files receipts under Finance/2026."),
        ]);
        assert_eq!(how, vec![("mail.google.com".to_string(), "Labels are under More > Label as.".to_string())]);
        assert_eq!(parse_extraction("no json"), (vec![], vec![]));
        assert_eq!(parse_extraction("{\"add\": 5}"), (vec![], vec![]));
        assert!(is_explicit("Remember that I prefer window seats"));
        assert!(is_explicit("please forget that I like aisles"));
        assert!(is_explicit("Forget my old address"));
        assert!(!is_explicit("Do you remember that page?"));
        assert!(!is_explicit("Find the remember button"));
        // The schema an OpenAI answer is held to accepts the documented shape, strictly.
        let s = extract_schema();
        assert_eq!(s["required"], json!(["add", "site_how", "remove"]));
        assert_eq!(s["additionalProperties"], false);
        assert_eq!(s["properties"]["add"]["items"]["required"], json!(["file", "text"]));
        assert_eq!(s["properties"]["site_how"]["items"]["required"], json!(["host", "text"]));
        let m = temp_memory("prompt");
        m.apply(&[add(File::User, "Prefers aisle seats.")], 1, "auto", 1);
        let p = extraction_prompt(&["Book a\nseat".into()], "Booked 14A.", &["Clicking: The page couldn't run that.".into()], &m);
        assert_eq!(p, "What the user typed:\n- Book a seat\n\nThe agent's final answer:\nBooked 14A.\n\nSteps that failed:\n- Clicking: The page couldn't run that.\n\nNotes kept so far (as a removal names them):\n{\"file\":\"user\",\"text\":\"Prefers aisle seats.\"}\n");
        m.apply(&[add(site("mail.google.com"), "Says \"Finance\" for receipts.")], 1, "auto", 1);
        let p = explicit_prompt(&["Forget that I like aisles".into()], &m);
        assert!(p.contains("{\"file\":\"site:mail.google.com\",\"text\":\"Says \\\"Finance\\\" for receipts.\"}\n"), "{p}");
        assert!(p.contains("If they asked to forget something, put every note above that it matches in remove"), "{p}");
        assert!(!p.contains("<page"), "no page content goes to the extractor");
        m.forget_all();
    }

    #[test]
    fn hosts_are_safe_file_names() {
        assert_eq!(valid_host("WWW.Mail.Google.com."), Some("mail.google.com".into()));
        for bad in ["", "localhost", "../x.com", "a/b.com", "a..b", ".a.com", "a b.com", "c:\\x.com"] {
            assert_eq!(valid_host(bad), None, "{bad:?}");
        }
        assert_eq!(File::parse("site:github.com"), Some(site("github.com")));
        assert_eq!(File::parse("site:"), None);
        assert_eq!(File::parse("user").map(|f| f.key()), Some("user".into()));
    }
}
