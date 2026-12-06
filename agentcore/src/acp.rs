//! `agentcore acp <agent program> [arguments]`: an engine that runs an installed agent
//! through the Agent Client Protocol. To the service it is an engine like any other
//! (`PROTOCOL.md`); to the agent it is an ACP client: JSON-RPC, one message per line, over the
//! agent's standard input and output. The agent keeps its own model, login and tools; this
//! only translates.

use crate::tools::{OUTPUT_CAP, kill_group};
use proto::connectors::{Connector, Transport};
use proto::permissions::{APPROVE, DENY, Kind};
use proto::{Event, MAX_EVENT_FRAME, MAX_OP_FRAME, Op, PROTOCOL, Request, Tokens, TurnEnd};
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::io::Read;
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::process::CommandExt;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

/// The ACP version this program speaks.
const ACP: u64 = 1;
/// Most bytes of one line from the agent.
const MAX_LINE: usize = MAX_EVENT_FRAME;
/// Context lines kept above and below a unified diff hunk.
const DIFF_CONTEXT: usize = 3;
/// Marker appended when a unified diff exceeds `OUTPUT_CAP`.
const DIFF_CUT: &str = "\n[diff cut at 64 KiB]";
/// Marker appended when tool output exceeds `OUTPUT_CAP`.
const OUTPUT_CUT: &str = "\n[output cut at 64 KiB]";
/// Default wait for an agent to answer `session/cancel` before escalating.
const DEFAULT_CANCEL_MS: u64 = 5_000;
const MIN_CANCEL_MS: u64 = 50;
const MAX_CANCEL_MS: u64 = 60_000;

enum Input {
    Op(Request),
    /// The service closed our input.
    Closed,
    Agent(Value),
    /// The agent closed its output, or sent a line that is too long.
    AgentGone,
}

/// What an answer from the agent, by the id we gave the request, is the answer to.
enum Asked {
    Initialize,
    /// `session/new` or `session/load`, for the service's request with this id.
    Session {
        op: String,
        loaded: Option<String>,
    },
    Prompt,
}

/// A permission the agent waits for.
struct Permission {
    /// The agent's own id for its request.
    request: Value,
    allow: Option<Value>,
    reject: Option<Value>,
}

struct Bridge {
    agent: ChildStdin,
    next: u64,
    asked: HashMap<u64, Asked>,
    session: Option<String>,
    /// Between `turn_start` and `turn_end`.
    turn: bool,
    /// The agent replays an old conversation: its updates are history, not a turn.
    loading: bool,
    /// A `session/new` or `session/load` is asked and not answered: the session is neither.
    opening: bool,
    can_load: bool,
    takes_http: bool,
    /// How to sign in, as the agent says it.
    sign_in: String,
    connectors: Vec<Connector>,
    permissions: HashMap<String, Permission>,
    questions: u64,
    /// Tool calls shown as started.
    started: Vec<String>,
    /// Output streamed while a tool call is still in progress, keyed by `toolCallId`.
    in_progress_output: HashMap<String, String>,
    /// Plans shown, to give each an id of its own.
    plans: u64,
    /// The turn was aborted: however the agent ends it, it ends `aborted`.
    aborted: bool,
    /// Deadline for the agent to finish an aborted turn before we escalate.
    cancel_deadline: Option<Instant>,
}

/// The agent's process, so that it is not left running when this one ends.
static AGENT_PID: AtomicI32 = AtomicI32::new(0);

fn out(event: &Event) {
    let mut stdout = io::stdout().lock();
    if let Err(e) = proto::write_frame(&mut stdout, event, MAX_EVENT_FRAME) {
        // The service is gone (or would not take the line): nothing left to translate for.
        eprintln!("cannot send an event: {e}");
        let pid = AGENT_PID.load(Ordering::SeqCst);
        if pid > 0 {
            kill_group(pid);
        }
        // The service stdout pipe is gone; abort immediately after killing the child agent.
        #[allow(clippy::disallowed_methods)]
        std::process::exit(1);
    }
}

/// What an agent's answer to a prompt says it used (`usage`, which ACP lets an agent leave out).
fn usage(usage: &Value) -> Option<Tokens> {
    let (input, output) = (
        usage["inputTokens"].as_u64(),
        usage["outputTokens"].as_u64(),
    );
    (input.is_some() || output.is_some()).then(|| Tokens {
        input: input.unwrap_or(0),
        cached: usage["cachedReadTokens"].as_u64().unwrap_or(0),
        output: output.unwrap_or(0),
    })
}

fn respond(id: String, result: Result<(), String>) {
    out(&Event::Response {
        id,
        error: result.err(),
    });
}

fn parse_cancel_timeout(raw: Option<&str>) -> Duration {
    let ms = raw
        .and_then(|value| value.trim().parse::<u64>().ok())
        .map(|ms| ms.clamp(MIN_CANCEL_MS, MAX_CANCEL_MS))
        .unwrap_or(DEFAULT_CANCEL_MS);
    Duration::from_millis(ms)
}

fn cancel_timeout() -> Duration {
    parse_cancel_timeout(std::env::var("BATE_ACP_CANCEL_MS").ok().as_deref())
}

fn cap_output(output: &mut String) {
    if output.len() > OUTPUT_CAP {
        output.truncate(output.floor_char_boundary(OUTPUT_CAP));
        output.push_str(OUTPUT_CUT);
    }
}

fn append_streamed(buf: &mut String, chunk: &str) {
    if chunk.is_empty() || buf.len() > OUTPUT_CAP {
        return;
    }
    if !buf.is_empty() {
        buf.push('\n');
    }
    let room = OUTPUT_CAP.saturating_sub(buf.len());
    if chunk.len() <= room {
        buf.push_str(chunk);
    } else {
        // Keep at most one character past `OUTPUT_CAP` so `cap_output` truncates at the exact
        // UTF-8 boundary without buffering unbounded input.
        let end = chunk.ceil_char_boundary(room + 1);
        buf.push_str(&chunk[..end]);
    }
}

/// Appends `prefix` + `line` (preceded by `\n` when `out` is non-empty) while staying within
/// `OUTPUT_CAP`. Returns `false` once the diff had to be cut and the marker was added.
fn push_diff_line(out: &mut String, prefix: &str, line: &str) -> bool {
    let limit = OUTPUT_CAP - DIFF_CUT.len();
    let sep = usize::from(!out.is_empty());
    let needed = sep + prefix.len() + line.len();
    if out.len() + needed <= limit {
        if sep == 1 {
            out.push('\n');
        }
        out.push_str(prefix);
        out.push_str(line);
        return true;
    }
    let mut room = limit.saturating_sub(out.len());
    if sep == 1 && room > 0 {
        out.push('\n');
        room -= 1;
    }
    if prefix.len() <= room {
        out.push_str(prefix);
        room -= prefix.len();
        let take = line.floor_char_boundary(room);
        out.push_str(&line[..take]);
    }
    out.push_str(DIFF_CUT);
    false
}

fn render_diff(path: &str, old_text: Option<&str>, new_text: Option<&str>) -> String {
    let old_header = match old_text {
        Some(_) => format!("--- a/{path}"),
        None => "--- /dev/null".to_owned(),
    };
    let new_header = match new_text {
        Some(_) => format!("+++ b/{path}"),
        None => "+++ /dev/null".to_owned(),
    };

    let old_lines: Vec<&str> = old_text.map(|s| s.lines().collect()).unwrap_or_default();
    let new_lines: Vec<&str> = new_text.map(|s| s.lines().collect()).unwrap_or_default();

    let mut out = String::new();
    if !push_diff_line(&mut out, "", &old_header) || !push_diff_line(&mut out, "", &new_header) {
        return out;
    }

    let min_len = old_lines.len().min(new_lines.len());
    let mut prefix = 0;
    while prefix < min_len && old_lines[prefix] == new_lines[prefix] {
        prefix += 1;
    }
    let mut suffix = 0;
    let remaining = (old_lines.len() - prefix).min(new_lines.len() - prefix);
    while suffix < remaining
        && old_lines[old_lines.len() - 1 - suffix] == new_lines[new_lines.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let old_change_end = old_lines.len() - suffix;
    let new_change_end = new_lines.len() - suffix;
    if prefix == old_change_end && prefix == new_change_end {
        return out;
    }

    let ctx_before = prefix.min(DIFF_CONTEXT);
    let ctx_after = suffix.min(DIFF_CONTEXT);
    let start = prefix - ctx_before;
    let old_end = old_change_end + ctx_after;
    let new_end = new_change_end + ctx_after;

    let old_len = old_end - start;
    let new_len = new_end - start;
    let old_start = if old_len == 0 { 0 } else { start + 1 };
    let new_start = if new_len == 0 { 0 } else { start + 1 };
    let hunk = format!("@@ -{old_start},{old_len} +{new_start},{new_len} @@");
    if !push_diff_line(&mut out, "", &hunk) {
        return out;
    }

    for line in &old_lines[start..prefix] {
        if !push_diff_line(&mut out, " ", line) {
            return out;
        }
    }
    for line in &old_lines[prefix..old_change_end] {
        if !push_diff_line(&mut out, "-", line) {
            return out;
        }
    }
    for line in &new_lines[prefix..new_change_end] {
        if !push_diff_line(&mut out, "+", line) {
            return out;
        }
    }
    for line in &old_lines[old_change_end..old_end] {
        if !push_diff_line(&mut out, " ", line) {
            return out;
        }
    }
    out
}

fn render_resource_link(content: &Value) -> String {
    let uri = content["uri"].as_str().unwrap_or("");
    let name = content["name"]
        .as_str()
        .or_else(|| content["title"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let desc = content["description"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 120 && !s.contains('\n'));
    let label = match (name, uri.is_empty()) {
        (Some(name), false) => format!("{name} ({uri})"),
        (Some(name), true) => name.to_owned(),
        (None, false) => uri.to_owned(),
        (None, true) => "unnamed".to_owned(),
    };
    match desc {
        Some(desc) => format!("[resource_link: {label} - {desc}]"),
        None => format!("[resource_link: {label}]"),
    }
}

fn render_resource(content: &Value) -> String {
    let res = &content["resource"];
    let uri = res["uri"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or("unknown");
    let mime = res["mimeType"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(|m| format!(" ({m})"))
        .unwrap_or_default();
    if let Some(text) = res["text"].as_str() {
        format!("[resource: {uri}{mime}]\n{text}")
    } else if res["blob"].as_str().is_some() {
        format!("[resource: {uri}{mime}, binary blob]")
    } else {
        format!("[resource: {uri}]")
    }
}

/// The text in one ACP content block, or in a list of a tool call's content.
fn text_of(content: &Value) -> String {
    match content {
        Value::Array(items) => {
            let parts: Vec<String> = items
                .iter()
                .map(text_of)
                .filter(|t| !t.is_empty())
                .collect();
            parts.join("\n")
        }
        _ => match content["type"].as_str() {
            Some("text") => content["text"].as_str().unwrap_or("").to_owned(),
            // A tool call wraps its content once more.
            Some("content") => text_of(&content["content"]),
            Some("diff") => {
                let path = content["path"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("a file");
                let old_text = content["oldText"].as_str();
                let new_text = content["newText"].as_str();
                if old_text.is_none() && new_text.is_none() {
                    format!("changed {path}")
                } else {
                    render_diff(path, old_text, new_text)
                }
            }
            Some("resource_link") => render_resource_link(content),
            Some("resource") => render_resource(content),
            Some("terminal") => {
                let id = content["terminalId"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("unknown");
                format!("[terminal: {id}]")
            }
            Some("image") => {
                let mime = content["mimeType"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("unknown");
                format!("[image: {mime}]")
            }
            _ => String::new(),
        },
    }
}

/// What Bate's permissions call the agent's kind of tool, and what exactly it acts on.
fn action(call: &Value) -> (Option<Kind>, String) {
    let title = call["title"].as_str().unwrap_or("a tool").to_owned();
    let input = &call["rawInput"];
    let path = || {
        let found = call["locations"][0]["path"].as_str();
        let found = found
            .or(input["path"].as_str())
            .or(input["file_path"].as_str());
        found.or(input["filePath"].as_str()).map(str::to_owned)
    };
    match call["kind"].as_str() {
        Some("read" | "search") => (Some(Kind::Read), path().unwrap_or(title)),
        Some("edit" | "delete" | "move") => (Some(Kind::Write), path().unwrap_or(title)),
        Some("execute") => {
            let command = input["command"].as_str().map(str::to_owned);
            (Some(Kind::Run), command.unwrap_or(title))
        }
        // No kind Bate knows: the user is asked each time.
        _ => (None, title),
    }
}

impl Bridge {
    fn send(&mut self, message: &Value) {
        let mut line = message.to_string();
        line.push('\n');
        // A failed write means the agent is gone; its closed output ends the program.
        let _ = self
            .agent
            .write_all(line.as_bytes())
            .and_then(|()| self.agent.flush());
    }

    fn request(&mut self, method: &str, params: Value, asked: Asked) {
        self.next += 1;
        self.asked.insert(self.next, asked);
        self.send(&json!({"jsonrpc": "2.0", "id": self.next, "method": method, "params": params}));
    }

    /// The bot's connectors as ACP wants them; an agent that takes no http ones gets none.
    fn servers(&self) -> Value {
        let pairs = |map: &std::collections::BTreeMap<String, String>| -> Value {
            map.iter()
                .map(|(name, value)| json!({"name": name, "value": value}))
                .collect()
        };
        let servers = self
            .connectors
            .iter()
            .filter(|c| c.enabled)
            .filter_map(|c| match &c.transport {
                Transport::Stdio { command, args, env } => Some(
                    json!({"name": c.name, "command": command, "args": args, "env": pairs(env)}),
                ),
                Transport::Http { url, headers } if self.takes_http => Some(
                    json!({"type": "http", "name": c.name, "url": url, "headers": pairs(headers)}),
                ),
                Transport::Http { .. } => None,
            });
        servers.collect()
    }

    fn op(&mut self, id: String, op: Op) {
        let cwd = crate::work_dir();
        match op {
            Op::Start { .. } if self.turn => respond(id, Err("a turn is running".into())),
            Op::Open { .. } if self.turn => respond(id, Err("a turn is running".into())),
            Op::Start { .. } | Op::Open { .. } if self.opening => {
                respond(id, Err("a conversation is being opened".into()))
            }
            Op::Start { .. } => {
                self.opening = true;
                let params = json!({"cwd": cwd, "mcpServers": self.servers()});
                self.request(
                    "session/new",
                    params,
                    Asked::Session {
                        op: id,
                        loaded: None,
                    },
                );
            }
            Op::Open { session, .. } if self.can_load => {
                self.loading = true;
                self.opening = true;
                let params =
                    json!({"sessionId": session, "cwd": cwd, "mcpServers": self.servers()});
                let asked = Asked::Session {
                    op: id,
                    loaded: Some(session),
                };
                self.request("session/load", params, asked);
            }
            Op::Open { .. } => {
                self.session = None;
                respond(
                    id,
                    Err("this agent cannot reopen an earlier conversation".into()),
                )
            }
            // An installed agent has its own tools: `check_back` is never offered to it.
            Op::Prompt { nonce, text, .. } => {
                let ready = match (&self.session, self.turn) {
                    (_, true) => Err("the engine is busy with a turn".to_owned()),
                    _ if self.opening => Err("a conversation is being opened".to_owned()),
                    (None, _) => Err("no conversation is open: send start first".to_owned()),
                    (Some(session), false) => Ok(session.clone()),
                };
                match ready {
                    Ok(session) => {
                        respond(id, Ok(()));
                        self.turn = true;
                        out(&Event::TurnStart { nonce });
                        let prompt = json!([{"type": "text", "text": text}]);
                        let params = json!({"sessionId": session, "prompt": prompt});
                        self.request("session/prompt", params, Asked::Prompt);
                    }
                    Err(e) => respond(id, Err(e)),
                }
            }
            // Send `session/cancel` and arm a deadline so an agent that ignores it cannot wedge
            // the turn indefinitely.
            Op::Abort => {
                respond(id, Ok(()));
                if self.turn {
                    self.aborted = true;
                    self.cancel_deadline
                        .get_or_insert_with(|| Instant::now() + cancel_timeout());
                    self.close_permissions();
                    let params = json!({"sessionId": self.session});
                    self.send(
                        &json!({"jsonrpc": "2.0", "method": "session/cancel", "params": params}),
                    );
                }
            }
            Op::Answer { question, choice } => {
                match self.permissions.remove(&question) {
                    Some(p) if choice == APPROVE || choice == DENY => {
                        respond(id, Ok(()));
                        let option = if choice == APPROVE { p.allow } else { p.reject };
                        let outcome = match option {
                            Some(option) => json!({"outcome": "selected", "optionId": option}),
                            // The agent offered no way to say this: the request is called off.
                            None => json!({"outcome": "cancelled"}),
                        };
                        self.send(&json!({"jsonrpc": "2.0", "id": p.request, "result": {"outcome": outcome}}));
                    }
                    Some(p) => {
                        self.permissions.insert(question, p);
                        respond(
                            id,
                            Err(format!("`{choice}` is not one of [{APPROVE:?}, {DENY:?}]")),
                        );
                    }
                    None => respond(id, Err(format!("question {question} is not open"))),
                }
            }
            Op::Connectors { connectors } => {
                // The agent is told its servers when a conversation starts or is reopened.
                self.connectors = connectors;
                respond(id, Ok(()));
            }
            // The agent has its own model, chosen in the agent; and no other bots to reach.
            // shortcut: an installed agent keeps its own instructions; Bate's are not passed on until ACP has a place for them.
            Op::SetModel { .. }
            | Op::FallbackModel { .. }
            | Op::Peers { .. }
            | Op::SkillFolders { .. }
            | Op::SkillsOff { .. }
            // The agent runs the connectors' tools itself: they do not pass through Bate to be blocked.
            | Op::BlockedTools { .. }
            | Op::Instructions { .. }
            | Op::StepLimit { .. }
            | Op::WebSearch { .. } => respond(id, Ok(())),
            Op::Steer { .. } => {
                respond(id, Err("this agent takes no message while it works".into()))
            }
            Op::Rewind { .. } => respond(
                id,
                Err("this agent cannot go back in a conversation".into()),
            ),
            Op::Compact => respond(
                id,
                Err("this agent summarises its context by itself".into()),
            ),
            Op::CallTool { .. } => respond(
                id,
                Err("this agent runs its connectors itself, so the service cannot call one".into()),
            ),
            Op::Reply { message, .. } => respond(id, Err(format!("message {message} is not open"))),
            Op::BrowserResult { request, .. }
            | Op::DesktopResult { request, .. }
            | Op::AppleResult { request, .. }
            | Op::CheckBackResult { request, .. } => {
                respond(id, Err(format!("request {request} is not open")))
            }
            Op::Token { .. } => respond(
                id,
                Err("this agent manages its own models and tokens".into()),
            ),
            Op::Stop => unreachable!("handled by the loop"),
        }
    }

    /// Calls off every permission the agent waits for, in the agent and for the service.
    fn close_permissions(&mut self) {
        for (_, p) in std::mem::take(&mut self.permissions) {
            let result = json!({"outcome": {"outcome": "cancelled"}});
            self.send(&json!({"jsonrpc": "2.0", "id": p.request, "result": result}));
        }
    }

    fn end_turn(&mut self, reason: TurnEnd, error: Option<String>) {
        self.close_permissions();
        self.turn = false;
        self.aborted = false;
        self.cancel_deadline = None;
        self.in_progress_output.clear();
        // A call the agent never finished is shown as ended with the turn.
        for call in std::mem::take(&mut self.started) {
            out(&Event::ToolEnd {
                call,
                output: "the turn ended before this call did".into(),
                is_error: true,
                undo: None,
            });
        }
        out(&Event::TurnEnd { reason, error });
    }

    /// A message from the agent. An error: the agent cannot be used.
    fn agent(&mut self, message: Value) -> Result<(), String> {
        let method = message["method"].as_str();
        match (method, message.get("id").filter(|id| !id.is_null())) {
            (Some("session/update"), _) => self.update(&message["params"]["update"]),
            (Some("session/request_permission"), Some(id)) => {
                self.permission(id.clone(), &message["params"])
            }
            // We offer the agent no files and no terminals of ours: it has its own.
            (Some(method), Some(id)) => {
                let error = json!({"code": -32601, "message": format!("{method} is not offered")});
                self.send(&json!({"jsonrpc": "2.0", "id": id, "error": error}));
            }
            (Some(_), None) => {}
            (None, Some(id)) => {
                let asked = id.as_u64().and_then(|id| self.asked.remove(&id));
                let result = match message.get("error") {
                    Some(error) => Err(error["message"].as_str().unwrap_or("it failed").to_owned()),
                    None => Ok(&message["result"]),
                };
                match asked {
                    Some(asked) => self.answered(asked, result)?,
                    None => eprintln!("the agent answered a request that was not made: {id}"),
                }
            }
            (None, None) => {}
        }
        Ok(())
    }

    fn answered(&mut self, asked: Asked, result: Result<&Value, String>) -> Result<(), String> {
        // An agent that names no count has nothing counted; the service says so.
        if matches!(asked, Asked::Prompt)
            && let Ok(done) = &result
        {
            let tokens = usage(&done["usage"]);
            out(&Event::Usage {
                reported: tokens.is_some(),
                tokens: tokens.unwrap_or_default(),
            });
        }
        match asked {
            Asked::Initialize => {
                let result = result.map_err(|e| format!("the agent refused to start: {e}"))?;
                if result["protocolVersion"] != ACP {
                    return Err(format!(
                        "the agent speaks ACP version {}, not {ACP}",
                        result["protocolVersion"]
                    ));
                }
                let can = &result["agentCapabilities"];
                self.can_load = can["loadSession"] == true;
                self.takes_http = can["mcpCapabilities"]["http"] == true;
                let ways: Vec<&str> = result["authMethods"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|m| m["description"].as_str().or(m["name"].as_str()))
                    .collect();
                self.sign_in = ways.join("; or ");
                out(&Event::Ready { protocol: PROTOCOL });
            }
            Asked::Session { op, loaded } => {
                self.loading = false;
                self.opening = false;
                let session = match (result, loaded) {
                    (Ok(_), Some(session)) => Ok(session),
                    (Ok(result), None) => result["sessionId"]
                        .as_str()
                        .map(str::to_owned)
                        .ok_or("the agent opened no conversation".to_owned()),
                    // The agent's own login: say how, in the agent's words.
                    (Err(e), _) if !self.sign_in.is_empty() => Err(format!(
                        "{e}. If the agent is not signed in: {}",
                        self.sign_in
                    )),
                    (Err(e), _) => Err(e),
                };
                match session {
                    Ok(session) => {
                        respond(op, Ok(()));
                        out(&Event::Session {
                            session: session.clone(),
                        });
                        self.session = Some(session);
                    }
                    Err(e) => {
                        // Neither the old conversation nor the new one is open now.
                        self.session = None;
                        respond(op, Err(e))
                    }
                }
            }
            Asked::Prompt if self.aborted => self.end_turn(TurnEnd::Aborted, None),
            Asked::Prompt => match result.map(|r| r["stopReason"].as_str().unwrap_or("")) {
                Ok("end_turn") => self.end_turn(TurnEnd::Done, None),
                Ok("cancelled") => self.end_turn(TurnEnd::Aborted, None),
                Ok(other) => {
                    let why = format!("the agent stopped: {}", other.replace('_', " "));
                    self.end_turn(TurnEnd::Error, Some(why));
                }
                Err(e) => self.end_turn(TurnEnd::Error, Some(e)),
            },
        }
        Ok(())
    }

    fn start_tool(&mut self, call: &Value) {
        let Some(id) = call["toolCallId"].as_str() else {
            return;
        };
        if self.started.iter().any(|started| started == id) {
            return;
        }
        self.started.push(id.to_owned());
        let mut args = Map::new();
        for key in ["title", "rawInput", "locations"] {
            if let Some(value) = call.get(key).filter(|v| !v.is_null()) {
                args.insert(key.to_owned(), value.clone());
            }
        }
        out(&Event::ToolStart {
            call: id.to_owned(),
            tool: call["kind"].as_str().unwrap_or("tool").to_owned(),
            args,
        });
    }

    fn update(&mut self, update: &Value) {
        if self.loading || !self.turn {
            return;
        }
        let delta = || text_of(&update["content"]);
        match update["sessionUpdate"].as_str() {
            Some("agent_message_chunk") => out(&Event::Text { delta: delta() }),
            Some("agent_thought_chunk") => out(&Event::Thinking { delta: delta() }),
            Some("tool_call") => self.start_tool(update),
            Some("tool_call_update") => {
                let Some(id) = update["toolCallId"].as_str() else {
                    return;
                };
                let status = update["status"].as_str();
                match status {
                    Some("completed" | "failed") => {
                        let failed = status == Some("failed");
                        // Some agents report a call only when it is over.
                        self.start_tool(update);
                        let streamed = self.in_progress_output.remove(id).unwrap_or_default();
                        let mut output = text_of(&update["content"]);
                        if !streamed.is_empty() {
                            if output.is_empty() {
                                output = streamed;
                            } else if !output.starts_with(&streamed) {
                                let mut combined = streamed;
                                append_streamed(&mut combined, &output);
                                output = combined;
                            }
                        }
                        if output.is_empty() && !update["rawOutput"].is_null() {
                            output = match &update["rawOutput"] {
                                Value::String(text) => text.clone(),
                                other => other.to_string(),
                            };
                        }
                        cap_output(&mut output);
                        self.started.retain(|started| started != id);
                        out(&Event::ToolEnd {
                            call: id.to_owned(),
                            output,
                            is_error: failed,
                            undo: None,
                        });
                    }
                    _ if status == Some("in_progress")
                        || (status.is_none()
                            && self.started.iter().any(|started| started == id)) =>
                    {
                        let chunk = text_of(&update["content"]);
                        if !chunk.is_empty() {
                            let buf = self.in_progress_output.entry(id.to_owned()).or_default();
                            append_streamed(buf, &chunk);
                        }
                    }
                    _ => {}
                }
            }
            // The agent's plan, shown as the `plan` tool of Bate's own engine is: a call whose
            // arguments are the steps.
            Some("plan") => {
                let steps: Vec<Value> = update["entries"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|entry| entry["content"].is_string())
                    .map(|entry| {
                        let status = match entry["status"].as_str() {
                            Some("completed") => "done",
                            Some("in_progress") => "in_progress",
                            _ => "pending",
                        };
                        json!({"step": entry["content"], "status": status})
                    })
                    .collect();
                // An emptied plan has nothing to show.
                if steps.is_empty() {
                    return;
                }
                self.plans += 1;
                let call = format!("plan-{}", self.plans);
                let mut args = Map::new();
                args.insert("steps".to_owned(), steps.into());
                out(&Event::ToolStart {
                    call: call.clone(),
                    tool: "plan".to_owned(),
                    args,
                });
                out(&Event::ToolEnd {
                    call,
                    output: String::new(),
                    is_error: false,
                    undo: None,
                });
            }
            // Commands, modes: nothing the transcript shows.
            _ => {}
        }
    }

    /// The agent asks whether a tool may run: a question for the service, which decides from
    /// the bot's permissions or asks the user.
    fn permission(&mut self, request: Value, params: &Value) {
        if !self.turn {
            let result = json!({"outcome": {"outcome": "cancelled"}});
            return self.send(&json!({"jsonrpc": "2.0", "id": request, "result": result}));
        }
        let call = &params["toolCall"];
        self.start_tool(call);
        let option = |kinds: [&str; 2]| {
            let options = params["options"].as_array()?;
            // This once, if the agent offers it: what is remembered, Bate remembers.
            let found = kinds
                .iter()
                .find_map(|kind| options.iter().find(|o| o["kind"] == *kind))?;
            Some(found["optionId"].clone())
        };
        self.questions += 1;
        let question = format!("q{}", self.questions);
        let permission = Permission {
            request,
            allow: option(["allow_once", "allow_always"]),
            reject: option(["reject_once", "reject_always"]),
        };
        self.permissions.insert(question.clone(), permission);
        let (kind, target) = action(call);
        out(&Event::Question {
            question,
            title: call["title"].as_str().unwrap_or("Use a tool").to_owned(),
            options: vec![APPROVE.into(), DENY.into()],
            target: kind.map(|_| target),
            kind,
            secret: None,
        });
    }
}

fn start(program: &str, args: &[String]) -> io::Result<(Child, Bridge, mpsc::Receiver<Input>)> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        // The agent's own diagnostics go where ours go: into the service's log.
        .stderr(Stdio::inherit())
        .process_group(0)
        .spawn()?;
    AGENT_PID.store(child.id() as i32, Ordering::SeqCst);
    let agent = child.stdin.take().expect("piped");
    let from_agent = child.stdout.take().expect("piped");
    let (tx, rx) = mpsc::channel();
    let agent_tx: Sender<Input> = tx.clone();
    thread::spawn(move || {
        let mut reader = BufReader::new(from_agent);
        let mut line = Vec::new();
        loop {
            line.clear();
            let read = (&mut reader)
                .take(MAX_LINE as u64 + 1)
                .read_until(b'\n', &mut line);
            if !matches!(read, Ok(n) if n > 0 && n <= MAX_LINE) {
                let _ = agent_tx.send(Input::AgentGone);
                return;
            }
            // Not JSON: some agents print a banner. Skipped.
            if let Ok(message) = serde_json::from_slice::<Value>(&line) {
                let _ = agent_tx.send(Input::Agent(message));
            }
        }
    });
    thread::spawn(move || {
        let mut stdin = io::stdin().lock();
        let mut buf = Vec::new();
        loop {
            match proto::read_frame::<Request>(&mut stdin, MAX_OP_FRAME, &mut buf) {
                Ok(Some(request)) => {
                    let _ = tx.send(Input::Op(request));
                }
                Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                    eprintln!("a request that is not one: {e}")
                }
                _ => {
                    let _ = tx.send(Input::Closed);
                    return;
                }
            }
        }
    });
    let bridge = Bridge {
        agent,
        next: 0,
        asked: HashMap::new(),
        session: None,
        turn: false,
        loading: false,
        opening: false,
        can_load: false,
        takes_http: false,
        sign_in: String::new(),
        connectors: Vec::new(),
        permissions: HashMap::new(),
        questions: 0,
        started: Vec::new(),
        in_progress_output: HashMap::new(),
        plans: 0,
        aborted: false,
        cancel_deadline: None,
    };
    Ok((child, bridge, rx))
}

/// Runs the agent `args[0]` with the rest as its arguments until the service says stop, or
/// either side goes away. Gives the exit code.
pub fn run(args: &[String]) -> i32 {
    let Some((program, rest)) = args.split_first() else {
        eprintln!("usage: agentcore acp <agent program> [arguments]");
        return 2;
    };
    let (mut child, mut bridge, inputs) = match start(program, rest) {
        Ok(started) => started,
        Err(e) => {
            eprintln!("cannot start the agent `{program}`: {e}");
            return 1;
        }
    };
    // We ask for nothing of ours: the agent reads, writes and runs by itself, in its folder.
    let caps = json!({"fs": {"readTextFile": false, "writeTextFile": false}, "terminal": false});
    let params = json!({"protocolVersion": ACP, "clientCapabilities": caps});
    bridge.request("initialize", params, Asked::Initialize);
    let mut code = 0;
    loop {
        let next = match bridge.cancel_deadline {
            None => inputs.recv().ok(),
            Some(deadline) => match deadline
                .checked_duration_since(Instant::now())
                .map(|remaining| inputs.recv_timeout(remaining))
            {
                Some(Ok(input)) => Some(input),
                Some(Err(RecvTimeoutError::Disconnected)) => None,
                None | Some(Err(RecvTimeoutError::Timeout)) => {
                    if bridge.turn && bridge.aborted {
                        eprintln!("the agent did not answer cancellation in time");
                        bridge.end_turn(TurnEnd::Aborted, None);
                        break;
                    }
                    bridge.cancel_deadline = None;
                    continue;
                }
            },
        };
        let Some(input) = next else {
            break;
        };
        match input {
            Input::Op(Request { id, op: Op::Stop }) => {
                respond(id, Ok(()));
                break;
            }
            Input::Op(Request { id, op }) => bridge.op(id, op),
            Input::Closed => break,
            Input::Agent(message) => {
                if let Err(e) = bridge.agent(message) {
                    eprintln!("{e}");
                    code = 1;
                    break;
                }
            }
            Input::AgentGone => {
                eprintln!("the agent `{program}` stopped");
                if bridge.turn {
                    bridge.end_turn(TurnEnd::Error, Some("the agent stopped".into()));
                }
                code = 1;
                break;
            }
        }
    }
    kill_group(child.id() as i32);
    let _ = child.kill();
    let _ = child.wait();
    code
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diff_renders_unified_hunk_with_context() {
        let content = json!({
            "type": "diff",
            "path": "src/lib.rs",
            "oldText": "1\n2\n3\n4\n5\n6\n7\n8\n9",
            "newText": "1\n2\n3\n4\nFIVE\n6\n7\n8\n9",
        });
        assert_eq!(
            text_of(&content),
            "--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -2,7 +2,7 @@\n 2\n 3\n 4\n-5\n+FIVE\n 6\n 7\n 8"
        );
    }

    #[test]
    fn diff_renders_file_creation_and_deletion() {
        let added = json!({
            "type": "diff",
            "path": "new.txt",
            "newText": "hello\nworld",
        });
        assert_eq!(
            text_of(&added),
            "--- /dev/null\n+++ b/new.txt\n@@ -0,0 +1,2 @@\n+hello\n+world"
        );

        let deleted = json!({
            "type": "diff",
            "path": "old.txt",
            "oldText": "gone\nsoon",
        });
        assert_eq!(
            text_of(&deleted),
            "--- a/old.txt\n+++ /dev/null\n@@ -1,2 +0,0 @@\n-gone\n-soon"
        );
    }

    #[test]
    fn diff_without_text_falls_back_to_changed_path() {
        assert_eq!(
            text_of(&json!({"type": "diff", "path": "src/main.rs"})),
            "changed src/main.rs"
        );
        assert_eq!(text_of(&json!({"type": "diff"})), "changed a file");
    }

    #[test]
    fn diff_is_bounded_at_output_cap_on_utf8_boundary() {
        let line = "🦀".repeat(50);
        let big = vec![line.as_str(); 500].join("\n");
        let rendered = text_of(&json!({
            "type": "diff",
            "path": "huge.txt",
            "newText": big,
        }));
        assert!(rendered.len() <= OUTPUT_CAP, "len={}", rendered.len());
        assert!(rendered.starts_with("--- /dev/null\n+++ b/huge.txt\n"));
        assert!(rendered.ends_with(DIFF_CUT));
    }

    #[test]
    fn resource_link_formats_name_uri_and_short_description() {
        assert_eq!(
            text_of(&json!({
                "type": "resource_link",
                "name": "README.md",
                "uri": "file:///repo/README.md",
            })),
            "[resource_link: README.md (file:///repo/README.md)]"
        );
        assert_eq!(
            text_of(&json!({
                "type": "resource_link",
                "uri": "file:///repo/README.md",
            })),
            "[resource_link: file:///repo/README.md]"
        );
        assert_eq!(
            text_of(&json!({
                "type": "resource_link",
                "name": "README.md",
                "uri": "file:///repo/README.md",
                "description": "Project overview",
            })),
            "[resource_link: README.md (file:///repo/README.md) - Project overview]"
        );
    }

    #[test]
    fn resource_formats_embedded_text_blob_and_bare() {
        assert_eq!(
            text_of(&json!({
                "type": "resource",
                "resource": {
                    "uri": "file:///a.rs",
                    "mimeType": "text/x-rust",
                    "text": "fn main() {}",
                },
            })),
            "[resource: file:///a.rs (text/x-rust)]\nfn main() {}"
        );
        assert_eq!(
            text_of(&json!({
                "type": "resource",
                "resource": {
                    "uri": "file:///a.rs",
                    "text": "plain",
                },
            })),
            "[resource: file:///a.rs]\nplain"
        );
        assert_eq!(
            text_of(&json!({
                "type": "resource",
                "resource": {
                    "uri": "file:///img.png",
                    "mimeType": "image/png",
                    "blob": "iVBORw0KGgo=",
                },
            })),
            "[resource: file:///img.png (image/png), binary blob]"
        );
        assert_eq!(
            text_of(&json!({
                "type": "resource",
                "resource": {
                    "uri": "file:///empty",
                },
            })),
            "[resource: file:///empty]"
        );
    }

    #[test]
    fn terminal_and_image_format_tags() {
        assert_eq!(
            text_of(&json!({"type": "terminal", "terminalId": "term-7"})),
            "[terminal: term-7]"
        );
        assert_eq!(
            text_of(&json!({"type": "image", "mimeType": "image/png"})),
            "[image: image/png]"
        );
    }

    #[test]
    fn append_streamed_bounds_memory_and_truncates_utf8() {
        let mut buf = String::new();
        let chunk = "é".repeat(OUTPUT_CAP / 2);
        append_streamed(&mut buf, &chunk);
        append_streamed(&mut buf, "overflow");
        assert!(buf.len() > OUTPUT_CAP);
        assert!(buf.len() <= OUTPUT_CAP + 8);
        cap_output(&mut buf);
        assert!(buf.ends_with(OUTPUT_CUT));
        assert!(buf.len() <= OUTPUT_CAP + OUTPUT_CUT.len());
    }

    #[test]
    fn cancel_timeout_parses_defaults_and_clamps() {
        assert_eq!(
            parse_cancel_timeout(None),
            Duration::from_millis(DEFAULT_CANCEL_MS)
        );
        assert_eq!(
            parse_cancel_timeout(Some("10")),
            Duration::from_millis(MIN_CANCEL_MS)
        );
        assert_eq!(
            parse_cancel_timeout(Some("150")),
            Duration::from_millis(150)
        );
        assert_eq!(
            parse_cancel_timeout(Some("999999")),
            Duration::from_millis(MAX_CANCEL_MS)
        );
        assert_eq!(
            parse_cancel_timeout(Some("not-a-number")),
            Duration::from_millis(DEFAULT_CANCEL_MS)
        );
    }
}
