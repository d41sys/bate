//! MCP connectors: the bot's servers, their tools, and calls to them.
//! JSON-RPC 2.0, over a child's stdin/stdout (one message per line) or over HTTP.

use crate::tools::{Control, ImageData, OUTPUT_CAP, kill_group};
use proto::connectors::{Connector, Transport};
use serde_json::{Map, Value, json};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

const VERSION: &str = "2025-11-25";
const SUPPORTED_VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
/// Longest wait for `initialize` and `tools/list`.
const SETUP: Duration = Duration::from_secs(30);
/// Longest wait for one tool call.
const CALL: Duration = Duration::from_secs(120);
/// Longest wait for best-effort HTTP `DELETE` session cleanup on drop.
const CLOSE: Duration = Duration::from_secs(1);
/// Largest HTTP reply read.
const MAX_REPLY: u64 = 64 << 20;
/// How often a wait for a server looks for `abort`.
const POLL: Duration = Duration::from_millis(100);
const ABORTED: &str = "Aborted by the user";
/// Most of a tool's description the model gets; the rest is cut.
const MAX_DESCRIPTION: usize = 1 << 10;
/// Largest input schema of a tool that is offered to the model.
const MAX_SCHEMA: usize = 16 << 10;
/// Most tools of one connector offered to the model: every one is sent with every model call.
const MAX_TOOLS: usize = 128;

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
    /// The server marks it read-only (`annotations.readOnlyHint`): its claim, not checked.
    read_only: bool,
    /// The server marks it destructive (`annotations.destructiveHint`): triggers Tier-3 hard-stop.
    destructive: bool,
    /// One-line summary for deferred schema catalogs.
    summary: String,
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
        /// Negotiated `MCP-Protocol-Version`, sent on every HTTP request after `initialize`.
        protocol_version: String,
    },
}

impl Drop for Link {
    fn drop(&mut self) {
        match self {
            Link::Stdio { child, .. } => {
                // Its children too. A process id is not given out again while its group has members.
                kill_group(child.id() as i32);
                let _ = child.wait();
            }
            Link::Http {
                agent,
                url,
                headers,
                session: Some(session),
                protocol_version,
            } => {
                let mut request = agent
                    .delete(url.as_str())
                    .config()
                    .timeout_global(Some(CLOSE))
                    .build()
                    .header("MCP-Protocol-Version", protocol_version.as_str());
                for (name, value) in headers {
                    request = request.header(name.as_str(), value.as_str());
                }
                request = request.header("Mcp-Session-Id", session.as_str());
                let _ = request.call();
            }
            Link::Http { session: None, .. } => {}
        }
    }
}

#[derive(Debug)]
enum SendError {
    /// The server answered HTTP 404 to a request carrying an active `Mcp-Session-Id`.
    SessionExpired(String),
    Other(String),
}

impl SendError {
    fn into_message(self) -> String {
        match self {
            Self::SessionExpired(message) | Self::Other(message) => message,
        }
    }
}

/// `(connector_name, tool_names, read_only_tools, destructive_tools)` reported after sync.
pub type SyncedConnector = (String, Vec<String>, Vec<String>, Vec<String>);

impl Servers {
    /// Makes the running servers match `connectors`: stops those removed, changed or disabled, and
    /// starts the new enabled ones. A connector that fails is reported on stderr (the service log);
    /// the ones that loaded are returned with `(connector, tool_names, read_only, destructive)`.
    pub fn sync(
        &mut self,
        connectors: &[Connector],
        dir: &Path,
        control: &Control,
    ) -> Vec<SyncedConnector> {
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
                    let free = self.title(&tool.exposed).is_none();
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
                    .filter(|t| t.read_only)
                    .map(|t| t.exposed.clone())
                    .collect();
                let destructive = server
                    .tools
                    .iter()
                    .filter(|t| t.destructive)
                    .map(|t| t.exposed.clone())
                    .collect();
                loaded.push((connector.name.clone(), names, read_only, destructive));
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

    /// What the model is offered: every tool but the `blocked` ones (by the model's name),
    /// optionally restricted to a `hydrated` set when deferred schema loading is active.
    pub fn definitions<'a>(
        &'a self,
        blocked: &'a [String],
        hydrated: Option<&'a std::collections::HashSet<String>>,
    ) -> impl Iterator<Item = &'a Value> + 'a {
        self.tools()
            .filter(move |(_, t)| {
                !blocked.contains(&t.exposed) && hydrated.is_none_or(|set| set.contains(&t.exposed))
            })
            .map(|(_, t)| &t.definition)
    }

    /// Number of non-blocked MCP tools currently available across all loaded servers.
    pub fn tool_count(&self, blocked: &[String]) -> usize {
        self.tools()
            .filter(|(_, t)| !blocked.contains(&t.exposed))
            .count()
    }

    /// One-line summaries of all non-blocked MCP tools `(exposed_name, summary)` for deferred
    /// schema loading so installing 30+ plugins causes zero prompt bloat.
    pub fn catalog(&self, blocked: &[String]) -> Vec<(String, String)> {
        self.tools()
            .filter(|(_, t)| !blocked.contains(&t.exposed))
            .map(|(_, t)| (t.exposed.clone(), t.summary.clone()))
            .collect()
    }

    /// Returns the full JSON tool definition for `tool` if it exists and is not blocked.
    pub fn definition_of(&self, tool: &str, blocked: &[String]) -> Option<&Value> {
        if blocked.iter().any(|b| b == tool) {
            return None;
        }
        self.tools()
            .find(|(_, t)| t.exposed == tool)
            .map(|(_, t)| &t.definition)
    }

    /// The approval question for `tool`, if it is one of ours.
    pub fn title(&self, tool: &str) -> Option<String> {
        let (connector, tool) = self.tools().find(|(_, t)| t.exposed == tool)?;
        Some(format!("Use {}: {}", connector.name, tool.name))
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
                    // A redirect would carry the session id and the connector's headers elsewhere.
                    .max_redirects(0)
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
                    protocol_version: VERSION.to_owned(),
                }
            }
        };
        let mut server = Server {
            link,
            next_id: 0,
            tools: Vec::new(),
        };
        server.initialize(control)?;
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
                let summary_raw = description
                    .lines()
                    .find(|l| !l.trim().is_empty())
                    .unwrap_or("")
                    .trim();
                let summary = summary_raw[..summary_raw.floor_char_boundary(120)].to_owned();
                server.tools.push(Tool {
                    name: name.to_owned(),
                    read_only: tool["annotations"]["readOnlyHint"] == true,
                    destructive: tool["annotations"]["destructiveHint"] == true,
                    summary,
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

    fn initialize(&mut self, control: &Control) -> Result<(), String> {
        let hello = json!({
            "protocolVersion": VERSION,
            "capabilities": {},
            "clientInfo": {"name": "bate", "version": env!("CARGO_PKG_VERSION")},
        });
        let result = self.request("initialize", hello, SETUP, control)?;
        if let Link::Http {
            protocol_version, ..
        } = &mut self.link
            && let Some(version) = result["protocolVersion"].as_str()
            && SUPPORTED_VERSIONS.contains(&version)
        {
            *protocol_version = version.to_owned();
        }
        self.send(
            &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            None,
            SETUP,
            control,
        )
        .map_err(SendError::into_message)?;
        Ok(())
    }

    /// Sends `message`. With `want`, the reply to that request id comes back over HTTP; over stdio
    /// replies arrive on `messages`.
    fn send(
        &mut self,
        message: &Value,
        want: Option<u64>,
        timeout: Duration,
        control: &Control,
    ) -> Result<Option<Value>, SendError> {
        match &mut self.link {
            Link::Stdio { stdin, .. } => {
                let mut line =
                    serde_json::to_vec(message).map_err(|e| SendError::Other(e.to_string()))?;
                line.push(b'\n');
                stdin
                    .write_all(&line)
                    .map_err(|e| SendError::Other(format!("the server stopped: {e}")))?;
                Ok(None)
            }
            Link::Http {
                agent,
                url,
                headers,
                session,
                protocol_version,
            } => {
                // On its own thread, so `abort` does not wait for the server. A request given up
                // on ends by itself at `timeout`.
                let (tx, result) = mpsc::channel();
                let post = Post {
                    agent: agent.clone(),
                    url: url.clone(),
                    headers: headers.clone(),
                    session: session.clone(),
                    protocol_version: protocol_version.clone(),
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
                            return Err(SendError::Other(ABORTED.into()));
                        }
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => {
                            return Err(SendError::Other(format!(
                                "the request to {} was lost",
                                origin(url)
                            )));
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
        let mut reinitialized = false;
        loop {
            self.next_id += 1;
            let id = self.next_id;
            let message = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
            let reply = match self.send(&message, Some(id), timeout, control) {
                Ok(reply) => reply,
                Err(SendError::SessionExpired(_)) if !reinitialized && method != "initialize" => {
                    reinitialized = true;
                    if let Link::Http {
                        session,
                        protocol_version,
                        ..
                    } = &mut self.link
                    {
                        *session = None;
                        *protocol_version = VERSION.to_owned();
                    }
                    self.initialize(control)?;
                    continue;
                }
                Err(err) => return Err(err.into_message()),
            };
            let mut reply = match reply {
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
                                return Err(format!(
                                    "no reply to {method} in {} s",
                                    timeout.as_secs()
                                ));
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
            return Ok(reply["result"].take());
        }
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
        /// Largest base64-encoded image accepted from an MCP tool result (~5 MiB decoded).
        const MAX_IMAGE_B64: usize = 7 << 20;
        let mut text = String::new();
        for part in result["content"].as_array().into_iter().flatten() {
            if !text.is_empty() {
                text.push('\n');
            }
            match part["type"].as_str() {
                Some("image") => {
                    let mime_static = match part["mimeType"].as_str().unwrap_or("") {
                        "image/png" => Some("image/png"),
                        "image/jpeg" => Some("image/jpeg"),
                        "image/webp" => Some("image/webp"),
                        "image/gif" => Some("image/gif"),
                        _ => None,
                    };
                    let data = part["data"].as_str().unwrap_or("");
                    if let Some(mime) = mime_static
                        && !data.is_empty()
                        && data.len() <= MAX_IMAGE_B64
                    {
                        *control.image.lock().unwrap_or_else(|e| e.into_inner()) =
                            Some(ImageData {
                                mime,
                                data: data.to_owned(),
                            });
                        text.push_str(&format!("[image attached: {mime}]"));
                    } else {
                        text.push_str("[image content omitted: unsupported type or exceeds 5 MiB]");
                    }
                }
                _ => match part["text"].as_str() {
                    Some(t) => text.push_str(t),
                    None => text.push_str(&format!(
                        "[{} content]",
                        part["type"].as_str().unwrap_or("unknown")
                    )),
                },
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
    protocol_version: String,
    timeout: Duration,
}

impl Post {
    /// The session id the server set, if any, and the reply to request `want`.
    fn send(
        &self,
        message: &Value,
        want: Option<u64>,
    ) -> Result<(Option<String>, Option<Value>), SendError> {
        // In errors, which the model reads, the server is named without its path: that may
        // hold a secret (a key in the address).
        let url = origin(&self.url);
        let deadline = Instant::now() + self.timeout;
        let mut request = self
            .agent
            .post(self.url.as_str())
            .config()
            .timeout_global(Some(self.timeout))
            .build()
            .header("Content-Type", "application/json")
            .header("Accept", "application/json, text/event-stream")
            .header("MCP-Protocol-Version", self.protocol_version.as_str());
        for (name, value) in &self.headers {
            request = request.header(name.as_str(), value.as_str());
        }
        if let Some(session) = &self.session {
            request = request.header("Mcp-Session-Id", session.as_str());
        }
        let body = serde_json::to_vec(message).map_err(|e| SendError::Other(e.to_string()))?;
        let response = request
            .send(&body[..])
            .map_err(|e| SendError::Other(format!("cannot reach {url}: {e}")))?;
        let status = response.status();
        let header = |name: &str| response.headers().get(name).and_then(|v| v.to_str().ok());
        let session = header("mcp-session-id").map(str::to_owned);
        let stream = is_event_stream(header("content-type"));
        let mut reader = BufReader::new(response.into_body().into_reader().take(MAX_REPLY));
        if !status.is_success() {
            let mut text = String::new();
            let _ = reader.take(4096).read_to_string(&mut text);
            let message = format!("{url} answered {status}: {}", text.trim());
            if status.as_u16() == 404 && self.session.is_some() {
                return Err(SendError::SessionExpired(message));
            }
            return Err(SendError::Other(message));
        }
        let Some(id) = want else {
            return Ok((session, None));
        };
        if !stream {
            return serde_json::from_reader(reader)
                .map(|reply| (session, Some(reply)))
                .map_err(|e| SendError::Other(format!("{url} sent a bad reply: {e}")));
        }
        let (reply, last_event_id) = read_sse_reply(&mut reader, url, id, true)?;
        if let Some(message) = reply {
            return Ok((session, Some(message)));
        }
        if let Some(event_id) = last_event_id {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if !remaining.is_zero()
                && let Some(message) = self.resume_sse(
                    url,
                    id,
                    &event_id,
                    session.as_deref().or(self.session.as_deref()),
                    remaining,
                )?
            {
                return Ok((session, Some(message)));
            }
        }
        Err(SendError::Other(format!(
            "{url} closed the stream without a reply"
        )))
    }

    /// One bounded SSE resumption attempt via `GET` with `Last-Event-ID`.
    fn resume_sse(
        &self,
        url: &str,
        want: u64,
        last_event_id: &str,
        session: Option<&str>,
        timeout: Duration,
    ) -> Result<Option<Value>, SendError> {
        let mut request = self
            .agent
            .get(self.url.as_str())
            .config()
            .timeout_global(Some(timeout))
            .build()
            .header("Accept", "text/event-stream")
            .header("Last-Event-ID", last_event_id)
            .header("MCP-Protocol-Version", self.protocol_version.as_str());
        for (name, value) in &self.headers {
            request = request.header(name.as_str(), value.as_str());
        }
        if let Some(session) = session {
            request = request.header("Mcp-Session-Id", session);
        }
        let response = request
            .call()
            .map_err(|e| SendError::Other(format!("cannot resume stream from {url}: {e}")))?;
        let status = response.status();
        let stream = is_event_stream(
            response
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok()),
        );
        let mut reader = BufReader::new(response.into_body().into_reader().take(MAX_REPLY));
        if !status.is_success() {
            let mut text = String::new();
            let _ = reader.take(4096).read_to_string(&mut text);
            return Err(SendError::Other(format!(
                "{url} answered {status}: {}",
                text.trim()
            )));
        }
        if !stream {
            return Err(SendError::Other(format!(
                "{url} did not return an event stream on resume"
            )));
        }
        let (reply, _) = read_sse_reply(&mut reader, url, want, false)?;
        Ok(reply)
    }
}

fn is_event_stream(content_type: Option<&str>) -> bool {
    content_type
        .and_then(|t| t.split(';').next())
        .is_some_and(|media| media.trim().eq_ignore_ascii_case("text/event-stream"))
}

/// Reads an SSE stream until the reply to `want` arrives or the stream ends, returning the reply
/// (if received) and the last non-empty `id:` field seen.
fn read_sse_reply<R: BufRead>(
    reader: &mut R,
    url: &str,
    want: u64,
    allow_eof_error: bool,
) -> Result<(Option<Value>, Option<String>), SendError> {
    // The reply is one of the stream's events; others are notifications. An event's `data`
    // lines are joined with newlines, and a blank line (or the end) closes it.
    let (mut line, mut data) = (String::new(), String::new());
    let mut last_event_id = None;
    loop {
        line.clear();
        let read = match reader.read_line(&mut line) {
            Ok(n) => n,
            Err(e)
                if allow_eof_error
                    && last_event_id.is_some()
                    && matches!(
                        e.kind(),
                        io::ErrorKind::UnexpectedEof
                            | io::ErrorKind::ConnectionReset
                            | io::ErrorKind::BrokenPipe
                    ) =>
            {
                return Ok((None, last_event_id));
            }
            Err(e) => {
                return Err(SendError::Other(format!(
                    "the stream from {url} broke: {e}"
                )));
            }
        };
        let text = line.trim_end_matches(['\r', '\n']);
        if let Some(part) = text.strip_prefix("id:") {
            let value = part.strip_prefix(' ').unwrap_or(part);
            if !value.contains('\0') {
                last_event_id = if value.is_empty() {
                    None
                } else {
                    Some(value.to_owned())
                };
            }
            continue;
        }
        if let Some(part) = text.strip_prefix("data:") {
            if !data.is_empty() {
                data.push('\n');
            }
            data.push_str(part.strip_prefix(' ').unwrap_or(part));
            continue;
        }
        if text.is_empty() {
            if let Ok(message) = serde_json::from_str::<Value>(&data)
                && is_reply(&message, want)
            {
                return Ok((Some(message), last_event_id));
            }
            data.clear();
        }
        if read == 0 {
            return Ok((None, last_event_id));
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{TcpListener, TcpStream};
    use std::thread;

    struct TestReq {
        method: String,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    }

    impl TestReq {
        fn header(&self, name: &str) -> Option<&str> {
            self.headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .map(|(_, v)| v.as_str())
        }

        fn json(&self) -> Value {
            serde_json::from_slice(&self.body).unwrap()
        }
    }

    fn read_http_req(stream: &TcpStream) -> TestReq {
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let mut reader = BufReader::new(stream);
        let mut first = String::new();
        reader.read_line(&mut first).unwrap();
        let method = first.split_whitespace().next().unwrap().to_owned();
        let mut headers = Vec::new();
        let mut length = 0usize;
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            if line.trim_end().is_empty() {
                break;
            }
            if let Some((k, v)) = line.split_once(':') {
                let name = k.trim().to_ascii_lowercase();
                let value = v.trim().to_owned();
                if name == "content-length" {
                    length = value.parse().unwrap();
                }
                headers.push((name, value));
            }
        }
        let mut body = vec![0u8; length];
        if length > 0 {
            reader.read_exact(&mut body).unwrap();
        }
        TestReq {
            method,
            headers,
            body,
        }
    }

    fn http_response(status: &str, content_type: &str, extra: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 {status}\r\ncontent-type: {content_type}\r\n{extra}content-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    fn spawn_scripted_server(
        count: usize,
        mut handler: impl FnMut(usize, TestReq) -> String + Send + 'static,
    ) -> (String, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/mcp", listener.local_addr().unwrap());
        let handle = thread::spawn(move || {
            for index in 0..count {
                let (mut stream, _) = listener.accept().unwrap();
                let req = read_http_req(&stream);
                let resp = handler(index, req);
                stream.write_all(resp.as_bytes()).unwrap();
            }
        });
        (url, handle)
    }

    fn http_connector(url: String) -> Connector {
        Connector {
            name: "test".into(),
            enabled: true,
            transport: Transport::Http {
                url,
                headers: [("Authorization".into(), "Bearer tok".into())].into(),
            },
            oauth: false,
            client_id: None,
            signed_in: None,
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
            protocol_version: VERSION.to_owned(),
            timeout: Duration::from_secs(5),
        };
        let error = post
            .send(&serde_json::json!({}), None)
            .unwrap_err()
            .into_message();
        assert!(error.contains("http://127.0.0.1:1:"), "{error}");
        assert!(!error.contains("s3cret"), "{error}");
    }

    #[test]
    fn negotiates_2025_11_25_and_sends_delete_on_drop() {
        let (url, handle) = spawn_scripted_server(5, |step, req| match step {
            0 => {
                assert_eq!(req.method, "POST");
                assert_eq!(req.header("authorization"), Some("Bearer tok"));
                let body = req.json();
                assert_eq!(body["method"], "initialize");
                assert_eq!(body["params"]["protocolVersion"], "2025-11-25");
                let reply = json!({
                    "jsonrpc": "2.0",
                    "id": body["id"],
                    "result": {
                        "protocolVersion": "2025-11-25",
                        "capabilities": {"tools": {}},
                        "serverInfo": {"name": "mock", "version": "1"}
                    }
                })
                .to_string();
                http_response(
                    "200 OK",
                    "application/json",
                    "Mcp-Session-Id: sess-abc\r\n",
                    &reply,
                )
            }
            1 => {
                assert_eq!(req.method, "POST");
                assert_eq!(req.header("mcp-protocol-version"), Some("2025-11-25"));
                assert_eq!(req.header("mcp-session-id"), Some("sess-abc"));
                assert_eq!(req.json()["method"], "notifications/initialized");
                http_response("202 Accepted", "application/json", "", "")
            }
            2 => {
                assert_eq!(req.method, "POST");
                assert_eq!(req.header("mcp-protocol-version"), Some("2025-11-25"));
                assert_eq!(req.header("mcp-session-id"), Some("sess-abc"));
                let body = req.json();
                assert_eq!(body["method"], "tools/list");
                let reply = json!({
                    "jsonrpc": "2.0",
                    "id": body["id"],
                    "result": {"tools": [{"name": "ping", "inputSchema": {"type": "object"}}]}
                })
                .to_string();
                http_response("200 OK", "application/json", "", &reply)
            }
            3 => {
                assert_eq!(req.method, "POST");
                assert_eq!(req.header("mcp-protocol-version"), Some("2025-11-25"));
                assert_eq!(req.header("mcp-session-id"), Some("sess-abc"));
                let body = req.json();
                assert_eq!(body["method"], "tools/call");
                let reply = json!({
                    "jsonrpc": "2.0",
                    "id": body["id"],
                    "result": {"content": [{"type": "text", "text": "pong"}]}
                })
                .to_string();
                http_response("200 OK", "application/json", "", &reply)
            }
            4 => {
                assert_eq!(req.method, "DELETE");
                assert_eq!(req.header("mcp-session-id"), Some("sess-abc"));
                assert_eq!(req.header("mcp-protocol-version"), Some("2025-11-25"));
                assert_eq!(req.header("authorization"), Some("Bearer tok"));
                "HTTP/1.1 204 No Content\r\nconnection: close\r\n\r\n".to_owned()
            }
            other => panic!("unexpected request {other}"),
        });

        let control = Control::default();
        let mut server = Server::connect(&http_connector(url), Path::new("."), &control).unwrap();
        let out = server.call("ping", &Map::new(), &control, SETUP).unwrap();
        assert_eq!(out, "pong");
        drop(server);
        handle.join().unwrap();
    }

    #[test]
    fn falls_back_to_server_negotiated_2025_06_18_protocol_version() {
        let (url, handle) = spawn_scripted_server(4, |step, req| match step {
            0 => {
                let body = req.json();
                assert_eq!(body["params"]["protocolVersion"], "2025-11-25");
                let reply = json!({
                    "jsonrpc": "2.0",
                    "id": body["id"],
                    "result": {
                        "protocolVersion": "2025-06-18",
                        "capabilities": {"tools": {}},
                        "serverInfo": {"name": "older", "version": "1"}
                    }
                })
                .to_string();
                http_response("200 OK", "application/json", "", &reply)
            }
            1 => {
                assert_eq!(req.header("mcp-protocol-version"), Some("2025-06-18"));
                http_response("202 Accepted", "application/json", "", "")
            }
            2 => {
                assert_eq!(req.header("mcp-protocol-version"), Some("2025-06-18"));
                let body = req.json();
                let reply = json!({
                    "jsonrpc": "2.0",
                    "id": body["id"],
                    "result": {"tools": [{"name": "echo", "inputSchema": {"type": "object"}}]}
                })
                .to_string();
                http_response("200 OK", "application/json", "", &reply)
            }
            3 => {
                assert_eq!(req.header("mcp-protocol-version"), Some("2025-06-18"));
                let body = req.json();
                let reply = json!({
                    "jsonrpc": "2.0",
                    "id": body["id"],
                    "result": {"content": [{"type": "text", "text": "ok"}]}
                })
                .to_string();
                http_response("200 OK", "application/json", "", &reply)
            }
            other => panic!("unexpected request {other}"),
        });

        let control = Control::default();
        let mut server = Server::connect(&http_connector(url), Path::new("."), &control).unwrap();
        let out = server.call("echo", &Map::new(), &control, SETUP).unwrap();
        assert_eq!(out, "ok");
        drop(server);
        handle.join().unwrap();
    }

    #[test]
    fn resumes_dropped_sse_stream_once_with_last_event_id() {
        let mut call_id = Value::Null;
        let (url, handle) = spawn_scripted_server(6, move |step, req| match step {
            0 => {
                let body = req.json();
                let reply = json!({
                    "jsonrpc": "2.0",
                    "id": body["id"],
                    "result": {
                        "protocolVersion": "2025-11-25",
                        "capabilities": {"tools": {}},
                        "serverInfo": {"name": "sse", "version": "1"}
                    }
                })
                .to_string();
                http_response(
                    "200 OK",
                    "application/json",
                    "Mcp-Session-Id: sess-sse\r\n",
                    &reply,
                )
            }
            1 => http_response("202 Accepted", "application/json", "", ""),
            2 => {
                let body = req.json();
                let reply = json!({
                    "jsonrpc": "2.0",
                    "id": body["id"],
                    "result": {"tools": [{"name": "streamed", "inputSchema": {"type": "object"}}]}
                })
                .to_string();
                http_response("200 OK", "application/json", "", &reply)
            }
            3 => {
                assert_eq!(req.method, "POST");
                let body = req.json();
                call_id = body["id"].clone();
                let sse = "id: evt-42\ndata: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\",\"params\":{\"progress\":1}}\n\n";
                http_response("200 OK", "text/event-stream; charset=utf-8", "", sse)
            }
            4 => {
                assert_eq!(req.method, "GET");
                assert_eq!(req.header("last-event-id"), Some("evt-42"));
                assert_eq!(req.header("accept"), Some("text/event-stream"));
                assert_eq!(req.header("mcp-session-id"), Some("sess-sse"));
                assert_eq!(req.header("mcp-protocol-version"), Some("2025-11-25"));
                assert_eq!(req.header("authorization"), Some("Bearer tok"));
                let reply = json!({
                    "jsonrpc": "2.0",
                    "id": call_id,
                    "result": {"content": [{"type": "text", "text": "resumed ok"}]}
                })
                .to_string();
                let sse = format!("id: evt-43\ndata: {reply}\n\n");
                http_response("200 OK", "text/event-stream", "", &sse)
            }
            5 => {
                assert_eq!(req.method, "DELETE");
                assert_eq!(req.header("mcp-session-id"), Some("sess-sse"));
                "HTTP/1.1 204 No Content\r\nconnection: close\r\n\r\n".to_owned()
            }
            other => panic!("unexpected request {other}"),
        });

        let control = Control::default();
        let mut server = Server::connect(&http_connector(url), Path::new("."), &control).unwrap();
        let out = server
            .call("streamed", &Map::new(), &control, SETUP)
            .unwrap();
        assert_eq!(out, "resumed ok");
        drop(server);
        handle.join().unwrap();
    }

    #[test]
    fn reinitializes_once_and_retries_on_404_with_active_session() {
        let (url, handle) = spawn_scripted_server(12, |step, req| match step {
            0 => {
                let body = req.json();
                assert_eq!(body["method"], "initialize");
                assert_eq!(req.header("mcp-session-id"), None);
                let reply = json!({
                    "jsonrpc": "2.0",
                    "id": body["id"],
                    "result": {
                        "protocolVersion": "2025-11-25",
                        "capabilities": {"tools": {}},
                        "serverInfo": {"name": "reinit", "version": "1"}
                    }
                })
                .to_string();
                http_response(
                    "200 OK",
                    "application/json",
                    "Mcp-Session-Id: sess-1\r\n",
                    &reply,
                )
            }
            1 => {
                assert_eq!(req.header("mcp-session-id"), Some("sess-1"));
                http_response("202 Accepted", "application/json", "", "")
            }
            2 => {
                assert_eq!(req.header("mcp-session-id"), Some("sess-1"));
                let body = req.json();
                let reply = json!({
                    "jsonrpc": "2.0",
                    "id": body["id"],
                    "result": {"tools": [{"name": "work", "inputSchema": {"type": "object"}}]}
                })
                .to_string();
                http_response("200 OK", "application/json", "", &reply)
            }
            3 => {
                assert_eq!(req.header("mcp-session-id"), Some("sess-1"));
                assert_eq!(req.json()["method"], "tools/call");
                http_response("404 Not Found", "text/plain", "", "session expired")
            }
            4 => {
                let body = req.json();
                assert_eq!(body["method"], "initialize");
                assert_eq!(req.header("mcp-session-id"), None);
                let reply = json!({
                    "jsonrpc": "2.0",
                    "id": body["id"],
                    "result": {
                        "protocolVersion": "2025-11-25",
                        "capabilities": {"tools": {}},
                        "serverInfo": {"name": "reinit", "version": "1"}
                    }
                })
                .to_string();
                http_response(
                    "200 OK",
                    "application/json",
                    "Mcp-Session-Id: sess-2\r\n",
                    &reply,
                )
            }
            5 => {
                assert_eq!(req.json()["method"], "notifications/initialized");
                assert_eq!(req.header("mcp-session-id"), Some("sess-2"));
                http_response("202 Accepted", "application/json", "", "")
            }
            6 => {
                let body = req.json();
                assert_eq!(body["method"], "tools/call");
                assert_eq!(req.header("mcp-session-id"), Some("sess-2"));
                let reply = json!({
                    "jsonrpc": "2.0",
                    "id": body["id"],
                    "result": {"content": [{"type": "text", "text": "recovered"}]}
                })
                .to_string();
                http_response("200 OK", "application/json", "", &reply)
            }
            7 => {
                assert_eq!(req.header("mcp-session-id"), Some("sess-2"));
                assert_eq!(req.json()["method"], "tools/call");
                http_response("404 Not Found", "text/plain", "", "expired again")
            }
            8 => {
                let body = req.json();
                assert_eq!(body["method"], "initialize");
                assert_eq!(req.header("mcp-session-id"), None);
                let reply = json!({
                    "jsonrpc": "2.0",
                    "id": body["id"],
                    "result": {
                        "protocolVersion": "2025-11-25",
                        "capabilities": {"tools": {}},
                        "serverInfo": {"name": "reinit", "version": "1"}
                    }
                })
                .to_string();
                http_response(
                    "200 OK",
                    "application/json",
                    "Mcp-Session-Id: sess-3\r\n",
                    &reply,
                )
            }
            9 => {
                assert_eq!(req.json()["method"], "notifications/initialized");
                assert_eq!(req.header("mcp-session-id"), Some("sess-3"));
                http_response("202 Accepted", "application/json", "", "")
            }
            10 => {
                assert_eq!(req.json()["method"], "tools/call");
                assert_eq!(req.header("mcp-session-id"), Some("sess-3"));
                http_response("404 Not Found", "text/plain", "", "still gone")
            }
            11 => {
                assert_eq!(req.method, "DELETE");
                assert_eq!(req.header("mcp-session-id"), Some("sess-3"));
                "HTTP/1.1 204 No Content\r\nconnection: close\r\n\r\n".to_owned()
            }
            other => panic!("unexpected request {other}"),
        });

        let control = Control::default();
        let mut server = Server::connect(&http_connector(url), Path::new("."), &control).unwrap();
        let out = server.call("work", &Map::new(), &control, SETUP).unwrap();
        assert_eq!(out, "recovered");
        // Second 404 in the same request fails instead of retrying indefinitely.
        let err = server
            .call("work", &Map::new(), &control, SETUP)
            .unwrap_err();
        assert!(err.contains("404"), "{err}");
        drop(server);
        handle.join().unwrap();
    }
}
