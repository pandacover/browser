//! The local channel between the running browser and an app's relay. No TCP port: nothing on
//! the network can reach it, and other users on the computer can't either.
//!
//! - **Windows:** a named pipe, `\\.\pipe\browser-<user SID>`, whose security descriptor lets
//!   only the current user in, that turns away remote clients (`PIPE_REJECT_REMOTE_CLIENTS`),
//!   and that the browser creates first (`FILE_FLAG_FIRST_PIPE_INSTANCE`, so another program
//!   can't sit on the name first). Reads and writes are overlapped, so one thread can wait for
//!   a line while another writes one. A relay checks that the pipe's server runs as the same
//!   user before saying anything.
//! - **macOS:** a Unix socket, `control.sock` in the profile, mode 0600; each side checks the
//!   other is the same user (`getpeereid`, the socket file's owner).
//!
//! A profile other than the default one (`BROWSER_USER_DATA`) gets a channel of its own.

use std::io::{self, Read, Write};

/// One end of a connection, shared by a reading and a writing thread (`&Stream` reads and
/// writes).
pub struct Stream {
    inner: imp::Stream,
}

impl Stream {
    /// The process at the other end (on the browser's side: the app's relay).
    pub fn peer_pid(&self) -> Option<u32> {
        self.inner.peer_pid()
    }

    /// End it: a read waiting in another thread returns, and the other side sees the end
    /// after what was already written.
    pub fn close(&self) {
        self.inner.close()
    }
}

impl Read for &Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.inner.read(buf)
    }
}

impl Write for &Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.inner.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub struct Listener {
    inner: imp::Listener,
}

impl Listener {
    /// Listen on `name` (`default_name()`, or a test's). Fails if another browser already does.
    pub fn bind(name: &str) -> io::Result<Listener> {
        Ok(Listener { inner: imp::Listener::bind(name)? })
    }

    /// The next app to connect (only the current user's processes get this far).
    pub fn accept(&self) -> io::Result<Stream> {
        Ok(Stream { inner: self.inner.accept()? })
    }
}

/// Connect to the browser listening on `name`. `NotFound` when none is.
pub fn connect(name: &str) -> io::Result<Stream> {
    Ok(Stream { inner: imp::connect(name)? })
}

/// This user's channel for this profile.
pub fn default_name() -> String {
    imp::default_name()
}

/// The program an app connected from: the connecting process, or, when that's this browser's
/// own executable (`browser --mcp` relaying for an app), the process that started it.
pub fn app_exe(pid: u32) -> String {
    let Some(exe) = imp::process_exe(pid) else { return String::new() };
    let own = std::env::current_exe().ok().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    let same = if cfg!(windows) { exe.eq_ignore_ascii_case(&own) } else { exe == own };
    if !same {
        return exe;
    }
    imp::parent_pid(pid).and_then(imp::process_exe).unwrap_or(exe)
}

/// A short tag for a profile folder that isn't the default one (`BROWSER_USER_DATA`): 8 hex
/// digits of its path's hash. (On macOS the socket is in the profile folder, so needs none.)
#[cfg(any(windows, test))]
fn profile_tag(dir: Option<&str>) -> Option<String> {
    use sha2::{Digest, Sha256};
    let dir = dir.filter(|d| !d.is_empty())?;
    let hash = Sha256::digest(dir.as_bytes());
    Some(hash[..4].iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(windows)]
#[path = "channel_win.rs"]
mod imp;

#[cfg(unix)]
#[path = "channel_unix.rs"]
mod imp;

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader},
        sync::Arc,
        thread,
        time::Duration,
    };

    /// A channel name of this test's own (never the user's browser's).
    pub(crate) fn test_name(tag: &str) -> String {
        imp::test_name(tag)
    }

    fn pair(tag: &str) -> (Listener, Arc<Stream>, Arc<Stream>) {
        let name = test_name(tag);
        let l = Listener::bind(&name).unwrap();
        let client = thread::spawn(move || connect(&name).unwrap());
        let server = l.accept().unwrap();
        (l, Arc::new(server), Arc::new(client.join().unwrap()))
    }

    #[test]
    fn lines_go_both_ways_while_a_read_waits() {
        let (_l, server, client) = pair("both");
        // The server waits for a line on one thread…
        let s = server.clone();
        let reader = thread::spawn(move || {
            let mut r = BufReader::new(&*s);
            let mut line = String::new();
            r.read_line(&mut line).unwrap();
            line
        });
        thread::sleep(Duration::from_millis(50));
        // …while another writes on the same connection (a result while the next call is awaited).
        (&*server).write_all(b"result\n").unwrap();
        let mut line = String::new();
        BufReader::new(&*client).read_line(&mut line).unwrap();
        assert_eq!(line, "result\n");
        (&*client).write_all(b"call\n").unwrap();
        assert_eq!(reader.join().unwrap(), "call\n");
    }

    #[test]
    fn the_browser_sees_which_process_connected() {
        let (_l, server, client) = pair("peer");
        assert_eq!(server.peer_pid(), Some(std::process::id()));
        assert!(client.peer_pid().is_some());
        // This test's own executable isn't the browser's relay: it's the app.
        let exe = app_exe(std::process::id());
        assert!(!exe.is_empty());
    }

    #[test]
    fn only_one_browser_listens_on_a_name() {
        let name = test_name("first");
        let _l = Listener::bind(&name).unwrap();
        assert!(Listener::bind(&name).is_err(), "a second listener (or a squatter) is refused");
    }

    #[test]
    fn nothing_listening_is_not_found() {
        let err = connect(&test_name("nobody")).err().expect("nothing there");
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn closing_ends_a_waiting_read_and_the_other_side_gets_what_was_written() {
        let (_l, server, client) = pair("close");
        let s = server.clone();
        let reader = thread::spawn(move || {
            let mut buf = [0u8; 16];
            (&*s).read(&mut buf).unwrap_or(0)
        });
        thread::sleep(Duration::from_millis(50));
        (&*server).write_all(b"bye\n").unwrap();
        server.close();
        assert_eq!(reader.join().unwrap(), 0, "the waiting read returns");
        drop(server);
        let mut all = String::new();
        let _ = BufReader::new(&*client).read_to_string(&mut all);
        assert_eq!(all, "bye\n", "the app still gets the last line, then the end");
    }

    #[test]
    fn two_apps_at_once() {
        let name = test_name("two");
        let l = Listener::bind(&name).unwrap();
        let n = name.clone();
        let a = thread::spawn(move || connect(&n).unwrap());
        let s1 = l.accept().unwrap();
        let n = name.clone();
        let b = thread::spawn(move || connect(&n).unwrap());
        let s2 = l.accept().unwrap();
        let (a, b) = (a.join().unwrap(), b.join().unwrap());
        (&s1).write_all(b"one\n").unwrap();
        (&s2).write_all(b"two\n").unwrap();
        let mut la = String::new();
        let mut lb = String::new();
        BufReader::new(&a).read_line(&mut la).unwrap();
        BufReader::new(&b).read_line(&mut lb).unwrap();
        assert_eq!((la.as_str(), lb.as_str()), ("one\n", "two\n"));
    }

    #[test]
    fn only_this_user_on_this_computer_can_connect() {
        let name = test_name("local");
        let l = Listener::bind(&name).unwrap();
        let check = imp::access_report(&l.inner);
        assert!(check.only_current_user, "{check:?}");
        assert!(check.local_only, "{check:?}");
    }

    #[test]
    fn each_profile_has_its_own_channel() {
        assert_eq!(profile_tag(None), None);
        assert_eq!(profile_tag(Some("")), None);
        let a = profile_tag(Some(r"C:\Temp\one")).unwrap();
        assert_eq!(a.len(), 8);
        assert_ne!(Some(a), profile_tag(Some(r"C:\Temp\two")));
        assert!(!default_name().is_empty());
    }
}
