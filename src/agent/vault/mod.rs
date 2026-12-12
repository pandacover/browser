//! Sign-ins the agent can use (spec 15): logins (and their authenticator keys) and payment
//! cards the user saved for it. The agent never sees a secret: `sign_in`, `fill_code` and
//! `fill_card` put values straight from the credential store into the page, after the browser
//! (not the model, not the page) has matched the tab's origin, and after the user approved.
//!
//! - The index, without secrets, is `vault.json` in the profile; each entry's secrets are one
//!   credential-store item, `vault:<id>` (`Keyring`; the system's in the browser, a map in tests).
//! - An entry is used only on its exact origins: https, the host it was saved for and its
//!   `www.` form (or the exact origin with a port). Never another subdomain, a lookalike, or
//!   http.
//! - How each use is approved is the entry's `Use`: ask every time (the default), ask once per
//!   task, always (confirmed with Windows Hello or Touch ID, and back to asking after 30 days
//!   unused), never. Cards ask every time, whatever else is set.
//! - Every fill, refusal and "no" is logged in `vault-log.json` for 30 days, without secrets.

mod csv;
pub mod totp;
pub mod verify;

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

use serde_json::{Value, json};
use zeroize::Zeroizing;

use super::policy;
use crate::browser::{ProfileId, prefer_profile};

/// "Allow for this task" lasts this long at most (or until the task ends).
pub const TASK_GRANT: u64 = 2 * 3600;
/// "Just this once" covers one sign-in, which may take two pages (username, then password).
pub const ONCE_GRANT: u64 = 5 * 60;
/// "Always" goes back to asking after this long unused.
pub const UNUSED_EXPIRY: u64 = 30 * 86400;
/// The activity log keeps this long.
pub const LOG_KEEP: u64 = 30 * 86400;
const DAY: u64 = 86400;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Login,
    Card,
}

/// When the agent may use an entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Use {
    /// Ask every time (the default).
    Ask,
    /// Ask once per task.
    Task,
    /// Don't ask (confirmed with the system's verification; lapses after 30 days unused).
    Always,
    /// Never: the agent doesn't even see it.
    Never,
}

impl Use {
    pub fn name(self) -> &'static str {
        match self {
            Use::Ask => "ask",
            Use::Task => "task",
            Use::Always => "always",
            Use::Never => "never",
        }
    }

    pub fn from_name(s: &str) -> Option<Use> {
        match s {
            "ask" => Some(Use::Ask),
            "task" => Some(Use::Task),
            "always" => Some(Use::Always),
            "never" => Some(Use::Never),
            _ => None,
        }
    }
}

/// What a fill is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    SignIn,
    Code,
    Card,
}

impl What {
    fn name(self) -> &'static str {
        match self {
            What::SignIn => "sign-in",
            What::Code => "code",
            What::Card => "card",
        }
    }
}

/// An entry in the index: nothing secret.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub id: String,
    /// As the user sees it: "github.com" ("" for a card).
    pub site: String,
    /// The exact origins it's filled on ("https://github.com", "https://www.github.com").
    pub origins: Vec<String>,
    /// The account; for a card, its label ("Visa ·· 4242").
    pub username: String,
    pub kind: Kind,
    /// The saved profile for this login.
    pub profile: Option<ProfileId>,
    /// Distinguish a login bound to Main (which has no profile ID) from a
    /// legacy, unassigned login. Saved profiles always have an ID.
    pub bound: bool,
    pub policy: Use,
    pub added: u64,
    /// When it was last filled (0: never).
    pub last_used: u64,
    /// When "Always" was confirmed.
    pub always_since: u64,
    /// "Always" lapsed (30 days unused) and went back to asking.
    pub lapsed: bool,
    /// It has an authenticator key (for fill_code).
    pub totp: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum LoginTarget {
    Shared,
    Space(Option<ProfileId>),
}

impl LoginTarget {
    fn profile(self) -> Option<ProfileId> {
        match self {
            Self::Shared => None,
            Self::Space(profile) => profile,
        }
    }

    fn matches(self, entry: &Entry) -> bool {
        entry.kind == Kind::Login && entry.profile == self.profile() && entry.bound == (self != Self::Shared)
    }
}

impl Entry {
    fn to_json(&self) -> Value {
        json!({
            "id": self.id, "site": self.site, "origins": self.origins, "username": self.username,
            "kind": if self.kind == Kind::Card { "card" } else { "login" }, "policy": self.policy.name(),
            "added": self.added, "last_used": self.last_used, "always_since": self.always_since,
            "lapsed": self.lapsed, "totp": self.totp, "profile": self.profile, "bound": self.bound,
        })
    }

    fn from_json(v: &Value) -> Option<Entry> {
        let s = |k: &str| v[k].as_str().map(str::to_string);
        let kind = match v["kind"].as_str()? {
            "login" => Kind::Login,
            "card" => Kind::Card,
            _ => return None,
        };
        // Origins are checked again as they're read: a hand-edited file can't widen them.
        let origins: Vec<String> = v["origins"].as_array()?.iter().filter_map(|o| o.as_str()).filter_map(page_origin).collect();
        if kind == Kind::Login && origins.is_empty() {
            return None;
        }
        let mut policy = Use::from_name(v["policy"].as_str().unwrap_or("ask")).unwrap_or(Use::Ask);
        if kind == Kind::Card && matches!(policy, Use::Always | Use::Task) {
            policy = Use::Ask;
        }
        Some(Entry {
            id: s("id").filter(|id| valid_id(id))?,
            site: s("site").unwrap_or_default(),
            origins,
            username: s("username").unwrap_or_default(),
            kind,
            profile: if kind == Kind::Login { v["profile"].as_u64().and_then(|id| ProfileId::try_from(id).ok()) } else { None },
            bound: kind == Kind::Login && (v["bound"] == true || v["profile"].is_u64()),
            policy,
            added: v["added"].as_u64().unwrap_or(0),
            last_used: v["last_used"].as_u64().unwrap_or(0),
            always_since: v["always_since"].as_u64().unwrap_or(0),
            lapsed: v["lapsed"] == true,
            totp: v["totp"] == true,
        })
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Where secrets are kept: the system's credential store in the browser (`System`), a map in
/// tests. Values are wiped when dropped.
pub trait Keyring {
    fn save(&self, name: &str, secret: &str) -> Result<(), String>;
    fn load(&self, name: &str) -> Option<Zeroizing<String>>;
    fn delete(&self, name: &str);
}

/// Windows Credential Manager or the macOS Keychain (`creds`).
pub struct System;

impl Keyring for System {
    fn save(&self, name: &str, secret: &str) -> Result<(), String> {
        super::creds::save(name, secret)
    }
    fn load(&self, name: &str) -> Option<Zeroizing<String>> {
        super::creds::load(name).map(Zeroizing::new)
    }
    fn delete(&self, name: &str) {
        super::creds::delete(name)
    }
}

/// In memory, for tests: never the real credential store.
#[derive(Clone, Default)]
pub struct Memory(pub std::rc::Rc<std::cell::RefCell<HashMap<String, String>>>);

impl Keyring for Memory {
    fn save(&self, name: &str, secret: &str) -> Result<(), String> {
        self.0.borrow_mut().insert(name.to_string(), secret.to_string());
        Ok(())
    }
    fn load(&self, name: &str) -> Option<Zeroizing<String>> {
        self.0.borrow().get(name).cloned().map(Zeroizing::new)
    }
    fn delete(&self, name: &str) {
        self.0.borrow_mut().remove(name);
    }
}

fn key_name(id: &str) -> String {
    format!("vault:{id}")
}

/// One field's value for the page, straight from the store.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Username,
    Password,
    Code,
    CardNumber,
    /// "MM/YY".
    CardExp,
    CardExpMonth,
    CardExpYear,
    CardCsc,
    CardName,
}

impl Field {
    /// The page script's name for it (`loginForm`, `cardForm`).
    pub fn from_name(s: &str) -> Option<Field> {
        Some(match s {
            "username" => Field::Username,
            "password" => Field::Password,
            "code" => Field::Code,
            "number" => Field::CardNumber,
            "exp" => Field::CardExp,
            "exp-month" => Field::CardExpMonth,
            "exp-year" => Field::CardExpYear,
            "csc" => Field::CardCsc,
            "name" => Field::CardName,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Field::Username => "username",
            Field::Password => "password",
            Field::Code => "code",
            Field::CardNumber => "number",
            Field::CardExp => "exp",
            Field::CardExpMonth => "exp-month",
            Field::CardExpYear => "exp-year",
            Field::CardCsc => "csc",
            Field::CardName => "name",
        }
    }
}

/// Whether a use runs now or asks first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Need {
    Run,
    Ask,
}

/// What the user allowed during a task.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// This sign-in (5 minutes, until the password is in).
    Once,
    /// The rest of the task (2 hours at most).
    Task,
}

/// A line of the activity log. No secrets: the site, the account's name, the task.
#[derive(Clone, Debug, PartialEq)]
pub struct LogLine {
    pub at: u64,
    pub site: String,
    pub account: String,
    pub task: String,
    /// "sign-in", "code" or "card".
    pub what: String,
    /// "filled", "refused" or "declined".
    pub outcome: String,
    pub why: String,
}

impl LogLine {
    fn to_json(&self) -> Value {
        json!({ "at": self.at, "site": self.site, "account": self.account, "task": self.task, "what": self.what, "outcome": self.outcome, "why": self.why })
    }

    fn from_json(v: &Value) -> Option<LogLine> {
        let s = |k: &str| v[k].as_str().unwrap_or_default().to_string();
        Some(LogLine { at: v["at"].as_u64()?, site: s("site"), account: s("account"), task: s("task"), what: s("what"), outcome: s("outcome"), why: s("why") })
    }
}

/// What the user allowed during one task. Each task has its own (spec 08); the browser swaps
/// them in and out with `swap_grants`.
#[derive(Default, Debug)]
pub struct Grants {
    /// Entries allowed for this task, and when.
    task: HashMap<String, u64>,
    /// Entries allowed once, and when.
    once: HashMap<String, u64>,
    /// Entries signed in with during this task (their codes follow without asking again).
    signed_in: HashSet<String>,
}

impl Grants {
    pub fn is_empty(&self) -> bool {
        self.task.is_empty() && self.once.is_empty() && self.signed_in.is_empty()
    }
}

pub struct Vault {
    /// The profile folder (None: nothing is written, as in most tests).
    dir: Option<PathBuf>,
    keyring: Box<dyn Keyring>,
    entries: Vec<Entry>,
    log: Vec<LogLine>,
    grants: Grants,
}

/// The origin a saved entry is matched against, for a page's URL: https only, canonical
/// (lowercase, punycode, no default port). None for anything else.
pub fn page_origin(url: &str) -> Option<String> {
    let u = policy::parse_url(url)?;
    if u.scheme != "https" || u.userinfo {
        return None;
    }
    policy::stored_site(&u.origin)
}

/// A site the user typed (or a URL from an export): what to show, and the exact origins the
/// entry is filled on. https only.
pub fn site_origins(input: &str) -> Result<(String, Vec<String>), String> {
    let site = policy::normalize_site(input)?;
    if site.starts_with("http://") {
        return Err("Saved sign-ins are only used on https sites.".into());
    }
    if site.contains("://") {
        return Ok((site.trim_start_matches("https://").to_string(), vec![site]));
    }
    let mut origins = vec![format!("https://{site}")];
    let name_like = site.contains('.') && !site.starts_with('[') && !site.split('.').all(|l| l.bytes().all(|b| b.is_ascii_digit()));
    if name_like {
        origins.push(format!("https://www.{site}"));
    }
    Ok((site, origins))
}

/// "Visa ·· 4242".
pub fn card_label(number: &str) -> String {
    let d: String = number.chars().filter(char::is_ascii_digit).collect();
    let p = |n: usize| d.get(..n).and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
    let brand = if d.starts_with('4') {
        "Visa"
    } else if (51..=55).contains(&p(2)) || (2221..=2720).contains(&p(4)) {
        "Mastercard"
    } else if p(2) == 34 || p(2) == 37 {
        "Amex"
    } else if d.starts_with("6011") || d.starts_with("65") {
        "Discover"
    } else {
        "Card"
    };
    let last: String = d.chars().rev().take(4).collect::<Vec<_>>().into_iter().rev().collect();
    format!("{brand} ·· {last}")
}

fn luhn(digits: &str) -> bool {
    let sum: u32 = digits
        .chars()
        .rev()
        .filter_map(|c| c.to_digit(10))
        .enumerate()
        .map(|(i, d)| if i % 2 == 1 { if d * 2 > 9 { d * 2 - 9 } else { d * 2 } } else { d })
        .sum();
    sum % 10 == 0
}

/// "07/29", "7/2029", "07-29" → (7, 2029).
fn parse_expiry(s: &str) -> Option<(u32, u32)> {
    let (m, y) = s.trim().split_once(['/', '-', ' '])?;
    let m: u32 = m.trim().parse().ok().filter(|m| (1..=12).contains(m))?;
    let y = y.trim();
    let y: u32 = match y.len() {
        2 => 2000 + y.parse::<u32>().ok()?,
        4 => y.parse().ok()?,
        _ => return None,
    };
    Some((m, y))
}

impl Vault {
    /// The vault kept in `dir` (None keeps nothing on disk), with its secrets in `keyring`.
    pub fn open(dir: Option<&Path>, keyring: Box<dyn Keyring>, now: u64) -> Vault {
        let read = |name: &str| -> Vec<Value> {
            dir.and_then(|d| std::fs::read_to_string(d.join(name)).ok())
                .and_then(|t| serde_json::from_str::<Value>(&t).ok())
                .and_then(|v| v.as_array().cloned())
                .unwrap_or_default()
        };
        let entries = read("vault.json").iter().filter_map(Entry::from_json).collect();
        let log = read("vault-log.json").iter().filter_map(LogLine::from_json).collect();
        let mut v = Vault { dir: dir.map(Path::to_path_buf), keyring, entries, log, grants: Grants::default() };
        let lapsed = v.lapse(now);
        let trimmed = v.trim_log(now);
        if lapsed {
            v.save();
        }
        if trimmed {
            v.save_log();
        }
        v
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn entry(&self, id: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.id == id)
    }

    fn save(&self) {
        let _ = self.persist();
    }

    fn persist(&self) -> std::io::Result<()> {
        if let Some(dir) = &self.dir {
            let list: Vec<Value> = self.entries.iter().map(Entry::to_json).collect();
            crate::session::try_write_atomic(&dir.join("vault.json"), serde_json::to_string_pretty(&list).unwrap_or_default())?;
        }
        Ok(())
    }

    fn save_log(&self) {
        if let Some(dir) = &self.dir {
            let list: Vec<Value> = self.log.iter().map(LogLine::to_json).collect();
            crate::session::write_atomic(&dir.join("vault-log.json"), serde_json::to_string_pretty(&list).unwrap_or_default());
        }
    }

    /// "Always" goes back to asking after 30 days unused. True if any changed.
    fn lapse(&mut self, now: u64) -> bool {
        let mut changed = false;
        for e in &mut self.entries {
            if e.policy == Use::Always && now.saturating_sub(e.last_used.max(e.always_since)) > UNUSED_EXPIRY {
                e.policy = Use::Ask;
                e.lapsed = true;
                changed = true;
            }
        }
        changed
    }

    fn trim_log(&mut self, now: u64) -> bool {
        let before = self.log.len();
        self.log.retain(|l| now.saturating_sub(l.at) <= LOG_KEEP);
        self.log.len() != before
    }

    // ------------------------------------------------------------ changing the list

    /// Add a login (or, for the same site and username, replace its password and key).
    /// Returns its id.
    pub fn add_login(&mut self, site: &str, username: &str, password: &str, totp_key: &str, now: u64) -> Result<String, String> {
        self.save_login(site, username, password, totp_key, now, LoginTarget::Shared)
    }

    fn save_login(&mut self, site: &str, username: &str, password: &str, totp_key: &str, now: u64, target: LoginTarget) -> Result<String, String> {
        let (site, origins) = site_origins(site)?;
        let username = username.trim();
        if password.is_empty() {
            return Err("Type the password.".into());
        }
        let key = if totp_key.trim().is_empty() { None } else { Some(totp::parse_key(totp_key)?) };
        let secret = Zeroizing::new(
            json!({ "password": password, "totp_secret": key.as_ref().map(|k| totp_text(k)).unwrap_or_default() }).to_string(),
        );
        let existing = self.entries.iter().position(|e| target.matches(e) && e.site == site && e.username == username);
        let id = existing.map(|i| self.entries[i].id.clone()).unwrap_or_else(new_id);
        self.keyring.save(&key_name(&id), &secret)?;
        match existing {
            Some(i) => {
                self.entries[i].totp = key.is_some();
                self.entries[i].origins = origins;
            }
            None => self.entries.push(Entry {
                id: id.clone(),
                site,
                origins,
                username: username.to_string(),
                kind: Kind::Login,
                profile: target.profile(),
                bound: target != LoginTarget::Shared,
                policy: Use::Ask,
                added: now,
                last_used: 0,
                always_since: 0,
                lapsed: false,
                totp: key.is_some(),
            }),
        }
        self.sort();
        if let Err(error) = self.persist()
            && existing.is_none()
        {
            self.entries.retain(|entry| entry.id != id);
            self.keyring.delete(&key_name(&id));
            return Err(format!("Couldn’t save the sign-in. {error}"));
        }
        Ok(id)
    }

    /// Add a payment card. Returns its id.
    pub fn add_card(&mut self, number: &str, expiry: &str, cvc: &str, name: &str, now: u64) -> Result<String, String> {
        let digits = Zeroizing::new(number.chars().filter(char::is_ascii_digit).collect::<String>());
        let stray = number.chars().any(|c| !(c.is_ascii_digit() || c == ' ' || c == '-'));
        if stray || !(12..=19).contains(&digits.len()) || !luhn(&digits) {
            return Err("That isn't a card number.".into());
        }
        let (m, y) = parse_expiry(expiry).ok_or("Type the expiry date as MM/YY.")?;
        let cvc = cvc.trim();
        if !(3..=4).contains(&cvc.len()) || !cvc.bytes().all(|b| b.is_ascii_digit()) {
            return Err("The security code is 3 or 4 digits.".into());
        }
        let id = new_id();
        let secret = Zeroizing::new(json!({ "number": *digits, "month": m, "year": y, "cvc": cvc, "name": name.trim() }).to_string());
        self.keyring.save(&key_name(&id), &secret)?;
        self.entries.push(Entry {
            id: id.clone(),
            site: String::new(),
            origins: Vec::new(),
            username: card_label(&digits),
            kind: Kind::Card,
            profile: None,
            bound: false,
            policy: Use::Ask,
            added: now,
            last_used: 0,
            always_since: 0,
            lapsed: false,
            totp: false,
        });
        self.sort();
        self.save();
        Ok(id)
    }

    /// The CSV Edge and Chrome export. Returns what happened, in a line for the panel.
    pub fn import(&mut self, text: &str, now: u64) -> Result<String, String> {
        self.import_passwords(text, now, LoginTarget::Shared)
    }

    /// Migration is additive, so a repeated import can't overwrite an edited sign-in.
    pub fn import_arc(&mut self, text: &str, now: u64, profile: Option<ProfileId>) -> Result<String, String> {
        self.import_passwords(text, now, LoginTarget::Space(profile))
    }

    fn import_passwords(&mut self, text: &str, now: u64, target: LoginTarget) -> Result<String, String> {
        let update_existing = target == LoginTarget::Shared;
        let (rows, mut skipped) = csv::sign_ins(text)
            .ok_or("That file isn't a password export. Choose a password export in CSV format.")?;
        let (mut added, mut updated, mut kept, mut failed) = (0, 0, 0, 0);
        let mut seen = HashSet::new();
        for row in rows {
            let https = !row.url.contains("://") || row.url.to_ascii_lowercase().starts_with("https://");
            let Some((site, _)) = site_origins(&row.url).ok().filter(|_| https) else {
                skipped += 1;
                continue;
            };
            if !seen.insert((site.clone(), row.username.clone())) {
                skipped += 1;
                continue;
            }
            let existed = self.entries.iter().any(|e| target.matches(e) && e.site == site && e.username == row.username);
            if existed && !update_existing {
                kept += 1;
                continue;
            }
            match self.save_login(&row.url, &row.username, &row.password, "", now, target) {
                Ok(_) if existed => updated += 1,
                Ok(_) => added += 1,
                Err(_) => failed += 1,
            }
        }
        let n = |k: usize, one: &str| if k == 1 { format!("1 {one}") } else { format!("{k} {one}s") };
        let mut parts = vec![format!("Imported {}", n(added, "sign-in"))];
        if updated > 0 {
            parts.push(format!("updated {}", n(updated, "password")));
        }
        if kept > 0 {
            parts.push(format!("kept {} already saved", n(kept, "sign-in")));
        }
        if update_existing && skipped + failed > 0 {
            parts.push(format!("skipped {} (not https, or missing a password)", skipped + failed));
        } else if skipped > 0 {
            parts.push(format!("skipped {skipped} duplicate or unsupported rows"));
        }
        if !update_existing && failed > 0 {
            parts.push(format!("couldn’t save {} to the system credential store", n(failed, "sign-in")));
        }
        Ok(format!("{}.", parts.join(", ")))
    }

    pub fn remove(&mut self, id: &str) {
        if self.entries.iter().any(|e| e.id == id) {
            self.keyring.delete(&key_name(id));
            self.entries.retain(|e| e.id != id);
            self.grants.task.remove(id);
            self.grants.once.remove(id);
            self.save();
        }
    }

    /// Turning an entry to Always needs the system's verification first.
    pub fn needs_verify(&self, id: &str, policy: Use) -> bool {
        policy == Use::Always && self.entry(id).is_some_and(|e| e.policy != Use::Always)
    }

    /// Set when the agent may use an entry. Always needs `verified`; cards can't be Always or
    /// once per task.
    pub fn set_policy(&mut self, id: &str, policy: Use, verified: bool, now: u64) -> Result<(), String> {
        let needs = self.needs_verify(id, policy);
        let e = self.entries.iter_mut().find(|e| e.id == id).ok_or("That sign-in isn't saved any more.")?;
        if e.kind == Kind::Card && matches!(policy, Use::Always | Use::Task) {
            return Err("Cards always ask first.".into());
        }
        if needs && !verified {
            return Err("Confirm it's you first.".into());
        }
        if policy == Use::Always && e.policy != Use::Always {
            e.always_since = now;
        }
        e.policy = policy;
        e.lapsed = false;
        if policy == Use::Never {
            self.grants.task.remove(id);
            self.grants.once.remove(id);
        }
        self.save();
        Ok(())
    }

    fn sort(&mut self) {
        self.entries.sort_by(|a, b| (a.kind == Kind::Card, &a.site, &a.username).cmp(&(b.kind == Kind::Card, &b.site, &b.username)));
    }

    /// Set the preferred saved profile for a login. The caller validates that the profile exists.
    pub fn set_profile(&mut self, id: &str, profile: Option<ProfileId>) -> Result<(), String> {
        self.assign_login(id, profile, profile.is_some())
    }

    pub fn assign_to_space(&mut self, id: &str, profile: Option<ProfileId>) -> Result<(), String> {
        self.assign_login(id, profile, true)
    }

    fn assign_login(&mut self, id: &str, profile: Option<ProfileId>, bound: bool) -> Result<(), String> {
        let index = self.entries.iter().position(|e| e.id == id && e.kind == Kind::Login).ok_or("That sign-in is no longer saved.")?;
        let entry = &self.entries[index];
        if self.entries.iter().any(|e| e.id != id && e.kind == Kind::Login && e.profile == profile && e.bound == bound
            && e.site == entry.site && e.username == entry.username)
        {
            return Err("This account is already saved here.".into());
        }
        let previous = (entry.profile, entry.bound);
        self.entries[index].profile = profile;
        self.entries[index].bound = bound;
        if let Err(error) = self.persist() {
            (self.entries[index].profile, self.entries[index].bound) = previous;
            return Err(format!("Couldn’t save the change. {error}"));
        }
        Ok(())
    }

    /// Keep the saved logins when their browser profile is deleted.
    pub fn untie_profile(&mut self, profile: ProfileId) {
        let mut changed = false;
        for entry in self.entries.iter_mut().filter(|e| e.profile == Some(profile)) {
            entry.profile = None;
            entry.bound = false;
            changed = true;
        }
        if changed {
            self.save();
        }
    }

    // ------------------------------------------------------------ using it

    /// The logins the agent may use on a page (exact origin, not Never).
    pub fn logins_for(&self, url: &str) -> Vec<&Entry> {
        let Some(origin) = page_origin(url) else { return Vec::new() };
        self.entries.iter().filter(|e| e.kind == Kind::Login && e.policy != Use::Never && e.origins.contains(&origin)).collect()
    }

    /// Find the named login or the unique login for the best matching profile.
    pub fn pick(&self, url: &str, username: Option<&str>, tab_profile: Option<ProfileId>) -> Result<&Entry, String> {
        let site = policy::site_name(&policy::origin_of(url));
        if page_origin(url).is_none() {
            return Err(format!("Saved sign-ins are only filled on https pages, and {site} isn't one. Ask the user to sign in with ask_user_to."));
        }
        let mut list = self.logins_for(url);
        list.retain(|e| !e.bound || e.profile == tab_profile);
        if tab_profile.is_some() {
            prefer_profile(&mut list, tab_profile, |e| e.profile);
        } else {
            list.sort_by_key(|e| !e.bound);
        }
        let username = username.map(str::trim).filter(|u| !u.is_empty());
        let names = || list.iter().map(|e| if e.username.is_empty() { "(no username)".to_string() } else { e.username.clone() }).collect::<Vec<_>>().join(", ");
        match (list.as_slice(), username) {
            ([], _) => Err(format!("No sign-in for {site} is saved for the agent. Ask the user to sign in with ask_user_to.")),
            (_, Some(u)) => list.iter().copied().find(|e| e.username.eq_ignore_ascii_case(u)).ok_or_else(|| format!("No sign-in for {u} on {site} is saved. Saved: {}.", names())),
            ([one], None) => Ok(one),
            ([first, second, ..], None) if first.bound && !second.bound => Ok(first),
            (_, None) => Err(format!("Several sign-ins for {site} are saved: {}. Call sign_in again with the username to use.", names())),
        }
    }

    /// The login whose code to fill on a page: the only one there with an authenticator key,
    /// or the one signed in with during this task.
    pub fn pick_code(&self, url: &str, tab_profile: Option<ProfileId>) -> Result<&Entry, String> {
        let site = policy::site_name(&policy::origin_of(url));
        let list: Vec<&Entry> = self.logins_for(url).into_iter().filter(|e| e.totp && (!e.bound || e.profile == tab_profile)).collect();
        let signed: Vec<&Entry> = list.iter().copied().filter(|e| self.grants.signed_in.contains(&e.id)).collect();
        match (list.as_slice(), signed.as_slice()) {
            ([], _) => Err(format!("No authenticator key is saved for {site}. Ask the user for the code with ask_user_to.")),
            ([one], _) | (_, [one]) => Ok(one),
            _ => Err(format!("Several sign-ins for {site} have codes. Sign in with sign_in first, so the code is for that account.")),
        }
    }

    /// The card to fill: the only one, or the first (the question names it).
    pub fn card(&self) -> Option<&Entry> {
        self.entries.iter().find(|e| e.kind == Kind::Card && e.policy != Use::Never)
    }

    /// Run now or ask first, from the entry's setting and what the user allowed this task.
    pub fn decide(&mut self, id: &str, what: What, now: u64) -> Need {
        if self.lapse(now) {
            self.save();
        }
        let Some(e) = self.entry(id) else { return Need::Ask };
        if e.kind == Kind::Card || what == What::Card || e.policy == Use::Never {
            return Need::Ask;
        }
        if what == What::Code && self.grants.signed_in.contains(id) {
            return Need::Run;
        }
        let task = self.grants.task.get(id).is_some_and(|&at| now.saturating_sub(at) < TASK_GRANT);
        let once = self.grants.once.get(id).is_some_and(|&at| now.saturating_sub(at) < ONCE_GRANT);
        if e.policy == Use::Always || task || once { Need::Run } else { Need::Ask }
    }

    /// The user said yes to a question about an entry.
    pub fn grant(&mut self, id: &str, scope: Scope, now: u64) {
        match scope {
            Scope::Once => self.grants.once.insert(id.to_string(), now),
            Scope::Task => self.grants.task.insert(id.to_string(), now),
        };
    }

    /// An entry was filled into a page. A sign-in's password ends a "just this once".
    pub fn filled(&mut self, id: &str, what: What, password: bool, now: u64) {
        if let Some(e) = self.entries.iter_mut().find(|e| e.id == id) {
            e.last_used = now;
        }
        if what == What::Card || password {
            self.grants.once.remove(id);
        }
        if what != What::Card {
            self.grants.signed_in.insert(id.to_string());
        }
        self.save();
    }

    /// The task ended: what was allowed for it ends too.
    pub fn end_task(&mut self) {
        self.grants = Grants::default();
    }

    /// Trade the current task's grants for another task's.
    pub fn swap_grants(&mut self, other: &mut Grants) {
        std::mem::swap(&mut self.grants, other);
    }

    /// One field's value, straight from the store (None if it has none).
    pub fn value(&self, id: &str, field: Field, now: u64) -> Option<Zeroizing<String>> {
        let e = self.entry(id)?;
        let raw = self.keyring.load(&key_name(id))?;
        let v = Wiped(serde_json::from_str(&raw).ok()?);
        let s = |k: &str| v[k].as_str().map(|s| Zeroizing::new(s.to_string()));
        let num = |k: &str| v[k].as_u64().unwrap_or(0);
        let out = match (e.kind, field) {
            (Kind::Login, Field::Username) => Some(Zeroizing::new(e.username.clone())),
            (Kind::Login, Field::Password) => s("password"),
            (Kind::Login, Field::Code) => {
                let key = s("totp_secret").filter(|k| !k.is_empty())?;
                let bytes = totp::parse_key(&key).ok()?;
                Some(totp::code(&bytes, now, 6))
            }
            (Kind::Card, Field::CardNumber) => s("number"),
            (Kind::Card, Field::CardExp) => Some(Zeroizing::new(format!("{:02}/{:02}", num("month"), num("year") % 100))),
            (Kind::Card, Field::CardExpMonth) => Some(Zeroizing::new(format!("{:02}", num("month")))),
            (Kind::Card, Field::CardExpYear) => Some(Zeroizing::new(num("year").to_string())),
            (Kind::Card, Field::CardCsc) => s("cvc"),
            (Kind::Card, Field::CardName) => s("name"),
            _ => None,
        };
        out.filter(|v| !v.is_empty())
    }

    /// Log a fill, a refusal or a "no".
    pub fn record(&mut self, site: &str, account: &str, task: &str, what: What, outcome: &str, why: &str, now: u64) {
        self.log.push(LogLine {
            at: now,
            site: site.to_string(),
            account: account.to_string(),
            task: policy::short(task, 80),
            what: what.name().to_string(),
            outcome: outcome.to_string(),
            why: policy::short(why, 200),
        });
        self.trim_log(now);
        self.save_log();
    }

    /// The log, newest first.
    pub fn activity(&self) -> impl Iterator<Item = &LogLine> {
        self.log.iter().rev()
    }

    // ------------------------------------------------------------ what others see

    /// For `list_sign_ins`: sites and usernames, no secrets, no settings. `usable` says whether
    /// the agent may act on an origin (sites with No access or Read only aren't listed).
    pub fn list_for_model(&self, usable: impl Fn(&str) -> bool) -> String {
        let mut by_site: Vec<(String, Vec<String>)> = Vec::new();
        for e in self.entries.iter().filter(|e| e.kind == Kind::Login && e.policy != Use::Never) {
            if !e.origins.first().is_some_and(|o| usable(o)) {
                continue;
            }
            let name = if e.username.is_empty() { "(no username)".to_string() } else { e.username.clone() } + if e.totp { " (6-digit codes too)" } else { "" };
            match by_site.iter_mut().find(|(s, _)| *s == e.site) {
                Some((_, list)) => list.push(name),
                None => by_site.push((e.site.clone(), vec![name])),
            }
        }
        let cards: Vec<&str> = self.entries.iter().filter(|e| e.kind == Kind::Card && e.policy != Use::Never).map(|e| e.username.as_str()).collect();
        if by_site.is_empty() && cards.is_empty() {
            return "No sign-ins are saved for the agent. Hand sign-ins to the user with ask_user_to.".into();
        }
        let mut out = String::new();
        if !by_site.is_empty() {
            out.push_str("Saved sign-ins (use sign_in on the site's sign-in page; you never see the passwords):\n");
            for (site, names) in by_site {
                out.push_str(&format!("- {site}: {}\n", names.join(", ")));
            }
        }
        if !cards.is_empty() {
            out.push_str(&format!("Saved cards (fill_card on a payment form; the user is asked every time): {}\n", cards.join(", ")));
        }
        out.trim_end().to_string()
    }

    /// The panel's list (no secrets).
    pub fn panel_json(&self, now: u64) -> Value {
        let entries: Vec<Value> = self
            .entries
            .iter()
            .map(|e| {
                json!({
                    "id": e.id, "site": e.site, "username": e.username,
                    "kind": if e.kind == Kind::Card { "card" } else { "login" },
                    "policy": e.policy.name(), "totp": e.totp, "lapsed": e.lapsed, "used": used_text(e.last_used, now),
                    "profile": e.profile,
                })
            })
            .collect();
        json!(entries)
    }

    /// The activity log for the panel, newest first.
    pub fn activity_json(&self, now: u64) -> Value {
        json!(self
            .activity()
            .map(|l| json!({ "when": when_text(l.at, now), "site": l.site, "account": l.account, "task": l.task, "what": l.what, "outcome": l.outcome, "why": l.why }))
            .collect::<Vec<_>>())
    }
}

/// Parsed secrets: their strings are wiped when dropped.
struct Wiped(Value);

impl std::ops::Deref for Wiped {
    type Target = Value;
    fn deref(&self) -> &Value {
        &self.0
    }
}

impl Drop for Wiped {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        if let Value::Object(m) = &mut self.0 {
            for v in m.values_mut() {
                if let Value::String(s) = v {
                    s.zeroize();
                }
            }
        }
    }
}

fn totp_text(key: &[u8]) -> String {
    // Kept as base32 (what the user pasted, tidied).
    const A: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let (mut out, mut buf, mut bits) = (String::new(), 0u32, 0u32);
    for &b in key {
        buf = (buf << 8) | b as u32;
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(A[((buf >> bits) & 31) as usize] as char);
        }
        buf &= (1 << bits) - 1;
    }
    if bits > 0 {
        out.push(A[((buf << (5 - bits)) & 31) as usize] as char);
    }
    out
}

fn new_id() -> String {
    super::oauth::random_token(9).replace('-', "_")
}

fn used_text(at: u64, now: u64) -> String {
    if at == 0 {
        return "Not used yet".into();
    }
    match now.saturating_sub(at) / DAY {
        0 => "Used today".into(),
        1 => "Used yesterday".into(),
        d => format!("Used {d} days ago"),
    }
}

fn when_text(at: u64, now: u64) -> String {
    let ago = now.saturating_sub(at);
    match ago {
        0..60 => "Just now".into(),
        60..3600 => format!("{} min ago", ago / 60),
        3600..DAY => format!("{} h ago", ago / 3600),
        _ if ago < 2 * DAY => "Yesterday".into(),
        _ => format!("{} days ago", ago / DAY),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_800_000_000;
    const PW: &str = "hunter2-VAULT-SECRET";
    const KEY: &str = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";

    fn vault() -> (Vault, Memory) {
        let m = Memory::default();
        (Vault::open(None, Box::new(m.clone()), NOW), m)
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("browser-test-vault-{name}-{}-{}", std::process::id(), new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn sites_become_exact_https_origins() {
        let o = |s: &str| site_origins(s).map(|(site, origins)| (site, origins.join(" ")));
        assert_eq!(o("github.com").unwrap(), ("github.com".into(), "https://github.com https://www.github.com".into()));
        assert_eq!(o("https://www.GitHub.com/login?x=1").unwrap(), ("github.com".into(), "https://github.com https://www.github.com".into()));
        assert_eq!(o("accounts.google.com").unwrap().1, "https://accounts.google.com https://www.accounts.google.com");
        assert_eq!(o("https://example.com:8443/").unwrap(), ("example.com:8443".into(), "https://example.com:8443".into()));
        assert_eq!(o("https://example.com:443").unwrap().1, "https://example.com https://www.example.com");
        assert_eq!(o("bücher.example").unwrap().0, "xn--bcher-kva.example");
        assert_eq!(o("10.0.0.1").unwrap().1, "https://10.0.0.1");
        assert_eq!(o("localhost").unwrap().1, "https://localhost");
        assert!(o("http://intranet").unwrap_err().contains("https"));
        assert!(o("http://github.com").unwrap_err().contains("https"));
        assert!(o("not a site").is_err());
        assert!(o("").is_err());
    }

    #[test]
    fn a_saved_login_matches_only_its_exact_origins() {
        let (mut v, _) = vault();
        v.add_login("github.com", "octo-me", PW, "", NOW).unwrap();
        v.add_login("bücher.example", "leser", PW, "", NOW).unwrap();
        fn names(v: &Vault, url: &str) -> String {
            v.logins_for(url).iter().map(|e| e.username.clone()).collect::<Vec<_>>().join(",")
        }
        let hit = |url: &str| names(&v, url);
        for url in ["https://github.com/login", "https://www.github.com/session", "https://GITHUB.com:443/", "https://github.com./login"] {
            assert_eq!(hit(url), "octo-me", "{url}");
        }
        for url in [
            "http://github.com/login",           // not https
            "https://github.com.evil.io/login",  // a lookalike ending
            "https://evilgithub.com/",           // a lookalike start
            "https://gist.github.com/",          // another subdomain
            "https://login.www.github.com/",     // under www
            "https://github.com:8443/",          // another port
            "https://evil.io/github.com",        // in the path
            "https://github.com@evil.io/",       // as user info
            "https://xn--gthub-2ta.com/",        // a punycode lookalike (gíthub)
            "https://gіthub.com/",               // a Cyrillic і
            "https://github.co/",                // another TLD
            "ftp://github.com/",
            "",
            "about:blank",
        ] {
            assert_eq!(hit(url), "", "{url}");
        }
        // An international name matches in either form the address shows.
        assert_eq!(hit("https://xn--bcher-kva.example/login"), "leser");
        assert_eq!(hit("https://bücher.example/login"), "leser");
        // An exact origin with a port matches only that.
        v.add_login("https://intranet.example:8443", "me", PW, "", NOW).unwrap();
        let hit = |url: &str| names(&v, url);
        assert_eq!(hit("https://intranet.example:8443/x"), "me");
        assert_eq!(hit("https://intranet.example/x"), "");
        assert_eq!(hit("https://www.intranet.example:8443/x"), "");
    }

    #[test]
    fn sign_in_prefers_the_tabs_profile_and_profile_deletion_keeps_the_login() {
        let dir = temp_dir("profile");
        let keyring = Memory::default();
        let mut v = Vault::open(Some(&dir), Box::new(keyring.clone()), NOW);
        let url = "https://github.com/login";
        let personal = v.add_login("github.com", "personal", PW, "", NOW).unwrap();
        let work = v.add_login("github.com", "work", PW, "", NOW).unwrap();
        assert!(v.pick(url, None, None).unwrap_err().contains("Several sign-ins"));

        v.set_profile(&work, Some(3)).unwrap();
        let mut v = Vault::open(Some(&dir), Box::new(keyring.clone()), NOW);
        assert_eq!(v.pick(url, None, Some(3)).unwrap().id, work);
        assert_eq!(v.pick(url, None, None).unwrap().id, personal);
        assert_eq!(v.pick(url, Some("personal"), Some(3)).unwrap().id, personal);

        let second = v.add_login("github.com", "work-admin", PW, "", NOW).unwrap();
        v.set_profile(&second, Some(3)).unwrap();
        assert!(v.pick(url, None, Some(3)).unwrap_err().contains("work, work-admin, personal"));
        v.untie_profile(3);
        let v = Vault::open(Some(&dir), Box::new(keyring), NOW);
        assert!(v.pick(url, None, Some(3)).unwrap_err().contains("personal, work, work-admin"));
        assert_eq!(&*v.value(&work, Field::Password, NOW).unwrap(), PW);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn picking_the_account() {
        let (mut v, _) = vault();
        assert!(v.pick("https://github.com/login", None, None).unwrap_err().contains("ask_user_to"));
        v.add_login("github.com", "octo-me", PW, "", NOW).unwrap();
        assert_eq!(v.pick("https://github.com/login", None, None).unwrap().username, "octo-me");
        assert!(v.pick("http://github.com/login", None, None).unwrap_err().contains("only filled on https"));
        v.add_login("github.com", "octo-work", PW, "", NOW).unwrap();
        let several = v.pick("https://github.com/login", None, None).unwrap_err();
        assert!(several.contains("octo-me") && several.contains("octo-work") && several.contains("username"), "{several}");
        assert_eq!(v.pick("https://github.com/login", Some("OCTO-WORK"), None).unwrap().username, "octo-work");
        assert!(v.pick("https://github.com/login", Some("someone"), None).unwrap_err().contains("Saved: octo-me, octo-work"));
        // Never is invisible.
        let work = v.pick("https://github.com/login", Some("octo-work"), None).unwrap().id.clone();
        v.set_policy(&work, Use::Never, false, NOW).unwrap();
        assert_eq!(v.pick("https://github.com/login", None, None).unwrap().username, "octo-me");
        assert!(v.pick("https://github.com/login", Some("octo-work"), None).is_err());
    }

    #[test]
    fn adding_checks_what_was_typed_and_replaces_the_same_account() {
        let (mut v, m) = vault();
        assert_eq!(v.add_login("github.com", "me", "", "", NOW).unwrap_err(), "Type the password.");
        assert!(v.add_login("http://github.com", "me", PW, "", NOW).is_err());
        assert!(v.add_login("github.com", "me", PW, "not a key!", NOW).unwrap_err().contains("setup key"));
        let id = v.add_login("https://github.com/login", " me ", PW, KEY, NOW).unwrap();
        assert_eq!((v.entries().len(), v.entry(&id).unwrap().username.as_str(), v.entry(&id).unwrap().totp), (1, "me", true));
        assert_eq!(v.entry(&id).unwrap().policy, Use::Ask, "the default asks every time");
        // The same site and user: the password is replaced, the entry kept.
        assert_eq!(v.add_login("www.github.com", "me", "new-pass", "", NOW).unwrap(), id);
        assert_eq!((v.entries().len(), v.entry(&id).unwrap().totp), (1, false));
        assert_eq!(v.value(&id, Field::Password, NOW).unwrap().as_str(), "new-pass");
        v.remove(&id);
        assert!(v.entries().is_empty());
        assert!(m.0.borrow().is_empty(), "removing deletes the secret too");
    }

    #[test]
    fn values_come_from_the_store_and_codes_are_computed() {
        let (mut v, m) = vault();
        let id = v.add_login("github.com", "octo-me", PW, KEY, NOW).unwrap();
        assert!(m.0.borrow()[&format!("vault:{id}")].contains(PW), "secrets live in the keyring");
        assert_eq!(v.value(&id, Field::Username, NOW).unwrap().as_str(), "octo-me");
        assert_eq!(v.value(&id, Field::Password, NOW).unwrap().as_str(), PW);
        // RFC 6238's key at t=59 (6 digits).
        assert_eq!(v.value(&id, Field::Code, 59).unwrap().as_str(), "287082");
        assert!(v.value(&id, Field::CardNumber, NOW).is_none());
        let plain = v.add_login("example.com", "x", PW, "", NOW).unwrap();
        assert!(v.value(&plain, Field::Code, NOW).is_none());
        // Gone from the store: nothing.
        m.0.borrow_mut().clear();
        assert!(v.value(&id, Field::Password, NOW).is_none());
    }

    #[test]
    fn codes_are_for_the_account_signed_in_with() {
        let (mut v, _) = vault();
        let url = "https://github.com/sessions/two-factor";
        assert!(v.pick_code(url, None).unwrap_err().contains("ask_user_to"));
        v.add_login("github.com", "plain", PW, "", NOW).unwrap();
        assert!(v.pick_code(url, None).unwrap_err().contains("No authenticator key"), "a login without a key has no codes");
        let me = v.add_login("github.com", "octo-me", PW, KEY, NOW).unwrap();
        assert_eq!(v.pick_code(url, None).unwrap().id, me);
        assert!(v.pick_code("https://gist.github.com/2fa", None).is_err(), "only its exact origins");
        let work = v.add_login("github.com", "octo-work", PW, KEY, NOW).unwrap();
        assert!(v.pick_code(url, None).unwrap_err().contains("sign_in first"));
        v.grant(&work, Scope::Once, NOW);
        v.filled(&work, What::SignIn, true, NOW);
        assert_eq!(v.pick_code(url, None).unwrap().id, work);
    }

    #[test]
    fn cards_check_the_number_and_always_ask() {
        let (mut v, _) = vault();
        assert_eq!(v.add_card("4242 4242 4242 4241", "07/29", "123", "Ada", NOW).unwrap_err(), "That isn't a card number.");
        assert_eq!(v.add_card("4242x4242424242", "07/29", "123", "Ada", NOW).unwrap_err(), "That isn't a card number.");
        assert!(v.add_card("4242 4242 4242 4242", "13/29", "123", "Ada", NOW).unwrap_err().contains("MM/YY"));
        assert!(v.add_card("4242 4242 4242 4242", "07/29", "12", "Ada", NOW).unwrap_err().contains("3 or 4"));
        let id = v.add_card("4242-4242-4242-4242", "7/2029", "123", "Ada Lovelace", NOW).unwrap();
        assert_eq!(v.entry(&id).unwrap().username, "Visa ·· 4242");
        assert_eq!(card_label("5555 5555 5555 4444"), "Mastercard ·· 4444");
        assert_eq!(card_label("378282246310005"), "Amex ·· 0005");
        assert_eq!(card_label("2223003122003222"), "Mastercard ·· 3222");
        let val = |f| v.value(&id, f, NOW).unwrap().to_string();
        assert_eq!([val(Field::CardNumber), val(Field::CardExp), val(Field::CardExpMonth), val(Field::CardExpYear), val(Field::CardCsc), val(Field::CardName)],
            ["4242424242424242", "07/29", "07", "2029", "123", "Ada Lovelace"]);
        // No "always" and no "once per task" for a card; every use asks.
        assert_eq!(v.set_policy(&id, Use::Always, true, NOW).unwrap_err(), "Cards always ask first.");
        assert!(v.set_policy(&id, Use::Task, true, NOW).is_err());
        v.grant(&id, Scope::Task, NOW);
        assert_eq!(v.decide(&id, What::Card, NOW), Need::Ask);
        assert_eq!(v.card().unwrap().id, id);
        v.set_policy(&id, Use::Never, false, NOW).unwrap();
        assert!(v.card().is_none());
    }

    #[test]
    fn each_use_follows_the_entrys_setting() {
        let (mut v, _) = vault();
        let id = v.add_login("github.com", "octo-me", PW, KEY, NOW).unwrap();
        // Ask every time: asks, and "just this once" covers one sign-in (two pages), then asks again.
        assert_eq!(v.decide(&id, What::SignIn, NOW), Need::Ask);
        v.grant(&id, Scope::Once, NOW);
        assert_eq!(v.decide(&id, What::SignIn, NOW + 30), Need::Run, "the password page after the username page");
        v.filled(&id, What::SignIn, false, NOW + 30);
        assert_eq!(v.decide(&id, What::SignIn, NOW + 40), Need::Run, "a username alone doesn't end it");
        v.filled(&id, What::SignIn, true, NOW + 40);
        assert_eq!(v.decide(&id, What::SignIn, NOW + 50), Need::Ask, "the password ends it");
        // ...and a code for the account just signed in with follows without asking.
        assert_eq!(v.decide(&id, What::Code, NOW + 60), Need::Run);
        // An unused "once" lapses after 5 minutes.
        v.grant(&id, Scope::Once, NOW);
        assert_eq!(v.decide(&id, What::SignIn, NOW + ONCE_GRANT + 1), Need::Ask);
        // Allow for this task: until the task ends, or 2 hours.
        v.end_task();
        assert_eq!(v.decide(&id, What::Code, NOW), Need::Ask, "a new task asks again, codes too");
        v.grant(&id, Scope::Task, NOW);
        assert_eq!(v.decide(&id, What::SignIn, NOW + TASK_GRANT - 1), Need::Run);
        assert_eq!(v.decide(&id, What::SignIn, NOW + TASK_GRANT), Need::Ask);
        v.grant(&id, Scope::Task, NOW);
        v.end_task();
        assert_eq!(v.decide(&id, What::SignIn, NOW + 1), Need::Ask);
        // Always: needs the system's verification to set, then runs.
        assert_eq!(v.set_policy(&id, Use::Always, false, NOW).unwrap_err(), "Confirm it's you first.");
        assert!(v.needs_verify(&id, Use::Always));
        assert!(!v.needs_verify(&id, Use::Task));
        v.set_policy(&id, Use::Always, true, NOW).unwrap();
        assert!(!v.needs_verify(&id, Use::Always), "already Always");
        assert_eq!(v.decide(&id, What::SignIn, NOW), Need::Run);
        // Never: invisible and never runs.
        v.set_policy(&id, Use::Never, false, NOW).unwrap();
        assert!(v.logins_for("https://github.com/").is_empty());
        assert_eq!(v.decide(&id, What::SignIn, NOW), Need::Ask);
        // An unknown entry asks (and then finds nothing).
        assert_eq!(v.decide("nope", What::SignIn, NOW), Need::Ask);
    }

    #[test]
    fn always_lapses_after_30_days_unused() {
        let dir = temp_dir("lapse");
        let m = Memory::default();
        let mut v = Vault::open(Some(&dir), Box::new(m.clone()), NOW);
        let id = v.add_login("github.com", "octo-me", PW, "", NOW).unwrap();
        v.set_policy(&id, Use::Always, true, NOW).unwrap();
        v.filled(&id, What::SignIn, true, NOW + 10 * DAY);
        assert_eq!(v.decide(&id, What::SignIn, NOW + 40 * DAY), Need::Run, "used 30 days ago: still on");
        assert_eq!(v.decide(&id, What::SignIn, NOW + 40 * DAY + 1), Need::Ask, "unused for longer: asks again");
        let e = v.entry(&id).unwrap();
        assert_eq!((e.policy, e.lapsed), (Use::Ask, true));
        // Saved that way, and explained in the panel until the user sets it again.
        let again = Vault::open(Some(&dir), Box::new(m.clone()), NOW + 41 * DAY);
        assert_eq!((again.entry(&id).unwrap().policy, again.panel_json(NOW)[0]["lapsed"].clone()), (Use::Ask, json!(true)));
        // It lapses at startup too.
        let mut v = again;
        v.set_policy(&id, Use::Always, true, NOW + 41 * DAY).unwrap();
        assert!(!v.entry(&id).unwrap().lapsed);
        let later = Vault::open(Some(&dir), Box::new(m), NOW + 72 * DAY);
        assert_eq!(later.entry(&id).unwrap().policy, Use::Ask);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn importing_an_edge_or_chrome_export() {
        let (mut v, m) = vault();
        let id = v.add_login("github.com", "octo-me", "old", "", NOW).unwrap();
        v.set_policy(&id, Use::Task, false, NOW).unwrap();
        let csv = "name,url,username,password\r\n\
            GitHub,https://github.com/login,octo-me,\"new,pass\"\r\n\
            Example,https://www.example.com/signin,\"ada \"\"the\"\" first\",pw2\r\n\
            Example again,https://example.com/other,\"ada \"\"the\"\" first\",pw3\r\n\
            Old,http://old.example/login,me,pw4\r\n\
            App,android://abc@com.example.app/,me,pw5\r\n\
            Empty,https://empty.example,me,\r\n";
        assert_eq!(v.import(csv, NOW).unwrap(), "Imported 1 sign-in, updated 1 password, skipped 4 (not https, or missing a password).");
        assert_eq!(v.value(&id, Field::Password, NOW).unwrap().as_str(), "new,pass");
        assert_eq!(v.entry(&id).unwrap().policy, Use::Task, "an update keeps the setting");
        let ex = v.pick("https://example.com/", None, None).unwrap();
        assert_eq!((ex.username.as_str(), ex.policy), ("ada \"the\" first", Use::Ask));
        assert_eq!(v.value(&ex.id.clone(), Field::Password, NOW).unwrap().as_str(), "pw2", "the first of two rows wins");
        assert_eq!(m.0.borrow().len(), 2);
        assert!(v.import("a,b\n1,2\n", NOW).unwrap_err().contains("isn't a password export"));
    }

    #[test]
    fn arc_import_keeps_an_existing_password() {
        let (mut v, store) = vault();
        let id = v.add_login("github.com", "me", "edited", "", NOW).unwrap();
        v.assign_to_space(&id, None).unwrap();
        let csv = "name,url,username,password,note\nGitHub,https://github.com/login,me,old,\nExample,https://example.com,me,new,\n";
        assert_eq!(v.import_arc(csv, NOW, None).unwrap(), "Imported 1 sign-in, kept 1 sign-in already saved.");
        assert_eq!(v.import_arc(csv, NOW, None).unwrap(), "Imported 0 sign-ins, kept 2 sign-ins already saved.");
        assert_eq!(v.value(&id, Field::Password, NOW).unwrap().as_str(), "edited");
        assert_eq!(store.0.borrow().len(), 2);
    }

    #[test]
    fn arc_logins_are_scoped_even_for_identical_accounts_and_after_restart() {
        let dir = temp_dir("arc-scoped");
        let store = Memory::default();
        let mut v = Vault::open(Some(&dir), Box::new(store.clone()), NOW);
        let url = "https://example.com/login";
        let csv = |secret: &str| format!("url,username,password\n{url},alice,{secret}\n");
        v.import_arc(&csv("home-password"), NOW, None).unwrap();
        v.import_arc(&csv("work-password"), NOW, Some(3)).unwrap();
        v.import_arc(&csv("ignored"), NOW, Some(3)).unwrap();
        let v = Vault::open(Some(&dir), Box::new(store), NOW);
        assert_eq!(v.entries().len(), 2);
        for (profile, expected) in [(None, "home-password"), (Some(3), "work-password")] {
            let entry = v.pick(url, None, profile).unwrap();
            assert_eq!(v.value(&entry.id, Field::Password, NOW).unwrap().as_str(), expected);
        }
        assert!(v.pick(url, None, Some(4)).is_err());
        assert!(v.pick(url, Some("alice"), Some(4)).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn assigning_a_legacy_login_keeps_its_secret_and_cannot_overwrite_an_account() {
        let (mut v, _) = vault();
        let legacy = v.add_login("example.com", "me", PW, KEY, NOW).unwrap();
        let url = "https://example.com/";
        v.import_arc("url,username,password\nhttps://example.com/,me,new\n", NOW, Some(2)).unwrap();
        assert!(v.assign_to_space(&legacy, Some(2)).is_err());
        assert!(!v.entry(&legacy).unwrap().bound);
        v.assign_to_space(&legacy, Some(3)).unwrap();
        assert_eq!(v.pick(url, None, Some(3)).unwrap().id, legacy);
        assert_eq!(v.pick_code(url, Some(3)).unwrap().id, legacy);
        assert!(v.pick_code(url, Some(2)).is_err());
        assert!(v.pick(url, None, None).is_err());
        assert_eq!(v.value(&legacy, Field::Password, NOW).unwrap().as_str(), PW);
    }

    #[test]
    fn arc_import_rolls_back_a_password_if_its_entry_cannot_be_saved() {
        let dir = temp_dir("arc-import-write-failure");
        std::fs::create_dir_all(dir.join("vault.json")).unwrap();
        let store = Memory::default();
        let mut v = Vault::open(Some(&dir), Box::new(store.clone()), NOW);
        let csv = "url,username,password\nhttps://example.com,me,example\n";
        assert!(v.import_arc(csv, NOW, None).unwrap().contains("couldn’t save 1 sign-in"));
        assert!(v.entries().is_empty());
        assert!(store.0.borrow().is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_log_keeps_30_days_and_never_a_secret() {
        let dir = temp_dir("log");
        let mut v = Vault::open(Some(&dir), Box::new(Memory::default()), NOW);
        v.record("github.com", "octo-me", "Check my notifications", What::SignIn, "filled", "", NOW - 31 * DAY);
        v.record("github.com", "octo-me", "Check my notifications", What::SignIn, "declined", "", NOW - 2 * DAY);
        v.record("evil.example", "", "Do the thing", What::SignIn, "refused", "No sign-in is saved for evil.example.", NOW);
        let v = Vault::open(Some(&dir), Box::new(Memory::default()), NOW);
        let lines: Vec<(&str, &str)> = v.activity().map(|l| (l.site.as_str(), l.outcome.as_str())).collect();
        assert_eq!(lines, vec![("evil.example", "refused"), ("github.com", "declined")]);
        let panel = v.activity_json(NOW);
        assert_eq!((panel[0]["when"].as_str(), panel[1]["when"].as_str(), panel[1]["what"].as_str()), (Some("Just now"), Some("2 days ago"), Some("sign-in")));
        // Opening drops what's older than 30 days.
        let v = Vault::open(Some(&dir), Box::new(Memory::default()), NOW + 29 * DAY);
        assert_eq!(v.activity().count(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn no_secret_reaches_a_file_the_panel_or_the_model() {
        let dir = temp_dir("sweep");
        let m = Memory::default();
        let mut v = Vault::open(Some(&dir), Box::new(m.clone()), NOW);
        let id = v.add_login("github.com", "octo-me", PW, KEY, NOW).unwrap();
        v.import("name,url,username,password\nx,https://example.com,me,IMPORTED-SECRET-9\n", NOW).unwrap();
        let card = v.add_card("4000 0566 5566 5556", "12/30", "987", "Ada Lovelace", NOW).unwrap();
        v.grant(&id, Scope::Task, NOW);
        assert_eq!(v.decide(&id, What::SignIn, NOW), Need::Run);
        v.filled(&id, What::SignIn, true, NOW);
        v.filled(&card, What::Card, false, NOW);
        v.set_policy(&id, Use::Always, true, NOW).unwrap();
        v.record("github.com", "octo-me", "Sign in to GitHub", What::SignIn, "filled", "", NOW);
        let code = v.value(&id, Field::Code, NOW).unwrap().to_string();
        let mut seen: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|f| std::fs::read_to_string(f.unwrap().path()).unwrap()).collect();
        assert_eq!(seen.len(), 2, "vault.json and vault-log.json");
        seen.push(v.panel_json(NOW).to_string());
        seen.push(v.activity_json(NOW).to_string());
        seen.push(v.list_for_model(|_| true));
        for text in &seen {
            for secret in [PW, KEY, "IMPORTED-SECRET-9", "4000056655665556", "4000 0566", "987", &code] {
                assert!(!text.contains(secret), "{secret} leaked into {text}");
            }
        }
        assert!(seen.iter().any(|t| t.contains("octo-me")) && seen.iter().any(|t| t.contains("Visa ·· 5556")));
        // They're all in the keyring.
        let store: String = m.0.borrow().values().cloned().collect();
        for secret in [PW, KEY, "IMPORTED-SECRET-9", "4000056655665556", "987"] {
            assert!(store.contains(secret), "{secret}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_index_survives_a_restart_and_a_tampered_file_cant_widen_it() {
        let dir = temp_dir("index");
        let m = Memory::default();
        let mut v = Vault::open(Some(&dir), Box::new(m.clone()), NOW);
        let id = v.add_login("github.com", "octo-me", PW, "", NOW).unwrap();
        let again = Vault::open(Some(&dir), Box::new(m.clone()), NOW);
        assert_eq!(again.entries(), v.entries());
        assert_eq!(again.value(&id, Field::Password, NOW).unwrap().as_str(), PW);
        // Origins that aren't https, ids that aren't ids, cards set to always: dropped or fixed.
        let tampered = json!([
            { "id": "a1", "site": "x", "origins": ["http://evil.example", "https://ok.example/path?x"], "username": "u", "kind": "login", "policy": "ask" },
            { "id": "../b", "site": "x", "origins": ["https://ok.example"], "username": "u", "kind": "login" },
            { "id": "c1", "site": "", "origins": [], "username": "Visa ·· 1", "kind": "card", "policy": "always" },
            { "id": "d1", "site": "x", "origins": ["http://only-http.example"], "username": "u", "kind": "login" },
        ]);
        std::fs::write(dir.join("vault.json"), tampered.to_string()).unwrap();
        let t = Vault::open(Some(&dir), Box::new(m), NOW);
        let summary: Vec<(String, Vec<String>, Use)> = t.entries().iter().map(|e| (e.id.clone(), e.origins.clone(), e.policy)).collect();
        assert_eq!(summary, vec![("a1".to_string(), vec!["https://ok.example".to_string()], Use::Ask), ("c1".to_string(), vec![], Use::Ask)]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_model_sees_sites_and_usernames_only() {
        let (mut v, _) = vault();
        assert!(v.list_for_model(|_| true).contains("ask_user_to"));
        v.add_login("github.com", "octo-me", PW, KEY, NOW).unwrap();
        v.add_login("github.com", "octo-work", PW, "", NOW).unwrap();
        let bank = v.add_login("mybank.example", "me", PW, "", NOW).unwrap();
        let hidden = v.add_login("secret.example", "me", PW, "", NOW).unwrap();
        v.set_policy(&hidden, Use::Never, false, NOW).unwrap();
        v.set_policy(&bank, Use::Always, true, NOW).unwrap();
        v.add_card("4242424242424242", "01/30", "123", "A", NOW).unwrap();
        // The bank's site is No access (or Read only) for the agent.
        let text = v.list_for_model(|o| o != "https://mybank.example");
        assert_eq!(
            text,
            "Saved sign-ins (use sign_in on the site's sign-in page; you never see the passwords):\n- github.com: octo-me (6-digit codes too), octo-work\nSaved cards (fill_card on a payment form; the user is asked every time): Visa ·· 4242"
        );
        assert!(!text.contains("always") && !text.contains("secret.example"));
    }
}
