//! `pi`, driven over `pi --mode rpc` with an extension of Bate's (`pi_gate.ts`) that asks before
//! a tool runs: each ask becomes the engine's `question`.

use super::{CHILD_PID, ParseState, TurnParams, cap_text, handle_pi, kill_child, out, shown_args};
use crate::processes;
use crate::tools::lock;
use proto::permissions::{APPROVE, DENY, Kind};
use proto::safety::{check_builtin_sensitive_path, check_credential_path, redact_tool_secrets};
use proto::{Event, TurnMode};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::ChildStdin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};
use std::thread;
use std::time::Duration;

/// The extension, loaded with `-e`.
pub(super) const GATE: &str = include_str!("pi_gate.ts");

/// What the title of a question of the gate starts with.
const ASKED: &str = "bate-ask ";

/// The most of a change a card shows. A larger one cannot be shown whole, so it is refused.
const SHOWN_MAX: usize = 128 * 1024;

/// How long a `pi` whose input is closed has to end by itself before it is killed.
const END_GRACE: Duration = Duration::from_secs(2);

#[derive(Default)]
struct Live {
    stdin: Option<ChildStdin>,
    /// Open questions, by id: the request of `pi` each answers.
    open: HashMap<String, String>,
}

static LIVE: LazyLock<Mutex<Live>> = LazyLock::new(Mutex::default);

fn send(live: &mut Live, message: &Value) {
    let Some(stdin) = &mut live.stdin else {
        return;
    };
    // A `pi` that is gone shows as the end of its output.
    let _ = writeln!(stdin, "{message}").and_then(|()| stdin.flush());
}

fn respond(live: &mut Live, id: &str, mut answer: Value) {
    answer["type"] = json!("extension_ui_response");
    answer["id"] = json!(id);
    send(live, &answer);
}

/// The person's, or the service's, answer to an open question.
pub(super) fn answer(question: &str, choice: &str) {
    let mut live = lock(&LIVE);
    if let Some(id) = live.open.remove(question) {
        let value = if choice == APPROVE { APPROVE } else { DENY };
        respond(&mut live, &id, json!({"value": value}));
    }
}

/// Runs one turn over the child's pipes. `Err` says why it failed.
pub(super) fn drive(
    p: &TurnParams,
    stdin: ChildStdin,
    stdout: impl BufRead,
    st: &mut ParseState,
) -> Result<(), String> {
    *lock(&LIVE) = Live {
        stdin: Some(stdin),
        ..Live::default()
    };
    let ended = converse(p, stdout, st);
    *lock(&LIVE) = Live::default();
    ended
}

fn converse(p: &TurnParams, stdout: impl BufRead, st: &mut ParseState) -> Result<(), String> {
    let program = &p.program;
    send(
        &mut lock(&LIVE),
        &json!({"type": "get_commands", "id": "gate"}),
    );
    let mut gated = false;
    let mut lines = stdout.split(b'\n');
    let mut ended = None;
    for line in lines.by_ref() {
        let Ok(line) = line else { break };
        let Ok(message) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        match message["type"].as_str() {
            Some("response") if message["id"] == "gate" => {
                let commands = message["data"]["commands"].as_array();
                // No prompt goes to a `pi` that did not load the gate.
                if !commands
                    .into_iter()
                    .flatten()
                    .any(|c| c["name"] == "bate-gate")
                {
                    return Err(format!(
                        "`{program}` did not load Bate's gate, so nothing was run: update pi"
                    ));
                }
                gated = true;
                let prompt = json!({"type": "prompt", "id": "prompt", "message": p.prompt});
                send(&mut lock(&LIVE), &prompt);
            }
            Some("response") if message["id"] == "prompt" => {
                if message["success"] != true {
                    let why = message["error"].as_str().unwrap_or("no reason given");
                    ended = Some(Err(format!("pi did not start the turn: {why}")));
                } else if message["data"]["disposition"] == "handled" {
                    ended = Some(Ok(()));
                }
            }
            Some("extension_ui_request") => asked(p, &message, st),
            Some("agent_settled") => ended = Some(Ok(())),
            _ => handle_pi(&message, st),
        }
        if ended.is_some() {
            break;
        }
    }
    let Some(ended) = ended else {
        return Err(if gated {
            format!("`{program}` stopped before the turn ended")
        } else {
            format!("`{program}` has no `--mode rpc`: update pi")
        });
    };
    // Its input closed, `pi` puts its conversation away and ends.
    let pid = *lock(&CHILD_PID);
    lock(&LIVE).stdin = None;
    thread::spawn(move || {
        thread::sleep(END_GRACE);
        let running = lock(&CHILD_PID);
        if pid > 0 && *running == pid {
            processes::end(pid, &[]);
        }
    });
    for line in lines {
        if line.is_err() {
            kill_child();
            break;
        }
    }
    ended
}

/// A dialog of an extension. Only the gate's is put to the person; any other is dismissed.
fn asked(p: &TurnParams, message: &Value, st: &mut ParseState) {
    let Some(id) = message["id"].as_str() else {
        return;
    };
    let method = message["method"].as_str().unwrap_or_default();
    if !matches!(method, "select" | "confirm" | "input" | "editor") {
        return;
    }
    let call = (message["title"].as_str())
        .filter(|_| method == "select")
        .and_then(|title| title.strip_prefix(ASKED))
        .and_then(|call| serde_json::from_str::<Value>(call).ok());
    let Some(call) = call else {
        return respond(&mut lock(&LIVE), id, json!({"cancelled": true}));
    };
    let may_ask = p.mode == TurnMode::Act && !p.aborted.load(Ordering::SeqCst);
    let card = match card(&p.work, &call) {
        Ok(card) if may_ask => card,
        card => {
            if let (Err(why), Some(call)) = (card, call["id"].as_str()) {
                st.emit_tool_end(call.to_owned(), why, true);
            }
            return respond(&mut lock(&LIVE), id, json!({"value": DENY}));
        }
    };
    static QUESTIONS: AtomicU64 = AtomicU64::new(1);
    let question = format!("pi{}", QUESTIONS.fetch_add(1, Ordering::Relaxed));
    lock(&LIVE).open.insert(question.clone(), id.to_owned());
    out(&Event::Question {
        question,
        title: card.title,
        options: vec![APPROVE.into(), DENY.into()],
        kind: Some(card.kind),
        target: Some(card.target),
        detail: card.detail,
        secret: None,
        risk: None,
        agent: None,
    });
}

/// What a question shows.
#[derive(Debug)]
struct Card {
    kind: Kind,
    title: String,
    target: String,
    detail: Option<String>,
}

/// The file `pi`'s `write` and `edit` would touch for `path`, which they let begin with `@` or
/// `~`.
fn file(work: &Path, path: &str) -> PathBuf {
    let path = path.strip_prefix('@').unwrap_or(path);
    let home = std::env::var_os("HOME").map(PathBuf::from);
    match (path.strip_prefix('~'), home) {
        (Some(""), Some(home)) => home,
        (Some(rest), Some(home)) if rest.starts_with('/') => home.join(&rest[1..]),
        _ => work.join(path),
    }
}

fn card(work: &Path, call: &Value) -> Result<Card, String> {
    let tool = call["tool"].as_str().unwrap_or("a tool");
    let input = &call["input"];
    let whole = |text: String| {
        if text.len() > SHOWN_MAX {
            return Err(
                "Declined: it is too large to show whole. Do it in smaller parts.".to_owned(),
            );
        }
        Ok(text)
    };
    match (tool, input["command"].as_str(), input["path"].as_str()) {
        ("bash", Some(command), _) if !command.is_empty() => {
            let target = whole(redact_tool_secrets(command).0)?;
            Ok(Card {
                kind: Kind::Run,
                title: format!("Run: {target}"),
                target,
                detail: None,
            })
        }
        ("write" | "edit", _, Some(path)) if !path.is_empty() => {
            let path = file(work, path);
            let secret = check_credential_path(&path).is_err()
                || check_builtin_sensitive_path(&path, true).is_err();
            let mut detail = String::new();
            let lines = |detail: &mut String, mark: &str, text: &Value| {
                for line in text.as_str().unwrap_or_default().lines() {
                    detail.push_str(mark);
                    detail.push_str(line);
                    detail.push('\n');
                }
            };
            if tool == "write" {
                lines(&mut detail, "+ ", &input["content"]);
            } else if let Some(edits) = input["edits"].as_array() {
                for edit in edits {
                    lines(&mut detail, "- ", &edit["oldText"]);
                    lines(&mut detail, "+ ", &edit["newText"]);
                }
            } else {
                // A shape Bate does not know is shown as it came.
                detail = serde_json::to_string_pretty(input).unwrap_or_default();
            }
            let target = path.display().to_string();
            Ok(Card {
                // A secret file is asked about every time, whatever the level.
                kind: if secret { Kind::HardStop } else { Kind::Write },
                title: format!("Edit {target}"),
                target,
                detail: Some(whole(redact_tool_secrets(&detail).0)?),
            })
        }
        _ => {
            let detail = serde_json::to_string_pretty(&shown_args(input)).unwrap_or_default();
            Ok(Card {
                // What Bate cannot tell apart is asked about every time.
                kind: Kind::HardStop,
                title: cap_text(&format!("Use the tool {tool}")),
                target: cap_text(tool),
                detail: Some(whole(detail)?),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_says_what_the_call_would_do() {
        let work = Path::new("/w");
        let of = |call: Value| card(work, &call).unwrap();
        let write =
            of(json!({"tool": "write", "input": {"path": "@a.txt", "content": "one\ntwo"}}));
        assert_eq!(
            (write.kind, write.target.as_str()),
            (Kind::Write, "/w/a.txt")
        );
        assert_eq!(write.detail.as_deref(), Some("+ one\n+ two\n"));
        let secret = of(json!({"tool": "write", "input": {"path": ".env", "content": "x"}}));
        assert_eq!(secret.kind, Kind::HardStop);
        let run = of(json!({"tool": "bash", "input": {"command": "ls"}}));
        assert_eq!((run.kind, run.target.as_str()), (Kind::Run, "ls"));
        // Another tool, and a known one given something else, are asked about every time.
        for call in [
            json!({"tool": "deploy", "input": {"command": "now"}}),
            json!({"tool": "bash", "input": {}}),
        ] {
            assert_eq!(of(call).kind, Kind::HardStop);
        }
        let large = "x".repeat(SHOWN_MAX);
        let call = json!({"tool": "write", "input": {"path": "a", "content": large}});
        assert!(card(work, &call).is_err());
    }
}
