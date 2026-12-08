//! The profile's session and library share one ordered writer. Each file has one pending
//! snapshot, so slow storage cannot build up a queue of obsolete browser state.

use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use crate::{
    library::Library,
    session::{self, Session},
};

const RETRY: Duration = Duration::from_secs(2);
const SESSION: usize = 0;
const LIBRARY: usize = 1;
const NAMES: [&str; 2] = ["session.json", "library.json"];

fn read(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

fn parsed<T>(bytes: &[u8], parse: impl FnOnce(&str) -> Option<T>) -> Option<T> {
    parse(std::str::from_utf8(bytes).ok()?)
}

fn backup(path: &Path) -> PathBuf {
    path.with_extension("json.bak")
}

fn load<T>(path: &Path, parse: fn(&str) -> Option<T>) -> (Option<T>, Option<String>) {
    let issue = match read(path) {
        Ok(Some(bytes)) => match parsed(&bytes, parse) {
            Some(value) => return (Some(value), None),
            None => Some("contains invalid data".to_string()),
        },
        Ok(None) => None,
        Err(err) => Some(err.to_string()),
    };
    let fallback = match read(&backup(path)) {
        Ok(None) => Ok(None),
        Ok(Some(bytes)) => parsed(&bytes, parse).map(Some).ok_or_else(|| "The backup contains invalid data.".to_string()),
        Err(err) => Err(format!("Couldn’t read the backup. {err}")),
    };
    if issue.is_none() && matches!(fallback, Ok(None)) {
        return (None, None);
    }
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let mut message = format!("Couldn’t load {name}. {}.", issue.as_deref().unwrap_or("The file is missing"));
    match fallback {
        Ok(Some(value)) => {
            message.push_str(" Loaded the last good backup.");
            (Some(value), Some(message))
        }
        Ok(None) => (None, Some(message)),
        Err(err) => (None, Some(format!("{message} {err}"))),
    }
}

fn token() -> io::Result<u64> {
    getrandom::u64().map_err(io::Error::other)
}

#[cfg(windows)]
fn replace(from: &Path, to: &Path) -> io::Result<()> {
    use windows::{
        Win32::Storage::FileSystem::{MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW},
        core::HSTRING,
    };
    unsafe {
        MoveFileExW(&HSTRING::from(from.as_os_str()), &HSTRING::from(to.as_os_str()), MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)
    }
    .map_err(io::Error::other)
}

#[cfg(target_os = "macos")]
fn replace(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::{fd::AsRawFd, raw::c_int};

    unsafe extern "C" {
        fn fsync(fd: c_int) -> c_int;
    }

    fs::rename(from, to)?;
    let dir = fs::File::open(to.parent().expect("profile directory"))?;
    // File::sync_all uses F_FULLFSYNC on macOS. Use fsync for the directory entry.
    loop {
        if unsafe { fsync(dir.as_raw_fd()) } == 0 {
            return Ok(());
        }
        let err = io::Error::last_os_error();
        if err.kind() != io::ErrorKind::Interrupted {
            return Err(err);
        }
    }
}

fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = path.with_extension(format!("json.{:016x}.tmp", token()?));
    let mut file = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
    let written = file.write_all(bytes).and_then(|_| file.sync_all());
    drop(file);
    let result = written.and_then(|()| replace(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

/// Read errors leave the existing file untouched. A readable but invalid file is moved to
/// a unique sibling before it can be replaced, even if neither copy could be restored.
fn take_good(path: &Path, valid: impl Fn(&str) -> bool, preserve: bool) -> io::Result<Option<Vec<u8>>> {
    let Some(bytes) = read(path)? else { return Ok(None) };
    let good = parsed(&bytes, |text| valid(text).then_some(())).is_some();
    if preserve || !good {
        let damaged = path.with_file_name(format!("{}.bad.{:016x}", path.file_name().unwrap_or_default().to_string_lossy(), token()?));
        replace(path, &damaged)?;
    }
    Ok(good.then_some(bytes))
}

fn save(path: &Path, bytes: &[u8], valid: impl Fn(&str) -> bool, preserve: &mut bool) -> io::Result<()> {
    let backup = backup(path);
    let previous = take_good(path, &valid, *preserve)?;
    *preserve = false;
    let previous_backup = take_good(&backup, &valid, false)?;
    if let Some(previous) = previous {
        write(&backup, &previous)?;
    } else if previous_backup.is_none() {
        write(&backup, bytes)?;
    }
    write(path, bytes)
}

enum Snapshot {
    Session(Box<Session>),
    Library(Library),
}

impl Snapshot {
    fn save(&self, path: &Path, preserve: &mut bool) -> io::Result<()> {
        match self {
            Self::Session(value) => save(path, session::serialize(value).to_string().as_bytes(), |s| session::parse(s).is_some(), preserve),
            Self::Library(value) => save(path, value.to_json().as_bytes(), |s| Library::parse(s).is_some(), preserve),
        }
    }
}

#[derive(Default)]
struct Slot {
    submitted: u64,
    saved: u64,
    failed: u64,
    error: Option<String>,
    pending: Option<(u64, Snapshot)>,
    retry_at: Option<Instant>,
}

impl Slot {
    fn queue(&mut self, snapshot: Snapshot) {
        self.submitted += 1;
        self.pending = Some((self.submitted, snapshot));
    }

    fn take_ready(&mut self, now: Instant) -> Option<(u64, Snapshot)> {
        if self.retry_at.is_some_and(|at| at > now) {
            return None;
        }
        self.retry_at = None;
        self.pending.take()
    }

    fn complete(&mut self, generation: u64, snapshot: Snapshot, result: io::Result<()>) {
        match result {
            Ok(()) => {
                self.saved = generation;
                self.error = None;
            }
            Err(err) => {
                self.failed = generation;
                self.error = Some(err.to_string());
                self.pending.get_or_insert((generation, snapshot));
                self.retry_at = Some(Instant::now() + RETRY);
            }
        }
    }
}

#[derive(Default)]
struct Queue {
    slots: [Slot; 2],
    stop: bool,
}

type Shared = (Mutex<Queue>, Condvar);

pub(super) struct Writer {
    shared: Arc<Shared>,
    worker: Option<JoinHandle<()>>,
}

pub(super) struct Loaded {
    pub session: Option<Session>,
    pub library: Library,
    pub session_issue: Option<String>,
    pub library_issue: Option<String>,
}

impl Writer {
    pub fn open(dir: PathBuf) -> io::Result<(Self, Loaded)> {
        let (session, session_issue) = load(&dir.join(NAMES[SESSION]), session::parse);
        let (library, library_issue) = load(&dir.join(NAMES[LIBRARY]), Library::parse);
        let shared = Arc::new(Shared::default());
        let queue = shared.clone();
        // Keep an unreadable startup snapshot even if it becomes available before autosave.
        let preserve = [session_issue.is_some(), library_issue.is_some()];
        let worker = thread::Builder::new().name("browser-storage".into()).spawn(move || run(&dir, &queue, preserve))?;
        Ok((Self { shared, worker: Some(worker) }, Loaded { session, session_issue, library_issue, library: library.unwrap_or_default() }))
    }

    pub fn session(&self, snapshot: Session) {
        self.queue(SESSION, Snapshot::Session(Box::new(snapshot)));
    }

    pub fn library(&self, snapshot: Library) {
        self.queue(LIBRARY, Snapshot::Library(snapshot));
    }

    fn queue(&self, file: usize, snapshot: Snapshot) {
        self.shared.0.lock().unwrap().slots[file].queue(snapshot);
        self.shared.1.notify_one();
    }

    pub fn error(&self) -> Option<String> {
        error(&self.shared.0.lock().unwrap())
    }

    /// Make one immediate attempt for each outstanding file and wait for its generation.
    /// Normal autosave retries with a delay and never waits for a disk write on the UI thread.
    pub fn flush(&self) -> Result<(), String> {
        let (lock, ready) = &*self.shared;
        let mut queue = lock.lock().unwrap();
        for slot in &mut queue.slots {
            slot.retry_at = None;
            slot.failed = 0;
        }
        ready.notify_one();
        let queue = ready.wait_while(queue, |queue| queue.slots.iter().any(|slot| slot.submitted > slot.saved.max(slot.failed))).unwrap();
        error(&queue).map_or(Ok(()), Err)
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        self.shared.0.lock().unwrap().stop = true;
        self.shared.1.notify_one();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn error(queue: &Queue) -> Option<String> {
    let errors: Vec<_> = queue
        .slots
        .iter()
        .zip(NAMES)
        .filter_map(|(slot, file)| slot.error.as_ref().map(|err| format!("Couldn’t save {file}. {err}")))
        .collect();
    (!errors.is_empty()).then(|| errors.join(" "))
}

fn run(dir: &Path, shared: &Shared, mut preserve: [bool; 2]) {
    let (lock, changed) = shared;
    let paths = NAMES.map(|name| dir.join(name));
    loop {
        let mut queue = lock.lock().unwrap();
        let jobs = loop {
            if queue.stop {
                return;
            }
            let now = Instant::now();
            let jobs = queue.slots.each_mut().map(|slot| slot.take_ready(now));
            if jobs.iter().any(Option::is_some) {
                break jobs;
            }
            queue = match queue.slots.iter().filter_map(|slot| slot.retry_at).min() {
                Some(at) => changed.wait_timeout(queue, at.saturating_duration_since(now)).unwrap().0,
                None => changed.wait(queue).unwrap(),
            };
        };
        drop(queue);
        for (i, job) in jobs.into_iter().enumerate() {
            let Some((generation, snapshot)) = job else { continue };
            let result = fs::create_dir_all(dir).and_then(|()| snapshot.save(&paths[i], &mut preserve[i]));
            lock.lock().unwrap().slots[i].complete(generation, snapshot, result);
            changed.notify_all();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::Page;

    struct Profile(PathBuf);

    impl Profile {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("browser-storage-test-{:016x}", token().unwrap()));
            fs::create_dir(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for Profile {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn state(width: i32) -> Session {
        session::parse(&format!(r#"{{"version":2,"tabs":[],"spaces":[{{"name":"Work"}}],"sidebarWidth":{width}}}"#)).unwrap()
    }

    #[test]
    fn corrupted_session_and_library_recover_and_preserve_the_original_bytes() {
        let profile = Profile::new();
        let paths = NAMES.map(|name| profile.0.join(name));
        let (writer, _) = Writer::open(profile.0.clone()).unwrap();
        let mut library = Library::default();
        library.toggle_bookmark(Page::new("https://before.example/", "Before", ""));
        writer.library(library.clone());
        writer.session(state(250));
        writer.flush().unwrap();

        library.toggle_bookmark(Page::new("https://after.example/", "After", ""));
        writer.library(library);
        writer.session(state(300));
        writer.flush().unwrap();
        drop(writer);

        let damage = b"{\"incomplete\": \xff";
        for path in &paths {
            fs::write(path, damage).unwrap();
        }
        let (writer, loaded) = Writer::open(profile.0.clone()).unwrap();
        let restored = loaded.session.unwrap();
        assert_eq!(restored.spaces[0].name, "Work");
        assert_eq!(restored.sidebar_width, Some(250));
        assert!(loaded.library.is_bookmarked("https://before.example/"));
        assert!(!loaded.library.is_bookmarked("https://after.example/"));
        assert!(loaded.session_issue.unwrap().contains("Loaded the last good backup"));
        assert!(loaded.library_issue.unwrap().contains("Loaded the last good backup"));
        writer.session(restored);
        writer.library(loaded.library);
        writer.flush().unwrap();

        for name in NAMES {
            let preserved = fs::read_dir(&profile.0)
                .unwrap()
                .flatten()
                .find(|entry| entry.file_name().to_string_lossy().starts_with(&format!("{name}.bad.")))
                .unwrap();
            assert_eq!(fs::read(preserved.path()).unwrap(), damage);
        }
    }

    #[test]
    fn flush_reports_write_failure_and_retries_the_latest_snapshot() {
        let profile = Profile::new();
        let path = profile.0.join(NAMES[SESSION]);
        let (writer, _) = Writer::open(profile.0.clone()).unwrap();
        fs::create_dir(&path).unwrap();
        writer.session(state(240));
        assert!(writer.flush().unwrap_err().contains("session.json"));
        assert!(path.is_dir());

        writer.session(state(300));
        writer.session(state(360));
        fs::remove_dir(&path).unwrap();
        writer.flush().unwrap();
        assert_eq!(load(&path, session::parse).0.unwrap().sidebar_width, Some(360));
        assert!(writer.error().is_none());
    }

    #[test]
    fn initially_unreadable_data_is_set_aside_when_access_returns() {
        let profile = Profile::new();
        let path = profile.0.join(NAMES[SESSION]);
        fs::create_dir(&path).unwrap();
        let (writer, loaded) = Writer::open(profile.0.clone()).unwrap();
        assert!(loaded.session_issue.is_some());
        writer.session(state(240));
        assert!(writer.flush().is_err());

        fs::remove_dir(&path).unwrap();
        let recovered = session::serialize(&state(420)).to_string();
        fs::write(&path, &recovered).unwrap();
        writer.flush().unwrap();
        writer.session(state(300));
        writer.flush().unwrap();

        let preserved = fs::read_dir(&profile.0)
            .unwrap()
            .flatten()
            .find(|entry| entry.file_name().to_string_lossy().starts_with("session.json.bad."))
            .unwrap();
        assert_eq!(fs::read_to_string(preserved.path()).unwrap(), recovered);
    }
}
