//! The one way the engine changes files (see "Undo" in PROTOCOL.md): the file is bound when the
//! change is authorised, its earlier content is kept by the service before anything is written,
//! the binding is looked at again, each file is replaced whole and flushed, and what became of
//! each is said.

use proto::deadlines;
use proto::dir::Dir;
use proto::undo::{Copy, MAX_FILE, Outcome, State, digest, staged_name};
use std::fs;
use std::io::{self, Read};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

/// Where changes are kept before they are made: the service, over the engine protocol.
pub trait Journal {
    /// The bot's own folder, held while a change is made (see `proto::dir::hold`).
    fn home(&self) -> &Path;
    /// Returns once every copy is on disk; an error means nothing may be changed.
    fn keep(&self, operation: &str, copies: Vec<Copy>) -> Result<(), String>;
    fn changed(&self, operation: &str, files: Vec<Outcome>);
}

type Id = (u64, u64);

/// The filesystem object a path led to when its change was authorised: the file itself, or the
/// deepest folder there was above a file that is not there yet.
#[derive(Clone, Debug, PartialEq)]
pub struct Binding {
    /// The full path, with no link in it.
    pub path: PathBuf,
    folder: PathBuf,
    folder_id: Id,
    file: Option<Id>,
}

/// One file of a change.
pub struct Change {
    pub binding: Binding,
    /// What the person knows the file as.
    pub label: String,
    /// Its bytes now; `None`: there is no file.
    pub before: Option<Vec<u8>>,
    /// Its bytes afterwards; `None`: it is removed.
    pub after: Option<Vec<u8>>,
    /// The mode it gets when there is no file now; `None`: that of any new file.
    pub new_mode: Option<u32>,
}

fn id_of(meta: &fs::Metadata) -> Id {
    (meta.dev(), meta.ino())
}

/// What `path` (a full path) leads to now.
fn identity(path: &Path) -> Result<Binding, String> {
    let said = |why: &str| format!("{}: {why}", path.display());
    let real =
        crate::tools::resolve_kernel_path(path, true).ok_or_else(|| said("cannot be resolved"))?;
    let (folder, meta) = real
        .ancestors()
        .skip(1)
        .find_map(|a| Some((a, fs::symlink_metadata(a).ok()?)))
        .ok_or_else(|| said("has no folder"))?;
    if meta.file_type().is_symlink() {
        return Err(said("leads through a link that goes nowhere"));
    }
    if !meta.is_dir() {
        return Err(said("lies under a file, not a folder"));
    }
    let file = fs::symlink_metadata(&real).ok().map(|m| id_of(&m));
    Ok(Binding {
        folder: folder.to_path_buf(),
        folder_id: id_of(&meta),
        path: real,
        file,
    })
}

/// The bytes of the file at `path` as a change would have to keep them: `None` when there is
/// no file. An error when it cannot be kept or may not be changed: not a regular file, a link,
/// one with another name, one the user may not write, or too long.
pub fn current(path: &Path) -> Result<Option<Vec<u8>>, String> {
    let said = |why: String| format!("{}: {why}", path.display());
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(None);
        }
        Err(e) => return Err(said(e.to_string())),
    };
    let why = if meta.file_type().is_symlink() {
        Some("a link that leads nowhere".to_owned())
    } else if !meta.is_file() {
        Some("not a regular file".to_owned())
    } else if meta.nlink() > 1 {
        Some(
            "has another name (a hard link): a change would either leave that name with the old \
             content or change it too, so the file is not changed"
                .to_owned(),
        )
    } else if meta.mode() & 0o222 == 0 {
        Some("is read-only".to_owned())
    } else if let Err(e) = writable(path) {
        Some(format!(
            "may not be written by you ({e}), so it is not changed"
        ))
    } else if meta.len() > MAX_FILE {
        Some(format!(
            "too long to keep for undo (over {MAX_FILE} bytes), so it is not changed"
        ))
    } else {
        None
    };
    if let Some(why) = why {
        return Err(said(why));
    }
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|e| said(e.to_string()))?;
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(MAX_FILE + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| said(e.to_string()))?;
    if bytes.len() as u64 > MAX_FILE {
        return Err(said("grew while it was read".into()));
    }
    Ok(Some(bytes))
}

/// Whether the user may write the file at `path`: its folder would let it be replaced anyway.
fn writable(path: &Path) -> io::Result<()> {
    let name = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    // SAFETY: a valid C string for the call.
    match unsafe { libc::access(name.as_ptr(), libc::W_OK) } {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

/// Binds `path` (a full path; links in it are followed) for a change, refusing what a change
/// could not be undone on.
pub fn bind(path: &Path) -> Result<Binding, String> {
    let binding = identity(path)?;
    current(&binding.path)?;
    Ok(binding)
}

impl Binding {
    /// Refuses when the path no longer leads to what was authorised.
    pub fn check(&self) -> Result<(), String> {
        if identity(&self.path).is_ok_and(|now| now == *self) {
            return Ok(());
        }
        Err(format!(
            "{}: changed since it was authorised",
            self.path.display()
        ))
    }

    /// The folder of the file, held open and reached without a link; the missing ones are made
    /// when `make`.
    fn parent(&self, make: bool) -> io::Result<Dir> {
        let parent = self.path.parent().unwrap_or(&self.path);
        let mut dir = Dir::open_exact(&self.folder)?;
        let changed = || io::Error::other("its folder changed since it was authorised");
        if dir.id()? != self.folder_id {
            return Err(changed());
        }
        for part in parent.strip_prefix(&self.folder).map_err(|_| changed())? {
            let name = part
                .to_str()
                .ok_or_else(|| io::Error::other("not a UTF-8 path"))?;
            if make {
                dir.mkdir(name, 0o777)?;
            }
            dir = dir.subdir(name, false)?;
        }
        Ok(dir)
    }
}

/// What is in `dir` under `name` is still what the change was planned on.
fn unchanged(dir: &Dir, name: &str, file: Option<Id>, before: Option<&[u8]>) -> io::Result<()> {
    let changed = || io::Error::other("changed since it was authorised");
    let now = dir.regular(name)?;
    match (now, before) {
        (None, None) if !dir.exists(name)? => Ok(()),
        (Some(mut now), Some(before)) if file == Some(id_of(&now.metadata()?)) => {
            let mut bytes = Vec::with_capacity(before.len());
            (&mut now).take(MAX_FILE + 1).read_to_end(&mut bytes)?;
            (bytes == before).then_some(()).ok_or_else(changed)
        }
        _ => Err(changed()),
    }
}

fn write(change: &Change, id: &str, file: Option<Id>, before: Option<&[u8]>) -> io::Result<()> {
    let path = &change.binding.path;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| io::Error::other("not a UTF-8 path"))?;
    let dir = change.binding.parent(change.after.is_some())?;
    let Some(after) = &change.after else {
        unchanged(&dir, name, file, before)?;
        dir.remove(name)?;
        return dir.sync();
    };
    let mode = match dir.regular(name)? {
        Some(old) => Some(old.metadata()?.mode() & 0o7777),
        None => change.new_mode,
    };
    dir.replace(&staged_name(id), name, after, mode, || {
        unchanged(&dir, name, file, before)
    })
}

/// What a failed write left of the file.
fn state(change: &Change) -> State {
    let now = current(&change.binding.path);
    match now {
        Ok(now) if now == change.after => State::Done,
        Ok(now) if now == change.before => State::NotDone,
        _ => State::Unknown,
    }
}

/// A change whose copies are ready to be kept.
pub struct Prepared {
    pub operation: String,
    pub copies: Vec<Copy>,
    changes: Vec<Change>,
    /// The bot's folder, held until this is dropped, after `changed` was said.
    _held: fs::File,
}

/// Looks at every binding and names the copies, holding the bot's folder `home`. `None`: there
/// is nothing to do.
pub fn prepare(home: &Path, mut changes: Vec<Change>) -> Result<Option<Prepared>, String> {
    changes.retain(|c| c.before.is_some() || c.after.is_some());
    for (n, change) in changes.iter().enumerate() {
        change.binding.check()?;
        if changes[..n]
            .iter()
            .any(|c| c.binding.path == change.binding.path)
        {
            return Err(format!(
                "{}: named twice in one change",
                change.binding.path.display()
            ));
        }
    }
    let mut copies = Vec::with_capacity(changes.len());
    for change in &changes {
        let path = change
            .binding
            .path
            .to_str()
            .ok_or_else(|| format!("{}: not a UTF-8 path", change.binding.path.display()))?;
        copies.push(Copy {
            id: crate::session::new_id().map_err(|e| format!("cannot name the copy: {e}"))?,
            path: path.to_owned(),
            earlier: change.before.clone(),
            after: change.after.as_deref().map(digest),
        });
    }
    let Some(operation) = copies.first().map(|first| first.id.clone()) else {
        return Ok(None);
    };
    // Held before the service has the copies: should it stop, the one after it waits for this
    // before it looks at what became of the files.
    let held = proto::dir::hold(home, deadlines::ACK.get())
        .map_err(|e| format!("{}: {e}", home.display()))?
        .ok_or_else(|| {
            format!(
                "{}: held by another program, so nothing was written",
                home.display()
            )
        })?;
    Ok(Some(Prepared {
        operation,
        copies,
        changes,
        _held: held,
    }))
}

/// What a change did: whether anything of it can be undone, and why it failed.
pub struct Applied {
    pub outcomes: Vec<Outcome>,
    pub result: Result<(), String>,
}

impl Applied {
    /// Whether any file is, or may be, other than it was.
    pub fn touched(&self) -> bool {
        self.outcomes.iter().any(|o| o.state != State::NotDone)
    }
}

impl Prepared {
    /// The outcomes when nothing was written at all.
    pub fn untouched(&self) -> Vec<Outcome> {
        self.copies
            .iter()
            .map(|c| Outcome {
                id: c.id.clone(),
                state: State::NotDone,
            })
            .collect()
    }

    /// Writes the files, stopping at the first failure. Only after the copies are kept.
    pub fn commit(&self) -> Applied {
        let mut outcomes = self.untouched();
        if let Some(why) = self.changes.iter().find_map(|c| c.binding.check().err()) {
            return Applied {
                outcomes,
                result: Err(format!("{why}; nothing was written")),
            };
        }
        // A file removed under one name and written under another that is the same file (a
        // rename that only changes letters' case) goes first, and the write finds no file.
        let same = |c: &Change| {
            c.after.is_none()
                && self
                    .changes
                    .iter()
                    .any(|w| w.after.is_some() && w.binding.file == c.binding.file)
        };
        let gone: Vec<Id> = self
            .changes
            .iter()
            .filter(|c| same(c))
            .filter_map(|c| c.binding.file)
            .collect();
        let mut order: Vec<usize> = (0..self.changes.len()).collect();
        order.sort_by_key(|&n| {
            let change = &self.changes[n];
            match (same(change), change.after.is_some()) {
                (true, _) => 0,
                (false, true) => 1,
                (false, false) => 2,
            }
        });
        let mut failed = None;
        for n in order {
            let change = &self.changes[n];
            let replaced =
                change.after.is_some() && change.binding.file.is_some_and(|f| gone.contains(&f));
            let (file, before) = match replaced {
                true => (None, None),
                false => (change.binding.file, change.before.as_deref()),
            };
            match write(change, &self.copies[n].id, file, before) {
                Ok(()) => outcomes[n].state = State::Done,
                Err(e) => {
                    outcomes[n].state = state(change);
                    failed = Some(format!("{}: {e}", change.binding.path.display()));
                    break;
                }
            }
        }
        let result = match failed {
            None => Ok(()),
            Some(why) => {
                let mut said = format!("the change stopped: {why}");
                for (change, outcome) in self.changes.iter().zip(&outcomes) {
                    let state = match outcome.state {
                        State::Done => "changed",
                        State::NotDone => "not changed",
                        State::Unknown => "unknown, look at it",
                    };
                    said.push_str(&format!("\n{}: {state}", change.label));
                }
                Err(said)
            }
        };
        Applied { outcomes, result }
    }
}

/// Keeps, writes and reports `changes`. `Ok` with the operation when a file is, or may be,
/// other than it was; the error says what did not happen.
pub fn apply(changes: Vec<Change>, journal: &dyn Journal) -> (Option<String>, Result<(), String>) {
    let prepared = match prepare(journal.home(), changes) {
        Ok(Some(prepared)) => prepared,
        Ok(None) => return (None, Ok(())),
        Err(why) => return (None, Err(why)),
    };
    if let Err(why) = journal.keep(&prepared.operation, prepared.copies.clone()) {
        journal.changed(&prepared.operation, prepared.untouched());
        return (
            None,
            Err(format!(
                "the earlier content could not be kept, so nothing was written: {why}"
            )),
        );
    }
    let applied = prepared.commit();
    let operation = applied.touched().then(|| prepared.operation.clone());
    journal.changed(&prepared.operation, applied.outcomes);
    (operation, applied.result)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Mutex;

    /// A service that keeps everything in memory.
    #[derive(Default)]
    pub struct Ledger(pub Mutex<Vec<Copy>>);

    impl Journal for Ledger {
        fn home(&self) -> &Path {
            Path::new("/")
        }

        fn keep(&self, _operation: &str, copies: Vec<Copy>) -> Result<(), String> {
            self.0.lock().unwrap().extend(copies);
            Ok(())
        }

        fn changed(&self, _operation: &str, _files: Vec<Outcome>) {}
    }
}
