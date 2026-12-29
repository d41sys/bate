//! Times of a schedule that passed without a run: what is kept to tell the person, once for a
//! routine however long they were away, and the one run of a routine set to catch up.

use super::*;
use proto::routines::{AfterMiss, Frequency, Miss, MissWhy};

/// A time handled this much after it was due was not run on time.
pub(super) const LATE_MS: u64 = 2 * 60_000;

/// Whether `r` runs by minutes or hours, so that its next run is soon.
pub(super) fn often(r: &Routine) -> bool {
    r.schedule
        .as_ref()
        .is_some_and(|s| matches!(s.frequency, Frequency::Minutes | Frequency::Hourly))
}

impl Core {
    /// Why a time `due` was not run when it was: the service was not up then, or it was and
    /// the Mac slept.
    pub(super) fn why_late(&self, due: u64) -> MissWhy {
        if due < self.started_at {
            MissWhy::NotRunning
        } else {
            MissWhy::Asleep
        }
    }

    /// `count` times of `r`, from `first` to `due`, did not run: they join the ones not yet
    /// answered. A routine set to run once then waits to.
    pub(super) fn note_miss(
        &mut self,
        bot: &str,
        r: &Routine,
        (first, due): (u64, u64),
        count: u32,
        why: MissWhy,
    ) {
        let id = r.id.clone().unwrap_or_default();
        let old = self.store.miss(bot, &id).unwrap_or_else(|e| {
            log!("bot {bot}: routine {id}: {e}");
            None
        });
        // Its own check said no: asking it again and again would not be one run.
        let waiting = r.enabled && r.after_miss == Some(AfterMiss::Run) && why != MissWhy::Precheck;
        let mut miss = match old {
            // The same time again, told for another reason.
            Some(old) if old.due_ms >= due => Miss {
                why,
                waiting,
                ..old
            },
            Some(old) => Miss {
                first_due_ms: old.first_due_ms.min(first),
                due_ms: due,
                count: old.count.saturating_add(count),
                why,
                waiting,
                told: old.told,
            },
            None => Miss {
                first_due_ms: first,
                due_ms: due,
                count,
                why,
                waiting,
                told: false,
            },
        };
        self.tell_of_miss(bot, &id, &mut miss, waiting);
        if let Err(e) = self.store.put_miss(bot, &id, &miss) {
            log!("bot {bot}: routine {id}: missed run not stored: {e}");
            return;
        }
        if waiting {
            self.waiting.insert((bot.to_owned(), id.clone()));
        }
        self.broadcast(&json!({"type": "routines_changed", "bot": bot}));
    }

    /// A routine whose end passed with times still to run: they are told, none is run.
    pub(super) fn tell_of_expired(&mut self, bot: &str, r: &mut Routine) {
        let (Some(due), Some(until), Some(schedule), Some(anchor)) =
            (r.next_run_ms, r.until_ms, &r.schedule, &r.anchor)
        else {
            return;
        };
        let Ok(slots) = schedule::Slots::new(schedule, anchor) else {
            return;
        };
        if due >= until {
            return;
        }
        let found = slots.catch_up_detail(due - 1, until - 1);
        let (times, count) = found.map_or(((due, due), 1), |d| {
            ((d.first_missed_ms, d.latest_ms), d.count)
        });
        let why = self.why_late(times.1);
        self.note_miss(bot, r, times, count, why);
        r.next_run_ms = None;
        self.record_missed(bot, r, times, count);
    }

    /// Records in the history that `count` times did not run, the newest at `due`.
    pub(super) fn record_missed(
        &mut self,
        bot: &str,
        r: &mut Routine,
        (first, due): (u64, u64),
        count: u32,
    ) {
        let why = match self.why_late(due) {
            MissWhy::NotRunning => "not_running",
            _ => "asleep",
        };
        let mut missed = run_of(RunOutcome::Missed, None);
        missed.reason = Some(why.to_owned());
        missed.missed_count = Some(count);
        missed.first_missed_at_ms = Some(first);
        missed.due_at_ms = Some(due);
        r.last_run = Some(missed);
        self.record_run(bot, r, false);
    }

    /// The person answered, or the routine has run: nothing is left to tell.
    pub(super) fn forget_miss(&mut self, bot: &str, routine: &str) {
        self.waiting.remove(&(bot.to_owned(), routine.to_owned()));
        match self.store.delete_miss(bot, routine) {
            Ok(true) => self.broadcast(&json!({"type": "routines_changed", "bot": bot})),
            Ok(false) => {}
            Err(e) => log!("bot {bot}: routine {routine}: {e}"),
        }
    }

    /// A routine changed: one that is off, or no longer set to catch up, waits for nothing.
    pub(super) fn settle_waiting(&mut self, bot: &str, r: &Routine) -> rusqlite::Result<()> {
        let id = r.id.as_deref().unwrap_or_default();
        if r.enabled && r.after_miss == Some(AfterMiss::Run) {
            return Ok(());
        }
        self.waiting.remove(&(bot.to_owned(), id.to_owned()));
        match self.store.miss(bot, id)? {
            Some(miss) if miss.waiting => {
                let miss = Miss {
                    waiting: false,
                    ..miss
                };
                self.store.put_miss(bot, id, &miss)
            }
            _ => Ok(()),
        }
    }

    /// The routine reached its end: a run it still waited to make is not made, and is said so.
    pub(super) fn end_waiting(&mut self, bot: &str, r: &Routine) -> rusqlite::Result<()> {
        let id = r.id.as_deref().unwrap_or_default();
        self.waiting.remove(&(bot.to_owned(), id.to_owned()));
        match self.store.miss(bot, id)? {
            Some(miss) if miss.waiting => {
                let mut miss = Miss {
                    why: MissWhy::Ended,
                    waiting: false,
                    ..miss
                };
                self.tell_of_miss(bot, id, &mut miss, false);
                self.store.put_miss(bot, id, &miss)
            }
            _ => Ok(()),
        }
    }

    /// What to say of a time `due` that was skipped for `reason`, when it is one that did not
    /// run and will not run; a rule the person set for a time that came on time is not.
    /// `covers`: the start was the catch-up run.
    pub(super) fn why_skipped(
        &self,
        bot: &str,
        reason: &str,
        due: u64,
        covers: bool,
    ) -> Option<MissWhy> {
        let late = now_ms().saturating_sub(due) > LATE_MS;
        match reason {
            "limit" => Some(match self.spend_stop(bot) {
                true => MissWhy::SpendCap,
                false => MissWhy::Limit,
            }),
            "signed_out" => Some(MissWhy::SignedOut),
            "backoff" => Some(MissWhy::Backoff),
            "precheck" if late || covers => Some(MissWhy::Precheck),
            "active_hours" | "cooldown" if late => Some(self.why_late(due)),
            _ => None,
        }
    }

    /// Starts the one catch-up run of each routine that waits for one and whose bot can take
    /// it now. A paused bot, or one at its token limit, is waited for.
    pub(super) fn run_waiting(&mut self) {
        if self.waiting.is_empty() {
            return;
        }
        let ready: Vec<(String, String)> = (self.waiting.iter())
            .filter(|(bot, _)| self.free(bot))
            .cloned()
            .collect();
        for (bot, id) in ready {
            // An earlier one of this pass may have taken the bot.
            if !self.free(&bot) || self.is_paused(&bot) {
                continue;
            }
            let found = self.store.routines_without_tokens(&bot).and_then(|all| {
                let r = all.into_iter().find(|r| r.id.as_deref() == Some(&*id));
                Ok((r, self.store.miss(&bot, &id)?))
            });
            let (r, miss) = match found {
                // Held back, by anything a run would be held by: it keeps waiting.
                Ok((Some(r), Some(miss))) if miss.waiting && r.enabled => {
                    if self.routine_held(&bot, &r, now_ms()) {
                        self.tell_of_wait(&bot, &r, miss);
                        continue;
                    }
                    (r, miss)
                }
                Ok(_) => {
                    self.waiting.remove(&(bot, id));
                    continue;
                }
                Err(e) => {
                    log!("bot {bot}: routine {id}: {e}");
                    continue;
                }
            };
            self.waiting.remove(&(bot.clone(), id.clone()));
            let nonce = format!("routine-{id}-{}", miss.due_ms);
            // Taken before it starts: after a crash from here on it is told, not run again.
            let taken = Miss {
                waiting: false,
                ..miss.clone()
            };
            if let Err(e) = self.store.put_miss(&bot, &id, &taken) {
                log!("bot {bot}: routine {id}: {e}");
                continue;
            }
            match self.store.ledger(&bot, &nonce) {
                Ok(None) => {
                    let start = Start {
                        nonce,
                        scheduled: true,
                        due: Some(miss.due_ms),
                        covers: true,
                        ..Start::new(r, None, "routine", "schedule", "", None, Notify::None)
                    };
                    self.start_routine(&bot, start);
                }
                Ok(Some(_)) => self.forget_miss(&bot, &id),
                Err(e) => log!("bot {bot}: routine {id}: {e}"),
            }
        }
    }
}
