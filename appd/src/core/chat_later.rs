//! Later turns set from a chat: who may set one there, where its answer goes, and what the chat
//! is told when it comes late or does not come through. See "Later turns" in `PROTOCOL.md`.

use super::*;
use crate::store::{Later, LaterChat, NewDelivery};

/// Said in the conversation when the chat that waits for the answer is a stranger by then.
pub(super) const UNPAIRED: &str =
    "The chat this later turn was set in is not paired any more, so its answer is only here.";

/// The later turn a chat's turn began from.
#[derive(Clone)]
pub(super) struct Due {
    id: i64,
    conversation: String,
    due_ms: u64,
    note: String,
    /// It began well after its time.
    late: bool,
}

/// A time on this Mac's clock, in full: what the bot repeats to the person.
pub(super) fn at_in_full(ms: u64) -> String {
    let zone = TimeZone::system();
    let name = zone.iana_name().map(|n| format!(" ({n})"));
    jiff::Timestamp::from_millisecond(ms as i64).map_or_else(
        |_| ms.to_string(),
        |at| {
            let at = at.to_zoned(zone).strftime("%a %-d %b %Y at %H:%M");
            format!("{at}{}", name.unwrap_or_default())
        },
    )
}

/// `17:00`, with the day when that is not `now`'s.
fn clock(ms: u64, now: u64) -> String {
    let at = |ms: u64| {
        jiff::Timestamp::from_millisecond(ms as i64).map(|at| at.to_zoned(TimeZone::system()))
    };
    match (at(ms), at(now)) {
        (Ok(at), Ok(now)) if at.date() == now.date() => at.strftime("%H:%M").to_string(),
        (Ok(at), _) => at.strftime("%H:%M on %a %-d %b").to_string(),
        _ => ms.to_string(),
    }
}

/// The time `at` names: with its offset, or on this Mac's clock, where a time with no date is the
/// next time the clock shows it.
pub(super) fn parse_at(at: &str, now: u64) -> Result<u64, String> {
    let zone = TimeZone::system();
    let wrong = |e: jiff::Error| {
        format!(
            "`at` must be a date and time such as 2030-01-31T09:30:00+01:00, or 2030-01-31T09:30 or 09:30 on this Mac's clock: {e}"
        )
    };
    let when = if let Ok(at) = at.parse::<jiff::Timestamp>() {
        at
    } else if let Ok(at) = at.parse::<jiff::civil::DateTime>() {
        at.to_zoned(zone).map_err(wrong)?.timestamp()
    } else {
        let time: jiff::civil::Time = at.parse().map_err(wrong)?;
        let now = jiff::Timestamp::from_millisecond(now as i64).map_err(wrong)?;
        let today = now.to_zoned(zone.clone()).date();
        let first = today.to_datetime(time).to_zoned(zone.clone());
        let first = first.map_err(wrong)?.timestamp();
        if first > now {
            first
        } else {
            let tomorrow = today.tomorrow().map_err(wrong)?;
            let next = tomorrow.to_datetime(time).to_zoned(zone);
            next.map_err(wrong)?.timestamp()
        }
    };
    u64::try_from(when.as_millisecond()).map_err(|_| "`at` is before 1970".to_owned())
}

/// Whether `text` holds words the person passed on, which are not theirs.
pub(super) fn passed_on(text: &str) -> bool {
    text.contains(channels::FORWARDED)
}

impl Core {
    pub(super) fn paired(&self, bot: &str, kind: &str, chat: &str) -> bool {
        match self.store.chats(bot, kind) {
            Ok(chats) => chats.iter().any(|(known, _)| known == chat),
            Err(e) => {
                log!("bot {bot}: chats not read: {e}");
                false
            }
        }
    }

    /// The chat the running turn of `bot` answers to: what it sets for later answers there too.
    pub(super) fn later_chat(&self, bot: &str) -> Option<LaterChat> {
        match &self.engines.get(bot)?.call.as_ref()?.caller {
            Caller::Chat {
                kind,
                chat,
                reply_to,
                ..
            } => Some(LaterChat {
                kind: (*kind).to_owned(),
                chat: chat.clone(),
                reply_to: reply_to.clone(),
            }),
            _ => None,
        }
    }

    /// Who hears the answer of the later turn `row`, which is about to start: the chat it was set
    /// in, while that is paired.
    pub(super) fn later_caller(&self, bot: &str, row: &Later) -> Option<Caller> {
        let chat = row.chat.as_ref()?;
        let kind = channels::KINDS.into_iter().find(|k| *k == chat.kind)?;
        self.paired(bot, kind, &chat.chat).then(|| Caller::Chat {
            kind,
            chat: chat.chat.clone(),
            routine: None,
            reply_to: chat.reply_to.clone(),
            own_words: true,
            group: false,
            due: Some(Due {
                id: row.id,
                conversation: row.conversation.clone(),
                due_ms: row.due_ms,
                note: row.note.clone(),
                late: now_ms() > row.due_ms.saturating_add(LATE_MS),
            }),
        })
    }

    /// A later turn set in a chat is over: what it said goes there, or why it said nothing, with
    /// the note, which may be all the person wanted to hear.
    pub(super) fn answer_due(
        &mut self,
        bot: &str,
        chat: LaterChat,
        due: &Due,
        reply: Result<String, String>,
    ) {
        if !self.paired(bot, &chat.kind, &chat.chat) {
            return self.keep_here(bot, due.id, &due.conversation, UNPAIRED);
        }
        let text = reply.unwrap_or_else(|e| format!("{} The note was: {}", no_reply(e), due.note));
        let text = match due.late {
            true => format!(
                "Late: this was for {}.\n{text}",
                clock(due.due_ms, now_ms())
            ),
            false => text,
        };
        self.settle_later(bot, due.id, &due.conversation, &chat, &text);
    }

    /// Whether the bot already had the later turn `row`, set in a chat. It may still be at it.
    /// If it stopped before it answered, the turn is not run again, and the chat hears that.
    pub(super) fn had_later(&mut self, bot: &str, row: &Later) -> bool {
        let Some(chat) = &row.chat else { return false };
        match self.store.ledger(bot, &format!("later-{}", row.id)) {
            Ok(Some(_)) => {}
            Ok(None) => return false,
            Err(e) => {
                log!("bot {bot}: ledger not read: {e}");
                return true;
            }
        }
        let at_it = self.engines.get(bot).is_some_and(|r| {
            let sent = |w: &Waiter| matches!(w, Waiter::Later { id, .. } if *id == row.id);
            let called = r.call.as_ref().is_some_and(
                |c| matches!(&c.caller, Caller::Chat { due: Some(due), .. } if due.id == row.id),
            );
            called || r.waiting.values().any(sent)
        });
        if at_it {
            return true;
        }
        let text = format!(
            "This was for {}. Bate stopped before the bot had answered, and does not run it twice. The note was: {}",
            clock(row.due_ms, now_ms()),
            row.note
        );
        match self.paired(bot, &chat.kind, &chat.chat) {
            true => self.settle_later(bot, row.id, &row.conversation, chat, &text),
            false => self.keep_here(bot, row.id, &row.conversation, &text),
        }
        true
    }

    /// The later turn `row` cannot run as the bot is set up now: it is over, and where its answer
    /// would have gone is told `why`.
    pub(super) fn refuse_later(&mut self, bot: &str, row: &Later, why: &str) {
        let text = format!(
            "This was for {}. It was not run: {}. The note was: {}",
            clock(row.due_ms, now_ms()),
            why.trim_end_matches('.'),
            row.note
        );
        match &row.chat {
            Some(chat) if self.paired(bot, &chat.kind, &chat.chat) => {
                self.settle_later(bot, row.id, &row.conversation, chat, &text);
            }
            _ => self.keep_here(bot, row.id, &row.conversation, &text),
        }
    }

    /// Takes the later turn off the list and says `text` in its conversation: no paired chat
    /// waits for it.
    fn keep_here(&mut self, bot: &str, id: i64, conversation: &str, text: &str) {
        if let Err((_, e)) = self.drop_later(bot, id) {
            return log!("bot {bot}: later turn {id} not removed: {e}");
        }
        self.record(bot, conversation, json!({"type": "notice", "text": text}));
    }

    /// Takes the later turn off the list and puts `text` in the outbox, in one step: whatever
    /// stops the service, the chat hears of it once.
    fn settle_later(
        &mut self,
        bot: &str,
        id: i64,
        conversation: &str,
        chat: &LaterChat,
        text: &str,
    ) {
        let mut text = self.scrub_outbound_for_bot(bot, text).0;
        if let Ok(Some(token)) = self.store.channel(bot, &chat.kind) {
            text = channels::scrub_token(text, &token);
        }
        let delivery = NewDelivery {
            bot,
            routine_id: "",
            kind: &chat.kind,
            chat: &chat.chat,
            reply_to: chat.reply_to.as_deref(),
            text: &text,
            file: None,
            conversation: Some(conversation),
            note_of: None,
        };
        match self.store.answer_later(id, &delivery, now_ms()) {
            Ok(made_room) => self.delivery_stored(made_room),
            Err(e) => log!("bot {bot}: the answer of later turn {id} not stored: {e}"),
        }
    }

    /// The model's `later_turns`: what waits in this conversation, one of it cancelled first if
    /// `cancel` names it, and the time on this Mac's clock.
    pub(super) fn show_later(
        &mut self,
        bot: &str,
        cancel: Option<&Value>,
    ) -> Result<String, String> {
        let r = self.engines.get(bot).ok_or("the bot is not running")?;
        if r.later.is_none_or(|n| n >= LATER_CHAIN) {
            return Err("later_turns is not available in this turn".into());
        }
        let conversation = r.conversation.clone();
        let waiting =
            |core: &Core| (core.store.later(bot, Some(&conversation))).map_err(|e| e.to_string());
        let mut said = String::new();
        if let Some(cancel) = cancel {
            let id = cancel.as_i64().ok_or("`cancel` must be a whole number")?;
            if !waiting(self)?.iter().any(|l| l.id == id) {
                return Err(format!("no later turn {id} waits in this conversation"));
            }
            self.drop_later(bot, id).map_err(|(_, e)| e)?;
            said = format!("Later turn {id} is cancelled. ");
        }
        said.push_str(&format!("It is now {}.", at_in_full(now_ms())));
        let rows = waiting(self)?;
        if rows.is_empty() {
            said.push_str(" No later turn waits in this conversation.");
        }
        for l in rows {
            said.push_str(&format!("\n{}: {}: {}", l.id, at_in_full(l.due_ms), l.note));
        }
        Ok(said)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_without_a_date_is_the_next_one_the_clock_shows() {
        let now = now_ms();
        let zoned = |ms: u64| {
            jiff::Timestamp::from_millisecond(ms as i64)
                .unwrap()
                .to_zoned(TimeZone::system())
        };
        for ahead in [2 * 3_600_000, 22 * 3_600_000] {
            let want = zoned(now + ahead);
            let got = zoned(parse_at(&want.strftime("%H:%M").to_string(), now).unwrap());
            assert_eq!(
                got.strftime("%H:%M").to_string(),
                want.strftime("%H:%M").to_string()
            );
            let wait = got.timestamp().as_millisecond() - now as i64;
            assert!(wait > 0 && wait <= 25 * 3_600_000, "{wait}");
        }
        // The same moment, with its offset and as this Mac's clock shows it.
        let at = zoned(now + 86_400_000);
        let with_offset = at.timestamp().strftime("%Y-%m-%dT%H:%M:%SZ").to_string();
        let local = at.strftime("%Y-%m-%dT%H:%M:%S").to_string();
        assert_eq!(parse_at(&with_offset, now), parse_at(&local, now));
        assert!(parse_at("tea time", now).is_err());
    }
}
