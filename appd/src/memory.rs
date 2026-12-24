//! Memory, for the window's panel: the Markdown files in `memory/` in a bot's folder, or in
//! `.bate/memory/` in a project's. A bot writes there too and can swap anything for a link at
//! any moment, so the folder is held open (`proto::dir::Dir`) and only plain files directly in it are
//! listed, read or replaced.

use crate::paths;
use crate::store::Store;
use proto::dir::Dir;
use proto::memory::{DIR, PROJECT, is_note_name};
use serde::Serialize;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// Most bytes of a note the panel is given: the bot may have written more.
const MAX_READ: u64 = 1024 * 1024;
/// Most bytes in one note written through the panel.
pub const MAX_NOTE: usize = 64 * 1024;
/// Most bytes read from the head of a note for its list preview line.
const PREVIEW_READ: u64 = 2048;
/// Most characters kept in a note's list preview line before adding `…`.
const MAX_PREVIEW_CHARS: usize = 140;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Note {
    pub name: String,
    pub bytes: u64,
    pub modified_ms: u64,
    pub first: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tampered: Option<bool>,
}

/// Bounded first-line preview read from an already-opened plain note file: skips leading YAML
/// frontmatter, strips leading `#` and whitespace, skips blank lines, and cuts at
/// [`MAX_PREVIEW_CHARS`] characters with `…`.
fn first_preview(file: &File) -> String {
    let mut buf = Vec::new();
    if file.take(PREVIEW_READ).read_to_end(&mut buf).is_err() {
        return String::new();
    }
    first_preview_str(&String::from_utf8_lossy(&buf))
}

fn first_preview_str(text: &str) -> String {
    let body = proto::memory::parse_frontmatter(text).body;
    let Some(line) = body.lines().find_map(|line| {
        let trimmed = line
            .trim_start_matches(|c: char| c == '#' || c.is_whitespace())
            .trim();
        (!trimmed.is_empty()).then_some(trimmed)
    }) else {
        return String::new();
    };
    // Secrets go before the cut: one cut in two would not be found afterwards.
    let line = crate::log::redact(line);
    match line.char_indices().nth(MAX_PREVIEW_CHARS) {
        Some((end, _)) => format!("{}…", &line[..end]),
        None => line,
    }
}

/// A note's name: nothing that could leave the folder or hide the file.
pub fn check_name(name: &str) -> Result<(), String> {
    if is_note_name(name) {
        Ok(())
    } else {
        Err(
            "`name` must be a file name ending in .md, at most 100 bytes, not starting with a dot"
                .into(),
        )
    }
}

fn open(bot: &str, name: &str, create: bool) -> io::Result<Dir> {
    Dir::open(&paths::bot_dir(bot))?
        .subdir(name, create)
        .map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => e,
            _ => io::Error::other(format!("`{name}` in the bot's folder is not a folder: {e}")),
        })
}

/// The folder `name` in the bot's folder, held open. `None`: there is none. An error if a link
/// or a file has that name.
pub fn folder(bot: &str, name: &str) -> io::Result<Option<Dir>> {
    match open(bot, name, false) {
        Ok(dir) => Ok(Some(dir)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// The same, made first if missing. An error too if the bot takes it away in between.
pub fn made(bot: &str, name: &str) -> io::Result<Dir> {
    open(bot, name, true)
}

/// Where notes are kept: a folder and the folders in it down to the notes'.
pub struct Place(PathBuf, &'static [&'static str]);

impl Place {
    pub fn bot(bot: &str) -> Place {
        Place(paths::bot_dir(bot), &[DIR])
    }

    /// `folder`: the project's, kept by its real path, so nothing above it is a link.
    pub fn project(folder: &str) -> Place {
        Place(folder.into(), &[PROJECT, DIR])
    }

    /// The full path of the notes' folder, which is how copies of its notes are found. The
    /// folder in the bot's or the project's is the service's own, so nothing above it is a link
    /// that matters; what lies beyond it is not looked up.
    fn folder(&self) -> PathBuf {
        let base = self.0.canonicalize().unwrap_or_else(|_| self.0.clone());
        self.1.iter().fold(base, |dir, part| dir.join(part))
    }

    /// The full path of the note `name`.
    pub fn path(&self, name: &str) -> String {
        self.folder().join(name).to_string_lossy().into_owned()
    }

    /// If `path` names a plain `.md` note inside this place (`memory/<name>` or
    /// `memory/sites/<host>.md`), returns its note name.
    pub fn note_name_of(&self, path: &str) -> Option<String> {
        let candidate = Path::new(path);
        let canonical = self.folder();
        let raw = self
            .1
            .iter()
            .fold(self.0.clone(), |dir, part| dir.join(part));
        let rel = candidate
            .strip_prefix(&canonical)
            .or_else(|_| candidate.strip_prefix(&raw))
            .ok()?;
        let name = rel.to_str()?;
        is_note_name(name).then(|| name.to_owned())
    }

    /// The notes' folder held open, made first if `create`; `None`: there is none.
    fn dir(&self, create: bool) -> io::Result<Option<Dir>> {
        let mut dir = Dir::open(&self.0)?;
        for part in self.1 {
            dir = match dir.subdir(part, create) {
                Ok(dir) => dir,
                Err(e) if e.kind() == io::ErrorKind::NotFound && !create => return Ok(None),
                Err(e) => return Err(io::Error::other(format!("`{part}` is not a folder: {e}"))),
            };
        }
        Ok(Some(dir))
    }
}

/// Splits a validated note name into optional subdirectory (`sites`) and leaf filename.
fn split_note(name: &str) -> (Option<&str>, &str) {
    match name.strip_prefix("sites/") {
        Some(leaf) => (Some(proto::memory::SITES_DIR), leaf),
        None => (None, name),
    }
}

/// Opens the directory holding `name` (`memory/` or `memory/sites/`).
fn note_dir(place: &Place, name: &str, create: bool) -> io::Result<Option<Dir>> {
    let Some(base) = place.dir(create)? else {
        return Ok(None);
    };
    let (sub, _) = split_note(name);
    match sub {
        Some(sub) => match base.subdir(sub, create) {
            Ok(d) => Ok(Some(d)),
            Err(e) if e.kind() == io::ErrorKind::NotFound && !create => Ok(None),
            Err(e) => Err(e),
        },
        None => Ok(Some(base)),
    }
}

/// The notes, by name (including `sites/<host>.md` site playbooks).
pub fn list(place: &Place) -> io::Result<Vec<Note>> {
    let Some(dir) = place.dir(false)? else {
        return Ok(Vec::new());
    };
    let mut notes = Vec::new();
    for name in dir.names()? {
        if !is_note_name(&name) {
            continue;
        }
        // A note the bot removes meanwhile, or anything that is not a plain file, is skipped.
        let Ok(Some(file)) = dir.read(&name) else {
            continue;
        };
        let meta = file.metadata()?;
        let modified = meta.modified()?.duration_since(UNIX_EPOCH);
        let first = first_preview(&file);
        notes.push(Note {
            name,
            bytes: meta.len(),
            modified_ms: modified.map_or(0, |d| d.as_millis() as u64),
            first,
            origin: None,
            tampered: None,
        });
    }
    if let Ok(sites) = dir.subdir(proto::memory::SITES_DIR, false) {
        for leaf in sites.names()? {
            let full = format!("{}/{leaf}", proto::memory::SITES_DIR);
            if !is_note_name(&full) {
                continue;
            }
            let Ok(Some(file)) = sites.read(&leaf) else {
                continue;
            };
            let meta = file.metadata()?;
            let modified = meta.modified()?.duration_since(UNIX_EPOCH);
            let first = first_preview(&file);
            notes.push(Note {
                name: full,
                bytes: meta.len(),
                modified_ms: modified.map_or(0, |d| d.as_millis() as u64),
                first,
                origin: None,
                tampered: None,
            });
        }
    }
    notes.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(notes)
}

/// The note's text; `None` if there is no such note.
pub fn read(place: &Place, name: &str) -> io::Result<Option<String>> {
    let (_, leaf) = split_note(name);
    let Some(file) = note_dir(place, name, false)?
        .map(|dir| dir.read(leaf))
        .transpose()?
        .flatten()
    else {
        return Ok(None);
    };
    let mut bytes = Vec::new();
    file.take(MAX_READ).read_to_end(&mut bytes)?;
    Ok(Some(String::from_utf8_lossy(&bytes).into()))
}

/// Streams the SHA-256 hex digest of a plain note file in `place` without following symlinks.
/// Returns `None` if no such plain file exists or if the file exceeds `MAX_READ` bytes.
pub fn sha256(place: &Place, name: &str) -> io::Result<Option<String>> {
    let (_, leaf) = split_note(name);
    let Some(file) = note_dir(place, name, false)?
        .map(|dir| dir.read(leaf))
        .transpose()?
        .flatten()
    else {
        return Ok(None);
    };
    let mut limited = file.take(MAX_READ + 1);
    let mut ctx = ring::digest::Context::new(&ring::digest::SHA256);
    let mut buf = [0u8; 8192];
    let mut total: u64 = 0;
    loop {
        let n = limited.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > MAX_READ {
            return Ok(None);
        }
        ctx.update(&buf[..n]);
    }
    Ok(Some(proto::undo::hex(ctx.finish().as_ref())))
}

/// Creates or replaces the note. The new file takes the name's place, so a link the bot left
/// under that name is replaced, not followed.
pub fn write(place: &Place, name: &str, bytes: &[u8]) -> io::Result<()> {
    let (_, leaf) = split_note(name);
    note_dir(place, name, true)?
        .expect("made")
        .put(leaf, bytes, None)
}

/// The note's bytes as they are, to keep before it is replaced or removed; `None`: no plain
/// file, or one over `proto::undo::MAX_FILE`.
pub fn current(place: &Place, name: &str) -> io::Result<Option<Vec<u8>>> {
    let (_, leaf) = split_note(name);
    let Some(file) = note_dir(place, name, false)?
        .map(|d| d.read(leaf))
        .transpose()?
        .flatten()
    else {
        return Ok(None);
    };
    let mut bytes = Vec::new();
    file.take(proto::undo::MAX_FILE + 1)
        .read_to_end(&mut bytes)?;
    Ok((bytes.len() as u64 <= proto::undo::MAX_FILE).then_some(bytes))
}

/// A note that is gone, and its newest earlier version.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Deleted {
    pub name: String,
    pub bytes: u64,
    pub at_ms: u64,
    pub by: String,
    pub id: String,
}

/// The notes of `place` that have an earlier version and are not there now, newest first.
pub fn deleted(place: &Place, store: &Store) -> Result<Vec<Deleted>, String> {
    let dir = place.folder();
    let dir = dir.to_string_lossy();
    let mut gone = Vec::new();
    for (path, version) in store.latest_under(&dir).map_err(|e| e.to_string())? {
        let name = &path[dir.len() + 1..];
        if !is_note_name(name) {
            continue;
        }
        let (_, leaf) = split_note(name);
        let there = match note_dir(place, name, false) {
            Ok(Some(dir)) => dir.read(leaf).map_err(|e| e.to_string())?.is_some(),
            Ok(None) => false,
            Err(e) => return Err(e.to_string()),
        };
        if !there {
            gone.push(Deleted {
                name: name.to_owned(),
                bytes: version.bytes,
                at_ms: version.at_ms,
                by: version.by,
                id: version.id,
            });
        }
    }
    Ok(gone)
}

/// Removes the note (or the link under its name); false if there was none.
pub fn delete(place: &Place, name: &str) -> io::Result<bool> {
    let (_, leaf) = split_note(name);
    match note_dir(place, name, false)? {
        Some(dir) => dir.remove(leaf),
        None => Ok(false),
    }
}

/// Searches all notes in `place` matching `query` (case-insensitive substring in name or content).
pub fn matching(place: &Place, query: &str) -> io::Result<Vec<String>> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return Ok(Vec::new());
    }
    let mut hits = Vec::new();
    for note in list(place)? {
        if note.name.to_ascii_lowercase().contains(&q) {
            hits.push(note.name);
            continue;
        }
        if let Some(text) = read(place, &note.name)?
            && text.to_ascii_lowercase().contains(&q)
        {
            hits.push(note.name);
        }
    }
    Ok(hits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::symlink;

    #[test]
    fn sha256_hashes_plain_file_refuses_symlinks_and_caps_at_max_read() {
        let root = std::env::temp_dir().join(format!("appd-mem-sha256-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mem_dir = root.join(DIR);
        std::fs::create_dir_all(&mem_dir).unwrap();
        let place = Place(root.clone(), &[DIR]);

        // Plain file hashes cleanly.
        let body = b"hello provenance";
        std::fs::write(mem_dir.join("ok.md"), body).unwrap();
        assert_eq!(
            sha256(&place, "ok.md").unwrap(),
            Some(proto::undo::digest(body))
        );

        // Symlink inside memory/ is refused and returns Ok(None).
        let outside = root.join("outside.md");
        std::fs::write(&outside, b"outside secret").unwrap();
        symlink(&outside, mem_dir.join("link.md")).unwrap();
        assert_eq!(sha256(&place, "link.md").unwrap(), None);

        // Exact MAX_READ bytes hashes cleanly; MAX_READ + 1 bytes returns Ok(None).
        let exact = vec![b'a'; MAX_READ as usize];
        std::fs::write(mem_dir.join("exact.md"), &exact).unwrap();
        assert_eq!(
            sha256(&place, "exact.md").unwrap(),
            Some(proto::undo::digest(&exact))
        );

        let over = vec![b'b'; MAX_READ as usize + 1];
        std::fs::write(mem_dir.join("over.md"), &over).unwrap();
        assert_eq!(sha256(&place, "over.md").unwrap(), None);

        std::fs::remove_dir_all(&root).unwrap();
    }

    struct TempDir(PathBuf);

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn temp_place(tag: &str) -> (TempDir, Place) {
        let root = std::env::temp_dir().join(format!(
            "bate-memory-test-{tag}-{}-{}",
            std::process::id(),
            crate::sys::random_hex(6)
        ));
        fs::create_dir_all(root.join(PROJECT).join(DIR)).unwrap();
        let place = Place::project(&root.to_string_lossy());
        (TempDir(root), place)
    }

    #[test]
    fn first_preview_strips_headings_and_blank_lines() {
        assert_eq!(first_preview_str("# Build\n\nrun make"), "Build");
        assert_eq!(
            first_preview_str("\n\n  ###   Prefers tabs  \nmore"),
            "Prefers tabs"
        );
        assert_eq!(
            first_preview_str("---\npaths:\n  - src/**\n---\n\n# Scoped note\nbody"),
            "Scoped note"
        );
        assert_eq!(first_preview_str("#\n   \n##  "), "");
        assert_eq!(first_preview_str(""), "");
    }

    #[test]
    fn first_preview_truncates_cleanly_at_char_limit() {
        let exact = "é".repeat(MAX_PREVIEW_CHARS);
        assert_eq!(first_preview_str(&exact), exact);

        let over = format!("# {}x", "é".repeat(MAX_PREVIEW_CHARS));
        assert_eq!(
            first_preview_str(&over),
            format!("{}…", "é".repeat(MAX_PREVIEW_CHARS))
        );
    }

    #[test]
    fn list_caps_preview_read_at_2_kib_and_skips_symlinks() {
        let (root, place) = temp_place("cap-and-link");
        let mem_dir = root.0.join(PROJECT).join(DIR);

        // Blank prefix larger than PREVIEW_READ (2 KiB): text past 2 KiB is never read.
        let delayed = format!("{}Late heading\n", "\n".repeat(PREVIEW_READ as usize + 16));
        fs::write(mem_dir.join("delayed.md"), delayed).unwrap();

        // Long first line larger than PREVIEW_READ: bounded read + 140-char truncation.
        let huge = format!("# {}\n", "a".repeat(PREVIEW_READ as usize * 2));
        fs::write(mem_dir.join("huge.md"), huge).unwrap();

        // Site playbook preview is populated from the same handle too.
        fs::create_dir_all(mem_dir.join(proto::memory::SITES_DIR)).unwrap();
        fs::write(
            mem_dir
                .join(proto::memory::SITES_DIR)
                .join("example.com.md"),
            "## Site playbook\n\nClick Continue.\n",
        )
        .unwrap();

        // Symlink pointing outside memory/ is skipped and never read.
        let outside = root.0.join("outside.txt");
        fs::write(&outside, "# Outside secret\n").unwrap();
        symlink(&outside, mem_dir.join("link.md")).unwrap();

        let notes = list(&place).unwrap();
        let by_name: std::collections::HashMap<_, _> =
            notes.into_iter().map(|n| (n.name.clone(), n)).collect();

        assert!(!by_name.contains_key("link.md"));
        assert_eq!(by_name["delayed.md"].first, "");
        assert_eq!(
            by_name["huge.md"].first,
            format!("{}…", "a".repeat(MAX_PREVIEW_CHARS))
        );
        assert_eq!(by_name["sites/example.com.md"].first, "Site playbook");
    }
}
