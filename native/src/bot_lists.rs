//! The bots whose conversations stand under them in the sidebar. A bot that is opened gets its
//! list, and keeps it when another one is opened and when Bate starts again, until the person
//! folds it: opening one never folds another, so no row moves away from under the pointer.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::app::App;

/// The file in `home` that keeps which they are.
fn file(home: &Path) -> PathBuf {
    home.join("open-lists.json")
}

fn load(home: &Path) -> BTreeSet<String> {
    std::fs::read_to_string(file(home))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn save(home: &Path, bots: &BTreeSet<String>) {
    // A store that cannot be written only means that they are not kept.
    if let Ok(text) = serde_json::to_string(bots)
        && std::fs::create_dir_all(home).is_ok()
    {
        let _ = std::fs::write(file(home), text);
    }
}

/// Takes up those kept in `home`, and keeps them there from now on.
pub fn keep_in(app: &mut App, home: PathBuf) {
    app.state.unfolded = load(&home);
    app.lists_home = Some(home);
}

/// Lists the conversations of `bot` under it, or no longer does.
pub fn set(app: &mut App, bot: &str, on: bool) {
    if app.state.unfolded.contains(bot) == on {
        return;
    }
    let requests = app.state.unfold(bot, on);
    app.send_all(requests);
    if let Some(home) = &app.lists_home {
        save(home, &app.state.unfolded);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_kept_is_there_after_a_restart_and_nothing_is_where_the_file_is_not_one() {
        let home = std::env::temp_dir().join(format!("bate-lists-{}", std::process::id()));
        assert!(load(&home).is_empty());
        let bots = BTreeSet::from(["b1".to_owned(), "b2".to_owned()]);
        save(&home, &bots);
        assert_eq!(load(&home), bots);
        std::fs::write(file(&home), "{").unwrap();
        assert!(load(&home).is_empty());
        std::fs::remove_dir_all(home).unwrap();
    }
}
