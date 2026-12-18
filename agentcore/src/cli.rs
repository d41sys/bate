//! `agentcore cli <kind> [program] [-- extra_args...]`: an engine that drives an installed
//! coding CLI directly (`claude`, `codex`, `pi`, `omp`, `opencode`) over headless JSON-lines
//! without needing an npm ACP adapter. Speaks the exact same Bate engine protocol (`PROTOCOL.md`)
//! on stdin/stdout as `agentcore` and `agentcore acp`.

use crate::tools::OUTPUT_CAP;
use proto::connectors::{Connector, Transport};
use proto::{Event, MAX_EVENT_FRAME, MAX_OP_FRAME, Op, PROTOCOL, Request, Tokens, TurnEnd};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::io::{self, BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::mpsc::{self, Sender};
use std::thread;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Claude,
    Codex,
    Pi,
    Omp,
    OpenCode,
}

impl Kind {
    fn parse(s: &str) -> Option<Kind> {
        match s.to_ascii_lowercase().as_str() {
            "claude" | "claude-code" => Some(Kind::Claude),
            "codex" => Some(Kind::Codex),
            "pi" => Some(Kind::Pi),
            "omp" | "oh-my-pi" => Some(Kind::Omp),
            "opencode" => Some(Kind::OpenCode),
            _ => None,
        }
    }

    fn default_bin(self) -> &'static str {
        match self {
            Kind::Claude => "claude",
            Kind::Codex => "codex",
            Kind::Pi => "pi",
            Kind::Omp => "omp",
            Kind::OpenCode => "opencode",
        }
    }
}

struct Spec {
    kind: Kind,
    program: String,
    extra_args: Vec<String>,
}

fn parse_args(args: &[String]) -> Result<Spec, String> {
    let Some(first) = args.first() else {
        return Err(
            "usage: agentcore cli <claude|codex|pi|omp|opencode> [program] [-- extra_args...]"
                .into(),
        );
    };
    let kind = Kind::parse(first).ok_or_else(|| {
        format!("unknown cli kind `{first}` (expected claude, codex, pi, omp, or opencode)")
    })?;
    let rest = &args[1..];
    let (program, extra_args) = match rest.first().map(String::as_str) {
        None => (kind.default_bin().to_owned(), Vec::new()),
        Some("--") => (kind.default_bin().to_owned(), rest[1..].to_vec()),
        Some(prog) if prog.starts_with('-') => (kind.default_bin().to_owned(), rest.to_vec()),
        Some(prog) => {
            let tail = if rest.get(1).map(String::as_str) == Some("--") {
                rest[2..].to_vec()
            } else {
                rest[1..].to_vec()
            };
            (prog.to_owned(), tail)
        }
    };
    Ok(Spec {
        kind,
        program,
        extra_args,
    })
}

enum Input {
    Op(Request),
    TurnDone(TurnOutcome),
    Closed,
}

struct TurnOutcome {
    session_id: Option<String>,
    end: Event,
}

static CHILD_PID: AtomicI32 = AtomicI32::new(0);

fn out(event: &Event) {
    let mut stdout = io::stdout().lock();
    if let Err(e) = proto::write_frame(&mut stdout, event, MAX_EVENT_FRAME) {
        eprintln!("cannot send an event: {e}");
        kill_child();
        #[allow(clippy::disallowed_methods)]
        std::process::exit(1);
    }
}

fn kill_child() {
    let pid = CHILD_PID.swap(0, Ordering::SeqCst);
    if pid > 0 {
        // SAFETY: SIGKILL to our own spawned CLI child process.
        unsafe { libc::kill(pid, libc::SIGKILL) };
    }
}

fn ok(id: String) {
    out(&Event::Response { id, error: None });
}

fn err(id: String, msg: impl Into<String>) {
    out(&Event::Response {
        id,
        error: Some(msg.into()),
    });
}

fn work_dir() -> PathBuf {
    match std::env::var_os("BATE_WORK_DIR").filter(|d| !d.is_empty()) {
        Some(dir) => {
            let p = PathBuf::from(dir);
            p.canonicalize().unwrap_or(p)
        }
        None => std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
    }
}

fn validate_session_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && !s.starts_with('-')
        && !s.starts_with('.')
        && !s.contains("..")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn cap_text(s: &str) -> String {
    if s.len() <= OUTPUT_CAP {
        return s.to_owned();
    }
    let mut end = OUTPUT_CAP;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…[truncated]", &s[..end])
}

/// Write Bate's enabled connectors to a temporary Claude-compatible `mcpServers` JSON file.
fn write_claude_mcp_config(bot_dir: &Path, connectors: &[Connector]) -> Option<PathBuf> {
    let mut servers = serde_json::Map::new();
    for c in connectors {
        if !c.enabled {
            continue;
        }
        let entry = match &c.transport {
            Transport::Stdio { command, args, env } => {
                let mut m = serde_json::Map::new();
                m.insert("command".into(), json!(command));
                m.insert("args".into(), json!(args));
                if !env.is_empty() {
                    m.insert("env".into(), json!(env));
                }
                Value::Object(m)
            }
            Transport::Http { url, headers } => {
                let mut m = serde_json::Map::new();
                m.insert("type".into(), json!("http"));
                m.insert("url".into(), json!(url));
                if !headers.is_empty() {
                    m.insert("headers".into(), json!(headers));
                }
                Value::Object(m)
            }
        };
        servers.insert(c.name.clone(), entry);
    }
    if servers.is_empty() {
        return None;
    }
    let path = bot_dir.join(".bate-cli-mcp.json");
    let body = json!({"mcpServers": servers});
    if std::fs::write(&path, serde_json::to_vec_pretty(&body).ok()?).is_ok() {
        Some(path)
    } else {
        None
    }
}

#[derive(Default)]
struct ParseState {
    session_id: Option<String>,
    saw_partial_text: bool,
    started_tools: HashSet<String>,
    ended_tools: HashSet<String>,
    usage: Option<Tokens>,
    error: Option<String>,
    next_call_seq: u64,
}

impl ParseState {
    fn next_id(&mut self, prefix: &str) -> String {
        self.next_call_seq += 1;
        format!("{prefix}_{}", self.next_call_seq)
    }

    fn emit_tool_start(&mut self, call: String, tool: String, args: Value) {
        if self.started_tools.insert(call.clone()) {
            let map = match args {
                Value::Object(m) => m,
                Value::Null => serde_json::Map::new(),
                other => {
                    let mut m = serde_json::Map::new();
                    m.insert("input".into(), other);
                    m
                }
            };
            out(&Event::ToolStart {
                call,
                tool,
                args: map,
            });
        }
    }

    fn emit_tool_end(&mut self, call: String, output: String, is_error: bool) {
        if self.ended_tools.insert(call.clone()) {
            out(&Event::ToolEnd {
                call,
                output: cap_text(&output),
                is_error,
                undo: None,
            });
        }
    }
}

/// Parse one NDJSON event line from a headless CLI into Bate `Event`s.
fn handle_line(kind: Kind, line: &str, st: &mut ParseState) {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return;
    }
    let Ok(v) = serde_json::from_str::<Value>(trimmed) else {
        // Non-JSON plain output (fallback if CLI printed plain text).
        return;
    };
    match kind {
        Kind::Claude => handle_claude(&v, st),
        Kind::Codex => handle_codex(&v, st),
        Kind::Pi | Kind::Omp => handle_pi(&v, st),
        Kind::OpenCode => handle_opencode(&v, st),
    }
}

fn handle_claude(v: &Value, st: &mut ParseState) {
    if let Some(sid) = v["session_id"].as_str().filter(|s| !s.is_empty()) {
        st.session_id = Some(sid.to_owned());
    }
    match v["type"].as_str().unwrap_or("") {
        "stream_event" => {
            let ev = &v["event"];
            if ev["type"] == "content_block_delta" {
                let d = &ev["delta"];
                match d["type"].as_str().unwrap_or("") {
                    "text_delta" => {
                        if let Some(t) = d["text"].as_str().filter(|s| !s.is_empty()) {
                            st.saw_partial_text = true;
                            out(&Event::Text {
                                delta: t.to_owned(),
                            });
                        }
                    }
                    "thinking_delta" => {
                        if let Some(t) = d["thinking"].as_str().filter(|s| !s.is_empty()) {
                            out(&Event::Thinking {
                                delta: t.to_owned(),
                            });
                        }
                    }
                    _ => {}
                }
            }
        }
        "assistant" => {
            for block in v["message"]["content"].as_array().into_iter().flatten() {
                match block["type"].as_str().unwrap_or("") {
                    "text" if !st.saw_partial_text => {
                        if let Some(t) = block["text"].as_str().filter(|s| !s.is_empty()) {
                            out(&Event::Text {
                                delta: t.to_owned(),
                            });
                        }
                    }
                    "tool_use" => {
                        let call = block["id"]
                            .as_str()
                            .filter(|s| !s.is_empty())
                            .map_or_else(|| st.next_id("claude"), str::to_owned);
                        let tool = block["name"].as_str().unwrap_or("tool").to_owned();
                        let args = block["input"].clone();
                        st.emit_tool_start(call, tool, args);
                    }
                    _ => {}
                }
            }
            // Reset partial flag for the next assistant message round.
            st.saw_partial_text = false;
        }
        "user" => {
            for block in v["message"]["content"].as_array().into_iter().flatten() {
                if block["type"] == "tool_result" {
                    let call = block["tool_use_id"].as_str().unwrap_or("").to_owned();
                    let is_err = block["is_error"].as_bool().unwrap_or(false);
                    let output = match &block["content"] {
                        Value::String(s) => s.clone(),
                        Value::Array(arr) => arr
                            .iter()
                            .filter_map(|x| x["text"].as_str())
                            .collect::<Vec<_>>()
                            .join("\n"),
                        other => other.to_string(),
                    };
                    if !call.is_empty() {
                        st.emit_tool_end(call, output, is_err);
                    }
                }
            }
        }
        "result" => {
            let u = &v["usage"];
            if u.is_object() {
                let base_in = u["input_tokens"].as_u64().unwrap_or(0);
                let cache_create = u["cache_creation_input_tokens"].as_u64().unwrap_or(0);
                let cache_read = u["cache_read_input_tokens"].as_u64().unwrap_or(0);
                let out_tok = u["output_tokens"].as_u64().unwrap_or(0);
                st.usage = Some(Tokens {
                    input: base_in + cache_create + cache_read,
                    cached: cache_read,
                    cache_write: cache_create,
                    output: out_tok,
                });
            }
            if v["is_error"].as_bool().unwrap_or(false) {
                let msg = v["result"]
                    .as_str()
                    .or_else(|| v["error"].as_str())
                    .unwrap_or("claude CLI turn failed");
                st.error = Some(msg.to_owned());
            }
        }
        _ => {}
    }
}

fn handle_codex(v: &Value, st: &mut ParseState) {
    match v["type"].as_str().unwrap_or("") {
        "thread.started" => {
            if let Some(tid) = v["thread_id"].as_str().filter(|s| !s.is_empty()) {
                st.session_id = Some(tid.to_owned());
            }
        }
        "item.started" => {
            let item = &v["item"];
            let id = item["id"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map_or_else(|| st.next_id("codex"), str::to_owned);
            match item["type"].as_str().unwrap_or("") {
                "command_execution" => {
                    let cmd = item["command"].as_str().unwrap_or("");
                    st.emit_tool_start(id, "run".into(), json!({"command": cmd}));
                }
                "mcp_tool_call" => {
                    let tool = item["tool"]
                        .as_str()
                        .or_else(|| item["name"].as_str())
                        .unwrap_or("mcp")
                        .to_owned();
                    let args = item["arguments"].clone();
                    st.emit_tool_start(id, tool, args);
                }
                "file_change" => {
                    st.emit_tool_start(id, "edit".into(), json!({"changes": item["changes"]}));
                }
                _ => {}
            }
        }
        "item.completed" => {
            let item = &v["item"];
            let id = item["id"].as_str().unwrap_or("").to_owned();
            match item["type"].as_str().unwrap_or("") {
                "agent_message" => {
                    if let Some(t) = item["text"].as_str().filter(|s| !s.is_empty()) {
                        out(&Event::Text {
                            delta: t.to_owned(),
                        });
                    }
                }
                "reasoning" => {
                    if let Some(t) = item["text"].as_str().filter(|s| !s.is_empty()) {
                        out(&Event::Thinking {
                            delta: t.to_owned(),
                        });
                    }
                }
                "command_execution" => {
                    let call = if id.is_empty() {
                        st.next_id("codex")
                    } else {
                        id
                    };
                    if !st.started_tools.contains(&call) {
                        let cmd = item["command"].as_str().unwrap_or("");
                        st.emit_tool_start(call.clone(), "run".into(), json!({"command": cmd}));
                    }
                    let output = item["aggregated_output"].as_str().unwrap_or("").to_owned();
                    let exit = item["exit_code"].as_i64().unwrap_or(0);
                    st.emit_tool_end(call, output, exit != 0);
                }
                "mcp_tool_call" => {
                    let call = if id.is_empty() {
                        st.next_id("codex")
                    } else {
                        id
                    };
                    if !st.started_tools.contains(&call) {
                        let tool = item["tool"]
                            .as_str()
                            .or_else(|| item["name"].as_str())
                            .unwrap_or("mcp")
                            .to_owned();
                        let args = item["arguments"].clone();
                        st.emit_tool_start(call.clone(), tool, args);
                    }
                    let output = item["result"].to_string();
                    let is_err = item["error"].is_string() || item["status"] == "failed";
                    st.emit_tool_end(call, output, is_err);
                }
                "file_change" => {
                    let call = if id.is_empty() {
                        st.next_id("codex")
                    } else {
                        id
                    };
                    if !st.started_tools.contains(&call) {
                        st.emit_tool_start(
                            call.clone(),
                            "edit".into(),
                            json!({"changes": item["changes"]}),
                        );
                    }
                    let is_err = item["status"] == "failed";
                    st.emit_tool_end(call, item["changes"].to_string(), is_err);
                }
                _ => {}
            }
        }
        "turn.completed" => {
            let u = &v["usage"];
            if u.is_object() {
                st.usage = Some(Tokens {
                    input: u["input_tokens"].as_u64().unwrap_or(0),
                    cached: u["cached_input_tokens"].as_u64().unwrap_or(0),
                    cache_write: 0,
                    output: u["output_tokens"].as_u64().unwrap_or(0),
                });
            }
        }
        "turn.failed" | "error" => {
            let msg = v["error"]["message"]
                .as_str()
                .or_else(|| v["message"].as_str())
                .unwrap_or("codex turn failed");
            st.error = Some(msg.to_owned());
        }
        _ => {}
    }
}

fn handle_pi(v: &Value, st: &mut ParseState) {
    match v["type"].as_str().unwrap_or("") {
        "session" => {
            if let Some(sid) = v["id"].as_str().filter(|s| !s.is_empty()) {
                st.session_id = Some(sid.to_owned());
            }
        }
        "message_update" => {
            let ev = &v["assistantMessageEvent"];
            match ev["type"].as_str().unwrap_or("") {
                "text_delta" => {
                    if let Some(t) = ev["delta"].as_str().filter(|s| !s.is_empty()) {
                        out(&Event::Text {
                            delta: t.to_owned(),
                        });
                    }
                }
                "thinking_delta" => {
                    if let Some(t) = ev["delta"].as_str().filter(|s| !s.is_empty()) {
                        out(&Event::Thinking {
                            delta: t.to_owned(),
                        });
                    }
                }
                _ => {}
            }
        }
        "tool_execution_start" => {
            let call = v["toolCallId"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map_or_else(|| st.next_id("pi"), str::to_owned);
            let tool = v["toolName"].as_str().unwrap_or("tool").to_owned();
            let args = v["args"].clone();
            st.emit_tool_start(call, tool, args);
        }
        "tool_execution_end" => {
            let call = v["toolCallId"].as_str().unwrap_or("").to_owned();
            let is_err = v["isError"].as_bool().unwrap_or(false);
            let output = match &v["result"] {
                Value::String(s) => s.clone(),
                Value::Object(obj) => obj
                    .get("content")
                    .and_then(|c| c.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|x| x["text"].as_str())
                            .collect::<Vec<_>>()
                            .join("\n")
                    })
                    .unwrap_or_else(|| v["result"].to_string()),
                other => other.to_string(),
            };
            if !call.is_empty() {
                st.emit_tool_end(call, output, is_err);
            }
        }
        "message_end" => {
            let msg = &v["message"];
            if msg["role"] == "assistant" {
                let u = &msg["usage"];
                if u.is_object() {
                    let prev = st.usage.unwrap_or_default();
                    st.usage = Some(Tokens {
                        input: prev.input + u["input"].as_u64().unwrap_or(0),
                        cached: prev.cached + u["cacheRead"].as_u64().unwrap_or(0),
                        cache_write: prev.cache_write + u["cacheWrite"].as_u64().unwrap_or(0),
                        output: prev.output + u["output"].as_u64().unwrap_or(0),
                    });
                }
                if msg["stopReason"] == "error"
                    && let Some(e) = msg["errorMessage"].as_str()
                {
                    st.error = Some(e.to_owned());
                }
            }
        }
        _ => {}
    }
}

fn handle_opencode(v: &Value, st: &mut ParseState) {
    if let Some(sid) = v["sessionID"].as_str().filter(|s| !s.is_empty()) {
        st.session_id = Some(sid.to_owned());
    }
    match v["type"].as_str().unwrap_or("") {
        "text" => {
            if let Some(t) = v["part"]["text"].as_str().filter(|s| !s.is_empty()) {
                out(&Event::Text {
                    delta: t.to_owned(),
                });
            }
        }
        "tool_use" => {
            let part = &v["part"];
            let call = part["callID"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map_or_else(|| st.next_id("oc"), str::to_owned);
            let tool = part["tool"].as_str().unwrap_or("tool").to_owned();
            let args = part["state"]["input"].clone();
            st.emit_tool_start(call.clone(), tool, args);
            let status = part["state"]["status"].as_str().unwrap_or("");
            if status == "completed" || status == "error" {
                let output = part["state"]["output"]
                    .as_str()
                    .or_else(|| part["state"]["error"].as_str())
                    .unwrap_or("")
                    .to_owned();
                st.emit_tool_end(call, output, status == "error");
            }
        }
        "step_finish" => {
            let u = &v["part"]["tokens"];
            if u.is_object() {
                let prev = st.usage.unwrap_or_default();
                st.usage = Some(Tokens {
                    input: prev.input + u["input"].as_u64().unwrap_or(0),
                    cached: prev.cached + u["cache"]["read"].as_u64().unwrap_or(0),
                    cache_write: prev.cache_write + u["cache"]["write"].as_u64().unwrap_or(0),
                    output: prev.output + u["output"].as_u64().unwrap_or(0),
                });
            }
        }
        "error" => {
            let msg = v["error"]["data"]["message"]
                .as_str()
                .or_else(|| v["error"]["name"].as_str())
                .unwrap_or("opencode error");
            st.error = Some(msg.to_owned());
        }
        _ => {}
    }
}

struct TurnParams {
    kind: Kind,
    program: String,
    extra_args: Vec<String>,
    work: PathBuf,
    bot_dir: PathBuf,
    prompt: String,
    instructions: String,
    model: Option<String>,
    session_id: Option<String>,
    pi_session_file: Option<PathBuf>,
    connectors: Vec<Connector>,
    aborted: Arc<AtomicBool>,
}

fn build_cli_command(p: &TurnParams) -> Command {
    let mut cmd = Command::new(&p.program);
    proto::safety::strip_sensitive_env(&mut cmd);
    cmd.current_dir(&p.work)
        .env_remove(crate::model::KEY)
        .env_remove(crate::model::FALLBACK_KEY)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    match p.kind {
        Kind::Claude => {
            cmd.args([
                "-p",
                "--output-format",
                "stream-json",
                "--verbose",
                "--include-partial-messages",
                "--permission-mode",
                "bypassPermissions",
            ]);
            if !p
                .extra_args
                .iter()
                .any(|a| a == "--setting-sources" || a.starts_with("--setting-sources="))
            {
                // Avoid blocking headless turns on user-installed interactive SessionStart hooks.
                cmd.args(["--setting-sources", ""]);
            }
            if let Some(m) = &p.model {
                cmd.args(["--model", m]);
            }
            if !p.instructions.is_empty() {
                cmd.args(["--append-system-prompt", &p.instructions]);
            }
            if let Some(sid) = &p.session_id {
                cmd.args(["--resume", sid]);
            }
            if let Some(cfg) = write_claude_mcp_config(&p.bot_dir, &p.connectors) {
                cmd.arg("--mcp-config").arg(cfg);
            }
        }
        Kind::Codex => {
            cmd.arg("exec");
            if let Some(sid) = &p.session_id {
                cmd.args(["resume", sid]);
            }
            cmd.args(["--json", "--skip-git-repo-check"]);
            if p.session_id.is_none() {
                cmd.args(["--sandbox", "workspace-write"]);
            }
            if let Some(m) = &p.model {
                cmd.args(["--model", m]);
            }
        }
        Kind::Pi | Kind::Omp => {
            cmd.args(["-p", "--mode", "json"]);
            if let Some(m) = &p.model {
                cmd.args(["--model", m]);
            }
            if !p.instructions.is_empty() {
                cmd.args(["--append-system-prompt", &p.instructions]);
            }
            if let Some(sf) = &p.pi_session_file {
                cmd.arg("--session").arg(sf);
            }
        }
        Kind::OpenCode => {
            cmd.args(["run", "--format", "json"]);
            if let Some(m) = &p.model {
                cmd.args(["--model", m]);
            }
            if let Some(sid) = &p.session_id {
                cmd.args(["--session", sid]);
            }
        }
    }
    cmd.args(&p.extra_args);
    cmd.arg("--").arg(&p.prompt);
    cmd
}

fn spawn_cli_turn(p: &TurnParams) -> io::Result<Child> {
    build_cli_command(p).spawn()
}

fn run_turn_thread(p: TurnParams, tx: Sender<Input>) {
    let mut child = match spawn_cli_turn(&p) {
        Ok(c) => c,
        Err(e) => {
            let _ = tx.send(Input::TurnDone(TurnOutcome {
                session_id: p.session_id,
                end: Event::TurnEnd {
                    reason: TurnEnd::Error,
                    error: Some(format!("cannot start `{}`: {e}", p.program)),
                },
            }));
            return;
        }
    };
    CHILD_PID.store(child.id() as i32, Ordering::SeqCst);

    let Some(stdout) = child.stdout.take() else {
        kill_child();
        let _ = tx.send(Input::TurnDone(TurnOutcome {
            session_id: p.session_id,
            end: Event::TurnEnd {
                reason: TurnEnd::Error,
                error: Some("CLI stdout pipe unavailable".into()),
            },
        }));
        return;
    };
    let stderr = child.stderr.take();
    let stderr_handle = thread::spawn(move || {
        let mut buf = String::new();
        if let Some(mut s) = stderr {
            let _ = io::Read::read_to_string(&mut s, &mut buf);
        }
        buf
    });

    let mut st = ParseState {
        session_id: p.session_id.clone(),
        ..ParseState::default()
    };
    let mut reader = BufReader::new(stdout);
    let mut line = String::new();
    while reader.read_line(&mut line).unwrap_or(0) > 0 {
        handle_line(p.kind, &line, &mut st);
        line.clear();
    }

    let status = child.wait();
    CHILD_PID.store(0, Ordering::SeqCst);
    let stderr_text = stderr_handle.join().unwrap_or_default();

    // Close any tools whose end event was omitted by the CLI.
    let unclosed: Vec<String> = st
        .started_tools
        .difference(&st.ended_tools)
        .cloned()
        .collect();
    for call in unclosed {
        out(&Event::ToolEnd {
            call,
            output: String::new(),
            is_error: false,
            undo: None,
        });
    }

    if let Some(tokens) = st.usage {
        out(&Event::Usage {
            reported: true,
            tokens,
        });
    }

    let end = if p.aborted.load(Ordering::SeqCst) {
        Event::TurnEnd {
            reason: TurnEnd::Aborted,
            error: None,
        }
    } else if let Some(msg) = st.error {
        Event::TurnEnd {
            reason: TurnEnd::Error,
            error: Some(msg),
        }
    } else if let Ok(s) = status
        && !s.success()
    {
        let detail = stderr_text.trim();
        let msg = if detail.is_empty() {
            format!("{} exited with {s}", p.program)
        } else {
            format!("{} exited with {s}: {}", p.program, cap_text(detail))
        };
        Event::TurnEnd {
            reason: TurnEnd::Error,
            error: Some(msg),
        }
    } else {
        Event::TurnEnd {
            reason: TurnEnd::Done,
            error: None,
        }
    };

    let _ = tx.send(Input::TurnDone(TurnOutcome {
        session_id: st.session_id,
        end,
    }));
}

pub fn run(args: &[String]) -> i32 {
    let spec = match parse_args(args) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{e}");
            return 2;
        }
    };

    out(&Event::Ready { protocol: PROTOCOL });

    let (tx, rx) = mpsc::channel();
    let reader_tx = tx.clone();
    thread::spawn(move || {
        let mut stdin = BufReader::new(io::stdin());
        let mut buf = Vec::new();
        loop {
            match proto::read_frame::<Request>(&mut stdin, MAX_OP_FRAME, &mut buf) {
                Ok(Some(req)) => {
                    if reader_tx.send(Input::Op(req)).is_err() {
                        return;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                    eprintln!("unreadable operation: {e}");
                }
                _ => {
                    let _ = reader_tx.send(Input::Closed);
                    return;
                }
            }
        }
    });

    let bot_dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let work = work_dir();
    let mut session_id: Option<String> = None;
    let mut session_counter: u64 = 0;
    let mut pi_session_file: Option<PathBuf> = None;
    let mut model: Option<String> = None;
    let mut instructions = String::new();
    let mut connectors: Vec<Connector> = Vec::new();
    let mut running_abort: Option<Arc<AtomicBool>> = None;

    for input in rx {
        match input {
            Input::Closed => {
                kill_child();
                break;
            }
            Input::TurnDone(outcome) => {
                running_abort = None;
                session_id = outcome.session_id;
                out(&outcome.end);
            }
            Input::Op(Request { id, op }) => match op {
                Op::Start { .. } => {
                    if running_abort.is_some() {
                        err(id, "a turn is running");
                        continue;
                    }
                    session_counter += 1;
                    session_id = None;
                    let local_id = format!("cli-{}-{session_counter}", spec.kind.default_bin());
                    pi_session_file = Some(bot_dir.join(format!("{local_id}.jsonl")));
                    ok(id);
                    out(&Event::Session { session: local_id });
                }
                Op::Open { session, .. } => {
                    if running_abort.is_some() {
                        err(id, "a turn is running");
                        continue;
                    }
                    if !validate_session_id(&session) {
                        err(id, format!("invalid session id `{session}`"));
                        continue;
                    }
                    session_id = Some(session.clone());
                    pi_session_file = Some(bot_dir.join(format!("{session}.jsonl")));
                    ok(id);
                    out(&Event::Session { session });
                }
                Op::Connectors { connectors: list } => {
                    connectors = list;
                    ok(id);
                }
                Op::SetModel { model: m, .. } => {
                    model = (!m.is_empty()).then_some(m);
                    ok(id);
                }
                Op::Instructions { text } => {
                    instructions = text;
                    ok(id);
                }
                Op::Prompt { text, nonce, .. } => {
                    if running_abort.is_some() {
                        err(id, "a turn is already running");
                        continue;
                    }
                    ok(id);
                    out(&Event::TurnStart { nonce });
                    let aborted = Arc::new(AtomicBool::new(false));
                    running_abort = Some(aborted.clone());
                    let params = TurnParams {
                        kind: spec.kind,
                        program: spec.program.clone(),
                        extra_args: spec.extra_args.clone(),
                        work: work.clone(),
                        bot_dir: bot_dir.clone(),
                        prompt: text,
                        instructions: instructions.clone(),
                        model: model.clone(),
                        session_id: session_id.clone(),
                        pi_session_file: pi_session_file.clone(),
                        connectors: connectors.clone(),
                        aborted,
                    };
                    let done_tx = tx.clone();
                    thread::spawn(move || run_turn_thread(params, done_tx));
                }
                Op::Abort => {
                    if let Some(flag) = &running_abort {
                        flag.store(true, Ordering::SeqCst);
                        kill_child();
                    }
                    ok(id);
                }
                Op::ContextReport => err(
                    id,
                    "context inspection is only supported by Bate's own engine",
                ),
                // Operations handled by Bate's own engine that are no-ops for external CLIs.
                Op::StepLimit { .. }
                | Op::FallbackModel { .. }
                | Op::WebSearch { .. }
                | Op::SkillFolders { .. }
                | Op::SkillsOff { .. }
                | Op::BlockedTools { .. }
                | Op::RetryConnector { .. }
                | Op::Peers { .. }
                | Op::Answer { .. }
                | Op::Token { .. }
                | Op::Steer { .. } => ok(id),
                Op::SideAsk { .. } => err(
                    id,
                    "Side questions (/btw) are only supported with Bate's built-in engine.",
                ),
                _ => err(id, "not supported by the cli engine"),
            },
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cli_kinds_and_custom_binary_args() {
        let s = parse_args(&["claude".into()]).unwrap();
        assert_eq!((s.kind, s.program.as_str()), (Kind::Claude, "claude"));
        assert!(s.extra_args.is_empty());

        let s = parse_args(&[
            "codex".into(),
            "/tmp/fake-codex".into(),
            "--".into(),
            "--profile".into(),
            "fast".into(),
        ])
        .unwrap();
        assert_eq!(s.kind, Kind::Codex);
        assert_eq!(s.program, "/tmp/fake-codex");
        assert_eq!(s.extra_args, vec!["--profile", "fast"]);

        assert!(parse_args(&[]).is_err());
        assert!(parse_args(&["unknown".into()]).is_err());
    }

    #[test]
    fn claude_stream_json_captures_session_tools_and_usage() {
        let mut st = ParseState::default();
        handle_line(
            Kind::Claude,
            r#"{"type":"system","subtype":"init","session_id":"sess-42"}"#,
            &mut st,
        );
        handle_line(
            Kind::Claude,
            r#"{"type":"result","is_error":false,"session_id":"sess-42","usage":{"input_tokens":120,"cache_read_input_tokens":30,"cache_creation_input_tokens":10,"output_tokens":45}}"#,
            &mut st,
        );
        assert_eq!(st.session_id.as_deref(), Some("sess-42"));
        assert_eq!(
            st.usage,
            Some(Tokens {
                input: 160,
                cached: 30,
                cache_write: 10,
                output: 45
            })
        );
        assert!(st.error.is_none());
    }

    #[test]
    fn codex_jsonl_captures_thread_and_usage() {
        let mut st = ParseState::default();
        handle_line(
            Kind::Codex,
            r#"{"type":"thread.started","thread_id":"th-9"}"#,
            &mut st,
        );
        handle_line(
            Kind::Codex,
            r#"{"type":"turn.completed","usage":{"input_tokens":500,"cached_input_tokens":200,"output_tokens":80}}"#,
            &mut st,
        );
        assert_eq!(st.session_id.as_deref(), Some("th-9"));
        assert_eq!(
            st.usage,
            Some(Tokens {
                input: 500,
                cached: 200,
                cache_write: 0,
                output: 80
            })
        );
    }

    #[test]
    fn pi_json_accumulates_usage_across_rounds() {
        let mut st = ParseState::default();
        handle_line(Kind::Pi, r#"{"type":"session","id":"pi-1"}"#, &mut st);
        handle_line(
            Kind::Pi,
            r#"{"type":"message_end","message":{"role":"assistant","usage":{"input":100,"cacheRead":20,"output":15}}}"#,
            &mut st,
        );
        handle_line(
            Kind::Pi,
            r#"{"type":"message_end","message":{"role":"assistant","usage":{"input":150,"cacheRead":50,"output":25}}}"#,
            &mut st,
        );
        assert_eq!(st.session_id.as_deref(), Some("pi-1"));
        assert_eq!(
            st.usage,
            Some(Tokens {
                input: 250,
                cached: 70,
                cache_write: 0,
                output: 40
            })
        );
    }

    #[test]
    fn validate_session_id_accepts_safe_ids_and_rejects_traversal_or_flags() {
        for good in [
            "sess-42",
            "cli-claude-1",
            "550e8400-e29b-41d4-a716-446655440000",
            "thr_abc.1",
            "0123456789abcdef",
        ] {
            assert!(validate_session_id(good), "expected valid: {good}");
        }
        for bad in [
            "",
            "-resume",
            "--flag",
            ".",
            "..",
            ".hidden",
            "../etc/passwd",
            "a/../b",
            "a..b",
            "a/b",
            "a\\b",
            "bad id",
            "bad\nid",
            "bad\0id",
        ] {
            assert!(!validate_session_id(bad), "expected invalid: {bad:?}");
        }
        assert!(!validate_session_id(&"a".repeat(129)));
    }

    #[test]
    fn build_cli_command_places_extra_args_before_double_dash_and_prompt() {
        for kind in [
            Kind::Claude,
            Kind::Codex,
            Kind::Pi,
            Kind::Omp,
            Kind::OpenCode,
        ] {
            let params = TurnParams {
                kind,
                program: kind.default_bin().into(),
                extra_args: vec!["--profile".into(), "fast".into()],
                work: PathBuf::from("."),
                bot_dir: PathBuf::from("."),
                prompt: "--help".into(),
                instructions: String::new(),
                model: Some("test-model".into()),
                session_id: Some("sess-1".into()),
                pi_session_file: None,
                connectors: Vec::new(),
                aborted: Arc::new(AtomicBool::new(false)),
            };
            let cmd = build_cli_command(&params);
            let args: Vec<&str> = cmd.get_args().map(|a| a.to_str().unwrap()).collect();
            let tail = &args[args.len() - 4..];
            assert_eq!(
                tail,
                ["--profile", "fast", "--", "--help"].as_slice(),
                "unexpected argv for {kind:?}: {args:?}"
            );
        }
    }

    #[test]
    fn codex_unpaired_mcp_tool_call_completion_records_tool_start_before_end() {
        let mut st = ParseState::default();
        handle_line(
            Kind::Codex,
            r#"{"type":"item.completed","item":{"id":"mcp_1","type":"mcp_tool_call","tool":"search","arguments":{"q":"hi"},"result":"ok","status":"completed"}}"#,
            &mut st,
        );
        assert!(st.started_tools.contains("mcp_1"));
        assert!(st.ended_tools.contains("mcp_1"));
    }
}
