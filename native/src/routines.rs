//! A bot's Routines (`Routines.tsx`, `routines.ts`): the list with its switch, badge, Test and
//! `⋯` menu, the past runs of each, the later turns under it, and the dialog that makes or edits
//! one.
//!
//! What the service says is a watched resource under `routines:<bot>:` (the list, the later turns,
//! the bot's connectors and permissions for the dialog, the runs of each routine whose Past runs
//! is open), so leaving the screen forgets it all. The outcome of a change is `pages.saves` under
//! `ACT` (Test, Delete, Sign in, Cancel) or `SAVE` (the switch); the dialog's save has its own key,
//! so that its refusal shows in the dialog.

pub mod folder;

use crate::addons::{self, Flow};
use crate::app::App;
use crate::bot_settings_rows::{Ctx, code_span, sheet, sheet_heading};
use crate::bot_settings_usage::{cost_text, token_count};
use crate::connectors::{self, Connector};
use crate::controls::{self, words};
use crate::forms::{self, Kind};
use crate::later::Later;
use crate::resource::Resource;
use crate::state::Bot;
use crate::times::{self, Calendar};
use crate::tokens::*;
use proto::routines::{
    Frequency as ProtoFrequency, MissWhy, PAGE_CONNECTOR, PAGE_TOOL, REASON_ROUTINE_LIMIT,
    RoutineCost, Schedule, SchedulePreview, Weekday, leading_schedule, parse_natural_schedule,
    schedule_words, whole_address,
};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use weft::{Align, Cx, El, Justify, MenuItem, Role, TextAlign, col, el, rich, row};
use weft::{span, wrap_row};

type V = El<App>;

/// The unit of each frequency in the dialog's select: the value the service takes, and its words.
const FREQUENCIES: [(&str, &str); 7] = [
    ("once", "once"),
    ("minutes", "minutes"),
    ("hourly", "hours"),
    ("daily", "days"),
    ("weekly", "weeks"),
    ("monthly", "months"),
    ("yearly", "years"),
];

/// How a turn of another bot must end for the routine to start, as the select says it.
const OUTCOMES: [(&str, &str); 3] = [
    ("done", "finishes"),
    ("failed", "fails"),
    ("any", "ends either way"),
];

/// The word beside a switch ("On", "Off") has this width at least, so the buttons before it stay in
/// line from row to row (`3ch`, in the page's 13 px digits).
const SWITCH_WORD_W: f32 = 3.0 * 7.0;

/// A time handled this much after it was due was not on time (as the service counts it).
const LATE_MS: i64 = 2 * 60_000;

// ---- What the screen keeps ----

/// The routine being made or edited, with what its dialog shows besides the text fields (those
/// are in `app.forms`, under `routines:dialog:`).
#[derive(Debug, Clone)]
pub struct Dialog {
    /// The routine as the service said it, for an edit: what the dialog does not own is sent back.
    edit: Option<Value>,
    scheduled: bool,
    after: bool,
    watching: bool,
    /// A file added to `folder`, its full path or empty until one is chosen.
    by_file: bool,
    folder: String,
    webhook: bool,
    chat: bool,
    frequency: String,
    days_of_week: Vec<Weekday>,
    /// The day ticked for a stored week that names none.
    anchor_day: Option<Weekday>,
    month_day: Option<u32>,
    month: Option<u32>,
    timezone: Option<String>,
    /// Preserved `(date, time, run_at_ms)` when editing an existing `"once"` routine so edits
    /// to unrelated fields do not shift its timestamp.
    original_once: Option<(String, String, u64)>,
    /// True when the person used "Describe schedule" in this dialog session.
    described: bool,
    /// Last non-empty plain-English schedule text being previewed.
    preview_input: String,
    /// Last `(preview_input, SchedulePreview)` already applied to the dialog's schedule fields,
    /// so subsequent `sync()` ticks do not clobber manual edits to the form controls.
    applied_preview: Option<(String, SchedulePreview)>,
    /// Immediate local parse error for "Describe schedule".
    preview_error: Option<String>,
    after_bot: String,
    after_outcome: String,
    /// `""`: as it was before there was a choice, or, for a new one, the service's own.
    after_miss: String,
    /// The routine's token limit: `"default"`, `"number"` (the field holds it) or `"none"`.
    limit: String,
    connector: String,
    /// `""` or `"<channel>:<chat>"` for optional Routine → Channel delivery.
    deliver: String,
    /// It may send files to that chat without asking.
    deliver_files: bool,
    /// Why the last try was not sent: the person's own mistake, said before the service is asked.
    error: String,
    /// The save is on its way: the dialog closes when it went.
    saving: bool,
    /// The dialog opened without a time: the person is asked for one.
    ask_when: bool,
    /// The dialog opened with a command: it stands above the schedule, where it is seen.
    command_first: bool,
    /// The proposal's card this was opened from, with `Edit first`: saving settles that card.
    card: Option<String>,
}

impl Dialog {
    /// A routine the service already has is edited; any other is new.
    /// A web page is watched, not a connector's tool.
    fn page(&self) -> bool {
        self.connector == PAGE_CONNECTOR
    }

    fn editing(&self) -> bool {
        self.edit.as_ref().is_some_and(|e| e["id"].is_string())
    }

    /// Whether the chat its reply goes to takes files.
    fn sends_files(&self) -> bool {
        !self.deliver.is_empty() && !self.deliver.starts_with("imessage:")
    }
}

#[derive(Debug, Default)]
pub struct Page {
    pub ask: Option<Dialog>,
    /// Routine ID whose `test_routine` dry-run preview is currently shown under its tile.
    pub dry_run_open: Option<String>,
    /// Validation error keyed by routine ID for the inline notepad form.
    pub notepad_error: std::collections::HashMap<String, String>,
}

fn key(bot: &str, name: &str) -> String {
    format!("routines:{bot}:{name}")
}

fn field_key(name: &str) -> String {
    format!("routines:dialog:{name}")
}

fn list_key(bot: &str) -> String {
    key(bot, "list")
}

/// The outcome of Test, Delete, Sign in and Cancel.
fn act_key(bot: &str) -> String {
    key(bot, "act")
}

/// The outcome of the switch.
fn save_key(bot: &str) -> String {
    key(bot, "save")
}

/// The outcome of the dialog's save.
fn dialog_key(bot: &str) -> String {
    key(bot, "dialog")
}

/// The live `preview_schedule` response for the open routine dialog.
fn preview_key(bot: &str) -> String {
    key(bot, "preview")
}

fn proto_frequency_str(f: ProtoFrequency) -> &'static str {
    match f {
        ProtoFrequency::Once => "once",
        ProtoFrequency::Minutes => "minutes",
        ProtoFrequency::Hourly => "hourly",
        ProtoFrequency::Daily => "daily",
        ProtoFrequency::Weekly => "weekly",
        ProtoFrequency::Monthly => "monthly",
        ProtoFrequency::Yearly => "yearly",
    }
}

fn runs_open(bot: &str, id: &str) -> String {
    key(bot, &format!("runs-open:{id}"))
}

fn runs_prefix(bot: &str, id: &str) -> String {
    key(bot, &format!("runs:{id}:"))
}

fn dry_run_key(bot: &str, id: &str) -> String {
    key(bot, &format!("dry-run:{id}"))
}

fn notepad_open(bot: &str, id: &str) -> String {
    key(bot, &format!("notepad-open:{id}"))
}

fn notepad_list_key(bot: &str, id: &str) -> String {
    key(bot, &format!("notepad:{id}:list"))
}

fn notepad_save_key(bot: &str, id: &str) -> String {
    key(bot, &format!("notepad:{id}:save"))
}

fn notepad_key_field(bot: &str, id: &str) -> String {
    key(bot, &format!("notepad:{id}:key"))
}

fn notepad_val_field(bot: &str, id: &str) -> String {
    key(bot, &format!("notepad:{id}:val"))
}

fn open_bot(app: &App) -> Option<String> {
    app.state.open.as_ref().map(|o| o.bot.clone())
}

/// The screen is shown: the routines and the later turns of the bot are asked for and kept.
pub fn enter(app: &mut App) -> Vec<String> {
    app.routines = Page::default();
    let Some(bot) = open_bot(app) else {
        return Vec::new();
    };
    app.watch(Resource::new(
        list_key(&bot),
        "list_routines",
        json!({"bot": bot}),
        &["routines_changed", "awake_changed"],
    ));
    app.watch(Resource::new(
        key(&bot, "later"),
        "list_later",
        json!({"bot": bot}),
        &["later_changed"],
    ));
    Vec::new()
}

/// What the screen does when the service has said something: a dialog whose save went closes,
/// and a `preview_schedule` reply refreshes the parsed schedule fields.
/// Called as the window takes in what the service said.
pub fn sync(app: &mut App) {
    let Some(bot) = open_bot(app) else {
        return;
    };
    if let Some(preview) = app.state.pages.value::<SchedulePreview>(&preview_key(&bot))
        && let Some(d) = &mut app.routines.ask
        && d.scheduled
        && !d.preview_input.is_empty()
        && d.applied_preview
            .as_ref()
            .is_none_or(|(input, prev)| input != &d.preview_input || prev != &preview)
    {
        d.frequency = proto_frequency_str(preview.schedule.frequency).to_owned();
        d.days_of_week = preview.schedule.days_of_week.clone();
        d.month_day = preview.schedule.month_day;
        d.month = preview.schedule.month;
        d.timezone = Some(preview.timezone.clone());
        d.applied_preview = Some((d.preview_input.clone(), preview));
    }
    let Some(d) = &mut app.routines.ask else {
        return;
    };
    if !d.saving {
        return;
    }
    let saves = &app.state.pages.saves;
    let key = dialog_key(&bot);
    if saves.saved(&key) {
        app.state.unwatch(&preview_key(&bot));
        app.routines.ask = None;
    } else if saves.failure(&key).is_some() {
        d.saving = false;
    }
}

// ---- The rules of the page (`routines.ts`) ----

const ENDS: [(&str, &str); 3] = [
    ("done", "finishes a turn"),
    ("failed", "fails a turn"),
    ("any", "ends a turn"),
];

/// When a routine that follows another bot starts, in words; `name`: that bot's name, if it is known.
pub fn after_text(after: &After, name: Option<&str>) -> String {
    let ends = ENDS
        .iter()
        .find(|(outcome, _)| *outcome == after.outcome)
        .map_or("ends a turn", |(_, words)| words);
    format!("After {} {ends}", name.unwrap_or(&after.bot))
}

/// Why a run was skipped, in words; nothing for a run that was not skipped.
pub fn skip_why(reason: Option<&str>, detail: Option<&str>) -> Option<String> {
    let detail = detail.unwrap_or_default();
    Some(match reason? {
        "paused" => "The bot was paused.".to_owned(),
        "signed_out" => format!("The connector {detail} needs a sign-in."),
        "backoff" => "Held back: the last runs failed.".to_owned(),
        "limit" | REASON_ROUTINE_LIMIT => format!("The token limit stopped it: {detail}."),
        "busy" => "The bot was busy.".to_owned(),
        "rate" => "Held back: it already started 20 times in the last hour.".to_owned(),
        "precheck" => format!("The precheck stopped it: {detail}"),
        // A dry-run's: why its folder cannot be looked at.
        "folder" => detail.to_owned(),
        other => other.to_owned(),
    })
}

/// The quiet badge of a routine that is held to fewer runs: how many failed in a row, and when it
/// next runs.
pub fn held_text(b: &Backoff, cal: &impl Calendar, now: i64) -> String {
    let next = b.next_run_ms.map_or(String::new(), |ms| {
        format!(", next run {}", times::day_time(cal, ms, now))
    });
    format!("{} failed in a row{next}", b.failures)
}

/// What a watch does, in words.
pub fn watch_text(w: &Watch) -> String {
    if w.connector == PAGE_CONNECTOR {
        let page = w.arguments["url"].as_str().unwrap_or_default();
        return format!("Watches {page}, every {} minutes", w.every);
    }
    format!(
        "Watches {}: {}, every {} minutes",
        w.connector, w.tool, w.every
    )
}

/// The last check of a watch, in words.
pub fn check_text(c: &Check, cal: &impl Calendar, now: i64) -> String {
    let verdict = match &c.error {
        Some(error) => error.as_str(),
        None if c.changed => "the answer changed",
        None => "no change",
    };
    format!(
        "Last check {}: {verdict}",
        times::day_time(cal, c.at_ms, now)
    )
}

/// The arguments the person typed for a watch's tool: a JSON object.
pub fn watch_arguments(text: &str) -> Result<Map<String, Value>, String> {
    let text = text.trim();
    let parsed: Value = serde_json::from_str(if text.is_empty() { "{}" } else { text })
        .map_err(|_| "The arguments must be JSON, like {\"state\": \"open\"}.".to_owned())?;
    match parsed {
        Value::Object(map) => Ok(map),
        _ => Err("The arguments must be a JSON object, like {\"state\": \"open\"}.".to_owned()),
    }
}

/// Validates optional `outputSchema` JSON text for a routine: blank clears it, otherwise a JSON
/// Schema object is required.
pub fn parse_output_schema(text: &str) -> Result<Option<Value>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let parsed: Value = serde_json::from_str(text)
        .map_err(|_| "Output schema must be valid JSON, like {\"type\": \"object\"}.".to_owned())?;
    if !parsed.is_object() {
        return Err("Output schema must be a JSON object, like {\"type\": \"object\"}.".to_owned());
    }
    Ok(Some(parsed))
}

/// Validates a routine notepad key (`1..=64` ASCII letters, digits, `.`, `_`, or `-`).
pub fn valid_notepad_key(key: &str) -> bool {
    let k = key.trim();
    !k.is_empty()
        && k.len() <= 64
        && k.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// The tools of a connector to choose from for a watch, as the connector names them (`own`), each
/// marked when the bot may not call it without asking (the service refuses such a watch when it
/// is saved). Nothing when the bot's engine has not loaded the connector, so its tools are not
/// known; `current` (a tool already set) is kept in the list. `permissions` is `get_permissions`.
pub fn watch_tools(
    c: Option<&Connector>,
    current: &str,
    permissions: Option<&Value>,
) -> Option<Vec<(String, String)>> {
    let c = c?;
    if c.tool_names.is_empty() {
        return None;
    }
    let mut tools = connectors::tools(c);
    if !current.is_empty() && !tools.iter().any(|t| t.own == current) {
        let name = format!("{}__{current}", c.name);
        tools.push(connectors::Tool {
            blocked: c.blocked.contains(&name),
            name,
            own: current.to_owned(),
            marked: false,
        });
    }
    let level = permissions.and_then(|p| p["levels"]["connector"].as_str());
    Some(
        tools
            .into_iter()
            .map(|t| {
                let granted = permissions
                    .and_then(|p| p["grants"].as_array())
                    .is_some_and(|g| {
                        g.iter()
                            .any(|g| g["kind"] == "connector" && g["target"] == t.name.as_str())
                    });
                // At "read_only" a tool runs alone when it is marked and the person has confirmed it.
                let alone = granted
                    || (level == Some("read_only") && t.marked && !c.to_confirm.contains(&t.name));
                let why = if t.blocked {
                    "blocked"
                } else if level == Some("never") {
                    "not allowed"
                } else if matches!(level, Some("ask" | "read_only")) && !alone {
                    "would ask"
                } else {
                    ""
                };
                let label = if why.is_empty() {
                    t.own.clone()
                } else {
                    format!("{} ({why})", t.own)
                };
                (t.own, label)
            })
            .collect(),
    )
}

// ---- What the service says ----

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Run {
    pub at_ms: i64,
    pub outcome: String,
    pub error: Option<String>,
    pub reason: Option<String>,
    pub detail: Option<String>,
    pub by: Option<String>,
    pub tokens: Option<crate::bot_settings_usage::Tally>,
    pub cost_micros: Option<u64>,
    pub unpriced: bool,
    pub structured_output: Option<Value>,
    pub diff: Option<proto::routines::RunDiff>,
    /// Names a run whose prompt the service sent and followed to its end.
    pub run_id: Option<String>,
    pub missed_count: Option<u32>,
    pub first_missed_at_ms: Option<i64>,
    /// When the time the run stands for was due.
    pub due_at_ms: Option<i64>,
}

impl Run {
    /// Whether the service still follows the run's turn.
    pub fn in_flight(&self) -> bool {
        self.outcome == "sent" && self.run_id.is_some()
    }

    pub(crate) fn word(&self) -> &str {
        match self.outcome.as_str() {
            "sent" if self.in_flight() => "Running",
            "sent" => "Sent",
            "done" => "Done",
            "silent" => "Nothing to report",
            "failed" => "Failed",
            "missed" => "Missed",
            "limit" => "Stopped",
            "skipped" => "Skipped",
            other => other,
        }
    }

    /// Why the service did not run a slot it skipped.
    pub fn why_skipped(&self) -> Option<String> {
        (self.outcome == "skipped")
            .then(|| skip_why(self.reason.as_deref(), self.detail.as_deref()))
            .flatten()
    }

    /// What the outcome's one word leaves out.
    pub fn note(&self, cal: &impl Calendar, now: i64) -> Option<String> {
        // More than a moment after its time: the run says when it was due.
        let late = self
            .due_at_ms
            .filter(|&due| self.at_ms - due > LATE_MS)
            .map(|due| times::day_time(cal, due, now));
        match self.outcome.as_str() {
            "sent" if self.run_id.is_none() => Some("How it ended was not recorded.".to_owned()),
            "missed" => {
                let since = self
                    .first_missed_at_ms
                    .map(|at| format!(", the first {}", times::day_time(cal, at, now)))
                    .unwrap_or_default();
                let why = match self.reason.as_deref() {
                    Some("asleep") => Some(MissWhy::Asleep),
                    Some("not_running") => Some(MissWhy::NotRunning),
                    _ => None,
                };
                let why = why
                    .map(|why| format!(" {}", why.says()))
                    .unwrap_or_default();
                Some(match self.missed_count {
                    Some(n) if n > 1 => format!("{n} slots were missed{since}.{why}"),
                    _ => format!("A slot was missed{since}.{why}"),
                })
            }
            "skipped" => late.map(|due| format!("It was due: {due}.")),
            _ => late.map(|due| format!("Ran late. It was due: {due}.")),
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct After {
    pub bot: String,
    pub outcome: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Backoff {
    pub failures: u64,
    pub next_run_ms: Option<i64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Watch {
    pub connector: String,
    pub tool: String,
    pub arguments: Value,
    pub every: u64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Check {
    pub at_ms: i64,
    pub changed: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct DryRunResult {
    pub would_run: bool,
    pub reason: Option<String>,
    pub detail: Option<String>,
    pub precheck_output: Option<String>,
    pub watch_output: Option<String>,
    pub rendered_prompt: Option<String>,
    pub next_run_ms: Option<i64>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct NotepadEntry {
    pub key: String,
    pub value: String,
    pub updated_at: i64,
}

#[derive(Deserialize)]
struct NotepadListed {
    #[serde(default)]
    entries: Vec<NotepadEntry>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Routine {
    pub id: String,
    pub name: String,
    pub prompt: String,
    pub enabled: bool,
    /// A run nobody started only reads.
    pub read_only: bool,
    pub schedule: Option<Schedule>,
    /// The date the schedule counts from, in its own zone.
    pub anchor: Option<String>,
    pub after: Option<After>,
    pub webhook: bool,
    pub chat: bool,
    pub precheck: Option<String>,
    pub watch: Option<Watch>,
    pub folder: Option<folder::Folder>,
    pub output_schema: Option<Value>,
    pub deliver_channel: Option<String>,
    pub deliver_chat: Option<String>,
    #[serde(default)]
    pub deliver_files: bool,
    pub hook_url: Option<String>,
    pub next_run_ms: Option<i64>,
    pub last_run: Option<Run>,
    pub backoff: Option<Backoff>,
    pub last_check: Option<Check>,
    /// `"tell"` or `"run"`; none for a routine from before there was a choice.
    pub after_miss: Option<String>,
    /// The runs that did not happen and are not yet answered.
    pub miss: Option<proto::routines::Miss>,
    /// The files that came into its folder while it worked and wait for an answer.
    pub held_files: Option<usize>,
    /// Given when the Mac will probably be asleep at the next run.
    pub sleeps_after_min: Option<u32>,
    /// A number or `"none"`; missing for the default.
    pub token_limit: Option<Value>,
    pub cost: Option<RoutineCost>,
}

#[derive(Deserialize)]
struct Listed {
    routines: Vec<Value>,
}

#[derive(Deserialize)]
struct Runs {
    runs: Vec<Run>,
}

/// The routines as the service lists them, each as typed and as it was said (what is sent back).
fn listed(app: &App, bot: &str) -> Option<Vec<(Routine, Value)>> {
    let list: Listed = app.state.pages.value(&list_key(bot))?;
    Some(
        list.routines
            .into_iter()
            .filter_map(|raw| Some((serde_json::from_value(raw.clone()).ok()?, raw)))
            .collect(),
    )
}

fn connectors_of(app: &App, bot: &str) -> Vec<Connector> {
    app.state
        .pages
        .get(&key(bot, "connectors"))
        .and_then(|v| v["connectors"].as_array())
        .map(|all| all.iter().filter_map(Connector::from_value).collect())
        .unwrap_or_default()
}

pub(crate) fn channel_label(kind: &str) -> &str {
    match kind {
        "telegram" => "Telegram",
        "discord" => "Discord",
        "slack" => "Slack",
        "imessage" => "iMessage",
        other => other,
    }
}

fn paired_chats_of(app: &App, bot: &str) -> Vec<(String, String)> {
    paired_chats(app.state.pages.get(&key(bot, "channels")))
}

/// The paired chats of a `get_channels` answer, each as `app:chat` and in words.
pub(crate) fn paired_chats(answer: Option<&Value>) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let Some(channels) = answer.and_then(|v| v["channels"].as_array()) else {
        return out;
    };
    for ch in channels {
        let Some(kind) = ch["kind"].as_str() else {
            continue;
        };
        let label = channel_label(kind);
        for item in ch["chats"].as_array().into_iter().flatten() {
            let Some(chat) = item["chat"].as_str() else {
                continue;
            };
            let name = item["name"]
                .as_str()
                .filter(|n| !n.trim().is_empty())
                .unwrap_or(chat);
            out.push((format!("{kind}:{chat}"), format!("{label}: {name}")));
        }
    }
    out
}

// ---- Changes ----

/// A change the page makes at once. `done`: it says "Saved" when it went (the switch).
fn run(app: &mut App, bot: &str, done: bool, command: &str, fields: Value) {
    let (key, other) = if done {
        (save_key(bot), act_key(bot))
    } else {
        (act_key(bot), save_key(bot))
    };
    let saves = &mut app.state.pages.saves;
    saves.clear(&other);
    saves.edit(&other);
    saves.edit(&dialog_key(bot));
    app.run(&key, command, fields, &[]);
}

/// `Edit first` on a proposal's card: the dialog, filled with what was proposed, over the
/// conversation. Saving creates what it then holds and settles the card.
pub fn edit_proposal(app: &mut App, card: &str, p: &proto::routines::RoutineProposal) {
    app.routines = Page::default();
    let seed = json!({"name": p.name, "prompt": p.prompt, "enabled": true,
        "schedule": p.schedule, "precheck": p.precheck});
    open_dialog(app, Some(seed));
    if let Some(d) = &mut app.routines.ask {
        d.card = Some(card.to_owned());
    }
}

/// `Make this a routine` on a finished turn: the dialog with that message as the prompt, named
/// after its first line. A schedule the message surely opens with fills the dialog and leaves the
/// prompt; otherwise the dialog asks when.
pub fn from_message(app: &mut App, message: &str) {
    app.routines = Page::default();
    let (schedule, prompt) = match leading_schedule(message) {
        Some((schedule, asked)) => (Some(schedule), asked),
        None => (None, message.trim().to_owned()),
    };
    let first = prompt.trim().lines().next().unwrap_or_default();
    let mut name: String = first.chars().take(60).collect();
    if name.len() < first.len() {
        name.truncate(name.rfind(' ').unwrap_or(name.len()));
        name.push('…');
    }
    let ask = schedule.is_none();
    let schedule = schedule.map_or_else(|| json!({"frequency": "daily"}), |s| json!(s));
    let seed = json!({"name": name, "prompt": prompt.trim(), "enabled": true,
        "schedule": schedule});
    open_dialog(app, Some(seed));
    if ask {
        app.forms.set(&field_key("time"), "");
        if let Some(d) = &mut app.routines.ask {
            d.ask_when = true;
        }
        app.forms.set_open(SET_EXACTLY, true);
    }
}

/// The dialog, where it was opened from the conversation or from the page beside it.
pub fn over_chat(app: &App, cx: &Cx, k: &Tokens, bot: &Bot) -> Option<[V; 2]> {
    let d = app.routines.ask.as_ref()?;
    Some(dialog(app, cx, k, bot, d))
}

/// The dialog opens for a new routine (`edit` none) or for `edit`.
fn open_dialog(app: &mut App, edit: Option<Value>) {
    let Some(bot) = open_bot(app) else {
        return;
    };
    let r: Routine = edit
        .as_ref()
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    let blank = edit.is_none();
    let set = |app: &mut App, name: &str, value: &str| app.forms.set(&field_key(name), value);
    set(app, "name", &r.name);
    set(app, "prompt", &r.prompt);
    set(app, "describe", "");
    set(
        app,
        "interval",
        &r.schedule
            .as_ref()
            .filter(|s| s.interval > 0)
            .map_or(1, |s| s.interval)
            .to_string(),
    );
    let frequency = edit
        .as_ref()
        .and_then(|v| v["schedule"]["frequency"].as_str())
        .unwrap_or("daily")
        .to_owned();
    let default_date = app.zone.iso_date(app.now);
    let (once_date, once_time, original_once) = if frequency == "once"
        && let Some(ms) = r
            .schedule
            .as_ref()
            .and_then(|s| s.run_at_ms)
            .filter(|&ms| ms > 0)
    {
        let date = app.zone.iso_date(ms as i64);
        // Date and time are both this Mac's, whatever zone the routine was set in.
        let time = times::clock(&app.zone, ms as i64);
        (date.clone(), time.clone(), Some((date, time, ms)))
    } else {
        let time = r
            .schedule
            .as_ref()
            .map(|s| s.time.trim())
            .filter(|t| !t.is_empty())
            .unwrap_or("09:00")
            .to_owned();
        (default_date, time, None)
    };
    set(app, "date", &once_date);
    set(app, "time", &once_time);
    set(app, "precheck", r.precheck.as_deref().unwrap_or(""));
    let schema_text = r
        .output_schema
        .as_ref()
        .and_then(|s| serde_json::to_string_pretty(s).ok())
        .unwrap_or_default();
    set(app, "output_schema", &schema_text);
    let ending = r.folder.as_ref().and_then(|f| f.ending.as_deref());
    set(app, "ending", ending.unwrap_or_default());
    set(
        app,
        "tool",
        r.watch.as_ref().map_or("", |w| w.tool.as_str()),
    );
    let args = edit
        .as_ref()
        .and_then(|v| v.get("watch"))
        .map_or_else(|| "{}".to_owned(), |w| w["arguments"].to_string());
    set(app, "args", if args == "null" { "{}" } else { &args });
    let page = (r.watch.as_ref()).and_then(|w| w.arguments["url"].as_str());
    set(app, "page", page.unwrap_or_default());
    set(
        app,
        "every",
        &r.watch.as_ref().map_or(5, |w| w.every).to_string(),
    );
    let existing_proto_schedule: Option<proto::routines::Schedule> = edit
        .as_ref()
        .and_then(|v| v.get("schedule"))
        .and_then(|s| serde_json::from_value(s.clone()).ok());
    // A week saved without days runs on the day it counts from.
    let anchor_day = existing_proto_schedule
        .as_ref()
        .filter(|s| frequency == "weekly" && s.days_of_week.is_empty())
        .and_then(|_| times::parse_date(r.anchor.as_deref()?))
        .map(|date| WEEKDAYS[times::weekday_from_monday(date)].0);
    let (limit, number) = match r.token_limit.as_ref() {
        Some(Value::Number(n)) => ("number", n.as_u64()),
        Some(Value::String(word)) if word == "none" => ("none", None),
        _ => ("default", r.cost.as_ref().and_then(|c| c.limit)),
    };
    set(app, "limit", &number.unwrap_or(200_000).to_string());
    app.routines.ask = Some(Dialog {
        limit: limit.to_owned(),
        anchor_day,
        scheduled: blank || r.schedule.is_some(),
        after: r.after.is_some(),
        watching: r.watch.is_some(),
        by_file: r.folder.is_some(),
        folder: r.folder.map_or_else(String::new, |f| f.path),
        webhook: r.webhook,
        chat: r.chat,
        frequency,
        days_of_week: match anchor_day {
            Some(day) => vec![day],
            None => existing_proto_schedule
                .as_ref()
                .map_or_else(Vec::new, |s| s.days_of_week.clone()),
        },
        month_day: existing_proto_schedule.as_ref().and_then(|s| s.month_day),
        month: existing_proto_schedule.as_ref().and_then(|s| s.month),
        timezone: existing_proto_schedule
            .as_ref()
            .and_then(|s| s.timezone.clone()),
        original_once,
        described: false,
        preview_input: String::new(),
        applied_preview: None,
        preview_error: None,
        after_bot: r.after.as_ref().map_or(String::new(), |a| a.bot.clone()),
        after_outcome: r
            .after
            .as_ref()
            .map_or("done".to_owned(), |a| a.outcome.clone()),
        connector: r
            .watch
            .as_ref()
            .map_or(String::new(), |w| w.connector.clone()),
        after_miss: r.after_miss.clone().unwrap_or_default(),
        deliver: match (&r.deliver_channel, &r.deliver_chat) {
            (Some(ch), Some(chat)) => format!("{ch}:{chat}"),
            _ => String::new(),
        },
        deliver_files: r.deliver_files,
        edit,
        error: String::new(),
        saving: false,
        ask_when: false,
        command_first: r.precheck.is_some(),
        card: None,
    });
    // What is behind "More options" is shown where the routine already uses it, so that nothing
    // it does is out of sight.
    let uses = app.routines.ask.as_ref().is_some_and(|d| {
        d.after_miss == "run"
            || !d.deliver.is_empty()
            || (!d.command_first && !typed(app, "precheck").is_empty())
    }) || !typed(app, "output_schema").is_empty();
    app.forms.set_open(MORE_OPTIONS, uses);
    // A routine that has a schedule shows it field by field, and so does one whose time is
    // still to be chosen; a new one is described in words.
    let exact = (app.routines.ask.as_ref()).is_some_and(|d| d.editing() || d.ask_when);
    app.forms.set_open(SET_EXACTLY, exact);
    app.state.unwatch(&preview_key(&bot));
    app.state.pages.saves.clear(&dialog_key(&bot));
    app.watch(Resource::new(
        key(&bot, "connectors"),
        "list_connectors",
        json!({"bot": bot}),
        &["connectors_changed"],
    ));
    app.watch(Resource::new(
        key(&bot, "permissions"),
        "get_permissions",
        json!({"bot": bot}),
        &["permissions_changed"],
    ));
    app.watch(Resource::new(
        key(&bot, "channels"),
        "get_channels",
        json!({"bot": bot}),
        &["channels_changed"],
    ));
}

fn close_dialog(app: &mut App) {
    if let Some(bot) = open_bot(app) {
        app.state.unwatch(&preview_key(&bot));
    }
    app.routines.ask = None;
}

/// Parses plain-English schedule input, applies parsed fields into the dialog form, and asks
/// `appd` (`preview_schedule`) for DST-aware next run times and IANA timezone validation.
fn on_describe_change(app: &mut App, text: &str) {
    app.forms.set(&field_key("describe"), text);
    let Some(bot) = open_bot(app) else {
        return;
    };
    let trimmed = text.trim();
    if trimmed.is_empty() {
        edit(app, |d| {
            d.described = false;
            d.preview_input.clear();
            d.applied_preview = None;
            d.preview_error = None;
        });
        app.state.unwatch(&preview_key(&bot));
        return;
    }
    if app
        .routines
        .ask
        .as_ref()
        .is_some_and(|d| d.preview_input == trimmed)
    {
        return;
    }
    app.state.unwatch(&preview_key(&bot));
    match parse_natural_schedule(trimmed, "") {
        Ok(parsed) => {
            app.forms.set(
                &field_key("interval"),
                &parsed.schedule.interval.to_string(),
            );
            app.forms.set(&field_key("time"), &parsed.schedule.time);
            let freq = proto_frequency_str(parsed.schedule.frequency).to_owned();
            let days = parsed.schedule.days_of_week;
            let month_day = parsed.schedule.month_day;
            let month = parsed.schedule.month;
            let timezone = parsed.schedule.timezone;
            edit(app, |d| {
                d.frequency = freq;
                d.days_of_week = days;
                d.month_day = month_day;
                d.month = month;
                d.timezone = timezone;
                d.described = true;
                d.preview_input = trimmed.to_owned();
                d.applied_preview = None;
                d.preview_error = None;
            });
            app.watch(Resource::new(
                preview_key(&bot),
                "preview_schedule",
                json!({"text": trimmed}),
                &[],
            ));
        }
        Err(why) => {
            edit(app, |d| {
                d.preview_input = trimmed.to_owned();
                d.applied_preview = None;
                d.preview_error = Some(why);
            });
        }
    }
}

fn typed<'a>(app: &'a App, name: &str) -> &'a str {
    app.forms.value(&field_key(name), "")
}

/// A count typed into a number field, as the page's `Number(...)` reads it.
fn count(app: &App, name: &str) -> u64 {
    typed(app, name).parse().unwrap_or(0)
}

fn parse_time_hhmm(time: &str) -> Option<(u32, u32)> {
    let b = time.as_bytes();
    if b.len() != 5 || b[2] != b':' || !b[..2].iter().chain(&b[3..]).all(u8::is_ascii_digit) {
        return None;
    }
    let hour = time[..2].parse::<u32>().ok()?;
    let minute = time[3..].parse::<u32>().ok()?;
    (hour < 24 && minute < 60).then_some((hour, minute))
}

fn time_ok(time: &str) -> bool {
    parse_time_hhmm(time).is_some()
}

/// The token limit as typed, with or without separators.
fn limit_typed(app: &App) -> Option<u64> {
    let digits: String = typed(app, "limit")
        .chars()
        .filter(|c| !matches!(c, ',' | '_' | ' '))
        .collect();
    digits.parse().ok().filter(|&n| n > 0)
}

/// The fields the browser holds the page's form to: a name and a prompt, a time of day, a count in
/// its range (or a valid date for a one-shot schedule), a connector and a tool for a watch. The
/// action is grey until they are.
fn ready(app: &App, d: &Dialog) -> bool {
    let schedule_ok = !d.scheduled
        || if d.frequency == "once" {
            times::parse_date(typed(app, "date").trim()).is_some()
                && time_ok(typed(app, "time").trim())
        } else {
            time_ok(typed(app, "time")) && (1..=1440).contains(&count(app, "interval"))
        };
    !typed(app, "name").is_empty()
        && !typed(app, "prompt").is_empty()
        && schedule_ok
        && (!d.scheduled || d.frequency != "weekly" || !d.days_of_week.is_empty())
        && (d.limit != "number" || limit_typed(app).is_some())
        && (!d.by_file || !d.folder.is_empty())
        && (!d.watching
            || (!d.connector.is_empty()
                && !typed(app, if d.page() { "page" } else { "tool" })
                    .trim()
                    .is_empty()
                && (5..=1440).contains(&count(app, "every"))))
}

/// The routine the dialog describes, as `set_routine` takes it: what the dialog does not own
/// (`id`, the schedule's time zone, what the service worked out) is sent back as it was.
fn routine_of(app: &App, d: &Dialog) -> Result<Value, String> {
    if !d.scheduled && !d.after && !d.watching && !d.by_file && !d.webhook && !d.chat {
        return Err("Choose what starts it: a schedule, another bot, a change in a web page or connected app, a file added to a folder, a web address or a chat.".to_owned());
    }
    if d.after && d.after_bot.is_empty() {
        return Err("Choose the bot it follows.".to_owned());
    }
    let mut r = d
        .edit
        .as_ref()
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    let enabled = d
        .edit
        .as_ref()
        .and_then(|v| v["enabled"].as_bool())
        .unwrap_or(true);
    r.insert("name".into(), json!(typed(app, "name")));
    r.insert("prompt".into(), json!(typed(app, "prompt")));
    r.insert("enabled".into(), json!(enabled));
    r.insert("webhook".into(), json!(d.webhook));
    r.insert("chat".into(), json!(d.chat));
    if d.after_miss.is_empty() {
        r.remove("afterMiss");
    } else {
        r.insert("afterMiss".into(), json!(d.after_miss));
    }
    match d.limit.as_str() {
        "number" => {
            r.insert("tokenLimit".into(), json!(limit_typed(app)));
        }
        "none" => {
            r.insert("tokenLimit".into(), json!("none"));
        }
        // Only a routine that had its own says it gives that up; the default needs no word.
        _ if r.contains_key("tokenLimit") => {
            r.insert("tokenLimit".into(), json!("default"));
        }
        _ => {}
    }
    let precheck = typed(app, "precheck").trim();
    if precheck.is_empty() {
        r.remove("precheck");
    } else {
        r.insert("precheck".into(), json!(precheck));
    }
    match parse_output_schema(typed(app, "output_schema"))? {
        Some(schema) => {
            r.insert("outputSchema".into(), schema);
        }
        None => {
            r.remove("outputSchema");
        }
    }
    if let Some((ch, chat)) = d.deliver.split_once(':')
        && !ch.is_empty()
        && !chat.is_empty()
    {
        r.insert("deliverChannel".into(), json!(ch));
        r.insert("deliverChat".into(), json!(chat));
    } else {
        r.remove("deliverChannel");
        r.remove("deliverChat");
    }
    if d.deliver_files && d.sends_files() {
        r.insert("deliverFiles".into(), json!(true));
    }
    if d.scheduled {
        let mut schedule = r
            .get("schedule")
            .and_then(|s| s.as_object().cloned())
            .unwrap_or_default();
        if d.frequency == "once" {
            let date_str = typed(app, "date").trim();
            let time_str = typed(app, "time").trim();
            let kept = d
                .original_once
                .as_ref()
                .filter(|(date, time, _)| date == date_str && time == time_str);
            let run_at_ms = match kept {
                Some((.., ms)) => *ms,
                _ => {
                    let (year, month, day) = times::parse_date(date_str)
                        .ok_or_else(|| "Enter a valid date (YYYY-MM-DD).".to_owned())?;
                    let (hour, minute) = parse_time_hhmm(time_str)
                        .ok_or_else(|| "Enter a valid 24-hour time (HH:MM).".to_owned())?;
                    let ms = app.zone.local_ms(year, month, day, hour, minute);
                    u64::try_from(ms)
                        .ok()
                        .filter(|&m| m > 0)
                        .ok_or_else(|| "Enter a valid date (YYYY-MM-DD) and time.".to_owned())?
                }
            };
            schedule.insert("frequency".into(), json!("once"));
            schedule.insert("interval".into(), json!(1));
            // A stored time is in the routine's own zone, which may not be this Mac's: an
            // unchanged one stays, and a changed one is worded again from the instant.
            let zoned = d.timezone.as_deref().is_some_and(|z| !z.is_empty());
            if kept.is_none() || !schedule.contains_key("time") {
                let time = if zoned { "" } else { time_str };
                schedule.insert("time".into(), json!(time));
            }
            schedule.insert("runAtMs".into(), json!(run_at_ms));
            schedule.remove("daysOfWeek");
            schedule.remove("monthDay");
            schedule.remove("month");
        } else {
            schedule.remove("runAtMs");
            schedule.insert("frequency".into(), json!(d.frequency));
            schedule.insert("interval".into(), json!(count(app, "interval")));
            schedule.insert("time".into(), json!(typed(app, "time")));
            if d.frequency == "weekly" && !d.days_of_week.is_empty() {
                schedule.insert("daysOfWeek".into(), json!(d.days_of_week));
            } else {
                schedule.remove("daysOfWeek");
            }
            if d.described {
                if matches!(d.frequency.as_str(), "monthly" | "yearly")
                    && let Some(day) = d.month_day
                {
                    schedule.insert("monthDay".into(), json!(day));
                } else {
                    schedule.remove("monthDay");
                }
                if d.frequency == "yearly"
                    && let Some(month) = d.month
                {
                    schedule.insert("month".into(), json!(month));
                } else {
                    schedule.remove("month");
                }
                if let Some(tz) = d.timezone.as_deref().filter(|t| !t.is_empty()) {
                    schedule.insert("timezone".into(), json!(tz));
                }
            }
        }
        // Naming the day it already counts from would start the count again.
        if d.anchor_day.is_some_and(|day| d.days_of_week == [day]) {
            let mut unnamed = schedule.clone();
            unnamed.remove("daysOfWeek");
            let stored = d.edit.as_ref().and_then(|v| v["schedule"].as_object());
            if stored == Some(&unnamed) {
                schedule = unnamed;
            }
        }
        r.insert("schedule".into(), Value::Object(schedule));
    } else {
        r.remove("schedule");
    }
    if d.after {
        r.insert(
            "after".into(),
            json!({"bot": d.after_bot, "outcome": d.after_outcome}),
        );
    } else {
        r.remove("after");
    }
    if d.watching {
        let (tool, arguments) = if d.page() {
            let typed = typed(app, "page").trim();
            let url = match typed.contains("://") {
                true => typed.to_owned(),
                false => format!("https://{typed}"),
            };
            if !whole_address(&url) {
                return Err("That is not the address of a web page. Copy it from the browser's address bar.".to_owned());
            }
            (PAGE_TOOL, json!({ "url": url }))
        } else {
            let arguments = watch_arguments(typed(app, "args"))?;
            (typed(app, "tool").trim(), Value::Object(arguments))
        };
        r.insert(
            "watch".into(),
            json!({"connector": d.connector, "tool": tool, "arguments": arguments,
                "every": count(app, "every")}),
        );
    } else {
        r.remove("watch");
    }
    if d.by_file {
        r.insert("folder".into(), folder::sent(app, d));
    } else {
        r.remove("folder");
    }
    Ok(Value::Object(r))
}

fn save(app: &mut App) {
    let Some(bot) = open_bot(app) else {
        return;
    };
    let Some(d) = &app.routines.ask else {
        return;
    };
    if d.saving || !ready(app, d) {
        return;
    }
    match routine_of(app, d) {
        Err(why) => {
            if let Some(d) = &mut app.routines.ask {
                d.error = why;
            }
        }
        Ok(routine) => {
            if let Some(d) = &mut app.routines.ask {
                d.error.clear();
                d.saving = true;
            }
            let key = dialog_key(&bot);
            let list = list_key(&bot);
            let mut fields = json!({"bot": bot, "routine": routine});
            let card = app.routines.ask.as_ref().and_then(|d| d.card.clone());
            let command = match card {
                Some(card) => {
                    fields["card"] = json!(card);
                    "create_proposed_routine"
                }
                None => "set_routine",
            };
            app.run(&key, command, fields, &[&list]);
        }
    }
}

/// A change to what the dialog holds that is not a text.
fn edit(app: &mut App, change: impl FnOnce(&mut Dialog)) {
    if let Some(d) = &mut app.routines.ask {
        change(d);
    }
}

/// Open while the dialog shows the fields that few routines use.
const MORE_OPTIONS: &str = "routines:dialog:more";
/// Open while the dialog shows the schedule field by field.
const SET_EXACTLY: &str = "routines:dialog:exact";

// ---- Parts the pages of notes, mail and channels share ----

/// A button of a form that sends it (`form button`: the ink's fill); grey and without a press
/// until `enabled`.
pub fn go_button(
    k: &Tokens,
    key: &str,
    label: &str,
    enabled: bool,
    press: impl Fn(&mut App) + 'static,
) -> V {
    forms::action(k, key, label, Kind::Primary, false, enabled).on_press(press)
}

/// `.badge`: how something stands, as a [`controls::tag`]: quiet, or one to look at.
pub fn badge(k: &Tokens, word: &str, quiet: bool) -> V {
    let tone = if quiet {
        weft_kit::Tone::Neutral
    } else {
        weft_kit::Tone::Warning
    };
    controls::tag(k, word, tone)
}

/// `button` in a page's own text (not on a tile): a control high, powered by [`weft_kit::Button`].
pub fn plain_button(k: &Tokens, key: &str, label: &str) -> V {
    controls::kit_cx(k.scheme, |cx| {
        weft_kit::Button::new(key.to_owned(), label)
            .variant(weft_kit::ButtonVariant::Secondary)
            .size(weft_kit::ButtonSize::Medium)
            .build(cx)
    })
    .h(FIELD_H)
    .pad_xy(SPACE_3, 0.0)
    .radius(RADIUS_M)
    .fill(k.fill())
    .hover_fill(k.fill_hover())
}

/// `<details>` on a tile or a banner: its summary (small, quiet words after the drawn arrow)
/// opens it, and `toggled` runs after the press has changed whether it is open. `pad`: the
/// summary's padding over and under its line. The summary row is the control (`Role::Summary`, key
/// `<key>/summary`, expanded while open); the whole is `Role::Disclosure` with the key `key`, and
/// `inside` is built only while it is open.
#[allow(clippy::too_many_arguments)]
pub fn disclosure(
    app: &App,
    k: &Tokens,
    key: &str,
    label: &str,
    pad: f32,
    summary: Vec<V>,
    inside: impl FnOnce() -> Vec<V>,
    toggled: impl Fn(&mut App) + 'static,
) -> V {
    let open = app.forms.is_open(key);
    let flip = key.to_owned();
    let head = controls::button(k, key.to_owned(), label, false)
        .pad_xy(0.0, pad)
        .gap(SPACE_1)
        .child(controls::chevron(open, k.fg_muted))
        .child(wrap_row().align(Align::Center).children(summary));
    controls::fold(
        key,
        head,
        open,
        move |app: &mut App, to| {
            app.forms.set_open(&flip, to);
            toggled(app);
        },
        || col().children(inside()),
    )
}

/// A label over its one box (`.fields.stack label`).
pub fn labelled(k: &Tokens, label: &str, control: V) -> V {
    col()
        .gap(SPACE_1)
        .child(words(label, SIZE_UI, LEADING, k.fg))
        .child(control)
}

// ---- Drawing ----

fn code_line(k: &Tokens, before: &str, code: &str) -> V {
    rich([span(before.to_owned()), code_span(k, code)])
        .font_size(SIZE_SMALL)
        .line_height(LEADING_SMALL)
        .color(k.fg_muted)
}

/// The reason the service gives for how the run ended: an error, except from a run that had
/// nothing to report.
pub(crate) fn reason_line(k: &Tokens, run: &Run) -> Option<V> {
    let why = run.error.as_deref().filter(|why| !why.is_empty())?;
    Some(if run.outcome == "silent" {
        addons::small(k, why)
    } else {
        addons::small_error(k, why)
    })
}

pub(crate) fn outcome_badge(k: &Tokens, run: &Run) -> V {
    badge(k, run.word(), went_well(run) || run.outcome == "skipped")
}

/// The run ended as it should: nothing in it is for the person to see to.
pub(crate) fn went_well(run: &Run) -> bool {
    matches!(run.outcome.as_str(), "sent" | "done" | "silent")
}

/// How a run began, in the row's small line.
fn by_suffix(by: Option<&str>) -> &'static str {
    match by {
        Some("user") => " (started by you)",
        Some("after") => " (after another bot)",
        Some("watch") => " (a change)",
        Some("folder") => " (new files)",
        Some("chat") => " (from a chat)",
        _ => "",
    }
}

fn tokens_text(n: u64) -> String {
    token_count(&crate::bot_settings_usage::Tally {
        input: n,
        ..Default::default()
    })
}

/// A price that is known and above nothing: rounded up to a cent, so never "$0.00".
fn money_text(micros: u64) -> String {
    cost_text(micros.div_ceil(10_000), 0)
}

/// "12,345 tokens · ≈ $0.04": the money only when every request of it had a price.
fn with_money(tokens: String, micros: Option<u64>) -> String {
    match micros.filter(|&m| m > 0) {
        Some(micros) => format!("{tokens} \u{b7} {}", money_text(micros)),
        None => tokens,
    }
}

/// What a run used.
fn used_words(run: &Run) -> Option<String> {
    let tokens = token_count(run.tokens.as_ref()?);
    Some(with_money(
        tokens,
        run.cost_micros.filter(|_| !run.unpriced),
    ))
}

/// What a month of the routine comes to, or a run of one that starts on an event.
fn estimate_words(r: &Routine) -> Option<String> {
    let cost = r.cost.as_ref()?;
    if let Some(month) = cost.month {
        let words = format!("About {} a month", tokens_text(month));
        return Some(with_money(words, cost.month_micros));
    }
    if r.schedule.is_some() {
        return None;
    }
    let words = format!("About {} a run", tokens_text(cost.per_run?));
    Some(with_money(words, cost.per_run_micros))
}

fn row_of(app: &App, k: &Tokens, cx: &Cx, bot: &Bot, r: &Routine) -> V {
    let (cal, now) = (&app.zone, app.now);
    let day = |ms: i64| times::day_time(cal, ms, now);
    let mut title = row().align(Align::Center).child(
        words(&r.name, SIZE_UI, LEADING, k.fg)
            .weight(500)
            .role(Role::Heading),
    );
    title = title.child(el().w(SPACE_1).shrink(0.0));
    // A badge is for what needs a look. A run that went as it should is said in the grey line
    // below: beside the name "Done" read as if the routine were over.
    if let Some(last) = &r.last_run
        && !went_well(last)
    {
        title = title.child(outcome_badge(k, last));
    }
    if let Some(b) = &r.backoff {
        title = title.child(badge(k, &held_text(b, cal, now), true));
    }
    let when = if let Some(w) = &r.watch {
        watch_text(w)
    } else if let Some(f) = &r.folder {
        f.text()
    } else if let Some(a) = &r.after {
        let name = app.state.bots.iter().find(|b| b.id == a.bot);
        after_text(a, name.map(|b| b.name.as_str()))
    } else if let Some(s) = &r.schedule {
        match s
            .run_at_ms
            .filter(|&ms| s.frequency == ProtoFrequency::Once && ms > 0)
        {
            // A moment the window writes is in the Mac's zone, whichever the schedule names.
            Some(ms) => schedule_words(s, Some(&day(ms as i64)), None),
            None => schedule_words(s, None, s.timezone.as_deref()),
        }
    } else {
        "Not on a schedule".to_owned()
    };
    // The card has a head (its name and when it runs, with what can be done at the end), then what
    // is wrong or worth knowing before the next run, then the small facts.
    let head = vec![title, words(&when, SIZE_SMALL, LEADING_SMALL, k.fg)];
    let mut lines: Vec<V> = Vec::new();
    let mut alerts: Vec<V> = Vec::new();
    if r.folder.is_some() {
        // A folder is looked at all the time: only why it cannot be is worth a line.
        let why = r.last_check.as_ref().and_then(|c| c.error.as_deref());
        alerts.extend(why.map(|why| addons::small_error(k, why)));
    } else if let Some(c) = &r.last_check {
        let text = check_text(c, cal, now);
        if c.error.is_some() {
            alerts.push(addons::small_error(k, &text));
        } else {
            lines.push(addons::small(k, &text));
        }
    }
    let next = r
        .backoff
        .as_ref()
        .and_then(|b| b.next_run_ms)
        .or(r.next_run_ms);
    let mut when_next = String::new();
    if r.enabled
        && let Some(next) = next
    {
        when_next = format!(
            "{}: {}",
            if r.watch.is_some() {
                "Next check"
            } else {
                "Next run"
            },
            day(next)
        );
        if r.last_run.is_some() {
            when_next.push_str(". ");
        }
    }
    if let Some(last) = &r.last_run {
        when_next.push_str(&format!(
            "Last run: {}{}",
            day(last.at_ms),
            by_suffix(last.by.as_deref())
        ));
        if went_well(last) {
            when_next.push_str(&format!(", {}", last.word().to_lowercase()));
        }
    }
    if !when_next.is_empty() {
        lines.push(addons::small(k, &when_next));
    }
    if r.enabled
        && let Some(min) = r.sleeps_after_min
    {
        alerts.push(
            addons::small(
                k,
                &format!(
                    "With nobody at it, this Mac sleeps after about {}, so it will probably be asleep then.",
                    addons::counted(min as usize, "minute", "minutes")
                ),
            )
            .color(k.warn),
        );
    }
    if let Some(last) = &r.last_run {
        alerts.extend(reason_line(k, last));
        for words in [last.why_skipped(), last.note(&app.zone, app.now)]
            .into_iter()
            .flatten()
        {
            alerts.push(addons::small(k, &words));
        }
        if let Some(used) = used_words(last) {
            lines.push(addons::small(k, &format!("Used {used}")));
        }
        if last.reason.as_deref() == Some("signed_out")
            && let Some(name) = &last.detail
        {
            let (bot_id, name) = (bot.id.clone(), name.clone());
            alerts.push(
                row().child(
                    addons::button(
                        k,
                        format!("routine-{}-signin", r.id),
                        &format!("Sign in to {name}"),
                        &format!("Sign in to {name}"),
                    )
                    .on_press(move |app: &mut App| {
                        let bot = bot_id.clone();
                        let key = act_key(&bot);
                        let saves = &mut app.state.pages.saves;
                        saves.edit(&save_key(&bot));
                        saves.edit(&dialog_key(&bot));
                        app.sign_in(&key, "sign_in_connector", json!({"bot": bot, "name": name}));
                    }),
                ),
            );
        }
    }
    if let Some(words) = estimate_words(r) {
        lines.push(addons::small(k, &words));
    }
    if let Some(cost) = &r.cost
        && let Some(limit) = cost.limit
    {
        let words = format!("Token limit: {} a day", tokens_text(limit));
        lines.push(addons::small(k, &with_money(words, cost.limit_micros)));
        if cost.today >= limit {
            alerts.push(addons::small_error(
                k,
                "At its token limit for today. It runs again tomorrow.",
            ));
            let (bot_id, id) = (bot.id.clone(), r.id.clone());
            alerts.push(
                row().child(
                    addons::button(
                        k,
                        format!("routine-{}-limit", r.id),
                        "Change limit",
                        "Change limit",
                    )
                    .on_press(move |app: &mut App| {
                        let raw = listed(app, &bot_id)
                            .and_then(|l| l.into_iter().find(|(r, _)| r.id == id))
                            .map(|(_, raw)| raw);
                        open_dialog(app, raw);
                    }),
                ),
            );
        }
    }
    // The notice has a Run now of its own.
    let mut notice_runs = false;
    if let Some(miss) = &r.miss {
        let ran_since = r.last_run.as_ref().is_some_and(|last| {
            last.at_ms as u64 > miss.due_ms
                && matches!(last.outcome.as_str(), "done" | "sent" | "silent")
        });
        notice_runs = !ran_since;
        alerts.push(crate::missed::block(
            app,
            k,
            &format!("routine-{}-missed", r.id),
            (&bot.id, &r.id),
            miss,
            ran_since,
            false,
            &key(&bot.id, "missed"),
            &list_key(&bot.id),
        ));
    }
    if let Some(count) = r.held_files {
        alerts.push(crate::missed::held_files(
            app,
            k,
            &format!("routine-{}-held", r.id),
            (&bot.id, &r.id),
            count,
            &key(&bot.id, "held"),
            &list_key(&bot.id),
        ));
    }
    if r.read_only {
        lines.push(addons::small(
            k,
            "Through Bate it only reads when it runs on its own.",
        ));
    }
    if let Some(p) = r.precheck.as_deref().filter(|p| !p.is_empty()) {
        lines.push(code_line(k, "Checks first: ", p));
    }
    if r.output_schema.is_some() {
        lines.push(addons::small(k, "Structured output schema configured"));
    }
    if r.chat {
        lines.push(addons::small(
            k,
            &format!("From a paired chat: write /run {}", r.name),
        ));
    }
    if let (Some(ch), Some(chat)) = (&r.deliver_channel, &r.deliver_chat) {
        lines.push(addons::small(
            k,
            &format!(
                "Sends reply {}to {} ({chat})",
                if r.deliver_files { "and files " } else { "" },
                channel_label(ch)
            ),
        ));
    }
    if let Some(url) = &r.hook_url {
        lines.push(code_line(k, "Web address: ", url));
    }

    let (id, bot_id) = (r.id.clone(), bot.id.clone());
    let preview = {
        let (id, bot) = (id.clone(), bot_id.clone());
        MenuItem::new("Preview").on_press(move |app: &mut App| {
            let dkey = dry_run_key(&bot, &id);
            app.routines.dry_run_open = Some(id.clone());
            app.state.unwatch(&dkey);
            app.read_now(&dkey, "test_routine", json!({"bot": bot, "routineId": id}));
        })
    };
    let test = {
        let (id, bot) = (id.clone(), bot_id.clone());
        addons::button(k, format!("routine-{id}-test"), "Run now", "Run now").on_press(
            move |app: &mut App| {
                run(
                    app,
                    &bot,
                    false,
                    "run_routine",
                    json!({"bot": bot, "routineId": id}),
                )
            },
        )
    };
    let toggle = {
        let (bot, raw_id) = (bot_id.clone(), id.clone());
        let on = r.enabled;
        move |app: &mut App| {
            let Some((_, mut raw)) =
                listed(app, &bot).and_then(|l| l.into_iter().find(|(r, _)| r.id == raw_id))
            else {
                return;
            };
            raw["enabled"] = json!(!on);
            run(
                app,
                &bot,
                true,
                "set_routine",
                json!({"bot": bot, "routine": raw}),
            );
        }
    };
    let switch = addons::switch(
        k,
        format!("routine-{id}-on"),
        &r.name,
        if r.enabled { "On" } else { "Off" },
        r.enabled,
        toggle,
    )
    .min_w(SWITCH_W + SPACE_2 + SWITCH_WORD_W);
    let menu = {
        let (edit_id, edit_bot) = (id.clone(), bot_id.clone());
        let (del_id, del_bot) = (id.clone(), bot_id.clone());
        addons::row_menu(
            app,
            cx,
            k,
            &format!("routine-{id}"),
            &r.name,
            vec![
                MenuItem::new("Edit…").on_press(move |app: &mut App| {
                    let raw = listed(app, &edit_bot)
                        .and_then(|l| l.into_iter().find(|(r, _)| r.id == edit_id))
                        .map(|(_, raw)| raw);
                    open_dialog(app, raw);
                }),
                preview,
                MenuItem::new("Delete").on_press(move |app: &mut App| {
                    run(
                        app,
                        &del_bot,
                        false,
                        "delete_routine",
                        json!({"bot": del_bot, "routineId": del_id}),
                    )
                }),
            ],
        )
    };
    let mut more = Vec::new();
    if !r.id.is_empty() && app.routines.dry_run_open.as_deref() == Some(r.id.as_str()) {
        more.push(dry_run_preview(app, k, &bot.id, &r.id));
    }
    if !r.id.is_empty() {
        // Side by side while shut; an open one takes a line of its own, with what it holds.
        let runs = past_runs(app, k, &bot.id, &r.id);
        let pad = notepad(cx, app, k, &bot.id, &r.id);
        let whole = |key: String, part: V| {
            if app.forms.is_open(&key) {
                part.w_full()
            } else {
                part
            }
        };
        more.push(
            wrap_row()
                .gap(SPACE_4)
                .child(whole(runs_open(&bot.id, &r.id), runs))
                .child(whole(notepad_open(&bot.id, &r.id), pad)),
        );
    }
    let top = addons::tile_line(
        addons::what_of(head),
        (!notice_runs)
            .then_some(test)
            .into_iter()
            .chain([switch, menu])
            .collect(),
    )
    .align(Align::Start);
    // What is wrong is said and answered one thing after another; the facts are one block of words.
    let body = [(alerts, SPACE_2), (lines, SPACE_0)]
        .into_iter()
        .filter(|(group, _)| !group.is_empty())
        .map(|(group, gap)| col().gap(gap).children(group));
    addons::tile(k, format!("routine-{id}"), top, body.chain(more).collect())
}

/// Inline preview card for a `test_routine` dry-run result.
fn dry_run_preview(app: &App, k: &Tokens, bot: &str, id: &str) -> V {
    let dkey = dry_run_key(bot, id);
    let close_bot = bot.to_owned();
    let close_id = id.to_owned();
    let close = addons::button(
        k,
        format!("routine-{id}-dry-run-close"),
        "Close the preview",
        "Close",
    )
    .on_press(move |app: &mut App| {
        app.routines.dry_run_open = None;
        app.state.unwatch(&dry_run_key(&close_bot, &close_id));
    });
    let mut body = col()
        .key(format!("routine-{id}-dry-run-panel"))
        .pad(SPACE_3)
        .gap(SPACE_2)
        .radius(RADIUS_M)
        .fill(k.bg_soft_2);
    if let Some(why) = app.state.pages.error(&dkey) {
        return body
            .child(
                row()
                    .gap(SPACE_2)
                    .align(Align::Center)
                    .child(
                        words("Dry-run failed", SIZE_UI, LEADING, k.fg)
                            .weight(WEIGHT_STRONG)
                            .w(0.0)
                            .grow(1.0),
                    )
                    .child(close),
            )
            .child(addons::small_error(k, why));
    }
    let Some(res) = app.state.pages.value::<DryRunResult>(&dkey) else {
        return body.child(
            row()
                .gap(SPACE_2)
                .align(Align::Center)
                .child(
                    words("Getting the preview…", SIZE_UI, LEADING, k.fg_muted)
                        .w(0.0)
                        .grow(1.0),
                )
                .child(close),
        );
    };
    let verdict = if res.would_run {
        badge(k, "Would run", true)
    } else {
        badge(k, "Would skip", false)
    };
    body = body.child(
        row()
            .gap(SPACE_2)
            .align(Align::Center)
            .child(words("Dry-run preview", SIZE_UI, LEADING, k.fg).weight(WEIGHT_STRONG))
            .child(verdict)
            .child(el().w(0.0).grow(1.0))
            .child(close),
    );
    if !res.would_run
        && let Some(why) = skip_why(res.reason.as_deref(), res.detail.as_deref())
    {
        body = body.child(addons::small(k, &why));
    }
    if let Some(next_ms) = res.next_run_ms {
        body = body.child(addons::small(
            k,
            &format!(
                "Next scheduled run: {}",
                times::day_time(&app.zone, next_ms, app.now)
            ),
        ));
    }
    if let Some(watch) = res.watch_output.as_deref().filter(|s| !s.is_empty()) {
        body = body.child(forms::named(
            addons::small(k, "Watch output:"),
            vec![addons::small_code(k, watch)],
        ));
    }
    if let Some(pre) = res.precheck_output.as_deref().filter(|s| !s.is_empty()) {
        body = body.child(forms::named(
            addons::small(k, "Precheck output:"),
            vec![addons::small_code(k, pre)],
        ));
    }
    if let Some(prompt) = res.rendered_prompt.as_deref().filter(|s| !s.is_empty()) {
        body = body.child(forms::named(
            addons::small(k, "Rendered prompt:"),
            vec![
                col()
                    .pad(SPACE_2)
                    .radius(RADIUS_S)
                    .fill(k.bg_field)
                    .child(words(prompt, SIZE_SMALL, LEADING_SMALL, k.fg)),
            ],
        ));
    }
    body
}

fn save_notepad_entry(app: &mut App, bot: &str, id: &str) {
    let key_name = app
        .forms
        .value(&notepad_key_field(bot, id), "")
        .trim()
        .to_owned();
    if !valid_notepad_key(&key_name) {
        app.routines.notepad_error.insert(
            id.to_owned(),
            "Key must be 1 to 64 ASCII letters, digits, `.`, `_`, or `-`.".to_owned(),
        );
        return;
    }
    let val = app.forms.value(&notepad_val_field(bot, id), "").to_owned();
    app.routines.notepad_error.remove(id);
    let save_k = notepad_save_key(bot, id);
    let list_k = notepad_list_key(bot, id);
    app.state.pages.saves.edit(&save_k);
    app.run(
        &save_k,
        "set_routine_notepad",
        json!({"bot": bot, "routine": id, "key": key_name, "value": val}),
        &[&list_k],
    );
}

/// Durable routine scratchpad/notepad disclosure (`get_routine_notepad` / `set_routine_notepad`).
fn notepad(cx: &Cx, app: &App, k: &Tokens, bot: &str, id: &str) -> V {
    let (toggle_bot, toggle_id) = (bot.to_owned(), id.to_owned());
    disclosure(
        app,
        k,
        &notepad_open(bot, id),
        "Notepad",
        0.0,
        vec![addons::summary_text(k, "Notepad")],
        || {
            let list_k = notepad_list_key(bot, id);
            let save_k = notepad_save_key(bot, id);
            let key_f = notepad_key_field(bot, id);
            let val_f = notepad_val_field(bot, id);
            let pages = &app.state.pages;
            let mut out = Vec::new();
            if let Some(why) = pages.error(&list_k) {
                out.push(forms::error(k, why).pad_xy(0.0, SPACE_2));
            }
            match pages.value::<NotepadListed>(&list_k) {
                None if pages.error(&list_k).is_none() => {
                    out.push(addons::note(k, "Loading notepad…").pad_xy(0.0, SPACE_2));
                }
                None => {}
                Some(listed) if listed.entries.is_empty() => {
                    out.push(
                        addons::note(k, "No notepad entries yet. Entries persist across runs.")
                            .pad_xy(0.0, SPACE_2),
                    );
                }
                Some(listed) => {
                    out.push(addons::inner_rows(
                        listed
                            .entries
                            .iter()
                            .map(|entry| {
                                let (eb, ei, ek, ev) = (
                                    bot.to_owned(),
                                    id.to_owned(),
                                    entry.key.clone(),
                                    entry.value.clone(),
                                );
                                let (cb, ci, ck) = (
                                    bot.to_owned(),
                                    id.to_owned(),
                                    entry.key.clone(),
                                );
                                let edit_btn = addons::button(
                                    k,
                                    format!("routine-{id}-notepad-edit-{}", entry.key),
                                    &format!("Edit {}", entry.key),
                                    "Edit",
                                )
                                .on_press(move |app: &mut App| {
                                    app.forms.set(&notepad_key_field(&eb, &ei), &ek);
                                    app.forms.set(&notepad_val_field(&eb, &ei), &ev);
                                });
                                let clear_btn = forms::action(
                                    k,
                                    format!("routine-{id}-notepad-clear-{}", entry.key),
                                    "Clear",
                                    Kind::Danger,
                                    true,
                                    true,
                                )
                                .on_press(move |app: &mut App| {
                                    let sk = notepad_save_key(&cb, &ci);
                                    let lk = notepad_list_key(&cb, &ci);
                                    app.state.pages.saves.edit(&sk);
                                    app.run(
                                        &sk,
                                        "set_routine_notepad",
                                        json!({"bot": cb, "routine": ci, "key": ck, "value": Value::Null}),
                                        &[&lk],
                                    );
                                });
                                let when = times::day_time(&app.zone, entry.updated_at, app.now);
                                addons::inner_line(vec![
                                    forms::named(
                                        row()
                                            .gap(SPACE_2)
                                            .align(Align::Center)
                                            .child(addons::small_code(k, &entry.key))
                                            .child(addons::small(k, &when)),
                                        vec![words(&entry.value, SIZE_SMALL, LEADING_SMALL, k.fg)],
                                    )
                                    .w(0.0)
                                    .grow(1.0),
                                    edit_btn,
                                    clear_btn,
                                ])
                            })
                            .collect(),
                    ));
                }
            }
            let (sb, si) = (bot.to_owned(), id.to_owned());
            let (sb2, si2) = (bot.to_owned(), id.to_owned());
            let mut form = col()
                .key(format!("routine-{id}-notepad-form"))
                .pad_xy(0.0, SPACE_2)
                .gap(SPACE_2)
                .child(labelled(
                    k,
                    "Key",
                    forms::field(app, k, &key_f, "Notepad key", "")
                        .placeholder("last_seen_id")
                        .max_len(64)
                        .on_submit(move |app: &mut App, _| save_notepad_entry(app, &sb, &si))
                        .build(cx)
                        .w_full(),
                ))
                .child(labelled(
                    k,
                    "Value",
                    forms::area(app, k, &val_f, "Notepad value", "", 3)
                        .placeholder("Value remembered across routine runs")
                        .build(cx),
                ));
            let mut buttons = vec![
                forms::action(
                    k,
                    format!("routine-{id}-notepad-save"),
                    "Save entry",
                    Kind::Primary,
                    true,
                    true,
                )
                .on_press(move |app: &mut App| save_notepad_entry(app, &sb2, &si2)),
            ];
            if let Some(saved) = forms::saved(app, k, &save_k) {
                buttons.push(saved);
            }
            form = form.child(forms::actions(buttons));
            if let Some(err) = app
                .routines
                .notepad_error
                .get(id)
                .map(String::as_str)
                .or_else(|| pages.saves.error(&save_k))
            {
                form = form.child(addons::small_error(k, err));
            }
            out.push(form);
            out
        },
        move |app: &mut App| {
            let open = app.forms.is_open(&notepad_open(&toggle_bot, &toggle_id));
            let lk = notepad_list_key(&toggle_bot, &toggle_id);
            if open {
                app.watch(Resource::new(
                    lk,
                    "get_routine_notepad",
                    json!({"bot": toggle_bot, "routine": toggle_id}),
                    &["routines_changed"],
                ));
            } else {
                app.state.unwatch(&lk);
            }
        },
    )
}

/// `PastRuns`: a closed disclosure under the row, one line for each run.
fn past_runs(app: &App, k: &Tokens, bot: &str, id: &str) -> V {
    let (toggle_bot, toggle_id) = (bot.to_owned(), id.to_owned());
    disclosure(
        app,
        k,
        &runs_open(bot, id),
        "Past runs",
        0.0,
        vec![addons::summary_text(k, "Past runs")],
        || {
            let key = format!("{}list", runs_prefix(bot, id));
            let pages = &app.state.pages;
            let mut out = Vec::new();
            if let Some(why) = pages.error(&key) {
                out.push(forms::error(k, why).pad_xy(0.0, SPACE_2));
            }
            match pages.value::<Runs>(&key) {
                None if pages.error(&key).is_none() => {
                    out.push(addons::note(k, "Loading runs…").pad_xy(0.0, SPACE_2));
                }
                None => {}
                Some(runs) if runs.runs.is_empty() => {
                    out.push(addons::note(k, "No runs yet.").pad_xy(0.0, SPACE_2));
                }
                Some(runs) => {
                    out.push(addons::inner_rows(
                        runs.runs
                            .iter()
                            .map(|x| {
                                let mut parts = vec![words(
                                    times::day_time(&app.zone, x.at_ms, app.now),
                                    SIZE_UI,
                                    LEADING,
                                    k.fg,
                                )];
                                parts.extend(reason_line(k, x));
                                if let Some(used) = used_words(x) {
                                    parts.push(addons::small(k, &used));
                                }
                                for words in [x.why_skipped(), x.note(&app.zone, app.now)]
                                    .into_iter()
                                    .flatten()
                                {
                                    parts.push(addons::small(k, &words));
                                }
                                match x.by.as_deref() {
                                    Some("user") => parts.push(addons::small(k, "Started by you")),
                                    Some("after") => {
                                        parts.push(addons::small(k, "Started after another bot"))
                                    }
                                    Some("chat") => {
                                        parts.push(addons::small(k, "Started from a chat"))
                                    }
                                    _ => {}
                                }
                                parts.push(
                                    row()
                                        .grow(1.0)
                                        .justify(Justify::End)
                                        .child(outcome_badge(k, x)),
                                );
                                let mut lines = vec![addons::inner_line(parts)];
                                if let Some(result) = &x.structured_output {
                                    lines.push(result_view(app, k, bot, id, x, result));
                                }
                                col().children(lines)
                            })
                            .collect(),
                    ));
                    let (f_bot, f_id) = (bot.to_owned(), id.to_owned());
                    out.push(
                        // Its words start where the lines of the runs do.
                        row().pad_xy(0.0, SPACE_1).margin_start(-SPACE_2).child(
                            controls::ghost(
                                k,
                                format!("routine-filmstrip-{id}"),
                                "Step filmstrip",
                                "Step filmstrip",
                                false,
                            )
                            .on_press(move |app: &mut App| {
                                crate::filmstrip::open_for_routine(app, &f_bot, &f_id);
                            }),
                        ),
                    );
                }
            }
            out
        },
        move |app: &mut App| {
            // `disclosure` has flipped it; the runs are watched while it is open.
            let open = app.forms.is_open(&runs_open(&toggle_bot, &toggle_id));
            let watched = app
                .state
                .pages
                .is_watched(&format!("{}list", runs_prefix(&toggle_bot, &toggle_id)));
            if open != watched {
                if open {
                    app.watch(Resource::new(
                        format!("{}list", runs_prefix(&toggle_bot, &toggle_id)),
                        "list_routine_runs",
                        json!({"bot": toggle_bot, "routineId": toggle_id}),
                        &["routines_changed"],
                    ));
                } else {
                    app.state.unwatch(&runs_prefix(&toggle_bot, &toggle_id));
                }
            }
        },
    )
}

/// Most characters of a result on its one line.
const RESULT_LINE_CHARS: usize = 120;

/// A run's structured result: its one line, which opens to the whole of it as indented JSON, and
/// what changed since the run before.
fn result_view(app: &App, k: &Tokens, bot: &str, id: &str, run: &Run, result: &Value) -> V {
    let compact = result.to_string();
    let line = match compact.char_indices().nth(RESULT_LINE_CHARS) {
        Some((i, _)) => format!("Result: {}…", &compact[..i]),
        None => format!("Result: {compact}"),
    };
    let mut out = vec![addons::details(
        app,
        k,
        &key(bot, &format!("run-result:{id}:{}", run.at_ms)),
        "Result",
        vec![addons::summary_text(k, &line)],
        || {
            let whole = serde_json::to_string_pretty(result).unwrap_or(compact.clone());
            vec![
                controls::mono(&whole, SIZE_SMALL, LEADING_SMALL, k.fg)
                    .selectable()
                    .pad_xy(0.0, SPACE_1),
            ]
        },
    )];
    if let Some(diff) = &run.diff {
        out.push(addons::small(k, "Changed since last run"));
        if diff.changes.is_empty() {
            out.push(addons::small(k, "Nothing changed."));
        }
        for c in &diff.changes {
            let what = match (&c.before, &c.after) {
                (Some(before), Some(after)) => format!("changed from {before} to {after}"),
                (None, Some(after)) => format!("added {after}"),
                (Some(before), None) => format!("removed {before}"),
                (None, None) => "changed".to_owned(),
            };
            out.push(
                rich([span(c.path.clone()).mono(), span(format!(" {what}"))])
                    .font_size(SIZE_SMALL)
                    .line_height(LEADING_SMALL)
                    .color(k.fg_muted)
                    .selectable(),
            );
        }
        if diff.truncated {
            out.push(addons::small(k, "More changes are not shown."));
        }
    }
    col().pad_xy(0.0, SPACE_1).children(out)
}

fn later_rows(app: &App, k: &Tokens, bot: &str, later: &[Later]) -> V {
    addons::rows(
        later
            .iter()
            .map(|l| {
                let (bot, id) = (bot.to_owned(), l.id);
                addons::tile(
                    k,
                    format!("later-{id}"),
                    addons::tile_line(
                        addons::what(
                            k,
                            &times::day_time(&app.zone, l.due_ms, app.now),
                            vec![addons::small(k, &l.note)],
                        ),
                        vec![
                            addons::button(
                                k,
                                format!("later-{id}-cancel"),
                                &format!("Cancel the later turn: {}", l.note),
                                "Cancel",
                            )
                            .on_press(move |app: &mut App| {
                                run(
                                    app,
                                    &bot,
                                    false,
                                    "cancel_later",
                                    json!({"bot": bot, "later": id}),
                                )
                            }),
                        ],
                    ),
                    Vec::new(),
                )
            })
            .collect(),
    )
}

/// The screen's body, under its header.
pub fn body(app: &App, cx: &Cx, k: &Tokens, bot: &Bot) -> V {
    let pages = &app.state.pages;
    let routines = listed(app, &bot.id);
    let list_error = pages.error(&list_key(&bot.id));
    let mut flow = Flow::new();
    if routines.is_none() && list_error.is_none() {
        flow.p(addons::note(k, "Loading routines…"));
    }
    match &routines {
        Some(routines) if routines.is_empty() => {
            flow.push(
                SPACE_2,
                SPACE_2,
                col()
                    .align(Align::Center)
                    .gap(SPACE_2)
                    .child(
                        words(
                            "A routine is a prompt the bot gets by itself: on a schedule, from a web address or from a chat.",
                            SIZE_UI,
                            LEADING,
                            k.fg_muted,
                        )
                        .text_align(TextAlign::Center),
                    )
                    .child(
                        plain_button(k, "routines-new", "New routine")
                            .on_press(|app: &mut App| open_dialog(app, None)),
                    ),
            );
        }
        Some(routines) => {
            flow.push(
                SPACE_3,
                SPACE_2,
                addons::rows(
                    routines
                        .iter()
                        .map(|(r, _)| row_of(app, k, cx, bot, r))
                        .collect(),
                ),
            );
        }
        None => {}
    }
    let failed = list_error
        .filter(|_| routines.is_none())
        .or_else(|| pages.saves.error(&act_key(&bot.id)))
        .or_else(|| pages.saves.error(&save_key(&bot.id)));
    if let Some(why) = failed {
        flow.p(addons::error_line(k, why).key("routines-error"));
    }
    if let Some(strip_panel) = crate::filmstrip::panel(app, cx, k) {
        flow.push(SPACE_2, SPACE_2, strip_panel);
    }
    let later: Vec<Later> = pages
        .get(&key(&bot.id, "later"))
        .and_then(|v| serde_json::from_value(v["later"].clone()).ok())
        .unwrap_or_default();
    if !later.is_empty() {
        addons::head(&mut flow, k, "Later turns", Vec::new());
        flow.p(addons::note(
            k,
            "Turns that start by themselves. Each runs once, when it is due, or when the bot is free after that.",
        ));
        flow.push(SPACE_2, SPACE_2, later_rows(app, k, &bot.id, &later));
    }
    col()
        .grow(1.0)
        .h(0.0)
        .child(crate::panel::tools(
            k,
            "What it does by itself",
            head_actions(app, k, bot),
        ))
        .child(crate::panel::page("routines-page", flow.flush().col()))
}

// ---- The dialog (`Sheet.tsx` with fields as its children) ----

/// A checkbox and its words, powered by [`weft_kit::Checkbox`].
pub(crate) fn check(
    k: &Tokens,
    key: &str,
    label: &str,
    on: bool,
    enabled: bool,
    flip: impl Fn(&mut App) + 'static,
) -> V {
    let flip = std::rc::Rc::new(flip);
    controls::kit_cx_check(k, |cx| {
        weft_kit::Checkbox::new(key.to_owned(), label)
            .state(weft_kit::Check::from(on))
            .disabled(!enabled)
            .on_change(move |app: &mut App, _, _| flip(app))
            .build(cx)
    })
}

fn note(k: &Tokens, s: &str) -> V {
    addons::note(k, s)
}

/// When the routine the dialog holds runs, in words, with its time zone. Nothing while the
/// fields do not yet say it.
fn runs(app: &App, d: &Dialog) -> Option<String> {
    if !time_ok(typed(app, "time").trim()) {
        return None;
    }
    if d.frequency == "once" {
        let date = typed(app, "date").trim();
        times::parse_date(date)?;
        let time = typed(app, "time").trim();
        let schedule = proto::routines::Schedule {
            frequency: ProtoFrequency::Once,
            interval: 1,
            days_of_week: Vec::new(),
            month_day: None,
            month: None,
            time: time.to_owned(),
            timezone: None,
            run_at_ms: None,
        };
        let at = format!("on {date} at {time}");
        return Some(format!(
            "Runs: {}",
            schedule_words(&schedule, Some(&at), None)
        ));
    }
    let routine = routine_of(app, d).ok()?;
    let schedule: proto::routines::Schedule =
        serde_json::from_value(routine["schedule"].clone()).ok()?;
    Some(format!(
        "Runs: {}",
        schedule_words(&schedule, None, schedule.timezone.as_deref())
    ))
}

const WEEKDAYS: [(Weekday, &str, &str); 7] = [
    (Weekday::Mon, "mon", "Mon"),
    (Weekday::Tue, "tue", "Tue"),
    (Weekday::Wed, "wed", "Wed"),
    (Weekday::Thu, "thu", "Thu"),
    (Weekday::Fri, "fri", "Fri"),
    (Weekday::Sat, "sat", "Sat"),
    (Weekday::Sun, "sun", "Sun"),
];

/// The days of a weekly schedule: at least one.
fn weekdays(k: &Tokens, chosen: &[Weekday]) -> V {
    wrap_row()
        .gap(SPACE_3)
        .line_gap(SPACE_2)
        .children(WEEKDAYS.map(|(day, key, word)| {
            check(
                k,
                &format!("routines-day-{key}"),
                word,
                chosen.contains(&day),
                true,
                move |app| {
                    edit(app, |d| {
                        match d.days_of_week.iter().position(|x| *x == day) {
                            Some(at) => drop(d.days_of_week.remove(at)),
                            None => d.days_of_week.push(day),
                        }
                        d.days_of_week.sort();
                    })
                },
            )
        }))
}

fn precheck_fields(flow: &mut Flow, app: &App, cx: &Cx, k: &Tokens) {
    let key = field_key("precheck");
    let label = "Check first, with a command";
    // A command saved on several lines is shown on them: one line would hide where they end.
    let field = match typed(app, "precheck").contains('\n') {
        true => forms::area(app, k, &key, label, "", 3),
        false => forms::field(app, k, &key, label, "").on_submit(|app, _| save(app)),
    };
    flow.push(
        SPACE_3,
        SPACE_3,
        labelled(k, label, field.max_len(500).build(cx)),
    );
    if !typed(app, "precheck").trim().is_empty() {
        flow.p(note(
            k,
            "Runs before each run, without a model, in the bot's folder and under its limits. If it ends with 0, the bot runs and gets what it printed; any other end skips the run. Saving allows exactly this command for this routine, without asking again.",
        ));
    }
}

fn dialog(app: &App, cx: &Cx, k: &Tokens, bot: &Bot, d: &Dialog) -> [V; 2] {
    let sx = Ctx {
        app,
        ui: cx,
        k,
        bot,
    };
    let mut flow = Flow::new();
    let submit = |app: &mut App, _: &mut weft::Act| save(app);
    flow.push(
        SPACE_3,
        SPACE_3,
        labelled(
            k,
            "Name",
            forms::field(app, k, &field_key("name"), "Name", "")
                .max_len(80)
                .on_submit(submit)
                .build(cx),
        ),
    );
    flow.push(
        SPACE_3,
        SPACE_3,
        labelled(
            k,
            "Prompt",
            forms::area(app, k, &field_key("prompt"), "Prompt", "", 4)
                .max_len(8000)
                .build(cx),
        ),
    );
    if d.command_first {
        precheck_fields(&mut flow, app, cx, k);
    }
    flow.push(SPACE_3, SPACE_1, sheet_heading(k, "What starts it"));
    // One row of choices: a routine may have more than one of them.
    flow.push(SPACE_3, SPACE_3, starts(k, d));
    if d.scheduled {
        flow.push(
            SPACE_3,
            SPACE_3,
            labelled(
                k,
                "Describe schedule",
                forms::field(app, k, &field_key("describe"), "Describe schedule", "")
                    .placeholder("e.g. every weekday at 9:30 AM America/New_York")
                    .max_len(160)
                    .on_change(|app: &mut App, _, new| on_describe_change(app, new))
                    .on_submit(submit)
                    .build(cx),
            ),
        );
        if !d.preview_input.is_empty() {
            flow.push(SPACE_2, SPACE_3, schedule_preview_banner(app, k, bot, d));
        } else if let Some(said) = runs(app, d) {
            flow.push(SPACE_2, SPACE_3, note(k, &said).key("routines-dialog-runs"));
        } else if d.ask_when {
            flow.push(SPACE_2, SPACE_3, note(k, "Choose when it runs."));
        }
        // The words above say it in one line; the fields that say it exactly are behind their
        // own disclosure, open while they are what is missing something.
        let missing = d.frequency == "weekly" && d.days_of_week.is_empty();
        let mut exact = Flow::new();
        // One of a unit is said as one.
        let units = FREQUENCIES.map(|(value, words)| {
            let one = count(app, "interval") == 1 && value != "once";
            (
                value,
                if one {
                    words.trim_end_matches('s')
                } else {
                    words
                },
            )
        });
        let unit_select = forms::select(
            app,
            cx,
            &field_key("unit"),
            "Unit",
            &units,
            &d.frequency,
            |app, v| {
                let v = v.to_owned();
                if v == "once" && typed(app, "date").trim().is_empty() {
                    let today = app.zone.iso_date(app.now);
                    app.forms.set(&field_key("date"), &today);
                }
                edit(app, |d| d.frequency = v)
            },
        )
        .w(CONTROL_W_SHORT);
        // Each field is about as wide as what goes in it.
        let time = |label: &str| {
            row().child(
                forms::field(app, k, &field_key("time"), label, "")
                    .placeholder("09:00")
                    .max_len(5)
                    .on_submit(submit)
                    .build(cx)
                    .w(CONTROL_W_SHORT),
            )
        };
        let line = |first: V, at: &str| {
            wrap_row()
                .gap(SPACE_4)
                .line_gap(SPACE_2)
                .child(first)
                .child(labelled(k, at, time(at)))
        };
        let amount = |field: V| {
            row()
                .gap(SPACE_2)
                .pad_xy(0.0, SPACE_1)
                .align(Align::Center)
                .child(field.w(CONTROL_W_SHORT))
                .child(unit_select)
        };
        if d.frequency == "once" {
            let date = forms::field(app, k, &field_key("date"), "Date", "")
                .placeholder("YYYY-MM-DD")
                .max_len(10)
                .on_submit(submit)
                .build(cx);
            exact.push(
                SPACE_3,
                SPACE_3,
                line(labelled(k, "Date", amount(date)), "At"),
            );
        } else {
            let every = forms::number(app, k, &field_key("interval"), "Repeat every", "").build(cx);
            let at = match d.frequency.as_str() {
                "minutes" | "hourly" => "From",
                _ => "At",
            };
            exact.push(
                SPACE_3,
                SPACE_3,
                line(labelled(k, "Repeat every", amount(every)), at),
            );
            if d.frequency == "weekly" {
                exact.push(
                    SPACE_3,
                    SPACE_3,
                    labelled(k, "On", weekdays(k, &d.days_of_week)),
                );
            }
        }
        flow.push(
            SPACE_2,
            SPACE_2,
            disclosure(
                app,
                k,
                SET_EXACTLY,
                "Set exactly",
                SPACE_1,
                vec![words("Set exactly", SIZE_UI, LEADING, k.fg).weight(WEIGHT_STRONG)],
                move || vec![exact.col()],
                |_| {},
            ),
        );
        if missing {
            flow.p(note(k, "Choose at least one day."));
        }
    }
    if d.after {
        let others: Vec<(&str, &str)> = app
            .state
            .bots
            .iter()
            .filter(|b| b.id != bot.id)
            .map(|b| (b.id.as_str(), b.name.as_str()))
            .collect();
        flow.push(
            SPACE_3,
            SPACE_3,
            labelled(
                k,
                "Bot",
                forms::select(
                    app,
                    cx,
                    &field_key("after-bot"),
                    "Choose a bot",
                    &others,
                    &d.after_bot,
                    |app, v| {
                        let v = v.to_owned();
                        edit(app, |d| d.after_bot = v)
                    },
                ),
            ),
        );
        flow.push(
            SPACE_3,
            SPACE_3,
            labelled(
                k,
                "When its turn",
                forms::select(
                    app,
                    cx,
                    &field_key("outcome"),
                    "When its turn",
                    &OUTCOMES,
                    &d.after_outcome,
                    |app, v| {
                        let v = v.to_owned();
                        edit(app, |d| d.after_outcome = v)
                    },
                ),
            ),
        );
        flow.p(note(
            k,
            "The routine gets the bot's last line in front of its prompt. A chain of these starts stops after 3 steps, and the routine starts at most 20 times an hour. A bot that is paused or busy is skipped.",
        ));
    }
    if d.watching {
        watch_fields(&mut flow, app, cx, k, bot, d);
    }
    if d.by_file {
        folder::fields(&mut flow, app, cx, k, d);
    }
    if d.webhook {
        flow.p(note(
            k,
            "The address is shown under the routine. Anyone on this Mac who knows it can start the routine. For a new address, turn this off and save, then turn it on and save.",
        ));
    }
    if d.chat {
        flow.p(note(
            k,
            "From Telegram, Discord or Slack: write /run and the routine's name in a paired chat.",
        ));
    }
    limit_fields(&mut flow, app, cx, k, d);
    // The rest is for few routines: it is built apart and put behind "More options".
    let mut common = flow;
    let mut flow = Flow::new();
    if !d.command_first {
        precheck_fields(&mut flow, app, cx, k);
    }
    flow.push(
        SPACE_3,
        SPACE_3,
        labelled(
            k,
            "Output schema (JSON, optional)",
            forms::area(
                app,
                k,
                &field_key("output_schema"),
                "Output schema (JSON, optional)",
                "",
                4,
            )
            .placeholder(
                "{\"type\": \"object\", \"properties\": {\"summary\": {\"type\": \"string\"}}}",
            )
            .build(cx),
        ),
    );
    if !typed(app, "output_schema").trim().is_empty() {
        flow.p(note(
            k,
            "When set, the routine validates its final structured output against this JSON Schema object and forwards it to downstream routines.",
        ));
    }
    let paired = paired_chats_of(app, &bot.id);
    let replies = !paired.is_empty() || !d.deliver.is_empty();
    if replies {
        let mut owned: Vec<(String, String)> =
            vec![(String::new(), "Nowhere (Bate only)".to_owned())];
        owned.extend(paired);
        if !d.deliver.is_empty() && !owned.iter().any(|(v, _)| v == &d.deliver) {
            owned.push((d.deliver.clone(), d.deliver.clone()));
        }
        let choices: Vec<(&str, &str)> = owned
            .iter()
            .map(|(v, l)| (v.as_str(), l.as_str()))
            .collect();
        flow.push(
            SPACE_3,
            SPACE_3,
            labelled(
                k,
                "Send final reply to",
                forms::select(
                    app,
                    cx,
                    &field_key("deliver"),
                    "Nowhere (Bate only)",
                    &choices,
                    &d.deliver,
                    |app, v| {
                        let v = v.to_owned();
                        // What was allowed was allowed for the chat it said.
                        edit(app, |d| {
                            d.deliver_files &= d.deliver == v;
                            d.deliver = v;
                        })
                    },
                ),
            ),
        );
        if d.sends_files() {
            flow.push(
                SPACE_2,
                SPACE_2,
                check(
                    k,
                    "routines-files",
                    "Send files there without asking",
                    d.deliver_files,
                    true,
                    |app| edit(app, |d| d.deliver_files = !d.deliver_files),
                ),
            );
        }
    }
    if d.scheduled {
        after_miss_field(&mut flow, app, cx, k, d);
    }
    // The line under the summary names what is inside, and nothing else.
    let mut inside = Vec::new();
    if !d.command_first {
        inside.push("a check first");
    }
    inside.push("output format");
    if replies {
        inside.push("where the reply goes");
    }
    if d.scheduled {
        inside.push("missed times");
    }
    let inside = format!(" — {}", inside.join(", "));
    common.push(
        SPACE_3,
        0.0,
        disclosure(
            app,
            k,
            MORE_OPTIONS,
            "More options",
            SPACE_1,
            vec![
                words("More options", SIZE_UI, LEADING, k.fg).weight(WEIGHT_STRONG),
                words(&inside, SIZE_SMALL, LEADING_SMALL, k.fg_muted),
            ],
            move || vec![flow.col()],
            |_| {},
        ),
    );
    let flow = common;
    let error = if d.error.is_empty() {
        app.state
            .pages
            .saves
            .error(&dialog_key(&bot.id))
            .map(str::to_owned)
    } else {
        Some(d.error.clone())
    };
    let error = error.map(|why| addons::error_line(k, &why).key("routines-dialog-error"));
    let can = ready(app, d) && !d.saving;
    let label = if d.editing() { "Save" } else { "Add" };
    let go = go_button(k, "routines-go", label, can, save);
    let actions = row()
        .gap(SPACE_2)
        .align(Align::Center)
        .child(
            forms::action(k, "routines-cancel", "Cancel", Kind::Ghost, false, true)
                .on_press(|app: &mut App| close_dialog(app)),
        )
        .child(go);
    sheet(
        sx,
        "routines-dialog".to_owned(),
        if d.editing() {
            "Edit routine"
        } else {
            "New routine"
        },
        flow,
        error,
        actions,
        Some(field_key("name")),
        close_dialog,
    )
}

/// The things that can start a routine, side by side. A schedule, another bot, a watched app and
/// a folder shut each other out; a web address and a paired chat go with any of them.
fn starts(k: &Tokens, d: &Dialog) -> V {
    wrap_row()
        .gap(SPACE_4)
        .line_gap(SPACE_2)
        .child(check(
            k,
            "routines-scheduled",
            "A schedule",
            d.scheduled,
            true,
            |app| {
                edit(app, |d| {
                    d.scheduled = !d.scheduled;
                    if d.scheduled {
                        d.after = false;
                        d.watching = false;
                        d.by_file = false;
                    }
                })
            },
        ))
        .child(check(
            k,
            "routines-after",
            "After another bot",
            d.after,
            true,
            |app| {
                edit(app, |d| {
                    d.after = !d.after;
                    if d.after {
                        d.scheduled = false;
                        d.watching = false;
                        d.by_file = false;
                    }
                })
            },
        ))
        .child(check(
            k,
            "routines-watching",
            "A change in a web page or connected app",
            d.watching,
            true,
            |app| {
                edit(app, |d| {
                    d.watching = !d.watching;
                    if d.watching {
                        d.scheduled = false;
                        d.after = false;
                        d.by_file = false;
                    }
                })
            },
        ))
        .child(check(
            k,
            "routines-by-file",
            "A file added to a folder",
            d.by_file,
            true,
            |app| {
                edit(app, |d| {
                    d.by_file = !d.by_file;
                    if d.by_file {
                        d.scheduled = false;
                        d.after = false;
                        d.watching = false;
                    }
                })
            },
        ))
        .child(check(
            k,
            "routines-webhook",
            "A web address",
            d.webhook,
            true,
            |app| edit(app, |d| d.webhook = !d.webhook),
        ))
        .child(check(
            k,
            "routines-chat",
            "A paired chat",
            d.chat,
            true,
            |app| edit(app, |d| d.chat = !d.chat),
        ))
}

/// What the head of the Routines page does: the page's one action, and the word that a change
/// was taken. Nothing while there is no routine: the empty page offers it itself.
pub(crate) fn head_actions(app: &App, k: &Tokens, bot: &Bot) -> Vec<V> {
    if listed(app, &bot.id).is_none_or(|l| l.is_empty()) {
        return Vec::new();
    }
    let saves = &app.state.pages.saves;
    let mut actions = Vec::new();
    if saves.saved(&save_key(&bot.id)) || saves.saved(&dialog_key(&bot.id)) {
        actions.push(words("Saved", SIZE_UI, LEADING, k.fg_muted).key("routines-saved"));
    }
    actions.push(
        plain_button(k, "routines-new", "New routine…")
            .on_press(|app: &mut App| open_dialog(app, None)),
    );
    actions
}

/// The routine's own token limit per day.
fn limit_fields(flow: &mut Flow, app: &App, cx: &Cx, k: &Tokens, d: &Dialog) {
    let cost: Option<RoutineCost> = d
        .edit
        .as_ref()
        .and_then(|v| serde_json::from_value(v["cost"].clone()).ok());
    let choices = [
        ("default", "Default"),
        ("number", "A number of tokens"),
        ("none", "No limit of its own"),
    ];
    flow.push(
        SPACE_3,
        SPACE_3,
        labelled(
            k,
            "Token limit per day",
            forms::select(
                app,
                cx,
                &field_key("limit-kind"),
                "Token limit per day",
                &choices,
                &d.limit,
                |app, v| {
                    let v = v.to_owned();
                    edit(app, |d| d.limit = v)
                },
            ),
        ),
    );
    if d.limit == "number" {
        let label = "Tokens per day";
        flow.push(
            SPACE_3,
            SPACE_1,
            labelled(
                k,
                label,
                forms::field(app, k, &field_key("limit"), label, "")
                    .max_len(17)
                    .on_submit(|app, _| save(app))
                    .build(cx),
            ),
        );
    }
    let today = cost.as_ref().and_then(|c| c.limit);
    // What a token of this routine has cost, when that is known.
    let price = cost
        .as_ref()
        .and_then(|c| c.per_run_micros.zip(c.per_run))
        .filter(|&(_, tokens)| tokens > 0);
    let shown = match d.limit.as_str() {
        "number" => limit_typed(app),
        "default" => today.filter(|_| d.edit.as_ref().is_some_and(|e| e["tokenLimit"].is_null())),
        _ => None,
    };
    let money = shown.zip(price).map(|(limit, (micros, tokens))| {
        let all = u128::from(limit) * u128::from(micros) / u128::from(tokens);
        money_text(u64::try_from(all).unwrap_or(u64::MAX))
    });
    let mut words = match (d.limit.as_str(), shown) {
        ("none", _) => "Only the bot\u{2019}s own limits hold it.".to_owned(),
        ("default", Some(n)) => format!("Now {}.", tokens_text(n)),
        ("default", None) if d.webhook || d.chat || d.after => {
            "Ten times what its runs of a day use, at least 200,000 tokens. Until it has 3 finished runs and a day before today with runs, only the bot\u{2019}s own limits hold it.".to_owned()
        }
        ("default", None) => {
            "Ten times what its runs of a day use, at least 200,000 tokens. Until 3 runs have finished, only the bot\u{2019}s own limits hold it.".to_owned()
        }
        _ => "At the limit the routine stops and you are told. Your other routines and your chat go on.".to_owned(),
    };
    if let Some(money) = money {
        words.push_str(&format!(" At this routine\u{2019}s price, {money} a day."));
    }
    flow.p(note(k, &words));
}

/// What happens when the Mac slept, or the bot could not run, at the routine's time.
fn after_miss_field(flow: &mut Flow, app: &App, cx: &Cx, k: &Tokens, d: &Dialog) {
    let mut choices = vec![("tell", "Tell me"), ("run", "Run it once when back")];
    // One made before there was a choice keeps what it did until it is changed.
    let shown = if !d.after_miss.is_empty() {
        d.after_miss.as_str()
    } else if d.editing() {
        choices.insert(0, ("", "As before: run if under 6 hours late"));
        ""
    } else if d.edit.as_ref().is_some_and(|e| e["readOnly"] == true)
        && matches!(d.frequency.as_str(), "minutes" | "hourly")
    {
        "run"
    } else {
        "tell"
    };
    flow.push(
        SPACE_3,
        SPACE_3,
        labelled(
            k,
            "If it is missed",
            forms::select(
                app,
                cx,
                &field_key("after-miss"),
                "If it is missed",
                &choices,
                shown,
                |app, v| {
                    let v = v.to_owned();
                    edit(app, |d| d.after_miss = v)
                },
            ),
        ),
    );
    flow.p(note(
        k,
        match shown {
            "run" => "One run, however many times were missed, as soon as nothing holds it back: a pause, a limit or its active hours.",
            "tell" => "A missed time is not run later. Today and this page say what did not run.",
            _ => "Up to 6 hours late it runs once. Later it does not. Today and this page say so.",
        },
    ));
}

/// Live preview banner rendered only while the person is describing a schedule in plain English.
fn schedule_preview_banner(app: &App, k: &Tokens, bot: &Bot, d: &Dialog) -> V {
    let pkey = preview_key(&bot.id);
    let mut lines: Vec<V> = Vec::new();
    if let Some(err) = d
        .preview_error
        .as_deref()
        .or_else(|| app.state.pages.error(&pkey))
    {
        lines.push(addons::small_error(k, err));
    } else if let Some(preview) = app.state.pages.value::<SchedulePreview>(&pkey) {
        lines.push(
            words(
                format!("{} ({})", preview.canonical, preview.timezone),
                SIZE_UI,
                LEADING,
                k.fg,
            )
            .weight(WEIGHT_STRONG),
        );
        lines.push(addons::small(
            k,
            &format!("Next runs: {}", preview.next_runs_formatted.join(" · ")),
        ));
        if let Some(note) = &preview.dst_note {
            lines.push(addons::small(k, note));
        }
    } else if let Ok(local) = parse_natural_schedule(&d.preview_input, "") {
        let heading = if local.timezone.is_empty() {
            local.canonical
        } else {
            format!("{} ({})", local.canonical, local.timezone)
        };
        lines.push(words(heading, SIZE_UI, LEADING, k.fg).weight(WEIGHT_STRONG));
        lines.push(addons::small(k, "Calculating next runs…"));
    }
    col()
        .key("routines-schedule-preview")
        .gap(SPACE_1)
        .pad_xy(SPACE_3, SPACE_2)
        .radius(RADIUS_M)
        .fill(k.tile_fill())
        .children(lines)
}

/// The fields of "A change in a web page or connected app".
fn watch_fields(flow: &mut Flow, app: &App, cx: &Cx, k: &Tokens, bot: &Bot, d: &Dialog) {
    let connectors = connectors_of(app, &bot.id);
    let mut names: Vec<String> = connectors
        .iter()
        .filter(|c| c.enabled)
        .map(|c| c.name.clone())
        .collect();
    if !d.connector.is_empty() && !d.page() && !names.contains(&d.connector) {
        names.push(d.connector.clone());
    }
    // `<option value="" disabled>Choose…</option>` heads the list, and is what shows until one is
    // chosen.
    let options: Vec<(&str, &str)> = [("", "Choose…"), (PAGE_CONNECTOR, "A web page")]
        .into_iter()
        .chain(names.iter().map(|n| (n.as_str(), n.as_str())))
        .collect();
    flow.push(
        SPACE_3,
        SPACE_3,
        labelled(
            k,
            "What to watch",
            forms::select_with_off(
                app,
                cx,
                &field_key("connector"),
                "Choose…",
                &options,
                &[""],
                &d.connector,
                |app, v| {
                    let v = v.to_owned();
                    app.forms.set(&field_key("tool"), "");
                    edit(app, |d| d.connector = v)
                },
            ),
        ),
    );
    let every = labelled(
        k,
        "Look every, in minutes",
        forms::number(app, k, &field_key("every"), "Look every, in minutes", "").build(cx),
    );
    if d.page() {
        flow.push(
            SPACE_3,
            SPACE_3,
            labelled(
                k,
                "Address",
                forms::field(app, k, &field_key("page"), "Address", "")
                    .placeholder("https://example.com/prices")
                    .max_len(2000)
                    .build(cx),
            ),
        );
        flow.push(SPACE_3, SPACE_3, every);
        flow.p(note(
            k,
            "Bate reads the page's text itself, without a model, and starts the routine only when it has changed, with what went and what came. Pages that need you to be signed in cannot be watched.",
        ));
        return;
    }
    let tool = typed(app, "tool");
    let permissions = app.state.pages.get(&key(&bot.id, "permissions"));
    let tools = watch_tools(
        connectors.iter().find(|c| c.name == d.connector),
        tool,
        permissions,
    );
    match &tools {
        Some(tools) => {
            let options: Vec<(&str, &str)> = std::iter::once(("", "Choose…"))
                .chain(
                    tools
                        .iter()
                        .map(|(own, label)| (own.as_str(), label.as_str())),
                )
                .collect();
            flow.push(
                SPACE_3,
                SPACE_3,
                labelled(
                    k,
                    "Tool",
                    forms::select_with_off(
                        app,
                        cx,
                        &field_key("tool-pick"),
                        "Choose…",
                        &options,
                        &[""],
                        tool,
                        |app, v| app.forms.set(&field_key("tool"), v),
                    ),
                ),
            );
        }
        None => {
            flow.push(
                SPACE_3,
                SPACE_3,
                labelled(
                    k,
                    "Tool",
                    forms::field(app, k, &field_key("tool"), "Tool", "")
                        .max_len(64)
                        .build(cx),
                ),
            );
            if !d.connector.is_empty() {
                flow.p(note(
                    k,
                    &format!(
                        "{} has not been loaded yet, so its tools are not known. Type the tool's name; its tools are listed here once the bot has used the connector.",
                        d.connector
                    ),
                ));
            }
        }
    }
    flow.push(
        SPACE_3,
        SPACE_3,
        labelled(
            k,
            "Arguments, as JSON",
            forms::area(app, k, &field_key("args"), "Arguments, as JSON", "", 2).build(cx),
        ),
    );
    flow.push(SPACE_3, SPACE_3, every);
    flow.p(note(
        k,
        "Bate calls the tool itself, without a model, and starts the routine when the answer is not the one before, with the answer in front of the prompt. The first answer is only kept. The bot must be able to use this tool without asking (its level for connectors is Always, or the tool is allowed) and it must not be blocked; a tool that would ask is refused. A call that fails never starts the routine.",
    ));
}
