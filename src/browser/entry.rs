//! Ways into the agent from a page (spec 22): the selection pill and its quick actions, Ask
//! about a selection (the pill, Ctrl+Shift+J), the page's context menu (Windows) and the
//! toolbar's page button. Each starts the same way as a mention: a `Context` attached to the
//! next message (`attach`), or for a quick action one tool-less request whose answer streams
//! into a card under the pill.
//!
//! `ui/page-entry.js` is installed in http(s) pages once they load (unless the pill is off
//! there). Everything it posts (`Event::PageEntry`) comes from the page's own world, so it's
//! untrusted: the page can post the same messages. A pill has a random token and only that
//! token's actions count; one quick action runs at a time, at most `MAX_RUNS` per pill. A page
//! faking them gets no more than a user clicking would: its own text sent to a quick action,
//! or a chip in the composer (nothing is sent without the user).

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use serde_json::{Value, json};

use super::{
    Browser, TabId,
    context::{self, Context},
    page_kind, post_from_worker,
};
use crate::platform::UI_ORIGIN;
use crate::agent::{
    oauth,
    quick::{self, Action},
    types::{Live, ProviderError, Stop},
    worker::{self, Job, WorkerEvent},
};

/// The page side, with `__ENTRY__` replaced by this run's random name.
const SCRIPT: &str = include_str!("../../ui/page-entry.js");
/// Quick action requests are numbered from here, apart from the agent's own runs.
pub const QUICK_RUN: u64 = 1 << 40;
/// Quick actions per pill (a page posting fake clicks can't run up a bill).
const MAX_RUNS: u32 = 8;
/// What a page may report as selected (the page script cuts there too).
const MAX_TEXT: usize = 20_000;

pub struct Entry {
    /// The name `ui/page-entry.js` installs itself under, random per run of the browser.
    id: String,
    pill: Option<Pill>,
    next_run: u64,
}

impl Default for Entry {
    fn default() -> Self {
        Entry { id: format!("_ae{}", oauth::random_token(12).replace('-', "_")), pill: None, next_run: QUICK_RUN }
    }
}

/// The selection pill on screen, and the quick action in its card.
struct Pill {
    tab: TabId,
    token: String,
    text: String,
    editable: bool,
    lang: String,
    url: String,
    title: String,
    runs: u32,
    quick: Option<Quick>,
}

struct Quick {
    run: u64,
    action: Action,
    /// The request's message (kept for Continue in chat).
    message: String,
    answer: String,
    done: bool,
    error: String,
    note: String,
    provider: crate::agent::types::Provider,
    cancel: Arc<AtomicBool>,
}

impl Pill {
    fn stop(&mut self) {
        if let Some(q) = &self.quick {
            q.cancel.store(true, Ordering::Relaxed);
        }
    }
}

/// A page from the web (not one of the browser's own, which Windows serves over https).
fn web_page(url: &str) -> bool {
    (url.starts_with("https://") || url.starts_with("http://")) && !url.starts_with(UI_ORIGIN)
}

/// One call into the page script: the whole file (so it's installed if it isn't yet), then
/// `window.<id>.<f>(<args>)`, its result as the script's value.
fn call(id: &str, f: &str, args: &Value) -> String {
    format!("{}\n;window.{id}.{f}({args})", SCRIPT.replace("__ENTRY__", id))
}

impl Browser {
    fn pill_allowed(&self, tab: TabId, url: &str) -> bool {
        let s = &self.agent.settings;
        web_page(url)
            && !self.agent.is_signin_tab(tab)
            && !self.agent.signin_url(url)
            && !s.pill_off
            && context::host_of(url).is_none_or(|h| !s.pill_sites.contains(&h))
            && !self.agent.grants.blocked(url)
    }

    /// A tab finished loading: install the page script (it reports selections).
    pub(super) fn install_page_entry(&mut self, tab: TabId) {
        let Some(t) = self.tab(tab) else { return };
        if !self.pill_allowed(tab, &t.url) {
            return;
        }
        if let Some(view) = &t.view {
            view.eval(&format!("{}\n;0", SCRIPT.replace("__ENTRY__", &self.agent.entry.id)));
        }
        if self.agent.entry.pill.as_ref().is_some_and(|p| p.tab == tab) {
            self.drop_pill();
        }
    }

    fn entry_eval(&self, tab: TabId, js: &str) {
        if let Some(view) = self.tab(tab).and_then(|t| t.view.as_ref()) {
            view.eval(js);
        }
    }

    /// A tab closed or unloaded.
    pub(super) fn entry_tab_gone(&mut self, tab: TabId) {
        if self.agent.entry.pill.as_ref().is_some_and(|p| p.tab == tab) {
            self.drop_pill();
        }
    }

    fn drop_pill(&mut self) {
        if let Some(mut p) = self.agent.entry.pill.take() {
            p.stop();
        }
    }

    /// `ui/page-entry.js` in a tab posted something (the platform strips "__agent_entry:").
    pub(super) fn on_page_entry(&mut self, tab: TabId, raw: &str) {
        let Ok(msg) = serde_json::from_str::<Value>(raw) else { return };
        let Some((url, title)) = self.tab(tab).map(|t| (t.url.clone(), t.title.clone())) else { return };
        match msg["t"].as_str().unwrap_or_default() {
            "sel" => {
                if self.agent.entry.pill.as_ref().is_some_and(|p| p.tab == tab) {
                    self.drop_pill();
                }
                let text = msg["text"].as_str().unwrap_or_default();
                let Some(seq) = msg["seq"].as_u64() else { return };
                // Only on the tab the user is in (a background page can post too).
                if text.trim().is_empty() || self.active != Some(tab) || !self.pill_allowed(tab, &url) {
                    return;
                }
                // A new selection anywhere replaces the pill.
                self.drop_pill();
                let token = oauth::random_token(16);
                let lang: String = msg["lang"].as_str().unwrap_or_default().chars().take(35).collect();
                let js = call(&self.agent.entry.id, "pill", &json!({ "token": token, "seq": seq }));
                self.agent.entry.pill = Some(Pill {
                    tab,
                    token,
                    text: text.chars().take(MAX_TEXT).collect(),
                    editable: msg["editable"].as_bool().unwrap_or(false),
                    lang,
                    url,
                    title,
                    runs: 0,
                    quick: None,
                });
                self.entry_eval(tab, &js);
            }
            "act" => {
                let token = msg["token"].as_str().unwrap_or_default();
                if !self.agent.entry.pill.as_ref().is_some_and(|p| p.tab == tab && !token.is_empty() && p.token == token) {
                    return;
                }
                self.pill_action(msg["act"].as_str().unwrap_or_default());
            }
            "closed" => {
                let token = msg["token"].as_str().unwrap_or_default();
                if self.agent.entry.pill.as_ref().is_some_and(|p| p.tab == tab && p.token == token) {
                    self.drop_pill();
                }
            }
            _ => {}
        }
    }

    fn pill_action(&mut self, act: &str) {
        let Some(p) = self.agent.entry.pill.as_ref() else { return };
        let (tab, url) = (p.tab, p.url.clone());
        let selection = Context::Selection { tab, text: p.text.clone(), near: None };
        match act {
            "ask" => {
                self.drop_pill();
                self.attach(selection);
                self.set_agent_open(true);
            }
            "continue" => {
                let mut p = self.agent.entry.pill.take().expect("checked above");
                p.stop();
                match p.quick.filter(|q| q.done && !q.answer.is_empty()) {
                    Some(q) => self.chat_from_quick(tab, selection, q.action.asked(), q.message, &q.answer, q.provider),
                    None => {
                        self.attach(selection);
                        self.set_agent_open(true);
                    }
                }
            }
            "replace" => self.drop_pill(),
            "siteOff" => {
                self.drop_pill();
                if let Some(host) = context::host_of(&url) {
                    self.agent.settings.pill_sites.insert(host);
                    self.agent.save_settings();
                }
            }
            "off" => {
                self.drop_pill();
                self.agent.settings.pill_off = true;
                self.agent.save_settings();
            }
            other => {
                if let Some(action) = Action::from_name(other) {
                    self.quick_start(action);
                }
            }
        }
    }

    fn quick_start(&mut self, action: Action) {
        let Some(p) = self.agent.entry.pill.as_ref() else { return };
        if action.rewrites() && !p.editable || p.runs >= MAX_RUNS || p.quick.as_ref().is_some_and(|q| !q.done) {
            return;
        }
        let previous = p.quick.as_ref().filter(|q| q.action.rewrites() && q.done).map(|q| q.answer.clone()).unwrap_or_default();
        if matches!(action, Action::Shorter | Action::Formal) && previous.is_empty() {
            return;
        }
        let message = quick::message(action, &p.lang, &p.url, &p.title, &p.text, &previous);
        let setup = self.quick_setup();
        self.agent.entry.next_run += 1;
        let run = self.agent.entry.next_run;
        let p = self.agent.entry.pill.as_mut().expect("checked above");
        p.runs += 1;
        let cancel = Arc::new(AtomicBool::new(false));
        let mut q = Quick {
            run,
            action,
            message: message.clone(),
            answer: String::new(),
            done: false,
            error: String::new(),
            note: String::new(),
            provider: crate::agent::types::Provider::Anthropic,
            cancel: cancel.clone(),
        };
        match setup {
            Err(why) => {
                q.done = true;
                q.error = why;
            }
            Ok((provider, model, auth, note)) => {
                q.provider = provider;
                q.note = note;
                let body = quick::body(provider, &model, &message).to_string();
                worker::spawn(Job { run, provider, model, body, auth, cancel }, post_from_worker);
            }
        }
        p.quick = Some(q);
        self.show_card();
    }

    /// Draws the card with the quick action as it is now.
    fn show_card(&self) {
        let Some(p) = &self.agent.entry.pill else { return };
        let Some(q) = &p.quick else { return };
        let args = json!({
            "token": p.token,
            "title": q.action.title(),
            "text": q.answer,
            "done": q.done,
            "error": q.error,
            "note": q.note,
            "rewrite": q.action.rewrites(),
        });
        let id = &self.agent.entry.id;
        self.entry_eval(p.tab, &format!("window.{id}&&window.{id}.card({args})"));
    }

    /// From the worker, for a run numbered from `QUICK_RUN`.
    pub(super) fn on_quick_worker(&mut self, ev: WorkerEvent) {
        let Some(q) = self.agent.entry.pill.as_mut().and_then(|p| p.quick.as_mut()) else { return };
        match ev {
            WorkerEvent::Live { run, live: Live::Text(t) } if run == q.run && !q.done => q.answer.push_str(&t),
            WorkerEvent::Turn { run, result } if run == q.run && !q.done => {
                q.done = true;
                match result {
                    Ok(turn) if matches!(turn.stop, Stop::Refusal(_)) => {
                        q.answer.clear();
                        q.error = "The model wouldn't answer this.".into();
                    }
                    Ok(turn) => {
                        if !turn.text.trim().is_empty() {
                            q.answer = turn.text;
                        }
                        q.answer = q.answer.trim().to_string();
                        if q.answer.is_empty() {
                            q.error = "No answer came back.".into();
                        }
                    }
                    Err(ProviderError::Cancelled) => return,
                    Err(e) => q.error = e.message(),
                }
            }
            _ => return,
        }
        self.show_card();
    }

    /// Ctrl+Shift+J: Ask about the selection without the pill (or about the page).
    pub(super) fn ask_selection(&mut self) {
        let Some(tab) = self.active else { return self.set_agent_open(true) };
        let url = self.tab(tab).map(|t| t.url.clone()).unwrap_or_default();
        match self.tab(tab).and_then(|t| t.view.clone()) {
            Some(view) if web_page(&url) && !self.agent.is_signin_tab(tab) => {
                view.eval_with_result(&call(&self.agent.entry.id, "current", &json!({})), tab, super::Event::PageSelection);
            }
            _ => self.ask_about_tab(tab),
        }
    }

    /// The selection Ctrl+Shift+J asked the page for.
    pub(super) fn on_page_selection(&mut self, tab: TabId, result: &str) {
        let v: Value = match serde_json::from_str::<Value>(result) {
            Ok(Value::String(s)) => serde_json::from_str(&s).unwrap_or(Value::Null),
            Ok(v) => v,
            Err(_) => Value::Null,
        };
        let text: String = v["text"].as_str().unwrap_or_default().chars().take(MAX_TEXT).collect();
        if self.tab(tab).is_none() {
            return;
        }
        if text.trim().is_empty() {
            return self.ask_about_tab(tab);
        }
        self.drop_pill();
        self.attach(Context::Selection { tab, text, near: None });
        self.activate(tab);
        self.set_agent_open(true);
    }

    /// The page's context menu: "Ask the agent about this" on what was under the pointer.
    /// `what` comes from the browser engine's own event (never from the page): {kind:
    /// "selection", text} | {kind: "link", url, text} | {kind: "image", src, alt} | {kind: "page"}.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub(super) fn on_context_ask(&mut self, tab: TabId, what: &Value) {
        let Some(url) = self.tab(tab).map(|t| t.url.clone()) else { return };
        if self.agent.is_signin_tab(tab) || !web_page(&url) {
            return;
        }
        let s = |k: &str| what[k].as_str().unwrap_or_default().to_string();
        let c = match what["kind"].as_str().unwrap_or_default() {
            "selection" if !s("text").trim().is_empty() => Some(Context::Selection { tab, text: s("text").chars().take(MAX_TEXT).collect(), near: None }),
            "link" if web_page(&s("url")) => Some(Context::Link { tab, url: s("url"), text: s("text") }),
            "image" if !s("src").is_empty() && !s("src").starts_with("data:") => Some(Context::Image { tab, src: s("src"), alt: s("alt") }),
            "image" => Some(Context::Image { tab, src: "(an embedded image)".into(), alt: s("alt") }),
            _ => None,
        };
        match c {
            Some(c) => {
                self.drop_pill();
                self.attach(c);
                self.activate(tab);
                self.set_agent_open(true);
            }
            None => self.ask_about_tab(tab),
        }
    }

    /// What the toolbar's page button shows for a tab: `{label}`, or null for no button.
    pub(super) fn page_button(&self, tab: TabId) -> Value {
        let Some(t) = self.tab(tab) else { return Value::Null };
        if self.agent.is_signin_tab(tab) || self.agent.grants.blocked(&t.url) {
            return Value::Null;
        }
        page_kind::page_kind(&t.url, &t.title).map_or(Value::Null, |i| json!({ "label": i.label }))
    }

    /// The page button: the item (or the page) as context, with its suggested prompts.
    pub(super) fn open_page_item(&mut self, tab: TabId) {
        let Some(t) = self.tab(tab) else { return };
        let Some(item) = page_kind::page_kind(&t.url, &t.title) else { return };
        if self.agent.is_signin_tab(tab) || self.agent.grants.blocked(&t.url) {
            return;
        }
        match item.kind {
            Some(kind) => self.attach(Context::Item { tab, kind: kind.to_string(), title: item.title, ref_: None }),
            None => self.activate(tab),
        }
        self.suggest(item.prompts.iter().map(|s| s.to_string()).collect());
        self.set_agent_open(true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calls_install_the_script_under_its_name() {
        let js = call("_ae1", "pill", &json!({ "token": "t", "seq": 2 }));
        assert!(!js.contains("__ENTRY__"));
        assert!(js.ends_with(";window._ae1.pill({\"seq\":2,\"token\":\"t\"})") || js.ends_with(";window._ae1.pill({\"token\":\"t\",\"seq\":2})"));
        assert!(SCRIPT.contains("__ENTRY__") && SCRIPT.contains("\"__agent_entry:\""));
        assert_eq!(super::super::ENTRY_MESSAGE, "__agent_entry:");
    }

    #[test]
    fn web_pages_only() {
        assert!(web_page("https://a.example/") && web_page("http://a.example/"));
        assert!(!web_page("browser://ui/newtab.html") && !web_page("file:///C:/a.html") && !web_page("about:blank"));
        assert!(!web_page(&format!("{UI_ORIGIN}newtab.html")));
    }

    #[test]
    fn quick_runs_are_numbered_apart() {
        let e = Entry::default();
        assert!(e.next_run >= QUICK_RUN);
        assert!(e.id.starts_with("_ae") && e.id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));
        assert_ne!(Entry::default().id, e.id);
    }
}
