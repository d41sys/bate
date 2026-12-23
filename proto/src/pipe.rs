//! Writing to a child's input without waiting for ever for one that stopped reading, and ending
//! a child whose input was closed.

use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::process::Child;
use std::sync::{Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Children that were let go and may still be ending; `reap` waits for them.
static ENDING: Mutex<Vec<JoinHandle<()>>> = Mutex::new(Vec::new());

/// Ends `child`, spawned in a process group of its own and with its input already closed, on a
/// thread of its own: it has `KILL_GRACE` to end by itself, is told to stop half way through,
/// and at the end every process of its group is killed.
pub fn retire(mut child: Child) {
    let grace = crate::deadlines::KILL_GRACE.get();
    let ended = |child: &mut Child, until: Instant| loop {
        match child.try_wait() {
            Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(10)),
            status => return !matches!(status, Ok(None)),
        }
    };
    let ending = std::thread::spawn(move || {
        let (start, group) = (Instant::now(), child.id() as libc::pid_t);
        if !ended(&mut child, start + grace / 2) {
            // SAFETY: the child was spawned in a group of its own and is not yet waited for.
            unsafe { libc::killpg(group, libc::SIGTERM) };
            ended(&mut child, start + grace);
        }
        // Its children too. A process id is not given out again while its group has members.
        // SAFETY: as above; a group that is already gone only returns ESRCH.
        unsafe { libc::killpg(group, libc::SIGKILL) };
        let _ = child.wait();
    });
    let mut all = ENDING.lock().unwrap_or_else(PoisonError::into_inner);
    all.retain(|ending| !ending.is_finished());
    all.push(ending);
}

/// Waits for every child that was let go: a process does this before it ends.
pub fn reap() {
    let all = std::mem::take(&mut *ENDING.lock().unwrap_or_else(PoisonError::into_inner));
    for ending in all {
        let _ = ending.join();
    }
}

/// Makes writes to `pipe` return instead of waiting for room.
pub fn set_nonblocking(pipe: &impl AsRawFd) -> io::Result<()> {
    let fd = pipe.as_raw_fd();
    // SAFETY: `fd` is open for as long as `pipe` is borrowed; these calls only read and set flags.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    // SAFETY: as above.
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Writes all of `bytes` to the pipe, which does not block, or gives up after `limit`: then the
/// error is `TimedOut`, and the reader may have part of the message.
pub fn write_bounded(
    pipe: &mut (impl Write + AsRawFd),
    mut bytes: &[u8],
    limit: Duration,
) -> io::Result<()> {
    let deadline = Instant::now() + limit;
    while !bytes.is_empty() {
        match pipe.write(bytes) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(n) => bytes = &bytes[n..],
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        format!(
                            "it did not read the message within {} ms",
                            limit.as_millis()
                        ),
                    ));
                }
                let mut ready = libc::pollfd {
                    fd: pipe.as_raw_fd(),
                    events: libc::POLLOUT,
                    revents: 0,
                };
                // SAFETY: one `pollfd` that lives for the call, on a pipe this function borrows.
                unsafe { libc::poll(&mut ready, 1, left.as_millis() as libc::c_int + 1) };
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}
