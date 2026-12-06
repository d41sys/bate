//! `appd mcp --bot <id>`: local stdio MCP sidecar allowing external CLIs/agents (Claude Code,
//! Codex, Antigravity) to safely borrow a Bate bot's sandboxed browser, memory, Apple apps,
//! desktop helper, and tools through Bate's `appd` daemon permissions, approvals, secret vault,
//! spend cap, and audit log.

use crate::paths;
use proto::{MAX_EVENT_FRAME, MAX_WINDOW_FRAME, WINDOW_PROTOCOL};
use serde_json::{Map, Value, json};
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;

struct DaemonClient {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
    buf: Vec<u8>,
    next_id: u64,
}

impl DaemonClient {
    fn connect() -> io::Result<Self> {
        let sock = paths::socket();
        let stream = UnixStream::connect(&sock).map_err(|e| {
            io::Error::new(
                e.kind(),
                format!("cannot connect to appd at {}: {e}", sock.display()),
            )
        })?;
        let writer = stream.try_clone()?;
        let mut client = Self {
            reader: BufReader::new(stream),
            writer,
            buf: Vec::new(),
            next_id: 1,
        };
        // Read server greeting `{"type":"hello",...}`
        let hello: Option<Value> = proto::read_frame(&mut client.reader, MAX_EVENT_FRAME, &mut client.buf)?;
        if hello.as_ref().and_then(|v| v["type"].as_str()) != Some("hello") {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "appd did not send hello greeting",
            ));
        }
        client.request("hello", json!({"protocol": WINDOW_PROTOCOL}))?;
        Ok(client)
    }

    fn request(&mut self, command: &str, mut fields: Value) -> io::Result<Value> {
        let id = format!("mcp-cli-{}", self.next_id);
        self.next_id += 1;
        let obj = fields
            .as_object_mut()
            .expect("fields must be a JSON object");
        obj.insert("id".into(), json!(id));
        obj.insert("type".into(), json!(command));
        proto::write_frame(&mut self.writer, &fields, MAX_WINDOW_FRAME)?;
        loop {
            let Some(frame) =
                proto::read_frame::<Value>(&mut self.reader, MAX_EVENT_FRAME, &mut self.buf)?
            else {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "appd closed the connection",
                ));
            };
            if frame["type"] == "response" && frame["id"] == id {
                if frame["success"] == true {
                    return Ok(frame["data"].clone());
                }
                let err = frame["error"]
                    .as_str()
                    .unwrap_or("request refused by appd");
                return Err(io::Error::other(err));
            }
        }
    }
}

/// Runs the stdio JSON-RPC 2.0 MCP server for `--bot <id>` until stdin reaches EOF.
pub fn run(bot: &str) -> io::Result<()> {
    if bot.trim().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "usage: appd mcp --bot <id>",
        ));
    }
    let mut daemon = DaemonClient::connect()?;
    // Verify the bot exists upfront.
    let tools_data = daemon.request("mcp_tools", json!({"bot": bot}))?;
    let initial_tools = tools_data["tools"].clone();

    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = stdout.lock();
    for line in stdin.lock().lines() {
        let line = line?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(msg) = serde_json::from_str::<Value>(trimmed) else {
            let err = json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": {"code": -32700, "message": "parse error"}
            });
            writeln!(out, "{err}")?;
            out.flush()?;
            continue;
        };
        let id = msg.get("id").cloned();
        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
        let params = msg.get("params").cloned().unwrap_or(Value::Null);
        if id.is_none() || method.starts_with("notifications/") {
            continue;
        }
        let id = id.unwrap_or(Value::Null);
        let reply = match method {
            "initialize" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "protocolVersion": "2025-06-18",
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": "bate-appd-mcp", "version": env!("CARGO_PKG_VERSION")}
                }
            }),
            "ping" => json!({"jsonrpc": "2.0", "id": id, "result": {}}),
            "tools/list" => {
                let tools = daemon
                    .request("mcp_tools", json!({"bot": bot}))
                    .map(|d| d["tools"].clone())
                    .unwrap_or_else(|_| initial_tools.clone());
                json!({"jsonrpc": "2.0", "id": id, "result": {"tools": tools}})
            }
            "tools/call" => {
                let tool = params["name"].as_str().unwrap_or("").to_owned();
                let arguments: Map<String, Value> =
                    params["arguments"].as_object().cloned().unwrap_or_default();
                if tool.is_empty() {
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": {"code": -32602, "message": "missing tool name"}
                    })
                } else {
                    match daemon.request(
                        "mcp_call",
                        json!({"bot": bot, "tool": tool, "arguments": arguments}),
                    ) {
                        Ok(data) => {
                            let text = data["output"].as_str().unwrap_or("").to_owned();
                            json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": {
                                    "content": [{"type": "text", "text": text}],
                                    "isError": false
                                }
                            })
                        }
                        Err(e) => json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {
                                "content": [{"type": "text", "text": e.to_string()}],
                                "isError": true
                            }
                        }),
                    }
                }
            }
            _ => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": {"code": -32601, "message": format!("unknown method `{method}`")}
            }),
        };
        writeln!(out, "{reply}")?;
        out.flush()?;
    }
    Ok(())
}
