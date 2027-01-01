//! Fast, deterministic adversarial SSE corpus tests against the real `agentcore`
//! binary over stdin/stdout + a local loopback mock HTTP server.
//!
//! Covers split multi-byte UTF-8 across TCP writes, bare CR / mixed CRLF, malformed
//! JSON in `data:`, huge/negative/missing `tool_calls[].index` and `id`, nested and
//! unclosed `<think>` tags, truncated mid-stream EOF, invalid UTF-8 bytes, empty
//! bodies, and 500+ seeded adversarial SSE lines across Chat, Responses, and
//! Anthropic streaming protocols.

use proto::{Event, MAX_EVENT_FRAME, MAX_OP_FRAME, Op, Request, TurnEnd};
use serde_json::{Value, json};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

const WAIT: Duration = Duration::from_secs(10);

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(if seed == 0 {
            0x9e37_79b9_7f4a_7c15
        } else {
            seed
        })
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    fn next_usize(&mut self, bound: usize) -> usize {
        (self.next_u64() as usize) % bound
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.next_usize(items.len())]
    }
}

#[derive(Clone, Copy)]
enum ApiKind {
    Chat,
    Responses,
    Anthropic,
}

impl ApiKind {
    fn tag(self) -> Option<String> {
        match self {
            ApiKind::Chat => None,
            ApiKind::Responses => Some("responses".into()),
            ApiKind::Anthropic => Some("anthropic".into()),
        }
    }

    fn tool_followup_sse(self) -> &'static [u8] {
        match self {
            ApiKind::Chat => {
                b"data: {\"choices\":[{\"delta\":{\"content\":\"tool-done\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n"
            }
            ApiKind::Responses => {
                b"data: {\"type\":\"response.output_text.delta\",\"delta\":\"tool-done\"}\n\ndata: {\"type\":\"response.completed\",\"response\":{}}\n\n"
            }
            ApiKind::Anthropic => {
                b"data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"tool-done\"}}\n\ndata: {\"type\":\"message_stop\"}\n\n"
            }
        }
    }
}

#[derive(Clone)]
struct MockReply {
    api: ApiKind,
    chunks: Vec<Vec<u8>>,
}

impl MockReply {
    fn single(api: ApiKind, body: impl Into<Vec<u8>>) -> Self {
        Self {
            api,
            chunks: vec![body.into()],
        }
    }
}

struct MockServer {
    addr: SocketAddr,
    url: String,
    active: Arc<Mutex<MockReply>>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

fn is_tool_followup(body: &[u8]) -> bool {
    let Ok(val) = serde_json::from_slice::<Value>(body) else {
        return false;
    };
    if let Some(last) = val["messages"].as_array().and_then(|m| m.last()) {
        if last["role"].as_str() == Some("tool") {
            return true;
        }
        if last["content"].as_array().is_some_and(|parts| {
            parts
                .iter()
                .any(|p| p["type"].as_str() == Some("tool_result"))
        }) {
            return true;
        }
    }
    val["input"]
        .as_array()
        .and_then(|arr| arr.last())
        .is_some_and(|item| item["type"].as_str() == Some("function_call_output"))
}

impl MockServer {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let url = format!("http://{addr}/v1");
        let active = Arc::new(Mutex::new(MockReply::single(
            ApiKind::Chat,
            b"data: [DONE]\n\n".to_vec(),
        )));
        let stop = Arc::new(AtomicBool::new(false));
        let active_bg = active.clone();
        let stop_bg = stop.clone();

        let handle = thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                if stop_bg.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(cloned) = stream.try_clone() else {
                    continue;
                };
                let mut reader = BufReader::new(cloned);
                let mut length = 0usize;
                loop {
                    let mut line = String::new();
                    match reader.read_line(&mut line) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {
                            if line == "\r\n" || line == "\n" {
                                break;
                            }
                            if let Some(v) =
                                line.to_ascii_lowercase().strip_prefix("content-length:")
                            {
                                length = v.trim().parse().unwrap_or(0);
                            }
                        }
                    }
                }
                let mut body = vec![0u8; length];
                if length > 0 && reader.read_exact(&mut body).is_err() {
                    continue;
                }

                let reply = active_bg.lock().unwrap().clone();
                let head = b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n";
                if stream.write_all(head).is_err() {
                    continue;
                }
                if is_tool_followup(&body) {
                    let _ = stream.write_all(reply.api.tool_followup_sse());
                    let _ = stream.flush();
                } else {
                    for chunk in &reply.chunks {
                        if stream.write_all(chunk).is_err() {
                            break;
                        }
                        let _ = stream.flush();
                    }
                }
            }
        });

        Self {
            addr,
            url,
            active,
            stop,
            handle: Some(handle),
        }
    }

    fn set(&self, reply: MockReply) {
        *self.active.lock().unwrap() = reply;
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(self.addr);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("agentcore-fuzz-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Engine {
    child: Child,
    input: Arc<Mutex<ChildStdin>>,
    events: Receiver<Event>,
    api: Arc<Mutex<Option<String>>>,
    next_id: u32,
}

impl Engine {
    fn start(dir: &Path, model_url: &str) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentcore"))
            .current_dir(dir)
            .env_remove("BATE_MODEL_API_KEY")
            .env_remove("BATE_MODEL")
            .env_remove("BATE_MODEL_CONTEXT")
            .env("BATE_MODEL_RETRY_MS", "1")
            .env("BATE_MODEL_IDLE_MS", "3000")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let input = Arc::new(Mutex::new(child.stdin.take().unwrap()));
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let (tx, events) = mpsc::channel();
        let api = Arc::new(Mutex::new(None::<String>));
        let loop_input = input.clone();
        let loop_api = api.clone();
        let url = model_url.to_owned();

        thread::spawn(move || {
            let mut buf = Vec::new();
            while let Ok(Some(event)) =
                proto::read_frame::<Event>(&mut output, MAX_EVENT_FRAME, &mut buf)
            {
                if let Event::Response { ref id, .. } = event
                    && (id == "auto-tok" || id == "auto-deny")
                {
                    continue;
                }
                if let Event::Token { ref request, .. } = event {
                    let op = Request {
                        id: "auto-tok".into(),
                        op: Op::Token {
                            request: request.clone(),
                            url: Some(url.clone()),
                            key: None,
                            api: loop_api.lock().unwrap().clone(),
                            model: None,
                            context: None,
                            checker: None,
                            error: None,
                        },
                    };
                    let _ = proto::write_frame(&mut *loop_input.lock().unwrap(), &op, MAX_OP_FRAME);
                    continue;
                }
                if let Event::Question { ref question, .. } = event {
                    let op = Request {
                        id: "auto-deny".into(),
                        op: Op::Answer {
                            question: question.clone(),
                            choice: "Deny".into(),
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

        let engine = Self {
            child,
            input,
            events,
            api,
            next_id: 0,
        };
        assert_eq!(
            engine.next(),
            Event::Ready {
                protocol: proto::PROTOCOL
            }
        );
        engine
    }

    fn set_api(&self, kind: ApiKind) {
        *self.api.lock().unwrap() = kind.tag();
    }

    fn next(&self) -> Event {
        self.events
            .recv_timeout(WAIT)
            .expect("agentcore event before timeout")
    }

    fn request(&mut self, op: Op) -> Option<String> {
        self.next_id += 1;
        let id = self.next_id.to_string();
        proto::write_frame(
            &mut *self.input.lock().unwrap(),
            &Request { id: id.clone(), op },
            MAX_OP_FRAME,
        )
        .unwrap();
        match self.next() {
            Event::Response { id: got, error } if got == id => error,
            other => panic!("expected response to {id}, got {other:?}"),
        }
    }

    fn start_session(&mut self) {
        assert_eq!(self.request(Op::Start { bot: "b1".into() }), None);
        assert!(matches!(self.next(), Event::Session { .. }));
        assert_eq!(
            self.request(Op::SetModel {
                model: "fuzz-model".into(),
                effort: None,
            }),
            None
        );
        assert_eq!(self.request(Op::StepLimit { steps: 2 }), None);
    }

    fn run_turn(&mut self, nonce: &str, text: &str) -> (Vec<Event>, TurnEnd) {
        let op = Op::Prompt {
            nonce: nonce.into(),
            text: text.into(),
            check: false,
            check_back: false,
            routine: false,
            mode: proto::TurnMode::Act,
            ephemeral: false,
            output_schema: None,
            pictures: proto::pictures::Maker::Nobody,
            search: proto::sources::Searcher::Nobody,
        };
        assert_eq!(self.request(op), None);
        assert_eq!(
            self.next(),
            Event::TurnStart {
                nonce: nonce.into()
            }
        );
        let mut seen = Vec::new();
        loop {
            let ev = self.next();
            let done = match &ev {
                Event::TurnEnd { reason, .. } => Some(*reason),
                _ => None,
            };
            seen.push(ev);
            if let Some(reason) = done {
                return (seen, reason);
            }
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn collect_text(events: &[Event]) -> String {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Text { delta } => Some(delta.as_str()),
            _ => None,
        })
        .collect()
}

fn seeded_noise_lines(seed: u64, count: usize, valid_json_only: bool) -> String {
    const VALID_SHAPES: &[&str] = &[
        "null",
        "42",
        "-1",
        "true",
        "\"str\"",
        "[]",
        "{}",
        r#"{"choices":null}"#,
        r#"{"choices":"not-array"}"#,
        r#"{"choices":[null,123,"x"]}"#,
        r#"{"choices":[{"delta":null}]}"#,
        r#"{"choices":[{"delta":{"content":123,"reasoning_content":[],"tool_calls":"bad"}}]}"#,
        r#"{"choices":[{"delta":{"tool_calls":null}}]}"#,
        r#"{"type":"unknown.event","index":18446744073709551615,"delta":null}"#,
        r#"{"type":"content_block_delta","index":99999999999,"delta":{"type":"input_json_delta","partial_json":"{}"}}"#,
        r#"{"type":"content_block_delta","index":-1,"delta":{"type":"thinking_delta","thinking":123}}"#,
        r#"{"type":"content_block_start","index":18446744073709551615,"content_block":{"type":"redacted_thinking","data":null}}"#,
        r#"{"type":"content_block_stop","index":424242}"#,
        r#"{"type":"response.output_item.done","item":{"type":"web_search_call","id":"","action":{},"status":"failed"}}"#,
        r#"{"type":"response.output_item.done","item":{"type":"reasoning","encrypted_content":""}}"#,
        r#"{"type":"message_start","message":{"usage":"invalid"}}"#,
        r#"{"type":"message_delta","delta":{},"usage":{"output_tokens":"bad"}}"#,
    ];
    const BROKEN_LINES: &[&str] = &[
        "data: {broken",
        "data: [1, 2",
        "data: \"unterminated",
        "data: ",
        "data:\r",
        ": keepalive comment",
        "event: custom",
        "id: 99999999999999999999",
        "retry: not-a-number",
        "\r",
        "garbage without prefix",
    ];
    let mut rng = Rng::new(seed);
    let mut out = String::new();
    for _ in 0..count {
        if valid_json_only || rng.next_usize(3) != 0 {
            let payload = *rng.pick(VALID_SHAPES);
            let sep = if rng.next_usize(2) == 0 {
                "\n\n"
            } else {
                "\r\n\r\n"
            };
            out.push_str("data: ");
            out.push_str(payload);
            out.push_str(sep);
        } else {
            let line = *rng.pick(BROKEN_LINES);
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

#[test]
fn adversarial_sse_corpus_never_panics_and_terminates_cleanly() {
    let dir = TempDir::new("sse");
    let server = MockServer::start();
    let mut engine = Engine::start(dir.path(), &server.url);
    engine.start_session();

    // 1. Split multi-byte UTF-8 across tiny 2-byte TCP writes.
    let utf8_text = "café 日本語 🚀 — \u{202E}end";
    let sse = format!(
        "data: {}\n\ndata: [DONE]\n\n",
        json!({"choices": [{"delta": {"content": utf8_text}, "finish_reason": "stop"}]})
    );
    let tiny_chunks: Vec<Vec<u8>> = sse.as_bytes().chunks(2).map(ToOwned::to_owned).collect();
    engine.set_api(ApiKind::Chat);
    server.set(MockReply {
        api: ApiKind::Chat,
        chunks: tiny_chunks,
    });
    let (events, reason) = engine.run_turn("c-utf8", "case-utf8");
    assert_eq!(reason, TurnEnd::Done);
    assert_eq!(collect_text(&events), utf8_text);

    // 2. Bare CR, mixed CRLF/LF, SSE comments, and whitespace after `data:`.
    server.set(MockReply::single(
        ApiKind::Chat,
        b":comment\r\r\nevent: message\r\nid: 1\r\ndata:    {\"choices\":[{\"delta\":{\"content\":\"cr-ok\"}}]}\r\n\ndata:\t[DONE]\r\n".to_vec(),
    ));
    let (events, reason) = engine.run_turn("c-cr", "case-cr");
    assert_eq!(reason, TurnEnd::Done);
    assert_eq!(collect_text(&events), "cr-ok");

    // 3. Huge `tool_calls[].index`, missing `id`/`index`, colliding indices, negative index, broken args.
    let hostile_tools = [
        json!({"choices":[{"delta":{"tool_calls":[{"index": u64::MAX, "id": "", "function": {"name": "fuzz_noop_a", "arguments": "{\"x\":"}}]}}]}),
        json!({"choices":[{"delta":{"tool_calls":[{"index": u64::MAX, "function": {"arguments": "1}"}}]}}]}),
        json!({"choices":[{"delta":{"tool_calls":[{"function": {"name": "fuzz_noop_b", "arguments": "{broken"}}]}}]}),
        json!({"choices":[{"delta":{"tool_calls":[{"index": 0, "id": "call_a", "function": {"name": "fuzz_noop_c", "arguments": "{}"}}]}}]}),
        json!({"choices":[{"delta":{"tool_calls":[{"index": 0, "id": "call_b", "function": {"name": "fuzz_noop_d", "arguments": "{}"}}]}}]}),
        json!({"choices":[{"delta":{"tool_calls":[{"index": -5, "id": "call_neg", "function": {"name": "fuzz_noop_e", "arguments": "{}"}}]}}]}),
        json!({"choices":[{"delta":{"tool_calls":[null, 1, {}, {"index": "bad", "id": 99, "function": null}]}}]}),
    ];
    let mut tool_stream = String::new();
    for chunk in hostile_tools {
        tool_stream.push_str(&format!("data: {chunk}\n\n"));
    }
    tool_stream.push_str("data: [DONE]\n\n");
    server.set(MockReply::single(ApiKind::Chat, tool_stream));
    let (events, reason) = engine.run_turn("c-tools", "case-tools");
    assert_eq!(reason, TurnEnd::Done);
    let tool_ends = events
        .iter()
        .filter(|e| matches!(e, Event::ToolEnd { .. }))
        .count();
    assert!(
        tool_ends >= 4,
        "expected all hostile tool calls to finish cleanly, got {tool_ends}"
    );
    assert_eq!(collect_text(&events), "tool-done");

    // 4. Nested / unclosed `<think>` tags plus `reasoning_content` / `reasoning` fields.
    let think_stream = format!(
        "data: {}\n\ndata: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
        json!({"choices":[{"delta":{"reasoning_content":"plan \u{202E}","content":"<think>outer <think>inner</think> unclosed <think>"}}]}),
        json!({"choices":[{"delta":{"reasoning":"second","content":"</think>visible"}}]}),
        json!({"choices":[{"delta":{},"finish_reason":"stop"}]})
    );
    server.set(MockReply::single(ApiKind::Chat, think_stream));
    let (events, reason) = engine.run_turn("c-think", "case-think");
    assert_eq!(reason, TurnEnd::Done);
    assert!(events.iter().any(|e| matches!(e, Event::Thinking { .. })));
    assert_eq!(
        collect_text(&events),
        "<think>outer <think>inner</think> unclosed <think></think>visible"
    );

    // 5. 120 seeded wrong-shape valid JSON frames inside a single Chat stream.
    let mut chat_noise = seeded_noise_lines(0x0483_A001, 120, true);
    chat_noise.push_str(
        "data: {\"choices\":[{\"delta\":{\"content\":\"chat-survived\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
    );
    server.set(MockReply::single(ApiKind::Chat, chat_noise));
    let (events, reason) = engine.run_turn("c-chat-noise", "case-chat-noise");
    assert_eq!(reason, TurnEnd::Done);
    assert_eq!(collect_text(&events), "chat-survived");

    // 6. Malformed JSON payloads in Chat `data:` (non-transient -> immediate `TurnEnd::Error`).
    let deep_arr = format!("data: {}{}\n\n", "[".repeat(512), "]".repeat(512));
    let deep_obj = format!("data: {}1{}\n\n", "{\"a\":".repeat(512), "}".repeat(512));
    let malformed_chat = [
        b"data: {broken\n\n".to_vec(),
        b"data: [1, 2\n\n".to_vec(),
        b"data: \"\n\n".to_vec(),
        b"data: \x00\n\n".to_vec(),
        b"data: \n\n".to_vec(),
        deep_arr.into_bytes(),
        deep_obj.into_bytes(),
        b"data: {\"error\":{\"message\":\"synthetic-upstream-error\"}}\n\n".to_vec(),
        b"data: {\"choices\":[{\"delta\":{\"content\":\"partial\"}}]}\n\ndata: {corrupt-mid\n\n"
            .to_vec(),
    ];
    for (idx, payload) in malformed_chat.into_iter().enumerate() {
        server.set(MockReply::single(ApiKind::Chat, payload));
        let (_, reason) = engine.run_turn(&format!("c-mal-{idx}"), "case-malformed");
        assert_eq!(
            reason,
            TurnEnd::Error,
            "malformed chat payload #{idx} must end cleanly with TurnEnd::Error"
        );
    }

    // 7. Truncated mid-stream EOF, invalid UTF-8 bytes, empty body, and `finish_reason: "length"`.
    let truncation_cases: &[(&str, &[u8])] = &[
        (
            "eof-after-text",
            b"data: {\"choices\":[{\"delta\":{\"content\":\"cut\"}}]}\n\n",
        ),
        (
            "invalid-utf8-mid",
            b"data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\ndata: \xff\xfe\x80\n\n",
        ),
        ("empty-body", b""),
        (
            "eof-before-text",
            b"data: {\"choices\":[{\"delta\":{}}]}\n\n",
        ),
        (
            "length-cut-off",
            b"data: {\"choices\":[{\"delta\":{\"content\":\"half\"},\"finish_reason\":\"length\"}]}\n\ndata: [DONE]\n\n",
        ),
    ];
    for &(label, payload) in truncation_cases {
        server.set(MockReply::single(ApiKind::Chat, payload.to_vec()));
        let (_, reason) = engine.run_turn(&format!("c-{label}"), label);
        assert_eq!(
            reason,
            TurnEnd::Error,
            "truncation case {label} must end cleanly with TurnEnd::Error"
        );
    }

    // 8. Responses API: 220 seeded adversarial/malformed/unknown SSE lines + completion, failure, and EOF.
    engine.set_api(ApiKind::Responses);
    engine.start_session();
    let mut resp_noise = seeded_noise_lines(0x0483_A002, 220, false);
    resp_noise.push_str(
        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"resp-ok\"}\n\n\
         data: {\"type\":\"response.completed\",\"response\":{\"usage\":{\"input_tokens\":10,\"output_tokens\":2}}}\n\n",
    );
    server.set(MockReply::single(ApiKind::Responses, resp_noise));
    let (events, reason) = engine.run_turn("c-resp-noise", "case-resp-noise");
    assert_eq!(reason, TurnEnd::Done);
    assert_eq!(collect_text(&events), "resp-ok");

    server.set(MockReply::single(
        ApiKind::Responses,
        b"data: {\"type\":\"response.failed\",\"response\":{\"error\":{\"code\":\"err\",\"message\":\"boom\"}}}\n\n".to_vec(),
    ));
    let (_, reason) = engine.run_turn("c-resp-fail", "case-resp-fail");
    assert_eq!(reason, TurnEnd::Error);

    server.set(MockReply::single(
        ApiKind::Responses,
        b"data: {\"type\":\"response.output_text.delta\",\"delta\":\"cut\"}\n\n".to_vec(),
    ));
    let (_, reason) = engine.run_turn("c-resp-eof", "case-resp-eof");
    assert_eq!(reason, TurnEnd::Error);

    // 9. Anthropic API: 220 seeded adversarial/malformed/out-of-order SSE lines + completion, error, and EOF.
    engine.set_api(ApiKind::Anthropic);
    engine.start_session();
    let mut anth_noise = seeded_noise_lines(0x0483_A003, 220, false);
    anth_noise.push_str(
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n\
         data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"anth-ok\"}}\n\n\
         data: {\"type\":\"message_stop\"}\n\n",
    );
    server.set(MockReply::single(ApiKind::Anthropic, anth_noise));
    let (events, reason) = engine.run_turn("c-anth-noise", "case-anth-noise");
    assert_eq!(reason, TurnEnd::Done);
    assert_eq!(collect_text(&events), "anth-ok");

    server.set(MockReply::single(
        ApiKind::Anthropic,
        b"data: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"busy\"}}\n\n".to_vec(),
    ));
    let (_, reason) = engine.run_turn("c-anth-err", "case-anth-err");
    assert_eq!(reason, TurnEnd::Error);

    server.set(MockReply::single(
        ApiKind::Anthropic,
        b"data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"cut\"}}\n\n".to_vec(),
    ));
    let (_, reason) = engine.run_turn("c-anth-eof", "case-anth-eof");
    assert_eq!(reason, TurnEnd::Error);

    // 10. Post-corpus liveness check and clean shutdown.
    engine.set_api(ApiKind::Chat);
    engine.start_session();
    server.set(MockReply::single(
        ApiKind::Chat,
        b"data: {\"choices\":[{\"delta\":{\"content\":\"still-alive\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n".to_vec(),
    ));
    let (events, reason) = engine.run_turn("c-alive", "liveness-check");
    assert_eq!(reason, TurnEnd::Done);
    assert_eq!(collect_text(&events), "still-alive");

    assert_eq!(engine.request(Op::Stop), None);
    let status = engine.child.wait().unwrap();
    assert!(status.success(), "agentcore did not exit cleanly: {status}");
}
