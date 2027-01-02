//! What the window asks of the Mac besides drawing: a voice that reads a reply aloud
//! (`speech.ts`). It is a trait, so that a test puts its own in place of the Mac's and no voice
//! speaks. The panels that pick files and the links that open are weft's (`Act::open_panel`,
//! `Act::open_url`).

use crate::voice::{kill_process_group, sanitize_tts_text};
use std::io::Write;
#[cfg(unix)]
use std::os::unix::process::CommandExt;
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

/// Neutralizes macOS Speech Synthesis Manager embedded commands (`[[...]]`), strips control
/// characters, neutralizes leading flag-like prefixes, and bounds length.
fn safe_for_say(text: &str) -> String {
    sanitize_tts_text(text)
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
        let mut cmd = Command::new(program);
        cmd.args(args)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(unix)]
        cmd.process_group(0);
        let mut child = cmd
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
            kill_process_group(prior.id());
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
            kill_process_group(child.id());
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
