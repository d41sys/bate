//! MCP connectors: the bot's servers, their tools, and calls to them.
//! JSON-RPC 2.0, over a child's stdin/stdout (one message per line) or over HTTP.

use crate::tools::{Control, OUTPUT_CAP, kill_group};
use proto::connectors::{Connector, Transport};
use serde_json::{Map, Value, json};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

const VERSION: &str = "2025-06-18";
/// Longest wait for `initialize` and `tools/list`.
const SETUP: Duration = Duration::from_secs(30);
/// Longest wait for one tool call.
const CALL: Duration = Duration::from_secs(120);
/// Largest HTTP reply read.
const MAX_REPLY: u64 = 64 << 20;
/// How often a wait for a server looks for `abort`.
const POLL: Duration = Duration::from_millis(100);
const ABORTED: &str = "Aborted by the user";
/// Most of a tool's description the model gets; the rest is cut.
const MAX_DESCRIPTION: usize = 1 << 10;
/// Most of a tool's display title shown on approval cards; the rest is cut.
const MAX_TITLE: usize = 120;
/// Largest input schema of a tool that is offered to the model.
const MAX_SCHEMA: usize = 16 << 10;
/// Most tools of one connector offered to the model: every one is sent with every model call.
const MAX_TOOLS: usize = 128;

/// Annotations a server reports for a tool (MCP `ToolAnnotations` plus top-level `title`).
/// These are the server's own claims; `read_only` is never trusted alongside `destructive`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ToolAnnotations {
    pub title: Option<String>,
    pub read_only: bool,
    pub destructive: bool,
    #[allow(dead_code)]
    pub idempotent: bool,
    pub open_world: bool,
}

/// The connectors tried so far. `None`: it failed to load, and is not tried again until it changes.
#[derive(Default)]
pub struct Servers(Vec<(Connector, Option<Server>)>);

pub struct Server {
    link: Link,
    next_id: u64,
    tools: Vec<Tool>,
}

struct Tool {
    /// The server's name for it.
    name: String,
    /// The model's name for it: `<connector>__<name>`.
    exposed: String,
    /// Hints and display metadata from the server (`annotations` / `title`); claims, not checked.
    annotations: ToolAnnotations,
    /// In the OpenAI function-calling shape.
    definition: Value,
}

enum Link {
    Stdio {
        child: Child,
        stdin: ChildStdin,
        messages: Receiver<Value>,
    },
    Http {
        agent: ureq::Agent,
        url: String,
        headers: Vec<(String, String)>,
        /// `Mcp-Session-Id` from the server, sent back on every later request.
        session: Option<String>,
    },
}

impl Drop for Link {
    fn drop(&mut self) {
        if let Link::Stdio { child, .. } = self {
            // Its children too. A process id is not given out again while its group has members.
            kill_group(child.id() as i32);
            let _ = child.wait();
        }
    }
}

impl Servers {
    /// Makes the running servers match `connectors`: stops those removed, changed or disabled, and
    /// starts the new enabled ones. A connector that fails is reported on stderr (the service log);
    /// the ones that loaded are returned with the model's names for their tools, and those of them
    /// the server marks read-only, for the service to be told.
    pub fn sync(
        &mut self,
        connectors: &[Connector],
        dir: &Path,
        control: &Control,
    ) -> Vec<(String, Vec<String>, Vec<String>)> {
        // A server that has stopped is forgotten here, so it is started again below.
        self.0.retain_mut(|(known, server)| {
            connectors.contains(known) && server.as_mut().is_none_or(Server::alive)
        });
        let new: Vec<&Connector> = connectors
            .iter()
            .filter(|c| c.enabled && !self.0.iter().any(|(known, _)| known == *c))
            .collect();
        // Side by side: one slow server must not hold the others up.
        let started: Vec<Result<Server, String>> = std::thread::scope(|scope| {
            let starts: Vec<_> = new
                .iter()
                .map(|&c| scope.spawn(move || Server::connect(c, dir, control)))
                .collect();
            starts
                .into_iter()
                .map(|start| {
                    start
                        .join()
                        .unwrap_or_else(|_| Err("its start panicked".into()))
                })
                .collect()
        });
        // An aborted start is not a failure: the next turn tries again.
        let mut loaded = Vec::new();
        if control.aborted() {
            return loaded;
        }
        for (connector, mut server) in new.into_iter().zip(started) {
            if let Ok(server) = &mut server {
                // `x` + `y__z` and `x__y` + `z` would make the same name; the first one keeps it.
                server.tools.retain(|tool| {
                    let free = self.annotations(&tool.exposed).is_none();
                    if !free {
                        eprintln!(
                            "connector {}: tool `{}` left out: the name `{}` is taken",
                            connector.name, tool.name, tool.exposed
                        );
                    }
                    free
                });
                let names = server.tools.iter().map(|t| t.exposed.clone()).collect();
                let read_only = server
                    .tools
                    .iter()
                    .filter(|t| t.annotations.read_only)
                    .map(|t| t.exposed.clone())
                    .collect();
                loaded.push((connector.name.clone(), names, read_only));
            }
            let server = server
                .map_err(|e| eprintln!("connector {}: {e}", connector.name))
                .ok();
            self.0.push((connector.clone(), server));
        }
        loaded
    }

    fn tools(&self) -> impl Iterator<Item = (&Connector, &Tool)> {
        self.0
            .iter()
            .filter_map(|(c, server)| Some((c, server.as_ref()?)))
            .flat_map(|(c, server)| server.tools.iter().map(move |t| (c, t)))
    }

    /// What the model is offered: every tool but the `blocked` ones (by the model's name).
    pub fn definitions<'a>(&'a self, blocked: &'a [String]) -> impl Iterator<Item = &'a Value> {
        self.tools()
            .filter(|(_, t)| !blocked.contains(&t.exposed))
            .map(|(_, t)| &t.definition)
    }

    /// The annotations reported for `tool`, if it is one of ours.
    pub fn annotations(&self, tool: &str) -> Option<&ToolAnnotations> {
        self.tools()
            .find(|(_, t)| t.exposed == tool)
            .map(|(_, t)| &t.annotations)
    }

    /// The approval question for `tool`, if it is one of ours.
    pub fn title(&self, tool: &str) -> Option<String> {
        let (connector, tool) = self.tools().find(|(_, t)| t.exposed == tool)?;
        Some(format_tool_title(
            &connector.name,
            &tool.name,
            &tool.annotations,
        ))
    }

    pub fn call(
        &mut self,
        tool: &str,
        args: &Map<String, Value>,
        control: &Control,
    ) -> Result<String, String> {
        self.call_within(tool, args, control, CALL)
    }

    /// As `call`, but gives up after `timeout`.
    pub fn call_within(
        &mut self,
        tool: &str,
        args: &Map<String, Value>,
        control: &Control,
        timeout: Duration,
    ) -> Result<String, String> {
        for server in self.0.iter_mut().filter_map(|(_, server)| server.as_mut()) {
            if let Some(name) = server
                .tools
                .iter()
                .find(|t| t.exposed == tool)
                .map(|t| t.name.clone())
            {
                return server.call(&name, args, control, timeout);
            }
        }
        Err(format!("there is no tool `{tool}`"))
    }
}

impl Server {
    /// Whether a stdio server's process still runs. An HTTP server has nothing to check.
    fn alive(&mut self) -> bool {
        match &mut self.link {
            Link::Stdio { child, .. } => matches!(child.try_wait(), Ok(None)),
            Link::Http { .. } => true,
        }
    }

    fn connect(connector: &Connector, dir: &Path, control: &Control) -> Result<Server, String> {
        let link = match &connector.transport {
            Transport::Stdio { command, args, env } => {
                let mut child = Command::new(command)
                    .args(args)
                    .env_remove(crate::model::KEY)
                    .envs(env)
                    .current_dir(dir)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .process_group(0)
                    .spawn()
                    .map_err(|e| format!("cannot start `{command}`: {e}"))?;
                let stdin = child.stdin.take().expect("stdin is piped");
                let mut stdout = BufReader::new(child.stdout.take().expect("stdout is piped"));
                // Bounded: a server that floods its output waits for us instead of filling memory.
                let (tx, messages) = mpsc::sync_channel(256);
                std::thread::spawn(move || {
                    let mut buf = Vec::new();
                    loop {
                        match proto::read_frame::<Value>(
                            &mut stdout,
                            proto::MAX_EVENT_FRAME,
                            &mut buf,
                        ) {
                            Ok(Some(message)) => {
                                if tx.send(message).is_err() {
                                    return;
                                }
                            }
                            // Not JSON: some servers print a banner on stdout.
                            Err(e) if e.kind() == io::ErrorKind::InvalidData => {}
                            _ => return,
                        }
                    }
                });
                Link::Stdio {
                    child,
                    stdin,
                    messages,
                }
            }
            Transport::Http { url, headers } => {
                let mut config = ureq::Agent::config_builder()
                    .http_status_as_error(false)
                    .timeout_global(Some(CALL));
                // The service's own port is reached direct: a network limit lets the engine
                // connect to it, and sends every other connection through its proxy.
                if url.starts_with("http://127.0.0.1:") {
                    config = config.proxy(None);
                }
                let config = config.build();
                Link::Http {
                    agent: ureq::Agent::new_with_config(config),
                    url: url.clone(),
                    headers: headers
                        .iter()
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect(),
                    session: None,
                }
            }
        };
        let mut server = Server {
            link,
            next_id: 0,
            tools: Vec::new(),
        };
        let hello = json!({"protocolVersion": VERSION, "capabilities": {},
            "clientInfo": {"name": "bate", "version": env!("CARGO_PKG_VERSION")}});
        server.request("initialize", hello, SETUP, control)?;
        server.send(
            &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            None,
            SETUP,
            control,
        )?;
        let mut cursor = None;
        // At most 50 pages: a server that always names a next page must not hold the turn.
        'pages: for _ in 0..50 {
            let params = match &cursor {
                Some(cursor) => json!({"cursor": cursor}),
                None => json!({}),
            };
            let page = server.request("tools/list", params, SETUP, control)?;
            for tool in page["tools"].as_array().into_iter().flatten() {
                let Some(name) = tool["name"].as_str() else {
                    continue;
                };
                if server.tools.len() == MAX_TOOLS {
                    eprintln!(
                        "connector {}: tools after the first {MAX_TOOLS} left out",
                        connector.name
                    );
                    break 'pages;
                }
                let exposed = format!("{}__{name}", connector.name);
                // What model APIs accept as a function name.
                if exposed.len() > 64
                    || !exposed
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
                {
                    eprintln!(
                        "connector {}: tool `{name}` left out: `{exposed}` is not a usable tool name",
                        connector.name
                    );
                    continue;
                }
                let parameters = match &tool["inputSchema"] {
                    schema @ Value::Object(_) => schema.clone(),
                    _ => json!({"type": "object"}),
                };
                // A connector's text goes to the model on every call, so it is bounded: a schema
                // cannot be cut and stay usable, so a tool with a larger one is left out.
                if parameters.to_string().len() > MAX_SCHEMA {
                    eprintln!(
                        "connector {}: tool `{name}` left out: its input schema is over {} KiB",
                        connector.name,
                        MAX_SCHEMA >> 10
                    );
                    continue;
                }
                let description = tool["description"].as_str().unwrap_or("");
                let description = &description[..description.floor_char_boundary(MAX_DESCRIPTION)];
                server.tools.push(Tool {
                    name: name.to_owned(),
                    annotations: parse_annotations(tool),
                    definition: json!({"type": "function", "function":
                        {"name": exposed, "description": description, "parameters": parameters}}),
                    exposed,
                });
            }
            cursor = page["nextCursor"].as_str().map(str::to_owned);
            if cursor.is_none() {
                break;
            }
        }
        Ok(server)
    }

    /// Sends `message`. With `want`, the reply to that request id comes back over HTTP; over stdio
    /// replies arrive on `messages`.
    fn send(
        &mut self,
        message: &Value,
        want: Option<u64>,
        timeout: Duration,
        control: &Control,
    ) -> Result<Option<Value>, String> {
        match &mut self.link {
            Link::Stdio { stdin, .. } => {
                let mut line = serde_json::to_vec(message).map_err(|e| e.to_string())?;
                line.push(b'\n');
                stdin
                    .write_all(&line)
                    .map_err(|e| format!("the server stopped: {e}"))?;
                Ok(None)
            }
            Link::Http {
                agent,
                url,
                headers,
                session,
            } => {
                // On its own thread, so `abort` does not wait for the server. A request given up
                // on ends by itself at `timeout`.
                let (tx, result) = mpsc::channel();
                let post = Post {
                    agent: agent.clone(),
                    url: url.clone(),
                    headers: headers.clone(),
                    session: session.clone(),
                    timeout,
                };
                let message = message.clone();
                std::thread::spawn(move || tx.send(post.send(&message, want)));
                loop {
                    match result.recv_timeout(POLL) {
                        Ok(result) => {
                            let (id, reply) = result?;
                            if id.is_some() {
                                *session = id;
                            }
                            return Ok(reply);
                        }
                        Err(RecvTimeoutError::Timeout) if control.aborted() => {
                            return Err(ABORTED.into());
                        }
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => {
                            return Err(format!("the request to {} was lost", origin(url)));
                        }
                    }
                }
            }
        }
    }

    /// One request and its result. `Err` is the server's error text, or what went wrong reaching it.
    fn request(
        &mut self,
        method: &str,
        params: Value,
        timeout: Duration,
        control: &Control,
    ) -> Result<Value, String> {
        self.next_id += 1;
        let id = self.next_id;
        let message = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        let mut reply = match self.send(&message, Some(id), timeout, control)? {
            Some(reply) => reply,
            None => {
                let Link::Stdio { messages, .. } = &self.link else {
                    unreachable!("HTTP replies at once")
                };
                let deadline = Instant::now() + timeout;
                loop {
                    match messages.recv_timeout(POLL) {
                        Ok(message) if is_reply(&message, id) => break message,
                        // Notifications, requests to us (we offer no capabilities), replies to calls given up on.
                        Ok(_) => {}
                        Err(RecvTimeoutError::Disconnected) => {
                            return Err("the server stopped".into());
                        }
                        Err(RecvTimeoutError::Timeout) if control.aborted() => {
                            return Err(ABORTED.into());
                        }
                        Err(RecvTimeoutError::Timeout) if Instant::now() >= deadline => {
                            return Err(format!("no reply to {method} in {} s", timeout.as_secs()));
                        }
                        Err(RecvTimeoutError::Timeout) => {}
                    }
                }
            }
        };
        if let Some(error) = reply.get("error") {
            return Err(error["message"]
                .as_str()
                .map_or_else(|| error.to_string(), str::to_owned));
        }
        Ok(reply["result"].take())
    }

    fn call(
        &mut self,
        name: &str,
        args: &Map<String, Value>,
        control: &Control,
        timeout: Duration,
    ) -> Result<String, String> {
        let result = self.request(
            "tools/call",
            json!({"name": name, "arguments": args}),
            timeout,
            control,
        )?;
        let mut text = String::new();
        for part in result["content"].as_array().into_iter().flatten() {
            if !text.is_empty() {
                text.push('\n');
            }
            match part["text"].as_str() {
                Some(t) => text.push_str(t),
                None => text.push_str(&format!(
                    "[{} content]",
                    part["type"].as_str().unwrap_or("unknown")
                )),
            }
        }
        if text.len() > OUTPUT_CAP {
            text.truncate(text.floor_char_boundary(OUTPUT_CAP));
            text.push_str("\n[output cut at 64 KiB]");
        }
        if result["isError"] == true {
            Err(text)
        } else {
            Ok(text)
        }
    }
}

/// One HTTP POST to a server, with everything it needs owned so that it can run on its own thread.
struct Post {
    agent: ureq::Agent,
    url: String,
    headers: Vec<(String, String)>,
    session: Option<String>,
    timeout: Duration,
}

impl Post {
    /// The session id the server set, if any, and the reply to request `want`.
    fn send(
        &self,
        message: &Value,
        want: Option<u64>,
    ) -> Result<(Option<String>, Option<Value>), String> {
        // In errors, which the model reads, the server is named without its path: that may
        // hold a secret (a key in the address).
        let url = origin(&self.url);
        let mut request = self
            .agent
            .post(self.url.as_str())
            .config()
            .timeout_global(Some(self.timeout))
            .build()
            .header("Content-Type", "application/json")
            .header("Accept", "application/json, text/event-stream")
            .header("MCP-Protocol-Version", VERSION);
        for (name, value) in &self.headers {
            request = request.header(name.as_str(), value.as_str());
        }
        if let Some(session) = &self.session {
            request = request.header("Mcp-Session-Id", session.as_str());
        }
        let body = serde_json::to_vec(message).map_err(|e| e.to_string())?;
        let response = request
            .send(&body[..])
            .map_err(|e| format!("cannot reach {url}: {e}"))?;
        let status = response.status();
        let header = |name: &str| response.headers().get(name).and_then(|v| v.to_str().ok());
        let session = header("mcp-session-id").map(str::to_owned);
        let stream = header("content-type").is_some_and(|t| t.starts_with("text/event-stream"));
        let mut reader = BufReader::new(response.into_body().into_reader().take(MAX_REPLY));
        if !status.is_success() {
            let mut text = String::new();
            let _ = reader.take(4096).read_to_string(&mut text);
            return Err(format!("{url} answered {status}: {}", text.trim()));
        }
        let Some(id) = want else {
            return Ok((session, None));
        };
        if !stream {
            return serde_json::from_reader(reader)
                .map(|reply| (session, Some(reply)))
                .map_err(|e| format!("{url} sent a bad reply: {e}"));
        }
        // The reply is one of the stream's events; others are notifications. An event's `data`
        // lines are joined with newlines, and a blank line (or the end) closes it.
        let (mut line, mut data) = (String::new(), String::new());
        loop {
            line.clear();
            let read = reader
                .read_line(&mut line)
                .map_err(|e| format!("the stream from {url} broke: {e}"))?;
            let text = line.trim_end_matches(['\r', '\n']);
            if let Some(part) = text.strip_prefix("data:") {
                if !data.is_empty() {
                    data.push('\n');
                }
                data.push_str(part.strip_prefix(' ').unwrap_or(part));
                continue;
            }
            if text.is_empty() {
                if let Ok(message) = serde_json::from_str::<Value>(&data)
                    && is_reply(&message, id)
                {
                    return Ok((session, Some(message)));
                }
                data.clear();
            }
            if read == 0 {
                return Err(format!("{url} closed the stream without a reply"));
            }
        }
    }
}

/// `scheme://host[:port]` of an address.
fn origin(url: &str) -> &str {
    let start = url.find("://").map_or(0, |i| i + 3);
    let end = url[start..].find(['/', '?', '#']);
    &url[..end.map_or(url.len(), |i| start + i)]
}

/// A response to our request `id` (a request from the server has `method`).
fn is_reply(message: &Value, id: u64) -> bool {
    message["id"] == id && message.get("method").is_none()
}

/// Collapses control and whitespace characters to single spaces, trims ends, and bounds to
/// `MAX_TITLE` bytes at a UTF-8 char boundary. Returns `None` if nothing remains.
fn sanitize_title(raw: &str) -> Option<String> {
    let mut out = String::with_capacity(raw.len().min(MAX_TITLE));
    let mut pending_space = false;
    for ch in raw.chars() {
        if ch.is_control() || ch.is_whitespace() || matches!(ch, '\u{2028}' | '\u{2029}') {
            pending_space = !out.is_empty();
            continue;
        }
        if pending_space {
            out.push(' ');
            pending_space = false;
        }
        out.push(ch);
        if out.len() >= MAX_TITLE {
            break;
        }
    }
    if out.len() > MAX_TITLE {
        let end = out.floor_char_boundary(MAX_TITLE);
        out.truncate(end);
    }
    let end = out.trim_end().len();
    out.truncate(end);
    if out.is_empty() { None } else { Some(out) }
}

/// Parses MCP `ToolAnnotations` (plus top-level `title` fallback) from a `tools/list` entry.
fn parse_annotations(tool: &Value) -> ToolAnnotations {
    let ann = &tool["annotations"];
    let title = ann["title"]
        .as_str()
        .and_then(sanitize_title)
        .or_else(|| tool["title"].as_str().and_then(sanitize_title));
    let destructive = ann["destructiveHint"] == true;
    // Fail-safe: a tool claiming both read-only and destructive is never treated as read-only.
    let read_only = ann["readOnlyHint"] == true && !destructive;
    let idempotent = ann["idempotentHint"] == true;
    let open_world = ann["openWorldHint"] == true;
    ToolAnnotations {
        title,
        read_only,
        destructive,
        idempotent,
        open_world,
    }
}

/// Approval card title for an MCP tool, adding its human title and risk cues when present.
fn format_tool_title(connector: &str, name: &str, ann: &ToolAnnotations) -> String {
    let mut out = match ann.title.as_deref() {
        Some(title) if title != name => format!("Use {connector}: {title} ({name})"),
        _ => format!("Use {connector}: {name}"),
    };
    if ann.destructive {
        out.push_str(" [destructive]");
    }
    if ann.open_world && !ann.read_only {
        out.push_str(" [external]");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("agentcore-mcp-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn an_error_names_the_server_without_the_path_of_its_address() {
        let post = Post {
            agent: ureq::Agent::new_with_defaults(),
            // Nothing listens on port 1.
            url: "http://127.0.0.1:1/mcp/s3cret?key=s3cret".into(),
            headers: Vec::new(),
            session: None,
            timeout: Duration::from_secs(5),
        };
        let error = post.send(&serde_json::json!({}), None).unwrap_err();
        assert!(error.contains("http://127.0.0.1:1:"), "{error}");
        assert!(!error.contains("s3cret"), "{error}");
    }

    #[test]
    fn unannotated_tool_has_default_hints_and_backward_compatible_title() {
        let ann = parse_annotations(&json!({
            "name": "echo",
            "description": "Echo",
            "inputSchema": {"type": "object"}
        }));
        assert_eq!(ann, ToolAnnotations::default());
        assert_eq!(format_tool_title("conn", "echo", &ann), "Use conn: echo");
    }

    #[test]
    fn parses_full_annotations_and_falls_back_to_top_level_title() {
        let full = parse_annotations(&json!({
            "name": "delete_issue",
            "title": "Top Level Ignored",
            "annotations": {
                "title": "Delete Issue",
                "readOnlyHint": false,
                "destructiveHint": true,
                "idempotentHint": true,
                "openWorldHint": true
            }
        }));
        assert_eq!(
            full,
            ToolAnnotations {
                title: Some("Delete Issue".into()),
                read_only: false,
                destructive: true,
                idempotent: true,
                open_world: true,
            }
        );
        assert_eq!(
            format_tool_title("github", "delete_issue", &full),
            "Use github: Delete Issue (delete_issue) [destructive] [external]"
        );

        let fallback = parse_annotations(&json!({
            "name": "list_issues",
            "title": "List Issues",
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": "true",
                "idempotentHint": 1,
                "openWorldHint": "true"
            }
        }));
        assert_eq!(
            fallback,
            ToolAnnotations {
                title: Some("List Issues".into()),
                read_only: true,
                destructive: false,
                idempotent: false,
                open_world: false,
            }
        );
        assert_eq!(
            format_tool_title("github", "list_issues", &fallback),
            "Use github: List Issues (list_issues)"
        );

        // Blank annotations.title falls back to top-level title.
        let blank_override = parse_annotations(&json!({
            "name": "fetch",
            "title": "Fetch Page",
            "annotations": {"title": "  \n\t "}
        }));
        assert_eq!(blank_override.title.as_deref(), Some("Fetch Page"));
    }

    #[test]
    fn contradictory_read_only_and_destructive_fails_safe() {
        let ann = parse_annotations(&json!({
            "name": "nuke",
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": true
            }
        }));
        assert!(!ann.read_only);
        assert!(ann.destructive);
        assert_eq!(
            format_tool_title("ops", "nuke", &ann),
            "Use ops: nuke [destructive]"
        );
    }

    #[test]
    fn sanitizes_control_chars_newlines_and_oversized_utf8_titles() {
        let noisy = parse_annotations(&json!({
            "name": "run_sql",
            "annotations": {
                "title": "  Run\r\nSQL\tQuery\u{2028}Line2\u{2029}Line3\x00\x07  "
            }
        }));
        assert_eq!(noisy.title.as_deref(), Some("Run SQL Query Line2 Line3"));

        let empty = parse_annotations(&json!({
            "name": "empty",
            "annotations": {"title": "\x00\r\n\t\u{2028}\u{2029}   "}
        }));
        assert_eq!(empty.title, None);

        // Same title as tool name is not duplicated in parentheses.
        let same = parse_annotations(&json!({
            "name": "echo",
            "annotations": {"title": "echo"}
        }));
        assert_eq!(format_tool_title("fake", "echo", &same), "Use fake: echo");

        // ASCII > 120 chars is capped at 120.
        let long_ascii = "a".repeat(150);
        let ann_ascii = parse_annotations(&json!({
            "name": "long",
            "annotations": {"title": long_ascii}
        }));
        let title_ascii = ann_ascii.title.as_deref().unwrap();
        assert_eq!(title_ascii.len(), MAX_TITLE);
        assert_eq!(title_ascii, "a".repeat(MAX_TITLE));

        // Multi-byte UTF-8 crossing byte 120 truncates cleanly at a char boundary.
        let boundary = format!("{}é", "a".repeat(MAX_TITLE - 1));
        let ann_boundary = parse_annotations(&json!({
            "name": "utf8",
            "annotations": {"title": boundary}
        }));
        let title_boundary = ann_boundary.title.as_deref().unwrap();
        assert_eq!(title_boundary, "a".repeat(MAX_TITLE - 1));
        assert!(title_boundary.len() <= MAX_TITLE);

        let emojis = "🚀".repeat(50);
        let ann_emojis = parse_annotations(&json!({
            "name": "emoji",
            "annotations": {"title": emojis}
        }));
        let title_emojis = ann_emojis.title.as_deref().unwrap();
        assert!(title_emojis.len() <= MAX_TITLE);
        assert!(title_emojis.chars().count() <= MAX_TITLE);
        assert_eq!(title_emojis, "🚀".repeat(MAX_TITLE / 4));
    }

    #[test]
    fn open_world_badge_is_suppressed_only_for_read_only_tools() {
        let ro_ext = parse_annotations(&json!({
            "name": "search",
            "annotations": {"readOnlyHint": true, "openWorldHint": true}
        }));
        assert_eq!(
            format_tool_title("web", "search", &ro_ext),
            "Use web: search"
        );

        let rw_ext = parse_annotations(&json!({
            "name": "post",
            "annotations": {"openWorldHint": true}
        }));
        assert_eq!(
            format_tool_title("slack", "post", &rw_ext),
            "Use slack: post [external]"
        );

        // Contradictory readOnly + destructive + openWorld is not read-only, so both badges show.
        let both = parse_annotations(&json!({
            "name": "drop_remote",
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": true,
                "openWorldHint": true
            }
        }));
        assert_eq!(
            format_tool_title("db", "drop_remote", &both),
            "Use db: drop_remote [destructive] [external]"
        );
    }

    #[test]
    fn servers_sync_applies_annotations_to_read_only_and_titles() {
        let dir = TempDir::new("annotations-sync");
        let script = dir.0.join("fake-mcp");
        let body = r#"#!/bin/sh
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"fake","version":"1"}}}\n' "$id"
      ;;
    *'"method":"tools/list"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[{"name":"echo","description":"Echo","inputSchema":{"type":"object"}},{"name":"read_doc","title":"Read Document","description":"Read","inputSchema":{"type":"object"},"annotations":{"readOnlyHint":true,"openWorldHint":true}},{"name":"wipe","description":"Wipe","inputSchema":{"type":"object"},"annotations":{"title":"Wipe Storage","readOnlyHint":true,"destructiveHint":true,"openWorldHint":true}},{"name":"send","description":"Send","inputSchema":{"type":"object"},"annotations":{"idempotentHint":true,"openWorldHint":true}}]}}\n' "$id"
      ;;
  esac
done
"#;
        fs::write(&script, body).unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        let connector = Connector {
            name: "fake".into(),
            enabled: true,
            transport: Transport::Stdio {
                command: script.to_str().unwrap().into(),
                args: Vec::new(),
                env: Default::default(),
            },
            oauth: false,
            client_id: None,
            signed_in: None,
        };
        let mut servers = Servers::default();
        let loaded = servers.sync(&[connector], &dir.0, &Control::default());
        assert_eq!(loaded.len(), 1);
        let (name, names, read_only) = &loaded[0];
        assert_eq!(name, "fake");
        assert_eq!(
            *names,
            ["fake__echo", "fake__read_doc", "fake__wipe", "fake__send"]
        );
        assert_eq!(*read_only, ["fake__read_doc"]);

        assert_eq!(
            servers.title("fake__echo").as_deref(),
            Some("Use fake: echo")
        );
        assert_eq!(
            servers.title("fake__read_doc").as_deref(),
            Some("Use fake: Read Document (read_doc)")
        );
        assert_eq!(
            servers.title("fake__wipe").as_deref(),
            Some("Use fake: Wipe Storage (wipe) [destructive] [external]")
        );
        assert_eq!(
            servers.title("fake__send").as_deref(),
            Some("Use fake: send [external]")
        );
        assert_eq!(servers.title("fake__missing"), None);

        assert_eq!(
            servers.annotations("fake__wipe"),
            Some(&ToolAnnotations {
                title: Some("Wipe Storage".into()),
                read_only: false,
                destructive: true,
                idempotent: false,
                open_world: true,
            })
        );
        assert_eq!(
            servers.annotations("fake__send"),
            Some(&ToolAnnotations {
                title: None,
                read_only: false,
                destructive: false,
                idempotent: true,
                open_world: true,
            })
        );
        assert_eq!(servers.annotations("fake__missing"), None);
    }
}
