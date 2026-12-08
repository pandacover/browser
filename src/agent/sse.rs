//! Server-sent events, as both providers stream them: `event:` and `data:` lines, a blank line
//! ends each event, and lines starting with `:` are comments.

#[derive(Debug, PartialEq)]
pub struct SseEvent {
    /// The `event:` name ("message" if none was given).
    pub event: String,
    pub data: String,
}

#[derive(Default)]
pub struct SseParser {
    event: String,
    data: Vec<String>,
}

impl SseParser {
    /// Feed one line (without its line ending, or with it: `\r\n` and `\n` are trimmed). Returns
    /// an event when the line ends one.
    pub fn line(&mut self, line: &str) -> Option<SseEvent> {
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            return self.dispatch();
        }
        if line.starts_with(':') {
            return None;
        }
        let (field, value) = match line.split_once(':') {
            Some((f, v)) => (f, v.strip_prefix(' ').unwrap_or(v)),
            None => (line, ""),
        };
        match field {
            "event" => self.event = value.to_string(),
            "data" => self.data.push(value.to_string()),
            _ => {}
        }
        None
    }

    /// The stream ended: an event still being read counts.
    pub fn finish(&mut self) -> Option<SseEvent> {
        self.dispatch()
    }

    fn dispatch(&mut self) -> Option<SseEvent> {
        if self.data.is_empty() {
            self.event.clear();
            return None;
        }
        let event = std::mem::take(&mut self.event);
        let data = std::mem::take(&mut self.data).join("\n");
        Some(SseEvent { event: if event.is_empty() { "message".into() } else { event }, data })
    }
}

/// Split a whole recorded stream into events (for tests and fakes).
#[cfg(test)]
pub fn parse_all(text: &str) -> Vec<SseEvent> {
    let mut p = SseParser::default();
    let mut out: Vec<SseEvent> = text.lines().filter_map(|l| p.line(l)).collect();
    out.extend(p.finish());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_end_at_blank_lines() {
        let events = parse_all("event: a\ndata: {\"x\":1}\n\n: comment\nevent: b\ndata: one\ndata: two\n\ndata: tail");
        assert_eq!(
            events,
            vec![
                SseEvent { event: "a".into(), data: "{\"x\":1}".into() },
                SseEvent { event: "b".into(), data: "one\ntwo".into() },
                SseEvent { event: "message".into(), data: "tail".into() },
            ]
        );
    }

    #[test]
    fn crlf_and_no_space_after_colon() {
        let mut p = SseParser::default();
        assert_eq!(p.line("event:x\r\n"), None);
        assert_eq!(p.line("data:y\r\n"), None);
        assert_eq!(p.line("\r\n"), Some(SseEvent { event: "x".into(), data: "y".into() }));
        // An event name with no data is dropped, and doesn't leak into the next event.
        assert_eq!(p.line("event: lonely"), None);
        assert_eq!(p.line(""), None);
        assert_eq!(p.line("data: z"), None);
        assert_eq!(p.finish(), Some(SseEvent { event: "message".into(), data: "z".into() }));
    }
}
