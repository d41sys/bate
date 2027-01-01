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

/// A bot on an installed agent whose bridge gives a running call 300 ms and says every 100 ms
/// that it waits, with writing asked about.
fn impatient(name: &str) -> (Home, Service, Window, String, (String, String)) {
    impatient_for(name, "300")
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
    let none = json!({"name": "claude-agent-acp", "version": null, "old": null});
    assert_eq!(
        w.ok("claude_code", json!({})),
        json!({"claude": null, "typed": "claude", "version": null, "tooOld": false,
            "signedIn": null, "command": null, "adapter": none})
    );
    // Installed by the person since: found when asked again.
    let claude = claude_program(&bin, "2.1.330", "1");
    // The predecessor of the connection counts for nothing, and an old one only as old.
    program(&bin, "claude-code-acp");
    claude_adapter(&bin, "0.107.1");
    let found = w.ok("claude_code", json!({}));
    assert_eq!(found["claude"], json!(claude), "{found}");
    assert_eq!(found["command"], Value::Null, "{found}");
    assert_eq!(found["adapter"]["old"], "0.107.1", "{found}");
    claude_adapter(&bin, "0.108.0");
    assert_eq!(
        w.ok("claude_code", json!({})),
        json!({"claude": claude, "typed": "claude", "version": "2.1.330", "tooOld": false,
            "signedIn": false,
            "command": ["claude-agent-acp"], "adapter": none})
    );
    let bot = w.create_bot();
    let refused = w.err(
        "set_agent",
        json!({"bot": bot, "command": ["claude-code-acp"]}),
    );
    assert!(
        refused.to_string().contains("claude-agent-acp"),
        "{refused}"
    );
    // Typed by hand, it is recognised where it is the command that is run.
    for command in [
        &["npx", "@zed-industries/claude-code-acp"][..],
        &["ssh", "build-box", "claude-code-acp"],
    ] {
        let refused = w.err("set_agent", json!({"bot": bot, "command": command}));
        let said = refused.to_string();
        assert!(said.contains("shows your secrets"), "{command:?}: {said}");
    }
    w.ok(
        "set_agent",
        json!({"bot": bot, "command": ["npx", "@agentclientprotocol/claude-agent-acp@0.109.1"]}),
    );
}

/// A `claude` of `version` whose `auth status` prints `$HERE/status` and ends with `code`. Every
/// run is written down beside it.
fn claude_program(bin: &Path, version: &str, code: &str) -> PathBuf {
    let path = program(bin, "claude");
    fs::write(
        &path,
        format!(
            "#!/bin/sh\nhere=$(/usr/bin/dirname \"$0\")\necho \"$*\" >> \"$here/ran\"\ncase \"$1\" in\n\
             --version) echo '{version} (Claude Code)' ;;\n\
             auth) [ -e \"$here/status\" ] && /bin/cat \"$here/status\"; exit {code} ;;\nesac\n"
        ),
    )
    .unwrap();
    path
}

#[test]
fn whether_claude_is_signed_in_is_asked_only_by_its_own_status_command() {
    let home = home("ai-claude-status");
    let bin = home.join("bin");
    shell_with_path(&home, &bin.display().to_string());
    let _service = Service::start_with(&home, |c| {
        c.env("APPD_ENGINE", home.join("fake-engine"))
            .env("PATH", &bin);
    });
    let mut w = Window::connect(&home);
    let mut asked = |version: &str, code: &str, said: &str| {
        claude_program(&bin, version, code);
        fs::write(bin.join("status"), said).unwrap();
        fs::write(bin.join("ran"), "").unwrap();
        let found = w.ok("claude_code", json!({}));
        (found, fs::read_to_string(bin.join("ran")).unwrap())
    };
    let (found, ran) = asked(
        "2.1.327",
        "0",
        r#"{"loggedIn":true,"authMethod":"claude.ai"}"#,
    );
    assert_eq!(found["signedIn"], true, "{found}");
    assert_eq!(ran, "--version\nauth status\n");
    // A sign-in that lives in the person's own settings is not one Bate's sessions have.
    let (found, _) = asked("2.1.330", "0", r#"{"authMethod":"api_key_helper"}"#);
    assert_eq!(found["signedIn"], Value::Null, "{found}");
    let (found, _) = asked("2.1.330", "2", "");
    assert_eq!(found["signedIn"], Value::Null, "{found}");
    // An older one might take the words for a prompt, and is not asked.
    let (found, ran) = asked("2.1.326", "0", "");
    assert_eq!(
        (&found["tooOld"], &found["signedIn"]),
        (&json!(true), &Value::Null),
        "{found}"
    );
    assert_eq!(ran, "--version\n");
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

/// A Claude adapter that writes down which `claude` it was told to run, and is signed out where
/// the file `signed-out-new` or `signed-out-prompt` lies in the bot's folder.
const CLAUDE_STAND_IN: &str = r#"#!/bin/sh
[ "$1" = --version ] && { echo 0.109.1; exit 0; }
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
    signed_out_on("ai-claude-signin", false, "claude");
}

#[test]
fn a_claude_the_persons_shell_does_not_find_is_named_by_its_place() {
    signed_out_on("ai-claude-signin-local", true, "~/.local/bin/claude");
}

/// A bot on Claude Code whose sign-in is missing, with `claude` on the shell's `PATH`, or only
/// where Anthropic's installer puts it: the person is told to run `typed`.
fn signed_out_on(name: &str, installed_only: bool, typed: &str) {
    build_engine();
    let dirs = home(name);
    let bin = home(&format!("{name}-bin"));
    let claude = if installed_only {
        program(&dirs.join(".local/bin"), "claude")
    } else {
        program(&bin, "claude")
    };
    let adapter = bin.join("claude-agent-acp");
    fs::write(&adapter, CLAUDE_STAND_IN).unwrap();
    fs::set_permissions(&adapter, fs::Permissions::from_mode(0o755)).unwrap();
    shell_with_path(&dirs, &bin.display().to_string());
    // Only the stand-ins and the system's own programs: never a `claude` the tester has.
    let _service = Service::start_with(&dirs, |c| {
        c.env_remove("APPD_ENGINE")
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .env("HOME", &*dirs);
    });
    let mut w = Window::connect(&dirs);
    let say = format!(
        "Claude Code is not signed in on this Mac. Open Terminal, run `{typed}` and sign in there \
         with your own account, then send your message again. Your own Claude Code settings, deny \
         rules, hooks and key helpers do not apply in Bate."
    );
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
        assert!(text.contains(&say), "{flag} ({prompt}): {text}");
        assert!(!text.contains("Authentication required"), "{flag}: {text}");
        assert_eq!(
            fs::read_to_string(dirs.join("bots").join(&bot).join("claude-exe")).unwrap(),
            claude.display().to_string()
        );
    }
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
fn every_ai_is_told_of_bates_tools_in_the_same_words() {
    build_engine();
    // What Bate's own engine offers its model.
    let done = json!({"choices": [{"index": 0, "delta": {"content": "Done."}}]});
    let (url, requests) = scripted_model(vec![done]);
    let own = home("ai-table-own");
    let _own = Service::start_with(&own, |c| {
        c.env_remove("APPD_ENGINE")
            .env_remove("BATE_MODEL_API_KEY")
            .env("BATE_MODEL_BASE_URL", &url)
            .env("APPD_LAN_PORT", "0");
    });
    let mut w = Window::connect(&own);
    let bot = w.create_bot();
    let peer = w.ok("create_bot", json!({"name": "Bee"}))["bot"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    w.ok(
        "set_project",
        json!({"project": {"name": "Team", "bots": [bot, peer], "lead": bot}}),
    );
    w.ok("set_model", json!({"bot": bot, "model": "m1"}));
    w.send("prompt", json!({"bot": bot, "nonce": "n1", "text": "hi"}));
    let request = requests.recv_timeout(TIMEOUT).unwrap();
    let engine: Vec<(String, String, Value)> = request["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| {
            let f = &t["function"];
            (
                f["name"].as_str().unwrap().to_owned(),
                f["description"].as_str().unwrap().to_owned(),
                f["parameters"].clone(),
            )
        })
        .collect();

    // And what an installed agent is offered.
    let installed = home("ai-table-installed");
    let _installed = Service::start(&installed);
    let mut w = Window::connect(&installed);
    let (_, bridge) = bridged_bot(&mut w, &installed);
    let agent = bridge_tools(&bridge);
    // The engine knows each by the agent's structured name of it.
    for (name, ..) in &agent {
        let own = format!("mcp__bate__{name}");
        assert_eq!(proto::tooldefs::bridge_tool(&own), Some(name.as_str()));
    }

    // An agent has these of its own, or they are the engine's way of running itself.
    let agents_own = [
        "read",
        "write",
        "edit",
        "apply_patch",
        "bash",
        "run",
        "search",
        "find_files",
        "web_fetch",
        "plan",
        "agent",
        "fan_out",
        "check_back",
        "load_tool_schema",
        // Opens the folder by starting Bate's own engine again, in the middle of a conversation.
        "ask_for_folder",
    ];
    // These an agent needs and the engine does not: it reads the notes and the Surfaces as
    // its own files and prompt. `vault` is offered by the engine only to a bot given the
    // notes vault, and `note_for_next_run` only in a routine's run.
    let bridge_only = [
        "memory_list",
        "memory_read",
        "memory_write",
        "read_recording",
        "list_surfaces",
        "read_surface",
        "list_peers",
        "vault",
        "note_for_next_run",
    ];
    let shared: Vec<&(String, String, Value)> = engine
        .iter()
        .filter(|t| !agents_own.contains(&t.0.as_str()))
        .collect();
    for tool in &shared {
        assert!(
            agent.iter().any(|a| a == *tool),
            "{}: the engine offers {tool:?}",
            tool.0
        );
    }
    let mut more: Vec<&str> = agent
        .iter()
        .map(|a| a.0.as_str())
        .filter(|name| !shared.iter().any(|t| t.0 == *name))
        .collect();
    more.sort_unstable();
    let mut expected = bridge_only.to_vec();
    expected.sort_unstable();
    assert_eq!(more, expected);
    let names: Vec<&str> = shared.iter().map(|t| t.0.as_str()).collect();
    for name in [
        "browser",
        "browser_vault_fill",
        "request_secret",
        "desktop",
        "mail",
        "calendar",
        "message_bot",
        "propose_routine",
        "emit_brief_card",
        "nothing_to_report",
    ] {
        assert!(names.contains(&name), "{name}: {names:?}");
    }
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
fn an_installed_agent_puts_up_a_brief_card_and_says_when_there_is_nothing_to_report() {
    let dirs = home("ai-brief");
    let _service = Service::start(&dirs);
    let mut w = Window::connect(&dirs);
    let (bot, bridge) = bridged_bot(&mut w, &dirs);
    let card = json!({"title": "Triage", "summary": "One reply is due",
        "actions": [{"id": "a1", "label": "Note it", "preview": "Write a note",
            "tool": "memory_write", "arguments": {"name": "n.md", "text": "x"}}]});
    let put = bridge_tool(&bridge, "emit_brief_card", card);
    assert_eq!(put["isError"], false, "{put}");
    let briefs = w.ok("list_briefs", json!({"bot": bot}))["briefs"].clone();
    assert_eq!(briefs[0]["title"], "Triage", "{briefs}");
    assert_eq!(briefs[0]["actions"][0]["status"], "pending", "{briefs}");
    assert_refused(
        &bridge_tool(&bridge, "emit_brief_card", json!({"title": "x"})),
        "summary",
    );

    let silent = bridge_tool(&bridge, "nothing_to_report", json!({"reason": "quiet"}));
    assert_eq!(silent["isError"], false, "{silent}");
    assert!(silent.to_string().contains("nothing to report"), "{silent}");

    let drafted = bridge_tool(
        &bridge,
        "propose_routine",
        json!({"name": "Morning", "prompt": "Look at the mail",
            "schedule": {"frequency": "daily", "time": "09:00"}}),
    );
    assert_eq!(drafted["isError"], false, "{drafted}");
    assert!(
        drafted.to_string().contains("Nothing is created until"),
        "{drafted}"
    );
    let kept = w.ok("open_bot", json!({"bot": bot}));
    assert!(kept.to_string().contains("routine_card"), "{kept}");
    assert_eq!(
        w.ok("list_routines", json!({"bot": bot}))["routines"],
        json!([])
    );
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
fn another_bad_request_is_not_taken_for_a_model_without_tools() {
    let dirs = home("ai-bad-request");
    let (_service, mut w, bot, calls) = on_model(&dirs, |_| {
        (
            400,
            chat_refusal("tools.0.function.parameters: the schema is not valid"),
        )
    });
    let (end, history) = said_turn(&mut w, &bot, "n1", "hi");
    assert_eq!(end, "error", "{history:?}");
    assert!(notices(&history).iter().all(|n| !n.contains("tools, so")));
    assert_eq!(lacks(&mut w), Value::Null);
    let calls = calls.lock().unwrap();
    assert!(
        calls.iter().all(|c| c.body["tools"].is_array()),
        "never asked without them"
    );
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

#[test]
fn claude_is_asked_to_think_the_way_its_model_takes_and_a_refused_level_is_said() {
    let (url, calls) = claude_stand_in(|call| {
        let effort = &call.body["output_config"]["effort"];
        if effort == "xhigh" {
            (
                400,
                claude_error("invalid_request_error", "effort `xhigh` is not supported"),
            )
        } else {
            (200, claude_reply("Done."))
        }
    });
    let dirs = home("ai-thinking");
    let _service = start_for_claude(&dirs);
    let mut w = Window::connect(&dirs);
    w.ok("set_provider", json!({"url": url, "key": "sk-ant-made-up"}));
    let bot = w.create_bot();
    let ask = |w: &mut Window, nonce: &str, model: &str, effort: &str| {
        w.ok(
            "set_model",
            json!({"bot": bot, "model": model, "effort": effort}),
        );
        let (end, history) = said_turn(w, &bot, nonce, "hi");
        assert_eq!(end, "done", "{history:?}");
        let body = calls.lock().unwrap().last().unwrap().body.clone();
        (body, notices(&history))
    };
    // Claude 4.6 and later: adaptive thinking and an effort, no budget.
    let (body, said) = ask(&mut w, "n1", "claude-sonnet-5-5", "minimal");
    assert_eq!(
        body["thinking"],
        json!({"type": "adaptive", "display": "summarized"}),
        "{body}"
    );
    assert_eq!(body["output_config"], json!({"effort": "low"}), "{body}");
    assert!(said.is_empty(), "{said:?}");
    // Older ones keep the budget.
    let (body, _) = ask(&mut w, "n2", "claude-haiku-4-5-20251001", "high");
    assert_eq!(
        body["thinking"],
        json!({"type": "enabled", "budget_tokens": 8192}),
        "{body}"
    );
    assert!(body["output_config"].is_null(), "{body}");
    // A level the model refuses: asked without, and said.
    let (body, said) = ask(&mut w, "n3", "claude-opus-4-7", "xhigh");
    assert!(body["thinking"].is_null(), "{body}");
    assert_eq!(
        said,
        ["claude-opus-4-7 did not take the thinking level, so it was asked without one."]
    );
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
fn a_waiting_call_that_the_bridge_refuses_later_has_its_row() {
    let (_home, _service, mut w, bot, bridge) = impatient("ai-refused-late");
    let closed = call_in_background(&bridge, "memory_write", note("closed.md"));
    card(&mut w, &bot);
    w.ok(
        "set_permission",
        json!({"bot": bot, "kind": "write", "level": "never"}),
    );
    assert_eq!(closed.join().unwrap()["isError"], true);
    w.ok(
        "set_permission",
        json!({"bot": bot, "kind": "write", "level": "ask"}),
    );
    let ended = call_in_background(&bridge, "memory_write", note("ended.md"));
    card(&mut w, &bot);
    w.ok("abort", json!({"bot": bot}));
    assert_eq!(ended.join().unwrap()["isError"], true);
    let history = w.ok("open_bot", json!({"bot": bot}))["history"].to_string();
    for name in ["closed.md", "ended.md"] {
        assert!(history.contains(name), "{name}: {history}");
    }
    assert_eq!(
        call_rows(&mut w, &bot),
        ["bate__memory_write", "bate__memory_write"]
    );
}

#[test]
fn a_call_the_bridge_refuses_at_once_still_has_its_row() {
    let dirs = home("ai-refused-row");
    let _service = Service::start(&dirs);
    let mut w = Window::connect(&dirs);
    let (bot, bridge) = bridged_bot(&mut w, &dirs);
    assert_refused(&bridge_tool(&bridge, "message_bot", json!({})), "required");
    let history = w.ok("open_bot", json!({"bot": bot}))["history"].to_string();
    assert!(
        history.contains("bate__message_bot") && history.contains("required"),
        "{history}"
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
fn what_a_model_lacks_is_kept_for_that_model_and_shown_only_while_the_bot_has_it() {
    let dirs = home("ai-marks");
    let (_service, mut w, bot, _calls) = on_model(&dirs, |body| {
        if body["model"] == "gemma" && body["tools"].is_array() {
            (400, chat_refusal("gemma does not support tools"))
        } else {
            (200, chat_reply("Words."))
        }
    });
    said_turn(&mut w, &bot, "n1", "hi");
    assert_eq!(lacks(&mut w), json!(["tools"]));
    w.ok("set_model", json!({"bot": bot, "model": "other"}));
    said_turn(&mut w, &bot, "n2", "hi");
    assert_eq!(lacks(&mut w), Value::Null);
    // The engine asks gemma without tools and says nothing new; the mark is the service's.
    w.ok("set_model", json!({"bot": bot, "model": "gemma"}));
    said_turn(&mut w, &bot, "n3", "hi");
    assert_eq!(lacks(&mut w), json!(["tools"]));
}

#[test]
fn a_fallback_model_without_tools_does_not_mark_the_bot() {
    let dirs = home("ai-fallback-marks");
    let (_service, mut w, bot, _calls) = on_model(&dirs, |body| {
        if body["model"] == "gemma" {
            (
                429,
                chat_refusal("insufficient_quota: you exceeded your current quota"),
            )
        } else if body["tools"].is_array() {
            (400, chat_refusal("spare does not support tools"))
        } else {
            (200, chat_reply("Words."))
        }
    });
    w.ok("set_bot", json!({"bot": bot, "fallbackModel": "spare"}));
    let (end, history) = said_turn(&mut w, &bot, "n1", "hi");
    assert_eq!(end, "done", "{history:?}");
    assert!(
        json!(history).to_string().contains("spare takes no tools"),
        "{history:?}"
    );
    assert_eq!(lacks(&mut w), Value::Null);
}

#[test]
fn a_bot_on_a_default_model_shows_only_what_that_model_lacks() {
    let dirs = home("ai-default-marks");
    build_engine();
    let (url, _calls) = claude_stand_in(|call| {
        if call.body["model"] == "gemma" && call.body["tools"].is_array() {
            (400, chat_refusal("gemma does not support tools"))
        } else {
            (200, chat_reply("Words."))
        }
    });
    let url = url.replace("/anthropic/v1", "/v1");
    let _service = Service::start_with(&dirs, |c| {
        c.env_remove("APPD_ENGINE")
            .env_remove("BATE_MODEL_API_KEY")
            .env_remove("BATE_MODEL")
            .env("APPD_LAN_PORT", "0");
    });
    let mut w = Window::connect(&dirs);
    let bot = w.create_bot();
    let profile = |model: &str| json!({"providerId": "p1", "name": "Server", "url": url, "defaultModel": model});
    w.ok("set_provider_profile", profile("gemma"));
    w.ok("set_bot_provider", json!({"bot": bot, "providerId": "p1"}));
    said_turn(&mut w, &bot, "n1", "hi");
    assert_eq!(lacks(&mut w), json!(["tools"]));
    // The default is another model now: what the one before lacked is not the bot's.
    w.ok("set_provider_profile", profile("plain"));
    assert_eq!(lacks(&mut w), Value::Null);
    w.ok("set_provider_profile", profile("gemma"));
    assert_eq!(lacks(&mut w), json!(["tools"]));
}

#[test]
fn claude_code_is_found_where_anthropics_installer_puts_it() {
    let home = home("ai-claude-local");
    // The installer puts `claude` in `~/.local/bin` and leaves the shell's own files alone.
    shell_with_path(&home, "/usr/bin:/bin");
    let _service = Service::start_with(&home, |c| {
        c.env("APPD_ENGINE", home.join("fake-engine"))
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", &*home);
    });
    let mut w = Window::connect(&home);
    assert_eq!(w.ok("claude_code", json!({}))["claude"], Value::Null);
    let claude = claude_program(&home.join(".local/bin"), "2.1.330", "0");
    let found = w.ok("claude_code", json!({}));
    assert_eq!(found["claude"], json!(claude), "{found}");
    // Their Terminal does not find it by its name.
    assert_eq!(found["typed"], "~/.local/bin/claude", "{found}");
}

#[test]
fn claude_on_the_shells_own_path_is_typed_by_its_name() {
    let home = home("ai-claude-on-path");
    let local = home.join(".local/bin");
    claude_program(&local, "2.1.330", "0");
    shell_with_path(&home, &format!("{}:/usr/bin:/bin", local.display()));
    let _service = Service::start_with(&home, |c| {
        c.env("APPD_ENGINE", home.join("fake-engine"))
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", &*home);
    });
    let mut w = Window::connect(&home);
    let found = w.ok("claude_code", json!({}));
    assert_eq!(found["typed"], "claude", "{found}");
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
