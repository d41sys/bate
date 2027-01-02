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
use std::ffi::OsStr;
use std::fs::{self, File, FileTimes, OpenOptions, Permissions};
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
use std::os::unix::ffi::OsStrExt;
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
    "updates",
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
/// is not known goes along: a folder that a later Bate makes is not left out in silence. The disk
/// may take `Lan` for `lan`, so capitals are not told apart, and other letters, which it has rules
/// of its own for, are in no name of Bate's.
fn goes_along(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.is_ascii()
        && !(name.starts_with('.')
            || name.starts_with(DB)
            || name.starts_with(ASIDE)
            || STAYS.contains(&name.as_str()))
}

/// Whether a link may be at `path`: not in the place of a folder of Bate's own, or of a bot's or a
/// project's, through which the service would write elsewhere.
fn may_be_link(path: &str) -> bool {
    path.split('/').count() > 2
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

/// The start of the name of a backup's own folder in `staging`.
const MAKING: &str = "backup-";

/// The file that `path` is written as until it is whole. `staging` keeps where it is, for
/// [`drop_parts`].
fn part_of(staging: &Path, path: &Path) -> io::Result<Gone> {
    let part = path.with_extension(format!("{ENDING}.part"));
    fs::write(staging.join("part"), part.as_os_str().as_bytes())?;
    Ok(Gone(part))
}

/// At the start of the service, before `staging` is emptied: a stop in the middle of a backup left
/// a part of it in the person's folder.
pub fn drop_parts(home: &Path) {
    for left in fs::read_dir(home.join("staging"))
        .into_iter()
        .flatten()
        .flatten()
    {
        // Other folders in there hold files from elsewhere, which may have any name.
        if left.file_name().as_bytes().starts_with(MAKING.as_bytes())
            && let Ok(part) = fs::read(left.path().join("part"))
        {
            let _ = fs::remove_file(OsStr::from_bytes(&part));
        }
    }
}

/// Writes all there is to a new file in `folder`, and reads it back.
pub fn make(home: &Path, folder: &Path, password: &str, now: u64) -> Result<Made, Failed> {
    make_while(home, folder, password, now, || {})
}

/// `meanwhile` is called each time the database was copied and the files were not yet.
fn make_while(
    home: &Path,
    folder: &Path,
    password: &str,
    now: u64,
    mut meanwhile: impl FnMut(),
) -> Result<Made, Failed> {
    for _ in 0..3 {
        if let Some(made) = make_once(home, folder, password, now, &mut meanwhile)? {
            return Ok(made);
        }
    }
    Err(failed(
        "a skill was changed each time",
        "make the backup again",
    ))
}

/// `None`: a skill was changed while its files were read.
fn make_once(
    home: &Path,
    folder: &Path,
    password: &str,
    now: u64,
    meanwhile: &mut impl FnMut(),
) -> Result<Option<Made>, Failed> {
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
            .join(format!("{MAKING}{}", sys::random_hex(8))),
    );
    sys::create_private_dir(&staging.0).map_err(|e| failed("no room was made", e))?;
    let db = staging.0.join(DB);
    let (bots, conversations) =
        store::copy_without_secrets(&home.join(DB), &db).map_err(|e| failed("the chats", e))?;
    meanwhile();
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
    let not_written = |e: io::Error| failed("the backup could not be written", e);
    let part = part_of(&staging.0, &path).map_err(not_written)?;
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
    // A skill that came after the database was copied would come back on, and as the person's own.
    let marks = |db: &Path| {
        (store::Store::open_readonly(db).and_then(|store| store.skill_marks(None)))
            .map_err(|e| failed("the chats", e))
    };
    if marks(&home.join(DB))? != marks(&db)? {
        return Ok(None);
    }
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
    Ok(Some(Made {
        path: path.to_string_lossy().into_owned(),
        bytes,
        about,
        left_out,
        left_out_names,
    }))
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
        if meta.is_symlink() && !may_be_link(path) {
            return self.leave_out(path);
        }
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
        Entry::Folder { path } => inside(&path).map(drop),
        Entry::Link { path, .. } => link(&path).map(drop),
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

/// As [`inside`], for a link.
fn link(path: &str) -> Result<PathBuf, Failed> {
    match may_be_link(path) {
        true => inside(path),
        false => Err(broken("the file has a link where a folder belongs")),
    }
}

/// Whether every folder on the way from `top` to `path` is a real one.
fn no_link_on_the_way(top: &Path, path: &Path) -> bool {
    path.ancestors()
        .skip(1)
        .take_while(|folder| *folder != top)
        .all(|folder| fs::symlink_metadata(folder).is_ok_and(|meta| meta.is_dir()))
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
    /// What the person gives the key of again.
    #[serde(default)]
    again: Vec<String>,
    /// For going back to before a restore ([`go_back`]): the folder in the home that what is
    /// brought in was in. It is the only copy, so it is there again when this cannot be done.
    #[serde(default)]
    from: Option<String>,
}

/// Unpacks the file beside the data that is there, and has the next start put it in its place.
pub fn unpack(home: &Path, path: &Path, password: &str, id: &str, now: u64) -> Result<(), Failed> {
    let place = home.join(PLACE);
    let cannot = |e: io::Error| failed("the backup could not be unpacked", e);
    // The file is not pressed: what comes out of it is as large.
    let needed = fs::metadata(path).map_err(cannot)?.len();
    let free = free_at(home).map_err(cannot)?;
    if needed > free {
        let gb = |bytes: u64| format!("{:.1} GB", bytes as f64 / 1e9);
        let why = format!(
            "it takes {}, and {} are free on this disk",
            gb(needed),
            gb(free)
        );
        return Err(failed("the backup could not be unpacked", why));
    }
    clear(&place).map_err(cannot)?;
    sys::create_private_dir(&place).map_err(cannot)?;
    let unpacked = unpack_in(home, &place, path, password, id, now);
    if unpacked.is_err() {
        let _ = clear(&place);
    }
    unpacked
}

/// The bytes that can still be written on the disk of `path`.
fn free_at(path: &Path) -> io::Result<u64> {
    let path = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    let mut disk = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: both pointers are good for the call, which fills `disk` when it gives 0.
    if unsafe { libc::statvfs(path.as_ptr(), disk.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the call gave 0, so it is filled.
    let disk = unsafe { disk.assume_init() };
    Ok(u64::from(disk.f_bavail) * disk.f_frsize)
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
            Entry::Link { path, to } => links.push((new.join(link(&path)?), to)),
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
                    // `ready` is written past the drive's cache, and these with it.
                    .and_then(|()| proto::dir::to_drive(&out))
                    .map_err(cannot)?;
            }
            Entry::End { .. } => {}
        }
        Ok(())
    })?;
    for (path, to) in links {
        if !no_link_on_the_way(&new, &path) {
            return Err(broken("the file names a place outside Bate"));
        }
        std::os::unix::fs::symlink(to, path).map_err(cannot)?;
    }
    let again = store::make_restored(&new.join(DB), Path::new(&about.home), home)
        .map_err(|e| broken(format!("the chats in the file cannot be opened: {e}")))?;
    let ready = Ready {
        made: about.at,
        aside: format!("{ASIDE}{now}"),
        extra: Vec::new(),
        again,
        from: None,
    };
    say(&place.join("ready"), &ready).map_err(cannot)
}

/// Has the next start bring back what the last restore put aside, and put aside what is there now.
pub fn go_back(home: &Path, now: u64) -> Result<(), Failed> {
    let cannot = |e: io::Error| failed("what was there cannot be brought back", e);
    let last = told(home);
    let from = (last["aside"].as_str().map(Path::new))
        .and_then(Path::file_name)
        .and_then(|name| name.to_str())
        .filter(|name| name.starts_with(ASIDE) && home.join(name).join(DB).is_file())
        .ok_or_else(|| {
            let why = "what was there before the restore is not there any more";
            ("bad_request", why.to_owned())
        })?;
    let aside = home.join(from);
    let place = home.join(PLACE);
    clear(&place).map_err(cannot)?;
    sys::create_private_dir(&place).map_err(cannot)?;
    let ready = Ready {
        made: last["asideAt"].as_u64().unwrap_or(0),
        aside: format!("{ASIDE}{now}"),
        extra: Vec::new(),
        again: Vec::new(),
        from: Some(from.to_owned()),
    };
    // First this: a folder in `PLACE` that nothing speaks of is thrown away.
    say(&place.join("ready"), &ready)
        .and_then(|()| fs::rename(&aside, place.join("new")))
        .inspect_err(|_| forget(home))
        .map_err(cannot)
}

/// Throws away all that is in `place`, in one step for who looks at it: a part of it that was left
/// would be taken for a restore that was broken off. The folder it goes to is emptied at each
/// start.
fn clear(place: &Path) -> io::Result<()> {
    let bin = place.with_file_name("staging");
    sys::create_private_dir(&bin)?;
    let gone = bin.join(format!("restore-{}", sys::random_hex(8)));
    match fs::rename(place, &gone) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        moved => moved?,
    }
    let _ = fs::remove_dir_all(&gone);
    Ok(())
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
            let mut state = moved.or(waiting).expect("one of the two");
            let aside = home.join(&state.aside);
            let done = (|| -> io::Result<()> {
                if !begun {
                    sys::create_private_dir(&aside)?;
                    move_all(&data(home)?, home, &aside)?;
                    fs::rename(&ready, &moving)?;
                }
                let new = place.join("new");
                // Not what else is in there: the home may have the like of it (a copy of the
                // database before its form changed, what the Finder leaves).
                move_all(&data(&new)?, &new, home)?;
                // Only now that they have changed places (a key may have changed since a backup
                // was unpacked), and named before they are cut: one that is cut is not found
                // again after a stop.
                let its_own = state.from.is_some();
                let unlink = |cut| {
                    store::unlink_keys_at(&home.join(DB), &aside.join(DB), its_own, cut)
                        .map_err(io::Error::other)
                };
                let mut found = unlink(false)?;
                found.retain(|name| !state.again.contains(name));
                state.again.append(&mut found);
                say(&moving, &state)?;
                unlink(true)?;
                Ok(())
            })();
            match done {
                Ok(()) => {
                    log!(
                        "restored from a backup; what was there is in {}",
                        aside.display()
                    );
                    let told = serde_json::json!({
                        "at": now, "made": state.made, "aside": aside,
                        "asideAt": now, "asideRestored": state.from.is_some(),
                        "again": state.again, "wentBack": state.from.is_some(),
                    });
                    say(&home.join(TOLD), &told)?;
                    return clear(&place);
                }
                Err(e) => {
                    why = e.to_string();
                    let here = data(home)?;
                    let begun = moving.exists();
                    let kept = match names(&aside) {
                        // Nothing was moved yet. Later, all that is here would be taken for the
                        // backup's, so nothing is done.
                        Err(e) if e.kind() == io::ErrorKind::NotFound && !begun => Vec::new(),
                        kept => kept?,
                    };
                    let undo = Ready {
                        // Before the first half was done, what is in the home is the old data.
                        extra: match begun {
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
    if let Some(from) = &to_undo.from {
        put_from_back(home, &place, from)?;
    }
    log!("the restore was taken back: {why}");
    let last = told(home);
    say(
        &home.join(TOLD),
        &serde_json::json!({
            "at": now, "made": to_undo.made, "failed": why,
            // What an earlier one put aside is still there to go back to.
            "aside": last["aside"], "asideAt": last["asideAt"],
            "asideRestored": last["asideRestored"],
            "wentBack": to_undo.from.is_some(),
        }),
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

/// What was to be brought back with [`go_back`], in the folder it was in again.
fn put_from_back(home: &Path, place: &Path, from: &str) -> io::Result<()> {
    let (new, rest) = (place.join("new"), place.join("rest"));
    if !new.exists() {
        return Ok(());
    }
    if rest.exists() {
        move_all(&names(&rest)?, &rest, &new)?;
    }
    fs::rename(new, home.join(from))
}

/// Drops a restore that is ready.
pub fn forget(home: &Path) {
    let place = home.join(PLACE);
    let ready = (fs::read(place.join("ready")).ok())
        .and_then(|bytes| serde_json::from_slice::<Ready>(&bytes).ok());
    if let Some(from) = ready.and_then(|ready| ready.from)
        && let Err(e) = put_from_back(home, &place, &from)
    {
        return log!("what was to be brought back is in {}: {e}", place.display());
    }
    let _ = clear(&place);
}

/// How the last restore went; an empty object when there was none. `aside` is not in it once that
/// folder is gone.
pub fn told(home: &Path) -> serde_json::Value {
    let mut told: serde_json::Value = fs::read(home.join(TOLD))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_else(|| serde_json::json!({}));
    let there = told["aside"]
        .as_str()
        .is_some_and(|aside| Path::new(aside).is_dir());
    if let (false, Some(told)) = (there, told.as_object_mut()) {
        told.remove("aside");
    }
    told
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

    /// A file in what comes in that neither moves nor goes.
    fn stick(file: &Path, stuck: bool) {
        if stuck {
            fs::write(file, "x").unwrap();
        }
        let flag = if stuck { "uchg" } else { "nouchg" };
        let done = std::process::Command::new("chflags")
            .arg(flag)
            .arg(file)
            .status();
        assert!(done.unwrap().success());
    }

    fn unstick_staging(home: &Path) {
        for left in fs::read_dir(home.join("staging")).unwrap().flatten() {
            stick(&left.path().join("new/stuck"), false);
            fs::remove_dir_all(left.path()).unwrap();
        }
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
        // Larger than any disk, and nothing of it is written.
        let path = out.0.join("changed");
        File::create(&path).unwrap().set_len(1 << 50).unwrap();
        let why = unpack(&to, &path, PASSWORD, &made.about.id, 7).unwrap_err();
        assert!(why.1.contains("free on this disk"), "{why:?}");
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
            "Lan/devices.json",
            "APP.DB",
            "re\u{17f}tore/ready",
        ] {
            assert!(inside(path).is_err(), "{path}");
        }
        for path in ["bots", "app.db", "bots/b1", "Bots/b1", "../x/y"] {
            assert!(link(path).is_err(), "{path}");
        }
        assert!(link("bots/b1/link").is_ok());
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

        // Something of the new data does not move.
        let to = ready_in("taken-back");
        let _to = Gone(to.clone());
        stick(&to.join(PLACE).join("new/stuck"), true);
        finish(&to, 8).unwrap();
        assert_eq!(note(&to), "mine");
        assert!(!told_of(&to, "failed").is_empty(), "{}", told(&to));
        unstick_staging(&to);
        assert!(to.join(DB).is_file() && !to.join(&aside).exists() && !to.join(PLACE).exists());
        assert!(!to.join("bots/b1/run.sh").exists());

        // What was put aside is not where it should be: nothing of what is there is touched.
        let to = ready_in("no-aside");
        let _to = Gone(to.clone());
        let place = to.join(PLACE);
        fs::rename(place.join("ready"), place.join("moving")).unwrap();
        assert!(finish(&to, 8).is_err() && finish(&to, 9).is_err());
        assert_eq!(note(&to), "mine");
    }

    #[test]
    fn a_clean_up_that_stops_halfway_is_not_taken_for_a_restore() {
        let (_out, made) = backup("new");
        let to = home("halfway", "mine");
        let _to = Gone(to.clone());
        unpack(&to, Path::new(&made.path), PASSWORD, &made.about.id, 7).unwrap();
        let place = to.join(PLACE);
        stick(&place.join("new/stuck"), true);
        finish(&to, 8).unwrap();
        assert!(!place.exists());
        finish(&to, 9).unwrap();
        assert_eq!(
            (note(&to), told(&to)["at"].as_u64()),
            ("mine".into(), Some(8))
        );
        unstick_staging(&to);
    }

    #[test]
    fn no_link_is_made_through_another() {
        let (from, to, out) = (
            home("links", "new"),
            home("links-to", "mine"),
            home("links-out", ""),
        );
        let _all = (Gone(from.clone()), Gone(to.clone()), Gone(out.clone()));
        let outside = out.join("outside");
        fs::create_dir(&outside).unwrap();
        // As `make` writes it, with a link where it found a folder.
        let path = out.join("hostile");
        let mut writing = Sealing::new(File::create(&path).unwrap(), PASSWORD).unwrap();
        let about = About {
            id: "x".into(),
            at: 5,
            version: "1".into(),
            schema: store::SCHEMA_VERSION,
            home: String::new(),
            bots: 0,
            conversations: 0,
        };
        writing.say(&about).unwrap();
        for folder in ["bots", "bots/b1"] {
            writing
                .say(&Entry::Folder {
                    path: folder.into(),
                })
                .unwrap();
        }
        for (path, to) in [
            ("bots/b1/A", outside.to_str().unwrap()),
            ("bots/b1/a/x", "/etc"),
        ] {
            let (path, to) = (path.to_owned(), to.to_owned());
            writing.say(&Entry::Link { path, to }).unwrap();
        }
        writing.say(&Entry::End { entries: 4 }).unwrap();
        writing.end().unwrap();
        assert_eq!(
            unpack(&to, &path, PASSWORD, "x", 7).unwrap_err().0,
            "invalid_backup"
        );
        assert!(fs::symlink_metadata(outside.join("x")).is_err());
    }

    #[test]
    fn going_back_changes_the_two_again_and_loses_neither_when_it_cannot_be_done() {
        let (_out, made) = backup("new");
        let to = home("back", "mine");
        let _to = Gone(to.clone());
        unpack(&to, Path::new(&made.path), PASSWORD, &made.about.id, 7).unwrap();
        finish(&to, 8).unwrap();
        go_back(&to, 9).unwrap();
        stick(&to.join(PLACE).join("new/stuck"), true);
        finish(&to, 10).unwrap();
        assert_eq!(note(&to), "new");
        let aside = PathBuf::from(told_of(&to, "aside"));
        assert_eq!(note(&aside), "mine", "{}", told(&to));
        stick(&aside.join("stuck"), false);
        fs::remove_file(aside.join("stuck")).unwrap();
        // A restore that fails leaves the way back as it was.
        unpack(&to, Path::new(&made.path), PASSWORD, &made.about.id, 10).unwrap();
        stick(&to.join(PLACE).join("new/stuck"), true);
        finish(&to, 10).unwrap();
        unstick_staging(&to);
        assert_eq!(told_of(&to, "aside"), aside.to_str().unwrap());
        // What both have that is no data is in nobody's way.
        for folder in [&to, &aside] {
            for name in ["app.db.before-6", ".DS_Store"] {
                fs::write(folder.join(name), "x").unwrap();
            }
        }
        go_back(&to, 11).unwrap();
        // Given up before the next start.
        forget(&to);
        assert_eq!((note(&to), note(&aside)), ("new".into(), "mine".into()));
        go_back(&to, 12).unwrap();
        finish(&to, 13).unwrap();
        assert_eq!(note(&to), "mine");
        assert_eq!(note(Path::new(&told_of(&to, "aside"))), "new");
    }

    #[test]
    fn what_waited_when_the_backup_was_made_is_said_and_not_done_again() {
        let (from, to, out) = (
            home("waits", "new"),
            home("waits-to", "mine"),
            home("waits-out", ""),
        );
        let _all = (Gone(from.clone()), Gone(to.clone()), Gone(out.clone()));
        let db = from.join(DB);
        (Store::open(&db).unwrap().create_bot("b1", "Ada", 1)).unwrap();
        let sql = rusqlite::Connection::open(&db).unwrap();
        let far = i64::MAX;
        sql.execute_batch(&format!(
            "INSERT INTO queue(seq, conversation, nonce, text) SELECT 1, id, 'n1', 'Water the plums' FROM conversations;
             INSERT INTO later(bot, conversation, due_ms, note, chain) SELECT 'b1', id, 1, 'look again', 0 FROM conversations;
             INSERT INTO later(bot, conversation, due_ms, note, chain) SELECT 'b1', id, {far}, 'next year', 0 FROM conversations;
             INSERT INTO mail(from_bot, to_bot, text, state, at) VALUES ('b1', 'b1', 'x', 'waiting', 1);"
        ))
        .unwrap();
        drop(sql);
        let made = make(&from, &out, PASSWORD, 5).unwrap();
        unpack(&to, Path::new(&made.path), PASSWORD, &made.about.id, 7).unwrap();
        finish(&to, 8).unwrap();
        let store = Store::open(&to.join(DB)).unwrap();
        assert!(store.queue("b1").unwrap().is_empty());
        let later = store.later("b1", None).unwrap();
        assert_eq!(
            later.iter().map(|l| l.note.as_str()).collect::<Vec<_>>(),
            ["next year"]
        );
        let chat = store.conversations("b1").unwrap()[0].id.clone();
        assert!(
            store.holds_open(&chat).unwrap().is_none(),
            "the mail is over"
        );
        let sql = rusqlite::Connection::open(to.join(DB)).unwrap();
        let said: String = sql
            .query_row("SELECT group_concat(entry) FROM transcript", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert!(
            said.contains("Water the plums") && said.contains("look again"),
            "{said}"
        );
    }

    #[test]
    fn what_a_stop_left_of_a_backup_goes_at_the_next_start() {
        let (home, out) = (home("part", ""), home("part-out", ""));
        let _all = (Gone(home.clone()), Gone(out.clone()));
        let (ours, theirs) = (
            home.join("staging").join(format!("{MAKING}1")),
            home.join("staging/skill-1"),
        );
        fs::create_dir_all(&ours).unwrap();
        fs::create_dir_all(&theirs).unwrap();
        let part = part_of(&ours, &out.join("Bate.batebackup")).unwrap();
        fs::write(&part.0, "x").unwrap();
        let left = part.0.clone();
        // As a stop does: nothing cleans up.
        std::mem::forget(part);
        // A file of that name from elsewhere names no backup.
        let note = out.join("bots/b1/notes.md");
        fs::write(theirs.join("part"), note.as_os_str().as_bytes()).unwrap();
        drop_parts(&home);
        assert!(!left.exists());
        assert!(note.exists());
    }

    #[test]
    fn a_skill_that_comes_while_a_backup_is_made_is_in_it_as_it_is_here() {
        let (from, to, out) = (
            home("skill", "new"),
            home("skill-to", "mine"),
            home("skill-out", ""),
        );
        let _all = (Gone(from.clone()), Gone(to.clone()), Gone(out.clone()));
        let db = from.join(DB);
        (Store::open(&db).unwrap().create_bot("b1", "Ada", 1)).unwrap();
        let mut copies = 0;
        let made = make_while(&from, &out, PASSWORD, 5, || {
            copies += 1;
            if copies == 1 {
                let skill = from.join("bots/b1/skills/late");
                fs::create_dir_all(&skill).unwrap();
                fs::write(skill.join("SKILL.md"), "x").unwrap();
                (Store::open_writer(&db).unwrap())
                    .set_skill_off("b1", "late", true)
                    .unwrap();
            }
        })
        .unwrap();
        unpack(&to, Path::new(&made.path), PASSWORD, &made.about.id, 7).unwrap();
        finish(&to, 8).unwrap();
        assert!(to.join("bots/b1/skills/late/SKILL.md").exists());
        let store = Store::open(&to.join(DB)).unwrap();
        assert_eq!(store.skills_off("b1").unwrap(), ["late"]);
    }

    #[test]
    fn a_webhook_answers_at_the_address_it_has_now_after_a_restore() {
        use crate::keychain::with_test_keychain;
        let (from, to, out) = (
            home("hook", "new"),
            home("hook-to", "mine"),
            home("hook-out", ""),
        );
        let _all = (Gone(from.clone()), Gone(to.clone()), Gone(out.clone()));
        let hook = |home: &Path, token: &str| {
            let store = Store::open(&home.join(DB)).unwrap();
            store.create_bot("b1", "Ada", 1).unwrap();
            let routine = proto::routines::Routine {
                id: Some("r1".into()),
                name: "Brief".into(),
                prompt: "Go.".into(),
                enabled: true,
                webhook: true,
                hook_token: Some(token.into()),
                ..Default::default()
            };
            store.put_routine("b1", &routine).unwrap();
        };
        with_test_keychain(out.join("keychain"), || {
            hook(&from, "given-up");
            let made = make(&from, &out, PASSWORD, 5).unwrap();
            hook(&to, "in-use");
            unpack(&to, Path::new(&made.path), PASSWORD, &made.about.id, 7).unwrap();
            finish(&to, 8).unwrap();
            let store = Store::open(&to.join(DB)).unwrap();
            assert!(store.routine_by_hook_token("given-up").unwrap().is_none());
            assert!(store.routine_by_hook_token("in-use").unwrap().is_some());
        });
    }

    #[test]
    fn a_key_changed_after_a_backup_was_unpacked_does_not_go_to_its_server() {
        use crate::keychain::with_test_keychain;
        let (from, to, out) = (
            home("late-key", "new"),
            home("late-key-to", "mine"),
            home("late-key-out", ""),
        );
        let _all = (Gone(from.clone()), Gone(to.clone()), Gone(out.clone()));
        let set = |home: &Path, url: &str, key: &str| {
            let store = Store::open(&home.join(DB)).unwrap();
            store.set_provider(url, Some(key)).unwrap();
        };
        with_test_keychain(out.join("keychain"), || {
            set(&from, "https://one.example/v1", "ONE");
            let made = make(&from, &out, PASSWORD, 5).unwrap();
            set(&to, "https://one.example/v1", "ONE");
            unpack(&to, Path::new(&made.path), PASSWORD, &made.about.id, 7).unwrap();
            set(&to, "https://two.example/v1", "TWO");
            finish(&to, 8).unwrap();
            let store = Store::open(&to.join(DB)).unwrap();
            assert!(store.provider().unwrap().is_none());
            assert_eq!(told(&to)["again"][0], "the model server", "{}", told(&to));
        });
    }

    #[test]
    fn a_key_of_this_mac_does_not_go_to_the_server_of_a_backup() {
        use crate::keychain::{self, with_test_keychain};
        let (from, to, out) = (
            home("keys", "new"),
            home("keys-to", "mine"),
            home("keys-out", ""),
        );
        let _all = (Gone(from.clone()), Gone(to.clone()), Gone(out.clone()));
        let set_up = |home: &Path, host: &str| {
            let store = Store::open(&home.join(DB)).unwrap();
            let url = format!("https://{host}/v1");
            store.create_bot("b1", "Ada", 1).unwrap();
            store.set_provider(&url, Some("KEY")).unwrap();
            (store.set_provider_profile("p", "Local", &url, None, Some("KEY"), 1)).unwrap();
            for (name, url) in [
                ("moves", url.as_str()),
                ("stays", "https://same.example/mcp"),
            ] {
                let c = serde_json::json!({"name": name, "enabled": true, "transport":
                    {"type": "http", "url": url, "headers": {"Authorization": "KEY"}}});
                let c = serde_json::from_value(c).unwrap();
                store.put_connector("b1", &c).unwrap();
            }
            store.put_secret_scoped("b1", "S", host, "", "KEY").unwrap();
        };
        with_test_keychain(out.join("keychain"), || {
            set_up(&from, "one.example");
            let made = make(&from, &out, PASSWORD, 5).unwrap();
            set_up(&to, "two.example");
            unpack(&to, Path::new(&made.path), PASSWORD, &made.about.id, 7).unwrap();
            finish(&to, 8).unwrap();
            let store = Store::open(&to.join(DB)).unwrap();
            assert!(store.provider().unwrap().is_none());
            assert!(!store.provider_profiles().unwrap()[0].has_key);
            assert!(store.secrets_scoped("b1").unwrap().is_empty());
            for c in store.connectors("b1").unwrap() {
                let proto::connectors::Transport::Http { headers, .. } = &c.transport else {
                    panic!("{c:?}");
                };
                assert_eq!(
                    (c.enabled, headers.len()),
                    (c.name == "stays", usize::from(c.name == "stays"))
                );
            }
            assert_eq!(
                told(&to)["again"].as_array().unwrap().len(),
                4,
                "{}",
                told(&to)
            );
            // It is still this Mac's, for the data that was put aside.
            assert_eq!(keychain::get("provider").unwrap().as_deref(), Some("KEY"));
            drop(store);
            go_back(&to, 9).unwrap();
            finish(&to, 10).unwrap();
            let store = Store::open(&to.join(DB)).unwrap();
            let (url, key) = store.provider().unwrap().unwrap();
            assert_eq!(
                (url.as_str(), key.as_deref()),
                ("https://two.example/v1", Some("KEY"))
            );
            assert!(
                told(&to)["again"].as_array().unwrap().is_empty(),
                "{}",
                told(&to)
            );
            drop(store);

            // One that the Keychain did not take is in the file, and is that file's own. The stop
            // is after the keys were cut, before it was said.
            let sql = |file: &Path, sql: &str| {
                let db = rusqlite::Connection::open(file).unwrap();
                db.execute(sql, []).unwrap();
            };
            let other = PathBuf::from(told_of(&to, "aside"));
            sql(&to.join(DB), "UPDATE providers SET key = 'STUCK'");
            sql(
                &other.join(DB),
                "INSERT INTO providers(id, url) VALUES (1, 'https://one.example/v1')",
            );
            go_back(&to, 11).unwrap();
            fs::remove_file(to.join(TOLD)).unwrap();
            fs::create_dir(to.join(TOLD)).unwrap();
            assert!(finish(&to, 12).is_err());
            fs::remove_dir(to.join(TOLD)).unwrap();
            finish(&to, 13).unwrap();
            assert!(
                Store::open(&to.join(DB))
                    .unwrap()
                    .provider()
                    .unwrap()
                    .is_none()
            );
            assert_eq!(told(&to)["again"][0], "the model server", "{}", told(&to));
            (Store::open(&to.join(DB)).unwrap())
                .set_provider("https://one.example/v1", Some("KEY"))
                .unwrap();
            go_back(&to, 14).unwrap();
            finish(&to, 15).unwrap();
            let (url, key) = (Store::open(&to.join(DB)).unwrap().provider().unwrap()).unwrap();
            assert_eq!(
                (url.as_str(), key.as_deref()),
                ("https://two.example/v1", Some("STUCK"))
            );
            go_back(&to, 16).unwrap();
            finish(&to, 17).unwrap();
            assert!(
                Store::open(&to.join(DB))
                    .unwrap()
                    .provider()
                    .unwrap()
                    .is_none()
            );
        });
    }
}
