//! Browser GUI launches share a profile lock. A second launch sends one authenticated
//! request to the lock holder and waits for the UI thread to acknowledge it.

use std::{
    collections::VecDeque,
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, Read, Write},
    net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use serde_json::{Value, json};

const MAX_REQUEST: usize = 256 * 1024;
const MAX_PENDING: usize = 64;
const STARTUP_WAIT: Duration = Duration::from_secs(15);
const IO_WAIT: Duration = Duration::from_millis(500);

pub(crate) struct Primary {
    _lock: File,
    endpoint: PathBuf,
    address: SocketAddr,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

pub(crate) struct Launch {
    pub id: String,
    pub urls: Vec<String>,
    reply: TcpStream,
}

impl Launch {
    pub fn accept(mut self) {
        let _ = self.reply.write_all(&[1]);
    }
}

static LAUNCHES: Mutex<VecDeque<Launch>> = Mutex::new(VecDeque::new());

pub(crate) fn drain() -> Vec<Launch> {
    LAUNCHES.lock().unwrap().drain(..).collect()
}

/// Return ownership of the profile, or acknowledge that the existing browser handled
/// this launch. The OS releases the lock on process exit, even after a crash.
pub(crate) fn open(dir: &Path, urls: &[String], background: bool) -> io::Result<Option<Primary>> {
    fs::create_dir_all(dir)?;
    let lock = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(dir.join("browser.lock"))?;
    let endpoint = dir.join("browser-launch.json");
    let request_id = token()?;
    let start = Instant::now();
    loop {
        match lock.try_lock() {
            Ok(()) => return Primary::start(lock, endpoint).map(Some),
            Err(TryLockError::Error(err)) => return Err(err),
            Err(TryLockError::WouldBlock) if background && urls.is_empty() => return Ok(None),
            Err(TryLockError::WouldBlock) => {}
        }
        let left = STARTUP_WAIT.saturating_sub(start.elapsed());
        if left.is_zero() {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "The browser using this profile did not respond."));
        }
        if forward(&endpoint, &request_id, urls, left).is_ok() {
            return Ok(None);
        }
        thread::sleep(Duration::from_millis(50));
    }
}

fn token() -> io::Result<String> {
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(io::Error::other)?;
    Ok(random.iter().map(|b| format!("{b:02x}")).collect())
}

impl Primary {
    fn start(lock: File, endpoint: PathBuf) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let address = listener.local_addr()?;
        let secret = token()?;
        // Readers may see a partial endpoint while it is published. They retry while the
        // profile lock is held. The listener is already bound before publishing its port.
        match fs::remove_file(&endpoint) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(target_os = "macos")]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options.open(&endpoint)?.write_all(
            json!({
                "port": address.port(), "pid": std::process::id(), "secret": secret,
            })
            .to_string()
            .as_bytes(),
        )?;
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let worker = thread::Builder::new().name("browser-launches".into()).spawn(move || {
            for connection in listener.incoming() {
                if stopping.load(Ordering::Acquire) {
                    break;
                }
                let Ok(stream) = connection else { continue };
                if let Ok(launch) = receive(stream, &secret) {
                    let mut pending = LAUNCHES.lock().unwrap();
                    if pending.len() < MAX_PENDING {
                        pending.push_back(launch);
                        drop(pending);
                        crate::platform::wake_any_thread();
                    }
                }
            }
        })?;
        Ok(Self { _lock: lock, endpoint, address, stop, worker: Some(worker) })
    }
}

impl Drop for Primary {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.endpoint);
        self.stop.store(true, Ordering::Release);
        let _ = TcpStream::connect_timeout(&self.address, IO_WAIT);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Invalid browser launch message.")
}

fn forward(endpoint: &Path, id: &str, urls: &[String], left: Duration) -> io::Result<()> {
    let state: Value = serde_json::from_slice(&fs::read(endpoint)?).map_err(io::Error::other)?;
    let port = state["port"].as_u64().and_then(|port| u16::try_from(port).ok()).ok_or_else(invalid)?;
    let secret = state["secret"].as_str().filter(|secret| secret.len() == 32).ok_or_else(invalid)?;
    let pid = state["pid"].as_u64().and_then(|pid| u32::try_from(pid).ok()).ok_or_else(invalid)?;
    crate::platform::allow_launch_foreground(pid);
    let message = json!({ "secret": secret, "id": id, "urls": urls }).to_string();
    if message.len() > MAX_REQUEST {
        return Err(invalid());
    }
    let mut stream = TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, port).into(), IO_WAIT.min(left))?;
    stream.set_write_timeout(Some(IO_WAIT))?;
    stream.set_read_timeout(Some(left))?;
    stream.write_all(message.as_bytes())?;
    stream.shutdown(Shutdown::Write)?;
    let mut reply = [0];
    stream.read_exact(&mut reply)?;
    if reply == [1] { Ok(()) } else { Err(invalid()) }
}

fn receive(mut stream: TcpStream, secret: &str) -> io::Result<Launch> {
    stream.set_write_timeout(Some(IO_WAIT))?;
    let deadline = Instant::now() + IO_WAIT;
    let mut bytes = Vec::new();
    let mut chunk = [0; 8192];
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "Incomplete browser launch message."));
        }
        stream.set_read_timeout(Some(left))?;
        let count = stream.read(&mut chunk)?;
        if count == 0 {
            break;
        }
        if bytes.len() + count > MAX_REQUEST {
            return Err(invalid());
        }
        bytes.extend_from_slice(&chunk[..count]);
    }
    let message: Value = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
    if message["secret"].as_str() != Some(secret) {
        return Err(invalid());
    }
    let id = message["id"].as_str().filter(|id| id.len() == 32).ok_or_else(invalid)?.to_string();
    let urls = message["urls"]
        .as_array()
        .ok_or_else(invalid)?
        .iter()
        .map(|url| url.as_str().map(str::to_string).ok_or_else(invalid))
        .collect::<io::Result<_>>()?;
    Ok(Launch { id, urls, reply: stream })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slow_incomplete_request_cannot_hold_open_the_listener() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (server, _) = listener.accept().unwrap();
        let sender = thread::spawn(move || {
            for _ in 0..30 {
                if client.write_all(b"{").is_err() {
                    return;
                }
                thread::sleep(Duration::from_millis(50));
            }
        });
        let start = Instant::now();
        assert!(receive(server, "test-secret").is_err());
        assert!(start.elapsed() < Duration::from_millis(1250));
        sender.join().unwrap();
    }
}
