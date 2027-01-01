//! Where the service keeps its data and its socket, for the service and the window alike:
//! `$APPD_HOME`, else `~/Library/Application Support/Bate`.

use std::ffi::{CStr, OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

pub fn home() -> PathBuf {
    let appd = std::env::var_os("APPD_HOME").filter(|v| !v.is_empty());
    let env_home = std::env::var_os("HOME").filter(|v| !v.is_empty());
    let pw = if appd.is_none() && env_home.is_none() {
        // SAFETY: `geteuid` has no preconditions.
        passwd_home(unsafe { libc::geteuid() })
    } else {
        None
    };
    resolve_home(appd, env_home, pw)
}

fn resolve_home(
    appd_home: Option<OsString>,
    env_home: Option<OsString>,
    passwd_home: Option<PathBuf>,
) -> PathBuf {
    if let Some(dir) = appd_home.filter(|v| !v.is_empty()) {
        return PathBuf::from(dir);
    }
    let user_home = env_home
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| passwd_home.filter(|p| !p.as_os_str().is_empty()))
        .unwrap_or_else(|| {
            // SAFETY: `geteuid` has no preconditions.
            let uid = unsafe { libc::geteuid() };
            std::env::temp_dir().join(format!("bate-{uid}"))
        });
    default_home(&user_home)
}

fn passwd_home(uid: libc::uid_t) -> Option<PathBuf> {
    // SAFETY: `libc::passwd` is a plain C struct populated by `getpwuid_r`.
    let mut pwd: libc::passwd = unsafe { std::mem::zeroed() };
    let mut buf = vec![0u8; 4096];
    let mut result: *mut libc::passwd = std::ptr::null_mut();
    loop {
        // SAFETY: `pwd`, `buf`, and `result` are valid writable buffers for `getpwuid_r`.
        let rc = unsafe {
            libc::getpwuid_r(
                uid,
                &mut pwd,
                buf.as_mut_ptr().cast(),
                buf.len(),
                &mut result,
            )
        };
        if rc == libc::ERANGE && buf.len() < 64 * 1024 {
            buf.resize(buf.len() * 2, 0);
            continue;
        }
        if rc != 0 || result.is_null() || pwd.pw_dir.is_null() {
            return None;
        }
        // SAFETY: `getpwuid_r` populated `pwd.pw_dir` as a NUL-terminated string backed by `buf`.
        let bytes = unsafe { CStr::from_ptr(pwd.pw_dir) }.to_bytes();
        return (!bytes.is_empty()).then(|| PathBuf::from(OsStr::from_bytes(bytes)));
    }
}

pub fn default_home(user_home: &Path) -> PathBuf {
    user_home.join("Library/Application Support/Bate")
}

/// Holds the socket and the instance lock; mode 0700.
pub fn run_dir() -> PathBuf {
    home().join("run")
}

/// In the home: a link per bot in a project, named for the bot, to the project's folder.
pub const WORK: &str = "work";

/// The environment variable that tells a confined engine the person's home folder: its own
/// `HOME` is the bot's folder.
pub const PERSON_HOME: &str = "BATE_PERSON_HOME";

/// Where windows connect to the service.
pub fn socket() -> PathBuf {
    run_dir().join("appd.sock")
}

/// Where the helper app connects to the service.
pub fn helper_socket() -> PathBuf {
    run_dir().join("helper.sock")
}

/// The `.app` this program runs from (it is in the app's `Contents/MacOS`), if it runs from one.
pub fn bundle() -> Option<PathBuf> {
    bundle_of(&std::env::current_exe().ok()?)
}

fn bundle_of(exe: &Path) -> Option<PathBuf> {
    let app = exe.parent()?.parent()?.parent()?;
    let in_place = exe.parent()?.ends_with("Contents/MacOS") && app.extension()? == "app";
    in_place.then(|| app.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_in_contents_macos_of_an_app_is_bundled() {
        let of = |p: &str| bundle_of(Path::new(p));
        assert_eq!(
            of("/Applications/Bate.app/Contents/MacOS/appd"),
            Some("/Applications/Bate.app".into())
        );
        assert_eq!(of("/x/target/release/appd"), None);
        assert_eq!(of("/x/Bate.app/Contents/Resources/appd"), None);
        assert_eq!(of("/x/Bate/Contents/MacOS/appd"), None);
        assert_eq!(of("appd"), None);
    }

    #[test]
    fn home_prefers_appd_home_then_env_home_then_passwd_and_never_uses_bare_tmp() {
        assert_eq!(
            resolve_home(
                Some("/custom/bate".into()),
                Some("/Users/ada".into()),
                Some(PathBuf::from("/var/ada")),
            ),
            PathBuf::from("/custom/bate")
        );
        assert_eq!(
            resolve_home(
                Some("".into()),
                Some("/Users/ada".into()),
                Some(PathBuf::from("/var/ada")),
            ),
            default_home(Path::new("/Users/ada"))
        );
        assert_eq!(
            resolve_home(None, Some("".into()), Some(PathBuf::from("/var/ada"))),
            default_home(Path::new("/var/ada"))
        );
        let fallback = resolve_home(None, None, None);
        // SAFETY: `geteuid` has no preconditions.
        let uid = unsafe { libc::geteuid() };
        assert_eq!(
            fallback,
            default_home(&std::env::temp_dir().join(format!("bate-{uid}")))
        );
        assert_ne!(fallback, default_home(Path::new("/tmp")));
        assert!(passwd_home(0).is_some_and(|p| p.is_absolute()));
    }
}
