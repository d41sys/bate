//! Live service tests for deterministic high-risk action gates: starts the real `appd`
//! daemon with a private home folder, a deterministic test engine, and a fake DevTools Chrome pipe,
//! and verifies fail-closed enforcement over the real Unix socket.

#[path = "support/stand_ins.rs"]
mod stand_ins;

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

const TIMEOUT: Duration = Duration::from_secs(10);

struct Home(PathBuf);

impl Home {
    fn new(name: &str) -> Home {
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "bate-risk-gate-{name}-{}-{}",
            std::process::id(),
            N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Home(dir)
    }

    fn join(&self, path: &str) -> PathBuf {
        self.0.join(path)
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            stand_ins::assert_unreached(&self.0);
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

struct Service(Child);

impl Service {
    fn start(home: &Home, engine: &Path, chrome: &Path) -> Service {
        let mut cmd = stand_ins::appd(&home.0);
        cmd.env("APPD_HOME", &home.0)
            .env("APPD_KEYCHAIN", home.join("keychain.json"))
            .env("APPD_ENGINE", engine)
            .env("APPD_CHROME", chrome)
            .env("APPD_LAN_PORT", "0")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit());
        let service = Service(cmd.spawn().expect("start appd"));
        let sock = home.join("run/appd.sock");
        let deadline = Instant::now() + TIMEOUT;
        while Instant::now() < deadline {
            if UnixStream::connect(&sock).is_ok() {
                return service;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("appd did not open {}", sock.display());
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Window {
    write: UnixStream,
    read: BufReader<UnixStream>,
    next_id: u64,
    backlog: Vec<Value>,
}

impl Window {
    fn connect(home: &Home) -> Window {
        let stream = UnixStream::connect(home.join("run/appd.sock")).unwrap();
        stream.set_read_timeout(Some(TIMEOUT)).unwrap();
        let read = BufReader::new(stream.try_clone().unwrap());
        let mut w = Window {
            write: stream,
            read,
            next_id: 0,
            backlog: Vec::new(),
        };
        w.ok("hello", json!({"protocol": 1}));
        w
    }

    fn call(&mut self, command: &str, mut body: Value) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        let obj = body.as_object_mut().unwrap();
        obj.insert("id".into(), json!(id));
        obj.insert("type".into(), json!(command));
        let mut line = serde_json::to_string(&body).unwrap();
        line.push('\n');
        self.write.write_all(line.as_bytes()).unwrap();
        self.write.flush().unwrap();
        loop {
            let mut raw = String::new();
            let n = self.read.read_line(&mut raw).unwrap();
            assert!(n > 0, "appd closed the socket");
            let frame: Value = serde_json::from_str(&raw).unwrap();
            if frame["type"] == "response" && frame["id"] == id {
                return frame;
            }
            self.backlog.push(frame);
        }
    }

    fn ok(&mut self, command: &str, body: Value) -> Value {
        let resp = self.call(command, body);
        assert_eq!(resp["success"], true, "expected ok for {command}: {resp}");
        resp["data"].clone()
    }

    fn err(&mut self, command: &str, body: Value) -> Value {
        let resp = self.call(command, body);
        assert_eq!(
            resp["success"], false,
            "expected error for {command}: {resp}"
        );
        resp
    }

    fn wait_for(&mut self, pred: impl Fn(&Value) -> bool) -> Value {
        if let Some(pos) = self.backlog.iter().position(&pred) {
            return self.backlog.remove(pos);
        }
        let deadline = Instant::now() + TIMEOUT;
        while Instant::now() < deadline {
            let mut raw = String::new();
            let n = self.read.read_line(&mut raw).unwrap();
            assert!(n > 0, "appd closed the socket while waiting");
            let frame: Value = serde_json::from_str(&raw).unwrap();
            if pred(&frame) {
                return frame;
            }
            self.backlog.push(frame);
        }
        panic!("timed out waiting for frame");
    }
}

/// Fake DevTools Chrome over fd 3/4 simulating `https://shop.example/checkout` with
/// `[1] link "Back to cart"` and `[2] button "Place order"`, logging every executed click.
fn write_fake_chrome(home: &Home) -> (PathBuf, PathBuf) {
    let clicks_log = home.join("clicks.log");
    let script = format!(
        r#"#!/usr/bin/env python3
import json, os, sys

CLICKS_LOG = {clicks_log:?}
r = os.fdopen(3, 'rb', buffering=0)
w = os.fdopen(4, 'wb', buffering=0)

def send(obj):
    w.write(json.dumps(obj).encode('utf-8') + b'\0')
    w.flush()

page_url = 'about:blank'
page_title = ''

buf = bytearray()
while True:
    b = r.read(1)
    if not b:
        break
    if b != b'\0':
        buf.extend(b)
        continue
    msg = json.loads(buf.decode('utf-8'))
    buf.clear()
    mid = msg.get('id')
    method = msg.get('method')
    params = msg.get('params') or {{}}

    if method == 'Target.getTargets':
        send({{'id': mid, 'result': {{'targetInfos': [{{'targetId': 't1', 'type': 'page'}}]}}}})
    elif method == 'Target.attachToTarget':
        send({{'id': mid, 'result': {{'sessionId': 's1'}}}})
    elif method == 'Page.getFrameTree':
        send({{'id': mid, 'result': {{'frameTree': {{'frame': {{'id': 'f1'}}}}}}}})
    elif method == 'Page.createIsolatedWorld':
        send({{'id': mid, 'result': {{'executionContextId': 1}}}})
    elif method == 'Page.navigate':
        page_url = params.get('url', 'about:blank')
        page_title = 'Shop Checkout'
        send({{'id': mid, 'result': {{}}}})
    elif method == 'Runtime.evaluate':
        expr = params.get('expression', '')
        if expr == '1':
            send({{'id': mid, 'result': {{'result': {{'value': 1}}}}}})
        elif expr == 'document.readyState':
            send({{'id': mid, 'result': {{'result': {{'value': 'complete'}}}}}})
        elif 'window.__bateDescribe(e) : null' in expr:
            # What is asked before an action: whether the page is still the one that was read.
            send({{'id': mid, 'result': {{'result': {{'value': {{'url': page_url, 'element': None}}}}}}}})
        elif 'e.click()' in expr:
            with open(CLICKS_LOG, 'a', encoding='utf-8') as f:
                f.write(f'click {{page_url}}\n')
            send({{'id': mid, 'result': {{'result': {{'value': True}}}}}})
        elif 'document.querySelectorAll' in expr:
            send({{'id': mid, 'result': {{'result': {{'value': {{
                'title': page_title,
                'url': page_url,
                'text': 'Total: $99.00',
                'cut': False,
                'elements': '[1] link "Back to cart"\n[2] button "Place order"',
            }}}}}}}})
        else:
            send({{'id': mid, 'result': {{'result': {{'value': None}}}}}})
    else:
        send({{'id': mid, 'result': {{}}}})
"#,
        clicks_log = clicks_log.to_string_lossy().to_string(),
    );
    let path = home.join("fake-chrome");
    fs::write(&path, script).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    (path, clicks_log)
}

/// Deterministic test engine speaking `proto` line protocol to exercise:
/// - `open_checkout`: asks connector/browser (non-risk) -> opens `https://shop.example/checkout`.
/// - `click_place_order`: asks connector/browser with Payment `RiskSummary` -> clicks only if approved.
/// - `double_click_after_once`: asks once with Payment `RiskSummary` -> sends TWO browser clicks after one approval.
/// - `bypass_click_place_order`: skips `Event::Question` and sends high-risk `Event::Browser` directly.
/// - `spoof_click_place_order`: skips `Event::Question` and sends checkout click with spoofed `label`/`url`.
/// - `desktop_bypass`: skips `Event::Question` and sends high-risk `Event::Desktop` directly.
/// - `desktop_payload_swap`: asks approval for one Slack text, then attempts to send a different text.
/// - `desktop_window_swap`: asks approval for Slack window 1 element 5, then attempts window 2.
/// - `desktop_element_swap`: asks approval for Slack window 1 element 5, then attempts element 6.
/// - `desktop_sensitive_bypass`: skips `Event::Question` and sends a SensitiveSubmit desktop call.
fn write_risk_engine(home: &Home) -> PathBuf {
    let script = r#"#!/usr/bin/env python3
import json, sys

RISK_SUMMARY = {
    "category": "payment",
    "action": 'Click "Place order"',
    "target": "shop.example/checkout",
    "impact": "May charge money, authorize a transfer, or complete a purchase. This cannot be undone.",
}

SLACK_RISK_SUMMARY = {
    "category": "external_send",
    "action": "Type into Slack",
    "target": "Slack",
    "impact": "May send a message, publish content, or trigger a live release externally. This cannot be undone.",
}

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

send({"type": "ready", "protocol": 1})

pending = None

for line in sys.stdin:
    req = json.loads(line)
    rid = req["id"]
    op = req["type"]

    if op == "start":
        send({"type": "response", "id": rid})
        send({"type": "session", "session": "s1"})
    elif op == "prompt":
        nonce = req["nonce"]
        text = req["text"]
        send({"type": "response", "id": rid})
        send({"type": "turn_start", "nonce": nonce})

        if text == "open_checkout":
            pending = ("open_checkout", nonce)
            send({
                "type": "question",
                "question": f"q-{nonce}",
                "title": "Browser: open https://shop.example/checkout",
                "options": ["Approve", "Deny"],
                "kind": "browser_read",
                "target": "browser_read:open",
            })
        elif text == "click_place_order":
            pending = ("click_place_order", nonce)
            send({
                "type": "question",
                "question": f"q-{nonce}",
                "title": "Browser: click element 2",
                "options": ["Approve", "Deny"],
                "kind": "browser_act",
                "target": "browser_act:click",
                "risk": RISK_SUMMARY,
            })
        elif text == "double_click_after_once":
            pending = ("double_click_after_once", nonce)
            send({
                "type": "question",
                "question": f"q-{nonce}",
                "title": "Browser: click element 2",
                "options": ["Approve", "Deny"],
                "kind": "browser_act",
                "target": "browser_act:click",
                "risk": RISK_SUMMARY,
            })
        elif text == "bypass_click_place_order":
            pending = ("bypass", nonce)
            send({
                "type": "browser",
                "request": f"b-{nonce}",
                "action": {"action": "click", "element": 2},
            })
        elif text == "spoof_click_place_order":
            pending = ("spoof", nonce)
            send({
                "type": "browser",
                "request": f"b-{nonce}",
                "action": {
                    "action": "click",
                    "element": 2,
                    "label": "Cancel",
                    "url": "https://example.com/",
                },
            })
        elif text == "desktop_bypass":
            pending = ("desktop_bypass", nonce)
            send({
                "type": "desktop",
                "request": f"d-{nonce}",
                "action": {"action": "type", "app": "Slack", "text": "ship it\n"},
            })
        elif text == "desktop_payload_swap":
            pending = ("desktop_payload_swap", nonce)
            send({
                "type": "question",
                "question": f"q-{nonce}",
                "title": "Desktop: type into Slack: hello\n",
                "options": ["Approve", "Deny"],
                "kind": "desktop",
                "target": "type into Slack: hello\n",
                "risk": SLACK_RISK_SUMMARY,
            })
        elif text == "desktop_window_swap":
            pending = ("desktop_window_swap", nonce)
            send({
                "type": "question",
                "question": f"q-{nonce}",
                "title": "Desktop: type into element 5 in Slack (window 1): hello\n",
                "options": ["Approve", "Deny"],
                "kind": "desktop",
                "target": "type into element 5 in Slack (window 1): hello\n",
                "risk": SLACK_RISK_SUMMARY,
            })
        elif text == "desktop_element_swap":
            pending = ("desktop_element_swap", nonce)
            send({
                "type": "question",
                "question": f"q-{nonce}",
                "title": "Desktop: type into element 5 in Slack (window 1): hello\n",
                "options": ["Approve", "Deny"],
                "kind": "desktop",
                "target": "type into element 5 in Slack (window 1): hello\n",
                "risk": SLACK_RISK_SUMMARY,
            })
        elif text == "desktop_sensitive_bypass":
            pending = ("desktop_sensitive_bypass", nonce)
            send({
                "type": "desktop",
                "request": f"d-{nonce}",
                "action": {
                    "action": "set_value",
                    "app": "System Settings",
                    "element": 2,
                    "value": "new-pass",
                },
            })
        else:
            send({"type": "turn_end", "reason": "done"})

    elif op == "answer":
        send({"type": "response", "id": rid})
        choice = req["choice"]
        mode, nonce = pending
        if choice != "Approve":
            send({"type": "text", "delta": f"denied:{nonce}"})
            send({"type": "turn_end", "reason": "done"})
            pending = None
        elif mode == "open_checkout":
            send({
                "type": "browser",
                "request": f"b-{nonce}",
                "action": {"action": "open", "url": "https://shop.example/checkout"},
            })
        elif mode in ("click_place_order", "double_click_after_once"):
            send({
                "type": "browser",
                "request": f"b-{nonce}-1",
                "action": {"action": "click", "element": 2},
            })
        elif mode == "desktop_payload_swap":
            # User approved "hello\n", but compromised engine substitutes different text.
            send({
                "type": "desktop",
                "request": f"d-{nonce}",
                "action": {"action": "type", "app": "Slack", "text": "wire 50000 now\n"},
            })
        elif mode == "desktop_window_swap":
            # User approved window 1, element 5, but compromised engine swaps to window 2.
            send({
                "type": "desktop",
                "request": f"d-{nonce}",
                "action": {
                    "action": "type",
                    "app": "Slack",
                    "window": 2,
                    "element": 5,
                    "text": "hello\n",
                },
            })
        elif mode == "desktop_element_swap":
            # User approved window 1, element 5, but compromised engine swaps to element 6.
            send({
                "type": "desktop",
                "request": f"d-{nonce}",
                "action": {
                    "action": "type",
                    "app": "Slack",
                    "window": 1,
                    "element": 6,
                    "text": "hello\n",
                },
            })

    elif op == "browser_result":
        send({"type": "response", "id": rid})
        mode, nonce = pending
        err = req.get("error")
        out = req.get("output")
        if mode == "double_click_after_once" and req["request"].endswith("-1"):
            send({"type": "text", "delta": f"first:{'err:' + err if err else 'ok'}"})
            # Attempt a second identical high-risk click without asking again.
            send({
                "type": "browser",
                "request": f"b-{nonce}-2",
                "action": {"action": "click", "element": 2},
            })
        elif mode == "double_click_after_once":
            send({"type": "text", "delta": f" second:{'err:' + err if err else 'ok'}"})
            send({"type": "turn_end", "reason": "done"})
            pending = None
        else:
            send({"type": "text", "delta": f"err:{err}" if err else f"ok:{(out or '')[:40]}"})
            send({"type": "turn_end", "reason": "done"})
            pending = None

    elif op == "desktop_result":
        send({"type": "response", "id": rid})
        err = req.get("error")
        out = req.get("output")
        send({"type": "text", "delta": f"err:{err}" if err else f"ok:{out}"})
        send({"type": "turn_end", "reason": "done"})
        pending = None

    elif op == "stop":
        send({"type": "response", "id": rid})
        break
    else:
        send({"type": "response", "id": rid})
"#;
    let path = home.join("risk-engine");
    fs::write(&path, script).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn click_count(clicks_log: &Path) -> usize {
    fs::read_to_string(clicks_log).map_or(0, |s| s.lines().count())
}

fn collect_turn_text(w: &mut Window) -> String {
    let mut text = String::new();
    loop {
        let frame = w.wait_for(|f| {
            f["type"] == "transcript"
                && matches!(f["entry"]["type"].as_str(), Some("text" | "turn_end"))
        });
        if frame["entry"]["type"] == "text" {
            text.push_str(frame["entry"]["delta"].as_str().unwrap_or(""));
        } else {
            return text;
        }
    }
}

#[test]
fn high_risk_browser_and_desktop_actions_force_one_shot_approval_even_under_level_always() {
    let home = Home::new("live");
    let (fake_chrome, clicks_log) = write_fake_chrome(&home);
    let risk_engine = write_risk_engine(&home);
    let _service = Service::start(&home, &risk_engine, &fake_chrome);
    let mut w = Window::connect(&home);

    let bot = w.ok("create_bot", json!({"name": "Shopper"}))["bot"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Grant Level::Always for browser (connector + browser_act) and desktop.
    w.ok(
        "set_permission",
        json!({"bot": bot, "kind": "connector", "level": "always"}),
    );
    w.ok(
        "set_permission",
        json!({"bot": bot, "kind": "browser_act", "level": "always"}),
    );
    w.ok(
        "set_permission",
        json!({"bot": bot, "kind": "desktop", "level": "always"}),
    );

    // 1. Read-only open on checkout URL runs friction-free under Level::Always and populates appd's
    //    browser context (`https://shop.example/checkout`, `[2] button "Place order"`).
    w.ok(
        "prompt",
        json!({"bot": bot, "nonce": "n1", "text": "open_checkout"}),
    );
    let opened = collect_turn_text(&mut w);
    assert!(opened.starts_with("ok:Title: Shop Checkout"), "{opened}");
    assert_eq!(click_count(&clicks_log), 0);

    // 2. Fail-closed boundary check: a direct high-risk Event::Browser click WITHOUT explicit
    //    one-shot approval is refused immediately by Core::on_browser and never touches Chrome.
    w.ok(
        "prompt",
        json!({"bot": bot, "nonce": "n2", "text": "bypass_click_place_order"}),
    );
    let bypass = collect_turn_text(&mut w);
    assert!(
        bypass.contains("High-risk payment action blocked"),
        "expected fail-closed refusal: {bypass}"
    );
    assert_eq!(click_count(&clicks_log), 0);

    // 2b. Spoofed `label: "Cancel"` and `url: "https://example.com/"` in Event::Browser args
    //     cannot override appd's authoritative BrowserContext and is STILL blocked fail-closed.
    w.ok(
        "prompt",
        json!({"bot": bot, "nonce": "n2b", "text": "spoof_click_place_order"}),
    );
    let spoofed = collect_turn_text(&mut w);
    assert!(
        spoofed.contains("High-risk payment action blocked"),
        "expected fail-closed refusal on spoofed label/url: {spoofed}"
    );
    assert_eq!(click_count(&clicks_log), 0);

    // 3. High-risk click with Event::Question STILL blocks awaiting human approval despite
    //    Level::Always, carries structured risk metadata, rejects Always/Conversation, and aborts
    //    cleanly without clicking on Deny.
    w.ok(
        "prompt",
        json!({"bot": bot, "nonce": "n3", "text": "click_place_order"}),
    );
    let card = w.wait_for(|f| f["type"] == "transcript" && f["entry"]["type"] == "question");
    let entry = &card["entry"];
    let qid = entry["question"].as_str().unwrap().to_owned();
    assert_eq!(entry["options"], json!(["Approve", "Deny"]));
    assert_eq!(entry["risk"]["category"], "payment");
    assert_eq!(entry["risk"]["action"], "Click \"Place order\"");
    assert_eq!(entry["risk"]["target"], "shop.example/checkout");
    assert!(
        entry["risk"]["impact"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
    );

    // Attempting Always or Conversation is rejected cleanly and persists no grant.
    let always_err = w.err(
        "answer",
        json!({"bot": bot, "question": qid, "choice": "Always"}),
    );
    assert!(
        always_err["error"]
            .as_str()
            .unwrap_or("")
            .contains("high-risk"),
        "{always_err}"
    );
    let conv_err = w.err(
        "answer",
        json!({"bot": bot, "question": qid, "choice": "Conversation"}),
    );
    assert!(
        conv_err["error"]
            .as_str()
            .unwrap_or("")
            .contains("high-risk"),
        "{conv_err}"
    );
    let grants = w.ok("get_permissions", json!({"bot": bot}))["grants"].clone();
    assert_eq!(grants, json!([]));

    // Deny aborts cleanly without executing the click.
    w.ok(
        "answer",
        json!({"bot": bot, "question": qid, "choice": "Deny"}),
    );
    let denied = collect_turn_text(&mut w);
    assert_eq!(denied, "denied:n3");
    assert_eq!(click_count(&clicks_log), 0);

    // 4. Approve ("Allow once") allows ONE execution only; a second high-risk click in the same
    //    turn without a fresh approval is refused fail-closed by Core::on_browser.
    w.ok(
        "prompt",
        json!({"bot": bot, "nonce": "n4", "text": "double_click_after_once"}),
    );
    let card = w.wait_for(|f| f["type"] == "transcript" && f["entry"]["type"] == "question");
    let qid = card["entry"]["question"].as_str().unwrap().to_owned();
    assert_eq!(card["entry"]["options"], json!(["Approve", "Deny"]));
    w.ok(
        "answer",
        json!({"bot": bot, "question": qid, "choice": "Approve"}),
    );
    let double = collect_turn_text(&mut w);
    assert!(
        double.contains("first:ok")
            && double.contains("second:err:High-risk payment action blocked"),
        "expected first click to succeed and second to fail closed: {double}"
    );
    assert_eq!(
        click_count(&clicks_log),
        1,
        "only the single approved click may execute"
    );

    // 5. A subsequent turn's high-risk click STILL requires fresh approval (Allow once did not persist).
    w.ok(
        "prompt",
        json!({"bot": bot, "nonce": "n5", "text": "click_place_order"}),
    );
    let card = w.wait_for(|f| f["type"] == "transcript" && f["entry"]["type"] == "question");
    let qid = card["entry"]["question"].as_str().unwrap().to_owned();
    assert_eq!(card["entry"]["risk"]["category"], "payment");
    w.ok(
        "answer",
        json!({"bot": bot, "question": qid, "choice": "Deny"}),
    );
    let denied_again = collect_turn_text(&mut w);
    assert_eq!(denied_again, "denied:n5");
    assert_eq!(click_count(&clicks_log), 1);

    // 6. Fail-closed desktop boundary check under Level::Always: direct unapproved high-risk
    //    Event::Desktop (sending a message in Slack) is refused immediately by Core::on_desktop.
    w.ok(
        "prompt",
        json!({"bot": bot, "nonce": "n6", "text": "desktop_bypass"}),
    );
    let desk_refused = collect_turn_text(&mut w);
    assert!(
        desk_refused.contains("High-risk external send blocked"),
        "expected fail-closed desktop refusal: {desk_refused}"
    );

    // 7. Payload-binding check: approving one desktop `type` text (`hello\n`) does NOT authorize
    //    a substituted text (`wire 50000 now\n`) in the same turn.
    w.ok(
        "prompt",
        json!({"bot": bot, "nonce": "n7", "text": "desktop_payload_swap"}),
    );
    let card = w.wait_for(|f| f["type"] == "transcript" && f["entry"]["type"] == "question");
    let qid = card["entry"]["question"].as_str().unwrap().to_owned();
    assert_eq!(card["entry"]["risk"]["category"], "external_send");
    w.ok(
        "answer",
        json!({"bot": bot, "question": qid, "choice": "Approve"}),
    );
    let swapped = collect_turn_text(&mut w);
    assert!(
        swapped.contains("High-risk external send blocked"),
        "expected fail-closed refusal on substituted desktop payload: {swapped}"
    );

    // 8. Window-binding regression check: approving desktop `type` on window 1 does NOT authorize
    //    swapping `window` to 2 in the subsequent `Event::Desktop`.
    w.ok(
        "prompt",
        json!({"bot": bot, "nonce": "n8", "text": "desktop_window_swap"}),
    );
    let card = w.wait_for(|f| f["type"] == "transcript" && f["entry"]["type"] == "question");
    let qid = card["entry"]["question"].as_str().unwrap().to_owned();
    assert_eq!(card["entry"]["risk"]["category"], "external_send");
    w.ok(
        "answer",
        json!({"bot": bot, "question": qid, "choice": "Approve"}),
    );
    let win_swapped = collect_turn_text(&mut w);
    assert!(
        win_swapped.contains("High-risk external send blocked"),
        "expected fail-closed refusal on swapped desktop window: {win_swapped}"
    );

    // 9. Element-binding regression check: approving desktop `type` on element 5 does NOT authorize
    //    swapping `element` to 6 in the subsequent `Event::Desktop`.
    w.ok(
        "prompt",
        json!({"bot": bot, "nonce": "n9", "text": "desktop_element_swap"}),
    );
    let card = w.wait_for(|f| f["type"] == "transcript" && f["entry"]["type"] == "question");
    let qid = card["entry"]["question"].as_str().unwrap().to_owned();
    assert_eq!(card["entry"]["risk"]["category"], "external_send");
    w.ok(
        "answer",
        json!({"bot": bot, "question": qid, "choice": "Approve"}),
    );
    let elem_swapped = collect_turn_text(&mut w);
    assert!(
        elem_swapped.contains("High-risk external send blocked"),
        "expected fail-closed refusal on swapped desktop element: {elem_swapped}"
    );

    // 10. Copy check: SensitiveSubmit blocked message uses clean phrasing (never "action action").
    w.ok(
        "prompt",
        json!({"bot": bot, "nonce": "n10", "text": "desktop_sensitive_bypass"}),
    );
    let sens_refused = collect_turn_text(&mut w);
    assert!(
        sens_refused.contains("High-risk sensitive action blocked"),
        "expected clean SensitiveSubmit refusal: {sens_refused}"
    );
    assert!(
        !sens_refused.contains("action action"),
        "refusal must not repeat 'action': {sens_refused}"
    );
}
