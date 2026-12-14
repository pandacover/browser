//! Sub-agents (spec 09) in the browser: `run_in_parallel` starts a worker task per item (each a
//! background `Task` with `parent` set, started with `Browser::start_task`), and the parent's
//! call finishes once every item has a result.
//!
//! - The parent keeps the `Fanout` (`Task::fanout`) while its phase stays Acting; `next_call`
//!   waits on it. `pump_fanout` starts workers (at most `max_parallel` at once), notices a
//!   time-out, and finishes the call with every result once the last one is in. It runs from the
//!   agent timer and whenever a worker ends (the worker kicks its parent).
//! - A worker gets its own prompt and tools (`agent::fanout::Role::Worker`), reads with what its
//!   parent has seen, and ends with `finish` (or its last answer). Its tabs close when it ends.
//!   Its chat isn't saved, and it never notifies or picks up memory on its own.
//! - Its questions show in the parent's conversation, labelled with its item. A site allowed for
//!   one worker lets the others waiting on that site go on; "Allow for all N in this batch" does
//!   the same for a sensitive target (never paying or buying).
//! - Stop on the parent stops every worker and finishes the call with the results so far.

use std::time::Instant;

use serde_json::{Value, json};

use super::{
    AgentUi, Answer, Ask, Start, Task, TaskId,
    tasks::End,
};
use crate::{
    agent::{
        fanout::{self, Fanout, Role},
        policy::{self, Approval, Decision},
        research,
        types::{ToolCall, ToolOutput},
    },
    browser::{
        Browser, TIMER_AGENT, TabId,
        tools::{Done, Outcome, TICK_MS},
    },
};

impl AgentUi {
    /// The workers task `parent` started, in the order they started.
    pub(in crate::browser) fn workers_of(&self, parent: TaskId) -> Vec<TaskId> {
        let mut ids: Vec<TaskId> = self.tasks_iter().filter(|t| t.parent == Some(parent)).map(|t| t.id).collect();
        ids.sort_unstable();
        ids
    }

    /// The current task's worker whose question has this id.
    pub(in crate::browser) fn child_asking(&self, row: u64) -> Option<TaskId> {
        let me = self.t.id;
        self.tasks_iter().find(|t| t.parent == Some(me) && t.ask.as_ref().is_some_and(|a| a.row == row)).map(|t| t.id)
    }

    /// The question a worker of `parent` is waiting on (the one that asked first), shown in the
    /// parent's conversation.
    pub(in crate::browser) fn worker_ask(&self, parent: TaskId) -> Option<(TaskId, &Ask)> {
        self.tasks_iter().filter(|t| t.parent == Some(parent)).filter_map(|t| t.ask.as_ref().map(|a| (t.id, a))).min_by_key(|(id, _)| *id)
    }

    /// The question the panel shows for the current task: its own, or a worker's.
    pub(in crate::browser) fn shown_ask(&self) -> Option<&Ask> {
        self.t.ask.as_ref().or_else(|| self.worker_ask(self.t.id).map(|(_, a)| a))
    }

    /// A task's state for the task list: a parent whose worker asks needs the user.
    pub(in crate::browser) fn list_state(&self, t: &super::Task) -> &'static str {
        if t.busy() && self.tasks_iter().any(|w| w.parent == Some(t.id) && w.ask.is_some()) { "needs" } else { t.state() }
    }

    /// The current worker's siblings waiting on the same question as `key` (a site, or a
    /// sensitive target on a site): (task, question id).
    pub(in crate::browser) fn siblings_asking(&self, key: &Approval) -> Vec<(TaskId, u64)> {
        let (me, Some(parent)) = (self.t.id, self.t.parent) else { return Vec::new() };
        self.tasks_iter()
            .filter(|t| t.parent == Some(parent) && t.id != me)
            .filter_map(|t| t.ask.as_ref().filter(|a| a.approval == *key).map(|a| (t.id, a.row)))
            .collect()
    }

    /// The current worker's question was answered: what that means for its batch. "Only this
    /// task" goes to the parent and every worker; "Allow for all" is kept on the fan-out. Returns
    /// which of its siblings' questions the answer settles, and how to answer them.
    pub(in crate::browser) fn fan_answer(&mut self, answer: Answer) -> Option<(Approval, Answer)> {
        let parent = self.t.parent?;
        let approval = self.t.ask.as_ref()?.approval.clone();
        match (&approval, answer) {
            (Approval::Site { origin }, Answer::Task) => {
                let mut all = self.workers_of(parent);
                all.push(parent);
                self.share_task_site(&all, origin);
                Some((approval, Answer::Once))
            }
            (Approval::Site { .. }, Answer::Always) => Some((approval, Answer::Once)),
            (Approval::Site { .. }, Answer::Never) => Some((approval, Answer::Never)),
            (Approval::Sensitive { origin, what }, Answer::Batch) if fanout::batchable(self.t.sensitive.as_deref()) => {
                let f = self.task_mut(parent).and_then(|p| p.fanout.as_mut())?;
                f.batch_allow.insert((origin.clone(), what.clone()));
                Some((approval, Answer::Once))
            }
            _ => None,
        }
    }

    /// "Allow for all N in this batch" on worker `id`'s question: N, when it's offered.
    pub(in crate::browser) fn batch_offer(&self, id: TaskId) -> Option<usize> {
        let t = self.task(id)?;
        let f = self.task(t.parent?)?.fanout.as_ref()?;
        let sensitive = matches!(t.ask.as_ref()?.approval, Approval::Sensitive { .. });
        (sensitive && fanout::batchable(t.sensitive.as_deref()) && f.left() > 1).then_some(f.items.len())
    }

    /// The step row's list: `{done, working, total, items: [{title, state, summary, task}]}`.
    pub(in crate::browser) fn fanout_json(&self, f: &Fanout) -> Value {
        let (done, working, total) = f.progress();
        let items: Vec<Value> = f
            .items
            .iter()
            .map(|s| {
                let first = s.same_as.map_or(s, |j| &f.items[j]);
                let (state, summary) = match &first.result {
                    Some(Ok(r)) => ("done", result_line(r)),
                    Some(Err(e)) => {
                        let state = match first.worker.and_then(|id| self.task(id)).map(|t| t.end) {
                            Some(End::Partial) => "partial",
                            Some(End::Stopped) => "stopped",
                            _ => "fail",
                        };
                        (state, policy::short(e, 120))
                    }
                    None => match first.worker.and_then(|w| self.task(w)) {
                        Some(w) if w.ask.is_some() => ("needs", "Needs your OK".to_string()),
                        Some(w) => ("run", capitalized(&w.current_step()).unwrap_or_else(|| "Working".into())),
                        None if first.worker.is_some() => ("run", "Working".to_string()),
                        None => ("queued", "Waiting".to_string()),
                    },
                };
                json!({ "title": s.item.title, "state": state, "summary": summary, "task": first.worker })
            })
            .collect();
        json!({ "done": done, "working": working, "total": total, "items": items })
    }
}

impl AgentUi {
    /// Which tools the current task is offered: a worker's are its parent's fan-out's.
    pub(in crate::browser) fn role(&self) -> Role {
        match self.t.parent {
            Some(p) => match self.task(p).and_then(|p| p.fanout.as_ref()) {
                // A research reader (20).
                Some(f) if f.readers => Role::Reader,
                f => Role::Worker { may_act: f.is_some_and(|f| f.may_act) },
            },
            // A research task (20): its chat says so, so a continued one keeps its tools.
            None if self.t.chat.research.is_some() => Role::Research,
            None => Role::Main,
        }
    }

    /// A worker's sensitive target the user allowed for its whole batch: the question it would
    /// ask, as already answered.
    pub(in crate::browser) fn batch_allowed(&self, page: &Decision, sensitive: Option<&str>) -> Option<Approval> {
        let Decision::Ask(a @ Approval::Sensitive { origin, what }) = page else { return None };
        let f = self.task(self.t.parent?)?.fanout.as_ref()?;
        f.allows(origin, what, sensitive).then(|| a.clone())
    }
}

/// How a worker that ended without `finish` did: stopped, its last error, or its last answer.
fn worker_outcome(t: &Task) -> Result<String, String> {
    match t.end {
        End::Completed => fanout::outcome(false, None, t.answer()),
        _ => {
            let mut reason = if t.end_reason.is_empty() { t.end.label().into() } else { t.end_reason.clone() };
            if t.unknown_effects > 0 {
                reason.push_str(" Some effects are unknown. Verify before repeating any writes.");
            }
            Err(reason)
        }
    }
}

impl Browser {
    /// `start_call` for the fan-out's two tools, and a worker's limits. None: not a call it
    /// handles. Some(going), as `start_call` returns.
    pub(in crate::browser) fn start_fanout_call(&mut self, call: &ToolCall, row: u64, input: &Value) -> Option<bool> {
        match (self.agent.role(), call.name.as_str()) {
            (Role::Worker { .. } | Role::Reader, "finish") => {
                let result = fanout::finish_result(input);
                let (end, reason) = match &result {
                    Ok(_) => (End::Completed, String::new()),
                    Err(why) => (End::Failed, why.clone()),
                };
                if self.agent.t.unknown_effects == 0 {
                    self.worker_result(result);
                }
                let outcome = if end == End::Completed {
                    Outcome::Ok(Done { output: ToolOutput::Text("Reported.".into()), text: None, detail: String::new(), undo: None })
                } else {
                    Outcome::Failed(reason.clone())
                };
                self.finish_call(&call.id, row, outcome);
                self.agent.t.queue.clear();
                self.agent.t.chat.close_calls("Not run: the result was already reported.");
                self.finish_run(end, &reason);
                Some(true)
            }
            (Role::Worker { may_act }, name) if !fanout::worker_may(name, may_act) => {
                self.finish_call(&call.id, row, Outcome::Failed(format!("There's no tool called {name}.")));
                Some(false)
            }
            (Role::Reader, name) if !research::reader_may(name) => {
                self.finish_call(&call.id, row, Outcome::Failed(format!("There's no tool called {name}.")));
                Some(false)
            }
            (Role::Main | Role::Research, "run_in_parallel") => {
                let req = match fanout::parse(input) {
                    Ok(r) => r,
                    Err(e) => {
                        self.finish_call(&call.id, row, Outcome::Failed(e));
                        return Some(false);
                    }
                };
                if let Some(r) = self.agent.t.chat.research.as_mut().filter(|_| self.agent.t.parent.is_none()) {
                    // A round of readers for gaps (the gate let it through).
                    r.rounds += 1;
                }
                if req.items.len() > fanout::ASK_OVER {
                    let approval = Approval::Fanout { count: req.items.len(), sites: fanout::sites(&req.items) };
                    return Some(self.agent_ask(call.clone(), row, approval, None));
                }
                Some(self.begin_fanout(call.clone(), row, req))
            }
            _ => None,
        }
    }

    /// `run_approved` for `run_in_parallel` (the user said "Run them").
    pub(in crate::browser) fn run_approved_fanout(&mut self, call: &ToolCall, row: u64) -> Option<bool> {
        if call.name != "run_in_parallel" || self.agent.t.parent.is_some() {
            return None;
        }
        match fanout::parse(call.input.as_ref().unwrap_or(&Value::Null)) {
            Ok(req) => Some(self.begin_fanout(call.clone(), row, req)),
            Err(e) => {
                self.finish_call(&call.id, row, Outcome::Failed(e));
                Some(false)
            }
        }
    }

    /// Start a fan-out on the current task. True while it's going.
    pub(in crate::browser) fn begin_fanout(&mut self, call: ToolCall, row: u64, mut req: fanout::Request) -> bool {
        // A research task's workers are its readers (20): read-only, six at once, reporting claims.
        let readers = self.agent.role() == Role::Research;
        if readers {
            let rules = research::reader_instruction(&super::research::today());
            if !req.instruction.starts_with(&rules) {
                req.instruction = format!("{rules}\n\n{}", req.instruction);
            }
            req.fields = vec!["claims".into(), "unreachable".into()];
            req.may_act = false;
        }
        let parallel = if readers { research::PARALLEL } else { fanout::PARALLEL };
        let grants = &self.agent.grants;
        let mut f = Fanout::new(call, row, req, parallel, Instant::now(), |u| grants.blocked(u));
        f.readers = readers;
        self.agent.t.fanout = Some(Box::new(f));
        self.host.set_timer(TIMER_AGENT, TICK_MS);
        self.pump_fanout()
    }

    /// Move the current task's fan-out along: notice the time-out and workers that ended, start
    /// what may start, and finish the call once every item has its result. True while it's
    /// going; false once its call has its result (`next_call` carries on).
    pub(in crate::browser) fn pump_fanout(&mut self) -> bool {
        let pid = self.agent.t.id;
        let Some(mut f) = self.agent.t.fanout.take() else { return false };
        let mut stop = Vec::new();
        if f.timed_out(Instant::now()) {
            stop = f.expire();
        }
        // A worker that ended without its result reaching here (it never got going).
        for w in f.running() {
            match self.agent.task(w) {
                Some(t) if t.busy() => {}
                Some(t) => {
                    f.set_result(w, worker_outcome(t));
                }
                None => {
                    f.set_result(w, Err("Stopped".into()));
                }
            }
        }
        // Scale down new starts only. Never cancel or replay a worker that is already running.
        f.max_parallel = self.worker_limit(if f.readers { research::PARALLEL } else { fanout::PARALLEL });
        let starts: Vec<(usize, String, String)> =
            f.to_start().into_iter().map(|i| (i, f.items[i].item.title.clone(), fanout::worker_message(&f.instruction, &f.items[i].item, &f.fields))).collect();
        // Workers read the parent's fan-out (their tools) as they start.
        self.agent.t.fanout = Some(f);
        for w in stop {
            self.with_task(w, |b| b.stop_agent("Stopped."));
        }
        for (i, title, message) in starts {
            let started = self.start_worker(&title, message);
            let Some(f) = self.agent.t.fanout.as_mut() else { return false };
            match started {
                Some(id) => f.items[i].worker = Some(id),
                None => f.items[i].result = Some(Err("The agent isn't set up.".into())),
            }
        }
        let Some(f) = self.agent.t.fanout.as_ref() else { return false };
        if !f.complete() {
            let (row, detail) = (f.row, f.detail());
            self.agent.set_row_detail(row, detail);
            self.agent.dirty = true;
            return true;
        }
        let f = self.agent.t.fanout.take().expect("checked above");
        self.end_fanout(pid, *f);
        false
    }

    /// Start one worker in the background, for the current task.
    fn start_worker(&mut self, title: &str, message: String) -> Option<TaskId> {
        let parent = &self.agent.t;
        self.agent.auth(parent.chat.provider)?;
        let (pid, space, unattended) = (parent.id, parent.space, parent.unattended);
        let start = Start { sent: Some(message), parent: Some(pid), unattended, origin: parent.origin.clone(), separate: parent.separate, ..Start::new(title, None, Vec::new(), true) };
        let id = self.start_task(start)?;
        self.agent.inherit_grants(id);
        if let Some(t) = self.agent.task_mut(id) {
            t.space = space;
        }
        Some(id)
    }

    /// The fan-out is over: its call gets every result, and its row keeps the list.
    fn end_fanout(&mut self, _parent: TaskId, f: Fanout) {
        let n = f.items.len();
        let what = if n == 1 { "1 worker".to_string() } else { format!("{n} workers") };
        let done = if f.readers {
            // Research (20): the claims, checked against what each reader read.
            let (digest, line) = self.agent.research_round(&f);
            let what = if n == 1 { "1 source".to_string() } else { format!("{n} sources") };
            Done { output: ToolOutput::Text(digest), text: Some(format!("Read {what}")), detail: line, undo: None }
        } else {
            Done { output: ToolOutput::Text(f.output()), text: Some(format!("Ran {what}")), detail: f.summary(), undo: None }
        };
        let snapshot = self.agent.fanout_json(&f);
        self.agent.t.fanouts.insert(f.row, snapshot);
        self.finish_call(&f.call.id, f.row, Outcome::Ok(done));
    }

    /// The current task (a parent) stops: every worker stops, and the call gets what's in.
    pub(in crate::browser) fn stop_fanout(&mut self) {
        let pid = self.agent.t.id;
        if let Some(mut f) = self.agent.t.fanout.take() {
            let stop = f.stop();
            for w in stop {
                self.with_task(w, |b| b.stop_agent("Stopped."));
            }
            self.end_fanout(pid, *f);
        }
        // Any worker still going (a safety net: they go with their parent).
        let busy: Vec<TaskId> = self.agent.workers_of(pid).into_iter().filter(|&w| self.agent.task(w).is_some_and(Task::busy)).collect();
        for w in busy {
            self.with_task(w, |b| b.stop_agent("Stopped."));
        }
    }

    /// The current task is a worker and ended (`finish`, or `finish_run`): its parent gets its
    /// result (the first one counts) and carries on.
    pub(in crate::browser) fn worker_result(&mut self, result: Result<String, String>) {
        let (me, Some(parent)) = (self.agent.t.id, self.agent.t.parent) else { return };
        let pages = std::mem::take(&mut self.agent.t.pages);
        if let Some(f) = self.agent.task_mut(parent).and_then(|p| p.fanout.as_mut()) {
            f.set_result(me, result);
            // A reader's pages go with its result (20); a second end brings none.
            if f.readers && (!pages.is_empty() || !f.pages.contains_key(&me)) {
                f.pages.insert(me, pages);
            }
        }
        self.agent.kick.insert(parent);
    }

    /// `finish_run` for a worker: its result goes to its parent, and its tabs close.
    pub(in crate::browser) fn worker_ended(&mut self) {
        let result = worker_outcome(&self.agent.t);
        let unknown = self.agent.t.unknown_effects;
        if unknown > 0 && let Some(parent) = self.agent.t.parent.and_then(|id| self.agent.task_mut(id)) {
            parent.unknown_effects += unknown;
            parent.chat.unknown_effects = parent.unknown_effects;
            parent.chat_changed();
        }
        self.worker_result(result);
        let me = self.agent.t.id;
        let now = Instant::now();
        let mine: Vec<TabId> = self.agent.t.tabs.iter().copied().collect();
        for id in mine {
            if let Some(t) = self.tab_mut(id).filter(|t| t.owner == Some(me)) {
                t.agent_until = Some(now);
            }
        }
    }

    /// The question the panel shows for the current task: its own, or else one of its workers'
    /// (labelled with the item, and with "Allow for all N in this batch" when that's offered).
    pub(in crate::browser) fn shown_ask_json(&self) -> Option<Value> {
        if let Some(a) = &self.agent.t.ask {
            return Some(self.ask_json(a));
        }
        let (w, ask) = self.agent.worker_ask(self.agent.t.id)?;
        let mut j = self.ask_json(ask);
        j["worker"] = json!(w);
        j["item"] = json!(self.agent.task(w).map(|t| t.chat.title.clone()).unwrap_or_default());
        if let Some(n) = self.agent.batch_offer(w) {
            if let Some(b) = j["buttons"].as_array_mut() {
                b.push(json!({ "answer": "batch", "label": format!("Allow for all {n} in this batch") }));
            }
        }
        Some(j)
    }

    /// The panel's rows, with each fan-out's list on its step row.
    pub(in crate::browser) fn add_fanout_rows(&self, rows: &mut [Value]) {
        let t = &self.agent.t;
        for r in rows.iter_mut() {
            let Some(id) = r["id"].as_u64() else { continue };
            let list = match t.fanout.as_ref().filter(|f| f.row == id) {
                Some(f) => Some(self.agent.fanout_json(f)),
                None => t.fanouts.get(&id).cloned(),
            };
            if let Some(list) = list {
                r["fanout"] = list;
            }
        }
    }

    /// The current task is a worker: which task and item (the panel shows it read-only, with a
    /// way back).
    pub(in crate::browser) fn worker_json(&self) -> Value {
        let t = &self.agent.t;
        match t.parent {
            Some(p) => json!({ "parent": p, "item": t.chat.title, "parentTitle": self.agent.task(p).map(|p| p.chat.title.clone()).unwrap_or_default() }),
            None => Value::Null,
        }
    }
}

/// A result as its line shows it: "salary: $160–190k · remote: yes", or its first words.
fn result_line(r: &str) -> String {
    match serde_json::from_str::<Value>(r) {
        Ok(Value::Object(o)) => {
            // In the order the worker wrote them (`Value` sorts its keys).
            let mut o: Vec<(&String, &Value)> = o.iter().collect();
            o.sort_by_key(|(k, _)| r.find(&format!("\"{k}\"")).unwrap_or(usize::MAX));
            let parts: Vec<String> = o.iter().map(|(k, v)| format!("{k}: {}", v.as_str().map_or_else(|| v.to_string(), str::to_string))).collect();
            policy::short(&parts.join(" · "), 120)
        }
        _ => policy::short(r.lines().next().unwrap_or_default(), 120),
    }
}

fn capitalized(s: &str) -> Option<String> {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        agent::{
            Chat, Row, RowKind, chats,
            fanout::{Request, Item},
            types::Provider,
        },
        browser::agent_run::{
            ChatStore, Phase,
            tasks::tests::worker,
            tests::agent,
        },
    };

    fn ask(row: u64, approval: Approval) -> Ask {
        Ask { call: ToolCall { id: format!("c{row}"), name: "click".into(), input: Ok(json!({})) }, row, approval, tab: Some(20) }
    }

    fn asking(a: &mut AgentUi, id: TaskId, row: u64, approval: Approval) {
        let t = a.task_mut(id).unwrap();
        t.phase = Phase::Asking;
        t.ask = Some(ask(row, approval));
    }

    fn site(o: &str) -> Approval {
        Approval::Site { origin: o.into() }
    }

    fn apply() -> Approval {
        Approval::Sensitive { origin: "https://jobs.example".into(), what: "Click “Apply”".into() }
    }

    /// The current task as the parent of a fan-out of `n` items, with workers for the first `w`.
    fn parent_of(a: &mut AgentUi, n: usize, w: usize) -> (TaskId, Vec<TaskId>) {
        let parent = a.t.id;
        a.t.phase = Phase::Acting;
        a.t.chat.title = "Check postings".into();
        let items = (0..n).map(|i| Item { title: format!("Posting {i}"), url: Some(format!("https://jobs.example/{i}")), notes: None }).collect();
        let req = Request { instruction: "Note the salary".into(), items, fields: vec![], may_act: true };
        let call = ToolCall { id: "fan".into(), name: "run_in_parallel".into(), input: Ok(json!({})) };
        let mut f = Fanout::new(call, 5, req, 3, Instant::now(), |_| false);
        let ids: Vec<TaskId> = (0..w).map(|i| worker(a, parent, &format!("Posting {i}"), Some(20 + i as TabId))).collect();
        for (i, id) in ids.iter().enumerate() {
            f.items[i].worker = Some(*id);
        }
        a.t.fanout = Some(Box::new(f));
        (parent, ids)
    }

    #[test]
    fn a_workers_question_shows_in_its_parent_and_its_answer_goes_back_to_it() {
        let mut a = agent();
        let (parent, w) = parent_of(&mut a, 3, 3);
        assert!(a.worker_ask(parent).is_none());
        assert_eq!(a.list_state(&a.t), "run");
        asking(&mut a, w[2], 41, site("https://jobs.example"));
        asking(&mut a, w[1], 42, site("https://jobs.example"));
        let (id, q) = a.worker_ask(parent).unwrap();
        assert_eq!((id, q.row), (w[1], 42), "the first worker's question first");
        assert_eq!(a.child_asking(41), Some(w[2]));
        assert_eq!(a.child_asking(42), Some(w[1]));
        assert_eq!(a.child_asking(99), None);
        // The task list: the parent needs the user.
        assert_eq!(a.list_state(&a.t), "needs");
        // Another task's worker isn't this task's.
        let other = a.add_task(Chat::new(chats::new_id(), Provider::Anthropic, "m".into()));
        let stranger = worker(&mut a, other, "Elsewhere", None);
        asking(&mut a, stranger, 50, site("https://x.example"));
        assert_eq!(a.child_asking(50), None);
        assert_eq!(a.workers_of(parent), w);
    }

    #[test]
    fn a_site_allowed_for_one_worker_lets_the_others_on_that_site_go_on() {
        let mut a = agent();
        let (parent, w) = parent_of(&mut a, 4, 4);
        asking(&mut a, w[0], 41, site("https://jobs.example"));
        asking(&mut a, w[1], 42, site("https://jobs.example"));
        asking(&mut a, w[2], 43, site("https://other.example"));
        asking(&mut a, w[3], 44, apply());
        // Another task's worker on the same site isn't one of them.
        let elsewhere = crate::browser::agent_run::tasks::tests::running_task(&mut a, "Other fan-out");
        let stranger = worker(&mut a, elsewhere, "Posting X", None);
        asking(&mut a, stranger, 45, site("https://jobs.example"));
        assert!(a.switch(w[0]));
        assert_eq!(a.siblings_asking(&site("https://jobs.example")), vec![(w[1], 42)], "same batch and site only, not itself");
        // Only this task: the parent and every worker get it; the others on that site go on.
        assert_eq!(a.fan_answer(Answer::Task), Some((site("https://jobs.example"), Answer::Once)));
        for id in [parent, w[1], w[3]] {
            assert!(a.switch(id));
            assert!(a.grants.task_sites.contains("https://jobs.example"), "{id}");
        }
        assert!(a.switch(w[0]));
        assert_eq!(a.fan_answer(Answer::Always), Some((site("https://jobs.example"), Answer::Once)));
        assert_eq!(a.fan_answer(Answer::Never), Some((site("https://jobs.example"), Answer::Never)), "blocked for all of them");
        // Not now is for the question on screen only.
        assert_eq!(a.fan_answer(Answer::No), None);
        // A task that isn't a worker: nothing to share.
        assert!(a.switch(parent));
        a.t.ask = Some(ask(60, site("https://jobs.example")));
        assert_eq!(a.fan_answer(Answer::Task), None);
    }

    #[test]
    fn allow_for_all_in_the_batch_is_kept_and_releases_the_same_question() {
        let mut a = agent();
        let (parent, w) = parent_of(&mut a, 20, 3);
        asking(&mut a, w[0], 41, apply());
        asking(&mut a, w[1], 42, apply());
        asking(&mut a, w[2], 43, Approval::Sensitive { origin: "https://jobs.example".into(), what: "Click “Withdraw”".into() });
        a.task_mut(w[0]).unwrap().sensitive = Some("submit".into());
        assert_eq!(a.batch_offer(w[0]), Some(20), "Allow for all 20 in this batch");
        assert!(a.switch(w[0]));
        assert_eq!(a.siblings_asking(&apply()), vec![(w[1], 42)], "the same target on the same site");
        assert_eq!(a.fan_answer(Answer::Batch), Some((apply(), Answer::Once)));
        let f = a.task(parent).unwrap().fanout.as_ref().unwrap();
        assert!(f.allows("https://jobs.example", "Click “Apply”", Some("submit")));
        // Allow (just this one) keeps nothing.
        assert!(a.switch(w[2]));
        a.t.sensitive = Some("delete".into());
        assert_eq!(a.fan_answer(Answer::Once), None);
        assert!(!a.task(parent).unwrap().fanout.as_ref().unwrap().allows("https://jobs.example", "Click “Withdraw”", Some("delete")));
    }

    #[test]
    fn paying_or_buying_always_asks_per_item() {
        let mut a = agent();
        let (parent, w) = parent_of(&mut a, 5, 2);
        let buy = Approval::Sensitive { origin: "https://shop.example".into(), what: "Click “Buy now”".into() };
        asking(&mut a, w[0], 41, buy.clone());
        asking(&mut a, w[1], 42, buy);
        a.task_mut(w[0]).unwrap().sensitive = Some("purchase".into());
        assert_eq!(a.batch_offer(w[0]), None, "no batch choice");
        assert!(a.switch(w[0]));
        assert_eq!(a.fan_answer(Answer::Batch), None, "even if one comes in, the others still ask");
        assert!(a.task(parent).unwrap().fanout.as_ref().unwrap().batch_allow.is_empty());
        // Nor for an address or something that can't be undone, or a single item left.
        assert!(a.switch(parent));
        let t = a.task_mut(w[1]).unwrap();
        t.sensitive = None;
        t.ask = Some(ask(42, Approval::Url { url: "https://x.example/a?b".into() }));
        assert_eq!(a.batch_offer(w[1]), None);
        let (_, one) = parent_of(&mut agent(), 1, 1);
        let mut b = agent();
        let (_, solo) = parent_of(&mut b, 1, 1);
        asking(&mut b, solo[0], 41, apply());
        b.task_mut(solo[0]).unwrap().sensitive = Some("submit".into());
        assert_eq!(b.batch_offer(solo[0]), None, "nothing else in the batch");
        assert_eq!(one.len(), 1);
    }

    #[test]
    fn the_step_row_lists_every_item_with_its_worker() {
        let mut a = agent();
        let (_, w) = parent_of(&mut a, 5, 4);
        let mut f = *a.t.fanout.take().unwrap();
        f.set_result(w[0], Ok(r#"{"salary": "$160–190k", "remote": "yes"}"#.into()));
        f.set_result(w[1], Err("The page needs a sign-in.".into()));
        asking(&mut a, w[3], 44, site("https://jobs.example"));
        a.task_mut(w[2]).unwrap().chat.rows.push(Row { id: 9, kind: RowKind::Step { state: crate::agent::StepState::Running, undo: false }, text: "Reading “Platform lead”".into(), detail: String::new() });
        let j = a.fanout_json(&f);
        assert_eq!((j["done"].as_u64(), j["working"].as_u64(), j["total"].as_u64()), (Some(2), Some(2), Some(5)));
        let items = j["items"].as_array().unwrap();
        assert_eq!(items[0], json!({ "title": "Posting 0", "state": "done", "summary": "salary: $160–190k · remote: yes", "task": w[0] }));
        assert_eq!(items[1], json!({ "title": "Posting 1", "state": "fail", "summary": "The page needs a sign-in.", "task": w[1] }));
        assert_eq!(items[2], json!({ "title": "Posting 2", "state": "run", "summary": "Reading “Platform lead”", "task": w[2] }));
        assert_eq!(items[3], json!({ "title": "Posting 3", "state": "needs", "summary": "Needs your OK", "task": w[3] }));
        assert_eq!(items[4], json!({ "title": "Posting 4", "state": "queued", "summary": "Waiting", "task": null }));
    }

    #[test]
    fn a_workers_chat_is_never_saved() {
        let mut a = agent();
        let dir = std::env::temp_dir().join(format!("browser-test-fanout-{}-{}", std::process::id(), chats::new_id()));
        a.store = Some(ChatStore::new(dir));
        let parent = a.t.id;
        let w = worker(&mut a, parent, "Posting 1", None);
        assert!(a.switch(w));
        a.t.chat_changed();
        a.save_chat(true);
        assert!(a.saved.is_empty(), "workers' chats stay out of the history");
        assert!(a.switch(parent));
        a.t.chat.rows.push(Row { id: 1, kind: RowKind::User, text: "Check postings".into(), detail: String::new() });
        a.t.chat_changed();
        let rev = a.save_chat(true).unwrap();
        a.await_chat_write(rev, true);
        a.shutdown().unwrap();
        assert_eq!(a.saved.len(), 1, "the parent's is");
        a.store.as_ref().unwrap().delete_all().unwrap();
    }

    #[test]
    fn a_worker_gets_the_tools_its_parent_asked_for() {
        let mut a = agent();
        assert_eq!(a.role(), Role::Main);
        let (_, w) = parent_of(&mut a, 2, 2);
        assert!(a.switch(w[0]));
        assert_eq!(a.role(), Role::Worker { may_act: true });
        assert!(a.switch(a.t.parent.unwrap()));
        a.t.fanout.as_mut().unwrap().may_act = false;
        assert!(a.switch(w[1]));
        assert_eq!(a.role(), Role::Worker { may_act: false }, "read-only unless the call said may_act");
    }

    #[test]
    fn a_target_allowed_for_the_batch_is_asked_about_no_more() {
        let mut a = agent();
        let (parent, w) = parent_of(&mut a, 3, 3);
        let page = Decision::Ask(apply());
        assert!(a.switch(w[0]));
        assert_eq!(a.batch_allowed(&page, Some("submit")), None, "not yet");
        a.task_mut(parent).unwrap().fanout.as_mut().unwrap().batch_allow.insert(("https://jobs.example".into(), "Click “Apply”".into()));
        assert_eq!(a.batch_allowed(&page, Some("submit")), Some(apply()));
        assert_eq!(a.batch_allowed(&page, Some("purchase")), None, "never paying or buying");
        let other = Decision::Ask(Approval::Sensitive { origin: "https://jobs.example".into(), what: "Click “Delete”".into() });
        assert_eq!(a.batch_allowed(&other, Some("delete")), None, "only that target");
        assert_eq!(a.batch_allowed(&Decision::Ask(site("https://jobs.example")), None), None);
        assert!(a.switch(parent));
        assert_eq!(a.batch_allowed(&page, Some("submit")), None, "the parent's own clicks still ask");
    }

    #[test]
    fn a_worker_without_finish_reports_its_last_answer_or_why_it_stopped() {
        let mut a = agent();
        let (_, w) = parent_of(&mut a, 3, 3);
        let row = |id: u64, kind: RowKind, text: &str| Row { id, kind, text: text.into(), detail: String::new() };
        let t = a.task_mut(w[0]).unwrap();
        t.chat.rows.push(row(2, RowKind::Text, "Salary: $150k"));
        assert_eq!(worker_outcome(a.task(w[0]).unwrap()), Ok("Salary: $150k".into()));
        let t = a.task_mut(w[1]).unwrap();
        t.chat.rows.push(row(2, RowKind::Text, "Looking…"));
        t.end = End::Partial;
        t.end_reason = fanout::STEP_LIMIT.into();
        assert_eq!(worker_outcome(a.task(w[1]).unwrap()), Err(fanout::STEP_LIMIT.into()));
        a.task_mut(w[2]).unwrap().end = End::Stopped;
        assert_eq!(worker_outcome(a.task(w[2]).unwrap()), Err("Stopped".into()));
    }

    #[test]
    fn the_parent_shows_its_own_question_before_a_workers() {
        let mut a = agent();
        let (_, w) = parent_of(&mut a, 3, 3);
        assert!(a.shown_ask().is_none());
        asking(&mut a, w[1], 41, site("https://jobs.example"));
        assert_eq!(a.shown_ask().map(|k| k.row), Some(41));
        a.t.ask = Some(ask(7, Approval::Url { url: "https://x.example/a?b".into() }));
        assert_eq!(a.shown_ask().map(|k| k.row), Some(7));
    }

    #[test]
    fn the_browser_closing_mid_run_brings_back_only_the_parent_to_continue() {
        let dir = std::env::temp_dir().join(format!("browser-test-fanout-close-{}-{}", std::process::id(), chats::new_id()));
        let mut a = agent();
        a.store = Some(ChatStore::new(dir.clone()));
        let (_, w) = parent_of(&mut a, 3, 3);
        let user = |text: &str| Row { id: 1, kind: RowKind::User, text: text.into(), detail: String::new() };
        a.t.chat.rows.push(user("Check postings"));
        a.t.chat.running = true;
        a.t.chat_changed();
        for &id in &w {
            let t = a.task_mut(id).unwrap();
            t.chat.running = true;
            t.chat_changed();
        }
        // Quitting saves every task's chat.
        a.save_chats(true);
        a.shutdown().unwrap();
        let mut b = agent();
        b.store = Some(ChatStore::new(dir));
        b.restore_chats();
        assert_eq!(b.t.chat.title, "Check postings");
        assert!(b.tasks_iter().all(|t| t.parent.is_none()), "no worker comes back");
        assert_eq!(b.tasks_iter().filter(|t| !t.is_empty()).count(), 1);
        assert_eq!(b.t.chat.rows.last().map(|r| &r.kind), Some(&RowKind::Resume), "the parent offers Continue");
        assert!(!b.any_busy());
        b.shutdown().unwrap();
        b.store.as_ref().unwrap().delete_all().unwrap();
    }

    #[test]
    fn the_batch_answer() {
        assert_eq!(Answer::from_message(&json!({ "answer": "batch" })), Answer::Batch);
        assert!(Answer::Batch.yes());
    }
}
