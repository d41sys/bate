//! How an agent whose own settings decide what it asks about is started so that it asks. Nothing
//! of the person's own files changes, and nothing they refuse is allowed.

use crate::tools::kill_group;
use proto::safety::apply_child_env;
use serde_json::{Map, Value, json};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

/// How long `opencode` has to say what its settings are.
const SETTINGS_WAIT: Duration = Duration::from_secs(60);

/// Above this, `opencode`'s settings are not read.
const SETTINGS_MAX: u64 = 4 * 1024 * 1024;

/// What `omp` is told over the person's own settings. `task` starts agents that ask nobody.
const OMP_SETTINGS: &str = "tools:\n  approvalMode: always-ask\n  approval:\n    task: deny\n";

/// Holds `omp acp` to asking: whatever the command says about approvals is left out.
pub(super) fn omp_args(args: &[String], dir: &Path) -> io::Result<Vec<String>> {
    let mut kept = Vec::with_capacity(args.len() + 3);
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--auto-approve" | "--yolo" => {}
            "--approval-mode" => {
                rest.next();
            }
            a if a.starts_with("--approval-mode=") => {}
            _ => kept.push(arg.clone()),
        }
    }
    let settings = dir.join("omp-asking.yml");
    match fs::remove_file(&settings) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    create_private(&settings)?.write_all(OMP_SETTINGS.as_bytes())?;
    let settings = settings.to_string_lossy();
    kept.extend(["--config", &settings, "--approval-mode=always-ask"].map(str::to_owned));
    Ok(kept)
}

fn create_private(path: &Path) -> io::Result<fs::File> {
    OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)
}

/// `opencode`'s own tools that only read or keep its own notes: an `allow` of these stays.
const OWN: [&str; 12] = [
    "read",
    "glob",
    "grep",
    "list",
    "lsp",
    "todowrite",
    "todoread",
    "skill",
    "question",
    "plan_enter",
    "plan_exit",
    "doom_loop",
];

/// The server of Bate's own tools: the service asks about those itself.
const BRIDGE: &str = "bate";

/// `OPENCODE_CONFIG_CONTENT` for this run: asked about are edits, shell commands, the web,
/// folders outside the one it works in, the tools of MCP servers (the person's and those Bate
/// hands it, `connectors`) and whatever else their settings allow. It is worked out from `opencode`'s own account of its
/// settings, so that what the person refuses stays refused.
pub(super) fn opencode_settings(
    program: &Path,
    args: &[String],
    work: &Path,
    connectors: &[String],
) -> io::Result<String> {
    let settings = read_settings(program, args, work)?;
    let common = &settings["permission"];
    let mut rules = held_rules(common, None)?;
    let own = (settings["mcp"].as_object().into_iter().flatten())
        .filter(|(_, server)| server["enabled"] != false)
        .map(|(name, _)| name);
    hold_servers(&mut rules, common, own.chain(connectors))?;
    spare_bridge(&mut rules, common, common);
    let mut held = json!({});
    // An empty object laid over a single word would replace it.
    if !rules.is_empty() {
        held["permission"] = Value::Object(rules);
    }
    // What an agent of the person's own allows is decided after the rules for all of them.
    for (name, agent) in settings["agent"].as_object().into_iter().flatten() {
        let rules = &agent["permission"];
        if !rules.is_null() {
            let mut held_own = held_rules(rules, Some(name))?;
            spare_bridge(&mut held_own, rules, common);
            let rules = held_own;
            if !rules.is_empty() {
                held["agent"][name]["permission"] = Value::Object(rules);
            }
        }
    }
    Ok(held.to_string())
}

/// How `opencode` writes a server's name in the names of its tools.
fn tool_prefix(server: &str) -> String {
    let plain = |c: char| match c.is_ascii_alphanumeric() || c == '-' {
        true => c,
        false => '_',
    };
    server.chars().map(plain).chain(['_']).collect()
}

fn refuses(rule: &Value) -> bool {
    rule == "deny"
        || (rule.as_object()).is_some_and(|patterns| patterns.values().any(|a| a == "deny"))
}

/// Whether the rule named `key` speaks of some tool that begins with `prefix`, and whether of
/// all of them.
fn speaks_of(key: &str, prefix: &str) -> (bool, bool) {
    let plain = key.find(['*', '?']).map_or(key, |at| &key[..at]);
    let open = plain.len() < key.len();
    let some = plain.starts_with(prefix) || (open && prefix.starts_with(plain));
    let all = key.strip_suffix('*') == Some(plain) && prefix.starts_with(plain);
    (some, all)
}

/// Adds `<server>_*: ask` for every server. `opencode` takes the last rule that matches, and a
/// rule the person does not have yet lands after all of theirs, so none is added where it would
/// lift a refusal.
fn hold_servers<'a>(
    out: &mut Map<String, Value>,
    rules: &Value,
    servers: impl Iterator<Item = &'a String>,
) -> io::Result<()> {
    if rules == "deny" {
        return Ok(());
    }
    'server: for server in servers.filter(|s| *s != BRIDGE) {
        let prefix = tool_prefix(server);
        let all = format!("{prefix}*");
        if !rules[&all].is_null() {
            continue;
        }
        let mut refused = None;
        for (key, rule) in rules.as_object().into_iter().flatten() {
            let (some, every) = speaks_of(key, &prefix);
            if !some || !refuses(rule) {
                continue;
            }
            if every && rule == "deny" {
                // All of it is refused as it is.
                continue 'server;
            }
            refused = Some(key);
        }
        if let Some(key) = refused {
            return Err(io::Error::other(format!(
                "OpenCode's `permission.{key}` refuses some tools of the MCP server `{server}`, \
                 which Bate cannot make ask without lifting that refusal: add `\"{all}\": \
                 \"ask\"` to `permission`, before it"
            )));
        }
        out.insert(all, json!("ask"));
    }
    Ok(())
}

/// A rule for all tools would have Bate's own asked about twice: by `opencode` and by the
/// service. `rules` are those the rule for all is in.
fn spare_bridge(out: &mut Map<String, Value>, rules: &Value, common: &Value) {
    let asks = rules == "allow" || rules == "ask" || rules["*"] == "allow" || rules["*"] == "ask";
    let prefix = tool_prefix(BRIDGE);
    let refused = [rules, common].iter().any(|rules| {
        (rules.as_object().into_iter().flatten())
            .any(|(key, rule)| speaks_of(key, &prefix).0 && refuses(rule))
    });
    if asks && !refused {
        out.insert(format!("{prefix}*"), json!("allow"));
    }
}

/// The rules that, merged over `rules`, turn every `allow` of an action that changes something
/// or goes out into `ask`. `agent`: whose they are; `None` for the rules all agents begin with,
/// which also get a rule where they have none.
fn held_rules(rules: &Value, agent: Option<&str>) -> io::Result<Map<String, Value>> {
    const HELD: [&str; 5] = [
        "edit",
        "bash",
        "webfetch",
        "websearch",
        "external_directory",
    ];
    let mut out = Map::new();
    // An object laid over a single word replaces it: nothing is added to a refusal of all.
    if let Some(all) = rules.as_str() {
        if all != "deny" {
            out.insert("*".into(), json!("ask"));
            out.insert("task".into(), json!("deny"));
        }
        return Ok(out);
    }
    // `opencode acp` passes on no question of an agent started by the `task` tool, which would
    // wait for ever. An agent's own rule for it, or for everything, would undo the common one.
    if agent.is_none() || !rules["task"].is_null() || !rules["*"].is_null() {
        out.insert("task".into(), json!("deny"));
    }
    let everything = &rules["*"];
    if everything == "allow" {
        out.insert("*".into(), json!("ask"));
    }
    // What else they allow, by name or by pattern, asks as well.
    for (key, rule) in rules.as_object().into_iter().flatten() {
        let key = key.as_str();
        if key == "*" || key == "task" || HELD.contains(&key) || OWN.contains(&key) {
            continue;
        }
        match rule {
            Value::String(one) if one == "allow" => {
                out.insert(key.into(), json!("ask"));
            }
            Value::Object(patterns) => {
                let held: Map<String, Value> = (patterns.iter())
                    .filter(|(_, action)| *action == "allow")
                    .map(|(pattern, _)| (pattern.clone(), json!("ask")))
                    .collect();
                if !held.is_empty() {
                    out.insert(key.into(), Value::Object(held));
                }
            }
            _ => {}
        }
    }
    for key in HELD {
        match &rules[key] {
            Value::String(one) => {
                if one != "deny" {
                    out.insert(key.into(), json!("ask"));
                }
            }
            Value::Object(patterns) => {
                let mut held: Map<String, Value> = (patterns.iter())
                    .filter(|(_, action)| *action == "allow")
                    .map(|(pattern, _)| (pattern.clone(), json!("ask")))
                    .collect();
                // What no pattern names is allowed unless a rule for all of it says otherwise,
                // and such a rule added now would come after the person's refusals.
                if agent.is_none() && !patterns.contains_key("*") && everything != "deny" {
                    if patterns.values().any(|action| action == "deny") {
                        return Err(io::Error::other(format!(
                            "OpenCode's `permission.{key}` refuses some patterns and has no `\"*\"` \
                             rule, so Bate cannot make it ask without lifting those refusals: add \
                             `\"*\": \"ask\"` as its first line"
                        )));
                    }
                    held.insert("*".into(), json!("ask"));
                }
                if !held.is_empty() {
                    out.insert(key.into(), Value::Object(held));
                }
            }
            _ => {
                if agent.is_none() && everything != "deny" {
                    out.insert(key.into(), json!("ask"));
                }
            }
        }
    }
    Ok(out)
}

/// What `opencode debug config` prints, run as the agent will be. It goes through a file: the
/// program cuts what it writes to a pipe. The settings hold keys, so the file is the person's
/// alone and gone as soon as it is read.
fn read_settings(program: &Path, args: &[String], work: &Path) -> io::Result<Value> {
    let unread = |why: String| {
        io::Error::other(format!(
            "OpenCode's settings could not be read, so it cannot be made to ask: {why}"
        ))
    };
    let name = crate::session::new_id().map_err(|e| unread(e.to_string()))?;
    let path = std::env::temp_dir().join(format!("bate-opencode-{name}.json"));
    let file = create_private(&path)?;
    let mut command = Command::new(program);
    apply_child_env(&mut command, &proto::safety::PROXY_ENV);
    let args = args.iter().take_while(|a| *a != "acp");
    let ran = (command.args(args).args(["debug", "config"]))
        .current_dir(work)
        .stdin(Stdio::null())
        .stdout(file)
        .stderr(Stdio::inherit())
        .process_group(0)
        .spawn()
        .and_then(|mut child| {
            let group = child.id() as i32;
            let (tx, rx) = mpsc::channel();
            thread::spawn(move || tx.send(child.wait()));
            let status = rx.recv_timeout(SETTINGS_WAIT).map_err(|_| {
                kill_group(group);
                io::Error::other("it did not answer in time")
            })??;
            if !status.success() {
                return Err(io::Error::other(format!("it ended with {status}")));
            }
            if fs::metadata(&path)?.len() > SETTINGS_MAX {
                return Err(io::Error::other("they are too large"));
            }
            fs::read(&path)
        });
    let _ = fs::remove_file(&path);
    let text = ran.map_err(|e| unread(e.to_string()))?;
    // The parser's message would quote the settings.
    serde_json::from_slice(&text).map_err(|_| unread("its answer was not JSON".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opencode_is_made_to_ask_without_lifting_a_refusal() {
        let rules = |given: Value| held_rules(&given, None).map(Value::Object);
        // With no settings of the person's own, all of them ask.
        assert_eq!(
            rules(Value::Null).unwrap(),
            json!({"edit": "ask", "bash": "ask", "webfetch": "ask", "websearch": "ask",
                "external_directory": "ask", "task": "deny"})
        );
        // What is refused is left alone; what is allowed asks, pattern by pattern.
        let held = rules(json!({
            "edit": "deny",
            "bash": {"*": "allow", "rm *": "deny", "git *": "allow"},
            "webfetch": "allow",
        }))
        .unwrap();
        assert!(held.get("edit").is_none(), "{held}");
        assert_eq!(held["bash"], json!({"*": "ask", "git *": "ask"}));
        assert_eq!(held["webfetch"], "ask");
        // A refusal of everything is not undone by a rule for one kind.
        assert_eq!(
            rules(json!({"*": "deny"})).unwrap(),
            json!({"task": "deny"})
        );
        assert_eq!(rules(json!("deny")).unwrap(), json!({}));
        // A rule added after these refusals would lift them.
        assert!(rules(json!({"bash": {"rm *": "deny"}})).is_err());
        // An agent's own rules only ever become stricter, and gain none.
        assert_eq!(
            Value::Object(
                held_rules(&json!({"edit": "allow", "bash": "deny"}), Some("build")).unwrap()
            ),
            json!({"edit": "ask"})
        );
    }

    #[test]
    fn opencode_is_made_to_ask_before_a_servers_tool_without_lifting_a_refusal() {
        let held = |given: Value| {
            let servers = ["my srv".to_owned(), "bate".to_owned()];
            let mut out = held_rules(&given, None).unwrap();
            hold_servers(&mut out, &given, servers.iter())?;
            spare_bridge(&mut out, &given, &given);
            Ok::<_, io::Error>(Value::Object(out))
        };
        let rules = held(json!({"*": "allow", "other_*": "allow", "read": "allow"})).unwrap();
        assert_eq!(rules["my_srv_*"], "ask");
        assert_eq!(rules["other_*"], "ask");
        assert_eq!(rules["bate_*"], "allow");
        assert!(rules.get("read").is_none(), "{rules}");
        // Their own rule for the server stays where it is, and asks if it allowed.
        let rules = held(json!({"my_srv_*": "allow", "my_srv_drop": "deny"})).unwrap();
        assert_eq!(rules["my_srv_*"], "ask");
        // All of it refused: nothing is added. Some of it: no rule can go after the refusal.
        for all in [json!({"my_srv_*": "deny"}), json!({"my*": "deny"})] {
            let rules = held(all).unwrap();
            assert_ne!(rules["my_srv_*"], "ask", "{rules}");
        }
        for some in [json!({"my_srv_drop": "deny"}), json!({"*_drop": "deny"})] {
            assert!(held(some.clone()).is_err(), "{some}");
        }
        // A refusal of Bate's own tools is left alone.
        let rules = held(json!({"*": "allow", "bate_*": "deny"})).unwrap();
        assert!(rules.get("bate_*").is_none(), "{rules}");
    }

    #[test]
    fn omp_is_told_to_ask_whatever_the_command_says() {
        let dir = std::env::temp_dir().join(format!("bate-omp-asking-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let given = ["acp", "--yolo", "--approval-mode", "write", "--model", "m"];
        let args = omp_args(&given.map(str::to_owned), &dir).unwrap();
        assert_eq!(args[..3], ["acp", "--model", "m"]);
        assert_eq!(args.last().unwrap(), "--approval-mode=always-ask");
        let settings = fs::read_to_string(dir.join("omp-asking.yml")).unwrap();
        assert!(settings.contains("task: deny"), "{settings}");
        fs::remove_dir_all(&dir).unwrap();
    }
}
