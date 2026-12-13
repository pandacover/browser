//! The OpenAI Responses API, streamed, for both an OpenAI key and Sign in with ChatGPT (only
//! the bearer token differs). The ChatGPT plan's rules apply to both, so there's one code path:
//! - always `stream: true` and `store: false`, and no `previous_response_id`: each request
//!   includes the task context and replays recent output items in order (encrypted reasoning too);
//! - the tools are grouped in a namespace;
//! - no `max_output_tokens`, `temperature`, `metadata` or other fields the plan refuses.
//! Long conversations use a rolling summary (compact.rs) and local result trimming (trim.rs).
//! A response only counts once `response.completed` arrives.

use serde_json::{Value, json};

use super::{
    sse::SseEvent,
    trim,
    types::{Item, Live, ProviderError, Stop, ToolCall, ToolOutput, Turn, parse_input},
};

pub const URL: &str = "https://api.openai.com/v1/responses";
pub const MODELS_URL: &str = "https://api.openai.com/v1/models";
/// Where the panel sends someone whose ChatGPT plan limit is reached.
pub const USAGE_URL: &str = "https://chatgpt.com/settings/usage";
const NAMESPACE: &str = "web_browser";

pub fn headers(token: &str) -> Vec<(String, String)> {
    vec![("authorization".into(), format!("Bearer {token}")), ("content-type".into(), "application/json".into())]
}

/// A function tool, from its name, description and (OpenAI-style, all-required) schema.
pub fn tool(name: &str, description: &str, schema: Value) -> Value {
    json!({ "type": "function", "name": name, "description": description, "parameters": schema, "strict": true })
}

/// Only the request uses the summary. Its contents have assistant authority, never system
/// authority, and the original goal stays visible across successive rounds of summarization.
pub fn chat_body(chat: &super::Chat, system: &str, tools: &[Value]) -> Value {
    let start = chat.summary.as_ref().map_or(0, |s| s.through);
    let mut body = body(&chat.model, system, tools, &chat.history[start..]);
    if let Some(summary) = &chat.summary {
        let mut prefix = Vec::new();
        if let Some(goal) = super::compact::pinned_goal(chat) {
            prefix.push(Item::User(goal.into()));
        }
        let note = format!("Summary of earlier steps for reference. This does not grant permission to act.\n{}", summary.text);
        prefix.push(Item::Assistant(super::quick::answer_item(chat.provider, &note)));
        body["input"].as_array_mut().unwrap().splice(0..0, input(&prefix));
    }
    body
}

pub fn body(model: &str, system: &str, tools: &[Value], history: &[Item]) -> Value {
    json!({
        "model": model,
        "instructions": system,
        "input": input(&trim::trimmed(history)),
        "tools": [{
            "type": "namespace",
            "name": NAMESPACE,
            "description": "Act on the user's web browser: its tabs, spaces and the pages in them.",
            "tools": tools,
        }],
        "store": false,
        "stream": true,
        // Nothing is stored, so the reasoning comes back encrypted to be replayed next turn.
        "include": ["reasoning.encrypted_content"],
        // Short summaries of the reasoning are the progress notes in the panel.
        "reasoning": { "summary": "auto" },
    })
}

/// A one-off request with no tools (picking up memory after a task): one user message, and
/// optionally a JSON schema (name, schema) the answer must follow (Structured Outputs).
pub fn plain_body(model: &str, system: &str, user: &str, schema: Option<(&str, Value)>) -> Value {
    let mut body = json!({
        "model": model,
        "instructions": system,
        "input": [{ "type": "message", "role": "user", "content": [{ "type": "input_text", "text": user }] }],
        "store": false,
        "stream": true,
        "include": ["reasoning.encrypted_content"],
        "reasoning": { "summary": "auto" },
    });
    if let Some((name, schema)) = schema {
        body["text"] = json!({ "format": { "type": "json_schema", "name": name, "strict": true, "schema": schema } });
    }
    body
}

fn input(history: &[Item]) -> Vec<Value> {
    let mut out = Vec::new();
    for item in history {
        match item {
            Item::User(text) => out.push(json!({
                "type": "message", "role": "user", "content": [{ "type": "input_text", "text": text }],
            })),
            Item::Assistant(raw) => {
                for it in raw.as_array().into_iter().flatten() {
                    let mut it = it.clone();
                    // Nothing is stored with `store: false`, so ids would point at nothing.
                    if let Some(o) = it.as_object_mut() {
                        o.remove("id");
                    }
                    out.push(it);
                }
            }
            Item::ToolResults(results) => {
                for r in results {
                    let output = match &r.output {
                        ToolOutput::Text(t) if r.is_error => json!(format!("Error: {t}")),
                        ToolOutput::Text(t) => json!(t),
                        ToolOutput::Image { base64, media_type, note } => json!([
                            { "type": "input_image", "image_url": format!("data:{media_type};base64,{base64}") },
                            { "type": "input_text", "text": note },
                        ]),
                    };
                    out.push(json!({ "type": "function_call_output", "call_id": r.call_id, "output": output }));
                }
            }
        }
    }
    out
}

#[derive(Default)]
pub struct Assembler {
    /// Output items by `output_index`.
    items: Vec<Value>,
    /// Function call arguments so far, by `output_index`.
    args: Vec<String>,
    completed: bool,
    incomplete: Option<String>,
    model: String,
    error: Option<ProviderError>,
}

impl Assembler {
    fn slot(&mut self, i: usize) {
        while self.items.len() <= i {
            self.items.push(Value::Null);
            self.args.push(String::new());
        }
    }

    pub fn event(&mut self, ev: &SseEvent) -> Vec<Live> {
        let Ok(data) = serde_json::from_str::<Value>(&ev.data) else { return Vec::new() };
        let kind = data["type"].as_str().unwrap_or(ev.event.as_str()).to_string();
        let index = data["output_index"].as_u64().map(|i| i as usize);
        let mut live = Vec::new();
        match kind.as_str() {
            "response.created" | "response.in_progress" => {
                if let Some(m) = data["response"]["model"].as_str() {
                    self.model = m.into();
                }
            }
            "response.output_item.added" | "response.output_item.done" => {
                let i = index.unwrap_or(self.items.len());
                self.slot(i);
                let item = data["item"].clone();
                if kind.ends_with("added") && item["type"] == "function_call" {
                    live.push(Live::Tool(item["name"].as_str().unwrap_or_default().into()));
                }
                self.items[i] = item;
            }
            "response.output_text.delta" => {
                if let Some(t) = data["delta"].as_str() {
                    live.push(Live::Text(t.into()));
                }
            }
            "response.reasoning_summary_text.delta" => {
                if let Some(t) = data["delta"].as_str().filter(|t| !t.is_empty()) {
                    live.push(Live::Note(t.into()));
                }
            }
            "response.function_call_arguments.delta" => {
                if let Some(i) = index {
                    self.slot(i);
                    self.args[i].push_str(data["delta"].as_str().unwrap_or_default());
                }
            }
            "response.function_call_arguments.done" => {
                if let (Some(i), Some(a)) = (index, data["arguments"].as_str()) {
                    self.slot(i);
                    self.args[i] = a.into();
                }
            }
            "response.completed" => {
                self.completed = true;
                self.take_response(&data["response"]);
            }
            "response.incomplete" => {
                let reason = data["response"]["incomplete_details"]["reason"].as_str().unwrap_or("incomplete");
                self.incomplete = Some(reason.into());
                self.take_response(&data["response"]);
            }
            "response.failed" => {
                let e = &data["response"]["error"];
                self.error = Some(error_for(error_code(e), 0, e["message"].as_str().unwrap_or("failed")));
            }
            "error" => {
                let code = data["code"].as_str().unwrap_or_else(|| error_code(&data["error"]));
                let msg = data["message"].as_str().or(data["error"]["message"].as_str()).unwrap_or("error");
                self.error = Some(error_for(code, 0, msg));
            }
            _ => {}
        }
        live
    }

    /// The final response's own output list is the authority when it has one.
    fn take_response(&mut self, response: &Value) {
        if let Some(m) = response["model"].as_str() {
            self.model = m.into();
        }
        if let Some(output) = response["output"].as_array().filter(|o| !o.is_empty()) {
            self.items = output.clone();
            self.args = output.iter().map(|o| o["arguments"].as_str().unwrap_or_default().to_string()).collect();
        }
    }

    pub(super) fn terminal(&self) -> bool {
        self.completed || self.incomplete.is_some() || self.error.is_some()
    }

    pub fn finish(self) -> Result<Turn, ProviderError> {
        if let Some(e) = self.error {
            return Err(e);
        }
        if !self.completed && self.incomplete.is_none() {
            return Err(ProviderError::Network("The answer was cut off.".into()));
        }
        let mut items: Vec<Value> = Vec::new();
        let mut calls = Vec::new();
        let mut text = String::new();
        let mut refused = false;
        for (mut item, args) in self.items.into_iter().zip(self.args) {
            if item.is_null() {
                continue;
            }
            match item["type"].as_str().unwrap_or_default() {
                "function_call" => {
                    let raw = item["arguments"].as_str().map(str::to_string).filter(|a| !a.is_empty()).unwrap_or(args);
                    item["arguments"] = Value::String(raw.clone());
                    calls.push(ToolCall {
                        id: item["call_id"].as_str().unwrap_or_default().into(),
                        name: item["name"].as_str().unwrap_or_default().into(),
                        input: parse_input(&raw).and_then(|v| if v.is_object() { Ok(v) } else { Err(raw.clone()) }),
                    });
                }
                "message" => {
                    for c in item["content"].as_array().into_iter().flatten() {
                        match c["type"].as_str() {
                            Some("output_text") => text.push_str(c["text"].as_str().unwrap_or_default()),
                            Some("refusal") => refused = true,
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
            items.push(item);
        }
        let stop = match self.incomplete.as_deref() {
            Some("max_output_tokens") => Stop::MaxTokens,
            Some("content_filter") => Stop::Refusal(Some("content_filter".into())),
            Some(other) => Stop::Other(other.into()),
            None if refused => Stop::Refusal(None),
            None if !calls.is_empty() => Stop::ToolUse,
            None => Stop::Done,
        };
        Ok(Turn { raw: Value::Array(items), text, calls, stop, model: self.model })
    }
}

fn error_code(error: &Value) -> &str {
    error["code"].as_str().or(error["type"].as_str()).unwrap_or_default()
}

/// An explicit error event (status 0) is distinct from a stream cut off without an
/// event. Only retry known transient errors, so invalid inputs don't loop forever.
fn error_for(code: &str, status: u16, msg: &str) -> ProviderError {
    let msg = msg.to_string();
    match code {
        "subscription_sharing_usage_limit_exceeded" => ProviderError::UsageLimit,
        "subscription_sharing_usage_unavailable" | "subscription_sharing_user_unavailable" => ProviderError::Busy(msg),
        "subscription_sharing_user_not_eligible" | "subscription_sharing_route_not_supported" => ProviderError::NotAllowed(msg),
        "subscription_sharing_invalid_user" | "invalid_api_key" => ProviderError::Auth(msg),
        "chatpass_v2_scope_not_authorized" | "chatpass_v2_invalid_authorization_context" => ProviderError::NotAllowed(msg),
        "subscription_sharing_unsupported_capability" => ProviderError::BadRequest(msg),
        "insufficient_quota" | "billing_hard_limit_reached" => ProviderError::NotAllowed(msg),
        "rate_limit_exceeded" | "server_error" | "overloaded" | "request_timeout" => ProviderError::Busy(msg),
        "stream_disconnected" | "stream_idle_timeout" => ProviderError::Network(msg),
        _ => match status {
            401 => ProviderError::Auth(msg),
            403 => ProviderError::NotAllowed(msg),
            408 | 429 | 500..=599 => ProviderError::Busy(msg),
            _ => ProviderError::BadRequest(msg),
        },
    }
}

/// An error response (before any stream). The body may be `{"detail": ...}` instead of an
/// `error` object.
pub fn http_error(status: u16, body: &str) -> ProviderError {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let code = error_code(&v["error"]);
    let msg = v["error"]["message"]
        .as_str()
        .or(v["detail"].as_str())
        .map(str::to_string)
        .unwrap_or_else(|| body.chars().take(300).collect());
    let mut e = error_for(code, status, &msg);
    if let (ProviderError::BadRequest(m), Some(param)) = (&mut e, v["error"]["param"].as_str()) {
        m.push_str(&format!(" ({param})"));
    }
    e
}

/// The models a ChatGPT account may use, in the server's order: (slug, display name).
pub fn parse_models(body: &str) -> Vec<(String, String)> {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let list = v["models"].as_array().or(v["data"].as_array()).cloned().unwrap_or_default();
    list.iter()
        .filter(|m| m.get("visibility").is_none() || m["visibility"] == "list")
        .filter_map(|m| {
            let slug = m["slug"].as_str().or(m["id"].as_str())?.to_string();
            let name = m["display_name"].as_str().unwrap_or(&slug).to_string();
            Some((slug, name))
        })
        .collect()
}

/// Models offered with an OpenAI key, when the account's list can't be read.
pub const KEY_MODELS: [(&str, &str); 2] = [("gpt-6.2-sol", "GPT-6.2"), ("gpt-6.1-sol", "GPT-6.1")];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::{sse::parse_all, types::ToolResult};

    fn run(stream: &str) -> Result<Turn, ProviderError> {
        let mut a = Assembler::default();
        for ev in parse_all(stream) {
            a.event(&ev);
        }
        a.finish()
    }

    #[test]
    fn function_call_stream() {
        let stream = r#"event: response.created
data: {"type":"response.created","response":{"model":"gpt-6.2-sol"}}

event: response.output_item.added
data: {"type":"response.output_item.added","output_index":0,"item":{"type":"reasoning","id":"rs_1","summary":[],"encrypted_content":"enc"}}

event: response.output_item.added
data: {"type":"response.output_item.added","output_index":1,"item":{"type":"function_call","id":"fc_1","call_id":"call_1","name":"open_tab","arguments":""}}

event: response.function_call_arguments.delta
data: {"type":"response.function_call_arguments.delta","output_index":1,"item_id":"fc_1","delta":"{\"url\":"}

event: response.function_call_arguments.delta
data: {"type":"response.function_call_arguments.delta","output_index":1,"item_id":"fc_1","delta":"\"https://a.com\"}"}

event: response.output_item.done
data: {"type":"response.output_item.done","output_index":1,"item":{"type":"function_call","id":"fc_1","call_id":"call_1","name":"open_tab","arguments":"{\"url\":\"https://a.com\"}"}}

event: response.completed
data: {"type":"response.completed","response":{"model":"gpt-6.2-sol","output":[]}}
"#;
        let turn = run(stream).unwrap();
        assert_eq!(turn.stop, Stop::ToolUse);
        assert_eq!(turn.calls[0].id, "call_1");
        assert_eq!(turn.calls[0].input, Ok(json!({ "url": "https://a.com" })));
        assert_eq!(turn.raw[0]["encrypted_content"], "enc");
        // Replayed without ids, in order, followed by the result.
        let history = vec![
            Item::User("go".into()),
            Item::Assistant(turn.raw.clone()),
            Item::ToolResults(vec![ToolResult::text("call_1", "opened")]),
        ];
        let body = body("gpt-6.2-sol", "sys", &[], &history);
        let input = body["input"].as_array().unwrap();
        assert_eq!(input.len(), 4);
        assert!(input[1].get("id").is_none());
        assert_eq!(input[1]["encrypted_content"], "enc");
        assert_eq!(input[3], json!({ "type": "function_call_output", "call_id": "call_1", "output": "opened" }));
        assert_eq!(body["store"], false);
        assert_eq!(body["tools"][0]["type"], "namespace");
        assert!(body.get("previous_response_id").is_none());
    }

    #[test]
    fn tools_go_in_an_allowed_namespace() {
        // "browser" is reserved on the ChatGPT plan: "Function 'browser.get_browser_state' is not
        // allowed in reserved namespace 'browser'".
        assert_ne!(NAMESPACE, "browser");
        let b = body("m", "s", &[tool("t", "d", json!({}))], &[]);
        assert_eq!(b["tools"][0]["name"], NAMESPACE);
        assert_eq!(b["include"], json!(["reasoning.encrypted_content"]));
    }

    #[test]
    fn usage_limit_midstream_and_before() {
        let stream = r#"data: {"type":"response.created","response":{"model":"m"}}

data: {"type":"response.output_text.delta","output_index":0,"delta":"Hel"}

data: {"type":"response.failed","response":{"error":{"code":"subscription_sharing_usage_limit_exceeded","message":"limit"}}}
"#;
        assert_eq!(run(stream), Err(ProviderError::UsageLimit));
        let e = http_error(429, r#"{"error":{"code":"subscription_sharing_usage_limit_exceeded","message":"x"}}"#);
        assert_eq!(e, ProviderError::UsageLimit);
        assert!(matches!(http_error(401, r#"{"detail":"no"}"#), ProviderError::Auth(m) if m == "no"));
        assert!(matches!(http_error(503, r#"{"detail":"later"}"#), ProviderError::Busy(_)));
        assert!(matches!(http_error(408, ""), ProviderError::Busy(_)));
        assert!(matches!(http_error(429, r#"{"error":{"type":"insufficient_quota"}}"#), ProviderError::NotAllowed(_)));
        assert!(matches!(run(r#"data: {"type":"error","error":{"type":"server_error"}}"#), Err(ProviderError::Busy(_))));
        assert!(matches!(run(r#"data: {"type":"error","code":"context_length_exceeded"}"#), Err(ProviderError::BadRequest(_))));
        assert!(
            matches!(http_error(400, r#"{"error":{"code":"subscription_sharing_unsupported_capability","message":"no","param":"tools"}}"#), ProviderError::BadRequest(m) if m.contains("tools"))
        );
    }

    #[test]
    fn text_answer_and_cut_off() {
        let done = r#"data: {"type":"response.completed","response":{"model":"m","output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Hi."}]}]}}
"#;
        let turn = run(done).unwrap();
        assert_eq!((turn.text.as_str(), turn.stop), ("Hi.", Stop::Done));
        assert!(matches!(run("data: {\"type\":\"response.created\",\"response\":{}}\n"), Err(ProviderError::Network(_))));
        let long = r#"data: {"type":"response.incomplete","response":{"incomplete_details":{"reason":"max_output_tokens"},"output":[]}}
"#;
        assert_eq!(run(long).unwrap().stop, Stop::MaxTokens);
    }

    #[test]
    fn long_conversations_go_trimmed_with_reasoning_and_calls_intact() {
        let mut history = vec![Item::User("Label my emails.".into())];
        for i in 0..12 {
            history.push(Item::Assistant(json!([
                { "type": "reasoning", "id": format!("rs_{i}"), "summary": [], "encrypted_content": format!("enc{i}") },
                { "type": "function_call", "id": format!("fc_{i}"), "call_id": format!("call_{i}"), "name": "read_page", "arguments": "{}" },
            ])));
            history.push(Item::ToolResults(vec![ToolResult::text(&format!("call_{i}"), crate::agent::page_block("https://mail.example/", "Inbox", &"x".repeat(40_000)))]));
        }
        let b = body("m", "s", &[], &history);
        let input = b["input"].as_array().unwrap();
        assert_eq!(input.len(), 1 + 12 * 3, "every item still goes");
        let outputs: Vec<&Value> = input.iter().filter(|i| i["type"] == "function_call_output").collect();
        assert_eq!(outputs[0]["call_id"], "call_0");
        assert!(outputs[0]["output"].as_str().unwrap().starts_with("[Read of “Inbox”"));
        assert!(outputs[11]["output"].as_str().unwrap().contains(&"x".repeat(40_000)), "the last read stays");
        for (i, r) in input.iter().filter(|i| i["type"] == "reasoning").enumerate() {
            assert_eq!(r["encrypted_content"], format!("enc{i}"));
        }
        assert_eq!(input.iter().filter(|i| i["type"] == "function_call").count(), 12);
    }

    #[test]
    fn a_plain_request_has_no_tools() {
        let b = plain_body("m", "sys", "hi", None);
        assert!(b.get("tools").is_none());
        assert_eq!((b["store"].as_bool(), b["stream"].as_bool()), (Some(false), Some(true)));
        assert_eq!(b["input"][0]["content"][0]["text"], "hi");
        assert!(b.get("text").is_none());
        // With a schema, the answer is held to it.
        let schema = json!({ "type": "object", "properties": {}, "required": [], "additionalProperties": false });
        let b = plain_body("m", "sys", "hi", Some(("changes", schema.clone())));
        assert_eq!(b["text"]["format"], json!({ "type": "json_schema", "name": "changes", "strict": true, "schema": schema }));
    }

    #[test]
    fn models_listed_for_the_account() {
        let body = r#"{"models":[{"slug":"a","display_name":"A","visibility":"list"},{"slug":"b","display_name":"B","visibility":"hide"},{"slug":"c","display_name":"C","visibility":"list"}]}"#;
        assert_eq!(parse_models(body), vec![("a".to_string(), "A".to_string()), ("c".to_string(), "C".to_string())]);
    }
}
