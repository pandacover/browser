//! The agent's files in the browser: save_file, list_files and read_file (on `agent::files`),
//! upload_file (a page call: the page's file input gets files from the places the agent may
//! use), the downloads the agent causes, and the panel's outputs and shared folders.
//!
//! Uploading on Windows goes through the DevTools protocol: the input's node (a remote object
//! from `Runtime.evaluate`), then `DOM.setFileInputFiles` with the files' paths, so the page
//! gets them as if the user had picked them. Elsewhere, and if that fails, the page script
//! builds the files from their bytes (`setFiles` in `ui/agent-page.js`).

use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

use base64::Engine;
use serde_json::{Value, json};

use super::{Browser, Download, TabId, WindowAction, tools::{Act, Done, Op, Outcome, Stage, TICK_MS, UploadStep}};
use crate::{
    agent::{
        self,
        files::{self, ChatFile, Content, DownloadRec, DownloadState, Places},
        policy::{self, Approval, Decision},
        types::{ToolCall, ToolOutput},
        RowKind, StepState,
    },
    platform,
};

/// wait_for_download's default and longest wait.
const DOWNLOAD_WAIT: u64 = 30_000;
const DOWNLOAD_WAIT_MAX: u64 = 60_000;

/// Ids for the chats' files (the panel opens them by id).
static NEXT_FILE: AtomicU64 = AtomicU64::new(1);

fn next_file_id() -> u64 {
    NEXT_FILE.fetch_add(1, Ordering::Relaxed)
}

/// The user's Downloads folder (`BROWSER_DOWNLOADS` overrides it, for tests).
pub(super) fn downloads_dir() -> PathBuf {
    match std::env::var_os("BROWSER_DOWNLOADS").filter(|v| !v.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => platform::downloads_dir(),
    }
}

fn file_name_of(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The names of the files in a list of paths ("Docs/cv.pdf" → "cv.pdf").
fn names_of(files: &[PathBuf]) -> Vec<String> {
    files.iter().map(|p| file_name_of(p)).collect()
}

/// "cv.pdf", "cv.pdf and photo.jpg", "3 files".
fn names_line(names: &[String]) -> String {
    match names {
        [] => "nothing".into(),
        [one] => policy::short(one, 60),
        [a, b] => format!("{} and {}", policy::short(a, 40), policy::short(b, 40)),
        many => format!("{} files", many.len()),
    }
}

impl Browser {
    /// The places the agent may use now.
    pub(super) fn places(&self) -> Places {
        let caused = self.agent.t.chat.files.iter().filter(|f| f.download.is_some() && f.ready()).map(|f| f.path.clone()).collect();
        Places { downloads: downloads_dir(), shared: self.agent.settings.shared_folders.iter().map(PathBuf::from).collect(), caused }
    }

    // ------------------------------------------------------------ save, list, read

    pub(super) fn file_tool(&mut self, name: &str, input: &Value) -> Outcome {
        let places = self.places();
        let s = |k: &str| input[k].as_str().unwrap_or_default().to_string();
        match name {
            "save_file" => {
                let rows: Option<Vec<Vec<String>>> = input["rows"].as_array().map(|rows| {
                    rows.iter().map(|r| r.as_array().into_iter().flatten().map(|c| c.as_str().unwrap_or_default().to_string()).collect()).collect()
                });
                match files::save(&places, &s("name"), &s("format"), input["content"].as_str(), rows.as_deref()) {
                    Ok(saved) => {
                        let id = self.add_chat_file(saved.path.clone(), saved.name.clone(), saved.bytes, None);
                        let output = json!({ "path": saved.shown, "bytes": saved.bytes }).to_string();
                        Outcome::Ok(Done {
                            output: ToolOutput::Text(format!("Saved. {output} The user sees it in the panel; it's in their Downloads folder.")),
                            text: Some(format!("Saved {}", saved.name)),
                            detail: files::size(saved.bytes),
                            undo: Some(super::tools::Undo::Unsave(id)),
                        })
                    }
                    Err(e) => Outcome::Failed(e),
                }
            }
            "list_files" => match files::list(&places, &s("place")) {
                Ok((entries, total)) => {
                    let place = s("place");
                    let mut body = if entries.is_empty() {
                        "Nothing here yet.".to_string()
                    } else {
                        entries
                            .iter()
                            .map(|e| {
                                if e.dir {
                                    format!("- {}/ (folder)", e.name)
                                } else {
                                    format!("- {} | {} | {}", e.name, files::size(e.bytes), files::date(e.modified))
                                }
                            })
                            .collect::<Vec<_>>()
                            .join("\n")
                    };
                    if total > entries.len() {
                        body.push_str(&format!("\n[{total} in all; the newest {} are shown.]", entries.len()));
                    }
                    let how = "Paths for read_file and upload_file: the place's name, then the file's (like Agent/x.csv, Downloads/x.pdf, Docs/x.pdf).";
                    ok_text(format!("{how}\n{}", agent::page_block(&format!("file:{place}"), &format!("Files in {place}"), &body)))
                }
                Err(e) => Outcome::Failed(e),
            },
            _ => match files::read(&places, &s("path")) {
                Ok(f) => {
                    let body = match &f.content {
                        Content::Text { text, truncated } => {
                            let mut t = text.clone();
                            if *truncated {
                                t.push_str(&format!("\n[Cut off here: only the first {} characters are shown.]", files::READ_CHARS));
                            }
                            t
                        }
                        Content::Pdf => format!("A PDF, {}. Its text can't be read here yet; it can still be uploaded.", files::size(f.bytes)),
                        Content::Binary => format!("Binary, {}: not text. It can still be uploaded.", files::size(f.bytes)),
                    };
                    let mut out = agent::page_block(&format!("file:{}", f.shown), &f.name, &body);
                    out.insert_str(0, &format!("{} ({}):\n", f.shown, files::size(f.bytes)));
                    Outcome::Ok(Done { output: ToolOutput::Text(out), text: Some(format!("Read {}", f.name)), detail: String::new(), undo: None })
                }
                Err(e) => Outcome::Failed(e),
            },
        }
    }

    /// A file in this chat (shown in the outputs strip), with its chip under the steps.
    pub(super) fn add_chat_file(&mut self, path: PathBuf, name: String, bytes: u64, download: Option<DownloadRec>) -> u64 {
        let id = next_file_id();
        let shown = files::shown(&self.places(), &path);
        self.agent.t.chat.files.push(ChatFile { id, path, name: name.clone(), shown: shown.clone(), bytes, download });
        self.agent.add_row(RowKind::File { file: id }, name, shown);
        self.agent_changed();
        id
    }

    /// Undo for save_file: the file goes, if it's still the one saved.
    pub(super) fn unsave(&mut self, id: u64) {
        let Some(i) = self.agent.t.chat.files.iter().position(|f| f.id == id && f.download.is_none()) else { return };
        let f = self.agent.t.chat.files.remove(i);
        if std::fs::metadata(&f.path).is_ok_and(|m| m.len() == f.bytes) {
            let _ = std::fs::remove_file(&f.path);
        }
        self.agent.t.chat.rows.retain(|r| r.kind != RowKind::File { file: id });
        self.agent_changed();
    }

    // ------------------------------------------------------------ upload

    /// upload_file: the paths must be files the agent may use; then it's a page call.
    pub(super) fn begin_upload(&mut self, call: ToolCall, row: u64, input: &Value, approved: Option<Approval>) -> bool {
        let given: Vec<&str> = input["paths"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        let fail = |b: &mut Browser, call: ToolCall, m: String| {
            b.finish_call(&call.id, row, Outcome::Failed(m));
            false
        };
        if given.is_empty() {
            return fail(self, call, "Give the files to attach, as list_files shows them (like Docs/cv.pdf).".into());
        }
        if given.len() > files::UPLOAD_MAX {
            return fail(self, call, format!("At most {} files at once.", files::UPLOAD_MAX));
        }
        let places = self.places();
        let mut found: Vec<PathBuf> = Vec::new();
        for g in given {
            match files::resolve(&places, g) {
                Ok(p) if !found.contains(&p) => found.push(p),
                Ok(_) => {}
                Err(e) => return fail(self, call, e),
            }
        }
        self.begin_page(call, row, input, Act::Upload { input: input.clone(), files: found, approved })
    }

    /// `fileTarget` described the input: check the files fit it, pass the rules, then attach.
    pub(super) fn upload_located(&mut self, files: Vec<PathBuf>, approved: Option<Approval>, target: Value) -> bool {
        let Some(op) = &self.agent.t.op else { return false };
        let tab = op.tab;
        let names = names_of(&files);
        let label = policy::short(target["name"].as_str().unwrap_or_default(), 60);
        if names.len() > 1 && target["multiple"] != true {
            return self.op_fail("That file input takes one file. Attach one, or find an input that takes several.");
        }
        let accept = target["accept"].as_str().unwrap_or_default();
        if let Some(bad) = names.iter().find(|n| !files::accepts(accept, n)) {
            return self.op_fail(&format!("{bad} isn't a kind of file this input takes (it takes {accept})."));
        }
        let url = self.tab(tab).map(|t| t.url.clone()).unwrap_or_default();
        let origin = policy::origin_of(&url);
        let decision = match policy::check_upload(&origin, &names, &self.agent.grants, self.agent.is_signin_tab(tab)) {
            Decision::Ask(a) if approved.as_ref() == Some(&a) => Decision::Run,
            d => d,
        };
        match decision {
            Decision::Run => {}
            Decision::Deny(m) => return self.op_fail(&m),
            Decision::Ask(a) => {
                let op = self.agent.t.op.take().expect("checked above");
                return self.agent_ask(op.call, op.row, a, Some(tab));
            }
        }
        let what = if label.is_empty() { "the file input".to_string() } else { format!("“{label}”") };
        self.agent.set_row_text(self.agent.t.op.as_ref().map_or(0, |o| o.row), format!("Attaching {} to {what}", names_line(&names)));
        let Some(view) = self.tab(tab).and_then(|t| t.view.clone()) else { return self.op_fail("The tab isn't loaded.") };
        if let (Some(x), Some(y)) = (target["x"].as_f64(), target["y"].as_f64()) {
            view.eval(&self.page_call("pointer", &json!({ "x": x, "y": y, "click": false })));
        }
        let mut target = target;
        target["files"] = json!(files.iter().map(|p| files::plain(p).display().to_string()).collect::<Vec<_>>());
        target["names"] = json!(names);
        // The input itself, as a remote object (Windows); macOS has no DevTools protocol.
        let expr = format!("{}\n;window.{}.fileInputNode({}, {})", self.page_script(), self.agent.script_id, target["ref"], target["dispatch"]);
        let params = json!({ "expression": expr, "objectGroup": "agent-upload", "returnByValue": false, "silent": true });
        let req = self.agent.next_request();
        if view.cdp("Runtime.evaluate", &params.to_string(), req) {
            self.op_wait(req, Stage::Upload(UploadStep::Node, target))
        } else {
            self.upload_by_script(target)
        }
    }

    /// The page script's own text, named for this run.
    fn page_script(&self) -> String {
        self.page_call("fileState", &json!({})).split("\n;JSON.stringify(").next().unwrap_or_default().to_string()
    }

    /// A step of the upload came back.
    pub(super) fn upload_result(&mut self, step: UploadStep, target: Value, result: Result<String, String>) -> bool {
        let raw = match result {
            Ok(s) => s,
            // The protocol route failed: the page script may still manage.
            Err(_) if step != UploadStep::Script => return self.upload_by_script(target),
            Err(e) => return self.op_fail(&format!("The page couldn't run that: {e}")),
        };
        let value: Value = match serde_json::from_str::<Value>(&raw).unwrap_or(Value::Null) {
            Value::String(inner) => serde_json::from_str(&inner).unwrap_or(Value::Null),
            v => v,
        };
        let view = self.agent.t.op.as_ref().and_then(|op| self.tab(op.tab)).and_then(|t| t.view.clone());
        match step {
            UploadStep::Node => {
                let Some(object) = value["result"]["objectId"].as_str().filter(|_| value["result"]["subtype"] == "node") else {
                    return self.upload_by_script(target);
                };
                let mut target = target;
                target["object"] = json!(object);
                let args = json!({ "dispatch": target["dispatch"] });
                self.op_script("verifyDispatch", args, Stage::Upload(UploadStep::Target, target))
            }
            UploadStep::Target => {
                let Some(view) = view else { return self.op_fail("The tab isn't loaded.") };
                if value["ok"] != true {
                    view.cdp("Runtime.releaseObjectGroup", &json!({ "objectGroup": "agent-upload" }).to_string(), 0);
                    return self.op_fail(&super::tools::page_error(&value));
                }
                let params = json!({ "files": target["files"], "objectId": target["object"] });
                let req = self.agent.next_request();
                view.cdp("DOM.setFileInputFiles", &params.to_string(), req);
                self.op_wait(req, Stage::Upload(UploadStep::Set, target))
            }
            UploadStep::Set => {
                if let Some(v) = &view {
                    v.cdp("Runtime.releaseObjectGroup", &json!({ "objectGroup": "agent-upload" }).to_string(), 0);
                }
                let args = json!({ "ref": target["ref"] });
                self.op_script("fileState", args, Stage::Upload(UploadStep::Verify, target))
            }
            UploadStep::Verify => {
                let want: Vec<&str> = target["names"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
                let has: Vec<&str> = value["names"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
                if value["ok"] == true && want.iter().all(|n| has.contains(n)) {
                    self.upload_done(&target, &value)
                } else {
                    self.upload_by_script(target)
                }
            }
            UploadStep::Script => {
                if value["ok"] == true {
                    return self.upload_done(&target, &value);
                }
                let err = value["error"].as_str().unwrap_or("The page script couldn't run on this page.");
                if err.starts_with("This page doesn't let files be attached") {
                    let names: Vec<String> = target["names"].as_array().into_iter().flatten().filter_map(|n| n.as_str().map(str::to_string)).collect();
                    self.op_fail(&format!("Uploading isn't available on this page. Ask the user to attach {} themselves.", names_line(&names)))
                } else {
                    self.op_fail(err)
                }
            }
        }
    }

    /// Without the DevTools protocol: the files' bytes go to the page script.
    fn upload_by_script(&mut self, target: Value) -> bool {
        let paths: Vec<PathBuf> = target["files"].as_array().into_iter().flatten().filter_map(Value::as_str).map(PathBuf::from).collect();
        let names: Vec<String> = target["names"].as_array().into_iter().flatten().filter_map(|n| n.as_str().map(str::to_string)).collect();
        let total: u64 = paths.iter().map(|p| std::fs::metadata(p).map_or(0, |m| m.len())).sum();
        if total > files::SCRIPT_UPLOAD_MAX {
            return self.op_fail(&format!(
                "Uploading files this big ({}) isn't available here. Ask the user to attach {} themselves.",
                files::size(total),
                names_line(&names)
            ));
        }
        let mut list = Vec::new();
        for (path, name) in paths.iter().zip(&names) {
            match std::fs::read(path) {
                Ok(bytes) => list.push(json!({ "name": name, "type": files::mime(name), "data": base64::engine::general_purpose::STANDARD.encode(bytes) })),
                Err(e) => return self.op_fail(&format!("Couldn't read {name}: {e}")),
            }
        }
        let args = json!({ "ref": target["ref"], "dispatch": target["dispatch"], "files": list });
        self.op_script("setFiles", args, Stage::Upload(UploadStep::Script, target))
    }

    fn upload_done(&mut self, target: &Value, value: &Value) -> bool {
        let names: Vec<String> = target["names"].as_array().into_iter().flatten().filter_map(|n| n.as_str().map(str::to_string)).collect();
        let label = policy::short(target["name"].as_str().unwrap_or_default(), 60);
        let what = if label.is_empty() { "the file input".to_string() } else { format!("“{label}”") };
        let text = format!("Attached {} to {what}", names_line(&names));
        if let Some(row) = self.agent.t.op.as_ref().map(|o| o.row) {
            self.agent.done_text_set(row, text.clone());
        }
        let out = json!({ "ok": true, "names": value["names"] });
        self.op_done(ToolOutput::Text(format!("{text}. {out} The page has them now; submit the form when it's ready.")), None)
    }

    // ------------------------------------------------------------ downloads

    /// wait_for_download: wait for a download in the agent's tab to end.
    pub(super) fn begin_download_wait(&mut self, call: ToolCall, row: u64, input: &Value) -> bool {
        let tab = match self.default_tab() {
            Some(t) => t,
            None => {
                self.finish_call(&call.id, row, Outcome::Failed("There's no tab to wait in.".into()));
                return false;
            }
        };
        let ms = input["ms"].as_u64().unwrap_or(DOWNLOAD_WAIT).min(DOWNLOAD_WAIT_MAX);
        let deadline = Instant::now() + Duration::from_millis(ms);
        self.agent.t.op = Some(Op { call, row, tab, act: Act::Download, stage: Stage::Download, req: 0, deadline, text: None, undo: None, effect_dispatched: false });
        self.host.set_timer(super::TIMER_AGENT, TICK_MS);
        self.agent_changed();
        self.download_tick()
    }

    /// The newest download in the tab the model hasn't been told about, if any.
    fn newest_download(&self, tab: TabId) -> Option<&ChatFile> {
        self.agent.t.chat.files.iter().rev().find(|f| f.download.as_ref().is_some_and(|d| d.tab == tab && !d.reported))
    }

    /// wait_for_download, again: done once a download in its tab ended.
    pub(super) fn download_tick(&mut self) -> bool {
        let Some(op) = &self.agent.t.op else { return false };
        let (tab, deadline) = (op.tab, op.deadline);
        let found = self.newest_download(tab).map(|f| (f.id, f.shown.clone(), f.name.clone(), f.bytes, f.download.clone().expect("a download")));
        match found {
            Some((id, shown, name, bytes, d)) if d.state != DownloadState::InProgress => {
                if let Some(f) = self.agent.t.chat.files.iter_mut().find(|f| f.id == id) {
                    if let Some(d) = f.download.as_mut() {
                        d.reported = true;
                    }
                }
                match d.state {
                    DownloadState::Interrupted(why) => self.op_fail(&format!("The download of {name} failed ({why}).")),
                    _ => {
                        let out = json!({ "path": shown, "name": name, "bytes": bytes, "state": DownloadState::Completed.name() });
                        if let Some(row) = self.agent.t.op.as_ref().map(|o| o.row) {
                            self.agent.done_text_set(row, format!("Saved to {shown}"));
                        }
                        self.op_done(ToolOutput::Text(format!("Downloaded. {out} It can be read with read_file or attached with upload_file.")), None)
                    }
                }
            }
            _ if Instant::now() < deadline => true,
            Some((_, _, name, bytes, _)) => {
                self.op_fail(&format!("{name} is still downloading ({} so far). Call wait_for_download again to keep waiting.", files::size(bytes)))
            }
            None => self.op_fail(&format!(
                "No download started in tab {tab}. Downloads start from a click on a download link or button; some sites open the file in the tab instead."
            )),
        }
    }

    /// A download in a tab started or ended. Only those in the tab the agent works in while
    /// it works are the agent's; the user's own aren't looked at.
    pub(super) fn on_download(&mut self, d: Download) {
        // The task whose chat has it, or the busy one working in its tab.
        let ours = |t: &super::agent_run::Task| t.chat.files.iter().any(|f| f.download.as_ref().is_some_and(|r| r.id == d.id));
        let task = self.agent.tasks_iter().find(|t| ours(t)).or_else(|| self.agent.working_in(d.tab)).map(|t| t.id);
        match task {
            Some(id) if id != self.agent.t.id => {
                self.with_task(id, |b| b.on_download(d));
                return;
            }
            Some(_) => {}
            None => return,
        }
        let name = file_name_of(&d.path);
        let known = self.agent.t.chat.files.iter().position(|f| f.download.as_ref().is_some_and(|r| r.id == d.id));
        let Some(i) = known else {
            if !self.agent.busy() || self.agent.t.tab != Some(d.tab) {
                return;
            }
            // A wait_for_download running in this tab shows it on its own row.
            let waiting = self.agent.t.op.as_ref().filter(|o| matches!(o.stage, Stage::Download) && o.tab == d.tab).map(|o| o.row);
            let row = match waiting {
                Some(row) => {
                    self.agent.set_row_text(row, format!("Downloading {name}…"));
                    row
                }
                None => self.agent.add_row(RowKind::Step { state: StepState::Running, undo: false }, format!("Downloading {name}…"), ""),
            };
            let rec = DownloadRec { id: d.id, tab: d.tab, state: DownloadState::InProgress, row, reported: false };
            let file = ChatFile { id: next_file_id(), path: d.path.clone(), name, shown: String::new(), bytes: d.bytes, download: Some(rec) };
            self.agent.t.chat.files.push(file);
            if d.state != DownloadState::InProgress {
                self.on_download(d);
            }
            self.agent.kick.insert(self.agent.t.id);
            self.agent_changed();
            return;
        };
        let f = &mut self.agent.t.chat.files[i];
        let Some(rec) = f.download.as_mut() else { return };
        if rec.state != DownloadState::InProgress {
            return;
        }
        if !d.path.as_os_str().is_empty() {
            f.path = d.path.clone();
            f.name = file_name_of(&d.path);
        }
        f.bytes = d.bytes.max(std::fs::metadata(&f.path).map_or(0, |m| m.len()));
        rec.state = d.state.clone();
        let (row, id, path, fname) = (rec.row, f.id, f.path.clone(), f.name.clone());
        let waiting = self.agent.t.op.as_ref().is_some_and(|o| o.row == row);
        match &d.state {
            DownloadState::InProgress => {}
            DownloadState::Completed => {
                let shown = files::shown(&self.places(), &path);
                self.agent.t.chat.files[i].shown = shown.clone();
                if !waiting {
                    if let Some(r) = self.agent.row_mut(row) {
                        r.kind = RowKind::Step { state: StepState::Done, undo: false };
                        r.text = format!("Saved to {shown}");
                    }
                }
                self.agent.add_row(RowKind::File { file: id }, fname, shown);
            }
            DownloadState::Interrupted(why) => {
                if !waiting {
                    if let Some(r) = self.agent.row_mut(row) {
                        r.kind = RowKind::Step { state: StepState::Failed, undo: false };
                        r.text = format!("Couldn't download {fname}");
                        r.detail = why.clone();
                    }
                }
            }
        }
        self.agent.kick.insert(self.agent.t.id);
        self.agent_changed();
    }

    // ------------------------------------------------------------ the panel

    /// The chat's files and the shared folders, for the panel.
    pub(super) fn files_json(&self) -> (Value, Value) {
        let files: Vec<Value> = self
            .agent
            .t
            .chat
            .files
            .iter()
            .filter(|f| f.ready())
            .map(|f| {
                json!({
                    "id": f.id,
                    "name": f.name,
                    "path": f.shown,
                    "kind": if f.download.is_some() { "download" } else { "output" },
                    "open": files::opens_safely(&f.name),
                })
            })
            .collect();
        let names = files::shared_names(&self.agent.settings.shared_folders.iter().map(PathBuf::from).collect::<Vec<_>>());
        let folders: Vec<Value> = self.agent.settings.shared_folders.iter().zip(names).map(|(p, n)| json!({ "name": n, "path": p })).collect();
        (json!(files), json!(folders))
    }

    /// The panel asked to open a file, or show it in its folder.
    pub(super) fn open_file(&mut self, id: u64, reveal: bool) {
        let Some(f) = self.agent.t.chat.files.iter().find(|f| f.id == id && f.ready()) else { return };
        if !f.path.is_file() {
            return;
        }
        let path = files::plain(&f.path);
        if reveal {
            self.window_action(WindowAction::RevealFile(path));
        } else if files::opens_safely(&f.name) {
            self.window_action(WindowAction::OpenFile(path));
        }
    }

    pub(super) fn add_shared_folder(&mut self) {
        self.window_action(WindowAction::PickFolder);
    }

    pub(super) fn on_folder_picked(&mut self, path: Option<PathBuf>) {
        let Some(path) = path else { return };
        let Ok(real) = std::fs::canonicalize(&path) else { return };
        if !real.is_dir() {
            return;
        }
        let text = files::plain(&real).display().to_string();
        let have = &mut self.agent.settings.shared_folders;
        if !have.iter().any(|p| std::fs::canonicalize(p).ok().as_ref() == Some(&real)) {
            have.push(text);
            self.agent.save_settings();
        }
        self.agent_changed();
    }

    pub(super) fn remove_shared_folder(&mut self, path: &str) {
        let before = self.agent.settings.shared_folders.len();
        self.agent.settings.shared_folders.retain(|p| p != path);
        if self.agent.settings.shared_folders.len() != before {
            self.agent.save_settings();
            self.agent_changed();
        }
    }
}

fn ok_text(text: String) -> Outcome {
    Outcome::Ok(Done { output: ToolOutput::Text(text), text: None, detail: String::new(), undo: None })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_read_well() {
        assert_eq!(names_line(&["cv.pdf".into()]), "cv.pdf");
        assert_eq!(names_line(&["a.png".into(), "b.png".into()]), "a.png and b.png");
        assert_eq!(names_line(&["a".into(), "b".into(), "c".into()]), "3 files");
        assert_eq!(names_of(&[PathBuf::from("x").join("Docs").join("cv.pdf")]), ["cv.pdf"]);
    }
}
