//! Thin wrappers over the libc calls the service needs.

use proto::dir::Dir;
use std::ffi::CStr;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

/// Creates `dir` (and parents) and forces mode 0700 on it.
/// Held while a program is started, and while descriptors are made that only become
/// close-on-exec a moment later (macOS has no `pipe2`): a program started in between would
/// keep them.
pub static SPAWN: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub fn create_private_dir(dir: &Path) -> io::Result<()> {
    match fs::symlink_metadata(dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "refusing to use symlink as private directory: {}",
                        dir.display()
                    ),
                ));
            }
            if !meta.is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("path exists and is not a directory: {}", dir.display()),
                ));
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)?;
        }
        Err(e) => return Err(e),
    }
    // Open with O_DIRECTORY | O_NOFOLLOW and fchmod the descriptor so a symlink race cannot
    // redirect permissions onto another path.
    Dir::open(dir)?.chmod(0o700)
}

/// Atomically writes `bytes` to `path` with mode `0o600`, refusing symlinks at `path` and
/// creating the temporary sibling file with `O_CREAT | O_EXCL | O_NOFOLLOW`.
pub fn write_private_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("refusing to overwrite symlink: {}", path.display()),
            ));
        }
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if !parent.exists() {
        create_private_dir(parent)?;
    }
    let tmp = parent.join(format!(".bate-tmp-{}", random_hex(8)));
    let result = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&tmp)
        .and_then(|mut file| {
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
            io::Write::write_all(&mut file, bytes)?;
            file.sync_all()
        })
        .and_then(|()| fs::rename(&tmp, path))
        .and_then(|()| File::open(parent)?.sync_all());
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Runs `then` once, on a thread of its own, when the service is asked to stop (SIGTERM, SIGINT).
/// A handler may only write to a pipe; the thread reads it.
pub fn on_terminate(then: impl FnOnce() + Send + 'static) -> io::Result<()> {
    static WRITE: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(-1);
    extern "C" fn handler(_: libc::c_int) {
        let (fd, byte) = (WRITE.load(std::sync::atomic::Ordering::Relaxed), 0u8);
        // SAFETY: `write` is async-signal-safe; the byte outlives the call.
        unsafe { libc::write(fd, (&raw const byte).cast(), 1) };
    }
    let mut ends = [0; 2];
    {
        let _spawning = SPAWN.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: `ends` has room for the two descriptors.
        if unsafe { libc::pipe(ends.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        for fd in ends {
            // SAFETY: a descriptor made above.
            unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
        }
    }
    WRITE.store(ends[1], std::sync::atomic::Ordering::Relaxed);
    for signal in [libc::SIGTERM, libc::SIGINT] {
        // SAFETY: the handler does only what a handler may.
        unsafe { libc::signal(signal, handler as *const () as libc::sighandler_t) };
    }
    // SAFETY: the read end belongs to nobody else.
    let mut read = unsafe { File::from_raw_fd(ends[0]) };
    std::thread::spawn(move || {
        let _ = io::Read::read(&mut read, &mut [0]);
        then();
    });
    Ok(())
}

/// Takes an exclusive, non-blocking `flock`. `Ok(None)`: another process holds
/// it. The lock lives as long as the returned file.
pub fn try_lock(path: &Path) -> io::Result<Option<File>> {
    let file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .mode(0o600)
        .open(path)?;
    // SAFETY: the descriptor belongs to `file`, which outlives the call.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
        return Ok(Some(file));
    }
    let err = io::Error::last_os_error();
    if err.kind() == io::ErrorKind::WouldBlock {
        Ok(None)
    } else {
        Err(err)
    }
}

/// True when the peer on `stream` runs as the service's own user.
pub fn peer_is_self(stream: &UnixStream) -> bool {
    let (mut uid, mut gid) = (0, 0);
    // SAFETY: valid descriptor and valid out-pointers.
    let rc = unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) };
    // SAFETY: `geteuid` has no preconditions.
    rc == 0 && uid == unsafe { libc::geteuid() }
}

/// What the descriptor number `fd` stands for at this moment, in words for the log.
pub fn held_by(fd: RawFd) -> String {
    let mut path = [0u8; libc::PATH_MAX as usize];
    // SAFETY: a buffer of the size the call asks for; a number that is not open is only refused.
    if unsafe { libc::fcntl(fd, libc::F_GETPATH, path.as_mut_ptr()) } == 0
        && let Ok(path) = CStr::from_bytes_until_nul(&path)
    {
        return format!("the file {}", path.to_string_lossy());
    }
    // SAFETY: `stat` is plain data, for which all zeroes is a value.
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: a valid out-pointer; a number that is not open is only refused.
    if unsafe { libc::fstat(fd, &mut stat) } != 0 {
        return "not open".into();
    }
    match stat.st_mode & libc::S_IFMT {
        libc::S_IFSOCK => "a socket".into(),
        libc::S_IFIFO => "a pipe".into(),
        mode => format!("open, with mode {mode:o}"),
    }
}

/// Six random digits: a code a person reads off one screen and types on another.
pub fn pair_code() -> String {
    let mut n = [0u8; 4];
    // SAFETY: the pointer and length describe `n`.
    unsafe { libc::arc4random_buf(n.as_mut_ptr().cast(), n.len()) };
    format!("{:06}", u32::from_le_bytes(n) % 1_000_000)
}

/// Random lowercase hex string of `bytes * 2` characters.
pub fn random_hex(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    // SAFETY: the pointer and length describe `buf`.
    unsafe { libc::arc4random_buf(buf.as_mut_ptr().cast(), buf.len()) };
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

/// A random 64-bit number.
pub fn random_u64() -> u64 {
    let mut buf = [0u8; 8];
    // SAFETY: the pointer and length describe `buf`.
    unsafe { libc::arc4random_buf(buf.as_mut_ptr().cast(), buf.len()) };
    u64::from_le_bytes(buf)
}

/// This Mac's name on the network, without `.local`.
pub fn hostname() -> String {
    let mut buf = [0u8; 256];
    // SAFETY: the pointer and length describe `buf`.
    let ok = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) } == 0;
    let end = buf.iter().position(|&b| b == 0).unwrap_or(0);
    let name = if ok {
        String::from_utf8_lossy(&buf[..end]).into_owned()
    } else {
        String::new()
    };
    let name = name.split('.').next().unwrap_or("").to_owned();
    if name.is_empty() { "mac".into() } else { name }
}

/// Runs `command` with nothing on its input, and gives how it ended and at most `most` bytes of
/// what it printed. Past `wait` its process group is killed (`TimedOut`). Not for the core thread.
pub fn said(command: &mut Command, wait: Duration, most: u64) -> io::Result<(ExitStatus, Vec<u8>)> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0);
    let mut child = {
        let _spawning = SPAWN.lock().unwrap_or_else(|e| e.into_inner());
        command.spawn()?
    };
    let stdout = child.stdout.take().expect("stdout is piped");
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut out = Vec::new();
        let _ = stdout.take(most).read_to_end(&mut out);
        let _ = tx.send(out);
    });
    let deadline = Instant::now() + wait;
    if let Ok(out) = rx.recv_timeout(wait) {
        while let Ok(state) = child.try_wait() {
            if let Some(status) = state {
                return Ok((status, out));
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            thread::sleep(remaining.min(Duration::from_millis(10)));
        }
    }
    if let Ok(pgid) = libc::pid_t::try_from(child.id())
        && pgid > 0
    {
        // SAFETY: `child` has not been reaped yet, so `pgid` is still its own PGID from
        // `process_group(0)`.
        unsafe { libc::killpg(pgid, libc::SIGKILL) };
    }
    let _ = child.kill();
    let _ = child.wait();
    Err(io::ErrorKind::TimedOut.into())
}

/// Unix milliseconds now.
pub fn now_ms() -> u64 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    now.saturating_add_signed(clock_offset_ms())
}

/// A test's clock: a debug build moves its time by the milliseconds in the file `APPD_CLOCK`
/// names, which is what a wake from sleep looks like. A release build never looks.
fn clock_offset_ms() -> i64 {
    static FILE: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();
    if !cfg!(debug_assertions) {
        return 0;
    }
    FILE.get_or_init(|| std::env::var_os("APPD_CLOCK").map(Into::into))
        .as_ref()
        .and_then(|file| std::fs::read_to_string(file).ok())
        .and_then(|text| text.trim().parse().ok())
        .unwrap_or(0)
}

/// One line to the service log (`crate::log`).
macro_rules! log {
    ($($arg:tt)*) => { $crate::log::write(&format!("{} {}", $crate::sys::now_ms(), format_args!($($arg)*))) };
}
pub(crate) use log;

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use std::path::PathBuf;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("bate-sys-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn write_private_atomic_enforces_0600_and_rejects_symlinks() {
        let dir = TempDir::new("write-private");
        let file = dir.0.join("secret.json");

        write_private_atomic(&file, b"{\"ok\":1}").unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"{\"ok\":1}");
        let mode = fs::symlink_metadata(&file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);

        // Overwriting an existing regular file keeps mode 0600 and replaces contents atomically.
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        write_private_atomic(&file, b"{\"ok\":2}").unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"{\"ok\":2}");
        let mode = fs::symlink_metadata(&file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);

        // A symlink at the destination path is refused and its target is untouched.
        let target = dir.0.join("victim.txt");
        fs::write(&target, "untouched").unwrap();
        let link = dir.0.join("link.json");
        symlink(&target, &link).unwrap();
        let err = write_private_atomic(&link, b"clobber").unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(fs::read_to_string(&target).unwrap(), "untouched");
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }

    #[test]
    fn create_private_dir_enforces_0700_and_rejects_symlinks() {
        let dir = TempDir::new("private-dir");
        let nested = dir.0.join("a/b");
        create_private_dir(&nested).unwrap();
        assert_eq!(
            fs::symlink_metadata(&nested).unwrap().permissions().mode() & 0o777,
            0o700
        );

        // Loosened existing directory is tightened back to 0700.
        fs::set_permissions(&nested, fs::Permissions::from_mode(0o755)).unwrap();
        create_private_dir(&nested).unwrap();
        assert_eq!(
            fs::symlink_metadata(&nested).unwrap().permissions().mode() & 0o777,
            0o700
        );

        // A symlink pointing to an outside directory is refused without changing the target mode.
        let target = dir.0.join("outside");
        fs::create_dir_all(&target).unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o755)).unwrap();
        let link = dir.0.join("dir-link");
        symlink(&target, &link).unwrap();
        let err = create_private_dir(&link).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(
            fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            0o755
        );
    }

    #[test]
    fn a_descriptor_is_said_to_be_what_it_is() {
        let dir = TempDir::new("held-by");
        let path = dir.0.join("notes.txt");
        let file = File::create(&path).unwrap();
        let said = held_by(file.as_raw_fd());
        assert!(said.ends_with("/notes.txt"), "{said}");
        let (one, _other) = UnixStream::pair().unwrap();
        assert_eq!(held_by(one.as_raw_fd()), "a socket");
        assert_eq!(held_by(-1), "not open");
    }
}
