//! `agentcore acp <agent program> [arguments]`: an engine that runs an installed agent
//! through the Agent Client Protocol. To the service it is an engine like any other
//! (`PROTOCOL.md`); to the agent it is an ACP client: JSON-RPC, one message per line, over the
//! agent's standard input and output. The agent keeps its own model, login and tools; this
//! only translates.

use crate::tools::OUTPUT_CAP;
#[cfg(unix)]
use crate::tools::kill_group;
use proto::connectors::{Connector, Transport};
use proto::permissions::{APPROVE, DENY, Kind};
use proto::{Event, MAX_EVENT_FRAME, MAX_OP_FRAME, Op, PROTOCOL, Request, Tokens, TurnEnd};
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::io::Read;
use std::io::{self, BufRead, BufReader, Write};
#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::mpsc::{self, Sender};
use std::thread;

/// The ACP version this program speaks.
const ACP: u64 = 1;
/// Most bytes of one line from the agent.
const MAX_LINE: usize = MAX_EVENT_FRAME;
/// Most serialized bytes kept for one argument field in `Event::ToolStart`.
const MAX_TOOL_ARGS: usize = 256 << 10;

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
    /// Plans shown, to give each an id of its own.
    plans: u64,
    /// The turn was aborted: however the agent ends it, it ends `aborted`.
    aborted: bool,
}

/// The agent's process group (equal to its pid), so neither it nor its children survive exit.
static AGENT_PID: AtomicI32 = AtomicI32::new(0);

fn kill_child(child: &mut Child) {
    #[cfg(unix)]
    kill_group(child.id() as i32);
    let _ = child.kill();
    let _ = child.wait();
    AGENT_PID.store(0, Ordering::SeqCst);
}

fn out(event: &Event) {
    let mut stdout = io::stdout().lock();
    if let Err(e) = proto::write_frame(&mut stdout, event, MAX_EVENT_FRAME) {
        // The service is gone (or would not take the line): nothing left to translate for.
        eprintln!("cannot send an event: {e}");
        let pid = AGENT_PID.load(Ordering::SeqCst);
        if pid > 0 {
            #[cfg(unix)]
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
        _ if content["type"] == "text" => content["text"].as_str().unwrap_or("").to_owned(),
        // A tool call wraps its content once more.
        _ if content["type"] == "content" => text_of(&content["content"]),
        _ if content["type"] == "diff" => {
            format!("changed {}", content["path"].as_str().unwrap_or("a file"))
        }
        _ => String::new(),
    }
}

/// What Bate's permissions call the agent's kind of tool, and what exactly it acts on.
fn action(call: &Value) -> (Option<Kind>, Option<String>) {
    let title = call["title"].as_str().unwrap_or("a tool").to_owned();
    let input = &call["rawInput"];
    let multi = call["locations"]
        .as_array()
        .filter(|locs| locs.len() > 1)
        .map(|locs| {
            let mut joined = locs
                .iter()
                .map(|loc| loc["path"].as_str().unwrap_or("?"))
                .collect::<Vec<_>>()
                .join("\n");
            if joined.len() > MAX_TOOL_ARGS {
                joined.truncate(joined.floor_char_boundary(MAX_TOOL_ARGS));
                joined.push_str("\n[truncated]");
            }
            joined
        });
    let path = || {
        let found = call["locations"][0]["path"].as_str();
        let found = found
            .or(input["path"].as_str())
            .or(input["file_path"].as_str());
        found.or(input["filePath"].as_str()).map(str::to_owned)
    };
    match call["kind"].as_str() {
        // Multiple locations cannot be matched by a single-path grant: force an explicit prompt
        // showing every path.
        Some("read" | "search" | "edit" | "delete" | "move") if multi.is_some() => (None, multi),
        Some("read" | "search") => (Some(Kind::Read), Some(path().unwrap_or(title))),
        Some("edit" | "delete" | "move") => (Some(Kind::Write), Some(path().unwrap_or(title))),
        Some("execute") => {
            let command = input["command"].as_str().map(str::to_owned);
            (Some(Kind::Run), Some(command.unwrap_or(title)))
        }
        // No kind Bate knows: the user is asked each time.
        _ => (None, multi),
    }
}

fn bound_tool_arg(value: &Value, cap: usize) -> Value {
    let serialized = value.to_string();
    if serialized.len() <= cap {
        return value.clone();
    }
    Value::String(format!(
        "[truncated: {} bytes exceeds {} KiB limit]",
        serialized.len(),
        cap >> 10
    ))
}

fn tool_args(call: &Value) -> Map<String, Value> {
    let mut args = Map::new();
    for key in ["title", "rawInput", "locations"] {
        if let Some(value) = call.get(key).filter(|v| !v.is_null()) {
            args.insert(key.to_owned(), bound_tool_arg(value, MAX_TOOL_ARGS));
        }
    }
    args
}

fn pick_option(params: &Value, kinds: &[&str]) -> Option<Value> {
    let options = params["options"].as_array()?;
    let found = kinds
        .iter()
        .find_map(|kind| options.iter().find(|o| o["kind"] == *kind))?;
    found.get("optionId").filter(|v| !v.is_null()).cloned()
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
            // shortcut: the turn ends when the agent answers the cancellation, as ACP requires of
            // it; an agent that never does keeps the bot busy until its engine is stopped.
            Op::Abort => {
                respond(id, Ok(()));
                if self.turn {
                    self.aborted = true;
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
            (Some("session/update"), _) => self.update(&message["params"]),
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
                let result = match message.get("error").filter(|e| !e.is_null()) {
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

    fn wrong_session(&self, params: &Value) -> bool {
        matches!(
            (params["sessionId"].as_str(), self.session.as_deref()),
            (Some(incoming), Some(active)) if incoming != active
        )
    }

    fn start_tool(&mut self, call: &Value) {
        let Some(id) = call["toolCallId"].as_str() else {
            return;
        };
        if self.started.iter().any(|started| started == id) {
            return;
        }
        self.started.push(id.to_owned());
        out(&Event::ToolStart {
            call: id.to_owned(),
            tool: call["kind"].as_str().unwrap_or("tool").to_owned(),
            args: tool_args(call),
        });
    }

    fn update(&mut self, params: &Value) {
        if self.loading || !self.turn || self.wrong_session(params) {
            return;
        }
        let update = &params["update"];
        let delta = || text_of(&update["content"]);
        match update["sessionUpdate"].as_str() {
            Some("agent_message_chunk") => out(&Event::Text { delta: delta() }),
            Some("agent_thought_chunk") => out(&Event::Thinking { delta: delta() }),
            Some("tool_call") => self.start_tool(update),
            Some("tool_call_update") => {
                let failed = update["status"] == "failed";
                if !(failed || update["status"] == "completed") {
                    return;
                }
                // Some agents report a call only when it is over.
                self.start_tool(update);
                let Some(id) = update["toolCallId"].as_str() else {
                    return;
                };
                let mut output = text_of(&update["content"]);
                if output.is_empty() && !update["rawOutput"].is_null() {
                    output = match &update["rawOutput"] {
                        Value::String(text) => text.clone(),
                        other => other.to_string(),
                    };
                }
                if output.len() > OUTPUT_CAP {
                    output.truncate(output.floor_char_boundary(OUTPUT_CAP));
                    output.push_str("\n[output cut at 64 KiB]");
                }
                self.started.retain(|started| started != id);
                out(&Event::ToolEnd {
                    call: id.to_owned(),
                    output,
                    is_error: failed,
                    undo: None,
                });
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
        if !self.turn || self.aborted || self.wrong_session(params) {
            let result = json!({"outcome": {"outcome": "cancelled"}});
            return self.send(&json!({"jsonrpc": "2.0", "id": request, "result": result}));
        }
        let call = &params["toolCall"];
        self.start_tool(call);
        self.questions += 1;
        let question = format!("q{}", self.questions);
        // Never fall back from `allow_once` to `allow_always`: a one-time approval in Bate must
        // not silently grant permanent permission inside the agent.
        let permission = Permission {
            request,
            allow: pick_option(params, &["allow_once"]),
            reject: pick_option(params, &["reject_once", "reject_always"]),
        };
        self.permissions.insert(question.clone(), permission);
        let (kind, target) = action(call);
        out(&Event::Question {
            question,
            title: call["title"].as_str().unwrap_or("Use a tool").to_owned(),
            options: vec![APPROVE.into(), DENY.into()],
            target,
            kind,
            secret: None,
        });
    }
}

fn start(program: &str, args: &[String]) -> io::Result<(Child, Bridge, mpsc::Receiver<Input>)> {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        // The agent's own diagnostics go where ours go: into the service's log.
        .stderr(Stdio::inherit());
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command.spawn()?;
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
        plans: 0,
        aborted: false,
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
    for input in inputs {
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
    kill_child(&mut child);
    code
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multi_location_edit_forces_prompt_and_lists_every_path() {
        let call = json!({
            "title": "Edit files",
            "kind": "edit",
            "locations": [{"path": "a.rs"}, {"path": "b.rs"}]
        });
        let (kind, target) = action(&call);
        assert_eq!(kind, None);
        let target = target.expect("all paths shown in target");
        assert!(
            target.contains("a.rs") && target.contains("b.rs"),
            "{target}"
        );

        let single = json!({
            "title": "Edit file",
            "kind": "edit",
            "locations": [{"path": "a.rs"}]
        });
        assert_eq!(action(&single), (Some(Kind::Write), Some("a.rs".into())));
    }

    #[test]
    fn allow_once_never_falls_back_to_allow_always() {
        let only_always = json!({
            "options": [
                {"optionId": "ever", "name": "Always allow", "kind": "allow_always"},
                {"optionId": "no", "name": "Reject", "kind": "reject_once"}
            ]
        });
        assert_eq!(pick_option(&only_always, &["allow_once"]), None);
        assert_eq!(
            pick_option(&only_always, &["reject_once", "reject_always"]),
            Some(json!("no"))
        );

        let with_once = json!({
            "options": [
                {"optionId": "ever", "name": "Always allow", "kind": "allow_always"},
                {"optionId": "yes", "name": "Allow", "kind": "allow_once"}
            ]
        });
        assert_eq!(pick_option(&with_once, &["allow_once"]), Some(json!("yes")));
    }

    #[test]
    fn oversized_tool_args_are_truncated_within_cap() {
        let big = "x".repeat(MAX_TOOL_ARGS + 1024);
        let call = json!({
            "title": "Write",
            "rawInput": {"content": big},
            "locations": [{"path": "a.txt"}]
        });
        let args = tool_args(&call);
        assert_eq!(args["title"], json!("Write"));
        assert_eq!(args["locations"], json!([{"path": "a.txt"}]));
        let raw = args["rawInput"].as_str().expect("truncated placeholder");
        assert!(raw.contains("truncated"), "{raw}");
        assert!(raw.len() < 128, "{raw}");
    }
}
