//! Optional resource controls. Keep the user's individual choices while Data Saver is on.
use super::{Browser, TabId, TimerId, NEW_TAB_URL, UI_ORIGIN};
use crate::agent::policy::parse_url;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

pub(super) const TIMER_BACKGROUND: TimerId = 12;
const MAX_EXCEPTIONS: usize = 100;

macro_rules! switches {
    ($($field:ident => $key:literal),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
        pub(crate) struct Policy { $(pub(crate) $field: bool,)+ }

        impl Policy {
            const ALL: Self = Self { $($field: true,)+ };

            fn parse(v: &Value) -> Self {
                Self { $($field: v[$key].as_bool().unwrap_or(false),)+ }
            }

            fn json(self) -> Value {
                json!({$($key: self.$field,)+})
            }

            fn set(&mut self, key: &str, enabled: bool) -> bool {
                match key { $($key => self.$field = enabled,)+ _ => return false }
                true
            }
        }
    };
}

switches! {
    block_ads => "blockAds",
    block_trackers => "blockTrackers",
    prevent_autoplay => "preventAutoplay",
    defer_media => "deferMedia",
    prioritize_foreground => "prioritizeForeground",
    adaptive_resources => "adaptiveResources",
    progressive_reads => "progressiveReads",
    lightweight_fetch => "lightweightFetch",
    prewarm => "prewarm",
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct Preferences {
    custom: Policy,
    saver: bool,
    pub(super) exceptions: Vec<String>,
}

fn hostname(input: &str) -> Option<String> {
    let host = input.trim().trim_end_matches('.').to_ascii_lowercase();
    (host.len() <= 253 && host.split('.').all(|label| {
        (1..=63).contains(&label.len()) && !label.starts_with('-') && !label.ends_with('-')
            && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    })).then_some(host)
}

impl Preferences {
    pub(crate) fn parse(v: &Value) -> Self {
        let mut prefs = Self {
            custom: Policy::parse(v),
            saver: v["dataSaver"].as_bool().unwrap_or(false),
            exceptions: Vec::new(),
        };
        for host in v["exceptions"].as_array().into_iter().flatten().take(MAX_EXCEPTIONS) {
            if let Some(host) = host.as_str().and_then(hostname) && !prefs.exceptions.contains(&host) {
                prefs.exceptions.push(host);
            }
        }
        prefs
    }

    pub(super) fn policy(&self) -> Policy {
        if self.saver { Policy::ALL } else { self.custom }
    }

    pub(super) fn exempt(&self, host: &str) -> bool {
        self.exceptions.iter().any(|s| s == host.trim_end_matches('.'))
    }

    pub(crate) fn json(&self) -> Value {
        let mut v = self.custom.json();
        v["dataSaver"] = json!(self.saver);
        v["exceptions"] = json!(self.exceptions);
        v
    }

    fn update(&mut self, msg: &Value) -> Result<(), &'static str> {
        let enabled = msg["enabled"].as_bool().ok_or("Invalid selection.")?;
        match msg["key"].as_str().unwrap_or_default() {
            "dataSaver" => self.saver = enabled,
            "exception" => {
                let host = msg["host"].as_str().and_then(hostname).ok_or("Enter a hostname like www.example.com without a path or port.")?;
                if enabled {
                    if self.exceptions.contains(&host) { return Err("That site is already listed."); }
                    if self.exceptions.len() == MAX_EXCEPTIONS { return Err("Remove a site before adding another."); }
                    self.exceptions.push(host);
                } else {
                    self.exceptions.retain(|s| *s != host);
                }
            }
            key => {
                let mut custom = self.policy();
                if !custom.set(key, enabled) { return Err("Unknown setting."); }
                // Editing the preset turns it into a custom configuration.
                self.custom = custom;
                self.saver = false;
            }
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Runtime {
    pub(super) prefs: Preferences,
    pub(super) error: Option<&'static str>,
    pub(super) constrained: bool,
    pub(super) pending: Vec<(TabId, Instant)>,
    pub(super) suggestions: crate::library::SearchCache,
}

fn parallelism(limit: usize, adaptive: bool, constrained: bool, foreground_busy: bool) -> usize {
    if foreground_busy || (adaptive && constrained) { return 1; }
    if adaptive { limit.min(3) } else { limit }
}

fn constrained() -> bool {
    if std::thread::available_parallelism().is_ok_and(|n| n.get() <= 4) { return true; }
    #[cfg(windows)]
    {
        use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        let mut memory = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
        // SAFETY: the struct is initialized and reports its actual size.
        unsafe { GlobalMemoryStatusEx(&mut memory) }.is_ok()
            && (memory.dwMemoryLoad >= 80 || memory.ullAvailPhys < 2 * 1024 * 1024 * 1024)
    }
    #[cfg(target_os = "macos")]
    {
        let process = objc2_foundation::NSProcessInfo::processInfo();
        process.physicalMemory() <= 8 * 1024 * 1024 * 1024 || process.isLowPowerModeEnabled()
    }
}

impl Browser {
    pub(super) fn update_performance(&mut self, msg: &Value) {
        self.performance.error = self.performance.prefs.update(msg).err();
        if self.performance.error.is_none() {
            self.sample_resources();
            for tab in &self.tabs {
                self.apply_tab_performance(tab.id);
                if tab.url == NEW_TAB_URL && let Some(view) = &tab.view {
                    view.post_json(&json!({"type":"prewarm", "enabled":self.prewarm_search()}).to_string());
                }
            }
            self.drain_background();
            self.queue_session();
        }
        self.send_settings();
    }

    // The native engines evaluate hostname exceptions at navigation time, including redirects.
    pub(super) fn view_policy(&self, id: TabId) -> Policy {
        let mut policy = self.performance.prefs.policy();
        policy.lightweight_fetch &= self.lightweight_research_tab(id);
        policy
    }

    pub(super) fn apply_tab_performance(&self, id: TabId) {
        if let Some(view) = self.tab(id).and_then(|t| t.view.as_ref()) {
            view.set_performance(self.view_policy(id), &self.performance.prefs.exceptions);
        }
    }

    pub(super) fn performance_policy(&self, id: TabId) -> Policy {
        if let Some(url) = self.tab(id).and_then(|t| parse_url(t.load_url()))
            && self.performance.prefs.exempt(&url.host) {
            return Policy::default();
        }
        self.view_policy(id)
    }

    pub(super) fn prewarm_search(&self) -> bool {
        self.performance.prefs.policy().prewarm && !self.performance.prefs.exempt("www.google.com")
    }

    pub(super) fn sample_resources(&mut self) {
        self.performance.constrained = self.performance.prefs.policy().adaptive_resources && constrained();
    }

    pub(super) fn worker_limit(&self, limit: usize) -> usize {
        let policy = self.performance.prefs.policy();
        parallelism(limit, policy.adaptive_resources, self.performance.constrained,
            policy.prioritize_foreground && self.foreground_busy())
    }

    fn foreground_busy(&self) -> bool {
        !self.minimized && self.visible_tabs().iter().any(|&id| self.tab(id).is_some_and(|t| t.loading))
    }

    // Background launches give visible documents a head start. Selecting a queued tab,
    // issuing a page action or entering split view always calls ensure_webview directly.
    pub(super) fn start_background(&mut self, id: TabId) {
        if self.performance.prefs.policy().prioritize_foreground && self.foreground_busy()
            && self.tab(id).is_some_and(|t| !t.load_url().starts_with(UI_ORIGIN)) {
            if self.performance.pending.is_empty() { self.host.set_timer(TIMER_BACKGROUND, 250); }
            self.performance.pending.push((id, Instant::now()));
        } else {
            self.ensure_webview(id);
        }
    }

    pub(super) fn drain_background(&mut self) {
        if !self.env_ready || self.performance.pending.is_empty() { return; }
        let busy = self.performance.prefs.policy().prioritize_foreground && self.foreground_busy();
        let mut started = false;
        for (id, at) in std::mem::take(&mut self.performance.pending) {
            if !self.tab(id).is_some_and(|t| t.loading && t.view.is_none() && !t.creating) { continue; }
            if busy && (started || at.elapsed() < Duration::from_secs(3)) {
                self.performance.pending.push((id, at));
            } else {
                self.ensure_webview(id);
                started = true;
            }
        }
        if self.performance.pending.is_empty() { self.host.kill_timer(TIMER_BACKGROUND); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saver_restores_custom_choices_and_allows_overrides() {
        let mut p = Preferences::parse(&json!({"blockAds":true}));
        p.update(&json!({"key":"dataSaver","enabled":true})).unwrap();
        assert_eq!(p.policy(), Policy::ALL);
        let mut p = Preferences::parse(&p.json());
        assert!(p.saver);
        p.update(&json!({"key":"dataSaver","enabled":false})).unwrap();
        assert_eq!(p.policy(), Policy { block_ads:true, ..Default::default() });
        p.update(&json!({"key":"dataSaver","enabled":true})).unwrap();
        p.update(&json!({"key":"prewarm","enabled":false})).unwrap();
        assert!(!p.saver);
        assert_eq!(p.policy(), Policy { prewarm:false, ..Policy::ALL });
        assert!(p.update(&json!({"key":"unknown","enabled":true})).is_err());
    }

    #[test]
    fn exact_exceptions_are_validated_and_bounded() {
        let mut p = Preferences::parse(&json!({"exceptions":["EXAMPLE.org.", "example.org", "a/b", "*.example.com", "", "x@y", "a..b", "x:2"]}));
        assert_eq!(p.exceptions, ["example.org"]);
        assert!(!p.exempt("www.example.org"));
        p.update(&json!({"key":"exception","enabled":false,"host":"example.org"})).unwrap();
        assert!(p.exceptions.is_empty());
        assert_eq!(Preferences::parse(&json!({"blockAds":"true"})), Preferences::default());
    }

    #[test]
    fn scheduling_responds_to_device_and_foreground_pressure() {
        assert_eq!(parallelism(6, false, true, false), 6);
        assert_eq!(parallelism(6, true, false, false), 3);
        assert_eq!(parallelism(6, true, true, false), 1);
        assert_eq!(parallelism(6, false, false, true), 1);
    }
}
