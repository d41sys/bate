//! A file on its way to a chat (see "Files to a chat" in `PROTOCOL.md`): what may leave is a plain
//! file in the bot's folder or its project's. It is looked at when the bot sends it and again
//! right before its bytes go out, which are the bytes of the file that was looked at.

use crate::precheck::{self, Checked};
use crate::turn_files::is_alias;
use proto::undo::hex;
use ring::digest::{SHA256, digest};
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

/// The engine program's argument that makes it print the text of the document on its input.
const DOCUMENT: &str = "__document";
/// Longer than the engine program itself reads, so that it stops by itself.
const READING: Duration = Duration::from_secs(45);
/// The most text of one document: the engine program prints no more either.
const MOST_TEXT: usize = 4 << 20;

/// A file that may go to a chat, with its bytes.
pub struct Taken {
    /// Where it is, with no link in it.
    pub path: PathBuf,
    pub name: String,
    pub bytes: Vec<u8>,
    /// The digest of `bytes`.
    pub sum: String,
}

fn hidden(path: &Path) -> bool {
    path.components().any(|part| match part {
        Component::Normal(name) => name.as_encoded_bytes().starts_with(b"."),
        _ => false,
    })
}

/// A size as a person reads it.
fn megabytes(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / 1e6)
}

/// The file `asked` names, from the first of `folders` when it is not a full path, if it may go
/// to a chat that takes `most` bytes; else why not, as the end of a sentence.
pub fn take(asked: &str, folders: &[PathBuf], most: u64) -> Result<Taken, String> {
    take_apart(
        asked,
        folders,
        crate::vault::protected().map(|v| v.path),
        most,
    )
}

fn take_apart(
    asked: &str,
    folders: &[PathBuf],
    vault: Option<PathBuf>,
    most: u64,
) -> Result<Taken, String> {
    let gone = || "there is no such file".to_owned();
    let asked = match folders.first() {
        Some(first) => first.join(asked),
        None => return Err(gone()),
    };
    if asked.components().any(|c| c == Component::ParentDir) {
        return Err("its path goes up with `..`".into());
    }
    let (folder, within) = folders
        .iter()
        .filter_map(|folder| Some((proto::dir::real_path(folder).ok()?, folder)))
        .find_map(|(real, folder)| {
            let within = asked.strip_prefix(folder).or(asked.strip_prefix(&real));
            let within = within.ok()?.to_owned();
            Some((real, within))
        })
        .ok_or("it is not in the bot's folder or its project's folder")?;
    if hidden(&within) {
        return Err("it is hidden, or in a hidden folder".into());
    }
    let mut path = folder.clone();
    for part in within.components() {
        path.push(part);
        let there = fs::symlink_metadata(&path).map_err(|_| gone())?;
        if there.file_type().is_symlink() {
            return Err("it is a link, or behind one".into());
        }
    }
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&path)
        .map_err(|_| "it cannot be read".to_owned())?;
    let opened = file.metadata().map_err(|e| e.to_string())?;
    if !opened.is_file() {
        return Err("it is not a file".into());
    }
    // A file with a second name may be one from elsewhere.
    if opened.nlink() > 1 {
        return Err("it is a hard link: the file has another name too".into());
    }
    if is_alias(&path) {
        return Err("it is a Finder alias".into());
    }
    // Where it really is, asked once it is open: a folder may have been made a link since.
    let path = proto::dir::real_path(&path).map_err(|_| gone())?;
    let now = fs::symlink_metadata(&path).map_err(|_| gone())?;
    let inside = path.strip_prefix(&folder).is_ok_and(|p| !hidden(p));
    if !inside || (now.dev(), now.ino()) != (opened.dev(), opened.ino()) {
        return Err("it was moved while it was looked at".into());
    }
    let vault = vault.map(|v| proto::dir::real_path(&v).unwrap_or(v));
    if vault.is_some_and(|v| path.starts_with(v)) {
        return Err("it is in your notes vault".into());
    }
    let too_large = |bytes: u64| {
        format!(
            "it is {}, and at most {} goes to this chat app",
            megabytes(bytes),
            megabytes(most)
        )
    };
    if opened.len() > most {
        return Err(too_large(opened.len()));
    }
    let mut bytes = Vec::with_capacity(opened.len() as usize + 1);
    (&mut file)
        .take(most + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "it cannot be read".to_owned())?;
    if bytes.len() as u64 > most {
        return Err(too_large(bytes.len() as u64));
    }
    if bytes.is_empty() {
        return Err("it is empty".into());
    }
    let name = path.file_name().unwrap_or_default();
    Ok(Taken {
        name: name.to_string_lossy().into_owned(),
        sum: hex(digest(&SHA256, &bytes).as_ref()),
        path,
        bytes,
    })
}

/// Whether the file holds a stored secret or one of `more`: in its bytes, in its name, or in the
/// text of a document, which packs it. What another kind of file packs is not seen.
pub fn holds_secret(file: &Taken, more: &[&str], engine: &Path) -> bool {
    crate::log::holds_secret(&file.bytes, more)
        || crate::log::holds_secret(file.name.as_bytes(), more)
        || document_text(file, engine)
            .is_some_and(|text| crate::log::holds_secret(text.as_bytes(), more))
}

/// The text of a document, read by the engine program in a process that can do nothing else.
fn document_text(file: &Taken, engine: &Path) -> Option<String> {
    let ending = file.path.extension()?.to_str()?.to_ascii_lowercase();
    if !["pdf", "docx", "xlsx", "pptx"].contains(&ending.as_str()) {
        return None;
    }
    let (input, mut feed) = std::io::pipe().ok()?;
    let mut reader = Command::new(engine);
    reader
        .args([DOCUMENT, &ending])
        .env_clear()
        .current_dir("/");
    let stop = AtomicBool::new(false);
    // The bytes that will be sent, and not what the file holds by now.
    let read = std::thread::scope(|scope| {
        scope.spawn(move || {
            let _ = feed.write_all(&file.bytes);
        });
        precheck::run_on(reader, Stdio::from(input), &stop, READING, MOST_TEXT, || ())
    });
    match read {
        Ok(Checked::Passed(text)) => Some(text),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn only_a_plain_file_of_the_bots_folders_is_taken() {
        let home = std::env::temp_dir().join(format!("appd-outgoing-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        let (bot, project) = (home.join("bot"), home.join("project"));
        for dir in ["bot/out", "bot/.keys", "bot/notes", "project", "else"] {
            fs::create_dir_all(home.join(dir)).unwrap();
        }
        for file in [
            "bot/out/a.pdf",
            "bot/.keys/id",
            "bot/.env",
            "bot/notes/n.md",
            "project/p.png",
            "else/x.txt",
        ] {
            fs::write(home.join(file), b"12345").unwrap();
        }
        fs::write(bot.join("none.txt"), b"").unwrap();
        symlink(home.join("else/x.txt"), bot.join("link.txt")).unwrap();
        symlink(home.join("else"), bot.join("far")).unwrap();
        fs::hard_link(home.join("else/x.txt"), bot.join("twin.txt")).unwrap();
        let folders = [bot.clone(), project.clone()];
        let take = |asked: &str, most| {
            take_apart(asked, &folders, Some(bot.join("notes")), most).map(|t| (t.name, t.bytes))
        };
        let taken = |name: &str| Ok((name.to_owned(), b"12345".to_vec()));
        assert_eq!(take("out/a.pdf", 5), taken("a.pdf"));
        let full = project.join("p.png");
        assert_eq!(take(full.to_str().unwrap(), 5), taken("p.png"));
        for (asked, why) in [
            ("out/a.pdf", "at most 0.0 MB goes"),
            ("link.txt", "link"),
            ("far/x.txt", "link"),
            ("twin.txt", "hard link"),
            (".env", "hidden"),
            (".keys/id", "hidden"),
            ("notes/n.md", "notes vault"),
            ("../else/x.txt", "`..`"),
            (home.join("else/x.txt").to_str().unwrap(), "not in the bot"),
            ("out", "not a file"),
            ("none.txt", "empty"),
            ("gone.txt", "no such file"),
        ] {
            let most = if asked == "out/a.pdf" { 4 } else { 5 };
            let refused = take(asked, most).unwrap_err();
            assert!(refused.contains(why), "{asked}: {refused}");
        }
        fs::remove_dir_all(&home).unwrap();
    }
}
