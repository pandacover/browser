//! Client-side trimming for long conversations, where the provider can't do it on its server
//! (the ChatGPT route refuses `truncation`; Anthropic does it server-side and only falls back
//! to this). `Chat::history` is never edited: the request is built from a trimmed copy.
//!
//! Each large result has a size limit. Once the original conversation passes `START` estimated
//! tokens, older large results become short previews and older images lose their pixels. Every
//! call keeps its result in place, and assistant blocks go back unchanged.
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
/// The large results and images kept near each cut.
const KEEP_RESULTS: usize = 3;
const KEEP_SHOTS: usize = 2;
/// Limits in UTF-8 bytes. Small results retain their full text, including ordinary errors.
const LARGE_RESULT: usize = 2_048;
const RECENT_RESULT: usize = 48_000;
const OLD_PREVIEW: usize = 480;
/// A screenshot, counted as a picture of a window costs, not by its base64 length.
const SHOT_TOKENS: usize = 1_600;

pub const SHOT_REMOVED: &str = "[Screenshot removed.]";

/// Tools whose results are page text: the big ones.
fn is_read(tool: &str) -> bool {
    matches!(tool, "read_page" | "read_list" | "find")
}

/// Roughly how many tokens an entry costs: characters / 4, a screenshot as a picture.
pub(super) fn tokens(item: &Item) -> usize {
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
fn tool_names(history: &[Item]) -> HashMap<(usize, usize), &str> {
    let mut calls = HashMap::new();
    let mut results = HashMap::new();
    for (i, item) in history.iter().enumerate() {
        match item {
            Item::Assistant(raw) => {
                for b in raw.as_array().into_iter().flatten() {
                    let id = match b["type"].as_str() {
                        Some("tool_use") => b["id"].as_str(),
                        Some("function_call") => b["call_id"].as_str(),
                        _ => None,
                    };
                    if let (Some(id), Some(name)) = (id, b["name"].as_str()) {
                        calls.insert(id, name);
                    }
                }
            }
            Item::ToolResults(batch) => {
                for (j, result) in batch.iter().enumerate() {
                    if let Some(name) = calls.remove(result.call_id.as_str()) {
                        results.insert((i, j), name);
                    }
                }
            }
            Item::User(_) => {}
        }
    }
    results
}

/// Where the cut is: results in `history[..cut]` may be trimmed. It's after the entry that took
/// the conversation past the last step it has reached (`START`, `START + STEP`, ...), so it only
/// moves when the conversation grows by another step.
fn cut(history: &[Item], start: usize, step: usize) -> usize {
    let step = step.max(1);
    let mut total = 0;
    let mut next = start;
    let mut cut = 0;
    for (i, item) in history.iter().enumerate() {
        total += tokens(item);
        if total >= next {
            cut = i + 1;
            next = total.saturating_add(step - (total - next) % step);
        }
    }
    cut
}

fn prefix(text: &str, max: usize) -> &str {
    &text[..text.floor_char_boundary(max.min(text.len()))]
}

/// The browser's page header carries its URL and escaped title on the same line.
fn page_attr(text: &str, attr: &str) -> Option<String> {
    let line = text.lines().take(2).find(|line| line.starts_with("<page "))?;
    let (_, rest) = line.split_once(attr)?;
    let (value, _) = rest.split_once('"')?;
    let value = prefix(value, 240);
    Some(value.replace("&quot;", "\"").replace("&lt;", "<").replace("&amp;", "&"))
}

pub(super) fn excerpt(text: &str, bytes: usize) -> String {
    let half = bytes / 2;
    let head = prefix(text, half);
    let tail = &text[text.ceil_char_boundary(text.len().saturating_sub(half))..];
    format!("{head}\n[… {} bytes omitted …]\n{tail}", text.len() - head.len() - tail.len())
}

fn compact_text(text: &str, tool: Option<&str>, bytes: usize) -> String {
    let mut out = match tool {
        Some(tool) if is_read(tool) || matches!(tool, "read_file" | "list_files") => {
            let title = page_attr(text, " title=\"").filter(|t| !t.trim().is_empty()).unwrap_or_else(|| "page".into());
            let url = page_attr(text, " url=\"").map(|url| format!(" {url}")).unwrap_or_default();
            format!("[Read of “{title}”{url} — compacted. Read again for the full result.]")
        }
        Some(tool) => format!("[Result from {} — compacted.]", prefix(tool, 100)),
        None => "[Tool result — compacted.]".into(),
    };
    out.push('\n');
    out.push_str(&excerpt(text, bytes));
    // The MCP adapter emits resource references as standalone lines, including for resources
    // embedded deep inside the result. Keep a bounded set beyond the head and tail excerpt.
    if text.starts_with("<tool-result ") {
        let references: Vec<_> = text.lines()
            .filter(|line| line.starts_with("[resource: ") && line.ends_with(']') && line.len() <= 240 && !out.contains(line))
            .take(3)
            .collect();
        if !references.is_empty() {
            let at = out.rfind("\n</tool-result>").unwrap_or(out.len());
            out.insert_str(at, &format!("\n{}", references.join("\n")));
        }
    }
    out
}

/// The conversation as it should be sent.
pub fn trimmed(history: &[Item]) -> Cow<'_, [Item]> {
    trimmed_at(history, START, STEP, KEEP_RESULTS)
}

/// The cut depends only on original history. Appends within a stage leave every prior result
/// unchanged, including its preview and whether it still has its full text.
pub fn trimmed_at(history: &[Item], start: usize, step: usize, keep_results: usize) -> Cow<'_, [Item]> {
    let cut = cut(history, start, step);
    let mut large = 0;
    let mut shots = 0;
    let mut edits = Vec::new();
    let mut names = None;
    for (i, item) in history.iter().enumerate().rev() {
        let Item::ToolResults(results) = item else { continue };
        for (j, r) in results.iter().enumerate().rev() {
            let (text, limit, removed_image) = match &r.output {
                ToolOutput::Image { note, .. } if i < cut => {
                    shots += 1;
                    if shots <= KEEP_SHOTS {
                        continue;
                    }
                    (note, OLD_PREVIEW, true)
                }
                ToolOutput::Text(t) if i < cut && t.len() >= LARGE_RESULT => {
                    large += 1;
                    (t, if large > keep_results { OLD_PREVIEW } else { RECENT_RESULT }, false)
                }
                ToolOutput::Text(t) => (t, RECENT_RESULT, false),
                ToolOutput::Image { .. } => continue,
            };
            let replacement = if removed_image && !text.starts_with("<tool-result ") {
                SHOT_REMOVED.into()
            } else if removed_image && text.len() <= limit {
                format!("[Tool image removed.]\n{text}")
            } else if text.len() > limit {
                let names = names.get_or_insert_with(|| tool_names(history));
                compact_text(text, names.get(&(i, j)).copied(), limit)
            } else {
                continue;
            };
            edits.push((i, j, replacement));
        }
    }
    if edits.is_empty() {
        return Cow::Borrowed(history);
    }
    // Build the copy without allocating the payloads that are about to be replaced.
    Cow::Owned(history.iter().enumerate().map(|(i, item)| match item {
        Item::ToolResults(results) => Item::ToolResults(results.iter().enumerate().map(|(j, result)| {
            if edits.last().is_some_and(|(ei, ej, _)| (*ei, *ej) == (i, j)) {
                let (_, _, text) = edits.pop().unwrap();
                ToolResult { call_id: result.call_id.clone(), output: ToolOutput::Text(text), is_error: result.is_error }
            } else {
                result.clone()
            }
        }).collect()),
        _ => item.clone(),
    }).collect())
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
    fn file_and_connector_results_share_the_page_context_budget() {
        for name in ["read_file", "connector_search"] {
            let mut history = Vec::new();
            for i in 0..24 {
                history.extend(openai_call(&format!("r{i}"), name, text("x".repeat(20_000))));
            }
            let bytes: usize = trimmed(&history).iter().filter_map(|item| match item {
                Item::ToolResults(results) => Some(results.iter().map(|result| match &result.output {
                    ToolOutput::Text(text) => text.len(),
                    _ => 0,
                }).sum::<usize>()),
                _ => None,
            }).sum();
            assert!(bytes < 100_000, "{name}: {bytes} bytes transmitted");
        }
    }

    #[test]
    fn a_large_recent_result_is_bounded_and_has_a_stable_utf8_preview() {
        let payload = format!(
            "<tool-result server=\"Local\" tool=\"search\">\n{}\n[resource: note paper://paper/6]\n{}\n</tool-result>",
            "雪".repeat(20_000),
            "🍀".repeat(15_000),
        );
        let mut h = openai_call("one", "search", text(&payload)).to_vec();
        let first = trimmed(&h).into_owned();
        let ToolOutput::Text(preview) = output(&first, "one") else { panic!() };
        assert!(preview.len() < RECENT_RESULT + 200);
        assert!(preview.contains("<tool-result server=\"Local\""));
        assert!(preview.contains("[resource: note paper://paper/6]\n</tool-result>"));
        assert_eq!(output(&h, "one"), text(payload));
        // Legacy call IDs may reappear on another appended turn without changing the prefix.
        h.extend(openai_call("one", "read_page", text("small")));
        assert_eq!(&trimmed(&h)[..first.len()], &first);
    }

    #[test]
    fn legacy_results_need_no_size_or_tool_metadata_in_saved_chats() {
        use crate::agent::{Chat, chats, types::Provider};
        let mut chat = Chat::new(5, Provider::ChatGpt, "m".into());
        chat.history.extend(openai_call("file", "read_file", text("x".repeat(100_000))));
        // An old result whose call metadata is absent still gets the per-result limit.
        chat.history.push(Item::ToolResults(vec![ToolResult::error("other", "z".repeat(60_000))]));
        let saved = chats::chat_to_json(&chat, &mut |_, _| String::new());
        let legacy = chats::chat_from_json(&saved, |_| None).unwrap();
        let history = trimmed(&legacy.history);
        assert_eq!(history[0], chat.history[0]);
        let ToolOutput::Text(note) = output(&history, "other") else { panic!() };
        assert!(note.starts_with("[Tool result — compacted.]"));
        let Item::ToolResults(results) = &history[2] else { panic!() };
        assert!(results[0].is_error);
        assert_eq!(results[0].call_id, "other");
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
            assert!(note.starts_with("[Read of “Inbox 2” https://mail.example/ — compacted."));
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
    fn large_results_of_any_tool_are_budgeted_but_small_errors_stay() {
        let mut h = long(anthropic_call);
        // A big result from a tool that isn't a read, and a failed read, early on.
        h.insert(1, Item::Assistant(json!([{ "type": "tool_use", "id": "b1", "name": "get_browser_state", "input": {} }, { "type": "tool_use", "id": "e1", "name": "read_page", "input": {} }])));
        h.insert(2, Item::ToolResults(vec![
            ToolResult { call_id: "b1".into(), output: text("y".repeat(20_000)), is_error: false },
            ToolResult::error("e1", "The page couldn't run that."),
        ]));
        let t = trimmed(&h);
        assert!(removed(&t, "b1"));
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
        assert!(note.starts_with("[Read of “Tom & \"Jerry\" <3>” https://mail.example/ — compacted."));
    }
}
