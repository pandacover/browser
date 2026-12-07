//! Local servers: a program the browser starts, with one JSON-RPC message per line on its
//! stdin and stdout. Its stderr is only logging; the last lines are kept to explain a crash.
//!
//! - Windows: the child gets `CREATE_NO_WINDOW` (no console flashes), and joins a job object
//!   that ends it and anything it started (`npx` starts node) when the browser lets go of it,
//!   even if the browser crashes. Commands without an extension are found through `PATHEXT`,
//!   so `npx` finds `npx.cmd`.
//! - macOS: apps started from the Finder don't get the user's shell `PATH`, so it's read once
//!   from a login shell.
//!
//! Stopping follows the spec: close stdin, give it a moment, then end it.

use std::{
    collections::VecDeque,
    ffi::OsString,
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio as Pipe},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, RecvTimeoutError},
    },
    time::{Duration, Instant},
};

use serde_json::Value;

use super::rpc::{self, Incoming, RpcError, Transport, Wait};

/// A line longer than this isn't a message this client will read.
const MAX_LINE: usize = 16 * 1024 * 1024;
/// Lines of stderr kept.
const STDERR_LINES: usize = 20;

enum Line {
    Msg(Value),
    Eof,
}

pub struct Stdio {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Receiver<Line>,
    stderr: Arc<Mutex<VecDeque<String>>>,
    #[cfg(windows)]
    _job: Option<job::Job>,
    gone: bool,
}

/// The program `command` names: a path as it is, else the first match on `path` (with each of
/// `exts` tried in turn when it has no extension, as Windows does).
pub fn resolve(command: &str, path: &OsString, exts: &[String]) -> Option<PathBuf> {
    let has_ext = Path::new(command).extension().is_some();
    let candidates = |base: PathBuf| -> Vec<PathBuf> {
        let mut out = Vec::new();
        if !has_ext {
            for e in exts {
                let mut p = base.clone().into_os_string();
                p.push(e);
                out.push(PathBuf::from(p));
            }
        }
        out.push(base);
        out
    };
    let is_path = command.contains('/') || command.contains('\\');
    if is_path {
        return candidates(PathBuf::from(command)).into_iter().find(|p| p.is_file());
    }
    std::env::split_paths(path).flat_map(|dir| candidates(dir.join(command))).find(|p| p.is_file())
}

/// The extensions Windows tries (`PATHEXT`), lowercase; none elsewhere.
fn path_exts() -> Vec<String> {
    if cfg!(windows) {
        let v = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
        v.split(';').filter(|e| e.starts_with('.')).map(|e| e.to_ascii_lowercase()).collect()
    } else {
        Vec::new()
    }
}

/// The `PATH` a local server gets.
pub fn search_path() -> OsString {
    #[cfg(target_os = "macos")]
    {
        static LOGIN: std::sync::OnceLock<Option<OsString>> = std::sync::OnceLock::new();
        if let Some(p) = LOGIN.get_or_init(login_path) {
            return p.clone();
        }
    }
    std::env::var_os("PATH").unwrap_or_default()
}

/// `PATH` as the user's login shell sets it (macOS apps from the Finder get a bare one).
#[cfg(target_os = "macos")]
fn login_path() -> Option<OsString> {
    let shell = std::env::var("SHELL").ok().filter(|s| s.starts_with('/')).unwrap_or_else(|| "/bin/zsh".into());
    let out = Command::new(shell).args(["-lc", "printf %s \"$PATH\""]).stdin(Pipe::null()).stderr(Pipe::null()).output().ok()?;
    let p = String::from_utf8(out.stdout).ok()?;
    (out.status.success() && p.contains('/')).then(|| OsString::from(p.trim()))
}

impl Stdio {
    /// Start `command` with `args`, and `env` added to the browser's environment.
    pub fn spawn(command: &str, args: &[String], env: &[(String, String)]) -> Result<Stdio, String> {
        let path = search_path();
        let program = resolve(command, &path, &path_exts()).ok_or_else(|| format!("Couldn't find \"{command}\" on this computer."))?;
        let mut cmd = Command::new(&program);
        cmd.args(args).env("PATH", &path).envs(env.iter().map(|(k, v)| (k, v))).stdin(Pipe::piped()).stdout(Pipe::piped()).stderr(Pipe::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = cmd.spawn().map_err(|e| format!("Couldn't start \"{command}\": {e}"))?;
        #[cfg(windows)]
        let job = job::Job::new().and_then(|j| j.add(&child).then_some(j));
        let stdout = child.stdout.take().expect("piped");
        let stderr_pipe = child.stderr.take().expect("piped");
        let (tx, lines) = mpsc::channel();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut buf = Vec::new();
            loop {
                buf.clear();
                match reader.by_ref().take(MAX_LINE as u64).read_until(b'\n', &mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
                // Anything that isn't JSON on stdout (a stray log line) is skipped.
                if let Ok(v) = serde_json::from_slice::<Value>(&buf) {
                    if tx.send(Line::Msg(v)).is_err() {
                        return;
                    }
                }
            }
            let _ = tx.send(Line::Eof);
        });
        let stderr = Arc::new(Mutex::new(VecDeque::new()));
        let kept = stderr.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(stderr_pipe).lines() {
                let Ok(line) = line else { break };
                let mut k = kept.lock().unwrap_or_else(|e| e.into_inner());
                if k.len() == STDERR_LINES {
                    k.pop_front();
                }
                k.push_back(line.chars().take(500).collect());
            }
        });
        Ok(Stdio {
            stdin: child.stdin.take(),
            child,
            lines,
            stderr,
            #[cfg(windows)]
            _job: job,
            gone: false,
        })
    }

    /// The last thing the server wrote to stderr (to explain why it stopped).
    pub fn last_words(&self) -> String {
        let k = self.stderr.lock().unwrap_or_else(|e| e.into_inner());
        k.iter().rev().find(|l| !l.trim().is_empty()).cloned().unwrap_or_default()
    }

    fn send(&mut self, msg: &Value) -> Result<(), RpcError> {
        let closed = || RpcError::Closed(String::new());
        let stdin = self.stdin.as_mut().ok_or_else(closed)?;
        // serde_json never writes a raw newline inside a message.
        let mut line = msg.to_string();
        line.push('\n');
        stdin.write_all(line.as_bytes()).and_then(|_| stdin.flush()).map_err(|_| RpcError::Closed(self.last_words()))
    }

    fn died(&mut self) -> RpcError {
        self.gone = true;
        // Give stderr a moment to arrive.
        let start = Instant::now();
        while self.child.try_wait().ok().flatten().is_none() && start.elapsed() < Duration::from_millis(500) {
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(50));
        RpcError::Closed(self.last_words())
    }

    #[cfg(test)]
    pub fn running(&mut self) -> bool {
        !self.gone && self.child.try_wait().ok().flatten().is_none()
    }
}

impl Transport for Stdio {
    fn request(&mut self, msg: &Value, wait: &Wait) -> Result<Value, RpcError> {
        if self.gone {
            return Err(RpcError::Closed(self.last_words()));
        }
        let id = msg["id"].as_u64().unwrap_or_default();
        self.send(msg)?;
        let deadline = wait.deadline();
        loop {
            if wait.cancelled() {
                return Err(RpcError::Cancelled);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(RpcError::Timeout);
            }
            match self.lines.recv_timeout(left.min(Duration::from_millis(100))) {
                Ok(Line::Msg(m)) => match rpc::classify(&m) {
                    Incoming::Response(r) if rpc::answers(&r, id) => return Ok(r),
                    Incoming::Request(req) => self.send(&rpc::answer_server_request(&req))?,
                    _ => {}
                },
                Ok(Line::Eof) | Err(RecvTimeoutError::Disconnected) => return Err(self.died()),
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
    }

    fn notify(&mut self, msg: &Value) -> Result<(), RpcError> {
        self.send(msg)
    }

    fn set_protocol(&mut self, _: &str, _: bool) {}

    fn cancels_by_closing(&self) -> bool {
        false
    }

    fn close(&mut self) {
        if self.stdin.take().is_none() && self.gone {
            return;
        }
        self.gone = true;
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(2) {
            if self.child.try_wait().ok().flatten().is_some() {
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Stdio {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(windows)]
mod job {
    use std::os::windows::io::AsRawHandle;

    use windows::Win32::{
        Foundation::{CloseHandle, HANDLE},
        System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JobObjectExtendedLimitInformation, SetInformationJobObject,
        },
    };

    /// Ends every process in it when it's dropped (or the browser exits).
    pub struct Job(HANDLE);

    // The handle is only used to close it.
    unsafe impl Send for Job {}

    impl Job {
        pub fn new() -> Option<Job> {
            let handle = unsafe { CreateJobObjectW(None, None) }.ok()?;
            let job = Job(handle);
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            unsafe {
                SetInformationJobObject(
                    job.0,
                    JobObjectExtendedLimitInformation,
                    &info as *const _ as *const _,
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                )
            }
            .ok()?;
            Some(job)
        }

        pub fn add(&self, child: &std::process::Child) -> bool {
            unsafe { AssignProcessToJobObject(self.0, HANDLE(child.as_raw_handle())) }.is_ok()
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

#[cfg(test)]
pub mod tests {
    use std::sync::atomic::AtomicBool;

    use serde_json::json;

    use super::*;
    use crate::agent::mcp::rpc::{Client, Era};

    /// `node` and the fake server, or None to skip (no Node on this computer).
    pub fn fake_server() -> Option<(String, PathBuf)> {
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mcp/server.mjs");
        resolve("node", &search_path(), &path_exts())?;
        Some(("node".into(), script))
    }

    pub fn start(flags: &[&str]) -> Option<Stdio> {
        let (node, script) = fake_server()?;
        let mut args = vec![script.to_string_lossy().into_owned()];
        args.extend(flags.iter().map(|s| s.to_string()));
        Some(Stdio::spawn(&node, &args, &[("FAKE_MCP_SECRET".into(), "s3cret".into())]).unwrap())
    }

    fn wait() -> Wait<'static> {
        Wait::new(Duration::from_secs(10), None)
    }

    #[test]
    fn commands_are_found_like_the_shell_finds_them() {
        let dir = std::env::temp_dir().join(format!("mcp-resolve-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        std::fs::write(dir.join("bin/npx.cmd"), "").unwrap();
        std::fs::write(dir.join("bin/tool"), "").unwrap();
        let path = std::env::join_paths([dir.join("nothing"), dir.join("bin")]).unwrap();
        let exts = vec![".exe".to_string(), ".cmd".to_string()];
        assert_eq!(resolve("npx", &path, &exts), Some(dir.join("bin/npx.cmd")));
        assert_eq!(resolve("tool", &path, &[]), Some(dir.join("bin/tool")));
        assert_eq!(resolve("npx", &path, &[]), None, "without PATHEXT there's no npx");
        assert_eq!(resolve("missing", &path, &exts), None);
        let full = dir.join("bin/npx.cmd");
        assert_eq!(resolve(full.to_str().unwrap(), &OsString::new(), &exts), Some(full.clone()));
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(Stdio::spawn("surely-not-a-command-here", &[], &[]).err().unwrap().contains("Couldn't find"));
    }

    #[test]
    fn a_local_server_lists_and_calls_tools() {
        for era in ["--modern", "--legacy"] {
            let Some(t) = start(&[era]) else { return eprintln!("no node: skipped") };
            let mut c = Client::connect(Box::new(t), &wait()).unwrap();
            assert_eq!(c.era == Era::Modern, era == "--modern", "{era}");
            let tools = c.list_tools(&wait()).unwrap();
            let names: Vec<_> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
            assert!(names.contains(&"search_notes") && names.contains(&"delete_note"), "{names:?}");
            let r = c.call_tool("add_note", &json!({ "text": "milk" }), &wait()).unwrap();
            assert_eq!(r["content"][0]["text"], "Added note 1: milk");
            let r = c.call_tool("search_notes", &json!({ "query": "mil" }), &wait()).unwrap();
            assert!(r["content"][0]["text"].as_str().unwrap().contains("milk"));
            // The environment the user set reaches the server.
            let r = c.call_tool("secret_length", &json!({}), &wait()).unwrap();
            assert_eq!(r["content"][0]["text"], "6");
            // A tool error is a result, not a failure.
            let r = c.call_tool("delete_note", &json!({ "id": 99 }), &wait()).unwrap();
            assert_eq!(r["isError"], true);
        }
    }

    #[test]
    fn a_crash_mid_call_says_why() {
        let Some(t) = start(&["--modern"]) else { return };
        let mut c = Client::connect(Box::new(t), &wait()).unwrap();
        match c.call_tool("crash", &json!({}), &wait()) {
            Err(RpcError::Closed(why)) => assert!(why.contains("fake server crashed"), "{why}"),
            other => panic!("{other:?}"),
        }
        assert!(matches!(c.call_tool("search_notes", &json!({ "query": "" }), &wait()), Err(RpcError::Closed(_))));
    }

    #[test]
    fn slow_calls_time_out_or_stop_and_the_server_hears_of_it() {
        let Some(t) = start(&["--modern"]) else { return };
        let mut c = Client::connect(Box::new(t), &wait()).unwrap();
        let started = Instant::now();
        let r = c.call_tool("slow", &json!({ "ms": 5000 }), &Wait::new(Duration::from_millis(300), None));
        assert_eq!(r, Err(RpcError::Timeout));
        assert!(started.elapsed() < Duration::from_secs(2));
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            flag.store(true, std::sync::atomic::Ordering::Relaxed);
        });
        let r = c.call_tool("slow", &json!({ "ms": 5000 }), &Wait::new(Duration::from_secs(10), Some(&cancel)));
        assert_eq!(r, Err(RpcError::Cancelled));
        // The server saw both cancellations, and still answers.
        let r = c.call_tool("cancelled_count", &json!({}), &wait()).unwrap();
        assert_eq!(r["content"][0]["text"], "2");
    }

    #[test]
    fn closing_stops_the_server() {
        let Some(mut t) = start(&["--modern"]) else { return };
        assert!(t.running());
        t.close();
        assert!(!t.running());
        // A server that ignores stdin closing is ended anyway.
        let Some(mut stubborn) = start(&["--modern", "--ignore-eof"]) else { return };
        let started = Instant::now();
        stubborn.close();
        assert!(stubborn.child.try_wait().unwrap().is_some());
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
