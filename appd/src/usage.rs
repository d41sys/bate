//! What all bots used and cost, added up for the Usage page (`list_usage`): per day, bot, model
//! and what started the work. A day is a calendar day of this Mac's own time zone.

use crate::store::{Store, UsageBy, UsageSum};
use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan};
use serde_json::{Value, json};

/// The stretches of days the page shows.
pub const DAYS: [u64; 3] = [7, 30, 90];

/// Every time zone is a whole number of these away from any other, so none of them lies in two
/// days.
pub const QUARTER_HOUR_MS: u64 = 15 * 60 * 1000;

/// The last `days` days and this month beside the last one. `bot`: only what it used, but for
/// the list of the bots, which stays whole.
pub fn page(
    store: &Store,
    days: u64,
    bot: Option<&str>,
    now_ms: u64,
    zone: &TimeZone,
) -> rusqlite::Result<Value> {
    let at = Timestamp::from_millisecond(now_ms as i64).unwrap_or(Timestamp::UNIX_EPOCH);
    let today = at.to_zoned(zone.clone()).date();
    let begins = |date: Date| {
        let start = date.to_zoned(zone.clone());
        start.map_or(0, |s| s.timestamp().as_millisecond().max(0) as u64)
    };
    let before = |date: Date, days: u64| date.saturating_sub((days as i64).days());

    let starts: Vec<u64> = (0..days).rev().map(|n| begins(before(today, n))).collect();
    let from = starts[0];
    let end = u64::MAX >> 1;
    let mut per_day = vec![UsageSum::default(); starts.len()];
    for (quarter, sum) in store.usage_by(UsageBy::QuarterHour, bot, from, end)? {
        let at = quarter.parse().unwrap_or(0) * QUARTER_HOUR_MS;
        let day = starts.partition_point(|&start| start <= at).max(1) - 1;
        per_day[day].add(&sum);
    }
    let days: Vec<Value> = (starts.iter().zip(&per_day))
        .map(|(at, sum)| sum.named("at", json!(at)))
        .collect();
    let listed = |by, bot, name: &str| -> rusqlite::Result<Vec<Value>> {
        let all = store.usage_by(by, bot, from, end)?;
        Ok(all
            .iter()
            .map(|(key, s)| s.named(name, json!(key)))
            .collect())
    };

    let month = today.first_of_month();
    let last = before(month, 1).first_of_month();
    let (this_start, last_start) = (begins(month), begins(last));
    // This day and time in the last month, by the clock; of a shorter month the whole.
    let same_day = (last.with().day(today.day()).build())
        .and_then(|date| {
            date.to_datetime(at.to_zoned(zone.clone()).time())
                .to_zoned(zone.clone())
        })
        .map_or(this_start, |then| {
            then.timestamp().as_millisecond().max(0) as u64
        });
    let sum = |from, to| -> rusqlite::Result<Value> {
        let mut all = UsageSum::default();
        for (_, part) in store.usage_by(UsageBy::Bot, bot, from, to)? {
            all.add(&part);
        }
        Ok(all.value())
    };
    Ok(json!({
        "days": days,
        "bots": listed(UsageBy::Bot, None, "bot")?,
        "models": listed(UsageBy::Model, bot, "model")?,
        "starts": listed(UsageBy::Start, bot, "start")?,
        "month": sum(this_start, end)?,
        "lastMonth": sum(last_start, this_start)?,
        "lastMonthByNow": sum(last_start, same_day)?,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_follow_the_local_midnight_and_every_list_adds_up_to_the_days() {
        let home = std::env::temp_dir().join(format!("appd-usage-{}", crate::sys::random_hex(4)));
        std::fs::create_dir_all(&home).unwrap();
        let store = Store::open(&home.join("app.db")).unwrap();
        for bot in ["a", "b"] {
            store.create_bot(bot, bot, 1).unwrap();
        }
        let zone = TimeZone::get("America/New_York").unwrap();
        let at = |text: &str| -> u64 {
            let local: jiff::civil::DateTime = text.parse().unwrap();
            let at = local.to_zoned(zone.clone()).unwrap().timestamp();
            at.as_millisecond() as u64
        };
        let used = |input| proto::Tokens {
            input,
            cached: 1,
            cache_write: 0,
            output: 10,
        };
        for (bot, source, model, input, cost, when) in [
            ("a", "chat", "m", 1, Some(5), "2026-02-09T12:00"),
            // Before ten by the clock, and ten days and more after the month began by the hours.
            ("a", "chat", "m", 4, Some(3), "2026-02-10T09:30"),
            ("a", "chat", "m", 2, Some(7), "2026-02-20T12:00"),
            // The clocks went forward in the night to the 8th of March.
            ("a", "chat", "m", 100, Some(1_000), "2026-03-07T23:59"),
            ("a", "routine:r1", "m", 200, Some(2_000), "2026-03-08T00:00"),
            ("a", "routine:r2", "free", 300, Some(0), "2026-03-08T23:59"),
            ("b", "channel:slack", "odd", 400, None, "2026-03-09T00:00"),
        ] {
            store
                .add_token_event(bot, source, model, used(input), cost, at(when))
                .unwrap();
        }
        let now = at("2026-03-10T10:00");
        let read = |bot| page(&store, 7, bot, now, &zone).unwrap();
        let of = |list: &Value, field: &str| -> Vec<u64> {
            let all = list.as_array().unwrap().iter();
            all.map(|row| row[field].as_u64().unwrap()).collect()
        };
        let all = read(None);
        assert_eq!(all["days"][4]["at"], at("2026-03-08T00:00"));
        assert_eq!(of(&all["days"], "input"), [0, 0, 0, 100, 500, 400, 0]);
        assert_eq!(of(&all["days"], "micros"), [0, 0, 0, 1_000, 2_000, 0, 0]);
        assert_eq!(of(&all["days"], "unpriced"), [0, 0, 0, 0, 0, 1, 0]);
        for list in ["bots", "models", "starts"] {
            for (field, whole) in [("input", 1_000), ("micros", 3_000), ("unpriced", 1)] {
                let sum: u64 = of(&all[list], field).iter().sum();
                assert_eq!(sum, whole, "{list} {field}");
            }
        }
        // What costs most is first, and what has no known price says so.
        assert_eq!(all["models"][0]["model"], "m");
        let routines = (all["starts"].as_array().unwrap().iter())
            .find(|row| row["start"] == "routine")
            .unwrap();
        assert_eq!(routines["input"], 500);
        assert_eq!(all["month"]["micros"], 3_000);
        assert_eq!(all["lastMonth"]["micros"], 15);
        assert_eq!(all["lastMonthByNow"]["micros"], 8);

        let one = read(Some("b"));
        assert_eq!(of(&one["days"], "input"), [0, 0, 0, 0, 0, 400, 0]);
        assert_eq!(one["bots"], all["bots"]);
        assert_eq!(one["models"].as_array().unwrap().len(), 1);
        assert_eq!(one["lastMonth"]["input"], 0);
        drop(store);
        let _ = std::fs::remove_dir_all(home);
    }
}
