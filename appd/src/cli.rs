//! Developer CLI subcommands (`status`, `run`, `browser`, `mcp serve`) and local Unix socket
//! client (`appd.sock`).

use std::collections::VecDeque;
use std::fmt;
use std::io::{self, BufReader, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::process::ExitCode;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use proto::{MAX_EVENT_FRAME, WINDOW_PROTOCOL, read_frame};
use serde_json::{Map, Value, json};

use crate::browser;
use crate::mcp_bridge::McpMode;
use crate::mcp_server;
use crate::{paths, sys};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const CANCEL_TIMEOUT: Duration = Duration::from_secs(5);
pub const MAX_TIMEOUT_SECS: u64 = 86_400;

pub const STATUS_USAGE: &str = "usage: appd status [--json]";
pub const RUN_USAGE: &str = "usage: appd run --bot <id-or-name> [--json] [--timeout <secs>] [--detach] [--conversation <id>] <prompt>";
pub const BROWSER_USAGE: &str = "usage: appd browser --bot <id-or-name> <look|open <url>|click <n>|type <n> <text|--secret name> [--submit]|back|forward|reload|scroll <up|down>|press <key> [n]|select <n> <option>|wait <secs>> [--json] [--timeout <secs>]";
pub const MCP_USAGE: &str =
    "usage: appd mcp serve --bot <id-or-name> [--mode all|browser|memory|desktop]";

/// Errors from talking to `appd.sock`.
#[derive(Debug)]
pub enum RpcError {
    Io(io::Error),
    Timeout,
    Remote(String),
}

impl fmt::Display for RpcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RpcError::Io(e) => write!(f, "{e}"),
            RpcError::Timeout => write!(f, "timed out waiting for Bate service"),
            RpcError::Remote(error) => write!(f, "{error}"),
        }
    }
}

/// One client connection to the local Bate service Unix socket (`appd.sock`).
///
/// Reads frames on a dedicated thread so deadline waits never drop or corrupt partial lines, and
/// buffers asynchronous broadcast frames received while waiting for a command response.
pub struct SocketClient {
    writer: UnixStream,
    frames: Receiver<io::Result<Value>>,
    buffered: VecDeque<Value>,
    next_id: u64,
}

impl SocketClient {
    pub fn connect() -> io::Result<Self> {
        let stream = UnixStream::connect(paths::socket())?;
        let reader_stream = stream.try_clone()?;
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let mut reader = BufReader::new(reader_stream);
            let mut buf = Vec::new();
            loop {
                match read_frame::<Value>(&mut reader, MAX_EVENT_FRAME, &mut buf) {
                    Ok(Some(frame)) => {
                        if tx.send(Ok(frame)).is_err() {
                            break;
                        }
                    }
                    Ok(None) => break,
                    Err(e) => {
                        let _ = tx.send(Err(e));
                        break;
                    }
                }
            }
        });
        let mut client = Self {
            writer: stream,
            frames: rx,
            buffered: VecDeque::new(),
            next_id: 0,
        };
        let mut hello = Map::new();
        hello.insert("protocol".into(), json!(WINDOW_PROTOCOL));
        client
            .request("hello", hello, Some(HANDSHAKE_TIMEOUT))
            .map_err(|e| io::Error::other(format!("handshake failed: {e}")))?;
        Ok(client)
    }

    pub fn send(&mut self, command: &str, mut fields: Map<String, Value>) -> io::Result<String> {
        self.next_id += 1;
        let id = format!("cli-{}", self.next_id);
        fields.insert("id".into(), Value::String(id.clone()));
        fields.insert("type".into(), Value::String(command.to_owned()));
        let mut bytes = serde_json::to_vec(&Value::Object(fields))
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        bytes.push(b'\n');
        self.writer.write_all(&bytes)?;
        self.writer.flush()?;
        Ok(id)
    }

    pub fn request(
        &mut self,
        command: &str,
        fields: Map<String, Value>,
        timeout: Option<Duration>,
    ) -> Result<Value, RpcError> {
        let id = self.send(command, fields).map_err(RpcError::Io)?;
        let deadline = timeout.and_then(|d| Instant::now().checked_add(d));
        loop {
            let frame = self.recv_raw(deadline)?;
            let is_match = frame.get("type").and_then(Value::as_str) == Some("response")
                && frame.get("id").and_then(Value::as_str) == Some(id.as_str());
            if !is_match {
                self.buffered.push_back(frame);
                continue;
            }
            if frame.get("success").and_then(Value::as_bool) == Some(true) {
                return Ok(frame.get("data").cloned().unwrap_or_else(|| json!({})));
            }
            let error = frame
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("request failed")
                .to_owned();
            return Err(RpcError::Remote(error));
        }
    }

    /// Reads the next broadcast/event frame, draining any frames buffered during prior RPCs first.
    pub fn next_event(&mut self, deadline: Option<Instant>) -> Result<Value, RpcError> {
        if let Some(frame) = self.buffered.pop_front() {
            return Ok(frame);
        }
        self.recv_raw(deadline)
    }

    fn recv_raw(&mut self, deadline: Option<Instant>) -> Result<Value, RpcError> {
        match deadline {
            None => match self.frames.recv() {
                Ok(Ok(frame)) => Ok(frame),
                Ok(Err(e)) => Err(RpcError::Io(e)),
                Err(_) => Err(RpcError::Io(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "Bate service closed the connection",
                ))),
            },
            Some(end) => {
                let left = end.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return Err(RpcError::Timeout);
                }
                match self.frames.recv_timeout(left) {
                    Ok(Ok(frame)) => Ok(frame),
                    Ok(Err(e)) => Err(RpcError::Io(e)),
                    Err(RecvTimeoutError::Timeout) => Err(RpcError::Timeout),
                    Err(RecvTimeoutError::Disconnected) => Err(RpcError::Io(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "Bate service closed the connection",
                    ))),
                }
            }
        }
    }

    /// Resolves a bot id or unique case-insensitive bot name to its canonical id.
    pub fn resolve_bot(&mut self, spec: &str) -> Result<String, String> {
        let wanted = spec.trim();
        if wanted.is_empty() {
            return Err("`--bot` must not be empty".into());
        }
        let data = self
            .request("list_bots", Map::new(), Some(HANDSHAKE_TIMEOUT))
            .map_err(|e| format!("could not list bots: {e}"))?;
        let bots = data
            .get("bots")
            .and_then(Value::as_array)
            .ok_or_else(|| "invalid `list_bots` response".to_owned())?;
        if let Some(id) = bots
            .iter()
            .filter_map(|b| b.get("id").and_then(Value::as_str))
            .find(|id| *id == wanted)
        {
            return Ok(id.to_owned());
        }
        let matches: Vec<(&str, &str)> = bots
            .iter()
            .filter_map(|b| {
                let id = b.get("id").and_then(Value::as_str)?;
                let name = b.get("name").and_then(Value::as_str)?;
                name.eq_ignore_ascii_case(wanted).then_some((id, name))
            })
            .collect();
        match matches.as_slice() {
            [(id, _)] => Ok((*id).to_owned()),
            [] => Err(format!("no bot `{wanted}`")),
            many => {
                let ids: Vec<&str> = many.iter().map(|(id, _)| *id).collect();
                Err(format!(
                    "multiple bots match `{wanted}` ({}); pass the bot id",
                    ids.join(", ")
                ))
            }
        }
    }
}

impl Drop for SocketClient {
    fn drop(&mut self) {
        let _ = self.writer.shutdown(Shutdown::Both);
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum ParseOutcome<T> {
    Parsed(T),
    Help(&'static str),
    Error(String, &'static str),
}

#[derive(Debug, PartialEq, Eq)]
pub struct StatusArgs {
    pub json: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub struct RunArgs {
    pub bot: String,
    pub prompt: String,
    pub json: bool,
    pub timeout: Option<u64>,
    pub detach: bool,
    pub conversation: Option<String>,
}

#[derive(Debug, PartialEq)]
pub struct BrowserArgs {
    pub bot: String,
    pub arguments: Map<String, Value>,
    pub json: bool,
    pub timeout: Option<u64>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct McpServeArgs {
    pub bot: String,
    pub mode: McpMode,
}

fn parse_timeout_secs(val: &str) -> Result<u64, String> {
    match val.parse::<u64>() {
        Ok(secs) if (1..=MAX_TIMEOUT_SECS).contains(&secs) => Ok(secs),
        _ => Err(format!(
            "`--timeout` must be a whole number of seconds between 1 and {MAX_TIMEOUT_SECS}"
        )),
    }
}

pub fn parse_status(args: &[String]) -> ParseOutcome<StatusArgs> {
    let mut json = false;
    for arg in args {
        match arg.as_str() {
            "-h" | "--help" => return ParseOutcome::Help(STATUS_USAGE),
            "--json" => json = true,
            other => {
                return ParseOutcome::Error(format!("unknown option `{other}`"), STATUS_USAGE);
            }
        }
    }
    ParseOutcome::Parsed(StatusArgs { json })
}

pub fn parse_run(args: &[String]) -> ParseOutcome<RunArgs> {
    let mut bot: Option<String> = None;
    let mut json = false;
    let mut timeout: Option<u64> = None;
    let mut detach = false;
    let mut conversation: Option<String> = None;
    let mut positional: Vec<String> = Vec::new();
    let mut i = 0;
    let mut after_double_dash = false;
    while i < args.len() {
        let arg = &args[i];
        if !after_double_dash {
            match arg.as_str() {
                "-h" | "--help" => return ParseOutcome::Help(RUN_USAGE),
                "--" => {
                    after_double_dash = true;
                    i += 1;
                    continue;
                }
                "--json" => {
                    json = true;
                    i += 1;
                    continue;
                }
                "--detach" => {
                    detach = true;
                    i += 1;
                    continue;
                }
                "--bot" => {
                    let Some(val) = args.get(i + 1) else {
                        return ParseOutcome::Error("`--bot` requires a value".into(), RUN_USAGE);
                    };
                    bot = Some(val.clone());
                    i += 2;
                    continue;
                }
                "--conversation" => {
                    let Some(val) = args.get(i + 1) else {
                        return ParseOutcome::Error(
                            "`--conversation` requires a value".into(),
                            RUN_USAGE,
                        );
                    };
                    conversation = Some(val.clone());
                    i += 2;
                    continue;
                }
                "--timeout" => {
                    let Some(val) = args.get(i + 1) else {
                        return ParseOutcome::Error(
                            "`--timeout` requires seconds".into(),
                            RUN_USAGE,
                        );
                    };
                    match parse_timeout_secs(val) {
                        Ok(secs) => timeout = Some(secs),
                        Err(msg) => return ParseOutcome::Error(msg, RUN_USAGE),
                    }
                    i += 2;
                    continue;
                }
                s if s.starts_with("--bot=") => {
                    bot = Some(s["--bot=".len()..].to_owned());
                    i += 1;
                    continue;
                }
                s if s.starts_with("--conversation=") => {
                    conversation = Some(s["--conversation=".len()..].to_owned());
                    i += 1;
                    continue;
                }
                s if s.starts_with("--timeout=") => {
                    let val = &s["--timeout=".len()..];
                    match parse_timeout_secs(val) {
                        Ok(secs) => timeout = Some(secs),
                        Err(msg) => return ParseOutcome::Error(msg, RUN_USAGE),
                    }
                    i += 1;
                    continue;
                }
                s if s.starts_with('-') => {
                    return ParseOutcome::Error(format!("unknown option `{s}`"), RUN_USAGE);
                }
                _ => {}
            }
        }
        positional.push(arg.clone());
        i += 1;
    }
    let Some(bot) = bot.filter(|b| !b.trim().is_empty()) else {
        return ParseOutcome::Error("`--bot` is required".into(), RUN_USAGE);
    };
    let prompt = positional.join(" ");
    if prompt.trim().is_empty() {
        return ParseOutcome::Error("a prompt is required".into(), RUN_USAGE);
    }
    ParseOutcome::Parsed(RunArgs {
        bot,
        prompt,
        json,
        timeout,
        detach,
        conversation,
    })
}

pub fn parse_browser(args: &[String]) -> ParseOutcome<BrowserArgs> {
    let mut bot: Option<String> = None;
    let mut json = false;
    let mut timeout: Option<u64> = None;
    let mut submit = false;
    let mut secret: Option<String> = None;
    let mut positional: Vec<String> = Vec::new();
    let mut i = 0;
    let mut after_double_dash = false;
    while i < args.len() {
        let arg = &args[i];
        if !after_double_dash {
            match arg.as_str() {
                "-h" | "--help" => return ParseOutcome::Help(BROWSER_USAGE),
                "--" => {
                    after_double_dash = true;
                    i += 1;
                    continue;
                }
                "--json" => {
                    json = true;
                    i += 1;
                    continue;
                }
                "--submit" => {
                    submit = true;
                    i += 1;
                    continue;
                }
                "--bot" => {
                    let Some(val) = args.get(i + 1) else {
                        return ParseOutcome::Error(
                            "`--bot` requires a value".into(),
                            BROWSER_USAGE,
                        );
                    };
                    bot = Some(val.clone());
                    i += 2;
                    continue;
                }
                "--secret" => {
                    let Some(val) = args.get(i + 1) else {
                        return ParseOutcome::Error(
                            "`--secret` requires a secret name".into(),
                            BROWSER_USAGE,
                        );
                    };
                    secret = Some(val.clone());
                    i += 2;
                    continue;
                }
                "--timeout" => {
                    let Some(val) = args.get(i + 1) else {
                        return ParseOutcome::Error(
                            "`--timeout` requires seconds".into(),
                            BROWSER_USAGE,
                        );
                    };
                    match parse_timeout_secs(val) {
                        Ok(secs) => timeout = Some(secs),
                        Err(msg) => return ParseOutcome::Error(msg, BROWSER_USAGE),
                    }
                    i += 2;
                    continue;
                }
                s if s.starts_with("--bot=") => {
                    bot = Some(s["--bot=".len()..].to_owned());
                    i += 1;
                    continue;
                }
                s if s.starts_with("--secret=") => {
                    secret = Some(s["--secret=".len()..].to_owned());
                    i += 1;
                    continue;
                }
                s if s.starts_with("--timeout=") => {
                    let val = &s["--timeout=".len()..];
                    match parse_timeout_secs(val) {
                        Ok(secs) => timeout = Some(secs),
                        Err(msg) => return ParseOutcome::Error(msg, BROWSER_USAGE),
                    }
                    i += 1;
                    continue;
                }
                s if s.starts_with('-') => {
                    return ParseOutcome::Error(format!("unknown option `{s}`"), BROWSER_USAGE);
                }
                _ => {}
            }
        }
        positional.push(arg.clone());
        i += 1;
    }
    let Some(bot) = bot.filter(|b| !b.trim().is_empty()) else {
        return ParseOutcome::Error("`--bot` is required".into(), BROWSER_USAGE);
    };
    let Some(action) = positional.first().map(String::as_str) else {
        return ParseOutcome::Error("a browser action is required".into(), BROWSER_USAGE);
    };
    let rest = &positional[1..];
    let mut arguments = Map::new();
    arguments.insert("action".into(), Value::String(action.to_owned()));
    match action {
        "look" | "back" | "forward" | "reload" => {
            if !rest.is_empty() {
                return ParseOutcome::Error(
                    format!("`{action}` takes no extra arguments"),
                    BROWSER_USAGE,
                );
            }
        }
        "open" => {
            let Some(url) = rest.first().filter(|_| rest.len() == 1) else {
                return ParseOutcome::Error("`open` requires a single <url>".into(), BROWSER_USAGE);
            };
            arguments.insert("url".into(), Value::String(url.clone()));
        }
        "click" => {
            let Some(elem) = rest
                .first()
                .filter(|_| rest.len() == 1)
                .and_then(|s| s.parse::<u64>().ok())
            else {
                return ParseOutcome::Error(
                    "`click` requires an element number".into(),
                    BROWSER_USAGE,
                );
            };
            arguments.insert("element".into(), json!(elem));
        }
        "type" => {
            let Some(elem) = rest.first().and_then(|s| s.parse::<u64>().ok()) else {
                return ParseOutcome::Error(
                    "`type` requires an element number".into(),
                    BROWSER_USAGE,
                );
            };
            arguments.insert("element".into(), json!(elem));
            if let Some(secret_name) = secret.as_deref() {
                if rest.len() > 1 {
                    return ParseOutcome::Error(
                        "pass text or `--secret`, not both".into(),
                        BROWSER_USAGE,
                    );
                }
                arguments.insert("secret".into(), Value::String(secret_name.to_owned()));
            } else {
                if rest.len() < 2 {
                    return ParseOutcome::Error(
                        "`type` requires text or `--secret <name>`".into(),
                        BROWSER_USAGE,
                    );
                }
                arguments.insert("text".into(), Value::String(rest[1..].join(" ")));
            }
            if submit {
                arguments.insert("submit".into(), Value::Bool(true));
            }
        }
        "scroll" => {
            let Some(dir) = rest.first().filter(|_| rest.len() == 1) else {
                return ParseOutcome::Error(
                    "`scroll` requires `up` or `down`".into(),
                    BROWSER_USAGE,
                );
            };
            arguments.insert("direction".into(), Value::String(dir.clone()));
        }
        "press" => {
            let Some(key) = rest.first() else {
                return ParseOutcome::Error("`press` requires a key name".into(), BROWSER_USAGE);
            };
            if rest.len() > 2 {
                return ParseOutcome::Error("`press` takes <key> [element]".into(), BROWSER_USAGE);
            }
            arguments.insert("key".into(), Value::String(key.clone()));
            if let Some(elem_str) = rest.get(1) {
                let Ok(elem) = elem_str.parse::<u64>() else {
                    return ParseOutcome::Error(
                        "`element` must be an integer".into(),
                        BROWSER_USAGE,
                    );
                };
                arguments.insert("element".into(), json!(elem));
            }
        }
        "select" => {
            let Some(elem) = rest.first().and_then(|s| s.parse::<u64>().ok()) else {
                return ParseOutcome::Error(
                    "`select` requires an element number and option text".into(),
                    BROWSER_USAGE,
                );
            };
            if rest.len() < 2 {
                return ParseOutcome::Error(
                    "`select` requires an option text".into(),
                    BROWSER_USAGE,
                );
            }
            arguments.insert("element".into(), json!(elem));
            arguments.insert("option".into(), Value::String(rest[1..].join(" ")));
        }
        "wait" => {
            let Some(secs) = rest
                .first()
                .filter(|_| rest.len() == 1)
                .and_then(|s| s.parse::<u64>().ok())
            else {
                return ParseOutcome::Error(
                    "`wait` requires whole seconds (1..=10)".into(),
                    BROWSER_USAGE,
                );
            };
            arguments.insert("seconds".into(), json!(secs));
        }
        other => {
            return ParseOutcome::Error(format!("unknown browser action `{other}`"), BROWSER_USAGE);
        }
    }
    if action != "type" && (submit || secret.is_some()) {
        return ParseOutcome::Error(
            "`--submit` and `--secret` are only valid with `type`".into(),
            BROWSER_USAGE,
        );
    }
    if let Err(why) = browser::Action::parse(&arguments) {
        return ParseOutcome::Error(why, BROWSER_USAGE);
    }
    ParseOutcome::Parsed(BrowserArgs {
        bot,
        arguments,
        json,
        timeout,
    })
}

pub fn parse_mcp(args: &[String]) -> ParseOutcome<McpServeArgs> {
    let Some(first) = args.first().map(String::as_str) else {
        return ParseOutcome::Error("expected `mcp serve`".into(), MCP_USAGE);
    };
    if matches!(first, "-h" | "--help") {
        return ParseOutcome::Help(MCP_USAGE);
    }
    if first != "serve" {
        return ParseOutcome::Error(format!("unknown mcp subcommand `{first}`"), MCP_USAGE);
    }
    let mut bot: Option<String> = None;
    let mut mode = McpMode::All;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => return ParseOutcome::Help(MCP_USAGE),
            "--bot" => {
                let Some(val) = args.get(i + 1) else {
                    return ParseOutcome::Error("`--bot` requires a value".into(), MCP_USAGE);
                };
                bot = Some(val.clone());
                i += 2;
            }
            "--mode" => {
                let Some(val) = args.get(i + 1) else {
                    return ParseOutcome::Error("`--mode` requires a value".into(), MCP_USAGE);
                };
                match McpMode::parse(val) {
                    Ok(m) => mode = m,
                    Err(e) => return ParseOutcome::Error(e, MCP_USAGE),
                }
                i += 2;
            }
            s if s.starts_with("--bot=") => {
                bot = Some(s["--bot=".len()..].to_owned());
                i += 1;
            }
            s if s.starts_with("--mode=") => match McpMode::parse(&s["--mode=".len()..]) {
                Ok(m) => {
                    mode = m;
                    i += 1;
                }
                Err(e) => return ParseOutcome::Error(e, MCP_USAGE),
            },
            other => {
                return ParseOutcome::Error(format!("unknown option `{other}`"), MCP_USAGE);
            }
        }
    }
    let Some(bot) = bot.filter(|b| !b.trim().is_empty()) else {
        return ParseOutcome::Error("`--bot` is required".into(), MCP_USAGE);
    };
    ParseOutcome::Parsed(McpServeArgs { bot, mode })
}

fn bot_state(bot: &Value) -> &'static str {
    if bot.get("paused").and_then(Value::as_bool) == Some(true) {
        "paused"
    } else if bot.get("waiting").and_then(Value::as_bool) == Some(true) {
        "waiting"
    } else if bot.get("busy").and_then(Value::as_bool) == Some(true) {
        "busy"
    } else if bot.get("running").and_then(Value::as_bool) == Some(true) {
        "running"
    } else {
        "idle"
    }
}

pub fn cmd_status(args: &[String]) -> ExitCode {
    let parsed = match parse_status(args) {
        ParseOutcome::Parsed(p) => p,
        ParseOutcome::Help(usage) => {
            println!("{usage}");
            return ExitCode::SUCCESS;
        }
        ParseOutcome::Error(msg, usage) => {
            eprintln!("error: {msg}\n{usage}");
            return ExitCode::from(2);
        }
    };
    let home = paths::home();
    let socket = paths::socket();
    let version = env!("CARGO_PKG_VERSION");
    let mut client = match SocketClient::connect() {
        Ok(c) => c,
        Err(e) => {
            if parsed.json {
                println!(
                    "{}",
                    json!({
                        "running": false,
                        "version": version,
                        "protocol": WINDOW_PROTOCOL,
                        "home": home.display().to_string(),
                        "socket": socket.display().to_string(),
                        "error": e.to_string(),
                    })
                );
            } else {
                eprintln!("Bate service is not running ({}): {e}", socket.display());
            }
            return ExitCode::FAILURE;
        }
    };
    let data = match client.request("list_bots", Map::new(), Some(HANDSHAKE_TIMEOUT)) {
        Ok(d) => d,
        Err(e) => {
            if parsed.json {
                println!(
                    "{}",
                    json!({
                        "running": true,
                        "version": version,
                        "protocol": WINDOW_PROTOCOL,
                        "home": home.display().to_string(),
                        "socket": socket.display().to_string(),
                        "error": e.to_string(),
                    })
                );
            } else {
                eprintln!("error: {e}");
            }
            return ExitCode::FAILURE;
        }
    };
    let bots = data
        .get("bots")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let summarized: Vec<Value> = bots
        .iter()
        .map(|b| {
            let mut row = json!({
                "id": b.get("id").cloned().unwrap_or(Value::Null),
                "name": b.get("name").cloned().unwrap_or(Value::Null),
                "state": bot_state(b),
                "running": b.get("running").and_then(Value::as_bool).unwrap_or(false),
                "busy": b.get("busy").and_then(Value::as_bool).unwrap_or(false),
                "waiting": b.get("waiting").and_then(Value::as_bool).unwrap_or(false),
                "paused": b.get("paused").and_then(Value::as_bool).unwrap_or(false),
            });
            if let Some(model) = b.get("model") {
                row["model"] = model.clone();
            }
            if let Some(project) = b.get("project") {
                row["project"] = project.clone();
            }
            if let Some(agent) = b.get("agent") {
                row["agent"] = agent.clone();
            }
            row
        })
        .collect();
    if parsed.json {
        println!(
            "{}",
            json!({
                "running": true,
                "version": version,
                "protocol": WINDOW_PROTOCOL,
                "home": home.display().to_string(),
                "socket": socket.display().to_string(),
                "bots": summarized,
            })
        );
    } else {
        println!("Bate service: running (v{version}, protocol {WINDOW_PROTOCOL})");
        println!("Home: {}", home.display());
        println!("Bots ({}):", summarized.len());
        for b in &summarized {
            let id = b["id"].as_str().unwrap_or("");
            let name = b["name"].as_str().unwrap_or("");
            let state = b["state"].as_str().unwrap_or("idle");
            println!("  {id}  {name}  [{state}]");
        }
    }
    ExitCode::SUCCESS
}

pub fn cmd_run(args: &[String]) -> ExitCode {
    let parsed = match parse_run(args) {
        ParseOutcome::Parsed(p) => p,
        ParseOutcome::Help(usage) => {
            println!("{usage}");
            return ExitCode::SUCCESS;
        }
        ParseOutcome::Error(msg, usage) => {
            eprintln!("error: {msg}\n{usage}");
            return ExitCode::from(2);
        }
    };
    let mut client = match SocketClient::connect() {
        Ok(c) => c,
        Err(e) => {
            emit_run_error(
                parsed.json,
                &parsed.bot,
                None,
                "error",
                &format!("could not connect to Bate service: {e}"),
            );
            return ExitCode::FAILURE;
        }
    };
    let bot_id = match client.resolve_bot(&parsed.bot) {
        Ok(id) => id,
        Err(e) => {
            emit_run_error(parsed.json, &parsed.bot, None, "error", &e);
            return ExitCode::FAILURE;
        }
    };
    let mut open_fields = Map::new();
    open_fields.insert("bot".into(), Value::String(bot_id.clone()));
    open_fields.insert("limit".into(), json!(1));
    if let Some(conv) = &parsed.conversation {
        open_fields.insert("conversation".into(), Value::String(conv.clone()));
    }
    let open = match client.request("open_bot", open_fields, Some(HANDSHAKE_TIMEOUT)) {
        Ok(d) => d,
        Err(e) => {
            emit_run_error(
                parsed.json,
                &bot_id,
                parsed.conversation.as_deref(),
                "error",
                &e.to_string(),
            );
            return ExitCode::FAILURE;
        }
    };
    let conversation = match open.get("conversation").and_then(Value::as_str) {
        Some(c) => c.to_owned(),
        None => {
            emit_run_error(
                parsed.json,
                &bot_id,
                None,
                "error",
                "service did not return a conversation id",
            );
            return ExitCode::FAILURE;
        }
    };
    let nonce = format!("cli-{}", sys::random_hex(8));
    let deadline = parsed
        .timeout
        .and_then(|secs| Instant::now().checked_add(Duration::from_secs(secs)));
    let mut prompt_fields = Map::new();
    prompt_fields.insert("bot".into(), Value::String(bot_id.clone()));
    prompt_fields.insert("conversation".into(), Value::String(conversation.clone()));
    prompt_fields.insert("nonce".into(), Value::String(nonce.clone()));
    prompt_fields.insert("text".into(), Value::String(parsed.prompt.clone()));
    let initial_timeout = deadline.map(|end| end.saturating_duration_since(Instant::now()));
    let prompt_resp = match client.request("prompt", prompt_fields, initial_timeout) {
        Ok(data) => data,
        Err(RpcError::Timeout) => {
            if !parsed.detach {
                cancel_run(&mut client, &bot_id, &nonce, false);
            }
            let msg = format!("timed out after {}s", parsed.timeout.unwrap_or(0));
            emit_run_error(parsed.json, &bot_id, Some(&conversation), "timeout", &msg);
            return ExitCode::FAILURE;
        }
        Err(e) => {
            emit_run_error(
                parsed.json,
                &bot_id,
                Some(&conversation),
                "error",
                &e.to_string(),
            );
            return ExitCode::FAILURE;
        }
    };
    if parsed.detach {
        let queued = prompt_resp
            .get("queued")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if parsed.json {
            println!(
                "{}",
                json!({
                    "bot": bot_id,
                    "conversation": conversation,
                    "outcome": "detached",
                    "queued": queued,
                    "answer": Value::Null,
                    "error": Value::Null,
                })
            );
        } else if queued {
            println!("queued in conversation {conversation}");
        } else {
            println!("started in conversation {conversation}");
        }
        return ExitCode::SUCCESS;
    }

    let mut started = false;
    let mut answer = String::new();
    loop {
        match client.next_event(deadline) {
            Ok(frame) => {
                if frame.get("type").and_then(Value::as_str) != Some("transcript") {
                    continue;
                }
                if frame.get("bot").and_then(Value::as_str) != Some(bot_id.as_str())
                    || frame.get("conversation").and_then(Value::as_str)
                        != Some(conversation.as_str())
                {
                    continue;
                }
                let Some(entry) = frame.get("entry") else {
                    continue;
                };
                match entry.get("type").and_then(Value::as_str) {
                    Some("turn_start")
                        if entry.get("nonce").and_then(Value::as_str) == Some(nonce.as_str()) =>
                    {
                        started = true;
                        answer.clear();
                    }
                    Some("text") if started => {
                        if let Some(delta) = entry.get("delta").and_then(Value::as_str) {
                            answer.push_str(delta);
                        }
                    }
                    Some("tool_start") if started => {
                        answer.clear();
                    }
                    Some("checked")
                        if started
                            && entry.get("result").and_then(Value::as_str) == Some("failed") =>
                    {
                        answer.clear();
                    }
                    Some("turn_end") if started => {
                        let reason = entry
                            .get("reason")
                            .and_then(Value::as_str)
                            .unwrap_or("done");
                        let err = entry
                            .get("error")
                            .and_then(Value::as_str)
                            .map(ToOwned::to_owned);
                        if reason == "done" {
                            if parsed.json {
                                println!(
                                    "{}",
                                    json!({
                                        "bot": bot_id,
                                        "conversation": conversation,
                                        "outcome": "done",
                                        "answer": answer,
                                        "error": Value::Null,
                                    })
                                );
                            } else {
                                println!("{answer}");
                            }
                            return ExitCode::SUCCESS;
                        }
                        let msg = err.unwrap_or_else(|| format!("turn ended: {reason}"));
                        if parsed.json {
                            println!(
                                "{}",
                                json!({
                                    "bot": bot_id,
                                    "conversation": conversation,
                                    "outcome": reason,
                                    "answer": answer,
                                    "error": msg,
                                })
                            );
                        } else {
                            eprintln!("error: {msg}");
                        }
                        return ExitCode::FAILURE;
                    }
                    _ => {}
                }
            }
            Err(RpcError::Timeout) => {
                // Cancel the active or queued run cleanly so `--timeout` never leaks zombie turns.
                cancel_run(&mut client, &bot_id, &nonce, started);
                let msg = format!("timed out after {}s", parsed.timeout.unwrap_or(0));
                if parsed.json {
                    println!(
                        "{}",
                        json!({
                            "bot": bot_id,
                            "conversation": conversation,
                            "outcome": "timeout",
                            "answer": answer,
                            "error": msg,
                        })
                    );
                } else {
                    eprintln!("error: {msg}");
                }
                return ExitCode::FAILURE;
            }
            Err(e) => {
                emit_run_error(
                    parsed.json,
                    &bot_id,
                    Some(&conversation),
                    "error",
                    &e.to_string(),
                );
                return ExitCode::FAILURE;
            }
        }
    }
}

fn cancel_run(client: &mut SocketClient, bot: &str, nonce: &str, started: bool) {
    if !started {
        let mut fields = Map::new();
        fields.insert("bot".into(), Value::String(bot.to_owned()));
        fields.insert("nonce".into(), Value::String(nonce.to_owned()));
        if client
            .request("remove_queued", fields, Some(CANCEL_TIMEOUT))
            .is_ok()
        {
            return;
        }
    }
    let mut fields = Map::new();
    fields.insert("bot".into(), Value::String(bot.to_owned()));
    let _ = client.request("abort", fields, Some(CANCEL_TIMEOUT));
}

fn emit_run_error(
    as_json: bool,
    bot: &str,
    conversation: Option<&str>,
    outcome: &str,
    error: &str,
) {
    if as_json {
        println!(
            "{}",
            json!({
                "bot": bot,
                "conversation": conversation,
                "outcome": outcome,
                "answer": Value::Null,
                "error": error,
            })
        );
    } else {
        eprintln!("error: {error}");
    }
}

pub fn cmd_browser(args: &[String]) -> ExitCode {
    let parsed = match parse_browser(args) {
        ParseOutcome::Parsed(p) => p,
        ParseOutcome::Help(usage) => {
            println!("{usage}");
            return ExitCode::SUCCESS;
        }
        ParseOutcome::Error(msg, usage) => {
            eprintln!("error: {msg}\n{usage}");
            return ExitCode::from(2);
        }
    };
    let mut client = match SocketClient::connect() {
        Ok(c) => c,
        Err(e) => {
            emit_browser_error(
                parsed.json,
                &parsed.bot,
                &format!("could not connect to Bate service: {e}"),
            );
            return ExitCode::FAILURE;
        }
    };
    let bot_id = match client.resolve_bot(&parsed.bot) {
        Ok(id) => id,
        Err(e) => {
            emit_browser_error(parsed.json, &parsed.bot, &e);
            return ExitCode::FAILURE;
        }
    };
    let mut fields = Map::new();
    fields.insert("bot".into(), Value::String(bot_id.clone()));
    fields.insert(
        "mode".into(),
        Value::String(McpMode::Browser.as_str().into()),
    );
    fields.insert("tool".into(), Value::String("browser".into()));
    fields.insert("arguments".into(), Value::Object(parsed.arguments));
    let timeout = parsed.timeout.map(Duration::from_secs);
    match client.request("mcp_call", fields, timeout) {
        Ok(data) => {
            let output = data
                .get("output")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if parsed.json {
                println!(
                    "{}",
                    json!({
                        "ok": true,
                        "bot": bot_id,
                        "output": output,
                        "error": Value::Null,
                    })
                );
            } else {
                println!("{output}");
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            emit_browser_error(parsed.json, &bot_id, &e.to_string());
            ExitCode::FAILURE
        }
    }
}

fn emit_browser_error(as_json: bool, bot: &str, error: &str) {
    if as_json {
        println!(
            "{}",
            json!({
                "ok": false,
                "bot": bot,
                "output": Value::Null,
                "error": error,
            })
        );
    } else {
        eprintln!("error: {error}");
    }
}

pub fn cmd_mcp(args: &[String]) -> ExitCode {
    let parsed = match parse_mcp(args) {
        ParseOutcome::Parsed(p) => p,
        ParseOutcome::Help(usage) => {
            println!("{usage}");
            return ExitCode::SUCCESS;
        }
        ParseOutcome::Error(msg, usage) => {
            eprintln!("error: {msg}\n{usage}");
            return ExitCode::from(2);
        }
    };
    match mcp_server::run(parsed.bot, parsed.mode) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("appd mcp serve: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vec_s(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn parses_status_flags() {
        assert_eq!(
            parse_status(&[]),
            ParseOutcome::Parsed(StatusArgs { json: false })
        );
        assert_eq!(
            parse_status(&vec_s(&["--json"])),
            ParseOutcome::Parsed(StatusArgs { json: true })
        );
        assert!(matches!(
            parse_status(&vec_s(&["--nope"])),
            ParseOutcome::Error(..)
        ));
    }

    #[test]
    fn parses_run_flags_and_prompt() {
        let parsed = parse_run(&vec_s(&[
            "--bot",
            "b1",
            "--json",
            "--timeout",
            "30",
            "--detach",
            "summarize",
            "inbox",
        ]));
        assert_eq!(
            parsed,
            ParseOutcome::Parsed(RunArgs {
                bot: "b1".into(),
                prompt: "summarize inbox".into(),
                json: true,
                timeout: Some(30),
                detach: true,
                conversation: None,
            })
        );

        let eq_style = parse_run(&vec_s(&[
            "--bot=bot-2",
            "--timeout=5",
            "--conversation=c1",
            "--",
            "--literal-prompt",
        ]));
        assert_eq!(
            eq_style,
            ParseOutcome::Parsed(RunArgs {
                bot: "bot-2".into(),
                prompt: "--literal-prompt".into(),
                json: false,
                timeout: Some(5),
                detach: false,
                conversation: Some("c1".into()),
            })
        );

        assert!(matches!(
            parse_run(&vec_s(&["hello"])),
            ParseOutcome::Error(..)
        ));
        assert!(matches!(
            parse_run(&vec_s(&["--bot", "b1"])),
            ParseOutcome::Error(..)
        ));
        assert!(matches!(
            parse_run(&vec_s(&["--bot", "b1", "--timeout", "0", "hi"])),
            ParseOutcome::Error(..)
        ));
    }

    #[test]
    fn parses_browser_actions_and_validates() {
        let look = parse_browser(&vec_s(&["--bot", "b1", "look", "--json"]));
        match look {
            ParseOutcome::Parsed(b) => {
                assert_eq!(b.bot, "b1");
                assert!(b.json);
                assert_eq!(b.arguments["action"], "look");
            }
            other => panic!("expected Parsed, got {other:?}"),
        }

        let open = parse_browser(&vec_s(&["--bot=b1", "open", "https://example.com"]));
        match open {
            ParseOutcome::Parsed(b) => {
                assert_eq!(b.arguments["action"], "open");
                assert_eq!(b.arguments["url"], "https://example.com");
            }
            other => panic!("expected Parsed, got {other:?}"),
        }

        let typed_secret = parse_browser(&vec_s(&[
            "--bot",
            "b1",
            "type",
            "3",
            "--secret",
            "github_pw",
            "--submit",
        ]));
        match typed_secret {
            ParseOutcome::Parsed(b) => {
                assert_eq!(b.arguments["action"], "type");
                assert_eq!(b.arguments["element"], 3);
                assert_eq!(b.arguments["secret"], "github_pw");
                assert_eq!(b.arguments["submit"], true);
            }
            other => panic!("expected Parsed, got {other:?}"),
        }

        // Invalid URL is rejected by browser::Action::parse.
        assert!(matches!(
            parse_browser(&vec_s(&["--bot", "b1", "open", "file:///etc/passwd"])),
            ParseOutcome::Error(..)
        ));
        // Unknown action is rejected.
        assert!(matches!(
            parse_browser(&vec_s(&["--bot", "b1", "fly"])),
            ParseOutcome::Error(..)
        ));
    }

    #[test]
    fn parses_mcp_serve_flags() {
        assert_eq!(
            parse_mcp(&vec_s(&["serve", "--bot", "b1"])),
            ParseOutcome::Parsed(McpServeArgs {
                bot: "b1".into(),
                mode: McpMode::All,
            })
        );
        assert_eq!(
            parse_mcp(&vec_s(&["serve", "--bot=b1", "--mode=memory"])),
            ParseOutcome::Parsed(McpServeArgs {
                bot: "b1".into(),
                mode: McpMode::Memory,
            })
        );
        assert_eq!(
            parse_mcp(&vec_s(&["serve", "--bot", "b1", "--mode", "browser"])),
            ParseOutcome::Parsed(McpServeArgs {
                bot: "b1".into(),
                mode: McpMode::Browser,
            })
        );
        assert_eq!(
            parse_mcp(&vec_s(&["serve", "--bot", "b1", "--mode", "desktop"])),
            ParseOutcome::Parsed(McpServeArgs {
                bot: "b1".into(),
                mode: McpMode::Desktop,
            })
        );
        assert!(matches!(
            parse_mcp(&vec_s(&["serve", "--bot", "b1", "--mode", "invalid"])),
            ParseOutcome::Error(..)
        ));
        assert!(matches!(
            parse_mcp(&vec_s(&["serve"])),
            ParseOutcome::Error(..)
        ));
    }

    #[test]
    fn rejects_extreme_or_out_of_range_timeouts() {
        for bad in ["0", "86401", "18446744073709551615"] {
            assert!(
                matches!(
                    parse_run(&vec_s(&["--bot", "b1", "--timeout", bad, "hi"])),
                    ParseOutcome::Error(..)
                ),
                "expected parse_run to reject --timeout {bad}"
            );
            assert!(
                matches!(
                    parse_run(&vec_s(&["--bot", "b1", &format!("--timeout={bad}"), "hi"])),
                    ParseOutcome::Error(..)
                ),
                "expected parse_run to reject --timeout={bad}"
            );
            assert!(
                matches!(
                    parse_browser(&vec_s(&["--bot", "b1", "--timeout", bad, "look"])),
                    ParseOutcome::Error(..)
                ),
                "expected parse_browser to reject --timeout {bad}"
            );
            assert!(
                matches!(
                    parse_browser(&vec_s(&[
                        "--bot",
                        "b1",
                        &format!("--timeout={bad}"),
                        "look"
                    ])),
                    ParseOutcome::Error(..)
                ),
                "expected parse_browser to reject --timeout={bad}"
            );
        }

        // Exact upper bound (24h) is accepted.
        match parse_run(&vec_s(&["--bot", "b1", "--timeout", "86400", "hi"])) {
            ParseOutcome::Parsed(args) => assert_eq!(args.timeout, Some(MAX_TIMEOUT_SECS)),
            other => panic!("expected Parsed at MAX_TIMEOUT_SECS, got {other:?}"),
        }
        match parse_browser(&vec_s(&["--bot", "b1", "--timeout=86400", "look"])) {
            ParseOutcome::Parsed(args) => assert_eq!(args.timeout, Some(MAX_TIMEOUT_SECS)),
            other => panic!("expected Parsed at MAX_TIMEOUT_SECS, got {other:?}"),
        }
    }
}
