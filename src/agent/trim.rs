//! Client-side trimming for long conversations, where the provider can't do it on its server
//! (the ChatGPT route refuses `truncation`; Anthropic does it server-side and only falls back
//! to this). `Chat::history` is never edited: the request is built from a trimmed copy.
//!
//! Once the conversation passes `START` estimated tokens, old page reads and screenshots are
//! replaced by a one-line note; the last few of each stay. Only a result's output changes:
//! every call keeps its one result with the same id, and assistant turns (thinking, encrypted
//! reasoning, tool calls) go back exactly as they came.
//!
//! The cut moves in steps of `STEP` tokens, not with every request, so what's sent stays the
//! same from one request to the next (the provider's prompt cache keeps working) until the
//! conversation has grown by another step.

use std::{borrow::Cow, collections::HashMap};

use super::types::{Item, ToolOutput, ToolResult};

/// Estimated tokens at which trimming starts.
pub const START: usize = 80_000;
/// How far the conversation grows before the cut moves again.
pub const STEP: usize = 20_000;
/// The most recent reads and screenshots that always stay.
const KEEP_READS: usize = 3;
const KEEP_SHOTS: usize = 2;
/// A screenshot, counted as a picture of a window costs, not by its base64 length.
const SHOT_TOKENS: usize = 1_600;

pub const SHOT_REMOVED: &str = "[Screenshot removed.]";

/// Tools whose results are page text: the big ones.
fn is_read(tool: &str) -> bool {
    matches!(tool, "read_page" | "read_list" | "find")
}

/// Roughly how many tokens an entry costs: characters / 4, a screenshot as a picture.
fn tokens(item: &Item) -> usize {
    let chars = match item {
        Item::User(t) => t.len(),
        Item::Assistant(raw) => raw.to_string().len(),
        Item::ToolResults(results) => {
            return results
                .iter()
                .map(|r| match &r.output {
                    ToolOutput::Text(t) => t.len() / 4,
                    ToolOutput::Image { note, .. } => SHOT_TOKENS + note.len() / 4,
                })
                .sum();
        }
    };
    chars / 4
}

/// Which tool each call went to, from the assistant turns (Anthropic `tool_use` blocks, OpenAI
/// `function_call` items). Read from the history itself, so it works for a chat loaded from disk.
fn tool_names(history: &[Item]) -> HashMap<&str, &str> {
    let mut names = HashMap::new();
    for item in history {
        if let Item::Assistant(raw) = item {
            for b in raw.as_array().into_iter().flatten() {
                let id = match b["type"].as_str() {
                    Some("tool_use") => b["id"].as_str(),
                    Some("function_call") => b["call_id"].as_str(),
                    _ => None,
                };
                if let (Some(id), Some(name)) = (id, b["name"].as_str()) {
                    names.insert(id, name);
                }
            }
        }
    }
    names
}

/// Where the cut is: results in `history[..cut]` may be trimmed. It's after the entry that took
/// the conversation past the last step it has reached (`START`, `START + STEP`, ...), so it only
/// moves when the conversation grows by another step.
fn cut(history: &[Item], start: usize, step: usize) -> usize {
    let mut total = 0;
    let mut next = start;
    let mut cut = 0;
    for (i, item) in history.iter().enumerate() {
        total += tokens(item);
        while total >= next {
            cut = i + 1;
            next += step;
        }
    }
    cut
}

/// The title from a `<page ... title="…">` block, unescaped.
fn page_title(text: &str) -> Option<String> {
    // Quotes in the title are escaped, so the first quote after it ends it (a `>` may be in it).
    let start = text.find("<page ")?;
    let line = text[start..].lines().next()?;
    let rest = &line[line.find(" title=\"")? + 8..];
    let title = &rest[..rest.find('"')?];
    Some(title.replace("&quot;", "\"").replace("&lt;", "<").replace("&amp;", "&"))
}

fn read_note(text: &str) -> String {
    match page_title(text).filter(|t| !t.trim().is_empty()) {
        Some(t) => format!("[Read of “{t}” — removed to save space. Read again if you need it.]"),
        None => "[A page read — removed to save space. Read again if you need it.]".into(),
    }
}

/// The conversation as it should be sent.
pub fn trimmed(history: &[Item]) -> Cow<'_, [Item]> {
    trimmed_at(history, START, STEP, KEEP_READS)
}

/// Trimming that starts at `start` tokens, moves every `step` and keeps the last `keep_reads`
/// reads (the live tests trim small conversations this way, to keep their requests small).
pub fn trimmed_at(history: &[Item], start: usize, step: usize, keep_reads: usize) -> Cow<'_, [Item]> {
    let cut = cut(history, start, step);
    if cut == 0 {
        return Cow::Borrowed(history);
    }
    let names = tool_names(history);
    // The reads and screenshots before the cut, newest first: all but the last few go.
    let mut reads = 0;
    let mut shots = 0;
    let mut drop: Vec<(usize, usize)> = Vec::new();
    for (i, item) in history[..cut].iter().enumerate().rev() {
        let Item::ToolResults(results) = item else { continue };
        for (j, r) in results.iter().enumerate().rev() {
            if r.is_error {
                continue;
            }
            match &r.output {
                ToolOutput::Image { .. } => {
                    shots += 1;
                    if shots > KEEP_SHOTS {
                        drop.push((i, j));
                    }
                }
                ToolOutput::Text(_) if names.get(r.call_id.as_str()).is_some_and(|n| is_read(n)) => {
                    reads += 1;
                    if reads > keep_reads {
                        drop.push((i, j));
                    }
                }
                ToolOutput::Text(_) => {}
            }
        }
    }
    if drop.is_empty() {
        return Cow::Borrowed(history);
    }
    let mut out = history.to_vec();
    for (i, j) in drop {
        if let Item::ToolResults(results) = &mut out[i] {
            let r: &mut ToolResult = &mut results[j];
            r.output = ToolOutput::Text(match &r.output {
                ToolOutput::Text(t) => read_note(t),
                ToolOutput::Image { .. } => SHOT_REMOVED.into(),
            });
        }
    }
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::page_block;
    use serde_json::json;

    fn page(title: &str, chars: usize) -> String {
        format!("Tab 1:\n{}", page_block("https://mail.example/", title, &"x".repeat(chars)))
    }

    /// An Anthropic-style turn calling `name`, and its result.
    fn anthropic_call(id: &str, name: &str, output: ToolOutput) -> [Item; 2] {
        [
            Item::Assistant(json!([
                { "type": "thinking", "thinking": "hm", "signature": format!("sig-{id}") },
                { "type": "tool_use", "id": id, "name": name, "input": {} },
            ])),
            Item::ToolResults(vec![ToolResult { call_id: id.into(), output, is_error: false }]),
        ]
    }

    /// An OpenAI-style turn (reasoning, then the call), and its result.
    fn openai_call(id: &str, name: &str, output: ToolOutput) -> [Item; 2] {
        [
            Item::Assistant(json!([
                { "type": "reasoning", "summary": [], "encrypted_content": format!("enc-{id}") },
                { "type": "function_call", "call_id": id, "name": name, "arguments": "{}" },
            ])),
            Item::ToolResults(vec![ToolResult { call_id: id.into(), output, is_error: false }]),
        ]
    }

    fn shot() -> ToolOutput {
        ToolOutput::Image { base64: "AAAA".into(), media_type: "image/jpeg", note: "Screenshot of tab 1.".into() }
    }

    fn text(t: impl Into<String>) -> ToolOutput {
        ToolOutput::Text(t.into())
    }

    fn output(history: &[Item], id: &str) -> ToolOutput {
        history
            .iter()
            .filter_map(|i| if let Item::ToolResults(r) = i { Some(r) } else { None })
            .flatten()
            .find(|r| r.call_id == id)
            .map(|r| r.output.clone())
            .unwrap()
    }

    fn removed(history: &[Item], id: &str) -> bool {
        match output(history, id) {
            ToolOutput::Text(t) => t.starts_with('['),
            ToolOutput::Image { .. } => false,
        }
    }

    /// Ten reads of 40k characters (10k tokens each, 100k in all) and four screenshots.
    fn long(call: fn(&str, &str, ToolOutput) -> [Item; 2]) -> Vec<Item> {
        let mut h = vec![Item::User("Label my emails.".into())];
        for i in 0..10 {
            if i % 3 == 0 {
                h.extend(call(&format!("s{i}"), "screenshot", shot()));
            }
            h.extend(call(&format!("r{i}"), "read_page", text(page(&format!("Inbox {i}"), 40_000))));
        }
        h
    }

    #[test]
    fn short_conversations_go_as_they_are() {
        let mut h = vec![Item::User("hi".into())];
        h.extend(anthropic_call("r1", "read_page", text(page("Inbox", 40_000))));
        h.extend(anthropic_call("s1", "screenshot", shot()));
        assert!(matches!(trimmed(&h), Cow::Borrowed(_)));
    }

    #[test]
    fn old_reads_and_screenshots_go_the_last_ones_stay() {
        for call in [anthropic_call as fn(&str, &str, ToolOutput) -> [Item; 2], openai_call] {
            let h = long(call);
            let t = trimmed(&h);
            // Reads 0..=6 go, the last three stay; screenshots s0, s3 go, s6, s9 stay.
            for i in 0..7 {
                assert!(removed(&t, &format!("r{i}")), "r{i}");
            }
            for i in 7..10 {
                assert_eq!(output(&t, &format!("r{i}")), output(&h, &format!("r{i}")), "r{i} stays");
            }
            assert_eq!(output(&t, "s0"), text(SHOT_REMOVED));
            assert_eq!(output(&t, "s3"), text(SHOT_REMOVED));
            assert_eq!(output(&t, "s6"), shot());
            assert_eq!(output(&t, "s9"), shot());
            let ToolOutput::Text(note) = output(&t, "r2") else { panic!() };
            assert_eq!(note, "[Read of “Inbox 2” — removed to save space. Read again if you need it.]");
        }
    }

    #[test]
    fn calls_results_and_reasoning_are_untouched() {
        for call in [anthropic_call as fn(&str, &str, ToolOutput) -> [Item; 2], openai_call] {
            let h = long(call);
            let t = trimmed(&h);
            assert_eq!(t.len(), h.len(), "no item is dropped or added");
            for (a, b) in h.iter().zip(t.iter()) {
                match (a, b) {
                    // Thinking, encrypted reasoning and the calls go back byte for byte.
                    (Item::Assistant(x), Item::Assistant(y)) => assert_eq!(x, y),
                    (Item::User(x), Item::User(y)) => assert_eq!(x, y),
                    (Item::ToolResults(x), Item::ToolResults(y)) => {
                        let ids = |r: &Vec<ToolResult>| r.iter().map(|r| (r.call_id.clone(), r.is_error)).collect::<Vec<_>>();
                        assert_eq!(ids(x), ids(y), "every call keeps its one result");
                    }
                    _ => panic!("item kinds changed"),
                }
            }
        }
    }

    #[test]
    fn errors_and_other_tools_stay() {
        let mut h = long(anthropic_call);
        // A big result from a tool that isn't a read, and a failed read, early on.
        h.insert(1, Item::Assistant(json!([{ "type": "tool_use", "id": "b1", "name": "get_browser_state", "input": {} }, { "type": "tool_use", "id": "e1", "name": "read_page", "input": {} }])));
        h.insert(2, Item::ToolResults(vec![
            ToolResult { call_id: "b1".into(), output: text("y".repeat(20_000)), is_error: false },
            ToolResult::error("e1", "The page couldn't run that."),
        ]));
        let t = trimmed(&h);
        assert_eq!(output(&t, "b1"), output(&h, "b1"));
        assert_eq!(output(&t, "e1"), text("The page couldn't run that."));
        assert!(removed(&t, "r0"));
    }

    #[test]
    fn the_cut_moves_in_steps_so_requests_share_their_start() {
        // Just past the start: the first cut.
        let mut h = vec![Item::User("go".into())];
        let mut n = 0;
        let mut add = |h: &mut Vec<Item>, chars: usize| {
            h.extend(openai_call(&format!("r{n}"), "read_page", text(page(&format!("Page {n}"), chars))));
            n += 1;
        };
        for _ in 0..9 {
            add(&mut h, 36_000); // 9k tokens each: 81k after nine
        }
        let first = trimmed(&h).into_owned();
        assert!(removed(&first, "r0"));
        // Small reads after it: the trimmed start doesn't change, only new items are added.
        for _ in 0..4 {
            add(&mut h, 4_000);
            let next = trimmed(&h);
            assert_eq!(&next[..first.len()], &first[..], "the start of the request is the same");
        }
        assert!(!removed(&trimmed(&h), "r8"), "reads after the cut stay until the next step");
        // Another 20k tokens: the cut moves, and more goes.
        for _ in 0..3 {
            add(&mut h, 30_000);
        }
        let later = trimmed(&h);
        assert_ne!(&later[..first.len()], &first[..]);
        assert!(removed(&later, "r8"));
        assert!(!removed(&later, &format!("r{}", n - 1)));
    }

    #[test]
    fn a_title_with_quotes_reads_back() {
        let mut h = long(anthropic_call);
        h.splice(1..1, anthropic_call("q", "read_page", text(page("Tom & \"Jerry\" <3>", 40_000))));
        let ToolOutput::Text(note) = output(&trimmed(&h), "q") else { panic!() };
        assert_eq!(note, "[Read of “Tom & \"Jerry\" <3>” — removed to save space. Read again if you need it.]");
    }
}
