//! The notes vault: one folder of the person's notes. No bot writes it: every process the
//! service starts is kept from writing it by the system (`limit`), bots read it through the
//! service, and the service alone writes a note, after the person has looked at the change and
//! approved it. Everything here but `protected`, `rules` and the identity checks reads or
//! writes the disk and runs off the service's own thread.

use proto::dir::Dir;
use proto::vault::{MAX_NOTE, note_path};
use std::fmt::Write as _;
use std::io::{self, Read};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::RwLock;

/// The folder of the vault, as it was chosen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Vault {
    pub id: String,
    /// Its real path: no link, spelled as on the disk.
    pub path: PathBuf,
    /// Which folder it is, whatever its path says later.
    pub ino: u64,
}

const GONE: &str = "the vault is not where it was chosen: choose it again in Settings";

static PROTECTED: RwLock<Option<Vault>> = RwLock::new(None);

/// From now on every process that is started is kept from writing `vault`.
pub fn protect(vault: Option<Vault>) {
    *PROTECTED.write().unwrap_or_else(|e| e.into_inner()) = vault;
}

pub fn protected() -> Option<Vault> {
    PROTECTED.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Which folder or file `path` and each folder above it is.
fn chain(path: &Path) -> Vec<(u64, u64)> {
    let real = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    real.ancestors()
        .filter_map(|p| p.symlink_metadata().ok())
        .map(|m| (m.dev(), m.ino()))
        .collect()
}

impl Vault {
    /// Whether `path` is the vault or lies in it, however it is spelled or linked to.
    pub fn holds(&self, path: &Path) -> bool {
        let Ok(vault) = self.path.symlink_metadata() else {
            return path.starts_with(&self.path);
        };
        let real = path
            .ancestors()
            .find(|p| p.exists())
            .unwrap_or(Path::new("/"));
        chain(real).contains(&(vault.dev(), vault.ino()))
    }

    /// Whether the folder `folder` is the vault, lies in it, or holds it.
    pub fn overlaps(&self, folder: &Path) -> bool {
        self.holds(folder)
            || folder
                .metadata()
                .is_ok_and(|m| chain(&self.path).contains(&(m.dev(), m.ino())))
    }

    /// The profile rules that come before a process's own grants: the vault is not read, but
    /// through a folder the person added for it.
    pub fn rules_before(&self) -> String {
        format!("(deny file-read* (subpath \"{}\"))\n", escaped(&self.path))
    }

    /// The rules that come after every grant: hidden folders stay closed, nothing writes the
    /// vault, and nothing renames or replaces a folder above it.
    pub fn rules_after(&self) -> String {
        let regex: String = self
            .path
            .to_string_lossy()
            .chars()
            .flat_map(|c| {
                let special = "\\.^$*+?()[]{}|".contains(c);
                special.then_some('\\').into_iter().chain([c])
            })
            .collect();
        let hidden = crate::limit::escape_sbpl_string(&format!("^{regex}/(.*/)?\\.[^/]*(/.*)?$"));
        let mut rules = format!(
            "(deny file-read* (regex \"{hidden}\"))\n(deny file-write* (subpath \"{}\"))\n",
            escaped(&self.path)
        );
        for above in self.path.ancestors().skip(1) {
            if above.parent().is_some() {
                let _ = writeln!(rules, "(deny file-write* (literal \"{}\"))", escaped(above));
            }
        }
        rules
    }

    /// Whether the folder that was chosen is still at its place, by what the system says of
    /// it: nothing is opened, so this may be asked on the service's own thread.
    pub fn there(&self) -> Result<(), String> {
        let meta = self.path.symlink_metadata().map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => format!("{GONE} ({e})"),
            _ => format!("the vault's folder cannot be looked at: {e}"),
        })?;
        // Under another spelling than the system's, the rules that protect it match nothing.
        let spelled = proto::dir::real_path(&self.path).is_ok_and(|real| real == self.path);
        if meta.is_dir() && meta.ino() == self.ino && spelled {
            Ok(())
        } else {
            Err(GONE.into())
        }
    }

    /// The vault's own folder, if it is still the one that was chosen.
    pub fn open(&self) -> Result<Dir, String> {
        self.there()?;
        let dir = Dir::open_exact(&self.path)
            .map_err(|e| format!("the vault's folder cannot be opened: {e}"))?;
        match dir.id() {
            Ok((_, ino)) if ino == self.ino => Ok(dir),
            _ => Err(GONE.into()),
        }
    }

    /// A file of the vault with a second name elsewhere: what has it there may write it, and
    /// no limit on the vault's folder stops that.
    pub fn second_name(&self) -> Option<String> {
        let mut found = None;
        let root = self.open().ok()?;
        walk(
            &root,
            "",
            true,
            &mut Looked::default(),
            &mut |dir, name, path| {
                let file = dir.regular(name).ok().flatten();
                if file.is_some_and(|f| f.metadata().is_ok_and(|m| m.nlink() > 1)) {
                    found = Some(path.to_owned());
                }
                found.is_none()
            },
        );
        found
    }
}

fn escaped(path: &Path) -> String {
    crate::limit::escape_sbpl_string(&path.to_string_lossy())
}

/// The folder a person chose, as a vault without an id: not their home, a folder of
/// credentials, or one that holds or lies in the service's own data.
pub fn choose(chosen: &str) -> Result<Vault, String> {
    let path = crate::limit::resolve_extra_folder(chosen)
        .map_err(|why| why.replace("mounted as an extra folder", "the vault"))?;
    let dir = Dir::open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let (_, ino) = dir.id().map_err(|e| e.to_string())?;
    Ok(Vault {
        id: String::new(),
        path,
        ino,
    })
}

/// Most entries of the vault one listing or search looks at.
const MAX_ENTRIES: usize = 20_000;
/// Most notes a listing names.
const MAX_LISTED: usize = 500;
/// Most lines a search gives back.
const MAX_HITS: usize = 50;
/// Most bytes one search reads.
const MAX_SEARCHED: u64 = 32 << 20;

/// What ends a listing or a search that did not look at everything.
const CUT: &str = "(cut: there may be more)";

/// How far a `walk` got.
#[derive(Default)]
struct Looked {
    entries: usize,
    /// Something was left out: a folder with too many names, or too deep.
    cut: bool,
}

/// Calls `file` for every file under `dir`, never through a link, until it says stop (false).
/// With `hidden`, hidden folders too (but not a repository's objects, which are linked
/// together).
fn walk(
    dir: &Dir,
    at: &str,
    hidden: bool,
    looked: &mut Looked,
    file: &mut dyn FnMut(&Dir, &str, &str) -> bool,
) -> bool {
    let mut names = dir.names().unwrap_or_default();
    looked.cut |= names.len() >= proto::dir::MAX_NAMES;
    names.sort_unstable();
    for name in names {
        looked.entries += 1;
        if looked.entries > MAX_ENTRIES && !hidden {
            return false;
        }
        if !hidden && name.starts_with('.') || name == "objects" && at.ends_with(".git/") {
            continue;
        }
        let path = format!("{at}{name}");
        match dir.subdir(&name, false) {
            Ok(sub) => {
                if path.matches('/').count() >= 32 {
                    looked.cut = true;
                } else if !walk(&sub, &format!("{path}/"), hidden, looked, file) {
                    return false;
                }
            }
            Err(_) => {
                if !file(dir, &name, &path) {
                    return false;
                }
            }
        }
    }
    true
}

/// The bytes of the note `name` in `dir`: `None` if there is none; why it is not read when
/// something else has the name.
fn read_note(dir: &Dir, name: &str) -> Result<Option<Vec<u8>>, String> {
    let fail = |e: io::Error| format!("it cannot be read: {e}");
    let Some(file) = dir.regular(name).map_err(fail)? else {
        if dir.exists(name).map_err(fail)? {
            return Err("it is not a plain file (a link, a folder or a pipe)".into());
        }
        if dir.exists(&format!(".{name}.icloud")).map_err(fail)? {
            return Err("it is in the cloud and not on this Mac".into());
        }
        return Ok(None);
    };
    if file.metadata().map_err(fail)?.nlink() != 1 {
        return Err("it has a second name elsewhere (a hard link)".into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_NOTE as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(fail)?;
    if bytes.len() > MAX_NOTE {
        return Err(format!("it is larger than {} KiB", MAX_NOTE >> 10));
    }
    if std::str::from_utf8(&bytes).is_err() || bytes.contains(&0) {
        return Err("it is not text".into());
    }
    Ok(Some(bytes))
}

/// A note as it is, and what a proposal was made against: the one form in which "is this still
/// what was proposed?" is asked, whenever it is asked. Two looks at a disk nothing changed are
/// equal, however the path asked for was spelled: what is on the disk is spelled as there, and
/// `missing` with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Look {
    /// Its path, spelled as on the disk where it is there.
    pub path: String,
    /// Its bytes; none when there is no such note.
    pub base: Option<Vec<u8>>,
    /// Which folder it is in (inode); none when that folder is not there.
    pub folder: Option<u64>,
    /// The folders, from the vault down, that are not there.
    pub missing: Vec<String>,
}

impl Vault {
    /// The note at `path`, reached without following a link.
    pub fn look(&self, path: &str) -> Result<Look, String> {
        let (folders, name) = note_path(path)?;
        let mut dir = self.open()?;
        let mut spelled: Vec<String> = Vec::new();
        let mut missing = Vec::new();
        for (i, folder) in folders.iter().enumerate() {
            match dir.subdir(folder, false) {
                Ok(sub) => {
                    spelled.push(dir.spelled(folder).unwrap_or_else(|_| (*folder).into()));
                    dir = sub;
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    spelled.extend(folders[i..].iter().map(|f| (*f).to_owned()));
                    missing = (i..folders.len())
                        .map(|n| spelled[..=n].join("/"))
                        .collect();
                    break;
                }
                Err(e) if not_a_folder(&e) => {
                    return Err(format!("`{folder}` is not a plain folder: {e}"));
                }
                Err(e) => return Err(format!("the folder `{folder}` cannot be opened: {e}")),
            }
        }
        let (base, folder) = if missing.is_empty() {
            let base = read_note(&dir, name)?;
            (base, Some(dir.id().map_err(|e| e.to_string())?.1))
        } else {
            (None, None)
        };
        spelled.push(match base {
            Some(_) => dir.spelled(name).unwrap_or_else(|_| name.into()),
            None => name.into(),
        });
        let path = spelled.join("/");
        note_path(&path)?;
        Ok(Look {
            path,
            base,
            folder,
            missing,
        })
    }

    /// The paths of the notes, `MAX_LISTED` at most.
    pub fn list(&self) -> Result<String, String> {
        let mut notes = Vec::new();
        let mut looked = Looked::default();
        let all = walk(
            &self.open()?,
            "",
            false,
            &mut looked,
            &mut |dir, name, path| {
                if note_path(path).is_ok() && matches!(dir.read(name), Ok(Some(_))) {
                    notes.push(path.to_owned());
                }
                notes.len() < MAX_LISTED
            },
        );
        if !all || looked.cut {
            notes.push(CUT.into());
        }
        Ok(notes.join("\n"))
    }

    /// The lines of the notes that hold `query`, letter case aside.
    pub fn search(&self, query: &str) -> Result<String, String> {
        let query = query.to_lowercase();
        if query.is_empty() {
            return Err("say what to search for".into());
        }
        let mut hits = String::new();
        let (mut count, mut bytes) = (0, 0u64);
        let mut looked = Looked::default();
        let all = walk(
            &self.open()?,
            "",
            false,
            &mut looked,
            &mut |dir, name, path| {
                if note_path(path).is_err() {
                    return true;
                }
                let Ok(Some(text)) = read_note(dir, name) else {
                    return true;
                };
                bytes += text.len() as u64;
                for (number, line) in String::from_utf8_lossy(&text).lines().enumerate() {
                    if count < MAX_HITS && line.to_lowercase().contains(&query) {
                        let line: String = line.chars().take(200).collect();
                        let _ = writeln!(hits, "{path}:{}: {line}", number + 1);
                        count += 1;
                    }
                }
                count < MAX_HITS && bytes < MAX_SEARCHED
            },
        );
        if !all || looked.cut {
            hits.push_str(CUT);
        }
        Ok(hits)
    }
}

/// One approved change to write, or to take back.
#[derive(Clone, Debug)]
pub struct Job {
    pub id: String,
    /// The note as the person was shown the change against it. `base` is the note before the
    /// change (none for a new one); the `missing` folders are made for it.
    pub note: Look,
    pub content: Vec<u8>,
}

/// What came of writing.
#[derive(Debug, PartialEq, Eq)]
pub enum Wrote {
    Done,
    /// The note or its folder is not what it was: nothing was changed.
    Changed(String),
    /// It could not be done: nothing was changed.
    Failed(String),
    /// It cannot be said what the note holds because of this.
    Unsure(String),
}

/// In a debug build, a test holds the writer between two steps, or ends the service there, by
/// files in the folder `BATE_VAULT_GATE` names.
fn gate(undo: bool, step: &str) {
    if cfg!(debug_assertions)
        && let Some(gates) = std::env::var_os("BATE_VAULT_GATE")
    {
        let step = if undo {
            format!("undo-{step}")
        } else {
            step.into()
        };
        let gates = PathBuf::from(gates);
        if gates.join(format!("crash-{step}")).exists() {
            std::process::abort();
        }
        if gates.join(&step).exists() {
            let _ = std::fs::write(gates.join(format!("at-{step}")), "");
            let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
            while gates.join(&step).exists() && std::time::Instant::now() < until {
                std::thread::yield_now();
            }
            let _ = std::fs::remove_file(gates.join(format!("at-{step}")));
        }
    }
}

/// The folder of the note of `job`, and the folders that were made to reach it.
fn folder_of(vault: &Vault, job: &Job, create: bool) -> Result<(Dir, Vec<(Dir, String)>), Wrote> {
    let (folders, _) = note_path(&job.note.path).map_err(Wrote::Failed)?;
    let mut dir = vault.open().map_err(Wrote::Failed)?;
    let mut made: Vec<(Dir, String)> = Vec::new();
    for (i, folder) in folders.iter().enumerate() {
        let next = match dir.subdir(folder, false) {
            Ok(_) if create && job.note.missing.contains(&folders[..=i].join("/")) => {
                return Err(unmake(made, "its folder was made since"));
            }
            Ok(sub) => sub,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                if !create || !job.note.missing.contains(&folders[..=i].join("/")) {
                    return Err(unmake(made, "its folder was removed or moved"));
                }
                match dir
                    .mkdir(folder, 0o755)
                    .and_then(|()| dir.subdir(folder, false))
                {
                    Ok(sub) => {
                        let kept = dir
                            .subdir(".", false)
                            .map_err(|e| Wrote::Failed(e.to_string()))?;
                        made.push((kept, (*folder).to_owned()));
                        sub
                    }
                    Err(e) => {
                        unmake(made, "");
                        return Err(Wrote::Failed(format!("a folder could not be made: {e}")));
                    }
                }
            }
            Err(e) if not_a_folder(&e) => {
                return Err(unmake(made, "a link or a file stands where its folder was"));
            }
            // A recovery must not take this for a folder that is not there.
            Err(e) => {
                unmake(made, "");
                return Err(Wrote::Failed(format!("its folder cannot be opened: {e}")));
            }
        };
        dir = next;
    }
    Ok((dir, made))
}

/// Whether opening a folder failed because what has its name is a link or no folder.
fn not_a_folder(e: &io::Error) -> bool {
    matches!(e.raw_os_error(), Some(libc::ENOTDIR | libc::ELOOP))
}

/// Removes the folders that were made, deepest first; one that has something in it stays.
fn unmake(made: Vec<(Dir, String)>, why: &str) -> Wrote {
    for (parent, name) in made.into_iter().rev() {
        let _ = parent.rmdir(&name);
    }
    Wrote::Changed(why.into())
}

/// Whether the folder `dir` is still the one the note's path leads to.
fn still_there(vault: &Vault, path: &str, dir: &Dir) -> bool {
    let Ok((folders, _)) = note_path(path) else {
        return false;
    };
    let reached = vault.open().ok().and_then(|root| {
        folders
            .iter()
            .try_fold(root, |dir, folder| dir.subdir(folder, false).ok())
    });
    reached.is_some_and(|reached| matches!((reached.id(), dir.id()), (Ok(a), Ok(b)) if a == b))
}

/// Keeps the file `name`, which nobody may lose, beside the note under a name that says so.
/// Nothing is said when there is no file of that name.
fn keep_aside(dir: &Dir, name: &str, note: &str) -> Option<String> {
    if !dir.exists(name).unwrap_or(false) {
        return None;
    }
    let stem = note.strip_suffix(".md").unwrap_or(note);
    for n in 1..100 {
        let aside = format!("{stem} (kept by Bate {n}).md");
        if dir.rename_new(name, &aside).is_ok() {
            return Some(format!(
                "a text Bate did not expect there is kept as `{aside}`"
            ));
        }
    }
    Some(format!(
        "a text Bate did not expect there is kept as the hidden file `{name}`"
    ))
}

fn tmp_name(job: &Job) -> String {
    format!(".bate-{}.tmp", job.id)
}

/// Puts `new` where `old` is expected (none: no file), in the folder `dir`. What is there is
/// looked at last thing, and again after the step that takes its place: something else is put
/// back. What remains: a program that holds the old note open and writes into it after that
/// second look loses that write; the earlier text stays in the kept copy.
fn exchange(
    vault: &Vault,
    job: &Job,
    dir: &Dir,
    old: Option<&[u8]>,
    new: Option<&[u8]>,
    undo: bool,
) -> Wrote {
    let Ok((_, name)) = note_path(&job.note.path) else {
        return Wrote::Failed("not a note".into());
    };
    let tmp = tmp_name(job);
    let fail = |e: io::Error| Wrote::Failed(format!("it could not be written: {e}"));
    let as_expected = || match read_note(dir, name) {
        Ok(now) if now.as_deref() == old => Ok(()),
        Ok(None) => Err(Wrote::Changed("the note was removed or moved".into())),
        Ok(Some(_)) if old.is_none() => Err(Wrote::Changed("a note was made there since".into())),
        Ok(Some(_)) => Err(Wrote::Changed("the note changed".into())),
        Err(why) => Err(Wrote::Changed(why)),
    };
    let dropped = |why: Wrote| {
        if new.is_some() {
            let _ = dir.remove(&tmp);
        }
        why
    };
    if let Err(why) = as_expected() {
        return why;
    }
    gate(undo, "checked");
    if let Some(new) = new
        && let Err(e) = dir.stage(&tmp, new, old.map(|_| name))
    {
        return fail(e);
    }
    if !still_there(vault, &job.note.path, dir) {
        return dropped(Wrote::Changed("its folder was moved or replaced".into()));
    }
    if let Err(why) = as_expected() {
        return dropped(why);
    }
    gate(undo, "staged");
    let taken = match (old, new) {
        (None, _) => dir.rename_new(&tmp, name),
        (Some(_), None) => dir.rename_own(name, &tmp),
        (Some(_), Some(_)) => match dir.swap(&tmp, name) {
            // A volume that cannot exchange two names: a rename, right after a last look.
            Err(e) if e.raw_os_error() == Some(libc::ENOTSUP) => match as_expected() {
                Ok(()) => dir.rename(&tmp, name),
                Err(why) => return dropped(why),
            },
            swapped => swapped,
        },
    };
    if let Err(e) = taken {
        return dropped(match e.kind() {
            io::ErrorKind::AlreadyExists => Wrote::Changed("a note was made there since".into()),
            io::ErrorKind::NotFound if old.is_some() && !dir.exists(name).unwrap_or(true) => {
                Wrote::Changed("the note was removed or moved".into())
            }
            _ => fail(e),
        });
    }
    gate(undo, "swapped");
    // What had the name is now at `tmp`: it must be what was expected.
    let displaced = old.is_none() || !dir.exists(&tmp).unwrap_or(true) || {
        matches!(read_note(dir, &tmp), Ok(Some(taken)) if Some(taken.as_slice()) == old)
    };
    let moved = !still_there(vault, &job.note.path, dir);
    if !displaced || moved {
        let why = if moved {
            "its folder was moved or replaced"
        } else {
            "the note changed"
        };
        return put_back(dir, name, &tmp, old, new, why);
    }
    if old.is_some() {
        let _ = dir.remove(&tmp);
    }
    if let Err(e) = dir.sync() {
        return Wrote::Unsure(format!(
            "the change was made, but the folder could not be flushed: {e}"
        ));
    }
    gate(undo, "written");
    Wrote::Done
}

/// Takes back the step of `exchange` that found something else than it expected.
fn put_back(
    dir: &Dir,
    name: &str,
    tmp: &str,
    old: Option<&[u8]>,
    new: Option<&[u8]>,
    why: &str,
) -> Wrote {
    let back = match (old, new) {
        (None, _) => dir.rename_own(name, tmp),
        (Some(_), None) => dir.rename_new(tmp, name),
        (Some(_), Some(_)) => dir.swap(tmp, name),
    };
    if let Err(e) = back {
        let mut said = format!("{why}; it could not be put back ({e})");
        // Only what is there to be seen is said to be.
        if old.is_some()
            && let Some(kept) = keep_aside(dir, tmp, name)
        {
            let _ = write!(said, "; {kept}");
        }
        if matches!(read_note(dir, name), Ok(Some(there)) if Some(there.as_slice()) == new) {
            said.push_str("; the new text is in the note, in the folder it was written to");
        }
        return Wrote::Unsure(said);
    }
    // What is at `tmp` now is what was written here, unless somebody wrote it meanwhile.
    let mut said = why.to_owned();
    if dir.exists(tmp).unwrap_or(false) {
        let mine = new.or(old);
        if matches!(read_note(dir, tmp), Ok(Some(there)) if Some(there.as_slice()) == mine) {
            let _ = dir.remove(tmp);
        } else if let Some(kept) = keep_aside(dir, tmp, name) {
            let _ = write!(said, "; {kept}");
        }
    }
    let _ = dir.sync();
    Wrote::Changed(said)
}

impl Vault {
    /// Writes an approved change.
    pub fn apply(&self, job: &Job) -> Wrote {
        gate(false, "claimed");
        // The same question as when it was listed. What cannot be looked at now is refused
        // below, where each step says why.
        if self.look(&job.note.path).is_ok_and(|now| now != job.note) {
            return Wrote::Changed("the note or its folder changed".into());
        }
        let (dir, made) = match folder_of(self, job, true) {
            Ok(found) => found,
            Err(why) => return why,
        };
        if job
            .note
            .folder
            .is_some_and(|ino| dir.id().map_or(true, |id| id.1 != ino))
        {
            return unmake(made, "its folder was replaced");
        }
        let wrote = exchange(
            self,
            job,
            &dir,
            job.note.base.as_deref(),
            Some(&job.content),
            false,
        );
        if matches!(wrote, Wrote::Changed(_) | Wrote::Failed(_)) {
            unmake(made, "");
        }
        wrote
    }

    /// Takes an applied change back: the earlier bytes, or no note where there was none. Only
    /// while the note holds exactly what was applied.
    pub fn undo(&self, job: &Job) -> Wrote {
        gate(true, "claimed");
        let (dir, _) = match folder_of(self, job, false) {
            Ok(found) => found,
            Err(why) => return why,
        };
        let wrote = exchange(
            self,
            job,
            &dir,
            Some(&job.content),
            job.note.base.as_deref(),
            true,
        );
        if wrote == Wrote::Done && job.note.base.is_none() {
            self.remove_made(job);
        }
        wrote
    }

    /// Removes the folders that were made for a new note, deepest first, while they are empty.
    fn remove_made(&self, job: &Job) {
        for path in job.note.missing.iter().rev() {
            let (above, name) = path.rsplit_once('/').unwrap_or(("", path));
            let parent = self.open().ok().and_then(|root| {
                above
                    .split('/')
                    .filter(|p| !p.is_empty())
                    .try_fold(root, |dir, folder| dir.subdir(folder, false).ok())
            });
            if let Some(parent) = parent {
                let _ = parent.rmdir(name);
            }
        }
    }

    /// What became of a change the service stopped in the middle of. `Done`: the write (or the
    /// undo) happened; `Changed`: it did not, and the note is as before it. With it, what is to
    /// be said of a text that was in the way, whatever became of the change.
    pub fn recover(&self, job: &Job, undo: bool) -> (Wrote, Option<String>) {
        let (old, new) = if undo {
            (Some(job.content.as_slice()), job.note.base.as_deref())
        } else {
            (job.note.base.as_deref(), Some(job.content.as_slice()))
        };
        let Ok((_, name)) = note_path(&job.note.path) else {
            return (Wrote::Unsure("not a note".into()), None);
        };
        let (now, kept) = match folder_of(self, job, false) {
            Ok((dir, _)) => {
                let tmp = tmp_name(job);
                let mut kept = None;
                if dir.exists(&tmp).unwrap_or(false) {
                    // A file of this change that was left: dropped if it is a text already held.
                    let known = matches!(read_note(&dir, &tmp), Ok(Some(t))
                        if Some(t.as_slice()) == job.note.base.as_deref() || t == job.content);
                    if known {
                        let _ = dir.remove(&tmp);
                    } else {
                        kept = keep_aside(&dir, &tmp, name);
                    }
                }
                match read_note(&dir, name) {
                    Ok(now) => (now, kept),
                    Err(why) => return (Wrote::Unsure(why), kept),
                }
            }
            // No folder, no note.
            Err(Wrote::Changed(_)) => (None, None),
            Err(Wrote::Failed(why) | Wrote::Unsure(why)) => return (Wrote::Unsure(why), None),
            Err(Wrote::Done) => (None, None),
        };
        let wrote = if now.as_deref() == new {
            if undo && job.note.base.is_none() {
                self.remove_made(job);
            }
            Wrote::Done
        } else if now.as_deref() == old {
            if !undo {
                self.remove_made(job);
            }
            Wrote::Changed(match now {
                Some(_) => "Bate stopped while writing; the note is as it was before".into(),
                None => "Bate stopped while writing, and there is no note at its path".into(),
            })
        } else if old.is_none()
            && let (Some(now), Some(new)) = (now.as_deref(), new)
            && new.starts_with(now)
        {
            // A volume with no way to take a free name in one step writes under it.
            Wrote::Unsure(
                "Bate stopped while creating the note, and it holds only the first part of the \
                 new text"
                    .into(),
            )
        } else {
            Wrote::Unsure(
                "Bate stopped while writing, and the note holds neither the earlier text nor \
                 the proposed one"
                    .into(),
            )
        };
        (wrote, kept)
    }
}

/// Lines of context around a change.
const CONTEXT: usize = 3;
/// Most lines removed and added that are told apart; past it the whole middle is replaced.
const MAX_EDITS: usize = 1000;

#[derive(Clone, Copy, PartialEq)]
enum Line {
    Same,
    Gone,
    New,
}

/// The shortest edit from `a` to `b` (Myers), or none past `MAX_EDITS`.
fn edits(a: &[&str], b: &[&str]) -> Option<Vec<Line>> {
    let (n, m) = (a.len() as isize, b.len() as isize);
    let max = (n + m).min(MAX_EDITS as isize);
    let offset = max + 1;
    let mut v = vec![0isize; 2 * max as usize + 3];
    let mut trace = Vec::new();
    let down = |v: &[isize], k: isize, d: isize| {
        k == -d || k != d && v[(k - 1 + offset) as usize] < v[(k + 1 + offset) as usize]
    };
    for d in 0..=max {
        trace.push(v.clone());
        for k in (-d..=d).step_by(2) {
            let mut x = if down(&v, k, d) {
                v[(k + 1 + offset) as usize]
            } else {
                v[(k - 1 + offset) as usize] + 1
            };
            let mut y = x - k;
            while x < n && y < m && a[x as usize] == b[y as usize] {
                x += 1;
                y += 1;
            }
            v[(k + offset) as usize] = x;
            if x >= n && y >= m {
                let (mut x, mut y) = (n, m);
                let mut out = Vec::new();
                for d in (0..=d).rev() {
                    let v = &trace[d as usize];
                    let k = x - y;
                    let (px, py) = if d == 0 {
                        (0, 0)
                    } else {
                        let pk = if down(v, k, d) { k + 1 } else { k - 1 };
                        let px = v[(pk + offset) as usize];
                        (px, px - pk)
                    };
                    while x > px && y > py {
                        out.push(Line::Same);
                        x -= 1;
                        y -= 1;
                    }
                    if d > 0 {
                        out.push(if x == px { Line::New } else { Line::Gone });
                    }
                    (x, y) = (px, py);
                }
                out.reverse();
                return Some(out);
            }
        }
    }
    None
}

/// The whole change from `base` to `new` as a unified diff, every character that would not
/// show written out.
pub fn diff(base: &[u8], new: &[u8]) -> String {
    let (base, new) = (String::from_utf8_lossy(base), String::from_utf8_lossy(new));
    let a: Vec<&str> = base.split_inclusive('\n').collect();
    let b: Vec<&str> = new.split_inclusive('\n').collect();
    let head = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let tail = a[head..]
        .iter()
        .rev()
        .zip(b[head..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let (am, bm) = (&a[head..a.len() - tail], &b[head..b.len() - tail]);
    let middle = edits(am, bm).unwrap_or_else(|| {
        std::iter::repeat_n(Line::Gone, am.len())
            .chain(std::iter::repeat_n(Line::New, bm.len()))
            .collect()
    });
    let lines: Vec<Line> = std::iter::repeat_n(Line::Same, head)
        .chain(middle)
        .chain(std::iter::repeat_n(Line::Same, tail))
        .collect();
    // Where each line is in the old and the new text.
    let mut at = Vec::with_capacity(lines.len());
    let (mut i, mut j) = (0usize, 0usize);
    for line in &lines {
        at.push((i, j));
        i += usize::from(*line != Line::New);
        j += usize::from(*line != Line::Gone);
    }
    let mut out = String::new();
    let mut next = 0;
    while let Some(first) = (next..lines.len()).find(|&n| lines[n] != Line::Same) {
        let start = first.saturating_sub(CONTEXT).max(next);
        let mut last = first;
        for (n, line) in lines.iter().enumerate().skip(first + 1) {
            if *line != Line::Same {
                if n - last > 2 * CONTEXT {
                    break;
                }
                last = n;
            }
        }
        let end = (last + 1 + CONTEXT).min(lines.len());
        let old = lines[start..end]
            .iter()
            .filter(|l| **l != Line::New)
            .count();
        let now = lines[start..end]
            .iter()
            .filter(|l| **l != Line::Gone)
            .count();
        let (i, j) = at[start];
        let _ = writeln!(
            out,
            "@@ -{},{old} +{},{now} @@",
            i + usize::from(old > 0),
            j + usize::from(now > 0)
        );
        for n in start..end {
            let (sign, text) = match lines[n] {
                Line::Same => (' ', a[at[n].0]),
                Line::Gone => ('-', a[at[n].0]),
                Line::New => ('+', b[at[n].1]),
            };
            let text = text.strip_suffix('\n').unwrap_or(text);
            out.push(sign);
            for c in proto::brief::shown_text(text).chars() {
                if proto::vault::invisible(c) {
                    out.extend(c.escape_unicode());
                } else {
                    out.push(c);
                }
            }
            out.push('\n');
        }
        next = end;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_diff_shows_every_changed_line_and_nothing_else_changed() {
        let old = "a\nb\nc\nd\ne\nf\ng\nh\ni\nj\nk\nl\n";
        let new = "a\nB\nc\nd\ne\nf\ng\nh\ni\nj\nk\nl\nm\r\n";
        assert_eq!(
            diff(old.as_bytes(), new.as_bytes()),
            "@@ -1,5 +1,5 @@\n a\n-b\n+B\n c\n d\n e\n@@ -10,3 +10,4 @@\n j\n k\n l\n+m\\r\n"
        );
        assert_eq!(diff(b"", b"x"), "@@ -0,0 +1,1 @@\n+x\n");
    }
}
