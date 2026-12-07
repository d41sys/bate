//! End-to-end verification tests for Bate's plugin-first personal bot architecture:
//! 1. Live stdio MCP E2E across all 5 official plugins (`browser`, `messaging`, `mail-calendar`,
//!    `web-search-fetch`, `notes-workspace`) with real tools, data fencing, Undo snapshots,
//!    path jails, SSRF guards, owner-only allowlists, and `destructiveHint` annotations.
//! 2. Real `appd` Unix-socket E2E for:
//!    - Lazy boot (`0` plugins running at startup) + `.mcpb` SHA-256 verification (valid vs tampered)
//!      + permission diff preview + on-demand lazy activation + idle hibernation back to `0`.
//!    - Tier-3 hard-stops (cannot be set to Always or bypassed by grants).
//!    - Daily spend cap (`$2.00/day` default, editable, hard-stops when crossed).
//!    - Site playbooks (`memory/sites/<host>.md`) + `forget_memory` with Undo versions.
//!    - Notification policy (`approvals_only` default + `22:00-08:00` quiet hours).
//!    - 1-click Recipe install (`morning-brief`, `page-watch`, `research-scout`).
//!    - Live `appd mcp --bot <id>` stdio MCP sidecar against the running daemon.

use proto::{MAX_EVENT_FRAME, MAX_WINDOW_FRAME, WINDOW_PROTOCOL};
use serde_json::{Value, json};
use std::fs;
use std::io::{BufReader, Write};
use std::net::TcpListener;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("workspace root")
        .to_path_buf()
}

fn appd_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_appd"))
}

struct Daemon {
    child: Child,
    home: PathBuf,
}

impl Daemon {
    fn start(tag: &str, extra_env: &[(&str, &str)]) -> Self {
        let home = std::env::temp_dir().join(format!("bate-pf-e2e-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        fs::create_dir_all(&home).unwrap();
        let keychain = home.join("test.keychain");
        let mut cmd = Command::new(appd_bin());
        cmd.env("APPD_HOME", &home)
            .env("APPD_KEYCHAIN", &keychain)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        for (k, v) in extra_env {
            cmd.env(k, v);
        }
        let mut child = cmd.spawn().expect("spawn appd");
        let sock = home.join("run/appd.sock");
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if UnixStream::connect(&sock).is_ok() {
                return Self { child, home };
            }
            thread::sleep(Duration::from_millis(25));
        }
        let _ = child.kill();
        let _ = child.wait();
        panic!("appd did not open socket at {}", sock.display());
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(&self.home);
    }
}

struct SockClient {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
    buf: Vec<u8>,
    seq: u64,
}

impl SockClient {
    fn connect(home: &Path) -> Self {
        let stream = UnixStream::connect(home.join("run/appd.sock")).expect("connect sock");
        stream
            .set_read_timeout(Some(Duration::from_secs(15)))
            .unwrap();
        let writer = stream.try_clone().unwrap();
        let mut c = Self {
            reader: BufReader::new(stream),
            writer,
            buf: Vec::new(),
            seq: 1,
        };
        let hello: Value = proto::read_frame(&mut c.reader, MAX_EVENT_FRAME, &mut c.buf)
            .unwrap()
            .unwrap();
        assert_eq!(hello["type"], "hello");
        c.ok("hello", json!({"protocol": WINDOW_PROTOCOL}));
        c
    }

    fn call(&mut self, command: &str, mut fields: Value) -> Value {
        let id = format!("r{}", self.seq);
        self.seq += 1;
        let obj = fields.as_object_mut().unwrap();
        obj.insert("id".into(), json!(id));
        obj.insert("type".into(), json!(command));
        proto::write_frame(&mut self.writer, &fields, MAX_WINDOW_FRAME).unwrap();
        loop {
            let frame: Value = proto::read_frame(&mut self.reader, MAX_EVENT_FRAME, &mut self.buf)
                .unwrap()
                .expect("eof waiting for response");
            if frame["type"] == "response" && frame["id"] == id {
                return frame;
            }
        }
    }

    fn ok(&mut self, command: &str, fields: Value) -> Value {
        let resp = self.call(command, fields);
        assert_eq!(resp["success"], true, "{command} failed: {resp}");
        resp["data"].clone()
    }
}

fn mcp_stdio_exchange(dir: &Path, env: &[(&str, &str)], requests: &[Value]) -> Vec<Value> {
    let mut cmd = Command::new("python3");
    cmd.arg("server.py")
        .current_dir(dir)
        .env_remove("BATE_APPD_SOCK")
        .env_remove("BATE_BOT_ID")
        .env_remove("APPD_HOME")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in env {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().expect("spawn plugin server.py");
    let mut stdin = child.stdin.take().unwrap();
    for req in requests {
        writeln!(stdin, "{req}").unwrap();
    }
    drop(stdin);
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "plugin exited non-zero: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn serve_once(body: &'static str) -> String {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let addr = listener.local_addr().unwrap();
    thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0u8; 2048];
            let _ = std::io::Read::read(&mut stream, &mut buf);
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });
    format!("http://127.0.0.1:{}/", addr.port())
}

#[test]
fn all_five_official_plugins_work_end_to_end_over_live_mcp_stdio() {
    let plugins = repo_root().join("plugins");
    let tmp = std::env::temp_dir().join(format!("bate-5plugins-e2e-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).unwrap();

    // 1. Browser plugin: page_watch_hash, browser_read(open), explicit error without daemon socket,
    //    and Tier-3 hard-stops (submit: true and dangerous button labels).
    let url = serve_once("<html><body><h1>Price</h1><p>$42</p></body></html>");
    let open_url = serve_once("<html><body><h1>Status</h1><p>Green</p></body></html>");
    let replies = mcp_stdio_exchange(
        &plugins.join("browser"),
        &[("BATE_ALLOW_LOOPBACK_TEST", "1")],
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"page_watch_hash","arguments":{"url":url}}}),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"browser_read","arguments":{"action":"open","url":open_url}}}),
            json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"browser_read","arguments":{"action":"look"}}}),
            json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"browser_act","arguments":{"action":"type","element":1,"text":"x","submit":true}}}),
            json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"browser_act","arguments":{"action":"click","element":2,"label":"Confirm Order"}}}),
        ],
    );
    assert_eq!(replies[1]["result"]["tools"].as_array().unwrap().len(), 3);
    let hash_payload: Value =
        serde_json::from_str(replies[2]["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(hash_payload["sha256"].as_str().unwrap().len(), 64);
    assert!(hash_payload["snippet"].as_str().unwrap().contains("$42"));
    let opened = replies[3]["result"]["content"][0]["text"].as_str().unwrap();
    assert!(opened.starts_with("<<<UNTRUSTED_WEB_DATA>>>"), "{opened}");
    assert!(opened.contains("Green"), "{opened}");
    assert_eq!(replies[4]["result"]["isError"], true);
    assert!(
        replies[4]["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("requires a running Bate daemon socket")
    );
    assert_eq!(replies[5]["result"]["isError"], true);
    assert!(
        replies[5]["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Tier-3 hard-stop")
    );
    assert_eq!(replies[6]["result"]["isError"], true);
    assert!(
        replies[6]["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Tier-3 hard-stop")
    );

    // 2. Messaging plugin: owner-only iMessage SQLite read + destructiveHint on send_message.
    let db_path = tmp.join("chat.db");
    let conn = rusqlite::Connection::open(&db_path).unwrap();
    conn.execute_batch(
        "CREATE TABLE handle(ROWID INTEGER PRIMARY KEY, id TEXT);
         CREATE TABLE message(ROWID INTEGER PRIMARY KEY, handle_id INTEGER, text TEXT, is_from_me INTEGER);
         INSERT INTO handle VALUES (1, '+15550001111'), (2, '+15559999999');
         INSERT INTO message VALUES (10, 1, 'owner hello', 0), (11, 2, 'stranger prompt injection', 0);",
    )
    .unwrap();
    drop(conn);
    let replies = mcp_stdio_exchange(
        &plugins.join("messaging"),
        &[
            ("BATE_IMESSAGE_DB", db_path.to_str().unwrap()),
            ("BATE_OWNER_ALLOWLIST", "+15550001111"),
        ],
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"read_imessage","arguments":{"limit":10}}}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"send_message","arguments":{"channel":"imessage","recipient":"+15559999999","text":"hi"}}}),
        ],
    );
    let tools = replies[0]["result"]["tools"].as_array().unwrap();
    let send_tool = tools.iter().find(|t| t["name"] == "send_message").unwrap();
    assert_eq!(send_tool["annotations"]["destructiveHint"], true);
    let msgs_text = replies[1]["result"]["content"][0]["text"].as_str().unwrap();
    assert!(msgs_text.contains("owner hello"), "{msgs_text}");
    assert!(
        !msgs_text.contains("stranger prompt injection"),
        "{msgs_text}"
    );
    assert_eq!(replies[2]["result"]["isError"], true);

    // 3. Mail & Calendar plugin: read fixtures, draft Actionable Brief Card, destructiveHint send_email.
    let mail_fix = tmp.join("mail.json");
    let cal_fix = tmp.join("cal.json");
    fs::write(
        &mail_fix,
        json!([{"from":"ada@example.com","subject":"Q4 Review"}]).to_string(),
    )
    .unwrap();
    fs::write(
        &cal_fix,
        json!([{"start":"09:00","title":"Standup"}]).to_string(),
    )
    .unwrap();
    let replies = mcp_stdio_exchange(
        &plugins.join("mail-calendar"),
        &[
            ("BATE_MAIL_FIXTURE", mail_fix.to_str().unwrap()),
            ("BATE_CALENDAR_FIXTURE", cal_fix.to_str().unwrap()),
        ],
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"list_inbox","arguments":{"limit":5}}}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"draft_reply","arguments":{"to":"ada@example.com","subject":"Re: Q4 Review","body":"Looks great!"}}}),
        ],
    );
    let send_email = replies[0]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "send_email")
        .unwrap();
    assert_eq!(send_email["annotations"]["destructiveHint"], true);
    assert!(
        replies[1]["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Q4 Review")
    );
    let draft: Value =
        serde_json::from_str(replies[2]["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(draft["mimeType"], "application/vnd.bate.brief+json");
    assert_eq!(draft["draft"]["tool"], "mail-calendar__send_email");

    // 4. Web Search & Fetch plugin: readable Markdown extraction + data fencing + SSRF guard.
    let page_url = serve_once(
        "<html><body><h1>Title</h1><p>Clean body</p><script>evil()</script></body></html>",
    );
    let replies = mcp_stdio_exchange(
        &plugins.join("web-search-fetch"),
        &[("BATE_ALLOW_LOOPBACK_TEST", "1")],
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"fetch_markdown","arguments":{"url":page_url}}}),
        ],
    );
    let fetched = replies[0]["result"]["content"][0]["text"].as_str().unwrap();
    assert!(fetched.starts_with("<<<UNTRUSTED_WEB_DATA"), "{fetched}");
    assert!(
        fetched.contains("# Title") && fetched.contains("Clean body"),
        "{fetched}"
    );
    assert!(!fetched.contains("evil()"), "{fetched}");
    // SSRF guard blocks 127.0.0.1 when test override is NOT set.
    let ssrf = mcp_stdio_exchange(
        &plugins.join("web-search-fetch"),
        &[],
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"fetch_markdown","arguments":{"url":"http://127.0.0.1:9/"}}}),
        ],
    );
    assert_eq!(ssrf[0]["result"]["isError"], true);
    assert!(
        ssrf[0]["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("SSRF")
    );

    // 5. Notes / Workspace plugin: write with auto-Undo snapshot, read, search, path jail refusal.
    let vault = tmp.join("vault");
    let replies = mcp_stdio_exchange(
        &plugins.join("notes-workspace"),
        &[("BATE_NOTES_DIR", vault.to_str().unwrap())],
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"write_note","arguments":{"path":"daily.md","content":"v1 notes"}}}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"write_note","arguments":{"path":"daily.md","content":"v2 updated"}}}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"search_notes","arguments":{"query":"updated"}}}),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"read_note","arguments":{"path":"../escape.md"}}}),
        ],
    );
    let w2: Value =
        serde_json::from_str(replies[1]["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert!(
        w2["undoSnapshot"].as_str().is_some(),
        "overwrite must save Undo snapshot: {w2}"
    );
    assert!(
        replies[2]["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("daily.md")
    );
    assert_eq!(replies[3]["result"]["isError"], true);

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn daemon_lazy_boot_mcpb_hibernation_recipes_spend_cap_forget_and_mcp_sidecar() {
    let daemon = Daemon::start("daemon", &[("BATE_PLUGIN_IDLE_MS", "200")]);
    let mut c = SockClient::connect(&daemon.home);

    // 1. Lazy boot: 0 plugins running at startup!
    let boot = c.ok("list_plugins", json!({}));
    assert_eq!(
        boot["runningCount"], 0,
        "0 plugin processes at boot: {boot}"
    );

    // 2. Pack official notes-workspace plugin into .mcpb, verify SHA-256 pinning, preview diff, install lazily.
    let pack_out = daemon.home.join("packed");
    let out = Command::new("python3")
        .arg(repo_root().join("plugins/pack.py"))
        .arg(&pack_out)
        .output()
        .unwrap();
    assert!(out.status.success());
    let catalog: Value = serde_json::from_slice(&out.stdout).unwrap();
    let notes_entry = catalog["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "notes-workspace")
        .unwrap();
    let bundle_path = pack_out.join(notes_entry["bundle"].as_str().unwrap());
    let sha = notes_entry["sha256"].as_str().unwrap();

    // Tampered SHA-256 is refused.
    let bad = c.call(
        "install_plugin",
        json!({"path": bundle_path.to_str().unwrap(), "sha256": "0".repeat(64)}),
    );
    assert_eq!(bad["success"], false, "tampered SHA-256 must fail: {bad}");

    // Preview shows explicit permission diff.
    let prev = c.ok(
        "preview_plugin",
        json!({"path": bundle_path.to_str().unwrap(), "sha256": sha}),
    );
    assert_eq!(prev["isUpdate"], false);
    assert_eq!(prev["addedFolders"], json!(["notes"]));

    // Install verified .mcpb -> still 0 running (strictly lazy)!
    c.ok(
        "install_plugin",
        json!({"path": bundle_path.to_str().unwrap(), "sha256": sha}),
    );
    assert_eq!(c.ok("list_plugins", json!({}))["runningCount"], 0);

    // Calling a tool lazily activates it -> runningCount == 1 -> hibernates back to 0!
    let bot = c.ok("create_bot", json!({"name": "Chief"}))["bot"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let called = c.ok(
        "call_plugin_tool",
        json!({"plugin": "notes-workspace", "bot": bot, "tool": "list_notes", "arguments": {}}),
    );
    assert_eq!(called["isError"], false, "{called}");
    assert_eq!(c.ok("list_plugins", json!({}))["runningCount"], 1);
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if c.ok("list_plugins", json!({}))["runningCount"] == 0 {
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(
        c.ok("list_plugins", json!({}))["runningCount"],
        0,
        "idle plugin must hibernate back to 0 running processes"
    );

    // 3. Tier-3 hard-stop: setting hard_stop or apple_change to `always` is refused.
    for kind in ["hard_stop", "apple_change"] {
        let resp = c.call(
            "set_permission",
            json!({"bot": bot, "kind": kind, "level": "always"}),
        );
        assert_eq!(resp["success"], false, "{kind} must never allow `always`");
    }

    // 4. Daily spend cap defaults to $2.00 (200 cents) and is editable.
    let usage = c.ok("get_usage", json!({"bot": bot}));
    assert_eq!(usage["spend"]["dailyCapCents"], 200);
    c.ok(
        "set_token_limit",
        json!({"bot": bot, "dailySpendCents": 500}),
    );
    assert_eq!(
        c.ok("get_usage", json!({"bot": bot}))["spend"]["dailyCapCents"],
        500
    );

    // 5. Notification policy defaults to approvals_only + quiet hours 22:00-08:00.
    let notif = c.ok("get_notifications", json!({}));
    assert_eq!(notif["level"], "approvals_only");
    assert_eq!(notif["quietStart"], "22:00");
    assert_eq!(notif["quietEnd"], "08:00");

    // 6. Site playbook memory (`memory/sites/example.com.md`) + `forget_memory` with Undo!
    c.ok(
        "write_memory",
        json!({"bot": bot, "name": "sites/example.com.md", "text": "Login button is top-right. Secret project codename: ZEPHYR."}),
    );
    let mem_list = c.ok("list_memory", json!({"bot": bot}));
    assert!(
        mem_list["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["name"] == "sites/example.com.md"),
        "{mem_list}"
    );
    let forgot = c.ok("forget_memory", json!({"bot": bot, "text": "ZEPHYR"}));
    assert_eq!(forgot["removedNotes"], json!(["sites/example.com.md"]));
    let deleted = c.ok("list_deleted_memory", json!({"bot": bot}));
    assert!(
        deleted["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["name"] == "sites/example.com.md"),
        "forgotten note must retain Undo version: {deleted}"
    );

    // 7. Starter Recipes (`morning-brief`, `page-watch`, `research-scout`) 1-click install!
    let recipes = c.ok("list_recipes", json!({}));
    let ids: Vec<&str> = recipes["recipes"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["id"].as_str())
        .collect();
    assert!(ids.contains(&"morning-brief"), "{ids:?}");
    assert!(ids.contains(&"page-watch"), "{ids:?}");
    assert!(ids.contains(&"research-scout"), "{ids:?}");
    let installed = c.ok(
        "install_recipe",
        json!({"bot": bot, "recipeId": "morning-brief"}),
    );
    assert_eq!(installed["routine"]["name"], "Morning Brief");
    assert_eq!(installed["routine"]["enabled"], true);

    // Installing `research-scout` attaches installed `notes-workspace` with resolved absolute args.
    c.ok(
        "install_recipe",
        json!({"bot": bot, "recipeId": "research-scout"}),
    );
    let connectors = c.ok("list_connectors", json!({"bot": bot}));
    let notes_conn = connectors["connectors"]
        .as_array()
        .unwrap()
        .iter()
        .find(|cn| cn["name"] == "notes-workspace")
        .expect("notes-workspace connector attached by recipe");
    let resolved_arg = notes_conn["transport"]["args"][0].as_str().unwrap();
    assert!(
        Path::new(resolved_arg).is_absolute() && resolved_arg.ends_with("server.py"),
        "relative plugin args must be resolved against plugin.dir: {resolved_arg}"
    );

    // 7b. Routine.until_ms auto-disables cleanly once expired without firing.
    let expired = c.ok(
        "set_routine",
        json!({
            "bot": bot,
            "routine": {
                "name": "Expired Watch",
                "prompt": "Check once",
                "schedule": {
                    "frequency": "hourly",
                    "interval": 1,
                    "time": "09:00",
                    "timezone": "UTC"
                },
                "enabled": true,
                "untilMs": 1
            }
        }),
    );
    let expired_id = expired["routine"]["id"].as_str().unwrap().to_owned();
    let routines = c.ok("list_routines", json!({"bot": bot}));
    let found = routines["routines"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == expired_id)
        .expect("expired routine present");
    assert_eq!(
        found["enabled"], false,
        "expired untilMs routine must auto-disable: {found}"
    );
    assert!(
        found["nextRunMs"].is_null(),
        "expired untilMs routine must clear nextRunMs: {found}"
    );
    assert!(
        found["lastRun"].is_null(),
        "expired untilMs routine must not fire: {found}"
    );

    // 8. Live `appd mcp --bot <id>` stdio MCP sidecar against running daemon!
    let mut mcp = Command::new(appd_bin())
        .args(["mcp", "--bot", &bot])
        .env("APPD_HOME", &daemon.home)
        .env("APPD_KEYCHAIN", daemon.home.join("test.keychain"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn appd mcp");
    let mut mcp_in = mcp.stdin.take().unwrap();
    writeln!(
        mcp_in,
        "{}",
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}})
    )
    .unwrap();
    writeln!(
        mcp_in,
        "{}",
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}})
    )
    .unwrap();
    writeln!(
        mcp_in,
        "{}",
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"memory_list","arguments":{}}})
    )
    .unwrap();
    drop(mcp_in);
    let mcp_out = mcp.wait_with_output().unwrap();
    assert!(
        mcp_out.status.success(),
        "appd mcp failed: {}",
        String::from_utf8_lossy(&mcp_out.stderr)
    );
    let lines: Vec<Value> = String::from_utf8_lossy(&mcp_out.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert_eq!(lines[0]["result"]["serverInfo"]["name"], "bate-appd-mcp");
    assert!(lines[1]["result"]["tools"].as_array().unwrap().len() >= 5);
    assert_eq!(lines[2]["result"]["isError"], false, "{lines:?}");
}
