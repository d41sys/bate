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
const SECRET_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_OPEN: usize = 32;
const MAX_EVENT_TOPIC: usize = 64;
const MAX_EVENT_SOURCE: usize = 64;
const MAX_EVENT_PAYLOAD_BYTES: usize = 64 * 1024;
const MAX_PENDING_EVENTS: usize = 64;

const ERR_SERVER: i64 = -32000;
const ERR_FORBIDDEN: i64 = -32003;
const ERR_INVALID_PARAMS: i64 = -32602;

/// One MCP tool call arriving over the loopback bridge for `Core` to authorize and run.
pub struct BridgeCall {
    pub bot: String,
    pub generation: u64,
    pub tool: String,
    pub arguments: Map<String, Value>,
    pub reply: Sender<Result<String, String>>,
}

struct EventGuard(Arc<AtomicUsize>);

impl Drop for EventGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// One validated `notifications/bate/event` notification arriving over a bot's loopback bridge.
pub struct BridgeEvent {
    pub bot: String,
    pub generation: u64,
    pub topic: String,
    pub source: Option<String>,
    pub payload: Value,
    pub ts_ms: u64,
    _guard: EventGuard,
}

/// Resolved secret value passed internally from `Core` back to the loopback bridge.
/// Custom `Debug` always redacts so a secret value never leaks into logs or diagnostics.
pub struct ResolvedSecret(String);

impl ResolvedSecret {
    pub fn new(value: String) -> Self {
        Self(value)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for ResolvedSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ResolvedSecret([redacted])")
    }
}

/// Failure category for `bate/resolve_secret`. Never contains a secret value or cross-bot hints.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SecretError {
    /// Unknown secret, cross-bot access, or requested host outside the secret's allowlist.
    Forbidden,
    /// Service, bot, or keychain temporarily unavailable.
    Unavailable(String),
}

/// One scoped `bate/resolve_secret` request arriving over a bot's loopback bridge.
/// `bot` is bound strictly from the authenticated bridge handle, never from caller parameters.
pub struct BridgeSecretRequest {
    pub bot: String,
    pub generation: u64,
    pub name: String,
    pub host: String,
    pub reply: Sender<Result<ResolvedSecret, SecretError>>,
}

/// Resolves a secret strictly for `bot`, verifying `name` and `requested_host` against the bot's
/// own secret allowlist via `list_secrets` and `read_value`. Fails closed with
/// [`SecretError::Forbidden`] for unknown secrets, cross-bot names, or out-of-scope hosts.
/// Never logs the resolved value.
pub fn resolve_scoped_secret<L, R, E>(
    bot: &str,
    name: &str,
    requested_host: &str,
    list_secrets: L,
    read_value: R,
) -> Result<ResolvedSecret, SecretError>
where
    L: FnOnce(&str) -> Result<Vec<(String, String)>, E>,
    R: FnOnce(&str, &str) -> Result<Option<String>, E>,
{
    if !proto::secrets::name_ok(name) {
        return Err(SecretError::Forbidden);
    }
    let Some(req_host) = proto::secrets::host(requested_host) else {
        return Err(SecretError::Forbidden);
    };
    let secrets =
        list_secrets(bot).map_err(|_| SecretError::Unavailable("could not read secrets".into()))?;
    let Some((_, allowed_site)) = secrets.into_iter().find(|(n, _)| n == name) else {
        return Err(SecretError::Forbidden);
    };
    if !proto::secrets::host_allowed(&allowed_site, &req_host) {
        return Err(SecretError::Forbidden);
    }
    match read_value(bot, name) {
        Ok(Some(value)) if !value.is_empty() => Ok(ResolvedSecret::new(value)),
        Ok(_) => Err(SecretError::Forbidden),
        Err(_) => Err(SecretError::Unavailable(
            "could not read secret from keychain".into(),
        )),
    }
}

/// Resolves a secret from `store` strictly scoped to `bot` and `requested_host`.
pub fn resolve_bot_secret(
    store: &crate::store::Store,
    bot: &str,
    name: &str,
    requested_host: &str,
) -> Result<ResolvedSecret, SecretError> {
    resolve_scoped_secret(
        bot,
        name,
        requested_host,
        |b| store.secrets(b),
        |b, n| store.secret_value(b, n),
    )
}

/// Handle to a bot's running loopback MCP bridge. Dropping it stops the listener immediately.
pub struct BridgeHandle {
    port: u16,
    token: String,
    stop: Arc<AtomicBool>,
}

#[derive(Clone)]
struct BridgeCtx {
    bot: String,
    generation: u64,
    tx: Sender<Msg>,
    expected_auth: Arc<String>,
    stop: Arc<AtomicBool>,
    pending_events: Arc<AtomicUsize>,
}

impl BridgeHandle {
    /// Starts a new loopback-only (`127.0.0.1:0`) MCP HTTP server for `(bot, generation)`.
    pub fn start(bot: String, generation: u64, tx: Sender<Msg>) -> io::Result<BridgeHandle> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let port = listener.local_addr()?.port();
        let token = sys::random_hex(32);
        let stop = Arc::new(AtomicBool::new(false));
        let open = Arc::new(AtomicUsize::new(0));
        let ctx = BridgeCtx {
            bot,
            generation,
            tx,
            expected_auth: Arc::new(format!("Bearer {token}")),
            stop: stop.clone(),
            pending_events: Arc::new(AtomicUsize::new(0)),
        };
        thread::spawn(move || {
            for stream in listener.incoming() {
                if ctx.stop.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(stream) = stream else {
                    continue;
                };
                if open.fetch_add(1, Ordering::SeqCst) >= MAX_OPEN {
                    open.fetch_sub(1, Ordering::SeqCst);
                    continue;
                }
                let (conn_ctx, open) = (ctx.clone(), open.clone());
                thread::spawn(move || {
                    handle_connection(&stream, &conn_ctx);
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

fn handle_connection(stream: &TcpStream, ctx: &BridgeCtx) {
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
        .is_some_and(|h| token_matches(h, &ctx.expected_auth))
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

    // Validated `notifications/bate/event` bus: bounded and non-blocking into Core.
    if rpc_method == "notifications/bate/event" {
        match parse_bate_event(&params) {
            Ok((topic, source, payload, ts_ms)) => {
                if ctx.pending_events.fetch_add(1, Ordering::SeqCst) >= MAX_PENDING_EVENTS {
                    ctx.pending_events.fetch_sub(1, Ordering::SeqCst);
                    write_json(
                        stream,
                        429,
                        &json!({
                            "jsonrpc": "2.0",
                            "id": id.unwrap_or(Value::Null),
                            "error": {"code": ERR_SERVER, "message": "event queue full"}
                        }),
                    );
                    return;
                }
                let event = BridgeEvent {
                    bot: ctx.bot.clone(),
                    generation: ctx.generation,
                    topic,
                    source,
                    payload,
                    ts_ms,
                    _guard: EventGuard(ctx.pending_events.clone()),
                };
                if ctx.tx.send(Msg::McpBridgeEvent(event)).is_err() {
                    write_json(
                        stream,
                        503,
                        &json!({
                            "jsonrpc": "2.0",
                            "id": id.unwrap_or(Value::Null),
                            "error": {"code": ERR_SERVER, "message": "the service is stopping"}
                        }),
                    );
                    return;
                }
                write_empty(stream, 202);
            }
            Err(why) => {
                write_json(
                    stream,
                    400,
                    &json!({
                        "jsonrpc": "2.0",
                        "id": id.unwrap_or(Value::Null),
                        "error": {"code": ERR_INVALID_PARAMS, "message": why}
                    }),
                );
            }
        }
        return;
    }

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
                match dispatch_call(ctx, tool, arguments) {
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
        "bate/resolve_secret" => match parse_resolve_secret(&params) {
            Ok((name, host)) => match dispatch_resolve_secret(ctx, name.clone(), host.clone()) {
                Ok(secret) => json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "name": name,
                        "host": host,
                        "value": secret.as_str(),
                    }
                }),
                Err(SecretError::Forbidden) => json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": {"code": ERR_FORBIDDEN, "message": "forbidden"}
                }),
                Err(SecretError::Unavailable(msg)) => json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": {"code": ERR_SERVER, "message": msg}
                }),
            },
            Err((code, message)) => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": {"code": code, "message": message}
            }),
        },
        _ => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {"code": -32601, "message": format!("unknown method `{rpc_method}`")}
        }),
    };
    write_json(stream, 200, &reply);
}

fn dispatch_call(
    ctx: &BridgeCtx,
    tool: String,
    arguments: Map<String, Value>,
) -> Result<String, String> {
    let (reply_tx, reply_rx) = mpsc::channel();
    ctx.tx
        .send(Msg::McpBridgeCall(BridgeCall {
            bot: ctx.bot.clone(),
            generation: ctx.generation,
            tool,
            arguments,
            reply: reply_tx,
        }))
        .map_err(|_| "the service is stopping".to_owned())?;
    let deadline = Instant::now() + CALL_TIMEOUT;
    loop {
        if ctx.stop.load(Ordering::SeqCst) {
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

fn event_topic_ok(topic: &str) -> bool {
    (1..=MAX_EVENT_TOPIC).contains(&topic.len())
        && topic.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
        })
}

fn event_source_ok(source: &str) -> bool {
    let trimmed = source.trim();
    !trimmed.is_empty()
        && trimmed == source
        && source.chars().count() <= MAX_EVENT_SOURCE
        && !source.chars().any(char::is_control)
}

fn parse_bate_event(params: &Value) -> Result<(String, Option<String>, Value, u64), String> {
    let Some(obj) = params.as_object() else {
        return Err("event params must be a JSON object".into());
    };
    for key in obj.keys() {
        if !matches!(
            key.as_str(),
            "topic" | "source" | "payload" | "ts_ms" | "tsMs"
        ) {
            return Err(format!("unknown event field `{key}`"));
        }
    }
    let Some(topic) = obj.get("topic").and_then(Value::as_str) else {
        return Err("missing event `topic`".into());
    };
    if !event_topic_ok(topic) {
        return Err(format!(
            "event `topic` must match [a-z0-9._-]{{1..={MAX_EVENT_TOPIC}}}"
        ));
    }
    let source = match obj.get("source") {
        None | Some(Value::Null) => None,
        Some(v) => {
            let Some(s) = v.as_str() else {
                return Err("event `source` must be a string".into());
            };
            if !event_source_ok(s) {
                return Err(format!(
                    "event `source` must be 1 to {MAX_EVENT_SOURCE} single-line characters"
                ));
            }
            Some(s.to_owned())
        }
    };
    let payload = obj.get("payload").cloned().unwrap_or(Value::Null);
    let payload_bytes =
        serde_json::to_vec(&payload).map_err(|e| format!("invalid event payload: {e}"))?;
    if payload_bytes.len() > MAX_EVENT_PAYLOAD_BYTES {
        return Err(format!(
            "event payload of {} bytes exceeds {MAX_EVENT_PAYLOAD_BYTES}",
            payload_bytes.len()
        ));
    }
    let ts_ms = match obj.get("ts_ms").or_else(|| obj.get("tsMs")) {
        None | Some(Value::Null) => sys::now_ms(),
        Some(v) => v
            .as_u64()
            .ok_or_else(|| "event `ts_ms` must be an unsigned integer".to_owned())?,
    };
    Ok((topic.to_owned(), source, payload, ts_ms))
}

fn parse_resolve_secret(params: &Value) -> Result<(String, String), (i64, String)> {
    let Some(obj) = params.as_object() else {
        return Err((ERR_INVALID_PARAMS, "params must be a JSON object".into()));
    };
    if obj.contains_key("bot") || obj.contains_key("botId") || obj.contains_key("bot_id") {
        return Err((ERR_FORBIDDEN, "forbidden".into()));
    }
    for key in obj.keys() {
        if key != "name" && key != "host" {
            return Err((ERR_INVALID_PARAMS, format!("unknown parameter `{key}`")));
        }
    }
    let Some(name) = obj.get("name").and_then(Value::as_str) else {
        return Err((ERR_INVALID_PARAMS, "missing secret `name`".into()));
    };
    if !proto::secrets::name_ok(name) {
        return Err((ERR_INVALID_PARAMS, "invalid secret `name`".into()));
    }
    let Some(raw_host) = obj.get("host").and_then(Value::as_str) else {
        return Err((ERR_INVALID_PARAMS, "missing `host`".into()));
    };
    let Some(host) = proto::secrets::host(raw_host) else {
        return Err((ERR_INVALID_PARAMS, "invalid `host`".into()));
    };
    Ok((name.to_owned(), host))
}

fn dispatch_resolve_secret(
    ctx: &BridgeCtx,
    name: String,
    host: String,
) -> Result<ResolvedSecret, SecretError> {
    let (reply_tx, reply_rx) = mpsc::channel();
    ctx.tx
        .send(Msg::McpBridgeResolveSecret(BridgeSecretRequest {
            bot: ctx.bot.clone(),
            generation: ctx.generation,
            name,
            host,
            reply: reply_tx,
        }))
        .map_err(|_| SecretError::Unavailable("the service is stopping".into()))?;
    let deadline = Instant::now() + SECRET_TIMEOUT;
    loop {
        if ctx.stop.load(Ordering::SeqCst) {
            return Err(SecretError::Unavailable("the bot stopped".into()));
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(SecretError::Unavailable(
                "timed out waiting for secret resolution".into(),
            ));
        }
        match reply_rx.recv_timeout(left.min(Duration::from_millis(200))) {
            Ok(result) => return result,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => {
                return Err(SecretError::Unavailable("the bot stopped".into()));
            }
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

fn tool_schemas() -> Value {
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
    fn notifications_bate_event_validates_bounds_and_forwards_non_blocking() {
        let (tx, rx) = mpsc::channel();
        let bridge = BridgeHandle::start("b1".into(), 7, tx).unwrap();
        let port = bridge.port();
        let auth = match &bridge.connector().transport {
            Transport::Http { headers, .. } => headers["Authorization"].clone(),
            _ => panic!("expected http connector"),
        };

        // Valid event with source and explicit ts_ms is accepted (202) and forwarded to Core.
        let (status, _) = post_mcp(
            port,
            Some(&auth),
            &json!({
                "jsonrpc": "2.0",
                "method": "notifications/bate/event",
                "params": {
                    "topic": "build.status_1",
                    "source": "workplace-ci",
                    "payload": {"ok": true, "step": 3},
                    "ts_ms": 1_700_000_000_000u64
                }
            })
            .to_string(),
        );
        assert_eq!(status, 202);
        match rx.recv_timeout(Duration::from_secs(5)).unwrap() {
            Msg::McpBridgeEvent(ev) => {
                assert_eq!(ev.bot, "b1");
                assert_eq!(ev.generation, 7);
                assert_eq!(ev.topic, "build.status_1");
                assert_eq!(ev.source.as_deref(), Some("workplace-ci"));
                assert_eq!(ev.payload, json!({"ok": true, "step": 3}));
                assert_eq!(ev.ts_ms, 1_700_000_000_000);
            }
            _ => panic!("expected McpBridgeEvent"),
        }

        // Valid event without optional source or ts_ms defaults cleanly.
        let (status, _) = post_mcp(
            port,
            Some(&auth),
            &json!({
                "jsonrpc": "2.0",
                "method": "notifications/bate/event",
                "params": {"topic": "sync-ok", "payload": "done"}
            })
            .to_string(),
        );
        assert_eq!(status, 202);
        match rx.recv_timeout(Duration::from_secs(5)).unwrap() {
            Msg::McpBridgeEvent(ev) => {
                assert_eq!(ev.topic, "sync-ok");
                assert_eq!(ev.source, None);
                assert!(ev.ts_ms > 0);
            }
            _ => panic!("expected McpBridgeEvent"),
        }

        // Invalid topics are rejected with 400 and -32602.
        for bad_topic in [
            "",
            "Upper.Case",
            "bad/topic",
            "bad topic",
            &"t".repeat(MAX_EVENT_TOPIC + 1),
        ] {
            let (status, body) = post_mcp(
                port,
                Some(&auth),
                &json!({
                    "jsonrpc": "2.0",
                    "method": "notifications/bate/event",
                    "params": {"topic": bad_topic, "payload": {}}
                })
                .to_string(),
            );
            assert_eq!(status, 400, "topic {bad_topic:?}");
            let parsed: Value = serde_json::from_str(&body).unwrap();
            assert_eq!(parsed["error"]["code"], ERR_INVALID_PARAMS);
        }

        // Invalid source values are rejected.
        for bad_source in [json!(""), json!("bad\nsource"), json!(123)] {
            let (status, body) = post_mcp(
                port,
                Some(&auth),
                &json!({
                    "jsonrpc": "2.0",
                    "method": "notifications/bate/event",
                    "params": {"topic": "ok.topic", "source": bad_source, "payload": {}}
                })
                .to_string(),
            );
            assert_eq!(status, 400);
            let parsed: Value = serde_json::from_str(&body).unwrap();
            assert_eq!(parsed["error"]["code"], ERR_INVALID_PARAMS);
        }

        // Oversize payload (> 64 KiB) is rejected.
        let oversize = "a".repeat(MAX_EVENT_PAYLOAD_BYTES);
        let (status, body) = post_mcp(
            port,
            Some(&auth),
            &json!({
                "jsonrpc": "2.0",
                "method": "notifications/bate/event",
                "params": {"topic": "big.payload", "payload": {"blob": oversize}}
            })
            .to_string(),
        );
        assert_eq!(status, 400);
        let parsed: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(parsed["error"]["code"], ERR_INVALID_PARAMS);
        assert!(rx.try_recv().is_err());

        // Queue is bounded: filling MAX_PENDING_EVENTS without draining causes 429,
        // and draining releases capacity immediately.
        for i in 0..MAX_PENDING_EVENTS {
            let (status, _) = post_mcp(
                port,
                Some(&auth),
                &json!({
                    "jsonrpc": "2.0",
                    "method": "notifications/bate/event",
                    "params": {"topic": format!("burst.{i}"), "payload": i}
                })
                .to_string(),
            );
            assert_eq!(status, 202);
        }
        let (status, body) = post_mcp(
            port,
            Some(&auth),
            &json!({
                "jsonrpc": "2.0",
                "method": "notifications/bate/event",
                "params": {"topic": "burst.overflow", "payload": 1}
            })
            .to_string(),
        );
        assert_eq!(status, 429);
        let parsed: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(parsed["error"]["code"], ERR_SERVER);

        // Drain one event and confirm a new event is accepted.
        let drained = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        drop(drained);
        let (status, _) = post_mcp(
            port,
            Some(&auth),
            &json!({
                "jsonrpc": "2.0",
                "method": "notifications/bate/event",
                "params": {"topic": "burst.recovered", "payload": true}
            })
            .to_string(),
        );
        assert_eq!(status, 202);
        drop(bridge);
    }

    #[test]
    fn resolve_secret_enforces_bot_and_host_scope_without_leaking_values() {
        // Construct synthetic test values dynamically at runtime (no literal secrets in source).
        let alpha_val = ["synth", "alpha", "val", &format!("{}", 73 * 97)].join("-");
        let beta_val = ["synth", "beta", "val", &format!("{}", 89 * 53)].join("-");

        // Custom Debug must always redact the secret value.
        let dbg = format!("{:?}", ResolvedSecret::new(alpha_val.clone()));
        assert!(!dbg.contains(&alpha_val));
        assert_eq!(dbg, "ResolvedSecret([redacted])");

        let (tx, rx) = mpsc::channel();
        let bridge = BridgeHandle::start("bot-a".into(), 1, tx).unwrap();
        let port = bridge.port();
        let auth = match &bridge.connector().transport {
            Transport::Http { headers, .. } => headers["Authorization"].clone(),
            _ => panic!("expected http connector"),
        };

        let alpha_for_srv = alpha_val.clone();
        let beta_for_srv = beta_val.clone();
        let resolver = thread::spawn(move || {
            let entries = [
                ("bot-a", "svc_key", "api.example.com", alpha_for_srv),
                ("bot-b", "other_key", "api.example.com", beta_for_srv),
            ];
            for _ in 0..5 {
                let Msg::McpBridgeResolveSecret(req) =
                    rx.recv_timeout(Duration::from_secs(5)).unwrap()
                else {
                    panic!("expected McpBridgeResolveSecret");
                };
                assert_eq!(req.bot, "bot-a");
                let res = resolve_scoped_secret(
                    &req.bot,
                    &req.name,
                    &req.host,
                    |bot| -> Result<Vec<(String, String)>, ()> {
                        Ok(entries
                            .iter()
                            .filter(|(b, ..)| *b == bot)
                            .map(|(_, n, site, _)| ((*n).to_owned(), (*site).to_owned()))
                            .collect())
                    },
                    |bot, name| -> Result<Option<String>, ()> {
                        Ok(entries
                            .iter()
                            .find(|(b, n, ..)| *b == bot && *n == name)
                            .map(|(.., v)| v.clone()))
                    },
                );
                let _ = req.reply.send(res);
            }
        });

        // 1. Authorized bot + allowed host (case-insensitive) succeeds.
        let (status, body) = post_mcp(
            port,
            Some(&auth),
            &json!({
                "jsonrpc": "2.0",
                "id": 10,
                "method": "bate/resolve_secret",
                "params": {"name": "svc_key", "host": "API.Example.COM"}
            })
            .to_string(),
        );
        assert_eq!(status, 200);
        let parsed: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(parsed["result"]["name"], "svc_key");
        assert_eq!(parsed["result"]["host"], "api.example.com");
        assert_eq!(parsed["result"]["value"], alpha_val);

        // 2. Cross-bot secret name fails closed with -32003 and leaks no secret.
        let (status, body) = post_mcp(
            port,
            Some(&auth),
            &json!({
                "jsonrpc": "2.0",
                "id": 11,
                "method": "bate/resolve_secret",
                "params": {"name": "other_key", "host": "api.example.com"}
            })
            .to_string(),
        );
        assert_eq!(status, 200);
        assert!(!body.contains(&beta_val));
        assert!(!body.contains(&alpha_val));
        let parsed: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(parsed["error"]["code"], ERR_FORBIDDEN);

        // 3. Out-of-scope host and subdomain both fail closed with -32003.
        for bad_host in ["evil.example.com", "sub.api.example.com"] {
            let (status, body) = post_mcp(
                port,
                Some(&auth),
                &json!({
                    "jsonrpc": "2.0",
                    "id": 12,
                    "method": "bate/resolve_secret",
                    "params": {"name": "svc_key", "host": bad_host}
                })
                .to_string(),
            );
            assert_eq!(status, 200);
            assert!(!body.contains(&alpha_val));
            let parsed: Value = serde_json::from_str(&body).unwrap();
            assert_eq!(parsed["error"]["code"], ERR_FORBIDDEN);
        }

        // 4. Unknown secret name fails closed with -32003.
        let (status, body) = post_mcp(
            port,
            Some(&auth),
            &json!({
                "jsonrpc": "2.0",
                "id": 13,
                "method": "bate/resolve_secret",
                "params": {"name": "missing_key", "host": "api.example.com"}
            })
            .to_string(),
        );
        assert_eq!(status, 200);
        let parsed: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(parsed["error"]["code"], ERR_FORBIDDEN);

        // 5. Caller-supplied `bot` parameter is immediately refused fail-closed (-32003)
        // without even consulting the store.
        let (status, body) = post_mcp(
            port,
            Some(&auth),
            &json!({
                "jsonrpc": "2.0",
                "id": 14,
                "method": "bate/resolve_secret",
                "params": {"bot": "bot-b", "name": "other_key", "host": "api.example.com"}
            })
            .to_string(),
        );
        assert_eq!(status, 200);
        assert!(!body.contains(&beta_val));
        let parsed: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(parsed["error"]["code"], ERR_FORBIDDEN);

        // 6. Invalid secret name or invalid host is rejected with -32602.
        for params in [
            json!({"name": "bad name", "host": "api.example.com"}),
            json!({"name": "svc_key", "host": "file:///etc/hosts"}),
        ] {
            let (status, body) = post_mcp(
                port,
                Some(&auth),
                &json!({
                    "jsonrpc": "2.0",
                    "id": 15,
                    "method": "bate/resolve_secret",
                    "params": params
                })
                .to_string(),
            );
            assert_eq!(status, 200);
            let parsed: Value = serde_json::from_str(&body).unwrap();
            assert_eq!(parsed["error"]["code"], ERR_INVALID_PARAMS);
        }

        resolver.join().unwrap();
        drop(bridge);
    }
}
