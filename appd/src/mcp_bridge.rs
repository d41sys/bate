//! Per-bot loopback MCP tool bridge (`127.0.0.1:<ephemeral-port>`), authenticated with a
//! random per-session bearer token verified in constant time. Exposes Bate's per-bot tools
//! (memory notes, browser with model-blind Secrets, Apple apps, desktop helper, project
//! Surfaces, and bot-to-bot mail) to installed ACP agents so every call passes through `Core`'s
//! permission checks, `Needs you` approval cards, pause/token-limit state, and audit trail.
//!
//! Runs completely off `Core::run` and shuts down cleanly when dropped.

use crate::core::Msg;
use crate::sys;
use proto::connectors::{Connector, Transport};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

const MAX_HEAD: u64 = 8 * 1024;
const MAX_BODY: usize = 1024 * 1024;
const READ_TIMEOUT: Duration = Duration::from_secs(10);
/// Approval cards can wait for the person to click Allow once / Deny.
const CALL_TIMEOUT: Duration = Duration::from_secs(180);
const MAX_OPEN: usize = 32;

/// One MCP tool call arriving over the loopback bridge for `Core` to authorize and run.
pub struct BridgeCall {
    pub bot: String,
    pub generation: u64,
    pub tool: String,
    pub arguments: Map<String, Value>,
    pub reply: Sender<Result<String, String>>,
}

/// Handle to a bot's running loopback MCP bridge. Dropping it stops the listener immediately.
pub struct BridgeHandle {
    port: u16,
    token: String,
    stop: Arc<AtomicBool>,
}

impl BridgeHandle {
    /// Starts a new loopback-only (`127.0.0.1:0`) MCP HTTP server for `(bot, generation)`.
    pub fn start(bot: String, generation: u64, tx: Sender<Msg>) -> io::Result<BridgeHandle> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let port = listener.local_addr()?.port();
        let token = sys::random_hex(32);
        let stop = Arc::new(AtomicBool::new(false));
        let server_stop = stop.clone();
        let expected_auth = Arc::new(format!("Bearer {token}"));
        let open = Arc::new(AtomicUsize::new(0));
        thread::spawn(move || {
            for stream in listener.incoming() {
                if server_stop.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(stream) = stream else {
                    continue;
                };
                if open.fetch_add(1, Ordering::SeqCst) >= MAX_OPEN {
                    open.fetch_sub(1, Ordering::SeqCst);
                    continue;
                }
                let (bot, tx, expected_auth, stop, open) = (
                    bot.clone(),
                    tx.clone(),
                    expected_auth.clone(),
                    server_stop.clone(),
                    open.clone(),
                );
                thread::spawn(move || {
                    handle_connection(&stream, &bot, generation, &tx, &expected_auth, &stop);
                    let _ = stream.shutdown(Shutdown::Both);
                    open.fetch_sub(1, Ordering::SeqCst);
                });
            }
        });
        Ok(BridgeHandle { port, token, stop })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/mcp", self.port)
    }

    /// Synthetic HTTP MCP connector injected into the installed agent's ACP `mcpServers`.
    /// Never written to SQLite or global agent config files.
    pub fn connector(&self) -> Connector {
        let mut headers = BTreeMap::new();
        headers.insert("Authorization".to_owned(), format!("Bearer {}", self.token));
        Connector {
            name: "bate".to_owned(),
            enabled: true,
            transport: Transport::Http {
                url: self.url(),
                headers,
            },
            oauth: false,
            client_id: None,
            signed_in: None,
        }
    }
}

impl Drop for BridgeHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Unblock `listener.incoming()` so the server thread exits and releases the port at once.
        let _ = TcpStream::connect_timeout(
            &std::net::SocketAddr::from(([127, 0, 0, 1], self.port)),
            Duration::from_millis(100),
        );
    }
}

fn token_matches(header: &str, expected: &str) -> bool {
    // Compare fixed-length SHA-256 digests byte-by-byte without early exit so neither content nor
    // length leaks through response timing.
    let a = ring::digest::digest(&ring::digest::SHA256, header.as_bytes());
    let b = ring::digest::digest(&ring::digest::SHA256, expected.as_bytes());
    let mut diff = 0u8;
    for (x, y) in a.as_ref().iter().zip(b.as_ref().iter()) {
        diff |= x ^ y;
    }
    std::hint::black_box(diff) == 0
}

fn handle_connection(
    stream: &TcpStream,
    bot: &str,
    generation: u64,
    tx: &Sender<Msg>,
    expected_auth: &str,
    stop: &AtomicBool,
) {
    let _ = stream.set_read_timeout(Some(READ_TIMEOUT));
    let _ = stream.set_write_timeout(Some(READ_TIMEOUT));
    let RawRequest {
        method,
        path,
        auth,
        body,
    } = match read_request(stream) {
        Ok(req) => req,
        Err((status, msg)) => {
            write_json(stream, status, &json!({"error": msg}));
            return;
        }
    };
    if path != "/mcp" {
        write_json(stream, 404, &json!({"error": "not found"}));
        return;
    }
    if method != "POST" {
        write_json(stream, 405, &json!({"error": "method not allowed"}));
        return;
    }
    if !auth
        .as_deref()
        .is_some_and(|h| token_matches(h, expected_auth))
    {
        write_json(stream, 401, &json!({"error": "unauthorized"}));
        return;
    }
    let Ok(msg) = serde_json::from_slice::<Value>(&body) else {
        write_json(
            stream,
            400,
            &json!({"jsonrpc": "2.0", "id": Value::Null, "error": {"code": -32700, "message": "parse error"}}),
        );
        return;
    };
    let id = msg.get("id").cloned();
    let rpc_method = msg.get("method").and_then(Value::as_str).unwrap_or("");
    let params = msg.get("params").cloned().unwrap_or(Value::Null);

    // Notifications (no id) get 202 Accepted.
    if id.is_none() || rpc_method.starts_with("notifications/") {
        write_empty(stream, 202);
        return;
    }
    let id = id.unwrap_or(Value::Null);
    let reply = match rpc_method {
        "initialize" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "protocolVersion": "2025-03-26",
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "bate", "version": "0.1"}
            }
        }),
        "ping" => json!({"jsonrpc": "2.0", "id": id, "result": {}}),
        "tools/list" => json!({"jsonrpc": "2.0", "id": id, "result": {"tools": tool_schemas()}}),
        "tools/call" => {
            let tool = params["name"].as_str().unwrap_or("").to_owned();
            let arguments = params["arguments"].as_object().cloned().unwrap_or_default();
            if tool.is_empty() {
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": {"code": -32602, "message": "missing tool name"}
                })
            } else {
                match dispatch_call(bot, generation, tool, arguments, tx, stop) {
                    Ok(text) => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "content": [{"type": "text", "text": text}],
                            "isError": false
                        }
                    }),
                    Err(err) => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "content": [{"type": "text", "text": err}],
                            "isError": true
                        }
                    }),
                }
            }
        }
        _ => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {"code": -32601, "message": format!("unknown method `{rpc_method}`")}
        }),
    };
    write_json(stream, 200, &reply);
}

fn dispatch_call(
    bot: &str,
    generation: u64,
    tool: String,
    arguments: Map<String, Value>,
    tx: &Sender<Msg>,
    stop: &AtomicBool,
) -> Result<String, String> {
    let (reply_tx, reply_rx) = mpsc::channel();
    tx.send(Msg::McpBridgeCall(BridgeCall {
        bot: bot.to_owned(),
        generation,
        tool,
        arguments,
        reply: reply_tx,
    }))
    .map_err(|_| "the service is stopping".to_owned())?;
    let deadline = Instant::now() + CALL_TIMEOUT;
    loop {
        if stop.load(Ordering::SeqCst) {
            return Err("the bot stopped".to_owned());
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err("timed out waiting for tool call".to_owned());
        }
        match reply_rx.recv_timeout(left.min(Duration::from_millis(200))) {
            Ok(result) => return result,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return Err("the bot stopped".to_owned()),
        }
    }
}

struct RawRequest {
    method: String,
    path: String,
    auth: Option<String>,
    body: Vec<u8>,
}

fn read_request(stream: &TcpStream) -> Result<RawRequest, (u16, &'static str)> {
    let mut reader = BufReader::new(stream.take(MAX_HEAD));
    let mut first = String::new();
    let n = reader
        .read_line(&mut first)
        .map_err(|_| (400, "bad request"))?;
    if n == 0 || !first.ends_with('\n') {
        return Err((400, "bad request"));
    }
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("").to_owned();
    let target = parts.next().unwrap_or("");
    let path = target.split_once('?').map_or(target, |(p, _)| p).to_owned();
    let mut length = 0usize;
    let mut auth = None;
    loop {
        let mut line = String::new();
        let n = reader
            .read_line(&mut line)
            .map_err(|_| (400, "bad request"))?;
        if n == 0 || !line.ends_with('\n') {
            return Err((400, "bad header"));
        }
        if line.trim_end().is_empty() {
            break;
        }
        let Some((name, value)) = line.split_once(':') else {
            return Err((400, "bad header"));
        };
        let (name, value) = (name.trim().to_ascii_lowercase(), value.trim().to_owned());
        match name.as_str() {
            "content-length" => length = value.parse().map_err(|_| (400, "bad content-length"))?,
            "transfer-encoding" => return Err((411, "content-length required")),
            "authorization" => auth = Some(value),
            _ => {}
        }
    }
    if length > MAX_BODY {
        return Err((413, "body too large"));
    }
    let mut body = reader.buffer().to_vec();
    if body.len() > length {
        body.truncate(length);
    }
    let remaining = length - body.len();
    if remaining > 0 {
        let mut rest = vec![0u8; remaining];
        reader
            .into_inner()
            .into_inner()
            .read_exact(&mut rest)
            .map_err(|_| (400, "short body"))?;
        body.extend(rest);
    }
    Ok(RawRequest {
        method,
        path,
        auth,
        body,
    })
}

fn write_json(mut stream: &TcpStream, status: u16, body: &Value) {
    let text = body.to_string();
    let _ = write!(
        stream,
        "HTTP/1.1 {status} -\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{text}",
        text.len()
    );
}

fn write_empty(mut stream: &TcpStream, status: u16) {
    let _ = write!(
        stream,
        "HTTP/1.1 {status} -\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
    );
}

/// Which subset of Bate's local tools an MCP server exposes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum McpMode {
    #[default]
    All,
    Browser,
    Memory,
    Desktop,
}

impl McpMode {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "all" => Ok(Self::All),
            "browser" => Ok(Self::Browser),
            "memory" => Ok(Self::Memory),
            "desktop" => Ok(Self::Desktop),
            other => Err(format!(
                "unknown mode `{other}` (expected all, browser, memory, or desktop)"
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Browser => "browser",
            Self::Memory => "memory",
            Self::Desktop => "desktop",
        }
    }

    pub fn allows(self, tool: &str) -> bool {
        match self {
            Self::All => tool_schemas()
                .as_array()
                .into_iter()
                .flatten()
                .any(|schema| schema.get("name").and_then(Value::as_str) == Some(tool)),
            Self::Browser => matches!(tool, "browser" | "browser_vault_fill"),
            Self::Memory => matches!(tool, "memory_list" | "memory_read" | "memory_write"),
            Self::Desktop => tool == "desktop",
        }
    }
}

/// JSON Schema list for Bate's local MCP tools, filtered by `mode`.
pub fn tool_schemas_for(mode: McpMode) -> Value {
    let all = tool_schemas();
    if mode == McpMode::All {
        return all;
    }
    let filtered: Vec<Value> = all
        .as_array()
        .into_iter()
        .flatten()
        .filter(|tool| {
            tool.get("name")
                .and_then(Value::as_str)
                .is_some_and(|name| mode.allows(name))
        })
        .cloned()
        .collect();
    Value::Array(filtered)
}

pub fn tool_schemas() -> Value {
    json!([
        {
            "name": "memory_list",
            "description": "List this bot's memory notes.",
            "inputSchema": {"type": "object", "properties": {}}
        },
        {
            "name": "memory_read",
            "description": "Read one of this bot's memory notes by name.",
            "inputSchema": {
                "type": "object",
                "properties": {"name": {"type": "string"}},
                "required": ["name"]
            }
        },
        {
            "name": "memory_write",
            "description": "Write or update one of this bot's memory notes.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": {"type": "string"},
                    "text": {"type": "string"}
                },
                "required": ["name", "text"]
            }
        },
        {
            "name": "browser",
            "description": "Drive this bot's isolated Chrome browser (supports model-blind Secrets via `secret`).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {"type": "string"},
                    "url": {"type": "string"},
                    "element": {"type": "integer"},
                    "text": {"type": "string"},
                    "secret": {"type": "string"},
                    "submit": {"type": "boolean"},
                    "direction": {"type": "string"},
                    "key": {"type": "string"},
                    "option": {"type": "string"},
                    "seconds": {"type": "integer"}
                },
                "required": ["action"]
            }
        },
        {
            "name": "apple",
            "description": "Read or act in Apple apps (Mail, Calendar, Reminders, Notes, Contacts, Messages) under this bot's permissions.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tool": {"type": "string"},
                    "args": {"type": "object"}
                },
                "required": ["tool"]
            }
        },
        {
            "name": "desktop",
            "description": "Control other apps on this Mac through Bate Helper under this bot's desktop permissions.",
            "inputSchema": {
                "type": "object",
                "properties": {"action": {"type": "string"}},
                "required": ["action"]
            }
        },
        {
            "name": "list_surfaces",
            "description": "List Surfaces exposed by this bot's project connector.",
            "inputSchema": {"type": "object", "properties": {}}
        },
        {
            "name": "read_surface",
            "description": "Read a Surface exposed by this bot's project connector.",
            "inputSchema": {
                "type": "object",
                "properties": {"uri": {"type": "string"}},
                "required": ["uri"]
            }
        },
        {
            "name": "list_peers",
            "description": "List peer bots in this bot's project that can receive mail.",
            "inputSchema": {"type": "object", "properties": {}}
        },
        {
            "name": "message_bot",
            "description": "Send a message to a peer bot in this bot's project.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "to": {"type": "string"},
                    "text": {"type": "string"}
                },
                "required": ["to", "text"]
            }
        }
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn post_mcp(port: u16, auth: Option<&str>, body: &str) -> (u16, String) {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let mut req = format!(
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
            body.len()
        );
        if let Some(a) = auth {
            req.push_str(&format!("Authorization: {a}\r\n"));
        }
        req.push_str("\r\n");
        req.push_str(body);
        stream.write_all(req.as_bytes()).unwrap();
        let mut resp = String::new();
        stream.read_to_string(&mut resp).unwrap();
        let status: u16 = resp
            .lines()
            .next()
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse()
            .unwrap();
        let body = resp.split_once("\r\n\r\n").unwrap().1.to_owned();
        (status, body)
    }

    #[test]
    fn enforces_bearer_token_serves_mcp_and_shuts_down_on_drop() {
        let (tx, rx) = mpsc::channel();
        let bridge = BridgeHandle::start("b1".into(), 1, tx).unwrap();
        let port = bridge.port();
        let auth = match &bridge.connector().transport {
            Transport::Http { headers, .. } => headers["Authorization"].clone(),
            _ => panic!("expected http connector"),
        };

        // Missing or wrong bearer token is rejected with 401.
        assert_eq!(post_mcp(port, None, "{}").0, 401);
        assert_eq!(post_mcp(port, Some("Bearer wrong-token"), "{}").0, 401);

        // Valid token serves initialize and tools/list.
        let (status, body) = post_mcp(
            port,
            Some(&auth),
            &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}).to_string(),
        );
        assert_eq!(status, 200);
        let parsed: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(parsed["result"]["serverInfo"]["name"], "bate");

        let (status, body) = post_mcp(
            port,
            Some(&auth),
            &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}).to_string(),
        );
        assert_eq!(status, 200);
        let parsed: Value = serde_json::from_str(&body).unwrap();
        let names: Vec<&str> = parsed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert!(names.contains(&"memory_read"));
        assert!(names.contains(&"browser"));
        assert!(names.contains(&"apple"));
        assert!(names.contains(&"desktop"));
        assert!(names.contains(&"message_bot"));

        // tools/call forwards to Core and returns result.
        let call_thread = thread::spawn(move || {
            post_mcp(
                port,
                Some(&auth),
                &json!({
                    "jsonrpc": "2.0",
                    "id": 3,
                    "method": "tools/call",
                    "params": {"name": "memory_list", "arguments": {}}
                })
                .to_string(),
            )
        });
        match rx.recv_timeout(Duration::from_secs(5)).unwrap() {
            Msg::McpBridgeCall(call) => {
                assert_eq!(call.bot, "b1");
                assert_eq!(call.tool, "memory_list");
                call.reply.send(Ok("notes: a.md".into())).unwrap();
            }
            _ => panic!("expected McpBridgeCall"),
        }
        let (status, body) = call_thread.join().unwrap();
        assert_eq!(status, 200);
        let parsed: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(parsed["result"]["isError"], false);
        assert_eq!(parsed["result"]["content"][0]["text"], "notes: a.md");

        // Dropping BridgeHandle shuts down the loopback port.
        drop(bridge);
        let deadline = Instant::now() + Duration::from_secs(2);
        while TcpStream::connect(("127.0.0.1", port)).is_ok() {
            assert!(
                Instant::now() < deadline,
                "bridge port still open after drop"
            );
            thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn browser_mode_allows_browser_and_vault_fill_only() {
        assert!(McpMode::Browser.allows("browser"));
        assert!(McpMode::Browser.allows("browser_vault_fill"));
        for disallowed in [
            "bot_send",
            "desktop",
            "desktop_click",
            "memory_list",
            "memory_read",
            "memory_write",
            "apple",
            "list_surfaces",
            "read_surface",
            "list_peers",
            "message_bot",
            "",
        ] {
            assert!(
                !McpMode::Browser.allows(disallowed),
                "browser mode must reject `{disallowed}`"
            );
        }

        let browser_schemas = tool_schemas_for(McpMode::Browser);
        let browser_names: Vec<&str> = browser_schemas
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert!(browser_names.contains(&"browser"));
        assert!(
            browser_names
                .iter()
                .all(|name| McpMode::Browser.allows(name))
        );
    }

    #[test]
    fn all_mode_allows_every_tool_in_tool_schemas() {
        let schemas = tool_schemas();
        let schema_names: Vec<&str> = schemas
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert!(!schema_names.is_empty());
        for name in &schema_names {
            assert!(
                McpMode::All.allows(name),
                "All mode must allow tool `{name}` from tool_schemas()"
            );
        }
        assert!(!McpMode::All.allows("unknown_tool"));
        assert_eq!(tool_schemas_for(McpMode::All), schemas);
    }
}
