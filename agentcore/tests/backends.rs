//! Offline integration tests for `agentcore`'s native Anthropic Messages API
//! and direct headless CLI engine (`agentcore cli <claude|codex|pi|omp|opencode>`).

use proto::connectors::{Connector, Transport};
use proto::permissions::APPROVE;
use proto::{Event, MAX_EVENT_FRAME, MAX_OP_FRAME, Op, Request, TurnEnd};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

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

fn temp_dir(label: &str) -> TempDir {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("bate-backends-{}-{label}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    TempDir(dir)
}

struct EngineProc {
    child: Child,
    stdin: Option<ChildStdin>,
    events: Receiver<Event>,
    seq: u64,
}

impl EngineProc {
    fn start(bot_dir: &Path, work_dir: &Path, extra_args: &[&str]) -> Self {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_agentcore"));
        cmd.args(extra_args)
            .current_dir(bot_dir)
            .env("BATE_WORK_DIR", work_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        let mut child = cmd.spawn().unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let mut r = BufReader::new(stdout);
            let mut buf = Vec::new();
            while let Ok(Some(ev)) = proto::read_frame::<Event>(&mut r, MAX_EVENT_FRAME, &mut buf) {
                if tx.send(ev).is_err() {
                    break;
                }
            }
        });
        let mut eng = EngineProc {
            child,
            stdin: Some(stdin),
            events: rx,
            seq: 0,
        };
        assert!(matches!(eng.next_event(), Event::Ready { .. }));
        eng
    }

    fn send(&mut self, op: Op) {
        self.seq += 1;
        let req = Request {
            id: format!("r{}", self.seq),
            op,
        };
        proto::write_frame(self.stdin.as_mut().unwrap(), &req, MAX_OP_FRAME).unwrap();
    }

    /// Closes the engine's input, as a service that is gone does, and waits for it to exit.
    fn close(&mut self) {
        self.stdin = None;
        self.child.wait().unwrap();
    }

    fn next_event(&mut self) -> Event {
        self.events
            .recv_timeout(WAIT)
            .expect("timed out waiting for event")
    }
}

impl Drop for EngineProc {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn anthropic_sse(events: Vec<Value>) -> Vec<u8> {
    let mut body = String::new();
    for ev in events {
        let kind = ev["type"].as_str().unwrap_or("message");
        body.push_str(&format!("event: {kind}\ndata: {ev}\n\n"));
    }
    body.into_bytes()
}

#[test]
fn anthropic_native_tool_loop_and_headers() {
    let bot_dir = temp_dir("anthropic-bot");
    let work_dir = temp_dir("anthropic-work");
    fs::write(work_dir.join("note.txt"), "secret-code=4242\n").unwrap();

    let replies = vec![
        anthropic_sse(vec![
            json!({"type": "message_start", "message": {"usage": {"input_tokens": 100, "cache_creation_input_tokens": 20, "cache_read_input_tokens": 50, "output_tokens": 1}}}),
            json!({"type": "content_block_start", "index": 0, "content_block": {"type": "tool_use", "id": "toolu_01", "name": "read", "input": {}}}),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "input_json_delta", "partial_json": "{\"path\":\"note.txt\"}"}}),
            json!({"type": "message_delta", "delta": {"stop_reason": "tool_use"}, "usage": {"output_tokens": 18}}),
            json!({"type": "message_stop"}),
        ]),
        anthropic_sse(vec![
            json!({"type": "message_start", "message": {"usage": {"input_tokens": 140, "cache_read_input_tokens": 100, "output_tokens": 1}}}),
            json!({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}}),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "The code is 4242."}}),
            json!({"type": "message_delta", "delta": {"stop_reason": "end_turn"}, "usage": {"output_tokens": 10}}),
            json!({"type": "message_stop"}),
        ]),
    ];

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    type CapturedReq = (String, BTreeMap<String, String>, Value);
    let captured: Arc<Mutex<Vec<CapturedReq>>> = Arc::new(Mutex::new(Vec::new()));
    let cap_clone = captured.clone();
    thread::spawn(move || {
        for (stream, reply) in listener.incoming().zip(replies) {
            let Ok(mut stream) = stream else { break };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut req_line = String::new();
            let _ = reader.read_line(&mut req_line);
            let mut headers = BTreeMap::new();
            let mut length = 0usize;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                if let Some((k, v)) = line.split_once(':') {
                    let kl = k.trim().to_ascii_lowercase();
                    let vl = v.trim().to_owned();
                    if kl == "content-length" {
                        length = vl.parse().unwrap_or(0);
                    }
                    headers.insert(kl, vl);
                }
            }
            let mut raw = vec![0u8; length];
            let _ = reader.read_exact(&mut raw);
            let body: Value = serde_json::from_slice(&raw).unwrap_or(Value::Null);
            cap_clone
                .lock()
                .unwrap()
                .push((req_line.trim().to_owned(), headers, body));
            let resp = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                reply.len()
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.write_all(&reply);
        }
    });

    let mut eng = EngineProc::start(&bot_dir, &work_dir, &[]);
    eng.send(Op::Start {
        bot: "test-anthropic".into(),
    });
    eng.send(Op::SetModel {
        model: "claude-sonnet-4-5".into(),
        effort: None,
    });
    eng.send(Op::Prompt {
        text: "Read note.txt and tell me the code.".into(),
        nonce: "n1".into(),
        check: false,
        check_back: false,
        routine: false,
        mode: proto::TurnMode::Act,
        ephemeral: false,
        output_schema: None,
        pictures: proto::pictures::Maker::Nobody,
        search: proto::sources::Searcher::Nobody,
    });

    let mut final_text = String::new();
    let mut saw_tool_end = false;
    let mut saw_cached = false;
    loop {
        match eng.next_event() {
            Event::Response { id, error: Some(e) } => panic!("op {id} failed: {e}"),
            Event::Token { request, .. } => eng.send(Op::Token {
                request,
                url: Some(url.clone()),
                key: Some("sk-ant-test-key".into()),
                api: Some("anthropic".into()),
                model: Some("claude-sonnet-4-5".into()),
                context: Some(200_000),
                checker: None,
                error: None,
            }),
            Event::Question { question, .. } => eng.send(Op::Answer {
                question,
                choice: APPROVE.into(),
            }),
            Event::Text { delta } => final_text.push_str(&delta),
            Event::ToolEnd {
                is_error, output, ..
            } => {
                assert!(!is_error);
                assert!(output.contains("4242"));
                saw_tool_end = true;
            }
            Event::Usage { tokens, .. } => {
                if tokens.cached > 0 {
                    saw_cached = true;
                }
            }
            Event::TurnEnd { reason, error } => {
                assert_eq!(reason, TurnEnd::Done, "unexpected error: {error:?}");
                break;
            }
            _ => {}
        }
    }

    assert!(saw_tool_end);
    assert!(saw_cached);
    assert!(final_text.contains("4242"));

    let reqs = captured.lock().unwrap();
    assert_eq!(reqs.len(), 2);
    assert!(reqs[0].0.starts_with("POST /v1/messages "));
    assert_eq!(
        reqs[0].1.get("x-api-key").map(String::as_str),
        Some("sk-ant-test-key")
    );
    assert_eq!(
        reqs[0].1.get("anthropic-version").map(String::as_str),
        Some("2023-06-01")
    );
    assert!(reqs[0].2["system"].is_array());
    // Second request must contain the tool_result block in a user message.
    let msgs = reqs[1].2["messages"].as_array().unwrap();
    let last_msg = msgs.last().unwrap();
    assert_eq!(last_msg["role"], "user");
    assert_eq!(last_msg["content"][0]["type"], "tool_result");
    assert_eq!(last_msg["content"][0]["tool_use_id"], "toolu_01");
}

fn write_exec_script(path: &Path, content: &str) {
    fs::write(path, content).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

/// A stand-in for `codex app-server`: `turn` is what it does once a turn starts. As a thread
/// opens it tells what an earlier turn used. It keeps its arguments in `args.log` beside it and
/// what it was sent in `in.log`.
fn codex_script(turn: &str) -> String {
    r#"#!/bin/sh
printf '%s\n' "$*" >> "${0%/*}/args.log"
while IFS= read -r line; do
  printf '%s\n' "$line" >> "${0%/*}/in.log"
  case "$line" in
    *'"method":"initialize"'*) echo '{"id":1,"result":{}}' ;;
    *'"method":"thread/'*)
      echo '{"id":2,"result":{"thread":{"id":"thread-77"},"approvalPolicy":"untrusted","activePermissionProfile":{"id":"bate-asks"}}}'
      echo '{"method":"thread/tokenUsage/updated","params":{"threadId":"thread-77","turnId":"turn-0","tokenUsage":{"total":{"inputTokens":900},"last":{"inputTokens":900,"cachedInputTokens":800,"outputTokens":70}}}}' ;;
    *'"method":"turn/start"'*)
      echo '{"id":3,"result":{"turn":{"id":"turn-1"}}}'
TURN
      ;;
  esac
done
"#
    .replace("TURN", turn)
}

/// The same for `pi --mode rpc`, with the gate loaded.
fn pi_script(turn: &str) -> String {
    r#"#!/bin/sh
printf '%s\n' "$*" >> "${0%/*}/args.log"
while IFS= read -r line; do
  printf '%s\n' "$line" >> "${0%/*}/in.log"
  case "$line" in
    *'"type":"get_commands"'*)
      echo '{"type":"response","id":"gate","success":true,"data":{"commands":[{"name":"bate-gate"}]}}' ;;
    *'"type":"prompt"'*)
      echo '{"type":"response","id":"prompt","success":true,"data":{"disposition":"started"}}'
TURN
      ;;
  esac
done
"#
    .replace("TURN", turn)
}

/// The lines a stand-in was sent that name `what`.
fn sent_lines(dir: &Path, what: &str) -> Vec<Value> {
    (fs::read_to_string(dir.join("in.log")).unwrap().lines())
        .filter(|line| line.contains(what))
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn cli_engine_claude_stream_and_multi_turn_resume() {
    let bot_dir = temp_dir("cli-claude-bot");
    let work_dir = temp_dir("cli-claude-work");
    let fake = work_dir.join("fake-claude.sh");
    let args_log = work_dir.join("claude-args.log");

    write_exec_script(
        &fake,
        &format!(
            r#"#!/bin/sh
printf '%s\n' "$*" >> "{}"
echo '{{"type":"system","subtype":"init","session_id":"sess-test-1"}}'
echo '{{"type":"stream_event","event":{{"type":"content_block_delta","delta":{{"type":"text_delta","text":"Working..."}}}}}}'
echo '{{"type":"assistant","message":{{"content":[{{"type":"tool_use","id":"tu1","name":"Bash","input":{{"command":"echo ok"}}}}]}}}}'
echo '{{"type":"user","message":{{"content":[{{"type":"tool_result","tool_use_id":"tu1","content":"ok","is_error":false}}]}}}}'
echo '{{"type":"result","is_error":false,"session_id":"sess-test-1","usage":{{"input_tokens":100,"cache_read_input_tokens":25,"output_tokens":30}}}}'
"#,
            args_log.display()
        ),
    );

    let fake_str = fake.to_string_lossy().into_owned();
    let mut eng = EngineProc::start(&bot_dir, &work_dir, &["cli", "claude", &fake_str]);
    eng.send(Op::Connectors {
        connectors: vec![Connector {
            name: "demo".into(),
            enabled: true,
            oauth: false,
            client_id: None,
            signed_in: None,
            tool_filter: None,
            transport: Transport::Stdio {
                command: "echo".into(),
                args: vec!["hi".into()],
                env: BTreeMap::new(),
            },
        }],
    });
    eng.send(Op::Start {
        bot: "claude-bot".into(),
    });
    eng.send(Op::SetModel {
        model: "claude-sonnet-4-5".into(),
        effort: None,
    });

    // Turn 1
    eng.send(Op::Prompt {
        text: "first prompt".into(),
        nonce: "n1".into(),
        check: false,
        check_back: false,
        routine: false,
        mode: proto::TurnMode::Act,
        ephemeral: false,
        output_schema: None,
        pictures: proto::pictures::Maker::Nobody,
        search: proto::sources::Searcher::Nobody,
    });
    let mut got_text = String::new();
    let mut got_tool = false;
    let mut got_usage = false;
    loop {
        match eng.next_event() {
            Event::Response { id, error: Some(e) } => panic!("op {id} failed: {e}"),
            Event::Text { delta } => got_text.push_str(&delta),
            Event::ToolEnd { call, is_error, .. } => {
                assert_eq!(call, "tu1");
                assert!(!is_error);
                got_tool = true;
            }
            Event::Usage { tokens, .. } => {
                assert_eq!(tokens.input, 125);
                assert_eq!(tokens.cached, 25);
                assert_eq!(tokens.output, 30);
                got_usage = true;
            }
            Event::TurnEnd { reason, error } => {
                assert_eq!(reason, TurnEnd::Done, "error: {error:?}");
                break;
            }
            _ => {}
        }
    }
    assert_eq!(got_text, "Working...");
    assert!(got_tool && got_usage);

    // Turn 2: should pass --resume sess-test-1
    eng.send(Op::Prompt {
        text: "second prompt".into(),
        nonce: "n2".into(),
        check: false,
        check_back: false,
        routine: false,
        mode: proto::TurnMode::Act,
        ephemeral: false,
        output_schema: None,
        pictures: proto::pictures::Maker::Nobody,
        search: proto::sources::Searcher::Nobody,
    });
    loop {
        match eng.next_event() {
            Event::Response { id, error: Some(e) } => panic!("op {id} failed: {e}"),
            Event::TurnEnd { reason, error } => {
                assert_eq!(reason, TurnEnd::Done, "error: {error:?}");
                break;
            }
            _ => {}
        }
    }

    let log = fs::read_to_string(&args_log).unwrap();
    let lines: Vec<&str> = log.lines().collect();
    assert_eq!(lines.len(), 2);
    assert!(
        lines[0].contains("--mcp-config"),
        "missing --mcp-config: {}",
        lines[0]
    );
    assert!(lines[0].contains("--model claude-sonnet-4-5"));
    assert!(
        lines[1].contains("--resume sess-test-1"),
        "missing --resume: {}",
        lines[1]
    );
}

#[test]
fn cli_engine_codex_app_server_and_multi_turn_resume() {
    let bot_dir = temp_dir("cli-codex-bot");
    let work_dir = temp_dir("cli-codex-work");
    let fake = work_dir.join("fake-codex.sh");

    write_exec_script(
        &fake,
        &codex_script(
            r#"echo '{"method":"item/started","params":{"threadId":"thread-77","item":{"id":"cmd_1","type":"commandExecution","command":"ls"}}}'
echo '{"method":"item/completed","params":{"threadId":"thread-77","item":{"id":"cmd_1","type":"commandExecution","command":"ls","status":"completed","aggregatedOutput":"a.txt","exitCode":0}}}'
echo '{"method":"item/completed","params":{"threadId":"helper-1","item":{"id":"msg_h","type":"agentMessage","text":"A helper says this to its turn."}}}'
echo '{"method":"error","params":{"threadId":"helper-1","willRetry":false,"error":{"message":"the helper failed"}}}'
echo '{"method":"item/agentMessage/delta","params":{"threadId":"thread-77","itemId":"msg_1","delta":"Done "}}'
echo '{"method":"item/agentMessage/delta","params":{"threadId":"thread-77","itemId":"msg_1","delta":"checking."}}'
echo '{"method":"item/completed","params":{"threadId":"thread-77","item":{"id":"msg_1","type":"agentMessage","text":"Done checking."}}}'
echo '{"method":"item/completed","params":{"threadId":"thread-77","item":{"id":"msg_2","type":"agentMessage","text":" All fine."}}}'
for told in once again; do
  echo '{"method":"thread/tokenUsage/updated","params":{"threadId":"thread-77","turnId":"turn-1","tokenUsage":{"total":{"inputTokens":1200},"last":{"inputTokens":300,"cachedInputTokens":50,"outputTokens":20}}}}'
done
echo '{"method":"turn/completed","params":{"threadId":"thread-77","turn":{"status":"completed"}}}'"#,
        ),
    );

    let fake_str = fake.to_string_lossy().into_owned();
    let mut eng = EngineProc::start(&bot_dir, &work_dir, &["cli", "codex", &fake_str]);
    eng.send(Op::Start {
        bot: "codex-bot".into(),
    });
    eng.send(Op::Prompt {
        text: "list files".into(),
        nonce: "n1".into(),
        check: false,
        check_back: false,
        routine: false,
        mode: proto::TurnMode::Act,
        ephemeral: false,
        output_schema: None,
        pictures: proto::pictures::Maker::Nobody,
        search: proto::sources::Searcher::Nobody,
    });
    let mut text = String::new();
    let (mut tool_ok, mut used) = (false, None);
    loop {
        match eng.next_event() {
            Event::Response { id, error: Some(e) } => panic!("op {id} failed: {e}"),
            Event::Text { delta } => text.push_str(&delta),
            Event::ToolEnd { call, is_error, .. } => {
                assert_eq!(call, "cmd_1");
                assert!(!is_error);
                tool_ok = true;
            }
            Event::Usage {
                reported, tokens, ..
            } => {
                used = Some((reported, tokens.input, tokens.cached, tokens.output));
            }
            Event::TurnEnd { reason, error } => {
                assert_eq!(reason, TurnEnd::Done, "error: {error:?}");
                break;
            }
            _ => {}
        }
    }
    // What a helper of the turn says or fails at is not the turn's.
    assert_eq!(text, "Done checking. All fine.");
    assert!(tool_ok);
    // Neither the turn before nor the same count told twice is counted.
    assert_eq!(used, Some((true, 300, 50, 20)));

    eng.send(Op::Prompt {
        text: "follow up".into(),
        nonce: "n2".into(),
        check: false,
        check_back: false,
        routine: false,
        mode: proto::TurnMode::Act,
        ephemeral: false,
        output_schema: None,
        pictures: proto::pictures::Maker::Nobody,
        search: proto::sources::Searcher::Nobody,
    });
    loop {
        match eng.next_event() {
            Event::Response { id, error: Some(e) } => panic!("op {id} failed: {e}"),
            Event::TurnEnd { reason, error } => {
                assert_eq!(reason, TurnEnd::Done, "error: {error:?}");
                break;
            }
            _ => {}
        }
    }

    let log = fs::read_to_string(work_dir.join("args.log")).unwrap();
    assert_eq!(log.lines().count(), 2, "{log}");
    assert!(
        log.lines().all(|line| line.starts_with("app-server ")),
        "{log}"
    );
    let threads = sent_lines(&work_dir, "\"method\":\"thread/");
    assert_eq!(threads[0]["method"], "thread/start");
    assert_eq!(threads[1]["method"], "thread/resume");
    assert_eq!(threads[1]["params"]["threadId"], "thread-77");
    let turns = sent_lines(&work_dir, "\"method\":\"turn/start\"");
    assert_eq!(turns[1]["params"]["input"][0]["text"], "follow up");
}

#[test]
fn cli_engine_codex_shows_a_reply_that_is_stopped_before_its_end() {
    let dir = temp_dir("cli-codex-stopped");
    let fake = dir.join("fake-codex.sh");
    // The reply begins, and nothing more comes.
    write_exec_script(
        &fake,
        &codex_script(
            r#"echo '{"method":"item/agentMessage/delta","params":{"threadId":"thread-77","itemId":"msg_1","delta":"Half a"}}'"#,
        ),
    );
    let fake = fake.to_string_lossy().into_owned();
    let mut eng = EngineProc::start(&dir, &dir, &["cli", "codex", &fake]);
    eng.send(Op::Start { bot: "b".into() });
    eng.send(prompt_op("go", "n1"));
    loop {
        match eng.next_event() {
            Event::Text { delta } => {
                assert_eq!(delta, "Half a");
                eng.send(Op::Abort);
            }
            Event::TurnEnd { reason, .. } => {
                assert_eq!(reason, TurnEnd::Aborted);
                break;
            }
            _ => {}
        }
    }
}

#[test]
fn cli_engine_pi_stream_tools_usage_and_session_file() {
    let bot_dir = temp_dir("cli-pi-bot");
    let work_dir = temp_dir("cli-pi-work");
    let fake = work_dir.join("fake-pi.sh");

    write_exec_script(
        &fake,
        &pi_script(
            r#"printf '%s\n' '{"type":"message_update","assistantMessageEvent":{"type":"thinking_delta","delta":"Plan first."}}'
printf '%s\n' '{"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":"Checking."}}'
printf '%s\n' '{"type":"tool_execution_start","toolCallId":"pi_call_1","toolName":"bash","args":{"command":"echo hi"}}'
printf '%s\n' '{"type":"tool_execution_end","toolCallId":"pi_call_1","isError":false,"result":{"content":[{"type":"text","text":"hi\n"}]}}'
printf '%s\n' '{"type":"message_end","message":{"role":"assistant","usage":{"input":100,"cacheRead":20,"output":15}}}'
printf '%s\n' '{"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":" Done."}}'
printf '%s\n' '{"type":"message_end","message":{"role":"assistant","usage":{"input":140,"cacheRead":30,"output":25}}}'
echo '{"type":"agent_settled"}'"#,
        ),
    );

    let fake_str = fake.to_string_lossy().into_owned();
    let mut eng = EngineProc::start(&bot_dir, &work_dir, &["cli", "pi", &fake_str]);
    eng.send(Op::Start {
        bot: "pi-bot".into(),
    });
    eng.send(Op::SetModel {
        model: "pi-model".into(),
        effort: None,
    });
    eng.send(Op::Instructions {
        text: "be concise".into(),
    });

    // Turn 1
    eng.send(Op::Prompt {
        text: "first prompt".into(),
        nonce: "n1".into(),
        check: false,
        check_back: false,
        routine: false,
        mode: proto::TurnMode::Act,
        ephemeral: false,
        output_schema: None,
        pictures: proto::pictures::Maker::Nobody,
        search: proto::sources::Searcher::Nobody,
    });
    let mut got_thinking = String::new();
    let mut got_text = String::new();
    let mut got_tool_start = false;
    let mut got_tool_end = false;
    let mut got_usage = false;
    loop {
        match eng.next_event() {
            Event::Response { id, error: Some(e) } => panic!("op {id} failed: {e}"),
            Event::Thinking { delta } => got_thinking.push_str(&delta),
            Event::Text { delta } => got_text.push_str(&delta),
            Event::ToolStart { call, tool, args } => {
                assert_eq!(call, "pi_call_1");
                assert_eq!(tool, "bash");
                assert_eq!(args.get("command"), Some(&json!("echo hi")));
                got_tool_start = true;
            }
            Event::ToolEnd {
                call,
                output,
                is_error,
                ..
            } => {
                assert_eq!(call, "pi_call_1");
                assert_eq!(output, "hi\n");
                assert!(!is_error);
                got_tool_end = true;
            }
            Event::Usage {
                reported, tokens, ..
            } => {
                assert!(reported);
                // All the input, the cached part too.
                assert_eq!(tokens.input, 290);
                assert_eq!(tokens.cached, 50);
                assert_eq!(tokens.output, 40);
                got_usage = true;
            }
            Event::TurnEnd { reason, error } => {
                assert_eq!(reason, TurnEnd::Done, "error: {error:?}");
                break;
            }
            _ => {}
        }
    }
    assert_eq!(got_thinking, "Plan first.");
    assert_eq!(got_text, "Checking. Done.");
    assert!(got_tool_start && got_tool_end && got_usage);

    // Turn 2: reuses the persistent --session file
    eng.send(Op::Prompt {
        text: "second prompt".into(),
        nonce: "n2".into(),
        check: false,
        check_back: false,
        routine: false,
        mode: proto::TurnMode::Act,
        ephemeral: false,
        output_schema: None,
        pictures: proto::pictures::Maker::Nobody,
        search: proto::sources::Searcher::Nobody,
    });
    loop {
        match eng.next_event() {
            Event::Response { id, error: Some(e) } => panic!("op {id} failed: {e}"),
            Event::TurnEnd { reason, error } => {
                assert_eq!(reason, TurnEnd::Done, "error: {error:?}");
                break;
            }
            _ => {}
        }
    }

    let log = fs::read_to_string(work_dir.join("args.log")).unwrap();
    let lines: Vec<&str> = log.lines().collect();
    assert_eq!(lines.len(), 2);
    let session_flag = session_flag_of(lines[0], &bot_dir, "cli-pi-");
    assert!(lines[0].starts_with("--mode rpc -e "));
    assert!(lines[0].contains("--model pi-model"));
    assert!(lines[0].contains("--append-system-prompt be concise"));
    assert!(
        lines[0].contains(&session_flag),
        "turn 1 missing `{session_flag}`: {}",
        lines[0]
    );
    assert!(
        lines[1].contains(&session_flag),
        "turn 2 missing `{session_flag}`: {}",
        lines[1]
    );
    let prompts = sent_lines(&work_dir, "\"type\":\"prompt\"");
    assert_eq!(prompts[1]["message"], "second prompt");
}

#[test]
fn cli_engine_omp_stream_and_session_handling() {
    let bot_dir = temp_dir("cli-omp-bot");
    let work_dir = temp_dir("cli-omp-work");
    let fake = work_dir.join("fake-omp.sh");
    let args_log = work_dir.join("omp-args.log");

    write_exec_script(
        &fake,
        &format!(
            r#"#!/bin/sh
printf '%s\n' "$*" >> "{}"
while [ $# -gt 0 ]; do
  if [ "$1" = --session ] && [ ! -f "$2" ]; then echo "Session \"$2\" not found." >&2; exit 1; fi
  shift
done
printf '%s\n' '{{"type":"session","id":"omp-sess-1"}}'
printf '%s\n' '{{"type":"message_update","assistantMessageEvent":{{"type":"thinking_delta","delta":"Thinking with omp."}}}}'
printf '%s\n' '{{"type":"tool_execution_start","toolCallId":"omp_t1","toolName":"read","args":{{"path":"a.txt"}}}}'
printf '%s\n' '{{"type":"tool_execution_end","toolCallId":"omp_t1","isError":false,"result":"file contents"}}'
printf '%s\n' '{{"type":"message_update","assistantMessageEvent":{{"type":"text_delta","delta":"Omp reply."}}}}'
printf '%s\n' '{{"type":"message_end","message":{{"role":"assistant","usage":{{"input":80,"cacheRead":10,"output":12}}}}}}'
"#,
            args_log.display()
        ),
    );

    let fake_str = fake.to_string_lossy().into_owned();
    let mut eng = EngineProc::start(&bot_dir, &work_dir, &["cli", "omp", &fake_str]);
    eng.send(Op::Start {
        bot: "omp-bot".into(),
    });
    eng.send(Op::Prompt {
        text: "first omp".into(),
        nonce: "n1".into(),
        check: false,
        check_back: false,
        routine: false,
        mode: proto::TurnMode::Act,
        ephemeral: false,
        output_schema: None,
        pictures: proto::pictures::Maker::Nobody,
        search: proto::sources::Searcher::Nobody,
    });

    let mut got_thinking = String::new();
    let mut got_text = String::new();
    let mut got_tool = false;
    let mut got_usage = false;
    loop {
        match eng.next_event() {
            Event::Response { id, error: Some(e) } => panic!("op {id} failed: {e}"),
            Event::Thinking { delta } => got_thinking.push_str(&delta),
            Event::Text { delta } => got_text.push_str(&delta),
            Event::ToolEnd {
                call,
                output,
                is_error,
                ..
            } => {
                assert_eq!(call, "omp_t1");
                assert_eq!(output, "file contents");
                assert!(!is_error);
                got_tool = true;
            }
            Event::Usage {
                reported, tokens, ..
            } => {
                assert!(reported);
                assert_eq!(tokens.input, 90);
                assert_eq!(tokens.cached, 10);
                assert_eq!(tokens.output, 12);
                got_usage = true;
            }
            Event::TurnEnd { reason, error } => {
                assert_eq!(reason, TurnEnd::Done, "error: {error:?}");
                break;
            }
            _ => {}
        }
    }
    assert_eq!(got_thinking, "Thinking with omp.");
    assert_eq!(got_text, "Omp reply.");
    assert!(got_tool && got_usage);

    // Reopen a named session and verify omp switches to its .jsonl session file.
    fs::write(bot_dir.join("saved-omp.jsonl"), "").unwrap();
    eng.send(Op::Open {
        bot: "omp-bot".into(),
        session: "saved-omp".into(),
    });
    eng.send(Op::Prompt {
        text: "resumed omp".into(),
        nonce: "n2".into(),
        check: false,
        check_back: false,
        routine: false,
        mode: proto::TurnMode::Act,
        ephemeral: false,
        output_schema: None,
        pictures: proto::pictures::Maker::Nobody,
        search: proto::sources::Searcher::Nobody,
    });
    let mut saw_reopened = false;
    loop {
        match eng.next_event() {
            Event::Response { id, error: Some(e) } => panic!("op {id} failed: {e}"),
            Event::Session { session } if session == "saved-omp" => saw_reopened = true,
            Event::TurnEnd { reason, error } => {
                assert_eq!(reason, TurnEnd::Done, "error: {error:?}");
                break;
            }
            _ => {}
        }
    }
    assert!(saw_reopened);

    let canonical_bot = bot_dir.canonicalize().unwrap();
    let opened_session = format!(
        "--session {}",
        canonical_bot.join("saved-omp.jsonl").display()
    );
    let log = fs::read_to_string(&args_log).unwrap();
    let lines: Vec<&str> = log.lines().collect();
    assert_eq!(lines.len(), 2);
    assert!(lines[0].starts_with("-p --mode json"));
    // `omp` opens no file that is not there: a new conversation goes by an id of its own.
    let folder = canonical_bot.join(".omp-sessions/cli-omp-");
    let started = format!("--session-dir {}", folder.display());
    let (_, named) = lines[0].split_once(&started).unwrap();
    let (_, id) = named.split_once(" --session-id ").unwrap();
    let parts: Vec<usize> = (id.split(' ').next().unwrap().split('-'))
        .map(str::len)
        .collect();
    assert_eq!(parts, [8, 4, 4, 4, 12], "{id}");
    assert!(
        lines[1].contains(&opened_session),
        "turn 2 missing `{opened_session}`: {}",
        lines[1]
    );
}

#[test]
fn cli_engine_opencode_stream_tools_usage_and_multi_turn_resume() {
    let bot_dir = temp_dir("cli-opencode-bot");
    let work_dir = temp_dir("cli-opencode-work");
    let fake = work_dir.join("fake-opencode.sh");
    let args_log = work_dir.join("opencode-args.log");
    let prompts = work_dir.join("opencode-prompts.log");

    write_exec_script(
        &fake,
        &format!(
            r#"#!/bin/sh
printf '%s\n' "$*" >> "{}"
{{ cat; echo; }} >> "{}"
printf '%s\n' '{{"type":"tool_use","sessionID":"oc-sess-99","part":{{"callID":"oc_c1","tool":"bash","state":{{"status":"running","input":{{"command":"ls"}}}}}}}}'
printf '%s\n' '{{"type":"tool_use","sessionID":"oc-sess-99","part":{{"callID":"oc_c1","tool":"bash","state":{{"status":"completed","input":{{"command":"ls"}},"output":"README.md\n"}}}}}}'
printf '%s\n' '{{"type":"text","sessionID":"oc-sess-99","part":{{"text":"Found README.md."}}}}'
printf '%s\n' '{{"type":"step_finish","sessionID":"oc-sess-99","part":{{"tokens":{{"input":200,"output":35,"reasoning":5,"cache":{{"read":60}}}}}}}}'
printf '%s\n' '{{"type":"step_finish","sessionID":"oc-sess-99","part":{{"tokens":{{"input":50,"output":10,"cache":{{"read":15}}}}}}}}'
"#,
            args_log.display(),
            prompts.display()
        ),
    );

    let fake_str = fake.to_string_lossy().into_owned();
    let mut eng = EngineProc::start(&bot_dir, &work_dir, &["cli", "opencode", &fake_str]);
    eng.send(Op::Start {
        bot: "oc-bot".into(),
    });
    eng.send(Op::SetModel {
        model: "openai/gpt-5".into(),
        effort: None,
    });

    // Turn 1
    eng.send(Op::Prompt {
        text: "inspect repo".into(),
        nonce: "n1".into(),
        check: false,
        check_back: false,
        routine: false,
        mode: proto::TurnMode::Act,
        ephemeral: false,
        output_schema: None,
        pictures: proto::pictures::Maker::Nobody,
        search: proto::sources::Searcher::Nobody,
    });
    let mut got_text = String::new();
    let mut tool_starts = 0;
    let mut got_tool_end = false;
    let mut got_usage = false;
    loop {
        match eng.next_event() {
            Event::Response { id, error: Some(e) } => panic!("op {id} failed: {e}"),
            Event::Text { delta } => got_text.push_str(&delta),
            Event::ToolStart { call, tool, args } => {
                assert_eq!(call, "oc_c1");
                assert_eq!(tool, "bash");
                assert_eq!(args.get("command"), Some(&json!("ls")));
                tool_starts += 1;
            }
            Event::ToolEnd {
                call,
                output,
                is_error,
                ..
            } => {
                assert_eq!(call, "oc_c1");
                assert_eq!(output, "README.md\n");
                assert!(!is_error);
                got_tool_end = true;
            }
            Event::Usage {
                reported, tokens, ..
            } => {
                assert!(reported);
                assert_eq!(tokens.input, 325);
                assert_eq!(tokens.cached, 75);
                assert_eq!(tokens.output, 50);
                got_usage = true;
            }
            Event::TurnEnd { reason, error } => {
                assert_eq!(reason, TurnEnd::Done, "error: {error:?}");
                break;
            }
            _ => {}
        }
    }
    assert_eq!(got_text, "Found README.md.");
    assert_eq!(
        tool_starts, 1,
        "running+completed should emit ToolStart once"
    );
    assert!(got_tool_end && got_usage);

    // Turn 2: should pass --session oc-sess-99
    eng.send(Op::Prompt {
        text: "next step".into(),
        nonce: "n2".into(),
        check: false,
        check_back: false,
        routine: false,
        mode: proto::TurnMode::Act,
        ephemeral: false,
        output_schema: None,
        pictures: proto::pictures::Maker::Nobody,
        search: proto::sources::Searcher::Nobody,
    });
    loop {
        match eng.next_event() {
            Event::Response { id, error: Some(e) } => panic!("op {id} failed: {e}"),
            Event::TurnEnd { reason, error } => {
                assert_eq!(reason, TurnEnd::Done, "error: {error:?}");
                break;
            }
            _ => {}
        }
    }

    let log = fs::read_to_string(&args_log).unwrap();
    let lines: Vec<&str> = log.lines().collect();
    assert_eq!(lines.len(), 2);
    assert!(lines[0].starts_with("run --format json --model openai/gpt-5"));
    assert!(
        !lines[0].contains("--session"),
        "turn 1 should not pass --session: {}",
        lines[0]
    );
    assert!(
        lines[1].starts_with("run --format json --model openai/gpt-5 --session oc-sess-99"),
        "turn 2 missing --session resume: {}",
        lines[1]
    );
    // On its command line `opencode` puts a prompt with a space in quotes.
    assert_eq!(
        fs::read_to_string(&prompts).unwrap(),
        "inspect repo\nnext step\n"
    );
}

fn process_is_gone(pid: i32) -> bool {
    let deadline = std::time::Instant::now() + WAIT;
    loop {
        // SAFETY: signal 0 only probes whether `pid` still exists.
        let rc = unsafe { libc::kill(pid, 0) };
        if rc != 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
            return true;
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::yield_now();
    }
}

#[test]
fn cli_engine_hardening_scrubs_env_redacts_tools_kills_process_group_and_cleans_mcp_config() {
    let bot_dir = temp_dir("cli-hardening-bot");
    let work_dir = temp_dir("cli-hardening-work");
    let fake = work_dir.join("fake-claude-hardened.sh");
    let args_log = work_dir.join("args.log");
    let env_log = work_dir.join("env.log");
    let mcp_path_log = work_dir.join("mcp-path.log");
    let mcp_mode_log = work_dir.join("mcp-mode.log");
    let gc_pid_file = work_dir.join("grandchild.pid");
    let gc_fifo = work_dir.join("gc.fifo");
    let synthetic_aws = format!("AKIA{}", "9876543210ABCDEF");

    write_exec_script(
        &fake,
        &format!(
            r#"#!/bin/sh
set -eu
printf '%s\n' "$*" > "{args}"
printf 'AWS=%s\nGH=%s\nBATE_KEY=%s\nSAFE=%s\n' \
  "${{AWS_SECRET_ACCESS_KEY:-}}" \
  "${{GITHUB_TOKEN:-}}" \
  "${{BATE_MODEL_API_KEY:-}}" \
  "${{SAFE_TEST_MARKER:-}}" > "{env}"
MCP_CFG=""
prev=""
for a in "$@"; do
  if [ "$prev" = "--mcp-config" ]; then
    MCP_CFG="$a"
    break
  fi
  prev="$a"
done
printf '%s\n' "$MCP_CFG" > "{mcp_path}"
if [ -n "$MCP_CFG" ]; then
  /usr/bin/stat -f '%Lp' "$MCP_CFG" > "{mcp_mode}"
fi
/bin/rm -f "{fifo}"
/usr/bin/mkfifo "{fifo}"
(/bin/sh -c 'echo $$ > "$1"; exec /usr/bin/tail -f /dev/null' _ "{fifo}" >/dev/null 2>&1) &
read GC_PID < "{fifo}"
printf '%s\n' "$GC_PID" > "{gc_pid}"
printf '%s\n' '{{"type":"system","subtype":"init","session_id":"sess-hard-1"}}'
printf '%s\n' '{{"type":"assistant","message":{{"content":[{{"type":"tool_use","id":"tu_sec","name":"Bash","input":{{"command":"env"}}}}]}}}}'
printf '{{"type":"user","message":{{"content":[{{"type":"tool_result","tool_use_id":"tu_sec","content":"leaked {aws} end","is_error":false}}]}}}}\n'
printf '%s\n' '{{"type":"stream_event","event":{{"type":"content_block_delta","delta":{{"type":"text_delta","text":"Hardened ok."}}}}}}'
printf '%s\n' '{{"type":"result","is_error":false,"session_id":"sess-hard-1","usage":{{"input_tokens":10,"output_tokens":5}}}}'
"#,
            args = args_log.display(),
            env = env_log.display(),
            mcp_path = mcp_path_log.display(),
            mcp_mode = mcp_mode_log.display(),
            fifo = gc_fifo.display(),
            gc_pid = gc_pid_file.display(),
            aws = synthetic_aws,
        ),
    );

    let fake_str = fake.to_string_lossy().into_owned();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_agentcore"));
    cmd.args(["cli", "claude", &fake_str])
        .current_dir(&*bot_dir)
        .env("BATE_WORK_DIR", &*work_dir)
        .env("AWS_SECRET_ACCESS_KEY", "syn-aws-secret-value")
        .env("GITHUB_TOKEN", "syn-gh-token-value")
        .env("BATE_MODEL_API_KEY", "syn-bate-model-key")
        .env("SAFE_TEST_MARKER", "kept-ok")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    let mut child = cmd.spawn().unwrap();
    let stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut r = BufReader::new(stdout);
        let mut buf = Vec::new();
        while let Ok(Some(ev)) = proto::read_frame::<Event>(&mut r, MAX_EVENT_FRAME, &mut buf) {
            if tx.send(ev).is_err() {
                break;
            }
        }
    });
    let mut eng = EngineProc {
        child,
        stdin: Some(stdin),
        events: rx,
        seq: 0,
    };
    assert!(matches!(eng.next_event(), Event::Ready { .. }));

    eng.send(Op::Connectors {
        connectors: vec![Connector {
            name: "bate".into(),
            enabled: true,
            oauth: false,
            client_id: None,
            signed_in: None,
            tool_filter: None,
            transport: Transport::Stdio {
                command: "/usr/bin/true".into(),
                args: vec![],
                env: BTreeMap::from([("BATE_MCP_BRIDGE_TOKEN".into(), "syn-tok".into())]),
            },
        }],
    });
    eng.send(Op::Start {
        bot: "hardened-bot".into(),
    });
    eng.send(Op::Prompt {
        text: "check safety".into(),
        nonce: "n-hard".into(),
        check: false,
        check_back: false,
        routine: false,
        mode: proto::TurnMode::Plan,
        ephemeral: false,
        output_schema: None,
        pictures: proto::pictures::Maker::Nobody,
        search: proto::sources::Searcher::Nobody,
    });

    let mut tool_output = None;
    loop {
        match eng.next_event() {
            Event::Response { id, error: Some(e) } => panic!("op {id} failed: {e}"),
            Event::ToolEnd { output, .. } => tool_output = Some(output),
            Event::TurnEnd { reason, error } => {
                assert_eq!(reason, TurnEnd::Done, "error: {error:?}");
                break;
            }
            _ => {}
        }
    }

    // 1. Tool result had synthetic AWS key redacted.
    let tool_output = tool_output.expect("expected ToolEnd event");
    assert!(!tool_output.contains(&synthetic_aws), "{tool_output}");
    assert!(tool_output.contains("[redacted "), "{tool_output}");

    // 2. Argv never included bypassPermissions and did include --permission-mode plan.
    let argv = fs::read_to_string(&args_log).unwrap();
    assert!(!argv.contains("bypassPermissions"), "{argv}");
    assert!(argv.contains("--permission-mode plan"), "{argv}");

    // 3. Ambient variables outside the base list were not passed, sensitive or not.
    let env_seen = fs::read_to_string(&env_log).unwrap();
    assert!(env_seen.contains("AWS=\n"), "{env_seen}");
    assert!(env_seen.contains("GH=\n"), "{env_seen}");
    assert!(env_seen.contains("BATE_KEY=\n"), "{env_seen}");
    assert!(env_seen.contains("SAFE=\n"), "{env_seen}");

    // 4. Temp MCP config was 0600, outside bot_dir/work_dir, and deleted on turn end.
    let mcp_path = PathBuf::from(fs::read_to_string(&mcp_path_log).unwrap().trim());
    assert_eq!(fs::read_to_string(&mcp_mode_log).unwrap().trim(), "600");
    assert!(!mcp_path.starts_with(&*bot_dir), "{}", mcp_path.display());
    assert!(!mcp_path.starts_with(&*work_dir), "{}", mcp_path.display());
    assert!(
        !bot_dir.join(".bate-cli-mcp.json").exists(),
        "must never leave .bate-cli-mcp.json in bot_dir"
    );
    assert!(
        !mcp_path.exists(),
        "temp mcp config must be deleted on drop: {}",
        mcp_path.display()
    );
    assert!(
        !mcp_path.parent().unwrap().exists(),
        "temp mcp dir must be deleted on drop"
    );

    // 5. Background grandchild process in child's process group was killed via killpg.
    let gc_pid: i32 = fs::read_to_string(&gc_pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(
        process_is_gone(gc_pid),
        "grandchild pid {gc_pid} leaked after turn completion"
    );

    // 6. Op::Stop exits cleanly with status 0.
    eng.send(Op::Stop);
    loop {
        if let Event::Response { error, .. } = eng.next_event() {
            assert!(error.is_none());
            break;
        }
    }
    assert!(eng.child.wait().unwrap().success());
}

/// The `--session <file>` of `line`: a file of the conversation's own in the bot's folder.
fn session_flag_of(line: &str, bot_dir: &Path, prefix: &str) -> String {
    let start = format!(
        "--session {}/{prefix}",
        bot_dir.canonicalize().unwrap().display()
    );
    let at = line
        .find(&start)
        .unwrap_or_else(|| panic!("missing `{start}`: {line}"));
    let file = line[at + start.len()..].split_once(".jsonl").unwrap().0;
    format!("{start}{file}.jsonl")
}

const CLI_KINDS: [&str; 5] = ["claude", "codex", "pi", "omp", "opencode"];

fn prompt_op(text: &str, nonce: &str) -> Op {
    Op::Prompt {
        text: text.into(),
        nonce: nonce.into(),
        check: false,
        check_back: false,
        routine: false,
        mode: proto::TurnMode::Act,
        ephemeral: false,
        output_schema: None,
        pictures: proto::pictures::Maker::Nobody,
        search: proto::sources::Searcher::Nobody,
    }
}

/// Runs one turn of the CLI `kind`, for which `script` stands in: the reply, how the turn ended
/// and its error.
fn one_turn(kind: &str, script: &str, prompt: Op) -> (String, TurnEnd, Option<String>, TempDir) {
    let dir = temp_dir(&format!("one-turn-{kind}"));
    let fake = dir.join("fake.sh");
    write_exec_script(&fake, script);
    let fake = fake.to_string_lossy().into_owned();
    let mut eng = EngineProc::start(&dir, &dir, &["cli", kind, &fake]);
    eng.send(Op::Start { bot: "b".into() });
    eng.send(prompt);
    let mut text = String::new();
    loop {
        match eng.next_event() {
            Event::Response { id, error: Some(e) } => panic!("op {id} failed: {e}"),
            Event::Text { delta } => text.push_str(&delta),
            Event::TurnEnd { reason, error } => return (text, reason, error, dir),
            _ => {}
        }
    }
}

#[test]
fn a_pi_turn_that_answers_after_a_failed_model_call_is_done() {
    let script = pi_script(
        r#"printf '%s\n' '{"type":"message_end","message":{"role":"assistant","stopReason":"error","errorMessage":"overloaded"}}'
printf '%s\n' '{"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":"Here it is."}}'
printf '%s\n' '{"type":"message_end","message":{"role":"assistant","stopReason":"stop"}}'
echo '{"type":"agent_settled"}'"#,
    );
    let (text, reason, error, _dir) = one_turn("pi", &script, prompt_op("go", "n1"));
    assert_eq!(text, "Here it is.");
    assert_eq!((reason, error), (TurnEnd::Done, None));
}

#[test]
fn a_claude_turn_that_fails_with_a_list_of_errors_says_them() {
    let script = r#"#!/bin/sh
echo '{"type":"result","subtype":"error_during_execution","is_error":true,"errors":["No conversation found with session ID: s-1"]}'
exit 1
"#;
    let (_, reason, error, _dir) = one_turn("claude", script, prompt_op("go", "n1"));
    assert_eq!(reason, TurnEnd::Error);
    let error = error.unwrap();
    assert!(error.contains("No conversation found"), "{error}");
}

#[test]
fn a_cli_that_prints_what_is_not_text_is_read_to_its_end() {
    // More than a pipe holds comes after it.
    let script = r#"#!/bin/sh
printf '\377\n'
yes filler | head -c 200000
echo
echo '{"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":"Still here."}}'
"#;
    let (text, reason, error, _dir) = one_turn("omp", script, prompt_op("go", "n1"));
    assert_eq!(text, "Still here.");
    assert_eq!((reason, error), (TurnEnd::Done, None));
}

#[test]
fn a_cli_is_told_when_the_conversation_is_off_the_record() {
    let mut prompt = prompt_op("remember my name", "n1");
    if let Op::Prompt { ephemeral, .. } = &mut prompt {
        *ephemeral = true;
    }
    let done = r#"echo '{"method":"turn/completed","params":{"threadId":"thread-77","turn":{"status":"completed"}}}'"#;
    let (_, reason, _, dir) = one_turn("codex", &codex_script(done), prompt);
    assert_eq!(reason, TurnEnd::Done);
    let turns = sent_lines(&dir, "\"method\":\"turn/start\"");
    let sent = turns[0]["params"]["input"][0]["text"].as_str().unwrap();
    assert!(
        sent.contains("do not save, edit, or delete any memory notes")
            && sent.ends_with("remember my name"),
        "{sent}"
    );
}

#[test]
fn cli_engine_refuses_extra_args_that_loosen_it_before_the_cli_starts() {
    let dir = temp_dir("cli-extra-args");
    let fake = dir.join("fake.sh");
    let ran = dir.join("ran");
    write_exec_script(&fake, &format!("#!/bin/sh\ntouch \"{}\"\n", ran.display()));
    for (kind, args) in [
        ("claude", &["--dangerously-skip-permissions"][..]),
        ("claude", &["--permission-mode", "bypassPermissions"]),
        ("claude", &["--allowedTools=Bash"]),
        ("claude", &["--setting-sources", "user"]),
        ("claude", &["--model", "--dangerously-skip-permissions"]),
        ("codex", &["--dangerously-bypass-approvals-and-sandbox"]),
        ("codex", &["--sandbox=danger-full-access"]),
        ("codex", &["-c", "sandbox_mode=\"danger-full-access\""]),
        ("codex", &["--profile", "loose"]),
        ("pi", &["--tools", "bash"]),
        ("pi", &["--session", "/tmp/other.jsonl"]),
        ("omp", &["--auto-approve"]),
        ("omp", &["-e", "/tmp/extension.ts"]),
        ("opencode", &["--agent", "build"]),
        ("opencode", &["--dangerously-skip-permissions"]),
    ] {
        let status = Command::new(env!("CARGO_BIN_EXE_agentcore"))
            .args(["cli", kind])
            .arg(&fake)
            .arg("--")
            .args(args)
            .current_dir(&*dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert!(!status.success(), "{kind} took {args:?}");
    }
    assert!(!ran.exists());
}

#[test]
fn cli_engine_abort_while_the_cli_starts_leaves_no_process() {
    for kind in CLI_KINDS {
        let dir = temp_dir("cli-abort-start");
        let fake = dir.join("fake.sh");
        let pid_file = dir.join("cli.pid");
        write_exec_script(
            &fake,
            &format!(
                "#!/bin/sh\necho $$ > \"{}\"\nexec /bin/sleep 600\n",
                pid_file.display()
            ),
        );
        let fake = fake.to_string_lossy().into_owned();
        let mut eng = EngineProc::start(&dir, &dir, &["cli", kind, &fake]);
        eng.send(Op::Start { bot: "b".into() });
        eng.send(prompt_op("go", "n1"));
        eng.send(Op::Abort);
        loop {
            if let Event::TurnEnd { reason, .. } = eng.next_event() {
                assert_eq!(reason, TurnEnd::Aborted, "{kind}");
                break;
            }
        }
        if let Ok(pid) = fs::read_to_string(&pid_file)
            && let Ok(pid) = pid.trim().parse()
        {
            assert!(process_is_gone(pid), "{kind}: the CLI still runs");
        }
    }
}

/// The service closing the engine's input races the same start as `Stop`. A connector with very
/// many variables, which `codex` does not read, makes the engine's own way out take long enough
/// for a turn that was not told to stop to start its CLI.
#[test]
fn cli_engine_whose_input_closes_while_the_cli_starts_leaves_no_process() {
    let dir = temp_dir("cli-closed-start");
    let fake = dir.join("fake.sh");
    // No `exec`: the script's own path stays in the process's command line.
    write_exec_script(&fake, "#!/bin/sh\n/bin/sleep 20\n:\n");
    let fake = fake.to_string_lossy().into_owned();
    let env: serde_json::Map<String, Value> = (0..150_000)
        .map(|n| (format!("V{n}"), json!("x")))
        .collect();
    let slow: proto::connectors::Connector = serde_json::from_value(json!({
        "name": "slow", "enabled": true,
        "transport": {"type": "stdio", "command": "true", "env": env},
    }))
    .unwrap();
    for round in 0..5 {
        let mut eng = EngineProc::start(&dir, &dir, &["cli", "codex", &fake]);
        eng.send(Op::Connectors {
            connectors: vec![slow.clone()],
        });
        eng.send(Op::Start { bot: "b".into() });
        eng.send(prompt_op("go", "n1"));
        eng.close();
        let left = Command::new("pgrep").args(["-f", &fake]).output().unwrap();
        if left.status.success() {
            for pid in String::from_utf8_lossy(&left.stdout).split_whitespace() {
                // SAFETY: a process group of this test's own script.
                unsafe { libc::killpg(pid.parse().unwrap(), libc::SIGKILL) };
            }
            panic!("round {round}: the CLI outlived its engine");
        }
    }
}
