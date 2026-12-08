//! Calendar: times as Google takes them, events as short items, and what a new or changed
//! event does as the question shows it (who's invited is always written out).

use serde_json::{Value, json};

use super::gmail::address;
use crate::agent::policy::short;

/// "2026-12-08T10:00:00+01:00" or "…Z" (seconds may be left out); None if it isn't one.
pub fn date_time(s: &str) -> Option<String> {
    let s = s.trim();
    let b = s.as_bytes();
    let digits = |r: std::ops::Range<usize>| b.get(r).is_some_and(|d| d.iter().all(u8::is_ascii_digit));
    if b.len() < 16 || !digits(0..4) || b[4] != b'-' || !digits(5..7) || b[7] != b'-' || !digits(8..10) || b[10] != b'T' || !digits(11..13) || b[13] != b':' || !digits(14..16) {
        return None;
    }
    let mut rest = &s[16..];
    let mut out = s[..16].to_string();
    if let Some(sec) = rest.strip_prefix(':') {
        let n = sec.bytes().take_while(|c| c.is_ascii_digit() || *c == b'.').count();
        if n < 2 || !sec.as_bytes()[..2].iter().all(u8::is_ascii_digit) {
            return None;
        }
        out.push(':');
        out.push_str(&sec[..n]);
        rest = &sec[n..];
    } else {
        out.push_str(":00");
    }
    let zone_ok = rest == "Z" || {
        let z = rest.as_bytes();
        z.len() == 6 && (z[0] == b'+' || z[0] == b'-') && z[1..3].iter().all(u8::is_ascii_digit) && z[3] == b':' && z[4..].iter().all(u8::is_ascii_digit)
    };
    zone_ok.then(|| out + rest)
}

/// "2026-12-08", for an all-day event.
pub fn date(s: &str) -> Option<String> {
    let s = s.trim();
    (s.len() == 10 && date_time(&format!("{s}T00:00Z")).is_some()).then(|| s.to_string())
}

/// An event's start or end: `{date}` for a day, `{dateTime}` for a time.
fn when(key: &str, s: &str) -> Result<Value, String> {
    if let Some(d) = date(s) {
        return Ok(json!({ "date": d }));
    }
    date_time(s).map(|t| json!({ "dateTime": t })).ok_or_else(|| format!("{key} should be a time like 2026-12-08T10:00:00+01:00 (with its offset), or a day like 2026-12-08."))
}

/// The event body for `events.insert` (everything) or `events.patch` (what's given).
pub fn event_body(input: &Value, new: bool) -> Result<Value, String> {
    let mut e = json!({});
    for key in ["summary", "location", "description"] {
        if let Some(s) = input[key].as_str() {
            e[key] = json!(s);
        }
    }
    for key in ["start", "end"] {
        match input[key].as_str() {
            Some(s) => e[key] = when(key, s)?,
            None if new => return Err(format!("A new event needs {key}.")),
            None => {}
        }
    }
    if e["start"].is_object() && e["end"].is_object() && e["start"].get("date").is_some() != e["end"].get("date").is_some() {
        return Err("start and end should both be days or both be times.".into());
    }
    if new && e["summary"].as_str().is_none_or(|s| s.trim().is_empty()) {
        return Err("A new event needs a summary (its title).".into());
    }
    if let Some(list) = input["attendees"].as_array() {
        let mut people = Vec::new();
        for a in list {
            let s = a.as_str().unwrap_or_default();
            let email = address(s).filter(|_| !s.contains('<')).ok_or_else(|| format!("“{}” isn't an email address.", short(s, 60)))?;
            people.push(json!({ "email": email }));
        }
        e["attendees"] = json!(people);
    }
    if e.as_object().is_some_and(|o| o.is_empty()) {
        return Err("Nothing to change.".into());
    }
    Ok(e)
}

fn when_text(v: &Value) -> String {
    v["dateTime"].as_str().or(v["date"].as_str()).unwrap_or_default().to_string()
}

/// What the browser remembers of an event it has seen (to say who a change would reach).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Seen {
    pub summary: String,
    pub start: String,
    pub end: String,
    pub attendees: Vec<String>,
}

pub fn seen(e: &Value) -> Seen {
    Seen {
        summary: e["summary"].as_str().unwrap_or_default().to_string(),
        start: when_text(&e["start"]),
        end: when_text(&e["end"]),
        attendees: e["attendees"].as_array().into_iter().flatten().filter_map(|a| a["email"].as_str().map(str::to_string)).collect(),
    }
}

/// An event for the model.
pub fn item(e: &Value) -> Value {
    let mut v = json!({
        "id": e["id"], "summary": short(e["summary"].as_str().unwrap_or("(no title)"), 150),
        "start": when_text(&e["start"]), "end": when_text(&e["end"]),
    });
    for (key, value) in [
        ("location", e["location"].as_str().map(|s| short(s, 150))),
        ("organizer", e["organizer"]["email"].as_str().map(str::to_string)),
        ("status", e["status"].as_str().filter(|s| *s != "confirmed").map(str::to_string)),
        ("description", e["description"].as_str().map(|s| short(s, 300))),
    ] {
        if let Some(value) = value.filter(|s| !s.is_empty()) {
            v[key] = json!(value);
        }
    }
    let people: Vec<Value> = e["attendees"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| Some(json!({ "email": a["email"].as_str()?, "response": a["responseStatus"].as_str().unwrap_or_default() })))
        .collect();
    if !people.is_empty() {
        v["attendees"] = json!(people);
    }
    v
}

fn guests(list: &[String]) -> String {
    match list.len() {
        0 => "no one else invited".into(),
        n if n > 8 => format!("inviting {} and {} more", list[..8].join(", "), n - 8),
        _ => format!("inviting {}", list.join(", ")),
    }
}

fn input_guests(input: &Value) -> Option<Vec<String>> {
    input["attendees"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.trim().to_string())).collect())
}

/// "Add “Standup”, 2026-12-08T10:00:00+01:00 to 10:30, inviting ann@example.com"
pub fn describe_create(input: &Value) -> String {
    let s = |k: &str| input[k].as_str().unwrap_or_default().trim().to_string();
    format!("Add “{}”, {} to {}, {}", short(&s("summary"), 80), s("start"), s("end"), guests(&input_guests(input).unwrap_or_default()))
}

/// "Change “Standup” (2026-12-08T10:00:00Z): start 2026-12-09T10:00:00Z; inviting …"
pub fn describe_update(input: &Value, was: &Seen) -> String {
    let mut parts = Vec::new();
    for key in ["summary", "start", "end", "location", "description"] {
        if let Some(v) = input[key].as_str() {
            parts.push(format!("{key} “{}”", short(v, 60)));
        }
    }
    let people = input_guests(input).unwrap_or_else(|| was.attendees.clone());
    let changes = if parts.is_empty() { "guests".to_string() } else { parts.join(", ") };
    format!("Change “{}” ({}): {changes}; {} (they're told)", short(&was.summary, 60), was.start, guests(&people))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_as_google_takes_them() {
        assert_eq!(date_time("2026-12-08T10:00:00+01:00").as_deref(), Some("2026-12-08T10:00:00+01:00"));
        assert_eq!(date_time("2026-12-08T10:00Z").as_deref(), Some("2026-12-08T10:00:00Z"));
        assert_eq!(date_time("2026-12-08T10:00:30.5-05:00").as_deref(), Some("2026-12-08T10:00:30.5-05:00"));
        for bad in ["2026-12-08T10:00", "2026-12-08 10:00Z", "tomorrow", "2026-12-08T10:00+1", ""] {
            assert_eq!(date_time(bad), None, "{bad}");
        }
        assert_eq!(date("2026-12-08").as_deref(), Some("2026-12-08"));
        assert_eq!(date("2026-12-8"), None);
    }

    #[test]
    fn event_bodies() {
        let e = event_body(&json!({ "summary": "Standup", "start": "2026-12-08T10:00+01:00", "end": "2026-12-08T10:30+01:00", "attendees": ["ann@example.com"] }), true).unwrap();
        assert_eq!(e, json!({
            "summary": "Standup", "start": { "dateTime": "2026-12-08T10:00:00+01:00" }, "end": { "dateTime": "2026-12-08T10:30:00+01:00" },
            "attendees": [{ "email": "ann@example.com" }],
        }));
        assert_eq!(event_body(&json!({ "summary": "Off", "start": "2026-12-24", "end": "2026-12-27" }), true).unwrap()["start"], json!({ "date": "2026-12-24" }));
        assert!(event_body(&json!({ "summary": "x", "start": "2026-12-24", "end": "2026-12-24T10:00Z" }), true).unwrap_err().contains("both"));
        assert!(event_body(&json!({ "start": "2026-12-24", "end": "2026-12-25" }), true).unwrap_err().contains("summary"));
        assert!(event_body(&json!({ "summary": "x", "start": "noon", "end": "2026-12-25" }), true).unwrap_err().contains("start should be"));
        assert!(event_body(&json!({ "summary": "x", "start": "2026-12-24" }), true).unwrap_err().contains("needs end"));
        assert!(event_body(&json!({ "attendees": ["Ann <ann@example.com>"] }), false).unwrap_err().contains("isn't an email"));
        // A change has only what changes.
        assert_eq!(event_body(&json!({ "start": "2026-12-09T10:00Z" }), false).unwrap(), json!({ "start": { "dateTime": "2026-12-09T10:00:00Z" } }));
        assert!(event_body(&json!({}), false).is_err());
    }

    #[test]
    fn questions_name_who_is_invited() {
        let input = json!({ "summary": "Standup", "start": "2026-12-08T10:00:00Z", "end": "2026-12-08T10:30:00Z", "attendees": ["ann@example.com", "bo@example.com"] });
        assert_eq!(describe_create(&input), "Add “Standup”, 2026-12-08T10:00:00Z to 2026-12-08T10:30:00Z, inviting ann@example.com, bo@example.com");
        let was = seen(&json!({ "summary": "Standup", "start": { "dateTime": "2026-12-08T10:00:00Z" }, "attendees": [{ "email": "ann@example.com" }] }));
        assert_eq!(describe_update(&json!({ "start": "2026-12-09T10:00:00Z" }), &was), "Change “Standup” (2026-12-08T10:00:00Z): start “2026-12-09T10:00:00Z”; inviting ann@example.com (they're told)");
        assert_eq!(describe_update(&json!({ "attendees": [] }), &was), "Change “Standup” (2026-12-08T10:00:00Z): guests; no one else invited (they're told)");
        let e = json!({ "id": "e1", "summary": "Lunch", "start": { "date": "2026-12-08" }, "end": { "date": "2026-12-09" }, "status": "confirmed",
                        "attendees": [{ "email": "ann@example.com", "responseStatus": "accepted" }] });
        assert_eq!(item(&e), json!({ "id": "e1", "summary": "Lunch", "start": "2026-12-08", "end": "2026-12-09", "attendees": [{ "email": "ann@example.com", "response": "accepted" }] }));
    }
}
