//! Undo of a bot's file change: puts the earlier content back, or removes a file the change
//! made. The service does it, never the bot's engine, and a bot can swap anything in its own
//! folder for a link at any moment, so every folder on the way is opened without following a
//! link (`proto::dir::Dir`) and the file is replaced by a new one, not written through.

use crate::store::{CopyState, Kept};
use crate::sys::{now_ms, random_hex};
use proto::dir::Dir;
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
    /// Putting several files back stopped part way, at `error`: what became of each.
    Partial {
        error: String,
        files: Vec<FileOutcome>,
    },
}

/// What became of one file of an undo that failed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FileOutcome {
    pub path: String,
    /// `restored`, `not_restored`, or `unknown`: neither as it was nor as it is to be.
    pub state: &'static str,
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

/// Result of running a turn undo off the core thread.
pub struct TurnUndoOutcome {
    pub reverted: usize,
    /// Files replaced whose version was too large to keep (only with `force`).
    pub not_kept: Vec<String>,
    pub result: Result<(), Failure>,
}

/// Result of running a single-change undo off the core thread.
pub struct ChangeUndoOutcome {
    /// As `TurnUndoOutcome::not_kept`.
    pub not_kept: Vec<String>,
    pub result: Result<(), Failure>,
}

impl From<io::Error> for Failure {
    fn from(e: io::Error) -> Failure {
        Failure::Other(e.to_string())
    }
}

/// Keeps the version of a file that an undo is about to replace.
pub type Keep<'a> = dyn FnMut(&Kept) -> Result<(), String> + 'a;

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
    // A kept copy from before the folder was the notes vault does not write it now.
    if crate::vault::protected().is_some_and(|vault| vault.holds(path)) {
        return Err(io::Error::other(
            "the file is in the notes vault: nothing is written there but a note you approve",
        ));
    }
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

/// Whether the file holds what it is to hold: there is nothing to put back.
fn is_back(now: &Now, earlier: Option<&[u8]>) -> bool {
    now.sum == earlier.map(proto::undo::digest)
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
    // A file a change did not get to is never marked undone.
    let changed = || copies.iter().filter(|k| k.state != CopyState::NotDone);
    let undone_count = changed().filter(|k| k.undone).count();
    if changed().next().is_none() {
        return Err(TurnError::Missing("no kept changes for that turn"));
    }
    if undone_count == changed().count() {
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

/// One file to put back.
struct Step<'a> {
    path: &'a str,
    conversation: &'a str,
    earlier: Option<&'a [u8]>,
    /// What the change left.
    after: Option<&'a str>,
}

/// What `put_back` did.
#[derive(Default)]
struct PutBack {
    reverted: usize,
    not_kept: Vec<String>,
}

/// Puts each file of `steps` back, in order. All are looked at before any is touched: without
/// `force` a file changed since leaves every one of them as it is. With it, a file too large to
/// keep the version of is replaced all the same, and named: the person said to.
fn put_back(
    steps: &[Step],
    roots: &[PathBuf],
    whole: bool,
    force: bool,
    keep: &mut Keep,
) -> (PutBack, Result<(), Failure>) {
    let mut done = PutBack::default();
    let mut found = Vec::with_capacity(steps.len());
    for step in steps {
        let (place, now) = match inspect_path(step.path, roots, whole) {
            Ok(pair) => pair,
            Err(e) => return (done, Err(e.into())),
        };
        if !force && now.sum.as_deref() != step.after {
            return (done, Err(Failure::Changed(step.path.to_owned())));
        }
        if !force && now.sum.is_some() && now.bytes.is_none() {
            let why = format!(
                "{} is too large to keep the version that would be replaced",
                step.path
            );
            return (done, Err(Failure::Other(why)));
        }
        found.push((step, place, now));
    }
    for (i, (step, place, now)) in found.iter().enumerate() {
        // Nothing to do where it is as it was already (or was made and is gone).
        if is_back(now, step.earlier) {
            continue;
        }
        if let Err(e) = put_one(step, place.as_ref(), now, roots, whole, keep) {
            let error = format!("{}: {e}", step.path);
            if steps.len() == 1 {
                return (done, Err(Failure::Other(error)));
            }
            let files = found
                .iter()
                .enumerate()
                .map(|(j, (step, ..))| FileOutcome {
                    path: step.path.to_owned(),
                    state: match inspect_path(step.path, roots, whole) {
                        Ok((_, after)) if is_back(&after, step.earlier) => "restored",
                        // One that was not reached is as it was found.
                        Ok((_, after)) if j != i || after.sum == now.sum => "not_restored",
                        _ => "unknown",
                    },
                })
                .collect();
            return (done, Err(Failure::Partial { error, files }));
        }
        done.reverted += 1;
        if now.sum.is_some() && now.bytes.is_none() {
            done.not_kept.push(step.path.to_owned());
        }
    }
    (done, Ok(()))
}

/// Puts one file back, which was found as `now`: its version is kept first, and it is looked at
/// again right before, so a folder or a file swapped since is not written over.
fn put_one(
    step: &Step,
    place: Option<&(Dir, String)>,
    now: &Now,
    roots: &[PathBuf],
    whole: bool,
    keep: &mut Keep,
) -> Result<(), String> {
    let text = |e: io::Error| e.to_string();
    // The version on disk is kept before it is replaced: if it cannot be kept, the file is
    // left as it is.
    if let Some(bytes) = &now.bytes {
        let backup = Kept {
            id: random_hex(8),
            conversation: step.conversation.to_owned(),
            path: step.path.to_owned(),
            earlier: Some(bytes.clone()),
            after: None,
            who: "user",
            at: now_ms(),
            change: None,
            copies: 1,
            turn_id: None,
            bot: None,
            undone: false,
            state: CopyState::Done,
        };
        keep(&backup).map_err(|e| format!("the version was not kept: {e}"))?;
    }
    let (dir, name) = parent(step.path, roots, whole, step.earlier.is_some()).map_err(text)?;
    let moved = match place {
        Some((found, _)) => found.id().map_err(text)? != dir.id().map_err(text)?,
        None => false,
    };
    if moved || look(&dir, &name).map_err(text)?.sum != now.sum {
        return Err("changed while it was being undone".into());
    }
    match step.earlier {
        Some(bytes) => dir.put(&name, bytes, now.mode.or(Some(0o644))),
        None => dir.remove(&name).and_then(|_| dir.sync()),
    }
    .map_err(text)
}

/// Reverts every collapsed file touched in a turn.
pub fn undo_turn(
    copies: &[Kept],
    roots: &[PathBuf],
    whole: bool,
    force: bool,
    keep: &mut Keep,
) -> TurnUndoOutcome {
    let steps: Vec<Step> = collapse_turn_copies(copies)
        .into_iter()
        .map(|c| Step {
            path: c.path,
            conversation: c.conversation,
            earlier: c.earlier,
            after: c.expected_after,
        })
        .collect();
    let (done, result) = put_back(&steps, roots, whole, force, keep);
    TurnUndoOutcome {
        reverted: done.reverted,
        not_kept: done.not_kept,
        result,
    }
}

/// Undoes the change whose copies are `copies` (every file of one call) off the core thread.
pub fn undo_change(
    copies: &[Kept],
    roots: &[PathBuf],
    whole: bool,
    force: bool,
    keep: &mut Keep,
) -> ChangeUndoOutcome {
    let steps: Vec<Step> = copies
        .iter()
        .map(|kept| Step {
            path: &kept.path,
            conversation: &kept.conversation,
            earlier: kept.earlier.as_deref(),
            after: kept.after.as_deref(),
        })
        .collect();
    let (done, result) = put_back(&steps, roots, whole, force, keep);
    ChangeUndoOutcome {
        not_kept: done.not_kept,
        result,
    }
}

/// What the file of a change nobody said the end of holds now, after removing what a write that
/// was cut off left beside it.
pub fn recover(copy: &Kept) -> proto::undo::State {
    use proto::undo::State;
    let Ok((place, now)) = inspect_path(&copy.path, &[], true) else {
        return State::Unknown;
    };
    if let Some((dir, _)) = place {
        let _ = dir.remove(&proto::undo::staged_name(&copy.id));
    }
    if now.sum == copy.after {
        State::Done
    } else if is_back(&now, copy.earlier.as_deref()) {
        State::NotDone
    } else {
        State::Unknown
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
            state: CopyState::Done,
        }
    }

    /// Undoes the turn in `root`, giving the versions it kept.
    fn undone(copies: &[Kept], root: &Path, force: bool) -> (TurnUndoOutcome, Vec<Kept>) {
        let mut backups = Vec::new();
        let roots = [root.to_owned()];
        let out = undo_turn(copies, &roots, false, force, &mut |k| {
            backups.push(k.clone());
            Ok(())
        });
        (out, backups)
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

        let (out, backups) = undone(&copies, &root, false);
        assert_eq!(out.result, Ok(()));
        assert_eq!(out.reverted, 2);
        assert_eq!(backups.len(), 2);
        assert!(
            backups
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
        let (refused, backups) = undone(&copies, &root, false);
        assert_eq!(
            refused.result,
            Err(Failure::Changed(b.to_str().unwrap().to_owned()))
        );
        assert_eq!(refused.reverted, 0);
        assert!(backups.is_empty());
        assert_eq!(std::fs::read(&a).unwrap(), b"v1");
        assert_eq!(std::fs::read(&b).unwrap(), b"external");

        // With force: both files revert and replaced disk bytes are captured as user versions.
        let (forced, backups) = undone(&copies, &root, true);
        assert_eq!(forced.result, Ok(()));
        assert_eq!(forced.reverted, 2);
        assert_eq!(std::fs::read(&a).unwrap(), b"v0");
        assert_eq!(std::fs::read(&b).unwrap(), b"b0");
        let replaced_b = backups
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
            let (out, _) = undone(&copies, &root, force);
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
        let (refused, _) = undone(&copies, &root, false);
        assert_eq!(
            refused.result,
            Err(Failure::Changed(target.to_str().unwrap().to_owned()))
        );
        assert_eq!(std::fs::read(&outside_file).unwrap(), b"v1");

        // With force: replaces the link itself with a plain file, never writing through it.
        let (forced, _) = undone(&copies, &root, true);
        assert_eq!(forced.result, Ok(()));
        assert_eq!(forced.reverted, 1);
        assert_eq!(std::fs::read(&outside_file).unwrap(), b"v1");
        assert_eq!(std::fs::read(&target).unwrap(), b"v0");
        assert!(!std::fs::symlink_metadata(&target).unwrap().is_symlink());

        std::fs::remove_dir_all(&root).unwrap();
        std::fs::remove_dir_all(&outside).unwrap();
    }
}
