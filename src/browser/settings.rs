use std::{collections::VecDeque, path::PathBuf, sync::Mutex, thread};

use serde_json::{Value, json};

use super::{
    Browser, Command, Event, QUEUE, SETTINGS_URL, TabId, WindowAction,
    arc_import::{self, Import, Picker, Report},
    now_secs, platform, profiles, session,
};

static IMPORTS: Mutex<VecDeque<Report>> = Mutex::new(VecDeque::new());

pub(super) fn drain_imports() {
    if let Ok(mut imports) = IMPORTS.lock() {
        QUEUE.with(|queue| queue.borrow_mut().extend(imports.drain(..).map(Event::ArcImported)));
    }
}

#[derive(Default)]
pub(super) struct State {
    busy: bool,
    arc: String,
    passwords: String,
}

impl Browser {
    pub(super) fn open_settings(&mut self) {
        self.close_command_bar(false);
        if let Some(id) = self.tabs.iter().find(|tab| tab.url == SETTINGS_URL && tab.owner.is_none()).map(|tab| tab.id) {
            self.activate(id);
        } else {
            self.open_tab_in(SETTINGS_URL.into(), true, None, None);
        }
        self.focus_content();
    }

    pub(super) fn send_settings(&self) {
        let state = json!({
            "type": "browserSettings",
            "update": self.updater.settings_snapshot(),
            "sidebarDocked": self.sidebar_docked,
            "importBusy": self.settings.busy,
            "arcStatus": self.settings.arc,
            "passwordStatus": self.settings.passwords,
        })
        .to_string();
        for view in self.tabs.iter().filter(|tab| tab.url == SETTINGS_URL && tab.owner.is_none()).filter_map(|t| t.view.as_ref()) {
            if view.state().url.as_deref() == Some(SETTINGS_URL) {
                view.post_json(&state);
            }
        }
    }

    pub(super) fn on_settings_message(&mut self, id: TabId, raw: &str) {
        if raw.len() > 256
            || !self.tab(id).is_some_and(|tab| {
                tab.owner.is_none() && tab.view.as_ref().is_some_and(|view| view.state().url.as_deref() == Some(SETTINGS_URL))
            })
        {
            return;
        }
        let Ok(msg) = serde_json::from_str::<Value>(raw) else { return };
        if msg["cmd"] == "ready" {
            self.refresh_tab(id);
            self.send_settings();
            return;
        }
        if !self.visible_tabs().contains(&id) {
            return;
        }
        match msg["cmd"].as_str().unwrap_or_default() {
            cmd @ ("checkUpdate" | "downloadUpdate" | "restartForUpdate") => self.on_update_command(cmd),
            "toggleSidebar" => self.run(Command::ToggleSidebar),
            "managePasswords" => {
                self.on_vault_message("vaultOpen", &Value::Null);
                self.set_agent_open(true);
            }
            "importInstalledArc" if !self.settings.busy => {
                self.settings.busy = true;
                self.settings.arc = "Reading Arc data…".into();
                self.send_settings();
                read_import(|| Report::Data(arc_import::installed(now_secs())));
            }
            "chooseArcFile" | "chooseArcFolder" | "choosePasswords" if !self.settings.busy => {
                let picker = match msg["cmd"].as_str().unwrap_or_default() {
                    "chooseArcFile" => Picker::Sidebar,
                    "chooseArcFolder" => Picker::Folder,
                    _ => Picker::Passwords,
                };
                self.settings.busy = true;
                self.send_settings();
                self.window_action(WindowAction::PickArc(picker));
            }
            _ => {}
        }
    }

    pub(super) fn on_update_command(&mut self, cmd: &str) {
        match cmd {
            "checkUpdate" => self.updater.check(true),
            "downloadUpdate" => self.updater.download(),
            "restartForUpdate" if self.updater.apply(true) => self.window_action(WindowAction::Close),
            _ => {}
        }
        self.ui_dirty = true;
        self.send_settings();
    }

    pub(super) fn on_arc_picked(&mut self, kind: Picker, path: Option<PathBuf>) {
        let Some(path) = path else {
            self.settings.busy = false;
            self.send_settings();
            return;
        };
        match kind {
            Picker::Passwords => self.settings.passwords = "Reading the password export…".into(),
            _ => self.settings.arc = "Reading Arc data…".into(),
        }
        self.send_settings();
        read_import(move || match kind {
            Picker::Sidebar => Report::Data(arc_import::sidebar_file(&path)),
            Picker::Folder => Report::Data(arc_import::folder(&path, now_secs())),
            Picker::Passwords => Report::Passwords(arc_import::passwords(&path)),
        });
    }

    pub(super) fn on_arc_imported(&mut self, report: Report) {
        self.settings.busy = false;
        match report {
            Report::Data(Ok(data)) => self.settings.arc = self.apply_arc_import(data),
            Report::Data(Err(error)) => self.settings.arc = error,
            Report::Passwords(result) => {
                self.settings.passwords = result
                    .and_then(|bytes| {
                        let text = std::str::from_utf8(&bytes).map_err(|_| "Choose a UTF-8 password CSV exported from Arc.")?;
                        self.agent.vault.vault().import_arc(text, now_secs())
                    })
                    .unwrap_or_else(|error| error);
                self.agent_changed();
            }
        }
        self.send_settings();
    }

    fn apply_arc_import(&mut self, data: Import) -> String {
        let mut spaces = 0;
        let mut tabs = 0;
        let mut existing = 0;
        for source in data.spaces {
            if self.spaces.iter().any(|space| space.arc_source.as_deref() == Some(&source.source)) {
                existing += 1;
                continue;
            }
            let profile = source.profile.and_then(|name| {
                if !self.host.profile_support().profiles {
                    return None;
                }
                let name: String = format!("Arc · {name}").chars().take(profiles::MAX_PROFILE_NAME).collect();
                let existing = self.profiles.iter().find(|p| !p.temporary && p.name == name).map(|p| p.id);
                existing.or_else(|| self.profiles.add(&name).ok())
            });
            let space = self.add_space(source.name, source.color);
            let mut first = None;
            for (page, pinned) in source.tabs {
                let id = self.add_tab(page.url.clone(), page.title.clone(), page.favicon.clone(), true);
                let tab = self.tabs.last_mut().expect("just added");
                tab.space = space;
                tab.recorded_url = page.url.clone();
                tab.pin = pinned.then_some(page);
                tab.profile = profile;
                first.get_or_insert(id);
                tabs += 1;
            }
            if let Some(sp) = self.space_mut(space) {
                sp.active = first;
                sp.arc_source = Some(source.source);
                sp.profile = profile;
            }
            spaces += 1;
        }
        let [bookmarks, history, archived] = self.library.merge_import(data.bookmarks, data.history, data.archive, now_secs());
        let library_saved = session::save_library(&mut self.library);
        let session_saved = self.save_session();
        self.ui_dirty = true;
        let counts = [
            (spaces, "space", "spaces"),
            (tabs, "tab", "tabs"),
            (bookmarks, "bookmark", "bookmarks"),
            (history, "history entry", "history entries"),
            (archived, "archived tab", "archived tabs"),
        ];
        let added: Vec<_> = counts
            .into_iter()
            .filter(|(n, _, _)| *n > 0)
            .map(|(n, one, many)| format!("{n} {}", if n == 1 { one } else { many }))
            .collect();
        let mut summary =
            if added.is_empty() { "No new Arc data was added.".to_string() } else { format!("Imported {}.", added.join(", ")) };
        if existing > 0 {
            summary.push_str(&format!(" Kept {existing} previously imported {}.", if existing == 1 { "space" } else { "spaces" }));
        }
        for warning in data.warnings {
            summary.push(' ');
            summary.push_str(&warning);
        }
        if library_saved.is_err() || session_saved.is_err() {
            summary.push_str(" Some imported data is still waiting to be saved. Browser will retry while it’s open.");
        }
        summary
    }
}

fn read_import(read: impl FnOnce() -> Report + Send + 'static) {
    thread::spawn(move || {
        let report = read();
        if let Ok(mut queue) = IMPORTS.lock() {
            queue.push_back(report);
        }
        platform::wake_any_thread();
    });
}
