//! Workplaces: installed packages whose program runs as a project's connector. A workplace is
//! a folder with a `workplace.json` (format in `docs/workplaces.md`). It is copied into
//! `workplaces/<name>/` in the service's home, which no bot or program can write, and a
//! fingerprint of the files is kept: when they change, the workplace is off until the person
//! looks.

use crate::core::check_connector_name;
use crate::skills::{self, Limits};
use crate::store::Workplace;
use crate::{download, egress};
use crate::{paths, sys};
use proto::dir::Dir;
use proto::skills::Skill;
use ring::digest;
use serde::{Deserialize, Serialize};
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Read};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub const FILE: &str = "workplace.json";
const MAX_MANIFEST: u64 = 64 * 1024;
/// A program may come with its libraries: more than a skill, still bounded.
const LIMITS: Limits = Limits {
    files: 2000,
    bytes: 200 * 1024 * 1024,
    depth: 12,
    what: "workplace",
};
/// Most entries in a list of the manifest, and most characters of one entry.
const MOST: usize = 50;
const LONGEST: usize = 200;
const MOST_DOWNLOADS: usize = 20;
/// What the downloads may add to the folder on top of `LIMITS`: a program's tools can be tens of
/// thousands of files (a reverse-engineering suite), nested deeper than a program's own.
const DOWNLOADED_FILES: usize = 100_000;
const DOWNLOADED_DEPTH: usize = 32;
/// The most one download may be, and the stated size cannot be more.
const LARGEST_DOWNLOAD: u64 = 16 << 30;
/// Pre-extraction caps on unpacked catalog package entries and total uncompressed bytes.
/// External tool downloads in `fetch_all` use `DOWNLOADED_FILES` and `LARGEST_DOWNLOAD`.
const MAX_UNPACKED_ENTRIES: usize = 5_000;
const MAX_UNPACKED_BYTES: u64 = 512 << 20;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub name: String,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Who says they made it: a claim in the file, which nothing checks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    pub program: Program,
    #[serde(default)]
    pub needs: Needs,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub downloads: Vec<Download>,
}

impl Manifest {
    /// What the downloads come to, the stated sizes added.
    pub fn download_bytes(&self) -> u64 {
        self.downloads.iter().map(|d| d.size).sum()
    }

    /// The hosts (with a port, if there is one) the downloads contact, each once.
    pub fn hosts(&self) -> Vec<String> {
        let mut hosts: Vec<_> = (self.downloads.iter())
            .filter_map(|d| host_of(&d.url).ok())
            .collect();
        hosts.sort();
        hosts.dedup();
        hosts
    }
}

/// A file the workplace needs that is too big to ship in its folder. Bate fetches it at
/// install, checks `size` and `sha256`, and puts it at `dest` in the workplace's folder, or,
/// with `unpack` (`tar.gz` or `zip`), unpacks the archive into the folder `dest`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Download {
    pub url: String,
    pub size: u64,
    pub sha256: String,
    pub dest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unpack: Option<String>,
}

/// `command` is a path in the workplace's folder, or a name on the service's `PATH`; `args`
/// start there too.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Program {
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
}

/// What the person is shown before switching the workplace on. The program is held to the hosts
/// (see `egress`); the other needs are shown only.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Needs {
    #[serde(default)]
    pub folders: Vec<String>,
    #[serde(default)]
    pub hosts: Vec<String>,
    #[serde(default)]
    pub commands: Vec<String>,
}

/// A workplace as `list_workplaces` shows it.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Listed {
    pub name: String,
    pub version: String,
    /// `None`: the manifest is malformed, `error` says how.
    pub manifest: Option<Manifest>,
    pub skills: Vec<Skill>,
    /// Whole paths of the role files, for `read_roles`.
    pub roles: Vec<PathBuf>,
    /// The files are not what was approved.
    pub changed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The ids of the projects it is switched on in.
    pub used_by: Vec<String>,
    /// SHA-256 of the catalog's archive it was installed from, if it came from the catalog.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub archive: Option<String>,
}

impl Listed {
    /// The manifest if the workplace may run: well-formed and as approved.
    pub fn ready(&self) -> Result<&Manifest, String> {
        if let Some(e) = &self.error {
            return Err(format!("the workplace {} is broken: {e}", self.name));
        }
        match &self.manifest {
            Some(m) if !self.changed => Ok(m),
            _ => Err(format!(
                "the files of the workplace {} changed since they were approved: look at them, then approve it again",
                self.name
            )),
        }
    }
}

pub fn dir() -> PathBuf {
    paths::home().join("workplaces")
}

pub fn folder(name: &str) -> PathBuf {
    dir().join(name)
}

pub fn line(what: &str, text: &str, longest: usize) -> Result<(), String> {
    if text.trim().is_empty() || text.chars().count() > longest || text.contains(char::is_control) {
        return Err(format!(
            "`{what}` must be one line of 1 to {longest} characters"
        ));
    }
    Ok(())
}

fn list_of(what: &str, items: &[String]) -> Result<(), String> {
    if items.len() > MOST {
        return Err(format!("`{what}` has at most {MOST} entries"));
    }
    items.iter().try_for_each(|item| line(what, item, LONGEST))
}

/// `host[:port]` of an address that may be downloaded from: https, or http to this Mac.
pub fn host_of(url: &str) -> Result<String, String> {
    let bad = || format!("`downloads.url` {url:?} must be an https address");
    let uri: ureq::http::Uri = url.parse().map_err(|_| bad())?;
    let authority = uri.authority().ok_or_else(bad)?;
    let host = authority.host().to_ascii_lowercase();
    let local = ["127.0.0.1", "localhost", "[::1]"].contains(&host.as_str());
    let scheme_ok = match uri.scheme_str() {
        Some("https") => true,
        Some("http") => local,
        _ => false,
    };
    if !scheme_ok || host.is_empty() || authority.as_str().contains('@') {
        return Err(bad());
    }
    Ok(authority.as_str().to_ascii_lowercase())
}

pub fn is_sha256(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn check_downloads(list: &[Download]) -> Result<(), String> {
    if list.len() > MOST_DOWNLOADS {
        return Err(format!("`downloads` has at most {MOST_DOWNLOADS} entries"));
    }
    for (i, d) in list.iter().enumerate() {
        line("downloads.url", &d.url, 2000)?;
        host_of(&d.url)?;
        if d.size == 0 || d.size > LARGEST_DOWNLOAD {
            return Err(format!("`downloads.size` is 1 to {LARGEST_DOWNLOAD} bytes"));
        }
        if !is_sha256(&d.sha256) {
            return Err("`downloads.sha256` is 64 lowercase hex digits".into());
        }
        line("downloads.dest", &d.dest, LONGEST)?;
        if !Path::new(&d.dest)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
        {
            return Err(
                "`downloads.dest` is a path inside the workplace's folder: not absolute, no `..`"
                    .into(),
            );
        }
        if d.unpack
            .as_deref()
            .is_some_and(|u| !matches!(u, "tar.gz" | "zip"))
        {
            return Err("`downloads.unpack` is `tar.gz`, `zip` or left out".into());
        }
        if list[..i].iter().any(|o| o.dest == d.dest) {
            return Err(format!("`downloads.dest` {:?} is used twice", d.dest));
        }
    }
    Ok(())
}

fn parse(text: &str) -> Result<Manifest, String> {
    let m: Manifest = serde_json::from_str(text).map_err(|e| format!("{FILE}: {e}"))?;
    check_connector_name(&m.name)?;
    line("version", &m.version, 40)?;
    if let Some(description) = &m.description {
        line("description", description, 500)?;
    }
    if let Some(author) = &m.author {
        proto::skills::check_author(author)?;
    }
    let command = &m.program.command;
    line("program.command", command, LONGEST)?;
    // A path stays in the workplace's folder; a bare name is looked up on the PATH.
    let path = Path::new(command);
    if command.contains('/') && !path.components().all(|c| matches!(c, Component::Normal(_))) {
        return Err(
            "`program.command` is a path inside the workplace's folder: not absolute, no `..`"
                .into(),
        );
    }
    list_of("program.args", &m.program.args)?;
    list_of("needs.folders", &m.needs.folders)?;
    list_of("needs.hosts", &m.needs.hosts)?;
    m.needs
        .hosts
        .iter()
        .try_for_each(|h| egress::check(h))
        .map_err(|e| format!("`needs.hosts`: {e}"))?;
    list_of("needs.commands", &m.needs.commands)?;
    check_downloads(&m.downloads)?;
    Ok(m)
}

fn read(folder: &Dir) -> Result<Manifest, String> {
    let file = match folder.regular(FILE) {
        Ok(Some(file)) => file,
        Ok(None) => return Err(format!("the folder has no {FILE}")),
        Err(e) => return Err(format!("cannot read {FILE}: {e}")),
    };
    let mut text = String::new();
    file.take(MAX_MANIFEST + 1)
        .read_to_string(&mut text)
        .map_err(|e| format!("cannot read {FILE}: {e}"))?;
    if text.len() as u64 > MAX_MANIFEST {
        return Err(format!("{FILE} is larger than 64 KiB"));
    }
    parse(&text)
}

type Key = (u64, u64, u64, i64, i64, i64, i64);
type Sums = std::collections::HashMap<PathBuf, (Key, Vec<u8>)>;
/// What is known of each file the fingerprint read: where it was, and its SHA-256.
static READ: std::sync::Mutex<Option<Sums>> = std::sync::Mutex::new(None);

/// The folder `from` was renamed `to`: what is known of its files goes with it, so that big
/// downloaded files, hashed while they were staged, are not read again at the first look.
fn moved(from: &Path, to: &Path) {
    let mut read = READ.lock().unwrap_or_else(|e| e.into_inner());
    let Some(read) = read.as_mut() else { return };
    read.retain(|path, _| !path.starts_with(to));
    let known: Vec<PathBuf> = read
        .keys()
        .filter(|p| p.starts_with(from))
        .cloned()
        .collect();
    for path in known {
        if let (Some(sum), Ok(rest)) = (read.remove(&path), path.strip_prefix(from)) {
            read.insert(to.join(rest), sum);
        }
    }
}

/// SHA-256 over the folder's entries, each folder's in order of name, depth first: for each,
/// its path from `root`, its kind, and for a file whether it runs, its length and the SHA-256
/// of its bytes. A symlink hashes its target (`read_link`), and other special files count as
/// themselves, so adding or retargeting one changes it.
/// A file's bytes are read again only when its inode, length, mtime or ctime moved: the
/// service's one thread checks a workplace at each listing and each start of its program, and
/// ctime cannot be set back by the file's owner. The `READ` cache lock is never held across
/// disk I/O so background `prepare()` never stalls `Core::run`.
pub fn fingerprint(root: &Path) -> io::Result<String> {
    fn walk(
        root: &Path,
        at: &Path,
        depth: usize,
        seen: &mut usize,
        hash: &mut digest::Context,
    ) -> io::Result<()> {
        if depth > LIMITS.depth + DOWNLOADED_DEPTH {
            return Err(io::Error::other("folders too deep"));
        }
        let mut names = fs::read_dir(at)?
            .map(|e| e.map(|e| e.file_name()))
            .collect::<io::Result<Vec<_>>>()?;
        names.sort();
        for name in names {
            *seen += 1;
            if *seen > LIMITS.files + DOWNLOADED_FILES {
                return Err(io::Error::other("too many files"));
            }
            let path = at.join(&name);
            let meta = fs::symlink_metadata(&path)?;
            hash.update(
                path.strip_prefix(root)
                    .unwrap_or(&path)
                    .as_os_str()
                    .as_bytes(),
            );
            hash.update(&[0]);
            if meta.is_dir() {
                hash.update(b"d");
                walk(root, &path, depth + 1, seen, hash)?;
            } else if meta.is_file() {
                hash.update(&[b'f', (meta.mode() & 0o111 != 0) as u8]);
                hash.update(&meta.len().to_le_bytes());
                let key = (
                    meta.dev(),
                    meta.ino(),
                    meta.len(),
                    meta.mtime(),
                    meta.mtime_nsec(),
                    meta.ctime(),
                    meta.ctime_nsec(),
                );
                let cached = {
                    let read = READ.lock().unwrap_or_else(|e| e.into_inner());
                    read.as_ref()
                        .and_then(|map| map.get(&path))
                        .filter(|(k, _)| *k == key)
                        .map(|(_, sum)| sum.clone())
                };
                if let Some(sum) = cached {
                    hash.update(&sum);
                } else {
                    let mut file = fs::File::open(&path)?;
                    let mut sum = digest::Context::new(&digest::SHA256);
                    let mut buf = [0u8; 64 * 1024];
                    let mut left = meta.len();
                    while left > 0 {
                        let take = buf.len().min(left as usize);
                        let n = file.read(&mut buf[..take])?;
                        if n == 0 {
                            return Err(io::Error::other("a file got shorter"));
                        }
                        sum.update(&buf[..n]);
                        left -= n as u64;
                    }
                    let sum = sum.finish().as_ref().to_vec();
                    hash.update(&sum);
                    let mut read = READ.lock().unwrap_or_else(|e| e.into_inner());
                    read.get_or_insert_default().insert(path, (key, sum));
                }
            } else if meta.is_symlink() {
                let target = fs::read_link(&path)?;
                let target_bytes = target.as_os_str().as_bytes();
                hash.update(b"l");
                hash.update(&(target_bytes.len() as u64).to_le_bytes());
                hash.update(target_bytes);
            } else {
                hash.update(b"o");
            }
        }
        Ok(())
    }
    let mut hash = digest::Context::new(&digest::SHA256);
    walk(root, root, 0, &mut 0, &mut hash)?;
    Ok(hash
        .finish()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// The workplace as it is on disk now, against what was approved.
pub fn inspect(row: &Workplace, used_by: Vec<String>) -> Listed {
    let root = folder(&row.name);
    let opened = Dir::open(&root).map_err(|e| format!("cannot open its folder: {e}"));
    let manifest = opened.as_ref().map_err(Clone::clone).and_then(read);
    let now = fingerprint(&root);
    let mut error = manifest.as_ref().err().cloned();
    if error.is_none()
        && let Err(e) = &now
    {
        error = Some(format!("cannot read its files: {e}"));
    }
    let skills = opened
        .as_ref()
        .ok()
        .and_then(|d| d.subdir(proto::skills::DIR, false).ok())
        .and_then(|d| skills::list_in(&d).ok())
        .unwrap_or_default();
    let mut roles: Vec<PathBuf> = opened
        .as_ref()
        .ok()
        .and_then(|d| d.subdir("roles", false).ok())
        .and_then(|d| d.names().ok().map(|names| (d, names)))
        .map(|(d, names)| {
            names
                .into_iter()
                .filter(|n| n.ends_with(".md") && d.regular(n).ok().flatten().is_some())
                .map(|n| root.join("roles").join(n))
                .collect()
        })
        .unwrap_or_default();
    roles.sort();
    Listed {
        name: row.name.clone(),
        version: row.version.clone(),
        manifest: manifest.ok(),
        skills,
        roles,
        changed: now.ok().as_deref() != Some(row.fingerprint.as_str()),
        error,
        used_by,
        archive: row.archive.clone(),
    }
}

pub type Refusal = (&'static str, String);

/// The manifest of the folder `source`, for the person to see before installing.
pub fn preview(source: &Path) -> Result<Manifest, Refusal> {
    let invalid = |e: String| ("invalid_workplace", e);
    let from = Dir::open(source)
        .map_err(|e| invalid(format!("{} is not a folder: {e}", source.display())))?;
    read(&from).map_err(invalid)
}

/// A workplace copied and fetched into a staging folder, ready to be moved into place.
pub struct Prepared {
    pub manifest: Manifest,
    staged: PathBuf,
    fingerprint: String,
    /// The hash of the catalog's archive it came from, set by the caller that took it from there.
    pub archive: Option<String>,
}

/// Copies the folder `source` and fetches what its manifest lists into a staging folder: the
/// slow part of an install, for a thread of its own. Downloads need `fetch` (the person saw
/// their size and hosts and agreed). `report` gets the bytes fetched so far and the total.
/// Whatever fails leaves nothing behind.
pub fn prepare(
    source: &Path,
    fetch: bool,
    in_use: impl FnOnce(&str) -> bool,
    report: &mut dyn FnMut(&str, u64, u64),
) -> Result<Prepared, Refusal> {
    let invalid = |e: String| ("invalid_workplace", e);
    // Held open like a skill's folder: the picked folder may be one a bot can write in.
    let from = Dir::open(source)
        .map_err(|e| invalid(format!("{} is not a folder: {e}", source.display())))?;
    let manifest = read(&from).map_err(invalid)?;
    if in_use(&manifest.name) {
        return Err(in_use_refusal(&manifest.name));
    }
    if !manifest.downloads.is_empty() && !fetch {
        return Err((
            "download_not_agreed",
            format!(
                "the workplace {} downloads {} bytes from {}: say `download: true` once the person has agreed",
                manifest.name,
                manifest.download_bytes(),
                manifest.hosts().join(", ")
            ),
        ));
    }
    let failed = |e: io::Error| invalid(format!("cannot install the workplace: {e}"));
    let staged = skills::staging().map_err(failed)?;
    let scratch = skills::staging().map_err(failed)?;
    let name = manifest.name.clone();
    let prepared = skills::copy(&from, &staged, &LIMITS, 0, &mut (0, 0))
        .map_err(invalid)
        .and_then(|()| {
            // The archives are unpacked from here, apart from the workplace's folder.
            sys::create_private_dir(&scratch).map_err(failed)?;
            fetch_all(&manifest, &staged, &scratch, &mut |done, total| {
                report(&name, done, total)
            })
            .map_err(|e| ("download_failed", e))?;
            check_program(&manifest, &staged).map_err(invalid)?;
            // The downloaded files count in it like the rest: too many is found here.
            let fingerprint = fingerprint(&staged).map_err(failed)?;
            Ok(fingerprint)
        });
    skills::discard(Some(scratch));
    match prepared {
        Ok(fingerprint) => Ok(Prepared {
            manifest,
            staged,
            fingerprint,
            archive: None,
        }),
        Err(e) => {
            skills::discard(Some(staged));
            Err(e)
        }
    }
}

pub fn in_use_refusal(name: &str) -> Refusal {
    (
        "workplace_in_use",
        format!("the workplace {name} is switched on in a project: switch it off first"),
    )
}

/// Moves a prepared workplace into place, in place of one of the same name unless `in_use`
/// says a project has it on. Gives what to record.
pub fn commit(prepared: Prepared, in_use: impl FnOnce(&str) -> bool) -> Result<Workplace, Refusal> {
    let Prepared {
        manifest,
        staged,
        fingerprint,
        archive,
    } = prepared;
    let failed = |e: io::Error| {
        (
            "invalid_workplace",
            format!("cannot install the workplace: {e}"),
        )
    };
    let installed = if in_use(&manifest.name) {
        Err(in_use_refusal(&manifest.name))
    } else {
        (|| {
            sys::create_private_dir(&dir()).map_err(failed)?;
            let target = folder(&manifest.name);
            let old = skills::staging().map_err(failed)?;
            let moved_out = match fs::rename(&target, &old) {
                Ok(()) => true,
                Err(e) if e.kind() == io::ErrorKind::NotFound => false,
                Err(e) => return Err(failed(e)),
            };
            if let Err(e) = fs::rename(&staged, &target) {
                if moved_out {
                    let _ = fs::rename(&old, &target);
                }
                return Err(failed(e));
            }
            moved(&staged, &target);
            if moved_out {
                skills::discard(Some(old));
            }
            Ok(Workplace {
                name: manifest.name.clone(),
                version: manifest.version.clone(),
                fingerprint,
                archive,
            })
        })()
    };
    if installed.is_err() {
        skills::discard(Some(staged));
    }
    installed
}

/// Fetches each download of the manifest into `staged`, one after the other. A download is
/// hashed as it arrives and stops at its stated size; it never writes where something is
/// already, and an archive is unpacked only after its hash is right.
fn fetch_all(
    manifest: &Manifest,
    staged: &Path,
    scratch: &Path,
    report: &mut dyn FnMut(u64, u64),
) -> Result<(), String> {
    let total = manifest.download_bytes();
    let mut before = 0;
    for d in &manifest.downloads {
        let dest = staged.join(&d.dest);
        if fs::symlink_metadata(&dest).is_ok() {
            return Err(format!(
                "`{}` is in the workplace's folder already: a download needs a place of its own",
                d.dest
            ));
        }
        let archive = scratch.join("archive");
        let (target, parent) = match d.unpack {
            Some(_) => (&archive, dest.as_path()),
            None => (&dest, dest.parent().unwrap_or(staged)),
        };
        fs::create_dir_all(parent)
            .map_err(|e| format!("cannot make the place for `{}`: {e}", d.dest))?;
        // The time allowed grows with the size: 100 KiB a second is slow enough. Redirects are
        // followed: GitHub serves release files from another host, and the hash is what counts.
        let agent = download::agent(5, Duration::from_secs(600 + d.size / (100 << 10)));
        let mut last = Instant::now();
        let got = download::to_file(&agent, &d.url, d.size, target, |n| {
            if last.elapsed() >= Duration::from_millis(250) {
                last = Instant::now();
                report(before + n, total);
            }
        })
        .map_err(|e| format!("`{}`: {e}", d.dest))?;
        if got.size != d.size {
            return Err(format!(
                "{} is {} bytes, not the {} the manifest says",
                d.url, got.size, d.size
            ));
        }
        if got.sha256 != d.sha256 {
            return Err(format!(
                "the sha256 of {} is {}, not the manifest's {}",
                d.url, got.sha256, d.sha256
            ));
        }
        if let Some(kind) = &d.unpack {
            unpack_with_limits(kind, &archive, &dest, DOWNLOADED_FILES, LARGEST_DOWNLOAD)?;
            fs::remove_file(&archive).map_err(|e| format!("cannot remove the archive: {e}"))?;
        }
        before += d.size;
        report(before, total);
    }
    Ok(())
}

fn is_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn parse_listing_size(kind: &str, detail: &str) -> Result<u64, String> {
    let bad = || format!("cannot read entry size from archive listing: {detail:?}");
    let mut parts = detail.split_whitespace();
    let _mode = parts.next().ok_or_else(bad)?;
    let size_str = if kind == "zip" {
        // Info-ZIP `unzip -Zs`: `<mode> <ver> <os> <size> <attr> <method> <date> <time> <name>`
        parts.nth(2).ok_or_else(bad)?
    } else {
        // macOS BSD `tar --numeric-owner -tvzf`: `<mode> <nlink> <uid> <gid> <size> <mon> <day> <time/yr> <name>`
        // GNU `tar --numeric-owner -tvzf`:       `<mode> <uid>/<gid> <size> <date> <time> <name>`
        let second = parts.next().ok_or_else(bad)?;
        if let Some((uid, gid)) = second.split_once('/') {
            if !is_digits(uid) || !is_digits(gid) {
                return Err(bad());
            }
            parts.next().ok_or_else(bad)?
        } else if is_digits(second) {
            let uid = parts.next().ok_or_else(bad)?;
            let gid = parts.next().ok_or_else(bad)?;
            if !is_digits(uid) || !is_digits(gid) {
                return Err(bad());
            }
            parts.next().ok_or_else(bad)?
        } else {
            return Err(bad());
        }
    };
    size_str.parse::<u64>().map_err(|_| bad())
}

/// Validates an archive's name listing (`names`) and verbose listing (`long`) before any entry is
/// extracted: rejects empty or mismatched listings, entry counts above `max_entries`, unsafe paths
/// (absolute, `..`, backslashes, control characters, excessive depth), non-regular/non-directory
/// entries (links, devices, pipes, sockets, unknown), unparseable sizes, and total unpacked bytes
/// above `max_bytes`.
fn check_archive_listing(
    kind: &str,
    names: &str,
    long: &str,
    max_entries: usize,
    max_bytes: u64,
) -> Result<(), String> {
    let name_lines: Vec<&str> = names.lines().collect();
    // `-` a file, `d` a folder; a link shows as `l` or `h`, a device or pipe as another. Of
    // `unzip -Zs` the entries are the lines that start with a kind (not its header or totals).
    let detail_lines: Vec<&str> = (long.lines())
        .filter(|l| kind != "zip" || l.starts_with(['-', 'd', 'l', 'h', 'b', 'c', 'p', 's', '?']))
        .collect();
    if name_lines.is_empty() {
        return Err("the archive is empty".into());
    }
    if name_lines.len() != detail_lines.len() {
        return Err("the archive has a listing that cannot be read".into());
    }
    if name_lines.len() > max_entries {
        return Err(format!(
            "the archive has {} entries, more than the limit of {max_entries}",
            name_lines.len()
        ));
    }
    let mut total_bytes: u64 = 0;
    for (name, detail) in name_lines.into_iter().zip(detail_lines) {
        if name.is_empty() || name.contains('\\') || name.chars().any(char::is_control) {
            return Err(format!(
                "the archive has {name:?}, which is outside its folder"
            ));
        }
        let path = Path::new(name);
        let inside =
            (path.components()).all(|c| matches!(c, Component::Normal(_) | Component::CurDir));
        if !inside {
            return Err(format!(
                "the archive has {name:?}, which is outside its folder"
            ));
        }
        if path.components().count() > DOWNLOADED_DEPTH {
            return Err(format!("the archive has {name:?}, which is too deep"));
        }
        if !detail.starts_with(['-', 'd']) {
            return Err(format!(
                "the archive has {name:?}, which is not a plain file or folder"
            ));
        }
        let size = parse_listing_size(kind, detail)?;
        total_bytes = total_bytes
            .checked_add(size)
            .ok_or_else(|| format!("the archive unpacks to more than {max_bytes} bytes"))?;
        if total_bytes > max_bytes {
            return Err(format!(
                "the archive unpacks to more than {max_bytes} bytes"
            ));
        }
    }
    Ok(())
}

/// Unpacks the archive at `archive` (`kind`: a `.tar.gz` with `/usr/bin/tar`, a `.zip` with
/// `/usr/bin/unzip`) into the folder `dest`, once the listing shows that every entry is a plain
/// file or folder, stays inside `dest`, and fits within `MAX_UNPACKED_ENTRIES` and
/// `MAX_UNPACKED_BYTES`: no absolute path, no `..`, no link, device or other special file.
pub fn unpack(kind: &str, archive: &Path, dest: &Path) -> Result<(), String> {
    unpack_with_limits(
        kind,
        archive,
        dest,
        MAX_UNPACKED_ENTRIES,
        MAX_UNPACKED_BYTES,
    )
}

/// The most of an archive's listing that is read: a small archive can name entries without end, and
/// the count of them is checked only once their names are in memory.
const MAX_LISTING: u64 = 64 << 20;

/// What `tool` prints, at most `most` bytes of it; one that prints more is stopped.
fn listing(tool: &mut Command, most: u64) -> Result<String, String> {
    let program = tool.get_program().to_string_lossy().into_owned();
    let failed = |e: io::Error| format!("cannot run {program}: {e}");
    let mut child = (tool
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped()))
    .spawn()
    .map_err(failed)?;
    let mut errors = child.stderr.take().expect("piped");
    // Read beside the listing, so that a tool with much to complain of is not left waiting.
    let errors = std::thread::spawn(move || {
        let mut said = Vec::new();
        let _ = (&mut errors).take(64 * 1024).read_to_end(&mut said);
        let _ = io::copy(&mut errors, &mut io::sink());
        said
    });
    let mut out = Vec::new();
    let read = (child.stdout.take().expect("piped"))
        .take(most + 1)
        .read_to_end(&mut out);
    let long = out.len() as u64 > most;
    if long || read.is_err() {
        let _ = child.kill();
    }
    let status = child.wait().map_err(failed)?;
    let said = errors.join().unwrap_or_default();
    read.map_err(failed)?;
    if long {
        return Err(format!(
            "the archive's list of names is longer than {most} bytes"
        ));
    }
    if !status.success() {
        return Err(format!(
            "cannot unpack the archive: {}",
            String::from_utf8_lossy(&said).trim()
        ));
    }
    String::from_utf8(out).map_err(|_| "the archive has names that are not text".to_owned())
}

fn unpack_with_limits(
    kind: &str,
    archive: &Path,
    dest: &Path,
    max_entries: usize,
    max_bytes: u64,
) -> Result<(), String> {
    let (a, d) = (archive.as_os_str(), dest.as_os_str());
    let o = |s: &'static str| OsStr::new(s);
    let (tool, names, long, extract) = if kind == "zip" {
        (
            "/usr/bin/unzip",
            vec![o("-Z1"), a],
            vec![o("-Zs"), a],
            vec![o("-q"), a, o("-d"), d],
        )
    } else {
        (
            "/usr/bin/tar",
            vec![o("-tzf"), a],
            vec![o("--numeric-owner"), o("-tvzf"), a],
            vec![o("-xzf"), a, o("-C"), d],
        )
    };
    let run = |args: &[&OsStr]| listing(Command::new(tool).args(args), MAX_LISTING);
    let (names, long) = (run(&names)?, run(&long)?);
    check_archive_listing(kind, &names, &long, max_entries, max_bytes)?;
    run(&extract).map(drop)
}

/// A program that is a file of the workplace must be there and run (and never a symlink).
fn check_program(manifest: &Manifest, root: &Path) -> Result<(), String> {
    let command = &manifest.program.command;
    if !command.contains('/') {
        return Ok(());
    }
    let mut cur = root.to_path_buf();
    for comp in Path::new(command).components() {
        cur.push(comp);
        let meta = fs::symlink_metadata(&cur)
            .map_err(|_| format!("`{command}` is not in the workplace's folder"))?;
        if meta.is_symlink() {
            return Err(format!("`{command}` is not a file that can run"));
        }
    }
    match fs::symlink_metadata(&cur) {
        Ok(meta) if meta.is_file() && meta.mode() & 0o100 != 0 => Ok(()),
        Ok(_) => Err(format!("`{command}` is not a file that can run")),
        Err(_) => Err(format!("`{command}` is not in the workplace's folder")),
    }
}

/// What approving records: the fingerprint of the files as they are, if the manifest is fine.
pub fn approve(name: &str) -> Result<Workplace, String> {
    let root = folder(name);
    let manifest = Dir::open(&root)
        .map_err(|e| format!("cannot open its folder: {e}"))
        .and_then(|d| read(&d))?;
    check_program(&manifest, &root)?;
    Ok(Workplace {
        name: name.to_owned(),
        version: manifest.version,
        fingerprint: fingerprint(&root).map_err(|e| format!("cannot read its files: {e}"))?,
        archive: None,
    })
}

/// Takes the workplace's folder away, off the service's one thread.
pub fn remove(name: &str) -> io::Result<()> {
    let out = skills::staging()?;
    match fs::rename(folder(name), &out) {
        Ok(()) => {
            skills::discard(Some(out));
            Ok(())
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn a_listing_past_its_bound_stops_the_tool_and_is_refused() {
        let endless = listing(&mut Command::new("/usr/bin/yes"), 1 << 16).unwrap_err();
        assert!(endless.contains("longer than"), "{endless}");
        let short = listing(Command::new("/bin/echo").arg("a"), 1 << 16);
        assert_eq!(short.as_deref(), Ok("a\n"));
    }

    #[test]
    fn a_manifest_is_checked() {
        let ok = r#"{"name":"counter","version":"1","program":{"command":"server.py"}}"#;
        let m = parse(ok).unwrap();
        assert_eq!(m.needs, Needs::default());
        assert!(m.program.args.is_empty());
        let bad = |from: &str, to: &str| parse(&ok.replace(from, to)).is_err();
        assert!(bad("counter", "Bad Name"));
        assert!(bad("counter", "a__b"));
        assert!(bad("\"1\"", "\"\""));
        assert!(bad("server.py", "/bin/sh"));
        assert!(bad("server.py", "../server.py"));
        assert!(bad("server.py", " "));
        assert!(parse(r#"{"name":"counter","version":"1"}"#).is_err());
        assert!(parse("[]").is_err());
        assert!(!bad("server.py", "python3"));
    }

    #[test]
    fn the_fingerprint_follows_paths_contents_and_the_run_bit() {
        let root = std::env::temp_dir().join(format!("appd-{}-fingerprint", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("a")).unwrap();
        fs::write(root.join("a/x"), "one").unwrap();
        let first = fingerprint(&root).unwrap();
        assert_eq!(first, fingerprint(&root).unwrap());
        assert_eq!(first.len(), 64);
        fs::write(root.join("a/x"), "two").unwrap();
        let second = fingerprint(&root).unwrap();
        assert_ne!(first, second);
        fs::rename(root.join("a/x"), root.join("a/y")).unwrap();
        let third = fingerprint(&root).unwrap();
        assert_ne!(second, third);
        std::os::unix::fs::symlink("y", root.join("a/z")).unwrap();
        assert_ne!(third, fingerprint(&root).unwrap());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_zip_is_unpacked_only_when_it_holds_plain_files_and_folders_inside_its_folder() {
        let root = std::env::temp_dir().join(format!("appd-{}-zip", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let inside = root.join("in");
        fs::create_dir_all(inside.join("bin")).unwrap();
        fs::write(inside.join("bin/run"), "#!/bin/sh\n").unwrap();
        fs::set_permissions(inside.join("bin/run"), fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(inside.join("x.txt"), "x").unwrap();
        std::os::unix::fs::symlink("x.txt", inside.join("link")).unwrap();
        let run = |program: &str, args: &[&str], dir: &Path| {
            let done = Command::new(program).args(args).current_dir(dir).status();
            assert!(done.unwrap().success());
        };
        let (good, linked, bad) = (
            root.join("good.zip"),
            root.join("link.zip"),
            root.join("bad.zip"),
        );
        run(
            "/usr/bin/zip",
            &["-qr", good.to_str().unwrap(), "bin", "x.txt"],
            &inside,
        );
        // `-y` stores the link as a link.
        run(
            "/usr/bin/zip",
            &["-qry", linked.to_str().unwrap(), "bin", "link"],
            &inside,
        );
        let evil = |name: &str| {
            let code =
                "import sys, zipfile; zipfile.ZipFile(sys.argv[1], 'w').writestr(sys.argv[2], 'x')";
            run("python3", &["-c", code, bad.to_str().unwrap(), name], &root);
            let dest = root.join(format!("out-{}", name.len()));
            fs::create_dir(&dest).unwrap();
            unpack("zip", &bad, &dest).unwrap_err()
        };

        let dest = root.join("out");
        fs::create_dir(&dest).unwrap();
        unpack("zip", &good, &dest).unwrap();
        assert_eq!(fs::read_to_string(dest.join("x.txt")).unwrap(), "x");
        assert_eq!(
            fs::metadata(dest.join("bin/run")).unwrap().mode() & 0o111,
            0o111
        );

        let dest = root.join("out-link");
        fs::create_dir(&dest).unwrap();
        let err = unpack("zip", &linked, &dest).unwrap_err();
        assert!(err.contains("not a plain file"), "{err}");
        assert!(fs::read_dir(&dest).unwrap().next().is_none());
        for name in ["../escape", "/abs/escape", "a/../../escape"] {
            let err = evil(name);
            assert!(err.contains("outside its folder"), "{name}: {err}");
        }
        assert!(!root.join("escape").exists());
        let err = unpack("zip", &root.join("in/x.txt"), &root).unwrap_err();
        assert!(err.contains("cannot unpack"), "{err}");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn archive_listing_rejects_entry_count_and_byte_caps() {
        let names = "a.txt\nb.txt\nc.txt\n";
        let long = "\
-rw-r--r--  0 0      0         100 Jan  1  1970 a.txt
-rw-r--r--  0 0      0         100 Jan  1  1970 b.txt
-rw-r--r--  0 0      0         100 Jan  1  1970 c.txt
";
        let err = check_archive_listing("tar.gz", names, long, 2, 1024).unwrap_err();
        assert!(err.contains("entries"), "{err}");

        let bomb_tar_names = "bomb.bin\n";
        let bomb_tar_long = "-rw-r--r--  0 0      0   536870913 Jan  1  1970 bomb.bin\n";
        let err = check_archive_listing(
            "tar.gz",
            bomb_tar_names,
            bomb_tar_long,
            MAX_UNPACKED_ENTRIES,
            MAX_UNPACKED_BYTES,
        )
        .unwrap_err();
        assert!(err.contains("bytes"), "{err}");

        let bomb_zip_names = "a.bin\nb.bin\n";
        let bomb_zip_long = "\
Archive:  /tmp/bomb.zip
Zip file size: 100 bytes, number of entries: 2
-rw-r--r--  3.0 unx 300000000 bx defN 26-Dec-06 18:12 a.bin
-rw-r--r--  3.0 unx 300000000 bx defN 26-Dec-06 18:12 b.bin
2 files, 600000000 bytes uncompressed, 100 bytes compressed:  99.9%
";
        let err = check_archive_listing(
            "zip",
            bomb_zip_names,
            bomb_zip_long,
            MAX_UNPACKED_ENTRIES,
            MAX_UNPACKED_BYTES,
        )
        .unwrap_err();
        assert!(err.contains("bytes"), "{err}");

        // Overflow via checked_add fails closed.
        let overflow_names = "a.bin\nb.bin\n";
        let overflow_long = format!(
            "-rw-r--r--  0 0 0 {} Jan  1  1970 a.bin\n-rw-r--r--  0 0 0 1 Jan  1  1970 b.bin\n",
            u64::MAX
        );
        assert!(
            check_archive_listing("tar.gz", overflow_names, &overflow_long, 10, u64::MAX).is_err()
        );

        // Empty and mismatched listings fail closed.
        assert!(check_archive_listing("tar.gz", "", "", 10, 1024).is_err());
        assert!(
            check_archive_listing("tar.gz", "a.txt\nb.txt\n", bomb_tar_long, 10, u64::MAX).is_err()
        );
    }

    #[test]
    fn archive_listing_rejects_unsafe_types_paths_and_unparseable_sizes() {
        for (label, detail) in [
            (
                "symlink",
                "lrwxr-xr-x  0 0 0 0 Jan  1  1970 x -> /etc/passwd\n",
            ),
            ("hardlink", "hrw-r--r--  0 0 0 0 Jan  1  1970 x link to y\n"),
            ("block", "brw-r--r--  0 0 0 1, 0 Jan  1  1970 x\n"),
            ("char", "crw-r--r--  0 0 0 1, 3 Jan  1  1970 x\n"),
            ("pipe", "prw-r--r--  0 0 0 0 Jan  1  1970 x\n"),
            ("socket", "srw-r--r--  0 0 0 0 Jan  1  1970 x\n"),
            ("unknown", "?rw-r--r--  0 0 0 0 Jan  1  1970 x\n"),
        ] {
            let err = check_archive_listing("tar.gz", "x\n", detail, 10, 1024).unwrap_err();
            assert!(err.contains("not a plain file"), "{label}: {err}");
        }

        let plain = "-rw-r--r--  0 0 0 10 Jan  1  1970 x\n";
        for bad_name in [
            "/abs/file",
            "../escape",
            "a/../../escape",
            "a\\b",
            "a\0b",
            "a\x1bb",
        ] {
            let names = format!("{bad_name}\n");
            let err = check_archive_listing("tar.gz", &names, plain, 10, 1024).unwrap_err();
            assert!(err.contains("outside its folder"), "{bad_name:?}: {err}");
        }

        for (kind, bad_detail) in [
            (
                "tar.gz",
                "-rw-r--r--  0 0 0 notanumber Jan  1  1970 a.txt\n",
            ),
            (
                "tar.gz",
                "-rw-r--r--  0 a b 0  y     1000000 Jan  1  1970 a.txt\n",
            ),
            (
                "tar.gz",
                "-rw-r--r-- u/g 0 1000000 2026-12-06 18:12 a.txt\n",
            ),
            ("tar.gz", "-rw-r--r--  0 0\n"),
            ("tar.gz", "-rw-r--r--  weird 0 0 10 Jan  1  1970 a.txt\n"),
            (
                "zip",
                "-rw-r--r--  3.0 unx nope tx defN 26-Dec-06 18:12 a.txt\n",
            ),
            ("zip", "-rw-r--r--  3.0 unx\n"),
        ] {
            let err = check_archive_listing(kind, "a.txt\n", bad_detail, 10, 1024).unwrap_err();
            assert!(err.contains("entry size"), "{kind} / {bad_detail:?}: {err}");
        }
    }

    #[test]
    fn unpack_enforces_entry_and_byte_caps_before_extraction() {
        let root = std::env::temp_dir().join(format!("appd-{}-tar-caps", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let inside = root.join("in");
        fs::create_dir_all(&inside).unwrap();
        fs::write(inside.join("one.bin"), [b'a'; 2048]).unwrap();
        fs::write(inside.join("two.bin"), [b'b'; 2048]).unwrap();
        let tgz = root.join("sample.tar.gz");
        let done = Command::new("/usr/bin/tar")
            .arg("-czf")
            .arg(&tgz)
            .arg("-C")
            .arg(&inside)
            .args(["one.bin", "two.bin"])
            .status()
            .unwrap();
        assert!(done.success());

        let dest_bytes = root.join("out-bytes");
        fs::create_dir(&dest_bytes).unwrap();
        let err = unpack_with_limits("tar.gz", &tgz, &dest_bytes, 100, 1024).unwrap_err();
        assert!(err.contains("bytes"), "{err}");
        assert!(fs::read_dir(&dest_bytes).unwrap().next().is_none());

        let dest_entries = root.join("out-entries");
        fs::create_dir(&dest_entries).unwrap();
        let err = unpack_with_limits("tar.gz", &tgz, &dest_entries, 1, 1024 * 1024).unwrap_err();
        assert!(err.contains("entries"), "{err}");
        assert!(fs::read_dir(&dest_entries).unwrap().next().is_none());

        let dest_ok = root.join("out-ok");
        fs::create_dir(&dest_ok).unwrap();
        unpack_with_limits("tar.gz", &tgz, &dest_ok, 10, 8192).unwrap();
        assert_eq!(fs::read(dest_ok.join("one.bin")).unwrap().len(), 2048);
        assert_eq!(fs::read(dest_ok.join("two.bin")).unwrap().len(), 2048);

        // A crafted ustar header whose uname contains whitespace ("a b 0") must not spoof
        // size=0 under `--numeric-owner`.
        let mut tar_bytes = vec![0u8; 512 + 2048 + 1024];
        tar_bytes[0..8].copy_from_slice(b"bomb.bin");
        tar_bytes[100..108].copy_from_slice(b"0000644\0");
        tar_bytes[108..116].copy_from_slice(b"0000000\0");
        tar_bytes[116..124].copy_from_slice(b"0000000\0");
        tar_bytes[124..136].copy_from_slice(b"00000004000\0"); // 2048 bytes in octal
        tar_bytes[136..148].copy_from_slice(b"00000000000\0");
        tar_bytes[148..156].copy_from_slice(b"        ");
        tar_bytes[156] = b'0';
        tar_bytes[257..263].copy_from_slice(b"ustar\0");
        tar_bytes[263..265].copy_from_slice(b"00");
        tar_bytes[265..270].copy_from_slice(b"a b 0");
        tar_bytes[297..298].copy_from_slice(b"y");
        let chksum: u32 = tar_bytes[..512].iter().map(|&b| u32::from(b)).sum();
        let chksum_str = format!("{chksum:06o}\0 ");
        tar_bytes[148..156].copy_from_slice(chksum_str.as_bytes());
        let raw_tar = root.join("spoof.tar");
        fs::write(&raw_tar, &tar_bytes).unwrap();
        let gz_out = Command::new("gzip")
            .arg("-c")
            .arg(&raw_tar)
            .output()
            .unwrap();
        assert!(gz_out.status.success());
        let spoof_tgz = root.join("spoof.tar.gz");
        fs::write(&spoof_tgz, &gz_out.stdout).unwrap();
        let dest_spoof = root.join("out-spoof");
        fs::create_dir(&dest_spoof).unwrap();
        let err = unpack_with_limits("tar.gz", &spoof_tgz, &dest_spoof, 10, 1024).unwrap_err();
        assert!(err.contains("bytes"), "{err}");
        assert!(fs::read_dir(&dest_spoof).unwrap().next().is_none());

        // Download limits accommodate large external toolchains (>512 MiB, >5k entries) while
        // catalog `unpack` caps remain strict.
        let big_zip_names = "tool/bin\n";
        let big_zip_long = "\
Archive:  /tmp/tool.zip
Zip file size: 600000000 bytes, number of entries: 1
-rw-r--r--  3.0 unx 700000000 bx defN 26-Dec-06 18:12 tool/bin
1 file, 700000000 bytes uncompressed, 600000000 bytes compressed:  14.3%
";
        assert!(
            check_archive_listing(
                "zip",
                big_zip_names,
                big_zip_long,
                MAX_UNPACKED_ENTRIES,
                MAX_UNPACKED_BYTES,
            )
            .is_err()
        );
        check_archive_listing(
            "zip",
            big_zip_names,
            big_zip_long,
            DOWNLOADED_FILES,
            LARGEST_DOWNLOAD,
        )
        .unwrap();

        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn retargeting_a_symlink_changes_the_fingerprint() {
        let root = std::env::temp_dir().join(format!("appd-{}-symlink-fp", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("a"), "one").unwrap();
        fs::write(root.join("b"), "two").unwrap();
        std::os::unix::fs::symlink("a", root.join("link")).unwrap();
        let before = fingerprint(&root).unwrap();
        fs::remove_file(root.join("link")).unwrap();
        std::os::unix::fs::symlink("b", root.join("link")).unwrap();
        let after = fingerprint(&root).unwrap();
        assert_ne!(before, after);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn check_program_rejects_symlinks() {
        let root = std::env::temp_dir().join(format!("appd-{}-check-prog", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("real")).unwrap();
        fs::create_dir_all(root.join("bin")).unwrap();
        fs::write(root.join("real/run"), "#!/bin/sh\n").unwrap();
        fs::set_permissions(root.join("real/run"), fs::Permissions::from_mode(0o755)).unwrap();
        std::os::unix::fs::symlink("../real/run", root.join("bin/run")).unwrap();
        std::os::unix::fs::symlink("real", root.join("dirlink")).unwrap();

        let make = |cmd: &str| Manifest {
            name: "demo".into(),
            version: "1".into(),
            description: None,
            author: None,
            program: Program {
                command: cmd.into(),
                args: Vec::new(),
            },
            needs: Needs::default(),
            downloads: Vec::new(),
        };

        assert!(check_program(&make("real/run"), &root).is_ok());
        assert!(check_program(&make("bin/run"), &root).is_err());
        assert!(check_program(&make("dirlink/run"), &root).is_err());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn unpack_rejects_archive_bombs_before_extracting() {
        let root = std::env::temp_dir().join(format!("appd-{}-bomb", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let src = root.join("src");
        fs::create_dir_all(&src).unwrap();
        // 2 MiB of zeros compresses to ~2.5 KiB in both zip and tar.gz.
        fs::write(src.join("zeros.bin"), vec![0u8; 2 * 1024 * 1024]).unwrap();

        let zip_path = root.join("bomb.zip");
        let tar_path = root.join("bomb.tar.gz");
        assert!(
            Command::new("/usr/bin/zip")
                .args(["-q", zip_path.to_str().unwrap(), "zeros.bin"])
                .current_dir(&src)
                .status()
                .unwrap()
                .success()
        );
        assert!(
            Command::new("/usr/bin/tar")
                .args(["-czf", tar_path.to_str().unwrap(), "zeros.bin"])
                .current_dir(&src)
                .status()
                .unwrap()
                .success()
        );
        assert!(fs::metadata(&zip_path).unwrap().len() < 50 * 1024);
        assert!(fs::metadata(&tar_path).unwrap().len() < 50 * 1024);

        let cap = 1024 * 1024;
        let dest_zip = root.join("out-zip");
        fs::create_dir(&dest_zip).unwrap();
        let err =
            unpack_with_limits("zip", &zip_path, &dest_zip, MAX_UNPACKED_ENTRIES, cap).unwrap_err();
        assert!(err.contains("more than"), "{err}");
        assert!(fs::read_dir(&dest_zip).unwrap().next().is_none());

        let dest_tar = root.join("out-tar");
        fs::create_dir(&dest_tar).unwrap();
        let err = unpack_with_limits("tar.gz", &tar_path, &dest_tar, MAX_UNPACKED_ENTRIES, cap)
            .unwrap_err();
        assert!(err.contains("more than"), "{err}");
        assert!(fs::read_dir(&dest_tar).unwrap().next().is_none());

        let dest_ok = root.join("out-ok");
        fs::create_dir(&dest_ok).unwrap();
        unpack_with_limits(
            "tar.gz",
            &tar_path,
            &dest_ok,
            MAX_UNPACKED_ENTRIES,
            4 * 1024 * 1024,
        )
        .unwrap();
        assert_eq!(
            fs::metadata(dest_ok.join("zeros.bin")).unwrap().len(),
            2 * 1024 * 1024
        );

        fs::remove_dir_all(&root).unwrap();
    }
}
