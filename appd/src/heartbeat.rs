//! Whether the core thread still answers: `Core::run` marks each message it takes, and a
//! thread of its own reads the mark every second and says so when one handler runs too long.

use std::borrow::Cow;
use std::sync::Mutex;
use std::sync::atomic::{
    AtomicBool, AtomicU64,
    Ordering::{Acquire, Relaxed, Release},
};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::sys::{log, now_ms};

/// How long the core may go without a mark before the watcher says so.
pub const STALL: Duration = Duration::from_secs(5);
/// How often the watcher reads the mark.
const EVERY: Duration = Duration::from_secs(1);
/// Longest name of a message kept: a command's name comes from a client.
const MAX_NAME: usize = 48;

/// `BATE_STALL_MS` (default 5000): the age of the mark that counts as a stall.
pub fn stall_limit() -> Duration {
    (std::env::var("BATE_STALL_MS").ok())
        .and_then(|v| v.parse().ok())
        .filter(|ms| *ms > 0)
        .map_or(STALL, Duration::from_millis)
}

pub struct Heartbeat {
    start: Instant,
    /// The core is handling something; while it waits for a message it is not.
    busy: AtomicBool,
    /// The last mark, as milliseconds after `start`, with the name it was made for: one lock,
    /// so that a reader never pairs a name with another message's time.
    mark: Mutex<(u64, Cow<'static, str>)>,
    last: AtomicU64,
    longest: AtomicU64,
    /// When the last stall began, in milliseconds since 1970; 0 when none.
    last_at: AtomicU64,
    last_in: Mutex<String>,
}

impl Heartbeat {
    pub fn new() -> Heartbeat {
        Heartbeat {
            start: Instant::now(),
            busy: AtomicBool::new(false),
            mark: Mutex::new((0, Cow::Borrowed("start"))),
            last: AtomicU64::new(0),
            longest: AtomicU64::new(0),
            last_at: AtomicU64::new(0),
            last_in: Mutex::new(String::new()),
        }
    }

    fn elapsed_ms(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }

    /// The core starts on `name`, a message or a step of its loop.
    pub fn beat(&self, name: Cow<'static, str>) {
        let mut name = name;
        if name.len() > MAX_NAME {
            name = Cow::Owned(name.chars().take(MAX_NAME).collect());
        }
        *self.mark.lock().unwrap_or_else(|e| e.into_inner()) = (self.elapsed_ms(), name);
        // After the mark: a reader that sees `busy` sees this mark or a later one.
        self.busy.store(true, Release);
    }

    /// The core waits for its next message.
    pub fn idle(&self) {
        self.busy.store(false, Relaxed);
    }

    /// One reading by the watcher; logs once per stall, as `core: stalled for N s in <name>`.
    fn check(&self, limit: Duration, seen: &mut Option<u64>) {
        if !self.busy.load(Acquire) {
            return;
        }
        let (mark, name) = self.mark.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let age = self.elapsed_ms().saturating_sub(mark);
        if age < limit.as_millis() as u64 {
            return;
        }
        if *seen != Some(mark) {
            *seen = Some(mark);
            self.last_at.store(now_ms().saturating_sub(age), Relaxed);
            *self.last_in.lock().unwrap_or_else(|e| e.into_inner()) = name.to_string();
            log!("core: stalled for {} s in {name}", age / 1000);
        }
        self.last.store(age, Relaxed);
        self.longest.fetch_max(age, Relaxed);
    }

    /// The answer to `service_health`.
    pub fn health(&self) -> Value {
        let at = self.last_at.load(Relaxed);
        let mut out = json!({
            "uptimeMs": self.elapsed_ms(),
            "lastStallMs": self.last.load(Relaxed),
            "longestStallMs": self.longest.load(Relaxed),
        });
        if at != 0 {
            out["lastStallAt"] = json!(at);
            out["lastStallIn"] = json!(*self.last_in.lock().unwrap_or_else(|e| e.into_inner()));
        }
        out
    }
}

/// Starts the watcher on a thread of its own.
pub fn watch(beat: std::sync::Arc<Heartbeat>, limit: Duration, every: Duration) {
    let spawned = thread::Builder::new()
        .name("heartbeat".into())
        .spawn(move || {
            let mut seen = None;
            loop {
                thread::sleep(every);
                beat.check(limit, &mut seen);
            }
        });
    if let Err(e) = spawned {
        log!("the core's watcher is off: {e}");
    }
}

/// The watcher's usual pace.
pub fn watch_service(beat: std::sync::Arc<Heartbeat>) {
    watch(beat, stall_limit(), EVERY);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::mpsc;

    /// What the loop below handles, as `Core::run` does its `Msg`.
    enum Msg {
        Quick,
        /// A handler that runs until it is let go.
        Stall(mpsc::Receiver<()>),
    }

    fn name(msg: &Msg) -> Cow<'static, str> {
        match msg {
            Msg::Quick => "Quick".into(),
            Msg::Stall(_) => "Stall".into(),
        }
    }

    #[test]
    fn the_watcher_records_a_stall_and_the_message_that_held_the_core() {
        let beat = Arc::new(Heartbeat::new());
        watch(
            beat.clone(),
            Duration::from_millis(20),
            Duration::from_millis(5),
        );
        let (tx, rx) = mpsc::channel();
        let looped = beat.clone();
        let core = thread::spawn(move || {
            loop {
                looped.beat("housekeeping".into());
                looped.idle();
                let Ok(msg) = rx.recv() else { return };
                looped.beat(name(&msg));
                if let Msg::Stall(gate) = msg {
                    let _ = gate.recv();
                }
            }
        });
        // Waiting for a message is no stall, however long. (A core thread the scheduler
        // left between two marks may show as a stall of "housekeeping"; nothing else can.)
        thread::sleep(Duration::from_millis(60));
        let idle = beat.health();
        assert!(
            idle.get("lastStallIn").is_none_or(|n| n == "housekeeping"),
            "{idle}"
        );
        tx.send(Msg::Quick).unwrap();
        let (release, gate) = mpsc::channel();
        tx.send(Msg::Stall(gate)).unwrap();
        // A false stall from the scheduler may come first; wait for the one the gate holds.
        let give_up = Instant::now() + Duration::from_secs(30);
        let held = loop {
            let health = beat.health();
            if health["lastStallIn"] == "Stall" && health["lastStallMs"].as_u64() >= Some(20) {
                break health;
            }
            assert!(
                Instant::now() < give_up,
                "the watcher did not record the stall in `Stall`: {health}"
            );
            thread::sleep(Duration::from_millis(5));
        };
        assert!(held["lastStallAt"].as_u64().unwrap() > 0);
        release.send(()).unwrap();
        drop(tx);
        core.join().unwrap();
        let after = beat.health();
        assert!(after["longestStallMs"].as_u64() >= after["lastStallMs"].as_u64());
    }

    #[test]
    fn a_fresh_heartbeat_has_no_stall() {
        let health = Heartbeat::new().health();
        assert_eq!(health["lastStallMs"], 0);
        assert_eq!(health["longestStallMs"], 0);
        assert!(health.get("lastStallAt").is_none() && health.get("lastStallIn").is_none());
    }
}
