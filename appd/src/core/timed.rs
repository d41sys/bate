//! Messages the person sends later: each waits with copies of its files until its time, then goes
//! into the bot's queue, where it is as any other of theirs. See "Timed messages" in `PROTOCOL.md`.

use super::*;
use crate::store::Timed;
use jiff::civil::DateTime;

/// The most that wait for one bot.
const MOST: usize = 20;
const MOST_AHEAD_MS: u64 = 30 * 24 * 60 * 60_000;
/// One that could not go for longer than this after its time (the Mac slept, the bot was paused)
/// does not go unasked any more.
const MOST_LATE_MS: u64 = 12 * 60 * 60_000;

fn kept_files() -> PathBuf {
    paths::home().join("timed")
}

/// When the Mac's clock shows `wall`, in milliseconds.
fn instant(zone: &TimeZone, wall: DateTime) -> Option<u64> {
    u64::try_from(schedule::instant(zone, wall)?.as_millisecond()).ok()
}

/// The time a request names: `at`, which stays that time on the Mac's clock wherever the Mac is,
/// or the instant `atMs`.
fn when(f: &Value, now: u64) -> Result<(u64, Option<String>), Refusal> {
    let (due, wall) = match (f.get("at"), f.get("atMs")) {
        (Some(at), None) => {
            let wall: DateTime = (at.as_str().and_then(|at| at.parse().ok()))
                .ok_or_else(|| bad("`at` must be a date and time such as 2030-01-31T09:30"))?;
            let due = instant(&TimeZone::system(), wall).ok_or_else(|| bad("no such time"))?;
            (due, Some(wall.to_string()))
        }
        (None, Some(ms)) => {
            let ms = ms.as_u64();
            let due = ms.ok_or_else(|| bad("`atMs` must be a time in milliseconds"))?;
            (due, None)
        }
        _ => return Err(bad("give `at` or `atMs`, one of them")),
    };
    if due <= now {
        return Err(bad("That time has passed."));
    }
    if due > now + MOST_AHEAD_MS {
        return Err(bad("A message can wait for 30 days at most."));
    }
    Ok((due, wall))
}

impl Core {
    pub(super) fn send_later(&mut self, f: &Value) -> Result<Value, Refusal> {
        let bot = self.bot_of(f)?;
        str_field(f, "conversation")?;
        let conversation = self.conversation_of(f, &bot)?;
        let (nonce, text, mode) = (nonce_field(f)?, str_field(f, "text")?, turn_mode(f)?);
        if text.trim().is_empty() {
            return Err(bad("`text` must not be empty"));
        }
        let waiting = self.store.timed(Some(&bot)).map_err(internal)?;
        let same = (waiting.iter().find(|t| t.nonce == nonce)).map(|t| t.text == text);
        let queued = self.store.queue(&bot).map_err(internal)?;
        let same = same.or_else(|| Some(queued.iter().find(|q| q.nonce == nonce)?.text == text));
        let sent = self.store.ledger(&bot, nonce).map_err(internal)?;
        match same.or_else(|| Some(!sent?.conflicts_with(text))) {
            Some(true) => return Ok(json!({"duplicate": true})),
            Some(false) => {
                return Err((
                    "nonce_conflict",
                    format!("nonce `{nonce}` was already used with different prompt text"),
                ));
            }
            None => {}
        }
        let (due_ms, wall) = when(f, now_ms())?;
        if self.is_paused(&bot) {
            return Err(refuse_paused());
        }
        self.refuse_plan(&bot, mode)?;
        self.refuse_study_engine(&bot, &conversation)?;
        if (self.store.conversation(&conversation).map_err(internal)?).is_some_and(|c| c.ephemeral)
        {
            return Err((
                "off_the_record",
                "This chat is off the record and may be gone by then.".into(),
            ));
        }
        if waiting.len() >= MOST {
            return Err((
                "timed_full",
                format!("{MOST} messages already wait to be sent later by this bot."),
            ));
        }
        let hold = sys::random_hex(8);
        let folder = kept_files().join(&hold);
        let files = attach::keep(&bot, text, &folder);
        let added = files
            .map_err(|e| ("file_failed", format!("A file could not be kept: {e}")))
            .and_then(|files| {
                let timed = Timed {
                    id: 0,
                    bot: bot.clone(),
                    conversation: conversation.clone(),
                    nonce: nonce.to_owned(),
                    text: text.to_owned(),
                    mode,
                    due_ms,
                    wall,
                    asks: false,
                    hold,
                    files,
                };
                self.store.add_timed(&timed).map_err(internal)
            });
        let id = match added {
            Ok(id) => id,
            Err(e) => {
                let _ = std::fs::remove_dir_all(folder);
                return Err(e);
            }
        };
        self.clear_draft(&bot, &conversation);
        self.timed_changed(&bot, &conversation);
        Ok(json!({"timed": id}))
    }

    pub(super) fn list_timed(&self, f: &Value) -> Result<Value, Refusal> {
        let bot = self.bot_of(f)?;
        let conversation = f.get("conversation").and_then(Value::as_str);
        let timed: Vec<Value> = (self.store.timed(Some(&bot)).map_err(internal)?.into_iter())
            .filter(|t| conversation.is_none_or(|c| t.conversation == c))
            .map(|t| {
                json!({"id": t.id, "conversation": t.conversation, "dueMs": t.due_ms,
                    "nonce": t.nonce, "text": self.scrub_text(&bot, &t.text),
                    "mode": t.mode.as_str(), "asks": t.asks})
            })
            .collect();
        Ok(json!({"timed": timed}))
    }

    pub(super) fn move_timed(&mut self, f: &Value) -> Result<Value, Refusal> {
        let t = self.timed_of(f)?;
        let (due_ms, wall) = when(f, now_ms())?;
        self.store
            .move_timed(t.id, due_ms, wall.as_deref())
            .map_err(internal)?;
        self.timed_changed(&t.bot, &t.conversation);
        Ok(json!({}))
    }

    /// The person sends it now. As with a prompt, the queue goes on if it was held.
    pub(super) fn send_timed(&mut self, f: &Value) -> Result<Value, Refusal> {
        let t = self.timed_of(f)?;
        if self.is_paused(&t.bot) {
            return Err(refuse_paused());
        }
        self.queue_timed(&t)?;
        self.queue_paused.remove(&t.bot);
        self.drain_queue(&t.bot);
        Ok(json!({}))
    }

    /// It is not sent: its words go back to the message box, its files being where they say.
    pub(super) fn take_back_timed(&mut self, f: &Value) -> Result<Value, Refusal> {
        let t = self.timed_of(f)?;
        let text = put_back(&t)?;
        self.store.delete_timed(t.id).map_err(internal)?;
        let _ = std::fs::remove_dir_all(kept_files().join(&t.hold));
        self.timed_changed(&t.bot, &t.conversation);
        Ok(json!({"conversation": t.conversation, "text": text, "mode": t.mode.as_str()}))
    }

    /// The messages that were not sent in time and wait for the person, for Today.
    pub(super) fn unsent(&self) -> Result<Vec<Value>, Refusal> {
        let mut unsent = Vec::new();
        for t in self.store.timed(None).map_err(internal)? {
            if t.asks {
                unsent.push(
                    json!({"id": t.id, "bot": t.bot, "conversation": t.conversation,
                    "dueMs": t.due_ms, "text": self.scrub_text(&t.bot, &t.text)}),
                );
            }
        }
        Ok(unsent)
    }

    /// Queues every message whose time has come, in order. Returns how long the core may sleep.
    pub(super) fn run_due_timed(&mut self) -> Duration {
        let now = now_ms();
        if now >= self.timed_due {
            // One that cannot go yet, and the Mac's time zone, are looked at again soon.
            self.timed_due = match self.send_due_timed(now) {
                Ok(None) => u64::MAX,
                Ok(Some(next)) => next.min(now + TICK.as_millis() as u64),
                Err(e) => {
                    log!("timed messages not read: {e}");
                    now + TICK.as_millis() as u64
                }
            };
        }
        Duration::from_millis(self.timed_due.saturating_sub(now)).min(TICK)
    }

    /// The time of the next one that waits for its time, `u64::MAX` when each waits for something
    /// else, and `None` when none waits.
    fn send_due_timed(&mut self, now: u64) -> rusqlite::Result<Option<u64>> {
        let mut waiting = self.store.timed(None)?;
        if waiting.is_empty() {
            return Ok(None);
        }
        let zone = TimeZone::system();
        for t in &mut waiting {
            let wall = t.wall.as_ref().and_then(|wall| wall.parse().ok());
            if let Some(due) = wall.and_then(|wall| instant(&zone, wall))
                && due != t.due_ms
                && !t.asks
            {
                self.store.move_timed(t.id, due, t.wall.as_deref())?;
                t.due_ms = due;
                self.timed_changed(&t.bot, &t.conversation);
            }
        }
        waiting.sort_by_key(|t| (t.due_ms, t.id));
        let mut next = u64::MAX;
        for t in waiting {
            if t.due_ms > now {
                next = next.min(t.due_ms);
            } else if t.asks || self.deleting.contains(&t.bot) {
            } else if now - t.due_ms > MOST_LATE_MS {
                self.store.ask_timed(t.id)?;
                self.timed_changed(&t.bot, &t.conversation);
            } else if !self.is_paused(&t.bot) {
                match self.queue_timed(&t) {
                    Ok(()) => self.drain_queue(&t.bot),
                    Err((_, e)) => log!("bot {}: timed message {} not sent: {e}", t.bot, t.id),
                }
            }
        }
        Ok(Some(next))
    }

    /// Hands a message over to the bot's queue.
    fn queue_timed(&mut self, t: &Timed) -> Result<(), Refusal> {
        if self.store.queue(&t.bot).map_err(internal)?.len() >= QUEUE_MAX {
            return Err((
                "queue_full",
                format!("{QUEUE_MAX} prompts are already waiting"),
            ));
        }
        let text = put_back(t)?;
        self.store.queue_timed(t, &text).map_err(internal)?;
        let _ = std::fs::remove_dir_all(kept_files().join(&t.hold));
        self.timed_changed(&t.bot, &t.conversation);
        self.broadcast(
            &json!({"type": "queue_changed", "bot": t.bot, "conversation": t.conversation}),
        );
        Ok(())
    }

    fn timed_of(&self, f: &Value) -> Result<Timed, Refusal> {
        let bot = self.bot_of(f)?;
        let id = (f.get("timed").and_then(Value::as_i64))
            .ok_or_else(|| bad("`timed` must be a number"))?;
        let waiting = self.store.timed(Some(&bot)).map_err(internal)?;
        (waiting.into_iter().find(|t| t.id == id)).ok_or_else(|| {
            (
                "no_such_timed",
                "That message no longer waits to be sent.".into(),
            )
        })
    }

    fn timed_changed(&mut self, bot: &str, conversation: &str) {
        self.timed_due = 0;
        self.broadcast(&json!({"type": "timed_changed", "bot": bot, "conversation": conversation}));
    }

    /// Removes the copies of files whose message no longer waits: it went with its conversation or
    /// its bot, or the service stopped before it had removed them.
    pub(super) fn sweep_kept_files(&self) {
        let Ok(folders) = std::fs::read_dir(kept_files()) else {
            return;
        };
        let waiting = match self.store.timed(None) {
            Ok(waiting) => waiting,
            Err(e) => return log!("timed messages not read: {e}"),
        };
        for folder in folders.flatten() {
            if !waiting.iter().any(|t| *folder.file_name() == *t.hold)
                && let Err(e) = std::fs::remove_dir_all(folder.path())
            {
                log!("the files of a message that is gone not removed: {e}");
            }
        }
    }
}

fn put_back(t: &Timed) -> Result<String, Refusal> {
    attach::put_back(&t.bot, &t.text, &t.files, &kept_files().join(&t.hold)).map_err(|e| {
        (
            "file_failed",
            format!("A file of the message could not be put back: {e}"),
        )
    })
}
