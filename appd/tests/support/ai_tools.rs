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
    ];
    // These an agent needs and the engine does not: it reads the notes and the Surfaces as
    // its own files and prompt. `vault` is offered by the engine only to a bot given the
    // notes vault.
    let bridge_only = [
        "memory_list",
        "memory_read",
        "memory_write",
        "list_surfaces",
        "read_surface",
        "list_peers",
        "vault",
        "approve",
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
    assert!(drafted.to_string().contains("not yet created"), "{drafted}");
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
}
