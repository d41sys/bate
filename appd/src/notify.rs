//! Notification policy tuned against alert fatigue (`SA-3`):
//! - Defaults to `approvals_only` when the window is unfocused.
//! - Enforces quiet hours (`22:00`–`08:00` local time by default, wrapping midnight cleanly).
//! - Suppresses notifications while the Control Room window has focus or when level is `silent`.

use serde::{Deserialize, Serialize};

pub const DEFAULT_QUIET_START: &str = "22:00";
pub const DEFAULT_QUIET_END: &str = "08:00";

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
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            level: NotificationLevel::ApprovalsOnly,
            quiet_start: DEFAULT_QUIET_START.to_owned(),
            quiet_end: DEFAULT_QUIET_END.to_owned(),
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

/// Decides whether an OS/push notification should fire for `kind`.
pub fn should_notify(
    policy: &Policy,
    kind: EventKind,
    window_focused: bool,
    now_minutes: u16,
) -> bool {
    if window_focused || in_quiet_hours(policy, now_minutes) {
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

        let midday = 12 * 60;
        let late_night = 23 * 60 + 15;
        let early_morning = 6 * 60 + 30;

        // Focused window never notifies.
        assert!(!should_notify(&p, EventKind::Approval, true, midday));
        // Unfocused at midday: approvals notify, briefs & info stay quiet under approvals_only.
        assert!(should_notify(&p, EventKind::Approval, false, midday));
        assert!(!should_notify(&p, EventKind::Brief, false, midday));
        assert!(!should_notify(&p, EventKind::Info, false, midday));

        // Quiet hours suppress notifications across midnight.
        assert!(!should_notify(&p, EventKind::Approval, false, late_night));
        assert!(!should_notify(
            &p,
            EventKind::Approval,
            false,
            early_morning
        ));

        // briefs_and_approvals lets briefs through outside quiet hours.
        let p2 = Policy {
            level: NotificationLevel::BriefsAndApprovals,
            ..p.clone()
        };
        assert!(should_notify(&p2, EventKind::Brief, false, midday));
        assert!(!should_notify(&p2, EventKind::Info, false, midday));
    }
}
