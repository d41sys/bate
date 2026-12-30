//! Notification policy tuned against alert fatigue (`SA-3`):
//! - Defaults to `approvals_only`, which also tells of a routine that failed or did not run.
//! - Enforces quiet hours (`22:00`–`08:00` local time by default, wrapping midnight cleanly).
//! - Holds back what comes in quiet hours or a snooze, to tell it when they end (`core/told.rs`).

use serde::{Deserialize, Serialize};

pub const DEFAULT_QUIET_START: &str = "22:00";
pub const DEFAULT_QUIET_END: &str = "08:00";
/// Maximum temporary snooze horizon ahead of now (7 days).
pub const MAX_SNOOZE_MS: u64 = 7 * 24 * 60 * 60 * 1000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotificationLevel {
    #[default]
    ApprovalsOnly,
    BriefsAndApprovals,
    Silent,
}

impl NotificationLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            NotificationLevel::ApprovalsOnly => "approvals_only",
            NotificationLevel::BriefsAndApprovals => "briefs_and_approvals",
            NotificationLevel::Silent => "silent",
        }
    }

    pub fn parse(s: &str) -> Result<Self, String> {
        match s {
            "approvals_only" => Ok(NotificationLevel::ApprovalsOnly),
            "briefs_and_approvals" => Ok(NotificationLevel::BriefsAndApprovals),
            "silent" => Ok(NotificationLevel::Silent),
            _ => {
                Err("`level` must be `approvals_only`, `briefs_and_approvals`, or `silent`".into())
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventKind {
    Approval,
    /// A routine failed, stopped at a limit or did not run.
    Trouble,
    Brief,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Policy {
    pub level: NotificationLevel,
    /// Local 24h `HH:MM` when quiet hours start (default `"22:00"`). Empty disables quiet hours.
    pub quiet_start: String,
    /// Local 24h `HH:MM` when quiet hours end (default `"08:00"`).
    pub quiet_end: String,
    /// Unix milliseconds until which notifications are temporarily snoozed (`0` means not snoozed).
    #[serde(default)]
    pub snooze_until_ms: u64,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            level: NotificationLevel::ApprovalsOnly,
            quiet_start: DEFAULT_QUIET_START.to_owned(),
            quiet_end: DEFAULT_QUIET_END.to_owned(),
            snooze_until_ms: 0,
        }
    }
}

/// Validates a 24h `HH:MM` time string, returning minutes since midnight (`0..1440`).
pub fn parse_hhmm(s: &str) -> Result<u16, String> {
    let (h, m) = s
        .split_once(':')
        .ok_or_else(|| format!("`{s}` must be 24h `HH:MM`"))?;
    if h.len() != 2 || m.len() != 2 {
        return Err(format!("`{s}` must be 24h `HH:MM`"));
    }
    let hour: u16 = h
        .parse()
        .map_err(|_| format!("`{s}` must be 24h `HH:MM`"))?;
    let min: u16 = m
        .parse()
        .map_err(|_| format!("`{s}` must be 24h `HH:MM`"))?;
    if hour > 23 || min > 59 {
        return Err(format!("`{s}` is outside 00:00..23:59"));
    }
    Ok(hour * 60 + min)
}

/// True when `now_minutes` (minutes since local midnight) lies inside `[quiet_start, quiet_end)`.
/// Handles ranges that wrap across midnight (such as `22:00`–`08:00`).
pub fn in_quiet_hours(policy: &Policy, now_minutes: u16) -> bool {
    if policy.quiet_start.is_empty() || policy.quiet_end.is_empty() {
        return false;
    }
    let Ok(start) = parse_hhmm(&policy.quiet_start) else {
        return false;
    };
    let Ok(end) = parse_hhmm(&policy.quiet_end) else {
        return false;
    };
    if start == end {
        return false;
    }
    if start < end {
        now_minutes >= start && now_minutes < end
    } else {
        now_minutes >= start || now_minutes < end
    }
}

/// True while temporary snooze is active at `now_ms`.
pub fn is_snoozed(policy: &Policy, now_ms: u64) -> bool {
    policy.snooze_until_ms > now_ms
}

/// When the person is told of something.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum When {
    Now,
    /// Quiet hours or a snooze hold it back.
    Later,
    /// The level leaves it out.
    Never,
}

/// When the person is told of a `kind` that comes at `now_ms`.
pub fn when(policy: &Policy, kind: EventKind, now_minutes: u16, now_ms: u64) -> When {
    let wanted = match policy.level {
        NotificationLevel::Silent => false,
        NotificationLevel::ApprovalsOnly => kind != EventKind::Brief,
        NotificationLevel::BriefsAndApprovals => true,
    };
    if !wanted {
        When::Never
    } else if is_snoozed(policy, now_ms) || in_quiet_hours(policy, now_minutes) {
        When::Later
    } else {
        When::Now
    }
}

/// Current local minutes since midnight (`0..1440`) using system timezone.
pub fn local_minutes_now(now_ms: u64) -> u16 {
    let ts =
        jiff::Timestamp::from_millisecond(now_ms as i64).unwrap_or(jiff::Timestamp::UNIX_EPOCH);
    let dt = ts.to_zoned(jiff::tz::TimeZone::system());
    u16::from(dt.hour() as u8) * 60 + u16::from(dt.minute() as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_policy_is_approvals_only_and_enforces_22_00_to_08_00_quiet_hours() {
        let p = Policy::default();
        assert_eq!(p.level, NotificationLevel::ApprovalsOnly);
        assert_eq!(p.quiet_start, "22:00");
        assert_eq!(p.quiet_end, "08:00");
        assert_eq!(p.snooze_until_ms, 0);

        let now_ms = 1_700_000_000_000;
        let midday = 12 * 60;
        let late_night = 23 * 60 + 15;
        let early_morning = 6 * 60 + 30;

        let at = |policy: &Policy, kind, minutes| when(policy, kind, minutes, now_ms);
        for kind in [EventKind::Approval, EventKind::Trouble] {
            assert_eq!(at(&p, kind, midday), When::Now);
            // Quiet hours hold it back, across midnight: 22:00 is quiet, 08:00 is not.
            for quiet in [late_night, early_morning, 22 * 60] {
                assert_eq!(at(&p, kind, quiet), When::Later, "{quiet}");
            }
            assert_eq!(at(&p, kind, 8 * 60), When::Now);
        }
        assert_eq!(at(&p, EventKind::Brief, midday), When::Never);

        let briefs = Policy {
            level: NotificationLevel::BriefsAndApprovals,
            ..p.clone()
        };
        assert_eq!(at(&briefs, EventKind::Brief, midday), When::Now);

        let silent = Policy {
            level: NotificationLevel::Silent,
            ..p
        };
        for kind in [EventKind::Approval, EventKind::Trouble, EventKind::Brief] {
            assert_eq!(at(&silent, kind, midday), When::Never);
            assert_eq!(at(&silent, kind, late_night), When::Never);
        }
    }

    #[test]
    fn snooze_holds_notifications_until_expiry_and_serde_defaults_missing_field() {
        let now_ms = 1_700_000_000_000;
        let midday = 12 * 60;
        let snoozed = Policy {
            level: NotificationLevel::BriefsAndApprovals,
            quiet_start: String::new(),
            quiet_end: String::new(),
            snooze_until_ms: now_ms + 60_000,
        };
        assert!(is_snoozed(&snoozed, now_ms));
        assert!(is_snoozed(&snoozed, now_ms + 59_999));
        assert!(!is_snoozed(&snoozed, now_ms + 60_000));

        for kind in [EventKind::Approval, EventKind::Brief] {
            assert_eq!(when(&snoozed, kind, midday, now_ms + 59_999), When::Later);
            assert_eq!(when(&snoozed, kind, midday, now_ms + 60_000), When::Now);
        }

        // JSON field name is camelCase `snoozeUntilMs`, and older JSON without it defaults to 0.
        let encoded = serde_json::to_value(&snoozed).unwrap();
        assert_eq!(encoded["snoozeUntilMs"], now_ms + 60_000);
        let legacy: Policy = serde_json::from_str(
            r#"{"level":"approvals_only","quietStart":"22:00","quietEnd":"08:00"}"#,
        )
        .unwrap();
        assert_eq!(legacy.snooze_until_ms, 0);
    }
}
