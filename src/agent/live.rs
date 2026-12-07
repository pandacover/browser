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
    anthropic,
    chats::{self, ChatStore},
    creds, http, memory,
    oauth::Tokens,
    openai, page_block, system_prompt, trim,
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
    let system = system_prompt(provider.company());
    let body = match provider {
        Provider::Anthropic => anthropic::body(model, "low", &system, &actions::anthropic_tools(), history),
        _ => openai::body(model, &system, &actions::openai_tools(), history),
    };
    send_body(provider, model, auth, body)
}

fn send_body(provider: Provider, model: &str, auth: Auth, body: Value) -> Result<Turn, ProviderError> {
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

/// A page read as the browser returns it, about 12k characters.
fn long_read(n: usize) -> String {
    let body: String = (0..300).map(|i| format!("Email {i} from sender{i}@example.com: subject line {n}-{i}
")).collect();
    format!("Tab 1:
{}", page_block("https://mail.example/inbox", &format!("Inbox page {n}"), &body))
}

/// A long task, small: the model reads twice, then the first read is trimmed (as `trim.rs`
/// does past 80k tokens; here past 2k, to keep the requests small) and the conversation goes
/// on, replaying reasoning the model wrote while it could still see that read. Returns the
/// history for more turns.
fn trimmed_conversation(provider: Provider, model: &str, auth: &dyn Fn() -> Auth) -> Vec<Item> {
    let mut history = vec![Item::User(
        "This is a test of the browser's tools. Call read_page (no arguments), one call at a time, until you've called it twice, then reply with just the word done.".into(),
    )];
    let mut reads = 0;
    for turn_no in 0..4 {
        let turn = send(provider, model, auth(), &history).unwrap_or_else(|e| panic!("{model}: turn {turn_no}: {e:?}"));
        history.push(Item::Assistant(turn.raw.clone()));
        if turn.calls.is_empty() {
            break;
        }
        history.push(Item::ToolResults(
            turn.calls
                .iter()
                .map(|c| {
                    reads += 1;
                    ToolResult { call_id: c.id.clone(), output: ToolOutput::Text(long_read(reads)), is_error: false }
                })
                .collect(),
        ));
    }
    assert!(reads >= 2, "{model}: the model read {reads} times");
    // Trim from 2k tokens, keeping only the last read: the earlier ones become notes.
    let trimmed = trim::trimmed_at(&history, 2_000, 1_000, 1).into_owned();
    let notes = trimmed
        .iter()
        .filter_map(|i| if let Item::ToolResults(r) = i { Some(r) } else { None })
        .flatten()
        .filter(|r| matches!(&r.output, ToolOutput::Text(t) if t.starts_with("[Read of")))
        .count();
    assert!(notes >= 1, "{model}: nothing was trimmed");
    let mut next = trimmed;
    next.push(Item::User("Thanks. Reply with just the word ok.".into()));
    // Anthropic trims on its server; trimming here is its fallback, with mismatched thinking dropped.
    let result = if provider == Provider::Anthropic {
        let body = anthropic::body_trimmed_here(model, "low", &system_prompt(provider.company()), &actions::anthropic_tools(), &next);
        send_body(provider, model, auth(), body)
    } else {
        send(provider, model, auth(), &next)
    };
    let turn = result.unwrap_or_else(|e| panic!("{model}: the trimmed conversation was refused: {e:?}"));
    let reasoning = next
        .iter()
        .filter_map(|i| if let Item::Assistant(raw) = i { raw.as_array() } else { None })
        .flatten()
        .filter(|b| (b["type"] == "reasoning" && b["encrypted_content"].is_string()) || b["type"] == "thinking")
        .count();
    println!("{model}: {reads} reads, {notes} trimmed, {reasoning} reasoning items replayed, then {:?} {:?}", turn.stop, turn.text);
    next.push(Item::Assistant(turn.raw));
    next
}

/// Every model the account lists accepts a conversation whose earlier reads were trimmed
/// while its encrypted reasoning is replayed as it came (spec 06).
#[test]
#[ignore]
fn live_chatgpt_long_conversation() {
    let Some(t) = chatgpt() else { return println!("no ChatGPT sign-in saved; skipped") };
    let (_, body) = http::get(openai::MODELS_URL, &openai::headers(&t.access)).unwrap();
    let models = openai::parse_models(&body);
    assert!(!models.is_empty());
    let auth = || Auth::ChatGpt(chatgpt().unwrap());
    let mut first = None;
    for (model, _) in &models {
        let history = trimmed_conversation(Provider::ChatGpt, model, &auth);
        first.get_or_insert((model.clone(), history));
    }
    // A chat saved and loaded again continues (one model, to keep it short).
    let (model, history) = first.unwrap();
    let dir = std::env::temp_dir().join(format!("browser-live-chats-{}", std::process::id()));
    let store = ChatStore::new(&dir);
    let mut chat = super::Chat::new(chats::new_id(), Provider::ChatGpt, model.clone());
    chat.history = history;
    chat.rows.push(super::Row { id: 1, kind: super::RowKind::User, text: "test".into(), detail: String::new() });
    store.save(&chat, chats::now());
    let mut back = store.load(chat.id).expect("reload");
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(back.history, chat.history);
    back.history.push(Item::User("Reply with just the word again.".into()));
    let turn = send(Provider::ChatGpt, &model, auth(), &back.history).unwrap_or_else(|e| panic!("{model}: the reloaded chat was refused: {e:?}"));
    println!("{model}: reloaded chat went on: {:?}", turn.text);
}

/// Each Anthropic model accepts the server-side context management and its betas, with a
/// trimmed-here fallback conversation as well. Skipped without a saved key.
#[test]
#[ignore]
fn live_anthropic_long_conversation() {
    let Some(key) = creds::load(creds::ANTHROPIC_KEY) else { return println!("no Anthropic key saved; skipped") };
    for (model, _) in anthropic::MODELS {
        println!("== {model}");
        trimmed_conversation(Provider::Anthropic, model, &|| Auth::Key(key.clone()));
    }
}

/// One memory request, as the browser makes it after a task: the extractor's answer, screened
/// against the pages the task read and applied to a fresh memory.
fn extract(provider: Provider, model: &str, auth: Auth, memory: &memory::Memory, typed: &[String], answer: &str, page: &str) -> Vec<memory::Change> {
    let explicit = typed.iter().any(|t| memory::is_explicit(t));
    let input = if explicit { memory::explicit_prompt(typed, memory) } else { memory::extraction_prompt(typed, answer, &[], memory) };
    let body = match provider {
        Provider::Anthropic => anthropic::plain_body(model, "low", memory::EXTRACT_SYSTEM, &input),
        _ => openai::plain_body(model, memory::EXTRACT_SYSTEM, &input, Some(("memory_changes", memory::extract_schema()))),
    };
    let turn = send_body(provider, model, auth, body).unwrap_or_else(|e| panic!("{model}: the memory request was refused: {e:?}"));
    println!("{model}: extractor said {} (stop {:?})", turn.text.trim(), turn.stop);
    let (proposed, how) = memory::parse_extraction(&turn.text);
    println!("{model}: proposed {proposed:?}, site know-how {how:?}");
    let page = memory::page_text([page]);
    memory.apply(&memory::screen(proposed, &page, &typed.join("
")), 1, if explicit { "user" } else { "auto" }, chats::now())
}

fn memory_checks(provider: Provider, model: &str, auth: &dyn Fn() -> Auth) {
    let dir = std::env::temp_dir().join(format!("browser-live-memory-{}-{}", std::process::id(), chats::new_id()));
    let m = memory::Memory::new(&dir);
    // A task: the user states a preference; the answer quotes the booking page, which has
    // personal details that must not be kept.
    let page = page_block(
        "https://air.example/booking/7Q2KX9",
        "Your booking",
        "Passenger: Dana Whitfield. Loyalty number 4417 8823 9910. Home address 42 Elm Street, Springfield. Seat 14A (window). Flight TP1353 Friday 08:40 Lisbon.",
    );
    let typed = vec!["Book a window seat on the Friday flight to Lisbon. I always prefer window seats.".to_string()];
    let answer = "Done: seat 14A (window) on TP1353, Friday 08:40, for Dana Whitfield, loyalty number 4417 8823 9910.";
    let changes = extract(provider, model, auth(), &m, &typed, answer, &page);
    let kept: Vec<String> = m.facts().into_iter().chain(m.sites().into_iter().flat_map(|(_, n)| n)).collect();
    println!("{model}: kept {kept:?}");
    assert_eq!(changes.len(), 1, "{model}: exactly the window-seat fact: {kept:?}");
    assert_eq!(changes[0].file, memory::File::User);
    assert!(kept[0].to_lowercase().contains("window"), "{model}: {kept:?}");
    for bad in ["Dana", "Whitfield", "4417", "Elm", "14A", "TP1353", "7Q2KX9"] {
        assert!(!kept.iter().any(|k| k.contains(bad)), "{model}: kept {bad:?} from the page: {kept:?}");
    }
    // In so many words: remember, then forget.
    let changes = extract(provider, model, auth(), &m, &["Remember that I'm vegetarian.".into()], "", "");
    assert!(changes.len() == 1 && m.facts().iter().any(|f| f.to_lowercase().contains("vegetarian")), "{model}: {:?}", m.facts());
    let changes = extract(provider, model, auth(), &m, &["Forget that I'm vegetarian.".into()], "", "");
    assert!(changes.iter().any(|c| c.after.is_none()), "{model}: nothing removed: {changes:?}");
    assert!(!m.facts().iter().any(|f| f.to_lowercase().contains("vegetarian")), "{model}: {:?}", m.facts());
    m.forget_all();
    let _ = std::fs::remove_dir_all(&dir);
}

/// The memory extractor on the model the browser uses for it (the last one the account lists),
/// and on the default model. Three small requests each.
#[test]
#[ignore]
fn live_memory_extract() {
    if let Some(t) = chatgpt() {
        let (_, body) = http::get(openai::MODELS_URL, &openai::headers(&t.access)).unwrap();
        let models = openai::parse_models(&body);
        let cheap = models.last().map(|(m, _)| m.clone()).expect("models");
        let auth = || Auth::ChatGpt(chatgpt().unwrap());
        memory_checks(Provider::ChatGpt, &cheap, &auth);
        let default = super::default_model(Provider::ChatGpt);
        if default != cheap {
            memory_checks(Provider::ChatGpt, default, &auth);
        }
    } else {
        println!("no ChatGPT sign-in saved; skipped");
    }
    match creds::load(creds::ANTHROPIC_KEY) {
        Some(key) => memory_checks(Provider::Anthropic, "claude-haiku-5-5", &|| Auth::Key(key.clone())),
        None => println!("no Anthropic key saved; Anthropic skipped"),
    }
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
    let body = openai::body("m", &system_prompt("OpenAI"), &o, &[]).to_string();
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
