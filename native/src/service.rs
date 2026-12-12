//! Starts the service with the app. From `Bate.app` the app's own `appd` is asked to register
//! itself as the app's login item (`appd launch`); macOS may want the user's approval first, and
//! a failure has a reason, so the window is given a note to show while the service is not there.
//! Both windows (the web-view one, `window`, and the native one) start it this way.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::thread;

/// The app whose service is to be started: the `.app` this program is in, unless a custom data
/// folder is set (a dev or test run: its service is started by hand). `None`: nothing to start.
pub fn bundle() -> Option<PathBuf> {
    let custom_home = std::env::var_os("APPD_HOME").is_some_and(|h| !h.is_empty());
    proto::paths::bundle().filter(|_| !custom_home)
}

/// Runs `appd launch` of the app this program is in, if it is in one, on a thread of its own;
/// `done` is told, on that thread, what the user must read once it is over (see [`note_of`]).
pub fn start(done: impl FnOnce(Option<String>) + Send + 'static) {
    if let Some(app) = bundle() {
        start_in(app, done);
    }
}

/// [`start`] for the app at `app`.
pub fn start_in(app: PathBuf, done: impl FnOnce(Option<String>) + Send + 'static) {
    thread::spawn(move || done(launch(&app)));
}

/// What `appd launch` of `app` said that the user must read: `None` when the service is
/// registered.
pub fn launch(app: &Path) -> Option<String> {
    let out = Command::new(app.join("Contents/MacOS/appd"))
        .arg("launch")
        .stdin(Stdio::null())
        .output();
    match out {
        Ok(out) => note_of(&out),
        Err(e) => Some(format!("Bate's service could not be started: {e}")),
    }
}

/// The note for the window: the approval `appd launch` asks for, or why it failed. `None`: the
/// service is registered.
pub fn note_of(out: &Output) -> Option<String> {
    let stdout = String::from_utf8_lossy(&out.stdout);
    let first = stdout.lines().next().unwrap_or_default();
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let why = stderr
            .lines()
            .rev()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("it stopped without a reason");
        return Some(format!("Bate's service could not be started: {why}"));
    }
    first
        .strip_prefix("requires approval: ")
        .map(|what| format!("macOS needs your approval: {what}."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::process::ExitStatusExt;
    use std::process::ExitStatus;

    fn out(code: i32, stdout: &str, stderr: &str) -> Output {
        Output {
            status: ExitStatus::from_raw(code << 8),
            stdout: stdout.into(),
            stderr: stderr.into(),
        }
    }

    #[test]
    fn the_user_is_told_of_an_approval_or_a_failure_and_of_nothing_else() {
        assert_eq!(note_of(&out(0, "enabled\n", "")), None);
        assert_eq!(
            note_of(&out(
                0,
                "requires approval: switch on Bate in Login Items\n",
                ""
            )),
            Some("macOS needs your approval: switch on Bate in Login Items.".into())
        );
        let failed = note_of(&out(1, "", "log line\nappd: move it to /Applications\n")).unwrap();
        assert!(
            failed.ends_with("appd: move it to /Applications"),
            "{failed}"
        );
    }

    #[test]
    fn a_failure_ignores_trailing_blank_lines_and_falls_back_when_stderr_is_blank() {
        assert_eq!(
            note_of(&out(1, "", "first\n  real cause  \n   \n\t\n")),
            Some("Bate's service could not be started: real cause".into())
        );
        assert_eq!(
            note_of(&out(1, "", "  \n\t\n")),
            Some("Bate's service could not be started: it stopped without a reason".into())
        );
        assert_eq!(
            note_of(&out(1, "", "")),
            Some("Bate's service could not be started: it stopped without a reason".into())
        );
    }

    #[test]
    fn launch_disconnects_stdin_and_reports_last_non_blank_stderr_line() {
        use std::os::unix::fs::PermissionsExt;

        struct Folder(PathBuf);
        impl Drop for Folder {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        let folder = Folder(
            std::env::temp_dir().join(format!("bate-service-launch-{}", std::process::id())),
        );
        let macos = folder.0.join("Contents/MacOS");
        std::fs::create_dir_all(&macos).unwrap();
        let bin = macos.join("appd");
        std::fs::write(
            &bin,
            "#!/bin/sh\ncat >/dev/null\necho \"cannot launch\" >&2\necho \"   \" >&2\nexit 1\n",
        )
        .unwrap();
        let mut perms = std::fs::metadata(&bin).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&bin, perms).unwrap();

        assert_eq!(
            launch(&folder.0),
            Some("Bate's service could not be started: cannot launch".into())
        );
    }
}
