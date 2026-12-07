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

use serde_json::{Value, json};

use super::{
    sse::SseEvent,
    types::{Item, Live, ProviderError, Stop, ToolCall, ToolOutput, Turn, parse_input},
};

pub const URL: &str = "https://api.anthropic.com/v1/messages";
const VERSION: &str = "2026-10-21";
const BETA_FALLBACK: &str = "server-side-fallback-2026-07-01";
const BETA_UPDATES: &str = "thinking-display-updates-2026-08-18";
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

pub fn headers(key: &str, model: &str) -> Vec<(String, String)> {
    let mut betas = Vec::new();
    if display(model) == "updates" {
        betas.push(BETA_UPDATES);
    }
    if has_fallback(model) {
        betas.push(BETA_FALLBACK);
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

/// The request body. `tools` and `system` must be the same for every request of a conversation.
pub fn body(model: &str, effort: &str, system: &str, tools: &[Value], history: &[Item]) -> Value {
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
                    "overloaded_error" | "rate_limit_error" | "api_error" => ProviderError::Busy(msg),
                    "authentication_error" => ProviderError::Auth(msg),
                    "permission_error" => ProviderError::NotAllowed(msg),
                    "invalid_request_error" => ProviderError::BadRequest(msg),
                    _ => ProviderError::Network(msg),
                });
            }
            _ => {}
        }
        live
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
            Some("pause_turn") => Stop::Paused,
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
        429 | 500..=599 => ProviderError::Busy(msg),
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
        let beta = |model: &str| headers("k", model).into_iter().find(|(k, _)| k == "anthropic-beta").map(|(_, v)| v);
        assert_eq!(beta("claude-sonnet-5-5").as_deref(), Some("thinking-display-updates-2026-08-18,server-side-fallback-2026-07-01"));
        // Haiku has no fallbacks and writes no progress updates: summaries instead, and no betas.
        let haiku = super::body("claude-haiku-5-5", "low", "s", &[], &[]);
        assert!(haiku.get("fallbacks").is_none());
        assert_eq!(haiku["thinking"]["display"], "summarized");
        assert_eq!(beta("claude-haiku-5-5"), None);
    }

    #[test]
    fn http_errors() {
        assert!(matches!(http_error(401, r#"{"error":{"message":"bad key"}}"#), ProviderError::Auth(m) if m == "bad key"));
        assert!(matches!(http_error(529, "x"), ProviderError::Busy(_)));
        assert!(matches!(http_error(400, "x"), ProviderError::BadRequest(_)));
    }
}
