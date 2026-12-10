//! External standard MCP stdio server (`appd mcp serve --bot <id> [--mode all|browser|memory|desktop]`).
//!
//! Speaks line-delimited JSON-RPC 2.0 over stdin/stdout and forwards `tools/list` and `tools/call`
//! over the local `appd.sock` Unix socket to the running Bate service so every call passes through
//! `Core`'s permission rules, `Needs you` approval cards, pause/token limits, transcript audit
//! trail, and secret scrubbing.

use std::io::{self, BufRead, BufReader, Write};

use proto::MAX_WINDOW_FRAME;
use serde_json::{Map, Value, json};

use crate::cli::{RpcError, SocketClient};
use crate::mcp_bridge::{McpMode, tool_schemas_for};

const PROTOCOL_VERSION: &str = "2025-03-26";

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
    fn call_tool(
        &mut self,
        mode: McpMode,
        tool: &str,
        arguments: Map<String, Value>,
    ) -> Result<String, McpCallError>;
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
    ) -> Result<String, McpCallError> {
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
                    Ok(output)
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

/// Runs the stdio MCP server against the local Bate service until stdin closes.
pub fn run(bot: String, mode: McpMode) -> io::Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut backend = DaemonBackend::new(bot);
    serve_stdio(
        BufReader::new(stdin.lock()),
        stdout.lock(),
        mode,
        &mut backend,
    )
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
        if let Some(reply) = handle_line(trimmed, mode, backend) {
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
pub fn handle_line<B: McpBackend>(line: &str, mode: McpMode, backend: &mut B) -> Option<Value> {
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
        "tools/call" => handle_tool_call(id, &params, mode, backend),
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
    match backend.call_tool(mode, name, arguments) {
        Ok(text) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "content": [{"type": "text", "text": text}],
                "isError": false
            }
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
        ) -> Result<String, McpCallError> {
            self.calls.push((mode, tool.to_owned(), arguments));
            match &self.response {
                Ok(s) => Ok(s.clone()),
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
}
