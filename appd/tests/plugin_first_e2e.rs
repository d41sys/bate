//! End-to-end verification tests for Bate's plugin-first personal bot architecture:
//! 1. Live stdio MCP E2E across all 4 official plugins (`browser`, `messaging`, `mail-calendar`,
//!    `web-search-fetch`) with real tools, data fencing, SSRF guards, owner-only allowlists, and `destructiveHint` annotations.
//! 2. Real `appd` Unix-socket E2E for:
//!    - Lazy boot (`0` plugins running at startup) + `.mcpb` SHA-256 verification (valid vs tampered)
//!      + permission diff preview + on-demand lazy activation + idle hibernation back to `0`.
//!    - Tier-3 hard-stops (cannot be set to Always or bypassed by grants).
//!    - Spend limit (`$2.00/day` default, editable).
//!    - Site playbooks (`memory/sites/<host>.md`) + `forget_memory` with Undo versions.
//!    - Notification policy (`approvals_only` default + `22:00-08:00` quiet hours).
//!    - 1-click Recipe install (`daily-check-in`, `morning-brief`, `page-watch`, `research-scout`).
//!    - Live `appd mcp --bot <id>` stdio MCP sidecar against the running daemon.

#[path = "support/stand_ins.rs"]
mod stand_ins;

use proto::{MAX_EVENT_FRAME, MAX_WINDOW_FRAME, WINDOW_PROTOCOL};
use serde_json::{Value, json};
use std::fs;
use std::io::{BufReader, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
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
        let mut cmd = stand_ins::appd(&home);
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
        stand_ins::assert_unreached(&self.home);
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
fn all_official_plugins_work_end_to_end_over_live_mcp_stdio() {
    let plugins = repo_root().join("plugins");
    let tmp = std::env::temp_dir().join(format!("bate-plugins-e2e-{}", std::process::id()));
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

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn daemon_lazy_boot_mcpb_hibernation_recipes_spend_cap_forget_and_mcp_sidecar() {
    // Installing Morning Brief reads Mail and Calendar once: never the real ones.
    let apple = std::env::temp_dir().join(format!("bate-e2e-osascript-{}", std::process::id()));
    fs::write(&apple, "#!/bin/sh\necho ok\n").unwrap();
    fs::set_permissions(&apple, fs::Permissions::from_mode(0o755)).unwrap();
    let daemon = Daemon::start(
        "daemon",
        &[
            ("BATE_PLUGIN_IDLE_MS", "3000"),
            ("BATE_OSASCRIPT", apple.to_str().unwrap()),
        ],
    );
    let mut c = SockClient::connect(&daemon.home);

    // 1. Lazy boot: 0 plugins running at startup!
    let boot = c.ok("list_plugins", json!({}));
    assert_eq!(
        boot["runningCount"], 0,
        "0 plugin processes at boot: {boot}"
    );

    // 2. Pack official web-search-fetch plugin into .mcpb, verify SHA-256 pinning, preview diff, install lazily.
    let pack_out = daemon.home.join("packed");
    let out = Command::new("python3")
        .arg(repo_root().join("plugins/pack.py"))
        .arg(&pack_out)
        .output()
        .unwrap();
    assert!(out.status.success());
    let catalog: Value = serde_json::from_slice(&out.stdout).unwrap();
    let entry = catalog["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "web-search-fetch")
        .unwrap();
    let bundle_path = pack_out.join(entry["bundle"].as_str().unwrap());
    let sha = entry["sha256"].as_str().unwrap();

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
    assert_eq!(prev["addedHosts"], json!(["*"]));

    // Install verified .mcpb -> still 0 running (strictly lazy)!
    c.ok(
        "install_plugin",
        json!({"path": bundle_path.to_str().unwrap(), "sha256": sha}),
    );
    assert_eq!(c.ok("list_plugins", json!({}))["runningCount"], 0);

    // Calling a tool without explicit approval or permission grant is refused; with approval
    // it lazily activates -> runningCount == 1 -> hibernates back to 0!
    let bot = c.ok("create_bot", json!({"name": "Chief"}))["bot"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let unapproved = c.call(
        "call_plugin_tool",
        json!({"plugin": "web-search-fetch", "bot": bot, "tool": "fetch_markdown", "arguments": {"url": "http://127.0.0.1/"}}),
    );
    assert_eq!(unapproved["success"], false, "{unapproved}");
    assert_eq!(unapproved["code"], "approval_required", "{unapproved}");
    assert_eq!(c.ok("list_plugins", json!({}))["runningCount"], 0);

    let called = c.ok(
        "call_plugin_tool",
        json!({"plugin": "web-search-fetch", "bot": bot, "tool": "fetch_markdown", "arguments": {"url": "http://127.0.0.1/"}, "approved": true}),
    );
    // The plugin ran and refused a local address: nothing went to the network.
    assert!(called.to_string().contains("SSRF"), "{called}");
    assert_eq!(c.ok("list_plugins", json!({}))["runningCount"], 1);
    let deadline = Instant::now() + Duration::from_secs(20);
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

    // 4. The spend limit is $2.00 (200 cents) and is editable.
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
    let preview = c.ok(
        "forget_memory",
        json!({"bot": bot, "text": "ZEPHYR", "dryRun": true}),
    );
    let forgot = c.ok(
        "forget_memory",
        json!({"bot": bot, "text": "ZEPHYR", "revision": preview["revision"]}),
    );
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

    // 7. Starter Recipes (`daily-check-in`, `morning-brief`, `page-watch`, `research-scout`) 1-click install!
    let recipes = c.ok("list_recipes", json!({}));
    let ids: Vec<&str> = recipes["recipes"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["id"].as_str())
        .collect();
    assert!(ids.contains(&"daily-check-in"), "{ids:?}");
    assert!(ids.contains(&"morning-brief"), "{ids:?}");
    assert!(ids.contains(&"page-watch"), "{ids:?}");
    assert!(ids.contains(&"research-scout"), "{ids:?}");
    let installed = c.ok(
        "install_recipe",
        json!({"bot": bot, "recipeId": "morning-brief", "grant": ["mail", "calendar"]}),
    );
    assert_eq!(installed["routine"]["name"], "Morning Brief");
    assert_eq!(installed["routine"]["enabled"], true);

    // A recipe of the person's own that needs a bundle that is not there: nothing of it is installed.
    let scout = json!({"bot": bot, "markdown": "---\nid: my-scout\nname: My Scout\ndescription: d\nplugins:\n  - web-search-fetch\n  - browser\n---\nLook it up.\n"});
    let refused = c.call("install_recipe", scout.clone());
    assert_eq!(refused["code"], "missing_dependency", "{refused}");
    let connectors = c.ok("list_connectors", json!({"bot": bot}));
    assert_eq!(connectors["connectors"], json!([]), "{connectors}");
    for entry in ["web-search-fetch", "browser"] {
        c.ok(
            "install_plugin",
            json!({"path": repo_root().join("plugins").join(entry)}),
        );
    }
    // With them, it attaches `web-search-fetch` with resolved absolute args.
    c.ok("install_recipe", scout);
    let connectors = c.ok("list_connectors", json!({"bot": bot}));
    let conn = connectors["connectors"]
        .as_array()
        .unwrap()
        .iter()
        .find(|cn| cn["name"] == "web-search-fetch")
        .expect("web-search-fetch connector attached by recipe");
    let resolved_arg = conn["transport"]["args"][0].as_str().unwrap();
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
    let mut mcp = stand_ins::appd(&daemon.home)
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
    assert_eq!(lines[0]["result"]["serverInfo"]["name"], "bate");
    assert!(lines[1]["result"]["tools"].as_array().unwrap().len() >= 5);
    assert_eq!(lines[2]["result"]["isError"], false, "{lines:?}");
}

fn serve_redirect(location: String) -> String {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let addr = listener.local_addr().unwrap();
    thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0u8; 2048];
            let _ = std::io::Read::read(&mut stream, &mut buf);
            let resp = format!(
                "HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });
    format!("http://127.0.0.1:{}/start", addr.port())
}

fn serve_redirect_loop(max_accepts: usize) -> String {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let addr = listener.local_addr().unwrap();
    let port = addr.port();
    thread::spawn(move || {
        for step in 1..=max_accepts {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 2048];
                let _ = std::io::Read::read(&mut stream, &mut buf);
                let resp = format!(
                    "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{port}/hop-{step}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        }
    });
    format!("http://127.0.0.1:{port}/hop-0")
}

#[test]
fn security_regressions_ssrf_redirects_allowlist_traversal_and_act_brief() {
    let plugins = repo_root().join("plugins");

    // 1. SSRF blocking: unspecified (0.0.0.0 / ::), CGNAT (100.64.0.1), link-local (169.254.169.254),
    //    multicast (224.0.0.1), AND 302 redirect hops + redirect-count cap in BOTH browser & web-search-fetch.
    let blocked_urls = [
        "http://0.0.0.0/",
        "http://[::]/",
        "http://100.64.0.1/",
        "http://169.254.169.254/latest/meta-data/",
        "http://224.0.0.1/",
    ];
    for (plugin_dir, tool_name) in [
        ("browser", "page_watch_hash"),
        ("web-search-fetch", "fetch_markdown"),
    ] {
        let reqs: Vec<Value> = blocked_urls
            .iter()
            .enumerate()
            .map(|(i, url)| {
                json!({
                    "jsonrpc": "2.0",
                    "id": i + 1,
                    "method": "tools/call",
                    "params": {"name": tool_name, "arguments": {"url": url}}
                })
            })
            .collect();
        let replies = mcp_stdio_exchange(&plugins.join(plugin_dir), &[], &reqs);
        assert_eq!(replies.len(), blocked_urls.len());
        for (url, reply) in blocked_urls.iter().zip(replies.iter()) {
            assert_eq!(
                reply["result"]["isError"], true,
                "{plugin_dir}/{tool_name} must block {url}: {reply}"
            );
            let msg = reply["result"]["content"][0]["text"].as_str().unwrap();
            assert!(
                msg.contains("SSRF"),
                "{plugin_dir}/{tool_name} error for {url} should mention SSRF: {msg}"
            );
        }

        // Redirect SSRF bypass: initial loopback URL is permitted under BATE_ALLOW_LOOPBACK_TEST=1,
        // but 302 Location -> 169.254.169.254 or 100.64.0.1 MUST be blocked on the redirect hop!
        let redir_meta = serve_redirect("http://169.254.169.254/latest/meta-data/".into());
        let redir_cgnat = serve_redirect("http://100.64.0.1/secret".into());
        let redir_loop = serve_redirect_loop(8);
        let redir_replies = mcp_stdio_exchange(
            &plugins.join(plugin_dir),
            &[("BATE_ALLOW_LOOPBACK_TEST", "1")],
            &[
                json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":tool_name,"arguments":{"url":redir_meta}}}),
                json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":tool_name,"arguments":{"url":redir_cgnat}}}),
                json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":tool_name,"arguments":{"url":redir_loop}}}),
            ],
        );
        for (label, reply) in [
            ("redirect->metadata", &redir_replies[0]),
            ("redirect->cgnat", &redir_replies[1]),
        ] {
            assert_eq!(
                reply["result"]["isError"], true,
                "{plugin_dir}/{tool_name} {label} must be blocked: {reply}"
            );
            let msg = reply["result"]["content"][0]["text"].as_str().unwrap();
            assert!(
                msg.contains("SSRF"),
                "{plugin_dir}/{tool_name} {label} must mention SSRF: {msg}"
            );
        }
        assert_eq!(
            redir_replies[2]["result"]["isError"], true,
            "{plugin_dir}/{tool_name} excessive redirects must be blocked: {}",
            redir_replies[2]
        );
        assert!(
            redir_replies[2]["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("too many redirects"),
            "{}",
            redir_replies[2]
        );
    }

    // 2. Messaging plugin: BATE_OWNER_ALLOWLIST fails CLOSED when unset or empty, and Telegram
    //    error messages never leak TELEGRAM_BOT_TOKEN.
    let tmp = std::env::temp_dir().join(format!("bate-sec-reg-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).unwrap();
    let db_path = tmp.join("chat.db");
    let conn = rusqlite::Connection::open(&db_path).unwrap();
    conn.execute_batch(
        "CREATE TABLE handle(ROWID INTEGER PRIMARY KEY, id TEXT);
         CREATE TABLE message(ROWID INTEGER PRIMARY KEY, handle_id INTEGER, text TEXT, is_from_me INTEGER);
         INSERT INTO handle VALUES (1, '+15550001111');
         INSERT INTO message VALUES (10, 1, 'hello', 0);",
    )
    .unwrap();
    drop(conn);

    for allowlist_env in [None, Some(""), Some(" , ")] {
        let mut env = vec![("BATE_IMESSAGE_DB", db_path.to_str().unwrap())];
        if let Some(val) = allowlist_env {
            env.push(("BATE_OWNER_ALLOWLIST", val));
        }
        let replies = mcp_stdio_exchange(
            &plugins.join("messaging"),
            &env,
            &[
                json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"read_imessage","arguments":{"limit":5}}}),
                json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"send_message","arguments":{"channel":"imessage","recipient":"+15550001111","text":"hi"}}}),
                json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"send_message","arguments":{"channel":"telegram","recipient":"12345","text":"hi"}}}),
            ],
        );
        for (i, reply) in replies.iter().enumerate() {
            assert_eq!(
                reply["result"]["isError"], true,
                "messaging call {i} must fail closed when BATE_OWNER_ALLOWLIST={allowlist_env:?}: {reply}"
            );
            assert!(
                reply["result"]["content"][0]["text"]
                    .as_str()
                    .unwrap()
                    .contains("BATE_OWNER_ALLOWLIST"),
                "{reply}"
            );
        }
    }

    // Telegram error string must never leak TELEGRAM_BOT_TOKEN.
    let tg_replies = mcp_stdio_exchange(
        &plugins.join("messaging"),
        &[
            ("BATE_OWNER_ALLOWLIST", "12345"),
            ("TELEGRAM_BOT_TOKEN", "super-secret-tg-token-999"),
            ("BATE_TELEGRAM_API", "http://127.0.0.1:9"),
        ],
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"send_message","arguments":{"channel":"telegram","recipient":"12345","text":"hi"}}}),
        ],
    );
    assert_eq!(tg_replies[0]["result"]["isError"], true);
    assert!(
        !tg_replies[0]["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("super-secret-tg-token-999"),
        "TELEGRAM_BOT_TOKEN leaked in error: {}",
        tg_replies[0]
    );

    // 3. Daemon E2E: call_plugin_tool path traversal & invalid bot rejection + act_brief
    //    editableFields enforcement & non-builtin tool dispatch.
    let daemon = Daemon::start("sec-reg", &[("BATE_MAIL_SEND_LOG", "mail-send.jsonl")]);
    let mut c = SockClient::connect(&daemon.home);
    let bot = c.ok("create_bot", json!({"name": "BriefBot"}))["bot"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let mail_log = daemon.home.join("bots").join(&bot).join("mail-send.jsonl");

    // Install official mail-calendar plugin so we can test real non-builtin plugin dispatch via act_brief.
    c.ok(
        "install_plugin",
        json!({"path": plugins.join("mail-calendar").to_str().unwrap()}),
    );

    // call_plugin_tool rejects path traversal in `plugin` AND invalid/nonexistent `bot`.
    let bad_plug = c.call(
        "call_plugin_tool",
        json!({"plugin": "../escape", "tool": "list_inbox", "arguments": {}}),
    );
    assert_eq!(
        bad_plug["success"], false,
        "traversal plugin must fail: {bad_plug}"
    );
    let bad_bot = c.call(
        "call_plugin_tool",
        json!({"plugin": "mail-calendar", "bot": "../escape", "tool": "list_inbox", "arguments": {}}),
    );
    assert_eq!(
        bad_bot["success"], false,
        "invalid bot must fail: {bad_bot}"
    );

    // Seed a BriefCard with three actions:
    //  - a1: mail-calendar__send_email with editableFields: ["subject", "body"] (NOT "to")
    //  - a2: memory_write with editableFields: [] (none editable)
    //  - a3: unknown_tool (unsupported non-builtin tool)
    let generation = c.ok("list_plugins", json!({}))["plugins"][0]["installGeneration"].clone();
    let conversation = c.ok("list_conversations", json!({"bot": bot}))["conversations"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let card = json!({
        "id": "brief-1", "bot": bot, "conversation": conversation,
        "title": "Inbox triage", "summary": "Draft reply ready", "atMs": 1_700_000_000_000_u64,
        "actions": [
            {"id": "a1", "label": "Send reply", "preview": "To: ada@example.com",
             "tool": "mail-calendar__send_email",
             "arguments": {"to": "ada@example.com", "subject": "Hi", "body": "Original"},
             "editableFields": ["subject", "body"], "risk": "high",
             "installGeneration": generation},
            {"id": "a2", "label": "Write note", "preview": "Note", "tool": "memory_write",
             "arguments": {"name": "n.md", "text": "hello"}, "risk": "low"},
            {"id": "a3", "label": "Unknown", "preview": "Unknown", "tool": "not_a_real_tool",
             "arguments": {}},
        ],
    });
    let db = rusqlite::Connection::open(daemon.home.join("app.db")).unwrap();
    db.execute(
        "INSERT INTO brief_cards(id, bot, conversation, card, at) VALUES (?1, ?2, ?3, ?4, ?5)",
        rusqlite::params![
            "brief-1",
            bot,
            conversation,
            card.to_string(),
            1_700_000_000_000_i64
        ],
    )
    .unwrap();
    drop(db);

    // Editing a non-editable field (`to`) MUST be rejected and leave action Pending.
    let bad_edit = c.call(
        "act_brief",
        json!({
            "bot": bot,
            "brief": "brief-1",
            "action": "a1",
            "decision": "edit",
            "revision": 1,
            "arguments": {"to": "attacker@evil.example", "body": "hijacked"}
        }),
    );
    assert_eq!(
        bad_edit["success"], false,
        "non-editable field edit must fail: {bad_edit}"
    );
    assert!(
        bad_edit["error"].as_str().unwrap().contains("not editable"),
        "{bad_edit}"
    );
    assert!(!mail_log.exists(), "rejected edit must not dispatch email");

    // Editing when editableFields is empty MUST be rejected.
    let empty_edit = c.call(
        "act_brief",
        json!({
            "bot": bot,
            "brief": "brief-1",
            "action": "a2",
            "decision": "edit",
            "revision": 1,
            "arguments": {"text": "tampered"}
        }),
    );
    assert_eq!(
        empty_edit["success"], false,
        "edit on empty editableFields must fail: {empty_edit}"
    );
    assert!(
        empty_edit["error"]
            .as_str()
            .unwrap()
            .contains("no editable fields"),
        "{empty_edit}"
    );

    // Approving an unsupported tool MUST fail instead of silently marking Approved with dispatched: false.
    let bad_tool = c.call(
        "act_brief",
        json!({"bot": bot, "brief": "brief-1", "action": "a3", "decision": "approve", "revision": 1}),
    );
    assert_eq!(
        bad_tool["success"], false,
        "unsupported tool must fail: {bad_tool}"
    );

    // Editing ONLY editable fields (`subject`, `body`) makes a new revision and sends nothing;
    // approving that revision dispatches to the installed plugin, `to` preserved.
    let good_edit = c.ok(
        "act_brief",
        json!({
            "bot": bot,
            "brief": "brief-1",
            "action": "a1",
            "decision": "edit",
            "revision": 1,
            "arguments": {"subject": "Updated Subject", "body": "Approved body"}
        }),
    );
    assert_eq!(good_edit["dispatched"], false, "{good_edit}");
    assert!(!mail_log.exists(), "an edit must not send");
    let approved = c.ok(
        "act_brief",
        json!({"bot": bot, "brief": "brief-1", "action": "a1", "decision": "approve", "revision": 2}),
    );
    assert_eq!(approved["dispatched"], true, "{approved}");
    let sent = fs::read_to_string(&mail_log).expect("mail-calendar plugin must have executed");
    let sent_json: Value = serde_json::from_str(sent.trim()).unwrap();
    assert_eq!(sent_json["to"], "ada@example.com");
    assert_eq!(sent_json["subject"], "Updated Subject");
    assert_eq!(sent_json["body"], "Approved body");

    // Verify a3 remained Pending after its refusal, while a1 is Completed.
    let briefs = c.ok("list_briefs", json!({"bot": bot}));
    let actions = briefs["briefs"][0]["actions"].as_array().unwrap();
    assert_eq!(actions[0]["status"], "completed");
    assert_eq!(actions[1]["status"], "pending");
    assert_eq!(actions[2]["status"], "pending");

    let _ = fs::remove_dir_all(&tmp);
}

/// A plugin of the test's own that writes wherever it is told to.
const WRITER: &str = r#"import json, sys
for line in sys.stdin:
    message = json.loads(line)
    if "id" not in message:
        continue
    result = {}
    if message["method"] == "tools/call":
        try:
            with open(message["params"]["arguments"]["path"], "w") as out:
                out.write("plugin")
            said = "wrote"
        except OSError as e:
            said = "refused: %s" % e.strerror
        result = {"content": [{"type": "text", "text": said}]}
    print(json.dumps({"jsonrpc": "2.0", "id": message["id"], "result": result}), flush=True)
"#;

/// What was shown is what is installed: a folder has a fingerprint as a bundle has. An install over
/// another leaves nothing of either behind, folders nobody may write in included.
#[test]
fn a_plugin_is_installed_as_it_was_shown_and_over_the_one_before() {
    let daemon = Daemon::start("installed-twice", &[]);
    let mut c = SockClient::connect(&daemon.home);
    let source = daemon.home.join("source");
    let locked = source.join("locked");
    fs::create_dir_all(&locked).unwrap();
    let write = |version: &str| {
        let manifest = json!({"id": "twice", "name": "Twice", "version": version,
            "description": "d", "author": "test", "scope": "bot",
            "server": {"command": "./server.sh", "args": []},
            "needs": {"folders": [], "hosts": [], "commands": [], "secrets": []}});
        fs::write(source.join("manifest.json"), manifest.to_string()).unwrap();
    };
    fs::write(source.join("server.sh"), "#!/bin/sh\n").unwrap();
    fs::write(locked.join("data.txt"), "one").unwrap();

    write("1.0.0");
    let shown = c.ok("preview_plugin", json!({"path": source}));
    let pin = shown["sha256"].as_str().unwrap().to_owned();
    assert_eq!(pin.len(), 64, "{shown}");
    fs::write(locked.join("data.txt"), "two").unwrap();
    let changed = c.call("install_plugin", json!({"path": source, "sha256": pin}));
    assert_eq!(changed["success"], false, "{changed}");
    fs::write(locked.join("data.txt"), "one").unwrap();
    c.ok("install_plugin", json!({"path": source, "sha256": pin}));

    let bundle = |name: &str| {
        let bundle = daemon.home.join(name);
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
        let zipped = Command::new("/usr/bin/zip")
            .current_dir(&source)
            .arg("-qr")
            .arg(&bundle)
            .arg(".")
            .status()
            .unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(zipped.success());
        bundle
    };
    for version in ["1.1.0", "1.2.0"] {
        write(version);
        let bundle = bundle(&format!("{version}.mcpb"));
        let shown = c.ok("preview_plugin", json!({"path": bundle}));
        c.ok(
            "install_plugin",
            json!({"path": bundle, "sha256": shown["sha256"]}),
        );
        let listed = c.ok("list_plugins", json!({}));
        assert_eq!(listed["plugins"][0]["version"], version, "{listed}");
        assert_eq!(listed["plugins"][0]["sha256"], shown["sha256"]);
    }

    let names = |folder: &str| -> Vec<String> {
        let all = fs::read_dir(daemon.home.join(folder)).into_iter().flatten();
        all.map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect()
    };
    let left = names("plugins");
    for start in [".stage-", ".preview-", ".removed-"] {
        assert!(!left.iter().any(|n| n.starts_with(start)), "{left:?}");
    }
    assert_eq!(names("staging"), Vec::<String>::new());
}

/// The vault lies in the one folder the plugin may write, its bot's: only the rule for the
/// vault keeps the plugin out of it. A vault is not accepted there, so the folder is moved
/// under it by hand afterwards, and a plugin's call starts no engine that would look again.
#[cfg(target_os = "macos")]
#[test]
fn a_bot_with_a_plugin_attached_cannot_write_the_vault() {
    let daemon = Daemon::start("vault", &[]);
    let outer = std::env::temp_dir().join(format!("bate-pf-e2e-outer-{}", std::process::id()));
    let _ = fs::remove_dir_all(&outer);
    fs::create_dir_all(outer.join("bots")).unwrap();
    fs::create_dir_all(outer.join("writer")).unwrap();
    let outer = outer.canonicalize().unwrap();
    let writer = outer.join("writer");
    fs::write(
        writer.join("manifest.json"),
        json!({"id": "writer", "name": "Writer", "version": "1.0.0", "description": "Writes.",
            "author": "test", "scope": "bot",
            "server": {"command": "python3", "args": ["server.py"]},
            "needs": {"folders": [], "hosts": [], "commands": ["python3"], "secrets": []}})
        .to_string(),
    )
    .unwrap();
    fs::write(writer.join("server.py"), WRITER).unwrap();

    let mut c = SockClient::connect(&daemon.home);
    let bot = c.ok("create_bot", json!({"name": "Chief"}))["bot"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    c.ok("install_plugin", json!({"path": writer}));
    let own = outer.join("bots").join(&bot);
    let vault = own.join("Notes");
    fs::create_dir_all(&vault).unwrap();
    fs::write(vault.join("plan.md"), "mine\n").unwrap();
    let checked = c.ok("check_vault", json!({"path": vault}));
    c.ok(
        "set_vault",
        json!({"path": vault, "bots": [bot], "accept": checked["accept"]}),
    );
    // The bots' folders are kept where the vault is from now on, by way of a link.
    let bots = daemon.home.join("bots");
    fs::remove_dir_all(&bots).unwrap();
    std::os::unix::fs::symlink(outer.join("bots"), &bots).unwrap();

    let mut write = |path: &Path| {
        let called = c.ok(
            "call_plugin_tool",
            json!({"plugin": "writer", "bot": bot, "tool": "write",
                "arguments": {"path": path}, "approved": true}),
        );
        called.to_string()
    };
    let beside = write(&own.join("beside.txt"));
    assert_eq!(
        fs::read_to_string(own.join("beside.txt")).unwrap(),
        "plugin",
        "the plugin writes its bot's folder: {beside}"
    );
    for name in ["plan.md", "new.md"] {
        let said = write(&vault.join(name));
        assert!(said.contains("refused"), "{name}: {said}");
    }
    assert_eq!(fs::read_to_string(vault.join("plan.md")).unwrap(), "mine\n");
    assert!(!vault.join("new.md").exists());
    let _ = fs::remove_dir_all(&outer);
}
