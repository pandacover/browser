//! WebView2 filters run in the engine. Only matching requests make a
//! round-trip to Rust. Avoid intercepting every request on every page.

use super::*;
use crate::{
    agent::policy::parse_url,
    browser::{performance::Policy, resources::{Filters, PendingNavigation, media_script}},
};

const HEAVY: [COREWEBVIEW2_WEB_RESOURCE_CONTEXT; 4] = [
    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE,
    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_MEDIA,
    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FONT,
    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_SCRIPT,
];

#[derive(Default)]
pub(super) struct Resources {
    pub navigation: PendingNavigation,
    filters: RefCell<Filters>,
    handler: Cell<Option<i64>>,
    media: RefCell<Option<String>>,
    script_id: RefCell<Option<String>>,
    generation: Cell<u64>,
}

impl View {
    pub fn set_performance(&self, policy: Policy, exceptions: &[String]) {
        let filters = Filters::new(policy, exceptions);
        if *self.resources.filters.borrow() != filters {
            self.configure_filters(filters);
        }
        let script = media_script(policy, exceptions);
        if *self.resources.media.borrow() != script {
            self.configure_media(script);
        }
    }

    fn configure_filters(&self, filters: Filters) {
        let old = self.resources.filters.replace(filters.clone());
        if let Some(token) = self.resources.handler.take() {
            let _ = unsafe { self.view.remove_WebResourceRequested(token) };
            register_filters(&self.view, &old, false);
        }
        if !filters.enabled() {
            return;
        }
        match subscribe(&self.view, filters.clone()) {
            Ok(token) => {
                self.resources.handler.set(Some(token));
                register_filters(&self.view, &filters, true);
            }
            Err(e) => browser::log(&format!("WebView2 resource filters unavailable: {e}")),
        }
    }

    fn configure_media(&self, script: Option<String>) {
        let generation = self.resources.generation.get().wrapping_add(1);
        self.resources.generation.set(generation);
        self.resources.media.replace(script.clone());
        if let Some(id) = self.resources.script_id.take() {
            let _ = unsafe { self.view.RemoveScriptToExecuteOnDocumentCreated(&HSTRING::from(id)) };
        }
        let Some(script) = script else {
            self.media_ready();
            return;
        };
        let tab = self.clone();
        let handler = AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(move |hr, id| {
            if tab.resources.generation.get() != generation {
                if hr.is_ok() {
                    let _ = unsafe { tab.view.RemoveScriptToExecuteOnDocumentCreated(&HSTRING::from(id)) };
                }
                return Ok(());
            }
            if hr.is_ok() {
                tab.resources.script_id.replace(Some(id));
            } else {
                browser::log("WebView2 media policy could not be installed");
            }
            tab.media_ready();
            Ok(())
        }));
        self.resources.navigation.start();
        if let Err(e) = unsafe { self.view.AddScriptToExecuteOnDocumentCreated(&HSTRING::from(script), &handler) } {
            browser::log(&format!("WebView2 media policy unavailable: {e}"));
            self.media_ready();
        }
    }

    fn media_ready(&self) {
        if let Some(url) = self.resources.navigation.finish()
            && !self.controller.closed.get()
            && let Err(e) = self.navigate(&url)
        {
            self.resources.navigation.abort();
            browser::log(&format!("Deferred WebView2 navigation failed: {e}"));
        }
    }
}

fn register_filters(view: &ICoreWebView2, filters: &Filters, add: bool) {
    let current = view.cast::<ICoreWebView2_22>().ok();
    let change = |pattern: &str, context| {
        let uri = HSTRING::from(pattern);
        let sources = COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_DOCUMENT;
        let result = unsafe {
            match (&current, add) {
                (Some(v), true) => v.AddWebResourceRequestedFilterWithRequestSourceKinds(&uri, context, sources),
                (Some(v), false) => v.RemoveWebResourceRequestedFilterWithRequestSourceKinds(&uri, context, sources),
                (None, true) => view.AddWebResourceRequestedFilter(&uri, context),
                (None, false) => view.RemoveWebResourceRequestedFilter(&uri, context),
            }
        };
        if let Err(e) = result {
            browser::log(&format!("WebView2 resource filter: {e}"));
        }
    };
    for host in filters.hosts() {
        // The native wildcard can also match text in paths or lookalike
        // domains. Check the actual request host in the callback.
        change(&format!("*://*{host}*"), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL);
    }
    if filters.lightweight {
        for context in HEAVY {
            change("http*://*", context);
        }
    }
}

fn subscribe(view: &ICoreWebView2, filters: Filters) -> Result<i64> {
    let mut token = 0;
    unsafe {
        let environment = view.cast::<ICoreWebView2_2>()?.Environment()?;
        let handler = WebResourceRequestedEventHandler::create(Box::new(move |sender, args| {
            let (Some(view), Some(args)) = (sender, args) else { return Ok(()) };
            let mut context = COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL;
            args.ResourceContext(&mut context)?;
            if context == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT {
                return Ok(());
            }
            let mut uri = PWSTR::null();
            args.Request()?.Uri(&mut uri)?;
            let url = take_pwstr(uri);
            let Some(target) = parse_url(&url) else { return Ok(()) };
            if !matches!(target.scheme.as_str(), "http" | "https") || target.host == UI_HOST {
                return Ok(());
            }
            if !(filters.lightweight && HEAVY.contains(&context)) && !filters.matches_host(&target.host) {
                return Ok(());
            }
            if !filters.exceptions.is_empty() {
                let mut source = PWSTR::null();
                view.Source(&mut source)?;
                if parse_url(&take_pwstr(source)).is_some_and(|page| filters.exceptions.iter().any(|s| s == page.host.trim_end_matches('.'))) {
                    return Ok(());
                }
            }
            let blocked = environment.CreateWebResourceResponse(None, 403, w!("Blocked"), w!("Cache-Control: no-store\r\n"))?;
            args.SetResponse(&blocked)
        }));
        view.add_WebResourceRequested(&handler, &mut token)?;
    }
    Ok(token)
}
