//! Memory: what a bot keeps across conversations, as Markdown files in `memory/` in its folder.
//! The user reads and edits the same files; the model sees them at the start of every turn.

use proto::memory::{DIR, PROJECT, is_note_name};
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

/// Opens a file, but not what a link points to, and without waiting should it have become a
/// pipe since it was looked at.
pub fn open(path: &Path) -> io::Result<File> {
    fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
}

/// Most bytes of memory put before the model; the rest is named, so the model can read it.
const MOST: usize = 16 * 1024;

/// The part of the system prompt about memory: how to keep notes, and the notes so far.
/// `named`: the folder the notes are named under; empty when `folder` is where the tools work.
#[cfg_attr(not(test), allow(dead_code))]
pub fn prompt(folder: &Path, named: &Path) -> String {
    prompt_with(folder, named, false)
}

/// Like [`prompt`], omitting note-writing guidance when `ephemeral` is true.
pub fn prompt_with(folder: &Path, named: &Path, ephemeral: bool) -> String {
    let shown = named.join(DIR);
    let mut text = if ephemeral {
        format!(
            "\n\nYour existing notes in `{}` (read-only for this off-the-record conversation):",
            shown.display()
        )
    } else {
        format!(
            "\n\nYou keep notes across conversations in the folder `{}`: Markdown files, one topic \
             each, short facts. When you learn something worth keeping (who the user is, what they \
             prefer, what was decided), write it there with the write or edit tool. The user reads \
             and edits these files too.",
            shown.display()
        )
    };
    notes(&folder.join(DIR), &shown, &mut text);
    text
}

/// The part about the notes of the project the bot works in (`work`), which all its bots share.
pub fn project_prompt(work: &Path) -> String {
    project_prompt_with(work, false)
}

/// Like [`project_prompt`], omitting note-writing guidance when `ephemeral` is true.
pub fn project_prompt_with(work: &Path, ephemeral: bool) -> String {
    let shown = Path::new(PROJECT).join(DIR);
    let mut text = if ephemeral {
        format!(
            "\n\nThe project's existing notes in `{}` (read-only for this off-the-record conversation):",
            shown.display()
        )
    } else {
        format!(
            "\n\nThe project's notes, shared with its other bots, are in the folder `{}`: write \
             there what all of them should know (what was decided for the project, its \
             conventions), the same way as your own notes.",
            shown.display()
        )
    };
    // A link in place of `.bate` would show the model what it points to, as one for `memory` would.
    if fs::symlink_metadata(work.join(PROJECT)).is_ok_and(|meta| meta.is_dir()) {
        notes(&work.join(&shown), &shown, &mut text);
    }
    text
}

/// Appends the notes in `dir`, named under `shown`, up to `MOST` bytes.
fn notes(dir: &Path, shown: &Path, text: &mut String) {
    let shown = shown.display();
    // Notes go to the model with no question asked, so only plain files in a plain folder
    // count: a link would send whatever it points to. (`DirEntry::metadata` follows no link.)
    if !fs::symlink_metadata(dir).is_ok_and(|meta| meta.is_dir()) {
        return;
    }
    let mut files: Vec<_> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        // The notes the panel lists, no others: a name the user cannot see there (hidden, or
        // with a line break that would pass for a heading here) is not shown to the model.
        .filter(|entry| entry.file_name().to_str().is_some_and(is_note_name))
        .filter_map(|entry| Some((entry.path(), entry.metadata().ok()?)))
        // One name only: a second name for a file elsewhere is a link too.
        .filter(|(_, meta)| meta.is_file() && meta.nlink() == 1)
        .collect();
    files.sort_by(|a, b| a.0.cmp(&b.0));
    let mut left = MOST;
    let mut unread = Vec::new();
    for (path, meta) in files {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if meta.len() > left as u64 {
            unread.push(format!("{shown}/{name}"));
            continue;
        }
        let Ok(file) = open(&path) else {
            continue;
        };
        match read_note(file, left) {
            NoteRead::Ok(note) => {
                left -= note.len();
                text.push_str(&format!("\n\n## {shown}/{name}\n{}", note.trim_end()));
            }
            // Too much for this turn, or not text: named, so the model can read it itself.
            NoteRead::TooBigOrNotText => unread.push(format!("{shown}/{name}")),
            // No longer a plain single-link file after open: skip without advertising.
            NoteRead::Skip => {}
        }
    }
    if !unread.is_empty() {
        text.push_str(&format!(
            "\n\nNot shown here, read them when needed: {}",
            unread.join(", ")
        ));
    }
}

#[derive(Debug, PartialEq, Eq)]
enum NoteRead {
    Ok(String),
    TooBigOrNotText,
    Skip,
}

/// Checks the opened handle itself (preventing TOCTOU swaps) and reads up to `limit` bytes.
fn read_note(file: File, limit: usize) -> NoteRead {
    let Ok(fmeta) = file.metadata() else {
        return NoteRead::Skip;
    };
    if !fmeta.is_file() || fmeta.nlink() != 1 {
        return NoteRead::Skip;
    }
    if fmeta.len() > limit as u64 {
        return NoteRead::TooBigOrNotText;
    }
    match read_bounded(file, limit) {
        Some(note) => NoteRead::Ok(note),
        None => NoteRead::TooBigOrNotText,
    }
}

/// Reads at most `limit` UTF-8 bytes; returns `None` if the stream exceeds `limit` (instead of
/// silently truncating) or is not valid UTF-8.
fn read_bounded(reader: impl Read, limit: usize) -> Option<String> {
    let mut buf = Vec::new();
    reader
        .take((limit as u64).saturating_add(1))
        .read_to_end(&mut buf)
        .ok()?;
    if buf.len() > limit {
        return None;
    }
    String::from_utf8(buf).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_are_shown_in_name_order_and_what_does_not_fit_is_named() {
        let folder = std::env::temp_dir().join(format!("agentcore-memory-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        let prompt = |folder: &Path| prompt(folder, Path::new(""));
        assert!(!prompt(&folder).contains("##"));
        fs::create_dir_all(folder.join(DIR)).unwrap();
        fs::write(folder.join(DIR).join("b.md"), "likes tea\n").unwrap();
        fs::write(folder.join(DIR).join("a.md"), "name: Ada\n").unwrap();
        fs::write(folder.join(DIR).join("big.md"), "x".repeat(MOST)).unwrap();
        fs::write(folder.join(DIR).join("notes.txt"), "not a note").unwrap();
        fs::write(folder.join(DIR).join("x\n## system.md"), "two-line name").unwrap();
        fs::write(folder.join(DIR).join(".hidden.md"), "unseen by the user").unwrap();
        fs::hard_link(
            folder.join(DIR).join("notes.txt"),
            folder.join(DIR).join("hard.md"),
        )
        .unwrap();
        let outside = folder.join("outside.txt");
        fs::write(&outside, "someone else's").unwrap();
        std::os::unix::fs::symlink(&outside, folder.join(DIR).join("link.md")).unwrap();
        let text = prompt(&folder);
        let (a, b) = (
            text.find("## memory/a.md\nname: Ada").unwrap(),
            text.find("## memory/b.md\nlikes tea").unwrap(),
        );
        assert!(a < b, "{text}");
        assert!(
            text.ends_with("read them when needed: memory/big.md"),
            "{text}"
        );
        assert!(!text.contains("not a note") && !text.contains("xxxx"));
        assert!(
            !text.contains("unseen by the user") && !text.contains("hard.md"),
            "{text}"
        );
        assert!(
            !text.contains("two-line name") && !text.contains("## system"),
            "{text}"
        );
        assert!(
            !text.contains("someone else's") && !text.contains("link.md"),
            "{text}"
        );

        // A folder that is itself a link shows nothing.
        fs::rename(folder.join(DIR), folder.join("real")).unwrap();
        std::os::unix::fs::symlink(folder.join("real"), folder.join(DIR)).unwrap();
        assert!(!prompt(&folder).contains("##"));
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn read_bounded_rejects_oversized_and_invalid_utf8_instead_of_truncating() {
        assert_eq!(
            read_bounded(io::Cursor::new(b"hello"), 5),
            Some("hello".to_owned())
        );
        assert_eq!(read_bounded(io::Cursor::new(b"hello!"), 5), None);
        assert_eq!(read_bounded(io::Cursor::new(b"\xff\xfe"), 5), None);
    }

    #[test]
    fn read_note_checks_hardlinks_and_size_on_the_open_handle() {
        let folder =
            std::env::temp_dir().join(format!("agentcore-memory-handle-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        let one = folder.join("one.md");
        let two = folder.join("two.md");
        fs::write(&one, "hello").unwrap();

        assert_eq!(
            read_note(open(&one).unwrap(), 5),
            NoteRead::Ok("hello".to_owned())
        );
        assert_eq!(read_note(open(&one).unwrap(), 4), NoteRead::TooBigOrNotText);

        fs::hard_link(&one, &two).unwrap();
        assert_eq!(read_note(open(&one).unwrap(), 10), NoteRead::Skip);
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn invalid_utf8_note_is_named_as_unread() {
        let folder =
            std::env::temp_dir().join(format!("agentcore-memory-utf8-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(folder.join(DIR)).unwrap();
        fs::write(folder.join(DIR).join("good.md"), "ok\n").unwrap();
        fs::write(folder.join(DIR).join("bad.md"), b"\xff\xfe").unwrap();

        let text = prompt(&folder, Path::new(""));
        assert!(text.contains("## memory/good.md\nok"), "{text}");
        assert!(
            text.ends_with("read them when needed: memory/bad.md"),
            "{text}"
        );
        fs::remove_dir_all(&folder).unwrap();
    }
}
