//! Everything in one locked file, and back (see "A backup" in PROTOCOL.md).
//!
//! The file is a stream of records, sealed piece by piece under a key made from a password. What
//! it gives back is unpacked and looked at beside the data that is there, while the service goes
//! on; the two change places at the next start, before anything is opened ([`finish`]). Each step
//! of that is a rename, and every one can be taken up again or taken back.

use crate::log;
use crate::store;
use crate::sys;
use proto::dir::Dir;
use ring::aead::{self, Aad, CHACHA20_POLY1305, LessSafeKey, UnboundKey};
use ring::digest;
use serde::{Deserialize, Serialize};
use std::fs::{self, File, FileTimes, OpenOptions, Permissions};
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

/// The ending of its name.
pub const ENDING: &str = "batebackup";
/// Least of a password, in characters.
pub const MIN_PASSWORD: usize = 8;

/// The first bytes of a file, with the version of its form.
const MAGIC: &[u8; 16] = b"bate-backup-v1\n\0";
const SALT: usize = 16;
/// Rounds of PBKDF2 with SHA-256: what one guess of the password costs.
const ROUNDS: std::num::NonZeroU32 = std::num::NonZeroU32::new(600_000).unwrap();
/// A sealed piece, before its tag.
const PIECE: usize = 1 << 20;
const TAG: usize = 16;

const DB: &str = "app.db";
/// What is not in the file and is not touched by a restore: what belongs to this Mac (keys,
/// sign-ins, the devices let in, where the window's lists stand), what is fetched or made again
/// (programs, links, the log), and copies the person had written out.
const STAYS: &[&str] = &[
    "agents",
    "browsers",
    "exports",
    "gate-chatgpt.json",
    "lan",
    "login-path",
    "logs",
    "openwith",
    "restore",
    "restored.json",
    "run",
    "secrets.keychain",
    "staging",
    "tmp",
    "window",
    "work",
];
/// The start of the name of a folder with what a restore put aside.
const ASIDE: &str = "before-restore-";

/// Where a restore is made ready, in the home.
const PLACE: &str = "restore";
/// How the last restore went, for the window.
const TOLD: &str = "restored.json";
/// Most files that are named as left out.
const MOST_NAMED: usize = 20;

/// Why something did not go: a code for the window, and a sentence.
pub type Failed = (&'static str, String);

fn broken(why: impl Into<String>) -> Failed {
    ("invalid_backup", why.into())
}

fn failed(what: &str, e: impl std::fmt::Display) -> Failed {
    ("backup_failed", format!("{what}: {e}"))
}

/// The first record of a file.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct About {
    /// Tells one file from another.
    pub id: String,
    /// When it was made.
    pub at: u64,
    /// The version of the Bate that made it, and of its database.
    pub version: String,
    pub schema: i64,
    /// Where that Bate kept its data: a folder in there has another path on another Mac.
    home: String,
    pub bots: u64,
    pub conversations: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "is", rename_all = "lowercase")]
enum Entry {
    Folder {
        path: String,
    },
    /// Its bytes follow in records, up to an empty one.
    File {
        path: String,
        mode: u32,
        at: u64,
    },
    Link {
        path: String,
        to: String,
    },
    End {
        entries: u64,
    },
}

/// A file that was made.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Made {
    pub path: String,
    pub bytes: u64,
    #[serde(flatten)]
    about: About,
    /// Files that could not be read: how many, and the first of them.
    left_out: u64,
    left_out_names: Vec<String>,
}

// ---- The lock ----

fn key(password: &str, salt: &[u8]) -> LessSafeKey {
    let mut bytes = [0; 32];
    let with = ring::pbkdf2::PBKDF2_HMAC_SHA256;
    ring::pbkdf2::derive(with, ROUNDS, salt, password.as_bytes(), &mut bytes);
    let key = UnboundKey::new(&CHACHA20_POLY1305, &bytes).expect("a key of 32 bytes");
    LessSafeKey::new(key)
}

/// The number of a piece, and whether it is the last: a file that was cut, or whose pieces
/// changed places, does not open. The key is of one file only, so no nonce comes twice.
fn nonce(piece: u64, last: bool) -> aead::Nonce {
    let mut bytes = [0; 12];
    bytes[..8].copy_from_slice(&piece.to_le_bytes());
    bytes[11] = last.into();
    aead::Nonce::assume_unique_for_key(bytes)
}

struct Sealing<W> {
    out: W,
    key: LessSafeKey,
    piece: u64,
    held: Vec<u8>,
    sum: digest::Context,
}

impl<W: Write> Sealing<W> {
    fn new(mut out: W, password: &str) -> io::Result<Self> {
        let mut salt = [0; SALT];
        ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut salt)
            .map_err(|_| io::Error::other("no random number"))?;
        out.write_all(MAGIC)?;
        out.write_all(&salt)?;
        Ok(Sealing {
            out,
            key: key(password, &salt),
            piece: 0,
            held: Vec::with_capacity(PIECE + TAG),
            sum: digest::Context::new(&digest::SHA256),
        })
    }

    fn seal(&mut self, last: bool) -> io::Result<()> {
        self.key
            .seal_in_place_append_tag(nonce(self.piece, last), Aad::empty(), &mut self.held)
            .map_err(|_| io::Error::other("it could not be locked"))?;
        self.out.write_all(&self.held)?;
        self.held.clear();
        self.piece += 1;
        Ok(())
    }

    fn put(&mut self, mut bytes: &[u8]) -> io::Result<()> {
        self.sum.update(bytes);
        while !bytes.is_empty() {
            // Only when more comes: the last piece says that it is the last.
            if self.held.len() == PIECE {
                self.seal(false)?;
            }
            let (now, later) = bytes.split_at(bytes.len().min(PIECE - self.held.len()));
            self.held.extend_from_slice(now);
            bytes = later;
        }
        Ok(())
    }

    fn record(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.put(&(bytes.len() as u32).to_le_bytes())?;
        self.put(bytes)
    }

    fn say(&mut self, entry: &impl Serialize) -> io::Result<()> {
        self.record(&serde_json::to_vec(entry)?)
    }

    /// The sum of all that went in.
    fn end(mut self) -> io::Result<(W, digest::Digest)> {
        self.seal(true)?;
        Ok((self.out, self.sum.finish()))
    }
}

struct Opening {
    from: BufReader<File>,
    key: LessSafeKey,
    piece: u64,
    held: Vec<u8>,
    at: usize,
    last: bool,
    sum: digest::Context,
}

impl Opening {
    fn new(path: &Path, password: &str) -> Result<(Opening, About), Failed> {
        let cannot = |e: io::Error| broken(format!("the file cannot be read: {e}"));
        let file = OpenOptions::new()
            .read(true)
            // A pipe under that name would be waited for.
            .custom_flags(libc::O_NONBLOCK)
            .open(path)
            .map_err(cannot)?;
        if !file.metadata().map_err(cannot)?.is_file() {
            return Err(broken("this is not a file"));
        }
        let mut from = BufReader::with_capacity(PIECE, file);
        let mut head = [0; MAGIC.len() + SALT];
        let whole = from.read_exact(&mut head).is_ok();
        let (magic, salt) = head.split_at(MAGIC.len());
        if !whole || magic[..13] != MAGIC[..13] {
            return Err(broken("this is not a backup of Bate"));
        }
        if magic != MAGIC {
            return Err(broken("a newer Bate made this backup: update Bate first"));
        }
        let mut opening = Opening {
            from,
            key: key(password, salt),
            piece: 0,
            held: Vec::with_capacity(PIECE + TAG),
            at: 0,
            last: false,
            sum: digest::Context::new(&digest::SHA256),
        };
        opening.open_piece().map_err(|_| {
            (
                "wrong_password",
                "the password is wrong, or the file is damaged".to_owned(),
            )
        })?;
        let about: About = opening.hear()?;
        if about.schema > store::SCHEMA_VERSION {
            return Err(broken(format!(
                "Bate {} made this backup, which is newer than this one: update Bate first",
                about.version
            )));
        }
        Ok((opening, about))
    }

    fn open_piece(&mut self) -> Result<(), Failed> {
        let damaged = || broken("the file is damaged");
        self.held.clear();
        self.at = 0;
        (&mut self.from)
            .take((PIECE + TAG) as u64)
            .read_to_end(&mut self.held)
            .map_err(|e| broken(format!("the file cannot be read: {e}")))?;
        self.last = (self.from.fill_buf()).map_or(true, <[u8]>::is_empty);
        let open = (self.key)
            .open_in_place(
                nonce(self.piece, self.last),
                Aad::empty(),
                self.held.as_mut_slice(),
            )
            .map_err(|_| damaged())?
            .len();
        self.held.truncate(open);
        self.piece += 1;
        Ok(())
    }

    fn take(&mut self, mut into: &mut [u8]) -> Result<(), Failed> {
        while !into.is_empty() {
            if self.at == self.held.len() {
                if self.last {
                    return Err(broken("the file ends too early"));
                }
                self.open_piece()?;
                continue;
            }
            let n = into.len().min(self.held.len() - self.at);
            let now = &self.held[self.at..self.at + n];
            self.sum.update(now);
            into[..n].copy_from_slice(now);
            self.at += n;
            into = &mut into[n..];
        }
        Ok(())
    }

    /// The next record, in `into`.
    fn record(&mut self, into: &mut Vec<u8>) -> Result<(), Failed> {
        let mut length = [0; 4];
        self.take(&mut length)?;
        let length = u32::from_le_bytes(length) as usize;
        if length > PIECE {
            return Err(broken("the file is damaged"));
        }
        into.resize(length, 0);
        self.take(into)
    }

    fn hear<T: serde::de::DeserializeOwned>(&mut self) -> Result<T, Failed> {
        let mut bytes = Vec::new();
        self.record(&mut bytes)?;
        serde_json::from_slice(&bytes).map_err(|_| broken("the file is damaged"))
    }

    /// Each entry to `keep`, which reads the bytes of a file itself; the sum of it all.
    fn each(
        mut self,
        mut keep: impl FnMut(&mut Opening, Entry) -> Result<(), Failed>,
    ) -> Result<digest::Digest, Failed> {
        let mut count = 0;
        loop {
            match self.hear()? {
                Entry::End { entries } if entries == count && self.last => {
                    return match self.at == self.held.len() {
                        true => Ok(self.sum.finish()),
                        false => Err(broken("the file is damaged")),
                    };
                }
                Entry::End { .. } => return Err(broken("the file is damaged")),
                entry => keep(&mut self, entry)?,
            }
            count += 1;
        }
    }

    /// The bytes of a file, to `out`.
    fn bytes(&mut self, mut out: impl Write) -> Result<(), Failed> {
        let mut piece = Vec::new();
        loop {
            self.record(&mut piece)?;
            if piece.is_empty() {
                return Ok(());
            }
            (out.write_all(&piece)).map_err(|e| failed("a file could not be written", e))?;
        }
    }
}

// ---- Making one ----

/// Whether what has this name in the home goes into the file, and makes way for a restore. What
/// is not known goes along: a folder that a later Bate makes is not left out in silence.
fn goes_along(name: &str) -> bool {
    !(name.starts_with('.')
        || name.starts_with(DB)
        || name.starts_with(ASIDE)
        || STAYS.contains(&name))
}

/// Removes what has the path when it ends.
struct Gone(PathBuf);

impl Drop for Gone {
    fn drop(&mut self) {
        let _ = match fs::symlink_metadata(&self.0) {
            Ok(meta) if meta.is_dir() => fs::remove_dir_all(&self.0),
            _ => fs::remove_file(&self.0),
        };
    }
}

/// Writes all there is to a new file in `folder`, and reads it back.
pub fn make(home: &Path, folder: &Path, password: &str, now: u64) -> Result<Made, Failed> {
    if password.chars().count() < MIN_PASSWORD {
        return Err((
            "bad_request",
            format!("the password needs at least {MIN_PASSWORD} characters"),
        ));
    }
    let real = |path: &Path| fs::canonicalize(path).map_err(|e| failed("cannot use the folder", e));
    let (home, folder) = (real(home)?, real(folder)?);
    if folder.starts_with(&home) {
        return Err((
            "bad_request",
            "choose a folder outside Bate's own: a backup in there is lost with it".into(),
        ));
    }
    let staging = Gone(
        home.join("staging")
            .join(format!("backup-{}", sys::random_hex(8))),
    );
    sys::create_private_dir(&staging.0).map_err(|e| failed("no room was made", e))?;
    let db = staging.0.join(DB);
    let (bots, conversations) =
        store::copy_without_secrets(&home.join(DB), &db).map_err(|e| failed("the chats", e))?;
    let about = About {
        id: sys::random_hex(16),
        at: now,
        version: env!("CARGO_PKG_VERSION").into(),
        schema: store::SCHEMA_VERSION,
        home: home.to_string_lossy().into_owned(),
        bots,
        conversations,
    };
    let path = folder.join(name_at(now));
    if fs::symlink_metadata(&path).is_ok() {
        return Err(failed("there is a file of that name", path.display()));
    }
    let part = Gone(path.with_extension(format!("{ENDING}.part")));
    let not_written = |e: io::Error| failed("the backup could not be written", e);
    let out = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&part.0)
        .map_err(not_written)?;
    let mut writing = Writing {
        out: Sealing::new(BufWriter::new(out), password).map_err(not_written)?,
        entries: 0,
        left_out: 0,
        names: Vec::new(),
    };
    let (sum, left_out, left_out_names) = (|| {
        writing.out.say(&about)?;
        writing.file(&Dir::open(&staging.0)?, DB, DB)?;
        let top = Dir::open(&home)?;
        for name in top.all_names()?.iter().filter(|name| goes_along(name)) {
            writing.any(&top, &home, name, name)?;
        }
        let entries = writing.entries;
        writing.out.say(&Entry::End { entries })?;
        let (out, sum) = writing.out.end()?;
        let out = out.into_inner().map_err(io::IntoInnerError::into_error)?;
        proto::dir::sync_file(&out)?;
        Ok((sum, writing.left_out, writing.names))
    })()
    .map_err(not_written)?;
    let (reading, _) = Opening::new(&part.0, password)?;
    let read = reading.each(|file, entry| match entry {
        Entry::File { .. } => file.bytes(io::sink()),
        _ => Ok(()),
    })?;
    if read.as_ref() != sum.as_ref() {
        return Err(broken("what was written does not read back as it was"));
    }
    fs::rename(&part.0, &path).map_err(not_written)?;
    let bytes = fs::metadata(&path).map_err(not_written)?.len();
    Ok(Made {
        path: path.to_string_lossy().into_owned(),
        bytes,
        about,
        left_out,
        left_out_names,
    })
}

/// `Bate 2026-07-01 at 09.30.05.batebackup`, in the time of this Mac.
fn name_at(now: u64) -> String {
    let at = i64::try_from(now)
        .ok()
        .and_then(|ms| jiff::Timestamp::from_millisecond(ms).ok())
        .unwrap_or_default()
        .to_zoned(jiff::tz::TimeZone::system());
    format!("Bate {}.{ENDING}", at.strftime("%Y-%m-%d at %H.%M.%S"))
}

struct Writing {
    out: Sealing<BufWriter<File>>,
    entries: u64,
    left_out: u64,
    names: Vec<String>,
}

impl Writing {
    /// What `name` is in `dir`, whose path is `at`. `path` is its name in the file.
    fn any(&mut self, dir: &Dir, at: &Path, name: &str, path: &str) -> io::Result<()> {
        // A bot's own room for what it does not keep.
        if name == ".tmp" && path.starts_with("bots/") && path.matches('/').count() == 2 {
            return Ok(());
        }
        let place = at.join(name);
        let Ok(meta) = fs::symlink_metadata(&place) else {
            return Ok(());
        };
        if meta.is_symlink() {
            return match fs::read_link(&place).map(|to| to.into_os_string().into_string()) {
                Ok(Ok(to)) => {
                    self.entries += 1;
                    let path = path.to_owned();
                    self.out.say(&Entry::Link { path, to })
                }
                _ => self.leave_out(path),
            };
        }
        if meta.is_file() {
            return self.file(dir, name, path);
        }
        if !meta.is_dir() {
            return Ok(());
        }
        let inside = dir
            .subdir(name, false)
            .and_then(|sub| sub.all_names().map(|names| (sub, names)));
        let Ok((sub, names)) = inside else {
            return self.leave_out(path);
        };
        self.entries += 1;
        self.out.say(&Entry::Folder {
            path: path.to_owned(),
        })?;
        for name in names {
            self.any(&sub, &place, &name, &format!("{path}/{name}"))?;
        }
        Ok(())
    }

    fn file(&mut self, dir: &Dir, name: &str, path: &str) -> io::Result<()> {
        let opened = match dir.regular(name) {
            Ok(Some(file)) => file.metadata().map(|meta| (file, meta)),
            // It went, or became something else, meanwhile.
            Ok(None) => return Ok(()),
            Err(e) => Err(e),
        };
        let Ok((file, meta)) = opened else {
            return self.leave_out(path);
        };
        self.entries += 1;
        self.out.say(&Entry::File {
            path: path.to_owned(),
            mode: meta.mode() & 0o777,
            at: u64::try_from(meta.mtime()).unwrap_or(0) * 1000
                + u64::try_from(meta.mtime_nsec()).unwrap_or(0) / 1_000_000,
        })?;
        // No more than it had: one that grows all the while would have no end.
        let mut file = file.take(meta.len());
        let mut piece = vec![0; PIECE.min(meta.len() as usize + 1)];
        loop {
            match file.read(&mut piece) {
                Ok(0) => break,
                Ok(n) => self.out.record(&piece[..n])?,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => {
                    self.leave_out(path)?;
                    break;
                }
            }
        }
        self.out.record(&[])
    }

    fn leave_out(&mut self, path: &str) -> io::Result<()> {
        self.left_out += 1;
        if self.names.len() < MOST_NAMED {
            self.names.push(path.to_owned());
        }
        Ok(())
    }
}

// ---- Bringing one back ----

/// What is in the file, after the whole of it was read.
pub fn look(path: &Path, password: &str) -> Result<About, Failed> {
    let (reading, about) = Opening::new(path, password)?;
    reading.each(|file, entry| match entry {
        Entry::File { path, .. } => inside(&path).and_then(|_| file.bytes(io::sink())),
        Entry::Folder { path } | Entry::Link { path, .. } => inside(&path).map(drop),
        Entry::End { .. } => Ok(()),
    })?;
    Ok(about)
}

/// `path` as a path under the folder a restore is made ready in: no part of it leads elsewhere,
/// and it is nothing that stays as it is on this Mac.
fn inside(path: &str) -> Result<PathBuf, Failed> {
    let plain = Path::new(path);
    let mut parts = plain.components();
    let first = match parts.next() {
        Some(Component::Normal(first)) => first.to_str().unwrap_or_default(),
        _ => return Err(broken("the file names a place outside Bate")),
    };
    if !parts.all(|part| matches!(part, Component::Normal(_))) || !(path == DB || goes_along(first))
    {
        return Err(broken("the file names a place outside Bate"));
    }
    Ok(plain.to_owned())
}

/// What a restore that is ready says of itself, in `PLACE`.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Ready {
    /// When the backup was made.
    made: u64,
    /// The folder in the home for what is there now.
    aside: String,
    /// Names that only the backup had, when a restore is taken back.
    #[serde(default)]
    extra: Vec<String>,
}

/// Unpacks the file beside the data that is there, and has the next start put it in its place.
pub fn unpack(home: &Path, path: &Path, password: &str, id: &str, now: u64) -> Result<(), Failed> {
    let place = home.join(PLACE);
    let cannot = |e: io::Error| failed("the backup could not be unpacked", e);
    clear(&place).map_err(cannot)?;
    sys::create_private_dir(&place).map_err(cannot)?;
    let unpacked = unpack_in(home, &place, path, password, id, now);
    if unpacked.is_err() {
        let _ = clear(&place);
    }
    unpacked
}

fn unpack_in(
    home: &Path,
    place: &Path,
    path: &Path,
    password: &str,
    id: &str,
    now: u64,
) -> Result<(), Failed> {
    let new = place.join("new");
    let cannot = |e: io::Error| failed("the backup could not be unpacked", e);
    let (reading, about) = Opening::new(path, password)?;
    if about.id != id {
        return Err(broken("this is another file than the one that was shown"));
    }
    let folder = |path: &Path| fs::DirBuilder::new().mode(0o700).create(path);
    folder(&new).map_err(cannot)?;
    // Last, so that nothing is ever written through one.
    let mut links = Vec::new();
    reading.each(|file, entry| {
        match entry {
            Entry::Folder { path } => folder(&new.join(inside(&path)?)).map_err(cannot)?,
            Entry::Link { path, to } => links.push((new.join(inside(&path)?), to)),
            Entry::File { path, mode, at } => {
                let out = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(new.join(inside(&path)?))
                    .map_err(cannot)?;
                file.bytes(&out)?;
                let at = UNIX_EPOCH + Duration::from_millis(at);
                out.set_times(FileTimes::new().set_modified(at))
                    .and_then(|()| out.set_permissions(Permissions::from_mode(mode & 0o777)))
                    .map_err(cannot)?;
            }
            Entry::End { .. } => {}
        }
        Ok(())
    })?;
    for (path, to) in links {
        std::os::unix::fs::symlink(to, path).map_err(cannot)?;
    }
    store::make_restored(&new.join(DB), Path::new(&about.home), home)
        .map_err(|e| broken(format!("the chats in the file cannot be opened: {e}")))?;
    let ready = Ready {
        made: about.at,
        aside: format!("{ASIDE}{now}"),
        extra: Vec::new(),
    };
    say(&place.join("ready"), &ready).map_err(cannot)
}

fn clear(place: &Path) -> io::Result<()> {
    match fs::remove_dir_all(place) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// A whole file or none.
fn say(path: &Path, what: &impl Serialize) -> io::Result<()> {
    let part = path.with_extension("part");
    let mut out = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&part)?;
    out.write_all(&serde_json::to_vec(what)?)?;
    proto::dir::sync_file(&out)?;
    fs::rename(part, path)
}

fn names(dir: &Path) -> io::Result<Vec<String>> {
    Dir::open(dir)?.all_names()
}

/// The data of the home: what a restore puts aside.
fn data(home: &Path) -> io::Result<Vec<String>> {
    let mut all = names(home)?;
    // The database's own copies of before its form changed stay: no backup holds one.
    all.retain(|name| {
        goes_along(name) || matches!(name.strip_prefix(DB), Some("" | "-wal" | "-shm"))
    });
    Ok(all)
}

/// Moves each of `names`; nothing that has the name already is written over.
fn move_all(names: &[String], from: &Path, to: &Path) -> io::Result<()> {
    for name in names {
        if fs::symlink_metadata(to.join(name)).is_ok() {
            return Err(io::Error::other(format!("{name} is there already")));
        }
        fs::rename(from.join(name), to.join(name))?;
    }
    Ok(())
}

/// At the start of the service, before anything of the home is opened: a restore that is ready is
/// put in its place, one that was broken off is taken up where it stopped, and one that cannot be
/// done is taken back. An error only when the data that was there is not in its place again: then
/// nothing may be opened, as an empty database would be made.
pub fn finish(home: &Path, now: u64) -> io::Result<()> {
    let place = home.join(PLACE);
    let (ready, moving, back) = (
        place.join("ready"),
        place.join("moving"),
        place.join("back"),
    );
    let read = |path: &Path| -> io::Result<Option<Ready>> {
        match fs::read(path) {
            Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    };
    let mut why = "it was broken off".to_owned();
    let to_undo = match (read(&back)?, read(&moving)?, read(&ready)?) {
        (Some(undo), ..) => undo,
        (None, None, None) => {
            // Never made ready, so nothing was moved.
            let _ = clear(&place);
            return Ok(());
        }
        (None, moved, waiting) => {
            let begun = moved.is_some();
            let state = moved.or(waiting).expect("one of the two");
            let aside = home.join(&state.aside);
            let done = (|| {
                if !begun {
                    sys::create_private_dir(&aside)?;
                    move_all(&data(home)?, home, &aside)?;
                    fs::rename(&ready, &moving)?;
                }
                let new = place.join("new");
                move_all(&names(&new)?, &new, home)
            })();
            match done {
                Ok(()) => {
                    log!(
                        "restored from a backup; what was there is in {}",
                        aside.display()
                    );
                    let told = serde_json::json!({
                        "at": now, "made": state.made, "aside": aside,
                    });
                    say(&home.join(TOLD), &told)?;
                    return clear(&place);
                }
                Err(e) => {
                    why = e.to_string();
                    let here = data(home)?;
                    let kept = names(&aside).unwrap_or_default();
                    let undo = Ready {
                        // Before the first half was done, what is in the home is the old data.
                        extra: match moving.exists() {
                            true => here.into_iter().filter(|n| !kept.contains(n)).collect(),
                            false => Vec::new(),
                        },
                        ..state
                    };
                    say(&back, &undo)?;
                    undo
                }
            }
        }
    };
    take_back(home, &place, &to_undo)?;
    log!("the restore was taken back: {why}");
    say(
        &home.join(TOLD),
        &serde_json::json!({"at": now, "made": to_undo.made, "failed": why}),
    )?;
    clear(&place)
}

/// The data that was put aside, in its place again. What has gone back is no longer aside, so a
/// second try does not take it for the backup's.
fn take_back(home: &Path, place: &Path, undo: &Ready) -> io::Result<()> {
    let (aside, rest) = (home.join(&undo.aside), place.join("rest"));
    sys::create_private_dir(&rest)?;
    let away = |name: &String| match fs::rename(home.join(name), rest.join(name)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    };
    undo.extra.iter().try_for_each(away)?;
    let kept = match names(&aside) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        kept => kept?,
    };
    for name in &kept {
        away(name)?;
        fs::rename(aside.join(name), home.join(name))?;
    }
    fs::remove_dir(&aside)
}

/// Drops a restore that is ready.
pub fn forget(home: &Path) {
    // First what says that it is ready: half of it must not be taken for all.
    let place = home.join(PLACE);
    let _ = fs::remove_file(place.join("ready"));
    let _ = clear(&place);
}

/// How the last restore went; an empty object when there was none.
pub fn told(home: &Path) -> serde_json::Value {
    fs::read(home.join(TOLD))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_else(|| serde_json::json!({}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;

    const PASSWORD: &str = "orchard in June";

    /// A home with a database and `text` in a file of a bot.
    fn home(name: &str, text: &str) -> PathBuf {
        let home = std::env::temp_dir().join(format!("appd-backup-{name}-{}", sys::random_hex(4)));
        for folder in ["bots/b1/empty", "logs"] {
            fs::create_dir_all(home.join(folder)).unwrap();
        }
        drop(Store::open(&home.join(DB)).unwrap());
        fs::write(home.join("bots/b1/notes.md"), text).unwrap();
        fs::write(home.join("logs/appd.log"), text).unwrap();
        fs::write(home.join("secrets.keychain"), text).unwrap();
        fs::canonicalize(home).unwrap()
    }

    fn note(home: &Path) -> String {
        fs::read_to_string(home.join("bots/b1/notes.md")).unwrap()
    }

    fn told_of(home: &Path, what: &str) -> String {
        told(home)[what].as_str().unwrap_or_default().to_owned()
    }

    /// A backup of a home with `text`, in a folder of its own.
    fn backup(text: &str) -> (Gone, Made) {
        let (from, out) = (home("from", text), home("out", ""));
        let _from = Gone(from.clone());
        std::os::unix::fs::symlink("/etc", from.join("bots/b1/link")).unwrap();
        let script = from.join("bots/b1/run.sh");
        fs::write(&script, "true").unwrap();
        fs::set_permissions(&script, Permissions::from_mode(0o755)).unwrap();
        let made = make(&from, &out, PASSWORD, 5).unwrap();
        (Gone(out), made)
    }

    #[test]
    fn what_is_restored_is_what_was_backed_up_and_the_keys_of_this_mac_stay() {
        // More than a piece, so that the file has several.
        let long = "plum ".repeat(500_000);
        let (_out, made) = backup(&long);
        let to = home("to", "mine");
        let _to = Gone(to.clone());
        let path = Path::new(&made.path);
        unpack(&to, path, PASSWORD, &made.about.id, 7).unwrap();
        assert_eq!(note(&to), "mine", "nothing changes before the next start");
        finish(&to, 8).unwrap();
        assert_eq!(note(&to), long);
        assert!(to.join("bots/b1/empty").is_dir());
        assert_eq!(
            fs::read_link(to.join("bots/b1/link")).unwrap(),
            Path::new("/etc")
        );
        let mode = fs::metadata(to.join("bots/b1/run.sh")).unwrap().mode();
        assert_eq!(mode & 0o777, 0o755);
        for stays in ["secrets.keychain", "logs/appd.log"] {
            assert_eq!(fs::read_to_string(to.join(stays)).unwrap(), "mine");
        }
        assert_eq!(note(Path::new(&told_of(&to, "aside"))), "mine");
        assert!(!to.join(PLACE).exists());
        // The next start has nothing to do.
        finish(&to, 9).unwrap();
        assert_eq!((note(&to), told(&to)["at"].as_u64()), (long, Some(8)));
    }

    #[test]
    fn a_file_that_is_cut_changed_or_opened_with_another_password_changes_nothing() {
        let (out, made) = backup(&"plum ".repeat(500_000));
        let (to, whole) = (home("to", "mine"), fs::read(&made.path).unwrap());
        let _to = Gone(to.clone());
        let sealed = PIECE + TAG;
        let start = MAGIC.len() + SALT;
        let mut swapped = whole.clone();
        let (first, second) = swapped[start + sealed..].split_at_mut(sealed);
        let n = second.len().min(sealed);
        first[..n].swap_with_slice(&mut second[..n]);
        let changed = |at: usize| {
            let mut bytes = whole.clone();
            bytes[at] ^= 1;
            bytes
        };
        for (what, bytes, code) in [
            ("nothing", Vec::new(), "invalid_backup"),
            (
                "other",
                b"PK and more of something else entirely".to_vec(),
                "invalid_backup",
            ),
            ("salt", changed(MAGIC.len()), "wrong_password"),
            ("last", changed(whole.len() - 1), "invalid_backup"),
            ("middle", changed(start + sealed + 9), "invalid_backup"),
            (
                "one piece",
                whole[..start + sealed].to_vec(),
                "wrong_password",
            ),
            (
                "two pieces",
                whole[..start + 2 * sealed].to_vec(),
                "invalid_backup",
            ),
            ("short", whole[..whole.len() - 1].to_vec(), "invalid_backup"),
            ("longer", [&whole[..], b"x"].concat(), "invalid_backup"),
            ("swapped", swapped, "invalid_backup"),
        ] {
            let path = out.0.join("changed");
            fs::write(&path, bytes).unwrap();
            assert_eq!(look(&path, PASSWORD).unwrap_err().0, code, "{what}");
            let why = unpack(&to, &path, PASSWORD, &made.about.id, 7).unwrap_err();
            assert_eq!(why.0, code, "{what}");
            assert!(!to.join(PLACE).exists(), "{what}");
        }
        let path = Path::new(&made.path);
        let wrong = unpack(&to, path, "another one", &made.about.id, 7).unwrap_err();
        assert_eq!(wrong.0, "wrong_password");
        finish(&to, 8).unwrap();
        assert_eq!(
            (note(&to), told(&to)),
            ("mine".into(), serde_json::json!({}))
        );
    }

    #[test]
    fn a_path_that_leads_out_or_to_what_stays_is_refused() {
        for path in [
            "../x",
            "/etc/x",
            "bots/../../x",
            "",
            ".",
            "secrets.keychain",
            "run/x",
            "app.db-wal",
        ] {
            assert!(inside(path).is_err(), "{path}");
        }
        for path in ["app.db", "bots/b1/app.db", "bots/b1/.git/config"] {
            assert!(inside(path).is_ok(), "{path}");
        }
    }

    #[test]
    fn a_restore_that_was_broken_off_goes_on_and_one_that_cannot_go_is_taken_back() {
        let (_out, made) = backup("new");
        let ready_in = |name: &str| {
            let to = home(name, "mine");
            unpack(&to, Path::new(&made.path), PASSWORD, &made.about.id, 7).unwrap();
            to
        };
        let aside = format!("{ASIDE}7");

        // It ended between two moves of the old data.
        let to = ready_in("first-half");
        let _to = Gone(to.clone());
        fs::create_dir(to.join(&aside)).unwrap();
        fs::rename(to.join(DB), to.join(&aside).join(DB)).unwrap();
        finish(&to, 8).unwrap();
        assert_eq!(
            (note(&to), note(&to.join(&aside))),
            ("new".into(), "mine".into())
        );

        // It ended between two moves of the new data.
        let to = ready_in("second-half");
        let _to = Gone(to.clone());
        fs::create_dir(to.join(&aside)).unwrap();
        for name in data(&to).unwrap() {
            fs::rename(to.join(&name), to.join(&aside).join(&name)).unwrap();
        }
        let place = to.join(PLACE);
        fs::rename(place.join("ready"), place.join("moving")).unwrap();
        fs::rename(place.join("new").join(DB), to.join(DB)).unwrap();
        finish(&to, 8).unwrap();
        assert_eq!(
            (note(&to), note(&to.join(&aside))),
            ("new".into(), "mine".into())
        );

        // Something is in the way of the new data.
        let to = ready_in("taken-back");
        let _to = Gone(to.clone());
        fs::create_dir(to.join(PLACE).join("new/logs")).unwrap();
        finish(&to, 8).unwrap();
        assert_eq!(note(&to), "mine");
        assert!(told_of(&to, "failed").contains("logs"), "{}", told(&to));
        assert!(to.join(DB).is_file() && !to.join(&aside).exists() && !to.join(PLACE).exists());
        assert!(!to.join("bots/b1/run.sh").exists());
    }
}
