//! A routine's precheck: a command that runs before the bot, with no model, in the limits of the
//! bot's own commands (`limit::command`). Its time and its output are bounded. A hand-off's
//! acceptance command runs the same way, after the worker's turn.

use crate::sys;
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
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
    mut command: Command,
    cancel: &AtomicBool,
    wait: Duration,
    most: usize,
) -> io::Result<Checked> {
    let (reader, writer) = io::pipe()?;
    command
        .stdin(Stdio::null())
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
    thread::spawn(move || {
        let _ = done.send(read_bounded(reader, most));
    });
    let started = Instant::now();
    let status = loop {
        match child.try_wait()? {
            Some(status) => break Some(status),
            None if cancel.load(Ordering::Relaxed) => {
                killpg(&child);
                let _ = child.wait();
                return Ok(Checked::Stopped {
                    how: "cancelled".into(),
                    output: String::new(),
                    exited: false,
                });
            }
            None if started.elapsed() >= wait => break None,
            None => thread::sleep(Duration::from_millis(20)),
        }
    };
    killpg(&child);
    let _ = child.wait();
    let (mut out, cut) = finished
        .recv_timeout(Duration::from_secs(1))
        .unwrap_or_default();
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

/// Reads `reader` to EOF, retrying `EINTR`, keeping at most `limit` bytes.
fn read_bounded(mut reader: impl Read, limit: usize) -> (Vec<u8>, bool) {
    let (mut kept, mut cut, mut chunk) = (Vec::new(), false, [0u8; 1024]);
    loop {
        match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                let room = limit - kept.len();
                let take = n.min(room);
                kept.extend_from_slice(&chunk[..take]);
                if n > room {
                    cut = true;
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    (kept, cut)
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

/// Ends the command's whole group, so what it left behind ends too and the pipe closes.
fn killpg(child: &std::process::Child) {
    // SAFETY: a signal to the group of a child that is ours.
    unsafe { libc::killpg(child.id() as i32, libc::SIGKILL) };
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
    fn reader_retries_eintr_and_truncation_trims_incomplete_utf8() {
        struct Interrupting<'a> {
            chunks: &'a [&'a [u8]],
            index: usize,
            interrupt_next: bool,
        }
        impl Read for Interrupting<'_> {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                if self.interrupt_next {
                    self.interrupt_next = false;
                    return Err(io::Error::from(io::ErrorKind::Interrupted));
                }
                let Some(chunk) = self.chunks.get(self.index) else {
                    return Ok(0);
                };
                self.index += 1;
                self.interrupt_next = true;
                let n = chunk.len().min(buf.len());
                buf[..n].copy_from_slice(&chunk[..n]);
                Ok(n)
            }
        }

        let reader = Interrupting {
            chunks: &[b"hello ", b"world"],
            index: 0,
            interrupt_next: true,
        };
        let (bytes, cut) = read_bounded(reader, 64);
        assert_eq!(bytes, b"hello world");
        assert!(!cut);

        // Truncating in the middle of 2-, 3-, and 4-byte UTF-8 characters trims cleanly.
        for (text, limit, expected) in [
            ("aé", 2, "a"),
            ("aé", 3, "aé"),
            ("a€", 2, "a"),
            ("a€", 3, "a"),
            ("a€", 4, "a€"),
            ("a🦀", 2, "a"),
            ("a🦀", 3, "a"),
            ("a🦀", 4, "a"),
            ("a🦀", 5, "a🦀"),
        ] {
            let (mut kept, was_cut) = read_bounded(text.as_bytes(), limit);
            assert_eq!(was_cut, text.len() > limit);
            if was_cut {
                trim_incomplete_utf8(&mut kept);
            }
            let decoded = String::from_utf8_lossy(&kept);
            assert_eq!(decoded, expected, "text={text:?} limit={limit}");
            assert!(!decoded.contains('\u{FFFD}'));
        }

        // End-to-end: > MAX_OUTPUT bytes of 3-byte UTF-8 via `run` produces no U+FFFD.
        let mut cmd = Command::new("/bin/sh");
        cmd.args([
            "-c",
            "s='€€€€€€€€€€'; s=\"$s$s$s$s$s$s$s$s$s$s\"; i=0; while [ $i -lt 20 ]; do printf '%s' \"$s\"; i=$((i+1)); done",
        ]);
        let Checked::Passed(out) = run(cmd, &AtomicBool::new(false), WAIT, MAX_OUTPUT).unwrap()
        else {
            panic!("expected Passed");
        };
        assert_eq!(out.len(), 4095);
        assert!(!out.contains('\u{FFFD}'));
        assert!(out.ends_with('€'));
    }
}
