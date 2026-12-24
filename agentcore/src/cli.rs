//! `agentcore cli <kind> [program] [-- extra_args...]`: an engine that drives an installed
//! coding CLI directly (`claude`, `codex`, `pi`, `omp`, `opencode`) over headless JSON-lines
//! without needing an npm ACP adapter. Speaks the exact same Bate engine protocol (`PROTOCOL.md`)
//! on stdin/stdout as `agentcore` and `agentcore acp`.

use crate::tools::{OUTPUT_CAP, kill_group, lock};
use proto::agents::{Agent, Cli as Kind, Plan, Resume, cli_rest};
use proto::connectors::{Connector, Transport};
use proto::safety::{redact_tool_json, redact_tool_secrets};
use proto::{
    Event, MAX_EVENT_FRAME, MAX_OP_FRAME, Op, PROTOCOL, Request, Tokens, TurnEnd, TurnMode,
};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;

/// Maximum stderr bytes kept in memory for CLI failure diagnostics; remaining bytes are drained.
const STDERR_CAP: usize = OUTPUT_CAP;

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
    let (program, extra_args) = cli_rest(&args[1..]);
    kind.check_args(extra_args)?;
    let program = program.unwrap_or(kind.default_bin()).to_owned();
    let extra_args = extra_args.to_vec();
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

/// The running CLI's process group, or 0. A CLI is started under this lock, so an abort either
/// comes first, and nothing starts, or finds the group to kill.
static CHILD_PID: Mutex<i32> = Mutex::new(0);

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
    let pid = std::mem::take(&mut *lock(&CHILD_PID));
    if pid > 0 {
        kill_group(pid);
    }
}

/// Ensures the child's entire process group (including any grandchildren) is terminated when the
/// turn exits, errors, aborts, or unwinds.
struct ChildGroupGuard(i32);

impl Drop for ChildGroupGuard {
    fn drop(&mut self) {
        let mut running = lock(&CHILD_PID);
        if *running == self.0 {
            *running = 0;
        }
        drop(running);
        if self.0 > 0 {
            kill_group(self.0);
        }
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

/// RAII guard for a per-turn private `0o700` directory holding a `0o600` config file.
/// Removed automatically when the turn finishes.
struct TempConfig {
    dir: PathBuf,
    path: PathBuf,
}

impl TempConfig {
    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempConfig {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
        let _ = fs::remove_dir(&self.dir);
    }
}

fn write_private_file(path: &Path, body: &[u8]) -> io::Result<()> {
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    file.write_all(body)?;
    file.flush()?;
    Ok(())
}

/// Write Bate's enabled connectors to a per-turn `0o600` Claude-compatible `mcpServers` JSON file
/// inside a private `0o700` temporary directory, never inside the bot workspace.
fn write_claude_mcp_config_in(
    base_dir: &Path,
    connectors: &[Connector],
) -> io::Result<Option<TempConfig>> {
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
        return Ok(None);
    }

    let body = serde_json::to_vec_pretty(&json!({"mcpServers": servers}))
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    write_private_config_in(base_dir, "mcp.json", &body).map(Some)
}

/// Write `body` as `name` in a new private directory under `base_dir`.
fn write_private_config_in(base_dir: &Path, name: &str, body: &[u8]) -> io::Result<TempConfig> {
    static SEQ: AtomicU64 = AtomicU64::new(1);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let rand = crate::session::new_id().unwrap_or_else(|_| format!("{seq}"));
    let dir = base_dir.join(format!("bate-cli-mcp-{}-{seq}-{rand}", std::process::id()));
    DirBuilder::new().mode(0o700).create(&dir)?;
    if let Err(e) = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)) {
        let _ = fs::remove_dir(&dir);
        return Err(e);
    }

    let path = dir.join(name);
    if let Err(e) = write_private_file(&path, body) {
        let _ = fs::remove_file(&path);
        let _ = fs::remove_dir(&dir);
        return Err(e);
    }
    Ok(TempConfig { dir, path })
}

fn format_tool_output(raw: String) -> String {
    let (redacted, kinds) = redact_tool_secrets(&raw);
    let capped = cap_text(&redacted);
    if kinds.is_empty() {
        capped
    } else {
        format!(
            "{capped}\n[secret redaction: removed {} before sending to the model]",
            kinds.join(", ")
        )
    }
}

fn read_bounded_stderr(mut reader: impl Read, cap: usize) -> String {
    let mut kept = Vec::new();
    let mut truncated = false;
    let mut chunk = [0u8; 4096];
    loop {
        match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                if kept.len() < cap {
                    let room = cap - kept.len();
                    let take = n.min(room);
                    kept.extend_from_slice(&chunk[..take]);
                    if take < n {
                        truncated = true;
                    }
                } else {
                    truncated = true;
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    let text = String::from_utf8_lossy(&kept);
    let (redacted, _) = redact_tool_secrets(&text);
    if truncated {
        format!("{redacted}…[truncated]")
    } else {
        redacted
    }
}

#[derive(Default)]
struct ParseState {
    session_id: Option<String>,
    saw_partial_text: bool,
    started_tools: HashSet<String>,
    /// Calls of Bate's own tools, held until they are over: the service decides whether they
    /// are shown besides its own rows.
    bridged: HashMap<String, (String, Value)>,
    ended_tools: HashSet<String>,
    usage: Option<Tokens>,
    error: Option<String>,
    next_call_seq: u64,
    /// The turn asks through the `bate` server, so the CLI's first `system` message must show it
    /// connected.
    expect_bridge: bool,
}

impl ParseState {
    fn next_id(&mut self, prefix: &str) -> String {
        self.next_call_seq += 1;
        format!("{prefix}_{}", self.next_call_seq)
    }

    fn emit_tool_start(&mut self, call: String, tool: String, args: Value) {
        if let Some(tool) = proto::tooldefs::bridge_tool(&tool) {
            self.bridged.insert(call, (tool.to_owned(), args));
            return;
        }
        if self.started_tools.insert(call.clone()) {
            out(&Event::ToolStart {
                call,
                tool,
                args: shown_args(&args),
            });
        }
    }

    fn emit_tool_end(&mut self, call: String, output: String, is_error: bool) {
        if let Some((tool, args)) = self.bridged.remove(&call) {
            out(&Event::BridgeReport {
                call,
                tool,
                args: shown_args(&args),
                output: format_tool_output(output),
                is_error,
            });
        } else if self.ended_tools.insert(call.clone()) {
            out(&Event::ToolEnd {
                call,
                output: format_tool_output(output),
                is_error,
                undo: None,
            });
        }
    }
}

/// A call's arguments as they are shown.
fn shown_args(args: &Value) -> serde_json::Map<String, Value> {
    match redact_tool_json(args) {
        Value::Object(m) => m,
        Value::Null => serde_json::Map::new(),
        other => {
            let mut m = serde_json::Map::new();
            m.insert("input".into(), other);
            m
        }
    }
}

/// The tool of a `codex` MCP call; one of Bate's bridge is named with it.
fn codex_mcp_tool(item: &Value) -> String {
    let tool = (item["tool"].as_str())
        .or_else(|| item["name"].as_str())
        .unwrap_or("mcp");
    match item["server"].as_str() {
        Some("bate") => format!("mcp__bate__{tool}"),
        _ => tool.to_owned(),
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
        "system" if v["subtype"] == "init" && st.expect_bridge => {
            st.expect_bridge = false;
            let status = v["mcp_servers"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|s| s["name"] == "bate")
                .and_then(|s| s["status"].as_str());
            if status != Some("connected") {
                let seen = status.unwrap_or("missing");
                st.error = Some(format!(
                    "the `bate` tool server is not connected (status: {}), so shell and web tools cannot ask you; the turn was stopped",
                    cap_text(seen)
                ));
                kill_child();
            }
        }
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
                    let tool = codex_mcp_tool(item);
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
                        let tool = codex_mcp_tool(item);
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
    prompt: String,
    mode: TurnMode,
    instructions: String,
    model: Option<String>,
    session_id: Option<String>,
    pi_session_file: Option<PathBuf>,
    connectors: Vec<Connector>,
    aborted: Arc<AtomicBool>,
}

/// True when Bate's own tool bridge is among the turn's connectors.
fn bridge_on(p: &TurnParams) -> bool {
    p.connectors.iter().any(|c| c.name == "bate" && c.enabled)
}

/// Names Bate's bridge to `codex` as an MCP server, by settings of this one run: nothing of the
/// person's own files changes. Its token goes by the environment, not the command line. Bate asks
/// the person about each call itself, and a question may stay open for days, so `codex` neither
/// asks on top of that nor gives up after its usual minute.
fn give_codex_the_bridge(cmd: &mut Command, connectors: &[Connector]) {
    let bridge = connectors.iter().find_map(|c| match &c.transport {
        Transport::Stdio { command, args, env } if c.name == "bate" && c.enabled => {
            Some((command, args, env))
        }
        _ => None,
    });
    let Some((command, args, env)) = bridge else {
        return;
    };
    cmd.envs(env);
    let names: Vec<&String> = env.keys().collect();
    // JSON's strings and arrays of strings are TOML's.
    for (key, value) in [
        ("command", json!(command)),
        ("args", json!(args)),
        ("env_vars", json!(names)),
        ("default_tools_approval_mode", json!("approve")),
        ("tool_timeout_sec", json!(7 * 24 * 60 * 60)),
        // The permission prompt of `claude`.
        ("disabled_tools", json!(["approve"])),
    ] {
        cmd.arg("-c").arg(format!("mcp_servers.bate.{key}={value}"));
    }
    // The token is for the bridge's server, not for the commands `codex` runs: they get it
    // empty. `set` is applied after the person's own exclusions, and this sets one key of it,
    // where a list of exclusions given here would replace theirs.
    let empty = r#"shell_environment_policy.set.BATE_MCP_BRIDGE_TOKEN="""#;
    cmd.arg("-c").arg(empty);
}

fn build_cli_command(p: &TurnParams) -> io::Result<(Command, Option<TempConfig>)> {
    build_cli_command_in(p, &std::env::temp_dir())
}

fn build_cli_command_in(
    p: &TurnParams,
    mcp_temp_base: &Path,
) -> io::Result<(Command, Option<TempConfig>)> {
    if p.mode != TurnMode::Act && Agent::Cli(p.kind).capabilities().plan == Plan::Refused {
        let bin = p.kind.default_bin();
        let why = if p.mode.is_plan() {
            format!(
                "plan mode cannot be enforced for {bin}: it would run with write access; turn plan mode off or use a different agent"
            )
        } else {
            format!(
                "a run nobody started only reads, and {bin} cannot be held to that: it would run with write access; use a different agent for this routine"
            )
        };
        return Err(io::Error::new(io::ErrorKind::InvalidInput, why));
    }
    let mut cmd = Command::new(&p.program);
    proto::safety::apply_child_env(&mut cmd, &proto::safety::PROXY_ENV);
    cmd.current_dir(&p.work)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);

    let mut mcp_guard = None;
    match p.kind {
        Kind::Claude => {
            cmd.args([
                "-p",
                "--output-format",
                "stream-json",
                "--verbose",
                "--include-partial-messages",
            ]);
            // Headless, nobody can answer a permission prompt, so what is not allowed here is
            // denied. A run that only reads has the tools that read and no others, so nothing
            // is accepted unasked. Act with the bridge on: the CLI asks the bridge's `approve`
            // tool about file changes, shell and web work, so the person's permission levels
            // decide them; only Bate's own bridged tools are pre-approved, because the service
            // asks before it runs them, and `--strict-mcp-config` keeps other MCP servers out.
            // Act without the bridge (the bot's connectors are off): there is nobody to ask, so
            // edits are accepted, confined by the engine's sandbox to the folders the bot may
            // write, and the level of `write` does not hold.
            match p.mode {
                TurnMode::Plan => {
                    cmd.args(["--permission-mode", "plan"]);
                }
                TurnMode::Act => {
                    let mode = if bridge_on(p) {
                        "default"
                    } else {
                        "acceptEdits"
                    };
                    cmd.args(["--permission-mode", mode]);
                }
                TurnMode::ReadOnly => {
                    cmd.args(["--permission-mode", "default"]);
                    cmd.args(["--tools", "Read,Glob,Grep"]);
                }
            }
            if !p.mode.is_plan() && bridge_on(p) {
                cmd.args(["--allowedTools", "mcp__bate"]);
                cmd.args(["--permission-prompt-tool", "mcp__bate__approve"]);
            }
            // No server from the user's or the project's settings may pass for `bate`, and in a
            // run that only reads none of theirs is there at all.
            if bridge_on(p) || p.mode == TurnMode::ReadOnly {
                cmd.arg("--strict-mcp-config");
            }
            // No allow rules or hooks from the user's or the project's settings: they would
            // decide in the person's place, and an interactive hook blocks a headless turn.
            cmd.args(["--setting-sources", ""]);
            if let Some(m) = &p.model {
                cmd.args(["--model", m]);
            }
            if !p.instructions.is_empty() {
                cmd.args(["--append-system-prompt", &p.instructions]);
            }
            if let Some(sid) = &p.session_id {
                cmd.args(["--resume", sid]);
            }
            if let Some(cfg) = write_claude_mcp_config_in(mcp_temp_base, &p.connectors)? {
                cmd.arg("--mcp-config").arg(cfg.path());
                mcp_guard = Some(cfg);
            }
        }
        Kind::Codex => {
            cmd.arg("exec");
            let sandbox = match p.mode {
                TurnMode::Act => "workspace-write",
                TurnMode::Plan | TurnMode::ReadOnly => "read-only",
            };
            // Before `resume`, which takes no `--sandbox` of its own.
            cmd.args(["--sandbox", sandbox]);
            if p.mode == TurnMode::ReadOnly {
                cmd.args(["-c", "web_search=\"disabled\""]);
            }
            if let Some(sid) = &p.session_id {
                cmd.args(["resume", sid]);
            }
            cmd.args(["--json", "--skip-git-repo-check"]);
            // The person's own settings may name a reviewer that decides, with no person, what
            // leaves the sandbox, or open the sandbox wider: neither holds for a bot.
            for setting in [
                r#"approvals_reviewer="user""#,
                r#"approval_policy="never""#,
                "sandbox_workspace_write.network_access=false",
                "sandbox_workspace_write.writable_roots=[]",
            ] {
                cmd.args(["-c", setting]);
            }
            if let Some(m) = &p.model {
                cmd.args(["--model", m]);
            }
            if !p.mode.is_plan() {
                give_codex_the_bridge(&mut cmd, &p.connectors);
            }
        }
        Kind::Pi | Kind::Omp => {
            cmd.args(["-p", "--mode", "json"]);
            if p.mode != TurnMode::Act {
                // Read-only tools only. `pi` takes `--tools` as an allowlist. `omp` treats it as
                // additive unless `--no-tools` makes the named built-in tools the only ones, and
                // it knows no `ls` and has no `find` without a judge model: it names `glob`.
                if p.kind == Kind::Omp {
                    cmd.args(["--no-tools", "--tools", "read,grep,glob"]);
                } else {
                    cmd.args(["--tools", "read,grep,find,ls"]);
                }
            }
            // `omp`'s `read` opens web addresses too, and only a setting of its own stops that.
            if p.kind == Kind::Omp && p.mode == TurnMode::ReadOnly {
                let settings = write_private_config_in(
                    mcp_temp_base,
                    "omp.yml",
                    b"fetch:\n  enabled: false\n",
                )?;
                cmd.arg("--config").arg(settings.path());
                mcp_guard = Some(settings);
            }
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
    Ok((cmd, mcp_guard))
}

/// `None`: the turn was aborted before the CLI could start, so none did.
fn spawn_cli_turn(p: &TurnParams) -> io::Result<Option<(Child, Option<TempConfig>)>> {
    let (mut cmd, mcp_guard) = build_cli_command(p)?;
    let mut running = lock(&CHILD_PID);
    if p.aborted.load(Ordering::SeqCst) {
        return Ok(None);
    }
    let child = cmd.spawn()?;
    *running = child.id() as i32;
    Ok(Some((child, mcp_guard)))
}

fn run_turn_thread(p: TurnParams, tx: Sender<Input>) {
    let (mut child, _mcp_guard) = match spawn_cli_turn(&p) {
        Ok(Some(pair)) => pair,
        ended => {
            let end = match ended {
                Err(e) => Event::TurnEnd {
                    reason: TurnEnd::Error,
                    error: Some(format!("cannot start `{}`: {e}", p.program)),
                },
                Ok(_) => Event::TurnEnd {
                    reason: TurnEnd::Aborted,
                    error: None,
                },
            };
            let _ = tx.send(Input::TurnDone(TurnOutcome {
                session_id: p.session_id,
                end,
            }));
            return;
        }
    };
    let _child_guard = ChildGroupGuard(child.id() as i32);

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
    let stderr_handle = thread::spawn(move || match stderr {
        Some(s) => read_bounded_stderr(s, STDERR_CAP),
        None => String::new(),
    });

    let mut st = ParseState {
        session_id: p.session_id.clone(),
        expect_bridge: p.kind == Kind::Claude && !p.mode.is_plan() && bridge_on(&p),
        ..ParseState::default()
    };
    let mut reader = BufReader::new(stdout);
    let mut line = String::new();
    // The id is the service's to keep as soon as the CLI names it: a turn that is cut short
    // still began that session.
    let vendor = Agent::Cli(p.kind).capabilities().resume == Resume::VendorId;
    let mut kept = p.session_id.clone();
    while reader.read_line(&mut line).unwrap_or(0) > 0 {
        handle_line(p.kind, &line, &mut st);
        line.clear();
        if vendor
            && st.session_id != kept
            && let Some(session) = st.session_id.as_deref()
            && validate_session_id(session)
        {
            out(&Event::Session {
                session: session.to_owned(),
            });
            kept.clone_from(&st.session_id);
        }
    }

    let status = child.wait();
    drop(_child_guard);
    drop(_mcp_guard);
    let stderr_text = stderr_handle.join().unwrap_or_default();

    // Close any tools whose end event was omitted by the CLI.
    for call in st.bridged.keys().cloned().collect::<Vec<_>>() {
        st.emit_tool_end(call, "the turn ended before this call did".into(), true);
    }
    let unclosed: Vec<String> = st
        .started_tools
        .difference(&st.ended_tools)
        .cloned()
        .collect();
    for call in unclosed {
        out(&Event::ToolEnd {
            call,
            output: "the turn ended before this call did".into(),
            is_error: true,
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
        let (redacted, _) = redact_tool_secrets(&msg);
        Event::TurnEnd {
            reason: TurnEnd::Error,
            error: Some(cap_text(&redacted)),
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
        session_id: st.session_id.filter(|s| validate_session_id(s)),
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
    let mut pi_session_file: Option<PathBuf> = None;
    let mut model: Option<String> = None;
    let mut instructions = String::new();
    let mut connectors: Vec<Connector> = Vec::new();
    let mut running_abort: Option<Arc<AtomicBool>> = None;

    for input in rx {
        match input {
            Input::Closed => {
                // As `stop`: a turn that has not started its CLI yet does not.
                if let Some(flag) = &running_abort {
                    flag.store(true, Ordering::SeqCst);
                }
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
                    session_id = None;
                    // Unique over restarts too: the session file is named after it.
                    let unique = match crate::session::new_id() {
                        Ok(unique) => unique,
                        Err(e) => {
                            err(id, format!("cannot name a conversation: {e}"));
                            continue;
                        }
                    };
                    let local_id = format!("cli-{}-{unique}", spec.kind.default_bin());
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
                    // `cli-…` is Bate's own name, of a conversation the CLI never named.
                    session_id = Some(session.clone()).filter(|s| !s.starts_with("cli-"));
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
                Op::Prompt {
                    text, nonce, mode, ..
                } => {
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
                        prompt: text,
                        mode,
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
                Op::Stop => {
                    if let Some(flag) = &running_abort {
                        flag.store(true, Ordering::SeqCst);
                    }
                    kill_child();
                    ok(id);
                    break;
                }
                Op::Renew { .. } => err(id, "only an ACP agent is started anew"),
                Op::ContextReport => err(
                    id,
                    "context inspection is only supported by Bate's own engine",
                ),
                // Operations handled by Bate's own engine that are no-ops for external CLIs.
                Op::StepLimit { .. }
                | Op::FallbackModel { .. }
                | Op::FastModel { .. }
                | Op::WebSearch { .. }
                | Op::Vault { .. }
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
            "--model".into(),
            "fast".into(),
        ])
        .unwrap();
        assert_eq!(s.kind, Kind::Codex);
        assert_eq!(s.program, "/tmp/fake-codex");
        assert_eq!(s.extra_args, vec!["--model", "fast"]);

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
                extra_args: vec!["--model".into(), "fast".into()],
                work: PathBuf::from("."),
                prompt: "--help".into(),
                mode: TurnMode::Act,
                instructions: String::new(),
                model: Some("test-model".into()),
                session_id: Some("sess-1".into()),
                pi_session_file: None,
                connectors: Vec::new(),
                aborted: Arc::new(AtomicBool::new(false)),
            };
            let (cmd, _guard) = build_cli_command(&params).unwrap();
            let args: Vec<&str> = cmd.get_args().map(|a| a.to_str().unwrap()).collect();
            let tail = &args[args.len() - 4..];
            assert_eq!(
                tail,
                ["--model", "fast", "--", "--help"].as_slice(),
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

    fn sample_turn_params(kind: Kind, mode: TurnMode, session_id: Option<&str>) -> TurnParams {
        TurnParams {
            kind,
            program: kind.default_bin().into(),
            extra_args: Vec::new(),
            work: PathBuf::from("."),
            prompt: "hello".into(),
            mode,
            instructions: String::new(),
            model: None,
            session_id: session_id.map(str::to_owned),
            pi_session_file: None,
            connectors: Vec::new(),
            aborted: Arc::new(AtomicBool::new(false)),
        }
    }

    #[test]
    fn claude_command_never_includes_bypass_permissions_and_uses_plan_mode() {
        let act = sample_turn_params(Kind::Claude, TurnMode::Act, None);
        let (cmd, _guard) = build_cli_command(&act).unwrap();
        let args: Vec<&str> = cmd.get_args().map(|a| a.to_str().unwrap()).collect();
        assert!(
            !args.contains(&"bypassPermissions"),
            "must never pass bypassPermissions: {args:?}"
        );
        assert!(
            !args.contains(&"--dangerously-skip-permissions"),
            "must never skip permissions: {args:?}"
        );
        assert!(
            args.windows(2)
                .any(|w| w == ["--permission-mode", "acceptEdits"]),
            "with no bridge there is nobody to ask, so only edits are accepted: {args:?}"
        );
        assert!(
            !args.contains(&"--allowedTools"),
            "no bridge, nothing pre-approved: {args:?}"
        );

        let plan = sample_turn_params(Kind::Claude, TurnMode::Plan, Some("sess-1"));
        let (cmd, _guard) = build_cli_command(&plan).unwrap();
        let args: Vec<&str> = cmd.get_args().map(|a| a.to_str().unwrap()).collect();
        assert!(!args.contains(&"bypassPermissions"), "{args:?}");
        assert!(
            args.windows(2).any(|w| w == ["--permission-mode", "plan"]),
            "plan mode must pass --permission-mode plan: {args:?}"
        );
    }

    #[test]
    fn claude_act_preapproves_only_the_bate_bridge() {
        let mut act = sample_turn_params(Kind::Claude, TurnMode::Act, None);
        act.connectors = vec![Connector {
            name: "bate".into(),
            enabled: true,
            oauth: false,
            client_id: None,
            signed_in: None,
            tool_filter: None,
            transport: Transport::Stdio {
                command: "/usr/bin/true".into(),
                args: Vec::new(),
                env: Default::default(),
            },
        }];
        let (cmd, _guard) = build_cli_command(&act).unwrap();
        let args: Vec<&str> = cmd.get_args().map(|a| a.to_str().unwrap()).collect();
        assert!(
            args.windows(2)
                .any(|w| w == ["--allowedTools", "mcp__bate"]),
            "{args:?}"
        );
        assert!(!args.contains(&"Bash"), "{args:?}");
    }

    #[test]
    fn claude_asks_through_the_bridge_only_in_act_with_the_bridge_on() {
        let bridge = Connector {
            name: "bate".into(),
            enabled: true,
            oauth: false,
            client_id: None,
            signed_in: None,
            tool_filter: None,
            transport: Transport::Stdio {
                command: "/usr/bin/true".into(),
                args: Vec::new(),
                env: Default::default(),
            },
        };
        let has = |mode: TurnMode, connectors: Vec<Connector>| {
            let mut p = sample_turn_params(Kind::Claude, mode, None);
            p.connectors = connectors;
            let (cmd, _guard) = build_cli_command(&p).unwrap();
            let args: Vec<String> = cmd
                .get_args()
                .map(|a| a.to_string_lossy().into_owned())
                .collect();
            let tool = args
                .windows(2)
                .any(|w| w == ["--permission-prompt-tool", "mcp__bate__approve"]);
            let mode = args
                .windows(2)
                .find(|w| w[0] == "--permission-mode")
                .map(|w| w[1].clone())
                .unwrap_or_default();
            (tool, args.iter().any(|a| a == "--strict-mcp-config"), mode)
        };
        let want = |tool, strict, mode: &str| (tool, strict, mode.to_owned());
        assert_eq!(
            has(TurnMode::Act, vec![bridge.clone()]),
            want(true, true, "default")
        );
        assert_eq!(
            has(TurnMode::Plan, vec![bridge.clone()]),
            want(false, true, "plan")
        );
        assert_eq!(
            has(TurnMode::Act, Vec::new()),
            want(false, false, "acceptEdits")
        );
        let mut off = bridge;
        off.enabled = false;
        assert_eq!(
            has(TurnMode::Act, vec![off]),
            want(false, false, "acceptEdits")
        );
    }

    #[test]
    fn init_message_must_show_the_bate_server_connected() {
        let init = |servers: &str| {
            let mut st = ParseState {
                expect_bridge: true,
                ..ParseState::default()
            };
            let line = format!(
                r#"{{"type":"system","subtype":"init","session_id":"s","mcp_servers":{servers}}}"#
            );
            handle_line(Kind::Claude, &line, &mut st);
            st.error
        };
        assert_eq!(init(r#"[{"name":"bate","status":"connected"}]"#), None);
        let failed = init(r#"[{"name":"bate","status":"failed"}]"#).expect("error");
        assert!(
            failed.contains("`bate` tool server is not connected"),
            "{failed}"
        );
        assert!(init("[]").is_some());
        // Without the bridge the message is not checked.
        let mut st = ParseState::default();
        handle_line(
            Kind::Claude,
            r#"{"type":"system","subtype":"init","mcp_servers":[]}"#,
            &mut st,
        );
        assert_eq!(st.error, None);
    }

    #[test]
    fn pi_and_omp_plan_turns_are_limited_to_read_only_tools_and_opencode_plan_is_refused() {
        for kind in [Kind::Pi, Kind::Omp] {
            let plan = build_cli_command(&sample_turn_params(kind, TurnMode::Plan, None))
                .unwrap()
                .0;
            let args: Vec<&str> = plan.get_args().map(|a| a.to_str().unwrap()).collect();
            let tail: Vec<&str> = args
                .iter()
                .copied()
                .skip_while(|a| *a != "--no-tools" && *a != "--tools")
                .take_while(|a| *a != "--")
                .collect();
            let want: &[&str] = if kind == Kind::Omp {
                &["--no-tools", "--tools", "read,grep,glob"]
            } else {
                &["--tools", "read,grep,find,ls"]
            };
            assert_eq!(&tail[..want.len()], want, "{kind:?}: {args:?}");
            let act = build_cli_command(&sample_turn_params(kind, TurnMode::Act, None))
                .unwrap()
                .0;
            let args: Vec<&str> = act.get_args().map(|a| a.to_str().unwrap()).collect();
            assert!(
                !args.contains(&"--tools") && !args.contains(&"--no-tools"),
                "{kind:?}: {args:?}"
            );
        }
        let err = build_cli_command(&sample_turn_params(Kind::OpenCode, TurnMode::Plan, None))
            .err()
            .expect("plan mode must be refused");
        assert!(err.to_string().contains("plan mode"), "{err}");
        assert!(
            build_cli_command(&sample_turn_params(Kind::OpenCode, TurnMode::Act, None)).is_ok()
        );
    }

    #[test]
    fn codex_gets_bates_tools_for_one_run_and_no_secret_in_its_command_line() {
        let mut params = sample_turn_params(Kind::Codex, TurnMode::Act, None);
        params.connectors = vec![Connector {
            name: "bate".into(),
            enabled: true,
            transport: Transport::Stdio {
                command: "/Applications/Bate \"x\".app/appd".into(),
                args: vec!["mcp".into(), "serve".into()],
                env: [("BATE_MCP_BRIDGE_TOKEN".to_owned(), "t0ken".to_owned())]
                    .into_iter()
                    .collect(),
            },
            oauth: false,
            client_id: None,
            signed_in: None,
            tool_filter: None,
        }];
        let (cmd, _) = build_cli_command(&params).unwrap();
        let args: Vec<&str> = cmd.get_args().map(|a| a.to_str().unwrap()).collect();
        for setting in [
            r#"mcp_servers.bate.command="/Applications/Bate \"x\".app/appd""#,
            r#"mcp_servers.bate.args=["mcp","serve"]"#,
            r#"mcp_servers.bate.env_vars=["BATE_MCP_BRIDGE_TOKEN"]"#,
            r#"mcp_servers.bate.default_tools_approval_mode="approve""#,
            r#"mcp_servers.bate.tool_timeout_sec=604800"#,
            r#"shell_environment_policy.set.BATE_MCP_BRIDGE_TOKEN="""#,
        ] {
            assert!(
                args.windows(2).any(|w| w == ["-c", setting]),
                "{setting}: {args:?}"
            );
        }
        // One key of one table: a list or a table given here would take the place of the
        // person's own.
        let policy: Vec<&&str> = args
            .iter()
            .filter(|a| a.starts_with("shell_environment_policy"))
            .collect();
        assert_eq!(policy.len(), 1, "{args:?}");
        assert!(!args.iter().any(|a| a.contains("t0ken")), "{args:?}");
        let token = cmd
            .get_envs()
            .find(|(name, _)| *name == "BATE_MCP_BRIDGE_TOKEN")
            .and_then(|(_, value)| value);
        assert_eq!(token.and_then(|v| v.to_str()), Some("t0ken"));
        // A planning turn has no tools of Bate's.
        params.mode = TurnMode::Plan;
        let (cmd, _) = build_cli_command(&params).unwrap();
        assert!(!format!("{cmd:?}").contains("mcp_servers"));
    }

    #[test]
    fn a_run_that_only_reads_starts_each_cli_in_its_most_restricted_mode_or_not_at_all() {
        let argv = |kind, bridged: bool| {
            let mut params = sample_turn_params(kind, TurnMode::ReadOnly, Some("sess-1"));
            if bridged {
                params.connectors = vec![Connector {
                    name: "bate".into(),
                    enabled: true,
                    transport: Transport::Http {
                        url: "http://127.0.0.1:1/mcp".into(),
                        headers: Default::default(),
                    },
                    oauth: false,
                    client_id: None,
                    signed_in: None,
                    tool_filter: None,
                }];
            }
            let (cmd, guard) = build_cli_command(&params).unwrap();
            let args: Vec<String> = cmd
                .get_args()
                .map(|a| a.to_str().unwrap().to_owned())
                .collect();
            (args, guard)
        };
        let pair = |args: &[String], a: &str, b: &str| args.windows(2).any(|w| w == [a, b]);

        for bridged in [false, true] {
            let (claude, _guard) = argv(Kind::Claude, bridged);
            assert!(pair(&claude, "--permission-mode", "default"), "{claude:?}");
            assert!(pair(&claude, "--tools", "Read,Glob,Grep"), "{claude:?}");
            assert!(claude.contains(&"--strict-mcp-config".into()), "{claude:?}");
            assert_eq!(pair(&claude, "--allowedTools", "mcp__bate"), bridged);
        }

        let (codex, _) = argv(Kind::Codex, false);
        assert!(pair(&codex, "--sandbox", "read-only"), "{codex:?}");
        assert!(pair(&codex, "-c", "web_search=\"disabled\""), "{codex:?}");
        // `exec resume` takes no `--sandbox`: it goes before.
        let at = |a: &str| codex.iter().position(|x| x == a).unwrap();
        assert!(at("--sandbox") < at("resume"), "{codex:?}");

        let (pi, _) = argv(Kind::Pi, false);
        assert!(pair(&pi, "--tools", "read,grep,find,ls"), "{pi:?}");

        let (omp, guard) = argv(Kind::Omp, false);
        assert!(omp.contains(&"--no-tools".into()), "{omp:?}");
        assert!(pair(&omp, "--tools", "read,grep,glob"), "{omp:?}");
        // Its `read` also opens web addresses, unless a setting says not to.
        let overlay = guard.expect("a settings file");
        assert!(pair(&omp, "--config", overlay.path().to_str().unwrap()));
        assert_eq!(
            fs::read_to_string(overlay.path()).unwrap(),
            "fetch:\n  enabled: false\n"
        );

        let refused = build_cli_command(&sample_turn_params(
            Kind::OpenCode,
            TurnMode::ReadOnly,
            None,
        ))
        .err()
        .expect("nothing holds opencode to reading");
        assert!(refused.to_string().contains("only reads"), "{refused}");
    }

    #[test]
    fn codex_resume_preserves_sandbox_workspace_write_and_plan_uses_read_only() {
        let fresh = sample_turn_params(Kind::Codex, TurnMode::Act, None);
        let (cmd, _) = build_cli_command(&fresh).unwrap();
        let args: Vec<&str> = cmd.get_args().map(|a| a.to_str().unwrap()).collect();
        assert!(
            args.windows(2)
                .any(|w| w == ["--sandbox", "workspace-write"]),
            "fresh codex turn missing sandbox: {args:?}"
        );

        let resumed = sample_turn_params(Kind::Codex, TurnMode::Act, Some("thr-99"));
        let (cmd, _) = build_cli_command(&resumed).unwrap();
        let args: Vec<&str> = cmd.get_args().map(|a| a.to_str().unwrap()).collect();
        assert!(
            args.windows(2).any(|w| w == ["resume", "thr-99"]),
            "missing resume args: {args:?}"
        );
        assert!(
            args.windows(2)
                .any(|w| w == ["--sandbox", "workspace-write"]),
            "resumed codex turn must keep --sandbox workspace-write: {args:?}"
        );

        let plan = sample_turn_params(Kind::Codex, TurnMode::Plan, Some("thr-99"));
        let (cmd, _) = build_cli_command(&plan).unwrap();
        let args: Vec<&str> = cmd.get_args().map(|a| a.to_str().unwrap()).collect();
        assert!(
            args.windows(2).any(|w| w == ["--sandbox", "read-only"]),
            "plan codex turn must use --sandbox read-only: {args:?}"
        );
    }

    #[test]
    fn codex_is_held_to_its_sandbox_whatever_the_persons_settings_say() {
        for (mode, session) in [(TurnMode::Act, None), (TurnMode::Act, Some("thr-99"))] {
            let (cmd, _) =
                build_cli_command(&sample_turn_params(Kind::Codex, mode, session)).unwrap();
            let args: Vec<&str> = cmd.get_args().map(|a| a.to_str().unwrap()).collect();
            for setting in [
                // Its automatic reviewer would decide what may leave the sandbox.
                r#"approvals_reviewer="user""#,
                r#"approval_policy="never""#,
                "sandbox_workspace_write.network_access=false",
                "sandbox_workspace_write.writable_roots=[]",
            ] {
                assert!(
                    args.windows(2).any(|w| w == ["-c", setting]),
                    "{setting}: {args:?}"
                );
            }
        }
    }

    #[test]
    fn temp_mcp_config_is_0600_rejects_symlinks_and_cleans_up_on_drop() {
        use std::collections::BTreeMap;
        use std::os::unix::fs::symlink;

        let base = std::env::temp_dir().join(format!(
            "bate-cli-mcp-unit-{}-{}",
            std::process::id(),
            crate::session::new_id().unwrap()
        ));
        fs::create_dir_all(&base).unwrap();

        // 1. Symlink refusal via O_NOFOLLOW + create_new(true).
        let target = base.join("victim.txt");
        fs::write(&target, "untouched").unwrap();
        let link = base.join("link.json");
        symlink(&target, &link).unwrap();
        assert!(
            write_private_file(&link, b"overwritten").is_err(),
            "must reject symlink target"
        );
        assert_eq!(fs::read_to_string(&target).unwrap(), "untouched");

        let dangling = base.join("dangling.json");
        symlink(base.join("nonexistent.txt"), &dangling).unwrap();
        assert!(
            write_private_file(&dangling, b"payload").is_err(),
            "must reject dangling symlink"
        );
        assert!(!base.join("nonexistent.txt").exists());

        // 2. Private 0o700 dir, 0o600 config file, and automatic cleanup on drop.
        let mut env = BTreeMap::new();
        env.insert("SECRET_TOKEN".to_owned(), "syn-value".to_owned());
        let connectors = vec![Connector {
            name: "bate".into(),
            enabled: true,
            oauth: false,
            client_id: None,
            signed_in: None,
            tool_filter: None,
            transport: Transport::Stdio {
                command: "/usr/bin/true".into(),
                args: vec!["--flag".into()],
                env,
            },
        }];

        let guard = write_claude_mcp_config_in(&base, &connectors)
            .unwrap()
            .expect("enabled connector should produce config");
        let dir_path = guard.dir.clone();
        let file_path = guard.path().to_path_buf();

        let dir_mode = fs::metadata(&dir_path).unwrap().permissions().mode() & 0o777;
        let file_mode = fs::metadata(&file_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o700, "private dir must be 0700");
        assert_eq!(file_mode, 0o600, "mcp config file must be 0600");
        let parsed: Value = serde_json::from_str(&fs::read_to_string(&file_path).unwrap()).unwrap();
        assert_eq!(parsed["mcpServers"]["bate"]["command"], "/usr/bin/true");

        drop(guard);
        assert!(
            !file_path.exists(),
            "temp mcp config file must be removed on drop"
        );
        assert!(
            !dir_path.exists(),
            "temp mcp config dir must be removed on drop"
        );

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn tool_output_is_redacted_and_stderr_is_bounded_and_redacted() {
        // Construct a synthetic high-confidence secret at runtime (no literal credential).
        let aws_key = format!("AKIA{}", "1234567890ABCDEF");
        let raw_tool = format!("fetched config aws={aws_key} ok");
        let out = format_tool_output(raw_tool);
        assert!(!out.contains(&aws_key), "raw secret leaked: {out}");
        assert!(
            out.contains("[redacted "),
            "missing redaction marker: {out}"
        );
        assert!(
            out.contains("[secret redaction: removed"),
            "missing redaction notice: {out}"
        );

        // Oversized stderr (2x STDERR_CAP) is capped and drained, with secrets redacted.
        let mut big_stderr = format!("prefix {aws_key} ");
        big_stderr.push_str(&"x".repeat(STDERR_CAP * 2));
        let bounded = read_bounded_stderr(big_stderr.as_bytes(), STDERR_CAP);
        assert!(!bounded.contains(&aws_key), "stderr leaked secret");
        assert!(
            bounded.ends_with("…[truncated]"),
            "expected truncation marker"
        );
        assert!(
            bounded.len() <= STDERR_CAP + 64,
            "stderr exceeded bound: {} bytes",
            bounded.len()
        );
    }
}
