//! A folder held open, and a file replaced in it durably: the one write path of the engine's
//! tools, the service's undo and its notes (see "Undo" in PROTOCOL.md).

use std::ffi::{CStr, CString, OsStr};
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Most names `Dir::names` gives: the bot decides how many there are, and the service's one
/// thread reads them.
pub const MAX_NAMES: usize = 10_000;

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

/// `path` as the system names what is there: every link followed, each name spelled as on the
/// disk, and a folder of the data volume never by its second name (`/System/Volumes/Data/Users`
/// for `/Users`), which no rule of the sandbox matches. What goes into such a rule, or is
/// compared with another folder as text, comes from here.
pub fn real_path(path: &Path) -> io::Result<PathBuf> {
    let path = path.canonicalize()?;
    #[cfg(target_os = "macos")]
    {
        // A file may have several names: its folder is asked, and keeps the name it has.
        let file = (!path.is_dir()).then(|| path.file_name()).flatten();
        let folder = match file {
            Some(_) => path.parent().unwrap_or(Path::new("/")),
            None => &path,
        };
        let mut real = full_path(folder)?;
        real.extend(file);
        Ok(real)
    }
    #[cfg(not(target_os = "macos"))]
    Ok(path)
}

/// The path the system has for what is at `path`, which it is only asked about, as by `stat`:
/// nothing is opened, so macOS asks the person for nothing and nobody waits for them.
#[cfg(target_os = "macos")]
fn full_path(path: &Path) -> io::Result<PathBuf> {
    let mut asked = libc::attrlist {
        bitmapcount: libc::ATTR_BIT_MAP_COUNT,
        reserved: 0,
        commonattr: libc::ATTR_CMN_FULLPATH,
        volattr: 0,
        dirattr: 0,
        fileattr: 0,
        forkattr: 0,
    };
    // The answer's length, then where the name is from here and how long, then the name.
    let mut answer = [0u8; 12 + libc::PATH_MAX as usize];
    let name = c_name(path.as_os_str())?;
    // SAFETY: a valid C string, the list of what is asked, and a buffer of the size given.
    done(unsafe {
        libc::getattrlist(
            name.as_ptr(),
            (&raw mut asked).cast(),
            answer.as_mut_ptr().cast(),
            answer.len(),
            0,
        )
    })?;
    let offset = i32::from_ne_bytes([answer[4], answer[5], answer[6], answer[7]]);
    let full = usize::try_from(offset)
        .ok()
        .and_then(|offset| answer.get(4 + offset..))
        .and_then(|name| CStr::from_bytes_until_nul(name).ok())
        .ok_or_else(|| io::Error::other("the system gave no path"))?;
    Ok(OsStr::from_bytes(full.to_bytes()).into())
}

/// The path the system has for an open file.
#[cfg(target_os = "macos")]
fn path_of(file: &File) -> io::Result<PathBuf> {
    let mut path = [0u8; libc::PATH_MAX as usize];
    // SAFETY: an open descriptor and a buffer of the size the call asks for.
    done(unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETPATH, path.as_mut_ptr()) })?;
    let path = CStr::from_bytes_until_nul(&path).map_err(io::Error::other)?;
    Ok(OsStr::from_bytes(path.to_bytes()).into())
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

    /// A new file `name` here with what `from`, an open file, holds and the time it was last
    /// changed; fails if anything has that name. The disk keeps one copy until either changes,
    /// where it can.
    pub fn copy_in(&self, from: &File, name: &str) -> io::Result<()> {
        #[cfg(target_os = "macos")]
        {
            // SAFETY: two open descriptors and a valid C string for the call.
            let cloned = done(unsafe {
                libc::fclonefileat(
                    from.as_raw_fd(),
                    self.0.as_raw_fd(),
                    c_name(name.as_ref())?.as_ptr(),
                    0,
                )
            });
            match cloned {
                Err(e) if matches!(e.raw_os_error(), Some(libc::ENOTSUP | libc::EXDEV)) => {}
                cloned => return cloned,
            }
        }
        let mut to = self.create(name)?;
        let written = io::copy(&mut &*from, &mut to)
            .and_then(|_| to.set_modified(from.metadata()?.modified()?));
        if written.is_err() {
            // A part of the file must not keep the name.
            let _ = self.remove(name);
        }
        written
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

    /// Makes the new file `tmp` here with `bytes`, on the disk on return: with the mode,
    /// extended attributes and access list of the plain file `like` when there is one.
    pub fn stage(&self, tmp: &str, bytes: &[u8], like: Option<&str>) -> io::Result<()> {
        let old = like.map(|name| self.regular(name)).transpose()?.flatten();
        let create = if old.is_some() { 0o600 } else { 0o666 };
        let mut file = self.file(tmp, libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL, create)?;
        let written = (|| {
            if let Some(old) = old {
                carry_over(&old, &file)?;
                file.set_permissions(old.metadata()?.permissions())?;
            }
            io::Write::write_all(&mut file, bytes)?;
            sync_file(&file)
        })();
        if written.is_err() {
            let _ = self.remove(tmp);
        }
        written
    }

    /// Gives `from` the name `to`, both here, only if nothing has that name. On a volume that
    /// cannot do it in one step (ExFAT, some network shares), `to` is made as a new file that
    /// only takes a free name, and `from` then removed.
    #[cfg(target_os = "macos")]
    pub fn rename_new(&self, from: &str, to: &str) -> io::Result<()> {
        match self.rename_with(from, to, libc::RENAME_EXCL) {
            Err(e) if e.raw_os_error() == Some(libc::ENOTSUP) => self.copy_new(from, to),
            renamed => renamed,
        }
    }

    /// The fallback of `rename_new`. What is written into `from` while it is copied is lost, so
    /// `from` is a file only the caller writes.
    #[cfg(target_os = "macos")]
    fn copy_new(&self, from: &str, to: &str) -> io::Result<()> {
        let mut bytes = Vec::new();
        self.regular(from)?
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?
            .read_to_end(&mut bytes)?;
        self.stage(to, &bytes, Some(from))?;
        // `to` has the text now: a `from` that stays is a file too many, not a failure.
        let _ = self.remove(from);
        Ok(())
    }

    /// Moves what may be another writer's file `from` to `to`, a name here that only the
    /// caller uses and that is free.
    pub fn rename_own(&self, from: &str, to: &str) -> io::Result<()> {
        #[cfg(target_os = "macos")]
        let renamed = self.rename_with(from, to, libc::RENAME_EXCL);
        #[cfg(not(target_os = "macos"))]
        let renamed = self.rename_new(from, to);
        match renamed {
            Err(e) if e.raw_os_error() == Some(libc::ENOTSUP) => {
                if self.exists(to)? {
                    return Err(io::Error::from(io::ErrorKind::AlreadyExists));
                }
                self.rename(from, to)
            }
            renamed => renamed,
        }
    }

    #[cfg(not(target_os = "macos"))]
    pub fn rename_new(&self, from: &str, to: &str) -> io::Result<()> {
        let fd = self.0.as_raw_fd();
        // SAFETY: valid descriptors and C strings for the call.
        done(unsafe {
            libc::linkat(
                fd,
                c_name(from.as_ref())?.as_ptr(),
                fd,
                c_name(to.as_ref())?.as_ptr(),
                0,
            )
        })?;
        self.remove(from).map(drop)
    }

    /// Exchanges what the names `a` and `b` here stand for, in one step: both must exist.
    /// `ENOTSUP` where the volume cannot.
    #[cfg(target_os = "macos")]
    pub fn swap(&self, a: &str, b: &str) -> io::Result<()> {
        self.rename_with(a, b, libc::RENAME_SWAP)
    }

    #[cfg(not(target_os = "macos"))]
    pub fn swap(&self, _a: &str, _b: &str) -> io::Result<()> {
        Err(io::Error::from_raw_os_error(libc::ENOTSUP))
    }

    #[cfg(target_os = "macos")]
    fn rename_with(&self, from: &str, to: &str, flags: libc::c_uint) -> io::Result<()> {
        let fd = self.0.as_raw_fd();
        // SAFETY: valid descriptors and C strings for the call.
        done(unsafe {
            libc::renameatx_np(
                fd,
                c_name(from.as_ref())?.as_ptr(),
                fd,
                c_name(to.as_ref())?.as_ptr(),
                flags,
            )
        })
    }

    /// Removes the folder `name` here; an error if it is not empty.
    pub fn rmdir(&self, name: &str) -> io::Result<()> {
        // SAFETY: a valid descriptor and C string for the call.
        done(unsafe {
            libc::unlinkat(
                self.0.as_raw_fd(),
                c_name(name.as_ref())?.as_ptr(),
                libc::AT_REMOVEDIR,
            )
        })
    }

    /// The name the plain file or folder `name` here has on the disk, which may differ in letter
    /// case or form from the one it was asked by. `name` itself where the system cannot say.
    pub fn spelled(&self, name: &str) -> io::Result<String> {
        let file = self.file(name, libc::O_RDONLY, 0)?;
        #[cfg(target_os = "macos")]
        if let Ok(path) = path_of(&file)
            && let Some(last) = path.file_name()
            && let Some(last) = last.to_str()
        {
            return Ok(last.to_owned());
        }
        drop(file);
        Ok(name.to_owned())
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

    /// Naming a folder asks the system about it and opens nothing: an open is what macOS asks
    /// the person about, and waits for, in a folder it protects.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_folder_that_may_not_be_opened_is_still_named() {
        let dir = std::env::temp_dir().join(format!("proto-{}-named", std::process::id()));
        let locked = dir.join("locked");
        fs::create_dir_all(&locked).unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
        let named = real_path(&locked);
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
        let parent = real_path(&dir).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(named.unwrap(), parent.join("locked"));
    }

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
