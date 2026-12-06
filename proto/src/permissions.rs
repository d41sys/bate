//! Permissions: what a bot may do without asking. Shapes of `get_permissions`,
//! `set_permission` and `delete_grant`; the rules are in `PROTOCOL.md`.

use serde::{Deserialize, Serialize};

/// The choices of a question about an action. Engines offer the first two; the service adds
/// `ALWAYS` and `CONVERSATION` for the user and turns each into `APPROVE` plus a grant: for
/// good, or for the conversation the question was asked in.
pub const APPROVE: &str = "Approve";
pub const DENY: &str = "Deny";
pub const ALWAYS: &str = "Always";
pub const CONVERSATION: &str = "Conversation";

/// A kind of action. An engine names it in the `question` it asks before acting.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// Read or search files.
    Read,
    /// Create or change files.
    Write,
    /// Run a command.
    Run,
    /// Use a connector's tool.
    Connector,
    /// See and control other apps through the helper app.
    Desktop,
    /// Look at the user's Apple apps: messages, mail, notes, reminders, calendar, contacts.
    AppleRead,
    /// Send from or change them. Asked about every time: see `always_asks`.
    AppleChange,
}

impl Kind {
    pub const ALL: [Kind; 7] = [
        Kind::Read,
        Kind::Write,
        Kind::Run,
        Kind::Connector,
        Kind::Desktop,
        Kind::AppleRead,
        Kind::AppleChange,
    ];

    /// Whether every action of this kind shows the user a card, whatever the level and
    /// whatever was answered before: a send must never go out unseen, so such a kind has no
    /// `Always` and its level can only be `ask` or `never`.
    pub fn always_asks(self) -> bool {
        self == Kind::AppleChange
    }

    /// The level of a bot that was never set up otherwise: reading is free, the rest asks.
    pub fn default_level(self) -> Level {
        match self {
            Kind::Read => Level::Always,
            _ => Level::Ask,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    /// Allowed without asking.
    Always,
    /// The user is asked, unless a grant covers exactly this action.
    Ask,
    /// Only for `Kind::Connector`: a tool its connector marks read-only, and that the user has
    /// confirmed, runs without asking; every other action is asked as at `Ask`.
    ReadOnly,
    /// Refused without asking.
    Never,
}

/// How broadly a [`Grant`] matches actions of the same [`Kind`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GrantScope {
    /// Matches only the exact target string.
    #[default]
    Exact,
    /// Matches a directory path and any descendant path under it (`Kind::Read` / `Kind::Write`).
    Folder,
    /// Matches a command whose parsed argv starts with the granted argv prefix (`Kind::Run`).
    Prefix,
}

impl GrantScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Exact => "exact",
            Self::Folder => "folder",
            Self::Prefix => "prefix",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "exact" => Some(Self::Exact),
            "folder" => Some(Self::Folder),
            "prefix" => Some(Self::Prefix),
            _ => None,
        }
    }

    /// Whether this scope is allowed for `kind`.
    /// `Kind::AppleChange` (`always_asks()`) is never grantable under any scope.
    pub fn valid_for(self, kind: Kind) -> bool {
        if kind.always_asks() {
            return false;
        }
        match self {
            Self::Exact => true,
            Self::Folder => matches!(kind, Kind::Read | Kind::Write),
            Self::Prefix => matches!(kind, Kind::Run),
        }
    }

    /// Whether `target` is well-formed for this scope.
    pub fn valid_target(self, target: &str) -> bool {
        match self {
            Self::Exact => true,
            Self::Folder => normalize_abs_path(target).is_some(),
            Self::Prefix => split_safe_argv(target).is_some(),
        }
    }
}

/// An "Always" answer: this action (or scoped set of actions) of this kind no longer asks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Grant {
    pub kind: Kind,
    /// The command, the file path, or the connector tool, as granted.
    pub target: String,
    #[serde(default)]
    pub scope: GrantScope,
    pub at_ms: u64,
}

impl Grant {
    /// Whether this grant authorizes an action of `kind` on `target`.
    pub fn matches(&self, kind: Kind, target: &str) -> bool {
        if self.kind != kind || !self.scope.valid_for(kind) {
            return false;
        }
        match self.scope {
            GrantScope::Exact => self.target == target,
            GrantScope::Folder => matches_folder(&self.target, target),
            GrantScope::Prefix => matches_command_prefix(&self.target, target),
        }
    }
}

/// Lexically normalizes an absolute POSIX path into its non-empty components.
///
/// Fails closed (`None`) on empty paths, NUL bytes, relative paths (not starting with `/`),
/// or any `..` traversal component.
fn normalize_abs_path(path: &str) -> Option<Vec<&str>> {
    if path.is_empty() || path.contains('\0') || !path.starts_with('/') {
        return None;
    }
    let mut parts = Vec::new();
    for segment in path.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." {
            return None;
        }
        parts.push(segment);
    }
    Some(parts)
}

/// Whether `target_path` is equal to or inside `grant_dir` on path-component boundaries.
///
/// Rejects empty strings, NUL bytes, relative paths, and any `..` component in either input.
pub fn matches_folder(grant_dir: &str, target_path: &str) -> bool {
    let (Some(grant_parts), Some(target_parts)) = (
        normalize_abs_path(grant_dir),
        normalize_abs_path(target_path),
    ) else {
        return false;
    };
    target_parts.starts_with(&grant_parts)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ArgvQuote {
    None,
    Single,
    Double,
}

/// Splits a simple single-command shell line into argv tokens, failing closed (`None`) on any
/// shell chaining, redirection, subshell, command/parameter substitution, control character,
/// trailing escape, or unclosed quote.
pub fn split_safe_argv(s: &str) -> Option<Vec<String>> {
    if s.is_empty() || s.contains(['\0', '\n', '\r']) {
        return None;
    }
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut quote = ArgvQuote::None;
    let mut chars = s.chars().peekable();

    while let Some(c) = chars.next() {
        match quote {
            ArgvQuote::None => {
                if c == ' ' || c == '\t' {
                    if in_token {
                        tokens.push(std::mem::take(&mut current));
                        in_token = false;
                    }
                    continue;
                }
                if c.is_control() {
                    return None;
                }
                match c {
                    '\'' => {
                        quote = ArgvQuote::Single;
                        in_token = true;
                    }
                    '"' => {
                        quote = ArgvQuote::Double;
                        in_token = true;
                    }
                    '\\' => {
                        let next = chars.next()?;
                        if next.is_control() {
                            return None;
                        }
                        current.push(next);
                        in_token = true;
                    }
                    ';' | '&' | '|' | '<' | '>' | '(' | ')' | '`' => return None,
                    '$' => {
                        if matches!(chars.peek(), Some('(' | '{' | '\'' | '"')) {
                            return None;
                        }
                        current.push(c);
                        in_token = true;
                    }
                    _ => {
                        current.push(c);
                        in_token = true;
                    }
                }
            }
            ArgvQuote::Single => {
                if c.is_control() && c != '\t' {
                    return None;
                }
                if c == '\'' {
                    quote = ArgvQuote::None;
                } else {
                    current.push(c);
                }
            }
            ArgvQuote::Double => {
                if c.is_control() && c != '\t' {
                    return None;
                }
                match c {
                    '"' => {
                        quote = ArgvQuote::None;
                    }
                    '\\' => {
                        let next = chars.next()?;
                        if next.is_control() {
                            return None;
                        }
                        if matches!(next, '$' | '`' | '"' | '\\') {
                            current.push(next);
                        } else {
                            current.push('\\');
                            current.push(next);
                        }
                    }
                    '`' => return None,
                    '$' => {
                        if matches!(chars.peek(), Some('(' | '{')) {
                            return None;
                        }
                        current.push(c);
                    }
                    _ => current.push(c),
                }
            }
        }
    }

    if quote != ArgvQuote::None {
        return None;
    }
    if in_token {
        tokens.push(current);
    }
    if tokens.is_empty() {
        return None;
    }
    Some(tokens)
}

/// Whether `command` starts with `grant_prefix` on parsed argv token boundaries, with no unsafe
/// shell operators in either string.
pub fn matches_command_prefix(grant_prefix: &str, command: &str) -> bool {
    let (Some(prefix_tokens), Some(cmd_tokens)) =
        (split_safe_argv(grant_prefix), split_safe_argv(command))
    else {
        return false;
    };
    cmd_tokens.starts_with(&prefix_tokens)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grant_serde_defaults_missing_scope_to_exact_and_round_trips_scoped_variants() {
        let legacy: Grant =
            serde_json::from_str(r#"{"kind":"run","target":"ls","atMs":42}"#).unwrap();
        assert_eq!(
            legacy,
            Grant {
                kind: Kind::Run,
                target: "ls".into(),
                scope: GrantScope::Exact,
                at_ms: 42,
            }
        );

        for scope in [GrantScope::Exact, GrantScope::Folder, GrantScope::Prefix] {
            assert_eq!(GrantScope::parse(scope.as_str()), Some(scope));
            let grant = Grant {
                kind: Kind::Write,
                target: "/work/app".into(),
                scope,
                at_ms: 7,
            };
            let encoded = serde_json::to_string(&grant).unwrap();
            let decoded: Grant = serde_json::from_str(&encoded).unwrap();
            assert_eq!(decoded, grant);
        }
        assert_eq!(GrantScope::parse("wildcard"), None);
    }

    #[test]
    fn grant_scope_valid_for_every_kind() {
        for kind in Kind::ALL {
            let exact = GrantScope::Exact.valid_for(kind);
            let folder = GrantScope::Folder.valid_for(kind);
            let prefix = GrantScope::Prefix.valid_for(kind);
            match kind {
                Kind::Read | Kind::Write => {
                    assert!(exact);
                    assert!(folder);
                    assert!(!prefix);
                }
                Kind::Run => {
                    assert!(exact);
                    assert!(!folder);
                    assert!(prefix);
                }
                Kind::Connector | Kind::Desktop | Kind::AppleRead => {
                    assert!(exact);
                    assert!(!folder);
                    assert!(!prefix);
                }
                Kind::AppleChange => {
                    assert!(!exact);
                    assert!(!folder);
                    assert!(!prefix);
                }
            }
        }
    }

    #[test]
    fn matches_folder_enforces_path_boundaries_and_rejects_traversal() {
        assert!(matches_folder("/work/app", "/work/app"));
        assert!(matches_folder("/work/app/", "/work/app"));
        assert!(matches_folder("/work/app", "/work/app/"));
        assert!(matches_folder("/work/app", "/work/app/src/main.rs"));
        assert!(matches_folder("/work/app", "/work/app/./src//main.rs"));
        assert!(matches_folder("/", "/"));
        assert!(matches_folder("/", "/work/app/src/main.rs"));

        // Sibling prefix spoofing must never match.
        assert!(!matches_folder("/work/app", "/work/app2/main.rs"));
        assert!(!matches_folder("/a/b", "/a/b2"));
        assert!(!matches_folder("/a/b", "/a/b2/file.txt"));
        assert!(!matches_folder("/work/app", "/work"));

        // Any `..` component in target or grant fails closed.
        assert!(!matches_folder("/work/app", "/work/app/../secret"));
        assert!(!matches_folder("/work/app", "/work/app/src/../../secret"));
        assert!(!matches_folder("/work/app/../app", "/work/app/src/main.rs"));
        assert!(!matches_folder("/", "/../etc/passwd"));

        // Relative paths, empty strings, and NUL bytes fail closed.
        assert!(!matches_folder("work/app", "work/app/src/main.rs"));
        assert!(!matches_folder("/work/app", "src/main.rs"));
        assert!(!matches_folder("", "/work/app"));
        assert!(!matches_folder("/work/app", ""));
        assert!(!matches_folder("/work/app\0", "/work/app/a"));
        assert!(!matches_folder("/work/app", "/work/app/\0a"));
    }

    #[test]
    fn matches_command_prefix_enforces_argv_boundaries_and_blocks_shell_injection() {
        // Positive matches.
        assert!(matches_command_prefix("git status", "git status"));
        assert!(matches_command_prefix("git status", "git status -s"));
        assert!(matches_command_prefix("git status", "git status --short"));
        assert!(matches_command_prefix("cargo test", "cargo test --lib"));
        assert!(matches_command_prefix(
            "git log",
            "git log --grep='a; b' --format=\"hello world\""
        ));
        assert!(matches_command_prefix(
            "git status",
            "git status '$(literal)'"
        ));
        assert!(matches_command_prefix("git status", "git\tstatus   -sb"));

        // Token-prefix spoofing and non-matching prefixes.
        assert!(!matches_command_prefix("git status", "git status2"));
        assert!(!matches_command_prefix("cargo test", "cargo testing"));
        assert!(!matches_command_prefix("git status", "git"));
        assert!(!matches_command_prefix("git status", "FOO=1 git status"));

        // Shell chaining, pipes, redirections, subshells, substitutions, control chars, quotes.
        for injected in [
            "git status; rm -rf /",
            "git status && whoami",
            "git status || whoami",
            "git status | cat",
            "git status > /tmp/out",
            "git status < /etc/passwd",
            "git status <(id)",
            "git status >(cat)",
            "git status (id)",
            "git status $(id)",
            "git status `id`",
            "git status \"$(id)\"",
            "git status \"`id`\"",
            "git status \"${x:=$(id)}\"",
            "git status $'\\nid'",
            "git status\nid",
            "git status\rid",
            "git status\0id",
            "git status 'unclosed",
            "git status \"unclosed",
            "git status \\",
        ] {
            assert!(
                !matches_command_prefix("git status", injected),
                "expected rejection for: {injected:?}"
            );
        }

        // Unsafe or empty grant prefixes also fail closed.
        assert!(!matches_command_prefix("", "git status"));
        assert!(!matches_command_prefix("   ", "git status"));
        assert!(!matches_command_prefix("git status;", "git status;"));
        assert!(!matches_command_prefix(
            "git status 'open",
            "git status 'open"
        ));
    }

    #[test]
    fn grant_matches_respects_kind_scope_and_apple_change_block() {
        let folder = Grant {
            kind: Kind::Write,
            target: "/work/app".into(),
            scope: GrantScope::Folder,
            at_ms: 1,
        };
        assert!(folder.matches(Kind::Write, "/work/app/src/lib.rs"));
        assert!(!folder.matches(Kind::Read, "/work/app/src/lib.rs"));
        assert!(!folder.matches(Kind::Write, "/work/app2/src/lib.rs"));

        let prefix = Grant {
            kind: Kind::Run,
            target: "cargo test".into(),
            scope: GrantScope::Prefix,
            at_ms: 1,
        };
        assert!(prefix.matches(Kind::Run, "cargo test --lib"));
        assert!(!prefix.matches(Kind::Run, "cargo testing"));
        assert!(!prefix.matches(Kind::Write, "cargo test --lib"));

        // Mismatched scope/kind and AppleChange always fail closed even if constructed directly.
        let bad_folder_on_run = Grant {
            kind: Kind::Run,
            target: "/work/app".into(),
            scope: GrantScope::Folder,
            at_ms: 1,
        };
        assert!(!bad_folder_on_run.matches(Kind::Run, "/work/app/bin"));

        let bad_prefix_on_read = Grant {
            kind: Kind::Read,
            target: "/work/app".into(),
            scope: GrantScope::Prefix,
            at_ms: 1,
        };
        assert!(!bad_prefix_on_read.matches(Kind::Read, "/work/app"));

        for scope in [GrantScope::Exact, GrantScope::Folder, GrantScope::Prefix] {
            let apple = Grant {
                kind: Kind::AppleChange,
                target: "messages send".into(),
                scope,
                at_ms: 1,
            };
            assert!(!apple.matches(Kind::AppleChange, "messages send"));
        }
    }
}
