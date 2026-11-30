//! What the window asks of the Mac besides drawing: a voice that reads a reply aloud
//! (`speech.ts`) and the system's panel that picks files to attach. Each is a trait, so that a
//! test puts its own in place of the Mac's and no panel opens and no voice speaks.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};

/// A voice that speaks.
pub trait Voice {
    /// Speaks `text`, after stopping what is being spoken; `done` runs, on any thread, when it
    /// ends or is stopped.
    fn speak(&self, text: &str, done: Box<dyn FnOnce() + Send>) -> Result<(), String>;
    fn stop(&self);
}

/// The system's own voice, through `say`: it speaks on the Mac with no network.
#[derive(Default)]
pub struct SystemVoice {
    speaking: Arc<Mutex<Option<Child>>>,
}

impl Voice for SystemVoice {
    fn speak(&self, text: &str, done: Box<dyn FnOnce() + Send>) -> Result<(), String> {
        self.stop();
        let mut child = Command::new("/usr/bin/say")
            .args(["-f", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("No voice is available: {e}"))?;
        let mut stdin = child.stdin.take();
        let speaking = Arc::clone(&self.speaking);
        *speaking.lock().unwrap_or_else(|e| e.into_inner()) = Some(child);
        let words = text.to_owned();
        std::thread::spawn(move || {
            // The words go in on a thread of their own: a long reply must not stop the window.
            if let Some(stdin) = stdin.as_mut() {
                let _ = stdin.write_all(words.as_bytes());
            }
            drop(stdin);
            // Waited for without holding the lock, so that `stop` can kill it meanwhile.
            loop {
                let mut now = speaking.lock().unwrap_or_else(|e| e.into_inner());
                let over = match now.as_mut() {
                    Some(c) => c.try_wait().map(|s| s.is_some()).unwrap_or(true),
                    None => true,
                };
                if over {
                    now.take();
                    break;
                }
                drop(now);
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            done();
        });
        Ok(())
    }

    fn stop(&self) {
        if let Some(mut child) = self
            .speaking
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Picks files.
pub trait Picker {
    /// Opens the panel; `done` runs, on any thread, with the files chosen (none when the person
    /// cancelled).
    fn pick(&self, done: Box<dyn FnOnce(Vec<PathBuf>) + Send>);
}

/// The system's open panel, through `osascript`'s `choose file`: weft has no open panel yet.
pub struct OpenPanel;

impl Picker for OpenPanel {
    fn pick(&self, done: Box<dyn FnOnce(Vec<PathBuf>) + Send>) {
        std::thread::spawn(move || {
            let script = [
                "tell application \"System Events\" to activate",
                "set chosen to choose file with prompt \"Attach files\" with multiple selections allowed",
                "set out to \"\"",
                "repeat with f in chosen",
                "set out to out & POSIX path of f & linefeed",
                "end repeat",
                "out",
            ];
            let mut command = Command::new("/usr/bin/osascript");
            for line in script {
                command.args(["-e", line]);
            }
            let chosen = command
                .stderr(Stdio::null())
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| {
                    String::from_utf8_lossy(&o.stdout)
                        .lines()
                        .filter(|l| !l.is_empty())
                        .map(PathBuf::from)
                        .collect()
                })
                .unwrap_or_default();
            done(chosen);
        });
    }
}

/// Neither speaks nor opens a panel: for a window nobody sits at (a picture, a script), which must
/// not make a sound or put a panel up when something is pressed.
pub struct Quiet;

impl Voice for Quiet {
    fn speak(&self, _: &str, done: Box<dyn FnOnce() + Send>) -> Result<(), String> {
        done();
        Ok(())
    }

    fn stop(&self) {}
}

impl Picker for Quiet {
    fn pick(&self, done: Box<dyn FnOnce(Vec<PathBuf>) + Send>) {
        done(Vec::new());
    }
}

/// What a reply says when it is read aloud: its words, as the page reads them (`readable`): no
/// Markdown marks, no link addresses and no code blocks.
pub fn readable(markdown: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut code: Option<&str> = None;
    for line in markdown.lines() {
        let line = line.trim_end();
        let fence = line.trim_start();
        if let Some(mark) = code {
            if fence.starts_with(mark) {
                code = None;
            }
            continue;
        }
        if let Some(mark) = ["```", "~~~"].into_iter().find(|m| fence.starts_with(m)) {
            code = Some(mark);
            continue;
        }
        let bare = fence.trim_matches(|c| matches!(c, '-' | '*' | '_' | ' ' | '|' | ':'));
        if bare.is_empty() {
            // A rule, a table's rule or a blank line.
            continue;
        }
        let mut words = fence;
        while let Some(rest) = words.strip_prefix('>') {
            words = rest.trim_start();
        }
        words = words.trim_start_matches('#').trim_start();
        let numbered = words.trim_start_matches(|c: char| c.is_ascii_digit());
        words = if let Some(rest) = numbered
            .strip_prefix(". ")
            .or_else(|| numbered.strip_prefix(") "))
            .filter(|_| numbered.len() < words.len())
        {
            rest
        } else {
            words
        };
        for bullet in ["- ", "* ", "+ "] {
            if let Some(rest) = words.strip_prefix(bullet) {
                words = rest;
                break;
            }
        }
        let cells: Vec<&str> = if words.contains('|') {
            words
                .trim_matches('|')
                .split('|')
                .map(str::trim)
                .filter(|c| !c.is_empty())
                .collect()
        } else {
            vec![words]
        };
        out.push(unmarked(&cells.join(", ")));
    }
    out.retain(|l| !l.is_empty());
    out.join("\n").trim().to_owned()
}

/// A line of Markdown without its marks: emphasis and code marks go, a link is its words, an
/// image its description.
fn unmarked(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '!' if chars.get(i + 1) == Some(&'[') => i += 1,
            '[' => {
                // `[words](address)`: the words stay, the address goes.
                let close = chars[i..].iter().position(|c| *c == ']').map(|p| p + i);
                match close {
                    Some(c) if chars.get(c + 1) == Some(&'(') => {
                        if let Some(end) = chars[c..].iter().position(|ch| *ch == ')') {
                            out.extend(&chars[i + 1..c]);
                            i = c + end + 1;
                            continue;
                        }
                        i += 1;
                    }
                    _ => {
                        out.push('[');
                        i += 1;
                    }
                }
            }
            '*' | '`' | '~' => i += 1,
            '_' if chars.get(i + 1) == Some(&'_') => i += 2,
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    out.trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_read_aloud_has_no_marks_no_addresses_and_no_code() {
        let reply = "## Changes\n\n- Moved **pears** and `apples` to [the notes](https://x.test/n)\n\n---\n\n```rust\nfn ripe() {}\n```\n\n| Tree | Pick |\n| --- | --- |\n| Pear | September |\n\n> Nothing was deleted.\n\n1. First\n2. Second";
        assert_eq!(
            readable(reply),
            "Changes\nMoved pears and apples to the notes\nTree, Pick\nPear, September\nNothing was deleted.\nFirst\nSecond"
        );
    }

    #[test]
    fn a_reply_of_only_code_says_nothing() {
        assert_eq!(readable("```\nls\n```"), "");
    }
}
