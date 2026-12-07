//! The safety rules every tool call passes before it runs. Each check answers Run, Ask (with
//! the approval to show) or Deny.
//!
//! - Actions that can't be undone always ask.
//! - Clicking and typing on a site needs the user's go-ahead for that site, once. Targets the
//!   page script labels as sensitive (submit, pay, buy, send, delete, post, sign in) ask every
//!   time; that labelling is best effort, the per-site rule is the guarantee.
//! - Password fields and the sign-in tab are never touched.
//! - A URL the agent puts together could carry the user's data out, so going somewhere runs
//!   without asking only for links seen on pages the agent read, a plain site address, or sites
//!   the user allowed or named. Anything else shows the full address first. A site address is
//!   plain without a user name in it and with a host of ordinary length: a long made-up host
//!   name can carry data too. That narrows what a host name can carry; it doesn't close it.
//! - Typing text read on one site into another asks first: it's a way out for what the agent
//!   read (a page can ask it to paste your mail into a form elsewhere). Text the user wrote,
//!   or read on the same site, doesn't ask.

use std::collections::{BTreeSet, HashSet};

use super::reads::Reads;

#[derive(Default, Debug)]
pub struct Grants {
    /// Sites (origins) the user let the agent click and type on. Kept across conversations.
    pub sites: BTreeSet<String>,
    /// Links on pages the agent read in this conversation.
    pub seen: HashSet<String>,
    /// Hosts the user named in this conversation.
    pub user_hosts: HashSet<String>,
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
    let bare = (u.rest.is_empty() || u.rest == "/") && !u.userinfo && plain_host(&u.host);
    let seen = g.seen.contains(link_key(url));
    let allowed_site = !u.userinfo && (g.sites.contains(&u.origin) || g.user_hosts.iter().any(|h| host_matches(&u.host, h)));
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
    if target.sensitive.is_some() {
        let label = if target.label.is_empty() { "this".to_string() } else { format!("“{}”", short(&target.label, 60)) };
        return Decision::Ask(Approval::Sensitive { origin: origin.into(), what: format!("{verb} {label}") });
    }
    if g.sites.contains(origin) { Decision::Run } else { Decision::Ask(Approval::Site { origin: origin.into() }) }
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
    if !g.sites.contains(origin) {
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
        g.sites.insert("https://shop.com".into());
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
        g.sites.insert("https://shop.com".into());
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
        g.sites.insert(o.into());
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
        g.sites.clear();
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
    fn hosts_the_user_names() {
        let hosts = hosts_in("compare prices on amazon.co.uk and https://www.ebay.com/x, then tell me. Thanks!");
        assert_eq!(hosts, vec!["amazon.co.uk".to_string(), "www.ebay.com".to_string()]);
        assert!(hosts_in("version 1.2 is out, e.g. today").is_empty());
        assert_eq!(site_name("https://www.github.com"), "github.com");
        assert_eq!(short("abcdef", 4), "abc…");
    }
}
