//! The conversation, independent of the provider that runs it. A conversation stays with one
//! provider (switching starts a new one), so each assistant turn keeps that provider's own
//! content as it came (`raw`), to send back unchanged: Anthropic's content blocks with their
//! thinking signatures, OpenAI's output items with their encrypted reasoning.

use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provider {
    /// The Messages API with the user's own key.
    Anthropic,
    /// The Responses API with the user's own key.
    OpenAi,
    /// The Responses API on the user's ChatGPT plan (Sign in with ChatGPT).
    ChatGpt,
}

impl Provider {
    pub fn name(self) -> &'static str {
        match self {
            Provider::Anthropic => "anthropic",
            Provider::OpenAi => "openai",
            Provider::ChatGpt => "chatgpt",
        }
    }

    pub fn from_name(s: &str) -> Option<Provider> {
        match s {
            "anthropic" => Some(Provider::Anthropic),
            "openai" => Some(Provider::OpenAi),
            "chatgpt" => Some(Provider::ChatGpt),
            _ => None,
        }
    }

    /// Who receives what the agent reads (named the first time page text goes out).
    pub fn company(self) -> &'static str {
        match self {
            Provider::Anthropic => "Anthropic",
            Provider::OpenAi | Provider::ChatGpt => "OpenAI",
        }
    }
}

/// One entry of the conversation.
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    /// What the user typed, with the browser context it was sent in.
    User(String),
    /// A model turn exactly as the provider sent it.
    Assistant(Value),
    /// The results of the tool calls in the assistant turn before it, one per call.
    ToolResults(Vec<ToolResult>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolResult {
    pub call_id: String,
    pub output: ToolOutput,
    pub is_error: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ToolOutput {
    Text(String),
    /// A screenshot, base64, with its type (`image/jpeg`) and a line of text about it.
    Image { base64: String, media_type: &'static str, note: String },
}

impl ToolResult {
    #[cfg(test)]
    pub fn text(call_id: &str, text: impl Into<String>) -> ToolResult {
        ToolResult { call_id: call_id.into(), output: ToolOutput::Text(text.into()), is_error: false }
    }

    pub fn error(call_id: &str, text: impl Into<String>) -> ToolResult {
        ToolResult { call_id: call_id.into(), output: ToolOutput::Text(text.into()), is_error: true }
    }
}

/// A tool call from the model. `input` is the parsed arguments, or the raw text if it wasn't
/// valid JSON (eager input streaming leaves validation to us).
#[derive(Clone, Debug, PartialEq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub input: Result<Value, String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Stop {
    /// Finished its answer.
    Done,
    /// Wants its tool calls run.
    ToolUse,
    /// Ran out of output tokens (tool input may be cut off).
    MaxTokens,
    /// Declined, with the category if given.
    Refusal(Option<String>),
    /// The provider paused a long turn; send the conversation back to continue.
    Paused,
    Other(String),
}

/// The terminal outcome shared by interactive tasks, unattended runs, and local callers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RunOutcome {
    Completed,
    Partial,
    Stopped,
    Failed,
}

impl RunOutcome {
    pub fn name(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Partial => "partial",
            Self::Stopped => "stopped",
            Self::Failed => "failed",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "completed" | "done" => Some(Self::Completed),
            "partial" => Some(Self::Partial),
            "stopped" => Some(Self::Stopped),
            "failed" => Some(Self::Failed),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Completed => "Completed",
            Self::Partial => "Partially completed",
            Self::Stopped => "Stopped",
            Self::Failed => "Failed",
        }
    }
}

/// One finished model turn.
#[derive(Clone, Debug, PartialEq)]
pub struct Turn {
    /// The provider's own content, to send back as is.
    pub raw: Value,
    /// The text shown to the user.
    pub text: String,
    pub calls: Vec<ToolCall>,
    pub stop: Stop,
    /// The model that answered (a fallback model, after a refusal).
    pub model: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ProviderError {
    /// The key or sign-in isn't accepted.
    Auth(String),
    /// The ChatGPT plan's usage limit; no reset time is given.
    UsageLimit,
    /// Not allowed for this account (plan usage not available, region...).
    NotAllowed(String),
    /// Too many requests or overloaded; worth trying again shortly.
    Busy(String),
    /// The request itself was refused (a bug on our side, or an unsupported setting).
    BadRequest(String),
    /// The network or the server failed.
    Network(String),
    Cancelled,
}

impl ProviderError {
    /// What the panel says.
    pub fn message(&self) -> String {
        match self {
            ProviderError::Auth(m) => format!("The sign-in or key wasn't accepted. {m}"),
            ProviderError::UsageLimit => "ChatGPT plan limit reached.".into(),
            ProviderError::NotAllowed(m) => format!("This account can't be used for this. {m}"),
            ProviderError::Busy(m) => format!("The service is busy. Try again in a moment. {m}"),
            ProviderError::BadRequest(m) => format!("The request was refused. {m}"),
            ProviderError::Network(m) => format!("Couldn't reach the service. {m}"),
            ProviderError::Cancelled => "Stopped.".into(),
        }
    }
}

/// Live progress while a turn streams in, for the panel.
#[derive(Clone, Debug, PartialEq)]
pub enum Live {
    /// Discard the interrupted draft and show the connection status until retry.
    Restart(&'static str),
    /// More visible text of the answer.
    Text(String),
    /// A short note on what it's doing (a progress update between tool calls).
    Note(String),
    /// It has started writing a call to this tool.
    Tool(String),
}

/// Parsed JSON, or the text that didn't parse.
pub fn parse_input(raw: &str) -> Result<Value, String> {
    if raw.trim().is_empty() {
        return Ok(Value::Object(Default::default()));
    }
    serde_json::from_str::<Value>(raw).map_err(|_| raw.to_string())
}
