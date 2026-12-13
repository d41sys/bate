//! Notification policy tuned against alert fatigue (`SA-3`):
//! - Defaults to `approvals_only` when the window is unfocused.
//! - Enforces quiet hours (`22:00`–`08:00` local time by default, wrapping midnight cleanly).
//! - Suppresses notifications while the Control Room window has focus or when level is `silent`.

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
    Brief,
    #[cfg(test)]
    Info,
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

/// Decides whether an OS/push notification should fire for `kind`.
pub fn should_notify(
    policy: &Policy,
    kind: EventKind,
    window_focused: bool,
    now_minutes: u16,
    now_ms: u64,
) -> bool {
    if window_focused || is_snoozed(policy, now_ms) || in_quiet_hours(policy, now_minutes) {
        return false;
    }
    match policy.level {
        NotificationLevel::Silent => false,
        NotificationLevel::ApprovalsOnly => kind == EventKind::Approval,
        NotificationLevel::BriefsAndApprovals => {
            matches!(kind, EventKind::Approval | EventKind::Brief)
        }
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

        // Focused window never notifies.
        assert!(!should_notify(
            &p,
            EventKind::Approval,
            true,
            midday,
            now_ms
        ));
        // Unfocused at midday: approvals notify, briefs & info stay quiet under approvals_only.
        assert!(should_notify(
            &p,
            EventKind::Approval,
            false,
            midday,
            now_ms
        ));
        assert!(!should_notify(&p, EventKind::Brief, false, midday, now_ms));
        assert!(!should_notify(&p, EventKind::Info, false, midday, now_ms));

        // Quiet hours suppress notifications across midnight.
        assert!(!should_notify(
            &p,
            EventKind::Approval,
            false,
            late_night,
            now_ms
        ));
        assert!(!should_notify(
            &p,
            EventKind::Approval,
            false,
            early_morning,
            now_ms
        ));
        // Boundary: 22:00 is quiet, 08:00 is outside quiet hours.
        assert!(!should_notify(
            &p,
            EventKind::Approval,
            false,
            22 * 60,
            now_ms
        ));
        assert!(should_notify(
            &p,
            EventKind::Approval,
            false,
            8 * 60,
            now_ms
        ));

        // briefs_and_approvals lets briefs through outside quiet hours.
        let p2 = Policy {
            level: NotificationLevel::BriefsAndApprovals,
            ..p.clone()
        };
        assert!(should_notify(&p2, EventKind::Brief, false, midday, now_ms));
        assert!(!should_notify(&p2, EventKind::Info, false, midday, now_ms));

        // silent suppresses everything even outside quiet hours.
        let silent = Policy {
            level: NotificationLevel::Silent,
            ..p
        };
        assert!(!should_notify(
            &silent,
            EventKind::Approval,
            false,
            midday,
            now_ms
        ));
        assert!(!should_notify(
            &silent,
            EventKind::Brief,
            false,
            midday,
            now_ms
        ));
    }

    #[test]
    fn snooze_suppresses_notifications_until_expiry_and_serde_defaults_missing_field() {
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

        assert!(!should_notify(
            &snoozed,
            EventKind::Approval,
            false,
            midday,
            now_ms
        ));
        assert!(!should_notify(
            &snoozed,
            EventKind::Brief,
            false,
            midday,
            now_ms + 59_999
        ));
        assert!(should_notify(
            &snoozed,
            EventKind::Approval,
            false,
            midday,
            now_ms + 60_000
        ));
        assert!(should_notify(
            &snoozed,
            EventKind::Brief,
            false,
            midday,
            now_ms + 60_000
        ));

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
