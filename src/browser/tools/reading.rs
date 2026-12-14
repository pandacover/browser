//! Faster read_page without a separate network client. Research still navigates an
//! approved URL in its own profile. The engine keeps redirects, TLS, cookies, HTTP
//! cache and connection reuse, but can omit expensive resources on that first GET.
//! A sparse application shell gets one ordinary navigation and the usual snapshot.

use super::{Act, Browser, Decision, Instant, LOAD_TIMEOUT, NEW_TAB_URL, Op, Stage, TabId, UI_ORIGIN, page_value, policy};
use crate::agent::fanout::Role;

const PROBE: &str = include_str!("../../../ui/agent-ready.js");

pub(super) fn first_read(op: &Op) -> bool {
    matches!(op.act, Act::Read) && op.call.input.as_ref().is_ok_and(|i| i["from"].is_null() && i["within"].is_null())
}

fn candidate(url: &str) -> bool {
    let Some(u) = policy::parse_url(url) else { return false };
    u.scheme == "https" && !u.userinfo && !url.starts_with(UI_ORIGIN)
        && !url.contains(['\\', '#']) && !url.chars().any(char::is_control)
        && u.host.contains('.') && !u.host.ends_with(".local") && !u.host.ends_with(".localhost")
        && !u.host.ends_with(".internal") && u.host.parse::<std::net::IpAddr>().is_err()
}

// Never reissue an arbitrary destination supplied by a redirect or by page JS.
// Allow only the engine's addition of "/" to a bare origin.
fn same_document(original: &str, current: &str) -> bool {
    original == current || (current.strip_suffix('/') == Some(original)
        && policy::parse_url(original).is_some_and(|u| u.rest.is_empty()))
}

impl Browser {
    /// Only the read-only workers of an approved research plan get resource filters.
    /// This runs before setup_tab navigates a new view, or before an explicit navigate.
    pub(super) fn prepare_research_load(&mut self, id: TabId, url: &str) {
        let Some(t) = self.tab(id) else { return };
        let enable = t.owner == Some(self.agent.t.id) && self.agent.role() == Role::Reader && candidate(url);
        if !enable && t.light_url.is_none() {
            return;
        }
        if let Some(t) = self.tab_mut(id) {
            t.light_url = enable.then(|| url.to_owned());
            t.light_retry = false;
        }
        self.apply_tab_performance(id);
    }

    pub(in crate::browser) fn lightweight_research_tab(&self, id: TabId) -> bool {
        self.tab(id).is_some_and(|t| t.owner.is_some() && t.light_url.is_some() && !t.light_retry)
    }

    /// A fresh top-level read can get a head start. Cursor continuations, scoped
    /// reads and interactions always keep the normal load barrier.
    pub(super) fn probe_first_read(&mut self, id: TabId) -> bool {
        let Some(tab) = self.tab(id).filter(|t| t.document_ready) else { return true };
        if !self.agent.t.op.as_ref().is_some_and(first_read) || !self.performance_policy(id).progressive_reads {
            return true;
        }
        let url = tab.url.clone();
        if url.starts_with(UI_ORIGIN) || !url.starts_with("http://") && !url.starts_with("https://")
            || !matches!(policy::check_read(&policy::origin_of(&url), &self.agent.grants), Decision::Run)
        {
            return true;
        }
        let Some(view) = tab.view.clone() else { return true };
        let req = self.agent.next_request();
        if let Some(op) = self.agent.t.op.as_mut() {
            op.req = req;
            op.stage = Stage::Probe { url };
        }
        view.eval_request(PROBE, req);
        true
    }

    pub(super) fn probe_result(&mut self, id: TabId, url: &str, result: Result<String, String>) -> bool {
        let Some(op) = self.agent.t.op.as_mut() else { return false };
        op.stage = Stage::Load;
        let Some(tab) = self.tab_mut(id) else { return self.op_fail("The tab was closed.") };
        if !tab.loading {
            return self.start_act();
        }
        let status = result.ok().and_then(|raw| page_value(&raw).as_u64());
        // At WebKit commit the parser can still be running. Try again on
        // the existing agent tick. Once parsed, only inspect the body once.
        if status == Some(0) {
            return true;
        }
        tab.document_ready = false;
        if status == Some(2) && tab.url == url && self.performance_policy(id).progressive_reads {
            return self.start_act();
        }
        true
    }

    pub(super) fn retry_research_document(&mut self, id: TabId) -> bool {
        if !self.agent.t.op.as_ref().is_some_and(first_read) || self.agent.role() != Role::Reader
            || !self.performance_policy(id).lightweight_fetch
        {
            return false;
        }
        let Some(t) = self.tab(id).filter(|t| t.owner == Some(self.agent.t.id) && !t.light_retry) else { return false };
        let Some(url) = t.light_url.clone().filter(|url| same_document(url, &t.url)) else { return false };
        // Check the live view as well as cached state before reissuing the original GET.
        let Some(view) = t.view.clone() else { return false };
        if !view.state().url.is_some_and(|u| same_document(&url, &u))
            || !matches!(policy::check_navigate(&url, &self.agent.grants, UI_ORIGIN, NEW_TAB_URL), Decision::Run)
            || !matches!(policy::check_read(&policy::origin_of(&url), &self.agent.grants), Decision::Run)
        {
            return false;
        }
        if let Some(t) = self.tab_mut(id) {
            t.light_retry = true;
        }
        self.apply_tab_performance(id);
        if view.navigate(&url).is_err() {
            return false;
        }
        if let Some(t) = self.tab_mut(id) {
            t.loading = true;
            t.document_ready = false;
        }
        if let Some(op) = self.agent.t.op.as_mut() {
            op.stage = Stage::Load;
            op.deadline = Instant::now() + LOAD_TIMEOUT;
        }
        self.ui_dirty = true;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lightweight_candidates_are_web_documents() {
        for url in ["https://news.example/article", "https://www.google.com/search?q=report"] {
            assert!(candidate(url), "{url}");
        }
        for url in ["about:blank", "file:///index.html", "http://news.example/", "https://user@example.org/",
            "https://127.0.0.1/preview", "https://[::1]/", "https://localhost/", "https://site.local/",
            "https://printer.internal/", "https://localhost.localhost/", "https://example.org/#checkout", NEW_TAB_URL]
        {
            assert!(!candidate(url), "{url}");
        }
    }

    #[test]
    fn fallback_replays_only_the_original_get() {
        assert!(same_document("https://example.org", "https://example.org/"));
        assert!(same_document("https://example.org/doc?q=x", "https://example.org/doc?q=x"));
        for after in ["https://other.org/doc", "https://example.org/doc/", "https://example.org/doc?x",
            "https://example.org/doc#different", "https://example.org/login"]
        {
            assert!(!same_document("https://example.org/doc", after), "{after}");
        }
    }
}
