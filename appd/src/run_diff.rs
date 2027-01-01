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
