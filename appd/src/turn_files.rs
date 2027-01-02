//! The files a turn changed, or all of a bot's, and opening one of them (see "Files of a turn" and
//! "Files of a bot" in `PROTOCOL.md`).
//!
//! Only a file the service kept a copy for is known here, so a path from a window names nothing by
//! itself. Each time, the file is looked at again: it is where the change left it, no link is in
//! the way, its bytes are bytes the bot wrote, and it is in a folder the bot may still change.
//! Opening never runs a program: what could is only shown in the Finder. The app is chosen by the
//! kind of the name, asked about an empty file of the service's own, and then given the file, so
//! what is at the path when macOS gets there is handed to that app and not run.

use crate::desktop;
use crate::store::Store;
use proto::fold::fold;
use proto::undo::{MAX_FILE, hex};
use ring::digest::{Context, SHA256};
use serde_json::{Value, json};
use std::ffi::CString;
use std::fs;
use std::io::{self, Read};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

type Refusal = (&'static str, String);

/// Most files of one turn that are listed.
const MAX_FILES: usize = 50;
/// The largest file whose bytes are compared with what the bot left.
const MAX_HASH: u64 = 64 * MAX_FILE;
/// How long macOS may take to say which app opens a kind of file.
const ASK_WAIT: Duration = Duration::from_secs(10);

/// Asks Launch Services which app opens the file at `argv[0]`: its path and its identifier.
const APP_FOR: &str = r#"function run(argv) {
  ObjC.import("AppKit");
  const app = $.NSWorkspace.sharedWorkspace.URLForApplicationToOpenURL($.NSURL.fileURLWithPath(argv[0]));
  if (app.isNil()) return "";
  const bundle = $.NSBundle.bundleWithURL(app);
  const id = bundle.isNil() ? "" : ObjC.unwrap(bundle.bundleIdentifier) || "";
  return ObjC.unwrap(app.path) + "\n" + id;
}"#;

/// Opens a file of plain text when the person's own app for it may not be given it.
const TEXT_EDIT: &str = "/System/Applications/TextEdit.app";
/// The kinds that are plain text: TextEdit shows them and runs nothing.
const PLAIN_TEXT: &[&str] = &[
    "md", "markdown", "txt", "log", "csv", "tsv", "json", "yaml", "yml", "toml", "rs", "swift",
    "go", "c", "h", "cpp", "hpp", "java", "kt", "sql", "css",
];

/// Apps that run what they are given, or install it, by identifier in lower case.
const RUNS_FILES: &[&str] = &[
    "co.zeit.hyper",
    "com.apple.applescript.editor",
    "com.apple.archiveutility",
    "com.apple.automator",
    "com.apple.diskimagemounter",
    "com.apple.installer",
    "com.apple.jarlauncher",
    "com.apple.scripteditor2",
    "com.apple.shortcuts",
    "com.apple.terminal",
    "com.github.wez.wezterm",
    "com.googlecode.iterm2",
    "com.mitchellh.ghostty",
    "com.raphaelamorim.rio",
    "dev.warp.warp-stable",
    "io.alacritty",
    "net.kovidgoyal.kitty",
    "org.alacritty",
    "org.python.pythonlauncher",
    "org.tabby",
];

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
    /// The folder the bot works in, links followed: `list_changes` names files from here.
    pub work: Option<PathBuf>,
    /// The files some bot has written inside an app: needed only to choose the app for one
    /// file, so the list of a turn's files leaves it empty.
    pub made: Vec<PathBuf>,
}

/// What it takes to open a file.
pub struct Opener {
    /// A folder of the service's own for the empty files the app is asked about.
    pub probes: PathBuf,
    pub osascript: PathBuf,
    /// The folders an app may be opened from, links followed.
    pub applications: Vec<PathBuf>,
}

/// The folders apps are installed in. `home` is the person's.
pub fn application_folders(home: Option<&Path>) -> Vec<PathBuf> {
    [
        "/Applications",
        "/System/Applications",
        "/System/Library/CoreServices",
        // Where Safari really is: part of the sealed system, as the three above are.
        "/System/Volumes/Preboot/Cryptexes/App/System/Applications",
    ]
    .iter()
    .map(PathBuf::from)
    .chain(home.map(|home| home.join("Applications")))
    .filter_map(|folder| folder.canonicalize().ok())
    .collect()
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
    if is_alias(path) {
        return Err("It is a Finder alias, which is not followed.");
    }
    let opened = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| "It cannot be read.")?;
    let (sum, bytes) = hashed(opened).map_err(|_| "It cannot be read.")?;
    let Some(sum) = sum else {
        return Err("It is over 64 MiB, too large to check that it is what the bot wrote.");
    };
    if !file.left.contains(&sum) {
        // By anyone, or by this bot in a conversation whose records are gone.
        return Err("It was changed since the last version Bate has on record.");
    }
    Ok(Found {
        bytes,
        only_shown: only_shown(path, meta.permissions().mode()),
    })
}

/// The digest of what `file` holds, read piece by piece, and how much that is; no digest when it
/// is more than [`MAX_HASH`].
fn hashed(mut file: impl Read) -> io::Result<(Option<String>, u64)> {
    let mut hash = Context::new(&SHA256);
    let mut chunk = vec![0; 64 << 10];
    let mut bytes = 0u64;
    loop {
        let n = file.read(&mut chunk)?;
        if n == 0 {
            return Ok((Some(hex(hash.finish().as_ref())), bytes));
        }
        bytes += n as u64;
        if bytes > MAX_HASH {
            return Ok((None, bytes));
        }
        hash.update(&chunk[..n]);
    }
}

/// Whether the Finder takes the file for an alias: it then opens what the alias names.
pub fn is_alias(path: &Path) -> bool {
    let mut info = [0u8; 32];
    let Ok(path) = CString::new(path.as_os_str().as_bytes()) else {
        return true;
    };
    // SAFETY: both strings end in a NUL and the buffer is as long as is said.
    let size = unsafe {
        libc::getxattr(
            path.as_ptr(),
            c"com.apple.FinderInfo".as_ptr(),
            info.as_mut_ptr().cast(),
            info.len(),
            0,
            libc::XATTR_NOFOLLOW,
        )
    };
    // The Finder's flags are the ninth and tenth bytes; `kIsAlias` is their highest bit.
    size >= 10 && info[8] & 0x80 != 0
}

/// The app the person's Mac opens files of this extension with, when it may be given one of the
/// bot's; else why not, as the end of a sentence.
fn app_for(extension: &str, rights: &Rights, opener: &Opener) -> Result<PathBuf, String> {
    let unknown = || "macOS could not say which app opens it".to_owned();
    let probe = opener.probes.join(format!("probe.{extension}"));
    fs::create_dir_all(&opener.probes)
        .and_then(|()| fs::write(&probe, b""))
        .map_err(|_| unknown())?;
    let answer = asked(&opener.osascript, &probe).ok_or_else(unknown)?;
    if answer.trim().is_empty() {
        return Err("no app on this Mac opens this kind of file".to_owned());
    }
    let (app, id) = answer.trim_end().split_once('\n').ok_or_else(unknown)?;
    let app = Path::new(app);
    let called = name(app);
    let called = called.strip_suffix(".app").unwrap_or(&called);
    if id.is_empty() || RUNS_FILES.contains(&id.to_ascii_lowercase().as_str()) {
        return Err(format!(
            "on this Mac such a file opens with {called}, which could run it"
        ));
    }
    installed(app, rights, &opener.applications)
        .map_err(|why| format!("the app for it, {called}, {why}"))
}

/// Where `app` really is, when that is a folder apps are installed in and no bot put it there.
fn installed(
    app: &Path,
    rights: &Rights,
    applications: &[PathBuf],
) -> Result<PathBuf, &'static str> {
    let real = app.canonicalize().map_err(|_| "is not there")?;
    if !applications.iter().any(|folder| real.starts_with(folder)) {
        return Err("is not in an Applications folder");
    }
    // A bot with the whole disk may write anywhere the person may; what is known of that is what
    // its own changes recorded. A program it ran leaves no such record.
    let in_reach = rights
        .roots
        .iter()
        .any(|root| real.starts_with(root) || root.starts_with(&real));
    if in_reach || rights.made.iter().any(|file| file.starts_with(&real)) {
        return Err("is one a bot could have written");
    }
    Ok(real)
}

/// What [`APP_FOR`] says of `probe`.
fn asked(osascript: &Path, probe: &Path) -> Option<String> {
    let mut child = {
        let _spawning = crate::sys::SPAWN.lock().unwrap_or_else(|e| e.into_inner());
        Command::new(osascript)
            .args(["-l", "JavaScript", "-e", APP_FOR, "--"])
            .arg(probe)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?
    };
    let started = Instant::now();
    // The answer is two short lines: it cannot fill the pipe before the program ends.
    while child.try_wait().ok()?.is_none() {
        if started.elapsed() >= ASK_WAIT {
            let _ = child.kill();
        }
        thread::sleep(Duration::from_millis(10));
    }
    let done = child.wait_with_output().ok()?;
    done.status
        .success()
        .then(|| String::from_utf8_lossy(&done.stdout).into_owned())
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

/// `{path, name, kind, bytes?, opens, changes?, note?, refused?}`: a file as it is now.
fn entry(file: &Changed, rights: &Rights) -> Value {
    let mut entry = json!({
        "path": file.path,
        "name": name(&file.path),
        "kind": kind(&file.path),
        "opens": false,
    });
    if let Some(within) = rights
        .work
        .as_ref()
        .and_then(|work| file.path.strip_prefix(work).ok())
    {
        entry["changes"] = json!(within);
    }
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
}

/// `{files: [entry], more}`: what `turn_files` answers.
pub fn list(files: &[Changed], rights: &Rights) -> Value {
    let shown: Vec<Value> = (files.iter().take(MAX_FILES))
        .map(|file| entry(file, rights))
        .collect();
    json!({"files": shown, "more": files.len() > MAX_FILES})
}

/// `{files: [entry and {atMs, turnId?, conversation?}], more}`: what `bot_files` answers, the
/// newest `limit` of the files of `bot` with `text` in their name, matched whatever its case and
/// marks. `None` when `wanted_still` says no before a file is read.
pub fn list_of_bot(
    store: &Store,
    bot: &str,
    text: &str,
    limit: usize,
    rights: &Rights,
    wanted_still: &dyn Fn() -> bool,
) -> rusqlite::Result<Option<Value>> {
    let wanted = fold(text.trim());
    let mut found = (store.files_left(bot)?.into_iter())
        .filter(|left| wanted.is_empty() || fold(&name(Path::new(&left.path))).contains(&wanted));
    let mut shown = Vec::new();
    for left in found.by_ref().take(limit) {
        if !wanted_still() {
            return Ok(None);
        }
        let file = Changed {
            left: store.left_at(bot, &left.path)?,
            path: left.path.into(),
        };
        let mut entry = entry(&file, rights);
        entry["atMs"] = json!(left.at);
        match left.turn_id {
            Some(turn) => entry["turnId"] = json!(turn),
            // `turn_file` finds a file by its turn.
            None if entry.get("refused").is_none() => {
                entry["opens"] = json!(false);
                entry["refused"] = json!(
                    "Bate has no record of the turn that changed it, so it is not opened from here."
                );
            }
            None => {}
        }
        if let Some(conversation) = left.conversation {
            entry["conversation"] = json!(conversation);
        }
        shown.push(entry);
    }
    Ok(Some(
        json!({"files": shown, "more": found.next().is_some()}),
    ))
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
pub fn act(
    file: &Changed,
    rights: &Rights,
    opener: &Opener,
    action: Action,
) -> Result<Value, Refusal> {
    let found = look(file, rights).map_err(|why| ("refused", why.to_owned()))?;
    let mut note = found.only_shown.map(str::to_owned);
    let mut app = None;
    if action != Action::Reveal && note.is_none() {
        let extension = extension(&file.path);
        match app_for(&extension, rights, opener) {
            Ok(found) => app = Some(found),
            Err(why) if PLAIN_TEXT.contains(&extension.as_str()) => {
                app = Some(PathBuf::from(TEXT_EDIT));
                note = Some(format!("It opens in TextEdit, because {why}."));
            }
            Err(why) => note = Some(format!("It is only shown in Finder, because {why}.")),
        }
    }
    let opens = action == Action::Reveal && note.is_none() || app.is_some();
    if action == Action::Open && !opens {
        // Not `refused`: the file is as the bot left it, and can still be shown.
        return Err(("only_shown", note.unwrap_or_default()));
    }
    if action != Action::Check {
        let mut open = Command::new(desktop::opener());
        match app {
            Some(app) if action == Action::Open => open.arg("-a").arg(app),
            _ => open.arg("-R"),
        };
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
    let mut answer = json!({"path": file.path, "opens": opens});
    if let Some(note) = note {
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

    /// A folder of the test's own, links followed, removed when it ends.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Folder {
            let folder =
                std::env::temp_dir().join(format!("bate-turn-files-{name}-{}", std::process::id()));
            fs::create_dir_all(&folder).unwrap();
            Folder(folder.canonicalize().unwrap())
        }

        /// The file `name` with `bytes`, as the bot left it, and where it may be opened from.
        fn left(&self, name: &str, bytes: &[u8]) -> (Changed, Rights) {
            let path = self.0.join(name);
            fs::write(&path, bytes).unwrap();
            let left = vec![proto::undo::digest(bytes)];
            let rights = Rights {
                roots: vec![self.0.clone()],
                whole_disk: false,
                vault: None,
                work: None,
                made: Vec::new(),
            };
            (Changed { path, left }, rights)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn set_attribute(path: &Path, name: &std::ffi::CStr, value: &[u8]) {
        let path = CString::new(path.as_os_str().as_bytes()).unwrap();
        // SAFETY: both strings end in a NUL and the value is as long as is said.
        let done = unsafe {
            libc::setxattr(
                path.as_ptr(),
                name.as_ptr(),
                value.as_ptr().cast(),
                value.len(),
                0,
                0,
            )
        };
        assert_eq!(done, 0, "{}", io::Error::last_os_error());
    }

    #[test]
    fn an_app_is_taken_only_from_an_applications_folder_no_bot_has_written() {
        let folder = Folder::new("apps");
        let applications = folder.0.join("Applications");
        let app = applications.join("Reader.app");
        let outside = folder.0.join("project/Reader.app");
        fs::create_dir_all(&app).unwrap();
        fs::create_dir_all(&outside).unwrap();
        let folders = [applications.clone()];
        let (_, mut rights) = folder.left("a.txt", b"a");
        rights.roots = vec![folder.0.join("project")];
        assert_eq!(installed(&app, &rights, &folders), Ok(app.clone()));
        // Where it really is counts, not what it is called.
        let linked = applications.join("Linked.app");
        std::os::unix::fs::symlink(&outside, &linked).unwrap();
        for other in [&outside, &linked] {
            let why = installed(other, &rights, &folders).unwrap_err();
            assert!(why.contains("not in an Applications folder"), "{why}");
        }
        for roots in [applications.clone(), app.join("Contents")] {
            let mut rights = folder.left("a.txt", b"a").1;
            rights.roots = vec![roots];
            let why = installed(&app, &rights, &folders).unwrap_err();
            assert!(why.contains("could have written"), "{why}");
        }
        rights.made = vec![app.join("Contents/Info.plist")];
        let why = installed(&app, &rights, &folders).unwrap_err();
        assert!(why.contains("could have written"), "{why}");
    }

    #[test]
    fn an_alias_is_refused_and_a_file_that_names_its_own_program_is_only_shown() {
        let folder = Folder::new("attributes");
        let (file, rights) = folder.left("alias.txt", b"one");
        let mut info = [0u8; 32];
        info[8] = 0x80;
        set_attribute(&file.path, c"com.apple.FinderInfo", &info);
        let why = look(&file, &rights).err().unwrap();
        assert!(why.contains("alias"), "{why}");

        for (name, attribute) in [
            ("with.txt", c"com.apple.LaunchServices.OpenWith"),
            ("fork.txt", c"com.apple.ResourceFork"),
        ] {
            let (file, rights) = folder.left(name, b"two");
            set_attribute(&file.path, attribute, b"x");
            let found = look(&file, &rights).map_err(str::to_owned).unwrap();
            let why = found.only_shown.expect(name);
            assert!(why.contains("chooses the program"), "{why}");
        }
    }
}
