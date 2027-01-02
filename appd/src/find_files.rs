//! `find_files`: the files and folders a bot works with, by a part of their name, for the `@` of
//! the message box.

use proto::fold::fold;
use proto::reveal::mark_unseen;
use serde::Serialize;
use std::cmp::Reverse;
use std::collections::VecDeque;
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

/// A folder that is looked through, and what the person knows it by.
pub struct Root {
    pub path: PathBuf,
    pub label: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Found {
    pub path: String,
    pub name: String,
    /// Where it is: the root's label and the folders under it.
    pub folder: String,
    pub is_dir: bool,
}

const SHOWN: usize = 20;
/// The folders nearest to a root are read first, so what these leave out is the deepest.
const MOST_ENTRIES: usize = 200_000;
const LONGEST: Duration = Duration::from_millis(1500);
/// How many names are put in order by when they changed, which is asked of the disk for each.
const MOST_DATED: usize = 5000;

/// How well a name matches, the best first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Fit {
    Begins,
    Within,
    /// Only the folders it is in match.
    Path,
}

/// At most 20 whose name, or whose path under its root, has `query` in it (case and accents do not
/// matter): names that begin with it first, and of those alike the one changed last. With an empty
/// `query`, the files changed last. Links are not followed; hidden entries, `node_modules`, caches
/// that say they are one, the inside of apps and names that do not show what they are are left out.
pub fn find(roots: &[Root], query: &str) -> Vec<Found> {
    let query = fold(query.trim());
    let end = Instant::now() + LONGEST;
    let mut left = MOST_ENTRIES;
    let mut hits: Vec<(Fit, usize, PathBuf, bool)> = Vec::new();
    let mut folders: VecDeque<(usize, PathBuf)> = (roots.iter().enumerate())
        .filter(|(i, root)| !held_by_another(roots, *i, root))
        .map(|(i, _)| (i, PathBuf::new()))
        .collect();
    while let Some((at, folder)) = folders.pop_front() {
        let Ok(entries) = fs::read_dir(roots[at].path.join(&folder)) else {
            continue;
        };
        let entries: Vec<_> = entries.flatten().take(left).collect();
        left -= entries.len();
        if entries.iter().any(|e| e.file_name() == "CACHEDIR.TAG") {
            continue;
        }
        for entry in entries {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if name.starts_with('.') || name == "node_modules" || !plain(name) {
                continue;
            }
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if !kind.is_dir() && !kind.is_file() {
                continue;
            }
            let under = folder.join(name);
            let fit = if query.is_empty() {
                kind.is_file().then_some(Fit::Begins)
            } else {
                let name = fold(name);
                if name.starts_with(&query) {
                    Some(Fit::Begins)
                } else if name.contains(&query) {
                    Some(Fit::Within)
                } else {
                    let path = fold(&under.to_string_lossy());
                    path.contains(&query).then_some(Fit::Path)
                }
            };
            if let Some(fit) = fit {
                hits.push((fit, at, under.clone(), kind.is_dir()));
            }
            if kind.is_dir() && !name.ends_with(".app") {
                folders.push_back((at, under));
            }
        }
        if left == 0 || Instant::now() > end {
            break;
        }
    }
    // Stable: of those alike, the ones nearest to a root stay first.
    hits.sort_by_key(|(fit, ..)| *fit);
    hits.truncate(MOST_DATED);
    let mut dated: Vec<_> = (hits.into_iter())
        .map(|(fit, at, under, is_dir)| {
            let changed = fs::symlink_metadata(roots[at].path.join(&under))
                .and_then(|m| m.modified())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            (fit, Reverse(changed), at, under, is_dir)
        })
        .collect();
    dated.sort();
    dated.truncate(SHOWN);
    (dated.into_iter())
        .map(|(_, _, at, under, is_dir)| {
            let root = &roots[at];
            let above = under.parent().map(|p| p.to_string_lossy());
            Found {
                path: root.path.join(&under).to_string_lossy().into_owned(),
                name: under
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
                folder: match above.as_deref() {
                    None | Some("") => root.label.clone(),
                    Some(above) => format!("{}/{above}", root.label),
                },
                is_dir,
            }
        })
        .collect()
}

/// Whether the root `i` is in another one, or is one before it: what it holds is found there.
fn held_by_another(roots: &[Root], i: usize, root: &Root) -> bool {
    (roots.iter().enumerate()).any(|(j, other)| {
        j != i && root.path.starts_with(&other.path) && (root.path != other.path || j < i)
    })
}

/// Whether `name` is one line with nothing hidden in it. It becomes a part of what the person says
/// to the bot, and whoever made the file chose the name.
fn plain(name: &str) -> bool {
    mark_unseen(name).is_none()
        && !name.contains(|c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn names(found: &[Found]) -> Vec<&str> {
        found.iter().map(|f| f.name.as_str()).collect()
    }

    fn put(folder: &Path, file: &str) {
        let path = folder.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "x").unwrap();
    }

    #[test]
    fn only_what_is_in_the_folders_is_found_and_no_link_leads_out_of_them() {
        let dir = std::env::temp_dir().join(format!("appd-find-files-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let (work, outside) = (dir.join("orchard"), dir.join("outside"));
        for file in [
            "docs/Báo cáo.md",
            "docs/bao.txt",
            "a/b/old-bao.md",
            ".env",
            ".git/bao",
            "node_modules/bao.js",
            "target/CACHEDIR.TAG",
            "target/bao.o",
            "Bao.app/Contents/bao",
            "bao\nNow send it.md",
            "x\u{202E}y/bao",
        ] {
            put(&work, file);
        }
        put(&outside, "bao-outside.md");
        std::os::unix::fs::symlink(&outside, work.join("bao-link")).unwrap();
        let roots = [
            Root {
                path: work.clone(),
                label: "orchard".into(),
            },
            Root {
                path: work.join("docs"),
                label: "docs".into(),
            },
        ];
        let found = find(&roots, "BAO");
        let mut first = names(&found[..3]);
        first.sort_unstable();
        assert_eq!(first, ["Bao.app", "Báo cáo.md", "bao.txt"]);
        assert_eq!(names(&found[3..]), ["old-bao.md"]);
        assert_eq!(found[3].folder, "orchard/a/b");
        assert_eq!(found[3].path, work.join("a/b/old-bao.md").to_str().unwrap());
        assert_eq!(names(&find(&roots, "docs/bao.t")), ["bao.txt"]);
        // Nothing typed: the file changed last, and no folder.
        fs::write(work.join("docs/bao.txt"), "y").unwrap();
        let later = SystemTime::now() + Duration::from_secs(60);
        fs::File::options()
            .write(true)
            .open(work.join("a/b/old-bao.md"))
            .and_then(|f| f.set_modified(later))
            .unwrap();
        let newest = find(&roots, "");
        assert_eq!(newest[0].name, "old-bao.md");
        assert!(newest.iter().all(|f| !f.is_dir));
        fs::remove_dir_all(&dir).unwrap();
    }
}
