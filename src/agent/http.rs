//! Plain HTTPS through ureq, with the system's TLS (Schannel on Windows, Secure Transport on
//! macOS) and certificate store. Runs on worker threads only.

use std::{
    io::{BufRead, BufReader},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

pub(crate) fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::Agent::config_builder()
            .tls_config(TlsConfig::builder().provider(TlsProvider::NativeTls).root_certs(RootCerts::PlatformVerifier).build())
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(20)))
            // A turn can stream for minutes, but never goes this long without a byte.
            .timeout_per_read(Some(Duration::from_secs(300)))
            .user_agent("browser-agent")
            .build()
            .into()
    })
}

/// An error body is read up to this much.
const ERROR_BODY_LIMIT: usize = 64 * 1024;

/// GET; returns the status and body.
pub fn get(url: &str, headers: &[(String, String)]) -> Result<(u16, String), String> {
    let mut req = agent().get(url);
    for (k, v) in headers {
        req = req.header(k, v);
    }
    let mut resp = req.call().map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    let body = resp.body_mut().read_to_string().map_err(|e| e.to_string())?;
    Ok((status, body))
}

/// POST a form; returns the status and body.
pub fn post_form(url: &str, fields: &[(&str, &str)]) -> Result<(u16, String), String> {
    let body = fields.iter().map(|(k, v)| format!("{}={}", encode(k), encode(v))).collect::<Vec<_>>().join("&");
    let mut resp = agent()
        .post(url)
        .header("content-type", "application/x-www-form-urlencoded")
        .send(body)
        .map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    let body = resp.body_mut().read_to_string().map_err(|e| e.to_string())?;
    Ok((status, body))
}

pub enum Streamed {
    /// The stream was read to its end (or `on_line` stopped it).
    Done,
    /// An error status before any stream, with its body.
    Status(u16, String),
    Cancelled,
}

/// POST JSON and hand each line of the event stream to `on_line`, which returns false to stop.
/// `cancel` is checked between lines.
pub fn stream(
    url: &str,
    headers: &[(String, String)],
    body: &str,
    cancel: &Arc<AtomicBool>,
    mut on_line: impl FnMut(&str) -> bool,
) -> Result<Streamed, String> {
    let mut req = agent().post(url).header("accept", "text/event-stream");
    for (k, v) in headers {
        req = req.header(k, v);
    }
    let resp = req.send(body).map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    if !(200..300).contains(&status) {
        let mut body = resp.into_body();
        let text = body.with_config().limit(ERROR_BODY_LIMIT as u64).read_to_string().unwrap_or_default();
        return Ok(Streamed::Status(status, text));
    }
    let mut reader = BufReader::new(resp.into_body().into_reader());
    let mut line = String::new();
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Ok(Streamed::Cancelled);
        }
        line.clear();
        let n = reader.read_line(&mut line).map_err(|e| e.to_string())?;
        if n == 0 {
            on_line("");
            return Ok(Streamed::Done);
        }
        if !on_line(&line) {
            return Ok(Streamed::Done);
        }
    }
}

/// Percent-encoding for query strings and forms (everything but unreserved characters).
pub fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The opposite, for a query string (`+` is a space).
pub fn decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok());
                match hex {
                    Some(v) => {
                        out.push(v);
                        i += 2;
                    }
                    None => out.push(b'%'),
                }
            }
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `a=1&b=2` into pairs, decoded.
pub fn query_pairs(query: &str) -> Vec<(String, String)> {
    query
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (decode(k), decode(v))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_encoding_round_trips() {
        let s = "openid profile email+x/y?z=1&é";
        assert_eq!(encode("a b&c"), "a%20b%26c");
        assert_eq!(decode(&encode(s)), s);
        assert_eq!(decode("a+b%2"), "a b%2");
        assert_eq!(query_pairs("code=x%2By&state=s&scope=a+b"), vec![
            ("code".into(), "x+y".into()),
            ("state".into(), "s".into()),
            ("scope".into(), "a b".into())
        ]);
    }

    /// A real HTTPS request through the same client, with no key: the TLS setup works if the
    /// provider answers at all (401). Needs the network, so it only runs when asked:
    /// `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn https_reaches_the_providers() {
        let (status, _) = get("https://api.anthropic.com/v1/models", &[("anthropic-version".into(), "2023-06-01".into())]).unwrap();
        assert_eq!(status, 401);
        let (status, _) = get("https://api.openai.com/v1/models", &[]).unwrap();
        assert_eq!(status, 401);
    }
}
