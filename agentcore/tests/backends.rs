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

fn temp_dir(label: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("bate-backends-{}-{label}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

struct EngineProc {
    child: Child,
    stdin: ChildStdin,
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
            stdin,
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
        proto::write_frame(&mut self.stdin, &req, MAX_OP_FRAME).unwrap();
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
    });

    let mut final_text = String::new();
    let mut saw_tool_end = false;
    let mut saw_cached = false;
    loop {
        match eng.next_event() {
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
    });
    let mut got_text = String::new();
    let mut got_tool = false;
    let mut got_usage = false;
    loop {
        match eng.next_event() {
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
    });
    loop {
        if let Event::TurnEnd { reason, error } = eng.next_event() {
            assert_eq!(reason, TurnEnd::Done, "error: {error:?}");
            break;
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
fn cli_engine_codex_jsonl_and_multi_turn_resume() {
    let bot_dir = temp_dir("cli-codex-bot");
    let work_dir = temp_dir("cli-codex-work");
    let fake = work_dir.join("fake-codex.sh");
    let args_log = work_dir.join("codex-args.log");

    write_exec_script(
        &fake,
        &format!(
            r#"#!/bin/sh
printf '%s\n' "$*" >> "{}"
echo '{{"type":"thread.started","thread_id":"thread-77"}}'
echo '{{"type":"item.started","item":{{"id":"cmd_1","type":"command_execution","command":"ls"}}}}'
echo '{{"type":"item.completed","item":{{"id":"cmd_1","type":"command_execution","command":"ls","aggregated_output":"a.txt\n","exit_code":0}}}}'
echo '{{"type":"item.completed","item":{{"id":"msg_1","type":"agent_message","text":"Done checking."}}}}'
echo '{{"type":"turn.completed","usage":{{"input_tokens":300,"cached_input_tokens":50,"output_tokens":20}}}}'
"#,
            args_log.display()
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
    });
    let mut text = String::new();
    let mut tool_ok = false;
    loop {
        match eng.next_event() {
            Event::Text { delta } => text.push_str(&delta),
            Event::ToolEnd { call, is_error, .. } => {
                assert_eq!(call, "cmd_1");
                assert!(!is_error);
                tool_ok = true;
            }
            Event::TurnEnd { reason, error } => {
                assert_eq!(reason, TurnEnd::Done, "error: {error:?}");
                break;
            }
            _ => {}
        }
    }
    assert_eq!(text, "Done checking.");
    assert!(tool_ok);

    eng.send(Op::Prompt {
        text: "follow up".into(),
        nonce: "n2".into(),
        check: false,
        check_back: false,
    });
    loop {
        if let Event::TurnEnd { reason, error } = eng.next_event() {
            assert_eq!(reason, TurnEnd::Done, "error: {error:?}");
            break;
        }
    }

    let log = fs::read_to_string(&args_log).unwrap();
    let lines: Vec<&str> = log.lines().collect();
    assert_eq!(lines.len(), 2);
    assert!(lines[0].starts_with("exec --json"));
    assert!(
        lines[1].starts_with("exec resume thread-77 --json"),
        "expected resume, got: {}",
        lines[1]
    );
}
