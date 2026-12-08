//! The safety rules every tool call passes before it runs. Each check answers Run, Ask (with
//! the approval to show) or Deny.
//!
//! - Actions that can't be undone always ask.
//! - Clicking and typing on a site needs the user's go-ahead for that site, once. Targets the
//!   page script labels as sensitive (submit, pay, buy, send, delete, post, sign in) ask every
//!   time; that labelling is best effort, the per-site rule is the guarantee.
//! - Password fields and the sign-in tab are never touched by clicking or typing. A password
//!   is only ever filled by `sign_in` (15), with a login the user saved for that exact origin,
//!   on a site where the agent may act (`check_sign_in`), after the entry's question.
//! - A URL the agent puts together could carry the user's data out, so going somewhere runs
//!   without asking only for links seen on pages the agent read, a plain site address, or sites
//!   the user allowed or named. Anything else shows the full address first. A site address is
//!   plain without a user name in it and with a host of ordinary length: a long made-up host
//!   name can carry data too. That narrows what a host name can carry; it doesn't close it.
//! - Typing text read on one site into another asks first: it's a way out for what the agent
//!   read (a page can ask it to paste your mail into a form elsewhere). Text the user wrote,
//!   or read on the same site, doesn't ask.
//! - Each site can have a level the user set (`Rule`): Can act, Read only or No access. A site
//!   with No access is never read, opened or acted on, and its tabs' titles and paths aren't
//!   sent. Three switches turn off history search, opening sites the user didn't name, and
//!   clicking and typing anywhere. These are checked before everything else.

use std::collections::{BTreeSet, HashSet};

use super::reads::Reads;

/// What the user lets the agent do on a site.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Level {
    /// Read, click and type (sensitive targets still ask).
    Act,
    /// Read only; clicking and typing are refused.
    Read,
    /// Nothing: not read, not opened, not acted on.
    Blocked,
}

impl Level {
    pub fn name(self) -> &'static str {
        match self {
            Level::Act => "act",
            Level::Read => "read",
            Level::Blocked => "blocked",
        }
    }

    pub fn from_name(s: &str) -> Option<Level> {
        match s {
            "act" => Some(Level::Act),
            "read" => Some(Level::Read),
            "blocked" => Some(Level::Blocked),
            _ => None,
        }
    }
}

/// A level for a site: `site` is a host ("github.com", which covers its subdomains too) or an
/// exact origin ("https://github.com", "http://localhost:3000"). See `stored_site`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    pub site: String,
    pub level: Level,
}

/// What the agent may do anywhere. All on unless the user turns them off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Switches {
    /// search_history and search_archive.
    pub history: bool,
    /// navigate and open_tab to sites the user didn't name, allow or have open.
    pub navigate: bool,
    /// click, type_text, select_option and press_key anywhere (and tools that change things, 12).
    pub act: bool,
}

impl Default for Switches {
    fn default() -> Self {
        Switches { history: true, navigate: true, act: true }
    }
}

impl Switches {
    /// Set one by its name; false if there's no such switch.
    pub fn set(&mut self, name: &str, on: bool) -> bool {
        match name {
            "history" => self.history = on,
            "navigate" => self.navigate = on,
            "act" => self.act = on,
            _ => return false,
        }
        true
    }
}

#[derive(Default, Debug)]
pub struct Grants {
    /// The user's levels per site, sorted by site, one per site. Kept across conversations.
    pub rules: Vec<Rule>,
    /// Origins the user let the agent click and type on for this task only ("Only this task").
    pub task_sites: BTreeSet<String>,
    pub switches: Switches,
    /// Links on pages the agent read in this conversation.
    pub seen: HashSet<String>,
    /// Hosts the user named in this conversation.
    pub user_hosts: HashSet<String>,
    /// Hosts of the user's open tabs, refreshed before each navigation check.
    pub open_hosts: HashSet<String>,
    /// Connected servers the user let make changes in this conversation ("Allow for this chat").
    pub mcp_chat: BTreeSet<String>,
    /// Sites the user let the agent upload files to, in this conversation.
    pub uploads: HashSet<String>,
}

impl Grants {
    /// The level the user set for a page's origin, if any (None: ask).
    pub fn level(&self, origin: &str) -> Option<Level> {
        level_for(origin, &self.rules)
    }

    /// Set (or with None remove) the rule for `site`, which must already be in stored form.
    pub fn set_rule(&mut self, site: &str, level: Option<Level>) {
        self.rules.retain(|r| r.site != site);
        if let Some(level) = level {
            self.rules.push(Rule { site: site.to_string(), level });
            self.rules.sort_by(|a, b| a.site.cmp(&b.site));
        }
    }

    /// Set the level of the site a page is on (the tab menu, "Never on …"): the rule for its
    /// host (without "www."), which also replaces an exact rule for this origin. None goes back
    /// to asking. Returns the site the rule is for.
    pub fn set_site(&mut self, origin: &str, level: Option<Level>) -> Option<String> {
        let u = parse_url(origin)?;
        let site = normalize_site(&u.host).ok()?;
        if let Some(exact) = stored_site(&u.origin) {
            self.set_rule(&exact, None);
        }
        self.set_rule(&site, level);
        Some(site)
    }

    /// A page's URL is on a site the agent may not access.
    pub fn blocked(&self, url: &str) -> bool {
        self.level(&origin_of(url)) == Some(Level::Blocked)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Approval {
    /// Let the agent click and type on this site.
    Site { origin: String },
    /// A sensitive target: "Click “Place order”".
    Sensitive { origin: String, what: String },
    /// Go to an address the agent made up.
    Url { url: String },
    /// Can't be undone: "Delete the space “Work”".
    Consequential { what: String },
    /// A long task used its steps (spec 06): keep going, or stop here? `note` is the model's
    /// last word on its progress.
    CheckIn { used: u32, note: String },
    /// A batch (`act`) with sensitive targets, each listed: "Click “Delete” in “Promo”".
    /// Allowing it covers exactly these items.
    SensitiveMany { origin: String, items: Vec<String> },
    /// A step only the user can do in the page (`ask_user_to`): a captcha, a sign-in, a code.
    Handoff { what: String, origin: String },
    /// Type text the agent read on one site (`from`) into another (`to`): the start of it.
    CrossSite { from: String, to: String, preview: String },
    /// A connected server's tool that may change something. `every`: the answer only covers
    /// this call (the user wants to be asked every time).
    McpServer { server: String, name: String, what: String, every: bool },
    /// A tool the server says can destroy something: asked every time.
    McpDestructive { server: String, name: String, what: String },
    /// Put the user's files into a page: "Upload cv.pdf to jobs.example.com?" (once per chat
    /// per site).
    Upload { origin: String, names: Vec<String> },
    /// Fill a saved login into the page (15): "Sign in to github.com as octo-me?". `code`: a
    /// 6-digit code from its authenticator key.
    /// `id`: the saved entry's.
    SignIn { origin: String, username: String, id: String, code: bool },
    /// Fill a saved card (15), asked every time: "Fill Visa ·· 4242 on shop.example?".
    Card { origin: String, card: String, id: String },
    /// Run more than a few workers at once (spec 09): "Run 20 workers on greenhouse.io?"
    Fanout { count: usize, sites: Vec<String> },
    /// An unattended run (19) read text on `site` that looked like instructions to the agent:
    /// it waits for the user before its next step. Yes only lets that step go through its own
    /// checks.
    Flagged { site: String },
    /// Let an app on this computer (spec 21) read and act in one of the user's own tabs: "Share
    /// this tab with Claude Code?" (for that app's session).
    ShareTab { app: String, tab: u32, title: String, origin: String },
    /// Start a research plan (spec 20): the card shows its questions, sources, output, time and
    /// cost (the plan itself is the task's, `Research::plan`). Start, Change or Cancel.
    Research,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Decision {
    Run,
    Ask(Approval),
    Deny(String),
}

/// The parts of a URL the rules look at.
#[derive(Debug, PartialEq)]
pub struct Url<'a> {
    pub scheme: String,
    pub host: String,
    /// scheme://host[:port]
    pub origin: String,
    /// Path, query and fragment (may be empty).
    pub rest: &'a str,
    /// It has a "user:password@" part.
    pub userinfo: bool,
}

pub fn parse_url(url: &str) -> Option<Url<'_>> {
    let (scheme, after) = url.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme.is_empty() || !scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c)) {
        return None;
    }
    let end = after.find(['/', '?', '#']).unwrap_or(after.len());
    let authority = &after[..end];
    // Drop any user:password@.
    let userinfo = authority.contains('@');
    let hostport = authority.rsplit_once('@').map_or(authority, |(_, h)| h).to_ascii_lowercase();
    let host = match hostport.strip_prefix('[') {
        Some(v6) => format!("[{}]", v6.split(']').next().unwrap_or_default()),
        None => hostport.split(':').next().unwrap_or_default().to_string(),
    };
    if host.is_empty() {
        return None;
    }
    Some(Url { origin: format!("{scheme}://{hostport}"), scheme, host, rest: &after[end..], userinfo })
}

/// A site's origin, for a page's URL ("" if it has none).
pub fn origin_of(url: &str) -> String {
    parse_url(url).map(|u| u.origin).unwrap_or_default()
}

/// The URL without its fragment, the form links are remembered in.
pub fn link_key(url: &str) -> &str {
    url.split('#').next().unwrap_or(url)
}

/// Hosts the user typed in a message ("github.com", "https://x.org/y"), so links there run.
pub fn hosts_in(text: &str) -> Vec<String> {
    text.split(|c: char| c.is_whitespace() || "<>\"'(),".contains(c))
        .filter_map(|word| {
            let word = word.trim_end_matches(['.', '!', '?', ';', ':']);
            let candidate = if word.contains("://") { word.to_string() } else { format!("https://{word}") };
            let u = parse_url(&candidate)?;
            let labels: Vec<&str> = u.host.split('.').collect();
            let tld_ok = labels.len() >= 2 && labels.last().is_some_and(|t| t.len() >= 2 && t.chars().all(|c| c.is_ascii_alphabetic()));
            (tld_ok && labels.iter().all(|l| !l.is_empty())).then_some(u.host)
        })
        .collect()
}

/// Host names longer than this, with labels longer than `PLAIN_LABEL` or more labels than
/// `PLAIN_LABELS`, aren't a plain site address: "a8f3…c2.example.com" could spell out
/// something the agent read.
const PLAIN_HOST: usize = 40;
const PLAIN_LABEL: usize = 24;
const PLAIN_LABELS: usize = 5;

fn plain_host(host: &str) -> bool {
    host.len() <= PLAIN_HOST && host.split('.').count() <= PLAIN_LABELS && host.split('.').all(|l| l.len() <= PLAIN_LABEL)
}

fn host_matches(host: &str, allowed: &str) -> bool {
    host == allowed || host.ends_with(&format!(".{allowed}"))
}

/// Going to `url` (navigate or open_tab).
pub fn check_navigate(url: &str, g: &Grants, ui_origin: &str, new_tab_url: &str) -> Decision {
    if url.starts_with(ui_origin) {
        return if url == new_tab_url { Decision::Run } else { Decision::Deny("That page is part of the browser itself.".into()) };
    }
    let Some(u) = parse_url(url) else {
        return Decision::Deny("Only full web addresses (https://…) can be opened.".into());
    };
    if u.scheme != "https" && u.scheme != "http" {
        return Decision::Deny(format!("{}: addresses can't be opened by the agent.", u.scheme));
    }
    let level = g.level(&u.origin);
    if level == Some(Level::Blocked) {
        return Decision::Deny(not_allowed(&u.origin));
    }
    let bare = (u.rest.is_empty() || u.rest == "/") && !u.userinfo && plain_host(&u.host);
    let seen = g.seen.contains(link_key(url));
    let host = ascii_host(&u.host).unwrap_or_else(|| u.host.clone());
    let allowed_site = !u.userinfo
        && (level.is_some() || g.task_sites.contains(&u.origin) || g.user_hosts.iter().any(|h| host_matches(&host, h)));
    if !g.switches.navigate {
        // Only where the user sent it: named, allowed, open in a tab, or linked from a page.
        let open = !u.userinfo && g.open_hosts.iter().any(|h| host_matches(&host, h));
        return if seen || allowed_site || open {
            Decision::Run
        } else {
            Decision::Deny("The user turned off opening sites they didn't name.".into())
        };
    }
    if bare || seen || allowed_site {
        Decision::Run
    } else {
        Decision::Ask(Approval::Url { url: url.into() })
    }
}

/// What the page script says about the element an action is aimed at.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Target {
    /// Its visible name ("Place order").
    pub label: String,
    /// Why it's sensitive ("payment", "purchase", "send", "delete", "submit", "signin"), if it is.
    pub sensitive: Option<String>,
    pub password: bool,
}

/// Clicking or typing (`verb` like "Click" or "Type into") on a page at `origin`.
pub fn check_page(origin: &str, verb: &str, target: &Target, g: &Grants, signin_tab: bool) -> Decision {
    if signin_tab {
        return Decision::Deny("The agent doesn't touch the sign-in tab.".into());
    }
    if target.password {
        return Decision::Deny("The agent never touches password fields. Ask the user to fill it in.".into());
    }
    if origin.is_empty() {
        return Decision::Deny("This page can't be acted on.".into());
    }
    if !g.switches.act {
        return Decision::Deny("The user turned off clicking and typing for the agent.".into());
    }
    let level = g.level(origin);
    match level {
        Some(Level::Blocked) => return Decision::Deny(not_allowed(origin)),
        Some(Level::Read) => {
            return Decision::Deny(format!("{} is read only for the agent. Tell the user what to do there.", site_name(origin)));
        }
        _ => {}
    }
    if target.sensitive.is_some() {
        let label = if target.label.is_empty() { "this".to_string() } else { format!("“{}”", short(&target.label, 60)) };
        return Decision::Ask(Approval::Sensitive { origin: origin.into(), what: format!("{verb} {label}") });
    }
    if level == Some(Level::Act) || g.task_sites.contains(origin) {
        Decision::Run
    } else {
        Decision::Ask(Approval::Site { origin: origin.into() })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum BatchDecision {
    Run,
    Ask(Approval),
    /// The whole batch is refused, because of this step (0-based).
    Deny { step: usize, why: String },
}

/// A batch of page actions at `origin`: each step's verb, target and row text. A deny anywhere
/// refuses the whole batch; a site not allowed yet is one question; sensitive steps are one
/// question listing each, and `approved` (that question, answered yes) runs exactly those.
pub fn check_batch(origin: &str, steps: &[(String, Target, String)], g: &Grants, signin_tab: bool, approved: Option<&Approval>) -> BatchDecision {
    for (i, (verb, target, _)) in steps.iter().enumerate() {
        // The same rules as one action, with sensitive targets asked about below, together.
        let t = Target { sensitive: None, ..target.clone() };
        if let Decision::Deny(why) = check_page(origin, verb, &t, g, signin_tab) {
            return BatchDecision::Deny { step: if signin_tab || origin.is_empty() { 0 } else { i }, why };
        }
    }
    if !(g.level(origin) == Some(Level::Act) || g.task_sites.contains(origin)) {
        return BatchDecision::Ask(Approval::Site { origin: origin.into() });
    }
    let mut items: Vec<String> = Vec::new();
    for (verb, target, row) in steps.iter().filter(|(_, t, _)| t.sensitive.is_some()) {
        let item = batch_item(verb, target, row);
        if !items.contains(&item) {
            items.push(item);
        }
    }
    if items.is_empty() || approved.is_some_and(|a| items.iter().all(|i| covers(a, i))) {
        BatchDecision::Run
    } else {
        BatchDecision::Ask(Approval::SensitiveMany { origin: origin.into(), items })
    }
}

/// How a batch's sensitive step is listed: "Click “Delete” in “Weekly digest”".
pub fn batch_item(verb: &str, target: &Target, row: &str) -> String {
    let label = if target.label.is_empty() { "this".to_string() } else { format!("“{}”", short(&target.label, 60)) };
    if row.trim().is_empty() { format!("{verb} {label}") } else { format!("{verb} {label} in “{}”", short(row, 40)) }
}

/// The user allowed this item (one listed in a batch's question).
pub fn covers(approval: &Approval, item: &str) -> bool {
    matches!(approval, Approval::SensitiveMany { items, .. } if items.iter().any(|i| i == item))
}

/// Typing `text` on a page at `origin`, after `check_page` let it run.
pub fn check_typing(origin: &str, text: &str, reads: &Reads) -> Decision {
    if reads.allowed(origin, text) {
        return Decision::Run;
    }
    match reads.source(origin, text) {
        Some(from) => Decision::Ask(Approval::CrossSite { from: from.into(), to: origin.into(), preview: short(text, 80) }),
        None => Decision::Run,
    }
}

/// Putting files (`names`) into a file input on a page at `origin`: the page rules first (the
/// site's permission), then the user says yes once per conversation per site, seeing the names.
pub fn check_upload(origin: &str, names: &[String], g: &Grants, signin_tab: bool) -> Decision {
    let target = Target { label: names.join(", "), ..Default::default() };
    match check_page(origin, "Upload to", &target, g, signin_tab) {
        Decision::Run if g.uploads.contains(origin) => Decision::Run,
        Decision::Run => Decision::Ask(Approval::Upload { origin: origin.into(), names: names.to_vec() }),
        other => other,
    }
}

/// Filling a saved sign-in or card on a page at `origin` (15): only where the agent may click
/// and type (not Read only or No access, not with the switch off, never the sign-in tab), and
/// only on https. Whether to ask is the entry's setting (`agent::vault`), not the site's: the
/// sign-in's own question stands in for "Let the agent click and type here?".
pub fn check_sign_in(origin: &str, g: &Grants, signin_tab: bool) -> Decision {
    match check_page(origin, "Sign in on", &Target::default(), g, signin_tab) {
        Decision::Deny(_) if g.level(origin) == Some(Level::Read) => {
            Decision::Deny(format!("{} is read only for the agent, so it can't sign in there. Ask the user to sign in with ask_user_to.", site_name(origin)))
        }
        Decision::Deny(m) => Decision::Deny(m),
        _ if parse_url(origin).is_none_or(|u| u.scheme != "https") => {
            Decision::Deny(format!("Saved sign-ins are only filled on https pages, and {} isn't one. Ask the user to sign in with ask_user_to.", site_name(origin)))
        }
        _ => Decision::Run,
    }
}

/// An action that can't be undone.
pub fn check_consequential(what: String) -> Decision {
    Decision::Ask(Approval::Consequential { what })
}

pub fn short(s: &str, max: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= max { s.to_string() } else { format!("{}…", s.chars().take(max - 1).collect::<String>()) }
}

/// The site as people say it: "github.com".
pub fn site_name(origin: &str) -> String {
    parse_url(origin).map(|u| u.host.trim_start_matches("www.").to_string()).unwrap_or_else(|| origin.to_string())
}

fn not_allowed(origin: &str) -> String {
    format!("Not allowed on {} (No access).", site_name(origin))
}

/// Reading a page (read_page, find, screenshot, wait_for, scroll) on `origin`, before the page
/// script is even called.
pub fn check_read(origin: &str, g: &Grants) -> Decision {
    if g.level(origin) == Some(Level::Blocked) { Decision::Deny(not_allowed(origin)) } else { Decision::Run }
}

/// search_history and search_archive.
pub fn check_history(g: &Grants) -> Decision {
    if g.switches.history { Decision::Run } else { Decision::Deny("The user turned off history search for the agent.".into()) }
}

/// The level of the most specific rule for a page's origin: an exact origin beats a host, a
/// longer host beats a shorter one, and equally specific rules give the strictest level.
pub fn level_for(origin: &str, rules: &[Rule]) -> Option<Level> {
    let u = parse_url(origin)?;
    let exact = stored_site(&u.origin)?;
    let host = ascii_host(&u.host)?;
    let mut best: Option<(usize, Level)> = None;
    for r in rules {
        let specific = if r.site.contains("://") {
            if r.site != exact {
                continue;
            }
            usize::MAX
        } else if host_matches(&host, &r.site) {
            r.site.len()
        } else {
            continue;
        };
        best = match best {
            Some((s, l)) if s > specific => Some((s, l)),
            Some((s, l)) if s == specific => Some((s, l.max(r.level))),
            _ => Some((specific, r.level)),
        };
    }
    best.map(|(_, level)| level)
}

const NOT_A_SITE: &str = "That isn't a site address. Type one like example.com.";

/// A site the user typed, in stored form: a host ("github.com": lowercase, punycode, no
/// "www.", no scheme, port or path), or an origin when it says `http:` or a port
/// ("http://intranet", "https://example.com:8443").
pub fn normalize_site(input: &str) -> Result<String, String> {
    let s = input.trim();
    if s.is_empty() || s.contains(char::is_whitespace) {
        return Err(NOT_A_SITE.into());
    }
    let (scheme, rest) = match s.split_once("://") {
        Some((scheme, rest)) => (scheme.to_ascii_lowercase(), rest),
        None => ("https".to_string(), s),
    };
    if scheme != "https" && scheme != "http" {
        return Err(NOT_A_SITE.into());
    }
    let authority = &rest[..rest.find(['/', '?', '#']).unwrap_or(rest.len())];
    let authority = authority.strip_prefix("*.").unwrap_or(authority);
    let (host, port) = split_authority(authority, &scheme).ok_or(NOT_A_SITE)?;
    if scheme == "http" || port.is_some() {
        return Ok(origin_string(&scheme, &host, port));
    }
    // "www.github.com" means the site; a host rule covers www and the rest.
    Ok(match host.strip_prefix("www.") {
        Some(site) if site.contains('.') => site.to_string(),
        _ => host,
    })
}

/// A site as saved in `agent.json` (or an origin from a page), checked and in canonical form
/// without changing which kind it is: hosts stay hosts, origins stay exact origins.
pub fn stored_site(s: &str) -> Option<String> {
    let s = s.trim();
    match s.split_once("://") {
        Some((scheme, rest)) => {
            let scheme = scheme.to_ascii_lowercase();
            if scheme != "https" && scheme != "http" {
                return None;
            }
            let authority = rest.strip_suffix('/').unwrap_or(rest);
            if authority.contains(['/', '?', '#']) {
                return None;
            }
            let (host, port) = split_authority(authority, &scheme)?;
            Some(origin_string(&scheme, &host, port))
        }
        None => match split_authority(s, "https")? {
            (host, None) => Some(host),
            _ => None,
        },
    }
}

/// `host[:port]`, checked: the host in ASCII form, and the port unless it's the scheme's default.
fn split_authority(authority: &str, scheme: &str) -> Option<(String, Option<u16>)> {
    if authority.contains('@') {
        return None;
    }
    let (host, port) = if authority.starts_with('[') {
        let end = authority.find(']')?;
        match &authority[end + 1..] {
            "" => (&authority[..=end], None),
            rest => (&authority[..=end], Some(rest.strip_prefix(':')?)),
        }
    } else {
        match authority.rsplit_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (authority, None),
        }
    };
    let port = match port {
        None => None,
        Some(p) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => Some(p.parse::<u16>().ok().filter(|&n| n > 0)?),
        Some(_) => return None,
    };
    let default = if scheme == "http" { 80 } else { 443 };
    Some((ascii_host(host)?, port.filter(|&p| p != default)))
}

fn origin_string(scheme: &str, host: &str, port: Option<u16>) -> String {
    match port {
        Some(p) => format!("{scheme}://{host}:{p}"),
        None => format!("{scheme}://{host}"),
    }
}

/// A host in the form page addresses use: lowercase, international labels in punycode
/// ("xn--…"), no trailing dot. None unless it's a host name, an IPv4 address or a bracketed
/// IPv6 address. (Lowercasing is all the mapping done: no full IDNA normalization.)
fn ascii_host(host: &str) -> Option<String> {
    let host = host.strip_suffix('.').unwrap_or(host);
    if let Some(v6) = host.strip_prefix('[') {
        let inner = v6.strip_suffix(']')?;
        let ok = !inner.is_empty() && inner.contains(':') && inner.chars().all(|c| c.is_ascii_hexdigit() || c == ':' || c == '.');
        return ok.then(|| format!("[{}]", inner.to_ascii_lowercase()));
    }
    let mut labels = Vec::new();
    for label in host.split('.') {
        let lower: String = label.chars().flat_map(char::to_lowercase).collect();
        let ascii = if lower.is_ascii() { lower } else { format!("xn--{}", punycode(&lower)?) };
        let ok = !ascii.is_empty()
            && ascii.len() <= 63
            && ascii.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            && !ascii.starts_with('-')
            && !ascii.ends_with('-');
        if !ok {
            return None;
        }
        labels.push(ascii);
    }
    let host = labels.join(".");
    (host.len() <= 253).then_some(host)
}

/// Punycode (RFC 3492) for one label.
fn punycode(label: &str) -> Option<String> {
    const BASE: u32 = 36;
    const T_MIN: u32 = 1;
    const T_MAX: u32 = 26;
    fn digit(d: u32) -> char {
        if d < 26 { (b'a' + d as u8) as char } else { (b'0' + (d - 26) as u8) as char }
    }
    fn adapt(delta: u32, points: u32, first: bool) -> u32 {
        let mut delta = if first { delta / 700 } else { delta / 2 };
        delta += delta / points;
        let mut k = 0;
        while delta > ((BASE - T_MIN) * T_MAX) / 2 {
            delta /= BASE - T_MIN;
            k += BASE;
        }
        k + (BASE - T_MIN + 1) * delta / (delta + 38)
    }
    let chars: Vec<u32> = label.chars().map(|c| c as u32).collect();
    let mut out: String = label.chars().filter(char::is_ascii).collect();
    let basic = out.len() as u32;
    let mut handled = basic;
    if basic > 0 {
        out.push('-');
    }
    let (mut n, mut delta, mut bias) = (128u32, 0u32, 72u32);
    while (handled as usize) < chars.len() {
        let m = *chars.iter().filter(|&&c| c >= n).min()?;
        delta = delta.checked_add((m - n).checked_mul(handled + 1)?)?;
        n = m;
        for &c in &chars {
            if c < n {
                delta = delta.checked_add(1)?;
            }
            if c == n {
                let mut q = delta;
                let mut k = BASE;
                loop {
                    let t = if k <= bias { T_MIN } else if k >= bias + T_MAX { T_MAX } else { k - bias };
                    if q < t {
                        break;
                    }
                    out.push(digit(t + (q - t) % (BASE - t)));
                    q = (q - t) / (BASE - t);
                    k += BASE;
                }
                out.push(digit(q));
                bias = adapt(delta, handled + 1, handled == basic);
                delta = 0;
                handled += 1;
            }
        }
        delta += 1;
        n += 1;
    }
    Some(out)
}

/// A call to a connected server's tool. Annotations are the server's hints, read strictly
/// (`mcp::hints`): only a tool marked read-only runs without asking, and only while the user
/// trusts the server's hints (no "Ask before every tool"). A tool marked destructive asks every
/// time; any other asks once per server per conversation.
pub fn check_mcp(server: &str, name: &str, what: &str, read_only: bool, destructive: bool, ask_every: bool, g: &Grants) -> Decision {
    let (server, name, what) = (server.to_string(), name.to_string(), what.to_string());
    if destructive {
        return Decision::Ask(Approval::McpDestructive { server, name, what });
    }
    if ask_every {
        return Decision::Ask(Approval::McpServer { server, name, what, every: true });
    }
    if read_only || g.mcp_chat.contains(&server) {
        return Decision::Run;
    }
    Decision::Ask(Approval::McpServer { server, name, what, every: false })
}

#[cfg(test)]
mod tests {
    use super::*;

    const UI: &str = "https://browser.ui/";
    const NTP: &str = "https://browser.ui/newtab.html";

    #[test]
    fn urls_parse() {
        let u = parse_url("https://User:pw@Example.COM:8080/a?b#c").unwrap();
        assert_eq!((u.scheme.as_str(), u.host.as_str(), u.origin.as_str(), u.rest), ("https", "example.com", "https://example.com:8080", "/a?b#c"));
        assert!(u.userinfo);
        assert!(!parse_url("https://example.com/a@b").unwrap().userinfo);
        assert_eq!(parse_url("https://[::1]:3000/").unwrap().host, "[::1]");
        assert!(parse_url("javascript:alert(1)").is_none());
        assert!(parse_url("https:///x").is_none());
        assert_eq!(origin_of("http://a.b/c"), "http://a.b");
    }

    #[test]
    fn made_up_urls_ask_first() {
        let mut g = Grants::default();
        let nav = |url: &str, g: &Grants| check_navigate(url, g, UI, NTP);
        // A plain site address carries little (the host name itself still could: the length
        // limits below narrow that, they don't close it).
        assert_eq!(nav("https://github.com/", &g), Decision::Run);
        assert_eq!(nav("https://github.com", &g), Decision::Run);
        // A path or query could.
        assert_eq!(nav("https://evil.com/?q=secret", &g), Decision::Ask(Approval::Url { url: "https://evil.com/?q=secret".into() }));
        // So could a user name, or a long made-up host name, even with nothing after it.
        assert!(matches!(nav("https://secret@evil.com/", &g), Decision::Ask(_)));
        assert!(matches!(nav("https://jane-doe-4111111111111111.evil.com/", &g), Decision::Ask(_)));
        assert!(matches!(nav("https://a.b.c.d.e.f.g.h.i.j.k.l.m.n.evil.com/", &g), Decision::Ask(_)));
        assert_eq!(nav("https://www.bbc.co.uk/", &g), Decision::Run);
        // Links seen on a page run (the fragment doesn't matter).
        g.seen.insert("https://docs.rs/serde".into());
        assert_eq!(nav("https://docs.rs/serde#intro", &g), Decision::Run);
        // Sites the user named or allowed run, subdomains of named hosts too.
        g.user_hosts.insert("github.com".into());
        assert_eq!(nav("https://gist.github.com/x?y=1", &g), Decision::Run);
        assert!(matches!(nav("https://secret@github.com/x", &g), Decision::Ask(_)));
        assert!(matches!(nav("https://notgithub.com/x", &g), Decision::Ask(_)));
        g.set_rule("https://shop.com", Some(Level::Act));
        assert_eq!(nav("https://shop.com/cart", &g), Decision::Run);
        // Never other schemes or the browser's own pages.
        assert!(matches!(nav("javascript:alert(1)", &g), Decision::Deny(_)));
        assert!(matches!(nav("file:///etc/passwd", &g), Decision::Deny(_)));
        assert!(matches!(nav("https://browser.ui/chrome.html", &g), Decision::Deny(_)));
        assert_eq!(nav(NTP, &g), Decision::Run);
    }

    #[test]
    fn clicks_need_the_site_and_sensitive_targets_always_ask() {
        let mut g = Grants::default();
        let plain = Target { label: "Next page".into(), ..Default::default() };
        let buy = Target { label: "Place order".into(), sensitive: Some("purchase".into()), password: false };
        let pw = Target { password: true, ..Default::default() };
        assert_eq!(check_page("https://shop.com", "Click", &plain, &g, false), Decision::Ask(Approval::Site { origin: "https://shop.com".into() }));
        g.set_rule("https://shop.com", Some(Level::Act));
        assert_eq!(check_page("https://shop.com", "Click", &plain, &g, false), Decision::Run);
        // Allowed site or not, a sensitive target asks every time.
        assert_eq!(
            check_page("https://shop.com", "Click", &buy, &g, false),
            Decision::Ask(Approval::Sensitive { origin: "https://shop.com".into(), what: "Click “Place order”".into() })
        );
        assert!(matches!(check_page("https://shop.com", "Type into", &pw, &g, false), Decision::Deny(_)));
        assert!(matches!(check_page("https://shop.com", "Click", &plain, &g, true), Decision::Deny(_)));
        assert!(matches!(check_page("", "Click", &plain, &g, false), Decision::Deny(_)));
    }

    #[test]
    fn a_batch_asks_once_and_denies_as_a_whole() {
        let mut g = Grants::default();
        let o = "https://mail.example.com";
        let plain = |l: &str| ("Click".to_string(), Target { label: l.into(), ..Default::default() });
        let del = |row: &str| ("Click".to_string(), Target { label: "Delete".into(), sensitive: Some("delete".into()), password: false }, row.to_string());
        let steps = |v: Vec<(String, Target)>| v.into_iter().map(|(verb, t)| (verb, t, String::new())).collect::<Vec<_>>();
        // A site not allowed yet: one question for the site, however many steps.
        assert_eq!(check_batch(o, &steps(vec![plain("Select"), plain("Select")]), &g, false, None), BatchDecision::Ask(Approval::Site { origin: o.into() }));
        g.set_rule(o, Some(Level::Act));
        assert_eq!(check_batch(o, &steps(vec![plain("Select"), plain("Select")]), &g, false, None), BatchDecision::Run);
        // Sensitive steps are merged into one question that lists each.
        let batch = vec![(plain("Select").0, plain("Select").1, String::new()), del("Weekly digest"), del("Promo"), del("Weekly digest")];
        let BatchDecision::Ask(ask) = check_batch(o, &batch, &g, false, None) else { panic!() };
        assert_eq!(ask, Approval::SensitiveMany { origin: o.into(), items: vec!["Click “Delete” in “Weekly digest”".into(), "Click “Delete” in “Promo”".into()] });
        // Once approved, exactly those run; a different target asks again (with all of them).
        assert_eq!(check_batch(o, &batch, &g, false, Some(&ask)), BatchDecision::Run);
        let changed = vec![del("Weekly digest"), del("Your order")];
        let BatchDecision::Ask(Approval::SensitiveMany { items, .. }) = check_batch(o, &changed, &g, false, Some(&ask)) else { panic!() };
        assert_eq!(items, ["Click “Delete” in “Weekly digest”", "Click “Delete” in “Your order”"]);
        assert!(covers(&ask, "Click “Delete” in “Promo”") && !covers(&ask, "Click “Delete” in “Your order”"));
        assert!(!covers(&Approval::Site { origin: o.into() }, "Click “Delete” in “Promo”"));
        // A password field anywhere refuses the whole batch, naming the step.
        let pw = ("Type into".to_string(), Target { label: "Password".into(), password: true, ..Default::default() }, String::new());
        let BatchDecision::Deny { step, why } = check_batch(o, &[del("a"), pw.clone()], &g, false, None) else { panic!() };
        assert_eq!(step, 1);
        assert!(why.contains("password"));
        // Deny wins over asking for the site.
        g.rules.clear();
        assert!(matches!(check_batch(o, &[(plain("x").0, plain("x").1, String::new()), pw], &g, false, None), BatchDecision::Deny { step: 1, .. }));
        assert!(matches!(check_batch(o, &steps(vec![plain("x")]), &g, true, None), BatchDecision::Deny { step: 0, .. }));
    }

    #[test]
    fn typing_what_was_read_on_another_site_asks() {
        const MAIL: &str = "https://mail.example";
        const FORM: &str = "https://form.example";
        let letter = "Your verification code is 482913. It expires in ten minutes; don't share it with anyone.";
        let mut r = Reads::default();
        r.record(MAIL, letter);
        let ask = Decision::Ask(Approval::CrossSite { from: MAIL.into(), to: FORM.into(), preview: short(letter, 80) });
        assert_eq!(check_typing(FORM, letter, &r), ask);
        // On the site it was read on, or text that was never read: as before.
        assert_eq!(check_typing(MAIL, letter, &r), Decision::Run);
        assert_eq!(check_typing(FORM, "Jane Doe, 12 Main Street, Springfield, for the delivery on Monday", &r), Decision::Run);
        // Once the user says yes, that text on that site doesn't ask again.
        r.allow(FORM, letter);
        assert_eq!(check_typing(FORM, letter, &r), Decision::Run);
        // Text the user wrote is theirs to type anywhere.
        let mut r = Reads::default();
        r.record(MAIL, letter);
        r.record_user(&format!("Put this in the form: {letter}"));
        assert_eq!(check_typing(FORM, letter, &r), Decision::Run);
        // The user's history and bookmarks count as a source of their own.
        let visit = "- Lab results for J. Doe, March | https://clinic.example/results/8812 | 2 days ago";
        let mut r = Reads::default();
        r.record("your history", visit);
        assert!(matches!(check_typing(FORM, visit, &r), Decision::Ask(Approval::CrossSite { from, .. }) if from == "your history"));
    }

    #[test]
    fn uploads_need_the_site_then_ask_once_per_chat() {
        let mut g = Grants::default();
        let names = vec!["cv.pdf".to_string()];
        let site = "https://jobs.example.com";
        assert_eq!(check_upload(site, &names, &g, false), Decision::Ask(Approval::Site { origin: site.into() }));
        g.set_rule(site, Some(Level::Act));
        assert_eq!(check_upload(site, &names, &g, false), Decision::Ask(Approval::Upload { origin: site.into(), names: names.clone() }));
        g.uploads.insert(site.into());
        assert_eq!(check_upload(site, &names, &g, false), Decision::Run);
        // Another site asks again; so does the same site with the grant only from another chat.
        g.set_rule("https://other.com", Some(Level::Act));
        assert!(matches!(check_upload("https://other.com", &names, &g, false), Decision::Ask(Approval::Upload { .. })));
        assert!(matches!(check_upload(site, &names, &g, true), Decision::Deny(_)), "never the sign-in tab");
        assert!(matches!(check_upload("", &names, &g, false), Decision::Deny(_)));
    }

    #[test]
    fn hosts_the_user_names() {
        let hosts = hosts_in("compare prices on amazon.co.uk and https://www.ebay.com/x, then tell me. Thanks!");
        assert_eq!(hosts, vec!["amazon.co.uk".to_string(), "www.ebay.com".to_string()]);
        assert!(hosts_in("version 1.2 is out, e.g. today").is_empty());
        assert_eq!(site_name("https://www.github.com"), "github.com");
        assert_eq!(short("abcdef", 4), "abc…");
    }

    fn rules(list: &[(&str, Level)]) -> Grants {
        let mut g = Grants::default();
        for (site, level) in list {
            g.set_rule(site, Some(*level));
        }
        g
    }

    #[test]
    fn the_most_specific_rule_decides() {
        use Level::*;
        let g = rules(&[
            ("google.com", Blocked),
            ("mail.google.com", Act),
            ("https://docs.google.com", Read),
            ("http://localhost:3000", Act),
            ("[::1]", Read),
            ("192.168.1.10", Blocked),
        ]);
        // A longer host beats a shorter one; host rules cover subdomains.
        assert_eq!(g.level("https://mail.google.com"), Some(Act));
        assert_eq!(g.level("https://x.mail.google.com"), Some(Act));
        assert_eq!(g.level("https://google.com"), Some(Blocked));
        assert_eq!(g.level("https://www.google.com"), Some(Blocked));
        assert_eq!(g.level("http://maps.google.com:8080"), Some(Blocked));
        assert_eq!(g.level("https://notgoogle.com"), None);
        assert_eq!(g.level("https://google.com.evil.net"), None);
        // An exact origin beats any host, but only for that scheme and port.
        assert_eq!(g.level("https://docs.google.com"), Some(Read));
        assert_eq!(g.level("https://docs.google.com:443"), Some(Read), "the default port is the same origin");
        assert_eq!(g.level("http://docs.google.com"), Some(Blocked));
        assert_eq!(g.level("https://docs.google.com:8443"), Some(Blocked));
        assert_eq!(g.level("https://a.docs.google.com"), Some(Blocked), "an origin rule doesn't cover subdomains");
        assert_eq!(g.level("http://localhost:3000"), Some(Act));
        assert_eq!(g.level("http://localhost:3001"), None);
        assert_eq!(g.level("https://localhost:3000"), None);
        assert_eq!(g.level("http://[::1]:8080"), Some(Read));
        assert_eq!(g.level("http://192.168.1.10"), Some(Blocked));
        assert_eq!(g.level("http://192.168.1.100"), None);
        assert_eq!(g.level(""), None);
        assert_eq!(g.level("https://browser.ui"), None);
        assert!(g.blocked("https://www.google.com/search?q=x"));
        assert!(!g.blocked("https://mail.google.com/mail/u/0/"));
    }

    #[test]
    fn equally_specific_rules_give_the_strictest_level() {
        // Only a hand-edited file can hold two rules for one site (`set_rule` keeps one).
        let mut g = Grants::default();
        g.rules = vec![Rule { site: "a.com".into(), level: Level::Act }, Rule { site: "a.com".into(), level: Level::Blocked }];
        assert_eq!(g.level("https://a.com"), Some(Level::Blocked));
        g.rules.reverse();
        assert_eq!(g.level("https://a.com"), Some(Level::Blocked));
        g.rules = vec![Rule { site: "a.com".into(), level: Level::Read }, Rule { site: "a.com".into(), level: Level::Act }];
        assert_eq!(g.level("https://a.com"), Some(Level::Read));
    }

    #[test]
    fn set_rule_keeps_one_per_site_sorted() {
        let mut g = rules(&[("b.com", Level::Act), ("a.com", Level::Read)]);
        g.set_rule("b.com", Some(Level::Blocked));
        assert_eq!(g.rules, vec![Rule { site: "a.com".into(), level: Level::Read }, Rule { site: "b.com".into(), level: Level::Blocked }]);
        g.set_rule("a.com", None);
        assert_eq!(g.rules.len(), 1);
        assert_eq!(g.level("https://a.com"), None);
    }

    #[test]
    fn typed_sites_are_normalized() {
        let n = |s: &str| normalize_site(s);
        let ok = |s: &str| Ok::<String, String>(s.to_string());
        assert_eq!(n("GitHub.com"), ok("github.com"));
        assert_eq!(n("  https://GitHub.com/pandacover?tab=1#x "), ok("github.com"));
        assert_eq!(n("www.github.com"), ok("github.com"));
        assert_eq!(n("*.example.com"), ok("example.com"));
        assert_eq!(n("example.com."), ok("example.com"));
        assert_eq!(n("mail.google.com/mail"), ok("mail.google.com"));
        // http: or a port keeps the origin.
        assert_eq!(n("http://Example.com/x"), ok("http://example.com"));
        assert_eq!(n("http://www.example.com"), ok("http://www.example.com"), "an origin stays exact");
        assert_eq!(n("example.com:8443"), ok("https://example.com:8443"));
        assert_eq!(n("https://example.com:443/"), ok("example.com"), "the default port isn't a port");
        assert_eq!(n("http://example.com:80"), ok("http://example.com"));
        assert_eq!(n("http://localhost:3000/app"), ok("http://localhost:3000"));
        assert_eq!(n("localhost"), ok("localhost"));
        assert_eq!(n("[::1]:8080"), ok("https://[::1]:8080"));
        assert_eq!(n("192.168.1.1"), ok("192.168.1.1"));
        // International names in the form page addresses use (punycode).
        assert_eq!(n("Bücher.de"), ok("xn--bcher-kva.de"));
        assert_eq!(n("https://münchen.de/"), ok("xn--mnchen-3ya.de"));
        assert_eq!(n("xn--bcher-kva.de"), ok("xn--bcher-kva.de"));
        for bad in ["", "   ", "not a site", "ftp://x.com", "javascript:alert(1)", "a..com", "-a.com", "a-.com", "user@x.com", "https://user@x.com", "x.com:99999", "x.com:0", "x.com:abc", "*", "*.", "https://", "a_b.com", &format!("{}.com", "a".repeat(64))] {
            assert!(n(bad).is_err(), "{bad:?} should be refused, got {:?}", n(bad));
        }
    }

    #[test]
    fn punycode_matches_rfc_3492() {
        assert_eq!(normalize_site("他们为什么不说中文.cn"), Ok("xn--ihqwcrb4cv8a8dqg056pqjye.cn".into()));
        // A page whose address still has the Unicode form matches the same rule.
        let site = normalize_site("bücher.de").unwrap();
        let g = rules(&[(&site, Level::Read)]);
        assert_eq!(g.level("https://xn--bcher-kva.de"), Some(Level::Read));
        assert_eq!(g.level("https://shop.bücher.de"), Some(Level::Read));
    }

    #[test]
    fn saved_sites_keep_their_kind() {
        assert_eq!(stored_site("https://github.com").as_deref(), Some("https://github.com"));
        assert_eq!(stored_site("HTTPS://GitHub.com:443/").as_deref(), Some("https://github.com"));
        assert_eq!(stored_site("http://localhost:3000").as_deref(), Some("http://localhost:3000"));
        assert_eq!(stored_site("GitHub.com").as_deref(), Some("github.com"));
        assert_eq!(stored_site("www.github.com").as_deref(), Some("www.github.com"), "a saved host isn't widened");
        assert_eq!(stored_site("bücher.de").as_deref(), Some("xn--bcher-kva.de"));
        for bad in ["", "ftp://x.com", "a..com", "https://", "x y.com", "https://a.com/path"] {
            assert_eq!(stored_site(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn reading_follows_the_level() {
        let g = rules(&[("mybank.com", Level::Blocked), ("news.example", Level::Read), ("github.com", Level::Act)]);
        assert_eq!(check_read("https://www.mybank.com", &g), Decision::Deny("Not allowed on mybank.com (No access).".into()));
        assert_eq!(check_read("https://news.example", &g), Decision::Run);
        assert_eq!(check_read("https://github.com", &g), Decision::Run);
        assert_eq!(check_read("https://unlisted.org", &g), Decision::Run);
    }

    #[test]
    fn acting_follows_the_level_and_the_switch() {
        let plain = Target { label: "Next".into(), ..Default::default() };
        let buy = Target { label: "Buy".into(), sensitive: Some("purchase".into()), password: false };
        let mut g = rules(&[("mybank.com", Level::Blocked), ("news.example", Level::Read), ("github.com", Level::Act)]);
        let page = |o: &str, t: &Target, g: &Grants| check_page(o, "Click", t, g, false);
        assert_eq!(page("https://mybank.com", &plain, &g), Decision::Deny("Not allowed on mybank.com (No access).".into()));
        assert_eq!(page("https://news.example", &plain, &g), Decision::Deny("news.example is read only for the agent. Tell the user what to do there.".into()));
        assert_eq!(page("https://gist.github.com", &plain, &g), Decision::Run);
        assert!(matches!(page("https://github.com", &buy, &g), Decision::Ask(Approval::Sensitive { .. })), "sensitive still asks on Can act sites");
        // Read only and No access refuse even a sensitive target (no question at all).
        assert!(matches!(page("https://news.example", &buy, &g), Decision::Deny(_)));
        assert!(matches!(page("https://mybank.com", &buy, &g), Decision::Deny(_)));
        // Unlisted: ask; once allowed for the task, run.
        assert_eq!(page("https://shop.com", &plain, &g), Decision::Ask(Approval::Site { origin: "https://shop.com".into() }));
        g.task_sites.insert("https://shop.com".into());
        assert_eq!(page("https://shop.com", &plain, &g), Decision::Run);
        assert!(matches!(page("https://shop.com", &buy, &g), Decision::Ask(Approval::Sensitive { .. })));
        // A rule set during the task wins over "Only this task".
        g.set_rule("shop.com", Some(Level::Read));
        assert!(matches!(page("https://shop.com", &plain, &g), Decision::Deny(_)));
        // The switch stops clicking and typing everywhere, Can act sites too.
        g.switches.act = false;
        assert_eq!(page("https://github.com", &plain, &g), Decision::Deny("The user turned off clicking and typing for the agent.".into()));
        // The fixed limits come first whatever the level.
        g.switches.act = true;
        let pw = Target { password: true, ..Default::default() };
        assert!(matches!(check_page("https://github.com", "Type into", &pw, &g, false), Decision::Deny(m) if m.contains("password")));
        assert!(matches!(check_page("https://github.com", "Click", &plain, &g, true), Decision::Deny(m) if m.contains("sign-in")));
    }

    #[test]
    fn signing_in_needs_a_site_the_agent_may_act_on() {
        let mut g = rules(&[("mybank.com", Level::Blocked), ("news.example", Level::Read), ("github.com", Level::Act)]);
        // No access never gets a login; Read only never types one.
        assert_eq!(check_sign_in("https://mybank.com", &g, false), Decision::Deny("Not allowed on mybank.com (No access).".into()));
        assert_eq!(check_sign_in("https://www.mybank.com", &g, false), Decision::Deny("Not allowed on mybank.com (No access).".into()));
        assert!(matches!(check_sign_in("https://news.example", &g, false), Decision::Deny(m) if m.contains("read only") && m.contains("ask_user_to")));
        // Can act, and sites not listed (the sign-in's own question asks): run.
        assert_eq!(check_sign_in("https://github.com", &g, false), Decision::Run);
        assert_eq!(check_sign_in("https://unlisted.example", &g, false), Decision::Run);
        // Never over http, never in the sign-in tab, never with clicking and typing off.
        assert!(matches!(check_sign_in("http://unlisted.example", &g, false), Decision::Deny(m) if m.contains("https")));
        assert!(matches!(check_sign_in("https://github.com", &g, true), Decision::Deny(m) if m.contains("sign-in tab")));
        assert!(matches!(check_sign_in("", &g, false), Decision::Deny(_)));
        g.switches.act = false;
        assert_eq!(check_sign_in("https://github.com", &g, false), Decision::Deny("The user turned off clicking and typing for the agent.".into()));
        // And typing into a password field is still refused outright.
        g.switches.act = true;
        let pw = Target { password: true, ..Default::default() };
        assert!(matches!(check_page("https://github.com", "Type into", &pw, &g, false), Decision::Deny(m) if m.contains("password")));
    }

    #[test]
    fn navigation_follows_levels_and_the_switch() {
        let mut g = rules(&[("mybank.com", Level::Blocked), ("news.example", Level::Read), ("https://shop.com", Level::Act)]);
        let nav = |url: &str, g: &Grants| check_navigate(url, g, UI, NTP);
        // No access: not even a plain address.
        assert_eq!(nav("https://www.mybank.com/", &g), Decision::Deny("Not allowed on mybank.com (No access).".into()));
        assert!(matches!(nav("https://mybank.com/login?x=1", &g), Decision::Deny(_)));
        // Read only and Can act sites open freely, paths and all.
        assert_eq!(nav("https://news.example/story?id=4", &g), Decision::Run);
        assert_eq!(nav("https://shop.com/cart?id=4", &g), Decision::Run);
        // ...but not with a user name in the address.
        assert!(matches!(nav("https://secret@news.example/", &g), Decision::Ask(_)));
        // An "Only this task" site opens too.
        g.task_sites.insert("https://forum.org".into());
        assert_eq!(nav("https://forum.org/t/1", &g), Decision::Run);
        // With the switch off, a site the user didn't name, allow or have open is refused
        // instead of asked, plain address or not.
        g.switches.navigate = false;
        let off = Decision::Deny("The user turned off opening sites they didn't name.".into());
        assert_eq!(nav("https://unnamed.com/", &g), off);
        assert_eq!(nav("https://unnamed.com/?q=1", &g), off);
        assert_eq!(nav("https://news.example/story", &g), Decision::Run);
        assert_eq!(nav("https://forum.org/t/2", &g), Decision::Run);
        g.user_hosts.insert("named.com".into());
        assert_eq!(nav("https://www.named.com/x", &g), Decision::Run);
        g.open_hosts.insert("open.com".into());
        assert_eq!(nav("https://open.com/page", &g), Decision::Run);
        g.seen.insert("https://linked.com/a".into());
        assert_eq!(nav("https://linked.com/a", &g), Decision::Run);
        assert!(matches!(nav("https://mybank.com/", &g), Decision::Deny(m) if m.contains("No access")));
        assert_eq!(nav(NTP, &g), Decision::Run);
    }

    #[test]
    fn history_switch() {
        let mut g = Grants::default();
        assert_eq!(check_history(&g), Decision::Run);
        g.switches.history = false;
        assert_eq!(check_history(&g), Decision::Deny("The user turned off history search for the agent.".into()));
        let mut s = Switches::default();
        assert!(s.set("navigate", false) && !s.navigate && s.history && s.act);
        assert!(!s.set("everything", false));
    }

    #[test]
    fn connected_tools_follow_their_hints_and_the_user() {
        let mut g = Grants::default();
        let ask = |every| Decision::Ask(Approval::McpServer { server: "linear".into(), name: "Linear".into(), what: "Create issue".into(), every });
        let check = |g: &Grants, read_only, destructive, ask_every| check_mcp("linear", "Linear", "Create issue", read_only, destructive, ask_every, g);
        assert_eq!(check(&g, true, false, false), Decision::Run);
        assert_eq!(check(&g, false, false, false), ask(false));
        assert!(matches!(check(&g, false, true, false), Decision::Ask(Approval::McpDestructive { .. })));
        // "Allow for this chat" covers its writes, never what's destructive.
        g.mcp_chat.insert("linear".into());
        assert_eq!(check(&g, false, false, false), Decision::Run);
        assert!(matches!(check(&g, false, true, false), Decision::Ask(Approval::McpDestructive { .. })));
        assert_eq!(check_mcp("jira", "Jira", "x", false, false, false, &g), Decision::Ask(Approval::McpServer { server: "jira".into(), name: "Jira".into(), what: "x".into(), every: false }));
        // "Ask before every tool": its hints aren't trusted, and nothing is remembered.
        assert_eq!(check(&g, true, false, true), ask(true));
        assert_eq!(check(&g, false, false, true), ask(true));
    }
}
