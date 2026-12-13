//! Network work runs on its own threads and reports back through `post` (which queues a
//! `WorkerEvent` for the UI thread and wakes it). Each model request carries its run number;
//! the browser ignores anything from a run it has moved on from.

use std::sync::{
    Arc, Mutex, mpsc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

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
    /// Refresh changed the saved ChatGPT sign-in. Reload its current state.
    ChatGptChanged,
    /// A sign-in finished.
    SignIn { cancel: Arc<AtomicBool>, result: Result<Tokens, String> },
    /// The models this account may use.
    ChatGptModels { access: String, models: Vec<(String, String)> },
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

/// Only active tasks wait out an outage. Quick actions, final summaries and memory
/// extraction have their own lifetimes. Retry the same model input, never the tool loop.
pub fn spawn_task(job: Job, post: Post) {
    std::thread::spawn(move || {
        let result = task_request(&job, post);
        post(WorkerEvent::Turn { run: job.run, result });
    });
}

fn retry_delay(failures: u32, retry_after: Option<Duration>) -> Duration {
    let seconds = (1_u64 << failures.min(5)).min(30);
    Duration::from_secs(seconds).max(retry_after.unwrap_or_default())
}

fn wait_for_retry(cancel: &AtomicBool, delay: Duration) -> Result<(), ProviderError> {
    let start = Instant::now();
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(ProviderError::Cancelled);
        }
        let remaining = delay.saturating_sub(start.elapsed());
        if remaining.is_zero() {
            return Ok(());
        }
        std::thread::sleep(remaining.min(http::STOP_POLL));
    }
}

fn task_request(job: &Job, post: Post) -> Result<Turn, ProviderError> {
    let mut failures = 0_u32;
    loop {
        let mut retry_after = None;
        let status = match request_once(job, post, &mut retry_after) {
            Err(ProviderError::Network(_)) => "Reconnecting…",
            Err(ProviderError::Busy(_)) => "Service busy. Retrying…",
            result => return result,
        };
        post(WorkerEvent::Live { run: job.run, live: Live::Restart(status) });
        wait_for_retry(&job.cancel, retry_delay(failures, retry_after))?;
        failures = failures.saturating_add(1);
        post(WorkerEvent::Live { run: job.run, live: Live::Restart("") });
    }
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
    request_once(&job, post, &mut None)
}

fn request_once(job: &Job, post: Post, retry_after: &mut Option<Duration>) -> Result<Turn, ProviderError> {
    if job.cancel.load(Ordering::Relaxed) {
        return Err(ProviderError::Cancelled);
    }
    if let Auth::ChatGpt(t) = &job.auth && t.needs_refresh() {
        refresh_for_request(t, &job.cancel, post)?;
    }
    let mut retried = false;
    loop {
        let tokens = if matches!(&job.auth, Auth::ChatGpt(_)) {
            Some(chatgpt_tokens().ok_or_else(chatgpt_signed_out)?)
        } else {
            None
        };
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
        match stream(job, url, &headers, post, retry_after) {
            // An access token can be revoked before it expires: refresh once and retry.
            Err(ProviderError::Auth(_)) if !retried && let Some(t) = tokens.as_ref() => {
                retried = true;
                refresh_for_request(t, &job.cancel, post)?;
            }
            result => return result,
        }
    }
}

// Credential Manager may store tokens in several pieces. Serialize reads, saves and deletes
// in this process, and keep the lock free while waiting for an OAuth response.
static CHATGPT_STORE: Mutex<()> = Mutex::new(());

fn load_chatgpt() -> Option<Tokens> {
    creds::load(creds::CHATGPT).and_then(|s| Tokens::from_json(&s))
}

pub fn chatgpt_tokens() -> Option<Tokens> {
    let _store = CHATGPT_STORE.lock().unwrap();
    load_chatgpt()
}

pub fn save_chatgpt(tokens: &Tokens) -> Result<(), String> {
    let _store = CHATGPT_STORE.lock().unwrap();
    creds::save(creds::CHATGPT, &tokens.to_json())
}

pub fn forget_chatgpt() {
    let _store = CHATGPT_STORE.lock().unwrap();
    creds::delete(creds::CHATGPT);
}

fn chatgpt_signed_out() -> ProviderError {
    ProviderError::Auth("Sign in with ChatGPT again.".into())
}

fn refresh_for_request(t: &Tokens, cancel: &Arc<AtomicBool>, post: Post) -> Result<(), ProviderError> {
    let (finished, wait) = mpsc::sync_channel(1);
    let tokens = t.clone();
    let flag = cancel.clone();
    std::thread::spawn(move || {
        // A refresh token can be consumed by the server. Record its replacement even when
        // the model request that was waiting for it is stopped.
        let _ = finished.send(refresh_if(&tokens, post, || flag.load(Ordering::Relaxed)).map(drop));
    });
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(ProviderError::Cancelled);
        }
        match wait.recv_timeout(http::STOP_POLL) {
            Ok(result) => return result,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err(ProviderError::Network("The ChatGPT refresh worker stopped.".into())),
        }
    }
}

#[cfg(test)]
pub(super) fn refresh(t: &Tokens, post: Post) -> Result<Tokens, ProviderError> {
    refresh_if(t, post, || false)
}

/// Refresh tokens can only be used once. Requests take turns and reuse a newer saved set.
/// Forget or a new sign-in may change the credentials while the refresh is on the network.
fn refresh_if(t: &Tokens, post: Post, cancelled: impl Fn() -> bool) -> Result<Tokens, ProviderError> {
    let lock = oauth::refresh_lock(creds::CHATGPT);
    let _turn = lock.lock().unwrap();
    if cancelled() {
        return Err(ProviderError::Cancelled);
    }
    let saved = chatgpt_tokens().ok_or_else(chatgpt_signed_out)?;
    if &saved != t && !saved.needs_refresh() {
        return Ok(saved);
    }
    let result = oauth::refresh(&saved);
    let store = CHATGPT_STORE.lock().unwrap();
    if load_chatgpt().as_ref() != Some(&saved) {
        return Err(chatgpt_signed_out());
    }
    match result {
        Ok(new) => {
            let saved = creds::save(creds::CHATGPT, &new.to_json());
            drop(store);
            post(WorkerEvent::ChatGptChanged);
            saved.map_err(ProviderError::Auth)?;
            Ok(new)
        }
        Err(RefreshError::SignedOut) => {
            creds::delete(creds::CHATGPT);
            drop(store);
            post(WorkerEvent::ChatGptChanged);
            Err(chatgpt_signed_out())
        }
        // Network trouble never signs anyone out.
        Err(RefreshError::Failed(m)) => Err(ProviderError::Network(m)),
    }
}

fn transport_error(e: ureq::Error) -> ProviderError {
    match e {
        ureq::Error::Io(_)
        | ureq::Error::Timeout(_)
        | ureq::Error::HostNotFound
        | ureq::Error::ConnectionFailed
        | ureq::Error::ConnectProxyFailed(_)
        | ureq::Error::Protocol(_)
        | ureq::Error::NativeTls(_) => ProviderError::Network(e.to_string()),
        _ => ProviderError::BadRequest(e.to_string()),
    }
}

/// Every attempt gets fresh assemblers. Only a finished turn can dispatch tools.
fn stream(job: &Job, url: &str, headers: &[(String, String)], post: Post, retry_after: &mut Option<Duration>) -> Result<Turn, ProviderError> {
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
        if is_anthropic { !anthropic.terminal() } else { !openai.terminal() }
    })
    .map_err(transport_error)?;
    match outcome {
        Streamed::Cancelled => Err(ProviderError::Cancelled),
        Streamed::Status { status, body, retry_after: delay } => {
            *retry_after = delay;
            Err(if is_anthropic { anthropic::http_error(status, &body) } else { openai::http_error(status, &body) })
        }
        Streamed::Done if job.cancel.load(Ordering::Relaxed) => Err(ProviderError::Cancelled),
        Streamed::Done if is_anthropic => anthropic.finish(),
        Streamed::Done => openai.finish(),
    }
}

/// Start a ChatGPT sign-in: returns the page to open; the result comes as `WorkerEvent::SignIn`.
pub fn sign_in(client_id: Option<&str>, host_id: &str, cancel: Arc<AtomicBool>, post: Post) -> Result<String, String> {
    let pending = oauth::begin(client_id, host_id)?;
    let url = pending.url.clone();
    std::thread::spawn(move || {
        let result = pending.finish(&cancel);
        if !cancel.load(Ordering::Relaxed) {
            post(WorkerEvent::SignIn { cancel, result });
        }
    });
    Ok(url)
}

/// The models a ChatGPT account may use (refreshing its tokens first if they're due).
pub fn list_models(tokens: Tokens, post: Post) {
    std::thread::spawn(move || {
        let mut t = tokens;
        if t.needs_refresh() {
            match refresh_if(&t, post, || false) {
                Ok(new) => t = new,
                Err(_) => return,
            }
        }
        if let Ok((200, body)) = http::get(openai::MODELS_URL, &openai::headers(&t.access)) {
            let models = openai::parse_models(&body);
            if !models.is_empty() {
                post(WorkerEvent::ChatGptModels { access: t.access, models });
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_is_capped_unless_the_provider_requests_more_time() {
        assert_eq!([0, 1, 2, 3, 4, 5, u32::MAX].map(|n| retry_delay(n, None).as_secs()), [1, 2, 4, 8, 16, 30, 30]);
        assert_eq!(retry_delay(2, Some(Duration::ZERO)).as_secs(), 4);
        assert_eq!(retry_delay(0, Some(Duration::from_secs(60))).as_secs(), 60);
    }

    #[test]
    fn stop_interrupts_backoff() {
        let flag = Arc::new(AtomicBool::new(false));
        let cancel = flag.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(wait_for_retry(&cancel, Duration::from_secs(60)));
        });
        std::thread::sleep(http::STOP_POLL);
        flag.store(true, Ordering::Relaxed);
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)), Ok(Err(ProviderError::Cancelled)));
    }
}
