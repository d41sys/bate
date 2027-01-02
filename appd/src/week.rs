//! The page Week ahead (`list_week`): every routine of every bot at the times it runs in the next
//! seven days, each on a calendar day of this Mac's own time zone.

use crate::schedule::{self, Slots};
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan};
use proto::routines::{Frequency, Routine};
use serde_json::{Value, json};

const DAYS: i64 = 7;
/// A routine that runs more often in a day than this has one line for the day.
const FEW: usize = 4;
/// The most lines one answer holds.
pub const MAX_LINES: usize = 1000;

/// A routine and what its bot's state makes of it.
pub struct Planned {
    pub bot: String,
    pub routine: Routine,
    /// Nothing starts it: it is off, or its bot is paused.
    pub paused: bool,
    /// The next run while it is held back after failures.
    pub held_until_ms: Option<u64>,
}

/// The days from the one of `now_ms`, and the routines that wait for something else than a time.
pub fn page(all: &[Planned], now_ms: u64, zone: &TimeZone, max: usize) -> Value {
    let now = Timestamp::from_millisecond(now_ms as i64).unwrap_or(Timestamp::UNIX_EPOCH);
    let today = now.to_zoned(zone.clone()).date();
    // The first moment of each day, and that of the day after the last.
    let starts: Vec<u64> = (0..=DAYS)
        .map(|n| {
            let start = today.saturating_add(n.days()).to_zoned(zone.clone());
            start.map_or(0, |s| s.timestamp().as_millisecond().max(0) as u64)
        })
        .collect();
    let end = starts[DAYS as usize];
    let mut days: Vec<Vec<(u64, Value)>> = vec![Vec::new(); DAYS as usize];
    let mut waiting = Vec::new();
    let (mut lines, mut more) = (0, false);
    for planned in all {
        let routine = &planned.routine;
        let named = |of: Value| {
            let mut line = json!({"bot": planned.bot, "routine": routine.id,
                "name": routine.name, "paused": planned.paused});
            for (key, value) in of.as_object().into_iter().flatten() {
                line[key] = value.clone();
            }
            line
        };
        if routine.schedule.is_none() {
            let on = match routine {
                r if r.after.is_some() => "bot",
                r if r.watch.is_some() => "watch",
                r if r.webhook => "webhook",
                _ => "chat",
            };
            let after = routine.after.as_ref().map(|after| &after.bot);
            waiting.push(named(json!({"on": on, "after": after})));
            continue;
        }
        let runs = runs(planned, now_ms, end);
        let mut from = 0;
        for (day, start) in starts[1..].iter().enumerate() {
            let to = from + runs[from..].partition_point(|(at, _)| at < start);
            let of_day = &runs[from..to];
            from = to;
            let at = |(at, _): &(u64, bool)| named(json!({"atMs": at}));
            let many = of_day.iter().filter(|(_, runs)| *runs).count() > FEW;
            // Hours that go past midnight are two stretches of a day, with nothing between them.
            let shown: Vec<Value> = (of_day.split(|(_, runs)| !runs))
                .flat_map(|stretch| match stretch {
                    [first, .., last] if many => vec![named(json!({
                        "atMs": first.0, "lastMs": last.0, "times": stretch.len(),
                        "everyMin": every_min(routine),
                    }))],
                    few => few.iter().map(at).collect(),
                })
                .collect();
            for line in shown {
                if lines == max {
                    more = true;
                    break;
                }
                lines += 1;
                days[day].push((line["atMs"].as_u64().unwrap_or(0), line));
            }
        }
    }
    let days: Vec<Value> = (starts.iter().zip(&mut days))
        .map(|(start, lines)| {
            lines.sort_by_key(|(at, _)| *at);
            let lines: Vec<&Value> = lines.iter().map(|(_, line)| line).collect();
            json!({"at": start, "lines": lines})
        })
        .collect();
    json!({"days": days, "waiting": waiting, "more": more})
}

/// The minutes between two runs, of a routine that counts them.
fn every_min(routine: &Routine) -> Option<u32> {
    let schedule = routine.schedule.as_ref()?;
    match schedule.frequency {
        Frequency::Minutes => Some(schedule.interval),
        Frequency::Hourly => Some(schedule.interval * 60),
        _ => None,
    }
}

/// When the routine's times are after `now_ms` and before `end`, oldest first, and whether it runs
/// then: not outside the hours it may run in. None is after the day it ends on, or before what
/// holds it back is over.
fn runs(planned: &Planned, now_ms: u64, end: u64) -> Vec<(u64, bool)> {
    let routine = &planned.routine;
    let (Some(schedule), Some(anchor)) = (&routine.schedule, &routine.anchor) else {
        return Vec::new();
    };
    let Ok(slots) = Slots::new(schedule, anchor) else {
        return Vec::new();
    };
    let end = end.min(routine.until_ms.unwrap_or(end));
    let held = planned.held_until_ms.unwrap_or(0);
    let hours = routine.active_hours.as_ref();
    let next = |at: &u64| slots.next_after(*at);
    std::iter::successors(next(&now_ms.max(held.saturating_sub(1))), next)
        .take_while(|at| *at < end)
        .map(|at| {
            let open = |h| schedule::now_in_active_hours(Some(schedule), h, at);
            (at, hours.is_none_or(open))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn planned(name: &str, more: Value) -> Planned {
        let mut of = json!({"id": name, "name": name, "prompt": "p", "enabled": true,
            "anchor": "2026-03-01"});
        for (key, value) in more.as_object().unwrap() {
            of[key] = value.clone();
        }
        Planned {
            bot: "b1".into(),
            paused: of["enabled"] == false,
            routine: serde_json::from_value(of).unwrap(),
            held_until_ms: None,
        }
    }

    #[test]
    fn each_routine_stands_on_its_days_at_the_local_time_also_over_a_change_of_the_clock() {
        let zone = TimeZone::get("America/New_York").unwrap();
        let at = |text: &str| -> u64 {
            let local: jiff::civil::DateTime = text.parse().unwrap();
            let at = local.to_zoned(zone.clone()).unwrap().timestamp();
            at.as_millisecond() as u64
        };
        let here = |more: Value| {
            let mut schedule = json!({"timezone": "America/New_York", "interval": 1});
            for (key, value) in more.as_object().unwrap() {
                schedule[key] = value.clone();
            }
            json!({ "schedule": schedule })
        };
        let daily = here(json!({"frequency": "daily", "time": "08:00"}));
        let mut off = daily.clone();
        off["enabled"] = json!(false);
        let mut ends = daily.clone();
        ends["untilMs"] = json!(at("2026-03-08T00:00"));
        let mut held = planned("held", daily.clone());
        held.held_until_ms = Some(at("2026-03-11T08:00"));
        let mut by_day = here(json!({"frequency": "minutes", "interval": 5, "time": "00:00"}));
        by_day["activeHours"] = json!({"start": "09:00", "end": "17:00"});
        let mut night = by_day.clone();
        night["activeHours"] = json!({"start": "22:00", "end": "02:00"});
        let all = [
            planned("night", night),
            planned("daily", daily),
            planned("off", off),
            planned("ends", ends),
            held,
            planned(
                "weekly",
                here(json!({"frequency": "weekly", "time": "18:30", "daysOfWeek": ["mon"]})),
            ),
            planned(
                "monthly",
                here(json!({"frequency": "monthly", "time": "06:00", "monthDay": 12})),
            ),
            planned("often", by_day),
            planned(
                "paris",
                json!({"schedule": {"timezone": "Europe/Paris", "interval": 1,
                    "frequency": "daily", "time": "08:00"}}),
            ),
            planned("hook", json!({"webhook": true})),
            planned("next", json!({"after": {"bot": "b2", "outcome": "done"}})),
        ];
        // Saturday; the clocks go forward in the night to Sunday.
        let now = at("2026-03-07T07:00");
        let week = page(&all, now, &zone, MAX_LINES);
        let of = |name: &str| -> Vec<(usize, u64)> {
            (week["days"].as_array().unwrap().iter().enumerate())
                .flat_map(|(day, d)| {
                    let lines = d["lines"].as_array().unwrap().iter();
                    lines
                        .filter(|line| line["name"] == name)
                        .map(move |line| (day, line["atMs"].as_u64().unwrap()))
                })
                .collect()
        };
        let days = week["days"].as_array().unwrap();
        assert_eq!(days.len(), 7);
        assert_eq!(days[1]["at"], at("2026-03-08T00:00"));
        assert_eq!(days[2]["at"], at("2026-03-09T00:00"));
        let eight: Vec<(usize, u64)> = (7..14)
            .map(|d| at(&format!("2026-03-{d:02}T08:00")))
            .enumerate()
            .collect();
        assert_eq!(of("daily"), eight);
        assert_eq!(of("off"), eight);
        assert_eq!(of("ends"), eight[..1]);
        assert_eq!(of("held"), eight[4..]);
        assert_eq!(of("weekly"), [(2, at("2026-03-09T18:30"))]);
        assert_eq!(of("monthly"), [(5, at("2026-03-12T06:00"))]);
        // Six hours ahead on the Saturday, five once the clocks here have changed.
        assert_eq!(of("paris")[0], (1, at("2026-03-08T03:00")));
        let often = days[0]["lines"].as_array().unwrap();
        let often = often.iter().find(|line| line["name"] == "often").unwrap();
        assert_eq!(
            (&often["times"], &often["everyMin"]),
            (&json!(96), &json!(5))
        );
        assert_eq!(often["atMs"], at("2026-03-07T09:00"));
        assert_eq!(often["lastMs"], at("2026-03-07T16:55"));
        assert_eq!(of("often").len(), 7);
        // Past midnight, and again in the evening.
        let night = days[3]["lines"].as_array().unwrap().iter();
        let night: Vec<(u64, u64)> = night
            .filter(|line| line["name"] == "night")
            .map(|line| {
                (
                    line["atMs"].as_u64().unwrap(),
                    line["lastMs"].as_u64().unwrap(),
                )
            })
            .collect();
        let tuesday = |clock: &str| at(&format!("2026-03-10T{clock}"));
        let wanted = [("00:00", "01:55"), ("22:00", "23:55")];
        assert_eq!(night, wanted.map(|(from, to)| (tuesday(from), tuesday(to))));
        let off = days[0]["lines"].as_array().unwrap();
        assert!(
            off.iter()
                .any(|l| l["name"] == "off" && l["paused"] == true)
        );
        let waiting: Vec<&Value> = (week["waiting"].as_array().unwrap().iter())
            .map(|line| &line["on"])
            .collect();
        assert_eq!(waiting, ["webhook", "bot"]);

        let few = page(&all, now, &zone, 3);
        let lines = few["days"].as_array().unwrap().iter();
        let lines: usize = lines.map(|d| d["lines"].as_array().unwrap().len()).sum();
        assert_eq!((lines, &few["more"]), (3, &json!(true)));
    }
}
