//! A routine's precheck: a command that runs before the bot, with no model, in the limits of the
//! bot's own commands (`limit::command`). Its time and its output are bounded. A hand-off's
//! acceptance command runs the same way, after the worker's turn.

use crate::sys;
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};
use std::{io, thread};

/// How long a routine's precheck may run before it is killed: it runs before every start.
pub const WAIT: Duration = Duration::from_secs(20);

/// How long a hand-off's acceptance command may run: a test run takes minutes. As long as the
/// engine gives a bot's own check before done.
pub const HANDOFF_WAIT: Duration = Duration::from_secs(600);

/// How much of its output is kept; the rest is read and dropped.
pub const MAX_OUTPUT: usize = 4096;

pub enum Checked {
    /// Exit 0, with what it printed (standard output and error together).
    Passed(String),
    /// Any other end: how it ended (`exit code 1`, `ended by a signal`, `did not end in 20 s`,
    /// `cancelled`) and what it printed. `exited`: it came to its end with a code of its own,
    /// which is how it says no.
    Stopped {
        how: String,
        output: String,
        exited: bool,
    },
}

/// Runs `command` to its end, or until `cancel` is set or `wait` is over, which kill it, and keeps
/// `most` bytes of its output. An error: it could not be started.
pub fn run(
    command: Command,
    cancel: &AtomicBool,
    wait: Duration,
    most: usize,
) -> io::Result<Checked> {
    run_on(command, Stdio::null(), cancel, wait, most, || ())
}

/// The same for a command that reads `input`. `first` is called when it has printed something, or
/// ended.
pub fn run_on(
    mut command: Command,
    input: Stdio,
    cancel: &AtomicBool,
    wait: Duration,
    most: usize,
    first: impl FnOnce() + Send + 'static,
) -> io::Result<Checked> {
    let (mut reader, writer) = io::pipe()?;
    command
        .stdin(input)
        .stdout(writer.try_clone()?)
        .stderr(writer)
        .process_group(0);
    let mut child = {
        let _spawning = sys::SPAWN.lock().unwrap_or_else(|e| e.into_inner());
        command.spawn()?
    };
    // Closes this side of the pipe, so the reader sees the end of the output.
    drop(command);
    let (done, finished) = mpsc::channel();
    let printed = Arc::new(Mutex::new((Vec::new(), false)));
    let into = Arc::clone(&printed);
    thread::spawn(move || {
        let mut begun = Vec::new();
        let _ = (&mut reader).take(1).read_to_end(&mut begun);
        first();
        read_bounded(io::Cursor::new(begun).chain(reader), most, &into);
        let _ = done.send(());
    });
    let started = Instant::now();
    let mut under = Vec::new();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break Some(status);
        }
        under = children(&child);
        if cancel.load(Ordering::Relaxed) {
            end(&mut child, &under);
            return Ok(Checked::Stopped {
                how: "cancelled".into(),
                output: String::new(),
                exited: false,
            });
        }
        if started.elapsed() >= wait {
            break None;
        }
        thread::sleep(Duration::from_millis(20));
    };
    // What a command that came to its own end left behind outside its group may stay.
    if status.is_some_and(|s| s.code().is_some()) {
        under.clear();
    }
    end(&mut child, &under);
    // What stays may hold the output open: then it is what has come so far.
    let _ = finished.recv_timeout(Duration::from_secs(1));
    let (mut out, cut) = std::mem::take(&mut *printed.lock().unwrap_or_else(|e| e.into_inner()));
    if cut {
        trim_incomplete_utf8(&mut out);
    }
    let out = String::from_utf8_lossy(&out).into_owned();
    Ok(match status {
        Some(s) if s.success() => Checked::Passed(out),
        Some(s) => Checked::Stopped {
            exited: s.code().is_some(),
            how: match s.code() {
                Some(code) => format!("exit code {code}"),
                None => "ended by a signal".into(),
            },
            output: out,
        },
        None => Checked::Stopped {
            how: format!("did not end in {} s", wait.as_secs()),
            output: out,
            exited: false,
        },
    })
}

/// Reads `reader` to EOF, retrying `EINTR`. `into` gets at most `limit` bytes as they come, and
/// whether there were more.
fn read_bounded(mut reader: impl Read, limit: usize, into: &Mutex<(Vec<u8>, bool)>) {
    let mut chunk = [0u8; 1024];
    loop {
        match reader.read(&mut chunk) {
            Ok(0) => return,
            Ok(n) => {
                let mut into = into.lock().unwrap_or_else(|e| e.into_inner());
                let room = limit - into.0.len();
                into.0.extend_from_slice(&chunk[..n.min(room)]);
                into.1 |= n > room;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return,
        }
    }
}

/// Drops an incomplete UTF-8 character left at the end when output was cut at a byte limit.
fn trim_incomplete_utf8(bytes: &mut Vec<u8>) {
    if bytes.is_empty() {
        return;
    }
    let start = bytes.len().saturating_sub(4);
    let mut i = bytes.len() - 1;
    while i > start && (bytes[i] & 0xC0) == 0x80 {
        i -= 1;
    }
    if let Err(e) = std::str::from_utf8(&bytes[i..])
        && e.valid_up_to() == 0
        && e.error_len().is_none()
    {
        bytes.truncate(i);
    }
}

/// Ends the command's whole group, so that what it left behind ends too and the pipe closes, and
/// those `under` it, also one that left the group.
fn end(child: &mut std::process::Child, under: &[i32]) {
    // SAFETY: a signal to the group of a child that is ours.
    unsafe { libc::killpg(child.id() as i32, libc::SIGKILL) };
    for pid in under {
        // SAFETY: a signal to what our child started, seen a moment ago; one that is gone only
        // says so.
        unsafe { libc::kill(*pid, libc::SIGKILL) };
    }
    let _ = child.wait();
}

/// What the child itself started and is not over, up to 64.
fn children(child: &std::process::Child) -> Vec<i32> {
    let mut pids = [0i32; 64];
    let size = std::mem::size_of_val(&pids) as i32;
    // SAFETY: the buffer is `size` bytes long, and the call writes no more than that.
    let count =
        unsafe { libc::proc_listchildpids(child.id() as i32, pids.as_mut_ptr().cast(), size) };
    let count = usize::try_from(count).unwrap_or(0).min(pids.len());
    pids[..count].iter().copied().filter(|p| *p > 1).collect()
}

/// The first line of `out` that says something, cut to 200 characters.
pub fn first_line(out: &str) -> Option<String> {
    let line = out.lines().map(str::trim).find(|l| !l.is_empty())?;
    Some(crate::log::redacted_head(line, 200))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_is_killed_at_its_bound_and_one_that_ends_before_it_passes() {
        let pid = std::env::temp_dir().join(format!("appd-precheck-{}", std::process::id()));
        let sh = |script: String| {
            let mut command = Command::new("/bin/sh");
            command.args(["-c", &script]);
            command
        };
        let off = AtomicBool::new(false);
        let script = format!("echo $$ > {}; sleep 600", pid.display());
        let Checked::Stopped { how, .. } =
            run(sh(script), &off, Duration::from_secs(1), MAX_OUTPUT).unwrap()
        else {
            panic!("a command that does not end passed");
        };
        assert_eq!(how, "did not end in 1 s");
        let written = std::fs::read_to_string(&pid).unwrap();
        std::fs::remove_file(&pid).unwrap();
        // SAFETY: signal 0 sends nothing: it asks whether the process is there.
        let gone = unsafe { libc::kill(written.trim().parse().unwrap(), 0) } != 0;
        assert!(gone, "the command still runs");

        let passed = run(sh("echo ok".into()), &off, WAIT, MAX_OUTPUT).unwrap();
        assert!(matches!(passed, Checked::Passed(out) if out == "ok\n"));
    }

    #[test]
    fn what_a_command_printed_is_kept_when_it_leaves_a_program_running() {
        let mut command = Command::new("/usr/bin/perl");
        command.args(["-MPOSIX", "-e"]).arg(
            "$| = 1; print qq(ok\\n); pipe R, W; \
             if (fork) { close W; <R>; exit 0 } \
             POSIX::setsid(); close R; close W; sleep 5",
        );
        let checked = run(command, &AtomicBool::new(false), WAIT, MAX_OUTPUT).unwrap();
        assert!(matches!(checked, Checked::Passed(out) if out == "ok\n"));
    }

    #[test]
    fn a_stop_also_ends_a_child_that_left_the_group_of_the_command() {
        let file = std::env::temp_dir().join(format!("appd-precheck-left-{}", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let mut command = Command::new("/usr/bin/perl");
        command
            .args(["-MPOSIX", "-e"])
            .arg("if (my $p = fork) { waitpid $p, 0 } else { POSIX::setsid(); open F, '>', $ARGV[0]; print F \"$$\\n\"; close F; sleep 600 }")
            .arg(&file);
        let stop = AtomicBool::new(false);
        let pid: i32 = thread::scope(|threads| {
            let run = threads.spawn(|| run(command, &stop, WAIT, MAX_OUTPUT));
            let pid = loop {
                let written = std::fs::read_to_string(&file).unwrap_or_default();
                if let Some(pid) = written.strip_suffix('\n') {
                    break pid.parse().unwrap();
                }
                assert!(!run.is_finished(), "the command ended too early");
                thread::sleep(Duration::from_millis(5));
            };
            stop.store(true, Ordering::Relaxed);
            assert!(matches!(
                run.join().unwrap().unwrap(),
                Checked::Stopped { exited: false, .. }
            ));
            pid
        });
        std::fs::remove_file(&file).unwrap();
        // SAFETY: signal 0 sends nothing: it asks whether the process is there.
        let there = || unsafe { libc::kill(pid, 0) } == 0;
        let asked = Instant::now();
        while there() && asked.elapsed() < Duration::from_secs(10) {
            thread::sleep(Duration::from_millis(5));
        }
        let outlived = there();
        if outlived {
            // SAFETY: it is the process this test had started.
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
        assert!(!outlived, "the child still runs");
    }
}
