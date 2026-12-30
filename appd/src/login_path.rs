//! The `PATH` an installed agent is looked up and started with: the service's own folders, then
//! those its user's login shell adds, then `~/.local/bin`, then the folder of the adapters Bate
//! installed itself (so a copy the user has on their own `PATH` wins). Under launchd the service has only the system's; a program a
//! Node version manager or `~/.local/bin` provides (and the `node` it runs on) is on the shell's.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Read};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{OnceLock, mpsc};
use std::time::Duration;
use std::{env, thread};

use crate::sys::{self, log};

/// How long the shell may take: a login shell runs the user's rc files, which may wait for anything.
const WAIT: Duration = Duration::from_secs(5);
/// How long it may take when it is asked again, with nobody waiting for the answer.
const WAIT_AGAIN: Duration = Duration::from_secs(120);
/// Rc files may print what they like: the answer is what lies between these.
const BEGIN: &str = "bate-path-begin:";
const END: &str = ":bate-path-end";
/// The most output read from the shell.
const MAX_OUTPUT: usize = 1 << 16;

static COMBINED: OnceLock<OsString> = OnceLock::new();
/// What a shell that did not answer in time said when it was asked again; it takes the place of
/// `COMBINED`.
static LATER: OnceLock<OsString> = OnceLock::new();
static WARMING: AtomicBool = AtomicBool::new(false);
/// See [`keep_in`].
static LAST_SAID: OnceLock<PathBuf> = OnceLock::new();
/// The folders the person's own Terminal looks in, as far as the shell said; unset where it did
/// not.
static SHELL_OWN: OnceLock<OsString> = OnceLock::new();

/// The combined `PATH`, read from the shell once per run, at the first call. That call waits for
/// the shell (up to `WAIT`): the caller must not be the thread that answers requests, unless a
/// call on a thread of its own has made the answer ready. A shell that is slower is asked again
/// in the background, and its folders are there from then on.
pub fn get() -> &'static OsStr {
    let first = COMBINED.get_or_init(combined);
    LATER.get().unwrap_or(first).as_os_str()
}

/// Returns the combined `PATH` if it has already been warmed, without spawning a login shell.
pub fn try_get() -> Option<&'static OsStr> {
    COMBINED.get().map(|_| get())
}

/// Returns the warmed combined `PATH` immediately if available; otherwise returns the current
/// process `PATH` plus Bate's adapter bin directory and triggers at most one background warm
/// thread so callers on `Core::run` never block on a login shell.
pub fn current_nonblocking() -> OsString {
    if let Some(ready) = try_get() {
        return ready.to_os_string();
    }
    if WARMING
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
    {
        let _ = thread::Builder::new()
            .name("login-path-warm".into())
            .spawn(|| {
                let _ = COMBINED.get_or_init(combined);
            });
    }
    let own = join(&env::var_os("PATH").unwrap_or_default(), &last_said());
    let own = join(&own, local_bin().as_os_str());
    fallback_path(Some(&own), &crate::adapters::bin_dir())
}

/// Has the shell's last answer kept in `file`, for a start at which it is slow: launchd starts
/// the service while the Mac is still busy, and a message may be waiting by then. Only the
/// service that owns the home calls this; without it nothing is read or written.
pub fn keep_in(file: PathBuf) {
    let _ = LAST_SAID.set(file);
}

/// What the shell said the last time it answered; empty where it never did.
fn last_said() -> OsString {
    let kept = LAST_SAID.get().and_then(|file| fs::read(file).ok());
    OsString::from_vec(kept.unwrap_or_default())
}

/// What the person types in Terminal to run the `claude` found at `claude`: its name, or its
/// place where their shell was not seen to look in the folder the installer put it in. Call
/// after [`get`].
pub fn typed_claude(claude: Option<&Path>) -> &'static str {
    let local = local_bin();
    let on_shell = SHELL_OWN
        .get()
        .is_some_and(|path| env::split_paths(path).any(|dir| dir == local));
    if !on_shell && claude.and_then(Path::parent) == Some(local.as_path()) {
        "~/.local/bin/claude"
    } else {
        "claude"
    }
}

/// Where Anthropic's installer puts `claude`, without adding it to the shell's `PATH`; looked in
/// after the shell's own folders.
fn local_bin() -> PathBuf {
    let home = env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    home.join(".local/bin")
}

fn fallback_path(own: Option<&OsStr>, bin_dir: &Path) -> OsString {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(own) = own {
        for dir in env::split_paths(own) {
            if dir.is_absolute() && !dirs.contains(&dir) {
                dirs.push(dir);
            }
        }
    }
    if !bin_dir.as_os_str().is_empty() && !dirs.contains(&bin_dir.to_path_buf()) {
        dirs.push(bin_dir.to_path_buf());
    }
    env::join_paths(dirs).unwrap_or_else(|_| own.unwrap_or_default().to_os_string())
}

/// Returns true when `bin` is a plain executable file on `path_env` (`is_file()` and any
/// execute bit `0o111` set). Rejects empty or path-like names defensively.
pub fn is_executable_on_path(bin: &str, path_env: Option<&OsStr>) -> bool {
    if bin.is_empty() || bin.contains('/') || bin.contains('\\') || bin.contains("..") || bin == "."
    {
        return false;
    }
    let Some(path_env) = path_env else {
        return false;
    };
    for dir in env::split_paths(path_env) {
        if !dir.is_absolute() {
            continue;
        }
        let candidate = dir.join(bin);
        if fs::metadata(&candidate)
            .is_ok_and(|m| m.is_file() && (m.permissions().mode() & 0o111) != 0)
        {
            return true;
        }
    }
    false
}

fn combined() -> OsString {
    with_bates_folders(&login_paths(WAIT).unwrap_or_else(|own| {
        let _ = thread::Builder::new()
            .name("login-path-again".into())
            .spawn(|| {
                if let Ok(all) = login_paths(WAIT_AGAIN) {
                    let _ = LATER.set(with_bates_folders(&all));
                }
            });
        own
    }))
}

fn with_bates_folders(paths: &OsStr) -> OsString {
    let all = join(paths, local_bin().as_os_str());
    let mut dirs: Vec<PathBuf> = env::split_paths(&all).filter(|d| d.is_absolute()).collect();
    dirs.push(crate::adapters::bin_dir());
    env::join_paths(dirs).unwrap_or(all)
}

/// `Err`: the service's own folders and those the shell said last, since it did not answer.
fn login_paths(wait: Duration) -> Result<OsString, OsString> {
    let own = join(&env::var_os("PATH").unwrap_or_default(), OsStr::new(""));
    let count = |p: &OsStr| env::split_paths(p).filter(|d| d.is_absolute()).count();
    match from_shell(wait) {
        Ok(shell) => {
            let _ = SHELL_OWN.set(shell.clone());
            if last_said() != shell
                && let Some(file) = LAST_SAID.get()
                && let Err(e) = sys::write_private_atomic(file, shell.as_bytes())
            {
                log!("login shell PATH not kept: {e}");
            }
            let all = join(&own, &shell);
            let own_count = count(&own);
            log!(
                "login shell PATH read: {} folders, {} added to the service's {}",
                count(&shell),
                count(&all).saturating_sub(own_count),
                own_count
            );
            Ok(all)
        }
        Err(why) => {
            let last = last_said();
            let with = if last.is_empty() {
                ""
            } else {
                ", with what the shell said last"
            };
            log!("login shell PATH not read ({why}): the service's own is used{with}");
            Err(join(&own, &last))
        }
    }
}

/// The service's folders first, then the shell's that are not among them. A folder that is not
/// absolute is dropped from both: it would mean the working folder of whoever uses the `PATH`.
fn join(own: &OsStr, shell: &OsStr) -> OsString {
    let mut dirs: Vec<PathBuf> = Vec::new();
    for dir in env::split_paths(own).chain(env::split_paths(shell)) {
        if dir.is_absolute() && !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    env::join_paths(dirs).unwrap_or_default()
}

/// The program and arguments that ask `shell` for its login `PATH`. Non-absolute `$SHELL` and
/// csh-family shells fall back to `/bin/zsh`, which macOS always ships; `fish` uses `string join`
/// because double-quoted `$PATH` would cartesian-expand there.
fn shell_command(shell: &Path) -> (PathBuf, Vec<String>) {
    let posix = |program: PathBuf| {
        (
            program,
            vec![
                "-l".to_owned(),
                "-i".to_owned(),
                "-c".to_owned(),
                format!("printf '%s' \"{BEGIN}$PATH{END}\""),
            ],
        )
    };
    if !shell.is_absolute() {
        return posix(PathBuf::from("/bin/zsh"));
    }
    match shell.file_name().and_then(OsStr::to_str) {
        Some("fish") => (
            shell.to_path_buf(),
            vec![
                "-l".to_owned(),
                "-i".to_owned(),
                "-c".to_owned(),
                format!("printf '%s' \"{BEGIN}$(string join : -- $PATH){END}\""),
            ],
        ),
        Some("tcsh" | "csh") => posix(PathBuf::from("/bin/zsh")),
        _ => posix(shell.to_path_buf()),
    }
}

/// What the user's login shell has as `PATH`.
fn from_shell(wait: Duration) -> Result<OsString, String> {
    let shell = env::var_os("SHELL").map(PathBuf::from).unwrap_or_default();
    read_shell_path(&shell, wait)
}

fn read_shell_path(shell: &Path, wait: Duration) -> Result<OsString, String> {
    let (program, args) = shell_command(shell);
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // SAFETY: `setsid` only; a session of its own has no terminal for an interactive shell to
    // wait on, and one signal to the group ends whatever the rc files started.
    unsafe {
        command.pre_exec(|| {
            libc::setsid();
            Ok(())
        })
    };
    let mut child = {
        let _spawning = sys::SPAWN.lock().unwrap_or_else(|e| e.into_inner());
        command.spawn().map_err(|e| format!("cannot start: {e}"))?
    };
    let mut stdout = child.stdout.take().expect("stdout is piped");
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut out = Vec::new();
        let mut chunk = [0u8; 1024];
        while out.len() < MAX_OUTPUT {
            let limit = (MAX_OUTPUT - out.len()).min(chunk.len());
            match stdout.read(&mut chunk[..limit]) {
                Ok(0) => break,
                Ok(n) => {
                    out.extend_from_slice(&chunk[..n]);
                    if between(&String::from_utf8_lossy(&out)).is_some() {
                        break;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
        let _ = tx.send(out);
    });
    let out = rx.recv_timeout(wait);
    // Signal the entire process group unconditionally before reaping `child`: while `child` is not
    // yet reaped, its PID/PGID cannot be reused, and any background grandchild holding stdout open
    // after the shell exits is still killed.
    if let Ok(pgid) = libc::pid_t::try_from(child.id())
        && pgid > 0
    {
        // SAFETY: `child` has not been reaped yet, so `pgid` is still its own PGID from `setsid`.
        unsafe { libc::killpg(pgid, libc::SIGKILL) };
    }
    let _ = child.kill();
    let _ = child.wait();
    let out = out.map_err(|_| format!("no answer in {} s", wait.as_secs()))?;
    between(&String::from_utf8_lossy(&out))
        .filter(|path| !path.is_empty())
        .map(OsString::from)
        .ok_or_else(|| "empty answer".into())
}

/// The text between the last `BEGIN` and the `END` after it.
fn between(text: &str) -> Option<&str> {
    let from = text.rfind(BEGIN)? + BEGIN.len();
    let len = text[from..].find(END)?;
    Some(&text[from..from + len])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_answer_is_what_lies_between_the_markers() {
        assert_eq!(
            between("hello\nbate-path-begin:/a:/b:bate-path-end\nbye"),
            Some("/a:/b")
        );
        assert_eq!(between("noise only"), None);
        assert_eq!(between("bate-path-begin:/a"), None);
    }

    #[test]
    fn the_services_folders_stay_in_front() {
        let all = join(OsStr::new("/x:/y"), OsStr::new("/h/bin:/y:rel:/x:/z"));
        assert_eq!(all, OsString::from("/x:/y:/h/bin:/z"));
    }

    #[test]
    fn join_strips_empty_relative_and_duplicate_own_entries() {
        let all = join(
            OsStr::new(":/x:.:rel:/y:/x:"),
            OsStr::new("/h/bin::/y:./local:/x:/z"),
        );
        assert_eq!(all, OsString::from("/x:/y:/h/bin:/z"));
        assert_eq!(join(OsStr::new(":."), OsStr::new("")), OsString::from(""));
    }

    #[test]
    fn shell_command_handles_posix_fish_tcsh_and_relative_shells() {
        let (prog, args) = shell_command(Path::new("/bin/zsh"));
        assert_eq!(prog, PathBuf::from("/bin/zsh"));
        assert_eq!(args[..3], ["-l", "-i", "-c"]);
        assert_eq!(
            args[3],
            "printf '%s' \"bate-path-begin:$PATH:bate-path-end\""
        );

        let (prog, args) = shell_command(Path::new("/bin/bash"));
        assert_eq!(prog, PathBuf::from("/bin/bash"));
        assert_eq!(
            args[3],
            "printf '%s' \"bate-path-begin:$PATH:bate-path-end\""
        );

        let (prog, args) = shell_command(Path::new("/opt/homebrew/bin/fish"));
        assert_eq!(prog, PathBuf::from("/opt/homebrew/bin/fish"));
        assert_eq!(args[..3], ["-l", "-i", "-c"]);
        assert_eq!(
            args[3],
            "printf '%s' \"bate-path-begin:$(string join : -- $PATH):bate-path-end\""
        );

        for fallback in ["/bin/tcsh", "/bin/csh", "zsh", "./fake-shell", ""] {
            let (prog, args) = shell_command(Path::new(fallback));
            assert_eq!(prog, PathBuf::from("/bin/zsh"), "{fallback}");
            assert_eq!(
                args[3],
                "printf '%s' \"bate-path-begin:$PATH:bate-path-end\""
            );
        }
    }

    #[test]
    fn background_child_holding_stdout_does_not_delay_shell_path() {
        use std::time::Instant;

        let dir = env::temp_dir().join(format!("bate-login-path-test-{}", sys::random_hex(8)));
        fs::create_dir_all(&dir).unwrap();
        let script = dir.join("fake-shell");
        fs::write(
            &script,
            "#!/bin/sh\n/bin/sleep 60 &\nprintf 'bate-path-begin:/opt/tools:/usr/local/bin:bate-path-end'\n",
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();

        let started = Instant::now();
        let got = read_shell_path(&script, Duration::from_secs(5));
        let elapsed = started.elapsed();
        let _ = fs::remove_dir_all(&dir);

        assert_eq!(got, Ok(OsString::from("/opt/tools:/usr/local/bin")));
        assert!(elapsed < Duration::from_secs(1), "took {elapsed:?}");
    }

    #[test]
    fn fallback_path_appends_adapter_bin_dir_and_deduplicates() {
        let out = fallback_path(
            Some(OsStr::new("/usr/bin:rel:/usr/local/bin:/usr/bin")),
            Path::new("/opt/bate/agents/.bin"),
        );
        assert_eq!(
            out,
            OsString::from("/usr/bin:/usr/local/bin:/opt/bate/agents/.bin")
        );
        let dedup = fallback_path(
            Some(OsStr::new("/opt/bate/agents/.bin:/usr/bin")),
            Path::new("/opt/bate/agents/.bin"),
        );
        assert_eq!(dedup, OsString::from("/opt/bate/agents/.bin:/usr/bin"));
    }
}
