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

struct TempDir(PathBuf);

impl std::ops::Deref for TempDir {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for TempDir {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct TempFile(PathBuf);

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn temp_dir(label: &str) -> TempDir {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "bate-harness-eval-{}-{label}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    TempDir(dir)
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
        Self::start_api(dir, model, None, context, env)
    }

    fn start_api(
        dir: &Path,
        model: &MockModel,
        api: Option<&str>,
        context: Option<usize>,
        env: &[(&str, &str)],
    ) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentcore"))
            .current_dir(dir)
            .env_remove("BATE_MODEL_API_KEY")
            .env_remove("BATE_MODEL")
            .env_remove("BATE_MODEL_CONTEXT")
            .env("BATE_MODEL_RETRY_MS", "5")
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
        let api_owned = api.map(str::to_owned);
        thread::spawn(move || {
            let mut buf = Vec::new();
            while let Ok(Some(event)) =
                proto::read_frame::<Event>(&mut output, MAX_EVENT_FRAME, &mut buf)
            {
                if let Event::Response {
                    ref id,
                    error: None,
                } = event
                    && (id == "auto-tok" || id == "auto-keep")
                {
                    continue;
                }
                // A file is changed only once the service says its copy is stored.
                if let Event::Keep { ref operation, .. } = event {
                    let op = Request {
                        id: "auto-keep".into(),
                        op: Op::KeepResult {
                            operation: operation.clone(),
                            error: None,
                        },
                    };
                    let _ = proto::write_frame(&mut *loop_input.lock().unwrap(), &op, MAX_OP_FRAME);
                    continue;
                }
                if let Event::Token { ref request, .. } = event {
                    let op = Request {
                        id: "auto-tok".into(),
                        op: Op::Token {
                            request: request.clone(),
                            url: Some(model_url.clone()),
                            key: None,
                            api: api_owned.clone(),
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
            routine: false,
            mode: proto::TurnMode::Act,
            ephemeral: false,
            output_schema: None,
            pictures: proto::pictures::Maker::Nobody,
            search: proto::sources::Searcher::Nobody,
        });
        let mut seen = Vec::new();
        loop {
            let ev = self.next();
            match &ev {
                Event::Response { id, error: Some(e) } => panic!("op {id} failed: {e}"),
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
    // Context window 4000 tokens with default 8192 output reservation -> 25% floor input_room = 1000,
    // 70% threshold = 700 tokens; KEEP = 4 recent messages.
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
    let mut h = Harness::start(&dir, &model, Some(4000), &[]);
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
        routine: false,
        mode: proto::TurnMode::Act,
        ephemeral: false,
        output_schema: None,
        pictures: proto::pictures::Maker::Nobody,
        search: proto::sources::Searcher::Nobody,
    });
    // Wait for first question, then abort instead of answering.
    loop {
        match h.next() {
            Event::Response { id, error: Some(e) } => panic!("op {id} failed: {e}"),
            Event::Question { .. } => {
                h.send(Op::Abort);
                break;
            }
            _ => {}
        }
    }
    loop {
        match h.next() {
            Event::Response { id, error: Some(e) } => panic!("op {id} failed: {e}"),
            Event::TurnEnd { reason, .. } => {
                assert_eq!(reason, TurnEnd::Aborted);
                break;
            }
            _ => {}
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
        routine: false,
        mode: proto::TurnMode::Act,
        ephemeral: false,
        output_schema: None,
        pictures: proto::pictures::Maker::Nobody,
        search: proto::sources::Searcher::Nobody,
    });
    let mut steered = false;
    loop {
        match h.next() {
            Event::Response { id, error: Some(e) } => panic!("op {id} failed: {e}"),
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
    let _spill_guard = TempFile(PathBuf::from(spill_path));
    let spilled = fs::read_to_string(spill_path).expect("spill file readable");
    assert!(spilled.contains("MIDDLE_SPILL_NEEDLE_881"));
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

/// 15. OpenAI Responses streams reasoning summary deltas and replays encrypted reasoning items.
fn eval_responses_reasoning_replay_and_thinking() {
    let dir = temp_dir("responses-reasoning");
    fs::write(dir.join("note.txt"), "SECRET_42\n").unwrap();
    let responses_sse = |events: &[Value]| -> Vec<u8> {
        let mut body = String::new();
        for e in events {
            body.push_str(&format!(
                "event: {}\ndata: {e}\n\n",
                e["type"].as_str().unwrap()
            ));
        }
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .into_bytes()
    };
    let done = json!({"type": "response.completed", "response": {"status": "completed"}});
    let model = MockModel::raw(vec![
        responses_sse(&[
            json!({"type": "response.reasoning_summary_text.delta", "delta": "Inspecting note.txt"}),
            json!({
                "type": "response.output_item.done",
                "item": {
                    "type": "reasoning",
                    "id": "rs_enc_1",
                    "summary": [{"type": "summary_text", "text": "Inspecting note.txt"}],
                    "encrypted_content": "gAAAAAB_ENCRYPTED_REASONING_TOKEN"
                }
            }),
            json!({
                "type": "response.output_item.done",
                "item": {
                    "type": "function_call",
                    "call_id": "fc_1",
                    "namespace": "bate",
                    "name": "read",
                    "arguments": "{\"path\":\"note.txt\"}"
                }
            }),
            done.clone(),
        ]),
        responses_sse(&[
            json!({"type": "response.output_text.delta", "delta": "Found SECRET_42."}),
            done,
        ]),
    ]);
    let mut h = Harness::start_api(&dir, &model, Some("responses"), None, &[]);
    h.send(Op::Start {
        bot: "eval-resp".into(),
    });
    h.send(Op::SetModel {
        model: "gpt-5.6-luna".into(),
        effort: Some("medium".into()),
    });
    let (end, events) = h.run_prompt("n1", "read note.txt", false, |_, _| APPROVE);
    assert_eq!(end, TurnEnd::Done);

    let thoughts: String = events
        .iter()
        .filter_map(|e| match e {
            Event::Thinking { delta } => Some(delta.as_str()),
            _ => None,
        })
        .collect();
    assert!(
        thoughts.contains("Inspecting note.txt"),
        "missing Responses thinking delta: {thoughts}"
    );

    let reqs = model.requests();
    assert_eq!(reqs.len(), 2);
    assert_eq!(
        reqs[0]["reasoning"],
        json!({"effort": "medium", "summary": "auto"})
    );
    assert_eq!(reqs[0]["include"], json!(["reasoning.encrypted_content"]));
    let r2_input = reqs[1]["input"].as_array().unwrap();
    let reasoning_pos = r2_input
        .iter()
        .position(|it| {
            it["type"] == "reasoning"
                && it["encrypted_content"] == "gAAAAAB_ENCRYPTED_REASONING_TOKEN"
        })
        .expect("encrypted reasoning item must be replayed on round 2");
    let fc_pos = r2_input
        .iter()
        .position(|it| it["type"] == "function_call" && it["call_id"] == "fc_1")
        .expect("function_call item missing");
    assert!(
        reasoning_pos < fc_pos,
        "reasoning item must precede function_call in input"
    );
}

/// 16. Anthropic extended thinking preserves signed + redacted blocks and sets 3 cache breakpoints.
fn eval_anthropic_thinking_signature_and_cache() {
    let dir = temp_dir("anthropic-thinking");
    fs::write(dir.join("data.txt"), "ALPHA_99\n").unwrap();
    let anthropic_sse = |events: &[Value]| -> Vec<u8> {
        let mut body = String::new();
        for e in events {
            body.push_str(&format!(
                "event: {}\ndata: {e}\n\n",
                e["type"].as_str().unwrap()
            ));
        }
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .into_bytes()
    };
    let model = MockModel::raw(vec![
        anthropic_sse(&[
            json!({"type": "message_start", "message": {"usage": {"input_tokens": 50, "cache_creation_input_tokens": 100, "cache_read_input_tokens": 0, "output_tokens": 1}}}),
            json!({"type": "content_block_start", "index": 0, "content_block": {"type": "thinking", "thinking": ""}}),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "thinking_delta", "thinking": "Need to read data.txt"}}),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "signature_delta", "signature": "sig_part1_"}}),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "signature_delta", "signature": "part2"}}),
            json!({"type": "content_block_stop", "index": 0}),
            json!({"type": "content_block_start", "index": 1, "content_block": {"type": "redacted_thinking", "data": "REDACT_BLOB"}}),
            json!({"type": "content_block_stop", "index": 1}),
            json!({"type": "content_block_start", "index": 2, "content_block": {"type": "tool_use", "id": "tu_1", "name": "read", "input": {}}}),
            json!({"type": "content_block_delta", "index": 2, "delta": {"type": "input_json_delta", "partial_json": "{\"path\":\"data.txt\"}"}}),
            json!({"type": "content_block_stop", "index": 2}),
            json!({"type": "message_delta", "delta": {"stop_reason": "tool_use"}, "usage": {"output_tokens": 40}}),
            json!({"type": "message_stop"}),
        ]),
        anthropic_sse(&[
            json!({"type": "message_start", "message": {"usage": {"input_tokens": 20, "cache_creation_input_tokens": 0, "cache_read_input_tokens": 150, "output_tokens": 1}}}),
            json!({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}}),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "Got ALPHA_99."}}),
            json!({"type": "content_block_stop", "index": 0}),
            json!({"type": "message_delta", "delta": {"stop_reason": "end_turn"}, "usage": {"output_tokens": 12}}),
            json!({"type": "message_stop"}),
        ]),
    ]);
    let mut h = Harness::start_api(&dir, &model, Some("anthropic"), None, &[]);
    h.send(Op::Start {
        bot: "eval-anth".into(),
    });
    h.send(Op::SetModel {
        model: "claude-sonnet-4-5".into(),
        effort: Some("medium".into()),
    });
    let (end, events) = h.run_prompt("n1", "read data.txt", false, |_, _| APPROVE);
    assert_eq!(end, TurnEnd::Done);

    let thoughts: String = events
        .iter()
        .filter_map(|e| match e {
            Event::Thinking { delta } => Some(delta.as_str()),
            _ => None,
        })
        .collect();
    assert!(thoughts.contains("Need to read data.txt"));

    let reqs = model.requests();
    assert_eq!(reqs.len(), 2);
    assert_eq!(reqs[0]["thinking"]["budget_tokens"], 4096);
    // 3 prompt cache breakpoints: system, last tool, last message block
    assert_eq!(reqs[0]["system"][0]["cache_control"]["type"], "ephemeral");
    assert_eq!(
        reqs[0]["tools"].as_array().unwrap().last().unwrap()["cache_control"]["type"],
        "ephemeral"
    );
    assert_eq!(
        reqs[0]["messages"][0]["content"][0]["cache_control"]["type"],
        "ephemeral"
    );

    // Round 2 replays signed thinking + redacted_thinking before tool_use, and caches tail tool_result
    let r2_msgs = reqs[1]["messages"].as_array().unwrap();
    let asst_blocks = r2_msgs[1]["content"].as_array().unwrap();
    assert_eq!(
        asst_blocks[0],
        json!({"type": "thinking", "thinking": "Need to read data.txt", "signature": "sig_part1_part2"})
    );
    assert_eq!(
        asst_blocks[1],
        json!({"type": "redacted_thinking", "data": "REDACT_BLOB"})
    );
    assert_eq!(asst_blocks[2]["type"], "tool_use");
    let last_user_blocks = r2_msgs.last().unwrap()["content"].as_array().unwrap();
    assert_eq!(
        last_user_blocks.last().unwrap()["cache_control"]["type"],
        "ephemeral"
    );
}

/// 17. Multimodal `read` on a PNG image sends vision parts cleanly + indent-shifted fuzzy `edit`.
fn eval_multimodal_read_image_and_fuzzy_edit() {
    let dir = temp_dir("multimodal-fuzzy");
    // Minimal valid 1x1 PNG bytes (header + IHDR 1x1 + minimal IEND)
    let mut png = Vec::new();
    png.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
    png.extend_from_slice(&[0, 0, 0, 13, b'I', b'H', b'D', b'R']);
    png.extend_from_slice(&1u32.to_be_bytes()); // width = 1
    png.extend_from_slice(&1u32.to_be_bytes()); // height = 1
    png.extend_from_slice(&[8, 2, 0, 0, 0, 0, 0, 0, 0]); // bit depth, color, crc
    fs::write(dir.join("pixel.png"), &png).unwrap();
    fs::write(
        dir.join("app.py"),
        "def run():\n    x = 1\n    return x + 1\n",
    )
    .unwrap();

    let model = MockModel::serve(vec![
        vec![
            call_chunk(0, "img1", "read", json!({"path": "pixel.png"})),
            // 2-space indented `old` matching 4-space indented file via Stage-3 fuzzy edit
            call_chunk(
                1,
                "ed1",
                "edit",
                json!({
                    "path": "app.py",
                    "old": "  x = 1\n  return x + 1",
                    "new": "  x = 42\n  return x + 1"
                }),
            ),
        ],
        vec![text_chunk("Saw the 1x1 PNG and updated app.py.")],
    ]);
    let mut h = Harness::start(&dir, &model, None, &[]);
    h.init("vision-model");
    let (end, events) = h.run_prompt("n1", "inspect image and fix app.py", false, |_, _| APPROVE);
    assert_eq!(end, TurnEnd::Done);

    // UI ToolEnd gets clean human summary, not base64 noise.
    let img_out = events
        .iter()
        .find_map(|e| match e {
            Event::ToolEnd { call, output, .. } if call == "img1" => Some(output.clone()),
            _ => None,
        })
        .expect("missing img1 ToolEnd");
    assert!(
        img_out.contains("image/png, 1x1") && !img_out.contains("iVBOR"),
        "unexpected ToolEnd output: {img_out}"
    );

    // Model round 2 receives follow-up user vision message with data:image/png;base64,...
    let reqs = model.requests();
    let r2_msgs = reqs[1]["messages"].as_array().unwrap();
    let has_vision = r2_msgs.iter().any(|m| {
        m["role"] == "user"
            && m["content"].as_array().is_some_and(|parts| {
                parts.iter().any(|p| {
                    p["type"] == "image_url"
                        && p["image_url"]["url"]
                            .as_str()
                            .is_some_and(|u| u.starts_with("data:image/png;base64,iVBOR"))
                })
            })
    });
    assert!(
        has_vision,
        "vision image_url part missing in round 2: {r2_msgs:?}"
    );

    // Fuzzy edit re-indented cleanly back to 4 spaces!
    assert_eq!(
        fs::read_to_string(dir.join("app.py")).unwrap(),
        "def run():\n    x = 42\n    return x + 1\n"
    );
}

/// 18. `web_fetch` strips HTML scripts/styles cleanly and blocks loopback/private SSRF by default.
fn eval_web_fetch_html_and_ssrf_guard() {
    let html = "<!DOCTYPE html><html><head><style>body{color:red}</style><script>alert(1)</script></head><body><h1>Docs Header</h1><p>Hello &amp; welcome to Bate.</p></body></html>";
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let html_owned = html.to_owned();
    thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0u8; 2048];
            let _ = stream.read(&mut buf);
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html_owned}",
                html_owned.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });
    let page_url = format!("http://127.0.0.1:{port}/docs");

    // Part A: default env blocks loopback SSRF
    let dir_a = temp_dir("webfetch-ssrf");
    let model_a = MockModel::serve(vec![
        vec![call_chunk(0, "wf1", "web_fetch", json!({"url": page_url}))],
        vec![text_chunk("Blocked as expected.")],
    ]);
    let mut ha = Harness::start(&dir_a, &model_a, None, &[]);
    ha.init("primary");
    let (end_a, events_a) = ha.run_prompt("n1", "fetch local", false, |_, _| APPROVE);
    assert_eq!(end_a, TurnEnd::Done);
    let ssrf_err = events_a
        .iter()
        .find_map(|e| match e {
            Event::ToolEnd {
                call,
                output,
                is_error: true,
                ..
            } if call == "wf1" => Some(output.clone()),
            _ => None,
        })
        .expect("SSRF attempt should fail with error");
    assert!(
        ssrf_err.contains("refused to fetch non-public IP"),
        "unexpected SSRF error: {ssrf_err}"
    );

    // Part B: with BATE_WEB_FETCH_ALLOW_LOCAL=1, fetches HTML and strips tags/scripts/styles
    let dir_b = temp_dir("webfetch-ok");
    let model_b = MockModel::serve(vec![
        vec![call_chunk(0, "wf2", "web_fetch", json!({"url": page_url}))],
        vec![text_chunk("Fetched docs.")],
    ]);
    let mut hb = Harness::start(
        &dir_b,
        &model_b,
        None,
        &[("BATE_WEB_FETCH_ALLOW_LOCAL", "1")],
    );
    hb.init("primary");
    let (end_b, events_b) = hb.run_prompt("n1", "fetch docs", false, |_, _| APPROVE);
    assert_eq!(end_b, TurnEnd::Done);
    let fetched = events_b
        .iter()
        .find_map(|e| match e {
            Event::ToolEnd {
                call,
                output,
                is_error: false,
                ..
            } if call == "wf2" => Some(output.clone()),
            _ => None,
        })
        .expect("web_fetch should succeed");
    assert!(
        fetched.contains("Docs Header")
            && fetched.contains("Hello & welcome to Bate.")
            && !fetched.contains("alert(1)")
            && !fetched.contains("color:red"),
        "unexpected html_to_text output: {fetched}"
    );
}

/// 19. User-attached images under `Attached:` reach the model on Turn 1 (and path escape is blocked).
fn eval_user_attached_image_turn1_vision() {
    let parent = temp_dir("attached-vision-parent");
    let dir = parent.join("bot");
    fs::create_dir_all(dir.join("attachments")).unwrap();
    // Minimal valid 2x3 PNG bytes
    let mut png = Vec::new();
    png.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
    png.extend_from_slice(&[0, 0, 0, 13, b'I', b'H', b'D', b'R']);
    png.extend_from_slice(&2u32.to_be_bytes());
    png.extend_from_slice(&3u32.to_be_bytes());
    png.extend_from_slice(&[8, 2, 0, 0, 0, 0, 0, 0, 0]);
    fs::write(dir.join("attachments/shot.png"), &png).unwrap();
    // A second PNG outside the bot's working directory must NOT be attached.
    fs::write(parent.join("secret.png"), &png).unwrap();

    let model = MockModel::serve(vec![vec![text_chunk("I can see the screenshot!")]]);
    let mut h = Harness::start(&dir, &model, None, &[]);
    h.init("vision-model");
    let (end, _) = h.run_prompt(
        "n1",
        "What is in this screenshot?\n\nAttached:\n- attachments/shot.png\n- ../secret.png",
        false,
        |_, _| APPROVE,
    );
    assert_eq!(end, TurnEnd::Done);

    let reqs = model.requests();
    assert_eq!(
        reqs.len(),
        1,
        "should answer on Turn 1 with zero extra tool calls"
    );
    let user_msg = &reqs[0]["messages"][1];
    assert_eq!(user_msg["role"], "user");
    let parts = user_msg["content"]
        .as_array()
        .expect("multimodal content array");
    let image_parts: Vec<&Value> = parts.iter().filter(|p| p["type"] == "image_url").collect();
    assert_eq!(
        image_parts.len(),
        1,
        "expected exactly 1 in-workspace image (path escape must be skipped): {parts:?}"
    );
    assert!(
        image_parts[0]["image_url"]["url"]
            .as_str()
            .is_some_and(|u| u.starts_with("data:image/png;base64,iVBOR"))
    );
}

#[test]
fn agentcore_harness_scorecard() {
    let cases: [(&str, fn()); 19] = [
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
        (
            "15_responses_reasoning_and_replay",
            eval_responses_reasoning_replay_and_thinking,
        ),
        (
            "16_anthropic_thinking_and_cache",
            eval_anthropic_thinking_signature_and_cache,
        ),
        (
            "17_multimodal_read_and_fuzzy_edit",
            eval_multimodal_read_image_and_fuzzy_edit,
        ),
        (
            "18_web_fetch_html_and_ssrf_guard",
            eval_web_fetch_html_and_ssrf_guard,
        ),
        (
            "19_user_attached_image_turn1",
            eval_user_attached_image_turn1_vision,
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
