//! What a bot changed in its work folder, as unified diffs, for the window's Changes view (see
//! "Changes" in `PROTOCOL.md`). Read-only. In a Git folder it is the folder's uncommitted work as
//! the system's `git` shows it; in any other folder it is the copies the service keeps of what the
//! bot's own `write` and `edit` replaced (`undo`), compared with the files as they are now.
//!
//! The folder is the bot's, and the bot may write anything in it, `.git` included. So every `git`
//! runs in a sandbox that writes nothing, connects to nothing and starts no other program
//! (`limit::look`), and never without it. Behind that wall it also has no configuration of the
//! user's or the system's, with what of the repository runs programs (a hook, the fetch of a
//! missing object, a text converter, an external diff, the file watcher) off, and is not asked for
//! changes in a repository that defines a filter. Every call is bounded in time and in output, and
//! the work runs on a thread of its own (`Core::reply_later`).

use crate::sys;
use crate::{limit, login_path, project_server};
use proto::dir::Dir;
use serde_json::{Value, json};
use std::fs::File;
use std::io::{self, Read};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use std::{fs, thread};

type Refusal = (&'static str, String);

/// Most files in a list.
const MAX_FILES: usize = 200;
/// Most bytes of one file, and of its diff, that are shown: more is named, not shown.
const MAX_SHOWN: usize = 512 << 10;
/// Most bytes read of what `git` lists (`status`, `config`).
const MAX_LIST: usize = 256 << 10;
/// How long one `git` call may run.
const WAIT: Duration = Duration::from_secs(10);
/// What Git compares with in a repository that has no commit yet.
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

/// `path` as the folder's own relative path: parts joined by `/`, none empty and none starting
/// with a dot (so no `..`, no hidden file such as the engine's own, as the file viewer has it).
fn plain(path: &str) -> Option<&str> {
    path.split('/')
        .all(|part| !part.is_empty() && !part.starts_with('.'))
        .then_some(path)
}

/// The full path of `path` in `root`, if it is a plain relative one.
pub fn full(root: &Path, path: &str) -> Result<String, Refusal> {
    match plain(path) {
        Some(path) => Ok(root.join(path).to_string_lossy().into_owned()),
        None => Err((
            "bad_request",
            "that is not a path of a file in the bot's folder".into(),
        )),
    }
}

fn failed(e: impl std::fmt::Display) -> Refusal {
    ("changes_failed", e.to_string())
}

/// The files `copies` names (full paths; `true`: the first change made it) as a list, or those
/// of the Git folder `root`. Answers `{source, git, files: [{path, status}], more}`: `git` says
/// whether Git is installed.
pub fn list(root: &Path, copies: Vec<(String, bool)>) -> Result<Value, Refusal> {
    let git = git_path();
    let (source, files, more) = match &git {
        Some(git) if is_repo(root) => {
            let (files, more) = git_list(git, root)?;
            ("git", files, more)
        }
        _ => {
            let mut files = Vec::new();
            for (path, made) in copies {
                let rel = Path::new(&path)
                    .strip_prefix(root)
                    .ok()
                    .and_then(Path::to_str)
                    .and_then(plain);
                if let Some(rel) = rel {
                    let status = if made { "added" } else { "modified" };
                    files.push(json!({"path": rel, "status": status}));
                }
            }
            let more = files.len() > MAX_FILES;
            files.truncate(MAX_FILES);
            ("copies", files, more)
        }
    };
    Ok(json!({"source": source, "git": git.is_some(), "files": files, "more": more}))
}

/// What one file of the list is: `{kind, diff}`. `kind` is `text` (`diff` holds the hunks),
/// `binary` or `large` (named, not shown) or `none` (no difference, or not a plain file).
/// `copy` is what the file was before the bot's first change, when one is kept (see
/// `Store::first_copy`).
pub fn read(root: &Path, path: &str, copy: Option<Option<Vec<u8>>>) -> Result<Value, Refusal> {
    let path = plain(path).ok_or_else(|| {
        (
            "bad_request",
            "that is not a path of a file in the bot's folder".to_owned(),
        )
    })?;
    let git = git_path();
    match &git {
        Some(git) if is_repo(root) => git_read(git, root, path),
        _ => match copy {
            Some(earlier) => copy_read(git.as_deref(), root, path, earlier),
            None => Err((
                "no_such_change",
                "Bate keeps no earlier version of that file".into(),
            )),
        },
    }
}

fn text(diff: String) -> Value {
    json!({"kind": "text", "diff": diff})
}

fn named(kind: &str) -> Value {
    json!({"kind": kind, "diff": ""})
}

/// The diff Git printed: its own words for a binary file are told apart here.
fn shown(diff: &[u8]) -> Value {
    let diff = String::from_utf8_lossy(diff).into_owned();
    if diff.lines().any(|l| l.starts_with("Binary files ")) {
        named("binary")
    } else if diff.is_empty() {
        named("none")
    } else {
        text(diff)
    }
}

/// The text of a file that can be shown as lines: UTF-8 with no NUL.
fn shown_as_text(bytes: &[u8]) -> Option<&str> {
    std::str::from_utf8(bytes)
        .ok()
        .filter(|text| !text.contains('\0'))
}

/// A whole file as one hunk: every line added (`+`) or removed (`-`).
fn whole(bytes: &[u8], sign: char) -> Value {
    let Some(body) = shown_as_text(bytes) else {
        return named("binary");
    };
    let n = body.lines().count();
    let (old, new) = if sign == '+' { (0, n) } else { (n, 0) };
    let mut diff = format!(
        "@@ -{},{old} +{},{new} @@\n",
        usize::from(old > 0),
        usize::from(new > 0)
    );
    for line in body.lines() {
        diff.push(sign);
        diff.push_str(line);
        diff.push('\n');
    }
    text(diff)
}

/// A file of the folder as it is now.
enum Now {
    /// There is none, or it is not a plain file (a link, a pipe), or it cannot be read.
    Missing,
    Large,
    Bytes(Vec<u8>),
}

/// Reads `path` (plain, relative) in `root` without following a link at any step.
fn now(root: &Path, path: &str) -> Now {
    let open = || -> io::Result<Option<File>> {
        let (name, folders) = path.rsplit_once('/').map_or((path, ""), |(a, b)| (b, a));
        let mut dir = Dir::open(root)?;
        for folder in folders.split('/').filter(|f| !f.is_empty()) {
            dir = dir.subdir(folder, false)?;
        }
        dir.read(name)
    };
    let Ok(Some(file)) = open() else {
        return Now::Missing;
    };
    let mut bytes = Vec::new();
    match file.take(MAX_SHOWN as u64 + 1).read_to_end(&mut bytes) {
        Ok(_) if bytes.len() > MAX_SHOWN => Now::Large,
        Ok(_) => Now::Bytes(bytes),
        Err(_) => Now::Missing,
    }
}

fn copy_read(
    git: Option<&Path>,
    root: &Path,
    path: &str,
    earlier: Option<Vec<u8>>,
) -> Result<Value, Refusal> {
    Ok(match (earlier, now(root, path)) {
        (_, Now::Large) => named("large"),
        (None, Now::Missing) => named("none"),
        (None, Now::Bytes(new)) => whole(&new, '+'),
        (Some(old), _) if old.len() > MAX_SHOWN => named("large"),
        (Some(old), Now::Missing) => whole(&old, '-'),
        (Some(old), Now::Bytes(new)) if old == new => named("none"),
        (Some(old), Now::Bytes(new))
            if shown_as_text(&old).is_none() || shown_as_text(&new).is_none() =>
        {
            named("binary")
        }
        (Some(old), Now::Bytes(new)) => {
            let git = git.ok_or((
                "no_git",
                "Git is not installed, so this change cannot be compared".to_owned(),
            ))?;
            compare(git, &old, &new)?
        }
    })
}

/// Git's diff of two texts, which it reads from two files of a private folder that is removed
/// after.
fn compare(git: &Path, old: &[u8], new: &[u8]) -> Result<Value, Refusal> {
    let dir = std::env::temp_dir().join(format!("bate-changes-{}", sys::random_hex(8)));
    let run = || -> Result<Value, Refusal> {
        sys::create_private_dir(&dir).map_err(failed)?;
        fs::write(dir.join("a"), old).map_err(failed)?;
        fs::write(dir.join("b"), new).map_err(failed)?;
        let mut cmd = git_command(git, &dir)?;
        cmd.args([
            "diff",
            "--no-index",
            "--no-ext-diff",
            "--no-textconv",
            "--",
            "a",
            "b",
        ]);
        let out = capture(cmd, MAX_SHOWN)?;
        // 1: they differ.
        match out.code {
            _ if out.cut => Ok(named("large")),
            Some(0 | 1) => Ok(shown(&out.bytes)),
            _ => Err(failed("git could not compare the two versions")),
        }
    };
    let result = run();
    let _ = fs::remove_dir_all(&dir);
    result
}

/// The Git of the system, if there is one. `/usr/bin/git` only starts the one of the developer
/// tools, which the sandbox does not let it do, so that one is named itself. On a Mac without the
/// tools it asks, on the person's screen, to install them: it is not run then.
fn git_path() -> Option<PathBuf> {
    let git = project_server::on_path_in(login_path::get(), "git")?;
    if git != Path::new("/usr/bin/git") {
        return Some(git);
    }
    let tools = Command::new("/usr/bin/xcode-select")
        .arg("-p")
        .stdin(Stdio::null())
        .output()
        .ok()
        .filter(|out| out.status.success())?;
    let tools = String::from_utf8(tools.stdout).ok()?;
    let own = Path::new(tools.trim_end()).join("usr/bin/git");
    own.is_file().then_some(own)
}

/// Whether `root` is a Git repository of its own: a real `.git` folder, not a link or a file that
/// names a folder elsewhere.
fn is_repo(root: &Path) -> bool {
    Dir::open(root)
        .and_then(|d| d.subdir(".git", false))
        .is_ok()
}

/// A `git` command in `root`, in the sandbox, with nothing of the user's or the system's
/// configuration and no way to ask anything, to fetch or to lock the repository.
fn git_command(git: &Path, root: &Path) -> Result<Command, Refusal> {
    let mut cmd = limit::look(git, root).map_err(failed)?;
    cmd.current_dir(root)
        .env("LC_ALL", "C")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .args(["--no-pager", "--literal-pathspecs"])
        .args(["-c", "core.fsmonitor=false", "-c", "core.quotepath=false"])
        .args(["-c", "core.hooksPath=/dev/null"]);
    Ok(cmd)
}

/// `git_command` for the repository `root`, whatever its own configuration says of where the
/// files are.
fn repo_command(git: &Path, root: &Path) -> Result<Command, Refusal> {
    let mut cmd = git_command(git, root)?;
    cmd.arg("--git-dir")
        .arg(root.join(".git"))
        .arg("--work-tree")
        .arg(root);
    Ok(cmd)
}

struct Out {
    bytes: Vec<u8>,
    /// There was more output than `cap`.
    cut: bool,
    code: Option<i32>,
}

/// Runs `cmd` to its end: at most `WAIT`, and at most `cap` bytes of its output are kept.
fn capture(mut cmd: Command, cap: usize) -> Result<Out, Refusal> {
    let (reader, writer) = io::pipe().map_err(failed)?;
    cmd.stdin(Stdio::null())
        .stdout(writer)
        .stderr(Stdio::null())
        .process_group(0);
    let mut child = {
        let _spawning = sys::SPAWN.lock().unwrap_or_else(|e| e.into_inner());
        cmd.spawn().map_err(failed)?
    };
    // Closes this side of the pipe, so the reader sees the end of the output.
    drop(cmd);
    let (done, got) = mpsc::channel();
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = reader.take(cap as u64 + 1).read_to_end(&mut bytes);
        let _ = done.send(bytes);
    });
    let started = Instant::now();
    let finished = got.recv_timeout(WAIT);
    let mut bytes = match finished {
        Ok(bytes) => bytes,
        Err(_) => {
            // SAFETY: a signal to the group of a child that is ours, not yet waited for.
            unsafe { libc::killpg(child.id() as i32, libc::SIGKILL) };
            let _ = child.wait();
            return Err(failed("git did not finish in 10 s"));
        }
    };
    let cut = bytes.len() > cap;
    let status = if cut {
        // SAFETY: a signal to the group of a child that is ours, not yet waited for.
        unsafe { libc::killpg(child.id() as i32, libc::SIGKILL) };
        child.wait().map_err(failed)?
    } else {
        loop {
            if let Some(status) = child.try_wait().map_err(failed)? {
                break status;
            }
            if started.elapsed() >= WAIT {
                // SAFETY: a signal to the group of a child that is ours, not yet waited for.
                unsafe { libc::killpg(child.id() as i32, libc::SIGKILL) };
                let _ = child.wait();
                return Err(failed("git did not finish in 10 s"));
            }
            thread::sleep(Duration::from_millis(5));
        }
    };
    bytes.truncate(cap);
    Ok(Out {
        bytes,
        cut,
        code: status.code(),
    })
}

/// Runs `git` in the repository `root`; an error when it fails.
fn git_run(git: &Path, root: &Path, args: &[&str], cap: usize) -> Result<Out, Refusal> {
    let mut cmd = repo_command(git, root)?;
    cmd.args(args);
    let out = capture(cmd, cap)?;
    if out.cut || out.code == Some(0) {
        Ok(out)
    } else {
        Err(failed(format!("`git {}` failed", args[0])))
    }
}

/// Refuses a repository that defines a filter: `git` would run the program it names on the bot's
/// files, which the bot may have named itself.
fn guard(git: &Path, root: &Path) -> Result<(), Refusal> {
    let names = git_run(git, root, &["config", "--list", "--name-only"], MAX_LIST)?;
    if names.cut {
        return Err((
            "git_refused",
            "this repository's git configuration is too large for Bate to check: look at its changes with git itself".into(),
        ));
    }
    if String::from_utf8_lossy(&names.bytes)
        .lines()
        .any(|name| name.starts_with("filter."))
    {
        return Err((
            "git_refused",
            "this repository defines a filter, which Bate does not run: look at its changes with git itself".into(),
        ));
    }
    Ok(())
}

/// `(files, more)`: the uncommitted changes of the repository, untracked files too.
fn git_list(git: &Path, root: &Path) -> Result<(Vec<Value>, bool), Refusal> {
    guard(git, root)?;
    let args = [
        "status",
        "--porcelain=v1",
        "-z",
        "--untracked-files=all",
        "--ignore-submodules=all",
        "--no-renames",
    ];
    let out = git_run(git, root, &args, MAX_LIST)?;
    let mut entries: Vec<&[u8]> = out.bytes.split(|b| *b == 0).collect();
    // The last entry of a cut list may be half of one.
    if out.cut {
        entries.pop();
    }
    let (mut files, mut more) = (Vec::new(), out.cut);
    for entry in entries.into_iter().filter(|e| e.len() > 3) {
        let (x, y) = (entry[0], entry[1]);
        let Some(path) = std::str::from_utf8(&entry[3..]).ok().and_then(plain) else {
            continue;
        };
        if files.len() == MAX_FILES {
            more = true;
            break;
        }
        let status = match (x, y) {
            (b'?', _) | (b'A', b'M' | b' ') => "added",
            (b'D', _) | (_, b'D') => "deleted",
            _ => "modified",
        };
        files.push(json!({"path": path, "status": status}));
    }
    // Git lists what it tracks before what it does not.
    files.sort_by(|a, b| a["path"].as_str().cmp(&b["path"].as_str()));
    Ok((files, more))
}

fn git_read(git: &Path, root: &Path, path: &str) -> Result<Value, Refusal> {
    guard(git, root)?;
    let base = match git_run(git, root, &["rev-parse", "--verify", "-q", "HEAD"], 256) {
        Ok(_) => "HEAD",
        Err(_) => EMPTY_TREE,
    };
    let args = [
        "diff",
        base,
        "--no-ext-diff",
        "--no-textconv",
        "--no-renames",
        "--ignore-submodules=all",
        "--",
        path,
    ];
    let out = git_run(git, root, &args, MAX_SHOWN)?;
    if out.cut {
        return Ok(named("large"));
    }
    if !out.bytes.is_empty() {
        return Ok(shown(&out.bytes));
    }
    // Not a change of a tracked file: maybe a file Git does not track yet, which has no diff.
    let args = ["ls-files", "--others", "--exclude-standard", "--", path];
    if git_run(git, root, &args, 4096)?.bytes.is_empty() {
        return Ok(named("none"));
    }
    Ok(match now(root, path) {
        Now::Bytes(bytes) => whole(&bytes, '+'),
        Now::Large => named("large"),
        Now::Missing => named("none"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_plain_relative_path_is_taken() {
        for good in ["a", "a/b.txt", "src/x y/z"] {
            assert_eq!(plain(good), Some(good));
        }
        for bad in [
            "",
            "/etc/passwd",
            "../a",
            "a/../b",
            "a//b",
            ".git/config",
            "a/.hidden",
            "a/",
        ] {
            assert_eq!(plain(bad), None, "{bad}");
        }
    }

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("bate-changes-{label}-{}", sys::random_hex(8)));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn git_setup(git: &Path, dir: &Path, args: &[&str]) {
        let status = Command::new(git)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .current_dir(dir)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?} failed");
    }

    /// A repository with one commit, and a program that leaves the file `marker` behind.
    fn repo_with_program(git: &Path, dir: &TempDir) -> (PathBuf, PathBuf) {
        use std::os::unix::fs::PermissionsExt;

        git_setup(git, &dir.0, &["init", "-q"]);
        fs::write(dir.0.join("a.txt"), "one\n").unwrap();
        fs::write(dir.0.join("b.txt"), "two\n").unwrap();
        git_setup(git, &dir.0, &["add", "."]);
        git_setup(
            git,
            &dir.0,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.com",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-q",
                "-m",
                "first",
            ],
        );
        fs::write(dir.0.join("b.txt"), "two\nthree\n").unwrap();
        let marker = dir.0.join(".git/ran");
        let program = dir.0.join(".git/program");
        let script = format!("#!/bin/sh\necho x > '{}'\n", marker.display());
        fs::write(&program, script).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        (program, marker)
    }

    #[test]
    fn looking_at_changes_runs_no_hook_of_the_repository() {
        let git = git_path().expect("git must be installed");
        let dir = TempDir::new("hook");
        let (program, marker) = repo_with_program(&git, &dir);
        let hooks = dir.0.join(".git/hooks");
        fs::create_dir_all(&hooks).unwrap();
        fs::rename(&program, hooks.join("post-index-change")).unwrap();
        // As it was, but with another date: Git then brings its index up to date.
        let old = std::time::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        let kept = File::options().write(true).open(dir.0.join("a.txt"));
        kept.unwrap().set_modified(old).unwrap();

        let listed = list(&dir.0, Vec::new()).unwrap();
        assert_eq!(
            listed["files"],
            json!([{"path": "b.txt", "status": "modified"}])
        );
        let shown = read(&dir.0, "b.txt", None).unwrap();
        assert!(shown["diff"].as_str().unwrap().contains("+three\n"));
        assert!(!marker.exists());

        // Git by itself does run it.
        git_setup(&git, &dir.0, &["diff", "HEAD"]);
        assert!(marker.exists());
    }

    #[test]
    fn looking_at_changes_fetches_no_missing_object() {
        let git = git_path().expect("git must be installed");
        let dir = TempDir::new("fetch");
        let (program, marker) = repo_with_program(&git, &dir);
        for (key, value) in [
            ("core.repositoryformatversion", "1"),
            ("extensions.partialClone", "origin"),
            ("remote.origin.promisor", "true"),
            ("remote.origin.url", dir.0.to_str().unwrap()),
            ("remote.origin.uploadpack", program.to_str().unwrap()),
        ] {
            git_setup(&git, &dir.0, &["config", key, value]);
        }
        let plain = |args: &[&str]| {
            Command::new(&git)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .current_dir(&dir.0)
                .args(args)
                .output()
                .unwrap()
        };
        let tree = String::from_utf8(plain(&["rev-parse", "HEAD^{tree}"]).stdout).unwrap();
        let (folder, file) = tree.trim().split_at(2);
        fs::remove_file(dir.0.join(".git/objects").join(folder).join(file)).unwrap();

        assert_eq!(list(&dir.0, Vec::new()).unwrap_err().0, "changes_failed");
        let refused = read(&dir.0, "b.txt", None).unwrap_err();
        assert_eq!(refused.0, "changes_failed");
        assert!(!marker.exists());

        // Git by itself does run it.
        plain(&["status"]);
        assert!(marker.exists());
    }

    #[test]
    fn a_large_git_config_hiding_a_filter_is_refused() {
        use std::fmt::Write;

        let git = git_path().expect("git must be installed");
        let dir = TempDir::new("filter-cap");
        git_setup(&git, &dir.0, &["init"]);
        let config_path = dir.0.join(".git/config");
        let mut cfg = fs::read_to_string(&config_path).unwrap();
        cfg.push_str("\n[dummy]\n");
        for i in 0..6_000 {
            let _ = writeln!(cfg, "\tkey{i:045} = 1");
        }
        cfg.push_str("[filter \"x\"]\n\tclean = false\n");
        fs::write(&config_path, cfg).unwrap();

        let err = list(&dir.0, Vec::new()).unwrap_err();
        assert_eq!(err.0, "git_refused");
        let err = read(&dir.0, "a.txt", None).unwrap_err();
        assert_eq!(err.0, "git_refused");
    }
}
