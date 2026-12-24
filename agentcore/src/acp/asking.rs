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

/// `OPENCODE_CONFIG_CONTENT` for this run: asked about are edits, shell commands, the web and
/// folders outside the one it works in. It is worked out from `opencode`'s own account of its
/// settings, so that what the person refuses stays refused.
pub(super) fn opencode_settings(
    program: &Path,
    args: &[String],
    work: &Path,
) -> io::Result<String> {
    let settings = read_settings(program, args, work)?;
    let mut held = json!({"permission": held_rules(&settings["permission"], None)?});
    // What an agent of the person's own allows is decided after the rules for all of them.
    for (name, agent) in settings["agent"].as_object().into_iter().flatten() {
        let rules = &agent["permission"];
        if !rules.is_null() {
            let rules = held_rules(rules, Some(name))?;
            if !rules.is_empty() {
                held["agent"][name]["permission"] = Value::Object(rules);
            }
        }
    }
    Ok(held.to_string())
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
