//! A bounded pointer gesture, with one acknowledged input event at a time.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{Browser, Op, Stage, page_error, page_target, page_value, policy};
use crate::browser::{TIMER_POINTER, TabId};

const FRAME_MS: u32 = 16;
pub(super) const CURSOR_TRAVEL: Duration = Duration::from_millis(120);

pub(super) fn pointer_checks(input: &Value, loc: &Value) -> Vec<(String, policy::Target, String)> {
    let verb = match (input["button"].as_str(), input["path"].as_array()) {
        (_, Some(path)) if !path.is_empty() => "Drag across",
        (Some("right"), _) => "Right-click",
        _ => "Click",
    };
    let mut targets = Vec::new();
    for point in loc["targets"].as_array().into_iter().flatten() {
        let (_, target) = page_target("click", input, point);
        if !targets.iter().any(|(_, t, _)| t == &target) {
            targets.push((verb.to_string(), target, String::new()));
        }
    }
    if targets.is_empty() {
        targets.push((verb.to_string(), policy::Target::default(), String::new()));
    }
    targets
}

#[derive(Clone, Copy, Debug)]
struct Point {
    x: u64,
    y: u64,
}

impl Point {
    fn from(value: &Value) -> Self {
        Self { x: value["x"].as_u64().expect("validated x"), y: value["y"].as_u64().expect("validated y") }
    }

    fn event(self, kind: &str, button: &str, buttons: u8, clicks: u8) -> Value {
        json!({ "type": kind, "x": self.x, "y": self.y, "button": button, "buttons": buttons, "clickCount": clicks })
    }
}

#[derive(Clone, Debug)]
pub(in crate::browser) struct Gesture {
    points: Vec<Point>,
    next: usize,
    held: Option<Point>,
    button: &'static str,
    native: bool,
    hold: Duration,
    ready: Instant,
    target: Value,
    verifying: bool,
}

impl Gesture {
    fn new(input: &Value, target: Value) -> Self {
        let points = std::iter::once(input).chain(input["path"].as_array().into_iter().flatten()).map(Point::from).collect();
        Self {
            points, next: 0, held: None, button: if input["button"] == "right" { "right" } else { "left" },
            native: cfg!(windows), hold: Duration::from_millis(input["hold_ms"].as_u64().unwrap_or(0)),
            ready: Instant::now() + CURSOR_TRAVEL, target, verifying: false,
        }
    }

    pub(in crate::browser) fn will_dispatch_more(&self) -> bool {
        self.next <= self.points.len() + 1
    }
}

impl Browser {
    pub(super) fn pointer_located(&mut self, input: &Value, approved: Option<&policy::Approval>, loc: Value) -> bool {
        let Some(op) = &self.agent.t.op else { return false };
        let tab = op.tab;
        let origin = self.tab(tab).map(|t| policy::origin_of(&t.url)).unwrap_or_default();
        let targets = pointer_checks(input, &loc);
        match policy::check_batch(&origin, &targets, &self.agent.grants, self.agent.is_signin_tab(tab), approved) {
            policy::BatchDecision::Deny { why, .. } => self.op_fail(&why),
            policy::BatchDecision::Ask(approval) => {
                let op = self.agent.t.op.take().expect("checked above");
                self.agent_ask(op.call, op.row, approval, Some(tab))
            }
            policy::BatchDecision::Run => self.begin_pointer(input, loc),
        }
    }

    pub(super) fn aim_cursor(&mut self, tab: TabId, x: f64, y: f64) {
        if let Some(view) = self.tab(tab).and_then(|t| t.view.as_ref()) {
            view.eval(&self.live_page_call("cursor", &json!({ "x": x, "y": y })));
        }
        self.host.set_timer(TIMER_POINTER, FRAME_MS);
    }

    pub(super) fn begin_pointer(&mut self, input: &Value, loc: Value) -> bool {
        let Some(op) = &mut self.agent.t.op else { return false };
        let gesture = Gesture::new(input, loc);
        let start = gesture.points[0];
        let tab = op.tab;
        op.stage = Stage::Pointer(Box::new(gesture));
        op.deadline = Instant::now() + Duration::from_secs(4);
        self.aim_cursor(tab, start.x as f64, start.y as f64);
        true
    }

    /// Run one input frame. A callback confirms it before the next frame can be sent.
    pub(super) fn advance_pointer(&mut self) -> bool {
        let Some(op) = &self.agent.t.op else { return false };
        let Stage::Pointer(gesture) = &op.stage else { return false };
        if op.req != 0 || Instant::now() < gesture.ready {
            return true;
        }
        let tab = op.tab;
        let Some(view) = self.tab(tab).and_then(|t| t.view.clone()) else { return self.pointer_failed("The tab isn't loaded.") };
        let index = gesture.next.saturating_sub(1).min(gesture.points.len() - 1);
        if gesture.native && !gesture.verifying {
            let args = json!({ "dispatch": gesture.target["dispatch"], "index": index, "held": gesture.held.is_some(), "native": true });
            let req = self.agent.next_request();
            let op = self.agent.t.op.as_mut().expect("checked above");
            let Stage::Pointer(gesture) = &mut op.stage else { unreachable!() };
            gesture.verifying = true;
            op.req = req;
            view.eval_request(&self.live_page_call("verifyDispatch", &args), req);
            return true;
        }
        let req = self.agent.next_request();
        let op = self.agent.t.op.as_mut().expect("checked above");
        let Stage::Pointer(gesture) = &mut op.stage else { unreachable!() };
        let last = gesture.points.len() + 1;
        let mask = if gesture.button == "right" { 2 } else { 1 };
        let (kind, point, buttons, clicks) = match gesture.next {
            0 => ("mouseMoved", gesture.points[0], 0, 0),
            1 => ("mousePressed", gesture.points[0], mask, 1),
            n if n == last => ("mouseReleased", gesture.points[n - 2], 0, u8::from(n == 2)),
            n => ("mouseMoved", gesture.points[n - 1], mask, 0),
        };
        let button = if kind == "mouseMoved" && gesture.native { "none" } else { gesture.button };
        let mut event = point.event(kind, button, buttons, clicks);
        if !gesture.native {
            event["dispatch"] = gesture.target["dispatch"].clone();
            event["index"] = json!(index);
            event["held"] = json!(gesture.held.is_some());
        }
        if buttons != 0 {
            gesture.held = Some(point);
        }
        op.effect_dispatched |= gesture.next > 0;
        gesture.next += 1;
        gesture.verifying = false;
        op.req = req;
        op.deadline = Instant::now() + Duration::from_secs(4);
        if gesture.native {
            // A brief trust window covers our press, without ignoring the user's input for
            // the rest of a drag or a hold.
            let id = &self.agent.script_id;
            view.cdp("Input.dispatchMouseEvent", &event.to_string(), req);
            view.eval(&format!("window.{id}?.cursor({{x:{},y:{},direct:true,pressed:{}}});", point.x, point.y, buttons != 0));
        } else {
            view.eval_request(&self.live_page_call("pointerInput", &event), req);
        }
        true
    }

    pub(super) fn pointer_result(&mut self, result: Result<String, String>) -> bool {
        let Some(op) = &mut self.agent.t.op else { return false };
        let Stage::Pointer(gesture) = &mut op.stage else { return false };
        if gesture.verifying {
            return match result {
                Ok(value) if page_value(&value)["ok"] == true => self.advance_pointer(),
                Ok(value) => self.pointer_failed(&page_error(&page_value(&value))),
                Err(error) => self.pointer_failed(&format!("The page couldn't inspect the pointer target: {error}")),
            };
        }
        match result {
            Err(error) => return self.pointer_failed(&format!("The page couldn't move the pointer: {error}")),
            Ok(value) if !gesture.native && page_value(&value)["ok"] != true => return self.pointer_failed(&page_error(&page_value(&value))),
            Ok(_) => {}
        }
        if gesture.will_dispatch_more() {
            if gesture.next == 2 {
                gesture.ready = Instant::now() + gesture.hold;
            }
            return true;
        }
        if let super::Act::Batch(batch) = &op.act {
            let batch = (**batch).clone();
            op.stage = Stage::Touch(Value::Null);
            return self.batch_pointer_finished(batch);
        }
        let target = std::mem::take(&mut gesture.target);
        let input = op.call.input.clone().unwrap_or_default();
        op.stage = Stage::Touch(Value::Null);
        self.touch_done("pointer", &input, &target, &Value::Null)
    }

    pub(in crate::browser) fn pointer_failed(&mut self, why: &str) -> bool {
        let Some(op) = &self.agent.t.op else { return false };
        if op.effect_dispatched {
            return self.op_lost(why);
        }
        if let super::Act::Batch(batch) = &op.act {
            self.release_pointer(op);
            let b = (**batch).clone();
            self.agent.t.op.as_mut().expect("checked above").stage = Stage::Run;
            return self.batch_pointer_failed(b, why);
        }
        self.op_lost(why)
    }

    /// Cancel a held gesture whenever a run stops, is paused, or loses the page.
    pub(in crate::browser) fn release_pointer(&self, op: &Op) {
        if let Stage::VerifyTouch { step, .. } = op.stage {
            self.cancel_touch(op.tab, step);
        }
        if let Stage::Fill(fill) = &op.stage {
            self.cancel_fill_pointer(op.tab, fill);
        }
        let Stage::Pointer(gesture) = &op.stage else { return };
        let Some(view) = self.tab(op.tab).and_then(|t| t.view.as_ref()) else { return };
        if let Some(point) = gesture.held {
            if gesture.native {
                let release = json!({ "type": "mouseReleased", "x": -1, "y": -1, "button": gesture.button, "clickCount": 0 });
                view.cdp("Input.dispatchMouseEvent", &release.to_string(), 0);
            } else {
                view.eval(&self.live_page_call("pointerInput", &point.event("cancel", gesture.button, 0, 0)));
            }
        }
        view.eval(&self.live_page_call("cursorDone", &json!({ "ok": false })));
    }

    pub(super) fn live_page_call(&self, function: &str, args: &Value) -> String {
        format!("JSON.stringify(window.{}?.{function}({args}) ?? null)", self.agent.script_id)
    }
}
