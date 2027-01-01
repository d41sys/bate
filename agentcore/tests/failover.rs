//! Integration tests for cross-provider failover and cooldown circuit breaker in `agentcore`.

use proto::{Event, MAX_EVENT_FRAME, MAX_OP_FRAME, Op, Request, TurnEnd};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

const WAIT: Duration = Duration::from_secs(10);

#[derive(Clone)]
enum Mode {
    OkText(String),
    OkToolThenText {
        tool_call_id: String,
        tool_name: String,
        tool_args: Value,
        after_tool: String,
    },
    Error503(String),
    Quota429(String),
    PartialThenDrop(String),
}

struct FakeServer {
    url: String,
    mode: Arc<Mutex<Mode>>,
    requests: Arc<Mutex<Vec<Value>>>,
    headers: Arc<Mutex<Vec<HashMap<String, String>>>>,
    paths: Arc<Mutex<Vec<String>>>,
}

fn text_chunk(t: &str) -> Value {
    json!({"choices": [{"index": 0, "delta": {"content": t}, "finish_reason": "stop"}]})
}

fn tool_chunk(id: &str, name: &str, args: &Value) -> Value {
    json!({
        "choices": [{
            "index": 0,
            "delta": {
                "tool_calls": [{
                    "index": 0,
                    "id": id,
                    "type": "function",
                    "function": {"name": name, "arguments": args.to_string()}
                }]
            },
            "finish_reason": "tool_calls"
        }]
    })
}

fn ok_sse(chunk: &Value) -> Vec<u8> {
    format!(
        "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n\
         data: {chunk}\n\ndata: [DONE]\n\n"
    )
    .into_bytes()
}

fn partial_sse(partial: &str) -> Vec<u8> {
    let chunk = json!({"choices": [{"index": 0, "delta": {"content": partial}}]});
    format!(
        "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n\
         data: {chunk}\n\n"
    )
    .into_bytes()
}

fn http_error(status: &str, body_json: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\nconnection: close\r\n\
         content-length: {}\r\n\r\n{body_json}",
        body_json.len()
    )
    .into_bytes()
}

impl FakeServer {
    fn start(initial: Mode) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1", listener.local_addr().unwrap());
        let mode = Arc::new(Mutex::new(initial));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let headers = Arc::new(Mutex::new(Vec::new()));
        let paths = Arc::new(Mutex::new(Vec::new()));

        let mode_ref = mode.clone();
        let seen_requests = requests.clone();
        let seen_headers = headers.clone();
        let seen_paths = paths.clone();

        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else {
                    break;
                };
                let Ok(cloned) = stream.try_clone() else {
                    continue;
                };
                let mut reader = BufReader::new(cloned);
                let mut request_line = String::new();
                if reader.read_line(&mut request_line).unwrap_or(0) == 0 {
                    continue;
                }
                let path = request_line
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or("")
                    .to_owned();
                let mut length = 0usize;
                let mut req_headers = HashMap::new();
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some((k, v)) = line.split_once(':') {
                        let key = k.trim().to_ascii_lowercase();
                        let val = v.trim().to_owned();
                        if key == "content-length" {
                            length = val.parse().unwrap_or(0);
                        }
                        req_headers.insert(key, val);
                    }
                }
                let mut body = vec![0u8; length];
                if reader.read_exact(&mut body).is_err() {
                    continue;
                }
                let json_body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                seen_paths.lock().unwrap().push(path);
                seen_headers.lock().unwrap().push(req_headers);
                seen_requests.lock().unwrap().push(json_body.clone());

                let current = mode_ref.lock().unwrap().clone();
                let bytes = match current {
                    Mode::OkText(t) => ok_sse(&text_chunk(&t)),
                    Mode::OkToolThenText {
                        tool_call_id,
                        tool_name,
                        tool_args,
                        after_tool,
                    } => {
                        let saw_tool = json_body["messages"]
                            .as_array()
                            .is_some_and(|msgs| msgs.iter().any(|m| m["role"] == "tool"));
                        if saw_tool {
                            ok_sse(&text_chunk(&after_tool))
                        } else {
                            ok_sse(&tool_chunk(&tool_call_id, &tool_name, &tool_args))
                        }
                    }
                    Mode::Error503(msg) => {
                        let payload = json!({"error": {"message": msg}}).to_string();
                        http_error("503 Service Unavailable", &payload)
                    }
                    Mode::Quota429(msg) => {
                        let payload = json!({
                            "error": {"code": "usage_limit_exceeded", "message": msg}
                        })
                        .to_string();
                        http_error("429 Too Many Requests", &payload)
                    }
                    Mode::PartialThenDrop(partial) => partial_sse(&partial),
                };
                let _ = stream.write_all(&bytes);
                let _ = stream.flush();
            }
        });

        Self {
            url,
            mode,
            requests,
            headers,
            paths,
        }
    }

    fn set_mode(&self, mode: Mode) {
        *self.mode.lock().unwrap() = mode;
    }

    fn request_count(&self) -> usize {
        self.requests.lock().unwrap().len()
    }

    fn requests(&self) -> Vec<Value> {
        self.requests.lock().unwrap().clone()
    }

    fn headers(&self) -> Vec<HashMap<String, String>> {
        self.headers.lock().unwrap().clone()
    }

    fn paths(&self) -> Vec<String> {
        self.paths.lock().unwrap().clone()
    }
}

struct Harness {
    child: Child,
    input: Arc<Mutex<ChildStdin>>,
    events: Receiver<Event>,
    /// The model each `usage` named.
    answered: Arc<Mutex<Vec<Option<String>>>>,
    next_id: u32,
}

impl Harness {
    fn start(
        dir: &Path,
        primary_url: &str,
        primary_key: Option<String>,
        env: &[(&str, &str)],
    ) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentcore"))
            .current_dir(dir)
            .env_remove("BATE_MODEL_API_KEY")
            .env_remove("BATE_MODEL")
            .env_remove("BATE_MODEL_CONTEXT")
            .env_remove("BATE_FALLBACK_URL")
            .env_remove("BATE_FALLBACK_MODEL")
            .env_remove("BATE_FALLBACK_API")
            .env_remove("BATE_FALLBACK_API_KEY")
            .env_remove("BATE_FALLBACK_ON")
            .env_remove("BATE_FALLBACK_THRESHOLD")
            .env_remove("BATE_FALLBACK_COOLDOWN_MS")
            .envs(env.iter().copied())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let input = Arc::new(Mutex::new(child.stdin.take().unwrap()));
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let (tx, events) = mpsc::channel();
        let answered = Arc::new(Mutex::new(Vec::new()));
        let loop_answered = answered.clone();
        let loop_input = input.clone();
        let url_owned = primary_url.to_owned();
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
                            url: Some(url_owned.clone()),
                            key: primary_key.clone(),
                            api: None,
                            model: None,
                            context: None,
                            checker: None,
                            error: None,
                        },
                    };
                    let _ = proto::write_frame(&mut *loop_input.lock().unwrap(), &op, MAX_OP_FRAME);
                    continue;
                }
                if let Event::Usage { model, .. } = &event {
                    loop_answered.lock().unwrap().push(model.clone());
                    continue;
                }
                if matches!(event, Event::Context { .. }) {
                    continue;
                }
                if tx.send(event).is_err() {
                    return;
                }
            }
        });
        let harness = Self {
            child,
            input,
            events,
            answered,
            next_id: 0,
        };
        assert_eq!(
            harness.next(),
            Event::Ready {
                protocol: proto::PROTOCOL,
            }
        );
        harness
    }

    fn next(&self) -> Event {
        self.events.recv_timeout(WAIT).expect("an event in time")
    }

    fn send(&mut self, op: Op) -> String {
        self.next_id += 1;
        let id = self.next_id.to_string();
        proto::write_frame(
            &mut *self.input.lock().unwrap(),
            &Request { id: id.clone(), op },
            MAX_OP_FRAME,
        )
        .unwrap();
        id
    }

    fn request(&mut self, op: Op) -> Option<String> {
        let id = self.send(op);
        match self.next() {
            Event::Response { id: got, error } if got == id => error,
            other => panic!("expected response to {id}, got {other:?}"),
        }
    }

    fn open_new(&mut self, primary_model: &str) {
        assert_eq!(self.request(Op::Start { bot: "b1".into() }), None);
        assert!(matches!(self.next(), Event::Session { .. }));
        assert_eq!(
            self.request(Op::SetModel {
                model: primary_model.into(),
                effort: None,
            }),
            None
        );
    }

    fn run_prompt(&mut self, nonce: &str, text: &str) -> Vec<Event> {
        let op = Op::Prompt {
            nonce: nonce.into(),
            text: text.into(),
            check: false,
            check_back: false,
            routine: false,
            mode: proto::TurnMode::Act,
            ephemeral: false,
            output_schema: None,
        };
        assert_eq!(self.request(op), None);
        assert_eq!(
            self.next(),
            Event::TurnStart {
                nonce: nonce.into(),
            }
        );
        let mut seen = Vec::new();
        loop {
            let e = self.next();
            if let Event::Question { ref question, .. } = e {
                assert_eq!(
                    self.request(Op::Answer {
                        question: question.clone(),
                        choice: "Approve".into(),
                    }),
                    None
                );
            }
            let done = matches!(e, Event::TurnEnd { .. });
            seen.push(e);
            if done {
                return seen;
            }
        }
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Dir(PathBuf);

impl std::ops::Deref for Dir {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

fn workdir(name: &str) -> Dir {
    let d = std::env::temp_dir().join(format!("agentcore-failover-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    Dir(d)
}

fn synthetic_key(label: &str) -> String {
    format!("test-{label}-tok-{}", std::process::id())
}

fn assert_no_secret_in_events(events: &[Event], secret: &str) {
    for ev in events {
        let serialized = serde_json::to_string(ev).unwrap();
        assert!(
            !serialized.contains(secret),
            "secret leaked into event: {serialized}"
        );
    }
}

#[test]
fn failover_on_503_and_429_opens_circuit_and_skips_primary_during_cooldown() {
    let dir = workdir("open-circuit");
    let primary_key = synthetic_key("primary");
    let secondary_key = synthetic_key("secondary");

    let primary = FakeServer::start(Mode::Error503(format!(
        "upstream overloaded for token {primary_key}"
    )));
    let secondary = FakeServer::start(Mode::OkText("served by secondary".into()));

    let env = [
        ("BATE_MODEL_RETRY_MS", "1"),
        ("BATE_FALLBACK_URL", secondary.url.as_str()),
        ("BATE_FALLBACK_MODEL", "secondary-model"),
        ("BATE_FALLBACK_API_KEY", secondary_key.as_str()),
        ("BATE_FALLBACK_THRESHOLD", "2"),
        ("BATE_FALLBACK_COOLDOWN_MS", "60000"),
    ];
    let mut h = Harness::start(&dir, &primary.url, Some(primary_key.clone()), &env);
    h.open_new("primary-model");

    // Turn 1: primary 503 fails over to secondary (1st consecutive eligible failure).
    let ev1 = h.run_prompt("n1", "first turn");
    assert_no_secret_in_events(&ev1, &primary_key);
    assert_no_secret_in_events(&ev1, &secondary_key);
    assert!(
        ev1.iter().any(|e| matches!(
            e,
            Event::Fallback { from, to, error }
                if from == "primary-model" && to == "secondary-model" && error.contains("503")
        )),
        "{ev1:?}"
    );
    assert!(
        ev1.contains(&Event::Text {
            delta: "served by secondary".into(),
        }),
        "{ev1:?}"
    );
    assert!(
        matches!(
            ev1.last(),
            Some(Event::TurnEnd {
                reason: TurnEnd::Done,
                error: None,
            })
        ),
        "{ev1:?}"
    );

    // Another server answered than the one the service named: what it cost is not known here.
    assert_eq!(*h.answered.lock().unwrap(), [None]);

    // Verify secondary received its own endpoint path, model, and Authorization header.
    assert_eq!(secondary.request_count(), 1);
    assert_eq!(secondary.paths()[0], "/v1/chat/completions");
    assert_eq!(secondary.requests()[0]["model"], "secondary-model");
    let expected_auth = format!("Bearer {secondary_key}");
    assert_eq!(
        secondary.headers()[0]
            .get("authorization")
            .map(String::as_str),
        Some(expected_auth.as_str())
    );

    // Turn 2: primary returns quota 429 -> 2nd consecutive failure opens circuit for 60s.
    primary.set_mode(Mode::Quota429("quota exhausted".into()));
    let ev2 = h.run_prompt("n2", "second turn");
    assert_no_secret_in_events(&ev2, &primary_key);
    assert_no_secret_in_events(&ev2, &secondary_key);
    assert!(
        ev2.iter().any(|e| matches!(
            e,
            Event::Fallback { from, to, error }
                if from == "primary-model" && to == "secondary-model" && error.contains("429")
        )),
        "{ev2:?}"
    );
    assert!(
        ev2.contains(&Event::Text {
            delta: "served by secondary".into(),
        }),
        "{ev2:?}"
    );
    assert_eq!(secondary.request_count(), 2);

    // Turn 3: circuit is open; must route directly to secondary with ZERO hits to primary.
    let primary_hits_before = primary.request_count();
    let ev3 = h.run_prompt("n3", "third turn");
    assert_no_secret_in_events(&ev3, &primary_key);
    assert_no_secret_in_events(&ev3, &secondary_key);
    assert_eq!(
        primary.request_count(),
        primary_hits_before,
        "open circuit must skip primary completely"
    );
    assert_eq!(secondary.request_count(), 3);
    assert!(
        ev3.contains(&Event::Text {
            delta: "served by secondary".into(),
        }),
        "{ev3:?}"
    );
}

#[test]
fn half_open_probes_primary_after_cooldown_and_recovers() {
    let dir = workdir("half-open-recover");
    let primary = FakeServer::start(Mode::Quota429("quota hit".into()));
    let secondary = FakeServer::start(Mode::OkText("from fallback".into()));

    let env = [
        ("BATE_MODEL_RETRY_MS", "1"),
        ("BATE_FALLBACK_URL", secondary.url.as_str()),
        ("BATE_FALLBACK_MODEL", "secondary-model"),
        ("BATE_FALLBACK_THRESHOLD", "1"),
        ("BATE_FALLBACK_COOLDOWN_MS", "25"),
    ];
    let mut h = Harness::start(&dir, &primary.url, None, &env);
    h.open_new("primary-model");

    // Turn 1: primary fails -> opens circuit for 25ms and fails over to secondary.
    let ev1 = h.run_prompt("n1", "first");
    assert!(
        ev1.contains(&Event::Text {
            delta: "from fallback".into(),
        }),
        "{ev1:?}"
    );
    assert_eq!(secondary.request_count(), 1);
    let primary_hits_after_turn1 = primary.request_count();

    // Wait for cooldown to elapse, then restore primary to healthy 200.
    thread::sleep(Duration::from_millis(60));
    primary.set_mode(Mode::OkText("primary recovered".into()));

    // Turn 2: circuit enters HalfOpen, probes primary, succeeds, and closes circuit.
    let ev2 = h.run_prompt("n2", "second");
    assert!(
        ev2.contains(&Event::Text {
            delta: "primary recovered".into(),
        }),
        "{ev2:?}"
    );
    assert_eq!(primary.request_count(), primary_hits_after_turn1 + 1);
    assert_eq!(
        secondary.request_count(),
        1,
        "secondary must not be called once primary probe succeeds"
    );
}

#[test]
fn partial_streamed_delta_does_not_trigger_failover_or_open_circuit() {
    let dir = workdir("streamed-no-failover");
    let primary = FakeServer::start(Mode::PartialThenDrop("halfway ".into()));
    let secondary = FakeServer::start(Mode::OkText("must not run".into()));

    let env = [
        ("BATE_MODEL_RETRY_MS", "1"),
        ("BATE_FALLBACK_URL", secondary.url.as_str()),
        ("BATE_FALLBACK_MODEL", "secondary-model"),
        ("BATE_FALLBACK_THRESHOLD", "1"),
        ("BATE_FALLBACK_COOLDOWN_MS", "60000"),
    ];
    let mut h = Harness::start(&dir, &primary.url, None, &env);
    h.open_new("primary-model");

    // Turn 1: primary emits a text delta then drops connection -> no failover!
    let ev1 = h.run_prompt("n1", "stream then drop");
    assert!(
        ev1.contains(&Event::Text {
            delta: "halfway ".into(),
        }),
        "{ev1:?}"
    );
    assert!(
        !ev1.iter().any(|e| matches!(e, Event::Fallback { .. })),
        "must never emit Fallback after partial output streamed: {ev1:?}"
    );
    assert!(
        matches!(
            ev1.last(),
            Some(Event::TurnEnd {
                reason: TurnEnd::Error,
                error: Some(_),
            })
        ),
        "{ev1:?}"
    );
    assert_eq!(secondary.request_count(), 0);

    // Turn 2: streamed error must not have opened the circuit, so primary is tried directly.
    primary.set_mode(Mode::OkText("primary still closed".into()));
    let ev2 = h.run_prompt("n2", "after partial drop");
    assert!(
        ev2.contains(&Event::Text {
            delta: "primary still closed".into(),
        }),
        "{ev2:?}"
    );
    assert_eq!(secondary.request_count(), 0);
}

#[test]
fn fallback_api_key_is_stripped_from_child_commands_and_redacted_from_errors() {
    let dir = workdir("secret-hygiene");
    let primary_key = synthetic_key("prim-hygiene");
    let fallback_key = synthetic_key("fb-hygiene");

    let primary = FakeServer::start(Mode::OkToolThenText {
        tool_call_id: "c1".into(),
        tool_name: "run".into(),
        tool_args: json!({
            "command": "echo fb=$BATE_FALLBACK_API_KEY prim=$BATE_MODEL_API_KEY other=$OTHER"
        }),
        after_tool: "checked env".into(),
    });
    let secondary = FakeServer::start(Mode::Error503(format!(
        "secondary down with key {fallback_key}"
    )));

    let env = [
        ("BATE_MODEL_RETRY_MS", "1"),
        ("BATE_MODEL_API_KEY", primary_key.as_str()),
        ("BATE_FALLBACK_URL", secondary.url.as_str()),
        ("BATE_FALLBACK_MODEL", "secondary-model"),
        ("BATE_FALLBACK_API_KEY", fallback_key.as_str()),
        ("OTHER", "kept"),
    ];
    let mut h = Harness::start(&dir, &primary.url, Some(primary_key.clone()), &env);
    h.open_new("primary-model");

    // Turn 1: shell tool command must not inherit BATE_FALLBACK_API_KEY or BATE_MODEL_API_KEY,
    // nor a variable outside the base list.
    let ev1 = h.run_prompt("n1", "check env");
    assert!(
        ev1.iter().any(|e| matches!(
            e,
            Event::ToolEnd { output, is_error: false, .. } if output == "fb= prim= other=\n"
        )),
        "{ev1:?}"
    );
    assert_no_secret_in_events(&ev1, &primary_key);
    assert_no_secret_in_events(&ev1, &fallback_key);

    // Turn 2: both primary and secondary return 503 bodies echoing their keys; neither key may leak.
    primary.set_mode(Mode::Error503(format!(
        "primary down with key {primary_key}"
    )));
    let ev2 = h.run_prompt("n2", "both fail");
    assert!(
        matches!(
            ev2.last(),
            Some(Event::TurnEnd {
                reason: TurnEnd::Error,
                error: Some(_),
            })
        ),
        "{ev2:?}"
    );
    assert_no_secret_in_events(&ev2, &primary_key);
    assert_no_secret_in_events(&ev2, &fallback_key);
}
