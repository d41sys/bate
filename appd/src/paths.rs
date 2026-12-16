//! Every on-disk location, rooted at `$APPD_HOME` or `~/Library/Application Support/Bate`.

use std::path::{Component, Path, PathBuf};

pub use proto::paths::{helper_socket, home, run_dir, socket};

pub const BROWSERS: &str = "browsers";

/// Root directory containing all per-bot browser profiles under `home`.
pub fn browsers_dir_in(home: &Path) -> PathBuf {
    home.join(BROWSERS)
}

/// Validates a bot ID for browser profile directory naming and confinement.
///
/// Rejects empty IDs, parent traversal (`..`), the `<bot>--<slug>` separator (`--`),
/// control characters, path separators, and anything other than a single normal path component.
pub fn valid_browser_bot_id(bot: &str) -> bool {
    if bot.is_empty()
        || bot.contains("..")
        || bot.contains("--")
        || bot
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\'))
    {
        return false;
    }
    let mut bot_parts = Path::new(bot).components();
    matches!(bot_parts.next(), Some(Component::Normal(_))) && bot_parts.next().is_none()
}

/// Resolves a bot's named browser profile directory strictly inside `<home>/browsers`.
///
/// The `"default"` profile maps to `<home>/browsers/<bot>` for backward compatibility with
/// existing sessions. Any other validated profile maps to `<home>/browsers/<bot>--<profile>`.
pub fn browser_profile_dir(home: &Path, bot: &str, profile: &str) -> Result<PathBuf, String> {
    if !valid_browser_bot_id(bot) {
        return Err("invalid bot id for browser profile path".into());
    }
    let slug = proto::browser::normalize_profile(profile)?;
    let base = browsers_dir_in(home);
    let leaf = if slug == proto::browser::DEFAULT_PROFILE {
        bot.to_owned()
    } else {
        format!("{bot}--{slug}")
    };
    let candidate = base.join(&leaf);
    if !is_direct_child(&base, &candidate) {
        return Err("browser profile path escapes browsers directory".into());
    }
    Ok(candidate)
}

/// Verifies `candidate` is a single normal path component directly under `base`.
pub fn is_direct_child(base: &Path, candidate: &Path) -> bool {
    let Ok(rel) = candidate.strip_prefix(base) else {
        return false;
    };
    let mut parts = rel.components();
    matches!(parts.next(), Some(Component::Normal(_)))
        && parts.next().is_none()
        && candidate.parent() == Some(base)
}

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

    #[test]
    fn browser_profile_paths_are_strictly_confined_under_browsers() {
        let home = Path::new("/tmp/bate-home");
        assert_eq!(
            browser_profile_dir(home, "a1b2c3d4", "default"),
            Ok(home.join("browsers/a1b2c3d4"))
        );
        assert_eq!(
            browser_profile_dir(home, "a1b2c3d4", "Default"),
            Ok(home.join("browsers/a1b2c3d4"))
        );
        assert_eq!(
            browser_profile_dir(home, "a1b2c3d4", "Work"),
            Ok(home.join("browsers/a1b2c3d4--work"))
        );
        assert_eq!(
            browser_profile_dir(home, "a1b2c3d4", "client_1-a"),
            Ok(home.join("browsers/a1b2c3d4--client_1-a"))
        );
        for bad_profile in ["", "../escape", "a/b", "a\\b", "a\0b", "work\n", "..", "."] {
            assert!(
                browser_profile_dir(home, "a1b2c3d4", bad_profile).is_err(),
                "{bad_profile:?}"
            );
        }
        for bad_bot in [
            "",
            "..",
            "../escape",
            "a/b",
            "a\\b",
            "a\0b",
            "bot\n",
            "a--work",
            "--",
        ] {
            assert!(
                browser_profile_dir(home, bad_bot, "work").is_err(),
                "{bad_bot:?}"
            );
            assert!(
                browser_profile_dir(home, bad_bot, "default").is_err(),
                "{bad_bot:?}"
            );
        }
    }
}
