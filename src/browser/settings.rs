use std::{collections::{HashMap, HashSet, VecDeque}, path::PathBuf, sync::{Arc, Mutex}, thread, vec};

use serde_json::{Value, json};

use crate::{library::{Archived, Library, Page, Visit}, session::INTERFACE_FONT_SCALES};

use super::{
    Browser, Command, Event, QUEUE, SETTINGS_URL, Space, SpaceId, TIMER_ARC_IMPORT, Tab, TabId, WindowAction,
    arc_import::{self, Import, Picker, Report},
    next_tab_id, now_secs, platform,
};

static IMPORTS: Mutex<VecDeque<Report>> = Mutex::new(VecDeque::new());
static MERGES: Mutex<VecDeque<Merge>> = Mutex::new(VecDeque::new());

pub(super) fn drain_imports() {
    if let Ok(mut imports) = IMPORTS.lock() {
        QUEUE.with(|queue| queue.borrow_mut().extend(imports.drain(..).map(Event::ArcImported)));
    }
    if let Ok(mut merges) = MERGES.lock() {
        QUEUE.with(|queue| queue.borrow_mut().extend(merges.drain(..).map(Event::ArcMerged)));
    }
}

#[derive(Default)]
pub(super) struct State {
    busy: bool,
    arc: String,
    passwords: String,
    password_target: Option<(SpaceId, Option<super::ProfileId>)>,
    pub(super) pending_passwords: Option<TabId>,
    work: Option<ArcWork>,
}

impl State {
    pub fn applying_arc(&self) -> bool {
        self.work.is_some()
    }
}

struct ImportedLibrary {
    bookmarks: Vec<Page>,
    history: Vec<Visit>,
    archive: Vec<Archived>,
}

pub(crate) struct Merge {
    base: Library,
    merged: Library,
    counts: [usize; 3],
}

struct ArcWork {
    inputs: Arc<ImportedLibrary>,
    spaces: vec::IntoIter<arc_import::Space>,
    staging: Option<StagingSpace>,
    warnings: Vec<String>,
    counts: [usize; 5],
    existing: usize,
    legacy: HashMap<String, SpaceId>,
    repairs: Vec<(SpaceId, arc_import::Favorites)>,
}

struct StagingSpace {
    target: SpaceId,
    new_space: Option<Space>,
    incoming: vec::IntoIter<(Page, bool)>,
    tabs: Vec<Tab>,
}

impl Browser {
    pub(super) fn open_settings(&mut self) {
        self.close_command_bar(false);
        if let Some(id) = self.tabs.iter().find(|tab| tab.space == self.space && tab.url == SETTINGS_URL && tab.owner.is_none()).map(|tab| tab.id) {
            self.activate(id);
        } else {
            self.open_tab(SETTINGS_URL.into(), true, None);
        }
        self.focus_content();
    }

    pub(super) fn send_settings(&self) {
        let mut state = json!({
            "type": "browserSettings",
            "update": self.updater.settings_snapshot(),
            "sidebarDocked": self.sidebar_docked,
            "performance": self.performance.prefs.json(),
            "performanceError": self.performance.error,
            "interfaceFontScale": self.interface_font_scale,
            "importBusy": self.settings.busy,
            "arcStatus": self.settings.arc,
            "passwordStatus": self.settings.passwords,
            "storageIssue": self.storage_issue,
            "storageError": self.storage_error,
        });
        for tab in self.tabs.iter().filter(|tab| tab.url == SETTINGS_URL && tab.owner.is_none()) {
            if let Some(view) = &tab.view && view.state().url.as_deref() == Some(SETTINGS_URL) {
                let space = self.spaces.iter().find(|s| s.id == tab.space);
                state["spaceName"] = json!(space.map(|s| &s.name));
                view.post_json(&state.to_string());
            }
        }
    }

    pub(super) fn on_settings_message(&mut self, id: TabId, raw: &str) {
        if raw.len() > 512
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
            "openAppearance" => self.open_command_bar(super::CommandMode::Appearance),
            "toggleSidebar" => self.run(Command::ToggleSidebar),
            "setPerformance" => self.update_performance(&msg),
            "setInterfaceFont" => {
                if let Some(scale) = msg["scale"].as_u64().and_then(|v| u16::try_from(v).ok())
                    .filter(|scale| INTERFACE_FONT_SCALES.contains(scale))
                {
                    self.update_interface_font(scale);
                }
            }
            "managePasswords" => self.open_saved_passwords(),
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
                if picker == Picker::Passwords {
                    self.settings.password_target = self.current_space().map(|s| (s.id, s.profile));
                }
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
            "restartForUpdate" if self.updater.ready_to_apply() => {
                match self.prepare_storage_for_quit() {
                    Ok(()) if self.updater.apply(true) => self.window_action(WindowAction::Close),
                    Err(error) => self.updater.restart_blocked(error),
                    _ => {}
                }
            }
            _ => {}
        }
        self.ui_dirty = true;
        self.send_settings();
    }

    pub(super) fn on_arc_picked(&mut self, kind: Picker, path: Option<PathBuf>) {
        let Some(path) = path else {
            self.settings.password_target = None;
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
            Report::Data(Ok(data)) => self.start_arc_import(data),
            Report::Data(Err(error)) => self.settings.arc = error,
            Report::Passwords(result) => {
                let target = self.settings.password_target.take();
                self.settings.passwords = result
                    .and_then(|bytes| {
                        let text = std::str::from_utf8(&bytes).map_err(|_| "Choose a UTF-8 password CSV exported from Arc.")?;
                        let space = self.spaces.iter().find(|s| Some((s.id, s.profile)) == target)
                            .ok_or("The destination space changed or was deleted. No passwords were imported.")?;
                        self.agent.vault.vault().import_arc(text, now_secs(), space.profile)
                            .map(|summary| format!("{} · {summary}", space.name))
                    })
                    .unwrap_or_else(|error| error);
                self.agent_changed();
                self.library_changed("passwords");
            }
        }
        self.send_settings();
    }

    fn start_arc_import(&mut self, data: Import) {
        self.settings.busy = true;
        self.settings.arc = "Merging Arc data…".into();
        self.settings.work = Some(ArcWork {
            inputs: Arc::new(ImportedLibrary { bookmarks: data.bookmarks, history: data.history, archive: data.archive }),
            spaces: data.spaces.into_iter(),
            staging: None,
            warnings: data.warnings,
            counts: [0; 5],
            existing: 0,
            legacy: self.spaces.iter().filter_map(|space| {
                let source = space.arc_source.as_ref().filter(|source| source.starts_with("favorites:"))?;
                Some((source.clone(), space.id))
            }).collect(),
            repairs: Vec::new(),
        });
        self.start_arc_merge();
    }

    fn start_arc_merge(&mut self) {
        let Some(work) = &self.settings.work else { return };
        let inputs = work.inputs.clone();
        let base = self.library.clone();
        let task = thread::Builder::new().name("browser-arc-merge".into()).spawn(move || {
            let mut merged = base.clone();
            let counts = if inputs.bookmarks.is_empty() && inputs.history.is_empty() && inputs.archive.is_empty() {
                [0; 3]
            } else {
                merged.merge_import(inputs.bookmarks.clone(), inputs.history.clone(), inputs.archive.clone(), now_secs())
            };
            MERGES.lock().unwrap().push_back(Merge { base, merged, counts });
            platform::wake_any_thread();
        });
        if let Err(err) = task {
            self.settings.work = None;
            self.settings.busy = false;
            self.settings.arc = format!("Couldn’t merge Arc data. {err}");
            self.send_settings();
        }
    }

    pub(super) fn on_arc_merged(&mut self, mut merge: Merge) {
        let Some(work) = &mut self.settings.work else { return };
        // Navigation, archiving, or a bookmark action may have changed the live library.
        // Rebase the import on that newer version before replacing it.
        if !self.library.same_snapshot(&merge.base) {
            self.start_arc_merge();
            return;
        }
        merge.merged.dirty |= self.library.dirty;
        self.library = merge.merged;
        work.counts[2..].copy_from_slice(&merge.counts);
        self.library_changed("bookmarks");
        self.library_changed("history");
        self.queue_library();
        self.settings.arc = "Adding Arc spaces and tabs…".into();
        self.send_settings();
        self.host.set_timer(TIMER_ARC_IMPORT, 16);
    }

    /// Assemble each space in batches and publish it only once its tabs are ready. A
    /// partially assembled space cannot be mistaken for an already imported one on restart.
    pub(super) fn apply_arc_batch(&mut self) {
        let Some(mut work) = self.settings.work.take() else { return };
        for _ in 0..256 {
            if let Some(staging) = &mut work.staging {
                if let Some((page, pinned)) = staging.incoming.next() {
                    let id = next_tab_id();
                    let mut tab = Tab::new(id, page.url.clone(), page.title.clone(), page.favicon.clone(), true, staging.target);
                    tab.recorded_url = page.url.clone();
                    tab.pin = pinned.then_some(page);
                    staging.tabs.push(tab);
                    continue;
                }
                let Some(mut finished) = work.staging.take() else { unreachable!() };
                if let Some(mut space) = finished.new_space {
                    space.profile = Some(self.profiles.add_for_space(&space.name, &space.color));
                    space.active = finished.tabs.first().map(|t| t.id);
                    self.spaces.push(space);
                    work.counts[0] += 1;
                } else {
                    // Recheck live pins in case the user changed the target while tabs were staged.
                    let existing: HashSet<_> = self.tabs.iter().filter(|tab| tab.space == finished.target)
                        .filter_map(|tab| tab.pin.as_ref().map(|pin| pin.url.as_str())).collect();
                    finished.tabs.retain(|tab| !existing.contains(tab.url.as_str()));
                }
                let Some(profile) = self.spaces.iter().find(|space| space.id == finished.target).map(|space| space.profile) else { continue };
                for tab in &mut finished.tabs {
                    tab.profile = profile;
                }
                work.counts[1] += finished.tabs.len();
                self.tabs.append(&mut finished.tabs);
                self.ui_dirty = true;
                platform::wake();
                continue;
            }
            let Some(mut source) = work.spaces.next() else {
                self.finish_arc_import(work);
                return;
            };
            let existing = self.spaces.iter().find(|space| space.arc_source.as_deref() == Some(&source.source)).map(|space| space.id);
            let (target, new_space) = if let Some(target) = existing {
                work.existing += 1;
                source.tabs.clear();
                source.favorites.retain(|group| work.legacy.contains_key(&group.legacy_source));
                (target, None)
            } else {
                let mut space = self.new_space(source.name, source.color);
                space.arc_source = Some(source.source);
                (space.id, Some(space))
            };
            let incoming = if source.favorites.is_empty() {
                source.tabs
            } else {
                let mut pinned: HashSet<_> = source.tabs.iter().filter(|(_, pinned)| *pinned).map(|(page, _)| page.url.as_str()).collect();
                if existing.is_some() {
                    pinned.extend(self.tabs.iter().filter(|tab| tab.space == target)
                        .filter_map(|tab| tab.pin.as_ref().map(|pin| pin.url.as_str())));
                }
                let mut incoming: Vec<_> = source.favorites.iter().flat_map(|group| group.pages.iter())
                    .filter(|page| pinned.insert(&page.url)).cloned().map(|page| (page, true)).collect();
                incoming.append(&mut source.tabs);
                incoming
            };
            work.repairs.extend(source.favorites.into_iter().filter(|group| work.legacy.contains_key(&group.legacy_source)).map(|group| (target, group)));
            if new_space.is_some() || !incoming.is_empty() {
                work.staging = Some(StagingSpace { target, new_space, incoming: incoming.into_iter(), tabs: Vec::new() });
            }
        }
        self.settings.work = Some(work);
    }

    fn finish_arc_import(&mut self, work: ArcWork) {
        self.host.kill_timer(TIMER_ARC_IMPORT);
        self.settings.busy = false;
        self.repair_arc_favorites(&work);
        self.queue_session();
        let labels = [
            ("space", "spaces"),
            ("tab", "tabs"),
            ("bookmark", "bookmarks"),
            ("history entry", "history entries"),
            ("archived tab", "archived tabs"),
        ];
        let added: Vec<_> = work.counts.into_iter().zip(labels)
            .filter(|(n, _)| *n > 0)
            .map(|(n, (one, many))| format!("{n} {}", if n == 1 { one } else { many }))
            .collect();
        let mut summary = if added.is_empty() { "No new Arc data was added.".to_string() } else { format!("Imported {}.", added.join(", ")) };
        if work.existing > 0 {
            let noun = if work.existing == 1 { "space" } else { "spaces" };
            summary.push_str(&format!(" Kept {} previously imported {noun}.", work.existing));
        }
        for warning in work.warnings {
            summary.push(' ');
            summary.push_str(&warning);
        }
        self.settings.arc = summary;
        self.send_settings();
    }

    /// On reimport, retire the old Favorites space once its original pins are in their
    /// destinations. Keep tabs the user changed or opened, and any new tabs they added.
    fn repair_arc_favorites(&mut self, work: &ArcWork) {
        let mut copied: HashMap<SpaceId, HashSet<&str>> = HashMap::new();
        for (target, group) in &work.repairs {
            let pins: HashSet<_> = self.tabs.iter().filter(|tab| tab.space == *target)
                .filter_map(|tab| tab.pin.as_ref().map(|pin| pin.url.as_str())).collect();
            copied.entry(work.legacy[&group.legacy_source]).or_default()
                .extend(group.pages.iter().map(|page| page.url.as_str()).filter(|url| pins.contains(url)));
        }
        for (legacy, urls) in copied.into_iter().filter(|(_, urls)| !urls.is_empty()) {
            let Some(space) = self.spaces.iter().find(|space| space.id == legacy) else { continue };
            let active = space.active;
            self.tabs.retain(|tab| {
                tab.space != legacy || self.active == Some(tab.id) || tab.view.is_some() || tab.creating
                    || tab.group.is_some() || tab.color.is_some() || tab.profile != space.profile
                    || tab.pin.as_ref().is_none_or(|pin| pin.url != tab.url || !urls.contains(pin.url.as_str()))
            });
            let has_tabs = self.tabs.iter().any(|tab| tab.space == legacy);
            if !has_tabs && legacy != self.space && space.name.starts_with("Arc Favorites") && space.tab_groups.is_empty() {
                self.spaces.retain(|space| space.id != legacy);
            } else {
                let active = active.filter(|id| self.tab(*id).is_some());
                if let Some(space) = self.space_mut(legacy) {
                    space.arc_source = None;
                    space.active = active;
                }
            }
            self.ui_dirty = true;
        }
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
