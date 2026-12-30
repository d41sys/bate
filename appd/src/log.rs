//! The service log, `logs/appd.log`: capped in size, with a bounded number of
//! older files (`appd.1.log` is the newest of them).

use serde_json::Value;
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::thread;
use std::time::Duration;

pub const CAP_BYTES: u64 = 5 << 20;
pub const KEEP: usize = 3;

const REDACTED: &str = "[REDACTED]";
const REMOVED: &str = "[removed]";

const KV_KEYS: [&str; 11] = [
    "client_secret",
    "refresh_token",
    "access_token",
    "private_key",
    "x-api-key",
    "password",
    "api_key",
    "apikey",
    "passwd",
    "secret",
    "token",
];

/// Prefixes whose token is redacted; `(prefix, min_total_len)`.
/// Longer prefixes come first so `sk-ant-` and `sk-proj-` match before `sk-`.
const TOKEN_PREFIXES: [(&str, usize); 13] = [
    ("github_pat_", 15),
    ("sk-proj-", 12),
    ("sk-ant-", 11),
    ("xoxb-", 9),
    ("xoxp-", 9),
    ("xoxa-", 9),
    ("xoxr-", 9),
    ("ghp_", 8),
    ("gho_", 8),
    ("ghs_", 8),
    ("ghu_", 8),
    ("AIza", 20),
    ("sk-", 20),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Error,
    Warn,
    Info,
    Debug,
}

pub fn parse_level(raw: &str) -> Level {
    match raw.trim().to_ascii_lowercase().as_str() {
        "error" => Level::Error,
        "warn" | "warning" => Level::Warn,
        "debug" => Level::Debug,
        _ => Level::Info,
    }
}

pub fn configured_level() -> Level {
    static LEVEL: OnceLock<Level> = OnceLock::new();
    *LEVEL.get_or_init(|| {
        std::env::var("APPD_LOG_LEVEL").map_or(Level::Info, |value| parse_level(&value))
    })
}

pub fn should_log(configured: Level, msg: Level) -> bool {
    msg <= configured
}

enum Match {
    Replace { start: usize, end: usize },
    Keep { next: usize },
}

fn is_ident(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn is_token_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'~' | b'+' | b'/' | b'=' | b'-')
}

fn is_b64url_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')
}

fn is_url_seg_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'~' | b'+' | b'=' | b'-')
}

fn is_unquoted_stop(b: u8) -> bool {
    matches!(
        b,
        b' ' | b'\t'
            | b'\r'
            | b'\n'
            | b'&'
            | b';'
            | b','
            | b'"'
            | b'\''
            | b')'
            | b']'
            | b'}'
            | b'>'
            | b'#'
    )
}

fn skip_hws(bytes: &[u8], mut at: usize) -> usize {
    while at < bytes.len() && matches!(bytes[at], b' ' | b'\t') {
        at += 1;
    }
    at
}

fn already_redacted(s: &str) -> Option<usize> {
    if s.starts_with(REDACTED) {
        Some(REDACTED.len())
    } else if s.starts_with(REMOVED) {
        Some(REMOVED.len())
    } else {
        None
    }
}

fn match_kv_value(
    line: &str,
    lower: &str,
    key_end: usize,
    allow_eq: bool,
    whole_line: bool,
) -> Option<Match> {
    let bytes = line.as_bytes();
    let mut p = key_end;
    if bytes[p..].starts_with(b"\\\"") || bytes[p..].starts_with(b"\\'") {
        p += 2;
    } else if p < bytes.len() && matches!(bytes[p], b'"' | b'\'') {
        p += 1;
    }
    p = skip_hws(bytes, p);
    if p >= bytes.len() {
        return None;
    }
    let sep = bytes[p];
    if sep != b':' && !(allow_eq && sep == b'=') {
        return None;
    }
    p = skip_hws(bytes, p + 1);
    if p >= bytes.len() {
        return None;
    }

    if bytes[p..].starts_with(b"\\\"") || bytes[p..].starts_with(b"\\'") {
        let q = bytes[p + 1];
        let val_start = p + 2;
        if let Some(skip_len) = already_redacted(&line[val_start..]) {
            return Some(Match::Keep {
                next: val_start + skip_len,
            });
        }
        let mut end = val_start;
        while end < bytes.len() && !matches!(bytes[end], b'\r' | b'\n') {
            if (bytes[end] == b'\\' && end + 1 < bytes.len() && bytes[end + 1] == q)
                || bytes[end] == q
            {
                break;
            }
            end += 1;
        }
        return (end > val_start).then_some(Match::Replace {
            start: val_start,
            end,
        });
    }

    if matches!(bytes[p], b'"' | b'\'') {
        let q = bytes[p];
        let val_start = p + 1;
        if let Some(skip_len) = already_redacted(&line[val_start..]) {
            return Some(Match::Keep {
                next: val_start + skip_len,
            });
        }
        let mut end = val_start;
        while end < bytes.len() && !matches!(bytes[end], b'\r' | b'\n') && bytes[end] != q {
            if bytes[end] == b'\\'
                && end + 1 < bytes.len()
                && (bytes[end + 1] == q || bytes[end + 1] == b'\\')
            {
                end += 2;
                continue;
            }
            end += 1;
        }
        return (end > val_start).then_some(Match::Replace {
            start: val_start,
            end,
        });
    }

    let val_start = p;
    if let Some(skip_len) = already_redacted(&line[val_start..]) {
        return Some(Match::Keep {
            next: val_start + skip_len,
        });
    }
    let mut end = val_start;
    if whole_line {
        while end < bytes.len() && !matches!(bytes[end], b'\r' | b'\n' | b'"') {
            end += 1;
        }
        while end > val_start && matches!(bytes[end - 1], b' ' | b'\t') {
            end -= 1;
        }
    } else {
        while end < bytes.len() && !is_unquoted_stop(bytes[end]) {
            end += 1;
        }
        if matches!(&lower[val_start..end], "bearer" | "basic") {
            let next = skip_hws(bytes, end);
            if next > end && next < bytes.len() && !is_unquoted_stop(bytes[next]) {
                let mut tok_end = next;
                while tok_end < bytes.len() && !is_unquoted_stop(bytes[tok_end]) {
                    tok_end += 1;
                }
                end = tok_end;
            }
        }
    }
    (end > val_start).then_some(Match::Replace {
        start: val_start,
        end,
    })
}

fn match_authorization(line: &str, lower: &str, i: usize) -> Option<Match> {
    let bytes = line.as_bytes();
    if i > 0 && is_ident(bytes[i - 1]) {
        return None;
    }
    if !lower[i..].starts_with("authorization") {
        return None;
    }
    match_kv_value(line, lower, i + "authorization".len(), false, true)
}

fn match_scheme_auth(line: &str, lower: &str, i: usize) -> Option<Match> {
    let bytes = line.as_bytes();
    if i > 0 && is_ident(bytes[i - 1]) {
        return None;
    }
    let scheme_len = if lower[i..].starts_with("bearer") {
        "bearer".len()
    } else if lower[i..].starts_with("basic") {
        "basic".len()
    } else {
        return None;
    };
    let after = i + scheme_len;
    let val_start = skip_hws(bytes, after);
    if val_start == after || val_start >= bytes.len() {
        return None;
    }
    if let Some(skip_len) = already_redacted(&line[val_start..]) {
        return Some(Match::Keep {
            next: val_start + skip_len,
        });
    }
    let mut end = val_start;
    while end < bytes.len()
        && !matches!(
            bytes[end],
            b' ' | b'\t'
                | b'\r'
                | b'\n'
                | b'"'
                | b'\''
                | b','
                | b';'
                | b')'
                | b']'
                | b'}'
                | b'>'
                | b'`'
        )
    {
        end += 1;
    }
    (end - val_start >= 6).then_some(Match::Replace {
        start: val_start,
        end,
    })
}

fn match_webhook_path(line: &str, lower: &str, i: usize) -> Option<Match> {
    let bytes = line.as_bytes();
    if lower[i..].starts_with("/bot") {
        let digits_start = i + 4;
        let mut p = digits_start;
        while p < bytes.len() && bytes[p].is_ascii_digit() {
            p += 1;
        }
        if p > digits_start && p < bytes.len() && bytes[p] == b':' {
            let tok_start = p + 1;
            let mut end = tok_start;
            while end < bytes.len() && is_url_seg_char(bytes[end]) {
                end += 1;
            }
            if end > tok_start {
                return Some(Match::Replace {
                    start: digits_start,
                    end,
                });
            }
        }
    }
    if (i == 0 || !is_ident(bytes[i - 1])) && lower[i..].starts_with("webhooks/") {
        let digits_start = i + "webhooks/".len();
        let mut p = digits_start;
        while p < bytes.len() && bytes[p].is_ascii_digit() {
            p += 1;
        }
        if p > digits_start && p < bytes.len() && bytes[p] == b'/' {
            let tok_start = p + 1;
            if let Some(skip_len) = already_redacted(&line[tok_start..]) {
                return Some(Match::Keep {
                    next: tok_start + skip_len,
                });
            }
            let mut end = tok_start;
            while end < bytes.len() && is_url_seg_char(bytes[end]) {
                end += 1;
            }
            if end - tok_start >= 4 {
                return Some(Match::Replace {
                    start: tok_start,
                    end,
                });
            }
        }
    }
    None
}

fn match_jwt(line: &str, i: usize) -> Option<Match> {
    let bytes = line.as_bytes();
    let mut s1_end = i;
    while s1_end < bytes.len() && is_b64url_char(bytes[s1_end]) {
        s1_end += 1;
    }
    if s1_end - i < 4 || s1_end >= bytes.len() || bytes[s1_end] != b'.' {
        return None;
    }
    let s2_start = s1_end + 1;
    if !line[s2_start..].starts_with("eyJ") {
        return None;
    }
    let mut s2_end = s2_start;
    while s2_end < bytes.len() && is_b64url_char(bytes[s2_end]) {
        s2_end += 1;
    }
    if s2_end - s2_start < 4 || s2_end >= bytes.len() || bytes[s2_end] != b'.' {
        return None;
    }
    let s3_start = s2_end + 1;
    let mut s3_end = s3_start;
    while s3_end < bytes.len() && (is_b64url_char(bytes[s3_end]) || bytes[s3_end] == b'=') {
        s3_end += 1;
    }
    if s3_end - s3_start < 4 {
        return None;
    }
    if s3_end + 1 < bytes.len() && bytes[s3_end] == b'.' && is_b64url_char(bytes[s3_end + 1]) {
        return None;
    }
    Some(Match::Replace {
        start: i,
        end: s3_end,
    })
}

fn match_prefix_or_jwt(line: &str, i: usize) -> Option<Match> {
    let bytes = line.as_bytes();
    if i > 0 && (is_ident(bytes[i - 1]) || bytes[i - 1] == b'-') {
        return None;
    }
    for (prefix, min_len) in TOKEN_PREFIXES {
        if line[i..].starts_with(prefix) {
            let mut end = i + prefix.len();
            while end < bytes.len() && is_token_char(bytes[end]) {
                end += 1;
            }
            while end > i + prefix.len() && bytes[end - 1] == b'.' {
                end -= 1;
            }
            return (end - i >= min_len).then_some(Match::Replace { start: i, end });
        }
    }
    if (i == 0 || bytes[i - 1] != b'.') && line[i..].starts_with("eyJ") {
        return match_jwt(line, i);
    }
    None
}

fn match_kv_secret(line: &str, lower: &str, i: usize) -> Option<Match> {
    let bytes = line.as_bytes();
    if i > 0 && bytes[i - 1].is_ascii_alphanumeric() {
        return None;
    }
    let key = KV_KEYS
        .iter()
        .copied()
        .find(|key| lower[i..].starts_with(key))?;
    match_kv_value(line, lower, i + key.len(), true, false)
}

/// Redacts common credential and token patterns from `line` in linear time.
pub fn redact_secrets(line: &str) -> String {
    let lower = line.to_ascii_lowercase();
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut copied = 0;
    let mut i = 0;

    while i < bytes.len() {
        if !bytes[i].is_ascii() {
            i += line[i..].chars().next().map_or(1, char::len_utf8);
            continue;
        }
        let matched = match_authorization(line, &lower, i)
            .or_else(|| match_scheme_auth(line, &lower, i))
            .or_else(|| match_webhook_path(line, &lower, i))
            .or_else(|| match_prefix_or_jwt(line, i))
            .or_else(|| match_kv_secret(line, &lower, i));
        match matched {
            Some(Match::Replace { start, end }) => {
                out.push_str(&line[copied..start]);
                out.push_str(REDACTED);
                copied = end;
                i = end;
            }
            Some(Match::Keep { next }) => {
                i = next;
            }
            None => {
                i += 1;
            }
        }
    }
    out.push_str(&line[copied..]);
    out
}

/// The kind of secret `line` seems to hold, in words for the person, or `None`. It reads with
/// the rules of [`redact_secrets`] and is less strict than the log: what a rule finds after a
/// word, such as `basic` or `password:`, counts only if it does not read as the rest of a
/// sentence.
pub fn seems_secret(line: &str) -> Option<&'static str> {
    let lower = line.to_ascii_lowercase();
    let found = |matched: Option<Match>| match matched {
        Some(Match::Replace { start, end }) => Some((start, end)),
        _ => None,
    };
    line.char_indices().find_map(|(i, _)| {
        if found(match_authorization(line, &lower, i))
            .is_some_and(|(start, end)| !header_prose(&line[start..end]))
        {
            Some("an Authorization header")
        } else if found(match_scheme_auth(line, &lower, i))
            .is_some_and(|(start, end)| !plain_word(&line[start..end], true))
        {
            Some("a sign-in token after Basic or Bearer")
        } else if found(match_webhook_path(line, &lower, i)).is_some_and(|(start, end)| {
            let token = line[start..end].rsplit(':').next().unwrap_or_default();
            !plain_word(token, false)
        }) {
            Some("a webhook address with its token")
        } else if let Some((start, end)) = found(match_prefix_or_jwt(line, i)) {
            match TOKEN_PREFIXES
                .iter()
                .find(|(prefix, _)| line[start..].starts_with(prefix))
            {
                Some((prefix, _)) => looks_random(&line[start + prefix.len()..end])
                    .then_some("an API key or access token"),
                None => Some("a signed token (JWT)"),
            }
        } else {
            found(match_kv_secret(line, &lower, i))
                .is_some_and(|(start, end)| !named_prose(line, start, end))
                .then_some("a password or key written after its name")
        }
    })
}

/// Whether `text` reads as words of a sentence: letters, joined by no more than what joins
/// words, with a capital inside at most once, as in `TypeScript`. A number stands alone or, with
/// `numbered`, ends a word, as in `base64`.
fn plain_word(text: &str, numbered: bool) -> bool {
    // An underscore joins the words of a name; beside a digit it is a token's.
    let digits = text.bytes().any(|b| b.is_ascii_digit());
    text.split(|c: char| c.is_whitespace() || "-/'’.&+#,:;!?()\"`*…".contains(c))
        .flat_map(|part| part.split(move |c| c == '_' && !digits))
        .all(|part| {
            let letters = part.trim_end_matches(|c: char| c.is_ascii_digit());
            let number = part.len() - letters.len();
            let humps = letters
                .chars()
                .zip(letters.chars().skip(1))
                .filter(|(a, b)| a.is_lowercase() && b.is_uppercase())
                .count();
            number <= 4
                && (number == 0 || numbered || letters.is_empty())
                && letters.chars().all(|c| c.is_alphabetic() || !c.is_ascii())
                && letters.chars().filter(char::is_ascii).count() <= 20
                && humps <= 1
        })
}

/// Whether what follows `Authorization:` is a sentence about it: more than one word, all plain.
fn header_prose(value: &str) -> bool {
    value.split_whitespace().nth(1).is_some() && plain_word(value, false)
}

/// Whether the value at `start..end`, written after `password:` or a like name, is the first
/// words of a sentence: plain, not stuck to an `=`, and followed by another word. A value alone
/// is taken for the secret.
fn named_prose(line: &str, start: usize, end: usize) -> bool {
    let before = line[..start].trim_end_matches(['"', '\'', '\\']);
    let after = line[end..].trim_start_matches(['"', '\'', ',', '.', '?', '!', ':', ';', ')']);
    !before.ends_with('=')
        && plain_word(&line[start..end], false)
        && after.starts_with(char::is_whitespace)
        && after
            .trim_start_matches(|c: char| !c.is_alphanumeric())
            .starts_with(char::is_alphabetic)
}

/// Whether what follows a token's prefix is made as a key is, not as words are.
fn looks_random(rest: &str) -> bool {
    rest.bytes().any(|b| b.is_ascii_digit())
        || rest
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|run| run.len() >= 16)
        || !plain_word(rest, false)
}

pub struct Log {
    dir: PathBuf,
    cap: u64,
    keep: usize,
    file: File,
    size: u64,
    /// Also point the process's stderr at the current file, so a panic message lands there.
    onto_stderr: bool,
}

impl Log {
    pub fn open(dir: &Path, cap: u64, keep: usize, onto_stderr: bool) -> io::Result<Log> {
        let (file, size) = open_current(dir, onto_stderr)?;
        Ok(Log {
            dir: dir.to_owned(),
            cap,
            keep,
            file,
            size,
            onto_stderr,
        })
    }

    /// Appends `line` (scrubbed against active secrets and credential patterns) and a newline,
    /// first rotating when the line would take the file over the cap.
    pub fn write_line(&mut self, line: &str) -> io::Result<()> {
        let redacted = redact_secrets(&redact(line));
        let len = (redacted.len() as u64).saturating_add(1);
        let current_size = self
            .file
            .metadata()
            .map(|m| m.len())
            .unwrap_or(self.size)
            .max(self.size);
        if current_size > 0 && current_size.saturating_add(len) > self.cap {
            self.rotate()?;
        } else {
            self.size = current_size;
        }
        let mut bytes = Vec::with_capacity(redacted.len().saturating_add(1));
        bytes.extend(redacted.bytes().map(|b| {
            if b != b'\t' && b.is_ascii_control() {
                b' '
            } else {
                b
            }
        }));
        bytes.push(b'\n');
        self.file.write_all(&bytes)?;
        self.size = self.size.saturating_add(len);
        Ok(())
    }

    /// `appd.log` becomes `appd.1.log`, `appd.1.log` becomes `appd.2.log`, …; the oldest is overwritten.
    fn rotate(&mut self) -> io::Result<()> {
        if self.keep == 0 {
            match fs::remove_file(self.dir.join("appd.log")) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        } else {
            for i in (1..self.keep).rev() {
                match fs::rename(
                    self.dir.join(format!("appd.{i}.log")),
                    self.dir.join(format!("appd.{}.log", i + 1)),
                ) {
                    Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                    _ => {}
                }
            }
            // `appd.log` may be gone (the user deleted it); rotation must still open a fresh one.
            match fs::rename(self.dir.join("appd.log"), self.dir.join("appd.1.log")) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
        (self.file, self.size) = open_current(&self.dir, self.onto_stderr)?;
        Ok(())
    }
}

fn open_current(dir: &Path, onto_stderr: bool) -> io::Result<(File, u64)> {
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(dir.join("appd.log"))?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "appd.log is not a regular file",
        ));
    }
    file.set_permissions(fs::Permissions::from_mode(0o600))?;
    if onto_stderr {
        if file.as_raw_fd() == 2 {
            // If fd 2 was closed before `open`, `open` returned fd 2 itself; duplicate it to a
            // descriptor >= 3 so dropping `self.file` on rotation never closes stderr.
            let min_fd: libc::c_int = 3;
            // SAFETY: fd 2 is the valid file descriptor we just opened.
            let dup = unsafe { libc::fcntl(2, libc::F_DUPFD_CLOEXEC, min_fd) };
            if dup < 0 {
                return Err(io::Error::last_os_error());
            }
            let _ = file.into_raw_fd();
            // SAFETY: `dup` is a freshly duplicated valid file descriptor >= 3.
            file = unsafe { File::from_raw_fd(dup) };
        } else {
            // SAFETY: both descriptors are valid; fd 2 now refers to the same open file.
            if unsafe { libc::dup2(file.as_raw_fd(), 2) } < 0 {
                return Err(io::Error::last_os_error());
            }
        }
    }
    Ok((file, meta.len()))
}

static LOG: Mutex<Option<Log>> = Mutex::new(None);
/// Active secret values held in memory (keyed by Keychain account name, e.g. `secret:<bot>:<name>`)
/// so daemon logs and persisted transcripts never write a raw or encoded secret.
static SECRETS: Mutex<BTreeMap<String, (String, String)>> = Mutex::new(BTreeMap::new());

/// Registers an active secret so write-time log and transcript scrubbers redact its raw and
/// encoded forms. Empty values remove the entry.
pub fn register_secret(key: impl Into<String>, name: impl Into<String>, value: impl Into<String>) {
    let key = key.into();
    let value = value.into();
    let mut guard = SECRETS.lock().unwrap_or_else(|e| e.into_inner());
    if value.is_empty() {
        guard.remove(&key);
    } else {
        guard.insert(key, (name.into(), value));
    }
}

/// Removes a secret from the active redaction set.
pub fn unregister_secret(key: &str) {
    SECRETS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(key);
}

/// Scrubs `text` against all active secrets currently registered in this process.
pub fn redact(text: &str) -> String {
    let guard = SECRETS.lock().unwrap_or_else(|e| e.into_inner());
    if guard.is_empty() {
        return text.to_owned();
    }
    proto::secrets::scrub(text, guard.values().map(|(n, v)| (n.as_str(), v.as_str())))
}

/// The first `chars` characters of `text`, its secrets taken out before the cut: a secret cut
/// in two would not be found afterwards.
pub fn redacted_head(text: &str, chars: usize) -> String {
    redact(text).chars().take(chars).collect()
}

/// Scrubs `text` against active secrets belonging to `bot`.
pub fn redact_for_bot(bot: &str, text: &str) -> String {
    let prefix = format!("secret:{bot}:");
    let guard = SECRETS.lock().unwrap_or_else(|e| e.into_inner());
    let pairs: Vec<(&str, &str)> = guard
        .iter()
        .filter(|(k, _)| k.starts_with(&prefix))
        .map(|(_, (n, v))| (n.as_str(), v.as_str()))
        .collect();
    if pairs.is_empty() {
        return text.to_owned();
    }
    proto::secrets::scrub(text, pairs)
}

/// Recursively scrubs every string inside `value` against active secrets belonging to `bot`.
pub fn redact_json_for_bot(bot: &str, value: &mut Value) {
    let prefix = format!("secret:{bot}:");
    let secrets: Vec<(String, String)> = {
        let guard = SECRETS.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .iter()
            .filter(|(k, _)| k.starts_with(&prefix))
            .map(|(_, pair)| pair.clone())
            .collect()
    };
    if !secrets.is_empty() {
        let pairs: Vec<(&str, &str)> = secrets
            .iter()
            .map(|(n, v)| (n.as_str(), v.as_str()))
            .collect();
        proto::secrets::scrub_value(value, &pairs);
    }
}

/// From now on `log!` writes to `<dir>/appd.log`, rotated; stderr points there too.
pub fn init(dir: &Path) -> io::Result<()> {
    let log = Log::open(dir, CAP_BYTES, KEEP, true)?;
    *LOG.lock().unwrap_or_else(|e| e.into_inner()) = Some(log);
    Ok(())
}

/// One log line at `level`; skipped if `level` is more verbose than `APPD_LOG_LEVEL`,
/// scrubbed against active secrets and credential patterns before writing to the log file or stderr.
pub fn write_level(level: Level, line: &str) {
    if !should_log(configured_level(), level) {
        return;
    }
    let mut guard = LOG.lock().unwrap_or_else(|e| e.into_inner());
    match guard.as_mut() {
        Some(log) => {
            if let Err(e) = log.write_line(line) {
                let redacted = redact_secrets(&redact(line));
                eprintln!("{redacted} (log file: {e})");
            }
        }
        None => {
            let redacted = redact_secrets(&redact(line));
            eprintln!("{redacted}");
        }
    }
}

/// One log line at `Level::Info`; to stderr until `init`.
pub fn write(line: &str) {
    write_level(Level::Info, line);
}

/// How long a [`Repeated`] line is counted before the count is written.
const REPEAT: Duration = Duration::from_secs(60);

/// A line that another program can cause as often as it likes: written the first time, then only
/// how many times more, once a minute for as long as it goes on.
pub struct Repeated {
    line: &'static str,
    /// How many times since it was last written; `None` when it is not being counted.
    more: Mutex<Option<u64>>,
}

impl Repeated {
    pub const fn new(line: &'static str) -> Repeated {
        Repeated {
            line,
            more: Mutex::new(None),
        }
    }

    pub fn write(&'static self) {
        if !self.begins() {
            return;
        }
        crate::sys::log!("{}", self.line);
        let counting = thread::Builder::new().spawn(move || {
            loop {
                thread::sleep(REPEAT);
                let Some(more) = self.counted() else {
                    return;
                };
                crate::sys::log!("{} ({more} more times)", self.line);
            }
        });
        if counting.is_err() {
            *self.lock() = None;
        }
    }

    fn lock(&self) -> MutexGuard<'_, Option<u64>> {
        self.more.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether this is the first time, to be written now; any other is counted.
    fn begins(&self) -> bool {
        let mut more = self.lock();
        match more.as_mut() {
            Some(more) => {
                *more += 1;
                false
            }
            None => {
                *more = Some(0);
                true
            }
        }
    }

    /// What was counted, and the count starts again; `None` when there was nothing, and the next
    /// time is a first one.
    fn counted(&self) -> Option<u64> {
        let mut more = self.lock();
        let seen = more.take().filter(|&n| n > 0);
        *more = seen.map(|_| 0);
        seen
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn a_line_that_repeats_is_written_once_then_counted_until_it_stops() {
        let line = Repeated::new("refused");
        assert!(line.begins());
        assert_eq!((0..500).filter(|_| line.begins()).count(), 0);
        assert_eq!(line.counted(), Some(500));
        assert!(!line.begins(), "it still goes on");
        assert_eq!(line.counted(), Some(1));
        assert_eq!(line.counted(), None);
        assert!(line.begins(), "it had stopped");
    }

    #[test]
    fn the_log_rotates_at_the_cap_and_keeps_a_bounded_number_of_files() {
        let dir = std::env::temp_dir().join(format!("appd-log-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut log = Log::open(&dir, 100, 2, false).unwrap();
        for i in 0..50 {
            log.write_line(&format!("line {i:02} ........")).unwrap(); // 17 bytes with the newline
        }
        let mut names: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(names, ["appd.1.log", "appd.2.log", "appd.log"]);
        for name in &names {
            assert!(
                fs::metadata(dir.join(name)).unwrap().len() <= 100,
                "{name} is over the cap"
            );
        }
        // Newest lines are in appd.log, the ones just before in appd.1.log.
        assert!(
            fs::read_to_string(dir.join("appd.log"))
                .unwrap()
                .ends_with("line 49 ........\n")
        );
        assert!(
            fs::read_to_string(dir.join("appd.1.log"))
                .unwrap()
                .starts_with("line 40")
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_deleted_log_file_does_not_stop_rotation() {
        let dir = std::env::temp_dir().join(format!("appd-log-deleted-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut log = Log::open(&dir, 100, 2, false).unwrap();
        log.write_line("before the user deleted the file").unwrap();
        fs::remove_file(dir.join("appd.log")).unwrap();
        for i in 0..10 {
            log.write_line(&format!("line {i:02} ........")).unwrap();
        }
        assert!(
            fs::read_to_string(dir.join("appd.log"))
                .unwrap()
                .ends_with("line 09 ........\n")
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn control_characters_and_newlines_are_sanitized_to_one_line() {
        let dir = std::env::temp_dir().join(format!("appd-log-sanitize-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut log = Log::open(&dir, 1024, 1, false).unwrap();
        log.write_line("hello\nforged\r\nline\x1b[31m\0\x7f\tend")
            .unwrap();
        let content = fs::read_to_string(dir.join("appd.log")).unwrap();
        assert_eq!(content.lines().count(), 1);
        assert_eq!(content, "hello forged  line [31m  \tend\n");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn symlink_at_log_path_is_rejected_and_existing_mode_is_tightened() {
        let dir = std::env::temp_dir().join(format!("appd-log-symlink-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let outside = dir.join("outside.log");
        fs::write(&outside, "keep").unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("appd.log")).unwrap();
        assert!(Log::open(&dir, 1024, 1, false).is_err());
        assert_eq!(fs::read_to_string(&outside).unwrap(), "keep");

        fs::remove_file(dir.join("appd.log")).unwrap();
        fs::write(dir.join("appd.log"), "existing\n").unwrap();
        fs::set_permissions(dir.join("appd.log"), fs::Permissions::from_mode(0o644)).unwrap();
        let _log = Log::open(&dir, 1024, 1, false).unwrap();
        let mode = fs::metadata(dir.join("appd.log"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn keep_zero_rotates_without_creating_backup_files() {
        let dir = std::env::temp_dir().join(format!("appd-log-keep0-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut log = Log::open(&dir, 50, 0, false).unwrap();
        for i in 0..10 {
            log.write_line(&format!("line {i:02} ..........")).unwrap();
        }
        let names: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(names, ["appd.log"]);
        let content = fs::read_to_string(dir.join("appd.log")).unwrap();
        assert!(content.len() <= 50, "over cap: {}", content.len());
        assert!(content.ends_with("line 09 ..........\n"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn redacts_auth_headers_and_schemes() {
        let bearer_tok = format!("{}{}", "tok_", "0".repeat(16));
        let basic_tok = format!("{}{}", "dXNlcjp", "wYXNzMTIz");
        assert_eq!(
            redact_secrets(&format!("sent Bearer {bearer_tok} to upstream")),
            "sent Bearer [REDACTED] to upstream"
        );
        assert_eq!(
            redact_secrets(&format!("header basic   {basic_tok}; ok")),
            "header basic   [REDACTED]; ok"
        );
        assert_eq!(
            redact_secrets(&format!("Authorization: Bearer {bearer_tok}")),
            "Authorization: [REDACTED]"
        );
        assert_eq!(
            redact_secrets(&format!("authorization: Basic {basic_tok}\nnext")),
            "authorization: [REDACTED]\nnext"
        );
        assert_eq!(
            redact_secrets(&format!(r#"{{"Authorization": "Bearer {bearer_tok}"}}"#)),
            r#"{"Authorization": "[REDACTED]"}"#
        );
        // Short non-token words after Basic/Bearer stay intact.
        assert_eq!(redact_secrets("Basic auth enabled"), "Basic auth enabled");
        assert_eq!(
            redact_secrets(r#"{"headers": ["Authorization"]}"#),
            r#"{"headers": ["Authorization"]}"#
        );
    }

    #[test]
    fn redacts_known_token_prefixes_and_jwts() {
        let prefixes = [
            ["sk", "ant", "api03", &"a".repeat(24)].join("-"),
            ["sk", "proj", &"b".repeat(24)].join("-"),
            format!("{}{}", "sk-", "c".repeat(24)),
            format!("{}{}", "ghp_", "0".repeat(36)),
            format!("{}{}", "gho_", "1".repeat(36)),
            format!("{}{}", "ghs_", "2".repeat(36)),
            format!("{}{}", "ghu_", "3".repeat(36)),
            format!("{}{}", "github_pat_", "4".repeat(30)),
            ["xoxb", "111111", "222222", &"d".repeat(16)].join("-"),
            ["xoxp", "111111", "222222", &"e".repeat(16)].join("-"),
            ["xoxa", "111111", &"f".repeat(16)].join("-"),
            ["xoxr", "111111", &"g".repeat(16)].join("-"),
            format!("{}{}", "AIza", "9".repeat(35)),
            [
                format!("{}hbGciOiJIUzI1NiJ9", "eyJ"),
                format!("{}zdWIiOiIxMjM0In0", "eyJ"),
                "sig_test_0123456789".to_owned(),
            ]
            .join("."),
        ];
        for secret in &prefixes {
            let line = format!("failed request with {secret}.");
            let redacted = redact_secrets(&line);
            assert_eq!(redacted, "failed request with [REDACTED].", "{secret}");
            assert!(!redacted.contains(secret));
        }

        // Below length thresholds for generic `sk-` and `AIza`: keep untouched.
        let short_sk = format!("{}{}", "sk-", "short");
        let short_aiza = format!("{}{}", "AIza", "short");
        assert_eq!(redact_secrets(&short_sk), short_sk);
        assert_eq!(redact_secrets(&short_aiza), short_aiza);
    }

    #[test]
    fn redacts_key_value_query_and_webhook_secrets() {
        let tg_url = format!(
            "GET https://api.telegram.org/{}123456:{}/getUpdates",
            "bot", "AAH_test_tok_9876"
        );
        assert_eq!(
            redact_secrets(&tg_url),
            "GET https://api.telegram.org/bot[REDACTED]/getUpdates"
        );
        let webhook_url = format!(
            "POST https://example.invalid/api/{}/987654/{}/messages",
            "webhooks", "wh_tok_abcdef1234"
        );
        assert_eq!(
            redact_secrets(&webhook_url),
            "POST https://example.invalid/api/webhooks/987654/[REDACTED]/messages"
        );

        let cases = [
            (
                "GET /v1?api_key=val_123&page=2",
                "GET /v1?api_key=[REDACTED]&page=2",
            ),
            ("apikey=val_456 done", "apikey=[REDACTED] done"),
            (
                "access_token=acc_789&refresh_token=ref_012",
                "access_token=[REDACTED]&refresh_token=[REDACTED]",
            ),
            ("client_secret='s3cr3t' ok", "client_secret='[REDACTED]' ok"),
            (
                r#"{"password": "my pass", "passwd": "p2"}"#,
                r#"{"password": "[REDACTED]", "passwd": "[REDACTED]"}"#,
            ),
            (
                r#"sent {\"token\":\"abc123\",\"secret\":\"xyz789\"}"#,
                r#"sent {\"token\":\"[REDACTED]\",\"secret\":\"[REDACTED]\"}"#,
            ),
            ("private_key=pk_val_99", "private_key=[REDACTED]"),
            ("X-API-KEY: header_val_1", "X-API-KEY: [REDACTED]"),
        ];
        for (input, expected) in cases {
            assert_eq!(redact_secrets(input), expected, "{input}");
            // Redaction is idempotent.
            assert_eq!(redact_secrets(expected), expected, "idempotent: {expected}");
        }
    }

    #[test]
    fn redacts_secrets_in_prefixed_environment_assignments() {
        let value = format!("fixture-{}", 42);
        for key in [
            "BATE_MODEL_API_KEY",
            "BOT_TOKEN",
            "HOOK_TOKEN",
            "TELEGRAM_BOT_TOKEN",
            "OAUTH_CLIENT_SECRET",
            "DB_PASSWORD",
        ] {
            let input = format!("{key}={value} status=failed");
            let expected = format!("{key}=[REDACTED] status=failed");
            assert_eq!(redact_secrets(&input), expected);
            assert_eq!(redact_secrets(&expected), expected);
        }
        assert_eq!(
            redact_secrets("notpassword=ordinary"),
            "notpassword=ordinary"
        );
    }

    #[test]
    fn keeps_benign_lines_and_handles_unicode_safely() {
        let benign = [
            "token limit reached: 4096 / 8192",
            "used 512 tokens: fine",
            "bot alpha ready",
            "1700000000000 serving /tmp/bate (pid 42)",
            "café naïve 日本語 🚀 status ok",
            "api_key_id=42 prompt_tokens=100",
        ];
        for line in benign {
            assert_eq!(redact_secrets(line), line, "{line}");
        }

        let unicode_secret = "🔑 café token=s3cr3t_é 🚀";
        assert_eq!(
            redact_secrets(unicode_secret),
            "🔑 café token=[REDACTED] 🚀"
        );
    }

    #[test]
    fn write_line_redacts_secrets_on_disk() {
        let dir = std::env::temp_dir().join(format!("appd-log-redact-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut log = Log::open(&dir, 4096, 2, false).unwrap();
        let fake_key = ["sk", "proj", &"z".repeat(20)].join("-");
        let fake_bearer = format!("{}{}", "tok_", "9".repeat(16));
        log.write_line(&format!(
            "upstream failed with {fake_key} and Bearer {fake_bearer}"
        ))
        .unwrap();
        let on_disk = fs::read_to_string(dir.join("appd.log")).unwrap();
        assert!(!on_disk.contains(&fake_key), "{on_disk}");
        assert!(!on_disk.contains(&fake_bearer), "{on_disk}");
        assert_eq!(
            on_disk,
            "upstream failed with [REDACTED] and Bearer [REDACTED]\n"
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn write_line_redacts_secrets_and_then_sanitizes_control_characters() {
        let dir =
            std::env::temp_dir().join(format!("appd-log-redact-sanitize-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut log = Log::open(&dir, 4096, 2, false).unwrap();
        let fake_key = ["sk", "proj", &"y".repeat(20)].join("-");
        log.write_line(&format!("failed with {fake_key}\nforged\x1b line"))
            .unwrap();
        let on_disk = fs::read_to_string(dir.join("appd.log")).unwrap();
        assert!(!on_disk.contains(&fake_key), "{on_disk}");
        assert_eq!(on_disk, "failed with [REDACTED] forged  line\n");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn external_writes_to_the_same_file_still_trigger_rotation() {
        let dir = std::env::temp_dir().join(format!("appd-log-external-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut log = Log::open(&dir, 60, 1, false).unwrap();
        let mut external = OpenOptions::new()
            .append(true)
            .open(dir.join("appd.log"))
            .unwrap();
        external.write_all(&[b'x'; 60]).unwrap();
        log.write_line("after external").unwrap();
        assert_eq!(
            fs::read_to_string(dir.join("appd.1.log")).unwrap(),
            "x".repeat(60)
        );
        assert_eq!(
            fs::read_to_string(dir.join("appd.log")).unwrap(),
            "after external\n"
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn log_level_parsing_and_filtering() {
        assert_eq!(parse_level("error"), Level::Error);
        assert_eq!(parse_level("ERROR"), Level::Error);
        assert_eq!(parse_level("warn"), Level::Warn);
        assert_eq!(parse_level("warning"), Level::Warn);
        assert_eq!(parse_level("  WARN  "), Level::Warn);
        assert_eq!(parse_level("info"), Level::Info);
        assert_eq!(parse_level("debug"), Level::Debug);
        assert_eq!(parse_level(""), Level::Info);
        assert_eq!(parse_level("unknown"), Level::Info);

        assert!(should_log(Level::Error, Level::Error));
        assert!(!should_log(Level::Error, Level::Warn));
        assert!(!should_log(Level::Error, Level::Info));
        assert!(!should_log(Level::Error, Level::Debug));

        assert!(should_log(Level::Warn, Level::Error));
        assert!(should_log(Level::Warn, Level::Warn));
        assert!(!should_log(Level::Warn, Level::Info));

        assert!(should_log(Level::Info, Level::Error));
        assert!(should_log(Level::Info, Level::Warn));
        assert!(should_log(Level::Info, Level::Info));
        assert!(!should_log(Level::Info, Level::Debug));

        assert!(should_log(Level::Debug, Level::Error));
        assert!(should_log(Level::Debug, Level::Debug));
    }

    #[test]
    fn write_time_redaction_scrubs_raw_and_encoded_active_secrets_from_log_file() {
        let dir =
            std::env::temp_dir().join(format!("appd-log-vault-redact-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let key = format!("secret:b-log-{}:portal", std::process::id());
        // Synthetic runtime-built secret with characters that change across encodings.
        let secret = format!("pw {}/\"&\\", std::process::id());
        register_secret(&key, "portal", &secret);

        let mut log = Log::open(&dir, 8192, 2, false).unwrap();
        let encoded_json = serde_json::to_string(&secret).unwrap();
        let encoded_json_inner = &encoded_json[1..encoded_json.len() - 1];
        log.write_line(&format!(
            "raw={secret} json={encoded_json_inner} slash={}",
            encoded_json_inner.replace('/', "\\/")
        ))
        .unwrap();

        let bot = format!("b-log-{}", std::process::id());
        let mut entry = serde_json::json!({"output": format!("saw {secret}")});
        redact_json_for_bot(&bot, &mut entry);
        assert_eq!(entry["output"], "saw [secret portal]");
        assert_eq!(redact_for_bot("other-bot", &secret), secret);

        unregister_secret(&key);

        let written = fs::read_to_string(dir.join("appd.log")).unwrap();
        assert!(!written.contains(&secret), "{written}");
        assert!(!written.contains(encoded_json_inner), "{written}");
        assert!(
            written.contains("raw=[secret portal] json=[secret portal] slash=[secret portal]"),
            "{written}"
        );
        fs::remove_dir_all(&dir).unwrap();
    }
}
