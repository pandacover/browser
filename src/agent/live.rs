//! Live checks against the real services, with the credentials the browser saved. They send
//! the browser's exact requests (system prompt, every tool, replayed history) through the same
//! worker code, so a request the service refuses fails here instead of in the panel.
//!
//! They use the network and the user's own key or plan, so they only run when asked:
//! `cargo test live_ -- --ignored --nocapture --test-threads=1`. A provider with no saved
//! credentials is skipped.

use std::sync::{
    Arc, Mutex,
    atomic::AtomicBool,
};

use serde_json::Value;

use super::{
    anthropic, creds, http, mcp,
    oauth::Tokens,
    openai, system_prompt,
    types::{Item, Provider, ProviderError, Stop, ToolOutput, ToolResult, Turn},
    worker::{self, Auth, Job, WorkerEvent},
};
use crate::actions;

static EVENTS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// What the browser does with worker events, minus the panel: refreshed tokens are saved, as
/// the browser would.
fn post(ev: WorkerEvent) {
    let line = match ev {
        WorkerEvent::Tokens(t) => {
            creds::save(creds::CHATGPT, &t.to_json()).expect("save refreshed tokens");
            "tokens refreshed and saved".to_string()
        }
        WorkerEvent::SignedOut => "signed out".into(),
        WorkerEvent::Live { live, .. } => format!("live {live:?}"),
        _ => return,
    };
    EVENTS.lock().unwrap().push(line);
}

fn chatgpt() -> Option<Tokens> {
    creds::load(creds::CHATGPT).and_then(|t| Tokens::from_json(&t))
}

fn send(provider: Provider, model: &str, auth: Auth, history: &[Item]) -> Result<Turn, ProviderError> {
    send_with(provider, model, auth, history, &[])
}

/// As the browser sends it, with connected servers' tools (as `send_request` adds them).
fn send_with(provider: Provider, model: &str, auth: Auth, history: &[Item], connected: &[mcp::ToolSpec]) -> Result<Turn, ProviderError> {
    let system = system_prompt(provider.company(), !connected.is_empty(), connected.iter().any(|t| t.server == super::google::ID));
    let body = match provider {
        Provider::Anthropic => {
            let mut tools = actions::anthropic_tools();
            tools.extend(mcp::anthropic_tools(connected));
            anthropic::body(model, "low", &system, &tools, history)
        }
        _ => {
            let mut body = openai::body(model, &system, &actions::openai_tools(), history);
            body["tools"].as_array_mut().unwrap().extend(mcp::openai_namespaces(connected));
            body
        }
    };
    let job = Job { run: 1, provider, model: model.into(), body: body.to_string(), auth, cancel: Arc::new(AtomicBool::new(false)) };
    worker::request(job, post)
}

/// A small JPEG, for a screenshot result (reads "BLUE GIRAFFE 42").
fn picture() -> String {
    use base64::Engine;
    // LIVE_SCREENSHOT (a JPEG path) and LIVE_EXPECT (a word in it) try a bigger picture.
    match std::env::var("LIVE_SCREENSHOT") {
        Ok(path) => base64::engine::general_purpose::STANDARD.encode(std::fs::read(path).unwrap()),
        Err(_) => base64::engine::general_purpose::STANDARD.encode(include_bytes!("../../tests/fixtures/screenshot.jpg")),
    }
}

/// A conversation that uses every kind of history entry: a call, its text result, a second call
/// with a screenshot result and an error result, an answer, then a second user message.
fn conversation(provider: Provider, model: &str, auth: impl Fn() -> Auth) {
    let mut history = vec![Item::User(
        "This is a test of the browser's tools. Call get_browser_state now, with no other text first.".into(),
    )];
    let turn = send(provider, model, auth(), &history).unwrap_or_else(|e| panic!("first turn: {e:?}"));
    println!("first: stop {:?}, model {}, calls {:?}", turn.stop, turn.model, turn.calls);
    assert_eq!(turn.stop, Stop::ToolUse, "{turn:?}");
    let call = &turn.calls[0];
    assert!(actions::find(&call.name).is_some_and(|a| a.tool), "unknown tool name {:?}", call.name);
    history.push(Item::Assistant(turn.raw.clone()));
    history.push(Item::ToolResults(
        turn.calls
            .iter()
            .map(|c| ToolResult { call_id: c.id.clone(), output: ToolOutput::Text(r#"{"tabs":[{"id":1,"title":"Example","url":"https://example.com/","active":true}],"space":"Home"}"#.into()), is_error: false })
            .collect(),
    ));
    history.push(Item::User("Now take a screenshot of the active tab with the screenshot tool.".into()));
    let turn = send(provider, model, auth(), &history).unwrap_or_else(|e| panic!("second turn: {e:?}"));
    println!("second: stop {:?}, calls {:?}, text {:?}", turn.stop, turn.calls, turn.text);
    history.push(Item::Assistant(turn.raw.clone()));
    if !turn.calls.is_empty() {
        let mut results: Vec<ToolResult> = turn
            .calls
            .iter()
            .map(|c| ToolResult { call_id: c.id.clone(), output: ToolOutput::Image { base64: picture(), media_type: "image/jpeg", note: "Screenshot of tab 1.".into() }, is_error: false })
            .collect();
        if let Some(r) = results.get_mut(1) {
            *r = ToolResult::error(&r.call_id, "Not allowed.");
        }
        history.push(Item::ToolResults(results));
        let turn = send(provider, model, auth(), &history).unwrap_or_else(|e| panic!("third turn: {e:?}"));
        println!("third: stop {:?}, calls {:?}, text {:?}", turn.stop, turn.calls, turn.text);
        history.push(Item::Assistant(turn.raw.clone()));
        if !turn.calls.is_empty() {
            history.push(Item::ToolResults(turn.calls.iter().map(|c| ToolResult::error(&c.id, "Stopped by the user.")).collect()));
        }
    }
    history.push(Item::User("What words were in the screenshot? Reply with just those words.".into()));
    let turn = send(provider, model, auth(), &history).unwrap_or_else(|e| panic!("reading turn: {e:?}"));
    println!("read: stop {:?}, text {:?}", turn.stop, turn.text);
    let expect = std::env::var("LIVE_EXPECT").unwrap_or_else(|_| "GIRAFFE".into());
    assert!(turn.text.to_uppercase().contains(&expect), "the model didn't see the screenshot: {turn:?}");
    history.push(Item::Assistant(turn.raw.clone()));
    history.push(Item::User("Thanks. Reply with just the word done.".into()));
    let turn = send(provider, model, auth(), &history).unwrap_or_else(|e| panic!("last turn: {e:?}"));
    println!("last: stop {:?}, text {:?}", turn.stop, turn.text);
    assert!(!turn.text.is_empty() || !turn.calls.is_empty(), "{turn:?}");
    println!("events: {}", EVENTS.lock().unwrap().iter().filter(|e| !e.starts_with("live")).cloned().collect::<Vec<_>>().join(", "));
}

#[test]
#[ignore]
fn live_chatgpt_models() {
    let Some(t) = chatgpt() else { return println!("no ChatGPT sign-in saved; skipped") };
    println!("token expires in {} s, plan scope {}", t.expires_at as i64 - now(), t.has_plan_scope());
    let (status, body) = http::get(openai::MODELS_URL, &openai::headers(&t.access)).unwrap();
    println!("status {status}");
    assert_eq!(status, 200, "{body}");
    let models = openai::parse_models(&body);
    println!("models: {models:?}");
    let v: Value = serde_json::from_str(&body).unwrap();
    if let Some(first) = v["models"].as_array().and_then(|m| m.first()) {
        let keys: Vec<&String> = first.as_object().map(|o| o.keys().collect()).unwrap_or_default();
        println!("model fields: {keys:?}");
    }
    assert!(!models.is_empty());
}

#[test]
#[ignore]
fn live_chatgpt_conversation() {
    let Some(t) = chatgpt() else { return println!("no ChatGPT sign-in saved; skipped") };
    let model = std::env::var("LIVE_MODEL").unwrap_or_else(|_| super::default_model(Provider::ChatGpt).into());
    println!("model {model}, token expires in {} s", t.expires_at as i64 - now());
    conversation(Provider::ChatGpt, &model, || Auth::ChatGpt(chatgpt().unwrap()));
}

#[test]
#[ignore]
fn live_openai_key_conversation() {
    let Some(key) = creds::load(creds::OPENAI_KEY) else { return println!("no OpenAI key saved; skipped") };
    conversation(Provider::OpenAi, super::default_model(Provider::OpenAi), || Auth::Key(key.clone()));
}

#[test]
#[ignore]
fn live_anthropic_conversation() {
    let Some(key) = creds::load(creds::ANTHROPIC_KEY) else { return println!("no Anthropic key saved; skipped") };
    for (model, _) in anthropic::MODELS {
        println!("== {model}");
        conversation(Provider::Anthropic, model, || Auth::Key(key.clone()));
    }
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// Every model the account lists: a tool call and its result, replayed. Prints what kinds of
/// output items come back, so replay problems show.
#[test]
#[ignore]
fn live_chatgpt_every_model() {
    let Some(t) = chatgpt() else { return println!("no ChatGPT sign-in saved; skipped") };
    let (_, body) = http::get(openai::MODELS_URL, &openai::headers(&t.access)).unwrap();
    let mut failed = Vec::new();
    for (model, _) in openai::parse_models(&body) {
        let auth = || Auth::ChatGpt(chatgpt().unwrap());
        let mut history = vec![Item::User("Test: call get_browser_state now.".into())];
        let first = match send(Provider::ChatGpt, &model, auth(), &history) {
            Ok(t) => t,
            Err(e) => {
                println!("{model}: first turn failed: {e:?}");
                failed.push(model);
                continue;
            }
        };
        let kinds: Vec<String> = first.raw.as_array().into_iter().flatten().map(|i| {
            let k = i["type"].as_str().unwrap_or("?").to_string();
            if k == "reasoning" { format!("reasoning(enc={})", i.get("encrypted_content").is_some_and(|e| !e.is_null())) } else { k }
        }).collect();
        history.push(Item::Assistant(first.raw.clone()));
        history.push(Item::ToolResults(first.calls.iter().map(|c| ToolResult { call_id: c.id.clone(), output: ToolOutput::Text("{\"tabs\":[]}".into()), is_error: false }).collect()));
        if first.calls.is_empty() {
            history.push(Item::User("ok".into()));
        }
        match send(Provider::ChatGpt, &model, auth(), &history) {
            Ok(second) => println!("{model}: ok; items {kinds:?}; calls {:?}; then {:?}", first.calls.iter().map(|c| &c.name).collect::<Vec<_>>(), second.stop),
            Err(e) => {
                println!("{model}: replay failed: {e:?}; items {kinds:?}");
                failed.push(model);
            }
        }
    }
    assert!(failed.is_empty(), "failed: {failed:?}");
}

/// Prints the size of what's sent: tool count, optional parameters, nullable (union) types.
#[test]
#[ignore]
fn live_tool_stats() {
    let a = actions::anthropic_tools();
    let opt: usize = a.iter().map(|t| {
        let props = t["input_schema"]["properties"].as_object().map_or(0, |p| p.len());
        props - t["input_schema"]["required"].as_array().map_or(0, |r| r.len())
    }).sum();
    let o = actions::openai_tools();
    let unions = o.iter().flat_map(|t| t["parameters"]["properties"].as_object().cloned().unwrap_or_default().into_values()).filter(|p| p["type"].is_array() || p.get("anyOf").is_some()).count();
    let body = openai::body("m", &system_prompt("OpenAI", false, false), &o, &[]).to_string();
    println!("anthropic: {} strict tools, {opt} optional params; openai: {} tools, {unions} nullable params; body {} bytes", a.len(), o.len(), body.len());
    println!("{}", serde_json::to_string(&a.iter().find(|t| t["name"] == "open_tab")).unwrap());
}

/// A refresh, as when the panel opens with an expired token: two requests refresh with the same
/// tokens at once. One refresh reaches the server; the other uses its result (a second one would
/// be `refresh_token_reused` and end the sign-in). Then the new token is used.
#[test]
#[ignore]
fn live_chatgpt_refresh() {
    let Some(old) = chatgpt() else { return println!("no ChatGPT sign-in saved; skipped") };
    let a = old.clone();
    let b = old.clone();
    let (ra, rb) = std::thread::scope(|s| {
        let ta = s.spawn(move || worker::refresh(&a, post));
        let tb = s.spawn(move || worker::refresh(&b, post));
        (ta.join().unwrap(), tb.join().unwrap())
    });
    let (ra, rb) = (ra.unwrap_or_else(|e| panic!("{e:?}")), rb.unwrap_or_else(|e| panic!("{e:?}")));
    println!("events: {:?}", EVENTS.lock().unwrap());
    assert_ne!(ra.refresh, old.refresh, "the refresh token should rotate");
    assert_eq!(ra.refresh, rb.refresh, "both requests should end up with the same new tokens");
    assert!(ra.has_plan_scope(), "scope after refresh: {}", ra.scope);
    assert_eq!(chatgpt().unwrap().refresh, ra.refresh, "the new set is saved");
    println!("new token expires in {} s, email kept: {}", ra.expires_at as i64 - now(), !ra.email.is_empty());
    let (status, _) = http::get(openai::MODELS_URL, &openai::headers(&ra.access)).unwrap();
    assert_eq!(status, 200);
}

/// The fake MCP server's tools in a conversation, as a chat would carry them (each server its
/// own `mcp_<id>` namespace on OpenAI, flat `mcp_<id>__<tool>` names on Anthropic): the
/// provider accepts them, the model calls one, and its result (fenced) goes back.
fn mcp_conversation(provider: Provider, model: &str, auth: impl Fn() -> Auth) {
    use std::time::Duration;

    use mcp::{
        manager::tools_for,
        rpc::{Client, Wait},
        stdio::{Stdio, tests::fake_server},
    };
    let Some((node, script)) = fake_server() else { return println!("no node: skipped") };
    let args = vec![script.to_string_lossy().into_owned(), "--modern".into()];
    let cfg = mcp::ServerConfig {
        id: "notes".into(),
        name: "Notes".into(),
        kind: mcp::Kind::Local { command: node.clone(), args: args.clone(), env: vec![] },
        enabled: true,
        disabled_tools: vec![],
        ask_every: false,
        timeout_secs: mcp::DEFAULT_TIMEOUT_SECS,
    };
    let wait = || Wait::new(Duration::from_secs(20), None);
    let mut client = Client::connect(Box::new(Stdio::spawn(&node, &args, &[]).unwrap()), &wait()).unwrap();
    let (tools, skipped) = tools_for(&cfg, &client.list_tools(&wait()).unwrap());
    let reserved: Vec<&str> = actions::ACTIONS.iter().filter(|a| a.tool).map(|a| a.name).collect();
    let (connected, _) = mcp::chat_tools(&[(cfg.clone(), tools)], &reserved);
    println!("{} connected tools (skipped {skipped:?})", connected.len());
    let mut history = vec![Item::User(
        "This is a test of a connected tool. Use the Notes server's add_note tool to add a note with the text \"milk\". Call it now, with no other text first.".into(),
    )];
    let turn = send_with(provider, model, auth(), &history, &connected).unwrap_or_else(|e| panic!("first turn: {e:?}"));
    for item in turn.raw.as_array().into_iter().flatten().filter(|i| i["type"] == "function_call" || i["type"] == "tool_use") {
        println!("call item: {item}");
    }
    assert_eq!(turn.stop, Stop::ToolUse, "{turn:?}");
    let call = &turn.calls[0];
    let spec = mcp::find(&connected, &call.name).unwrap_or_else(|| panic!("the call names no connected tool: {:?}", call.name));
    assert_eq!(spec.tool, "add_note");
    let input = call.input.clone().unwrap();
    mcp::check_input(&spec.schema, &input).unwrap();
    let result = client.call_tool(&spec.tool, &input, &wait()).unwrap();
    let (output, is_error) = mcp::call_output(&spec.server_name, &spec.title, &result);
    println!("result: {output:?}");
    history.push(Item::Assistant(turn.raw.clone()));
    history.push(Item::ToolResults(
        turn.calls.iter().enumerate().map(|(i, c)| if i == 0 { ToolResult { call_id: c.id.clone(), output: output.clone(), is_error } } else { ToolResult::error(&c.id, "Not run.") }).collect(),
    ));
    history.push(Item::User("What number did the new note get? Reply with just the number.".into()));
    let turn = send_with(provider, model, auth(), &history, &connected).unwrap_or_else(|e| panic!("second turn: {e:?}"));
    println!("answer: stop {:?}, text {:?}", turn.stop, turn.text);
    assert!(turn.text.contains('1'), "{turn:?}");
}

#[test]
#[ignore]
fn live_chatgpt_mcp_tools() {
    let Some(t) = chatgpt() else { return println!("no ChatGPT sign-in saved; skipped") };
    let model = std::env::var("LIVE_MODEL").unwrap_or_else(|_| super::default_model(Provider::ChatGpt).into());
    println!("model {model}, token expires in {} s", t.expires_at as i64 - now());
    mcp_conversation(Provider::ChatGpt, &model, || Auth::ChatGpt(chatgpt().unwrap()));
}

#[test]
#[ignore]
fn live_anthropic_mcp_tools() {
    let Some(key) = creds::load(creds::ANTHROPIC_KEY) else { return println!("no Anthropic key saved; skipped") };
    mcp_conversation(Provider::Anthropic, anthropic::DEFAULT_MODEL, || Auth::Key(key.clone()));
}

/// Google's tools in a conversation (namespace `mcp_google`, the system prompt's Google
/// sentence), run against the fake Google: the provider takes their schemas, and the model
/// searches, then changes every email it found in one `gmail_modify` call.
fn google_conversation(provider: Provider, model: &str, auth: impl Fn() -> Auth) {
    use super::google::{self, tests::Fake};
    let Some(fake) = Fake::start(&["--messages", "3"]) else { return println!("no node: skipped") };
    fake.connect();
    let (tools, _) = mcp::parse_tools(google::ID, google::NAME, &fake.session.list().unwrap());
    let reserved: Vec<&str> = actions::ACTIONS.iter().filter(|a| a.tool).map(|a| a.name).collect();
    let mut cfg = mcp::google_server();
    cfg.enabled = true;
    let (connected, _) = mcp::chat_tools(&[(cfg, tools)], &reserved);
    let mut history = vec![Item::User(
        "This is a test of the Gmail tools on a test mailbox. Find the emails in my inbox, then add the label \"Receipts\" to all of them and archive them. Start now, with no other text first.".into(),
    )];
    let cancel = Arc::new(AtomicBool::new(false));
    let mut modified = None;
    for round in 0..4 {
        let turn = send_with(provider, model, auth(), &history, &connected).unwrap_or_else(|e| panic!("turn {round}: {e:?}"));
        for item in turn.raw.as_array().into_iter().flatten().filter(|i| i["type"] == "function_call" || i["type"] == "tool_use") {
            println!("call item: {item}");
        }
        if turn.stop != Stop::ToolUse {
            println!("answer: {:?}", turn.text);
            break;
        }
        let mut results = Vec::new();
        for c in &turn.calls {
            let spec = mcp::find(&connected, &c.name).unwrap_or_else(|| panic!("the call names no Google tool: {:?}", c.name));
            let input = c.input.clone().unwrap();
            mcp::check_input(&spec.schema, &input).unwrap();
            if spec.tool == "gmail_modify" {
                modified = Some(input.clone());
            }
            let (output, is_error, _, _) = fake.session.call(spec, &input, cancel.clone());
            results.push(ToolResult { call_id: c.id.clone(), output, is_error });
        }
        history.push(Item::Assistant(turn.raw.clone()));
        history.push(Item::ToolResults(results));
        if modified.is_some() {
            break;
        }
    }
    let input = modified.expect("the model changed the emails with gmail_modify");
    println!("gmail_modify: {input}");
    assert_eq!(input["ids"].as_array().map(Vec::len), Some(3), "all three in one call");
    assert_eq!(fake.get("/_log")["modifies"].as_array().unwrap().len(), 1);
}

#[test]
#[ignore]
fn live_chatgpt_google_tools() {
    let Some(t) = chatgpt() else { return println!("no ChatGPT sign-in saved; skipped") };
    let model = std::env::var("LIVE_MODEL").unwrap_or_else(|_| super::default_model(Provider::ChatGpt).into());
    println!("model {model}, token expires in {} s", t.expires_at as i64 - now());
    google_conversation(Provider::ChatGpt, &model, || Auth::ChatGpt(chatgpt().unwrap()));
}

#[test]
#[ignore]
fn live_anthropic_google_tools() {
    let Some(key) = creds::load(creds::ANTHROPIC_KEY) else { return println!("no Anthropic key saved; skipped") };
    google_conversation(Provider::Anthropic, anthropic::DEFAULT_MODEL, || Auth::Key(key.clone()));
}

/// The connector against the user's real Google account, if they connected one: search, make a
/// label, label two emails, undo, and delete the label through the API. Nothing leaves this
/// computer except to Google, and only counts are printed.
#[test]
#[ignore]
fn live_google() {
    use serde_json::json;

    use super::google::{self, Session};
    let s = Session::google();
    let Some(account) = s.account() else { return println!("no Google client set up; skipped") };
    if account.tokens.is_none() {
        return println!("Google isn't connected; skipped");
    }
    let api = s.api(None);
    let run = |tool: &str, input: Value| google::run(&api, &s.state, tool, &input).unwrap_or_else(|e| panic!("{tool}: {e}"));
    let found: Value = serde_json::from_str(&run("gmail_search", json!({ "query": "in:inbox", "max": 2 })).output).unwrap();
    let ids: Vec<String> = found["emails"].as_array().unwrap().iter().map(|m| m["id"].as_str().unwrap().to_string()).collect();
    println!("found {} emails", ids.len());
    if ids.len() < 2 {
        return println!("fewer than two emails in the inbox; skipped the rest");
    }
    let name = format!("Agent test {}", super::oauth::random_token(4).replace(['-', '_'], "x"));
    run("gmail_create_label", json!({ "name": name }));
    let labels = |id: &str| -> Vec<String> {
        let m = api.json("GET", &format!("{}/gmail/v1/users/me/messages/{id}?format=minimal", api.gmail), None, 20.0).unwrap();
        m["labelIds"].as_array().unwrap().iter().map(|l| l.as_str().unwrap().to_string()).collect()
    };
    let before: Vec<Vec<String>> = ids.iter().map(|id| labels(id)).collect();
    let done = run("gmail_modify", json!({ "ids": ids, "add": [name] }));
    println!("modify: {}", done.summary);
    let label_id = s.state.lock().unwrap().labels.as_ref().unwrap().iter().find(|l| l.name == name).unwrap().id.clone();
    assert!(ids.iter().all(|id| labels(id).contains(&label_id)));
    s.undo(done.undo.as_ref().unwrap()).unwrap();
    let after: Vec<Vec<String>> = ids.iter().map(|id| labels(id)).collect();
    let sorted = |v: &Vec<Vec<String>>| v.iter().map(|l| { let mut l = l.clone(); l.sort(); l }).collect::<Vec<_>>();
    assert_eq!(sorted(&after), sorted(&before), "undo put the labels back");
    api.json("DELETE", &format!("{}/gmail/v1/users/me/labels/{label_id}", api.gmail), None, 5.0).unwrap();
    println!("label made, used, undone and deleted");
}
