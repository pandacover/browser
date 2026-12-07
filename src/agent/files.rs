//! Files for the agent: what it saves (CSV, Markdown, HTML… in `<Downloads>/Agent/`), the
//! downloads it caused, and folders the user shared with it. Nothing else on disk is reachable.
//!
//! Every path the model gives goes through `resolve`: made absolute against one of the places,
//! resolved by the file system (`canonicalize`: symlinks, junctions, `..`, case), and only then
//! checked against the places' own resolved paths. Saving never overwrites (a name in use gets
//! " (2)") and never writes outside the outputs folder; the formats are a fixed list of text
//! types, none of them executable.

use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

/// The outputs folder, inside the user's Downloads folder.
pub const OUTPUTS: &str = "Agent";
pub const FORMATS: [&str; 5] = ["csv", "md", "txt", "html", "json"];
/// Biggest file save_file writes.
pub const SAVE_MAX: usize = 10 << 20;
/// Biggest file read_file opens.
pub const READ_MAX: u64 = 10 << 20;
/// How much of a text file goes to the model.
pub const READ_CHARS: usize = 20_000;
/// Entries list_files gives.
pub const LIST_MAX: usize = 200;
/// Files one upload_file may attach.
pub const UPLOAD_MAX: usize = 10;
/// Bytes an upload may carry through the page script (macOS, where there's no DevTools).
pub const SCRIPT_UPLOAD_MAX: u64 = 25 << 20;
/// A file name's stem is cut to this many bytes (file systems allow 255; room is left for
/// " (123)" and the extension).
const STEM_MAX: usize = 120;

/// The places the agent may use.
#[derive(Clone, Debug, Default)]
pub struct Places {
    /// The user's Downloads folder (the outputs folder is inside it).
    pub downloads: PathBuf,
    /// Folders the user shared, in the order they were added.
    pub shared: Vec<PathBuf>,
    /// Files the agent's downloads landed in, in this chat.
    pub caused: Vec<PathBuf>,
}

impl Places {
    pub fn outputs(&self) -> PathBuf {
        self.downloads.join(OUTPUTS)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum DownloadState {
    InProgress,
    Completed,
    /// Failed or cancelled, with why ("cancelled", "network"...).
    Interrupted(String),
}

impl DownloadState {
    pub fn name(&self) -> &'static str {
        match self {
            DownloadState::InProgress => "in_progress",
            DownloadState::Completed => "completed",
            DownloadState::Interrupted(_) => "interrupted",
        }
    }
}

/// A file the agent saved, or a download it caused, in a chat.
#[derive(Clone, Debug, PartialEq)]
pub struct ChatFile {
    pub id: u64,
    pub path: PathBuf,
    pub name: String,
    /// Where it is, as the model and the panel say it ("Agent/x.csv").
    pub shown: String,
    pub bytes: u64,
    pub download: Option<DownloadRec>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DownloadRec {
    /// The platform's id for it.
    pub id: u64,
    pub tab: u32,
    pub state: DownloadState,
    /// The panel row that shows it.
    pub row: u64,
    /// wait_for_download has told the model about it.
    pub reported: bool,
}

impl ChatFile {
    /// Done and on disk (an output, or a finished download).
    pub fn ready(&self) -> bool {
        self.download.as_ref().is_none_or(|d| d.state == DownloadState::Completed)
    }
}

/// A file saved, as the model is told about it.
#[derive(Clone, Debug, PartialEq)]
pub struct Saved {
    pub path: PathBuf,
    /// How the model names it: "Agent/listings.csv".
    pub shown: String,
    pub name: String,
    pub bytes: u64,
}

/// One line of list_files.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub name: String,
    pub dir: bool,
    pub bytes: u64,
    /// Unix seconds (0: unknown).
    pub modified: u64,
}

/// What read_file found.
#[derive(Clone, Debug, PartialEq)]
pub enum Content {
    Text { text: String, truncated: bool },
    Pdf,
    Binary,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReadFile {
    pub shown: String,
    pub name: String,
    pub bytes: u64,
    pub content: Content,
}

/// A file name for save_file: `name` (with or without the format's extension) cleaned up to be
/// a single, valid, harmless file name on Windows and macOS, plus the extension.
pub fn file_name(name: &str, format: &str) -> Result<String, String> {
    let format = format.trim().to_ascii_lowercase();
    if !FORMATS.contains(&format.as_str()) {
        return Err(format!("The format must be one of {}.", FORMATS.join(", ")));
    }
    let name = name.trim();
    let b = name.as_bytes();
    let drive = b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic();
    if name.contains(['/', '\\']) || drive {
        return Err("Give just a file name, like \"listings\", not a path.".into());
    }
    let suffix = format!(".{format}");
    let stem = match name.len().checked_sub(suffix.len()) {
        Some(at) if name.is_char_boundary(at) && name[at..].eq_ignore_ascii_case(&suffix) => &name[..at],
        _ => name,
    };
    let cleaned: String = stem.chars().map(|c| if c.is_control() || "<>:\"|?*".contains(c) { '_' } else { c }).collect();
    let mut stem = trim_name(&cleaned).to_string();
    if stem.len() > STEM_MAX {
        let mut cut = STEM_MAX;
        while !stem.is_char_boundary(cut) {
            cut -= 1;
        }
        stem.truncate(cut);
        stem = trim_name(&stem).to_string();
    }
    if stem.is_empty() {
        return Err("Give a file name, like \"listings\".".into());
    }
    // CON, NUL, COM1… are devices on Windows, whatever follows the first dot.
    let first = stem.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    let numbered = |p: &str| first.strip_prefix(p).is_some_and(|n| n.len() == 1 && ('1'..='9').contains(&n.chars().next().unwrap_or('0')));
    if ["CON", "PRN", "AUX", "NUL"].contains(&first.as_str()) || numbered("COM") || numbered("LPT") {
        let at = stem.find('.').unwrap_or(stem.len());
        stem.insert(at, '_');
    }
    Ok(format!("{stem}{suffix}"))
}

/// Without leading dots (hidden files on macOS), and without trailing dots and spaces (Windows
/// drops them, so the name wouldn't be what was asked for).
fn trim_name(s: &str) -> &str {
    s.trim().trim_start_matches(['.', ' ']).trim_end_matches(['.', ' '])
}

/// Creates `dir/name`, or `dir/stem (2).ext`, `(3)`… if that's taken; never replaces a file.
pub fn create_new(dir: &Path, name: &str) -> io::Result<(PathBuf, fs::File)> {
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    for n in 1..10_000 {
        let candidate = if n == 1 { dir.join(name) } else { dir.join(format!("{stem} ({n}){ext}")) };
        match fs::OpenOptions::new().write(true).create_new(true).open(&candidate) {
            Ok(f) => return Ok((candidate, f)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(io::ErrorKind::AlreadyExists, "too many files with that name"))
}

/// CSV as spreadsheet apps read it: a UTF-8 byte order mark (for accents), RFC 4180 quoting,
/// CRLF line ends, and cells that a spreadsheet would run as a formula made plain text.
pub fn csv(rows: &[Vec<String>]) -> String {
    let mut out = String::from('\u{feff}');
    for row in rows {
        let cells: Vec<String> = row.iter().map(|c| csv_cell(c)).collect();
        out.push_str(&cells.join(","));
        out.push_str("\r\n");
    }
    out
}

fn csv_cell(s: &str) -> String {
    let mut v = s.replace('\0', "");
    // A spreadsheet runs a cell starting with these as a formula (OWASP "CSV injection");
    // a leading apostrophe makes it text. Plain numbers like -5 are left alone.
    if v.starts_with(['=', '+', '-', '@', '\t', '\r']) && !is_number(&v) {
        v.insert(0, '\'');
    }
    if v.contains([',', '"', '\n', '\r']) { format!("\"{}\"", v.replace('"', "\"\"")) } else { v }
}

/// `[+-]digits[.digits][e[+-]digits]`, the numbers spreadsheets read as numbers.
fn is_number(s: &str) -> bool {
    let s = s.strip_prefix(['+', '-']).unwrap_or(s);
    let (mantissa, exp) = match s.find(['e', 'E']) {
        Some(i) => (&s[..i], Some(&s[i + 1..])),
        None => (s, None),
    };
    let digits = |t: &str| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit());
    let mantissa_ok = match mantissa.split_once('.') {
        Some((a, b)) => (digits(a) || a.is_empty()) && (digits(b) || b.is_empty()) && !(a.is_empty() && b.is_empty()),
        None => digits(mantissa),
    };
    mantissa_ok && exp.is_none_or(|e| digits(e.strip_prefix(['+', '-']).unwrap_or(e)))
}

/// save_file: write a new file in the outputs folder.
pub fn save(places: &Places, name: &str, format: &str, content: Option<&str>, rows: Option<&[Vec<String>]>) -> Result<Saved, String> {
    let file = file_name(name, format)?;
    let format = format.trim().to_ascii_lowercase();
    let body = if format == "csv" {
        match rows {
            Some(rows) => csv(rows),
            None => return Err("For csv, give rows (a list of rows, each a list of cells), not content.".into()),
        }
    } else {
        if rows.is_some() {
            return Err("rows are for csv. For this format, give the text as content.".into());
        }
        let Some(text) = content else { return Err("Give the file's text as content.".into()) };
        if format == "json" {
            if let Err(e) = serde_json::from_str::<serde_json::Value>(text) {
                return Err(format!("That isn't valid JSON ({e}). Fix it, or save it as txt."));
            }
        }
        text.to_string()
    };
    if body.len() > SAVE_MAX {
        return Err(format!("That's {}; a saved file can be at most 10 MB.", size(body.len() as u64)));
    }
    let dir = places.outputs();
    fs::create_dir_all(&dir).map_err(|e| format!("Couldn't make the folder {}: {e}", dir.display()))?;
    let (path, mut f) = create_new(&dir, &file).map_err(|e| format!("Couldn't save it: {e}"))?;
    if let Err(e) = f.write_all(body.as_bytes()).and_then(|_| f.sync_all()) {
        drop(f);
        let _ = fs::remove_file(&path);
        return Err(format!("Couldn't save it: {e}"));
    }
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or(file);
    Ok(Saved { shown: format!("{OUTPUTS}/{name}"), name, path, bytes: body.len() as u64 })
}

/// The names shared folders go by (their folder name, " (2)" for a second one alike).
pub fn shared_names(shared: &[PathBuf]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for p in shared {
        let base = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string());
        let before = names.iter().filter(|n| strip_number(n).eq_ignore_ascii_case(&base)).count();
        names.push(if before == 0 { base } else { format!("{base} ({})", before + 1) });
    }
    names
}

fn strip_number(name: &str) -> &str {
    match name.rfind(" (") {
        Some(i) if name.ends_with(')') && name[i + 2..name.len() - 1].bytes().all(|b| b.is_ascii_digit()) => &name[..i],
        _ => name,
    }
}

fn canon(p: &Path) -> Option<PathBuf> {
    fs::canonicalize(p).ok()
}

/// `path` relative to `root`, with forward slashes, if it's inside.
fn rel(path: &Path, root: &Path) -> Option<String> {
    let r = path.strip_prefix(root).ok()?;
    Some(r.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/"))
}

/// A path as the model knows it: "Agent/x.csv", "Downloads/x.pdf", "<shared name>/x.pdf".
pub fn shown(places: &Places, path: &Path) -> String {
    let join = |name: &str, r: String| if r.is_empty() { name.to_string() } else { format!("{name}/{r}") };
    if let Some(r) = canon(&places.outputs()).and_then(|root| rel(path, &root)) {
        return join(OUTPUTS, r);
    }
    for (root, name) in places.shared.iter().zip(shared_names(&places.shared)) {
        if let Some(r) = canon(root).and_then(|root| rel(path, &root)) {
            return join(&name, r);
        }
    }
    if let Some(r) = canon(&places.downloads).and_then(|root| rel(path, &root)) {
        return join("Downloads", r);
    }
    plain(path).display().to_string()
}

const OUTSIDE: &str = "That file isn't somewhere the agent may use: only its outputs (Agent/), the downloads it made, and folders the user shared with it. The user can share a folder from the agent panel's menu (Files the agent can use).";

/// The path the model gave, made absolute against the place it names (before any check).
fn candidate(places: &Places, g: &str) -> Result<PathBuf, String> {
    let b = g.as_bytes();
    if Path::new(g).is_absolute() || g.starts_with(['/', '\\']) {
        return Ok(PathBuf::from(g));
    }
    if b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic() {
        // "C:file" is relative to the drive's current folder, which nothing here controls.
        return Err(OUTSIDE.into());
    }
    let parts: Vec<&str> = g.split(['/', '\\']).filter(|s| !s.is_empty()).collect();
    let Some((first, rest)) = parts.split_first() else { return Err("Give the file's path.".into()) };
    let under = |root: PathBuf| rest.iter().fold(root, |p, s| p.join(s));
    if first.eq_ignore_ascii_case(OUTPUTS) && !rest.is_empty() {
        return Ok(under(places.outputs()));
    }
    if first.eq_ignore_ascii_case("Downloads") && !rest.is_empty() {
        return Ok(under(places.downloads.clone()));
    }
    if let Some(i) = shared_names(&places.shared).iter().position(|n| n.eq_ignore_ascii_case(first)) {
        return Ok(under(places.shared[i].clone()));
    }
    if rest.is_empty() {
        let out = places.outputs().join(first);
        if out.is_file() {
            return Ok(out);
        }
        let same = |p: &&PathBuf| p.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(first));
        if let Some(d) = places.caused.iter().rev().find(same) {
            return Ok(d.clone());
        }
        return Err(format!("There's no file called “{first}” among the agent's outputs or its downloads. Use list_files to see what's there."));
    }
    Err(format!("“{first}” isn't a place the agent knows. Paths start with Agent/, Downloads/ (its downloads) or a shared folder's name; list_files shows them."))
}

/// The real file a path the model gave stands for, if it's one the agent may use: inside the
/// outputs folder or a shared folder, or a file its downloads landed in.
pub fn resolve(places: &Places, given: &str) -> Result<PathBuf, String> {
    let g = given.trim();
    if g.is_empty() {
        return Err("Give the file's path, as list_files shows it (like Agent/listings.csv).".into());
    }
    if g.starts_with('~') {
        return Err("~ isn't expanded here. Give the path as list_files shows it (like Docs/cv.pdf).".into());
    }
    let path = candidate(places, g)?;
    let Some(real) = canon(&path) else { return Err(format!("There's no file at {g}. Use list_files to see what's there.")) };
    let inside = |root: &Path| canon(root).is_some_and(|r| real.starts_with(&r));
    let allowed = inside(&places.outputs())
        || places.shared.iter().any(|s| inside(s))
        || places.caused.iter().any(|c| canon(c).is_some_and(|c| c == real));
    if !allowed {
        return Err(OUTSIDE.into());
    }
    if !real.is_file() {
        return Err(format!("{g} is a folder, not a file. List it with list_files."));
    }
    Ok(real)
}

fn modified(meta: &fs::Metadata) -> u64 {
    meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs())
}

/// list_files: "outputs", "downloads", or a shared folder's name (and a folder inside it).
/// Newest first; the entries (at most `LIST_MAX`) and how many there are in all.
pub fn list(places: &Places, place: &str) -> Result<(Vec<Entry>, usize), String> {
    let p = place.trim().trim_matches(['/', '\\']);
    let mut entries: Vec<Entry> = Vec::new();
    if p.eq_ignore_ascii_case("outputs") || p.eq_ignore_ascii_case(OUTPUTS) {
        let dir = places.outputs();
        if dir.is_dir() {
            entries = read_folder(&dir)?;
        }
    } else if p.eq_ignore_ascii_case("downloads") {
        for path in places.caused.iter().rev() {
            let Ok(meta) = fs::metadata(path) else { continue };
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if !entries.iter().any(|e| e.name == name) {
                entries.push(Entry { name, dir: false, bytes: meta.len(), modified: modified(&meta) });
            }
        }
    } else {
        let names = shared_names(&places.shared);
        let parts: Vec<&str> = p.split(['/', '\\']).filter(|s| !s.is_empty()).collect();
        let found = parts.first().and_then(|first| names.iter().position(|n| n.eq_ignore_ascii_case(first)));
        let Some(i) = found else {
            let mut all = vec!["outputs".to_string(), "downloads".to_string()];
            all.extend(names);
            return Err(format!("There's no place called “{place}”. The places are: {}.", all.join(", ")));
        };
        let root = canon(&places.shared[i]).ok_or("That shared folder isn't there anymore.")?;
        let dir = canon(&parts[1..].iter().fold(places.shared[i].clone(), |d, s| d.join(s))).ok_or(format!("There's no folder {p}."))?;
        if !dir.starts_with(&root) {
            return Err(OUTSIDE.into());
        }
        if !dir.is_dir() {
            return Err(format!("{p} is a file, not a folder. Read it with read_file."));
        }
        entries = read_folder(&dir)?;
    }
    entries.sort_by(|a, b| b.modified.cmp(&a.modified).then_with(|| a.name.cmp(&b.name)));
    let total = entries.len();
    entries.truncate(LIST_MAX);
    Ok((entries, total))
}

fn read_folder(dir: &Path) -> Result<Vec<Entry>, String> {
    let mut out = Vec::new();
    for item in fs::read_dir(dir).map_err(|e| format!("Couldn't list it: {e}"))?.flatten() {
        let name = item.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let Ok(own) = item.path().symlink_metadata() else { continue };
        // A link is listed by name; whether it may be followed is decided when it's used.
        let meta = fs::metadata(item.path()).unwrap_or(own);
        out.push(Entry { name, dir: meta.is_dir(), bytes: if meta.is_dir() { 0 } else { meta.len() }, modified: modified(&meta) });
    }
    Ok(out)
}

/// read_file.
pub fn read(places: &Places, given: &str) -> Result<ReadFile, String> {
    let path = resolve(places, given)?;
    let bytes = fs::metadata(&path).map_err(|e| format!("Couldn't read it: {e}"))?.len();
    if bytes > READ_MAX {
        return Err(format!("It's {}; the agent reads files up to 10 MB.", size(bytes)));
    }
    let data = fs::read(&path).map_err(|e| format!("Couldn't read it: {e}"))?;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let content = if extension(&name) == "pdf" || data.starts_with(b"%PDF-") {
        Content::Pdf
    } else {
        match decode_text(&data) {
            Some(text) => {
                let truncated = text.chars().nth(READ_CHARS).is_some();
                let text = if truncated { text.chars().take(READ_CHARS).collect() } else { text };
                Content::Text { text, truncated }
            }
            None => Content::Binary,
        }
    };
    Ok(ReadFile { shown: shown(places, &path), name, bytes, content })
}

/// Text in UTF-8 (with or without a BOM), UTF-16 with a BOM, or else Windows-1252; None for
/// binary data.
fn decode_text(data: &[u8]) -> Option<String> {
    if let Some(rest) = data.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return Some(String::from_utf8_lossy(rest).into_owned());
    }
    let wide = |rest: &[u8], le: bool| {
        let units: Vec<u16> = rest.chunks_exact(2).map(|c| if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) }).collect();
        String::from_utf16_lossy(&units)
    };
    if let Some(rest) = data.strip_prefix(&[0xFF, 0xFE]) {
        return Some(wide(rest, true));
    }
    if let Some(rest) = data.strip_prefix(&[0xFE, 0xFF]) {
        return Some(wide(rest, false));
    }
    if data.contains(&0) {
        return None;
    }
    let controls = data.iter().filter(|&&b| b < 0x20 && !b"\t\n\r\x0c".contains(&b)).count();
    if controls * 20 > data.len() {
        return None;
    }
    match std::str::from_utf8(data) {
        Ok(s) => Some(s.to_string()),
        Err(_) => Some(data.iter().map(|&b| cp1252(b)).collect()),
    }
}

fn cp1252(b: u8) -> char {
    const HIGH: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™',
        'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
    ];
    if (0x80..0xA0).contains(&b) { HIGH[(b - 0x80) as usize] } else { b as char }
}

/// The extension, lower-cased ("" if none).
fn extension(name: &str) -> String {
    match name.rfind('.') {
        Some(i) if i > 0 => name[i + 1..].to_ascii_lowercase(),
        _ => String::new(),
    }
}

const TYPES: &[(&str, &str)] = &[
    ("pdf", "application/pdf"),
    ("csv", "text/csv"),
    ("txt", "text/plain"),
    ("md", "text/markdown"),
    ("html", "text/html"),
    ("htm", "text/html"),
    ("json", "application/json"),
    ("xml", "application/xml"),
    ("rtf", "application/rtf"),
    ("png", "image/png"),
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("gif", "image/gif"),
    ("webp", "image/webp"),
    ("heic", "image/heic"),
    ("svg", "image/svg+xml"),
    ("doc", "application/msword"),
    ("docx", "application/vnd.openxmlformats-officedocument.wordprocessingml.document"),
    ("xls", "application/vnd.ms-excel"),
    ("xlsx", "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"),
    ("ppt", "application/vnd.ms-powerpoint"),
    ("pptx", "application/vnd.openxmlformats-officedocument.presentationml.presentation"),
    ("odt", "application/vnd.oasis.opendocument.text"),
    ("ods", "application/vnd.oasis.opendocument.spreadsheet"),
    ("odp", "application/vnd.oasis.opendocument.presentation"),
    ("zip", "application/zip"),
    ("mp3", "audio/mpeg"),
    ("m4a", "audio/mp4"),
    ("wav", "audio/wav"),
    ("mp4", "video/mp4"),
    ("mov", "video/quicktime"),
];

/// Whether a file input's `accept` ("image/*,.pdf") takes a file of this name.
pub fn accepts(accept: &str, name: &str) -> bool {
    let tokens: Vec<String> = accept.split(',').map(|t| t.trim().to_ascii_lowercase()).filter(|t| !t.is_empty()).collect();
    if tokens.is_empty() {
        return true;
    }
    let ext = extension(name);
    let ty = mime(name);
    tokens.iter().any(|t| {
        if let Some(e) = t.strip_prefix('.') {
            e == ext
        } else if let Some(group) = t.strip_suffix("/*") {
            ty.split('/').next() == Some(group)
        } else {
            // A type this table doesn't know can't be checked from a name: let the page decide.
            *t == ty || !TYPES.iter().any(|(_, m)| m == t)
        }
    })
}

/// The MIME type a page sees for a file of this name.
pub fn mime(name: &str) -> &'static str {
    let ext = extension(name);
    TYPES.iter().find(|(e, _)| *e == ext).map_or("application/octet-stream", |(_, m)| m)
}

/// Whether the panel may open the file with its app (documents, pictures), not just show it in
/// its folder: a download could be a program.
pub fn opens_safely(name: &str) -> bool {
    const OPEN: &[&str] = &[
        "csv", "md", "txt", "html", "htm", "json", "xml", "pdf", "rtf", "png", "jpg", "jpeg", "gif", "webp", "heic", "doc", "docx", "xls", "xlsx", "ppt",
        "pptx", "odt", "ods", "odp", "mp3", "m4a", "wav", "mp4", "mov",
    ];
    OPEN.contains(&extension(name).as_str())
}

/// A path without Windows' `\\?\` prefix, which `canonicalize` adds and other programs (the
/// shell, Chromium's file inputs) don't all take.
pub fn plain(path: &Path) -> PathBuf {
    let Some(s) = path.to_str() else { return path.to_path_buf() };
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    match s.strip_prefix(r"\\?\") {
        Some(rest) => PathBuf::from(rest),
        None => path.to_path_buf(),
    }
}

/// "2026-12-07 14:03 UTC".
pub fn date(secs: u64) -> String {
    if secs == 0 {
        return "unknown".into();
    }
    // Days to a civil date (Howard Hinnant's algorithm).
    let days = (secs / 86_400) as i64;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    let t = secs % 86_400;
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02} UTC", t / 3600, t % 3600 / 60)
}

/// "1.2 MB".
pub fn size(bytes: u64) -> String {
    const MB: u64 = 1 << 20;
    match bytes {
        1 => "1 byte".into(),
        0..1024 => format!("{bytes} bytes"),
        1024..MB => format!("{} KB", (bytes + 512) / 1024),
        _ if bytes < 1024 * MB => format!("{:.1} MB", bytes as f64 / MB as f64),
        _ => format!("{:.1} GB", bytes as f64 / (1024 * MB) as f64),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh folder under the system's temp folder (never the user's real Downloads),
    /// removed when dropped.
    struct Temp(PathBuf);

    impl Temp {
        fn new(tag: &str) -> Temp {
            let dir = std::env::temp_dir().join(format!("agent-files-{tag}-{}-{}", std::process::id(), crate::agent::oauth::random_token(6)));
            fs::create_dir_all(&dir).unwrap();
            Temp(dir)
        }
        fn file(&self, rel: &str, body: &[u8]) -> PathBuf {
            let p = self.0.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, body).unwrap();
            p
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// Downloads, a shared folder "Docs", and a folder outside both.
    fn places(t: &Temp) -> Places {
        let downloads = t.0.join("Downloads");
        let docs = t.0.join("Docs");
        fs::create_dir_all(&downloads).unwrap();
        fs::create_dir_all(&docs).unwrap();
        fs::create_dir_all(t.0.join("Outside")).unwrap();
        Places { downloads, shared: vec![docs], caused: Vec::new() }
    }

    fn canon(p: &Path) -> PathBuf {
        fs::canonicalize(p).unwrap()
    }

    // ------------------------------------------------------------ names

    #[test]
    fn names_get_the_format_extension_once() {
        assert_eq!(file_name("listings", "csv").unwrap(), "listings.csv");
        assert_eq!(file_name("listings.csv", "csv").unwrap(), "listings.csv");
        assert_eq!(file_name("Listings.CSV", "csv").unwrap(), "Listings.csv");
        assert_eq!(file_name("notes.txt", "md").unwrap(), "notes.txt.md");
        // Another extension stays part of the name, and can't make it run.
        assert_eq!(file_name("setup.exe", "txt").unwrap(), "setup.exe.txt");
        assert_eq!(file_name("  report  ", "md").unwrap(), "report.md");
        assert!(file_name("x", "exe").is_err(), "formats are a fixed list");
        assert!(file_name("x", "").is_err());
    }

    #[test]
    fn names_are_never_paths() {
        for bad in ["../evil", "a/b", "a\\b", "/etc/passwd", "C:\\x", "C:x", "\\\\server\\share\\x", "..", "."] {
            let r = file_name(bad, "txt");
            assert!(r.as_ref().is_err_and(|e| e.contains("file name")), "{bad}: {r:?}");
        }
        assert!(file_name("", "txt").is_err());
        assert!(file_name("   ", "txt").is_err());
        assert!(file_name("...", "txt").is_err());
    }

    #[test]
    fn illegal_characters_and_reserved_names_are_made_safe() {
        assert_eq!(file_name("a<b>c:d\"e|f?g*h", "txt").unwrap(), "a_b_c_d_e_f_g_h.txt");
        assert_eq!(file_name("tab\there\nnew\u{7}", "txt").unwrap(), "tab_here_new_.txt");
        // Leading dots would hide it on macOS; trailing dots and spaces vanish on Windows.
        assert_eq!(file_name(".hidden", "md").unwrap(), "hidden.md");
        assert_eq!(file_name("trail. . ", "md").unwrap(), "trail.md");
        for reserved in ["CON", "con", "NUL", "Prn", "aux", "COM1", "lpt9", "CON.txt", "nul.csv"] {
            let n = file_name(reserved, "csv").unwrap();
            let stem = n.split('.').next().unwrap().to_ascii_uppercase();
            assert!(!["CON", "NUL", "PRN", "AUX", "COM1", "LPT9"].contains(&stem.as_str()), "{reserved} -> {n}");
            assert!(n.ends_with(".csv"), "{n}");
        }
        // Words that merely start like one are fine.
        assert_eq!(file_name("console", "txt").unwrap(), "console.txt");
        assert_eq!(file_name("COM10", "txt").unwrap(), "COM10.txt");
    }

    #[test]
    fn unicode_and_long_names() {
        assert_eq!(file_name("Résumé – 東京 🗼", "md").unwrap(), "Résumé – 東京 🗼.md");
        let long = "é".repeat(300);
        let n = file_name(&long, "csv").unwrap();
        assert!(n.len() <= STEM_MAX + 4, "{} bytes", n.len());
        assert!(n.ends_with(".csv") && n.starts_with("éé"));
        // Cut on a character boundary, even mid-emoji run.
        let n = file_name(&"🗼".repeat(100), "txt").unwrap();
        assert!(n.trim_end_matches(".txt").chars().all(|c| c == '🗼'));
    }

    // ------------------------------------------------------------ saving

    #[test]
    fn a_name_in_use_gets_a_number() {
        let t = Temp::new("dedupe");
        let (a, _) = create_new(&t.0, "report.csv").unwrap();
        let (b, _) = create_new(&t.0, "report.csv").unwrap();
        let (c, _) = create_new(&t.0, "report.csv").unwrap();
        assert_eq!(a.file_name().unwrap(), "report.csv");
        assert_eq!(b.file_name().unwrap(), "report (2).csv");
        assert_eq!(c.file_name().unwrap(), "report (3).csv");
        // A file the user already had is never replaced, whatever its case.
        fs::write(t.0.join("Notes.md"), "mine").unwrap();
        let (d, mut f) = create_new(&t.0, "Notes.md").unwrap();
        f.write_all(b"agent").unwrap();
        assert_eq!(fs::read_to_string(t.0.join("Notes.md")).unwrap(), "mine");
        assert_eq!(fs::read_to_string(&d).unwrap(), "agent");
        if cfg!(windows) {
            let (e, _) = create_new(&t.0, "notes.md").unwrap();
            assert_eq!(e.file_name().unwrap(), "notes (3).md", "Windows names ignore case");
        }
    }

    #[test]
    fn csv_quoting() {
        let rows = vec![
            vec!["Name".into(), "Price".into(), "Note".into()],
            vec!["Flat, 2 rooms".into(), "1200".into(), "says \"cozy\"".into()],
            vec!["Line\nbreak".into(), "-5".into(), "".into()],
            vec!["Crème brûlée".into(), "3.50".into(), "r\u{0}".into()],
        ];
        let out = csv(&rows);
        assert!(out.starts_with('\u{feff}'), "BOM for spreadsheet apps");
        assert_eq!(
            &out['\u{feff}'.len_utf8()..],
            "Name,Price,Note\r\n\"Flat, 2 rooms\",1200,\"says \"\"cozy\"\"\"\r\n\"Line\nbreak\",-5,\r\nCrème brûlée,3.50,r\r\n"
        );
        // Ragged rows stay as they are.
        assert_eq!(&csv(&[vec!["a".into()], vec!["b".into(), "c".into()]])[3..], "a\r\nb,c\r\n");
        assert_eq!(csv(&[]), "\u{feff}");
    }

    #[test]
    fn csv_cells_never_run_as_formulas() {
        let cell = |s: &str| csv(&[vec![s.to_string()]])[3..].trim_end_matches("\r\n").to_string();
        assert_eq!(cell("=HYPERLINK(\"http://x\",\"a\")"), "\"'=HYPERLINK(\"\"http://x\"\",\"\"a\"\")\"");
        assert_eq!(cell("=1+1"), "'=1+1");
        assert_eq!(cell("+1-2"), "'+1-2");
        assert_eq!(cell("-cmd"), "'-cmd");
        assert_eq!(cell("@SUM(A1)"), "'@SUM(A1)");
        assert_eq!(cell("\tTab"), "'\tTab");
        assert_eq!(cell("\r=x"), "\"'\r=x\"");
        // Numbers stay numbers.
        assert_eq!(cell("-5"), "-5");
        assert_eq!(cell("+3.25"), "+3.25");
        assert_eq!(cell("-0.5e3"), "-0.5e3");
        assert_eq!(cell("-"), "'-");
        assert_eq!(cell("a=b"), "a=b");
    }

    #[test]
    fn saving_writes_new_files_in_the_outputs_folder_only() {
        let t = Temp::new("save");
        let p = places(&t);
        let rows = vec![vec!["a".to_string(), "b".to_string()]];
        let s = save(&p, "listings", "csv", None, Some(&rows)).unwrap();
        assert_eq!(s.shown, "Agent/listings.csv");
        assert_eq!(s.name, "listings.csv");
        assert_eq!(canon(s.path.parent().unwrap()), canon(&p.outputs()), "created on first use");
        assert_eq!(fs::read(&s.path).unwrap(), "\u{feff}a,b\r\n".as_bytes());
        assert_eq!(s.bytes, 8);
        let again = save(&p, "listings.csv", "csv", None, Some(&rows)).unwrap();
        assert_eq!(again.shown, "Agent/listings (2).csv");
        let md = save(&p, "summary", "md", Some("# Hi\n"), None).unwrap();
        assert_eq!(fs::read_to_string(&md.path).unwrap(), "# Hi\n", "md as given");
        let html = save(&p, "table", "html", Some("<table><tr><td>1</td></tr></table>"), None).unwrap();
        assert_eq!(fs::read_to_string(&html.path).unwrap(), "<table><tr><td>1</td></tr></table>");
        assert!(save(&p, "../escape", "txt", Some("x"), None).is_err());
        assert!(!t.0.join("escape.txt").exists() && !p.downloads.join("escape.txt").exists());
    }

    #[test]
    fn saving_checks_what_it_is_given() {
        let t = Temp::new("save-checks");
        let p = places(&t);
        let rows = vec![vec!["a".to_string()]];
        assert!(save(&p, "x", "csv", Some("a,b"), None).unwrap_err().contains("rows"));
        assert!(save(&p, "x", "md", None, Some(&rows)).unwrap_err().contains("content"));
        assert!(save(&p, "x", "md", None, None).unwrap_err().contains("content"));
        assert!(save(&p, "x", "json", Some("{nope"), None).unwrap_err().contains("JSON"));
        assert!(save(&p, "x", "json", Some("{\"a\": [1, 2]}"), None).is_ok());
        let big = "x".repeat(SAVE_MAX + 1);
        assert!(save(&p, "big", "txt", Some(&big), None).unwrap_err().contains("10 MB"));
        assert!(!p.outputs().join("big.txt").exists());
        let max = "x".repeat(SAVE_MAX);
        assert_eq!(save(&p, "max", "txt", Some(&max), None).unwrap().bytes, SAVE_MAX as u64);
        assert!(save(&p, "", "txt", Some("x"), None).is_err());
    }

    // ------------------------------------------------------------ where the agent may read

    #[test]
    fn outputs_shared_folders_and_downloads_resolve() {
        let t = Temp::new("resolve");
        let mut p = places(&t);
        let out = t.file("Downloads/Agent/listings.csv", b"a");
        let cv = t.file("Docs/Jobs/cv.pdf", b"%PDF");
        let dl = t.file("Downloads/report.pdf", b"%PDF");
        p.caused.push(dl.clone());
        assert_eq!(resolve(&p, "Agent/listings.csv").unwrap(), canon(&out));
        assert_eq!(resolve(&p, "agent\\listings.csv").unwrap(), canon(&out));
        assert_eq!(resolve(&p, "listings.csv").unwrap(), canon(&out), "a bare name: an output");
        assert_eq!(resolve(&p, "Docs/Jobs/cv.pdf").unwrap(), canon(&cv));
        assert_eq!(resolve(&p, "Downloads/report.pdf").unwrap(), canon(&dl));
        assert_eq!(resolve(&p, "report.pdf").unwrap(), canon(&dl), "a bare name: a download");
        assert_eq!(resolve(&p, &cv.display().to_string()).unwrap(), canon(&cv), "absolute, inside");
        assert_eq!(resolve(&p, &dl.display().to_string()).unwrap(), canon(&dl));
        assert_eq!(shown(&p, &canon(&out)), "Agent/listings.csv");
        assert_eq!(shown(&p, &canon(&cv)), "Docs/Jobs/cv.pdf");
        assert_eq!(shown(&p, &canon(&dl)), "Downloads/report.pdf");
    }

    #[test]
    fn nothing_outside_the_places_resolves() {
        let t = Temp::new("outside");
        let p = places(&t);
        let secret = t.file("Outside/secret.txt", b"s");
        let other_download = t.file("Downloads/bank.pdf", b"%PDF");
        t.file("Docs/ok.txt", b"ok");
        let refused = |given: &str| {
            let r = resolve(&p, given);
            assert!(r.is_err(), "{given} resolved to {r:?}");
        };
        refused(&secret.display().to_string());
        refused("Docs/../Outside/secret.txt");
        refused("Agent/../../Outside/secret.txt");
        refused("Agent/../bank.pdf");
        // Downloads it didn't cause aren't its to read.
        refused("Downloads/bank.pdf");
        refused("bank.pdf");
        refused(&other_download.display().to_string());
        refused("~/secret.txt");
        refused("~");
        refused("");
        refused("Docs");
        refused("Agent/missing.txt");
        refused("Nope/ok.txt");
        if cfg!(windows) {
            refused("C:secret.txt");
            refused("\\\\localhost\\C$\\Windows\\win.ini");
            refused("\\\\?\\C:\\Windows\\win.ini");
            refused("C:\\Windows\\win.ini");
            refused("Agent/NUL");
            refused("Docs/CON");
        } else {
            refused("/etc/passwd");
        }
        let msg = resolve(&p, &secret.display().to_string()).unwrap_err();
        assert!(msg.contains("shared"), "{msg}");
    }

    /// A link inside a shared folder that leads out of it (a symlink, or on Windows a junction,
    /// which needs no special rights) doesn't let the agent out.
    #[test]
    fn links_out_of_a_shared_folder_are_refused() {
        let t = Temp::new("links");
        let p = places(&t);
        t.file("Outside/secret.txt", b"s");
        let link = p.shared[0].join("escape");
        let made = if cfg!(windows) {
            std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&link)
                .arg(t.0.join("Outside"))
                .output()
                .is_ok_and(|o| o.status.success())
        } else {
            #[cfg(unix)]
            let made = std::os::unix::fs::symlink(t.0.join("Outside"), &link).is_ok();
            #[cfg(not(unix))]
            let made = false;
            made
        };
        assert!(made, "couldn't make a link to test with");
        assert!(fs::read_to_string(link.join("secret.txt")).is_ok(), "the link works");
        assert!(resolve(&p, "Docs/escape/secret.txt").is_err());
        assert!(resolve(&p, &link.join("secret.txt").display().to_string()).is_err());
        let (entries, _) = list(&p, "Docs").unwrap();
        assert!(entries.iter().any(|e| e.name == "escape"), "listed, but not followed");
        assert!(list(&p, "Docs/escape").is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(t.0.join("Outside/secret.txt"), p.shared[0].join("s.txt")).unwrap();
            assert!(resolve(&p, "Docs/s.txt").is_err());
        }
    }

    #[test]
    fn a_shared_folder_inside_another_place_is_fine_and_case_does_not_matter_on_windows() {
        let t = Temp::new("case");
        let p = places(&t);
        let f = t.file("Docs/Letter.txt", b"x");
        if cfg!(windows) {
            assert_eq!(resolve(&p, "docs/letter.TXT").unwrap(), canon(&f));
            let upper = PathBuf::from(f.display().to_string().to_uppercase());
            assert_eq!(resolve(&p, &upper.display().to_string()).unwrap(), canon(&f));
        }
    }

    #[test]
    fn shared_folders_go_by_their_names() {
        let names = shared_names(&[PathBuf::from("/a/Docs"), PathBuf::from("/b/Docs"), PathBuf::from("/c/CVs"), PathBuf::from("/d/docs")]);
        assert_eq!(names, ["Docs", "Docs (2)", "CVs", "docs (3)"]);
    }

    // ------------------------------------------------------------ listing and reading

    #[test]
    fn listing_places() {
        let t = Temp::new("list");
        let mut p = places(&t);
        assert_eq!(list(&p, "outputs").unwrap().0, [], "no outputs yet: empty");
        t.file("Downloads/Agent/a.csv", b"12345");
        t.file("Docs/sub/inner.txt", b"x");
        t.file("Docs/.hidden", b"x");
        t.file("Docs/top.md", b"x");
        let dl = t.file("Downloads/report.pdf", b"%PDF-1");
        t.file("Downloads/other.pdf", b"x");
        p.caused.push(dl);
        let (out, total) = list(&p, "outputs").unwrap();
        assert_eq!((out.len(), total), (1, 1));
        assert_eq!((out[0].name.as_str(), out[0].bytes, out[0].dir), ("a.csv", 5, false));
        assert!(out[0].modified > 1_600_000_000);
        let (docs, _) = list(&p, "Docs").unwrap();
        let mut names: Vec<_> = docs.iter().map(|e| (e.name.as_str(), e.dir)).collect();
        names.sort();
        assert_eq!(names, [("sub", true), ("top.md", false)], "no hidden files");
        assert_eq!(list(&p, "docs/sub").unwrap().0[0].name, "inner.txt");
        let (dls, _) = list(&p, "downloads").unwrap();
        assert_eq!(dls.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["report.pdf"], "only the agent's downloads");
        assert!(list(&p, "Docs/../Outside").is_err());
        assert!(list(&p, "Elsewhere").unwrap_err().contains("Docs"), "names the places there are");
        assert!(list(&p, "Docs/top.md").is_err(), "not a folder");
    }

    #[test]
    fn listing_stops_at_the_limit() {
        let t = Temp::new("many");
        let p = places(&t);
        for i in 0..LIST_MAX + 5 {
            t.file(&format!("Docs/f{i}.txt"), b"");
        }
        let (entries, total) = list(&p, "Docs").unwrap();
        assert_eq!((entries.len(), total), (LIST_MAX, LIST_MAX + 5));
    }

    #[test]
    fn reading_text_and_binary() {
        let t = Temp::new("read");
        let p = places(&t);
        t.file("Docs/notes.md", "\u{feff}# Notes\nCafé".as_bytes());
        t.file("Docs/data.json", b"{\"a\":1}");
        t.file("Docs/cv.pdf", b"%PDF-1.7\n\x00\x01binary");
        t.file("Docs/photo.png", &[0x89, b'P', b'N', b'G', 0, 0, 1, 2]);
        t.file("Docs/latin1.txt", &[b'c', b'a', b'f', 0xE9]);
        let mut utf16 = vec![0xFF, 0xFE];
        utf16.extend("hé".encode_utf16().flat_map(u16::to_le_bytes));
        t.file("Docs/wide.txt", &utf16);
        let r = read(&p, "Docs/notes.md").unwrap();
        assert_eq!((r.shown.as_str(), r.name.as_str(), r.bytes), ("Docs/notes.md", "notes.md", 16));
        assert_eq!(r.content, Content::Text { text: "# Notes\nCafé".into(), truncated: false });
        assert_eq!(read(&p, "Docs/data.json").unwrap().content, Content::Text { text: "{\"a\":1}".into(), truncated: false });
        assert_eq!(read(&p, "Docs/cv.pdf").unwrap().content, Content::Pdf);
        assert_eq!(read(&p, "Docs/photo.png").unwrap().content, Content::Binary);
        assert_eq!(read(&p, "Docs/wide.txt").unwrap().content, Content::Text { text: "hé".into(), truncated: false });
        // Not UTF-8: read as Windows-1252/Latin-1 rather than refused.
        assert_eq!(read(&p, "Docs/latin1.txt").unwrap().content, Content::Text { text: "café".into(), truncated: false });
        assert!(read(&p, "Docs").is_err(), "a folder isn't a file");
    }

    #[test]
    fn reading_is_capped() {
        let t = Temp::new("cap");
        let p = places(&t);
        t.file("Docs/long.txt", "é".repeat(READ_CHARS + 10).as_bytes());
        match read(&p, "Docs/long.txt").unwrap().content {
            Content::Text { text, truncated } => assert!(truncated && text.chars().count() == READ_CHARS),
            other => panic!("{other:?}"),
        }
        let f = fs::File::create(p.shared[0].join("huge.txt")).unwrap();
        f.set_len(READ_MAX + 1).unwrap();
        assert!(read(&p, "Docs/huge.txt").unwrap_err().contains("10 MB"));
    }

    // ------------------------------------------------------------ uploads and opening

    #[test]
    fn file_input_accept_lists() {
        assert!(accepts("", "anything.bin"));
        assert!(accepts(".pdf,.doc,.docx", "cv.PDF"));
        assert!(accepts(".pdf, .docx", "cv.docx"));
        assert!(!accepts(".pdf,.docx", "cv.png"));
        assert!(accepts("image/*", "me.JPG"));
        assert!(!accepts("image/*", "cv.pdf"));
        assert!(accepts("application/pdf", "cv.pdf"));
        assert!(accepts("image/png,application/pdf", "cv.pdf"));
        assert!(!accepts("video/*", "clip.txt"));
        assert!(accepts("text/csv", "a.csv"));
        // A type the agent can't tell from a name isn't held against it.
        assert!(accepts("application/x-custom", "data.bin"));
        assert!(!accepts(".pdf", "no-extension"));
    }

    #[test]
    fn mime_types() {
        assert_eq!(mime("a.PDF"), "application/pdf");
        assert_eq!(mime("a.csv"), "text/csv");
        assert_eq!(mime("a.jpeg"), "image/jpeg");
        assert_eq!(mime("a.docx"), "application/vnd.openxmlformats-officedocument.wordprocessingml.document");
        assert_eq!(mime("a"), "application/octet-stream");
    }

    #[test]
    fn only_documents_open_from_the_panel() {
        for ok in ["a.csv", "a.md", "a.TXT", "a.html", "a.json", "a.pdf", "a.png", "a.docx", "a.xlsx"] {
            assert!(opens_safely(ok), "{ok}");
        }
        for no in ["setup.exe", "a.bat", "a.cmd", "a.ps1", "a.js", "a.vbs", "a.lnk", "a.msi", "a.app", "a.command", "a.sh", "a.dmg", "a.pkg", "noext", "a.pdf.exe", "a.scr", "a.jar", "a.hta"] {
            assert!(!opens_safely(no), "{no}");
        }
    }

    #[test]
    fn verbatim_prefixes_come_off() {
        assert_eq!(plain(Path::new(r"\\?\C:\Users\me\x.pdf")), PathBuf::from(r"C:\Users\me\x.pdf"));
        assert_eq!(plain(Path::new(r"\\?\UNC\server\share\x.pdf")), PathBuf::from(r"\\server\share\x.pdf"));
        assert_eq!(plain(Path::new("/Users/me/x.pdf")), PathBuf::from("/Users/me/x.pdf"));
    }

    #[test]
    fn dates_and_sizes() {
        assert_eq!(date(0), "unknown");
        assert_eq!(date(1_765_116_180), "2025-12-07 14:03 UTC");
        assert_eq!(date(951_782_400), "2000-02-29 00:00 UTC");
        assert_eq!(size(0), "0 bytes");
        assert_eq!(size(1), "1 byte");
        assert_eq!(size(2_048), "2 KB");
        assert_eq!(size(1_258_291), "1.2 MB");
    }

    #[test]
    fn download_states() {
        assert_eq!(DownloadState::Interrupted("cancelled".into()).name(), "interrupted");
        assert_eq!(DownloadState::Completed.name(), "completed");
    }

}
