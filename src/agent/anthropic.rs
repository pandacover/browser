//! The Anthropic Messages API, streamed, over plain HTTP (there's no official Rust SDK).
//!
//! - Adaptive thinking (always on for Opus 5.5) with `effort` set explicitly, and progress
//!   updates between tool calls (`display: "updates"`) so the panel isn't silent.
//! - `tool_choice: auto` (Opus 5.5 rejects forced tool use). Tools aren't `strict`: a request
//!   may have at most 20 strict tools and 24 optional parameters, and there are more. With
//!   `eager_input_streaming`, every call's input is checked (`actions::validate`) before it runs.
//! - Server-side fallbacks (`fallbacks: "default"`) retry a declined request on another model.
//! - Each assistant turn is kept exactly as it streamed in (thinking blocks with their
//!   signatures, unknown block types too) and sent back unchanged; the history only grows, and
//!   the system prompt and tools never change within a conversation, so prompt caching works.
//! - Long conversations are kept small on the server (`context_management`): old tool results
//!   are cleared, then the conversation is compacted into a summary. Server-side edits leave
//!   earlier thinking valid, which editing the history here wouldn't. If a model refuses them,
//!   the chat falls back to trimming here (`trim.rs`) with mismatched thinking dropped
//!   (`body_trimmed_here`).

use serde_json::{Value, json};

use super::{
    sse::SseEvent,
    trim,
    types::{Item, Live, ProviderError, Stop, ToolCall, ToolOutput, Turn, parse_input},
};

pub const URL: &str = "https://api.anthropic.com/v1/messages";
const VERSION: &str = "2026-10-21";
const BETA_FALLBACK: &str = "server-side-fallback-2026-07-01";
const BETA_UPDATES: &str = "thinking-display-updates-2026-08-18";
/// Clearing old tool results on the server (`clear_tool_uses_20250919`).
const BETA_CONTEXT: &str = "context-management-2025-06-27";
/// Compacting the conversation on the server when it gets long (`compact_20260112`).
const BETA_COMPACT: &str = "compact-2026-01-12";
/// `thinking.block_binding`, for the fallback that trims the history here.
const BETA_BINDING: &str = "thinking-binding-controls-2026-08-01";
pub const MAX_TOKENS: u32 = 64_000;

pub const DEFAULT_MODEL: &str = "claude-opus-5-5";
/// The models offered in the panel: (id, name).
pub const MODELS: [(&str, &str); 3] =
    [("claude-opus-5-5", "Claude Opus 5.5"), ("claude-sonnet-5-5", "Claude Sonnet 5.5"), ("claude-haiku-5-5", "Claude Haiku 5.5")];

/// Haiku 5.5 has no server-side fallback (a fallback list there is a 400).
fn has_fallback(model: &str) -> bool {
    !model.starts_with("claude-haiku")
}

/// How thinking comes back. Opus 5.5 and Sonnet 5.5 write progress updates between tool calls
/// (`updates`, a beta); Haiku 5.5 isn't one of the models that do, so it sends short summaries
/// of its thinking instead. Either way they're the notes in the panel.
fn display(model: &str) -> &'static str {
    if model.starts_with("claude-haiku") { "summarized" } else { "updates" }
}

/// The headers for a request. `body` is the request's body: one that trims here (it sets
/// `thinking.block_binding`) needs that beta instead of the context-management ones.
pub fn headers(key: &str, model: &str, body: &str) -> Vec<(String, String)> {
    let mut betas = Vec::new();
    if display(model) == "updates" {
        betas.push(BETA_UPDATES);
    }
    if has_fallback(model) {
        betas.push(BETA_FALLBACK);
    }
    if body.contains("\"block_binding\":") {
        betas.push(BETA_BINDING);
    } else {
        betas.extend([BETA_CONTEXT, BETA_COMPACT]);
    }
    let mut headers = vec![
        ("x-api-key".into(), key.into()),
        ("anthropic-version".into(), VERSION.into()),
        ("content-type".into(), "application/json".into()),
    ];
    if !betas.is_empty() {
        headers.push(("anthropic-beta".into(), betas.join(",")));
    }
    headers
}

/// A tool in the Messages API's form, from its name, description and (Anthropic-style) schema.
pub fn tool(name: &str, description: &str, schema: Value) -> Value {
    json!({
        "name": name,
        "description": description,
        "input_schema": schema,
        "eager_input_streaming": true,
    })
}

/// What the server does with a long conversation. The same on every request of a chat, like
/// `system` and `tools`: first old tool results are cleared (keeping the last few, and never the
/// small browser state), then, if it's still long, the conversation is compacted into a summary
/// (the `compaction` block in a turn, sent back with it).
pub fn context_management() -> Value {
    json!({ "edits": [
        {
            "type": "clear_tool_uses_20250919",
            "trigger": { "type": "input_tokens", "value": 100_000 },
            "keep": { "type": "tool_uses", "value": 6 },
            "clear_at_least": { "type": "input_tokens", "value": 30_000 },
            "exclude_tools": ["get_browser_state"],
        },
        { "type": "compact_20260112" },
    ] })
}

/// The request body. `tools` and `system` must be the same for every request of a conversation.
pub fn body(model: &str, effort: &str, system: &str, tools: &[Value], history: &[Item]) -> Value {
    let mut body = base(model, effort, system, tools, history);
    body["context_management"] = context_management();
    body
}

/// The fallback for a model that refuses `context_management`: the history trimmed here, and
/// thinking whose earlier context changed dropped by the server instead of refused.
pub fn body_trimmed_here(model: &str, effort: &str, system: &str, tools: &[Value], history: &[Item]) -> Value {
    let mut body = base(model, effort, system, tools, &trim::trimmed(history));
    body["thinking"]["block_binding"] = json!({ "prefix_mismatch_behavior": "drop_block" });
    body
}

/// A 400 that says the model doesn't take the server-side edits (so the chat trims here).
pub fn refuses_context_management(e: &ProviderError) -> bool {
    matches!(e, ProviderError::BadRequest(m) if ["context_management", "clear_tool_uses", "compact_2026", "context-management", "compact-2026"].iter().any(|k| m.contains(k)))
}

/// A one-off request with no tools (picking up memory after a task): one user message.
pub fn plain_body(model: &str, effort: &str, system: &str, user: &str) -> Value {
    json!({
        "model": model,
        "max_tokens": 4_000,
        "stream": true,
        "system": [{ "type": "text", "text": system }],
        "thinking": { "type": "adaptive", "display": display(model) },
        "output_config": { "effort": effort },
        "messages": [{ "role": "user", "content": [{ "type": "text", "text": user }] }],
    })
}

fn base(model: &str, effort: &str, system: &str, tools: &[Value], history: &[Item]) -> Value {
    let mut body = json!({
        "model": model,
        "max_tokens": MAX_TOKENS,
        "stream": true,
        "system": [{ "type": "text", "text": system }],
        "tools": tools,
        "tool_choice": { "type": "auto" },
        "thinking": { "type": "adaptive", "display": display(model) },
        "output_config": { "effort": effort },
        "messages": messages(history),
        // Caches everything up to the last cacheable block.
        "cache_control": { "type": "ephemeral" },
    });
    if has_fallback(model) {
        body["fallbacks"] = json!("default");
    }
    body
}

fn messages(history: &[Item]) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    for item in history {
        let (role, blocks): (&str, Vec<Value>) = match item {
            Item::User(text) => ("user", vec![json!({ "type": "text", "text": text })]),
            Item::Assistant(raw) => ("assistant", raw.as_array().cloned().unwrap_or_default()),
            Item::ToolResults(results) => (
                "user",
                results
                    .iter()
                    .map(|r| {
                        let content = match &r.output {
                            ToolOutput::Text(t) => json!([{ "type": "text", "text": t }]),
                            ToolOutput::Image { base64, media_type, note } => json!([
                                { "type": "image", "source": { "type": "base64", "media_type": media_type, "data": base64 } },
                                { "type": "text", "text": note },
                            ]),
                        };
                        json!({ "type": "tool_result", "tool_use_id": r.call_id, "content": content, "is_error": r.is_error })
                    })
                    .collect(),
            ),
        };
        // Two user entries in a row (results, then a new message) go in one message.
        match out.last_mut() {
            Some(last) if last["role"] == role => {
                if let Some(content) = last["content"].as_array_mut() {
                    content.extend(blocks);
                }
            }
            _ => out.push(json!({ "role": role, "content": blocks })),
        }
    }
    out
}

/// Puts a streamed turn back together.
#[derive(Default)]
pub struct Assembler {
    blocks: Vec<Value>,
    /// Each tool_use block's input JSON so far, by block index.
    partial: Vec<String>,
    stop_reason: Option<String>,
    refusal_category: Option<String>,
    model: String,
    finished: bool,
    error: Option<ProviderError>,
}

impl Assembler {
    /// Take in one event; returns what to show while it streams.
    pub fn event(&mut self, ev: &SseEvent) -> Vec<Live> {
        let Ok(data) = serde_json::from_str::<Value>(&ev.data) else { return Vec::new() };
        let kind = data["type"].as_str().unwrap_or(ev.event.as_str());
        let mut live = Vec::new();
        match kind {
            "message_start" => {
                if let Some(m) = data["message"]["model"].as_str() {
                    self.model = m.into();
                }
            }
            "content_block_start" => {
                let i = data["index"].as_u64().unwrap_or(self.blocks.len() as u64) as usize;
                let block = data["content_block"].clone();
                if block["type"] == "tool_use" {
                    live.push(Live::Tool(block["name"].as_str().unwrap_or_default().into()));
                }
                if let Some(t) = block["text"].as_str().filter(|t| !t.is_empty()) {
                    live.push(Live::Text(t.into()));
                }
                while self.blocks.len() <= i {
                    self.blocks.push(Value::Null);
                    self.partial.push(String::new());
                }
                self.blocks[i] = block;
            }
            "content_block_delta" => {
                let i = data["index"].as_u64().unwrap_or(0) as usize;
                let delta = &data["delta"];
                let Some(block) = self.blocks.get_mut(i) else { return live };
                let append = |block: &mut Value, field: &str, s: &str| {
                    let old = block[field].as_str().unwrap_or_default().to_string();
                    block[field] = Value::String(old + s);
                };
                match delta["type"].as_str().unwrap_or_default() {
                    "text_delta" => {
                        let t = delta["text"].as_str().unwrap_or_default();
                        append(block, "text", t);
                        live.push(Live::Text(t.into()));
                    }
                    "thinking_delta" => {
                        let t = delta["thinking"].as_str().unwrap_or_default();
                        append(block, "thinking", t);
                        if !t.is_empty() {
                            live.push(Live::Note(t.into()));
                        }
                    }
                    "signature_delta" => append(block, "signature", delta["signature"].as_str().unwrap_or_default()),
                    "input_json_delta" => self.partial[i].push_str(delta["partial_json"].as_str().unwrap_or_default()),
                    // A compaction block's summary comes in one delta.
                    "compaction_delta" => append(block, "content", delta["content"].as_str().unwrap_or_default()),
                    "citations_delta" => {
                        if !block["citations"].is_array() {
                            block["citations"] = json!([]);
                        }
                        if let Some(c) = block["citations"].as_array_mut() {
                            c.push(delta["citation"].clone());
                        }
                    }
                    _ => {}
                }
            }
            "content_block_stop" => {
                let i = data["index"].as_u64().unwrap_or(0) as usize;
                if let Some(block) = self.blocks.get_mut(i).filter(|b| b["type"] == "tool_use") {
                    // The input as it streamed; if it isn't valid JSON the block goes back with
                    // an empty input, and the call gets an error result.
                    match parse_input(&self.partial[i]) {
                        Ok(v) if v.is_object() => block["input"] = v,
                        _ => block["input"] = json!({}),
                    }
                }
            }
            "message_delta" => {
                if let Some(r) = data["delta"]["stop_reason"].as_str() {
                    self.stop_reason = Some(r.into());
                }
                let details = if data["delta"]["stop_details"].is_object() { &data["delta"]["stop_details"] } else { &data["stop_details"] };
                if let Some(c) = details["category"].as_str() {
                    self.refusal_category = Some(c.into());
                }
            }
            "message_stop" => self.finished = true,
            "error" => {
                let e = &data["error"];
                let msg = e["message"].as_str().unwrap_or("error").to_string();
                self.error = Some(match e["type"].as_str().unwrap_or_default() {
                    "overloaded_error" | "rate_limit_error" | "api_error" | "timeout_error" => ProviderError::Busy(msg),
                    "authentication_error" => ProviderError::Auth(msg),
                    "permission_error" => ProviderError::NotAllowed(msg),
                    _ => ProviderError::BadRequest(msg),
                });
            }
            _ => {}
        }
        live
    }

    pub(super) fn terminal(&self) -> bool {
        self.finished || self.error.is_some()
    }

    pub fn finish(self) -> Result<Turn, ProviderError> {
        if let Some(e) = self.error {
            return Err(e);
        }
        if !self.finished && self.stop_reason.is_none() {
            return Err(ProviderError::Network("The answer was cut off.".into()));
        }
        let mut blocks: Vec<(Value, String)> =
            self.blocks.into_iter().zip(self.partial).filter(|(b, _)| !b.is_null()).collect();
        // After a fallback partway through, what the declined model wrote before the switch
        // goes back without its thinking and tool calls (its text stays), and its calls aren't run.
        if let Some(last) = blocks.iter().rposition(|(b, _)| b["type"] == "fallback") {
            let mut i = 0;
            blocks.retain(|(b, _)| {
                let keep = i >= last || !matches!(b["type"].as_str(), Some("thinking" | "redacted_thinking" | "tool_use"));
                i += 1;
                keep
            });
        }
        let text: String =
            blocks.iter().filter(|(b, _)| b["type"] == "text").filter_map(|(b, _)| b["text"].as_str()).collect::<Vec<_>>().join("");
        let calls: Vec<ToolCall> = blocks
            .iter()
            .filter(|(b, _)| b["type"] == "tool_use")
            .map(|(b, raw)| ToolCall {
                id: b["id"].as_str().unwrap_or_default().into(),
                name: b["name"].as_str().unwrap_or_default().into(),
                input: parse_input(raw).and_then(|v| if v.is_object() { Ok(v) } else { Err(raw.clone()) }),
            })
            .collect();
        let stop = match self.stop_reason.as_deref() {
            Some("end_turn") | Some("stop_sequence") => Stop::Done,
            Some("tool_use") => Stop::ToolUse,
            Some("max_tokens") | Some("model_context_window_exceeded") => Stop::MaxTokens,
            Some("refusal") => Stop::Refusal(self.refusal_category),
            // Paused, or stopped right after compacting: send the conversation back to go on.
            Some("pause_turn") | Some("compaction") => Stop::Paused,
            Some(other) => Stop::Other(other.into()),
            None => Stop::Done,
        };
        let raw = Value::Array(blocks.into_iter().map(|(b, _)| b).collect());
        Ok(Turn { raw, text, calls, stop, model: self.model })
    }
}

/// An error response (before any stream).
pub fn http_error(status: u16, body: &str) -> ProviderError {
    let parsed: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let msg = parsed["error"]["message"].as_str().map(str::to_string).unwrap_or_else(|| body.chars().take(300).collect());
    match status {
        401 => ProviderError::Auth(msg),
        403 => ProviderError::NotAllowed(msg),
        408 | 429 | 500..=599 => ProviderError::Busy(msg),
        _ => ProviderError::BadRequest(msg),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::{sse::parse_all, types::ToolResult};

    fn run(stream: &str) -> (Result<Turn, ProviderError>, Vec<Live>) {
        let mut a = Assembler::default();
        let mut live = Vec::new();
        for ev in parse_all(stream) {
            live.extend(a.event(&ev));
        }
        (a.finish(), live)
    }

    const TOOL_STREAM: &str = r#"event: message_start
data: {"type":"message_start","message":{"id":"msg_1","model":"claude-opus-5-5","content":[]}}

event: content_block_start
data: {"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"","signature":""}}

event: content_block_delta
data: {"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"Opening the docs."}}

event: content_block_delta
data: {"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"sig123"}}

event: content_block_stop
data: {"type":"content_block_stop","index":0}

event: content_block_start
data: {"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"toolu_1","name":"open_tab","input":{}}}

event: content_block_delta
data: {"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"url\": \"https://exa"}}

event: content_block_delta
data: {"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"mple.com\"}"}}

event: content_block_stop
data: {"type":"content_block_stop","index":1}

event: message_delta
data: {"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":40}}

event: message_stop
data: {"type":"message_stop"}
"#;

    #[test]
    fn tool_call_with_thinking_round_trips() {
        let (turn, live) = run(TOOL_STREAM);
        let turn = turn.unwrap();
        assert_eq!(turn.stop, Stop::ToolUse);
        assert_eq!(turn.model, "claude-opus-5-5");
        assert_eq!(turn.calls.len(), 1);
        assert_eq!(turn.calls[0].name, "open_tab");
        assert_eq!(turn.calls[0].input, Ok(json!({ "url": "https://example.com" })));
        // The thinking block keeps its text and signature, to be sent back unchanged.
        assert_eq!(turn.raw[0], json!({ "type": "thinking", "thinking": "Opening the docs.", "signature": "sig123" }));
        assert_eq!(turn.raw[1]["input"], json!({ "url": "https://example.com" }));
        assert!(live.contains(&Live::Note("Opening the docs.".into())));
        assert!(live.contains(&Live::Tool("open_tab".into())));
    }

    #[test]
    fn invalid_tool_json_is_kept_as_raw_text() {
        let stream = TOOL_STREAM.replace(r#"mple.com\"}"#, r#"mple.com"#);
        let turn = run(&stream).0.unwrap();
        assert_eq!(turn.calls[0].input, Err(r#"{"url": "https://example.com"#.into()));
        assert_eq!(turn.raw[1]["input"], json!({}));
    }

    #[test]
    fn refusal_and_cut_off_streams() {
        let refusal = r#"data: {"type":"message_start","message":{"model":"claude-opus-5-5"}}

data: {"type":"message_delta","delta":{"stop_reason":"refusal","stop_details":{"category":"cyber"}}}

data: {"type":"message_stop"}
"#;
        assert_eq!(run(refusal).0.unwrap().stop, Stop::Refusal(Some("cyber".into())));
        let cut = r#"data: {"type":"message_start","message":{"model":"m"}}

data: {"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}
"#;
        assert!(matches!(run(cut).0, Err(ProviderError::Network(_))));
        let overloaded = r#"event: error
data: {"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}
"#;
        assert_eq!(run(overloaded).0, Err(ProviderError::Busy("Overloaded".into())));
    }

    #[test]
    fn fallback_drops_the_declined_partial_calls() {
        let stream = r#"data: {"type":"message_start","message":{"model":"claude-opus-5"}}

data: {"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"","signature":"a"}}

data: {"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"t0","name":"read_page","input":{}}}

data: {"type":"content_block_stop","index":1}

data: {"type":"content_block_start","index":2,"content_block":{"type":"fallback","from":{"model":"claude-opus-5-5"},"to":{"model":"claude-opus-5"}}}

data: {"type":"content_block_start","index":3,"content_block":{"type":"text","text":"Done."}}

data: {"type":"message_delta","delta":{"stop_reason":"end_turn"}}

data: {"type":"message_stop"}
"#;
        let turn = run(stream).0.unwrap();
        assert!(turn.calls.is_empty());
        let types: Vec<&str> = turn.raw.as_array().unwrap().iter().map(|b| b["type"].as_str().unwrap()).collect();
        assert_eq!(types, ["fallback", "text"]);
        assert_eq!(turn.text, "Done.");
    }

    #[test]
    fn history_becomes_alternating_messages() {
        let history = vec![
            Item::User("hi".into()),
            Item::Assistant(json!([{ "type": "tool_use", "id": "t1", "name": "x", "input": {} }])),
            Item::ToolResults(vec![ToolResult::text("t1", "ok")]),
            Item::User("and then".into()),
        ];
        let body = body("claude-opus-5-5", "medium", "sys", &[], &history);
        let msgs = body["messages"].as_array().unwrap();
        assert_eq!(msgs.len(), 3);
        assert_eq!(msgs[2]["content"][0]["type"], "tool_result");
        assert_eq!(msgs[2]["content"][1]["text"], "and then");
        assert_eq!(body["fallbacks"], "default");
        assert_eq!(body["thinking"]["type"], "adaptive");
        assert_eq!(body["output_config"]["effort"], "medium");
        assert_eq!(body["thinking"]["display"], "updates");
        let beta = |model: &str| headers("k", model, "{}").into_iter().find(|(k, _)| k == "anthropic-beta").map(|(_, v)| v);
        assert_eq!(
            beta("claude-sonnet-5-5").as_deref(),
            Some("thinking-display-updates-2026-08-18,server-side-fallback-2026-07-01,context-management-2025-06-27,compact-2026-01-12")
        );
        // Haiku has no fallbacks and writes no progress updates: summaries instead.
        let haiku = super::body("claude-haiku-5-5", "low", "s", &[], &[]);
        assert!(haiku.get("fallbacks").is_none());
        assert_eq!(haiku["thinking"]["display"], "summarized");
        assert_eq!(beta("claude-haiku-5-5").as_deref(), Some("context-management-2025-06-27,compact-2026-01-12"));
    }

    #[test]
    fn context_management_is_the_same_on_every_request() {
        let mut history = vec![Item::User("hi".into())];
        let first = body("claude-opus-5-5", "medium", "sys", &[], &history);
        history.push(Item::Assistant(json!([{ "type": "tool_use", "id": "t1", "name": "read_page", "input": {} }])));
        history.push(Item::ToolResults(vec![ToolResult::text("t1", "x".repeat(500_000))]));
        let later = body("claude-opus-5-5", "medium", "sys", &[], &history);
        assert_eq!(first["context_management"], later["context_management"]);
        let edits = &first["context_management"]["edits"];
        assert_eq!(edits[0]["type"], "clear_tool_uses_20250919");
        assert_eq!(edits[0]["trigger"], json!({ "type": "input_tokens", "value": 100_000 }));
        assert_eq!(edits[0]["keep"], json!({ "type": "tool_uses", "value": 6 }));
        assert_eq!(edits[0]["clear_at_least"], json!({ "type": "input_tokens", "value": 30_000 }));
        assert_eq!(edits[0]["exclude_tools"], json!(["get_browser_state"]));
        assert_eq!(edits[1], json!({ "type": "compact_20260112" }));
        // Server-side: the history itself goes as it is, however long.
        assert_eq!(later["messages"][2]["content"][0]["content"][0]["text"].as_str().unwrap().len(), 500_000);
        for (model, _) in MODELS {
            let b = body(model, "low", "s", &[], &[]);
            let h = headers("k", model, &b.to_string());
            let betas = &h.iter().find(|(k, _)| k == "anthropic-beta").unwrap().1;
            assert!(betas.contains("context-management-2025-06-27") && betas.contains("compact-2026-01-12"), "{model}: {betas}");
            assert!(!betas.contains("thinking-binding"), "{model}");
        }
    }

    #[test]
    fn a_compaction_block_streams_in_and_goes_back_unchanged() {
        let stream = r#"data: {"type":"message_start","message":{"model":"claude-opus-5-5"}}

data: {"type":"content_block_start","index":0,"content_block":{"type":"compaction","content":""}}

data: {"type":"content_block_delta","index":0,"delta":{"type":"compaction_delta","content":"The user wants their emails labelled; 40 done."}}

data: {"type":"content_block_stop","index":0}

data: {"type":"content_block_start","index":1,"content_block":{"type":"text","text":"Carrying on."}}

data: {"type":"content_block_stop","index":1}

data: {"type":"message_delta","delta":{"stop_reason":"end_turn"}}

data: {"type":"message_stop"}
"#;
        let turn = run(stream).0.unwrap();
        assert_eq!(turn.raw[0], json!({ "type": "compaction", "content": "The user wants their emails labelled; 40 done." }));
        assert_eq!(turn.text, "Carrying on.", "the summary isn't shown as the answer");
        let history = vec![Item::User("go".into()), Item::Assistant(turn.raw.clone())];
        assert_eq!(body("claude-opus-5-5", "low", "s", &[], &history)["messages"][1]["content"], turn.raw);
        // Stopping right after compacting carries on.
        let paused = stream.replace(r#""stop_reason":"end_turn""#, r#""stop_reason":"compaction""#);
        assert_eq!(run(&paused).0.unwrap().stop, Stop::Paused);
    }

    #[test]
    fn the_fallback_trims_here_and_drops_mismatched_thinking() {
        let mut history = vec![Item::User("go".into())];
        for i in 0..12 {
            history.push(Item::Assistant(json!([
                { "type": "thinking", "thinking": "t", "signature": format!("s{i}") },
                { "type": "tool_use", "id": format!("t{i}"), "name": "read_page", "input": {} },
            ])));
            history.push(Item::ToolResults(vec![ToolResult::text(&format!("t{i}"), crate::agent::page_block("https://a/", "A", &"x".repeat(40_000)))]));
        }
        let b = body_trimmed_here("claude-opus-5-5", "low", "s", &[], &history);
        assert!(b.get("context_management").is_none());
        assert_eq!(b["thinking"]["block_binding"], json!({ "prefix_mismatch_behavior": "drop_block" }));
        assert_eq!(b["thinking"]["type"], "adaptive");
        let first_result = b["messages"][2]["content"][0]["content"][0]["text"].as_str().unwrap();
        assert!(first_result.starts_with("[Read of “A”"), "{first_result}");
        // Thinking goes back as it came.
        assert_eq!(b["messages"][1]["content"][0]["signature"], "s0");
        let h = headers("k", "claude-opus-5-5", &b.to_string());
        let betas = &h.iter().find(|(k, _)| k == "anthropic-beta").unwrap().1;
        assert!(betas.contains("thinking-binding-controls-2026-08-01") && !betas.contains("context-management"), "{betas}");
        assert!(refuses_context_management(&ProviderError::BadRequest("context_management.edits.1: Extra inputs are not permitted".into())));
        assert!(!refuses_context_management(&ProviderError::BadRequest("messages: too long".into())));
        assert!(!refuses_context_management(&ProviderError::Busy("context_management".into())));
    }

    #[test]
    fn a_plain_request_has_no_tools() {
        let b = plain_body("claude-haiku-5-5", "low", "sys", "hi");
        assert!(b.get("tools").is_none() && b.get("tool_choice").is_none() && b.get("context_management").is_none());
        assert_eq!(b["messages"], json!([{ "role": "user", "content": [{ "type": "text", "text": "hi" }] }]));
    }

    #[test]
    fn http_errors() {
        assert!(matches!(http_error(401, r#"{"error":{"message":"bad key"}}"#), ProviderError::Auth(m) if m == "bad key"));
        assert!(matches!(http_error(529, "x"), ProviderError::Busy(_)));
        assert!(matches!(http_error(408, "x"), ProviderError::Busy(_)));
        assert!(matches!(http_error(400, "x"), ProviderError::BadRequest(_)));
    }
}
