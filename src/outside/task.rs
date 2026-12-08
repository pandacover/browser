//! `browser --task "<text>" [--json] [--timeout 300]`: hand a whole task to the browser's own
//! agent (a background task, on the user's chosen provider), wait for it, and print the answer,
//! or with `--json`:
//!
//! ```json
//! {"task": "t7", "outcome": "done", "answer": "…", "steps": 12, "error": null}
//! ```
//!
//! `outcome` is done, partial, stopped, needs_attention (it waits for the user, past the timeout) or
//! failed. The exit code is 0 for done, 2 for needs_attention, 1 otherwise. It never opens a
//! window of its own; the task shows in the browser like any other, and the user approves this
//! command line as an app the first time.

use std::{
    io::{self, Write},
    sync::mpsc,
    thread,
    time::Duration,
};

use serde_json::{Value, json};

use super::{
    Link,
    proto::{self, MAX_RESULT, Msg},
};

/// The one call's id.
pub const CALL_ID: &str = "task";
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(300);
/// After asking the browser to stop at the timeout, how long to wait for its answer.
const CANCEL_WAIT: Duration = Duration::from_secs(5);
/// The name this command line gives (the card shows it, and the program that ran it).
pub const NAME: &str = "Command line";

#[derive(Debug, PartialEq)]
pub struct Args {
    pub text: String,
    pub json: bool,
    pub timeout: Duration,
}

pub const USAGE: &str = "Usage: browser --task \"<what to do>\" [--json] [--timeout <seconds>]";

/// The arguments after `--task`.
pub fn parse_args(args: &[String]) -> Result<Args, String> {
    let mut text: Option<String> = None;
    let mut json = false;
    let mut timeout = DEFAULT_TIMEOUT;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--json" => json = true,
            "--timeout" => {
                let secs = it.next().and_then(|s| s.parse::<u64>().ok()).filter(|&s| s > 0).ok_or_else(|| format!("--timeout needs a number of seconds. {USAGE}"))?;
                timeout = Duration::from_secs(secs);
            }
            flag if flag.starts_with("--") => return Err(format!("Unknown option {flag}. {USAGE}")),
            _ if text.is_some() => return Err(format!("Put what to do in one quoted argument. {USAGE}")),
            words => text = Some(words.to_string()),
        }
    }
    let text = text.filter(|t| !t.trim().is_empty()).ok_or_else(|| USAGE.to_string())?;
    Ok(Args { text: text.trim().to_string(), json, timeout })
}

#[derive(Clone, Debug, PartialEq)]
pub struct Outcome {
    pub task: String,
    pub outcome: String,
    pub answer: String,
    pub steps: u64,
    pub error: Option<String>,
    pub unknown_effects: u64,
}

impl Outcome {
    pub fn failed(error: &str) -> Outcome {
        Outcome { task: String::new(), outcome: "failed".into(), answer: String::new(), steps: 0, error: Some(error.into()), unknown_effects: 0 }
    }

    /// The browser's JSON for a run_task, or what it said instead.
    pub fn from_text(text: &str) -> Outcome {
        let Ok(v) = serde_json::from_str::<Value>(text) else { return Outcome::failed(text) };
        let Some(outcome) = v["outcome"].as_str() else { return Outcome::failed(text) };
        Outcome {
            task: v["task"].as_str().unwrap_or_default().to_string(),
            outcome: outcome.to_string(),
            answer: v["answer"].as_str().unwrap_or_default().to_string(),
            steps: v["steps"].as_u64().unwrap_or(0),
            error: v["error"].as_str().map(str::to_string),
            unknown_effects: v["unknownEffects"].as_u64().unwrap_or(0),
        }
    }

    pub fn to_json(&self) -> Value {
        let mut value = json!({ "task": self.task, "outcome": self.outcome, "answer": self.answer, "steps": self.steps, "error": self.error });
        if self.unknown_effects > 0 {
            value["unknownEffects"] = json!(self.unknown_effects);
        }
        value
    }

    /// 0 done, 2 needs the user, 1 anything else.
    pub fn code(&self) -> i32 {
        match self.outcome.as_str() {
            "done" => 0,
            "needs_attention" => 2,
            _ => 1,
        }
    }

    /// What to print: (stdout, stderr).
    pub fn print(&self, as_json: bool) -> (String, String) {
        if as_json {
            return (format!("{}\n", self.to_json()), String::new());
        }
        let line = |s: &str| if s.is_empty() { String::new() } else { format!("{s}\n") };
        let mut result = match self.outcome.as_str() {
            "done" => (line(&self.answer), String::new()),
            "needs_attention" => {
                let why = self.error.as_deref().filter(|e| !e.is_empty()).unwrap_or("it's waiting for an answer");
                (line(&self.answer), format!("The task needs you in the browser: {why}\n"))
            }
            "partial" => (line(&self.answer), line(self.error.as_deref().unwrap_or("Partially completed."))),
            "stopped" => (line(&self.answer), line(self.error.as_deref().unwrap_or("Stopped."))),
            _ => (String::new(), line(self.error.as_deref().unwrap_or("The task failed."))),
        };
        if self.unknown_effects > 0 {
            result.1.push_str(&format!("{} action(s) have an unknown effect. Verify before repeating them.\n", self.unknown_effects));
        }
        result
    }
}

/// Run the task over `link`.
pub fn run(link: Link, args: &Args) -> Outcome {
    let Link { mut reader, mut writer, .. } = link;
    let mut say = |m: Msg| writer.write_all(m.line().as_bytes()).and_then(|_| writer.flush()).is_ok();
    let (tx, rx) = mpsc::channel::<Msg>();
    thread::spawn(move || {
        while let Ok(Some(line)) = proto::read_line(&mut reader, MAX_RESULT) {
            if let Ok(m) = proto::parse(&line) {
                if tx.send(m).is_err() {
                    return;
                }
            }
        }
    });
    if !say(Msg::Hello { name: NAME.into(), version: env!("CARGO_PKG_VERSION").into(), pid: std::process::id() }) {
        return Outcome::failed(super::mcp::GONE);
    }
    let deadline = std::time::Instant::now() + args.timeout;
    let mut welcomed = false;
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        match rx.recv_timeout(left) {
            Ok(Msg::Welcome { .. }) if !welcomed => {
                welcomed = true;
                let call = Msg::Call { id: CALL_ID.into(), tool: super::tools::RUN_TASK.into(), input: json!({ "prompt": args.text }) };
                if !say(call) {
                    return Outcome::failed(super::mcp::GONE);
                }
            }
            Ok(Msg::Result { id, output, .. }) if id == CALL_ID => return Outcome::from_text(output[0]["text"].as_str().unwrap_or_default()),
            Ok(Msg::Refused { reason } | Msg::Bye { reason }) => return Outcome::failed(&reason),
            Ok(_) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return Outcome::failed(super::mcp::GONE),
            Err(mpsc::RecvTimeoutError::Timeout) => break,
        }
    }
    let secs = args.timeout.as_secs();
    if !welcomed {
        let mut o = Outcome::failed(&format!("Still waiting after {secs} s for the user to allow this in the browser."));
        o.outcome = "needs_attention".into();
        return o;
    }
    // Past the timeout: the browser says where the task stands (and stops it, unless it waits
    // for the user).
    say(Msg::Cancel { id: CALL_ID.into() });
    let until = std::time::Instant::now() + CANCEL_WAIT;
    while let Ok(m) = rx.recv_timeout(until.saturating_duration_since(std::time::Instant::now())) {
        if let Msg::Result { id, output, .. } = m {
            if id == CALL_ID {
                return Outcome::from_text(output[0]["text"].as_str().unwrap_or_default());
            }
        }
    }
    Outcome::failed(&format!("Timed out after {secs} s."))
}

/// `browser --task …` from a terminal or script.
pub fn main(args: &[String]) -> i32 {
    attach_console();
    let args = match parse_args(args) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    let outcome = match super::connect_or_start(&super::channel::default_name()) {
        Ok(link) => run(link, &args),
        Err(_) => Outcome::failed(super::mcp::NOT_RUNNING),
    };
    let (out, err) = outcome.print(args.json);
    let _ = io::stdout().write_all(out.as_bytes());
    let _ = io::stdout().flush();
    let _ = io::stderr().write_all(err.as_bytes());
    outcome.code()
}

/// A release build has no console of its own (it's a window app): print into the terminal it
/// was started from, unless its output already goes somewhere (a pipe, a file).
#[cfg(windows)]
fn attach_console() {
    use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_OUTPUT_HANDLE};
    unsafe {
        let out = GetStdHandle(STD_OUTPUT_HANDLE);
        if out.is_err() || out.is_ok_and(|h| h.is_invalid() || h.0.is_null()) {
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

#[cfg(not(windows))]
fn attach_console() {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::outside::{
        broker::{self, Answer},
        channel,
        fake::FakeBrowser,
    };

    fn a(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn arguments() {
        assert_eq!(
            parse_args(&a(&["find the latest invoice and give me its total", "--json", "--timeout", "60"])),
            Ok(Args { text: "find the latest invoice and give me its total".into(), json: true, timeout: Duration::from_secs(60) })
        );
        assert_eq!(parse_args(&a(&["--json", "do it"])), Ok(Args { text: "do it".into(), json: true, timeout: DEFAULT_TIMEOUT }));
        for bad in [&[][..], &["   "], &["x", "--timeout"], &["x", "--timeout", "soon"], &["x", "--timeout", "0"], &["x", "--colour"], &["x", "y"]] {
            assert!(parse_args(&a(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn exit_codes_and_what_is_printed() {
        let done = Outcome { task: "t7".into(), outcome: "done".into(), answer: "Total: $129.00".into(), steps: 12, error: None, unknown_effects: 0 };
        assert_eq!(done.code(), 0);
        assert_eq!(done.print(false), ("Total: $129.00\n".into(), String::new()));
        let (out, err) = done.print(true);
        assert_eq!(serde_json::from_str::<Value>(&out).unwrap(), json!({ "task": "t7", "outcome": "done", "answer": "Total: $129.00", "steps": 12, "error": null }));
        assert!(out.ends_with('\n') && err.is_empty());
        let needs = Outcome { outcome: "needs_attention".into(), ..done.clone() };
        assert_eq!(needs.code(), 2);
        assert!(needs.print(false).1.contains("needs you"), "{:?}", needs.print(false));
        let partial = Outcome::from_text(r#"{"task":"t7","outcome":"partial","answer":"A confirmed result","steps":12,"error":"Step limit.","unknownEffects":1}"#);
        assert_eq!(partial.code(), 1);
        assert_eq!(partial.to_json()["unknownEffects"], 1);
        assert_eq!(partial.print(false).0, "A confirmed result\n");
        assert!(partial.print(false).1.contains("unknown effect"));
        for o in ["stopped", "failed"] {
            assert_eq!(Outcome { outcome: o.into(), ..done.clone() }.code(), 1, "{o}");
        }
        let failed = Outcome::failed("No browser.");
        assert_eq!(failed.print(false), (String::new(), "No browser.\n".into()));
    }

    fn exec(tool: &str, input: &Value) -> Option<(bool, String)> {
        assert_eq!(tool, "run_task");
        let prompt = input["prompt"].as_str().unwrap();
        if prompt.contains("hold") {
            return None;
        }
        if prompt.contains("break") {
            return Some((false, json!({ "task": "t2", "outcome": "failed", "answer": "", "steps": 1, "error": "The agent isn't set up." }).to_string()));
        }
        Some((true, json!({ "task": "t7", "outcome": "done", "answer": "Total: $129.00", "steps": 12, "error": null }).to_string()))
    }

    fn link(b: &FakeBrowser) -> Link {
        Link::new(channel::connect(&b.name).unwrap())
    }

    fn args(text: &str, secs: u64) -> Args {
        Args { text: text.into(), json: true, timeout: Duration::from_secs(secs) }
    }

    #[test]
    fn a_whole_task_comes_back_as_json() {
        let b = FakeBrowser::start("task-done", true, Some(Answer::Allow), exec);
        let o = run(link(&b), &args("find the latest invoice and give me its total", 30));
        assert_eq!(o, Outcome { task: "t7".into(), outcome: "done".into(), answer: "Total: $129.00".into(), steps: 12, error: None, unknown_effects: 0 });
        assert!(b.saw("asked Command line"), "the command line is an app the user approves");
        assert!(b.saw("call run_task"));
    }

    #[test]
    fn a_task_that_fails_says_why() {
        let b = FakeBrowser::start("task-fail", true, Some(Answer::Allow), exec);
        let o = run(link(&b), &args("break", 30));
        assert_eq!((o.outcome.as_str(), o.error.as_deref(), o.code()), ("failed", Some("The agent isn't set up."), 1));
    }

    #[test]
    fn turned_down_or_off_is_failed_with_the_reason() {
        let b = FakeBrowser::start("task-deny", true, Some(Answer::Deny), exec);
        let o = run(link(&b), &args("x", 30));
        assert_eq!((o.outcome.as_str(), o.error.as_deref()), ("failed", Some(broker::DENIED)));
        let off = FakeBrowser::start("task-off", false, None, exec);
        assert_eq!(run(link(&off), &args("x", 30)).error.as_deref(), Some(broker::OFF));
    }

    #[test]
    fn past_the_timeout_it_asks_the_browser_where_things_stand() {
        let b = FakeBrowser::start("task-wait", true, Some(Answer::Allow), exec);
        let o = run(link(&b), &Args { text: "hold on a question".into(), json: true, timeout: Duration::from_millis(300) });
        assert!(b.saw("cancel task"), "{:?}", b.log.lock().unwrap());
        assert_eq!((o.outcome.as_str(), o.code()), ("needs_attention", 2));
    }
}
