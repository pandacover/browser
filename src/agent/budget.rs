//! How much one message may do before the agent checks in with the user: a budget of weighted
//! steps instead of a hard step limit. Every `CHECK_IN` steps the user is asked whether to keep
//! going; at `HARD_CAP`, or when the same call gets the same result three times in a row, the
//! task stops.

use std::hash::{DefaultHasher, Hash, Hasher};

use serde_json::Value;

/// Steps between check-ins.
pub const CHECK_IN: u32 = 100;
/// Steps after which a message always stops.
pub const HARD_CAP: u32 = 400;
/// The same call with the same result this many times in a row is going in circles.
const REPEATS: u8 = 3;

#[derive(Clone, Debug, PartialEq)]
pub struct Budget {
    pub used: u32,
    pub granted: u32,
    /// The last call's hash (name, input and result) and how many times in a row it came back.
    last: Option<u64>,
    repeats: u8,
}

/// What to do before the next call.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Verdict {
    Run,
    /// Ask the user whether to keep going.
    CheckIn,
    /// Stop: it reached the hard cap.
    Cap,
    /// Stop: the same call got the same result three times in a row.
    Circles,
}

impl Default for Budget {
    fn default() -> Self {
        Budget { used: 0, granted: CHECK_IN, last: None, repeats: 0 }
    }
}

/// What a call costs. A batch (`act`, spec 03) costs one plus one per ten of its steps.
pub fn weight(name: &str, input: &Value) -> u32 {
    match name {
        "act" => 1 + input["steps"].as_array().map_or(0, |s| s.len() as u32) / 10,
        _ => 1,
    }
}

impl Budget {
    /// Before a call: may it run? Doesn't spend anything.
    pub fn check(&self) -> Verdict {
        if self.repeats >= REPEATS {
            Verdict::Circles
        } else if self.used >= HARD_CAP {
            Verdict::Cap
        } else if self.used >= self.granted {
            Verdict::CheckIn
        } else {
            Verdict::Run
        }
    }

    /// The call runs: spend its weight.
    pub fn spend(&mut self, name: &str, input: &Value) {
        self.used += weight(name, input);
    }

    /// "Keep going": another `CHECK_IN` steps, never past the cap.
    pub fn grant(&mut self) {
        self.granted = (self.used.max(self.granted) + CHECK_IN).min(HARD_CAP);
    }

    /// A call finished with this result.
    pub fn record(&mut self, name: &str, input: &str, result: &str) {
        let mut h = DefaultHasher::new();
        (name, input, result).hash(&mut h);
        let hash = h.finish();
        if self.last == Some(hash) {
            self.repeats = self.repeats.saturating_add(1);
        } else {
            self.last = Some(hash);
            self.repeats = 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn run(b: &mut Budget, n: u32) {
        for i in 0..n {
            assert_eq!(b.check(), Verdict::Run, "step {i}");
            b.spend("click", &json!({}));
            b.record("click", &format!("{{\"ref\":{i}}}"), "Clicked.");
        }
    }

    #[test]
    fn checks_in_exactly_at_one_hundred() {
        let mut b = Budget::default();
        run(&mut b, 99);
        assert_eq!(b.check(), Verdict::Run, "the 100th step still runs");
        run(&mut b, 1);
        assert_eq!(b.used, 100);
        assert_eq!(b.check(), Verdict::CheckIn, "the 101st asks first");
        b.grant();
        assert_eq!(b.granted, 200);
        run(&mut b, 100);
        assert_eq!(b.check(), Verdict::CheckIn, "and again at 200");
    }

    #[test]
    fn stops_at_the_cap_whatever_was_granted() {
        let mut b = Budget::default();
        for _ in 0..3 {
            let left = b.granted - b.used;
            run(&mut b, left);
            assert_eq!(b.check(), Verdict::CheckIn);
            b.grant();
        }
        assert_eq!(b.granted, HARD_CAP);
        run(&mut b, 99);
        assert_eq!(b.check(), Verdict::Run);
        run(&mut b, 1);
        assert_eq!(b.check(), Verdict::Cap, "400 is the end, not another check-in");
        b.grant();
        assert_eq!(b.granted, HARD_CAP, "a grant never passes the cap");
        assert_eq!(b.check(), Verdict::Cap);
    }

    #[test]
    fn batches_weigh_more() {
        assert_eq!(weight("read_page", &json!({})), 1);
        assert_eq!(weight("act", &json!({ "steps": [1, 2, 3] })), 1);
        assert_eq!(weight("act", &json!({ "steps": vec![0; 25] })), 3);
        let mut b = Budget { used: 95, ..Default::default() };
        b.spend("act", &json!({ "steps": vec![0; 100] }));
        assert_eq!(b.used, 106);
        assert_eq!(b.check(), Verdict::CheckIn, "a batch can pass the line; the next call asks");
        b.grant();
        assert_eq!(b.granted, 206, "the grant counts from where it is");
    }

    #[test]
    fn the_same_call_and_result_three_times_is_going_in_circles() {
        let mut b = Budget::default();
        b.record("click", "{\"ref\":1}", "Nothing happened.");
        b.record("click", "{\"ref\":1}", "Nothing happened.");
        assert_eq!(b.check(), Verdict::Run, "twice is fine");
        b.record("click", "{\"ref\":1}", "Nothing happened.");
        assert_eq!(b.check(), Verdict::Circles);

        // A different result, input or tool in between resets the count.
        let mut b = Budget::default();
        for (name, input, result) in [
            ("scroll", "{}", "Scrolled to 100."),
            ("scroll", "{}", "Scrolled to 100."),
            ("scroll", "{}", "Scrolled to 200."),
            ("scroll", "{}", "Scrolled to 200."),
            ("find", "{}", "Scrolled to 200."),
            ("scroll", "{}", "Scrolled to 200."),
            ("scroll", "{\"x\":1}", "Scrolled to 200."),
        ] {
            b.record(name, input, result);
            assert_eq!(b.check(), Verdict::Run);
        }
    }
}
