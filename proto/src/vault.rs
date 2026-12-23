//! The notes vault: one folder of the person's notes that only the service writes, after they
//! have looked at the change and approved it (PROTOCOL.md, "Notes vault").

use serde::{Deserialize, Serialize};

/// The most bytes of a note that is read or proposed.
pub const MAX_NOTE: usize = 128 << 10;
/// The most proposals of one bot that wait for the person.
pub const MAX_PENDING: usize = 20;
/// The most bytes of a note's path in the vault.
const MAX_PATH: usize = 512;

/// Where a proposal stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProposalStatus {
    /// Waits for the person.
    Pending,
    /// The note changed after it was proposed; it waits for the person to look again.
    Stale,
    Applying,
    Applied,
    Undoing,
    Undone,
    Dismissed,
    /// Bate stopped while writing and the note is neither as before nor as proposed.
    Uncertain,
}

impl ProposalStatus {
    pub fn name(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Stale => "stale",
            Self::Applying => "applying",
            Self::Applied => "applied",
            Self::Undoing => "undoing",
            Self::Undone => "undone",
            Self::Dismissed => "dismissed",
            Self::Uncertain => "uncertain",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        [
            Self::Pending,
            Self::Stale,
            Self::Applying,
            Self::Applied,
            Self::Undoing,
            Self::Undone,
            Self::Dismissed,
            Self::Uncertain,
        ]
        .into_iter()
        .find(|status| status.name() == name)
    }

    /// Whether the person may still approve or dismiss it.
    pub fn waits(self) -> bool {
        matches!(self, Self::Pending | Self::Stale)
    }
}

/// Whether `c` takes no place where it is shown, so that two texts may look the same.
pub fn invisible(c: char) -> bool {
    matches!(c,
        '\u{ad}' | '\u{34f}' | '\u{115f}' | '\u{1160}' | '\u{180e}' | '\u{200b}'..='\u{200d}'
        | '\u{2028}' | '\u{2029}' | '\u{2060}'..='\u{2064}' | '\u{206a}'..='\u{206f}' | '\u{3164}'
        | '\u{feff}' | '\u{ffa0}' | '\u{e0000}'..='\u{e007f}' | '\u{e0100}'..='\u{e01ef}')
}

/// The folders and the name of a note, from its path in the vault: a Markdown file, reached by
/// plain names, none hidden.
pub fn note_path(path: &str) -> Result<(Vec<&str>, &str), String> {
    let refused = |why: &str| Err(format!("not a note of the vault: {why}"));
    if path.is_empty() || path.len() > MAX_PATH {
        return refused("give its path in the vault");
    }
    // `:` is what Finder shows as `/`; the others could show one name as another.
    // The two joiners are part of how some scripts and pictures are written.
    let hidden = |c| invisible(c) && !matches!(c, '\u{200c}' | '\u{200d}');
    if path
        .chars()
        .any(|c| c == ':' || c.is_control() || hidden(c))
        || crate::brief::shown_text(path) != path
    {
        return refused("the path holds a character that cannot be shown");
    }
    let mut parts: Vec<&str> = path.split('/').collect();
    if parts.iter().any(|p| p.is_empty() || p.starts_with('.')) {
        return refused("a path inside the vault, with no hidden folder or file");
    }
    let name = parts.pop().unwrap_or_default();
    if name.len() <= 3 || !name.ends_with(".md") {
        return refused("only `.md` notes");
    }
    Ok((parts, name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_markdown_paths_name_a_note() {
        assert_eq!(note_path("a/b c/d.md"), Ok((vec!["a", "b c"], "d.md")));
        for path in [
            "",
            "/a.md",
            "a/",
            "../a.md",
            "a/./b.md",
            ".obsidian/a.md",
            "a/.b.md",
            ".md",
            "a.txt",
            "a:b.md",
            "a\u{202e}.md",
            "a\nb.md",
        ] {
            assert!(note_path(path).is_err(), "{path:?}");
        }
    }
}
