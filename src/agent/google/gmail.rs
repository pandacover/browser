//! Gmail: label names in and out (the model never sees label ids), what a change does and how
//! to put it back, messages as short items or plain text, and drafts as RFC 5322 messages.

use std::collections::HashMap;

use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE, URL_SAFE_NO_PAD},
};
use serde_json::{Value, json};

use crate::agent::policy::short;

/// `users.messages.batchModify` takes at most this many ids.
pub const MODIFY_MAX: usize = 1000;

#[derive(Clone, Debug, PartialEq)]
pub struct Label {
    pub id: String,
    pub name: String,
    /// One of Gmail's own (INBOX, UNREAD, CATEGORY_SOCIAL, ...).
    pub system: bool,
}

/// `users.labels.list`'s labels.
pub fn labels_from(v: &Value) -> Vec<Label> {
    v["labels"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|l| {
            Some(Label { id: l["id"].as_str()?.to_string(), name: l["name"].as_str()?.to_string(), system: l["type"] == "system" })
        })
        .collect()
}

/// A label's name for the model (Gmail's own go by their ids).
pub fn label_name(labels: &[Label], id: &str) -> String {
    labels.iter().find(|l| l.id == id).filter(|l| !l.system).map(|l| l.name.clone()).unwrap_or_else(|| id.to_string())
}

/// The user's label with this name (Gmail's names aren't case-sensitive).
pub fn user_label<'a>(labels: &'a [Label], name: &str) -> Option<&'a Label> {
    labels.iter().find(|l| !l.system && l.name.eq_ignore_ascii_case(name.trim()))
}

/// Gmail's own labels the shortcuts change.
const SHORTCUT_LABELS: [&str; 4] = ["INBOX", "UNREAD", "STARRED", "IMPORTANT"];

/// Why a label name given in `add` or `remove` isn't allowed, if it isn't.
fn refusal(labels: &[Label], name: &str) -> Option<String> {
    let up = name.trim().to_ascii_uppercase();
    if matches!(up.as_str(), "TRASH" | "SPAM" | "BIN") {
        return Some("Deleting mail, moving it to the trash and marking it as spam aren't offered.".into());
    }
    if user_label(labels, name).is_some() {
        return None;
    }
    if SHORTCUT_LABELS.contains(&up.as_str()) {
        return Some(format!("“{}” is one of Gmail's own labels: use archive, mark_read, star or important instead.", name.trim()));
    }
    if up.starts_with("CATEGORY_") || matches!(up.as_str(), "SENT" | "DRAFT" | "CHAT") || labels.iter().any(|l| l.system && l.id == up) {
        return Some(format!("“{}” is one of Gmail's own labels and can't be changed here.", name.trim()));
    }
    None
}

/// Label ids to add and to remove.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Change {
    pub add: Vec<String>,
    pub remove: Vec<String>,
}

impl Change {
    pub fn is_empty(&self) -> bool {
        self.add.is_empty() && self.remove.is_empty()
    }
}

/// What a `gmail_modify` call does: the change, and labels to make first (added too).
#[derive(Debug, Default, PartialEq)]
pub struct Plan {
    pub change: Change,
    pub create: Vec<String>,
}

fn names(input: &Value, key: &str) -> Vec<String> {
    input[key].as_array().into_iter().flatten().filter_map(|v| v.as_str()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
}

fn push(list: &mut Vec<String>, id: &str) {
    if !list.iter().any(|x| x == id) {
        list.push(id.to_string());
    }
}

/// Turn a call's label names and shortcuts into label ids. Labels to add that don't exist yet
/// are made; Trash, Spam and Gmail's other own labels are refused.
pub fn plan(labels: &[Label], input: &Value) -> Result<Plan, String> {
    let mut p = Plan::default();
    for name in names(input, "add") {
        if let Some(why) = refusal(labels, &name) {
            return Err(why);
        }
        match user_label(labels, &name) {
            Some(l) => push(&mut p.change.add, &l.id),
            None if !p.create.iter().any(|c| c.eq_ignore_ascii_case(&name)) => p.create.push(name),
            None => {}
        }
    }
    for name in names(input, "remove") {
        if let Some(why) = refusal(labels, &name) {
            return Err(why);
        }
        let l = user_label(labels, &name).ok_or_else(|| format!("There's no label “{name}”."))?;
        push(&mut p.change.remove, &l.id);
    }
    // (key, label, what true does: add?)
    for (key, label, adds) in [("archive", "INBOX", false), ("mark_read", "UNREAD", false), ("star", "STARRED", true), ("important", "IMPORTANT", true)] {
        if let Some(on) = input[key].as_bool() {
            push(if on == adds { &mut p.change.add } else { &mut p.change.remove }, label);
        }
    }
    if p.change.add.iter().any(|a| p.change.remove.contains(a)) {
        return Err("A label can't be added and removed in one change.".into());
    }
    if p.change.is_empty() && p.create.is_empty() {
        return Err("Nothing to change: give labels to add or remove, or archive, mark_read, star or important.".into());
    }
    Ok(p)
}

/// The changes that put `ids` back as they were (`before`: each one's labels), grouped so each
/// group is one `batchModify`.
pub fn inverse(before: &HashMap<String, Vec<String>>, ids: &[String], change: &Change) -> Vec<(Vec<String>, Change)> {
    let mut groups: Vec<(Vec<String>, Change)> = Vec::new();
    for id in ids {
        let had = before.get(id).map(Vec::as_slice).unwrap_or_default();
        let back = Change {
            add: change.remove.iter().filter(|l| had.contains(l)).cloned().collect(),
            remove: change.add.iter().filter(|l| !had.contains(l)).cloned().collect(),
        };
        if back.is_empty() {
            continue;
        }
        match groups.iter_mut().find(|(_, c)| *c == back) {
            Some((ids, _)) => ids.push(id.clone()),
            None => groups.push((vec![id.clone()], back)),
        }
    }
    groups
}

/// A message's labels after a change.
pub fn apply(labels: &mut Vec<String>, change: &Change) {
    labels.retain(|l| !change.remove.contains(l));
    for a in &change.add {
        push(labels, a);
    }
}

/// `batchModify` bodies: at most `MODIFY_MAX` ids each.
pub fn modify_bodies(ids: &[String], change: &Change) -> Vec<Value> {
    ids.chunks(MODIFY_MAX).map(|c| json!({ "ids": c, "addLabelIds": change.add, "removeLabelIds": change.remove })).collect()
}

/// "Add “Receipts” to 12 emails", "Archive, mark read — 30 emails": a change as the question
/// shows it. `labels`: the labels known so far (to say which are new).
pub fn describe_modify(labels: Option<&[Label]>, input: &Value) -> String {
    let n = input["ids"].as_array().map_or(0, Vec::len);
    let count = if n == 1 { "1 email".to_string() } else { format!("{n} emails") };
    let mut parts: Vec<String> = Vec::new();
    for name in names(input, "add") {
        let new = labels.is_some_and(|l| user_label(l, &name).is_none());
        parts.push(format!("add “{}”{}", short(&name, 60), if new { " (a new label)" } else { "" }));
    }
    for name in names(input, "remove") {
        parts.push(format!("remove “{}”", short(&name, 60)));
    }
    for (key, yes, no) in [("archive", "archive", "move to the inbox"), ("mark_read", "mark read", "mark unread"), ("star", "star", "unstar"), ("important", "mark important", "mark not important")] {
        if let Some(on) = input[key].as_bool() {
            parts.push(if on { yes } else { no }.to_string());
        }
    }
    let mut text = parts.join(", ");
    if let Some(first) = text.get(..1) {
        text = first.to_uppercase() + &text[1..];
    }
    if parts.len() == 1 && names(input, "add").len() == 1 { format!("{text} to {count}") } else { format!("{text} — {count}") }
}

/// A header's value from a message's `payload.headers`.
pub fn header<'a>(m: &'a Value, name: &str) -> &'a str {
    m["payload"]["headers"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|h| h["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(name)))
        .and_then(|h| h["value"].as_str())
        .unwrap_or_default()
}

/// A message from `format=metadata` as a search result. Label ids become names.
pub fn item(m: &Value, labels: &[Label], snippet: bool) -> Value {
    let ids: Vec<&str> = m["labelIds"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let mut v = json!({
        "id": m["id"], "thread_id": m["threadId"],
        "from": short(header(m, "From"), 100), "to": short(header(m, "To"), 100),
        "subject": short(header(m, "Subject"), 150), "date": header(m, "Date"),
        "labels": ids.iter().map(|id| label_name(labels, id)).collect::<Vec<_>>(),
    });
    if snippet {
        v["snippet"] = json!(short(&entities(m["snippet"].as_str().unwrap_or_default()), 140));
    }
    v
}

fn decode(data: &str) -> String {
    let bytes = URL_SAFE_NO_PAD.decode(data.trim_end_matches('=')).or_else(|_| STANDARD.decode(data)).unwrap_or_default();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// What a message says, as plain text (its text part, or its HTML part without the markup),
/// and its attachments (name, size).
pub fn body(payload: &Value) -> (String, Vec<(String, u64)>) {
    fn walk(p: &Value, plain: &mut Option<String>, html: &mut Option<String>, files: &mut Vec<(String, u64)>) {
        let name = p["filename"].as_str().unwrap_or_default();
        if !name.is_empty() {
            files.push((name.to_string(), p["body"]["size"].as_u64().unwrap_or(0)));
            return;
        }
        if let Some(data) = p["body"]["data"].as_str() {
            match p["mimeType"].as_str().unwrap_or_default() {
                "text/plain" if plain.is_none() => *plain = Some(decode(data)),
                "text/html" if html.is_none() => *html = Some(decode(data)),
                _ => {}
            }
        }
        for part in p["parts"].as_array().into_iter().flatten() {
            walk(part, plain, html, files);
        }
    }
    let (mut plain, mut html, mut files) = (None, None, Vec::new());
    walk(payload, &mut plain, &mut html, &mut files);
    let text = plain.filter(|t| !t.trim().is_empty()).or_else(|| html.map(|h| strip_html(&h))).unwrap_or_default();
    (text.replace("\r\n", "\n").trim().to_string(), files)
}

/// HTML's common entities.
pub fn entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let end = rest.find(';').filter(|&e| e <= 10);
        let decoded = end.and_then(|e| {
            let name = &rest[1..e];
            let c = match name {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                _ if name.starts_with("#x") || name.starts_with("#X") => u32::from_str_radix(&name[2..], 16).ok().and_then(char::from_u32),
                _ if name.starts_with('#') => name[1..].parse().ok().and_then(char::from_u32),
                _ => None,
            }?;
            Some((c, e))
        });
        match decoded {
            Some((c, e)) => {
                out.push(c);
                rest = &rest[e + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// HTML as plain text: no scripts or styles, a line break for each block, no tags.
pub fn strip_html(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let mut text = String::new();
    let mut i = 0;
    while i < html.len() {
        if html.as_bytes()[i] == b'<' {
            let end = lower[i..].find('>').map_or(html.len(), |e| i + e + 1);
            let tag = lower[i + 1..end.saturating_sub(1).max(i + 1)].trim_start_matches('/').split(|c: char| c.is_whitespace() || c == '/').next().unwrap_or_default().to_string();
            if (tag == "script" || tag == "style") && !lower[i + 1..].starts_with('/') {
                let close = format!("</{tag}");
                i = lower[end..].find(&close).map_or(html.len(), |c| end + c);
                continue;
            }
            if matches!(tag.as_str(), "br" | "p" | "div" | "tr" | "li" | "h1" | "h2" | "h3" | "h4" | "table" | "blockquote") {
                text.push('\n');
            }
            i = end;
        } else {
            let next = html[i..].find('<').map_or(html.len(), |n| i + n);
            text.push_str(&html[i..next]);
            i = next;
        }
    }
    let text = entities(&text);
    let lines: Vec<String> = text.lines().map(|l| l.split_whitespace().collect::<Vec<_>>().join(" ")).collect();
    let mut out: Vec<&str> = Vec::new();
    for l in &lines {
        if !(l.is_empty() && out.last().is_none_or(|p| p.is_empty())) {
            out.push(l);
        }
    }
    out.join("\n").trim().to_string()
}

/// The address in "Name <a@b.com>" or "a@b.com", if it looks like one.
pub fn address(s: &str) -> Option<String> {
    let s = s.trim();
    let email = match (s.rfind('<'), s.ends_with('>')) {
        (Some(i), true) => &s[i + 1..s.len() - 1],
        _ => s,
    };
    let (user, domain) = email.split_once('@')?;
    let ok = !user.is_empty()
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !email.chars().any(|c| c.is_whitespace() || c.is_control() || matches!(c, ',' | ';' | '<' | '>' | '"'))
        && email.matches('@').count() == 1
        && !s.chars().any(|c| c == '\r' || c == '\n' || c == ',');
    ok.then(|| email.to_ascii_lowercase())
}

/// The addresses in a To or Cc header, lowercased and sorted (to compare two).
pub fn addresses(header: &str) -> Vec<String> {
    let mut out: Vec<String> = header.split(',').filter_map(address).collect();
    out.sort();
    out.dedup();
    out
}

/// A draft to write.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Draft {
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub subject: String,
    pub body: String,
    /// The Message-ID it answers, and the thread's References.
    pub in_reply_to: String,
    pub references: String,
}

/// A header value: as it is if it's plain ASCII, else RFC 2047 base64.
fn header_text(s: &str) -> String {
    let s: String = s.chars().map(|c| if c == '\r' || c == '\n' { ' ' } else { c }).collect();
    if s.chars().all(|c| (' '..='~').contains(&c)) { s } else { format!("=?UTF-8?B?{}?=", STANDARD.encode(s.as_bytes())) }
}

/// The draft as an RFC 5322 message, base64url (what `drafts.create` takes as `raw`).
pub fn raw(d: &Draft) -> String {
    let mut m = format!("To: {}\r\n", d.to.join(", "));
    if !d.cc.is_empty() {
        m.push_str(&format!("Cc: {}\r\n", d.cc.join(", ")));
    }
    m.push_str(&format!("Subject: {}\r\n", header_text(&d.subject)));
    let id = |s: &str| s.chars().filter(|c| !c.is_whitespace() && !c.is_control()).collect::<String>();
    if !d.in_reply_to.is_empty() {
        m.push_str(&format!("In-Reply-To: {}\r\n", id(&d.in_reply_to)));
        let refs: Vec<String> = d.references.split_whitespace().map(id).chain([id(&d.in_reply_to)]).collect();
        m.push_str(&format!("References: {}\r\n", refs.join(" ")));
    }
    m.push_str("MIME-Version: 1.0\r\nContent-Type: text/plain; charset=\"UTF-8\"\r\nContent-Transfer-Encoding: base64\r\n\r\n");
    let encoded = STANDARD.encode(d.body.replace("\r\n", "\n").replace('\n', "\r\n").as_bytes());
    for line in encoded.as_bytes().chunks(76) {
        m.push_str(std::str::from_utf8(line).unwrap_or_default());
        m.push_str("\r\n");
    }
    URL_SAFE.encode(m.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels() -> Vec<Label> {
        labels_from(&json!({ "labels": [
            { "id": "INBOX", "name": "INBOX", "type": "system" },
            { "id": "UNREAD", "name": "UNREAD", "type": "system" },
            { "id": "TRASH", "name": "TRASH", "type": "system" },
            { "id": "CATEGORY_SOCIAL", "name": "CATEGORY_SOCIAL", "type": "system" },
            { "id": "Label_1", "name": "Receipts", "type": "user" },
            { "id": "Label_2", "name": "Work/Clients", "type": "user" },
        ] }))
    }

    #[test]
    fn label_names_become_ids_and_gmails_own_are_guarded() {
        let l = labels();
        let p = plan(&l, &json!({ "add": ["receipts", "Travel", "travel"], "remove": ["Work/Clients"], "archive": true, "mark_read": true })).unwrap();
        assert_eq!(p.change, Change { add: vec!["Label_1".into()], remove: vec!["Label_2".into(), "INBOX".into(), "UNREAD".into()] });
        assert_eq!(p.create, ["Travel"], "made once, as first written");
        // The shortcuts both ways.
        let p = plan(&l, &json!({ "archive": false, "mark_read": false, "star": true, "important": false })).unwrap();
        assert_eq!(p.change, Change { add: vec!["INBOX".into(), "UNREAD".into(), "STARRED".into()], remove: vec!["IMPORTANT".into()] });
        // Never Trash or Spam, by any name; Gmail's own only through the shortcuts.
        for bad in [json!({ "add": ["TRASH"] }), json!({ "add": ["spam"] }), json!({ "remove": ["Trash"] })] {
            assert!(plan(&l, &bad).unwrap_err().contains("aren't offered"), "{bad}");
        }
        assert!(plan(&l, &json!({ "add": ["INBOX"] })).unwrap_err().contains("use archive"));
        assert!(plan(&l, &json!({ "remove": ["unread"] })).unwrap_err().contains("use archive"));
        assert!(plan(&l, &json!({ "add": ["CATEGORY_SOCIAL"] })).unwrap_err().contains("can't be changed"));
        assert!(plan(&l, &json!({ "remove": ["Nope"] })).unwrap_err().contains("no label “Nope”"));
        assert!(plan(&l, &json!({ "add": ["Receipts"], "remove": ["Receipts"] })).unwrap_err().contains("added and removed"));
        assert!(plan(&l, &json!({ "add": [" "] })).unwrap_err().contains("Nothing to change"));
        // And back: names for the model, ids kept for Gmail's own.
        assert_eq!(label_name(&l, "Label_2"), "Work/Clients");
        assert_eq!(label_name(&l, "INBOX"), "INBOX");
        assert_eq!(label_name(&l, "Label_9"), "Label_9");
    }

    #[test]
    fn a_change_is_undone_message_by_message() {
        let before: HashMap<String, Vec<String>> = [
            ("a".to_string(), vec!["INBOX".to_string(), "UNREAD".to_string()]),
            ("b".to_string(), vec!["INBOX".to_string(), "Label_1".to_string()]),
            ("c".to_string(), vec!["Label_1".to_string()]),
            ("d".to_string(), vec!["INBOX".to_string(), "UNREAD".to_string()]),
        ]
        .into();
        let ids: Vec<String> = ["a", "b", "c", "d"].map(String::from).to_vec();
        // Label them all Receipts (Label_1) and archive.
        let change = Change { add: vec!["Label_1".into()], remove: vec!["INBOX".into()] };
        let back = inverse(&before, &ids, &change);
        assert_eq!(back, vec![
            (vec!["a".into(), "d".into()], Change { add: vec!["INBOX".into()], remove: vec!["Label_1".into()] }),
            (vec!["b".into()], Change { add: vec!["INBOX".into()], remove: vec![] }),
        ]);
        // c had Receipts and no inbox: nothing to put back.
        let mut labels = before["a"].clone();
        apply(&mut labels, &change);
        assert_eq!(labels, ["UNREAD", "Label_1"]);
        apply(&mut labels, &back[0].1);
        assert_eq!(labels, ["UNREAD", "INBOX"]);
    }

    #[test]
    fn changes_go_in_chunks_of_a_thousand() {
        let ids: Vec<String> = (0..2500).map(|i| i.to_string()).collect();
        let change = Change { add: vec!["Label_1".into()], remove: vec![] };
        let bodies = modify_bodies(&ids, &change);
        assert_eq!(bodies.iter().map(|b| b["ids"].as_array().unwrap().len()).collect::<Vec<_>>(), [1000, 1000, 500]);
        assert_eq!(bodies[2]["ids"][0], "2000");
        assert_eq!(bodies[0]["addLabelIds"], json!(["Label_1"]));
        assert_eq!(bodies[0]["removeLabelIds"], json!([]));
    }

    #[test]
    fn changes_are_described_for_the_question() {
        let ids = |n: usize| (0..n).map(|i| json!(i.to_string())).collect::<Vec<_>>();
        let l = labels();
        assert_eq!(describe_modify(Some(&l), &json!({ "ids": ids(12), "add": ["Receipts"] })), "Add “Receipts” to 12 emails");
        assert_eq!(describe_modify(Some(&l), &json!({ "ids": ids(1), "add": ["Travel"] })), "Add “Travel” (a new label) to 1 email");
        assert_eq!(describe_modify(None, &json!({ "ids": ids(30), "archive": true, "mark_read": true })), "Archive, mark read — 30 emails");
        assert_eq!(describe_modify(None, &json!({ "ids": ids(2), "add": ["Work"], "remove": ["Later"], "star": false })), "Add “Work”, remove “Later”, unstar — 2 emails");
    }

    #[test]
    fn messages_as_items_and_text() {
        let m = json!({
            "id": "m1", "threadId": "t1", "labelIds": ["INBOX", "Label_1"], "snippet": "Your receipt &amp; invoice &#39;42&#39;",
            "payload": { "headers": [
                { "name": "From", "value": "Shop <orders@shop.example>" }, { "name": "To", "value": "me@example.com" },
                { "name": "Subject", "value": "Receipt" }, { "name": "Date", "value": "Mon, 30 Nov 2026 09:00:00 +0000" },
            ] },
        });
        assert_eq!(item(&m, &labels(), true), json!({
            "id": "m1", "thread_id": "t1", "from": "Shop <orders@shop.example>", "to": "me@example.com", "subject": "Receipt",
            "date": "Mon, 30 Nov 2026 09:00:00 +0000", "labels": ["INBOX", "Receipts"], "snippet": "Your receipt & invoice '42'",
        }));
        assert!(item(&m, &labels(), false).get("snippet").is_none());
        // A multipart message: the text part wins; attachments by name and size.
        let enc = |s: &str| URL_SAFE_NO_PAD.encode(s);
        let payload = json!({ "mimeType": "multipart/mixed", "parts": [
            { "mimeType": "multipart/alternative", "parts": [
                { "mimeType": "text/plain", "body": { "data": enc("Hello\r\nthere") } },
                { "mimeType": "text/html", "body": { "data": enc("<p>Hello</p>") } },
            ] },
            { "mimeType": "application/pdf", "filename": "invoice.pdf", "body": { "attachmentId": "x", "size": 2048 } },
        ] });
        assert_eq!(body(&payload), ("Hello\nthere".to_string(), vec![("invoice.pdf".to_string(), 2048)]));
        // HTML only: no markup, scripts or styles.
        let html = "<html><head><style>p{color:red}</style></head><body><p>Hi&nbsp;<b>you</b></p><script>alert(1)</script><div>Line&#x21;</div><br>Bye &lt;3</body></html>";
        let payload = json!({ "mimeType": "text/html", "body": { "data": enc(html) } });
        assert_eq!(body(&payload).0, "Hi you\n\nLine!\n\nBye <3");
    }

    #[test]
    fn drafts_are_plain_text_messages() {
        let d = Draft {
            to: vec!["Ann <ann@example.com>".into()],
            cc: vec!["bo@example.com".into()],
            subject: "Re: Café\r\nBcc: evil@example.com".into(),
            body: "Hi Ann,\nSee you.".into(),
            in_reply_to: "<m1@mail.example>".into(),
            references: "<m0@mail.example>".into(),
        };
        let text = String::from_utf8(URL_SAFE.decode(raw(&d)).unwrap()).unwrap();
        let (head, body) = text.split_once("\r\n\r\n").unwrap();
        assert_eq!(head.lines().collect::<Vec<_>>(), [
            "To: Ann <ann@example.com>",
            "Cc: bo@example.com",
            &format!("Subject: =?UTF-8?B?{}?=", STANDARD.encode("Re: Café  Bcc: evil@example.com")),
            "In-Reply-To: <m1@mail.example>",
            "References: <m0@mail.example> <m1@mail.example>",
            "MIME-Version: 1.0",
            "Content-Type: text/plain; charset=\"UTF-8\"",
            "Content-Transfer-Encoding: base64",
        ]);
        assert_eq!(STANDARD.decode(body.replace("\r\n", "")).unwrap(), b"Hi Ann,\r\nSee you.");
        // Addresses: one each, no tricks.
        assert_eq!(address("Ann <Ann@Example.com>").as_deref(), Some("ann@example.com"));
        assert_eq!(address("bo@example.com").as_deref(), Some("bo@example.com"));
        for bad in ["a@b.com, c@d.com", "a@b.com\r\nBcc: x@y.com", "nobody", "a@b", "a b@c.com", "a@@b.com"] {
            assert_eq!(address(bad), None, "{bad:?}");
        }
        assert_eq!(addresses("Bo <BO@example.com>, ann@example.com, junk"), ["ann@example.com", "bo@example.com"]);
    }
}
