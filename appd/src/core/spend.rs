//! What a routine's runs use, what a month of them comes to, and the limit each routine has of
//! its own in tokens per day, beside the bot's limits.

use super::*;
use crate::store::RunOf;
use proto::routines::{CapWord, REASON_ROUTINE_LIMIT, RoutineCost, TokenCap};

/// The default limit is never below this many tokens a day.
const MIN_DEFAULT: u64 = 200_000;
/// Finished runs before the default limit is worked out.
const DEFAULT_RUNS: usize = 3;
/// The newest finished runs an average is over.
const AVERAGED: usize = 10;
pub(super) const DAY_MS: u64 = 24 * 60 * 60_000;
const MONTH_MS: u64 = 30 * DAY_MS;

/// What the newest finished runs used.
#[derive(Default)]
struct Averaged {
    runs: u64,
    tokens: u64,
    /// `None`: a price among them is not known.
    micros: Option<u64>,
}

/// A run that got to its end and said what it used.
fn finished(run: &RoutineRun) -> Option<u64> {
    if !matches!(run.outcome, RunOutcome::Done | RunOutcome::Silent) {
        return None;
    }
    run.tokens.map(|t| t.total()).filter(|&t| t > 0)
}

fn averaged(runs: &[RoutineRun]) -> Averaged {
    let mut a = Averaged {
        micros: Some(0),
        ..Averaged::default()
    };
    for (run, tokens) in runs
        .iter()
        .filter_map(|r| Some((r, finished(r)?)))
        .take(AVERAGED)
    {
        a.runs += 1;
        a.tokens = a.tokens.saturating_add(tokens);
        a.micros = (a.micros.zip(run.cost_micros))
            .filter(|_| !run.unpriced)
            .map(|(sum, cost)| sum.saturating_add(cost));
    }
    a
}

/// How many runs a day the routine may well have. `None`: it starts on an event and has no
/// earlier day to tell how often that happens.
fn runs_a_day(r: &Routine, runs: &[RoutineRun]) -> Option<u64> {
    let scheduled = if let Some(s) = &r.schedule {
        Some(match s.frequency {
            Frequency::Minutes => 1440u64.div_ceil(u64::from(s.interval.max(1))),
            Frequency::Hourly => 24u64.div_ceil(u64::from(s.interval.max(1))),
            _ => 1,
        })
    } else {
        (r.watch.as_ref()).map(|w| 1440u64.div_ceil(u64::from(w.every.max(1))))
    };
    if !(r.webhook || r.chat || r.after.is_some() || r.folder.is_some()) {
        return Some(scheduled.unwrap_or(1));
    }
    // As on its busiest earlier day. Today is left out, so that a routine that goes wrong does
    // not raise its own limit.
    let zone = TimeZone::system();
    let today = tokens::days(now_ms(), &zone).0;
    let mut days: HashMap<String, u64> = HashMap::new();
    for run in runs.iter().filter(|r| finished(r).is_some()) {
        let day = tokens::days(run.at_ms, &zone).0;
        if day != today {
            *days.entry(day).or_default() += 1;
        }
    }
    let busiest = days.into_values().max()?;
    Some(busiest.max(scheduled.unwrap_or(0)))
}

/// The default limit of `r`; `None` until it has finished enough runs.
fn default_limit(r: &Routine, runs: &[RoutineRun]) -> Option<u64> {
    let a = averaged(runs);
    if a.runs < DEFAULT_RUNS as u64 {
        return None;
    }
    let limit = (a.tokens / a.runs)
        .saturating_mul(10)
        .saturating_mul(runs_a_day(r, runs)?);
    Some(limit.clamp(MIN_DEFAULT, tokens::MAX_LIMIT))
}

/// The limit that holds for `r` today.
fn limit_of(r: &Routine, runs: &[RoutineRun]) -> Option<u64> {
    match r.token_limit {
        Some(TokenCap::Tokens(n)) => Some(n),
        Some(TokenCap::Word(CapWord::None)) => None,
        Some(TokenCap::Word(CapWord::Default)) | None => default_limit(r, runs),
    }
}

/// `n` to two digits: an estimate says no more.
fn two_digits(n: u64) -> u64 {
    if n < 100 {
        return n;
    }
    let unit = 10u64.pow(n.ilog10() - 1);
    (n.saturating_add(unit / 2) / unit).saturating_mul(unit)
}

/// The runs the schedule of `r` has in a month of 30 days, as a fraction (a yearly routine has
/// a twelfth of one); none for a routine with no schedule or one that runs once.
fn runs_in_a_month(r: &Routine) -> Option<(u64, u64)> {
    let s = r.schedule.as_ref()?;
    let interval = u64::from(s.interval.max(1));
    let runs = match s.frequency {
        Frequency::Once => return None,
        Frequency::Monthly => return Some((1, interval)),
        Frequency::Yearly => return Some((1, 12 * interval)),
        Frequency::Minutes => 30 * 1440 / interval,
        Frequency::Hourly => 30 * 24 / interval,
        _ => {
            let now = now_ms();
            let slots = schedule::Slots::new(s, r.anchor.as_deref()?).ok()?;
            u64::from(slots.catch_up_detail(now, now + MONTH_MS)?.count)
        }
    };
    // Outside its active hours nothing starts it.
    let open = r.active_hours.as_ref().and_then(|h| {
        let of = |text: &str| {
            let (h, m) = text.split_once(':')?;
            Some(h.parse::<i64>().ok()? * 60 + m.parse::<i64>().ok()?)
        };
        Some((of(&h.end)? - of(&h.start)?).rem_euclid(1440) as u64)
    });
    let often = matches!(s.frequency, Frequency::Minutes | Frequency::Hourly);
    let runs = match open.filter(|_| often) {
        Some(minutes) => runs * minutes / 1440,
        None => runs,
    };
    Some((runs, 1))
}

/// Whether a device on the network may save `new` over the limit `old` had: it may lower a
/// limit, but not raise or remove it. `holds` is what held before.
pub(super) fn device_may_limit(old: Option<TokenCap>, holds: Option<u64>, new: TokenCap) -> bool {
    let old = old.unwrap_or(TokenCap::Word(CapWord::Default));
    if old == new {
        return true;
    }
    match new {
        TokenCap::Word(CapWord::None) => false,
        // The person's own number is not given up for a default that grows with the runs.
        TokenCap::Word(CapWord::Default) => matches!(old, TokenCap::Word(_)),
        TokenCap::Tokens(n) => match old {
            TokenCap::Word(CapWord::None) => true,
            // Before the default is known, no number above its floor is sure to be lower.
            _ => n <= holds.unwrap_or(MIN_DEFAULT),
        },
    }
}

impl Core {
    /// The routine run the running turn of `bot` works for: its own, or the one a message it
    /// answers, or goes on from, was sent in.
    pub(super) fn routine_run_of(&self, bot: &str) -> Option<RunOf> {
        let r = self.engines.get(bot)?;
        if let Some(at) = &r.routine {
            return Some(RunOf {
                bot: bot.to_owned(),
                routine: at.routine.clone(),
                run: at.run.clone(),
            });
        }
        let seq = self.working_mail(bot).or(r.answer_of)?;
        self.store.mail_run(seq).unwrap_or_else(|e| {
            log!("message {seq} not read: {e}");
            None
        })
    }

    /// Counts one model request into the run `of` and into what its routine used today.
    /// `used`: none when the server did not say; `cost`: none when the price is not known.
    pub(super) fn count_for_run(&self, of: &RunOf, used: Option<proto::Tokens>, cost: Option<u64>) {
        if let Some(used) = used {
            let day = tokens::days(now_ms(), &TimeZone::system()).0;
            if let Err(e) = self
                .store
                .add_routine_usage(&of.bot, &of.routine, &day, used.total())
            {
                log!("bot {}: routine tokens not counted: {e}", of.bot);
            }
        }
        let Ok(Some(mut run)) = self.store.run(&of.bot, &of.routine, &of.run) else {
            return;
        };
        if let Some(used) = used {
            *run.tokens.get_or_insert_default() += used;
        }
        match cost {
            Some(cost) => *run.cost_micros.get_or_insert_default() += cost,
            None => run.unpriced = true,
        }
        if let Err(e) = self.store.end_run(&of.bot, &of.routine, &run) {
            log!("bot {}: routine tokens not counted: {e}", of.bot);
        }
    }

    /// Why `r` may not make a model request now: it used its own limit for today. With the
    /// limit itself.
    pub(super) fn routine_limit_stop(&self, bot: &str, r: &Routine) -> Option<(u64, String)> {
        let day = tokens::days(now_ms(), &TimeZone::system()).0;
        let limit = self.routine_over(bot, r, &day)?;
        let why = format!(
            "this routine used its token limit of {limit} for today; it counts again from midnight, and the limit is in the routine, under Edit"
        );
        Some((limit, why))
    }

    /// The limit `r` has now, if what it used on `day` reached it.
    pub(super) fn routine_over(&self, bot: &str, r: &Routine, day: &str) -> Option<u64> {
        let id = r.id.as_deref()?;
        let used = self.store.routine_used(bot, id, day).unwrap_or_else(|e| {
            log!("bot {bot}: routine {id}: tokens used not read: {e}");
            0
        });
        // Nothing used is under any limit: the past runs are not read for it.
        if used == 0 {
            return None;
        }
        let limit = limit_of(r, &self.store.runs(bot, id).unwrap_or_default())?;
        (used >= limit).then_some(limit)
    }

    fn routine_of(&self, of: &RunOf) -> Option<Routine> {
        (self.store.routines_without_tokens(&of.bot).ok()?)
            .into_iter()
            .find(|r| r.id.as_deref() == Some(&*of.routine))
    }

    /// Tells the person, once a day, when what was just counted put the routine at its limit:
    /// an installed agent reports once, at the end, and a run's last request asks for no other.
    pub(super) fn tell_if_routine_spent(&mut self, of: &RunOf) {
        let spent = self
            .routine_of(of)
            .and_then(|r| self.routine_limit_stop(&of.bot, &r));
        if let Some((limit, _)) = spent {
            self.tell_of_routine_limit(&of.bot, &of.routine, limit);
        }
    }

    /// Why the turn of `bot` may not make a model request: the routine it works for is at its
    /// limit. The run is marked, and the person told once a day.
    pub(super) fn refuse_for_routine_limit(&mut self, bot: &str) -> Option<String> {
        let of = self.routine_run_of(bot)?;
        let r = self.routine_of(&of)?;
        let (limit, why) = self.routine_limit_stop(&of.bot, &r)?;
        if let Ok(Some(mut run)) = self.store.run(&of.bot, &of.routine, &of.run)
            && run.in_flight()
        {
            run.reason = Some(REASON_ROUTINE_LIMIT.to_owned());
            if let Err(e) = self.store.end_run(&of.bot, &of.routine, &run) {
                log!("bot {}: routine {} not stored: {e}", of.bot, of.routine);
            }
        }
        self.tell_of_routine_limit(&of.bot, &of.routine, limit);
        Some(why)
    }

    /// What the runs of `r` use, for the window.
    pub(super) fn routine_cost(&self, bot: &str, r: &Routine) -> Option<RoutineCost> {
        let id = r.id.as_deref()?;
        let runs = self.store.runs(bot, id).ok()?;
        let day = tokens::days(now_ms(), &TimeZone::system()).0;
        let today = self.store.routine_used(bot, id, &day).ok()?;
        let a = averaged(&runs);
        // Nothing charged per request shows tokens only, as a price that is not known does.
        let micros = a.micros.filter(|&m| m > 0);
        let money = |tokens: u64| {
            let micros = u128::from(micros?) * u128::from(tokens);
            u64::try_from(micros.div_ceil(u128::from(a.tokens.max(1)))).ok()
        };
        let per_run = (a.runs > 0).then(|| a.tokens / a.runs);
        let month_runs = runs_in_a_month(r).filter(|&(n, _)| n > 0);
        let month = per_run
            .zip(month_runs)
            .map(|(tokens, (n, of))| two_digits(tokens.saturating_mul(n) / of));
        let limit = limit_of(r, &runs);
        let cost = RoutineCost {
            per_run,
            per_run_micros: per_run.and_then(money),
            month,
            month_micros: month.and_then(money).map(two_digits),
            limit,
            limit_micros: limit.and_then(money),
            today,
        };
        (cost != RoutineCost::default()).then_some(cost)
    }

    /// Whether a device may save the limit `new` has over the one `old` had, if it says one.
    pub(super) fn device_limit_allowed(
        &self,
        bot: &str,
        old: Option<&Routine>,
        new: &Routine,
    ) -> bool {
        let Some(cap) = new.token_limit else {
            return true;
        };
        let runs = old
            .and_then(|o| o.id.as_deref())
            .and_then(|id| self.store.runs(bot, id).ok())
            .unwrap_or_default();
        device_may_limit(
            old.and_then(|o| o.token_limit),
            old.and_then(|o| limit_of(o, &runs)),
            cap,
        )
    }

    /// The number a device's save of `new` keeps as the routine's limit: `old` was on the
    /// default, and what the device changed would give a higher one, or none.
    pub(super) fn device_limit_kept(
        &self,
        bot: &str,
        old: &Routine,
        new: &Routine,
    ) -> Option<TokenCap> {
        let default =
            |cap: Option<TokenCap>| matches!(cap, None | Some(TokenCap::Word(CapWord::Default)));
        if !default(old.token_limit) || !default(new.token_limit) {
            return None;
        }
        let runs = self.store.runs(bot, old.id.as_deref()?).ok()?;
        let holds = default_limit(old, &runs)?;
        default_limit(new, &runs)
            .is_none_or(|d| d > holds)
            .then_some(TokenCap::Tokens(holds))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_estimate_has_two_digits() {
        assert_eq!(
            [7, 99, 104, 155, 18_840_000, 1_249_999].map(two_digits),
            [7, 99, 100, 160, 19_000_000, 1_200_000]
        );
    }

    #[test]
    fn a_device_may_lower_a_limit_and_never_raise_or_remove_it() {
        let n = TokenCap::Tokens;
        let default = TokenCap::Word(CapWord::Default);
        let none = TokenCap::Word(CapWord::None);
        let may = device_may_limit;
        assert!(may(Some(n(500)), Some(500), n(400)));
        assert!(!may(Some(n(500)), Some(500), n(501)));
        assert!(!may(Some(n(500)), Some(500), none));
        assert!(!may(Some(n(500_000)), Some(500_000), default));
        assert!(may(Some(none), None, n(u64::MAX)));
        assert!(may(Some(none), None, none));
        assert!(may(None, None, default));
        assert!(may(None, None, n(MIN_DEFAULT)));
        assert!(!may(None, None, n(MIN_DEFAULT + 1)));
        assert!(!may(None, Some(900_000), none));
    }
}
