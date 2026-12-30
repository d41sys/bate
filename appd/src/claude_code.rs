//! What is on this Mac of Claude Code, the person's own program: found, asked its version and
//! whether it is signed in by its documented commands, and nothing else. Bate starts no session,
//! begins no sign-in and reads no credential.

use crate::{login_path, project_server, sys};
use proto::{claude, safety};
use serde_json::{Value, json};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// The oldest Claude Code that takes both the tool servers (2.1.326) and the settings (2.1.327) of
/// a session over its input, not on its command line: `minimumClaudeCodeVersion` of
/// claude-agent-acp.
const LEAST: [u32; 3] = [2, 1, 327];
/// How long one of the two commands may take.
const WAIT: Duration = Duration::from_secs(10);
/// The most output read from them.
const MOST: u64 = 16 * 1024;

/// `{claude, typed, version, tooOld, signedIn}` for the `claude` on `path`. `signedIn` is `null` where
/// it cannot be told: no `claude`, one too old to be asked, or a sign-in that Bate's own way of
/// starting it would not find.
pub fn found(path: &OsStr) -> Value {
    let own = project_server::on_path_in(path, "claude");
    let version = own
        .as_deref()
        .and_then(|at| ask(at, path, &["--version"]))
        .and_then(|(_, out)| claude::version(&out));
    let too_old = version.is_some_and(|v| v < LEAST);
    // An older program might take the words for a prompt: it is not asked.
    let signed_in = own
        .as_deref()
        .filter(|_| version.is_some() && !too_old)
        .and_then(|at| signed_in(at, path));
    json!({
        "claude": own,
        "typed": login_path::typed_claude(own.as_deref()),
        "version": version.map(|[a, b, c]| format!("{a}.{b}.{c}")),
        "tooOld": too_old,
        "signedIn": signed_in,
    })
}

/// The connection to Claude Code that would run: the first `claude-agent-acp` on `path` that is
/// new enough. With none, the version of the first one found, which is too old (empty when it
/// does not say).
pub fn adapter(path: &OsStr) -> Result<PathBuf, Option<String>> {
    let mut old = None;
    for dir in std::env::split_paths(path).filter(|dir| !dir.as_os_str().is_empty()) {
        let Some(at) = project_server::on_path_in(dir.as_os_str(), claude::ADAPTER) else {
            continue;
        };
        let version = ask(&at, path, &["--version"]).and_then(|(_, out)| claude::version(&out));
        if version.is_some_and(claude::adapter_is_current) {
            return Ok(at);
        }
        old.get_or_insert(version.map_or_else(String::new, |[a, b, c]| format!("{a}.{b}.{c}")));
    }
    Err(old)
}

/// Runs `claude` with an environment like the one Bate's agents get, outside any project.
fn ask(claude: &Path, path: &OsStr, args: &[&str]) -> Option<(Option<i32>, Vec<u8>)> {
    let mut command = Command::new(claude);
    safety::apply_child_env(&mut command, &safety::PROXY_ENV);
    command
        .args(args)
        .env("PATH", path)
        .current_dir(std::env::temp_dir());
    let (status, out) = sys::said(&mut command, WAIT, MOST).ok()?;
    Some((status.code(), out))
}

/// `claude auth status` ends with 0 when signed in and 1 when not. Of what it prints only the
/// way of signing in is looked at: a key helper or another provider comes from the person's own
/// settings, which Bate does not load.
fn signed_in(claude: &Path, path: &OsStr) -> Option<bool> {
    let (code, out) = ask(claude, path, &["auth", "status"])?;
    match code? {
        1 => Some(false),
        0 => {
            let said: Value = serde_json::from_slice(&out).unwrap_or_default();
            let elsewhere = matches!(
                said["authMethod"].as_str(),
                Some("api_key_helper" | "third_party")
            );
            (!elsewhere).then_some(true)
        }
        _ => None,
    }
}
