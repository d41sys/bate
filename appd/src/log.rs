//! The service log, `logs/appd.log`: capped in size, with a bounded number of
//! older files (`appd.1.log` is the newest of them).

use serde_json::Value;
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const CAP_BYTES: u64 = 5 << 20;
pub const KEEP: usize = 3;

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

    /// Appends `line` (redacted against all active secrets) and a newline, first rotating when
    /// the line would take the file over the cap.
    pub fn write_line(&mut self, line: &str) -> io::Result<()> {
        let clean = redact(line);
        let len = clean.len() as u64 + 1;
        if self.size > 0 && self.size + len > self.cap {
            self.rotate()?;
        }
        let mut bytes = Vec::with_capacity(clean.len() + 1);
        bytes.extend_from_slice(clean.as_bytes());
        bytes.push(b'\n');
        self.file.write_all(&bytes)?;
        self.size += len;
        Ok(())
    }

    /// `appd.log` becomes `appd.1.log`, `appd.1.log` becomes `appd.2.log`, …; the oldest is overwritten.
    fn rotate(&mut self) -> io::Result<()> {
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
        (self.file, self.size) = open_current(&self.dir, self.onto_stderr)?;
        Ok(())
    }
}

fn open_current(dir: &Path, onto_stderr: bool) -> io::Result<(File, u64)> {
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(dir.join("appd.log"))?;
    if onto_stderr {
        // SAFETY: both descriptors are valid; fd 2 now refers to the same open file.
        if unsafe { libc::dup2(file.as_raw_fd(), 2) } < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    let size = file.metadata()?.len();
    Ok((file, size))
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
        proto::secrets::scrub_value(value, &secrets);
    }
}

/// From now on `log!` writes to `<dir>/appd.log`, rotated; stderr points there too.
pub fn init(dir: &Path) -> io::Result<()> {
    let log = Log::open(dir, CAP_BYTES, KEEP, true)?;
    *LOG.lock().unwrap_or_else(|e| e.into_inner()) = Some(log);
    Ok(())
}

/// One log line, scrubbed against active secrets; to stderr until `init`.
pub fn write(line: &str) {
    let mut guard = LOG.lock().unwrap_or_else(|e| e.into_inner());
    match guard.as_mut() {
        Some(log) => {
            if let Err(e) = log.write_line(line) {
                let clean = redact(line);
                eprintln!("{clean} (log file: {e})");
            }
        }
        None => {
            let clean = redact(line);
            eprintln!("{clean}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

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
    fn write_time_redaction_scrubs_raw_and_encoded_active_secrets_from_log_file() {
        let dir = std::env::temp_dir().join(format!("appd-log-redact-{}", std::process::id()));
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
