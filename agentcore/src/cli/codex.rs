//! `codex`, driven over `codex app-server` (JSON-RPC, one JSON object a line, on stdio): it asks
//! before it changes a file or runs a command, and each ask becomes the engine's `question`.

use super::{CHILD_PID, ParseState, TurnParams, cap_text, kill_child, out, shown_args};
use crate::processes;
use crate::tools::lock;
use proto::permissions::{APPROVE, DENY, Kind};
use proto::safety::{check_builtin_sensitive_path, check_credential_path, redact_tool_secrets};
use proto::{Event, Tokens, TurnMode};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{ChildStdin, Command};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};
use std::thread;
use std::time::Duration;

/// The permission profile of a run, defined on the command line.
const PROFILE: &str = "bate-asks";

/// A read refusal of a path that does not exist. A profile that refuses any read is one `codex`
/// never leaves: without it, a command the person approved that the sandbox stops is run again
/// with no sandbox at all.
const NO_ESCAPE: &str = r#""/var/empty/bate-no-escape"="deny""#;

/// The most of a change a card shows. A larger one cannot be shown whole, so it is refused.
const SHOWN_MAX: usize = 128 * 1024;

/// How long an interrupted `codex` has to end by itself before it is killed.
const INTERRUPT_GRACE: Duration = Duration::from_secs(2);

/// How an open request is answered.
enum Reply {
    Decision,
    Elicitation,
}

/// The running turn, as the engine's operations reach it.
#[derive(Default)]
struct Live {
    stdin: Option<ChildStdin>,
    /// Open questions, by id: the request each answers.
    open: HashMap<String, (Value, Reply)>,
    /// The thread and turn an interrupt names.
    turn: Option<(String, String)>,
}

static LIVE: LazyLock<Mutex<Live>> = LazyLock::new(Mutex::default);

fn send(live: &mut Live, message: &Value) {
    let Some(stdin) = &mut live.stdin else {
        return;
    };
    // A `codex` that is gone shows as the end of its output.
    let _ = writeln!(stdin, "{message}").and_then(|()| stdin.flush());
}

fn reply(live: &mut Live, id: Value, reply: &Reply, yes: bool) {
    let result = match reply {
        Reply::Decision => json!({"decision": if yes { "accept" } else { "decline" }}),
        Reply::Elicitation if yes => json!({"action": "accept", "content": {}}),
        Reply::Elicitation => json!({"action": "decline"}),
    };
    send(live, &json!({"jsonrpc": "2.0", "id": id, "result": result}));
}

/// The person's, or the service's, answer to an open question.
pub(super) fn answer(question: &str, choice: &str) {
    let mut live = lock(&LIVE);
    if let Some((id, how)) = live.open.remove(question) {
        reply(&mut live, id, &how, choice == APPROVE);
    }
}

/// Refuses what is open and interrupts the turn; a `codex` that does not end is killed.
pub(super) fn abort() {
    let pid = *lock(&CHILD_PID);
    let mut live = lock(&LIVE);
    for (_, (id, how)) in std::mem::take(&mut live.open) {
        reply(&mut live, id, &how, false);
    }
    let Some((thread_id, turn_id)) = live.turn.clone() else {
        drop(live);
        return kill_child();
    };
    let params = json!({"threadId": thread_id, "turnId": turn_id});
    send(
        &mut live,
        &json!({"jsonrpc": "2.0", "id": "interrupt", "method": "turn/interrupt", "params": params}),
    );
    drop(live);
    thread::spawn(move || {
        thread::sleep(INTERRUPT_GRACE);
        let running = lock(&CHILD_PID);
        if pid > 0 && *running == pid {
            processes::end(pid, &[]);
        }
    });
}

/// The arguments of `codex app-server` for this turn.
pub(super) fn arguments(cmd: &mut Command, p: &TurnParams) {
    cmd.arg("app-server");
    let writable = if p.mode == TurnMode::Act {
        r#",":project_roots"={"."="write",".git"="read",".codex"="read",".agents"="read"},":tmpdir"="write",":slash_tmp"="write""#
    } else {
        ""
    };
    // What the person's own settings say about who decides and what the sandbox allows does not
    // hold for a bot.
    for setting in [
        r#"approvals_reviewer="user""#.to_owned(),
        format!(r#"default_permissions="{PROFILE}""#),
        format!(r#"permissions.{PROFILE}.filesystem={{":root"="read"{writable},{NO_ESCAPE}}}"#),
        format!("permissions.{PROFILE}.network.enabled=false"),
    ] {
        cmd.arg("-c").arg(setting);
    }
    if p.mode == TurnMode::ReadOnly {
        cmd.args(["-c", r#"web_search="disabled""#]);
    }
}

/// The model and the `-c` settings the bot's own arguments name; `app-server` takes no `--model`.
pub(super) fn extra_arguments(extra: &[String]) -> (Option<&str>, Vec<&str>) {
    let (mut model, mut settings) = (None, Vec::new());
    let mut rest = extra.iter();
    while let Some(arg) = rest.next() {
        let (flag, joined) = match arg.split_once('=') {
            Some((flag, value)) if flag.starts_with("--") => (flag, Some(value)),
            _ => (arg.as_str(), None),
        };
        let Some(value) = joined.or_else(|| rest.next().map(String::as_str)) else {
            break;
        };
        match flag {
            "--model" | "-m" => model = Some(value),
            _ => settings.push(value),
        }
    }
    (model, settings)
}

/// What a turn keeps of what `codex` told it.
struct Turn<'a> {
    p: &'a TurnParams,
    /// The changes of each file change that has started, by item.
    changes: HashMap<String, Vec<Value>>,
    /// Why Bate refused an item, shown as what came of it.
    refused: HashMap<String, String>,
    /// The messages whose text was sent on as it came.
    streamed: HashSet<String>,
    thread_id: String,
    /// The turn on that thread, once it has started.
    turn_id: Option<String>,
    /// All the thread has used, as last told.
    used: Value,
}

/// Runs one turn over the child's pipes. `Err` says why it failed.
pub(super) fn drive(
    p: &TurnParams,
    stdin: ChildStdin,
    stdout: impl BufRead,
    st: &mut ParseState,
) -> Result<(), String> {
    *lock(&LIVE) = Live {
        stdin: Some(stdin),
        ..Live::default()
    };
    let ended = converse(p, stdout, st);
    *lock(&LIVE) = Live::default();
    ended
}

fn request(id: u32, method: &str, params: Value) {
    let message = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
    send(&mut lock(&LIVE), &message);
}

const INITIALIZE: u32 = 1;
const THREAD: u32 = 2;
const TURN: u32 = 3;

fn converse(p: &TurnParams, stdout: impl BufRead, st: &mut ParseState) -> Result<(), String> {
    let program = &p.program;
    let mut turn = Turn {
        p,
        changes: HashMap::new(),
        refused: HashMap::new(),
        streamed: HashSet::new(),
        thread_id: String::new(),
        turn_id: None,
        used: Value::Null,
    };
    let client = json!({"name": "bate", "title": "Bate", "version": env!("CARGO_PKG_VERSION")});
    request(INITIALIZE, "initialize", json!({"clientInfo": client}));
    let mut initialized = false;
    for line in stdout.split(b'\n') {
        let Ok(line) = line else { break };
        let Ok(message) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        match message["method"].as_str() {
            Some(method) if message.get("id").is_some() => {
                turn.server_request(method, message["id"].clone(), &message["params"]);
            }
            Some(method) => {
                if turn.notification(method, &message["params"], st)? {
                    return Ok(());
                }
            }
            None => {
                let failed = message["error"]["message"].as_str();
                match message["id"].as_u64().map(|id| id as u32) {
                    Some(INITIALIZE) => {
                        if let Some(why) = failed {
                            return Err(format!("`{program}` did not start: {why}"));
                        }
                        initialized = true;
                        send(
                            &mut lock(&LIVE),
                            &json!({"jsonrpc": "2.0", "method": "initialized"}),
                        );
                        turn.open_thread();
                    }
                    Some(THREAD) => {
                        if let Some(why) = failed {
                            return Err(match &p.session_id {
                                Some(id) => format!(
                                    "Codex cannot resume conversation {id}: {why}. Start a new conversation."
                                ),
                                None => format!("Codex did not start a conversation: {why}"),
                            });
                        }
                        turn.thread_opened(&message["result"], st)?;
                    }
                    Some(TURN) => {
                        if let Some(why) = failed {
                            return Err(format!("Codex did not start the turn: {why}"));
                        }
                        if let Some(id) = message["result"]["turn"]["id"].as_str() {
                            lock(&LIVE).turn = Some((turn.thread_id.clone(), id.to_owned()));
                            turn.turn_id = Some(id.to_owned());
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    Err(if initialized {
        format!("`{program}` stopped before the turn ended")
    } else {
        format!("`{program}` has no `app-server`: update Codex")
    })
}

impl Turn<'_> {
    fn policy(&self) -> &'static str {
        if self.p.mode == TurnMode::Act {
            "untrusted"
        } else {
            "never"
        }
    }

    fn open_thread(&self) {
        let (extra_model, _) = extra_arguments(&self.p.extra_args);
        let mut params = json!({
            "cwd": self.p.work,
            "approvalPolicy": self.policy(),
            "approvalsReviewer": "user",
        });
        if let Some(model) = self.p.model.as_deref().or(extra_model) {
            params["model"] = json!(model);
        }
        match &self.p.session_id {
            Some(id) => {
                params["threadId"] = json!(id);
                params["excludeTurns"] = json!(true);
                request(THREAD, "thread/resume", params);
            }
            None => request(THREAD, "thread/start", params),
        }
    }

    fn thread_opened(&mut self, result: &Value, st: &mut ParseState) -> Result<(), String> {
        // Nothing runs under limits other than Bate's: a `codex` too old to take them says so.
        if result["activePermissionProfile"]["id"] != PROFILE
            || result["approvalPolicy"] != self.policy()
        {
            return Err(format!(
                "`{}` did not take Bate's limits for this run: update Codex",
                self.p.program
            ));
        }
        let Some(id) = result["thread"]["id"].as_str() else {
            return Err("Codex named no conversation".into());
        };
        self.thread_id = id.to_owned();
        if self.p.session_id.as_deref() != Some(id) && super::validate_session_id(id) {
            out(&Event::Session {
                session: id.to_owned(),
            });
        }
        st.session_id = Some(id.to_owned());
        let input = json!([{"type": "text", "text": self.p.prompt}]);
        request(TURN, "turn/start", json!({"threadId": id, "input": input}));
        Ok(())
    }

    /// `true`: the turn is over.
    fn notification(
        &mut self,
        method: &str,
        params: &Value,
        st: &mut ParseState,
    ) -> Result<bool, String> {
        // A helper of this turn has a thread of its own. Of it only the calls are shown, which
        // the person may be asked about.
        let own = params["threadId"] == self.thread_id.as_str();
        let item = &params["item"];
        match method {
            "item/started" => self.item_started(item, st),
            "item/completed"
                if own || !matches!(item["type"].as_str(), Some("agentMessage" | "reasoning")) =>
            {
                self.item_completed(item, st);
            }
            "item/agentMessage/delta" if own => {
                if let (Some(item), Some(delta)) =
                    (params["itemId"].as_str(), params["delta"].as_str())
                    && !delta.is_empty()
                {
                    self.streamed.insert(item.to_owned());
                    out(&Event::Text {
                        delta: delta.to_owned(),
                    });
                }
            }
            "thread/tokenUsage/updated" if own => {
                let usage = &params["tokenUsage"];
                // The same state may be told again, and a thread that is resumed tells that of
                // the turn before.
                let counted = usage["total"] == self.used;
                self.used = usage["total"].clone();
                if !counted && params["turnId"].as_str() == self.turn_id.as_deref() {
                    let count = |key: &str| usage["last"][key].as_u64().unwrap_or(0);
                    let tokens = st.usage.get_or_insert(Tokens::default());
                    tokens.input += count("inputTokens");
                    tokens.cached += count("cachedInputTokens");
                    tokens.output += count("outputTokens");
                }
            }
            "error" if own && params["willRetry"] != true => {
                st.error = params["error"]["message"].as_str().map(str::to_owned);
            }
            "turn/completed" if own => {
                let ended = &params["turn"];
                if ended["status"] == "failed" {
                    let why = ended["error"]["message"].as_str();
                    return Err(why.unwrap_or("codex turn failed").to_owned());
                }
                return Ok(true);
            }
            _ => {}
        }
        Ok(false)
    }

    fn item_started(&mut self, item: &Value, st: &mut ParseState) {
        let Some(id) = item["id"].as_str() else {
            return;
        };
        match item["type"].as_str() {
            Some("commandExecution") => {
                let args = json!({"command": item["command"]});
                st.emit_tool_start(id.to_owned(), "run".into(), args);
            }
            Some("fileChange") => {
                let changes = item["changes"].as_array().cloned().unwrap_or_default();
                let args = json!({"changes": changes});
                self.changes.insert(id.to_owned(), changes);
                st.emit_tool_start(id.to_owned(), "edit".into(), args);
            }
            Some("mcpToolCall") => {
                let tool = super::codex_mcp_tool(item);
                st.emit_tool_start(id.to_owned(), tool, item["arguments"].clone());
            }
            _ => {}
        }
    }

    fn item_completed(&mut self, item: &Value, st: &mut ParseState) {
        let id = item["id"].as_str().unwrap_or_default();
        let kind = item["type"].as_str().unwrap_or_default();
        let text = |key: &str| item[key].as_str().filter(|t| !t.is_empty());
        match kind {
            "agentMessage" => {
                if let Some(delta) = text("text").filter(|_| !self.streamed.contains(id)) {
                    out(&Event::Text {
                        delta: delta.to_owned(),
                    });
                }
            }
            "reasoning" => {
                let parts = item["summary"].as_array().into_iter().flatten();
                let delta: Vec<&str> = parts.filter_map(Value::as_str).collect();
                if !delta.is_empty() {
                    out(&Event::Thinking {
                        delta: delta.join("\n"),
                    });
                }
            }
            "commandExecution" | "fileChange" | "mcpToolCall" => {
                if !st.started_tools.contains(id) && !st.bridged.contains_key(id) {
                    self.item_started(item, st);
                }
                let status = item["status"].as_str().unwrap_or_default();
                let refused = self.refused.remove(id);
                let failed = refused.is_some()
                    || matches!(status, "failed" | "declined")
                    || item["exitCode"].as_i64().is_some_and(|code| code != 0);
                let output = refused.unwrap_or_else(|| match kind {
                    _ if status == "declined" => "Declined: nothing was done.".into(),
                    "commandExecution" => text("aggregatedOutput").unwrap_or_default().into(),
                    "fileChange" => item["changes"].to_string(),
                    _ if item["result"].is_null() => item["error"].to_string(),
                    _ => item["result"].to_string(),
                });
                st.emit_tool_end(id.to_owned(), output, failed);
            }
            _ => {}
        }
    }

    fn server_request(&mut self, method: &str, id: Value, params: &Value) {
        let item = params["itemId"].as_str().unwrap_or_default().to_owned();
        let may_ask = self.p.mode == TurnMode::Act && !self.p.aborted.load(Ordering::SeqCst);
        let asked = match method {
            "item/commandExecution/requestApproval" => Some(self.command(params)),
            "item/fileChange/requestApproval" => Some(self.file_change(params, &item)),
            // Wider permissions cover more than the one action a person can be shown.
            "item/permissions/requestApproval" => {
                let result = json!({"permissions": {}, "scope": "turn"});
                let message = json!({"jsonrpc": "2.0", "id": id, "result": result});
                return send(&mut lock(&LIVE), &message);
            }
            "mcpServer/elicitation/request" => {
                let call = params["_meta"]["codex_approval_kind"] == "mcp_tool_call";
                return match mcp_card(params) {
                    Some(card) if may_ask && call => ask(id, Reply::Elicitation, card),
                    _ => reply(&mut lock(&LIVE), id, &Reply::Elicitation, false),
                };
            }
            _ => None,
        };
        match asked {
            Some(Ok(card)) if may_ask => ask(id, Reply::Decision, card),
            Some(card) => {
                if let Err(why) = card {
                    self.refused.insert(item, why);
                }
                reply(&mut lock(&LIVE), id, &Reply::Decision, false);
            }
            None => {
                let error = json!({"code": -32601, "message": "Bate does not answer this"});
                let message = json!({"jsonrpc": "2.0", "id": id, "error": error});
                send(&mut lock(&LIVE), &message);
            }
        }
    }

    fn command(&self, params: &Value) -> Result<Card, String> {
        let given = |key: &str| !params[key].is_null();
        if given("networkApprovalContext") || given("additionalPermissions") {
            return Err("Declined: it asked for more access than the bot has.".into());
        }
        let Some(command) = params["command"].as_str().filter(|c| !c.is_empty()) else {
            return Err("Declined: there was no command to show.".into());
        };
        // Where it runs is part of what it does.
        let target = match params["cwd"].as_str() {
            Some(cwd) if Path::new(cwd) != self.p.work => format!("cd {cwd} && {command}"),
            _ => command.to_owned(),
        };
        let target = redact_tool_secrets(&target).0;
        if target.len() > SHOWN_MAX {
            return Err("Declined: the command is too long to show whole.".into());
        }
        let title = if params["kind"] == "writeStdin" {
            format!("Type into a running command: {target}")
        } else {
            format!("Run: {target}")
        };
        Ok(Card {
            kind: Kind::Run,
            title,
            target,
            detail: None,
        })
    }

    fn file_change(&self, params: &Value, item: &str) -> Result<Card, String> {
        if !params["grantRoot"].is_null() {
            return Err("Declined: it asked to write to more folders than the bot may.".into());
        }
        let changes = self
            .changes
            .get(item)
            .map(Vec::as_slice)
            .unwrap_or_default();
        if changes.is_empty() {
            return Err("Declined: there was no change to show.".into());
        }
        let mut paths = Vec::new();
        let mut detail = String::new();
        let mut secret = false;
        for change in changes {
            let Some(path) = change["path"].as_str() else {
                return Err("Declined: a change named no file.".into());
            };
            let moved = change["kind"]["move_path"].as_str();
            for one in std::iter::once(path).chain(moved) {
                let one = Path::new(one);
                if !self.writable(one) {
                    return Err(format!(
                        "Declined: {} is outside the folders this bot may write.",
                        one.display()
                    ));
                }
                secret |= check_credential_path(one).is_err()
                    || check_builtin_sensitive_path(one, true).is_err();
                paths.push(one.display().to_string());
            }
            let diff = change["diff"].as_str().unwrap_or_default();
            let (verb, mark) = match change["kind"]["type"].as_str() {
                Some("add") => ("Add", Some("+ ")),
                Some("delete") => ("Delete", Some("- ")),
                _ => ("Change", None),
            };
            detail.push_str(&format!("{verb} {path}"));
            if let Some(moved) = moved {
                detail.push_str(&format!(", moved to {moved}"));
            }
            detail.push('\n');
            match mark {
                Some(mark) => {
                    for line in diff.lines() {
                        detail.push_str(mark);
                        detail.push_str(line);
                        detail.push('\n');
                    }
                }
                None => detail.push_str(diff),
            }
            if detail.len() > SHOWN_MAX {
                return Err(
                    "Declined: the change is too large to show whole. Make it in smaller parts."
                        .into(),
                );
            }
        }
        let target = paths.join("\n");
        Ok(Card {
            // A secret file is asked about every time, whatever the level.
            kind: if secret { Kind::HardStop } else { Kind::Write },
            title: format!("Edit {target}"),
            target,
            detail: Some(redact_tool_secrets(&detail).0),
        })
    }

    /// Whether the sandbox would let a command of this run write `path`.
    fn writable(&self, path: &Path) -> bool {
        if !path.is_absolute() || path.components().any(|c| c == Component::ParentDir) {
            return false;
        }
        // A link inside a folder may lead out of it: what exists of the path is followed.
        let real = path.ancestors().find_map(|a| {
            let resolved = a.canonicalize().ok()?;
            Some(resolved.join(path.strip_prefix(a).ok()?))
        });
        let Some(real) = real else { return false };
        let kept = [".git", ".codex", ".agents"];
        if let Ok(inside) = real.strip_prefix(&self.p.work) {
            return !kept.iter().any(|k| inside.starts_with(k));
        }
        let temp = [Some(PathBuf::from("/tmp")), Some(std::env::temp_dir())];
        temp.into_iter()
            .flatten()
            .filter_map(|t| t.canonicalize().ok())
            .any(|t| real.starts_with(t))
    }
}

/// What a question shows.
struct Card {
    kind: Kind,
    title: String,
    target: String,
    detail: Option<String>,
}

/// The card of a call of an MCP server of the person's own; `None` when it cannot be shown whole.
fn mcp_card(params: &Value) -> Option<Card> {
    let server = params["serverName"].as_str().unwrap_or("a server");
    let message = params["message"].as_str().unwrap_or("Use a tool");
    let detail = shown_args(&params["_meta"]["tool_params"]);
    let detail = serde_json::to_string_pretty(&detail).unwrap_or_default();
    if detail.len() > SHOWN_MAX {
        return None;
    }
    Some(Card {
        kind: Kind::HardStop,
        title: cap_text(&redact_tool_secrets(message).0),
        target: redact_tool_secrets(server).0,
        detail: Some(detail),
    })
}

fn ask(id: Value, how: Reply, card: Card) {
    static QUESTIONS: AtomicU64 = AtomicU64::new(1);
    let question = format!("cx{}", QUESTIONS.fetch_add(1, Ordering::Relaxed));
    lock(&LIVE).open.insert(question.clone(), (id, how));
    out(&Event::Question {
        question,
        title: card.title,
        options: vec![APPROVE.into(), DENY.into()],
        kind: Some(card.kind),
        target: Some(card.target),
        detail: card.detail,
        secret: None,
        risk: None,
        agent: None,
    });
}
