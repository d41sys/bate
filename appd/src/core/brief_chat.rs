//! What the chat of a finished routine gets when the run put up a card: the card as text in
//! place of the closing words, and with the Morning Brief a short part on the bots, written
//! from what the service keeps, with no model.

use super::*;
use proto::routines::{ENDED_PAUSED, ENDED_STOPPED};
use proto::vault::ProposalStatus;

/// The recipe whose card has the part on the bots, and whose quiet run is still one line.
const MORNING_BRIEF: &str = "morning-brief";
/// The most lines the part on the bots has.
const MOST_LINES: usize = 8;
/// What the first brief looks back over.
const DAY_MS: u64 = 24 * 60 * 60 * 1000;

impl Core {
    /// The message for the chat of `run`, which ended well: its cards, or for a Morning Brief
    /// that found nothing one line. `None`: the routine has no chat, or nothing of this kind to
    /// say, and is delivered as any other.
    pub(super) fn brief_for_chat(
        &self,
        bot: &str,
        run: &RunRef,
        cards: &[BriefCard],
        silent: bool,
        reads_only: bool,
    ) -> Option<String> {
        self.routine_delivery(bot, &run.routine)?;
        let routine = (self.store.routines_without_tokens(bot).ok()?.into_iter())
            .find(|r| r.id.as_deref() == Some(run.routine.as_str()))?;
        let morning = routine.recipe.as_deref() == Some(MORNING_BRIEF);
        if cards.is_empty() && !(morning && silent) {
            return None;
        }
        let mut head: Vec<String> = (cards.iter())
            .map(|c| format!("{}\n\n{}", c.title.trim(), c.summary.trim()))
            .collect();
        if head.is_empty() {
            head.push(format!("{}: nothing needs you today.", routine.name));
        }
        let mut tail = Vec::new();
        let waiting = (cards.iter().flat_map(|c| &c.actions))
            .filter(|a| a.status == ActionStatus::Pending)
            .count();
        if waiting > 0 {
            tail.push(format!("{} in Bate.", decisions(waiting)));
        }
        if morning {
            tail.extend(self.bots_since(bot, run, cards).unwrap_or_else(|e| {
                log!("bot {bot}: the brief's part on the bots not read: {e}");
                None
            }));
        }
        let clean = |text: String| {
            let scrubbed = self.scrub_outbound_for_bot(bot, &text);
            let marked = proto::reveal::mark_plain(scrubbed.as_str());
            match reads_only {
                true => channels::without_addresses(&marked),
                false => marked,
            }
        };
        Some(channels::one_message(
            &clean(head.join("\n\n")),
            &clean(tail.join("\n\n")),
        ))
    }

    /// What of the other routines failed or did not run since the brief before this one, and
    /// which bots wait for a decision besides `cards`. `None`: nothing.
    fn bots_since(
        &self,
        bot: &str,
        run: &RunRef,
        cards: &[BriefCard],
    ) -> rusqlite::Result<Option<String>> {
        let since = (self.store.runs(bot, &run.routine)?.into_iter())
            .filter(|r| r.run_id.as_deref() != Some(run.run.as_str()))
            .find(|r| matches!(r.outcome, RunOutcome::Done | RunOutcome::Silent))
            .and_then(|r| r.ended_at_ms)
            .unwrap_or_else(|| now_ms().saturating_sub(DAY_MS));
        let routines: HashMap<(String, String), Routine> = (self.store.all_routines()?.into_iter())
            .map(|(bot, r)| ((bot, r.id.clone().unwrap_or_default()), r))
            .collect();
        let own = (bot.to_owned(), run.routine.clone());
        let named = |at: &(String, String)| {
            let routine = &routines.get(at)?.name;
            Some(format!("{routine} ({})", self.name_of(&at.0)))
        };
        let mut lines = Vec::new();
        // Newest first: a routine is judged by the last of its runs that ended.
        let mut judged = HashSet::from([own.clone()]);
        for (bot, routine, run) in self.store.runs_since(since)? {
            if run.ended_at_ms.is_none_or(|ended| ended < since) {
                continue;
            }
            let what = match run.outcome {
                RunOutcome::Failed
                    if !matches!(run.reason.as_deref(), Some(ENDED_STOPPED | ENDED_PAUSED)) =>
                {
                    Some("failed")
                }
                RunOutcome::Limit => Some("stopped at a limit"),
                RunOutcome::Done | RunOutcome::Silent => None,
                _ => continue,
            };
            let at = (bot, routine);
            let name = named(&at);
            if judged.insert(at)
                && let (Some(what), Some(name)) = (what, name)
            {
                lines.push(format!("- {name} {what}."));
            }
        }
        for (bot, routine, miss) in self.store.misses()? {
            let at = (bot, routine);
            // One that waits runs by itself as soon as its bot is free, unless it is held.
            let soon = miss.waiting
                && !self.is_paused(&at.0)
                && (routines.get(&at)).is_some_and(|r| !self.routine_held(&at.0, r, now_ms()));
            if at != own
                && miss.due_ms >= since
                && !soon
                && let Some(name) = named(&at)
            {
                lines.push(format!("- {name} did not run."));
            }
        }
        let mut waiting: HashMap<String, usize> = HashMap::new();
        let shown: HashSet<&str> = cards.iter().map(|c| c.id.as_str()).collect();
        for card in self.store.today_briefs(since)? {
            if !shown.contains(card.id.as_str()) {
                *waiting.entry(card.bot).or_default() += (card.actions.iter())
                    .filter(|a| a.status == ActionStatus::Pending)
                    .count();
            }
        }
        for proposal in self.store.proposals()? {
            if matches!(
                proposal.status,
                ProposalStatus::Pending | ProposalStatus::Stale
            ) {
                *waiting.entry(proposal.bot).or_default() += 1;
            }
        }
        for bot in self.store.bots()? {
            let mut count = waiting.get(&bot.id).copied().unwrap_or(0);
            for c in self.store.conversations(&bot.id)? {
                count += self.store.questions(&c.id)?.len();
            }
            if count > 0 {
                lines.push(format!("- {}: {}.", bot.name, decisions(count)));
            }
        }
        if lines.len() > MOST_LINES {
            let more = lines.len() - MOST_LINES;
            lines.truncate(MOST_LINES);
            lines.push(format!("- and {more} more."));
        }
        Ok((!lines.is_empty()).then(|| format!("Your bots:\n{}", lines.join("\n"))))
    }
}

fn decisions(count: usize) -> String {
    match count {
        1 => "1 decision waits".to_owned(),
        many => format!("{many} decisions wait"),
    }
}
