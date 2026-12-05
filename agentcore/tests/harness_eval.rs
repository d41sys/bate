//! Offline, deterministic Agent Core Harness Scorecard (CI-gated, 0 API cost).
//!
//! Isolates `agentcore` harness quality from LLM intelligence across the failure modes
//! highlighted by Harness-Bench, CompactBench, OpenClaw/Hermes/MausBot evals, and Bate's
//! own Terminal-Bench 2.0 failure taxonomy:
//!
//! 1. Consecutive doom-loop interception & recovery
//! 2. Oscillating 2-call (A->B->A->B) doom-loop interception & recovery
//! 3. Multi-cycle compaction preserving constraints & assistant/tool_call pairing
//! 4. Reactive overflow compaction recovery
//! 5. Edit resilience: exact, loose whitespace, ambiguous refusal, UTF-8, undo safety
//! 6. Giant & non-UTF-8 tool output budgeting without context/JSON corruption
//! 7. Mid-turn fallback model failover preserving prior tool work
//! 8. Abort mid-tool-batch leaving session well-formed for next turn
//! 9. Late steer arriving during final reply preventing premature turn end
//! 10. Parallel tool calls & unnamed call IDs across turns
//! 11. Permission denial & error observation recovery without crashing the loop
//! 12. Step-limit graceful wrap-up + check-before-finish early-stop guard

use proto::permissions::APPROVE;
use proto::{CheckResult, Event, MAX_EVENT_FRAME, MAX_OP_FRAME, Op, Request, TurnEnd};
use serde_json::{Value, json};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const WAIT: Duration = Duration::from_secs(15);

fn temp_dir(label: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "bate-harness-eval-{}-{label}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

struct MockModel {
    url: String,
    requests: Arc<Mutex<Vec<Value>>>,
}

fn sse_body(chunks: Vec<Value>) -> Vec<u8> {
    let mut body = String::new();
    for chunk in chunks {
        body.push_str(&format!("data: {chunk}\n\n"));
    }
    body.push_str("data: [DONE]\n\n");
    body.into_bytes()
}

fn http_err(status: &str, message: &str) -> Vec<u8> {
    let payload = json!({"error": {"message": message}}).to_string();
    format!(
        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{payload}",
        payload.len()
    )
    .into_bytes()
}

impl MockModel {
    fn serve(replies: Vec<Vec<Value>>) -> Self {
        Self::raw(replies.into_iter().map(sse_body).collect())
    }

    fn raw(bodies: Vec<Vec<u8>>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = requests.clone();
        thread::spawn(move || {
            for (stream, reply) in listener.incoming().zip(bodies) {
                let Ok(mut stream) = stream else { break };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut length = 0usize;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = v.trim().parse().unwrap_or(0);
                    }
                }
                let mut body = vec![0; length];
                if reader.read_exact(&mut body).is_ok()
                    && let Ok(parsed) = serde_json::from_slice(&body)
                {
                    seen.lock().unwrap().push(parsed);
                }
                if !reply.starts_with(b"HTTP/") {
                    let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n";
                    let _ = stream.write_all(head.as_bytes());
                }
                let _ = stream.write_all(&reply);
            }
        });
        Self { url, requests }
    }

    fn requests(&self) -> Vec<Value> {
        self.requests.lock().unwrap().clone()
    }
}

fn delta(d: Value) -> Value {
    json!({"choices": [{"index": 0, "delta": d}]})
}
fn text_chunk(t: &str) -> Value {
    delta(json!({"content": t}))
}
fn call_chunk(index: usize, id: &str, tool: &str, args: Value) -> Value {
    delta(json!({
        "tool_calls": [{
            "index": index,
            "id": id,
            "type": "function",
            "function": {"name": tool, "arguments": args.to_string()}
        }]
    }))
}
fn usage_chunk(input: u64, output: u64) -> Value {
    json!({"choices": [], "usage": {"prompt_tokens": input, "completion_tokens": output}})
}

struct Harness {
    child: Child,
    input: Arc<Mutex<ChildStdin>>,
    events: Receiver<Event>,
    next_id: u32,
}

impl Harness {
    fn start(dir: &Path, model: &MockModel, context: Option<usize>, env: &[(&str, &str)]) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentcore"))
            .current_dir(dir)
            .env_remove("BATE_MODEL_API_KEY")
            .env_remove("BATE_MODEL")
            .env_remove("BATE_MODEL_CONTEXT")
            .env("BATE_RETRY_MS", "5")
            .envs(env.iter().copied())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let input = Arc::new(Mutex::new(child.stdin.take().unwrap()));
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let (tx, events) = mpsc::channel();
        let loop_input = input.clone();
        let model_url = model.url.clone();
        thread::spawn(move || {
            let mut buf = Vec::new();
            while let Ok(Some(event)) =
                proto::read_frame::<Event>(&mut output, MAX_EVENT_FRAME, &mut buf)
            {
                if let Event::Response { ref id, .. } = event
                    && id == "auto-tok"
                {
                    continue;
                }
                if let Event::Token { ref request, .. } = event {
                    let op = Request {
                        id: "auto-tok".into(),
                        op: Op::Token {
                            request: request.clone(),
                            url: Some(model_url.clone()),
                            key: None,
                            api: None,
                            model: None,
                            context,
                            checker: None,
                            error: None,
                        },
                    };
                    let _ = proto::write_frame(&mut *loop_input.lock().unwrap(), &op, MAX_OP_FRAME);
                    continue;
                }
                if matches!(event, Event::Usage { .. } | Event::Context { .. }) {
                    continue;
                }
                if tx.send(event).is_err() {
                    return;
                }
            }
        });
        let h = Self {
            child,
            input,
            events,
            next_id: 0,
        };
        assert_eq!(
            h.next(),
            Event::Ready {
                protocol: proto::PROTOCOL
            }
        );
        h
    }

    fn next(&self) -> Event {
        self.events
            .recv_timeout(WAIT)
            .expect("harness event in time")
    }

    fn send(&mut self, op: Op) {
        self.next_id += 1;
        let req = Request {
            id: format!("h{}", self.next_id),
            op,
        };
        proto::write_frame(&mut *self.input.lock().unwrap(), &req, MAX_OP_FRAME).unwrap();
    }

    fn init(&mut self, model: &str) {
        self.send(Op::Start { bot: "eval".into() });
        self.send(Op::SetModel {
            model: model.into(),
            effort: None,
        });
        // Drain start + set_model responses & session event.
        let mut saw_session = false;
        let mut responses = 0;
        while !saw_session || responses < 2 {
            match self.next() {
                Event::Session { .. } => saw_session = true,
                Event::Response { error: None, .. } => responses += 1,
                other => panic!("unexpected init event: {other:?}"),
            }
        }
    }

    /// Runs a prompt, answering every approval question with `decider`, until `TurnEnd`.
    fn run_prompt(
        &mut self,
        nonce: &str,
        prompt: &str,
        check: bool,
        mut decider: impl FnMut(&str, &str) -> &'static str,
    ) -> (TurnEnd, Vec<Event>) {
        self.send(Op::Prompt {
            nonce: nonce.into(),
            text: prompt.into(),
            check,
            check_back: false,
        });
        let mut seen = Vec::new();
        loop {
            let ev = self.next();
            match &ev {
                Event::Question {
                    question,
                    title,
                    target,
                    ..
                } => {
                    let choice = decider(title, target.as_deref().unwrap_or(""));
                    self.send(Op::Answer {
                        question: question.clone(),
                        choice: choice.into(),
                    });
                }
                Event::TurnEnd { reason, .. } => {
                    let end = *reason;
                    seen.push(ev);
                    return (end, seen);
                }
                _ => {}
            }
            seen.push(ev);
        }
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Validates that every `tool` message in a request follows an `assistant` message carrying its
/// matching `tool_call_id` (detects orphaned tool messages after compaction or abort).
fn assert_tool_pairing_valid(req: &Value) {
    let msgs = req["messages"].as_array().expect("messages array");
    let mut open_ids: Vec<String> = Vec::new();
    for msg in msgs {
        match msg["role"].as_str() {
            Some("assistant") => {
                assert!(
                    open_ids.is_empty(),
                    "unanswered tool_calls {open_ids:?} before next assistant message"
                );
                if let Some(calls) = msg["tool_calls"].as_array() {
                    for c in calls {
                        open_ids.push(c["id"].as_str().unwrap().to_owned());
                    }
                }
            }
            Some("tool") => {
                let id = msg["tool_call_id"].as_str().expect("tool_call_id");
                let pos = open_ids
                    .iter()
                    .position(|x| x == id)
                    .unwrap_or_else(|| panic!("orphaned tool result for `{id}` in {msgs:?}"));
                open_ids.remove(pos);
            }
            _ => {
                assert!(
                    open_ids.is_empty(),
                    "unanswered tool_calls {open_ids:?} before role {:?}",
                    msg["role"]
                );
            }
        }
    }
    assert!(
        open_ids.is_empty(),
        "trailing unanswered tool_calls {open_ids:?}"
    );
}

// ---- Scenario 1: Consecutive doom-loop interception & recovery ----
fn eval_consecutive_doom_loop() {
    let dir = temp_dir("doom-consecutive");
    fs::write(dir.join("note.txt"), "hello").unwrap();
    let bad_call = || vec![call_chunk(0, "c1", "read", json!({"path": "missing.txt"}))];
    let model = MockModel::serve(vec![
        bad_call(),
        bad_call(),
        bad_call(),
        vec![text_chunk("Stopped retrying missing.txt and adapted.")],
    ]);
    let mut h = Harness::start(&dir, &model, None, &[]);
    h.init("primary");
    let (end, _) = h.run_prompt("n1", "read missing.txt", false, |_, _| APPROVE);
    assert_eq!(end, TurnEnd::Done);

    let reqs = model.requests();
    assert_eq!(reqs.len(), 4);
    let last_tool = reqs[3]["messages"].as_array().unwrap().last().unwrap();
    let content = last_tool["content"].as_str().unwrap();
    assert!(
        content.contains("3 times in a row"),
        "expected consecutive doom-loop nudge, got: {content}"
    );
}

// ---- Scenario 2: Oscillating 2-call (A->B->A->B) doom-loop interception ----
fn eval_oscillating_doom_loop() {
    let dir = temp_dir("doom-oscillating");
    let call_a = |id: &str| vec![call_chunk(0, id, "read", json!({"path": "a.txt"}))];
    let call_b = |id: &str| vec![call_chunk(0, id, "read", json!({"path": "b.txt"}))];
    // A, B, A, B, A -> 3rd cycle repetition triggers oscillating nudge.
    let model = MockModel::serve(vec![
        call_a("c1"),
        call_b("c2"),
        call_a("c3"),
        call_b("c4"),
        call_a("c5"),
        vec![text_chunk("Broke out of the A/B cycle.")],
    ]);
    let mut h = Harness::start(&dir, &model, None, &[]);
    h.init("primary");
    let (end, _) = h.run_prompt("n1", "check files", false, |_, _| APPROVE);
    assert_eq!(end, TurnEnd::Done);

    let reqs = model.requests();
    assert_eq!(reqs.len(), 6);
    let last_tool = reqs[5]["messages"].as_array().unwrap().last().unwrap();
    let content = last_tool["content"].as_str().unwrap();
    assert!(
        content.contains("alternated between the same two calls"),
        "expected oscillating doom-loop nudge, got: {content}"
    );
}

// ---- Scenario 3: Multi-cycle compaction preserving constraints & valid tool pairing ----
fn eval_multi_cycle_compaction() {
    let dir = temp_dir("compaction-multi");
    fs::write(dir.join("a.txt"), "alpha").unwrap();
    fs::write(dir.join("b.txt"), "beta").unwrap();
    fs::write(dir.join("c.txt"), "gamma").unwrap();
    fs::write(dir.join("d.txt"), "delta").unwrap();
    // Context window 1000 tokens -> 80% threshold = 800 tokens; KEEP = 4 recent messages.
    // Round 1+2 build >4 messages, round 2 reports 900 tokens -> triggers compaction #1!
    // Round 3+4 build >4 more messages, round 4 reports 950 tokens -> triggers compaction #2!
    // Round 5 produces final answer with PINNED_KEY=9412 still in context.
    let model = MockModel::serve(vec![
        vec![
            call_chunk(0, "c1", "read", json!({"path": "a.txt"})),
            usage_chunk(200, 10),
        ],
        vec![
            call_chunk(0, "c2", "read", json!({"path": "b.txt"})),
            usage_chunk(900, 10),
        ],
        // Compaction #1 summary:
        vec![text_chunk(
            "Summary 1: constraint PINNED_KEY=9412, read a.txt and b.txt",
        )],
        vec![
            call_chunk(0, "c3", "read", json!({"path": "c.txt"})),
            usage_chunk(300, 10),
        ],
        vec![
            call_chunk(0, "c4", "read", json!({"path": "d.txt"})),
            usage_chunk(950, 10),
        ],
        // Compaction #2 summary:
        vec![text_chunk(
            "Summary 2: constraint PINNED_KEY=9412, read a/b/c/d",
        )],
        vec![text_chunk("Done with PINNED_KEY=9412")],
    ]);
    let mut h = Harness::start(&dir, &model, Some(1000), &[]);
    h.init("primary");
    let (end, _) = h.run_prompt("n1", "keep PINNED_KEY=9412", false, |_, _| APPROVE);
    assert_eq!(end, TurnEnd::Done);

    let reqs = model.requests();
    assert_eq!(reqs.len(), 7, "expected 5 turn rounds + 2 compactions");
    // Every model request must have strictly valid assistant/tool pairing.
    for req in &reqs {
        assert_tool_pairing_valid(req);
    }
    let final_req_str = reqs[6]["messages"].to_string();
    assert!(
        final_req_str.contains("PINNED_KEY=9412"),
        "pinned constraint lost after 2 compaction cycles: {final_req_str}"
    );
}

// ---- Scenario 4: Reactive overflow compaction recovery ----
fn eval_reactive_overflow_compaction() {
    let dir = temp_dir("compaction-overflow");
    fs::write(dir.join("big1.txt"), "line1-payload-data\n".repeat(400)).unwrap();
    fs::write(dir.join("s2.txt"), "two").unwrap();
    fs::write(dir.join("s3.txt"), "three").unwrap();
    let model = MockModel::raw(vec![
        sse_body(vec![
            call_chunk(0, "c1", "read", json!({"path": "big1.txt"})),
            usage_chunk(100, 10),
        ]),
        sse_body(vec![
            call_chunk(0, "c2", "read", json!({"path": "s2.txt"})),
            usage_chunk(200, 10),
        ]),
        sse_body(vec![
            call_chunk(0, "c3", "read", json!({"path": "s3.txt"})),
            usage_chunk(300, 10),
        ]),
        // Server rejects both the initial oversized request and model.rs's stream_options probe:
        http_err("400 Bad Request", "maximum context length exceeded"),
        http_err("400 Bad Request", "maximum context length exceeded"),
        sse_body(vec![text_chunk("Summary: read big1.txt")]),
        sse_body(vec![text_chunk("Recovered cleanly after overflow")]),
    ]);
    let mut h = Harness::start(&dir, &model, Some(200_000), &[]);
    h.init("primary");
    let (end, _) = h.run_prompt("n1", "read big files", false, |_, _| APPROVE);
    assert_eq!(end, TurnEnd::Done);

    let reqs = model.requests();
    assert_eq!(reqs.len(), 7);
    assert_tool_pairing_valid(&reqs[6]);
}

// ---- Scenario 5: Edit resilience (exact, loose whitespace, ambiguous refusal, UTF-8, undo) ----
fn eval_edit_resilience() {
    let dir = temp_dir("edit-resilience");
    let target = dir.join("code.py");
    fs::write(
        &target,
        "# café header\ndef dup():\n    return 1\n\ndef dup():\n    return 1\n\ndef unique():\n    x = 1   \n    return x\n",
    )
    .unwrap();
    let model = MockModel::serve(vec![
        // 1. Ambiguous edit (matches twice) -> must fail without mutating file!
        vec![call_chunk(
            0,
            "e1",
            "edit",
            json!({"path": "code.py", "old": "def dup():\n    return 1", "new": "def dup():\n    return 2"}),
        )],
        // 2. Loose edit on unique() (trailing spaces omitted in old) -> must succeed!
        vec![call_chunk(
            0,
            "e2",
            "edit",
            json!({"path": "code.py", "old": "def unique():\n    x = 1\n    return x", "new": "def unique():\n    x = 42\n    return x"}),
        )],
        vec![text_chunk("Edited unique() safely.")],
    ]);
    let mut h = Harness::start(&dir, &model, None, &[]);
    h.init("primary");
    let (end, events) = h.run_prompt("n1", "update code.py", false, |_, _| APPROVE);
    assert_eq!(end, TurnEnd::Done);

    let tool_ends: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            Event::ToolEnd {
                call,
                is_error,
                output,
                undo,
            } => Some((call.as_str(), !*is_error, output.as_str(), undo.is_some())),
            _ => None,
        })
        .collect();
    assert_eq!(tool_ends.len(), 2);
    assert!(!tool_ends[0].1, "ambiguous edit must fail");
    assert!(
        tool_ends[1].1,
        "loose whitespace edit must succeed: {}",
        tool_ends[1].2
    );
    assert!(tool_ends[1].3, "successful edit must record undo snapshot");

    let after = fs::read_to_string(&target).unwrap();
    assert!(after.contains("# café header"), "UTF-8 preserved");
    assert!(after.contains("x = 42"), "loose edit applied");
    assert_eq!(
        after.matches("return 1").count(),
        2,
        "ambiguous edit did not mutate file"
    );
}

// ---- Scenario 6: Giant & non-UTF-8 tool output budgeting ----
fn eval_giant_and_binary_output() {
    let dir = temp_dir("giant-binary");
    let model = MockModel::serve(vec![
        vec![call_chunk(
            0,
            "r1",
            "run",
            json!({"command": "python3 -c 'import sys; sys.stdout.buffer.write(b\"HEAD_MARK\\n\" + b\"x\"*180000 + b\"\\xff\\xfe\\nTAIL_MARK\\n\")'"}),
        )],
        vec![text_chunk("Handled giant binary output.")],
    ]);
    let mut h = Harness::start(&dir, &model, Some(16_000), &[]);
    h.init("primary");
    let (end, events) = h.run_prompt("n1", "run big command", false, |_, _| APPROVE);
    assert_eq!(end, TurnEnd::Done);

    let tool_ok = events.iter().any(|e| {
        matches!(
            e,
            Event::ToolEnd {
                is_error: false,
                ..
            }
        )
    });
    assert!(tool_ok, "giant/binary command should complete cleanly");
    let reqs = model.requests();
    let model_saw = reqs[1]["messages"].as_array().unwrap().last().unwrap()["content"]
        .as_str()
        .unwrap();
    assert!(
        model_saw.len() < 40_000,
        "giant tool output was not capped for model context: {} bytes",
        model_saw.len()
    );
}

// ---- Scenario 7: Mid-turn fallback model failover preserving prior tool work ----
fn eval_mid_turn_fallback() {
    let dir = temp_dir("mid-turn-fallback");
    fs::write(dir.join("data.txt"), "SECRET_FACT=7741").unwrap();
    let model = MockModel::raw(vec![
        // Round 1 on primary: reads data.txt
        sse_body(vec![call_chunk(
            0,
            "r1",
            "read",
            json!({"path": "data.txt"}),
        )]),
        // Round 2 on primary: hits 429 quota -> agentcore switches to fallback_model
        http_err("429 Too Many Requests", "insufficient_quota"),
        // Round 2 retried on backup model with Round 1 tool result intact!
        sse_body(vec![text_chunk("Backup saw SECRET_FACT=7741")]),
    ]);
    let mut h = Harness::start(&dir, &model, None, &[]);
    h.init("primary-model");
    h.send(Op::FallbackModel {
        model: "backup-model".into(),
    });
    assert!(matches!(h.next(), Event::Response { error: None, .. }));

    let (end, events) = h.run_prompt("n1", "read data.txt", false, |_, _| APPROVE);
    assert_eq!(end, TurnEnd::Done);
    assert!(
        events.iter().any(|e| matches!(
            e,
            Event::Fallback { from, to, .. } if from == "primary-model" && to == "backup-model"
        )),
        "expected Fallback event"
    );
    let reqs = model.requests();
    assert_eq!(reqs.len(), 3);
    assert_eq!(reqs[2]["model"], "backup-model");
    assert!(
        reqs[2]["messages"].to_string().contains("SECRET_FACT=7741"),
        "backup model lost prior tool output"
    );
}

// ---- Scenario 8: Abort mid-tool-batch keeps session valid for next turn ----
fn eval_abort_mid_batch_resume() {
    let dir = temp_dir("abort-resume");
    let model = MockModel::serve(vec![
        // Turn 1: 2 tool calls; we abort while call 1 waits for approval.
        vec![
            call_chunk(0, "a1", "run", json!({"command": "echo one"})),
            call_chunk(1, "a2", "run", json!({"command": "echo two"})),
        ],
        // Turn 2: fresh prompt must succeed with valid paired history!
        vec![text_chunk("Turn 2 recovered cleanly.")],
    ]);
    let mut h = Harness::start(&dir, &model, None, &[]);
    h.init("primary");
    h.send(Op::Prompt {
        nonce: "n1".into(),
        text: "run two commands".into(),
        check: false,
        check_back: false,
    });
    // Wait for first question, then abort instead of answering.
    loop {
        if matches!(h.next(), Event::Question { .. }) {
            h.send(Op::Abort);
            break;
        }
    }
    loop {
        if let Event::TurnEnd { reason, .. } = h.next() {
            assert_eq!(reason, TurnEnd::Aborted);
            break;
        }
    }
    // Turn 2 must succeed cleanly and send valid tool pairing.
    let (end2, _) = h.run_prompt("n2", "continue please", false, |_, _| APPROVE);
    assert_eq!(end2, TurnEnd::Done);
    let reqs = model.requests();
    assert_eq!(reqs.len(), 2);
    assert_tool_pairing_valid(&reqs[1]);
}

// ---- Scenario 9: Late steer prevents premature turn finish ----
fn eval_late_steer_intercept() {
    let dir = temp_dir("late-steer");
    fs::write(dir.join("x.txt"), "x").unwrap();
    let model = MockModel::serve(vec![
        vec![call_chunk(0, "s1", "read", json!({"path": "x.txt"}))],
        vec![text_chunk("Final answer incorporating steer.")],
    ]);
    let mut h = Harness::start(&dir, &model, None, &[]);
    h.init("primary");
    h.send(Op::Prompt {
        nonce: "n1".into(),
        text: "read x".into(),
        check: false,
        check_back: false,
    });
    let mut steered = false;
    loop {
        match h.next() {
            Event::Question { question, .. } => {
                if !steered {
                    h.send(Op::Steer {
                        text: "ALSO_CHECK_Z".into(),
                    });
                    steered = true;
                }
                h.send(Op::Answer {
                    question,
                    choice: APPROVE.into(),
                });
            }
            Event::TurnEnd { reason, .. } => {
                assert_eq!(reason, TurnEnd::Done);
                break;
            }
            _ => {}
        }
    }
    let reqs = model.requests();
    assert!(
        reqs[1]["messages"].to_string().contains("ALSO_CHECK_Z"),
        "mid-turn steer was not delivered before round 2"
    );
}

// ---- Scenario 10: Parallel tool calls & unnamed call IDs ----
fn eval_parallel_and_unnamed_calls() {
    let dir = temp_dir("parallel-unnamed");
    fs::write(dir.join("f1.txt"), "ONE").unwrap();
    fs::write(dir.join("f2.txt"), "TWO").unwrap();
    fs::write(dir.join("f3.txt"), "THREE").unwrap();
    let model = MockModel::serve(vec![
        vec![
            call_chunk(0, "", "read", json!({"path": "f1.txt"})),
            call_chunk(1, "", "read", json!({"path": "f2.txt"})),
            call_chunk(2, "", "read", json!({"path": "f3.txt"})),
        ],
        vec![text_chunk("Read ONE, TWO, THREE.")],
    ]);
    let mut h = Harness::start(&dir, &model, None, &[]);
    h.init("primary");
    let (end, _) = h.run_prompt("n1", "read all three", false, |_, _| APPROVE);
    assert_eq!(end, TurnEnd::Done);

    let reqs = model.requests();
    assert_tool_pairing_valid(&reqs[1]);
    let body = reqs[1]["messages"].to_string();
    assert!(body.contains("ONE") && body.contains("TWO") && body.contains("THREE"));
}

// ---- Scenario 11: Permission denial recovery without crashing loop ----
fn eval_permission_denial_recovery() {
    let dir = temp_dir("deny-recovery");
    fs::write(dir.join("safe.txt"), "SAFE_DATA").unwrap();
    let model = MockModel::serve(vec![
        vec![call_chunk(
            0,
            "d1",
            "run",
            json!({"command": "rm -rf /tmp/nope"}),
        )],
        vec![call_chunk(0, "d2", "read", json!({"path": "safe.txt"}))],
        vec![text_chunk("Used safe read instead.")],
    ]);
    let mut h = Harness::start(&dir, &model, None, &[]);
    h.init("primary");
    let (end, _) = h.run_prompt("n1", "inspect safely", false, |_, target| {
        if target.contains("rm -rf") {
            "Deny"
        } else {
            APPROVE
        }
    });
    assert_eq!(end, TurnEnd::Done);
    let reqs = model.requests();
    assert_eq!(reqs.len(), 3);
    assert!(reqs[2]["messages"].to_string().contains("SAFE_DATA"));
}

// ---- Scenario 12: Step limit graceful wrap-up + check-before-finish early-stop guard ----
fn eval_step_limit_and_check_guard() {
    // 12a: step limit wrap-up
    let dir_a = temp_dir("step-limit");
    fs::write(dir_a.join("a.txt"), "alpha").unwrap();
    let model_a = MockModel::serve(vec![
        vec![call_chunk(0, "s1", "read", json!({"path": "a.txt"}))],
        // Wrap-up call has no tools and writes summary before TurnEnd::Limit.
        vec![text_chunk(
            "Progress so far: read a.txt, ready to continue.",
        )],
    ]);
    let mut ha = Harness::start(&dir_a, &model_a, None, &[]);
    ha.init("primary");
    ha.send(Op::StepLimit { steps: 1 });
    assert!(matches!(ha.next(), Event::Response { error: None, .. }));
    let (end_a, _) = ha.run_prompt("n1", "work", false, |_, _| APPROVE);
    assert_eq!(end_a, TurnEnd::Limit);

    // 12b: check-before-finish catches weak early answer, bot runs verification tool & passes!
    let dir_b = temp_dir("check-guard");
    fs::write(dir_b.join("app.py"), "print('OK')").unwrap();
    let model_b = MockModel::serve(vec![
        vec![call_chunk(0, "c1", "read", json!({"path": "app.py"}))],
        vec![text_chunk("Looks fine.")],
        // Checker rejects early stop without running app.py:
        vec![text_chunk("FIX: You did not run app.py to verify output.")],
        // Bot runs app.py:
        vec![call_chunk(
            0,
            "c2",
            "run",
            json!({"command": "python3 app.py"}),
        )],
        vec![text_chunk("Verified: python3 app.py printed OK.")],
        // Second check passes:
        vec![text_chunk("OK")],
    ]);
    let mut hb = Harness::start(&dir_b, &model_b, None, &[]);
    hb.init("primary");
    let (end_b, events_b) = hb.run_prompt("n1", "verify app.py", true, |_, _| APPROVE);
    assert_eq!(end_b, TurnEnd::Done);
    let verdicts: Vec<CheckResult> = events_b
        .iter()
        .filter_map(|e| match e {
            Event::Checked { result, .. } => Some(*result),
            _ => None,
        })
        .collect();
    assert_eq!(verdicts, vec![CheckResult::Failed, CheckResult::Passed]);
}

/// 13. Atomic multi-edit (`edits[]`) + full output spill file recovery on >64 KiB `run`.
fn eval_multi_edit_and_spill_file() {
    let dir = temp_dir("multi-edit-spill");
    fs::write(dir.join("mod.py"), "A = 1\nB = 2\nC = 3\n").unwrap();

    let model = MockModel::serve(vec![
        // Round 1: failing atomic batch (edit #2 misses) must leave file untouched
        vec![call_chunk(
            0,
            "c1",
            "edit",
            json!({
                "path": "mod.py",
                "edits": [
                    {"old": "A = 1", "new": "A = 10"},
                    {"old": "Z = 99", "new": "Z = 0"}
                ]
            }),
        )],
        // Round 2: valid atomic batch updates A and C together
        vec![call_chunk(
            0,
            "c2",
            "edit",
            json!({
                "path": "mod.py",
                "edits": [
                    {"old": "A = 1", "new": "A = 10"},
                    {"old": "C = 3", "new": "C = 30"}
                ]
            }),
        )],
        // Round 3: giant `run` output (>100 KiB) with hidden needle in the dropped middle
        vec![call_chunk(
            0,
            "c3",
            "run",
            json!({"command": "python3 -c 'print(\"H\"*60000); print(\"MIDDLE_SPILL_NEEDLE_881\"); print(\"T\"*60000)'"}),
        )],
        vec![text_chunk("Multi-edit applied and spill file recorded.")],
    ]);

    let mut h = Harness::start(&dir, &model, None, &[]);
    h.init("primary");
    let (end, events) = h.run_prompt("n1", "batch edit and big run", false, |_, _| APPROVE);
    assert_eq!(end, TurnEnd::Done);
    assert_eq!(
        fs::read_to_string(dir.join("mod.py")).unwrap(),
        "A = 10\nB = 2\nC = 30\n"
    );
    // Find spill path in ToolEnd of c3 and verify the needle is intact on disk.
    let c3_out = events
        .iter()
        .find_map(|e| match e {
            Event::ToolEnd { call, output, .. } if call == "c3" => Some(output.clone()),
            _ => None,
        })
        .expect("missing c3 ToolEnd");
    assert!(c3_out.contains("full output saved to "), "got: {c3_out}");
    let after = c3_out.split("full output saved to ").nth(1).unwrap();
    let spill_path = after.split(" — ").next().unwrap().trim();
    let spilled = fs::read_to_string(spill_path).expect("spill file readable");
    assert!(spilled.contains("MIDDLE_SPILL_NEEDLE_881"));
    let _ = fs::remove_file(spill_path);
}

/// 14. `AGENTS.md` + `Date:` injected in system prompt, and HTTP 400 to `reasoning_effort` auto-recovers.
fn eval_effort_fallback_and_agents_md() {
    let dir = temp_dir("effort-agents");
    fs::write(
        dir.join("AGENTS.md"),
        "RULE_FROM_AGENTS_MD: always run tests before reporting done.\n",
    )
    .unwrap();

    // First request includes `reasoning_effort` -> 400; retry drops `reasoning_effort` -> 200.
    let model = MockModel::raw(vec![
        http_err("400 Bad Request", "unsupported parameter: reasoning_effort"),
        sse_body(vec![text_chunk("Recovered without reasoning_effort.")]),
    ]);
    let mut h = Harness::start(&dir, &model, None, &[]);
    h.send(Op::Start {
        bot: "eval-effort".into(),
    });
    h.send(Op::SetModel {
        model: "local-llm".into(),
        effort: Some("high".into()),
    });
    let (end, _) = h.run_prompt("n1", "hello", false, |_, _| APPROVE);
    assert_eq!(end, TurnEnd::Done);

    let reqs = model.requests.lock().unwrap();
    assert_eq!(reqs.len(), 2, "expected 1 failed effort call + 1 retry");
    assert_eq!(reqs[0]["reasoning_effort"], "high");
    assert!(reqs[1].get("reasoning_effort").is_none());
    let sys = reqs[1]["messages"][0]["content"].as_str().unwrap();
    assert!(sys.contains("Date: "), "missing Date header: {sys}");
    assert!(
        sys.contains("RULE_FROM_AGENTS_MD"),
        "missing AGENTS.md content: {sys}"
    );
}

#[test]
fn agentcore_harness_scorecard() {
    let cases: [(&str, fn()); 14] = [
        ("01_consecutive_doom_loop", eval_consecutive_doom_loop),
        ("02_oscillating_doom_loop", eval_oscillating_doom_loop),
        ("03_multi_cycle_compaction", eval_multi_cycle_compaction),
        (
            "04_reactive_overflow_compaction",
            eval_reactive_overflow_compaction,
        ),
        ("05_edit_resilience_and_undo", eval_edit_resilience),
        ("06_giant_and_binary_output", eval_giant_and_binary_output),
        ("07_mid_turn_fallback_failover", eval_mid_turn_fallback),
        ("08_abort_mid_batch_and_resume", eval_abort_mid_batch_resume),
        ("09_late_steer_intercept", eval_late_steer_intercept),
        (
            "10_parallel_and_unnamed_calls",
            eval_parallel_and_unnamed_calls,
        ),
        (
            "11_permission_denial_recovery",
            eval_permission_denial_recovery,
        ),
        (
            "12_step_limit_and_check_guard",
            eval_step_limit_and_check_guard,
        ),
        (
            "13_multi_edit_atomic_and_spill",
            eval_multi_edit_and_spill_file,
        ),
        (
            "14_effort_fallback_and_agents_md",
            eval_effort_fallback_and_agents_md,
        ),
    ];
    let started = Instant::now();
    let mut lines = Vec::with_capacity(cases.len());
    for (name, run) in cases {
        let t0 = Instant::now();
        run();
        lines.push(format!(
            "| {name:<34} | PASS | {:>5} ms |",
            t0.elapsed().as_millis()
        ));
    }
    eprintln!(
        "\n=== AgentCore Harness Scorecard ({}/{} PASS in {} ms) ===\n{}\n",
        lines.len(),
        cases.len(),
        started.elapsed().as_millis(),
        lines.join("\n")
    );
}
