//! Local measurements for one task run. Only counts and durations are retained.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

#[derive(Default)]
pub(super) struct RunMetrics {
    turns: u64,
    context_tokens: u64,
    peak_context_tokens: u64,
    provider_wait: Duration,
    tool_time: Duration,
    provider_started: Option<Instant>,
    tool_started: Option<Instant>,
}

impl RunMetrics {
    pub(super) fn request(&mut self, body: &Value, now: Instant) {
        let tokens = estimated_context_tokens(body);
        self.turns += 1;
        self.context_tokens += tokens;
        self.peak_context_tokens = self.peak_context_tokens.max(tokens);
        self.provider_done(now);
        self.provider_started = Some(now);
    }

    pub(super) fn provider_done(&mut self, now: Instant) {
        if let Some(start) = self.provider_started.take() {
            self.provider_wait += now.saturating_duration_since(start);
        }
    }

    pub(super) fn tool_start(&mut self, now: Instant) {
        self.tool_started.get_or_insert(now);
    }

    pub(super) fn tool_done(&mut self, now: Instant) {
        if let Some(start) = self.tool_started.take() {
            self.tool_time += now.saturating_duration_since(start);
        }
    }

    pub(super) fn end(&mut self, now: Instant) {
        self.provider_done(now);
        self.tool_done(now);
    }

    pub(super) fn local_json(&self, now: Instant) -> Value {
        let elapsed = |total: Duration, since: Option<Instant>| {
            (total + since.map_or(Duration::ZERO, |start| now.saturating_duration_since(start))).as_millis()
        };
        json!({
            "modelTurns": self.turns,
            "estimatedContextTokens": self.context_tokens,
            "peakEstimatedContextTokens": self.peak_context_tokens,
            "providerWaitMs": elapsed(self.provider_wait, self.provider_started),
            "toolExecutionMs": elapsed(self.tool_time, self.tool_started),
        })
    }
}

/// Estimate context from the final request, including its instructions and tool schemas.
/// Images use a fixed window-sized token estimate, independent of their base64 encoding.
fn estimated_context_tokens(body: &Value) -> u64 {
    fn size(value: &Value) -> u64 {
        match value {
            Value::Object(obj) if matches!(obj.get("type").and_then(Value::as_str), Some("input_image" | "image")) => 1_600 * 4,
            Value::Object(obj) => 2 + obj.iter().map(|(k, v)| k.len() as u64 + 4 + size(v)).sum::<u64>(),
            Value::Array(items) => 2 + items.iter().map(|v| 1 + size(v)).sum::<u64>(),
            Value::String(s) => 2 + s.len() as u64,
            _ => value.to_string().len() as u64,
        }
    }
    ["input", "messages", "system", "instructions", "tools"].iter().filter_map(|key| body.get(*key)).map(size).sum::<u64>().div_ceil(4)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measures_transmitted_context_and_only_active_time() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let request = json!({ "input": [{ "type": "input_image", "image_url": "x".repeat(40_000) }], "instructions": "context" });
        let small = json!({ "messages": [{ "role": "user", "content": "short" }], "tools": [] });
        let tokens = estimated_context_tokens(&request);
        assert!((1_600..1_620).contains(&tokens));
        let mut m = RunMetrics::default();
        m.request(&request, at(0));
        m.provider_done(at(150));
        m.tool_start(at(160));
        m.tool_done(at(170)); // Waiting for the user.
        m.tool_start(at(700));
        m.tool_done(at(725));
        m.request(&small, at(800));
        m.end(at(850)); // Cancelled before a provider response.
        assert_eq!(m.local_json(at(1000)), json!({
            "modelTurns": 2,
            "estimatedContextTokens": tokens + estimated_context_tokens(&small),
            "peakEstimatedContextTokens": tokens,
            "providerWaitMs": 200,
            "toolExecutionMs": 35,
        }));
    }
}
