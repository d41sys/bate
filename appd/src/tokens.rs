//! The tokens a bot's model requests use, and the limit that stops a bot that used its share.
//! A day is a calendar day of this Mac's own time zone, so the count starts again at local
//! midnight, and a month's at the first.

use crate::store::TokenLimit;
use jiff::Timestamp;
use jiff::tz::TimeZone;

/// The largest limit a bot may be given.
pub const MAX_LIMIT: u64 = 1_000_000_000_000;

/// What a bot may cost a day unless the person changes it, in cents of a dollar.
pub const DEFAULT_DAILY_SPEND_CENTS: u64 = 200;

/// The largest spend limit a bot may be given, in cents.
pub const MAX_SPEND_CENTS: u64 = 1_000_000;

/// Soft-warning threshold for a bot's daily `Token limit` (80%).
pub const DAILY_WARNING_PCT: u64 = 80;

/// Soft warning emitted once per local day when a bot reaches `>= 80%` of its daily `Token limit`.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DailyWarning {
    pub kind: &'static str,
    pub used: u64,
    pub limit: u64,
    pub percent: u64,
    pub message: String,
}

/// Returns a soft warning when `limit.day` is configured (`> 0`) and `day_used` has reached at
/// least 80%. Uses `u128` multiplication so large token counts never overflow.
pub fn daily_warning(limit: &TokenLimit, day_used: u64) -> Option<DailyWarning> {
    let max = limit.day.filter(|&m| m > 0)?;
    if u128::from(day_used) * 100 < u128::from(max) * u128::from(DAILY_WARNING_PCT) {
        return None;
    }
    let percent = ((u128::from(day_used) * 100) / u128::from(max)).min(u128::from(u64::MAX)) as u64;
    let message =
        format!("Token limit warning: {day_used} of {max} daily tokens used ({percent}%).");
    Some(DailyWarning {
        kind: "token_limit_warning",
        used: day_used,
        limit: max,
        percent,
        message,
    })
}

/// Percentage of input tokens served from cache (`0.0..=100.0`), rounded to one decimal place.
/// `input` includes `cached`; returns `0.0` when both are zero.
pub fn cache_hit_pct(input: u64, cached: u64) -> f64 {
    let denom = input.max(cached);
    if denom == 0 {
        return 0.0;
    }
    let hit = cached.min(denom);
    let tenths = ((u128::from(hit) * 1000) + u128::from(denom / 2)) / u128::from(denom);
    (tenths as f64) / 10.0
}

/// Millionths of a dollar as cents, rounded up: what cost something is never shown as nothing.
pub fn cents(micros: u64) -> u64 {
    micros.div_ceil(10_000)
}

/// Formats USD cents (e.g., `200` -> `"$2.00"`).
pub fn format_cents(cents: u64) -> String {
    format!("${}.{:02}", cents / 100, cents % 100)
}

/// Today's date and the first of this month, as `YYYY-MM-DD`, at `now_ms` in `zone`.
pub fn days(now_ms: u64, zone: &TimeZone) -> (String, String) {
    let at = Timestamp::from_millisecond(now_ms as i64).unwrap_or(Timestamp::UNIX_EPOCH);
    let today = at.to_zoned(zone.clone()).date();
    (today.to_string(), today.first_of_month().to_string())
}

/// Unix milliseconds of the local midnight the day at `now_ms` began with.
pub fn midnight(now_ms: u64, zone: &TimeZone) -> u64 {
    let at = Timestamp::from_millisecond(now_ms as i64).unwrap_or(Timestamp::UNIX_EPOCH);
    let start = at.to_zoned(zone.clone()).start_of_day();
    start.map_or(now_ms, |s| s.timestamp().as_millisecond().max(0) as u64)
}

/// Why a bot may not make a model request when it used `day` tokens today and `month` this
/// month; `None` when it may. A sentence without its capital and full stop: it follows "the
/// turn stopped:".
pub fn reached(limit: &TokenLimit, day: u64, month: u64) -> Option<String> {
    if let Some(max) = limit.day.filter(|max| day >= *max) {
        return Some(format!(
            "the bot used its limit of {max} tokens for today; it counts again from midnight"
        ));
    }
    let max = limit.month.filter(|max| month >= *max)?;
    Some(format!(
        "the bot used its limit of {max} tokens for this month; it counts again on the 1st"
    ))
}

/// Why a bot whose requests cost `micros` millionths of a dollar today may not make another;
/// `None` when it may. As [`reached`].
pub fn spend_reached(limit: &TokenLimit, micros: u64) -> Option<String> {
    let max = limit.daily_spend_cents?;
    (micros >= max.saturating_mul(10_000)).then(|| {
        format!(
            "the bot reached its spend limit of {} for today; it counts again from midnight, and the limit is in the bot's Settings, under Tokens",
            format_cents(max)
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const AUCKLAND_NEW_YEAR_EVE: u64 = 1_767_182_400_000; // 2025-12-31T12:00:00Z, already the 1st in Auckland

    #[test]
    fn a_day_and_a_month_begin_at_the_local_midnight_and_the_local_first() {
        let auckland = TimeZone::get("Pacific/Auckland").unwrap();
        let utc = TimeZone::UTC;
        assert_eq!(
            days(AUCKLAND_NEW_YEAR_EVE, &utc),
            ("2025-12-31".into(), "2025-12-01".into())
        );
        assert_eq!(
            days(AUCKLAND_NEW_YEAR_EVE, &auckland),
            ("2026-01-01".into(), "2026-01-01".into())
        );
    }

    #[test]
    fn a_limit_is_reached_at_its_number_and_the_day_is_named_before_the_month() {
        let limit = TokenLimit {
            day: Some(100),
            month: Some(1000),
            everything: false,
            daily_spend_cents: Some(DEFAULT_DAILY_SPEND_CENTS),
            handover: None,
        };
        assert_eq!(reached(&limit, 99, 999), None);
        assert!(reached(&limit, 100, 100).unwrap().contains("for today"));
        assert!(reached(&limit, 5, 1000).unwrap().contains("for this month"));
        assert!(reached(&limit, 100, 1000).unwrap().contains("for today"));
        assert_eq!(reached(&TokenLimit::default(), u64::MAX, u64::MAX), None);
    }

    #[test]
    fn a_spend_limit_is_two_dollars_unless_changed_and_is_reached_at_its_number() {
        let limit = TokenLimit::default();
        assert_eq!(spend_reached(&limit, 1_999_999), None);
        let why = spend_reached(&limit, 2_000_000).unwrap();
        assert!(why.contains("$2.00"), "{why}");
        let cleared = TokenLimit {
            daily_spend_cents: None,
            ..limit
        };
        assert_eq!(spend_reached(&cleared, u64::MAX), None);
        // What cost less than a cent is one, not none.
        assert_eq!((cents(0), cents(1), cents(10_001)), (0, 1, 2));
    }

    #[test]
    fn midnight_is_the_local_one() {
        let auckland = TimeZone::get("Pacific/Auckland").unwrap();
        let hour = 3_600_000;
        let now = AUCKLAND_NEW_YEAR_EVE;
        assert_eq!(midnight(now, &TimeZone::UTC), now - 12 * hour);
        assert_eq!(midnight(now, &auckland), now - hour);
    }

    #[test]
    fn daily_token_limit_warning_fires_at_80_percent_without_overflow() {
        let none = TokenLimit::default();
        assert_eq!(daily_warning(&none, 1_000_000), None);

        let zero = TokenLimit {
            day: Some(0),
            ..TokenLimit::default()
        };
        assert_eq!(daily_warning(&zero, 0), None);

        let limit = TokenLimit {
            day: Some(100),
            ..TokenLimit::default()
        };
        assert_eq!(daily_warning(&limit, 79), None);
        let at_80 = daily_warning(&limit, 80).unwrap();
        assert_eq!(at_80.kind, "token_limit_warning");
        assert_eq!((at_80.used, at_80.limit, at_80.percent), (80, 100, 80));
        assert!(at_80.message.contains("Token limit"), "{}", at_80.message);

        let over = daily_warning(&limit, 125).unwrap();
        assert_eq!(over.percent, 125);

        // Large values near u64::MAX must not overflow.
        let huge = TokenLimit {
            day: Some(MAX_LIMIT),
            ..TokenLimit::default()
        };
        assert_eq!(daily_warning(&huge, (MAX_LIMIT / 10) * 8 - 1), None);
        let huge_warn = daily_warning(&huge, (MAX_LIMIT / 10) * 8).unwrap();
        assert_eq!(huge_warn.percent, 80);
        assert!(daily_warning(&huge, u64::MAX).is_some());
    }

    #[test]
    fn cache_hit_percentage_is_safe_on_zero_and_bounds() {
        assert_eq!(cache_hit_pct(0, 0), 0.0);
        assert_eq!(cache_hit_pct(100, 0), 0.0);
        assert_eq!(cache_hit_pct(100, 40), 40.0);
        assert_eq!(cache_hit_pct(3, 1), 33.3);
        assert_eq!(cache_hit_pct(100, 100), 100.0);
        assert_eq!(cache_hit_pct(0, 50), 100.0);
        assert_eq!(cache_hit_pct(u64::MAX, u64::MAX), 100.0);
    }
}
