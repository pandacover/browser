//! History, bookmarks, archived tabs and download records, kept in the profile's `library.json`.

use std::{
    borrow::Cow,
    cmp::{Ordering, Reverse},
    collections::{HashMap, HashSet},
    ops::{Deref, DerefMut},
    path::PathBuf,
    sync::Arc,
};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::agent::files::DownloadState;

pub(crate) const MAX_HISTORY: usize = 10_000;
pub(crate) const HISTORY_WINDOW: u64 = 90 * DAY;
const MAX_ARCHIVE: usize = 500;
const MAX_DOWNLOADS: usize = 500;
/// Favicons are usually short URLs; the odd huge data: URI isn't worth keeping.
const MAX_FAVICON_LEN: usize = 2048;
const DAY: u64 = 24 * 60 * 60;

#[derive(Clone, Debug, Default, PartialEq, Hash)]
pub struct Page {
    pub url: String,
    pub title: String,
    pub favicon: String,
}

impl Page {
    pub fn new(url: &str, title: &str, favicon: &str) -> Self {
        let favicon = if favicon.len() > MAX_FAVICON_LEN { "" } else { favicon };
        Page { url: url.to_string(), title: title.to_string(), favicon: favicon.to_string() }
    }

    /// Keep selections within the message limit even when the page URLs are long.
    pub fn library_key(&self) -> String {
        URL_SAFE_NO_PAD.encode(Sha256::digest(self.url.as_bytes()))
    }
}

#[derive(Clone)]
pub struct Visit {
    pub page: Page,
    pub visits: u32,
    /// Unix seconds.
    pub last: u64,
}

#[derive(Clone)]
pub struct Archived {
    pub page: Page,
    /// When it was archived, in Unix seconds.
    pub at: u64,
}

#[derive(Clone)]
pub struct SavedDownload {
    pub id: u64,
    pub path: PathBuf,
    pub at: u64,
    pub bytes: u64,
    pub state: DownloadState,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Bookmark,
    History,
    Archived,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Bookmark => "bookmark",
            Kind::History => "history",
            Kind::Archived => "archived",
        }
    }
}

/// An edit followed by Backspace often repeats an expensive lookup. Weak pointers
/// invalidate even on an in-place change (Arc::make_mut detaches weak references)
/// without making the next visit clone the entire history.
#[derive(Default)]
pub(crate) struct SearchCache(std::cell::RefCell<CachedResults>);

#[derive(Default)]
struct CachedResults {
    history: std::sync::Weak<Vec<Visit>>,
    bookmarks: std::sync::Weak<Vec<Page>>,
    rows: std::collections::VecDeque<(String, u64, usize, Vec<Suggestion>)>,
}

impl SearchCache {
    pub fn search(&self, library: &Library, text: &str, now: u64, limit: usize) -> Vec<Suggestion> {
        if text.len() > 256 { return library.search(text, now, limit); }
        let mut cache = self.0.borrow_mut();
        let history = Arc::downgrade(&library.history.0);
        let bookmarks = Arc::downgrade(&library.bookmarks.0);
        if !cache.history.ptr_eq(&history) || !cache.bookmarks.ptr_eq(&bookmarks) {
            *cache = CachedResults { history, bookmarks, ..Default::default() };
        }
        if let Some((_, _, _, results)) = cache.rows.iter().find(|(q, t, n, _)|
            q == text && *n == limit && now.checked_sub(*t).is_some_and(|age| age < 30)) {
            return results.clone();
        }
        let results = library.search(text, now, limit);
        cache.rows.truncate(7);
        cache.rows.push_front((text.to_owned(), now, limit, results.clone()));
        results
    }
}

#[derive(Clone, Debug)]
pub struct Suggestion {
    pub kind: Kind,
    pub page: Page,
    /// Last visit, or when it was archived.
    pub at: u64,
}

#[derive(Clone, Default)]
pub struct Library {
    /// Unordered; search sorts what it finds.
    pub history: Entries<Visit>,
    /// Newest first.
    pub bookmarks: Entries<Page>,
    /// Newest first.
    pub archive: Entries<Archived>,
    /// Newest first.
    pub downloads: Entries<SavedDownload>,
    /// Download events can still arrive for records removed during this session.
    removed_downloads: Arc<HashSet<u64>>,
    /// Changed since it was last handed to the storage writer.
    pub dirty: bool,
}

/// Space-efficient snapshots for autosave and import. Only the first mutation to a shared
/// collection copies it. Readers keep an immutable view of the version they started with.
#[derive(Clone)]
pub struct Entries<T>(Arc<Vec<T>>);

impl<T> Default for Entries<T> {
    fn default() -> Self { Self(Arc::default()) }
}

impl<T> FromIterator<T> for Entries<T> {
    fn from_iter<I: IntoIterator<Item = T>>(items: I) -> Self { Self(Arc::new(items.into_iter().collect())) }
}

impl<T> Deref for Entries<T> {
    type Target = Vec<T>;
    fn deref(&self) -> &Vec<T> { &self.0 }
}

impl<T: Clone> DerefMut for Entries<T> {
    fn deref_mut(&mut self) -> &mut Vec<T> { Arc::make_mut(&mut self.0) }
}

impl<T: Clone> Entries<T> {
    fn remove_matching(&mut self, matches: impl Fn(&T) -> bool) -> bool {
        if !self.iter().any(&matches) {
            return false;
        }
        self.retain(|entry| !matches(entry));
        true
    }
}

impl<'a, T> IntoIterator for &'a Entries<T> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;
    fn into_iter(self) -> Self::IntoIter { self.iter() }
}

/// Only real web pages (and local files) go into history and the archive.
pub fn recordable(url: &str) -> bool {
    (url.starts_with("https://") || url.starts_with("http://") || url.starts_with("file:"))
        && !url.starts_with("https://browser.ui/")
}

/// "https://www.github.com/x" -> "github.com/x"
fn bare(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    rest.strip_prefix("www.").unwrap_or(rest)
}

impl Library {
    pub fn same_snapshot(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.history.0, &other.history.0)
            && Arc::ptr_eq(&self.bookmarks.0, &other.bookmarks.0)
            && Arc::ptr_eq(&self.archive.0, &other.archive.0)
            && Arc::ptr_eq(&self.downloads.0, &other.downloads.0)
    }

    #[cfg(test)]
    pub fn from_json(text: &str) -> Library {
        Self::parse(text).unwrap_or_default()
    }

    pub fn parse(text: &str) -> Option<Library> {
        let v = serde_json::from_str::<Value>(text).ok()?;
        let fields = ["history", "bookmarks", "archive", "downloads"];
        if !fields.iter().any(|key| v.get(key).is_some())
            || fields.iter().any(|key| v.get(key).is_some_and(|value| !value.is_array()))
        {
            return None;
        }
        let s = |v: &Value| v.as_str().unwrap_or_default().to_string();
        let page = |v: &Value| Page::new(&s(&v["url"]), &s(&v["title"]), &s(&v["favicon"]));
        let list = |key: &str| v[key].as_array().into_iter().flatten();
        let ok = |p: &Page| recordable(&p.url);
        // Library rows are keyed by URL. Duplicate keys in a saved profile prevent
        // the whole page from rendering, so reconcile them before pagination.
        let mut history = Entries::<Visit>::default();
        let mut positions = HashMap::new();
        for item in list("history") {
            let Some(url) = item["url"].as_str().filter(|url| recordable(url)) else { continue };
            let visits = item["visits"].as_u64().unwrap_or(1).min(u32::MAX as u64) as u32;
            let last = item["last"].as_u64().unwrap_or(0);
            let index = *positions.entry(url).or_insert(history.len());
            if let Some(existing) = history.get_mut(index) {
                existing.visits = existing.visits.max(visits);
                if last > existing.last {
                    existing.last = last;
                    let newer = page(item);
                    if !newer.title.is_empty() { existing.page.title = newer.title; }
                    if !newer.favicon.is_empty() { existing.page.favicon = newer.favicon; }
                }
            } else {
                history.push(Visit { page: page(item), visits, last });
            }
        }
        let mut saved = HashSet::new();
        Some(Library {
            history,
            bookmarks: list("bookmarks")
                .filter(|item| item["url"].as_str().is_some_and(|url| recordable(url) && saved.insert(url)))
                .map(page).collect(),
            archive: list("archive")
                .map(|e| Archived { page: page(e), at: e["at"].as_u64().unwrap_or(0) })
                .filter(|e| ok(&e.page))
                .collect(),
            downloads: list("downloads").take(MAX_DOWNLOADS).enumerate().filter_map(|(index, e)| {
                let state = match e["state"].as_str()? {
                    "completed" => DownloadState::Completed,
                    "interrupted" => DownloadState::Interrupted(s(&e["reason"])),
                    "in_progress" => DownloadState::Interrupted("Browser closed before it finished".into()),
                    _ => return None,
                };
                Some(SavedDownload {
                    id: (MAX_DOWNLOADS - index) as u64,
                    path: PathBuf::from(e["path"].as_str()?),
                    at: e["at"].as_u64()?,
                    bytes: e["bytes"].as_u64().unwrap_or(0),
                    state,
                })
            }).collect(),
            removed_downloads: Arc::default(),
            dirty: false,
        })
    }

    pub fn to_json(&self) -> String {
        let page = |p: &Page| json!({ "url": p.url, "title": p.title, "favicon": p.favicon });
        json!({
            "version": 1,
            "history": self.history.iter().map(|e| {
                let mut v = page(&e.page);
                v["visits"] = e.visits.into();
                v["last"] = e.last.into();
                v
            }).collect::<Vec<_>>(),
            "bookmarks": self.bookmarks.iter().map(page).collect::<Vec<_>>(),
            "archive": self.archive.iter().map(|e| {
                let mut v = page(&e.page);
                v["at"] = e.at.into();
                v
            }).collect::<Vec<_>>(),
            "downloads": self.downloads.iter().map(|e| json!({
                "path": e.path.to_string_lossy(), "at": e.at, "bytes": e.bytes,
                "state": e.state.name(),
                "reason": match &e.state { DownloadState::Interrupted(reason) => reason, _ => "" },
            })).collect::<Vec<_>>(),
        })
        .to_string()
    }

    pub fn record_download(&mut self, run_id: u64, path: PathBuf, bytes: u64, state: DownloadState, now: u64) -> bool {
        // The engine uses unique IDs within a session. Reserve the low IDs for restored records.
        let id = MAX_DOWNLOADS as u64 + 1 + run_id;
        if self.removed_downloads.contains(&id) {
            return false;
        }
        if let Some(i) = self.downloads.iter().position(|d| d.id == id) {
            let download = &mut self.downloads[i];
            if !path.as_os_str().is_empty() {
                download.path = path;
            }
            download.bytes = bytes;
            download.state = state;
        } else {
            self.downloads.insert(0, SavedDownload { id, path, at: now, bytes, state });
        }
        let mut count = 0;
        self.downloads.retain(|download| {
            count += 1;
            count <= MAX_DOWNLOADS || download.state == DownloadState::InProgress
        });
        self.dirty = true;
        true
    }

    pub fn remove_downloads(&mut self, ids: &HashSet<u64>) -> bool {
        let removed: Vec<_> = self.downloads.iter().filter(|d| ids.contains(&d.id)).map(|d| d.id).collect();
        if removed.is_empty() {
            return false;
        }
        Arc::make_mut(&mut self.removed_downloads).extend(removed);
        self.downloads.retain(|d| !ids.contains(&d.id));
        self.dirty = true;
        true
    }

    // ------------------------------------------------------------ history

    pub fn remove_history(&mut self, keys: &HashSet<&str>) -> bool {
        let changed = self.history.remove_matching(|visit| keys.contains(visit.page.library_key().as_str()));
        self.dirty |= changed;
        changed
    }

    /// A page was opened (a new URL in a tab).
    pub fn record_visit(&mut self, page: Page, now: u64) {
        if !recordable(&page.url) {
            return;
        }
        match self.history.iter_mut().find(|e| e.page.url == page.url) {
            Some(e) => {
                e.visits = e.visits.saturating_add(1);
                e.last = now;
                if !page.title.is_empty() {
                    e.page.title = page.title;
                }
                if !page.favicon.is_empty() {
                    e.page.favicon = page.favicon;
                }
            }
            None => self.history.push(Visit { page, visits: 1, last: now }),
        }
        if self.history.len() > MAX_HISTORY {
            self.history.sort_by_key(|e| std::cmp::Reverse(e.last));
            self.history.truncate(MAX_HISTORY);
        }
        self.dirty = true;
    }

    /// The title or icon of a page arrived after it was recorded.
    pub fn update_page(&mut self, page: &Page) {
        let mut changed = false;
        let mut update = |p: &mut Page| {
            if !page.title.is_empty() && p.title != page.title {
                p.title = page.title.clone();
                changed = true;
            }
            if !page.favicon.is_empty() && p.favicon != page.favicon {
                p.favicon = page.favicon.clone();
                changed = true;
            }
        };
        let needs_update = |p: &Page| p.url == page.url
            && ((!page.title.is_empty() && p.title != page.title) || (!page.favicon.is_empty() && p.favicon != page.favicon));
        if let Some(i) = self.history.iter().position(|e| needs_update(&e.page)) {
            update(&mut self.history[i].page);
        }
        if let Some(i) = self.bookmarks.iter().position(needs_update) {
            update(&mut self.bookmarks[i]);
        }
        self.dirty |= changed;
    }

    /// Forget history older than the limit.
    pub fn prune(&mut self, now: u64) {
        let recent = |e: &Visit| now.saturating_sub(e.last) < HISTORY_WINDOW;
        if self.history.iter().any(|e| !recent(e)) {
            self.history.retain(recent);
            self.dirty = true;
        }
    }

    /// Merge an imported library without duplicating existing URLs or replacing local bookmarks.
    /// Counts include only new entries that fit inside the library's existing limits.
    pub fn merge_import(&mut self, bookmarks: Vec<Page>, history: Vec<Visit>, archive: Vec<Archived>, now: u64) -> [usize; 3] {
        let mut saved: HashSet<_> = self.bookmarks.iter().map(|p| p.url.clone()).collect();
        let mut new_bookmarks: Vec<_> = bookmarks.into_iter().filter(|p| recordable(&p.url) && saved.insert(p.url.clone())).collect();
        let count_bookmarks = new_bookmarks.len();
        if count_bookmarks != 0 {
            new_bookmarks.append(&mut self.bookmarks);
            self.bookmarks = Entries(Arc::new(new_bookmarks));
            self.dirty = true;
        }

        self.prune(now);
        let mut positions: HashMap<_, _> = self.history.iter().enumerate().map(|(i, v)| (v.page.url.clone(), i)).collect();
        let mut added_history = HashSet::new();
        for visit in history.into_iter().filter(|v| recordable(&v.page.url) && now.saturating_sub(v.last) < HISTORY_WINDOW) {
            let Some(&i) = positions.get(&visit.page.url) else {
                added_history.insert(visit.page.url.clone());
                positions.insert(visit.page.url.clone(), self.history.len());
                self.history.push(visit);
                continue;
            };
            let existing = &mut self.history[i];
            if visit.last > existing.last {
                existing.last = visit.last;
                if !visit.page.title.is_empty() {
                    existing.page.title = visit.page.title;
                }
                self.dirty = true;
            }
            if visit.visits > existing.visits {
                existing.visits = visit.visits;
                self.dirty = true;
            }
        }
        if self.history.len() > MAX_HISTORY {
            self.history.sort_by_key(|v| Reverse(v.last));
            self.history.truncate(MAX_HISTORY);
        }
        let count_history = self.history.iter().filter(|v| added_history.contains(&v.page.url)).count();

        let mut positions: HashMap<_, _> = self.archive.iter().enumerate().map(|(i, v)| (v.page.url.clone(), i)).collect();
        let mut added_archive = HashSet::new();
        for item in archive.into_iter().filter(|a| recordable(&a.page.url)) {
            if let Some(&i) = positions.get(&item.page.url) {
                if item.at > self.archive[i].at {
                    self.archive[i] = item;
                    self.dirty = true;
                }
            } else {
                added_archive.insert(item.page.url.clone());
                positions.insert(item.page.url.clone(), self.archive.len());
                self.archive.push(item);
            }
        }
        self.archive.sort_by_key(|a| Reverse(a.at));
        self.archive.truncate(MAX_ARCHIVE);
        let count_archive = self.archive.iter().filter(|a| added_archive.contains(&a.page.url)).count();
        self.dirty |= count_history > 0 || count_archive > 0;
        [count_bookmarks, count_history, count_archive]
    }

    // ------------------------------------------------------------ bookmarks

    pub fn remove_bookmarks(&mut self, keys: &HashSet<&str>) -> bool {
        let changed = self.bookmarks.remove_matching(|page| keys.contains(page.library_key().as_str()));
        self.dirty |= changed;
        changed
    }

    pub fn is_bookmarked(&self, url: &str) -> bool {
        self.bookmarks.iter().any(|b| b.url == url)
    }

    /// Returns whether the page is bookmarked now.
    pub fn toggle_bookmark(&mut self, page: Page) -> bool {
        if !recordable(&page.url) {
            return false;
        }
        self.dirty = true;
        if let Some(i) = self.bookmarks.iter().position(|b| b.url == page.url) {
            self.bookmarks.remove(i);
            false
        } else {
            self.bookmarks.insert(0, page);
            true
        }
    }

    // ------------------------------------------------------------ archive

    /// A tab was closed or archived automatically.
    pub fn archive(&mut self, page: Page, now: u64) {
        if !recordable(&page.url) {
            return;
        }
        self.archive.retain(|a| a.page.url != page.url);
        self.archive.insert(0, Archived { page, at: now });
        self.archive.truncate(MAX_ARCHIVE);
        self.dirty = true;
    }

    /// Take a page back out of the archive (it's open again).
    pub fn unarchive(&mut self, url: &str) {
        if self.archive.iter().any(|a| a.page.url == url) {
            self.archive.retain(|a| a.page.url != url);
            self.dirty = true;
        }
    }

    // ------------------------------------------------------------ search

    /// Bookmarks and history matching every word of `query`, best first.
    pub fn search(&self, query: &str, now: u64, limit: usize) -> Vec<Suggestion> {
        let words = words(query);
        if words.is_empty() || limit == 0 {
            return Vec::new();
        }
        let mut bookmarks: HashMap<&str, Option<&Visit>> = self.bookmarks.iter().map(|p| (p.url.as_str(), None)).collect();
        let mut found = Vec::new();
        for (i, e) in self.history.iter().enumerate() {
            if let Some(visit) = bookmarks.get_mut(e.page.url.as_str()) {
                // Even if a loaded library repeats a URL, use its first visit record.
                visit.get_or_insert(e);
                continue;
            }
            if let Some(s) = match_score(&e.page.url, &e.page.title, &words) {
                let score = s + frecency(e.visits, e.last, now);
                found.push((score, e.last, self.bookmarks.len() + i, Kind::History, &e.page));
            }
        }
        for (i, b) in self.bookmarks.iter().enumerate() {
            if let Some(s) = match_score(&b.url, &b.title, &words) {
                let (visits, last) = bookmarks[b.url.as_str()].map_or((0, 0), |e| (e.visits, e.last));
                let score = s + 4.0 + frecency(visits, last, now);
                found.push((score, last, i, Kind::Bookmark, b));
            }
        }
        // Keep the original stable order for ties, including at the cutoff.
        keep_top(&mut found, limit, |a, b| b.0.total_cmp(&a.0).then(b.1.cmp(&a.1)).then(a.2.cmp(&b.2)));
        found.into_iter().map(|(_, at, _, kind, page)| Suggestion { kind, page: page.clone(), at }).collect()
    }

    /// The newest visits, excluding URLs shown as bookmarks, for the empty omnibox.
    pub fn recent_unbookmarked(&self, limit: usize) -> Vec<&Visit> {
        if limit == 0 {
            return Vec::new();
        }
        let by_recency = |(i, a): &(usize, &Visit), (j, b): &(usize, &Visit)| b.last.cmp(&a.last).then(i.cmp(j));
        let sorted = self.history.is_sorted_by(|a, b| a.last >= b.last);
        // Probe a bounded set of recent visits before indexing the whole bookmark list.
        // This is usually enough to fill the empty omnibox.
        const PROBE_VISITS: usize = 20;
        if limit <= PROBE_VISITS {
            let shortlist: Vec<_> = if sorted {
                self.history.iter().take(PROBE_VISITS).collect()
            } else {
                let mut ranked: Vec<_> = self.history.iter().enumerate().collect();
                keep_top(&mut ranked, PROBE_VISITS, by_recency);
                ranked.into_iter().map(|(_, visit)| visit).collect()
            };
            let recent: Vec<_> = shortlist.iter().copied().filter(|v| !self.is_bookmarked(&v.page.url)).take(limit).collect();
            if recent.len() == limit || shortlist.len() == self.history.len() {
                return recent;
            }
        }
        let bookmarks: HashSet<&str> = self.bookmarks.iter().map(|p| p.url.as_str()).collect();
        let available = self.history.iter().filter(|v| !bookmarks.contains(v.page.url.as_str()));
        if sorted {
            return available.take(limit).collect();
        }
        let mut recent: Vec<_> = available.enumerate().collect();
        keep_top(&mut recent, limit, by_recency);
        recent.into_iter().map(|(_, v)| v).collect()
    }

    /// History from the last `days` days that shares words with a message (not every word,
    /// as `search` needs: a sentence rarely matches whole). Short and common words don't count.
    /// Most matching words first, then the most recent.
    pub fn recent_matching(&self, text: &str, now: u64, days: u64, limit: usize) -> Vec<&Visit> {
        let words: Vec<String> = words(text)
            .into_iter()
            .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()).to_string())
            .filter(|w| w.chars().count() >= 3 && !STOP_WORDS.contains(&w.as_str()))
            .collect();
        if words.is_empty() {
            return Vec::new();
        }
        let mut found: Vec<(usize, &Visit)> = self
            .history
            .iter()
            .filter(|e| now.saturating_sub(e.last) < days * DAY)
            .filter_map(|e| {
                let hay = format!("{} {}", e.page.title.to_lowercase(), bare(&e.page.url).to_lowercase());
                let n = words.iter().filter(|w| hay.contains(w.as_str())).count();
                (n > 0).then_some((n, e))
            })
            .collect();
        found.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.last.cmp(&a.1.last)));
        found.into_iter().take(limit).map(|(_, e)| e).collect()
    }

    /// Archived tabs matching `query` (all of them when it's empty), newest first.
    pub fn search_archive(&self, query: &str, limit: usize) -> Vec<Suggestion> {
        let words = words(query);
        self.archive
            .iter()
            .filter(|a| words.is_empty() || match_score(&a.page.url, &a.page.title, &words).is_some())
            .take(limit)
            .map(|a| Suggestion { kind: Kind::Archived, page: a.page.clone(), at: a.at })
            .collect()
    }
}

/// Words too common to say what a message is about.
const STOP_WORDS: [&str; 40] = [
    "the", "and", "for", "you", "your", "with", "about", "from", "that", "this", "what", "which", "was", "were", "are",
    "have", "has", "had", "can", "could", "would", "should", "find", "read", "show", "tell", "page", "pages", "one",
    "all", "any", "how", "why", "when", "where", "who", "did", "does", "into", "out",
];

fn words(query: &str) -> Vec<String> {
    query.split_whitespace().map(str::to_lowercase).collect()
}

/// Partition the borrowed candidates and sort only the results we will return.
fn keep_top<T>(items: &mut Vec<T>, limit: usize, compare: impl FnMut(&T, &T) -> Ordering + Copy) {
    if items.len() > limit {
        items.select_nth_unstable_by(limit, compare);
        items.truncate(limit);
    }
    items.sort_unstable_by(compare);
}

fn lowercase(text: &str) -> Cow<'_, str> {
    if text.bytes().any(|b| !b.is_ascii() || b.is_ascii_uppercase()) {
        Cow::Owned(text.to_lowercase())
    } else {
        Cow::Borrowed(text)
    }
}

/// None unless every word appears in the title or the URL. Higher when the site's name
/// starts with what was typed, or a word of the title does.
fn match_score(url: &str, title: &str, words: &[String]) -> Option<f64> {
    let url_l = lowercase(bare(url));
    let mut title_l = None;
    let mut score = 0.0;
    for (i, w) in words.iter().enumerate() {
        if i == 0 && url_l.starts_with(w.as_str()) {
            score += 6.0;
            continue;
        }
        let in_url = url_l.contains(w.as_str());
        let title_l = title_l.get_or_insert_with(|| lowercase(title));
        let in_title = title_l.contains(w.as_str());
        if !in_url && !in_title {
            return None;
        }
        if title_l.split(|c: char| !c.is_alphanumeric()).any(|t| t.starts_with(w.as_str())) {
            score += 2.0;
        } else if in_url && url_l.split(['.', '/', '-', '?', '=']).any(|t| t.starts_with(w.as_str())) {
            score += 1.0;
        }
    }
    Some(score)
}

/// How often and how recently a page was visited.
fn frecency(visits: u32, last: u64, now: u64) -> f64 {
    let age = now.saturating_sub(last);
    let recency = if last == 0 {
        0.0
    } else if age < DAY {
        3.0
    } else if age < 7 * DAY {
        2.0
    } else if age < 30 * DAY {
        1.0
    } else {
        0.0
    };
    (visits as f64).ln_1p() * 2.0 + recency
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_800_000_000;

    fn page(url: &str, title: &str) -> Page {
        Page::new(url, title, "")
    }

    fn urls(found: &[Suggestion]) -> Vec<&str> {
        found.iter().map(|s| s.page.url.as_str()).collect()
    }

    #[test]
    fn repeated_saved_urls_restore_one_row_per_section() {
        let mut lib = Library::from_json(r#"{
            "bookmarks": [
                {"url":"https://a.test/","title":"Pinned"},
                {"url":"https://b.test/"},
                {"url":"https://a.test/","title":"Old name"}
            ],
            "history": [
                {"url":"https://a.test/","title":"Old","last":1,"visits":7,"favicon":"icon"},
                {"url":"https://a.test/?q=1","last":2},
                {"url":"https://a.test/","title":"New","last":3,"visits":2}
            ]
        }"#);
        assert_eq!(lib.bookmarks.len(), 2);
        assert_eq!(lib.bookmarks[0].title, "Pinned");
        assert_eq!(lib.bookmarks[1].url, "https://b.test/");
        assert_eq!(lib.history.len(), 2);
        let visit = &lib.history[0];
        assert_eq!((visit.last, visit.visits), (3, 7));
        assert_eq!(visit.page, Page::new("https://a.test/", "New", "icon"));
        let key = visit.page.library_key();
        assert!(lib.remove_history(&HashSet::from([key.as_str()])));
        let restored = Library::from_json(&lib.to_json());
        assert_eq!(restored.history.len(), 1);
        assert_eq!(restored.history[0].page.url, "https://a.test/?q=1");
        assert_eq!(restored.bookmarks.len(), 2);
    }

    #[test]
    fn command_cache_follows_bookmarks_history_and_deletions() {
        let cache = SearchCache::default();
        let mut lib = Library::default();
        let lookup = |l: &Library| cache.search(l, "one", NOW, 10);
        assert!(lookup(&lib).is_empty());
        let p = page("https://one.com", "One");
        lib.record_visit(p.clone(), NOW);
        assert_eq!(lookup(&lib)[0].kind, Kind::History);
        assert_eq!(lookup(&lib)[0].kind, Kind::History);
        lib.toggle_bookmark(p);
        assert_eq!(lookup(&lib)[0].kind, Kind::Bookmark);
        lib.history.clear();
        lib.bookmarks.clear();
        assert!(lookup(&lib).is_empty());
    }

    #[test]
    fn records_only_web_pages() {
        let mut lib = Library::default();
        lib.record_visit(page("https://browser.ui/newtab.html", "New Tab"), NOW);
        lib.record_visit(page("about:blank", ""), NOW);
        lib.record_visit(page("data:text/html,hi", ""), NOW);
        assert!(lib.history.is_empty());
        assert!(!lib.dirty);
        lib.record_visit(page("https://example.com/", "Example"), NOW);
        lib.record_visit(page("https://example.com/", ""), NOW + 5);
        assert_eq!(lib.history.len(), 1);
        assert_eq!(lib.history[0].visits, 2);
        assert_eq!(lib.history[0].last, NOW + 5);
        assert_eq!(lib.history[0].page.title, "Example", "an empty title doesn't overwrite");
        assert!(lib.dirty);
    }

    #[test]
    fn every_word_must_match() {
        let mut lib = Library::default();
        lib.record_visit(page("https://github.com/rust-lang/rust", "Rust language repo"), NOW);
        lib.record_visit(page("https://news.ycombinator.com/", "Hacker News"), NOW);
        assert_eq!(urls(&lib.search("rust repo", NOW, 10)), ["https://github.com/rust-lang/rust"]);
        assert_eq!(urls(&lib.search("HACKER", NOW, 10)), ["https://news.ycombinator.com/"]);
        assert!(lib.search("rust hacker", NOW, 10).is_empty());
        assert!(lib.search("   ", NOW, 10).is_empty());
    }

    #[test]
    fn site_name_prefix_ranks_first() {
        let mut lib = Library::default();
        // Mentions "git" in the title and was visited more, but its address doesn't start with it.
        for _ in 0..5 {
            lib.record_visit(page("https://example.com/how-to-git", "How to use git"), NOW);
        }
        lib.record_visit(page("https://www.github.com/", "GitHub"), NOW);
        assert_eq!(urls(&lib.search("git", NOW, 10))[0], "https://www.github.com/");
    }

    #[test]
    fn frequent_and_recent_ranks_higher() {
        let mut lib = Library::default();
        lib.record_visit(page("https://docs.example.com/old", "Docs old"), NOW - 60 * DAY);
        for _ in 0..3 {
            lib.record_visit(page("https://docs.example.com/new", "Docs new"), NOW - 60);
        }
        assert_eq!(urls(&lib.search("docs", NOW, 10)), ["https://docs.example.com/new", "https://docs.example.com/old"]);
    }

    #[test]
    fn bookmarks_rank_higher_and_are_not_repeated_as_history() {
        let mut lib = Library::default();
        // Visited a few more times than the bookmark, which still ranks first.
        for _ in 0..3 {
            lib.record_visit(page("https://a.example/", "Example A"), NOW);
        }
        lib.record_visit(page("https://b.example/", "Example B"), NOW);
        assert!(lib.toggle_bookmark(page("https://b.example/", "Example B")));
        assert!(lib.is_bookmarked("https://b.example/"));
        let found = lib.search("example", NOW, 10);
        assert_eq!(urls(&found), ["https://b.example/", "https://a.example/"]);
        assert_eq!(found[0].kind, Kind::Bookmark);
        assert_eq!(found[1].kind, Kind::History);
        assert!(!lib.toggle_bookmark(page("https://b.example/", "")));
        assert!(!lib.is_bookmarked("https://b.example/"));
        assert!(!lib.toggle_bookmark(page("https://browser.ui/newtab.html", "")), "can't bookmark the new tab page");
    }

    #[test]
    fn search_keeps_rank_ties_and_bookmark_filtering_at_the_cutoff() {
        let mut lib = Library::default();
        for url in ["https://a.example/", "https://b.example/"] {
            let b = page(url, "Docs");
            lib.bookmarks.push(b.clone());
            lib.history.push(Visit { page: b, visits: 0, last: NOW - 1 });
        }
        lib.bookmarks.push(page("https://hidden.example/", "Reading"));
        for (url, last, visits) in [
            ("https://a.example/", NOW, 100),
            ("https://docs.example/newer", NOW, 0),
            ("https://docs.example/older", NOW - 1, 0),
            ("https://hidden.example/", NOW, 100),
        ] {
            lib.history.push(Visit { page: page(url, "Docs"), visits, last });
        }
        let found = lib.search("docs", NOW, 3);
        assert_eq!(urls(&found), ["https://docs.example/newer", "https://a.example/", "https://b.example/"]);
        assert_eq!(found[1].at, NOW - 1);
        assert!(lib.search("docs", NOW, 0).is_empty());
    }

    #[test]
    fn recent_visits_skip_all_bookmarks_and_keep_history_order_for_ties() {
        let mut lib = Library::default();
        for i in 0..24 {
            let page = page(&format!("https://example.com/{i}"), "Docs");
            lib.bookmarks.push(page.clone());
            lib.history.push(Visit { page, visits: 1, last: NOW });
        }
        for (url, last) in [("older", NOW - 5), ("first", NOW - 1), ("second", NOW - 1)] {
            lib.history.push(Visit { page: page(&format!("https://{url}.example/"), "Docs"), visits: 1, last });
        }
        let result = |lib: &Library| lib.recent_unbookmarked(2).iter().map(|v| v.page.url.clone()).collect::<Vec<_>>();
        assert_eq!(result(&lib), ["https://first.example/", "https://second.example/"]);
        lib.history.sort_by_key(|v| Reverse(v.last));
        assert_eq!(result(&lib), ["https://first.example/", "https://second.example/"]);
        lib.bookmarks.clear();
        assert_eq!(result(&lib), ["https://example.com/0", "https://example.com/1"]);
    }

    #[test]
    fn archive_is_newest_first_without_duplicates() {
        let mut lib = Library::default();
        lib.archive(page("https://one.example/", "One"), NOW);
        lib.archive(page("https://two.example/", "Two"), NOW + 1);
        lib.archive(page("https://one.example/", "One"), NOW + 2);
        lib.archive(page("https://browser.ui/newtab.html", "New Tab"), NOW + 3);
        assert_eq!(urls(&lib.search_archive("", 10)), ["https://one.example/", "https://two.example/"]);
        assert_eq!(urls(&lib.search_archive("two", 10)), ["https://two.example/"]);
        lib.unarchive("https://one.example/");
        assert_eq!(urls(&lib.search_archive("", 10)), ["https://two.example/"]);
    }

    #[test]
    fn downloads_update_in_place_and_survive_a_restart() {
        let mut library = Library::from_json(r#"{"version":1,"bookmarks":[]}"#);
        library.record_download(1, "movie.mp4".into(), 0, DownloadState::InProgress, NOW);
        library.record_download(2, "other.pdf".into(), 0, DownloadState::InProgress, NOW + 1);
        library.record_download(1, "movie (2).mp4".into(), 100, DownloadState::Completed, NOW + 2);
        assert_eq!(library.downloads.len(), 2);
        assert_eq!(library.downloads[1].at, NOW);

        let mut restored = Library::from_json(&library.to_json());
        assert_eq!(restored.downloads[0].state, DownloadState::Interrupted("Browser closed before it finished".into()));
        assert_eq!(restored.downloads[1].state, DownloadState::Completed);
        assert_eq!(restored.downloads[1].path, PathBuf::from("movie (2).mp4"));
        assert_eq!(restored.downloads[1].bytes, 100);
        restored.record_download(1, "new.mp4".into(), 0, DownloadState::InProgress, NOW + 3);
        assert_eq!(restored.downloads.len(), 3, "the engine can reuse its download IDs after relaunch");
        assert_ne!(restored.downloads[0].id, restored.downloads[2].id);
    }

    #[test]
    fn library_deletion_persists_and_leaves_other_sections_intact() {
        let mut lib = Library::default();
        let first = page("https://first.example/", "First");
        let second = page("https://second.example/", "Second");
        for entry in [&first, &second] {
            lib.toggle_bookmark(entry.clone());
            lib.record_visit(entry.clone(), NOW);
            lib.archive(entry.clone(), NOW);
        }
        lib.record_visit(first.clone(), NOW + 1);
        lib.dirty = false;
        let first_key = first.library_key();
        let second_key = second.library_key();
        let snapshot = lib.clone();
        assert!(!lib.remove_bookmarks(&HashSet::from(["unknown"])));
        assert!(lib.same_snapshot(&snapshot));
        assert!(!lib.dirty);
        assert!(lib.remove_bookmarks(&HashSet::from([first_key.as_str()])));
        assert!(lib.dirty);
        assert_eq!(lib.history.len(), 2);
        assert!(lib.remove_history(&HashSet::from([first_key.as_str(), second_key.as_str()])));

        let restored = Library::from_json(&lib.to_json());
        assert!(!restored.is_bookmarked(&first.url));
        assert!(restored.is_bookmarked(&second.url));
        assert!(restored.history.is_empty());
        assert_eq!(restored.archive.len(), 2);
    }

    #[test]
    fn removed_downloads_stay_removed_after_late_events() {
        let mut lib = Library::default();
        lib.record_download(8, "finished.pdf".into(), 100, DownloadState::Completed, NOW);
        lib.record_download(9, "working.pdf".into(), 0, DownloadState::InProgress, NOW);
        lib.record_download(10, "newest.pdf".into(), 100, DownloadState::Completed, NOW);
        let newest = lib.downloads[0].id;
        let active = lib.downloads[1].id;
        lib.dirty = false;
        assert!(lib.remove_downloads(&HashSet::from([newest, active])));
        assert!(lib.dirty);
        assert!(!lib.record_download(9, "working.pdf".into(), 100, DownloadState::Completed, NOW));
        assert!(lib.record_download(11, "another.pdf".into(), 0, DownloadState::InProgress, NOW));
        assert!(!lib.remove_downloads(&HashSet::from([newest, active])));

        let restored = Library::from_json(&lib.to_json());
        let paths: Vec<_> = restored.downloads.iter().map(|d| d.path.to_str().unwrap()).collect();
        assert_eq!(paths, ["another.pdf", "finished.pdf"]);
    }

    #[test]
    fn prunes_old_history() {
        let mut lib = Library::default();
        lib.record_visit(page("https://old.example/", ""), NOW - 100 * DAY);
        lib.record_visit(page("https://new.example/", ""), NOW - DAY);
        lib.dirty = false;
        lib.prune(NOW);
        assert_eq!(lib.history.len(), 1);
        assert!(lib.dirty);
    }

    #[test]
    fn titles_and_icons_arriving_later_are_kept() {
        let mut lib = Library::default();
        lib.record_visit(page("https://example.com/", ""), NOW);
        lib.toggle_bookmark(page("https://example.com/", ""));
        lib.dirty = false;
        lib.update_page(&Page::new("https://example.com/", "Example", "https://example.com/favicon.ico"));
        assert!(lib.dirty);
        assert_eq!(lib.history[0].page.title, "Example");
        assert_eq!(lib.bookmarks[0].favicon, "https://example.com/favicon.ico");
    }

    #[test]
    fn round_trips_through_json() {
        let mut lib = Library::default();
        lib.record_visit(Page::new("https://example.com/", "Example", "https://example.com/i.ico"), NOW);
        lib.toggle_bookmark(page("https://b.example/", "B"));
        lib.archive(page("https://c.example/", "C"), NOW);
        let back = Library::from_json(&lib.to_json());
        assert_eq!(back.history.len(), 1);
        assert_eq!(back.history[0].page.favicon, "https://example.com/i.ico");
        assert_eq!(back.history[0].last, NOW);
        assert_eq!(back.bookmarks.as_slice(), &[page("https://b.example/", "B")]);
        assert_eq!(back.archive[0].at, NOW);
        assert!(!back.dirty);
        assert!(Library::from_json("not json").history.is_empty());
    }

    #[test]
    fn huge_favicons_are_dropped() {
        let big = "x".repeat(MAX_FAVICON_LEN + 1);
        assert_eq!(Page::new("https://a.example/", "", &big).favicon, "");
    }
    #[test]
    fn recent_pages_matching_a_message() {
        let mut lib = Library::default();
        lib.record_visit(page("https://energy.example/solar", "Solar panels: what to know"), NOW - DAY);
        lib.record_visit(page("https://energy.example/solar-roof", "Solar roof tiles"), NOW - 2 * DAY);
        lib.record_visit(page("https://old.example/solar-panels", "Solar panels in 2019"), NOW - 8 * DAY);
        lib.record_visit(page("https://news.example/", "The news"), NOW - 3600);
        lib.record_visit(page("https://about.example/", "About the yesterday article"), NOW - 3600);
        let found = lib.recent_matching("the article I read yesterday about solar panels", NOW, 7, 20);
        let urls: Vec<&str> = found.iter().map(|v| v.page.url.as_str()).collect();
        // Most words first (then the newest); only the last 7 days; little words ("the", "about", "I") don't count.
        assert_eq!(urls, ["https://about.example/", "https://energy.example/solar", "https://energy.example/solar-roof"]);
        assert!(lib.recent_matching("the and of", NOW, 7, 20).is_empty());
        assert!(lib.recent_matching("", NOW, 7, 20).is_empty());
        assert_eq!(lib.recent_matching("solar", NOW, 7, 1).len(), 1);
    }

    #[test]
    fn library_snapshots_detect_edits_during_an_import() {
        let page = |url| Page::new(url, "", "");
        let mut live = Library::default();
        let base = live.clone();
        let mut merged = base.clone();
        merged.merge_import(vec![page("https://imported.example/")], vec![], vec![], 1);
        assert!(live.same_snapshot(&base));
        assert!(!merged.same_snapshot(&base));

        live.record_visit(page("https://opened.example/"), 1);
        live.toggle_bookmark(page("https://bookmarked.example/"));
        live.archive(page("https://archived.example/"), 1);
        live.dirty = false; // Autosave cleared the dirty flag while the worker was running.
        assert!(!live.same_snapshot(&base));
        assert!(base.history.is_empty() && base.bookmarks.is_empty() && base.archive.is_empty());

        let mut rebased = live.clone();
        rebased.merge_import(vec![page("https://imported.example/")], vec![], vec![], 1);
        assert!(rebased.is_bookmarked("https://imported.example/"));
        assert!(rebased.is_bookmarked("https://bookmarked.example/"));
        assert_eq!(rebased.history[0].page.url, "https://opened.example/");
        assert_eq!(rebased.archive[0].page.url, "https://archived.example/");
    }
}
