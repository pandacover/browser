//! Read the portable parts of an Arc profile. No Arc files are modified.

use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    sync::Arc,
};

use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use zeroize::Zeroizing;

use crate::library::{self, Archived, Page, Visit};

const SIDEBAR: &str = "StorableSidebar.json";
const ARCHIVE: &str = "StorableArchiveItems.json";
const MAX_FILE: usize = 32 * 1024 * 1024;
const MAX_PASSWORD_FILE: usize = 5 * 1024 * 1024;
const CHROMIUM_EPOCH: i64 = 11_644_473_600;
const APPLE_EPOCH: f64 = 978_307_200.0;

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Picker {
    Sidebar,
    Folder,
    Passwords,
}

impl Picker {
    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::Sidebar => "Choose an Arc sidebar or Markdown export",
            Self::Folder => "Choose an Arc data folder",
            Self::Passwords => "Choose the password CSV you exported from Arc",
        }
    }
}

pub(crate) enum Report {
    Data(Result<Import, String>),
    Passwords(Result<Zeroizing<Vec<u8>>, String>),
}

#[derive(Default)]
pub(crate) struct Import {
    pub(super) spaces: Vec<Space>,
    pub(super) bookmarks: Vec<Page>,
    pub(super) history: Vec<Visit>,
    pub(super) archive: Vec<Archived>,
    pub(super) warnings: Vec<String>,
}

#[derive(Default)]
pub(super) struct Space {
    pub source: String,
    pub name: String,
    pub tabs: Vec<(Page, bool)>,
    pub color: String,
    pub profile: Option<String>,
    pub favorites: Vec<Favorites>,
}

#[derive(Clone)]
pub(super) struct Favorites {
    pub legacy_source: String,
    pub pages: Arc<[Page]>,
}

fn read(path: &Path, limit: usize, bytes: &mut Vec<u8>) -> io::Result<()> {
    let file = File::open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "Choose a regular file."));
    }
    file.take((limit + 1) as u64).read_to_end(bytes)?;
    if bytes.len() > limit {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "The file is too large."));
    }
    Ok(())
}

pub(super) fn passwords(path: &Path) -> Result<Zeroizing<Vec<u8>>, String> {
    let mut bytes = Zeroizing::new(Vec::new());
    read(path, MAX_PASSWORD_FILE, &mut bytes).map_err(|e| format!("Couldn’t read the password export. {e}"))?;
    Ok(bytes)
}

fn text(path: &Path) -> Result<String, String> {
    let mut bytes = Vec::new();
    read(path, MAX_FILE, &mut bytes).map_err(|err| err.to_string())?;
    String::from_utf8(bytes).map_err(|_| "The file is not valid UTF-8.".into())
}

fn read_json(path: &Path) -> Result<Value, String> {
    let raw = text(path)?;
    serde_json::from_str(raw.trim_start_matches('\u{feff}')).map_err(|err| err.to_string())
}

pub(super) fn installed(now: u64) -> Result<Import, String> {
    let mut roots = Vec::new();
    #[cfg(windows)]
    if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        let mut packages: Vec<_> = fs::read_dir(local.join("Packages"))
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().starts_with("TheBrowserCompany.Arc_"))
            .map(|e| e.path().join("LocalCache/Local/Arc"))
            .collect();
        packages.sort();
        roots.extend(packages);
        roots.push(local.join("Arc"));
    }
    #[cfg(target_os = "macos")]
    if let Some(home) = std::env::var_os("HOME") {
        roots.push(PathBuf::from(home).join("Library/Application Support/Arc"));
    }
    let root = roots
        .iter()
        .find(|p| p.join(SIDEBAR).is_file())
        .or_else(|| roots.iter().find(|p| p.join("User Data").is_dir() || p.join(ARCHIVE).is_file()))
        .ok_or("Arc data wasn’t found on this computer. Choose an Arc export or backup folder.")?;
    folder(root, now)
}

pub(super) fn sidebar_file(path: &Path) -> Result<Import, String> {
    let raw = text(path).map_err(|e| format!("Couldn’t read the Arc export. {e}"))?;
    let raw = raw.trim_start_matches('\u{feff}').trim_start();
    if raw.starts_with('{') {
        let value = serde_json::from_str(raw).map_err(|_| "That file isn’t valid Arc sidebar JSON.")?;
        sidebar(&value)
    } else {
        Ok(Import { spaces: markdown(raw)?, ..Import::default() })
    }
}

pub(super) fn folder(root: &Path, now: u64) -> Result<Import, String> {
    let mut data = Import::default();
    let sidebar_path = root.join(SIDEBAR);
    let archive_path = root.join(ARCHIVE);
    let user_data = if root.join("User Data").is_dir() { root.join("User Data") } else { root.to_path_buf() };
    let mut found = false;
    if sidebar_path.is_file() {
        found = true;
        match read_json(&sidebar_path).and_then(|value| sidebar(&value)) {
            Ok(sidebar) => {
                data.spaces = sidebar.spaces;
                data.bookmarks = sidebar.bookmarks;
            }
            Err(_) => data.warnings.push("Couldn’t read the Arc sidebar.".into()),
        }
    }
    if archive_path.is_file() {
        found = true;
        match read_json(&archive_path).and_then(|value| archive(&value)) {
            Ok(items) => data.archive = items,
            Err(_) => data.warnings.push("Couldn’t read Arc’s archived tabs.".into()),
        }
    }

    let mut dirs: Vec<_> = fs::read_dir(&user_data)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter(|e| {
            let name = e.file_name();
            let name = name.to_string_lossy();
            name == "Default" || name.starts_with("Profile ")
        })
        .map(|e| e.path())
        .collect();
    dirs.push(user_data);
    dirs.sort();
    for dir in dirs {
        let db = dir.join("History");
        if db.is_file() {
            found = true;
            match history(&db, now) {
                Ok(rows) => data.history.extend(rows),
                Err(_) if !data.warnings.iter().any(|msg| msg.contains("browsing history")) => {
                    data.warnings.push("Some browsing history couldn’t be read. Quit Arc and try again.".into())
                }
                Err(_) => {}
            }
        }
        let path = dir.join("Bookmarks");
        if path.is_file() {
            found = true;
            match read_json(&path) {
                Ok(value) if value["roots"].is_object() => {
                    for root in value["roots"].as_object().into_iter().flatten().map(|(_, v)| v) {
                        bookmarks(root, &mut data.bookmarks);
                    }
                }
                _ if !data.warnings.iter().any(|msg| msg.contains("bookmarks")) => {
                    data.warnings.push("Some Arc bookmarks couldn’t be read.".into())
                }
                _ => {}
            }
        }
    }
    if !found {
        return Err("This folder doesn’t contain an Arc sidebar, archive, bookmarks, or history.".into());
    }
    Ok(data)
}

fn page(url: &str, title: &str) -> Option<Page> {
    let url = url.trim();
    let (scheme, rest) = url.split_once("://")?;
    let host = rest.split(['/', '?', '#']).next()?;
    if !matches!(scheme, "https" | "http")
        || !library::recordable(url)
        || host.is_empty()
        || host.contains('@')
        || url.chars().any(|c| c.is_whitespace() || c.is_control() || c == '\\')
    {
        return None;
    }
    // The virtual host is reserved even when an alias differs in case, port or trailing dot.
    if host.split(':').next()?.trim_end_matches('.').eq_ignore_ascii_case("browser.ui") {
        return None;
    }
    Some(Page::new(url, title.trim(), ""))
}

fn field<'a>(item: &'a Value, key: &str) -> &'a str {
    item[key].as_str().unwrap_or_default()
}

fn tab(item: &Value) -> Option<Page> {
    let data = &item["data"]["tab"];
    let title = field(item, "title");
    page(data["savedURL"].as_str()?, if title.is_empty() { field(data, "savedTitle") } else { title })
}

// Arc usually writes [id, object, …]. Some versions use arrays of full objects.
fn objects(list: &Value) -> impl Iterator<Item = (&str, &Value)> {
    let values = list.as_array().map_or(&[][..], Vec::as_slice);
    values
        .iter()
        .enumerate()
        .filter(|(_, v)| v.is_object())
        .filter_map(|(i, v)| v["id"].as_str().or_else(|| i.checked_sub(1).and_then(|prev| values[prev].as_str())).map(|id| (id, v)))
}

fn pairs(list: &Value) -> impl Iterator<Item = (&Value, &Value)> {
    list.as_array().map_or(&[][..], Vec::as_slice).chunks_exact(2).map(|pair| (&pair[0], &pair[1]))
}

fn profile_dir(profile: &Value) -> Option<&str> {
    profile.pointer("/custom/_0/directoryBasename").and_then(Value::as_str).filter(|name| !name.is_empty() && *name != "Default")
}

fn sidebar(value: &Value) -> Result<Import, String> {
    let containers = &value["sidebar"]["containers"];
    let mut sections: Vec<_> = pairs(containers).filter(|(_, data)| data["items"].is_array()).collect();
    if sections.is_empty() {
        return Err("No Arc sidebar containers were found in this file.".into());
    }
    // The global sidebar precedes standalone windows and Little Arc in Browser's space list.
    sections.sort_by_key(|(kind, _)| kind.get("global").is_none());
    let mut result = Import::default();
    let mut pending_favorites = Vec::new();
    for (index, (kind, section)) in sections.into_iter().enumerate() {
        let items: HashMap<_, _> = objects(&section["items"]).collect();
        let mut visited = HashSet::new();
        let first_space = result.spaces.len();
        for (id, saved) in objects(&section["spaces"]) {
            let roots = |label| {
                ["newContainerIDs", "containerIDs"].into_iter().find_map(|key| {
                    pairs(&saved[key])
                        .find_map(|(tag, id)| (tag.as_str() == Some(label) || tag.get(label).is_some()).then(|| id.as_str()).flatten())
                })
            };
            let mut space = Space {
                source: format!("space:{id}"),
                name: field(saved, "title").to_string(),
                color: space_color(saved),
                profile: profile_dir(&saved["profile"]).map(str::to_string),
                ..Space::default()
            };
            let mut space_visited = HashSet::new();
            for (label, pinned) in [("pinned", true), ("unpinned", false)] {
                if let Some(root) = roots(label) {
                    walk(root, pinned, &items, &mut space_visited, &mut space.tabs);
                }
            }
            visited.extend(space_visited);
            result.spaces.push(space);
        }
        let window_spaces = kind.get("global").is_none().then_some(first_space..result.spaces.len());
        let favorites = pairs(&section["topAppsContainerIDs"])
            .filter_map(|(profile, id)| Some((profile_dir(profile), id.as_str()?)));
        for (profile, root) in favorites {
            let mut tabs = Vec::new();
            let mut favorite_visited = HashSet::new();
            walk(root, true, &items, &mut favorite_visited, &mut tabs);
            visited.extend(favorite_visited);
            if !tabs.is_empty() {
                let group = Favorites {
                    legacy_source: format!("favorites:{}:{root}", profile.unwrap_or("Default")),
                    pages: tabs.into_iter().map(|(page, _)| page).collect(),
                };
                pending_favorites.push((profile, window_spaces.clone(), group));
            }
        }
        // Some standalone windows have tabs in the item array without any Space roots.
        if kind.get("global").is_none() {
            let mut extra = Space { source: format!("window:{kind}:{index}"), name: "Arc Window".into(), ..Space::default() };
            for (id, _) in objects(&section["items"]) {
                walk(id, false, &items, &mut visited, &mut extra.tabs);
            }
            if !extra.tabs.is_empty() {
                result.spaces.push(extra);
            }
        }
    }
    for (profile, window_spaces, group) in pending_favorites {
        let mut matched = false;
        for (index, space) in result.spaces.iter_mut().enumerate() {
            if space.source.starts_with("space:") && space.profile.as_deref() == profile
                && window_spaces.as_ref().is_none_or(|range| range.contains(&index))
            {
                space.favorites.push(group.clone());
                matched = true;
            }
        }
        if !matched {
            result.bookmarks.extend(group.pages.iter().cloned());
        }
    }
    Ok(result)
}

fn walk<'a>(root: &'a str, pinned: bool, items: &HashMap<&str, &'a Value>, visited: &mut HashSet<&'a str>, tabs: &mut Vec<(Page, bool)>) {
    let mut pending = vec![root];
    while let Some(id) = pending.pop() {
        if !visited.insert(id) {
            continue;
        }
        let Some(item) = items.get(id) else { continue };
        if let Some(page) = tab(item) {
            tabs.push((page, pinned));
        }
        if let Some(children) = item["childrenIds"].as_array() {
            pending.extend(children.iter().rev().filter_map(Value::as_str));
        }
    }
}

fn space_color(space: &Value) -> String {
    // Arc themes can contain several colors. Use the first RGB color and map it to Browser’s palette.
    let theme = &space["customInfo"]["windowTheme"];
    let mut nodes = vec![theme];
    nodes.extend(theme.pointer("/primaryColorPalette/midTone"));
    while let Some(value) = nodes.pop() {
        let rgb = ["red", "green", "blue"].map(|key| value[key].as_f64().filter(|v| (0.0..=1.0).contains(v)));
        if let [Some(red), Some(green), Some(blue)] = rgb {
            let nearest = crate::actions::LEGACY_SPACE_COLORS.iter().enumerate().min_by_key(|(_, color)| {
                [red, green, blue]
                    .into_iter()
                    .enumerate()
                    .map(|(i, channel)| {
                        let base = u8::from_str_radix(&color[1 + i * 2..3 + i * 2], 16).unwrap_or_default();
                        (f64::from(base) - channel * 255.0).powi(2) as u32
                    })
                    .sum::<u32>()
            });
            return nearest.map_or("", |(index, _)| crate::actions::SPACE_COLORS[index]).into();
        }
        nodes.extend(value.as_array().into_iter().flatten().rev());
        nodes.extend(value.as_object().into_iter().flat_map(|obj| obj.values()));
    }
    String::new()
}

fn markdown(raw: &str) -> Result<Vec<Space>, String> {
    let mut spaces: Vec<Space> = Vec::new();
    let mut names = HashMap::<String, usize>::new();
    for line in raw.lines() {
        let line = line.trim();
        if let Some(title) = line.strip_prefix("# ").map(str::trim).filter(|title| !title.is_empty()) {
            let count = names.entry(title.to_string()).or_default();
            *count += 1;
            spaces.push(Space { name: title.into(), source: format!("markdown:{count}:{title}"), ..Space::default() });
        } else if let (Some(space), Some(link)) = (spaces.last_mut(), line.strip_prefix("- ").map(str::trim)) {
            let (url, title) = link
                .strip_prefix('[')
                .and_then(|link| link.rsplit_once("]("))
                .and_then(|(title, url)| Some((url.strip_suffix(')')?, title)))
                .unwrap_or((link, ""));
            let url = url.strip_prefix('<').and_then(|u| u.strip_suffix('>')).unwrap_or(url);
            if let Some(page) = page(url, title) {
                space.tabs.push((page, true));
            }
        }
    }
    if !spaces.iter().any(|space| !space.tabs.is_empty()) {
        return Err("No Arc spaces with web links were found. Choose Arc Data Export.md or StorableSidebar.json.".into());
    }
    Ok(spaces)
}

fn archive(value: &Value) -> Result<Vec<Archived>, String> {
    if !value["items"].is_array() {
        return Err("Missing Arc archive items.".into());
    }
    Ok(objects(&value["items"])
        .filter_map(|(_, entry)| {
            let at = (entry["archivedAt"].as_f64()? + APPLE_EPOCH) as u64;
            Some(Archived { page: tab(&entry["sidebarItem"])?, at })
        })
        .collect())
}

fn bookmarks(value: &Value, out: &mut Vec<Page>) {
    if let Some(link) = value["url"].as_str().and_then(|url| page(url, field(value, "name"))) {
        out.push(link);
    }
    if let Some(children) = value["children"].as_array() {
        for child in children {
            bookmarks(child, out);
        }
    }
}

fn history(path: &Path, now: u64) -> rusqlite::Result<Vec<Visit>> {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    db.busy_timeout(std::time::Duration::from_millis(400))?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA temp_store=MEMORY;")?;
    let cutoff = (now.saturating_sub(library::HISTORY_WINDOW) as i64 + CHROMIUM_EPOCH) * 1_000_000;
    let mut stmt = db.prepare(
        "SELECT url, title, visit_count, last_visit_time FROM urls
         WHERE last_visit_time > ?1 AND hidden = 0 ORDER BY last_visit_time DESC LIMIT ?2",
    )?;
    let rows = stmt.query_map((cutoff, library::MAX_HISTORY as u32), |r| {
        let url: String = r.get(0)?;
        let title: String = r.get(1)?;
        let visits = r.get::<_, i64>(2)?.clamp(1, i64::from(u32::MAX)) as u32;
        let last = (r.get::<_, i64>(3)? / 1_000_000 - CHROMIUM_EPOCH).clamp(0, now as i64) as u64;
        Ok(page(&url, &title).map(|page| Visit { page, visits, last }))
    })?;
    rows.filter_map(|row| row.transpose()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn sidebar_keeps_the_space_order_tabs_and_pin_state() {
        let data = json!({ "sidebar": { "containers": [
            {"standalone":{"_0":"window"}}, {"items":[{"id":"extra","data":{"tab":{"savedURL":"https://window.example/"}}}]},
            {"global":{}}, {
                "topAppsContainerIDs":[{"default":{}}, "favorites", {"custom":{"_0":{"directoryBasename":"Profile 2"}}}, "orphan-favorites"],
                "spaces":["work", {"title":"Work", "newContainerIDs":[{"pinned":{}}, "pins", {"unpinned":{}}, "today"],
                    "profile":{"custom":{"_0":{"directoryBasename":"Profile 1"}}},
                    "customInfo":{"windowTheme":{"primaryColorPalette":{"midTone":{"red":0.356,"green":0.424,"blue":0.941}}}}
                }, "home", {"title":"Home","containerIDs":["pinned","home-pins"]},
                   "personal", {"title":"Personal","containerIDs":["pinned","home-pins"]}],
                "items":[
                    "favorites", {"childrenIds":["favorite"]},
                    "favorite", {"data":{"tab":{"savedURL":"https://favorite.example/"}}},
                    "orphan-favorites", {"childrenIds":["orphan"]},
                    "orphan", {"data":{"tab":{"savedURL":"https://orphan.example/"}}},
                    "home-pins", {"childrenIds":["shared-pin"]},
                    "shared-pin", {"data":{"tab":{"savedURL":"https://shared.example/"}}},
                    "folder", {"childrenIds":["pin","pins"]},
                    "pins", {"childrenIds":["folder"]},
                    "pin", {"title":"My pin","data":{"tab":{"savedURL":"https://pin.example/","savedTitle":"Site"}}},
                    "today", {"childrenIds":["today-1","blocked"]},
                    "today-1", {"data":{"tab":{"savedURL":"https://today.example/"}}},
                    "blocked", {"data":{"tab":{"savedURL":"https://Browser.UI.:443/settings.html"}}}
                ]
            }
        ] } });
        let imported = sidebar(&data).unwrap();
        let spaces = imported.spaces;
        let names: Vec<_> = spaces.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["Work", "Home", "Personal", "Arc Window"]);
        let work = &spaces[0];
        assert_eq!(work.profile.as_deref(), Some("Profile 1"));
        assert_eq!(work.color, crate::actions::SPACE_COLORS[0]);
        assert_eq!(
            work.tabs,
            [(Page::new("https://pin.example/", "My pin", ""), true), (Page::new("https://today.example/", "", ""), false)]
        );
        assert!(work.favorites.is_empty());
        for space in [&spaces[1], &spaces[2]] {
            assert_eq!(space.favorites[0].legacy_source, "favorites:Default:favorites");
            assert_eq!(space.favorites[0].pages[0].url, "https://favorite.example/");
            assert_eq!(space.tabs, [(Page::new("https://shared.example/", "", ""), true)]);
        }
        assert_eq!(imported.bookmarks[0].url, "https://orphan.example/");
    }

    #[test]
    fn markdown_import_reads_nested_sections_and_keeps_links() {
        let spaces = markdown("# Work\r\n## Favorites\r\n- https://pinned.example/\r\n## Docs\n### Nested\n- [A page](https://docs.example/a_(here))\n# Home\n## Favorites\n- javascript:alert(1)\n").unwrap();
        assert_eq!(spaces.len(), 2);
        assert_eq!(spaces[0].tabs[1], (Page::new("https://docs.example/a_(here)", "A page", ""), true));
        assert!(spaces[1].tabs.is_empty());
        assert!(markdown("# Not an Arc export").is_err());
    }

    #[test]
    fn folder_import_reads_chromium_history_and_arc_archive_without_changing_the_source() {
        let mut random = [0; 8];
        getrandom::fill(&mut random).unwrap();
        let root = std::env::temp_dir().join(format!("browser-arc-test-{:016x}", u64::from_le_bytes(random)));
        let profile = root.join("User Data/Default");
        fs::create_dir_all(&profile).unwrap();
        let db = Connection::open(profile.join("History")).unwrap();
        db.execute_batch("CREATE TABLE urls (url TEXT, title TEXT, visit_count INTEGER, last_visit_time INTEGER, hidden INTEGER);")
            .unwrap();
        let now = 1_800_000_000;
        for (url, age, hidden) in [("visited", 1, 0), ("old", library::HISTORY_WINDOW + 1, 0), ("hidden", 1, 1)] {
            let timestamp = (now as i64 - age as i64 + CHROMIUM_EPOCH) * 1_000_000;
            db.execute("INSERT INTO urls VALUES (?1, 'Example', 4, ?2, ?3)", (format!("https://{url}.example/"), timestamp, hidden))
                .unwrap();
        }
        drop(db);
        fs::write(
            profile.join("Bookmarks"),
            r#"{"roots":{"bookmark_bar":{"children":[{"name":"Saved","url":"https://saved.example/"}]}}}"#,
        )
        .unwrap();
        let archived =
            r#"{"items":["id",{"archivedAt":700000000.0,"sidebarItem":{"data":{"tab":{"savedURL":"https://archived.example/"}}}}]}"#;
        fs::write(root.join(ARCHIVE), archived).unwrap();
        let db_before = fs::read(profile.join("History")).unwrap();
        let data = folder(&root, now).unwrap();
        assert!(data.warnings.is_empty());
        assert_eq!(data.history.len(), 1);
        assert_eq!(data.history[0].last, now - 1);
        assert_eq!(data.history[0].visits, 4);
        assert_eq!(data.bookmarks[0].title, "Saved");
        assert_eq!(data.archive[0].at, 1_678_307_200);
        assert_eq!(fs::read(profile.join("History")).unwrap(), db_before);
        assert_eq!(fs::read_to_string(root.join(ARCHIVE)).unwrap(), archived);
        fs::remove_dir_all(root).unwrap();
    }
}
