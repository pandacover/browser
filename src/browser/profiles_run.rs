//! The browser's side of profiles (16): which profile a new tab gets, moving a tab to another
//! profile, the sidebar's menus (Open in profile, Profile for new tabs, Profiles), signing a
//! profile out of everything or deleting it, the command bar's "Open in profile" actions, and
//! the agent's `profile` parameter. The decisions themselves are in `profiles.rs`.

use serde_json::{Value, json};

use super::{
    Browser, NEW_TAB_URL, Rect, TabId, forget_profile, log,
    context::SpaceId,
    profiles::{self, Choice, Opened, ProfileId, Store, Support},
};

/// The command bar's actions for the active tab ("Open in profile: Work") start with this.
const ACTION_PREFIX: &str = "profile:";

impl Browser {
    pub(super) fn profile_support(&self) -> Support {
        self.host.profile_support()
    }

    /// How many tabs are in profile `p` (None: main).
    pub(super) fn profile_tabs(&self, p: Option<ProfileId>) -> usize {
        self.tabs.iter().filter(|t| t.profile == p).count()
    }

    /// The profile a new tab opens in, making a temporary one if that's what it gets. `space`:
    /// the space it opens in (None: the current one), whose default applies.
    pub(super) fn profile_for(&mut self, opened: Opened, space: Option<SpaceId>) -> Option<ProfileId> {
        let space = space.unwrap_or(self.space);
        let default = self.spaces.iter().find(|s| s.id == space).and_then(|s| s.profile);
        match profiles::pick(opened, default, &self.profiles, self.profile_support()) {
            Choice::Main => None,
            Choice::Profile(id) => Some(id),
            Choice::NewTemporary => {
                // The agent's belongs to its task, so no other task can use it.
                let task = matches!(opened, Opened::Agent { .. }).then_some(self.agent.t.id);
                Some(self.profiles.add_temporary(task))
            }
        }
    }

    pub(super) fn profiles_menu_json(&self) -> Value {
        self.profiles.menu_json(|p| self.profile_tabs(p))
    }

    /// A temporary profile whose last tab closed is gone (its data went with its webview).
    pub(super) fn prune_profiles(&mut self) {
        let in_use: Vec<ProfileId> = self.tabs.iter().filter_map(|t| t.profile).collect();
        if !self.profiles.prune(&in_use).is_empty() {
            self.ui_dirty = true;
        }
    }

    /// After "Sign out of everything": its open pages load again, signed out.
    pub(super) fn reload_profile_tabs(&mut self, profile: ProfileId) {
        for t in self.tabs.iter().filter(|t| t.view_profile == Some(profile)) {
            if let Some(v) = &t.view {
                v.reload();
            }
        }
    }

    /// Open tab `id` in another profile: the same page in a new webview, with that profile's
    /// cookies (back and forward start over). Not while a task works in it.
    pub(super) fn move_to_profile(&mut self, id: TabId, profile: Option<ProfileId>) -> Result<(), String> {
        if profile.is_some() && !self.profile_support().profiles {
            return Err("Profiles aren't available on this computer.".into());
        }
        if self.agent.holder(id).is_some() {
            return Err("The agent is working in this tab. Stop its task first.".into());
        }
        if self.agent.is_signin_tab(id) {
            return Err("Sign-in tabs stay in the main profile.".into());
        }
        let before = self.visible_tabs();
        let Some(tab) = self.tab_mut(id) else { return Err("That tab is gone.".into()) };
        if tab.profile == profile {
            return Ok(());
        }
        tab.profile = profile;
        // A webview on its way is replaced when it arrives (`setup_tab`); a tab without one
        // gets its webview in the new profile when it's shown.
        let Some(view) = tab.view.take() else { return Ok(()) };
        let (pane, bounds) = (tab.pane, tab.bounds);
        let url = if tab.url.is_empty() { NEW_TAB_URL.to_string() } else { tab.url.clone() };
        tab.pending_url = Some(url);
        tab.loading = before.contains(&id);
        tab.can_back = false;
        tab.can_forward = false;
        tab.crashed = false;
        tab.audible = false;
        tab.suspending = false;
        tab.parked = false;
        tab.bounds = Rect::default();
        // Off screen it waits, asleep, until it's shown.
        tab.suspended = !before.contains(&id);
        self.close_view(id, view, pane, bounds, &before);
        self.sync_views(&before);
        self.ui_dirty = true;
        Ok(())
    }

    /// The sidebar's profile commands.
    pub(super) fn on_profile_message(&mut self, msg: &Value) {
        let id = msg["id"].as_u64().map(|v| v as TabId);
        let profile = msg["profile"].as_u64().map(|v| v as ProfileId).filter(|&p| self.profiles.get(p).is_some());
        let result = match msg["cmd"].as_str().unwrap_or_default() {
            // {id, profile: id | "main" | "temporary"}
            "openInProfile" => {
                let Some(id) = id else { return };
                let target = match msg["profile"].as_str() {
                    Some("main") => Ok(None),
                    Some("temporary") if self.profile_support().profiles => Ok(Some(self.profiles.add_temporary(None))),
                    _ => match profile {
                        Some(p) if self.temporary_full(p) => Err("On this computer a temporary profile holds one tab.".to_string()),
                        Some(p) => Ok(Some(p)),
                        None => Err("That profile is gone.".into()),
                    },
                };
                target.and_then(|p| self.move_to_profile(id, p))
            }
            // "New profile…": {name, id?}; the tab, if given, moves into it.
            "newProfile" => {
                if !self.profile_support().profiles {
                    return;
                }
                match self.profiles.add(msg["name"].as_str().unwrap_or_default()) {
                    Ok(p) => match id {
                        Some(id) => self.move_to_profile(id, Some(p)),
                        None => Ok(()),
                    },
                    Err(e) => Err(e),
                }
            }
            "renameProfile" => match profile {
                Some(p) => self.profiles.rename(p, msg["name"].as_str().unwrap_or_default()),
                None => Ok(()),
            },
            "profileColor" => {
                if let Some(p) = profile {
                    self.profiles.recolor(p, msg["color"].as_str().unwrap_or_default());
                }
                Ok(())
            }
            "clearProfile" => {
                if let Some(p) = profile {
                    self.clear_profile(p);
                }
                Ok(())
            }
            // The sidebar asked the user first.
            "deleteProfile" => {
                if let Some(p) = profile {
                    self.delete_profile(p);
                }
                Ok(())
            }
            // {space, profile: id | null}: only a saved profile (a temporary one doesn't last).
            "spaceProfile" => {
                let saved = profile.filter(|&p| self.profiles.get(p).is_some_and(|p| !p.temporary));
                if let Some(sp) = msg["space"].as_u64().and_then(|s| self.space_mut(s as SpaceId)) {
                    sp.profile = saved;
                }
                Ok(())
            }
            _ => Ok(()),
        };
        if let Err(e) = result {
            log(&format!("profiles: {e}"));
            if let Some(view) = &self.ui {
                view.post_json(&json!({ "type": "profileError", "text": e }).to_string());
            }
        }
        self.agent.dirty = true;
        self.ui_dirty = true;
    }

    /// A temporary profile that can't take another tab (macOS: one store per webview).
    fn temporary_full(&self, p: ProfileId) -> bool {
        !self.profile_support().shared_temporary && self.profiles.get(p).is_some_and(|x| x.temporary) && self.profile_tabs(Some(p)) > 0
    }

    /// "Sign out of everything": a saved profile's cookies and site data are cleared; its open
    /// pages reload once that's done (`Event::ProfileCleared`).
    pub(super) fn clear_profile(&mut self, p: ProfileId) {
        let store = self.profiles.store(Some(p));
        if matches!(store, Store::Saved { .. }) {
            self.host.clear_profile(&store, p);
        }
    }

    /// Delete a saved profile: its tabs close (to the archive, like any closed tab), spaces
    /// that opened new tabs in it go back to main, then its data is cleared and its folder (or
    /// macOS data store) removed. Saved sign-ins are kept and untied from it.
    pub(super) fn delete_profile(&mut self, p: ProfileId) {
        let store = self.profiles.store(Some(p));
        if !matches!(store, Store::Saved { .. }) {
            return;
        }
        for id in forget_profile(&self.tabs, &mut self.spaces, p) {
            self.remove_tab(id, false);
        }
        self.profiles.remove(p);
        self.agent.vault.vault().untie_profile(p);
        self.host.delete_profile(&store);
        self.ui_dirty = true;
    }

    // ------------------------------------------------------------ the command bar

    /// "Open in profile: Work" and the like, for the active tab: every profile it isn't in.
    pub(super) fn profile_actions(&self) -> Vec<Value> {
        let support = self.profile_support();
        let Some(tab) = self.active.and_then(|id| self.tab(id)) else { return Vec::new() };
        if !support.profiles || self.agent.holder(tab.id).is_some() || self.agent.is_signin_tab(tab.id) {
            return Vec::new();
        }
        let action = |name: String, label: String, detail: &str| json!({ "name": name, "label": label, "detail": detail, "keys": [] });
        let mut out = Vec::new();
        if tab.profile.is_some() {
            out.push(action(format!("{ACTION_PREFIX}main"), "Open in profile: Main".into(), "this page with your usual sign-ins"));
        }
        for p in self.profiles.iter().filter(|p| !p.temporary && Some(p.id) != tab.profile) {
            out.push(action(format!("{ACTION_PREFIX}{}", p.id), format!("Open in profile: {}", p.name), "this page with that profile's sign-ins"));
        }
        out.push(action(format!("{ACTION_PREFIX}temporary"), "Open in profile: Temporary".into(), "signed out; forgotten when closed"));
        out
    }

    /// Runs one of `profile_actions`; false if `name` isn't one.
    pub(super) fn run_profile_action(&mut self, name: &str) -> bool {
        let Some(which) = name.strip_prefix(ACTION_PREFIX) else { return false };
        let Some(id) = self.active else { return true };
        let msg = match which.parse::<u64>() {
            Ok(p) => json!({ "cmd": "openInProfile", "id": id, "profile": p }),
            Err(_) => json!({ "cmd": "openInProfile", "id": id, "profile": which }),
        };
        self.on_profile_message(&msg);
        true
    }

    // ------------------------------------------------------------ the agent

    /// The profile the agent's `open_tab` (or `restore_archived`) opens in: its `profile`
    /// parameter, checked, else the task's separate sign-in, else the space's default.
    pub(super) fn agent_open_profile(&mut self, input: &Value, space: Option<SpaceId>) -> Result<Option<ProfileId>, String> {
        let support = self.profile_support();
        let task = self.agent.t.id;
        let choice = match input["profile"].as_str() {
            Some(arg) => Some(profiles::parse_choice(arg, &self.profiles, task, |p| self.profile_tabs(Some(p)), support)?),
            None => None,
        };
        let (separate, own) = (self.agent.t.separate, self.agent.t.own_profile);
        let p = self.profile_for(Opened::Agent { choice, separate, own }, space);
        if separate && choice.is_none() {
            self.agent.t.own_profile = p;
        }
        Ok(p)
    }

    /// How the agent names tab `id`'s profile (None for main).
    pub(super) fn profile_name(&self, p: Option<ProfileId>) -> Option<&str> {
        p.and_then(|p| self.profiles.get(p)).map(|p| p.name.as_str())
    }

    /// `list_profiles`.
    pub(super) fn list_profiles_json(&self) -> Value {
        self.profiles.list_json(|p| self.profile_tabs(p))
    }
}
