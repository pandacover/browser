//! WebKit compiles native content rules asynchronously. Share the compiled
//! result, but install it on a per-view WKUserContentController.

use super::*;
use crate::browser::{performance::Policy, resources::{Filters, PendingNavigation, media_script}};
use objc2_web_kit::{WKContentRuleList, WKContentRuleListStore, WKUserScript, WKUserScriptInjectionTime};
use serde_json::json;
use std::rc::Weak;

#[derive(Default)]
pub(super) struct Resources {
    pub navigation: PendingNavigation,
    filters: RefCell<Filters>,
    media: RefCell<Option<String>>,
}

struct Compilation {
    filters: Filters,
    compiled: Option<Retained<WKContentRuleList>>,
    waiting: Vec<Weak<ViewInner>>,
}

thread_local! {
    // One current list for browsing, one for lightweight research, plus
    // outstanding compilations. A tab being closed never holds a job open.
    static CACHE: RefCell<Vec<Compilation>> = const { RefCell::new(Vec::new()) };
}

impl View {
    pub fn set_performance(&self, policy: Policy, exceptions: &[String]) {
        let state = &self.0.resources;
        let script = media_script(policy, exceptions);
        if *state.media.borrow() != script {
            self.configure_media(script);
        }
        let filters = Filters::new(policy, exceptions);
        if *state.filters.borrow() == filters {
            return;
        }
        state.filters.replace(filters.clone());
        // Restore normal requests immediately on a research fallback.
        unsafe { self.0.wk.configuration().userContentController().removeAllContentRuleLists() };
        if !filters.enabled() {
            self.filters_ready(&filters, None);
            return;
        }
        state.navigation.start();
        let mut compiled = None;
        let start = CACHE.with_borrow_mut(|jobs| {
            let waiting = Rc::downgrade(&self.0);
            if let Some(job) = jobs.iter_mut().find(|job| job.filters == filters) {
                if job.compiled.is_none() && !job.waiting.iter().any(|w| w.ptr_eq(&waiting)) {
                    job.waiting.push(waiting);
                }
                compiled = job.compiled.clone();
                return false;
            }
            jobs.push(Compilation { filters: filters.clone(), compiled: None, waiting: vec![waiting] });
            true
        });
        if start {
            compile(filters);
        } else if let Some(list) = compiled {
            self.filters_ready(&filters, Some(&list));
        }
    }

    fn filters_ready(&self, filters: &Filters, list: Option<&WKContentRuleList>) {
        let state = &self.0.resources;
        if *state.filters.borrow() != *filters {
            return; // The user changed settings or the agent retried a full load.
        }
        if let Some(list) = list {
            unsafe { self.0.wk.configuration().userContentController().addContentRuleList(list) };
        }
        if let Some(url) = state.navigation.finish() && let Err(e) = self.navigate(&url) {
            self.0.resources.navigation.abort();
            browser::log(&format!("Deferred WebKit navigation failed: {e}"));
        }
    }

    fn configure_media(&self, source: Option<String>) {
        let state = &self.0.resources;
        let previous = state.media.replace(source.clone());
        unsafe {
            let controller = self.0.wk.configuration().userContentController();
            if let Some(old) = previous {
                // WebKit has no single-script removal. Preserve wry, IPC and all
                // other scripts verbatim, in their original order.
                let scripts = controller.userScripts();
                controller.removeAllUserScripts();
                for script in scripts.iter() {
                    if script.source().to_string() != old {
                        controller.addUserScript(&script);
                    }
                }
            }
            if let Some(source) = source && let Some(mtm) = MainThreadMarker::new() {
                let script = WKUserScript::initWithSource_injectionTime_forMainFrameOnly(
                    mtm.alloc::<WKUserScript>(), &NSString::from_str(&source), WKUserScriptInjectionTime::AtDocumentStart, true,
                );
                controller.addUserScript(&script);
            }
        }
    }
}

fn compile(filters: Filters) {
    let Some(store) = MainThreadMarker::new().and_then(|mtm| unsafe { WKContentRuleListStore::defaultStore(mtm) }) else {
        finish(&filters, None);
        return;
    };
    let source = NSString::from_str(&rules(&filters));
    // Bound the number of files in the content rule store across preference edits.
    let name = if filters.lightweight { "BrowserReader" } else { "BrowserBrowsing" };
    let done = RcBlock::new(move |list: *mut WKContentRuleList, _: *mut NSError| {
        finish(&filters, unsafe { Retained::retain(list) });
    });
    unsafe {
        store.compileContentRuleListForIdentifier_encodedContentRuleList_completionHandler(
            Some(&NSString::from_str(name)), Some(&source), Some(&done),
        );
    }
}

fn finish(filters: &Filters, list: Option<Retained<WKContentRuleList>>) {
    if list.is_none() {
        browser::log("WebKit resource filters unavailable. Continuing with normal loads.");
    }
    let waiting = CACHE.with_borrow_mut(|jobs| {
        let Some(index) = jobs.iter().position(|job| job.filters == *filters) else { return Vec::new() };
        let mut job = jobs.swap_remove(index);
        let waiting = std::mem::take(&mut job.waiting);
        if list.is_some() {
            jobs.retain(|j| j.compiled.is_none() || j.filters.lightweight != filters.lightweight);
            job.compiled = list.clone();
            jobs.push(job);
        }
        waiting
    });
    for view in waiting.into_iter().filter_map(|weak| weak.upgrade()) {
        View(view).filters_ready(filters, list.as_deref());
    }
}

fn rules(filters: &Filters) -> String {
    // Only subresources. Top-level navigations and documents always load.
    let mut rules = Vec::new();
    let except: Vec<_> = filters.exceptions.iter().map(|host| format!(r"^https?://{}\.?[:/]", host.replace('.', r"\."))).collect();
    let mut add = |pattern: &str, types: &[&str]| {
        let mut trigger = json!({ "url-filter": pattern, "resource-type": types });
        if !except.is_empty() {
            trigger["unless-top-url"] = json!(except);
        }
        rules.push(json!({ "trigger": trigger, "action": { "type": "block" } }));
    };
    for host in filters.hosts() {
        let pattern = format!(r"^https?://([^/:]+\.)?{}\.?[:/]", host.replace('.', r"\."));
        add(&pattern, &["image", "style-sheet", "script", "font", "media", "raw", "svg-document"]);
    }
    if filters.lightweight {
        add("^https?://", &["image", "media", "font", "script"]);
    }
    json!(rules).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_preserve_documents_and_match_only_the_exact_top_host_exception() {
        let filters = Filters { ads: true, trackers: true, lightweight: true, exceptions: vec!["example.org".into()] };
        let list: serde_json::Value = serde_json::from_str(&rules(&filters)).unwrap();
        let list = list.as_array().unwrap();
        assert_eq!(list.len(), filters.hosts().count() + 1);
        for rule in list {
            let trigger = &rule["trigger"];
            assert!(!trigger["resource-type"].as_array().unwrap().contains(&json!("document")));
            assert_eq!(trigger["unless-top-url"], json!([r"^https?://example\.org\.?[:/]"]));
        }
        assert_eq!(list.last().unwrap()["trigger"]["resource-type"], json!(["image", "media", "font", "script"]));
    }
}
