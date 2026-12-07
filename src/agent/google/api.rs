//! Google's REST APIs: requests with the account's token (renewed once if Google turns it
//! down), Gmail's per-user quota as a token bucket, retries with backoff when Google says
//! "too many requests", and Gmail's HTTP batch (`multipart/mixed`, many requests in one).
//! Runs on worker threads only.

use std::{
    io::Read,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use serde_json::Value;

/// One request may take this long.
const TIMEOUT: Duration = Duration::from_secs(60);
/// A response is read up to this much.
const MAX_BODY: u64 = 32 << 20;
/// Gmail lets one user spend 6,000 quota units a minute (Gmail's usage limits page).
const QUOTA_PER_MINUTE: f64 = 6000.0;
/// Tries for a request Google turns down as too many.
const TRIES: u32 = 6;
const MAX_BACKOFF: Duration = Duration::from_secs(32);
/// Google allows 100 requests in a batch and recommends no more than 50.
pub const BATCH_MAX: usize = 50;

/// Gmail's quota, spent before each request: when it runs out, requests wait for it to fill.
#[derive(Debug)]
pub struct Bucket {
    units: f64,
    at: Option<Instant>,
}

impl Default for Bucket {
    fn default() -> Self {
        Bucket { units: QUOTA_PER_MINUTE, at: None }
    }
}

impl Bucket {
    /// Spend `units` at `now`; returns how long to wait before sending.
    pub fn take(&mut self, units: f64, now: Instant) -> Duration {
        let per_sec = QUOTA_PER_MINUTE / 60.0;
        if let Some(at) = self.at {
            self.units = (self.units + now.saturating_duration_since(at).as_secs_f64() * per_sec).min(QUOTA_PER_MINUTE);
        }
        self.at = Some(now);
        self.units -= units;
        if self.units >= 0.0 { Duration::ZERO } else { Duration::from_secs_f64(-self.units / per_sec) }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ApiError {
    /// The sign-in no longer works: connect again.
    SignedOut,
    /// The user didn't grant what this needs.
    Scope,
    /// Still "too many requests" after waiting and trying again.
    RateLimited,
    NotFound,
    Status(u16, String),
    Net(String),
    Cancelled,
}

impl ApiError {
    /// For the model.
    pub fn message(&self) -> String {
        match self {
            ApiError::SignedOut => "Google signed this browser out. Tell the user to connect Google again (Tools and connections).".into(),
            ApiError::Scope => "The user didn't let this browser do that when they connected Google. Tell them to connect again and allow it.".into(),
            ApiError::RateLimited => "Google says there were too many requests. Wait a minute before trying again.".into(),
            ApiError::NotFound => "Google found nothing with that id.".into(),
            ApiError::Status(s, m) if m.is_empty() => format!("Google answered {s}."),
            ApiError::Status(s, m) => format!("Google answered {s}: {m}"),
            ApiError::Net(m) => format!("Couldn't reach Google: {m}"),
            ApiError::Cancelled => "Stopped.".into(),
        }
    }
}

/// Google's error reasons, from a JSON error body.
fn reasons(body: &str) -> (Vec<String>, String, String) {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let e = &v["error"];
    let mut reasons: Vec<String> = e["errors"].as_array().into_iter().flatten().filter_map(|x| x["reason"].as_str().map(str::to_string)).collect();
    reasons.extend(e["details"].as_array().into_iter().flatten().filter_map(|x| x["reason"].as_str().map(str::to_string)));
    (reasons, e["status"].as_str().unwrap_or_default().to_string(), e["message"].as_str().unwrap_or_default().to_string())
}

/// Too many requests: 429, or 403 with a rate-limit reason. Nothing was done; try later.
pub fn rate_limited(status: u16, body: &str) -> bool {
    status == 429
        || (status == 403 && {
            let (reasons, state, _) = reasons(body);
            state == "RESOURCE_EXHAUSTED"
                || reasons.iter().any(|r| matches!(r.as_str(), "rateLimitExceeded" | "userRateLimitExceeded" | "RATE_LIMIT_EXCEEDED"))
        })
}

/// What a failed response means.
pub fn error_of(status: u16, body: &str) -> ApiError {
    let (reasons, state, message) = reasons(body);
    match status {
        401 => ApiError::SignedOut,
        404 => ApiError::NotFound,
        _ if rate_limited(status, body) => ApiError::RateLimited,
        403 if reasons.iter().any(|r| r == "insufficientPermissions" || r == "ACCESS_TOKEN_SCOPE_INSUFFICIENT")
            || message.contains("insufficient authentication scopes") =>
        {
            ApiError::Scope
        }
        _ => ApiError::Status(status, if message.is_empty() { state } else { message }.chars().take(300).collect()),
    }
}

/// How long to wait before try `n` (0 = the first retry): Google's `Retry-After` if it gave
/// one, else 2^n times `base` plus up to `base` at random, at most 32 s.
pub fn backoff(n: u32, base: Duration, retry_after: Option<Duration>) -> Duration {
    let jitter = base.mul_f64(f64::from(random_byte()) / 255.0);
    retry_after.unwrap_or_else(|| base.saturating_mul(1 << n.min(10)) + jitter).min(MAX_BACKOFF)
}

fn random_byte() -> u8 {
    let mut b = [0u8; 1];
    let _ = getrandom::fill(&mut b);
    b[0]
}

/// A response.
#[derive(Debug)]
pub struct Reply {
    pub status: u16,
    pub content_type: String,
    pub retry_after: Option<Duration>,
    pub body: String,
}

/// Where the APIs are and who's asking. The token comes from `token` (the saved one, or a
/// renewed one when `renew` is true).
pub struct Api {
    /// `https://gmail.googleapis.com` (a fake server's address in tests).
    pub gmail: String,
    /// `https://www.googleapis.com/calendar/v3`.
    pub calendar: String,
    token: Box<dyn Fn(bool) -> Result<String, ApiError> + Send + Sync>,
    current: Mutex<Option<String>>,
    bucket: Arc<Mutex<Bucket>>,
    /// The first retry's wait (shorter in tests).
    pub backoff: Duration,
    cancel: Option<Arc<AtomicBool>>,
}

impl Api {
    pub fn new(
        gmail: &str,
        calendar: &str,
        token: impl Fn(bool) -> Result<String, ApiError> + Send + Sync + 'static,
        bucket: Arc<Mutex<Bucket>>,
        cancel: Option<Arc<AtomicBool>>,
    ) -> Api {
        Api {
            gmail: gmail.trim_end_matches('/').into(),
            calendar: calendar.trim_end_matches('/').into(),
            token: Box::new(token),
            current: Mutex::new(None),
            bucket,
            backoff: Duration::from_secs(1),
            cancel,
        }
    }

    fn cancelled(&self) -> bool {
        self.cancel.as_ref().is_some_and(|c| c.load(Ordering::Relaxed))
    }

    /// Wait, stopping early if the run is stopped.
    fn sleep(&self, d: Duration) -> Result<(), ApiError> {
        let until = Instant::now() + d;
        while Instant::now() < until {
            if self.cancelled() {
                return Err(ApiError::Cancelled);
            }
            std::thread::sleep((until - Instant::now()).min(Duration::from_millis(50)));
        }
        if self.cancelled() { Err(ApiError::Cancelled) } else { Ok(()) }
    }

    fn token(&self, renew: bool) -> Result<String, ApiError> {
        let mut current = self.current.lock().unwrap_or_else(|e| e.into_inner());
        if renew || current.is_none() {
            *current = Some((self.token)(renew)?);
        }
        Ok(current.clone().unwrap_or_default())
    }

    /// One exchange, as it comes.
    fn once(&self, method: &str, url: &str, body: Option<(&str, &[u8])>) -> Result<Reply, ApiError> {
        let token = self.token(false)?;
        let auth = format!("Bearer {token}");
        let agent = crate::agent::http::agent();
        let result = match (method, body) {
            ("GET", _) => agent.get(url).config().timeout_global(Some(TIMEOUT)).build().header("authorization", &auth).call(),
            ("DELETE", _) => agent.delete(url).config().timeout_global(Some(TIMEOUT)).build().header("authorization", &auth).call(),
            (m, body) => {
                let req = match m {
                    "PATCH" => agent.patch(url),
                    "PUT" => agent.put(url),
                    _ => agent.post(url),
                };
                let req = req.config().timeout_global(Some(TIMEOUT)).build().header("authorization", &auth);
                match body {
                    Some((ctype, bytes)) => req.header("content-type", ctype).send(bytes),
                    None => req.send_empty(),
                }
            }
        };
        let resp = result.map_err(|e| ApiError::Net(e.to_string()))?;
        let header = |k: &str| resp.headers().get(k).and_then(|v| v.to_str().ok()).map(str::to_string);
        let status = resp.status().as_u16();
        let content_type = header("content-type").unwrap_or_default();
        let retry_after = header("retry-after").and_then(|s| s.trim().parse::<u64>().ok()).map(Duration::from_secs);
        let mut text = String::new();
        resp.into_body().as_reader().take(MAX_BODY).read_to_string(&mut text).map_err(|e| ApiError::Net(e.to_string()))?;
        Ok(Reply { status, content_type, retry_after, body: text })
    }

    /// An exchange that spends `units` of Gmail's quota first (0: not Gmail), renews a token
    /// Google turned down once, and tries again while Google says too many requests.
    pub fn exchange(&self, method: &str, url: &str, body: Option<(&str, &[u8])>, units: f64) -> Result<Reply, ApiError> {
        let mut renewed = false;
        let mut n = 0;
        loop {
            if units > 0.0 {
                let wait = self.bucket.lock().unwrap_or_else(|e| e.into_inner()).take(units, Instant::now());
                self.sleep(wait)?;
            }
            if self.cancelled() {
                return Err(ApiError::Cancelled);
            }
            let reply = self.once(method, url, body)?;
            if reply.status == 401 && !renewed {
                renewed = true;
                self.token(true)?;
                continue;
            }
            if rate_limited(reply.status, &reply.body) && n + 1 < TRIES {
                self.sleep(backoff(n, self.backoff, reply.retry_after))?;
                n += 1;
                continue;
            }
            return Ok(reply);
        }
    }

    /// A JSON request; a JSON answer (Null for an empty one).
    pub fn json(&self, method: &str, url: &str, body: Option<&Value>, units: f64) -> Result<Value, ApiError> {
        let bytes = body.map(|b| b.to_string().into_bytes());
        let reply = self.exchange(method, url, bytes.as_deref().map(|b| ("application/json", b)), units)?;
        if !(200..300).contains(&reply.status) {
            return Err(error_of(reply.status, &reply.body));
        }
        if reply.body.trim().is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_str(&reply.body).map_err(|_| ApiError::Status(reply.status, "an answer that isn't JSON".into()))
    }

    /// Gmail GETs (paths like `/gmail/v1/users/me/messages/ID?format=metadata`) in batches,
    /// `units` each. Each answer in order: its JSON, or why it failed. Requests Google turned
    /// down as too many go again in the next round, after a wait.
    pub fn batch_get(&self, paths: &[String], units: f64) -> Result<Vec<Result<Value, ApiError>>, ApiError> {
        let mut out: Vec<Option<Result<Value, ApiError>>> = vec![None; paths.len()];
        let mut todo: Vec<usize> = (0..paths.len()).collect();
        let mut round = 0;
        while !todo.is_empty() {
            let mut again = Vec::new();
            for chunk in todo.chunks(BATCH_MAX) {
                let boundary = format!("batch_{}", crate::agent::oauth::random_token(12));
                let body = batch_body(&boundary, chunk.iter().map(|&i| (i, paths[i].as_str())));
                let ctype = format!("multipart/mixed; boundary={boundary}");
                let reply = self.exchange("POST", &format!("{}/batch/gmail/v1", self.gmail), Some((&ctype, body.as_bytes())), units * chunk.len() as f64)?;
                if !(200..300).contains(&reply.status) {
                    return Err(error_of(reply.status, &reply.body));
                }
                let parts = parse_batch(&reply.content_type, &reply.body).ok_or(ApiError::Status(reply.status, "a batch answer that couldn't be read".into()))?;
                for (pos, &i) in chunk.iter().enumerate() {
                    let part = parts.iter().find(|p| p.id == Some(i)).or_else(|| parts.iter().filter(|p| p.id.is_none()).nth(pos));
                    match part {
                        Some(p) if (200..300).contains(&p.status) => out[i] = Some(serde_json::from_str(&p.body).map_err(|_| ApiError::Status(p.status, "not JSON".into()))),
                        Some(p) if rate_limited(p.status, &p.body) && round + 1 < TRIES => again.push(i),
                        Some(p) => out[i] = Some(Err(error_of(p.status, &p.body))),
                        None => again.push(i),
                    }
                }
            }
            if !again.is_empty() {
                if round + 1 >= TRIES {
                    for i in again {
                        out[i] = Some(Err(ApiError::RateLimited));
                    }
                    break;
                }
                self.sleep(backoff(round, self.backoff, None))?;
            }
            round += 1;
            todo = again;
        }
        Ok(out.into_iter().map(|r| r.unwrap_or(Err(ApiError::RateLimited))).collect())
    }
}

/// A batch request's body: each GET as an `application/http` part, `Content-ID: <item{i}>`.
pub fn batch_body<'a>(boundary: &str, requests: impl Iterator<Item = (usize, &'a str)>) -> String {
    let mut body = String::new();
    for (i, path) in requests {
        body.push_str(&format!("--{boundary}\r\nContent-Type: application/http\r\nContent-ID: <item{i}>\r\n\r\nGET {path}\r\n\r\n"));
    }
    body.push_str(&format!("--{boundary}--\r\n"));
    body
}

#[derive(Debug, PartialEq)]
pub struct Part {
    /// From `Content-ID: <response-item{i}>`.
    pub id: Option<usize>,
    pub status: u16,
    pub body: String,
}

/// Split at the first blank line (CRLF or LF).
fn head_and_body(s: &str) -> (&str, &str) {
    match (s.find("\r\n\r\n"), s.find("\n\n")) {
        (Some(a), Some(b)) if b < a => (&s[..b], &s[b + 2..]),
        (Some(a), _) => (&s[..a], &s[a + 4..]),
        (None, Some(b)) => (&s[..b], &s[b + 2..]),
        (None, None) => (s, ""),
    }
}

/// A batch response's parts. None if it isn't multipart.
pub fn parse_batch(content_type: &str, body: &str) -> Option<Vec<Part>> {
    let boundary = content_type.split(';').map(str::trim).find_map(|p| p.strip_prefix("boundary="))?.trim_matches('"');
    let delimiter = format!("--{boundary}");
    let mut parts = Vec::new();
    for chunk in body.split(delimiter.as_str()).skip(1) {
        if chunk.starts_with("--") {
            break;
        }
        let (headers, inner) = head_and_body(chunk.trim_start_matches(['\r', '\n']));
        let id = headers
            .lines()
            .find_map(|l| l.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case("content-id")).map(|(_, v)| v.trim().to_string()))
            .and_then(|v| v.trim_matches(['<', '>']).strip_prefix("response-").and_then(|s| s.strip_prefix("item")).and_then(|n| n.parse().ok()));
        let (head, payload) = head_and_body(inner);
        let status = head.lines().next().and_then(|l| l.split_whitespace().nth(1)).and_then(|s| s.parse().ok())?;
        parts.push(Part { id, status, body: payload.trim_end_matches(['\r', '\n']).to_string() });
    }
    Some(parts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_quota_fills_back_at_a_hundred_units_a_second() {
        let t0 = Instant::now();
        let mut b = Bucket::default();
        assert_eq!(b.take(5000.0, t0), Duration::ZERO);
        assert_eq!(b.take(1000.0, t0), Duration::ZERO);
        // Empty: 500 units more is 5 s away.
        assert_eq!(b.take(500.0, t0), Duration::from_secs(5));
        // 10 s later it has 1000 back, 500 of them already promised.
        assert_eq!(b.take(400.0, t0 + Duration::from_secs(10)), Duration::ZERO);
        // It never holds more than a minute's worth.
        assert_eq!(b.take(6000.0, t0 + Duration::from_secs(3600)), Duration::ZERO);
        assert!(b.take(1.0, t0 + Duration::from_secs(3600)) > Duration::ZERO);
    }

    #[test]
    fn rate_limits_and_other_errors() {
        let reason = |r: &str| format!(r#"{{"error":{{"code":403,"message":"m","errors":[{{"reason":"{r}"}}]}}}}"#);
        assert!(rate_limited(429, ""));
        assert!(rate_limited(403, &reason("rateLimitExceeded")));
        assert!(rate_limited(403, &reason("userRateLimitExceeded")));
        assert!(rate_limited(403, r#"{"error":{"status":"RESOURCE_EXHAUSTED"}}"#));
        assert!(!rate_limited(403, &reason("forbidden")));
        assert!(!rate_limited(500, ""));
        assert_eq!(error_of(403, &reason("insufficientPermissions")), ApiError::Scope);
        assert_eq!(error_of(401, ""), ApiError::SignedOut);
        assert_eq!(error_of(404, ""), ApiError::NotFound);
        assert_eq!(error_of(400, r#"{"error":{"message":"Invalid label"}}"#), ApiError::Status(400, "Invalid label".into()));
        // Waits double, with Google's own wait first, and stop growing.
        let base = Duration::from_millis(1000);
        assert!((Duration::from_secs(4)..=Duration::from_secs(5)).contains(&backoff(2, base, None)));
        assert_eq!(backoff(2, base, Some(Duration::from_secs(7))), Duration::from_secs(7));
        assert_eq!(backoff(9, base, None), MAX_BACKOFF);
    }

    #[test]
    fn batches_are_written_and_read() {
        let body = batch_body("b1", [(0, "/gmail/v1/users/me/messages/a?format=metadata"), (7, "/gmail/v1/users/me/messages/b")].into_iter());
        assert_eq!(
            body,
            "--b1\r\nContent-Type: application/http\r\nContent-ID: <item0>\r\n\r\nGET /gmail/v1/users/me/messages/a?format=metadata\r\n\r\n\
             --b1\r\nContent-Type: application/http\r\nContent-ID: <item7>\r\n\r\nGET /gmail/v1/users/me/messages/b\r\n\r\n--b1--\r\n"
        );
        // As Google answers (from its batch guide): parts may come in any order.
        let reply = "--batch_x\r\nContent-Type: application/http\r\nContent-ID: <response-item7>\r\n\r\n\
                     HTTP/1.1 404 Not Found\r\nContent-Type: application/json\r\n\r\n{\"error\":{\"code\":404}}\r\n\
                     --batch_x\r\nContent-Type: application/http\r\nContent-ID: <response-item0>\r\n\r\n\
                     HTTP/1.1 200 OK\r\nContent-Type: application/json; charset=UTF-8\r\nContent-Length: 12\r\n\r\n{\"id\":\"a\"}\r\n\
                     --batch_x--\r\n";
        let parts = parse_batch("multipart/mixed; boundary=batch_x", reply).unwrap();
        assert_eq!(parts, vec![
            Part { id: Some(7), status: 404, body: "{\"error\":{\"code\":404}}".into() },
            Part { id: Some(0), status: 200, body: "{\"id\":\"a\"}".into() },
        ]);
        // Bare newlines and a quoted boundary read the same.
        let lf = "--\"q\"\nContent-Type: application/http\n\nHTTP/1.1 200 OK\n\n{}\n--\"q\"--";
        assert_eq!(parse_batch("multipart/mixed; boundary=\"q\"", &lf.replace("\"q\"", "q")).unwrap()[0].status, 200);
        assert!(parse_batch("application/json", "{}").is_none());
    }
}
