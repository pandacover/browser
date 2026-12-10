//! The Library tab. Only its visible, built-in page can request or delete records or open a download.

use std::{cmp::Reverse, collections::HashSet};

use serde_json::{Value, json};

use crate::{agent::files, library::Page};

use super::{Browser, DownloadState, LIBRARY_URL, TabId, View, WindowAction};

const PAGE_SIZE: usize = 50;

impl Browser {
    pub(super) fn open_library(&mut self) {
        self.close_command_bar(false);
        if let Some(id) = self.tabs.iter().find(|tab| tab.url == LIBRARY_URL && tab.owner.is_none()).map(|tab| tab.id) {
            self.activate(id);
        } else {
            self.open_tab_in(LIBRARY_URL.into(), true, None, None);
        }
        self.focus_content();
    }

    pub(super) fn open_saved_passwords(&mut self) {
        self.on_vault_message("vaultOpen", &Value::Null);
        self.set_agent_open(true);
    }

    fn library_view(&self, id: TabId) -> Option<View> {
        let view = self.tab(id).filter(|tab| tab.owner.is_none())?.view.as_ref()?;
        (view.state().url.as_deref() == Some(LIBRARY_URL) && self.visible_tabs().contains(&id)).then(|| view.clone())
    }

    pub(super) fn library_changed(&self, section: &str) {
        for id in self.visible_tabs() {
            if self.tab(id).is_some_and(|tab| tab.url == LIBRARY_URL) {
                if let Some(view) = self.library_view(id) {
                    view.post_json(&json!({ "type": "libraryChanged", "section": section }).to_string());
                }
            }
        }
    }

    pub(super) fn on_library_message(&mut self, id: TabId, raw: &str) {
        if raw.len() > 32_768 {
            return;
        }
        let Some(view) = self.library_view(id) else { return };
        let Ok(msg) = serde_json::from_str::<Value>(raw) else { return };
        let url = msg["url"].as_str().unwrap_or_default();
        match msg["cmd"].as_str().unwrap_or_default() {
            "list" => view.post_json(&self.library_page(&msg).to_string()),
            "managePasswords" => self.open_saved_passwords(),
            "openDownloadsFolder" => {
                let path = super::files::downloads_dir();
                if path.is_dir() {
                    self.window_action(WindowAction::OpenFile(path));
                } else {
                    view.post_json(r#"{"type":"libraryNotice","text":"The Downloads folder is unavailable."}"#);
                }
            }
            "openPage" if self.library.is_bookmarked(url) || self.library.history.iter().any(|visit| visit.page.url == url) => {
                self.open_tab(url.into(), true, None);
                self.focus_content();
            }
            "deleteEntries" => self.delete_library_entries(&msg),
            "openDownload" | "revealDownload" => {
                let Some(key) = msg["id"].as_u64() else { return };
                let Some(download) = self.library.downloads.iter().find(|d| d.id == key && d.state == DownloadState::Completed) else { return };
                let path = files::plain(&download.path);
                if !path.is_absolute() || !path.is_file() {
                    view.post_json(r#"{"type":"libraryNotice","text":"This file was moved or deleted."}"#);
                } else if msg["cmd"] == "revealDownload" {
                    self.window_action(WindowAction::RevealFile(path));
                } else if files::opens_safely(&path.file_name().unwrap_or_default().to_string_lossy()) {
                    self.window_action(WindowAction::OpenFile(path));
                }
            }
            _ => {}
        }
    }

    fn delete_library_entries(&mut self, msg: &Value) {
        let Some(keys) = msg["keys"].as_array().filter(|keys| (1..=PAGE_SIZE).contains(&keys.len())) else { return };
        let section = msg["section"].as_str().unwrap_or_default();
        let changed = match section {
            "bookmarks" | "history" => {
                let Some(keys) = keys.iter().map(Value::as_str).collect::<Option<HashSet<_>>>() else { return };
                if section == "bookmarks" {
                    self.library.remove_bookmarks(&keys)
                } else {
                    self.library.remove_history(&keys)
                }
            }
            "downloads" => {
                let Some(ids) = keys.iter().map(Value::as_u64).collect::<Option<HashSet<_>>>() else { return };
                self.library.remove_downloads(&ids)
            }
            _ => return,
        };
        if changed {
            self.queue_library();
            self.ui_dirty |= section == "bookmarks";
        }
        self.library_changed(section);
    }

    fn library_page(&self, msg: &Value) -> Value {
        let query = msg["query"].as_str().unwrap_or_default().to_lowercase();
        let words: Vec<_> = query.split_whitespace().collect();
        let matches = |title: &str, location: &str| {
            if words.is_empty() {
                return true;
            }
            let title = title.to_lowercase();
            let location = location.to_lowercase();
            words.iter().all(|word| title.contains(word) || location.contains(word))
        };
        let page_json = |page: &Page| json!({ "url": page.url, "title": page.title, "key": page.library_key() });
        let requested = msg["offset"].as_u64().and_then(|n| usize::try_from(n).ok()).unwrap_or_default();
        let (total, offset, rows) = match msg["section"].as_str().unwrap_or_default() {
            "bookmarks" => paginate(self.library.bookmarks.iter().filter(|p| matches(&p.title, &p.url)).collect(), requested, page_json),
            "history" => {
                let mut visits: Vec<_> = self.library.history.iter().filter(|v| matches(&v.page.title, &v.page.url)).collect();
                visits.sort_by_key(|v| Reverse(v.last));
                paginate(visits, requested, |visit| {
                    let mut row = page_json(&visit.page);
                    row["at"] = visit.last.into();
                    row
                })
            }
            "downloads" => {
                let matching = self.library.downloads.iter().filter(|d| matches("", &d.path.to_string_lossy())).collect();
                paginate(matching, requested, |download| {
                    let name = download.path.file_name().unwrap_or_default().to_string_lossy();
                    json!({
                        "id": download.id, "name": name, "path": download.path.to_string_lossy(),
                        "at": download.at, "size": (download.bytes > 0).then(|| files::size(download.bytes)),
                        "state": download.state.name(),
                        "reason": match &download.state { DownloadState::Interrupted(reason) => reason, _ => "" },
                        "open": files::opens_safely(&name),
                    })
                })
            }
            _ => (0, 0, Vec::new()),
        };
        json!({ "type": "libraryPage", "request": msg["request"].as_u64(), "total": total, "offset": offset, "pageSize": PAGE_SIZE, "rows": rows })
    }
}

fn paginate<T>(items: Vec<T>, requested: usize, row: impl Fn(T) -> Value) -> (usize, usize, Vec<Value>) {
    let total = items.len();
    let page = (requested / PAGE_SIZE).min(total.saturating_sub(1) / PAGE_SIZE);
    let offset = page * PAGE_SIZE;
    (total, offset, items.into_iter().skip(offset).take(PAGE_SIZE).map(row).collect())
}
