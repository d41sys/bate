//! The installed agents Bate can run as a bot's engine, what each of them can be held to, and
//! which extra arguments a person may give one. The service checks this before it starts an
//! engine, `agentcore cli` before it starts the CLI, and the window says it.

/// A coding CLI that the engine drives directly (`agentcore cli <kind>`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cli {
    Claude,
    Codex,
    Pi,
    Omp,
    OpenCode,
}

/// An installed agent: one that speaks the Agent Client Protocol, or a CLI driven directly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Agent {
    Acp,
    Cli(Cli),
}

/// Whether a Plan turn, and a run that only reads, keeps the agent's own tools from changing
/// anything.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plan {
    /// The agent's own read-only mode or tool list.
    Enforced,
    /// The agent is only asked to.
    Instructed,
    /// It cannot be done, so a Plan turn is not started.
    Refused,
}

/// How an earlier conversation is taken up again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resume {
    /// By the session id the CLI named, which the service keeps.
    VendorId,
    /// By a session file in the bot's folder.
    SessionFile,
    /// By `session/load`, if the agent has it.
    Load,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capabilities {
    /// Runs inside the bot's folder limit (Seatbelt) and network limit when the bot does not
    /// have the whole disk. Without it the agent runs only with the whole disk, unconfined:
    /// it is trusted, and a folder that must be protected from a bot cannot be from it.
    pub confinement: bool,
    pub plan: Plan,
    /// Is given the `bate` tool server.
    pub bridge: bool,
    /// Shows the text of its file changes.
    pub diff: bool,
    /// Its file changes can be put back with Undo.
    pub undo: bool,
    pub resume: Resume,
}

impl Cli {
    pub fn parse(kind: &str) -> Option<Cli> {
        match kind.to_ascii_lowercase().as_str() {
            "claude" | "claude-code" => Some(Cli::Claude),
            "codex" => Some(Cli::Codex),
            "pi" => Some(Cli::Pi),
            "omp" | "oh-my-pi" => Some(Cli::Omp),
            "opencode" => Some(Cli::OpenCode),
            _ => None,
        }
    }

    pub const fn default_bin(self) -> &'static str {
        match self {
            Cli::Claude => "claude",
            Cli::Codex => "codex",
            Cli::Pi => "pi",
            Cli::Omp => "omp",
            Cli::OpenCode => "opencode",
        }
    }

    /// The flags a person may add that take a value, and those that take none. Every other
    /// argument is refused: a flag not known to leave the adapter's limits alone may loosen them.
    const fn flags(self) -> (&'static [&'static str], &'static [&'static str]) {
        match self {
            Cli::Claude => (
                &[
                    "--model",
                    "--fallback-model",
                    "--effort",
                    "--max-turns",
                    "--max-budget-usd",
                    "--disallowedTools",
                    "--disallowed-tools",
                ],
                &["--verbose"],
            ),
            Cli::Codex => (&["--model", "-m", "--config", "-c"], &[]),
            Cli::Pi => (
                &["--model", "--provider", "--thinking"],
                &["--no-extensions", "--no-skills", "--no-prompt-templates"],
            ),
            Cli::Omp => (
                &["--model", "--provider", "--thinking", "--smol", "--slow"],
                &["--no-extensions", "--no-skills"],
            ),
            Cli::OpenCode => (
                &["--model", "-m", "--variant", "--log-level"],
                &["--print-logs", "--thinking"],
            ),
        }
    }

    /// Refuses the first of `args` that is not on the list of harmless ones.
    pub fn check_args(self, args: &[String]) -> Result<(), String> {
        /// The `codex` settings `-c` may set: none of them says what it may do.
        const SETTINGS: [&str; 3] = [
            "model_reasoning_effort",
            "model_reasoning_summary",
            "model_verbosity",
        ];
        let (valued, bare) = self.flags();
        let mut rest = args.iter();
        while let Some(arg) = rest.next() {
            let (flag, joined) = match arg.split_once('=') {
                Some((flag, value)) if flag.starts_with("--") => (flag, Some(value)),
                _ => (arg.as_str(), None),
            };
            let fits = if bare.contains(&flag) {
                joined.is_none()
            } else if valued.contains(&flag) {
                joined
                    .or_else(|| rest.next().map(String::as_str))
                    .is_some_and(|value| {
                        !value.starts_with('-')
                            && (!matches!(flag, "-c" | "--config")
                                || value
                                    .split_once('=')
                                    .is_some_and(|(key, _)| SETTINGS.contains(&key.trim())))
                    })
            } else {
                false
            };
            if !fits {
                return Err(format!(
                    "`{}` is not an argument Bate lets you add for {}: it could change what the agent may do",
                    arg.chars().take(100).collect::<String>(),
                    self.default_bin()
                ));
            }
        }
        Ok(())
    }
}

/// Splits what follows `cli <kind>` into the program, if one is named, and the extra arguments.
pub fn cli_rest(rest: &[String]) -> (Option<&str>, &[String]) {
    match rest.first().map(String::as_str) {
        None => (None, rest),
        Some("--") => (None, &rest[1..]),
        Some(first) if first.starts_with('-') => (None, rest),
        Some(program) => {
            let tail = &rest[1..];
            let tail = match tail.first().map(String::as_str) {
                Some("--") => &tail[1..],
                _ => tail,
            };
            (Some(program), tail)
        }
    }
}

impl Agent {
    /// The agent that the command of `set_agent` names. `None`: `cli` with no known kind.
    pub fn of(command: &[String]) -> Option<Agent> {
        match command.first().map(String::as_str) {
            Some("cli") => command.get(1).and_then(|k| Cli::parse(k)).map(Agent::Cli),
            _ => Some(Agent::Acp),
        }
    }

    pub const fn capabilities(self) -> Capabilities {
        let direct = Capabilities {
            confinement: true,
            plan: Plan::Enforced,
            bridge: false,
            diff: false,
            undo: false,
            resume: Resume::VendorId,
        };
        match self {
            Agent::Acp => Capabilities {
                confinement: false,
                plan: Plan::Instructed,
                bridge: true,
                diff: true,
                resume: Resume::Load,
                ..direct
            },
            Agent::Cli(Cli::Claude) => Capabilities {
                bridge: true,
                ..direct
            },
            Agent::Cli(Cli::Codex) => Capabilities {
                bridge: true,
                ..direct
            },
            Agent::Cli(Cli::Pi | Cli::Omp) => Capabilities {
                resume: Resume::SessionFile,
                ..direct
            },
            Agent::Cli(Cli::OpenCode) => Capabilities {
                plan: Plan::Refused,
                ..direct
            },
        }
    }
}
