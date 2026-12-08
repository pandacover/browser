//! Gmail and Calendar, built in. It's shaped like a connected MCP server (12) so it shares its
//! plumbing: "Google" in Tools and connections with its own switch, its tools in a chat's fixed
//! list under `mcp_google`, the same rules and results. The "server" is this code, in-process:
//! the batching and the undo need our own logic, and the user's mail goes only to Google.
//!
//! The user brings their own OAuth client ("Desktop app" in their Google Cloud project). It
//! and the tokens are kept in the credential store under `google`; refreshes take turns per
//! account (`oauth::refresh_shared`).

pub mod api;
pub mod calendar;
pub mod gmail;

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock, atomic::AtomicBool},
    time::Duration,
};

use serde_json::{Value, json};

use api::{Api, ApiError, Bucket};
use gmail::{Change, Label};

use super::{
    creds, http,
    mcp::{ToolSpec, fence, manager::Failure},
    oauth::{self, RefreshError, Tokens},
    policy::short,
    types::ToolOutput,
};

/// Its id among the servers: its tools are `mcp_google` on OpenAI, `mcp_google__*` on Anthropic.
pub const ID: &str = "google";
pub const NAME: &str = "Google";

const AUTHORIZE_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const REVOKE_URL: &str = "https://oauth2.googleapis.com/revoke";
const GMAIL_URL: &str = "https://gmail.googleapis.com";
const CALENDAR_URL: &str = "https://www.googleapis.com/calendar/v3";
pub const SCOPE_GMAIL: &str = "https://www.googleapis.com/auth/gmail.modify";
pub const SCOPE_CALENDAR: &str = "https://www.googleapis.com/auth/calendar.events";

/// What the model gets of one result.
const RESULT_MAX: usize = 60_000;
/// What one email's text may take of it.
const BODY_MAX: usize = 20_000;
const SEARCH_MAX: u64 = 200;
const SEARCH_DEFAULT: u64 = 50;
/// Searches for more than this many leave out snippets, to keep the result small.
const SNIPPETS_UP_TO: usize = 50;
const EVENTS_MAX: usize = 250;

/// A "Desktop app" client from the user's Google Cloud project.
pub fn client(client_id: &str, client_secret: &str) -> oauth::Client {
    oauth::Client {
        authorize_url: AUTHORIZE_URL.into(),
        token_url: TOKEN_URL.into(),
        client_id: client_id.trim().into(),
        client_secret: Some(client_secret.trim().into()).filter(|s: &String| !s.is_empty()),
        scopes: format!("openid email {SCOPE_GMAIL} {SCOPE_CALENDAR}"),
        // A refresh token, and the consent page every time (so a new grant always comes with one).
        extra: vec![("access_type".into(), "offline".into()), ("prompt".into(), "consent".into())],
        ..Default::default()
    }
}

pub fn client_id_ok(id: &str) -> bool {
    let id = id.trim();
    id.len() < 200 && id.ends_with(".apps.googleusercontent.com") && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.' || c == '_')
}

/// What Google granted: (Gmail, Calendar). The consent page lets the user untick either.
pub fn granted(scope: &str) -> (bool, bool) {
    let has = |s: &str| scope.split_whitespace().any(|x| x == s);
    (has(SCOPE_GMAIL), has(SCOPE_CALENDAR))
}

/// The client and, once connected, the tokens (the credential store's `google` entry).
#[derive(Clone, Debug, PartialEq)]
pub struct Account {
    pub client: oauth::Client,
    pub tokens: Option<Tokens>,
}

impl Account {
    fn to_json(&self) -> String {
        let tokens = self.tokens.as_ref().and_then(|t| serde_json::from_str::<Value>(&t.to_json()).ok());
        json!({ "client": self.client.to_json(), "tokens": tokens }).to_string()
    }

    fn from_json(s: &str) -> Option<Account> {
        let v: Value = serde_json::from_str(s).ok()?;
        Some(Account { client: oauth::Client::from_json(&v["client"])?, tokens: v["tokens"].is_object().then(|| Tokens::from_json(&v["tokens"].to_string())).flatten() })
    }
}

/// What the browser remembers between calls: label names, each message's labels as last seen
/// (for undo), and the drafts and events it has seen (to say who a send or a change reaches).
#[derive(Default)]
pub struct State {
    pub labels: Option<Vec<Label>>,
    pub known: HashMap<String, Vec<String>>,
    pub drafts: HashMap<String, DraftSeen>,
    pub events: HashMap<String, calendar::Seen>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DraftSeen {
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub subject: String,
}

/// Puts back what a `gmail_modify` changed: (message ids, change) for each group.
#[derive(Clone, Debug, PartialEq)]
pub struct Inverse(pub Vec<(Vec<String>, Change)>);

/// A call that worked: what the model gets (before fencing), what the step says, and its undo.
#[derive(Debug)]
pub struct Done {
    pub output: String,
    pub summary: String,
    pub undo: Option<Inverse>,
}

/// Where the account is kept: the credential store, or (tests) memory.
#[derive(Clone)]
enum Store {
    Creds(String),
    #[cfg(test)]
    Memory(Arc<Mutex<Option<String>>>),
}

impl Store {
    fn load(&self) -> Option<String> {
        match self {
            Store::Creds(name) => creds::load(name),
            #[cfg(test)]
            Store::Memory(m) => m.lock().unwrap().clone(),
        }
    }

    fn save(&self, text: &str) -> Result<(), String> {
        match self {
            Store::Creds(name) => creds::save(name, text),
            #[cfg(test)]
            Store::Memory(m) => Ok(*m.lock().unwrap() = Some(text.to_string())),
        }
    }
}

/// One Google account's connection: where the APIs are, where its secret is kept, and what's
/// shared by every call (the quota, the state). Tests point one at a fake server.
#[derive(Clone)]
pub struct Session {
    store: Store,
    /// Its refreshes take turns under this name.
    account: String,
    gmail: String,
    calendar: String,
    revoke: String,
    bucket: Arc<Mutex<Bucket>>,
    pub state: Arc<Mutex<State>>,
    backoff: Duration,
}

fn ok_json(v: Value) -> String {
    serde_json::to_string_pretty(&v).unwrap_or_default()
}

impl Session {
    /// The real one.
    pub fn google() -> Session {
        static SHARED: OnceLock<(Arc<Mutex<Bucket>>, Arc<Mutex<State>>)> = OnceLock::new();
        let (bucket, state) = SHARED.get_or_init(Default::default).clone();
        Session {
            store: Store::Creds(creds::GOOGLE.into()),
            account: creds::GOOGLE.into(),
            gmail: GMAIL_URL.into(),
            calendar: CALENDAR_URL.into(),
            revoke: REVOKE_URL.into(),
            bucket,
            state,
            backoff: Duration::from_secs(1),
        }
    }

    pub fn account(&self) -> Option<Account> {
        self.store.load().and_then(|s| Account::from_json(&s))
    }

    fn save(&self, a: &Account) -> Result<(), String> {
        self.store.save(&a.to_json()).map_err(|e| format!("Couldn't save the Google sign-in: {e}"))
    }

    /// The panel's view: whether a client is set up, and who's connected with what.
    pub fn summary(&self) -> Value {
        let a = self.account();
        let tokens = a.as_ref().and_then(|a| a.tokens.as_ref());
        let (g, c) = tokens.map_or((false, false), |t| granted(&t.scope));
        let what: Vec<&str> = [(g, "Gmail"), (c, "Calendar")].into_iter().filter(|(on, _)| *on).map(|(_, n)| n).collect();
        json!({ "clientSet": a.is_some(), "connected": tokens.is_some(), "account": tokens.map(|t| t.email.clone()).unwrap_or_default(), "granted": what })
    }

    /// Set up the user's client. Any earlier sign-in is forgotten (its tokens, returned to be
    /// revoked, belong to the old client).
    pub fn set_client(&self, client_id: &str, client_secret: &str) -> Result<Option<Tokens>, String> {
        if !client_id_ok(client_id) {
            return Err("The client ID ends with .apps.googleusercontent.com. Copy it from the client you made.".into());
        }
        if client_secret.trim().is_empty() {
            return Err("Paste the client secret too.".into());
        }
        let old = self.forget();
        self.save(&Account { client: client(client_id, client_secret), tokens: None })?;
        Ok(old)
    }

    /// Forget the sign-in here (keeping the client); its tokens are returned to be revoked.
    pub fn forget(&self) -> Option<Tokens> {
        let mut a = self.account()?;
        let tokens = a.tokens.take();
        if tokens.is_some() {
            let _ = self.save(&a);
        }
        *self.state.lock().unwrap_or_else(|e| e.into_inner()) = State::default();
        tokens
    }

    /// Tell Google to end the sign-in (a worker thread: it waits on the network).
    pub fn revoke(&self, t: &Tokens) -> Result<(), String> {
        let token = if t.refresh.is_empty() { &t.access } else { &t.refresh };
        let (status, _) = http::post_form(&self.revoke, &[("token", token)])?;
        // 400 means it was already invalid.
        if status == 200 || status == 400 { Ok(()) } else { Err(format!("Google answered {status}.")) }
    }

    /// The access token, renewed if it's due (or `renew`: Google turned it down).
    fn access(&self, renew: bool) -> Result<String, ApiError> {
        let account = self.account().ok_or(ApiError::SignedOut)?;
        let mut tokens = account.tokens.clone().ok_or(ApiError::SignedOut)?;
        if !renew && !tokens.needs_refresh() {
            return Ok(tokens.access);
        }
        if renew {
            tokens.expires_at = 0;
        }
        let load = || self.account().and_then(|a| a.tokens);
        let save = |t: &Tokens| {
            let _ = self.save(&Account { client: account.client.clone(), tokens: Some(t.clone()) });
        };
        match oauth::refresh_shared(&self.account, &tokens, load, save, |t| oauth::refresh_with(&account.client, t)) {
            Ok(t) => Ok(t.access),
            Err(RefreshError::SignedOut) => Err(ApiError::SignedOut),
            Err(RefreshError::Failed(m)) => Err(ApiError::Net(format!("couldn't renew the sign-in ({m})"))),
        }
    }

    pub fn api(&self, cancel: Option<Arc<AtomicBool>>) -> Api {
        let me = self.clone();
        let mut api = Api::new(&self.gmail, &self.calendar, move |renew| me.access(renew), self.bucket.clone(), cancel);
        api.backoff = self.backoff;
        api
    }

    /// The tools to offer, by what Google granted. Not connected: it needs a sign-in.
    pub fn list(&self) -> Result<Vec<Value>, Failure> {
        let tokens = self.account().and_then(|a| a.tokens).ok_or(Failure::SignIn(String::new()))?;
        if tokens.needs_refresh() && self.access(false) == Err(ApiError::SignedOut) {
            return Err(Failure::SignIn(String::new()));
        }
        match granted(&tokens.scope) {
            (false, false) => Err(Failure::Failed("Google didn't grant Gmail or Calendar. Connect again and allow them.".into())),
            (g, c) => Ok(tools(g, c)),
        }
    }

    /// Sign in on Google's page (`page` opens it), then keep the tokens.
    pub fn sign_in(&self, cancel: &Arc<AtomicBool>, page: impl FnOnce(String)) -> Result<(), String> {
        let account = self.account().ok_or("Set up your Google OAuth client first.")?;
        // Google takes any port on 127.0.0.1 for a desktop client, with no path.
        let lb = oauth::listen(0, "")?;
        let pending = oauth::begin_with(account.client.clone(), lb);
        page(pending.url.clone());
        let tokens = pending.finish(cancel)?;
        if granted(&tokens.scope) == (false, false) {
            return Err("Google didn't grant Gmail or Calendar. Try again and tick them on Google's page.".into());
        }
        *self.state.lock().unwrap_or_else(|e| e.into_inner()) = State::default();
        self.save(&Account { client: account.client, tokens: Some(tokens) })
    }

    /// A call from the chat: what the model gets, whether it failed, what the step says, and
    /// how to undo it.
    pub fn call(&self, spec: &ToolSpec, input: &Value, cancel: Arc<AtomicBool>) -> (ToolOutput, bool, Option<String>, Option<Inverse>) {
        let api = self.api(Some(cancel));
        match run(&api, &self.state, &spec.tool, input) {
            Ok(done) => {
                let mut text = done.output;
                if text.chars().count() > RESULT_MAX {
                    text = text.chars().take(RESULT_MAX).collect::<String>() + "\n… (cut: ask for fewer)";
                }
                (ToolOutput::Text(fence(NAME, &spec.title, &text)), false, Some(done.summary), done.undo)
            }
            Err(e) => (ToolOutput::Text(e), true, None, None),
        }
    }

    /// Run an undo (the step's Undo button).
    pub fn undo(&self, inv: &Inverse) -> Result<(), String> {
        let api = self.api(None);
        for (ids, change) in &inv.0 {
            modify(&api, &self.state, ids, change).map_err(|e| e.message())?;
        }
        Ok(())
    }
}

// ------------------------------------------------------------------ tools

fn tool(name: &str, title: &str, description: &str, properties: Value, required: &[&str], read_only: bool, destructive: bool) -> Value {
    json!({
        "name": name, "title": title, "description": description,
        "inputSchema": { "type": "object", "properties": properties, "required": required },
        "annotations": { "readOnlyHint": read_only, "destructiveHint": destructive },
    })
}

fn string(description: &str) -> Value {
    json!({ "type": "string", "description": description })
}

fn strings(description: &str) -> Value {
    json!({ "type": "array", "items": { "type": "string" }, "description": description })
}

fn flag(description: &str) -> Value {
    json!({ "type": "boolean", "description": description })
}

/// The tools, as a server would list them, for what Google granted.
pub fn tools(gmail: bool, calendar: bool) -> Vec<Value> {
    let mut out = Vec::new();
    if gmail {
        out.extend([
            tool("gmail_search", "Searching mail",
                "Search the user's Gmail with Gmail's search syntax (from:, to:, subject:, label:, is:unread, in:inbox, newer_than:7d, after:2026/12/01, has:attachment). Returns each email's id, thread_id, from, to, subject, date and labels (by name), and a snippet when max is 50 or less. If more is true, pass page to get the next ones.",
                json!({ "query": string("Gmail search, as typed in Gmail's search box"), "max": { "type": "integer", "minimum": 1, "maximum": SEARCH_MAX, "description": "How many (default 50, at most 200)" }, "page": string("From an earlier result's page, for the next ones") }),
                &["query"], true, false),
            tool("gmail_read", "Reading an email", "Read one email: its headers, its text (plain text) and its attachments' names.",
                json!({ "id": string("The email's id, from gmail_search") }), &["id"], true, false),
            tool("gmail_labels", "Reading labels",
                "List the user's labels by name. Gmail's own (INBOX, UNREAD, STARRED, IMPORTANT) change only through gmail_modify's archive, mark_read, star and important.",
                json!({}), &[], true, false),
            tool("gmail_create_label", "Making a label", "Make a label (nested with a slash, like Work/Clients). If it exists already, nothing changes.",
                json!({ "name": string("The label's name") }), &["name"], false, false),
            tool("gmail_modify", "Changing emails",
                "Change many emails at once (up to 1000 per call): add or remove labels by name (labels to add that don't exist are made), archive (true takes them out of the inbox, false puts them back), mark_read, star, important. Put every email that gets the same change in one call. The user can undo it. Deleting, trashing and marking as spam aren't possible.",
                json!({
                    "ids": { "type": "array", "items": { "type": "string" }, "minItems": 1, "maxItems": gmail::MODIFY_MAX, "description": "Email ids from gmail_search" },
                    "add": strings("Label names to add"), "remove": strings("Label names to remove"),
                    "archive": flag("true: out of the inbox; false: back in it"), "mark_read": flag("true: read; false: unread"),
                    "star": flag("true: starred; false: not"), "important": flag("true: important; false: not"),
                }),
                &["ids"], false, false),
            tool("gmail_draft", "Writing a draft",
                "Write a plain-text draft. Nothing is sent: gmail_send_draft sends it, after the user agrees. With reply_to (an email's id) it answers that email in its thread, to its sender unless to is given.",
                json!({ "to": strings("Email addresses"), "cc": strings("Email addresses"), "subject": string("Subject (for a reply, Re: and the original's)"), "body": string("The text"), "reply_to": string("The id of the email this answers") }),
                &["body"], true, false),
            tool("gmail_send_draft", "Sending an email", "Send a draft written with gmail_draft. The user is asked every time, with its recipients.",
                json!({ "draft_id": string("From gmail_draft") }), &["draft_id"], false, true),
        ]);
    }
    if calendar {
        let time = "An RFC 3339 time with its offset, like 2026-12-08T10:00:00+01:00";
        let when = "An RFC 3339 time with its offset, or a day (2026-12-08) for an all-day event";
        out.extend([
            tool("calendar_events", "Reading the calendar", "List events on the user's main calendar from one time to another, optionally only those matching query.",
                json!({ "from": string(time), "to": string(time), "query": string("Text the events contain") }), &["from", "to"], true, false),
            tool("calendar_create_event", "Adding an event", "Add an event to the user's main calendar. Attendees get an invitation. The user is asked every time.",
                json!({ "summary": string("Its title"), "start": string(when), "end": string(when), "attendees": strings("Email addresses to invite"), "location": string("Where"), "description": string("Notes") }),
                &["summary", "start", "end"], false, false),
            tool("calendar_update_event", "Changing an event",
                "Change an event listed with calendar_events: only the fields given change, and attendees replaces the guest list. Guests are told. The user is asked every time.",
                json!({ "id": string("The event's id, from calendar_events"), "summary": string("Its title"), "start": string(when), "end": string(when), "attendees": strings("Every guest's email address"), "location": string("Where"), "description": string("Notes") }),
                &["id"], false, false),
        ]);
    }
    out
}

/// Tools the user is asked about every time, whatever they allowed for the chat.
pub fn asks_every(tool: &str) -> bool {
    matches!(tool, "gmail_send_draft" | "calendar_create_event" | "calendar_update_event")
}

/// What a call does, as the question says it; None for calls the usual description fits. An
/// error when the user couldn't be told who it reaches (the call doesn't run).
pub fn describe(tool: &str, input: &Value, st: &State) -> Option<Result<String, String>> {
    let s = |k: &str| input[k].as_str().unwrap_or_default().trim().to_string();
    Some(match tool {
        "gmail_modify" => Ok(gmail::describe_modify(st.labels.as_deref(), input)),
        "gmail_create_label" => Ok(format!("Make the label “{}”", short(&s("name"), 80))),
        "gmail_send_draft" => match st.drafts.get(&s("draft_id")) {
            Some(d) => {
                let cc = if d.cc.is_empty() { String::new() } else { format!(", copying {}", d.cc.join(", ")) };
                Ok(format!("Send “{}” to {}{cc}", short(&d.subject, 80), d.to.join(", ")))
            }
            None => Err("Only drafts written with gmail_draft can be sent from here. Write it with gmail_draft first.".into()),
        },
        "calendar_create_event" => Ok(calendar::describe_create(input)),
        "calendar_update_event" => match st.events.get(&s("id")) {
            Some(was) => Ok(calendar::describe_update(input, was)),
            None => Err("List the event with calendar_events first (so the user can see who the change reaches).".into()),
        },
        _ => return None,
    })
}

// ------------------------------------------------------------------ calls

fn lock(st: &Mutex<State>) -> std::sync::MutexGuard<'_, State> {
    st.lock().unwrap_or_else(|e| e.into_inner())
}

fn text(input: &Value, k: &str) -> String {
    input[k].as_str().unwrap_or_default().trim().to_string()
}

fn list(input: &Value, k: &str) -> Vec<String> {
    input[k].as_array().into_iter().flatten().filter_map(Value::as_str).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
}

/// Run a tool. Errors are for the model.
pub fn run(api: &Api, st: &Mutex<State>, tool: &str, input: &Value) -> Result<Done, String> {
    let r = match tool {
        "gmail_search" => search(api, st, input),
        "gmail_read" => read(api, st, input),
        "gmail_labels" => labels(api, st, true).map(|l| {
            let mut names: Vec<&str> = l.iter().filter(|l| !l.system).map(|l| l.name.as_str()).collect();
            names.sort_by_key(|n| n.to_lowercase());
            let n = names.len();
            Done { output: ok_json(json!({ "labels": names, "gmail": ["INBOX", "UNREAD", "STARRED", "IMPORTANT"] })), summary: format!("{n} label{}", if n == 1 { "" } else { "s" }), undo: None }
        }),
        "gmail_create_label" => create_label(api, st, input),
        "gmail_modify" => change(api, st, input),
        "gmail_draft" => draft(api, st, input),
        "gmail_send_draft" => send_draft(api, st, input),
        "calendar_events" => events(api, st, input),
        "calendar_create_event" | "calendar_update_event" => save_event(api, st, input, tool == "calendar_create_event"),
        other => return Err(format!("There's no Google tool called {other}.")),
    };
    r.map_err(|e| match e {
        Failed::Api(e) => e.message(),
        Failed::Input(m) => m,
    })
}

enum Failed {
    Api(ApiError),
    Input(String),
}

impl From<ApiError> for Failed {
    fn from(e: ApiError) -> Self {
        Failed::Api(e)
    }
}

impl From<String> for Failed {
    fn from(m: String) -> Self {
        Failed::Input(m)
    }
}

impl From<&str> for Failed {
    fn from(m: &str) -> Self {
        Failed::Input(m.into())
    }
}

fn me(api: &Api) -> String {
    format!("{}/gmail/v1/users/me", api.gmail)
}

/// The user's labels: the ones seen before unless `fresh`.
fn labels(api: &Api, st: &Mutex<State>, fresh: bool) -> Result<Vec<Label>, Failed> {
    if !fresh {
        if let Some(l) = lock(st).labels.clone() {
            return Ok(l);
        }
    }
    let l = gmail::labels_from(&api.json("GET", &format!("{}/labels", me(api)), None, 1.0)?);
    lock(st).labels = Some(l.clone());
    Ok(l)
}

/// Fetch messages by id (`format` and its quota cost), in batches. Unknown ids are errors.
fn messages(api: &Api, ids: &[String], query: &str, units: f64) -> Result<Vec<Value>, Failed> {
    let paths: Vec<String> = ids.iter().map(|id| format!("/gmail/v1/users/me/messages/{}?{query}", http::encode(id))).collect();
    let mut out = Vec::new();
    for (id, r) in ids.iter().zip(api.batch_get(&paths, units)?) {
        match r {
            Ok(m) => out.push(m),
            Err(ApiError::NotFound) => return Err(Failed::Input(format!("There's no email with id {id}."))),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(out)
}

fn remember(st: &Mutex<State>, m: &Value) {
    if let (Some(id), Some(l)) = (m["id"].as_str(), m["labelIds"].as_array()) {
        lock(st).known.insert(id.to_string(), l.iter().filter_map(|x| x.as_str().map(str::to_string)).collect());
    }
}

fn search(api: &Api, st: &Mutex<State>, input: &Value) -> Result<Done, Failed> {
    let query = text(input, "query");
    let max = input["max"].as_u64().unwrap_or(SEARCH_DEFAULT).clamp(1, SEARCH_MAX) as usize;
    let mut page = Some(text(input, "page")).filter(|p| !p.is_empty());
    let mut ids: Vec<String> = Vec::new();
    // Google may answer with fewer than asked: go on to the next page until there are enough.
    let next = loop {
        let mut url = format!("{}/messages?q={}&maxResults={}", me(api), http::encode(&query), max - ids.len());
        if let Some(p) = &page {
            url.push_str(&format!("&pageToken={}", http::encode(p)));
        }
        let v = api.json("GET", &url, None, 5.0)?;
        ids.extend(v["messages"].as_array().into_iter().flatten().filter_map(|m| m["id"].as_str().map(str::to_string)));
        page = v["nextPageToken"].as_str().map(str::to_string);
        if ids.len() >= max || page.is_none() {
            break page;
        }
    };
    ids.truncate(max);
    let found = messages(api, &ids, "format=metadata&metadataHeaders=From&metadataHeaders=To&metadataHeaders=Subject&metadataHeaders=Date", 20.0)?;
    let mut l = labels(api, st, false)?;
    let unknown = |l: &[Label]| found.iter().flat_map(|m| m["labelIds"].as_array().into_iter().flatten()).filter_map(Value::as_str).any(|id| !l.iter().any(|x| x.id == id));
    if unknown(&l) {
        l = labels(api, st, true)?;
    }
    for m in &found {
        remember(st, m);
    }
    let items: Vec<Value> = found.iter().map(|m| gmail::item(m, &l, max <= SNIPPETS_UP_TO)).collect();
    let n = items.len();
    let mut out = json!({ "emails": items, "more": next.is_some() });
    if let Some(p) = next {
        out["page"] = json!(p);
    }
    Ok(Done { output: ok_json(out), summary: format!("{n} email{}", if n == 1 { "" } else { "s" }), undo: None })
}

fn read(api: &Api, st: &Mutex<State>, input: &Value) -> Result<Done, Failed> {
    let id = text(input, "id");
    let m = api.json("GET", &format!("{}/messages/{}?format=full", me(api), http::encode(&id)), None, 60.0).map_err(|e| match e {
        ApiError::NotFound => Failed::Input(format!("There's no email with id {id}.")),
        e => e.into(),
    })?;
    remember(st, &m);
    let l = labels(api, st, false)?;
    let (mut body, files) = gmail::body(&m["payload"]);
    if body.chars().count() > BODY_MAX {
        body = body.chars().take(BODY_MAX).collect::<String>() + "\n… (cut)";
    }
    let mut head = String::new();
    for h in ["From", "To", "Cc", "Date", "Subject"] {
        let v = gmail::header(&m, h);
        if !v.is_empty() {
            head.push_str(&format!("{h}: {v}\n"));
        }
    }
    let names: Vec<String> = m["labelIds"].as_array().into_iter().flatten().filter_map(Value::as_str).map(|id| gmail::label_name(&l, id)).collect();
    head.push_str(&format!("Labels: {}\n", names.join(", ")));
    if !files.is_empty() {
        let list: Vec<String> = files.iter().map(|(n, size)| format!("{n} ({} KB)", size.div_ceil(1024))).collect();
        head.push_str(&format!("Attachments: {}\n", list.join(", ")));
    }
    let subject = gmail::header(&m, "Subject");
    Ok(Done { output: format!("{head}\n{body}"), summary: format!("“{}”", short(subject, 60)), undo: None })
}

/// Make the labels named that don't exist yet; returns all of them.
fn ensure_labels(api: &Api, st: &Mutex<State>, names: &[String]) -> Result<Vec<Label>, Failed> {
    let mut out = Vec::new();
    for name in names {
        let have = labels(api, st, false)?;
        if let Some(l) = gmail::user_label(&have, name) {
            out.push(l.clone());
            continue;
        }
        let body = json!({ "name": name, "labelListVisibility": "labelShow", "messageListVisibility": "show" });
        match api.json("POST", &format!("{}/labels", me(api)), Some(&body), 5.0) {
            Ok(v) => {
                let l = Label { id: v["id"].as_str().unwrap_or_default().to_string(), name: v["name"].as_str().unwrap_or(name).to_string(), system: false };
                lock(st).labels.get_or_insert_with(Vec::new).push(l.clone());
                out.push(l);
            }
            // Made meanwhile (or by another name that Gmail counts as the same).
            Err(ApiError::Status(409, _)) => {
                let fresh = labels(api, st, true)?;
                out.push(gmail::user_label(&fresh, name).cloned().ok_or_else(|| format!("Gmail says the label “{name}” conflicts with another one."))?);
            }
            Err(e) => return Err(e.into()),
        }
    }
    Ok(out)
}

fn create_label(api: &Api, st: &Mutex<State>, input: &Value) -> Result<Done, Failed> {
    let name = text(input, "name");
    let have = labels(api, st, false)?;
    let plan = gmail::plan(&have, &json!({ "add": [name] }))?;
    let existed = plan.create.is_empty();
    let made = ensure_labels(api, st, &[name.clone()])?;
    let name = made.first().map(|l| l.name.clone()).unwrap_or(name);
    let out = json!({ "name": name, "created": !existed });
    Ok(Done { output: ok_json(out), summary: format!("“{}”{}", short(&name, 60), if existed { " (already there)" } else { "" }), undo: None })
}

/// Change `ids` (each one's labels are known), keeping what's known up to date.
fn modify(api: &Api, st: &Mutex<State>, ids: &[String], change: &Change) -> Result<(), ApiError> {
    let mut done = 0;
    for body in gmail::modify_bodies(ids, change) {
        api.json("POST", &format!("{}/messages/batchModify", me(api)), Some(&body), 50.0)?;
        let mut s = lock(st);
        for id in &ids[done..done + body["ids"].as_array().map_or(0, Vec::len)] {
            if let Some(labels) = s.known.get_mut(id) {
                gmail::apply(labels, change);
            }
        }
        done += body["ids"].as_array().map_or(0, Vec::len);
    }
    Ok(())
}

fn change(api: &Api, st: &Mutex<State>, input: &Value) -> Result<Done, Failed> {
    let mut ids: Vec<String> = Vec::new();
    for id in list(input, "ids") {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    if ids.is_empty() {
        return Err("Give the emails' ids (from gmail_search).".into());
    }
    if ids.len() > gmail::MODIFY_MAX {
        return Err(format!("At most {} emails in one call.", gmail::MODIFY_MAX).into());
    }
    let mut have = labels(api, st, false)?;
    let plan = match gmail::plan(&have, input) {
        // A label made since they were read?
        Err(e) if e.starts_with("There's no label") => {
            have = labels(api, st, true)?;
            gmail::plan(&have, input)?
        }
        r => r?,
    };
    let mut change = plan.change;
    for l in ensure_labels(api, st, &plan.create)? {
        change.add.push(l.id);
    }
    // Each email's labels before, for the undo.
    let unknown: Vec<String> = ids.iter().filter(|id| !lock(st).known.contains_key(*id)).cloned().collect();
    for m in messages(api, &unknown, "format=minimal", 20.0)? {
        remember(st, &m);
    }
    let before: HashMap<String, Vec<String>> = {
        let s = lock(st);
        ids.iter().filter_map(|id| Some((id.clone(), s.known.get(id)?.clone()))).collect()
    };
    let back = gmail::inverse(&before, &ids, &change);
    modify(api, st, &ids, &change)?;
    let changed: usize = back.iter().map(|(ids, _)| ids.len()).sum();
    let what = gmail::describe_modify(Some(&have), input);
    let summary = format!("{changed} email{} changed", if changed == 1 { "" } else { "s" });
    let output = format!("Done: {what}. {changed} of {} emails changed (the others already were); the user can undo it.", ids.len());
    Ok(Done { output, summary, undo: (!back.is_empty()).then_some(Inverse(back)) })
}

fn draft(api: &Api, st: &Mutex<State>, input: &Value) -> Result<Done, Failed> {
    let mut d = gmail::Draft { to: list(input, "to"), cc: list(input, "cc"), subject: text(input, "subject"), body: input["body"].as_str().unwrap_or_default().to_string(), ..Default::default() };
    let mut thread = None;
    let reply_to = text(input, "reply_to");
    if !reply_to.is_empty() {
        let q = "format=metadata&metadataHeaders=From&metadataHeaders=Reply-To&metadataHeaders=Subject&metadataHeaders=Message-ID&metadataHeaders=References";
        let m = api.json("GET", &format!("{}/messages/{}?{q}", me(api), http::encode(&reply_to)), None, 20.0).map_err(|e| match e {
            ApiError::NotFound => Failed::Input(format!("There's no email with id {reply_to}.")),
            e => e.into(),
        })?;
        thread = m["threadId"].as_str().map(str::to_string);
        if d.to.is_empty() {
            let from = Some(gmail::header(&m, "Reply-To")).filter(|s| !s.is_empty()).unwrap_or(gmail::header(&m, "From"));
            d.to = gmail::addresses(from);
        }
        if d.subject.is_empty() {
            let s = gmail::header(&m, "Subject");
            d.subject = if s.to_ascii_lowercase().starts_with("re:") { s.to_string() } else { format!("Re: {s}") };
        }
        d.in_reply_to = gmail::header(&m, "Message-ID").to_string();
        d.references = gmail::header(&m, "References").to_string();
    }
    if d.to.is_empty() {
        return Err("Say who it's to.".into());
    }
    for a in d.to.iter().chain(&d.cc) {
        if gmail::address(a).is_none() {
            return Err(format!("“{}” isn't an email address.", short(a, 60)).into());
        }
    }
    let mut message = json!({ "raw": gmail::raw(&d) });
    if let Some(t) = &thread {
        message["threadId"] = json!(t);
    }
    let v = api.json("POST", &format!("{}/drafts", me(api)), Some(&json!({ "message": message })), 10.0)?;
    let id = v["id"].as_str().ok_or("Gmail didn't say which draft it made.")?.to_string();
    let seen = DraftSeen { to: gmail::addresses(&d.to.join(",")), cc: gmail::addresses(&d.cc.join(",")), subject: d.subject.clone() };
    lock(st).drafts.insert(id.clone(), seen.clone());
    let out = json!({ "draft_id": id, "to": seen.to, "cc": seen.cc, "subject": d.subject });
    Ok(Done { output: ok_json(out), summary: format!("to {} — “{}”", seen.to.join(", "), short(&d.subject, 60)), undo: None })
}

fn send_draft(api: &Api, st: &Mutex<State>, input: &Value) -> Result<Done, Failed> {
    let id = text(input, "draft_id");
    let seen = lock(st).drafts.get(&id).cloned().ok_or("Only drafts written with gmail_draft can be sent from here.")?;
    // Who it goes to now: the draft may have been changed in Gmail since.
    let d = api.json("GET", &format!("{}/drafts/{}?format=metadata", me(api), http::encode(&id)), None, 20.0)?;
    let m = &d["message"];
    if gmail::addresses(gmail::header(m, "To")) != seen.to || gmail::addresses(gmail::header(m, "Cc")) != seen.cc || !gmail::header(m, "Bcc").is_empty() {
        lock(st).drafts.remove(&id);
        return Err("The draft's recipients changed since it was written, so it wasn't sent. Write it again with gmail_draft.".into());
    }
    let v = api.json("POST", &format!("{}/drafts/send", me(api)), Some(&json!({ "id": id })), 100.0)?;
    lock(st).drafts.remove(&id);
    let out = json!({ "sent": true, "id": v["id"], "thread_id": v["threadId"] });
    Ok(Done { output: ok_json(out), summary: format!("sent to {}", seen.to.join(", ")), undo: None })
}

fn events(api: &Api, st: &Mutex<State>, input: &Value) -> Result<Done, Failed> {
    let bad = |k: &str| format!("{k} should be a time like 2026-12-08T00:00:00+01:00 (with its offset).");
    let from = calendar::date_time(&text(input, "from")).ok_or_else(|| bad("from"))?;
    let to = calendar::date_time(&text(input, "to")).ok_or_else(|| bad("to"))?;
    let query = text(input, "query");
    let mut items = Vec::new();
    let mut page: Option<String> = None;
    let more = loop {
        let mut url = format!(
            "{}/calendars/primary/events?timeMin={}&timeMax={}&singleEvents=true&orderBy=startTime&maxResults=250",
            api.calendar,
            http::encode(&from),
            http::encode(&to)
        );
        if !query.is_empty() {
            url.push_str(&format!("&q={}", http::encode(&query)));
        }
        if let Some(p) = &page {
            url.push_str(&format!("&pageToken={}", http::encode(p)));
        }
        let v = api.json("GET", &url, None, 0.0)?;
        let mut s = lock(st);
        for e in v["items"].as_array().into_iter().flatten() {
            if let Some(id) = e["id"].as_str() {
                s.events.insert(id.to_string(), calendar::seen(e));
            }
            items.push(calendar::item(e));
        }
        page = v["nextPageToken"].as_str().map(str::to_string);
        if page.is_none() || items.len() >= EVENTS_MAX {
            break page.is_some();
        }
    };
    items.truncate(EVENTS_MAX);
    let n = items.len();
    Ok(Done { output: ok_json(json!({ "events": items, "more": more })), summary: format!("{n} event{}", if n == 1 { "" } else { "s" }), undo: None })
}

fn save_event(api: &Api, st: &Mutex<State>, input: &Value, new: bool) -> Result<Done, Failed> {
    let body = calendar::event_body(input, new)?;
    let id = text(input, "id");
    let url = if new {
        format!("{}/calendars/primary/events?sendUpdates=all", api.calendar)
    } else {
        if !lock(st).events.contains_key(&id) {
            return Err("List the event with calendar_events first.".into());
        }
        format!("{}/calendars/primary/events/{}?sendUpdates=all", api.calendar, http::encode(&id))
    };
    let e = api.json(if new { "POST" } else { "PATCH" }, &url, Some(&body), 0.0)?;
    if let Some(eid) = e["id"].as_str() {
        lock(st).events.insert(eid.to_string(), calendar::seen(&e));
    }
    let summary = format!("“{}”", short(e["summary"].as_str().unwrap_or_default(), 60));
    Ok(Done { output: ok_json(calendar::item(&e)), summary, undo: None })
}

#[cfg(test)]
pub mod tests {
    use std::{
        io::{BufRead, BufReader},
        process::{Child, Command, Stdio as Pipe},
    };

    use super::*;
    use crate::agent::mcp::{self, stdio};

    /// The fake Google (ended when dropped) and a session pointed at it, which keeps the
    /// account in memory (never in the credential store).
    pub struct Fake {
        child: Child,
        pub url: String,
        pub session: Session,
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    impl Fake {
        pub fn start(flags: &[&str]) -> Option<Fake> {
            let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/google/server.mjs");
            let node = stdio::resolve("node", &stdio::search_path(), &if cfg!(windows) { vec![".exe".into()] } else { vec![] })?;
            let mut child = Command::new(node).arg(script).args(flags).stdin(Pipe::piped()).stdout(Pipe::piped()).stderr(Pipe::null()).spawn().ok()?;
            let mut line = String::new();
            BufReader::new(child.stdout.as_mut()?).read_line(&mut line).ok()?;
            let url = format!("http://127.0.0.1:{}", line.trim().strip_prefix("PORT ")?);
            let session = Session {
                store: Store::Memory(Arc::default()),
                account: format!("test-google-{}", oauth::random_token(6)),
                gmail: url.clone(),
                calendar: format!("{url}/calendar/v3"),
                revoke: format!("{url}/revoke"),
                bucket: Arc::default(),
                state: Arc::default(),
                backoff: Duration::from_millis(5),
            };
            Some(Fake { child, url, session })
        }

        fn client(&self) -> oauth::Client {
            oauth::Client { authorize_url: format!("{}/authorize", self.url), token_url: format!("{}/token", self.url), ..client("1-x.apps.googleusercontent.com", "shh") }
        }

        /// Connected, with an access token that's due (so the first call renews it).
        pub fn connect(&self) {
            let tokens = Tokens {
                access: "stale".into(),
                refresh: "rt-1".into(),
                expires_at: 1,
                scope: format!("openid {SCOPE_GMAIL} {SCOPE_CALENDAR}"),
                id_token: String::new(),
                client_id: "1-x.apps.googleusercontent.com".into(),
                email: "tester@example.com".into(),
            };
            self.session.save(&Account { client: self.client(), tokens: Some(tokens) }).unwrap();
        }

        pub fn get(&self, path: &str) -> Value {
            serde_json::from_str(&http::get(&format!("{}{path}", self.url), &[]).unwrap().1).unwrap()
        }

        pub fn set(&self, v: Value) {
            crate::agent::http::agent().post(format!("{}/_set", self.url)).send(v.to_string()).unwrap();
        }

        fn run(&self, tool: &str, input: Value) -> Result<Done, String> {
            run(&self.session.api(None), &self.session.state, tool, &input)
        }
    }

    fn output(d: &Done) -> Value {
        serde_json::from_str(&d.output).unwrap()
    }

    #[test]
    fn tools_follow_what_google_granted() {
        let names = |t: Vec<Value>| t.iter().map(|t| t["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!(names(tools(true, false)).len(), 7);
        assert!(names(tools(false, true)).iter().all(|n| n.starts_with("calendar_")));
        assert_eq!(granted(&format!("openid {SCOPE_CALENDAR}")), (false, true));
        // As specs: reads run, sending is destructive, the rest asks.
        let (specs, skipped) = mcp::parse_tools(ID, NAME, &tools(true, true));
        assert!(skipped.is_empty());
        let spec = |n: &str| specs.iter().find(|s| s.tool == n).unwrap();
        assert!(spec("gmail_search").read_only && spec("gmail_draft").read_only && spec("calendar_events").read_only);
        assert!(!spec("gmail_modify").read_only && !spec("gmail_modify").destructive);
        assert!(spec("gmail_send_draft").destructive);
        assert!(asks_every("calendar_create_event") && !asks_every("gmail_modify"));
        // Every schema is one the providers take.
        for s in &specs {
            assert_eq!(s.schema["additionalProperties"], false, "{}", s.tool);
        }
        assert!(client_id_ok("123-abc.apps.googleusercontent.com"));
        assert!(!client_id_ok("123-abc.example.com"));
        let c = client("1-x.apps.googleusercontent.com", "shh");
        assert_eq!(c.extra, [("access_type".to_string(), "offline".to_string()), ("prompt".to_string(), "consent".to_string())]);
        assert!(c.scopes.contains(SCOPE_GMAIL) && c.scopes.contains(SCOPE_CALENDAR));
    }

    #[test]
    fn questions_say_who_a_send_or_a_change_reaches() {
        let mut st = State::default();
        assert!(describe("gmail_search", &json!({}), &st).is_none());
        assert!(describe("gmail_send_draft", &json!({ "draft_id": "d1" }), &st).unwrap().is_err(), "a draft it didn't write");
        st.drafts.insert("d1".into(), DraftSeen { to: vec!["ann@example.com".into()], cc: vec!["bo@example.com".into()], subject: "Hi".into() });
        assert_eq!(describe("gmail_send_draft", &json!({ "draft_id": "d1" }), &st).unwrap().unwrap(), "Send “Hi” to ann@example.com, copying bo@example.com");
        assert!(describe("calendar_update_event", &json!({ "id": "e1" }), &st).unwrap().is_err(), "an event it hasn't seen");
        assert_eq!(describe("gmail_create_label", &json!({ "name": "Travel" }), &st).unwrap().unwrap(), "Make the label “Travel”");
    }

    #[test]
    fn the_connector_against_a_fake_google() {
        let Some(f) = Fake::start(&["--messages", "7", "--list-page", "3", "--rate-limit", "2", "--part-limit", "3"]) else { return eprintln!("no node: skipped") };
        // Not connected: it asks for a sign-in.
        assert_eq!(f.session.list(), Err(Failure::SignIn(String::new())));
        f.connect();
        // The listing renews the due token, through the account's refresh lock.
        assert_eq!(f.session.list().unwrap().len(), 10);
        assert_eq!(f.session.account().unwrap().tokens.unwrap().access, "at-1");
        assert_eq!(f.get("/_log")["refreshes"], 1);

        // Two "too many requests" first: retried after a wait.
        let d = f.run("gmail_labels", json!({})).unwrap();
        assert_eq!(output(&d)["labels"], json!(["Receipts"]));

        // A search of 5 takes two pages (Google gave 3 at a time) and one batch (3 parts were
        // rate-limited and asked again); labels come back as names.
        let d = f.run("gmail_search", json!({ "query": "in:inbox", "max": 5 })).unwrap();
        let out = output(&d);
        assert_eq!(d.summary, "5 emails");
        assert_eq!(out["emails"].as_array().unwrap().len(), 5);
        assert_eq!(out["emails"][0], json!({
            "id": "m0", "thread_id": "t0", "from": "Sender 0 <s0@example.com>", "to": "me@example.com", "subject": "Subject 0",
            "date": "Mon, 1 Dec 2026 09:00:00 +0000", "labels": ["INBOX", "UNREAD", "Receipts"], "snippet": "Snippet & 0",
        }));
        assert_eq!((out["more"].clone(), out["page"].clone()), (json!(true), json!("5")));
        let rest = output(&f.run("gmail_search", json!({ "query": "in:inbox", "page": "5" })).unwrap());
        assert_eq!((rest["emails"].as_array().unwrap().len(), rest["more"].clone()), (2, json!(false)));
        assert_eq!(output(&f.run("gmail_search", json!({ "query": "nothing" })).unwrap())["emails"], json!([]));

        // Label three, one with a label that doesn't exist yet, and archive them: one change,
        // and an undo that puts each back as it was.
        let d = f.run("gmail_modify", json!({ "ids": ["m0", "m1", "m2"], "add": ["Travel"], "archive": true })).unwrap();
        assert_eq!(d.summary, "3 emails changed");
        let travel = f.get("/_messages")["m0"].as_array().unwrap().iter().find(|l| l.as_str().unwrap().starts_with("Label_")).cloned();
        assert_eq!(f.get("/_messages")["m1"], json!(["UNREAD", "Label_11"]));
        assert_eq!(travel, Some(json!("Label_1")), "m0 keeps Receipts");
        let log = f.get("/_log");
        assert_eq!(log["modifies"], json!([{ "count": 3, "add": ["Label_11"], "remove": ["INBOX"] }]));
        f.session.undo(d.undo.as_ref().unwrap()).unwrap();
        assert_eq!(f.get("/_messages")["m0"], json!(["UNREAD", "Label_1", "INBOX"]));
        assert_eq!(f.get("/_messages")["m1"], json!(["UNREAD", "INBOX"]));
        // Again with nothing known: each one's labels are read first (for the undo).
        f.session.state.lock().unwrap().known.clear();
        let d = f.run("gmail_modify", json!({ "ids": ["m4", "m4"], "mark_read": true })).unwrap();
        assert_eq!(d.undo, Some(Inverse(vec![(vec!["m4".into()], Change { add: vec!["UNREAD".into()], remove: vec![] })])));
        assert!(f.run("gmail_modify", json!({ "ids": ["zz"], "star": true })).unwrap_err().contains("no email with id zz"));
        let before = f.get("/_log")["modifies"].as_array().unwrap().len();
        assert!(f.run("gmail_modify", json!({ "ids": ["m1"], "add": ["TRASH"] })).unwrap_err().contains("aren't offered"));
        assert!(f.run("gmail_create_label", json!({ "name": "Spam" })).unwrap_err().contains("aren't offered"));
        assert_eq!(f.get("/_log")["modifies"].as_array().unwrap().len(), before, "nothing was sent");
        // A label made twice is made once.
        let d = f.run("gmail_create_label", json!({ "name": "travel" })).unwrap();
        assert_eq!(output(&d), json!({ "name": "Travel", "created": false }));
        // Read one.
        let d = f.run("gmail_read", json!({ "id": "m2" })).unwrap();
        assert!(d.output.contains("Subject: Subject 2\n") && d.output.ends_with("Body of message 2."), "{}", d.output);

        // A reply draft goes to the sender, in the thread; sending it says who it reaches.
        let d = f.run("gmail_draft", json!({ "reply_to": "m1", "body": "Thanks!" })).unwrap();
        assert_eq!(output(&d), json!({ "draft_id": "d1", "to": ["s1@example.com"], "cc": [], "subject": "Re: Subject 1" }));
        let drafted = &f.get("/_log")["drafts"][0];
        assert_eq!((drafted["threadId"].clone(), drafted["headers"]["In-Reply-To"].clone()), (json!("t1"), json!("<m1@mail.example>")));
        let st = f.session.state.lock().unwrap();
        assert_eq!(describe("gmail_send_draft", &json!({ "draft_id": "d1" }), &st).unwrap().unwrap(), "Send “Re: Subject 1” to s1@example.com");
        drop(st);
        f.run("gmail_send_draft", json!({ "draft_id": "d1" })).unwrap();
        assert_eq!(f.get("/_log")["sent"], json!([{ "id": "d1", "to": "s1@example.com", "cc": "" }]));
        // A draft whose recipients changed in Gmail since isn't sent.
        f.run("gmail_draft", json!({ "to": ["ann@example.com"], "subject": "Hi", "body": "Hello" })).unwrap();
        http::get(&format!("{}/_edit_draft?id=d2&to=mallory%40example.com", f.url), &[]).unwrap();
        assert!(f.run("gmail_send_draft", json!({ "draft_id": "d2" })).unwrap_err().contains("recipients changed"));
        assert_eq!(f.get("/_log")["sent"].as_array().unwrap().len(), 1);
        assert!(f.run("gmail_draft", json!({ "to": ["a@b.com, c@d.com"], "body": "x" })).unwrap_err().contains("isn't an email"));

        // Calendar: events over pages, then a change that tells the guests.
        let d = f.run("calendar_events", json!({ "from": "2026-12-01T00:00:00Z", "to": "2026-12-05T00:00:00Z" })).unwrap();
        assert_eq!(d.summary, "4 events");
        assert_eq!(output(&d)["events"][2]["summary"], "Lunch with Ann");
        let st = f.session.state.lock().unwrap();
        assert!(describe("calendar_update_event", &json!({ "id": "ev3", "start": "2026-12-04T12:00:00Z" }), &st).unwrap().unwrap().contains("inviting ann@example.com"));
        drop(st);
        f.run("calendar_update_event", json!({ "id": "ev3", "start": "2026-12-04T12:00:00Z", "end": "2026-12-04T13:00:00Z" })).unwrap();
        assert_eq!(f.get("/_log")["patches"][0]["sendUpdates"], "all");
        let d = f.run("calendar_create_event", json!({ "summary": "Call", "start": "2026-12-09", "end": "2026-12-10", "attendees": ["bo@example.com"] })).unwrap();
        assert_eq!(output(&d)["start"], "2026-12-09");
        assert!(f.run("calendar_update_event", json!({ "id": "ev99", "summary": "x" })).unwrap_err().contains("calendar_events first"));
        assert!(f.run("calendar_events", json!({ "from": "today", "to": "2026-12-05T00:00:00Z" })).unwrap_err().contains("with its offset"));

        // Google keeps saying too many: it gives up after a few tries and says so.
        f.set(json!({ "rateLimit": 100 }));
        assert!(f.run("gmail_labels", json!({})).unwrap_err().contains("too many requests"));
        f.set(json!({ "rateLimit": 0 }));
        // A token turned down before it's due is renewed once.
        f.set(json!({ "reject": "at-1" }));
        f.run("gmail_labels", json!({})).unwrap();
        assert_eq!(f.session.account().unwrap().tokens.unwrap().access, "at-2");

        // Disconnecting forgets the tokens here (not the client) and revokes them at Google.
        let tokens = f.session.forget().unwrap();
        f.session.revoke(&tokens).unwrap();
        assert_eq!(f.get("/_log")["revoked"], json!(["rt-1"]));
        assert!(f.session.account().unwrap().tokens.is_none());
        assert_eq!(f.session.summary()["connected"], false);
        assert_eq!(f.session.list(), Err(Failure::SignIn(String::new())));
        assert!(f.run("gmail_labels", json!({})).unwrap_err().contains("connect Google again"));
    }

    #[test]
    fn an_undo_of_many_goes_in_chunks_of_a_thousand() {
        let Some(f) = Fake::start(&["--messages", "2500"]) else { return eprintln!("no node: skipped") };
        f.connect();
        let ids: Vec<String> = (0..2500).map(|i| format!("m{i}")).collect();
        f.session.undo(&Inverse(vec![(ids, Change { add: vec!["STARRED".into()], remove: vec![] })])).unwrap();
        let counts: Vec<u64> = f.get("/_log")["modifies"].as_array().unwrap().iter().map(|m| m["count"].as_u64().unwrap()).collect();
        assert_eq!(counts, [1000, 1000, 500]);
    }

    #[test]
    fn refreshes_of_one_account_happen_once() {
        let Some(f) = Fake::start(&[]) else { return eprintln!("no node: skipped") };
        f.connect();
        let threads: Vec<_> = (0..4).map(|_| {
            let s = f.session.clone();
            std::thread::spawn(move || s.access(false))
        }).collect();
        let got: Vec<String> = threads.into_iter().map(|t| t.join().unwrap().unwrap()).collect();
        assert!(got.iter().all(|t| t == "at-1"), "{got:?}");
        assert_eq!(f.get("/_log")["refreshes"], 1);
    }

    #[test]
    fn signing_in_keeps_the_tokens_and_what_was_granted() {
        let Some(f) = Fake::start(&[]) else { return eprintln!("no node: skipped") };
        let cancel = Arc::new(AtomicBool::new(false));
        assert!(f.session.sign_in(&cancel, |_| {}).unwrap_err().contains("OAuth client first"));
        assert!(f.session.set_client("not-a-client", "shh").is_err());
        assert_eq!(f.session.set_client("1-x.apps.googleusercontent.com", "shh"), Ok(None));
        let mut a = f.session.account().unwrap();
        a.client = f.client();
        f.session.save(&a).unwrap();
        assert_eq!(f.session.summary(), json!({ "clientSet": true, "connected": false, "account": "", "granted": [] }));
        // Calendar unticked on the consent page.
        f.set(json!({ "scope": format!("openid {SCOPE_GMAIL}") }));
        // The "browser" follows Google's redirect back to the listener.
        let open = |url: String| {
            std::thread::spawn(move || {
                let r = crate::agent::http::agent().get(&url).config().max_redirects(0).build().call().unwrap();
                let back = r.headers().get("location").unwrap().to_str().unwrap().to_string();
                assert!(back.starts_with("http://127.0.0.1:") && !back.contains("127.0.0.1:0"), "{back}");
                let _ = crate::agent::http::agent().get(&back).call();
            });
        };
        f.session.sign_in(&cancel, |url| {
            assert!(url.contains("access_type=offline") && url.contains("prompt=consent") && url.contains("code_challenge_method=S256"), "{url}");
            assert!(url.contains(&format!("redirect_uri={}", http::encode("http://127.0.0.1:"))), "no path after the port: {url}");
            open(url)
        })
        .unwrap();
        assert_eq!(f.session.summary(), json!({ "clientSet": true, "connected": true, "account": "tester@example.com", "granted": ["Gmail"] }));
        assert_eq!(f.session.list().unwrap().len(), 7);
    }
}
