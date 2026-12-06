//! The service log, `logs/appd.log`: capped in size, with a bounded number of
//! older files (`appd.1.log` is the newest of them).

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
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

    /// Appends `line` and a newline, first rotating when the line would take the file over the cap.
    pub fn write_line(&mut self, line: &str) -> io::Result<()> {
        let len = (line.len() as u64).saturating_add(1);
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
        let mut bytes = Vec::with_capacity(line.len().saturating_add(1));
        bytes.extend(line.bytes().map(|b| {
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

/// From now on `log!` writes to `<dir>/appd.log`, rotated; stderr points there too.
pub fn init(dir: &Path) -> io::Result<()> {
    let log = Log::open(dir, CAP_BYTES, KEEP, true)?;
    *LOG.lock().unwrap_or_else(|e| e.into_inner()) = Some(log);
    Ok(())
}

/// One log line; to stderr until `init`.
pub fn write(line: &str) {
    let mut guard = LOG.lock().unwrap_or_else(|e| e.into_inner());
    match guard.as_mut() {
        Some(log) => {
            if let Err(e) = log.write_line(line) {
                eprintln!("{line} (log file: {e})");
            }
        }
        None => eprintln!("{line}"),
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
}
