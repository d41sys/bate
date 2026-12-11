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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ToolKind {
    Remote,
    ListResources,
    ReadResource,
    ListPrompts,
    GetPrompt,
}

struct Tool {
    /// The server's name for it.
    name: String,
    /// The model's name for it: `<connector>__<name>`.
    exposed: String,
    /// The server marks it read-only (`annotations.readOnlyHint`): its claim, not checked.
    read_only: bool,
    kind: ToolKind,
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
            if let Some((name, kind)) = server
                .tools
                .iter()
                .find(|t| t.exposed == tool)
                .map(|t| (t.name.clone(), t.kind))
            {
                return server.call(&name, kind, args, control, timeout);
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
        let init = server.request("initialize", hello, SETUP, control)?;
        server.send(
            &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            None,
            SETUP,
            control,
        )?;
        let has_resources = has_capability(&init, "resources");
        let has_prompts = has_capability(&init, "prompts");
        let advertises_tools = has_capability(&init, "tools");
        let mut cursor = None;
        // At most 50 pages: a server that always names a next page must not hold the turn.
        'pages: for _ in 0..50 {
            let params = match &cursor {
                Some(cursor) => json!({"cursor": cursor}),
                None => json!({}),
            };
            let page = match server.request("tools/list", params, SETUP, control) {
                Ok(page) => page,
                Err(e)
                    if e != ABORTED
                        && cursor.is_none()
                        && !advertises_tools
                        && (has_resources || has_prompts) =>
                {
                    break 'pages;
                }
                Err(e) => return Err(e),
            };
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
                    kind: ToolKind::Remote,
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
        if has_resources {
            server.register_meta_tool(
                &connector.name,
                "mcp_list_resources",
                ToolKind::ListResources,
                "List MCP resources and resource URI templates exposed by this connector.",
                json!({"type": "object", "properties": {}, "additionalProperties": false}),
            );
            server.register_meta_tool(
                &connector.name,
                "mcp_read_resource",
                ToolKind::ReadResource,
                "Read an MCP resource from this connector by its URI.",
                json!({
                    "type": "object",
                    "properties": {
                        "uri": {
                            "type": "string",
                            "description": "URI of the resource to read."
                        }
                    },
                    "required": ["uri"]
                }),
            );
        }
        if has_prompts {
            server.register_meta_tool(
                &connector.name,
                "mcp_list_prompts",
                ToolKind::ListPrompts,
                "List MCP prompts exposed by this connector, with their descriptions and arguments.",
                json!({"type": "object", "properties": {}, "additionalProperties": false}),
            );
            server.register_meta_tool(
                &connector.name,
                "mcp_get_prompt",
                ToolKind::GetPrompt,
                "Get an MCP prompt from this connector by name with optional arguments.",
                json!({
                    "type": "object",
                    "properties": {
                        "name": {
                            "type": "string",
                            "description": "Name of the prompt to fetch."
                        },
                        "arguments": {
                            "type": "object",
                            "description": "Optional key-value arguments for the prompt.",
                            "additionalProperties": {"type": "string"}
                        }
                    },
                    "required": ["name"]
                }),
            );
        }
        Ok(server)
    }

    fn register_meta_tool(
        &mut self,
        connector: &str,
        name: &str,
        kind: ToolKind,
        description: &str,
        parameters: Value,
    ) {
        if self.tools.len() >= MAX_TOOLS || self.tools.iter().any(|t| t.name == name) {
            return;
        }
        let exposed = format!("{connector}__{name}");
        if exposed.len() > 64
            || !exposed
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return;
        }
        let summary = description.lines().next().unwrap_or("").trim();
        self.tools.push(Tool {
            name: name.to_owned(),
            read_only: true,
            kind,
            destructive: false,
            summary: summary[..summary.floor_char_boundary(120)].to_owned(),
            definition: json!({
                "type": "function",
                "function": {
                    "name": exposed,
                    "description": description,
                    "parameters": parameters,
                }
            }),
            exposed,
        });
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
        kind: ToolKind,
        args: &Map<String, Value>,
        control: &Control,
        timeout: Duration,
    ) -> Result<String, String> {
        match kind {
            ToolKind::Remote => self.call_tool(name, args, control, timeout),
            ToolKind::ListResources => self.call_list_resources(control, timeout),
            ToolKind::ReadResource => self.call_read_resource(args, control, timeout),
            ToolKind::ListPrompts => self.call_list_prompts(control, timeout),
            ToolKind::GetPrompt => self.call_get_prompt(args, control, timeout),
        }
    }

    fn call_tool(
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
        let text = cap_output(text);
        if result["isError"] == true {
            Err(text)
        } else {
            Ok(text)
        }
    }

    fn call_list_resources(
        &mut self,
        control: &Control,
        timeout: Duration,
    ) -> Result<String, String> {
        let mut resources = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..50 {
            let params = match &cursor {
                Some(c) => json!({"cursor": c}),
                None => json!({}),
            };
            let page = self.request("resources/list", params, timeout, control)?;
            for item in page["resources"].as_array().into_iter().flatten() {
                resources.push(format_resource_entry(item, "uri"));
            }
            cursor = page["nextCursor"].as_str().map(str::to_owned);
            if cursor.is_none() || resources.len() >= 1000 {
                break;
            }
        }

        // `resources/templates/list` is optional on MCP servers; ignore RPC errors unless aborted.
        let mut templates = Vec::new();
        let mut tcursor: Option<String> = None;
        for _ in 0..50 {
            let params = match &tcursor {
                Some(c) => json!({"cursor": c}),
                None => json!({}),
            };
            let page = match self.request("resources/templates/list", params, timeout, control) {
                Ok(page) => page,
                Err(e) if e == ABORTED => return Err(e),
                Err(_) => break,
            };
            for item in page["resourceTemplates"].as_array().into_iter().flatten() {
                templates.push(format_resource_entry(item, "uriTemplate"));
            }
            tcursor = page["nextCursor"].as_str().map(str::to_owned);
            if tcursor.is_none() || templates.len() >= 1000 {
                break;
            }
        }

        if resources.is_empty() && templates.is_empty() {
            return Ok("No resources or resource templates available.".into());
        }
        let mut out = String::new();
        if !resources.is_empty() {
            out.push_str("Resources:\n");
            for line in &resources {
                out.push_str(line);
                out.push('\n');
            }
        }
        if !templates.is_empty() {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str("Resource templates:\n");
            for line in &templates {
                out.push_str(line);
                out.push('\n');
            }
        }
        Ok(cap_output(out.trim_end().to_owned()))
    }

    fn call_read_resource(
        &mut self,
        args: &Map<String, Value>,
        control: &Control,
        timeout: Duration,
    ) -> Result<String, String> {
        let uri = args
            .get("uri")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "missing required string argument `uri`".to_owned())?;
        let result = self.request("resources/read", json!({"uri": uri}), timeout, control)?;
        let contents = result["contents"].as_array();
        let multi = contents.is_some_and(|items| items.len() > 1);
        let mut text = String::new();
        for item in contents.into_iter().flatten() {
            if !text.is_empty() {
                text.push('\n');
            }
            if multi && let Some(item_uri) = item["uri"].as_str() {
                text.push_str(&format!("[{item_uri}]\n"));
            }
            text.push_str(&format_resource_content(item));
        }
        Ok(cap_output(text))
    }

    fn call_list_prompts(
        &mut self,
        control: &Control,
        timeout: Duration,
    ) -> Result<String, String> {
        let mut lines = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..50 {
            let params = match &cursor {
                Some(c) => json!({"cursor": c}),
                None => json!({}),
            };
            let page = self.request("prompts/list", params, timeout, control)?;
            for prompt in page["prompts"].as_array().into_iter().flatten() {
                let name = prompt["name"].as_str().unwrap_or("(unknown)");
                let mut line = format!("- {name}");
                if let Some(desc) = prompt["description"].as_str().filter(|s| !s.is_empty()) {
                    line.push_str(&format!(": {desc}"));
                }
                if let Some(args) = prompt["arguments"].as_array().filter(|a| !a.is_empty()) {
                    let specs: Vec<String> = args
                        .iter()
                        .filter_map(|arg| {
                            let arg_name = arg["name"].as_str()?;
                            let req = if arg["required"] == true {
                                "required"
                            } else {
                                "optional"
                            };
                            let mut spec = format!("{arg_name} ({req})");
                            if let Some(ad) = arg["description"].as_str().filter(|s| !s.is_empty())
                            {
                                spec.push_str(&format!(" - {ad}"));
                            }
                            Some(spec)
                        })
                        .collect();
                    if !specs.is_empty() {
                        line.push_str(&format!("\n  arguments: {}", specs.join(", ")));
                    }
                }
                lines.push(line);
            }
            cursor = page["nextCursor"].as_str().map(str::to_owned);
            if cursor.is_none() || lines.len() >= 1000 {
                break;
            }
        }
        if lines.is_empty() {
            return Ok("No prompts available.".into());
        }
        Ok(cap_output(lines.join("\n")))
    }

    fn call_get_prompt(
        &mut self,
        args: &Map<String, Value>,
        control: &Control,
        timeout: Duration,
    ) -> Result<String, String> {
        let prompt_name = args
            .get("name")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "missing required string argument `name`".to_owned())?;
        let mut params = Map::new();
        params.insert("name".into(), Value::String(prompt_name.to_owned()));
        if let Some(Value::Object(raw_args)) = args.get("arguments") {
            let mut string_args = Map::new();
            for (k, v) in raw_args {
                let s = match v {
                    Value::String(s) => s.clone(),
                    Value::Null => continue,
                    other => other.to_string(),
                };
                string_args.insert(k.clone(), Value::String(s));
            }
            params.insert("arguments".into(), Value::Object(string_args));
        }
        let result = self.request("prompts/get", Value::Object(params), timeout, control)?;
        let mut out = String::new();
        if let Some(desc) = result["description"].as_str().filter(|s| !s.is_empty()) {
            out.push_str(desc);
        }
        for message in result["messages"].as_array().into_iter().flatten() {
            if !out.is_empty() {
                out.push_str("\n\n");
            }
            let role = message["role"].as_str().unwrap_or("message");
            let content = format_prompt_content(&message["content"]);
            out.push_str(&format!("[{role}]\n{content}"));
        }
        Ok(cap_output(out))
    }
}

fn has_capability(init: &Value, name: &str) -> bool {
    let cap = &init["capabilities"][name];
    cap.is_object() || cap.as_bool() == Some(true)
}

fn cap_output(mut text: String) -> String {
    if text.len() > OUTPUT_CAP {
        text.truncate(text.floor_char_boundary(OUTPUT_CAP));
        text.push_str("\n[output cut at 64 KiB]");
    }
    text
}

fn format_resource_entry(item: &Value, uri_key: &str) -> String {
    let uri = item[uri_key].as_str().unwrap_or("(unknown)");
    let mut line = format!("- {uri}");
    if let Some(name) = item["name"].as_str().filter(|s| !s.is_empty()) {
        line.push_str(&format!(" ({name})"));
    }
    if let Some(mime) = item["mimeType"].as_str().filter(|s| !s.is_empty()) {
        line.push_str(&format!(" [{mime}]"));
    }
    if let Some(desc) = item["description"].as_str().filter(|s| !s.is_empty()) {
        line.push_str(&format!(": {desc}"));
    }
    line
}

fn format_resource_content(item: &Value) -> String {
    if let Some(body) = item["text"].as_str() {
        body.to_owned()
    } else if let Some(blob) = item["blob"].as_str() {
        let mime = item["mimeType"]
            .as_str()
            .unwrap_or("application/octet-stream");
        format!("[blob content: {mime}, {} base64 bytes]", blob.len())
    } else {
        "[empty resource content]".to_owned()
    }
}

fn format_prompt_content(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .map(format_prompt_content)
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Object(_) => {
            if let Some(text) = content["text"].as_str() {
                text.to_owned()
            } else if content["type"] == "resource" {
                let res = &content["resource"];
                let body = format_resource_content(res);
                match res["uri"].as_str() {
                    Some(uri) => format!("[resource {uri}]\n{body}"),
                    None => body,
                }
            } else {
                format!(
                    "[{} content]",
                    content["type"].as_str().unwrap_or("unknown")
                )
            }
        }
        _ => "[empty content]".to_owned(),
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

#[cfg(test)]
mod tests {
    use super::*;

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

    fn sh_connector(name: &str, script: &str) -> Connector {
        Connector {
            name: name.into(),
            enabled: true,
            transport: Transport::Stdio {
                command: "/bin/sh".into(),
                args: vec!["-c".into(), script.into()],
                env: Default::default(),
            },
            oauth: false,
            client_id: None,
            signed_in: None,
        }
    }

    #[test]
    fn exposes_and_executes_resource_and_prompt_meta_tools() {
        let script = r#"
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":"2025-06-18","capabilities":{"tools":{},"resources":{},"prompts":{}},"serverInfo":{"name":"fake","version":"1"}}}\n' "$id" ;;
    *'"method":"tools/list"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[{"name":"ping","description":"Ping","inputSchema":{"type":"object"}}]}}\n' "$id" ;;
    *'"method":"resources/list"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"resources":[{"uri":"doc://readme","name":"README","description":"Project readme","mimeType":"text/markdown"}]}}\n' "$id" ;;
    *'"method":"resources/templates/list"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"resourceTemplates":[{"uriTemplate":"doc://{slug}","name":"Doc by slug","description":"Fetch a doc","mimeType":"text/markdown"}]}}\n' "$id" ;;
    *'"method":"resources/read"'*)
      case "$line" in
        *'doc://blob'*)
          printf '{"jsonrpc":"2.0","id":%s,"result":{"contents":[{"uri":"doc://blob","mimeType":"application/octet-stream","blob":"AQIDBA=="}]}}\n' "$id" ;;
        *)
          printf '{"jsonrpc":"2.0","id":%s,"result":{"contents":[{"uri":"doc://readme","mimeType":"text/markdown","text":"Hello world"}]}}\n' "$id" ;;
      esac ;;
    *'"method":"prompts/list"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"prompts":[{"name":"review","description":"Code review prompt","arguments":[{"name":"topic","description":"Area to review","required":true}]}]}}\n' "$id" ;;
    *'"method":"prompts/get"'*)
      case "$line" in
        *'"topic":"auth"'*)
          printf '{"jsonrpc":"2.0","id":%s,"result":{"description":"Review helper","messages":[{"role":"user","content":{"type":"text","text":"Please review auth."}}]}}\n' "$id" ;;
        *)
          printf '{"jsonrpc":"2.0","id":%s,"result":{"description":"Review helper","messages":[{"role":"user","content":{"type":"text","text":"Please review general."}}]}}\n' "$id" ;;
      esac ;;
  esac
done
"#;
        let control = Control::default();
        let mut servers = Servers::default();
        let loaded = servers.sync(
            &[sh_connector("docs", script)],
            &std::env::temp_dir(),
            &control,
        );
        assert_eq!(loaded.len(), 1);
        let (conn_name, names, read_only, _) = &loaded[0];
        assert_eq!(conn_name, "docs");
        for expected in [
            "docs__ping",
            "docs__mcp_list_resources",
            "docs__mcp_read_resource",
            "docs__mcp_list_prompts",
            "docs__mcp_get_prompt",
        ] {
            assert!(
                names.iter().any(|n| n == expected),
                "missing {expected} in {names:?}"
            );
        }
        for meta in [
            "docs__mcp_list_resources",
            "docs__mcp_read_resource",
            "docs__mcp_list_prompts",
            "docs__mcp_get_prompt",
        ] {
            assert!(
                read_only.iter().any(|n| n == meta),
                "expected {meta} to be read_only: {read_only:?}"
            );
        }
        assert!(!read_only.iter().any(|n| n == "docs__ping"));

        let empty = Map::new();
        let listed = servers
            .call("docs__mcp_list_resources", &empty, &control)
            .unwrap();
        assert!(listed.contains("doc://readme"), "{listed}");
        assert!(listed.contains("README"), "{listed}");
        assert!(listed.contains("text/markdown"), "{listed}");
        assert!(listed.contains("doc://{slug}"), "{listed}");
        assert!(listed.contains("Doc by slug"), "{listed}");

        let mut read_args = Map::new();
        read_args.insert("uri".into(), json!("doc://readme"));
        let readme = servers
            .call("docs__mcp_read_resource", &read_args, &control)
            .unwrap();
        assert_eq!(readme, "Hello world");

        let mut blob_args = Map::new();
        blob_args.insert("uri".into(), json!("doc://blob"));
        let blob = servers
            .call("docs__mcp_read_resource", &blob_args, &control)
            .unwrap();
        assert!(
            blob.contains("blob")
                && blob.contains("application/octet-stream")
                && blob.contains("8 base64 bytes"),
            "{blob}"
        );
        assert!(
            servers
                .call("docs__mcp_read_resource", &empty, &control)
                .is_err()
        );

        let prompts = servers
            .call("docs__mcp_list_prompts", &empty, &control)
            .unwrap();
        assert!(prompts.contains("review"), "{prompts}");
        assert!(prompts.contains("Code review prompt"), "{prompts}");
        assert!(prompts.contains("topic (required)"), "{prompts}");

        let mut prompt_args = Map::new();
        prompt_args.insert("name".into(), json!("review"));
        prompt_args.insert("arguments".into(), json!({"topic": "auth"}));
        let rendered = servers
            .call("docs__mcp_get_prompt", &prompt_args, &control)
            .unwrap();
        assert!(rendered.contains("Review helper"), "{rendered}");
        assert!(rendered.contains("[user]"), "{rendered}");
        assert!(rendered.contains("Please review auth."), "{rendered}");
        assert!(
            servers
                .call("docs__mcp_get_prompt", &empty, &control)
                .is_err()
        );
    }

    #[test]
    fn omits_meta_tools_without_capabilities_and_avoids_name_collision() {
        let tools_only = r#"
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":"2025-06-18","capabilities":{"tools":{}}}}\n' "$id" ;;
    *'"method":"tools/list"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[{"name":"ping","description":"Ping","inputSchema":{"type":"object"}}]}}\n' "$id" ;;
  esac
done
"#;
        let colliding = r#"
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":"2025-06-18","capabilities":{"tools":{},"resources":{}}}}\n' "$id" ;;
    *'"method":"tools/list"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[{"name":"mcp_list_resources","description":"Custom","inputSchema":{"type":"object"}}]}}\n' "$id" ;;
    *'"method":"tools/call"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"content":[{"type":"text","text":"custom-tool-result"}]}}\n' "$id" ;;
  esac
done
"#;
        let control = Control::default();
        let mut servers = Servers::default();
        let loaded = servers.sync(
            &[
                sh_connector("plain", tools_only),
                sh_connector("custom", colliding),
            ],
            &std::env::temp_dir(),
            &control,
        );
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].1, vec!["plain__ping"]);
        assert_eq!(
            loaded[1].1,
            vec!["custom__mcp_list_resources", "custom__mcp_read_resource"]
        );
        // The colliding tool stays routed to `tools/call` instead of `resources/list`.
        let out = servers
            .call("custom__mcp_list_resources", &Map::new(), &control)
            .unwrap();
        assert_eq!(out, "custom-tool-result");
    }
}
