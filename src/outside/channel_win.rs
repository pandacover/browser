//! Windows: a named pipe (see `channel.rs`). Every handle is opened for overlapped I/O, and each
//! read or write waits on its own event, so a thread waiting for the next line never holds up
//! one writing a result.

use std::{
    io,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use windows::{
    Win32::{
        Foundation::{
            CloseHandle, ERROR_BROKEN_PIPE, ERROR_FILE_NOT_FOUND, ERROR_IO_PENDING, ERROR_NO_DATA, ERROR_OPERATION_ABORTED,
            ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, ERROR_PIPE_NOT_CONNECTED, GENERIC_READ, GENERIC_WRITE, HANDLE, HLOCAL, LocalFree,
            WIN32_ERROR,
        },
        Security::{
            Authorization::{ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1},
            GetTokenInformation, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
        },
        Storage::FileSystem::{
            CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, FILE_SHARE_NONE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX, ReadFile,
            SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT, WriteFile,
        },
        System::{
            Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS},
            IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
            Pipes::{
                ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeClientProcessId, GetNamedPipeServerProcessId, PIPE_READMODE_BYTE,
                PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT, WaitNamedPipeW,
            },
            Threading::{CreateEventW, GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW},
        },
    },
    core::{HSTRING, PCWSTR, PWSTR},
};

const BUFFER: u32 = 64 * 1024;

/// A handle closed when dropped.
struct Handle(HANDLE);

// Kernel handles may be used from any thread.
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn win_err(e: windows::core::Error) -> io::Error {
    let code = e.code().0 as u32;
    // HRESULT_FROM_WIN32: the Win32 code is the low word.
    if code & 0xFFFF_0000 == 0x8007_0000 { io::Error::from_raw_os_error((code & 0xFFFF) as i32) } else { io::Error::other(e) }
}

fn is(e: &windows::core::Error, code: WIN32_ERROR) -> bool {
    e.code() == code.to_hresult()
}

/// Start an overlapped operation and wait for it to finish. Returns the bytes moved.
fn overlapped(h: HANDLE, start: impl FnOnce(*mut OVERLAPPED) -> windows::core::Result<()>) -> windows::core::Result<u32> {
    let event = Handle(unsafe { CreateEventW(None, true, false, PCWSTR::null()) }?);
    let mut ov = OVERLAPPED { hEvent: event.0, ..Default::default() };
    if let Err(e) = start(&mut ov) {
        if !is(&e, ERROR_IO_PENDING) {
            return Err(e);
        }
    }
    let mut n = 0u32;
    unsafe { GetOverlappedResult(h, &ov, &mut n, true) }?;
    Ok(n)
}

pub struct Stream {
    h: Handle,
    peer: Option<u32>,
    closed: AtomicBool,
}

impl Stream {
    pub fn peer_pid(&self) -> Option<u32> {
        self.peer
    }

    pub fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        unsafe {
            let _ = CancelIoEx(self.h.0, None);
        }
    }

    pub fn read(&self, buf: &mut [u8]) -> io::Result<usize> {
        if self.closed.load(Ordering::SeqCst) || buf.is_empty() {
            return Ok(0);
        }
        let h = self.h.0;
        match overlapped(h, |ov| unsafe { ReadFile(h, Some(buf), None, Some(ov)) }) {
            Ok(n) => Ok(n as usize),
            // The other side went, or this side was closed: the end.
            Err(e) if [ERROR_BROKEN_PIPE, ERROR_PIPE_NOT_CONNECTED, ERROR_OPERATION_ABORTED, ERROR_NO_DATA].iter().any(|&c| is(&e, c)) => Ok(0),
            Err(e) => Err(win_err(e)),
        }
    }

    pub fn write(&self, buf: &[u8]) -> io::Result<usize> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        let h = self.h.0;
        match overlapped(h, |ov| unsafe { WriteFile(h, Some(buf), None, Some(ov)) }) {
            Ok(n) => Ok(n as usize),
            Err(e) if [ERROR_BROKEN_PIPE, ERROR_PIPE_NOT_CONNECTED, ERROR_NO_DATA, ERROR_OPERATION_ABORTED].iter().any(|&c| is(&e, c)) => {
                Err(io::ErrorKind::BrokenPipe.into())
            }
            Err(e) => Err(win_err(e)),
        }
    }
}

/// A security descriptor from `LocalAlloc`, freed when dropped.
struct Descriptor(PSECURITY_DESCRIPTOR);

unsafe impl Send for Descriptor {}
unsafe impl Sync for Descriptor {}

impl Drop for Descriptor {
    fn drop(&mut self) {
        unsafe {
            let _ = LocalFree(Some(HLOCAL(self.0.0)));
        }
    }
}

pub struct Listener {
    name: HSTRING,
    sd: Descriptor,
    sid: String,
    /// The instance waiting for the next app.
    next: Mutex<Option<Handle>>,
}

impl Listener {
    pub fn bind(name: &str) -> io::Result<Listener> {
        let sid = current_sid().ok_or_else(|| io::Error::other("can't read this user's id"))?;
        // Only this user, nobody else (not even administrators or the system), full access.
        let sddl = HSTRING::from(format!("D:P(A;;GA;;;{sid})"));
        let mut sd = PSECURITY_DESCRIPTOR::default();
        unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(&sddl, SDDL_REVISION_1, &mut sd, None) }.map_err(win_err)?;
        let l = Listener { name: HSTRING::from(name), sd: Descriptor(sd), sid, next: Mutex::new(None) };
        let first = l.instance(true)?;
        *l.next.lock().unwrap() = Some(first);
        Ok(l)
    }

    fn instance(&self, first: bool) -> io::Result<Handle> {
        let sa = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.sd.0.0,
            bInheritHandle: false.into(),
        };
        let mut open = PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED;
        if first {
            // Fails if anyone else made a pipe of this name first.
            open |= FILE_FLAG_FIRST_PIPE_INSTANCE;
        }
        let mode = PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS;
        let h = unsafe { CreateNamedPipeW(&self.name, open, mode, PIPE_UNLIMITED_INSTANCES, BUFFER, BUFFER, 0, Some(&sa)) };
        if h.is_invalid() { Err(io::Error::last_os_error()) } else { Ok(Handle(h)) }
    }

    pub fn accept(&self) -> io::Result<Stream> {
        loop {
            let taken = self.next.lock().unwrap().take();
            let h = match taken {
                Some(h) => h,
                None => self.instance(false)?,
            };
            let connected = match overlapped(h.0, |ov| unsafe { ConnectNamedPipe(h.0, Some(ov)) }) {
                Ok(_) => true,
                Err(e) if is(&e, ERROR_PIPE_CONNECTED) => true,
                // Connected and gone already.
                Err(e) if is(&e, ERROR_NO_DATA) => false,
                Err(e) => return Err(win_err(e)),
            };
            // The next app finds an instance waiting.
            *self.next.lock().unwrap() = Some(self.instance(false)?);
            if !connected {
                continue;
            }
            let mut pid = 0u32;
            let peer = unsafe { GetNamedPipeClientProcessId(h.0, &mut pid) }.ok().map(|_| pid);
            // The descriptor already keeps others out; this checks again.
            if peer.and_then(process_sid).as_deref() != Some(self.sid.as_str()) {
                continue;
            }
            return Ok(Stream { h, peer, closed: AtomicBool::new(false) });
        }
    }
}

pub fn connect(name: &str) -> io::Result<Stream> {
    let wide = HSTRING::from(name);
    let mut tries = 0;
    let h = loop {
        let access = (GENERIC_READ | GENERIC_WRITE).0;
        // SECURITY_IDENTIFICATION: the browser can tell who connected, but can't act as them.
        let flags = FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION;
        match unsafe { CreateFileW(&wide, access, FILE_SHARE_NONE, None, OPEN_EXISTING, flags, None) } {
            Ok(h) => break Handle(h),
            Err(e) if is(&e, ERROR_PIPE_BUSY) && tries < 5 => {
                tries += 1;
                let _ = unsafe { WaitNamedPipeW(&wide, 2000) };
            }
            Err(e) if is(&e, ERROR_FILE_NOT_FOUND) => return Err(io::ErrorKind::NotFound.into()),
            Err(e) => return Err(win_err(e)),
        }
    };
    let mut pid = 0u32;
    let peer = unsafe { GetNamedPipeServerProcessId(h.0, &mut pid) }.ok().map(|_| pid);
    // Only talk to a browser run by this same user (not a program sitting on the name).
    if peer.and_then(process_sid) != current_sid() {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "the channel isn't this user's browser"));
    }
    Ok(Stream { h, peer, closed: AtomicBool::new(false) })
}

pub fn default_name() -> String {
    let sid = current_sid().unwrap_or_else(|| "user".into());
    let tag = super::profile_tag(std::env::var("BROWSER_USER_DATA").ok().as_deref());
    match tag {
        Some(t) => format!(r"\\.\pipe\browser-{sid}-{t}"),
        None => format!(r"\\.\pipe\browser-{sid}"),
    }
}

/// The user a process runs as (its SID, as text).
fn token_sid(process: HANDLE) -> Option<String> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(process, TOKEN_QUERY, &mut token).ok()?;
        let token = Handle(token);
        let mut len = 0u32;
        let _ = GetTokenInformation(token.0, TokenUser, None, 0, &mut len);
        let mut buf = vec![0u64; (len as usize).div_ceil(8).max(1)];
        GetTokenInformation(token.0, TokenUser, Some(buf.as_mut_ptr().cast()), len, &mut len).ok()?;
        let user = &*(buf.as_ptr() as *const TOKEN_USER);
        sid_text(user.User.Sid)
    }
}

/// The caller keeps the SID returned by Windows alive for this conversion.
unsafe fn sid_text(sid: PSID) -> Option<String> {
    let mut text = PWSTR::null();
    unsafe {
        ConvertSidToStringSidW(sid, &mut text).ok()?;
        let s = text.to_string().ok();
        let _ = LocalFree(Some(HLOCAL(text.0.cast())));
        s
    }
}

fn current_sid() -> Option<String> {
    token_sid(unsafe { GetCurrentProcess() })
}

fn process_sid(pid: u32) -> Option<String> {
    let h = Handle(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?);
    token_sid(h.0)
}

pub fn process_exe(pid: u32) -> Option<String> {
    let h = Handle(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?);
    let mut buf = vec![0u16; 1024];
    let mut len = buf.len() as u32;
    unsafe { QueryFullProcessImageNameW(h.0, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len) }.ok()?;
    Some(String::from_utf16_lossy(&buf[..len as usize]))
}

pub fn parent_pid(pid: u32) -> Option<u32> {
    let snap = Handle(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }.ok()?);
    let mut e = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
    unsafe { Process32FirstW(snap.0, &mut e) }.ok()?;
    loop {
        if e.th32ProcessID == pid {
            return Some(e.th32ParentProcessID).filter(|&p| p != 0);
        }
        unsafe { Process32NextW(snap.0, &mut e) }.ok()?;
    }
}

#[cfg(test)]
pub fn test_name(tag: &str) -> String {
    format!(r"\\.\pipe\browser-test-{}-{tag}", std::process::id())
}

#[cfg(test)]
#[derive(Debug)]
pub struct Access {
    pub only_current_user: bool,
    pub local_only: bool,
}

/// Every entry grants the expected user, and there's at least one.
#[cfg(test)]
fn grants_only(sddl: &str, sid: &str) -> bool {
    let aces: Vec<&str> = sddl.split('(').skip(1).map(|a| a.trim_end_matches(')')).collect();
    !aces.is_empty() && aces.iter().all(|ace| {
        ace.starts_with("A;") && ace.rsplit(';').next().is_some_and(|trustee| trustee == sid || trustee_sid(trustee).as_deref() == Some(sid))
    })
}

/// Windows can render well-known trustees as SDDL aliases. Resolve them before comparing.
#[cfg(test)]
fn trustee_sid(trustee: &str) -> Option<String> {
    use windows::Win32::Security::Authorization::ConvertStringSidToSidW;

    let mut sid = PSID::default();
    unsafe {
        ConvertStringSidToSidW(&HSTRING::from(trustee), &mut sid).ok()?;
        let text = sid_text(sid);
        let _ = LocalFree(Some(HLOCAL(sid.0)));
        text
    }
}

#[cfg(test)]
#[test]
fn pipe_access_check_accepts_equivalent_sid_notation() {
    let system = "S-1-5-18";
    assert!(grants_only("D:P(A;;GA;;;SY)", system));
    assert!(grants_only("D:P(A;;GA;;;S-1-5-18)", system));
    assert!(!grants_only("D:P(A;;GA;;;SY)(A;;GR;;;BA)", system));
    assert!(!grants_only("D:P", system));
}

/// Who the pipe lets in (its DACL as SDDL), and whether a network path reaches it.
#[cfg(test)]
pub fn access_report(l: &Listener) -> Access {
    use windows::Win32::Security::{
        Authorization::{ConvertSecurityDescriptorToStringSecurityDescriptorW, GetSecurityInfo, SE_KERNEL_OBJECT},
        DACL_SECURITY_INFORMATION,
    };
    let guard = l.next.lock().unwrap();
    let h = guard.as_ref().unwrap().0;
    let sddl = unsafe {
        let mut sd = PSECURITY_DESCRIPTOR::default();
        let r = GetSecurityInfo(h, SE_KERNEL_OBJECT, DACL_SECURITY_INFORMATION, None, None, None, None, Some(&mut sd));
        assert!(r.is_ok(), "{r:?}");
        let mut text = PWSTR::null();
        ConvertSecurityDescriptorToStringSecurityDescriptorW(sd, SDDL_REVISION_1, DACL_SECURITY_INFORMATION, &mut text, None).unwrap();
        let s = text.to_string().unwrap();
        let _ = LocalFree(Some(HLOCAL(text.0.cast())));
        let _ = LocalFree(Some(HLOCAL(sd.0)));
        s
    };
    let only_current_user = grants_only(&sddl, &l.sid);
    // The same pipe by a network path (\\localhost\pipe\…) is turned away.
    let net = l.name.to_string().replacen(r"\\.\", r"\\localhost\", 1);
    let wide = HSTRING::from(net);
    let opened = unsafe { CreateFileW(&wide, (GENERIC_READ | GENERIC_WRITE).0, FILE_SHARE_NONE, None, OPEN_EXISTING, FILE_FLAG_OVERLAPPED, None) };
    let local_only = opened.is_err();
    drop(opened.map(Handle));
    Access { only_current_user, local_only }
}
