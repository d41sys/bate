//! The tokens a bot's model requests use, and the limit that stops a bot that used its share.
//! A day is a calendar day of this Mac's own time zone, so the count starts again at local
//! midnight, and a month's at the first.

use crate::store::TokenLimit;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use proto::Tokens;

/// The largest limit a bot may be given.
pub const MAX_LIMIT: u64 = 1_000_000_000_000;

/// Default per-bot daily spend cap in USD cents (`$2.00/day`).
pub const DEFAULT_DAILY_SPEND_CENTS: u64 = 200;

/// Maximum editable daily spend cap in USD cents (`$10,000.00/day`).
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

/// Conservative blended pricing in microdollars ($1e-6) per 1M tokens:
/// - uncached input: $3.00 / 1M tokens (3 microdollars per token)
/// - cached input:   $0.30 / 1M tokens (0.3 microdollars per token)
/// - output:        $15.00 / 1M tokens (15 microdollars per token)
pub fn estimate_microdollars(used: Tokens) -> u64 {
    let cached = used.cached.min(used.input);
    let uncached = used.input.saturating_sub(cached);
    let uncached_micro = uncached.saturating_mul(3);
    // 0.3 microdollars per cached token (rounded up when non-zero)
    let cached_micro = cached.saturating_mul(3).div_ceil(10);
    let output_micro = used.output.saturating_mul(15);
    uncached_micro
        .saturating_add(cached_micro)
        .saturating_add(output_micro)
}

/// Converts microdollars ($1e-6) to whole USD cents ($0.01 = 10,000 microdollars).
pub fn spend_cents(used: Tokens) -> u64 {
    estimate_microdollars(used) / 10_000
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

/// Checks the per-bot daily spend cap (USD cents) against today's token usage.
pub fn spend_reached(limit: &TokenLimit, today: Tokens) -> Option<String> {
    let cap_cents = limit.daily_spend_cents?;
    let used_micro = estimate_microdollars(today);
    let cap_micro = cap_cents.saturating_mul(10_000);
    if used_micro >= cap_micro {
        Some(format!(
            "the bot reached its daily spend cap of {}; raise it in Settings or wait until midnight",
            format_cents(cap_cents)
        ))
    } else {
        None
    }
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
    fn daily_spend_cap_defaults_to_two_dollars_and_hard_stops_when_crossed() {
        let default_limit = TokenLimit::default();
        assert_eq!(default_limit.daily_spend_cents, Some(200));

        // 100k output tokens = $1.50 (150 cents) -> under $2.00 cap
        let under = Tokens {
            input: 0,
            cached: 0,
            cache_write: 0,
            output: 100_000,
        };
        assert_eq!(spend_cents(under), 150);
        assert_eq!(spend_reached(&default_limit, under), None);

        // 140k output tokens = $2.10 (210 cents) -> crosses $2.00 cap
        let over = Tokens {
            input: 0,
            cached: 0,
            cache_write: 0,
            output: 140_000,
        };
        assert_eq!(spend_cents(over), 210);
        let msg = spend_reached(&default_limit, over).unwrap();
        assert!(msg.contains("$2.00"), "{msg}");

        // Clearing the spend cap disables the hard-stop.
        let cleared = TokenLimit {
            daily_spend_cents: None,
            handover: None,
            ..default_limit
        };
        assert_eq!(spend_reached(&cleared, over), None);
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
