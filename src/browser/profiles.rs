//! Profiles (spec 16): tabs can belong to a profile, a cookie jar and site storage of its own,
//! so the browser can be signed in to two accounts on one site at once.
//!
//! - The **main** profile is what every tab used before (`None` everywhere below).
//! - **Saved** profiles ("Work", "Client A") keep their sign-ins across restarts.
//! - **Temporary** profiles keep nothing: their data lives in memory and is gone once their last
//!   tab closes. The agent makes one for a task ("new temporary"), or for a whole task run with
//!   a separate sign-in; the user can open a tab in one from the tab menu.
//!
//! Only site data differs. History, bookmarks, the archive, site permissions, memory and site
//! notes are shared by every profile.
//!
//! This file is the part that needs no window: the list, names, what each engine is asked for
//! (`Store`), which profile a new tab gets (`pick`), the agent's `profile` parameter
//! (`parse_choice`), and the JSON the sidebar, the agent and `session.json` see. `browser.rs`
//! wires it to tabs; `win` and `mac` turn a `Store` into a WebView2 profile or a WebKit data
//! store.

use serde_json::{Value, json};

use super::agent_run::TaskId;
use crate::{actions::SPACE_COLORS, session::SavedProfile};

pub type ProfileId = u32;

/// Longest profile name.
pub const MAX_PROFILE_NAME: usize = 40;
/// Temporary profiles' badge colour (grey: they hold no sign-ins worth telling apart).
pub const TEMPORARY_COLOR: &str = "#71717a";
/// What the agent passes for a fresh temporary profile.
pub const NEW_TEMPORARY: &str = "new temporary";
/// What the agent passes for the main profile.
pub const MAIN: &str = "main";

#[derive(Clone, Debug, PartialEq)]
pub struct Profile {
    /// Never reused, so a deleted profile's folder or store is never picked up again.
    pub id: ProfileId,
    pub name: String,
    pub color: String,
    pub temporary: bool,
    /// The WebKit data store's identifier (macOS); random, never all zeros.
    pub store: [u8; 16],
    /// The task a temporary profile was made for (the agent may keep using it in that task).
    pub task: Option<TaskId>,
}

impl Profile {
    /// The letter on its tabs' badge.
    pub fn initial(&self) -> String {
        self.name.trim().chars().find(|c| c.is_alphanumeric()).map_or("?".into(), |c| c.to_uppercase().collect())
    }

    /// What the sidebar and toolbar show for a tab in this profile.
    pub fn badge(&self) -> Value {
        json!({ "id": self.id, "initial": self.initial(), "color": self.color, "name": self.name, "temporary": self.temporary })
    }
}

/// What the engine is asked for when a tab's webview is made.
#[derive(Clone, Debug, PartialEq)]
pub enum Store {
    /// The profile every tab used before profiles (WebView2's default profile; WebKit's
    /// default data store).
    Main,
    /// WebView2 profile `name` ("p-<id>", a folder under the user-data folder); WebKit's
    /// persistent store `id` (macOS 14+).
    Saved { name: String, id: [u8; 16] },
    /// WebView2 profile `name` ("t-<id>") in InPrivate mode: in memory, dropped with its last
    /// webview. WebKit: a non-persistent store, one per webview (wry can't share one yet).
    Temporary { name: String },
}

/// What this platform can do with profiles.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Support {
    /// Profiles at all (WebView2 runtimes with controller options; macOS 14+).
    pub profiles: bool,
    /// Several tabs can share one temporary profile (WebView2: yes; wry on macOS: each
    /// temporary tab has a store of its own).
    pub shared_temporary: bool,
}

#[derive(Debug, Default)]
pub struct Profiles {
    list: Vec<Profile>,
    next: ProfileId,
}

/// A random data store identifier: 16 bytes, not all zero (WebKit refuses that one).
fn new_store() -> [u8; 16] {
    let mut b = [0u8; 16];
    let _ = getrandom::fill(&mut b);
    if b == [0; 16] {
        b[15] = 1;
    }
    b
}

/// Names the agent's `profile` parameter uses for itself (and temporary profiles' names).
fn reserved(name: &str) -> bool {
    let n = name.trim().to_lowercase();
    n == MAIN
        || n == NEW_TEMPORARY
        || n == "temporary"
        || n.strip_prefix("temporary ").is_some_and(|r| !r.is_empty() && r.chars().all(|c| c.is_ascii_digit()))
}

fn same_name(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

impl Profiles {
    /// Saved profiles from `session.json`.
    pub fn from_saved(saved: &[SavedProfile], next: u32) -> Profiles {
        let list = saved
            .iter()
            .map(|s| Profile { id: s.id, name: s.name.clone(), color: s.color.clone(), temporary: false, store: s.store, task: None })
            .collect();
        Profiles { list, next }
    }

    /// The saved profiles for `session.json` (temporary ones are never written).
    pub fn to_saved(&self) -> (Vec<SavedProfile>, u32) {
        let saved = self
            .list
            .iter()
            .filter(|p| !p.temporary)
            .map(|p| SavedProfile { id: p.id, name: p.name.clone(), color: p.color.clone(), store: p.store })
            .collect();
        (saved, self.next)
    }

    pub(super) fn last_id(&self) -> ProfileId {
        self.next
    }

    fn next_id(&mut self) -> ProfileId {
        self.next = self.next.max(self.list.iter().map(|p| p.id).max().unwrap_or(0)) + 1;
        self.next
    }

    /// A checked name: trimmed, not empty, not too long, not one the agent uses for itself
    /// ("main", "new temporary", "Temporary 2"), not another profile's (case aside).
    fn check_name(&self, name: &str, except: Option<ProfileId>) -> Result<String, String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("Give the profile a name.".into());
        }
        if name.chars().count() > MAX_PROFILE_NAME {
            return Err(format!("A profile's name can be at most {MAX_PROFILE_NAME} characters."));
        }
        if reserved(name) {
            return Err(format!("“{name}” is kept for the agent; pick another name."));
        }
        if self.list.iter().any(|p| Some(p.id) != except && same_name(&p.name, name)) {
            return Err(format!("There's already a profile named “{name}”."));
        }
        Ok(name.to_string())
    }

    /// A new saved profile, in the first colour no other profile has.
    pub fn add(&mut self, name: &str) -> Result<ProfileId, String> {
        let name = self.check_name(name, None)?;
        let taken = |c: &&str| self.list.iter().any(|p| p.color == *c);
        let saved = self.list.iter().filter(|p| !p.temporary).count();
        let color = SPACE_COLORS.iter().find(|c| !taken(c)).unwrap_or(&SPACE_COLORS[saved % SPACE_COLORS.len()]).to_string();
        let id = self.next_id();
        self.list.push(Profile { id, name, color, temporary: false, store: new_store(), task: None });
        Ok(id)
    }

    /// Space names can repeat and can be reserved profile names. Never look up a
    /// cookie store by display name, even when two spaces came from one Arc profile.
    pub(super) fn add_for_space(&mut self, name: &str, color: &str) -> ProfileId {
        let id = self.next_id();
        let mut label = name.to_owned();
        if self.check_name(&label, None).is_err() {
            for n in id.. {
                let suffix = format!(" · {n}");
                label = name.chars().take(MAX_PROFILE_NAME - suffix.len()).collect::<String>() + &suffix;
                if self.find(&label).is_none() {
                    break;
                }
            }
        }
        self.list.push(Profile { id, name: label, color: color.into(), temporary: false, store: new_store(), task: None });
        id
    }

    /// A new temporary profile ("Temporary 1", "Temporary 2"…), for `task` if the agent made it.
    pub fn add_temporary(&mut self, task: Option<TaskId>) -> ProfileId {
        let free = |n: &usize| !self.list.iter().any(|p| p.temporary && p.name == format!("Temporary {n}"));
        let n = (1..).find(free).unwrap_or(1);
        let id = self.next_id();
        let profile = Profile { id, name: format!("Temporary {n}"), color: TEMPORARY_COLOR.into(), temporary: true, store: new_store(), task };
        self.list.push(profile);
        id
    }

    pub fn rename(&mut self, id: ProfileId, name: &str) -> Result<(), String> {
        match self.get(id) {
            None => return Err("That profile is gone.".into()),
            Some(p) if p.temporary => return Err("A temporary profile can't be renamed.".into()),
            Some(_) => {}
        }
        let name = self.check_name(name, Some(id))?;
        if let Some(p) = self.list.iter_mut().find(|p| p.id == id) {
            p.name = name;
        }
        Ok(())
    }

    /// One of the space colours.
    pub fn recolor(&mut self, id: ProfileId, color: &str) -> bool {
        let Some(p) = self.list.iter_mut().find(|p| p.id == id && !p.temporary) else { return false };
        if !SPACE_COLORS.contains(&color) {
            return false;
        }
        p.color = color.to_string();
        true
    }

    pub fn remove(&mut self, id: ProfileId) -> Option<Profile> {
        let i = self.list.iter().position(|p| p.id == id)?;
        Some(self.list.remove(i))
    }

    pub fn get(&self, id: ProfileId) -> Option<&Profile> {
        self.list.iter().find(|p| p.id == id)
    }

    /// `id` if there is such a profile (a tab or space whose profile is gone is in main).
    pub fn existing(&self, id: Option<ProfileId>) -> Option<ProfileId> {
        id.filter(|&id| self.get(id).is_some())
    }

    pub fn iter(&self) -> impl Iterator<Item = &Profile> {
        self.list.iter()
    }

    /// A profile by name, case aside.
    pub fn find(&self, name: &str) -> Option<&Profile> {
        self.list.iter().find(|p| same_name(&p.name, name))
    }

    /// What the engine makes a tab in profile `id` in.
    pub fn store(&self, id: Option<ProfileId>) -> Store {
        match id.and_then(|id| self.get(id)) {
            None => Store::Main,
            Some(p) if p.temporary => Store::Temporary { name: format!("t-{}", p.id) },
            Some(p) => Store::Saved { name: format!("p-{}", p.id), id: p.store },
        }
    }

    /// Temporary profiles no tab uses any more (`in_use`: every tab's profile) are gone: their
    /// data went with their last webview. Returns the ones removed.
    pub fn prune(&mut self, in_use: &[ProfileId]) -> Vec<ProfileId> {
        let gone: Vec<ProfileId> = self.list.iter().filter(|p| p.temporary && !in_use.contains(&p.id)).map(|p| p.id).collect();
        self.list.retain(|p| !gone.contains(&p.id));
        gone
    }

    /// Saved ones first, then temporary ones, each in the order they were made.
    fn ordered(&self) -> impl Iterator<Item = &Profile> {
        self.list.iter().filter(|p| !p.temporary).chain(self.list.iter().filter(|p| p.temporary))
    }

    /// The badge for a tab in profile `id`: null for main.
    pub fn badge(&self, id: Option<ProfileId>) -> Value {
        id.and_then(|id| self.get(id)).map_or(Value::Null, Profile::badge)
    }

    /// For the sidebar's menus: every profile, saved ones first, with how many tabs each has.
    pub fn menu_json(&self, tabs: impl Fn(Option<ProfileId>) -> usize) -> Value {
        self.ordered()
            .map(|p| {
                let mut b = p.badge();
                b["tabs"] = json!(tabs(Some(p.id)));
                b
            })
            .collect()
    }

    /// `list_profiles`: main first, then saved, then temporary ones, with their tab counts.
    pub fn list_json(&self, tabs: impl Fn(Option<ProfileId>) -> usize) -> Value {
        let main = json!({ "name": MAIN, "color": null, "temporary": false, "tabs": tabs(None) });
        let rest = self.ordered().map(|p| json!({ "name": p.name, "color": p.color, "temporary": p.temporary, "tabs": tabs(Some(p.id)) }));
        std::iter::once(main).chain(rest).collect()
    }
}

/// What the agent's `profile` parameter asks for, once checked.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Choice {
    Main,
    Profile(ProfileId),
    NewTemporary,
}

/// Check `open_tab`'s `profile` for task `task`: a saved profile's name, "main", "new
/// temporary", or a temporary profile this task made (or the user opened). `tabs(id)` counts a
/// profile's tabs (on macOS a temporary profile holds one tab).
pub fn parse_choice(arg: &str, p: &Profiles, task: TaskId, tabs: impl Fn(ProfileId) -> usize, support: Support) -> Result<Choice, String> {
    let name = arg.trim();
    if same_name(name, MAIN) {
        return Ok(Choice::Main);
    }
    if !support.profiles {
        return Err("This browser can't keep separate profiles here (it needs macOS 14 or a newer WebView2 runtime); every tab is in the main profile.".into());
    }
    if same_name(name, NEW_TEMPORARY) {
        return Ok(Choice::NewTemporary);
    }
    match p.find(name) {
        Some(found) if found.temporary && found.task.is_some_and(|t| t != task) => {
            Err(format!("“{}” belongs to another task. Pass \"{NEW_TEMPORARY}\" for one of your own.", found.name))
        }
        Some(found) if found.temporary && !support.shared_temporary && tabs(found.id) > 0 => {
            Err(format!("On this computer a temporary profile holds one tab. Pass \"{NEW_TEMPORARY}\" for another (it starts signed out)."))
        }
        Some(found) => Ok(Choice::Profile(found.id)),
        None => {
            let names: Vec<&str> =
                p.ordered().filter(|x| !x.temporary || x.task.is_none_or(|t| t == task)).map(|x| x.name.as_str()).collect();
            let known = if names.is_empty() { String::new() } else { format!(", or one of: {}", names.join(", ")) };
            Err(format!("No profile named “{name}”. Use \"{MAIN}\", \"{NEW_TEMPORARY}\"{known}. list_profiles lists them."))
        }
    }
}

/// Why a tab is opening, which decides its profile.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Opened {
    /// The user (new tab, the command bar, a tile, reopening): the space's default.
    User,
    /// A sign-in tab (ChatGPT, an MCP server, Google): always the main profile.
    SignIn,
    /// A page opened it (a popup, a target=_blank link): its opener's profile.
    Popup(Option<ProfileId>),
    /// The agent's `open_tab` or `restore_archived`: what it asked for (`choice`, checked),
    /// otherwise a task with a separate sign-in uses its own temporary profile (`own`, if it
    /// has one yet), otherwise the space's default.
    Agent { choice: Option<Choice>, separate: bool, own: Option<ProfileId> },
}

/// The profile a new tab opens in. `space` is the space's default profile.
pub fn pick(opened: Opened, space: Option<ProfileId>, p: &Profiles, support: Support) -> Choice {
    if !support.profiles && !matches!(opened, Opened::User) {
        return Choice::Main;
    }
    let space = || p.existing(space).map_or(Choice::Main, Choice::Profile);
    match opened {
        Opened::User => space(),
        Opened::SignIn => Choice::Main,
        // The engine creates a popup in its opener's native store, including an
        // ephemeral WKWebsiteDataStore that cannot be selected for an independent tab.
        Opened::Popup(opener) => p.existing(opener).map_or(Choice::Main, Choice::Profile),
        Opened::Agent { choice: Some(choice), .. } => choice,
        Opened::Agent { separate: true, own, .. } => match p.existing(own) {
            Some(own) if support.shared_temporary => Choice::Profile(own),
            _ => Choice::NewTemporary,
        },
        Opened::Agent { .. } => space(),
    }
}

/// What the step line adds to "Opening instagram.com" for `open_tab`'s `profile`: "(Japan
/// account)", or "in a temporary profile (signed out)". `separate`: the task runs with a
/// separate sign-in, so leaving it out means its temporary profile.
pub fn step_suffix(arg: Option<&str>, p: &Profiles, separate: bool) -> String {
    const TEMPORARY: &str = " in a temporary profile (signed out)";
    let Some(arg) = arg.map(str::trim) else {
        return if separate { TEMPORARY.into() } else { String::new() };
    };
    if same_name(arg, NEW_TEMPORARY) {
        return TEMPORARY.into();
    }
    match p.find(arg) {
        Some(found) if found.temporary => TEMPORARY.into(),
        Some(found) => format!(" ({} account)", found.name),
        None => String::new(),
    }
}

/// Saved sign-ins can be tied to a profile, and `sign_in` in a tab tries the
/// ones for that tab's profile first, then ones tied to none, then the rest. Stable within each
/// group. `of(entry)` is the profile an entry is tied to.
pub fn prefer_profile<T>(entries: &mut [T], tab: Option<ProfileId>, of: impl Fn(&T) -> Option<ProfileId>) {
    entries.sort_by_key(|e| match of(e) {
        p if p == tab => 0,
        None => 1,
        Some(_) => 2,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOTH: Support = Support { profiles: true, shared_temporary: true };
    const MAC: Support = Support { profiles: true, shared_temporary: false };
    const NONE: Support = Support { profiles: false, shared_temporary: false };

    fn two() -> (Profiles, ProfileId, ProfileId) {
        let mut p = Profiles::default();
        let work = p.add("Work").unwrap();
        let japan = p.add("Japan").unwrap();
        (p, work, japan)
    }

    #[test]
    fn space_stores_never_depend_on_the_display_name() {
        let mut p = Profiles::default();
        let a = p.add_for_space("Main", SPACE_COLORS[0]);
        let b = p.add_for_space("Main", SPACE_COLORS[0]);
        assert_ne!(a, b);
        assert_ne!(p.get(a).unwrap().store, p.get(b).unwrap().store);
        assert_ne!(p.get(a).unwrap().name, p.get(b).unwrap().name);
        let (saved, next) = p.to_saved();
        let restored = Profiles::from_saved(&saved, next);
        assert_eq!(restored.store(Some(a)), p.store(Some(a)));
        assert_eq!(restored.store(Some(b)), p.store(Some(b)));
    }

    #[test]
    fn saved_profiles_get_checked_names_and_their_own_colours() {
        let (mut p, work, japan) = two();
        assert_ne!(work, japan);
        assert_eq!(p.get(work).unwrap().name, "Work");
        assert_ne!(p.get(work).unwrap().color, p.get(japan).unwrap().color, "each new one a colour not taken");
        assert!(SPACE_COLORS.contains(&p.get(work).unwrap().color.as_str()));
        assert!(!p.get(work).unwrap().temporary);
        assert_eq!(p.add("  Client A  ").map(|id| p.get(id).unwrap().name.clone()), Ok("Client A".into()), "trimmed");
        assert!(p.add("work").unwrap_err().contains("already"), "names differ by more than case");
        assert!(p.add("   ").unwrap_err().contains("name"));
        assert!(p.add(&"x".repeat(MAX_PROFILE_NAME + 1)).is_err());
        for reserved in ["Main", "new temporary", "Temporary", "Temporary 3"] {
            assert!(p.add(reserved).is_err(), "{reserved} is what the agent says for itself");
        }
        assert!(p.add("Temporary staff").is_ok(), "only the agent's own words are kept");
        assert_ne!(p.get(work).unwrap().store, [0; 16]);
        assert_ne!(p.get(work).unwrap().store, p.get(japan).unwrap().store);
    }

    #[test]
    fn renaming_and_recolouring() {
        let (mut p, work, japan) = two();
        assert_eq!(p.rename(work, " Office "), Ok(()));
        assert_eq!(p.get(work).unwrap().name, "Office");
        assert_eq!(p.rename(work, "office"), Ok(()), "its own name in other case is fine");
        assert!(p.rename(work, "Japan").is_err());
        assert!(p.rename(99, "Gone").is_err());
        assert!(p.recolor(japan, SPACE_COLORS[2]));
        assert_eq!(p.get(japan).unwrap().color, SPACE_COLORS[2]);
        assert!(!p.recolor(japan, "red"), "only the space colours");
        assert!(!p.recolor(99, SPACE_COLORS[2]));
        assert_eq!(p.find("JAPAN").map(|x| x.id), Some(japan));
        assert_eq!(p.find(" office ").map(|x| x.id), Some(work));
        assert!(p.find("Home").is_none());
    }

    #[test]
    fn ids_are_never_reused_so_an_old_folder_is_never_picked_up() {
        let (mut p, work, japan) = two();
        assert_eq!(p.remove(japan).map(|x| x.name), Some("Japan".into()));
        assert!(p.get(japan).is_none());
        let again = p.add("Japan").unwrap();
        assert!(again > japan && again != work);
        // After a restart too.
        let (saved, next) = p.to_saved();
        let mut back = Profiles::from_saved(&saved, next);
        assert!(back.add("Later").unwrap() > again);
    }

    #[test]
    fn temporary_profiles_are_numbered_grey_and_belong_to_their_task() {
        let mut p = Profiles::default();
        let a = p.add_temporary(Some(7));
        let b = p.add_temporary(None);
        let (pa, pb) = (p.get(a).unwrap(), p.get(b).unwrap());
        assert_eq!((pa.name.as_str(), pb.name.as_str()), ("Temporary 1", "Temporary 2"));
        assert!(pa.temporary && pb.temporary);
        assert_eq!((pa.task, pb.task), (Some(7), None));
        assert_eq!(pa.color, TEMPORARY_COLOR);
        assert!(p.rename(a, "Keep me").is_err(), "a temporary profile keeps its name");
        assert!(!p.recolor(a, SPACE_COLORS[2]));
        // The number is the lowest free one.
        p.remove(a);
        let again = p.add_temporary(None);
        assert_eq!(p.get(again).unwrap().name, "Temporary 1");
    }

    #[test]
    fn what_each_engine_is_asked_for() {
        let (mut p, work, _) = two();
        let temp = p.add_temporary(None);
        assert_eq!(p.store(None), Store::Main);
        assert_eq!(p.store(Some(work)), Store::Saved { name: format!("p-{work}"), id: p.get(work).unwrap().store });
        assert_eq!(p.store(Some(temp)), Store::Temporary { name: format!("t-{temp}") });
        assert_eq!(p.store(Some(999)), Store::Main, "a profile that's gone");
    }

    #[test]
    fn session_round_trip_keeps_saved_profiles_and_drops_temporary_ones() {
        let (mut p, work, japan) = two();
        assert!(p.recolor(japan, SPACE_COLORS[6]));
        let temp = p.add_temporary(Some(3));
        let (saved, next) = p.to_saved();
        assert_eq!(saved.iter().map(|s| s.id).collect::<Vec<_>>(), vec![work, japan]);
        let back = Profiles::from_saved(&saved, next);
        assert_eq!(back.get(work), p.get(work));
        assert_eq!(back.get(japan).unwrap().color, SPACE_COLORS[6]);
        assert!(back.get(temp).is_none());
        // Through JSON, as session.rs writes and reads it.
        let json = crate::session::profiles_json(&saved, next);
        let text = format!(r#"{{"tabs":[{{"url":"https://a/"}}],"profiles":{},"nextProfile":{}}}"#, json["profiles"], json["nextProfile"]);
        let s = crate::session::parse(&text).unwrap();
        let mut again = Profiles::from_saved(&s.profiles, s.next_profile);
        assert_eq!(again.get(work), p.get(work));
        assert_eq!(again.get(japan), p.get(japan));
        assert!(again.add("New").unwrap() > temp, "not even a temporary profile's id comes back");
    }

    #[test]
    fn temporary_profiles_go_with_their_last_tab() {
        let (mut p, work, _) = two();
        let a = p.add_temporary(Some(1));
        let b = p.add_temporary(None);
        assert_eq!(p.prune(&[work, a]), vec![b]);
        assert!(p.get(a).is_some() && p.get(work).is_some());
        assert_eq!(p.prune(&[]), vec![a], "saved profiles stay without tabs");
        assert!(p.get(work).is_some());
    }

    #[test]
    fn badges_for_the_sidebar_and_toolbar() {
        let (mut p, work, _) = two();
        p.rename(work, "  été work").unwrap();
        assert_eq!(p.badge(None), Value::Null, "main: no badge");
        let b = p.badge(Some(work));
        assert_eq!((b["initial"].as_str(), b["name"].as_str()), (Some("É"), Some("été work")));
        assert_eq!(b["color"], p.get(work).unwrap().color.as_str());
        assert_eq!(b["temporary"], false);
        let t = p.add_temporary(None);
        assert_eq!(p.badge(Some(t))["initial"], "T");
        assert_eq!(p.badge(Some(t))["temporary"], true);
        assert_eq!(p.badge(Some(404)), Value::Null);
        assert_eq!(Profile { name: "#1".into(), ..p.get(work).unwrap().clone() }.initial(), "1");
    }

    #[test]
    fn list_profiles_counts_tabs_with_main_first() {
        let (mut p, work, japan) = two();
        let t = p.add_temporary(Some(2));
        let counts = |id: Option<ProfileId>| match id {
            None => 5,
            Some(i) if i == work => 2,
            Some(i) if i == t => 1,
            _ => 0,
        };
        let list = p.list_json(counts);
        let names: Vec<&str> = list.as_array().unwrap().iter().map(|x| x["name"].as_str().unwrap()).collect();
        assert_eq!(names, vec!["main", "Work", "Japan", "Temporary 1"]);
        assert_eq!(list[0], json!({ "name": "main", "color": null, "temporary": false, "tabs": 5 }));
        assert_eq!(list[1]["tabs"], 2);
        assert_eq!(list[2]["tabs"], 0);
        assert_eq!(list[3]["temporary"], true);
        // The sidebar's list has ids and badges, no main.
        let menu = p.menu_json(counts);
        assert_eq!(menu.as_array().unwrap().len(), 3);
        assert_eq!(menu[0]["id"], work);
        assert_eq!(menu[1]["id"], japan);
        assert_eq!(menu[0]["initial"], "W");
        assert_eq!(menu[0]["tabs"], 2);
    }

    #[test]
    fn the_agents_profile_parameter() {
        let (mut p, work, _) = two();
        let mine = p.add_temporary(Some(1));
        let _theirs = p.add_temporary(Some(2));
        let users = p.add_temporary(None);
        let none = |_: ProfileId| 0;
        assert_eq!(parse_choice("main", &p, 1, none, BOTH), Ok(Choice::Main));
        assert_eq!(parse_choice(" Main ", &p, 1, none, BOTH), Ok(Choice::Main));
        assert_eq!(parse_choice("work", &p, 1, none, BOTH), Ok(Choice::Profile(work)));
        assert_eq!(parse_choice("New Temporary", &p, 1, none, BOTH), Ok(Choice::NewTemporary));
        assert_eq!(parse_choice("Temporary 1", &p, 1, none, BOTH), Ok(Choice::Profile(mine)), "its own temporary profile");
        assert_eq!(parse_choice("Temporary 3", &p, 1, none, BOTH), Ok(Choice::Profile(users)), "one the user opened");
        let other = parse_choice("Temporary 2", &p, 1, none, BOTH).unwrap_err();
        assert!(other.contains("another task"), "{other}");
        let unknown = parse_choice("Personal", &p, 1, none, BOTH).unwrap_err();
        assert!(unknown.contains("No profile named “Personal”") && unknown.contains("Work, Japan"), "{unknown}");
        assert!(unknown.contains(NEW_TEMPORARY));
        assert!(!unknown.contains("Temporary 2"), "another task's profile isn't offered: {unknown}");
        assert!(parse_choice("", &p, 1, none, BOTH).is_err());
        // Without profiles (macOS 13, an old WebView2 runtime) only main works.
        assert_eq!(parse_choice("main", &p, 1, none, NONE), Ok(Choice::Main));
        assert!(parse_choice("Work", &p, 1, none, NONE).unwrap_err().contains("can't"));
        assert!(parse_choice("new temporary", &p, 1, none, NONE).is_err());
        // On macOS a temporary profile holds one tab.
        let one = |id: ProfileId| usize::from(id == mine);
        assert!(parse_choice("Temporary 1", &p, 1, one, MAC).unwrap_err().contains(NEW_TEMPORARY));
        assert_eq!(parse_choice("Temporary 1", &p, 1, one, BOTH), Ok(Choice::Profile(mine)));
        assert_eq!(parse_choice("Work", &p, 1, |_| 3, MAC), Ok(Choice::Profile(work)));
    }

    #[test]
    fn which_profile_a_new_tab_opens_in() {
        let (mut p, work, japan) = two();
        let temp = p.add_temporary(None);
        let agent = |choice, separate, own| Opened::Agent { choice, separate, own };
        // The user: the space's default; main without one (or if it's gone).
        assert_eq!(pick(Opened::User, None, &p, BOTH), Choice::Main);
        assert_eq!(pick(Opened::User, Some(work), &p, BOTH), Choice::Profile(work));
        assert_eq!(pick(Opened::User, Some(404), &p, BOTH), Choice::Main);
        // Sign-in tabs never leave main.
        assert_eq!(pick(Opened::SignIn, Some(work), &p, BOTH), Choice::Main);
        // A popup stays with its page, whatever the space says.
        assert_eq!(pick(Opened::Popup(Some(japan)), Some(work), &p, BOTH), Choice::Profile(japan));
        assert_eq!(pick(Opened::Popup(None), Some(work), &p, BOTH), Choice::Main);
        assert_eq!(pick(Opened::Popup(Some(temp)), None, &p, BOTH), Choice::Profile(temp));
        assert_eq!(pick(Opened::Popup(Some(temp)), None, &p, MAC), Choice::Profile(temp));
        // The agent: what it asked for, else its separate sign-in, else the space's default.
        assert_eq!(pick(agent(Some(Choice::Main), false, None), Some(work), &p, BOTH), Choice::Main);
        assert_eq!(pick(agent(Some(Choice::Profile(japan)), true, Some(temp)), None, &p, BOTH), Choice::Profile(japan));
        assert_eq!(pick(agent(None, false, None), Some(work), &p, BOTH), Choice::Profile(work));
        assert_eq!(pick(agent(None, true, None), Some(work), &p, BOTH), Choice::NewTemporary);
        assert_eq!(pick(agent(None, true, Some(temp)), Some(work), &p, BOTH), Choice::Profile(temp));
        assert_eq!(pick(agent(None, true, Some(temp)), None, &p, MAC), Choice::NewTemporary, "one tab per temporary profile");
        assert_eq!(pick(agent(None, true, Some(404)), None, &p, BOTH), Choice::NewTemporary, "its profile went with its last tab");
        // Without profiles, everything is main.
        assert_eq!(pick(Opened::User, Some(work), &p, NONE), Choice::Profile(work));
        assert_eq!(pick(agent(None, true, None), None, &p, NONE), Choice::Main);
    }

    #[test]
    fn step_lines_say_which_account() {
        let (mut p, _, _) = two();
        p.add_temporary(Some(1));
        assert_eq!(step_suffix(None, &p, false), "");
        assert_eq!(step_suffix(Some("main"), &p, true), "");
        assert_eq!(step_suffix(Some("japan"), &p, false), " (Japan account)");
        assert_eq!(step_suffix(Some("new temporary"), &p, false), " in a temporary profile (signed out)");
        assert_eq!(step_suffix(Some("Temporary 1"), &p, false), " in a temporary profile (signed out)");
        assert_eq!(step_suffix(None, &p, true), " in a temporary profile (signed out)");
        assert_eq!(step_suffix(Some("Nope"), &p, false), "", "it will fail; say nothing more");
    }

    #[test]
    fn sign_ins_for_the_tabs_profile_come_first() {
        let (_, work, japan) = two();
        // (login, profile it's tied to)
        let mut entries = vec![("a", Some(japan)), ("b", None), ("c", Some(work)), ("d", None), ("e", Some(work))];
        prefer_profile(&mut entries, Some(work), |e| e.1);
        assert_eq!(entries.iter().map(|e| e.0).collect::<String>(), "cebda");
        prefer_profile(&mut entries, None, |e| e.1);
        assert_eq!(entries.iter().map(|e| e.0).collect::<String>(), "bdcea", "main: untied first");
    }
}
