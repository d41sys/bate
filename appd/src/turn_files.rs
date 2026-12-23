//! The files a turn changed, and opening one of them (see "Files of a turn" in `PROTOCOL.md`).
//!
//! Only a file the service kept a copy for is known here, so a path from a window names nothing by
//! itself. Each time, the file is looked at again: it is where the change left it, no link is in
//! the way, its bytes are bytes the bot wrote, and it is in a folder the bot may still change.
//! Opening never runs a program: what could is only shown in the Finder.

use crate::desktop;
use proto::undo::{MAX_FILE, digest};
use serde_json::{Value, json};
use std::ffi::CString;
use std::fs;
use std::io::Read;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

type Refusal = (&'static str, String);

/// Most files of one turn that are listed.
const MAX_FILES: usize = 50;

/// One file a turn changed.
pub struct Changed {
    /// The full path the change wrote, with no link in it then.
    pub path: PathBuf,
    /// The digests of everything the bot's own changes left at that path.
    pub left: Vec<String>,
}

/// Where a file may be opened from.
pub struct Rights {
    /// The folders the bot may change, links followed.
    pub roots: Vec<PathBuf>,
    pub whole_disk: bool,
    /// The notes vault, links followed, when there is one.
    pub vault: Option<PathBuf>,
}

/// The file as it is, when it may be acted on; else why not.
struct Found {
    bytes: u64,
    /// Why it is only shown in the Finder, never opened.
    only_shown: Option<&'static str>,
}

fn look(file: &Changed, rights: &Rights) -> Result<Found, &'static str> {
    let path = &file.path;
    if rights.vault.as_ref().is_some_and(|v| path.starts_with(v)) {
        return Err("It is in your notes vault, which is not opened from here.");
    }
    if !rights.whole_disk && !rights.roots.iter().any(|r| path.starts_with(r)) {
        return Err("It is in a folder this bot may not change any more.");
    }
    let meta = fs::symlink_metadata(path).map_err(|_| "It was moved or removed.")?;
    if meta.file_type().is_symlink() {
        return Err("It was replaced by a link, which is not followed.");
    }
    if !meta.is_file() {
        return Err("Something else is there now.");
    }
    if proto::dir::real_path(path).ok().as_deref() != Some(path) {
        return Err("A folder on its way was replaced by a link, which is not followed.");
    }
    let opened = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| "It cannot be read.")?;
    let mut bytes = Vec::new();
    opened
        .take(MAX_FILE + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "It cannot be read.")?;
    if bytes.len() as u64 > MAX_FILE || !file.left.contains(&digest(&bytes)) {
        return Err("It has changed since the bot wrote it.");
    }
    Ok(Found {
        bytes: bytes.len() as u64,
        only_shown: only_shown(path, meta.permissions().mode()),
    })
}

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

/// What the file is, by its name.
fn kind(path: &Path) -> &'static str {
    match extension(path).as_str() {
        "pdf" => "PDF",
        "doc" | "docx" | "rtf" => "Document",
        "xls" | "xlsx" | "csv" | "tsv" => "Spreadsheet",
        "ppt" | "pptx" => "Presentation",
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "heic" | "tif" | "tiff" | "bmp" | "svg" => {
            "Image"
        }
        "md" | "markdown" | "txt" | "log" => "Text",
        "html" | "htm" => "Web page",
        "json" | "yaml" | "yml" | "toml" | "xml" => "Data",
        "rs" | "swift" | "go" | "c" | "h" | "cpp" | "hpp" | "java" | "kt" | "sql" | "css"
        | "js" | "jsx" | "ts" | "tsx" | "py" | "rb" => "Code",
        "sh" | "zsh" | "bash" | "command" | "tool" | "scpt" | "applescript" => "Script",
        _ => "File",
    }
}

/// Whether opening the file could run something. Only names that open as a document are opened:
/// an application, a script, an installer, a web page or anything unknown is only shown.
fn only_shown(path: &Path, mode: u32) -> Option<&'static str> {
    const OPENS: &[&str] = &[
        "pdf", "docx", "xlsx", "pptx", "rtf", "txt", "md", "markdown", "log", "csv", "tsv", "json",
        "yaml", "yml", "toml", "png", "jpg", "jpeg", "gif", "webp", "heic", "tif", "tiff", "bmp",
        "rs", "swift", "go", "c", "h", "cpp", "hpp", "java", "kt", "sql", "css",
    ];
    if mode & 0o111 != 0 {
        return Some("It is marked as a program, so it is only shown in Finder.");
    }
    if !OPENS.contains(&extension(path).as_str()) {
        return Some("Opening this kind of file could run it, so it is only shown in Finder.");
    }
    // Either can name the program that opens this one file, in place of the usual one.
    if [
        c"com.apple.LaunchServices.OpenWith",
        c"com.apple.ResourceFork",
    ]
    .iter()
    .any(|name| has_attribute(path, name))
    {
        return Some("It chooses the program that opens it, so it is only shown in Finder.");
    }
    None
}

fn has_attribute(path: &Path, name: &std::ffi::CStr) -> bool {
    let Ok(path) = CString::new(path.as_os_str().as_bytes()) else {
        return true;
    };
    // SAFETY: both strings end in a NUL; a null buffer of size 0 only asks for the size.
    let size = unsafe {
        libc::getxattr(
            path.as_ptr(),
            name.as_ptr(),
            std::ptr::null_mut(),
            0,
            0,
            libc::XATTR_NOFOLLOW,
        )
    };
    size >= 0
}

fn name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// `{files: [{path, name, kind, bytes?, opens, note?, refused?}], more}`: what `turn_files`
/// answers.
pub fn list(files: &[Changed], rights: &Rights) -> Value {
    let shown: Vec<Value> = files
        .iter()
        .take(MAX_FILES)
        .map(|file| {
            let mut entry = json!({
                "path": file.path,
                "name": name(&file.path),
                "kind": kind(&file.path),
                "opens": false,
            });
            match look(file, rights) {
                Ok(found) => {
                    entry["bytes"] = json!(found.bytes);
                    entry["opens"] = json!(found.only_shown.is_none());
                    if let Some(note) = found.only_shown {
                        entry["note"] = json!(note);
                    }
                }
                Err(why) => entry["refused"] = json!(why),
            }
            entry
        })
        .collect();
    json!({"files": shown, "more": files.len() > MAX_FILES})
}

/// What a press on a file asks for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Only look at it again (before its menu shows).
    Check,
    Open,
    Reveal,
}

/// Looks at the file again and does `action`. Answers `{path, opens, note?}`.
pub fn act(file: &Changed, rights: &Rights, action: Action) -> Result<Value, Refusal> {
    let found = look(file, rights).map_err(|why| ("refused", why.to_owned()))?;
    if action == Action::Open
        && let Some(why) = found.only_shown
    {
        return Err(("refused", why.to_owned()));
    }
    if action != Action::Check {
        let mut open = Command::new(desktop::opener());
        if action == Action::Reveal {
            open.arg("-R");
        }
        let done = open
            .arg(&file.path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if !done.is_ok_and(|status| status.success()) {
            return Err(("open_failed", "macOS could not open it.".to_owned()));
        }
    }
    let mut answer = json!({"path": file.path, "opens": found.only_shown.is_none()});
    if let Some(note) = found.only_shown {
        answer["note"] = json!(note);
    }
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_documents_open_and_whatever_could_run_is_only_shown() {
        for runs in [
            "a.app",
            "a.command",
            "a.sh",
            "a.py",
            "a.pkg",
            "a.dmg",
            "a.scpt",
            "a.workflow",
            "a.jar",
            "a.html",
            "a.svg",
            "a.webloc",
            "a.terminal",
            "a.docm",
            "a.xlsm",
            "Makefile",
            "a.txt.command",
        ] {
            assert!(only_shown(Path::new(runs), 0o644).is_some(), "{runs}");
        }
        assert_eq!(only_shown(Path::new("/nowhere/Report.PDF"), 0o644), None);
        assert!(only_shown(Path::new("/nowhere/notes.txt"), 0o755).is_some());
    }
}
