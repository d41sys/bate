//! Undo of a bot's file change: puts the earlier content back, or removes a file the change
//! made. The service does it, never the bot's engine, and a bot can swap anything in its own
//! folder for a link at any moment, so every folder on the way is opened without following a
//! link (`sys::Dir`) and the file is replaced by a new one, not written through.

use crate::store::Kept;
use crate::sys::{Dir, now_ms, random_hex};
use proto::undo::MAX_FILE;
use ring::digest::{Context, SHA256};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::io::{self, Read};
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};

/// Why a change was not undone.
#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    /// The file at this path is no longer as the change left it.
    Changed(String),
    Other(String),
}

/// Why a turn's kept copies cannot be previewed or undone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnError {
    /// No copies kept for the turn, or a multi-file change in the turn is incomplete.
    Missing(&'static str),
    /// The turn (or part of it) was already undone.
    AlreadyUndone(&'static str),
}

/// Preview of one collapsed file in `preview_undo_turn`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnFilePreview {
    pub path: String,
    pub action: &'static str,
    pub conflict: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Result of running a turn undo off the core thread. `backups` holds `"user"` versions of any
/// files replaced before completion (or before a mid-apply I/O failure) so the core thread can
/// persist them in SQLite.
pub struct TurnUndoOutcome {
    pub reverted: usize,
    pub backups: Vec<Kept>,
    pub result: Result<(), Failure>,
}

/// Result of running a single-change undo off the core thread. `backups` holds `"user"` versions
/// of any files replaced before completion (or before a mid-apply I/O failure) so the core thread
/// can persist them in SQLite.
pub struct ChangeUndoOutcome {
    pub backups: Vec<Kept>,
    pub result: Result<(), Failure>,
}

impl From<io::Error> for Failure {
    fn from(e: io::Error) -> Failure {
        Failure::Other(e.to_string())
    }
}

/// The folder that holds `path` (held open) and the file's name in it. `path` must be full and
/// lie in one of `roots` (the folders the bot may reach, with no link in them), or anywhere
/// with `whole`. The folders below the root are made when `create`.
fn parent(path: &str, roots: &[PathBuf], whole: bool, create: bool) -> io::Result<(Dir, String)> {
    let path = Path::new(path);
    let plain = path.is_absolute()
        && path
            .components()
            .skip(1)
            .all(|c| matches!(c, Component::Normal(_)));
    if !plain {
        return Err(io::Error::other("the file's path is not a full path"));
    }
    let root = roots
        .iter()
        .filter(|r| path.starts_with(r))
        .max_by_key(|r| r.as_os_str().len())
        .map(PathBuf::as_path)
        .or(whole.then_some(Path::new("/")))
        .ok_or_else(|| io::Error::other("the file is outside the folders this bot may change"))?;
    let rest = path.strip_prefix(root).expect("checked above");
    let mut names = Vec::new();
    for part in rest.components() {
        names.push(
            part.as_os_str()
                .to_str()
                .ok_or_else(|| io::Error::other("a name that is not text"))?,
        );
    }
    let (name, folders) = names
        .split_last()
        .ok_or_else(|| io::Error::other("the file's path is a folder"))?;
    let mut dir = Dir::open(root)?;
    for folder in folders {
        dir = dir.subdir(folder, create)?;
    }
    Ok((dir, (*name).to_owned()))
}

/// A file as it is now.
struct Now {
    /// Its hash; none when there is no plain file by that name (a link is none).
    sum: Option<String>,
    /// Its bytes, when it is at most `MAX_FILE`.
    bytes: Option<Vec<u8>>,
    mode: Option<u32>,
}

/// Most bytes `look()` hashes before treating the file as changed without reading further.
const MAX_HASH: u64 = 64 * MAX_FILE;

fn look(dir: &Dir, name: &str) -> io::Result<Now> {
    let Some(file) = dir.regular(name)? else {
        return Ok(Now {
            sum: None,
            bytes: None,
            mode: None,
        });
    };
    let meta = file.metadata()?;
    let mode = meta.permissions().mode() & 0o7777;
    // shortcut: a file over 64 times the bound is called changed without a look, also if a
    // change left it so (an edit of a huge file); read it off this thread if that is wanted.
    // A command can grow a file a bot wrote to gigabytes, and this is the service's one thread.
    if meta.len() > MAX_HASH {
        return Ok(Now {
            // A sum no change has.
            sum: Some(String::new()),
            bytes: None,
            mode: Some(mode),
        });
    }
    look_reader(file, mode, MAX_HASH)
}

fn look_reader(mut reader: impl Read, mode: u32, max_hash: u64) -> io::Result<Now> {
    let (mut hash, mut bytes, mut chunk) = (Context::new(&SHA256), Vec::new(), vec![0; 64 << 10]);
    let mut total_read = 0u64;
    loop {
        let n = reader.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        total_read = total_read.saturating_add(n as u64);
        if total_read > max_hash {
            return Ok(Now {
                // A sum no change has.
                sum: Some(String::new()),
                bytes: None,
                mode: Some(mode),
            });
        }
        hash.update(&chunk[..n]);
        // The file may grow while it is read: what is kept is only ever up to the bound.
        if bytes.len() as u64 <= MAX_FILE {
            bytes.extend_from_slice(&chunk[..n]);
        }
    }
    Ok(Now {
        sum: Some(proto::undo::hex(hash.finish().as_ref())),
        bytes: (bytes.len() as u64 <= MAX_FILE).then_some(bytes),
        mode: Some(mode),
    })
}

fn inspect_path(
    path: &str,
    roots: &[PathBuf],
    whole: bool,
) -> io::Result<(Option<(Dir, String)>, Now)> {
    match parent(path, roots, whole, false) {
        Ok((dir, name)) => {
            let now = look(&dir, &name)?;
            Ok((Some((dir, name)), now))
        }
        // A folder that is gone has no file in it.
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok((
            None,
            Now {
                sum: None,
                bytes: None,
                mode: None,
            },
        )),
        Err(e) => Err(e),
    }
}

fn conflict_reason(now: &Now, expected_after: Option<&str>) -> Option<String> {
    if now.sum.as_deref() == expected_after {
        return None;
    }
    let msg = match (now.sum.as_deref(), expected_after) {
        (Some(""), _) => "file is too large to compare",
        (None, Some(_)) => "file is missing or not a plain file",
        (Some(_), None) => "file exists on disk now",
        (Some(_), Some(_)) => "file changed since the turn",
        (None, None) => unreachable!("equal case handled above"),
    };
    Some(msg.to_owned())
}

/// Checks that a turn's kept rows are non-empty, not yet undone (wholly or partly), and hold
/// every copy of every multi-file call in the turn.
pub fn validate_turn_copies(copies: &[Kept]) -> Result<(), TurnError> {
    if copies.is_empty() {
        return Err(TurnError::Missing("no kept changes for that turn"));
    }
    let undone_count = copies.iter().filter(|k| k.undone).count();
    if undone_count == copies.len() {
        return Err(TurnError::AlreadyUndone("that turn was undone already"));
    }
    if undone_count > 0 {
        return Err(TurnError::AlreadyUndone(
            "some changes in that turn were already undone",
        ));
    }
    let mut roots: HashSet<&str> = HashSet::new();
    let mut children: HashMap<&str, usize> = HashMap::new();
    for k in copies {
        match k.change.as_deref() {
            None => {
                roots.insert(k.id.as_str());
            }
            Some(parent_id) => {
                *children.entry(parent_id).or_insert(0) += 1;
            }
        }
    }
    for parent_id in children.keys() {
        if !roots.contains(parent_id) {
            return Err(TurnError::Missing(
                "one or more files of that turn are no longer kept",
            ));
        }
    }
    for k in copies.iter().filter(|k| k.change.is_none()) {
        let expected = k.copies as usize;
        let actual = 1 + children.get(k.id.as_str()).copied().unwrap_or(0);
        if expected == 0 || actual != expected {
            return Err(TurnError::Missing(
                "one or more files of that turn are no longer kept",
            ));
        }
    }
    Ok(())
}

struct Collapsed<'a> {
    path: &'a str,
    conversation: &'a str,
    earlier: Option<&'a [u8]>,
    expected_after: Option<&'a str>,
    last_order: usize,
}

/// Collapses `copies` (ordered `n ASC`) per distinct path: keeps `earlier` from the first touch
/// and `expected_after` from the last touch, then sorts by last touch newest first (`latest.n DESC`).
fn collapse_turn_copies(copies: &[Kept]) -> Vec<Collapsed<'_>> {
    let mut by_path: HashMap<&str, usize> = HashMap::new();
    let mut out: Vec<Collapsed<'_>> = Vec::new();
    for (idx, kept) in copies.iter().enumerate() {
        if let Some(&pos) = by_path.get(kept.path.as_str()) {
            out[pos].expected_after = kept.after.as_deref();
            out[pos].last_order = idx;
        } else {
            let pos = out.len();
            by_path.insert(kept.path.as_str(), pos);
            out.push(Collapsed {
                path: kept.path.as_str(),
                conversation: kept.conversation.as_str(),
                earlier: kept.earlier.as_deref(),
                expected_after: kept.after.as_deref(),
                last_order: idx,
            });
        }
    }
    out.sort_by(|a, b| b.last_order.cmp(&a.last_order));
    out
}

/// Pre-flight inspection for `preview_undo_turn`: collapses repeated touches of the same path and
/// checks every file on disk without mutating any file.
pub fn preview_turn(
    copies: &[Kept],
    roots: &[PathBuf],
    whole: bool,
) -> Result<Vec<TurnFilePreview>, Failure> {
    let collapsed = collapse_turn_copies(copies);
    let mut files = Vec::with_capacity(collapsed.len());
    for target in collapsed {
        let (_, now) = inspect_path(target.path, roots, whole)?;
        let reason = conflict_reason(&now, target.expected_after);
        files.push(TurnFilePreview {
            path: target.path.to_owned(),
            action: if target.earlier.is_some() {
                "restore"
            } else {
                "delete"
            },
            conflict: reason.is_some(),
            reason,
        });
    }
    Ok(files)
}

/// Reverts every collapsed file touched in a turn. Inspects all collapsed files before touching
/// any on disk; without `force`, any conflict aborts with `Failure::Changed` and zero mutations.
pub fn undo_turn(copies: &[Kept], roots: &[PathBuf], whole: bool, force: bool) -> TurnUndoOutcome {
    let collapsed = collapse_turn_copies(copies);
    let mut found = Vec::with_capacity(collapsed.len());
    for target in collapsed {
        let (place, now) = match inspect_path(target.path, roots, whole) {
            Ok(pair) => pair,
            Err(e) => {
                return TurnUndoOutcome {
                    reverted: 0,
                    backups: Vec::new(),
                    result: Err(e.into()),
                };
            }
        };
        if !force && now.sum.as_deref() != target.expected_after {
            return TurnUndoOutcome {
                reverted: 0,
                backups: Vec::new(),
                result: Err(Failure::Changed(target.path.to_owned())),
            };
        }
        found.push((target, place, now));
    }

    let mut reverted = 0usize;
    let mut backups = Vec::new();
    for (target, place, now) in found {
        // Nothing to remove where the turn created a file that is no longer there.
        if target.earlier.is_none() && now.sum.is_none() {
            continue;
        }
        let (dir, name) = match place {
            Some(place) => place,
            None => match parent(target.path, roots, whole, true) {
                Ok(place) => place,
                Err(e) => {
                    return TurnUndoOutcome {
                        reverted,
                        backups,
                        result: Err(e.into()),
                    };
                }
            },
        };
        let applied = match target.earlier {
            Some(bytes) => dir.put(&name, bytes, now.mode.or(Some(0o644))),
            None => dir.remove(&name).map(|_| ()),
        };
        if let Err(e) = applied {
            return TurnUndoOutcome {
                reverted,
                backups,
                result: Err(e.into()),
            };
        }
        if let Some(bytes) = now.bytes {
            backups.push(Kept {
                id: random_hex(8),
                conversation: target.conversation.to_owned(),
                path: target.path.to_owned(),
                earlier: Some(bytes),
                after: None,
                who: "user",
                at: now_ms(),
                change: None,
                copies: 1,
                turn_id: None,
                bot: None,
                undone: false,
            });
        }
        reverted += 1;
    }

    TurnUndoOutcome {
        reverted,
        backups,
        result: Ok(()),
    }
}

/// Undoes the change whose copies are `copies` (every file of one call) off the core thread.
/// Without `force`, only while each file is as the change left it: all are looked at before any
/// is touched, so a file changed since leaves every one of them as it is.
pub fn undo_change(
    copies: &[Kept],
    roots: &[PathBuf],
    whole: bool,
    force: bool,
) -> ChangeUndoOutcome {
    let mut found = Vec::with_capacity(copies.len());
    for kept in copies {
        let (place, now) = match inspect_path(&kept.path, roots, whole) {
            Ok(pair) => pair,
            Err(e) => {
                return ChangeUndoOutcome {
                    backups: Vec::new(),
                    result: Err(e.into()),
                };
            }
        };
        if !force && now.sum != kept.after {
            return ChangeUndoOutcome {
                backups: Vec::new(),
                result: Err(Failure::Changed(kept.path.clone())),
            };
        }
        found.push((kept, place, now));
    }
    let mut backups = Vec::new();
    for (kept, place, now) in found {
        let earlier = kept.earlier.as_deref();
        // Nothing to remove where the change made a file that is not there (forced).
        if earlier.is_none() && now.sum.is_none() {
            continue;
        }
        let (dir, name) = match place {
            Some(place) => place,
            None => match parent(&kept.path, roots, whole, true) {
                Ok(place) => place,
                Err(e) => {
                    return ChangeUndoOutcome {
                        backups,
                        result: Err(e.into()),
                    };
                }
            },
        };
        let applied = match earlier {
            Some(bytes) => dir.put(&name, bytes, now.mode.or(Some(0o644))),
            None => dir.remove(&name).map(|_| ()),
        };
        if let Err(e) = applied {
            return ChangeUndoOutcome {
                backups,
                result: Err(e.into()),
            };
        }
        if let Some(bytes) = now.bytes {
            backups.push(Kept {
                id: random_hex(8),
                conversation: kept.conversation.clone(),
                path: kept.path.clone(),
                earlier: Some(bytes),
                after: None,
                who: "user",
                at: now_ms(),
                change: None,
                copies: 1,
                turn_id: None,
                bot: None,
                undone: false,
            });
        }
    }
    ChangeUndoOutcome {
        backups,
        result: Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn look_reader_stops_at_max_hash_on_unbounded_stream() {
        let now = look_reader(io::repeat(b'a'), 0o644, 1024).unwrap();
        assert_eq!(now.sum.as_deref(), Some(""));
        assert!(now.bytes.is_none());
        assert_eq!(now.mode, Some(0o644));
    }

    #[test]
    fn look_reader_hashes_exact_bound_and_rejects_one_byte_over() {
        let at_limit = vec![b'x'; 1024];
        let now = look_reader(at_limit.as_slice(), 0o600, 1024).unwrap();
        assert_eq!(now.sum, Some(proto::undo::digest(&at_limit)));
        assert_eq!(now.bytes.as_deref(), Some(at_limit.as_slice()));
        assert_eq!(now.mode, Some(0o600));

        let over_limit = vec![b'x'; 1025];
        let over = look_reader(over_limit.as_slice(), 0o600, 1024).unwrap();
        assert_eq!(over.sum.as_deref(), Some(""));
        assert!(over.bytes.is_none());
        assert_eq!(over.mode, Some(0o600));
    }

    fn temp_root(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "appd-undo-{label}-{}-{}",
            std::process::id(),
            random_hex(4)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.canonicalize().unwrap()
    }

    fn kept_copy(
        id: &str,
        path: &Path,
        earlier: Option<&[u8]>,
        after: Option<&[u8]>,
        change: Option<&str>,
        copies: u32,
        undone: bool,
    ) -> Kept {
        Kept {
            id: id.into(),
            conversation: "conv1".into(),
            path: path.to_str().unwrap().to_owned(),
            earlier: earlier.map(|b| b.to_vec()),
            after: after.map(proto::undo::digest),
            who: "bot",
            at: 1,
            change: change.map(str::to_owned),
            copies,
            turn_id: Some("turn-1".into()),
            bot: Some("b1".into()),
            undone,
        }
    }

    #[test]
    fn validate_turn_copies_enforces_completeness_and_partial_undo_rules() {
        let p = Path::new("/tmp/a.txt");
        assert_eq!(
            validate_turn_copies(&[]),
            Err(TurnError::Missing("no kept changes for that turn"))
        );

        let all_undone = vec![
            kept_copy("k1", p, Some(b"a"), Some(b"b"), None, 1, true),
            kept_copy("k2", p, Some(b"b"), Some(b"c"), None, 1, true),
        ];
        assert_eq!(
            validate_turn_copies(&all_undone),
            Err(TurnError::AlreadyUndone("that turn was undone already"))
        );

        let partial = vec![
            kept_copy("k1", p, Some(b"a"), Some(b"b"), None, 1, true),
            kept_copy("k2", p, Some(b"b"), Some(b"c"), None, 1, false),
        ];
        assert_eq!(
            validate_turn_copies(&partial),
            Err(TurnError::AlreadyUndone(
                "some changes in that turn were already undone"
            ))
        );

        // First copy claims 3 files in a patch, only 2 exist.
        let missing_child = vec![
            kept_copy("k1", p, Some(b"a"), Some(b"b"), None, 3, false),
            kept_copy("k2", p, None, Some(b"x"), Some("k1"), 1, false),
        ];
        assert_eq!(
            validate_turn_copies(&missing_child),
            Err(TurnError::Missing(
                "one or more files of that turn are no longer kept"
            ))
        );

        // Child row whose parent was evicted.
        let orphan_child = vec![kept_copy("k2", p, None, Some(b"x"), Some("k1"), 1, false)];
        assert_eq!(
            validate_turn_copies(&orphan_child),
            Err(TurnError::Missing(
                "one or more files of that turn are no longer kept"
            ))
        );

        // Complete 2-file group passes.
        let complete = vec![
            kept_copy("k1", p, Some(b"a"), Some(b"b"), None, 2, false),
            kept_copy("k2", p, None, Some(b"x"), Some("k1"), 1, false),
        ];
        assert_eq!(validate_turn_copies(&complete), Ok(()));
    }

    #[test]
    fn turn_undo_collapses_same_file_edits_and_reverts_cleanly() {
        let root = temp_root("collapse");
        let a = root.join("a.txt");
        let b = root.join("b.txt");
        // Final state after turn: a.txt went v0 -> v1 -> v2, b.txt was created with "new".
        std::fs::write(&a, b"v2").unwrap();
        std::fs::write(&b, b"new").unwrap();

        let copies = vec![
            kept_copy("k1", &a, Some(b"v0"), Some(b"v1"), None, 1, false),
            kept_copy("k2", &b, None, Some(b"new"), None, 1, false),
            kept_copy("k3", &a, Some(b"v1"), Some(b"v2"), None, 1, false),
        ];

        let preview = preview_turn(&copies, std::slice::from_ref(&root), false).unwrap();
        assert_eq!(
            preview,
            vec![
                TurnFilePreview {
                    path: a.to_str().unwrap().to_owned(),
                    action: "restore",
                    conflict: false,
                    reason: None,
                },
                TurnFilePreview {
                    path: b.to_str().unwrap().to_owned(),
                    action: "delete",
                    conflict: false,
                    reason: None,
                },
            ]
        );

        let out = undo_turn(&copies, std::slice::from_ref(&root), false, false);
        assert_eq!(out.result, Ok(()));
        assert_eq!(out.reverted, 2);
        assert_eq!(out.backups.len(), 2);
        assert!(
            out.backups
                .iter()
                .all(|k| k.who == "user" && k.turn_id.is_none())
        );
        assert_eq!(std::fs::read(&a).unwrap(), b"v0");
        assert!(!b.exists());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn turn_undo_conflict_is_atomic_without_force_and_captures_versions_with_force() {
        let root = temp_root("conflict");
        let a = root.join("a.txt");
        let b = root.join("b.txt");
        std::fs::write(&a, b"v1").unwrap();
        std::fs::write(&b, b"external").unwrap();

        let copies = vec![
            kept_copy("k1", &a, Some(b"v0"), Some(b"v1"), None, 1, false),
            kept_copy("k2", &b, Some(b"b0"), Some(b"b1"), None, 1, false),
        ];

        let preview = preview_turn(&copies, std::slice::from_ref(&root), false).unwrap();
        assert_eq!(preview.len(), 2);
        assert!(preview[0].conflict);
        assert_eq!(preview[0].path, b.to_str().unwrap());
        assert!(preview[0].reason.is_some());
        assert!(!preview[1].conflict);
        assert_eq!(preview[1].path, a.to_str().unwrap());

        // Without force: ZERO files touched on disk.
        let refused = undo_turn(&copies, std::slice::from_ref(&root), false, false);
        assert_eq!(
            refused.result,
            Err(Failure::Changed(b.to_str().unwrap().to_owned()))
        );
        assert_eq!(refused.reverted, 0);
        assert!(refused.backups.is_empty());
        assert_eq!(std::fs::read(&a).unwrap(), b"v1");
        assert_eq!(std::fs::read(&b).unwrap(), b"external");

        // With force: both files revert and replaced disk bytes are captured as user versions.
        let forced = undo_turn(&copies, std::slice::from_ref(&root), false, true);
        assert_eq!(forced.result, Ok(()));
        assert_eq!(forced.reverted, 2);
        assert_eq!(std::fs::read(&a).unwrap(), b"v0");
        assert_eq!(std::fs::read(&b).unwrap(), b"b0");
        let replaced_b = forced
            .backups
            .iter()
            .find(|k| k.path == b.to_str().unwrap())
            .expect("replaced b.txt version kept");
        assert_eq!(replaced_b.earlier.as_deref(), Some(b"external".as_slice()));
        assert_eq!(replaced_b.who, "user");
        assert!(replaced_b.turn_id.is_none());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn turn_undo_refuses_symlink_swap_attacks_via_o_nofollow() {
        let root = temp_root("symlink");
        let outside = temp_root("symlink-outside");
        let outside_file = outside.join("target.txt");
        std::fs::write(&outside_file, b"v1").unwrap();

        let sub = root.join("sub");
        let target = sub.join("target.txt");
        let copies = vec![kept_copy(
            "k1",
            &target,
            Some(b"v0"),
            Some(b"v1"),
            None,
            1,
            false,
        )];

        // Case 1: parent directory swapped for a symlink to `outside`.
        std::os::unix::fs::symlink(&outside, &sub).unwrap();
        assert!(matches!(
            preview_turn(&copies, std::slice::from_ref(&root), false),
            Err(Failure::Other(_))
        ));
        for force in [false, true] {
            let out = undo_turn(&copies, std::slice::from_ref(&root), false, force);
            assert!(matches!(out.result, Err(Failure::Other(_))));
            assert_eq!(out.reverted, 0);
            assert_eq!(std::fs::read(&outside_file).unwrap(), b"v1");
        }

        // Case 2: file itself swapped for a symlink to `outside_file`.
        std::fs::remove_file(&sub).unwrap();
        std::fs::create_dir_all(&sub).unwrap();
        std::os::unix::fs::symlink(&outside_file, &target).unwrap();
        let preview = preview_turn(&copies, std::slice::from_ref(&root), false).unwrap();
        assert_eq!(preview.len(), 1);
        assert!(preview[0].conflict);
        let refused = undo_turn(&copies, std::slice::from_ref(&root), false, false);
        assert_eq!(
            refused.result,
            Err(Failure::Changed(target.to_str().unwrap().to_owned()))
        );
        assert_eq!(std::fs::read(&outside_file).unwrap(), b"v1");

        // With force: replaces the link itself with a plain file, never writing through it.
        let forced = undo_turn(&copies, std::slice::from_ref(&root), false, true);
        assert_eq!(forced.result, Ok(()));
        assert_eq!(forced.reverted, 1);
        assert_eq!(std::fs::read(&outside_file).unwrap(), b"v1");
        assert_eq!(std::fs::read(&target).unwrap(), b"v0");
        assert!(!std::fs::symlink_metadata(&target).unwrap().is_symlink());

        std::fs::remove_dir_all(&root).unwrap();
        std::fs::remove_dir_all(&outside).unwrap();
    }
}
