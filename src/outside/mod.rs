//! The browser as a tool for other apps (spec 21): a coding agent, or a script, uses the user's
//! browser through MCP (`browser --mcp`) or runs a whole task (`browser --task`), with the user's
//! approval and every safety rule and question still in the browser.
//!
//! - `proto`: the lines between the running browser and an app's relay.
//! - `channel`: the local channel they go over (a named pipe, a Unix socket; never TCP).
//! - `server`: the browser's side of it; `broker`: who may call what, when (approval, Allow
//!   once, the rate limit, removal); `clients`: the apps the user allowed (`clients.json`).
//! - `tools`: what an app may call, from the agent's own action table.
//! - `mcp`: `browser --mcp`, an MCP server on stdio that relays to the running browser.
//! - `task`: `browser --task "…" [--json] [--timeout 300]`.
//!
//! The browser's own part (tasks for apps, the approval card, the settings view) is in
//! `src/browser/outside.rs`.

use std::{
    io::{self, BufRead, BufReader, Read, Write},
    sync::Arc,
};

pub mod broker;
pub mod channel;
pub mod clients;
pub mod mcp;
pub mod proto;
pub mod server;
pub mod task;
pub mod tools;

/// A relay's connection to the browser: lines in, lines out (it ends when both are dropped).
pub struct Link {
    pub reader: Box<dyn BufRead + Send>,
    pub writer: Box<dyn Write + Send>,
}

impl Link {
    pub fn new(stream: channel::Stream) -> Link {
        let stream = Arc::new(stream);
        Link { reader: Box::new(BufReader::new(Half(stream.clone()))), writer: Box::new(Half(stream)) }
    }
}

/// One side's use of a shared stream.
struct Half(Arc<channel::Stream>);

impl Read for Half {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        (&*self.0).read(buf)
    }
}

impl Write for Half {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        (&*self.0).write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// How long a relay waits for a browser it started.
const START_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

/// Connect to the running browser; if none is running, start it in the background and wait
/// for it to listen.
pub fn connect_or_start(name: &str) -> io::Result<Link> {
    match channel::connect(name) {
        Ok(s) => return Ok(Link::new(s)),
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        Err(_) => {}
    }
    start_browser()?;
    let until = std::time::Instant::now() + START_WAIT;
    loop {
        std::thread::sleep(std::time::Duration::from_millis(250));
        match channel::connect(name) {
            Ok(s) => return Ok(Link::new(s)),
            Err(e) if e.kind() == io::ErrorKind::NotFound && std::time::Instant::now() < until => {}
            Err(e) => return Err(e),
        }
    }
}

/// Start the browser on its own: not tied to this relay's console, process group or job, so
/// it stays open when the app that started the relay quits.
fn start_browser() -> io::Result<()> {
    let exe = std::env::current_exe()?;
    let mut cmd = std::process::Command::new(&exe);
    cmd.arg(crate::agent::routines::BACKGROUND_ARG);
    cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB);
        if cmd.spawn().is_ok() {
            return Ok(());
        }
        // A job that doesn't allow breaking away: start it inside.
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
    cmd.spawn().map(|_| ())
}

/// `browser --mcp` or `browser --task …`: run that mode and return the exit code; None for a
/// normal start (the window).
pub fn run_cli(args: &[String]) -> Option<i32> {
    match args.first().map(String::as_str) {
        Some("--mcp") => Some(mcp::main()),
        Some("--task") => Some(task::main(&args[1..])),
        _ => None,
    }
}

/// A stand-in for the running browser, for the relay's tests: the real server and broker, with
/// a script in place of tasks.
#[cfg(test)]
pub(crate) mod fake {
    use std::{
        collections::HashSet,
        sync::{
            Mutex,
            mpsc::{self, Receiver, Sender},
        },
        thread,
        time::{Duration, Instant},
    };

    use serde_json::Value;

    use super::{
        broker::{Answer, Broker, ConnId, Hello},
        channel::{Listener, tests::test_name},
        clients::Clients,
        proto::Msg,
        server::{Event, Server},
        *,
    };

    pub const CLAUDE_EXE: (&str, &str) = if cfg!(windows) {
        (r"C:\Tools\claude.exe", "claude.exe")
    } else {
        ("/usr/local/bin/claude", "claude")
    };

    /// What a tool call gets: Some((ok, text)) now, or None to hold it (until cancelled).
    pub type Exec = fn(&str, &Value) -> Option<(bool, String)>;

    pub enum Ctl {
        Answer(Answer),
        RemoveAll,
    }

    pub struct FakeBrowser {
        pub name: String,
        /// What happened, in order: "asked Claude Code", "call read_page", "cancel 3"…
        pub log: Arc<Mutex<Vec<String>>>,
        ctl: Sender<Ctl>,
    }

    impl FakeBrowser {
        /// The browser listening on a test channel. `auto`: the user's answer to the card, given
        /// at once; None leaves it waiting (`answer`).
        pub fn start(tag: &str, on: bool, auto: Option<Answer>, exec: Exec) -> FakeBrowser {
            let name = test_name(tag);
            let (tx, rx) = mpsc::channel::<Event>();
            let tx = Mutex::new(tx);
            let server = Server::start(Listener::bind(&name).unwrap(), Arc::new(move |e| {
                let _ = tx.lock().unwrap().send(e);
            }));
            let (ctl, ctl_rx) = mpsc::channel();
            let log = Arc::new(Mutex::new(Vec::new()));
            let l = log.clone();
            thread::spawn(move || run(server, rx, ctl_rx, Broker::new(on, Clients::in_memory()), auto, exec, l));
            FakeBrowser { name, log, ctl }
        }

        /// The user answers the card for the oldest app waiting.
        pub fn answer(&self, a: Answer) {
            let _ = self.ctl.send(Ctl::Answer(a));
        }

        /// The user removes every app from the list.
        pub fn remove_all(&self) {
            let _ = self.ctl.send(Ctl::RemoveAll);
        }

        pub fn saw(&self, what: &str) -> bool {
            self.log.lock().unwrap().iter().any(|l| l == what)
        }

        /// Wait (a little) until the log has `what`.
        pub fn wait_for(&self, what: &str) -> bool {
            let until = Instant::now() + Duration::from_secs(5);
            while Instant::now() < until {
                if self.saw(what) {
                    return true;
                }
                thread::sleep(Duration::from_millis(10));
            }
            false
        }
    }

    fn run(server: Server, rx: Receiver<Event>, ctl: Receiver<Ctl>, mut broker: Broker, auto: Option<Answer>, exec: Exec, log: Arc<Mutex<Vec<String>>>) {
        let say = |s: String| log.lock().unwrap().push(s);
        let mut held: HashSet<(ConnId, String)> = HashSet::new();
        let reply = |server: &Server, conn: ConnId, h: Hello| match h {
            Hello::Welcome(id) => {
                server.send(conn, Msg::Welcome { client_id: id });
            }
            Hello::Refused(r) => server.close(conn, &r),
            Hello::Ask => {}
        };
        loop {
            while let Ok(c) = ctl.try_recv() {
                match c {
                    Ctl::Answer(a) => {
                        if let Some((conn, _)) = broker.asking().first().map(|(c, x)| (*c, x.name.clone())) {
                            if let Some(h) = broker.answer(conn, a, 1) {
                                reply(&server, conn, h);
                            }
                        }
                    }
                    Ctl::RemoveAll => {
                        let ids: Vec<String> = broker.clients.list.iter().map(|c| c.id.clone()).collect();
                        for id in ids {
                            for conn in broker.remove_client(&id) {
                                for (c, call) in held.iter().filter(|(c, _)| *c == conn) {
                                    server.send(*c, Msg::text(call, false, broker::REMOVED));
                                }
                                server.close(conn, broker::REMOVED);
                            }
                        }
                    }
                }
            }
            let Ok(ev) = rx.recv_timeout(Duration::from_millis(10)) else { continue };
            match ev {
                Event::Hello { conn, name, version, exe } => {
                    let h = broker.hello(conn, &name, &version, &exe, 1);
                    if h == Hello::Ask {
                        say(format!("asked {name}"));
                        if let Some(a) = auto {
                            let h = broker.answer(conn, a, 1).unwrap();
                            reply(&server, conn, h);
                        }
                    } else {
                        reply(&server, conn, h);
                    }
                }
                Event::Call { conn, id, tool, input } => {
                    say(format!("call {tool}"));
                    if let Err(e) = broker.check_call(conn, &tool, Instant::now()) {
                        server.send(conn, Msg::text(&id, false, &e));
                        continue;
                    }
                    match exec(&tool, &input) {
                        Some((ok, text)) => {
                            server.send(conn, Msg::text(&id, ok, &text));
                        }
                        None => {
                            held.insert((conn, id));
                        }
                    }
                }
                Event::Cancel { conn, id } => {
                    say(format!("cancel {tool}", tool = id));
                    if held.remove(&(conn, id.clone())) {
                        // run_task answers a cancel with how far it got.
                        let text = if id == super::task::CALL_ID { r#"{"task":"t1","outcome":"needs_attention","answer":"","steps":3,"error":"Timed out."}"# } else { "Cancelled by the app." };
                        server.send(conn, Msg::text(&id, false, text));
                    }
                }
                Event::Closed { conn } => {
                    say(format!("closed {conn}"));
                    broker.closed(conn);
                    held.retain(|(c, _)| *c != conn);
                }
            }
        }
    }
}
