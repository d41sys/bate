//! What changed in a routine's structured result since the run before (see `RoutineRun.diff` in
//! `PROTOCOL.md`). Only leaves are compared: objects by key, arrays by position.

use proto::routines::{RoutineRun, RunChange, RunDiff};
use serde_json::Value;

/// Most changes one diff names.
const MAX_CHANGES: usize = 32;
/// Most characters of one value.
const MAX_VALUE_CHARS: usize = 200;

/// Sets `diff` on every run that has a structured result and an older run (later in `runs`,
/// which is newest first) that has one.
pub fn add_diffs(runs: &mut [RoutineRun]) {
    for i in 0..runs.len() {
        let Some(new) = runs[i].structured_output.as_ref() else {
            continue;
        };
        let Some(old) = runs[i + 1..]
            .iter()
            .find_map(|r| r.structured_output.as_ref())
        else {
            continue;
        };
        let diff = diff(old, new);
        runs[i].diff = Some(diff);
    }
}

pub fn diff(old: &Value, new: &Value) -> RunDiff {
    let mut out = RunDiff::default();
    walk(&mut String::new(), Some(old), Some(new), &mut out);
    out
}

fn shown(v: &Value) -> String {
    let text = v.to_string();
    match text.char_indices().nth(MAX_VALUE_CHARS) {
        None => text,
        Some(_) => {
            let keep = text
                .char_indices()
                .nth(MAX_VALUE_CHARS - 1)
                .map_or(text.len(), |(i, _)| i);
            format!("{}…", &text[..keep])
        }
    }
}

/// Records the changes under `path`; returns false once the list is full and more were found.
fn walk(path: &mut String, old: Option<&Value>, new: Option<&Value>, out: &mut RunDiff) -> bool {
    if out.truncated {
        return false;
    }
    let len = path.len();
    match (old, new) {
        (Some(Value::Object(a)), Some(Value::Object(b))) => {
            let keys = a.keys().chain(b.keys().filter(|k| !a.contains_key(*k)));
            let mut ok = true;
            for key in keys {
                if !path.is_empty() {
                    path.push('.');
                }
                path.push_str(key);
                ok = walk(path, a.get(key), b.get(key), out);
                path.truncate(len);
                if !ok {
                    break;
                }
            }
            ok
        }
        (Some(Value::Array(a)), Some(Value::Array(b))) => {
            let mut ok = true;
            for i in 0..a.len().max(b.len()) {
                path.push_str(&format!("[{i}]"));
                ok = walk(path, a.get(i), b.get(i), out);
                path.truncate(len);
                if !ok {
                    break;
                }
            }
            ok
        }
        (a, b) if a == b => true,
        (a, b) => {
            if out.changes.len() == MAX_CHANGES {
                out.truncated = true;
                return false;
            }
            out.changes.push(RunChange {
                path: if path.is_empty() {
                    "$".into()
                } else {
                    path.clone()
                },
                before: a.map(shown),
                after: b.map(shown),
            });
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn change(path: &str, before: Option<&str>, after: Option<&str>) -> RunChange {
        RunChange {
            path: path.into(),
            before: before.map(Into::into),
            after: after.map(Into::into),
        }
    }

    #[test]
    fn nested_objects_name_the_changed_leaf_added_and_removed_keys() {
        let d = diff(
            &json!({"a": {"b": 1, "c": 2, "same": true}, "gone": "x"}),
            &json!({"a": {"b": 1, "c": 3, "same": true}, "new": [1]}),
        );
        assert_eq!(
            d.changes,
            vec![
                change("a.c", Some("2"), Some("3")),
                change("gone", Some("\"x\""), None),
                change("new", None, Some("[1]")),
            ]
        );
        assert!(!d.truncated);
        assert!(diff(&json!({"a": 1}), &json!({"a": 1})).changes.is_empty());
    }

    #[test]
    fn arrays_of_different_length_add_and_remove_the_tail_by_position() {
        let d = diff(
            &json!({"items": [{"title": "a"}, {"title": "b"}]}),
            &json!({"items": [{"title": "a"}, {"title": "B"}, {"title": "c"}]}),
        );
        assert_eq!(
            d.changes,
            vec![
                change("items[1].title", Some("\"b\""), Some("\"B\"")),
                change("items[2]", None, Some("{\"title\":\"c\"}")),
            ]
        );
        let d = diff(&json!([1, 2, 3]), &json!([1]));
        assert_eq!(
            d.changes,
            vec![
                change("[1]", Some("2"), None),
                change("[2]", Some("3"), None)
            ]
        );
    }

    #[test]
    fn a_changed_type_is_one_change_of_the_whole_value() {
        let d = diff(
            &json!({"n": 1, "o": {"x": 1}, "s": "1"}),
            &json!({"n": "1", "o": [1], "s": null}),
        );
        assert_eq!(
            d.changes,
            vec![
                change("n", Some("1"), Some("\"1\"")),
                change("o", Some("{\"x\":1}"), Some("[1]")),
                change("s", Some("\"1\""), Some("null")),
            ]
        );
        assert_eq!(
            diff(&json!(1), &json!(2)).changes,
            vec![change("$", Some("1"), Some("2"))]
        );
    }

    #[test]
    fn more_than_32_changes_keep_the_first_32_and_say_so() {
        let old: Vec<i32> = (0..40).collect();
        let new: Vec<i32> = (100..140).collect();
        let d = diff(&json!(old), &json!(new));
        assert_eq!(d.changes.len(), 32);
        assert_eq!(d.changes[31].path, "[31]");
        assert!(d.truncated);
        let d = diff(&json!(old[..32]), &json!(new[..32]));
        assert_eq!(d.changes.len(), 32);
        assert!(!d.truncated, "exactly 32 is not more");
    }

    #[test]
    fn long_values_are_cut_to_200_characters() {
        let long = "é".repeat(500);
        let d = diff(&json!({"t": long}), &json!({"t": "short"}));
        let before = d.changes[0].before.as_deref().unwrap();
        assert_eq!(before.chars().count(), 200);
        assert!(before.ends_with('…'));
        let exact = "x".repeat(198); // 200 with the quotes
        let d = diff(&json!({"t": exact}), &json!({"t": 1}));
        assert_eq!(d.changes[0].before.as_deref().unwrap().chars().count(), 200);
        assert!(!d.changes[0].before.as_deref().unwrap().ends_with('…'));
    }

    #[test]
    fn only_a_run_with_a_result_and_an_older_one_has_a_diff() {
        let run = |o: Option<Value>| RoutineRun {
            at_ms: 1,
            outcome: proto::routines::RunOutcome::Sent,
            run_id: None,
            ended_at_ms: None,
            error: None,
            reason: None,
            detail: None,
            by: None,
            tokens: None,
            structured_output: o,
            missed_count: None,
            first_missed_at_ms: None,
            diff: None,
            due_at_ms: None,
        };
        // Newest first: the middle run has no result, so the newest compares with the oldest.
        let mut runs = vec![
            run(Some(json!({"n": 2}))),
            run(None),
            run(Some(json!({"n": 1}))),
        ];
        add_diffs(&mut runs);
        assert_eq!(
            runs[0].diff.as_ref().unwrap().changes,
            vec![change("n", Some("1"), Some("2"))]
        );
        assert!(runs[1].diff.is_none());
        assert!(runs[2].diff.is_none());
    }
}
