//! What goes over the local channel between the running browser and an outside app's relay
//! (`browser --mcp`, `browser --task`): one JSON object per line.
//!
//! ```text
//! relay → browser   {"type":"hello","client":{"name":"Claude Code","version":"2.1"},"pid":4242}
//! browser → relay   {"type":"welcome","client_id":"c1a2b3"}   or   {"type":"refused","reason":"…"}
//! relay → browser   {"type":"call","id":"7","tool":"read_page","input":{…}}
//! browser → relay   {"type":"result","id":"7","ok":true,"output":[{"type":"text","text":"…"}]}
//! relay → browser   {"type":"cancel","id":"7"}
//! browser → relay   {"type":"bye","reason":"…"}          (the user removed the app, or turned this off)
//! ```
//!
//! `output` is MCP content (text, or an image as base64). Lines from an app are capped at
//! `MAX_REQUEST`; the browser's lines at `MAX_RESULT` (a screenshot fits).

use std::io::{self, BufRead};

use serde_json::{Value, json};

/// The longest line the browser reads from an app.
pub const MAX_REQUEST: usize = 256 * 1024;
/// The longest line an app reads from the browser.
pub const MAX_RESULT: usize = 16 * 1024 * 1024;
/// Ids and tool names are short.
const MAX_ID: usize = 64;
/// What an app may call itself, at most (characters).
const MAX_NAME: usize = 60;

#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    Hello { name: String, version: String, pid: u32 },
    Welcome { client_id: String },
    Refused { reason: String },
    Call { id: String, tool: String, input: Value },
    Result { id: String, ok: bool, output: Value },
    Cancel { id: String },
    Bye { reason: String },
}

impl Msg {
    /// A result with one text block.
    pub fn text(id: &str, ok: bool, text: &str) -> Msg {
        Msg::Result { id: id.to_string(), ok, output: json!([{ "type": "text", "text": text }]) }
    }

    /// The line to send, newline included.
    pub fn line(&self) -> String {
        let v = match self {
            Msg::Hello { name, version, pid } => json!({ "type": "hello", "client": { "name": name, "version": version }, "pid": pid }),
            Msg::Welcome { client_id } => json!({ "type": "welcome", "client_id": client_id }),
            Msg::Refused { reason } => json!({ "type": "refused", "reason": reason }),
            Msg::Call { id, tool, input } => json!({ "type": "call", "id": id, "tool": tool, "input": input }),
            Msg::Result { id, ok, output } => json!({ "type": "result", "id": id, "ok": ok, "output": output }),
            Msg::Cancel { id } => json!({ "type": "cancel", "id": id }),
            Msg::Bye { reason } => json!({ "type": "bye", "reason": reason }),
        };
        format!("{v}\n")
    }
}

/// An app's name as the browser shows it: one line, no control characters, at most
/// `MAX_NAME` characters. Empty: "An app".
pub fn clean_name(name: &str) -> String {
    let one: String = name.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let one = one.split_whitespace().collect::<Vec<_>>().join(" ");
    let short: String = one.chars().take(MAX_NAME).collect();
    if short.is_empty() { "An app".into() } else { short }
}

fn short_str(v: &Value, what: &str) -> Result<String, String> {
    let s = v.as_str().ok_or_else(|| format!("{what} must be a string"))?;
    if s.is_empty() || s.len() > MAX_ID {
        return Err(format!("{what} must be 1 to {MAX_ID} characters"));
    }
    Ok(s.to_string())
}

/// One line, parsed and checked.
pub fn parse(line: &str) -> Result<Msg, String> {
    let v: Value = serde_json::from_str(line.trim()).map_err(|_| "not JSON".to_string())?;
    if !v.is_object() {
        return Err("not an object".into());
    }
    let text = |k: &str| v[k].as_str().unwrap_or_default().to_string();
    Ok(match v["type"].as_str().unwrap_or_default() {
        "hello" => {
            let client = &v["client"];
            if !client.is_object() {
                return Err("hello needs a client".into());
            }
            let version: String = client["version"].as_str().unwrap_or_default().chars().take(MAX_ID).collect();
            let pid = v["pid"].as_u64().and_then(|p| u32::try_from(p).ok()).unwrap_or(0);
            Msg::Hello { name: clean_name(client["name"].as_str().unwrap_or_default()), version, pid }
        }
        "welcome" => Msg::Welcome { client_id: short_str(&v["client_id"], "client_id")? },
        "refused" => Msg::Refused { reason: text("reason") },
        "call" => {
            let input = match &v["input"] {
                Value::Null => json!({}),
                i @ Value::Object(_) => i.clone(),
                _ => return Err("input must be an object".into()),
            };
            Msg::Call { id: short_str(&v["id"], "id")?, tool: short_str(&v["tool"], "tool")?, input }
        }
        "result" => {
            let output = match &v["output"] {
                o @ Value::Array(_) => o.clone(),
                _ => return Err("output must be a list".into()),
            };
            Msg::Result { id: short_str(&v["id"], "id")?, ok: v["ok"].as_bool().unwrap_or(false), output }
        }
        "cancel" => Msg::Cancel { id: short_str(&v["id"], "id")? },
        "bye" => Msg::Bye { reason: text("reason") },
        other => return Err(format!("unknown type “{}”", other.chars().take(20).collect::<String>())),
    })
}

/// Read one line of at most `max` bytes (without its newline). None at the end; an error
/// (`InvalidData`) for a longer line, whose rest isn't read.
pub fn read_line(r: &mut impl BufRead, max: usize) -> io::Result<Option<String>> {
    let mut buf: Vec<u8> = Vec::new();
    loop {
        let chunk = r.fill_buf()?;
        if chunk.is_empty() {
            return Ok((!buf.is_empty()).then(|| String::from_utf8_lossy(&buf).into_owned()));
        }
        match chunk.iter().position(|&b| b == b'\n') {
            Some(i) => {
                if buf.len() + i > max {
                    return Err(io::Error::new(io::ErrorKind::InvalidData, "line too long"));
                }
                buf.extend_from_slice(&chunk[..i]);
                r.consume(i + 1);
                if buf.last() == Some(&b'\r') {
                    buf.pop();
                }
                return Ok(Some(String::from_utf8_lossy(&buf).into_owned()));
            }
            None => {
                let n = chunk.len();
                if buf.len() + n > max {
                    return Err(io::Error::new(io::ErrorKind::InvalidData, "line too long"));
                }
                buf.extend_from_slice(chunk);
                r.consume(n);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_message_round_trips() {
        let all = [
            Msg::Hello { name: "Claude Code".into(), version: "2.1".into(), pid: 42 },
            Msg::Welcome { client_id: "c1".into() },
            Msg::Refused { reason: "No.".into() },
            Msg::Call { id: "7".into(), tool: "read_page".into(), input: json!({ "tab_id": 3 }) },
            Msg::Result { id: "7".into(), ok: true, output: json!([{ "type": "text", "text": "hi" }]) },
            Msg::Cancel { id: "7".into() },
            Msg::Bye { reason: "Removed.".into() },
        ];
        for m in all {
            let line = m.line();
            assert!(line.ends_with('\n') && !line[..line.len() - 1].contains('\n'), "one line: {line}");
            assert_eq!(parse(&line), Ok(m));
        }
    }

    #[test]
    fn malformed_lines_are_refused_with_a_reason() {
        for (line, why) in [
            ("", "not JSON"),
            ("{", "not JSON"),
            ("[1]", "not an object"),
            (r#"{"type":"launch"}"#, "unknown type"),
            (r#"{"type":"hello"}"#, "needs a client"),
            (r#"{"type":"call","tool":"read_page"}"#, "id must be"),
            (r#"{"type":"call","id":7,"tool":"read_page"}"#, "id must be a string"),
            (r#"{"type":"call","id":"1","tool":"read_page","input":[1]}"#, "input must be an object"),
            (r#"{"type":"result","id":"1","ok":true,"output":"x"}"#, "output must be a list"),
        ] {
            let err = parse(line).unwrap_err();
            assert!(err.contains(why), "{line}: {err}");
        }
        let long = format!(r#"{{"type":"cancel","id":"{}"}}"#, "x".repeat(65));
        assert!(parse(&long).is_err(), "ids are short");
        // A call without input gets an empty one.
        assert_eq!(parse(r#"{"type":"call","id":"1","tool":"get_browser_state"}"#), Ok(Msg::Call { id: "1".into(), tool: "get_browser_state".into(), input: json!({}) }));
    }

    #[test]
    fn an_apps_name_is_one_short_line() {
        assert_eq!(clean_name("  Claude\nCode\u{7}  "), "Claude Code");
        assert_eq!(clean_name(""), "An app");
        assert_eq!(clean_name(&"x".repeat(500)).chars().count(), 60);
        let Ok(Msg::Hello { name, pid, .. }) = parse(r#"{"type":"hello","client":{"name":"Evil\r\nAllow"},"pid":-1}"#) else { panic!() };
        assert_eq!((name.as_str(), pid), ("Evil Allow", 0));
    }

    #[test]
    fn lines_longer_than_the_cap_are_an_error() {
        let mut r = io::Cursor::new(b"short\r\nsecond\n".to_vec());
        assert_eq!(read_line(&mut r, 10).unwrap().as_deref(), Some("short"));
        assert_eq!(read_line(&mut r, 10).unwrap().as_deref(), Some("second"));
        assert_eq!(read_line(&mut r, 10).unwrap(), None);
        let mut r = io::BufReader::with_capacity(4, io::Cursor::new(b"0123456789ABCDEF\nok\n".to_vec()));
        let err = read_line(&mut r, 10).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        // Without a newline at the end, the last line still counts.
        let mut r = io::Cursor::new(b"last".to_vec());
        assert_eq!(read_line(&mut r, 10).unwrap().as_deref(), Some("last"));
    }
}
