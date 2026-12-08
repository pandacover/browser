//! Routines (spec 19): a saved prompt plus a schedule or a trigger, run by the agent as a
//! background task while the browser is open. This file is the part that needs no browser:
//! schedules in local time (`Schedule::next_after`, with the time zone passed in so tests can
//! use their own), which routines are due (`Routines::plan`: missed runs run once, at most
//! `MAX_AT_ONCE` at a time, one run per routine), Needs attention and its 12 hours, page-change
//! checks, the "Nothing new" rule, and each routine's notes (`memory/routines/<id>.md`).
//!
//! Times are Unix seconds (UTC). A schedule's times are local wall-clock times; they become
//! instants through a `Zone` (the system's own conversion in the browser, `LocalZone`), so a
//! daylight-saving change or a new time zone moves the next run to the right instant.
//!
//! The browser side (the timer, starting runs, questions) is `browser/agent_run/routines.rs`.

use std::path::PathBuf;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::policy;

/// The shortest gap between runs (and between page checks), in minutes.
pub const MIN_MINUTES: u32 = 15;
/// Routines that aren't paused, at most.
pub const MAX_ACTIVE: usize = 20;
/// Routine runs at once; others wait for a free slot.
pub const MAX_AT_ONCE: usize = 2;
/// A run waiting on the user is closed after this long ("Skipped: needed you").
pub const ATTENTION_SECS: i64 = 12 * 3600;
/// Page checks in a row that fail before the routine needs attention.
pub const FAILS_BEFORE_ATTENTION: u32 = 3;
pub const MAX_NAME: usize = 60;
pub const MAX_PROMPT: usize = crate::prompts::MAX_TEXT;
/// What a run answers when "Only when something's new" finds nothing.
pub const NOTHING_NEW: &str = "Nothing new";
pub const SKIPPED: &str = "Skipped: needed you";
/// Earlier reports kept in a routine's notes.
const NOTES_KEPT: usize = 5;
const NOTE_CHARS: usize = 400;
/// Longest page text a check compares (the rest is ignored).
const PAGE_CHARS: usize = 200_000;

const DAY: i64 = 86_400;
const DAY_NAMES: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const MONTH_NAMES: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

// ------------------------------------------------------------------ dates and time zones

/// A time zone: how far local time is ahead of UTC at an instant, in seconds.
pub trait Zone {
    fn offset(&self, utc: i64) -> i32;
}

/// A zone without daylight saving (tests).
#[cfg(test)]
pub struct Fixed(pub i32);

#[cfg(test)]
impl Zone for Fixed {
    fn offset(&self, _: i64) -> i32 {
        self.0
    }
}

/// The computer's own time zone, as the system converts it (its daylight-saving rules
/// included), read again on every call so a new time zone counts at once.
pub struct LocalZone;

impl Zone for LocalZone {
    #[cfg(windows)]
    fn offset(&self, utc: i64) -> i32 {
        use windows::Win32::{Foundation::SYSTEMTIME, System::Time::SystemTimeToTzSpecificLocalTime};
        let (y, mo, d) = civil_from_days(utc.div_euclid(DAY));
        let s = utc.rem_euclid(DAY);
        let st = SYSTEMTIME {
            wYear: y as u16,
            wMonth: mo as u16,
            wDay: d as u16,
            wHour: (s / 3600) as u16,
            wMinute: (s / 60 % 60) as u16,
            wSecond: (s % 60) as u16,
            ..Default::default()
        };
        let mut local = SYSTEMTIME::default();
        // SAFETY: both point to SYSTEMTIMEs that live through the call; None is the current zone.
        if unsafe { SystemTimeToTzSpecificLocalTime(None, &st, &mut local) }.is_err() {
            return 0;
        }
        let wall = days_from_civil(local.wYear as i64, local.wMonth as u32, local.wDay as u32) * DAY
            + local.wHour as i64 * 3600
            + local.wMinute as i64 * 60
            + local.wSecond as i64;
        (wall - utc) as i32
    }

    #[cfg(not(windows))]
    fn offset(&self, utc: i64) -> i32 {
        /// `struct tm` as macOS (and other Unix C libraries with `tm_gmtoff`) lay it out.
        #[repr(C)]
        struct Tm {
            tm_sec: i32,
            tm_min: i32,
            tm_hour: i32,
            tm_mday: i32,
            tm_mon: i32,
            tm_year: i32,
            tm_wday: i32,
            tm_yday: i32,
            tm_isdst: i32,
            tm_gmtoff: std::ffi::c_long,
            tm_zone: *const std::ffi::c_char,
        }
        unsafe extern "C" {
            fn localtime_r(time: *const i64, result: *mut Tm) -> *mut Tm;
        }
        let mut tm = std::mem::MaybeUninit::<Tm>::zeroed();
        // SAFETY: `utc` and `tm` live through the call; localtime_r is the thread-safe form.
        let ok = unsafe { !localtime_r(&utc, tm.as_mut_ptr()).is_null() };
        // SAFETY: zeroed is a valid Tm, and localtime_r filled it in when it returned non-null.
        if ok { unsafe { tm.assume_init() }.tm_gmtoff as i32 } else { 0 }
    }
}

/// Days since 1970-01-01 for a date (proleptic Gregorian).
pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = m as i64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The date of a day number.
pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// 1 = Monday … 7 = Sunday.
pub fn weekday(days: i64) -> u32 {
    ((days + 3).rem_euclid(7) + 1) as u32
}

/// A local wall-clock time (as if it were UTC seconds) to the instant it names. In a gap (the
/// clock jumps forward) it's the time just after the gap, as many calendars do; a time that
/// happens twice (the clock goes back) is the first.
pub fn to_utc(wall: i64, z: &dyn Zone) -> i64 {
    // The offsets a day either side: at most one change in between.
    let before = z.offset(wall - DAY) as i64;
    let after = z.offset(wall + DAY) as i64;
    [before, after]
        .into_iter()
        .map(|o| wall - o)
        .filter(|&u| to_wall(u, z) == wall)
        .min()
        .unwrap_or(wall - before)
}

/// An instant as local wall-clock seconds.
pub fn to_wall(utc: i64, z: &dyn Zone) -> i64 {
    utc + z.offset(utc) as i64
}

/// A time of day, "09:00".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hm {
    pub h: u32,
    pub m: u32,
}

impl Hm {
    pub fn parse(s: &str) -> Option<Hm> {
        let (h, m) = s.trim().split_once(':')?;
        let (h, m) = (h.parse().ok()?, m.parse().ok()?);
        (h < 24 && m < 60).then_some(Hm { h, m })
    }

    pub fn secs(self) -> i64 {
        (self.h * 3600 + self.m * 60) as i64
    }

    /// "09:00", as stored.
    pub fn stored(self) -> String {
        format!("{:02}:{:02}", self.h, self.m)
    }

    /// "9:00", as shown.
    pub fn label(self) -> String {
        format!("{}:{:02}", self.h, self.m)
    }
}

/// A local date and time, "2026-12-08T09:00".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DateTime {
    pub y: i64,
    pub mo: u32,
    pub d: u32,
    pub at: Hm,
}

impl DateTime {
    pub fn parse(s: &str) -> Option<DateTime> {
        let (date, time) = s.trim().split_once('T')?;
        let mut p = date.split('-');
        let (y, mo, d) = (p.next()?.parse().ok()?, p.next()?.parse().ok()?, p.next()?.parse().ok()?);
        if p.next().is_some() || !(1..=12).contains(&mo) || d < 1 || d > days_in_month(y, mo) {
            return None;
        }
        Some(DateTime { y, mo, d, at: Hm::parse(time)? })
    }

    pub fn stored(self) -> String {
        format!("{:04}-{:02}-{:02}T{}", self.y, self.mo, self.d, self.at.stored())
    }

    /// As local wall-clock seconds.
    pub fn wall(self) -> i64 {
        days_from_civil(self.y, self.mo, self.d) * DAY + self.at.secs()
    }
}

fn days_in_month(y: i64, m: u32) -> u32 {
    let next = if m == 12 { days_from_civil(y + 1, 1, 1) } else { days_from_civil(y, m + 1, 1) };
    (next - days_from_civil(y, m, 1)) as u32
}

/// "Mon 7 Dec" for a day number.
fn day_label(days: i64) -> String {
    let (_, m, d) = civil_from_days(days);
    format!("{} {d} {}", DAY_NAMES[weekday(days) as usize - 1], MONTH_NAMES[m as usize - 1])
}

// ------------------------------------------------------------------ schedules

/// What starts a run besides the clock.
#[derive(Clone, Debug, PartialEq)]
pub enum Trigger {
    /// A page changed: checked every `minutes` in a hidden agent tab. `watch`: some words on the
    /// page the user picked; the text of the smallest part of the page holding them is
    /// compared (empty: the page's main text).
    Page { url: String, watch: String, minutes: u32 },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Schedule {
    Once(DateTime),
    /// Every N minutes (at least `MIN_MINUTES`).
    Every(u32),
    Daily(Hm),
    /// Monday to Friday.
    Weekdays(Hm),
    /// On these days (1 = Monday … 7 = Sunday).
    Weekly(Vec<u32>, Hm),
    Trigger(Trigger),
}

impl Schedule {
    pub fn from_json(v: &Value) -> Option<Schedule> {
        let at = || v["at"].as_str().and_then(Hm::parse);
        let minutes = |v: &Value| v["minutes"].as_u64().and_then(|m| u32::try_from(m).ok());
        Some(match v["kind"].as_str()? {
            "once" => Schedule::Once(DateTime::parse(v["at"].as_str()?)?),
            "every" => Schedule::Every(minutes(v)?),
            "daily" => Schedule::Daily(at()?),
            "weekdays" => Schedule::Weekdays(at()?),
            "weekly" => {
                let mut days: Vec<u32> = v["days"].as_array()?.iter().filter_map(|d| d.as_u64().map(|d| d as u32)).collect();
                days.sort_unstable();
                days.dedup();
                Schedule::Weekly(days, at()?)
            }
            "trigger" => {
                let t = &v["trigger"];
                match t["kind"].as_str()? {
                    "page" => Schedule::Trigger(Trigger::Page {
                        url: t["url"].as_str()?.trim().to_string(),
                        watch: t["watch"].as_str().unwrap_or_default().trim().to_string(),
                        minutes: minutes(t).unwrap_or(30),
                    }),
                    _ => return None,
                }
            }
            _ => return None,
        })
    }

    pub fn to_json(&self) -> Value {
        match self {
            Schedule::Once(t) => json!({ "kind": "once", "at": t.stored() }),
            Schedule::Every(m) => json!({ "kind": "every", "minutes": m }),
            Schedule::Daily(at) => json!({ "kind": "daily", "at": at.stored() }),
            Schedule::Weekdays(at) => json!({ "kind": "weekdays", "at": at.stored() }),
            Schedule::Weekly(days, at) => json!({ "kind": "weekly", "days": days, "at": at.stored() }),
            Schedule::Trigger(Trigger::Page { url, watch, minutes }) => {
                json!({ "kind": "trigger", "trigger": { "kind": "page", "url": url, "watch": watch, "minutes": minutes } })
            }
        }
    }

    /// Whether it can be saved, and why not.
    pub fn check(&self) -> Result<(), String> {
        let floor = |m: u32| if m < MIN_MINUTES { Err(format!("Routines run at most every {MIN_MINUTES} minutes.")) } else { Ok(()) };
        match self {
            Schedule::Every(m) => floor(*m),
            Schedule::Weekly(days, _) if days.is_empty() => Err("Pick at least one day.".into()),
            Schedule::Weekly(days, _) if days.iter().any(|d| !(1..=7).contains(d)) => Err("Days are 1 (Monday) to 7 (Sunday).".into()),
            Schedule::Trigger(Trigger::Page { url, minutes, watch }) => {
                let ok = policy::parse_url(url).is_some_and(|u| u.scheme == "https" || u.scheme == "http");
                if !ok {
                    return Err("Give the page's full address (https://…).".into());
                }
                if watch.chars().count() > 200 {
                    return Err("The words to watch are too long.".into());
                }
                floor(*minutes)
            }
            _ => Ok(()),
        }
    }

    /// The first time after `t` it's due (for a trigger, the next check). None: never again.
    pub fn next_after(&self, t: i64, z: &dyn Zone) -> Option<i64> {
        let on_days = |at: Hm, day_ok: &dyn Fn(u32) -> bool| {
            let today = to_wall(t, z).div_euclid(DAY);
            // From yesterday (a time zone far west of the last run), at most two weeks on.
            (-1..15).map(|i| today + i).filter(|&d| day_ok(weekday(d))).map(|d| to_utc(d * DAY + at.secs(), z)).find(|&u| u > t)
        };
        match self {
            Schedule::Once(at) => Some(to_utc(at.wall(), z)).filter(|&u| u > t),
            Schedule::Every(m) => Some(t + *m as i64 * 60),
            Schedule::Daily(at) => on_days(*at, &|_| true),
            Schedule::Weekdays(at) => on_days(*at, &|d| d <= 5),
            Schedule::Weekly(days, at) => on_days(*at, &|d| days.contains(&d)),
            Schedule::Trigger(Trigger::Page { minutes, .. }) => Some(t + *minutes as i64 * 60),
        }
    }

    /// "Every weekday at 9:00".
    pub fn describe(&self) -> String {
        match self {
            Schedule::Once(t) => format!("Once, {} at {}", day_label(days_from_civil(t.y, t.mo, t.d)), t.at.label()),
            Schedule::Every(60) => "Every hour".into(),
            Schedule::Every(m) if m % 60 == 0 => format!("Every {} hours", m / 60),
            Schedule::Every(m) => format!("Every {m} minutes"),
            Schedule::Daily(at) => format!("Daily at {}", at.label()),
            Schedule::Weekdays(at) => format!("Every weekday at {}", at.label()),
            Schedule::Weekly(days, at) => {
                let names: Vec<&str> = days.iter().filter_map(|&d| (d as usize).checked_sub(1).and_then(|i| DAY_NAMES.get(i)).copied()).collect();
                let list = match names.split_last() {
                    Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
                    _ => names.join(""),
                };
                format!("Every {list} at {}", at.label())
            }
            Schedule::Trigger(Trigger::Page { url, minutes, .. }) => format!("When {} changes · checked every {minutes} minutes", page_name(url)),
        }
    }
}

/// "shop.example/item/1" for a page's address.
pub fn page_name(url: &str) -> String {
    let short = url.split_once("://").map_or(url, |(_, rest)| rest).trim_start_matches("www.").trim_end_matches('/');
    policy::short(short, 60)
}

// ------------------------------------------------------------------ routines

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Report {
    /// Every run says what it found.
    Every,
    /// Only when something's new; a run that finds nothing is one folded line, and no
    /// notification.
    Changes,
}

impl Report {
    fn name(self) -> &'static str {
        match self {
            Report::Every => "every",
            Report::Changes => "changes",
        }
    }

    fn parse(s: &str) -> Report {
        if s == "every" { Report::Every } else { Report::Changes }
    }
}

/// A run waiting on the user.
#[derive(Clone, Debug, PartialEq)]
pub struct Attention {
    pub question: String,
    pub since: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Routine {
    pub id: String,
    pub name: String,
    pub prompt: String,
    pub schedule: Schedule,
    pub report: Report,
    /// The provider and model it runs on ("" for whatever is set up).
    pub provider: String,
    pub model: String,
    pub paused: bool,
    /// When its last run started.
    pub last_run: Option<i64>,
    /// When it's due next (for a trigger, its next check). Recomputed from `base`.
    pub next_run: Option<i64>,
    /// The time the next run counts from: made, last started, unpaused, edited, or skipped.
    pub base: i64,
    /// Its chat (every run adds to it).
    pub chat: Option<u64>,
    pub attention: Option<Attention>,
    /// How the last run ended, short ("Reported: …", "Nothing new", "Skipped: needed you").
    pub last: String,
    /// Sites the user allowed for this routine ("Always for this routine"), by origin.
    pub grants: Vec<String>,
    /// A page trigger's last text (a hash), and failed checks in a row.
    pub page_hash: Option<String>,
    pub fails: u32,
    /// A trigger fired while no slot was free: the run waits with this detail.
    pub fired: Option<String>,
}

impl Routine {
    fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "prompt": self.prompt,
            "schedule": self.schedule.to_json(),
            "report": self.report.name(),
            "provider": self.provider,
            "model": self.model,
            "paused": self.paused,
            "last_run": self.last_run,
            "next_run": self.next_run,
            "base": self.base,
            "chat": self.chat,
            "attention": self.attention.as_ref().map(|a| json!({ "question": a.question, "since": a.since })),
            "last": self.last,
            "grants": self.grants,
            "page_hash": self.page_hash,
            "fails": self.fails,
            "fired": self.fired,
        })
    }

    fn from_json(v: &Value) -> Option<Routine> {
        let s = |k: &str| v[k].as_str().unwrap_or_default().to_string();
        let id = v["id"].as_str().filter(|id| valid_id(id))?.to_string();
        let schedule = Schedule::from_json(&v["schedule"]).filter(|s| s.check().is_ok())?;
        let prompt = v["prompt"].as_str().map(str::trim).filter(|p| !p.is_empty())?.to_string();
        let last_run = v["last_run"].as_i64();
        Some(Routine {
            name: clean_name(&s("name"), &prompt),
            id,
            prompt,
            schedule,
            report: Report::parse(v["report"].as_str().unwrap_or_default()),
            provider: s("provider"),
            model: s("model"),
            paused: v["paused"].as_bool().unwrap_or(false),
            last_run,
            next_run: v["next_run"].as_i64(),
            // An older file without a base: from its last run (or from its next, less a moment).
            base: v["base"].as_i64().or(last_run).or(v["next_run"].as_i64().map(|n| n - 1)).unwrap_or(0),
            chat: v["chat"].as_u64(),
            attention: v["attention"]["question"].as_str().map(|q| Attention { question: q.to_string(), since: v["attention"]["since"].as_i64().unwrap_or(0) }),
            last: s("last"),
            grants: v["grants"].as_array().into_iter().flatten().filter_map(|g| g.as_str().map(str::to_string)).collect(),
            page_hash: v["page_hash"].as_str().map(str::to_string),
            fails: v["fails"].as_u64().unwrap_or(0) as u32,
            fired: v["fired"].as_str().map(str::to_string),
        })
    }

    fn recompute(&mut self, z: &dyn Zone) {
        self.next_run = self.schedule.next_after(self.base, z);
    }

    fn start(&mut self, now: i64, z: &dyn Zone) {
        self.last_run = Some(now);
        self.base = now;
        self.fired = None;
        self.recompute(z);
    }
}

fn clean_name(name: &str, prompt: &str) -> String {
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    let name = if name.is_empty() { prompt.split_whitespace().collect::<Vec<_>>().join(" ") } else { name };
    policy::short(&name, MAX_NAME)
}

/// What the routine form (or a proposal) sends.
#[derive(Clone, Debug, PartialEq)]
pub struct Draft {
    pub name: String,
    pub prompt: String,
    pub schedule: Schedule,
    pub report: Report,
    pub provider: String,
    pub model: String,
}

impl Draft {
    /// From the panel's form: {name, prompt, schedule, report, provider?, model?}.
    pub fn from_json(v: &Value) -> Result<Draft, String> {
        let prompt = v["prompt"].as_str().unwrap_or_default().trim().to_string();
        if prompt.is_empty() {
            return Err("Say what the routine should do.".into());
        }
        if prompt.chars().count() > MAX_PROMPT {
            return Err("That's too long for a routine.".into());
        }
        let schedule = Schedule::from_json(&v["schedule"]).ok_or("Say when it should run.")?;
        schedule.check()?;
        Ok(Draft {
            name: clean_name(v["name"].as_str().unwrap_or_default(), &prompt),
            prompt,
            schedule,
            report: Report::parse(v["report"].as_str().unwrap_or_default()),
            provider: v["provider"].as_str().unwrap_or_default().to_string(),
            model: v["model"].as_str().unwrap_or_default().to_string(),
        })
    }

    pub fn to_json(&self) -> Value {
        json!({
            "name": self.name,
            "prompt": self.prompt,
            "schedule": self.schedule.to_json(),
            "report": self.report.name(),
            "provider": self.provider,
            "model": self.model,
            "when": self.schedule.describe(),
        })
    }

    /// From the model's `propose_routine` call: {name, prompt, when, at?, minutes?, days?,
    /// url?, watch?, report?}.
    pub fn from_tool(v: &Value) -> Result<Draft, String> {
        let s = |k: &str| v[k].as_str().unwrap_or_default().trim().to_string();
        let at = || Hm::parse(&s("at")).ok_or_else(|| "Give at as a time of day, like \"09:00\".".to_string());
        let minutes = v["minutes"].as_u64().map(|m| m.min(u32::MAX as u64) as u32);
        let schedule = match s("when").as_str() {
            "once" => Schedule::Once(DateTime::parse(&s("at")).ok_or("For once, give at as a local date and time, like \"2026-12-08T09:00\".")?),
            "every" => Schedule::Every(minutes.ok_or("For every, give minutes.")?),
            "daily" => Schedule::Daily(at()?),
            "weekdays" => Schedule::Weekdays(at()?),
            "weekly" => Schedule::Weekly(
                {
                    let mut d: Vec<u32> = v["days"].as_array().into_iter().flatten().filter_map(|d| d.as_u64().map(|d| d as u32)).collect();
                    d.sort_unstable();
                    d.dedup();
                    d
                },
                at()?,
            ),
            "page_changes" => Schedule::Trigger(Trigger::Page { url: s("url"), watch: s("watch"), minutes: minutes.unwrap_or(30) }),
            other => return Err(format!("“{other}” isn't one of once, every, daily, weekdays, weekly or page_changes.")),
        };
        let report = if s("report") == "every" { "every" } else { "changes" };
        Draft::from_json(&json!({ "name": s("name"), "prompt": s("prompt"), "schedule": schedule.to_json(), "report": report }))
    }
}

/// How a run ended.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// It reported something (its answer's first line).
    Reported(String),
    /// "Only when something's new", and nothing was.
    Quiet,
    Failed(String),
    Partial(String),
    Stopped,
    /// Unanswered for `ATTENTION_SECS`.
    Skipped,
}

/// What `Routines::plan` says to do now.
#[derive(Clone, Debug, PartialEq)]
pub enum Due {
    /// Start a run, with what triggered it.
    Run(Option<String>),
    /// Check a trigger's page.
    Check,
}

/// What a page check found (`page_result`).
#[derive(Clone, Debug, PartialEq)]
pub enum PageCheck {
    Text(String),
    /// The words the routine watches aren't on the page any more.
    Missing,
    Failed(String),
}

#[derive(Debug, Default, PartialEq)]
pub struct Routines {
    pub list: Vec<Routine>,
    /// Pause all routines.
    pub paused_all: bool,
    /// Start at login, hidden, so routines can run.
    pub at_login: bool,
}

impl Routines {
    /// `routines.json`: {version, pausedAll, atLogin, routines: [...]}, or a bare list.
    /// Entries that can't be read are dropped.
    pub fn from_json(text: &str) -> Routines {
        let Ok(v) = serde_json::from_str::<Value>(text) else { return Routines::default() };
        let (list, paused_all, at_login) = match &v {
            Value::Array(a) => (a.clone(), false, false),
            _ => (v["routines"].as_array().cloned().unwrap_or_default(), v["pausedAll"] == true, v["atLogin"] == true),
        };
        let mut r = Routines { list: Vec::new(), paused_all, at_login };
        for e in &list {
            if let Some(x) = Routine::from_json(e).filter(|x| r.get(&x.id).is_none()) {
                r.list.push(x);
            }
        }
        r
    }

    pub fn to_json(&self) -> String {
        json!({
            "version": 1,
            "pausedAll": self.paused_all,
            "atLogin": self.at_login,
            "routines": self.list.iter().map(Routine::to_json).collect::<Vec<_>>(),
        })
        .to_string()
    }

    pub fn get(&self, id: &str) -> Option<&Routine> {
        self.list.iter().find(|r| r.id == id)
    }

    pub fn get_mut(&mut self, id: &str) -> Option<&mut Routine> {
        self.list.iter_mut().find(|r| r.id == id)
    }

    /// Routines that aren't paused.
    pub fn active(&self) -> usize {
        self.list.iter().filter(|r| !r.paused).count()
    }

    /// Anything for the timer to do.
    pub fn any_active(&self) -> bool {
        !self.paused_all && self.list.iter().any(|r| !r.paused && (r.next_run.is_some() || r.attention.is_some() || r.fired.is_some()))
    }

    /// The routine whose chat this is.
    pub fn by_chat(&self, chat: u64) -> Option<&Routine> {
        self.list.iter().find(|r| r.chat == Some(chat))
    }

    fn new_id(&self) -> String {
        let n = self.list.iter().filter_map(|r| r.id[1..].parse::<u64>().ok()).max().unwrap_or(0);
        format!("r{}", n + 1)
    }

    pub fn add(&mut self, d: Draft, now: i64, z: &dyn Zone) -> Result<String, String> {
        if self.active() >= MAX_ACTIVE {
            return Err(format!("You have {MAX_ACTIVE} routines running. Pause or delete one first."));
        }
        let d = Draft::from_json(&d.to_json())?;
        if d.schedule.next_after(now, z).is_none() {
            return Err("That time has passed.".into());
        }
        let id = self.new_id();
        let mut r = Routine {
            id: id.clone(),
            name: d.name,
            prompt: d.prompt,
            schedule: d.schedule,
            report: d.report,
            provider: d.provider,
            model: d.model,
            paused: false,
            last_run: None,
            next_run: None,
            base: now,
            chat: None,
            attention: None,
            last: String::new(),
            grants: Vec::new(),
            page_hash: None,
            fails: 0,
            fired: None,
        };
        r.recompute(z);
        self.list.push(r);
        Ok(id)
    }

    /// Change a routine (a run going now carries on as it started; the next uses this).
    pub fn edit(&mut self, id: &str, d: Draft, now: i64, z: &dyn Zone) -> Result<(), String> {
        let d = Draft::from_json(&d.to_json())?;
        let r = self.get_mut(id).ok_or("That routine is gone.")?;
        if d.schedule.next_after(now, z).is_none() {
            return Err("That time has passed.".into());
        }
        if r.schedule != d.schedule {
            r.base = now;
            r.page_hash = None;
            r.fails = 0;
            r.fired = None;
        }
        r.name = d.name;
        r.prompt = d.prompt;
        r.schedule = d.schedule;
        r.report = d.report;
        r.provider = d.provider;
        r.model = d.model;
        r.recompute(z);
        Ok(())
    }

    pub fn delete(&mut self, id: &str) -> bool {
        let before = self.list.len();
        self.list.retain(|r| r.id != id);
        self.list.len() != before
    }

    pub fn set_paused(&mut self, id: &str, paused: bool, now: i64, z: &dyn Zone) -> Result<(), String> {
        if !paused && self.get(id).is_some_and(|r| r.paused) && self.active() >= MAX_ACTIVE {
            return Err(format!("You have {MAX_ACTIVE} routines running. Pause or delete one first."));
        }
        let r = self.get_mut(id).ok_or("That routine is gone.")?;
        if r.paused && !paused {
            // Back from a pause: what it missed isn't made up.
            r.base = now;
            r.fired = None;
            r.recompute(z);
        }
        r.paused = paused;
        Ok(())
    }

    /// Run now: due at once.
    pub fn run_now(&mut self, id: &str, now: i64) -> bool {
        match self.get_mut(id) {
            Some(r) if r.attention.is_none() => {
                r.fired = Some(String::new());
                r.next_run = Some(r.next_run.map_or(now, |n| n.min(now)));
                true
            }
            _ => false,
        }
    }

    /// When the browser starts, wakes, or the clock or zone changed: each one's next time again,
    /// from its base. One that was due while the browser was closed (or the computer asleep)
    /// stays due, so it runs once now; after that the next counts from now (no backlog).
    pub fn settle(&mut self, z: &dyn Zone) {
        for r in &mut self.list {
            r.recompute(z);
        }
    }

    /// What to start now. `busy`: routines with a run or a page check going; `running`: routine
    /// runs going (they take the slots). Due while its run still goes: that time is skipped.
    /// Due with no slot free: it waits. Started ones count from now.
    pub fn plan(&mut self, now: i64, busy: &[&str], running: usize, z: &dyn Zone) -> Vec<(String, Due)> {
        if self.paused_all {
            return Vec::new();
        }
        let mut slots = MAX_AT_ONCE.saturating_sub(running);
        let mut order: Vec<usize> = (0..self.list.len()).filter(|&i| !self.list[i].paused && self.list[i].attention.is_none()).collect();
        // Waiting fires first, then the longest due.
        order.sort_by_key(|&i| (self.list[i].fired.is_none(), self.list[i].next_run.unwrap_or(i64::MAX)));
        let mut out = Vec::new();
        for i in order {
            let r = &mut self.list[i];
            let due = r.next_run.is_some_and(|n| n <= now);
            if busy.contains(&r.id.as_str()) {
                if due && r.fired.is_none() {
                    // Its run (or check) is still going: this time is skipped.
                    r.base = now;
                    r.recompute(z);
                }
                continue;
            }
            if let Some(detail) = r.fired.clone() {
                if slots > 0 {
                    slots -= 1;
                    let trigger = Some(detail).filter(|d| !d.is_empty());
                    let base = r.base;
                    r.start(now, z);
                    if matches!(r.schedule, Schedule::Trigger(_)) {
                        // A fire doesn't move the page checks.
                        r.base = base;
                        r.recompute(z);
                    }
                    out.push((r.id.clone(), Due::Run(trigger)));
                }
                continue;
            }
            if !due {
                continue;
            }
            if matches!(r.schedule, Schedule::Trigger(_)) {
                r.base = now;
                r.recompute(z);
                out.push((r.id.clone(), Due::Check));
            } else if slots > 0 {
                slots -= 1;
                r.start(now, z);
                out.push((r.id.clone(), Due::Run(None)));
            }
        }
        out
    }

    pub fn finished(&mut self, id: &str, outcome: Outcome) {
        let Some(r) = self.get_mut(id) else { return };
        r.attention = None;
        r.last = match outcome {
            Outcome::Reported(line) if line.is_empty() => "Reported".into(),
            Outcome::Reported(line) => format!("Reported: {}", policy::short(&line, 80)),
            Outcome::Quiet => NOTHING_NEW.into(),
            Outcome::Failed(why) if why.is_empty() => "Didn't finish".into(),
            Outcome::Failed(why) => format!("Didn't finish: {}", policy::short(&why, 80)),
            Outcome::Partial(why) => format!("Partially completed: {}", policy::short(&why, 80)),
            Outcome::Stopped => "Stopped".into(),
            Outcome::Skipped => SKIPPED.into(),
        };
    }

    /// A run reached something only the user can answer.
    pub fn needs(&mut self, id: &str, question: &str, now: i64) {
        if let Some(r) = self.get_mut(id) {
            if r.attention.as_ref().is_none_or(|a| a.question != question) {
                r.attention = Some(Attention { question: policy::short(question, 200), since: now });
            }
        }
    }

    pub fn answered(&mut self, id: &str) {
        if let Some(r) = self.get_mut(id) {
            r.attention = None;
        }
    }

    /// Runs waiting on the user for `ATTENTION_SECS`: closed as skipped. Returns them.
    pub fn expire(&mut self, now: i64) -> Vec<String> {
        let ids: Vec<String> = self.list.iter().filter(|r| r.attention.as_ref().is_some_and(|a| now - a.since >= ATTENTION_SECS)).map(|r| r.id.clone()).collect();
        for id in &ids {
            self.finished(id, Outcome::Skipped);
        }
        ids
    }

    /// "Always for this routine".
    pub fn grant(&mut self, id: &str, origin: &str) {
        if let Some(r) = self.get_mut(id) {
            if !origin.is_empty() && !r.grants.iter().any(|g| g == origin) {
                r.grants.push(origin.to_string());
                r.grants.sort();
            }
        }
    }

    /// A page check came back. Some(detail) when the trigger fires (the text changed since the
    /// last check; the first check only notes it). Three failures in a row, or the watched words
    /// gone, need the user.
    pub fn page_checked(&mut self, id: &str, check: PageCheck, now: i64) -> Option<String> {
        let r = self.get_mut(id)?;
        let Schedule::Trigger(Trigger::Page { url, watch, .. }) = r.schedule.clone() else { return None };
        match check {
            PageCheck::Text(text) => {
                r.fails = 0;
                let hash = hash_text(&text);
                let before = r.page_hash.replace(hash.clone());
                before.filter(|b| *b != hash).map(|_| format!("The page {} changed.", page_name(&url)))
            }
            PageCheck::Missing => {
                r.fails = 0;
                let q = format!("“{}” isn't on {} any more. Edit the routine to watch something else.", policy::short(&watch, 60), page_name(&url));
                r.attention = Some(Attention { question: q, since: now });
                None
            }
            PageCheck::Failed(why) => {
                r.fails += 1;
                if r.fails >= FAILS_BEFORE_ATTENTION {
                    r.fails = 0;
                    let q = format!("{} didn't load {FAILS_BEFORE_ATTENTION} times in a row ({}).", page_name(&url), policy::short(why.trim_end_matches('.'), 80));
                    r.attention = Some(Attention { question: q, since: now });
                }
                None
            }
        }
    }

    /// For the panel.
    pub fn to_ui(&self, now: i64, z: &dyn Zone, running: &[&str]) -> Value {
        let list: Vec<Value> = self
            .list
            .iter()
            .map(|r| {
                let mut v = r.to_json();
                v["when"] = json!(r.schedule.describe());
                v["next"] = json!(r.next_run.filter(|_| !r.paused && !self.paused_all).map(|n| when_label(n.max(now), now, z)).unwrap_or_default());
                v["lastLabel"] = json!(r.last_run.map(|l| when_label(l, now, z)).unwrap_or_default());
                v["running"] = json!(running.contains(&r.id.as_str()));
                v["trigger"] = json!(matches!(r.schedule, Schedule::Trigger(_)));
                for k in ["page_hash", "fails", "base", "grants", "fired"] {
                    if let Some(o) = v.as_object_mut() {
                        o.remove(k);
                    }
                }
                v
            })
            .collect();
        json!({ "list": list, "pausedAll": self.paused_all, "atLogin": self.at_login, "max": MAX_ACTIVE, "minMinutes": MIN_MINUTES })
    }
}

/// The answer was "Nothing new".
pub fn is_quiet(answer: &str) -> bool {
    let a = answer.trim().trim_end_matches(['.', '!']).trim();
    a.eq_ignore_ascii_case(NOTHING_NEW)
}

/// What the model gets for a run: the user's prompt, with the routine's notes and what
/// triggered it.
pub fn run_message(r: &Routine, notes: &str, trigger: Option<&str>, when: &str) -> String {
    let mut m = format!(
        "This is a routine the user set up, “{}”, running on its own ({when}). Nobody is watching: \
         if something needs the user's OK, ask as usual and the run waits for them.\n\nDo this now:\n{}",
        r.name, r.prompt
    );
    if let Some(t) = trigger.filter(|t| !t.is_empty()) {
        m.push_str(&format!("\n\nTriggered by: {t}"));
    }
    if !notes.trim().is_empty() {
        m.push_str(&format!("\n\n<routine_notes>\nWhat earlier runs reported (newest last):\n{}\n</routine_notes>", notes.trim()));
    }
    m.push_str(match r.report {
        Report::Changes => "\n\nReport only what's new since the earlier reports. If nothing is new, answer with exactly “Nothing new” and nothing else.",
        Report::Every => "\n\nWhen you're done, report what you found.",
    });
    m
}

/// A short, stable fingerprint of a page's text (whitespace doesn't count).
pub fn hash_text(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    let digest = Sha256::digest(words.join(" ").as_bytes());
    digest.iter().take(16).map(|b| format!("{b:02x}")).collect()
}

/// The script a page check runs: the text of the page's main part, or of the smallest part
/// holding the watched words. Its result is one JSON string.
pub fn page_script(watch: &str) -> String {
    let watch = Value::String(watch.to_string());
    format!(
        r#"(function () {{
  var watch = {watch}, max = {PAGE_CHARS};
  // An error page, or an HTTP error, is a failed load (Chromium says the status; WebKit doesn't).
  if (!/^https?:$/.test(location.protocol)) return JSON.stringify({{ error: "The page didn't load." }});
  var nav = performance.getEntriesByType && performance.getEntriesByType("navigation")[0];
  if (nav && nav.responseStatus >= 400) return JSON.stringify({{ error: "HTTP " + nav.responseStatus }});
  var main = document.querySelector("main, [role=main]") || document.body;
  if (!main) return JSON.stringify({{ text: "" }});
  if (!watch) return JSON.stringify({{ text: (main.innerText || "").slice(0, max) }});
  var needle = watch.toLowerCase(), best = null;
  var all = document.body ? document.body.querySelectorAll("*") : [];
  for (var i = 0; i < all.length; i++) {{
    var t = all[i].innerText;
    if (t && t.length < 4000 && t.toLowerCase().indexOf(needle) >= 0 && (!best || t.length <= best.length)) best = t;
  }}
  return JSON.stringify(best === null ? {{ missing: true }} : {{ text: best.slice(0, max) }});
}})()"#
    )
}

pub fn page_result(result: Result<String, String>) -> PageCheck {
    let raw = match result {
        Ok(r) => r,
        Err(e) => return PageCheck::Failed(policy::short(&e, 120)),
    };
    // The script's JSON string may come back as a JSON string itself (WebView2's eval).
    let v: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
    let v = match &v {
        Value::String(s) => serde_json::from_str(s).unwrap_or(Value::Null),
        _ => v,
    };
    if v["missing"] == true {
        return PageCheck::Missing;
    }
    if let Some(e) = v["error"].as_str() {
        return PageCheck::Failed(policy::short(e, 120));
    }
    match v["text"].as_str() {
        // An empty page is one that didn't load, not a change.
        Some(t) if t.trim().is_empty() => PageCheck::Failed("The page was empty.".into()),
        Some(t) => PageCheck::Text(t.to_string()),
        None => PageCheck::Failed("The page couldn't be read.".into()),
    }
}

/// "9:00", "Today 9:00", "Tomorrow 9:00", "Mon 7 Dec 9:00".
pub fn when_label(t: i64, now: i64, z: &dyn Zone) -> String {
    let wall = to_wall(t, z);
    let day = wall.div_euclid(DAY);
    let s = wall.rem_euclid(DAY);
    let time = Hm { h: (s / 3600) as u32, m: (s / 60 % 60) as u32 }.label();
    let today = to_wall(now, z).div_euclid(DAY);
    match day - today {
        0 => format!("Today {time}"),
        1 => format!("Tomorrow {time}"),
        -1 => format!("Yesterday {time}"),
        _ => format!("{} {time}", day_label(day)),
    }
}

/// The command-line switch "Start at login" uses: no window until the user opens one.
pub const BACKGROUND_ARG: &str = "--background";

/// Take `--background` out of the command line (the rest are addresses to open). Whether it was
/// there.
pub fn take_background(args: &mut Vec<String>) -> bool {
    let before = args.len();
    args.retain(|a| a != BACKGROUND_ARG);
    args.len() != before
}

/// A routine id ("r12"): only these are used in file names.
pub fn valid_id(id: &str) -> bool {
    id.len() > 1 && id.len() <= 12 && id.starts_with('r') && id[1..].bytes().all(|b| b.is_ascii_digit())
}

/// Each routine's own notes, `memory/routines/<id>.md`: its last few reports, sent with its
/// next run so "only when something's new" can be judged. No routine sees another's.
pub struct Notes {
    dir: PathBuf,
}

impl Notes {
    pub fn new(dir: impl Into<PathBuf>) -> Notes {
        Notes { dir: dir.into() }
    }

    fn path(&self, id: &str) -> Option<PathBuf> {
        valid_id(id).then(|| self.dir.join(format!("{id}.md")))
    }

    pub fn read(&self, id: &str) -> String {
        self.path(id).and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default()
    }

    /// Add a run's report (one line, the newest last), keeping the last `NOTES_KEPT`.
    pub fn record(&self, id: &str, when: &str, answer: &str) {
        let Some(path) = self.path(id) else { return };
        let line = format!("- {when}: {}", policy::short(&answer.split_whitespace().collect::<Vec<_>>().join(" "), NOTE_CHARS));
        let old = self.read(id);
        let mut lines: Vec<&str> = old.lines().filter(|l| !l.trim().is_empty()).collect();
        lines.push(&line);
        let keep = &lines[lines.len().saturating_sub(NOTES_KEPT)..];
        let _ = std::fs::create_dir_all(&self.dir);
        let _ = std::fs::write(path, format!("{}\n", keep.join("\n")));
    }

    pub fn delete(&self, id: &str) {
        if let Some(p) = self.path(id) {
            let _ = std::fs::remove_file(p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// US Eastern in 2026: EST, then EDT from 8 Mar 2:00 to 1 Nov 2:00.
    struct Eastern;
    const SPRING: i64 = 1_772_953_200; // 2026-03-08 07:00 UTC = 2:00 EST
    const FALL: i64 = 1_793_512_800; // 2026-11-01 06:00 UTC = 2:00 EDT

    impl Zone for Eastern {
        fn offset(&self, utc: i64) -> i32 {
            if (SPRING..FALL).contains(&utc) { -4 * 3600 } else { -5 * 3600 }
        }
    }

    fn at(y: i64, mo: u32, d: u32, h: u32, m: u32) -> i64 {
        days_from_civil(y, mo, d) * DAY + (h * 3600 + m * 60) as i64
    }

    /// Local wall time in a zone, as an instant.
    fn local(z: &dyn Zone, y: i64, mo: u32, d: u32, h: u32, m: u32) -> i64 {
        to_utc(at(y, mo, d, h, m), z)
    }

    fn hm(s: &str) -> Hm {
        Hm::parse(s).unwrap()
    }

    fn draft(schedule: Schedule) -> Draft {
        Draft { name: "Replies needed".into(), prompt: "List unread email that needs a reply".into(), schedule, report: Report::Changes, provider: String::new(), model: String::new() }
    }

    #[test]
    fn dates_and_weekdays() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(days_from_civil(2026, 12, 7), 20_794);
        assert_eq!(civil_from_days(20_794), (2026, 12, 7));
        assert_eq!(weekday(days_from_civil(2026, 12, 7)), 1, "7 Dec 2026 is a Monday");
        assert_eq!(weekday(0), 4, "1 Jan 1970 was a Thursday");
        assert_eq!(days_in_month(2028, 2), 29);
        assert_eq!(days_in_month(2026, 2), 28);
        assert_eq!(days_in_month(2100, 2), 28);
        for z in [-1000, 0, 365, 20_000, 60_000] {
            let (y, m, d) = civil_from_days(z);
            assert_eq!(days_from_civil(y, m, d), z);
        }
        assert_eq!(DateTime::parse("2026-02-30T09:00"), None, "no such day");
        assert_eq!(DateTime::parse("2026-12-08T09:00").unwrap().stored(), "2026-12-08T09:00");
        assert_eq!(Hm::parse("24:00"), None);
        assert_eq!(hm("9:05").stored(), "09:05");
    }

    #[test]
    fn local_times_across_daylight_saving() {
        let z = Eastern;
        // An ordinary time.
        assert_eq!(local(&z, 2026, 1, 5, 9, 0), at(2026, 1, 5, 14, 0));
        assert_eq!(local(&z, 2026, 7, 6, 9, 0), at(2026, 7, 6, 13, 0));
        // 2:30 doesn't exist on 8 Mar: it's 3:30 EDT.
        assert_eq!(local(&z, 2026, 3, 8, 2, 30), at(2026, 3, 8, 7, 30));
        assert_eq!(to_wall(at(2026, 3, 8, 7, 30), &z), at(2026, 3, 8, 3, 30));
        // 1:30 happens twice on 1 Nov: the first one (EDT).
        assert_eq!(local(&z, 2026, 11, 1, 1, 30), at(2026, 11, 1, 5, 30));
        // Fixed zones, east and west.
        assert_eq!(local(&Fixed(5 * 3600 + 1800), 2026, 12, 8, 9, 0), at(2026, 12, 8, 3, 30));
        assert_eq!(local(&Fixed(-8 * 3600), 2026, 12, 8, 9, 0), at(2026, 12, 8, 17, 0));
    }

    #[test]
    fn daily_and_weekdays_keep_their_local_time_through_daylight_saving() {
        let z = Eastern;
        let daily = Schedule::Daily(hm("09:00"));
        // The day before the clocks go forward, then the day after: 9:00 local both times.
        let sat = local(&z, 2026, 3, 7, 9, 0);
        let sun = daily.next_after(sat, &z).unwrap();
        assert_eq!(sun, local(&z, 2026, 3, 8, 9, 0));
        assert_eq!(sun - sat, 23 * 3600, "the day is an hour short");
        let back = daily.next_after(local(&z, 2026, 10, 31, 9, 0), &z).unwrap();
        assert_eq!(back - local(&z, 2026, 10, 31, 9, 0), 25 * 3600, "and an hour long in the fall");
        // A time in the gap runs once, just after it.
        let gap = Schedule::Daily(hm("02:30"));
        let t = gap.next_after(local(&z, 2026, 3, 7, 12, 0), &z).unwrap();
        assert_eq!(to_wall(t, &z), at(2026, 3, 8, 3, 30));
        assert_eq!(to_wall(gap.next_after(t, &z).unwrap(), &z), at(2026, 3, 9, 2, 30));
        // A time that happens twice runs once (the first), then the next day.
        let twice = Schedule::Daily(hm("01:30"));
        let first = twice.next_after(local(&z, 2026, 10, 31, 12, 0), &z).unwrap();
        assert_eq!(first, at(2026, 11, 1, 5, 30));
        assert_eq!(twice.next_after(first, &z).unwrap(), local(&z, 2026, 11, 2, 1, 30), "not again an hour later");
        // Same time today if it hasn't passed, else tomorrow.
        assert_eq!(daily.next_after(local(&z, 2026, 12, 7, 8, 59), &z), Some(local(&z, 2026, 12, 7, 9, 0)));
        assert_eq!(daily.next_after(local(&z, 2026, 12, 7, 9, 0), &z), Some(local(&z, 2026, 12, 8, 9, 0)), "strictly after");
        // Weekdays: Friday's run, then Monday's.
        let wd = Schedule::Weekdays(hm("09:00"));
        let fri = local(&z, 2026, 12, 11, 9, 0);
        assert_eq!(wd.next_after(fri, &z), Some(local(&z, 2026, 12, 14, 9, 0)));
        assert_eq!(wd.next_after(local(&z, 2026, 12, 12, 7, 0), &z), Some(local(&z, 2026, 12, 14, 9, 0)), "Saturday");
    }

    #[test]
    fn weekly_once_and_every_across_month_and_year_ends() {
        let z = Fixed(3600);
        // Mondays and Thursdays at 8:30, from Thursday 31 Dec 2026 after 8:30: Monday 4 Jan.
        let wk = Schedule::Weekly(vec![1, 4], hm("08:30"));
        assert_eq!(weekday(days_from_civil(2026, 12, 31)), 4);
        assert_eq!(wk.next_after(local(&z, 2026, 12, 31, 9, 0), &z), Some(local(&z, 2027, 1, 4, 8, 30)));
        assert_eq!(wk.next_after(local(&z, 2026, 12, 31, 8, 0), &z), Some(local(&z, 2026, 12, 31, 8, 30)));
        // Sunday only (7).
        let sun = Schedule::Weekly(vec![7], hm("20:00"));
        assert_eq!(sun.next_after(local(&z, 2027, 2, 28, 21, 0), &z), Some(local(&z, 2027, 3, 7, 20, 0)));
        // Daily across the end of February in a leap year.
        let daily = Schedule::Daily(hm("23:45"));
        assert_eq!(daily.next_after(local(&z, 2028, 2, 28, 23, 50), &z), Some(local(&z, 2028, 2, 29, 23, 45)));
        assert_eq!(daily.next_after(local(&z, 2026, 1, 31, 23, 50), &z), Some(local(&z, 2026, 2, 1, 23, 45)));
        // Once: then never again.
        let once = Schedule::Once(DateTime::parse("2026-12-08T09:00").unwrap());
        let t = once.next_after(local(&z, 2026, 12, 7, 12, 0), &z).unwrap();
        assert_eq!(t, local(&z, 2026, 12, 8, 9, 0));
        assert_eq!(once.next_after(t, &z), None);
        // Every N minutes counts from the time given.
        assert_eq!(Schedule::Every(60).next_after(1000, &z), Some(1000 + 3600));
        // A page trigger's next check.
        let page = Schedule::Trigger(Trigger::Page { url: "https://shop.example/item".into(), watch: String::new(), minutes: 30 });
        assert_eq!(page.next_after(1000, &z), Some(1000 + 1800));
    }

    #[test]
    fn a_new_time_zone_moves_the_next_run_to_local_time_there() {
        let mut list = Routines::default();
        let home = Fixed(0);
        let now = local(&home, 2026, 12, 7, 6, 0);
        let id = list.add(draft(Schedule::Daily(hm("09:00"))), now, &home).unwrap();
        assert_eq!(list.get(&id).unwrap().next_run, Some(local(&home, 2026, 12, 7, 9, 0)));
        // The computer moved to UTC-5: 9:00 there.
        let away = Fixed(-5 * 3600);
        list.settle(&away);
        assert_eq!(list.get(&id).unwrap().next_run, Some(local(&away, 2026, 12, 7, 9, 0)));
    }

    #[test]
    fn the_fifteen_minute_floor_and_other_checks() {
        assert!(Schedule::Every(14).check().unwrap_err().contains("15 minutes"));
        assert!(Schedule::Every(15).check().is_ok());
        let page = |m| Schedule::Trigger(Trigger::Page { url: "https://shop.example/".into(), watch: String::new(), minutes: m });
        assert!(page(5).check().is_err(), "page checks too");
        assert!(page(15).check().is_ok());
        assert!(Schedule::Trigger(Trigger::Page { url: "file:///c:/x".into(), watch: String::new(), minutes: 30 }).check().is_err());
        assert!(Schedule::Weekly(vec![], hm("09:00")).check().is_err());
        assert!(Schedule::Weekly(vec![8], hm("09:00")).check().is_err());
        let mut list = Routines::default();
        let z = Fixed(0);
        assert!(list.add(Draft { prompt: "  ".into(), ..draft(Schedule::Daily(hm("09:00"))) }, 0, &z).is_err(), "nothing to do");
        // A time that has passed.
        let once = Schedule::Once(DateTime::parse("2026-12-01T09:00").unwrap());
        assert!(list.add(draft(once), local(&z, 2026, 12, 7, 9, 0), &z).unwrap_err().contains("passed"));
        // From the model: the same rules.
        assert!(Draft::from_tool(&json!({ "name": "x", "prompt": "y", "when": "every", "minutes": 5 })).is_err());
        let d = Draft::from_tool(&json!({ "name": "Replies", "prompt": "List replies", "when": "weekdays", "at": "9:00", "report": "changes" })).unwrap();
        assert_eq!((d.schedule.clone(), d.report), (Schedule::Weekdays(hm("09:00")), Report::Changes));
        assert_eq!(d.schedule.describe(), "Every weekday at 9:00");
    }

    #[test]
    fn descriptions() {
        assert_eq!(Schedule::Daily(hm("09:00")).describe(), "Daily at 9:00");
        assert_eq!(Schedule::Every(60).describe(), "Every hour");
        assert_eq!(Schedule::Every(90).describe(), "Every 90 minutes");
        assert_eq!(Schedule::Every(120).describe(), "Every 2 hours");
        assert_eq!(Schedule::Weekly(vec![1, 4], hm("08:30")).describe(), "Every Mon and Thu at 8:30");
        assert_eq!(Schedule::Weekly(vec![1, 3, 5], hm("08:30")).describe(), "Every Mon, Wed and Fri at 8:30");
        assert_eq!(Schedule::Once(DateTime::parse("2026-12-08T09:00").unwrap()).describe(), "Once, Tue 8 Dec at 9:00");
        let page = Schedule::Trigger(Trigger::Page { url: "https://www.shop.example/item/1".into(), watch: String::new(), minutes: 30 });
        assert_eq!(page.describe(), "When shop.example/item/1 changes · checked every 30 minutes");
    }

    #[test]
    fn json_round_trips_and_a_bare_list_is_read() {
        let z = Fixed(0);
        let mut list = Routines::default();
        for s in [
            Schedule::Once(DateTime::parse("2030-01-01T09:00").unwrap()),
            Schedule::Every(60),
            Schedule::Daily(hm("09:00")),
            Schedule::Weekdays(hm("09:00")),
            Schedule::Weekly(vec![1, 4], hm("08:30")),
            Schedule::Trigger(Trigger::Page { url: "https://shop.example/".into(), watch: "Price".into(), minutes: 30 }),
        ] {
            assert_eq!(Schedule::from_json(&s.to_json()), Some(s.clone()));
            list.add(draft(s), 1000, &z).unwrap();
        }
        list.paused_all = true;
        list.at_login = true;
        list.needs("r2", "Click “Send”?", 2000);
        list.grant("r3", "https://mail.example");
        let back = Routines::from_json(&list.to_json());
        assert_eq!(back, list);
        // The spec's form: a bare list.
        let bare = r#"[{"id": "r1", "name": "Replies needed", "prompt": "…", "schedule": {"kind": "weekdays", "at": "09:00"},
            "report": "changes", "provider": "chatgpt", "model": "gpt-6.2-sol", "paused": false,
            "last_run": 1733560800, "next_run": 1733650800, "chat": 12}, {"id": "bad"}]"#;
        let r = Routines::from_json(bare);
        assert_eq!(r.list.len(), 1, "one that can't be read is dropped");
        assert_eq!((r.list[0].schedule.clone(), r.list[0].chat, r.list[0].last_run), (Schedule::Weekdays(hm("09:00")), Some(12), Some(1733560800)));
        assert_eq!(Routines::from_json("not json"), Routines::default());
    }

    #[test]
    fn a_missed_run_runs_once_then_counts_from_now() {
        let z = Fixed(0);
        let mut list = Routines::default();
        let made = local(&z, 2026, 12, 1, 8, 0);
        let id = list.add(draft(Schedule::Daily(hm("09:00"))), made, &z).unwrap();
        // The browser was closed (or the computer asleep) for six days.
        let back = local(&z, 2026, 12, 7, 12, 0);
        list.settle(&z);
        let starts = list.plan(back, &[], 0, &z);
        assert_eq!(starts, vec![(id.clone(), Due::Run(None))], "once, not six times");
        assert_eq!(list.get(&id).unwrap().last_run, Some(back));
        assert_eq!(list.get(&id).unwrap().next_run, Some(local(&z, 2026, 12, 8, 9, 0)), "no backlog");
        assert!(list.plan(back + 60, &[], 0, &z).is_empty());
        // A missed one-time run runs too.
        let once = list.add(draft(Schedule::Once(DateTime::parse("2026-12-07T13:00").unwrap())), back, &z).unwrap();
        let later = local(&z, 2026, 12, 9, 10, 0);
        list.settle(&z);
        let due: Vec<String> = list.plan(later, &[], 0, &z).into_iter().map(|(id, _)| id).collect();
        assert!(due.contains(&once));
        assert_eq!(list.get(&once).unwrap().next_run, None, "and never again");
    }

    #[test]
    fn at_most_two_at_once_and_one_run_per_routine() {
        let z = Fixed(0);
        let mut list = Routines::default();
        let made = local(&z, 2026, 12, 7, 8, 0);
        let ids: Vec<String> = (0..3).map(|_| list.add(draft(Schedule::Daily(hm("09:00"))), made, &z).unwrap()).collect();
        let nine = local(&z, 2026, 12, 7, 9, 0);
        let first = list.plan(nine, &[], 0, &z);
        assert_eq!(first.len(), MAX_AT_ONCE);
        // The third waits for a slot, and starts once one is free.
        let busy: Vec<&str> = first.iter().map(|(id, _)| id.as_str()).collect();
        assert!(list.plan(nine + 60, &busy, 2, &z).is_empty());
        let third = list.plan(nine + 120, &busy[..1], 1, &z);
        assert_eq!(third, vec![(ids[2].clone(), Due::Run(None))]);
        // A run still going when its next time comes: that time is skipped, not run twice.
        let mut list = Routines::default();
        let every = list.add(draft(Schedule::Every(15)), made, &z).unwrap();
        assert_eq!(list.plan(made + 15 * 60, &[], 0, &z).len(), 1);
        let still = made + 30 * 60;
        assert!(list.plan(still, &[every.as_str()], 1, &z).is_empty());
        assert_eq!(list.get(&every).unwrap().next_run, Some(still + 15 * 60), "next counts from now");
        assert!(list.plan(still + 60, &[], 0, &z).is_empty(), "the run ended: not run straight after");
        // Pause all: nothing.
        list.paused_all = true;
        assert!(list.plan(still + 3600, &[], 0, &z).is_empty());
        assert!(!list.any_active());
    }

    #[test]
    fn at_most_twenty_active_and_pausing_doesnt_catch_up() {
        let z = Fixed(0);
        let mut list = Routines::default();
        for _ in 0..MAX_ACTIVE {
            list.add(draft(Schedule::Daily(hm("09:00"))), 0, &z).unwrap();
        }
        assert!(list.add(draft(Schedule::Daily(hm("09:00"))), 0, &z).unwrap_err().contains("20"));
        list.set_paused("r1", true, 0, &z).unwrap();
        let id = list.add(draft(Schedule::Daily(hm("09:00"))), 0, &z).unwrap();
        assert!(list.set_paused("r1", false, 0, &z).is_err(), "unpausing counts too");
        // Paused over 9:00 and back at 10:00: that run isn't made up.
        let paused_at = local(&z, 2026, 12, 7, 8, 0);
        list.set_paused(&id, true, paused_at, &z).unwrap();
        assert!(list.plan(local(&z, 2026, 12, 7, 9, 30), &[], 0, &z).iter().all(|(i, _)| *i != id));
        list.set_paused(&id, false, local(&z, 2026, 12, 7, 10, 0), &z).unwrap();
        assert_eq!(list.get(&id).unwrap().next_run, Some(local(&z, 2026, 12, 8, 9, 0)));
    }

    #[test]
    fn editing_or_deleting_one_mid_run() {
        let z = Fixed(0);
        let mut list = Routines::default();
        let made = local(&z, 2026, 12, 7, 8, 0);
        let id = list.add(draft(Schedule::Daily(hm("09:00"))), made, &z).unwrap();
        assert_eq!(list.plan(local(&z, 2026, 12, 7, 9, 0), &[], 0, &z).len(), 1);
        // Edited while its run goes: the run keeps going; the next one uses the new schedule.
        let d = Draft { prompt: "List replies from today".into(), ..draft(Schedule::Daily(hm("18:00"))) };
        list.edit(&id, d, local(&z, 2026, 12, 7, 9, 5), &z).unwrap();
        let r = list.get(&id).unwrap();
        assert_eq!((r.prompt.as_str(), r.next_run), ("List replies from today", Some(local(&z, 2026, 12, 7, 18, 0))));
        assert_eq!(r.last_run, Some(local(&z, 2026, 12, 7, 9, 0)), "its run is still its last");
        assert!(list.edit(&id, draft(Schedule::Every(3)), 0, &z).is_err());
        assert!(list.delete(&id));
        assert!(!list.delete(&id));
        assert!(list.plan(local(&z, 2026, 12, 7, 18, 0), &[], 0, &z).is_empty());
        // Run now.
        let other = list.add(draft(Schedule::Weekly(vec![7], hm("09:00"))), made, &z).unwrap();
        assert!(list.run_now(&other, made + 60));
        assert_eq!(list.plan(made + 60, &[], 0, &z), vec![(other.clone(), Due::Run(None))]);
    }

    #[test]
    fn needs_attention_waits_twelve_hours_then_is_skipped() {
        let z = Fixed(0);
        let mut list = Routines::default();
        let id = list.add(draft(Schedule::Every(60)), 0, &z).unwrap();
        list.needs(&id, "Let the agent click and type on mail.example?", 1000);
        assert_eq!(list.get(&id).unwrap().attention.as_ref().map(|a| a.question.as_str()), Some("Let the agent click and type on mail.example?"));
        // Nothing new starts while it waits, even after a restart (no run going).
        assert!(list.plan(1000 + 7200, &[], 0, &z).is_empty());
        assert!(list.expire(1000 + ATTENTION_SECS - 1).is_empty());
        assert_eq!(list.expire(1000 + ATTENTION_SECS), vec![id.clone()]);
        let r = list.get(&id).unwrap();
        assert_eq!((r.attention.clone(), r.last.as_str()), (None, SKIPPED));
        assert_eq!(list.plan(1000 + ATTENTION_SECS, &[], 0, &z).len(), 1, "then it runs on its schedule again");
        // Answered: cleared.
        list.needs(&id, "q", 5);
        list.answered(&id);
        assert_eq!(list.get(&id).unwrap().attention, None);
    }

    #[test]
    fn page_triggers_fire_on_change_and_need_the_user_when_the_page_fails_or_changes_shape() {
        let z = Fixed(0);
        let mut list = Routines::default();
        let page = Schedule::Trigger(Trigger::Page { url: "https://shop.example/item".into(), watch: "Price".into(), minutes: 30 });
        let id = list.add(draft(page), 0, &z).unwrap();
        assert_eq!(list.plan(1800, &[], 0, &z), vec![(id.clone(), Due::Check)]);
        assert_eq!(list.get(&id).unwrap().next_run, Some(3600), "the next check counts from this one");
        // The first check only notes the text; the same text again does nothing.
        assert_eq!(list.page_checked(&id, PageCheck::Text("Price 320".into()), 1800), None);
        assert_eq!(list.page_checked(&id, PageCheck::Text("Price  320 ".into()), 3600), None, "whitespace isn't a change");
        let fired = list.page_checked(&id, PageCheck::Text("Price 290".into()), 5400).unwrap();
        assert!(fired.contains("shop.example/item"), "{fired}");
        // A check doesn't take a run slot; a fire with no free slot waits for one.
        list.get_mut(&id).unwrap().fired = Some(fired.clone());
        assert!(list.plan(5400, &[], 2, &z).is_empty());
        assert_eq!(list.plan(5460, &[], 1, &z), vec![(id.clone(), Due::Run(Some(fired)))]);
        // A page that fails to load: three times in a row needs the user.
        for i in 0..FAILS_BEFORE_ATTENTION {
            assert!(list.get(&id).unwrap().attention.is_none(), "not after {i}");
            assert_eq!(list.page_checked(&id, PageCheck::Failed("The page didn't load.".into()), 6000 + i as i64), None);
        }
        assert!(list.get(&id).unwrap().attention.as_ref().unwrap().question.contains("didn't load"));
        // A good check clears the count.
        list.answered(&id);
        list.page_checked(&id, PageCheck::Failed("x".into()), 7000);
        list.page_checked(&id, PageCheck::Text("Price 290".into()), 7100);
        assert_eq!(list.get(&id).unwrap().fails, 0);
        // The watched words are gone: the page changed shape.
        assert_eq!(list.page_checked(&id, PageCheck::Missing, 7200), None);
        assert!(list.get(&id).unwrap().attention.as_ref().unwrap().question.contains("“Price”"));
    }

    #[test]
    fn page_results_and_the_check_script() {
        assert_eq!(page_result(Ok(r#""{\"text\":\"Price 290\"}""#.into())), PageCheck::Text("Price 290".into()));
        assert_eq!(page_result(Ok(r#"{"missing":true}"#.into())), PageCheck::Missing);
        assert!(matches!(page_result(Err("boom".into())), PageCheck::Failed(_)));
        assert!(matches!(page_result(Ok("null".into())), PageCheck::Failed(_)));
        // An error page, an HTTP error or an empty page is a failed load, never a change.
        assert_eq!(page_result(Ok(r#"{"error":"HTTP 404"}"#.into())), PageCheck::Failed("HTTP 404".into()));
        assert!(matches!(page_result(Ok(r#"{"text":"  
 "}"#.into())), PageCheck::Failed(_)));
        let s0 = page_script("");
        assert!(s0.contains("responseStatus") && s0.contains("location.protocol"), "the script checks how the page loaded");
        let s = page_script("Price \"now\"");
        assert!(s.contains(r#""Price \"now\"""#), "the words go in as a JSON string: {s}");
        assert_eq!(hash_text("a  b\n c"), hash_text("a b c"));
        assert_ne!(hash_text("a b"), hash_text("a c"));
    }

    #[test]
    fn started_at_login_the_switch_isnt_an_address() {
        let mut args = vec!["--background".to_string()];
        assert!(take_background(&mut args));
        assert!(args.is_empty());
        let mut args = vec!["example.com".to_string()];
        assert!(!take_background(&mut args));
        assert_eq!(args, vec!["example.com"]);
    }

    #[test]
    fn nothing_new_is_quiet() {
        for q in ["Nothing new", "Nothing new.", "nothing new", "  Nothing new\n"] {
            assert!(is_quiet(q), "{q}");
        }
        for not in ["Two new emails need a reply.", "Nothing new from Anna, but Bob wrote twice: …", ""] {
            assert!(!is_quiet(not), "{not}");
        }
    }

    #[test]
    fn the_run_message_carries_the_prompt_notes_and_trigger() {
        let z = Fixed(0);
        let mut list = Routines::default();
        let id = list.add(draft(Schedule::Daily(hm("09:00"))), 0, &z).unwrap();
        let r = list.get(&id).unwrap();
        let m = run_message(r, "- Mon 9:00: Anna asked about the invoice.", Some("The page shop.example/item changed."), "Tue 8 Dec 9:00");
        assert!(m.contains("List unread email that needs a reply"));
        assert!(m.contains("Anna asked about the invoice"));
        assert!(m.contains("The page shop.example/item changed."));
        assert!(m.contains(NOTHING_NEW), "it says how to answer when nothing is new");
        let every = Routine { report: Report::Every, ..r.clone() };
        assert!(!run_message(&every, "", None, "now").contains(NOTHING_NEW));
    }

    #[test]
    fn each_routine_has_its_own_notes() {
        let dir = std::env::temp_dir().join(format!("routines-notes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let notes = Notes::new(&dir);
        notes.record("r1", "Mon 9:00", "Anna asked about the invoice.\nAnd more.");
        notes.record("r2", "Mon 9:05", "Price is 320.");
        assert!(notes.read("r1").contains("Anna asked about the invoice. And more."));
        assert!(!notes.read("r1").contains("320"), "one routine never sees another's");
        assert!(!notes.read("r2").contains("Anna"));
        for i in 0..8 {
            notes.record("r1", &format!("run {i}"), "x");
        }
        let kept = notes.read("r1");
        assert_eq!(kept.lines().count(), NOTES_KEPT);
        assert!(kept.contains("run 7") && !kept.contains("Anna"));
        assert!(dir.join("r1.md").exists());
        // Ids are checked: no path in a file name.
        notes.record("../x", "w", "y");
        assert_eq!(notes.read("../x"), "");
        assert!(!dir.parent().unwrap().join("x.md").exists());
        notes.delete("r1");
        assert_eq!(notes.read("r1"), "");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn labels_for_the_list() {
        let z = Fixed(0);
        let now = local(&z, 2026, 12, 7, 12, 0);
        assert_eq!(when_label(local(&z, 2026, 12, 7, 9, 0), now, &z), "Today 9:00");
        assert_eq!(when_label(local(&z, 2026, 12, 8, 9, 0), now, &z), "Tomorrow 9:00");
        assert_eq!(when_label(local(&z, 2026, 12, 6, 21, 30), now, &z), "Yesterday 21:30");
        assert_eq!(when_label(local(&z, 2026, 12, 14, 9, 0), now, &z), "Mon 14 Dec 9:00");
        let mut list = Routines::default();
        let id = list.add(draft(Schedule::Daily(hm("09:00"))), now, &z).unwrap();
        list.needs(&id, "Click “Send”?", now);
        let ui = list.to_ui(now, &z, &[id.as_str()]);
        assert_eq!(ui["list"][0]["when"], "Daily at 9:00");
        assert_eq!(ui["list"][0]["next"], "Tomorrow 9:00");
        assert_eq!(ui["list"][0]["attention"]["question"], "Click “Send”?");
        assert_eq!(ui["list"][0]["running"], true);
        assert_eq!(ui["pausedAll"], false);
    }
}
