//! What one window shows, and how it follows the service (PROTOCOL.md, "Window ⇄ service").
//!
//! `State` holds no socket and no clock. A line from the service goes into [`State::line`], which
//! updates the state and returns the lines to send next; the person's wishes are the intent methods
//! (`open`, `send`, `stop`, `new_conversation`), which return the lines to send as well. Whoever
//! owns the [`Bridge`](crate::bridge::Bridge) sends them. Each request gets an id here, and a reply
//! is matched to what it was asked for by that id, never by order.

use crate::attach::Transfer;
use crate::attention::{AttentionItem, changes_attention};
use crate::chat::{self, Entry, Item, Question, Row};
use crate::conversations::Conversation;
use crate::resource::{Failure, Pages, Resource};
use serde::Deserialize;
use serde::de::{DeserializeOwned, Deserializer, SeqAccess, Visitor};
use serde_json::value::RawValue;
use serde_json::{Map, Value, json};
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::fmt;

/// The protocol the window speaks.
const PROTOCOL: u64 = 1;
/// How many of a conversation's newest entries `open_bot` is asked for.
const PAGE: usize = 2000;
/// The version compiled into this window (`Cargo.toml`).
pub const WINDOW_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Whether the window and the service report different non-empty versions (matches `window/ui/src/version.ts`).
pub fn version_mismatch(window: Option<&str>, service: Option<&str>) -> bool {
    let win = window.map(str::trim).unwrap_or("");
    let svc = service.map(str::trim).unwrap_or("");
    !win.is_empty() && !svc.is_empty() && win != svc
}

/// A short notice shown when the window and the service are not on the same version.
pub fn mismatch_message(window: &str, service: &str) -> String {
    let win = window.trim();
    let svc = service.trim();
    format!(
        "This window ({win}) and the service ({svc}) are on different versions. Restart Bate so they match."
    )
}

/// The models and thinking levels of an installed agent, and which of each it is on.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default)]
pub struct AgentModels {
    pub models: Vec<proto::Choice>,
    pub model: String,
    pub efforts: Vec<proto::Choice>,
    pub effort: String,
}

impl Bot {
    /// What the bot's installed agent offers, once it has said.
    pub fn offered(&self) -> Option<&AgentModels> {
        (self.agent_models.as_ref()).filter(|offered| !offered.models.is_empty())
    }

    /// The model the bot is on: the one chosen for it, else the agent's own (empty: the app's
    /// default).
    pub fn chosen_model(&self) -> &str {
        let agent = self.offered().map(|offered| offered.model.as_str());
        self.model.as_deref().or(agent).unwrap_or_default()
    }

    pub fn chosen_effort(&self) -> &str {
        let agent = self.offered().map(|offered| offered.effort.as_str());
        self.effort.as_deref().or(agent).unwrap_or_default()
    }
}

/// A bot as the service lists it (`Bot` in PROTOCOL.md). Fields the service leaves out are empty;
/// fields this version does not know are ignored.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Bot {
    pub id: String,
    pub name: String,
    pub created_at: i64,
    pub running: bool,
    pub busy: bool,
    /// A question of it is open: it waits for the person.
    pub waiting: bool,
    pub paused: bool,
    pub whole_disk: bool,
    /// Extra host folders mounted into a sandboxed bot's folder limit (`Some` whenever the
    /// service reports `extraFolders`, including `Some(vec![])`).
    pub extra_folders: Option<Vec<ExtraFolder>>,
    /// The hosts its commands may reach; `None`: any.
    pub network: Option<Vec<String>>,
    pub agent: Option<Vec<String>>,
    /// The bot's named browser profile (`default`, `work`, `personal`, `dev`, or a custom slug).
    pub browser_profile: Option<String>,
    pub browser_taken: bool,
    pub recording: bool,
    /// An action of the bot waits for the browser the person has.
    pub browser_waiting: bool,
    /// The browser the person has, or records in, has closed.
    pub browser_closed: bool,
    /// The conversation whose turn uses the bot's browser.
    pub browser_use: Option<String>,
    pub instructions: String,
    /// What it does, as the person wrote it for the other bots.
    pub about: String,
    pub step_limit: u32,
    pub web_search: bool,
    /// `off`, `own`, `model` or `bot`.
    pub check: String,
    pub check_model: String,
    pub check_bot: String,
    pub check_broken: Option<String>,
    pub avatar: String,
    /// `#rrggbb`; empty: none.
    pub color: String,
    pub model: Option<String>,
    pub effort: Option<String>,
    /// What the bot's installed agent says it offers.
    pub agent_models: Option<AgentModels>,
    pub fallback_model: Option<String>,
    pub fast_model: Option<String>,
    pub auto_route_fast: bool,
    pub provider_id: Option<String>,
    /// `tools`, `images`: what the bot's model was found not to take.
    pub model_lacks: Vec<String>,
    pub project: Option<BotProject>,
}

/// An extra host folder mounted into a sandboxed bot's folder limit (`Bot.extraFolders`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize, serde::Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ExtraFolder {
    pub path: String,
    #[serde(default = "default_extra_folder_read_only")]
    pub read_only: bool,
    /// Entry names the limit keeps unwritable or unreadable inside this folder. Reported by the
    /// service only; never sent back.
    #[serde(skip_serializing)]
    pub protected: Vec<String>,
}

fn default_extra_folder_read_only() -> bool {
    true
}

/// The project a bot is in.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default)]
pub struct BotProject {
    pub id: String,
    pub name: String,
}

/// A project as the service lists it (`Project` in `types.ts`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Project {
    pub id: String,
    pub name: String,
    pub folder: String,
    /// The ids of the bots in it.
    pub bots: Vec<String>,
    pub lead: Option<String>,
    pub instructions: Option<String>,
    pub hosts: Option<Vec<String>>,
    pub connector: Option<ProjectConnector>,
    pub workplace: Option<String>,
    pub connector_error: Option<String>,
}

/// The program a project runs once for all its bots.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default)]
pub struct ProjectConnector {
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
}

/// Whether the service has taken this window's `hello`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Connection {
    /// No service has said `hello` yet, or its `hello` waits for its reply. Nothing is sent but `hello`.
    Connecting,
    /// The service took the `hello`; the window may ask.
    Connected,
}

/// The conversation the person has open. `conversation` is `None` until the service says which one
/// it is: a bot is opened at its current one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Open {
    pub bot: String,
    pub conversation: Option<String>,
}

#[derive(Debug)]
pub struct State {
    pub connection: Connection,
    /// The version the service reported in its `hello` frame; `None` if absent or blank.
    pub service_version: Option<String>,
    pub projects: Vec<Project>,
    pub bots: Vec<Bot>,
    /// Both lists, of bots and of projects, have come since the last `hello`: until then the
    /// sidebar's order may still change.
    pub listed: bool,
    pub open: Option<Open>,
    /// What the open conversation shows, as `chat` makes it from the transcript.
    pub items: Vec<Item>,
    /// Changes whenever `items` does, so that what is made from them is made again only then.
    pub revision: u64,
    /// How full the model is, as the newest `context` entry of the open conversation says; none
    /// until the engine has said.
    pub context: Option<chat::Fullness>,
    /// The open bot's conversations, as `list_conversations` gave them.
    pub conversations: Vec<Conversation>,
    /// The open conversation has a turn that runs.
    pub running: bool,
    /// Older entries than `items` come from exist.
    pub more: bool,
    /// The number of the oldest entry that `items` were made from; none until the history has come.
    pub oldest: Option<i64>,
    /// The page before `oldest` is asked for and has not come.
    pub paging: bool,
    /// Entries of the pages read that change items of an older page, kept for when it is read.
    late: Vec<Row>,
    /// The bots whose turn ended while their conversation was not open: a reply not yet seen.
    pub unread: HashSet<String>,
    /// The open conversation's history has come: until then an empty `items` is not "nothing said".
    pub loaded: bool,
    /// The words of the last request the service refused, or of the last answer that made no sense;
    /// cleared by a new `hello` and by `open`.
    pub error: Option<String>,
    /// The questions of the open conversation that wait for the person, oldest first.
    pub questions: Vec<Question>,
    /// The prompts the service holds for the open conversation until the bot is free, in the order
    /// they go.
    pub queue: Vec<Queued>,
    /// Whether the open bot's queue is paused after an `abort` until resumed (`resume_queue`).
    pub queue_paused: bool,
    /// Last unsent draft fetched from the service for the open conversation (`open_bot` / `get_draft`).
    pub draft: Option<String>,
    /// Monotonic counter bumped whenever the service delivers a draft for the open conversation.
    pub draft_synced: u64,
    /// Latest read-only context breakdown (`context_report`) for the open conversation.
    pub context_report: Option<ContextReport>,
    /// True while a `context_report` request is in flight.
    pub context_report_loading: bool,
    /// Error from the latest `context_report` request (shown inside the inspector, not the banner).
    pub context_report_error: Option<String>,
    /// The conversations that are not idle, as the service last listed them; `None` until it has.
    pub attention: Option<Vec<AttentionItem>>,
    /// The models the service offers; empty until it has said, or when it offers none.
    pub models: Vec<String>,
    /// Why the list of models could not be read; cleared when it can.
    pub models_error: Option<String>,
    /// Where the last export of the open conversation went.
    pub saved: Option<String>,
    /// Addresses the service gave for the browser (a sign-in's), not opened yet: the window opens
    /// them and empties this.
    pub links: Vec<String>,
    /// The open conversation was compacted just now, and nothing has been sent since.
    pub compacted: bool,
    /// Words the message box starts with, in a conversation just opened. The window takes them once.
    pub compose: Option<String>,
    /// The bot and conversation a fork made, to be opened. The window takes it once.
    pub forked: Option<(String, String)>,
    /// The new conversation that was asked for last is made, and open.
    pub made: bool,
    /// What the message box of each conversation was last known to hold.
    drafts: HashMap<Place, Draft>,
    /// The drafts the service may not have: they go to it as soon as it is there again.
    unsaved: BTreeSet<Place>,
    /// The messages the service refused, or that a lost connection took with it: each goes back into
    /// the message box of its conversation once that is open (`take_returned`).
    returned: Vec<Unsent>,
    /// The messages that no reply came for before the connection was lost: whether one is in, its
    /// conversation says when it is read again.
    lost: Vec<Unsent>,
    /// The messages of the open conversation that were sent and are not in it yet, in the order
    /// they went.
    pub sending: Vec<Sending>,
    /// Changes whenever `sending` does, as `revision` does for `items`.
    pub sending_revision: u64,
    /// The files the person attached for the next message, in the order they were added.
    pub files: Vec<Attachment>,

    /// Conversations that were open before, the last left first: one that is opened again shows
    /// at once what it showed, while the service says how it is now.
    kept: VecDeque<Kept>,
    /// The bots whose conversations the sidebar lists, beside the open one's when it is among them.
    pub unfolded: BTreeSet<String>,
    /// The conversations of the bots that were open or are `unfolded`, as they were last listed.
    listed_of: HashMap<String, Vec<Conversation>>,
    bots_came: bool,
    projects_came: bool,
    next_id: u64,
    /// What each request that has no reply yet was for.
    asked: HashMap<u64, Asked>,
    /// The newest request of each kind that may be asked again: an older one's reply is dropped.
    latest: HashMap<Slot, u64>,
    /// The `open_bot` of `latest` has no reply yet.
    opening: bool,
    /// Entries that came while it waited, of the open bot, with their conversation.
    live: Vec<(String, Row)>,
    /// The questions the person has answered and the service has not yet closed, with whether the
    /// answer allows: one answer for each, a second would be refused.
    answering: HashMap<String, bool>,
    /// The models were asked for once: the service says when they change.
    models_asked: bool,
    /// Files read and waiting for their turn to go, and the one that goes: one at a time, as the
    /// service takes only a few at once from a window.
    transfers: VecDeque<Transfer>,
    next_file: u64,
    /// What the screens of settings and add-ons keep of the service.
    pub pages: Pages,
}

#[derive(Debug)]
enum Asked {
    Hello,
    Bots,
    Projects,
    Conversations {
        bot: String,
    },
    Open,
    /// `open_bot` with `before`: the page of entries older than the one numbered `before`.
    Older {
        conversation: String,
        before: i64,
    },
    /// `new_conversation`, asked in `conversation`.
    NewConversation {
        bot: String,
        conversation: Option<String>,
    },
    Queue {
        bot: String,
        conversation: String,
    },
    ContextReport {
        bot: String,
        conversation: Option<String>,
    },
    Draft {
        bot: String,
        conversation: Option<String>,
    },
    ResumeQueue {
        bot: String,
    },
    Attention,
    Answer {
        question: String,
    },
    /// `rewind`: the conversation goes back to a message, and `follow` is what is done when it has.
    Rewind {
        follow: Follow,
    },
    /// The message sent after a rewind.
    Prompt(Unsent),
    /// `rewind` with `fork`, of a message of `conversation`: the one it makes is opened, with `text`
    /// in the box.
    Fork {
        bot: String,
        conversation: Option<String>,
        text: String,
    },
    Compact,
    Export {
        bot: String,
        conversation: String,
    },
    Models,
    /// A part of the file the window calls `id`.
    Attach {
        id: u64,
    },
    /// The picture that is taken for the file the window calls `id`.
    Picture {
        id: u64,
    },
    /// A resource a screen keeps (`State::watch`, `State::read_now`).
    Fetch {
        key: String,
    },
    /// A change a screen made (`State::run`); `then` are the resources to read again after it.
    /// `opens`: the reply's `url` is an address for the browser (`State::sign_in`).
    Run {
        key: String,
        then: Vec<String>,
        opens: bool,
    },
    /// `prompt`, `steer`: a message of `sending` or `queue`. Its words go back to the person if
    /// the service refuses it.
    Send(Unsent),
    /// `abort` and the like: nothing to do with the reply but keep a refusal.
    Other,
    /// `set_draft`, for the text in `drafts`.
    SaveDraft(Place),
    /// `mark_seen`: like `SaveDraft`, a refusal says nothing in the window's banner.
    Quiet,
}

/// The requests whose reply replaces what the last one gave.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Slot {
    Bots,
    Projects,
    /// Of one bot: the sidebar lists those of several.
    Conversations(String),
    Open,
    Queue,
    ContextReport,
    Draft,
    Attention,
    Models,
}

impl Asked {
    fn slot(&self) -> Option<Slot> {
        match self {
            Asked::Bots => Some(Slot::Bots),
            Asked::Projects => Some(Slot::Projects),
            Asked::Conversations { bot } => Some(Slot::Conversations(bot.clone())),
            Asked::Open => Some(Slot::Open),
            Asked::Queue { .. } => Some(Slot::Queue),
            Asked::ContextReport { .. } => Some(Slot::ContextReport),
            Asked::Draft { .. } => Some(Slot::Draft),
            Asked::Attention => Some(Slot::Attention),
            Asked::Models => Some(Slot::Models),
            Asked::Hello
            | Asked::Older { .. }
            | Asked::NewConversation { .. }
            | Asked::ResumeQueue { .. }
            | Asked::Answer { .. }
            | Asked::Rewind { .. }
            | Asked::Prompt(_)
            | Asked::Fork { .. }
            | Asked::Compact
            | Asked::Export { .. }
            | Asked::Attach { .. }
            | Asked::Picture { .. }
            | Asked::Fetch { .. }
            | Asked::Run { .. }
            | Asked::Send(_)
            | Asked::Other
            | Asked::SaveDraft(_)
            | Asked::Quiet => None,
        }
    }
}

impl Asked {
    /// A change of the conversation that no other is made while it is unanswered (the page's
    /// `once`): going back, forking, compacting.
    fn changes(&self) -> bool {
        matches!(
            self,
            Asked::Rewind { .. } | Asked::Prompt(_) | Asked::Fork { .. } | Asked::Compact
        )
    }
}

/// A message on its way to the service: it is shown in its place, and the entry the service makes
/// of it takes that place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sending {
    /// The request that carries it.
    id: u64,
    /// `None` for a steer, which has none: it is known again by its words.
    pub nonce: Option<String>,
    pub text: String,
}

impl Sending {
    /// The message as an item. Its number is below any entry's, so that it is no entry's.
    pub fn item(&self) -> Item {
        let id = -i64::try_from(self.id).unwrap_or(i64::MAX);
        match &self.nonce {
            Some(nonce) => Item::User(chat::Said {
                id,
                text: self.text.clone(),
                nonce: nonce.clone(),
                own: true,
                ..chat::Said::default()
            }),
            None => Item::Steered {
                id,
                text: self.text.clone(),
            },
        }
    }
}

/// A bot and one of its conversations, or with `None` its current one.
type Place = (String, Option<String>);

/// What a message box holds unsent: read from the service, saved by the window, or empty when it
/// was sent.
#[derive(Debug, Clone, Default)]
struct Draft {
    text: String,
    /// What the service had when it was sent: read again, it is not a draft but old.
    sent: Option<String>,
}

/// A message that goes back into the message box.
#[derive(Debug, PartialEq, Eq)]
pub struct Returned {
    pub text: String,
    /// The nonce of the message it was to replace, which is there still.
    pub instead: Option<String>,
}

/// A message as it can be given back to the person.
#[derive(Debug, Clone)]
struct Unsent {
    /// The request that carried it.
    id: u64,
    bot: String,
    conversation: Option<String>,
    /// `None` for a steer.
    nonce: Option<String>,
    text: String,
    /// The number of the conversation's last item when it was sent, or that of the message it is to
    /// replace.
    after: i64,
    /// While the conversation has yet to go back: the nonce of the message it is to replace.
    instead: Option<String>,
    /// The person wrote it (Edit); otherwise the message is only sent again (Retry).
    edit: bool,
}

impl Unsent {
    fn is_for(&self, bot: &str, conversation: &str) -> bool {
        self.bot == bot && (self.conversation.as_deref()).is_none_or(|c| c == conversation)
    }

    /// Whether the message it is to replace is still in the conversation. `unread`: where what is
    /// read begins, if there is more before it. Going back takes away a message and all after it,
    /// so with only newer ones read it is there.
    fn replaced_is_in(&self, items: &[Item], unread: Option<i64>) -> bool {
        self.instead.as_ref().is_some_and(|entry| {
            unread.is_some_and(|first| first > self.after)
                || (items.iter())
                    .any(|item| matches!(item, Item::User(said) if said.nonce == *entry))
        })
    }

    /// Whether the conversation, as it was just read, has it.
    fn is_in(&self, items: &[Item], queue: &[Queued]) -> bool {
        if let Some(nonce) = &self.nonce {
            return queue.iter().any(|q| q.nonce == *nonce)
                || (items.iter().rev())
                    .any(|item| matches!(item, Item::User(said) if said.nonce == *nonce));
        }
        // A steer that its turn did not take waits in the queue, and is then a message.
        let same = |text: &str| text.trim() == self.text.trim();
        queue.iter().any(|q| same(&q.text))
            || (items.iter().rev())
                .take_while(|item| item.id() > self.after)
                .any(|item| match item {
                    Item::Steered { text, .. } => same(text),
                    Item::User(said) => same(&said.text),
                    _ => false,
                })
    }
}

/// How many conversations that were open are kept.
const KEPT: usize = 8;

/// What a conversation showed when it was left.
#[derive(Debug)]
struct Kept {
    bot: String,
    conversation: String,
    /// It was the bot's current one: what `open_bot` gives when no conversation is named.
    current: bool,
    items: Vec<Item>,
    context: Option<chat::Fullness>,
    more: bool,
    oldest: Option<i64>,
    late: Vec<Row>,
}

/// What is sent when a `rewind` has gone through: the message that goes in its place.
#[derive(Debug)]
struct Follow {
    /// `prompt`, or `steer` to put the words into the turn that runs.
    command: &'static str,
    fields: Value,
    message: Unsent,
}

/// A file the person attached: it is sent to the service, which says where it put it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    pub id: u64,
    pub name: String,
    /// Where the service put it; `None` while it goes.
    pub path: Option<String>,
    /// Why it did not go.
    pub error: Option<String>,
}

/// A prompt the service holds until the bot is free.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Queued {
    pub nonce: String,
    pub text: String,
    #[serde(default)]
    pub mode: Option<String>,
}

/// One aggregate category in a `context_report` breakdown.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextSegment {
    pub kind: String,
    #[serde(default)]
    pub bytes: u64,
    #[serde(default)]
    pub tokens: u64,
}

/// Read-only context window breakdown returned by `context_report`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextReport {
    #[serde(default)]
    pub segments: Vec<ContextSegment>,
    #[serde(default)]
    pub total_tokens: u64,
    #[serde(default)]
    pub context_limit: u64,
    #[serde(default)]
    pub output_reservation: u64,
    #[serde(default)]
    pub input_room: u64,
    #[serde(default)]
    pub compaction_threshold: u64,
    #[serde(default)]
    pub auto_compaction_pending: bool,
    #[serde(default)]
    pub bytes_per_token: f64,
}

/// File format for `export_chat`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExportFormat {
    #[default]
    Markdown,
    Json,
}

impl ExportFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            ExportFormat::Markdown => "markdown",
            ExportFormat::Json => "json",
        }
    }
}

/// Options sent with `export_chat`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExportOptions {
    pub format: ExportFormat,
    pub include_tools: bool,
    pub include_thinking: bool,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            format: ExportFormat::Markdown,
            include_tools: true,
            include_thinking: false,
        }
    }
}

/// One affected file entry in a `preview_undo_turn` response.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnUndoFile {
    pub path: String,
    pub action: String,
    #[serde(default)]
    pub conflict: bool,
    #[serde(default)]
    pub reason: Option<String>,
}

/// Pre-flight check result returned by `preview_undo_turn`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnUndoPreview {
    pub turn_id: String,
    #[serde(default)]
    pub files: Vec<TurnUndoFile>,
    #[serde(default)]
    pub can_undo: bool,
}

/// Maximum UTF-8 byte size accepted by `set_draft` (64 KiB, PROTOCOL.md).
pub const MAX_DRAFT_BYTES: usize = 65_536;

/// The reply to `open_bot`. The history is built into the conversation's items as it is read, so
/// that a long one is never held as JSON values or as a list of entries beside its items.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Opened {
    conversation: String,
    history: History,
    #[serde(default)]
    more: bool,
    #[serde(default)]
    questions: Vec<Question>,
    #[serde(default)]
    queue: Vec<Queued>,
    #[serde(default)]
    queue_paused: bool,
    #[serde(default)]
    draft: Option<String>,
}

/// What the entries of a history make: the items, the number of the last entry and whether the
/// last turn in it is still running.
struct History {
    items: Vec<Item>,
    /// The number of the first entry: where the page begins.
    first: Option<i64>,
    last: i64,
    running: bool,
    context: Option<chat::Fullness>,
    /// The entries that change an item which is in an older page: kept until that page is read.
    late: Vec<Row>,
}

impl History {
    fn take(&mut self, row: &Row) {
        if !chat::push_placed(&mut self.items, row) && chat::is_late(row) {
            self.late.push(row.clone());
        }
        self.first.get_or_insert(row.seq);
        self.last = row.seq;
        if let Some(running) = turn_runs(row) {
            self.running = running;
        }
        if let Some(full) = chat::fullness_of(row) {
            self.context = Some(full);
        }
    }
}

impl<'de> Deserialize<'de> for History {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Rows;
        impl<'de> Visitor<'de> for Rows {
            type Value = History;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a list of transcript entries")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<History, A::Error> {
                let mut history = History {
                    items: Vec::new(),
                    first: None,
                    last: 0,
                    running: false,
                    context: None,
                    late: Vec::new(),
                };
                while let Some(row) = seq.next_element::<Row>()? {
                    history.take(&row);
                }
                Ok(history)
            }
        }
        deserializer.deserialize_seq(Rows)
    }
}

/// What every frame says first.
#[derive(Deserialize)]
struct Head<'a> {
    #[serde(rename = "type", borrow)]
    kind: Option<std::borrow::Cow<'a, str>>,
}

/// A reply; its data is read by the command it answers, straight from the line.
#[derive(Deserialize)]
struct Response<'a> {
    id: Option<u64>,
    #[serde(default)]
    success: Value,
    #[serde(default)]
    error: Value,
    #[serde(default)]
    code: Value,
    #[serde(borrow)]
    data: Option<&'a RawValue>,
}

#[derive(Deserialize)]
struct Items {
    #[serde(default)]
    items: Vec<AttentionItem>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Waiting {
    #[serde(default)]
    queue: Vec<Queued>,
    #[serde(default)]
    queue_paused: bool,
}

#[derive(Deserialize)]
struct DraftReply {
    #[serde(default)]
    draft: String,
}

#[derive(Deserialize)]
struct Listed {
    #[serde(default)]
    bots: Vec<Bot>,
    #[serde(default)]
    projects: Vec<Project>,
    #[serde(default)]
    conversations: Vec<Conversation>,
}

#[derive(Deserialize)]
struct Made {
    conversation: String,
}

#[derive(Deserialize)]
struct Saved {
    path: String,
}

#[derive(Deserialize)]
struct ModelList {
    #[serde(default)]
    models: Vec<String>,
}

#[derive(Deserialize)]
struct Stored {
    upload: Option<String>,
    path: Option<String>,
}

/// What the person changes in a conversation.
#[derive(Debug, Clone, Copy)]
pub enum Change<'a> {
    Pinned(bool),
    Archived(bool),
    /// An empty name takes it away: the title shows again.
    Name(&'a str),
}

impl Default for State {
    fn default() -> Self {
        State::new()
    }
}

impl State {
    pub fn new() -> State {
        State {
            connection: Connection::Connecting,
            service_version: None,
            projects: Vec::new(),
            bots: Vec::new(),
            open: None,
            items: Vec::new(),
            revision: 0,
            context: None,
            conversations: Vec::new(),
            running: false,
            more: false,
            oldest: None,
            paging: false,
            late: Vec::new(),
            unread: HashSet::new(),
            listed: false,
            bots_came: false,
            projects_came: false,
            loaded: false,
            error: None,
            next_id: 0,
            asked: HashMap::new(),
            latest: HashMap::new(),
            opening: false,
            live: Vec::new(),
            questions: Vec::new(),
            queue: Vec::new(),
            queue_paused: false,
            draft: None,
            draft_synced: 0,
            context_report: None,
            context_report_loading: false,
            context_report_error: None,
            attention: None,
            models: Vec::new(),
            models_error: None,
            saved: None,
            links: Vec::new(),
            compacted: false,
            compose: None,
            forked: None,
            made: false,
            drafts: HashMap::new(),
            unsaved: BTreeSet::new(),
            returned: Vec::new(),
            lost: Vec::new(),
            sending: Vec::new(),
            sending_revision: 0,
            files: Vec::new(),
            kept: VecDeque::new(),
            unfolded: BTreeSet::new(),
            listed_of: HashMap::new(),
            transfers: VecDeque::new(),
            next_file: 0,
            models_asked: false,
            answering: HashMap::new(),
            pages: Pages::default(),
        }
    }

    /// One line from the service: updates the state and returns the request lines to send next.
    /// A line that is not JSON, or of a type this window does not know, changes nothing.
    pub fn line(&mut self, line: &str) -> Vec<String> {
        let Ok(head) = serde_json::from_str::<Head>(line) else {
            return Vec::new();
        };
        if head.kind.as_deref() == Some("response") {
            return match serde_json::from_str::<Response>(line) {
                Ok(response) => self.response(response),
                Err(_) => Vec::new(),
            };
        }
        let Ok(frame) = serde_json::from_str::<Value>(line) else {
            return Vec::new();
        };
        let mut requests = self.event(&frame);
        if let Some(kind) = frame["type"].as_str() {
            // A sign-in that failed says why, by the button that began it; any other news of
            // the sign-in (a new attempt, a success) takes that away.
            if kind == "chatgpt_changed" {
                match frame["error"].as_str() {
                    Some(message) => {
                        let failure = Failure {
                            message: message.to_owned(),
                            code: "sign_in_failed".to_owned(),
                        };
                        self.pages.saves.failed("settings:run:chatgpt", failure);
                    }
                    None => self.pages.saves.clear("settings:run:chatgpt"),
                }
            }
            for resource in self.pages.stale(kind, &frame) {
                requests.push(self.fetch(&resource));
            }
        }
        if frame["type"] == "transcript"
            && let Some(item) = (self.attention.iter_mut().flatten())
                .find(|i| frame["bot"] == *i.bot && frame["conversation"] == *i.conversation)
        {
            item.take(&frame["entry"]);
        }
        if changes_attention(&frame) {
            requests.push(self.ask_attention());
        }
        requests
    }

    /// Puts a Brief card's actions as they are now into the open conversation.
    fn brief_changed(&mut self, frame: &Value) {
        let Ok(card) = serde_json::from_value::<proto::brief::BriefCard>(frame["card"].clone())
        else {
            return;
        };
        if !self.is_open(&card.bot) {
            return;
        }
        for item in &mut self.items {
            if let chat::Item::BriefCard {
                brief_id, actions, ..
            } = item
                && *brief_id == card.id
            {
                actions.clone_from(&card.actions);
                self.revision += 1;
            }
        }
    }

    /// Puts what became of a proposed routine into the open conversation.
    fn routine_card_changed(&mut self, frame: &Value) {
        let Ok(card) =
            serde_json::from_value::<proto::routines::RoutineCard>(frame["card"].clone())
        else {
            return;
        };
        if !self.is_open(&card.bot) {
            return;
        }
        for item in &mut self.items {
            if let chat::Item::RoutineCard {
                card: id, status, ..
            } = item
                && *id == card.id
            {
                *status = card.status;
                self.revision += 1;
            }
        }
    }

    /// A frame the service sends of its own accord.
    fn event(&mut self, frame: &Value) -> Vec<String> {
        let bot = frame["bot"].as_str().map(str::to_owned);
        match frame["type"].as_str() {
            Some("hello") => self.service_hello(frame),
            Some("bots_changed") => vec![self.ask_bots()],
            Some("projects_changed") => vec![self.ask_bots(), self.ask_projects()],
            Some("conversations_changed") => match bot {
                Some(bot) if self.is_open(&bot) || self.unfolded.contains(&bot) => {
                    vec![self.ask_conversations(&bot)]
                }
                _ => Vec::new(),
            },
            Some("history_changed") => {
                // Only the conversation that is open: its entries were removed, so read it again.
                let same = self.open.as_ref().is_some_and(|open| {
                    bot.as_deref() == Some(&open.bot)
                        && open.conversation.is_some()
                        && open.conversation.as_deref() == frame["conversation"].as_str()
                });
                if same {
                    vec![self.ask_open(frame["conversation"].as_str().map(str::to_owned))]
                } else {
                    Vec::new()
                }
            }
            Some("transcript") => {
                let looking = self.open.as_ref().map(|open| open.bot.as_str());
                if crate::nav::ends_unseen(frame, looking)
                    && let Some(bot) = bot
                {
                    self.unread.insert(bot);
                }
                self.transcript(frame);
                Vec::new()
            }
            Some("routine_card_changed") => {
                self.routine_card_changed(frame);
                Vec::new()
            }
            Some("brief_changed") => {
                self.brief_changed(frame);
                Vec::new()
            }
            Some("question_closed") => {
                if self.of_open(frame)
                    && let Some(question) = frame["question"].as_str()
                {
                    self.questions.retain(|q| q.question != question);
                    self.answering.remove(question);
                }
                Vec::new()
            }
            Some("engine_stopped") => {
                if let Some(id) = bot.as_deref() {
                    // The turn is over with its engine; who has the browser is not changed by it.
                    if let Some(entry) = self.bots.iter_mut().find(|b| b.id == id) {
                        entry.browser_use = None;
                    }
                    if self.is_open(id) {
                        self.questions.clear();
                        self.answering.clear();
                    }
                }
                Vec::new()
            }
            Some("queue_changed") => {
                if self.of_open(frame) {
                    self.ask_queue().into_iter().collect()
                } else {
                    Vec::new()
                }
            }
            Some("draft_changed") => {
                if self.of_open(frame) {
                    self.ask_draft().into_iter().collect()
                } else {
                    Vec::new()
                }
            }
            Some("workplace_progress") => {
                if let (Some(done), Some(total)) = (frame["done"].as_u64(), frame["total"].as_u64())
                {
                    self.pages.progress = Some((done, total));
                }
                Vec::new()
            }
            Some("chatgpt_changed") => {
                if self.models_asked {
                    vec![self.ask_models_line()]
                } else {
                    Vec::new()
                }
            }
            _ => Vec::new(),
        }
    }

    /// Whether `frame` is of the open conversation: its bot, and its conversation when it names one.
    fn of_open(&self, frame: &Value) -> bool {
        let Some(open) = &self.open else {
            return false;
        };
        frame["bot"].as_str() == Some(&open.bot)
            && frame["conversation"]
                .as_str()
                .is_none_or(|of| open.conversation.as_deref().is_none_or(|here| here == of))
    }

    /// The person opens `bot`, at `conversation` or, with `None`, at the bot's current one.
    /// Asked before the service has taken the `hello`, it is remembered and asked then.
    pub fn open(&mut self, bot: &str, conversation: Option<&str>) -> Vec<String> {
        self.keep();
        if !self.is_open(bot) {
            self.conversations = self.listed_of.get(bot).cloned().unwrap_or_default();
            // Files are for the bot they were attached for.
            self.files.clear();
            self.transfers.clear();
        }
        self.unread.remove(bot);
        self.open = Some(Open {
            bot: bot.to_owned(),
            conversation: conversation.map(str::to_owned),
        });
        self.items.clear();
        self.revision += 1;
        self.context = None;
        self.running = false;
        self.more = false;
        self.oldest = None;
        self.paging = false;
        self.late.clear();
        self.loaded = false;
        self.error = None;
        self.saved = None;
        self.compacted = false;
        // A reply to an earlier open is no longer wanted, even before this one is asked.
        self.opening = false;
        self.live.clear();
        self.questions.clear();
        self.queue.clear();
        self.queue_paused = false;
        self.draft = None;
        self.context_report = None;
        self.context_report_loading = false;
        self.context_report_error = None;
        self.answering.clear();
        self.latest.remove(&Slot::Open);
        self.latest.remove(&Slot::ContextReport);
        self.latest.remove(&Slot::Draft);
        self.show_kept(bot, conversation);
        if self.connection != Connection::Connected {
            return Vec::new();
        }
        // The service says which one is the current: `show_kept` only took it to be.
        vec![
            self.ask_open(conversation.map(str::to_owned)),
            self.ask_conversations(bot),
        ]
    }

    /// Puts the open conversation, which is about to be left, among the ones that are kept.
    fn keep(&mut self) {
        self.stop_sending();
        let Some(open) = self.open.clone() else {
            return;
        };
        if !self.conversations.is_empty() {
            self.listed_of
                .insert(open.bot.clone(), self.conversations.clone());
        }
        let Some(conversation) = open.conversation.filter(|_| self.loaded) else {
            return;
        };
        let last_used = self
            .conversations
            .iter()
            .filter(|c| !c.ephemeral && !c.archived)
            .max_by_key(|c| c.touched_at);
        self.kept.push_front(Kept {
            bot: open.bot,
            current: last_used.is_some_and(|c| c.id == conversation),
            conversation,
            items: std::mem::take(&mut self.items),
            context: self.context.take(),
            more: self.more,
            oldest: self.oldest,
            late: std::mem::take(&mut self.late),
        });
        self.kept.truncate(KEPT);
    }

    /// Shows what `conversation` of `bot` showed when it was left, if it is kept: until the
    /// service's own reply replaces it. What waits for the person is not kept, for it may have
    /// been answered since.
    fn show_kept(&mut self, bot: &str, conversation: Option<&str>) {
        let at = self.kept.iter().position(|k| {
            k.bot == bot && conversation.map_or(k.current, |wanted| k.conversation == wanted)
        });
        let Some(kept) = at.and_then(|at| self.kept.remove(at)) else {
            return;
        };
        if let Some(open) = &mut self.open {
            open.conversation = Some(kept.conversation);
        }
        self.items = kept.items;
        self.context = kept.context;
        self.more = kept.more;
        self.oldest = kept.oldest;
        self.late = kept.late;
        self.loaded = true;
    }

    /// Nothing of what is on its way is shown any more; a refusal still gives its words back.
    fn stop_sending(&mut self) {
        if !self.sending.is_empty() {
            self.sending.clear();
            self.sending_revision += 1;
        }
    }

    /// No conversation is open any more: the bot it was of is gone.
    pub fn close(&mut self) {
        self.stop_sending();
        if let Some(open) = self.open.take() {
            self.kept.retain(|k| k.bot != open.bot);
            self.returned.retain(|m| m.bot != open.bot);
            self.lost.retain(|m| m.bot != open.bot);
            self.drafts.retain(|place, _| place.0 != open.bot);
            self.unsaved.retain(|place| place.0 != open.bot);
            self.listed_of.remove(&open.bot);
        }
        self.conversations.clear();
        self.files.clear();
        self.transfers.clear();
        self.items.clear();
        self.revision += 1;
        self.running = false;
        self.more = false;
        self.loaded = false;
        self.saved = None;
        self.compacted = false;
        self.opening = false;
        self.live.clear();
        self.questions.clear();
        self.queue.clear();
        self.queue_paused = false;
        self.draft = None;
        self.context_report = None;
        self.context_report_loading = false;
        self.context_report_error = None;
        self.answering.clear();
        self.latest.remove(&Slot::Open);
        self.latest.remove(&Slot::ContextReport);
        self.latest.remove(&Slot::Draft);
    }

    /// The person sends `text` to the open conversation; `nonce` is new for each message (the
    /// service sends a nonce to the engine once).
    pub fn send(&mut self, text: &str, nonce: &str) -> Vec<String> {
        self.send_with_mode(text, nonce, false)
    }

    /// Sends `text` to the open conversation, optionally in read-only `"plan"` mode.
    pub fn send_with_mode(&mut self, text: &str, nonce: &str, plan_mode: bool) -> Vec<String> {
        let Some(mut fields) = self.target() else {
            return Vec::new();
        };
        fields["nonce"] = json!(nonce);
        fields["text"] = json!(text);
        if plan_mode {
            fields["mode"] = json!("plan");
        }
        // A bot at work, or with prompts that wait, takes this one into its queue.
        let open = self.open.as_ref().map(|open| open.bot.as_str());
        let waits = self.running
            || !self.queue.is_empty()
            || (self.bots.iter()).any(|b| b.busy && Some(b.id.as_str()) == open);
        let line = self.send_message("prompt", fields, Some(nonce), text);
        if waits {
            self.queue.push(Queued {
                nonce: nonce.to_owned(),
                text: text.to_owned(),
                mode: plan_mode.then(|| "plan".to_owned()),
            });
        } else {
            self.show_sending(Some(nonce), text);
        }
        vec![line]
    }

    fn send_message(
        &mut self,
        command: &str,
        fields: Value,
        nonce: Option<&str>,
        text: &str,
    ) -> String {
        let open = self.open.clone();
        let asked = Asked::Send(Unsent {
            id: self.next_id + 1,
            bot: open.as_ref().map(|o| o.bot.clone()).unwrap_or_default(),
            conversation: open.and_then(|o| o.conversation),
            nonce: nonce.map(str::to_owned),
            text: text.to_owned(),
            after: self.items.last().map_or(0, Item::id),
            instead: None,
            edit: false,
        });
        self.request(asked, command, fields)
    }

    /// Shows the message of the last request in the conversation, before the service has it.
    fn show_sending(&mut self, nonce: Option<&str>, text: &str) {
        self.sending.push(Sending {
            id: self.next_id,
            nonce: nonce.map(str::to_owned),
            text: text.to_owned(),
        });
        self.sending_revision += 1;
    }

    /// Keeps of `sending` what `stays` says.
    fn keep_sending(&mut self, stays: impl Fn(&Sending) -> bool) {
        let before = self.sending.len();
        self.sending.retain(stays);
        if self.sending.len() != before {
            self.sending_revision += 1;
        }
    }

    /// The messages that go back into the box of the open conversation, the first sent first, once
    /// the service has said what is in it (its draft is in the box then).
    pub fn take_returned(&mut self) -> Vec<Returned> {
        let Some(open) = self.open.as_ref().filter(|_| self.loaded && !self.opening) else {
            return Vec::new();
        };
        let conversation = open.conversation.as_deref().unwrap_or_default();
        let read = (&self.items[..], self.oldest.filter(|_| self.more));
        (self.returned)
            .extract_if(.., |m| m.is_for(&open.bot, conversation))
            .map(|m| Returned {
                instead: m
                    .instead
                    .clone()
                    .filter(|_| m.replaced_is_in(read.0, read.1)),
                text: m.text,
            })
            .collect()
    }

    /// Quick Ask keeps the words itself until they are in.
    pub fn forget_returned(&mut self) {
        self.returned.clear();
    }

    /// The choice the person made on `question`, while the service has not closed it: whether it
    /// allows.
    pub fn answered(&self, question: &str) -> Option<bool> {
        self.answering.get(question).copied()
    }

    /// Tells the service the person has seen the open conversation up to its newest entry.
    pub fn mark_seen(&mut self) -> Vec<String> {
        let Some(open) = self.open.clone() else {
            return Vec::new();
        };
        if self.connection != Connection::Connected {
            return Vec::new();
        }
        let mut fields = json!({"bot": open.bot});
        if let Some(conversation) = open.conversation {
            fields["conversation"] = json!(conversation);
        }
        vec![self.request(Asked::Quiet, "mark_seen", fields)]
    }

    /// The person stops the turn that runs.
    pub fn stop(&mut self) -> Vec<String> {
        let Some(open) = self.connected_open() else {
            return Vec::new();
        };
        let fields = json!({"bot": open.bot});
        vec![self.request(Asked::Other, "abort", fields)]
    }

    /// What `list_attention` says of `conversation`, kept up to date by its transcript.
    pub fn at_work(&self, bot: &str, conversation: &str) -> Option<&AttentionItem> {
        (self.attention.iter().flatten()).find(|i| i.bot == bot && i.conversation == conversation)
    }

    /// The person stops one helper of a running turn, which goes on; the answer is under `key`.
    pub fn stop_helper(
        &mut self,
        key: &str,
        bot: &str,
        conversation: &str,
        agent: &str,
    ) -> Vec<String> {
        let helper = (self.attention.iter_mut().flatten())
            .find(|i| i.bot == bot && i.conversation == conversation)
            .and_then(|i| i.agents.iter_mut().find(|h| h.agent == agent));
        if let Some(helper) = helper {
            helper.stopping = true;
        }
        self.run(key, "stop_agent", json!({"bot": bot, "agent": agent}), &[])
    }

    /// The person starts a new conversation with the open bot; the one the service makes is opened
    /// when it answers.
    pub fn new_conversation(&mut self) -> Vec<String> {
        self.make_conversation(false)
    }

    /// Starts a new temporary (ephemeral) off-the-record conversation with the open bot.
    pub fn new_ephemeral_conversation(&mut self) -> Vec<String> {
        self.make_conversation(true)
    }

    fn make_conversation(&mut self, ephemeral: bool) -> Vec<String> {
        let Some(open) = self.connected_open() else {
            return Vec::new();
        };
        self.made = false;
        // Of two that are asked for, the last is the one that is opened.
        (self.asked).retain(|_, asked| !matches!(asked, Asked::NewConversation { .. }));
        let mut fields = json!({"bot": open.bot});
        if ephemeral {
            fields["ephemeral"] = json!(true);
        }
        let asked = Asked::NewConversation {
            bot: open.bot,
            conversation: open.conversation,
        };
        vec![self.request(asked, "new_conversation", fields)]
    }

    /// The open conversation is asked for and not read yet.
    pub fn opening(&self) -> bool {
        self.opening
    }

    /// The service has yet to answer `new_conversation`.
    pub fn making(&self) -> bool {
        (self.asked.values()).any(|asked| matches!(asked, Asked::NewConversation { .. }))
    }

    /// Saves an ephemeral conversation permanently (`promote_conversation`).
    pub fn promote_conversation(&mut self, conversation: &str) -> Vec<String> {
        let Some(open) = self.connected_open() else {
            return Vec::new();
        };
        let fields = json!({"bot": open.bot, "conversation": conversation});
        vec![self.request(Asked::Other, "promote_conversation", fields)]
    }

    /// Requests a read-only context window breakdown for the open conversation (`context_report`).
    pub fn context_report(&mut self) -> Vec<String> {
        let Some(open) = self.connected_open() else {
            return Vec::new();
        };
        let mut fields = json!({"bot": open.bot});
        if let Some(conversation) = &open.conversation {
            fields["conversation"] = json!(conversation);
        }
        self.context_report_loading = true;
        self.context_report_error = None;
        let asked = Asked::ContextReport {
            bot: open.bot,
            conversation: open.conversation,
        };
        vec![self.request(asked, "context_report", fields)]
    }

    /// Clears an abort-paused queue on the open bot (`resume_queue`).
    pub fn resume_queue(&mut self) -> Vec<String> {
        let Some(open) = self.connected_open() else {
            return Vec::new();
        };
        let fields = json!({"bot": open.bot});
        vec![self.request(Asked::ResumeQueue { bot: open.bot }, "resume_queue", fields)]
    }

    /// Reads the persisted unsent draft for the open conversation (`get_draft`).
    pub fn get_draft(&mut self) -> Vec<String> {
        if self.connection != Connection::Connected {
            return Vec::new();
        }
        self.ask_draft().into_iter().collect()
    }

    /// Saves `text` as the draft of a conversation. Without a connection it is kept, and goes to the
    /// service when that is there again.
    pub fn set_draft(&mut self, bot: &str, conversation: Option<&str>, text: &str) -> Vec<String> {
        if text.len() > MAX_DRAFT_BYTES {
            return Vec::new();
        }
        let place = (bot.to_owned(), conversation.map(str::to_owned));
        let draft = Draft {
            text: text.to_owned(),
            sent: None,
        };
        self.drafts.insert(place.clone(), draft);
        self.save_draft(place).into_iter().collect()
    }

    /// `set_draft` with what `drafts` has for `place`, or later when there is no connection.
    fn save_draft(&mut self, place: Place) -> Option<String> {
        let draft = self.drafts.get(&place)?;
        if self.connection != Connection::Connected {
            self.unsaved.insert(place);
            return None;
        }
        let mut fields = json!({"bot": place.0, "text": draft.text});
        if let Some(conversation) = &place.1 {
            fields["conversation"] = json!(conversation);
        }
        Some(self.request(Asked::SaveDraft(place), "set_draft", fields))
    }

    /// The draft of a conversation is saved again: the service drops it with any message it takes,
    /// also one that did not come from the box.
    pub fn draft_again(&mut self, bot: &str, conversation: Option<&str>) -> Option<String> {
        let place = (bot.to_owned(), conversation.map(str::to_owned));
        self.drafts.get(&place).filter(|d| !d.text.is_empty())?;
        self.save_draft(place)
    }

    /// The draft of the open conversation, as the service was last known to have it.
    pub fn draft_here(&self) -> &str {
        (self.open.clone())
            .and_then(|open| self.drafts.get(&(open.bot, open.conversation)))
            .map_or("", |draft| &draft.text)
    }

    /// The box of the open conversation was emptied by sending what was in it.
    pub fn draft_sent(&mut self) {
        let Some(open) = self.open.clone() else {
            return;
        };
        let place = (open.bot, open.conversation);
        self.unsaved.remove(&place);
        let had = self.drafts.remove(&place).unwrap_or_default();
        let sent = Some(had.text).filter(|text| !text.is_empty()).or(had.sent);
        let text = String::new();
        self.drafts.insert(place, Draft { text, sent });
    }

    /// The service took a message into the turn that runs. That leaves the draft it was written as
    /// (a prompt does not), which goes now, unless another was saved since.
    fn steer_taken(&mut self, place: Place) -> Option<String> {
        self.drafts.get(&place)?.sent.as_ref()?;
        self.save_draft(place)
    }

    /// The service says `draft` is that of `conversation`, the open one: which is so unless the
    /// window's own is on its way, or it is the one that was sent.
    fn draft_came(&mut self, conversation: &str, draft: Option<String>) {
        let Some(bot) = self.open.as_ref().map(|open| open.bot.clone()) else {
            return;
        };
        // One saved before the service had said which conversation is open.
        let early = self.drafts.remove(&(bot.clone(), None));
        let place = (bot, Some(conversation.to_owned()));
        let is_here = |of: &Place| of.0 == place.0 && (of.1.is_none() || of.1 == place.1);
        let saving =
            (self.asked.values()).any(|asked| matches!(asked, Asked::SaveDraft(of) if is_here(of)));
        let draft = draft.filter(|text| !text.is_empty());
        let own = early.or_else(|| self.drafts.remove(&place));
        let own = own.filter(|own| saving || own.sent.is_some() && own.sent == draft);
        let now = own.unwrap_or_else(|| Draft {
            text: draft.unwrap_or_default(),
            sent: None,
        });
        self.draft = Some(now.text.clone()).filter(|text| !text.is_empty());
        self.draft_synced = self.draft_synced.wrapping_add(1);
        self.drafts.insert(place, now);
    }

    /// The person answers `question` of the open conversation with `choice`, one of its options.
    /// The card stays until the service closes the question.
    pub fn answer(&mut self, question: &str, choice: &str) -> Vec<String> {
        let Some(target) = self.target() else {
            return Vec::new();
        };
        self.answer_to(target, question, choice)
    }

    /// `answer`, for a question of any conversation: a card of Today names its own.
    pub fn answer_in(
        &mut self,
        bot: &str,
        conversation: &str,
        question: &str,
        choice: &str,
    ) -> Vec<String> {
        if self.connection != Connection::Connected {
            self.error = Some("not connected to the service".to_owned());
            return Vec::new();
        }
        let target = json!({"bot": bot, "conversation": conversation});
        self.answer_to(target, question, choice)
    }

    fn answer_to(&mut self, fields: Value, question: &str, choice: &str) -> Vec<String> {
        self.reply_to(fields, question, "answer", "choice", choice)
    }

    /// The person gives the secret a card asks for: it goes in `answer_secret` and nowhere else, and
    /// the service keeps it in the Keychain.
    pub fn answer_secret(&mut self, question: &str, value: &str) -> Vec<String> {
        let Some(target) = self.target() else {
            return Vec::new();
        };
        self.reply_to(target, question, "answer_secret", "value", value)
    }

    /// `answer_secret`, for a card of Today.
    pub fn answer_secret_in(
        &mut self,
        bot: &str,
        conversation: &str,
        question: &str,
        value: &str,
    ) -> Vec<String> {
        if self.connection != Connection::Connected {
            self.error = Some("not connected to the service".to_owned());
            return Vec::new();
        }
        let target = json!({"bot": bot, "conversation": conversation});
        self.reply_to(target, question, "answer_secret", "value", value)
    }

    fn reply_to(
        &mut self,
        mut fields: Value,
        question: &str,
        command: &str,
        key: &str,
        value: &str,
    ) -> Vec<String> {
        if self.answering.contains_key(question) {
            return Vec::new();
        }
        self.answering.insert(
            question.to_owned(),
            command == "answer_secret" || value != "Deny",
        );
        fields["question"] = json!(question);
        fields[key] = json!(value);
        let asked = Asked::Answer {
            question: question.to_owned(),
        };
        vec![self.request(asked, command, fields)]
    }

    /// The person puts `text` into the turn that runs.
    pub fn steer(&mut self, text: &str) -> Vec<String> {
        let Some(mut fields) = self.target() else {
            return Vec::new();
        };
        fields["text"] = json!(text);
        let line = self.send_message("steer", fields, None, text);
        self.show_sending(None, text);
        vec![line]
    }

    /// The person takes a prompt out of the queue.
    pub fn remove_queued(&mut self, nonce: &str) -> Vec<String> {
        let Some(mut fields) = self.target() else {
            return Vec::new();
        };
        fields["nonce"] = json!(nonce);
        vec![self.request(Asked::Other, "remove_queued", fields)]
    }

    /// Every request has been answered.
    pub fn idle(&self) -> bool {
        self.asked.is_empty()
    }

    /// The `(window_version, service_version)` pair when both are non-empty and differ.
    pub fn version_mismatch(&self) -> Option<(&'static str, &str)> {
        let svc = self.service_version.as_deref()?;
        version_mismatch(Some(WINDOW_VERSION), Some(svc)).then_some((WINDOW_VERSION, svc))
    }

    /// A change to the conversation is unanswered: going back, forking or compacting. Another is
    /// not made meanwhile.
    pub fn changing(&self) -> bool {
        self.asked.values().any(Asked::changes)
    }

    /// The person sends a message of theirs again (Retry): the conversation goes back to just
    /// before `entry` (its `nonce`), then `text` is sent as a new message under `nonce`.
    pub fn retry(&mut self, entry: &str, text: &str, nonce: &str) -> Vec<String> {
        self.retry_with_lesson(entry, text, nonce, false)
    }

    /// `retry`, optionally preserving a summary lesson from the rewound branch (`keepLesson`).
    pub fn retry_with_lesson(
        &mut self,
        entry: &str,
        text: &str,
        nonce: &str,
        keep_lesson: bool,
    ) -> Vec<String> {
        self.go_back(entry, text, nonce, false, "prompt", keep_lesson, false)
    }

    /// The person sends `text` in the place of the message `entry` (Edit): the conversation goes
    /// back to just before it, then the words go in as a new message under `nonce` or, with
    /// `steer`, into the turn that runs. They are shown there at once, and go back to the person if
    /// either is refused or lost.
    pub fn replace(&mut self, entry: &str, text: &str, nonce: &str, steer: bool) -> Vec<String> {
        self.replace_with_options(entry, text, nonce, steer, false, false)
    }

    /// `replace`, optionally keeping a lesson from the rewound branch and/or sending in Plan mode.
    pub fn replace_with_options(
        &mut self,
        entry: &str,
        text: &str,
        nonce: &str,
        steer: bool,
        keep_lesson: bool,
        plan_mode: bool,
    ) -> Vec<String> {
        let command = if steer { "steer" } else { "prompt" };
        self.go_back(entry, text, nonce, true, command, keep_lesson, plan_mode)
    }

    #[allow(clippy::too_many_arguments)]
    fn go_back(
        &mut self,
        entry: &str,
        text: &str,
        nonce: &str,
        edit: bool,
        command: &'static str,
        keep_lesson: bool,
        plan_mode: bool,
    ) -> Vec<String> {
        let Some(mut rewind) = self.target() else {
            return Vec::new();
        };
        let mut fields = rewind.clone();
        rewind["entry"] = json!(entry);
        rewind["fork"] = json!(false);
        if keep_lesson {
            rewind["keepLesson"] = json!(true);
        }
        fields["text"] = json!(text);
        if command == "prompt" {
            fields["nonce"] = json!(nonce);
            if plan_mode {
                fields["mode"] = json!("plan");
            }
        }
        let open = self.open.clone();
        let follow = Follow {
            message: Unsent {
                id: self.next_id + 1,
                bot: open.as_ref().map(|o| o.bot.clone()).unwrap_or_default(),
                conversation: open.and_then(|o| o.conversation),
                nonce: fields["nonce"].as_str().map(str::to_owned),
                text: text.to_owned(),
                after: (self.items.iter())
                    .find(|item| matches!(item, Item::User(said) if said.nonce == entry))
                    .map_or(0, Item::id),
                instead: Some(entry.to_owned()),
                edit,
            },
            command,
            fields,
        };
        let nonce = follow.message.nonce.clone();
        let line = self.request(Asked::Rewind { follow }, "rewind", rewind);
        if edit {
            self.show_sending(nonce.as_deref(), text);
        }
        vec![line]
    }

    /// The person forks the conversation from before the message `entry`: the one the service
    /// makes is opened when it answers, with `text` in the message box.
    pub fn fork(&mut self, entry: &str, text: &str) -> Vec<String> {
        self.fork_with_lesson(entry, text, false)
    }

    /// `fork`, optionally preserving a summary lesson from the discarded branch (`keepLesson`).
    pub fn fork_with_lesson(&mut self, entry: &str, text: &str, keep_lesson: bool) -> Vec<String> {
        let Some(open) = self.connected_open() else {
            return Vec::new();
        };
        let mut fields = json!({"bot": open.bot, "entry": entry, "fork": true});
        if let Some(conversation) = open.conversation {
            fields["conversation"] = json!(conversation);
        }
        if keep_lesson {
            fields["keepLesson"] = json!(true);
        }
        let asked = Asked::Fork {
            bot: open.bot,
            conversation: fields["conversation"].as_str().map(str::to_owned),
            text: text.to_owned(),
        };
        vec![self.request(asked, "rewind", fields)]
    }

    /// The person has the bot go on from a summary of the older messages.
    pub fn compact(&mut self) -> Vec<String> {
        let Some(fields) = self.target() else {
            return Vec::new();
        };
        vec![self.request(Asked::Compact, "compact", fields)]
    }

    /// The person changes the open conversation: pins it, names it or archives it.
    pub fn change_conversation(&mut self, conversation: &str, change: Change<'_>) -> Vec<String> {
        let Some(open) = self.connected_open() else {
            return Vec::new();
        };
        let mut fields = json!({"bot": open.bot, "conversation": conversation});
        match change {
            Change::Pinned(on) => fields["pinned"] = json!(on),
            Change::Archived(on) => fields["archived"] = json!(on),
            Change::Name(name) => fields["name"] = json!(name),
        }
        vec![self.request(Asked::Other, "set_conversation", fields)]
    }

    /// The person saves the open conversation as a file; where it went comes in `saved`.
    pub fn export_chat(&mut self) -> Vec<String> {
        let Some(open) = self.connected_open() else {
            return Vec::new();
        };
        let mut fields = json!({"bot": open.bot});
        if let Some(conversation) = &open.conversation {
            fields["conversation"] = json!(conversation);
        }
        let asked = Asked::Export {
            bot: open.bot,
            conversation: open.conversation.unwrap_or_default(),
        };
        vec![self.request(asked, "export_chat", fields)]
    }

    /// Saves the open conversation with explicit format and inclusion options (`export_chat`).
    pub fn export_chat_with(&mut self, opts: ExportOptions) -> Vec<String> {
        let Some(open) = self.connected_open() else {
            return Vec::new();
        };
        let mut fields = json!({
            "bot": open.bot,
            "format": opts.format.as_str(),
            "includeTools": opts.include_tools,
            "includeThinking": opts.include_thinking,
        });
        if let Some(conversation) = &open.conversation {
            fields["conversation"] = json!(conversation);
        }
        let asked = Asked::Export {
            bot: open.bot,
            conversation: open.conversation.unwrap_or_default(),
        };
        vec![self.request(asked, "export_chat", fields)]
    }

    /// The models the service offers are asked for (again); the service says them again when the
    /// sign-in changes.
    pub fn ask_models(&mut self) -> Vec<String> {
        if self.connection != Connection::Connected {
            return Vec::new();
        }
        vec![self.ask_models_line()]
    }

    fn ask_models_line(&mut self) -> String {
        self.models_asked = true;
        self.request(Asked::Models, "list_models", json!({}))
    }

    /// The person chooses the open bot's model and thinking effort: an empty `model` goes back to
    /// the engine's default, and an effort goes only with a model.
    pub fn set_model(&mut self, model: &str, effort: &str) -> Vec<String> {
        let Some(open) = self.connected_open() else {
            return Vec::new();
        };
        let mut fields = json!({"bot": open.bot, "model": model});
        if !model.is_empty() && !effort.is_empty() {
            fields["effort"] = json!(effort);
        }
        vec![self.request(Asked::Other, "set_model", fields)]
    }

    /// A file of a message that did not go: the service has it already, at `path`.
    pub fn attach_again(&mut self, path: &str) {
        let name = path.rsplit('/').next().unwrap_or(path);
        let id = self.add_file(name);
        if let Some(file) = self.files.iter_mut().find(|f| f.id == id) {
            file.path = Some(path.to_owned());
        }
    }

    /// A file the person attached is in the list while it is read and sent: this is its place.
    pub fn add_file(&mut self, name: &str) -> u64 {
        self.next_file += 1;
        self.files.push(Attachment {
            id: self.next_file,
            name: name.to_owned(),
            path: None,
            error: None,
        });
        self.next_file
    }

    /// The file `id` cannot go.
    pub fn fail_file(&mut self, id: u64, why: &str) {
        if let Some(file) = self.files.iter_mut().find(|f| f.id == id) {
            file.error = Some(why.to_owned());
        }
    }

    /// The person takes a file out of the list.
    pub fn remove_file(&mut self, id: u64) {
        self.files.retain(|f| f.id != id);
    }

    /// Some file has not gone yet: nothing is sent until it has.
    pub fn uploading(&self) -> bool {
        self.files
            .iter()
            .any(|f| f.path.is_none() && f.error.is_none())
    }

    /// The file `id` is read: it goes to the service, one file at a time.
    pub fn upload(&mut self, id: u64, bytes: Vec<u8>) -> Vec<String> {
        let Some(file) = self
            .files
            .iter()
            .find(|f| f.id == id && f.error.is_none() && f.path.is_none())
        else {
            return Vec::new();
        };
        let transfer = Transfer::new(id, file.name.clone(), bytes);
        self.transfers.push_back(transfer);
        if self.transfers.len() == 1 {
            self.send_part().into_iter().collect()
        } else {
            Vec::new()
        }
    }

    /// A picture of a window (or of the screen) is taken for the next message: it is in the list,
    /// named `name`, while the service takes it.
    pub fn take_picture(&mut self, window: Option<i64>, name: &str) -> Vec<String> {
        let Some(open) = self.connected_open() else {
            return Vec::new();
        };
        let id = self.add_file(name);
        let fields = json!({"bot": open.bot, "window": window});
        vec![self.request(Asked::Picture { id }, "take_picture", fields)]
    }

    /// The next part of the file that goes, when there is one and a bot is open.
    fn send_part(&mut self) -> Option<String> {
        let bot = self.connected_open()?.bot;
        let transfer = self.transfers.front()?;
        let (id, fields) = (transfer.id, transfer.part(&bot));
        Some(self.request(Asked::Attach { id }, "attach", fields))
    }

    /// The conversations of `bot`, as they were last listed.
    pub fn conversations_of(&self, bot: &str) -> &[Conversation] {
        if self.is_open(bot) {
            &self.conversations
        } else {
            self.listed_of.get(bot).map_or(&[], Vec::as_slice)
        }
    }

    /// The sidebar lists the conversations of `bot`, or no longer does.
    pub fn unfold(&mut self, bot: &str, on: bool) -> Vec<String> {
        if !on {
            self.unfolded.remove(bot);
            return Vec::new();
        }
        // The open bot's are asked for as it opens, and are kept up to date.
        let ask = self.unfolded.insert(bot.to_owned())
            && !self.is_open(bot)
            && self.connection == Connection::Connected;
        if ask {
            vec![self.ask_conversations(bot)]
        } else {
            Vec::new()
        }
    }

    fn is_open(&self, bot: &str) -> bool {
        self.open.as_ref().is_some_and(|open| open.bot == bot)
    }

    /// The person is where something was asked for: in `conversation` of `bot`, or in the one that
    /// was open before the service had said which.
    fn is_here(&self, bot: &str, conversation: Option<&String>) -> bool {
        self.open.as_ref().is_some_and(|open| {
            open.bot == bot
                && (conversation.is_none() || open.conversation.as_ref() == conversation)
        })
    }

    /// The open bot, when there is one and the service can be asked; else the person is told.
    fn connected_open(&mut self) -> Option<Open> {
        let open = self.open.clone()?;
        if self.connection != Connection::Connected {
            self.error = Some("not connected to the service".to_owned());
            return None;
        }
        Some(open)
    }

    /// `bot` and `conversation` of the open conversation, as the requests that name it spell them.
    fn target(&mut self) -> Option<Value> {
        let open = self.connected_open()?;
        let mut fields = json!({"bot": open.bot});
        if let Some(conversation) = open.conversation {
            fields["conversation"] = json!(conversation);
        }
        Some(fields)
    }

    /// A request line with the next id; the id is remembered with what it is for.
    fn request(&mut self, asked: Asked, command: &str, fields: Value) -> String {
        self.next_id += 1;
        let id = self.next_id;
        if let Some(slot) = asked.slot() {
            self.latest.insert(slot, id);
        }
        self.asked.insert(id, asked);
        let mut frame = match fields {
            Value::Object(fields) => fields,
            _ => Map::new(),
        };
        frame.insert("id".to_owned(), id.into());
        frame.insert("type".to_owned(), command.into());
        Value::Object(frame).to_string()
    }

    fn ask_bots(&mut self) -> String {
        self.request(Asked::Bots, "list_bots", json!({}))
    }

    fn ask_projects(&mut self) -> String {
        self.request(Asked::Projects, "list_projects", json!({}))
    }

    fn ask_conversations(&mut self, bot: &str) -> String {
        let asked = Asked::Conversations {
            bot: bot.to_owned(),
        };
        self.request(asked, "list_conversations", json!({"bot": bot}))
    }

    fn ask_attention(&mut self) -> String {
        self.request(Asked::Attention, "list_attention", json!({}))
    }

    /// The open conversation's queue, once its conversation is known.
    fn ask_queue(&mut self) -> Option<String> {
        let open = self.open.clone()?;
        let conversation = open.conversation?;
        let fields = json!({"bot": open.bot, "conversation": conversation});
        let asked = Asked::Queue {
            bot: open.bot,
            conversation,
        };
        Some(self.request(asked, "list_queue", fields))
    }

    /// The open conversation's saved draft (`get_draft`).
    fn ask_draft(&mut self) -> Option<String> {
        let open = self.open.clone()?;
        let mut fields = json!({"bot": open.bot});
        if let Some(conversation) = &open.conversation {
            fields["conversation"] = json!(conversation);
        }
        let asked = Asked::Draft {
            bot: open.bot,
            conversation: open.conversation,
        };
        Some(self.request(asked, "get_draft", fields))
    }

    /// Asks for `resource` again, if a screen still wants it.
    fn refetch(&mut self, key: &str) -> Option<String> {
        let resource = self.pages.watched().into_iter().find(|r| r.key == key)?;
        Some(self.fetch(&resource))
    }

    fn fetch(&mut self, resource: &Resource) -> String {
        let asked = Asked::Fetch {
            key: resource.key.clone(),
        };
        let line = self.request(asked, resource.command, resource.fields.clone());
        self.pages.asked(&resource.key, self.next_id);
        line
    }

    /// The id of the request made last.
    pub fn last_request(&self) -> u64 {
        self.next_id
    }

    /// A screen wants `resource` kept as the service says it is: asked now, and again whenever one
    /// of the frames it names says it changed (and on a new connection). The reply is
    /// `pages.value(key)`.
    pub fn watch(&mut self, resource: Resource) -> Vec<String> {
        self.pages.watch(resource.clone());
        if self.connection == Connection::Connected {
            vec![self.fetch(&resource)]
        } else {
            Vec::new()
        }
    }

    /// The screen that watched `prefix...` is left.
    pub fn unwatch(&mut self, prefix: &str) {
        self.pages.unwatch(prefix);
    }

    /// A request whose reply is kept under `key` but that is asked only when the screen says so
    /// (a search, a file of a change): the newest wins.
    pub fn read_now(&mut self, key: &str, command: &'static str, fields: Value) -> Vec<String> {
        if self.connection != Connection::Connected {
            return Vec::new();
        }
        self.pages.saves.clear(key);
        let resource = Resource::new(key, command, fields, &[]);
        vec![self.fetch(&resource)]
    }

    /// A change the person made: `command` is sent, its outcome is `pages.saves` under `key`, and
    /// the resources named by `then` are asked again when it went. Refused at once while there is
    /// no connection.
    pub fn run(&mut self, key: &str, command: &str, fields: Value, then: &[&str]) -> Vec<String> {
        self.run_with(key, command, fields, then, false)
    }

    /// A sign-in (`sign_in_chatgpt`, `sign_in_connector`): as `run`, and the address the service
    /// answers with is put in `links` for the window to open in the browser.
    pub fn sign_in(&mut self, key: &str, command: &str, fields: Value) -> Vec<String> {
        self.run_with(key, command, fields, &[], true)
    }

    fn run_with(
        &mut self,
        key: &str,
        command: &str,
        fields: Value,
        then: &[&str],
        opens: bool,
    ) -> Vec<String> {
        if self.connection != Connection::Connected {
            let failure = Failure {
                message: "there is no connection to the service".to_owned(),
                code: "unavailable".to_owned(),
            };
            self.pages.saves.failed(key, failure);
            return Vec::new();
        }
        self.pages.saves.start(key);
        self.pages.saves.clear(key);
        let asked = Asked::Run {
            key: key.to_owned(),
            then: then.iter().map(|s| (*s).to_owned()).collect(),
            opens,
        };
        vec![self.request(asked, command, fields)]
    }

    /// Reads the open bot's `conversation` (again), or its current one; what comes meanwhile is
    /// kept for its reply.
    fn ask_open(&mut self, conversation: Option<String>) -> String {
        let open = self.open.as_ref().expect("a conversation is open");
        let mut fields = json!({"bot": open.bot, "limit": PAGE});
        if let Some(conversation) = conversation {
            fields["conversation"] = json!(conversation);
        }
        self.opening = true;
        self.live.clear();
        self.request(Asked::Open, "open_bot", fields)
    }

    /// The service's own `hello`, which starts every connection, the first and each one after it.
    fn service_hello(&mut self, frame: &Value) -> Vec<String> {
        if let Some(protocols) = frame["protocols"].as_array()
            && !protocols.iter().any(|p| p.as_u64() == Some(PROTOCOL))
        {
            self.error = Some("the service does not speak this window's protocol".to_owned());
            return Vec::new();
        }
        // Nothing asked on the old connection is answered on this one.
        self.connection = Connection::Connecting;
        self.service_version = frame
            .get("version")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_owned);
        let from = self.lost.len();
        self.lost
            .extend(self.asked.drain().filter_map(|(_, asked)| match asked {
                Asked::Send(message) | Asked::Prompt(message) => Some(message),
                Asked::Rewind { follow } => Some(follow.message),
                Asked::SaveDraft(place) => {
                    self.unsaved.insert(place);
                    None
                }
                _ => None,
            }));
        self.lost[from..].sort_by_key(|m| m.id);
        self.latest.clear();
        self.pages.reset();
        self.opening = false;
        self.live.clear();
        self.answering.clear();
        // A file on its way was lost with the connection.
        self.transfers.clear();
        for file in &mut self.files {
            if file.path.is_none() && file.error.is_none() {
                file.error = Some("the connection to the service was lost".to_owned());
            }
        }
        self.error = None;
        vec![self.request(Asked::Hello, "hello", json!({"protocol": PROTOCOL}))]
    }

    fn response(&mut self, response: Response<'_>) -> Vec<String> {
        let Some(id) = response.id else {
            return Vec::new();
        };
        let Some(asked) = self.asked.remove(&id) else {
            return Vec::new();
        };
        // A reply to a request that was asked again since says nothing of the present.
        if let Some(slot) = asked.slot()
            && self.latest.get(&slot) != Some(&id)
        {
            return Vec::new();
        }
        if matches!(asked, Asked::Open) {
            self.opening = false;
        }
        if response.success != true {
            let text = response
                .error
                .as_str()
                .unwrap_or("the service refused the request");
            let failure = Failure {
                message: text.to_owned(),
                code: response.code.as_str().unwrap_or_default().to_owned(),
            };
            // A screen's own reads and changes say so by their controls, not in the window's banner.
            match &asked {
                Asked::Fetch { key } => {
                    self.pages.take(key, id, Err(failure));
                    return Vec::new();
                }
                Asked::Run { key, .. } => {
                    self.pages.saves.failed(key, failure);
                    return Vec::new();
                }
                // The page that was not read can be asked for again; the words are the window's.
                Asked::Older { .. } => {
                    self.paging = false;
                    self.error = Some(text.to_owned());
                    return Vec::new();
                }
                _ => {}
            }
            self.live.clear();
            match &asked {
                // A refused answer leaves the question open: it may be answered again.
                Asked::Answer { question } => {
                    self.answering.remove(question);
                }
                // The file says so itself, and the next one goes.
                Asked::Attach { id } => {
                    self.fail_file(*id, text);
                    if self.transfers.front().is_some_and(|t| t.id == *id) {
                        self.transfers.pop_front();
                    }
                    return self.send_part().into_iter().collect();
                }
                Asked::Picture { id } => {
                    self.fail_file(*id, text);
                    return Vec::new();
                }
                Asked::Models => {
                    self.models_error = Some(text.to_owned());
                    return Vec::new();
                }
                Asked::ContextReport { bot, conversation } => {
                    let here = self.open.as_ref().is_some_and(|open| {
                        open.bot == *bot
                            && conversation
                                .as_deref()
                                .is_none_or(|c| open.conversation.as_deref() == Some(c))
                    });
                    if here {
                        self.context_report_loading = false;
                        self.context_report_error = Some(text.to_owned());
                    }
                    return Vec::new();
                }
                Asked::Draft { .. } | Asked::SaveDraft(_) | Asked::Quiet => {
                    return Vec::new();
                }
                // The message to replace is there still: only what the person wrote is given back.
                Asked::Rewind { follow } => {
                    self.keep_sending(|s| s.id != id);
                    if follow.message.edit {
                        self.returned.push(follow.message.clone());
                    }
                }
                Asked::Send(message) | Asked::Prompt(message) => {
                    self.keep_sending(|s| s.id != id);
                    if message.nonce.is_some() {
                        self.queue
                            .retain(|q| Some(&q.nonce) != message.nonce.as_ref());
                    }
                    self.returned.push(message.clone());
                }
                _ => {}
            }
            self.error = Some(text.to_owned());
            return Vec::new();
        }
        let data = response.data.map_or("null", |data| data.get());
        match asked {
            Asked::Hello => {
                self.connection = Connection::Connected;
                (self.listed, self.bots_came, self.projects_came) = (false, false, false);
                // The drafts first: what is read after them has them.
                let mut lines: Vec<String> = std::mem::take(&mut self.unsaved)
                    .into_iter()
                    .filter_map(|place| self.save_draft(place))
                    .collect();
                lines.extend([self.ask_bots(), self.ask_projects(), self.ask_attention()]);
                if let Some(open) = self.open.clone() {
                    lines.push(self.ask_open(open.conversation));
                    lines.push(self.ask_conversations(&open.bot));
                }
                for resource in self.pages.watched() {
                    lines.push(self.fetch(&resource));
                }
                lines
            }
            Asked::Bots => {
                if let Some(listed) = self.read::<Listed>("list_bots", data) {
                    self.bots = listed.bots;
                }
                let first = !std::mem::replace(&mut self.bots_came, true);
                self.listed = self.bots_came && self.projects_came;
                let known = |id: &String| self.bots.iter().any(|b| b.id == *id);
                let unfolded: Vec<String> = (self.unfolded.iter())
                    .filter(|id| first && known(id) && !self.is_open(id))
                    .cloned()
                    .collect();
                (unfolded.iter())
                    .map(|id| self.ask_conversations(id))
                    .collect()
            }
            Asked::Projects => {
                if let Some(listed) = self.read::<Listed>("list_projects", data) {
                    self.projects = listed.projects;
                }
                self.projects_came = true;
                self.listed = self.bots_came && self.projects_came;
                Vec::new()
            }
            Asked::Conversations { bot } => {
                let here = self.is_open(&bot);
                if (here || self.unfolded.contains(&bot))
                    && let Some(listed) = self.read::<Listed>("list_conversations", data)
                {
                    if here {
                        self.conversations = listed.conversations;
                    } else {
                        self.listed_of.insert(bot, listed.conversations);
                    }
                }
                Vec::new()
            }
            Asked::Open => {
                // `live` holds what came since the request; `opened` weighs it against the history.
                if let Some(opened) = self.read::<Opened>("open_bot", data) {
                    self.opened(opened);
                }
                Vec::new()
            }
            Asked::Older {
                conversation,
                before,
            } => {
                self.paging = false;
                if let Some(opened) = self.read::<Opened>("open_bot", data) {
                    self.older_came(&conversation, before, opened);
                }
                Vec::new()
            }
            Asked::NewConversation { bot, conversation } => {
                if !self.is_here(&bot, conversation.as_ref()) {
                    return Vec::new();
                }
                let Some(made) = self.read::<Made>("new_conversation", data) else {
                    return Vec::new();
                };
                self.made = true;
                self.open(&bot, Some(&made.conversation))
            }
            Asked::Rewind { follow } => {
                let Follow {
                    command,
                    fields,
                    mut message,
                } = follow;
                message.id = self.next_id + 1;
                message.instead = None;
                for sent in self.sending.iter_mut().filter(|s| s.id == id) {
                    sent.id = message.id;
                }
                let (bot, conversation) = (message.bot.clone(), message.conversation.clone());
                let mut lines = vec![self.request(Asked::Prompt(message), command, fields)];
                lines.extend(self.draft_again(&bot, conversation.as_deref()));
                lines
            }
            Asked::Send(message) | Asked::Prompt(message) => {
                let Unsent {
                    bot,
                    conversation,
                    nonce,
                    text,
                    ..
                } = message;
                let taken = match nonce {
                    None => self.steer_taken((bot, conversation)),
                    Some(_) => None,
                };
                let queued =
                    serde_json::from_str::<Value>(data).is_ok_and(|reply| reply["queued"] == true);
                let shown = self.sending.iter().any(|s| s.id == id);
                if queued && shown {
                    self.keep_sending(|s| s.id != id);
                    // The list that `queue_changed` asked for is still on its way.
                    if let Some(nonce) = nonce.filter(|n| self.queue.iter().all(|q| q.nonce != *n))
                    {
                        self.queue.push(Queued {
                            nonce,
                            text,
                            mode: None,
                        });
                    }
                } else if nonce.is_none() && !self.running {
                    // The turn it was put into is over: the service queued it, or it is in.
                    self.keep_sending(|s| s.id != id);
                }
                taken.into_iter().collect()
            }
            Asked::Fork {
                bot,
                conversation,
                text,
            } => {
                let Some(made) = self.read::<Made>("rewind", data) else {
                    return Vec::new();
                };
                self.returned.push(Unsent {
                    id,
                    bot: bot.clone(),
                    conversation: Some(made.conversation.clone()),
                    nonce: None,
                    text,
                    after: 0,
                    instead: None,
                    edit: false,
                });
                // The person may have gone elsewhere: then it is in the list, and nothing moves.
                if self.is_here(&bot, conversation.as_ref()) {
                    self.forked = Some((bot, made.conversation));
                }
                Vec::new()
            }
            Asked::Compact => {
                self.compacted = true;
                Vec::new()
            }
            Asked::Export { bot, conversation } => {
                let here = self.open.as_ref().is_some_and(|open| {
                    open.bot == bot
                        && open.conversation.as_deref().unwrap_or_default() == conversation
                });
                if here && let Some(saved) = self.read::<Saved>("export_chat", data) {
                    self.saved = Some(saved.path);
                }
                Vec::new()
            }
            Asked::Models => {
                if let Some(listed) = self.read::<ModelList>("list_models", data) {
                    self.models = listed.models;
                    self.models_error = None;
                }
                Vec::new()
            }
            Asked::Attach { id } => {
                if self.transfers.front().is_none_or(|t| t.id != id) {
                    return Vec::new();
                }
                let Some(reply) = self.read::<Stored>("attach", data) else {
                    return Vec::new();
                };
                if let Some(path) = reply.path {
                    if let Some(file) = self.files.iter_mut().find(|f| f.id == id) {
                        file.path = Some(path);
                    }
                    self.transfers.pop_front();
                } else if reply.upload.is_some() {
                    if let Some(front) = self.transfers.front_mut() {
                        front.sent(reply.upload);
                    }
                } else {
                    self.fail_file(id, "the service did not say where it put the file");
                    self.transfers.pop_front();
                }
                self.send_part().into_iter().collect()
            }
            Asked::Picture { id } => {
                match self
                    .read::<Stored>("take_picture", data)
                    .and_then(|r| r.path)
                {
                    Some(path) => {
                        if let Some(file) = self.files.iter_mut().find(|f| f.id == id) {
                            file.path = Some(path);
                        }
                    }
                    None => self.fail_file(id, "the service did not say where it put the picture"),
                }
                Vec::new()
            }
            Asked::Queue { bot, conversation } => {
                let here = self.open.as_ref().is_some_and(|open| {
                    open.bot == bot && open.conversation.as_deref() == Some(&conversation)
                });
                if here && let Some(waiting) = self.read::<Waiting>("list_queue", data) {
                    self.queue = waiting.queue;
                    self.queue_paused = waiting.queue_paused;
                }
                Vec::new()
            }
            Asked::ContextReport { bot, conversation } => {
                let here = self.open.as_ref().is_some_and(|open| {
                    open.bot == bot
                        && conversation
                            .as_deref()
                            .is_none_or(|c| open.conversation.as_deref() == Some(c))
                });
                if here {
                    self.context_report_loading = false;
                    if let Some(report) = self.read::<ContextReport>("context_report", data) {
                        self.context_report = Some(report);
                        self.context_report_error = None;
                    }
                }
                Vec::new()
            }
            Asked::Draft { bot, conversation } => {
                let here = self.open.as_ref().is_some_and(|open| {
                    open.bot == bot
                        && conversation
                            .as_deref()
                            .is_none_or(|c| open.conversation.as_deref() == Some(c))
                });
                if here && let Some(reply) = self.read::<DraftReply>("get_draft", data) {
                    let conversation = self.open.as_ref().and_then(|o| o.conversation.clone());
                    self.draft_came(&conversation.unwrap_or_default(), Some(reply.draft));
                }
                Vec::new()
            }
            Asked::ResumeQueue { bot } => {
                if self.is_open(&bot) {
                    self.queue_paused = false;
                }
                Vec::new()
            }
            Asked::Attention => {
                if let Some(mut listed) = self.read::<Items>("list_attention", data) {
                    for item in &mut listed.items {
                        let was = self.at_work(&item.bot, &item.conversation);
                        for helper in &mut item.agents {
                            helper.stopping = was
                                .and_then(|i| i.helper(&helper.agent))
                                .is_some_and(|h| h.stopping);
                        }
                    }
                    self.attention = Some(listed.items);
                }
                Vec::new()
            }
            Asked::Answer { question } => {
                // What the service says next replaces the list; until then the card is not shown.
                for item in self.attention.iter_mut().flatten() {
                    item.questions.retain(|q| q.question != question);
                }
                Vec::new()
            }
            Asked::Fetch { key } => {
                let value = serde_json::from_str(data).unwrap_or(Value::Null);
                self.pages.take(&key, id, Ok(value));
                Vec::new()
            }
            Asked::Run { key, then, opens } => {
                let value: Value = serde_json::from_str(data).unwrap_or(Value::Null);
                if opens && let Some(url) = value["url"].as_str() {
                    self.links.push(url.to_owned());
                }
                self.pages.saves.done(&key, value);
                then.iter().filter_map(|key| self.refetch(key)).collect()
            }
            Asked::Other | Asked::SaveDraft(_) | Asked::Quiet => Vec::new(),
        }
    }

    /// The data of a reply, or the person's error text when it is not what the command gives.
    fn read<T: DeserializeOwned>(&mut self, command: &str, data: &str) -> Option<T> {
        match serde_json::from_str(data) {
            Ok(read) => Some(read),
            Err(e) => {
                self.error = Some(format!("the answer to {command} was not understood: {e}"));
                None
            }
        }
    }

    /// The history of the open conversation has come.
    fn opened(&mut self, opened: Opened) {
        let Opened {
            conversation,
            mut history,
            more,
            questions,
            queue,
            queue_paused,
            draft,
        } = opened;
        // What came while the reply was awaited may be in it or not.
        for (of, row) in std::mem::take(&mut self.live) {
            if of == conversation && row.seq > history.last {
                history.take(&row);
            }
        }
        self.items = history.items;
        let unread = history.first.filter(|_| more);
        self.settle_sending(&conversation, &queue, history.running, unread);
        self.revision += 1;
        self.context = history.context;
        self.running = history.running;
        self.more = more;
        self.oldest = history.first;
        self.paging = false;
        self.late = history.late;
        self.questions = questions;
        self.answering
            .retain(|asked, _| self.questions.iter().any(|q| q.question == *asked));
        self.queue = queue;
        self.queue_paused = queue_paused;
        self.draft_came(&conversation, draft);
        self.loaded = true;
        if let Some(open) = &mut self.open {
            // Another device made it the current one: what was asked for here goes on here.
            for asked in self.asked.values_mut() {
                if let Asked::NewConversation {
                    bot,
                    conversation: at,
                } = asked
                    && *bot == open.bot
                    && *at == open.conversation
                {
                    *at = Some(conversation.clone());
                }
            }
            open.conversation = Some(conversation);
        }
    }

    /// `conversation` has been read, and its queue. What a lost connection took and is in neither goes
    /// back to the person. Of `sending` there stays what is still to be answered, and a steer the
    /// running turn has yet to take.
    fn settle_sending(
        &mut self,
        conversation: &str,
        queue: &[Queued],
        running: bool,
        unread: Option<i64>,
    ) {
        let bot = self.open.as_ref().map_or("", |open| open.bot.as_str());
        let mut gone = Vec::new();
        for mut message in (self.lost).extract_if(.., |m| m.is_for(bot, conversation)) {
            gone.push(message.id);
            if message.replaced_is_in(&self.items, unread) {
                // The words of a Retry are those of the message that is there.
                if !message.edit {
                    continue;
                }
            } else if message.instead.take().is_none() && message.is_in(&self.items, queue) {
                continue;
            }
            self.returned.push(message);
        }
        for sent in std::mem::take(&mut self.sending) {
            self.sending_revision += 1;
            let stays = match self.asked.get(&sent.id) {
                Some(
                    Asked::Send(m)
                    | Asked::Prompt(m)
                    | Asked::Rewind {
                        follow: Follow { message: m, .. },
                    },
                ) => m.is_for(bot, conversation) && !m.is_in(&self.items, queue),
                _ => sent.nonce.is_none() && running && !gone.contains(&sent.id),
            };
            if stays {
                self.sending.push(sent);
            }
        }
    }

    /// Asks for the page of entries before the oldest one read, while there is one and none is
    /// asked for (`open_bot` with `before`, as the page's `older`).
    pub fn older(&mut self) -> Vec<String> {
        let (Some(open), Some(before)) = (&self.open, self.oldest) else {
            return Vec::new();
        };
        let Some(conversation) = open.conversation.clone() else {
            return Vec::new();
        };
        if !self.more || self.paging || !self.loaded || self.connection != Connection::Connected {
            return Vec::new();
        }
        self.paging = true;
        let fields = json!({"bot": open.bot, "conversation": conversation, "limit": PAGE,
            "before": before});
        let asked = Asked::Older {
            conversation,
            before,
        };
        vec![self.request(asked, "open_bot", fields)]
    }

    /// An older page has come: in front of the items, unless the conversation, or the page that
    /// was read first, is no longer the one it was asked for.
    fn older_came(&mut self, asked: &str, before: i64, opened: Opened) {
        let Opened {
            conversation,
            history,
            more,
            ..
        } = opened;
        let same = self
            .open
            .as_ref()
            .is_some_and(|o| o.conversation.as_deref() == Some(asked));
        if !same || conversation != asked || self.oldest != Some(before) {
            return;
        }
        let History {
            items,
            first,
            context,
            late,
            ..
        } = history;
        let kept = std::mem::take(&mut self.late);
        let mut still = chat::prepend(&mut self.items, items, kept);
        still.extend(late);
        self.late = still;
        self.revision += 1;
        if self.context.is_none() {
            self.context = context;
        }
        self.oldest = first.or(self.oldest);
        self.more = more && first.is_some();
    }

    /// An entry of a conversation: shown if it is the open one's.
    fn transcript(&mut self, frame: &Value) {
        let Some(open) = &self.open else {
            return;
        };
        if frame["bot"].as_str() != Some(&open.bot) {
            return;
        }
        let Some(of) = frame["conversation"].as_str().map(str::to_owned) else {
            return;
        };
        let Ok(row) = Row::deserialize(frame) else {
            return;
        };
        if self.opening {
            // The conversation may not be known yet; the reply sorts it out.
            if open.conversation.as_deref().is_none_or(|open| open == of) {
                self.live.push((of, row));
            }
        } else if open.conversation.as_deref() == Some(&of) {
            if let Some(running) = turn_runs(&row) {
                self.running = running;
            }
            // History holds every question ever asked; one that comes now is open.
            if let Entry::Question(question) = &row.entry {
                self.questions.push(question.clone());
            }
            if let Some(full) = chat::fullness_of(&row) {
                self.context = Some(full);
            }
            match &row.entry {
                Entry::Prompt { nonce, .. } => {
                    self.queue.retain(|q| q.nonce != *nonce);
                    self.keep_sending(|s| s.nonce.as_ref() != Some(nonce));
                }
                Entry::Steered { text } => {
                    let at = (self.sending.iter())
                        .position(|s| s.nonce.is_none() && s.text.trim() == text.trim());
                    if let Some(at) = at {
                        self.sending.remove(at);
                        self.sending_revision += 1;
                    }
                }
                // What the bot did not take before its turn ended waits in the queue.
                Entry::TurnEnd { .. } => {
                    let asked = std::mem::take(&mut self.asked);
                    self.keep_sending(|s| s.nonce.is_some() || asked.contains_key(&s.id));
                    self.asked = asked;
                }
                _ => {}
            }
            chat::push(&mut self.items, &row);
            self.revision += 1;
        }
    }
}

/// What an entry says of the turn: it began (`true`) or ended (`false`); `None` for any other.
fn turn_runs(row: &Row) -> Option<bool> {
    match row.entry {
        Entry::TurnStart { .. } => Some(true),
        Entry::TurnEnd { .. } => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The service's `hello` and its reply to the window's: a connected state.
    fn connected() -> State {
        let mut state = State::new();
        let sent = state.line(r#"{"type":"hello","app":"appd","protocols":[1],"pid":7}"#);
        assert_eq!(sent.len(), 1);
        let hello = request(&sent[0]);
        assert_eq!(hello["type"], "hello");
        assert_eq!(hello["protocol"], 1);
        let asked = state.line(&ok(&hello, json!({"protocol": 1})));
        assert_eq!(
            commands(&asked),
            ["list_bots", "list_projects", "list_attention"]
        );
        state
    }

    fn request(line: &str) -> Value {
        serde_json::from_str(line).unwrap()
    }

    fn commands(lines: &[String]) -> Vec<String> {
        lines
            .iter()
            .map(|line| request(line)["type"].as_str().unwrap().to_owned())
            .collect()
    }

    /// The one request of `command` among `lines`.
    fn find(lines: &[String], command: &str) -> Value {
        let mut found = lines
            .iter()
            .map(|l| request(l))
            .filter(|r| r["type"] == command);
        let one = found
            .next()
            .unwrap_or_else(|| panic!("no {command} in {lines:?}"));
        assert!(found.next().is_none(), "two {command} in {lines:?}");
        one
    }

    fn ok(request: &Value, data: Value) -> String {
        json!({"id": request["id"], "type": "response", "command": request["type"], "success": true, "data": data})
            .to_string()
    }

    fn refused(request: &Value, error: &str) -> String {
        json!({"id": request["id"], "type": "response", "command": request["type"], "success": false, "error": error, "code": "bad_request"})
            .to_string()
    }

    fn row(conversation: &str, seq: i64, entry: Value) -> String {
        json!({"type": "transcript", "bot": "b1", "conversation": conversation, "seq": seq, "at": seq * 1000, "entry": entry})
            .to_string()
    }

    fn entry(seq: i64, entry: Value) -> Value {
        json!({"seq": seq, "at": seq * 1000, "entry": entry})
    }

    fn history(conversation: &str, entries: Vec<Value>) -> Value {
        json!({"bot": {"id": "b1"}, "conversation": conversation, "history": entries, "more": false, "questions": [], "queue": []})
    }

    /// What goes back into the message box.
    fn given_back(state: &mut State) -> Vec<String> {
        (state.take_returned().into_iter())
            .map(|m| m.text)
            .collect()
    }

    /// Connected, with bot `b1` open at conversation `c1` holding the prompt `hi`.
    fn opened() -> State {
        let mut state = connected();
        let sent = state.open("b1", Some("c1"));
        let open = find(&sent, "open_bot");
        let prompt = entry(1, json!({"type": "prompt", "nonce": "n0", "text": "hi"}));
        state.line(&ok(&open, history("c1", vec![prompt])));
        state
    }

    fn texts(state: &State) -> Vec<String> {
        state
            .items
            .iter()
            .map(|item| match item {
                Item::User(said) => format!("user: {}", said.text),
                Item::Reply { text, .. } => format!("reply: {text}"),
                other => other.kind().to_owned(),
            })
            .collect()
    }

    /// `opened`, but the history begins at entry 5 and the service has older ones.
    fn opened_with_more() -> State {
        let mut state = connected();
        let sent = state.open("b1", Some("c1"));
        let open = find(&sent, "open_bot");
        let entries = vec![
            entry(5, json!({"type": "text", "delta": " and so on."})),
            entry(
                6,
                json!({"type": "tool_end", "call": "t1", "output": "ok", "isError": false}),
            ),
            entry(7, json!({"type": "turn_end", "reason": "done"})),
            entry(
                8,
                json!({"type": "prompt", "nonce": "n2", "text": "newest"}),
            ),
        ];
        let mut data = history("c1", entries);
        data["more"] = json!(true);
        state.line(&ok(&open, data));
        state
    }

    fn older_page() -> Vec<Value> {
        vec![
            entry(1, json!({"type": "prompt", "nonce": "n1", "text": "first"})),
            entry(2, json!({"type": "turn_start", "nonce": "n1"})),
            entry(
                3,
                json!({"type": "tool_start", "call": "t1", "tool": "read", "args": {}}),
            ),
            entry(4, json!({"type": "text", "delta": "The start"})),
        ]
    }

    #[test]
    fn the_page_before_the_oldest_entry_is_asked_for_with_before_and_goes_in_front() {
        let mut state = opened_with_more();
        assert_eq!(state.oldest, Some(5));
        assert!(state.more);
        let sent = state.older();
        let ask = find(&sent, "open_bot");
        assert_eq!(ask["bot"], "b1");
        assert_eq!(ask["conversation"], "c1");
        assert_eq!(ask["before"], 5);
        assert_eq!(ask["limit"], PAGE);
        // Asked once: the reply is awaited.
        assert!(state.paging);
        assert!(state.older().is_empty());
        let mut data = history("c1", older_page());
        data["more"] = json!(true);
        state.line(&ok(&ask, data));
        assert!(!state.paging);
        assert!(state.more, "the service says there is more");
        assert_eq!(state.oldest, Some(1));
        // In order; the reply that goes on across the join is one item; the end of the call and
        // of the turn that were in the newer page are applied to the older one.
        assert_eq!(
            texts(&state),
            [
                "user: first",
                "tool",
                "reply: The start and so on.",
                "user: newest"
            ]
        );
        let Item::Tool(call) = &state.items[1] else {
            panic!("a call")
        };
        assert_eq!(call.output.as_deref(), Some("ok"));
        let Item::User(first) = &state.items[0] else {
            panic!("a message")
        };
        assert_eq!(
            first.took,
            Some(5000),
            "the turn began at 2 s and ended at 7 s"
        );
        // Another page is asked for from the new oldest entry.
        let again = state.older();
        assert_eq!(find(&again, "open_bot")["before"], 1);
    }

    #[test]
    fn the_last_page_says_there_is_no_more_and_nothing_is_asked_after_it() {
        let mut state = opened_with_more();
        let ask = find(&state.older(), "open_bot");
        state.line(&ok(&ask, history("c1", older_page())));
        assert!(!state.more);
        assert!(state.older().is_empty());
    }

    #[test]
    fn a_page_of_another_conversation_or_after_a_new_read_is_dropped() {
        let mut state = opened_with_more();
        let ask = find(&state.older(), "open_bot");
        // Another conversation is shown before the page comes.
        let sent = state.open("b1", Some("c2"));
        assert!(!state.paging);
        state.line(&ok(&ask, history("c1", older_page())));
        assert!(state.items.is_empty(), "nothing of c1 is put in c2");
        assert!(state.oldest.is_none());
        let open = find(&sent, "open_bot");
        state.line(&ok(
            &open,
            history(
                "c2",
                vec![entry(
                    9,
                    json!({"type": "prompt", "nonce": "m", "text": "other"}),
                )],
            ),
        ));
        assert_eq!(texts(&state), ["user: other"]);
        // A page asked for the same conversation but before an entry that is no longer the oldest.
        let mut state = opened_with_more();
        let ask = find(&state.older(), "open_bot");
        let mut again = history(
            "c1",
            vec![entry(
                6,
                json!({"type": "prompt", "nonce": "z", "text": "z"}),
            )],
        );
        again["more"] = json!(false);
        let sent = state.open("b1", Some("c1"));
        state.line(&ok(&find(&sent, "open_bot"), again));
        state.line(&ok(&ask, history("c1", older_page())));
        assert_eq!(texts(&state), ["user: z"], "the stale page is not put in");
    }

    #[test]
    fn a_refused_page_says_why_and_may_be_asked_for_again() {
        let mut state = opened_with_more();
        let ask = find(&state.older(), "open_bot");
        state.line(&refused(&ask, "no such conversation"));
        assert!(!state.paging);
        assert_eq!(state.error.as_deref(), Some("no such conversation"));
        assert_eq!(state.items.len(), 2, "what was read stays");
        assert_eq!(find(&state.older(), "open_bot")["before"], 5);
    }

    #[test]
    fn bots_and_projects_appear_after_hello() {
        let mut state = State::new();
        assert_eq!(state.connection, Connection::Connecting);
        let sent = state.line(r#"{"type":"hello","app":"appd","protocols":[1],"pid":7}"#);
        let hello = request(&sent[0]);
        assert_eq!(hello["type"], "hello");
        // Until the service takes the hello, nothing else is asked.
        assert_eq!(state.connection, Connection::Connecting);

        let asked = state.line(&ok(&hello, json!({"protocol": 1})));
        assert_eq!(state.connection, Connection::Connected);
        let bots = find(&asked, "list_bots");
        let projects = find(&asked, "list_projects");
        assert!(!state.listed);
        // The replies come in the other order, and the page's fields the window does not know are ignored.
        state.line(&ok(
            &projects,
            json!({"projects": [{"id": "p1", "name": "Work", "folder": "/w", "bots": ["b1"], "lead": "b1", "later": 1}]}),
        ));
        assert!(!state.listed, "the bots have not come");
        state.line(&ok(
            &bots,
            json!({"bots": [
                {"id": "b1", "name": "Ann", "busy": true, "project": {"id": "p1", "name": "Work"}, "newThing": 1},
                {"id": "b2", "name": "Bo", "model": "m", "network": ["a.example"], "stepLimit": 100},
            ]}),
        ));
        assert!(state.listed);
        let names: Vec<_> = state.bots.iter().map(|b| b.name.as_str()).collect();
        assert_eq!(names, ["Ann", "Bo"]);
        assert!(state.bots[0].busy);
        assert_eq!(state.bots[0].project.as_ref().unwrap().name, "Work");
        assert_eq!(state.bots[1].model.as_deref(), Some("m"));
        assert_eq!(
            state.bots[1].network.as_deref(),
            Some(&["a.example".to_owned()][..])
        );
        assert_eq!(state.bots[1].step_limit, 100);
        assert_eq!(state.projects[0].name, "Work");
        assert_eq!(state.projects[0].bots, ["b1"]);
        assert_eq!(state.projects[0].lead.as_deref(), Some("b1"));
        assert_eq!(state.error, None);
    }

    #[test]
    fn a_change_of_bots_or_projects_is_read_again() {
        let mut state = connected();
        let asked = state.line(r#"{"type":"bots_changed"}"#);
        // The list of what needs the person is read again with it.
        assert_eq!(commands(&asked), ["list_bots", "list_attention"]);
        state.line(&ok(
            &request(&asked[0]),
            json!({"bots": [{"id": "b1", "name": "New"}]}),
        ));
        assert_eq!(state.bots[0].name, "New");

        // A project's change moves its bots too, as the page reads both.
        let asked = state.line(r#"{"type":"projects_changed"}"#);
        assert_eq!(commands(&asked), ["list_bots", "list_projects"]);
        state.line(&ok(
            &find(&asked, "list_projects"),
            json!({"projects": [{"id": "p", "name": "P"}]}),
        ));
        assert_eq!(state.projects[0].name, "P");
    }

    #[test]
    fn the_newest_list_wins_even_when_an_older_reply_comes_last() {
        let mut state = connected();
        let old = request(&state.line(r#"{"type":"bots_changed"}"#)[0]);
        let new = request(&state.line(r#"{"type":"bots_changed"}"#)[0]);
        state.line(&ok(&new, json!({"bots": [{"id": "b1", "name": "Newer"}]})));
        state.line(&ok(&old, json!({"bots": [{"id": "b1", "name": "Older"}]})));
        assert_eq!(state.bots[0].name, "Newer");
    }

    #[test]
    fn opening_a_bot_shows_its_history() {
        let mut state = connected();
        let sent = state.open("b1", None);
        assert_eq!(commands(&sent), ["open_bot", "list_conversations"]);
        assert!(!state.loaded);
        let open = find(&sent, "open_bot");
        assert_eq!(open["bot"], "b1");
        assert!(open.get("conversation").is_none());
        assert_eq!(find(&sent, "list_conversations")["bot"], "b1");

        let entries = vec![
            entry(1, json!({"type": "prompt", "nonce": "n1", "text": "hello"})),
            entry(2, json!({"type": "turn_start", "nonce": "n1"})),
            entry(3, json!({"type": "text", "delta": "Hi "})),
            entry(4, json!({"type": "text", "delta": "there"})),
            entry(5, json!({"type": "turn_end", "reason": "aborted"})),
        ];
        state.line(&ok(&open, history("c9", entries)));
        assert_eq!(texts(&state), ["user: hello", "reply: Hi there", "ended"]);
        assert!(state.loaded);
        assert!(!state.running);
        // The service says which conversation the bot's current one is.
        assert_eq!(
            state.open,
            Some(Open {
                bot: "b1".into(),
                conversation: Some("c9".into())
            })
        );

        let conversations = json!({"conversations": [
            {"id": "c9", "bot": "b1", "createdAt": 1, "touchedAt": 2, "title": "Greeting", "name": "", "pinned": false, "archived": false, "busy": false, "extra": 0}
        ], "current": "c9"});
        state.line(&ok(&find(&sent, "list_conversations"), conversations));
        assert_eq!(state.conversations[0].title, "Greeting");
    }

    #[test]
    fn a_turn_that_has_begun_and_not_ended_is_running() {
        let mut state = connected();
        let sent = state.open("b1", Some("c1"));
        let entries = vec![
            entry(1, json!({"type": "prompt", "nonce": "n1", "text": "go"})),
            entry(2, json!({"type": "turn_start", "nonce": "n1"})),
        ];
        state.line(&ok(&find(&sent, "open_bot"), history("c1", entries)));
        assert!(state.running);
        state.line(&row(
            "c1",
            3,
            json!({"type": "turn_end", "reason": "aborted"}),
        ));
        assert!(!state.running);
    }

    #[test]
    fn a_streamed_reply_appears_in_order() {
        let mut state = opened();
        let events = [
            row(
                "c1",
                2,
                json!({"type": "prompt", "nonce": "n1", "text": "tell me"}),
            ),
            row("c1", 3, json!({"type": "turn_start", "nonce": "n1"})),
        ];
        for event in &events {
            assert!(state.line(event).is_empty());
        }
        assert!(state.running);
        for (seq, delta) in [(4, "one "), (5, "two "), (6, "three")] {
            state.line(&row("c1", seq, json!({"type": "text", "delta": delta})));
            assert!(state.running);
        }
        assert_eq!(
            texts(&state),
            ["user: hi", "user: tell me", "reply: one two three"]
        );
        state.line(&row(
            "c1",
            7,
            json!({"type": "turn_end", "reason": "aborted"}),
        ));
        assert!(!state.running);
        assert_eq!(texts(&state).last().unwrap(), "ended");
    }

    #[test]
    fn an_event_of_another_conversation_or_bot_is_not_shown() {
        let mut state = opened();
        state.line(&row("c2", 2, json!({"type": "text", "delta": "elsewhere"})));
        state.line(
            &json!({"type": "transcript", "bot": "b2", "conversation": "c1", "seq": 3, "at": 3, "entry": {"type": "text", "delta": "other bot"}})
                .to_string(),
        );
        state.line(&row("c2", 4, json!({"type": "turn_start", "nonce": "x"})));
        assert_eq!(texts(&state), ["user: hi"]);
        assert!(!state.running);
        // Nor does a change of another bot's conversations ask for a list of them (only for what
        // needs the person, which is of every bot).
        let asked = state.line(r#"{"type":"conversations_changed","bot":"b2"}"#);
        assert_eq!(commands(&asked), ["list_attention"]);
        let asked = state.line(r#"{"type":"conversations_changed","bot":"b1"}"#);
        assert_eq!(commands(&asked), ["list_conversations", "list_attention"]);
    }

    #[test]
    fn the_lists_of_all_unfolded_bots_and_the_open_one_come_when_asked_for_at_once() {
        let mut state = State::new();
        state.unfolded = ["b1", "b2", "b3"].map(str::to_owned).into();
        // The open bot was asked for before the service was there.
        state.open("b1", None);
        let hello = state.line(r#"{"type":"hello","app":"appd","protocols":[1],"pid":7}"#);
        let mut asked = state.line(&ok(&request(&hello[0]), json!({"protocol": 1})));
        let bots = ["b1", "b2", "b3"]
            .map(|id| json!({"id": id, "name": id, "provider": "p", "model": "m"}));
        let bots = ok(&find(&asked, "list_bots"), json!({"bots": bots}));
        asked.extend(state.line(&bots));
        let lists: Vec<Value> = (asked.iter().map(|line| request(line)))
            .filter(|r| r["type"] == "list_conversations")
            .collect();
        assert_eq!(lists.len(), 3);
        let titled = |bot: &str, title: &str| {
            json!({"conversations": [{"id": format!("c-{bot}"), "bot": bot, "createdAt": 1,
                "touchedAt": 1, "title": title, "name": "", "pinned": false, "archived": false,
                "busy": false}]})
        };
        let title = |state: &State, bot: &str| state.conversations_of(bot)[0].title.clone();
        // One bot's list is asked for again before any of them has come.
        let again = state.line(r#"{"type":"conversations_changed","bot":"b2"}"#);
        let again = find(&again, "list_conversations");
        for list in &lists {
            let bot = list["bot"].as_str().unwrap();
            state.line(&ok(list, titled(bot, "first")));
        }
        assert_eq!(title(&state, "b1"), "first");
        assert_eq!(title(&state, "b3"), "first");
        assert!(
            state.conversations_of("b2").is_empty(),
            "a newer one is due"
        );
        state.line(&ok(&again, titled("b2", "second")));
        assert_eq!(title(&state, "b2"), "second");
    }

    #[test]
    fn two_quick_opens_end_on_the_second_even_when_the_first_reply_comes_last() {
        let mut state = connected();
        let first = state.open("b1", None);
        let second = state.open("b2", None);
        let (first, second) = (find(&first, "open_bot"), find(&second, "open_bot"));
        assert_eq!(second["bot"], "b2");

        let mut b2 = history(
            "c2",
            vec![entry(
                1,
                json!({"type": "prompt", "nonce": "n", "text": "second"}),
            )],
        );
        b2["bot"] = json!({"id": "b2"});
        state.line(&ok(&second, b2));
        state.line(&ok(
            &first,
            history(
                "c1",
                vec![entry(
                    1,
                    json!({"type": "prompt", "nonce": "m", "text": "first"}),
                )],
            ),
        ));
        assert_eq!(texts(&state), ["user: second"]);
        assert_eq!(
            state.open,
            Some(Open {
                bot: "b2".into(),
                conversation: Some("c2".into())
            })
        );

        // The same, when the stale reply is a refusal: its words are not shown either.
        let third = state.open("b1", None);
        let fourth = state.open("b2", Some("c2"));
        state.line(&refused(&find(&third, "open_bot"), "no such bot"));
        assert_eq!(state.error, None);
        state.line(&ok(&find(&fourth, "open_bot"), history("c2", vec![])));
        assert!(state.loaded);
    }

    #[test]
    fn what_came_while_the_history_was_asked_for_is_shown_once() {
        let mut state = connected();
        let sent = state.open("b1", None);
        // Before the reply the conversation is not known: entries of the bot wait.
        state.line(&row("c1", 3, json!({"type": "text", "delta": "late"})));
        state.line(&row(
            "c1",
            2,
            json!({"type": "prompt", "nonce": "n", "text": "q"}),
        ));
        state.line(&row(
            "c8",
            9,
            json!({"type": "text", "delta": "another conversation"}),
        ));
        assert!(state.items.is_empty());
        // The history already holds seq 2; seq 3 is newer than it.
        let entries = vec![entry(
            2,
            json!({"type": "prompt", "nonce": "n", "text": "q"}),
        )];
        state.line(&ok(&find(&sent, "open_bot"), history("c1", entries)));
        assert_eq!(texts(&state), ["user: q", "reply: late"]);
        state.line(&row("c1", 4, json!({"type": "text", "delta": "!"})));
        assert_eq!(texts(&state), ["user: q", "reply: late!"]);
    }

    #[test]
    fn a_change_of_history_reads_the_open_conversation_again() {
        let mut state = opened();
        assert!(
            state
                .line(r#"{"type":"history_changed","bot":"b1","conversation":"c2"}"#)
                .is_empty()
        );
        let asked = state.line(r#"{"type":"history_changed","bot":"b1","conversation":"c1"}"#);
        assert_eq!(commands(&asked), ["open_bot"]);
        let open = request(&asked[0]);
        assert_eq!(open["conversation"], "c1");
        // What is shown stays until the new history comes.
        assert_eq!(texts(&state), ["user: hi"]);
        state.line(&ok(&open, history("c1", vec![])));
        assert!(state.items.is_empty());
    }

    /// What is shown of the messages that are on their way.
    fn on_their_way(state: &State) -> Vec<&str> {
        state.sending.iter().map(|s| s.text.as_str()).collect()
    }

    fn waiting(state: &State) -> Vec<&str> {
        state.queue.iter().map(|q| q.text.as_str()).collect()
    }

    #[test]
    fn a_message_is_shown_before_the_service_has_it_and_its_entry_takes_its_place() {
        let mut state = opened();
        let prompt = find(&state.send("do it", "n1"), "prompt");
        assert_eq!(on_their_way(&state), ["do it"]);
        assert!(
            matches!(state.sending[0].item(), Item::User(said) if said.text == "do it" && said.id < 0)
        );
        // The reply says only that it was taken: the entry is what is shown in its place.
        state.line(&ok(&prompt, json!({})));
        assert_eq!(on_their_way(&state), ["do it"]);
        state.line(&row(
            "c1",
            2,
            json!({"type": "prompt", "nonce": "n1", "text": "do it"}),
        ));
        assert!(on_their_way(&state).is_empty());
        assert_eq!(texts(&state), ["user: hi", "user: do it"]);
        assert!(given_back(&mut state).is_empty());
    }

    #[test]
    fn a_message_the_service_refuses_gives_its_words_back() {
        let mut state = opened();
        let prompt = find(&state.send("do it", "n1"), "prompt");
        state.line(&refused(&prompt, "the bot is paused"));
        assert!(on_their_way(&state).is_empty());
        assert_eq!(given_back(&mut state), ["do it"]);
        assert_eq!(state.error.as_deref(), Some("the bot is paused"));

        // The person went elsewhere meanwhile: the words wait for them to come back, and are no
        // draft, which would replace what they left in that box.
        let first = find(&state.send("one", "n2"), "prompt");
        let second = find(&state.send("two", "n3"), "prompt");
        let other = find(&state.open("b2", None), "open_bot");
        assert!(on_their_way(&state).is_empty());
        assert!(state.line(&refused(&first, "no")).is_empty());
        assert!(state.line(&refused(&second, "no")).is_empty());
        state.line(&ok(&other, history("c9", Vec::new())));
        assert!(given_back(&mut state).is_empty());
        let back = find(&state.open("b1", Some("c1")), "open_bot");
        assert!(
            given_back(&mut state).is_empty(),
            "its draft is not here yet"
        );
        state.line(&ok(&back, history("c1", Vec::new())));
        assert_eq!(given_back(&mut state), ["one", "two"]);
        assert!(given_back(&mut state).is_empty());
    }

    #[test]
    fn a_message_to_a_bot_at_work_waits_in_the_queue_from_the_first() {
        let mut state = opened();
        state.line(&row("c1", 2, json!({"type": "turn_start", "nonce": "n0"})));
        let prompt = find(&state.send("next", "n1"), "prompt");
        assert!(on_their_way(&state).is_empty());
        assert_eq!(waiting(&state), ["next"]);
        state.line(&refused(&prompt, "20 prompts are already waiting"));
        assert!(waiting(&state).is_empty());
        assert_eq!(given_back(&mut state), ["next"]);

        // Its turn came before the list of the queue did.
        state.send("next", "n2");
        state.line(&row(
            "c1",
            3,
            json!({"type": "prompt", "nonce": "n2", "text": "next"}),
        ));
        assert!(waiting(&state).is_empty());
    }

    #[test]
    fn a_message_that_was_queued_after_all_goes_from_the_conversation_to_the_queue_once() {
        let mut state = opened();
        let prompt = find(&state.send("do it", "n1"), "prompt");
        let changed = json!({"type": "queue_changed", "bot": "b1", "conversation": "c1"});
        let list = find(&state.line(&changed.to_string()), "list_queue");
        state.line(&ok(&prompt, json!({"queued": true})));
        assert!(on_their_way(&state).is_empty());
        assert_eq!(waiting(&state), ["do it"]);
        state.line(&ok(
            &list,
            json!({"queue": [{"nonce": "n1", "text": "do it"}], "queuePaused": false}),
        ));
        assert_eq!(waiting(&state), ["do it"]);
    }

    /// The service is there again; the request for the history of what is open.
    fn connected_again(state: &mut State) -> Value {
        let hello = find(
            &state.line(r#"{"type":"hello","app":"appd","protocols":[1]}"#),
            "hello",
        );
        find(&state.line(&ok(&hello, json!({"protocol": 1}))), "open_bot")
    }

    #[test]
    fn a_message_a_lost_connection_took_with_it_comes_back_unless_it_was_in() {
        let there = json!({"type": "prompt", "nonce": "n1", "text": "do it"});
        for at_work in [false, true] {
            for (entries, back) in [
                (vec![], vec!["do it"]),
                (vec![entry(1, there.clone())], vec![]),
            ] {
                let mut state = opened();
                if at_work {
                    state.line(&row("c1", 2, json!({"type": "turn_start", "nonce": "n0"})));
                }
                state.send("do it", "n1");
                let open = connected_again(&mut state);
                state.line(&ok(&open, history("c1", entries)));
                assert!(on_their_way(&state).is_empty());
                assert!(waiting(&state).is_empty());
                assert_eq!(given_back(&mut state), back, "at work: {at_work}");
            }
        }
    }

    #[test]
    fn a_retry_the_connection_was_lost_in_gives_its_words_back_only_if_it_went_back() {
        let old = json!({"type": "prompt", "nonce": "n0", "text": "hi"});
        let new = json!({"type": "prompt", "nonce": "n1", "text": "hi"});
        // `rewound`: the service answered the rewind, and the message was on its way.
        for (rewound, entries, back) in [
            (false, vec![], vec!["hi"]),
            (false, vec![entry(1, old)], vec![]),
            (true, vec![], vec!["hi"]),
            (true, vec![entry(3, new)], vec![]),
        ] {
            let mut state = opened();
            let rewind = find(&state.retry("n0", "hi", "n1"), "rewind");
            if rewound {
                find(&state.line(&ok(&rewind, json!({}))), "prompt");
            }
            let open = connected_again(&mut state);
            state.line(&ok(&open, history("c1", entries)));
            assert_eq!(given_back(&mut state), back, "rewound: {rewound}");
            assert!(!state.changing());
        }
    }

    #[test]
    fn a_retry_refused_after_the_person_went_elsewhere_waits_in_its_own_conversation() {
        let mut state = opened();
        let rewind = find(&state.retry("n0", "hi", "n1"), "rewind");
        let other = find(&state.open("b2", None), "open_bot");
        let prompt = find(&state.line(&ok(&rewind, json!({}))), "prompt");
        state.line(&ok(&other, history("c9", Vec::new())));
        state.line(&refused(&prompt, "no"));
        assert!(given_back(&mut state).is_empty());
        let back = find(&state.open("b1", Some("c1")), "open_bot");
        state.line(&ok(&back, history("c1", Vec::new())));
        assert_eq!(given_back(&mut state), ["hi"]);
    }

    #[test]
    fn a_retry_of_a_message_older_than_what_is_read_again_gives_nothing_back() {
        let mut state = opened();
        state.retry("n0", "hi", "n1");
        let open = connected_again(&mut state);
        let newest = entry(9, json!({"type": "text", "delta": "Long after."}));
        let mut page = history("c1", vec![newest.clone()]);
        page["more"] = json!(true);
        state.line(&ok(&open, page.clone()));
        assert!(given_back(&mut state).is_empty(), "it is there still");

        // An edit of it did not go either, and what it says is nowhere else.
        let mut state = opened();
        state.replace("n0", "hi there", "n1", false);
        let open = connected_again(&mut state);
        state.line(&ok(&open, page));
        assert_eq!(given_back(&mut state), ["hi there"]);
    }

    #[test]
    fn an_edit_that_did_not_go_comes_back_in_its_own_conversation() {
        #[derive(Clone, Copy, Debug, PartialEq)]
        enum End {
            RewindRefused,
            PromptRefused,
            RewindLost,
            PromptLost,
        }
        let old = || entry(1, json!({"type": "prompt", "nonce": "n0", "text": "hi"}));
        let new = || {
            entry(
                3,
                json!({"type": "prompt", "nonce": "n1", "text": "hi there"}),
            )
        };
        let words = |instead: Option<&str>| {
            vec![Returned {
                text: "hi there".to_owned(),
                instead: instead.map(str::to_owned),
            }]
        };
        for (end, there, back) in [
            (End::RewindRefused, vec![old()], words(Some("n0"))),
            (End::PromptRefused, vec![], words(None)),
            (End::RewindLost, vec![old()], words(Some("n0"))),
            (End::RewindLost, vec![], words(None)),
            (End::PromptLost, vec![], words(None)),
            (End::PromptLost, vec![new()], vec![]),
        ] {
            for left in [false, true] {
                let mut state = opened();
                let rewind = find(&state.replace("n0", "hi there", "n1", false), "rewind");
                assert_eq!(on_their_way(&state), ["hi there"]);
                if left {
                    let other = find(&state.open("b2", None), "open_bot");
                    state.line(&ok(&other, history("c9", Vec::new())));
                }
                if end == End::RewindRefused {
                    state.line(&refused(&rewind, "no"));
                } else if end != End::RewindLost {
                    let prompt = find(&state.line(&ok(&rewind, json!({}))), "prompt");
                    if end == End::PromptRefused {
                        state.line(&refused(&prompt, "no"));
                    }
                }
                if matches!(end, End::RewindLost | End::PromptLost) {
                    let open = connected_again(&mut state);
                    let here = if left { "c9" } else { "c1" };
                    let read = if left { vec![] } else { there.clone() };
                    state.line(&ok(&open, history(here, read)));
                }
                if left {
                    assert!(state.take_returned().is_empty(), "{end:?}: elsewhere");
                    let open = find(&state.open("b1", Some("c1")), "open_bot");
                    state.line(&ok(&open, history("c1", there.clone())));
                }
                assert_eq!(state.take_returned(), back, "{end:?}, left: {left}");
                assert!(on_their_way(&state).is_empty());
                assert!(!state.changing());
            }
        }
    }

    #[test]
    fn a_draft_the_service_did_not_get_goes_to_it_before_the_conversation_is_read_again() {
        let mut state = opened();
        // One it never answered, and one of another conversation written while it was away.
        state.set_draft("b1", Some("c1"), "half");
        state.set_draft("b1", Some("c1"), "half a thought");
        let hello = find(
            &state.line(r#"{"type":"hello","app":"appd","protocols":[1]}"#),
            "hello",
        );
        assert!(state.set_draft("b2", Some("c9"), "elsewhere").is_empty());
        let lines = state.line(&ok(&hello, json!({"protocol": 1})));
        let saved: Vec<Value> = (lines.iter().map(|l| request(l)))
            .filter(|r| r["type"] == "set_draft")
            .collect();
        assert_eq!(commands(&lines)[..2], ["set_draft", "set_draft"]);
        assert_eq!(
            (&saved[0]["conversation"], &saved[0]["text"]),
            (&json!("c1"), &json!("half a thought"))
        );
        assert_eq!(
            (&saved[1]["conversation"], &saved[1]["text"]),
            (&json!("c9"), &json!("elsewhere"))
        );
        // Whatever the service had, what was written last is the draft.
        let mut read = history("c1", Vec::new());
        read["draft"] = json!("half");
        state.line(&ok(&find(&lines, "open_bot"), read));
        assert_eq!(state.draft.as_deref(), Some("half a thought"));
        // Each is saved once.
        for save in &saved {
            state.line(&ok(save, json!({})));
        }
        let hello = find(
            &state.line(r#"{"type":"hello","app":"appd","protocols":[1]}"#),
            "hello",
        );
        let lines = state.line(&ok(&hello, json!({"protocol": 1})));
        assert!(!commands(&lines).contains(&"set_draft".to_owned()));
    }

    #[test]
    fn a_draft_that_was_sent_is_no_draft_again_when_the_message_comes_back() {
        // Another window wrote a draft meanwhile: that one is.
        for (lost, had, draft) in [
            (false, "do", None),
            (true, "do", None),
            (false, "a newer one", Some("a newer one")),
        ] {
            let mut state = opened();
            let save = find(&state.set_draft("b1", Some("c1"), "do"), "set_draft");
            state.line(&ok(&save, json!({})));
            let prompt = find(&state.send("do it", "n1"), "prompt");
            state.draft_sent();
            let mut read = history("c1", Vec::new());
            read["draft"] = json!(had);
            let open = if lost {
                connected_again(&mut state)
            } else {
                state.open("b2", None);
                state.line(&refused(&prompt, "no"));
                find(&state.open("b1", Some("c1")), "open_bot")
            };
            state.line(&ok(&open, read));
            assert_eq!(state.draft.as_deref(), draft, "lost: {lost}");
            assert_eq!(given_back(&mut state), ["do it"]);
        }
    }

    #[test]
    fn a_steer_takes_its_draft_away_once_it_is_in_and_none_written_since() {
        for (taken, since, clears) in [
            (true, None, true),
            (true, Some("and then"), false),
            (false, None, false),
        ] {
            let mut state = opened();
            state.line(&row("c1", 2, json!({"type": "turn_start", "nonce": "n0"})));
            let save = find(&state.set_draft("b1", Some("c1"), "go left"), "set_draft");
            state.line(&ok(&save, json!({})));
            let lines = state.steer("go left");
            state.draft_sent();
            assert_eq!(
                commands(&lines),
                ["steer"],
                "the draft is there till it is in"
            );
            if let Some(words) = since {
                state.set_draft("b1", Some("c1"), words);
            }
            let steer = find(&lines, "steer");
            let lines = state.line(&match taken {
                true => ok(&steer, json!({})),
                false => refused(&steer, "no"),
            });
            assert_eq!(commands(&lines).len(), usize::from(clears), "{since:?}");
            if clears {
                assert_eq!(find(&lines, "set_draft")["text"], "");
            }
        }
    }

    #[test]
    fn an_edit_is_gone_on_with_only_if_its_message_is_there_when_it_comes_back() {
        let mut state = opened();
        let rewind = find(&state.replace("n0", "hi there", "n1", false), "rewind");
        // Another window went back past it.
        let changed = json!({"type": "history_changed", "bot": "b1", "conversation": "c1"});
        let open = find(&state.line(&changed.to_string()), "open_bot");
        let lesson = entry(2, json!({"type": "text", "delta": "Before."}));
        state.line(&ok(&open, history("c1", vec![lesson])));
        state.line(&refused(&rewind, "no such message"));
        let back = Returned {
            text: "hi there".to_owned(),
            instead: None,
        };
        assert_eq!(state.take_returned(), [back]);
    }

    #[test]
    fn a_retry_that_took_the_first_message_away_gives_its_words_back() {
        let mut state = opened();
        state.retry("n0", "hi", "n1");
        let open = connected_again(&mut state);
        // All there is was written after it, and there is no more to read.
        let newer = entry(3, json!({"type": "text", "delta": "A lesson."}));
        state.line(&ok(&open, history("c1", vec![newer])));
        assert_eq!(given_back(&mut state), ["hi"]);
    }

    #[test]
    fn a_message_that_is_not_from_the_box_leaves_the_draft_that_is_in_it() {
        let mut state = opened();
        let save = find(&state.set_draft("b1", Some("c1"), "a thought"), "set_draft");
        state.line(&ok(&save, json!({})));
        let rewind = find(&state.retry("n0", "hi", "n1"), "rewind");
        let lines = state.line(&ok(&rewind, json!({})));
        // The service drops the draft with the message, so it is saved after it.
        assert_eq!(commands(&lines), ["prompt", "set_draft"]);
        assert_eq!(request(&lines[1])["text"], "a thought");
    }

    #[test]
    fn a_fork_is_opened_only_where_it_was_asked_for_and_keeps_its_words() {
        for left in [false, true] {
            let mut state = opened();
            let fork = find(&state.fork("n0", "hi"), "rewind");
            if left {
                let open = find(&state.open("b1", Some("c2")), "open_bot");
                state.line(&ok(&open, history("c2", Vec::new())));
            }
            state.line(&ok(&fork, json!({"conversation": "c3"})));
            let made = ("b1".to_owned(), "c3".to_owned());
            assert_eq!(state.forked.take(), (!left).then_some(made));
            assert!(state.take_returned().is_empty(), "it is not open yet");
            let open = find(&state.open("b1", Some("c3")), "open_bot");
            state.line(&ok(&open, history("c3", Vec::new())));
            assert_eq!(given_back(&mut state), ["hi"]);
        }
    }

    #[test]
    fn a_message_lost_in_a_conversation_that_was_left_comes_back_when_it_is_opened() {
        let mut state = opened();
        state.send("do it", "n1");
        state.open("b2", None);
        let open = connected_again(&mut state);
        state.line(&ok(&open, history("c9", Vec::new())));
        assert!(given_back(&mut state).is_empty());
        let open = find(&state.open("b1", Some("c1")), "open_bot");
        state.line(&ok(&open, history("c1", Vec::new())));
        assert_eq!(given_back(&mut state), ["do it"]);
    }

    #[test]
    fn a_steer_a_lost_connection_took_with_it_comes_back_unless_the_bot_took_it() {
        let taken = json!({"type": "steered", "text": "not that"});
        for (entries, back) in [
            // The same words from before it was sent are not it.
            (vec![entry(1, taken.clone())], vec!["not that"]),
            (vec![entry(1, taken.clone()), entry(9, taken)], vec![]),
            // Its turn ended first: it became a message.
            (
                vec![entry(
                    9,
                    json!({"type": "prompt", "nonce": "s9", "text": "not that"}),
                )],
                vec![],
            ),
        ] {
            let mut state = opened();
            state.line(&row(
                "c1",
                2,
                json!({"type": "steered", "text": "not that"}),
            ));
            state.steer("not that");
            let open = connected_again(&mut state);
            state.line(&ok(&open, history("c1", entries)));
            assert!(on_their_way(&state).is_empty());
            assert_eq!(given_back(&mut state), back);
        }
    }

    #[test]
    fn a_message_to_a_conversation_that_is_not_the_one_opened_is_not_shown_in_it() {
        let mut state = opened();
        let open = find(&state.open("b1", None), "open_bot");
        if let Some(open) = &mut state.open {
            open.conversation = Some("c1".to_owned());
        }
        let prompt = find(&state.send("do it", "n1"), "prompt");
        state.line(&ok(&open, history("c2", Vec::new())));
        assert!(on_their_way(&state).is_empty());
        state.line(&ok(&prompt, json!({})));
        assert!(given_back(&mut state).is_empty());
    }

    #[test]
    fn a_steer_is_shown_until_the_bot_took_it_or_its_turn_ended() {
        let mut state = opened();
        state.line(&row("c1", 2, json!({"type": "turn_start", "nonce": "n0"})));
        for (seq, after) in [
            (3, json!({"type": "steered", "text": "not that"})),
            (4, json!({"type": "turn_end", "reason": "done"})),
        ] {
            let steer = find(&state.steer("not that"), "steer");
            state.line(&ok(&steer, json!({})));
            assert_eq!(on_their_way(&state), ["not that"]);
            state.line(&row("c1", seq, after));
            assert!(on_their_way(&state).is_empty());
        }
    }

    #[test]
    fn a_conversation_opened_again_shows_at_once_what_it_showed_and_then_what_it_is_now() {
        let mut state = opened();
        let conversation = |id: &str, touched: i64| {
            json!({"id": id, "bot": "b1", "createdAt": 1, "touchedAt": touched, "title": id,
                "name": "", "pinned": false, "archived": false, "busy": false})
        };
        let list = find(
            &state.line(r#"{"type":"conversations_changed","bot":"b1"}"#),
            "list_conversations",
        );
        state.line(&ok(
            &list,
            json!({"conversations": [conversation("c1", 9), conversation("c2", 3)]}),
        ));

        let open = find(&state.open("b1", Some("c2")), "open_bot");
        assert!(!state.loaded, "it was never open");
        let old = entry(5, json!({"type": "prompt", "nonce": "n5", "text": "old"}));
        state.line(&ok(&open, history("c2", vec![old])));
        state.open("b2", None);
        assert!(texts(&state).is_empty());

        // The bot's current conversation, which the request leaves to the service.
        let open = find(&state.open("b1", None), "open_bot");
        assert_eq!(open["conversation"], Value::Null);
        assert!(state.loaded);
        assert_eq!(texts(&state), ["user: hi"]);
        assert_eq!(state.conversations.len(), 2);
        let entries = vec![
            entry(1, json!({"type": "prompt", "nonce": "n0", "text": "hi"})),
            entry(6, json!({"type": "text", "delta": "Hello."})),
        ];
        state.line(&ok(&open, history("c1", entries)));
        assert_eq!(texts(&state), ["user: hi", "reply: Hello."]);

        state.open("b1", Some("c2"));
        assert_eq!(texts(&state), ["user: old"]);
    }

    #[test]
    fn an_answer_is_said_to_be_taken_until_the_question_closes_or_it_is_refused() {
        let mut state = opened();
        assert_eq!(state.answered("q1"), None);
        let answer = find(&state.answer("q1", "Approve"), "answer");
        assert_eq!(state.answered("q1"), Some(true));
        state.line(&refused(&answer, "no"));
        assert_eq!(state.answered("q1"), None);
        state.answer("q1", "Deny");
        assert_eq!(state.answered("q1"), Some(false));
        state.line(r#"{"type":"question_closed","bot":"b1","conversation":"c1","question":"q1"}"#);
        assert_eq!(state.answered("q1"), None);
    }

    #[test]
    fn send_makes_the_prompt_the_service_expects() {
        let mut state = opened();
        let sent = state.send("do it", "nonce-1");
        assert_eq!(sent.len(), 1);
        let prompt = request(&sent[0]);
        assert!(prompt["id"].is_u64());
        assert_eq!(
            Value::Object({
                let mut p = prompt.as_object().unwrap().clone();
                p.remove("id");
                p
            }),
            json!({"type": "prompt", "bot": "b1", "conversation": "c1", "nonce": "nonce-1", "text": "do it"})
        );
        // Stopping names the bot, as the page does.
        let stop = request(&state.stop()[0]);
        assert_eq!(
            (stop["type"].clone(), stop["bot"].clone()),
            (json!("abort"), json!("b1"))
        );
        assert_ne!(stop["id"], prompt["id"]);
        // A reply that says it was queued changes nothing: the transcript tells the rest.
        assert!(state.line(&ok(&prompt, json!({"queued": true}))).is_empty());
        assert_eq!(state.error, None);
    }

    #[test]
    fn nothing_is_sent_with_nothing_open_or_no_service() {
        let mut state = connected();
        assert!(state.send("x", "n").is_empty());
        assert!(state.stop().is_empty());
        assert!(state.new_conversation().is_empty());
        assert_eq!(state.error, None);

        let mut state = State::new();
        // Opened before the service is there: asked once it is.
        assert!(state.open("b1", Some("c1")).is_empty());
        assert!(state.send("x", "n").is_empty());
        assert_eq!(state.error.as_deref(), Some("not connected to the service"));
        let hello = request(&state.line(r#"{"type":"hello"}"#)[0]);
        let asked = state.line(&ok(&hello, json!({})));
        assert_eq!(
            commands(&asked),
            [
                "list_bots",
                "list_projects",
                "list_attention",
                "open_bot",
                "list_conversations"
            ]
        );
        assert_eq!(state.error, None);
    }

    #[test]
    fn a_new_conversation_is_opened_when_the_service_has_made_it() {
        let mut state = opened();
        let sent = state.new_conversation();
        let made = request(&sent[0]);
        assert_eq!(
            (made["type"].clone(), made["bot"].clone()),
            (json!("new_conversation"), json!("b1"))
        );
        let asked = state.line(&ok(&made, json!({"conversation": "c2"})));
        assert_eq!(commands(&asked), ["open_bot", "list_conversations"]);
        assert_eq!(find(&asked, "open_bot")["conversation"], "c2");
        assert!(state.items.is_empty());
        assert_eq!(
            state.open.as_ref().unwrap().conversation.as_deref(),
            Some("c2")
        );

        // Another bot opened meanwhile: the new conversation is not taken from the person.
        let sent = state.new_conversation();
        state.open("b2", None);
        assert!(
            state
                .line(&ok(&request(&sent[0]), json!({"conversation": "c3"})))
                .is_empty()
        );
        assert_eq!(state.open.as_ref().unwrap().bot, "b2");

        // Nor from one who opened another conversation of the same bot.
        state.open("b1", Some("c1"));
        let sent = state.new_conversation();
        assert!(state.making());
        state.open("b1", Some("c2"));
        let made = ok(&request(&sent[0]), json!({"conversation": "c4"}));
        assert!(state.line(&made).is_empty());
        assert!(!state.making() && !state.made);
        assert_eq!(
            state.open.as_ref().unwrap().conversation.as_deref(),
            Some("c2")
        );

        // Asked while the service has yet to say which conversation is the current one.
        let open = find(&state.open("b1", Some("c1")), "open_bot");
        let sent = state.new_conversation();
        state.line(&ok(&open, history("c5", Vec::new())));
        let made = ok(&request(&sent[0]), json!({"conversation": "c6"}));
        assert_eq!(find(&state.line(&made), "open_bot")["conversation"], "c6");
        assert!(state.made);
    }

    #[test]
    fn a_second_hello_asks_for_everything_again_and_opens_what_was_open() {
        let mut state = opened();
        state.line(&row("c1", 2, json!({"type": "turn_start", "nonce": "n0"})));
        assert!(state.running);
        let stale = request(&state.send("lost", "n9")[0]);

        // The service went away and came back.
        let sent = state.line(r#"{"type":"hello","app":"appd","protocols":[1],"pid":8}"#);
        assert_eq!(commands(&sent), ["hello"]);
        assert_eq!(state.connection, Connection::Connecting);
        let hello = request(&sent[0]);
        // A reply to a request of the old connection is nobody's.
        assert!(state.line(&ok(&stale, json!({}))).is_empty());

        let asked = state.line(&ok(&hello, json!({"protocol": 1})));
        assert_eq!(
            commands(&asked),
            [
                "list_bots",
                "list_projects",
                "list_attention",
                "open_bot",
                "list_conversations"
            ]
        );
        let open = find(&asked, "open_bot");
        assert_eq!(
            (open["bot"].clone(), open["conversation"].clone()),
            (json!("b1"), json!("c1"))
        );
        assert_eq!(state.connection, Connection::Connected);

        // The conversation, read again, shows what happened while the service was away.
        let entries = vec![
            entry(1, json!({"type": "prompt", "nonce": "n0", "text": "hi"})),
            entry(2, json!({"type": "turn_start", "nonce": "n0"})),
            entry(3, json!({"type": "text", "delta": "done"})),
            entry(
                4,
                json!({"type": "turn_end", "reason": "error", "error": "the engine stopped"}),
            ),
        ];
        state.line(&ok(&open, history("c1", entries)));
        assert_eq!(texts(&state), ["user: hi", "reply: done", "ended"]);
        assert!(!state.running);
    }

    #[test]
    fn a_refusal_keeps_its_text_and_a_new_hello_clears_it() {
        let mut state = opened();
        let prompt = request(&state.send("x", "n")[0]);
        state.line(&refused(&prompt, "the queue is full"));
        assert_eq!(state.error.as_deref(), Some("the queue is full"));
        // Nothing else was changed by it.
        assert_eq!(texts(&state), ["user: hi"]);

        // A refusal of the hello is kept too, and the window does not become connected.
        let sent = state.line(r#"{"type":"hello","protocols":[1]}"#);
        assert_eq!(state.error, None);
        state.line(&refused(&request(&sent[0]), "unsupported protocol"));
        assert_eq!(state.error.as_deref(), Some("unsupported protocol"));
        assert_eq!(state.connection, Connection::Connecting);

        // A refused open leaves nothing waiting for it.
        let mut state = connected();
        let sent = state.open("gone", None);
        state.line(&refused(&find(&sent, "open_bot"), "no such bot"));
        assert_eq!(state.error.as_deref(), Some("no such bot"));
        assert!(!state.loaded);
        state.line(&row("c1", 1, json!({"type": "text", "delta": "x"})));
        assert!(state.items.is_empty());
    }

    #[test]
    fn a_service_that_does_not_speak_protocol_1_is_not_answered() {
        let mut state = State::new();
        assert!(
            state
                .line(r#"{"type":"hello","app":"appd","protocols":[2]}"#)
                .is_empty()
        );
        assert!(state.error.is_some());
        assert_eq!(state.connection, Connection::Connecting);
    }

    #[test]
    fn what_makes_no_sense_changes_nothing() {
        let mut state = opened();
        let (bots, items) = (state.bots.clone(), state.items.clone());
        let lines = [
            "",
            "not json",
            "[1,2]",
            r#"{"no":"type"}"#,
            r#"{"type":"something_new","bot":"b1"}"#,
            r#"{"type":"surfaces_changed","projectId":"p"}"#,
            // A reply nobody asked for, or with no id.
            r#"{"id":999,"type":"response","command":"list_bots","success":true,"data":{"bots":[]}}"#,
            r#"{"type":"response","command":"list_bots","success":false,"error":"x"}"#,
            // A transcript event that is not an entry.
            r#"{"type":"transcript","bot":"b1","conversation":"c1","seq":"x","entry":3}"#,
        ];
        for line in lines {
            assert!(state.line(line).is_empty(), "{line}");
        }
        assert_eq!((state.bots, state.items, state.error), (bots, items, None));
    }

    #[test]
    fn an_answer_that_is_not_what_the_command_gives_is_said() {
        let mut state = connected();
        let asked = state.line(r#"{"type":"bots_changed"}"#);
        state.line(&ok(&request(&asked[0]), json!({"bots": "none"})));
        assert!(
            state
                .error
                .as_deref()
                .unwrap()
                .starts_with("the answer to list_bots was not understood")
        );
        assert!(state.bots.is_empty());
    }

    #[test]
    fn a_reply_that_ends_in_a_bot_that_is_not_open_is_unread_until_it_is_opened() {
        let mut state = opened();
        let ended = |bot: &str, reason: &str| {
            json!({"type": "transcript", "bot": bot, "conversation": "c9", "seq": 5, "at": 5000,
                "entry": {"type": "turn_end", "reason": reason}})
            .to_string()
        };
        state.line(&ended("b2", "aborted"));
        assert!(state.unread.is_empty());
        state.line(&ended("b1", "done"));
        assert!(state.unread.is_empty(), "the open bot's reply is seen");
        state.line(&ended("b2", "done"));
        assert!(state.unread.contains("b2"));
        state.open("b2", None);
        assert!(state.unread.is_empty());
    }

    fn asking(id: &str) -> Value {
        json!({"type": "question", "question": id, "title": "Run a command", "options": ["Approve", "Always", "Deny"],
            "kind": "run", "target": "ls notes"})
    }

    /// Connected, with `b1` open at `c1` and the question `q1` waiting, as `open_bot` says.
    fn asked_one() -> State {
        let mut state = connected();
        let sent = state.open("b1", Some("c1"));
        let mut data = history("c1", vec![]);
        data["questions"] = json!([asking("q1")]);
        data["queue"] = json!([{"nonce": "n9", "text": "later"}]);
        state.line(&ok(&find(&sent, "open_bot"), data));
        state
    }

    #[test]
    fn a_brief_card_in_the_conversation_follows_what_becomes_of_its_actions() {
        let mut state = asked_one();
        let action = |status: &str, revision: u32| {
            json!({"id": "a1", "label": "probe: send", "preview": "To: ada", "tool": "probe__send",
                "status": status, "revision": revision})
        };
        state.line(
            &json!({"type": "transcript", "bot": "b1", "conversation": "c1", "seq": 1, "at": 1,
                "entry": {"type": "brief_card", "id": "card", "title": "Triage", "summary": "Ready",
                    "actions": [action("pending", 1)]}})
            .to_string(),
        );
        state.line(
            &json!({"type": "brief_changed", "bot": "b1", "card": {"id": "card", "bot": "b1",
                "conversation": "c1", "title": "Triage", "summary": "Ready", "atMs": 1,
                "actions": [action("uncertain", 2)]}})
            .to_string(),
        );
        let now = state
            .items
            .iter()
            .find_map(|item| match item {
                chat::Item::BriefCard { actions, .. } => {
                    Some((actions[0].status, actions[0].revision))
                }
                _ => None,
            })
            .expect("the card is in the conversation");
        assert_eq!(now, (proto::brief::ActionStatus::Uncertain, 2));
    }

    #[test]
    fn the_questions_and_the_queue_come_with_the_conversation() {
        let state = asked_one();
        assert_eq!(state.questions.len(), 1);
        assert_eq!(state.questions[0].question, "q1");
        assert_eq!(state.questions[0].target.as_deref(), Some("ls notes"));
        assert_eq!(state.questions[0].options, ["Approve", "Always", "Deny"]);
        assert_eq!(
            state.queue,
            [Queued {
                nonce: "n9".into(),
                text: "later".into(),
                mode: None,
            }]
        );
    }

    #[test]
    fn a_question_that_comes_waits_until_the_service_closes_it() {
        let mut state = asked_one();
        state.line(&row("c1", 2, asking("q2")));
        assert_eq!(state.questions.len(), 2);
        // Another conversation's question is not this one's.
        state.line(&row("c2", 3, asking("q3")));
        assert_eq!(state.questions.len(), 2);
        state.line(r#"{"type":"question_closed","bot":"b1","conversation":"c1","question":"q1"}"#);
        assert_eq!(state.questions.len(), 1);
        assert_eq!(state.questions[0].question, "q2");
        state.line(r#"{"type":"question_closed","bot":"b2","conversation":"c1","question":"q2"}"#);
        assert_eq!(
            state.questions.len(),
            1,
            "another bot's close is not this one's"
        );
        state.line(r#"{"type":"engine_stopped","bot":"b1"}"#);
        assert!(state.questions.is_empty());
    }

    #[test]
    fn an_answer_names_the_question_and_the_choice_and_is_given_once() {
        let mut state = asked_one();
        let sent = state.answer("q1", "Approve");
        let answer = find(&sent, "answer");
        assert_eq!(
            (
                answer["bot"].clone(),
                answer["conversation"].clone(),
                answer["question"].clone(),
                answer["choice"].clone()
            ),
            (json!("b1"), json!("c1"), json!("q1"), json!("Approve"))
        );
        assert!(
            state.answer("q1", "Deny").is_empty(),
            "a second answer to it would be refused"
        );
        // The card stays until the service says the question is closed.
        assert_eq!(state.questions.len(), 1);
        // A refusal leaves it open, to be answered again, and says why.
        state.line(&refused(&answer, "no such question"));
        assert_eq!(state.error.as_deref(), Some("no such question"));
        assert_eq!(commands(&state.answer("q1", "Deny")), ["answer"]);
    }

    #[test]
    fn a_message_put_into_the_turn_names_the_conversation() {
        let mut state = asked_one();
        let steer = find(&state.steer("do this instead"), "steer");
        assert_eq!(
            (
                steer["bot"].clone(),
                steer["conversation"].clone(),
                steer["text"].clone()
            ),
            (json!("b1"), json!("c1"), json!("do this instead"))
        );
        let removed = find(&state.remove_queued("n9"), "remove_queued");
        assert_eq!(
            (removed["conversation"].clone(), removed["nonce"].clone()),
            (json!("c1"), json!("n9"))
        );
    }

    #[test]
    fn a_change_of_the_queue_is_read_again_and_only_for_the_open_conversation() {
        let mut state = asked_one();
        assert!(
            state
                .line(r#"{"type":"queue_changed","bot":"b2","conversation":"c1"}"#)
                .is_empty()
        );
        assert!(
            state
                .line(r#"{"type":"queue_changed","bot":"b1","conversation":"c7"}"#)
                .is_empty()
        );
        let asked = state.line(r#"{"type":"queue_changed","bot":"b1","conversation":"c1"}"#);
        let list = find(&asked, "list_queue");
        assert_eq!(list["conversation"], "c1");
        state.line(&ok(&list, json!({"queue": []})));
        assert!(state.queue.is_empty());
    }

    #[test]
    fn what_needs_the_person_is_read_when_a_question_or_a_turn_may_have_moved() {
        let mut state = connected();
        let asked = state.line(&row("c1", 5, json!({"type": "turn_end", "reason": "done"})));
        let list = find(&asked, "list_attention");
        state.line(&ok(
            &list,
            json!({"items": [{"bot": "b1", "conversation": "c1", "title": "T", "atMs": 5, "busy": false,
                "questions": [asking("q1")], "line": "", "ended": null, "error": null}]}),
        ));
        let items = state.attention.as_ref().expect("listed");
        assert_eq!(items.len(), 1);
        assert_eq!(crate::attention::needs_count(items), 1);
        assert!(
            state
                .line(&row("c1", 6, json!({"type": "text", "delta": "x"})))
                .is_empty(),
            "a word of a reply moves nothing"
        );
    }

    #[test]
    fn service_hello_tracks_version_and_matches_window_ui_mismatch_rules() {
        assert!(!version_mismatch(Some("0.1.0"), Some("0.1.0")));
        assert!(!version_mismatch(Some(" 0.1.0 "), Some("\t0.1.0\n")));
        assert!(!version_mismatch(Some(""), Some("0.1.0")));
        assert!(!version_mismatch(Some("0.1.0"), Some("   ")));
        assert!(!version_mismatch(None, Some("0.1.0")));
        assert!(!version_mismatch(Some("0.1.0"), None));
        assert!(version_mismatch(Some("0.1.0"), Some("0.2.0")));
        assert!(version_mismatch(Some(" 0.1.0 "), Some(" 0.2.0 ")));
        assert_eq!(
            mismatch_message(" 0.1.0 ", " 0.2.0 "),
            "This window (0.1.0) and the service (0.2.0) are on different versions. Restart Bate so they match."
        );

        let mut state = State::new();
        assert_eq!(state.service_version, None);
        assert_eq!(state.version_mismatch(), None);

        // Omitted version stays `None` (fixtures and older services).
        state.line(r#"{"type":"hello","app":"appd","protocols":[1],"pid":7}"#);
        assert_eq!(state.service_version, None);
        assert_eq!(state.version_mismatch(), None);

        // Matching version reports no mismatch.
        state.line(&format!(
            r#"{{"type":"hello","app":"appd","protocols":[1],"pid":7,"version":" {WINDOW_VERSION} "}}"#
        ));
        assert_eq!(state.service_version.as_deref(), Some(WINDOW_VERSION));
        assert_eq!(state.version_mismatch(), None);

        // Differing version reports the trimmed mismatch pair.
        state.line(r#"{"type":"hello","app":"appd","protocols":[1],"pid":8,"version":" 9.9.9 "}"#);
        assert_eq!(state.service_version.as_deref(), Some("9.9.9"));
        assert_eq!(state.version_mismatch(), Some((WINDOW_VERSION, "9.9.9")));

        // Blank version on reconnect clears the mismatch.
        state.line(r#"{"type":"hello","app":"appd","protocols":[1],"pid":9,"version":"   "}"#);
        assert_eq!(state.service_version, None);
        assert_eq!(state.version_mismatch(), None);
    }

    #[test]
    fn mark_seen_and_plan_mode_and_ephemeral_promote_build_exact_rpc_frames() {
        let mut state = opened();

        let seen = find(&state.mark_seen(), "mark_seen");
        assert_eq!(seen["bot"], "b1");
        assert_eq!(seen["conversation"], "c1");
        // Quiet refusal does not overwrite the window's error banner.
        state.line(&refused(&seen, "gone"));
        assert_eq!(state.error, None);

        let plan_prompt = find(
            &state.send_with_mode("inspect only", "n-plan", true),
            "prompt",
        );
        assert_eq!(plan_prompt["bot"], "b1");
        assert_eq!(plan_prompt["conversation"], "c1");
        assert_eq!(plan_prompt["nonce"], "n-plan");
        assert_eq!(plan_prompt["text"], "inspect only");
        assert_eq!(plan_prompt["mode"], "plan");

        let act_prompt = find(&state.send_with_mode("do work", "n-act", false), "prompt");
        assert!(act_prompt.get("mode").is_none());

        let eph = find(&state.new_ephemeral_conversation(), "new_conversation");
        assert_eq!(eph["bot"], "b1");
        assert_eq!(eph["ephemeral"], true);

        let promote = find(
            &state.promote_conversation("c-temp"),
            "promote_conversation",
        );
        assert_eq!(promote["bot"], "b1");
        assert_eq!(promote["conversation"], "c-temp");
    }

    #[test]
    fn context_report_tracks_loading_segments_and_non_banner_errors() {
        let mut state = opened();
        let ask = find(&state.context_report(), "context_report");
        assert_eq!(ask["bot"], "b1");
        assert_eq!(ask["conversation"], "c1");
        assert!(state.context_report_loading);
        assert_eq!(state.context_report_error, None);

        state.line(&ok(
            &ask,
            json!({
                "segments": [
                    {"kind": "instructions", "bytes": 4000, "tokens": 1000},
                    {"kind": "history", "bytes": 20000, "tokens": 5000}
                ],
                "totalTokens": 6000,
                "contextLimit": 200000,
                "outputReservation": 16000,
                "inputRoom": 184000,
                "compactionThreshold": 147200,
                "autoCompactionPending": true,
                "bytesPerToken": 4.0
            }),
        ));
        assert!(!state.context_report_loading);
        let report = state.context_report.as_ref().expect("report loaded");
        assert_eq!(report.total_tokens, 6000);
        assert_eq!(report.segments.len(), 2);
        assert!(report.auto_compaction_pending);

        let fail_ask = find(&state.context_report(), "context_report");
        state.line(&refused(&fail_ask, "not supported"));
        assert!(!state.context_report_loading);
        assert_eq!(state.context_report_error.as_deref(), Some("not supported"));
        assert_eq!(state.error, None, "inspector errors stay out of the banner");
    }

    #[test]
    fn rewind_keep_lesson_export_options_draft_sync_and_resume_queue_frames() {
        let mut state = opened();

        let retry = find(
            &state.retry_with_lesson("n0", "try again", "n1", true),
            "rewind",
        );
        assert_eq!(retry["entry"], "n0");
        assert_eq!(retry["fork"], false);
        assert_eq!(retry["keepLesson"], true);

        let fork = find(&state.fork_with_lesson("n0", "branch", true), "rewind");
        assert_eq!(fork["entry"], "n0");
        assert_eq!(fork["fork"], true);
        assert_eq!(fork["keepLesson"], true);

        let edit = find(
            &state.replace_with_options("n0", "revised", "n2", false, true, true),
            "rewind",
        );
        assert_eq!(edit["keepLesson"], true);
        let next = state.line(&ok(&edit, json!({"lesson": "Keep it short."})));
        let follow_prompt = find(&next, "prompt");
        assert_eq!(follow_prompt["mode"], "plan");

        let export = find(
            &state.export_chat_with(ExportOptions {
                format: ExportFormat::Json,
                include_tools: false,
                include_thinking: true,
            }),
            "export_chat",
        );
        assert_eq!(export["format"], "json");
        assert_eq!(export["includeTools"], false);
        assert_eq!(export["includeThinking"], true);

        // Draft sync: set_draft, draft_changed -> get_draft, and hydration.
        let save = find(
            &state.set_draft("b1", Some("c1"), "unsent note"),
            "set_draft",
        );
        assert_eq!(save["bot"], "b1");
        assert_eq!(save["conversation"], "c1");
        assert_eq!(save["text"], "unsent note");
        state.line(&ok(&save, json!({})));

        let refetch = state
            .line(&json!({"type": "draft_changed", "bot": "b1", "conversation": "c1"}).to_string());
        let get = find(&refetch, "get_draft");
        let before_sync = state.draft_synced;
        state.line(&ok(&get, json!({"draft": "from another window"})));
        assert_eq!(state.draft.as_deref(), Some("from another window"));
        assert_ne!(state.draft_synced, before_sync);

        // Queue paused & resume_queue.
        let q_changed = state
            .line(&json!({"type": "queue_changed", "bot": "b1", "conversation": "c1"}).to_string());
        let list_q = find(&q_changed, "list_queue");
        state.line(&ok(
            &list_q,
            json!({"queue": [{"nonce": "q1", "text": "next", "mode": "plan"}], "queuePaused": true}),
        ));
        assert!(state.queue_paused);
        assert_eq!(state.queue[0].mode.as_deref(), Some("plan"));

        let resume = find(&state.resume_queue(), "resume_queue");
        assert_eq!(resume["bot"], "b1");
        state.line(&ok(&resume, json!({"queuePaused": false})));
        assert!(!state.queue_paused);
    }
}
