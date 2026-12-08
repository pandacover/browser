//! `act` (03): up to 50 page actions in one tab, in order, as one tool call. The safety rules
//! look at every target first (`locateMany`, then `policy::check_batch`), so a batch asks at
//! most once for the site and once for its sensitive targets, listed. Then each step runs as a
//! single action would (located again, scrolled into view, the same input), with a short
//! settle between steps instead of `SETTLE`. One `changes` covers the whole batch.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{Act, Stage, Undo, page_error, page_target, pointer::pointer_checks};
use crate::{
    agent::policy::{self, Approval, BatchDecision, Decision},
    browser::Browser,
};

/// After a step: the first look at whether the page is quiet, how often to look again, and
/// the longest a step waits for it.
const STEP_SETTLE: Duration = Duration::from_millis(120);
const STEP_POLL: Duration = Duration::from_millis(100);
const STEP_SETTLE_MAX: Duration = Duration::from_millis(1500);
/// Refs listed in a summary before it shortens the list.
const REFS_LISTED: usize = 10;
/// Failures named in a summary.
const FAILURES_NAMED: usize = 3;

#[derive(Clone, Debug, PartialEq)]
pub(in crate::browser) enum StepResult {
    Ran,
    Skipped(String),
    Failed(String),
    Unknown,
    NotRun,
}

#[derive(Clone, Debug)]
pub(in crate::browser) struct Batch {
    pub steps: Vec<Value>,
    /// The step to run next (the one running, while it's being located or acted on).
    pub next: usize,
    pub keep_going: bool,
    pub results: Vec<StepResult>,
    /// What the user allowed for this batch, if they were asked.
    pub approved: Option<Approval>,
    /// The tab's origin and URL when the batch started; another origin ends it.
    pub origin: String,
    pub url: String,
    /// The page script's watch over the whole batch (`changes` reads it at the end).
    pub token: String,
    /// `locateMany`'s description of each target (empty until it has answered).
    pub targets: Vec<Value>,
    /// After a step: since when it's been settling, and the state a box it set should be in.
    pub settling: Option<(Instant, Option<bool>)>,
    /// Why it stopped early, other than a failed step.
    pub ended: Option<String>,
    /// For a batch of checks only: each box's ref and its state before.
    pub undo: Vec<Value>,
}

impl Batch {
    pub fn new(input: &Value, approved: Option<Approval>) -> Batch {
        Batch {
            steps: input["steps"].as_array().cloned().unwrap_or_default(),
            next: 0,
            keep_going: input["keep_going"] == true,
            results: Vec::new(),
            approved,
            origin: String::new(),
            url: String::new(),
            token: String::new(),
            targets: Vec::new(),
            settling: None,
            ended: None,
            undo: Vec::new(),
        }
    }

    fn stopped(&self) -> bool {
        self.ended.is_some() || (!self.keep_going && self.results.iter().any(|r| matches!(r, StepResult::Failed(_))))
    }

    fn record(&mut self, r: StepResult) {
        self.results.truncate(self.next);
        self.results.push(r);
        self.next += 1;
    }

    /// Preserve the completed steps and distinguish an interrupted dispatch from later steps.
    pub fn cut_short(&mut self, why: String, dispatched: bool) -> String {
        if dispatched {
            if self.settling.is_some_and(|(_, verifying)| verifying.is_some()) {
                if let Some(last) = self.results.last_mut() {
                    *last = StepResult::Unknown;
                }
            } else if self.settling.is_none() && self.next < self.steps.len() {
                self.record(StepResult::Unknown);
            }
        }
        self.ended.get_or_insert(why);
        self.results.resize(self.steps.len(), StepResult::NotRun);
        batch_summary(&self.steps, &self.results, &self.url, self.ended.as_deref())
    }
}

/// A step's tool, as a single call would be (for `page_target` and `touch_run`).
fn tool_of(what: &str) -> &'static str {
    match what {
        "type" => "type_text",
        "choose" => "select_option",
        "press" => "press_key",
        "check" => "check",
        "uncheck" => "uncheck",
        _ => "click",
    }
}

/// The ref and control a step is aimed at, as the page script takes them.
pub(super) fn ref_args(r: &Value) -> Value {
    match r {
        Value::Object(o) => json!({ "ref": o.get("ref").cloned().unwrap_or_default(), "control": o.get("control").cloned().unwrap_or_default() }),
        other => json!({ "ref": other }),
    }
}

/// A step's ref as a summary names it: "e101", or "“Archive” in e100".
fn ref_label(step: &Value) -> String {
    if step["do"] == "pointer" {
        return format!("{}, {}", step["x"], step["y"]);
    }
    match &step["ref"] {
        Value::String(s) => s.clone(),
        Value::Object(o) => format!("“{}” in {}", o.get("control").and_then(Value::as_str).unwrap_or_default(), o.get("ref").and_then(Value::as_str).unwrap_or_default()),
        _ => String::new(),
    }
}

/// The first `type` step whose text was read on another site, and that site (11). A batch
/// can't stop to ask about it, so it doesn't run.
pub(in crate::browser) fn cross_site_step(origin: &str, steps: &[Value], reads: &crate::agent::reads::Reads) -> Option<(usize, String)> {
    steps.iter().enumerate().find_map(|(i, s)| {
        if s["do"] != "type" {
            return None;
        }
        match policy::check_typing(origin, s["text"].as_str().unwrap_or_default(), reads) {
            Decision::Ask(Approval::CrossSite { from, .. }) => Some((i, from)),
            _ => None,
        }
    })
}

/// "e1, e2, e3, e4, e5, … e23, e24" for more than 10.
pub(in crate::browser) fn short_refs(refs: &[String]) -> String {
    if refs.len() <= REFS_LISTED {
        return refs.join(", ");
    }
    format!("{}, … {}", refs[..5].join(", "), refs[refs.len() - 2..].join(", "))
}

fn did(what: &str) -> &'static str {
    match what {
        "check" => "checked",
        "uncheck" => "unchecked",
        "type" => "typed into",
        "choose" => "chose an option in",
        "press" => "pressed",
        "pointer" => "made pointer gestures",
        _ => "clicked",
    }
}

/// The batch's result for the model: what ran, grouped by what it did, and why the rest didn't.
pub(in crate::browser) fn batch_summary(steps: &[Value], results: &[StepResult], url: &str, ended: Option<&str>) -> String {
    let what = |i: usize| steps[i]["do"].as_str().unwrap_or("click");
    // Groups in order of first appearance: what was done, or why it was skipped.
    let mut groups: Vec<(String, Vec<String>)> = Vec::new();
    let mut add = |key: String, r: String| match groups.iter_mut().find(|(k, _)| *k == key) {
        Some((_, refs)) => refs.push(r),
        None => groups.push((key, vec![r])),
    };
    for (i, r) in results.iter().enumerate() {
        match r {
            StepResult::Ran => add(format!("did:{}", did(what(i))), ref_label(&steps[i])),
            StepResult::Skipped(why) => add(format!("skip:{why}"), ref_label(&steps[i])),
            _ => {}
        }
    }
    let handled = results.iter().filter(|r| matches!(r, StepResult::Ran | StepResult::Skipped(_))).count();
    let site = policy::site_name(&policy::origin_of(url));
    let mut text = format!("Ran {handled} of {} steps on {site}", steps.len());
    let parts: Vec<String> = groups
        .iter()
        .map(|(key, refs)| {
            let n = refs.len();
            let listed = refs.iter().all(|r| !r.is_empty()).then(|| format!(" ({})", short_refs(refs))).unwrap_or_default();
            match key.split_once(':') {
                Some(("did", "pressed")) => format!("pressed {n}"),
                Some(("did", "made pointer gestures")) => format!("made {n} pointer {}{listed}", if n == 1 { "gesture" } else { "gestures" }),
                Some(("did", verb)) => format!("{verb} {n}{listed}"),
                Some((_, why)) => format!("{n} {} {why}{listed}", if n == 1 { "was" } else { "were" }),
                None => String::new(),
            }
        })
        .collect();
    if parts.is_empty() {
        text.push('.');
    } else {
        text.push_str(&format!(": {}.", parts.join("; ")));
    }
    let failed: Vec<(usize, &String)> = results.iter().enumerate().filter_map(|(i, r)| if let StepResult::Failed(m) = r { Some((i, m)) } else { None }).collect();
    for &(i, m) in failed.iter().take(FAILURES_NAMED) {
        let r = ref_label(&steps[i]);
        let r = if r.is_empty() { String::new() } else { format!(" ({r})") };
        text.push_str(&format!(" Step {}{r} failed: {}", i + 1, m.trim_end()));
        if !m.trim_end().ends_with(['.', '!', '?']) {
            text.push('.');
        }
    }
    if failed.len() > FAILURES_NAMED {
        text.push_str(&format!(" {} more failed.", failed.len() - FAILURES_NAMED));
    }
    for (i, _) in results.iter().enumerate().filter(|(_, r)| **r == StepResult::Unknown) {
        text.push_str(&format!(" Step {} was dispatched and its effect is unknown.", i + 1));
    }
    let first = results.iter().position(|r| *r == StepResult::NotRun);
    let last = results.iter().rposition(|r| *r == StepResult::NotRun);
    if let (Some(a), Some(b)) = (first, last) {
        let span = if a == b { format!("step {} didn't run.", a + 1) } else { format!("steps {}–{} didn't run.", a + 1, b + 1) };
        match ended {
            Some(why) if !why.is_empty() => text.push_str(&format!(" {why}; {span}")),
            _ => {
                let mut c = span.chars();
                let span: String = c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default();
                text.push_str(&format!(" {span}"));
            }
        }
    } else if let Some(why) = ended.filter(|w| !w.is_empty()) {
        text.push_str(&format!(" {why}."));
    }
    text
}

/// What a batch's steps have in common, for its row: ("Ticking 24 checkboxes", "Ticked 24
/// checkboxes"). `place` is the tab, as the other rows name it ("“Inbox”").
pub(in crate::browser) fn batch_phrases(steps: &[Value], place: &str) -> (String, String) {
    let n = steps.len();
    let all = |w: &[&str]| steps.iter().all(|s| w.contains(&s["do"].as_str().unwrap_or_default()));
    let boxes = if n == 1 { "checkbox" } else { "checkboxes" };
    if all(&["check"]) {
        (format!("Ticking {n} {boxes}"), format!("Ticked {n} {boxes}"))
    } else if all(&["uncheck"]) {
        (format!("Unticking {n} {boxes}"), format!("Unticked {n} {boxes}"))
    } else if all(&["type", "choose"]) {
        let f = if n == 1 { "field" } else { "fields" };
        (format!("Filling {n} {f} in {place}"), format!("Filled {n} {f} in {place}"))
    } else if all(&["click"]) {
        let c = if n == 1 { "click" } else { "clicks" };
        (format!("Making {n} {c} in {place}"), format!("Made {n} {c} in {place}"))
    } else {
        let a = if n == 1 { "action" } else { "actions" };
        (format!("Doing {n} {a} in {place}"), format!("Did {n} {a} in {place}"))
    }
}

/// The row's text and detail once the batch is over: "Ticked 22 of 24 checkboxes" and
/// "2 skipped: already checked", or "Stopped at 9: …".
pub(in crate::browser) fn batch_done(steps: &[Value], results: &[StepResult], place: &str) -> (String, String) {
    let (_, done) = batch_phrases(steps, place);
    let n = steps.len();
    let ran = results.iter().filter(|r| **r == StepResult::Ran).count();
    let text = if ran == n {
        done
    } else {
        // "Ticked 24 checkboxes" → "Ticked 22 of 24 checkboxes".
        done.replacen(&format!(" {n} "), &format!(" {ran} of {n} "), 1)
    };
    let failed: Vec<(usize, &String)> = results.iter().enumerate().filter_map(|(i, r)| if let StepResult::Failed(m) = r { Some((i, m)) } else { None }).collect();
    let skipped: Vec<&String> = results.iter().filter_map(|r| if let StepResult::Skipped(w) = r { Some(w) } else { None }).collect();
    let stopped = results.iter().any(|r| *r == StepResult::NotRun);
    let detail = match (failed.first(), skipped.first()) {
        (Some(&(i, m)), _) if stopped => format!("Stopped at {}: {}", i + 1, m.trim_end_matches('.')),
        (Some(&(_, m)), _) => format!("{} failed: {}", failed.len(), m.trim_end_matches('.')),
        (None, Some(why)) if skipped.iter().all(|w| w == why) => format!("{} skipped: {why}", skipped.len()),
        (None, Some(_)) => format!("{} skipped", skipped.len()),
        (None, None) if stopped => {
            let first = results.iter().position(|r| *r == StepResult::NotRun).unwrap_or(0);
            format!("Stopped before step {}", first + 1)
        }
        (None, None) => String::new(),
    };
    (text, detail)
}

impl Browser {
    fn batch_set(&mut self, b: Batch) {
        if let Some(op) = self.agent.t.op.as_mut() {
            op.act = Act::Batch(Box::new(b));
        }
    }

    fn batch_sleep(&mut self, b: Batch, d: Duration) -> bool {
        self.batch_set(b);
        if let Some(op) = self.agent.t.op.as_mut() {
            op.stage = Stage::Sleep(Instant::now() + d);
        }
        true
    }

    /// Move a batch along: look at every target, settle after a step, run the next step, or end.
    pub(super) fn batch_go(&mut self, mut b: Batch) -> bool {
        let Some(op) = &self.agent.t.op else { return false };
        let (tab, row) = (op.tab, op.row);
        if b.targets.is_empty() {
            let steps: Vec<Value> = b.steps.iter().map(|s| match s["do"].as_str() {
                Some("press") => json!({}),
                Some("pointer") => s.clone(),
                _ => ref_args(&s["ref"]),
            }).collect();
            self.batch_set(b);
            return self.op_script("locateMany", json!({ "steps": steps, "watch": true }), Stage::Locate);
        }
        if b.settling.is_some() {
            let mut args = ref_args(&b.steps[b.next - 1]["ref"]);
            args["token"] = json!(b.token);
            self.batch_set(b);
            return self.op_script("settled", args, Stage::Run);
        }
        if let Some(op) = &mut self.agent.t.op {
            op.effect_dispatched = false;
        }
        let url = self.tab(tab).map(|t| t.url.clone()).unwrap_or_default();
        if b.ended.is_none() && url != b.url {
            b.ended = Some(format!("The page changed after step {}", b.next));
        }
        if b.next >= b.steps.len() || b.stopped() {
            return self.batch_finish(b, true);
        }
        self.agent.set_row_detail(row, format!("{} of {}", b.next + 1, b.steps.len()));
        self.ui_dirty = true;
        let mut step = b.steps[b.next].clone();
        step["token"] = json!(b.token);
        if step["do"] == "pointer" {
            step["dispatch"] = b.targets[b.next]["dispatch"].clone();
        }
        self.batch_set(b);
        match step["do"].as_str() {
            Some("press") => self.op_script("focusEditable", json!({ "dispatch": true }), Stage::Locate),
            Some("pointer") => self.op_eval(&self.live_page_call("pointerLocate", &step), Stage::Locate),
            _ => {
                let mut args = ref_args(&step["ref"]);
                args["dispatch"] = json!(tool_of(step["do"].as_str().unwrap_or_default()));
                self.op_script("locate", args, Stage::Locate)
            }
        }
    }

    /// A page answer for a batch, by stage.
    pub(super) fn batch_result(&mut self, stage: Stage, b: Batch, v: Value) -> bool {
        match stage {
            Stage::Locate if b.targets.is_empty() => self.batch_located(b, v),
            Stage::Locate => self.batch_touch(b, v),
            Stage::VerifyTouch { name, input, loc, step } => {
                if !super::touch_verified_result(step, &v) {
                    if self.agent.t.op.as_ref().is_some_and(|op| op.effect_dispatched) {
                        return self.op_lost(&page_error(&v));
                    }
                    self.batch_touched(b, &json!({ "ok": false, "error": page_error(&v) }))
                } else if matches!(step, super::TouchStep::BeforeHover | super::TouchStep::Dispatch)
                    && matches!(name.as_str(), "check" | "uncheck") && v["checked"] == json!(name == "check")
                {
                    self.batch_touched(b, &json!({ "ok": true, "skipped": true }))
                } else {
                    self.touch_verified(&name, &input, loc, step)
                }
            }
            Stage::Touch(_) => self.batch_touched(b, &v),
            Stage::Run => self.batch_settled(b, v),
            stage => {
                if let Some(op) = self.agent.t.op.as_mut() {
                    op.stage = stage;
                }
                true
            }
        }
    }

    /// Every target described: pass the safety rules once for the whole batch.
    fn batch_located(&mut self, mut b: Batch, v: Value) -> bool {
        if v["ok"] != true {
            return self.op_fail(&page_error(&v));
        }
        let Some(op) = &self.agent.t.op else { return false };
        let tab = op.tab;
        let url = self.tab(tab).map(|t| t.url.clone()).unwrap_or_default();
        let origin = policy::origin_of(&url);
        let targets = v["targets"].as_array().cloned().unwrap_or_default();
        if targets.len() != b.steps.len() {
            return self.op_fail("The page couldn't look at the steps' targets.");
        }
        let mut checks = Vec::new();
        let mut check_steps = Vec::new();
        for (i, (step, t)) in b.steps.iter().zip(&targets).enumerate() {
            if t["ok"] != true {
                if b.keep_going {
                    continue;
                }
                let r = ref_label(step);
                return self.op_fail(&format!("Nothing ran: step {} ({r}): {}", i + 1, page_error(t)));
            }
            if step["do"] == "pointer" {
                for check in pointer_checks(step, t) {
                    checks.push(check);
                    check_steps.push(i);
                }
            } else {
                let (verb, target) = page_target(tool_of(step["do"].as_str().unwrap_or_default()), step, t);
                checks.push((verb, target, t["row"].as_str().unwrap_or_default().to_string()));
                check_steps.push(i);
            }
        }
        // Text read on another site is typed with type_text, which asks first (11).
        if let Some((step, from)) = cross_site_step(&origin, &b.steps, &self.agent.t.watch.reads) {
            return self.op_fail(&format!(
                "Nothing ran: step {} types text the agent read on {}. Type that with type_text instead, which asks the user first.",
                step + 1,
                policy::site_name(&from)
            ));
        }
        let signin = self.agent.is_signin_tab(tab);
        match policy::check_batch(&origin, &checks, &self.agent.grants, signin, b.approved.as_ref()) {
            BatchDecision::Run => {
                b.targets = targets;
                b.token = v["token"].as_str().unwrap_or_default().to_string();
                b.origin = origin;
                b.url = url;
                self.batch_go(b)
            }
            BatchDecision::Deny { step, why } => {
                let step = check_steps.get(step).copied().unwrap_or(0);
                let r = b.steps.get(step).map(ref_label).filter(|r| !r.is_empty()).map(|r| format!(" ({r})")).unwrap_or_default();
                self.op_fail(&format!("Nothing ran: step {}{r} isn't allowed. {why}", step + 1))
            }
            BatchDecision::Ask(a) => {
                let op = self.agent.t.op.take().expect("checked above");
                self.agent_ask(op.call, op.row, a, Some(tab))
            }
        }
    }

    /// The step's target, located again (and scrolled to): check it, then act.
    fn batch_touch(&mut self, mut b: Batch, loc: Value) -> bool {
        let i = b.next;
        let step = b.steps[i].clone();
        let what = step["do"].as_str().unwrap_or_default().to_string();
        if loc["ok"] != true {
            b.record(StepResult::Failed(page_error(&loc)));
            return self.batch_go(b);
        }
        let Some(op) = &self.agent.t.op else { return false };
        let tab = op.tab;
        let url = self.tab(tab).map(|t| t.url.clone()).unwrap_or_default();
        if what == "pointer" {
            let origin = policy::origin_of(&url);
            let checks = pointer_checks(&step, &loc);
            match policy::check_batch(&origin, &checks, &self.agent.grants, self.agent.is_signin_tab(tab), b.approved.as_ref()) {
                BatchDecision::Run if origin == b.origin => {
                    self.batch_set(b);
                    return self.begin_pointer(&step, loc);
                }
                BatchDecision::Run => b.record(StepResult::Failed("The tab went to another site.".into())),
                BatchDecision::Deny { why, .. } => b.record(StepResult::Failed(why)),
                BatchDecision::Ask(_) => b.record(StepResult::Failed("The pointer target changed and needs approval.".into())),
            }
            return self.batch_go(b);
        }
        let (verb, target) = page_target(tool_of(&what), &step, &loc);
        let row = b.targets[i]["row"].as_str().unwrap_or_default().to_string();
        let item = policy::batch_item(&verb, &target, &row);
        let refused = match policy::check_page(&policy::origin_of(&url), &verb, &target, &self.agent.grants, self.agent.is_signin_tab(tab)) {
            Decision::Run => None,
            Decision::Ask(Approval::Sensitive { .. }) if b.approved.as_ref().is_some_and(|a| policy::covers(a, &item)) => None,
            Decision::Ask(Approval::Sensitive { .. }) => Some(format!("It's now {}, which the user didn't allow in this batch; it didn't run.", item)),
            Decision::Ask(_) => Some("The site isn't allowed any more.".to_string()),
            Decision::Deny(m) => {
                b.ended.get_or_insert_with(|| format!("Step {} isn't allowed", i + 1));
                Some(m)
            }
        };
        if let Some(why) = refused {
            b.record(StepResult::Failed(why));
            return self.batch_go(b);
        }
        let clicks = matches!(what.as_str(), "click" | "check" | "uncheck");
        if let (true, Some(over)) = (clicks, loc["obscured"].as_str()) {
            b.record(StepResult::Failed(format!("Something covers it (“{}”). Close or scroll past that first.", policy::short(over, 60))));
            return self.batch_go(b);
        }
        if what == "check" || what == "uncheck" {
            let want = what == "check";
            match &loc["checked"] {
                Value::Bool(c) if *c == want => {
                    b.record(StepResult::Skipped(format!("already {}", if want { "checked" } else { "unchecked" })));
                    return self.batch_go(b);
                }
                Value::Bool(_) | Value::String(_) => {}
                _ => {
                    b.record(StepResult::Failed("That isn't a checkbox, switch or radio button.".into()));
                    return self.batch_go(b);
                }
            }
        }
        self.batch_set(b);
        self.touch_run(tool_of(&what), &step, loc)
    }

    /// The step's action happened: record it, then let the page settle.
    fn batch_touched(&mut self, mut b: Batch, v: &Value) -> bool {
        if v["ok"] == false {
            b.record(StepResult::Failed(page_error(v)));
            return self.batch_go(b);
        }
        let step = &b.steps[b.next];
        let what = step["do"].as_str().unwrap_or_default();
        let box_state = matches!(what, "check" | "uncheck").then_some(what == "check");
        if v["skipped"] == true {
            b.record(StepResult::Skipped(format!("already {}", if what == "check" { "checked" } else { "unchecked" })));
            return self.batch_go(b);
        }
        if let Some(want) = box_state {
            let mut it = ref_args(&step["ref"]);
            it["checked"] = json!(!want);
            b.undo.push(it);
        }
        // A DevTools click doesn't say whether the box changed: `settled` checks it. The page
        // script's setChecked already did.
        let verify = box_state.filter(|_| v.get("checked").is_none());
        b.record(StepResult::Ran);
        b.settling = Some((Instant::now(), verify));
        self.batch_sleep(b, STEP_SETTLE)
    }

    pub(super) fn batch_pointer_finished(&mut self, mut b: Batch) -> bool {
        let drag = b.steps[b.next]["path"].as_array().is_some_and(|p| !p.is_empty());
        if drag && b.steps.get(b.next + 1).is_none_or(|next| next["do"] == "pointer") {
            b.record(StepResult::Ran);
            return self.batch_go(b);
        }
        self.batch_touched(b, &Value::Null)
    }

    pub(super) fn batch_pointer_failed(&mut self, mut b: Batch, why: &str) -> bool {
        b.record(StepResult::Failed(why.to_string()));
        b.ended = Some("The pointer sequence was interrupted".into());
        self.batch_finish(b, false)
    }

    /// The page after a step: quiet yet (or waited long enough)? Did the box change? Same page?
    fn batch_settled(&mut self, mut b: Batch, v: Value) -> bool {
        let Some((since, verify)) = b.settling else { return self.batch_go(b) };
        let Some(op) = &self.agent.t.op else { return false };
        let url = self.tab(op.tab).map(|t| t.url.clone()).unwrap_or_default();
        let step_no = b.next;
        if v["fresh"] == true || v["ok"] != true || (url != b.url && !url.is_empty()) {
            b.settling = None;
            b.ended.get_or_insert_with(|| format!("The page changed after step {step_no}"));
            return self.batch_go(b);
        }
        if v["quiet"] != true && since.elapsed() < STEP_SETTLE_MAX {
            return self.batch_sleep(b, STEP_POLL);
        }
        if let (Some(want), Some(now)) = (verify, v["checked"].as_bool()) {
            if now != want {
                b.results[step_no - 1] = StepResult::Failed("It didn't change: the page ignored the click.".into());
                b.undo.pop();
            }
        }
        b.settling = None;
        self.batch_go(b)
    }

    /// All steps done (or the batch stopped): the summary, and what changed on the page.
    fn batch_finish(&mut self, mut b: Batch, ask_page: bool) -> bool {
        let Some(op) = &self.agent.t.op else { return false };
        let tab = op.tab;
        b.results.resize(b.steps.len(), StepResult::NotRun);
        let summary = batch_summary(&b.steps, &b.results, &b.url, b.ended.as_deref());
        let place = super::tab_place(self, Some(tab));
        let (text, detail) = batch_done(&b.steps, &b.results, &place);
        if !b.results.iter().any(|r| matches!(r, StepResult::Ran | StepResult::Skipped(_))) {
            return self.op_fail(&summary);
        }
        let checks_only = b.steps.iter().all(|s| s["do"] == "check" || s["do"] == "uncheck");
        let undo = (checks_only && !b.undo.is_empty()).then(|| Undo::Checks(tab, std::mem::take(&mut b.undo)));
        if let Some(op) = self.agent.t.op.as_mut() {
            op.text = Some(text);
            op.undo = undo;
        }
        let (token, url) = (b.token.clone(), b.url.clone());
        self.batch_set(b);
        if ask_page {
            self.ask_changes(&token, summary, url, detail)
        } else {
            let text = self.changes_text(tab, &summary, &url, &Value::Null);
            self.op_done(crate::agent::types::ToolOutput::Text(text), Some(detail))
        }
    }

    /// The page stopped answering mid-batch: say what ran.
    pub(super) fn batch_timeout(&mut self, mut b: Batch) -> bool {
        if let Some(op) = &self.agent.t.op {
            self.release_pointer(op);
        }
        b.settling = None;
        b.ended.get_or_insert_with(|| format!("The page stopped answering at step {}", b.next + 1));
        self.batch_finish(b, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_batch_never_types_text_read_on_another_site() {
        let letter = "Your verification code is 482913. It expires in ten minutes; don't share it with anyone.";
        let mut reads = crate::agent::reads::Reads::default();
        reads.record("https://mail.example", letter);
        let steps = vec![json!({ "do": "check", "ref": "e1" }), json!({ "do": "type", "ref": "e2", "text": letter })];
        assert_eq!(cross_site_step("https://form.example", &steps, &reads), Some((1, "https://mail.example".into())));
        // On the site it was read on, or text that wasn't read anywhere: runs as before.
        assert_eq!(cross_site_step("https://mail.example", &steps, &reads), None);
        let own = vec![json!({ "do": "type", "ref": "e2", "text": "Weekly digest" })];
        assert_eq!(cross_site_step("https://form.example", &own, &reads), None);
        // Once the user allowed that text there (from a type_text question), a batch may type it.
        reads.allow("https://form.example", letter);
        assert_eq!(cross_site_step("https://form.example", &steps, &reads), None);
    }

    #[test]
    fn a_batch_counts_against_the_step_limit_by_its_size() {
        use crate::agent::budget::weight as step_weight;
        let steps = |n: usize| json!({ "steps": (0..n).map(|i| json!({ "do": "check", "ref": format!("e{i}") })).collect::<Vec<_>>() });
        assert_eq!(step_weight("act", &steps(24)), 3);
        assert_eq!(step_weight("act", &steps(9)), 1);
        assert_eq!(step_weight("act", &steps(50)), 6);
        assert_eq!(step_weight("click", &json!({ "ref": "e1" })), 1);
        assert_eq!(step_weight("act", &json!(null)), 1);
    }

    #[test]
    fn long_ref_lists_are_shortened() {
        let refs: Vec<String> = (1..=24).map(|i| format!("e{i}")).collect();
        assert_eq!(short_refs(&refs), "e1, e2, e3, e4, e5, … e23, e24");
        assert_eq!(short_refs(&refs[..10]), "e1, e2, e3, e4, e5, e6, e7, e8, e9, e10");
        assert_eq!(short_refs(&[]), "");
    }

    fn step(d: &str, r: &str) -> Value {
        json!({ "do": d, "ref": r })
    }

    #[test]
    fn batch_results_say_what_ran_and_why_the_rest_didnt() {
        use StepResult::*;
        let steps: Vec<Value> = (0..24).map(|i| step("check", &format!("e{}", 101 + i * 10))).collect();
        let mut results = vec![Ran; 24];
        results[3] = Skipped("already checked".into());
        results[7] = Skipped("already checked".into());
        let t = batch_summary(&steps, &results, "https://mail.google.com", None);
        assert_eq!(t, "Ran 24 of 24 steps on mail.google.com: checked 22 (e101, e111, e121, e141, e151, … e321, e331); 2 were already checked (e131, e171).");
        // Stopped by a failure: the rest didn't run.
        let mut results = vec![Ran; 8];
        results.push(Failed("Something covers it (“Cookies”).".into()));
        results.extend(vec![NotRun; 15]);
        let t = batch_summary(&steps, &results, "https://mail.google.com", None);
        assert!(t.starts_with("Ran 8 of 24 steps on mail.google.com: checked 8"), "{t}");
        assert!(t.contains("Step 9 (e181) failed: Something covers it (“Cookies”).") && t.contains("Steps 10–24 didn't run."), "{t}");
        // Stopped by the user, or by the page going somewhere else.
        let mut results = vec![Ran; 2];
        results.extend(vec![NotRun; 22]);
        assert!(batch_summary(&steps, &results, "https://a.com", Some("The page changed after step 2")).contains("The page changed after step 2; steps 3–24 didn't run."));
        let mixed = vec![step("click", "e1"), json!({ "do": "type", "ref": "e2", "text": "hi" }), json!({ "do": "press", "key": "Enter" })];
        let t = batch_summary(&mixed, &[Ran, Ran, Ran], "https://a.com", None);
        assert_eq!(t, "Ran 3 of 3 steps on a.com: clicked 1 (e1); typed into 1 (e2); pressed 1.");
        assert!(batch_summary(&mixed[..1], &[NotRun], "https://a.com", None).contains("Step 1 didn't run."));
        // A row's control is named by the row.
        let ctl = vec![json!({ "do": "click", "ref": { "ref": "e100", "control": "Archive" } })];
        assert!(batch_summary(&ctl, &[Ran], "https://a.com", None).contains("clicked 1 (“Archive” in e100)"));
        // Many failures (keep_going): three named.
        let fails = vec![Failed("Gone.".into()); 5];
        let t = batch_summary(&steps[..5], &fails, "https://a.com", None);
        assert!(t.starts_with("Ran 0 of 5 steps on a.com.") && t.contains("Step 3 (e121) failed: Gone.") && t.ends_with(" 2 more failed."), "{t}");
    }

    #[test]
    fn batch_rows_read_as_one_step() {
        use StepResult::*;
        let checks: Vec<Value> = (0..24).map(|i| step("check", &format!("e{i}"))).collect();
        assert_eq!(batch_phrases(&checks, "“Inbox”"), ("Ticking 24 checkboxes".to_string(), "Ticked 24 checkboxes".to_string()));
        let mut r = vec![Ran; 24];
        r[0] = Skipped("already checked".into());
        r[1] = Skipped("already checked".into());
        assert_eq!(batch_done(&checks, &r, "“Inbox”"), ("Ticked 22 of 24 checkboxes".to_string(), "2 skipped: already checked".to_string()));
        let mut r = vec![Ran; 8];
        r.push(Failed("“Archive” is covered by a dialog".into()));
        r.extend(vec![NotRun; 15]);
        assert_eq!(batch_done(&checks, &r, "“Inbox”").1, "Stopped at 9: “Archive” is covered by a dialog");
        assert_eq!(batch_done(&checks, &vec![Ran; 24], "“Inbox”"), ("Ticked 24 checkboxes".to_string(), String::new()));
        let unchecks: Vec<Value> = (0..3).map(|i| step("uncheck", &format!("e{i}"))).collect();
        assert_eq!(batch_phrases(&unchecks, "“Inbox”").0, "Unticking 3 checkboxes");
        let form = vec![json!({ "do": "type", "ref": "e1", "text": "a" }), json!({ "do": "choose", "ref": "e2", "value": "b" })];
        assert_eq!(batch_phrases(&form, "“Checkout”"), ("Filling 2 fields in “Checkout”".to_string(), "Filled 2 fields in “Checkout”".to_string()));
        let mixed = vec![step("click", "e1"), step("check", "e2")];
        assert_eq!(batch_phrases(&mixed, "“Inbox”").1, "Did 2 actions in “Inbox”");
        assert_eq!(batch_done(&mixed, &[Ran, NotRun], "“Inbox”"), ("Did 1 of 2 actions in “Inbox”".to_string(), "Stopped before step 2".to_string()));
        assert_eq!(batch_phrases(&[step("check", "e1")], "“Inbox”").0, "Ticking 1 checkbox");
    }

    #[test]
    fn a_cut_short_batch_marks_the_rest() {
        let mut b = Batch::new(&json!({ "steps": [step("check", "e1"), step("check", "e2"), step("check", "e3")] }), None);
        b.url = "https://mail.google.com/mail/u/0/".into();
        b.record(StepResult::Ran);
        let interrupted = b.clone().cut_short("Stopped by the user".into(), true);
        assert!(interrupted.contains("Step 2 was dispatched and its effect is unknown."));
        assert!(interrupted.contains("step 3 didn't run."));
        assert_eq!(b.cut_short("Stopped by the user after step 1".into(), false), "Ran 1 of 3 steps on mail.google.com: checked 1 (e1). Stopped by the user after step 1; steps 2–3 didn't run.");
        let b = Batch::new(&json!({ "steps": [step("check", "e1")], "keep_going": true }), None);
        assert!(b.keep_going && !b.stopped());
    }

    #[test]
    fn step_refs_go_to_the_page_as_ref_and_control() {
        assert_eq!(ref_args(&json!("e1")), json!({ "ref": "e1" }));
        assert_eq!(ref_args(&json!({ "ref": "e100", "control": "Archive" })), json!({ "ref": "e100", "control": "Archive" }));
        assert_eq!(tool_of("choose"), "select_option");
    }
}
