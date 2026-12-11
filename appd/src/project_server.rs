//! A project's connector: the program the service runs once for the project's bots. It serves
//! MCP over HTTP on a unix socket in its own data folder; the bots reach it only through the
//! service's local port (see `proxy`). The sandbox is `limit`'s, with the data folder in the
//! place of a bot's folder.

use crate::core::Msg;
use crate::sys::{self, log};
use crate::{limit, paths, surfaces};
use proto::projects::ProjectConnector;
use std::collections::HashMap;
use std::ffi::{CString, OsStr};
use std::io::{self, BufRead, Read};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::mpsc::Sender;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;
use std::{fs, thread};

/// The longest path a unix socket may have on macOS.
const MAX_SOCKET_PATH: usize = 103;
/// How often the exit of a program is looked for.
const LOOK: Duration = Duration::from_millis(100);
/// How long a program just started may take to listen.
const LISTEN: Duration = Duration::from_secs(5);
/// Most bytes read from a connector's `stderr` for one log line.
const MAX_STDERR_LINE: u64 = 16 << 10;

/// Process group ids of connectors started by this process, keyed by canonicalized parent + name.
static STARTED_PGIDS: LazyLock<Mutex<HashMap<PathBuf, libc::pid_t>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Where project `id`'s program keeps its files and its socket. Mode 0700.
pub fn data_dir(id: &str) -> PathBuf {
    paths::home().join("project-data").join(id)
}

/// A running program.
pub struct Program {
    child: Arc<Mutex<Child>>,
    pgid: libc::pid_t,
    /// Closes when the service goes, however it goes: the program may watch for that.
    _stdin: ChildStdin,
    pub socket: PathBuf,
    /// The service's own MCP session with it, for surfaces.
    pub link: Arc<surfaces::Link>,
}

/// Normalizes a socket's parent directory without following a symlink at the socket itself.
fn socket_key(socket: &Path) -> PathBuf {
    let Some(name) = socket.file_name() else {
        return socket.to_path_buf();
    };
    match socket.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent
            .canonicalize()
            .map_or_else(|_| socket.to_path_buf(), |p| p.join(name)),
        _ => socket.to_path_buf(),
    }
}

fn register_pgid(socket: &Path, pgid: libc::pid_t) {
    let mut map = STARTED_PGIDS.lock().unwrap_or_else(|e| e.into_inner());
    map.insert(socket_key(socket), pgid);
}

fn unregister_pgid(socket: &Path, pgid: libc::pid_t) {
    let mut map = STARTED_PGIDS.lock().unwrap_or_else(|e| e.into_inner());
    let key = socket_key(socket);
    if map.get(&key) == Some(&pgid) {
        map.remove(&key);
    }
}

fn expected_pgid(socket: &Path) -> Option<libc::pid_t> {
    let map = STARTED_PGIDS.lock().unwrap_or_else(|e| e.into_inner());
    map.get(&socket_key(socket)).copied()
}

/// Verifies `socket` is a real unix socket inside a real directory, never a symlink.
fn check_socket_path(socket: &Path) -> io::Result<()> {
    if let Some(parent) = socket.parent()
        && !parent.as_os_str().is_empty()
    {
        let meta = fs::symlink_metadata(parent)?;
        if !meta.file_type().is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "connector socket parent is not a real directory",
            ));
        }
    }
    let meta = fs::symlink_metadata(socket)?;
    if !meta.file_type().is_socket() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "connector socket path is not a unix socket",
        ));
    }
    Ok(())
}

/// Queries the peer process id on a connected macOS unix stream socket.
fn peer_pid(stream: &UnixStream) -> io::Result<libc::pid_t> {
    let mut pid: libc::pid_t = 0;
    let mut len = std::mem::size_of::<libc::pid_t>() as libc::socklen_t;
    // SAFETY: `stream` holds a valid socket descriptor, and `pid`/`len` are valid out-pointers.
    let rc = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_LOCAL,
            libc::LOCAL_PEERPID,
            (&raw mut pid).cast(),
            &raw mut len,
        )
    };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    if len != std::mem::size_of::<libc::pid_t>() as libc::socklen_t || pid <= 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "connector peer pid is unavailable",
        ));
    }
    Ok(pid)
}

/// Verifies the connected peer runs as this user and — for a connector started by this process —
/// belongs to that connector's isolated process group.
fn verify_peer(stream: &UnixStream, socket: &Path) -> io::Result<()> {
    if !sys::peer_is_self(stream) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "connector peer user does not match service",
        ));
    }
    if let Some(expected) = expected_pgid(socket) {
        let pid = peer_pid(stream)?;
        // SAFETY: `getpgid` accepts any `pid_t` and returns -1 on error.
        let pgid = unsafe { libc::getpgid(pid) };
        if pgid <= 0 || pgid != expected {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "connector peer process group does not match started program",
            ));
        }
    }
    Ok(())
}

/// Connects to a program's socket, waiting for a program just started to listen.
pub fn connect(socket: &Path) -> io::Result<UnixStream> {
    let until = std::time::Instant::now() + LISTEN;
    loop {
        if let Err(e) = check_socket_path(socket) {
            if e.kind() == io::ErrorKind::NotFound && std::time::Instant::now() < until {
                thread::sleep(Duration::from_millis(50));
                continue;
            }
            return Err(e);
        }
        match UnixStream::connect(socket) {
            // Not listening yet (or no more): a started program is given its time.
            Err(e)
                if std::time::Instant::now() < until
                    && matches!(
                        e.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                    ) =>
            {
                thread::sleep(Duration::from_millis(50));
            }
            Ok(stream) => {
                verify_peer(&stream, socket)?;
                return Ok(stream);
            }
            Err(e) => return Err(e),
        }
    }
}

impl Program {
    /// Ends the program and whatever it started.
    pub fn stop(&self) {
        unregister_pgid(&self.socket, self.pgid);
        let mut child = self.child.lock().unwrap_or_else(|e| e.into_inner());
        // Only while it is not reaped: then its process group is still its own.
        if matches!(child.try_wait(), Ok(None)) {
            // SAFETY: a signal to the group of a child that is still ours.
            unsafe { libc::killpg(child.id() as i32, libc::SIGKILL) };
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        unregister_pgid(&self.socket, self.pgid);
    }
}

/// The program as the person wrote it: a path (relative ones start in `work`: the project's
/// folder, or a workplace's) or a name looked up in the service's `PATH`.
fn resolve(command: &str, work: &Path) -> io::Result<PathBuf> {
    if command.contains('/') {
        return Ok(work.join(command));
    }
    on_path(command)
        .ok_or_else(|| io::Error::other(format!("`{command}` is not on the service's PATH")))
}

/// The file called `name` in the first folder of the service's `PATH` that has one.
pub fn on_path(name: &str) -> Option<PathBuf> {
    on_path_in(&std::env::var_os("PATH").unwrap_or_default(), name)
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() || meta.permissions().mode() & 0o111 == 0 {
        return false;
    }
    let Ok(c_path) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: `c_path` is a valid NUL-terminated path for the duration of the call.
    unsafe { libc::access(c_path.as_ptr(), libc::X_OK) == 0 }
}

/// The executable file called `name` in the first non-empty folder of `path` that has one.
pub fn on_path_in(path: &OsStr, name: &str) -> Option<PathBuf> {
    std::env::split_paths(path)
        .filter(|dir| !dir.as_os_str().is_empty())
        .map(|dir| dir.join(name))
        .find(|p| is_executable_file(p))
}

/// Drains `stderr` in bounded chunks of at most `MAX_STDERR_LINE` bytes per emitted line.
fn drain_stderr(stderr: impl Read, mut emit: impl FnMut(&str)) {
    let mut reader = io::BufReader::new(stderr);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match (&mut reader)
            .take(MAX_STDERR_LINE)
            .read_until(b'\n', &mut buf)
        {
            Ok(0) | Err(_) => return,
            Ok(_) => {
                let line = String::from_utf8_lossy(&buf);
                let line = line.trim_end_matches('\n');
                emit(line);
            }
        }
    }
}

/// Starts the program for project `id` for `work`, its folder. A workplace's program (`home`:
/// its folder) starts there and may read it; else it starts in `work`. `egress`: the program
/// reaches no host but through the service's proxy. `Msg::ProjectExited` follows when it ends.
pub fn start(
    id: &str,
    spec: &ProjectConnector,
    work: &str,
    home: Option<&Path>,
    generation: u64,
    tx: Sender<Msg>,
    egress: Option<&limit::Egress>,
) -> io::Result<Program> {
    let work = PathBuf::from(work);
    let data = data_dir(id);
    sys::create_private_dir(&data)?;
    let data = data.canonicalize()?;
    let socket = data.join("mcp");
    if socket.as_os_str().len() > MAX_SOCKET_PATH {
        return Err(io::Error::other(format!(
            "the path {} is too long for a socket",
            socket.display()
        )));
    }
    // A socket left by an earlier run would look like the program being ready.
    let _ = fs::remove_file(&socket);
    let start = home.unwrap_or(&work);
    let program = resolve(&spec.command, start)?;
    let mut command = limit::command(&program, &data, &work, home, false, egress)?;
    command
        .args(&spec.args)
        .env("BATE_MCP_SOCKET", &socket)
        .env_remove(crate::limit::FALLBACK_KEY)
        .current_dir(start)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .process_group(0);
    let mut child = {
        let _spawning = sys::SPAWN.lock().unwrap_or_else(|e| e.into_inner());
        command.spawn()?
    };
    let pgid = child.id() as libc::pid_t;
    register_pgid(&socket, pgid);
    let stdin = child.stdin.take().expect("piped");
    let stderr = child.stderr.take().expect("piped");
    let name = id.to_owned();
    thread::spawn(move || {
        drain_stderr(stderr, |line| log!("project {name}: connector: {line}"));
    });
    log!("project {id}: connector started (pid {pgid})");
    let child = Arc::new(Mutex::new(child));
    let (watched, id) = (child.clone(), id.to_owned());
    thread::spawn(move || {
        let why = loop {
            thread::sleep(LOOK);
            let mut child = watched.lock().unwrap_or_else(|e| e.into_inner());
            match child.try_wait() {
                Ok(None) => {}
                Ok(Some(status)) => break format!("stopped ({status})"),
                Err(e) => break format!("cannot be watched: {e}"),
            }
        };
        let _ = tx.send(Msg::ProjectExited {
            id,
            generation,
            why,
        });
    });
    Ok(Program {
        child,
        pgid,
        _stdin: stdin,
        link: Arc::new(surfaces::Link::new(socket.clone())),
        socket,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;
    use std::os::unix::net::UnixListener;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            static SEQ: AtomicUsize = AtomicUsize::new(0);
            let n = SEQ.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("bp-{}-{n}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn join(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn connect_refuses_symlink_socket_without_connecting() {
        let dir = TempDir::new();
        let target = dir.join("t");
        let listener = UnixListener::bind(&target).unwrap();
        listener.set_nonblocking(true).unwrap();

        let link = dir.join("s");
        std::os::unix::fs::symlink(&target, &link).unwrap();

        let started = std::time::Instant::now();
        let err = connect(&link).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(started.elapsed() < Duration::from_secs(1));
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
    }

    #[test]
    fn connect_refuses_non_socket_and_symlinked_parent() {
        let dir = TempDir::new();

        let file = dir.join("f");
        fs::write(&file, b"not a socket").unwrap();
        assert_eq!(
            connect(&file).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );

        let dangling = dir.join("d");
        std::os::unix::fs::symlink(dir.join("missing"), &dangling).unwrap();
        assert_eq!(
            connect(&dangling).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );

        let real_sub = dir.join("r");
        fs::create_dir_all(&real_sub).unwrap();
        let _listener = UnixListener::bind(real_sub.join("m")).unwrap();
        let link_sub = dir.join("l");
        std::os::unix::fs::symlink(&real_sub, &link_sub).unwrap();
        assert_eq!(
            connect(&link_sub.join("m")).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn connect_verifies_registered_peer_pgid() {
        let dir = TempDir::new();
        let sock = dir.join("m");
        let _listener = UnixListener::bind(&sock).unwrap();

        // Unregistered sockets (e.g. test fixtures) still pass same-UID check.
        assert!(connect(&sock).is_ok());

        // SAFETY: `getpgid(0)` queries this process's own process group id.
        let my_pgid = unsafe { libc::getpgid(0) };
        assert!(my_pgid > 0);
        let wrong_pgid = if my_pgid == 1 { 2 } else { 1 };

        // Register via canonical path and connect via original (potentially `/var/...`) path.
        let canonical_sock = dir.0.canonicalize().unwrap().join("m");
        register_pgid(&canonical_sock, my_pgid);
        let matching = connect(&sock);
        assert!(matching.is_ok());

        register_pgid(&canonical_sock, wrong_pgid);
        let err = connect(&sock).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);

        // Unregistering an older pgid does not remove the newer registration.
        unregister_pgid(&canonical_sock, my_pgid);
        assert_eq!(
            connect(&sock).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );

        unregister_pgid(&canonical_sock, wrong_pgid);
        assert!(connect(&sock).is_ok());
    }

    #[test]
    fn drain_stderr_bounds_newline_free_output() {
        let limit = MAX_STDERR_LINE as usize;
        let mut data = vec![b'a'; limit * 2 + 123];
        data.extend_from_slice(b"\nshort\nbad\xffutf8\n");

        let mut lines = Vec::new();
        drain_stderr(io::Cursor::new(data), |line| lines.push(line.to_owned()));

        assert_eq!(lines.len(), 5);
        assert_eq!(lines[0].len(), limit);
        assert_eq!(lines[1].len(), limit);
        assert_eq!(lines[2].len(), 123);
        assert!(lines[..3].iter().all(|s| s.bytes().all(|b| b == b'a')));
        assert_eq!(lines[3], "short");
        assert_eq!(lines[4], "bad\u{FFFD}utf8");
    }

    #[test]
    fn on_path_in_skips_empty_segments_and_non_executable_files() {
        let dir = TempDir::new();
        let nonexec = dir.join("noexec");
        let exec = dir.join("exec");
        let linkdir = dir.join("link");
        fs::create_dir_all(&nonexec).unwrap();
        fs::create_dir_all(&exec).unwrap();
        fs::create_dir_all(&linkdir).unwrap();

        let dirbin = nonexec.join("dirbin");
        fs::create_dir_all(&dirbin).unwrap();
        fs::set_permissions(&dirbin, fs::Permissions::from_mode(0o755)).unwrap();

        let noexec_tool = nonexec.join("tool");
        fs::write(&noexec_tool, b"#!/bin/sh\n").unwrap();
        fs::set_permissions(&noexec_tool, fs::Permissions::from_mode(0o644)).unwrap();

        let exec_tool = exec.join("tool");
        fs::write(&exec_tool, b"#!/bin/sh\n").unwrap();
        fs::set_permissions(&exec_tool, fs::Permissions::from_mode(0o755)).unwrap();

        let path = std::env::join_paths([&nonexec, &exec]).unwrap();
        assert_eq!(on_path_in(&path, "tool"), Some(exec_tool.clone()));
        assert_eq!(on_path_in(&path, "dirbin"), None);

        let sym_exec = linkdir.join("symtool");
        let sym_noexec = linkdir.join("symnoexec");
        std::os::unix::fs::symlink(&exec_tool, &sym_exec).unwrap();
        std::os::unix::fs::symlink(&noexec_tool, &sym_noexec).unwrap();
        let link_path = std::env::join_paths([&linkdir]).unwrap();
        assert_eq!(on_path_in(&link_path, "symtool"), Some(sym_exec));
        assert_eq!(on_path_in(&link_path, "symnoexec"), None);

        let mut with_empty = OsString::from(":");
        with_empty.push(&nonexec);
        with_empty.push("::");
        with_empty.push(&exec);
        assert_eq!(on_path_in(&with_empty, "tool"), Some(exec_tool.clone()));

        // Relative path to `exec_tool` resolves from CWD, so empty PATH entries must be ignored.
        let cwd = std::env::current_dir().unwrap();
        let depth = cwd
            .components()
            .filter(|c| matches!(c, std::path::Component::Normal(_)))
            .count()
            .max(
                cwd.canonicalize()
                    .unwrap()
                    .components()
                    .filter(|c| matches!(c, std::path::Component::Normal(_)))
                    .count(),
            );
        let mut rel = PathBuf::new();
        for _ in 0..depth {
            rel.push("..");
        }
        rel.push(exec_tool.strip_prefix("/").unwrap());
        let rel_str = rel.to_str().unwrap();
        assert!(is_executable_file(Path::new(rel_str)));
        assert_eq!(on_path_in(OsStr::new(""), rel_str), None);
        assert_eq!(on_path_in(OsStr::new("::"), rel_str), None);
    }
}
