//! What the window asks of the Mac besides drawing: a voice that reads a reply aloud
//! (`speech.ts`). It is a trait, so that a test puts its own in place of the Mac's and no voice
//! speaks. The panels that pick files and the links that open are weft's (`Act::open_panel`,
//! `Act::open_url`).

use std::io::Write;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// A voice that speaks.
pub trait Voice {
    /// Speaks `text`, after stopping what is being spoken; `done` runs, on any thread, when it
    /// ends or is stopped.
    fn speak(&self, text: &str, done: Box<dyn FnOnce() + Send>) -> Result<(), String>;
    fn stop(&self);
}

/// Neutralizes macOS Speech Synthesis Manager embedded commands (`[[...]]`) by separating
/// consecutive `[` characters with a space, while leaving normal text and single `[brackets]`
/// unchanged.
fn safe_for_say(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut prev_open = false;
    for ch in text.chars() {
        if ch == '[' && prev_open {
            out.push(' ');
        }
        out.push(ch);
        prev_open = ch == '[';
    }
    out
}

/// The system's own voice, through `say`: it speaks on the Mac with no network.
#[derive(Default)]
pub struct SystemVoice {
    speaking: Arc<Mutex<Option<(u64, Child)>>>,
    next_id: AtomicU64,
}

impl SystemVoice {
    fn speak_with(
        &self,
        program: &str,
        args: &[&str],
        text: &str,
        done: Box<dyn FnOnce() + Send>,
    ) -> Result<(), String> {
        self.stop();
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("No voice is available: {e}"))?;
        let mut stdin = child.stdin.take();
        let generation = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        let speaking = Arc::clone(&self.speaking);
        let replaced = speaking
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .replace((generation, child));
        if let Some((_, mut prior)) = replaced {
            let _ = prior.kill();
            let _ = prior.wait();
        }
        let words = safe_for_say(text);
        std::thread::spawn(move || {
            // The words go in on a thread of their own: a long reply must not stop the window.
            if let Some(stdin) = stdin.as_mut() {
                let _ = stdin.write_all(words.as_bytes());
            }
            drop(stdin);
            // Waited for without holding the lock, so that `stop` can kill it meanwhile.
            loop {
                let mut now = speaking.lock().unwrap_or_else(|e| e.into_inner());
                let finished = match now.as_mut() {
                    Some((g, c)) if *g == generation => !matches!(c.try_wait(), Ok(None)),
                    _ => break,
                };
                if finished {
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
}

impl Voice for SystemVoice {
    fn speak(&self, text: &str, done: Box<dyn FnOnce() + Send>) -> Result<(), String> {
        self.speak_with("/usr/bin/say", &["-f", "-"], text, done)
    }

    fn stop(&self) {
        let child = self
            .speaking
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some((_, mut child)) = child {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for SystemVoice {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Does not speak: for a window nobody sits at (a picture, a script), which must not make a sound
/// when something is pressed.
pub struct Quiet;

impl Voice for Quiet {
    fn speak(&self, _: &str, done: Box<dyn FnOnce() + Send>) -> Result<(), String> {
        done();
        Ok(())
    }

    fn stop(&self) {}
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

    #[test]
    fn safe_for_say_neutralizes_embedded_commands_and_preserves_normal_text() {
        assert_eq!(safe_for_say("Hello, world!"), "Hello, world!");
        assert_eq!(safe_for_say("See [note] here"), "See [note] here");
        let commands = safe_for_say("[[volm 1.0]] loud [[slnc 60000]] [[rate 500]]");
        assert!(!commands.contains("[["));
        assert_eq!(commands, "[ [volm 1.0]] loud [ [slnc 60000]] [ [rate 500]]");
        let nested = safe_for_say("[[[slnc 1000]]]");
        assert!(!nested.contains("[["));
        assert_eq!(nested, "[ [ [slnc 1000]]]");
    }

    #[test]
    fn speak_with_isolates_generations_and_stop_ends_current_child() {
        use std::sync::mpsc;
        use std::time::Duration;

        let voice = SystemVoice::default();
        let (tx1, rx1) = mpsc::channel();
        voice
            .speak_with(
                "/bin/sleep",
                &["30"],
                "first",
                Box::new(move || {
                    let _ = tx1.send(());
                }),
            )
            .unwrap();

        let (tx2, rx2) = mpsc::channel();
        voice
            .speak_with(
                "/bin/sleep",
                &["30"],
                "second",
                Box::new(move || {
                    let _ = tx2.send(());
                }),
            )
            .unwrap();

        rx1.recv_timeout(Duration::from_secs(5))
            .expect("first watcher should exit after being superseded");
        assert!(
            rx2.recv_timeout(Duration::from_millis(250)).is_err(),
            "superseded watcher must not touch the newer child"
        );
        assert!(
            voice
                .speaking
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_some()
        );

        voice.stop();
        assert!(
            voice
                .speaking
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_none()
        );
        rx2.recv_timeout(Duration::from_secs(5))
            .expect("second watcher should exit after stop");
    }

    #[test]
    fn speak_with_finishes_on_eof_and_drop_stops_running_child() {
        use std::sync::mpsc;
        use std::time::Duration;

        let voice = SystemVoice::default();
        let (tx_cat, rx_cat) = mpsc::channel();
        voice
            .speak_with(
                "/bin/cat",
                &[],
                "[[volm 1.0]] hello",
                Box::new(move || {
                    let _ = tx_cat.send(());
                }),
            )
            .unwrap();
        rx_cat
            .recv_timeout(Duration::from_secs(5))
            .expect("cat should finish after stdin closes");
        assert!(
            voice
                .speaking
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_none()
        );

        let (tx_drop, rx_drop) = mpsc::channel();
        voice
            .speak_with(
                "/bin/sleep",
                &["30"],
                "drop me",
                Box::new(move || {
                    let _ = tx_drop.send(());
                }),
            )
            .unwrap();
        drop(voice);
        rx_drop
            .recv_timeout(Duration::from_secs(5))
            .expect("dropping SystemVoice should stop its running child");
    }
}
