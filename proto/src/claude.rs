//! What the service and the engine both ask of the program that connects Claude Code over ACP.

/// Its name.
pub const ADAPTER: &str = "claude-agent-acp";
/// The oldest one whose Claude Agent SDK hands a session's settings and tool servers, and with
/// them the bridge's token and the connectors' secrets, over its input and not on its command
/// line (SDK 0.3.326).
const LEAST_ADAPTER: [u32; 3] = [0, 108, 0];

/// The number at the start of what a program's `--version` says: `0.109.1`,
/// `2.1.211 (Claude Code)`. A pre-release counts as its release's number.
pub fn version(said: &[u8]) -> Option<[u32; 3]> {
    let said = std::str::from_utf8(said).ok()?;
    let number = said.split_whitespace().next()?.split('-').next()?;
    let mut parts = number.split('.');
    let mut next = || parts.next()?.parse().ok();
    Some([next()?, next()?, next()?])
}

/// Whether a `claude-agent-acp` of `version` may be run.
pub fn adapter_is_current(version: [u32; 3]) -> bool {
    version >= LEAST_ADAPTER
}

/// What a command that starts an old adapter is refused with.
pub const OLD_ADAPTER_REFUSED: &str = "That starts an old connection to Claude Code, which shows \
     your secrets to other programs on this Mac: choose Claude Code, which runs claude-agent-acp \
     0.108.0 or newer.";

/// Whether `command` names an adapter known to be too old, as a program, a package or a file of
/// one: `claude-code-acp`, the packages `claude-agent-acp` had before its present name, or a
/// version before the first that may run. What else a command starts cannot be told from it.
pub fn starts_old_adapter(command: &[String]) -> bool {
    (command.iter())
        .flat_map(|part| part.split_whitespace())
        .map(|word| word.trim_matches(['"', '\'', ';']))
        .any(|word| {
            // `name@1.2.3`; the `@` of a scope is not one of a version.
            let (name, at) = match word.rfind('@') {
                Some(i) if i > 0 && !word[i..].contains('/') => (&word[..i], Some(&word[i + 1..])),
                _ => (word, None),
            };
            let base = name.rsplit('/').next().unwrap_or(name);
            let old_version = at
                .and_then(|v| version(v.as_bytes()))
                .is_some_and(|v| !adapter_is_current(v));
            name.contains("@zed-industries/claude-code-acp")
                || name.contains("@zed-industries/claude-agent-acp")
                || base == "claude-code-acp"
                || (base == ADAPTER && old_version)
        })
}

#[cfg(test)]
mod tests {
    use super::starts_old_adapter;

    fn starts(command: &[&str]) -> bool {
        starts_old_adapter(&command.iter().map(|w| (*w).to_owned()).collect::<Vec<_>>())
    }

    #[test]
    fn an_old_adapter_is_recognised_only_where_it_is_the_command_that_is_run() {
        for command in [
            &["claude-code-acp"][..],
            &["/opt/bin/claude-code-acp", "--verbose"],
            &["npx", "@zed-industries/claude-code-acp"],
            &["npx", "-y", "@zed-industries/claude-agent-acp@0.23.1"],
            &["bunx", "@zed-industries/claude-code-acp"],
            &["pnpm", "dlx", "@zed-industries/claude-code-acp"],
            &[
                "env",
                "CLAUDE_CONFIG_DIR=/x",
                "npx",
                "@agentclientprotocol/claude-agent-acp@0.107.0",
            ],
            &["ssh", "build-box", "npx", "@zed-industries/claude-code-acp"],
            &["ssh", "-i", "/k", "-p", "22", "build-box", "claude-code-acp"],
            &["docker", "run", "-i", "my-image", "claude-code-acp"],
            &["docker", "run", "--rm", "-e", "A=1", "-v", "/a:/b", "img", "claude-code-acp"],
            &["/usr/local/bin/docker", "exec", "-i", "box", "claude-code-acp"],
        ] {
            assert!(starts(command), "{command:?}");
        }
        for command in [
            &["claude-agent-acp"][..],
            &["npx", "@agentclientprotocol/claude-agent-acp@0.109.1"],
            &["opencode", "acp", "--cwd", "/Users/a/dev/claude-code-acp"],
            &["/Users/a/dev/claude-code-acp/agent"],
            &["node", "/x/node_modules/@zed-industries/claude-code-acp/dist/index.js"],
            &["npx", "--cache", "claude-code-acp", "opencode"],
            &["env", "NAME=claude-code-acp", "opencode"],
            &["ssh", "claude-code-acp", "opencode"],
            &["docker", "run", "claude-code-acp"],
            &["docker", "run", "-v", "claude-code-acp", "img", "agent"],
            &["docker", "pull", "claude-code-acp"],
            &["/bin/sh", "-c", "exec claude-code-acp"],
        ] {
            assert!(!starts(command), "{command:?}");
        }
    }
}
