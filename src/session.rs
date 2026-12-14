//! Remembers spaces, open tabs, the sidebar and the window's place between runs, and where
//! the library (history, bookmarks, archive) is kept.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::{actions::pastel_color, prompts::Prompts};

/// Folder under %LOCALAPPDATA% (Windows) or ~/Library/Application Support (macOS) that holds
/// the profile.
const APP_DIR: &str = "Browser";
pub const SPLIT_RATIO_SCALE: u16 = 10_000;

/// Where apps keep their data on this system.
fn app_data_base() -> PathBuf {
    let var = |name: &str| std::env::var(name).ok().map(PathBuf::from);
    if cfg!(target_os = "macos") {
        var("HOME").map(|home| home.join("Library/Application Support")).unwrap_or_else(|| ".".into())
    } else {
        var("LOCALAPPDATA").unwrap_or_else(|| ".".into())
    }
}

/// Profile folder. `BROWSER_USER_DATA` overrides it, so tests can run beside a normal
/// session without sharing (or disturbing) its browser process.
pub fn user_data_dir() -> PathBuf {
    // Unit tests never touch the real profile, whatever they end up calling.
    if cfg!(test) {
        return std::env::temp_dir().join(format!("browser-test-profile-{}", std::process::id()));
    }
    if let Ok(dir) = std::env::var("BROWSER_USER_DATA") {
        return dir.into();
    }
    let base = app_data_base();
    let dir = base.join(APP_DIR);
    // Earlier builds kept the profile under another name; carry logins and history over once.
    let old = base.join("Singularity");
    if !dir.exists() && old.join("User Data").exists() {
        let _ = std::fs::rename(&old, &dir);
    }
    dir.join("User Data")
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SavedPage {
    pub url: String,
    pub title: String,
    pub favicon: String,
}

#[derive(Debug, Default)]
pub struct SavedTab {
    pub page: SavedPage,
    /// Index into `Session::spaces`.
    pub space: usize,
    pub group: Option<String>,
    pub color: Option<String>,
    /// A pinned tab's own page (it goes back there when closed).
    pub pin: Option<SavedPage>,
    /// When it was last on screen, in Unix seconds (0: unknown).
    pub last_used: u64,
    /// Its saved profile (16); None: the main profile.
    pub profile: Option<u32>,
}

#[derive(Debug, Default)]
pub struct SavedSpace {
    pub appearance: Value,
    pub name: String,
    pub color: String,
    /// Index into `Session::tabs` of the tab that was showing in this space.
    pub active: Option<usize>,
    /// The profile its new tabs open in (16); None: the main profile.
    pub profile: Option<u32>,
    /// The Arc space or export section that created this space.
    pub arc_source: Option<String>,
    pub tab_groups: Vec<String>,
    pub collapsed_tab_groups: Vec<String>,
}

/// A saved profile (16): a cookie jar and site storage of its own. Temporary profiles are
/// never saved.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SavedProfile {
    pub id: u32,
    pub name: String,
    pub color: String,
    /// The macOS data store's identifier.
    pub store: [u8; 16],
}

pub const INTERFACE_FONT_SCALES: [u16; 4] = [90, 100, 110, 125];

#[derive(Debug, Default)]
pub struct Session {
    pub presets: Vec<Value>,
    pub tabs: Vec<SavedTab>,
    /// Never empty after `parse`.
    pub spaces: Vec<SavedSpace>,
    /// The space that was showing.
    pub space: usize,
    /// Two tabs (indexes into `tabs`) side by side.
    pub split: Option<(usize, usize)>,
    /// The left tab's share of the content width, in ten-thousandths.
    pub split_ratio: Option<u16>,
    pub sidebar_width: Option<i32>,
    pub sidebar_docked: Option<bool>,
    pub interface_font_scale: Option<u16>,
    pub performance: crate::browser::performance::Preferences,
    /// Normal (restored) window rect in screen pixels, and whether it was maximized.
    pub window: Option<([i32; 4], bool)>,
    /// Saved profiles, and the next profile id to give out (ids are never reused).
    pub profiles: Vec<SavedProfile>,
    pub next_profile: u32,
}

/// The `profiles` and `nextProfile` fields of `session.json`.
pub fn profiles_json(profiles: &[SavedProfile], next: u32) -> Value {
    let list: Vec<Value> = profiles
        .iter()
        .map(|p| {
            let store: String = p.store.iter().map(|b| format!("{b:02x}")).collect();
            serde_json::json!({ "id": p.id, "name": p.name, "color": p.color, "store": store })
        })
        .collect();
    serde_json::json!({ "profiles": list, "nextProfile": next })
}

/// 32 hex digits, not all zero (WebKit refuses that identifier); otherwise a new random one.
fn parse_store(hex: &str) -> [u8; 16] {
    let mut b = [0u8; 16];
    let ok = hex.len() == 32
        && hex.is_ascii()
        && (0..16).all(|i| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).map(|v| b[i] = v).is_ok());
    if !ok || b == [0; 16] {
        let _ = getrandom::fill(&mut b);
        if b == [0; 16] {
            b[15] = 1;
        }
    }
    b
}

pub fn tab_group_name(raw: &str) -> Option<String> {
    let name: String = raw.trim().chars().take(40).collect();
    (!name.is_empty() && !name.eq_ignore_ascii_case("No groups") && !name.chars().any(char::is_control)).then_some(name)
}

fn parse_tab_groups(value: &Value) -> Vec<String> {
    let mut names = std::collections::HashSet::new();
    value.as_array().into_iter().flatten().filter_map(Value::as_str).filter_map(tab_group_name)
        .filter(|name| names.insert(name.to_lowercase())).collect()
}

/// Reads both this format (version 2: spaces, pinned tabs) and the first one (one flat list
/// of tabs and the index of the active one).
pub fn parse(text: &str) -> Option<Session> {
    let v: Value = serde_json::from_str(text).ok()?;
    let s = |v: &Value| v.as_str().unwrap_or_default().to_string();
    let color = |v: &Value| v.as_str().map(|color| pastel_color(color).unwrap_or(color)).unwrap_or_default().to_string();
    let page = |v: &Value| SavedPage { url: s(&v["url"]), title: s(&v["title"]), favicon: s(&v["favicon"]) };
    let index = |v: &Value| v.as_u64().map(|i| i as usize);

    // Saved profiles (16): an id above 0 and a name each.
    let mut profiles: Vec<SavedProfile> = Vec::new();
    for p in v["profiles"].as_array().into_iter().flatten() {
        let id = p["id"].as_u64().filter(|&id| id > 0 && id <= u32::MAX as u64).map(|id| id as u32);
        let name = s(&p["name"]);
        if let Some(id) = id.filter(|id| !name.trim().is_empty() && !profiles.iter().any(|q| q.id == *id)) {
            profiles.push(SavedProfile { id, name, color: color(&p["color"]), store: parse_store(p["store"].as_str().unwrap_or_default()) });
        }
    }
    let next_profile = v["nextProfile"].as_u64().unwrap_or(0).min(u32::MAX as u64) as u32;
    let next_profile = next_profile.max(profiles.iter().map(|p| p.id).max().unwrap_or(0));
    let profile = |v: &Value| v.as_u64().and_then(|id| profiles.iter().find(|p| p.id as u64 == id)).map(|p| p.id);

    let mut spaces: Vec<SavedSpace> = v["spaces"]
        .as_array()
        .map(|a| a.iter().map(|sp| {
            let tab_groups = parse_tab_groups(&sp["tabGroups"]);
            let collapsed_tab_groups = parse_tab_groups(&sp["collapsedTabGroups"]).into_iter()
                .filter(|name| tab_groups.contains(name)).collect();
            SavedSpace {
                appearance: crate::browser::appearance::parse(&sp["appearance"]),
                name: s(&sp["name"]), color: color(&sp["color"]), active: index(&sp["active"]), profile: profile(&sp["profile"]),
                arc_source: sp["arcSource"].as_str().map(str::to_string),
                tab_groups, collapsed_tab_groups,
            }
        }).collect())
        .unwrap_or_default();
    if spaces.is_empty() {
        // Version 1: one space, whose active tab was "active".
        spaces.push(SavedSpace { active: index(&v["active"]), ..Default::default() });
    }
    let space_count = spaces.len();

    // Tabs without a URL are dropped, so indexes saved alongside them are remapped.
    let mut remap: Vec<Option<usize>> = Vec::new();
    let mut tabs = Vec::new();
    for t in v["tabs"].as_array()? {
        let space = index(&t["space"]).filter(|&i| i < space_count).unwrap_or(0);
        let tab = SavedTab {
            page: page(t),
            space,
            group: t["group"].as_str().and_then(|name| spaces[space].tab_groups.iter().find(|g| g.as_str() == name)).cloned(),
            color: t["color"].as_str().and_then(pastel_color).map(str::to_owned),
            pin: t["pin"].is_object().then(|| page(&t["pin"])).filter(|p| !p.url.is_empty()),
            last_used: t["lastUsed"].as_u64().unwrap_or(0),
            profile: profile(&t["profile"]),
        };
        // A tab in a profile that's gone (temporary, or deleted) isn't restored.
        let gone = !t["profile"].is_null() && tab.profile.is_none();
        if tab.page.url.is_empty() || gone {
            remap.push(None);
        } else {
            remap.push(Some(tabs.len()));
            tabs.push(tab);
        }
    }
    let map = |i: Option<usize>| i.and_then(|i| remap.get(i).copied().flatten());
    for sp in &mut spaces {
        sp.active = map(sp.active);
    }
    let split = v["split"].as_array().and_then(|a| {
        let (l, r) = (map(index(a.first()?)), map(index(a.get(1)?)));
        match (l, r) {
            (Some(l), Some(r)) if l != r && tabs[l].space == tabs[r].space => Some((l, r)),
            _ => None,
        }
    });
    let split_ratio = split.and_then(|_| v["splitRatio"].as_u64())
        .filter(|&ratio| ratio > 0 && ratio < u64::from(SPLIT_RATIO_SCALE))
        .map(|ratio| ratio as u16);
    let window = v["window"]["rect"].as_array().and_then(|r| {
        let n: Vec<i32> = r.iter().filter_map(|x| x.as_i64().map(|x| x as i32)).collect();
        (n.len() == 4).then(|| ([n[0], n[1], n[2], n[3]], v["window"]["maximized"].as_bool().unwrap_or(false)))
    });
    Some(Session {
        presets: crate::browser::appearance::presets(&v["appearancePresets"]),
        tabs,
        space: index(&v["space"]).filter(|&i| i < space_count).unwrap_or(0),
        spaces,
        split,
        split_ratio,
        sidebar_width: v["sidebarWidth"].as_i64().map(|w| w as i32),
        sidebar_docked: v["sidebarDocked"].as_bool(),
        performance: crate::browser::performance::Preferences::parse(&v["performance"]),
        interface_font_scale: v["interfaceFontScale"].as_u64().and_then(|v| u16::try_from(v).ok())
            .filter(|scale| INTERFACE_FONT_SCALES.contains(scale)),
        window,
        profiles,
        next_profile,
    })
}

pub fn serialize(s: &Session) -> Value {
    use serde_json::json;

    let tabs: Vec<_> = s.tabs.iter().map(|t| json!({
        "url": t.page.url, "title": t.page.title, "favicon": t.page.favicon,
        "space": t.space, "group": t.group, "color": t.color,
        "pin": t.pin.as_ref().map(|p| json!({ "url": p.url, "title": p.title, "favicon": p.favicon })),
        "lastUsed": t.last_used, "profile": t.profile,
    })).collect();
    let spaces: Vec<_> = s.spaces.iter().map(|sp| json!({
        "name": sp.name, "color": sp.color, "appearance": sp.appearance, "active": sp.active, "profile": sp.profile,
        "arcSource": sp.arc_source, "tabGroups": sp.tab_groups, "collapsedTabGroups": sp.collapsed_tab_groups,
    })).collect();
    let profiles = profiles_json(&s.profiles, s.next_profile);
    json!({
        "appearancePresets": s.presets,
        "version": 2, "tabs": tabs, "spaces": spaces, "space": s.space, "split": s.split,
        "splitRatio": s.split_ratio,
        "profiles": profiles["profiles"], "nextProfile": s.next_profile,
        "sidebarWidth": s.sidebar_width, "sidebarDocked": s.sidebar_docked,
        "interfaceFontScale": s.interface_font_scale,
        "performance": s.performance.json(),
        "window": s.window.map(|(rect, maximized)| json!({ "rect": rect, "maximized": maximized })),
    })
}

/// The agent's settings (no secrets: those are in the system's credential store).
pub fn load_agent() -> Option<String> {
    std::fs::read_to_string(user_data_dir().join("agent.json")).ok()
}

pub fn save_agent(json: &str) {
    write_atomic(&user_data_dir().join("agent.json"), json);
}

/// Saved prompts (`prompts.json`, see `prompts.rs`). A file that can't be read as prompts is
/// moved aside to `prompts.bad.json` rather than overwritten by the next save.
pub fn load_prompts() -> Prompts {
    let path = user_data_dir().join("prompts.json");
    let Ok(text) = std::fs::read_to_string(&path) else { return Prompts::default() };
    Prompts::from_json(&text).unwrap_or_else(|| {
        // Unit tests load the panel (AgentUi::load) and must never touch the real profile.
        if !cfg!(test) {
            let _ = std::fs::rename(&path, user_data_dir().join("prompts.bad.json"));
        }
        Prompts::default()
    })
}

pub fn save_prompts(prompts: &Prompts) {
    write_atomic(&user_data_dir().join("prompts.json"), &prompts.to_json());
}

/// Routines (`routines.json`, see `agent::routines`).
pub fn load_routines() -> Option<String> {
    std::fs::read_to_string(user_data_dir().join("routines.json")).ok()
}

pub fn save_routines(json: &str) {
    write_atomic(&user_data_dir().join("routines.json"), json);
}

/// The user's site notes (05), one Markdown file each.
fn skills_dir() -> PathBuf {
    user_data_dir().join("skills")
}

/// Every `.md` file there: its file name and text, by name.
pub fn load_skill_files() -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = std::fs::read_dir(skills_dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "md"))
        .filter_map(|e| Some((e.file_name().to_string_lossy().into_owned(), std::fs::read_to_string(e.path()).ok()?)))
        .collect();
    out.sort();
    out
}

/// `name` is a checked note name (lowercase letters, digits and dashes).
pub fn save_skill(name: &str, text: &str) {
    write_atomic(&skills_dir().join(format!("{name}.md")), text);
}

/// `file` is a name `load_skill_files` gave.
pub fn delete_skill_file(file: &str) {
    let _ = std::fs::remove_file(skills_dir().join(file));
}

/// Written to a temporary file first, so a crash mid-write never loses what was there.
/// The profile folder is made if needed (WebView2 makes it on Windows; WebKit keeps its own
/// data elsewhere, so on macOS nothing else does).
pub fn write_atomic(path: &Path, text: impl AsRef<[u8]>) {
    let _ = try_write_atomic(path, text);
}

pub fn try_write_atomic(path: &Path, text: impl AsRef<[u8]>) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text.as_ref())?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn performance_preserves_the_individual_choices_under_the_preset() {
        let s = parse(r#"{"tabs":[],"performance":{"dataSaver":true,"blockAds":true,"exceptions":["example.com"]}}"#).unwrap();
        let stored = serialize(&s);
        assert_eq!(stored["performance"]["dataSaver"], true);
        assert_eq!(stored["performance"]["blockAds"], true);
        assert_eq!(stored["performance"]["blockTrackers"], false);
        assert_eq!(parse(&stored.to_string()).unwrap().performance, s.performance);
        assert_eq!(parse(r#"{"tabs":[]}"#).unwrap().performance, Default::default());
    }

    #[test]
    fn interface_font_scale_round_trips_and_older_sessions_use_the_default() {
        let s = Session { interface_font_scale: Some(125), ..Default::default() };
        let mut json = serialize(&s);
        assert_eq!(parse(&json.to_string()).unwrap().interface_font_scale, Some(125));
        json.as_object_mut().unwrap().remove("interfaceFontScale");
        assert_eq!(parse(&json.to_string()).unwrap().interface_font_scale, None);
        json["interfaceFontScale"] = serde_json::json!(500);
        assert_eq!(parse(&json.to_string()).unwrap().interface_font_scale, None);
    }

    #[test]
    fn reads_the_first_format() {
        let s = parse(
            r#"{"version":1,"tabs":[{"url":"https://a.example/","title":"A","favicon":""},
                {"url":"","title":"broken"},{"url":"https://b.example/","title":"B","favicon":"f"}],
                "active":2,"sidebarWidth":300,"sidebarDocked":false,
                "window":{"rect":[1,2,3,4],"maximized":true}}"#,
        )
        .unwrap();
        assert_eq!(s.tabs.len(), 2);
        assert_eq!(s.spaces.len(), 1);
        assert_eq!(s.spaces[0].active, Some(1), "index remapped past the dropped tab");
        assert_eq!(s.space, 0);
        assert!(s.tabs.iter().all(|t| t.pin.is_none() && t.space == 0));
        assert_eq!(s.sidebar_width, Some(300));
        assert_eq!(s.sidebar_docked, Some(false));
        assert_eq!(s.window, Some(([1, 2, 3, 4], true)));
    }

    #[test]
    fn reads_spaces_pins_and_split() {
        let s = parse(
            r##"{"version":2,"space":1,
                "spaces":[{"name":"Home","color":"#5b6cf0","active":0},{"name":"Work","color":"#e5484d","active":2}],
                "tabs":[{"url":"https://mail.example/inbox","title":"Inbox","favicon":"","space":0,
                         "pin":{"url":"https://mail.example/","title":"Mail","favicon":"m"},"lastUsed":5,"color":"#30a46c"},
                        {"url":"https://a.example/","space":1,"lastUsed":7},
                        {"url":"https://b.example/","space":1},
                        {"url":"https://c.example/","space":9}],
                "split":[1,2]}"##,
        )
        .unwrap();
        assert_eq!(s.space, 1);
        assert_eq!(s.spaces[1].name, "Work");
        assert_eq!(s.spaces[1].color, crate::actions::SPACE_COLORS[1]);
        assert_eq!(s.tabs[0].color.as_deref(), Some(crate::actions::SPACE_COLORS[2]));
        assert_eq!(s.spaces[1].active, Some(2));
        let pin = s.tabs[0].pin.as_ref().unwrap();
        assert_eq!((pin.url.as_str(), pin.title.as_str()), ("https://mail.example/", "Mail"));
        assert_eq!(s.tabs[0].last_used, 5);
        assert_eq!(s.tabs[3].space, 0, "unknown space falls back to the first");
        assert_eq!(s.split, Some((1, 2)));
        assert_eq!(s.split_ratio, None, "older sessions have equal panes by default");
    }

    #[test]
    fn ignores_a_split_across_spaces_or_of_one_tab() {
        let tabs = r#""spaces":[{},{}],"tabs":[{"url":"https://a/","space":0},{"url":"https://b/","space":1}]"#;
        assert_eq!(parse(&format!(r#"{{{tabs},"split":[0,1]}}"#)).unwrap().split, None);
        assert_eq!(parse(&format!(r#"{{{tabs},"split":[0,0]}}"#)).unwrap().split, None);
    }

    #[test]
    fn reads_profiles_and_drops_tabs_whose_profile_is_gone() {
        let s = parse(
            r##"{"version":2,"space":0,
                "profiles":[{"id":2,"name":"Work","color":"#e5484d","store":"0123456789abcdef0123456789abcdef"},
                            {"id":5,"name":"Japan","color":"#30a46c","store":"zz"},
                            {"id":0,"name":"Broken"},{"name":"No id"},{"id":6,"name":""}],
                "nextProfile":7,
                "spaces":[{"name":"Home","active":2,"profile":2},{"name":"Shop","active":3,"profile":9}],
                "tabs":[{"url":"https://mail.example/","profile":2},
                        {"url":"https://gone.example/","profile":4},
                        {"url":"https://a.example/"},
                        {"url":"https://jp.example/","space":1,"profile":5}],
                "split":[0,2]}"##,
        )
        .unwrap();
        assert_eq!(s.profiles.iter().map(|p| (p.id, p.name.as_str())).collect::<Vec<_>>(), vec![(2, "Work"), (5, "Japan")]);
        assert_eq!(s.profiles[0].store, [0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef]);
        assert_ne!(s.profiles[1].store, [0; 16], "a bad store gets a new one rather than WebKit's forbidden zero");
        assert_eq!(s.next_profile, 7);
        // The tab in profile 4 (a temporary one, or deleted) isn't restored; indexes follow.
        assert_eq!(s.tabs.iter().map(|t| (t.page.url.as_str(), t.profile)).collect::<Vec<_>>(),
            vec![("https://mail.example/", Some(2)), ("https://a.example/", None), ("https://jp.example/", Some(5))]);
        assert_eq!(s.spaces[0].active, Some(1));
        assert_eq!(s.profiles[0].color, crate::actions::SPACE_COLORS[1]);
        assert_eq!(s.spaces[1].active, Some(2));
        assert_eq!(s.split, Some((0, 1)));
        assert_eq!((s.spaces[0].profile, s.spaces[1].profile), (Some(2), None), "a space's default that's gone is main");
    }

    #[test]
    fn sessions_from_before_profiles_are_all_main() {
        let s = parse(r#"{"tabs":[{"url":"https://a/"}],"spaces":[{"name":"Home"}]}"#).unwrap();
        assert!(s.profiles.is_empty());
        assert_eq!((s.tabs[0].profile, s.spaces[0].profile), (None, None));
        assert_eq!(s.next_profile, 0);
    }

    #[test]
    fn profiles_json_round_trips() {
        let saved = vec![SavedProfile { id: 3, name: "Client A".into(), color: crate::actions::SPACE_COLORS[4].into(), store: [9; 16] }];
        let json = profiles_json(&saved, 4);
        assert_eq!(json["nextProfile"], 4);
        let text = format!(r#"{{"tabs":[{{"url":"https://a/","profile":3}}],"profiles":{},"nextProfile":4}}"#, json["profiles"]);
        let s = parse(&text).unwrap();
        assert_eq!(s.profiles, saved);
        assert_eq!(s.tabs[0].profile, Some(3));
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse("nope").is_none());
        assert!(parse("{}").is_none());
    }
}
