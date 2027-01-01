//! Looking at the pages of a PDF that are pictures, for a bot's engine (`Event::Recognise`): the
//! recognition of macOS does not work inside the limits of a bot. Nothing of the file is looked
//! into here. The engine program opens it in the bot's limits (`agentcore __open`), and its bytes
//! go to the engine program outside of them (`agentcore __scan`), which gives up its rights before
//! it looks; see "Scanned pages" in `PROTOCOL.md`.

use crate::precheck::{self, Checked};
use crate::sys;
use std::io;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

/// The engine program's argument that makes it hand over the PDF named after it.
pub const OPEN: &str = "__open";
const LOOK: &str = "__scan";
/// Longer than the engine program itself looks, so that it says why it stopped.
const WAIT: Duration = Duration::from_secs(440);
/// The most it prints: a little more than the engine program gives.
const MOST: usize = (1 << 20) + 4096;
/// The PDFs looked at side by side, of all bots: each takes up to 512 MiB and much of the Mac.
const AT_ONCE: usize = 2;

/// A bot's one look at a PDF. It ends when this is dropped: the turn was stopped, the engine is
/// gone, or the bot asked for another one, which it does only once it gave this one up.
pub struct Job(Arc<AtomicBool>);

impl Job {
    /// The job, and what says to the one who does it that it is over.
    pub fn new() -> (Self, Arc<AtomicBool>) {
        let over = Arc::new(AtomicBool::new(false));
        (Self(over.clone()), over)
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// One of the [`AT_ONCE`] places.
struct Place;

static TAKEN: Mutex<usize> = Mutex::new(0);

fn taken() -> std::sync::MutexGuard<'static, usize> {
    TAKEN.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Place {
    fn wait(over: &AtomicBool) -> Result<Self, String> {
        let until = Instant::now() + WAIT;
        loop {
            if over.load(Ordering::Relaxed) {
                return Err("the turn was stopped".to_owned());
            }
            {
                let mut taken = taken();
                if *taken < AT_ONCE {
                    *taken += 1;
                    return Ok(Self);
                }
            }
            if Instant::now() >= until {
                return Err("other bots are reading scans; try again later".to_owned());
            }
            thread::sleep(Duration::from_millis(100));
        }
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        *taken() -= 1;
    }
}

/// What is on the pages without text of the PDF that `open` prints, as the engine program says it.
pub fn look(mut open: Command, engine: &Path, over: &AtomicBool) -> Result<String, String> {
    let _place = Place::wait(over)?;
    let failed = |e: io::Error| format!("they could not be looked at: {e}");
    let (mut opener, input) = {
        let _spawning = sys::SPAWN.lock().unwrap_or_else(PoisonError::into_inner);
        let (input, feed) = io::pipe().map_err(failed)?;
        open.stdin(Stdio::null()).stdout(feed).stderr(Stdio::null());
        (open.spawn().map_err(failed)?, input)
    };
    // Closes this side of the pipe, so that the reader sees the end of the file.
    drop(open);
    let mut look = Command::new(engine);
    look.arg(LOOK).env_clear().current_dir("/");
    let found = precheck::run_on(look, Stdio::from(input), over, WAIT, MOST);
    // It is gone already, unless the other one did not take the whole file.
    let _ = opener.kill();
    let _ = opener.wait();
    match found.map_err(failed)? {
        Checked::Passed(found) => Ok(found),
        Checked::Stopped {
            output,
            exited: true,
            ..
        } if !output.is_empty() => Err(output),
        Checked::Stopped { how, .. } => Err(format!("they could not be looked at: {how}")),
    }
}
