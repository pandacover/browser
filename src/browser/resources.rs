//! The two engines share a small, local resource list. Only subresources are
//! filtered. The browser never sends the page URL to a filtering service.

use super::{Event, TabViewId, performance::Policy};

// Deliberately avoid shared hosting, sign-in, payment and general-purpose CDNs.
// Entries cover the host and its subdomains.
const ADS: &[&str] = &[
    "doubleclick.net", "googlesyndication.com", "googleadservices.com", "adservice.google.com",
    "adnxs.com", "adsrvr.org", "amazon-adsystem.com", "criteo.com", "criteo.net", "pubmatic.com",
    "rubiconproject.com", "openx.net", "taboola.com", "outbrain.com",
    "ads.yahoo.com", "ads.linkedin.com", "ads.twitter.com", "adform.net", "smartadserver.com",
];

const TRACKERS: &[&str] = &[
    "google-analytics.com", "analytics.google.com", "googletagmanager.com", "hotjar.com",
    "hotjar.io", "clarity.ms", "fullstory.com", "api.mixpanel.com", "api.segment.io",
    "cdn.segment.com", "api.amplitude.com", "bat.bing.com", "pixel.wp.com", "analytics.tiktok.com",
    "snap.licdn.com", "scorecardresearch.com", "quantserve.com", "mouseflow.com",
];

#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct Filters {
    pub ads: bool,
    pub trackers: bool,
    /// Only set on the agent's dedicated first, lightweight read of a document.
    pub lightweight: bool,
    pub exceptions: Vec<String>,
}

impl Filters {
    pub fn new(policy: Policy, exceptions: &[String]) -> Self {
        let mut filters = Self {
            ads: policy.block_ads,
            trackers: policy.block_trackers,
            lightweight: policy.lightweight_fetch,
            exceptions: Vec::new(),
        };
        if filters.enabled() {
            filters.exceptions = exceptions.to_vec();
        }
        filters
    }

    pub fn enabled(&self) -> bool {
        self.ads || self.trackers || self.lightweight
    }

    pub fn hosts(&self) -> impl Iterator<Item = &'static str> {
        let ads = if self.ads { ADS } else { &[] };
        let trackers = if self.trackers { TRACKERS } else { &[] };
        ads.iter().chain(trackers).copied()
    }

    #[cfg(any(windows, test))]
    pub fn matches_host(&self, host: &str) -> bool {
        let host = host.trim_end_matches('.');
        self.hosts().any(|domain| host == domain || host.strip_suffix(domain).is_some_and(|prefix| prefix.ends_with('.')))
    }
}

/// Installed only at document start, never evaluated in a running page. Compare
/// the final hostname directly, without exposing the list to page functions,
/// the DOM or the live media handlers.
pub(crate) fn media_script(policy: Policy, exceptions: &[String]) -> Option<String> {
    if !policy.prevent_autoplay && !policy.defer_media {
        return None;
    }
    let cases: String = exceptions.iter().map(|host| {
        format!("case {}:case {}:", serde_json::json!(host), serde_json::json!(format!("{host}.")))
    }).collect();
    Some(format!(
        "(() => {{ if (window !== top || (location.protocol !== 'https:' && location.protocol !== 'http:')) return;\n\
         switch (location.hostname) {{ case 'browser.ui': {cases} return; }}\n\
         ({})({}, {});\n}})();",
        include_str!("../../ui/resource-media.js"), policy.prevent_autoplay, policy.defer_media,
    ))
}

/// Both engines install part of the policy asynchronously. Hold explicit
/// navigation until the installation finishes so the very first load benefits.
/// A superseding navigation replaces it and Stop discards it.
#[derive(Default)]
pub(crate) struct PendingNavigation {
    key: std::cell::Cell<Option<TabViewId>>,
    aborted: std::cell::Cell<bool>,
    installing: std::cell::Cell<bool>,
    url: std::cell::RefCell<Option<String>>,
}

impl PendingNavigation {
    pub fn bind(&self, key: TabViewId) {
        self.key.set(Some(key));
    }

    pub fn start(&self) {
        self.installing.set(true);
    }

    pub fn defer(&self, url: &str) -> bool {
        self.aborted.set(false);
        if !self.installing.get() {
            return false;
        }
        self.url.replace(Some(url.to_string()));
        true
    }

    pub fn supersede(&self) {
        self.aborted.set(false);
        self.url.take();
    }

    pub fn reload_pending(&self) -> bool {
        self.aborted.set(false);
        self.url.borrow().is_some()
    }

    pub fn cancel(&self) {
        if self.url.take().is_some() {
            self.abort();
        }
    }

    pub fn abort(&self) {
        self.aborted.set(true);
        if let Some(key) = self.key.get() {
            key.post(Event::TabNavigationAborted(key.tab));
        }
    }

    // A second navigation may have started before this event is delivered.
    pub fn take_abort(&self) -> bool {
        self.aborted.replace(false)
    }

    pub fn finish(&self) -> Option<String> {
        self.installing.set(false);
        self.url.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn independent_lists_require_domain_boundaries() {
        let mut filters = Filters::default();
        assert!(!filters.enabled());
        filters.ads = true;
        assert!(filters.matches_host("doubleclick.net"));
        assert!(filters.matches_host("ads.doubleclick.net."));
        assert!(!filters.matches_host("notdoubleclick.net"));
        assert!(!filters.matches_host("doubleclick.net.example"));
        assert!(!filters.matches_host("www.google-analytics.com"));
        filters.ads = false;
        filters.trackers = true;
        assert!(filters.matches_host("www.google-analytics.com"));
        assert!(!filters.matches_host("doubleclick.net"));
        assert!(!filters.matches_host("www.google.com"));
    }

    #[test]
    fn no_media_code_when_disabled_and_exceptions_are_literals() {
        let mut policy = Policy::default();
        policy.prevent_autoplay = false;
        policy.defer_media = false;
        assert!(media_script(policy, &[]).is_none());
        policy.defer_media = true;
        let script = media_script(policy, &["example.org".into(), "a\"b".into()]).unwrap();
        assert!(script.contains(r#"case "example.org":case "example.org.":case "a\"b":"#));
        assert!(script.contains("(false, true)"));
    }

    #[test]
    fn late_filter_installation_observes_stop_and_superseding_navigation() {
        let pending = PendingNavigation::default();
        assert!(!pending.defer("regular"));
        pending.start();
        assert!(pending.defer("a"));
        pending.cancel();
        assert!(pending.take_abort());
        assert!(!pending.take_abort());
        assert!(pending.finish().is_none());

        pending.start();
        assert!(pending.defer("a"));
        pending.cancel();
        assert!(pending.defer("b"));
        assert!(!pending.take_abort());
        assert!(pending.defer("c"));
        assert!(pending.reload_pending());
        assert_eq!(pending.finish().as_deref(), Some("c"));
    }
}
