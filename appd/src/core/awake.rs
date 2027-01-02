//! Keeping the Mac from idle sleep while a bot works or a routine is due soon, when the person
//! asked for it, and saying when its settings will probably have it asleep at a routine's run.

use super::*;
use crate::power;

/// A routine due within this counts as due soon.
const SOON_MS: u64 = 30 * 60_000;
/// How old the last look at the power source, and at the sleep settings, may be.
const SOURCE_FOR: Duration = Duration::from_secs(2);
const SETTINGS_FOR: Duration = Duration::from_secs(60);

/// One that runs again so soon holds the Mac only while it works: held for the next time, it
/// would never be let go.
fn every_half_hour_or_less(r: &Routine) -> bool {
    r.watch.as_ref().is_some_and(|w| w.every <= 30)
        || (r.schedule.as_ref())
            .is_some_and(|s| s.frequency == Frequency::Minutes && s.interval <= 30)
}

/// An answer of `routine_held`: when it was made, the time ahead it was about, and the answer.
pub(super) struct Held {
    pub(super) made_at: u64,
    pub(super) ahead: Option<u64>,
    pub(super) held: bool,
}

/// What the person chose, what is held, and what the Mac last said.
#[derive(Default)]
pub(super) struct Awake {
    enabled: bool,
    on_battery: bool,
    held: Option<power::Hold>,
    /// macOS refused the last hold asked for.
    refused: bool,
    battery: Option<(Instant, bool)>,
    idle: power::IdleSleep,
    idle_read: Option<Instant>,
}

impl Awake {
    pub(super) fn new(store: &Store) -> Awake {
        let (enabled, on_battery) = store.keep_awake().unwrap_or_else(|e| {
            log!("keep-awake setting not read: {e}");
            Default::default()
        });
        Awake {
            enabled,
            on_battery,
            ..Awake::default()
        }
    }

    fn battery(&mut self) -> bool {
        match self.battery {
            Some((at, battery)) if at.elapsed() < SOURCE_FOR => battery,
            _ => {
                let battery = power::on_battery();
                self.battery = Some((Instant::now(), battery));
                battery
            }
        }
    }
}

impl Core {
    /// Takes or releases the hold, as things stand. Returns the longest the core may wait
    /// before it looks again: the power source and the clock send no message.
    pub(super) fn keep_awake(&mut self) -> Duration {
        let need = self.awake.enabled
            && (self.awake.on_battery || !self.awake.battery())
            && (self.a_bot_works() || self.a_routine_is_soon());
        let held = self.awake.held.is_some();
        if need != held {
            self.awake.held = match need {
                // Refused, it is asked again at the next look; said once.
                true => power::Hold::new()
                    .map_err(|e| {
                        if !self.awake.refused {
                            log!("the Mac is not kept awake: {e}");
                        }
                        self.awake.refused = true;
                    })
                    .ok(),
                false => None,
            };
            self.awake.refused &= need && self.awake.held.is_none();
            if held != self.awake.held.is_some() {
                self.broadcast(&json!({"type": "awake_changed"}));
            }
        }
        match self.awake.enabled {
            true => TICK,
            false => Duration::MAX,
        }
    }

    /// A turn that waits for the person's answer is not work: it may wait all night.
    fn a_bot_works(&self) -> bool {
        !self.starting.is_empty()
            || (self.holds.values()).any(|h| matches!(h.stage, Stage::Running(_)))
            || self.engines.iter().any(|(bot, r)| {
                (self.occupied(bot) || r.compacting > 0 || Self::asks_rows(r))
                    && !self.store.has_questions(bot).unwrap_or(false)
            })
    }

    fn a_routine_is_soon(&self) -> bool {
        let soon = now_ms() + SOON_MS;
        let all = self.store.all_routines().unwrap_or_else(|e| {
            log!("routines not read: {e}");
            Vec::new()
        });
        all.iter().any(|(bot, r)| {
            r.next_run_ms.is_some_and(|at| {
                r.enabled
                    && at <= soon
                    && !every_half_hour_or_less(r)
                    && r.until_ms.is_none_or(|until| at < until)
                    && !self.is_paused(bot)
                    && !self.routine_held(bot, r, at.max(now_ms()))
            })
        })
    }

    pub(super) fn awake_state(&self) -> Value {
        json!({"enabled": self.awake.enabled, "onBattery": self.awake.on_battery,
            "holding": self.awake.held.is_some()})
    }

    pub(super) fn set_awake(&mut self, f: &Value) -> Result<Value, Refusal> {
        let flag = |field: &str| {
            f.get(field)
                .and_then(Value::as_bool)
                .ok_or_else(|| bad(format!("`{field}` must be true or false")))
        };
        let (enabled, on_battery) = (flag("enabled")?, flag("onBattery")?);
        self.store
            .set_keep_awake(enabled, on_battery)
            .map_err(internal)?;
        (self.awake.enabled, self.awake.on_battery) = (enabled, on_battery);
        self.keep_awake();
        self.broadcast(&json!({"type": "awake_changed"}));
        Ok(self.awake_state())
    }

    /// Reads the Mac's sleep settings again, on a thread of its own, if the last look is old.
    pub(super) fn look_at_sleep_settings(&mut self) {
        let read = self.awake.idle_read;
        if read.is_some_and(|at| at.elapsed() < SETTINGS_FOR) {
            return;
        }
        self.awake.idle_read = Some(Instant::now());
        let tx = self.tx.clone();
        thread::spawn(move || {
            let _ = tx.send(Msg::SleepSettings(power::idle_sleep()));
        });
    }

    pub(super) fn on_sleep_settings(&mut self, idle: power::IdleSleep) {
        if idle == self.awake.idle {
            return;
        }
        self.awake.idle = idle;
        self.broadcast(&json!({"type": "awake_changed"}));
    }

    /// The minutes after which the Mac sleeps with nobody at it, when that will probably have it
    /// asleep at `next`: the run is further off than that, and than any hold that would start
    /// before it.
    pub(super) fn sleeps_before(&self, bot: &str, r: &Routine, next: u64) -> Option<u32> {
        let battery = power::on_battery();
        let minutes = if battery {
            self.awake.idle.battery
        } else {
            self.awake.idle.power
        };
        let minutes = minutes.filter(|&m| m > 0)?;
        let held = self.awake.enabled && (self.awake.on_battery || !battery);
        let ahead = held
            && !every_half_hour_or_less(r)
            && !self.is_paused(bot)
            && !self.routine_held(bot, r, next);
        let lead = if ahead { SOON_MS } else { 0 };
        (next > now_ms() + u64::from(minutes) * 60_000 + lead).then_some(minutes)
    }
}
