//! Network work runs on its own threads and reports back through `post` (which queues a
//! `WorkerEvent` for the UI thread and wakes it). Each model request carries its run number;
//! the browser ignores anything from a run it has moved on from.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use super::{
    anthropic, creds,
    http::{self, Streamed},
    oauth::{self, RefreshError, Tokens},
    openai,
    sse::SseParser,
    types::{Live, Provider, ProviderError, Turn},
};

pub enum WorkerEvent {
    Live { run: u64, live: Live },
    Turn { run: u64, result: Result<Turn, ProviderError> },
    /// The ChatGPT tokens were refreshed: keep the new set.
    Tokens(Tokens),
    /// The ChatGPT sign-in ended for good: sign in again.
    SignedOut,
    /// A sign-in finished.
    SignIn(Result<Tokens, String>),
    /// The models this account may use.
    Models { provider: Provider, models: Vec<(String, String)> },
    /// What a task left worth remembering (`spawn_memory`), for that request's number.
    Memory { run: u64, result: Result<Turn, ProviderError> },
    /// A connected server listed its tools, answered a call, or needs or finished a sign-in.
    Mcp(super::mcp::manager::Event),
    /// The user clicked a task's system notification (spec 08), from the platform's thread.
    NotificationClicked(u64),
    /// Windows Hello or Touch ID answered (15), for that request's number.
    Verified { req: u64, result: super::vault::verify::Verified },
    /// An app on this computer said something over the local channel (spec 21).
    Outside(crate::outside::server::Event),
}

pub type Post = fn(WorkerEvent);

pub enum Auth {
    Key(String),
    ChatGpt(Tokens),
}

pub struct Job {
    pub run: u64,
    pub provider: Provider,
    pub model: String,
    pub body: String,
    pub auth: Auth,
    pub cancel: Arc<AtomicBool>,
}

pub fn spawn(job: Job, post: Post) {
    std::thread::spawn(move || {
        let run = job.run;
        let result = request(job, post);
        post(WorkerEvent::Turn { run, result });
    });
}

/// The request after a task that picks up what's worth remembering (spec 17).
pub fn spawn_memory(job: Job, post: Post) {
    std::thread::spawn(move || {
        let run = job.run;
        let result = request(job, post);
        post(WorkerEvent::Memory { run, result });
    });
}

pub(super) fn request(job: Job, post: Post) -> Result<Turn, ProviderError> {
    let mut tokens = match &job.auth {
        Auth::ChatGpt(t) => Some(t.clone()),
        Auth::Key(_) => None,
    };
    if let Some(t) = tokens.as_mut().filter(|t| t.needs_refresh()) {
        *t = refresh(t, post)?;
    }
    let mut retried = false;
    loop {
        let (url, headers) = match (&job.auth, &tokens) {
            (Auth::Key(key), _) if job.provider == Provider::Anthropic => (anthropic::URL, anthropic::headers(key, &job.model, &job.body)),
            (Auth::Key(key), _) => (openai::URL, openai::headers(key)),
            (Auth::ChatGpt(_), Some(t)) => (openai::URL, openai::headers(&t.access)),
            (Auth::ChatGpt(_), None) => unreachable!("tokens are set for ChatGPT"),
        };
        #[cfg(all(test, windows))]
        let fixture_url = crate::native_agent_test::provider_url(job.provider);
        #[cfg(all(test, windows))]
        let url = fixture_url.as_deref().unwrap_or(url);
        match stream(&job, url, &headers, post)? {
            Ok(turn) => return Ok(turn),
            Err((status, body)) => {
                // An access token can be revoked before it expires: refresh once and retry.
                if status == 401 && !retried && let Some(t) = tokens.as_mut() {
                    retried = true;
                    *t = refresh(t, post)?;
                    continue;
                }
                return Err(if job.provider == Provider::Anthropic {
                    anthropic::http_error(status, &body)
                } else {
                    openai::http_error(status, &body)
                });
            }
        }
    }
}

/// Refresh tokens work once: a second refresh with the same one is "refresh_token_reused",
/// which ends the sign-in. So refreshes of the ChatGPT account take turns, and each first
/// looks at the saved set: if another request (or another window) already refreshed, that
/// newer set is used instead (`oauth::refresh_shared`).
pub(super) fn refresh(t: &Tokens, post: Post) -> Result<Tokens, ProviderError> {
    let load = || creds::load(creds::CHATGPT).and_then(|s| Tokens::from_json(&s));
    // Saved here, before anything else can refresh with the old one (the browser saves it
    // again on `Tokens`, and logs if that fails).
    let save = |new: &Tokens| {
        let _ = creds::save(creds::CHATGPT, &new.to_json());
    };
    match oauth::refresh_shared(creds::CHATGPT, t, load, save, oauth::refresh) {
        Ok(new) => {
            post(WorkerEvent::Tokens(new.clone()));
            Ok(new)
        }
        Err(RefreshError::SignedOut) => {
            post(WorkerEvent::SignedOut);
            Err(ProviderError::Auth("Sign in with ChatGPT again.".into()))
        }
        // Network trouble never signs anyone out.
        Err(RefreshError::Failed(m)) => Err(ProviderError::Network(m)),
    }
}

/// One streamed request: the turn, or the error status and body.
#[allow(clippy::type_complexity)]
fn stream(job: &Job, url: &str, headers: &[(String, String)], post: Post) -> Result<Result<Turn, (u16, String)>, ProviderError> {
    let mut parser = SseParser::default();
    let mut anthropic = anthropic::Assembler::default();
    let mut openai = openai::Assembler::default();
    let is_anthropic = job.provider == Provider::Anthropic;
    let run = job.run;
    let outcome = http::stream(url, headers, &job.body, &job.cancel, |line| {
        let event = if line.is_empty() { parser.finish() } else { parser.line(line) };
        if let Some(ev) = event {
            let live = if is_anthropic { anthropic.event(&ev) } else { openai.event(&ev) };
            for l in live {
                post(WorkerEvent::Live { run, live: l });
            }
        }
        true
    })
    .map_err(ProviderError::Network)?;
    match outcome {
        Streamed::Cancelled => Err(ProviderError::Cancelled),
        Streamed::Status(status, body) => Ok(Err((status, body))),
        Streamed::Done if job.cancel.load(Ordering::Relaxed) => Err(ProviderError::Cancelled),
        Streamed::Done => {
            let turn = if is_anthropic { anthropic.finish() } else { openai.finish() }?;
            Ok(Ok(turn))
        }
    }
}

/// Start a ChatGPT sign-in: returns the page to open; the result comes as `WorkerEvent::SignIn`.
pub fn sign_in(client_id: Option<&str>, host_id: &str, cancel: Arc<AtomicBool>, post: Post) -> Result<String, String> {
    let pending = oauth::begin(client_id, host_id)?;
    let url = pending.url.clone();
    std::thread::spawn(move || {
        let result = pending.finish(&cancel);
        if !cancel.load(Ordering::Relaxed) {
            post(WorkerEvent::SignIn(result));
        }
    });
    Ok(url)
}

/// The models a ChatGPT account may use (refreshing its tokens first if they're due).
pub fn list_models(tokens: Tokens, post: Post) {
    std::thread::spawn(move || {
        let mut t = tokens;
        if t.needs_refresh() {
            match refresh(&t, post) {
                Ok(new) => t = new,
                Err(_) => return,
            }
        }
        if let Ok((200, body)) = http::get(openai::MODELS_URL, &openai::headers(&t.access)) {
            let models = openai::parse_models(&body);
            if !models.is_empty() {
                post(WorkerEvent::Models { provider: Provider::ChatGpt, models });
            }
        }
    });
}
