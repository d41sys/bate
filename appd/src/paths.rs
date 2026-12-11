//! Every on-disk location, rooted at `$APPD_HOME` or `~/Library/Application Support/Bate`.

use std::path::{Path, PathBuf};

pub use proto::paths::{helper_socket, home, run_dir, socket};

pub fn lock() -> PathBuf {
    run_dir().join("appd.lock")
}

pub fn db() -> PathBuf {
    home().join("app.db")
}

pub fn logs() -> PathBuf {
    home().join("logs")
}

/// A bot's folder: its engine's working directory.
pub fn bot_dir(bot: &str) -> PathBuf {
    home().join("bots").join(bot)
}

pub const PROJECTS: &str = "projects";

/// Folders the service makes for projects whose user chose none.
pub fn projects_dir() -> PathBuf {
    home().join(PROJECTS)
}

/// The `Bate.app` this service runs from, if it does. A debug build takes it from `$BATE_BUNDLE`
/// (a test cannot run from a real app).
pub fn bundle() -> Option<PathBuf> {
    #[cfg(debug_assertions)]
    if let Some(app) = std::env::var_os("BATE_BUNDLE").filter(|a| !a.is_empty()) {
        return Some(app.into());
    }
    proto::paths::bundle()
}

/// Whether `app` is in `/Applications` or the user's `~/Applications`: the places macOS lets an
/// app start itself at login from, and where an update may replace it.
pub fn in_applications(app: &Path) -> bool {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    in_applications_with_home(app, home.as_deref())
}

fn in_applications_with_home(app: &Path, home: Option<&Path>) -> bool {
    if !app.is_absolute() || app.file_name().is_none() {
        return false;
    }
    let Some(parent) = app.parent() else {
        return false;
    };
    if parent == Path::new("/Applications") {
        return true;
    }
    home.filter(|h| !h.as_os_str().is_empty() && h.is_absolute())
        .is_some_and(|h| parent == h.join("Applications"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_applications_accepts_system_and_user_applications_only() {
        let home = Some(Path::new("/Users/ada"));
        assert!(in_applications_with_home(
            Path::new("/Applications/Bate.app"),
            home
        ));
        assert!(in_applications_with_home(
            Path::new("/Applications/Bate.app"),
            None
        ));
        assert!(in_applications_with_home(
            Path::new("/Users/ada/Applications/Bate.app"),
            home
        ));
        assert!(!in_applications_with_home(
            Path::new("/Users/ada/Applications/Bate.app"),
            None
        ));
        assert!(!in_applications_with_home(
            Path::new("/Applications/.."),
            home
        ));
        assert!(!in_applications_with_home(
            Path::new("/Users/ada/Applications/.."),
            home
        ));
        assert!(!in_applications_with_home(
            Path::new("/Applications/."),
            home
        ));
        assert!(!in_applications_with_home(
            Path::new("/Applications/sub/Bate.app"),
            home
        ));
        assert!(!in_applications_with_home(
            Path::new("Applications/Bate.app"),
            Some(Path::new(""))
        ));
        assert!(!in_applications_with_home(
            Path::new("Applications/Bate.app"),
            Some(Path::new("relative/home"))
        ));
        assert!(!in_applications_with_home(
            Path::new("relative/home/Applications/Bate.app"),
            Some(Path::new("relative/home"))
        ));
        assert!(!in_applications_with_home(Path::new("/"), None));
    }
}
