//! macOS: a Unix socket, `control.sock` in the profile folder, mode 0600 (see `channel.rs`).
//! Both sides check the other runs as the same user: the browser with `getpeereid`, a relay by
//! the socket file's owner.

use std::{
    ffi::{c_int, c_void},
    io::{self, Read, Write},
    net::Shutdown,
    os::unix::{
        fs::{MetadataExt, PermissionsExt},
        io::AsRawFd,
        net::{UnixListener, UnixStream},
    },
    path::PathBuf,
};

unsafe extern "C" {
    fn getpeereid(fd: c_int, euid: *mut u32, egid: *mut u32) -> c_int;
    fn geteuid() -> u32;
    fn getsockopt(fd: c_int, level: c_int, name: c_int, value: *mut c_void, len: *mut u32) -> c_int;
    fn proc_pidpath(pid: c_int, buf: *mut c_void, size: u32) -> c_int;
    fn proc_pidinfo(pid: c_int, flavor: c_int, arg: u64, buf: *mut c_void, size: c_int) -> c_int;
}

/// `SOL_LOCAL` and `LOCAL_PEERPID` (sys/un.h).
const SOL_LOCAL: c_int = 0;
const LOCAL_PEERPID: c_int = 2;
/// `PROC_PIDTBSDINFO` and the size of `struct proc_bsdinfo`, whose `pbi_ppid` is at byte 16.
const PROC_PIDTBSDINFO: c_int = 3;
const BSDINFO_SIZE: usize = 136;
const PPID_AT: usize = 16;

pub struct Stream {
    s: UnixStream,
    peer: Option<u32>,
}

impl Stream {
    pub fn peer_pid(&self) -> Option<u32> {
        self.peer
    }

    pub fn close(&self) {
        let _ = self.s.shutdown(Shutdown::Both);
    }

    pub fn read(&self, buf: &mut [u8]) -> io::Result<usize> {
        match (&self.s).read(buf) {
            Err(e) if e.kind() == io::ErrorKind::ConnectionReset => Ok(0),
            r => r,
        }
    }

    pub fn write(&self, buf: &[u8]) -> io::Result<usize> {
        (&self.s).write(buf)
    }
}

fn peer_pid(s: &UnixStream) -> Option<u32> {
    let mut pid: c_int = 0;
    let mut len = size_of::<c_int>() as u32;
    let r = unsafe { getsockopt(s.as_raw_fd(), SOL_LOCAL, LOCAL_PEERPID, (&mut pid as *mut c_int).cast(), &mut len) };
    (r == 0 && pid > 0).then_some(pid as u32)
}

fn peer_uid(s: &UnixStream) -> Option<u32> {
    let (mut uid, mut gid) = (0u32, 0u32);
    (unsafe { getpeereid(s.as_raw_fd(), &mut uid, &mut gid) } == 0).then_some(uid)
}

pub struct Listener {
    l: UnixListener,
    path: PathBuf,
}

impl Listener {
    pub fn bind(name: &str) -> io::Result<Listener> {
        let path = PathBuf::from(name);
        if path.exists() {
            // Another browser listening there: leave it. A file left by one that quit: replace it.
            if UnixStream::connect(&path).is_ok() {
                return Err(io::ErrorKind::AddrInUse.into());
            }
            std::fs::remove_file(&path)?;
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let l = UnixListener::bind(&path)?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        Ok(Listener { l, path })
    }

    pub fn accept(&self) -> io::Result<Stream> {
        let me = unsafe { geteuid() };
        loop {
            let (s, _) = self.l.accept()?;
            // Only this user (the file's mode keeps others out; this checks again).
            if peer_uid(&s) != Some(me) {
                continue;
            }
            let peer = peer_pid(&s);
            return Ok(Stream { s, peer });
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

pub fn connect(name: &str) -> io::Result<Stream> {
    let path = PathBuf::from(name);
    // NotFound: no browser has made it.
    let meta = std::fs::metadata(&path)?;
    // Only talk to a socket this same user made.
    if meta.uid() != unsafe { geteuid() } {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "the channel isn't this user's browser"));
    }
    let s = match UnixStream::connect(&path) {
        Ok(s) => s,
        // A file left by a browser that quit.
        Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => return Err(io::ErrorKind::NotFound.into()),
        Err(e) => return Err(e),
    };
    let peer = peer_pid(&s);
    Ok(Stream { s, peer })
}

pub fn default_name() -> String {
    crate::session::user_data_dir().join("control.sock").to_string_lossy().into_owned()
}

pub fn process_exe(pid: u32) -> Option<String> {
    let mut buf = vec![0u8; 4096];
    let n = unsafe { proc_pidpath(pid as c_int, buf.as_mut_ptr().cast(), buf.len() as u32) };
    (n > 0).then(|| String::from_utf8_lossy(&buf[..n as usize]).into_owned())
}

pub fn parent_pid(pid: u32) -> Option<u32> {
    let mut info = [0u8; BSDINFO_SIZE];
    let n = unsafe { proc_pidinfo(pid as c_int, PROC_PIDTBSDINFO, 0, info.as_mut_ptr().cast(), BSDINFO_SIZE as c_int) };
    if n as usize != BSDINFO_SIZE {
        return None;
    }
    let ppid = u32::from_ne_bytes(info[PPID_AT..PPID_AT + 4].try_into().ok()?);
    (ppid > 0).then_some(ppid)
}

#[cfg(test)]
pub fn test_name(tag: &str) -> String {
    std::env::temp_dir().join(format!("browser-test-{}-{tag}.sock", std::process::id())).to_string_lossy().into_owned()
}

#[cfg(test)]
#[derive(Debug)]
pub struct Access {
    pub only_current_user: bool,
    pub local_only: bool,
}

/// The socket file's mode and owner; a Unix socket is never reachable from the network.
#[cfg(test)]
pub fn access_report(l: &Listener) -> Access {
    let meta = std::fs::metadata(&l.path).unwrap();
    Access { only_current_user: meta.mode() & 0o077 == 0 && meta.uid() == unsafe { geteuid() }, local_only: true }
}
