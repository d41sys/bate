//! Live integration tests for `appd mcp serve`, `appd status`, `appd run`, and `appd browser`
//! talking to a real `appd` daemon over its private temp Unix socket.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

const TIMEOUT: Duration = Duration::from_secs(15);

/// Minimal deterministic fake engine supporting `say`, `work`, `secret`, and `abort`.
const FAKE_ENGINE: &str = r#"#!/bin/sh
echo '{"type":"ready","protocol":1}'
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed 's/^{"id":"\([^"]*\)".*/\1/')
  ok="{\"type\":\"response\",\"id\":\"$id\"}"
  printf '%s\n' "$line" | sed 's/^{"id":"[^"]*","type":"\([a-z_]*\)".*/\1/' >> ops.log
  case "$line" in
    *'"type":"start"'*)
      echo "$ok"
      echo '{"type":"session","session":"s1"}' ;;
    *'"type":"prompt"'*)
      nonce=$(printf '%s' "$line" | sed 's/.*"nonce":"\([^"]*\)".*/\1/')
      case "$line" in
        *'"text":"say '*)
          words=$(printf '%s' "$line" | sed 's/.*"text":"say \([^"]*\)".*/\1/')
          echo "$ok"
          echo "{\"type\":\"turn_start\",\"nonce\":\"$nonce\"}"
          echo "{\"type\":\"text\",\"delta\":\"$words\"}"
          echo '{"type":"turn_end","reason":"done"}' ;;
        *'"text":"secret '*)
          set -- $(printf '%s' "$line" | sed 's/.*"text":"secret \([^"]*\)".*/\1/')
          echo "$ok"
          echo "{\"type\":\"turn_start\",\"nonce\":\"$nonce\"}"
          echo "{\"type\":\"question\",\"question\":\"s-$nonce\",\"title\":\"Sign in\",\"options\":[\"Deny\"],\"secret\":{\"name\":\"$1\",\"site\":\"$2\"}}" ;;
        *'"text":"work"'*)
          echo "$ok"
          echo "{\"type\":\"turn_start\",\"nonce\":\"$nonce\"}"
          echo '{"type":"text","delta":"working"}' ;;
        *)
          echo "$ok"
          echo "{\"type\":\"turn_start\",\"nonce\":\"$nonce\"}"
          echo '{"type":"text","delta":"ok"}'
          echo '{"type":"turn_end","reason":"done"}' ;;
      esac ;;
    *'"type":"answer"'*)
      echo "$ok"
      echo '{"type":"text","delta":"answered"}'
      echo '{"type":"turn_end","reason":"done"}' ;;
    *'"type":"abort"'*)
      echo "$ok"
      echo '{"type":"turn_end","reason":"aborted"}' ;;
    *)
      echo "$ok" ;;
  esac
done
"#;

static NEXT_HOME: AtomicU64 = AtomicU64::new(0);

struct Home(PathBuf);

impl Home {
    fn new(label: &str) -> Self {
        let seq = NEXT_HOME.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("appd-mcp-cli-{}-{seq}-{label}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let engine = dir.join("fake-engine");
        fs::write(&engine, FAKE_ENGINE).unwrap();
        fs::set_permissions(&engine, fs::Permissions::from_mode(0o755)).unwrap();
        let shell = dir.join("fake-shell");
        fs::write(&shell, "#!/bin/sh\nexit 1\n").unwrap();
        fs::set_permissions(&shell, fs::Permissions::from_mode(0o755)).unwrap();
        Home(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn appd_cmd(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_appd"));
        cmd.env("APPD_HOME", self.path())
            .env("APPD_KEYCHAIN", self.path().join("keychain"))
            .env("APPD_ENGINE", self.path().join("fake-engine"))
            .env("SHELL", self.path().join("fake-shell"));
        cmd
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            let _ = fs::remove_dir_all(&self.0);
            return;
        }
        for log in ["appd.log", "logs/appd.log"] {
            let text = fs::read_to_string(self.0.join(log)).unwrap_or_default();
            let lines: Vec<&str> = text.lines().collect();
            let last = lines[lines.len().saturating_sub(40)..].join("\n");
            eprintln!("--- tail of {log}\n{last}");
        }
    }
}

struct Service(Child);

impl Service {
    fn start(home: &Home) -> Self {
        let mut cmd = home.appd_cmd();
        let child = cmd
            .env("APPD_HOOK_PORT", "0")
            .stdin(Stdio::null())
            .stderr(
                fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(home.path().join("appd.log"))
                    .unwrap(),
            )
            .spawn()
            .unwrap();
        let deadline = Instant::now() + TIMEOUT;
        while UnixStream::connect(home.path().join("run/appd.sock")).is_err() {
            assert!(Instant::now() < deadline, "appd did not open its socket");
            std::thread::sleep(Duration::from_millis(20));
        }
        Service(child)
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Window {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
    next: u64,
}

impl Window {
    fn connect(home: &Home) -> Self {
        let stream = UnixStream::connect(home.path().join("run/appd.sock")).unwrap();
        stream.set_read_timeout(Some(TIMEOUT)).unwrap();
        let mut w = Window {
            reader: BufReader::new(stream.try_clone().unwrap()),
            writer: stream,
            next: 0,
        };
        assert_eq!(w.frame()["type"], "hello");
        w.ok("hello", json!({"protocol": 1}));
        w
    }

    fn frame(&mut self) -> Value {
        let mut line = String::new();
        self.reader
            .read_line(&mut line)
            .expect("no frame from appd in time");
        serde_json::from_str(&line).unwrap()
    }

    fn send(&mut self, command: &str, mut fields: Value) -> String {
        self.next += 1;
        let id = self.next.to_string();
        fields["id"] = json!(id);
        fields["type"] = json!(command);
        writeln!(self.writer, "{fields}").unwrap();
        id
    }

    fn ok_with_events(&mut self, command: &str, fields: Value) -> (Value, Vec<Value>) {
        let id = self.send(command, fields);
        let mut events = Vec::new();
        loop {
            let f = self.frame();
            if f["type"] == "response" && f["id"] == id.as_str() {
                assert_eq!(f["success"], true, "{command} failed: {f}");
                return (f["data"].clone(), events);
            }
            events.push(f);
        }
    }

    fn ok(&mut self, command: &str, fields: Value) -> Value {
        self.ok_with_events(command, fields).0
    }

    fn wait_question(&mut self, bot: &str) -> Value {
        let deadline = Instant::now() + TIMEOUT;
        while Instant::now() < deadline {
            let opened = self.ok("open_bot", json!({"bot": bot, "limit": 1}));
            if let Some(q) = opened["questions"].as_array().and_then(|a| a.first()) {
                return q.clone();
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("timed out waiting for open question on bot {bot}");
    }

    fn wait_no_questions(&mut self, bot: &str) {
        let deadline = Instant::now() + TIMEOUT;
        while Instant::now() < deadline {
            let opened = self.ok("open_bot", json!({"bot": bot, "limit": 1}));
            if opened["questions"].as_array().is_some_and(|a| a.is_empty()) {
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("timed out waiting for questions to clear on bot {bot}");
    }
}

struct McpChild {
    child: Child,
    stdin: Option<std::process::ChildStdin>,
    stdout: BufReader<std::process::ChildStdout>,
}

impl McpChild {
    fn spawn(home: &Home, bot: &str, mode: Option<&str>) -> Self {
        let mut cmd = home.appd_cmd();
        cmd.args(["mcp", "serve", "--bot", bot]);
        if let Some(m) = mode {
            cmd.args(["--mode", m]);
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            stdin,
            stdout,
        }
    }

    fn write_json(&mut self, val: &Value) {
        let stdin = self.stdin.as_mut().expect("stdin still open");
        writeln!(stdin, "{val}").unwrap();
        stdin.flush().unwrap();
    }

    fn read_json(&mut self) -> Value {
        let mut line = String::new();
        let n = self.stdout.read_line(&mut line).unwrap();
        assert!(n > 0, "MCP server closed stdout unexpectedly");
        serde_json::from_str(&line).unwrap()
    }

    fn close_and_wait(mut self) -> std::process::ExitStatus {
        self.stdin.take();
        self.child.wait().unwrap()
    }
}

impl Drop for McpChild {
    fn drop(&mut self) {
        self.stdin.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn live_mcp_stdio_handshake_read_approval_gating_and_secret_scrubbing() {
    let home = Home::new("mcp-e2e");
    let _svc = Service::start(&home);
    let mut win = Window::connect(&home);

    let bot = win.ok("create_bot", json!({"name": "Alpha"}))["bot"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    win.ok(
        "write_memory",
        json!({"bot": bot, "name": "hello.md", "text": "hello from bate"}),
    );

    // Store a synthetic secret built at runtime (never a literal secret) via answer_secret.
    let synthetic_secret = format!("syn-val-{}-mcp", std::process::id());
    win.ok(
        "prompt",
        json!({"bot": bot, "nonce": "sec1", "text": "secret demo_secret example.com"}),
    );
    let sec_q = win.wait_question(&bot);
    let sec_qid = sec_q["question"].as_str().unwrap().to_owned();
    win.ok(
        "answer_secret",
        json!({"bot": bot, "question": sec_qid, "value": synthetic_secret}),
    );
    win.wait_no_questions(&bot);

    // Write a note containing the synthetic secret to prove MCP output scrubbing.
    win.ok(
        "write_memory",
        json!({"bot": bot, "name": "leak.md", "text": format!("before {synthetic_secret} after")}),
    );

    let mut mcp = McpChild::spawn(&home, &bot, None);

    // 1. initialize -> notifications/initialized (no reply) -> ping -> tools/list.
    mcp.write_json(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {}
    }));
    let init = mcp.read_json();
    assert_eq!(init["id"], 1);
    assert_eq!(init["result"]["protocolVersion"], "2025-03-26");
    assert_eq!(init["result"]["serverInfo"]["name"], "bate");
    assert!(init["result"]["capabilities"]["tools"].is_object());

    mcp.write_json(&json!({
        "jsonrpc": "2.0",
        "method": "notifications/initialized"
    }));
    mcp.write_json(&json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "ping"
    }));
    let ping = mcp.read_json();
    assert_eq!(
        ping["id"], 2,
        "notifications/initialized must not emit a response"
    );
    assert_eq!(ping["result"], json!({}));

    mcp.write_json(&json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "tools/list"
    }));
    let listed = mcp.read_json();
    let tool_names: Vec<&str> = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(tool_names.contains(&"memory_list"));
    assert!(tool_names.contains(&"memory_read"));
    assert!(tool_names.contains(&"memory_write"));
    assert!(tool_names.contains(&"browser"));
    assert!(tool_names.contains(&"desktop"));

    // 2. Read-only tools succeed immediately under default `Read: Always`.
    mcp.write_json(&json!({
        "jsonrpc": "2.0",
        "id": 4,
        "method": "tools/call",
        "params": {"name": "memory_list", "arguments": {}}
    }));
    let list_res = mcp.read_json();
    assert_eq!(list_res["result"]["isError"], false);
    let list_text = list_res["result"]["content"][0]["text"].as_str().unwrap();
    assert!(list_text.contains("hello.md"));
    assert!(list_text.contains("leak.md"));

    mcp.write_json(&json!({
        "jsonrpc": "2.0",
        "id": 5,
        "method": "tools/call",
        "params": {"name": "memory_read", "arguments": {"name": "hello.md"}}
    }));
    let read_res = mcp.read_json();
    assert_eq!(read_res["result"]["isError"], false);
    assert_eq!(read_res["result"]["content"][0]["text"], "hello from bate");

    // Secret values must be scrubbed from MCP tool responses.
    mcp.write_json(&json!({
        "jsonrpc": "2.0",
        "id": 6,
        "method": "tools/call",
        "params": {"name": "memory_read", "arguments": {"name": "leak.md"}}
    }));
    let leak_res = mcp.read_json();
    assert_eq!(leak_res["result"]["isError"], false);
    let leak_text = leak_res["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        !leak_text.contains(&synthetic_secret),
        "secret leaked in MCP output: {leak_text}"
    );
    assert!(
        leak_text.contains(&proto::secrets::marker("demo_secret")),
        "expected secret marker in scrubbed output: {leak_text}"
    );

    // 3. Risky/write tool triggers a real pending Question in appd under default `Write: Ask`.
    mcp.write_json(&json!({
        "jsonrpc": "2.0",
        "id": 7,
        "method": "tools/call",
        "params": {"name": "memory_write", "arguments": {"name": "gated.md", "text": "denied text"}}
    }));
    let q_deny = win.wait_question(&bot);
    assert_eq!(q_deny["kind"], "write");
    assert_eq!(q_deny["target"], "memory/gated.md");
    assert_eq!(q_deny["mcpBridge"], true);
    let deny_qid = q_deny["question"].as_str().unwrap().to_owned();
    // Before approval, the write must not have happened.
    assert!(
        !home
            .path()
            .join(format!("bots/{bot}/memory/gated.md"))
            .exists(),
        "write executed before approval"
    );
    // Deny -> MCP tool call fails closed.
    win.ok(
        "answer",
        json!({"bot": bot, "question": deny_qid, "choice": "Deny"}),
    );
    let deny_res = mcp.read_json();
    assert_eq!(deny_res["id"], 7);
    assert_eq!(deny_res["result"]["isError"], true);
    assert!(
        deny_res["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("denied by user")
    );
    assert!(
        !home
            .path()
            .join(format!("bots/{bot}/memory/gated.md"))
            .exists()
    );

    // Approve ("Allow once") -> MCP tool call succeeds.
    mcp.write_json(&json!({
        "jsonrpc": "2.0",
        "id": 8,
        "method": "tools/call",
        "params": {"name": "memory_write", "arguments": {"name": "gated.md", "text": "approved text"}}
    }));
    let q_allow = win.wait_question(&bot);
    let allow_qid = q_allow["question"].as_str().unwrap().to_owned();
    win.ok(
        "answer",
        json!({"bot": bot, "question": allow_qid, "choice": "Approve"}),
    );
    let allow_res = mcp.read_json();
    assert_eq!(allow_res["id"], 8);
    assert_eq!(allow_res["result"]["isError"], false);

    mcp.write_json(&json!({
        "jsonrpc": "2.0",
        "id": 9,
        "method": "tools/call",
        "params": {"name": "memory_read", "arguments": {"name": "gated.md"}}
    }));
    let verify_res = mcp.read_json();
    assert_eq!(verify_res["result"]["isError"], false);
    assert_eq!(verify_res["result"]["content"][0]["text"], "approved text");

    let status = mcp.close_and_wait();
    assert!(status.success(), "mcp serve exited with {status}");

    // 4. Mode-restricted server (`--mode memory`) filters tools/list and blocks out-of-mode tools.
    let mut mem_mcp = McpChild::spawn(&home, &bot, Some("memory"));
    mem_mcp.write_json(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}));
    let mem_list = mem_mcp.read_json();
    let mem_names: Vec<&str> = mem_list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        mem_names,
        vec!["memory_list", "memory_read", "memory_write"]
    );

    mem_mcp.write_json(&json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {"name": "browser", "arguments": {"action": "look"}}
    }));
    let blocked = mem_mcp.read_json();
    assert_eq!(blocked["error"]["code"], -32602);
    assert!(mem_mcp.close_and_wait().success());
}

#[test]
fn live_mcp_disconnect_cleans_up_pending_approval_card() {
    let home = Home::new("mcp-cleanup");
    let _svc = Service::start(&home);
    let mut win = Window::connect(&home);
    let bot = win.ok("create_bot", json!({"name": "Cleanup"}))["bot"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let mut mcp = McpChild::spawn(&home, &bot, None);
    mcp.write_json(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {"name": "memory_write", "arguments": {"name": "orphan.md", "text": "x"}}
    }));
    let _q = win.wait_question(&bot);
    // Drop MCP child without answering: appd must close the orphaned approval card.
    drop(mcp);
    win.wait_no_questions(&bot);
}

#[test]
fn live_cli_status_reports_stopped_and_running_daemon() {
    let home = Home::new("cli-status");

    // Daemon not running -> non-zero exit + structured JSON.
    let stopped = home.appd_cmd().args(["status", "--json"]).output().unwrap();
    assert!(!stopped.status.success());
    let stopped_json: Value = serde_json::from_slice(&stopped.stdout).unwrap();
    assert_eq!(stopped_json["running"], false);

    // Start daemon and create a bot -> exit 0 + bot listed.
    let _svc = Service::start(&home);
    let mut win = Window::connect(&home);
    let bot = win.ok("create_bot", json!({"name": "Scout"}))["bot"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let running = home.appd_cmd().args(["status", "--json"]).output().unwrap();
    assert!(running.status.success());
    let running_json: Value = serde_json::from_slice(&running.stdout).unwrap();
    assert_eq!(running_json["running"], true);
    assert_eq!(running_json["protocol"], 1);
    let bots = running_json["bots"].as_array().unwrap();
    assert_eq!(bots.len(), 1);
    assert_eq!(bots[0]["id"], bot);
    assert_eq!(bots[0]["name"], "Scout");
    assert_eq!(bots[0]["state"], "idle");

    let human = home.appd_cmd().args(["status"]).output().unwrap();
    assert!(human.status.success());
    let text = String::from_utf8(human.stdout).unwrap();
    assert!(text.contains("Bate service: running"));
    assert!(text.contains("Scout"));
}

#[test]
fn live_cli_run_completion_timeout_cancel_and_detach() {
    let home = Home::new("cli-run");
    let _svc = Service::start(&home);
    let mut win = Window::connect(&home);
    let bot = win.ok("create_bot", json!({"name": "Runner"}))["bot"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // 1. Synchronous run by bot name -> exit 0 + final answer.
    let ok_out = home
        .appd_cmd()
        .args(["run", "--bot", "Runner", "--json", "say hello from cli"])
        .output()
        .unwrap();
    assert!(
        ok_out.status.success(),
        "run failed: {}",
        String::from_utf8_lossy(&ok_out.stderr)
    );
    let ok_json: Value = serde_json::from_slice(&ok_out.stdout).unwrap();
    assert_eq!(ok_json["bot"], bot);
    assert_eq!(ok_json["outcome"], "done");
    assert_eq!(ok_json["answer"], "hello from cli");
    assert!(ok_json["error"].is_null());

    // 2. Timeout without `--detach` cancels the active run cleanly via `abort`.
    let timed_out = home
        .appd_cmd()
        .args(["run", "--bot", &bot, "--timeout", "1", "--json", "work"])
        .output()
        .unwrap();
    assert!(!timed_out.status.success());
    let to_json: Value = serde_json::from_slice(&timed_out.stdout).unwrap();
    assert_eq!(to_json["outcome"], "timeout");
    assert!(to_json["error"].as_str().unwrap().contains("timed out"));

    let deadline = Instant::now() + TIMEOUT;
    loop {
        let bots = win.ok("list_bots", json!({}))["bots"].clone();
        if bots[0]["busy"] == false {
            break;
        }
        assert!(Instant::now() < deadline, "timed-out run remained busy");
        std::thread::sleep(Duration::from_millis(25));
    }
    let ops = fs::read_to_string(home.path().join(format!("bots/{bot}/ops.log"))).unwrap();
    assert!(
        ops.lines().any(|l| l == "abort"),
        "expected abort in ops.log, got:\n{ops}"
    );

    // 3. `--detach` returns immediately without cancelling the running turn.
    let detached = home
        .appd_cmd()
        .args(["run", "--bot", &bot, "--detach", "--json", "work"])
        .output()
        .unwrap();
    assert!(detached.status.success());
    let det_json: Value = serde_json::from_slice(&detached.stdout).unwrap();
    assert_eq!(det_json["outcome"], "detached");

    let deadline = Instant::now() + TIMEOUT;
    loop {
        let bots = win.ok("list_bots", json!({}))["bots"].clone();
        if bots[0]["busy"] == true {
            break;
        }
        assert!(Instant::now() < deadline, "detached run never started");
        std::thread::sleep(Duration::from_millis(25));
    }
    win.ok("abort", json!({"bot": bot}));
}

#[test]
fn live_cli_browser_routes_through_approval_gate() {
    let home = Home::new("cli-browser");
    let _svc = Service::start(&home);
    let mut win = Window::connect(&home);
    let bot = win.ok("create_bot", json!({"name": "WebBot"}))["bot"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let child = home
        .appd_cmd()
        .args(["browser", "--bot", &bot, "--json", "look"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    // Default Connector level is Ask, so `appd browser` must raise a real approval card.
    let q = win.wait_question(&bot);
    assert_eq!(q["kind"], "connector");
    assert_eq!(q["target"], "browser");
    assert_eq!(q["mcpBridge"], true);
    let qid = q["question"].as_str().unwrap().to_owned();
    win.ok(
        "answer",
        json!({"bot": bot, "question": qid, "choice": "Deny"}),
    );

    let out = child.wait_with_output().unwrap();
    assert!(!out.status.success());
    let parsed: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(parsed["ok"], false);
    assert!(parsed["error"].as_str().unwrap().contains("denied by user"));
}

#[test]
fn live_mcp_pause_cancels_pending_approval_and_rejects_client() {
    let home = Home::new("mcp-pause");
    let _svc = Service::start(&home);
    let mut win = Window::connect(&home);
    let bot = win.ok("create_bot", json!({"name": "Pausable"}))["bot"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let mut mcp = McpChild::spawn(&home, &bot, None);
    mcp.write_json(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {"name": "memory_write", "arguments": {"name": "paused.md", "text": "must not write"}}
    }));
    let q = win.wait_question(&bot);
    let qid = q["question"].as_str().unwrap().to_owned();
    assert_eq!(q["mcpBridge"], true);

    // Pausing the bot must close the open approval card (emitting `question_closed`) and reject the
    // waiting MCP client cleanly.
    let (_, events) = win.ok_with_events("set_paused", json!({"bot": bot, "paused": true}));
    assert!(
        events.iter().any(|ev| {
            ev["type"] == "question_closed"
                && ev["bot"] == bot.as_str()
                && ev["question"] == qid.as_str()
        }),
        "expected question_closed broadcast when pausing bot, got events: {events:?}"
    );
    win.wait_no_questions(&bot);

    let paused_res = mcp.read_json();
    assert_eq!(paused_res["id"], 1);
    assert_eq!(paused_res["result"]["isError"], true);
    let err_text = paused_res["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        err_text.contains("the bot is paused"),
        "expected paused error, got: {err_text}"
    );
    assert!(
        !home
            .path()
            .join(format!("bots/{bot}/memory/paused.md"))
            .exists(),
        "write must not execute when bot is paused"
    );

    // Subsequent MCP calls while paused are also rejected immediately.
    mcp.write_json(&json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {"name": "memory_list", "arguments": {}}
    }));
    let second_res = mcp.read_json();
    assert_eq!(second_res["id"], 2);
    assert_eq!(second_res["result"]["isError"], true);
    assert!(
        second_res["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("the bot is paused")
    );

    assert!(mcp.close_and_wait().success());
}
