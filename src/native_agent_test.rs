//! Starts the real WebView2 host against a loopback-only scripted provider. This module and
//! its hooks are only present in the test executable.

use std::sync::OnceLock;

use crate::agent::types::Provider;

static PORT: OnceLock<u16> = OnceLock::new();

pub(crate) fn provider_url(provider: Provider) -> Option<String> {
    let port = PORT.get()?;
    Some(format!("http://127.0.0.1:{port}/{}", provider.name()))
}

pub(crate) fn running() -> bool {
    PORT.get().is_some()
}

#[test]
#[ignore = "launched by tests/agent-e2e.mjs"]
fn scripted_host() {
    let port: u16 = std::env::var("BROWSER_AGENT_E2E_PORT")
        .expect("run tests/agent-e2e.mjs")
        .parse()
        .expect("local fixture port");
    assert_ne!(port, 0);
    PORT.set(port).expect("one fixture per host");
    crate::platform::run_with_urls(vec![
        crate::agent::routines::BACKGROUND_ARG.into(),
        format!("http://127.0.0.1:{port}/page"),
    ])
    .unwrap();
}
