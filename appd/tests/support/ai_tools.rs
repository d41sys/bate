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
