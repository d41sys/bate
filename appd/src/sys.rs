//! Thin wrappers over the libc calls the service needs.

use std::ffi::{CStr, CString, OsStr};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::path::Path;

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
        .and_then(|()| fs::rename(&tmp, path));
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

/// Unix milliseconds now.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// One line to the service log (`crate::log`).
macro_rules! log {
    ($($arg:tt)*) => { $crate::log::write(&format!("{} {}", $crate::sys::now_ms(), format_args!($($arg)*))) };
}
pub(crate) use log;

/// Most names `Dir::names` gives: the bot decides how many there are, and the service's one
/// thread reads them.
const MAX_NAMES: usize = 10_000;

/// A folder held open. A bot can swap anything in its own folder for a link at any moment, so
/// the service reaches in only through this: what is done here stays in this very folder, and
/// a name in it is never followed if it is a link.
pub struct Dir(OwnedFd);

fn c_name(name: &OsStr) -> io::Result<CString> {
    CString::new(name.as_bytes()).map_err(|_| io::Error::other("a name with a NUL byte"))
}

fn done(result: libc::c_int) -> io::Result<()> {
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

impl Dir {
    /// Opens `path`; its last part must be a real folder. The parts before it must be the
    /// service's own.
    pub fn open(path: &Path) -> io::Result<Dir> {
        Dir::open_at(libc::AT_FDCWD, path.as_os_str())
    }

    fn open_at(at: libc::c_int, name: &OsStr) -> io::Result<Dir> {
        let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
        // SAFETY: the name is a valid C string for the call; a returned descriptor is ours.
        let fd = unsafe { libc::openat(at, c_name(name)?.as_ptr(), flags) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `fd` was just opened and nothing else owns it.
        Ok(Dir(unsafe { OwnedFd::from_raw_fd(fd) }))
    }

    /// The folder `name` in this one, made (mode 0700) if missing.
    pub fn subdir(&self, name: &str, create: bool) -> io::Result<Dir> {
        if create {
            // SAFETY: a valid descriptor and C string for the call.
            let made = done(unsafe {
                libc::mkdirat(self.0.as_raw_fd(), c_name(name.as_ref())?.as_ptr(), 0o700)
            });
            match made {
                Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
                _ => {}
            }
        }
        Dir::open_at(self.0.as_raw_fd(), name.as_ref())
    }

    /// Sets this folder's mode (e.g. `0o700`) on the open descriptor, never by path.
    pub fn chmod(&self, mode: libc::mode_t) -> io::Result<()> {
        // SAFETY: `self.0` is an open directory descriptor.
        done(unsafe { libc::fchmod(self.0.as_raw_fd(), mode) })
    }

    /// Opens the file `name` here with `flags` (never through a link, never waiting on a pipe).
    fn file(&self, name: &str, flags: libc::c_int) -> io::Result<File> {
        let flags = flags | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC;
        // SAFETY: a valid descriptor and C string for the call; a returned descriptor is ours.
        let fd = unsafe {
            libc::openat(
                self.0.as_raw_fd(),
                c_name(name.as_ref())?.as_ptr(),
                flags,
                0o600 as libc::c_uint,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `fd` was just opened and nothing else owns it.
        Ok(unsafe { File::from_raw_fd(fd) })
    }

    /// The plain file `name` for reading: `None` if there is none, or it is a link, a pipe, or
    /// a file with a second name elsewhere (a link too).
    pub fn read(&self, name: &str) -> io::Result<Option<File>> {
        match self.regular(name)? {
            Some(file) if file.metadata()?.nlink() == 1 => Ok(Some(file)),
            _ => Ok(None),
        }
    }

    /// The regular file `name` for reading: `None` if there is none, or it is a link or a pipe.
    pub fn regular(&self, name: &str) -> io::Result<Option<File>> {
        let file = match self.file(name, libc::O_RDONLY) {
            Ok(file) => file,
            // `ELOOP`: the name is a link.
            Err(e)
                if e.kind() == io::ErrorKind::NotFound || e.raw_os_error() == Some(libc::ELOOP) =>
            {
                return Ok(None);
            }
            Err(e) => return Err(e),
        };
        Ok(file.metadata()?.is_file().then_some(file))
    }

    /// A new file `name`; fails if anything has that name.
    pub fn create(&self, name: &str) -> io::Result<File> {
        self.file(name, libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL)
    }

    /// Makes the file `name` here with `bytes` and `mode` (0600 without one): a new file that
    /// takes the name's place whole, so a link under that name is replaced, not followed.
    pub fn put(&self, name: &str, bytes: &[u8], mode: Option<u32>) -> io::Result<()> {
        // Not made from `name`, which may be as long as a name can be.
        let tmp = format!(".bate-{}", random_hex(8));
        let written = self
            .create(&tmp)
            .and_then(|mut file| {
                if let Some(mode) = mode {
                    file.set_permissions(fs::Permissions::from_mode(mode))?;
                }
                io::Write::write_all(&mut file, bytes)
            })
            .and_then(|()| self.rename(&tmp, name));
        if written.is_err() {
            let _ = self.remove(&tmp);
        }
        written
    }

    /// Gives `from` the name `to`, both here, in place of whatever had it (a link is replaced,
    /// not followed).
    pub fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        let fd = self.0.as_raw_fd();
        // SAFETY: valid descriptors and C strings for the call.
        done(unsafe {
            libc::renameat(
                fd,
                c_name(from.as_ref())?.as_ptr(),
                fd,
                c_name(to.as_ref())?.as_ptr(),
            )
        })
    }

    /// Moves `from`, a path of the service's own, in here as `name`.
    pub fn take(&self, from: &Path, name: &str) -> io::Result<()> {
        // SAFETY: valid descriptors and C strings for the call.
        done(unsafe {
            libc::renameat(
                libc::AT_FDCWD,
                c_name(from.as_os_str())?.as_ptr(),
                self.0.as_raw_fd(),
                c_name(name.as_ref())?.as_ptr(),
            )
        })
    }

    /// Moves `name` out of here to `to`, a path of the service's own; false if there was none.
    pub fn give(&self, name: &str, to: &Path) -> io::Result<bool> {
        // SAFETY: valid descriptors and C strings for the call.
        let moved = done(unsafe {
            libc::renameat(
                self.0.as_raw_fd(),
                c_name(name.as_ref())?.as_ptr(),
                libc::AT_FDCWD,
                c_name(to.as_os_str())?.as_ptr(),
            )
        });
        match moved {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// Removes the file or link `name`; false if there was none.
    pub fn remove(&self, name: &str) -> io::Result<bool> {
        // SAFETY: a valid descriptor and C string for the call.
        match done(unsafe {
            libc::unlinkat(self.0.as_raw_fd(), c_name(name.as_ref())?.as_ptr(), 0)
        }) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// The names in this folder (without `.` and `..`), `MAX_NAMES` at most.
    // shortcut: a folder with more entries is listed in part, in no order; page the listing
    // if a bot's memory or skills ever need that many.
    pub fn names(&self) -> io::Result<Vec<String>> {
        // SAFETY: `dup` gives a descriptor of our own, which `fdopendir` takes over and
        // `closedir` closes; `readdir`'s entry is read before the next call.
        unsafe {
            let fd = libc::dup(self.0.as_raw_fd());
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            let stream = libc::fdopendir(fd);
            if stream.is_null() {
                let error = io::Error::last_os_error();
                libc::close(fd);
                return Err(error);
            }
            // The copy shares its place in the folder with every earlier listing.
            libc::rewinddir(stream);
            let mut names = Vec::new();
            let mut failed = None;
            while names.len() < MAX_NAMES {
                *libc::__error() = 0;
                let entry = libc::readdir(stream);
                if entry.is_null() {
                    failed =
                        Some(io::Error::last_os_error()).filter(|e| e.raw_os_error() != Some(0));
                    break;
                }
                let name = CStr::from_ptr((*entry).d_name.as_ptr());
                if let Ok(name) = name.to_str()
                    && name != "."
                    && name != ".."
                {
                    names.push(name.to_owned());
                }
            }
            libc::closedir(stream);
            failed.map_or(Ok(names), Err)
        }
    }
}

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
}
