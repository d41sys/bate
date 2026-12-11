//! Memory: a bot's notes, the Markdown files in `memory/` in its folder. The rules are in
//! `PROTOCOL.md`.

/// The folder in a bot's folder that holds its notes.
pub const DIR: &str = "memory";

/// The folder in a project's folder that holds what Bate keeps there; the project's notes are
/// in `DIR` inside it.
pub const PROJECT: &str = ".bate";

/// Subdirectory under `memory/` holding per-domain site playbooks (`memory/sites/<host>.md`).
pub const SITES_DIR: &str = "sites";

/// Whether a file name is a note's: either a plain top-level `.md` file (at most 100 bytes, no
/// `/` or control character, not starting with a dot) or a per-domain site playbook
/// `sites/<host>.md` where `<host>` is a valid lowercase hostname.
pub fn is_note_name(name: &str) -> bool {
    if let Some(rest) = name.strip_prefix("sites/") {
        let Some(host_part) = rest.strip_suffix(".md") else {
            return false;
        };
        return name.len() <= 160
            && !host_part.is_empty()
            && !host_part.contains('/')
            && crate::secrets::host(host_part).as_deref() == Some(host_part);
    }
    name.len() <= 100
        && name.len() > ".md".len()
        && name.ends_with(".md")
        && !name.starts_with('.')
        && !name.chars().any(|c| c == '/' || c.is_control())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn site_playbooks_and_plain_notes_are_validated_without_traversal() {
        assert!(is_note_name("SOUL.md"));
        assert!(is_note_name("MEMORY.md"));
        assert!(is_note_name("sites/github.com.md"));
        assert!(is_note_name("sites/sub.example-host.io.md"));
        assert!(!is_note_name("sites/../escape.md"));
        assert!(!is_note_name("sites/a/b.md"));
        assert!(!is_note_name("sites/.md"));
        assert!(!is_note_name("sites/UPPER.COM.md"));
        assert!(!is_note_name("../SOUL.md"));
    }
}
