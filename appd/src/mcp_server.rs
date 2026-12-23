//! External standard MCP stdio server (`appd mcp serve --bot <id> [--mode all|browser|memory|desktop]`).
//!
//! Speaks line-delimited JSON-RPC 2.0 over stdin/stdout and forwards `tools/list` and `tools/call`
//! over the local `appd.sock` Unix socket to the running Bate service so every call passes through
//! `Core`'s permission rules, `Needs you` approval cards, pause/token limits, transcript audit
//! trail, and secret scrubbing.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

use proto::MAX_WINDOW_FRAME;
use serde_json::{Map, Value, json};

use crate::cli::{RpcError, SocketClient};
use crate::mcp_bridge::{BRIDGE_TOKEN_ENV, BRIDGE_URL_ENV, McpMode, tool_schemas_for};

const PROTOCOL_VERSION: &str = "2025-03-26";
const BRIDGE_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const BRIDGE_IO_TIMEOUT: Duration = Duration::from_secs(185);
const MAX_BRIDGE_HEAD: u64 = 16 * 1024;

/// Errors produced when forwarding an MCP call to the local Bate service.
#[derive(Debug, PartialEq, Eq)]
pub enum McpCallError {
    /// Tool execution failed, was denied by permissions, or was denied by the user.
    Tool(String),
    /// The local Bate service was unreachable or broke the protocol.
    Transport(String),
}

/// Backend used by [`serve_stdio`] so unit tests can exercise JSON-RPC framing and mode filtering
/// without starting a service, while production connects over `appd.sock`.
pub trait McpBackend {
    fn list_tools(&mut self, mode: McpMode) -> Result<Value, String>;
    /// The `content` blocks of the tool's answer. While the call is under way, what the service
    /// says of it is given to `relay`, under the caller's `progress` token.
    fn call_tool(
        &mut self,
        mode: McpMode,
        tool: &str,
        arguments: Map<String, Value>,
        progress: Option<&Value>,
        relay: &mut dyn FnMut(&Value),
    ) -> Result<Value, McpCallError>;
}

fn text_content(text: String) -> Value {
    json!([{"type": "text", "text": text}])
}

/// Live backend forwarding MCP requests over `appd.sock` to the running Bate service.
pub struct DaemonBackend {
    bot_spec: String,
    bot_id: Option<String>,
    client: Option<SocketClient>,
}

impl DaemonBackend {
    pub fn new(bot_spec: String) -> Self {
        Self {
            bot_spec,
            bot_id: None,
            client: None,
        }
    }

    fn ensure_connected(&mut self) -> Result<(&mut SocketClient, String), String> {
        if self.client.is_none() {
            let mut client = SocketClient::connect()
                .map_err(|e| format!("could not connect to Bate service ({}): {e}", e.kind()))?;
            let resolved = client.resolve_bot(&self.bot_spec)?;
            self.bot_id = Some(resolved);
            self.client = Some(client);
        }
        let bot_id = self
            .bot_id
            .clone()
            .ok_or_else(|| "bot could not be resolved".to_owned())?;
        let client = self.client.as_mut().expect("connected above");
        Ok((client, bot_id))
    }

    fn reset(&mut self) {
        self.client = None;
        self.bot_id = None;
    }
}

impl McpBackend for DaemonBackend {
    fn list_tools(&mut self, mode: McpMode) -> Result<Value, String> {
        let (client, bot_id) = match self.ensure_connected() {
            Ok(pair) => pair,
            Err(e) => {
                self.reset();
                return Err(e);
            }
        };
        let mut fields = Map::new();
        fields.insert("bot".into(), Value::String(bot_id));
        fields.insert("mode".into(), Value::String(mode.as_str().into()));
        match client.request("mcp_tools", fields, None) {
            Ok(data) => Ok(data
                .get("tools")
                .cloned()
                .unwrap_or_else(|| tool_schemas_for(mode))),
            Err(RpcError::Io(e)) => {
                self.reset();
                Err(format!("Bate service connection closed: {e}"))
            }
            Err(RpcError::Timeout) => {
                self.reset();
                Err("timed out talking to Bate service".into())
            }
            Err(RpcError::Remote(error)) => Err(error),
        }
    }

    fn call_tool(
        &mut self,
        mode: McpMode,
        tool: &str,
        arguments: Map<String, Value>,
        _progress: Option<&Value>,
        _relay: &mut dyn FnMut(&Value),
    ) -> Result<Value, McpCallError> {
        let (client, bot_id) = match self.ensure_connected() {
            Ok(pair) => pair,
            Err(e) => {
                self.reset();
                return Err(McpCallError::Transport(e));
            }
        };
        let mut fields = Map::new();
        fields.insert("bot".into(), Value::String(bot_id));
        fields.insert("mode".into(), Value::String(mode.as_str().into()));
        fields.insert("tool".into(), Value::String(tool.to_owned()));
        fields.insert("arguments".into(), Value::Object(arguments));
        match client.request("mcp_call", fields, None) {
            Ok(data) => {
                let output = data
                    .get("output")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let is_error = data
                    .get("isError")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if is_error {
                    Err(McpCallError::Tool(output))
                } else {
                    Ok(text_content(output))
                }
            }
            Err(RpcError::Remote(error)) => Err(McpCallError::Tool(error)),
            Err(RpcError::Io(e)) => {
                self.reset();
                Err(McpCallError::Transport(format!(
                    "Bate service connection closed: {e}"
                )))
            }
            Err(RpcError::Timeout) => {
                self.reset();
                Err(McpCallError::Transport(
                    "timed out waiting for Bate service".into(),
                ))
            }
        }
    }
}

/// Validates that `url` strictly targets the per-session loopback HTTP bridge
/// (`http://127.0.0.1:<port>/mcp`) and returns its port. Rejects all other hosts, schemes,
/// paths, queries, or control characters fail-closed so the bearer token can never leave loopback.
fn parse_loopback_bridge_port(url: &str) -> Result<u16, String> {
    let trimmed = url.trim();
    let Some(rest) = trimmed.strip_prefix("http://127.0.0.1:") else {
        return Err("bridge URL must use http://127.0.0.1:<port>/mcp".into());
    };
    let Some(port_str) = rest.strip_suffix("/mcp") else {
        return Err("bridge URL must end with /mcp".into());
    };
    if port_str.is_empty() || !port_str.bytes().all(|b| b.is_ascii_digit()) {
        return Err("bridge URL has invalid port".into());
    }
    let port: u16 = port_str
        .parse()
        .map_err(|_| "bridge URL port out of range".to_owned())?;
    if port == 0 {
        return Err("bridge URL port must be non-zero".into());
    }
    Ok(port)
}

/// Loopback HTTP MCP bridge backend used when `appd mcp serve` runs inside a bot's sandbox
/// (`BATE_MCP_BRIDGE_URL` + `BATE_MCP_BRIDGE_TOKEN`). Never touches `appd.sock` or Keychain and
/// connects directly to `127.0.0.1:<port>` so `HTTP_PROXY` cannot redirect or intercept it.
pub struct BridgeBackend {
    port: u16,
    token: String,
    next_id: u64,
}

impl BridgeBackend {
    pub fn new(url: &str, token: String) -> Result<Self, String> {
        let port = parse_loopback_bridge_port(url)?;
        if token.is_empty() || token.chars().any(char::is_control) {
            return Err("bridge token must be a non-empty single-line token".into());
        }
        Ok(Self {
            port,
            token,
            next_id: 1,
        })
    }

    /// One request to the bridge. An answer that comes as an event stream is read as it comes:
    /// each notification goes to `relay`, and the wait between two is bounded, not the whole.
    fn rpc(
        &mut self,
        method: &str,
        params: Value,
        relay: &mut dyn FnMut(&Value),
    ) -> Result<Value, String> {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        let body = serde_json::to_vec(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        }))
        .map_err(|e| format!("failed to serialize MCP request: {e}"))?;

        let addr = SocketAddr::from(([127, 0, 0, 1], self.port));
        let mut stream = TcpStream::connect_timeout(&addr, BRIDGE_CONNECT_TIMEOUT)
            .map_err(|e| format!("could not connect to Bate MCP bridge: {e}"))?;
        let _ = stream.set_read_timeout(Some(BRIDGE_IO_TIMEOUT));
        let _ = stream.set_write_timeout(Some(BRIDGE_CONNECT_TIMEOUT));

        let head = format!(
            "POST /mcp HTTP/1.1\r\n\
             Host: 127.0.0.1:{}\r\n\
             Authorization: Bearer {}\r\n\
             Content-Type: application/json\r\n\
             Accept: application/json, text/event-stream\r\n\
             Content-Length: {}\r\n\
             Connection: close\r\n\r\n",
            self.port,
            self.token,
            body.len()
        );
        stream
            .write_all(head.as_bytes())
            .and_then(|()| stream.write_all(&body))
            .and_then(|()| stream.flush())
            .map_err(|e| format!("failed writing to Bate MCP bridge: {e}"))?;

        let mut reader = BufReader::new(stream.take(MAX_BRIDGE_HEAD));
        let mut status_line = String::new();
        let n = reader
            .read_line(&mut status_line)
            .map_err(|e| format!("failed reading bridge response: {e}"))?;
        if n == 0 {
            return Err("Bate MCP bridge closed connection".into());
        }
        let status: u16 = status_line
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| "invalid HTTP status from Bate MCP bridge".to_owned())?;

        let mut content_length: Option<usize> = None;
        let mut events = false;
        loop {
            let mut line = String::new();
            let n = reader
                .read_line(&mut line)
                .map_err(|e| format!("failed reading bridge headers: {e}"))?;
            if n == 0 || line == "\r\n" || line == "\n" {
                break;
            }
            if let Some((name, value)) = line.split_once(':')
                && name.trim().eq_ignore_ascii_case("content-length")
            {
                let len: usize = value
                    .trim()
                    .parse()
                    .map_err(|_| "invalid Content-Length from Bate MCP bridge".to_owned())?;
                if len > MAX_WINDOW_FRAME {
                    return Err("Bate MCP bridge response exceeded maximum size".into());
                }
                content_length = Some(len);
            }
            if let Some((name, value)) = line.split_once(':')
                && name.trim().eq_ignore_ascii_case("content-type")
            {
                events = value.trim().starts_with("text/event-stream");
            }
        }

        let buf_tail = reader.buffer().to_vec();
        let raw_stream = reader.into_inner().into_inner();
        if events && status == 200 {
            let mut reader = BufReader::new(io::Cursor::new(buf_tail).chain(raw_stream));
            return read_events(&mut reader, relay);
        }
        let mut resp_body = Vec::new();
        if let Some(len) = content_length {
            let take_buf = buf_tail.len().min(len);
            resp_body.extend_from_slice(&buf_tail[..take_buf]);
            let remaining = len.saturating_sub(resp_body.len());
            if remaining > 0 {
                let mut rest = vec![0u8; remaining];
                raw_stream
                    .take(remaining as u64)
                    .read_exact(&mut rest)
                    .map_err(|e| format!("truncated bridge response: {e}"))?;
                resp_body.extend_from_slice(&rest);
            }
        } else {
            resp_body.extend_from_slice(&buf_tail);
            let room = MAX_WINDOW_FRAME.saturating_sub(resp_body.len());
            raw_stream
                .take(room as u64 + 1)
                .read_to_end(&mut resp_body)
                .map_err(|e| format!("failed reading bridge body: {e}"))?;
            if resp_body.len() > MAX_WINDOW_FRAME {
                return Err("Bate MCP bridge response exceeded maximum size".into());
            }
        }

        if status != 200 {
            return Err(format!("Bate MCP bridge returned HTTP {status}"));
        }
        serde_json::from_slice(&resp_body)
            .map_err(|e| format!("invalid JSON from Bate MCP bridge: {e}"))
    }
}

impl McpBackend for BridgeBackend {
    fn list_tools(&mut self, mode: McpMode) -> Result<Value, String> {
        let reply = self.rpc("tools/list", json!({}), &mut |_| {})?;
        if let Some(err) = reply.get("error") {
            let msg = err
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("bridge tools/list error");
            return Err(msg.to_owned());
        }
        let tools = reply
            .pointer("/result/tools")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let filtered: Vec<Value> = tools
            .into_iter()
            .filter(|t| {
                t.get("name")
                    .and_then(Value::as_str)
                    .is_some_and(|name| mode.allows(name))
            })
            .collect();
        Ok(Value::Array(filtered))
    }

    fn call_tool(
        &mut self,
        mode: McpMode,
        tool: &str,
        arguments: Map<String, Value>,
        progress: Option<&Value>,
        relay: &mut dyn FnMut(&Value),
    ) -> Result<Value, McpCallError> {
        if !mode.allows(tool) {
            return Err(McpCallError::Tool(format!(
                "tool `{tool}` is not available in `{}` mode",
                mode.as_str()
            )));
        }
        let mut params = json!({"name": tool, "arguments": Value::Object(arguments)});
        if let Some(token) = progress {
            params["_meta"] = json!({"progressToken": token});
        }
        let reply = self
            .rpc("tools/call", params, relay)
            .map_err(McpCallError::Transport)?;
        if let Some(err) = reply.get("error") {
            let msg = err
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("bridge tool error");
            return Err(McpCallError::Transport(msg.to_owned()));
        }
        let result = reply.get("result").unwrap_or(&Value::Null);
        let content = result.get("content").cloned().unwrap_or_else(|| json!([]));
        let is_error = result
            .get("isError")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if is_error {
            let text = content
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|item| item["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n");
            Err(McpCallError::Tool(text))
        } else {
            Ok(content)
        }
    }
}

/// The answer of an event stream: the message with no `method`, after every one with.
fn read_events(reader: &mut impl BufRead, relay: &mut dyn FnMut(&Value)) -> Result<Value, String> {
    let mut line = String::new();
    loop {
        line.clear();
        let read = reader
            .take(MAX_WINDOW_FRAME as u64)
            .read_line(&mut line)
            .map_err(|e| format!("failed reading bridge body: {e}"))?;
        if read == 0 {
            return Err("Bate MCP bridge closed connection".into());
        }
        let Some(data) = line.strip_prefix("data: ") else {
            continue;
        };
        let message: Value = serde_json::from_str(data.trim_end())
            .map_err(|e| format!("invalid JSON from Bate MCP bridge: {e}"))?;
        if message.get("method").is_none() {
            return Ok(message);
        }
        relay(&message);
    }
}

/// Runs the stdio MCP server against the per-session loopback bridge (when `BATE_MCP_BRIDGE_URL`
/// and `BATE_MCP_BRIDGE_TOKEN` are set) or else the local Bate service socket until stdin closes.
pub fn run(bot: String, mode: McpMode) -> io::Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let bridge_url = std::env::var(BRIDGE_URL_ENV).ok().filter(|s| !s.is_empty());
    let bridge_token = std::env::var(BRIDGE_TOKEN_ENV)
        .ok()
        .filter(|s| !s.is_empty());
    match (bridge_url, bridge_token) {
        (Some(url), Some(token)) => {
            let mut backend = BridgeBackend::new(&url, token)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
            serve_stdio(
                BufReader::new(stdin.lock()),
                stdout.lock(),
                mode,
                &mut backend,
            )
        }
        (Some(_), None) | (None, Some(_)) => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("both {BRIDGE_URL_ENV} and {BRIDGE_TOKEN_ENV} must be set together"),
        )),
        (None, None) => {
            let mut backend = DaemonBackend::new(bot);
            serve_stdio(
                BufReader::new(stdin.lock()),
                stdout.lock(),
                mode,
                &mut backend,
            )
        }
    }
}

/// Processes line-delimited JSON-RPC 2.0 MCP requests from `input` and writes replies to `output`.
pub fn serve_stdio<R: BufRead, W: Write, B: McpBackend>(
    mut input: R,
    mut output: W,
    mode: McpMode,
    backend: &mut B,
) -> io::Result<()> {
    let mut raw = Vec::new();
    loop {
        raw.clear();
        let read = read_bounded_line(&mut input, MAX_WINDOW_FRAME, &mut raw)?;
        match read {
            LineRead::Eof => break,
            LineRead::TooLong => {
                write_reply(
                    &mut output,
                    &json!({
                        "jsonrpc": "2.0",
                        "id": Value::Null,
                        "error": {"code": -32600, "message": "request line exceeds maximum size"}
                    }),
                )?;
                continue;
            }
            LineRead::Line => {}
        }
        let trimmed = match std::str::from_utf8(&raw) {
            Ok(s) => s.trim(),
            Err(_) => {
                write_reply(
                    &mut output,
                    &json!({
                        "jsonrpc": "2.0",
                        "id": Value::Null,
                        "error": {"code": -32700, "message": "parse error: invalid UTF-8"}
                    }),
                )?;
                continue;
            }
        };
        if trimmed.is_empty() {
            continue;
        }
        let mut relay = |message: &Value| {
            // A client that left is found when the answer is written.
            let _ = write_reply(&mut output, message);
        };
        let reply = handle_line(trimmed, mode, backend, &mut relay);
        if let Some(reply) = reply {
            write_reply(&mut output, &reply)?;
        }
    }
    Ok(())
}

enum LineRead {
    Line,
    Eof,
    TooLong,
}

/// Reads one newline-delimited line up to `limit` bytes. If a line exceeds `limit`, discards the
/// remainder of that line so the reader stays aligned on the next newline.
fn read_bounded_line<R: BufRead>(
    input: &mut R,
    limit: usize,
    buf: &mut Vec<u8>,
) -> io::Result<LineRead> {
    let mut too_long = false;
    let mut saw_any = false;
    loop {
        let chunk = input.fill_buf()?;
        if chunk.is_empty() {
            return Ok(if !saw_any {
                LineRead::Eof
            } else if too_long {
                LineRead::TooLong
            } else {
                LineRead::Line
            });
        }
        saw_any = true;
        let nl = chunk.iter().position(|&b| b == b'\n');
        let take = nl.unwrap_or(chunk.len());
        if !too_long {
            if buf.len() + take > limit {
                too_long = true;
                buf.clear();
            } else {
                buf.extend_from_slice(&chunk[..take]);
            }
        }
        if let Some(pos) = nl {
            input.consume(pos + 1);
            return Ok(if too_long {
                LineRead::TooLong
            } else {
                LineRead::Line
            });
        }
        input.consume(take);
    }
}

fn write_reply<W: Write>(output: &mut W, reply: &Value) -> io::Result<()> {
    serde_json::to_writer(&mut *output, reply)?;
    output.write_all(b"\n")?;
    output.flush()
}

/// Handles one JSON-RPC 2.0 MCP message. Returns `None` for notifications that require no reply.
pub fn handle_line<B: McpBackend>(
    line: &str,
    mode: McpMode,
    backend: &mut B,
    relay: &mut dyn FnMut(&Value),
) -> Option<Value> {
    let msg: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(_) => {
            return Some(json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": {"code": -32700, "message": "parse error"}
            }));
        }
    };
    let Some(obj) = msg.as_object() else {
        return Some(json!({
            "jsonrpc": "2.0",
            "id": Value::Null,
            "error": {"code": -32600, "message": "invalid request"}
        }));
    };
    let id = obj.get("id").cloned();
    if obj.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Some(json!({
            "jsonrpc": "2.0",
            "id": id.unwrap_or(Value::Null),
            "error": {"code": -32600, "message": "invalid request: jsonrpc must be \"2.0\""}
        }));
    }
    let Some(method) = obj.get("method").and_then(Value::as_str) else {
        return Some(json!({
            "jsonrpc": "2.0",
            "id": id.unwrap_or(Value::Null),
            "error": {"code": -32600, "message": "invalid request: missing method"}
        }));
    };
    // JSON-RPC notifications (no id, or MCP notifications/*) produce no response.
    if id.is_none() || method.starts_with("notifications/") {
        return None;
    }
    let id = id.unwrap_or(Value::Null);
    let params = obj.get("params").cloned().unwrap_or(Value::Null);

    let reply = match method {
        "initialize" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {"tools": {}},
                "serverInfo": {
                    "name": "bate",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }
        }),
        "ping" => json!({"jsonrpc": "2.0", "id": id, "result": {}}),
        "tools/list" => match backend.list_tools(mode) {
            Ok(tools) => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {"tools": tools}
            }),
            Err(err) => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": {"code": -32603, "message": err}
            }),
        },
        "tools/call" => handle_tool_call(id, &params, mode, backend, relay),
        _ => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {"code": -32601, "message": format!("unknown method `{method}`")}
        }),
    };
    Some(reply)
}

fn handle_tool_call<B: McpBackend>(
    id: Value,
    params: &Value,
    mode: McpMode,
    backend: &mut B,
    relay: &mut dyn FnMut(&Value),
) -> Value {
    let Some(obj) = params.as_object() else {
        return json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {"code": -32602, "message": "params must be a JSON object"}
        });
    };
    let name = obj
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if name.is_empty() {
        return json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {"code": -32602, "message": "missing tool name"}
        });
    }
    let arguments = match obj.get("arguments") {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(map)) => map.clone(),
        Some(_) => {
            return json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": {"code": -32602, "message": "`arguments` must be a JSON object"}
            });
        }
    };
    if !mode.allows(name) {
        return json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {
                "code": -32602,
                "message": format!("tool `{name}` is not available in `{}` mode", mode.as_str())
            }
        });
    }
    let progress = obj.get("_meta").and_then(|meta| meta.get("progressToken"));
    match backend.call_tool(mode, name, arguments, progress, relay) {
        Ok(content) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {"content": content, "isError": false}
        }),
        Err(McpCallError::Tool(err)) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "content": [{"type": "text", "text": err}],
                "isError": true
            }
        }),
        Err(McpCallError::Transport(err)) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {"code": -32603, "message": err}
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    struct FakeBackend {
        calls: Vec<(McpMode, String, Map<String, Value>)>,
        response: Result<String, McpCallError>,
    }

    impl FakeBackend {
        fn ok(text: &str) -> Self {
            Self {
                calls: Vec::new(),
                response: Ok(text.to_owned()),
            }
        }

        fn err(err: McpCallError) -> Self {
            Self {
                calls: Vec::new(),
                response: Err(err),
            }
        }
    }

    impl McpBackend for FakeBackend {
        fn list_tools(&mut self, mode: McpMode) -> Result<Value, String> {
            Ok(tool_schemas_for(mode))
        }

        fn call_tool(
            &mut self,
            mode: McpMode,
            tool: &str,
            arguments: Map<String, Value>,
            _progress: Option<&Value>,
            _relay: &mut dyn FnMut(&Value),
        ) -> Result<Value, McpCallError> {
            self.calls.push((mode, tool.to_owned(), arguments));
            match &self.response {
                Ok(s) => Ok(text_content(s.clone())),
                Err(McpCallError::Tool(s)) => Err(McpCallError::Tool(s.clone())),
                Err(McpCallError::Transport(s)) => Err(McpCallError::Transport(s.clone())),
            }
        }
    }

    fn run_session(lines: &[&str], mode: McpMode, backend: &mut FakeBackend) -> Vec<Value> {
        let input = format!("{}\n", lines.join("\n"));
        let mut out = Vec::new();
        serve_stdio(Cursor::new(input), &mut out, mode, backend).unwrap();
        let text = String::from_utf8(out).unwrap();
        text.lines()
            .filter(|l| !l.is_empty())
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    #[test]
    fn initialize_notification_ping_and_tools_list() {
        let mut backend = FakeBackend::ok("ok");
        let replies = run_session(
            &[
                r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
                r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
                r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#,
                r#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#,
            ],
            McpMode::All,
            &mut backend,
        );
        assert_eq!(replies.len(), 3, "notification must produce no reply");
        assert_eq!(replies[0]["id"], 1);
        assert_eq!(replies[0]["result"]["protocolVersion"], PROTOCOL_VERSION);
        assert_eq!(replies[0]["result"]["serverInfo"]["name"], "bate");
        assert!(replies[0]["result"]["capabilities"]["tools"].is_object());
        assert_eq!(replies[1]["id"], 2);
        assert_eq!(replies[1]["result"], json!({}));
        let expected_schemas = crate::mcp_bridge::tool_schemas();
        let expected_names: Vec<&str> = expected_schemas
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        let names: Vec<&str> = replies[2]["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, expected_names);
        assert!(names.contains(&"memory_list"));
        assert!(names.contains(&"memory_read"));
        assert!(names.contains(&"memory_write"));
        assert!(names.contains(&"browser"));
        assert!(names.contains(&"desktop"));
        assert!(names.contains(&"apple"));
        assert!(names.contains(&"list_surfaces"));
        assert!(names.contains(&"read_surface"));
        assert!(names.contains(&"list_peers"));
        assert!(names.contains(&"message_bot"));
    }

    #[test]
    fn tools_list_and_call_respect_mode_filter() {
        let all_schemas = crate::mcp_bridge::tool_schemas();
        let all_names: Vec<&str> = all_schemas
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();

        for (mode, required_tools) in [
            (McpMode::Browser, vec!["browser"]),
            (
                McpMode::Memory,
                vec!["memory_list", "memory_read", "memory_write"],
            ),
            (McpMode::Desktop, vec!["desktop"]),
        ] {
            let expected: Vec<&str> = all_names
                .iter()
                .copied()
                .filter(|name| mode.allows(name))
                .collect();
            let mut backend = FakeBackend::ok("ok");
            let replies = run_session(
                &[r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#],
                mode,
                &mut backend,
            );
            let names: Vec<&str> = replies[0]["result"]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| t["name"].as_str().unwrap())
                .collect();
            assert_eq!(names, expected);
            for required in required_tools {
                assert!(
                    names.contains(&required),
                    "mode `{}` should include `{required}`",
                    mode.as_str()
                );
            }
            assert!(names.iter().all(|name| mode.allows(name)));
        }

        // Calling a tool outside `--mode memory` is rejected before reaching the backend.
        let mut backend = FakeBackend::ok("should not run");
        let replies = run_session(
            &[
                r#"{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"browser","arguments":{"action":"look"}}}"#,
            ],
            McpMode::Memory,
            &mut backend,
        );
        assert_eq!(replies[0]["error"]["code"], -32602);
        assert!(backend.calls.is_empty());

        // `--mode browser` allows `browser_vault_fill` and blocks non-browser tools like `bot_send`.
        let mut backend = FakeBackend::ok("filled");
        let replies = run_session(
            &[
                r#"{"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"browser_vault_fill","arguments":{}}}"#,
                r#"{"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":"bot_send","arguments":{}}}"#,
            ],
            McpMode::Browser,
            &mut backend,
        );
        assert_eq!(replies[0]["result"]["isError"], false);
        assert_eq!(replies[0]["result"]["content"][0]["text"], "filled");
        assert_eq!(replies[1]["error"]["code"], -32602);
        assert_eq!(backend.calls.len(), 1);
        assert_eq!(backend.calls[0].1, "browser_vault_fill");
    }

    #[test]
    fn jsonrpc_errors_and_tool_error_mapping() {
        let mut backend = FakeBackend::err(McpCallError::Tool("denied by user".into()));
        let replies = run_session(
            &[
                "{not valid json",
                r#"{"jsonrpc":"1.0","id":1,"method":"ping"}"#,
                r#"{"jsonrpc":"2.0","id":2,"method":"unknown/method"}"#,
                r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{}}"#,
                r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"memory_list","arguments":"bad"}}"#,
                r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"memory_list","arguments":{}}}"#,
            ],
            McpMode::All,
            &mut backend,
        );
        assert_eq!(replies[0]["error"]["code"], -32700);
        assert_eq!(replies[1]["error"]["code"], -32600);
        assert_eq!(replies[2]["error"]["code"], -32601);
        assert_eq!(replies[3]["error"]["code"], -32602);
        assert_eq!(replies[4]["error"]["code"], -32602);
        assert_eq!(replies[5]["result"]["isError"], true);
        assert_eq!(replies[5]["result"]["content"][0]["text"], "denied by user");
    }

    #[test]
    fn loopback_bridge_url_validation_fails_closed() {
        assert_eq!(
            parse_loopback_bridge_port("http://127.0.0.1:41234/mcp"),
            Ok(41234)
        );
        for bad in [
            "",
            "https://127.0.0.1:41234/mcp",
            "http://localhost:41234/mcp",
            "http://example.com:41234/mcp",
            "http://127.0.0.1:0/mcp",
            "http://127.0.0.1:41234/other",
            "http://127.0.0.1:41234/mcp?foo=bar",
            "http://127.0.0.1:notaport/mcp",
            "http://127.0.0.1:41234/mcp\r\nX-Injected: 1",
        ] {
            assert!(
                parse_loopback_bridge_port(bad).is_err(),
                "expected invalid bridge URL: {bad:?}"
            );
        }
    }

    #[test]
    fn bridge_backend_forwards_tools_list_and_call_over_loopback_bridge() {
        use crate::core::Msg;
        use crate::mcp_bridge::BridgeHandle;
        use std::path::PathBuf;
        use std::sync::mpsc;
        use std::thread;

        let (tx, rx) = mpsc::channel();
        let handle = BridgeHandle::start_stdio(
            "b1".into(),
            1,
            tx,
            PathBuf::from("/usr/bin/true"),
            McpMode::Memory,
        )
        .unwrap();
        let connector = handle.connector();
        let proto::connectors::Transport::Stdio { command, args, env } = connector.transport else {
            panic!("expected stdio connector for BridgeHandle::start_stdio");
        };
        assert_eq!(command, "/usr/bin/true");
        assert_eq!(
            args,
            vec!["mcp", "serve", "--bot", "b1", "--mode", "memory"]
        );
        let url = env.get(BRIDGE_URL_ENV).unwrap().clone();
        let token = env.get(BRIDGE_TOKEN_ENV).unwrap().clone();

        let core = thread::spawn(move || {
            let Msg::McpBridgeCall(call) = rx.recv().unwrap() else {
                panic!("expected McpBridgeCall");
            };
            assert_eq!(call.bot, "b1");
            assert_eq!(call.tool, "memory_list");
            let _ = call.reply.send(Ok("brief.md".into()));
        });

        let mut backend = BridgeBackend::new(&url, token).unwrap();
        let tools = backend.list_tools(McpMode::Memory).unwrap();
        let names: Vec<&str> = tools
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert!(names.contains(&"memory_list"));
        assert!(!names.contains(&"browser"));

        let out = backend
            .call_tool(
                McpMode::Memory,
                "memory_list",
                Map::new(),
                None,
                &mut |_| {},
            )
            .unwrap();
        assert_eq!(out, text_content("brief.md".into()));

        let blocked = backend.call_tool(McpMode::Memory, "browser", Map::new(), None, &mut |_| {});
        assert!(matches!(blocked, Err(McpCallError::Tool(_))));

        core.join().unwrap();
        drop(handle);
    }
}
