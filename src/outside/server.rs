//! The browser's side of the channel: it accepts apps' relays, reads their lines on a thread of
//! their own, and hands what they say to the browser's thread as `Event`s (through `Sink`,
//! `post_from_worker` in the browser). The browser answers with `send`, or ends a connection
//! with `close`. Only framing is checked here (one hello first, known messages, the size cap);
//! whether an app may do anything is the browser's to decide (`broker`).

use std::{
    collections::HashMap,
    io::{BufReader, Write},
    sync::{
        Arc, Mutex,
        mpsc::{self, Sender},
    },
    thread,
};

use serde_json::Value;

use super::{
    broker::ConnId,
    channel::{self, Listener, Stream},
    proto::{self, MAX_REQUEST, Msg},
};

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// An app said who it is. `exe`: the program that connected (`channel::app_exe`).
    Hello { conn: ConnId, name: String, version: String, exe: String },
    Call { conn: ConnId, id: String, tool: String, input: Value },
    Cancel { conn: ConnId, id: String },
    /// The connection ended (the app went, or the browser closed it).
    Closed { conn: ConnId },
}

pub type Sink = Arc<dyn Fn(Event) + Send + Sync>;

enum Out {
    Line(Msg),
    /// Say bye with this reason, then end the connection.
    Close(String),
}

pub const TOO_LONG: &str = "That message was too long.";
pub const HELLO_FIRST: &str = "Say hello first.";

pub struct Server {
    conns: Arc<Mutex<HashMap<ConnId, Sender<Out>>>>,
}

impl Server {
    /// Accept apps on `listener` from now on, on a thread of its own.
    pub fn start(listener: Listener, sink: Sink) -> Server {
        let conns: Arc<Mutex<HashMap<ConnId, Sender<Out>>>> = Arc::default();
        let map = conns.clone();
        thread::spawn(move || {
            let mut next: ConnId = 0;
            loop {
                let stream = match listener.accept() {
                    Ok(s) => Arc::new(s),
                    Err(_) => {
                        // Out of handles or the like: don't spin.
                        thread::sleep(std::time::Duration::from_millis(200));
                        continue;
                    }
                };
                next += 1;
                let conn = next;
                let (tx, rx) = mpsc::channel::<Out>();
                map.lock().unwrap().insert(conn, tx.clone());
                let w = stream.clone();
                thread::spawn(move || write_loop(&w, rx));
                let (map, sink) = (map.clone(), sink.clone());
                thread::spawn(move || {
                    read_loop(conn, &stream, &tx, &sink);
                    // With every sender gone the writer ends, after any bye it was given, and
                    // closes the connection.
                    map.lock().unwrap().remove(&conn);
                    drop(tx);
                    sink(Event::Closed { conn });
                });
            }
        });
        Server { conns }
    }

    /// Send `msg` to connection `conn`. False if it's gone.
    pub fn send(&self, conn: ConnId, msg: Msg) -> bool {
        self.conns.lock().unwrap().get(&conn).is_some_and(|tx| tx.send(Out::Line(msg)).is_ok())
    }

    /// Say bye (with `reason`) and end connection `conn`.
    pub fn close(&self, conn: ConnId, reason: &str) {
        if let Some(tx) = self.conns.lock().unwrap().remove(&conn) {
            let _ = tx.send(Out::Close(reason.to_string()));
        }
    }
}

fn write_loop(stream: &Stream, rx: mpsc::Receiver<Out>) {
    let mut w = stream;
    for out in rx {
        match out {
            Out::Line(msg) => {
                if w.write_all(msg.line().as_bytes()).is_err() {
                    break;
                }
            }
            Out::Close(reason) => {
                let _ = w.write_all(Msg::Bye { reason }.line().as_bytes());
                break;
            }
        }
    }
    // Every sender is gone (the connection ended) or it was closed: the reader stops too.
    stream.close();
}

/// Read an app's lines until it goes (or says something it mustn't).
fn read_loop(conn: ConnId, stream: &Stream, tx: &Sender<Out>, sink: &Sink) {
    let mut r = BufReader::new(stream);
    let mut said_hello = false;
    let bye = |why: &str| {
        let _ = tx.send(Out::Close(why.to_string()));
    };
    loop {
        let line = match proto::read_line(&mut r, MAX_REQUEST) {
            Ok(Some(l)) => l,
            Ok(None) => return,
            Err(e) if e.kind() == std::io::ErrorKind::InvalidData => return bye(TOO_LONG),
            Err(_) => return,
        };
        if line.trim().is_empty() {
            continue;
        }
        let msg = match proto::parse(&line) {
            Ok(m) => m,
            Err(why) => return bye(&format!("Bad message: {why}.")),
        };
        match msg {
            Msg::Hello { name, version, .. } if !said_hello => {
                said_hello = true;
                // Who connected is read from the system, not taken from what the app says.
                let exe = stream.peer_pid().map(channel::app_exe).unwrap_or_default();
                sink(Event::Hello { conn, name, version, exe });
            }
            Msg::Hello { .. } => return bye("Hello was said already."),
            _ if !said_hello => return bye(HELLO_FIRST),
            Msg::Call { id, tool, input } => sink(Event::Call { conn, id, tool, input }),
            Msg::Cancel { id } => sink(Event::Cancel { conn, id }),
            _ => return bye("Apps can't send that."),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::outside::channel::{connect, tests::test_name};
    use std::{
        io::BufRead,
        sync::mpsc::Receiver,
        time::Duration,
    };

    const WAIT: Duration = Duration::from_secs(5);

    fn start(tag: &str) -> (String, Server, Receiver<Event>) {
        let name = test_name(tag);
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let server = Server::start(Listener::bind(&name).unwrap(), Arc::new(move |e| {
            let _ = tx.lock().unwrap().send(e);
        }));
        (name, server, rx)
    }

    struct App {
        stream: Arc<Stream>,
        reader: BufReader<ArcRead>,
    }

    struct ArcRead(Arc<Stream>);
    impl std::io::Read for ArcRead {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            (&*self.0).read(buf)
        }
    }

    impl App {
        fn new(name: &str) -> App {
            let stream = Arc::new(connect(name).unwrap());
            App { reader: BufReader::new(ArcRead(stream.clone())), stream }
        }
        fn say(&self, line: &str) {
            (&*self.stream).write_all(line.as_bytes()).unwrap();
        }
        fn hear(&mut self) -> Option<Msg> {
            let mut line = String::new();
            match self.reader.read_line(&mut line) {
                Ok(0) | Err(_) => None,
                Ok(_) => Some(proto::parse(&line).unwrap()),
            }
        }
    }

    fn hello(app: &App) {
        app.say(&Msg::Hello { name: "Claude Code".into(), version: "2.1".into(), pid: 1 }.line());
    }

    #[test]
    fn an_app_says_hello_calls_and_gets_its_result() {
        let (name, server, rx) = start("talk");
        let mut app = App::new(&name);
        hello(&app);
        let Event::Hello { conn, name: who, version, exe } = rx.recv_timeout(WAIT).unwrap() else { panic!() };
        assert_eq!((who.as_str(), version.as_str()), ("Claude Code", "2.1"));
        assert!(!exe.is_empty(), "the program that connected, read by the browser, not said by the app");
        assert!(server.send(conn, Msg::Welcome { client_id: "c1".into() }));
        assert_eq!(app.hear(), Some(Msg::Welcome { client_id: "c1".into() }));
        app.say(&Msg::Call { id: "1".into(), tool: "read_page".into(), input: serde_json::json!({}) }.line());
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), Event::Call { conn, id: "1".into(), tool: "read_page".into(), input: serde_json::json!({}) });
        app.say(&Msg::Cancel { id: "1".into() }.line());
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), Event::Cancel { conn, id: "1".into() });
        server.send(conn, Msg::text("1", true, "page"));
        assert_eq!(app.hear(), Some(Msg::text("1", true, "page")));
        drop(app);
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), Event::Closed { conn });
        assert!(!server.send(conn, Msg::text("2", true, "late")), "gone");
    }

    #[test]
    fn a_malformed_line_ends_that_connection_only() {
        let (name, _server, rx) = start("bad");
        let mut bad = App::new(&name);
        hello(&bad);
        let Event::Hello { conn, .. } = rx.recv_timeout(WAIT).unwrap() else { panic!() };
        bad.say("{not json\n");
        let Some(Msg::Bye { reason }) = bad.hear() else { panic!() };
        assert!(reason.contains("Bad message"), "{reason}");
        assert_eq!(bad.hear(), None);
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), Event::Closed { conn });
        // The browser keeps listening.
        let good = App::new(&name);
        hello(&good);
        assert!(matches!(rx.recv_timeout(WAIT).unwrap(), Event::Hello { .. }));
    }

    #[test]
    fn an_oversized_line_is_refused() {
        let (name, _server, rx) = start("big");
        let mut app = App::new(&name);
        hello(&app);
        let Event::Hello { conn, .. } = rx.recv_timeout(WAIT).unwrap() else { panic!() };
        let huge = format!("{{\"type\":\"call\",\"id\":\"1\",\"tool\":\"type_text\",\"input\":{{\"text\":\"{}\"}}}}\n", "x".repeat(MAX_REQUEST + 10));
        let writer = app.stream.clone();
        // Written on its own thread: the browser stops reading partway.
        thread::spawn(move || {
            let _ = (&*writer).write_all(huge.as_bytes());
        });
        assert_eq!(app.hear(), Some(Msg::Bye { reason: TOO_LONG.into() }));
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), Event::Closed { conn });
        assert!(rx.recv_timeout(Duration::from_millis(200)).is_err(), "nothing from the huge line reached the browser");
    }

    #[test]
    fn nothing_before_hello_and_apps_cant_send_the_browsers_messages() {
        let (name, _server, rx) = start("order");
        let mut early = App::new(&name);
        early.say(&Msg::Call { id: "1".into(), tool: "read_page".into(), input: serde_json::json!({}) }.line());
        assert_eq!(early.hear(), Some(Msg::Bye { reason: HELLO_FIRST.into() }));
        assert!(matches!(rx.recv_timeout(WAIT).unwrap(), Event::Closed { .. }), "no call reached the browser");
        let mut sly = App::new(&name);
        hello(&sly);
        assert!(matches!(rx.recv_timeout(WAIT).unwrap(), Event::Hello { .. }));
        // An app can't welcome itself, or answer anything.
        sly.say(&Msg::Welcome { client_id: "me".into() }.line());
        assert!(matches!(sly.hear(), Some(Msg::Bye { .. })));
        assert!(matches!(rx.recv_timeout(WAIT).unwrap(), Event::Closed { .. }));
    }

    #[test]
    fn the_browser_can_end_a_connection_with_a_reason() {
        let (name, server, rx) = start("end");
        let mut app = App::new(&name);
        hello(&app);
        let Event::Hello { conn, .. } = rx.recv_timeout(WAIT).unwrap() else { panic!() };
        server.close(conn, "The user removed this app.");
        assert_eq!(app.hear(), Some(Msg::Bye { reason: "The user removed this app.".into() }));
        assert_eq!(app.hear(), None);
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), Event::Closed { conn });
    }

    #[test]
    fn two_apps_at_once_each_get_their_own_answers() {
        let (name, server, rx) = start("two");
        let mut a = App::new(&name);
        hello(&a);
        let Event::Hello { conn: ca, .. } = rx.recv_timeout(WAIT).unwrap() else { panic!() };
        let mut b = App::new(&name);
        hello(&b);
        let Event::Hello { conn: cb, .. } = rx.recv_timeout(WAIT).unwrap() else { panic!() };
        assert_ne!(ca, cb);
        server.send(cb, Msg::text("1", true, "for b"));
        server.send(ca, Msg::text("1", true, "for a"));
        assert_eq!(a.hear(), Some(Msg::text("1", true, "for a")));
        assert_eq!(b.hear(), Some(Msg::text("1", true, "for b")));
    }
}
