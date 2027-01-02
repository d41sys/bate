//! What is said in a recording, for the `read_recording` tool of the bridge: an installed agent's
//! own file tools cannot read sound. The engine program listens (`agentcore __listen`), in the
//! limits of the bot's own commands; see "Recordings" in `PROTOCOL.md`.

use crate::precheck::{self, Checked};
use proto::words::{Word, replaced_in_recording};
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
/// as one part holds, with the person's own `right` words in them. What was heard in the last
/// recording is kept as it was heard: it is read in parts, and listening takes a while.
pub fn part(
    listen: Command,
    bot: &str,
    path: &str,
    offset: usize,
    right: &[Word],
    cancel: &AtomicBool,
) -> Result<String, String> {
    let from = |words: &str| {
        from(words, offset).map(|part| replaced_in_recording(right, &part).into_owned())
    };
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
        return from(words);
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
    let said = from(&words);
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
    use std::fs;

    #[test]
    fn a_word_taken_off_the_list_is_heard_as_before_and_the_recording_is_not_touched() {
        let dir = std::env::temp_dir().join(format!("bate-listen-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("meeting.aac"), "sound of tao").unwrap();
        let read = |heard: &str, words: &[Word]| {
            let mut listen = Command::new("/bin/echo");
            listen.arg(heard).current_dir(&dir);
            part(
                listen,
                "b",
                "meeting.aac",
                1,
                words,
                &AtomicBool::new(false),
            )
            .unwrap()
        };
        let words = [proto::words::checked("Thảo", "tao", &[], None).unwrap()];
        let first = read("[Text of tao]\n[0:04] Tao said so", &words);
        assert_eq!(first, "[Text of tao]\n[0:04] Thảo said so");
        // Nothing listens again: what was heard the first time is what was kept.
        assert_eq!(read("", &[]), "[Text of tao]\n[0:04] Tao said so");
        assert_eq!(fs::read(dir.join("meeting.aac")).unwrap(), b"sound of tao");
        fs::remove_dir_all(&dir).unwrap();
    }
}
