//! A routine a bot proposes: checked, kept as a card in its conversation, and made only by the
//! person's own press. The card holds the routine exactly as `Create` makes it, so what was
//! shown is what runs; it is settled once, and the bot is told with the person's next message.

use super::*;
use proto::routines::{CardStatus, RoutineCard, RoutineProposal};

/// The proposals that may wait for the person in one conversation.
const MOST_WAITING: usize = 3;

/// Whether `text` would read otherwise than it is: a character the person cannot see, or one
/// that changes the order it reads in.
fn hides(text: &str) -> bool {
    proto::brief::shown_text(text) != text.replace('\n', "\n  ")
}

/// A proposal as it will be shown and made: trimmed, its schedule in stored form.
fn checked(args: Value, now: u64) -> Result<(RoutineProposal, String), String> {
    let mut p: RoutineProposal =
        serde_json::from_value(args).map_err(|e| format!("Invalid routine proposal: {e}"))?;
    let tidy = |s: &str| s.replace("\r\n", "\n").trim().to_owned();
    p.name = tidy(&p.name);
    p.prompt = tidy(&p.prompt);
    p.precheck = p.precheck.map(|c| tidy(&c)).filter(|c| !c.is_empty());
    p.rationale = p.rationale.map(|r| tidy(&r)).filter(|r| !r.is_empty());
    proto::routines::validate_proposal(&p)?;
    let texts = [
        Some(&p.name),
        Some(&p.prompt),
        p.precheck.as_ref(),
        p.rationale.as_ref(),
    ];
    if texts.into_iter().flatten().any(|t| hides(t)) {
        return Err(
            "The proposal holds characters the person cannot see. Write it with plain text only."
                .into(),
        );
    }
    p.schedule = schedule::proposed(&p.schedule, now)?;
    let when = schedule::words(&p.schedule)?;
    Ok((p, when))
}

/// A name as it stands in a line of its own.
fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace(['\n', '"'], " "))
}

impl Core {
    /// The model's `propose_routine`: stores the card and shows it in `conversation`. Returns
    /// what the model is told. Makes no routine.
    pub(super) fn open_routine_card(
        &mut self,
        bot: &str,
        conversation: &str,
        args: &serde_json::Map<String, Value>,
    ) -> Result<String, String> {
        if self.reads_only(bot) {
            return Err(
                "Blocked: this run only reads, since nobody started it, and proposes no routine."
                    .into(),
            );
        }
        if let Some(engine) = self.engines.get(bot) {
            if engine.routine.is_some() {
                return Err(
                    "This turn is a routine that already runs on its schedule: do what it asks and propose nothing."
                        .into(),
                );
            }
            if engine.mode.is_plan() {
                return Err(
                    "This turn is in Plan mode: say what you would propose instead.".into(),
                );
            }
        }
        let waiting = self
            .store
            .waiting_routine_cards(conversation)
            .map_err(|e| format!("the proposals could not be read: {e}"))?;
        if waiting >= MOST_WAITING {
            return Err(format!(
                "{waiting} proposals are already waiting for the user here: ask them to settle those first."
            ));
        }
        // Before it is kept or shown: the card and the transcript hold the same words.
        let mut args = Value::Object(args.clone());
        self.scrub_for_bot(bot, &mut args);
        crate::log::redact_json_for_bot(bot, &mut args);
        let (proposal, when) = checked(args, now_ms())?;
        let card = RoutineCard {
            id: sys::random_hex(8),
            bot: bot.to_owned(),
            conversation: conversation.to_owned(),
            proposal,
            when,
            status: CardStatus::Pending,
            routine_id: None,
            at_ms: now_ms(),
        };
        self.store
            .put_routine_card(&card, None)
            .map_err(|e| format!("the proposal could not be saved: {e}"))?;
        let mut entry = json!({"type": "routine_card", "id": card.id, "status": card.status,
            "proposal": card.proposal, "when": card.when});
        // An install or an edit of the routine never touches the entry but through the card.
        entry["routineId"] = Value::Null;
        self.record(bot, conversation, entry);
        // A chat shows no such card.
        let tell = match self.later_chat(bot) {
            Some(_) => {
                "They wrote from a chat, where the card is not shown: tell them in one short sentence that it is not on yet and to open Bate to confirm it."
            }
            None => "Tell them so in one short sentence.",
        };
        Ok(format!(
            "Shown to the user as a card: {}, {}. Nothing is created until they press Create; you will be told what they chose with their next message. {tell}",
            quoted(&card.proposal.name),
            card.when
        ))
    }

    /// The engine called `propose_routine`: answers it.
    pub(super) fn on_propose_routine(
        &mut self,
        bot: &str,
        request: String,
        args: &serde_json::Map<String, Value>,
    ) {
        let Some(conversation) = self.engines.get(bot).map(|r| r.conversation.clone()) else {
            return;
        };
        let (output, error) = match self.open_routine_card(bot, &conversation, args) {
            Ok(output) => (Some(output), None),
            Err(e) => (None, Some(e)),
        };
        let op = Op::ProposeRoutineResult {
            request,
            output,
            error,
        };
        if let Err((_, e)) = self.send_op(bot, op, Waiter::Quiet) {
            log!("bot {bot}: propose_routine result not sent: {e}");
        }
    }

    /// The card a command names, which must still wait for the person.
    fn waiting_card(&self, bot: &str, f: &Value) -> Result<RoutineCard, Refusal> {
        let id = str_field(f, "card")?;
        let card = self
            .store
            .routine_card(bot, id)
            .map_err(internal)?
            .ok_or_else(|| ("no_such_card", "no such proposal".to_owned()))?;
        if card.status != CardStatus::Pending {
            return Err((
                "already_settled",
                "this proposal was already settled".into(),
            ));
        }
        Ok(card)
    }

    /// Tells the windows what became of a card.
    fn card_changed(&mut self, card: &RoutineCard) {
        self.broadcast(&json!({"type": "routine_card_changed", "bot": card.bot, "card": card}));
    }

    /// The person's `Create`, or `Add` in the dialog that `Edit first` opened (`routine`).
    pub(super) fn create_proposed_routine(&mut self, f: &Value) -> Reply {
        let bot = self.bot_of(f)?;
        let mut card = self.waiting_card(&bot, f)?;
        let edited = f.get("routine").filter(|v| !v.is_null());
        let raw = match edited {
            Some(routine) => {
                if routine.get("id").is_some_and(|id| !id.is_null()) {
                    return Err(bad("a proposal makes a new routine: leave `id` out"));
                }
                routine.clone()
            }
            None => {
                let p = &card.proposal;
                if p.schedule.run_at_ms.is_some_and(|at| at <= now_ms()) {
                    return Err((
                        "expired",
                        "The time of this proposal has passed. Choose Edit first and give another."
                            .into(),
                    ));
                }
                json!({"name": p.name, "prompt": p.prompt, "enabled": true,
                    "schedule": p.schedule, "precheck": p.precheck})
            }
        };
        let routine = self.whole_change(&bot, |core| {
            let routine = core.set_routine(&bot, raw, false, None, None)?;
            card.status = CardStatus::Created;
            card.routine_id.clone_from(&routine.id);
            let name = quoted(&routine.name);
            let when = (routine.schedule.as_ref()).and_then(|s| schedule::words(s).ok());
            let when = when.map_or_else(String::new, |w| format!(" ({w})"));
            let notice = match edited {
                Some(_) => format!(
                    "[Bate] The user edited your proposal and created the routine {name}{when}."
                ),
                None => format!("[Bate] The user created the routine {name} you proposed{when}."),
            };
            core.store
                .put_routine_card(&card, Some(&notice))
                .map_err(internal)?;
            Ok(routine)
        })?;
        self.next_due = 0;
        self.broadcast(&json!({"type": "routines_changed", "bot": bot}));
        self.card_changed(&card);
        Ok(Some(json!({"routine": routine, "card": card})))
    }

    /// The person's `Dismiss`.
    pub(super) fn dismiss_proposed_routine(&mut self, f: &Value) -> Reply {
        let bot = self.bot_of(f)?;
        let mut card = self.waiting_card(&bot, f)?;
        card.status = CardStatus::Dismissed;
        let notice = format!(
            "[Bate] The user dismissed the routine {} you proposed: it was not created.",
            quoted(&card.proposal.name)
        );
        self.whole_change(&bot, |core| {
            core.store
                .put_routine_card(&card, Some(&notice))
                .map_err(internal)
        })?;
        self.card_changed(&card);
        Ok(Some(json!({"card": card})))
    }

    /// A routine was deleted: the card it was made from says so.
    pub(super) fn routine_card_removed(&mut self, bot: &str, routine: &str) {
        let cards = match self.store.routine_cards_of(bot, routine) {
            Ok(cards) => cards,
            Err(e) => return log!("bot {bot}: proposals of a deleted routine not read: {e}"),
        };
        for mut card in cards {
            card.status = CardStatus::Removed;
            let changed = self.whole_change(bot, |core| {
                core.store.put_routine_card(&card, None).map_err(internal)
            });
            match changed {
                Ok(()) => self.card_changed(&card),
                Err((_, e)) => log!("bot {bot}: a proposal's card not updated: {e}"),
            }
        }
    }
}
