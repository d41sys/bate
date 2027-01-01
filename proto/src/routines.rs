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
    /// The prompt was sent and the turn has not ended (`run_id` is set); or an earlier version
    /// sent it and did not record how it ended (no `run_id`).
    Sent,
    /// The turn ended and had something to report.
    Done,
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
    /// Names a run whose prompt the service was to send, from before it is sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    /// Unix milliseconds when that run ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Why a `skipped` run was not run, in a word: `paused`, `signed_out`, `backoff`, `limit`,
    /// `active_hours`, `cooldown`, `dedup`, `precheck`, `busy` or `rate`. Of a `failed` run that
    /// something other than the run ended: `stopped`, `paused` or `restart`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// What `reason` is about: the connector that is signed out, or the first line the
    /// precheck printed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// `user` for a run the person started with `run_routine`, `after` for one that another
    /// bot's turn started, `chat` for one that a chat's `/run` started; missing for the others.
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
    /// Unix milliseconds of the time of the schedule this run is for; of a `missed` run, the
    /// newest time it is for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due_at_ms: Option<u64>,
    /// Output only, set by the service when it lists runs: what changed in `structuredOutput`
    /// since the next older run that has one. Missing for a run without a structured result or
    /// with no older one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff: Option<RunDiff>,
}

/// The `reason` of a `failed` run the person stopped, `Pause` stopped, or the service's own end
/// cut short.
pub const ENDED_STOPPED: &str = "stopped";
pub const ENDED_PAUSED: &str = "paused";
pub const ENDED_RESTART: &str = "restart";

impl RoutineRun {
    /// Whether the run is under way.
    pub fn in_flight(&self) -> bool {
        self.outcome == RunOutcome::Sent && self.run_id.is_some()
    }

    /// What the run says of its routine: `Some(true)` it failed, `Some(false)` it did not,
    /// `None` it says nothing: it never ran, still runs, or was ended from outside.
    pub fn failed(&self) -> Option<bool> {
        match self.outcome {
            RunOutcome::Skipped | RunOutcome::Missed => None,
            RunOutcome::Sent if self.run_id.is_some() => None,
            RunOutcome::Failed => {
                let outside = [ENDED_STOPPED, ENDED_PAUSED, ENDED_RESTART];
                let reason = self.reason.as_deref();
                (!reason.is_some_and(|r| outside.contains(&r))).then_some(true)
            }
            RunOutcome::Sent | RunOutcome::Done | RunOutcome::Limit | RunOutcome::Silent => {
                Some(false)
            }
        }
    }
}

/// The changed leaves of a run's structured result against the run before.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunDiff {
    /// At most 32, in the order of the result.
    pub changes: Vec<RunChange>,
    /// There were more changes than `changes` holds.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
}

/// One changed leaf: `before` is missing for an added value, `after` for a removed one. Each is
/// compact JSON, cut to 200 characters.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunChange {
    /// `items[2].title`, or `$` for the whole result.
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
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

/// What a routine does about a time its schedule made due and it did not run. A routine without
/// the choice was saved before there was one: it runs a time at most 6 hours late once, and
/// tells of an older one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AfterMiss {
    /// Nothing runs: the person is told.
    Tell,
    /// One run, as soon as the bot can take it, however many times were missed.
    Run,
}

impl Routine {
    /// What a new routine with a schedule does after a miss when nobody chose. One that does
    /// something, or has a set time, tells; one that only looks, every so often, is as good run
    /// late.
    pub fn default_after_miss(&self) -> Option<AfterMiss> {
        let schedule = self.schedule.as_ref()?;
        let often = matches!(schedule.frequency, Frequency::Minutes | Frequency::Hourly);
        Some(if self.read_only && often {
            AfterMiss::Run
        } else {
            AfterMiss::Tell
        })
    }
}

/// Why a time of a schedule passed without a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MissWhy {
    /// The service ran but the Mac slept.
    Asleep,
    /// The service was not running.
    NotRunning,
    Paused,
    /// The bot had used its token limit.
    Limit,
    /// The bot had reached its daily spend limit.
    SpendCap,
    /// The bot was in another turn.
    Busy,
    /// A connector of the bot needed a sign-in.
    SignedOut,
    /// Held back after runs that failed.
    Backoff,
    /// The routine's own check said not to.
    Precheck,
    /// The routine reached its end while its one run still waited.
    Ended,
}

impl MissWhy {
    /// As a sentence, for the person.
    pub fn says(self) -> &'static str {
        match self {
            MissWhy::Asleep => "This Mac was asleep, or its clock was set forward.",
            MissWhy::NotRunning => "Bate was not running.",
            MissWhy::Paused => "The bot was paused.",
            MissWhy::Limit => "The bot had reached its token limit.",
            MissWhy::SpendCap => "The bot had reached its spend limit for the day.",
            MissWhy::Busy => "The bot was busy.",
            MissWhy::SignedOut => "A connector needed a sign-in.",
            MissWhy::Backoff => "It was held back after failed runs.",
            MissWhy::Precheck => "Its check could not run.",
            MissWhy::Ended => "The routine reached its end first.",
        }
    }
}

/// The times a routine did not run that the person has not answered: one for a routine, however
/// many times were missed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Miss {
    /// Unix ms of the first and of the newest time it did not run.
    pub first_due_ms: u64,
    pub due_ms: u64,
    pub count: u32,
    /// Why the newest one did not run.
    pub why: MissWhy,
    /// The routine is set to run once: it does so when the bot can take it.
    #[serde(default)]
    pub waiting: bool,
    /// The person was told of it, and the routine has not run well since.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub told: bool,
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
    /// A run nobody started only reads: whatever acts is refused, with no card. Set by the
    /// recipe that installed the routine; `set_routine` keeps it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub read_only: bool,
    /// The Apple apps its recipe reads: a run that could not read one of them failed. Set and
    /// kept as `read_only` is.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reads: Vec<String>,
    /// The id of the recipe that installed the routine: installing it again updates this one.
    /// `set_routine` keeps it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipe: Option<String>,
    /// What installing `recipe` left in the routine, to tell what the person changed since.
    /// Set by an install; `set_routine` keeps it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipe_left: Option<String>,
    /// Output only: what the service saw at the last check of `watch`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_check: Option<Check>,
    /// What to do about a time it did not run. Only Bate's own window changes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_miss: Option<AfterMiss>,
    /// Output only: the times it did not run that wait for the person.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub miss: Option<Miss>,
    /// Output only: set when the Mac will probably be asleep at the next run: it sleeps after
    /// this many minutes with nobody at it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sleeps_after_min: Option<u32>,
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

/// What became of a proposal's card.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CardStatus {
    /// Waiting for the person.
    Pending,
    /// The person created the routine from it.
    Created,
    /// The person said no.
    Dismissed,
    /// The routine it created was deleted since.
    Removed,
}

/// A proposal as the service keeps and shows it. `proposal` is what `Create` makes: its
/// `schedule` is the stored form (zone and days filled in) and `when` says it in words.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoutineCard {
    pub id: String,
    pub bot: String,
    pub conversation: String,
    pub proposal: RoutineProposal,
    pub when: String,
    pub status: CardStatus,
    /// The routine made from it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routine_id: Option<String>,
    pub at_ms: u64,
}

/// What a model is told `propose_routine` is for; Bate's engine and the bridge to installed
/// agents give the same words.
pub const PROPOSE_DESCRIPTION: &str = "Set up something that runs on a schedule. Call this whenever the user asks for work to happen later or repeatedly (\"every weekday at 8, summarise my mail\", \"each Friday\", \"tomorrow at 9\", \"remind me\"). It shows the user a card with your proposal and a Create button: you create nothing yourself, and nothing runs until they press it. Do not use cron, launchd, a shell loop or `check_back` for this. Use `schedule.frequency: \"once\"` with `runAtMs` (Unix ms) for a one-shot run, or `minutes`, `hourly`, `daily`, `weekly`, `monthly` or `yearly` with `time` (24 h `HH:MM`).";

/// The JSON Schema of `propose_routine`'s arguments.
pub fn proposal_parameters() -> Value {
    serde_json::json!({"type": "object", "properties": {
        "name": {"type": "string", "description": "Short single-line routine name (1 to 80 characters)"},
        "prompt": {"type": "string", "description": "What you will be asked each time, written so that it needs nothing from this conversation; leave the schedule out of it. Each run starts afresh, with what the run before kept with `note_for_next_run`: to find what is new since last time, say to compare with that note and to keep a new one, not to write a file (1 to 8000 characters)"},
        "schedule": {"type": "object", "properties": {
            "frequency": {"type": "string", "enum": ["once", "minutes", "hourly", "daily", "weekly", "monthly", "yearly"]},
            "interval": {"type": "integer", "minimum": 1, "maximum": 1440, "description": "Every N units (default 1; 5 to 1440 for `minutes`, 1 to 99 for other recurring frequencies)"},
            "daysOfWeek": {"type": "array", "items": {"type": "string", "enum": ["mon", "tue", "wed", "thu", "fri", "sat", "sun"]}, "description": "For `weekly` only; every weekday is `weekly` with mon to fri"},
            "monthDay": {"type": "integer", "minimum": 1, "maximum": 31, "description": "For `monthly` and `yearly`"},
            "month": {"type": "integer", "minimum": 1, "maximum": 12, "description": "For `yearly` only"},
            "time": {"type": "string", "description": "24 h `HH:MM` local to `timezone` (required for recurring schedules; optional for `once`)"},
            "timezone": {"type": "string", "description": "IANA time zone name, such as `America/New_York`. Leave it out for this Mac's zone, unless the user named another"},
            "runAtMs": {"type": "integer", "minimum": 1, "description": "For `once` only: Unix milliseconds when the one-shot routine runs"}},
            "required": ["frequency"]},
        "precheck": {"type": "string", "description": "Optional shell command run before each run, without a model: exit 0 runs you, any other exit skips (at most 500 characters)"},
        "rationale": {"type": "string", "description": "Optional short explanation for why this routine helps (at most 500 characters)"}},
        "required": ["name", "prompt", "schedule"]})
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
    if let Some(command) = p.precheck.as_deref().map(str::trim) {
        if command.chars().count() > 500 {
            return Err("`precheck` must be at most 500 characters".into());
        }
        check_one_line(command)?;
    }
    if p.rationale
        .as_deref()
        .is_some_and(|r| r.trim().chars().count() > 500)
    {
        return Err("`rationale` must be at most 500 characters".into());
    }
    Ok(())
}

/// A pre-check is shown and edited on one line, so it is one line: the person never reads
/// several commands as one.
pub fn check_one_line(command: &str) -> Result<(), String> {
    match command.contains(['\n', '\r']) {
        true => {
            Err("`precheck` is one line: join commands with && or put them in a script".to_owned())
        }
        false => Ok(()),
    }
}

/// The schedule a message opens with, and what it asks besides: "Every weekday at 8, summarise
/// my mail". `None` unless it is sure: the words before the first comma are a whole schedule with
/// its time, and nothing after them speaks of time.
pub fn leading_schedule(message: &str) -> Option<(Schedule, String)> {
    let (head, rest) = message.trim().split_once(',')?;
    let (head, rest) = (head.trim().to_lowercase(), rest.trim());
    let opens = [
        "every ",
        "daily ",
        "weekdays ",
        "weekends ",
        "weekly ",
        "monthly ",
    ];
    if rest.is_empty() || !opens.iter().any(|w| head.starts_with(w)) {
        return None;
    }
    let head = sure_time(&head)?;
    let schedule = parse_natural_schedule(&head, "").ok()?.schedule;
    let repeats = matches!(schedule.frequency, Frequency::Minutes | Frequency::Hourly);
    if !(repeats || head.contains(" at "))
        || schedule.timezone.is_some()
        || speaks_of_time(rest)
        || goes_on_about_the_time(rest)
    {
        return None;
    }
    let mut asked = rest.chars();
    let first = asked.next()?;
    Some((schedule, first.to_uppercase().chain(asked).collect()))
}

/// `head` with its time of day written as `H:MM` or with am or pm, or `None` where the time
/// could be another: an evening, a night or a noon is named, or a bare hour has neither
/// "morning" beside it nor is past twelve. Any doubt, and the dialog asks.
fn sure_time(head: &str) -> Option<String> {
    let words = || head.split(|c: char| !c.is_alphanumeric());
    let other = [
        "evening",
        "night",
        "tonight",
        "noon",
        "midnight",
        "afternoon",
    ];
    if words().any(|w| other.contains(&w)) {
        return None;
    }
    let morning = words().any(|w| w == "morning" || w == "mornings");
    let head = head
        .replace("every morning", "every day")
        .replace(" in the morning", "")
        .replace(" mornings", "")
        .replace(" morning", "");
    let Some((days, time)) = head.rsplit_once(" at ") else {
        return Some(head);
    };
    if morning && time.contains("pm") {
        return None;
    }
    let Ok(hour) = time.parse::<u32>() else {
        return Some(head);
    };
    let sure = match morning {
        true => (1..=11).contains(&hour),
        false => (13..=23).contains(&hour),
    };
    sure.then(|| format!("{days} at {hour}:00"))
}

/// Whether what follows the schedule still belongs to its time: more hours, or the zone or
/// part of the day it is meant in.
fn goes_on_about_the_time(rest: &str) -> bool {
    let first = rest.split([',', '.', ';', ':']).next().unwrap_or_default();
    let number = |w: &str| w.starts_with(|c: char| c.is_ascii_digit());
    let lower = first.trim().to_lowercase();
    let mut words = lower.split_whitespace();
    let another = match words.next() {
        Some("and" | "or" | "then") => words.next().is_some_and(number),
        Some(word) => number(word),
        None => false,
    };
    let zones = [
        "utc", "gmt", "cet", "cest", "bst", "est", "edt", "cst", "cdt", "mst", "mdt", "pst", "pdt",
        "ist", "jst",
    ];
    let parts = [
        "evening",
        "night",
        "noon",
        "midnight",
        "afternoon",
        "am",
        "pm",
    ];
    another
        || lower.ends_with(" time")
        || rest.split(|c: char| !c.is_alphabetic()).any(|w| {
            w.chars().all(char::is_uppercase) && zones.contains(&w.to_lowercase().as_str())
        })
        || lower
            .split(|c: char| !c.is_alphabetic())
            .take(3)
            .any(|w| parts.contains(&w))
}

/// Whether `text` says anything more about when.
fn speaks_of_time(text: &str) -> bool {
    let text = text.to_lowercase();
    let words: Vec<&str> = text.split(|c: char| !c.is_alphanumeric()).collect();
    words.iter().any(|w| {
        matches!(
            w.trim_end_matches('s'),
            "every"
                | "each"
                | "daily"
                | "weekly"
                | "monthly"
                | "yearly"
                | "hourly"
                | "weekday"
                | "weekend"
                | "monday"
                | "tuesday"
                | "wednesday"
                | "thursday"
                | "friday"
                | "saturday"
                | "sunday"
                | "tomorrow"
                | "tonight"
                | "except"
                | "unless"
        )
    }) || words
        .windows(2)
        .any(|w| matches!(w[0], "at" | "until") && w[1].starts_with(|c: char| c.is_ascii_digit()))
}

/// Maximum allowed byte length for a plain-English schedule description.
pub const MAX_NATURAL_SCHEDULE_LEN: usize = 512;
/// Maximum allowed byte length for an IANA time zone name.
pub const MAX_TIMEZONE_LEN: usize = 64;

/// Output of parsing a plain-English schedule description.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsedSchedule {
    pub schedule: Schedule,
    pub canonical: String,
    pub timezone: String,
}

/// Output of `preview_schedule`: normalized schedule, canonical English summary, IANA timezone,
/// next three fire times (Unix ms and formatted local timestamps), and an optional DST notice.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SchedulePreview {
    pub schedule: Schedule,
    pub canonical: String,
    pub timezone: String,
    pub next_runs: [i64; 3],
    pub next_runs_formatted: [String; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dst_note: Option<String>,
}

const WEEKDAYS_ALL: [Weekday; 5] = [
    Weekday::Mon,
    Weekday::Tue,
    Weekday::Wed,
    Weekday::Thu,
    Weekday::Fri,
];
const WEEKENDS_ALL: [Weekday; 2] = [Weekday::Sat, Weekday::Sun];
const WEEK_ORDERED: [Weekday; 7] = [
    Weekday::Mon,
    Weekday::Tue,
    Weekday::Wed,
    Weekday::Thu,
    Weekday::Fri,
    Weekday::Sat,
    Weekday::Sun,
];

fn weekday_short(day: Weekday) -> &'static str {
    match day {
        Weekday::Mon => "Mon",
        Weekday::Tue => "Tue",
        Weekday::Wed => "Wed",
        Weekday::Thu => "Thu",
        Weekday::Fri => "Fri",
        Weekday::Sat => "Sat",
        Weekday::Sun => "Sun",
    }
}

fn ordinal(n: u32) -> String {
    let suffix = match (n % 10, n % 100) {
        (1, m) if m != 11 => "st",
        (2, m) if m != 12 => "nd",
        (3, m) if m != 13 => "rd",
        _ => "th",
    };
    format!("{n}{suffix}")
}

/// Formats a normalized `Schedule` as a concise, deterministic English description.
pub fn canonical_schedule(s: &Schedule) -> String {
    let from = if s.time == "00:00" {
        String::new()
    } else {
        format!(" from {}", s.time)
    };
    match s.frequency {
        Frequency::Once => {
            if s.time.is_empty() {
                "Once".to_owned()
            } else {
                format!("Once at {}", s.time)
            }
        }
        Frequency::Minutes => format!("Every {} minutes{from}", s.interval),
        Frequency::Hourly => {
            if s.interval == 1 {
                format!("Every hour{from}")
            } else {
                format!("Every {} hours{from}", s.interval)
            }
        }
        Frequency::Daily => {
            if s.interval == 1 {
                format!("Every day at {}", s.time)
            } else {
                format!("Every {} days at {}", s.interval, s.time)
            }
        }
        Frequency::Weekly => {
            let mut days = s.days_of_week.clone();
            days.sort();
            days.dedup();
            if s.interval == 1 && days == WEEKDAYS_ALL {
                format!("Weekdays at {}", s.time)
            } else if s.interval == 1 && days == WEEKENDS_ALL {
                format!("Weekends at {}", s.time)
            } else if days.is_empty() {
                if s.interval == 1 {
                    format!("Every week at {}", s.time)
                } else {
                    format!("Every {} weeks at {}", s.interval, s.time)
                }
            } else {
                let list: Vec<&str> = days.into_iter().map(weekday_short).collect();
                let list = list.join(", ");
                if s.interval == 1 {
                    format!("{list} at {}", s.time)
                } else {
                    format!("Every {} weeks on {list} at {}", s.interval, s.time)
                }
            }
        }
        Frequency::Monthly => match (s.interval, s.month_day) {
            (1, Some(d)) => format!("Monthly on the {} at {}", ordinal(d), s.time),
            (n, Some(d)) => format!("Every {n} months on the {} at {}", ordinal(d), s.time),
            (1, None) => format!("Monthly at {}", s.time),
            (n, None) => format!("Every {n} months at {}", s.time),
        },
        Frequency::Yearly => match (s.interval, s.month, s.month_day) {
            (1, Some(m), Some(d)) => format!("Yearly on {m:02}-{d:02} at {}", s.time),
            (1, _, _) => format!("Yearly at {}", s.time),
            (n, Some(m), Some(d)) => {
                format!("Every {n} years on {m:02}-{d:02} at {}", s.time)
            }
            (n, _, _) => format!("Every {n} years at {}", s.time),
        },
    }
}

/// When a schedule runs, in words, with the zone its clock is read in: the one wording of a
/// schedule, wherever a person reads it. `at` is the moment of a one-shot, written in `zone`;
/// without it a one-shot says only its time of day. No `zone`: the Mac's.
pub fn schedule_words(s: &Schedule, at: Option<&str>, zone: Option<&str>) -> String {
    let when = match at {
        Some(at) if s.frequency == Frequency::Once => format!("Once, {at}"),
        _ => canonical_schedule(s),
    };
    match zone {
        Some(zone) => format!("{when}, {zone} time"),
        None => format!("{when}, this Mac's time"),
    }
}

/// Deterministically parses a plain-English schedule into a [`ParsedSchedule`].
///
/// Supports intervals (`"every 15 minutes"`, `"every 2 hours"`), daily/weekday/weekend schedules
/// (`"every day at 9am"`, `"daily at 14:30"`, `"every weekday at 9:30 AM"`, `"weekends at 10am"`),
/// specific weekdays (`"Mondays at 8am"`, `"Mondays and Fridays at 14:30"`, `"Mon, Wed, Fri at 9am"`),
/// monthly schedules (`"1st of every month at 08:00"`, `"monthly on the 15th at 9am"`), and an
/// optional trailing IANA time zone or common abbreviation (`"America/New_York"`, `"UTC"`, `"Europe/Berlin"`).
pub fn parse_natural_schedule(input: &str, default_tz: &str) -> Result<ParsedSchedule, String> {
    if input.len() > MAX_NATURAL_SCHEDULE_LEN {
        return Err(format!(
            "Schedule description is too long (maximum {MAX_NATURAL_SCHEDULE_LEN} bytes)."
        ));
    }
    if default_tz.len() > MAX_TIMEZONE_LEN {
        return Err(format!(
            "Time zone name is too long (maximum {MAX_TIMEZONE_LEN} bytes)."
        ));
    }
    let normalized: String = input.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.is_empty() {
        return Err(
            "Describe when this routine should run, e.g. \"every weekday at 9:30 AM\".".into(),
        );
    }

    let (body, explicit_tz) = extract_trailing_timezone(&normalized)?;
    if body.is_empty() {
        return Err("Describe a frequency and time before the time zone.".into());
    }

    let mut schedule = parse_body(&body)?;
    let tz = explicit_tz.or_else(|| {
        let d = default_tz.trim();
        (!d.is_empty()).then(|| d.to_owned())
    });
    schedule.timezone = tz.clone();
    if schedule.frequency == Frequency::Weekly {
        schedule.days_of_week.sort();
        schedule.days_of_week.dedup();
    }
    let canonical = canonical_schedule(&schedule);
    Ok(ParsedSchedule {
        schedule,
        canonical,
        timezone: tz.unwrap_or_default(),
    })
}

fn tz_abbreviation(token: &str) -> Option<&'static str> {
    match token.to_ascii_uppercase().as_str() {
        "UTC" | "GMT" | "Z" => Some("UTC"),
        "ET" | "EST" | "EDT" => Some("America/New_York"),
        "CT" | "CST" | "CDT" => Some("America/Chicago"),
        "MT" | "MST" | "MDT" => Some("America/Denver"),
        "PT" | "PST" | "PDT" => Some("America/Los_Angeles"),
        "CET" | "CEST" => Some("Europe/Berlin"),
        "BST" => Some("Europe/London"),
        "JST" => Some("Asia/Tokyo"),
        "IST" => Some("Asia/Kolkata"),
        "AEST" | "AEDT" => Some("Australia/Sydney"),
        _ => None,
    }
}

fn valid_iana_shape(token: &str) -> bool {
    let mut parts = token.split('/');
    let Some(first) = parts.next() else {
        return false;
    };
    if first.is_empty()
        || !first
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic())
    {
        return false;
    }
    let mut count = 1usize;
    for part in std::iter::once(first).chain(parts) {
        if part.is_empty()
            || !part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'+'))
        {
            return false;
        }
        count += 1;
    }
    count >= 3
}

fn extract_trailing_timezone(text: &str) -> Result<(String, Option<String>), String> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let Some(&last) = words.last() else {
        return Ok((String::new(), None));
    };
    let tz = if last.contains('/') {
        if last.len() > MAX_TIMEZONE_LEN {
            return Err(format!(
                "Time zone name is too long (maximum {MAX_TIMEZONE_LEN} bytes)."
            ));
        }
        if !valid_iana_shape(last) {
            return Err(format!("`{last}` is not a valid IANA time zone name."));
        }
        Some(last.to_owned())
    } else {
        tz_abbreviation(last).map(str::to_owned)
    };
    let Some(tz) = tz else {
        return Ok((text.to_owned(), None));
    };
    let mut end = words.len() - 1;
    if end > 0 && words[end - 1].eq_ignore_ascii_case("in") {
        end -= 1;
    }
    Ok((words[..end].join(" "), Some(tz)))
}

fn split_time_clause(body: &str) -> Option<(&str, &str)> {
    let lower = body.to_ascii_lowercase();
    let at_pos = lower.rfind(" at ").map(|p| (p, 4));
    let from_pos = lower.rfind(" from ").map(|p| (p, 6));
    let (pos, len) = match (at_pos, from_pos) {
        (Some(a), Some(f)) => {
            if a.0 >= f.0 {
                a
            } else {
                f
            }
        }
        (Some(a), None) => a,
        (None, Some(f)) => f,
        (None, None) => return None,
    };
    Some((body[..pos].trim(), body[pos + len..].trim()))
}

fn parse_body(body: &str) -> Result<Schedule, String> {
    let (head_raw, time_raw) = match split_time_clause(body) {
        Some((h, t)) => (h, Some(t)),
        None => (body.trim(), None),
    };
    let head = head_raw.to_ascii_lowercase();

    // 1. Sub-daily intervals (`every 15 minutes`, `every hour`, `every 2 hours`, `hourly`).
    if let Some((frequency, interval)) = parse_interval_head(&head)? {
        let time = match time_raw {
            Some(t) => parse_clock_time(t)?,
            None => "00:00".to_owned(),
        };
        return Ok(Schedule {
            frequency,
            interval,
            days_of_week: Vec::new(),
            month_day: None,
            month: None,
            time,
            timezone: None,
            run_at_ms: None,
        });
    }

    // All remaining schedules require a time of day.
    let Some(time_str) = time_raw else {
        return Err(
            "Include a time of day, e.g. \"every day at 9am\" or \"every weekday at 9:30 AM\"."
                .into(),
        );
    };
    let time = parse_clock_time(time_str)?;

    // 2. Daily (`every day`, `daily`, `every 3 days`).
    if let Some(interval) = parse_daily_head(&head)? {
        return Ok(Schedule {
            frequency: Frequency::Daily,
            interval,
            days_of_week: Vec::new(),
            month_day: None,
            month: None,
            time,
            timezone: None,
            run_at_ms: None,
        });
    }

    // 3. Monthly (`1st of every month`, `monthly on the 15th`, `every month on the 1st`).
    if let Some((interval, month_day)) = parse_monthly_head(&head)? {
        return Ok(Schedule {
            frequency: Frequency::Monthly,
            interval,
            days_of_week: Vec::new(),
            month_day,
            month: None,
            time,
            timezone: None,
            run_at_ms: None,
        });
    }

    // 4. Weekly / weekdays / weekends / specific weekdays.
    if let Some((interval, days_of_week)) = parse_weekly_head(&head)? {
        return Ok(Schedule {
            frequency: Frequency::Weekly,
            interval,
            days_of_week,
            month_day: None,
            month: None,
            time,
            timezone: None,
            run_at_ms: None,
        });
    }

    Err(format!(
        "Could not understand schedule \"{body}\". Try e.g. \"every 15 minutes\", \"every weekday at 9:30 AM\", \"Mon, Wed, Fri at 9am\", or \"monthly on the 15th at 9am\"."
    ))
}

fn parse_interval_head(head: &str) -> Result<Option<(Frequency, u32)>, String> {
    if matches!(head, "hourly" | "every hour" | "each hour") {
        return Ok(Some((Frequency::Hourly, 1)));
    }
    let Some(rest) = head
        .strip_prefix("every ")
        .or_else(|| head.strip_prefix("each "))
    else {
        return Ok(None);
    };
    let parts: Vec<&str> = rest.split_whitespace().collect();
    if parts.len() != 2 {
        return Ok(None);
    }
    let Ok(n) = parts[0].parse::<u32>() else {
        return Ok(None);
    };
    match parts[1] {
        "m" | "min" | "mins" | "minute" | "minutes" => {
            if !(5..=1440).contains(&n) {
                return Err("Minute intervals must be between 5 and 1440 minutes.".into());
            }
            Ok(Some((Frequency::Minutes, n)))
        }
        "h" | "hr" | "hrs" | "hour" | "hours" => {
            if !(1..=99).contains(&n) {
                return Err("Hourly intervals must be between 1 and 99 hours.".into());
            }
            Ok(Some((Frequency::Hourly, n)))
        }
        _ => Ok(None),
    }
}

fn parse_daily_head(head: &str) -> Result<Option<u32>, String> {
    if matches!(
        head,
        "daily"
            | "every day"
            | "everyday"
            | "each day"
            | "every morning"
            | "every afternoon"
            | "every evening"
            | "every night"
    ) {
        return Ok(Some(1));
    }
    let Some(rest) = head
        .strip_prefix("every ")
        .or_else(|| head.strip_prefix("each "))
    else {
        return Ok(None);
    };
    let parts: Vec<&str> = rest.split_whitespace().collect();
    if parts.len() == 2 && matches!(parts[1], "day" | "days") {
        let n = parts[0]
            .parse::<u32>()
            .map_err(|_| format!("`{}` is not a valid day count.", parts[0]))?;
        if !(1..=99).contains(&n) {
            return Err("Daily intervals must be between 1 and 99 days.".into());
        }
        return Ok(Some(n));
    }
    Ok(None)
}

fn parse_ordinal_day(token: &str) -> Result<u32, String> {
    let trimmed = token.trim_end_matches([',', '.']);
    let digits = trimmed
        .strip_suffix("st")
        .or_else(|| trimmed.strip_suffix("nd"))
        .or_else(|| trimmed.strip_suffix("rd"))
        .or_else(|| trimmed.strip_suffix("th"))
        .unwrap_or(trimmed);
    let day = digits
        .parse::<u32>()
        .map_err(|_| format!("`{token}` is not a day of the month (1 to 31)."))?;
    if !(1..=31).contains(&day) {
        return Err(format!("Day of month `{day}` must be between 1 and 31."));
    }
    Ok(day)
}

fn parse_monthly_head(head: &str) -> Result<Option<(u32, Option<u32>)>, String> {
    // Form A: "[on [the]] <ord> of [every|each|the] month"
    let stripped = head
        .strip_prefix("on the ")
        .or_else(|| head.strip_prefix("on "))
        .or_else(|| head.strip_prefix("the "))
        .unwrap_or(head);
    if let Some((day_part, after_of)) = stripped.split_once(" of ")
        && matches!(
            after_of.trim(),
            "every month" | "each month" | "the month" | "month"
        )
    {
        let day = parse_ordinal_day(day_part.trim())?;
        return Ok(Some((1, Some(day))));
    }

    // Form B: "monthly" / "monthly on [the] <ord>" / "every month" / "every month on [the] <ord>"
    if matches!(head, "monthly" | "every month" | "each month") {
        return Ok(Some((1, None)));
    }
    if let Some(rest) = head
        .strip_prefix("monthly on the ")
        .or_else(|| head.strip_prefix("monthly on "))
        .or_else(|| head.strip_prefix("every month on the "))
        .or_else(|| head.strip_prefix("every month on "))
        .or_else(|| head.strip_prefix("each month on the "))
        .or_else(|| head.strip_prefix("each month on "))
    {
        let day = parse_ordinal_day(rest.trim())?;
        return Ok(Some((1, Some(day))));
    }

    // Form C: "every <N> months [on [the] <ord>]"
    if let Some(rest) = head.strip_prefix("every ") {
        let parts: Vec<&str> = rest.split_whitespace().collect();
        if parts.len() >= 2 && matches!(parts[1], "month" | "months") {
            let n = parts[0]
                .parse::<u32>()
                .map_err(|_| format!("`{}` is not a valid month count.", parts[0]))?;
            if !(1..=99).contains(&n) {
                return Err("Monthly intervals must be between 1 and 99 months.".into());
            }
            let tail = parts[2..].join(" ");
            if tail.is_empty() {
                return Ok(Some((n, None)));
            }
            if let Some(day_str) = tail
                .strip_prefix("on the ")
                .or_else(|| tail.strip_prefix("on "))
            {
                let day = parse_ordinal_day(day_str.trim())?;
                return Ok(Some((n, Some(day))));
            }
            return Err(format!("Could not understand monthly schedule \"{head}\"."));
        }
    }

    Ok(None)
}

fn parse_single_weekday(token: &str) -> Option<Weekday> {
    match token.trim_end_matches([',', '.']) {
        "mon" | "monday" | "mondays" => Some(Weekday::Mon),
        "tue" | "tues" | "tuesday" | "tuesdays" => Some(Weekday::Tue),
        "wed" | "weds" | "wednesday" | "wednesdays" => Some(Weekday::Wed),
        "thu" | "thur" | "thurs" | "thursday" | "thursdays" => Some(Weekday::Thu),
        "fri" | "friday" | "fridays" => Some(Weekday::Fri),
        "sat" | "saturday" | "saturdays" => Some(Weekday::Sat),
        "sun" | "sunday" | "sundays" => Some(Weekday::Sun),
        _ => None,
    }
}

fn parse_weekday_range(token: &str) -> Option<Vec<Weekday>> {
    let (start, end) = token.split_once('-')?;
    let a = parse_single_weekday(start.trim())? as usize;
    let b = parse_single_weekday(end.trim())? as usize;
    if a <= b {
        Some(WEEK_ORDERED[a..=b].to_vec())
    } else {
        let mut out = WEEK_ORDERED[a..].to_vec();
        out.extend_from_slice(&WEEK_ORDERED[..=b]);
        Some(out)
    }
}

fn parse_weekday_list(text: &str) -> Option<Vec<Weekday>> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    if matches!(trimmed, "weekday" | "weekdays") {
        return Some(WEEKDAYS_ALL.to_vec());
    }
    if matches!(trimmed, "weekend" | "weekends") {
        return Some(WEEKENDS_ALL.to_vec());
    }
    // Support "<day> to <day>" or "<day> through <day>".
    for sep in [" to ", " through ", " thru "] {
        if let Some((a, b)) = trimmed.split_once(sep)
            && let (Some(da), Some(db)) = (
                parse_single_weekday(a.trim()),
                parse_single_weekday(b.trim()),
            )
        {
            return parse_weekday_range(&format!(
                "{}-{}",
                weekday_short(da).to_ascii_lowercase(),
                weekday_short(db).to_ascii_lowercase()
            ));
        }
    }
    let normalized = trimmed
        .replace(',', " ")
        .replace(" & ", " ")
        .replace(" and ", " ");
    let mut days = Vec::new();
    for tok in normalized.split_whitespace() {
        if tok == "and" || tok == "&" {
            continue;
        }
        if tok.contains('-') {
            let range = parse_weekday_range(tok)?;
            days.extend(range);
        } else {
            days.push(parse_single_weekday(tok)?);
        }
    }
    if days.is_empty() {
        return None;
    }
    days.sort();
    days.dedup();
    Some(days)
}

fn parse_weekly_head(head: &str) -> Result<Option<(u32, Vec<Weekday>)>, String> {
    if matches!(head, "weekly" | "every week" | "each week") {
        return Ok(Some((1, Vec::new())));
    }
    if matches!(
        head,
        "weekday" | "weekdays" | "every weekday" | "each weekday" | "on weekdays"
    ) {
        return Ok(Some((1, WEEKDAYS_ALL.to_vec())));
    }
    if matches!(
        head,
        "weekend" | "weekends" | "every weekend" | "each weekend" | "on weekends"
    ) {
        return Ok(Some((1, WEEKENDS_ALL.to_vec())));
    }
    if let Some(rest) = head
        .strip_prefix("weekly on ")
        .or_else(|| head.strip_prefix("every week on "))
        .or_else(|| head.strip_prefix("each week on "))
    {
        let days = parse_weekday_list(rest)
            .ok_or_else(|| format!("Could not understand weekdays \"{rest}\"."))?;
        return Ok(Some((1, days)));
    }
    if let Some(rest) = head.strip_prefix("every ") {
        let parts: Vec<&str> = rest.split_whitespace().collect();
        if parts.len() >= 2 && matches!(parts[1], "week" | "weeks") {
            let n = parts[0]
                .parse::<u32>()
                .map_err(|_| format!("`{}` is not a valid week count.", parts[0]))?;
            if !(1..=99).contains(&n) {
                return Err("Weekly intervals must be between 1 and 99 weeks.".into());
            }
            let tail = parts[2..].join(" ");
            if tail.is_empty() {
                return Ok(Some((n, Vec::new())));
            }
            let days_str = tail.strip_prefix("on ").unwrap_or(&tail);
            let days = parse_weekday_list(days_str)
                .ok_or_else(|| format!("Could not understand weekdays \"{days_str}\"."))?;
            return Ok(Some((n, days)));
        }
    }

    let stripped = head
        .strip_prefix("every ")
        .or_else(|| head.strip_prefix("each "))
        .or_else(|| head.strip_prefix("on "))
        .unwrap_or(head);
    if let Some(days) = parse_weekday_list(stripped) {
        return Ok(Some((1, days)));
    }
    Ok(None)
}

fn parse_clock_time(raw: &str) -> Result<String, String> {
    let lower = raw.trim().to_ascii_lowercase();
    if lower == "noon" {
        return Ok("12:00".to_owned());
    }
    if lower == "midnight" {
        return Ok("00:00".to_owned());
    }
    let compact: String = lower
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '.')
        .collect();
    let (core, meridiem) = if let Some(c) = compact.strip_suffix("am") {
        (c, Some(false))
    } else if let Some(c) = compact.strip_suffix("pm") {
        (c, Some(true))
    } else {
        (compact.as_str(), None)
    };
    let (hour_str, min_str) = match core.split_once(':') {
        Some((h, m)) => (h, m),
        None if meridiem.is_some() => (core, "00"),
        None => {
            return Err(format!(
                "Could not understand time \"{raw}\". Use e.g. \"9am\", \"9:30 AM\", or \"14:30\"."
            ));
        }
    };
    if hour_str.is_empty()
        || min_str.len() != 2
        || !hour_str.bytes().all(|b| b.is_ascii_digit())
        || !min_str.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(format!(
            "Could not understand time \"{raw}\". Use e.g. \"9am\", \"9:30 AM\", or \"14:30\"."
        ));
    }
    let h: u32 = hour_str
        .parse()
        .map_err(|_| format!("Invalid hour in \"{raw}\"."))?;
    let m: u32 = min_str
        .parse()
        .map_err(|_| format!("Invalid minute in \"{raw}\"."))?;
    if m >= 60 {
        return Err(format!("Minute in \"{raw}\" must be 00 to 59."));
    }
    let hour24 = match meridiem {
        Some(is_pm) => {
            if !(1..=12).contains(&h) {
                return Err(format!(
                    "12-hour clock time \"{raw}\" must use hour 1 to 12."
                ));
            }
            match (h, is_pm) {
                (12, false) => 0,
                (12, true) => 12,
                (h, false) => h,
                (h, true) => h + 12,
            }
        }
        None => {
            if h >= 24 {
                return Err(format!(
                    "24-hour clock time \"{raw}\" must use hour 0 to 23."
                ));
            }
            h
        }
    };
    Ok(format!("{hour24:02}:{m:02}"))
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
    fn a_schedule_is_said_with_its_days_and_zone() {
        let said = |json: &str, at: Option<&str>| {
            let s: Schedule = serde_json::from_str(json).expect("a schedule");
            schedule_words(&s, at, s.timezone.as_deref())
        };
        for (schedule, words) in [
            (
                r#"{"frequency":"minutes","interval":5,"time":"00:00"}"#,
                "Every 5 minutes",
            ),
            (
                r#"{"frequency":"hourly","interval":3,"time":"08:00"}"#,
                "Every 3 hours from 08:00",
            ),
            (
                r#"{"frequency":"daily","time":"08:00"}"#,
                "Every day at 08:00",
            ),
            (
                r#"{"frequency":"weekly","time":"09:00","daysOfWeek":["fri","mon","tue","wed","thu"]}"#,
                "Weekdays at 09:00",
            ),
            (
                r#"{"frequency":"weekly","interval":2,"time":"09:30","daysOfWeek":["wed"]}"#,
                "Every 2 weeks on Wed at 09:30",
            ),
            (
                r#"{"frequency":"monthly","time":"10:00","monthDay":1}"#,
                "Monthly on the 1st at 10:00",
            ),
            (
                r#"{"frequency":"yearly","time":"10:00","month":3,"monthDay":5}"#,
                "Yearly on 03-05 at 10:00",
            ),
            (r#"{"frequency":"once","time":"14:30"}"#, "Once at 14:30"),
            (r#"{"frequency":"once"}"#, "Once"),
        ] {
            assert_eq!(said(schedule, None), format!("{words}, this Mac's time"));
        }
        assert_eq!(
            said(
                r#"{"frequency":"once","timezone":"Asia/Tokyo"}"#,
                Some("on 1 May at 09:00")
            ),
            "Once, on 1 May at 09:00, Asia/Tokyo time"
        );
    }

    #[test]
    fn parses_intervals_daily_weekdays_weekends_multiday_monthly_and_timezones() {
        type Case<'a> = (
            &'a str,
            &'a str,
            Frequency,
            u32,
            &'a str,
            &'a [Weekday],
            Option<u32>,
            &'a str,
        );
        let cases: &[Case<'_>] = &[
            // Intervals
            (
                "every 15 minutes",
                "UTC",
                Frequency::Minutes,
                15,
                "00:00",
                &[],
                None,
                "UTC",
            ),
            (
                "every 30 mins",
                "UTC",
                Frequency::Minutes,
                30,
                "00:00",
                &[],
                None,
                "UTC",
            ),
            (
                "every 5 min",
                "UTC",
                Frequency::Minutes,
                5,
                "00:00",
                &[],
                None,
                "UTC",
            ),
            (
                "every hour",
                "UTC",
                Frequency::Hourly,
                1,
                "00:00",
                &[],
                None,
                "UTC",
            ),
            (
                "hourly",
                "UTC",
                Frequency::Hourly,
                1,
                "00:00",
                &[],
                None,
                "UTC",
            ),
            (
                "every 2 hours",
                "UTC",
                Frequency::Hourly,
                2,
                "00:00",
                &[],
                None,
                "UTC",
            ),
            (
                "every 3 hrs from 08:30",
                "UTC",
                Frequency::Hourly,
                3,
                "08:30",
                &[],
                None,
                "UTC",
            ),
            // Daily / Weekdays / Weekends
            (
                "every day at 9am",
                "UTC",
                Frequency::Daily,
                1,
                "09:00",
                &[],
                None,
                "UTC",
            ),
            (
                "daily at 14:30",
                "UTC",
                Frequency::Daily,
                1,
                "14:30",
                &[],
                None,
                "UTC",
            ),
            (
                "everyday at 8:15 pm",
                "UTC",
                Frequency::Daily,
                1,
                "20:15",
                &[],
                None,
                "UTC",
            ),
            (
                "every 3 days at 07:00",
                "UTC",
                Frequency::Daily,
                3,
                "07:00",
                &[],
                None,
                "UTC",
            ),
            (
                "every day at noon",
                "UTC",
                Frequency::Daily,
                1,
                "12:00",
                &[],
                None,
                "UTC",
            ),
            (
                "every day at midnight",
                "UTC",
                Frequency::Daily,
                1,
                "00:00",
                &[],
                None,
                "UTC",
            ),
            (
                "daily at 12am",
                "UTC",
                Frequency::Daily,
                1,
                "00:00",
                &[],
                None,
                "UTC",
            ),
            (
                "daily at 12pm",
                "UTC",
                Frequency::Daily,
                1,
                "12:00",
                &[],
                None,
                "UTC",
            ),
            (
                "daily at 12:30am",
                "UTC",
                Frequency::Daily,
                1,
                "00:30",
                &[],
                None,
                "UTC",
            ),
            (
                "daily at 12:30pm",
                "UTC",
                Frequency::Daily,
                1,
                "12:30",
                &[],
                None,
                "UTC",
            ),
            (
                "every weekday at 9:30 AM",
                "UTC",
                Frequency::Weekly,
                1,
                "09:30",
                &[
                    Weekday::Mon,
                    Weekday::Tue,
                    Weekday::Wed,
                    Weekday::Thu,
                    Weekday::Fri,
                ],
                None,
                "UTC",
            ),
            (
                "weekends at 10am",
                "UTC",
                Frequency::Weekly,
                1,
                "10:00",
                &[Weekday::Sat, Weekday::Sun],
                None,
                "UTC",
            ),
            // Specific weekdays
            (
                "Mondays at 8am",
                "UTC",
                Frequency::Weekly,
                1,
                "08:00",
                &[Weekday::Mon],
                None,
                "UTC",
            ),
            (
                "Mondays and Fridays at 14:30",
                "UTC",
                Frequency::Weekly,
                1,
                "14:30",
                &[Weekday::Mon, Weekday::Fri],
                None,
                "UTC",
            ),
            (
                "Mon, Wed, Fri at 9am",
                "UTC",
                Frequency::Weekly,
                1,
                "09:00",
                &[Weekday::Mon, Weekday::Wed, Weekday::Fri],
                None,
                "UTC",
            ),
            (
                "Mon-Fri at 09:00",
                "UTC",
                Frequency::Weekly,
                1,
                "09:00",
                &[
                    Weekday::Mon,
                    Weekday::Tue,
                    Weekday::Wed,
                    Weekday::Thu,
                    Weekday::Fri,
                ],
                None,
                "UTC",
            ),
            (
                "every 2 weeks on Tue and Thu at 11:15am",
                "UTC",
                Frequency::Weekly,
                2,
                "11:15",
                &[Weekday::Tue, Weekday::Thu],
                None,
                "UTC",
            ),
            // Monthly
            (
                "1st of every month at 08:00",
                "UTC",
                Frequency::Monthly,
                1,
                "08:00",
                &[],
                Some(1),
                "UTC",
            ),
            (
                "monthly on the 15th at 9am",
                "UTC",
                Frequency::Monthly,
                1,
                "09:00",
                &[],
                Some(15),
                "UTC",
            ),
            (
                "every month on the 31st at 18:00",
                "UTC",
                Frequency::Monthly,
                1,
                "18:00",
                &[],
                Some(31),
                "UTC",
            ),
            // Explicit IANA timezones and abbreviations
            (
                "every weekday at 9:30 AM America/New_York",
                "UTC",
                Frequency::Weekly,
                1,
                "09:30",
                &[
                    Weekday::Mon,
                    Weekday::Tue,
                    Weekday::Wed,
                    Weekday::Thu,
                    Weekday::Fri,
                ],
                None,
                "America/New_York",
            ),
            (
                "daily at 08:00 UTC",
                "America/New_York",
                Frequency::Daily,
                1,
                "08:00",
                &[],
                None,
                "UTC",
            ),
            (
                "every day at 9am Europe/Berlin",
                "UTC",
                Frequency::Daily,
                1,
                "09:00",
                &[],
                None,
                "Europe/Berlin",
            ),
            (
                "every day at 9am in Asia/Tokyo",
                "UTC",
                Frequency::Daily,
                1,
                "09:00",
                &[],
                None,
                "Asia/Tokyo",
            ),
            (
                "every day at 9am PT",
                "UTC",
                Frequency::Daily,
                1,
                "09:00",
                &[],
                None,
                "America/Los_Angeles",
            ),
        ];

        for &(input, default_tz, freq, interval, time, days, month_day, tz) in cases {
            let parsed = parse_natural_schedule(input, default_tz)
                .unwrap_or_else(|e| panic!("failed on `{input}`: {e}"));
            assert_eq!(parsed.schedule.frequency, freq, "input: {input}");
            assert_eq!(parsed.schedule.interval, interval, "input: {input}");
            assert_eq!(parsed.schedule.time, time, "input: {input}");
            assert_eq!(parsed.schedule.days_of_week, days, "input: {input}");
            assert_eq!(parsed.schedule.month_day, month_day, "input: {input}");
            assert_eq!(parsed.timezone, tz, "input: {input}");
            assert_eq!(
                parsed.schedule.timezone.as_deref(),
                Some(tz),
                "input: {input}"
            );
            assert!(!parsed.canonical.is_empty(), "input: {input}");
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
    fn only_a_sure_schedule_is_read_from_a_message() {
        let (s, asked) = leading_schedule("Every weekday morning at 8, summarise my mail").unwrap();
        assert_eq!(s.time, "08:00");
        assert_eq!(s.days_of_week, WEEKDAYS_ALL);
        assert_eq!(asked, "Summarise my mail");
        for (sure, time) in [
            ("Every day at 13, stretch", "13:00"),
            ("Every day at 8am, stretch", "08:00"),
            ("Every day at 8:30, stretch", "08:30"),
            ("Every morning at 7, stretch", "07:00"),
            ("Every day at 9 in the morning, stretch", "09:00"),
        ] {
            let read = leading_schedule(sure).map(|(s, _)| s.time);
            assert_eq!(read.as_deref(), Some(time), "{sure}");
        }
        for unsure in [
            "Every weekday, summarise my mail",
            "Every weekday at 8, summarise my mail",
            "Every weekday at 8 summarise my mail",
            "Summarise my mail every weekday at 8",
            "Every day at 13:00, summarise my mail, but not on Fridays",
            "Every time I ask, be brief",
            "Every day at 5, stretch",
            "Every evening at 8, remind me to water the plants",
            "Every night at 12, lock up",
            "Every evening at 20:00, water the plants",
            "Every day at noon, stretch",
            "Every day at 12 noon, stretch",
            "every day at 9, 12 and 17, drink water",
            "every day at 9:00, 12:00 and 17:00, drink water",
            "every day at 13, and 17, drink water",
            "at 8, New York time",
            "Every day at 8, New York time, summarise my mail",
            "Every day at 8:00, New York time, summarise my mail",
            "Every day at 8:00 UTC, summarise my mail",
            "Every day at 8:00, in the evening, summarise my mail",
            "Every morning at 8pm, stretch",
            "Summarise my mail",
        ] {
            assert_eq!(leading_schedule(unsure), None, "{unsure}");
        }
        let mut yearly = recurring_schedule(Frequency::Yearly);
        (yearly.interval, yearly.month, yearly.month_day) = (2, Some(3), Some(12));
        assert_eq!(
            canonical_schedule(&yearly),
            format!("Every 2 years on 03-12 at {}", yearly.time)
        );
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
    fn a_run_in_flight_or_ended_from_outside_says_nothing_of_its_routine() {
        let run = |outcome, run_id: Option<&str>, reason: Option<&str>| {
            let mut run: RoutineRun =
                serde_json::from_value(serde_json::json!({"atMs": 1, "outcome": "sent"})).unwrap();
            run.outcome = outcome;
            run.run_id = run_id.map(str::to_owned);
            run.reason = reason.map(str::to_owned);
            run.failed()
        };
        assert_eq!(run(RunOutcome::Sent, Some("a"), None), None);
        for outside in [ENDED_STOPPED, ENDED_PAUSED, ENDED_RESTART] {
            assert_eq!(run(RunOutcome::Failed, Some("a"), Some(outside)), None);
        }
        assert_eq!(run(RunOutcome::Failed, Some("a"), None), Some(true));
        assert_eq!(run(RunOutcome::Done, Some("a"), None), Some(false));
        // A run an earlier version recorded as sent counts as it did.
        assert_eq!(run(RunOutcome::Sent, None, None), Some(false));
        assert_eq!(run(RunOutcome::Skipped, None, Some("busy")), None);
    }

    #[test]
    fn routine_run_missed_aggregation_fields_round_trip_and_stay_optional() {
        let missed = RoutineRun {
            at_ms: 1_767_265_200_000,
            outcome: RunOutcome::Missed,
            run_id: None,
            ended_at_ms: None,
            error: None,
            reason: None,
            detail: None,
            by: None,
            tokens: None,
            structured_output: None,
            missed_count: Some(4),
            first_missed_at_ms: Some(1_767_250_800_000),
            due_at_ms: None,
            diff: None,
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

    #[test]
    fn canonical_formatting_is_clean_and_deterministic() {
        let p = parse_natural_schedule("every weekday at 9:30 AM America/New_York", "UTC").unwrap();
        assert_eq!(p.canonical, "Weekdays at 09:30");
        let p = parse_natural_schedule("1st of every month at 08:00", "UTC").unwrap();
        assert_eq!(p.canonical, "Monthly on the 1st at 08:00");
        let p = parse_natural_schedule("Mon, Wed, Fri at 9am", "UTC").unwrap();
        assert_eq!(p.canonical, "Mon, Wed, Fri at 09:00");
        let p = parse_natural_schedule("every 15 minutes", "UTC").unwrap();
        assert_eq!(p.canonical, "Every 15 minutes");
    }

    #[test]
    fn rejects_invalid_natural_schedules_cleanly() {
        for bad in [
            "",
            "   ",
            "whenever",
            "next tuesday maybe",
            "every 0 minutes",
            "every 2 minutes",
            "every 1441 minutes",
            "every 0 hours",
            "every 100 hours",
            "every 0 days at 9am",
            "daily",
            "Mondays",
            "monthly on the 15th",
            "daily at 24:00",
            "daily at 25:00",
            "daily at 09:60",
            "daily at 0am",
            "daily at 13pm",
            "daily at 14:30pm",
            "32nd of every month at 9am",
            "monthly on the 0th at 9am",
            "every day at 9am NotAZone",
            "every day at 9am /America/New_York",
            "every day at 9am America/",
        ] {
            assert!(
                parse_natural_schedule(bad, "UTC").is_err(),
                "expected `{bad}` to be rejected"
            );
        }
    }

    #[test]
    fn rejects_oversized_inputs_with_bounded_errors() {
        let huge_text = format!("every day at 9am {}", "x".repeat(MAX_NATURAL_SCHEDULE_LEN));
        let err = parse_natural_schedule(&huge_text, "UTC").unwrap_err();
        assert!(err.contains("too long"), "{err}");
        assert!(err.len() < 128, "error must be bounded: {err}");
        assert!(
            !err.contains("xxxx"),
            "error must not echo giant input: {err}"
        );

        let huge_tz = format!("America/{}", "Z".repeat(MAX_TIMEZONE_LEN));
        let err = parse_natural_schedule("every day at 9am", &huge_tz).unwrap_err();
        assert!(err.contains("too long"), "{err}");
        assert!(err.len() < 128, "error must be bounded: {err}");
        assert!(!err.contains("ZZZZ"), "error must not echo giant tz: {err}");

        let embedded_huge_tz = format!("every day at 9am America/{}", "Z".repeat(MAX_TIMEZONE_LEN));
        let err = parse_natural_schedule(&embedded_huge_tz, "UTC").unwrap_err();
        assert!(err.contains("too long"), "{err}");
        assert!(err.len() < 128, "error must be bounded: {err}");
        assert!(
            !err.contains("ZZZZ"),
            "error must not echo giant embedded tz: {err}"
        );
    }
}
