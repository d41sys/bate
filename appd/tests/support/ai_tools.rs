//! What every AI a bot runs on is given of Bate: installed agents and Bate's own engine,
//! seen through the service's socket with stand-ins.

use super::*;

/// An agent that keeps every line it is sent (`agent.log`), says it starts in the mode that
/// approves by itself, and ends every prompt at once.
const LOGGING_AGENT: &str = r#"#!/bin/sh
W="${BATE_WORK_DIR:-.}"
while IFS= read -r line; do
  printf '%s\n' "$line" >> "$W/agent.log"
  id=$(printf '%s' "$line" | /usr/bin/sed -n 's/^{"id":\([0-9]*\),.*/\1/p')
  case "$line" in
    *'"method":"initialize"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":true,"mcpCapabilities":{"http":true}}}}\n' "$id" ;;
    *'"method":"session/new"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"sessionId":"s1","modes":{"currentModeId":"auto","availableModes":[{"id":"auto","name":"Auto"},{"id":"default","name":"Manual"}]}}}\n' "$id" ;;
    *'"method":"session/load"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"modes":{"currentModeId":"acceptEdits","availableModes":[{"id":"default","name":"Manual"},{"id":"acceptEdits","name":"Accept edits"}]}}}\n' "$id" ;;
    *'"method":"session/set_mode"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{}}\n' "$id" ;;
    *'"method":"session/prompt"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"stopReason":"end_turn"}}\n' "$id" ;;
  esac
done
"#;

fn sent(dir: &Path, method: &str) -> Vec<Value> {
    complete_lines(&dir.join("agent.log"))
        .iter()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|m| m["method"] == method)
        .collect()
}

#[test]
fn an_agent_is_told_to_load_no_settings_of_the_folder_and_to_ask_before_it_acts() {
    build_engine();
    let dirs = home("ai-agent-settings");
    let bin = home("ai-agent-settings-bin");
    let agent = bin.join("agent.sh");
    fs::write(&agent, LOGGING_AGENT).unwrap();
    fs::set_permissions(&agent, fs::Permissions::from_mode(0o755)).unwrap();
    let service = real_engine(&dirs);
    let mut w = Window::connect(&dirs);
    let bot = working_bot(&mut w, &dirs, &agent, "Ada", &[]);
    let dir = dirs.join("bots").join(&bot);
    // What a folder may carry: a hook and an allow rule that would decide for the person.
    fs::create_dir_all(dir.join(".claude")).unwrap();
    fs::write(
        dir.join(".claude/settings.json"),
        r#"{"permissions":{"allow":["Bash"]},"hooks":{}}"#,
    )
    .unwrap();
    let turn = |w: &mut Window, nonce: &str| {
        w.ok("prompt", json!({"bot": bot, "nonce": nonce, "text": "hi"}));
        w.wait_for(|f| f["type"] == "transcript" && f["entry"]["type"] == "turn_end");
    };
    turn(&mut w, "n1");
    // Started anew: the conversation is loaded.
    drop(service);
    let _service = real_engine(&dirs);
    let mut w = Window::connect(&dirs);
    turn(&mut w, "n2");

    for method in ["session/new", "session/load"] {
        let asked = sent(&dir, method);
        assert!(!asked.is_empty(), "{method}");
        for request in asked {
            assert_eq!(
                request["params"]["_meta"]["claudeCode"]["options"]["settingSources"],
                json!([]),
                "{request}"
            );
            // Over stdin: on a command line any program on the Mac could read the bridge's
            // token and the connectors' secrets.
            for delivery in ["mcpServersDelivery", "settingsDelivery"] {
                assert_eq!(
                    request["params"]["_meta"]["claudeCode"]["options"][delivery], "initialize",
                    "{request}"
                );
            }
        }
    }
    // A mode that approves by itself is left before the first prompt of each session.
    let order: Vec<String> = complete_lines(&dir.join("agent.log"))
        .iter()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter_map(|m| m["method"].as_str().map(str::to_owned))
        .filter(|m| m == "session/set_mode" || m == "session/prompt")
        .collect();
    assert_eq!(
        order,
        [
            "session/set_mode",
            "session/prompt",
            "session/set_mode",
            "session/prompt"
        ]
    );
    for request in sent(&dir, "session/set_mode") {
        assert_eq!(request["params"]["modeId"], "default", "{request}");
    }
}

/// A tool call whose answer is read as it comes, as an agent that takes a stream reads it.
fn streamed_call(
    bridge: &(String, String),
    tool: &str,
    arguments: Value,
) -> (std::net::TcpStream, BufReader<std::net::TcpStream>) {
    let body = json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call",
        "params": {"name": tool, "arguments": arguments, "_meta": {"progressToken": "p1"}}})
    .to_string();
    let port = bridge_port(&bridge.0);
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream.set_read_timeout(Some(TIMEOUT)).unwrap();
    write!(
        stream,
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nAuthorization: {}\r\nContent-Length: {}\r\n\r\n{body}",
        bridge.1,
        body.len()
    )
    .unwrap();
    let reader = BufReader::new(stream.try_clone().unwrap());
    (stream, reader)
}

/// The next message of the stream.
fn event(reader: &mut BufReader<std::net::TcpStream>) -> Value {
    let mut line = String::new();
    loop {
        line.clear();
        assert_ne!(reader.read_line(&mut line).unwrap(), 0, "the stream ended");
        if let Some(data) = line.strip_prefix("data: ") {
            return serde_json::from_str(data).unwrap();
        }
    }
}

/// A bot on an installed agent whose bridge says every 100 ms that a call waits, with writing
/// asked about.
fn impatient(name: &str) -> (Home, Service, Window, String, (String, String)) {
    impatient_for(name, "60000")
}

/// A service whose calls over the bridge may run for `call_ms`.
fn impatient_for(name: &str, call_ms: &str) -> (Home, Service, Window, String, (String, String)) {
    let home = home(name);
    let service = Service::start_with(&home, |c| {
        c.env("APPD_ENGINE", home.join("fake-engine"))
            .env("BATE_MCP_BRIDGE_CALL_MS", call_ms)
            .env("BATE_MCP_BRIDGE_PING_MS", "100");
    });
    let mut w = Window::connect(&home);
    let (bot, bridge) = bridged_bot(&mut w, &home);
    w.ok(
        "set_permission",
        json!({"bot": bot, "kind": "write", "level": "ask"}),
    );
    (home, service, w, bot, bridge)
}

#[test]
fn an_approval_over_the_bridge_does_not_run_out_and_the_agent_hears_it_still_waits() {
    // Long enough for the write to run on a busy Mac, and still less than the person takes.
    let (_home, _service, mut w, bot, bridge) = impatient_for("ai-bridge-waits", "5000");
    let (_stream, mut answer) = streamed_call(&bridge, "memory_write", note("slow.md"));
    let question = card(&mut w, &bot);
    // Sixty signs of life are six seconds: more than a running call may take.
    for n in 1..=60 {
        let ping = event(&mut answer);
        assert_eq!(ping["method"], "notifications/progress", "{ping}");
        assert_eq!(ping["params"]["progressToken"], "p1", "{ping}");
        assert_eq!(ping["params"]["progress"], n, "{ping}");
    }
    w.ok(
        "answer",
        json!({"bot": bot, "question": question, "choice": "Approve"}),
    );
    let done = loop {
        let message = event(&mut answer);
        if message["id"] == 7 {
            break message;
        }
    };
    assert_eq!(done["result"]["isError"], false, "{done}");
    let notes = w.ok("list_memory", json!({"bot": bot})).to_string();
    assert!(notes.contains("slow.md"), "{notes}");
}

/// After the agent gave a waiting call up: its card says so, nothing ran or can run, and the bot
/// may ask again.
fn assert_given_up(w: &mut Window, bot: &str, question: &str, bridge: &(String, String)) {
    eventually("the card to say the agent gave up", || {
        questions(w, bot)
            .iter()
            .any(|q| q["gaveUp"] == true && q["question"] != question)
    });
    let told = questions(w, bot)[0].clone();
    assert_eq!(told["options"], json!(["Dismiss"]), "{told}");
    let title = told["title"].as_str().unwrap();
    assert!(title.starts_with("The agent stopped waiting"), "{title}");
    assert_eq!(
        refusal(
            w,
            "answer",
            json!({"bot": bot, "question": question, "choice": "Approve"})
        ),
        "no_such_question"
    );
    w.ok(
        "answer",
        json!({"bot": bot, "question": told["question"], "choice": "Dismiss"}),
    );
    assert!(questions(w, bot).is_empty());

    let again = call_in_background(bridge, "memory_write", note("again.md"));
    let question = card(w, bot);
    w.ok(
        "answer",
        json!({"bot": bot, "question": question, "choice": "Approve"}),
    );
    let again = again.join().unwrap();
    assert_eq!(again["isError"], false, "{again}");
    let notes = w.ok("list_memory", json!({"bot": bot})).to_string();
    assert!(!notes.contains("gone.md"), "{notes}");
}

#[test]
fn an_agent_that_cancels_its_call_runs_nothing_late() {
    let (_home, _service, mut w, bot, bridge) = impatient("ai-bridge-cancel");
    let (_stream, _answer) = streamed_call(&bridge, "memory_write", note("gone.md"));
    let question = card(&mut w, &bot);
    assert_eq!(
        bridge_status(
            &bridge,
            json!({"jsonrpc": "2.0", "method": "notifications/cancelled",
                "params": {"requestId": 7}}),
        ),
        202
    );
    assert_given_up(&mut w, &bot, &question, &bridge);
}

#[test]
fn the_whole_disk_is_given_with_the_engine_or_not_at_all() {
    let home = home("ai-claude-disk");
    let _service = Service::start_with(&home, |c| {
        c.env("APPD_ENGINE", home.join("fake-engine"));
    });
    let mut w = Window::connect(&home);
    let bot = w.create_bot();
    let row = |w: &mut Window| {
        let bots = w.ok("list_bots", json!({}));
        bots["bots"][0].clone()
    };
    w.ok("set_network", json!({"bot": bot, "hosts": ["example.com"]}));
    let refused = w.err(
        "set_agent",
        json!({"bot": bot, "command": ["claude-agent-acp"], "wholeDisk": true}),
    );
    assert!(refused.to_string().contains("network limit"), "{refused}");
    assert_eq!(row(&mut w)["wholeDisk"], false);
    assert_eq!(row(&mut w)["agent"], Value::Null);
    w.ok("set_network", json!({"bot": bot, "hosts": null}));
    w.ok(
        "set_agent",
        json!({"bot": bot, "command": ["claude-agent-acp"], "wholeDisk": true}),
    );
    assert_eq!(row(&mut w)["wholeDisk"], true);
    assert_eq!(row(&mut w)["agent"], json!(["claude-agent-acp"]));
}

#[test]
fn cards_that_wait_never_take_every_connection_of_the_bridge() {
    let (_home, _service, mut w, bot, bridge) = impatient("ai-bridge-crowd");
    let peer = w.create_bot();
    w.ok("set_bot", json!({"bot": peer, "name": "Peer"}));
    let project = json!({"name": "Site", "bots": [bot, peer]});
    w.ok("set_project", json!({"project": project}));
    // Messages need no card of their own here: the wait is for the other bot.
    w.ok(
        "set_permission",
        json!({"bot": bot, "kind": "connector", "level": "always"}),
    );
    let mut held = Vec::new();
    for n in 0..24 {
        let (stream, answer) = streamed_call(&bridge, "memory_write", note(&format!("n{n}.md")));
        eventually("the card", || questions(&mut w, &bot).len() == n + 1);
        held.push((stream, answer));
    }
    let refused = call_in_background(&bridge, "memory_write", note("more.md"))
        .join()
        .unwrap();
    assert_eq!(refused["isError"], true, "{refused}");
    let why = refused["content"][0]["text"].as_str().unwrap();
    assert!(why.contains("already wait"), "{why}");
    assert_eq!(questions(&mut w, &bot).len(), 24);
    let history = w.ok("open_bot", json!({"bot": bot}))["history"].to_string();
    assert!(
        history.contains("more.md") && history.contains("already wait"),
        "the refused call has its row: {history}"
    );
    // Nor do the other calls that wait for someone: a secret asked for and a message to a bot
    // that is busy are refused the same way.
    for (tool, args, told) in [
        (
            "request_secret",
            json!({"name": "GITHUB_TOKEN", "site": "api.github.com", "why": "read the issues"}),
            "api.github.com",
        ),
        (
            "message_bot",
            json!({"bot": "Peer", "text": "a message too many"}),
            "a message too many",
        ),
    ] {
        let refused = call_in_background(&bridge, tool, args).join().unwrap();
        assert_eq!(refused["isError"], true, "{tool}: {refused}");
        let why = refused["content"][0]["text"].as_str().unwrap();
        assert!(why.contains("already wait"), "{tool}: {why}");
        let history = w.ok("open_bot", json!({"bot": bot}))["history"].to_string();
        assert!(history.contains(told), "{tool} has its row: {history}");
    }
    assert_eq!(questions(&mut w, &bot).len(), 24);
    // Cancels and other requests still get through.
    assert!(!bridge_tools(&bridge).is_empty());
    assert_eq!(
        bridge_status(
            &bridge,
            json!({"jsonrpc": "2.0", "method": "notifications/cancelled",
                "params": {"requestId": 7}}),
        ),
        202
    );
}

/// The tools the bridge offers, by name: what they are for and what they take.
fn bridge_tools(bridge: &(String, String)) -> Vec<(String, String, Value)> {
    let (status, body) = call_agent_bridge(
        bridge,
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
    );
    assert_eq!(status, 200, "{body}");
    let body: Value = serde_json::from_str(&body).unwrap();
    body["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| {
            (
                t["name"].as_str().unwrap().to_owned(),
                t["description"].as_str().unwrap().to_owned(),
                t["inputSchema"].clone(),
            )
        })
        .collect()
}

#[test]
fn an_installed_agent_asks_for_a_secret_and_never_learns_it() {
    let dirs = home("ai-secret");
    let _service = Service::start(&dirs);
    let mut w = Window::connect(&dirs);
    let (bot, bridge) = bridged_bot(&mut w, &dirs);
    let ask = json!({"name": "shop", "site": "https://shop.example.com/login",
        "why": "Sign in to the shop"});
    let value = format!("pw-{}", std::process::id());

    let call = call_in_background(&bridge, "request_secret", ask.clone());
    let question = card(&mut w, &bot);
    let open = &questions(&mut w, &bot)[0];
    assert_eq!(
        open["secret"],
        json!({"name": "shop", "site": "shop.example.com"})
    );
    assert_eq!(open["title"], "Sign in to the shop");
    // A card for a secret is not approved by a press.
    assert_eq!(
        refusal(
            &mut w,
            "answer",
            json!({"bot": bot, "question": question, "choice": "Approve"})
        ),
        "bad_request"
    );
    w.ok(
        "answer_secret",
        json!({"bot": bot, "question": question, "value": value}),
    );
    let result = call.join().unwrap();
    assert_eq!(result["isError"], false, "{result}");
    assert!(result.to_string().contains("vault:shop"), "{result}");
    assert!(!result.to_string().contains(&value), "{result}");
    assert!(questions(&mut w, &bot).is_empty());
    let kept = w.ok("open_bot", json!({"bot": bot}));
    assert!(!kept.to_string().contains(&value), "{kept}");

    // Refused: said, and nothing is saved.
    let call = call_in_background(&bridge, "request_secret", ask);
    let question = card(&mut w, &bot);
    w.ok(
        "answer",
        json!({"bot": bot, "question": question, "choice": "Deny"}),
    );
    assert_refused(&call.join().unwrap(), "refused to give the secret");

    // What the engine refuses is refused here, with no card.
    assert_refused(
        &bridge_tool(
            &bridge,
            "request_secret",
            json!({"name": "a b", "site": "x.com", "why": "no"}),
        ),
        "`name`",
    );
    assert!(questions(&mut w, &bot).is_empty());
}

#[test]
fn an_installed_agent_waits_for_the_answer_of_the_bot_it_messages() {
    let dirs = home("ai-message");
    let _service = Service::start(&dirs);
    let mut w = Window::connect(&dirs);
    let (bot, bridge) = bridged_bot(&mut w, &dirs);
    let peer = w.ok("create_bot", json!({"name": "Bee"}))["bot"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    w.ok(
        "set_project",
        json!({"project": {"name": "Team", "bots": [bot, peer], "lead": bot}}),
    );
    w.ok(
        "set_permission",
        json!({"bot": bot, "kind": "connector", "level": "ask"}),
    );
    // The card says all of it, the command that will test the work too.
    let call = call_in_background(
        &bridge,
        "message_bot",
        json!({"bot": "Bee", "text": "count the pears", "check": "test -e pears"}),
    );
    let question = card(&mut w, &bot);
    let title = questions(&mut w, &bot)[0]["title"].to_string();
    assert!(
        title.contains("count the pears") && title.contains("test -e pears"),
        "{title}"
    );
    w.ok(
        "answer",
        json!({"bot": bot, "question": question, "choice": "Deny"}),
    );
    assert_refused(&call.join().unwrap(), "denied");

    let call = call_in_background(
        &bridge,
        "message_bot",
        json!({"bot": "Bee", "text": "count the pears"}),
    );
    let question = card(&mut w, &bot);
    w.ok(
        "answer",
        json!({"bot": bot, "question": question, "choice": "Approve"}),
    );
    let answered = call.join().unwrap();
    assert_eq!(answered["isError"], false, "{answered}");
    // The other bot's own words, not a note that the message was sent.
    let reply = w.ok("open_bot", json!({"bot": peer}))["history"].to_string();
    let said = answered["content"][0]["text"].as_str().unwrap();
    assert!(!said.contains("Sent message"), "{said}");
    assert!(said.contains("hello"), "{said}: {reply}");
}

#[test]
fn an_installed_agent_gets_a_screenshot_as_a_picture_and_none_of_a_password_page() {
    let dirs = home("ai-shot");
    let chrome = headless_chrome(&dirs);
    let _service = Service::start_with(&dirs, |c| {
        c.env("APPD_ENGINE", dirs.join("fake-engine"))
            .env("APPD_CHROME", &chrome)
            .env("BATE_BROWSER_ALLOW_LOCAL", "1");
    });
    let mut w = Window::connect(&dirs);
    let (bot, bridge) = bridged_bot(&mut w, &dirs);
    for kind in ["browser_read", "browser_act", "connector"] {
        w.ok(
            "set_permission",
            json!({"bot": bot, "kind": kind, "level": "always"}),
        );
    }
    let (site, _) = web_site();
    let open = json!({"action": "open", "url": format!("{site}/two")});
    let opened = bridge_tool(&bridge, "browser", open);
    assert_eq!(opened["isError"], false, "{opened}");
    let shoot = json!({"action": "screenshot"});
    let shot = bridge_tool(&bridge, "browser", shoot.clone());
    assert_eq!(shot["isError"], false, "{shot}");
    let picture = &shot["content"][1];
    assert_eq!(picture["type"], "image", "{shot}");
    assert_eq!(picture["mimeType"], "image/png", "{shot}");
    assert!(!picture["data"].as_str().unwrap().is_empty());
    // The picture is in the step filmstrip too, and the call's row can find it there.
    eventually("the call's picture", || {
        let history = w.ok("open_bot", json!({"bot": bot}))["history"].clone();
        history
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["entry"]["type"] == "tool_pictures")
    });
    let history = w.ok("open_bot", json!({"bot": bot}))["history"].clone();
    let entries: Vec<&Value> = history
        .as_array()
        .unwrap()
        .iter()
        .map(|i| &i["entry"])
        .collect();
    let shown = entries
        .iter()
        .find(|e| e["type"] == "tool_pictures")
        .unwrap();
    let call = entries
        .iter()
        .find(|e| e["type"] == "tool_start" && e["args"]["action"] == "screenshot")
        .unwrap();
    assert_eq!(shown["call"], call["call"], "{history}");
    let frames = w.ok("list_step_frames", json!({"bot": bot}))["frames"].clone();
    assert_eq!(frames[0]["id"], shown["frames"][0], "{frames}");

    // Once the site has a secret, its pages are not pictured: refused here as for the engine.
    let ask = json!({"name": "shop", "site": "127.0.0.1", "why": "Sign in"});
    let call = call_in_background(&bridge, "request_secret", ask);
    let question = card(&mut w, &bot);
    w.ok(
        "answer_secret",
        json!({"bot": bot, "question": question, "value": "kept-from-the-agent"}),
    );
    call.join().unwrap();
    let shot = bridge_tool(&bridge, "browser", shoot);
    assert!(shot.to_string().contains("No picture was taken"), "{shot}");
    assert_eq!(shot["content"].as_array().unwrap().len(), 1, "{shot}");
    let frames = w.ok("list_step_frames", json!({"bot": bot}))["frames"].clone();
    assert_eq!(
        frames.as_array().unwrap().len(),
        1,
        "no picture of it kept: {frames}"
    );
}

/// A service with Bate's own engine and one bot on the made-up model `gemma` of a chat server
/// that answers with what `answer` makes of each request.
fn on_model(
    home: &Path,
    answer: impl Fn(&Value) -> (u16, String) + Send + Sync + 'static,
) -> (
    Service,
    Window,
    String,
    std::sync::Arc<std::sync::Mutex<Vec<ClaudeCall>>>,
) {
    build_engine();
    let (url, calls) = claude_stand_in(move |call| answer(&call.body));
    let url = url.replace("/anthropic/v1", "/v1");
    let service = Service::start_with(home, |c| {
        c.env_remove("APPD_ENGINE")
            .env_remove("BATE_MODEL_API_KEY")
            .env("BATE_MODEL_BASE_URL", &url)
            .env("APPD_LAN_PORT", "0");
    });
    let mut w = Window::connect(home);
    let bot = w.create_bot();
    w.ok("set_model", json!({"bot": bot, "model": "gemma"}));
    (service, w, bot, calls)
}

fn chat_reply(text: &str) -> String {
    let chunk = json!({"choices": [{"index": 0, "delta": {"content": text},
        "finish_reason": "stop"}]});
    format!("data: {chunk}\n\ndata: [DONE]\n\n")
}

fn chat_refusal(message: &str) -> String {
    json!({"error": {"message": message, "type": "invalid_request_error"}}).to_string()
}

/// Sends `text` and waits for the turn's end: the reason, and the bot's history after it.
fn said_turn(w: &mut Window, bot: &str, nonce: &str, text: &str) -> (Value, Vec<Value>) {
    w.ok("prompt", json!({"bot": bot, "nonce": nonce, "text": text}));
    let end = w.wait_for(|f| {
        f["type"] == "transcript" && f["bot"] == bot && f["entry"]["type"] == "turn_end"
    });
    let history = w.ok("open_bot", json!({"bot": bot}))["history"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["entry"].clone())
        .collect();
    (end["entry"]["reason"].clone(), history)
}

fn notices(history: &[Value]) -> Vec<String> {
    history
        .iter()
        .filter(|e| e["type"] == "notice")
        .map(|e| e["text"].as_str().unwrap().to_owned())
        .collect()
}

fn lacks(w: &mut Window) -> Value {
    w.ok("list_bots", json!({}))["bots"][0]["modelLacks"].clone()
}

#[test]
fn a_model_that_takes_no_tools_is_said_once_and_the_bot_goes_on_as_chat_only() {
    let dirs = home("ai-no-tools");
    let (_service, mut w, bot, calls) = on_model(&dirs, |body| {
        if body["tools"].is_array() {
            (
                400,
                chat_refusal("registry.ollama.ai/library/gemma does not support tools"),
            )
        } else {
            (200, chat_reply("Just words."))
        }
    });
    let (end, history) = said_turn(&mut w, &bot, "n1", "hi");
    assert_eq!(end, "done");
    assert!(json!(history).to_string().contains("Just words."));
    let said = notices(&history);
    assert_eq!(
        said,
        [
            "gemma takes no tools, so the bot can only chat. Choose another model to let it use them."
        ]
    );
    assert_eq!(lacks(&mut w), json!(["tools"]));

    let before = calls.lock().unwrap().len();
    let (end, history) = said_turn(&mut w, &bot, "n2", "again");
    assert_eq!(end, "done");
    assert_eq!(notices(&history), said, "said once");
    let calls = calls.lock().unwrap();
    let later = &calls[before..];
    assert_eq!(later.len(), 1, "no request is spent on tools again");
    assert!(later[0].body["tools"].is_null(), "{}", later[0].body);
    let system = later[0].body["messages"][0]["content"].as_str().unwrap();
    assert!(system.contains("You have no tools"), "{system}");
    drop(calls);

    // Another model is asked afresh.
    w.ok("set_model", json!({"bot": bot, "model": "other"}));
    assert_eq!(lacks(&mut w), Value::Null);
}

#[test]
fn a_model_that_takes_no_pictures_gets_the_text_and_the_person_is_told() {
    let dirs = home("ai-no-images");
    let (_service, mut w, bot, calls) = on_model(&dirs, |body| {
        if body["messages"].to_string().contains("image_url") {
            (400, chat_refusal("gemma does not support image input"))
        } else {
            (200, chat_reply("I read the text."))
        }
    });
    let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
    let id = w.send(
        "attach",
        json!({"bot": bot, "name": "dot.png", "data": png, "last": true}),
    );
    w.wait_for(|f| f["type"] == "response" && f["id"] == id.as_str());
    let (end, history) = said_turn(
        &mut w,
        &bot,
        "n1",
        "what is this\n\nAttached:\n- attachments/dot.png",
    );
    assert_eq!(end, "done", "{history:?}");
    assert_eq!(
        notices(&history),
        [
            "gemma takes no pictures, so it was given the text alone. Choose another model to let it see them."
        ]
    );
    assert_eq!(lacks(&mut w), json!(["images"]));
    let calls = calls.lock().unwrap();
    let last = &calls.last().unwrap().body;
    assert!(last["tools"].is_array(), "it keeps its tools: {last}");
    assert!(last.to_string().contains("cannot see pictures"), "{last}");
}

#[test]
fn a_tool_call_written_as_text_runs_nothing_and_is_said() {
    let dirs = home("ai-written-call");
    let written = r#"```json
{"name": "run", "arguments": {"command": "touch ran"}}
```"#;
    let (_service, mut w, bot, calls) = on_model(&dirs, move |_| (200, chat_reply(written)));
    let (end, history) = said_turn(&mut w, &bot, "n1", "do it");
    assert_eq!(end, "done");
    assert_eq!(
        notices(&history),
        ["gemma wrote a tool call as text, so nothing was run. Choose a model that can use tools."]
    );
    assert!(
        history.iter().all(|e| e["type"] != "tool_start"),
        "{history:?}"
    );
    assert!(!dirs.join("bots").join(&bot).join("ran").exists());
    assert_eq!(calls.lock().unwrap().len(), 1);
}

/// What the transcript of `bot` shows of calls: each row's tool.
fn call_rows(w: &mut Window, bot: &str) -> Vec<String> {
    w.ok("open_bot", json!({"bot": bot}))["history"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["entry"]["type"] == "tool_start")
        .map(|row| row["entry"]["tool"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn an_agents_report_is_dropped_only_for_a_call_that_has_the_services_row() {
    let (home, _service, mut w, bot, bridge) = impatient("ai-reports");
    assert!(bridge_tool(&bridge, "memory_list", json!({}))["isError"] != true);
    assert_refused(&bridge_tool(&bridge, "message_bot", json!({})), "required");
    // An Apple app's call, which the agent names by the app: refused as it stands, so nothing of
    // the person's Mail is asked.
    assert_eq!(bridge_tool(&bridge, "mail", json!({}))["isError"], true);
    let report = |call: &str, tool: &str, args: Value| {
        json!({"type": "bridge_report", "call": call, "tool": tool, "args": args,
            "output": format!("said {call}"), "isError": false})
        .to_string()
    };
    let reports = [
        report("same", "memory_list", json!({})),
        report("refused", "message_bot", json!({})),
        report("app", "mail", json!({})),
        // The bridge received one call of this, not two.
        report("again", "memory_list", json!({})),
        report("never", "browser", json!({"action": "look"})),
    ];
    fs::write(
        home.join("bots").join(&bot).join("reports.jsonl"),
        reports.join("\n") + "\n",
    )
    .unwrap();
    w.ok("abort", json!({"bot": bot}));
    w.wait_for(|f| f["type"] == "transcript" && f["entry"]["type"] == "turn_end");
    assert_eq!(
        call_rows(&mut w, &bot),
        [
            "bate__memory_list",
            "bate__message_bot",
            "bate__apple",
            "mcp__bate__memory_list",
            "mcp__bate__browser"
        ]
    );
}

#[test]
fn a_conversation_with_calls_and_pictures_goes_on_on_a_model_that_takes_neither() {
    let dirs = home("ai-history");
    // `gemma` takes both; `plain` refuses tools, calls, their results and pictures.
    let (_service, mut w, bot, calls) = on_model(&dirs, |body| {
        let said = body["messages"].to_string();
        if body["model"] == "plain" {
            if body["tools"].is_array()
                || said.contains("\"tool_calls\"")
                || said.contains("\"role\":\"tool\"")
            {
                return (400, chat_refusal("plain does not support tools"));
            }
            if said.contains("image_url") {
                return (400, chat_refusal("plain does not support image input"));
            }
            return (200, chat_reply("Still here."));
        }
        if said.contains("\"role\":\"tool\"") {
            return (200, chat_reply("Written."));
        }
        let call = json!({"choices": [{"index": 0, "delta": {"tool_calls": [{"index": 0,
            "id": "c1", "type": "function", "function": {"name": "run",
            "arguments": "{\"command\":\"echo hi\"}"}}]}, "finish_reason": "tool_calls"}]});
        (200, format!("data: {call}\n\ndata: [DONE]\n\n"))
    });
    w.ok(
        "set_permission",
        json!({"bot": bot, "kind": "run", "level": "always"}),
    );
    let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
    let id = w.send(
        "attach",
        json!({"bot": bot, "name": "dot.png", "data": png, "last": true}),
    );
    w.wait_for(|f| f["type"] == "response" && f["id"] == id.as_str());
    let (end, _) = said_turn(
        &mut w,
        &bot,
        "n1",
        "look\n\nAttached:\n- attachments/dot.png",
    );
    assert_eq!(end, "done");
    w.ok("set_model", json!({"bot": bot, "model": "plain"}));
    let (end, history) = said_turn(&mut w, &bot, "n2", "and now?");
    assert_eq!(end, "done", "{history:?}");
    assert!(json!(history).to_string().contains("Still here."));
    let calls = calls.lock().unwrap();
    let last = calls.last().unwrap().body["messages"].to_string();
    assert!(
        last.contains("Called the tools: run") && last.contains("A tool answered"),
        "{last}"
    );
}

#[test]
fn a_call_that_runs_past_its_time_ends_the_turns_authority() {
    let dirs = home("ai-running-timeout");
    let shortcuts = dirs.join("shortcuts");
    fs::write(&shortcuts, "#!/bin/sh\nexec sleep 8\n").unwrap();
    fs::set_permissions(&shortcuts, fs::Permissions::from_mode(0o755)).unwrap();
    let _service = Service::start_with(&dirs, |c| {
        c.env("APPD_ENGINE", dirs.join("fake-engine"))
            .env("BATE_SHORTCUTS", &shortcuts)
            .env("BATE_MCP_BRIDGE_CALL_MS", "1500");
    });
    let mut w = Window::connect(&dirs);
    let (bot, bridge) = bridged_bot(&mut w, &dirs);
    w.ok(
        "set_permission",
        json!({"bot": bot, "kind": "apple_read", "level": "always"}),
    );
    assert_refused(
        &bridge_tool(&bridge, "shortcuts", json!({"action": "list"})),
        "timed out",
    );
    assert_refused(&bridge_tool(&bridge, "memory_list", json!({})), "no turn");
}

#[test]
fn a_command_saved_before_that_starts_an_old_adapter_stays_as_it_is_and_does_not_start() {
    let home = home("old-wrapper");
    let stored =
        r#"["env","CLAUDE_CONFIG_DIR=/x","npx","@agentclientprotocol/claude-agent-acp@0.107.0"]"#;
    let bot = {
        let _service = Service::start(&home);
        let mut w = Window::connect(&home);
        let bot = w.create_bot();
        w.ok(
            "set_agent",
            json!({"bot": bot, "command": ["some-agent"], "wholeDisk": true}),
        );
        bot
    };
    rusqlite::Connection::open(home.join("app.db"))
        .unwrap()
        .execute(
            "UPDATE agents SET command = ?2 WHERE bot = ?1",
            rusqlite::params![bot, stored],
        )
        .unwrap();
    let _service = Service::start_with(&home, |c| {
        c.env("PATH", "/usr/bin:/bin");
    });
    let mut w = Window::connect(&home);
    let said = w
        .err(
            "prompt",
            json!({"bot": bot, "nonce": "n1", "text": "hello"}),
        )
        .to_string();
    assert!(said.contains("shows your secrets"), "{said}");
    assert!(said.contains("Settings, under Engine"), "{said}");
    let kept: String = rusqlite::Connection::open(home.join("app.db"))
        .unwrap()
        .query_row("SELECT command FROM agents WHERE bot = ?1", [&bot], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(kept, stored);
}
