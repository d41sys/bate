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

/// A bot on an installed agent whose bridge gives a running call 300 ms and says every 100 ms
/// that it waits, with writing asked about.
fn impatient(name: &str) -> (Home, Service, Window, String, (String, String)) {
    let home = home(name);
    let service = Service::start_with(&home, |c| {
        c.env("APPD_ENGINE", home.join("fake-engine"))
            .env("BATE_MCP_BRIDGE_CALL_MS", "300")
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
    let (_home, _service, mut w, bot, bridge) = impatient("ai-bridge-waits");
    let (_stream, mut answer) = streamed_call(&bridge, "memory_write", note("slow.md"));
    let question = card(&mut w, &bot);
    // Ten signs of life are a second: three times what a running call may take.
    for n in 1..=10 {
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
fn an_agent_that_hangs_up_leaves_a_card_that_says_so_and_may_ask_again() {
    let (_home, _service, mut w, bot, bridge) = impatient("ai-bridge-hangup");
    let (stream, answer) = streamed_call(&bridge, "memory_write", note("gone.md"));
    let question = card(&mut w, &bot);
    stream.shutdown(std::net::Shutdown::Both).unwrap();
    drop((stream, answer));
    assert_given_up(&mut w, &bot, &question, &bridge);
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
fn claude_on_this_mac_says_what_it_finds_of_claude_and_of_the_program_that_connects_it() {
    let home = home("ai-claude-found");
    let bin = home.join("bin");
    shell_with_path(&home, &bin.display().to_string());
    let _service = Service::start_with(&home, |c| {
        c.env("APPD_ENGINE", home.join("fake-engine"))
            .env("PATH", &bin);
    });
    let mut w = Window::connect(&home);
    assert_eq!(
        w.ok("claude_code", json!({})),
        json!({"claude": null, "command": null,
            "adapter": {"name": "claude-agent-acp", "version": null}})
    );
    // Installed by the person since: found when asked again.
    program(&bin, "claude");
    program(&bin, "claude-code-acp");
    assert_eq!(
        w.ok("claude_code", json!({})),
        json!({"claude": bin.join("claude"), "command": ["claude-code-acp"],
            "adapter": {"name": "claude-agent-acp", "version": null}})
    );
}

/// A Claude adapter that writes down which `claude` it was told to run, and is signed out where
/// the file `signed-out-new` or `signed-out-prompt` lies in the bot's folder.
const CLAUDE_STAND_IN: &str = r#"#!/bin/sh
W="${BATE_WORK_DIR:-.}"
printf '%s' "$CLAUDE_CODE_EXECUTABLE" > "$W/claude-exe"
refused() { printf '{"jsonrpc":"2.0","id":%s,"error":{"code":-32000,"message":"Authentication required"}}\n' "$1"; }
while IFS= read -r line; do
  id=$(printf '%s' "$line" | /usr/bin/sed -n 's/^{"id":\([0-9]*\),.*/\1/p')
  case "$line" in
    *'"method":"initialize"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":true,"mcpCapabilities":{"http":true}}}}\n' "$id" ;;
    *'"method":"session/new"'*) if [ -e "$W/signed-out-new" ]; then refused "$id"; else printf '{"jsonrpc":"2.0","id":%s,"result":{"sessionId":"s1"}}\n' "$id"; fi ;;
    *'"method":"session/prompt"'*) if [ -e "$W/signed-out-prompt" ]; then refused "$id"; else printf '{"jsonrpc":"2.0","id":%s,"result":{"stopReason":"end_turn"}}\n' "$id"; fi ;;
  esac
done
"#;

#[test]
fn the_claude_adapter_runs_the_persons_own_claude_and_a_missing_sign_in_is_an_instruction() {
    build_engine();
    let dirs = home("ai-claude-signin");
    let bin = home("ai-claude-signin-bin");
    let claude = program(&bin, "claude");
    let adapter = bin.join("claude-agent-acp");
    fs::write(&adapter, CLAUDE_STAND_IN).unwrap();
    fs::set_permissions(&adapter, fs::Permissions::from_mode(0o755)).unwrap();
    shell_with_path(&dirs, &bin.display().to_string());
    // Only the stand-ins and the system's own programs: never a `claude` the tester has.
    let _service = Service::start_with(&dirs, |c| {
        c.env_remove("APPD_ENGINE")
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()));
    });
    let mut w = Window::connect(&dirs);
    const SAY: &str = "Claude Code is not signed in on this Mac. Open Terminal, run `claude` and \
        sign in there with your own account, then send your message again.";
    for (n, flag) in ["signed-out-prompt", "signed-out-new"]
        .into_iter()
        .enumerate()
    {
        let bot = working_bot(&mut w, &dirs, &adapter, flag, &[flag]);
        let prompt = w.send(
            "prompt",
            json!({"bot": bot, "nonce": format!("n{n}"), "text": "hi"}),
        );
        let said = w.wait_for(|f| {
            let text = f.to_string();
            text.contains("Authentication required") || text.contains("not signed in")
        });
        let text = said.to_string();
        assert!(text.contains(SAY), "{flag} ({prompt}): {text}");
        assert!(!text.contains("Authentication required"), "{flag}: {text}");
        assert_eq!(
            fs::read_to_string(dirs.join("bots").join(&bot).join("claude-exe")).unwrap(),
            claude.display().to_string()
        );
    }
}
