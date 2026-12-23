//! A folder held open, and a file replaced in it durably: the one write path of the engine's
//! tools, the service's undo and its notes (see "Undo" in PROTOCOL.md).

use std::ffi::{CStr, CString, OsStr};
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;
use std::time::{Duration, Instant};

/// Most names `Dir::names` gives: the bot decides how many there are, and the service's one
/// thread reads them.
const MAX_NAMES: usize = 10_000;

/// A folder held open. A bot can swap anything in its own folder for a link at any moment, so
/// the service reaches in only through this: what is done here stays in this very folder, and
/// a name in it is never followed if it is a link.
pub struct Dir(OwnedFd);

/// `readdir` says an error and the end alike, but for `errno`.
///
/// # Safety
/// Writes this thread's `errno`.
unsafe fn clear_errno() {
    // SAFETY: the pointer is this thread's `errno`.
    unsafe {
        #[cfg(target_os = "macos")]
        {
            *libc::__error() = 0;
        }
        #[cfg(not(target_os = "macos"))]
        {
            *libc::__errno_location() = 0;
        }
    }
}

/// Copies the extended attributes and the access list of `from` to `to`.
#[cfg(target_os = "macos")]
fn carry_over(from: &File, to: &File) -> io::Result<()> {
    // SAFETY: two open descriptors; no state object.
    done(unsafe {
        libc::fcopyfile(
            from.as_raw_fd(),
            to.as_raw_fd(),
            std::ptr::null_mut(),
            libc::COPYFILE_XATTR | libc::COPYFILE_ACL,
        )
    })
}

#[cfg(not(target_os = "macos"))]
fn carry_over(_from: &File, _to: &File) -> io::Result<()> {
    Ok(())
}

/// Has `file` (or a folder) reach the disk, past the drive's cache where the volume can do that.
/// One that cannot (a network volume) gets a plain `fsync`; only a failure of the flush that
/// was made is an error.
pub fn sync_file(file: &File) -> io::Result<()> {
    or_fsync(file.sync_all(), file)
}

/// What `full`, the flush past the drive's cache, comes to: `fsync` when it is not supported.
fn or_fsync(full: io::Result<()>, file: &File) -> io::Result<()> {
    match full {
        Err(e)
            if matches!(
                e.raw_os_error(),
                Some(libc::ENOTSUP | libc::ENOTTY | libc::EINVAL | libc::ENOSYS)
            ) =>
        {
            // SAFETY: `file` is open for as long as it is borrowed.
            done(unsafe { libc::fsync(file.as_raw_fd()) })
        }
        full => full,
    }
}

/// Holds the folder `path` shared, as whoever changes files does from before it has their
/// earlier content kept until it has said what became of them. `None` when another process
/// holds it alone for longer than `wait`.
pub fn hold(path: &Path, wait: Duration) -> io::Result<Option<File>> {
    let folder = File::open(path)?;
    let until = Instant::now() + wait;
    loop {
        match flock(&folder, libc::LOCK_SH | libc::LOCK_NB) {
            Ok(()) => return Ok(Some(folder)),
            Err(e) if e.kind() != io::ErrorKind::WouldBlock => return Err(e),
            Err(_) if Instant::now() >= until => return Ok(None),
            Err(_) => std::thread::sleep(Duration::from_millis(10)),
        }
    }
}

/// Holds the folder `path` alone, waiting for every `hold` of it to end; `waiting` is called
/// first when there is one to wait for. A process that ends lets go.
pub fn hold_alone(path: &Path, waiting: impl FnOnce()) -> io::Result<File> {
    let folder = File::open(path)?;
    match flock(&folder, libc::LOCK_EX | libc::LOCK_NB) {
        Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
            waiting();
            flock(&folder, libc::LOCK_EX)?;
        }
        other => other?,
    }
    Ok(folder)
}

fn flock(file: &File, operation: libc::c_int) -> io::Result<()> {
    loop {
        // SAFETY: `file` is open for as long as it is borrowed.
        match done(unsafe { libc::flock(file.as_raw_fd(), operation) }) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            other => return other,
        }
    }
}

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

    /// Opens the full path `path`, no part of which may be a link: what a caller resolved
    /// earlier is reached only while nothing on the way was swapped for one.
    #[cfg(target_os = "macos")]
    pub fn open_exact(path: &Path) -> io::Result<Dir> {
        let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW_ANY | libc::O_CLOEXEC;
        // SAFETY: the name is a valid C string for the call; a returned descriptor is ours.
        let fd = unsafe { libc::open(c_name(path.as_os_str())?.as_ptr(), flags) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `fd` was just opened and nothing else owns it.
        Ok(Dir(unsafe { OwnedFd::from_raw_fd(fd) }))
    }

    #[cfg(not(target_os = "macos"))]
    pub fn open_exact(path: &Path) -> io::Result<Dir> {
        let mut dir = Dir::open(Path::new("/"))?;
        for part in path.components().skip(1) {
            dir = Dir::open_at(dir.0.as_raw_fd(), part.as_os_str())?;
        }
        Ok(dir)
    }

    /// The device and inode of this folder: which one it is, whatever its path says later.
    pub fn id(&self) -> io::Result<(u64, u64)> {
        let meta = File::from(self.0.try_clone()?).metadata()?;
        Ok((meta.dev(), meta.ino()))
    }

    /// Has what was made, renamed or removed in this folder reach the disk.
    pub fn sync(&self) -> io::Result<()> {
        sync_file(&File::from(self.0.try_clone()?))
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
            self.mkdir(name, 0o700)?;
        }
        Dir::open_at(self.0.as_raw_fd(), name.as_ref())
    }

    /// Makes the folder `name` here (`mode` less the umask) if missing, durably.
    pub fn mkdir(&self, name: &str, mode: libc::mode_t) -> io::Result<()> {
        // SAFETY: a valid descriptor and C string for the call.
        let made = done(unsafe {
            libc::mkdirat(self.0.as_raw_fd(), c_name(name.as_ref())?.as_ptr(), mode)
        });
        match made {
            Ok(()) => self.sync(),
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => Err(e),
            Err(_) => Ok(()),
        }
    }

    /// Sets this folder's mode (e.g. `0o700`) on the open descriptor, never by path.
    pub fn chmod(&self, mode: libc::mode_t) -> io::Result<()> {
        // SAFETY: `self.0` is an open directory descriptor.
        done(unsafe { libc::fchmod(self.0.as_raw_fd(), mode) })
    }

    /// Opens the file `name` here with `flags` (never through a link, never waiting on a pipe).
    fn file(&self, name: &str, flags: libc::c_int, mode: libc::c_uint) -> io::Result<File> {
        let flags = flags | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC;
        // SAFETY: a valid descriptor and C string for the call; a returned descriptor is ours.
        let fd = unsafe {
            libc::openat(
                self.0.as_raw_fd(),
                c_name(name.as_ref())?.as_ptr(),
                flags,
                mode,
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
        let file = match self.file(name, libc::O_RDONLY, 0) {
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

    /// Whether anything, a link included, has the name `name` here.
    pub fn exists(&self, name: &str) -> io::Result<bool> {
        let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
        // SAFETY: a valid descriptor and C string, and room for the answer, for the call.
        match done(unsafe {
            libc::fstatat(
                self.0.as_raw_fd(),
                c_name(name.as_ref())?.as_ptr(),
                stat.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        }) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// A new file `name`; fails if anything has that name.
    pub fn create(&self, name: &str) -> io::Result<File> {
        self.file(name, libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL, 0o600)
    }

    /// Makes the file `name` here with `bytes` and `mode` (0600 without one): a new file that
    /// takes the name's place whole, so a link under that name is replaced, not followed. On
    /// return the file and the folder have reached the disk.
    pub fn put(&self, name: &str, bytes: &[u8], mode: Option<u32>) -> io::Result<()> {
        // Not made from `name`, which may be as long as a name can be.
        let mut random = [0u8; 8];
        File::open("/dev/urandom")?.read_exact(&mut random)?;
        let tmp = format!(".bate-{:016x}", u64::from_ne_bytes(random));
        self.replace(&tmp, name, bytes, mode.or(Some(0o600)), || Ok(()))
    }

    /// `put` by way of the file `tmp` here (without a `mode`, that of any new file: 0666 less
    /// the umask), with `unchanged` asked last, right before the name
    /// is taken: an error from it leaves `name` as it is. The extended attributes and access
    /// list of the file that is replaced are carried over. An error after the rename (the
    /// folder could not be flushed) leaves the new file: the caller looks at what is there.
    pub fn replace(
        &self,
        tmp: &str,
        name: &str,
        bytes: &[u8],
        mode: Option<u32>,
        unchanged: impl FnOnce() -> io::Result<()>,
    ) -> io::Result<()> {
        let create = if mode.is_some() { 0o600 } else { 0o666 };
        let written = self
            .file(tmp, libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL, create)
            .and_then(|mut file| {
                if let Some(old) = self.regular(name)? {
                    carry_over(&old, &file)?;
                }
                if let Some(mode) = mode {
                    file.set_permissions(fs::Permissions::from_mode(mode))?;
                }
                io::Write::write_all(&mut file, bytes)?;
                sync_file(&file)
            })
            .and_then(|()| unchanged())
            .and_then(|()| self.rename(tmp, name));
        if written.is_err() {
            let _ = self.remove(tmp);
            return written;
        }
        self.sync()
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
                clear_errno();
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

    #[test]
    fn a_volume_without_a_full_flush_is_flushed_plainly_and_other_failures_stay() {
        let path = std::env::temp_dir().join(format!("proto-sync-{}", std::process::id()));
        let file = File::create(&path).unwrap();
        let failed = |code| or_fsync(Err(io::Error::from_raw_os_error(code)), &file);
        for unsupported in [libc::ENOTSUP, libc::ENOTTY, libc::EINVAL] {
            assert!(failed(unsupported).is_ok(), "{unsupported}");
        }
        for real in [libc::EIO, libc::ENOSPC] {
            assert_eq!(failed(real).unwrap_err().raw_os_error(), Some(real));
        }
        fs::remove_file(path).unwrap();
    }
}
