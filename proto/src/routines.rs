//! Routines: prompts the service sends a bot on a schedule or when a local webhook is called. Shapes of
//! `list_routines` and `set_routine`; the rules are in `PROTOCOL.md`.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

fn one() -> u32 {
    1
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// Default HTTP header carrying the HMAC-SHA256 signature on incoming webhook requests.
pub const DEFAULT_WEBHOOK_HMAC_HEADER: &str = "X-Bate-Signature-256";

/// Maximum byte length of a custom webhook HMAC header name.
pub const MAX_WEBHOOK_HMAC_HEADER_LEN: usize = 64;

/// Maximum per-routine webhook requests allowed per 60-second sliding window.
pub const MAX_WEBHOOK_RATE_LIMIT: u32 = 600;

/// Whether `name` is a valid ASCII HTTP header name for webhook HMAC signatures (1 to 64
/// RFC 9110 §5.6.2 token characters).
pub fn is_valid_webhook_hmac_header(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_WEBHOOK_HMAC_HEADER_LEN
        && name.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(
                    b,
                    b'!' | b'#'
                        | b'$'
                        | b'%'
                        | b'&'
                        | b'\''
                        | b'*'
                        | b'+'
                        | b'-'
                        | b'.'
                        | b'^'
                        | b'_'
                        | b'`'
                        | b'|'
                        | b'~'
                )
        })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Frequency {
    /// Runs once at `run_at_ms`, then never repeats.
    Once,
    /// Every `interval` minutes of real time, from `time` on the anchor date.
    Minutes,
    /// Every `interval` hours of real time, from `time` on the anchor date.
    Hourly,
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

/// Declared Monday first, so the derived order is the week's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Weekday {
    Mon,
    Tue,
    Wed,
    Thu,
    Fri,
    Sat,
    Sun,
}

/// When a routine runs. Which fields apply depends on `frequency`; the
/// service clears the ones that do not.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Schedule {
    pub frequency: Frequency,
    /// Every N hours, days, weeks, months or years, 1 to 99; or every N minutes, 5 to 1440.
    #[serde(default = "one")]
    pub interval: u32,
    /// Weekly only. Empty: the weekday of the anchor.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub days_of_week: Vec<Weekday>,
    /// Monthly and yearly, 1 to 31; clamps to the month's last day. Missing: the anchor's day.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub month_day: Option<u32>,
    /// Yearly only, 1 to 12. Missing: the anchor's month.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub month: Option<u32>,
    /// 24 h `HH:MM`, local to `timezone`. May be omitted or empty for `once` (derived from `run_at_ms`).
    #[serde(default)]
    pub time: String,
    /// IANA name. Missing in `set_routine`: the Mac's zone; the service always stores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timezone: Option<String>,
    /// `once` only: Unix milliseconds when the one-shot routine runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_at_ms: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunOutcome {
    Sent,
    Failed,
    /// The bot's turn stopped at its step limit, or at its token limit.
    Limit,
    /// The slot passed while the service could not run it and is too old to catch up.
    Missed,
    /// The service chose not to run the slot; `reason` says why.
    Skipped,
    /// The routine ran and explicitly exited via `nothing_to_report` (suppressed notifications).
    Silent,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoutineRun {
    /// Unix milliseconds when the service handled the slot.
    pub at_ms: u64,
    pub outcome: RunOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Why a `skipped` run was not run, in a word: `paused`, `signed_out`, `backoff`, `limit`,
    /// `active_hours`, `cooldown`, `dedup`, `precheck`, `busy` or `rate`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// What `reason` is about: the connector that is signed out, or the first line the
    /// precheck printed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// `user` for a run the person started with `run_routine`, `after` for one that another
    /// bot's turn started; missing for the others.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    /// What the run's model requests used, when the model server reported it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens: Option<crate::Tokens>,
    /// Validated structured output emitted via `final_output`, with the bot's secrets scrubbed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structured_output: Option<Value>,
    /// How many missed slots were aggregated into this `missed` run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missed_count: Option<u32>,
    /// Unix milliseconds of the earliest missed slot in an aggregated `missed` run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_missed_at_ms: Option<u64>,
}

/// Output only: a scheduled routine whose last runs failed is held to fewer runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Backoff {
    /// Failed runs in a row.
    pub failures: u32,
    /// Unix ms of the next slot that will run; missing if the schedule has none left.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_run_ms: Option<u64>,
}

/// What an `after` routine waits for: a turn of the bot that ended `done`, ended `failed` (an
/// error, or a stop at a limit) or ended any way at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AfterOutcome {
    Done,
    Failed,
    Any,
}

/// The bot (its id) whose turns start a routine, and how a turn must end to do so.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct After {
    pub bot: String,
    pub outcome: AfterOutcome,
}

/// The service itself calls a tool of one of the bot's connectors, with no model, every `every`
/// minutes; the routine starts when the answer is not the one before, and the run it makes has
/// `by` `watch`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Watch {
    /// A connector the bot has and that is on.
    pub connector: String,
    /// The connector's own name for the tool, not `<connector>__<tool>`. The bot must be able to
    /// call it without asking, and it must not be blocked.
    pub tool: String,
    #[serde(default)]
    pub arguments: Map<String, Value>,
    /// Minutes between checks, 5 to 1440.
    pub every: u32,
}

/// Output only: the last check of a `watch`, and the answer the next one is compared with.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Check {
    /// Unix milliseconds when the service last looked.
    pub at_ms: u64,
    /// The answer was not the one before, so the routine was started (or a start that the
    /// routine's other rules held back was recorded).
    #[serde(default)]
    pub changed: bool,
    /// Why the last check made no call, or the call failed. The answer kept stays as it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// SHA-256 (hex) of the whole answer; empty until the first call was answered.
    #[serde(default)]
    pub hash: String,
    /// The last answer, cut to 4096 bytes.
    #[serde(default)]
    pub last: String,
}

/// Daily active window for unattended routine runs (`HH:MM` 24 h; `start != end`).
/// When `start > end`, the window wraps across midnight.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveHours {
    pub start: String,
    pub end: String,
}

/// A routine. `hook_token`, `hook_url` and the fields after them are output only: the service
/// ignores them in `set_routine`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Routine {
    /// Daemon-made, 8 lowercase hex characters. Missing in `set_routine`: create.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub name: String,
    pub prompt: String,
    /// Off: nothing starts it.
    pub enabled: bool,
    /// Missing: only `after`, the webhook or a chat message starts it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule: Option<Schedule>,
    /// Instead of a schedule: the routine starts when a turn of that bot ends that way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<After>,
    /// Whether a request to `hook_url` starts it too.
    #[serde(default)]
    pub webhook: bool,
    /// Optional HTTP header name carrying the HMAC-SHA256 signature on incoming webhooks (defaults
    /// to `X-Bate-Signature-256` when a signing secret is set). Only Bate's own window sets it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webhook_hmac_header: Option<String>,
    /// Output only: whether a webhook HMAC signing secret is stored in the Keychain for this
    /// routine. The secret itself is never returned.
    #[serde(default, skip_serializing_if = "is_false")]
    pub has_webhook_secret: bool,
    /// Optional per-routine webhook limit: requests per 60-second sliding window (`1..=600`).
    /// Only Bate's own window sets it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webhook_rate_limit: Option<u32>,
    /// Whether `/run <name>` from a chat paired on one of the bot's channels starts it too.
    #[serde(default)]
    pub chat: bool,
    /// A command that runs before the bot, with no model. Exit 0: the bot runs, with the
    /// output in front of its prompt. Any other exit: the run is skipped. Saving it allows
    /// exactly this command for this routine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub precheck: Option<String>,
    /// Starts the routine when a connector's answer changes: see `Watch`. Only Bate's own window
    /// sets it, as it does a precheck.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watch: Option<Watch>,
    /// Paired channel (`"telegram"` or `"discord"`) to post the routine's final reply to.
    /// Only Bate's own window sets it, as it does a precheck or watch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deliver_channel: Option<String>,
    /// Paired chat id on `deliver_channel` to post the routine's final reply to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deliver_chat: Option<String>,
    /// Optional JSON Schema object that the routine's final structured output must match.
    /// Only Bate's own window sets it, as it does a precheck, watch, or channel delivery.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<Value>,
    /// Daily active hours window for unattended runs (in `schedule.timezone`, else local time).
    /// Only Bate's own window sets it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_hours: Option<ActiveHours>,
    /// Minimum seconds between unattended runs (1 to 86400); skips do not reset the cooldown.
    /// Only Bate's own window sets it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cooldown_secs: Option<u32>,
    /// How many recent watch answer hashes are kept to suppress flapping (1 to 50; absent behaves
    /// as 1). Only Bate's own window sets it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dedupe_history: Option<u32>,
    /// Daemon-made secret, kept while `webhook` stays on; turn it off and on for a new one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hook_token: Option<String>,
    /// Output only: where to `POST`. Missing when `webhook` is off or the service's webhook
    /// port could not be opened.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hook_url: Option<String>,
    /// `YYYY-MM-DD` in the schedule's zone: the date the interval counts from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<String>,
    /// Unix ms of the next run; missing when disabled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_run_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run: Option<RoutineRun>,
    /// Output only: set while the routine is held back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backoff: Option<Backoff>,
    /// Optional deadline (Unix ms): once passed, the routine auto-disables itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until_ms: Option<u64>,
    /// Output only: what the service saw at the last check of `watch`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_check: Option<Check>,
}

/// A declarative routine proposal drafted by a bot for the person to inspect and confirm.
/// Carrying this shape creates nothing by itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoutineProposal {
    pub name: String,
    pub prompt: String,
    pub schedule: Schedule,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub precheck: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rationale: Option<String>,
}

fn is_valid_hhmm(text: &str) -> bool {
    let Some((h, m)) = text.split_once(':') else {
        return false;
    };
    if h.len() != 2 || m.len() != 2 {
        return false;
    }
    if !h.bytes().all(|b| b.is_ascii_digit()) || !m.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let Ok(hour) = h.parse::<u8>() else {
        return false;
    };
    let Ok(min) = m.parse::<u8>() else {
        return false;
    };
    hour < 24 && min < 60
}

/// Checks a declarative `RoutineProposal` before rendering it as a proposal card.
pub fn validate_proposal(p: &RoutineProposal) -> Result<(), String> {
    let name = p.name.trim();
    if name.is_empty() || name.chars().count() > 80 {
        return Err("`name` must be 1 to 80 characters".into());
    }
    if name.contains('\n') || name.contains('\r') {
        return Err("`name` must be a single line".into());
    }
    let prompt = p.prompt.trim();
    if prompt.is_empty() || prompt.chars().count() > 8000 {
        return Err("`prompt` must be 1 to 8000 characters".into());
    }
    match p.schedule.frequency {
        Frequency::Once => {
            if p.schedule.run_at_ms.is_none_or(|ms| ms == 0) {
                return Err("`schedule.runAtMs` must be greater than 0 for `once`".into());
            }
            let time = p.schedule.time.trim();
            if !time.is_empty() && !is_valid_hhmm(time) {
                return Err("`schedule.time` must be 24 h `HH:MM`".into());
            }
        }
        freq => {
            let allowed = match freq {
                Frequency::Minutes => 5..=1440,
                _ => 1..=99,
            };
            if !allowed.contains(&p.schedule.interval) {
                return Err(format!(
                    "`schedule.interval` must be {} to {}",
                    allowed.start(),
                    allowed.end()
                ));
            }
            if !is_valid_hhmm(&p.schedule.time) {
                return Err("`schedule.time` must be 24 h `HH:MM`".into());
            }
            if p.schedule.month_day.is_some_and(|d| !(1..=31).contains(&d)) {
                return Err("`schedule.monthDay` must be 1 to 31".into());
            }
            if p.schedule.month.is_some_and(|m| !(1..=12).contains(&m)) {
                return Err("`schedule.month` must be 1 to 12".into());
            }
        }
    }
    if p.precheck
        .as_deref()
        .is_some_and(|c| c.trim().chars().count() > 500)
    {
        return Err("`precheck` must be at most 500 characters".into());
    }
    if p.rationale
        .as_deref()
        .is_some_and(|r| r.trim().chars().count() > 500)
    {
        return Err("`rationale` must be at most 500 characters".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recurring_schedule(frequency: Frequency) -> Schedule {
        Schedule {
            frequency,
            interval: if frequency == Frequency::Minutes {
                15
            } else {
                1
            },
            days_of_week: Vec::new(),
            month_day: None,
            month: None,
            time: "09:00".into(),
            timezone: Some("UTC".into()),
            run_at_ms: None,
        }
    }

    fn once_schedule(run_at_ms: Option<u64>) -> Schedule {
        Schedule {
            frequency: Frequency::Once,
            interval: 1,
            days_of_week: Vec::new(),
            month_day: None,
            month: None,
            time: String::new(),
            timezone: Some("UTC".into()),
            run_at_ms,
        }
    }

    fn sample_proposal(schedule: Schedule) -> RoutineProposal {
        RoutineProposal {
            name: "Morning check".into(),
            prompt: "Summarize overnight updates.".into(),
            schedule,
            precheck: None,
            rationale: Some("Keeps the morning brief automatic.".into()),
        }
    }

    #[test]
    fn once_schedule_round_trips_and_stays_backward_compatible() {
        let once = once_schedule(Some(1_767_261_600_000));
        let raw = serde_json::to_value(&once).unwrap();
        assert_eq!(raw["frequency"], "once");
        assert_eq!(raw["runAtMs"], 1_767_261_600_000_u64);
        assert_eq!(serde_json::from_value::<Schedule>(raw).unwrap(), once);

        // Omitting `time` and `interval` works for one-shot schedules.
        let minimal: Schedule =
            serde_json::from_str(r#"{"frequency":"once","runAtMs":1767261600000}"#).unwrap();
        assert_eq!(minimal.frequency, Frequency::Once);
        assert_eq!(minimal.interval, 1);
        assert_eq!(minimal.time, "");
        assert_eq!(minimal.run_at_ms, Some(1_767_261_600_000));

        // Existing recurring JSON without `runAtMs` deserializes cleanly and omits `runAtMs` on write.
        let legacy: Schedule = serde_json::from_str(
            r#"{"frequency":"daily","interval":1,"time":"09:00","timezone":"UTC"}"#,
        )
        .unwrap();
        assert_eq!(legacy.run_at_ms, None);
        let written = serde_json::to_value(&legacy).unwrap();
        assert!(written.get("runAtMs").is_none());
    }

    #[test]
    fn proposal_round_trips_and_validates_valid_inputs() {
        let once = sample_proposal(once_schedule(Some(1_767_261_600_000)));
        assert!(validate_proposal(&once).is_ok());
        let encoded = serde_json::to_string(&once).unwrap();
        assert_eq!(
            serde_json::from_str::<RoutineProposal>(&encoded).unwrap(),
            once
        );

        let mut once_with_time = sample_proposal(once_schedule(Some(1_767_261_600_000)));
        once_with_time.schedule.time = "14:30".into();
        assert!(validate_proposal(&once_with_time).is_ok());

        let mut daily = sample_proposal(recurring_schedule(Frequency::Daily));
        daily.precheck = Some("test -f ready.flag".into());
        assert!(validate_proposal(&daily).is_ok());

        let minutes = sample_proposal(recurring_schedule(Frequency::Minutes));
        assert!(validate_proposal(&minutes).is_ok());
    }

    #[test]
    fn validate_proposal_rejects_invalid_fields() {
        let mut bad_name = sample_proposal(recurring_schedule(Frequency::Daily));
        bad_name.name = "   ".into();
        assert!(validate_proposal(&bad_name).unwrap_err().contains("name"));

        bad_name.name = "a".repeat(81);
        assert!(validate_proposal(&bad_name).unwrap_err().contains("name"));

        bad_name.name = "line1\nline2".into();
        assert!(
            validate_proposal(&bad_name)
                .unwrap_err()
                .contains("single line")
        );

        bad_name.name = "line1\rline2".into();
        assert!(
            validate_proposal(&bad_name)
                .unwrap_err()
                .contains("single line")
        );

        let mut bad_prompt = sample_proposal(recurring_schedule(Frequency::Daily));
        bad_prompt.prompt = " \t ".into();
        assert!(
            validate_proposal(&bad_prompt)
                .unwrap_err()
                .contains("prompt")
        );

        bad_prompt.prompt = "x".repeat(8001);
        assert!(
            validate_proposal(&bad_prompt)
                .unwrap_err()
                .contains("prompt")
        );

        let missing_run_at = sample_proposal(once_schedule(None));
        assert!(
            validate_proposal(&missing_run_at)
                .unwrap_err()
                .contains("runAtMs")
        );

        let zero_run_at = sample_proposal(once_schedule(Some(0)));
        assert!(
            validate_proposal(&zero_run_at)
                .unwrap_err()
                .contains("runAtMs")
        );

        let mut bad_once_time = sample_proposal(once_schedule(Some(1_767_261_600_000)));
        bad_once_time.schedule.time = "25:00".into();
        assert!(
            validate_proposal(&bad_once_time)
                .unwrap_err()
                .contains("schedule.time")
        );

        let mut bad_interval = sample_proposal(recurring_schedule(Frequency::Daily));
        bad_interval.schedule.interval = 0;
        assert!(
            validate_proposal(&bad_interval)
                .unwrap_err()
                .contains("schedule.interval")
        );

        let mut bad_minutes = sample_proposal(recurring_schedule(Frequency::Minutes));
        bad_minutes.schedule.interval = 4;
        assert!(
            validate_proposal(&bad_minutes)
                .unwrap_err()
                .contains("schedule.interval")
        );

        let mut bad_time = sample_proposal(recurring_schedule(Frequency::Daily));
        bad_time.schedule.time = "9:00".into();
        assert!(
            validate_proposal(&bad_time)
                .unwrap_err()
                .contains("schedule.time")
        );

        let mut bad_day = sample_proposal(recurring_schedule(Frequency::Monthly));
        bad_day.schedule.month_day = Some(32);
        assert!(
            validate_proposal(&bad_day)
                .unwrap_err()
                .contains("schedule.monthDay")
        );

        let mut bad_month = sample_proposal(recurring_schedule(Frequency::Yearly));
        bad_month.schedule.month = Some(13);
        assert!(
            validate_proposal(&bad_month)
                .unwrap_err()
                .contains("schedule.month")
        );

        let mut bad_precheck = sample_proposal(recurring_schedule(Frequency::Daily));
        bad_precheck.precheck = Some("p".repeat(501));
        assert!(
            validate_proposal(&bad_precheck)
                .unwrap_err()
                .contains("precheck")
        );

        let mut bad_rationale = sample_proposal(recurring_schedule(Frequency::Daily));
        bad_rationale.rationale = Some("r".repeat(501));
        assert!(
            validate_proposal(&bad_rationale)
                .unwrap_err()
                .contains("rationale")
        );
    }

    #[test]
    fn webhook_hardening_fields_round_trip_and_stay_backward_compatible() {
        let legacy: Routine = serde_json::from_str(
            r#"{"name":"Deploys","prompt":"Check build.","enabled":true,"webhook":true}"#,
        )
        .unwrap();
        assert_eq!(legacy.webhook_hmac_header, None);
        assert!(!legacy.has_webhook_secret);
        assert_eq!(legacy.webhook_rate_limit, None);
        let serialized = serde_json::to_value(&legacy).unwrap();
        assert!(serialized.get("webhookHmacHeader").is_none());
        assert!(serialized.get("hasWebhookSecret").is_none());
        assert!(serialized.get("webhookRateLimit").is_none());

        let hardened = Routine {
            name: "Deploys".into(),
            prompt: "Check build.".into(),
            enabled: true,
            webhook: true,
            webhook_hmac_header: Some("X-Hub-Signature-256".into()),
            has_webhook_secret: true,
            webhook_rate_limit: Some(30),
            ..Routine::default()
        };
        let raw = serde_json::to_value(&hardened).unwrap();
        assert_eq!(raw["webhookHmacHeader"], "X-Hub-Signature-256");
        assert_eq!(raw["hasWebhookSecret"], true);
        assert_eq!(raw["webhookRateLimit"], 30);
        assert_eq!(serde_json::from_value::<Routine>(raw).unwrap(), hardened);

        assert!(is_valid_webhook_hmac_header(DEFAULT_WEBHOOK_HMAC_HEADER));
        assert!(is_valid_webhook_hmac_header("X-Hub-Signature-256"));
        assert!(!is_valid_webhook_hmac_header(""));
        assert!(!is_valid_webhook_hmac_header(&"x".repeat(65)));
        assert!(!is_valid_webhook_hmac_header("X-Bad Header"));
        assert!(!is_valid_webhook_hmac_header("X-Bad:Header"));
        assert!(!is_valid_webhook_hmac_header("X-Bad\nHeader"));
    }

    #[test]
    fn routine_active_hours_cooldown_and_dedupe_history_round_trip() {
        // Legacy JSON without the new fields deserializes cleanly and omits them on write.
        let legacy: Routine =
            serde_json::from_str(r#"{"name":"Check","prompt":"Look.","enabled":true,"chat":true}"#)
                .unwrap();
        assert_eq!(legacy.active_hours, None);
        assert_eq!(legacy.cooldown_secs, None);
        assert_eq!(legacy.dedupe_history, None);
        let written = serde_json::to_value(&legacy).unwrap();
        assert!(written.get("activeHours").is_none());
        assert!(written.get("cooldownSecs").is_none());
        assert!(written.get("dedupeHistory").is_none());

        // Populated fields serialize in camelCase and round-trip.
        let full = Routine {
            name: "Check".into(),
            prompt: "Look.".into(),
            enabled: true,
            chat: true,
            active_hours: Some(ActiveHours {
                start: "09:00".into(),
                end: "17:00".into(),
            }),
            cooldown_secs: Some(300),
            dedupe_history: Some(5),
            ..Routine::default()
        };
        let raw = serde_json::to_value(&full).unwrap();
        assert_eq!(raw["activeHours"]["start"], "09:00");
        assert_eq!(raw["activeHours"]["end"], "17:00");
        assert_eq!(raw["cooldownSecs"], 300);
        assert_eq!(raw["dedupeHistory"], 5);
        assert_eq!(serde_json::from_value::<Routine>(raw).unwrap(), full);
    }

    #[test]
    fn routine_run_missed_aggregation_fields_round_trip_and_stay_optional() {
        let missed = RoutineRun {
            at_ms: 1_767_265_200_000,
            outcome: RunOutcome::Missed,
            error: None,
            reason: None,
            detail: None,
            by: None,
            tokens: None,
            structured_output: None,
            missed_count: Some(4),
            first_missed_at_ms: Some(1_767_250_800_000),
        };
        let encoded = serde_json::to_value(&missed).unwrap();
        assert_eq!(encoded["missedCount"], 4);
        assert_eq!(encoded["firstMissedAtMs"], 1_767_250_800_000_u64);
        assert_eq!(
            serde_json::from_value::<RoutineRun>(encoded).unwrap(),
            missed
        );

        let legacy: RoutineRun =
            serde_json::from_str(r#"{"atMs":1767261600000,"outcome":"sent"}"#).unwrap();
        assert_eq!(legacy.missed_count, None);
        assert_eq!(legacy.first_missed_at_ms, None);
        let written = serde_json::to_value(&legacy).unwrap();
        assert!(written.get("missedCount").is_none());
        assert!(written.get("firstMissedAtMs").is_none());
    }
}
