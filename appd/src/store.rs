//! All state in one SQLite database, `app.db`, in write-ahead mode, written
//! only by the service. Each change is its own committed transaction, so a
//! row is on disk before the service acts on it.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};

use crate::channels::{FailClass, OUTBOX_MAX_ATTEMPTS, outbox_wait_ms};
use crate::keychain;
use crate::memory_vec;
use crate::oauth::Tokens;
use crate::sys::{log, random_hex};
use crate::vault::{Job, Look, Vault};
use proto::brief::{ActionStatus, BriefCard, Risk};
use proto::connectors::{Connector, Transport};
use proto::permissions::{Grant, GrantScope, Kind, Level};
use proto::projects::{Project, Room};
use proto::prompts::SavedPrompt;
use proto::routines::RoutineCard;
use proto::routines::{ENDED_RESTART, Miss, Routine, RoutineRun};
use proto::sources::Searcher;
use proto::vault::ProposalStatus;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub mod imported;
mod skill_sources;

pub type Result<T, E = rusqlite::Error> = std::result::Result<T, E>;

pub struct Store(Connection);

/// What replacing or removing a connector took away, for the service to tell.
pub struct Replaced {
    /// The grants that were removed: the conversation of each that was for one, and its target.
    pub revoked: Vec<(Option<String>, String)>,
    /// How many rows were removed, tools confirmed as reading among them.
    pub removed: usize,
    /// The sign-in is not kept.
    pub signed_out: bool,
    /// What it was signed in with.
    pub tokens: Option<Tokens>,
    /// Which map of the replaced connector the Keychain keeps.
    secret: Option<ConnectorSecret>,
}

/// The person's approval of one revision of a Brief action, about to be dispatched.
pub struct BriefClaim<'a> {
    pub bot: &'a str,
    pub card: &'a str,
    pub action: &'a str,
    pub revision: u32,
    /// The permission and target the approval log records.
    pub kind: Kind,
    pub target: &'a str,
    pub by: AnsweredBy,
    pub at_ms: u64,
}

/// Whose file copies they are: what is kept is bounded for each, and goes with it.
#[derive(Clone, Copy)]
pub enum Owner<'a> {
    Bot(&'a str),
    /// A window's change to a project's note, which no bot made.
    Project(&'a str),
}

/// Owned counterpart to [`Owner`], for sending sync batches across threads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OwnedOwner {
    Bot(String),
    Project(String),
}

impl OwnedOwner {
    pub fn as_owner(&self) -> Owner<'_> {
        match self {
            Self::Bot(id) => Owner::Bot(id),
            Self::Project(id) => Owner::Project(id),
        }
    }
}

/// A query of whole `delivery_outbox` rows, as `outbox_row_from` reads them: every one is made
/// here, so that a new column is read by all of them.
macro_rules! outbox_rows {
    ($($rest:tt)*) => {
        concat!(
            "SELECT id, bot, routine_id, kind, chat, text, attempts, next_retry_ms, last_error, \
             dead_lettered, created_at, reply_to, file, conversation, pieces_sent, unsure \
             FROM delivery_outbox ",
            $($rest)*
        )
    };
}

/// Not a note that says a file was not sent, while that file is being tried again: what comes of
/// that says whether the note is true.
macro_rules! not_held {
    () => {
        "NOT EXISTS (SELECT 1 FROM delivery_outbox f \
         WHERE f.id = delivery_outbox.note_of AND f.dead_lettered = 0) "
    };
}

/// Outcome of dismissing a `delivery_outbox` entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DismissOutbox {
    Deleted,
    NotDeadLettered,
    NotFound,
}

/// A file as it was before a change (`file_copies`, see "Undo" in PROTOCOL.md).
#[derive(Clone)]
pub struct Kept {
    /// What the engine named it, or the service for a copy of its own.
    pub id: String,
    /// The conversation whose tool line made it.
    pub conversation: String,
    /// Full path.
    pub path: String,
    /// `None`: there was no file.
    pub earlier: Option<Vec<u8>>,
    /// Hash of what the change left; none when it left no file, and for a change the window made.
    pub after: Option<String>,
    /// Who changed it: `bot` or `user`.
    pub who: &'static str,
    pub at: u64,
    /// For a bot's copy after its call's first: that first copy's id, which undoes them all.
    pub change: Option<String>,
    /// On a call's first copy: how many copies the call kept, this one included (1 for a
    /// call that kept one). An undo of the call needs every one of them.
    pub copies: u32,
    /// The turn nonce during which a bot made this copy (`None` for user versions or legacy rows).
    pub turn_id: Option<String>,
    /// Output only: the bot whose copy it is, and whether the change was undone.
    pub bot: Option<String>,
    pub undone: bool,
    pub state: CopyState,
}

/// A file a bot's own change left, by the newest change of it (`Store::files_left`).
pub struct Left {
    pub path: String,
    /// None for a change made before the turn was kept.
    pub turn_id: Option<String>,
    pub at: u64,
    /// The conversation the change was made in, while there is one.
    pub conversation: Option<String>,
}

/// How far the change that a copy was made for has come (`file_copies.state`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CopyState {
    /// Kept, and the change may be being made.
    Pending,
    /// The file was changed (and every copy the service made of its own).
    #[default]
    Done,
    /// The file is as it was: there is nothing to undo.
    NotDone,
    /// Neither as before nor as meant.
    Unknown,
    /// An undo is putting it back.
    Undoing,
}

impl CopyState {
    const ALL: [CopyState; 5] = [
        CopyState::Pending,
        CopyState::Done,
        CopyState::NotDone,
        CopyState::Unknown,
        CopyState::Undoing,
    ];

    fn as_str(self) -> &'static str {
        match self {
            CopyState::Pending => "pending",
            CopyState::Done => "done",
            CopyState::NotDone => "not_done",
            CopyState::Unknown => "unknown",
            CopyState::Undoing => "undoing",
        }
    }
}

impl From<proto::undo::State> for CopyState {
    fn from(state: proto::undo::State) -> CopyState {
        match state {
            proto::undo::State::Done => CopyState::Done,
            proto::undo::State::NotDone => CopyState::NotDone,
            proto::undo::State::Unknown => CopyState::Unknown,
        }
    }
}

/// The columns `kept_row` reads.
const KEPT_COLUMNS: &str = "id, bot, conversation, path, earlier, after_sum, who, at, undone_at, change, copies, turn_id, \
     state";

fn kept_row(r: &rusqlite::Row) -> Result<Kept> {
    Ok(Kept {
        id: r.get(0)?,
        bot: r.get(1)?,
        conversation: r.get(2)?,
        path: r.get(3)?,
        earlier: r.get(4)?,
        after: r.get(5)?,
        who: if r.get::<_, String>(6)? == "bot" {
            "bot"
        } else {
            "user"
        },
        at: r.get(7)?,
        undone: r.get::<_, Option<u64>>(8)?.is_some(),
        change: r.get(9)?,
        copies: r.get(10)?,
        turn_id: r.get(11)?,
        state: {
            let state = r.get::<_, String>(12)?;
            (CopyState::ALL.into_iter())
                .find(|s| s.as_str() == state)
                .unwrap_or(CopyState::Unknown)
        },
    })
}

/// What a note's earlier version is, for a list.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Version {
    pub id: String,
    pub at_ms: u64,
    pub bytes: u64,
    pub by: String,
}

/// Recorded provenance for one bot memory note (`memory_provenance`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryProvenance {
    pub sha256: String,
    pub origin: String,
    pub updated_at: u64,
}

/// One recorded thumbnail frame in a bot's visual step audit filmstrip.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StepFrame {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub routine_id: Option<String>,
    pub step_index: u32,
    pub label: String,
    pub mime: String,
    pub bytes: u64,
    pub sha256: String,
    pub at_ms: u64,
}

/// Maximum byte length of a routine notepad key.
pub const MAX_NOTEPAD_KEY: usize = 64;
/// Maximum byte length of a single routine notepad value (16 KiB).
pub const MAX_NOTEPAD_VALUE: usize = 16_384;
/// Maximum combined byte length of all values in one routine's notepad (64 KiB).
pub const MAX_NOTEPAD_TOTAL: usize = 65_536;
/// Maximum number of distinct keys in one routine's notepad.
pub const MAX_NOTEPAD_KEYS: usize = 32;

/// One key-value entry in a routine's durable local notepad.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotepadEntry {
    pub key: String,
    pub value: String,
    pub updated_at: u64,
}

/// Error returned when mutating a routine's notepad.
#[derive(Debug)]
pub enum NotepadError {
    Invalid(String),
    NotFound,
    Db(rusqlite::Error),
}

/// Returns `true` when `key` is 1..=64 ASCII bytes in `[A-Za-z0-9._-]`.
pub fn valid_notepad_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= MAX_NOTEPAD_KEY
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn step_frame_row(r: &rusqlite::Row) -> Result<StepFrame> {
    Ok(StepFrame {
        id: r.get(0)?,
        conversation: r.get(1)?,
        routine_id: r.get(2)?,
        step_index: r.get(3)?,
        label: r.get(4)?,
        mime: r.get(5)?,
        bytes: r.get(6)?,
        sha256: r.get(7)?,
        at_ms: r.get(8)?,
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BotRow {
    pub id: String,
    pub name: String,
    pub created_at: u64,
}

/// Default sliding lifetime for off-the-record conversations (24 hours in milliseconds).
pub const DEFAULT_EPHEMERAL_TTL_MS: u64 = 24 * 60 * 60 * 1000;

/// One of a bot's conversations. The engine's session it works in is the store's own.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Conversation {
    pub id: String,
    pub bot: String,
    pub created_at: u64,
    /// When a prompt last went into it, in Unix milliseconds.
    pub touched_at: u64,
    /// Made from the first prompt once the bot had replied to it; empty before.
    pub title: String,
    /// What the person called it; empty when never named.
    pub name: String,
    pub pinned: bool,
    pub archived: bool,
    pub ephemeral: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<u64>,
    /// The model and thinking effort chosen for it alone; without, the bot's are used.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}

/// What begins the permission target of a site an installed agent opens.
pub const SITE: &str = "site:";

const CONVERSATION: &str = "SELECT id, bot, created_at, touched_at, title, name, pinned, archived, ephemeral, expires_at, \
     (SELECT model FROM conversation_models WHERE conversation = conversations.id), \
     (SELECT effort FROM conversation_models WHERE conversation = conversations.id) FROM conversations";

fn conversation_row(r: &rusqlite::Row) -> Result<Conversation> {
    Ok(Conversation {
        id: r.get(0)?,
        bot: r.get(1)?,
        created_at: r.get(2)?,
        touched_at: r.get(3)?,
        title: r.get(4)?,
        name: r.get(5)?,
        pinned: r.get(6)?,
        archived: r.get(7)?,
        ephemeral: r.get(8)?,
        expires_at: r.get(9)?,
        model: r.get(10)?,
        effort: r.get(11)?,
    })
}

/// What checks a bot's answers (see Check before done in PROTOCOL.md).
#[derive(Clone, Debug, PartialEq)]
pub enum CheckWith {
    Off,
    /// The bot's own model.
    Own,
    /// A model by name, on the bot's own sign-in or key.
    Model(String),
    /// Another bot of the project, by id: its model and its instructions.
    Bot(String),
}

/// A prompt that waits for its bot to be free.
pub struct Queued {
    pub conversation: String,
    pub nonce: String,
    pub text: String,
    pub mode: proto::TurnMode,
    /// The person wrote it at their own window; the service and bots queue their words too.
    pub own: bool,
}

/// A later turn a bot set itself with `check_back`: one more turn in `conversation` that starts
/// with `note`, from `due_ms` on. `chain` counts the later turns in a row it follows from. With
/// `resume` Bate set it: it goes on, in that mode, with a turn that a plan's limit stopped.
/// `chat` is the chat it was set in and answers to; none for one set in a window.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Later {
    pub id: i64,
    pub conversation: String,
    pub due_ms: u64,
    pub note: String,
    #[serde(skip)]
    pub chain: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resume: Option<String>,
    #[serde(skip)]
    pub chat: Option<LaterChat>,
}

/// A chat on a bot's channel, and the message or thread there that is answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaterChat {
    pub kind: String,
    pub chat: String,
    pub reply_to: Option<String>,
}

/// A file on its way to a chat: the one that was looked at, and no other.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SentFile {
    pub path: PathBuf,
    pub sum: String,
    /// The chat is a group, which is not paired: it gets the file while the bot answers in groups.
    pub group: bool,
}

/// A text or a file for a chat, which the outbox sends. `routine_id` is empty for what is not a
/// routine's.
pub struct NewDelivery<'a> {
    pub bot: &'a str,
    pub routine_id: &'a str,
    pub kind: &'a str,
    pub chat: &'a str,
    pub reply_to: Option<&'a str>,
    pub text: &'a str,
    pub file: Option<&'a SentFile>,
    /// Where it was said: it goes with the conversation.
    pub conversation: Option<&'a str>,
    /// The delivery of the file that this says was not sent: it goes when that one is sent.
    pub note_of: Option<i64>,
}

fn later_row(r: &rusqlite::Row) -> Result<Later> {
    let chat = match (r.get(6)?, r.get(7)?) {
        (Some(kind), Some(chat)) => Some(LaterChat {
            kind,
            chat,
            reply_to: r.get(8)?,
        }),
        _ => None,
    };
    Ok(Later {
        id: r.get(0)?,
        conversation: r.get(1)?,
        due_ms: r.get(2)?,
        note: r.get(3)?,
        chain: r.get(4)?,
        resume: r.get(5)?,
        chat,
    })
}

/// A message to store: `parent` is the message its sender was working on, if any; `check` the
/// acceptance command that came with it.
#[derive(Default)]
pub struct NewMail<'a> {
    pub from: &'a str,
    pub to: &'a str,
    pub text: &'a str,
    pub state: &'a str,
    pub at: u64,
    pub parent: Option<i64>,
    pub check: Option<&'a str>,
    pub call: Option<&'a str>,
    pub from_conversation: Option<&'a str>,
    pub limit: Option<u64>,
    pub round: u32,
    /// The request it is part of; 0: it is the first of one.
    pub request: i64,
    /// It was asked in a room of chosen bots, or for work that was.
    pub in_room: bool,
    /// The routine run its sender works for: see `RunOf`.
    pub for_run: Option<&'a RunOf>,
}

/// A run of a routine: the bot that has the routine, its id and the run's.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunOf {
    pub bot: String,
    pub routine: String,
    pub run: String,
}

/// A message from one bot to another, kept until it is answered and after.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Mail {
    pub seq: i64,
    pub from: String,
    pub to: String,
    pub text: String,
    /// `waiting` for the bot `to`, `working` with it, or `answered`.
    pub state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub at_ms: u64,
    /// The message its sender was answering when it sent this one (see `mail_askers`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<i64>,
    /// The acceptance command that came with it, and how it went.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub check: Option<MailCheck>,
    /// The sender's call that handed it over, and the two conversations it is between; the
    /// worker's is none until it has the message.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub call: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from_conversation: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to_conversation: Option<String>,
    /// Tokens used for it, what was handed on from it included.
    pub tokens: u64,
    /// Some engine that worked on it did not say what it used.
    pub unreported: bool,
    /// The most tokens it may use, as the sender's limit was when it was sent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<u64>,
    /// How many times answers to the sender had started a turn of its own that sent on, when
    /// it was sent.
    #[serde(skip)]
    pub round: u32,
    /// The person, or a change to who shares what, cancelled it or something of it: nothing
    /// of it starts after that. What a window is told is by `mark`.
    #[serde(skip)]
    pub cancelled: bool,
    /// How a cancel found it: 0 none, 1 still open (that ended it), 2 answered with a part
    /// still open (that part was ended), 3 answered and nothing open under it.
    #[serde(skip)]
    pub mark: i64,
    /// Why a cancel ended it or what was open under it.
    #[serde(skip)]
    pub why: Option<String>,
    /// The first handover of the person's request it is part of.
    pub request: i64,
    /// It was asked in a room of chosen bots, or for work that was: a device is not shown it.
    #[serde(skip)]
    pub in_room: bool,
}

/// The acceptance command of a message (`message_bot`'s `check`).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MailCheck {
    pub command: String,
    /// `asking` the person, `running`, `retry` (the worker has its one more try), or the end:
    /// `passed`, `failed` or `not_run`; none before the worker has done.
    pub state: Option<String>,
    /// With `failed`: how it ended (`exit code 1`); with `not_run`: why.
    pub note: String,
    /// What the command printed, bounded.
    pub output: String,
}

/// One line of a project's room: what the person or a bot wrote there.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RoomEntry {
    pub seq: i64,
    /// The bot's id; empty for the person.
    pub from: String,
    /// The bot it was addressed to; empty for a bot's reply, which is for the whole room.
    pub to: String,
    pub text: String,
    pub at_ms: u64,
}

const ROOM: &str = "SELECT seq, author, to_bot, text, at FROM room";

fn room_row(r: &rusqlite::Row) -> Result<RoomEntry> {
    Ok(RoomEntry {
        seq: r.get(0)?,
        from: r.get(1)?,
        to: r.get(2)?,
        text: r.get(3)?,
        at_ms: r.get(4)?,
    })
}

const MAIL: &str = "SELECT seq, from_bot, to_bot, text, state, answer, error, at, parent, check_cmd, check_state, check_note, check_out, call, from_conversation, to_conversation, tokens, unreported, cap, round, cancelled, request, in_room, why FROM mail";

fn mail_row(r: &rusqlite::Row) -> Result<Mail> {
    Ok(Mail {
        seq: r.get(0)?,
        from: r.get(1)?,
        to: r.get(2)?,
        text: r.get(3)?,
        state: r.get(4)?,
        answer: r.get(5)?,
        error: r.get(6)?,
        at_ms: r.get(7)?,
        parent: r.get(8)?,
        check: r.get::<_, Option<String>>(9)?.map(|command| MailCheck {
            command,
            state: r.get(10).ok().flatten(),
            note: r.get(11).unwrap_or_default(),
            output: r.get(12).unwrap_or_default(),
        }),
        call: r.get(13)?,
        from_conversation: r.get(14)?,
        to_conversation: r.get(15)?,
        tokens: r.get(16)?,
        unreported: r.get(17)?,
        limit: r.get(18)?,
        round: r.get(19)?,
        cancelled: r.get(20)?,
        mark: r.get(20)?,
        request: r.get(21)?,
        in_room: r.get(22)?,
        why: r.get(23)?,
    })
}

/// An installed workplace: what was approved of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Workplace {
    pub name: String,
    pub version: String,
    /// SHA-256 of its files, as hex (see `workplaces::fingerprint`).
    pub fingerprint: String,
    /// SHA-256 of the catalog's archive it was installed from: the version it is pinned to.
    pub archive: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Profile {
    pub instructions: String,
    pub avatar: String,
    pub color: String,
    /// What the person wrote that the bot does, told to the bots that may message it.
    pub about: String,
}

/// The bot a copy is made of, and what of its rows the copy gets.
pub struct Like {
    pub bot: String,
    /// Its model and limits.
    pub settings: bool,
    /// The skills that come along: whether each is off and where it came from does too.
    pub skills: Vec<String>,
    /// Its `skill_marks` from before their files were read.
    pub marks: Vec<(String, String, String)>,
}

/// Hex-encoded SHA-256 of a prompt's text, stored in `ledger.text_hash` so reusing a nonce with
/// different text can be rejected instead of silently deduplicated.
pub fn prompt_text_hash(text: &str) -> String {
    crate::download::hex(ring::digest::digest(&ring::digest::SHA256, text.as_bytes()).as_ref())
}

/// A prompt's row in the ledger: its delivery state and the SHA-256 of its prompt text (`None` for
/// rows written before schema version 3).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LedgerEntry {
    pub state: Ledger,
    pub text_hash: Option<String>,
}

impl LedgerEntry {
    /// Returns `true` when this entry recorded a `text_hash` that differs from `text`. Legacy rows
    /// without a hash (`None`) never conflict so upgrades stay backward-compatible.
    pub fn conflicts_with(&self, text: &str) -> bool {
        self.text_hash
            .as_deref()
            .is_some_and(|recorded| prompt_text_hash(text) != recorded)
    }
}

/// A named custom model provider profile. Its API key, when set, lives only in the Keychain
/// under `provider:<id>`, never in `app.db`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderProfile {
    pub id: String,
    pub name: String,
    pub url: String,
    pub default_model: Option<String>,
    /// The model that makes pictures on this server; none: it makes none.
    pub picture_model: Option<String>,
    pub has_key: bool,
}

/// A prompt's place in the ledger. A nonce is sent to the engine at most once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ledger {
    /// Written before the prompt goes to the engine; not yet admitted.
    Sending,
    /// The engine admitted it.
    Sent,
    /// The engine or the service stopped while it was `Sending`: the engine
    /// may or may not have it.
    Uncertain,
}

impl Ledger {
    fn as_str(self) -> &'static str {
        match self {
            Ledger::Sending => "sending",
            Ledger::Sent => "sent",
            Ledger::Uncertain => "uncertain",
        }
    }
    fn parse(s: &str) -> Ledger {
        match s {
            "sent" => Ledger::Sent,
            "sending" => Ledger::Sending,
            _ => Ledger::Uncertain,
        }
    }
}

/// Every relation is a foreign key: the rows of a bot go with it (`ON DELETE CASCADE`), and a
/// bot's project and a project's lead are cleared when what they point at is deleted.
const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS bots(id TEXT PRIMARY KEY, name TEXT NOT NULL, created_at INTEGER NOT NULL, project TEXT REFERENCES projects(id) ON DELETE SET NULL, browser_profile TEXT NOT NULL DEFAULT 'default');
CREATE INDEX IF NOT EXISTS bots_project ON bots(project);
CREATE TABLE IF NOT EXISTS conversations(id TEXT PRIMARY KEY, bot TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE, created_at INTEGER NOT NULL, touched_at INTEGER NOT NULL, session TEXT, title TEXT NOT NULL DEFAULT '', name TEXT NOT NULL DEFAULT '', pinned INTEGER NOT NULL DEFAULT 0, archived INTEGER NOT NULL DEFAULT 0, ephemeral INTEGER NOT NULL DEFAULT 0, expires_at INTEGER);
CREATE INDEX IF NOT EXISTS conversations_bot ON conversations(bot, touched_at);
CREATE TABLE IF NOT EXISTS earlier_sessions(conversation TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE, session TEXT NOT NULL, PRIMARY KEY(conversation, session));
CREATE TABLE IF NOT EXISTS deleting(conversation TEXT PRIMARY KEY, bot TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE, sessions TEXT NOT NULL, frames TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS transcript(seq INTEGER PRIMARY KEY AUTOINCREMENT, conversation TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE, at INTEGER NOT NULL, entry TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS transcript_conversation ON transcript(conversation, seq);
CREATE TABLE IF NOT EXISTS kept_replies(seq INTEGER PRIMARY KEY REFERENCES transcript(seq) ON DELETE CASCADE, conversation TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE, at INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS kept_replies_conversation ON kept_replies(conversation);
CREATE TABLE IF NOT EXISTS ledger(bot TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE, nonce TEXT NOT NULL, state TEXT NOT NULL, at INTEGER NOT NULL, text_hash TEXT, PRIMARY KEY(bot, nonce));
CREATE TABLE IF NOT EXISTS queue(seq INTEGER PRIMARY KEY, conversation TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE, nonce TEXT NOT NULL, text TEXT NOT NULL, mode TEXT NOT NULL DEFAULT 'act', own INTEGER NOT NULL DEFAULT 0, UNIQUE(conversation, nonce));
CREATE TABLE IF NOT EXISTS later(id INTEGER PRIMARY KEY AUTOINCREMENT, bot TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE, conversation TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE, due_ms INTEGER NOT NULL, note TEXT NOT NULL, chain INTEGER NOT NULL, resume TEXT, chat_kind TEXT, chat TEXT, reply_to TEXT);
CREATE INDEX IF NOT EXISTS later_due ON later(due_ms);
CREATE TABLE IF NOT EXISTS questions(conversation TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE, question TEXT NOT NULL, entry TEXT NOT NULL, PRIMARY KEY(conversation, question));
CREATE TABLE IF NOT EXISTS access(bot TEXT PRIMARY KEY REFERENCES bots(id) ON DELETE CASCADE, whole_disk INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS bot_extra_folders(bot TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE, path TEXT NOT NULL, read_only INTEGER NOT NULL DEFAULT 1, position INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(bot, path));
CREATE TABLE IF NOT EXISTS network(bot TEXT PRIMARY KEY REFERENCES bots(id) ON DELETE CASCADE, hosts TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS agents(bot TEXT PRIMARY KEY REFERENCES bots(id) ON DELETE CASCADE, command TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS permissions(bot TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE, kind TEXT NOT NULL, level TEXT NOT NULL, PRIMARY KEY(bot, kind));
CREATE TABLE IF NOT EXISTS grants(bot TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE, kind TEXT NOT NULL, target TEXT NOT NULL, at INTEGER NOT NULL, scope TEXT NOT NULL DEFAULT 'exact', PRIMARY KEY(bot, kind, target));
CREATE TABLE IF NOT EXISTS approval_log(id INTEGER PRIMARY KEY, bot TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE, conversation TEXT, at INTEGER NOT NULL, kind TEXT NOT NULL, target TEXT NOT NULL, decision TEXT NOT NULL, scope TEXT NOT NULL, answered_by TEXT NOT NULL, hash TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS idx_approval_log_bot ON approval_log(bot, id);
CREATE TABLE IF NOT EXISTS conversation_grants(conversation TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE, kind TEXT NOT NULL, target TEXT NOT NULL, at INTEGER NOT NULL, scope TEXT NOT NULL DEFAULT 'exact', PRIMARY KEY(conversation, kind, target));
CREATE TABLE IF NOT EXISTS usage(bot TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE, day TEXT NOT NULL, conversation TEXT NOT NULL, input INTEGER NOT NULL DEFAULT 0, cached INTEGER NOT NULL DEFAULT 0, output INTEGER NOT NULL DEFAULT 0, unreported INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(bot, day, conversation));
CREATE TABLE IF NOT EXISTS token_events(seq INTEGER PRIMARY KEY AUTOINCREMENT, bot TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE, source TEXT NOT NULL, model TEXT NOT NULL, input INTEGER NOT NULL, cached INTEGER NOT NULL, output INTEGER NOT NULL, at INTEGER NOT NULL, cost INTEGER);
CREATE INDEX IF NOT EXISTS idx_token_events_bot_at ON token_events(bot, at);
CREATE TABLE IF NOT EXISTS token_limits(bot TEXT PRIMARY KEY REFERENCES bots(id) ON DELETE CASCADE, day INTEGER, month INTEGER, everything INTEGER NOT NULL DEFAULT 0, daily_spend_cents INTEGER DEFAULT 200);
CREATE TABLE IF NOT EXISTS blocked_tools(bot TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE, tool TEXT NOT NULL, PRIMARY KEY(bot, tool));
CREATE TABLE IF NOT EXISTS read_tools(bot TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE, tool TEXT NOT NULL, PRIMARY KEY(bot, tool));
CREATE TABLE IF NOT EXISTS routines(bot TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE, id TEXT NOT NULL, routine TEXT NOT NULL, webhook_hmac_header TEXT, webhook_rate_limit INTEGER, PRIMARY KEY(bot, id));
CREATE TABLE IF NOT EXISTS routine_usage(bot TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE, routine TEXT NOT NULL, day TEXT NOT NULL, tokens INTEGER NOT NULL DEFAULT 0, told INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(bot, routine, day));
CREATE TABLE IF NOT EXISTS routine_miss(bot TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE, routine TEXT NOT NULL, miss TEXT NOT NULL, PRIMARY KEY(bot, routine));
CREATE TABLE IF NOT EXISTS held_notices(bot TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE, kind TEXT NOT NULL, conversation TEXT NOT NULL, about TEXT NOT NULL, at INTEGER NOT NULL, PRIMARY KEY(bot, kind, conversation, about));
CREATE TABLE IF NOT EXISTS keep_awake(id INTEGER PRIMARY KEY CHECK (id = 1), enabled INTEGER NOT NULL, on_battery INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS routine_runs(seq INTEGER PRIMARY KEY AUTOINCREMENT, bot TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE, routine TEXT NOT NULL, run TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS routine_runs_of ON routine_runs(bot, routine, seq);
CREATE TABLE IF NOT EXISTS webhook_deliveries(bot TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE, routine TEXT NOT NULL, delivery_id TEXT NOT NULL, seen_at INTEGER NOT NULL, PRIMARY KEY(bot, routine, delivery_id));
CREATE INDEX IF NOT EXISTS webhook_deliveries_seen ON webhook_deliveries(bot, routine, seen_at);
CREATE TABLE IF NOT EXISTS routine_dedup(seq INTEGER PRIMARY KEY AUTOINCREMENT, bot TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE, routine TEXT NOT NULL, hash TEXT NOT NULL, at_ms INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS routine_dedup_of ON routine_dedup(bot, routine, seq);
CREATE TABLE IF NOT EXISTS routine_notepad(bot TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE, routine TEXT NOT NULL, key TEXT NOT NULL, value TEXT NOT NULL, updated_at INTEGER NOT NULL, PRIMARY KEY(bot, routine, key));
CREATE TABLE IF NOT EXISTS oauth(bot TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE, name TEXT NOT NULL, key TEXT NOT NULL UNIQUE, tokens TEXT, PRIMARY KEY(bot, name));
CREATE TABLE IF NOT EXISTS secrets(bot TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE, name TEXT NOT NULL, site TEXT NOT NULL, profile TEXT NOT NULL DEFAULT '', PRIMARY KEY(bot, name));
CREATE TABLE IF NOT EXISTS projects(id TEXT PRIMARY KEY, project TEXT NOT NULL, lead TEXT REFERENCES bots(id) ON DELETE SET NULL);
CREATE TABLE IF NOT EXISTS workplaces(name TEXT PRIMARY KEY, version TEXT NOT NULL, fingerprint TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS workplace_archives(name TEXT PRIMARY KEY, sha256 TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS connectors(bot TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE, name TEXT NOT NULL, connector TEXT NOT NULL, PRIMARY KEY(bot, name));
CREATE TABLE IF NOT EXISTS skills_off(bot TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE, name TEXT NOT NULL, PRIMARY KEY(bot, name));
CREATE TABLE IF NOT EXISTS skill_sources(bot TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE, name TEXT NOT NULL, repository TEXT NOT NULL, folder TEXT NOT NULL, commit_id TEXT NOT NULL, unverified INTEGER NOT NULL, PRIMARY KEY(bot, name));
CREATE TABLE IF NOT EXISTS profiles(bot TEXT PRIMARY KEY REFERENCES bots(id) ON DELETE CASCADE, instructions TEXT NOT NULL DEFAULT '', avatar TEXT NOT NULL DEFAULT '', color TEXT NOT NULL DEFAULT '', position INTEGER, about TEXT NOT NULL DEFAULT '');
CREATE TABLE IF NOT EXISTS instruction_versions(id INTEGER PRIMARY KEY AUTOINCREMENT, bot TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE, at INTEGER, text TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS instruction_versions_bot ON instruction_versions(bot, id);
CREATE TABLE IF NOT EXISTS models(bot TEXT PRIMARY KEY REFERENCES bots(id) ON DELETE CASCADE, model TEXT NOT NULL, effort TEXT);
CREATE TABLE IF NOT EXISTS fallback_models(bot TEXT PRIMARY KEY REFERENCES bots(id) ON DELETE CASCADE, model TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS fast_models(bot TEXT PRIMARY KEY REFERENCES bots(id) ON DELETE CASCADE, model TEXT NOT NULL DEFAULT '', auto_route INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS brief_cards(id TEXT PRIMARY KEY, bot TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE, conversation TEXT NOT NULL, card TEXT NOT NULL, at INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS brief_cards_bot ON brief_cards(bot, at);
CREATE TABLE IF NOT EXISTS routine_cards(id TEXT PRIMARY KEY, bot TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE, conversation TEXT NOT NULL, card TEXT NOT NULL, notice TEXT, at INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS routine_cards_bot ON routine_cards(bot, at);
CREATE TABLE IF NOT EXISTS notification_prefs(id INTEGER PRIMARY KEY CHECK (id = 1), level TEXT NOT NULL, quiet_start TEXT NOT NULL, quiet_end TEXT NOT NULL, snooze_until_ms INTEGER NOT NULL DEFAULT 0, done TEXT NOT NULL DEFAULT 'long');
CREATE TABLE IF NOT EXISTS step_limits(bot TEXT PRIMARY KEY REFERENCES bots(id) ON DELETE CASCADE, steps INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS checks(bot TEXT PRIMARY KEY REFERENCES bots(id) ON DELETE CASCADE, kind TEXT NOT NULL, with_what TEXT NOT NULL DEFAULT '');
CREATE TABLE IF NOT EXISTS paused(bot TEXT PRIMARY KEY REFERENCES bots(id) ON DELETE CASCADE, by_all INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS web_search(bot TEXT PRIMARY KEY REFERENCES bots(id) ON DELETE CASCADE, enabled INTEGER NOT NULL, own INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS make_pictures(bot TEXT PRIMARY KEY REFERENCES bots(id) ON DELETE CASCADE, enabled INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS providers(id INTEGER PRIMARY KEY CHECK (id = 1), url TEXT NOT NULL, key TEXT, model TEXT);
CREATE TABLE IF NOT EXISTS models_provider(id INTEGER PRIMARY KEY CHECK (id = 1), provider TEXT NOT NULL, unseen TEXT NOT NULL DEFAULT '[]');
CREATE TABLE IF NOT EXISTS provider_profiles(id TEXT PRIMARY KEY, name TEXT NOT NULL, url TEXT NOT NULL, default_model TEXT, has_key INTEGER NOT NULL DEFAULT 0, created_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS bot_providers(bot TEXT PRIMARY KEY REFERENCES bots(id) ON DELETE CASCADE, provider_id TEXT NOT NULL REFERENCES provider_profiles(id) ON DELETE CASCADE);
CREATE TABLE IF NOT EXISTS shortcuts_folder(id INTEGER PRIMARY KEY CHECK (id = 1), folder TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS about_you(id INTEGER PRIMARY KEY CHECK (id = 1), text TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS saved_prompts(name TEXT PRIMARY KEY, text TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS quick_ask(id INTEGER PRIMARY KEY CHECK (id = 1), shortcut TEXT NOT NULL, selection INTEGER NOT NULL, screenshot INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS chatgpt(id INTEGER PRIMARY KEY CHECK (id = 1), host_id TEXT NOT NULL, client_id TEXT NOT NULL, access_token TEXT NOT NULL, refresh_token TEXT NOT NULL, expires_ms INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS chatgpt_suspect(id INTEGER PRIMARY KEY CHECK (id = 1), client_id TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS channels(bot TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE, kind TEXT NOT NULL, token TEXT NOT NULL, allow_groups INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(bot, kind));
CREATE TABLE IF NOT EXISTS queued_chats(bot TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE, kind TEXT NOT NULL, chat TEXT NOT NULL, PRIMARY KEY(bot, kind, chat));
CREATE TABLE IF NOT EXISTS chats(bot TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE, kind TEXT NOT NULL, chat TEXT NOT NULL, name TEXT NOT NULL, sender TEXT NOT NULL DEFAULT '', PRIMARY KEY(bot, kind, chat));
CREATE TABLE IF NOT EXISTS mail(seq INTEGER PRIMARY KEY AUTOINCREMENT, from_bot TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE, to_bot TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE, text TEXT NOT NULL, state TEXT NOT NULL, answer TEXT, error TEXT, at INTEGER NOT NULL, parent INTEGER, check_cmd TEXT, check_state TEXT, check_note TEXT NOT NULL DEFAULT '', check_out TEXT NOT NULL DEFAULT '', call TEXT, from_conversation TEXT, to_conversation TEXT, tokens INTEGER NOT NULL DEFAULT 0, unreported INTEGER NOT NULL DEFAULT 0, cap INTEGER, round INTEGER NOT NULL DEFAULT 0, cancelled INTEGER NOT NULL DEFAULT 0, untold INTEGER NOT NULL DEFAULT 0, request INTEGER NOT NULL DEFAULT 0, in_room INTEGER NOT NULL DEFAULT 0, why TEXT, for_run TEXT);
CREATE TABLE IF NOT EXISTS rooms(id TEXT PRIMARY KEY, name TEXT NOT NULL, bots TEXT NOT NULL, lead TEXT);
CREATE TABLE IF NOT EXISTS room(seq INTEGER PRIMARY KEY AUTOINCREMENT, project TEXT NOT NULL, author TEXT NOT NULL, to_bot TEXT NOT NULL, text TEXT NOT NULL, at INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS room_project ON room(project, seq);
CREATE INDEX IF NOT EXISTS mail_to ON mail(to_bot, state, seq);
CREATE INDEX IF NOT EXISTS mail_from ON mail(from_bot);
CREATE TABLE IF NOT EXISTS file_copies(n INTEGER PRIMARY KEY AUTOINCREMENT, id TEXT NOT NULL UNIQUE, bot TEXT REFERENCES bots(id) ON DELETE CASCADE, project TEXT REFERENCES projects(id) ON DELETE CASCADE, conversation TEXT NOT NULL, path TEXT NOT NULL, earlier BLOB, after_sum TEXT, who TEXT NOT NULL, at INTEGER NOT NULL, undone_at INTEGER, told INTEGER NOT NULL DEFAULT 0, change TEXT, copies INTEGER NOT NULL DEFAULT 1, turn_id TEXT, state TEXT NOT NULL DEFAULT 'done');
CREATE INDEX IF NOT EXISTS file_copies_path ON file_copies(path);
CREATE TABLE IF NOT EXISTS imported(conversation TEXT PRIMARY KEY REFERENCES conversations(id) ON DELETE CASCADE, source TEXT NOT NULL, source_id TEXT NOT NULL, messages INTEGER NOT NULL, told TEXT NOT NULL DEFAULT '');
CREATE INDEX IF NOT EXISTS imported_from ON imported(source, source_id);
CREATE TABLE IF NOT EXISTS seen(conversation TEXT PRIMARY KEY REFERENCES conversations(id) ON DELETE CASCADE, seq INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS search_items(seq INTEGER PRIMARY KEY, conversation TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE, at INTEGER NOT NULL, kind TEXT NOT NULL, text TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS search_items_conversation ON search_items(conversation, seq);
CREATE VIRTUAL TABLE IF NOT EXISTS search_fts USING fts5(text, content='', contentless_delete=1, tokenize='trigram');
CREATE TRIGGER IF NOT EXISTS search_items_ai AFTER INSERT ON search_items BEGIN SELECT 1; END;
CREATE TRIGGER IF NOT EXISTS search_items_ad AFTER DELETE ON search_items BEGIN DELETE FROM search_fts WHERE rowid = old.seq; END;
CREATE TRIGGER IF NOT EXISTS search_items_au AFTER UPDATE ON search_items BEGIN SELECT 1; END;
CREATE TABLE IF NOT EXISTS memory_index(id INTEGER PRIMARY KEY AUTOINCREMENT, owner_key TEXT NOT NULL, bot TEXT REFERENCES bots(id) ON DELETE CASCADE, project TEXT REFERENCES projects(id) ON DELETE CASCADE, name TEXT NOT NULL, text TEXT NOT NULL, modified_ms INTEGER NOT NULL, UNIQUE(owner_key, name));
CREATE INDEX IF NOT EXISTS memory_index_bot ON memory_index(bot);
CREATE INDEX IF NOT EXISTS memory_index_project ON memory_index(project);
CREATE VIRTUAL TABLE IF NOT EXISTS memory_fts USING fts5(name, text, content='', contentless_delete=1, tokenize='trigram');
CREATE TRIGGER IF NOT EXISTS memory_index_ai AFTER INSERT ON memory_index BEGIN SELECT 1; END;
CREATE TRIGGER IF NOT EXISTS memory_index_ad AFTER DELETE ON memory_index BEGIN DELETE FROM memory_fts WHERE rowid = old.id; END;
CREATE TRIGGER IF NOT EXISTS memory_index_au AFTER UPDATE ON memory_index BEGIN SELECT 1; END;
CREATE TABLE IF NOT EXISTS memory_vectors(owner_key TEXT NOT NULL, bot TEXT REFERENCES bots(id) ON DELETE CASCADE, project TEXT REFERENCES projects(id) ON DELETE CASCADE, name TEXT NOT NULL, chunk INTEGER NOT NULL DEFAULT 0, content_hash TEXT NOT NULL, dims INTEGER NOT NULL, embedding BLOB NOT NULL, PRIMARY KEY(owner_key, name, chunk));
CREATE INDEX IF NOT EXISTS memory_vectors_bot ON memory_vectors(bot);
CREATE INDEX IF NOT EXISTS memory_vectors_project ON memory_vectors(project);
CREATE TABLE IF NOT EXISTS step_frames(id TEXT PRIMARY KEY, bot TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE, conversation TEXT, routine_id TEXT, step_index INTEGER NOT NULL, label TEXT NOT NULL, mime TEXT NOT NULL, bytes INTEGER NOT NULL, sha256 TEXT NOT NULL, filename TEXT NOT NULL, at INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS step_frames_bot_at ON step_frames(bot, at DESC, id DESC);
CREATE TABLE IF NOT EXISTS delivery_outbox(id INTEGER PRIMARY KEY AUTOINCREMENT, bot TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE, routine_id TEXT NOT NULL, kind TEXT NOT NULL, chat TEXT NOT NULL, text TEXT NOT NULL, attempts INTEGER NOT NULL DEFAULT 0, next_retry_ms INTEGER NOT NULL DEFAULT 0, last_error TEXT NOT NULL DEFAULT '', dead_lettered INTEGER NOT NULL DEFAULT 0, created_at INTEGER NOT NULL, reply_to TEXT, file TEXT, conversation TEXT, pieces_sent INTEGER NOT NULL DEFAULT 0, note_of INTEGER, unsure INTEGER NOT NULL DEFAULT 0);
CREATE INDEX IF NOT EXISTS delivery_outbox_due ON delivery_outbox(dead_lettered, next_retry_ms, id);
CREATE INDEX IF NOT EXISTS delivery_outbox_bot ON delivery_outbox(bot, dead_lettered, id);
CREATE TABLE IF NOT EXISTS memory_provenance(bot TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE, name TEXT NOT NULL, sha256 TEXT NOT NULL, origin TEXT NOT NULL, updated_at INTEGER NOT NULL, PRIMARY KEY(bot, name));
CREATE TABLE IF NOT EXISTS conversation_drafts(conversation TEXT PRIMARY KEY REFERENCES conversations(id) ON DELETE CASCADE, bot TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE, text TEXT NOT NULL, updated_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS conversation_models(conversation TEXT PRIMARY KEY REFERENCES conversations(id) ON DELETE CASCADE, model TEXT NOT NULL, effort TEXT);
CREATE TABLE IF NOT EXISTS vaults(id TEXT PRIMARY KEY, path TEXT NOT NULL, ino INTEGER NOT NULL, active INTEGER NOT NULL DEFAULT 0, UNIQUE(path, ino));
CREATE TABLE IF NOT EXISTS vault_bots(bot TEXT PRIMARY KEY REFERENCES bots(id) ON DELETE CASCADE);
CREATE TABLE IF NOT EXISTS note_proposals(id TEXT PRIMARY KEY, bot TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE, conversation TEXT NOT NULL, vault TEXT NOT NULL REFERENCES vaults(id), path TEXT NOT NULL, base BLOB, content BLOB NOT NULL, folder INTEGER, made TEXT NOT NULL, status TEXT NOT NULL, reason TEXT NOT NULL, unreadable INTEGER NOT NULL, revision INTEGER NOT NULL, at INTEGER NOT NULL, changed_at INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS note_proposals_bot ON note_proposals(bot, status);
CREATE TABLE IF NOT EXISTS study_bot(bot TEXT PRIMARY KEY REFERENCES bots(id) ON DELETE CASCADE);
CREATE TABLE IF NOT EXISTS study_handoffs(conversation TEXT PRIMARY KEY REFERENCES conversations(id) ON DELETE CASCADE, bot TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE, source TEXT NOT NULL, card TEXT NOT NULL, source_name TEXT NOT NULL, card_at INTEGER NOT NULL, topic TEXT NOT NULL, path TEXT NOT NULL, at INTEGER NOT NULL);
";

/// What `PRAGMA user_version` holds: 0 before relations were foreign keys, 1 for those, 2 once
/// a bot has many conversations and the transcript, the waiting prompts and the open questions
/// belong to a conversation, 3 once `ledger` records a SHA-256 `text_hash` per prompt nonce, 4
/// once Brief actions have outcomes and revisions, 5 once the search indexes hold text without
/// its marks.
pub const SCHEMA_VERSION: i64 = 5;

/// What the search indexes hold is the text `proto::fold` makes of a row, which SQL alone cannot
/// make. So the triggers that fill them are each connection's own: one stored in the database
/// would call a function that an older service does not have, and every write of its would fail.
/// The stored triggers of the same tables only take rows out, and hold the names an older service
/// would otherwise give its own. What it writes meanwhile is indexed when this one moves the
/// database again. A change to `proto::fold` needs a new `SCHEMA_VERSION` and another re-index.
fn index_triggers(conn: &Connection) -> Result<()> {
    use rusqlite::functions::FunctionFlags;
    conn.create_scalar_function(
        "fold",
        1,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        |ctx| {
            let text = ctx
                .get_raw(0)
                .as_str()
                .map_err(|e| rusqlite::Error::UserFunctionError(Box::new(e)))?;
            Ok(proto::fold::fold(text))
        },
    )?;
    conn.execute_batch(
        "CREATE TEMP TRIGGER IF NOT EXISTS search_fold_ai AFTER INSERT ON main.search_items BEGIN \
           INSERT INTO search_fts(rowid, text) VALUES (new.seq, fold(new.text)); END; \
         CREATE TEMP TRIGGER IF NOT EXISTS search_fold_au AFTER UPDATE ON main.search_items BEGIN \
           DELETE FROM search_fts WHERE rowid = old.seq; \
           INSERT INTO search_fts(rowid, text) VALUES (new.seq, fold(new.text)); END; \
         CREATE TEMP TRIGGER IF NOT EXISTS memory_fold_ai AFTER INSERT ON main.memory_index BEGIN \
           INSERT INTO memory_fts(rowid, name, text) VALUES (new.id, fold(new.name), fold(new.text)); END; \
         CREATE TEMP TRIGGER IF NOT EXISTS memory_fold_au AFTER UPDATE ON main.memory_index BEGIN \
           DELETE FROM memory_fts WHERE rowid = old.id; \
           INSERT INTO memory_fts(rowid, name, text) VALUES (new.id, fold(new.name), fold(new.text)); END;",
    )
}

/// Every table that holds rows of a bot, in its `bot` column, besides `bots`, `mail` and
/// `conversations`. A test compares it with the schema: a new table with a `bot` column that is
/// not here fails it.
const BOT_TABLES: &[&str] = &[
    "queued_chats",
    "deleting",
    "ledger",
    "access",
    "bot_extra_folders",
    "network",
    "agents",
    "permissions",
    "grants",
    "approval_log",
    "blocked_tools",
    "read_tools",
    "routines",
    "routine_miss",
    "routine_runs",
    "webhook_deliveries",
    "routine_dedup",
    "routine_notepad",
    "oauth",
    "connectors",
    "skills_off",
    "skill_sources",
    "profiles",
    "models",
    "fallback_models",
    "fast_models",
    "brief_cards",
    "routine_cards",
    "step_limits",
    "web_search",
    "make_pictures",
    "checks",
    "paused",
    "channels",
    "chats",
    "usage",
    "token_events",
    "held_notices",
    "token_limits",
    "secrets",
    "later",
    "bot_providers",
    "step_frames",
    "routine_usage",
    "delivery_outbox",
    "memory_provenance",
    "memory_vectors",
    "conversation_drafts",
    "vault_bots",
    "note_proposals",
    "study_bot",
    "study_handoffs",
    "instruction_versions",
];

/// The tables that hold rows of a conversation, in their `conversation` column. A database of
/// version 1 or less holds them in a `bot` column; its bot's one conversation takes them.
const CONVERSATION_TABLES: [&str; 3] = ["transcript", "queue", "questions"];

/// An error of the kind the database gives for a row it refuses.
fn refused(why: &str) -> rusqlite::Error {
    let code = rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CONSTRAINT);
    rusqlite::Error::SqliteFailure(code, Some(why.to_owned()))
}

/// The `user_version` of `conn` when it holds a database from before this schema, which is to
/// be moved.
fn old_version(conn: &Connection) -> Result<Option<i64>> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    Ok((version < SCHEMA_VERSION && has_table(conn, "bots")?).then_some(version))
}

/// The move cannot be undone, and an older version cannot read its result: before it, keeps one
/// copy of the database next to it, `<file>.before-N`, readable by its owner only, where N is
/// one more than the version the database has (`before-1` holds one from before foreign keys,
/// `before-2` one of version 1, `before-3` one of version 2, and so on). A copy that is already there is
/// kept (a move that failed is tried again from the same database). Without the copy there is no
/// move.
fn back_up(conn: &Connection, path: &Path) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let Some(version) = old_version(conn)? else {
        return Ok(());
    };
    let file = path.file_name().expect("a database file").to_string_lossy();
    let (copy, part) = (
        path.with_file_name(format!("{file}.before-{}", version + 1)),
        path.with_file_name(format!("{file}.before-{}.part", version + 1)),
    );
    if copy.exists() {
        return Ok(());
    }
    let failed = |e: String| rusqlite::Error::ToSqlConversionFailure(e.into());
    let _ = std::fs::remove_file(&part);
    // `VACUUM INTO` writes into an empty file, so it can be made private first. Under another
    // name until whole: a half-written copy is not kept.
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&part)
        .map_err(|e| failed(format!("{}: {e}", part.display())))?;
    let target = part
        .to_str()
        .ok_or_else(|| failed("the path is not text".into()))?;
    let copied = conn
        .execute("VACUUM INTO ?1", [target])
        .map(drop)
        .and_then(|()| {
            std::fs::rename(&part, &copy).map_err(|e| failed(format!("{}: {e}", copy.display())))
        });
    if let Err(e) = copied {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    log!(
        "{}: kept as it was before the move to version {SCHEMA_VERSION}",
        copy.display()
    );
    Ok(())
}

/// A Study conversation and the card it was started from. What the note says of its origin
/// comes from here, never from the bot.
pub struct StudyHandoff {
    pub conversation: String,
    pub bot: String,
    pub source: String,
    pub card: String,
    pub source_name: String,
    pub card_at: u64,
    pub topic: String,
    /// Where the note is wanted: another name is taken when a note is there.
    pub path: String,
    pub at: u64,
}

/// The stored cards whose JSON `filter` picks: each row's owner and card.
/// A change to a note that a bot proposed.
#[derive(Clone, Debug)]
pub struct Proposal {
    pub bot: String,
    pub conversation: String,
    /// The id of the vault it was proposed for.
    pub vault: String,
    pub job: Job,
    pub status: ProposalStatus,
    /// Why it stands as it does, for the person; empty when there is nothing to say.
    pub reason: String,
    /// The note cannot be read as a note now: nothing can be approved.
    pub unreadable: bool,
    pub revision: u32,
    pub at_ms: u64,
    pub changed_ms: u64,
}

const PROPOSAL: &str = "id, bot, conversation, vault, path, base, content, folder, made, status, \
                        reason, unreadable, revision, at, changed_at";

/// Most settled proposals that are kept, with their earlier text.
const KEPT_PROPOSALS: u32 = 100;

fn proposal_row(r: &rusqlite::Row) -> Result<Proposal> {
    Ok(Proposal {
        bot: r.get(1)?,
        conversation: r.get(2)?,
        vault: r.get(3)?,
        job: Job {
            id: r.get(0)?,
            content: r.get(6)?,
            note: Look {
                path: r.get(4)?,
                base: r.get(5)?,
                folder: r.get::<_, Option<i64>>(7)?.map(|ino| ino as u64),
                missing: parse(r.get(8)?)?,
            },
        },
        status: ProposalStatus::parse(&r.get::<_, String>(9)?)
            .ok_or_else(|| refused("a proposal's status"))?,
        reason: r.get(10)?,
        unreadable: r.get(11)?,
        revision: r.get(12)?,
        at_ms: r.get(13)?,
        changed_ms: r.get(14)?,
    })
}

fn write_proposal(conn: &Connection, p: &Proposal) -> Result<()> {
    conn.execute(
        &format!(
            "INSERT INTO note_proposals({PROPOSAL}) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15) \
             ON CONFLICT(id) DO UPDATE SET path = ?5, base = ?6, folder = ?8, made = ?9, status = ?10, \
             reason = ?11, unreadable = ?12, revision = ?13, changed_at = ?15"
        ),
        params![
            p.job.id,
            p.bot,
            p.conversation,
            p.vault,
            p.job.note.path,
            p.job.note.base,
            p.job.content,
            p.job.note.folder.map(|ino| ino as i64),
            json(&p.job.note.missing),
            p.status.name(),
            p.reason,
            p.unreadable,
            p.revision,
            p.at_ms,
            p.changed_ms,
        ],
    )?;
    // What waits or was not finished stays; the oldest of the rest goes.
    conn.execute(
        "DELETE FROM note_proposals WHERE id IN (SELECT id FROM note_proposals \
         WHERE status IN ('applied', 'undone', 'dismissed', 'uncertain') \
         ORDER BY changed_at DESC, rowid DESC LIMIT -1 OFFSET ?1)",
        [KEPT_PROPOSALS],
    )?;
    Ok(())
}

/// What stands in a transcript in place of words the person had forgotten.
const FORGOTTEN: &str = "[forgotten by user]";

/// What the conversations of a bot have of some words, before any of it is changed.
#[derive(Default)]
pub struct Said {
    /// The entry and how many times it has them. A reply stored in pieces is one entry, its first.
    pub entries: Vec<(i64, usize)>,
    /// The conversations those are in.
    pub conversations: Vec<String>,
    /// The cards that have them and that no entry shows, so no entry counts them.
    pub cards: Vec<String>,
    /// The entries as they are without the words.
    changes: Vec<(i64, String)>,
}

impl Said {
    fn add(&mut self, conversation: &str, seq: i64, found: usize) {
        self.entries.push((seq, found));
        if self.conversations.last().is_none_or(|c| c != conversation) {
            self.conversations.push(conversation.to_owned());
        }
    }
}

/// Entries in a row whose pieces the person reads as one text: a reply, or the thinking before it.
#[derive(Default)]
struct Run {
    conversation: String,
    kind: String,
    pieces: Vec<(i64, Value)>,
}

impl Run {
    fn end(&mut self, query: &str, said: &mut Said) {
        let pieces = std::mem::take(&mut self.pieces);
        let texts: Vec<&str> = (pieces.iter())
            .map(|(_, entry)| entry["delta"].as_str().unwrap_or_default())
            .collect();
        let places = words_in(&texts.concat(), query);
        let (Some((first, _)), false) = (pieces.first(), places.is_empty()) else {
            return;
        };
        said.add(&self.conversation, *first, places.len());
        for ((seq, entry), left) in pieces.iter().zip(without(&texts, &places)) {
            if entry["delta"] != left.as_str() {
                let mut entry = entry.clone();
                entry["delta"] = json!(left);
                said.changes.push((*seq, entry.to_string()));
            }
        }
    }
}

/// Where `query` is in `text`, but for what stands there for words forgotten before.
fn words_in(text: &str, query: &str) -> Vec<Range<usize>> {
    let mut places = proto::fold::places(text, query);
    if !places.is_empty() {
        let before: Vec<usize> = text.match_indices(FORGOTTEN).map(|(at, _)| at).collect();
        let stands = |p: &Range<usize>, at: usize| at <= p.start && p.end <= at + FORGOTTEN.len();
        places.retain(|p| !before.iter().any(|at| stands(p, *at)));
    }
    places
}

/// `pieces` without the `places` of the text they make together: what stands for one is in the
/// piece it begins in.
fn without(pieces: &[&str], places: &[Range<usize>]) -> Vec<String> {
    let mut end = 0;
    let left = pieces.iter().map(|piece| {
        let start = end;
        end += piece.len();
        let (mut left, mut kept) = (String::new(), start);
        for place in places.iter().filter(|p| p.start < end && p.end > start) {
            if place.start >= start {
                left.push_str(&piece[kept - start..place.start - start]);
                left.push_str(FORGOTTEN);
            }
            kept = place.end.min(end);
        }
        left.push_str(&piece[kept - start..]);
        left
    });
    left.collect()
}

/// Where a transcript entry of type `kind` has words that the person reads; `*` is each of a
/// list. The rest of an entry is names, numbers and states that Bate goes by.
fn readable(kind: &str, entry: &Value) -> &'static [&'static [&'static str]] {
    match kind {
        "prompt" | "steered" | "notice" => &[&["text"]],
        "text" | "thinking" => &[&["delta"]],
        "tool_start" => &[&["args"]],
        "tool_end" => &[&["output"]],
        "agent_start" => &[&["task"]],
        "agent_end" | "retry" | "fallback" | "turn_end" => &[&["error"]],
        // The answers to a question whether something may run are Bate's own.
        "question" if entry["kind"].is_null() && entry["secret"].is_null() => {
            &[&["title"], &["options"]]
        }
        "question" => &[
            &["title"],
            &["target"],
            &["detail"],
            &["risk", "action"],
            &["risk", "target"],
            &["risk", "impact"],
        ],
        "checked" => &[&["note"]],
        "brief_card" => &[
            &["title"],
            &["summary"],
            &["actions", "*", "label"],
            &["actions", "*", "preview"],
            &["actions", "*", "arguments"],
        ],
        "routine_card" => &[
            &["proposal", "name"],
            &["proposal", "prompt"],
            &["proposal", "precheck"],
            &["proposal", "rationale"],
        ],
        "rewind_lesson" => &[&["lesson"]],
        "silent" => &[&["reason"]],
        "structured_output" => &[&["value"]],
        "sources" => &[&["sources", "*", "title"], &["sources", "*", "url"]],
        _ => &[],
    }
}

/// Takes `query` out of every text of `entry` that the person reads; how many times it was there.
fn take_out(kind: &str, entry: &mut Value, query: &str) -> usize {
    let mut found = 0;
    for path in readable(kind, entry) {
        each_text(entry, path, &mut |text| {
            let left = {
                let now = match &*text {
                    Value::String(now) => Cow::Borrowed(now.as_str()),
                    number => Cow::Owned(number.to_string()),
                };
                let places = words_in(&now, query);
                if places.is_empty() {
                    return;
                }
                found += places.len();
                without(&[&now], &places).concat()
            };
            *text = json!(left);
        });
    }
    found
}

/// Every text and number at `path` in `value`, and in what it holds.
fn each_text(value: &mut Value, path: &[&str], each: &mut dyn FnMut(&mut Value)) {
    match path {
        ["*", rest @ ..] => {
            for one in value.as_array_mut().into_iter().flatten() {
                each_text(one, rest, each);
            }
        }
        [key, rest @ ..] => {
            if let Some(one) = value.get_mut(*key) {
                each_text(one, rest, each);
            }
        }
        [] => match value {
            Value::String(_) | Value::Number(_) => each(value),
            Value::Array(all) => all.iter_mut().for_each(|one| each_text(one, &[], each)),
            Value::Object(all) => all.values_mut().for_each(|one| each_text(one, &[], each)),
            Value::Null | Value::Bool(_) => {}
        },
    }
}

fn brief_rows(conn: &Connection, filter: &str) -> Result<Vec<(String, String, String, String)>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT id, bot, conversation, card FROM brief_cards WHERE {filter}"
    ))?;
    stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect()
}

/// Writes a card into its owner's row, and its actions as they are now into the transcript entry
/// that proposed them, so that a conversation read again shows what became of each. A row of
/// another bot or conversation is left alone.
fn write_brief(conn: &Connection, card: &BriefCard) -> Result<()> {
    let written = conn.execute(
        "INSERT INTO brief_cards(id, bot, conversation, card, at) VALUES (?1, ?2, ?3, ?4, ?5) \
         ON CONFLICT(id) DO UPDATE SET \
         card = json_set(?4, '$.changedAtMs', CAST(unixepoch('subsec') * 1000 AS INTEGER)) \
         WHERE bot = ?2 AND conversation = ?3",
        params![card.id, card.bot, card.conversation, json(card), card.at_ms],
    )?;
    if written == 0 {
        return Ok(());
    }
    update_brief_entries(conn, card, |entry| entry["actions"] = json!(card.actions))
}

fn update_brief_entries(
    conn: &Connection,
    card: &BriefCard,
    change: impl Fn(&mut Value),
) -> Result<()> {
    let kind = "brief_card";
    update_card_entries(conn, &card.bot, &card.conversation, kind, &card.id, change)
}

/// A card's row is what became of it, and every transcript entry that shows the card says the
/// same: the one that proposed it and every copy, in a fork or any other conversation of the bot.
/// `conversation`: the row's own, though it is another's.
fn update_card_entries(
    conn: &Connection,
    bot: &str,
    conversation: &str,
    kind: &str,
    id: &str,
    change: impl Fn(&mut Value),
) -> Result<()> {
    let mut stmt = conn.prepare_cached(
        "SELECT seq, entry FROM transcript WHERE conversation IN \
         (SELECT id FROM conversations WHERE bot = ?1 UNION SELECT ?2) \
         AND json_extract(entry, '$.type') = ?3 AND json_extract(entry, '$.id') = ?4",
    )?;
    let entries: Vec<(i64, Value)> = stmt
        .query_map([bot, conversation, kind, id], |r| {
            Ok((r.get(0)?, parse(r.get(1)?)?))
        })?
        .collect::<Result<_>>()?;
    for (seq, mut entry) in entries {
        change(&mut entry);
        conn.execute(
            "UPDATE transcript SET entry = ?1 WHERE seq = ?2",
            params![entry.to_string(), seq],
        )?;
    }
    Ok(())
}

/// A deleted conversation: what it leaves on disk, for the caller to remove.
#[derive(Debug, PartialEq, Eq)]
pub struct Gone {
    pub bot: String,
    pub conversation: String,
    /// The engine's sessions of it, by id.
    pub sessions: Vec<String>,
    /// The files of its step pictures, in the bot's `filmstrip` folder.
    pub frames: Vec<String>,
    /// Something of it that did not reach a chat was listed on Today.
    pub undelivered: bool,
}

/// Deletes `conversation` of `bot` with every row that holds its words: see
/// `Store::delete_conversation`.
fn forget(tx: &Connection, bot: &str, conversation: &str, notes: &[String]) -> Result<Gone> {
    let listed = |sql: &str| -> Result<Vec<String>> {
        (tx.prepare(sql)?)
            .query_map([conversation], |r| r.get(0))?
            .collect()
    };
    let sessions = listed(
        "SELECT session FROM conversations WHERE id = ?1 AND session IS NOT NULL \
         UNION SELECT session FROM earlier_sessions WHERE conversation = ?1",
    )?;
    let frames = listed("DELETE FROM step_frames WHERE conversation = ?1 RETURNING filename")?;
    tx.execute(
        "DELETE FROM note_proposals WHERE conversation = ?1",
        [conversation],
    )?;
    tx.execute(
        "DELETE FROM held_notices WHERE conversation = ?1",
        [conversation],
    )?;
    // What waits to go to a chat, or could not.
    let undelivered = delete_listed(
        tx,
        "DELETE FROM delivery_outbox WHERE conversation = ?1 \
         RETURNING dead_lettered, attempts",
        params![conversation],
    )?;
    // The row stays: a request's messages and their cost are counted by it.
    tx.execute(
        "UPDATE mail SET text = '', answer = NULL, error = NULL, why = NULL, check_cmd = NULL, \
         check_note = '', check_out = '', \
         untold = CASE WHEN from_conversation = ?1 THEN 0 ELSE untold END \
         WHERE from_conversation = ?1 OR to_conversation = ?1",
        [conversation],
    )?;
    let copies: Vec<(String, String)> = (tx.prepare(
        "SELECT id, path FROM file_copies WHERE conversation = ?1 AND state != 'undoing'",
    )?)
    .query_map([conversation], |r| Ok((r.get(0)?, r.get(1)?)))?
    .collect::<Result<_>>()?;
    for (id, path) in copies {
        if notes.iter().any(|folder| path.starts_with(folder.as_str())) {
            continue;
        }
        // That a bot wrote inside an app is kept in mind (`written_in_apps`), without what was
        // there; `copies` of 0 is never the number found, so it is not undone.
        let sql = match path.contains(".app/") {
            true => {
                "UPDATE file_copies SET earlier = NULL, copies = 0, turn_id = NULL, told = 1 \
                 WHERE id = ?1"
            }
            false => "DELETE FROM file_copies WHERE id = ?1",
        };
        tx.execute(sql, [&id])?;
    }
    // Its cards hold its words, so they go with it, unless another conversation still shows one.
    let mut cards = Vec::new();
    for (table, kind) in [
        ("routine_cards", "routine_card"),
        ("brief_cards", "brief_card"),
    ] {
        let of = cards_in(tx, table, kind, conversation)?;
        cards.extend(of.into_iter().map(|card| (table, kind, card)));
    }
    tx.execute("DELETE FROM conversations WHERE id = ?1", [conversation])?;
    // One reading of the bot's transcripts for all its cards: each takes long in a large database.
    let shown: HashSet<(String, String)> = match cards.is_empty() {
        true => HashSet::new(),
        false => (tx.prepare(
            "SELECT json_extract(entry, '$.type'), json_extract(entry, '$.id') FROM transcript \
             WHERE conversation IN (SELECT id FROM conversations WHERE bot = ?1) \
             AND json_extract(entry, '$.type') IN ('routine_card', 'brief_card') \
             AND json_extract(entry, '$.id') IS NOT NULL",
        )?)
        .query_map([bot], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_>>()?,
    };
    for (table, kind, card) in cards {
        if !shown.contains(&(kind.to_owned(), card.clone())) {
            tx.execute(
                &format!("DELETE FROM {table} WHERE id = ?1 AND bot = ?2"),
                params![card, bot],
            )?;
        }
    }
    let gone = Gone {
        bot: bot.to_owned(),
        conversation: conversation.to_owned(),
        sessions,
        frames,
        undelivered,
    };
    // Until `deleted`, so that what a stop of the service cuts off is done at the next start.
    tx.execute(
        "INSERT OR REPLACE INTO deleting(conversation, bot, sessions, frames) VALUES (?1, ?2, ?3, ?4)",
        params![
            conversation,
            bot,
            json!(gone.sessions).to_string(),
            json!(gone.frames).to_string()
        ],
    )?;
    Ok(gone)
}

/// The cards that `conversation` made or shows, of the kind `kind` kept in `table`.
fn cards_in(conn: &Connection, table: &str, kind: &str, conversation: &str) -> Result<Vec<String>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT id FROM {table} WHERE conversation = ?1 UNION \
         SELECT json_extract(entry, '$.id') FROM transcript \
         WHERE conversation = ?1 AND json_extract(entry, '$.type') = ?2"
    ))?;
    stmt.query_map([conversation, kind], |r| r.get(0))?
        .collect()
}

/// Cards from before actions had outcomes. A card that names another owner than its row (card
/// ids once began again at 1 with each engine, and a second bot's card took the first one's row)
/// cannot be run. An action that reaches outside the bot (a plugin's, or a message, the browser,
/// an app) may have been done whatever its stored status says, so it is never done again. What
/// is left is shown as the call it is, not as the model described it.
fn migrate_briefs(conn: &Connection) -> Result<()> {
    for (id, bot, conversation, text) in brief_rows(conn, "1")? {
        // A card that cannot be read cannot be run either.
        let Ok(mut card) = serde_json::from_str::<BriefCard>(&text) else {
            continue;
        };
        let owner: Option<String> = conn
            .query_row(
                "SELECT bot FROM conversations WHERE id = ?1",
                [&conversation],
                |r| r.get(0),
            )
            .optional()?;
        let conflicting = card.id != id
            || card.bot != bot
            || card.conversation != conversation
            || owner.is_some_and(|owner| owner != bot);
        (card.id, card.bot, card.conversation) = (id, bot, conversation);
        for action in &mut card.actions {
            if conflicting {
                action.status = ActionStatus::Quarantined;
                continue;
            }
            let outward = action.tool.contains("__")
                || matches!(
                    action.tool.as_str(),
                    "message_bot" | "browser" | "apple" | "desktop"
                );
            if outward && action.status == ActionStatus::Pending {
                action.status = ActionStatus::Uncertain;
            }
            // What may still be approved is described as the service describes it at approval.
            let note = action.arguments.get("name").and_then(Value::as_str);
            let (label, risk) = match note {
                Some(name) if action.tool == "memory_write" => {
                    (proto::brief::note_write_label(name.trim()), Risk::Low)
                }
                _ => (action.tool.clone(), Risk::High),
            };
            action.label = label.chars().take(proto::brief::MAX_LABEL).collect();
            action.preview = proto::brief::shown_call(&action.tool, &action.arguments);
            action.risk = risk;
        }
        conn.execute(
            "UPDATE brief_cards SET card = ?1 WHERE id = ?2",
            params![json(&card), card.id],
        )?;
        // The entry under a conflicting card's id is the first card: it is closed, not replaced.
        update_brief_entries(conn, &card, |entry| {
            if !conflicting {
                entry["actions"] = json!(card.actions);
            } else if let Some(actions) = entry["actions"].as_array_mut() {
                for action in actions {
                    action["status"] = json!(ActionStatus::Quarantined);
                }
            }
        })?;
    }
    Ok(())
}

/// The old listed choice for Claude, the one word `claude-code-acp`, is not run any more: a bot
/// saved with it goes on with `claude-agent-acp`, and its conversation says so. A command of the
/// person's own stays as it is; the service does not start one that starts an old adapter.
fn moved_off_the_old_claude_adapter(store: &Store, at: u64) -> Result<()> {
    let old = json(&[proto::claude::PREDECESSOR]);
    let new = json(&[proto::claude::ADAPTER]);
    let bots = (store.0)
        .prepare("SELECT bot FROM agents WHERE command = ?1")?
        .query_map([&old], |r| r.get::<_, String>(0))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    for bot in bots {
        store.0.execute(
            "UPDATE agents SET command = ?2 WHERE bot = ?1",
            [&bot, &new],
        )?;
        if let Some(conversation) = store.current_conversation_apart(&bot)? {
            let said = "Bate changed this bot's engine from claude-code-acp to claude-agent-acp: \
                        the old one shows your secrets to other programs on this Mac. You can \
                        change it in the bot's Settings, under Engine.";
            let notice = serde_json::json!({"type": "notice", "text": said});
            store.append(&conversation, at, &notice)?;
        }
    }
    Ok(())
}

/// `message_bot` named the other bot `to` before it was `bot`: a card that still waits is run
/// with the name the service reads now.
fn renamed_brief_arguments(conn: &Connection) -> Result<()> {
    for (.., text) in brief_rows(conn, "instr(card, '\"message_bot\"') > 0")? {
        let Ok(mut card) = serde_json::from_str::<BriefCard>(&text) else {
            continue;
        };
        let mut changed = false;
        for action in &mut card.actions {
            if action.tool == "message_bot"
                && action.status == ActionStatus::Pending
                && !action.arguments.contains_key("bot")
                && let Some(to) = action.arguments.remove("to")
            {
                action.arguments.insert("bot".into(), to);
                // What the service added under the call stays as it was shown.
                let added =
                    (action.preview.rfind("\nRecipient: ")).map_or("", |at| &action.preview[at..]);
                action.preview = proto::brief::shown_call(&action.tool, &action.arguments) + added;
                changed = true;
            }
        }
        if changed {
            write_brief(conn, &card)?;
        }
    }
    Ok(())
}

/// The service stopped while these were out: nothing says whether they took effect.
fn interrupted_briefs(conn: &Connection) -> Result<()> {
    for (.., text) in brief_rows(conn, "instr(card, '\"executing\"') > 0")? {
        let Ok(mut card) = serde_json::from_str::<BriefCard>(&text) else {
            continue;
        };
        for action in &mut card.actions {
            if action.status == ActionStatus::Executing {
                action.status = ActionStatus::Uncertain;
            }
        }
        write_brief(conn, &card)?;
    }
    Ok(())
}

/// What a turn that the service cut off ends with: a window that does not know `interrupted`
/// shows it as an error with these words.
const CUT_OFF: &str = "Bate stopped before the bot was done.";

/// What `bot`'s engine, or every one, had not answered when it stopped is uncertain. A Continue is
/// forgotten: its nonce is always the same, and the person could not press it again. Not while it
/// is in the queue, which would send it again by itself: `dequeue` forgets that one.
fn stopped_while_sending(conn: &Connection, bot: Option<&str>) -> Result<()> {
    conn.execute(
        "DELETE FROM ledger WHERE (?1 IS NULL OR bot = ?1) AND state = 'sending' \
         AND nonce GLOB 'continue-*' AND NOT EXISTS (SELECT 1 FROM queue q \
         JOIN conversations c ON c.id = q.conversation \
         WHERE c.bot = ledger.bot AND q.nonce = ledger.nonce)",
        [bot],
    )?;
    conn.execute(
        "UPDATE ledger SET state = 'uncertain' WHERE (?1 IS NULL OR bot = ?1) AND state = 'sending'",
        [bot],
    )?;
    Ok(())
}

/// The turn a conversation was in when the service stopped has no one left to end it: it is
/// closed here, at the time of the last thing it did. Only the newest turn: what follows an
/// older one in the chat says that it is over. A prompt that came in with an import started no turn.
fn interrupted_turns(store: &Store) -> Result<()> {
    let newest = |kinds: &str| {
        format!(
            "(SELECT seq FROM transcript WHERE conversation = c.id \
             AND json_extract(entry, '$.type') IN ({kinds}) ORDER BY seq DESC LIMIT 1)"
        )
    };
    let open: Vec<(String, u64, Option<String>)> = (store.0)
        .prepare(&format!(
            "SELECT c.id, \
             (SELECT at FROM transcript WHERE conversation = c.id ORDER BY seq DESC LIMIT 1), \
             (SELECT json_extract(entry, '$.mode') FROM transcript WHERE seq = {}) \
             FROM conversations c JOIN transcript t ON t.seq = {} \
             WHERE json_extract(t.entry, '$.type') != 'turn_end' \
             AND NOT (json_extract(t.entry, '$.type') = 'prompt' \
             AND ifnull(json_extract(t.entry, '$.nonce'), '') GLOB '{}*')",
            newest("'prompt'"),
            newest("'prompt', 'turn_start', 'turn_end'"),
            imported::NONCE,
        ))?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<_>>()?;
    for (conversation, at, mode) in open {
        let end = serde_json::json!({
            "type": "turn_end", "reason": "error", "error": CUT_OFF,
            "interrupted": {"mode": mode.as_deref().unwrap_or("act")},
        });
        store.append(&conversation, at, &end)?;
    }
    Ok(())
}

/// A run in flight when the service stopped has no one left to end it: it failed.
fn lost_runs(conn: &Connection) -> Result<()> {
    let now = crate::sys::now_ms();
    conn.execute(
        "INSERT OR IGNORE INTO held_notices(bot, kind, conversation, about, at) \
         SELECT bot, 'lost', '', routine, ?1 FROM routine_runs \
         WHERE json_extract(run, '$.outcome') = 'sent' \
         AND json_extract(run, '$.runId') IS NOT NULL",
        [now],
    )?;
    for (table, column, run) in [
        ("routine_runs", "run", "$"),
        ("routines", "routine", "$.lastRun"),
    ] {
        conn.execute(
            &format!(
                "UPDATE {table} SET {column} = json_set({column}, '{run}.outcome', 'failed', \
                 '{run}.reason', ?1, '{run}.error', ?2, '{run}.endedAtMs', ?3) \
                 WHERE json_extract({column}, '{run}.outcome') = 'sent' \
                 AND json_extract({column}, '{run}.runId') IS NOT NULL"
            ),
            params![
                ENDED_RESTART,
                "The service stopped before the run ended.",
                now
            ],
        )?;
    }
    Ok(())
}

/// One settled permission question, to be logged.
struct Approval<'a> {
    bot: &'a str,
    conversation: Option<&'a str>,
    at_ms: u64,
    kind: Kind,
    target: &'a str,
    decision: Decision,
    scope: ApprovalScope,
    answered_by: AnsweredBy,
}

/// Adds a row to the bot's approval log and drops what is over the limit; the caller's
/// transaction makes the chain and the row one.
fn append_approval(conn: &Connection, row: Approval) -> Result<()> {
    let Approval {
        bot,
        conversation,
        at_ms,
        kind,
        target,
        decision,
        scope,
        answered_by,
    } = row;
    let kind = serde_json::to_value(kind)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default();
    let target = proto::safety::redact_tool_secrets(target).0;
    let prev: String = conn
        .query_row(
            "SELECT hash FROM approval_log WHERE bot = ?1 ORDER BY id DESC LIMIT 1",
            [bot],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or_default();
    let (decision, scope, by) = (decision.as_str(), scope.as_str(), answered_by.as_str());
    let hash = approval_hash(
        &prev,
        conversation,
        at_ms,
        &kind,
        &target,
        decision,
        scope,
        by,
    );
    conn.execute(
        "INSERT INTO approval_log(bot, conversation, at, kind, target, decision, scope, answered_by, hash) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![bot, conversation, at_ms, kind, target, decision, scope, by, hash],
    )?;
    conn.execute(
        "DELETE FROM approval_log WHERE bot = ?1 AND id <= \
         (SELECT id FROM approval_log WHERE bot = ?1 ORDER BY id DESC LIMIT 1 OFFSET ?2)",
        params![bot, APPROVAL_LOG_KEEP],
    )?;
    Ok(())
}

/// Creates the tables, and first moves an `app.db` of an older version, once, in one
/// transaction. SQLite cannot add a foreign key to a table, so each table that gets one is
/// rebuilt, with foreign keys off as its documentation describes. A row that points at a bot
/// that does not exist is dropped, and logged. Each bot's transcript, waiting prompts, open
/// questions and engine session become those of its first conversation, which has the bot's id.
fn migrate(conn: &Connection) -> Result<()> {
    conn.pragma_update(None, "foreign_keys", false)?;
    let tx = conn.unchecked_transaction()?;
    let rebuild = old_version(&tx)?.filter(|&v| v < 2);
    // The tables to rebuild: an older database may lack some that a still older one never made.
    let mut moved = Vec::new();
    let all = BOT_TABLES.iter().copied().chain(CONVERSATION_TABLES);
    for table in all.chain(["mail", "projects", "bots"]) {
        if rebuild.is_some() && has_table(&tx, table)? {
            tx.execute(&format!("ALTER TABLE {table} RENAME TO {table}_old"), [])?;
            moved.push(table);
        }
    }
    if rebuild.is_some() {
        // The indexes stayed with their tables; the new ones take their names.
        let mut stmt = tx.prepare(
            "SELECT name FROM sqlite_master WHERE type = 'index' AND sql IS NOT NULL AND tbl_name LIKE '%\\_old' ESCAPE '\\'",
        )?;
        let indexes: Vec<String> = stmt.query_map([], |r| r.get(0))?.collect::<Result<_>>()?;
        for index in indexes {
            tx.execute(&format!("DROP INDEX {index}"), [])?;
        }
    }
    // Before notes had a vector per piece, a note had one, keyed without `chunk`.
    let unchunked =
        has_table(&tx, "memory_vectors")? && !has_column(&tx, "memory_vectors", "chunk")?;
    if unchunked {
        tx.execute_batch(
            "ALTER TABLE memory_vectors RENAME TO memory_vectors_unchunked; \
             DROP INDEX memory_vectors_bot; DROP INDEX memory_vectors_project;",
        )?;
    }
    let first_seen = !has_table(&tx, "seen")?;
    let first_search = !has_table(&tx, "search_items")?;
    // Indexes from before version 5 hold the text with its marks: they are made again, in this
    // transaction. An empty database has none to drop and nothing to fill them with.
    let version: i64 = tx.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    let refold = version < 5;
    if refold {
        tx.execute_batch(
            "DROP TRIGGER IF EXISTS search_items_ai; DROP TRIGGER IF EXISTS search_items_ad; \
             DROP TRIGGER IF EXISTS search_items_au; DROP TRIGGER IF EXISTS memory_index_ai; \
             DROP TRIGGER IF EXISTS memory_index_ad; DROP TRIGGER IF EXISTS memory_index_au; \
             DROP TABLE IF EXISTS search_fts; DROP TABLE IF EXISTS memory_fts;",
        )?;
    }
    tx.execute_batch(SCHEMA)?;
    index_triggers(&tx)?;
    if refold {
        tx.execute_batch(
            "INSERT INTO search_fts(rowid, text) SELECT seq, fold(text) FROM search_items; \
             INSERT INTO memory_fts(rowid, name, text) SELECT id, fold(name), fold(text) FROM memory_index;",
        )?;
    }
    if unchunked {
        // A short note is one piece, so its old vector is its piece 0. A longer note is left
        // out, and the backfill below embeds its pieces.
        tx.execute_batch(
            "INSERT INTO memory_vectors(owner_key, bot, project, name, chunk, content_hash, dims, embedding) \
             SELECT v.owner_key, v.bot, v.project, v.name, 0, v.content_hash, v.dims, v.embedding \
             FROM memory_vectors_unchunked v \
             JOIN memory_index m ON m.owner_key = v.owner_key AND m.name = v.name \
             WHERE length(m.text) <= 1200; \
             DROP TABLE memory_vectors_unchunked;",
        )?;
    }
    // A database of version 2 made before a message kept the one its sender was working on.
    if !has_column(&tx, "mail", "parent")? {
        tx.execute("ALTER TABLE mail ADD COLUMN parent INTEGER", [])?;
    }
    // And one before a message could carry an acceptance command.
    if !has_column(&tx, "mail", "check_cmd")? {
        for column in [
            "check_cmd TEXT",
            "check_state TEXT",
            "check_note TEXT NOT NULL DEFAULT ''",
            "check_out TEXT NOT NULL DEFAULT ''",
        ] {
            tx.execute(&format!("ALTER TABLE mail ADD COLUMN {column}"), [])?;
        }
    }
    // And one before the person was shown a handover where it was asked for, and what it cost.
    if !has_column(&tx, "mail", "call")? {
        for column in [
            "call TEXT",
            "from_conversation TEXT",
            "to_conversation TEXT",
            "tokens INTEGER NOT NULL DEFAULT 0",
            "unreported INTEGER NOT NULL DEFAULT 0",
            "cap INTEGER",
            "round INTEGER NOT NULL DEFAULT 0",
        ] {
            tx.execute(&format!("ALTER TABLE mail ADD COLUMN {column}"), [])?;
        }
    }
    // And one before a cancel was kept apart from a failure, and a request's handovers were
    // counted.
    if !has_column(&tx, "mail", "cancelled")? {
        for column in [
            "cancelled INTEGER NOT NULL DEFAULT 0",
            "untold INTEGER NOT NULL DEFAULT 0",
            "request INTEGER NOT NULL DEFAULT 0",
            "in_room INTEGER NOT NULL DEFAULT 0",
        ] {
            tx.execute(&format!("ALTER TABLE mail ADD COLUMN {column}"), [])?;
        }
    }
    if !has_column(&tx, "mail", "why")? {
        tx.execute("ALTER TABLE mail ADD COLUMN why TEXT", [])?;
    }
    // And one before a message kept the routine run it was sent in.
    if !has_column(&tx, "mail", "for_run")? {
        tx.execute("ALTER TABLE mail ADD COLUMN for_run TEXT", [])?;
    }
    // And one before a bot could say what it does to the others.
    if !has_column(&tx, "profiles", "about")? {
        tx.execute(
            "ALTER TABLE profiles ADD COLUMN about TEXT NOT NULL DEFAULT ''",
            [],
        )?;
    }
    // After the columns they are over are there: what is under a handover, how many a request
    // led to, and which are not over.
    tx.execute_batch(
        "CREATE INDEX IF NOT EXISTS mail_parent ON mail(parent);
         CREATE INDEX IF NOT EXISTS mail_request ON mail(request);
         CREATE INDEX IF NOT EXISTS mail_state ON mail(state);",
    )?;
    // What a request cost, in millionths of a dollar: none is not known, 0 is no charge.
    if !has_column(&tx, "token_events", "cost")? {
        tx.execute("ALTER TABLE token_events ADD COLUMN cost INTEGER", [])?;
    }
    if !has_column(&tx, "token_limits", "handover")? {
        tx.execute("ALTER TABLE token_limits ADD COLUMN handover INTEGER", [])?;
    }
    // A bot paused before Pause all was told apart is taken as paused one by one.
    if !has_column(&tx, "paused", "by_all")? {
        tx.execute(
            "ALTER TABLE paused ADD COLUMN by_all INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
    }
    if !has_column(&tx, "token_limits", "daily_spend_cents")? {
        tx.execute(
            "ALTER TABLE token_limits ADD COLUMN daily_spend_cents INTEGER DEFAULT 200",
            [],
        )?;
    }
    if !has_column(&tx, "secrets", "profile")? {
        tx.execute(
            "ALTER TABLE secrets ADD COLUMN profile TEXT NOT NULL DEFAULT ''",
            [],
        )?;
    }
    // Version 3: prompt ledger records a SHA-256 `text_hash` for nonce conflict detection.
    if !has_column(&tx, "ledger", "text_hash")? {
        tx.execute("ALTER TABLE ledger ADD COLUMN text_hash TEXT", [])?;
    }
    // And one before grants carried an explicit scope (`exact`, `folder`, `prefix`).
    for table in ["grants", "conversation_grants"] {
        if !has_column(&tx, table, "scope")? {
            tx.execute(
                &format!("ALTER TABLE {table} ADD COLUMN scope TEXT NOT NULL DEFAULT 'exact'"),
                [],
            )?;
        }
    }
    // Channels gained opt-in group-chat mention gating (`allow_groups`, default false).
    if !has_column(&tx, "channels", "allow_groups")? {
        tx.execute(
            "ALTER TABLE channels ADD COLUMN allow_groups INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
    }
    // Notification preferences gained temporary snooze expiry (`snooze_until_ms`, 0 = off).
    if !has_column(&tx, "notification_prefs", "snooze_until_ms")? {
        tx.execute(
            "ALTER TABLE notification_prefs ADD COLUMN snooze_until_ms INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
    }
    // And whether the end of a turn the person asked for is told.
    if !has_column(&tx, "notification_prefs", "done")? {
        tx.execute(
            "ALTER TABLE notification_prefs ADD COLUMN done TEXT NOT NULL DEFAULT 'long'",
            [],
        )?;
    }
    // Paired chats record the paired owner's sender ID so group messages can verify sender identity.
    if !has_column(&tx, "chats", "sender")? {
        tx.execute(
            "ALTER TABLE chats ADD COLUMN sender TEXT NOT NULL DEFAULT ''",
            [],
        )?;
    }
    // A later turn that goes on after a plan's limit has the mode of the turn it goes on with.
    if !has_column(&tx, "later", "resume")? {
        tx.execute("ALTER TABLE later ADD COLUMN resume TEXT", [])?;
    }
    // One set in a chat answers there; a row from before answers in the window.
    for column in ["chat_kind", "chat", "reply_to"] {
        if !has_column(&tx, "later", column)? {
            tx.execute(&format!("ALTER TABLE later ADD COLUMN {column} TEXT"), [])?;
        }
    }
    for column in ["reply_to", "file", "conversation"] {
        if !has_column(&tx, "delivery_outbox", column)? {
            tx.execute(
                &format!("ALTER TABLE delivery_outbox ADD COLUMN {column} TEXT"),
                [],
            )?;
        }
    }
    for column in [
        "pieces_sent INTEGER NOT NULL DEFAULT 0",
        "note_of INTEGER",
        "unsure INTEGER NOT NULL DEFAULT 0",
    ] {
        let name = column.split(' ').next().unwrap_or_default();
        if !has_column(&tx, "delivery_outbox", name)? {
            tx.execute(
                &format!("ALTER TABLE delivery_outbox ADD COLUMN {column}"),
                [],
            )?;
        }
    }
    // Copies of one call that changed several files point at its first (`change`), and the
    // first says how many there are (`copies`; 1 for each copy kept before).
    if !has_column(&tx, "file_copies", "change")? {
        tx.execute("ALTER TABLE file_copies ADD COLUMN change TEXT", [])?;
    }
    if !has_column(&tx, "file_copies", "copies")? {
        tx.execute(
            "ALTER TABLE file_copies ADD COLUMN copies INTEGER NOT NULL DEFAULT 1",
            [],
        )?;
    }
    tx.execute(
        "CREATE INDEX IF NOT EXISTS file_copies_change ON file_copies(change)",
        [],
    )?;
    // Queued prompts remember their turn mode (`act` or `plan`).
    if !has_column(&tx, "queue", "mode")? {
        tx.execute(
            "ALTER TABLE queue ADD COLUMN mode TEXT NOT NULL DEFAULT 'act'",
            [],
        )?;
    }
    if !has_column(&tx, "queue", "own")? {
        tx.execute(
            "ALTER TABLE queue ADD COLUMN own INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
    }
    // Off-the-record conversations carry `ephemeral` and a sliding `expires_at` deadline.
    if !has_column(&tx, "conversations", "ephemeral")? {
        tx.execute(
            "ALTER TABLE conversations ADD COLUMN ephemeral INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
    }
    if !has_column(&tx, "conversations", "expires_at")? {
        tx.execute(
            "ALTER TABLE conversations ADD COLUMN expires_at INTEGER",
            [],
        )?;
    }
    tx.execute(
        "CREATE INDEX IF NOT EXISTS conversations_expires ON conversations(expires_at) WHERE expires_at IS NOT NULL",
        [],
    )?;
    if !has_column(&tx, "fast_models", "auto_route")? {
        tx.execute(
            "ALTER TABLE fast_models ADD COLUMN auto_route INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
    }
    if !has_column(&tx, "routines", "webhook_hmac_header")? {
        tx.execute(
            "ALTER TABLE routines ADD COLUMN webhook_hmac_header TEXT",
            [],
        )?;
    }
    if !has_column(&tx, "routines", "webhook_rate_limit")? {
        tx.execute(
            "ALTER TABLE routines ADD COLUMN webhook_rate_limit INTEGER",
            [],
        )?;
    }
    if !has_column(&tx, "file_copies", "turn_id")? {
        tx.execute("ALTER TABLE file_copies ADD COLUMN turn_id TEXT", [])?;
    }
    // Copies kept before were of changes already made.
    if !has_column(&tx, "file_copies", "state")? {
        tx.execute(
            "ALTER TABLE file_copies ADD COLUMN state TEXT NOT NULL DEFAULT 'done'",
            [],
        )?;
    }
    tx.execute(
        "CREATE INDEX IF NOT EXISTS file_copies_turn ON file_copies(bot, turn_id, n)",
        [],
    )?;
    // And one before a bot chose a named browser profile.
    if !has_column(&tx, "bots", "browser_profile")? {
        tx.execute(
            "ALTER TABLE bots ADD COLUMN browser_profile TEXT NOT NULL DEFAULT 'default'",
            [],
        )?;
    }
    // And one before an installed agent's choices were kept with it.
    if !has_column(&tx, "agents", "choices")? {
        tx.execute("ALTER TABLE agents ADD COLUMN choices TEXT", [])?;
    }
    // And one before a model server had a model chosen with it.
    if !has_column(&tx, "providers", "model")? {
        tx.execute("ALTER TABLE providers ADD COLUMN model TEXT", [])?;
    }
    // And one before Bate searched by itself: an earlier "on" was for the provider's search.
    if !has_column(&tx, "web_search", "own")? {
        tx.execute(
            "ALTER TABLE web_search ADD COLUMN own INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
    }
    // And one before a model server could make pictures.
    for table in ["providers", "provider_profiles"] {
        if !has_column(&tx, table, "picture_model")? {
            tx.execute(
                &format!("ALTER TABLE {table} ADD COLUMN picture_model TEXT"),
                [],
            )?;
        }
    }
    if let Some(version) = rebuild {
        copy_old(&tx, "bots", "1")?;
        let known = "IN (SELECT id FROM bots)";
        for &table in BOT_TABLES {
            copy_old(&tx, table, &format!("bot {known}"))?;
        }
        copy_old(&tx, "mail", &format!("from_bot {known} AND to_bot {known}"))?;
        if version == 0 {
            copy_old_projects(&tx)?;
        } else {
            copy_old(&tx, "projects", "1")?;
        }
        // One conversation for each bot, which has the engine's session the bot had.
        let session = if has_column(&tx, "bots_old", "session")? {
            "o.session"
        } else {
            "NULL"
        };
        tx.execute(
            &format!(
                "INSERT INTO conversations(id, bot, created_at, touched_at, session) \
                 SELECT b.id, b.id, b.created_at, b.created_at, {session} FROM bots b JOIN bots_old o ON o.id = b.id"
            ),
            [],
        )?;
        for table in CONVERSATION_TABLES {
            copy_old_conversation_rows(&tx, table)?;
        }
        tx.execute(
            "UPDATE conversations SET touched_at = COALESCE((SELECT max(at) FROM transcript WHERE conversation = conversations.id), created_at)",
            [],
        )?;
        let mut stmt = tx.prepare("SELECT id FROM conversations")?;
        let ids: Vec<String> = stmt.query_map([], |r| r.get(0))?.collect::<Result<_>>()?;
        for id in ids {
            give_title(&tx, &id)?;
        }
        for table in moved {
            // A table's last number is not given again.
            tx.execute("DELETE FROM sqlite_sequence WHERE name = ?1", [table])?;
            tx.execute(
                "UPDATE sqlite_sequence SET name = ?1 WHERE name = ?1 || '_old'",
                [table],
            )?;
            tx.execute(&format!("DROP TABLE {table}_old"), [])?;
        }
        let broken: i64 =
            tx.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
                r.get(0)
            })?;
        if broken > 0 {
            return Err(refused("the moved rows break a foreign key"));
        }
    }
    if first_seen {
        // What was there before the person could look is not news.
        tx.execute(
            "INSERT INTO seen(conversation, seq) SELECT conversation, max(seq) FROM transcript GROUP BY conversation",
            [],
        )?;
    }
    if first_search {
        rebuild_search_index(&tx)?;
    }
    // Only from before version 4: a later move must not doubt actions that still wait.
    if old_version(&tx)?.is_some_and(|v| v < 4) {
        migrate_briefs(&tx)?;
    }
    backfill_memory_vectors(&tx)?;
    tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    tx.commit()
}

/// Indexes `transcript` rows for a single conversation into `search_items` (and via its trigger,
/// `search_fts`), using the same reply-coalescing rules as `append`.
fn index_conversation_search(conn: &Connection, conversation: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM search_items WHERE conversation = ?1",
        [conversation],
    )?;
    let mut read = conn.prepare_cached(
        "SELECT seq, at, entry FROM transcript WHERE conversation = ?1 ORDER BY seq",
    )?;
    let mut insert = conn.prepare_cached(
        "INSERT INTO search_items(seq, conversation, at, kind, text) VALUES (?1, ?2, ?3, ?4, ?5)",
    )?;
    let mut rows = read.query([conversation])?;
    let mut item: Option<(i64, u64, &'static str, String)> = None;
    let mut flush = |item: Option<(i64, u64, &'static str, String)>| -> Result<()> {
        if let Some((seq, at, kind, text)) = item
            && matches!(kind, "user" | "reply")
        {
            insert.execute(params![seq, conversation, at, kind, text])?;
        }
        Ok(())
    };
    while let Some(row) = rows.next()? {
        let (seq, at): (i64, u64) = (row.get(0)?, row.get(1)?);
        let entry: Value = parse(row.get(2)?)?;
        let text = |key: &str| entry[key].as_str().unwrap_or("").to_owned();
        let next = match entry["type"].as_str() {
            Some("prompt") => Some(("user", text("text"))),
            Some("text") => {
                if let Some((_, _, "reply", so_far)) = item.as_mut() {
                    so_far.push_str(entry["delta"].as_str().unwrap_or(""));
                    continue;
                }
                Some(("reply", text("delta")))
            }
            Some("thinking" | "tool_start") => Some(("other", String::new())),
            Some("turn_end") if entry["reason"] != "done" => Some(("other", String::new())),
            _ => None,
        };
        if let Some((kind, text)) = next {
            flush(item.replace((seq, at, kind, text)))?;
        }
    }
    flush(item)
}

/// Populates `search_items` (and via its trigger, `search_fts`) from existing `transcript` rows
/// of non-ephemeral conversations. Uses the same reply-coalescing rules as `append` so upgraded
/// databases search identically while keeping off-the-record conversations excluded.
fn rebuild_search_index(conn: &Connection) -> Result<()> {
    conn.execute("DELETE FROM search_items", [])?;
    let mut read = conn.prepare(
        "SELECT DISTINCT t.conversation FROM transcript t \
         JOIN conversations c ON c.id = t.conversation \
         WHERE c.ephemeral = 0 ORDER BY t.conversation",
    )?;
    let ids: Vec<String> = read.query_map([], |r| r.get(0))?.collect::<Result<_>>()?;
    for id in ids {
        index_conversation_search(conn, &id)?;
    }
    Ok(())
}

fn memory_content_hash(name: &str, text: &str) -> String {
    let mut ctx = ring::digest::Context::new(&ring::digest::SHA256);
    ctx.update(name.as_bytes());
    ctx.update(&[0]);
    ctx.update(text.as_bytes());
    crate::download::hex(ctx.finish().as_ref())
}

/// Replaces every piece of one note in `memory_vectors` with the pieces of `text`, each with its
/// vector, inside the caller's transaction.
fn write_memory_vectors(
    tx: &Connection,
    (owner_key, bot, project): (&str, Option<&str>, Option<&str>),
    name: &str,
    text: &str,
) -> Result<()> {
    tx.execute(
        "DELETE FROM memory_vectors WHERE owner_key = ?1 AND name = ?2",
        params![owner_key, name],
    )?;
    let content_hash = memory_content_hash(name, text);
    let dims = memory_vec::DIM as i64;
    let mut insert = tx.prepare_cached(
        "INSERT INTO memory_vectors(owner_key, bot, project, name, chunk, content_hash, dims, embedding) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )?;
    for (chunk, piece) in memory_vec::chunk_note(name, text).iter().enumerate() {
        let embedding = memory_vec::encode_f32_le(&memory_vec::embed_note(name, piece));
        insert.execute(params![
            owner_key,
            bot,
            project,
            name,
            chunk as i64,
            content_hash,
            dims,
            embedding
        ])?;
    }
    Ok(())
}

/// Indexes or updates one memory note in `memory_index` (and `memory_fts`) and its pieces in
/// `memory_vectors`, inside the caller's transaction.
fn upsert_memory_in(
    tx: &Connection,
    owner: Owner<'_>,
    name: &str,
    text: &str,
    modified_ms: u64,
) -> Result<()> {
    let (owner_key, bot, project) = owner_parts(owner);
    let content_hash = memory_content_hash(name, text);
    let dims = memory_vec::DIM as i64;
    tx.execute(
        "INSERT INTO memory_index(owner_key, bot, project, name, text, modified_ms) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
         ON CONFLICT(owner_key, name) DO UPDATE SET text = excluded.text, modified_ms = excluded.modified_ms",
        params![owner_key, bot, project, name, text, modified_ms],
    )?;
    let unchanged: bool = tx
        .query_row(
            "SELECT content_hash = ?3 AND dims = ?4 FROM memory_vectors \
             WHERE owner_key = ?1 AND name = ?2 AND chunk = 0",
            params![owner_key, name, content_hash, dims],
            |r| r.get::<_, bool>(0),
        )
        .optional()?
        .unwrap_or(false);
    if !unchanged {
        write_memory_vectors(tx, (&owner_key, bot, project), name, text)?;
    }
    Ok(())
}

/// Removes one memory note from `memory_index` (and `memory_fts`) and `memory_vectors`, inside
/// the caller's transaction.
fn delete_memory_in(tx: &Connection, owner: Owner<'_>, name: &str) -> Result<()> {
    let (owner_key, ..) = owner_parts(owner);
    tx.execute(
        "DELETE FROM memory_index WHERE owner_key = ?1 AND name = ?2",
        params![owner_key, name],
    )?;
    tx.execute(
        "DELETE FROM memory_vectors WHERE owner_key = ?1 AND name = ?2",
        params![owner_key, name],
    )?;
    Ok(())
}

/// Idempotently populates `memory_vectors` for any `memory_index` row missing a current-dimension
/// vector (for example, when upgrading an existing database).
fn backfill_memory_vectors(conn: &Connection) -> Result<()> {
    struct BackfillRow {
        owner_key: String,
        bot: Option<String>,
        project: Option<String>,
        name: String,
        text: String,
    }
    let dims = memory_vec::DIM as i64;
    let missing: Vec<BackfillRow> = {
        let mut stmt = conn.prepare(
            "SELECT m.owner_key, m.bot, m.project, m.name, m.text \
             FROM memory_index m \
             LEFT JOIN memory_vectors v \
               ON v.owner_key = m.owner_key AND v.name = m.name AND v.chunk = 0 AND v.dims = ?1 \
             WHERE v.owner_key IS NULL",
        )?;
        stmt.query_map([dims], |r| {
            Ok(BackfillRow {
                owner_key: r.get(0)?,
                bot: r.get(1)?,
                project: r.get(2)?,
                name: r.get(3)?,
                text: r.get(4)?,
            })
        })?
        .collect::<Result<_>>()?
    };
    if missing.is_empty() {
        return Ok(());
    }
    for row in missing {
        write_memory_vectors(
            conn,
            (&row.owner_key, row.bot.as_deref(), row.project.as_deref()),
            &row.name,
            &row.text,
        )?;
    }
    Ok(())
}

fn has_table(conn: &Connection, name: &str) -> Result<bool> {
    conn.prepare("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1")?
        .exists([name])
}

fn has_column(conn: &Connection, table: &str, column: &str) -> Result<bool> {
    conn.prepare("SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2")?
        .exists([table, column])
}

/// Copies the rows of `{table}_old`, which hold a `bot`, into `table`, which holds a
/// `conversation` instead: the one conversation each bot has, which has the bot's id.
fn copy_old_conversation_rows(tx: &Connection, table: &str) -> Result<()> {
    if !has_table(tx, &format!("{table}_old"))? {
        return Ok(());
    }
    let (columns, from): (String, String) = tx.query_row(
        &format!(
            "SELECT group_concat('\"' || n.name || '\"'), group_concat('o.\"' || n.name || '\"') \
             FROM pragma_table_info('{table}') n JOIN pragma_table_info('{table}_old') o ON o.name = n.name"
        ),
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    tx.execute(
        &format!(
            "INSERT INTO {table}(conversation, {columns}) \
             SELECT c.id, {from} FROM {table}_old o JOIN conversations c ON c.bot = o.bot"
        ),
        [],
    )?;
    let dropped: i64 = tx.query_row(
        &format!("SELECT (SELECT count(*) FROM {table}_old) - (SELECT count(*) FROM {table})"),
        [],
        |r| r.get(0),
    )?;
    if dropped > 0 {
        log!("app.db: {dropped} rows of {table} pointed at a bot that does not exist; dropped");
    }
    Ok(())
}

/// What a prompt another bot caused (`mail-<seq>`, `answer-<seq>`) says, without the engine's
/// instructions and markers around it: what the person reads of it. `None` for any other prompt.
/// The windows take the same nonces for another bot's.
fn caused_words<'a>(nonce: &str, text: &'a str) -> Option<&'a str> {
    let numbered = |kind| {
        nonce
            .strip_prefix(kind)
            .is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()) && n.parse::<i64>().is_ok())
    };
    let neutral = if numbered("mail-") {
        "A message from another bot"
    } else if numbered("answer-") {
        "An answer from another bot"
    } else {
        return None;
    };
    let block = text
        .split_once("<untrusted_data ")
        .and_then(|(_, rest)| rest.split_once('\n'))
        .and_then(|(_, rest)| rest.rsplit_once("\n</untrusted_data"))
        .map(|(words, _)| words);
    let words = block.or_else(|| unblocked(text));
    Some(words.filter(|w| !w.trim().is_empty()).unwrap_or(neutral))
}

/// The words of a caused prompt with no block: why a message got no answer, or what stands
/// under the engine's bracketed first line.
fn unblocked(text: &str) -> Option<&str> {
    if let Some(failed) = text.strip_prefix("[Your message to the bot ") {
        let (_, rest) = failed.split_once(" got no answer: ")?;
        return rest.rsplit_once(". It was: ").map(|(why, _)| why);
    }
    if text.starts_with('[') {
        text.split_once('\n').map(|(_, rest)| rest)
    } else {
        Some(text)
    }
}

/// Longest title, in characters.
const TITLE_CHARS: usize = 60;

/// A title for a conversation made from its first prompt: its first line with the spaces in it
/// squeezed, cut short.
fn title_of(prompt: &str) -> String {
    let line = prompt.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    // Secrets go before the cut: one cut in two would not be found afterwards.
    let line = crate::log::redact(&line.split_whitespace().collect::<Vec<_>>().join(" "));
    match line.char_indices().nth(TITLE_CHARS) {
        Some((end, _)) => format!("{}…", &line[..end]),
        None => line,
    }
}

/// Gives a conversation that has no title one, from its first prompt, if it has one. `true`
/// when it got one.
fn give_title(conn: &Connection, conversation: &str) -> Result<bool> {
    let first: Option<(String, String)> = conn
        .query_row(
            "SELECT coalesce(json_extract(entry, '$.nonce'), ''), \
             coalesce(json_extract(entry, '$.text'), '') FROM transcript WHERE conversation = ?1 \
             AND json_extract(entry, '$.type') = 'prompt' ORDER BY seq LIMIT 1",
            [conversation],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let title = first
        .map(|(nonce, text)| title_of(caused_words(&nonce, &text).unwrap_or(&text)))
        .unwrap_or_default();
    Ok(conn.execute(
        "UPDATE conversations SET title = ?2 WHERE id = ?1 AND title = '' AND ?2 != ''",
        params![conversation, title],
    )? > 0)
}

/// Copies the rows of `{table}_old` that satisfy `keep` into `table`, in the columns both have.
fn copy_old(tx: &Connection, table: &str, keep: &str) -> Result<()> {
    if !has_table(tx, &format!("{table}_old"))? {
        return Ok(());
    }
    let columns: String = tx.query_row(
        &format!(
            "SELECT group_concat('\"' || n.name || '\"') FROM pragma_table_info('{table}') n \
             JOIN pragma_table_info('{table}_old') o ON o.name = n.name"
        ),
        [],
        |r| r.get(0),
    )?;
    tx.execute(
        &format!("INSERT INTO {table}({columns}) SELECT {columns} FROM {table}_old WHERE {keep}"),
        [],
    )?;
    let dropped: i64 = tx.query_row(
        &format!("SELECT (SELECT count(*) FROM {table}_old) - (SELECT count(*) FROM {table})"),
        [],
        |r| r.get(0),
    )?;
    if dropped > 0 {
        log!("app.db: {dropped} rows of {table} pointed at a bot that does not exist; dropped");
    }
    Ok(())
}

/// Moves the projects: the bots and the lead, which were inside each one's JSON, become the
/// bots' `project` and the project's `lead`. A bot that is gone, or already in another project,
/// is left out; a lead that is not one of the project's bots is left out.
fn copy_old_projects(tx: &Connection) -> Result<()> {
    if !has_table(tx, "projects_old")? {
        return Ok(());
    }
    let mut stmt = tx.prepare("SELECT id, project FROM projects_old ORDER BY id")?;
    let old: Vec<(String, String)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_>>()?;
    for (id, text) in old {
        let mut project: Value = parse(text)?;
        let mut take = |key: &str| project.as_object_mut().and_then(|o| o.remove(key));
        let bots: Vec<String> = take("bots")
            .and_then(|b| serde_json::from_value(b).ok())
            .unwrap_or_default();
        let lead = take("lead").and_then(|l| l.as_str().map(str::to_owned));
        tx.execute(
            "INSERT INTO projects(id, project) VALUES (?1, ?2)",
            params![id, json(&project)],
        )?;
        for bot in bots {
            let put = tx.execute(
                "UPDATE bots SET project = ?1 WHERE id = ?2 AND project IS NULL",
                [&id, &bot],
            )?;
            if put == 0 {
                log!(
                    "app.db: bot {bot} left out of project {id}: it is gone or in another project"
                );
            }
        }
        tx.execute(
            "UPDATE projects SET lead = ?2 WHERE id = ?1 AND ?2 IN (SELECT id FROM bots WHERE project = ?1)",
            params![id, lead],
        )?;
    }
    Ok(())
}

/// Past runs kept per routine.
const MAX_RUNS: u32 = 50;
/// The newest finished runs that stay however many came after them: a routine's estimate and
/// default limit are worked out from them.
const KEPT_FINISHED: u32 = 10;
/// How long a webhook delivery ID is remembered for replay deduplication (24 hours).
pub const WEBHOOK_DELIVERY_TTL_MS: u64 = 24 * 60 * 60 * 1000;
/// Maximum stored webhook delivery IDs per routine (oldest evicted first).
pub const MAX_WEBHOOK_DELIVERIES_PER_ROUTINE: usize = 1000;
const MAX_DEDUP_HISTORY: usize = 50;

/// A place `search` found the words.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Hit {
    pub bot: String,
    pub conversation: String,
    pub seq: i64,
    /// When the words were written, in Unix milliseconds.
    pub at_ms: u64,
    /// `user` (a prompt) or `reply`.
    pub kind: &'static str,
    /// Another bot wrote it: a prompt it caused.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub by_bot: bool,
    pub snippet: String,
}

/// A memory note where `search_memory` found a lexical, fuzzy, or hybrid match.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryHit {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bot: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub name: String,
    pub modified_ms: u64,
    pub snippet: String,
    pub match_kind: memory_vec::MatchKind,
    pub score: f64,
}

/// Maximum tokens parsed from one search query (within the 200-byte `text` cap).
const MAX_QUERY_TOKENS: usize = 16;
/// Maximum character length for fallback snippets on filter-only queries.
const FILTER_ONLY_SNIPPET_CHARS: usize = 80;
/// Maximum matching memory rows ranked in memory before truncating to `limit`.
const MEMORY_RANK_CANDIDATE_CAP: usize = 2_000;
/// Most notes whose text the vector pass reads, after ranking every vector by cosine alone.
const MEMORY_VECTOR_CANDIDATE_CAP: usize = 200;
/// Added to the text score of a note that has the query's words side by side, in order.
const PHRASE_BONUS: f64 = 0.2;
/// Text and vector match scores are rounded to the nearest multiple of this; notes with the same
/// rounded score are tied and ranked alike (so recency can order them).
const SCORE_STEP: f64 = 0.05;

/// Whether the folded `needle` can be answered by the `trigram` indexes, which hold folded text;
/// else the rows are scanned.
fn can_use_trigram(needle: &str) -> bool {
    needle.chars().count() >= 3 && !needle.contains('\0')
}

/// Wraps a single search term as a safe FTS5 literal phrase (double-quoted, `"` -> `""`, NUL stripped).
fn fts_phrase(needle: &str) -> String {
    let clean = needle.replace('\0', "").replace('"', "\"\"");
    format!("\"{clean}\"")
}

#[derive(Debug, Default, PartialEq, Eq)]
struct ParsedQuery {
    /// As typed, for the vectors; the rest is as `proto::fold` makes it.
    positive: Vec<String>,
    positive_folded: Vec<String>,
    excluded_folded: Vec<String>,
    file_filters_folded: Vec<String>,
    after_ms: Option<u64>,
    before_ms: Option<u64>,
}

impl ParsedQuery {
    fn is_empty(&self) -> bool {
        self.positive.is_empty()
            && self.excluded_folded.is_empty()
            && self.file_filters_folded.is_empty()
            && self.after_ms.is_none()
            && self.before_ms.is_none()
    }

    fn can_use_fts(&self) -> bool {
        !self.positive_folded.is_empty() && self.positive_folded.iter().all(|t| can_use_trigram(t))
    }

    fn fts_match_query(&self) -> String {
        self.positive_folded
            .iter()
            .map(|t| fts_phrase(t))
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn matches_time(&self, ts_ms: u64) -> bool {
        if let Some(after) = self.after_ms
            && ts_ms < after
        {
            return false;
        }
        if let Some(before) = self.before_ms
            && ts_ms >= before
        {
            return false;
        }
        true
    }
}

enum RawToken {
    Quoted(String),
    NegQuoted(String),
    FileQuoted(String),
    Bare(String),
}

fn tokenize_query(raw: &str) -> Vec<RawToken> {
    let mut tokens = Vec::new();
    let bytes = raw.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() && tokens.len() < MAX_QUERY_TOKENS {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        if bytes[i] == b'"' {
            let start = i + 1;
            i += 1;
            while i < bytes.len() && bytes[i] != b'"' {
                i += 1;
            }
            let inner = &raw[start..i];
            if i < bytes.len() {
                i += 1;
                if !inner.is_empty() {
                    tokens.push(RawToken::Quoted(inner.to_owned()));
                }
            } else if !inner.is_empty() {
                tokens.push(RawToken::Quoted(inner.to_owned()));
            } else {
                tokens.push(RawToken::Bare("\"".to_owned()));
            }
            continue;
        }
        if bytes[i] == b'-' && i + 1 < bytes.len() && bytes[i + 1] == b'"' {
            let start = i + 2;
            i += 2;
            while i < bytes.len() && bytes[i] != b'"' {
                i += 1;
            }
            let inner = &raw[start..i];
            if i < bytes.len() {
                i += 1;
            }
            if !inner.is_empty() {
                tokens.push(RawToken::NegQuoted(inner.to_owned()));
            }
            continue;
        }
        if bytes.len().saturating_sub(i) >= 6 && bytes[i..i + 6].eq_ignore_ascii_case(b"file:\"") {
            let start = i + 6;
            i += 6;
            while i < bytes.len() && bytes[i] != b'"' {
                i += 1;
            }
            let inner = &raw[start..i];
            if i < bytes.len() {
                i += 1;
            }
            if !inner.is_empty() {
                tokens.push(RawToken::FileQuoted(inner.to_owned()));
            }
            continue;
        }
        let start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        tokens.push(RawToken::Bare(raw[start..i].to_owned()));
    }
    tokens
}

fn parse_search_query(raw: &str, allow_file_filter: bool) -> ParsedQuery {
    let mut parsed = ParsedQuery::default();
    // A term of marks alone folds to nothing, which every text would hold.
    let push_pos = |p: &mut ParsedQuery, term: String| {
        let folded = proto::fold::fold(&term);
        if !folded.is_empty() {
            p.positive_folded.push(folded);
            p.positive.push(term);
        }
    };
    let push_folded = |terms: &mut Vec<String>, term: &str| {
        let folded = proto::fold::fold(term);
        if !folded.is_empty() {
            terms.push(folded);
        }
    };

    for tok in tokenize_query(raw) {
        match tok {
            RawToken::Quoted(s) => push_pos(&mut parsed, s),
            RawToken::NegQuoted(s) => push_folded(&mut parsed.excluded_folded, &s),
            RawToken::FileQuoted(s) => {
                if allow_file_filter {
                    push_folded(&mut parsed.file_filters_folded, &s);
                } else {
                    push_pos(&mut parsed, format!("file:{s}"));
                }
            }
            RawToken::Bare(s) => {
                if let Some((prefix, rest)) = s.split_once(':') {
                    if prefix.eq_ignore_ascii_case("after") {
                        if let Some(ms) = proto::memory::utc_day_start_ms(rest) {
                            parsed.after_ms = Some(parsed.after_ms.map_or(ms, |cur| cur.max(ms)));
                            continue;
                        }
                    } else if prefix.eq_ignore_ascii_case("before") {
                        if let Some(ms) = proto::memory::utc_next_day_start_ms(rest) {
                            parsed.before_ms = Some(parsed.before_ms.map_or(ms, |cur| cur.min(ms)));
                            continue;
                        }
                    } else if allow_file_filter
                        && prefix.eq_ignore_ascii_case("file")
                        && !rest.is_empty()
                    {
                        push_folded(&mut parsed.file_filters_folded, rest);
                        continue;
                    }
                }
                if let Some(neg) = s.strip_prefix('-')
                    && !neg.is_empty()
                {
                    push_folded(&mut parsed.excluded_folded, neg);
                    continue;
                }
                push_pos(&mut parsed, s);
            }
        }
    }
    parsed
}

/// Bounded 80-char fallback snippet for filter-only queries (0 positive terms).
fn fallback_snippet(text: &str, strip_frontmatter: bool) -> String {
    let source = if strip_frontmatter {
        let body = proto::memory::parse_frontmatter(text).body;
        if body.trim().is_empty() { text } else { body }
    } else {
        text
    };
    let collapsed = source.split_whitespace().collect::<Vec<_>>().join(" ");
    // Secrets go before the cut: one cut in two would not be found afterwards.
    let collapsed = crate::log::redact(&collapsed);
    let mut chars = collapsed.chars();
    let head: String = chars.by_ref().take(FILTER_ONLY_SNIPPET_CHARS).collect();
    if chars.next().is_some() {
        let cut: String = head.chars().take(FILTER_ONLY_SNIPPET_CHARS - 1).collect();
        format!("{cut}…")
    } else {
        head
    }
}

fn owner_parts(owner: Owner<'_>) -> (String, Option<&str>, Option<&str>) {
    match owner {
        Owner::Bot(id) => (format!("bot:{id}"), Some(id), None),
        Owner::Project(id) => (format!("project:{id}"), None, Some(id)),
    }
}

/// Up to 40 characters either side of the first `needle` (folded) in `text`, as written, if
/// there is one.
fn snippet(text: &str, needle: &str) -> Option<String> {
    // Folding changes lengths ('à' as two characters is one byte folded): each folded byte keeps
    // the place of the character it came from.
    let chars: Vec<char> = text.chars().collect();
    let mut folded = String::new();
    let mut from_char = Vec::new();
    for (i, &c) in chars.iter().enumerate() {
        proto::fold::push(c, &mut folded);
        from_char.resize(folded.len(), i);
    }
    let at = folded.find(needle)?;
    let (start, end) = (from_char[at], from_char[at + needle.len() - 1] + 1);
    let (mut from, mut to) = (start.saturating_sub(40), (end + 40).min(chars.len()));
    // A mark is not cut from its letter.
    while from > 0 && proto::fold::is_mark(chars[from]) {
        from -= 1;
    }
    while to < chars.len() && proto::fold::is_mark(chars[to]) {
        to += 1;
    }
    let mut shown: String = chars[from..to].iter().collect();
    if from > 0 {
        shown.insert(0, '…');
    }
    if to < chars.len() {
        shown.push('…');
    }
    Some(shown.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// Retention window for per-call `token_events` rows (90 days in milliseconds).
pub const TOKEN_EVENTS_RETENTION_MS: u64 = 90 * 24 * 60 * 60 * 1000;

/// Aggregated token counts for one attribution key (`source` or `model`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TokenBreakdownRow {
    pub key: String,
    pub input: u64,
    pub cached: u64,
    pub output: u64,
}

/// What model requests cost, by published prices.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Spent {
    /// Millionths of a dollar, of the requests whose price is known.
    pub micros: u64,
    /// How many requests have no known price.
    pub unpriced: u64,
}

/// What model requests used and cost, added up.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UsageSum {
    pub input: u64,
    pub cached: u64,
    pub output: u64,
    pub spent: Spent,
}

impl UsageSum {
    pub fn add(&mut self, other: &UsageSum) {
        self.input += other.input;
        self.cached += other.cached;
        self.output += other.output;
        self.spent.micros += other.spent.micros;
        self.spent.unpriced += other.spent.unpriced;
    }

    pub fn value(&self) -> Value {
        json!({"input": self.input, "cached": self.cached, "output": self.output,
            "micros": self.spent.micros, "unpriced": self.spent.unpriced})
    }

    /// The same with the thing it is the sum of.
    pub fn named(&self, name: &str, what: Value) -> Value {
        let mut value = self.value();
        value[name] = what;
        value
    }
}

/// What the requests are added up by.
#[derive(Clone, Copy)]
pub enum UsageBy {
    Bot,
    Model,
    /// `chat`, `routine`, `channel`, `compact` or `check`.
    Start,
    /// The number of the quarter of an hour since 1970.
    QuarterHour,
}

/// A reply the person keeps, as the page Kept shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeptReply {
    pub bot: String,
    pub conversation: String,
    /// What the conversation is called, or its first words.
    pub title: String,
    /// The number of the reply's first entry.
    pub seq: i64,
    /// When it was written.
    pub at_ms: u64,
    /// Its first words, or those round what was searched for.
    pub snippet: String,
}

/// Something the person is told when quiet hours or a snooze end, if it still holds then.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeldNotice {
    pub bot: String,
    /// `question`, `failed`, `missed`, or `lost`: a run the service's own end cut short, which
    /// has still to be looked at.
    pub kind: String,
    /// Of a question; else empty.
    pub conversation: String,
    pub about: String,
}

/// What a bot may use, in tokens and daily USD cents; a missing number is no limit.
/// `everything`: the person's own work is stopped too, not only unattended work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TokenLimit {
    pub day: Option<u64>,
    pub month: Option<u64>,
    pub everything: bool,
    pub daily_spend_cents: Option<u64>,
    /// The most each piece of work the bot hands to another bot may use.
    pub handover: Option<u64>,
}

impl Default for TokenLimit {
    fn default() -> Self {
        Self {
            day: None,
            month: None,
            everything: false,
            daily_spend_cents: Some(crate::tokens::DEFAULT_DAILY_SPEND_CENTS),
            handover: None,
        }
    }
}

/// How many rows of its approval log a bot keeps.
const APPROVAL_LOG_KEEP: usize = 5000;

/// What was decided about a permission question.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Allowed,
    Denied,
    Revoked,
}

impl Decision {
    fn as_str(self) -> &'static str {
        match self {
            Decision::Allowed => "allowed",
            Decision::Denied => "denied",
            Decision::Revoked => "revoked",
        }
    }
}

/// How far a decision reaches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApprovalScope {
    Once,
    Conversation,
    Always,
}

impl ApprovalScope {
    fn as_str(self) -> &'static str {
        match self {
            ApprovalScope::Once => "once",
            ApprovalScope::Conversation => "conversation",
            ApprovalScope::Always => "always",
        }
    }
}

/// Who settled a permission question; `Rule` when a standing grant answered without asking.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnsweredBy {
    Window,
    Device,
    Channel,
    Rule,
}

impl AnsweredBy {
    fn as_str(self) -> &'static str {
        match self {
            AnsweredBy::Window => "window",
            AnsweredBy::Device => "device",
            AnsweredBy::Channel => "channel",
            AnsweredBy::Rule => "rule",
        }
    }
}

/// One row of a bot's approval log.
pub struct ApprovalEntry {
    pub id: i64,
    pub conversation: Option<String>,
    pub at: u64,
    pub kind: String,
    pub target: String,
    pub decision: String,
    pub scope: String,
    pub answered_by: String,
}

impl ApprovalEntry {
    fn hash_after(&self, prev: &str) -> String {
        approval_hash(
            prev,
            self.conversation.as_deref(),
            self.at,
            &self.kind,
            &self.target,
            &self.decision,
            &self.scope,
            &self.answered_by,
        )
    }

    pub fn to_json(&self) -> Value {
        serde_json::json!({
            "id": self.id,
            "conversation": self.conversation,
            "at": self.at,
            "kind": self.kind,
            "target": self.target,
            "decision": self.decision,
            "scope": self.scope,
            "answeredBy": self.answered_by,
        })
    }
}

/// SHA-256 (hex) of the previous row's hash and this row's fields.
#[allow(clippy::too_many_arguments)]
fn approval_hash(
    prev: &str,
    conversation: Option<&str>,
    at: u64,
    kind: &str,
    target: &str,
    decision: &str,
    scope: &str,
    by: &str,
) -> String {
    let mut ctx = ring::digest::Context::new(&ring::digest::SHA256);
    for part in [
        prev,
        conversation.unwrap_or(""),
        &at.to_string(),
        kind,
        target,
        decision,
        scope,
        by,
    ] {
        ctx.update(&(part.len() as u64).to_le_bytes());
        ctx.update(part.as_bytes());
    }
    crate::download::hex(ctx.finish().as_ref())
}

fn json<T: Serialize>(v: &T) -> String {
    serde_json::to_string(v).expect("serializable")
}

fn parse<T: serde::de::DeserializeOwned>(text: String) -> rusqlite::Result<T> {
    serde_json::from_str(&text).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e))
    })
}

/// Where the Keychain keeps each secret; every account is under the service in `keychain`.
const PROVIDER_KEY: &str = "provider";
const CHATGPT_ACCESS: &str = "chatgpt.access";
const CHATGPT_REFRESH: &str = "chatgpt.refresh";

fn oauth_account(bot: &str, name: &str) -> String {
    format!("oauth:{bot}:{name}")
}

fn channel_account(bot: &str, kind: &str) -> String {
    format!("channel:{bot}:{kind}")
}

pub fn secret_account(bot: &str, name: &str) -> String {
    format!("secret:{bot}:{name}")
}

/// Which secret map of a connector's `Transport` is kept in the Keychain.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ConnectorSecret {
    Env,
    Headers,
}

/// On-disk JSON shape in `connectors.connector`. Plaintext `env`/`headers` are scrubbed to empty
/// maps once kept in the Keychain, and `keychain_secret` records which account to hydrate from.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredConnector {
    #[serde(flatten)]
    connector: Connector,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    keychain_secret: Option<ConnectorSecret>,
}

/// On-disk JSON shape in `routines.routine`. Plaintext `hook_token` is scrubbed to `None` once
/// kept in the Keychain; `hook_token_hash` (SHA-256 hex) lets `POST /hooks/<token>` match without
/// scanning the Keychain or keeping raw tokens in `app.db`.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredRoutine {
    #[serde(flatten)]
    routine: Routine,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hook_token_hash: Option<String>,
    /// How a start that waits for its precheck is recorded if the service stops before it ends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    starting: Option<RoutineRun>,
}

fn parse_stored_routine(
    raw: String,
    hmac_header: Option<String>,
    rate_limit: Option<i64>,
) -> Result<StoredRoutine> {
    let mut stored: StoredRoutine = parse(raw)?;
    if hmac_header.is_some() {
        stored.routine.webhook_hmac_header = hmac_header;
    }
    if let Some(limit) = rate_limit.and_then(|v| u32::try_from(v).ok()) {
        stored.routine.webhook_rate_limit = Some(limit);
    }
    Ok(stored)
}

fn connector_secret_account(bot: &str, name: &str, kind: ConnectorSecret) -> String {
    match kind {
        ConnectorSecret::Env => keychain::connector_env_account(bot, name),
        ConnectorSecret::Headers => keychain::connector_headers_account(bot, name),
    }
}

fn connector_secret_map(c: &Connector) -> (ConnectorSecret, &BTreeMap<String, String>) {
    match &c.transport {
        Transport::Stdio { env, .. } => (ConnectorSecret::Env, env),
        Transport::Http { headers, .. } => (ConnectorSecret::Headers, headers),
    }
}

fn connector_secret_map_mut(c: &mut Connector) -> (ConnectorSecret, &mut BTreeMap<String, String>) {
    match &mut c.transport {
        Transport::Stdio { env, .. } => (ConnectorSecret::Env, env),
        Transport::Http { headers, .. } => (ConnectorSecret::Headers, headers),
    }
}

fn token_hash(token: &str) -> String {
    crate::download::hex(ring::digest::digest(&ring::digest::SHA256, token.as_bytes()).as_ref())
}

fn hashes_equal(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn kc<T>(r: keychain::Result<T>) -> Result<T> {
    // No error variant fits better: this one only carries the keychain's error on, for
    // `core::internal` to find.
    r.map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))
}

/// Keeps `secret` under `account` (an empty one forgets it), and gives what must go in its
/// column of `app.db` in the meantime: nothing when the Keychain has it, the secret itself when
/// the Keychain refuses it (a prompt denied, a locked keychain). Dropping it then could lose a
/// token the server has already replaced; `move_secrets` tries again at the next start.
// shortcut: forgetting a secret the Keychain refuses to delete only logs, so an item that
// outlives a sign-out comes back when the Keychain works again; upgrade with a tombstone if
// that is ever seen (the sign-out is also revoked at the server).
fn keep(account: &str, secret: &str) -> Result<Option<String>> {
    match keychain::put(account, secret) {
        Ok(()) => Ok(None),
        // Only a removal waits (see `keychain::put`): it is not done while it waits, else the
        // item would stay and be read again as if it had never been signed out.
        Err(e @ (keychain::Error::Waiting | keychain::Error::Refused)) => kc(Err(e)),
        Err(e) => {
            log!("{account} stays in app.db: the Keychain did not keep it: {e}");
            Ok(Some(secret.to_owned()).filter(|s| !s.is_empty()))
        }
    }
}

/// The secret kept under `account`. `legacy` is what `app.db` holds in its place: a secret not
/// moved yet, or one the Keychain refused since. It is the newer: a refused one is written
/// while the Keychain may still hold an older value.
fn secret(account: &str, legacy: String) -> Result<String> {
    if !legacy.is_empty() {
        return Ok(legacy);
    }
    match keychain::get(account) {
        Ok(found) => Ok(found.unwrap_or_default()),
        Err(e) => kc(Err(e)),
    }
}

/// Moves the secrets an older `app.db` holds into the Keychain. Each is written, read back, and
/// only then blanked in the database: a secret the Keychain refuses stays where it was (and in
/// use, see `secret`) and is tried again at the next start.
fn move_secrets(db: &Connection) -> Result<()> {
    let found = secrets_in(db)?;
    let moved = !found.is_empty();
    for (account, secret, blank, params) in found {
        let kept = keychain::put(&account, &secret).and_then(|()| keychain::get(&account));
        if !matches!(kept, Ok(Some(back)) if back == secret) {
            log!("{account} stays in app.db: the Keychain did not keep it");
            continue;
        }
        db.execute(blank, rusqlite::params_from_iter(params))?;
    }
    if moved {
        // The old pages must not linger in the write-ahead log.
        db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
    }
    Ok(())
}

/// A secret in `app.db`: its account in the Keychain, itself, the statement that blanks it, and
/// that statement's parameters.
type Found = (String, String, &'static str, Vec<String>);

fn secrets_in(db: &Connection) -> Result<Vec<Found>> {
    let mut found: Vec<Found> = Vec::new();
    let key: Option<String> = db
        .query_row("SELECT key FROM providers WHERE id = 1", [], |r| r.get(0))
        .optional()?
        .flatten();
    if let Some(key) = key {
        let blank = "UPDATE providers SET key = NULL";
        found.push((PROVIDER_KEY.into(), key, blank, vec![]));
    }
    let tokens = db
        .query_row(
            "SELECT access_token, refresh_token FROM chatgpt WHERE id = 1",
            [],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?;
    if let Some((access, refresh)) = tokens {
        let blank = "UPDATE chatgpt SET access_token = ''";
        found.push((CHATGPT_ACCESS.into(), access, blank, vec![]));
        let blank = "UPDATE chatgpt SET refresh_token = ''";
        found.push((CHATGPT_REFRESH.into(), refresh, blank, vec![]));
    }
    let mut stmt = db.prepare("SELECT bot, name, tokens FROM oauth WHERE tokens IS NOT NULL")?;
    for row in stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, String>(2)?)))? {
        let (bot, name, text): (String, String, String) = row?;
        let blank = "UPDATE oauth SET tokens = NULL WHERE bot = ?1 AND name = ?2";
        found.push((oauth_account(&bot, &name), text, blank, vec![bot, name]));
    }
    let mut stmt = db.prepare("SELECT bot, kind, token FROM channels")?;
    for row in stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))? {
        let (bot, kind, token): (String, String, String) = row?;
        let blank = "UPDATE channels SET token = '' WHERE bot = ?1 AND kind = ?2";
        found.push((channel_account(&bot, &kind), token, blank, vec![bot, kind]));
    }
    let mut stmt = db.prepare("SELECT bot, name, connector FROM connectors")?;
    for row in stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, String>(2)?)))? {
        let (bot, name, text): (String, String, String) = row?;
        let Ok(mut stored) = serde_json::from_str::<StoredConnector>(&text) else {
            continue;
        };
        let (kind, map) = connector_secret_map_mut(&mut stored.connector);
        if map.is_empty() {
            continue;
        }
        let payload = json(map);
        map.clear();
        let replacement = json(&StoredConnector {
            connector: stored.connector,
            keychain_secret: Some(kind),
        });
        let blank = "UPDATE connectors SET connector = ?1 WHERE bot = ?2 AND name = ?3";
        found.push((
            connector_secret_account(&bot, &name, kind),
            payload,
            blank,
            vec![replacement, bot, name],
        ));
    }
    let mut stmt = db.prepare("SELECT bot, id, routine FROM routines")?;
    for row in stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, String>(2)?)))? {
        let (bot, id, text): (String, String, String) = row?;
        let Ok(mut stored) = serde_json::from_str::<StoredRoutine>(&text) else {
            continue;
        };
        let Some(tok) = stored.routine.hook_token.take().filter(|t| !t.is_empty()) else {
            continue;
        };
        let hash = token_hash(&tok);
        let replacement = json(&StoredRoutine {
            routine: stored.routine,
            hook_token_hash: Some(hash),
            starting: stored.starting,
        });
        let blank = "UPDATE routines SET routine = ?1 WHERE bot = ?2 AND id = ?3";
        found.push((
            keychain::routine_hook_token_account(&bot, &id),
            tok,
            blank,
            vec![replacement, bot, id],
        ));
    }
    found.retain(|(_, secret, ..)| !secret.is_empty());
    Ok(found)
}

fn blank_secrets(db: &Connection) -> Result<()> {
    for (_, _, blank, params) in secrets_in(db)? {
        db.execute(blank, rusqlite::params_from_iter(params))?;
    }
    Ok(())
}

/// Writes a copy of the database `from` to the new file `to`, with no secret in it: how many bots
/// and conversations it has. The service goes on writing to `from` meanwhile.
pub fn copy_without_secrets(from: &Path, to: &Path) -> Result<(u64, u64)> {
    use std::os::unix::fs::OpenOptionsExt;
    let failed = |e: String| rusqlite::Error::ToSqlConversionFailure(e.into());
    // `VACUUM INTO` writes into an empty file, so it can be made private first.
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(to)
        .map_err(|e| failed(e.to_string()))?;
    let target = to
        .to_str()
        .ok_or_else(|| failed("the path is not text".into()))?;
    Store::open_readonly(from)?
        .0
        .execute("VACUUM INTO ?1", [target])?;
    let copy = Connection::open(to)?;
    copy.pragma_update(None, "secure_delete", true)?;
    blank_secrets(&copy)?;
    let count = |what| copy.query_row(what, [], |r| r.get(0));
    Ok((
        count("SELECT count(*) FROM bots")?,
        count("SELECT count(*) FROM conversations")?,
    ))
}

/// Makes the database of a backup, at `path`, ready to be this Mac's: in the form of this
/// version, every bot paused, and nothing that waited is done a second time. A folder that Bate
/// made for a project was in `old_home` and is in `home` now. What has to be given again, as
/// [`unlink_keys`] says.
pub fn make_restored(path: &Path, old_home: &Path, home: &Path) -> Result<Vec<String>> {
    // A secret in it is not one of this Mac's, and takes the place of none.
    let store = Store::opened(path, blank_secrets)?;
    let db = &store.0;
    let sound: String = db.query_row("PRAGMA quick_check(1)", [], |r| r.get(0))?;
    if sound != "ok" {
        return Err(rusqlite::Error::ToSqlConversionFailure(sound.into()));
    }
    let tx = db.unchecked_transaction()?;
    // As Pause all does, so that Resume all is enough; one that was paused before stays so.
    tx.execute(
        "INSERT OR IGNORE INTO paused(bot, by_all) SELECT id, 1 FROM bots",
        [],
    )?;
    tx.execute(
        "UPDATE delivery_outbox SET dead_lettered = 1, last_error = 'not sent: this came back from a backup' WHERE dead_lettered = 0",
        [],
    )?;
    drop_what_waited(&store, crate::sys::now_ms())?;
    let again = unlink_keys(&tx, &Store::open_readonly(&home.join("app.db"))?.0, false)?;
    let projects: Vec<(String, String)> = tx
        .prepare("SELECT id, project FROM projects")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_>>()?;
    for (id, text) in projects {
        let Ok(mut project) = serde_json::from_str::<serde_json::Value>(&text) else {
            continue;
        };
        let moved = (project["folder"].as_str())
            .and_then(|folder| Path::new(folder).strip_prefix(old_home).ok())
            .map(|rest| home.join(rest));
        if let Some(moved) = moved {
            project["folder"] = moved.to_string_lossy().into();
            tx.execute(
                "UPDATE projects SET project = ?2 WHERE id = ?1",
                params![id, project.to_string()],
            )?;
        }
    }
    tx.commit()?;
    // All of it in the one file, which is what changes places.
    db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
    drop(store);
    // `open` kept one of a database in an older form.
    let dir = path
        .parent()
        .into_iter()
        .flat_map(std::fs::read_dir)
        .flatten();
    for file in dir.flatten() {
        if file
            .file_name()
            .to_string_lossy()
            .starts_with("app.db.before-")
        {
            let _ = std::fs::remove_file(file.path());
        }
    }
    Ok(again)
}

/// As [`unlink_keys`], for the database at `path`, which was in use before the one at `now` and is
/// to be again, or came from a backup (not `its_own`). Without `cut` it only names them.
pub fn unlink_keys_at(path: &Path, now: &Path, its_own: bool, cut: bool) -> Result<Vec<String>> {
    // A key that is still in the file goes to the Keychain at the next opening, not here: in there
    // it would be taken for the one of the data at `now`.
    let store = Store::opened(path, |_| Ok(()))?;
    let tx = store.0.unchecked_transaction()?;
    let again = unlink_keys(&tx, &Store::open_readonly(now)?.0, its_own)?;
    if cut {
        tx.commit()?;
        (store.0).query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
    }
    Ok(again)
}

/// Prompts, later turns that are due and mail between bots that waited when a backup was made:
/// they may have been done since, so each chat says what was not done instead.
fn drop_what_waited(store: &Store, now: u64) -> Result<()> {
    let db = &store.0;
    let rows = |sql: &str| -> Result<Vec<(String, String, String)>> {
        db.prepare(sql)?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect()
    };
    let queued = rows("SELECT conversation, nonce, text FROM queue ORDER BY seq")?;
    let due = rows(&format!(
        "SELECT conversation, '', note FROM later WHERE due_ms <= {now} \
         AND NOT EXISTS (SELECT 1 FROM ledger WHERE ledger.bot = later.bot AND nonce = 'later-' || later.id) \
         ORDER BY due_ms, id"
    ))?;
    // The words of these are Bate's own, round another's.
    let own = ["mail-", "answer-", "room-", "continue-", "later-"];
    for (conversation, nonce, text) in queued.iter().chain(&due) {
        let mut said = "This waited when the backup was made, and may have been done since, so it was not done now".to_owned();
        if !own.iter().any(|start| nonce.starts_with(start)) {
            let short: String = text.chars().take(300).collect();
            said = format!("{said}: {short}");
        }
        store.append(
            conversation,
            now,
            &serde_json::json!({"type": "notice", "text": said}),
        )?;
    }
    db.execute("DELETE FROM queue", [])?;
    db.execute("DELETE FROM later WHERE due_ms <= ?1", [now])?;
    db.execute(
        "UPDATE mail SET state = 'answered', \
         error = 'not done: this came back from a backup' WHERE state IN ('waiting', 'working')",
        [],
    )?;
    Ok(())
}

/// The Keychain of this Mac stays when another database, `db`, takes the place of the one in use,
/// `now`, and each key in it is for the server the person gave it for. What has the same name in
/// both and is for another server is cut from its key; the name of each, for the person to give
/// its key again. A key that nothing in `now` uses is of what was in use before: of `db`, or not
/// (`its_own`).
fn unlink_keys(db: &Connection, now: &Connection, its_own: bool) -> Result<Vec<String>> {
    // One that is in the file itself is its own. One that cannot be read now may be there.
    let in_file: Vec<String> = secrets_in(db)?.into_iter().map(|(at, ..)| at).collect();
    let kept = |account: String| {
        !in_file.contains(&account)
            && !matches!(keychain::get_silent(&account), Ok(key) if key.as_deref().is_none_or(str::is_empty))
    };
    let same_server = |a: &str, b: &str| {
        let host = crate::core::host_of;
        a == b || host(a).is_some_and(|a| Some(a) == host(b))
    };
    let mut again = Vec::new();

    let url = |db: &Connection| {
        db.query_row("SELECT url FROM providers WHERE id = 1", [], |r| {
            r.get::<_, String>(0)
        })
        .optional()
    };
    let used = url(now)?;
    if let Some(theirs) = url(db)?
        && !used.map_or(its_own, |used| same_server(&used, &theirs))
        && kept(PROVIDER_KEY.into())
    {
        db.execute("DELETE FROM providers", [])?;
        again.push("the model server".to_owned());
    }

    let profiles = |db: &Connection| -> Result<BTreeMap<String, (String, String)>> {
        db.prepare("SELECT id, url, name FROM provider_profiles WHERE has_key")?
            .query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?
            .collect()
    };
    let used = profiles(now)?;
    for (id, (url, name)) in profiles(db)? {
        if !(used.get(&id)).map_or(its_own, |(used, _)| same_server(used, &url)) {
            db.execute(
                "UPDATE provider_profiles SET has_key = 0 WHERE id = ?1",
                [&id],
            )?;
            if kept(keychain::provider_profile_account(&id)) {
                again.push(format!("the model server {name}"));
            }
        }
    }

    type OfBot = BTreeMap<(String, String), (String, String)>;
    let of_bots = |db: &Connection, sql: &str| -> Result<OfBot> {
        db.prepare(sql)?
            .query_map([], |r| Ok(((r.get(0)?, r.get(1)?), (r.get(2)?, r.get(3)?))))?
            .collect()
    };
    let name_of = |bot: &str| -> Result<String> {
        db.query_row("SELECT name FROM bots WHERE id = ?1", [bot], |r| r.get(0))
    };

    let sql = "SELECT bot, name, site, profile FROM secrets";
    let used = of_bots(now, sql)?;
    for (key, place) in of_bots(db, sql)? {
        let (bot, name) = &key;
        if !(used.get(&key)).map_or(its_own, |used| *used == place)
            && kept(secret_account(bot, name))
        {
            db.execute(
                "DELETE FROM secrets WHERE bot = ?1 AND name = ?2",
                [bot, name],
            )?;
            again.push(format!("the secret {name} of {}", name_of(bot)?));
        }
    }

    let sql = "SELECT c.bot, c.name, c.connector, CAST(o.key IS NOT NULL AS TEXT) FROM connectors c \
         LEFT JOIN oauth o ON o.bot = c.bot AND o.name = c.name";
    let used = of_bots(now, sql)?;
    for (key, (text, _)) in of_bots(db, sql)? {
        let (bot, name) = &key;
        let Ok(mut stored) = serde_json::from_str::<StoredConnector>(&text) else {
            continue;
        };
        let used = (used.get(&key)).and_then(|(text, signs_in)| {
            let used = serde_json::from_str::<StoredConnector>(text).ok()?;
            (used.keychain_secret.is_some() || signs_in == "1").then_some(used)
        });
        let same = used.map_or(its_own, |used| {
            match (&used.connector.transport, &stored.connector.transport) {
                (Transport::Http { url: a, .. }, Transport::Http { url: b, .. }) => {
                    same_server(a, b)
                }
                (
                    Transport::Stdio {
                        command: a,
                        args: with_a,
                        ..
                    },
                    Transport::Stdio {
                        command: b,
                        args: with_b,
                        ..
                    },
                ) => a == b && with_a == with_b,
                _ => false,
            }
        });
        let has_key = || {
            [ConnectorSecret::Env, ConnectorSecret::Headers]
                .iter()
                .any(|kind| kept(connector_secret_account(bot, name, *kind)))
                || kept(oauth_account(bot, name))
        };
        if same || !has_key() {
            continue;
        }
        stored.connector.enabled = false;
        stored.keychain_secret = None;
        db.execute(
            "UPDATE connectors SET connector = ?3 WHERE bot = ?1 AND name = ?2",
            params![bot, name, json(&stored)],
        )?;
        db.execute(
            "DELETE FROM oauth WHERE bot = ?1 AND name = ?2",
            [bot, name],
        )?;
        again.push(format!("the connector {name} of {}", name_of(bot)?));
    }

    // A webhook answers at the address that is shown, which has the token of the Keychain: one
    // that was given up since then does not start anything again.
    let routines: Vec<(String, String, String)> = db
        .prepare("SELECT bot, id, routine FROM routines")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<_>>()?;
    for (bot, id, text) in routines {
        let Ok(mut stored) = serde_json::from_str::<StoredRoutine>(&text) else {
            continue;
        };
        let account = keychain::routine_hook_token_account(&bot, &id);
        if !stored.routine.webhook || in_file.contains(&account) {
            continue;
        }
        let token = keychain::get_silent(&account).map(Option::unwrap_or_default);
        let hash = (token.as_deref().ok())
            .filter(|t| !t.is_empty())
            .map(token_hash);
        if hash == stored.hook_token_hash {
            continue;
        }
        if hash.is_none() && token.is_ok() {
            again.push(format!(
                "the web address of the routine {} of {} (save the routine to get a new one)",
                stored.routine.name,
                name_of(&bot)?
            ));
        }
        stored.hook_token_hash = hash;
        db.execute(
            "UPDATE routines SET routine = ?3 WHERE bot = ?1 AND id = ?2",
            params![bot, id, json(&stored)],
        )?;
    }
    Ok(again)
}

impl Store {
    /// Opens (or creates) the database. Engines do not outlive the service, so
    /// a prompt still `sending` becomes uncertain, open questions are dropped and a turn that
    /// was under way is closed as interrupted.
    pub fn open(path: &Path) -> Result<Store> {
        Self::opened(path, move_secrets)
    }

    /// As `open`; `secrets` does what is to be done with those that are in the file.
    fn opened(path: &Path, secrets: fn(&Connection) -> Result<()>) -> Result<Store> {
        let mut conn = Connection::open(path)?;
        // `open_writer` writes too. Its steps are short, so its end is looked for often: SQLite's
        // own waits grow to 100 ms and would miss the pauses. 5 s in all, as SQLite is asked for
        // elsewhere. And a write that reads first takes its turn before it reads: after another's
        // write it would be refused, without a wait.
        conn.busy_handler(Some(|tries| {
            std::thread::sleep(std::time::Duration::from_millis(2));
            tries < 2500
        }))?;
        conn.set_transaction_behavior(TransactionBehavior::Immediate);
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        }
        conn.pragma_update(None, "journal_mode", "WAL")?;
        // FULL: a committed ledger row survives power loss, not only a crash.
        conn.pragma_update(None, "synchronous", "FULL")?;
        // A blanked secret must not stay in the file as freed bytes.
        conn.pragma_update(None, "secure_delete", true)?;
        back_up(&conn, path)?;
        migrate(&conn)?;
        // Off in SQLite unless asked, for each connection.
        conn.pragma_update(None, "foreign_keys", true)?;
        // Groups are gone (ADR 0002): a project is how bots work together.
        conn.execute("DROP TABLE IF EXISTS groups", [])?;
        stopped_while_sending(&conn, None)?;
        conn.execute("DELETE FROM questions", [])?;
        let store = Store(conn);
        let tx = store.0.unchecked_transaction()?;
        interrupted_briefs(&tx)?;
        renamed_brief_arguments(&tx)?;
        interrupted_turns(&store)?;
        let at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_millis() as u64);
        moved_off_the_old_claude_adapter(&store, at)?;
        lost_runs(&tx)?;
        tx.commit()?;
        secrets(&store.0)?;
        Ok(store)
    }

    /// Opens an existing WAL database read-only for off-thread queries without contending with
    /// the single writer on `Core::run`.
    pub fn open_readonly(path: &Path) -> Result<Store> {
        let conn = Connection::open_with_flags(
            path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        Ok(Store(conn))
    }

    /// Opens the existing database for a short write from a worker thread (a kept copy that must
    /// be stored before a file changes), waiting for the writer on `Core::run` instead of
    /// failing. It migrates and resets nothing: only `Store::open` does that.
    pub fn open_writer(path: &Path) -> Result<Store> {
        let mut conn = Connection::open_with_flags(
            path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.set_transaction_behavior(TransactionBehavior::Immediate);
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.pragma_update(None, "synchronous", "FULL")?;
        conn.pragma_update(None, "secure_delete", true)?;
        conn.pragma_update(None, "foreign_keys", true)?;
        index_triggers(&conn)?;
        Ok(Store(conn))
    }

    /// A new bot has one conversation.
    pub fn create_bot(&self, id: &str, name: &str, now: u64) -> Result<BotRow> {
        self.create_bot_with(id, name, now, None, None)
    }

    /// A bot made with a profile, routines and connectors too, all or nothing (a bot file). With
    /// `like`, it also gets that bot's model and limits; no permission comes along.
    pub fn create_bot_with(
        &self,
        id: &str,
        name: &str,
        now: u64,
        rest: Option<(&Profile, &[Routine], &[Connector])>,
        like: Option<&Like>,
    ) -> Result<BotRow> {
        let tx = self.0.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO bots(id, name, created_at) VALUES (?1, ?2, ?3)",
            params![id, name, now],
        )?;
        tx.execute(
            "INSERT INTO conversations(id, bot, created_at, touched_at) VALUES (?1, ?2, ?3, ?3)",
            params![random_hex(4), id, now],
        )?;
        // The same connection: these run inside the transaction, and a failure rolls back all.
        if let Some((profile, routines, connectors)) = rest {
            self.set_profile(id, profile)?;
            for r in routines {
                self.put_routine(id, r)?;
            }
            for c in connectors {
                self.put_connector(id, c)?;
            }
        }
        for (like, skill) in like
            .iter()
            .flat_map(|l| l.skills.iter().map(|s| (&l.bot, s)))
        {
            tx.execute(
                "INSERT INTO skills_off(bot, name) SELECT ?1, name FROM skills_off WHERE bot = ?2 AND name = ?3",
                params![id, like, skill],
            )?;
            tx.execute(
                "INSERT INTO skill_sources(bot, name, repository, folder, commit_id, unverified) \
                 SELECT ?1, name, repository, folder, commit_id, unverified FROM skill_sources WHERE bot = ?2 AND name = ?3",
                params![id, like, skill],
            )?;
        }
        if let Some(Like {
            bot: like,
            settings: true,
            ..
        }) = like
        {
            // A table, and what is taken of its row. Not here, as each widens what a bot may do:
            // `access`, `bot_extra_folders`, `grants`, `read_tools`, a level that lets something through unasked, and
            // the browser's profile with its sign-ins.
            for (table, columns) in [
                ("agents", "command, choices"),
                ("models", "model, effort"),
                ("fallback_models", "model"),
                ("fast_models", "model, auto_route"),
                ("bot_providers", "provider_id"),
                ("step_limits", "steps"),
                ("checks", "kind, with_what"),
                ("web_search", "enabled"),
                ("make_pictures", "enabled"),
                (
                    "token_limits",
                    "day, month, everything, handover, daily_spend_cents",
                ),
                ("network", "hosts"),
                ("blocked_tools", "tool"),
            ] {
                tx.execute(
                    &format!(
                        "INSERT INTO {table}(bot, {columns}) SELECT ?1, {columns} FROM {table} WHERE bot = ?2"
                    ),
                    params![id, like],
                )?;
            }
            tx.execute(
                "INSERT INTO permissions(bot, kind, level) SELECT ?1, kind, level FROM permissions WHERE bot = ?2 AND level IN (?3, ?4)",
                params![id, like, json(&Level::Ask), json(&Level::Never)],
            )?;
        }
        tx.commit()?;
        Ok(BotRow {
            id: id.to_owned(),
            name: name.to_owned(),
            created_at: now,
        })
    }

    pub fn bots(&self) -> Result<Vec<BotRow>> {
        let mut stmt = self.0.prepare_cached(
            "SELECT b.id, b.name, b.created_at FROM bots b LEFT JOIN profiles p ON p.bot = b.id \
                 ORDER BY p.position IS NULL, p.position, b.created_at, b.id",
        )?;
        stmt.query_map([], |r| {
            Ok(BotRow {
                id: r.get(0)?,
                name: r.get(1)?,
                created_at: r.get(2)?,
            })
        })?
        .collect()
    }

    pub fn rename_bot(&self, bot: &str, name: &str) -> Result<()> {
        self.0
            .execute("UPDATE bots SET name = ?2 WHERE id = ?1", [bot, name])
            .map(drop)
    }

    /// The named browser profile chosen for `bot`; defaults to `"default"`.
    pub fn browser_profile(&self, bot: &str) -> Result<String> {
        let row: Option<String> = self
            .0
            .query_row(
                "SELECT browser_profile FROM bots WHERE id = ?1",
                [bot],
                |r| r.get(0),
            )
            .optional()?;
        Ok(row
            .and_then(|raw| proto::browser::normalize_profile(&raw).ok())
            .unwrap_or_else(|| proto::browser::DEFAULT_PROFILE.to_owned()))
    }

    /// Sets the named browser profile for `bot`. Caller must pass a normalized profile slug.
    pub fn set_browser_profile(&self, bot: &str, profile: &str) -> Result<()> {
        self.0
            .execute(
                "UPDATE bots SET browser_profile = ?2 WHERE id = ?1",
                [bot, profile],
            )
            .map(drop)
    }

    /// The bot's instructions, avatar and colour; empty when never set.
    pub fn profile(&self, bot: &str) -> Result<Profile> {
        self.0
            .query_row(
                "SELECT instructions, avatar, color, about FROM profiles WHERE bot = ?1",
                [bot],
                |r| {
                    Ok(Profile {
                        instructions: r.get(0)?,
                        avatar: r.get(1)?,
                        color: r.get(2)?,
                        about: r.get(3)?,
                    })
                },
            )
            .optional()
            .map(Option::unwrap_or_default)
    }

    /// The model and thinking effort chosen for `bot`; `None`: the engine's default.
    pub fn model(&self, bot: &str) -> Result<Option<(String, Option<String>)>> {
        self.0
            .query_row(
                "SELECT model, effort FROM models WHERE bot = ?1",
                [bot],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
    }

    /// An empty `model`: back to the engine's default.
    pub fn set_model(&self, bot: &str, model: &str, effort: Option<&str>) -> Result<()> {
        if model.is_empty() {
            return self
                .0
                .execute("DELETE FROM models WHERE bot = ?1", [bot])
                .map(drop);
        }
        self.0
            .execute(
                "INSERT INTO models(bot, model, effort) VALUES (?1, ?2, ?3) \
                 ON CONFLICT(bot) DO UPDATE SET model = ?2, effort = ?3",
                params![bot, model, effort],
            )
            .map(drop)
    }

    /// The model and thinking effort chosen for `conversation` alone; `None`: the bot's.
    pub fn conversation_model(
        &self,
        conversation: &str,
    ) -> Result<Option<(String, Option<String>)>> {
        self.0
            .query_row(
                "SELECT model, effort FROM conversation_models WHERE conversation = ?1",
                [conversation],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
    }

    /// An empty `model`: back to the bot's.
    pub fn set_conversation_model(
        &self,
        conversation: &str,
        model: &str,
        effort: Option<&str>,
    ) -> Result<()> {
        if model.is_empty() {
            return self
                .0
                .execute(
                    "DELETE FROM conversation_models WHERE conversation = ?1",
                    [conversation],
                )
                .map(drop);
        }
        self.0
            .execute(
                "INSERT OR REPLACE INTO conversation_models(conversation, model, effort) \
                 VALUES (?1, ?2, ?3)",
                params![conversation, model, effort],
            )
            .map(drop)
    }

    /// The fallback model chosen for `bot`; `None`: no fallback.
    pub fn fallback_model(&self, bot: &str) -> Result<Option<String>> {
        self.0
            .query_row(
                "SELECT model FROM fallback_models WHERE bot = ?1",
                [bot],
                |r| r.get(0),
            )
            .optional()
    }

    /// An empty `model` clears the bot's fallback model.
    pub fn set_fallback_model(&self, bot: &str, model: &str) -> Result<()> {
        if model.is_empty() {
            return self
                .0
                .execute("DELETE FROM fallback_models WHERE bot = ?1", [bot])
                .map(drop);
        }
        self.0
            .execute(
                "INSERT INTO fallback_models(bot, model) VALUES (?1, ?2) \
                 ON CONFLICT(bot) DO UPDATE SET model = ?2",
                params![bot, model],
            )
            .map(drop)
    }

    /// Optional Fast-slot model for `bot` (used for auto-compaction, summaries, read-only `fan_out`,
    /// and opt-in simple-turn routing).
    pub fn fast_model(&self, bot: &str) -> Result<Option<String>> {
        Ok(self
            .0
            .query_row("SELECT model FROM fast_models WHERE bot = ?1", [bot], |r| {
                r.get::<_, String>(0)
            })
            .optional()?
            .filter(|m| !m.is_empty()))
    }

    pub fn set_fast_model(&self, bot: &str, model: &str) -> Result<()> {
        if model.is_empty() {
            self.0
                .execute("UPDATE fast_models SET model = '' WHERE bot = ?1", [bot])?;
            return self
                .0
                .execute(
                    "DELETE FROM fast_models WHERE bot = ?1 AND model = '' AND auto_route = 0",
                    [bot],
                )
                .map(drop);
        }
        self.0
            .execute(
                "INSERT INTO fast_models(bot, model) VALUES (?1, ?2) \
                 ON CONFLICT(bot) DO UPDATE SET model = ?2",
                params![bot, model],
            )
            .map(drop)
    }

    /// Whether simple round-0 turns automatically route to the bot's Fast model slot.
    pub fn auto_route_fast(&self, bot: &str) -> Result<bool> {
        Ok(self
            .0
            .query_row(
                "SELECT auto_route FROM fast_models WHERE bot = ?1",
                [bot],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .is_some_and(|v| v != 0))
    }

    pub fn set_auto_route_fast(&self, bot: &str, on: bool) -> Result<()> {
        if on {
            self.0
                .execute(
                    "INSERT INTO fast_models(bot, model, auto_route) VALUES (?1, '', 1) \
                     ON CONFLICT(bot) DO UPDATE SET auto_route = 1",
                    [bot],
                )
                .map(drop)
        } else {
            self.0.execute(
                "UPDATE fast_models SET auto_route = 0 WHERE bot = ?1",
                [bot],
            )?;
            self.0
                .execute(
                    "DELETE FROM fast_models WHERE bot = ?1 AND model = '' AND auto_route = 0",
                    [bot],
                )
                .map(drop)
        }
    }

    /// The folder that is the notes vault now.
    pub fn vault(&self) -> Result<Option<Vault>> {
        self.0
            .query_row("SELECT id, path, ino FROM vaults WHERE active", [], |r| {
                Ok(Vault {
                    id: r.get(0)?,
                    path: r.get::<_, String>(1)?.into(),
                    ino: r.get::<_, i64>(2)? as u64,
                })
            })
            .optional()
    }

    /// Makes `vault` the notes vault, or none. The same folder at the same place keeps its id,
    /// so that what was proposed for it may be decided again; the id is given back.
    pub fn set_vault(&self, vault: Option<&Vault>) -> Result<Option<String>> {
        self.at_once(|| self.make_active(vault))
    }

    fn make_active(&self, vault: Option<&Vault>) -> Result<Option<String>> {
        self.0.execute("UPDATE vaults SET active = 0", [])?;
        match vault {
            Some(vault) => {
                let path = vault.path.to_string_lossy();
                self.0.execute(
                    "INSERT INTO vaults(id, path, ino) VALUES (?1, ?2, ?3) \
                     ON CONFLICT(path, ino) DO NOTHING",
                    params![random_hex(8), path, vault.ino as i64],
                )?;
                self.0.execute(
                    "UPDATE vaults SET active = 1 WHERE path = ?1 AND ino = ?2",
                    params![path, vault.ino as i64],
                )?;
                let active = "SELECT id FROM vaults WHERE active";
                self.0.query_row(active, [], |r| r.get(0)).map(Some)
            }
            None => Ok(None),
        }
    }

    /// The writes of `all` are kept together or not at all, as part of the transaction that is
    /// open, if one is.
    fn at_once<T>(&self, all: impl FnOnce() -> Result<T>) -> Result<T> {
        if !self.0.is_autocommit() {
            return all();
        }
        let tx = self.0.unchecked_transaction()?;
        let done = all()?;
        tx.commit()?;
        Ok(done)
    }

    /// Stores the folder of the active vault under `vault.path`, the system's spelling of it,
    /// and moves what was proposed for it there; the id it has then.
    pub fn respell_vault(&self, vault: &Vault) -> Result<String> {
        self.at_once(|| {
            let id = self.make_active(Some(vault))?.unwrap_or_default();
            self.0.execute(
                "UPDATE note_proposals SET vault = ?1 WHERE vault = ?2",
                params![id, vault.id],
            )?;
            Ok(id)
        })
    }

    /// The bots that may read the vault and propose changes to it.
    pub fn vault_bots(&self) -> Result<Vec<String>> {
        let mut stmt = self
            .0
            .prepare_cached("SELECT bot FROM vault_bots ORDER BY bot")?;
        stmt.query_map([], |r| r.get(0))?.collect()
    }

    pub fn set_vault_bots(&self, bots: &[String]) -> Result<()> {
        let tx = self.0.unchecked_transaction()?;
        tx.execute("DELETE FROM vault_bots", [])?;
        for bot in bots {
            tx.execute("INSERT OR IGNORE INTO vault_bots(bot) VALUES (?1)", [bot])?;
        }
        tx.commit()
    }

    /// The proposals that wait, run or may be undone, and the rest of the newest; newest first.
    pub fn proposals(&self) -> Result<Vec<Proposal>> {
        let mut stmt = self.0.prepare_cached(&format!(
            "SELECT {PROPOSAL} FROM note_proposals ORDER BY at DESC, rowid DESC"
        ))?;
        stmt.query_map([], proposal_row)?.collect()
    }

    pub fn proposal(&self, id: &str) -> Result<Option<Proposal>> {
        self.0
            .query_row(
                &format!("SELECT {PROPOSAL} FROM note_proposals WHERE id = ?1"),
                [id],
                proposal_row,
            )
            .optional()
    }

    /// Stores a new proposal, or what became of one. It is past the drive's cache when this
    /// returns: the note may be written next, and the earlier bytes are kept here.
    pub fn put_proposal(&self, p: &Proposal) -> Result<()> {
        self.durably(|tx| write_proposal(tx, p))
    }

    /// Takes the proposal from the status and revision `from` has to `to` and puts the
    /// person's decision on record, both or neither. False when it is no longer as `from`.
    pub fn claim_proposal(
        &self,
        from: &Proposal,
        to: ProposalStatus,
        by: AnsweredBy,
        at_ms: u64,
    ) -> Result<bool> {
        self.durably(|tx| {
            let claimed = tx.execute(
                "UPDATE note_proposals SET status = ?4, changed_at = ?5 \
                 WHERE id = ?1 AND status = ?2 AND revision = ?3",
                params![
                    from.job.id,
                    from.status.name(),
                    from.revision,
                    to.name(),
                    at_ms
                ],
            )?;
            if claimed == 0 {
                return Ok(false);
            }
            let target = format!("vault:{}", from.job.note.path);
            let row = Approval {
                bot: &from.bot,
                conversation: Some(&from.conversation),
                at_ms,
                kind: Kind::Write,
                target: &target,
                decision: Decision::Allowed,
                scope: ApprovalScope::Once,
                answered_by: by,
            };
            append_approval(tx, row)?;
            Ok(true)
        })
    }

    fn durably<T>(&self, write: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        self.0.pragma_update(None, "fullfsync", true)?;
        let done = self.0.unchecked_transaction().and_then(|tx| {
            let done = write(&tx)?;
            tx.commit()?;
            Ok(done)
        });
        self.0.pragma_update(None, "fullfsync", false)?;
        done
    }

    /// Stores a proposed routine's card, or what became of one, and writes it into every
    /// transcript entry that shows it. `notice` is what the bot is told with the next message
    /// in the conversation it was proposed in. A caller that needs both or neither holds a
    /// transaction.
    pub fn put_routine_card(&self, card: &RoutineCard, notice: Option<&str>) -> Result<()> {
        let written = self.0.execute(
            "INSERT INTO routine_cards(id, bot, conversation, card, notice, at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
             ON CONFLICT(id) DO UPDATE SET card = ?4, notice = ?5 \
             WHERE bot = ?2 AND conversation = ?3",
            params![
                card.id,
                card.bot,
                card.conversation,
                json(card),
                notice,
                card.at_ms
            ],
        )?;
        if written == 0 {
            return Ok(());
        }
        let status = serde_json::to_value(card.status).expect("serializable");
        update_card_entries(
            &self.0,
            &card.bot,
            &card.conversation,
            "routine_card",
            &card.id,
            |entry| {
                entry["status"] = status.clone();
                entry["routineId"] = json!(card.routine_id);
            },
        )
    }

    /// How many proposals that `conversation` shows still wait for the person.
    pub fn waiting_routine_cards(&self, conversation: &str) -> Result<usize> {
        self.0.query_row(
            "SELECT count(*) FROM routine_cards \
             WHERE json_extract(card, '$.status') = 'pending' AND id IN \
             (SELECT json_extract(entry, '$.id') FROM transcript \
             WHERE conversation = ?1 AND json_extract(entry, '$.type') = 'routine_card')",
            [conversation],
            |r| r.get(0),
        )
    }

    /// The card `id` of `bot`.
    pub fn routine_card(&self, bot: &str, id: &str) -> Result<Option<RoutineCard>> {
        self.0
            .query_row(
                "SELECT card FROM routine_cards WHERE bot = ?1 AND id = ?2",
                [bot, id],
                |r| parse(r.get(0)?),
            )
            .optional()
    }

    /// The cards of `bot` that made the routine `routine`.
    pub fn routine_cards_of(&self, bot: &str, routine: &str) -> Result<Vec<RoutineCard>> {
        let mut stmt = self.0.prepare_cached(
            "SELECT card FROM routine_cards WHERE bot = ?1 AND json_extract(card, '$.routineId') = ?2",
        )?;
        stmt.query_map([bot, routine], |r| parse(r.get(0)?))?
            .collect()
    }

    /// What a conversation's bot has not been told of its proposals: the card's id and the line.
    pub fn untold_routine_cards(&self, conversation: &str) -> Result<Vec<(String, String)>> {
        let mut stmt = self.0.prepare_cached(
            "SELECT id, notice FROM routine_cards WHERE conversation = ?1 AND notice IS NOT NULL ORDER BY rowid",
        )?;
        stmt.query_map([conversation], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect()
    }

    pub fn set_routine_cards_told(&self, ids: &[String]) -> Result<()> {
        for id in ids {
            self.0
                .execute("UPDATE routine_cards SET notice = NULL WHERE id = ?1", [id])?;
        }
        Ok(())
    }

    /// Stores an Actionable Brief Card, or what became of one, for the bot it belongs to.
    pub fn put_brief(&self, card: &BriefCard) -> Result<()> {
        let tx = self.0.unchecked_transaction()?;
        write_brief(&tx, card)?;
        tx.commit()
    }

    /// Claims a pending action at the approved revision for dispatch and puts the person's
    /// approval on record, both or neither. `None` when the action is not there to claim.
    pub fn claim_brief(&self, claim: &BriefClaim) -> Result<Option<BriefCard>> {
        let tx = self.0.unchecked_transaction()?;
        let Some(mut card) = self.brief(claim.bot, claim.card)? else {
            return Ok(None);
        };
        let Some(act) = card.actions.iter_mut().find(|a| {
            a.id == claim.action
                && a.status == ActionStatus::Pending
                && a.revision == claim.revision
        }) else {
            return Ok(None);
        };
        act.status = ActionStatus::Executing;
        write_brief(&tx, &card)?;
        let row = Approval {
            bot: claim.bot,
            conversation: Some(&card.conversation),
            at_ms: claim.at_ms,
            kind: claim.kind,
            target: claim.target,
            decision: Decision::Allowed,
            scope: ApprovalScope::Once,
            answered_by: claim.by,
        };
        append_approval(&tx, row)?;
        tx.commit()?;
        Ok(Some(card))
    }

    /// Lists Actionable Brief Cards for `bot`, newest first (capped at 100).
    pub fn list_briefs(&self, bot: &str) -> Result<Vec<BriefCard>> {
        let mut stmt = self.0.prepare_cached(
            "SELECT card FROM brief_cards WHERE bot = ?1 ORDER BY at DESC LIMIT 100",
        )?;
        stmt.query_map([bot], |r| parse(r.get(0)?))?.collect()
    }

    /// Every bot's cards that concern the day from `since_ms` on: proposed or changed in it,
    /// and, however old, each with an action that waits or runs. Newest first, and not cut off.
    pub fn today_briefs(&self, since_ms: u64) -> Result<Vec<BriefCard>> {
        let mut stmt = self.0.prepare_cached(
            "SELECT card FROM brief_cards WHERE at >= ?1 \
             OR json_extract(card, '$.changedAtMs') >= ?1 \
             OR EXISTS (SELECT 1 FROM json_each(card, '$.actions') \
                        WHERE json_extract(value, '$.status') IN ('pending', 'executing')) \
             ORDER BY at DESC, rowid DESC",
        )?;
        stmt.query_map([since_ms], |r| parse(r.get(0)?))?.collect()
    }

    /// Every bot's runs that started or ended since `since_ms`, and those in flight, as
    /// `(bot, routine id, run)`, newest first.
    pub fn runs_since(&self, since_ms: u64) -> Result<Vec<(String, String, RoutineRun)>> {
        let mut stmt = self.0.prepare_cached(
            "SELECT bot, routine, run FROM routine_runs \
             WHERE json_extract(run, '$.atMs') >= ?1 OR json_extract(run, '$.endedAtMs') >= ?1 \
             OR (json_extract(run, '$.outcome') = 'sent' \
                 AND json_extract(run, '$.runId') IS NOT NULL) \
             ORDER BY json_extract(run, '$.atMs') DESC, seq DESC",
        )?;
        stmt.query_map([since_ms], |r| {
            Ok((r.get(0)?, r.get(1)?, parse(r.get(2)?)?))
        })?
        .collect()
    }

    /// What each bot's model requests used and cost since `since_ms`, of the 90 days that are kept.
    pub fn spend_since(&self, since_ms: u64) -> Result<Vec<(String, proto::Tokens, Spent)>> {
        let mut stmt = self.0.prepare_cached(
            "SELECT bot, SUM(input), SUM(cached), SUM(output), COALESCE(SUM(cost), 0), SUM(cost IS NULL) \
             FROM token_events WHERE at >= ?1 GROUP BY bot ORDER BY bot",
        )?;
        stmt.query_map([since_ms], |r| {
            let used = proto::Tokens {
                input: r.get(1)?,
                cached: r.get(2)?,
                output: r.get(3)?,
                ..proto::Tokens::default()
            };
            let spent = Spent {
                micros: r.get(4)?,
                unpriced: r.get(5)?,
            };
            Ok((r.get(0)?, used, spent))
        })?
        .collect()
    }

    /// What the requests from `from_ms` up to `to_ms` used and cost, of `bot` or of every bot, for
    /// each thing they are added up `by`: what cost most first.
    pub fn usage_by(
        &self,
        by: UsageBy,
        bot: Option<&str>,
        from_ms: u64,
        to_ms: u64,
    ) -> Result<Vec<(String, UsageSum)>> {
        let key = match by {
            UsageBy::Bot => "bot".to_owned(),
            UsageBy::Model => "model".to_owned(),
            UsageBy::Start => "substr(source, 1, instr(source || ':', ':') - 1)".to_owned(),
            UsageBy::QuarterHour => {
                format!("CAST(at / {} AS TEXT)", crate::usage::QUARTER_HOUR_MS)
            }
        };
        let mut stmt = self.0.prepare_cached(&format!(
            "SELECT {key} AS what, SUM(input), SUM(cached), SUM(output), COALESCE(SUM(cost), 0), SUM(cost IS NULL) \
             FROM token_events WHERE at >= ?1 AND at < ?2 AND (?3 IS NULL OR bot = ?3) \
             GROUP BY what ORDER BY 5 DESC, SUM(input) + SUM(output) DESC, what"
        ))?;
        stmt.query_map(params![from_ms, to_ms, bot], |r| {
            let sum = UsageSum {
                input: r.get(1)?,
                cached: r.get(2)?,
                output: r.get(3)?,
                spent: Spent {
                    micros: r.get(4)?,
                    unpriced: r.get(5)?,
                },
            };
            Ok((r.get(0)?, sum))
        })?
        .collect()
    }

    /// What `bot`'s model requests cost since `since_ms`.
    pub fn spent(&self, bot: &str, since_ms: u64) -> Result<Spent> {
        let mut stmt = self.0.prepare_cached(
            "SELECT COALESCE(SUM(cost), 0), COALESCE(SUM(cost IS NULL), 0) \
             FROM token_events WHERE bot = ?1 AND at >= ?2",
        )?;
        stmt.query_row(params![bot, since_ms], |r| {
            Ok(Spent {
                micros: r.get(0)?,
                unpriced: r.get(1)?,
            })
        })
    }

    /// Keeps, without its text, something the person is to be told later. `about` is the question
    /// or the routine.
    pub fn hold_notice(&self, held: &HeldNotice, at_ms: u64) -> Result<()> {
        self.0
            .execute(
                "INSERT OR IGNORE INTO held_notices(bot, kind, conversation, about, at) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![held.bot, held.kind, held.conversation, held.about, at_ms],
            )
            .map(drop)
    }

    pub fn holds_notices(&self) -> Result<bool> {
        self.0
            .query_row("SELECT EXISTS(SELECT 1 FROM held_notices)", [], |r| {
                r.get(0)
            })
    }

    /// Takes out the notices that are held, oldest first: each is told at most once. `lost`: only
    /// the runs that ended with the service, else only the others.
    pub fn take_held_notices(&self, lost: bool) -> Result<Vec<(u64, HeldNotice)>> {
        let mut stmt = self.0.prepare_cached(
            "DELETE FROM held_notices WHERE (kind = 'lost') = ?1 \
             RETURNING at, bot, kind, conversation, about",
        )?;
        let mut rows = stmt
            .query_map([lost], |r| {
                let held = HeldNotice {
                    bot: r.get(1)?,
                    kind: r.get(2)?,
                    conversation: r.get(3)?,
                    about: r.get(4)?,
                };
                Ok((r.get::<_, u64>(0)?, held))
            })?
            .collect::<Result<Vec<_>>>()?;
        rows.sort_by_key(|(at, _)| *at);
        Ok(rows)
    }

    /// Fetches a single Brief Card by id for `bot`.
    /// The bot "Add the Study bot" made, while it is there.
    pub fn study_bot(&self) -> Result<Option<String>> {
        self.0
            .query_row("SELECT bot FROM study_bot", [], |r| r.get(0))
            .optional()
    }

    pub fn set_study_bot(&self, bot: &str) -> Result<()> {
        self.0
            .execute("INSERT INTO study_bot(bot) VALUES (?1)", [bot])
            .map(drop)
    }

    pub fn put_study_handoff(&self, h: &StudyHandoff) -> Result<()> {
        self.0
            .execute(
                "INSERT INTO study_handoffs(conversation, bot, source, card, source_name, \
                 card_at, topic, path, at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    h.conversation,
                    h.bot,
                    h.source,
                    h.card,
                    h.source_name,
                    h.card_at as i64,
                    h.topic,
                    h.path,
                    h.at as i64
                ],
            )
            .map(drop)
    }

    /// What `conversation` was started from, if it is a study.
    pub fn study_handoff(&self, conversation: &str) -> Result<Option<StudyHandoff>> {
        self.0
            .query_row(
                "SELECT conversation, bot, source, card, source_name, card_at, topic, path, at \
                 FROM study_handoffs WHERE conversation = ?1",
                [conversation],
                |r| {
                    Ok(StudyHandoff {
                        conversation: r.get(0)?,
                        bot: r.get(1)?,
                        source: r.get(2)?,
                        card: r.get(3)?,
                        source_name: r.get(4)?,
                        card_at: r.get::<_, i64>(5)? as u64,
                        topic: r.get(6)?,
                        path: r.get(7)?,
                        at: r.get::<_, i64>(8)? as u64,
                    })
                },
            )
            .optional()
    }

    /// The study of `source`'s card `card`: its bot and conversation.
    pub fn study_conversation(&self, source: &str, card: &str) -> Result<Option<(String, String)>> {
        self.0
            .query_row(
                "SELECT bot, conversation FROM study_handoffs WHERE source = ?1 AND card = ?2 \
                 ORDER BY rowid LIMIT 1",
                [source, card],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
    }

    /// The calls in `conversation` of tools whose name starts with `prefix`: how many, and how
    /// many came back without an error.
    pub fn tool_calls(&self, conversation: &str, prefix: &str) -> Result<(usize, usize)> {
        let mut stmt = self.0.prepare(
            "SELECT entry FROM transcript WHERE conversation = ?1 \
             AND json_extract(entry, '$.type') IN ('tool_start', 'tool_end') ORDER BY seq",
        )?;
        let entries = stmt.query_map([conversation], |r| parse::<serde_json::Value>(r.get(0)?))?;
        // A model server may give a later call the id of an earlier one, so an end belongs to
        // the start of that id before it, and to no other.
        let mut open = HashSet::new();
        let (mut asked, mut answered) = (0, 0);
        for entry in entries {
            let entry = entry?;
            let call = entry["call"].as_str().unwrap_or_default().to_owned();
            if entry["type"] == "tool_start" {
                if entry["tool"]
                    .as_str()
                    .is_some_and(|t| t.starts_with(prefix))
                {
                    asked += 1;
                    open.insert(call);
                } else {
                    open.remove(&call);
                }
            } else if open.remove(&call) && entry["isError"] == false {
                answered += 1;
            }
        }
        Ok((asked, answered))
    }

    pub fn brief(&self, bot: &str, id: &str) -> Result<Option<BriefCard>> {
        self.0
            .query_row(
                "SELECT card FROM brief_cards WHERE bot = ?1 AND id = ?2",
                [bot, id],
                |r| parse(r.get(0)?),
            )
            .optional()
    }

    /// Notification policy (`approvals_only` + quiet hours `22:00-08:00` by default).
    pub fn notification_policy(&self) -> Result<crate::notify::Policy> {
        let row: Option<(String, String, String, i64, String)> = self
            .0
            .query_row(
                "SELECT level, quiet_start, quiet_end, snooze_until_ms, done FROM notification_prefs WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;
        Ok(match row {
            Some((level, quiet_start, quiet_end, snooze_until_ms, done)) => crate::notify::Policy {
                level: crate::notify::NotificationLevel::parse(&level).unwrap_or_default(),
                quiet_start,
                quiet_end,
                snooze_until_ms: u64::try_from(snooze_until_ms).unwrap_or(0),
                done: crate::notify::TellDone::parse(&done).unwrap_or_default(),
            },
            None => crate::notify::Policy::default(),
        })
    }

    pub fn set_notification_policy(&self, policy: &crate::notify::Policy) -> Result<()> {
        let snooze = i64::try_from(policy.snooze_until_ms).unwrap_or(i64::MAX);
        self.0
            .execute(
                "INSERT INTO notification_prefs(id, level, quiet_start, quiet_end, snooze_until_ms, done) VALUES (1, ?1, ?2, ?3, ?4, ?5) \
                 ON CONFLICT(id) DO UPDATE SET level = ?1, quiet_start = ?2, quiet_end = ?3, snooze_until_ms = ?4, done = ?5",
                params![
                    policy.level.as_str(),
                    policy.quiet_start,
                    policy.quiet_end,
                    snooze,
                    policy.done.as_str(),
                ],
            )
            .map(drop)
    }

    /// What the conversations of `bot` have of `query`. Nothing is changed.
    pub fn find_said(&self, bot: &str, query: &str) -> Result<Said> {
        let query = query.trim();
        let mut said = Said::default();
        if query.is_empty() {
            return Ok(said);
        }
        let mut stmt = self.0.prepare(
            "SELECT t.conversation, t.seq, t.entry FROM transcript t \
             JOIN conversations c ON c.id = t.conversation \
             WHERE c.bot = ?1 ORDER BY t.conversation, t.seq",
        )?;
        let mut rows = stmt.query([bot])?;
        let mut run = Run::default();
        let mut shown = HashSet::new();
        while let Some(row) = rows.next()? {
            let (conversation, seq): (String, i64) = (row.get(0)?, row.get(1)?);
            let mut entry: Value = parse(row.get(2)?)?;
            if conversation != run.conversation {
                run.end(query, &mut said);
                run.conversation = conversation;
            }
            let kind = entry["type"].as_str().unwrap_or_default().to_owned();
            if matches!(kind.as_str(), "brief_card" | "routine_card")
                && let Some(card) = entry["id"].as_str()
            {
                shown.insert((kind.clone(), card.to_owned()));
            }
            if matches!(kind.as_str(), "text" | "thinking") {
                if kind != run.kind {
                    run.end(query, &mut said);
                    run.kind = kind;
                }
                run.pieces.push((seq, entry));
                continue;
            }
            // As in `index_conversation_search`.
            if matches!(kind.as_str(), "prompt" | "tool_start")
                || (kind == "turn_end" && entry["reason"] != "done")
            {
                run.end(query, &mut said);
            }
            let found = take_out(&kind, &mut entry, query);
            if found > 0 {
                said.add(&run.conversation, seq, found);
                said.changes.push((seq, entry.to_string()));
            }
        }
        run.end(query, &mut said);
        for (table, kind) in [
            ("brief_cards", "brief_card"),
            ("routine_cards", "routine_card"),
        ] {
            let mut stmt =
                (self.0).prepare(&format!("SELECT id, card FROM {table} WHERE bot = ?1"))?;
            let mut rows = stmt.query([bot])?;
            while let Some(row) = rows.next()? {
                let id: String = row.get(0)?;
                let mut card: Value = parse(row.get(1)?)?;
                if take_out(kind, &mut card, query) > 0
                    && !shown.contains(&(kind.to_owned(), id.clone()))
                {
                    said.cards.push(id);
                }
            }
        }
        Ok(said)
    }

    /// Takes `query` out of what [`Store::find_said`] found, the search index and the cards those
    /// entries show, all or nothing. Every entry keeps its type and its place. Gives the Brief
    /// cards that changed: an action of one has a new revision, so what was shown of it before
    /// cannot be approved.
    pub fn forget_said(&self, bot: &str, query: &str, said: &Said) -> Result<Vec<BriefCard>> {
        let query = query.trim();
        let tx = self.0.unchecked_transaction()?;
        for (seq, entry) in &said.changes {
            tx.execute(
                "UPDATE transcript SET entry = ?1 WHERE seq = ?2",
                params![entry, seq],
            )?;
            // A kept reply that lost words is not kept any more. Its mark is on its first piece,
            // which may not be one that had them. The search index is made anew below.
            tx.execute(
                "DELETE FROM kept_replies WHERE seq = (SELECT max(s.seq) FROM search_items s \
                 JOIN transcript t ON t.seq = ?1 WHERE s.conversation = t.conversation \
                 AND s.kind = 'reply' AND s.seq <= ?1 AND json_extract(t.entry, '$.type') = 'text')",
                [seq],
            )?;
        }
        let mut briefs = Vec::new();
        for (table, kind) in [
            ("brief_cards", "brief_card"),
            ("routine_cards", "routine_card"),
        ] {
            let cards: Vec<(String, Value)> = {
                let mut stmt =
                    tx.prepare(&format!("SELECT id, card FROM {table} WHERE bot = ?1"))?;
                stmt.query_map([bot], |r| Ok((r.get(0)?, parse(r.get(1)?)?)))?
                    .collect::<Result<_>>()?
            };
            for (id, mut card) in cards {
                let before = card["actions"].as_array().cloned().unwrap_or_default();
                if take_out(kind, &mut card, query) == 0 {
                    continue;
                }
                let actions = card.get_mut("actions").and_then(Value::as_array_mut);
                for (action, was) in actions.into_iter().flatten().zip(&before) {
                    if action != was {
                        action["revision"] = json!(was["revision"].as_u64().unwrap_or(1) + 1);
                    }
                }
                let text = card.to_string();
                tx.execute(
                    &format!("UPDATE {table} SET card = ?1 WHERE id = ?2"),
                    params![text, id],
                )?;
                if kind == "brief_card" {
                    let card: BriefCard = parse(text)?;
                    update_brief_entries(&tx, &card, |entry| {
                        entry["actions"] = json!(card.actions);
                    })?;
                    briefs.push(card);
                }
            }
        }
        for conversation in &said.conversations {
            if !self.ephemeral(conversation)? {
                index_conversation_search(&tx, conversation)?;
            }
        }
        tx.commit()?;
        Ok(briefs)
    }

    /// The tool rounds a turn of `bot` may take; `None`: the default.
    pub fn step_limit(&self, bot: &str) -> Result<Option<u32>> {
        self.0
            .query_row("SELECT steps FROM step_limits WHERE bot = ?1", [bot], |r| {
                r.get(0)
            })
            .optional()
    }

    pub fn set_step_limit(&self, bot: &str, steps: u32) -> Result<()> {
        self.0
            .execute(
                "INSERT INTO step_limits(bot, steps) VALUES (?1, ?2) \
                 ON CONFLICT(bot) DO UPDATE SET steps = ?2",
                params![bot, steps],
            )
            .map(drop)
    }

    /// The switch of `bot` for the web search of `searcher`: the provider's is on unless turned
    /// off, Bate's own is off until the person turned it on.
    pub fn web_search(&self, bot: &str, searcher: Searcher) -> Result<bool> {
        let row: Option<(bool, bool)> = self
            .0
            .query_row(
                "SELECT enabled, own FROM web_search WHERE bot = ?1",
                [bot],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let (provider, own) = row.unwrap_or((true, false));
        Ok(match searcher {
            Searcher::Bate => own,
            Searcher::Provider | Searcher::Nobody => provider,
        })
    }

    pub fn set_web_search(&self, bot: &str, searcher: Searcher, on: bool) -> Result<()> {
        let sql = match searcher {
            Searcher::Bate => {
                "INSERT INTO web_search(bot, enabled, own) VALUES (?1, 1, ?2) \
                 ON CONFLICT(bot) DO UPDATE SET own = ?2"
            }
            Searcher::Provider | Searcher::Nobody => {
                "INSERT INTO web_search(bot, enabled) VALUES (?1, ?2) \
                 ON CONFLICT(bot) DO UPDATE SET enabled = ?2"
            }
        };
        self.0.execute(sql, params![bot, on]).map(drop)
    }

    /// Whether `bot` may make pictures, where something can; on unless turned off.
    pub fn make_pictures(&self, bot: &str) -> Result<bool> {
        let row = self
            .0
            .query_row(
                "SELECT enabled FROM make_pictures WHERE bot = ?1",
                [bot],
                |r| r.get(0),
            )
            .optional()?;
        Ok(row.unwrap_or(true))
    }

    pub fn set_make_pictures(&self, bot: &str, enabled: bool) -> Result<()> {
        self.0
            .execute(
                "INSERT INTO make_pictures(bot, enabled) VALUES (?1, ?2) \
                 ON CONFLICT(bot) DO UPDATE SET enabled = ?2",
                params![bot, enabled],
            )
            .map(drop)
    }

    /// What checks the bot's answers; off unless chosen.
    pub fn check(&self, bot: &str) -> Result<CheckWith> {
        let row: Option<(String, String)> = self
            .0
            .query_row(
                "SELECT kind, with_what FROM checks WHERE bot = ?1",
                [bot],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        Ok(match row {
            Some((kind, with)) => match kind.as_str() {
                "own" => CheckWith::Own,
                "model" => CheckWith::Model(with),
                "bot" => CheckWith::Bot(with),
                _ => CheckWith::Off,
            },
            None => CheckWith::Off,
        })
    }

    pub fn set_check(&self, bot: &str, with: &CheckWith) -> Result<()> {
        let (kind, what) = match with {
            CheckWith::Off => ("off", ""),
            CheckWith::Own => ("own", ""),
            CheckWith::Model(m) => ("model", m.as_str()),
            CheckWith::Bot(b) => ("bot", b.as_str()),
        };
        self.0
            .execute(
                "INSERT INTO checks(bot, kind, with_what) VALUES (?1, ?2, ?3) \
                 ON CONFLICT(bot) DO UPDATE SET kind = ?2, with_what = ?3",
                params![bot, kind, what],
            )
            .map(drop)
    }

    /// Whether the bot is paused (see Pause in PROTOCOL.md).
    pub fn paused(&self, bot: &str) -> Result<bool> {
        self.0
            .query_row("SELECT 1 FROM paused WHERE bot = ?1", [bot], |_| Ok(()))
            .optional()
            .map(|row| row.is_some())
    }

    pub fn set_paused(&self, bot: &str, paused: bool) -> Result<()> {
        let sql = match paused {
            true => "INSERT OR IGNORE INTO paused(bot) VALUES (?1)",
            false => "DELETE FROM paused WHERE bot = ?1",
        };
        self.0.execute(sql, [bot]).map(drop)
    }

    /// `None` when `bot` is not paused; else whether Pause all paused it.
    pub fn paused_by_all(&self, bot: &str) -> Result<Option<bool>> {
        self.0
            .query_row("SELECT by_all FROM paused WHERE bot = ?1", [bot], |r| {
                r.get(0)
            })
            .optional()
    }

    /// Records whether Pause all paused `bot`, which is paused.
    pub fn set_paused_by_all(&self, bot: &str, by_all: bool) -> Result<()> {
        self.0
            .execute(
                "UPDATE paused SET by_all = ?2 WHERE bot = ?1",
                params![bot, by_all],
            )
            .map(drop)
    }

    /// Adds one answered model request to what `bot` used on `day` (`YYYY-MM-DD`, local) in
    /// `conversation`. A request the server reported nothing for adds to `unreported`.
    pub fn add_usage(
        &self,
        bot: &str,
        day: &str,
        conversation: &str,
        reported: bool,
        used: proto::Tokens,
    ) -> Result<()> {
        self.0
            .execute(
                "INSERT INTO usage(bot, day, conversation, input, cached, output, unreported) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) \
                 ON CONFLICT(bot, day, conversation) DO UPDATE SET input = input + ?4, \
                 cached = cached + ?5, output = output + ?6, unreported = unreported + ?7",
                params![
                    bot,
                    day,
                    conversation,
                    used.input,
                    used.cached,
                    used.output,
                    u64::from(!reported)
                ],
            )
            .map(drop)
    }

    /// What `bot` used from `first` to `last` (days, inclusive), and how many requests of those
    /// days the server reported nothing for. Without `conversation`, in all conversations.
    pub fn usage(
        &self,
        bot: &str,
        first: &str,
        last: &str,
        conversation: Option<&str>,
    ) -> Result<(proto::Tokens, u64)> {
        self.0.query_row(
            "SELECT COALESCE(SUM(input), 0), COALESCE(SUM(cached), 0), COALESCE(SUM(output), 0), \
             COALESCE(SUM(unreported), 0) FROM usage \
             WHERE bot = ?1 AND day >= ?2 AND day <= ?3 AND (?4 IS NULL OR conversation = ?4)",
            params![bot, first, last, conversation],
            |r| {
                let used = proto::Tokens {
                    input: r.get(0)?,
                    cached: r.get(1)?,
                    cache_write: 0,
                    output: r.get(2)?,
                };
                Ok((used, r.get(3)?))
            },
        )
    }

    /// Records one attributed model-call usage delta in `token_events`, with what it `cost` in
    /// millionths of a dollar (`None`: not known), and prunes events for
    /// `bot` older than `TOKEN_EVENTS_RETENTION_MS` (90 days).
    pub fn add_token_event(
        &self,
        bot: &str,
        source: &str,
        model: &str,
        used: proto::Tokens,
        cost: Option<u64>,
        at_ms: u64,
    ) -> Result<()> {
        self.0.execute(
            "INSERT INTO token_events(bot, source, model, input, cached, output, at, cost) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                bot,
                source,
                model,
                used.input,
                used.cached,
                used.output,
                at_ms,
                cost
            ],
        )?;
        if let Some(cutoff) = at_ms.checked_sub(TOKEN_EVENTS_RETENTION_MS) {
            self.0.execute(
                "DELETE FROM token_events WHERE bot = ?1 AND at < ?2",
                params![bot, cutoff],
            )?;
        }
        Ok(())
    }

    /// Deletes all `token_events` rows older than `cutoff_ms` across all bots.
    pub fn prune_token_events(&self, cutoff_ms: u64) -> Result<usize> {
        self.0
            .execute("DELETE FROM token_events WHERE at < ?1", params![cutoff_ms])
    }

    /// Per-source and per-model token usage totals for `bot` from `since_ms` onward, ordered by
    /// total (`input + output`) descending, then key ascending.
    pub fn token_breakdown(
        &self,
        bot: &str,
        since_ms: u64,
    ) -> Result<(Vec<TokenBreakdownRow>, Vec<TokenBreakdownRow>)> {
        let mut by_source_stmt = self.0.prepare_cached(
            "SELECT source, COALESCE(SUM(input), 0), COALESCE(SUM(cached), 0), COALESCE(SUM(output), 0) \
             FROM token_events \
             WHERE bot = ?1 AND at >= ?2 AND input + output > 0 \
             GROUP BY source \
             ORDER BY (SUM(input) + SUM(output)) DESC, source ASC",
        )?;
        let by_source = by_source_stmt
            .query_map(params![bot, since_ms], |r| {
                Ok(TokenBreakdownRow {
                    key: r.get(0)?,
                    input: r.get(1)?,
                    cached: r.get(2)?,
                    output: r.get(3)?,
                })
            })?
            .collect::<Result<Vec<_>>>()?;

        let mut by_model_stmt = self.0.prepare_cached(
            "SELECT model, COALESCE(SUM(input), 0), COALESCE(SUM(cached), 0), COALESCE(SUM(output), 0) \
             FROM token_events \
             WHERE bot = ?1 AND at >= ?2 AND input + output > 0 \
             GROUP BY model \
             ORDER BY (SUM(input) + SUM(output)) DESC, model ASC",
        )?;
        let by_model = by_model_stmt
            .query_map(params![bot, since_ms], |r| {
                Ok(TokenBreakdownRow {
                    key: r.get(0)?,
                    input: r.get(1)?,
                    cached: r.get(2)?,
                    output: r.get(3)?,
                })
            })?
            .collect::<Result<Vec<_>>>()?;

        Ok((by_source, by_model))
    }

    /// The token and daily spend limit of `bot`; a bot costs at most $2.00 a day unless that is changed.
    pub fn token_limit(&self, bot: &str) -> Result<TokenLimit> {
        let row = self
            .0
            .query_row(
                "SELECT day, month, everything, daily_spend_cents, handover FROM token_limits WHERE bot = ?1",
                [bot],
                |r| {
                    Ok(TokenLimit {
                        day: r.get(0)?,
                        month: r.get(1)?,
                        everything: r.get(2)?,
                        daily_spend_cents: r.get(3)?,
                        handover: r.get(4)?,
                    })
                },
            )
            .optional()?;
        Ok(row.unwrap_or_default())
    }

    pub fn set_token_limit(&self, bot: &str, limit: &TokenLimit) -> Result<()> {
        self.0
            .execute(
                "INSERT INTO token_limits(bot, day, month, everything, daily_spend_cents, handover) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
                 ON CONFLICT(bot) DO UPDATE SET day = ?2, month = ?3, everything = ?4, daily_spend_cents = ?5, handover = ?6",
                params![
                    bot,
                    limit.day,
                    limit.month,
                    limit.everything,
                    limit.daily_spend_cents,
                    limit.handover
                ],
            )
            .map(drop)
    }

    /// The model server URL and optional API key configured in the service.
    pub fn provider(&self) -> Result<Option<(String, Option<String>)>> {
        let row: Option<(String, Option<String>)> = self
            .0
            .query_row("SELECT url, key FROM providers WHERE id = 1", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?;
        row.map(|(url, legacy)| {
            let key = secret(PROVIDER_KEY, legacy.unwrap_or_default())?;
            Ok((url, Some(key).filter(|k| !k.is_empty())))
        })
        .transpose()
    }

    /// The saved model server's URL, without a look at its key.
    pub fn provider_url(&self) -> Result<Option<String>> {
        self.0
            .query_row("SELECT url FROM providers WHERE id = 1", [], |r| r.get(0))
            .optional()
    }

    /// The provider the models chosen for bots belong to (`Some(None)`: none), or `None` when
    /// that was never kept.
    pub fn models_provider(&self) -> Result<Option<Option<String>>> {
        let provider = self
            .0
            .query_row(
                "SELECT provider FROM models_provider WHERE id = 1",
                [],
                |r| r.get::<_, String>(0),
            )
            .optional()?;
        Ok(provider.map(|p| Some(p).filter(|p| !p.is_empty())))
    }

    pub fn set_models_provider(&self, provider: Option<&str>) -> Result<()> {
        self.0
            .execute(
                "INSERT INTO models_provider(id, provider) VALUES (1, ?1) \
                 ON CONFLICT(id) DO UPDATE SET provider = ?1",
                [provider.unwrap_or_default()],
            )
            .map(drop)
    }

    /// The ids of the bots that lost a model and no person has been seen to know.
    pub fn unseen_model_resets(&self) -> Result<Vec<String>> {
        let unseen: Option<String> = self
            .0
            .query_row("SELECT unseen FROM models_provider WHERE id = 1", [], |r| {
                r.get(0)
            })
            .optional()?;
        Ok(unseen
            .and_then(|list| serde_json::from_str(&list).ok())
            .unwrap_or_default())
    }

    pub fn set_unseen_model_resets(&self, bots: &[String]) -> Result<()> {
        let list = serde_json::to_string(bots).expect("strings serialize");
        self.0
            .execute(
                "UPDATE models_provider SET unseen = ?1 WHERE id = 1",
                [list],
            )
            .map(drop)
    }

    pub fn set_provider(&self, url: &str, key: Option<&str>) -> Result<()> {
        let write = |key: Option<&str>| {
            self.0
                .execute(
                    "INSERT INTO providers (id, url, key) VALUES (1, ?1, ?2) ON CONFLICT(id) DO UPDATE SET url = ?1, key = ?2",
                    params![url, key],
                )
                .map(drop)
        };
        // A key for another address waits in the row, beside it: in the Keychain first, a stop
        // before the row is written would have it sent to the old address.
        let moves = key.is_some() && self.provider_url()?.is_some_and(|old| old != url);
        if moves {
            write(key)?;
        }
        write(keep(PROVIDER_KEY, key.unwrap_or_default())?.as_deref())?;
        if moves {
            // The old page must not linger in the write-ahead log.
            let _ = self
                .0
                .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
        }
        Ok(())
    }

    /// The model a bot with none takes from the model server, if one was chosen.
    pub fn provider_model(&self) -> Result<Option<String>> {
        let model = self
            .0
            .query_row("SELECT model FROM providers WHERE id = 1", [], |r| {
                r.get::<_, Option<String>>(0)
            })
            .optional()?;
        Ok(model.flatten())
    }

    pub fn set_provider_model(&self, model: Option<&str>) -> Result<()> {
        self.0
            .execute("UPDATE providers SET model = ?1 WHERE id = 1", [model])
            .map(drop)
    }

    /// The model that makes pictures on the model server, if one was named.
    pub fn provider_picture_model(&self) -> Result<Option<String>> {
        let model = self
            .0
            .query_row(
                "SELECT picture_model FROM providers WHERE id = 1",
                [],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()?;
        Ok(model.flatten())
    }

    pub fn set_provider_picture_model(&self, model: Option<&str>) -> Result<()> {
        self.0
            .execute(
                "UPDATE providers SET picture_model = ?1 WHERE id = 1",
                [model],
            )
            .map(drop)
    }

    /// As `set_provider_picture_model`, for the named provider profile `id`.
    pub fn set_profile_picture_model(&self, id: &str, model: Option<&str>) -> Result<()> {
        self.0
            .execute(
                "UPDATE provider_profiles SET picture_model = ?2 WHERE id = ?1",
                params![id, model],
            )
            .map(drop)
    }

    /// All configured named provider profiles, ordered by creation time then id.
    /// Never touches the Keychain or returns raw API keys.
    pub fn provider_profiles(&self) -> Result<Vec<ProviderProfile>> {
        let mut stmt = self.0.prepare_cached(
            "SELECT id, name, url, default_model, has_key, picture_model FROM provider_profiles ORDER BY created_at, id",
        )?;
        stmt.query_map([], |r| {
            Ok(ProviderProfile {
                id: r.get(0)?,
                name: r.get(1)?,
                url: r.get(2)?,
                default_model: r.get(3)?,
                has_key: r.get(4)?,
                picture_model: r.get(5)?,
            })
        })?
        .collect()
    }

    /// One named provider profile by id, without touching the Keychain.
    pub fn provider_profile(&self, id: &str) -> Result<Option<ProviderProfile>> {
        self.0
            .query_row(
                "SELECT id, name, url, default_model, has_key, picture_model FROM provider_profiles WHERE id = ?1",
                [id],
                |r| {
                    Ok(ProviderProfile {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        url: r.get(2)?,
                        default_model: r.get(3)?,
                        has_key: r.get(4)?,
                        picture_model: r.get(5)?,
                    })
                },
            )
            .optional()
    }

    /// The API key of a named provider profile from the Keychain (`provider:<id>`).
    pub fn provider_profile_key(&self, id: &str) -> Result<Option<String>> {
        kc(keychain::get(&keychain::provider_profile_account(id)))
            .map(|k| k.filter(|s| !s.is_empty()))
    }

    /// Creates or updates a named provider profile.
    /// When `api_key` is `Some("")`, removes the Keychain item and sets `has_key = false`.
    /// When `api_key` is `Some(k)`, stores `k` solely in the Keychain (`provider:<id>`) and sets
    /// `has_key = true`. When `api_key` is `None`, leaves the Keychain and existing `has_key`
    /// untouched (defaulting to `false` on insert).
    pub fn set_provider_profile(
        &self,
        id: &str,
        name: &str,
        url: &str,
        default_model: Option<&str>,
        api_key: Option<&str>,
        now: u64,
    ) -> Result<()> {
        match api_key {
            Some(key) => {
                let account = keychain::provider_profile_account(id);
                let has_key = if key.is_empty() {
                    kc(keychain::delete(&account))?;
                    false
                } else {
                    // No key is read while the row says there is none: a stop between the two
                    // does not give the new key to the old address.
                    let had = self.provider_profile(id)?.is_some_and(|p| p.has_key);
                    let mark = |has_key: bool| {
                        self.0.execute(
                            "UPDATE provider_profiles SET has_key = ?2 WHERE id = ?1",
                            params![id, has_key],
                        )
                    };
                    if had {
                        mark(false)?;
                    }
                    if let Err(e) = keychain::put(&account, key) {
                        if had {
                            mark(true)?;
                        }
                        return kc(Err(e));
                    }
                    true
                };
                self.0
                    .execute(
                        "INSERT INTO provider_profiles(id, name, url, default_model, has_key, created_at) \
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
                         ON CONFLICT(id) DO UPDATE SET name = ?2, url = ?3, default_model = ?4, has_key = ?5",
                        params![id, name, url, default_model, has_key, now],
                    )
                    .map(drop)
            }
            None => {
                // The saved key is for the server it was given for, as the model server's is. The
                // row lets go of it in the write that moves the address.
                let server = crate::core::host_of;
                let moved = self
                    .provider_profile(id)?
                    .is_some_and(|old| server(&old.url) != server(url));
                self.0.execute(
                    "INSERT INTO provider_profiles(id, name, url, default_model, has_key, created_at) \
                     VALUES (?1, ?2, ?3, ?4, 0, ?5) \
                     ON CONFLICT(id) DO UPDATE SET name = ?2, url = ?3, default_model = ?4, \
                     has_key = has_key AND NOT ?6",
                    params![id, name, url, default_model, now, moved],
                )?;
                if moved {
                    // Nothing reads it any more; one that stays is written over by the next.
                    let _ = keychain::delete(&keychain::provider_profile_account(id));
                }
                Ok(())
            }
        }
    }

    /// Removes a named provider profile and its Keychain item (`provider:<id>`).
    /// Returns `false` when no such profile exists.
    pub fn delete_provider_profile(&self, id: &str) -> Result<bool> {
        let has_key: Option<bool> = self
            .0
            .query_row(
                "SELECT has_key FROM provider_profiles WHERE id = ?1",
                [id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(has_key) = has_key else {
            return Ok(false);
        };
        if has_key {
            kc(keychain::delete(&keychain::provider_profile_account(id)))?;
        }
        self.0
            .execute("DELETE FROM provider_profiles WHERE id = ?1", [id])?;
        Ok(true)
    }

    /// The named provider profile id assigned to `bot`, if any.
    pub fn bot_provider(&self, bot: &str) -> Result<Option<String>> {
        self.0
            .query_row(
                "SELECT provider_id FROM bot_providers WHERE bot = ?1",
                [bot],
                |r| r.get(0),
            )
            .optional()
    }

    /// Assigns `bot` to a named provider profile.
    pub fn set_bot_provider(&self, bot: &str, provider_id: &str) -> Result<()> {
        self.0
            .execute(
                "INSERT INTO bot_providers(bot, provider_id) VALUES (?1, ?2) \
                 ON CONFLICT(bot) DO UPDATE SET provider_id = ?2",
                [bot, provider_id],
            )
            .map(drop)
    }

    /// Clears any named provider profile binding for `bot` so it falls back to the global provider.
    pub fn clear_bot_provider(&self, bot: &str) -> Result<()> {
        self.0
            .execute("DELETE FROM bot_providers WHERE bot = ?1", [bot])
            .map(drop)
    }

    /// The Shortcuts folder the person limited list and run to; `None`: every shortcut.
    pub fn shortcuts_folder(&self) -> Result<Option<String>> {
        Ok(self
            .0
            .query_row(
                "SELECT folder FROM shortcuts_folder WHERE id = 1",
                [],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .filter(|f| !f.is_empty()))
    }

    pub fn set_shortcuts_folder(&self, folder: Option<&str>) -> Result<()> {
        self.0
            .execute(
                "INSERT INTO shortcuts_folder (id, folder) VALUES (1, ?1) ON CONFLICT(id) DO UPDATE SET folder = ?1",
                [folder.unwrap_or_default()],
            )
            .map(drop)
    }

    /// What the person set for Quick Ask; everything off until they do.
    /// What the person wrote about themselves for every bot; empty until they do.
    pub fn about_you(&self) -> Result<String> {
        let row = (self.0)
            .query_row("SELECT text FROM about_you WHERE id = 1", [], |r| r.get(0))
            .optional()?;
        Ok(row.unwrap_or_default())
    }

    pub fn set_about_you(&self, text: &str) -> Result<()> {
        self.0
            .execute(
                "INSERT INTO about_you (id, text) VALUES (1, ?1) ON CONFLICT(id) DO UPDATE SET text = ?1",
                [text],
            )
            .map(drop)
    }

    /// The prompts the person saved, by name.
    pub fn saved_prompts(&self) -> Result<Vec<SavedPrompt>> {
        let mut query = (self.0).prepare("SELECT name, text FROM saved_prompts ORDER BY name")?;
        let rows = query.query_map([], |r| {
            Ok(SavedPrompt {
                name: r.get(0)?,
                text: r.get(1)?,
            })
        })?;
        rows.collect()
    }

    /// Keeps `prompt`, in the place of the one named `was`.
    pub fn save_prompt(&self, prompt: &SavedPrompt, was: Option<&str>) -> Result<()> {
        let tx = self.0.unchecked_transaction()?;
        if let Some(was) = was {
            tx.execute("DELETE FROM saved_prompts WHERE name = ?1", [was])?;
        }
        tx.execute(
            "INSERT INTO saved_prompts(name, text) VALUES (?1, ?2)",
            [&prompt.name, &prompt.text],
        )?;
        tx.commit()
    }

    /// Whether there was one of that name.
    pub fn delete_prompt(&self, name: &str) -> Result<bool> {
        let gone = (self.0).execute("DELETE FROM saved_prompts WHERE name = ?1", [name])?;
        Ok(gone > 0)
    }

    pub fn quick_ask(&self) -> Result<proto::quick::Settings> {
        let row = self
            .0
            .query_row(
                "SELECT shortcut, selection, screenshot FROM quick_ask WHERE id = 1",
                [],
                |r| {
                    Ok(proto::quick::Settings {
                        shortcut: Some(r.get::<_, String>(0)?).filter(|s| !s.is_empty()),
                        selection: r.get(1)?,
                        screenshot: r.get(2)?,
                    })
                },
            )
            .optional()?;
        Ok(row.unwrap_or_default())
    }

    pub fn set_quick_ask(&self, quick: &proto::quick::Settings) -> Result<()> {
        self.0
            .execute(
                "INSERT INTO quick_ask (id, shortcut, selection, screenshot) VALUES (1, ?1, ?2, ?3) ON CONFLICT(id) DO UPDATE SET shortcut = ?1, selection = ?2, screenshot = ?3",
                params![
                    quick.shortcut.as_deref().unwrap_or_default(),
                    quick.selection,
                    quick.screenshot
                ],
            )
            .map(drop)
    }

    /// Every bot's channels, as `(bot, kind, token)`.
    pub fn channels(&self) -> Result<Vec<(String, String, String)>> {
        let mut stmt = self
            .0
            .prepare_cached("SELECT bot, kind, token FROM channels")?;
        let rows: Vec<(String, String, String)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<_>>()?;
        rows.into_iter()
            .map(|(bot, kind, legacy)| {
                let token = secret(&channel_account(&bot, &kind), legacy)?;
                Ok((bot, kind, token))
            })
            .collect()
    }

    /// Every bot's channels, as `(bot, kind)`, without their tokens.
    pub fn channel_keys(&self) -> Result<Vec<(String, String)>> {
        let mut stmt = self.0.prepare_cached("SELECT bot, kind FROM channels")?;
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect()
    }

    /// Notes whether messages of `chat` wait for the bot to be free. The messages are only in
    /// memory: this is what lets a restarted service say that they are gone.
    pub fn set_chat_waiting(&self, bot: &str, kind: &str, chat: &str, waiting: bool) -> Result<()> {
        let sql = if waiting {
            "INSERT OR IGNORE INTO queued_chats(bot, kind, chat) VALUES (?1, ?2, ?3)"
        } else {
            "DELETE FROM queued_chats WHERE bot = ?1 AND kind = ?2 AND chat = ?3"
        };
        self.0.execute(sql, [bot, kind, chat])?;
        Ok(())
    }

    /// The chats, as `(bot, kind, chat)`, whose messages still waited when the service stopped.
    /// Each is given once.
    pub fn take_waiting_chats(&self) -> Result<Vec<(String, String, String)>> {
        let mut stmt = self
            .0
            .prepare("DELETE FROM queued_chats RETURNING bot, kind, chat")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        rows.collect()
    }

    pub fn channel(&self, bot: &str, kind: &str) -> Result<Option<String>> {
        let legacy: Option<String> = self
            .0
            .query_row(
                "SELECT token FROM channels WHERE bot = ?1 AND kind = ?2",
                [bot, kind],
                |r| r.get(0),
            )
            .optional()?;
        legacy
            .map(|legacy| secret(&channel_account(bot, kind), legacy))
            .transpose()
    }

    pub fn channel_allow_groups(&self, bot: &str, kind: &str) -> Result<bool> {
        let flag: Option<i64> = self
            .0
            .query_row(
                "SELECT allow_groups FROM channels WHERE bot = ?1 AND kind = ?2",
                [bot, kind],
                |r| r.get(0),
            )
            .optional()?;
        Ok(flag.is_some_and(|v| v != 0))
    }

    pub fn set_channel(
        &self,
        bot: &str,
        kind: &str,
        token: &str,
        allow_groups: Option<bool>,
    ) -> Result<()> {
        let kept = keep(&channel_account(bot, kind), token)?;
        let resolved = match allow_groups {
            Some(v) => v,
            None => self.channel_allow_groups(bot, kind)?,
        };
        self.0
            .execute(
                "INSERT OR REPLACE INTO channels(bot, kind, token, allow_groups) VALUES (?1, ?2, ?3, ?4)",
                params![bot, kind, kept.unwrap_or_default(), i64::from(resolved)],
            )
            .map(drop)
    }

    pub fn set_channel_allow_groups(
        &self,
        bot: &str,
        kind: &str,
        allow_groups: bool,
    ) -> Result<()> {
        self.0
            .execute(
                "UPDATE channels SET allow_groups = ?3 WHERE bot = ?1 AND kind = ?2",
                params![bot, kind, i64::from(allow_groups)],
            )
            .map(drop)
    }

    /// Forgets the channel and the chats that were let in on it.
    pub fn delete_channel(&self, bot: &str, kind: &str) -> Result<()> {
        kc(keychain::delete(&channel_account(bot, kind)))?;
        self.at_once(|| {
            for table in ["channels", "chats"] {
                self.0.execute(
                    &format!("DELETE FROM {table} WHERE bot = ?1 AND kind = ?2"),
                    [bot, kind],
                )?;
            }
            Ok(())
        })
    }

    /// The chats let in on a channel, as `(chat, name)`.
    pub fn chats(&self, bot: &str, kind: &str) -> Result<Vec<(String, String)>> {
        let mut stmt = self.0.prepare_cached(
            "SELECT chat, name FROM chats WHERE bot = ?1 AND kind = ?2 ORDER BY rowid",
        )?;
        stmt.query_map([bot, kind], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect()
    }

    /// The chats let in on a channel, as `(chat, name, sender)`.
    pub fn chats_with_senders(
        &self,
        bot: &str,
        kind: &str,
    ) -> Result<Vec<(String, String, String)>> {
        let mut stmt = self.0.prepare_cached(
            "SELECT chat, name, sender FROM chats WHERE bot = ?1 AND kind = ?2 ORDER BY rowid",
        )?;
        stmt.query_map([bot, kind], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect()
    }

    pub fn put_chat(
        &self,
        bot: &str,
        kind: &str,
        chat: &str,
        name: &str,
        sender: &str,
    ) -> Result<()> {
        self.0
            .execute(
                "INSERT OR REPLACE INTO chats(bot, kind, chat, name, sender) VALUES (?1, ?2, ?3, ?4, ?5)",
                [bot, kind, chat, name, sender],
            )
            .map(drop)
    }

    pub fn delete_chat(&self, bot: &str, kind: &str, chat: &str) -> Result<bool> {
        Ok(self.0.execute(
            "DELETE FROM chats WHERE bot = ?1 AND kind = ?2 AND chat = ?3",
            [bot, kind, chat],
        )? > 0)
    }

    /// The registration with ChatGPT and, while signed in, its tokens.
    pub fn chatgpt(&self) -> Result<Option<crate::chatgpt::Saved>> {
        let columns = "host_id, client_id, access_token, refresh_token, expires_ms";
        let row = self
            .0
            .query_row(
                &format!("SELECT {columns} FROM chatgpt WHERE id = 1"),
                [],
                |r| {
                    Ok(crate::chatgpt::Saved {
                        host_id: r.get(0)?,
                        client_id: r.get(1)?,
                        access_token: r.get(2)?,
                        refresh_token: r.get(3)?,
                        expires_ms: r.get::<_, i64>(4)?.max(0) as u64,
                    })
                },
            )
            .optional()?;
        row.map(|mut s| {
            s.access_token = secret(CHATGPT_ACCESS, s.access_token)?;
            s.refresh_token = secret(CHATGPT_REFRESH, s.refresh_token)?;
            Ok(s)
        })
        .transpose()
    }

    pub fn set_chatgpt(&self, s: &crate::chatgpt::Saved) -> Result<()> {
        let expires = i64::try_from(s.expires_ms).unwrap_or(i64::MAX);
        let access = keep(CHATGPT_ACCESS, &s.access_token)?;
        let refresh = keep(CHATGPT_REFRESH, &s.refresh_token)?;
        self.0
            .execute(
                "INSERT OR REPLACE INTO chatgpt (id, host_id, client_id, access_token, refresh_token, expires_ms) VALUES (1, ?1, ?2, ?3, ?4, ?5)",
                params![s.host_id, s.client_id, access.unwrap_or_default(), refresh.unwrap_or_default(), expires],
            )
            .map(drop)
    }

    /// The registration a ChatGPT sign-in was given up on with no word from the browser: it may
    /// be one OpenAI refuses on its own page, so the next sign-in does not use it.
    pub fn chatgpt_suspect(&self) -> Result<Option<String>> {
        self.0
            .query_row(
                "SELECT client_id FROM chatgpt_suspect WHERE id = 1",
                [],
                |r| r.get(0),
            )
            .optional()
    }

    pub fn set_chatgpt_suspect(&self, client_id: Option<&str>) -> Result<()> {
        match client_id {
            Some(id) => self.0.execute(
                "INSERT OR REPLACE INTO chatgpt_suspect (id, client_id) VALUES (1, ?1)",
                [id],
            ),
            None => self.0.execute("DELETE FROM chatgpt_suspect", []),
        }
        .map(drop)
    }

    pub fn delete_provider(&self) -> Result<()> {
        kc(keychain::delete(PROVIDER_KEY))?;
        self.0
            .execute("DELETE FROM providers WHERE id = 1", [])
            .map(drop)
    }

    pub fn set_profile(&self, bot: &str, p: &Profile) -> Result<()> {
        self.0
            .execute(
                "INSERT INTO profiles(bot, instructions, avatar, color, about) VALUES (?1, ?2, ?3, ?4, ?5) \
                 ON CONFLICT(bot) DO UPDATE SET instructions = ?2, avatar = ?3, color = ?4, about = ?5",
                params![bot, p.instructions, p.avatar, p.color, p.about],
            )
            .map(drop)
    }

    /// Keeps the instructions `new` that the bot got at `now` as a version. `old`, what it had
    /// before, is kept too when it was never written down. A save soon after the last one takes
    /// its place, unless it brought an earlier version back (`brought`).
    pub fn keep_instructions(
        &self,
        bot: &str,
        (old, new): (&str, &str),
        now: u64,
        brought: bool,
    ) -> Result<()> {
        const KEPT: i64 = 30;
        const SOON_MS: u64 = 2 * 60_000;
        let tx = self.0.unchecked_transaction()?;
        let last: Option<(i64, Option<u64>)> = tx
            .query_row(
                "SELECT id, at FROM instruction_versions WHERE bot = ?1 ORDER BY id DESC LIMIT 1",
                [bot],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let add = "INSERT INTO instruction_versions(bot, at, text) VALUES (?1, ?2, ?3)";
        if last.is_none() && !old.is_empty() {
            tx.execute(add, params![bot, None::<u64>, old])?;
        }
        match last {
            Some((id, Some(at))) if !brought && now.saturating_sub(at) < SOON_MS => {
                tx.execute(
                    "UPDATE instruction_versions SET at = ?2, text = ?3 WHERE id = ?1",
                    params![id, now, new],
                )?;
            }
            _ => {
                tx.execute(add, params![bot, now, new])?;
            }
        }
        tx.execute(
            "DELETE FROM instruction_versions WHERE bot = ?1 AND id NOT IN \
             (SELECT id FROM instruction_versions WHERE bot = ?1 ORDER BY id DESC LIMIT ?2)",
            params![bot, KEPT],
        )?;
        tx.commit()
    }

    /// The versions of the bot's instructions, newest first: the id, when it was saved (none: from
    /// before versions were kept) and the text.
    pub fn instruction_versions(&self, bot: &str) -> Result<Vec<(i64, Option<u64>, String)>> {
        let mut stmt = self.0.prepare_cached(
            "SELECT id, at, text FROM instruction_versions WHERE bot = ?1 ORDER BY id DESC",
        )?;
        stmt.query_map([bot], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect()
    }

    /// Puts the bots in this order.
    pub fn order_bots(&mut self, bots: &[String]) -> Result<()> {
        let tx = self.0.transaction()?;
        for (i, bot) in bots.iter().enumerate() {
            tx.execute(
                "INSERT INTO profiles(bot, position) VALUES (?1, ?2) \
                 ON CONFLICT(bot) DO UPDATE SET position = ?2",
                params![bot, i as i64],
            )?;
        }
        tx.commit()
    }

    /// Every item of the bot in the Keychain, by account.
    fn accounts_of(&self, bot: &str) -> Result<Vec<String>> {
        let mut all = Vec::new();
        for (table, column, account) in [
            (
                "channels",
                "kind",
                channel_account as fn(&str, &str) -> String,
            ),
            ("oauth", "name", oauth_account),
            ("secrets", "name", secret_account),
        ] {
            let mut stmt = self
                .0
                .prepare(&format!("SELECT {column} FROM {table} WHERE bot = ?1"))?;
            for name in stmt.query_map([bot], |r| r.get::<_, String>(0))? {
                all.push(account(bot, &name?));
            }
        }
        let connectors: Vec<(String, StoredConnector)> = {
            let mut stmt = self
                .0
                .prepare("SELECT name, connector FROM connectors WHERE bot = ?1")?;
            stmt.query_map([bot], |r| Ok((r.get(0)?, parse(r.get(1)?)?)))?
                .collect::<Result<_>>()?
        };
        for (name, stored) in connectors {
            if let Some(kind) = stored.keychain_secret {
                all.push(connector_secret_account(bot, &name, kind));
            }
        }
        let routines: Vec<(String, StoredRoutine)> = {
            let mut stmt = self
                .0
                .prepare("SELECT id, routine FROM routines WHERE bot = ?1")?;
            stmt.query_map([bot], |r| Ok((r.get(0)?, parse(r.get(1)?)?)))?
                .collect::<Result<_>>()?
        };
        for (id, stored) in routines {
            if stored.hook_token_hash.is_some() || stored.routine.webhook {
                all.push(keychain::routine_hook_token_account(bot, &id));
            }
            if stored.routine.has_webhook_secret {
                all.push(keychain::webhook_secret_account(bot, &id));
            }
        }
        Ok(all)
    }

    /// Whether the Keychain gives every item of the bot, so that `delete_bot` can remove them.
    /// It is asked about all of them, for the person to answer at once.
    pub fn keys_answer(&self, bot: &str) -> Result<()> {
        let mut answer = Ok(());
        for account in self.accounts_of(bot)? {
            if let Err(e) = keychain::get(&account)
                && answer.is_ok()
            {
                answer = kc(Err(e));
            }
        }
        answer
    }

    /// Forgets the bot and everything stored for it, its secrets in the Keychain too. The
    /// database empties the tables of the bot and clears its place in a project, in this one
    /// statement.
    pub fn delete_bot(&self, bot: &str) -> Result<()> {
        for account in self.accounts_of(bot)? {
            kc(keychain::delete(&account))?;
            crate::log::unregister_secret(&account);
        }
        self.0
            .execute("DELETE FROM bots WHERE id = ?1", [bot])
            .map(drop)
    }

    pub fn bot(&self, id: &str) -> Result<Option<BotRow>> {
        self.0
            .query_row(
                "SELECT id, name, created_at FROM bots WHERE id = ?1",
                [id],
                |r| {
                    Ok(BotRow {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        created_at: r.get(2)?,
                    })
                },
            )
            .optional()
    }

    /// The engine's session of a conversation; `None` until the engine made one.
    pub fn session(&self, conversation: &str) -> Result<Option<String>> {
        self.0.query_row(
            "SELECT session FROM conversations WHERE id = ?1",
            [conversation],
            |r| r.get(0),
        )
    }

    pub fn set_session(&self, conversation: &str, session: &str) -> Result<()> {
        self.replace_session(conversation, Some(session))
    }

    pub fn clear_session(&self, conversation: &str) -> Result<()> {
        // What was said before it was imported went with the session.
        self.set_imported_told(conversation, "")?;
        self.replace_session(conversation, None)
    }

    /// The session before is kept in mind: its file holds the conversation's words, and is to go
    /// with it.
    fn replace_session(&self, conversation: &str, session: Option<&str>) -> Result<()> {
        let tx = self.0.unchecked_transaction()?;
        tx.execute(
            "INSERT OR IGNORE INTO earlier_sessions(conversation, session) \
             SELECT id, session FROM conversations \
             WHERE id = ?1 AND session IS NOT NULL AND session IS NOT ?2",
            params![conversation, session],
        )?;
        tx.execute(
            "UPDATE conversations SET session = ?2 WHERE id = ?1",
            params![conversation, session],
        )?;
        tx.commit()
    }

    /// The bot's conversations: pinned first, then the most recently used.
    pub fn conversations(&self, bot: &str) -> Result<Vec<Conversation>> {
        let mut stmt = self.0.prepare_cached(&format!(
            "{CONVERSATION} WHERE bot = ?1 ORDER BY pinned DESC, touched_at DESC, rowid DESC"
        ))?;
        stmt.query_map([bot], conversation_row)?.collect()
    }

    pub fn conversation(&self, id: &str) -> Result<Option<Conversation>> {
        self.0
            .query_row(
                &format!("{CONVERSATION} WHERE id = ?1"),
                [id],
                conversation_row,
            )
            .optional()
    }

    /// The bot's current conversation: the one a prompt that names none goes to. Prefers
    /// non-ephemeral conversations over off-the-record ones, and non-archived over archived; an
    /// imported one that nobody has written in comes last of those.
    pub fn current_conversation(&self, bot: &str) -> Result<String> {
        self.0.query_row(
            &format!(
                "SELECT id FROM conversations WHERE bot = ?1 {}",
                imported::CURRENT_FIRST
            ),
            [bot],
            |r| r.get(0),
        )
    }

    /// `current_conversation` among those that are no study's.
    pub fn current_conversation_apart(&self, bot: &str) -> Result<Option<String>> {
        self.0
            .query_row(
                &format!(
                    "SELECT id FROM conversations WHERE bot = ?1 AND id NOT IN \
                     (SELECT conversation FROM study_handoffs) {}",
                    imported::CURRENT_FIRST
                ),
                [bot],
                |r| r.get(0),
            )
            .optional()
    }

    /// A new conversation of the bot, optionally off the record with a sliding expiry window.
    pub fn new_conversation_ephemeral(
        &self,
        bot: &str,
        now: u64,
        ephemeral: bool,
    ) -> Result<Conversation> {
        let id = random_hex(4);
        let expires_at = ephemeral.then(|| now.saturating_add(DEFAULT_EPHEMERAL_TTL_MS));
        self.0.execute(
            "INSERT INTO conversations(id, bot, created_at, touched_at, ephemeral, expires_at) \
             VALUES (?1, ?2, ?3, ?3, ?4, ?5)",
            params![id, bot, now, ephemeral, expires_at],
        )?;
        Ok(self.conversation(&id)?.expect("just inserted"))
    }

    /// What the person changed of a conversation; what is `None` stays. An empty `name` is no
    /// name: the title shows again.
    pub fn set_conversation(
        &self,
        id: &str,
        name: Option<&str>,
        pinned: Option<bool>,
        archived: Option<bool>,
    ) -> Result<()> {
        self.0
            .execute(
                "UPDATE conversations SET name = COALESCE(?2, name), pinned = COALESCE(?3, pinned), \
                 archived = COALESCE(?4, archived) WHERE id = ?1",
                params![id, name, pinned, archived],
            )
            .map(drop)
    }

    /// The conversations in which a question is open or a prompt waits.
    pub fn waiting_conversations(&self) -> Result<HashSet<String>> {
        let mut stmt = self.0.prepare_cached(
            "SELECT conversation FROM questions UNION SELECT conversation FROM queue",
        )?;
        stmt.query_map([], |r| r.get(0))?.collect()
    }

    /// Archives those of `ids` that are the bot's, or brings them back; the ones it changed. What
    /// is pinned, has an open question or a waiting prompt, or is `working`, is not archived.
    pub fn archive_conversations(
        &self,
        bot: &str,
        ids: &[&str],
        archived: bool,
        working: Option<&str>,
    ) -> Result<Vec<String>> {
        let tx = self.0.unchecked_transaction()?;
        let mut changed = Vec::new();
        {
            let mut stmt = tx.prepare_cached(
                "UPDATE conversations SET archived = ?3 \
                 WHERE id = ?1 AND bot = ?2 AND archived != ?3 AND (NOT ?3 OR (pinned = 0 \
                 AND id NOT IN (SELECT conversation FROM questions) \
                 AND id NOT IN (SELECT conversation FROM queue)))",
            )?;
            for &id in ids {
                if !(archived && working == Some(id))
                    && stmt.execute(params![id, bot, archived])? == 1
                {
                    changed.push(id.to_owned());
                }
            }
        }
        tx.commit()?;
        Ok(changed)
    }

    /// A prompt went into the conversation: it is the one last used, and no longer archived.
    /// Slides `expires_at` forward when the conversation is off the record, and keeps it `NULL`
    /// otherwise.
    pub fn touch_conversation(&self, id: &str, now: u64) -> Result<()> {
        let expires_at = now.saturating_add(DEFAULT_EPHEMERAL_TTL_MS);
        self.0
            .execute(
                "UPDATE conversations \
                 SET touched_at = ?2, archived = 0, \
                     expires_at = CASE WHEN ephemeral != 0 THEN ?3 ELSE NULL END \
                 WHERE id = ?1",
                params![id, now, expires_at],
            )
            .map(drop)
    }

    /// The bot has replied: a conversation without a title gets one from its first prompt.
    /// `true` when it got one.
    pub fn title_conversation(&self, id: &str) -> Result<bool> {
        give_title(&self.0, id)
    }

    /// A new conversation of the bot that begins as a copy of `from` up to, but not with, its
    /// prompt `nonce`: "fork from here". `from` is left as it was, and the fork inherits
    /// `ephemeral` and `expires_at`.
    pub fn fork_conversation(&self, from: &str, nonce: &str, now: u64) -> Result<Conversation> {
        let tx = self.0.unchecked_transaction()?;
        let id = random_hex(4);
        tx.execute(
            "INSERT INTO conversations(id, bot, created_at, touched_at, ephemeral, expires_at) \
             SELECT ?1, bot, ?3, ?3, ephemeral, expires_at FROM conversations WHERE id = ?2",
            params![id, from, now],
        )?;
        tx.execute(
            "INSERT INTO transcript(conversation, at, entry) SELECT ?1, at, entry FROM transcript \
             WHERE conversation = ?2 AND seq < (SELECT min(seq) FROM transcript WHERE conversation = ?2 \
             AND json_extract(entry, '$.type') = 'prompt' AND json_extract(entry, '$.nonce') = ?3) ORDER BY seq",
            params![id, from, nonce],
        )?;
        // A fork of a study carries what the card gave it, so it has the study's limits too.
        tx.execute(
            "INSERT INTO study_handoffs SELECT ?1, bot, source, card, source_name, card_at, \
             topic, path, at FROM study_handoffs WHERE conversation = ?2",
            params![id, from],
        )?;
        imported::forked(&tx, from, &id)?;
        tx.execute(
            "INSERT INTO conversation_models SELECT ?1, model, effort FROM conversation_models \
             WHERE conversation = ?2",
            params![id, from],
        )?;
        give_title(&tx, &id)?;
        // What was copied is found in the fork too, also once `from` is deleted.
        if !self.ephemeral(&id)? {
            index_conversation_search(&tx, &id)?;
        }
        tx.commit()?;
        Ok(self.conversation(&id)?.expect("just inserted"))
    }

    /// Whether the conversation is off the record.
    pub fn ephemeral(&self, conversation: &str) -> Result<bool> {
        let found = (self.0)
            .prepare_cached("SELECT ephemeral FROM conversations WHERE id = ?1")?
            .query_row([conversation], |r| r.get(0))
            .optional()?;
        Ok(found.unwrap_or(false))
    }

    /// Saves an off-the-record conversation permanently in a single transaction: clears
    /// `ephemeral` and `expires_at` and backfills `search_items` for only this conversation.
    /// Returns `Ok(false)` idempotently if already saved or not owned by `bot`.
    pub fn promote_conversation(&self, bot: &str, id: &str) -> Result<bool> {
        let tx = self.0.unchecked_transaction()?;
        let ephemeral: Option<bool> = tx
            .query_row(
                "SELECT ephemeral FROM conversations WHERE id = ?1 AND bot = ?2",
                [id, bot],
                |r| r.get(0),
            )
            .optional()?;
        if ephemeral != Some(true) {
            tx.commit()?;
            return Ok(false);
        }
        tx.execute(
            "UPDATE conversations SET ephemeral = 0, expires_at = NULL WHERE id = ?1 AND bot = ?2",
            [id, bot],
        )?;
        index_conversation_search(&tx, id)?;
        tx.commit()?;
        Ok(true)
    }

    /// Deletes expired off-the-record conversations (`ephemeral != 0`, `expires_at <= now`) that
    /// are not in `skip`, and never a bot's last one. `notes` is as in `delete_conversation`.
    /// Also says whether one stays until something begun in it is over.
    pub fn sweep_expired_conversations(
        &self,
        now: u64,
        skip: &[&str],
        notes: &dyn Fn(&str) -> Vec<String>,
    ) -> Result<(Vec<Gone>, bool)> {
        let tx = self.0.unchecked_transaction()?;
        let candidates: Vec<(String, String)> = {
            let mut stmt = tx.prepare(
                "SELECT bot, id FROM conversations \
                 WHERE ephemeral != 0 AND expires_at IS NOT NULL AND expires_at <= ?1 \
                 ORDER BY expires_at ASC, rowid ASC",
            )?;
            stmt.query_map([now], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<_>>()?
        };
        let (mut deleted, mut held) = (Vec::new(), false);
        for (bot, id) in candidates {
            if skip.contains(&id.as_str()) {
                continue;
            }
            let remaining: i64 = tx.query_row(
                "SELECT COUNT(*) FROM conversations WHERE bot = ?1",
                [&bot],
                |r| r.get(0),
            )?;
            if remaining <= 1 {
                continue;
            }
            if self.holds_open(&id)?.is_some() {
                held = true;
                continue;
            }
            deleted.push(forget(&tx, &bot, &id, &notes(&bot))?);
        }
        tx.commit()?;
        Ok((deleted, held))
    }

    /// Why `conversation` cannot be deleted now: something begun in it is not over.
    pub fn holds_open(&self, conversation: &str) -> Result<Option<&'static str>> {
        let one = |sql: &str| (self.0).query_row(sql, [conversation], |r| r.get::<_, bool>(0));
        if one(
            "SELECT EXISTS(SELECT 1 FROM mail WHERE state IN ('waiting', 'working') \
                AND (from_conversation = ?1 OR to_conversation = ?1))",
        )? {
            return Ok(Some(
                "a message between it and another bot is not answered yet",
            ));
        }
        if one(
            "SELECT EXISTS(SELECT 1 FROM note_proposals WHERE conversation = ?1 \
                AND status IN ('applying', 'undoing'))",
        )? {
            return Ok(Some("a note change from it is being written"));
        }
        if one(
            "SELECT EXISTS(SELECT 1 FROM brief_cards WHERE instr(card, '\"executing\"') > 0 \
                AND (conversation = ?1 OR id IN (SELECT json_extract(entry, '$.id') FROM transcript \
                WHERE conversation = ?1 AND json_extract(entry, '$.type') = 'brief_card')))",
        )? {
            return Ok(Some("an action of a card in it is being done"));
        }
        Ok(None)
    }

    /// Forgets what was said in `conversation` of `bot`. Kept: what it used, the log of
    /// approvals, and the earlier versions of the notes in the folders `notes`. It is in
    /// `deleting` until its files and the words in the search index are gone too.
    pub fn delete_conversation(
        &self,
        bot: &str,
        conversation: &str,
        notes: &[String],
    ) -> Result<Gone> {
        let tx = self.0.unchecked_transaction()?;
        let gone = forget(&tx, bot, conversation, notes)?;
        tx.commit()?;
        Ok(gone)
    }

    /// The deleted conversations that still have files, or words in the search index.
    pub fn deleting(&self) -> Result<Vec<Gone>> {
        let mut stmt =
            (self.0).prepare("SELECT bot, conversation, sessions, frames FROM deleting")?;
        stmt.query_map([], |r| {
            Ok(Gone {
                bot: r.get(0)?,
                conversation: r.get(1)?,
                sessions: serde_json::from_str(&r.get::<_, String>(2)?).unwrap_or_default(),
                frames: serde_json::from_str(&r.get::<_, String>(3)?).unwrap_or_default(),
                undelivered: false,
            })
        })?
        .collect()
    }

    /// Nothing is left of `conversation`.
    pub fn deleted(&self, conversation: &str) -> Result<()> {
        (self.0)
            .execute(
                "DELETE FROM deleting WHERE conversation = ?1",
                [conversation],
            )
            .map(drop)
    }

    /// Takes the words of deleted rows out of the files too. The search index only marks a row
    /// as deleted until its parts are merged, and the write-ahead log holds pages as they were.
    /// In small steps with a pause between, in which the writer on `Core::run` gets its turn.
    pub fn clear_deleted_words(&self) -> std::result::Result<(), String> {
        let pause = std::time::Duration::from_millis(5);
        let said = |e: rusqlite::Error| e.to_string();
        // Negative: begins a merge of all of the index; then it is gone on with. While another is
        // under way it only goes on with that one, which may have written the words already, so
        // it is begun again: that one, then one of what is newer, then all of it. No more, and
        // none longer than the index is, for what is written meanwhile always leaves more.
        let pages: i64 = (self.0)
            .query_row("PRAGMA page_count", [], |r| r.get(0))
            .map_err(said)?;
        for _ in 0..3 {
            for step in 0..2 + 2 * pages / 64 {
                let before = self.0.total_changes();
                (self.0)
                    .execute(
                        "INSERT INTO search_fts(search_fts, rank) VALUES('merge', ?1)",
                        [if step == 0 { -64 } else { 64 }],
                    )
                    .map_err(said)?;
                if self.0.total_changes() - before < 2 {
                    break;
                }
                std::thread::sleep(pause);
            }
        }
        // It waits for who reads the log, and nobody writes meanwhile: so for a moment only, and
        // then again.
        (self.0)
            .busy_timeout(std::time::Duration::from_millis(50))
            .map_err(said)?;
        for _ in 0..100 {
            let busy: bool = (self.0)
                .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))
                .map_err(said)?;
            if !busy {
                return Ok(());
            }
            std::thread::sleep(std::time::Duration::from_millis(150));
        }
        Err("the database is being read".to_owned())
    }

    /// Earliest future `expires_at` strictly after `now` among off-the-record conversations.
    pub fn next_ephemeral_expiry(&self, now: u64) -> Result<Option<u64>> {
        self.0.query_row(
            "SELECT MIN(expires_at) FROM conversations \
             WHERE ephemeral != 0 AND expires_at IS NOT NULL AND expires_at > ?1",
            [now],
            |r| r.get(0),
        )
    }

    /// Appends one transcript entry; returns its sequence number.
    pub fn append(&self, conversation: &str, at: u64, entry: &Value) -> Result<i64> {
        debug_assert!(
            entry["type"]
                .as_str()
                .is_some_and(|kind| proto::TRANSCRIPT_KINDS.contains(&kind)),
            "a kind of transcript entry that proto::TRANSCRIPT_KINDS does not list: {}",
            entry["type"]
        );
        self.at_once(|| self.append_indexed(conversation, at, entry))
    }

    fn append_indexed(&self, conversation: &str, at: u64, entry: &Value) -> Result<i64> {
        self.0.execute(
            "INSERT INTO transcript(conversation, at, entry) VALUES (?1, ?2, ?3)",
            params![conversation, at, json(entry)],
        )?;
        let seq = self.0.last_insert_rowid();
        // Layer 1 FTS5 exclusion: off-the-record conversations never enter `search_items`.
        let ephemeral: bool = self
            .0
            .prepare_cached("SELECT ephemeral FROM conversations WHERE id = ?1")?
            .query_row([conversation], |r| r.get(0))?;
        if ephemeral {
            return Ok(seq);
        }
        match entry["type"].as_str() {
            Some("prompt") => {
                let text = entry["text"].as_str().unwrap_or("");
                self.0.execute(
                    "INSERT INTO search_items(seq, conversation, at, kind, text) VALUES (?1, ?2, ?3, 'user', ?4)",
                    params![seq, conversation, at, text],
                )?;
            }
            Some("text") => {
                let delta = entry["delta"].as_str().unwrap_or("");
                let prev_type: Option<String> = self
                    .0
                    .prepare_cached(
                        "SELECT json_extract(entry, '$.type') FROM transcript \
                         WHERE conversation = ?1 AND seq < ?2 \
                           AND (json_extract(entry, '$.type') IN ('prompt', 'text', 'thinking', 'tool_start') \
                                OR (json_extract(entry, '$.type') = 'turn_end' AND json_extract(entry, '$.reason') != 'done')) \
                         ORDER BY seq DESC LIMIT 1",
                    )?
                    .query_row(params![conversation, seq], |r| r.get(0))
                    .optional()?;
                let open_reply: Option<i64> = if prev_type.as_deref() == Some("text") {
                    self.0
                        .prepare_cached(
                            "SELECT seq FROM search_items WHERE conversation = ?1 AND kind = 'reply' ORDER BY seq DESC LIMIT 1",
                        )?
                        .query_row([conversation], |r| r.get(0))
                        .optional()?
                } else {
                    None
                };
                if let Some(reply_seq) = open_reply {
                    self.0.execute(
                        "UPDATE search_items SET text = text || ?1 WHERE seq = ?2",
                        params![delta, reply_seq],
                    )?;
                } else {
                    self.0.execute(
                        "INSERT INTO search_items(seq, conversation, at, kind, text) VALUES (?1, ?2, ?3, 'reply', ?4)",
                        params![seq, conversation, at, delta],
                    )?;
                }
            }
            _ => {}
        }
        Ok(seq)
    }

    /// The newest `limit` prompts and replies matching structured query `needle` (any case), of
    /// one conversation, of the conversations of `bot`, or of all. A reply is searched whole, as
    /// the chat shows it: a run of text pieces, found at the `seq` of its first.
    pub fn search(
        &self,
        bot: Option<&str>,
        conversation: Option<&str>,
        needle: &str,
        limit: usize,
    ) -> Result<Vec<Hit>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let parsed = parse_search_query(needle, false);
        if parsed.is_empty() {
            return Ok(Vec::new());
        }
        if let (Some(after), Some(before)) = (parsed.after_ms, parsed.before_ms)
            && after >= before
        {
            return Ok(Vec::new());
        }
        let after_sql = parsed.after_ms.map(|v| v as i64);
        let before_sql = parsed.before_ms.map(|v| v as i64);
        let mut hits = Vec::new();
        let make_hit = |seq: i64,
                        conv: String,
                        bot_id: String,
                        at_ms: u64,
                        kind: String,
                        text: String,
                        nonce: Option<String>|
         -> Option<Hit> {
            let kind = match kind.as_str() {
                "user" => "user",
                "reply" => "reply",
                _ => return None,
            };
            if !parsed.matches_time(at_ms) {
                return None;
            }
            // The index holds the whole prompt; the chat shows only another bot's words.
            let words = (kind == "user")
                .then(|| caused_words(nonce.as_deref().unwrap_or(""), &text))
                .flatten()
                .map(str::to_owned);
            let by_bot = words.is_some();
            let text = words.unwrap_or(text);
            let folded = proto::fold::fold(&text);
            if parsed
                .excluded_folded
                .iter()
                .any(|ex| folded.contains(ex.as_str()))
            {
                return None;
            }
            if !parsed
                .positive_folded
                .iter()
                .all(|pos| folded.contains(pos.as_str()))
            {
                return None;
            }
            let shown = if let Some(first) = parsed.positive_folded.first() {
                snippet(&text, first)?
            } else {
                fallback_snippet(&text, false)
            };
            Some(Hit {
                bot: bot_id,
                conversation: conv,
                seq,
                at_ms,
                kind,
                by_bot,
                snippet: shown,
            })
        };
        // Only the numbers are sorted: the words are read for the hits that are shown. By time and
        // not by `seq`, which an imported conversation of years ago has the newest of.
        let found: Vec<i64> = if parsed.can_use_fts() {
            let query = parsed.fts_match_query();
            let mut stmt = self.0.prepare_cached(
                "SELECT s.seq \
                 FROM search_fts f \
                 JOIN search_items s ON s.seq = f.rowid \
                 JOIN conversations c ON c.id = s.conversation \
                 WHERE search_fts MATCH ?1 \
                   AND c.ephemeral = 0 \
                   AND (?2 IS NULL OR c.bot = ?2) \
                   AND (?3 IS NULL OR s.conversation = ?3) \
                   AND (?4 IS NULL OR s.at >= ?4) \
                   AND (?5 IS NULL OR s.at < ?5) \
                 ORDER BY s.at DESC, s.seq DESC",
            )?;
            stmt.query_map(
                params![query, bot, conversation, after_sql, before_sql],
                |r| r.get(0),
            )?
            .collect::<Result<_>>()?
        } else {
            let mut stmt = self.0.prepare_cached(
                "SELECT s.seq \
                 FROM search_items s \
                 JOIN conversations c ON c.id = s.conversation \
                 WHERE c.ephemeral = 0 \
                   AND (?1 IS NULL OR c.bot = ?1) \
                   AND (?2 IS NULL OR s.conversation = ?2) \
                   AND (?3 IS NULL OR s.at >= ?3) \
                   AND (?4 IS NULL OR s.at < ?4) \
                 ORDER BY s.at DESC, s.seq DESC",
            )?;
            stmt.query_map(params![bot, conversation, after_sql, before_sql], |r| {
                r.get(0)
            })?
            .collect::<Result<_>>()?
        };
        let mut read = self.0.prepare_cached(
            "SELECT s.seq, s.conversation, c.bot, s.at, s.kind, s.text, \
             (SELECT json_extract(t.entry, '$.nonce') FROM transcript t WHERE t.seq = s.seq) \
             FROM search_items s JOIN conversations c ON c.id = s.conversation WHERE s.seq = ?1",
        )?;
        for seq in found {
            let hit = read.query_row([seq], |row| {
                Ok(make_hit(
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                ))
            })?;
            hits.extend(hit);
            if hits.len() >= limit {
                break;
            }
        }
        Ok(hits)
    }

    /// Indexes or updates one memory note in `memory_index` (and `memory_fts`) and keeps its
    /// local float32 embedding BLOB in `memory_vectors` synchronized.
    pub fn upsert_memory(
        &self,
        owner: Owner<'_>,
        name: &str,
        text: &str,
        modified_ms: u64,
    ) -> Result<()> {
        let tx = self.0.unchecked_transaction()?;
        upsert_memory_in(&tx, owner, name, text, modified_ms)?;
        tx.commit()
    }

    /// Removes one memory note from `memory_index` (and `memory_fts`) and `memory_vectors`.
    pub fn delete_memory_entry(&self, owner: Owner<'_>, name: &str) -> Result<()> {
        let tx = self.0.unchecked_transaction()?;
        delete_memory_in(&tx, owner, name)?;
        tx.commit()
    }

    /// Indexed `(name, modified_ms)` pairs for one bot or project, for incremental sync.
    pub fn indexed_memory(&self, owner: Owner<'_>) -> Result<Vec<(String, u64)>> {
        let (owner_key, ..) = owner_parts(owner);
        let mut stmt = self
            .0
            .prepare_cached("SELECT name, modified_ms FROM memory_index WHERE owner_key = ?1")?;
        let rows = stmt.query_map([owner_key], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect()
    }

    /// Applies a batch of memory-index upserts and deletions in a single transaction, keeping
    /// `memory_vectors` in step with `memory_index`.
    pub fn apply_memory_sync(
        &self,
        upserts: &[(OwnedOwner, String, String, u64)],
        deletes: &[(OwnedOwner, String)],
    ) -> Result<()> {
        if upserts.is_empty() && deletes.is_empty() {
            return Ok(());
        }
        let tx = self.0.unchecked_transaction()?;
        for (owner, name, text, modified_ms) in upserts {
            upsert_memory_in(&tx, owner.as_owner(), name, text, *modified_ms)?;
        }
        for (owner, name) in deletes {
            delete_memory_in(&tx, owner.as_owner(), name)?;
        }
        tx.commit()
    }

    /// The person's messages in the turn that runs in `conversation`.
    pub fn said_in_turn(&self, conversation: &str) -> Result<Vec<String>> {
        self.0
            .prepare_cached(
                "SELECT json_extract(entry, '$.text') FROM transcript \
                 WHERE conversation = ?1 AND json_extract(entry, '$.type') IN ('prompt', 'steered') \
                   AND seq > ifnull((SELECT seq FROM transcript WHERE conversation = ?1 \
                     AND json_extract(entry, '$.type') = 'turn_end' ORDER BY seq DESC LIMIT 1), 0)",
            )?
            .query_map([conversation], |r| {
                Ok(r.get::<_, Option<String>>(0)?.unwrap_or_default())
            })?
            .collect()
    }

    /// For each of `files` (the name of an attached file, and when it was put there), the
    /// conversation of `bot` whose last message with it is the newest. Only what was said after a
    /// file was put there is read through, once for all of them.
    pub fn conversations_with(
        &self,
        bot: &str,
        files: &[(&str, u64)],
    ) -> Result<Vec<Option<String>>> {
        let mut indexed = self.0.prepare_cached(
            "SELECT s.conversation FROM search_fts f \
             JOIN search_items s ON s.seq = f.rowid \
             JOIN conversations c ON c.id = s.conversation \
             WHERE search_fts MATCH ?1 AND s.kind = 'user' AND c.bot = ?2 AND c.ephemeral = 0 \
             ORDER BY s.seq DESC LIMIT 1",
        )?;
        let mut found: Vec<Option<String>> = Vec::with_capacity(files.len());
        for (name, _) in files {
            let phrase = format!("\"attachments/{name}\"");
            let row = indexed.query_row(params![phrase, bot], |r| r.get(0));
            found.push(row.optional()?);
        }
        // Not in the index: a message put into a turn that ran, and a temporary conversation.
        let mut missing: Vec<usize> = (0..files.len()).filter(|i| found[*i].is_none()).collect();
        let Some(since_ms) = missing.iter().map(|i| files[*i].1).min() else {
            return Ok(found);
        };
        let mut read = self.0.prepare_cached(
            "SELECT t.conversation, t.at, t.entry FROM conversations c \
             JOIN transcript t ON t.conversation = c.id \
             WHERE c.bot = ?1 AND t.at >= ?2 AND instr(t.entry, 'attachments/') > 0 \
               AND (SELECT at FROM transcript WHERE conversation = c.id ORDER BY seq DESC LIMIT 1) >= ?2 \
               AND json_extract(t.entry, '$.type') IN ('prompt', 'steered') \
             ORDER BY t.seq DESC",
        )?;
        let mut rows = read.query(params![bot, since_ms as i64])?;
        while !missing.is_empty()
            && let Some(row) = rows.next()?
        {
            let (at, entry): (u64, String) = (row.get(1)?, row.get(2)?);
            let here = |i: &usize| {
                let (name, since_ms) = files[*i];
                at >= since_ms && entry.contains(&format!("attachments/{name}"))
            };
            for i in missing.extract_if(.., |i| here(i)) {
                found[i] = Some(row.get(0)?);
            }
        }
        Ok(found)
    }

    /// Searches indexed memory notes across bots and projects using hybrid local retrieval:
    /// SQLite FTS5 BM25 lexical matching plus float32 vector cosine similarity fused with
    /// Reciprocal Rank Fusion (`k = 60`), preserving structured filters. A third list ranks recency,
    /// pinned notes first; the weights are in `memory_vec`.
    pub fn search_memory(
        &self,
        bot: Option<&str>,
        project: Option<&str>,
        needle: &str,
        limit: usize,
    ) -> Result<Vec<MemoryHit>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let parsed = parse_search_query(needle, true);
        if parsed.is_empty() {
            return Ok(Vec::new());
        }
        if let (Some(after), Some(before)) = (parsed.after_ms, parsed.before_ms)
            && after >= before
        {
            return Ok(Vec::new());
        }
        let after_sql = parsed.after_ms.map(|v| v as i64);
        let before_sql = parsed.before_ms.map(|v| v as i64);
        let candidate_cap = MEMORY_RANK_CANDIDATE_CAP.max(limit);

        type NoteKey = (String, String);
        struct MemoryCandidate {
            bot: Option<String>,
            project: Option<String>,
            name: String,
            text: String,
            modified_ms: u64,
            pinned: bool,
            lexical_snippet: Option<String>,
            /// The piece of the note the vector matched best, for the excerpt.
            best_piece: usize,
        }
        struct LexicalRankRow {
            key: NoteKey,
            bucket: i64,
            modified_ms: u64,
            name: String,
        }
        struct VectorRankRow {
            key: NoteKey,
            bucket: i64,
            modified_ms: u64,
            name: String,
        }

        let mut candidates: HashMap<NoteKey, MemoryCandidate> = HashMap::new();
        let mut lexical_ranked: Vec<LexicalRankRow> = Vec::new();

        let passes_filters =
            |name: &str, text: &str, modified_ms: u64| -> Option<(String, String)> {
                if !parsed.matches_time(modified_ms) {
                    return None;
                }
                let name_folded = proto::fold::fold(name);
                if !parsed
                    .file_filters_folded
                    .iter()
                    .all(|f| name_folded.contains(f.as_str()))
                {
                    return None;
                }
                let text_folded = proto::fold::fold(text);
                if parsed.excluded_folded.iter().any(|ex| {
                    text_folded.contains(ex.as_str()) || name_folded.contains(ex.as_str())
                }) {
                    return None;
                }
                Some((name_folded, text_folded))
            };

        let mut push_lexical = |owner_key: String,
                                bot_id: Option<String>,
                                project_id: Option<String>,
                                name: String,
                                text: String,
                                modified_ms: u64,
                                bm25_raw: Option<f64>|
         -> bool {
            let Some((name_folded, text_folded)) = passes_filters(&name, &text, modified_ms) else {
                return false;
            };
            if !parsed
                .positive_folded
                .iter()
                .all(|pos| text_folded.contains(pos.as_str()) || name_folded.contains(pos.as_str()))
            {
                return false;
            }
            let shown = if parsed.positive_folded.is_empty() {
                let s = fallback_snippet(&text, true);
                if s.is_empty() { name.clone() } else { s }
            } else {
                let Some(s) = parsed
                    .positive_folded
                    .iter()
                    .find_map(|pos| snippet(&text, pos))
                    .or_else(|| {
                        parsed
                            .positive_folded
                            .iter()
                            .find_map(|pos| snippet(&name, pos))
                    })
                else {
                    return false;
                };
                s
            };
            let pinned = proto::memory::parse_frontmatter(&text).meta.pinned;
            // Match score only (recency is its own list in the fusion below), rounded to the
            // nearest `SCORE_STEP`: a hair of difference in length or wording is a tie.
            let phrase = parsed.positive_folded.len() > 1
                && text_folded.contains(&parsed.positive_folded.join(" "));
            let lex_score = bm25_raw.map_or(0.0, |raw| {
                let mag = (-raw).max(0.0);
                mag / (1.0 + mag)
            }) + if phrase { PHRASE_BONUS } else { 0.0 };
            let lex_score = (lex_score / SCORE_STEP).round() as i64;
            let key = (owner_key, name.clone());
            lexical_ranked.push(LexicalRankRow {
                key: key.clone(),
                bucket: lex_score,
                modified_ms,
                name: name.clone(),
            });
            candidates.insert(
                key,
                MemoryCandidate {
                    bot: bot_id,
                    project: project_id,
                    name,
                    text,
                    modified_ms,
                    pinned,
                    lexical_snippet: Some(shown),
                    best_piece: 0,
                },
            );
            lexical_ranked.len() >= candidate_cap
        };

        if parsed.can_use_fts() {
            let query = parsed.fts_match_query();
            let mut stmt = self.0.prepare_cached(
                "SELECT m.owner_key, m.bot, m.project, m.name, m.text, m.modified_ms, bm25(memory_fts) \
                 FROM memory_fts f \
                 JOIN memory_index m ON m.id = f.rowid \
                 WHERE memory_fts MATCH ?1 \
                   AND (?2 IS NULL OR m.bot = ?2) \
                   AND (?3 IS NULL OR m.project = ?3) \
                   AND (?4 IS NULL OR m.modified_ms >= ?4) \
                   AND (?5 IS NULL OR m.modified_ms < ?5) \
                 ORDER BY bm25(memory_fts) ASC, m.modified_ms DESC, m.id DESC",
            )?;
            let mut rows = stmt.query(params![query, bot, project, after_sql, before_sql])?;
            while let Some(row) = rows.next()? {
                if push_lexical(
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    Some(row.get(6)?),
                ) {
                    break;
                }
            }
        } else {
            let mut stmt = self.0.prepare_cached(
                "SELECT owner_key, bot, project, name, text, modified_ms \
                 FROM memory_index \
                 WHERE (?1 IS NULL OR bot = ?1) \
                   AND (?2 IS NULL OR project = ?2) \
                   AND (?3 IS NULL OR modified_ms >= ?3) \
                   AND (?4 IS NULL OR modified_ms < ?4) \
                 ORDER BY modified_ms DESC, id DESC",
            )?;
            let mut rows = stmt.query(params![bot, project, after_sql, before_sql])?;
            while let Some(row) = rows.next()? {
                if push_lexical(
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    None,
                ) {
                    break;
                }
            }
        }

        lexical_ranked.sort_by(|a, b| {
            b.bucket
                .cmp(&a.bucket)
                .then_with(|| b.modified_ms.cmp(&a.modified_ms))
                .then_with(|| a.name.cmp(&b.name))
        });
        let lexical_keys: Vec<(NoteKey, i64)> = lexical_ranked
            .into_iter()
            .map(|r| (r.key, r.bucket))
            .collect();

        let mut vector_ranked: Vec<VectorRankRow> = Vec::new();
        let mut query_vec: Option<Vec<f32>> = None;
        if !parsed.positive.is_empty() && !parsed.positive.iter().any(|t| t.contains('\0')) {
            let qv = memory_vec::embed_text(&parsed.positive.join(" "));
            if memory_vec::is_nonzero(&qv) {
                let dims = memory_vec::DIM as i64;
                // Rank by cosine from the stored BLOBs alone: no text is read, nothing is
                // allocated per row. The file filter needs only the name. Every piece of a note
                // is scored and the best one stands for the note.
                let mut stmt = self.0.prepare_cached(
                    "SELECT m.id, v.name, m.modified_ms, v.embedding, v.chunk \
                     FROM memory_vectors v \
                     JOIN memory_index m ON m.owner_key = v.owner_key AND m.name = v.name \
                     WHERE v.dims = ?1 \
                       AND (?2 IS NULL OR m.bot = ?2) \
                       AND (?3 IS NULL OR m.project = ?3) \
                       AND (?4 IS NULL OR m.modified_ms >= ?4) \
                       AND (?5 IS NULL OR m.modified_ms < ?5)",
                )?;
                let mut rows = stmt.query(params![dims, bot, project, after_sql, before_sql])?;
                // Note id to (best similarity, modified_ms, best piece).
                let mut best: HashMap<i64, (f32, u64, usize)> = HashMap::new();
                while let Some(row) = rows.next()? {
                    let blob = row.get_ref(3)?.as_blob()?;
                    let Some(sim) = memory_vec::cosine_with_blob(&qv, blob) else {
                        continue;
                    };
                    let id: i64 = row.get(0)?;
                    if best.get(&id).is_some_and(|b| b.0 >= sim) {
                        continue;
                    }
                    if !parsed.file_filters_folded.is_empty() {
                        let name = proto::fold::fold(row.get_ref(1)?.as_str()?);
                        if !parsed
                            .file_filters_folded
                            .iter()
                            .all(|f| name.contains(f.as_str()))
                        {
                            continue;
                        }
                    }
                    best.insert(id, (sim, row.get(2)?, row.get::<_, i64>(4)? as usize));
                }
                drop(rows);
                let mut scored: Vec<(f32, u64, i64, usize)> = best
                    .into_iter()
                    .filter(|(_, (sim, ..))| *sim >= memory_vec::MIN_VECTOR_SIMILARITY)
                    .map(|(id, (sim, modified_ms, piece))| (sim, modified_ms, id, piece))
                    .collect();
                scored.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.cmp(&a.1)).then(a.2.cmp(&b.2)));
                // Only the best are read: at most `candidate_cap` rows of text are loaded.
                scored.truncate(MEMORY_VECTOR_CANDIDATE_CAP.max(limit));
                let mut by_id = self.0.prepare_cached(
                    "SELECT owner_key, bot, project, name, text FROM memory_index WHERE id = ?1",
                )?;
                for (sim, modified_ms, id, best_piece) in scored {
                    let (owner_key, bot_id, project_id, name, text): (
                        String,
                        Option<String>,
                        Option<String>,
                        String,
                        String,
                    ) = by_id.query_row([id], |r| {
                        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
                    })?;
                    if passes_filters(&name, &text, modified_ms).is_none() {
                        continue;
                    }
                    let key = (owner_key, name.clone());
                    let pinned = proto::memory::parse_frontmatter(&text).meta.pinned;
                    vector_ranked.push(VectorRankRow {
                        key: key.clone(),
                        // Rounded to the nearest `SCORE_STEP`, like the text score.
                        bucket: (f64::from(sim) / SCORE_STEP).round() as i64,
                        modified_ms,
                        name: name.clone(),
                    });
                    candidates.entry(key).or_insert_with(|| MemoryCandidate {
                        bot: bot_id,
                        project: project_id,
                        name,
                        text,
                        modified_ms,
                        pinned,
                        lexical_snippet: None,
                        best_piece,
                    });
                }
                vector_ranked.sort_by(|a, b| {
                    b.bucket
                        .cmp(&a.bucket)
                        .then_with(|| b.modified_ms.cmp(&a.modified_ms))
                        .then_with(|| a.name.cmp(&b.name))
                });
                query_vec = Some(qv);
            }
        }
        let vector_keys: Vec<(NoteKey, i64)> = vector_ranked
            .into_iter()
            .map(|r| (r.key, r.bucket))
            .collect();

        // Recency is a list of its own: pinned notes first, then the newest.
        let mut by_recency: Vec<(&NoteKey, &MemoryCandidate)> = candidates.iter().collect();
        by_recency.sort_by(|(_, a), (_, b)| {
            b.pinned
                .cmp(&a.pinned)
                .then_with(|| b.modified_ms.cmp(&a.modified_ms))
                .then_with(|| a.name.cmp(&b.name))
        });
        let recency_keys: Vec<NoteKey> = by_recency.into_iter().map(|(k, _)| k.clone()).collect();

        let mut fused = memory_vec::rrf_fuse(
            &lexical_keys,
            &vector_keys,
            &recency_keys,
            memory_vec::RRF_K,
        );
        // Quantize RRF scores at 1e-12 precision so symmetric rank ties (e.g. (1,2) vs (2,1))
        // compare identically under a strictly transitive ordering and fall through to recency/pinned.
        fused.sort_by(|a, b| {
            let qa = (a.score * 1e12).round() as i64;
            let qb = (b.score * 1e12).round() as i64;
            qb.cmp(&qa).then_with(|| {
                let ca = &candidates[&a.key];
                let cb = &candidates[&b.key];
                cb.pinned
                    .cmp(&ca.pinned)
                    .then_with(|| cb.modified_ms.cmp(&ca.modified_ms))
                    .then_with(|| ca.name.cmp(&cb.name))
            })
        });
        fused.truncate(limit);

        let hits = fused
            .into_iter()
            .filter_map(|entry| {
                let candidate = candidates.remove(&entry.key)?;
                let shown = match candidate.lexical_snippet {
                    Some(s) => s,
                    None => {
                        let excerpt = query_vec
                            .as_deref()
                            .and_then(|qv| {
                                let pieces =
                                    memory_vec::chunk_note(&candidate.name, &candidate.text);
                                let piece = pieces.get(candidate.best_piece)?;
                                Some(memory_vec::best_excerpt(piece, qv, 100))
                            })
                            .unwrap_or_default();
                        if !excerpt.is_empty() {
                            excerpt
                        } else {
                            let s = fallback_snippet(&candidate.text, true);
                            if s.is_empty() {
                                candidate.name.clone()
                            } else {
                                s
                            }
                        }
                    }
                };
                Some(MemoryHit {
                    bot: candidate.bot,
                    project: candidate.project,
                    name: candidate.name,
                    modified_ms: candidate.modified_ms,
                    snippet: shown,
                    match_kind: entry.match_kind,
                    score: entry.score,
                })
            })
            .collect();
        Ok(hits)
    }

    /// Keeps the reply that the entry `seq` is part of, or lets go of it. False when there is none
    /// there: the entry is gone or is no reply, or the conversation is off the record.
    pub fn keep_reply(&self, conversation: &str, seq: i64, on: bool, now: u64) -> Result<bool> {
        let reply: Option<i64> = self
            .0
            .prepare_cached(
                "SELECT max(s.seq) FROM search_items s WHERE s.conversation = ?1 AND s.kind = 'reply' AND s.seq <= ?2 \
                 AND EXISTS (SELECT 1 FROM transcript t WHERE t.seq = ?2 AND t.conversation = ?1 \
                     AND json_extract(t.entry, '$.type') = 'text')",
            )?
            .query_row(params![conversation, seq], |r| r.get(0))?;
        let Some(reply) = reply else {
            return Ok(false);
        };
        if on {
            self.0.execute(
                "INSERT OR IGNORE INTO kept_replies(seq, conversation, at) VALUES (?1, ?2, ?3)",
                params![reply, conversation, now],
            )?;
        } else {
            self.0
                .execute("DELETE FROM kept_replies WHERE seq = ?1", [reply])?;
        }
        Ok(true)
    }

    /// The numbers of the kept replies of a conversation, oldest first.
    pub fn kept_in(&self, conversation: &str) -> Result<Vec<i64>> {
        self.0
            .prepare_cached("SELECT seq FROM kept_replies WHERE conversation = ?1 ORDER BY seq")?
            .query_map([conversation], |r| r.get(0))?
            .collect()
    }

    /// The `limit` replies kept last that have every word of `words`, and whether there are more.
    pub fn kept_replies(&self, words: &str, limit: usize) -> Result<(Vec<KeptReply>, bool)> {
        let folded = proto::fold::fold(words);
        let wanted: Vec<&str> = folded.split_whitespace().collect();
        let mut stmt = self.0.prepare_cached(
            "SELECT c.bot, k.conversation, CASE c.name WHEN '' THEN c.title ELSE c.name END, k.seq, s.at, s.text \
             FROM kept_replies k JOIN search_items s ON s.seq = k.seq JOIN conversations c ON c.id = k.conversation \
             ORDER BY k.at DESC, k.seq DESC",
        )?;
        let mut rows = stmt.query([])?;
        let mut kept = Vec::new();
        while let Some(row) = rows.next()? {
            let text: String = row.get(5)?;
            // The words, not their marks; all of it when there is nothing but code.
            let plain = || match proto::readable::readable(&text) {
                words if words.is_empty() => text.clone(),
                words => words,
            };
            let snippet = match wanted.first() {
                None => fallback_snippet(&plain(), false),
                Some(first) => {
                    let folded = proto::fold::fold(&text);
                    if !wanted.iter().all(|word| folded.contains(word)) {
                        continue;
                    }
                    let plain = plain();
                    snippet(&plain, first).unwrap_or_else(|| fallback_snippet(&plain, false))
                }
            };
            if kept.len() == limit {
                return Ok((kept, true));
            }
            kept.push(KeptReply {
                bot: row.get(0)?,
                conversation: row.get(1)?,
                title: row.get(2)?,
                seq: row.get(3)?,
                at_ms: row.get(4)?,
                snippet,
            });
        }
        Ok((kept, false))
    }

    /// Removes the prompt entry with `nonce` and everything after it. Does nothing if there is none.
    /// The ledger keeps the removed prompts: a late retry of one must not undo the rewind.
    pub fn rewind_transcript(&self, conversation: &str, nonce: &str) -> Result<()> {
        self.at_once(|| self.cut_from(conversation, nonce))
    }

    fn cut_from(&self, conversation: &str, nonce: &str) -> Result<()> {
        let cut: Option<i64> = self
            .0
            .query_row(
                "SELECT min(seq) FROM transcript \
                 WHERE conversation = ?1 AND json_extract(entry, '$.type') = 'prompt' AND json_extract(entry, '$.nonce') = ?2",
                [conversation, nonce],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        if let Some(cut) = cut {
            // A proposal that was only in what goes is nobody's to settle any more.
            let cards = cards_in(&self.0, "routine_cards", "routine_card", conversation)?;
            // The turn's end that a Continue followed is the newest again: it can be pressed again.
            self.0.execute(
                "DELETE FROM ledger WHERE bot = (SELECT bot FROM conversations WHERE id = ?1) \
                 AND nonce GLOB 'continue-*' AND nonce IN \
                 (SELECT json_extract(entry, '$.nonce') FROM transcript \
                 WHERE conversation = ?1 AND seq >= ?2 AND json_extract(entry, '$.type') = 'prompt')",
                params![conversation, cut],
            )?;
            self.0.execute(
                "DELETE FROM transcript WHERE conversation = ?1 AND seq >= ?2",
                params![conversation, cut],
            )?;
            self.0.execute(
                "DELETE FROM search_items WHERE conversation = ?1 AND seq >= ?2",
                params![conversation, cut],
            )?;
            for card in cards {
                self.0.execute(
                    "DELETE FROM routine_cards WHERE id = ?1 AND NOT EXISTS \
                     (SELECT 1 FROM transcript WHERE json_extract(entry, '$.type') = 'routine_card' \
                     AND json_extract(entry, '$.id') = ?1)",
                    [card],
                )?;
            }
        }
        Ok(())
    }

    /// The last `limit` entries of a conversation before `before`, oldest first, and whether
    /// there are older ones.
    pub fn history(
        &self,
        conversation: &str,
        before: i64,
        limit: i64,
    ) -> Result<(Vec<Value>, bool)> {
        let mut stmt = self.0.prepare_cached(
            "SELECT seq, at, entry FROM transcript WHERE conversation = ?1 AND seq < ?2 ORDER BY seq DESC LIMIT ?3",
        )?;
        // One more than asked for tells whether there is more.
        let mut page = stmt
            .query_map(rusqlite::params![conversation, before, limit.saturating_add(1)], |r| {
                let entry: Value = parse(r.get(2)?)?;
                Ok(serde_json::json!({"seq": r.get::<_, i64>(0)?, "at": r.get::<_, i64>(1)?, "entry": entry}))
            })?
            .collect::<Result<Vec<_>>>()?;
        let more = page.len() as i64 > limit;
        page.truncate(limit as usize);
        page.reverse();
        Ok((page, more))
    }

    pub fn ledger(&self, bot: &str, nonce: &str) -> Result<Option<LedgerEntry>> {
        self.0
            .query_row(
                "SELECT state, text_hash FROM ledger WHERE bot = ?1 AND nonce = ?2",
                [bot, nonce],
                |r| {
                    let state: String = r.get(0)?;
                    let text_hash: Option<String> = r.get(1)?;
                    Ok(LedgerEntry {
                        state: Ledger::parse(&state),
                        text_hash,
                    })
                },
            )
            .optional()
    }

    pub fn set_ledger(
        &self,
        bot: &str,
        nonce: &str,
        state: Ledger,
        text_hash: Option<&str>,
        now: u64,
    ) -> Result<()> {
        self.0
            .execute(
                "INSERT INTO ledger(bot, nonce, state, at, text_hash) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(bot, nonce) DO UPDATE SET state = excluded.state, at = excluded.at,
                 text_hash = COALESCE(excluded.text_hash, ledger.text_hash)",
                params![bot, nonce, state.as_str(), now, text_hash],
            )
            .map(drop)
    }

    /// Forgets a nonce the engine refused, so the same nonce may be sent again.
    pub fn forget_ledger(&self, bot: &str, nonce: &str) -> Result<()> {
        self.0
            .execute(
                "DELETE FROM ledger WHERE bot = ?1 AND nonce = ?2",
                [bot, nonce],
            )
            .map(drop)
    }

    /// The bot's engine stopped: what it may or may not have received is uncertain.
    pub fn ledger_engine_stopped(&self, bot: &str) -> Result<()> {
        stopped_while_sending(&self.0, Some(bot))
    }

    /// Prompts waiting for the bot, in the conversations of the bot, in the order they go.
    pub fn queue(&self, bot: &str) -> Result<Vec<Queued>> {
        let mut stmt = self.0.prepare_cached(
            "SELECT q.conversation, q.nonce, q.text, q.mode, q.own FROM queue q JOIN conversations c ON c.id = q.conversation \
             WHERE c.bot = ?1 ORDER BY q.seq",
        )?;
        stmt.query_map([bot], |r| {
            let mode: String = r.get(3)?;
            Ok(Queued {
                conversation: r.get(0)?,
                nonce: r.get(1)?,
                text: r.get(2)?,
                mode: proto::TurnMode::parse(&mode).unwrap_or_default(),
                own: r.get(4)?,
            })
        })?
        .collect()
    }

    /// Bots with a prompt waiting.
    pub fn queued_bots(&self) -> Result<Vec<String>> {
        let mut stmt = self.0.prepare_cached(
            "SELECT DISTINCT c.bot FROM queue q JOIN conversations c ON c.id = q.conversation",
        )?;
        stmt.query_map([], |r| r.get(0))?.collect()
    }

    /// Adds a prompt to a conversation, at the back, or (`front`) as the next one to go.
    pub fn enqueue(
        &self,
        conversation: &str,
        nonce: &str,
        text: &str,
        mode: proto::TurnMode,
        front: bool,
        own: bool,
    ) -> Result<()> {
        let seq = if front {
            "(SELECT COALESCE(MIN(seq), 1) - 1 FROM queue)"
        } else {
            "(SELECT COALESCE(MAX(seq), 0) + 1 FROM queue)"
        };
        self.0
            .execute(
                &format!(
                    "INSERT INTO queue(seq, conversation, nonce, text, mode, own) VALUES ({seq}, ?1, ?2, ?3, ?4, ?5)"
                ),
                params![conversation, nonce, text, mode.as_str(), own],
            )
            .map(drop)
    }

    /// Removes a waiting prompt of the bot; the conversation it waited in, or `None` if it was
    /// not waiting. A Continue that may have been sent can be pressed again then.
    pub fn dequeue(&self, bot: &str, nonce: &str) -> Result<Option<String>> {
        let conversation = self
            .0
            .query_row(
                "DELETE FROM queue WHERE nonce = ?2 AND conversation IN (SELECT id FROM conversations WHERE bot = ?1) \
                 RETURNING conversation",
                [bot, nonce],
                |r| r.get(0),
            )
            .optional()?;
        self.0.execute(
            "DELETE FROM ledger WHERE bot = ?1 AND nonce = ?2 AND state = 'uncertain' \
             AND nonce GLOB 'continue-*'",
            [bot, nonce],
        )?;
        Ok(conversation)
    }

    /// Reads the saved draft text and last-updated timestamp for `conversation`, if any.
    pub fn draft(&self, conversation: &str) -> Result<Option<(String, i64)>> {
        self.0
            .query_row(
                "SELECT text, updated_at FROM conversation_drafts WHERE conversation = ?1",
                [conversation],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
    }

    /// Saves or replaces the draft for `conversation`; an empty `text` deletes the row.
    pub fn set_draft(
        &self,
        bot: &str,
        conversation: &str,
        text: &str,
        updated_at: i64,
    ) -> Result<()> {
        if text.is_empty() {
            self.delete_draft(conversation)?;
            return Ok(());
        }
        self.0
            .execute(
                "INSERT INTO conversation_drafts(conversation, bot, text, updated_at) \
                 VALUES (?1, ?2, ?3, ?4) \
                 ON CONFLICT(conversation) DO UPDATE SET text = excluded.text, updated_at = excluded.updated_at",
                params![conversation, bot, text, updated_at],
            )
            .map(drop)
    }

    /// Deletes the saved draft for `conversation`, returning whether a row was removed.
    pub fn delete_draft(&self, conversation: &str) -> Result<bool> {
        let removed = self.0.execute(
            "DELETE FROM conversation_drafts WHERE conversation = ?1",
            [conversation],
        )?;
        Ok(removed > 0)
    }

    /// Stores a later turn; its id.
    pub fn add_later(
        &self,
        bot: &str,
        conversation: &str,
        due_ms: u64,
        note: &str,
        chain: u32,
        chat: Option<&LaterChat>,
    ) -> Result<i64> {
        self.0.execute(
            "INSERT INTO later(bot, conversation, due_ms, note, chain, chat_kind, chat, reply_to) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                bot,
                conversation,
                due_ms,
                note,
                chain,
                chat.map(|c| &c.kind),
                chat.map(|c| &c.chat),
                chat.and_then(|c| c.reply_to.as_ref())
            ],
        )?;
        Ok(self.0.last_insert_rowid())
    }

    /// Stores the later turn that goes on, in `mode`, with what a plan's limit stopped in
    /// `conversation`, in place of the one that waited there.
    pub fn set_resume(
        &self,
        bot: &str,
        conversation: &str,
        due_ms: u64,
        note: &str,
        chain: u32,
        mode: &str,
    ) -> Result<()> {
        let tx = self.0.unchecked_transaction()?;
        tx.execute(
            "DELETE FROM later WHERE conversation = ?1 AND resume IS NOT NULL",
            [conversation],
        )?;
        tx.execute(
            "INSERT INTO later(bot, conversation, due_ms, note, chain, resume) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![bot, conversation, due_ms, note, chain, mode],
        )?;
        tx.commit()
    }

    /// Removes the later turn that would go on with what a plan's limit stopped in
    /// `conversation`; whether there was one.
    pub fn drop_resume(&self, conversation: &str) -> Result<bool> {
        self.0
            .execute(
                "DELETE FROM later WHERE conversation = ?1 AND resume IS NOT NULL",
                [conversation],
            )
            .map(|n| n > 0)
    }

    /// The bot's waiting later turns, soonest first; those of one conversation if it is given.
    /// One the engine was given waits no more: it is kept only until its chat is answered.
    pub fn later(&self, bot: &str, conversation: Option<&str>) -> Result<Vec<Later>> {
        let mut stmt = self.0.prepare_cached(
            "SELECT id, conversation, due_ms, note, chain, resume, chat_kind, chat, reply_to FROM later \
             WHERE bot = ?1 AND (?2 IS NULL OR conversation = ?2) \
             AND NOT EXISTS (SELECT 1 FROM ledger WHERE ledger.bot = later.bot AND nonce = 'later-' || later.id) \
             ORDER BY due_ms, id",
        )?;
        stmt.query_map(params![bot, conversation], later_row)?
            .collect()
    }

    /// Every bot's later turns that are due at `now`, with their bot, soonest first.
    pub fn due_later(&self, now: u64, bot: Option<&str>) -> Result<Vec<(String, Later)>> {
        let mut stmt = self.0.prepare_cached(
            "SELECT id, conversation, due_ms, note, chain, resume, chat_kind, chat, reply_to, bot FROM later \
             WHERE due_ms <= ?1 AND (?2 IS NULL OR bot = ?2) ORDER BY due_ms, id",
        )?;
        stmt.query_map(params![now, bot], |r| Ok((r.get(9)?, later_row(r)?)))?
            .collect()
    }

    /// When the first later turn that is not due at `now` is.
    pub fn next_later(&self, now: u64) -> Result<Option<u64>> {
        self.0.query_row(
            "SELECT MIN(due_ms) FROM later WHERE due_ms > ?1",
            [now],
            |r| r.get(0),
        )
    }

    /// Removes a later turn of the bot; the conversation it was for, or `None` if it was not
    /// waiting.
    pub fn delete_later(&self, bot: &str, id: i64) -> Result<Option<String>> {
        self.0
            .query_row(
                "DELETE FROM later WHERE bot = ?1 AND id = ?2 RETURNING conversation",
                params![bot, id],
                |r| r.get(0),
            )
            .optional()
    }

    /// Stores a message; its number. `parent` is the message its sender was working on, if any.
    pub fn put_mail(&self, mail: NewMail) -> Result<i64> {
        self.0.execute(
            "INSERT INTO mail(from_bot, to_bot, text, state, at, parent, check_cmd, call, from_conversation, cap, round, request, in_room, for_run) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            params![
                mail.from,
                mail.to,
                mail.text,
                mail.state,
                mail.at,
                mail.parent,
                mail.check,
                mail.call,
                mail.from_conversation,
                mail.limit,
                mail.round,
                mail.request,
                mail.in_room,
                mail.for_run.map(json)
            ],
        )?;
        let seq = self.0.last_insert_rowid();
        if mail.request == 0 {
            self.0
                .execute("UPDATE mail SET request = seq WHERE seq = ?1", [seq])?;
        }
        Ok(seq)
    }

    /// The routine run the message `seq` was sent in, if it was sent in one.
    pub fn mail_run(&self, seq: i64) -> Result<Option<RunOf>> {
        let raw: Option<String> = self
            .0
            .query_row("SELECT for_run FROM mail WHERE seq = ?1", [seq], |r| {
                r.get(0)
            })
            .optional()?
            .flatten();
        raw.map(parse).transpose()
    }

    /// Counts `tokens` into what the routine used on `day`, and forgets its earlier days.
    pub fn add_routine_usage(
        &self,
        bot: &str,
        routine: &str,
        day: &str,
        tokens: u64,
    ) -> Result<()> {
        self.0.execute(
            "INSERT INTO routine_usage(bot, routine, day, tokens) VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT(bot, routine, day) DO UPDATE SET tokens = tokens + ?4",
            params![bot, routine, day, tokens],
        )?;
        self.0
            .execute(
                // Earlier days stay a month: a held notice is judged by the day it was held.
                "DELETE FROM routine_usage WHERE bot = ?1 AND routine = ?2 AND day < date(?3, '-30 days')",
                params![bot, routine, day],
            )
            .map(drop)
    }

    /// The tokens the routine used on `day`.
    pub fn routine_used(&self, bot: &str, routine: &str, day: &str) -> Result<u64> {
        let used = self
            .0
            .query_row(
                "SELECT tokens FROM routine_usage WHERE bot = ?1 AND routine = ?2 AND day = ?3",
                [bot, routine, day],
                |r| r.get(0),
            )
            .optional()?;
        Ok(used.unwrap_or(0))
    }

    /// Notes that the person is told of the routine's limit on `day`; `false`: they were before.
    pub fn tell_routine_limit_once(&self, bot: &str, routine: &str, day: &str) -> Result<bool> {
        let changed = self.0.execute(
            "INSERT INTO routine_usage(bot, routine, day, told) VALUES (?1, ?2, ?3, 1) \
             ON CONFLICT(bot, routine, day) DO UPDATE SET told = 1 WHERE told = 0",
            [bot, routine, day],
        )?;
        Ok(changed > 0)
    }

    /// The conversation the message `seq` was given to its worker in.
    pub fn set_mail_conversation(&self, seq: i64, conversation: &str) -> Result<()> {
        self.0
            .execute(
                "UPDATE mail SET to_conversation = ?2 WHERE seq = ?1",
                params![seq, conversation],
            )
            .map(drop)
    }

    /// Counts what a model request used for the message `seq`, and for every message it goes on
    /// from: a handover's cost holds what was handed on from it.
    pub fn add_mail_tokens(&self, seq: i64, tokens: u64, unreported: bool) -> Result<()> {
        self.0
            .execute(
                "WITH RECURSIVE up(seq, depth) AS (\
                     SELECT ?1, 1 \
                     UNION ALL \
                     SELECT m.parent, up.depth + 1 FROM mail m JOIN up ON m.seq = up.seq \
                     WHERE m.parent IS NOT NULL AND up.depth < 32\
                 ) \
                 UPDATE mail SET tokens = tokens + ?2, unreported = unreported OR ?3 \
                 WHERE seq IN (SELECT seq FROM up)",
                params![seq, tokens, unreported],
            )
            .map(drop)
    }

    /// All that was handed on from the message `seq`, directly or further down, answered or
    /// not. Bounded at 32 hops.
    pub fn mail_under(&self, seq: i64) -> Result<Vec<Mail>> {
        let mut stmt = self.0.prepare_cached(&format!(
            "WITH RECURSIVE under(seq, depth) AS (\
                 SELECT seq, 1 FROM mail WHERE parent = ?1 \
                 UNION ALL \
                 SELECT m.seq, under.depth + 1 FROM mail m JOIN under ON m.parent = under.seq \
                 WHERE under.depth < 32\
             ) \
             {MAIL} WHERE seq IN (SELECT seq FROM under) ORDER BY seq"
        ))?;
        stmt.query_map([seq], mail_row)?.collect()
    }

    /// Whether the message `seq`, or one it goes on from, was cancelled.
    pub fn mail_cancelled(&self, seq: i64) -> Result<bool> {
        self.0.query_row(
            "WITH RECURSIVE up(seq, depth) AS (\
                 SELECT ?1, 1 \
                 UNION ALL \
                 SELECT m.parent, up.depth + 1 FROM mail m JOIN up ON m.seq = up.seq \
                 WHERE m.parent IS NOT NULL AND up.depth < 32\
             ) \
             SELECT EXISTS(SELECT 1 FROM mail WHERE cancelled AND seq IN (SELECT seq FROM up))",
            [seq],
            |r| r.get(0),
        )
    }

    /// Marks `seq` as reached by a cancel, once; `open_below`: a part of it was still open.
    pub fn set_mail_cancelled(&self, seq: i64, open_below: bool, why: &str) -> Result<()> {
        self.0
            .execute(
                "UPDATE mail SET cancelled = CASE WHEN state != 'answered' THEN 1 \
                     WHEN ?2 THEN 2 ELSE 3 END, why = ?3 \
                 WHERE seq = ?1 AND cancelled = 0",
                params![seq, open_below, why],
            )
            .map(drop)
    }

    /// The handovers with something going on: not answered, their answer still to be read, or
    /// numbered in `busy` (a turn or a card works on them).
    pub fn live_mail(&self, busy: &[i64]) -> Result<Vec<Mail>> {
        let mut stmt = self.0.prepare_cached(&format!(
            "{MAIL} WHERE seq IN (\
                 SELECT seq FROM mail WHERE state IN ('waiting', 'working') \
                 UNION SELECT CAST(substr(nonce, 8) AS INTEGER) FROM queue \
                     WHERE nonce GLOB 'answer-*' \
                 UNION SELECT value FROM json_each(?1)) \
             ORDER BY seq"
        ))?;
        stmt.query_map([json(&busy)], mail_row)?.collect()
    }

    /// Whether the sender of `seq` has yet to hear, with the person's next message, that it was
    /// cancelled.
    pub fn set_mail_untold(&self, seq: i64, untold: bool) -> Result<()> {
        self.0
            .execute(
                "UPDATE mail SET untold = ?2 WHERE seq = ?1",
                params![seq, untold],
            )
            .map(drop)
    }

    /// The cancelled messages the bot `from` sent in `conversation` and was not told of.
    pub fn untold_mail(&self, from: &str, conversation: &str) -> Result<Vec<Mail>> {
        let mut stmt = self.0.prepare_cached(&format!(
            "{MAIL} WHERE untold AND from_bot = ?1 AND from_conversation = ?2 ORDER BY seq"
        ))?;
        stmt.query_map([from, conversation], mail_row)?.collect()
    }

    /// How many messages the request `request` has led to.
    pub fn request_size(&self, request: i64) -> Result<usize> {
        self.0.query_row(
            "SELECT count(*) FROM mail WHERE request = ?1",
            [request],
            |r| r.get::<_, i64>(0).map(|n| n as usize),
        )
    }

    /// Whether a prompt of this nonce waits in a queue.
    pub fn queued(&self, nonce: &str) -> Result<bool> {
        self.0.query_row(
            "SELECT EXISTS(SELECT 1 FROM queue WHERE nonce = ?1)",
            [nonce],
            |r| r.get(0),
        )
    }

    /// Takes out of the queues what was written in the room `room` to a bot not in `stay`; each
    /// bot and conversation it was taken from.
    pub fn drop_room_prompts(&self, room: &str, stay: &[String]) -> Result<Vec<(String, String)>> {
        let mut stmt = self.0.prepare_cached(
            "SELECT c.bot, q.conversation, q.nonce FROM queue q \
             JOIN conversations c ON c.id = q.conversation \
             JOIN room r ON q.nonce = 'room-' || r.seq WHERE r.project = ?1",
        )?;
        let waiting = stmt
            .query_map([room], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<Vec<(String, String, String)>>>()?;
        let mut gone = Vec::new();
        for (bot, conversation, nonce) in waiting {
            if !stay.contains(&bot) {
                self.0.execute(
                    "DELETE FROM queue WHERE conversation = ?1 AND nonce = ?2",
                    [&conversation, &nonce],
                )?;
                gone.push((bot, conversation));
            }
        }
        Ok(gone)
    }

    /// The rooms of chosen bots, oldest first, with the bots that are still there.
    pub fn rooms(&self) -> Result<Vec<Room>> {
        let mut stmt = self
            .0
            .prepare_cached("SELECT id, name, bots, lead FROM rooms ORDER BY rowid")?;
        let mut rooms: Vec<Room> = stmt
            .query_map([], |r| {
                Ok(Room {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    bots: parse(r.get(2)?)?,
                    lead: r.get(3)?,
                })
            })?
            .collect::<Result<_>>()?;
        for room in &mut rooms {
            let mut there = Vec::with_capacity(room.bots.len());
            for id in std::mem::take(&mut room.bots) {
                if self.bot(&id)?.is_some() {
                    there.push(id);
                }
            }
            room.bots = there;
            room.lead = room.lead.take().filter(|l| room.bots.contains(l));
        }
        Ok(rooms)
    }

    pub fn put_room_of_bots(&self, room: &Room) -> Result<()> {
        self.0
            .execute(
                "INSERT INTO rooms(id, name, bots, lead) VALUES (?1, ?2, ?3, ?4) \
                 ON CONFLICT(id) DO UPDATE SET name = ?2, bots = ?3, lead = ?4",
                params![room.id, room.name, json(&room.bots), room.lead],
            )
            .map(drop)
    }

    /// Removes a room of chosen bots and what was said in it.
    pub fn delete_room_of_bots(&self, id: &str) -> Result<bool> {
        let tx = self.0.unchecked_transaction()?;
        tx.execute("DELETE FROM room WHERE project = ?1", [id])?;
        let there = tx.execute("DELETE FROM rooms WHERE id = ?1", [id])? > 0;
        tx.commit()?;
        Ok(there)
    }

    /// Keeps how the acceptance command of the message `seq` stands.
    pub fn set_acceptance(&self, seq: i64, state: &str, note: &str, output: &str) -> Result<()> {
        self.0
            .execute(
                "UPDATE mail SET check_state = ?2, check_note = ?3, check_out = ?4 WHERE seq = ?1",
                params![seq, state, note, output],
            )
            .map(drop)
    }

    /// Only the state of the acceptance command, as `set_acceptance` left the rest.
    pub fn set_acceptance_state(&self, seq: i64, state: &str) -> Result<()> {
        self.0
            .execute(
                "UPDATE mail SET check_state = ?2 WHERE seq = ?1",
                params![seq, state],
            )
            .map(drop)
    }

    /// The bots that asked for the work the message `seq` is: its sender, then the sender of the
    /// message that sender was working on, and so on; nearest first. A bot that was deleted is
    /// not in it (its messages went with it). Bounded at 32 hops so even a corrupted cycle ends.
    pub fn mail_askers(&self, seq: i64) -> Result<Vec<String>> {
        let mut stmt = self.0.prepare_cached(
            "WITH RECURSIVE up(seq, bot, parent, depth) AS (\
                 SELECT seq, from_bot, parent, 1 FROM mail WHERE seq = ?1 \
                 UNION ALL \
                 SELECT m.seq, m.from_bot, m.parent, up.depth + 1 \
                 FROM mail m JOIN up ON m.seq = up.parent \
                 WHERE up.depth < 32\
             ) \
             SELECT bot FROM up ORDER BY depth ASC",
        )?;
        stmt.query_map([seq], |r| r.get(0))?.collect()
    }

    pub fn mail(&self, seq: i64) -> Result<Option<Mail>> {
        self.0
            .query_row(&format!("{MAIL} WHERE seq = ?1"), [seq], mail_row)
            .optional()
    }

    /// The messages in `state`, oldest first; for one bot `to` if given.
    pub fn mail_in(&self, state: &str, to: Option<&str>) -> Result<Vec<Mail>> {
        let mut stmt = self.0.prepare_cached(&format!(
            "{MAIL} WHERE state = ?1 AND (?2 IS NULL OR to_bot = ?2) ORDER BY seq"
        ))?;
        stmt.query_map(params![state, to], mail_row)?.collect()
    }

    /// The last 50 messages the bot sent or got, and however old those it sent with one of
    /// `calls` and those numbered in `seqs`: what a conversation on screen shows. Oldest first.
    /// Without the newest that lost their words with a deleted conversation.
    pub fn mail_of(&self, bot: &str, calls: &[String], seqs: &[i64]) -> Result<Vec<Mail>> {
        let mut stmt = self.0.prepare_cached(&format!(
            "{MAIL} WHERE seq IN (\
                 SELECT seq FROM mail WHERE (from_bot = ?1 OR to_bot = ?1) AND text != '' \
                 ORDER BY seq DESC LIMIT 50) \
             OR (from_bot = ?1 AND call IN (SELECT value FROM json_each(?2))) \
             OR ((from_bot = ?1 OR to_bot = ?1) AND seq IN (SELECT value FROM json_each(?3))) \
             ORDER BY seq"
        ))?;
        stmt.query_map(params![bot, json(&calls), json(&seqs)], mail_row)?
            .collect()
    }

    pub fn set_mail(
        &self,
        seq: i64,
        state: &str,
        answer: Option<&str>,
        error: Option<&str>,
    ) -> Result<()> {
        self.0
            .execute(
                "UPDATE mail SET state = ?2, answer = ?3, error = ?4 WHERE seq = ?1",
                params![seq, state, answer, error],
            )
            .map(drop)
    }

    pub fn put_question(&self, conversation: &str, question: &str, entry: &Value) -> Result<()> {
        self.0
            .execute(
                "INSERT OR REPLACE INTO questions(conversation, question, entry) VALUES (?1, ?2, ?3)",
                params![conversation, question, json(entry)],
            )
            .map(drop)
    }

    /// Removes an open question; `false` if it was not open.
    pub fn take_question(&self, conversation: &str, question: &str) -> Result<bool> {
        Ok(self.0.execute(
            "DELETE FROM questions WHERE conversation = ?1 AND question = ?2",
            [conversation, question],
        )? > 0)
    }

    pub fn questions(&self, conversation: &str) -> Result<Vec<Value>> {
        let mut stmt = self
            .0
            .prepare_cached("SELECT entry FROM questions WHERE conversation = ?1 ORDER BY rowid")?;
        stmt.query_map([conversation], |r| parse(r.get(0)?))?
            .collect()
    }

    /// The person has looked at the conversation up to its newest entry. `false` when they had
    /// already.
    pub fn mark_seen(&self, conversation: &str) -> Result<bool> {
        Ok(self.0.execute(
            "INSERT INTO seen(conversation, seq) SELECT ?1, COALESCE(max(seq), 0) FROM transcript WHERE conversation = ?1 \
             ON CONFLICT(conversation) DO UPDATE SET seq = excluded.seq WHERE seq < excluded.seq",
            [conversation],
        )? > 0)
    }

    /// The `turn_end` entry of the last turn that ended after the person last looked at the
    /// conversation; `None` when it was the person who stopped it.
    pub fn unseen_end(&self, conversation: &str) -> Result<Option<Value>> {
        let end: Option<String> = self
            .0
            .query_row(
                "SELECT entry FROM transcript WHERE conversation = ?1 \
                 AND seq > COALESCE((SELECT seq FROM seen WHERE conversation = ?1), 0) \
                 AND json_extract(entry, '$.type') = 'turn_end' ORDER BY seq DESC LIMIT 1",
                [conversation],
                |r| r.get(0),
            )
            .optional()?;
        let end: Option<Value> = end.map(parse).transpose()?;
        Ok(end.filter(|e| e["reason"] != "aborted"))
    }

    /// When the conversation last changed, and the last line of the bot's latest reply in it.
    // shortcut: looks at the last 200 entries only; a reply further back is not shown.
    pub fn tail(&self, conversation: &str) -> Result<(u64, String)> {
        let mut stmt = self.0.prepare_cached(
            "SELECT at, entry FROM transcript WHERE conversation = ?1 ORDER BY seq DESC LIMIT 200",
        )?;
        let (mut at, mut said, mut reading) = (0, Vec::new(), false);
        for row in stmt.query_map([conversation], |r| {
            Ok((r.get::<_, u64>(0)?, parse::<Value>(r.get(1)?)?))
        })? {
            let (when, entry) = row?;
            at = at.max(when);
            match entry["type"].as_str() {
                Some("text") => {
                    reading = true;
                    said.push(entry["delta"].as_str().unwrap_or_default().to_owned());
                }
                // The reply is the run of text just before it; a prompt is an older turn.
                Some("prompt") => break,
                _ if reading => break,
                _ => {}
            }
        }
        said.reverse();
        let said = said.concat();
        let last = said
            .lines()
            .map(str::trim)
            .rfind(|l| !l.is_empty())
            .unwrap_or_default();
        Ok((at, last.chars().take(300).collect()))
    }

    /// Whether a question is open in any conversation of the bot.
    pub fn has_questions(&self, bot: &str) -> Result<bool> {
        self.0.query_row(
            "SELECT EXISTS(SELECT 1 FROM questions q JOIN conversations c ON c.id = q.conversation WHERE c.bot = ?1)",
            [bot],
            |r| r.get(0),
        )
    }

    /// The bot's engine stopped: none of its conversations has an open question.
    pub fn clear_questions(&self, bot: &str) -> Result<()> {
        self.0
            .execute(
                "DELETE FROM questions WHERE conversation IN (SELECT id FROM conversations WHERE bot = ?1)",
                [bot],
            )
            .map(drop)
    }

    fn migrate_routine_token(&self, bot: &str, stored: &mut StoredRoutine) -> bool {
        let Some(tok) = stored.routine.hook_token.clone().filter(|t| !t.is_empty()) else {
            return false;
        };
        let Some(id) = stored.routine.id.clone() else {
            return false;
        };
        let account = keychain::routine_hook_token_account(bot, &id);
        let kept = keychain::put(&account, &tok).and_then(|()| keychain::get(&account));
        if !matches!(kept, Ok(Some(back)) if back == tok) {
            return false;
        }
        let hash = token_hash(&tok);
        let mut scrubbed = stored.routine.clone();
        scrubbed.hook_token = None;
        let replacement = StoredRoutine {
            routine: scrubbed,
            hook_token_hash: Some(hash.clone()),
            starting: stored.starting.clone(),
        };
        if self
            .0
            .execute(
                "UPDATE routines SET routine = ?3 WHERE bot = ?1 AND id = ?2",
                params![bot, id, json(&replacement)],
            )
            .is_ok()
        {
            stored.hook_token_hash = Some(hash);
            return true;
        }
        false
    }

    pub fn routines(&self, bot: &str) -> Result<Vec<Routine>> {
        let rows: Vec<StoredRoutine> = {
            let mut stmt = self.0.prepare_cached(
                "SELECT routine, webhook_hmac_header, webhook_rate_limit FROM routines WHERE bot = ?1",
            )?;
            stmt.query_map([bot], |r| {
                parse_stored_routine(r.get(0)?, r.get(1)?, r.get(2)?)
            })?
            .collect::<Result<_>>()?
        };
        let mut migrated = false;
        let mut out = Vec::with_capacity(rows.len());
        for mut stored in rows {
            if stored
                .routine
                .hook_token
                .as_deref()
                .is_some_and(|t| !t.is_empty())
            {
                migrated |= self.migrate_routine_token(bot, &mut stored);
            } else if stored.routine.webhook
                && let Some(id) = stored.routine.id.as_deref()
            {
                let account = keychain::routine_hook_token_account(bot, id);
                stored.routine.hook_token = kc(keychain::get(&account))?.filter(|t| !t.is_empty());
                // It could not be read when a backup was restored: what is shown has to answer.
                if stored.hook_token_hash.is_none() {
                    migrated |= self.migrate_routine_token(bot, &mut stored);
                }
            }
            out.push(stored.routine);
        }
        if migrated {
            let _ = self
                .0
                .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
        }
        Ok(out)
    }

    /// Like `routines`, without reading webhook tokens from the Keychain.
    pub fn routines_without_tokens(&self, bot: &str) -> Result<Vec<Routine>> {
        let mut stmt = self.0.prepare_cached(
            "SELECT routine, webhook_hmac_header, webhook_rate_limit FROM routines WHERE bot = ?1",
        )?;
        stmt.query_map([bot], |r| {
            Ok(parse_stored_routine(r.get(0)?, r.get(1)?, r.get(2)?)?.routine)
        })?
        .collect()
    }

    /// Every routine across all bots, without reading webhook tokens from the Keychain.
    pub fn all_routines(&self) -> Result<Vec<(String, Routine)>> {
        let mut stmt = self.0.prepare_cached(
            "SELECT bot, routine, webhook_hmac_header, webhook_rate_limit FROM routines",
        )?;
        stmt.query_map([], |r| {
            Ok((
                r.get(0)?,
                parse_stored_routine(r.get(1)?, r.get(2)?, r.get(3)?)?.routine,
            ))
        })?
        .collect()
    }

    /// Finds the enabled webhook routine whose token matches `token`, using constant-time SHA-256
    /// comparison without reading the Keychain per request.
    pub fn routine_by_hook_token(&self, token: &str) -> Result<Option<(String, Routine)>> {
        if token.is_empty() {
            return Ok(None);
        }
        let want = token_hash(token);
        let rows: Vec<(String, StoredRoutine)> = {
            let mut stmt = self.0.prepare_cached(
                "SELECT bot, routine, webhook_hmac_header, webhook_rate_limit FROM routines",
            )?;
            stmt.query_map([], |r| {
                Ok((
                    r.get(0)?,
                    parse_stored_routine(r.get(1)?, r.get(2)?, r.get(3)?)?,
                ))
            })?
            .collect::<Result<_>>()?
        };
        for (bot, mut stored) in rows {
            if !stored.routine.enabled || !stored.routine.webhook {
                continue;
            }
            if let Some(legacy) = stored
                .routine
                .hook_token
                .as_deref()
                .filter(|t| !t.is_empty())
            {
                if hashes_equal(&token_hash(legacy), &want) {
                    if self.migrate_routine_token(&bot, &mut stored) {
                        let _ = self
                            .0
                            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
                    }
                    return Ok(Some((bot, stored.routine)));
                }
                continue;
            }
            if let Some(hash) = stored.hook_token_hash.as_deref()
                && hashes_equal(hash, &want)
            {
                return Ok(Some((bot, stored.routine)));
            }
        }
        Ok(None)
    }

    /// Stores a routine's webhook HMAC signing secret strictly in the Keychain (never in `app.db`).
    pub fn set_routine_webhook_secret(&self, bot: &str, id: &str, secret: &str) -> Result<()> {
        kc(keychain::put_webhook_secret(bot, id, secret))
    }

    /// Deletes a routine's webhook HMAC signing secret from the Keychain.
    pub fn delete_routine_webhook_secret(&self, bot: &str, id: &str) -> Result<()> {
        kc(keychain::delete_webhook_secret(bot, id))
    }

    /// Whether `delivery_id` was already processed for `(bot, routine)` within the deduplication
    /// TTL window (`WEBHOOK_DELIVERY_TTL_MS`).
    pub fn has_webhook_delivery(
        &self,
        bot: &str,
        routine: &str,
        delivery_id: &str,
        now_ms: u64,
    ) -> Result<bool> {
        let cutoff = now_ms.saturating_sub(WEBHOOK_DELIVERY_TTL_MS) as i64;
        let seen: Option<i64> = self
            .0
            .query_row(
                "SELECT 1 FROM webhook_deliveries WHERE bot = ?1 AND routine = ?2 AND delivery_id = ?3 AND seen_at > ?4",
                params![bot, routine, delivery_id, cutoff],
                |r| r.get(0),
            )
            .optional()?;
        Ok(seen.is_some())
    }

    /// Records `delivery_id` for `(bot, routine)` at `now_ms`, pruning entries older than
    /// `WEBHOOK_DELIVERY_TTL_MS` and capping rows per routine at `MAX_WEBHOOK_DELIVERIES_PER_ROUTINE`.
    pub fn record_webhook_delivery(
        &self,
        bot: &str,
        routine: &str,
        delivery_id: &str,
        now_ms: u64,
    ) -> Result<()> {
        let cutoff = now_ms.saturating_sub(WEBHOOK_DELIVERY_TTL_MS) as i64;
        let tx = self.0.unchecked_transaction()?;
        tx.execute(
            "INSERT OR REPLACE INTO webhook_deliveries(bot, routine, delivery_id, seen_at) VALUES (?1, ?2, ?3, ?4)",
            params![bot, routine, delivery_id, now_ms as i64],
        )?;
        tx.execute(
            "DELETE FROM webhook_deliveries WHERE bot = ?1 AND routine = ?2 AND seen_at <= ?3",
            params![bot, routine, cutoff],
        )?;
        tx.execute(
            "DELETE FROM webhook_deliveries WHERE bot = ?1 AND routine = ?2 AND rowid NOT IN (\
                SELECT rowid FROM webhook_deliveries WHERE bot = ?1 AND routine = ?2 \
                ORDER BY seen_at DESC, rowid DESC LIMIT ?3\
            )",
            params![bot, routine, MAX_WEBHOOK_DELIVERIES_PER_ROUTINE as i64],
        )?;
        tx.commit()
    }

    /// Creates or replaces by `routine.id`, which must be set.
    pub fn put_routine(&self, bot: &str, routine: &Routine) -> Result<()> {
        let id = routine.id.as_deref().expect("stored routines have an id");
        let old: Option<StoredRoutine> = self
            .0
            .query_row(
                "SELECT routine, webhook_hmac_header, webhook_rate_limit FROM routines WHERE bot = ?1 AND id = ?2",
                [bot, id],
                |r| parse_stored_routine(r.get(0)?, r.get(1)?, r.get(2)?),
            )
            .optional()?;
        let old_hash = old.as_ref().and_then(|o| o.hook_token_hash.clone());
        let mut stored_routine = routine.clone();
        let hook_token_hash = if routine.webhook {
            if let Some(tok) = routine.hook_token.as_deref().filter(|t| !t.is_empty()) {
                let hash = token_hash(tok);
                let kept = keep(&keychain::routine_hook_token_account(bot, id), tok)?;
                stored_routine.hook_token = kept;
                Some(hash)
            } else {
                stored_routine.hook_token = old.as_ref().and_then(|o| o.routine.hook_token.clone());
                old_hash.clone()
            }
        } else {
            if old
                .as_ref()
                .is_some_and(|o| o.hook_token_hash.is_some() || o.routine.webhook)
            {
                keep(&keychain::routine_hook_token_account(bot, id), "")?;
            }
            if old.as_ref().is_some_and(|o| o.routine.has_webhook_secret) {
                kc(keychain::delete_webhook_secret(bot, id))?;
            }
            stored_routine.hook_token = None;
            stored_routine.has_webhook_secret = false;
            stored_routine.webhook_hmac_header = None;
            stored_routine.webhook_rate_limit = None;
            None
        };
        let clear_deliveries =
            !routine.webhook || (old_hash.is_some() && old_hash != hook_token_hash);
        if clear_deliveries {
            self.0.execute(
                "DELETE FROM webhook_deliveries WHERE bot = ?1 AND routine = ?2",
                [bot, id],
            )?;
        }
        let hmac_header = stored_routine.webhook_hmac_header.clone();
        let rate_limit = stored_routine.webhook_rate_limit.map(i64::from);
        let stored = StoredRoutine {
            routine: stored_routine,
            hook_token_hash,
            starting: old.and_then(|o| o.starting),
        };
        self.0
            .execute(
                "INSERT OR REPLACE INTO routines(bot, id, routine, webhook_hmac_header, webhook_rate_limit) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![bot, id, json(&stored), hmac_header, rate_limit],
            )
            .map(drop)
    }

    /// Starts a change of several rows that is kept whole or not at all: `commit` or
    /// `rollback` ends it.
    pub fn begin(&self) -> Result<()> {
        self.0.execute_batch("BEGIN IMMEDIATE")
    }

    pub fn commit(&self) -> Result<()> {
        self.0.execute_batch("COMMIT")
    }

    pub fn rollback(&self) -> Result<()> {
        self.0.execute_batch("ROLLBACK")
    }

    /// Deletes a routine, its past runs and webhook deliveries, and forgets its Keychain secrets.
    pub fn delete_routine(&self, bot: &str, id: &str) -> Result<bool> {
        let row: Option<String> = self
            .0
            .query_row(
                "SELECT routine FROM routines WHERE bot = ?1 AND id = ?2",
                [bot, id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(raw) = row else {
            return Ok(false);
        };
        if let Ok(stored) = parse::<StoredRoutine>(raw) {
            if stored.hook_token_hash.is_some() || stored.routine.webhook {
                kc(keychain::delete(&keychain::routine_hook_token_account(
                    bot, id,
                )))?;
            }
            if stored.routine.has_webhook_secret {
                kc(keychain::delete_webhook_secret(bot, id))?;
            }
        }
        self.0.execute(
            "DELETE FROM routine_runs WHERE bot = ?1 AND routine = ?2",
            [bot, id],
        )?;
        self.delete_miss(bot, id)?;
        self.0.execute(
            "DELETE FROM routine_usage WHERE bot = ?1 AND routine = ?2",
            [bot, id],
        )?;
        self.0.execute(
            "DELETE FROM webhook_deliveries WHERE bot = ?1 AND routine = ?2",
            [bot, id],
        )?;
        self.0.execute(
            "DELETE FROM routine_dedup WHERE bot = ?1 AND routine = ?2",
            [bot, id],
        )?;
        self.0.execute(
            "DELETE FROM routine_notepad WHERE bot = ?1 AND routine = ?2",
            [bot, id],
        )?;
        Ok(self
            .0
            .execute("DELETE FROM routines WHERE bot = ?1 AND id = ?2", [bot, id])?
            > 0)
    }

    /// Reads all notepad entries for `(bot, routine)`, sorted by key ascending.
    pub fn routine_notepad(&self, bot: &str, routine: &str) -> Result<Vec<NotepadEntry>> {
        let mut stmt = self.0.prepare_cached(
            "SELECT key, value, updated_at FROM routine_notepad \
             WHERE bot = ?1 AND routine = ?2 ORDER BY key ASC",
        )?;
        stmt.query_map([bot, routine], |r| {
            Ok(NotepadEntry {
                key: r.get(0)?,
                value: r.get(1)?,
                updated_at: r.get(2)?,
            })
        })?
        .collect()
    }

    /// Sets (`Some(value)`) or deletes (`None`, idempotent) one key in a routine's durable
    /// notepad, enforcing key syntax, per-value/total byte limits, 32-key cap, and routine
    /// existence inside a transaction.
    pub fn set_routine_notepad(
        &self,
        bot: &str,
        routine: &str,
        key: &str,
        value: Option<&str>,
        now: u64,
    ) -> std::result::Result<(), NotepadError> {
        if !valid_notepad_key(key) {
            return Err(NotepadError::Invalid(format!(
                "notepad `key` must be 1 to {MAX_NOTEPAD_KEY} ASCII characters in [A-Za-z0-9._-]"
            )));
        }
        if let Some(val) = value
            && val.len() > MAX_NOTEPAD_VALUE
        {
            return Err(NotepadError::Invalid(format!(
                "notepad `value` exceeds {MAX_NOTEPAD_VALUE} bytes"
            )));
        }
        let tx = self.0.unchecked_transaction().map_err(NotepadError::Db)?;
        let exists: bool = tx
            .prepare_cached("SELECT 1 FROM routines WHERE bot = ?1 AND id = ?2")
            .map_err(NotepadError::Db)?
            .exists([bot, routine])
            .map_err(NotepadError::Db)?;
        if !exists {
            return Err(NotepadError::NotFound);
        }
        let Some(val) = value else {
            tx.execute(
                "DELETE FROM routine_notepad WHERE bot = ?1 AND routine = ?2 AND key = ?3",
                params![bot, routine, key],
            )
            .map_err(NotepadError::Db)?;
            tx.commit().map_err(NotepadError::Db)?;
            return Ok(());
        };
        let mut existing_count: usize = 0;
        let mut existing_total: usize = 0;
        let mut replacing_len: Option<usize> = None;
        {
            let mut stmt = tx
                .prepare_cached(
                    "SELECT key, value FROM routine_notepad WHERE bot = ?1 AND routine = ?2",
                )
                .map_err(NotepadError::Db)?;
            let mut rows = stmt.query([bot, routine]).map_err(NotepadError::Db)?;
            while let Some(row) = rows.next().map_err(NotepadError::Db)? {
                let k: String = row.get(0).map_err(NotepadError::Db)?;
                let v: String = row.get(1).map_err(NotepadError::Db)?;
                existing_count += 1;
                existing_total += v.len();
                if k == key {
                    replacing_len = Some(v.len());
                }
            }
        }
        if replacing_len.is_none() && existing_count >= MAX_NOTEPAD_KEYS {
            return Err(NotepadError::Invalid(format!(
                "routine notepad has at most {MAX_NOTEPAD_KEYS} keys"
            )));
        }
        let new_total = existing_total
            .saturating_sub(replacing_len.unwrap_or(0))
            .saturating_add(val.len());
        if new_total > MAX_NOTEPAD_TOTAL {
            return Err(NotepadError::Invalid(format!(
                "routine notepad total exceeds {MAX_NOTEPAD_TOTAL} bytes"
            )));
        }
        tx.execute(
            "INSERT INTO routine_notepad(bot, routine, key, value, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5) \
             ON CONFLICT(bot, routine, key) DO UPDATE SET value = ?4, updated_at = ?5",
            params![bot, routine, key, val, now],
        )
        .map_err(NotepadError::Db)?;
        tx.commit().map_err(NotepadError::Db)?;
        Ok(())
    }

    /// Stores `routine` together with its `last_run` as a past run, in one transaction: a crash
    /// cannot keep the run and lose the routine's next slot. `folds`: the run is a skip that
    /// takes the place of the newest one, if that is a skip of the same reason.
    pub fn put_run(&self, bot: &str, routine: &Routine, folds: bool) -> Result<()> {
        let id = routine.id.as_deref().expect("stored routines have an id");
        let run = routine.last_run.as_ref().expect("the run to record");
        let tx = self.0.unchecked_transaction()?;
        if !(folds && self.replace_skip(bot, id, run)?) {
            self.add_run(bot, id, run)?;
        }
        self.put_routine(bot, routine)?;
        tx.commit()
    }

    /// Keeps `run` beside the routine while its precheck runs, for `lost_starts` to find if the
    /// service stops meanwhile; `None` once that start is settled.
    pub fn set_starting(&self, bot: &str, routine: &str, run: Option<&RoutineRun>) -> Result<()> {
        self.0
            .execute(
                "UPDATE routines SET routine = CASE WHEN ?3 IS NULL \
                 THEN json_remove(routine, '$.starting') \
                 ELSE json_set(routine, '$.starting', json(?3)) END \
                 WHERE bot = ?1 AND id = ?2",
                params![bot, routine, run.map(json)],
            )
            .map(drop)
    }

    /// The starts that waited for their precheck when the service stopped, by bot and routine.
    pub fn lost_starts(&self) -> Result<Vec<(String, String, RoutineRun)>> {
        let mut stmt = self.0.prepare(
            "SELECT bot, id, json_extract(routine, '$.starting') FROM routines \
             WHERE json_extract(routine, '$.starting') IS NOT NULL",
        )?;
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, parse(r.get(2)?)?)))?
            .collect()
    }

    /// The run of a routine that has `run_id`.
    pub fn run(&self, bot: &str, routine: &str, run_id: &str) -> Result<Option<RoutineRun>> {
        self.0
            .query_row(
                "SELECT run FROM routine_runs WHERE bot = ?1 AND routine = ?2 \
                 AND json_extract(run, '$.runId') = ?3",
                [bot, routine, run_id],
                |r| parse(r.get(0)?),
            )
            .optional()
    }

    /// Puts `run`, which has a run id, in place of the run of that id: in the history, and as
    /// the routine's last run if no later one took that place.
    pub fn end_run(&self, bot: &str, routine: &str, run: &RoutineRun) -> Result<()> {
        let tx = self.0.unchecked_transaction()?;
        let values = params![bot, routine, run.run_id, json(run)];
        tx.execute(
            "UPDATE routine_runs SET run = ?4 WHERE bot = ?1 AND routine = ?2 \
             AND json_extract(run, '$.runId') = ?3",
            values,
        )?;
        tx.execute(
            "UPDATE routines SET routine = json_set(routine, '$.lastRun', json(?4)) \
             WHERE bot = ?1 AND id = ?2 AND json_extract(routine, '$.lastRun.runId') = ?3",
            values,
        )?;
        tx.commit()
    }

    /// Adds a run to a routine's history, which keeps the newest `MAX_RUNS` and, older than
    /// those, the newest `KEPT_FINISHED` that ended and used tokens.
    fn add_run(&self, bot: &str, routine: &str, run: &RoutineRun) -> Result<()> {
        self.0.execute(
            "INSERT INTO routine_runs(bot, routine, run) VALUES (?1, ?2, ?3)",
            params![bot, routine, json(run)],
        )?;
        self.0
            .execute(
                "DELETE FROM routine_runs WHERE bot = ?1 AND routine = ?2 AND seq <=
                 (SELECT seq FROM routine_runs WHERE bot = ?1 AND routine = ?2 ORDER BY seq DESC LIMIT 1 OFFSET ?3)
                 AND seq NOT IN (SELECT seq FROM routine_runs WHERE bot = ?1 AND routine = ?2
                     AND json_extract(run, '$.outcome') IN ('done', 'silent')
                     AND COALESCE(json_extract(run, '$.tokens.input'), 0) + COALESCE(json_extract(run, '$.tokens.output'), 0) > 0
                     ORDER BY seq DESC LIMIT ?4)",
                params![bot, routine, MAX_RUNS, KEPT_FINISHED],
            )
            .map(drop)
    }

    /// Puts the skip `run` in the place of the newest one, only if that one is a skip of the same
    /// reason: a run that started is never replaced. Says whether it did.
    fn replace_skip(&self, bot: &str, routine: &str, run: &RoutineRun) -> Result<bool> {
        let replaced = self.0.execute(
            "UPDATE routine_runs SET run = ?3 WHERE seq =
             (SELECT max(seq) FROM routine_runs WHERE bot = ?1 AND routine = ?2)
             AND json_extract(run, '$.outcome') = 'skipped'
             AND json_extract(run, '$.reason') IS json_extract(?3, '$.reason')
             AND (json_extract(run, '$.dueAtMs') IS NULL) = (json_extract(?3, '$.dueAtMs') IS NULL)",
            params![bot, routine, json(run)],
        )?;
        Ok(replaced > 0)
    }

    /// The times a routine did not run that wait for the person.
    pub fn miss(&self, bot: &str, routine: &str) -> Result<Option<Miss>> {
        self.0
            .query_row(
                "SELECT miss FROM routine_miss WHERE bot = ?1 AND routine = ?2",
                [bot, routine],
                |r| parse(r.get(0)?),
            )
            .optional()
    }

    /// Every one of them, by bot and routine.
    pub fn misses(&self) -> Result<Vec<(String, String, Miss)>> {
        let mut stmt = self
            .0
            .prepare_cached("SELECT bot, routine, miss FROM routine_miss")?;
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, parse(r.get(2)?)?)))?
            .collect()
    }

    pub fn put_miss(&self, bot: &str, routine: &str, miss: &Miss) -> Result<()> {
        self.0
            .execute(
                "INSERT INTO routine_miss(bot, routine, miss) VALUES (?1, ?2, ?3) \
                 ON CONFLICT(bot, routine) DO UPDATE SET miss = ?3",
                params![bot, routine, json(miss)],
            )
            .map(drop)
    }

    /// Whether there was one.
    pub fn delete_miss(&self, bot: &str, routine: &str) -> Result<bool> {
        let gone = self.0.execute(
            "DELETE FROM routine_miss WHERE bot = ?1 AND routine = ?2",
            [bot, routine],
        )?;
        Ok(gone > 0)
    }

    /// Whether to keep the Mac awake, and also on battery.
    pub fn keep_awake(&self) -> Result<(bool, bool)> {
        Ok(self
            .0
            .query_row(
                "SELECT enabled, on_battery FROM keep_awake WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .unwrap_or_default())
    }

    pub fn set_keep_awake(&self, enabled: bool, on_battery: bool) -> Result<()> {
        self.0
            .execute(
                "INSERT INTO keep_awake(id, enabled, on_battery) VALUES (1, ?1, ?2) \
                 ON CONFLICT(id) DO UPDATE SET enabled = ?1, on_battery = ?2",
                [enabled, on_battery],
            )
            .map(drop)
    }

    /// A routine's past runs, newest first.
    pub fn runs(&self, bot: &str, routine: &str) -> Result<Vec<RoutineRun>> {
        let mut stmt = self.0.prepare_cached(
            "SELECT run FROM routine_runs WHERE bot = ?1 AND routine = ?2 ORDER BY seq DESC",
        )?;
        stmt.query_map([bot, routine], |r| parse(r.get(0)?))?
            .collect()
    }

    /// Whether `hash` (a SHA-256 hex digest) appears in the newest `keep` dedup entries for
    /// `(bot, routine)`.
    pub fn has_dedup_hash(
        &self,
        bot: &str,
        routine: &str,
        hash: &str,
        keep: usize,
    ) -> Result<bool> {
        let keep = keep.min(MAX_DEDUP_HISTORY);
        if keep == 0 {
            return Ok(false);
        }
        let found: i64 = self.0.query_row(
            "SELECT EXISTS(
                SELECT 1 FROM (
                    SELECT hash FROM routine_dedup
                    WHERE bot = ?1 AND routine = ?2
                    ORDER BY seq DESC
                    LIMIT ?3
                ) WHERE hash = ?4
            )",
            params![bot, routine, keep as i64, hash],
            |r| r.get(0),
        )?;
        Ok(found != 0)
    }

    /// Records a SHA-256 watch digest for `(bot, routine)` and prunes older rows to keep at most
    /// `keep` (`1..=50`) newest entries.
    pub fn record_dedup_hash(
        &self,
        bot: &str,
        routine: &str,
        hash: &str,
        at_ms: u64,
        keep: usize,
    ) -> Result<()> {
        let keep = keep.clamp(1, MAX_DEDUP_HISTORY) as i64;
        self.0.execute(
            "INSERT INTO routine_dedup(bot, routine, hash, at_ms) VALUES (?1, ?2, ?3, ?4)",
            params![bot, routine, hash, at_ms as i64],
        )?;
        self.0
            .execute(
                "DELETE FROM routine_dedup WHERE bot = ?1 AND routine = ?2 AND seq <=
                 (SELECT seq FROM routine_dedup WHERE bot = ?1 AND routine = ?2 ORDER BY seq DESC LIMIT 1 OFFSET ?3)",
                params![bot, routine, keep],
            )
            .map(drop)
    }

    /// Deletes all dedup digests recorded for `(bot, routine)`.
    pub fn clear_dedup(&self, bot: &str, routine: &str) -> Result<()> {
        self.0
            .execute(
                "DELETE FROM routine_dedup WHERE bot = ?1 AND routine = ?2",
                [bot, routine],
            )
            .map(drop)
    }

    /// Whether the bot may reach the whole disk. Unless the user said so, it is kept in its folder.
    pub fn whole_disk(&self, bot: &str) -> Result<bool> {
        let stored = self
            .0
            .query_row("SELECT whole_disk FROM access WHERE bot = ?1", [bot], |r| {
                r.get(0)
            })
            .optional()?;
        Ok(stored.unwrap_or(false))
    }

    /// The hosts the bot's commands may reach, or `None` if the network is open to them (the
    /// default).
    pub fn network(&self, bot: &str) -> Result<Option<Vec<String>>> {
        self.0
            .query_row("SELECT hosts FROM network WHERE bot = ?1", [bot], |r| {
                parse(r.get(0)?)
            })
            .optional()
    }

    pub fn set_network(&self, bot: &str, hosts: Option<&[String]>) -> Result<()> {
        match hosts {
            Some(hosts) => self.0.execute(
                "INSERT OR REPLACE INTO network(bot, hosts) VALUES (?1, ?2)",
                params![bot, json(&hosts)],
            ),
            None => self.0.execute("DELETE FROM network WHERE bot = ?1", [bot]),
        }
        .map(drop)
    }

    pub fn set_whole_disk(&self, bot: &str, whole_disk: bool) -> Result<()> {
        self.0
            .execute(
                "INSERT OR REPLACE INTO access(bot, whole_disk) VALUES (?1, ?2)",
                params![bot, whole_disk],
            )
            .map(drop)
    }

    /// Extra host folders mounted into a sandboxed bot's folder limit, in configured order.
    pub fn extra_folders(&self, bot: &str) -> Result<Vec<crate::limit::ExtraFolder>> {
        let mut stmt = self.0.prepare_cached(
            "SELECT path, read_only FROM bot_extra_folders WHERE bot = ?1 ORDER BY position ASC, path ASC",
        )?;
        stmt.query_map([bot], |r| {
            let path: String = r.get(0)?;
            let read_only: bool = r.get(1)?;
            Ok(crate::limit::ExtraFolder {
                path: std::path::PathBuf::from(path),
                read_only,
            })
        })?
        .collect()
    }

    /// Replaces the bot's extra sandbox mount folders after validating count and path safety.
    pub fn set_extra_folders(
        &self,
        bot: &str,
        folders: &[crate::limit::ExtraFolder],
    ) -> Result<()> {
        if folders.len() > crate::limit::MAX_EXTRA_FOLDERS {
            return Err(rusqlite::Error::ToSqlConversionFailure(Box::new(
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!(
                        "at most {} extra folders per bot",
                        crate::limit::MAX_EXTRA_FOLDERS
                    ),
                ),
            )));
        }
        let mut validated = Vec::with_capacity(folders.len());
        for folder in folders {
            let normalized = crate::limit::validate_extra_folder(&folder.path).map_err(|msg| {
                rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    msg,
                )))
            })?;
            validated.push((normalized, folder.read_only));
        }
        let tx = self.0.unchecked_transaction()?;
        tx.execute("DELETE FROM bot_extra_folders WHERE bot = ?1", [bot])?;
        for (pos, (path, read_only)) in validated.into_iter().enumerate() {
            tx.execute(
                "INSERT INTO bot_extra_folders(bot, path, read_only, position) VALUES (?1, ?2, ?3, ?4)",
                params![bot, path, read_only, pos as i64],
            )?;
        }
        tx.commit()
    }

    /// Whether any bot runs on an installed agent.
    pub fn any_agent(&self) -> Result<bool> {
        self.0
            .query_row("SELECT EXISTS(SELECT 1 FROM agents)", [], |r| r.get(0))
    }

    /// The installed agent the bot runs on, as a program and its arguments. None: Bate's own
    /// engine.
    pub fn agent(&self, bot: &str) -> Result<Option<Vec<String>>> {
        let stored: Option<String> = self
            .0
            .query_row("SELECT command FROM agents WHERE bot = ?1", [bot], |r| {
                r.get(0)
            })
            .optional()?;
        stored.map(parse).transpose()
    }

    /// What the bot's agent last said it offers to choose (`agent_config`).
    pub fn agent_choices(&self, bot: &str) -> Result<Option<Value>> {
        let found = (self.0)
            .prepare_cached("SELECT choices FROM agents WHERE bot = ?1")?
            .query_row([bot], |r| r.get::<_, Option<String>>(0))
            .optional()?;
        Ok(found
            .flatten()
            .and_then(|text| serde_json::from_str(&text).ok()))
    }

    /// Keeps what the agent offers; true when that changed.
    pub fn set_agent_choices(&self, bot: &str, choices: &Value) -> Result<bool> {
        self.0
            .execute(
                "UPDATE agents SET choices = ?2 WHERE bot = ?1 AND choices IS NOT ?2",
                params![bot, choices.to_string()],
            )
            .map(|changed| changed > 0)
    }

    /// With `give_disk`, the bot gets the whole disk in the same transaction.
    pub fn set_agent(&self, bot: &str, command: Option<&[String]>, give_disk: bool) -> Result<()> {
        let tx = self.0.unchecked_transaction()?;
        // The names of one engine's models mean nothing to another.
        if self.agent(bot)?.as_deref() != command {
            tx.execute("DELETE FROM models WHERE bot = ?1", [bot])?;
        }
        match command {
            Some(command) => tx.execute(
                "INSERT OR REPLACE INTO agents(bot, command) VALUES (?1, ?2)",
                params![bot, json(&command)],
            ),
            None => tx.execute("DELETE FROM agents WHERE bot = ?1", [bot]),
        }?;
        if give_disk {
            self.set_whole_disk(bot, true)?;
        }
        tx.commit()
    }

    /// What the bot may do with actions of `kind`; the kind's default if the user never chose.
    pub fn level(&self, bot: &str, kind: Kind) -> Result<Level> {
        self.level_for(bot, kind, "")
    }

    /// The level that holds for `target`. Opening a site over an installed agent's bridge
    /// (`site:`) asks unless the person chose a level for reading pages.
    pub fn level_for(&self, bot: &str, kind: Kind, target: &str) -> Result<Level> {
        let stored = self
            .0
            .query_row(
                "SELECT level FROM permissions WHERE bot = ?1 AND kind = ?2",
                params![bot, json(&kind)],
                |r| parse(r.get(0)?),
            )
            .optional()?;
        Ok(stored.unwrap_or(match target.starts_with(SITE) {
            true => Level::Ask,
            false => kind.default_level(),
        }))
    }

    pub fn set_level(&self, bot: &str, kind: Kind, level: Level) -> Result<()> {
        self.0
            .execute(
                "INSERT OR REPLACE INTO permissions(bot, kind, level) VALUES (?1, ?2, ?3)",
                params![bot, json(&kind), json(&level)],
            )
            .map(drop)
    }

    /// Whether an "Always" grant covers this action (exact, folder, or command prefix).
    pub fn has_grant(&self, bot: &str, kind: Kind, target: &str) -> Result<bool> {
        if kind.always_asks() {
            return Ok(false);
        }
        let kind_json = json(&kind);
        if self
            .0
            .prepare_cached(
                "SELECT 1 FROM grants WHERE bot = ?1 AND kind = ?2 AND target = ?3 AND scope = 'exact'",
            )?
            .exists(params![bot, &kind_json, target])?
        {
            return Ok(true);
        }
        let mut stmt = self.0.prepare_cached(
            "SELECT target, at, scope FROM grants WHERE bot = ?1 AND kind = ?2 AND scope != 'exact'",
        )?;
        let mut rows = stmt.query(params![bot, &kind_json])?;
        while let Some(r) = rows.next()? {
            let scope_str: String = r.get(2)?;
            let Some(scope) = GrantScope::parse(&scope_str) else {
                continue;
            };
            let grant = Grant {
                kind,
                target: r.get(0)?,
                scope,
                at_ms: r.get(1)?,
            };
            if grant.matches(kind, target) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn put_grant(&self, bot: &str, grant: &Grant) -> Result<()> {
        if !grant.scope.valid_for(grant.kind) {
            return Err(refused("grant scope is not valid for this action kind"));
        }
        if !grant.scope.valid_target(&grant.target) {
            return Err(refused("grant target is not valid for this scope"));
        }
        self.0
            .execute(
                "INSERT OR REPLACE INTO grants(bot, kind, target, at, scope) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    bot,
                    json(&grant.kind),
                    grant.target,
                    grant.at_ms,
                    grant.scope.as_str(),
                ],
            )
            .map(drop)
    }

    /// A bot's grants, oldest first.
    pub fn grants(&self, bot: &str) -> Result<Vec<Grant>> {
        let mut stmt = self.0.prepare_cached(
            "SELECT kind, target, at, scope FROM grants WHERE bot = ?1 ORDER BY at, target",
        )?;
        stmt.query_map([bot], |r| {
            let scope: String = r.get(3)?;
            Ok(Grant {
                kind: parse(r.get(0)?)?,
                target: r.get(1)?,
                scope: GrantScope::parse(&scope).unwrap_or(GrantScope::Exact),
                at_ms: r.get(2)?,
            })
        })?
        .collect()
    }

    /// Appends one settled permission question to the bot's approval log, chained to the row
    /// before it by SHA-256, and keeps the newest `APPROVAL_LOG_KEEP` rows. The target is stored
    /// with credential shapes removed.
    #[allow(clippy::too_many_arguments)]
    pub fn log_approval(
        &self,
        bot: &str,
        conversation: Option<&str>,
        at_ms: u64,
        kind: Kind,
        target: &str,
        decision: Decision,
        scope: ApprovalScope,
        answered_by: AnsweredBy,
    ) -> Result<()> {
        let tx = self.0.unchecked_transaction()?;
        let row = Approval {
            bot,
            conversation,
            at_ms,
            kind,
            target,
            decision,
            scope,
            answered_by,
        };
        append_approval(&tx, row)?;
        tx.commit()
    }

    /// A bot's approval log, newest first: up to `limit` entries with an id below `before`, and
    /// whether every link of the bot's whole chain still matches its rows. A log that holds
    /// `APPROVAL_LOG_KEEP` rows may have had older rows pruned: its oldest row then starts the
    /// chain; a shorter one is checked from the very first row.
    pub fn approvals(
        &self,
        bot: &str,
        limit: usize,
        before: Option<i64>,
    ) -> Result<(Vec<ApprovalEntry>, bool)> {
        let count: usize = self.0.query_row(
            "SELECT COUNT(*) FROM approval_log WHERE bot = ?1",
            [bot],
            |r| r.get(0),
        )?;
        let mut stmt = self.0.prepare_cached(
            "SELECT id, conversation, at, kind, target, decision, scope, answered_by, hash \
             FROM approval_log WHERE bot = ?1 ORDER BY id",
        )?;
        let mut rows = stmt.query([bot])?;
        let mut page = std::collections::VecDeque::new();
        let mut ok = true;
        let mut prev: Option<String> = (count < APPROVAL_LOG_KEEP).then(String::new);
        while let Some(r) = rows.next()? {
            let entry = ApprovalEntry {
                id: r.get(0)?,
                conversation: r.get(1)?,
                at: r.get(2)?,
                kind: r.get(3)?,
                target: r.get(4)?,
                decision: r.get(5)?,
                scope: r.get(6)?,
                answered_by: r.get(7)?,
            };
            let hash: String = r.get(8)?;
            if let Some(prev) = &prev {
                ok &= hash == entry.hash_after(prev);
            }
            prev = Some(hash);
            if before.is_none_or(|b| entry.id < b) {
                if page.len() == limit {
                    page.pop_front();
                }
                page.push_back(entry);
            }
        }
        Ok((page.into_iter().rev().collect(), ok))
    }

    pub fn delete_grant(
        &self,
        bot: &str,
        kind: Kind,
        target: &str,
        scope: Option<GrantScope>,
    ) -> Result<bool> {
        let changed = match scope {
            Some(scope) => self.0.execute(
                "DELETE FROM grants WHERE bot = ?1 AND kind = ?2 AND target = ?3 AND scope = ?4",
                params![bot, json(&kind), target, scope.as_str()],
            )?,
            None => self.0.execute(
                "DELETE FROM grants WHERE bot = ?1 AND kind = ?2 AND target = ?3",
                params![bot, json(&kind), target],
            )?,
        };
        Ok(changed > 0)
    }

    /// Whether an "Allow in this conversation" grant in `conversation` covers this action.
    pub fn has_conversation_grant(
        &self,
        conversation: &str,
        kind: Kind,
        target: &str,
    ) -> Result<bool> {
        if kind.always_asks() {
            return Ok(false);
        }
        let kind_json = json(&kind);
        if self
            .0
            .prepare_cached(
                "SELECT 1 FROM conversation_grants WHERE conversation = ?1 AND kind = ?2 AND target = ?3 AND scope = 'exact'",
            )?
            .exists(params![conversation, &kind_json, target])?
        {
            return Ok(true);
        }
        let mut stmt = self.0.prepare_cached(
            "SELECT target, at, scope FROM conversation_grants WHERE conversation = ?1 AND kind = ?2 AND scope != 'exact'",
        )?;
        let mut rows = stmt.query(params![conversation, &kind_json])?;
        while let Some(r) = rows.next()? {
            let scope_str: String = r.get(2)?;
            let Some(scope) = GrantScope::parse(&scope_str) else {
                continue;
            };
            let grant = Grant {
                kind,
                target: r.get(0)?,
                scope,
                at_ms: r.get(1)?,
            };
            if grant.matches(kind, target) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn put_conversation_grant(&self, conversation: &str, grant: &Grant) -> Result<()> {
        if !grant.scope.valid_for(grant.kind) {
            return Err(refused("grant scope is not valid for this action kind"));
        }
        if !grant.scope.valid_target(&grant.target) {
            return Err(refused("grant target is not valid for this scope"));
        }
        self.0
            .execute(
                "INSERT OR REPLACE INTO conversation_grants(conversation, kind, target, at, scope) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    conversation,
                    json(&grant.kind),
                    grant.target,
                    grant.at_ms,
                    grant.scope.as_str(),
                ],
            )
            .map(drop)
    }

    /// The grants of all of a bot's conversations, oldest first, each with its conversation's id and
    /// name (what the person called it, else its title).
    pub fn conversation_grants(&self, bot: &str) -> Result<Vec<(String, String, Grant)>> {
        let mut stmt = self.0.prepare_cached(
            "SELECT c.id, COALESCE(NULLIF(c.name, ''), c.title), g.kind, g.target, g.at, g.scope \
             FROM conversation_grants g JOIN conversations c ON c.id = g.conversation \
             WHERE c.bot = ?1 ORDER BY g.at, g.target",
        )?;
        stmt.query_map([bot], |r| {
            let scope: String = r.get(5)?;
            Ok((
                r.get(0)?,
                r.get(1)?,
                Grant {
                    kind: parse(r.get(2)?)?,
                    target: r.get(3)?,
                    scope: GrantScope::parse(&scope).unwrap_or(GrantScope::Exact),
                    at_ms: r.get(4)?,
                },
            ))
        })?
        .collect()
    }

    /// Removes one conversation grant; whether there was one of the bot's.
    pub fn delete_conversation_grant(
        &self,
        bot: &str,
        conversation: &str,
        kind: Kind,
        target: &str,
        scope: Option<GrantScope>,
    ) -> Result<bool> {
        let changed = match scope {
            Some(scope) => self.0.execute(
                "DELETE FROM conversation_grants WHERE conversation = ?1 AND kind = ?2 AND target = ?3 AND scope = ?4 \
                 AND conversation IN (SELECT id FROM conversations WHERE bot = ?5)",
                params![conversation, json(&kind), target, scope.as_str(), bot],
            )?,
            None => self.0.execute(
                "DELETE FROM conversation_grants WHERE conversation = ?1 AND kind = ?2 AND target = ?3 \
                 AND conversation IN (SELECT id FROM conversations WHERE bot = ?4)",
                params![conversation, json(&kind), target, bot],
            )?,
        };
        Ok(changed > 0)
    }

    /// Whether the bot's connector tool `tool` (`<connector>__<tool>`) is blocked.
    pub fn is_blocked(&self, bot: &str, tool: &str) -> Result<bool> {
        self.0
            .prepare_cached("SELECT 1 FROM blocked_tools WHERE bot = ?1 AND tool = ?2")?
            .exists(params![bot, tool])
    }

    /// The bot's blocked connector tools, by name.
    pub fn blocked_tools(&self, bot: &str) -> Result<Vec<String>> {
        let mut stmt = self
            .0
            .prepare_cached("SELECT tool FROM blocked_tools WHERE bot = ?1 ORDER BY tool")?;
        stmt.query_map([bot], |r| r.get(0))?.collect()
    }

    /// Blocks or unblocks a tool. Blocked wins over every grant of it, for always or for one
    /// conversation; they are dropped here so that unblocking asks again.
    pub fn set_blocked(&self, bot: &str, tool: &str, blocked: bool) -> Result<()> {
        if blocked {
            self.at_once(|| {
                self.0.execute(
                    "INSERT OR IGNORE INTO blocked_tools(bot, tool) VALUES (?1, ?2)",
                    params![bot, tool],
                )?;
                self.delete_grant(bot, Kind::Connector, tool, None)?;
                self.0.execute(
                    "DELETE FROM conversation_grants WHERE kind = ?2 AND target = ?3 \
                     AND conversation IN (SELECT id FROM conversations WHERE bot = ?1)",
                    params![bot, json(&Kind::Connector), tool],
                )
            })?;
        } else {
            self.0.execute(
                "DELETE FROM blocked_tools WHERE bot = ?1 AND tool = ?2",
                params![bot, tool],
            )?;
        }
        Ok(())
    }

    /// Forgets the blocked tools of connector `name`; returns how many.
    pub fn delete_connector_blocked(&self, bot: &str, name: &str) -> Result<usize> {
        let prefix = format!("{name}__");
        self.0.execute(
            "DELETE FROM blocked_tools WHERE bot = ?1 AND substr(tool, 1, length(?2)) = ?2",
            params![bot, prefix],
        )
    }

    /// Whether the person confirmed connector tool `tool` as one the level "read only" covers.
    pub fn is_confirmed_read(&self, bot: &str, tool: &str) -> Result<bool> {
        self.0
            .prepare_cached("SELECT 1 FROM read_tools WHERE bot = ?1 AND tool = ?2")?
            .exists(params![bot, tool])
    }

    /// The tools the person confirmed as read-only, by name.
    pub fn confirmed_reads(&self, bot: &str) -> Result<Vec<String>> {
        let mut stmt = self
            .0
            .prepare_cached("SELECT tool FROM read_tools WHERE bot = ?1 ORDER BY tool")?;
        stmt.query_map([bot], |r| r.get(0))?.collect()
    }

    pub fn confirm_reads(&self, bot: &str, tools: &[String]) -> Result<()> {
        let mut stmt = self
            .0
            .prepare_cached("INSERT OR IGNORE INTO read_tools(bot, tool) VALUES (?1, ?2)")?;
        tools
            .iter()
            .try_for_each(|tool| stmt.execute(params![bot, tool]).map(drop))
    }

    /// Forgets the confirmed tools of connector `name` that are not in `keep` (what its server
    /// marks read-only now); returns how many.
    pub fn keep_confirmed_reads(&self, bot: &str, name: &str, keep: &[String]) -> Result<usize> {
        let prefix = format!("{name}__");
        let mut gone = 0;
        for tool in self.confirmed_reads(bot)? {
            if tool.starts_with(&prefix) && !keep.contains(&tool) {
                gone += self.0.execute(
                    "DELETE FROM read_tools WHERE bot = ?1 AND tool = ?2",
                    params![bot, tool],
                )?;
            }
        }
        Ok(gone)
    }

    /// Saves `c`, which may stand in for another connector of that name: a grant is for the
    /// server the person saw, and a sign-in is for one server, so neither is kept for another.
    ///
    /// The Keychain is not part of a transaction, so this writes and removes nothing in it:
    /// `env`/`headers` wait in the row, and what goes is left, until `settle_connector`, which
    /// is for after the commit. A service that stops in between reads the row as it is.
    pub fn replace_connector(&self, bot: &str, c: &Connector) -> Result<Replaced> {
        let signs_in = self
            .connectors(bot)?
            .iter()
            .any(|o| o.name == c.name && o.oauth && c.oauth && o.transport == c.transport);
        let mut replaced = self.take_connector_grants(bot, &c.name)?;
        if !signs_in {
            replaced.signed_out = true;
            replaced.tokens = self.tokens(bot, &c.name).ok().flatten();
            self.0.execute(
                "DELETE FROM oauth WHERE bot = ?1 AND name = ?2",
                [bot, &c.name],
            )?;
        }
        replaced.secret = self.connector_secret_kind(bot, &c.name)?;
        self.write_connector(
            bot,
            &StoredConnector {
                connector: c.clone(),
                keychain_secret: None,
            },
        )?;
        Ok(replaced)
    }

    /// The Keychain's part of a committed `replace_connector`: what waits in the row is moved
    /// there, and what the connector no longer uses is removed. What the Keychain refuses is
    /// left, and logged: the row names what is read.
    pub fn settle_connector(&self, bot: &str, name: &str, replaced: &Replaced) {
        let forget = |account: String| {
            if let Err(e) = keychain::delete(&account) {
                log!("{account} was not removed from the Keychain: {e}");
            }
        };
        if replaced.signed_out {
            forget(oauth_account(bot, name));
        }
        let now = match self.connectors(bot) {
            Ok(all) => all.into_iter().find(|c| c.name == name),
            Err(e) => return log!("bot {bot}: secrets of connector {name} not moved: {e}"),
        };
        // What the Keychain did not take is still in the row. Said here, once, not at each of
        // the reads that try again.
        match self.connectors_without_secrets(bot) {
            Ok(rows) => {
                if let Some(row) = rows.iter().find(|c| c.name == name) {
                    let (kind, map) = connector_secret_map(row);
                    if !map.is_empty() {
                        log!(
                            "{} stays in app.db: the Keychain did not keep it; it is moved at the next start",
                            connector_secret_account(bot, name, kind)
                        );
                    }
                }
            }
            Err(e) => log!("bot {bot}: secrets of connector {name} not checked: {e}"),
        }
        let used = (now.as_ref().map(connector_secret_map))
            .filter(|(_, map)| !map.is_empty())
            .map(|(kind, _)| kind);
        if let Some(old) = replaced.secret
            && used != Some(old)
        {
            forget(connector_secret_account(bot, name, old));
        }
    }

    /// Removes what was granted to the tools of connector `name`, and says what that was.
    pub fn take_connector_grants(&self, bot: &str, name: &str) -> Result<Replaced> {
        let prefix = format!("{name}__");
        let of_it = |g: &Grant| g.kind == Kind::Connector && g.target.starts_with(&prefix);
        let mut revoked: Vec<(Option<String>, String)> = self
            .grants(bot)?
            .into_iter()
            .filter(of_it)
            .map(|g| (None, g.target))
            .collect();
        revoked.extend(
            self.conversation_grants(bot)?
                .into_iter()
                .filter(|(_, _, g)| of_it(g))
                .map(|(conversation, _, g)| (Some(conversation), g.target)),
        );
        let removed = self.delete_connector_grants(bot, name)?;
        Ok(Replaced {
            revoked,
            removed,
            signed_out: false,
            tokens: None,
            secret: None,
        })
    }

    fn delete_connector_grants(&self, bot: &str, name: &str) -> Result<usize> {
        let prefix = format!("{name}__");
        let forever = self.0.execute(
            "DELETE FROM grants WHERE bot = ?1 AND kind = ?2 AND substr(target, 1, length(?3)) = ?3",
            params![bot, json(&Kind::Connector), prefix],
        )?;
        let here = self.0.execute(
            "DELETE FROM conversation_grants WHERE kind = ?2 AND substr(target, 1, length(?3)) = ?3 \
             AND conversation IN (SELECT id FROM conversations WHERE bot = ?1)",
            params![bot, json(&Kind::Connector), prefix],
        )?;
        let read = self.0.execute(
            "DELETE FROM read_tools WHERE bot = ?1 AND substr(tool, 1, length(?2)) = ?2",
            params![bot, prefix],
        )?;
        Ok(forever + here + read)
    }

    fn migrate_connector_secret(&self, bot: &str, c: &Connector) -> bool {
        let (kind, map) = connector_secret_map(c);
        // Not while a change may still be rolled back.
        if map.is_empty() || !self.0.is_autocommit() {
            return false;
        }
        let payload = json(map);
        let account = connector_secret_account(bot, &c.name, kind);
        let kept = keychain::put(&account, &payload).and_then(|()| keychain::get(&account));
        if !matches!(kept, Ok(Some(back)) if back == payload) {
            return false;
        }
        let mut scrubbed = c.clone();
        connector_secret_map_mut(&mut scrubbed).1.clear();
        let replacement = StoredConnector {
            connector: scrubbed,
            keychain_secret: Some(kind),
        };
        self.0
            .execute(
                "UPDATE connectors SET connector = ?3 WHERE bot = ?1 AND name = ?2",
                params![bot, c.name, json(&replacement)],
            )
            .is_ok()
    }

    pub fn connectors(&self, bot: &str) -> Result<Vec<Connector>> {
        let rows: Vec<StoredConnector> = {
            let mut stmt = self
                .0
                .prepare_cached("SELECT connector FROM connectors WHERE bot = ?1 ORDER BY name")?;
            stmt.query_map([bot], |r| parse(r.get(0)?))?
                .collect::<Result<_>>()?
        };
        let mut migrated = false;
        let mut out = Vec::with_capacity(rows.len());
        for mut stored in rows {
            let (kind, is_inline) = {
                let (kind, map) = connector_secret_map(&stored.connector);
                (kind, !map.is_empty())
            };
            if is_inline {
                migrated |= self.migrate_connector_secret(bot, &stored.connector);
            } else if stored.keychain_secret == Some(kind) {
                let account = connector_secret_account(bot, &stored.connector.name, kind);
                if let Some(raw) = kc(keychain::get(&account))?
                    && !raw.is_empty()
                {
                    let hydrated: BTreeMap<String, String> = parse(raw)?;
                    *connector_secret_map_mut(&mut stored.connector).1 = hydrated;
                }
            }
            out.push(stored.connector);
        }
        if migrated {
            let _ = self
                .0
                .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
        }
        Ok(out)
    }

    /// The connectors of `bot` that have a key or a sign-in, by name: what a copy of them lacks.
    pub fn connectors_with_keys(&self, bot: &str) -> Result<Vec<String>> {
        let mut stmt = self
            .0
            .prepare_cached("SELECT connector FROM connectors WHERE bot = ?1 ORDER BY name")?;
        let all = stmt.query_map([bot], |r| parse::<StoredConnector>(r.get(0)?))?;
        all.filter(|stored| {
            stored.as_ref().map_or(true, |s| {
                s.connector.oauth
                    || s.keychain_secret.is_some()
                    || !connector_secret_map(&s.connector).1.is_empty()
            })
        })
        .map(|stored| Ok(stored?.connector.name))
        .collect()
    }

    /// Like `connectors`, without reading `env`/`headers` from the Keychain.
    pub fn connectors_without_secrets(&self, bot: &str) -> Result<Vec<Connector>> {
        let mut stmt = self
            .0
            .prepare_cached("SELECT connector FROM connectors WHERE bot = ?1 ORDER BY name")?;
        stmt.query_map(
            [bot],
            |r| Ok(parse::<StoredConnector>(r.get(0)?)?.connector),
        )?
        .collect()
    }

    pub fn put_connector(&self, bot: &str, c: &Connector) -> Result<()> {
        let old_kind = self.connector_secret_kind(bot, &c.name)?;
        let (new_kind, map) = connector_secret_map(c);
        if let Some(prev) = old_kind
            && prev != new_kind
        {
            keep(&connector_secret_account(bot, &c.name, prev), "")?;
        }
        let stored = if !map.is_empty() {
            let payload = json(map);
            let kept = keep(&connector_secret_account(bot, &c.name, new_kind), &payload)?;
            if kept.is_none() {
                let mut scrubbed = c.clone();
                connector_secret_map_mut(&mut scrubbed).1.clear();
                StoredConnector {
                    connector: scrubbed,
                    keychain_secret: Some(new_kind),
                }
            } else {
                StoredConnector {
                    connector: c.clone(),
                    keychain_secret: old_kind.filter(|&k| k == new_kind),
                }
            }
        } else {
            if old_kind == Some(new_kind) {
                keep(&connector_secret_account(bot, &c.name, new_kind), "")?;
            }
            StoredConnector {
                connector: c.clone(),
                keychain_secret: None,
            }
        };
        self.write_connector(bot, &stored)
    }

    /// Which of the connector's maps its row says the Keychain keeps.
    fn connector_secret_kind(&self, bot: &str, name: &str) -> Result<Option<ConnectorSecret>> {
        Ok(self
            .0
            .query_row(
                "SELECT connector FROM connectors WHERE bot = ?1 AND name = ?2",
                [bot, name],
                |r| parse::<StoredConnector>(r.get(0)?),
            )
            .optional()?
            .and_then(|s| s.keychain_secret))
    }

    fn write_connector(&self, bot: &str, stored: &StoredConnector) -> Result<()> {
        self.0
            .execute(
                "INSERT OR REPLACE INTO connectors(bot, name, connector) VALUES (?1, ?2, ?3)",
                params![bot, stored.connector.name, json(stored)],
            )
            .map(drop)
    }

    /// A project as stored: the bots and the lead come from the `bots` and `lead` columns.
    fn project_row(&self, r: &rusqlite::Row) -> Result<Project> {
        let mut project: Project = parse(r.get(0)?)?;
        project.lead = r.get(1)?;
        project.bots = self
            .0
            .prepare_cached("SELECT id FROM bots WHERE project = ?1 ORDER BY id")?
            .query_map([r.get::<_, String>(2)?], |r| r.get(0))?
            .collect::<Result<_>>()?;
        Ok(project)
    }

    pub fn projects(&self) -> Result<Vec<Project>> {
        let mut stmt = self
            .0
            .prepare_cached("SELECT project, lead, id FROM projects ORDER BY id")?;
        stmt.query_map([], |r| self.project_row(r))?.collect()
    }

    /// The project `bot` is in.
    pub fn project_of(&self, bot: &str) -> Result<Option<Project>> {
        self.0
            .prepare_cached(
                "SELECT p.project, p.lead, p.id FROM bots b JOIN projects p ON p.id = b.project \
                 WHERE b.id = ?1",
            )?
            .query_row([bot], |r| self.project_row(r))
            .optional()
    }

    /// Creates or replaces by `project.id`, which must be set. The database refuses a bot that
    /// does not exist, one that is in another project, and a lead that is not one of the bots.
    pub fn put_project(&self, project: &Project) -> Result<()> {
        let id = project.id.as_deref().expect("stored projects have an id");
        let members = json(&project.bots);
        let stored = Project {
            bots: Vec::new(),
            lead: None,
            ..project.clone()
        };
        let tx = self.0.unchecked_transaction()?;
        // Not `INSERT OR REPLACE`: replacing deletes the row, which clears its bots' place.
        tx.execute(
            "INSERT INTO projects(id, project, lead) VALUES (?1, ?2, ?3) \
             ON CONFLICT(id) DO UPDATE SET project = ?2, lead = ?3",
            params![id, json(&stored), project.lead],
        )?;
        tx.execute(
            "UPDATE bots SET project = NULL \
             WHERE project = ?1 AND id NOT IN (SELECT value FROM json_each(?2))",
            [id, &members],
        )?;
        let placed = tx.execute(
            "UPDATE bots SET project = ?1 WHERE id IN (SELECT value FROM json_each(?2)) \
             AND (project IS NULL OR project = ?1)",
            [id, &members],
        )?;
        let lead_in = project
            .lead
            .as_ref()
            .is_none_or(|l| project.bots.contains(l));
        if placed != project.bots.len() || !lead_in {
            return Err(refused(
                "a bot is in at most one project, and the lead is one of its bots",
            ));
        }
        tx.commit()
    }

    pub fn workplaces(&self) -> Result<Vec<Workplace>> {
        let mut stmt = self.0.prepare_cached(
            "SELECT w.name, w.version, w.fingerprint, a.sha256 FROM workplaces w \
             LEFT JOIN workplace_archives a ON a.name = w.name ORDER BY w.name",
        )?;
        stmt.query_map([], |r| {
            Ok(Workplace {
                name: r.get(0)?,
                version: r.get(1)?,
                fingerprint: r.get(2)?,
                archive: r.get(3)?,
            })
        })?
        .collect()
    }

    pub fn workplace(&self, name: &str) -> Result<Option<Workplace>> {
        Ok(self.workplaces()?.into_iter().find(|w| w.name == name))
    }

    pub fn put_workplace(&self, w: &Workplace) -> Result<()> {
        let tx = self.0.unchecked_transaction()?;
        tx.execute(
            "INSERT OR REPLACE INTO workplaces(name, version, fingerprint) VALUES (?1, ?2, ?3)",
            params![w.name, w.version, w.fingerprint],
        )?;
        match &w.archive {
            Some(sha256) => tx.execute(
                "INSERT OR REPLACE INTO workplace_archives(name, sha256) VALUES (?1, ?2)",
                params![w.name, sha256],
            )?,
            None => tx.execute("DELETE FROM workplace_archives WHERE name = ?1", [&w.name])?,
        };
        tx.commit()
    }

    pub fn delete_workplace(&self, name: &str) -> Result<()> {
        let tx = self.0.unchecked_transaction()?;
        tx.execute("DELETE FROM workplaces WHERE name = ?1", [name])?;
        tx.execute("DELETE FROM workplace_archives WHERE name = ?1", [name])?;
        tx.commit()
    }

    /// Deletes the project and its room; its bots stay, in no project.
    pub fn delete_project(&self, id: &str) -> Result<()> {
        let tx = self.0.unchecked_transaction()?;
        tx.execute("DELETE FROM room WHERE project = ?1", [id])?;
        tx.execute("DELETE FROM projects WHERE id = ?1", [id])?;
        tx.commit()
    }

    /// Adds a line to the project's room; its number.
    pub fn put_room(
        &self,
        project: &str,
        from: &str,
        to: &str,
        text: &str,
        at: u64,
    ) -> Result<i64> {
        self.0.execute(
            "INSERT INTO room(project, author, to_bot, text, at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![project, from, to, text, at],
        )?;
        Ok(self.0.last_insert_rowid())
    }

    pub fn room_entry(&self, seq: i64) -> Result<Option<(String, RoomEntry)>> {
        self.0
            .query_row(
                "SELECT project, seq, author, to_bot, text, at FROM room WHERE seq = ?1",
                [seq],
                |r| {
                    Ok((
                        r.get(0)?,
                        RoomEntry {
                            seq: r.get(1)?,
                            from: r.get(2)?,
                            to: r.get(3)?,
                            text: r.get(4)?,
                            at_ms: r.get(5)?,
                        },
                    ))
                },
            )
            .optional()
    }

    /// The last `limit` lines of the project's room, oldest first.
    pub fn room(&self, project: &str, limit: usize) -> Result<Vec<RoomEntry>> {
        let mut stmt = self.0.prepare_cached(&format!(
            "SELECT * FROM ({ROOM} WHERE project = ?1 ORDER BY seq DESC LIMIT ?2) ORDER BY seq"
        ))?;
        stmt.query_map(params![project, limit as i64], room_row)?
            .collect()
    }

    /// What `bot` has not seen of the project's room before `before_seq`, newest first: lines
    /// since its own last one, not its own and not addressed to it (those reach it as prompts).
    pub fn room_unseen(
        &self,
        project: &str,
        bot: &str,
        before_seq: i64,
        limit: usize,
    ) -> Result<Vec<RoomEntry>> {
        let mut stmt = self.0.prepare_cached(&format!(
            "{ROOM} WHERE project = ?1 AND author != ?2 AND to_bot != ?2 AND seq < ?4 AND seq > \
             (SELECT COALESCE(MAX(seq), 0) FROM room WHERE project = ?1 AND author = ?2) \
             ORDER BY seq DESC LIMIT ?3"
        ))?;
        stmt.query_map(params![project, bot, limit as i64, before_seq], room_row)?
            .collect()
    }

    /// The key under which the engine reaches this connector through the service; `fresh` is
    /// kept when there is none yet.
    pub fn oauth_key(&self, bot: &str, name: &str, fresh: &str) -> Result<String> {
        let kept = self
            .0
            .query_row(
                "SELECT key FROM oauth WHERE bot = ?1 AND name = ?2",
                [bot, name],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(key) = kept {
            return Ok(key);
        }
        // A new row is no sign-in: what an earlier one left in the Keychain is not this one's,
        // and goes before there is a row that names it. While it cannot go there is no row, so
        // the next call tries again.
        kc(keychain::delete(&oauth_account(bot, name)))?;
        self.0.execute(
            "INSERT INTO oauth(bot, name, key) VALUES (?1, ?2, ?3)",
            [bot, name, fresh],
        )?;
        Ok(fresh.to_owned())
    }

    /// The bot and connector a key is for.
    pub fn oauth_by_key(&self, key: &str) -> Result<Option<(String, String)>> {
        self.0
            .query_row("SELECT bot, name FROM oauth WHERE key = ?1", [key], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()
    }

    /// The sign-in of a connector, if the user is signed in.
    pub fn tokens(&self, bot: &str, name: &str) -> Result<Option<Tokens>> {
        let row: Option<Option<String>> = self
            .0
            .query_row(
                "SELECT tokens FROM oauth WHERE bot = ?1 AND name = ?2",
                [bot, name],
                |r| r.get(0),
            )
            .optional()?;
        let Some(legacy) = row else { return Ok(None) };
        let text = secret(&oauth_account(bot, name), legacy.unwrap_or_default())?;
        Some(text).filter(|t| !t.is_empty()).map(parse).transpose()
    }

    /// Keeps a sign-in, or forgets it (`None`). False if the connector has no key.
    pub fn set_tokens(&self, bot: &str, name: &str, tokens: Option<&Tokens>) -> Result<bool> {
        let known = self.0.query_row(
            "SELECT 1 FROM oauth WHERE bot = ?1 AND name = ?2",
            [bot, name],
            |_| Ok(()),
        );
        if known.optional()?.is_none() {
            return Ok(false);
        }
        let kept = keep(
            &oauth_account(bot, name),
            &tokens.map(json).unwrap_or_default(),
        )?;
        self.0.execute(
            "UPDATE oauth SET tokens = ?3 WHERE bot = ?1 AND name = ?2",
            params![bot, name, kept],
        )?;
        Ok(true)
    }

    pub fn delete_oauth(&self, bot: &str, name: &str) -> Result<()> {
        kc(keychain::delete(&oauth_account(bot, name)))?;
        self.0
            .execute(
                "DELETE FROM oauth WHERE bot = ?1 AND name = ?2",
                [bot, name],
            )
            .map(drop)
    }

    /// What the bot has been given a secret for: `(name, site, profile)`. Never the value.
    pub fn secrets_scoped(&self, bot: &str) -> Result<Vec<(String, String, String)>> {
        let mut stmt = self.0.prepare_cached(
            "SELECT name, site, profile FROM secrets WHERE bot = ?1 ORDER BY name",
        )?;
        stmt.query_map([bot], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect()
    }

    /// Pre-hydrates `crate::log` with every stored bot secret that can be read immediately from
    /// the Keychain without blocking or prompting interactively. Missing items, items waiting for
    /// macOS authorization (`Error::Waiting`), and Keychain OS errors are silently skipped.
    pub fn hydrate_log_secrets(&self) -> usize {
        let rows: Vec<(String, String)> = match self
            .0
            .prepare("SELECT bot, name FROM secrets ORDER BY bot, name")
            .and_then(|mut stmt| {
                stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect()
            }) {
            Ok(rows) => rows,
            Err(_) => return 0,
        };
        let mut hydrated = 0;
        for (bot, name) in rows {
            let key = secret_account(&bot, &name);
            if let Ok(Some(value)) = keychain::get_silent(&key)
                && !value.is_empty()
            {
                crate::log::register_secret(key, name, value);
                hydrated += 1;
            }
        }
        hydrated
    }

    /// The value of the bot's secret `name`, from the Keychain; `None` when it has none.
    pub fn secret_value(&self, bot: &str, name: &str) -> Result<Option<String>> {
        let key = secret_account(bot, name);
        let value = kc(keychain::get(&key))?;
        if let Some(ref v) = value {
            crate::log::register_secret(key, name, v);
        }
        Ok(value)
    }

    /// Non-interactive variant of [`Self::secret_value`] used for startup cache warming:
    /// never spawns a Keychain authorization prompt (`Error::Waiting` is returned immediately).
    pub fn secret_value_silent(&self, bot: &str, name: &str) -> Result<Option<String>> {
        let key = secret_account(bot, name);
        let value = kc(keychain::get_silent(&key))?;
        if let Some(ref v) = value {
            crate::log::register_secret(key, name, v);
        }
        Ok(value)
    }

    /// Keeps a secret the person typed, for `(site, profile?)`, and forgets an earlier one of that name.
    /// The value goes to the Keychain and nowhere else: unlike `keep`, a Keychain that refuses
    /// it fails the call, since a value in `app.db` is what this must never be.
    pub fn put_secret_scoped(
        &self,
        bot: &str,
        name: &str,
        site: &str,
        profile: &str,
        value: &str,
    ) -> Result<()> {
        let key = secret_account(bot, name);
        let write = |site: &str, profile: &str| {
            self.0
                .execute(
                    "INSERT INTO secrets(bot, name, site, profile) VALUES (?1, ?2, ?3, ?4) \
                     ON CONFLICT(bot, name) DO UPDATE SET site = ?3, profile = ?4",
                    [bot, name, site, profile],
                )
                .map(drop)
        };
        // One for another site has no row while its value changes: a stop in between does not
        // give the new value to the old site.
        let before = self
            .0
            .query_row(
                "SELECT site, profile FROM secrets WHERE bot = ?1 AND name = ?2",
                [bot, name],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?
            .filter(|(s, p)| s != site || p != profile);
        if before.is_some() {
            self.0.execute(
                "DELETE FROM secrets WHERE bot = ?1 AND name = ?2",
                [bot, name],
            )?;
        }
        if let Err(e) = keychain::put(&key, value) {
            if let Some((site, profile)) = &before {
                write(site, profile)?;
            }
            return kc(Err(e));
        }
        write(site, profile)?;
        crate::log::register_secret(key, name, value);
        Ok(())
    }

    /// Forgets one secret. False when the bot has none of that name.
    pub fn delete_secret(&self, bot: &str, name: &str) -> Result<bool> {
        let known = self.0.query_row(
            "SELECT 1 FROM secrets WHERE bot = ?1 AND name = ?2",
            [bot, name],
            |_| Ok(()),
        );
        if known.optional()?.is_none() {
            return Ok(false);
        }
        let key = secret_account(bot, name);
        kc(keychain::delete(&key))?;
        crate::log::unregister_secret(&key);
        self.0.execute(
            "DELETE FROM secrets WHERE bot = ?1 AND name = ?2",
            [bot, name],
        )?;
        Ok(true)
    }

    /// The names of the bot's skills that are switched off, by name.
    pub fn skills_off(&self, bot: &str) -> Result<Vec<String>> {
        let mut stmt = self
            .0
            .prepare_cached("SELECT name FROM skills_off WHERE bot = ?1 ORDER BY name")?;
        stmt.query_map([bot], |r| r.get(0))?.collect()
    }

    /// Switches the skill `name` of `bot` off or on again.
    pub fn set_skill_off(&self, bot: &str, name: &str, off: bool) -> Result<()> {
        if off {
            self.0.execute(
                "INSERT OR IGNORE INTO skills_off(bot, name) VALUES (?1, ?2)",
                [bot, name],
            )?;
        } else {
            self.0.execute(
                "DELETE FROM skills_off WHERE bot = ?1 AND name = ?2",
                [bot, name],
            )?;
        }
        Ok(())
    }

    pub fn delete_connector(&self, bot: &str, name: &str) -> Result<bool> {
        let row: Option<String> = self
            .0
            .query_row(
                "SELECT connector FROM connectors WHERE bot = ?1 AND name = ?2",
                [bot, name],
                |r| r.get(0),
            )
            .optional()?;
        let Some(raw) = row else {
            return Ok(false);
        };
        if let Ok(stored) = parse::<StoredConnector>(raw)
            && let Some(kind) = stored.keychain_secret
        {
            kc(keychain::delete(&connector_secret_account(bot, name, kind)))?;
        }
        Ok(self.0.execute(
            "DELETE FROM connectors WHERE bot = ?1 AND name = ?2",
            [bot, name],
        )? > 0)
    }

    /// Keeps one copy: see `keep_all`.
    pub fn keep(&self, owner: Owner, k: &Kept) -> Result<()> {
        self.keep_all(owner, std::slice::from_ref(k))
    }

    /// Keeps the version of a file that the person's undo is about to replace. They asked for
    /// it, so there is room for it, also when the copies being undone fill the store: nothing is
    /// dropped for it now, and the next `keep_all` drops the oldest.
    pub fn keep_replaced(&self, owner: Owner, k: &Kept) -> Result<()> {
        self.insert_copies(owner, std::slice::from_ref(k), false)
    }

    /// Keeps `copies` all at once and on the disk, and drops the owner's oldest ones while they
    /// hold more than `proto::undo::MAX_KEPT` (a copy counts its bytes and `ENTRY` more). Copies
    /// of a change that is being made or undone are never dropped. Keeps none, with an error,
    /// when there is not the room for every one of `copies`.
    pub fn keep_all(&self, owner: Owner, copies: &[Kept]) -> Result<()> {
        self.insert_copies(owner, copies, true)
    }

    fn insert_copies(&self, owner: Owner, copies: &[Kept], bounded: bool) -> Result<()> {
        let (bot, project) = match owner {
            Owner::Bot(id) => (Some(id), None),
            Owner::Project(id) => (None, Some(id)),
        };
        // The file is changed once this returns: what was there has to be past the drive's cache.
        self.0.pragma_update(None, "fullfsync", true)?;
        let kept = (|| {
            let tx = self.0.unchecked_transaction()?;
            let mut insert = tx.prepare_cached(
                "INSERT INTO file_copies(id, bot, project, conversation, path, earlier, after_sum, who, at, change, copies, turn_id, state) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            )?;
            for k in copies {
                insert.execute(params![
                    k.id,
                    bot,
                    project,
                    k.conversation,
                    k.path,
                    k.earlier,
                    k.after,
                    k.who,
                    k.at,
                    k.change,
                    k.copies,
                    k.turn_id,
                    k.state.as_str()
                ])?;
            }
            drop(insert);
            if !bounded {
                return tx.commit();
            }
            tx.execute(
                "DELETE FROM file_copies WHERE state NOT IN ('pending', 'undoing') AND n IN \
                 (SELECT n FROM (SELECT n, SUM(COALESCE(LENGTH(earlier), 0) + ?3) \
                 OVER (ORDER BY state IN ('pending', 'undoing') DESC, n DESC) AS total \
                 FROM file_copies WHERE bot IS ?1 AND project IS ?2) WHERE total > ?4)",
                params![bot, project, proto::undo::ENTRY, proto::undo::MAX_KEPT],
            )?;
            let held: u64 = tx.query_row(
                "SELECT COALESCE(SUM(COALESCE(LENGTH(earlier), 0) + ?3), 0) FROM file_copies \
                 WHERE bot IS ?1 AND project IS ?2",
                params![bot, project, proto::undo::ENTRY],
                |r| r.get(0),
            )?;
            let mut all = true;
            for k in copies {
                all &= tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM file_copies WHERE id = ?1)",
                    [&k.id],
                    |r| r.get::<_, bool>(0),
                )?;
            }
            if !all || held > proto::undo::MAX_KEPT {
                // Dropped with the transaction: nothing is kept, and nothing older is lost.
                return Err(rusqlite::Error::SqliteFailure(
                    rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_FULL),
                    Some("there is not the room to keep it for undo".into()),
                ));
            }
            tx.commit()
        })();
        self.0.pragma_update(None, "fullfsync", false)?;
        kept
    }

    /// Records what became of a file of `bot`'s change; true if its copy was waiting for that.
    pub fn settle_copy(&self, bot: &str, id: &str, state: CopyState) -> Result<bool> {
        Ok(self.0.execute(
            "UPDATE file_copies SET state = ?3 WHERE id = ?1 AND bot = ?2 AND state = 'pending'",
            params![id, bot, state.as_str()],
        )? > 0)
    }

    /// Marks the copies `ids` as being put back (they are not dropped meanwhile), or, with
    /// `false`, as done again.
    pub fn set_undoing(&self, ids: &[String], undoing: bool) -> Result<()> {
        let (from, to) = match undoing {
            true => (CopyState::Done, CopyState::Undoing),
            false => (CopyState::Undoing, CopyState::Done),
        };
        let tx = self.0.unchecked_transaction()?;
        for id in ids {
            tx.execute(
                "UPDATE file_copies SET state = ?3 WHERE id = ?1 AND state = ?2",
                params![id, from.as_str(), to.as_str()],
            )?;
        }
        tx.commit()
    }

    /// Records that an undo put the file of the copy `id` back to what hashes to `sum` (none:
    /// removed it), so that asking for the rest again finds it as expected.
    pub fn set_put_back(&self, id: &str, sum: Option<&str>) -> Result<()> {
        self.0
            .execute(
                "UPDATE file_copies SET after_sum = ?2 WHERE id = ?1",
                params![id, sum],
            )
            .map(drop)
    }

    /// The copies of changes that nobody said the end of (of `bot`'s, or of every bot's).
    pub fn pending_copies(&self, bot: Option<&str>) -> Result<Vec<Kept>> {
        let mut stmt = self.0.prepare_cached(&format!(
            "SELECT {KEPT_COLUMNS} FROM file_copies \
             WHERE state = 'pending' AND bot IS NOT NULL AND (?1 IS NULL OR bot = ?1) ORDER BY n"
        ))?;
        stmt.query_map([bot], kept_row)?.collect()
    }

    /// An undo that the service stopped in the middle of can be asked for again.
    pub fn end_lost_undos(&self) -> Result<()> {
        self.0
            .execute(
                "UPDATE file_copies SET state = 'done' WHERE state = 'undoing'",
                [],
            )
            .map(drop)
    }

    /// The copy `id`, whoever owns it.
    pub fn kept(&self, id: &str) -> Result<Option<Kept>> {
        self.0
            .query_row(
                &format!("SELECT {KEPT_COLUMNS} FROM file_copies WHERE id = ?1"),
                [id],
                kept_row,
            )
            .optional()
    }

    /// The copies of `bot`'s change `id` (a `tool_end`'s `undo`): the copy `id`, then the others
    /// its call kept, in order. Empty when `id` is not kept, not `bot`'s own, not a call's first
    /// copy, or when not every copy its call kept is here (one was not kept, or was dropped):
    /// a call is undone whole or not at all.
    pub fn change(&self, bot: &str, id: &str) -> Result<Vec<Kept>> {
        let first = self
            .kept(id)?
            .filter(|k| k.who == "bot" && k.bot.as_deref() == Some(bot) && k.change.is_none());
        let Some(first) = first else {
            return Ok(Vec::new());
        };
        let mut stmt = self.0.prepare_cached(&format!(
            "SELECT {KEPT_COLUMNS} FROM file_copies \
             WHERE change = ?1 AND bot = ?2 AND who = 'bot' ORDER BY n"
        ))?;
        let expected = first.copies as usize;
        let rest = stmt.query_map([id, bot], kept_row)?;
        let copies: Vec<Kept> = std::iter::once(Ok(first))
            .chain(rest)
            .collect::<Result<_>>()?;
        if copies.len() != expected {
            return Ok(Vec::new());
        }
        // A file the change did not get to has nothing to put back.
        Ok(copies
            .into_iter()
            .filter(|k| k.state != CopyState::NotDone)
            .collect())
    }

    /// Marks the change `id` undone: its first copy and the others its call kept.
    pub fn set_undone(&self, id: &str, at: u64) -> Result<()> {
        self.0
            .execute(
                "UPDATE file_copies SET undone_at = ?2 \
                 WHERE (id = ?1 OR change = ?1) AND state != 'not_done'",
                params![id, at],
            )
            .map(drop)
    }

    /// Every bot copy kept during `turn_id` for `bot`, oldest first (`n ASC`).
    pub fn turn_copies(&self, bot: &str, turn_id: &str) -> Result<Vec<Kept>> {
        let mut stmt = self.0.prepare_cached(&format!(
            "SELECT {KEPT_COLUMNS} FROM file_copies \
             WHERE who = 'bot' AND bot = ?1 AND turn_id = ?2 ORDER BY n ASC"
        ))?;
        stmt.query_map([bot, turn_id], kept_row)?.collect()
    }

    /// Marks every not-yet-undone bot copy of `turn_id` for `bot` as undone, and marks later
    /// touches of the same path within the turn as already told so `untold()` emits one accurate
    /// notice per reverted file (using the earliest row's `earlier IS NULL`).
    pub fn set_turn_undone(&self, bot: &str, turn_id: &str, at: u64) -> Result<usize> {
        let tx = self.0.unchecked_transaction()?;
        let updated = tx.execute(
            "UPDATE file_copies SET undone_at = ?3 \
             WHERE who = 'bot' AND bot = ?1 AND turn_id = ?2 AND undone_at IS NULL \
             AND state != 'not_done'",
            params![bot, turn_id, at],
        )?;
        tx.execute(
            "UPDATE file_copies SET told = 1 \
             WHERE who = 'bot' AND bot = ?1 AND turn_id = ?2 \
               AND n NOT IN ( \
                   SELECT MIN(n) FROM file_copies \
                   WHERE who = 'bot' AND bot = ?1 AND turn_id = ?2 \
                   GROUP BY path \
               )",
            params![bot, turn_id],
        )?;
        tx.commit()?;
        Ok(updated)
    }

    /// The digests of everything `bot`'s own changes left at `path`.
    pub fn left_at(&self, bot: &str, path: &str) -> Result<Vec<String>> {
        let mut stmt = self.0.prepare_cached(
            "SELECT after_sum FROM file_copies WHERE who = 'bot' AND bot = ?1 AND path = ?2 \
             AND state != 'not_done' AND after_sum IS NOT NULL",
        )?;
        stmt.query_map([bot, path], |r| r.get(0))?.collect()
    }

    /// The files `bot`'s own changes left and that it did not remove or undo since, each once, by
    /// the newest change of it, the newest first. Of a deleted conversation some changes are kept
    /// (`forget`); they are not told here.
    pub fn files_left(&self, bot: &str) -> Result<Vec<Left>> {
        let mut stmt = self.0.prepare_cached(
            "SELECT path, turn_id, at, \
             (SELECT id FROM conversations c WHERE c.id = f.conversation AND c.bot = f.bot) \
             FROM file_copies f WHERE n IN (SELECT MAX(n) FROM file_copies \
             WHERE bot = ?1 AND who = 'bot' AND state = 'done' AND undone_at IS NULL \
             AND conversation IN (SELECT id FROM conversations) \
             GROUP BY path) \
             AND after_sum IS NOT NULL ORDER BY n DESC",
        )?;
        stmt.query_map([bot], |r| {
            Ok(Left {
                path: r.get(0)?,
                turn_id: r.get(1)?,
                at: r.get(2)?,
                conversation: r.get(3)?,
            })
        })?
        .collect()
    }

    /// The files any bot's own changes have left inside an app.
    pub fn written_in_apps(&self) -> Result<Vec<String>> {
        let mut stmt = self.0.prepare_cached(
            "SELECT DISTINCT path FROM file_copies WHERE who = 'bot' AND path LIKE '%.app/%' \
             AND state != 'not_done' AND after_sum IS NOT NULL",
        )?;
        stmt.query_map([], |r| r.get(0))?.collect()
    }

    /// The earlier versions of the file at `path` (those with content), newest first.
    pub fn versions(&self, path: &str) -> Result<Vec<Version>> {
        let mut stmt = self.0.prepare_cached(
            "SELECT id, at, LENGTH(earlier), who FROM file_copies \
             WHERE path = ?1 AND earlier IS NOT NULL AND state != 'not_done' ORDER BY n DESC",
        )?;
        stmt.query_map([path], |r| {
            Ok(Version {
                id: r.get(0)?,
                at_ms: r.get(1)?,
                bytes: r.get(2)?,
                by: r.get(3)?,
            })
        })?
        .collect()
    }

    /// The files `bot`'s own `write` and `edit` changed (in `conversation`, when given), each
    /// once, by path: `true` when the first change made the file.
    pub fn changed_files(
        &self,
        bot: &str,
        conversation: Option<&str>,
    ) -> Result<Vec<(String, bool)>> {
        let mut stmt = self.0.prepare_cached(
            "SELECT path, earlier IS NULL FROM file_copies WHERE n IN (SELECT MIN(n) FROM file_copies \
             WHERE bot = ?1 AND who = 'bot' AND state != 'not_done' \
             AND (?2 IS NULL OR conversation = ?2) GROUP BY path) \
             ORDER BY path",
        )?;
        stmt.query_map(params![bot, conversation], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect()
    }

    /// What the file `path` was before the first change of `bot`'s own `write` or `edit` (in
    /// `conversation`, when given): `Some(None)` when that change made it, `None` when no
    /// change is kept.
    pub fn first_copy(
        &self,
        bot: &str,
        conversation: Option<&str>,
        path: &str,
    ) -> Result<Option<Option<Vec<u8>>>> {
        self.0
            .query_row(
                "SELECT earlier FROM file_copies WHERE bot = ?1 AND who = 'bot' AND path = ?3 \
                 AND state != 'not_done' AND (?2 IS NULL OR conversation = ?2) ORDER BY n LIMIT 1",
                params![bot, conversation, path],
                |r| r.get(0),
            )
            .optional()
    }

    /// The newest version (one with content) of each file whose path starts with `dir/`, newest first.
    pub fn latest_under(&self, dir: &str) -> Result<Vec<(String, Version)>> {
        let mut stmt = self.0.prepare_cached(
            "SELECT path, id, at, LENGTH(earlier), who FROM file_copies \
             WHERE substr(path, 1, ?2) = ?1 AND earlier IS NOT NULL AND state != 'not_done' \
             ORDER BY n DESC",
        )?;
        let prefix = format!("{dir}/");
        let rows = stmt.query_map(params![prefix, prefix.chars().count()], |r| {
            Ok((
                r.get::<_, String>(0)?,
                Version {
                    id: r.get(1)?,
                    at_ms: r.get(2)?,
                    bytes: r.get(3)?,
                    by: r.get(4)?,
                },
            ))
        })?;
        let mut seen = std::collections::HashSet::new();
        let mut latest = Vec::new();
        for row in rows {
            let (path, version) = row?;
            if seen.insert(path.clone()) {
                latest.push((path, version));
            }
        }
        Ok(latest)
    }

    /// The changes of the bot that the user undid and the bot has not been told of, oldest
    /// first: `(id, path, created)`, where `created` says the change made the file.
    pub fn untold(&self, bot: &str) -> Result<Vec<(String, String, bool)>> {
        let mut stmt = self.0.prepare_cached(
            "SELECT id, path, earlier IS NULL FROM file_copies \
             WHERE bot = ?1 AND who = 'bot' AND undone_at IS NOT NULL AND told = 0 \
             ORDER BY n LIMIT 20",
        )?;
        stmt.query_map([bot], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect()
    }

    pub fn set_told(&self, ids: &[String]) -> Result<()> {
        for id in ids {
            self.0
                .execute("UPDATE file_copies SET told = 1 WHERE id = ?1", [id])?;
        }
        Ok(())
    }

    /// Stores metadata for one recorded thumbnail frame in `step_frames`.
    pub fn insert_step_frame(&self, bot: &str, frame: &StepFrame, filename: &str) -> Result<()> {
        self.0
            .execute(
                "INSERT INTO step_frames(id, bot, conversation, routine_id, step_index, label, mime, bytes, sha256, filename, at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    frame.id,
                    bot,
                    frame.conversation,
                    frame.routine_id,
                    frame.step_index,
                    frame.label,
                    frame.mime,
                    frame.bytes,
                    frame.sha256,
                    filename,
                    frame.at_ms,
                ],
            )
            .map(drop)
    }

    /// Lists recorded thumbnail frames for `bot`, newest first, optionally filtered by
    /// `conversation` and/or `routine_id`. `limit` is clamped to at most 200.
    pub fn list_step_frames(
        &self,
        bot: &str,
        conversation: Option<&str>,
        routine_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<StepFrame>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let capped = limit.min(200) as i64;
        let mut stmt = self.0.prepare_cached(
            "SELECT id, conversation, routine_id, step_index, label, mime, bytes, sha256, at \
             FROM step_frames \
             WHERE bot = ?1 \
               AND (?2 IS NULL OR conversation = ?2) \
               AND (?3 IS NULL OR routine_id = ?3) \
             ORDER BY at DESC, id DESC \
             LIMIT ?4",
        )?;
        stmt.query_map(
            params![bot, conversation, routine_id, capped],
            step_frame_row,
        )?
        .collect()
    }

    /// Returns metadata and relative filename for one step frame of `bot`.
    pub fn step_frame_file(&self, bot: &str, id: &str) -> Result<Option<(StepFrame, String)>> {
        self.0
            .query_row(
                "SELECT id, conversation, routine_id, step_index, label, mime, bytes, sha256, at, filename \
                 FROM step_frames \
                 WHERE bot = ?1 AND id = ?2",
                [bot, id],
                |r| Ok((step_frame_row(r)?, r.get(9)?)),
            )
            .optional()
    }

    /// Evicts oldest step frames for `bot` (by `(at ASC, id ASC)`) until retained bytes are at
    /// most `max_bytes`, returning the evicted filenames so the caller can unlink them on disk.
    pub fn prune_step_frames(&self, bot: &str, max_bytes: u64) -> Result<Vec<String>> {
        let tx = self.0.unchecked_transaction()?;
        let mut total: u64 = tx.query_row(
            "SELECT COALESCE(SUM(bytes), 0) FROM step_frames WHERE bot = ?1",
            [bot],
            |r| r.get(0),
        )?;
        if total <= max_bytes {
            tx.commit()?;
            return Ok(Vec::new());
        }
        let mut stmt = tx.prepare(
            "SELECT id, bytes, filename FROM step_frames WHERE bot = ?1 ORDER BY at ASC, id ASC",
        )?;
        let rows: Vec<(String, u64, String)> = stmt
            .query_map([bot], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<_>>()?;
        drop(stmt);
        let mut evicted = Vec::new();
        for (id, bytes, filename) in rows {
            if total <= max_bytes {
                break;
            }
            tx.execute("DELETE FROM step_frames WHERE id = ?1", [&id])?;
            total = total.saturating_sub(bytes);
            evicted.push(filename);
        }
        tx.commit()?;
        Ok(evicted)
    }

    /// Enqueues a secret-scrubbed routine delivery for `bot` and enforces `MAX_OUTBOX_PER_BOT`
    /// by pruning the oldest dead-lettered rows first.
    #[cfg(test)]
    pub fn enqueue_outbox(
        &self,
        bot: &str,
        routine_id: &str,
        kind: &str,
        chat: &str,
        text: &str,
        now_ms: u64,
    ) -> Result<i64> {
        let delivery = NewDelivery {
            bot,
            routine_id,
            kind,
            chat,
            reply_to: None,
            text,
            file: None,
            conversation: None,
            note_of: None,
        };
        self.deliver(&delivery, now_ms).map(|(id, _)| id)
    }

    /// Puts one delivery in the outbox: its id, and whether one that Today lists made room for it.
    pub fn deliver(&self, delivery: &NewDelivery, now_ms: u64) -> Result<(i64, bool)> {
        let tx = self.0.unchecked_transaction()?;
        let put = put_delivery(&tx, delivery, now_ms)?;
        tx.commit()?;
        Ok(put)
    }

    /// The later turn `id`, set in a chat, is over: it goes, and its answer goes out.
    /// Says whether one that Today lists made room for it.
    pub fn answer_later(&self, id: i64, delivery: &NewDelivery, now_ms: u64) -> Result<bool> {
        let tx = self.0.unchecked_transaction()?;
        tx.execute(
            "DELETE FROM later WHERE bot = ?1 AND id = ?2",
            params![delivery.bot, id],
        )?;
        let (_, made_room) = put_delivery(&tx, delivery, now_ms)?;
        tx.commit()?;
        Ok(made_room)
    }

    /// Reads one `delivery_outbox` row by id.
    pub fn outbox_row(&self, id: i64) -> Result<Option<OutboxRow>> {
        self.0
            .query_row(outbox_rows!("WHERE id = ?1"), [id], outbox_row_from)
            .optional()
    }

    /// Non-dead-lettered outbox rows whose `next_retry_ms <= now_ms`, soonest first.
    pub fn due_outbox(&self, now_ms: u64, limit: usize) -> Result<Vec<OutboxRow>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let mut stmt = self.0.prepare_cached(outbox_rows!(
            "WHERE dead_lettered = 0 AND next_retry_ms <= ?1 AND ",
            not_held!(),
            "ORDER BY next_retry_ms ASC, id ASC \
             LIMIT ?2"
        ))?;
        let rows = stmt.query_map(params![now_ms, limit as i64], outbox_row_from)?;
        rows.collect()
    }

    /// Earliest `next_retry_ms` among non-dead-lettered outbox rows whose `id` is not in
    /// `exclude_ids`.
    pub fn next_outbox_due(&self, exclude_ids: &HashSet<i64>) -> Result<Option<u64>> {
        let fetch = (exclude_ids.len() + 1) as i64;
        let mut stmt = self.0.prepare_cached(concat!(
            "SELECT id, next_retry_ms FROM delivery_outbox WHERE dead_lettered = 0 AND ",
            not_held!(),
            "ORDER BY next_retry_ms ASC, id ASC LIMIT ?1",
        ))?;
        let mut rows = stmt.query([fetch])?;
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            if !exclude_ids.contains(&id) {
                return Ok(Some(row.get(1)?));
            }
        }
        Ok(None)
    }

    /// Deletes a delivered outbox row, and the note that said it was not sent.
    pub fn delete_outbox(&self, id: i64) -> Result<()> {
        self.0.execute(
            "DELETE FROM delivery_outbox WHERE id = ?1 OR note_of = ?1",
            [id],
        )?;
        Ok(())
    }

    /// The first `pieces` of the text of outbox row `id` are in the chat.
    pub fn outbox_pieces_sent(&self, id: i64, pieces: usize) -> Result<()> {
        self.0.execute(
            "UPDATE delivery_outbox SET pieces_sent = ?2, unsure = 0 WHERE id = ?1",
            params![id, pieces as i64],
        )?;
        Ok(())
    }

    /// Records a failed delivery attempt with scrubbed/truncated `error`. A `Permanent` failure,
    /// or the `OUTBOX_MAX_ATTEMPTS`th failure, marks `dead_lettered = 1`; otherwise the next try
    /// is scheduled by `channels::outbox_wait_ms` (`fixed` is the test setting, `rand` the
    /// jitter). The read and write share one `BEGIN IMMEDIATE` transaction.
    /// Returns `Ok(true)` when the row transitioned to dead-lettered.
    pub fn record_outbox_failure(
        &self,
        id: i64,
        error: &str,
        now_ms: u64,
        class: FailClass,
        fixed: Option<u64>,
        rand: u64,
    ) -> Result<bool> {
        let tx = rusqlite::Transaction::new_unchecked(&self.0, TransactionBehavior::Immediate)?;
        let current: Option<u32> = tx
            .query_row(
                "SELECT attempts FROM delivery_outbox WHERE id = ?1",
                [id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(prev_attempts) = current else {
            tx.commit()?;
            return Ok(false);
        };
        let next_attempts = prev_attempts.saturating_add(1);
        let lost = crate::channels::answer_lost(error);
        let wait = if next_attempts >= OUTBOX_MAX_ATTEMPTS {
            None
        } else {
            outbox_wait_ms(class, prev_attempts, fixed, rand)
        };
        let dead = if let Some(delay) = wait {
            let next_retry = now_ms.saturating_add(delay);
            tx.execute(
                "UPDATE delivery_outbox \
                 SET attempts = ?2, next_retry_ms = ?3, last_error = ?4, dead_lettered = 0, \
                     unsure = unsure OR ?5 \
                 WHERE id = ?1",
                params![id, next_attempts, next_retry, error, lost],
            )?;
            false
        } else {
            tx.execute(
                "UPDATE delivery_outbox \
                 SET attempts = ?2, next_retry_ms = 0, last_error = ?3, dead_lettered = 1, \
                     unsure = unsure OR ?4 \
                 WHERE id = ?1",
                params![id, next_attempts, error, lost],
            )?;
            true
        };
        tx.commit()?;
        Ok(dead)
    }

    /// Permanently marks an outbox row dead-lettered (e.g. missing channel token or unpaired chat).
    pub fn dead_letter_outbox(&self, id: i64, error: &str) -> Result<()> {
        self.0.execute(
            "UPDATE delivery_outbox \
             SET dead_lettered = 1, next_retry_ms = 0, last_error = ?2 \
             WHERE id = ?1",
            params![id, error],
        )?;
        Ok(())
    }

    /// Lists outbox rows, optionally filtered to one `bot` and/or only dead-lettered entries,
    /// oldest first.
    pub fn list_outbox(&self, bot: Option<&str>, dead_only: bool) -> Result<Vec<OutboxRow>> {
        match (bot, dead_only) {
            (Some(bot), true) => {
                let mut stmt = self.0.prepare_cached(outbox_rows!(
                    "WHERE bot = ?1 AND dead_lettered = 1 ORDER BY id ASC"
                ))?;
                let rows = stmt.query_map([bot], outbox_row_from)?;
                rows.collect()
            }
            (Some(bot), false) => {
                let mut stmt = self
                    .0
                    .prepare_cached(outbox_rows!("WHERE bot = ?1 ORDER BY id ASC"))?;
                let rows = stmt.query_map([bot], outbox_row_from)?;
                rows.collect()
            }
            (None, true) => {
                let mut stmt = self
                    .0
                    .prepare_cached(outbox_rows!("WHERE dead_lettered = 1 ORDER BY id ASC"))?;
                let rows = stmt.query_map([], outbox_row_from)?;
                rows.collect()
            }
            (None, false) => {
                let mut stmt = self.0.prepare_cached(outbox_rows!("ORDER BY id ASC"))?;
                let rows = stmt.query_map([], outbox_row_from)?;
                rows.collect()
            }
        }
    }

    /// What Today shows: the rows that were given up and those the person is having tried again,
    /// newest first.
    pub fn undelivered(&self) -> Result<Vec<OutboxRow>> {
        let mut stmt = self.0.prepare_cached(outbox_rows!(
            "WHERE dead_lettered = 1 OR attempts >= ?1 ORDER BY id DESC"
        ))?;
        let rows = stmt.query_map([OUTBOX_MAX_ATTEMPTS], outbox_row_from)?;
        rows.collect()
    }

    /// Makes an outbox row due now. One that was given up gets one try (`OutboxRow::asked_again`):
    /// it is sent, or given up again at once with the new reason, so that the person who asked
    /// sees what came of it. Returns `Ok(true)` if the row existed.
    pub fn retry_outbox(&self, id: i64) -> Result<bool> {
        let changed = self.0.execute(
            "UPDATE delivery_outbox \
             SET attempts = CASE WHEN dead_lettered = 1 THEN ?2 ELSE attempts END, \
                 dead_lettered = 0, next_retry_ms = 0 \
             WHERE id = ?1",
            params![id, OUTBOX_MAX_ATTEMPTS],
        )?;
        Ok(changed > 0)
    }

    /// Deletes a dead-lettered outbox row. Refuses active (non-dead-lettered) rows.
    pub fn dismiss_outbox(&self, id: i64) -> Result<DismissOutbox> {
        let tx = self.0.unchecked_transaction()?;
        let dead: Option<i64> = tx
            .query_row(
                "SELECT dead_lettered FROM delivery_outbox WHERE id = ?1",
                [id],
                |r| r.get(0),
            )
            .optional()?;
        let outcome = match dead {
            None => DismissOutbox::NotFound,
            Some(0) => DismissOutbox::NotDeadLettered,
            Some(_) => {
                tx.execute("DELETE FROM delivery_outbox WHERE id = ?1", [id])?;
                DismissOutbox::Deleted
            }
        };
        tx.commit()?;
        Ok(outcome)
    }

    /// All outbox rows belonging to `bot`, oldest first.
    #[cfg(test)]
    pub fn outbox_for_bot(&self, bot: &str) -> Result<Vec<OutboxRow>> {
        self.list_outbox(Some(bot), false)
    }

    /// Inserts or updates provenance metadata for one bot memory note.
    pub fn upsert_memory_provenance(
        &self,
        bot: &str,
        name: &str,
        sha256: &str,
        origin: &str,
        updated_at: u64,
    ) -> Result<()> {
        self.0.execute(
            "INSERT INTO memory_provenance(bot, name, sha256, origin, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5) \
             ON CONFLICT(bot, name) DO UPDATE SET \
                 sha256 = excluded.sha256, \
                 origin = excluded.origin, \
                 updated_at = excluded.updated_at",
            params![bot, name, sha256, origin, updated_at],
        )?;
        Ok(())
    }

    /// Returns the recorded provenance row for one bot memory note, if any.
    #[cfg(test)]
    pub fn memory_provenance(&self, bot: &str, name: &str) -> Result<Option<MemoryProvenance>> {
        self.0
            .query_row(
                "SELECT sha256, origin, updated_at FROM memory_provenance \
                 WHERE bot = ?1 AND name = ?2",
                params![bot, name],
                |r| {
                    Ok(MemoryProvenance {
                        sha256: r.get(0)?,
                        origin: r.get(1)?,
                        updated_at: r.get(2)?,
                    })
                },
            )
            .optional()
    }

    /// Returns all recorded memory provenance rows for `bot`, keyed by note name.
    pub fn all_memory_provenance(&self, bot: &str) -> Result<BTreeMap<String, MemoryProvenance>> {
        let mut stmt = self.0.prepare(
            "SELECT name, sha256, origin, updated_at FROM memory_provenance WHERE bot = ?1",
        )?;
        let rows = stmt
            .query_map([bot], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    MemoryProvenance {
                        sha256: r.get(1)?,
                        origin: r.get(2)?,
                        updated_at: r.get(3)?,
                    },
                ))
            })?
            .collect::<Result<BTreeMap<_, _>>>()?;
        Ok(rows)
    }

    /// Removes the provenance row for one bot memory note.
    pub fn delete_memory_provenance(&self, bot: &str, name: &str) -> Result<()> {
        self.0.execute(
            "DELETE FROM memory_provenance WHERE bot = ?1 AND name = ?2",
            params![bot, name],
        )?;
        Ok(())
    }
}

/// Maximum number of `delivery_outbox` rows retained per bot.
pub const MAX_OUTBOX_PER_BOT: usize = 100;

/// One row of `delivery_outbox`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutboxRow {
    pub id: i64,
    pub bot: String,
    pub routine_id: String,
    pub kind: String,
    pub chat: String,
    pub text: String,
    pub attempts: u32,
    pub next_retry_ms: u64,
    pub last_error: String,
    pub dead_lettered: bool,
    pub created_at: u64,
    pub reply_to: Option<String>,
    pub file: Option<SentFile>,
    pub conversation: Option<String>,
    /// How many pieces of a long text are in the chat already.
    pub pieces_sent: usize,
    /// A try of the piece that is next, or of the file, may have arrived: its answer was lost.
    pub unsure: bool,
}

impl OutboxRow {
    /// It had been given up, and the person asked for one more try. No other row that is still to
    /// be sent has failed so often.
    pub fn asked_again(&self) -> bool {
        !self.dead_lettered && self.attempts >= OUTBOX_MAX_ATTEMPTS
    }
}

/// Puts a delivery in the outbox, which holds at most `MAX_OUTBOX_PER_BOT` of a bot: its oldest
/// dead-lettered ones make room first. Its id, and whether one that Today lists went.
fn put_delivery(tx: &rusqlite::Transaction, d: &NewDelivery, now_ms: u64) -> Result<(i64, bool)> {
    tx.execute(
        "INSERT INTO delivery_outbox(bot, routine_id, kind, chat, text, attempts, next_retry_ms, last_error, dead_lettered, created_at, reply_to, file, conversation, note_of) \
         VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6, '', 0, ?6, ?7, ?8, ?9, ?10)",
        params![
            d.bot,
            d.routine_id,
            d.kind,
            d.chat,
            d.text,
            now_ms,
            d.reply_to,
            d.file.map(json),
            d.conversation,
            d.note_of
        ],
    )?;
    let id = tx.last_insert_rowid();
    let count: i64 = tx.query_row(
        "SELECT COUNT(*) FROM delivery_outbox WHERE bot = ?1",
        [d.bot],
        |r| r.get(0),
    )?;
    let excess = (count as usize).saturating_sub(MAX_OUTBOX_PER_BOT);
    let mut listed = false;
    if excess > 0 {
        listed = delete_listed(
            tx,
            "DELETE FROM delivery_outbox \
             WHERE id IN ( \
                 SELECT id FROM delivery_outbox \
                 WHERE bot = ?1 AND id != ?2 \
                 ORDER BY dead_lettered DESC, id ASC \
                 LIMIT ?3 \
             ) RETURNING dead_lettered, attempts",
            params![d.bot, id, excess as i64],
        )?;
    }
    Ok((id, listed))
}

/// Runs `sql`, which deletes outbox rows and returns `dead_lettered` and `attempts` of each, and
/// says whether Today lists one of them (`Store::undelivered`).
fn delete_listed(tx: &Connection, sql: &str, params: impl rusqlite::Params) -> Result<bool> {
    let gone: Vec<(bool, u32)> = (tx.prepare(sql)?)
        .query_map(params, |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_>>()?;
    Ok((gone.iter()).any(|(dead, attempts)| *dead || *attempts >= OUTBOX_MAX_ATTEMPTS))
}

fn outbox_row_from(r: &rusqlite::Row<'_>) -> Result<OutboxRow> {
    Ok(OutboxRow {
        id: r.get(0)?,
        bot: r.get(1)?,
        routine_id: r.get(2)?,
        kind: r.get(3)?,
        chat: r.get(4)?,
        text: r.get(5)?,
        attempts: r.get(6)?,
        next_retry_ms: r.get(7)?,
        last_error: r.get(8)?,
        dead_lettered: r.get::<_, i64>(9)? != 0,
        created_at: r.get(10)?,
        reply_to: r.get(11)?,
        file: (r.get::<_, Option<String>>(12)?).map(parse).transpose()?,
        conversation: r.get(13)?,
        pieces_sent: r.get::<_, i64>(14)?.max(0) as usize,
        unsure: r.get(15)?,
    })
}

#[cfg(test)]
mod tests {

    #[test]
    fn the_texts_a_bots_instructions_had_are_kept_and_go_with_the_bot() {
        let dir = std::env::temp_dir().join(format!("appd-store-versions-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open(&dir.join("app.db")).unwrap();
        store.create_bot("b1", "Ada", 1).unwrap();
        let minute = 60_000;
        let kept = |store: &Store| -> Vec<(Option<u64>, String)> {
            let all = store.instruction_versions("b1").unwrap();
            all.into_iter().map(|(_, at, text)| (at, text)).collect()
        };
        let at = |n: u64, text: &str| (Some(n * minute), text.to_owned());
        let save = |store: &Store, old: &str, new: &str, n: u64, brought: bool| {
            store
                .keep_instructions("b1", (old, new), n * minute, brought)
                .unwrap();
        };
        save(&store, "first", "A", 10, false);
        save(&store, "A", "B", 20, false);
        // A save a minute later is the same change; bringing one back never takes a place.
        save(&store, "B", "C", 21, false);
        save(&store, "C", "A", 22, true);
        assert_eq!(
            kept(&store),
            [
                at(22, "A"),
                at(21, "C"),
                at(10, "A"),
                (None, "first".into())
            ]
        );
        for n in 0..40 {
            save(&store, "x", &n.to_string(), 100 + n * 5, false);
        }
        let all = kept(&store);
        assert_eq!((all.len(), &all[0].1), (30, &"39".to_owned()));
        store.delete_bot("b1").unwrap();
        assert!(kept(&store).is_empty());
    }

    #[test]
    fn a_bot_on_the_old_claude_connection_is_moved_to_the_new_and_told_once() {
        let dir = std::env::temp_dir().join(format!("appd-store-adapter-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open(&dir.join("app.db")).unwrap();
        let commands = [
            r#"["claude-code-acp"]"#,
            r#"["ssh","build-box","npx","@zed-industries/claude-code-acp"]"#,
            r#"["docker","run","-i","my-image","claude-code-acp"]"#,
            r#"["env","CLAUDE_CONFIG_DIR=/x","npx","@agentclientprotocol/claude-agent-acp@0.107.0"]"#,
            r#"["opencode","acp","--cwd","/Users/a/dev/claude-code-acp"]"#,
            r#"["/opt/claude-code-acp"]"#,
            r#"["claude-code-acp","--x"]"#,
        ];
        for (i, command) in commands.iter().enumerate() {
            let bot = format!("b{i}");
            store.create_bot(&bot, &bot, 1).unwrap();
            let words: Vec<String> = serde_json::from_str(command).unwrap();
            store.set_agent(&bot, Some(&words), false).unwrap();
            store
                .0
                .execute(
                    "UPDATE agents SET command = ?2 WHERE bot = ?1",
                    [&bot, *command],
                )
                .unwrap();
        }
        drop(store);
        // Opened twice: what was said is said once.
        drop(Store::open(&dir.join("app.db")).unwrap());
        let store = Store::open(&dir.join("app.db")).unwrap();
        for (i, command) in commands.iter().enumerate() {
            let bot = format!("b{i}");
            let kept: String = store
                .0
                .query_row("SELECT command FROM agents WHERE bot = ?1", [&bot], |r| {
                    r.get(0)
                })
                .unwrap();
            let told: Vec<String> = store
                .0
                .prepare(
                    "SELECT entry FROM transcript JOIN conversations \
                     ON conversations.id = transcript.conversation WHERE bot = ?1",
                )
                .unwrap()
                .query_map([&bot], |r| r.get(0))
                .unwrap()
                .collect::<std::result::Result<_, _>>()
                .unwrap();
            if i == 0 {
                assert_eq!(kept, r#"["claude-agent-acp"]"#);
                assert_eq!(told.len(), 1, "{told:?}");
                let said = &told[0];
                assert!(said.contains(r#""type":"notice""#), "{said}");
                assert!(
                    said.contains("claude-code-acp to claude-agent-acp"),
                    "{said}"
                );
                assert!(said.contains("Settings, under Engine"), "{said}");
            } else {
                assert_eq!(&kept, command);
                assert!(told.is_empty(), "{told:?}");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stored_connector_and_routine_shapes_scrub_secrets_and_match_hashes() {
        let tok_a = format!("{}{}", "tok_", "a".repeat(24));
        let tok_b = format!("{}{}", "tok_", "b".repeat(24));
        let hash_a = token_hash(&tok_a);
        let hash_b = token_hash(&tok_b);
        assert_eq!(hash_a.len(), 64);
        assert!(hash_a.bytes().all(|b| b.is_ascii_hexdigit()));
        assert!(hashes_equal(&hash_a, &token_hash(&tok_a)));
        assert!(!hashes_equal(&hash_a, &hash_b));

        // Legacy connector JSON without keychainSecret deserializes cleanly.
        let env_val = format!("{}{}", "env_", "z".repeat(20));
        let legacy_conn = serde_json::json!({
            "name": "cli",
            "enabled": true,
            "transport": {"type": "stdio", "command": "npx", "args": [], "env": {"KEY": env_val}},
        })
        .to_string();
        let parsed: StoredConnector = parse(legacy_conn).unwrap();
        assert_eq!(parsed.keychain_secret, None);
        assert_eq!(connector_secret_map(&parsed.connector).1["KEY"], env_val);

        // Scrubbed connector JSON holds zero secret values and records keychainSecret.
        let mut scrubbed = parsed.connector.clone();
        connector_secret_map_mut(&mut scrubbed).1.clear();
        let serialized = json(&StoredConnector {
            connector: scrubbed,
            keychain_secret: Some(ConnectorSecret::Env),
        });
        assert!(!serialized.contains(&env_val));
        let round: StoredConnector = parse(serialized).unwrap();
        assert_eq!(round.keychain_secret, Some(ConnectorSecret::Env));
        assert!(connector_secret_map(&round.connector).1.is_empty());

        // Scrubbed routine JSON holds hookTokenHash and zero raw hookToken.
        let routine = Routine {
            id: Some("abcd1234".into()),
            name: "Hook".into(),
            prompt: "Run.".into(),
            enabled: true,
            webhook: true,
            hook_token: None,
            ..Routine::default()
        };
        let stored_r = json(&StoredRoutine {
            routine,
            hook_token_hash: Some(hash_a.clone()),
            starting: None,
        });
        assert!(!stored_r.contains(&tok_a));
        assert!(!stored_r.contains("hookToken\""));
        let round_r: StoredRoutine = parse(stored_r).unwrap();
        assert_eq!(round_r.hook_token_hash.as_deref(), Some(hash_a.as_str()));
        assert_eq!(round_r.routine.hook_token, None);
        assert!(round_r.routine.webhook);
    }

    #[test]
    fn a_database_of_version_4_is_indexed_again_once_and_an_older_service_can_still_write_it() {
        let dir = std::env::temp_dir().join(format!("appd-store-refold-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("app.db");
        let store = Store::open(&db_path).unwrap();
        store.create_bot("a", "Ada", 1).unwrap();
        let conv = store.current_conversation("a").unwrap();
        let entry = serde_json::json!({"type": "prompt", "nonce": "n1", "text": "Cà phê Đà Nẵng"});
        let seq = store.append(&conv, 1, &entry).unwrap();
        store
            .upsert_memory(Owner::Bot("a"), "quán.md", "Cà phê Đà Nẵng", 1)
            .unwrap();
        // An action that waits is as sure after the move as before it.
        let waiting: BriefCard = serde_json::from_value(serde_json::json!({
            "id": "one", "bot": "a", "conversation": conv, "title": "T", "summary": "S",
            "atMs": 1, "actions": [{"id": "x", "label": "Send it", "preview": "p",
                "tool": "mail__send", "status": "pending"}],
        }))
        .unwrap();
        store.put_brief(&waiting).unwrap();
        drop(store);

        // The indexes and triggers as version 4 made them.
        let old = Connection::open(&db_path).unwrap();
        old.execute_batch(
            "DROP TRIGGER search_items_ai; DROP TRIGGER search_items_ad; DROP TRIGGER search_items_au;
             DROP TRIGGER memory_index_ai; DROP TRIGGER memory_index_ad; DROP TRIGGER memory_index_au;
             DROP TABLE search_fts; DROP TABLE memory_fts;
             CREATE VIRTUAL TABLE search_fts USING fts5(text, content='search_items', content_rowid='seq', tokenize='trigram');
             CREATE TRIGGER search_items_ai AFTER INSERT ON search_items BEGIN INSERT INTO search_fts(rowid, text) VALUES (new.seq, new.text); END;
             CREATE TRIGGER search_items_ad AFTER DELETE ON search_items BEGIN INSERT INTO search_fts(search_fts, rowid, text) VALUES('delete', old.seq, old.text); END;
             CREATE TRIGGER search_items_au AFTER UPDATE ON search_items BEGIN INSERT INTO search_fts(search_fts, rowid, text) VALUES('delete', old.seq, old.text); INSERT INTO search_fts(rowid, text) VALUES (new.seq, new.text); END;
             CREATE VIRTUAL TABLE memory_fts USING fts5(name, text, content='memory_index', content_rowid='id', tokenize='trigram');
             CREATE TRIGGER memory_index_ai AFTER INSERT ON memory_index BEGIN INSERT INTO memory_fts(rowid, name, text) VALUES (new.id, new.name, new.text); END;
             CREATE TRIGGER memory_index_ad AFTER DELETE ON memory_index BEGIN INSERT INTO memory_fts(memory_fts, rowid, name, text) VALUES('delete', old.id, old.name, old.text); END;
             CREATE TRIGGER memory_index_au AFTER UPDATE ON memory_index BEGIN INSERT INTO memory_fts(memory_fts, rowid, name, text) VALUES('delete', old.id, old.name, old.text); INSERT INTO memory_fts(rowid, name, text) VALUES (new.id, new.name, new.text); END;
             INSERT INTO search_fts(search_fts) VALUES('rebuild');
             INSERT INTO memory_fts(memory_fts) VALUES('rebuild');
             PRAGMA user_version = 4;",
        )
        .unwrap();
        drop(old);

        let store = Store::open(&db_path).unwrap();
        // Quoted, every term is long enough for the index; else the rows are read.
        let phrase = "\"ca phe\"";
        for query in [phrase, "ca phe", "da nang"] {
            assert_eq!(store.search(None, None, query, 10).unwrap()[0].seq, seq);
            let notes = store.search_memory(Some("a"), None, query, 10).unwrap();
            assert_eq!(notes[0].name, "quán.md");
        }
        assert!(dir.join("app.db.before-5").exists());
        assert_eq!(store.brief("a", "one").unwrap(), Some(waiting));
        // A row taken out of the index by hand stays out: a second open does not make it again.
        store
            .0
            .execute("DELETE FROM search_fts WHERE rowid = ?1", [seq])
            .unwrap();
        drop(store);
        let store = Store::open(&db_path).unwrap();
        assert!(store.search(None, None, phrase, 10).unwrap().is_empty());
        drop(store);

        // A service that has no `fold` writes, changes and deletes rows without an error.
        let older = Connection::open(&db_path).unwrap();
        older
            .execute(
                "INSERT INTO search_items(seq, conversation, at, kind, text) VALUES (999, ?1, 2, 'reply', 'x')",
                [&conv],
            )
            .unwrap();
        older
            .execute_batch(
                "UPDATE search_items SET text = text || 'y' WHERE seq = 999;
                 DELETE FROM search_items;
                 UPDATE memory_index SET text = 'z';
                 DELETE FROM memory_index;",
            )
            .unwrap();
        drop(older);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    use super::*;
    use proto::routines::RunOutcome;

    #[test]
    fn a_bots_copies_are_bounded_and_the_oldest_go_first_without_touching_another_bots() {
        let dir = std::env::temp_dir().join(format!("appd-store-copies-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open(&dir.join("app.db")).unwrap();
        store.create_bot("b1", "Ada", 1).unwrap();
        store.create_bot("b2", "Bo", 1).unwrap();
        let copy = |id: &str, bytes: usize| Kept {
            id: id.into(),
            conversation: String::new(),
            path: "/f".into(),
            earlier: Some(vec![0; bytes]),
            after: None,
            who: "bot",
            at: 1,
            bot: None,
            change: None,
            copies: 1,
            turn_id: None,
            state: CopyState::Done,
            undone: false,
        };
        store.keep(Owner::Bot("b2"), &copy("other", 1)).unwrap();
        // Fifty whole-file copies fill the bound: the entries' own weight tips it over.
        let file = proto::undo::MAX_FILE as usize;
        for n in 0..51 {
            store
                .keep(Owner::Bot("b1"), &copy(&format!("c{n}"), file))
                .unwrap();
        }
        let kept = |id: &str| store.kept(id).unwrap().is_some();
        assert!(!kept("c0") && !kept("c1"), "the oldest are dropped");
        assert!(kept("c2") && kept("c50"), "the newest are kept");
        assert!(kept("other"));
        let held: u64 = (0..51).filter(|n| kept(&format!("c{n}"))).count() as u64;
        assert!(held * (proto::undo::MAX_FILE + proto::undo::ENTRY) <= proto::undo::MAX_KEPT);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_routine_keeps_its_newest_runs_and_a_refusal_replaces_only_the_last() {
        let dir = std::env::temp_dir().join(format!("appd-store-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open(&dir.join("app.db")).unwrap();
        store.create_bot("b1", "Ada", 1).unwrap();
        let run = |at_ms, outcome| RoutineRun {
            at_ms,
            outcome,
            run_id: None,
            ended_at_ms: None,
            error: None,
            reason: None,
            detail: None,
            by: None,
            tokens: None,
            cost_micros: None,
            unpriced: false,
            structured_output: None,
            missed_count: None,
            first_missed_at_ms: None,
            diff: None,
            due_at_ms: None,
        };
        for at in 1..=MAX_RUNS as u64 + 5 {
            store
                .add_run("b1", "r1", &run(at, RunOutcome::Sent))
                .unwrap();
        }
        store
            .add_run("b1", "other", &run(1, RunOutcome::Sent))
            .unwrap();
        // A skip takes no place but an earlier skip's of the same reason.
        let skip = |at_ms, reason: &str| RoutineRun {
            reason: Some(reason.to_owned()),
            ..run(at_ms, RunOutcome::Skipped)
        };
        assert!(!store.replace_skip("b1", "r1", &skip(999, "busy")).unwrap());
        store.add_run("b1", "r1", &skip(999, "busy")).unwrap();
        assert!(
            !store
                .replace_skip("b1", "r1", &skip(1000, "paused"))
                .unwrap()
        );
        assert!(store.replace_skip("b1", "r1", &skip(1001, "busy")).unwrap());

        let runs = store.runs("b1", "r1").unwrap();
        assert_eq!(runs.len(), MAX_RUNS as usize);
        assert_eq!(runs[0], skip(1001, "busy"));
        assert_eq!(runs[1], run(MAX_RUNS as u64 + 5, RunOutcome::Sent));
        assert_eq!(runs.last().unwrap().at_ms, 7);
        assert_eq!(
            store.runs("b1", "other").unwrap(),
            [run(1, RunOutcome::Sent)]
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn project(id: &str, bots: &[&str], lead: Option<&str>) -> Project {
        serde_json::from_value(serde_json::json!({
            "id": id, "name": id, "bots": bots, "lead": lead,
        }))
        .unwrap()
    }

    fn count(store: &Store, table: &str, column: &str, id: &str) -> i64 {
        let sql = format!("SELECT count(*) FROM {table} WHERE {column} = ?1");
        store.0.query_row(&sql, [id], |r| r.get(0)).unwrap()
    }

    #[test]
    fn the_database_refuses_a_bot_in_two_projects_and_a_bot_or_lead_that_is_not_a_bot() {
        let dir = std::env::temp_dir().join(format!("appd-store-refuse-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open(&dir.join("app.db")).unwrap();
        for id in ["a", "b"] {
            store.create_bot(id, id, 1).unwrap();
        }
        store
            .put_project(&project("p1", &["a", "b"], Some("a")))
            .unwrap();
        let kept = store.projects().unwrap();
        assert_eq!(
            (&kept[0].bots, &kept[0].lead),
            (&vec!["a".into(), "b".into()], &Some("a".into()))
        );
        assert_eq!(
            store.project_of("b").unwrap().unwrap().id.as_deref(),
            Some("p1")
        );

        // A bot of another project, one that is not a bot, a lead that is not one of the bots.
        assert!(store.put_project(&project("p2", &["b"], None)).is_err());
        assert!(store.put_project(&project("p2", &["ghost"], None)).is_err());
        assert!(
            store
                .put_project(&project("p2", &["a"], Some("ghost")))
                .is_err()
        );
        assert!(
            store
                .put_project(&project("p1", &["a"], Some("b")))
                .is_err()
        );
        assert_eq!(
            store.projects().unwrap(),
            kept,
            "a refused change leaves nothing behind"
        );

        // The tables themselves refuse too, whatever the code does.
        let db = &store.0;
        assert!(
            db.execute("UPDATE bots SET project = 'none' WHERE id = 'a'", [])
                .is_err()
        );
        assert!(
            db.execute("UPDATE projects SET lead = 'ghost'", [])
                .is_err()
        );
        assert!(
            db.execute(
                "INSERT INTO ledger(bot, nonce, state, at) VALUES ('ghost', 'n', 'sent', 1)",
                []
            )
            .is_err()
        );
        assert!(db.execute("INSERT INTO mail(from_bot, to_bot, text, state, at) VALUES ('a', 'ghost', '', 'waiting', 1)", []).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_database_from_before_routine_limits_opens_and_counts() {
        let dir = std::env::temp_dir().join(format!("appd-store-limits-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("app.db");
        let store = Store::open(&path).unwrap();
        store.create_bot("a", "a", 1).unwrap();
        store
            .0
            .execute_batch("ALTER TABLE mail DROP COLUMN for_run; DROP TABLE routine_usage;")
            .unwrap();
        drop(store);
        let store = Store::open(&path).unwrap();
        assert!(has_column(&store.0, "mail", "for_run").unwrap());
        store.add_routine_usage("a", "r1", "2026-01-01", 5).unwrap();
        store.add_routine_usage("a", "r1", "2026-01-02", 7).unwrap();
        // An earlier day stays readable for a while.
        assert_eq!(store.routine_used("a", "r1", "2026-01-01").unwrap(), 5);
        store.add_routine_usage("a", "r1", "2026-03-01", 1).unwrap();
        assert_eq!(store.routine_used("a", "r1", "2026-01-01").unwrap(), 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_newest_finished_runs_stay_however_many_skips_follow() {
        let dir = std::env::temp_dir().join(format!("appd-store-kept-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open(&dir.join("app.db")).unwrap();
        store.create_bot("a", "a", 1).unwrap();
        let add = |at: u64, outcome: &str, tokens: bool| {
            let mut run = json!({"atMs": at, "outcome": outcome});
            if tokens {
                run["tokens"] = json!({"input": 10, "cached": 0, "output": 1});
            }
            let run: RoutineRun = serde_json::from_value(run).unwrap();
            store.add_run("a", "r1", &run).unwrap();
        };
        for at in 1..=12 {
            add(at, "done", true);
        }
        add(13, "done", false);
        for at in 14..14 + u64::from(MAX_RUNS) + 5 {
            add(at, "skipped", false);
        }
        let runs = store.runs("a", "r1").unwrap();
        assert_eq!(runs.len(), (MAX_RUNS + KEPT_FINISHED) as usize);
        let kept: Vec<u64> = (runs[MAX_RUNS as usize..].iter())
            .map(|r| r.at_ms)
            .collect();
        assert_eq!(kept, [12, 11, 10, 9, 8, 7, 6, 5, 4, 3]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_later_turn_of_an_older_database_is_kept_as_one_the_bot_set() {
        let dir = std::env::temp_dir().join(format!("appd-store-resume-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("app.db");
        let store = Store::open(&path).unwrap();
        store.create_bot("a", "a", 1).unwrap();
        let c = store.current_conversation("a").unwrap();
        store.add_later("a", &c, 5, "note", 1, None).unwrap();
        for (table, column) in [
            ("later", "resume"),
            ("later", "chat_kind"),
            ("later", "chat"),
            ("later", "reply_to"),
            ("delivery_outbox", "reply_to"),
            ("delivery_outbox", "file"),
            ("delivery_outbox", "conversation"),
            ("delivery_outbox", "pieces_sent"),
            ("delivery_outbox", "note_of"),
            ("delivery_outbox", "unsure"),
        ] {
            store
                .0
                .execute(&format!("ALTER TABLE {table} DROP COLUMN {column}"), [])
                .unwrap();
        }
        drop(store);
        let store = Store::open(&path).unwrap();
        // One that goes on after a limit is one for a conversation, beside the bot's own.
        store.set_resume("a", &c, 7, "on", 1, "plan").unwrap();
        store.set_resume("a", &c, 6, "on", 2, "act").unwrap();
        let rows = store.later("a", None).unwrap();
        let rows: Vec<_> = (rows.iter())
            .map(|l| (l.due_ms, l.chain, l.resume.as_deref()))
            .collect();
        assert_eq!(rows, [(5, 1, None), (6, 2, Some("act"))]);
        assert!(store.later("a", None).unwrap()[0].chat.is_none());
        assert!(store.drop_resume(&c).unwrap());
        assert!(!store.drop_resume(&c).unwrap());
        assert_eq!(store.later("a", None).unwrap().len(), 1);
    }

    #[test]
    fn deleting_a_bot_or_a_project_leaves_no_row_that_points_at_it() {
        let dir = std::env::temp_dir().join(format!("appd-store-delete-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open(&dir.join("app.db")).unwrap();
        store
            .set_provider_profile("p1", "Primary", "https://api.example.com/v1", None, None, 1)
            .unwrap();
        let mut conversation = std::collections::HashMap::new();
        for id in ["a", "b"] {
            store.create_bot(id, id, 1).unwrap();
            store.set_bot_provider(id, "p1").unwrap();
            let c = store.current_conversation(id).unwrap();
            store
                .append(&c, 1, &serde_json::json!({"type": "prompt"}))
                .unwrap();
            store.put_question(&c, "q", &serde_json::json!({})).unwrap();
            store
                .enqueue(&c, "n", "text", proto::TurnMode::Act, false, true)
                .unwrap();
            store.set_draft(id, &c, "draft", 1).unwrap();
            store.add_later(id, &c, 5, "note", 1, None).unwrap();
            conversation.insert(id, c);
            store
                .set_ledger(id, "n", Ledger::Sent, Some(&prompt_text_hash("text")), 1)
                .unwrap();
            store.set_model(id, "m", None).unwrap();
            store.set_fallback_model(id, "fallback-m").unwrap();
            store.set_fast_model(id, "fast-m").unwrap();
            store
                .put_brief(&BriefCard {
                    id: format!("brief-{id}"),
                    bot: id.into(),
                    conversation: conversation[id].clone(),
                    title: "T".into(),
                    summary: "S".into(),
                    actions: vec![],
                    at_ms: 1,
                    askers: Vec::new(),
                    mail: None,
                    in_room: false,
                    request: None,
                })
                .unwrap();
            store.set_blocked(id, "web__x", true).unwrap();
            let used = proto::Tokens {
                input: 1,
                cached: 0,
                cache_write: 0,
                output: 1,
            };
            store
                .add_usage(id, "2026-01-01", &conversation[id], true, used)
                .unwrap();
            store
                .add_token_event(id, "chat", "m", used, Some(1), 1)
                .unwrap();
            let limit = TokenLimit {
                day: Some(1),
                ..TokenLimit::default()
            };
            store.set_token_limit(id, &limit).unwrap();
            store
                .put_conversation_grant(
                    &conversation[id],
                    &Grant {
                        kind: Kind::Run,
                        target: "ls".into(),
                        scope: GrantScope::Exact,
                        at_ms: 1,
                    },
                )
                .unwrap();
            store
                .put_grant(
                    id,
                    &Grant {
                        kind: Kind::Connector,
                        target: "t".into(),
                        scope: GrantScope::Exact,
                        at_ms: 1,
                    },
                )
                .unwrap();
            store
                .insert_step_frame(
                    id,
                    &StepFrame {
                        id: format!("sf_{id}"),
                        conversation: Some(conversation[id].clone()),
                        routine_id: None,
                        step_index: 0,
                        label: "Step 0".into(),
                        mime: "image/png".into(),
                        bytes: 16,
                        sha256: "0".repeat(64),
                        at_ms: 1,
                    },
                    &format!("sf_{id}.png"),
                )
                .unwrap();
            store
                .put_routine(
                    id,
                    &Routine {
                        id: Some("r1".into()),
                        name: "Routine".into(),
                        prompt: "hi".into(),
                        ..Routine::default()
                    },
                )
                .unwrap();
            store
                .record_webhook_delivery(id, "r1", &format!("d_{id}"), 1_000)
                .unwrap();
            store
                .set_routine_notepad(id, "r1", "cursor", Some("42"), 1)
                .unwrap();
            store
                .enqueue_outbox(id, "r1", "telegram", "7", "digest", 1)
                .unwrap();
            store
                .upsert_memory_provenance(id, "notes.md", &"a".repeat(64), "user", 1)
                .unwrap();
            store
                .set_extra_folders(
                    id,
                    &[crate::limit::ExtraFolder::read_only(format!(
                        "/Users/alice/shared-{id}"
                    ))],
                )
                .unwrap();
        }
        store
            .put_mail(NewMail {
                from: "a",
                to: "b",
                text: "hi",
                state: "waiting",
                at: 1,
                ..Default::default()
            })
            .unwrap();
        store
            .put_mail(NewMail {
                from: "b",
                to: "a",
                text: "re",
                state: "waiting",
                at: 1,
                ..Default::default()
            })
            .unwrap();
        store
            .put_project(&project("p1", &["a", "b"], Some("a")))
            .unwrap();
        store.put_room("p1", "a", "", "hello", 1).unwrap();
        store
            .upsert_memory(Owner::Bot("a"), "notes.md", "bot a memory", 1)
            .unwrap();
        store
            .upsert_memory(Owner::Bot("b"), "notes.md", "bot b memory", 1)
            .unwrap();
        store
            .upsert_memory(Owner::Project("p1"), "shared.md", "project memory", 1)
            .unwrap();

        store.delete_bot("a").unwrap();
        for &table in BOT_TABLES {
            assert_eq!(count(&store, table, "bot", "a"), 0, "{table}");
        }
        assert_eq!(count(&store, "conversations", "bot", "a"), 0);
        assert_eq!(count(&store, "webhook_deliveries", "bot", "b"), 1);
        assert_eq!(count(&store, "token_events", "bot", "b"), 1);
        assert_eq!(count(&store, "step_frames", "bot", "b"), 1);
        assert_eq!(count(&store, "routine_notepad", "bot", "b"), 1);
        assert_eq!(count(&store, "delivery_outbox", "bot", "b"), 1);
        assert_eq!(count(&store, "memory_provenance", "bot", "b"), 1);
        assert_eq!(count(&store, "memory_vectors", "bot", "a"), 0);
        assert_eq!(count(&store, "memory_vectors", "bot", "b"), 1);
        assert_eq!(count(&store, "bot_extra_folders", "bot", "b"), 1);
        assert_eq!(count(&store, "conversation_drafts", "bot", "b"), 1);
        assert_eq!(count(&store, "memory_index", "bot", "a"), 0);
        assert_eq!(count(&store, "memory_index", "bot", "b"), 1);
        // Made after version 1, so not among the tables a version 1 database moves.
        for table in CONVERSATION_TABLES
            .into_iter()
            .chain(["conversation_grants", "search_items"])
        {
            assert_eq!(
                count(&store, table, "conversation", &conversation["a"]),
                0,
                "{table}"
            );
            assert_eq!(
                count(&store, table, "conversation", &conversation["b"]),
                1,
                "b keeps its own {table}"
            );
        }
        assert_eq!(count(&store, "bots", "id", "a"), 0);
        for column in ["from_bot", "to_bot"] {
            assert_eq!(count(&store, "mail", column, "a"), 0);
            assert_eq!(
                count(&store, "mail", column, "b"),
                0,
                "a message of a is gone for b too"
            );
        }
        let kept = store.projects().unwrap();
        assert_eq!((&kept[0].bots, &kept[0].lead), (&vec!["b".into()], &None));

        store.delete_project("p1").unwrap();
        assert_eq!(count(&store, "projects", "id", "p1"), 0);
        assert_eq!(count(&store, "room", "project", "p1"), 0);
        assert_eq!(count(&store, "memory_index", "project", "p1"), 0);
        assert_eq!(count(&store, "memory_vectors", "project", "p1"), 0);
        assert_eq!(count(&store, "bots", "project", "p1"), 0);
        // FTS5 shadow indexes stay consistent across CASCADE deletes.
        store
            .0
            .execute(
                "INSERT INTO search_fts(search_fts) VALUES('integrity-check')",
                [],
            )
            .unwrap();
        store
            .0
            .execute(
                "INSERT INTO memory_fts(memory_fts) VALUES('integrity-check')",
                [],
            )
            .unwrap();
        assert_eq!(store.bot("b").unwrap().unwrap().id, "b");
        assert_eq!(store.project_of("b").unwrap(), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_old_database_is_not_moved_when_its_copy_cannot_be_written() {
        let dir = std::env::temp_dir().join(format!("appd-store-copy-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("app.db.before-1.part")).unwrap();
        let db = Connection::open(dir.join("app.db")).unwrap();
        db.execute_batch("CREATE TABLE bots(id TEXT PRIMARY KEY, name TEXT NOT NULL, created_at INTEGER NOT NULL, session TEXT);")
            .unwrap();
        drop(db);
        assert!(Store::open(&dir.join("app.db")).is_err());
        assert!(!dir.join("app.db.before-1").exists());
        let db = Connection::open(dir.join("app.db")).unwrap();
        let version: i64 = db
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, 0);
        assert!(!has_table(&db, "bots_old").unwrap() && !has_table(&db, "projects").unwrap());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_fork_copies_the_conversation_up_to_the_prompt_and_the_last_used_one_is_current() {
        let dir = std::env::temp_dir().join(format!("appd-store-fork-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open(&dir.join("app.db")).unwrap();
        store.create_bot("a", "a", 1).unwrap();
        let old = store.current_conversation("a").unwrap();
        for (nonce, text) in [("n1", "first"), ("n2", "second")] {
            let entry = serde_json::json!({"type": "prompt", "nonce": nonce, "text": text});
            store.append(&old, 2, &entry).unwrap();
            let end = serde_json::json!({"type": "turn_end", "reason": "done"});
            store.append(&old, 3, &end).unwrap();
        }
        let forked = store.fork_conversation(&old, "n2", 10).unwrap();
        assert_eq!((forked.bot.as_str(), forked.title.as_str()), ("a", "first"));
        let (copy, more) = store.history(&forked.id, i64::MAX, i64::MAX).unwrap();
        assert_eq!((copy.len(), more), (2, false));
        assert_eq!(store.history(&old, i64::MAX, i64::MAX).unwrap().0.len(), 4);
        assert_eq!(store.current_conversation("a").unwrap(), forked.id);
        // What was copied is found in the fork, and still is when the first one is gone.
        let found = |store: &Store| -> Vec<String> {
            (store
                .search(Some("a"), None, "first", 9)
                .unwrap()
                .into_iter())
            .map(|hit| hit.conversation)
            .collect()
        };
        assert_eq!(found(&store).len(), 2);
        assert!(found(&store).contains(&forked.id));

        // An archived conversation is not current while another is not; a prompt brings it back.
        store
            .set_conversation(&forked.id, None, None, Some(true))
            .unwrap();
        assert_eq!(store.current_conversation("a").unwrap(), old);
        store.touch_conversation(&forked.id, 20).unwrap();
        assert_eq!(store.current_conversation("a").unwrap(), forked.id);
        assert!(!store.conversation(&forked.id).unwrap().unwrap().archived);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_database_of_version_1_keeps_its_queue_questions_and_session_as_the_first_conversation() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE projects(id TEXT PRIMARY KEY, project TEXT NOT NULL, lead TEXT);
             CREATE TABLE bots(id TEXT PRIMARY KEY, name TEXT NOT NULL, created_at INTEGER NOT NULL, session TEXT, project TEXT);
             CREATE TABLE transcript(seq INTEGER PRIMARY KEY AUTOINCREMENT, bot TEXT NOT NULL, at INTEGER NOT NULL, entry TEXT NOT NULL);
             CREATE TABLE queue(seq INTEGER PRIMARY KEY, bot TEXT NOT NULL, nonce TEXT NOT NULL, text TEXT NOT NULL, UNIQUE(bot, nonce));
             CREATE TABLE questions(bot TEXT NOT NULL, question TEXT NOT NULL, entry TEXT NOT NULL, PRIMARY KEY(bot, question));
             INSERT INTO bots(id, name, created_at, session) VALUES ('a', 'a', 1, 'sess');
             INSERT INTO transcript(bot, at, entry) VALUES ('a', 5, '{\"type\":\"prompt\",\"nonce\":\"n\",\"text\":\"hi\"}');
             INSERT INTO queue VALUES (3, 'a', 'n2', 'later');
             INSERT INTO questions VALUES ('a', 'q', '{}');
             PRAGMA user_version = 1;",
        )
        .unwrap();
        migrate(&db).unwrap();
        let n = |sql: &str| -> i64 { db.query_row(sql, [], |r| r.get(0)).unwrap() };
        assert_eq!(n("SELECT count(*) FROM conversations"), 1);
        for table in CONVERSATION_TABLES {
            let sql = format!("SELECT count(*) FROM {table} WHERE conversation = 'a'");
            assert_eq!(n(&sql), 1, "{table}");
        }
        assert_eq!(
            n(
                "SELECT count(*) FROM conversations WHERE session = 'sess' AND touched_at = 5 AND title = 'hi'"
            ),
            1
        );
        assert_eq!(n("PRAGMA user_version"), SCHEMA_VERSION);
    }

    #[test]
    fn a_database_of_version_1_is_not_moved_when_its_copy_cannot_be_written() {
        let dir = std::env::temp_dir().join(format!("appd-store-copy2-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("app.db.before-2.part")).unwrap();
        let db = Connection::open(dir.join("app.db")).unwrap();
        db.execute_batch(
            "CREATE TABLE bots(id TEXT PRIMARY KEY, name TEXT NOT NULL, created_at INTEGER NOT NULL, session TEXT); PRAGMA user_version = 1;",
        )
        .unwrap();
        drop(db);
        assert!(Store::open(&dir.join("app.db")).is_err());
        assert!(!dir.join("app.db.before-2").exists());
        let db = Connection::open(dir.join("app.db")).unwrap();
        let version: i64 = db
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, 1);
        assert!(!has_table(&db, "conversations").unwrap());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_askers_of_a_message_follow_what_each_sender_was_working_on_and_an_old_mail_table_gets_the_link()
     {
        let dir = std::env::temp_dir().join(format!("appd-store-askers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open(&dir.join("app.db")).unwrap();
        for id in ["a", "b", "c"] {
            store.create_bot(id, id, 1).unwrap();
        }
        let first = store
            .put_mail(NewMail {
                from: "a",
                to: "b",
                text: "x",
                state: "answered",
                at: 1,
                ..Default::default()
            })
            .unwrap();
        let second = store
            .put_mail(NewMail {
                from: "b",
                to: "c",
                text: "x",
                state: "waiting",
                at: 1,
                parent: Some(first),
                ..Default::default()
            })
            .unwrap();
        let apart = store
            .put_mail(NewMail {
                from: "c",
                to: "a",
                text: "x",
                state: "waiting",
                at: 1,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(store.mail_askers(second).unwrap(), ["b", "a"]);
        assert_eq!(store.mail_askers(first).unwrap(), ["a"]);
        assert_eq!(store.mail_askers(apart).unwrap(), ["c"]);
        // A database of version 2 whose mail table has no `parent` yet gets it, and keeps its rows.
        store
            .0
            // (Such a table has no index over it either.)
            .execute_batch(
                "DROP INDEX mail_parent; ALTER TABLE mail DROP COLUMN parent; \
                 ALTER TABLE mail DROP COLUMN why",
            )
            .unwrap();
        drop(store);
        let store = Store::open(&dir.join("app.db")).unwrap();
        assert_eq!(store.mail(first).unwrap().unwrap().from, "a");
        store.set_mail_cancelled(first, false, "gone").unwrap();
        let why = store.mail(first).unwrap().unwrap().why;
        assert_eq!(why.as_deref(), Some("gone"));
        let third = store
            .put_mail(NewMail {
                from: "b",
                to: "c",
                text: "x",
                state: "waiting",
                at: 1,
                parent: Some(first),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(store.mail_askers(third).unwrap(), ["b", "a"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn every_table_with_a_bot_column_is_deleted_with_its_bot() {
        let dir = std::env::temp_dir().join(format!("appd-store-schema-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open(&dir.join("app.db")).unwrap();
        let mut with_bot: Vec<String> = store
            .0
            .prepare(
                "SELECT m.name FROM sqlite_master m JOIN pragma_table_info(m.name) c \
                 WHERE m.type = 'table' AND c.name = 'bot' ORDER BY m.name",
            )
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_>>()
            .unwrap();
        // Three are handled by name where a bot is deleted; `file_copies` and `memory_index` hold
        // a project's rows too (their `bot` may be NULL) and came after the last rebuild of the tables.
        let apart = [
            "bots",
            "mail",
            "conversations",
            "file_copies",
            "memory_index",
        ];
        with_bot.retain(|t| !apart.contains(&t.as_str()));
        let mut listed: Vec<String> = BOT_TABLES.iter().map(|t| (*t).to_owned()).collect();
        listed.sort();
        assert_eq!(with_bot, listed);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_approval_log_keeps_the_newest_rows_and_the_rest_still_chains() {
        let dir = std::env::temp_dir().join(format!("appd-store-approvals-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open(&dir.join("app.db")).unwrap();
        store.create_bot("a", "Ada", 1).unwrap();
        store.create_bot("b", "Bo", 1).unwrap();
        assert!(BOT_TABLES.contains(&"approval_log"));
        for n in 0..APPROVAL_LOG_KEEP + 3 {
            store
                .log_approval(
                    "a",
                    None,
                    n as u64 + 1,
                    Kind::Run,
                    &format!("cmd {n}"),
                    Decision::Allowed,
                    ApprovalScope::Once,
                    AnsweredBy::Window,
                )
                .unwrap();
        }
        store
            .log_approval(
                "b",
                None,
                1,
                Kind::Run,
                "other",
                Decision::Denied,
                ApprovalScope::Once,
                AnsweredBy::Channel,
            )
            .unwrap();
        let (all, ok) = store.approvals("a", usize::MAX, None).unwrap();
        assert_eq!(all.len(), APPROVAL_LOG_KEEP);
        assert_eq!(all[0].target, format!("cmd {}", APPROVAL_LOG_KEEP + 2));
        assert_eq!(all.last().unwrap().target, "cmd 3");
        assert!(ok, "pruning the oldest rows does not break the chain");
        let (b, ok) = store.approvals("b", 10, None).unwrap();
        assert_eq!((b.len(), ok), (1, true), "each bot has its own chain");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn prompt_ledger_hashes_text_detects_conflicts_and_allows_reuse_after_forget() {
        let hash = prompt_text_hash("hello");
        assert_eq!(
            hash,
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
        assert_eq!(hash.len(), 64);
        assert!(hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
        assert_ne!(hash, prompt_text_hash("hello!"));

        let dir =
            std::env::temp_dir().join(format!("appd-store-ledger-hash-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open(&dir.join("app.db")).unwrap();
        let version: i64 = store
            .0
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        store.create_bot("a", "Ada", 1).unwrap();

        // Recording `Sending` stores the SHA-256 hash and detects different-text conflicts.
        store
            .set_ledger("a", "n1", Ledger::Sending, Some(&hash), 10)
            .unwrap();
        let entry = store.ledger("a", "n1").unwrap().unwrap();
        assert_eq!(entry.state, Ledger::Sending);
        assert_eq!(entry.text_hash.as_deref(), Some(hash.as_str()));
        assert!(!entry.conflicts_with("hello"));
        assert!(entry.conflicts_with("different"));

        // Transitioning `Sending -> Sent` with `None` preserves the recorded `text_hash`.
        store.set_ledger("a", "n1", Ledger::Sent, None, 20).unwrap();
        let entry = store.ledger("a", "n1").unwrap().unwrap();
        assert_eq!(entry.state, Ledger::Sent);
        assert_eq!(entry.text_hash.as_deref(), Some(hash.as_str()));
        assert!(!entry.conflicts_with("hello"));
        assert!(entry.conflicts_with("different"));

        // Legacy rows with `text_hash = NULL` never conflict (backward-compatible).
        store
            .set_ledger("a", "legacy", Ledger::Sent, None, 30)
            .unwrap();
        let legacy = store.ledger("a", "legacy").unwrap().unwrap();
        assert_eq!(legacy.state, Ledger::Sent);
        assert_eq!(legacy.text_hash, None);
        assert!(!legacy.conflicts_with("anything"));
        assert!(!legacy.conflicts_with("something else"));

        // Forgetting a ledger entry removes it so the nonce can be reused with new text.
        store.forget_ledger("a", "n1").unwrap();
        assert_eq!(store.ledger("a", "n1").unwrap(), None);
        let new_hash = prompt_text_hash("different");
        store
            .set_ledger("a", "n1", Ledger::Sending, Some(&new_hash), 40)
            .unwrap();
        let reused = store.ledger("a", "n1").unwrap().unwrap();
        assert!(!reused.conflicts_with("different"));
        assert!(reused.conflicts_with("hello"));

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_database_of_version_2_migrates_ledger_with_text_hash_and_keeps_existing_rows() {
        let dir =
            std::env::temp_dir().join(format!("appd-store-v2-migrate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("app.db");

        // Build a version-2 database whose `ledger` table predates `text_hash`.
        let db = Connection::open(&db_path).unwrap();
        db.execute_batch(
            "CREATE TABLE projects(id TEXT PRIMARY KEY, project TEXT NOT NULL, lead TEXT);
             CREATE TABLE bots(id TEXT PRIMARY KEY, name TEXT NOT NULL, created_at INTEGER NOT NULL, project TEXT REFERENCES projects(id) ON DELETE SET NULL);
             CREATE TABLE conversations(id TEXT PRIMARY KEY, bot TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE, created_at INTEGER NOT NULL, touched_at INTEGER NOT NULL, session TEXT, title TEXT NOT NULL DEFAULT '', name TEXT NOT NULL DEFAULT '', pinned INTEGER NOT NULL DEFAULT 0, archived INTEGER NOT NULL DEFAULT 0);
             CREATE TABLE transcript(seq INTEGER PRIMARY KEY AUTOINCREMENT, conversation TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE, at INTEGER NOT NULL, entry TEXT NOT NULL);
             CREATE TABLE ledger(bot TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE, nonce TEXT NOT NULL, state TEXT NOT NULL, at INTEGER NOT NULL, PRIMARY KEY(bot, nonce));
             INSERT INTO bots(id, name, created_at) VALUES ('a', 'Ada', 1);
             INSERT INTO conversations(id, bot, created_at, touched_at, title) VALUES ('c1', 'a', 1, 10, 'Hello');
             INSERT INTO transcript(conversation, at, entry) VALUES ('c1', 10, '{\"type\":\"prompt\",\"nonce\":\"n1\",\"text\":\"hi\"}');
             INSERT INTO ledger(bot, nonce, state, at) VALUES ('a', 'n1', 'sent', 10), ('a', 'n2', 'sending', 11);
             PRAGMA user_version = 2;",
        )
        .unwrap();
        drop(db);

        let store = Store::open(&db_path).unwrap();
        let version: i64 = store
            .0
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        assert!(has_column(&store.0, "ledger", "text_hash").unwrap());
        // Pre-migration backup is preserved at `app.db.before-3`.
        let backup = Connection::open(dir.join("app.db.before-3")).unwrap();
        let backup_ver: i64 = backup
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(backup_ver, 2);
        assert!(!has_column(&backup, "ledger", "text_hash").unwrap());
        drop(backup);

        // Existing conversations, transcript, and ledger rows survive with `text_hash = None`.
        assert_eq!(store.conversations("a").unwrap().len(), 1);
        let kept = store.history("c1", i64::MAX, i64::MAX).unwrap().0;
        // The prompt as it was, and the end of its turn, which had none.
        assert_eq!(kept.len(), 2, "{kept:?}");
        assert_eq!(kept[0]["at"], 10);
        assert_eq!(
            kept[0]["entry"],
            serde_json::json!({"type": "prompt", "nonce": "n1", "text": "hi"})
        );
        assert_eq!(kept[1]["entry"]["type"], "turn_end");
        assert_eq!(
            kept[1]["entry"]["interrupted"],
            serde_json::json!({"mode": "act"})
        );
        let n1 = store.ledger("a", "n1").unwrap().unwrap();
        assert_eq!(n1.state, Ledger::Sent);
        assert_eq!(n1.text_hash, None);
        assert!(!n1.conflicts_with("any text"));
        let n2 = store.ledger("a", "n2").unwrap().unwrap();
        assert_eq!(n2.state, Ledger::Uncertain);
        assert_eq!(n2.text_hash, None);
        assert!(!n2.conflicts_with("any text"));

        // New ledger entries record SHA-256 `text_hash` and detect conflicts.
        let h = prompt_text_hash("fresh prompt");
        store
            .set_ledger("a", "n3", Ledger::Sent, Some(&h), 20)
            .unwrap();
        let n3 = store.ledger("a", "n3").unwrap().unwrap();
        assert_eq!(n3.text_hash.as_deref(), Some(h.as_str()));
        assert!(!n3.conflicts_with("fresh prompt"));
        assert!(n3.conflicts_with("other prompt"));

        // Reopening an already-migrated v3 database is idempotent.
        drop(store);
        let reopened = Store::open(&db_path).unwrap();
        assert_eq!(reopened.ledger("a", "n3").unwrap(), Some(n3));
        assert_eq!(reopened.history("c1", i64::MAX, i64::MAX).unwrap().0, kept);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_continue_that_did_not_arrive_or_was_taken_back_can_be_pressed_again() {
        let dir = std::env::temp_dir().join(format!("appd-store-go-on-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open(&dir.join("app.db")).unwrap();
        store.create_bot("a", "Ada", 1).unwrap();
        let c = store.current_conversation("a").unwrap();
        let state = |store: &Store, nonce: &str| {
            (store.ledger("a", nonce).unwrap()).map(|entry| entry.state)
        };
        let set = |store: &Store, nonce: &str, state| {
            store.set_ledger("a", nonce, state, None, 1).unwrap();
        };
        for nonce in ["continue-c-1", "n1"] {
            set(&store, nonce, Ledger::Sending);
        }
        store.ledger_engine_stopped("a").unwrap();
        assert_eq!(state(&store, "continue-c-1"), None);
        assert_eq!(state(&store, "n1"), Some(Ledger::Uncertain));

        set(&store, "continue-c-1", Ledger::Sending);
        drop(store);
        let store = Store::open(&dir.join("app.db")).unwrap();
        assert_eq!(state(&store, "continue-c-1"), None);

        // One that waits in the queue is not sent again by itself, and goes with its place there.
        store
            .enqueue(&c, "continue-c-1", "t", proto::TurnMode::Act, false, true)
            .unwrap();
        set(&store, "continue-c-1", Ledger::Sending);
        store.ledger_engine_stopped("a").unwrap();
        assert_eq!(state(&store, "continue-c-1"), Some(Ledger::Uncertain));
        set(&store, "continue-c-1", Ledger::Sending);
        drop(store);
        let store = Store::open(&dir.join("app.db")).unwrap();
        assert_eq!(state(&store, "continue-c-1"), Some(Ledger::Uncertain));
        store.dequeue("a", "continue-c-1").unwrap();
        assert_eq!(state(&store, "continue-c-1"), None);

        for nonce in ["continue-c-1", "n2", "continue-c-2"] {
            set(&store, nonce, Ledger::Sent);
            let prompt = serde_json::json!({"type": "prompt", "nonce": nonce, "text": "t"});
            store.append(&c, 1, &prompt).unwrap();
        }
        store.rewind_transcript(&c, "n2").unwrap();
        // One that arrived stays known when it leaves the queue.
        store.dequeue("a", "continue-c-1").unwrap();
        assert_eq!(state(&store, "continue-c-1"), Some(Ledger::Sent));
        assert_eq!(state(&store, "n2"), Some(Ledger::Sent));
        assert_eq!(state(&store, "continue-c-2"), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn scoped_grants_upgrade_persist_match_and_delete() {
        let dir =
            std::env::temp_dir().join(format!("appd-store-scoped-grants-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("app.db");

        // Build a v2 DB whose `grants` and `conversation_grants` tables predate `scope`.
        let store = Store::open(&db_path).unwrap();
        store.create_bot("a", "Ada", 1).unwrap();
        let conv = store.current_conversation("a").unwrap();
        drop(store);

        let raw = Connection::open(&db_path).unwrap();
        raw.execute_batch(
            "DROP TABLE grants;
             DROP TABLE conversation_grants;
             CREATE TABLE grants(bot TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE, kind TEXT NOT NULL, target TEXT NOT NULL, at INTEGER NOT NULL, PRIMARY KEY(bot, kind, target));
             CREATE TABLE conversation_grants(conversation TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE, kind TEXT NOT NULL, target TEXT NOT NULL, at INTEGER NOT NULL, PRIMARY KEY(conversation, kind, target));",
        )
        .unwrap();
        raw.execute(
            "INSERT INTO grants(bot, kind, target, at) VALUES ('a', '\"run\"', 'ls', 10)",
            [],
        )
        .unwrap();
        raw.execute(
            "INSERT INTO conversation_grants(conversation, kind, target, at) VALUES (?1, '\"write\"', '/tmp/only.txt', 11)",
            [&conv],
        )
        .unwrap();
        drop(raw);

        // Reopening upgrades both tables with `scope = 'exact'` and zero data loss.
        let store = Store::open(&db_path).unwrap();
        let bot_grants = store.grants("a").unwrap();
        assert_eq!(
            bot_grants,
            vec![Grant {
                kind: Kind::Run,
                target: "ls".into(),
                scope: GrantScope::Exact,
                at_ms: 10,
            }]
        );
        let conv_grants = store.conversation_grants("a").unwrap();
        assert_eq!(conv_grants.len(), 1);
        assert_eq!(
            conv_grants[0].2,
            Grant {
                kind: Kind::Write,
                target: "/tmp/only.txt".into(),
                scope: GrantScope::Exact,
                at_ms: 11,
            }
        );
        assert!(store.has_grant("a", Kind::Run, "ls").unwrap());
        assert!(!store.has_grant("a", Kind::Run, "ls -la").unwrap());
        assert!(
            store
                .has_conversation_grant(&conv, Kind::Write, "/tmp/only.txt")
                .unwrap()
        );

        // Persist Folder and Prefix grants on the bot and on the conversation.
        let folder_grant = Grant {
            kind: Kind::Write,
            target: "/work/app".into(),
            scope: GrantScope::Folder,
            at_ms: 20,
        };
        let prefix_grant = Grant {
            kind: Kind::Run,
            target: "cargo test".into(),
            scope: GrantScope::Prefix,
            at_ms: 21,
        };
        store.put_grant("a", &folder_grant).unwrap();
        store.put_grant("a", &prefix_grant).unwrap();

        let conv_folder = Grant {
            kind: Kind::Read,
            target: "/work/docs".into(),
            scope: GrantScope::Folder,
            at_ms: 22,
        };
        let conv_prefix = Grant {
            kind: Kind::Run,
            target: "git status".into(),
            scope: GrantScope::Prefix,
            at_ms: 23,
        };
        store.put_conversation_grant(&conv, &conv_folder).unwrap();
        store.put_conversation_grant(&conv, &conv_prefix).unwrap();

        // Positive and negative matching for bot grants.
        assert!(store.has_grant("a", Kind::Write, "/work/app").unwrap());
        assert!(
            store
                .has_grant("a", Kind::Write, "/work/app/src/main.rs")
                .unwrap()
        );
        assert!(
            !store
                .has_grant("a", Kind::Write, "/work/app2/main.rs")
                .unwrap()
        );
        assert!(
            !store
                .has_grant("a", Kind::Write, "/work/app/../secret")
                .unwrap()
        );
        assert!(
            !store
                .has_grant("a", Kind::Read, "/work/app/src/main.rs")
                .unwrap()
        );

        assert!(store.has_grant("a", Kind::Run, "cargo test").unwrap());
        assert!(store.has_grant("a", Kind::Run, "cargo test --lib").unwrap());
        assert!(!store.has_grant("a", Kind::Run, "cargo testing").unwrap());
        assert!(
            !store
                .has_grant("a", Kind::Run, "cargo test; rm -rf /")
                .unwrap()
        );
        assert!(
            !store
                .has_grant("a", Kind::Run, "cargo test && whoami")
                .unwrap()
        );
        assert!(!store.has_grant("a", Kind::Run, "cargo test $(id)").unwrap());

        // Positive and negative matching for conversation grants.
        assert!(
            store
                .has_conversation_grant(&conv, Kind::Read, "/work/docs/guide.md")
                .unwrap()
        );
        assert!(
            !store
                .has_conversation_grant(&conv, Kind::Read, "/work/docs2/guide.md")
                .unwrap()
        );
        assert!(
            store
                .has_conversation_grant(&conv, Kind::Run, "git status -s")
                .unwrap()
        );
        assert!(
            !store
                .has_conversation_grant(&conv, Kind::Run, "git status | cat")
                .unwrap()
        );

        // Invalid scope/kind and AppleChange are refused on write, and AppleChange never matches
        // even if a raw SQL row exists in the database.
        assert!(
            store
                .put_grant(
                    "a",
                    &Grant {
                        kind: Kind::AppleChange,
                        target: "messages send".into(),
                        scope: GrantScope::Exact,
                        at_ms: 30,
                    },
                )
                .is_err()
        );
        assert!(
            store
                .put_grant(
                    "a",
                    &Grant {
                        kind: Kind::Run,
                        target: "/work/app".into(),
                        scope: GrantScope::Folder,
                        at_ms: 31,
                    },
                )
                .is_err()
        );
        assert!(
            store
                .put_conversation_grant(
                    &conv,
                    &Grant {
                        kind: Kind::Write,
                        target: "cargo test".into(),
                        scope: GrantScope::Prefix,
                        at_ms: 32,
                    },
                )
                .is_err()
        );
        store
            .0
            .execute(
                "INSERT INTO grants(bot, kind, target, at, scope) VALUES ('a', '\"apple_change\"', 'messages send', 33, 'exact')",
                [],
            )
            .unwrap();
        store
            .0
            .execute(
                "INSERT INTO conversation_grants(conversation, kind, target, at, scope) VALUES (?1, '\"apple_change\"', 'messages send', 34, 'exact')",
                [&conv],
            )
            .unwrap();
        assert!(
            !store
                .has_grant("a", Kind::AppleChange, "messages send")
                .unwrap()
        );
        assert!(
            !store
                .has_conversation_grant(&conv, Kind::AppleChange, "messages send")
                .unwrap()
        );

        // Deletion respects optional scope filter and works without it.
        assert!(
            !store
                .delete_grant("a", Kind::Write, "/work/app", Some(GrantScope::Exact))
                .unwrap()
        );
        assert!(
            store
                .delete_grant("a", Kind::Write, "/work/app", Some(GrantScope::Folder))
                .unwrap()
        );
        assert!(
            !store
                .has_grant("a", Kind::Write, "/work/app/src/main.rs")
                .unwrap()
        );
        assert!(
            store
                .delete_grant("a", Kind::Run, "cargo test", None)
                .unwrap()
        );
        assert!(!store.has_grant("a", Kind::Run, "cargo test --lib").unwrap());

        assert!(
            !store
                .delete_conversation_grant(
                    "a",
                    &conv,
                    Kind::Run,
                    "git status",
                    Some(GrantScope::Exact),
                )
                .unwrap()
        );
        assert!(
            store
                .delete_conversation_grant(
                    "a",
                    &conv,
                    Kind::Run,
                    "git status",
                    Some(GrantScope::Prefix),
                )
                .unwrap()
        );
        assert!(
            !store
                .has_conversation_grant(&conv, Kind::Run, "git status -s")
                .unwrap()
        );

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn provider_profiles_and_bot_providers_crud_and_cascade() {
        let dir = std::env::temp_dir().join(format!(
            "appd-store-provider-profiles-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open(&dir.join("app.db")).unwrap();
        store.create_bot("a", "Ada", 1).unwrap();
        store.create_bot("b", "Ben", 2).unwrap();

        assert!(store.provider_profiles().unwrap().is_empty());
        assert_eq!(store.provider_profile("local").unwrap(), None);
        assert_eq!(store.bot_provider("a").unwrap(), None);
        assert!(!store.delete_provider_profile("missing").unwrap());

        store
            .set_provider_profile(
                "local",
                "Local Server",
                "http://127.0.0.1:8080/v1",
                Some("local-m1"),
                None,
                10,
            )
            .unwrap();
        store
            .set_provider_profile(
                "cloud",
                "Cloud Gateway",
                "https://gateway.example.com/v1",
                None,
                None,
                20,
            )
            .unwrap();

        let listed = store.provider_profiles().unwrap();
        assert_eq!(
            listed,
            vec![
                ProviderProfile {
                    id: "local".into(),
                    name: "Local Server".into(),
                    url: "http://127.0.0.1:8080/v1".into(),
                    default_model: Some("local-m1".into()),
                    picture_model: None,
                    has_key: false,
                },
                ProviderProfile {
                    id: "cloud".into(),
                    name: "Cloud Gateway".into(),
                    url: "https://gateway.example.com/v1".into(),
                    default_model: None,
                    picture_model: None,
                    has_key: false,
                },
            ]
        );

        // Updating preserves created_at ordering and existing has_key when api_key is omitted.
        store
            .set_provider_profile(
                "local",
                "Local Updated",
                "http://127.0.0.1:9090/v1",
                Some("local-m2"),
                None,
                999,
            )
            .unwrap();
        let updated = store.provider_profile("local").unwrap().unwrap();
        assert_eq!(updated.name, "Local Updated");
        assert_eq!(updated.url, "http://127.0.0.1:9090/v1");
        assert_eq!(updated.default_model.as_deref(), Some("local-m2"));
        assert_eq!(store.provider_profiles().unwrap()[0].id, "local");

        // Foreign keys reject unknown bot or unknown provider profile.
        assert!(store.set_bot_provider("ghost", "local").is_err());
        assert!(store.set_bot_provider("a", "ghost").is_err());

        // Bindings work, overwrite cleanly, and clear cleanly.
        store.set_bot_provider("a", "local").unwrap();
        store.set_bot_provider("b", "local").unwrap();
        assert_eq!(store.bot_provider("a").unwrap().as_deref(), Some("local"));
        store.set_bot_provider("a", "cloud").unwrap();
        assert_eq!(store.bot_provider("a").unwrap().as_deref(), Some("cloud"));
        store.clear_bot_provider("a").unwrap();
        assert_eq!(store.bot_provider("a").unwrap(), None);

        // Deleting a bot cascades its bot_providers row without deleting the profile.
        store.set_bot_provider("a", "cloud").unwrap();
        store.delete_bot("a").unwrap();
        assert_eq!(count(&store, "bot_providers", "bot", "a"), 0);
        assert!(store.provider_profile("cloud").unwrap().is_some());

        // Deleting a provider profile cascades bot_providers rows referencing it.
        assert!(store.delete_provider_profile("local").unwrap());
        assert_eq!(store.provider_profile("local").unwrap(), None);
        assert_eq!(store.bot_provider("b").unwrap(), None);
        assert_eq!(count(&store, "bot_providers", "bot", "b"), 0);

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn step_frames_list_filter_and_prune_oldest_first_per_bot() {
        let dir =
            std::env::temp_dir().join(format!("appd-store-step-frames-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open(&dir.join("app.db")).unwrap();
        store.create_bot("a", "Ada", 1).unwrap();
        store.create_bot("b", "Bo", 1).unwrap();

        let make = |id: &str, conv: Option<&str>, routine: Option<&str>, bytes: u64, at_ms: u64| {
            StepFrame {
                id: id.into(),
                conversation: conv.map(str::to_owned),
                routine_id: routine.map(str::to_owned),
                step_index: 0,
                label: format!("Step {id}"),
                mime: "image/png".into(),
                bytes,
                sha256: "a".repeat(64),
                at_ms,
            }
        };
        store
            .insert_step_frame("a", &make("f1", Some("c1"), None, 40, 10), "f1.png")
            .unwrap();
        store
            .insert_step_frame("a", &make("f2", Some("c1"), Some("r1"), 40, 20), "f2.png")
            .unwrap();
        store
            .insert_step_frame("a", &make("f3", Some("c2"), Some("r1"), 40, 30), "f3.png")
            .unwrap();
        store
            .insert_step_frame("b", &make("fb", Some("cb"), None, 50, 5), "fb.png")
            .unwrap();

        let all = store.list_step_frames("a", None, None, 50).unwrap();
        assert_eq!(
            all.iter().map(|f| f.id.as_str()).collect::<Vec<_>>(),
            ["f3", "f2", "f1"]
        );
        let by_conv = store.list_step_frames("a", Some("c1"), None, 50).unwrap();
        assert_eq!(
            by_conv.iter().map(|f| f.id.as_str()).collect::<Vec<_>>(),
            ["f2", "f1"]
        );
        let by_routine = store.list_step_frames("a", None, Some("r1"), 1).unwrap();
        assert_eq!(
            by_routine.iter().map(|f| f.id.as_str()).collect::<Vec<_>>(),
            ["f3"]
        );

        let evicted = store.prune_step_frames("a", 80).unwrap();
        assert_eq!(evicted, ["f1.png"]);
        assert!(store.step_frame_file("a", "f1").unwrap().is_none());
        assert_eq!(
            store.step_frame_file("a", "f2").unwrap().unwrap().1,
            "f2.png"
        );
        assert_eq!(
            store.list_step_frames("b", None, None, 50).unwrap().len(),
            1
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_brief_card_settles_in_every_copy_and_goes_with_an_off_the_record_conversation() {
        let dir = std::env::temp_dir().join(format!("appd-store-card-copies-{}", random_hex(4)));
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open(&dir.join("app.db")).unwrap();
        store.create_bot("a", "a", 1).unwrap();
        let kept = store.current_conversation("a").unwrap();
        let passing = store.new_conversation_ephemeral("a", 2, true).unwrap().id;
        let card = |id: &str, conversation: &str| BriefCard {
            id: id.into(),
            bot: "a".into(),
            conversation: conversation.into(),
            title: "T".into(),
            summary: "S".into(),
            actions: vec![],
            at_ms: 1,
            askers: Vec::new(),
            mail: None,
            in_room: false,
            request: None,
        };
        let entry = serde_json::json!({"type": "brief_card", "id": "one", "actions": []});
        store.append(&kept, 1, &entry).unwrap();
        let prompt = serde_json::json!({"type": "prompt", "nonce": "n", "text": "t"});
        store.append(&kept, 2, &prompt).unwrap();
        let fork = store.fork_conversation(&kept, "n", 3).unwrap().id;
        let mut settled = card("one", &kept);
        settled.actions.push(proto::brief::BriefAction {
            id: "x".into(),
            tool: "memory_write".into(),
            label: "l".into(),
            preview: "p".into(),
            arguments: serde_json::Map::new(),
            editable_fields: Vec::new(),
            status: ActionStatus::Dismissed,
            revision: 1,
            risk: Risk::Low,
            install_generation: None,
        });
        store.put_brief(&settled).unwrap();
        for conversation in [&kept, &fork] {
            let shown: String = store
                .0
                .query_row(
                    "SELECT entry FROM transcript WHERE conversation = ?1 \
                     AND json_extract(entry, '$.type') = 'brief_card'",
                    [conversation],
                    |r| r.get(0),
                )
                .unwrap();
            assert!(shown.contains("dismissed"), "{conversation}: {shown}");
        }
        store.put_brief(&card("two", &passing)).unwrap();
        store
            .sweep_expired_conversations(u64::MAX / 4, &[], &|_| Vec::new())
            .unwrap();
        assert!(store.brief("a", "two").unwrap().is_none());
        assert!(store.brief("a", "one").unwrap().is_some());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_expired_conversation_stays_while_a_message_from_it_is_under_way() {
        let dir =
            std::env::temp_dir().join(format!("appd-store-swept-mail-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open(&dir.join("app.db")).unwrap();
        for bot in ["a", "b"] {
            store.create_bot(bot, bot, 1).unwrap();
        }
        let asks = store.new_conversation_ephemeral("a", 1, true).unwrap().id;
        let sql = "INSERT INTO mail(from_bot, to_bot, text, state, at, check_cmd, from_conversation) \
                   VALUES ('a', 'b', 'count the pears', 'waiting', 1, 'true', ?1)";
        store.0.execute(sql, [&asks]).unwrap();
        let sweep = || {
            store
                .sweep_expired_conversations(u64::MAX / 4, &[], &|_| Vec::new())
                .unwrap()
        };
        assert_eq!(sweep(), (Vec::new(), true));
        let (text, check): (String, String) = (store.0)
            .query_row("SELECT text, check_cmd FROM mail", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!((&*text, &*check), ("count the pears", "true"));
        (store.0)
            .execute("UPDATE mail SET state = 'answered'", [])
            .unwrap();
        let (gone, held) = sweep();
        assert_eq!((gone.len(), held), (1, false));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_kept_reply_is_found_by_its_words_and_goes_with_what_it_was_said_in() {
        let dir = std::env::temp_dir().join(format!("appd-store-kept-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("app.db");
        let store = Store::open(&file).unwrap();
        store.create_bot("a", "A", 1).unwrap();
        let chat = store.current_conversation("a").unwrap();
        let prompt = |nonce: &str| json!({"type": "prompt", "nonce": nonce, "text": "ask"});
        let said = |chat: &str, delta: &str| {
            let entry = json!({"type": "text", "delta": delta});
            store.append(chat, 7, &entry).unwrap()
        };
        let asked = store.append(&chat, 1, &prompt("n1")).unwrap();
        let first = said(&chat, "A long answer about ");
        let middle = said(&chat, "cà phê and its price");
        let call = json!({"type": "tool_start", "call": "c", "tool": "x", "args": {}});
        let call = store.append(&chat, 7, &call).unwrap();
        store.append(&chat, 8, &prompt("n2")).unwrap();
        let second = said(&chat, "## Another\n\n**answer**");

        // By any part of it, twice as once; what is no reply is refused.
        assert!(store.keep_reply(&chat, middle, true, 10).unwrap());
        assert!(store.keep_reply(&chat, first, true, 11).unwrap());
        assert!(store.keep_reply(&chat, second, true, 12).unwrap());
        assert!(!store.keep_reply(&chat, asked, true, 12).unwrap());
        assert!(!store.keep_reply(&chat, call, true, 12).unwrap());
        assert_eq!(store.kept_in(&chat).unwrap(), [first, second]);

        // What is off the record is not kept.
        let secret = store.new_conversation_ephemeral("a", 1, true).unwrap().id;
        let whispered = said(&secret, "hush");
        assert!(!store.keep_reply(&secret, whispered, true, 12).unwrap());

        drop(store);
        let store = Store::open(&file).unwrap();
        let seqs = |words: &str, limit| {
            let (kept, more) = store.kept_replies(words, limit).unwrap();
            (kept.iter().map(|k| k.seq).collect::<Vec<_>>(), more)
        };
        assert_eq!(seqs("", 200), (vec![second, first], false));
        assert_eq!(seqs("", 1), (vec![second], true));
        let shown = &store.kept_replies("", 1).unwrap().0[0].snippet;
        assert_eq!(shown, "Another answer");
        assert_eq!(seqs("price ca phe", 200), (vec![first], false));
        assert_eq!(seqs("price tea", 200), (vec![], false));

        // Going back before one, and deleting what the other was said in.
        store.rewind_transcript(&chat, "n2").unwrap();
        assert_eq!(seqs("", 200), (vec![first], false));
        assert!(store.keep_reply(&chat, middle, false, 13).unwrap());
        assert_eq!(seqs("", 200), (vec![], false));
        assert!(store.keep_reply(&chat, first, true, 14).unwrap());
        store.delete_conversation("a", &chat, &[]).unwrap();
        assert_eq!(count(&store, "kept_replies", "seq", &first.to_string()), 0);

        // Words forgotten from a later piece of a reply let go of the whole of it.
        let chat = store.new_conversation_ephemeral("a", 2, false).unwrap().id;
        let piece = |delta: &str| {
            let entry = json!({"type": "text", "delta": delta});
            store.append(&chat, 7, &entry).unwrap()
        };
        let start = piece("The key is under ");
        piece("the blue pot");
        assert!(store.keep_reply(&chat, start, true, 15).unwrap());
        let found = store.find_said("a", "blue pot").unwrap();
        store.forget_said("a", "blue pot", &found).unwrap();
        assert_eq!(store.kept_in(&chat).unwrap(), [0i64; 0]);
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_bot_is_still_told_of_cancelled_work_whose_own_conversation_was_deleted() {
        let dir = std::env::temp_dir().join(format!("appd-store-told-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open(&dir.join("app.db")).unwrap();
        for bot in ["a", "b"] {
            store.create_bot(bot, bot, 1).unwrap();
        }
        let asks = store.current_conversation("a").unwrap();
        let done_in = store.new_conversation_ephemeral("b", 1, false).unwrap().id;
        let sql = "INSERT INTO mail(from_bot, to_bot, text, state, at, untold, from_conversation, to_conversation) \
                   VALUES ('a', 'b', 'count the pears', 'failed', 1, 1, ?1, ?2)";
        store.0.execute(sql, [&asks, &done_in]).unwrap();
        store.delete_conversation("b", &done_in, &[]).unwrap();
        let told = store.untold_mail("a", &asks).unwrap();
        assert_eq!((told.len(), &*told[0].text), (1, ""));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn deleted_words_leave_the_search_index_also_when_it_was_being_merged() {
        let dir = std::env::temp_dir().join(format!("appd-store-words-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("app.db");
        let store = Store::open(&file).unwrap();
        store.create_bot("a", "A", 1).unwrap();
        let kept = store.current_conversation("a").unwrap();
        // Cyrillic, which the index has after the Greek of the deleted word: a merge that was only
        // begun has written that word already.
        let mut seed = 7u64;
        let mut words = || -> String {
            let next = |_| {
                seed = (seed.wrapping_mul(6364136223846793005)).wrapping_add(1442695040888963407);
                char::from_u32(0x430 + (seed >> 33) as u32 % 32).unwrap()
            };
            (0..1200).map(next).collect()
        };
        for round in 0..12 {
            let gone = store.new_conversation_ephemeral("a", 1, false).unwrap().id;
            let said = |text: &str| json!({"type": "prompt", "nonce": "n", "text": text});
            store.append(&gone, 1, &said("ξψω")).unwrap();
            for _ in 0..25 + round {
                store.append(&kept, 1, &said(&words())).unwrap();
            }
            (store.0)
                .execute(
                    "INSERT INTO search_fts(search_fts, rank) VALUES('merge', -4)",
                    [],
                )
                .unwrap();
            store.delete_conversation("a", &gone, &[]).unwrap();
            store.clear_deleted_words().unwrap();
            let left = std::fs::read(&file).unwrap();
            let held = (left.windows(6)).any(|w| w == "ξψω".as_bytes());
            assert!(!held, "round {round}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A store with one bot, `a`, and its conversation.
    fn store_to_forget_in(name: &str) -> (PathBuf, Store, String) {
        let dir = std::env::temp_dir().join(format!("appd-store-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open(&dir.join("app.db")).unwrap();
        store.create_bot("a", "A", 1).unwrap();
        let conversation = store.current_conversation("a").unwrap();
        (dir, store, conversation)
    }

    /// Forgets `words` of bot `a`; how many entries had them.
    fn forget_words(store: &Store, words: &str) -> usize {
        let said = store.find_said("a", words).unwrap();
        store.forget_said("a", words, &said).unwrap();
        let left = store.find_said("a", words).unwrap();
        assert!(left.entries.is_empty(), "{words} is still there");
        said.entries.len()
    }

    fn entries_of(store: &Store, conversation: &str) -> Vec<Value> {
        let (rows, _) = store.history(conversation, i64::MAX, 100).unwrap();
        rows.into_iter().map(|row| row["entry"].clone()).collect()
    }

    fn finds(store: &Store, words: &str) -> usize {
        store.search(Some("a"), None, words, 50).unwrap().len()
    }

    #[test]
    fn a_card_no_entry_shows_is_counted_among_what_would_be_forgotten() {
        let (dir, store, c) = store_to_forget_in("forget-card-unshown");
        store
            .put_brief(&BriefCard {
                id: "brief-1".into(),
                bot: "a".into(),
                conversation: c,
                title: "Zorblax".into(),
                summary: "S".into(),
                actions: vec![],
                at_ms: 1,
                askers: Default::default(),
                mail: Default::default(),
                in_room: Default::default(),
                request: Default::default(),
            })
            .unwrap();
        let said = store.find_said("a", "Zorblax").unwrap();
        assert_eq!(said.cards, ["brief-1"]);
        store.forget_said("a", "Zorblax", &said).unwrap();
        assert!(store.find_said("a", "Zorblax").unwrap().cards.is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn words_over_the_pieces_of_a_reply_are_forgotten_and_the_rest_is_kept() {
        let (dir, store, c) = store_to_forget_in("forget-pieces");
        let say = |entry: Value| store.append(&c, 1, &entry).unwrap();
        say(json!({"type": "prompt", "nonce": "n", "text": "Hi"}));
        for delta in ["I live in Da", " Nang", " with Zorblax"] {
            say(json!({"type": "text", "delta": delta}));
            // What comes between two pieces does not part them.
            say(json!({"type": "context", "used": 1, "size": 2}));
        }
        say(json!({"type": "turn_end", "reason": "done"}));
        assert_eq!((finds(&store, "Da Nang"), finds(&store, "Zorblax")), (1, 1));

        assert_eq!(forget_words(&store, "da nang"), 1);
        let reply = |store: &Store| -> Vec<String> {
            let all = entries_of(store, &c).into_iter();
            all.filter(|e| e["type"] == "text")
                .map(|e| e["delta"].as_str().unwrap().to_owned())
                .collect()
        };
        assert_eq!(
            reply(&store),
            ["I live in [forgotten by user]", "", " with Zorblax"]
        );
        assert_eq!((finds(&store, "Nang"), finds(&store, "Zorblax")), (0, 1));
        assert_eq!(forget_words(&store, "ZORBLAX"), 1);
        assert_eq!(reply(&store)[2], " with [forgotten by user]");
        assert_eq!((finds(&store, "Zorblax"), finds(&store, "I live")), (0, 1));
        // What stands for them is not words of the conversation.
        assert_eq!(forget_words(&store, "forgotten"), 0);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_what_the_person_reads_is_forgotten_and_an_entry_keeps_its_type() {
        let (dir, store, c) = store_to_forget_in("forget-types");
        let all = [
            json!({"type": "prompt", "nonce": "secret-n", "text": "Đà Lạt\nis \"far\""}),
            json!({"type": "turn_start", "nonce": "secret-n"}),
            json!({"type": "tool_start", "call": "c1", "tool": "read", "args": {"path": "a.md", "n": 4821}}),
            json!({"type": "tool_end", "call": "c1", "output": "fine", "isError": false}),
            json!({"type": "text", "delta": "Yes."}),
            json!({"type": "turn_end", "reason": "done"}),
        ];
        for entry in &all {
            store.append(&c, 1, entry).unwrap();
        }
        for name in [
            "type", "text", "prompt", "done", "nonce", "secret-n", "delta", "read", "c1", "da lat",
        ] {
            assert_eq!(forget_words(&store, name), 0, "{name}");
        }
        assert_eq!(entries_of(&store, &c), all);

        // Decomposed, in another case, over a line break and a quote.
        assert_eq!(forget_words(&store, "đa\u{300} la\u{323}t\nIS \"FAR\""), 1);
        assert_eq!(forget_words(&store, "4821"), 1);
        let now = entries_of(&store, &c);
        assert_eq!(
            now[0],
            json!({"type": "prompt", "nonce": "secret-n", "text": "[forgotten by user]"})
        );
        assert_eq!(now[2]["args"]["n"], "[forgotten by user]");
        assert_eq!(now[5], all[5]);
        assert_eq!(finds(&store, "Lạt"), 0);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn every_kind_of_entry_has_words_or_is_known_to_have_none() {
        let none = [
            "session",
            "turn_start",
            "tool_pictures",
            "picture",
            "undone",
            "context",
            "fork",
        ];
        for kind in proto::TRANSCRIPT_KINDS {
            let silent = readable(kind, &Value::Null).is_empty();
            assert_eq!(silent, none.contains(kind), "{kind}");
        }
    }

    #[test]
    fn a_reply_to_a_prompt_forgotten_while_it_runs_is_not_filed_under_the_one_before() {
        let (dir, store, c) = store_to_forget_in("forget-running");
        let say = |entry: Value| store.append(&c, 1, &entry).unwrap();
        say(json!({"type": "prompt", "nonce": "n1", "text": "Hi"}));
        say(json!({"type": "text", "delta": "Earlier."}));
        say(json!({"type": "turn_end", "reason": "done"}));
        say(json!({"type": "prompt", "nonce": "n2", "text": "About Zorblax"}));
        assert_eq!(forget_words(&store, "zorblax"), 1);
        let reply = say(json!({"type": "text", "delta": "Later."}));
        let hits = store.search(Some("a"), None, "Later", 50).unwrap();
        assert_eq!(hits.iter().map(|h| h.seq).collect::<Vec<_>>(), [reply]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_card_forgets_with_the_entry_that_shows_it_and_has_to_be_looked_at_again() {
        let (dir, store, c) = store_to_forget_in("forget-card");
        let card: BriefCard = serde_json::from_value(json!({
            "id": "one", "bot": "a", "conversation": c, "title": "T", "summary": "S",
            "atMs": 1, "actions": [
                {"id": "x", "label": "Send it", "preview": "To Zorblax", "tool": "mail__send",
                    "arguments": {"to": "zorblax@x.y"}},
                {"id": "y", "label": "Wait", "preview": "p", "tool": "mail__send"},
            ],
        }))
        .unwrap();
        store
            .append(
                &c,
                1,
                &json!({"type": "brief_card", "id": "one", "title": "T", "summary": "S",
                    "actions": card.actions}),
            )
            .unwrap();
        store.put_brief(&card).unwrap();
        assert_eq!(forget_words(&store, "Zorblax"), 1);
        let kept = store.brief("a", "one").unwrap().unwrap();
        assert_eq!(kept.actions[0].arguments["to"], "[forgotten by user]@x.y");
        let revisions: Vec<u32> = kept.actions.iter().map(|a| a.revision).collect();
        assert_eq!(
            revisions,
            [card.actions[0].revision + 1, card.actions[1].revision]
        );
        assert_eq!(entries_of(&store, &c)[0]["actions"], json!(kept.actions));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn forgotten_words_are_in_no_file_of_the_store() {
        let (dir, store, c) = store_to_forget_in("forget-disk");
        for delta in ["about ξψ", "ωξ now"] {
            let entry = json!({"type": "text", "delta": delta});
            store.append(&c, 1, &entry).unwrap();
        }
        assert_eq!(forget_words(&store, "ξψωξ"), 1);
        store.clear_deleted_words().unwrap();
        for file in std::fs::read_dir(&dir).unwrap() {
            let held = std::fs::read(file.unwrap().path()).unwrap();
            for word in ["ξψ", "ωξ"] {
                assert!(!held.windows(word.len()).any(|w| w == word.as_bytes()));
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn ephemeral_conversations_fts_exclusion_promote_sweep_fork_and_current() {
        let dir = std::env::temp_dir().join(format!(
            "appd-store-ephemeral-convos-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open(&dir.join("app.db")).unwrap();
        store.create_bot("a", "Ada", 1_000).unwrap();
        store.create_bot("b", "Ben", 1_000).unwrap();

        let normal_id = store.current_conversation("a").unwrap();
        let normal = store.conversation(&normal_id).unwrap().unwrap();
        assert!(!normal.ephemeral);
        assert_eq!(normal.expires_at, None);

        // Creating an off-the-record conversation later does NOT hijack `current_conversation`.
        let eph1 = store.new_conversation_ephemeral("a", 2_000, true).unwrap();
        assert!(eph1.ephemeral);
        assert_eq!(eph1.expires_at, Some(2_000 + DEFAULT_EPHEMERAL_TTL_MS));
        assert_eq!(store.current_conversation("a").unwrap(), normal_id);

        let eph2 = store.new_conversation_ephemeral("a", 3_000, true).unwrap();

        // Touching slides `expires_at` for ephemeral, and keeps `None` for normal.
        store.touch_conversation(&normal_id, 5_000).unwrap();
        assert_eq!(
            store.conversation(&normal_id).unwrap().unwrap().expires_at,
            None
        );
        store.touch_conversation(&eph1.id, 5_000).unwrap();
        assert_eq!(
            store.conversation(&eph1.id).unwrap().unwrap().expires_at,
            Some(5_000 + DEFAULT_EPHEMERAL_TTL_MS)
        );

        // Layer 1: `append` skips `search_items` for ephemeral conversations.
        store
            .append(
                &normal_id,
                10,
                &serde_json::json!({"type": "prompt", "nonce": "n0", "text": "regular zebra zx"}),
            )
            .unwrap();
        store
            .append(
                &eph1.id,
                20,
                &serde_json::json!({"type": "prompt", "nonce": "n1", "text": "secret quartz qx"}),
            )
            .unwrap();
        store
            .append(
                &eph1.id,
                21,
                &serde_json::json!({"type": "text", "delta": "part one "}),
            )
            .unwrap();
        store
            .append(
                &eph1.id,
                22,
                &serde_json::json!({"type": "text", "delta": "cobalt vy"}),
            )
            .unwrap();
        store
            .append(
                &eph1.id,
                23,
                &serde_json::json!({"type": "prompt", "nonce": "n2", "text": "second prompt"}),
            )
            .unwrap();
        store
            .append(
                &eph2.id,
                30,
                &serde_json::json!({"type": "prompt", "nonce": "n3", "text": "other onyx ox"}),
            )
            .unwrap();

        // Both trigram (>=3 chars) and short (<3 chars) queries exclude ephemeral conversations.
        assert_eq!(store.search(Some("a"), None, "zebra", 10).unwrap().len(), 1);
        assert_eq!(store.search(Some("a"), None, "zx", 10).unwrap().len(), 1);
        assert!(
            store
                .search(Some("a"), None, "quartz", 10)
                .unwrap()
                .is_empty()
        );
        assert!(store.search(Some("a"), None, "qx", 10).unwrap().is_empty());
        assert!(
            store
                .search(Some("a"), None, "cobalt", 10)
                .unwrap()
                .is_empty()
        );
        assert!(store.search(Some("a"), None, "vy", 10).unwrap().is_empty());

        // Layer 2: `rebuild_search_index` keeps ephemeral conversations excluded.
        rebuild_search_index(&store.0).unwrap();
        assert_eq!(store.search(Some("a"), None, "zebra", 10).unwrap().len(), 1);
        assert!(
            store
                .search(Some("a"), None, "quartz", 10)
                .unwrap()
                .is_empty()
        );
        assert!(store.search(Some("a"), None, "qx", 10).unwrap().is_empty());

        // Layer 3: even if a row were somehow present in `search_items`, `search()` filters `c.ephemeral = 0` in both branches.
        store
            .0
            .execute(
                "INSERT INTO search_items(seq, conversation, at, kind, text) VALUES (99999, ?1, 99, 'user', 'leaked topaz tx')",
                [&eph2.id],
            )
            .unwrap();
        assert!(
            store
                .search(Some("a"), None, "topaz", 10)
                .unwrap()
                .is_empty()
        );
        assert!(store.search(Some("a"), None, "tx", 10).unwrap().is_empty());
        store
            .0
            .execute("DELETE FROM search_items WHERE seq = 99999", [])
            .unwrap();

        // `fork_conversation` inherits `ephemeral` and `expires_at` from `from`.
        let forked = store.fork_conversation(&eph1.id, "n2", 6_000).unwrap();
        assert!(forked.ephemeral);
        assert_eq!(forked.expires_at, Some(5_000 + DEFAULT_EPHEMERAL_TTL_MS));

        // `promote_conversation`: rejects wrong bot, backfills ONLY this conversation, and is idempotent.
        assert!(!store.promote_conversation("b", &eph1.id).unwrap());
        assert!(store.conversation(&eph1.id).unwrap().unwrap().ephemeral);

        assert!(store.promote_conversation("a", &eph1.id).unwrap());
        let promoted = store.conversation(&eph1.id).unwrap().unwrap();
        assert!(!promoted.ephemeral);
        assert_eq!(promoted.expires_at, None);
        // Idempotent second call returns false.
        assert!(!store.promote_conversation("a", &eph1.id).unwrap());

        // Promoted conversation is now searchable in both trigram and short-query branches,
        // including its coalesced reply, while `eph2` and `forked` remain excluded.
        let hits = store.search(Some("a"), None, "quartz", 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].conversation, eph1.id);
        let reply_hits = store
            .search(Some("a"), None, "part one cobalt", 10)
            .unwrap();
        assert_eq!(reply_hits.len(), 1);
        assert_eq!(reply_hits[0].kind, "reply");
        assert_eq!(store.search(Some("a"), None, "qx", 10).unwrap().len(), 1);
        assert_eq!(store.search(Some("a"), None, "vy", 10).unwrap().len(), 1);
        assert!(
            store
                .search(Some("a"), None, "onyx", 10)
                .unwrap()
                .is_empty()
        );
        assert!(store.search(Some("a"), None, "ox", 10).unwrap().is_empty());

        // `sweep_expired_conversations`: respects expiry, `skip`, and last-conversation guard.
        store.set_session(&eph2.id, "sess-eph2").unwrap();
        store.set_session(&forked.id, "sess-forked").unwrap();
        let eph2_exp = store
            .conversation(&eph2.id)
            .unwrap()
            .unwrap()
            .expires_at
            .unwrap();
        let forked_exp = store
            .conversation(&forked.id)
            .unwrap()
            .unwrap()
            .expires_at
            .unwrap();

        // Next expiry before `eph2_exp` is `eph2_exp`.
        assert_eq!(store.next_ephemeral_expiry(1_000).unwrap(), Some(eph2_exp));

        // Sweeping at `eph2_exp` with `eph2` skipped deletes nothing.
        let skipped = store
            .sweep_expired_conversations(eph2_exp, &[eph2.id.as_str()], &|_| Vec::new())
            .unwrap()
            .0;
        assert!(skipped.is_empty());
        assert!(store.conversation(&eph2.id).unwrap().is_some());

        // Sweeping at `eph2_exp` without skipping deletes `eph2` (and returns its session), leaving `forked` (expires later).
        let swept = store
            .sweep_expired_conversations(eph2_exp, &[], &|_| Vec::new())
            .unwrap()
            .0;
        assert_eq!(
            swept,
            vec![Gone {
                bot: "a".to_owned(),
                conversation: eph2.id.clone(),
                sessions: vec!["sess-eph2".to_owned()],
                frames: Vec::new(),
                undelivered: false,
            }]
        );
        assert!(store.conversation(&eph2.id).unwrap().is_none());
        assert!(store.conversation(&forked.id).unwrap().is_some());

        // Sweeping at `forked_exp` deletes `forked` too, keeping `normal` and promoted `eph1`.
        let swept2 = store
            .sweep_expired_conversations(forked_exp, &[], &|_| Vec::new())
            .unwrap()
            .0;
        assert_eq!(
            swept2,
            vec![Gone {
                bot: "a".to_owned(),
                conversation: forked.id.clone(),
                sessions: vec!["sess-forked".to_owned()],
                frames: Vec::new(),
                undelivered: false,
            }]
        );
        assert!(store.conversation(&normal_id).unwrap().is_some());
        assert!(store.conversation(&eph1.id).unwrap().is_some());

        // Last-conversation guard: bot `b` has 2 expired ephemeral conversations and 0 normal ones -> deletes 1, keeps 1.
        let b_default = store.current_conversation("b").unwrap();
        let b_eph = store.new_conversation_ephemeral("b", 100, true).unwrap();
        store
            .0
            .execute(
                "UPDATE conversations SET ephemeral = 1, expires_at = 200 WHERE id = ?1",
                [&b_default],
            )
            .unwrap();
        let b_swept = store
            .sweep_expired_conversations(100 + DEFAULT_EPHEMERAL_TTL_MS, &[], &|_| Vec::new())
            .unwrap()
            .0;
        assert_eq!(b_swept.len(), 1);
        assert_eq!(store.conversations("b").unwrap().len(), 1);
        // Sweeping again never deletes bot `b`'s last remaining conversation.
        let b_swept_again = store
            .sweep_expired_conversations(100 + DEFAULT_EPHEMERAL_TTL_MS, &[], &|_| Vec::new())
            .unwrap()
            .0;
        assert!(b_swept_again.is_empty());
        assert_eq!(store.conversations("b").unwrap().len(), 1);
        let _ = b_eph;

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn auto_route_fast_migrates_legacy_table_and_survives_fast_model_changes() {
        let dir =
            std::env::temp_dir().join(format!("appd-store-auto-route-fast-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("app.db");

        // Simulate a v3 database created before `fast_models.auto_route` existed.
        {
            let conn = Connection::open(&db).unwrap();
            conn.execute_batch(
                "PRAGMA user_version = 3;
                 CREATE TABLE bots(id TEXT PRIMARY KEY, name TEXT NOT NULL, created_at INTEGER NOT NULL, project TEXT);
                 CREATE TABLE fast_models(bot TEXT PRIMARY KEY REFERENCES bots(id) ON DELETE CASCADE, model TEXT NOT NULL);
                 INSERT INTO bots(id, name, created_at) VALUES ('a', 'Ada', 1);
                 INSERT INTO fast_models(bot, model) VALUES ('a', 'legacy-fast');",
            )
            .unwrap();
        }

        let store = Store::open(&db).unwrap();
        assert_eq!(
            store.fast_model("a").unwrap().as_deref(),
            Some("legacy-fast")
        );
        assert!(!store.auto_route_fast("a").unwrap());

        // Enabling auto_route preserves the existing fast model.
        store.set_auto_route_fast("a", true).unwrap();
        assert!(store.auto_route_fast("a").unwrap());
        assert_eq!(
            store.fast_model("a").unwrap().as_deref(),
            Some("legacy-fast")
        );

        // Changing and clearing fast_model never wipes auto_route.
        store.set_fast_model("a", "fast-v2").unwrap();
        assert!(store.auto_route_fast("a").unwrap());
        assert_eq!(store.fast_model("a").unwrap().as_deref(), Some("fast-v2"));

        store.set_fast_model("a", "").unwrap();
        assert!(store.auto_route_fast("a").unwrap());
        assert_eq!(store.fast_model("a").unwrap(), None);

        // Disabling auto_route with empty model removes the row cleanly.
        store.set_auto_route_fast("a", false).unwrap();
        assert!(!store.auto_route_fast("a").unwrap());
        assert_eq!(store.fast_model("a").unwrap(), None);

        // Enabling auto_route before a fast_model is set works even on a migrated table.
        store.set_auto_route_fast("a", true).unwrap();
        assert!(store.auto_route_fast("a").unwrap());
        assert_eq!(store.fast_model("a").unwrap(), None);

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn webhook_deliveries_dedup_prunes_by_ttl_cap_and_delete_bot() {
        let dir = std::env::temp_dir().join(format!(
            "appd-store-webhook-deliveries-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("app.db");

        // Verify idempotent migration adds webhook_hmac_header and webhook_rate_limit to an older
        // `routines` table without losing rows.
        {
            let store = Store::open(&db_path).unwrap();
            store.create_bot("legacy", "Legacy", 1).unwrap();
            store
                .0
                .execute_batch(
                    "DROP TABLE routines;
                     CREATE TABLE routines(bot TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE, id TEXT NOT NULL, routine TEXT NOT NULL, PRIMARY KEY(bot, id));",
                )
                .unwrap();
        }
        let store = Store::open(&db_path).unwrap();
        assert!(has_column(&store.0, "routines", "webhook_hmac_header").unwrap());
        assert!(has_column(&store.0, "routines", "webhook_rate_limit").unwrap());
        store.delete_bot("legacy").unwrap();

        store.create_bot("a", "Ada", 1).unwrap();
        store.create_bot("b", "Bob", 1).unwrap();

        let base = 10_000_000_u64;
        assert!(!store.has_webhook_delivery("a", "r1", "d1", base).unwrap());
        store
            .record_webhook_delivery("a", "r1", "d1", base)
            .unwrap();
        assert!(
            store
                .has_webhook_delivery("a", "r1", "d1", base + 1_000)
                .unwrap()
        );
        // Different routine or bot does not collide.
        assert!(
            !store
                .has_webhook_delivery("a", "r2", "d1", base + 1_000)
                .unwrap()
        );
        assert!(
            !store
                .has_webhook_delivery("b", "r1", "d1", base + 1_000)
                .unwrap()
        );

        // After 24h TTL, `d1` is expired and pruned on next write.
        let after_ttl = base + WEBHOOK_DELIVERY_TTL_MS;
        assert!(
            !store
                .has_webhook_delivery("a", "r1", "d1", after_ttl)
                .unwrap()
        );
        store
            .record_webhook_delivery("a", "r1", "d2", after_ttl)
            .unwrap();
        assert_eq!(count(&store, "webhook_deliveries", "bot", "a"), 1);

        // Per-routine cap at 1000 evicts oldest entries first.
        let cap = MAX_WEBHOOK_DELIVERIES_PER_ROUTINE;
        for i in 0..(cap + 5) {
            store
                .record_webhook_delivery("a", "r2", &format!("id-{i}"), after_ttl + i as u64)
                .unwrap();
        }
        let r2_count: i64 = store
            .0
            .query_row(
                "SELECT count(*) FROM webhook_deliveries WHERE bot = 'a' AND routine = 'r2'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(r2_count as usize, cap);
        // Oldest 5 evicted; newest retained.
        assert!(
            !store
                .has_webhook_delivery("a", "r2", "id-0", after_ttl + cap as u64 + 10)
                .unwrap()
        );
        assert!(
            !store
                .has_webhook_delivery("a", "r2", "id-4", after_ttl + cap as u64 + 10)
                .unwrap()
        );
        assert!(
            store
                .has_webhook_delivery("a", "r2", "id-5", after_ttl + cap as u64 + 10)
                .unwrap()
        );
        assert!(
            store
                .has_webhook_delivery(
                    "a",
                    "r2",
                    &format!("id-{}", cap + 4),
                    after_ttl + cap as u64 + 10
                )
                .unwrap()
        );

        // `delete_bot` removes all webhook_deliveries rows for bot `a` and keeps bot `b`.
        store
            .record_webhook_delivery("b", "r1", "keep-b", after_ttl)
            .unwrap();
        store.delete_bot("a").unwrap();
        assert_eq!(count(&store, "webhook_deliveries", "bot", "a"), 0);
        assert_eq!(count(&store, "webhook_deliveries", "bot", "b"), 1);

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_profile_moved_to_another_server_does_not_keep_the_key_of_the_old_one() {
        let dir = std::env::temp_dir().join(format!("appd-store-key-move-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        keychain::with_test_keychain(dir.join("test.keychain"), || {
            let store = Store::open(&dir.join("app.db")).unwrap();
            let put = |url: &str, key: Option<&str>| {
                (store.set_provider_profile("p", "P", url, None, key, 1)).unwrap();
                store.provider_profile("p").unwrap().unwrap().has_key
            };
            assert!(put("https://one.example/v1", Some("ONE")));
            assert!(put("https://one.example/v2", None));
            assert!(!put("https://two.example/v1", None));
            let account = keychain::provider_profile_account("p");
            assert_eq!(keychain::get(&account).unwrap(), None);
        });
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_stop_between_a_key_and_its_address_never_gives_the_new_key_to_the_old_server() {
        let dir = std::env::temp_dir().join(format!("appd-store-key-order-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (old, new) = ("https://old.example/v1", "https://new.example/v1");
        keychain::with_test_keychain(dir.join("test.keychain"), || {
            let store = Store::open(&dir.join("app.db")).unwrap();
            store.create_bot("a", "Ada", 1).unwrap();
            store.set_provider(old, Some("OLD")).unwrap();
            (store.set_provider_profile("p", "P", old, None, Some("OLD"), 1)).unwrap();
            (store.put_secret_scoped("a", "S", "old.example", "", "OLD")).unwrap();
            // The new address does not get into its row: the service stops there.
            store
                .0
                .execute_batch(
                    "CREATE TRIGGER stop1 BEFORE UPDATE ON providers BEGIN SELECT RAISE(ABORT, 'stop'); END;
                     CREATE TRIGGER stop2 BEFORE UPDATE OF url ON provider_profiles BEGIN SELECT RAISE(ABORT, 'stop'); END;
                     CREATE TRIGGER stop3 BEFORE INSERT ON secrets BEGIN SELECT RAISE(ABORT, 'stop'); END;",
                )
                .unwrap();
            assert!(store.set_provider(new, Some("NEW")).is_err());
            assert!((store.set_provider_profile("p", "P", new, None, Some("NEW"), 1)).is_err());
            assert!((store.put_secret_scoped("a", "S", "new.example", "", "NEW")).is_err());
            let (url, key) = store.provider().unwrap().unwrap();
            assert_eq!((url.as_str(), key.as_deref()), (old, Some("OLD")));
            let profile = store.provider_profile("p").unwrap().unwrap();
            assert_eq!((profile.url.as_str(), profile.has_key), (old, false));
            assert!(store.secrets_scoped("a").unwrap().is_empty());

            store
                .0
                .execute_batch("DROP TRIGGER stop1; DROP TRIGGER stop2; DROP TRIGGER stop3;")
                .unwrap();
            store.set_provider(new, Some("NEW")).unwrap();
            let (url, key) = store.provider().unwrap().unwrap();
            assert_eq!((url.as_str(), key.as_deref()), (new, Some("NEW")));
            let in_the_row: Option<String> = (store.0)
                .query_row("SELECT key FROM providers", [], |r| r.get(0))
                .unwrap();
            assert_eq!(in_the_row, None);
        });
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn disabling_or_rotating_webhook_deletes_keychain_secret_and_stale_deliveries() {
        let dir =
            std::env::temp_dir().join(format!("appd-store-webhook-disable-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("app.db");
        let kc_path = dir.join("test.keychain");

        keychain::with_test_keychain(kc_path, || {
            let store = Store::open(&db_path).unwrap();
            store.create_bot("a", "Ada", 1).unwrap();

            let secret = format!("test-whsec-{}", std::process::id());
            store
                .set_routine_webhook_secret("a", "r1", &secret)
                .unwrap();
            let mut r1 = Routine {
                id: Some("r1".into()),
                name: "Hook 1".into(),
                prompt: "Run.".into(),
                enabled: true,
                webhook: true,
                chat: true,
                hook_token: Some("tok-1".into()),
                has_webhook_secret: true,
                webhook_hmac_header: Some("X-Hub-Signature-256".into()),
                webhook_rate_limit: Some(15),
                ..Routine::default()
            };
            store.put_routine("a", &r1).unwrap();
            let r2 = Routine {
                id: Some("r2".into()),
                name: "Hook 2".into(),
                prompt: "Run.".into(),
                enabled: true,
                webhook: true,
                hook_token: Some("tok-2".into()),
                ..Routine::default()
            };
            store.put_routine("a", &r2).unwrap();

            let now = 5_000_000_u64;
            store.record_webhook_delivery("a", "r1", "d1", now).unwrap();
            store.record_webhook_delivery("a", "r2", "d2", now).unwrap();
            assert_eq!(
                keychain::get_webhook_secret("a", "r1").unwrap().as_deref(),
                Some(secret.as_str())
            );
            assert!(
                store
                    .has_webhook_delivery("a", "r1", "d1", now + 1)
                    .unwrap()
            );

            // Same-token update preserves deliveries.
            r1.name = "Hook 1 Renamed".into();
            store.put_routine("a", &r1).unwrap();
            assert!(
                store
                    .has_webhook_delivery("a", "r1", "d1", now + 2)
                    .unwrap()
            );

            // Rotating the webhook token clears stale deliveries for `r1` only.
            r1.hook_token = Some("tok-1-rotated".into());
            store.put_routine("a", &r1).unwrap();
            assert!(
                !store
                    .has_webhook_delivery("a", "r1", "d1", now + 3)
                    .unwrap()
            );
            assert!(
                store
                    .has_webhook_delivery("a", "r2", "d2", now + 3)
                    .unwrap()
            );

            // Record another delivery on `r1`, then disable `webhook: false`.
            store
                .record_webhook_delivery("a", "r1", "d-before-off", now + 4)
                .unwrap();
            assert!(
                store
                    .has_webhook_delivery("a", "r1", "d-before-off", now + 5)
                    .unwrap()
            );
            r1.webhook = false;
            store.put_routine("a", &r1).unwrap();

            // Keychain signing secret AND `webhook_deliveries` for `r1` are both deleted,
            // while `r2`'s deliveries remain untouched.
            assert_eq!(keychain::get_webhook_secret("a", "r1").unwrap(), None);
            assert!(
                !store
                    .has_webhook_delivery("a", "r1", "d-before-off", now + 6)
                    .unwrap()
            );
            assert!(
                store
                    .has_webhook_delivery("a", "r2", "d2", now + 6)
                    .unwrap()
            );
            let loaded = store
                .routines_without_tokens("a")
                .unwrap()
                .into_iter()
                .find(|r| r.id.as_deref() == Some("r1"))
                .unwrap();
            assert!(!loaded.has_webhook_secret);
            assert_eq!(loaded.webhook_hmac_header, None);
            assert_eq!(loaded.webhook_rate_limit, None);
        });

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn routine_notepad_crud_bounds_and_cascade_deletes() {
        let dir = std::env::temp_dir().join(format!("appd-store-notepad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open(&dir.join("app.db")).unwrap();
        store.create_bot("b1", "Ada", 1).unwrap();
        let mk_routine = |id: &str| Routine {
            id: Some(id.into()),
            name: format!("Routine {id}"),
            prompt: "check".into(),
            ..Routine::default()
        };
        store.put_routine("b1", &mk_routine("r1")).unwrap();
        store.put_routine("b1", &mk_routine("r2")).unwrap();

        // Missing bot or routine returns NotFound.
        assert!(matches!(
            store.set_routine_notepad("ghost", "r1", "k", Some("v"), 1),
            Err(NotepadError::NotFound)
        ));
        assert!(matches!(
            store.set_routine_notepad("b1", "missing", "k", Some("v"), 1),
            Err(NotepadError::NotFound)
        ));

        // Invalid keys are rejected; 64-byte valid key is accepted.
        for bad in [
            "",
            "a b",
            "a/b",
            "a=b",
            "café",
            &"k".repeat(MAX_NOTEPAD_KEY + 1),
        ] {
            assert!(
                matches!(
                    store.set_routine_notepad("b1", "r1", bad, Some("v"), 1),
                    Err(NotepadError::Invalid(_))
                ),
                "expected invalid key for {bad:?}"
            );
        }
        let max_key = "A".repeat(MAX_NOTEPAD_KEY);
        store
            .set_routine_notepad("b1", "r1", &max_key, Some("ok"), 10)
            .unwrap();
        store
            .set_routine_notepad("b1", "r1", "a.b-c_1", Some("first"), 20)
            .unwrap();

        // Reads come back sorted by key.
        let entries = store.routine_notepad("b1", "r1").unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].key, max_key);
        assert_eq!(entries[0].value, "ok");
        assert_eq!(entries[0].updated_at, 10);
        assert_eq!(entries[1].key, "a.b-c_1");
        assert_eq!(entries[1].value, "first");
        assert_eq!(entries[1].updated_at, 20);

        // Update existing key and idempotent delete.
        store
            .set_routine_notepad("b1", "r1", "a.b-c_1", Some("second"), 30)
            .unwrap();
        assert_eq!(
            store.routine_notepad("b1", "r1").unwrap()[1].value,
            "second"
        );
        store
            .set_routine_notepad("b1", "r1", &max_key, None, 40)
            .unwrap();
        store
            .set_routine_notepad("b1", "r1", "never-existed", None, 41)
            .unwrap();
        store
            .set_routine_notepad("b1", "r1", "a.b-c_1", None, 42)
            .unwrap();
        assert!(store.routine_notepad("b1", "r1").unwrap().is_empty());

        // Value limit (16 KiB) and per-routine total limit (64 KiB = 4 * 16 KiB).
        let over_val = "x".repeat(MAX_NOTEPAD_VALUE + 1);
        assert!(matches!(
            store.set_routine_notepad("b1", "r1", "big", Some(&over_val), 50),
            Err(NotepadError::Invalid(_))
        ));
        let full_val = "v".repeat(MAX_NOTEPAD_VALUE);
        for i in 0..4 {
            store
                .set_routine_notepad("b1", "r1", &format!("chunk_{i}"), Some(&full_val), 50)
                .unwrap();
        }
        assert!(matches!(
            store.set_routine_notepad("b1", "r1", "overflow", Some("x"), 51),
            Err(NotepadError::Invalid(_))
        ));
        // Updating an existing key while at 64 KiB succeeds when the new total stays <= 64 KiB.
        store
            .set_routine_notepad("b1", "r1", "chunk_0", Some(&full_val), 52)
            .unwrap();
        for i in 0..4 {
            store
                .set_routine_notepad("b1", "r1", &format!("chunk_{i}"), None, 53)
                .unwrap();
        }

        // 32-key cap per routine.
        for i in 0..MAX_NOTEPAD_KEYS {
            store
                .set_routine_notepad("b1", "r1", &format!("k{i:02}"), Some("1"), 60)
                .unwrap();
        }
        assert!(matches!(
            store.set_routine_notepad("b1", "r1", "k32", Some("1"), 61),
            Err(NotepadError::Invalid(_))
        ));
        // Updating an existing key at 32 keys succeeds.
        store
            .set_routine_notepad("b1", "r1", "k00", Some("updated"), 62)
            .unwrap();
        // Deleting one key frees a slot.
        store
            .set_routine_notepad("b1", "r1", "k00", None, 63)
            .unwrap();
        store
            .set_routine_notepad("b1", "r1", "k32", Some("ok"), 64)
            .unwrap();

        // Deleting a routine cascades its notepad rows without affecting other routines.
        store
            .set_routine_notepad("b1", "r2", "keep", Some("yes"), 70)
            .unwrap();
        assert!(store.delete_routine("b1", "r1").unwrap());
        assert!(store.routine_notepad("b1", "r1").unwrap().is_empty());
        assert_eq!(store.routine_notepad("b1", "r2").unwrap().len(), 1);

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn delivery_outbox_enqueue_retry_backoff_dead_letter_and_cap_pruning() {
        let dir =
            std::env::temp_dir().join(format!("appd-store-delivery-outbox-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open(&dir.join("app.db")).unwrap();
        store.create_bot("a", "Ada", 1).unwrap();
        store.create_bot("b", "Bo", 1).unwrap();

        let id = store
            .enqueue_outbox("a", "r1", "telegram", "7", "daily summary", 1_000)
            .unwrap();
        let due = store.due_outbox(1_000, 10).unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].id, id);
        assert_eq!(due[0].attempts, 0);
        assert!(!due[0].dead_lettered);

        // Excluded in-flight id is skipped by next_outbox_due.
        let mut inflight = HashSet::new();
        inflight.insert(id);
        assert_eq!(store.next_outbox_due(&inflight).unwrap(), None);
        assert_eq!(store.next_outbox_due(&HashSet::new()).unwrap(), Some(1_000));

        // Initial send fails -> retry #1 scheduled after the fixed test wait.
        let fail = |err: &str, at: u64, class: FailClass| {
            store
                .record_outbox_failure(id, err, at, class, Some(30_000), 0)
                .unwrap()
        };
        assert!(!fail("err-1", 1_000, FailClass::Transient));
        let row = store.outbox_row(id).unwrap().unwrap();
        assert_eq!(row.attempts, 1);
        assert_eq!(row.next_retry_ms, 31_000);
        assert_eq!(row.last_error, "err-1");
        assert!(!row.dead_lettered);
        assert!(store.due_outbox(30_999, 10).unwrap().is_empty());
        assert_eq!(store.due_outbox(31_000, 10).unwrap().len(), 1);

        // A rate-limited failure waits at least as long as asked.
        assert!(!fail("err-2", 31_000, FailClass::RateLimited(100_000)));
        let row = store.outbox_row(id).unwrap().unwrap();
        assert_eq!(row.attempts, 2);
        assert_eq!(row.next_retry_ms, 131_000);

        // Failures 3..=7 keep retrying; the eighth dead-letters.
        for n in 3..OUTBOX_MAX_ATTEMPTS {
            assert!(!fail("again", 200_000, FailClass::Transient), "{n}");
        }
        let row = store.outbox_row(id).unwrap().unwrap();
        assert_eq!(row.attempts, OUTBOX_MAX_ATTEMPTS - 1);
        assert!(!row.dead_lettered);
        assert!(fail("err-8", 751_000, FailClass::Transient));
        let row = store.outbox_row(id).unwrap().unwrap();
        assert_eq!(row.attempts, OUTBOX_MAX_ATTEMPTS);
        assert!(row.dead_lettered);
        assert_eq!(row.last_error, "err-8");
        assert!(store.due_outbox(9_999_999, 10).unwrap().is_empty());
        assert_eq!(store.next_outbox_due(&HashSet::new()).unwrap(), None);

        // A permanent failure dead-letters on the first attempt.
        let perm = store
            .enqueue_outbox("a", "r1", "telegram", "7", "gone chat", 2_000)
            .unwrap();
        assert!(
            store
                .record_outbox_failure(perm, "chat not found", 2_000, FailClass::Permanent, None, 0)
                .unwrap()
        );
        let row = store.outbox_row(perm).unwrap().unwrap();
        assert_eq!((row.attempts, row.dead_lettered), (1, true));
        store.delete_outbox(perm).unwrap();

        // Successful delivery deletes its row.
        let ok_id = store
            .enqueue_outbox("a", "r1", "telegram", "7", "ok msg", 2_000)
            .unwrap();
        store.delete_outbox(ok_id).unwrap();
        assert!(store.outbox_row(ok_id).unwrap().is_none());

        // Cap enforcement: 100 rows max per bot, pruning oldest dead-lettered rows first
        // without touching bot "b".
        let b_id = store
            .enqueue_outbox("b", "rb", "telegram", "9", "other bot", 2_000)
            .unwrap();
        // Currently bot "a" has 1 dead-lettered row (`id`). Add 2 more dead-lettered rows,
        // then 100 live rows -> all 3 oldest dead-lettered rows must be pruned, keeping the
        // 100 newest live rows.
        let dl2 = store
            .enqueue_outbox("a", "r1", "telegram", "7", "dl-2", 3_000)
            .unwrap();
        store.dead_letter_outbox(dl2, "missing token").unwrap();
        let dl3 = store
            .enqueue_outbox("a", "r1", "telegram", "7", "dl-3", 3_001)
            .unwrap();
        store.dead_letter_outbox(dl3, "unpaired chat").unwrap();
        for i in 0..MAX_OUTBOX_PER_BOT {
            store
                .enqueue_outbox(
                    "a",
                    "r1",
                    "telegram",
                    "7",
                    &format!("live-{i}"),
                    4_000 + i as u64,
                )
                .unwrap();
        }
        let remaining = store.outbox_for_bot("a").unwrap();
        assert_eq!(remaining.len(), MAX_OUTBOX_PER_BOT);
        assert!(store.outbox_row(id).unwrap().is_none());
        assert!(store.outbox_row(dl2).unwrap().is_none());
        assert!(store.outbox_row(dl3).unwrap().is_none());
        assert!(remaining.iter().all(|r| !r.dead_lettered));
        assert_eq!(remaining[0].text, "live-0");
        assert_eq!(remaining[MAX_OUTBOX_PER_BOT - 1].text, "live-99");
        assert!(store.outbox_row(b_id).unwrap().is_some());

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn memory_provenance_upsert_get_delete_and_cascade() {
        let dir = std::env::temp_dir().join(format!("appd-store-mem-prov-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open(&dir.join("app.db")).unwrap();
        store.create_bot("a", "Ada", 1).unwrap();
        store.create_bot("b", "Bo", 1).unwrap();

        assert_eq!(store.memory_provenance("a", "prefs.md").unwrap(), None);

        let sha1 = "1".repeat(64);
        let sha2 = "2".repeat(64);
        store
            .upsert_memory_provenance("a", "prefs.md", &sha1, "user", 100)
            .unwrap();
        assert_eq!(
            store.memory_provenance("a", "prefs.md").unwrap(),
            Some(MemoryProvenance {
                sha256: sha1.clone(),
                origin: "user".into(),
                updated_at: 100,
            })
        );

        // Upsert replaces sha256, origin, and updated_at.
        store
            .upsert_memory_provenance("a", "prefs.md", &sha2, "untrusted_turn", 200)
            .unwrap();
        assert_eq!(
            store.memory_provenance("a", "prefs.md").unwrap(),
            Some(MemoryProvenance {
                sha256: sha2.clone(),
                origin: "untrusted_turn".into(),
                updated_at: 200,
            })
        );

        store
            .upsert_memory_provenance("a", "other.md", &sha1, "bot", 150)
            .unwrap();
        store
            .upsert_memory_provenance("b", "prefs.md", &sha1, "user", 120)
            .unwrap();

        let all_a = store.all_memory_provenance("a").unwrap();
        assert_eq!(all_a.len(), 2);
        assert_eq!(all_a["prefs.md"].origin, "untrusted_turn");
        assert_eq!(all_a["other.md"].origin, "bot");

        store.delete_memory_provenance("a", "other.md").unwrap();
        assert_eq!(store.memory_provenance("a", "other.md").unwrap(), None);
        assert_eq!(store.all_memory_provenance("a").unwrap().len(), 1);

        // Deleting bot "a" cascades only its own rows.
        store.delete_bot("a").unwrap();
        assert!(store.all_memory_provenance("a").unwrap().is_empty());
        assert_eq!(store.all_memory_provenance("b").unwrap().len(), 1);

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn file_copies_turn_id_migrates_scopes_and_cascades_on_bot_delete() {
        let dir = std::env::temp_dir().join(format!("appd-store-turn-undo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("app.db");

        // Create a real database, then downgrade `file_copies` to pre-`turn_id` schema to exercise
        // the additive migration path on reopen.
        drop(Store::open(&db_path).unwrap());
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                "DROP INDEX IF EXISTS file_copies_turn;
                 DROP TABLE file_copies;
                 CREATE TABLE file_copies(n INTEGER PRIMARY KEY AUTOINCREMENT, id TEXT NOT NULL UNIQUE, \
                 bot TEXT REFERENCES bots(id) ON DELETE CASCADE, \
                 project TEXT REFERENCES projects(id) ON DELETE CASCADE, \
                 conversation TEXT NOT NULL, path TEXT NOT NULL, earlier BLOB, after_sum TEXT, \
                 who TEXT NOT NULL, at INTEGER NOT NULL, undone_at INTEGER, \
                 told INTEGER NOT NULL DEFAULT 0, change TEXT, copies INTEGER NOT NULL DEFAULT 1);",
            )
            .unwrap();
        }

        let store = Store::open(&db_path).unwrap();
        assert!(has_column(&store.0, "file_copies", "turn_id").unwrap());
        let has_turn_index: i64 = store
            .0
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = 'file_copies_turn'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(has_turn_index, 1);

        store.create_bot("b1", "Ada", 1).unwrap();
        store.create_bot("b2", "Bo", 1).unwrap();
        let make = |id: &str,
                    path: &str,
                    who: &'static str,
                    earlier: Option<&[u8]>,
                    turn: Option<&str>| {
            Kept {
                id: id.into(),
                conversation: "c1".into(),
                path: path.into(),
                earlier: earlier.map(|b| b.to_vec()),
                after: Some("sum".into()),
                who,
                at: 10,
                change: None,
                copies: 1,
                turn_id: turn.map(str::to_owned),
                state: CopyState::Done,
                bot: None,
                undone: false,
            }
        };
        // a.txt edited twice in t1; b.txt created then edited in t1.
        store
            .keep(
                Owner::Bot("b1"),
                &make("k1", "/w/a.txt", "bot", Some(b"v0"), Some("t1")),
            )
            .unwrap();
        store
            .keep(
                Owner::Bot("b1"),
                &make("k2", "/w/b.txt", "bot", None, Some("t1")),
            )
            .unwrap();
        store
            .keep(
                Owner::Bot("b1"),
                &make("k2b", "/w/b.txt", "bot", Some(b"b1"), Some("t1")),
            )
            .unwrap();
        store
            .keep(
                Owner::Bot("b1"),
                &make("k1b", "/w/a.txt", "bot", Some(b"v1"), Some("t1")),
            )
            .unwrap();
        // User version with the same turn_id must be excluded from turn_copies.
        store
            .keep(
                Owner::Bot("b1"),
                &make("k-user", "/w/a.txt", "user", Some(b"u"), Some("t1")),
            )
            .unwrap();
        store
            .keep(
                Owner::Bot("b1"),
                &make("k3", "/w/c.txt", "bot", Some(b"old"), Some("t2")),
            )
            .unwrap();
        store
            .keep(
                Owner::Bot("b2"),
                &make("k4", "/w/a.txt", "bot", Some(b"old"), Some("t1")),
            )
            .unwrap();

        let t1 = store.turn_copies("b1", "t1").unwrap();
        assert_eq!(
            t1.iter().map(|k| k.id.as_str()).collect::<Vec<_>>(),
            ["k1", "k2", "k2b", "k1b"]
        );
        assert!(t1.iter().all(|k| k.turn_id.as_deref() == Some("t1")));

        assert_eq!(store.set_turn_undone("b1", "t1", 99).unwrap(), 4);
        assert_eq!(store.set_turn_undone("b1", "t1", 100).unwrap(), 0);
        assert!(
            store
                .turn_copies("b1", "t1")
                .unwrap()
                .iter()
                .all(|k| k.undone)
        );
        // untold() emits exactly one notice per distinct path using the earliest touch's `created` flag.
        assert_eq!(
            store.untold("b1").unwrap(),
            vec![
                ("k1".into(), "/w/a.txt".into(), false),
                ("k2".into(), "/w/b.txt".into(), true),
            ]
        );
        // Other turns and other bots stay untouched.
        assert!(!store.turn_copies("b1", "t2").unwrap()[0].undone);
        assert!(!store.turn_copies("b2", "t1").unwrap()[0].undone);

        // Deleting b1 cascades its file_copies rows while leaving b2's intact.
        store.delete_bot("b1").unwrap();
        assert!(store.turn_copies("b1", "t1").unwrap().is_empty());
        assert!(store.turn_copies("b1", "t2").unwrap().is_empty());
        assert_eq!(store.turn_copies("b2", "t1").unwrap().len(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn conversation_drafts_crud_empty_delete_and_cascade() {
        let dir = std::env::temp_dir().join(format!("appd-store-drafts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open(&dir.join("app.db")).unwrap();

        store.create_bot("a", "Ada", 1).unwrap();
        store.create_bot("b", "Bo", 1).unwrap();
        let c1 = store.current_conversation("a").unwrap();
        let c2 = store.new_conversation_ephemeral("a", 2, false).unwrap().id;
        let cb = store.current_conversation("b").unwrap();

        // Initially absent, and deleting a missing draft returns false.
        assert_eq!(store.draft(&c1).unwrap(), None);
        assert!(!store.delete_draft(&c1).unwrap());

        // Insert and update per conversation without clobbering sibling conversations.
        store.set_draft("a", &c1, "first draft", 100).unwrap();
        store.set_draft("a", &c2, "second draft", 200).unwrap();
        store.set_draft("b", &cb, "other bot draft", 300).unwrap();
        assert_eq!(store.draft(&c1).unwrap(), Some(("first draft".into(), 100)));
        assert_eq!(
            store.draft(&c2).unwrap(),
            Some(("second draft".into(), 200))
        );

        store.set_draft("a", &c1, "updated draft", 150).unwrap();
        assert_eq!(
            store.draft(&c1).unwrap(),
            Some(("updated draft".into(), 150))
        );

        // Empty text deletes the row cleanly.
        store.set_draft("a", &c1, "", 160).unwrap();
        assert_eq!(store.draft(&c1).unwrap(), None);
        assert!(!store.delete_draft(&c1).unwrap());

        // Explicit delete returns true once, then false.
        assert!(store.delete_draft(&c2).unwrap());
        assert!(!store.delete_draft(&c2).unwrap());
        assert_eq!(store.draft(&c2).unwrap(), None);

        // Re-populate `a` and verify `delete_bot` cascades only `a`'s drafts.
        store.set_draft("a", &c1, "temp", 400).unwrap();
        store.delete_bot("a").unwrap();
        assert_eq!(store.draft(&c1).unwrap(), None);
        assert_eq!(
            store.draft(&cb).unwrap(),
            Some(("other bot draft".into(), 300))
        );

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn mail_askers_bounds_cycles_and_deep_chains() {
        let dir = std::env::temp_dir().join(format!(
            "appd-store-mail-askers-bound-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open(&dir.join("app.db")).unwrap();
        for id in ["a", "b"] {
            store.create_bot(id, id, 1).unwrap();
        }

        // Synthetic 2-node parent cycle terminates cleanly at the 32-hop CTE bound.
        let m1 = store
            .put_mail(NewMail {
                from: "a",
                to: "b",
                text: "one",
                state: "working",
                at: 1,
                ..Default::default()
            })
            .unwrap();
        let m2 = store
            .put_mail(NewMail {
                from: "b",
                to: "a",
                text: "two",
                state: "working",
                at: 2,
                parent: Some(m1),
                ..Default::default()
            })
            .unwrap();
        store
            .0
            .execute(
                "UPDATE mail SET parent = ?1 WHERE seq = ?2",
                params![m2, m1],
            )
            .unwrap();
        let cyclic = store.mail_askers(m2).unwrap();
        assert_eq!(cyclic.len(), 32);
        assert_eq!(&cyclic[..4], ["b", "a", "b", "a"]);

        // Deep chain (>32) terminates cleanly at 32 rows, nearest first.
        let mut prev = None;
        for i in 0..40 {
            let (from, to) = if i % 2 == 0 { ("a", "b") } else { ("b", "a") };
            let seq = store
                .put_mail(NewMail {
                    from,
                    to,
                    text: "hop",
                    state: "working",
                    at: i as u64 + 10,
                    parent: prev,
                    ..Default::default()
                })
                .unwrap();
            prev = Some(seq);
        }
        let deep = store.mail_askers(prev.unwrap()).unwrap();
        assert_eq!(deep.len(), 32);
        assert_eq!(deep[0], "b");
        assert_eq!(deep[1], "a");

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn notification_policy_migrates_v3_table_without_snooze_column_and_persists_snooze() {
        let dir = std::env::temp_dir().join(format!(
            "appd-store-notify-snooze-migrate-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("app.db");

        // Simulate an existing schema-v3 database created before `snooze_until_ms` existed.
        drop(Store::open(&path).unwrap());
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "DROP TABLE notification_prefs;
                 CREATE TABLE notification_prefs(id INTEGER PRIMARY KEY CHECK (id = 1), level TEXT NOT NULL, quiet_start TEXT NOT NULL, quiet_end TEXT NOT NULL);
                 INSERT INTO notification_prefs(id, level, quiet_start, quiet_end) VALUES (1, 'briefs_and_approvals', '21:30', '07:15');",
            )
            .unwrap();
        }

        let store = Store::open(&path).unwrap();
        assert!(has_column(&store.0, "notification_prefs", "snooze_until_ms").unwrap());
        let loaded = store.notification_policy().unwrap();
        assert_eq!(
            loaded,
            crate::notify::Policy {
                level: crate::notify::NotificationLevel::BriefsAndApprovals,
                quiet_start: "21:30".to_owned(),
                quiet_end: "07:15".to_owned(),
                snooze_until_ms: 0,
                done: crate::notify::TellDone::Long,
            }
        );

        let updated = crate::notify::Policy {
            level: crate::notify::NotificationLevel::Silent,
            quiet_start: String::new(),
            quiet_end: String::new(),
            snooze_until_ms: 1_765_432_100_000,
            done: crate::notify::TellDone::Never,
        };
        store.set_notification_policy(&updated).unwrap();
        assert_eq!(store.notification_policy().unwrap(), updated);

        // Re-opening is idempotent and preserves `snooze_until_ms`.
        drop(store);
        let reopened = Store::open(&path).unwrap();
        assert_eq!(reopened.notification_policy().unwrap(), updated);

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn browser_profile_migrates_existing_bots_and_persists_across_reopen() {
        let dir =
            std::env::temp_dir().join(format!("appd-store-browser-profile-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("app.db");

        let store = Store::open(&db_path).unwrap();
        store.create_bot("b1", "Ada", 1).unwrap();
        assert_eq!(store.browser_profile("b1").unwrap(), "default");

        // Simulate a v2 database created before `browser_profile` existed on `bots`.
        store
            .0
            .execute_batch("ALTER TABLE bots DROP COLUMN browser_profile")
            .unwrap();
        drop(store);

        let migrated = Store::open(&db_path).unwrap();
        assert_eq!(migrated.browser_profile("b1").unwrap(), "default");
        migrated.set_browser_profile("b1", "work").unwrap();
        assert_eq!(migrated.browser_profile("b1").unwrap(), "work");
        drop(migrated);

        let reopened = Store::open(&db_path).unwrap();
        assert_eq!(reopened.browser_profile("b1").unwrap(), "work");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_server_saved_before_a_model_was_kept_with_it_is_migrated_and_takes_one() {
        let dir =
            std::env::temp_dir().join(format!("appd-store-provider-model-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("app.db");

        let store = Store::open(&db_path).unwrap();
        store
            .0
            .execute_batch(
                "ALTER TABLE providers DROP COLUMN model;
                 INSERT INTO providers (id, url, key) VALUES (1, 'https://a.example/v1', '')",
            )
            .unwrap();
        drop(store);

        let migrated = Store::open(&db_path).unwrap();
        assert_eq!(migrated.provider_model().unwrap(), None);
        migrated.set_provider_model(Some("m")).unwrap();
        drop(migrated);
        let reopened = Store::open(&db_path).unwrap();
        assert_eq!(reopened.provider_model().unwrap(), Some("m".into()));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn outbox_list_retry_dismiss_and_readonly_memory_sync() {
        let dir =
            std::env::temp_dir().join(format!("appd-store-outbox-rpc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("app.db");

        let store = Store::open(&db_path).unwrap();
        store.create_bot("b1", "Ada", 1).unwrap();
        store.create_bot("b2", "Grace", 2).unwrap();

        let id1 = store
            .enqueue_outbox("b1", "r1", "telegram", "c1", "msg1", 100)
            .unwrap();
        let id2 = store
            .enqueue_outbox("b2", "r2", "discord", "c2", "msg2", 200)
            .unwrap();
        store.dead_letter_outbox(id1, "http 500").unwrap();

        assert_eq!(store.list_outbox(None, false).unwrap().len(), 2);
        let dead = store.list_outbox(None, true).unwrap();
        assert_eq!(dead.len(), 1);
        assert_eq!(dead[0].id, id1);
        assert_eq!(dead[0].bot, "b1");
        assert_eq!(dead[0].last_error, "http 500");
        assert!(dead[0].dead_lettered);
        assert_eq!(store.list_outbox(Some("b2"), true).unwrap().len(), 0);
        assert_eq!(store.list_outbox(Some("b2"), false).unwrap().len(), 1);

        // Active (non-dead-lettered) entry cannot be dismissed.
        assert_eq!(
            store.dismiss_outbox(id2).unwrap(),
            DismissOutbox::NotDeadLettered
        );
        assert_eq!(
            store.dismiss_outbox(999_999).unwrap(),
            DismissOutbox::NotFound
        );

        // A dead-lettered entry is given one more try, and stays listed until that is over.
        assert!(store.retry_outbox(id1).unwrap());
        assert!(!store.retry_outbox(999_999).unwrap());
        let retried = store.outbox_row(id1).unwrap().unwrap();
        assert!(!retried.dead_lettered);
        assert!(retried.asked_again());
        assert_eq!(store.undelivered().unwrap(), std::slice::from_ref(&retried));
        assert_eq!(retried.next_retry_ms, 0);

        // Dead-letter again and dismiss cleanly.
        store.dead_letter_outbox(id1, "still down").unwrap();
        assert_eq!(store.dismiss_outbox(id1).unwrap(), DismissOutbox::Deleted);
        assert!(store.outbox_row(id1).unwrap().is_none());

        // That a try may have arrived outlives a later error, until the chat app took the piece.
        let long = store
            .enqueue_outbox("b1", "r1", "telegram", "c1", "long", 300)
            .unwrap();
        let fails = |error: &str| {
            let class = FailClass::Transient;
            store
                .record_outbox_failure(long, error, 300, class, Some(1), 0)
                .unwrap();
            store.outbox_row(long).unwrap().unwrap().unsure
        };
        assert!(!fails("no connection: refused"));
        assert!(fails("no answer: timeout: global"));
        assert!(fails("no connection: refused"));
        store.dead_letter_outbox(long, "still down").unwrap();
        store.retry_outbox(long).unwrap();
        assert!(fails("refused (500 Internal Server Error)"));
        store.outbox_pieces_sent(long, 1).unwrap();
        assert!(!fails("no connection: refused"));
        store.delete_outbox(long).unwrap();

        // A note that a file was not sent waits while the file is tried again, and goes with it.
        let delivery = NewDelivery {
            bot: "b1",
            routine_id: "",
            kind: "telegram",
            chat: "c1",
            reply_to: None,
            text: "",
            file: None,
            conversation: None,
            note_of: None,
        };
        let (file, _) = store.deliver(&delivery, 300).unwrap();
        store.dead_letter_outbox(file, "no connection").unwrap();
        let (note, _) = store
            .deliver(
                &NewDelivery {
                    text: "it was not sent",
                    note_of: Some(file),
                    ..delivery
                },
                300,
            )
            .unwrap();
        let due = |store: &Store| -> Vec<i64> {
            let rows = store.due_outbox(400, 10).unwrap();
            (rows.iter())
                .filter(|r| r.bot == "b1")
                .map(|r| r.id)
                .collect()
        };
        assert_eq!(due(&store), [note]);
        store.retry_outbox(file).unwrap();
        assert_eq!(due(&store), [file]);
        let others = HashSet::from([file, id2]);
        assert_eq!(store.next_outbox_due(&others).unwrap(), None);
        store.delete_outbox(file).unwrap();
        assert!(store.outbox_row(note).unwrap().is_none());

        // Single-transaction memory sync + read-only WAL query.
        store
            .apply_memory_sync(
                &[
                    (
                        OwnedOwner::Bot("b1".into()),
                        "alpha.md".into(),
                        "quantum telemetry note".into(),
                        1_000,
                    ),
                    (
                        OwnedOwner::Bot("b1".into()),
                        "beta.md".into(),
                        "obsolete entry".into(),
                        1_001,
                    ),
                ],
                &[],
            )
            .unwrap();
        let ro = Store::open_readonly(&db_path).unwrap();
        let hits = ro.search_memory(Some("b1"), None, "quantum", 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].name, "alpha.md");

        store
            .apply_memory_sync(&[], &[(OwnedOwner::Bot("b1".into()), "beta.md".into())])
            .unwrap();
        assert_eq!(ro.indexed_memory(Owner::Bot("b1")).unwrap().len(), 1);

        drop(ro);
        drop(store);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A note of about 6000 characters: five sections of filler about the office, then one about quokkas.
    fn long_note(last: &str) -> String {
        let mut text = String::new();
        for n in 0..5 {
            text.push_str(&format!("# Office {n}\n\n"));
            for i in 0..14 {
                text.push_str(&format!(
                    "Desk {n}-{i} has a monitor, a keyboard and a lamp; the cleaners check desk {n}-{i} on Friday.\n\n"
                ));
            }
        }
        text.push_str(last);
        text
    }

    const QUOKKA_SECTION: &str = "# Quokkas\n\nQuokka vaccination schedule: every quokka gets its vaccine in spring, and the quokka keeper records each vaccination in the quokka ledger.";

    fn vector_rows(store: &Store, name: &str) -> i64 {
        count(store, "memory_vectors", "name", name)
    }

    #[test]
    fn a_database_of_one_vector_per_note_is_moved_and_long_notes_are_embedded_again() {
        let dir = std::env::temp_dir().join(format!("appd-store-unchunked-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("app.db");
        let long = long_note(QUOKKA_SECTION);
        {
            let store = Store::open(&path).unwrap();
            store.create_bot("a", "Ada", 1).unwrap();
            store
                .upsert_memory(Owner::Bot("a"), "short.md", "Desks.", 10)
                .unwrap();
            store
                .upsert_memory(Owner::Bot("a"), "long.md", &long, 10)
                .unwrap();
            // Make it the old shape: one vector per note, keyed without `chunk`.
            store
                .0
                .execute_batch(
                    "DELETE FROM memory_vectors WHERE chunk > 0; \
                     DROP INDEX memory_vectors_bot; DROP INDEX memory_vectors_project; \
                     ALTER TABLE memory_vectors RENAME TO new_vectors; \
                     CREATE TABLE memory_vectors(owner_key TEXT NOT NULL, bot TEXT REFERENCES bots(id) ON DELETE CASCADE, project TEXT REFERENCES projects(id) ON DELETE CASCADE, name TEXT NOT NULL, content_hash TEXT NOT NULL, dims INTEGER NOT NULL, embedding BLOB NOT NULL, PRIMARY KEY(owner_key, name)); \
                     INSERT INTO memory_vectors SELECT owner_key, bot, project, name, content_hash, dims, embedding FROM new_vectors; \
                     DROP TABLE new_vectors; \
                     CREATE INDEX memory_vectors_bot ON memory_vectors(bot); \
                     CREATE INDEX memory_vectors_project ON memory_vectors(project);",
                )
                .unwrap();
        }
        let store = Store::open(&path).unwrap();
        assert_eq!(vector_rows(&store, "short.md"), 1);
        assert!(vector_rows(&store, "long.md") >= 5);
        let hits = store
            .search_memory(Some("a"), None, "quokka vaccinaton schedul", 10)
            .unwrap();
        assert_eq!(hits.len(), 1, "{hits:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn bot_extra_folders_round_trip_validates_caps_and_cascades_on_delete() {
        let dir =
            std::env::temp_dir().join(format!("appd-store-extra-folders-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open(&dir.join("app.db")).unwrap();
        assert!(BOT_TABLES.contains(&"bot_extra_folders"));
        store.create_bot("b1", "Ada", 1).unwrap();
        store.create_bot("b2", "Grace", 2).unwrap();

        assert!(store.extra_folders("b1").unwrap().is_empty());

        let folders = vec![
            crate::limit::ExtraFolder::read_only("/Users/alice/docs"),
            crate::limit::ExtraFolder {
                path: std::path::PathBuf::from("/Users/alice/workspace"),
                read_only: false,
            },
        ];
        store.set_extra_folders("b1", &folders).unwrap();
        assert_eq!(store.extra_folders("b1").unwrap(), folders);

        store
            .set_extra_folders(
                "b2",
                &[crate::limit::ExtraFolder::read_only("/Users/alice/other")],
            )
            .unwrap();

        // Forbidden paths are rejected without mutating existing rows.
        for bad in [
            "~/.ssh",
            "/Users/alice/.ssh",
            "/Users/alice/.aws",
            "/",
            "/Users/alice",
        ] {
            assert!(
                store
                    .set_extra_folders("b1", &[crate::limit::ExtraFolder::read_only(bad)])
                    .is_err(),
                "expected `{bad}` to be rejected"
            );
        }
        assert_eq!(store.extra_folders("b1").unwrap(), folders);

        // Exceeding MAX_EXTRA_FOLDERS is rejected.
        let too_many: Vec<_> = (0..=crate::limit::MAX_EXTRA_FOLDERS)
            .map(|i| crate::limit::ExtraFolder::read_only(format!("/Users/alice/dir-{i}")))
            .collect();
        assert!(store.set_extra_folders("b1", &too_many).is_err());
        assert_eq!(store.extra_folders("b1").unwrap(), folders);

        // Replacing with an empty list clears the bot's extra folders.
        store.set_extra_folders("b1", &[]).unwrap();
        assert!(store.extra_folders("b1").unwrap().is_empty());

        // Re-populate and verify `delete_bot` cascades cleanly without touching other bots.
        store.set_extra_folders("b1", &folders).unwrap();
        store.delete_bot("b1").unwrap();
        assert_eq!(count(&store, "bot_extra_folders", "bot", "b1"), 0);
        assert_eq!(count(&store, "bot_extra_folders", "bot", "b2"), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
