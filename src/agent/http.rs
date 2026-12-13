//! Plain HTTPS through ureq, with the system's TLS (Schannel on Windows, Secure Transport on
//! macOS) and certificate store. Runs on worker threads only.

use std::{
    io::{BufRead, BufReader},
    sync::{
        Arc, OnceLock, mpsc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

pub(crate) fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| config(false).new_agent())
}

fn config(streaming: bool) -> ureq::config::Config {
    let builder = ureq::Agent::config_builder()
        .tls_config(TlsConfig::builder().provider(TlsProvider::NativeTls).root_certs(RootCerts::PlatformVerifier).build())
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_per_read(Some(Duration::from_secs(300)))
        .user_agent("browser-agent");
    if streaming {
        // A healthy stream can take arbitrarily long. Bound stalled I/O independently
        // so each new chunk gets a fresh read deadline, including SSE keepalives.
        builder.timeout_resolve(Some(Duration::from_secs(5)))
            .timeout_per_write(Some(Duration::from_secs(60)))
            .timeout_recv_response(Some(Duration::from_secs(300)))
            .build()
    } else {
        builder.build()
    }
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
    post_form_with_timeout(url, fields, None)
}

pub(super) fn post_form_with_timeout(url: &str, fields: &[(&str, &str)], timeout: Option<Duration>) -> Result<(u16, String), String> {
    let body = fields.iter().map(|(k, v)| format!("{}={}", encode(k), encode(v))).collect::<Vec<_>>().join("&");
    let mut resp = agent()
        .post(url)
        .header("content-type", "application/x-www-form-urlencoded")
        .config()
        .timeout_global(timeout)
        .build()
        .send(body)
        .map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    let body = resp.body_mut().read_to_string().map_err(|e| e.to_string())?;
    Ok((status, body))
}

#[derive(Debug)]
pub enum Streamed {
    /// The stream was read to its end (or `on_line` stopped it).
    Done,
    /// An error status before any stream, with its body.
    Status { status: u16, body: String, retry_after: Option<Duration> },
    Cancelled,
}

pub(super) const STOP_POLL: Duration = Duration::from_millis(25);

/// POST JSON and hand each line of the event stream to `on_line`, which returns false to stop.
pub fn stream(
    url: &str,
    headers: &[(String, String)],
    body: &str,
    cancel: &Arc<AtomicBool>,
    on_line: impl FnMut(&str) -> bool,
) -> Result<Streamed, ureq::Error> {
    // Shutdown is agent-wide and permanent. Give each stream its own pool, while still using
    // the same TLS and proxy settings as the other provider requests.
    stream_with(config(true).new_agent(), url, headers, body, cancel, on_line)
}

fn stream_with(
    client: ureq::Agent,
    url: &str,
    headers: &[(String, String)],
    body: &str,
    cancel: &AtomicBool,
    on_line: impl FnMut(&str) -> bool,
) -> Result<Streamed, ureq::Error> {
    if cancel.load(Ordering::Relaxed) {
        return Ok(Streamed::Cancelled);
    }

    thread::scope(|scope| {
        let (finished, watch) = mpsc::channel::<()>();
        let socket = client.clone();
        scope.spawn(move || {
            while let Err(mpsc::RecvTimeoutError::Timeout) = watch.recv_timeout(STOP_POLL) {
                if cancel.load(Ordering::Relaxed) {
                    socket.shutdown();
                    break;
                }
            }
        });
        let result = read_stream(&client, url, headers, body, cancel, on_line);
        drop(finished);
        // Socket shutdown can appear as an I/O error or EOF, including before headers.
        if cancel.load(Ordering::Relaxed) { Ok(Streamed::Cancelled) } else { result }
    })
}

fn read_stream(
    client: &ureq::Agent,
    url: &str,
    headers: &[(String, String)],
    body: &str,
    cancel: &AtomicBool,
    mut on_line: impl FnMut(&str) -> bool,
) -> Result<Streamed, ureq::Error> {
    let mut req = client.post(url).header("accept", "text/event-stream");
    for (k, v) in headers {
        req = req.header(k, v);
    }
    if cancel.load(Ordering::Relaxed) {
        return Ok(Streamed::Cancelled);
    }
    let resp = req.send(body)?;
    let status = resp.status().as_u16();
    if !(200..300).contains(&status) {
        let retry_after = resp.headers().get("retry-after")
            .and_then(|h| h.to_str().ok()?.trim().parse().ok()).map(Duration::from_secs);
        let mut body = resp.into_body();
        let text = body.with_config().limit(ERROR_BODY_LIMIT as u64).read_to_string().unwrap_or_default();
        return Ok(Streamed::Status { status, body: text, retry_after });
    }
    let mut reader = BufReader::new(resp.into_body().into_reader());
    let mut line = String::new();
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Ok(Streamed::Cancelled);
        }
        line.clear();
        let n = reader.read_line(&mut line)?;
        if cancel.load(Ordering::Relaxed) {
            return Ok(Streamed::Cancelled);
        }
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
    use std::{
        io::{Read, Write},
        net::{TcpListener, TcpStream},
        sync::mpsc,
    };

    const TEST_WAIT: Duration = Duration::from_secs(2);

    fn loopback_client(idle: Duration) -> ureq::Agent {
        ureq::Agent::config_builder()
            .proxy(None)
            .http_status_as_error(false)
            .timeout_per_read(Some(idle))
            .build()
            .new_agent()
    }

    fn read_request(socket: &mut TcpStream) {
        socket.set_read_timeout(Some(TEST_WAIT)).unwrap();
        let mut reader = BufReader::new(socket);
        loop {
            let mut line = String::new();
            assert_ne!(reader.read_line(&mut line).unwrap(), 0);
            if line == "\r\n" {
                break;
            }
        }
        let mut body = [0; 2];
        reader.read_exact(&mut body).unwrap();
        assert_eq!(&body, b"{}");
    }

    fn cancel_stalled_response(partial: bool) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/stream", listener.local_addr().unwrap());
        let (ready, reached) = mpsc::channel();
        let server_ready = ready.clone();
        let server = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            read_request(&mut socket);
            if partial {
                socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: first\n\ndata: unfinished").unwrap();
            } else {
                server_ready.send(()).unwrap();
            }
            socket.set_read_timeout(Some(TEST_WAIT * 2)).unwrap();
            assert_eq!(socket.read(&mut [0; 1]).unwrap(), 0, "Stop closes the HTTP connection");
        });
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let (send, result) = mpsc::channel();
        let worker = thread::spawn(move || {
            let mut lines = Vec::new();
            let outcome = stream_with(loopback_client(TEST_WAIT * 2), &url, &[], "{}", &flag, |line| {
                lines.push(line.to_string());
                if line == "\n" {
                    ready.send(()).unwrap();
                }
                true
            });
            send.send((outcome, lines)).unwrap();
        });
        reached.recv_timeout(TEST_WAIT).expect("request reached the stall");
        cancel.store(true, Ordering::Relaxed);
        let outcome = result.recv_timeout(TEST_WAIT);
        let (outcome, lines) = outcome.expect("Stop must interrupt blocked HTTP I/O");
        worker.join().unwrap();
        server.join().unwrap();
        assert!(matches!(outcome, Ok(Streamed::Cancelled)));
        assert_eq!(lines, if partial { vec!["data: first\n", "\n"] } else { vec![] });
    }

    #[test]
    fn stop_while_waiting_for_response_headers() {
        cancel_stalled_response(false);
    }

    #[test]
    fn stop_while_waiting_for_the_rest_of_an_sse_line() {
        cancel_stalled_response(true);
    }

    #[test]
    fn a_cancelled_request_never_connects() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}/stream", listener.local_addr().unwrap());
        let client = loopback_client(Duration::from_millis(200));
        let result = stream_with(client, &url, &[], "{}", &AtomicBool::new(true), |_| panic!("received a line"));
        assert!(matches!(result, Ok(Streamed::Cancelled)));
        assert_eq!(listener.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
    }

    #[test]
    fn streaming_deadlines_only_bound_stalls() {
        let client = config(true);
        let deadlines = client.timeouts();
        assert!(deadlines.global.is_none() && deadlines.per_call.is_none() && deadlines.recv_body.is_none());
        assert!(deadlines.recv_response.is_some() && client.timeout_per_read().is_some() && client.timeout_per_write().is_some());
    }

    #[test]
    fn busy_response_keeps_the_providers_retry_delay() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/stream", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            read_request(&mut socket);
            socket.write_all(b"HTTP/1.1 429 Too Many Requests\r\nRetry-After: 42\r\nContent-Length: 4\r\n\r\nbusy").unwrap();
        });
        let outcome = stream_with(loopback_client(TEST_WAIT), &url, &[], "{}", &AtomicBool::new(false), |_| panic!("unexpected stream")).unwrap();
        server.join().unwrap();
        let Streamed::Status { status, body, retry_after } = outcome else { panic!("expected a status") };
        assert_eq!((status, body, retry_after), (429, "busy".into(), Some(Duration::from_secs(42))));
    }

    #[test]
    fn incomplete_sse_line_hits_the_idle_deadline() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/stream", listener.local_addr().unwrap());
        let (release, hold) = mpsc::channel::<()>();
        let server = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            read_request(&mut socket);
            socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: first\n\ndata: unfinished").unwrap();
            let _ = hold.recv_timeout(TEST_WAIT);
        });
        let client = loopback_client(Duration::from_millis(400));
        let mut lines = Vec::new();
        let result = stream_with(client, &url, &[], "{}", &AtomicBool::new(false), |line| {
            lines.push(line.to_string());
            true
        });
        drop(release);
        server.join().unwrap();
        assert!(result.unwrap_err().to_string().contains("timeout"));
        assert_eq!(lines, ["data: first\n", "\n"]);
    }

    #[test]
    fn reads_a_complete_sse_stream() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/stream", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            read_request(&mut socket);
            socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: 13\r\n\r\ndata: first\n\n").unwrap();
        });
        let mut lines = Vec::new();
        let result = stream_with(loopback_client(TEST_WAIT), &url, &[], "{}", &AtomicBool::new(false), |line| {
            lines.push(line.to_string());
            true
        });
        server.join().unwrap();
        assert!(matches!(result, Ok(Streamed::Done)));
        assert_eq!(lines, ["data: first\n", "\n", ""]);
    }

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
