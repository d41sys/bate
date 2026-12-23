//! Roles: files that describe ready-made bots a project can add. The format is in
//! `docs/roles.md`.

use proto::dir::Dir;
use proto::permissions::{Kind, Level};
use serde::Serialize;
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};

/// Most bytes of a role file.
const MAX_FILE: u64 = 64 * 1024;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Role {
    pub path: PathBuf,
    pub name: String,
    pub instructions: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// Names of skills, each a folder beside the role file.
    pub skills: Vec<String>,
    pub levels: HashMap<Kind, Level>,
    /// The kinds whose level allows more than a new bot's: applied only if the person agrees.
    pub raises: Vec<Kind>,
    /// The name of a role that ships with the app, for one that was not read from a file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shipped: Option<String>,
}

/// The roles that ship with the app, by the name the window asks for them under. Compiled in, as
/// the catalog's lists are, so that the service finds them wherever it runs.
const SHIPPED: [(&str, &str); 2] = [
    ("lead", include_str!("../../roles/lead.md")),
    ("study", include_str!("../../roles/study.md")),
];

/// The role that ships under `name`.
pub fn shipped(name: &str) -> Result<Role, String> {
    let Some((name, text)) = SHIPPED.iter().find(|(n, _)| *n == name) else {
        return Err(format!("no role ships under the name `{name}`"));
    };
    let mut role = parse(text).map_err(|e| format!("the role `{name}`: {e}"))?;
    role.shipped = Some((*name).to_owned());
    Ok(role)
}

/// Reads the role file at the whole path `path`.
pub fn read(path: &Path) -> Result<Role, String> {
    let fail = |e: String| format!("{}: {e}", path.display());
    let (Some(parent), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str()))
    else {
        return Err(fail("not a file's path".into()));
    };
    if !path.is_absolute() {
        return Err(fail("give the whole path, starting with /".into()));
    }
    let dir = Dir::open(parent).map_err(|e| fail(format!("cannot open its folder: {e}")))?;
    let file = dir
        .regular(name)
        .map_err(|e| fail(format!("cannot open it: {e}")))?
        .ok_or_else(|| fail("there is no such plain file".into()))?;
    let mut bytes = Vec::new();
    file.take(MAX_FILE + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| fail(format!("cannot read it: {e}")))?;
    if bytes.len() as u64 > MAX_FILE {
        return Err(fail("it is larger than 64 KiB".into()));
    }
    let text =
        String::from_utf8(bytes).map_err(|e| fail(format!("cannot read it as text: {e}")))?;
    let mut role = parse(&text).map_err(fail)?;
    role.path = path.to_owned();
    Ok(role)
}

/// How much a level lets a bot do without the person.
fn reach(level: Level) -> u8 {
    match level {
        Level::Never => 0,
        Level::Ask => 1,
        Level::ReadOnly => 2,
        Level::Always => 3,
    }
}

/// Strips at most one matching outer pair of double or single quotes from a front-matter value.
fn unquote(s: &str) -> &str {
    let s = s.trim();
    s.strip_prefix('"')
        .and_then(|inner| inner.strip_suffix('"'))
        .or_else(|| {
            s.strip_prefix('\'')
                .and_then(|inner| inner.strip_suffix('\''))
        })
        .map_or(s, str::trim)
}

// shortcut: one-line `key: value` front matter, as in a skill's; use a YAML parser when a role needs more.
fn parse(text: &str) -> Result<Role, String> {
    let mut lines = text.split_inclusive('\n');
    if lines.next().map(str::trim_end) != Some("---") {
        return Err("a role file must start with a `---` line".into());
    }
    let mut head = Vec::new();
    let mut closed = false;
    for line in lines.by_ref() {
        if line.trim_end() == "---" {
            closed = true;
            break;
        }
        head.push(line.trim());
    }
    if !closed {
        return Err("the front matter has no closing `---` line".into());
    }
    let instructions = lines.collect::<String>().trim().to_owned();
    if instructions.chars().count() > 8000 {
        return Err("the instructions may be at most 8000 characters".into());
    }
    let mut role = Role {
        path: PathBuf::new(),
        name: String::new(),
        instructions,
        model: None,
        effort: None,
        skills: Vec::new(),
        levels: HashMap::new(),
        raises: Vec::new(),
        shipped: None,
    };
    let mut seen = Vec::new();
    for line in head
        .into_iter()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
    {
        let Some((key, value)) = line.split_once(':') else {
            return Err(format!("`{line}` is not `key: value`"));
        };
        let key = key.trim();
        let value = unquote(value);
        if seen.contains(&key) {
            return Err(format!("`{key}` is given twice"));
        }
        seen.push(key);
        match key {
            "name" => role.name = value.to_owned(),
            "model" => {
                if value.is_empty() {
                    return Err("`model` must not be empty".into());
                }
                role.model = Some(value.to_owned());
            }
            "effort" => {
                if value.is_empty() {
                    return Err("`effort` must not be empty".into());
                }
                role.effort = Some(value.to_owned());
            }
            "skills" => {
                for skill in value.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                    proto::skills::check_name(skill)?;
                    if !role.skills.iter().any(|s| s == skill) {
                        role.skills.push(skill.to_owned());
                    }
                }
            }
            _ => {
                let kind: Kind = serde_json::from_value(key.into())
                    .map_err(|_| format!("`{key}` is not a key of a role"))?;
                let level: Level = serde_json::from_value(value.into()).map_err(|_| {
                    format!("`{key}` must be `always`, `ask` or `never`, not `{value}`")
                })?;
                // It covers only tools the person confirmed in the window: a role cannot choose it.
                if level == Level::ReadOnly {
                    return Err(format!(
                        "`{key}` cannot be `read_only`: that is chosen in Settings"
                    ));
                }
                if kind.always_asks() && level == Level::Always {
                    return Err(format!(
                        "`{key}` is asked about every time: use `ask` or `never`"
                    ));
                }
                if reach(level) > reach(kind.default_level()) {
                    role.raises.push(kind);
                }
                role.levels.insert(kind, level);
            }
        }
    }
    if role.name.is_empty() || role.name.chars().count() > 80 {
        return Err("`name` must be 1 to 80 characters".into());
    }
    if role
        .name
        .chars()
        .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
    {
        return Err("`name` must not contain control characters".into());
    }
    Ok(role)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_role_gives_name_instructions_levels_model_and_skills_or_the_reason_it_cannot() {
        let role = parse(
            "---\nname: Reviewer\n# a comment\nmodel: gpt-5\neffort: high\nskills: code-review, pdf, pdf\nread: always\nwrite: never\nrun: always\n---\nReview every change.\n",
        )
        .unwrap();
        assert_eq!(role.name, "Reviewer");
        assert_eq!(role.instructions, "Review every change.");
        assert_eq!(
            (role.model.as_deref(), role.effort.as_deref()),
            (Some("gpt-5"), Some("high"))
        );
        assert_eq!(role.skills, ["code-review", "pdf"]);
        assert_eq!(role.levels[&Kind::Write], Level::Never);
        // `read: always` is a new bot's own level; only `run` allows more.
        assert_eq!(role.raises, [Kind::Run]);

        for (text, reason) in [
            ("name: A\n---\n", "must start with"),
            ("---\nname: A\n", "no closing"),
            ("---\n---\nHi", "`name` must be"),
            ("---\nname: A\nwirte: always\n---\n", "`wirte` is not a key"),
            ("---\nname: A\nrun: sometimes\n---\n", "`run` must be"),
            (
                "---\nname: A\nconnector: read_only\n---\n",
                "chosen in Settings",
            ),
            ("---\nname: A\nname: B\n---\n", "given twice"),
            ("---\nname: A\napple_change: always\n---\n", "every time"),
            ("---\nname: A\nskills: ../x\n---\n", "a skill's `name`"),
            ("---\nname A\n---\n", "is not `key: value`"),
        ] {
            let e = parse(text).unwrap_err();
            assert!(e.contains(reason), "{text:?}: {e}");
        }
        let long = format!("---\nname: A\n---\n{}", "x".repeat(8001));
        assert!(parse(&long).unwrap_err().contains("8000"));
    }

    #[test]
    fn the_shipped_lead_passes_the_readers_checks_and_raises_nothing() {
        // The file in the repository is the one that ships, and the reader of files takes it too.
        let from_file =
            read(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../roles/lead.md")).unwrap();
        let lead = shipped("lead").unwrap();
        assert_eq!(lead.instructions, from_file.instructions);
        assert_eq!(lead.name, "Lead");
        assert!(lead.levels.is_empty() && lead.raises.is_empty() && lead.skills.is_empty());
        assert!(lead.instructions.contains("`check`"));
        assert!(shipped("nobody").is_err());
    }

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("appd-roles-{label}-{}", crate::sys::random_hex(4)));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn read_checks_64_kib_limit_before_utf8_decoding() {
        let dir = TempDir::new("utf8-limit");

        // A valid UTF-8 file larger than 64 KiB whose multi-byte char straddles byte 65537.
        let prefix = "---\nname: A\n---\n";
        let max_file = MAX_FILE as usize;
        let pad_len = max_file - prefix.len();
        let mut content = String::with_capacity(max_file + 2);
        content.push_str(prefix);
        content.push_str(&"a".repeat(pad_len));
        content.push('é');
        assert_eq!(content.len(), max_file + 2);
        let big = dir.0.join("big.md");
        std::fs::write(&big, &content).unwrap();
        let err = read(&big).unwrap_err();
        assert!(err.contains("larger than 64 KiB"), "{err}");

        // Invalid UTF-8 within 64 KiB still reports a text decoding error.
        let invalid = dir.0.join("invalid.md");
        std::fs::write(&invalid, b"---\nname: A\n---\n\xff\xfe").unwrap();
        let err = read(&invalid).unwrap_err();
        assert!(err.contains("cannot read it as text"), "{err}");
    }

    #[test]
    fn name_control_chars_and_empty_model_or_effort_are_rejected() {
        for bad_name in [
            "Bad\rName",
            "Bad\x1bName",
            "Bad\u{2028}Name",
            "Bad\u{2029}Name",
            "\x1b",
        ] {
            let text = format!("---\nname: {bad_name}\n---\n");
            let err = parse(&text).unwrap_err();
            assert!(err.contains("control"), "{bad_name:?}: {err}");
        }

        for (text, key) in [
            ("---\nname: A\nmodel:\n---\n", "`model`"),
            ("---\nname: A\nmodel:   \n---\n", "`model`"),
            ("---\nname: A\nmodel: \"\"\n---\n", "`model`"),
            ("---\nname: A\nmodel: '  '\n---\n", "`model`"),
            ("---\nname: A\neffort:\n---\n", "`effort`"),
            ("---\nname: A\neffort: \"\"\n---\n", "`effort`"),
            ("---\nname: A\neffort: ''\n---\n", "`effort`"),
        ] {
            let err = parse(text).unwrap_err();
            assert!(
                err.contains(key) && err.contains("empty"),
                "{text:?}: {err}"
            );
        }
    }

    #[test]
    fn unquote_strips_only_a_matching_outer_pair() {
        assert_eq!(unquote("plain"), "plain");
        assert_eq!(unquote(" \"Reviewer\" "), "Reviewer");
        assert_eq!(unquote(" ' Reviewer ' "), "Reviewer");
        assert_eq!(unquote("Use 'foo'"), "Use 'foo'");
        assert_eq!(unquote("O'Brien'"), "O'Brien'");
        assert_eq!(unquote("\"foo'"), "\"foo'");
        assert_eq!(unquote("'foo\""), "'foo\"");
        assert_eq!(unquote("\""), "\"");
        assert_eq!(unquote("'"), "'");
        assert_eq!(unquote("\"\""), "");
        assert_eq!(unquote("''"), "");
        assert_eq!(unquote("\"\"nested\"\""), "\"nested\"");

        let role = parse("---\nname: O'Brien'\nmodel: \"gpt-5\"\neffort: 'high'\n---\n").unwrap();
        assert_eq!(role.name, "O'Brien'");
        assert_eq!(role.model.as_deref(), Some("gpt-5"));
        assert_eq!(role.effort.as_deref(), Some("high"));

        let mismatched = parse("---\nname: \"foo'\n---\n").unwrap();
        assert_eq!(mismatched.name, "\"foo'");
    }
}
