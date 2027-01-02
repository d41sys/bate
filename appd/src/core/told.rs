//! What the person is told outside the window of a question that waits, and of a routine that
//! failed, stopped at a limit or did not run: a push to the paired devices, a notice for the
//! window (which posts it when Bate is not in front) and, of a routine, a message in its chat.
//!
//! What quiet hours or a snooze hold back is kept without its text and told when they end, if it
//! still holds then; several at once are told as one.

use super::spend::DAY_MS;
use super::*;
use crate::notify::{EventKind, When};
use proto::routines::{ENDED_RESTART, Miss, MissWhy, REASON_ROUTINE_LIMIT};

/// Whether `run` is one the person has to be told of: `Some(true)` it is, `Some(false)` the
/// routine works, `None` it says nothing (it never ran, still runs, was stopped or paused, or
/// whoever started it, at the window or from a chat, saw it fail).
fn trouble(run: &RoutineRun) -> Option<bool> {
    let lost = run.reason.as_deref() == Some(ENDED_RESTART);
    // Told once a day of its own: see `tell_of_routine_limit`.
    if run.outcome == RunOutcome::Limit && run.reason.as_deref() == Some(REASON_ROUTINE_LIMIT) {
        return None;
    }
    let bad = match run.outcome {
        RunOutcome::Limit => true,
        RunOutcome::Failed if lost => true,
        _ => run.failed()?,
    };
    let seen = match run.by.as_deref() {
        Some("user") => true,
        // A chat is not told of a run that the service's end cut short.
        Some("chat") => !lost,
        _ => false,
    };
    (!bad || !seen).then_some(bad)
}

/// What a notice says.
struct Told {
    bot: String,
    /// Empty when it is of none.
    conversation: String,
    kind: &'static str,
    payload: Value,
}

impl Core {
    fn when_told(&self, kind: EventKind) -> When {
        let now = now_ms();
        let policy = self.store.notification_policy().unwrap_or_default();
        crate::notify::when(&policy, kind, crate::notify::local_minutes_now(now), now)
    }

    /// Pushes that `bot` finished something, if the person wants to hear that now.
    pub(super) fn push_done(&self, bot: &str, summary: &str) {
        if self.when_told(EventKind::Brief) == When::Now {
            let payload = crate::push::payload_for_done(&self.name_of(bot), summary);
            self.lan.notify_push(payload);
        }
    }

    /// Tells the window that the turn the person asked for at `began` is over, and the first of
    /// what it says. Not kept for later: by then they have seen it.
    pub(super) fn tell_done(
        &mut self,
        bot: &str,
        conversation: &str,
        reason: proto::TurnEnd,
        words: &str,
        began: u64,
    ) {
        let policy = self.store.notification_policy().unwrap_or_default();
        if !policy.done.wants(now_ms().saturating_sub(began))
            || self.when_told(EventKind::Trouble) != When::Now
        {
            return;
        }
        let how = match reason {
            proto::TurnEnd::Done => "is done",
            proto::TurnEnd::Limit => "stopped at a limit",
            proto::TurnEnd::Error => "could not finish",
            proto::TurnEnd::Aborted => return,
        };
        // macOS keeps what it was shown: of a conversation that is off the record, only that it is over.
        let words = match self.store.ephemeral(conversation) {
            Ok(false) => words,
            _ => "",
        };
        let words = self.scrub_outbound_for_bot(bot, words);
        self.broadcast(
            &json!({"type": "notice", "bot": bot, "conversation": conversation,
            "kind": "done", "title": format!("{} {how}", self.name_of(bot)),
            "message": crate::push::first_words(words.as_str())}),
        );
    }

    /// Pushes that `bot` asks the person something. The window sees the question itself.
    pub(super) fn push_question(
        &mut self,
        bot: &str,
        conversation: &str,
        question: &str,
        title: &str,
        secret: bool,
    ) {
        match self.when_told(EventKind::Approval) {
            When::Now => {
                let name = self.name_of(bot);
                let payload = crate::push::payload_for_question(&name, title, secret);
                self.lan.notify_push(payload);
            }
            When::Later => self.hold(bot, "question", conversation, question),
            When::Never => {}
        }
    }

    fn hold(&mut self, bot: &str, kind: &str, conversation: &str, about: &str) {
        let held = store::HeldNotice {
            bot: bot.to_owned(),
            kind: kind.to_owned(),
            conversation: conversation.to_owned(),
            about: about.to_owned(),
        };
        match self.store.hold_notice(&held, now_ms()) {
            Ok(()) => self.held_due = 0,
            Err(e) => log!("bot {bot}: a {kind} notice was not kept: {e}"),
        }
    }

    /// `run` of a routine ended: told if it is the first to go wrong since one that went well.
    /// `chat_told`: its delivery chat hears of this end anyway, as of every end of a webhook's run.
    pub(super) fn tell_of_run(
        &mut self,
        bot: &str,
        routine: &str,
        run: &RoutineRun,
        chat_told: bool,
    ) {
        let bad = trouble(run);
        if bad == Some(false)
            && let Err(e) = self.heard_no_more(bot, routine)
        {
            log!("bot {bot}: routine {routine}: {e}");
        }
        if bad != Some(true) {
            return;
        }
        let runs = self.store.runs(bot, routine).unwrap_or_default();
        if runs.iter().filter_map(trouble).nth(1) == Some(true) {
            return;
        }
        if !chat_told {
            let status = match run.outcome {
                RunOutcome::Limit => "limit",
                _ => "failed",
            };
            self.tell_its_chat(bot, routine, status, run.error.as_deref().unwrap_or(""));
        }
        self.hold(bot, "failed", "", routine);
    }

    /// `routine` met its own limit of `limit` tokens: told once a day, however many of its
    /// starts and requests are refused.
    pub(super) fn tell_of_routine_limit(&mut self, bot: &str, routine: &str, limit: u64) {
        let day = tokens::days(now_ms(), &TimeZone::system()).0;
        match self.store.tell_routine_limit_once(bot, routine, &day) {
            Ok(true) => {}
            Ok(false) => return,
            Err(e) => return log!("bot {bot}: routine {routine}: {e}"),
        }
        let why = format!(
            "It used its token limit of {limit} for today and runs again tomorrow. Your other routines and your chat go on. To change the limit, open Bate, the bot's Routines, and Edit this routine."
        );
        self.tell_its_chat(bot, routine, "limit", &why);
        self.hold(bot, "routine_limit", "", routine);
    }

    /// `routine` did not run: told if the person has not heard so since they last answered or it
    /// last ran well. `miss` keeps that they have.
    pub(super) fn tell_of_miss(
        &mut self,
        bot: &str,
        routine: &str,
        miss: &mut Miss,
        waiting: bool,
    ) {
        if miss.told {
            return;
        }
        let tell = match miss.why {
            // The person's own doing, or told with the failed runs.
            MissWhy::Paused | MissWhy::Backoff => return,
            // It runs in a moment.
            MissWhy::Asleep | MissWhy::NotRunning | MissWhy::Busy if waiting => return,
            MissWhy::Asleep
            | MissWhy::NotRunning
            | MissWhy::Busy
            | MissWhy::Precheck
            | MissWhy::Ended => true,
            // The run that met it may have been told of.
            MissWhy::Limit | MissWhy::SpendCap | MissWhy::SignedOut => {
                let runs = self.store.runs(bot, routine).unwrap_or_default();
                runs.iter().find_map(trouble) != Some(true)
            }
        };
        miss.told = true;
        if tell {
            self.tell_its_chat(bot, routine, "Did not run", miss.why.says());
            self.hold(bot, "missed", "", routine);
        }
    }

    /// The one run `r` waits to make is held back: told if only the person can end that.
    pub(super) fn tell_of_wait(&mut self, bot: &str, r: &Routine, mut miss: Miss) {
        if miss.told {
            return;
        }
        miss.why = if self.token_stop(bot, true).is_some() {
            match self.spend_stop(bot) {
                true => MissWhy::SpendCap,
                false => MissWhy::Limit,
            }
        } else if self.signed_out_seen.contains(bot) {
            MissWhy::SignedOut
        } else if self.precheck_refused(bot, r) {
            MissWhy::Precheck
        } else {
            return;
        };
        let routine = r.id.as_deref().unwrap_or_default();
        self.tell_of_miss(bot, routine, &mut miss, true);
        if let Err(e) = self.store.put_miss(bot, routine, &miss) {
            log!("bot {bot}: routine {routine}: {e}");
        }
    }

    /// `routine` ran well: the next time it does not run is news.
    fn heard_no_more(&self, bot: &str, routine: &str) -> rusqlite::Result<()> {
        match self.store.miss(bot, routine)? {
            Some(miss) if miss.told => {
                let miss = Miss {
                    told: false,
                    ..miss
                };
                self.store.put_miss(bot, routine, &miss)
            }
            _ => Ok(()),
        }
    }

    fn tell_its_chat(&mut self, bot: &str, routine: &str, status: &str, why: &str) {
        let Some((kind, chat, name)) = self.routine_delivery_info(bot, routine) else {
            return;
        };
        let clean = self.scrub_outbound_for_bot(bot, why);
        let text = channels::format_run_finished(&name, status, clean.as_str(), &[]);
        self.queue_for_chat(bot, routine, (kind, &chat), &text, true, None);
    }

    /// The runs the service's own end cut short, once at its start.
    pub(super) fn tell_of_lost_runs(&mut self) {
        for (_, lost) in self.store.take_held_notices(true).unwrap_or_default() {
            let runs = self.store.runs(&lost.bot, &lost.about).unwrap_or_default();
            let cut = |r: &&RoutineRun| r.reason.as_deref() == Some(ENDED_RESTART);
            if let Some(run) = runs.iter().find(cut) {
                self.tell_of_run(&lost.bot, &lost.about, run, false);
            }
        }
    }

    /// Tells what is kept, once nothing holds it back.
    pub(super) fn tell_held(&mut self) {
        let now = now_ms();
        if now < self.held_due {
            return;
        }
        // With no window open the Mac cannot tell it, and with no device paired nothing can. Just
        // after the start a window is given a moment to come back.
        let windows = self
            .clients
            .values()
            .any(|c| c.hello && !c.device && !c.tool);
        if !windows && (now < self.alone_until || !self.lan.pushes()) {
            self.held_due = now + TICK.as_millis() as u64;
            return;
        }
        if !self.store.holds_notices().unwrap_or(false) {
            self.held_due = u64::MAX;
            return;
        }
        // Everything that is held is of a kind that quiet hours treat like an approval.
        let when = self.when_told(EventKind::Trouble);
        if when == When::Later {
            self.held_due = now + TICK.as_millis() as u64;
            return;
        }
        self.held_due = u64::MAX;
        let held = match self.store.take_held_notices(false) {
            Ok(held) => held,
            Err(e) => return log!("held notices not read: {e}"),
        };
        if when == When::Never {
            return;
        }
        let mut told: Vec<Told> = held
            .iter()
            .filter_map(|(at, h)| self.still_so(h, *at))
            .collect();
        let Told {
            bot,
            conversation,
            kind,
            payload,
        } = match told.len() {
            0 => return,
            1 => told.remove(0),
            _ => {
                let titles: Vec<&str> = (told.iter())
                    .filter_map(|t| t.payload["title"].as_str())
                    .collect();
                Told {
                    bot: told[0].bot.clone(),
                    conversation: told[0].conversation.clone(),
                    kind: "several",
                    payload: crate::push::payload_for_several(&titles),
                }
            }
        };
        let mut frame = json!({"type": "notice", "bot": bot, "kind": kind,
            "title": payload["title"], "message": payload["body"]});
        if !conversation.is_empty() {
            frame["conversation"] = json!(conversation);
        }
        self.broadcast(&frame);
        self.lan.notify_push(payload);
    }

    /// What to say of `held`, if it is still so: the question waits, the routine's last run is
    /// the one that went wrong, the time it did not run is not answered.
    fn still_so(&self, held: &store::HeldNotice, held_at: u64) -> Option<Told> {
        let bot = held.bot.as_str();
        let name = self.name_of(bot);
        let routine = || {
            let all = self.store.routines_without_tokens(bot).ok()?;
            let r = all
                .into_iter()
                .find(|r| r.id.as_deref() == Some(&*held.about))?;
            Some(r.name)
        };
        let trouble_payload = |what: &str, why: &str| {
            let routine = self.scrub_outbound_for_bot(bot, &routine()?);
            let why = self.scrub_outbound_for_bot(bot, why);
            let (routine, why) = (routine.as_str(), why.as_str());
            Some(crate::push::payload_for_trouble(&name, routine, what, why))
        };
        let (kind, payload) = match held.kind.as_str() {
            "question" => {
                let waiting = self.store.questions(&held.conversation).ok()?;
                let q = waiting.iter().find(|q| q["question"] == *held.about)?;
                let title = q["title"].as_str().unwrap_or_default();
                let secret = q["secret"].is_object();
                (
                    "question",
                    crate::push::payload_for_question(&name, title, secret),
                )
            }
            "failed" => {
                let runs = self.store.runs(bot, &held.about).ok()?;
                let run = runs.iter().find(|r| trouble(r).is_some())?;
                if trouble(run) != Some(true) {
                    return None;
                }
                let what = match run.outcome {
                    RunOutcome::Limit => "stopped at a limit",
                    _ => "failed",
                };
                let why = run.error.as_deref().unwrap_or("No reason given.");
                ("routine_failed", trouble_payload(what, why)?)
            }
            "routine_limit" => {
                let all = self.store.routines_without_tokens(bot).ok()?;
                let r = all
                    .into_iter()
                    .find(|r| r.id.as_deref() == Some(&*held.about))?;
                // Judged by the day it was held, which may be over by now. Raised or removed
                // since: nothing to tell.
                let zone = TimeZone::system();
                let day = tokens::days(held_at, &zone).0;
                let limit = self.routine_over(bot, &r, &day)?;
                let on = if day == tokens::days(now_ms(), &zone).0 {
                    "today".to_owned()
                } else if day == tokens::days(now_ms().saturating_sub(DAY_MS), &zone).0 {
                    "yesterday".to_owned()
                } else {
                    format!("on {day}")
                };
                let why = format!(
                    "It used its token limit of {limit} {on}. Change the limit in Routines, under Edit."
                );
                let what = "reached its token limit";
                ("routine_limit", trouble_payload(what, &why)?)
            }
            "missed" => {
                let miss = self.store.miss(bot, &held.about).ok()??;
                let why = miss.why.says();
                ("routine_missed", trouble_payload("did not run", why)?)
            }
            _ => return None,
        };
        Some(Told {
            bot: bot.to_owned(),
            conversation: held.conversation.clone(),
            kind,
            payload,
        })
    }
}
