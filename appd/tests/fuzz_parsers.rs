#![cfg(target_os = "macos")]
//! Fast, deterministic adversarial parser fuzz tests against the real `appd`
//! service binary over both `appd.sock` (JSON-RPC framing, command & path
//! validation) and its local HTTP hook listener (`APPD_HOOK_PORT=0`).

#[path = "support/stand_ins.rs"]
mod stand_ins;

use proto::MAX_WINDOW_FRAME;
use serde_json::{Value, json};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(10);

const MINIMAL_FAKE_ENGINE: &str = r#"#!/bin/sh
echo '{"type":"ready","protocol":1}'
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed 's/^{"id":"\([^"]*\)".*/\1/')
  echo "{\"type\":\"response\",\"id\":\"$id\"}"
done
"#;

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(if seed == 0 {
            0x9e37_79b9_7f4a_7c15
        } else {
            seed
        })
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    fn next_usize(&mut self, bound: usize) -> usize {
        (self.next_u64() as usize) % bound
    }

    fn next_byte(&mut self) -> u8 {
        (self.next_u64() >> 56) as u8
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.next_usize(items.len())]
    }
}

struct Home(PathBuf);

impl Home {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("appd-fuzz-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let engine = dir.join("fake-engine");
        fs::write(&engine, MINIMAL_FAKE_ENGINE).unwrap();
        fs::set_permissions(&engine, fs::Permissions::from_mode(0o755)).unwrap();
        let shell = dir.join("fake-shell");
        fs::write(&shell, "#!/bin/sh\nexit 1\n").unwrap();
        fs::set_permissions(&shell, fs::Permissions::from_mode(0o755)).unwrap();
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        stand_ins::assert_unreached(&self.0);
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Service(Child);

impl Service {
    fn start(home: &Path) -> Self {
        let child = stand_ins::appd(home)
            .env("APPD_HOME", home)
            .env("APPD_KEYCHAIN", home.join("keychain"))
            .env("APPD_ENGINE", home.join("fake-engine"))
            .env("SHELL", home.join("fake-shell"))
            .env("APPD_HOOK_PORT", "0")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + TIMEOUT;
        while UnixStream::connect(home.join("run/appd.sock")).is_err() {
            assert!(Instant::now() < deadline, "appd did not open its socket");
            std::thread::sleep(Duration::from_millis(20));
        }
        Self(child)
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
    fn connect(home: &Path) -> Self {
        let stream = UnixStream::connect(home.join("run/appd.sock")).unwrap();
        stream.set_read_timeout(Some(TIMEOUT)).unwrap();
        stream.set_write_timeout(Some(TIMEOUT)).unwrap();
        let mut w = Self {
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
        let n = self
            .reader
            .read_line(&mut line)
            .expect("no frame from appd in time");
        assert!(n > 0, "appd closed socket unexpectedly");
        serde_json::from_str(&line).unwrap()
    }

    fn send(&mut self, command: &str, mut fields: Value) -> String {
        self.next += 1;
        let id = self.next.to_string();
        fields["id"] = json!(id);
        fields["type"] = json!(command);
        writeln!(self.writer, "{fields}").unwrap();
        self.writer.flush().unwrap();
        id
    }

    fn ok(&mut self, command: &str, fields: Value) -> Value {
        let id = self.send(command, fields);
        let reply = self.wait_for(|f| f["type"] == "response" && f["id"] == id.as_str());
        assert_eq!(reply["success"], true, "{command} failed: {reply}");
        reply["data"].clone()
    }

    fn wait_for(&mut self, pred: impl Fn(&Value) -> bool) -> Value {
        loop {
            let f = self.frame();
            if pred(&f) {
                return f;
            }
        }
    }

    fn send_raw_line(&mut self, raw: &[u8]) -> Value {
        self.writer.write_all(raw).unwrap();
        if !raw.ends_with(b"\n") {
            self.writer.write_all(b"\n").unwrap();
        }
        self.writer.flush().unwrap();
        self.wait_for(|f| f["type"] == "response")
    }
}

fn parse_hook_port_and_token(url: &str) -> (u16, String) {
    let rest = url
        .strip_prefix("http://127.0.0.1:")
        .unwrap_or_else(|| panic!("unexpected hook url: {url}"));
    let (port_str, path) = rest.split_once('/').unwrap();
    let port: u16 = port_str.parse().unwrap();
    let token = path.strip_prefix("hooks/").unwrap().to_owned();
    (port, token)
}

fn send_raw_http(port: u16, raw: &[u8]) -> Option<u16> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream.set_read_timeout(Some(TIMEOUT)).unwrap();
    stream.set_write_timeout(Some(TIMEOUT)).unwrap();
    let _ = stream.write_all(raw);
    let _ = stream.shutdown(Shutdown::Write);
    let mut resp = Vec::new();
    let _ = stream.read_to_end(&mut resp);
    let head = std::str::from_utf8(&resp).ok()?;
    let first_line = head.lines().next()?;
    let code_str = first_line.split_whitespace().nth(1)?;
    code_str.parse::<u16>().ok()
}

#[test]
fn fuzz_appd_socket_frames_paths_and_hooks_http_parser() {
    let home = Home::new("parsers");
    let _service = Service::start(home.path());

    // Set up one bot and one webhook routine to learn the ephemeral `APPD_HOOK_PORT=0` port.
    let (bot, hook_port, hook_token) = {
        let mut setup = Window::connect(home.path());
        let bot = setup.ok("create_bot", json!({"name": "Fuzz"}))["bot"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let routine = setup.ok(
            "set_routine",
            json!({
                "bot": bot,
                "routine": {
                    "name": "HookTarget",
                    "prompt": "noop",
                    "enabled": true,
                    "webhook": true
                }
            }),
        )["routine"]
            .clone();
        let (port, token) = parse_hook_port_and_token(routine["hookUrl"].as_str().unwrap());
        (bot, port, token)
    };

    // Create a symlink inside the temp dir pointing directly at `APPD_HOME` to test project-folder rejection.
    let symlink_to_home = home.path().join("link-to-home");
    symlink(home.path(), &symlink_to_home).unwrap();

    // --- Phase A: Malformed & adversarial JSON-RPC frames over `appd.sock` ---
    {
        let mut fuzz = Window::connect(home.path());

        let deep_arr = format!("{}{}", "[".repeat(512), "]".repeat(512));
        let deep_obj = format!("{}1{}", "{\"a\":".repeat(512), "}".repeat(512));
        let handcrafted_garbage: &[&[u8]] = &[
            b"",
            b"   \t  ",
            b"\r",
            b"\x00",
            b"\xff\xfe\xfd",
            b"\xc0\xaf",
            b"\xed\xa0\x80",
            b"not json at all",
            b"{\"type\":",
            b"[1, 2, 3]",
            b"\"string-frame\"",
            b"42",
            b"null",
            b"true",
            b"{\"type\":\"hello\"}\x00",
            deep_arr.as_bytes(),
            deep_obj.as_bytes(),
        ];
        for &raw in handcrafted_garbage {
            let resp = fuzz.send_raw_line(raw);
            assert_eq!(
                resp["success"], false,
                "garbage accepted: {raw:?} -> {resp}"
            );
            assert_eq!(resp["code"], "parse", "expected parse error: {resp}");
        }

        // 120 seeded random garbage lines over `appd.sock`.
        let mut rng = Rng::new(0x0483_D001);
        const TOKENS: &[&[u8]] = &[
            b"\x00",
            b"\r",
            b"\xff\xfe",
            b"\xc0\xaf",
            b"{",
            b"}",
            b"[",
            b"]",
            b"\"",
            b"\\",
            b":",
            b"../",
            b"null",
            b"\"type\":",
        ];
        for _ in 0..120 {
            let target = 1 + rng.next_usize(180);
            let mut line = Vec::with_capacity(target);
            while line.len() < target {
                if rng.next_usize(3) == 0 {
                    let tok = *rng.pick(TOKENS);
                    line.extend_from_slice(tok);
                } else {
                    let b = rng.next_byte();
                    if b != b'\n' {
                        line.push(b);
                    }
                }
            }
            line.retain(|&b| b != b'\n');
            let resp = fuzz.send_raw_line(&line);
            assert_eq!(resp["success"], false, "random line accepted: {resp}");
        }

        // Adversarial JSON objects: unknown commands, wrong types, path traversal, quotes/backslashes/NUL/newlines/symlinks.
        let long_bot_name = "x".repeat(81);
        let hostile_frames = [
            json!({"id": "h1", "type": "unknown_command_xyz"}),
            json!({"id": "h2"}),
            json!({"id": "h3", "type": 12345}),
            json!({"id": "h4", "type": "hello", "protocol": "1"}),
            json!({"id": "h5", "type": "hello", "protocol": 999}),
            json!({"id": "h6", "type": "create_bot", "name": 123}),
            json!({"id": "h7", "type": "create_bot", "name": ""}),
            json!({"id": "h8", "type": "create_bot", "name": "   "}),
            json!({"id": "h9", "type": "create_bot", "name": long_bot_name}),
            json!({"id": "h10", "type": "set_bot", "bot": "../../etc/passwd", "name": "x"}),
            json!({"id": "h11", "type": "delete_bot", "bot": "../escape"}),
            json!({"id": "h12", "type": "delete_bot", "bot": "a\"b\\c\nd\0e"}),
            json!({"id": "h13", "type": "list_skills", "bot": "../escape"}),
            json!({"id": "h14", "type": "set_skill_enabled", "bot": bot, "name": "../escape", "enabled": true}),
            json!({"id": "h15", "type": "delete_skill", "bot": bot, "name": "a/b\\c"}),
            json!({"id": "h16", "type": "read_memory", "bot": bot, "name": "../../etc/passwd"}),
            json!({"id": "h17", "type": "write_memory", "bot": bot, "name": "../escape.md", "text": "x"}),
            json!({"id": "h18", "type": "write_memory", "bot": bot, "name": ".hidden.md", "text": "x"}),
            json!({"id": "h19", "type": "write_memory", "bot": bot, "name": "bad\0name.md", "text": "x"}),
            json!({"id": "h20", "type": "set_project", "project": {"name": "p", "folder": "../relative"}}),
            json!({"id": "h21", "type": "set_project", "project": {"name": "p", "folder": "/nonexistent/\"quote\"\\bs\nline\0nul"}}),
            json!({"id": "h22", "type": "set_project", "project": {"name": "p", "folder": home.path().to_string_lossy()}}),
            json!({"id": "h23", "type": "set_project", "project": {"name": "p", "folder": symlink_to_home.to_string_lossy()}}),
            json!({"id": "h24", "type": "set_permission", "bot": bot, "kind": "bogus", "level": "always"}),
            json!({"id": "h25", "type": "set_permission", "bot": bot, "kind": "apple_change", "level": "always"}),
            json!({"id": "h26", "type": "set_permission", "bot": bot, "kind": "read", "level": "read_only"}),
            json!({"id": "h27", "type": "set_routine", "bot": "../bad", "routine": {"name": "r", "prompt": "p", "enabled": true}}),
            json!({"id": "h28", "type": "set_routine", "bot": bot, "routine": []}),
        ];
        for frame in hostile_frames {
            let line = serde_json::to_vec(&frame).unwrap();
            let resp = fuzz.send_raw_line(&line);
            assert_eq!(
                resp["success"], false,
                "hostile frame accepted: {frame} -> {resp}"
            );
        }
    }

    // Oversized frame (> MAX_WINDOW_FRAME) on a dedicated connection must close ONLY that client cleanly.
    {
        let mut big_sock = UnixStream::connect(home.path().join("run/appd.sock")).unwrap();
        big_sock.set_read_timeout(Some(TIMEOUT)).unwrap();
        big_sock.set_write_timeout(Some(TIMEOUT)).unwrap();
        let mut reader = BufReader::new(big_sock.try_clone().unwrap());
        let mut hello = String::new();
        reader.read_line(&mut hello).unwrap();
        assert!(hello.contains("\"hello\""));

        let mut oversized = vec![b'a'; MAX_WINDOW_FRAME + 64];
        oversized.push(b'\n');
        let _ = big_sock.write_all(&oversized);
        let _ = big_sock.flush();

        let mut after = Vec::new();
        let _ = reader.read_to_end(&mut after);
    }

    // --- Phase B: Hostile HTTP requests against `hooks` (`127.0.0.1:<hook_port>`) ---
    let huge_header = format!(
        "POST /hooks/unknown HTTP/1.1\r\nX-Huge: {}\r\n\r\n",
        "A".repeat(10 * 1024)
    );
    let origin_on_real = format!(
        "POST /hooks/{hook_token} HTTP/1.1\r\nHost: 127.0.0.1:{hook_port}\r\nOrigin: https://evil.example\r\nContent-Length: 2\r\n\r\nhi"
    );
    let te_on_real = format!(
        "POST /hooks/{hook_token} HTTP/1.1\r\nHost: 127.0.0.1:{hook_port}\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n"
    );
    let dup_cl_short = format!(
        "POST /hooks/{hook_token} HTTP/1.1\r\nHost: 127.0.0.1:{hook_port}\r\nContent-Length: 2\r\nContent-Length: 9\r\n\r\nhi"
    );
    let dup_cl_unknown =
        b"POST /hooks/not-a-token HTTP/1.1\r\nContent-Length: 9\r\nContent-Length: 2\r\n\r\nhi";

    // Exact status assertions for well-defined rejections.
    assert_eq!(
        send_raw_http(hook_port, origin_on_real.as_bytes()),
        Some(403)
    );
    assert_eq!(send_raw_http(hook_port, te_on_real.as_bytes()), Some(411));
    assert_eq!(
        send_raw_http(
            hook_port,
            b"POST /hooks/x HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 99999999\r\n\r\n"
        ),
        Some(413)
    );
    assert_eq!(
        send_raw_http(
            hook_port,
            b"POST /mcp/x HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 99999999\r\n\r\n"
        ),
        Some(413)
    );
    assert_eq!(
        send_raw_http(
            hook_port,
            b"GET /oauth/callback?code=%ZZ%2&state=%G0% HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"
        ),
        Some(400)
    );
    assert_eq!(
        send_raw_http(
            hook_port,
            b"GET /hooks/x HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"
        ),
        Some(405)
    );
    assert_eq!(
        send_raw_http(
            hook_port,
            b"DELETE /mcp/x HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"
        ),
        Some(404)
    );
    assert_eq!(
        send_raw_http(hook_port, b"PUT /mcp/x HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"),
        Some(405)
    );
    assert_eq!(
        send_raw_http(
            hook_port,
            b"POST /oauth/callback HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"
        ),
        Some(405)
    );

    let hostile_http: &[&[u8]] = &[
        b"",
        b"POST /hooks/x HTTP/1.1",
        huge_header.as_bytes(),
        b"POST /hooks/x HTTP/1.1\r\nMalformedHeaderNoColon\r\n\r\n",
        dup_cl_short.as_bytes(),
        dup_cl_unknown,
        b"POST /hooks/x HTTP/1.1\r\nContent-Length: -1\r\n\r\n",
        b"POST /hooks/x HTTP/1.1\r\nContent-Length: abc\r\n\r\n",
        b"POST /hooks/x HTTP/1.1\r\nContent-Length: 99999999999999999999999\r\n\r\n",
        b"POST /hooks/x HTTP/1.1\rHost: evil.example\r\n\r\n",
        b"POST /hooks/\xff\xfe HTTP/1.1\r\n\r\n",
        b"POST /hooks/x HTTP/1.1\r\nX-Bad: \xff\xfe\r\n\r\n",
        b"POST /hooks/a\x00b HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
        b"POST /hooks/../../etc/passwd HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
        b"POST /mcp/../../escape HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
        b"GET /../secret HTTP/1.1\r\nHost: evil.example:99999\r\n\r\n",
        b"POST /hooks/unknown HTTP/1.1\r\nHost: evil.example:99999\r\nHost: 127.0.0.1\r\n\r\n",
        b"GET /oauth/callback?state=%00%FF%&code=%ZZ HTTP/1.1\r\n\r\n",
    ];
    for &raw in hostile_http {
        let code = send_raw_http(hook_port, raw)
            .unwrap_or_else(|| panic!("expected HTTP 4xx response for {raw:?}"));
        assert!(
            (400..500).contains(&code),
            "expected 4xx status for {raw:?}, got {code}"
        );
    }

    // 80 seeded random/mutated hostile HTTP byte payloads.
    let mut rng = Rng::new(0x0483_D002);
    const HTTP_PARTS: &[&[u8]] = &[
        b"GET ",
        b"POST ",
        b"PUT ",
        b"/hooks/invalid",
        b"/mcp/invalid",
        b"/oauth/callback?code=%ZZ&state=%",
        b"/../../etc/passwd",
        b" HTTP/1.1\r\n",
        b" HTTP/1.0\r",
        b"Host: evil:99999\r\n",
        b"Content-Length: 5\r\n",
        b"Content-Length: -2\r\n",
        b"Transfer-Encoding: chunked\r\n",
        b"Origin: https://evil.example\r\n",
        b"BadHeader\r\n",
        b"\r\n",
        b"\r",
        b"\n",
        b"\x00",
        b"\xff\xfe",
        b"body",
    ];
    for _ in 0..80 {
        let parts = 1 + rng.next_usize(10);
        let mut raw = Vec::new();
        for _ in 0..parts {
            if rng.next_usize(5) == 0 {
                raw.push(rng.next_byte());
            } else {
                let part = *rng.pick(HTTP_PARTS);
                raw.extend_from_slice(part);
            }
        }
        if let Some(code) = send_raw_http(hook_port, &raw) {
            assert!(
                (400..500).contains(&code),
                "random hostile HTTP returned non-4xx status {code} for {raw:?}"
            );
        }
    }

    // --- Phase C: Post-fuzz liveness & state integrity check ---
    let mut verify = Window::connect(home.path());
    let bots = verify.ok("list_bots", json!({}))["bots"]
        .as_array()
        .unwrap()
        .clone();
    assert!(
        bots.iter().any(|b| b["id"].as_str() == Some(bot.as_str())),
        "bot `{bot}` missing after fuzzing: {bots:?}"
    );
}
