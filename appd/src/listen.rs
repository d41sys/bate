//! What is said in a recording, for the `read_recording` tool of the bridge: an installed agent's
//! own file tools cannot read sound. The engine program listens (`agentcore __listen`), in the
//! limits of the bot's own commands; see "Recordings" in `PROTOCOL.md`.

use crate::precheck::{self, Checked};
use std::os::unix::fs::MetadataExt;
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

/// The engine program's argument that makes it listen to the recording named after it.
pub const ARG: &str = "__listen";
/// Longer than the engine program itself listens, so that it says why it stopped.
const WAIT: Duration = Duration::from_secs(1260);
/// The most text of one recording: the engine program gives no more either.
const MOST: usize = 4 << 20;
/// The most characters of one part, below what an agent takes from a tool without cutting it.
const PART: usize = 24_000;

/// Whose recording, and which file as it was then: its path, place, size and time of change.
type Heard = (String, String, (u64, u64, u64, i64, i64));

/// The lines from `offset` (from 1) of what is said in `path`, which `listen` listens to, as many
/// as one part holds. The words of the last recording are kept: they are read in parts, and
/// listening takes a while.
pub fn part(
    listen: Command,
    bot: &str,
    path: &str,
    offset: usize,
    cancel: &AtomicBool,
) -> Result<String, String> {
    static LAST: Mutex<Option<(Heard, String)>> = Mutex::new(None);
    let last = || LAST.lock().unwrap_or_else(PoisonError::into_inner);
    // A file that cannot be asked about is left to the engine program, which says why.
    let heard: Option<Heard> = listen
        .get_current_dir()
        .and_then(|dir| dir.join(path).metadata().ok())
        .map(|m| (m.dev(), m.ino(), m.len(), m.mtime(), m.mtime_nsec()))
        .map(|file| (bot.to_owned(), path.to_owned(), file));
    if let Some((of, words)) = last().as_ref()
        && Some(of) == heard.as_ref()
    {
        return from(words, offset);
    }
    let words = match precheck::run(listen, cancel, WAIT, MOST) {
        Ok(Checked::Passed(words)) => words,
        Ok(Checked::Stopped {
            output,
            exited: true,
            ..
        }) if !output.is_empty() => return Err(output),
        Ok(Checked::Stopped { how, .. }) => {
            return Err(format!("the recording was not listened to: {how}"));
        }
        Err(e) => return Err(format!("the recording could not be listened to: {e}")),
    };
    let said = from(&words, offset);
    if let Some(heard) = heard {
        *last() = Some((heard, words));
    }
    said
}

/// The first line of `words`, which says what they are, and those after it from `offset` on.
fn from(words: &str, offset: usize) -> Result<String, String> {
    let (head, body) = words.split_once('\n').unwrap_or((words, ""));
    let count = body.lines().count();
    let offset = offset.max(1);
    if offset > count && offset > 1 {
        return Err(format!(
            "offset {offset} is past the end: the recording has {count} lines"
        ));
    }
    let mut out = head.to_owned();
    for (n, line) in (1..).zip(body.lines()).skip(offset - 1) {
        if n > offset && out.len() + line.len() > PART {
            let left = count - n + 1;
            out.push_str(&format!("\n[{left} more lines; read on with offset {n}]"));
            break;
        }
        out.push('\n');
        out.push_str(line);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(script: &str, dir: &std::path::Path) -> Command {
        let mut sh = Command::new("/bin/sh");
        sh.arg("-c").arg(script).current_dir(dir);
        sh
    }

    #[test]
    fn a_long_recording_is_read_in_parts_and_listened_to_once() {
        let words: String = (1..=1000)
            .map(|n| format!("[0:01] line {n} of what was said in the meeting\n"))
            .collect();
        let words = format!("[Text of a recording]\n{words}");
        let mut offset = 1;
        let mut all = String::new();
        loop {
            let part = from(&words, offset).unwrap();
            assert!(part.len() < PART + 100);
            let (head, body) = part.split_once('\n').unwrap();
            assert_eq!(head, "[Text of a recording]");
            let Some((lines, rest)) = body.split_once("\n[").and_then(|_| body.rsplit_once('\n'))
            else {
                panic!("{part}")
            };
            all.push_str(lines);
            all.push('\n');
            match rest
                .strip_suffix(']')
                .and_then(|r| r.rsplit_once("offset "))
            {
                Some((_, next)) => offset = next.parse().unwrap(),
                None => {
                    all.push_str(rest);
                    all.push('\n');
                    break;
                }
            }
        }
        assert_eq!(format!("[Text of a recording]\n{all}"), words);
        assert!(from(&words, 1001).unwrap_err().contains("1000 lines"));

        let dir = std::env::temp_dir().join(format!("bate-listen-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.m4a"), "sound").unwrap();
        let listen = "echo x >> times; printf 'head\\n[0:00] hello\\n'";
        let go = AtomicBool::new(false);
        for _ in 0..2 {
            let got = part(said(listen, &dir), "b1", "a.m4a", 1, &go);
            assert_eq!(got.as_deref(), Ok("head\n[0:00] hello"));
        }
        assert_eq!(std::fs::read_to_string(dir.join("times")).unwrap(), "x\n");
        // Another bot is not given what this one heard, and a refusal is said in its own words.
        let refused = said("printf 'no speech was heard'; exit 3", &dir);
        let got = part(refused, "b2", "a.m4a", 1, &go);
        assert_eq!(got.unwrap_err(), "no speech was heard");
        // A call that was given up listens to nothing more.
        go.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(part(said("sleep 30", &dir), "b3", "a.m4a", 1, &go).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
