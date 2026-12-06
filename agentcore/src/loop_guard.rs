//! Multi-signal doom-loop circuit breaker for tool-call rounds.
//!
//! Tracks a bounded sliding window of recent tool outcomes and detects four stall patterns:
//! 1. Consecutive identical calls (`A, A, A, ...`): nudge at 3, break at 6.
//! 2. 2-call oscillating cycles (`A, B, A, B, ...`): nudge at 3 transitions, break at 5.
//! 3. 3-call rotating cycles (`A, B, C, A, B, C, ...`): nudge at 2 full cycles, break at 4.
//! 4. Varying-argument consecutive error streaks on one tool: nudge at 4, break at 7.

use serde_json::Value;
use std::collections::VecDeque;
use std::hash::{DefaultHasher, Hash, Hasher};

const WINDOW: usize = 32;

const REPEAT_NUDGE: usize = 3;
const REPEAT_BREAK: usize = 6;

const CYCLE2_NUDGE: usize = 3;
const CYCLE2_BREAK: usize = 5;

const CYCLE3_NUDGE: usize = 2;
const CYCLE3_BREAK: usize = 4;

const ERROR_STREAK_NUDGE: usize = 4;
const ERROR_STREAK_BREAK: usize = 7;

#[derive(Debug, PartialEq, Eq)]
pub enum LoopAction {
    Continue,
    Nudge(String),
    Break(String),
}

struct Entry {
    exact_hash: u64,
    tool: String,
    is_error: bool,
}

#[derive(Default)]
pub struct LoopGuard {
    window: VecDeque<Entry>,
}

impl LoopGuard {
    /// Records one completed tool call and returns whether the turn should continue, nudge the
    /// model, or break out of the tool loop into a tool-less wrap-up.
    pub fn record(
        &mut self,
        tool: &str,
        arguments: &str,
        content: Option<&str>,
        is_error: bool,
    ) -> LoopAction {
        let mut hasher = DefaultHasher::new();
        (tool, arguments, content).hash(&mut hasher);
        let exact_hash = hasher.finish();

        if self.window.len() == WINDOW {
            self.window.pop_front();
        }
        self.window.push_back(Entry {
            exact_hash,
            tool: tool.to_owned(),
            is_error,
        });

        let repeats = self.trailing_1_repeats();
        let cycle2 = self.trailing_2_cycle_transitions();
        let cycle3 = self.trailing_3_cycles();
        let errors = self.trailing_tool_errors();

        // Evaluate all hard-break conditions before softer nudges so a break is never masked.
        if repeats >= REPEAT_BREAK {
            return LoopAction::Break(format!(
                "repeated the same `{tool}` call with the same result {repeats} times in a row"
            ));
        }
        if cycle2 >= CYCLE2_BREAK {
            return LoopAction::Break(format!(
                "alternated between the same two calls with the same results {cycle2} times"
            ));
        }
        if cycle3 >= CYCLE3_BREAK {
            return LoopAction::Break(format!(
                "repeated the same 3-call cycle with the same results {cycle3} times"
            ));
        }
        if errors >= ERROR_STREAK_BREAK {
            return LoopAction::Break(format!("tool `{tool}` failed {errors} times in a row"));
        }

        if repeats >= REPEAT_NUDGE {
            return LoopAction::Nudge(format!(
                "This is the same call with the same result {repeats} times in a row. \
                 Making it again will not change it: try another way, or answer with what you have."
            ));
        }
        if cycle2 >= CYCLE2_NUDGE {
            return LoopAction::Nudge(format!(
                "You have alternated between the same two calls with the same results \
                 {cycle2} times. Repeating this cycle will not change it: try another approach, or \
                 answer with what you have."
            ));
        }
        if cycle3 >= CYCLE3_NUDGE {
            return LoopAction::Nudge(format!(
                "You have repeated the same 3-call cycle with the same results {cycle3} times. \
                 Repeating this cycle will not change it: try another approach, or answer with what you have."
            ));
        }
        if errors >= ERROR_STREAK_NUDGE {
            return LoopAction::Nudge(format!(
                "Tool `{tool}` has failed {errors} times in a row. Stop retrying the same failing \
                 tool: inspect the error, try another approach, or answer with what you have."
            ));
        }

        LoopAction::Continue
    }

    fn trailing_1_repeats(&self) -> usize {
        let Some(last) = self.window.back() else {
            return 0;
        };
        self.window
            .iter()
            .rev()
            .take_while(|e| e.exact_hash == last.exact_hash)
            .count()
    }

    /// Counts trailing alternating transitions (`A, B, A` = 1, `A, B, A, B` = 2, `A, B, A, B, A` = 3, …).
    fn trailing_2_cycle_transitions(&self) -> usize {
        let len = self.window.len();
        if len < 3 {
            return 0;
        }
        let last = self.window[len - 1].exact_hash;
        let prev = self.window[len - 2].exact_hash;
        if last == prev {
            return 0;
        }
        let pair = [last, prev];
        self.window
            .iter()
            .rev()
            .skip(2)
            .enumerate()
            .take_while(|(i, e)| e.exact_hash == pair[i & 1])
            .count()
    }

    /// Counts trailing full 3-call cycles (`A, B, C, A, B, C` = 2) when not all three entries match.
    fn trailing_3_cycles(&self) -> usize {
        let len = self.window.len();
        if len < 3 {
            return 0;
        }
        let pat = [
            self.window[len - 3].exact_hash,
            self.window[len - 2].exact_hash,
            self.window[len - 1].exact_hash,
        ];
        if pat[0] == pat[1] && pat[1] == pat[2] {
            return 0;
        }
        let mut cycles = 1;
        let mut end = len - 3;
        while end >= 3
            && self.window[end - 3].exact_hash == pat[0]
            && self.window[end - 2].exact_hash == pat[1]
            && self.window[end - 1].exact_hash == pat[2]
        {
            cycles += 1;
            end -= 3;
        }
        cycles
    }

    fn trailing_tool_errors(&self) -> usize {
        let Some(last) = self.window.back().filter(|e| e.is_error) else {
            return 0;
        };
        self.window
            .iter()
            .rev()
            .take_while(|e| e.is_error && e.tool == last.tool)
            .count()
    }
}

/// Appends a bracketed loop-guard note to the model's copy of a tool result message when its
/// `content` is a string.
pub fn apply_nudge(mut result: Value, msg: &str) -> Value {
    if let Some(content) = result["content"].as_str() {
        result["content"] = format!("{content}\n[{msg}]").into();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::{LoopAction, LoopGuard, WINDOW, apply_nudge};
    use serde_json::json;

    #[test]
    fn consecutive_repeats_nudge_at_3_and_break_at_6() {
        let mut g = LoopGuard::default();
        assert_eq!(
            g.record("read", r#"{"path":"a.txt"}"#, Some("same"), false),
            LoopAction::Continue
        );
        assert_eq!(
            g.record("read", r#"{"path":"a.txt"}"#, Some("same"), false),
            LoopAction::Continue
        );
        assert!(matches!(
            g.record("read", r#"{"path":"a.txt"}"#, Some("same"), false),
            LoopAction::Nudge(msg) if msg.contains("same call with the same result 3 times in a row")
        ));
        assert!(matches!(
            g.record("read", r#"{"path":"a.txt"}"#, Some("same"), false),
            LoopAction::Nudge(msg) if msg.contains("4 times in a row")
        ));
        assert!(matches!(
            g.record("read", r#"{"path":"a.txt"}"#, Some("same"), false),
            LoopAction::Nudge(msg) if msg.contains("5 times in a row")
        ));
        assert!(matches!(
            g.record("read", r#"{"path":"a.txt"}"#, Some("same"), false),
            LoopAction::Break(reason) if reason.contains("6 times in a row")
        ));
    }

    #[test]
    fn two_call_cycle_nudges_at_3_transitions_and_breaks_at_5() {
        let mut g = LoopGuard::default();
        let a = |g: &mut LoopGuard| g.record("read", r#"{"path":"a.txt"}"#, Some("A"), false);
        let b = |g: &mut LoopGuard| g.record("read", r#"{"path":"b.txt"}"#, Some("B"), false);

        assert_eq!(a(&mut g), LoopAction::Continue);
        assert_eq!(b(&mut g), LoopAction::Continue);
        assert_eq!(a(&mut g), LoopAction::Continue);
        assert_eq!(b(&mut g), LoopAction::Continue);
        assert!(matches!(
            a(&mut g),
            LoopAction::Nudge(msg) if msg.contains("alternated between the same two calls") && msg.contains("3 times")
        ));
        assert!(matches!(
            b(&mut g),
            LoopAction::Nudge(msg) if msg.contains("alternated between the same two calls") && msg.contains("4 times")
        ));
        assert!(matches!(
            a(&mut g),
            LoopAction::Break(reason) if reason.contains("alternated between the same two calls") && reason.contains("5 times")
        ));
    }

    #[test]
    fn three_call_cycle_nudges_at_2_full_cycles_and_breaks_at_4() {
        let mut g = LoopGuard::default();
        let step = |g: &mut LoopGuard, i: usize| match i % 3 {
            0 => g.record("read", r#"{"path":"a.txt"}"#, Some("A"), false),
            1 => g.record("search", r#"{"query":"x"}"#, Some("B"), false),
            _ => g.record("run", r#"{"command":"ls"}"#, Some("C"), false),
        };

        for i in 0..5 {
            assert_eq!(step(&mut g, i), LoopAction::Continue, "call {}", i + 1);
        }
        // Call 6 completes 2 full cycles -> Nudge.
        assert!(matches!(
            step(&mut g, 5),
            LoopAction::Nudge(msg) if msg.contains("3-call cycle") && msg.contains("2 times")
        ));
        for i in 6..11 {
            assert!(
                matches!(step(&mut g, i), LoopAction::Nudge(_)),
                "call {} should keep nudging",
                i + 1
            );
        }
        // Call 12 completes 4 full cycles -> Break.
        assert!(matches!(
            step(&mut g, 11),
            LoopAction::Break(reason) if reason.contains("3-call cycle") && reason.contains("4 times")
        ));
    }

    #[test]
    fn varying_arg_error_streak_nudges_at_4_and_breaks_at_7() {
        let mut g = LoopGuard::default();
        for i in 1..=3 {
            assert_eq!(
                g.record(
                    "run",
                    &format!(r#"{{"command":"cmd-{i}"}}"#),
                    Some(&format!("err-{i}")),
                    true,
                ),
                LoopAction::Continue
            );
        }
        for i in 4..=6 {
            assert!(matches!(
                g.record(
                    "run",
                    &format!(r#"{{"command":"cmd-{i}"}}"#),
                    Some(&format!("err-{i}")),
                    true,
                ),
                LoopAction::Nudge(msg) if msg.contains(&format!("failed {i} times in a row"))
            ));
        }
        assert!(matches!(
            g.record("run", r#"{"command":"cmd-7"}"#, Some("err-7"), true),
            LoopAction::Break(reason) if reason.contains("failed 7 times in a row")
        ));
    }

    #[test]
    fn break_takes_precedence_over_softer_nudge() {
        let mut g = LoopGuard::default();
        // A 3-call cycle of failing `read` calls hits 3-cycle Nudge at call 6,
        // and on call 7 simultaneously has 3-cycle Nudge (2 cycles) and error-streak Break (7 errors).
        // Break MUST win over the softer 3-cycle Nudge.
        let calls = ["a.txt", "b.txt", "c.txt"];
        for i in 0..6 {
            let path = calls[i % 3];
            let action = g.record(
                "read",
                &format!(r#"{{"path":"{path}"}}"#),
                Some("not found"),
                true,
            );
            if i < 3 {
                assert_eq!(action, LoopAction::Continue);
            } else {
                assert!(matches!(action, LoopAction::Nudge(_)));
            }
        }
        assert!(matches!(
            g.record("read", r#"{"path":"a.txt"}"#, Some("not found"), true),
            LoopAction::Break(reason) if reason.contains("failed 7 times in a row")
        ));
    }

    #[test]
    fn two_cycle_error_nudge_beats_error_streak_nudge_at_call_5() {
        // Matches `eval_oscillating_doom_loop`: A(err), B(err), A(err), B(err), A(err).
        let mut g = LoopGuard::default();
        let a = |g: &mut LoopGuard| g.record("read", r#"{"path":"a.txt"}"#, Some("missing"), true);
        let b = |g: &mut LoopGuard| g.record("read", r#"{"path":"b.txt"}"#, Some("missing"), true);

        assert_eq!(a(&mut g), LoopAction::Continue);
        assert_eq!(b(&mut g), LoopAction::Continue);
        assert_eq!(a(&mut g), LoopAction::Continue);
        assert!(matches!(b(&mut g), LoopAction::Nudge(_)));
        assert!(matches!(
            a(&mut g),
            LoopAction::Nudge(msg) if msg.contains("alternated between the same two calls")
        ));
    }

    #[test]
    fn different_successful_call_resets_all_streaks() {
        let mut g = LoopGuard::default();
        // Build up 2 repeats, then break with a different call.
        assert_eq!(
            g.record("read", "a", Some("1"), false),
            LoopAction::Continue
        );
        assert_eq!(
            g.record("read", "a", Some("1"), false),
            LoopAction::Continue
        );
        assert_eq!(
            g.record("read", "b", Some("2"), false),
            LoopAction::Continue
        );
        assert_eq!(
            g.record("read", "a", Some("1"), false),
            LoopAction::Continue
        );
        assert_eq!(
            g.record("read", "a", Some("1"), false),
            LoopAction::Continue
        );

        // Build up 3 errors on `run`, then succeed once on `run`.
        for i in 1..=3 {
            assert_eq!(
                g.record("run", &format!("c{i}"), Some("fail"), true),
                LoopAction::Continue
            );
        }
        assert_eq!(
            g.record("run", "ok", Some("pass"), false),
            LoopAction::Continue
        );
        assert_eq!(
            g.record("run", "c4", Some("fail"), true),
            LoopAction::Continue
        );

        // Switching to a different failing tool resets the per-tool error streak.
        for i in 1..=3 {
            assert_eq!(
                g.record("read", &format!("f{i}"), Some("no such file"), true),
                LoopAction::Continue
            );
        }
        assert_eq!(
            g.record("edit", "e1", Some("not found"), true),
            LoopAction::Continue
        );
    }

    #[test]
    fn healthy_multi_step_workflow_never_triggers_and_evicts_old_entries() {
        let mut g = LoopGuard::default();
        // More than `WINDOW` distinct calls, plus occasional same-tool calls with changing results.
        for i in 0..(WINDOW + 10) {
            let tool = match i % 4 {
                0 => "read",
                1 => "search",
                2 => "edit",
                _ => "run",
            };
            assert_eq!(
                g.record(
                    tool,
                    &format!(r#"{{"step":{i}}}"#),
                    Some(&format!("output-{i}")),
                    false,
                ),
                LoopAction::Continue,
                "healthy step {i} should not trigger"
            );
        }
        assert_eq!(g.window.len(), WINDOW);

        // Same tool & args with *changing* result (e.g. polling a file that is updating) is healthy.
        for i in 0..8 {
            assert_eq!(
                g.record(
                    "read",
                    r#"{"path":"log.txt"}"#,
                    Some(&format!("line {i}")),
                    false,
                ),
                LoopAction::Continue
            );
        }

        // After sliding window eviction, a fresh 3-cycle still breaks cleanly at 4 cycles.
        for i in 0..12 {
            let action = match i % 3 {
                0 => g.record("read", "x", Some("X"), false),
                1 => g.record("search", "y", Some("Y"), false),
                _ => g.record("run", "z", Some("Z"), false),
            };
            if i == 11 {
                assert!(matches!(action, LoopAction::Break(_)));
            }
        }
    }

    #[test]
    fn apply_nudge_appends_bracketed_note_only_to_string_content() {
        let msg = json!({"role": "tool", "tool_call_id": "c1", "content": "output"});
        let nudged = apply_nudge(msg, "try another way");
        assert_eq!(nudged["content"], "output\n[try another way]");

        let non_string = json!({"role": "tool", "tool_call_id": "c1", "content": null});
        assert_eq!(apply_nudge(non_string.clone(), "ignored"), non_string);
    }
}
