//! Installed builds check the public GitHub release feed. Downloads and installation run
//! outside the browser event loop, and only a verified platform asset can be installed.

use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::OnceLock,
    thread,
};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const CURRENT: &str = env!("CARGO_PKG_VERSION");
const REPOSITORY: &str = "pandacover/browser";
const MAX_ASSET_BYTES: u64 = 100 * 1024 * 1024;
const HELPER_ARG: &str = "--apply-browser-update";
const LOCK: &str = "browser-exit.lock";
#[cfg(windows)]
const EXE: &str = "browser.exe";
#[cfg(target_os = "macos")]
const EXE: &str = "browser";

#[cfg(target_os = "macos")]
const APP_ID: &str = "browser.app";

// The helper waits on this file until the process exits, even after the UI and its webviews
// have closed. Windows can then replace the executable and macOS can reopen the same bundle.
static EXIT_LOCK: OnceLock<File> = OnceLock::new();

#[derive(Debug)]
pub struct Release {
    version: String,
    notes: String,
    url: String,
    size: u64,
    checksum: String,
}

pub enum Report {
    Checked(Result<Option<Release>, String>),
    Progress(u64),
    Downloaded(Result<PathBuf, String>),
}

#[derive(Default)]
enum Status {
    #[default]
    Idle,
    Available,
    Downloading(u64),
    Ready(PathBuf),
    Installing,
}

pub struct Updater {
    target: Option<PathBuf>,
    unavailable: &'static str,
    checking: bool,
    show_check: bool,
    checked: bool,
    release: Option<Release>,
    status: Status,
    error: Option<String>,
}

impl Updater {
    pub fn new() -> Self {
        let (target, unavailable) =
            std::env::current_exe().ok().map_or((None, "Updates apply to installed builds."), |exe| installation(&exe));
        let error = fs::read_to_string(error_path()).ok();
        if error.is_some() {
            let _ = fs::remove_file(error_path());
        }
        Self { target, unavailable, checking: false, show_check: false, checked: false, release: None, status: Status::Idle, error }
    }

    pub fn snapshot(&self) -> Value {
        let mut state = self.settings_snapshot();
        if self.target.is_none() {
            state["status"] = json!("unsupported");
        }
        state
    }

    pub fn settings_snapshot(&self) -> Value {
        let (status, percent) = match &self.status {
            _ if self.show_check => ("checking", 0),
            Status::Idle => ("idle", 0),
            Status::Available => ("available", 0),
            Status::Downloading(percent) => ("downloading", *percent),
            Status::Ready(_) => ("ready", 100),
            Status::Installing => ("installing", 100),
        };
        json!({
            "status": status, "current": CURRENT, "checked": self.checked,
            "next": self.release.as_ref().map(|r| &r.version),
            "notes": self.release.as_ref().map(|r| &r.notes),
            "percent": percent, "error": self.error, "unavailable": self.unavailable,
            "canInstall": self.target.is_some(),
        })
    }

    pub fn check(&mut self, manual: bool) {
        if (!manual && self.target.is_none()) || !matches!(self.status, Status::Idle | Status::Available) {
            return;
        }
        self.show_check |= manual;
        if self.checking {
            return;
        }
        self.checking = true;
        thread::spawn(|| {
            cleanup_finished();
            let result = request(&format!("https://api.github.com/repos/{REPOSITORY}/releases/latest")).and_then(|mut response| {
                let raw = response.body_mut().with_config().limit(1024 * 1024).read_to_string().map_err(|e| e.to_string())?;
                let value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
                release_from(&value, CURRENT)
            });
            report(Report::Checked(result));
        });
    }

    pub fn download(&mut self) {
        let Some(release) = self.release.as_ref() else { return };
        if self.target.is_none() || self.checking || !matches!(self.status, Status::Available) {
            return;
        }
        self.status = Status::Downloading(0);
        self.error = None;
        let (url, size, checksum) = (release.url.clone(), release.size, release.checksum.clone());
        thread::spawn(move || report(Report::Downloaded(download(&url, size, &checksum))));
    }

    pub fn receive(&mut self, event: Report) {
        match event {
            Report::Checked(result) => {
                self.checking = false;
                let manual = std::mem::take(&mut self.show_check);
                match result {
                    Ok(release) => {
                        self.checked = true;
                        if manual {
                            self.error = None;
                        }
                        self.status = if release.is_some() { Status::Available } else { Status::Idle };
                        self.release = release;
                    }
                    Err(error) if manual => self.error = Some(format!("Couldn’t check for updates. {error}")),
                    Err(error) => crate::browser::log(&format!("update check: {error}")),
                }
            }
            Report::Progress(percent) => self.status = Status::Downloading(percent),
            Report::Downloaded(Ok(dir)) => self.status = Status::Ready(dir),
            Report::Downloaded(Err(error)) => {
                self.status = Status::Available;
                self.error = Some(format!("Couldn’t download the update. {error}"));
            }
        }
    }

    pub fn ready_to_apply(&self) -> bool {
        self.target.is_some() && self.release.is_some() && matches!(self.status, Status::Ready(_))
    }

    pub fn restart_blocked(&mut self, error: String) {
        self.error = Some(format!("Couldn’t restart Browser. {error}"));
    }

    /// Start the helper before closing so a launch failure can still be shown in this window.
    pub fn apply(&mut self, restart: bool) -> bool {
        let (Some(target), Status::Ready(dir), Some(release)) = (&self.target, &self.status, &self.release) else { return false };
        match start_helper(dir, target, release, restart) {
            Ok(()) => {
                self.status = Status::Installing;
                self.error = None;
                true
            }
            Err(error) => {
                let error = format!("Couldn’t start the update. {error}");
                if !restart {
                    crate::session::write_atomic(&error_path(), &error);
                }
                self.error = Some(error);
                false
            }
        }
    }
}

fn report(event: Report) {
    crate::browser::post_update(event);
}

fn version_tuple(version: &str) -> Option<(u32, u32, u32)> {
    let mut parts = version.split('.');
    let result = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
    (parts.next().is_none() && version == format!("{}.{}.{}", result.0, result.1, result.2)).then_some(result)
}

fn asset_name(version: &str) -> String {
    if cfg!(windows) {
        format!("browser-{version}-windows-x64-setup.exe")
    } else {
        format!("browser-{version}-macos-{}.zip", if cfg!(target_arch = "aarch64") { "arm64" } else { "x64" })
    }
}

fn release_from(value: &Value, current: &str) -> Result<Option<Release>, String> {
    if value["draft"] == true || value["prerelease"] == true {
        return Ok(None);
    }
    let version = value["tag_name"].as_str().and_then(|tag| tag.strip_prefix('v')).ok_or("Missing release version.")?;
    let parsed = version_tuple(version).ok_or("Invalid release version.")?;
    if Some(parsed) <= version_tuple(current) {
        return Ok(None);
    }

    let name = asset_name(version);
    let assets = value["assets"].as_array().ok_or("Missing release files.")?;
    let Some(asset) = assets.iter().find(|asset| asset["name"] == name && asset["state"] == "uploaded") else {
        // Older releases contain only portable archives.
        return Ok(None);
    };
    let url = format!("https://github.com/{REPOSITORY}/releases/download/v{version}/{name}");
    if asset["browser_download_url"] != url {
        return Err("Unexpected update address.".into());
    }
    let size = asset["size"].as_u64().filter(|size| (1..=MAX_ASSET_BYTES).contains(size)).ok_or("Invalid update size.")?;
    let checksum = asset["digest"]
        .as_str()
        .and_then(|s| s.strip_prefix("sha256:"))
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or("Missing or invalid update checksum.")?
        .to_ascii_lowercase();
    let notes = value["body"].as_str().unwrap_or_default().chars().take(4000).collect();
    Ok(Some(Release { version: version.into(), notes, url, size, checksum }))
}

fn request(url: &str) -> Result<ureq::http::Response<ureq::Body>, String> {
    use std::time::Duration;
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

    static CLIENT: OnceLock<ureq::Agent> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            ureq::Agent::config_builder()
                .tls_config(TlsConfig::builder().provider(TlsProvider::NativeTls).root_certs(RootCerts::PlatformVerifier).build())
                .user_agent(concat!("pandacover-browser/", env!("CARGO_PKG_VERSION")))
                .https_only(true)
                .timeout_connect(Some(Duration::from_secs(15)))
                .timeout_global(Some(Duration::from_secs(180)))
                .build()
                .into()
        })
        .get(url)
        .call()
        .map_err(|e| e.to_string())
}

fn updates_dir() -> PathBuf {
    crate::session::user_data_dir().join("Updates")
}

fn error_path() -> PathBuf {
    crate::session::user_data_dir().join("update-error.txt")
}

fn create_stage(parent: &Path) -> io::Result<PathBuf> {
    let token = getrandom::u64().map_err(io::Error::other)?;
    let path = parent.join(format!(".browser-update-{token:016x}"));
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(&path)?;
    }
    #[cfg(windows)]
    fs::create_dir(&path)?;
    Ok(path)
}

fn cleanup_finished() {
    const STALE: std::time::Duration = std::time::Duration::from_secs(7 * 24 * 60 * 60);
    let Ok(entries) = fs::read_dir(updates_dir()) else { return };
    for entry in entries.flatten() {
        if !entry.file_name().to_string_lossy().starts_with(".browser-update-") {
            continue;
        }
        let path = entry.path();
        let stale = entry.metadata().ok().and_then(|m| m.modified().ok()).and_then(|at| at.elapsed().ok()).is_some_and(|age| age > STALE);
        if path.join("finished").is_file() || stale {
            let _ = fs::remove_dir_all(path);
        }
    }
}

fn download(url: &str, size: u64, checksum: &str) -> Result<PathBuf, String> {
    let root = updates_dir();
    fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let stage = create_stage(&root).map_err(|e| e.to_string())?;
    let result = (|| {
        let mut response = request(url).map_err(io::Error::other)?;
        let file = File::create_new(stage.join(asset_name_for_stage()))?;
        let mut reader = response.body_mut().as_reader();
        verify_stream(&mut reader, file, size, checksum, |percent| report(Report::Progress(percent)))
    })();
    if let Err(error) = result {
        let _ = fs::remove_dir_all(&stage);
        return Err(error.to_string());
    }
    Ok(stage)
}

fn asset_name_for_stage() -> &'static str {
    if cfg!(windows) { "setup.exe" } else { "Browser.zip" }
}

fn verify_stream(
    mut reader: impl Read,
    mut output: impl Write,
    size: u64,
    checksum: &str,
    mut progress: impl FnMut(u64),
) -> io::Result<()> {
    let mut digest = Sha256::new();
    let mut buffer = [0; 64 * 1024];
    let mut received = 0;
    let mut reported = 0;
    loop {
        let count = reader.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        received += count as u64;
        if received > size {
            return Err(io::Error::other("Update file is larger than expected."));
        }
        digest.update(&buffer[..count]);
        output.write_all(&buffer[..count])?;
        let percent = (received * 100 / size).min(99);
        if percent != reported {
            reported = percent;
            progress(percent);
        }
    }
    let actual: String = digest.finalize().iter().map(|byte| format!("{byte:02x}")).collect();
    if received != size || actual != checksum {
        return Err(io::Error::other("Update file failed SHA-256 verification."));
    }
    output.flush()
}

fn start_helper(dir: &Path, target: &Path, release: &Release, restart: bool) -> io::Result<()> {
    let lock = OpenOptions::new().write(true).create_new(true).open(dir.join(LOCK))?;
    let result = (|| {
        lock.lock()?;
        let helper = dir.join(EXE);
        fs::copy(std::env::current_exe()?, &helper)?;
        Command::new(&helper)
            .arg(HELPER_ARG)
            .arg(target)
            .arg(&release.version)
            .arg(&release.checksum)
            .arg(release.size.to_string())
            .arg(if restart { "restart" } else { "quit" })
            .current_dir(dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let _ = EXIT_LOCK.set(lock);
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(dir.join(LOCK));
    }
    result
}

/// The copied helper is the only executable this mode uses, and its asset is beside it.
pub fn run_helper() -> Option<bool> {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(HELPER_ARG.as_ref()) {
        return None;
    }
    let args: Vec<OsString> = args.collect();
    let [target, version, checksum, size, mode] = args.as_slice() else { return Some(false) };
    let (Some(version), Some(checksum), Some(size)) = (
        version.to_str().filter(|s| version_tuple(s) > version_tuple(CURRENT)),
        checksum.to_str(),
        size.to_str().and_then(|s| s.parse::<u64>().ok()).filter(|size| (1..=MAX_ASSET_BYTES).contains(size)),
    ) else {
        return Some(false);
    };
    let target = Path::new(target);
    let Ok(exe) = std::env::current_exe() else { return Some(false) };
    let Some(dir) = exe.parent() else { return Some(false) };
    let in_staging_dir =
        dir.parent().and_then(|p| fs::canonicalize(p).ok()).zip(fs::canonicalize(updates_dir()).ok()).is_some_and(|(a, b)| a == b);
    if !in_staging_dir || !matches!(mode.to_str(), Some("restart" | "quit")) {
        return Some(false);
    }
    let restart = mode == "restart";
    let result = (|| -> io::Result<()> {
        let lock = OpenOptions::new().write(true).open(dir.join(LOCK))?;
        lock.lock()?;
        let install_lock = OpenOptions::new().write(true).create(true).truncate(false).open(updates_dir().join("install.lock"))?;
        install_lock.lock()?;
        let asset = dir.join(asset_name_for_stage());
        verify_stream(File::open(&asset)?, io::sink(), size, checksum, |_| {})?;
        install(target, &asset, version)
    })();
    if let Err(error) = &result {
        crate::session::write_atomic(&error_path(), format!("Couldn’t install Browser {version}. {error}"));
    }
    let _ = fs::remove_file(dir.join(asset_name_for_stage()));
    let _ = File::create(dir.join("finished"));
    if restart && let Err(error) = relaunch(target) {
        crate::session::write_atomic(&error_path(), format!("Couldn’t reopen Browser. {error}"));
        return Some(false);
    }
    Some(result.is_ok())
}

#[cfg(windows)]
fn installed_exe() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Programs").join("Browser").join(EXE))
}

#[cfg(windows)]
fn installation(exe: &Path) -> (Option<PathBuf>, &'static str) {
    let target =
        installed_exe().filter(|target| (fs::canonicalize(target).ok().zip(fs::canonicalize(exe).ok())).is_some_and(|(a, b)| a == b));
    (target, "Install Browser using its Windows setup file to enable updates.")
}

#[cfg(windows)]
fn install(target: &Path, asset: &Path, version: &str) -> io::Result<()> {
    if installed_exe().as_deref() != Some(target) {
        return Err(io::Error::other("Unexpected installation path."));
    }
    let version_file = target.with_file_name("version");
    let installed = || fs::read_to_string(&version_file).ok().and_then(|v| version_tuple(v.trim()));
    if installed() >= version_tuple(version) {
        return Ok(());
    }
    let status = Command::new(asset).arg("/S").status()?;
    if !status.success() {
        return Err(io::Error::other(format!("Setup returned {status}.")));
    }
    if installed() != version_tuple(version) {
        return Err(io::Error::other("Setup did not install the expected version."));
    }
    Ok(())
}

#[cfg(windows)]
fn relaunch(target: &Path) -> io::Result<()> {
    if installed_exe().as_deref() != Some(target) {
        return Err(io::Error::other("Unexpected installation path."));
    }
    Command::new(target).current_dir(std::env::temp_dir()).spawn()?;
    Ok(())
}

#[cfg(target_os = "macos")]
fn installed_bundle(bundle: &Path) -> bool {
    let user_apps = std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Applications"));
    bundle.extension().is_some_and(|ext| ext == "app")
        && bundle.join("Contents/MacOS").join(EXE).is_file()
        && bundle.parent().is_some_and(|p| p == Path::new("/Applications") || user_apps.as_deref() == Some(p))
}

#[cfg(target_os = "macos")]
fn installation(exe: &Path) -> (Option<PathBuf>, &'static str) {
    let bundle = exe.parent().filter(|p| p.ends_with("Contents/MacOS")).and_then(|p| p.ancestors().nth(2));
    let target = bundle.filter(|bundle| installed_bundle(bundle)).map(Path::to_path_buf);
    (
        target,
        if bundle.is_some() {
            "Move Browser to Applications to enable updates."
        } else {
            "Install Browser from its disk image to enable updates."
        },
    )
}

#[cfg(target_os = "macos")]
fn install(target: &Path, asset: &Path, version: &str) -> io::Result<()> {
    if !installed_bundle(target) {
        return Err(io::Error::other("Unexpected installation path."));
    }
    if bundle_version(target).ok().and_then(|v| version_tuple(v.trim())) >= version_tuple(version) {
        return Ok(());
    }
    let stage = create_stage(target.parent().unwrap())?;
    let result = (|| {
        checked(Command::new("/usr/bin/ditto").args(["-x", "-k"]).arg(asset).arg(&stage))?;
        let app = stage.join("Browser.app");
        if bundle_version(&app)?.trim() != version || !app.join("Contents/MacOS").join(EXE).is_file() {
            return Err(io::Error::other("Update bundle has the wrong version."));
        }
        checked(
            Command::new("/usr/bin/codesign")
                .args(["--verify", "--deep", "--strict", "-R"])
                .arg(format!("=identifier \"{APP_ID}\""))
                .arg(&app),
        )?;
        swap_bundles(target, &app)
    })();
    let _ = fs::remove_dir_all(stage);
    result
}

#[cfg(target_os = "macos")]
fn bundle_version(bundle: &Path) -> io::Result<String> {
    checked(
        Command::new("/usr/libexec/PlistBuddy").args(["-c", "Print :CFBundleShortVersionString"]).arg(bundle.join("Contents/Info.plist")),
    )
}

#[cfg(target_os = "macos")]
fn swap_bundles(installed: &Path, staged: &Path) -> io::Result<()> {
    use std::{
        ffi::{CString, c_char, c_int, c_uint},
        os::unix::ffi::OsStrExt,
    };
    unsafe extern "C" {
        fn renamex_np(from: *const c_char, to: *const c_char, flags: c_uint) -> c_int;
    }
    const RENAME_SWAP: c_uint = 0x00000002;
    let installed = CString::new(installed.as_os_str().as_bytes())?;
    let staged = CString::new(staged.as_os_str().as_bytes())?;
    // Atomic on the Applications volume: either the old bundle or the whole new one is installed.
    if unsafe { renamex_np(staged.as_ptr(), installed.as_ptr(), RENAME_SWAP) } == 0 {
        Ok(())
    } else {
        let error = io::Error::last_os_error();
        if error.kind() == io::ErrorKind::PermissionDenied {
            return Err(io::Error::other(
                "macOS denied permission to replace Browser. Check App Management in System Settings or install the latest disk image.",
            ));
        }
        Err(error)
    }
}

#[cfg(target_os = "macos")]
fn checked(command: &mut Command) -> io::Result<String> {
    let output = command.output()?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr);
        return Err(io::Error::other(format!("{}: {}", command.get_program().to_string_lossy(), detail.trim())));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(target_os = "macos")]
fn relaunch(target: &Path) -> io::Result<()> {
    if !installed_bundle(target) {
        return Err(io::Error::other("Unexpected installation path."));
    }
    checked(Command::new("/usr/bin/open").arg("-n").arg(target))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_only_a_newer_verified_platform_installer() {
        let name = asset_name("0.10.0");
        let mut feed = json!({
            "tag_name": "v0.10.0", "assets": [{
                "name": name, "state": "uploaded", "size": 42,
                "browser_download_url": format!("https://github.com/{REPOSITORY}/releases/download/v0.10.0/{name}"),
                "digest": format!("sha256:{}", "a".repeat(64)),
            }],
        });
        assert_eq!(release_from(&feed, "0.9.0").unwrap().unwrap().version, "0.10.0");
        assert!(release_from(&feed, "0.10.0").unwrap().is_none());
        assert!(release_from(&feed, "1.0.0").unwrap().is_none());
        feed["assets"][0]["digest"] = Value::Null;
        assert!(release_from(&feed, "0.9.0").is_err());
        feed["assets"][0]["name"] = "other-platform.zip".into();
        assert!(release_from(&feed, "0.9.0").unwrap().is_none());
    }

    #[test]
    fn rejects_incomplete_or_changed_downloads() {
        let checksum = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert!(verify_stream(&b"abc"[..], io::sink(), 3, checksum, |_| {}).is_ok());
        assert!(verify_stream(&b"ab"[..], io::sink(), 3, checksum, |_| {}).is_err());
        assert!(verify_stream(&b"abcd"[..], io::sink(), 3, checksum, |_| {}).is_err());
        assert!(verify_stream(&b"xyz"[..], io::sink(), 3, checksum, |_| {}).is_err());
    }
}
