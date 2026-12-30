//! A bot's transcript entries (PROTOCOL.md, "Transcript") turned into what the conversation shows.

use crate::call_words::{self, State};
use crate::times::Calendar;
use serde::Deserialize;
use serde::de::{self, Deserializer, MapAccess, SeqAccess, Visitor};
use std::borrow::Cow;
use std::collections::{BTreeSet, HashSet};
use std::fmt::{self, Write};

/// JSON that keeps the order of an object's keys, as the bot wrote them: a call's arguments are shown as they came.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum Json {
    #[default]
    Null,
    Bool(bool),
    Number(serde_json::Number),
    String(String),
    Array(Vec<Json>),
    Object(Vec<(String, Json)>),
}

impl Json {
    /// The value of `key`, when this is an object that has it.
    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Object(members) => members.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Json::String(s) => Some(s),
            _ => None,
        }
    }

    /// Indented by two spaces, with the keys in their order.
    fn pretty(&self, depth: usize, out: &mut String) {
        fn line(out: &mut String, depth: usize) {
            out.push('\n');
            out.extend(std::iter::repeat_n(' ', depth * 2));
        }
        fn string(out: &mut String, s: &str) {
            out.push_str(&serde_json::to_string(s).expect("a string is JSON"));
        }
        match self {
            Json::Null => out.push_str("null"),
            Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Json::Number(n) => {
                let _ = write!(out, "{n}");
            }
            Json::String(s) => string(out, s),
            Json::Array(items) if items.is_empty() => out.push_str("[]"),
            Json::Array(items) => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    line(out, depth + 1);
                    item.pretty(depth + 1, out);
                }
                line(out, depth);
                out.push(']');
            }
            Json::Object(members) if members.is_empty() => out.push_str("{}"),
            Json::Object(members) => {
                out.push('{');
                for (i, (key, value)) in members.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    line(out, depth + 1);
                    string(out, key);
                    out.push_str(": ");
                    value.pretty(depth + 1, out);
                }
                line(out, depth);
                out.push('}');
            }
        }
    }
}

impl<'de> Deserialize<'de> for Json {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Any;
        impl<'de> Visitor<'de> for Any {
            type Value = Json;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("any JSON value")
            }
            fn visit_unit<E>(self) -> Result<Json, E> {
                Ok(Json::Null)
            }
            fn visit_none<E>(self) -> Result<Json, E> {
                Ok(Json::Null)
            }
            fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<Json, D::Error> {
                Json::deserialize(d)
            }
            fn visit_bool<E>(self, v: bool) -> Result<Json, E> {
                Ok(Json::Bool(v))
            }
            fn visit_i64<E>(self, v: i64) -> Result<Json, E> {
                Ok(Json::Number(v.into()))
            }
            fn visit_u64<E>(self, v: u64) -> Result<Json, E> {
                Ok(Json::Number(v.into()))
            }
            fn visit_f64<E: de::Error>(self, v: f64) -> Result<Json, E> {
                serde_json::Number::from_f64(v)
                    .map(Json::Number)
                    .ok_or_else(|| E::custom("a number JSON cannot hold"))
            }
            fn visit_str<E>(self, v: &str) -> Result<Json, E> {
                Ok(Json::String(v.to_string()))
            }
            fn visit_string<E>(self, v: String) -> Result<Json, E> {
                Ok(Json::String(v))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Json, A::Error> {
                let mut items = Vec::with_capacity(seq.size_hint().unwrap_or(0));
                while let Some(item) = seq.next_element()? {
                    items.push(item);
                }
                Ok(Json::Array(items))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Json, A::Error> {
                let mut members: Vec<(String, Json)> =
                    Vec::with_capacity(map.size_hint().unwrap_or(0));
                while let Some((key, value)) = map.next_entry::<String, Json>()? {
                    // A repeated key keeps its first place and its last value.
                    match members.iter_mut().find(|(k, _)| *k == key) {
                        Some(member) => member.1 = value,
                        None => members.push((key, value)),
                    }
                }
                Ok(Json::Object(members))
            }
        }
        deserializer.deserialize_any(Any)
    }
}

/// A question the bot asks the person (`question` entries).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Question {
    pub question: String,
    pub title: String,
    pub options: Vec<String>,
    pub kind: Option<String>,
    pub target: Option<String>,
    /// More of what would be done, to read before answering: a note's text.
    pub detail: Option<String>,
    /// Set when the bot asks the person to type a secret: the name it will use and the site's host (the service made it).
    pub secret: Option<Secret>,
    /// Where a file or a command would act: the bot's folder, or its project's.
    pub folder: Option<String>,
    /// The bots that asked for the work the question is about, nearest first. Absent for the user's own.
    pub asked_by: Option<Vec<String>>,
    /// The helper that asks, by the name the service gave it; none for the bot itself.
    pub agent: Option<String>,
    /// Set when the action is classified as high-risk (irreversible): forces one-shot approval.
    #[serde(default)]
    pub risk: Option<Box<proto::risk::RiskSummary>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Secret {
    pub name: String,
    pub site: String,
}

/// `failed`: the bot goes on with the notes; `not_passed`: the last check allowed found something; `not_checked`: it could not be made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckResult {
    Passed,
    Failed,
    NotPassed,
    NotChecked,
}

/// What the end of a turn says of the limit of the person's own plan, when that stopped it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanLimit {
    /// When the limit starts over, in Unix seconds, if the provider said.
    pub resets_at: Option<i64>,
    /// The turn's mode: `act` or `plan`.
    pub mode: String,
}

/// One entry of the transcript. An entry of a type this version does not know is `Unknown`: it makes nothing in the conversation.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Entry {
    Session {
        session: String,
    },
    Prompt {
        nonce: String,
        text: String,
        #[serde(default)]
        own: bool,
    },
    TurnStart {
        nonce: String,
    },
    Text {
        delta: String,
    },
    Thinking {
        delta: String,
    },
    ToolStart {
        call: String,
        tool: String,
        #[serde(default)]
        args: Json,
    },
    /// The filmstrip's frames of the pictures a call's result held.
    ToolPictures {
        call: String,
        frames: Vec<String>,
    },
    #[serde(rename_all = "camelCase")]
    ToolEnd {
        call: String,
        output: String,
        is_error: bool,
        undo: Option<String>,
        /// The service refused this `message_bot` call: nothing was sent.
        #[serde(default)]
        refused: bool,
    },
    /// The person undid the change the call `undo` names (`undo_change`).
    Undone {
        undo: String,
    },
    Question(Question),
    #[serde(rename_all = "camelCase")]
    Retry {
        attempt: u32,
        of: u32,
        wait_ms: u64,
        error: String,
    },
    Fallback {
        from: String,
        to: String,
        error: String,
    },
    #[serde(rename_all = "camelCase")]
    TurnEnd {
        reason: String,
        error: Option<String>,
        plan_limit: Option<PlanLimit>,
    },
    Steered {
        text: String,
    },
    /// Something the service says of the conversation, such as why a waiting prompt was not run.
    Notice {
        text: String,
    },
    /// What the check of the bot's answer said; `note` is the check's own words.
    Checked {
        result: CheckResult,
        note: String,
        by: Option<String>,
    },
    /// Declarative Actionable Brief Card emitted by `emit_brief_card`.
    BriefCard {
        id: String,
        title: String,
        summary: String,
        #[serde(default)]
        actions: Vec<proto::brief::BriefAction>,
    },
    /// A routine the bot proposed; `status` and `routineId` are what became of it.
    #[serde(rename_all = "camelCase")]
    RoutineCard {
        id: String,
        proposal: proto::routines::RoutineProposal,
        when: String,
        status: proto::routines::CardStatus,
        routine_id: Option<String>,
    },
    Fork {
        nonce: String,
    },
    /// Summary of a rewound branch kept when `rewind` ran with `keepLesson: true`.
    RewindLesson {
        lesson: String,
    },
    /// How full the model is: `used` tokens of the `size` it holds.
    Context {
        used: u64,
        size: u64,
    },
    #[serde(other)]
    Unknown,
}

/// An entry as the service numbers it; `at` is when it was written, in milliseconds.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Row {
    pub seq: i64,
    pub at: Option<i64>,
    pub entry: Entry,
}

/// A message of the person's. `past`: left behind by a fork; the bot no longer has it, so it is for reading only.
/// `at`: when it was sent; `began`: when the turn that answers it began; `took`: how long that turn took, once it ended.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Said {
    pub id: i64,
    pub text: String,
    pub nonce: String,
    pub past: bool,
    /// The person wrote it themselves: no routine, bot or chat sent it.
    pub own: bool,
    pub at: Option<i64>,
    pub began: Option<i64>,
    pub took: Option<i64>,
}

/// A call. `undo`: the id of the version a write or edit kept, which Undo names; `undone`: the person used it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Call {
    pub id: i64,
    pub call: String,
    pub tool: String,
    pub args: Json,
    pub output: Option<String>,
    pub is_error: Option<bool>,
    /// The service said the message of this call was refused.
    pub refused: bool,
    /// The filmstrip's frames of its result's pictures.
    pub pictures: Vec<String>,
    pub undo: Option<String>,
    pub undone: bool,
}

/// The newest call of a bot or of a helper at work, as the service lists it: long values cut.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default)]
pub struct Doing {
    pub tool: String,
    pub args: Json,
}

/// What the conversation is made of. `id` is the `seq` of the entry that began the item: it stays when older items come in front.
#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    User(Said),
    Reply {
        id: i64,
        text: String,
    },
    Thinking {
        id: i64,
        text: String,
    },
    Tool(Call),
    Ended {
        id: i64,
        reason: String,
        error: Option<String>,
        /// Set when the limit of the person's own plan stopped it.
        plan_limit: Option<PlanLimit>,
    },
    /// A message the user put into the running turn; the bot saw it at this point.
    Steered {
        id: i64,
        text: String,
    },
    Notice {
        id: i64,
        text: String,
    },
    Checked {
        id: i64,
        result: CheckResult,
        note: String,
        by: Option<String>,
    },
    Retrying {
        id: i64,
        attempt: u32,
        of: u32,
        wait_ms: u64,
        error: String,
    },
    Fallback {
        id: i64,
        from: String,
        to: String,
        error: String,
    },
    Forked {
        id: i64,
    },
    RewindLesson {
        id: i64,
        lesson: String,
    },
    BriefCard {
        id: i64,
        brief_id: String,
        title: String,
        summary: String,
        actions: Vec<proto::brief::BriefAction>,
    },
    RoutineCard {
        id: i64,
        card: String,
        proposal: Box<proto::routines::RoutineProposal>,
        when: String,
        status: proto::routines::CardStatus,
    },
}

impl Item {
    pub fn id(&self) -> i64 {
        match self {
            Item::User(said) => said.id,
            Item::Tool(call) => call.id,
            Item::Reply { id, .. }
            | Item::Thinking { id, .. }
            | Item::Ended { id, .. }
            | Item::Steered { id, .. }
            | Item::Notice { id, .. }
            | Item::Checked { id, .. }
            | Item::Retrying { id, .. }
            | Item::Fallback { id, .. }
            | Item::BriefCard { id, .. }
            | Item::RoutineCard { id, .. }
            | Item::RewindLesson { id, .. }
            | Item::Forked { id } => *id,
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Item::User(_) => "user",
            Item::Reply { .. } => "reply",
            Item::Thinking { .. } => "thinking",
            Item::Tool(_) => "tool",
            Item::Ended { .. } => "ended",
            Item::Steered { .. } => "steered",
            Item::Notice { .. } => "notice",
            Item::Checked { .. } => "checked",
            Item::Retrying { .. } => "retrying",
            Item::Fallback { .. } => "fallback",
            Item::BriefCard { .. } => "brief_card",
            Item::RoutineCard { .. } => "routine_card",
            Item::RewindLesson { .. } => "rewind_lesson",
            Item::Forked { .. } => "forked",
        }
    }
}

/// Changes the newest message of the person's that `is` holds for.
fn mark(items: &mut [Item], is: impl Fn(&Said) -> bool, change: impl FnOnce(&mut Said)) {
    for item in items.iter_mut().rev() {
        if let Item::User(said) = item
            && is(said)
        {
            change(said);
            return;
        }
    }
}

/// How full the model is, as the newest `context` entry says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fullness {
    pub used: u64,
    pub size: u64,
}

/// What one entry says of how full the model is: a `context` entry that has a size.
pub fn fullness_of(row: &Row) -> Option<Fullness> {
    match row.entry {
        Entry::Context { used, size } if size > 0 => Some(Fullness { used, size }),
        _ => None,
    }
}

/// How full the model is, as the newest `context` entry says; none when the engine has not said.
pub fn fullness(rows: &[Row]) -> Option<Fullness> {
    rows.iter().rev().find_map(fullness_of)
}

fn thousands(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{}M", (n as f64 / 100_000.0).round() / 10.0)
    } else if n >= 1000 {
        format!("{}k", (n as f64 / 1000.0).round())
    } else {
        n.to_string()
    }
}

/// The meter's share, 0 to 1, and its words.
#[derive(Debug, Clone, PartialEq)]
pub struct FullnessText {
    pub part: f64,
    pub text: String,
}

/// The meter's share, 0 to 1, and its words. Bate's engine summarises the older messages past
/// 80%; an installed `agent` makes room its own way, of which nothing is said.
pub fn fullness_text(Fullness { used, size }: Fullness, agent: bool) -> FullnessText {
    let part = (used as f64 / size as f64).min(1.0);
    let mut text = format!(
        "Context {}% full: {} of {} tokens.",
        (part * 100.0).round(),
        thousands(used),
        thousands(size)
    );
    if !agent {
        text.push_str(" Past 80% the bot summarises the older messages.");
    }
    FullnessText { part, text }
}

/// The messages of the person's that are the first of their day: they say the day too.
pub fn day_starts(items: &[Item], cal: &impl Calendar) -> BTreeSet<i64> {
    let mut starts = BTreeSet::new();
    let mut last = None;
    for item in items {
        let Item::User(Said {
            id, at: Some(at), ..
        }) = item
        else {
            continue;
        };
        let day = cal.midnight(*at);
        if last != Some(day) {
            starts.insert(*id);
        }
        last = Some(day);
    }
    starts
}

/// Puts one more entry into `items`, in place. Text and thinking deltas join the item they continue.
/// An entry that changes an item that came before it (a call's end, a turn's start and end, an
/// undo, a fork) does it; false when that item is not among `items`, which is so when it is in a
/// page of the conversation that is not read yet. `None` for the other entries.
fn late(items: &mut [Item], row: &Row) -> Option<bool> {
    let at = row.at;
    match &row.entry {
        Entry::TurnStart { nonce } => {
            let Some(at) = at else {
                return Some(true);
            };
            let has = items
                .iter()
                .any(|i| matches!(i, Item::User(said) if said.nonce == *nonce));
            mark(
                items,
                |said| said.nonce == *nonce,
                |said| said.began = Some(at),
            );
            Some(has)
        }
        Entry::ToolEnd {
            call,
            output,
            is_error,
            undo,
            refused,
        } => {
            // Its start is near the end.
            let started = items.iter_mut().rev().find_map(|item| match item {
                Item::Tool(c) if c.call == *call => Some(c),
                _ => None,
            });
            let found = started.is_some();
            if let Some(started) = started {
                started.output = Some(output.clone());
                started.is_error = Some(*is_error);
                started.refused = *refused;
                if let Some(undo) = undo.as_ref().filter(|u| !u.is_empty()) {
                    started.undo = Some(undo.clone());
                }
            }
            Some(found)
        }
        Entry::Undone { undo } => {
            let kept = items.iter_mut().rev().find_map(|item| match item {
                Item::Tool(c) if c.undo.as_ref() == Some(undo) => Some(c),
                _ => None,
            });
            let found = kept.is_some();
            if let Some(kept) = kept {
                kept.undone = true;
            }
            Some(found)
        }
        Entry::TurnEnd { .. } => {
            // The turn that ends is the newest one that began and has not ended.
            let Some(at) = at else {
                return Some(true);
            };
            let open = items.iter().any(
                |i| matches!(i, Item::User(said) if said.began.is_some() && said.took.is_none()),
            );
            mark(
                items,
                |said| said.began.is_some() && said.took.is_none(),
                |said| said.took = Some(at - said.began.unwrap_or(at)),
            );
            Some(open)
        }
        Entry::Fork { nonce } => {
            // The bot went on from before the prompt `nonce`: that prompt and the later ones stay to read.
            let mut found = false;
            for item in items.iter_mut().rev() {
                let Item::User(said) = item else { continue };
                said.past = true;
                if said.nonce == *nonce {
                    found = true;
                    break;
                }
            }
            Some(found)
        }
        _ => None,
    }
}
/// `push`, and whether the entry found what it changes: see `late`.
fn put(items: &mut Vec<Item>, row: &Row) -> bool {
    let id = row.seq;
    let at = row.at;
    let placed = late(items, row).unwrap_or(true);
    match &row.entry {
        Entry::Prompt { nonce, text, own } => items.push(Item::User(Said {
            own: *own,
            id,
            text: text.clone(),
            nonce: nonce.clone(),
            at,
            ..Said::default()
        })),
        Entry::Steered { text } => items.push(Item::Steered {
            id,
            text: text.clone(),
        }),
        Entry::Checked { result, note, by } => items.push(Item::Checked {
            id,
            result: *result,
            note: note.clone(),
            by: by.clone(),
        }),
        Entry::BriefCard {
            id: brief_id,
            title,
            summary,
            actions,
        } => items.push(Item::BriefCard {
            id,
            brief_id: brief_id.clone(),
            title: title.clone(),
            summary: summary.clone(),
            actions: actions.clone(),
        }),
        Entry::RoutineCard {
            id: card,
            proposal,
            when,
            status,
            routine_id: _,
        } => items.push(Item::RoutineCard {
            id,
            card: card.clone(),
            proposal: Box::new(proposal.clone()),
            when: when.clone(),
            status: *status,
        }),
        Entry::Text { delta } => match items.last_mut() {
            Some(Item::Reply { text, .. }) => text.push_str(delta),
            _ => items.push(Item::Reply {
                id,
                text: delta.clone(),
            }),
        },
        Entry::Thinking { delta } => match items.last_mut() {
            Some(Item::Thinking { text, .. }) => text.push_str(delta),
            _ => items.push(Item::Thinking {
                id,
                text: delta.clone(),
            }),
        },
        Entry::ToolPictures { call, frames } => {
            let of = items.iter_mut().rev().find_map(|item| match item {
                Item::Tool(c) if c.call == *call => Some(c),
                _ => None,
            });
            if let Some(c) = of {
                c.pictures.extend(frames.iter().cloned());
            }
        }
        Entry::ToolStart { call, tool, args } => {
            let Some((tool, args)) = call_words::own_name(tool, args) else {
                return true;
            };
            // A newer plan takes the place of the same bot's older one in this turn: one checklist, kept current.
            if tool == "plan" {
                for i in (0..items.len()).rev() {
                    match &items[i] {
                        Item::User(_) => break,
                        Item::Tool(old)
                            if old.tool == "plan" && scope(&old.call) == scope(call) =>
                        {
                            items.remove(i);
                            break;
                        }
                        _ => {}
                    }
                }
            }
            items.push(Item::Tool(Call {
                id,
                call: call.clone(),
                tool: tool.to_owned(),
                args: args.clone(),
                ..Call::default()
            }));
        }
        Entry::Retry {
            attempt,
            of,
            wait_ms,
            error,
        } => items.push(Item::Retrying {
            id,
            attempt: *attempt,
            of: *of,
            wait_ms: *wait_ms,
            error: error.clone(),
        }),
        Entry::Fallback { from, to, error } => items.push(Item::Fallback {
            id,
            from: from.clone(),
            to: to.clone(),
            error: error.clone(),
        }),
        Entry::TurnEnd {
            reason,
            error,
            plan_limit,
        } => {
            // A turn that ended as it should needs no line of its own.
            if reason != "done" {
                items.push(Item::Ended {
                    id,
                    reason: reason.clone(),
                    error: error.clone(),
                    plan_limit: plan_limit.clone(),
                });
            }
        }
        Entry::Notice { text } => items.push(Item::Notice {
            id,
            text: text.clone(),
        }),
        Entry::Fork { .. } => items.push(Item::Forked { id }),
        Entry::RewindLesson { lesson } => items.push(Item::RewindLesson {
            id,
            lesson: lesson.clone(),
        }),
        // These changed what came before (`late`), or make nothing in the conversation.
        Entry::TurnStart { .. }
        | Entry::ToolEnd { .. }
        | Entry::Undone { .. }
        | Entry::Session { .. }
        | Entry::Question(_)
        | Entry::Context { .. }
        | Entry::Unknown => {}
    }
    placed
}

/// The quiet line for what a check said; `by` is the model or the bot that checked, empty when it is not said.
pub fn check_text(result: CheckResult, note: &str, by: &str) -> String {
    let said = if note.is_empty() {
        String::new()
    } else {
        format!(" {note}")
    };
    let checked = if by.is_empty() {
        Cow::Borrowed("Checked")
    } else {
        Cow::Owned(format!("Checked by {by}"))
    };
    match result {
        CheckResult::Passed => format!("{checked}: nothing to fix.{said}"),
        CheckResult::Failed => {
            format!("{checked}: something to fix.{said} The bot is working on it.")
        }
        CheckResult::NotPassed => {
            format!("{checked}: this did not pass, and the answer stands as it is.{said}")
        }
        CheckResult::NotChecked => format!("Not checked: {note}"),
    }
}

/// The value of the check select for what the bot has: `off`, `own`, `model:<name>` or `bot:<id>`.
pub fn check_value(check: &str, check_model: &str, check_bot: &str) -> String {
    match check {
        "model" => format!("model:{check_model}"),
        "bot" => format!("bot:{check_bot}"),
        other => other.to_string(),
    }
}

/// The fields of `set_bot` for a value of the check select.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckFields<'a> {
    pub check: &'a str,
    pub check_model: Option<&'a str>,
    pub check_bot: Option<&'a str>,
}

/// The fields of `set_bot` for a value of the check select.
pub fn check_fields(value: &str) -> CheckFields<'_> {
    if let Some(model) = value.strip_prefix("model:") {
        CheckFields {
            check: "model",
            check_model: Some(model),
            check_bot: None,
        }
    } else if let Some(bot) = value.strip_prefix("bot:") {
        CheckFields {
            check: "bot",
            check_model: None,
            check_bot: Some(bot),
        }
    } else {
        CheckFields {
            check: value,
            check_model: None,
            check_bot: None,
        }
    }
}

/// Whose call it is: empty for the conversation's own, `agent<n>/` for a delegate's.
fn scope(call: &str) -> &str {
    &call[..call.rfind('/').map_or(0, |i| i + 1)]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Pending,
    InProgress,
    Done,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Step {
    pub step: String,
    pub status: Status,
}

/// The steps of a `plan` call; nothing when the arguments are not a plan (they are then shown as they are).
pub fn plan_steps(args: &Json) -> Option<Vec<Step>> {
    let Some(Json::Array(steps)) = args.get("steps") else {
        return None;
    };
    if steps.is_empty() {
        return None;
    }
    steps
        .iter()
        .map(|s| {
            let step = s.get("step")?.as_str()?.to_string();
            let status = match s.get("status")?.as_str()? {
                "pending" => Status::Pending,
                "in_progress" => Status::InProgress,
                "done" => Status::Done,
                _ => return None,
            };
            Some(Step { step, status })
        })
        .collect()
}

/// The conversation a run of entries makes; linear, for a history of any length.
pub fn build(rows: &[Row]) -> Vec<Item> {
    let mut items = Vec::new();
    for row in rows {
        put(&mut items, row);
    }
    items
}

/// One more entry into the conversation, in place.
pub fn push(items: &mut Vec<Item>, row: &Row) {
    put(items, row);
}

/// `push`, and whether the entry found what it changes among `items`: an entry that does not is of
/// an older page than the one `items` were made from.
pub fn push_placed(items: &mut Vec<Item>, row: &Row) -> bool {
    put(items, row)
}

/// Whether `row` changes an item that came before it (a call's end, a turn's start or end, an
/// undo, a fork): such an entry is kept when its item is not yet read.
pub fn is_late(row: &Row) -> bool {
    matches!(
        row.entry,
        Entry::TurnStart { .. }
            | Entry::TurnEnd { .. }
            | Entry::ToolEnd { .. }
            | Entry::Undone { .. }
            | Entry::Fork { .. }
    )
}

/// A page of entries that came before `items` is put in front of them: the entries that were kept
/// for it (`late_rows`) are applied to it, a reply or thinking that goes on across the two joins,
/// and what is still without its item is returned.
pub fn prepend(items: &mut Vec<Item>, mut older: Vec<Item>, late_rows: Vec<Row>) -> Vec<Row> {
    let mut unplaced = Vec::new();
    for row in late_rows {
        if late(&mut older, &row) == Some(false) {
            unplaced.push(row);
        }
    }
    // A reply (or thinking) whose words go on from the older page into this one is one item.
    match (older.last_mut(), items.first()) {
        (Some(Item::Reply { text, .. }), Some(Item::Reply { text: more, .. }))
        | (Some(Item::Thinking { text, .. }), Some(Item::Thinking { text: more, .. })) => {
            text.push_str(more);
            items.remove(0);
        }
        _ => {}
    }
    older.append(items);
    *items = older;
    unplaced
}

/// The conversation after one more entry, as a new vector.
pub fn add(items: &[Item], row: &Row) -> Vec<Item> {
    let mut next = items.to_vec();
    put(&mut next, row);
    next
}

/// A call, or a stretch of thinking: what a run is made of.
#[derive(Debug, Clone, PartialEq)]
pub enum Part {
    Thinking { id: i64, text: String },
    Tool(Call),
}

/// What the conversation draws. Calls and thinking that follow each other are one `Run` (a fold: one line that
/// opens to its parts); a plan is its checklist. Everything else is as the transcript made it (an `Item` that is
/// never a call or thinking). `id` of a run is the first part's, so it stays as a run grows.
#[derive(Debug, Clone, PartialEq)]
pub enum Shown {
    Item(Item),
    Run {
        id: i64,
        parts: Vec<Part>,
    },
    Plan {
        id: i64,
        steps: Vec<Step>,
    },
    /// Work handed to another bot: one `message_bot` call, a row of its own.
    Handover {
        id: i64,
        call: Call,
    },
    /// Helpers that follow each other (`agent`, `fan_out`) with the calls they made, as one group.
    Helpers {
        id: i64,
        parts: Vec<Part>,
    },
}

impl Shown {
    pub fn id(&self) -> i64 {
        match self {
            Shown::Item(item) => item.id(),
            Shown::Run { id, .. }
            | Shown::Plan { id, .. }
            | Shown::Handover { id, .. }
            | Shown::Helpers { id, .. } => *id,
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Shown::Item(item) => item.kind(),
            Shown::Run { .. } => "run",
            Shown::Plan { .. } => "plan",
            Shown::Handover { .. } => "handover",
            Shown::Helpers { .. } => "helpers",
        }
    }
}

fn join_run(shown: &mut Vec<Shown>, id: i64, part: Part) {
    if let Some(Shown::Run { parts, .. }) = shown.last_mut() {
        parts.push(part);
    } else {
        shown.push(Shown::Run {
            id,
            parts: vec![part],
        });
    }
}

fn starts_helpers(call: &Call) -> bool {
    matches!(call.tool.as_str(), "agent" | "fan_out")
}

/// A call a helper made: `agent<n>/…` or `fanout<i>/…`.
pub(crate) fn is_helpers_call(call: &Call) -> bool {
    let whose = scope(&call.call);
    whose.starts_with("agent") || whose.starts_with("fanout")
}

/// Puts a helper, or a call of one, with the group before it; a helper's plan does not part
/// them. A helper's call whose group is on an older page stays an ordinary call.
fn join_helpers(shown: &mut Vec<Shown>, call: &Call) {
    let part = Part::Tool(call.clone());
    let group = shown
        .iter_mut()
        .rev()
        .find(|s| !matches!(s, Shown::Plan { .. }));
    match group {
        Some(Shown::Helpers { parts, .. }) => parts.push(part),
        _ if starts_helpers(call) => shown.push(Shown::Helpers {
            id: call.id,
            parts: vec![part],
        }),
        _ => join_run(shown, call.id, part),
    }
}

/// One helper of a group: what it was given, how it went and what it did.
#[derive(Debug, PartialEq)]
pub struct Helper<'a> {
    /// The `agent` or `fan_out` call it is of.
    pub of: &'a Call,
    pub task: &'a str,
    /// Whether it came back well; none while it has not come back.
    pub ok: Option<bool>,
    pub answer: Option<String>,
    pub calls: Vec<&'a Call>,
}

/// The helpers of a group, a line each: an `agent` call is one, a `fan_out` one per task.
pub fn helpers(parts: &[Part]) -> Vec<Helper<'_>> {
    let mut list: Vec<Helper> = Vec::new();
    // Where the newest `agent`'s and `fan_out`'s lines start.
    let (mut agent, mut fanned) = (None, 0);
    for part in parts {
        let Part::Tool(call) = part else { continue };
        let whose = scope(&call.call);
        if let Some(n) = whose.strip_prefix("fanout") {
            let at = n.trim_end_matches('/').parse::<usize>().ok();
            if let Some(helper) = at.and_then(|i| list.get_mut(fanned + i)) {
                helper.calls.push(call);
            }
        } else if !whose.is_empty() {
            if let Some(helper) = agent.and_then(|i: usize| list.get_mut(i)) {
                helper.calls.push(call);
            }
        } else if call.tool == "agent" {
            agent = Some(list.len());
            list.push(Helper {
                of: call,
                task: call.args.get("task").and_then(Json::as_str).unwrap_or(""),
                ok: (call.output.is_some() || call.is_error == Some(true))
                    .then(|| call.is_error != Some(true)),
                answer: call.output.clone(),
                calls: Vec::new(),
            });
        } else {
            fanned = list.len();
            let Some(Json::Array(tasks)) = call.args.get("tasks") else {
                continue;
            };
            let results = call
                .output
                .as_deref()
                .and_then(|o| serde_json::from_str::<serde_json::Value>(o).ok());
            for (i, task) in tasks.iter().enumerate() {
                let result = results.as_ref().map(|r| &r["results"][i]);
                let said = result.and_then(|r| r["answer"].as_str().or(r["error"].as_str()));
                let failed = call.is_error == Some(true);
                list.push(Helper {
                    of: call,
                    task: task.as_str().unwrap_or(""),
                    ok: result.map(|r| r["ok"] == true).or(failed.then_some(false)),
                    answer: said
                        .map(str::to_owned)
                        .or_else(|| call.output.clone().filter(|_| failed)),
                    calls: Vec::new(),
                });
            }
        }
    }
    list
}

/// The conversation's items with each run of calls and thinking folded into one.
pub fn fold(items: &[Item]) -> Vec<Shown> {
    let mut shown = Vec::new();
    for item in items {
        let steps = match item {
            Item::Tool(c) if c.tool == "plan" && c.is_error != Some(true) => plan_steps(&c.args),
            _ => None,
        };
        if let Some(steps) = steps {
            shown.push(Shown::Plan {
                id: item.id(),
                steps,
            });
            continue;
        }
        match item {
            Item::Tool(c) if c.tool == "message_bot" => shown.push(Shown::Handover {
                id: c.id,
                call: c.clone(),
            }),
            Item::Tool(c) if starts_helpers(c) || is_helpers_call(c) => join_helpers(&mut shown, c),
            Item::Tool(c) => join_run(&mut shown, c.id, Part::Tool(c.clone())),
            Item::Thinking { id, text } => join_run(
                &mut shown,
                *id,
                Part::Thinking {
                    id: *id,
                    text: text.clone(),
                },
            ),
            other => shown.push(Shown::Item(other.clone())),
        }
    }
    shown
}

/// Returns the prompt `nonce` (turn id) of the turn containing `shown[index]`: that of the nearest
/// prompt of the person's before it, and `None` when that prompt has no nonce (an earlier turn's
/// nonce is never given for it).
pub fn turn_nonce_at(shown: &[Shown], index: usize) -> Option<&str> {
    let last = index.min(shown.len().checked_sub(1)?);
    shown[..=last]
        .iter()
        .rev()
        .find_map(|s| match s {
            Shown::Item(Item::User(said)) => Some(said.nonce.as_str()),
            _ => None,
        })
        .filter(|nonce| !nonce.is_empty())
}

/// Whether `parts` holds at least one succeeded file-editing call with an active undo copy.
pub fn has_undoable_changes(parts: &[Part]) -> bool {
    parts.iter().any(|p| match p {
        Part::Tool(c) => c.undo.is_some() && !c.undone && c.is_error != Some(true),
        Part::Thinking { .. } => false,
    })
}

/// How a kind of call is counted and said.
#[derive(PartialEq)]
enum Key<'a> {
    Kind(&'static str),
    /// A connector's tool, `<connector>__<tool>`: said by the connector's name.
    Connector(&'a str),
}

/// How a kind of call reads: its verb in the past and as it goes, and its thing in the singular and the plural.
fn words(kind: &str) -> (&'static str, &'static str, &'static str, &'static str) {
    match kind {
        "run" => ("ran", "running", "command", "commands"),
        "read" => ("read", "reading", "file", "files"),
        "write" => ("wrote", "writing", "file", "files"),
        "edit" => ("edited", "editing", "file", "files"),
        "change" => ("changed", "changing", "file", "files"),
        "search" => ("made", "making", "search", "searches"),
        "fetch" => ("opened", "opening", "page", "pages"),
        "browser" => ("made", "making", "browser action", "browser actions"),
        // The provider's own search, shown as a call of ours (PROTOCOL.md, Web search).
        "web_search" => ("made", "making", "web search", "web searches"),
        _ => ("used", "using", "tool", "tools"),
    }
}

/// How a call is counted and said. An installed agent names its kinds of tool its own way.
fn say(tool: &str) -> Key<'_> {
    if let Some(end) = tool.find("__") {
        return Key::Connector(&tool[..end]);
    }
    Key::Kind(match tool {
        "execute" => "run",
        "delete" | "move" => "change",
        "run" => "run",
        "read" => "read",
        "write" => "write",
        "edit" => "edit",
        "change" => "change",
        "search" => "search",
        "fetch" | "web_fetch" => "fetch",
        "browser" => "browser",
        "web_search" => "web_search",
        _ => "other",
    })
}

/// What a run did, in the person's words. `text` counts the calls that came back and those still
/// going; the rest are counted apart, so that none of them is said as done. `running`: the bot is
/// still at it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Described {
    pub text: String,
    pub running: bool,
    pub failed: usize,
    pub waiting: usize,
    pub unfinished: usize,
}

/// What a run did, in the person's words: "Ran 3 commands, read 1 file". `live`: the bot is still at
/// it, so a kind with a call not finished is said as it goes ("Running 2 commands") and `running`
/// is true. `asked`: it waits for an answer instead. The calls that failed, wait or never came
/// back are only counted: the line must show them without the run being opened.
pub fn describe(parts: &[Part], live: bool, asked: bool) -> Described {
    // Each kind in the order it first appears: how many calls, and whether one is still going.
    let mut kinds: Vec<(Key, usize, bool)> = Vec::new();
    let (mut failed, mut waiting, mut unfinished, mut calls) = (0, 0, 0, 0);
    for part in parts {
        let Part::Tool(call) = part else { continue };
        calls += 1;
        let state = call_words::state(call, live, asked);
        match state {
            State::Failed => failed += 1,
            State::Waiting => waiting += 1,
            State::Unfinished => unfinished += 1,
            State::Done | State::Going => {
                let key = say(&call.tool);
                let at = match kinds.iter().position(|k| k.0 == key) {
                    Some(at) => at,
                    None => {
                        kinds.push((key, 0, false));
                        kinds.len() - 1
                    }
                };
                kinds[at].1 += 1;
                kinds[at].2 |= state == State::Going;
            }
        }
    }
    let running = live && waiting == 0 && (calls == 0 || kinds.iter().any(|k| k.2));
    if calls == 0 {
        return Described {
            text: if running { "Thinking…" } else { "Thought" }.to_string(),
            running,
            failed,
            waiting,
            unfinished,
        };
    }
    let mut text = String::new();
    for (i, (key, n, going)) in kinds.iter().enumerate() {
        let (past, now, one, many) = match key {
            Key::Kind(kind) => words(kind),
            Key::Connector(_) => ("used", "using", "tool", "tools"),
        };
        if i > 0 {
            text.push_str(", ");
        }
        let _ = write!(text, "{} {n} ", if *going { now } else { past });
        if let Key::Connector(name) = key {
            let _ = write!(text, "{name} ");
        }
        text.push_str(if *n == 1 { one } else { many });
    }
    // Every verb is ASCII.
    if let Some(first) = text.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    Described {
        text,
        running,
        failed,
        waiting,
        unfinished,
    }
}

/// The first of the values that is a text with something in it.
fn first<'a>(values: impl IntoIterator<Item = Option<&'a Json>>) -> Option<&'a str> {
    values
        .into_iter()
        .flatten()
        .find_map(|v| v.as_str().filter(|s| !s.is_empty()))
}

/// What a call acted on: the command or address, else the path or the files, else what was
/// searched for. `None` when its arguments name none of them.
pub fn target(call: &Call) -> Option<Cow<'_, str>> {
    let a = &call.args;
    if call.tool == "web_search" {
        return Some(match first([a.get("query")]) {
            Some(query) => Cow::Owned(format!("Searched the web: {query}")),
            None => Cow::Borrowed("Searched the web"),
        });
    }
    let input = a.get("rawInput");
    let raw = |key: &str| input.and_then(|i| i.get(key));
    if let Some(acted) = first([a.get("command"), raw("command"), a.get("url"), raw("url")]) {
        return Some(Cow::Borrowed(acted));
    }
    let located = match a.get("locations") {
        Some(Json::Array(locations)) => locations.first().and_then(|l| l.get("path")),
        _ => None,
    };
    let path = first([
        a.get("path"),
        raw("path"),
        raw("file_path"),
        located,
        a.get("file_path"),
        a.get("filePath"),
        raw("filePath"),
        a.get("notebook_path"),
    ]);
    if let Some(pattern) = first([a.get("pattern"), raw("pattern"), raw("query")]) {
        return Some(match path {
            Some(path) => Cow::Owned(format!("{pattern} in {path}")),
            None => Cow::Borrowed(pattern),
        });
    }
    if let Some(path) = path {
        return Some(Cow::Borrowed(path));
    }
    let mut files = changes_of(a);
    let file = files.next()?;
    Some(match files.count() {
        0 => Cow::Borrowed(file),
        more => Cow::Owned(format!("{file} and {more} more")),
    })
}

/// The files of a change that names several (`changes`, as Codex reports them).
fn changes_of(args: &Json) -> impl Iterator<Item = &str> {
    let changes = match args.get("changes") {
        Some(Json::Array(changes)) => changes.as_slice(),
        _ => &[],
    };
    changes.iter().filter_map(|c| first([c.get("path")]))
}

/// What a call acted on, to name its row: its [`target`], else its title or action; the tool's
/// name only when nothing else is known.
pub fn aim(call: &Call) -> Cow<'_, str> {
    target(call).unwrap_or_else(|| {
        let a = &call.args;
        Cow::Borrowed(first([a.get("title"), a.get("action")]).unwrap_or(&call.tool))
    })
}

/// What a call was given, to read: the text itself when it was given one text (a command, a path), else all of it as JSON.
pub fn given(args: &Json) -> Cow<'_, str> {
    if let Json::Object(members) = args
        && let [(_, Json::String(text))] = members.as_slice()
    {
        return Cow::Borrowed(text);
    }
    let mut out = String::new();
    args.pretty(0, &mut out);
    Cow::Owned(out)
}

/// A message of the person's apart from the files that went with it: the words, and the path of
/// each line of the `Attached:` list the window wrote under them. A list of any other shape is
/// words.
pub fn attached(text: &str) -> (&str, Vec<&str>) {
    let (words, list) = match text.strip_prefix("Attached:\n") {
        Some(list) => ("", list),
        None => match text.rsplit_once("\n\nAttached:\n") {
            Some(parts) => parts,
            None => return (text, Vec::new()),
        },
    };
    let files: Option<Vec<&str>> = list
        .lines()
        .map(|line| line.strip_prefix("- attachments/").map(|_| &line[2..]))
        .collect();
    match files {
        Some(files) if !files.is_empty() => (words, files),
        _ => (text, Vec::new()),
    }
}

/// Whether a message of the person's is cut until asked for: a pasted log would push the bot's answer out of sight.
pub fn is_long(text: &str) -> bool {
    text.encode_utf16().count() > 600 || text.split('\n').count() > 8
}

/// The files that the calls of a run changed (`write`, `edit`, an installed agent's changes that worked), each once.
pub fn changed_files(parts: &[Part]) -> Vec<String> {
    let all: Vec<Cow<str>> = parts
        .iter()
        .filter_map(|part| match part {
            Part::Tool(call)
                if call.is_error != Some(true)
                    && call.output.is_some()
                    && matches!(say(&call.tool), Key::Kind("write" | "edit" | "change")) =>
            {
                Some(call)
            }
            _ => None,
        })
        .flat_map(|call| {
            let listed: Vec<Cow<str>> = changes_of(&call.args).map(Cow::Borrowed).collect();
            if listed.is_empty() {
                vec![aim(call)]
            } else {
                listed
            }
        })
        .collect();
    let mut seen = HashSet::new();
    let mut files = Vec::new();
    for file in &all {
        if seen.insert(&**file) {
            files.push(file.to_string());
        }
    }
    files
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::times::Fixed;

    fn j(json: &str) -> Json {
        serde_json::from_str(json).unwrap()
    }

    fn entries(json: &str) -> Vec<Entry> {
        serde_json::from_str(json).unwrap()
    }

    fn rows(entries: Vec<Entry>) -> Vec<Row> {
        entries
            .into_iter()
            .enumerate()
            .map(|(i, entry)| Row {
                seq: i as i64 + 1,
                at: None,
                entry,
            })
            .collect()
    }

    fn chat_of(entries: Vec<Entry>) -> Vec<Item> {
        build(&rows(entries))
    }

    /// One entry at a time, as the chat is fed live.
    fn live(rows: &[Row]) -> Vec<Item> {
        rows.iter().fold(Vec::new(), |items, row| add(&items, row))
    }

    fn user(id: i64, text: &str, nonce: &str) -> Said {
        Said {
            id,
            own: false,
            text: text.to_string(),
            nonce: nonce.to_string(),
            ..Said::default()
        }
    }

    fn reply(id: i64, text: &str) -> Item {
        Item::Reply {
            id,
            text: text.to_string(),
        }
    }

    fn tool(
        id: i64,
        call: &str,
        tool: &str,
        args: &str,
        output: Option<&str>,
        is_error: Option<bool>,
    ) -> Item {
        Item::Tool(Call {
            id,
            call: call.to_string(),
            tool: tool.to_string(),
            args: j(args),
            output: output.map(str::to_string),
            is_error,
            ..Call::default()
        })
    }

    fn call(n: u32, tool: &str, args: &str, output: Option<&str>, is_error: bool) -> Vec<Entry> {
        let mut entries = vec![Entry::ToolStart {
            call: format!("c{n}"),
            tool: tool.to_string(),
            args: j(args),
        }];
        if let Some(output) = output {
            entries.push(Entry::ToolEnd {
                call: format!("c{n}"),
                output: output.to_string(),
                is_error,
                undo: None,
                refused: false,
            });
        }
        entries
    }

    fn parts(entries: Vec<Entry>) -> Vec<Part> {
        fold(&chat_of(entries))
            .into_iter()
            .flat_map(|shown| match shown {
                Shown::Run { parts, .. } => parts,
                _ => Vec::new(),
            })
            .collect()
    }

    fn kinds(shown: &[Shown]) -> Vec<&'static str> {
        shown.iter().map(Shown::kind).collect()
    }

    #[test]
    fn a_transcript_becomes_the_chat_the_user_reads() {
        let entries = entries(
            r#"[
            { "type": "session", "session": "s1" },
            { "type": "prompt", "nonce": "n1", "text": "hi" },
            { "type": "turn_start", "nonce": "n1" },
            { "type": "thinking", "delta": "let me " },
            { "type": "thinking", "delta": "look" },
            { "type": "tool_start", "call": "c1", "tool": "read", "args": { "path": "a.txt" } },
            { "type": "tool_start", "call": "c2", "tool": "run", "args": { "command": "ls" } },
            { "type": "tool_end", "call": "c1", "output": "A", "isError": false },
            { "type": "text", "delta": "Hel" },
            { "type": "text", "delta": "lo" },
            { "type": "turn_end", "reason": "done" },
            { "type": "prompt", "nonce": "n2", "text": "again" },
            { "type": "text", "delta": "par" },
            { "type": "turn_end", "reason": "error", "error": "the engine stopped" }
        ]"#,
        );
        let rows = rows(entries);
        let chat = build(&rows);
        // Live, one entry at a time, it comes out the same.
        assert_eq!(live(&rows), chat);
        assert_eq!(
            chat,
            vec![
                Item::User(user(2, "hi", "n1")),
                Item::Thinking {
                    id: 4,
                    text: "let me look".to_string()
                },
                tool(
                    6,
                    "c1",
                    "read",
                    r#"{"path":"a.txt"}"#,
                    Some("A"),
                    Some(false)
                ),
                tool(7, "c2", "run", r#"{"command":"ls"}"#, None, None),
                reply(9, "Hello"),
                Item::User(user(12, "again", "n2")),
                reply(13, "par"),
                Item::Ended {
                    id: 14,
                    reason: "error".to_string(),
                    error: Some("the engine stopped".to_string()),
                    plan_limit: None,
                },
            ]
        );
    }

    #[test]
    fn a_write_that_kept_the_earlier_file_offers_undo_and_an_undone_entry_marks_only_its_own_call()
    {
        let rows = rows(entries(
            r#"[
            { "type": "tool_start", "call": "c1", "tool": "write", "args": { "path": "a.txt" } },
            { "type": "tool_end", "call": "c1", "output": "wrote", "isError": false, "undo": "k1" },
            { "type": "tool_start", "call": "c2", "tool": "write", "args": { "path": "b.txt" } },
            { "type": "tool_end", "call": "c2", "output": "wrote", "isError": false, "undo": "k2" },
            { "type": "tool_start", "call": "c3", "tool": "write", "args": { "path": "big.txt" } },
            { "type": "tool_end", "call": "c3", "output": "wrote", "isError": false },
            { "type": "undone", "undo": "k2" }
        ]"#,
        ));
        let calls: Vec<(Option<String>, bool)> = build(&rows)
            .into_iter()
            .filter_map(|item| match item {
                Item::Tool(c) => Some((c.undo, c.undone)),
                _ => None,
            })
            .collect();
        // The same live, one entry at a time, and after a reload that brings every entry at once.
        assert_eq!(live(&rows), build(&rows));
        assert_eq!(
            calls,
            vec![
                (Some("k1".to_string()), false),
                (Some("k2".to_string()), true),
                (None, false)
            ]
        );
    }

    #[test]
    fn a_turn_without_its_own_nonce_is_not_given_an_earlier_turns() {
        let shown = fold(&[
            Item::User(user(1, "one", "n1")),
            reply(2, "a"),
            Item::User(user(3, "two", "")),
            reply(4, "b"),
        ]);
        assert_eq!(turn_nonce_at(&shown, 1), Some("n1"));
        assert_eq!(turn_nonce_at(&shown, 3), None);
        assert_eq!(turn_nonce_at(&[], 0), None);
    }

    #[test]
    fn a_fork_keeps_what_came_after_for_reading_only() {
        let rows = rows(entries(
            r#"[
            { "type": "prompt", "nonce": "n1", "text": "one" },
            { "type": "text", "delta": "1" },
            { "type": "prompt", "nonce": "n2", "text": "two" },
            { "type": "text", "delta": "2" },
            { "type": "prompt", "nonce": "n3", "text": "three" },
            { "type": "fork", "nonce": "n2" },
            { "type": "prompt", "nonce": "n4", "text": "two, again" }
        ]"#,
        ));
        let chat = build(&rows);
        assert_eq!(live(&rows), chat);
        assert_eq!(
            chat,
            vec![
                Item::User(user(1, "one", "n1")),
                reply(2, "1"),
                Item::User(Said {
                    past: true,
                    ..user(3, "two", "n2")
                }),
                reply(4, "2"),
                Item::User(Said {
                    past: true,
                    ..user(5, "three", "n3")
                }),
                Item::Forked { id: 6 },
                Item::User(user(7, "two, again", "n4")),
            ]
        );
    }

    #[test]
    fn a_turn_shows_one_plan_the_newest_and_a_delegates_beside_it() {
        let plan = |call: &str, status: &str| Entry::ToolStart {
            call: call.to_string(),
            tool: "plan".to_string(),
            args: j(&format!(
                r#"{{"steps":[{{"step":"Fix it","status":"{status}"}}]}}"#
            )),
        };
        let prompt = |nonce: &str, text: &str| Entry::Prompt {
            nonce: nonce.to_string(),
            text: text.to_string(),
            own: false,
        };
        let entries = vec![
            prompt("n1", "fix it"),
            plan("c1", "pending"),
            Entry::ToolEnd {
                call: "c1".to_string(),
                output: "Plan updated.".to_string(),
                is_error: false,
                undo: None,
                refused: false,
            },
            plan("agent1/s1", "in_progress"),
            plan("c2", "done"),
            prompt("n2", "and again"),
            plan("c3", "pending"),
        ];
        let rows = rows(entries);
        let chat = build(&rows);
        assert_eq!(live(&rows), chat);
        let named: Vec<&str> = chat
            .iter()
            .map(|item| match item {
                Item::Tool(c) => c.call.as_str(),
                other => other.kind(),
            })
            .collect();
        assert_eq!(named, ["user", "agent1/s1", "c2", "user", "c3"]);
    }

    #[test]
    fn only_a_well_formed_plan_is_shown_as_a_checklist() {
        let steps = j(r#"{"steps":[{"step":"Fix it","status":"done"}]}"#);
        assert_eq!(
            plan_steps(&steps),
            Some(vec![Step {
                step: "Fix it".to_string(),
                status: Status::Done
            }])
        );
        for args in [
            "null",
            "{}",
            r#"{"steps":[]}"#,
            r#"{"steps":"Fix it"}"#,
            r#"{"steps":[{"step":"Fix it","status":"started"}]}"#,
            r#"{"steps":[null]}"#,
        ] {
            assert_eq!(plan_steps(&j(args)), None, "{args}");
        }
    }

    #[test]
    fn a_steer_stays_in_the_chat_where_the_bot_took_it_and_splits_the_reply_around_it() {
        let rows = rows(entries(
            r#"[
            { "type": "prompt", "nonce": "n1", "text": "go" },
            { "type": "text", "delta": "Walking." },
            { "type": "steered", "text": "go left" },
            { "type": "text", "delta": "Left." },
            { "type": "turn_end", "reason": "done" }
        ]"#,
        ));
        assert_eq!(
            build(&rows),
            vec![
                Item::User(user(1, "go", "n1")),
                reply(2, "Walking."),
                Item::Steered {
                    id: 3,
                    text: "go left".to_string()
                },
                reply(4, "Left.")
            ]
        );
        assert_eq!(live(&rows), build(&rows));
    }

    #[test]
    fn a_check_that_found_something_is_its_own_line_between_the_first_answer_and_the_second_not_the_bots_text()
     {
        let rows = rows(entries(
            r#"[
            { "type": "prompt", "nonce": "n1", "text": "go" },
            { "type": "text", "delta": "First." },
            { "type": "checked", "result": "failed", "note": "A file was not read.", "by": "m-check" },
            { "type": "text", "delta": "Second." },
            { "type": "checked", "result": "passed", "note": "", "by": "Reviewer" },
            { "type": "turn_end", "reason": "done" }
        ]"#,
        ));
        assert_eq!(
            build(&rows),
            vec![
                Item::User(user(1, "go", "n1")),
                reply(2, "First."),
                Item::Checked {
                    id: 3,
                    result: CheckResult::Failed,
                    note: "A file was not read.".to_string(),
                    by: Some("m-check".to_string())
                },
                reply(4, "Second."),
                Item::Checked {
                    id: 5,
                    result: CheckResult::Passed,
                    note: String::new(),
                    by: Some("Reviewer".to_string())
                },
            ]
        );
        assert_eq!(live(&rows), build(&rows));
    }

    #[test]
    fn each_result_of_a_check_says_plainly_what_happened() {
        assert_eq!(
            check_text(CheckResult::Passed, "", ""),
            "Checked: nothing to fix."
        );
        assert_eq!(
            check_text(CheckResult::Failed, "No test ran.", ""),
            "Checked: something to fix. No test ran. The bot is working on it."
        );
        let not_passed = check_text(CheckResult::NotPassed, "Still wrong.", "");
        assert!(not_passed.contains("did not pass") && not_passed.ends_with("Still wrong."));
        assert_eq!(
            check_text(CheckResult::NotChecked, "the model server answered 401", ""),
            "Not checked: the model server answered 401"
        );
    }

    #[test]
    fn a_check_says_who_made_it_the_model_or_the_bot() {
        assert_eq!(
            check_text(CheckResult::Passed, "", "Reviewer"),
            "Checked by Reviewer: nothing to fix."
        );
        assert!(
            check_text(CheckResult::Failed, "No test ran.", "m-check")
                .starts_with("Checked by m-check: something to fix.")
        );
    }

    #[test]
    fn the_check_select_holds_what_the_bot_has_and_sends_it_back_whole() {
        assert_eq!(check_value("off", "", ""), "off");
        assert_eq!(check_value("model", "gpt:x", ""), "model:gpt:x");
        assert_eq!(
            check_fields("model:gpt:x"),
            CheckFields {
                check: "model",
                check_model: Some("gpt:x"),
                check_bot: None
            }
        );
        assert_eq!(
            check_fields(&check_value("bot", "", "ab12")),
            CheckFields {
                check: "bot",
                check_model: None,
                check_bot: Some("ab12")
            }
        );
        assert_eq!(
            check_fields("own"),
            CheckFields {
                check: "own",
                check_model: None,
                check_bot: None
            }
        );
    }

    #[test]
    fn a_retry_and_a_turn_that_hit_its_step_limit_each_get_a_line() {
        let chat = chat_of(entries(
            r#"[
            { "type": "prompt", "nonce": "n1", "text": "go" },
            { "type": "retry", "attempt": 1, "of": 5, "waitMs": 2000, "error": "the model server answered 503" },
            { "type": "text", "delta": "ok" },
            { "type": "turn_end", "reason": "limit", "error": "stopped after 100 tool rounds" }
        ]"#,
        ));
        assert_eq!(
            chat[1..],
            [
                Item::Retrying {
                    id: 2,
                    attempt: 1,
                    of: 5,
                    wait_ms: 2000,
                    error: "the model server answered 503".to_string()
                },
                reply(3, "ok"),
                Item::Ended {
                    id: 4,
                    reason: "limit".to_string(),
                    error: Some("stopped after 100 tool rounds".to_string()),
                    plan_limit: None,
                },
            ]
        );
    }

    #[test]
    fn calls_that_follow_each_other_and_the_thinking_among_them_fold_into_one_run() {
        let shown = fold(&chat_of(
            [
                vec![
                    Entry::Prompt {
                        nonce: "n1".to_string(),
                        text: "go".to_string(),
                        own: false,
                    },
                    Entry::Thinking {
                        delta: "look first".to_string(),
                    },
                ],
                call(1, "run", r#"{"command":"ls"}"#, Some("a"), false),
                call(2, "run", r#"{"command":"pwd"}"#, Some("/"), false),
                call(3, "read", r#"{"path":"a.txt"}"#, Some("A"), false),
                vec![Entry::Text {
                    delta: "Done.".to_string(),
                }],
                call(4, "run", r#"{"command":"ls"}"#, Some("a"), false),
            ]
            .concat(),
        ));
        assert_eq!(kinds(&shown), ["user", "run", "reply", "run"]);
        let Shown::Run { id, parts } = &shown[1] else {
            panic!("not a run")
        };
        // The run is named by its first part, so it keeps its id while it grows.
        assert_eq!(*id, 2);
        let of: Vec<&str> = parts
            .iter()
            .map(|p| match p {
                Part::Thinking { .. } => "thinking",
                Part::Tool(_) => "tool",
            })
            .collect();
        assert_eq!(of, ["thinking", "tool", "tool", "tool"]);
    }

    #[test]
    fn work_handed_over_is_a_row_of_its_own_and_helpers_are_one_group() {
        let shown = fold(&chat_of(
            [
                call(1, "read", r#"{"path":"a"}"#, Some("A"), false),
                call(
                    2,
                    "message_bot",
                    r#"{"bot":"Bo","text":"x"}"#,
                    Some("y"),
                    false,
                ),
                call(3, "agent", r#"{"task":"look"}"#, Some("seen"), false),
                call(4, "fan_out", r#"{"tasks":["one","two"]}"#, None, false),
                call(5, "run", r#"{"command":"ls"}"#, Some("a"), false),
            ]
            .concat(),
        ));
        assert_eq!(kinds(&shown), ["run", "handover", "helpers", "run"]);
        let Shown::Helpers { parts, .. } = &shown[2] else {
            panic!("not helpers")
        };
        let lines: Vec<_> = helpers(parts).iter().map(|h| (h.task, h.ok)).collect();
        assert_eq!(lines, [("look", Some(true)), ("one", None), ("two", None)]);
    }

    #[test]
    fn a_plan_is_a_checklist_of_its_own_and_ends_the_run_before_it() {
        let plan = r#"{"steps":[{"step":"look","status":"in_progress"}]}"#;
        let shown = fold(&chat_of(
            [
                call(1, "run", r#"{"command":"ls"}"#, Some("a"), false),
                call(2, "plan", plan, Some("Plan updated."), false),
                call(3, "run", r#"{"command":"ls"}"#, Some("a"), false),
            ]
            .concat(),
        ));
        assert_eq!(kinds(&shown), ["run", "plan", "run"]);
        // A plan that is not one is a call like any other.
        assert_eq!(
            kinds(&fold(&chat_of(call(
                1,
                "plan",
                r#"{"steps":[]}"#,
                Some("no"),
                true
            )))),
            ["run"]
        );
    }

    #[test]
    fn a_run_says_what_happened_in_the_persons_words() {
        let done = parts(
            [
                call(1, "run", r#"{"command":"ls"}"#, Some("a"), false),
                call(2, "run", r#"{"command":"pwd"}"#, Some("/"), false),
                call(3, "run", r#"{"command":"id"}"#, Some("me"), false),
                call(4, "read", r#"{"path":"a.txt"}"#, Some("A"), false),
            ]
            .concat(),
        );
        assert_eq!(
            describe(&done, false, false),
            Described {
                text: "Ran 3 commands, read 1 file".to_string(),
                running: false,
                failed: 0,
                waiting: 0,
                unfinished: 0
            }
        );
        let made = parts(
            [
                call(1, "search", r#"{"pattern":"x"}"#, Some("y"), false),
                call(2, "write", r#"{"path":"a"}"#, Some("ok"), false),
                call(3, "edit", r#"{"path":"a"}"#, Some("ok"), false),
            ]
            .concat(),
        );
        assert_eq!(
            describe(&made, false, false).text,
            "Made 1 search, wrote 1 file, edited 1 file"
        );
        // An installed agent's kinds, and a connector's tool, are said too.
        let others = parts(
            [
                call(1, "execute", "{}", Some("a"), false),
                call(2, "run", "{}", Some("b"), false),
                call(3, "notes__find", "{}", Some("c"), false),
                call(4, "mystery", "{}", Some("d"), false),
            ]
            .concat(),
        );
        assert_eq!(
            describe(&others, false, false).text,
            "Ran 2 commands, used 1 notes tool, used 1 tool"
        );
    }

    #[test]
    fn a_run_still_going_says_so_one_that_is_not_going_does_not_however_it_ended() {
        let going = parts(
            [
                call(1, "run", r#"{"command":"ls"}"#, Some("a"), false),
                call(2, "run", r#"{"command":"sleep 9"}"#, None, false),
                call(3, "read", r#"{"path":"a"}"#, Some("A"), false),
            ]
            .concat(),
        );
        assert_eq!(
            describe(&going, true, false),
            Described {
                text: "Running 2 commands, read 1 file".to_string(),
                running: true,
                failed: 0,
                waiting: 0,
                unfinished: 0
            }
        );
        // The same calls in a chat whose bot stopped: no spinner for a call that will never end.
        assert!(!describe(&going, false, false).running);
        let thinking = parts(vec![Entry::Thinking {
            delta: "hm".to_string(),
        }]);
        assert_eq!(describe(&thinking, true, false).text, "Thinking…");
        assert_eq!(describe(&thinking, false, false).text, "Thought");
    }

    #[test]
    fn a_failed_call_shows_as_failed_in_the_line_whether_or_not_the_run_is_open() {
        let run = parts(
            [
                call(1, "run", r#"{"command":"ls"}"#, Some("a"), false),
                call(2, "run", r#"{"command":"nope"}"#, Some("not found"), true),
                call(3, "run", r#"{"command":"bad"}"#, Some("no"), true),
            ]
            .concat(),
        );
        assert_eq!(
            describe(&run, false, false),
            Described {
                text: "Ran 1 command".to_string(),
                running: false,
                failed: 2,
                waiting: 0,
                unfinished: 0
            }
        );
    }

    #[test]
    fn a_row_is_named_by_what_the_call_acted_on_not_by_the_tool() {
        let first = |entries: Vec<Entry>| match &parts(entries)[0] {
            Part::Tool(c) => aim(c).into_owned(),
            Part::Thinking { .. } => panic!("not a call"),
        };
        assert_eq!(
            first(call(1, "run", r#"{"command":"ls -la"}"#, Some(""), false)),
            "ls -la"
        );
        assert_eq!(
            first(call(1, "read", r#"{"path":"src/a.ts"}"#, Some(""), false)),
            "src/a.ts"
        );
        assert_eq!(
            first(call(
                1,
                "search",
                r#"{"pattern":"TODO","path":"src"}"#,
                Some(""),
                false
            )),
            "TODO in src"
        );
        assert_eq!(
            first(call(1, "search", r#"{"pattern":"TODO"}"#, Some(""), false)),
            "TODO"
        );
        // An installed agent sends a title, the raw input and where it acted.
        assert_eq!(
            first(call(
                1,
                "execute",
                r#"{"title":"List files","rawInput":{"command":"ls"}}"#,
                Some(""),
                false
            )),
            "ls"
        );
        assert_eq!(
            first(call(
                1,
                "read",
                r#"{"title":"Read a file","locations":[{"path":"/x/y.txt"}]}"#,
                Some(""),
                false
            )),
            "/x/y.txt"
        );
        assert_eq!(
            first(call(
                1,
                "browser",
                r#"{"action":"open","url":"https://example.com"}"#,
                Some(""),
                false
            )),
            "https://example.com"
        );
        assert_eq!(
            first(call(1, "mystery", "null", Some(""), false)),
            "mystery"
        );
        // The provider's own search folds with the other calls and says what was looked for.
        assert_eq!(
            first(call(
                1,
                "web_search",
                r#"{"query":"newest stable rust"}"#,
                Some(""),
                false
            )),
            "Searched the web: newest stable rust"
        );
        assert_eq!(
            first(call(1, "web_search", r#"{"query":""}"#, Some(""), false)),
            "Searched the web"
        );
        let mixed = parts(
            [
                call(1, "run", r#"{"command":"ls"}"#, Some("a"), false),
                call(2, "web_search", r#"{"query":"x"}"#, Some(""), false),
            ]
            .concat(),
        );
        assert_eq!(
            describe(&mixed, false, false).text,
            "Ran 1 command, made 1 web search"
        );
    }

    #[test]
    fn the_files_a_run_changed_are_those_of_its_write_and_edit_calls_that_worked_each_once() {
        let run = parts(
            [
                call(1, "write", r#"{"path":"a.txt"}"#, Some("wrote"), false),
                call(2, "edit", r#"{"path":"a.txt"}"#, Some("edited"), false),
                call(3, "write", r#"{"path":"b.txt"}"#, Some("no"), true),
                call(4, "write", r#"{"path":"c.txt"}"#, None, false),
                call(5, "read", r#"{"path":"d.txt"}"#, Some("D"), false),
                call(6, "run", r#"{"command":"touch e.txt"}"#, Some(""), false),
                call(
                    7,
                    "edit",
                    r#"{"title":"Edit","locations":[{"path":"/x/f.txt"}]}"#,
                    Some("ok"),
                    false,
                ),
            ]
            .concat(),
        );
        assert_eq!(changed_files(&run), ["a.txt", "/x/f.txt"]);
    }

    #[test]
    fn a_call_given_one_text_shows_that_text_anything_else_is_shown_as_json() {
        assert_eq!(given(&j(r#"{"command":"ls -la"}"#)), "ls -la");
        assert_eq!(
            given(&j(r#"{"path":"a.txt","content":"x"}"#)),
            "{\n  \"path\": \"a.txt\",\n  \"content\": \"x\"\n}"
        );
        assert_eq!(given(&j(r#"{"limit":3}"#)), "{\n  \"limit\": 3\n}");
        assert_eq!(given(&j(r#"["ls"]"#)), "[\n  \"ls\"\n]");
        assert_eq!(given(&j("null")), "null");
        // The keys stay in the order the bot gave them, and nested values are indented.
        assert_eq!(
            given(&j(r#"{"b":{"d":[],"c":{}},"a":[1,true]}"#)),
            "{\n  \"b\": {\n    \"d\": [],\n    \"c\": {}\n  },\n  \"a\": [\n    1,\n    true\n  ]\n}"
        );
    }

    #[test]
    fn a_message_is_long_past_8_lines_or_600_characters() {
        assert!(!is_long(&format!("{}a", "a\n".repeat(7))));
        assert!(is_long(&format!("{}a", "a\n".repeat(8))));
        assert!(!is_long(&"a".repeat(600)));
        assert!(is_long(&"a".repeat(601)));
    }

    #[test]
    fn a_message_has_its_time_and_the_turn_that_answers_it_how_long_it_took() {
        let rows: Vec<Row> = serde_json::from_str(
            r#"[
            { "seq": 1, "at": 1000, "entry": { "type": "prompt", "nonce": "a", "text": "one" } },
            { "seq": 2, "at": 2000, "entry": { "type": "turn_start", "nonce": "a" } },
            { "seq": 3, "at": 9000, "entry": { "type": "text", "delta": "done" } },
            { "seq": 4, "at": 14000, "entry": { "type": "turn_end", "reason": "done" } },
            { "seq": 5, "at": 20000, "entry": { "type": "prompt", "nonce": "b", "text": "two" } },
            { "seq": 6, "at": 21000, "entry": { "type": "turn_start", "nonce": "b" } }
        ]"#,
        )
        .unwrap();
        let chat = build(&rows);
        assert_eq!(
            chat[0],
            Item::User(Said {
                at: Some(1000),
                began: Some(2000),
                took: Some(12_000),
                ..user(1, "one", "a")
            })
        );
        // The second turn still runs: it began, and has not taken any time yet.
        assert_eq!(
            chat[2],
            Item::User(Said {
                at: Some(20_000),
                began: Some(21_000),
                ..user(5, "two", "b")
            })
        );
        // A line with no time has none.
        let untimed = chat_of(entries(
            r#"[{ "type": "prompt", "nonce": "a", "text": "one" }, { "type": "turn_end", "reason": "done" }]"#,
        ));
        assert_eq!(untimed, vec![Item::User(user(1, "one", "a"))]);
    }

    #[test]
    fn the_first_message_of_each_day_begins_a_day() {
        let cal = Fixed(-420);
        let noon = |d: u32| cal.ms(2030, 1, d, 12, 0);
        let said = |id: i64, at: Option<i64>| {
            Item::User(Said {
                at,
                ..user(id, "", &id.to_string())
            })
        };
        let items = [
            said(1, Some(noon(1))),
            reply(2, ""),
            said(3, Some(noon(1) + 60_000)),
            said(4, Some(noon(2))),
            said(5, None),
            said(6, Some(noon(2) + 1)),
        ];
        assert_eq!(
            day_starts(&items, &cal).into_iter().collect::<Vec<_>>(),
            [1, 4]
        );
    }

    #[test]
    fn how_full_the_model_is_comes_from_the_newest_context_entry_and_is_said_in_thousands() {
        let rows = rows(entries(
            r#"[
            { "type": "context", "used": 10000, "size": 200000 },
            { "type": "text", "delta": "hi" },
            { "type": "context", "used": 124400, "size": 200000 },
            { "type": "turn_end", "reason": "done" }
        ]"#,
        ));
        assert_eq!(
            fullness(&rows),
            Some(Fullness {
                used: 124_400,
                size: 200_000
            })
        );
        assert_eq!(fullness(&rows[1..2]), None);
        // A size of 0 would divide by nothing: it is no measure.
        assert_eq!(
            fullness(&[Row {
                seq: 1,
                at: None,
                entry: Entry::Context { used: 5, size: 0 }
            }]),
            None
        );
        assert_eq!(
            fullness_text(Fullness { used: 124_400, size: 200_000 }, false),
            FullnessText { part: 0.622, text: "Context 62% full: 124k of 200k tokens. Past 80% the bot summarises the older messages.".to_string() }
        );
        // More than the model holds is shown as full, not past it.
        assert_eq!(
            fullness_text(
                Fullness {
                    used: 900,
                    size: 800
                },
                false
            )
            .part,
            1.0
        );
        // An installed agent makes room its own way: nothing is promised of it.
        let text = fullness_text(
            Fullness {
                used: 20_000,
                size: 1_000_000,
            },
            true,
        )
        .text;
        assert_eq!(text, "Context 2% full: 20k of 1M tokens.");
        // The entry makes no line of its own in the chat.
        assert_eq!(build(&rows), vec![reply(2, "hi")]);
    }

    #[test]
    fn an_entry_of_a_type_this_version_does_not_know_makes_nothing_and_does_not_fail_its_row() {
        let rows: Vec<Row> = serde_json::from_str(
            r#"[
            { "seq": 1, "entry": { "type": "prompt", "nonce": "n1", "text": "hi" } },
            { "seq": 2, "at": 5, "entry": { "type": "from_the_future", "anything": [1, { "a": null }] } },
            { "seq": 3, "entry": { "type": "text", "delta": "yes" } }
        ]"#,
        )
        .unwrap();
        assert_eq!(rows[1].entry, Entry::Unknown);
        assert_eq!(
            build(&rows),
            vec![Item::User(user(1, "hi", "n1")), reply(3, "yes")]
        );
    }

    #[test]
    fn a_question_entry_is_read_and_makes_nothing_in_the_chat() {
        let rows: Vec<Row> = serde_json::from_str(
            r#"[{ "seq": 1, "entry": { "type": "question", "question": "Run it?", "title": "Run", "options": ["Yes", "No"], "kind": "command", "secret": { "name": "KEY", "site": "example.com" }, "askedBy": ["a1"] } }]"#,
        )
        .unwrap();
        let Entry::Question(q) = &rows[0].entry else {
            panic!("not a question")
        };
        assert_eq!(q.options, ["Yes", "No"]);
        assert_eq!(q.kind.as_deref(), Some("command"));
        assert_eq!(
            q.secret,
            Some(Secret {
                name: "KEY".to_string(),
                site: "example.com".to_string()
            })
        );
        assert_eq!(q.asked_by, Some(vec!["a1".to_string()]));
        assert_eq!(q.folder, None);
        assert_eq!(build(&rows), vec![]);
    }
}
