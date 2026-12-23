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

/// The name `claude-agent-acp` was listed under before, as the one word of a command.
pub const PREDECESSOR: &str = "claude-code-acp";

/// What a command that starts an old adapter is refused with.
pub const OLD_ADAPTER_REFUSED: &str = "This command starts an old connection to Claude Code, which \
     shows your secrets to other programs on the computer it runs on. In the bot's Settings, under \
     Engine, choose Claude Code, which runs claude-agent-acp 0.108.0 or newer.";

/// Whether `command` surely starts an adapter known to be too old: `claude-code-acp`, the
/// packages `claude-agent-acp` had before its present name, or a version of it before the first
/// that may run. Only what is run is read, behind `npx`, `env`, `ssh`, `docker` and the like:
/// never a folder, an option's value or a word inside a longer argument.
pub fn starts_old_adapter(command: &[String]) -> bool {
    let words: Vec<&str> = command.iter().map(String::as_str).collect();
    run(&words).is_some_and(|word| {
        let (name, at) = versioned(word);
        let base = base(name);
        let old_version = at
            .and_then(|v| version(v.as_bytes()))
            .is_some_and(|v| !adapter_is_current(v));
        name == "@zed-industries/claude-code-acp"
            || name == "@zed-industries/claude-agent-acp"
            // A package of another scope is someone else's.
            || (base == PREDECESSOR && !name.starts_with('@'))
            || (base == ADAPTER && old_version)
    })
}

/// The name of the program or package that `command` runs, read as `starts_old_adapter` reads it.
pub fn run_name<'a>(command: &[&'a str]) -> Option<&'a str> {
    run(command).map(|word| base(versioned(word).0))
}

/// `name@1.2.3` in its two parts; the `@` of a scope is not one of a version.
fn versioned(word: &str) -> (&str, Option<&str>) {
    match word.rfind('@') {
        Some(i) if i > 0 && !word[i..].contains('/') => (&word[..i], Some(&word[i + 1..])),
        _ => (word, None),
    }
}

fn base(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// What is left of `words` after the options before the first that is none; an option in `valued`
/// takes the next word with it.
fn operands<'a, 'w>(mut words: &'a [&'w str], valued: &[&str]) -> &'a [&'w str] {
    while let Some((word, rest)) = words.split_first() {
        if *word == "--" {
            return rest;
        }
        if !word.starts_with('-') {
            break;
        }
        words = match rest.split_first() {
            Some((_, after)) if valued.contains(word) => after,
            _ => rest,
        };
    }
    words
}

/// The program or package that `words` runs, through the programs that only run another.
fn run<'w>(words: &[&'w str]) -> Option<&'w str> {
    let (&program, rest) = words.split_first()?;
    let npm = [
        "-p",
        "--package",
        "--registry",
        "--cache",
        "--userconfig",
        "--prefix",
    ];
    let next = match (base(program), rest.first().copied()) {
        ("env", _) => {
            let mut after = operands(rest, &["-u", "--unset", "-C", "--chdir", "-P"]);
            while after.first().is_some_and(|word| word.contains('=')) {
                after = &after[1..];
            }
            after
        }
        ("npx" | "bunx" | "pnpx", _) => operands(rest, &npm),
        ("npm", Some("exec" | "x"))
        | ("pnpm" | "yarn", Some("dlx" | "exec"))
        | ("bun", Some("x")) => operands(&rest[1..], &npm),
        ("nohup", _) => rest,
        ("nice", _) => operands(rest, &["-n"]),
        // The host, then the command.
        ("ssh", _) => operands(
            rest,
            &[
                "-b", "-c", "-D", "-E", "-e", "-F", "-I", "-i", "-J", "-L", "-l", "-m", "-O", "-o",
                "-p", "-Q", "-R", "-S", "-W", "-w", "-B",
            ],
        )
        .get(1..)?,
        // The image or the container, then the command.
        ("docker" | "podman", Some("run" | "exec")) => operands(
            &rest[1..],
            &[
                "-e",
                "--env",
                "--env-file",
                "-v",
                "--volume",
                "--mount",
                "-w",
                "--workdir",
                "--name",
                "--network",
                "-u",
                "--user",
                "-p",
                "--publish",
                "-h",
                "--hostname",
                "--platform",
                "-m",
                "--memory",
                "--cpus",
                "-l",
                "--label",
                "--entrypoint",
            ],
        )
        .get(1..)?,
        _ => return Some(program),
    };
    run(next)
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
            &[
                "ssh",
                "-i",
                "/k",
                "-p",
                "22",
                "build-box",
                "claude-code-acp",
            ],
            &["docker", "run", "-i", "my-image", "claude-code-acp"],
            &[
                "docker",
                "run",
                "--rm",
                "-e",
                "A=1",
                "-v",
                "/a:/b",
                "img",
                "claude-code-acp",
            ],
            &[
                "/usr/local/bin/docker",
                "exec",
                "-i",
                "box",
                "claude-code-acp",
            ],
        ] {
            assert!(starts(command), "{command:?}");
        }
        for command in [
            &["claude-agent-acp"][..],
            &["npx", "@agentclientprotocol/claude-agent-acp@0.109.1"],
            &["opencode", "acp", "--cwd", "/Users/a/dev/claude-code-acp"],
            &["/Users/a/dev/claude-code-acp/agent"],
            &[
                "node",
                "/x/node_modules/@zed-industries/claude-code-acp/dist/index.js",
            ],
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
