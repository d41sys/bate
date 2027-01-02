//! Shared contract between the service (`appd`) and the engines it runs, one
//! engine program per bot. Frames are JSON objects, one per line, size-capped
//! per direction. The full list is in `PROTOCOL.md`.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, Stdio};

pub mod agents;
pub mod apple;
pub mod base64;
pub mod brief;
pub mod browser;
pub mod claude;
pub mod connectors;
pub mod deadlines;
pub mod desktop;
pub mod dir;
pub mod fold;
pub mod keys;
pub mod memory;
pub mod net;
pub mod paths;
pub mod permissions;
pub mod pictures;
pub mod pipe;
pub mod projects;
pub mod prompts;
pub mod qr;
pub mod quick;
pub mod recording;
pub mod reveal;
pub mod risk;
pub mod routines;
pub mod rows;
pub mod safety;
pub mod schema;
pub mod secrets;
#[cfg(target_os = "macos")]
pub mod signer;
pub mod skills;
pub mod sources;
pub mod surfaces;
pub mod tooldefs;
pub mod undo;
pub mod vault;

/// Engine protocol version this build speaks; an engine announces it in `ready`.
pub const PROTOCOL: u32 = 1;
/// Largest service → engine frame, newline included (sized for inline browser screenshots).
pub const MAX_OP_FRAME: usize = 8 << 20;
/// Largest engine → service frame, newline included. Tool output is forwarded whole.
pub const MAX_EVENT_FRAME: usize = 64 << 20;
/// Tool rounds a turn may take unless the bot has its own limit.
pub const STEP_LIMIT: u32 = 100;
/// Most tool rounds a bot may be given.
pub const MAX_STEP_LIMIT: u32 = 1000;
/// The most characters of an acceptance command (`message_bot`'s `check`).
pub const MAX_CHECK: usize = 1000;
/// Window protocol version this build speaks (`hello`).
pub const WINDOW_PROTOCOL: u32 = 1;
/// Largest window → service frame, newline included.
pub const MAX_WINDOW_FRAME: usize = 1 << 20;

/// One operation sent to an engine, with the id its `response` carries back.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub id: String,
    #[serde(flatten)]
    pub op: Op,
}

/// Whether a turn may change files / run actions (`Act`), plans without changing anything
/// (`Plan`), or is a run nobody started that only reads (`ReadOnly`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnMode {
    #[default]
    Act,
    Plan,
    /// A run of a read-only routine that nobody started: the engine offers only tools that read
    /// what is on this Mac, and nothing that reaches the network. The service's own to set: a
    /// client's `mode` is `act` or `plan`.
    ReadOnly,
}

impl TurnMode {
    pub fn is_act(&self) -> bool {
        *self == Self::Act
    }

    pub fn is_plan(&self) -> bool {
        *self == Self::Plan
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Act => "act",
            Self::Plan => "plan",
            Self::ReadOnly => "read_only",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "act" => Some(Self::Act),
            "plan" => Some(Self::Plan),
            _ => None,
        }
    }
}

/// Every operation an engine implements. Closed: an unknown `type` does not parse.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum Op {
    /// Begin a new conversation for `bot`. The engine answers with a `session` event.
    Start { bot: String },
    /// Reopen an earlier conversation.
    Open { bot: String, session: String },
    /// Send a user message. `nonce` is the prompt ledger's key, echoed in `turn_start`.
    ///
    /// `check`: the turn is one the person started, and the bot's check is on: the engine has
    /// the answer checked before the turn ends (see `Event::Checked`).
    ///
    /// `check_back`: the turn is offered the `check_back` tool (only a turn the person started
    /// in the bot's own conversation, and the later turns that follow from it, are).
    ///
    /// `mode`: `act` (default) allows normal tools and permissions; `plan` restricts the turn
    /// to read-only inspection and planning without mutating files or running external actions.
    ///
    /// `ephemeral`: the conversation is off the record; the engine omits note-saving guidance
    /// and blocks writes, edits, and patches to bot or project memory notes.
    Prompt {
        nonce: String,
        text: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        check: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        check_back: bool,
        /// The turn is a run of a routine.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        routine: bool,
        #[serde(default, skip_serializing_if = "TurnMode::is_act")]
        mode: TurnMode,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        ephemeral: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output_schema: Option<Value>,
        /// Who can make a picture in this turn.
        #[serde(default, skip_serializing_if = "pictures::Maker::is_nobody")]
        pictures: pictures::Maker,
        /// Who searches the web in this turn.
        #[serde(default, skip_serializing_if = "sources::Searcher::is_nobody")]
        search: sources::Searcher,
    },
    /// Add a message to the turn that is running.
    Steer { text: String },
    /// End the running turn now.
    Abort,
    /// End one sub-agent of the running turn now, with whatever it started; the turn goes on.
    StopAgent { agent: String },
    /// Answer an open `question` with one of its `options`.
    Answer { question: String, choice: String },
    SetModel {
        model: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        effort: Option<String>,
    },
    /// What to go on with when the model of the last `SetModel` turns out to be gone (see
    /// `Event::ModelGone`); an empty `model` is the engine's default. The next `SetModel` clears it.
    InsteadModel {
        model: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        effort: Option<String>,
    },
    /// Backup model used for the rest of a turn when the primary model fails due to rate limits,
    /// quota, or server/network errors; empty clears it.
    FallbackModel { model: String },
    /// Optional Fast-slot model used for auto-compaction, summaries, read-only `fan_out`
    /// workers, and (when `auto_route` is true) simple round-0 turns; empty falls back to
    /// `BATE_FAST_MODEL`, else the bot's primary model.
    FastModel {
        model: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        auto_route: bool,
    },
    /// Go back to `entry`: in place, or as a new conversation when `fork`.
    /// When `keep_lesson` is true, summarise the discarded branch into a short
    /// untrusted note kept in the rewound or forked conversation.
    Rewind {
        entry: String,
        fork: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        keep_lesson: bool,
    },
    /// Summarise the working context now.
    Compact,
    /// Inspect the open conversation's context breakdown without calling a model or mutating state.
    ContextReport,
    /// Ask one question aside: answered with no tools from what the conversation `session` holds
    /// by now (absent: one in which nothing was said yet), also while a turn runs, and kept in
    /// no conversation. The answer is sent as `side_answer` before the request's `response`.
    SideAsk {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<String>,
        /// One row of a table the question is about, which is outside text: it is asked of no
        /// conversation then, whatever `session` says.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        row: Option<String>,
    },
    /// End the `side_ask` whose id is `request`; a turn that runs goes on.
    StopSideAsk { request: String },
    /// Call one tool of a connector (`tool` as the model names it, `<connector>__<tool>`) with `args`, with no model and no
    /// turn, and give up after 30 s. The response comes when the call is over: an error if it failed,
    /// the tool refused it, the connector's tool is blocked, or the engine is busy with a turn. The
    /// answer is sent as `call_output` before it. The service decides beforehand whether the bot may call
    /// the tool without asking.
    CallTool {
        tool: String,
        args: Map<String, Value>,
    },
    /// The bot's MCP servers: the whole list each time. The engine uses the enabled ones from its next turn on.
    Connectors {
        connectors: Vec<connectors::Connector>,
    },
    /// Clear cached failure / open-circuit state for connector `name` so the next turn reconnects.
    RetryConnector { name: String },
    /// What the user told the bot to be and do, put first in its system prompt; empty: nothing.
    Instructions { text: String },
    /// Folders, beside the bot's own, whose `skills/` the model is told about: the whole list each time, empty for none.
    SkillFolders { folders: Vec<PathBuf> },
    /// Skills of the bot's own `skills/` that are switched off, by name: the model is not told about them. The whole list each time, empty for none.
    SkillsOff { names: Vec<String> },
    /// Connector tools the user blocked for this bot, by the model's name (`<connector>__<tool>`): left out of what the model is offered, and refused if called. The whole list each time, empty for none.
    BlockedTools { names: Vec<String> },
    /// Tool rounds a turn may take before it ends with `limit`, 1 or more; without it, `STEP_LIMIT`.
    StepLimit { steps: u32 },
    /// Whether this bot is offered the `vault` tool (the person's notes); off until told otherwise.
    Vault { on: bool },
    /// What came of the open `vault` request.
    VaultResult {
        request: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// The bots this one may message: the whole list each time. `leads`: it leads its project.
    Peers {
        peers: Vec<projects::Peer>,
        #[serde(default)]
        leads: bool,
    },
    /// What came of the open `message`: the other bot's reply, or why there is none.
    Reply {
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// What came of the open `browser` request: the page as the bot sees it (plus any inline
    /// screenshot images), or why not.
    BrowserResult {
        request: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        images: Vec<Image>,
    },
    /// What came of the open `desktop` request: what the helper saw or did, or why not.
    DesktopResult {
        request: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        /// After a `look`: the number of that reading, for the actions on its elements.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reading: Option<u64>,
    },
    /// What came of the open `check_back` request: what the model is told, or why it is refused.
    CheckBackResult {
        request: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// What came of the open `propose_routine` request: what the model is told, or why the
    /// proposal is refused.
    ProposeRoutineResult {
        request: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// What came of the open `send_file` request: that the file is on its way, or why it is not
    /// sent.
    SendFileResult {
        request: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// What came of the open `recognise` request: one JSON object a line, `{page, text}` for a
    /// page that was looked at and `{text}` for why the rest was not; or why none was.
    RecogniseResult {
        request: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// What came of the open `apple` request: what the app returned, or why not.
    AppleResult {
        request: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// What came of the open `token` request: the endpoint and authorization token/key for the model call, or why there is none.
    Token {
        request: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        url: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        /// `responses` when the server speaks OpenAI's Responses API; else the chat API.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        api: Option<String>,
        /// The model to call when the engine has none of its own.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        /// The model's context size in tokens, when the server names one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        context: Option<usize>,
        /// For the request of a check (`Event::Token` with `check`) that another bot makes: who.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        checker: Option<Checker>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// `agentcore acp` only: end the agent and its whole process group and start it again, told
    /// these servers; with `load`, load the open conversation again. An error: the agent cannot
    /// load a conversation, and goes on as it was.
    Renew {
        connectors: Vec<connectors::Connector>,
        load: bool,
    },
    /// What came of the open `keep` request: without `error`, every copy is on disk.
    KeepResult {
        operation: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// The service has stored the `question` and will ask (without `error`), or could not: then
    /// the action does not run. A question the service answers by itself gets `answer` only.
    Asked {
        question: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Finish and exit.
    Stop,
}

/// See [`Event::ModelLimit`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelLimit {
    /// The server refused tools: the model can only chat.
    Tools,
    /// The server refused pictures: the model gets the text alone.
    Images,
    /// The server refused the thinking level.
    Effort,
    /// The model has no `xhigh` thinking level: it was asked with `high`.
    EffortHigh,
    /// The model wrote a tool call as text: nothing of it was run.
    WrittenCall,
}

/// Every `type` an entry of a bot's transcript can have. The service records no other
/// (`Store::append` checks this in a debug build), and the phone page's test reads this list, so
/// that a new kind cannot miss the page.
pub const TRANSCRIPT_KINDS: &[&str] = &[
    "prompt",
    "session",
    "turn_start",
    "steered",
    "text",
    "thinking",
    "tool_start",
    "tool_end",
    "tool_pictures",
    "picture",
    "agent_start",
    "agent_end",
    "undone",
    "question",
    "context",
    "retry",
    "fallback",
    "notice",
    "checked",
    "fork",
    "brief_card",
    "routine_card",
    "rewind_lesson",
    "silent",
    "structured_output",
    "sources",
    "turn_end",
];

/// One thing an installed agent offers to choose: the value it is told, and its name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    pub value: String,
    pub name: String,
}

/// Every event an engine sends. Closed: an unknown `type` does not parse.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum Event {
    /// First line from a started engine.
    Ready {
        protocol: u32,
    },
    /// Outcome of the request `id`; `error` is absent on success.
    Response {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// The conversation now open.
    Session {
        session: String,
    },
    TurnStart {
        nonce: String,
    },
    /// The running turn took a `steer` message into the conversation, between its model calls.
    Steered {
        text: String,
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
        args: Map<String, Value>,
    },
    ToolEnd {
        call: String,
        output: String,
        is_error: bool,
        /// The `operation` of the call's `keep`, which the window's Undo names: undoing it
        /// undoes every file the call changed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        undo: Option<String>,
    },
    /// The call `call` made a picture, which is kept at `path` in the bot's folder
    /// (`pictures::name_of`). It comes before the call's end.
    Picture {
        call: String,
        path: String,
        mime: String,
        width: u32,
        height: u32,
        /// The size of the file.
        bytes: u64,
    },
    /// A sub-agent began: one of the `agent` tool, or one worker of a `fan_out`. `stop_agent`
    /// ends it by its name.
    AgentStart {
        agent: String,
        /// The sub-agent that started it; none when the turn itself did.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent: Option<String>,
        /// The tool call that started it.
        call: String,
        /// What the ids of its own tool calls begin with.
        calls: String,
        task: String,
        /// The model it asks, when that is known before its first request.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        /// It only has tools that read.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        read_only: bool,
    },
    /// A sub-agent is over. The turn's end is the end of one that has none.
    AgentEnd {
        agent: String,
        state: AgentState,
        /// Tokens of its own requests (not of sub-agents it started), in and out.
        tokens: u64,
        /// Replies of its model that called tools.
        rounds: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// An installed agent's own report of a call that it names as one of the tools of Bate's
    /// bridge, once the call is over. The service shows it only when it has no row of its own
    /// for that call. Not part of the transcript.
    BridgeReport {
        call: String,
        tool: String,
        args: Map<String, Value>,
        output: String,
        is_error: bool,
    },
    /// Files that a `write`, `edit` or `apply_patch` (or a note after compacting) is about to
    /// change, as they are now. The engine waits until the service sends `keep_result` for
    /// `operation` and changes nothing unless every copy is on disk. `operation` is the first
    /// copy's id, which the call's `tool_end` names in `undo`: one undo puts back every file
    /// of the operation. Not part of the transcript.
    Keep {
        operation: String,
        copies: Vec<undo::Copy>,
    },
    /// What became of each file of `operation`, after `keep`. Not part of the transcript.
    Changed {
        operation: String,
        files: Vec<undo::Outcome>,
    },
    /// The engine waits until the service sends `answer` for `question`.
    Question {
        question: String,
        title: String,
        options: Vec<String>,
        /// Set when the question is whether an action may run: the service decides, and asks
        /// the user only where the bot's permissions say so.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kind: Option<permissions::Kind>,
        /// With `kind`: the exact action (the command, the path, the connector tool).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<String>,
        /// What the card shows under the target: the change a file edit would make, or the input
        /// of a tool. Secrets are already removed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
        /// Set when the question asks the person for a secret: the options are `Deny` only,
        /// and the service answers `Approve` once the person has typed it and it is in the Keychain (see `secrets`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        secret: Option<secrets::Wanted>,
        /// Set when the action is classified as high-risk (irreversible): forces one-shot human
        /// approval regardless of permission level or grants.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        risk: Option<risk::RiskSummary>,
        /// The sub-agent whose action it is about; none for the turn's own.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent: Option<String>,
    },
    /// A message for the bot `to`. The engine waits until the service sends `reply` for
    /// `message`. `check`: the acceptance command the service runs when `to` has done the work.
    Message {
        message: String,
        to: String,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        check: Option<String>,
    },
    /// Something to do in the bot's browser, which the service runs. The engine waits until
    /// the service sends `browser_result` for `request`.
    Browser {
        request: String,
        action: Map<String, Value>,
    },
    /// Something to do in other apps, which the service has the helper app do. The engine
    /// waits until the service sends `desktop_result` for `request`.
    Desktop {
        request: String,
        action: Map<String, Value>,
        /// The reading that the app's elements were last shown from, never the model's to give.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reading: Option<u64>,
    },
    /// Something to do in one of the user's Apple apps (`apple` module), which the service
    /// runs. The engine waits until the service sends `apple_result` for `request`.
    Apple {
        request: String,
        tool: String,
        args: Map<String, Value>,
    },
    /// Something to do with the person's notes (`vault` module), which the service does. The
    /// engine waits until the service sends `vault_result` for `request`.
    Vault {
        request: String,
        args: Map<String, Value>,
    },
    /// The model set itself a later turn (`check_back`, with `minutes` or `at`, and `note`),
    /// which the service stores; or asked for those that wait (`later_turns`, with `list` or
    /// `cancel`). The engine waits until the service sends `check_back_result` for `request`.
    /// Not part of the transcript.
    CheckBack {
        request: String,
        args: Map<String, Value>,
    },
    /// The model proposed a routine (`propose_routine`), which the service checks and shows the
    /// person as a card; only they create it. The engine waits until the service sends
    /// `propose_routine_result` for `request`. Not part of the transcript.
    ProposeRoutine {
        request: String,
        args: Map<String, Value>,
    },
    /// The model sends a file to the chat its turn came from (`send_file`, with `path`). The
    /// service looks at the file and sends it; the engine waits until it sends
    /// `send_file_result` for `request`. Not part of the transcript.
    SendFile {
        request: String,
        args: Map<String, Value>,
    },
    /// A PDF that is being read, at the absolute `path`, has pages without text: the service has
    /// them looked at as pictures, which the engine's own limits may forbid. The engine waits
    /// until the service sends `recognise_result` for `request`. Not part of the transcript.
    Recognise {
        request: String,
        path: String,
    },
    /// The connector `name` has just been loaded (started or reached) and has the tools `names`,
    /// each as the model names it (`<connector>__<tool>`), blocked ones included. `read_only` are
    /// those the server marks read-only (`readOnlyHint: true`), a claim of the server's. A connector
    /// that fails is reported on standard error instead. Not part of the transcript.
    ConnectorLoaded {
        name: String,
        names: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        read_only: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        destructive: Vec<String>,
    },
    /// Health and circuit-breaker transition for connector `name`. Not part of the transcript.
    ConnectorHealth {
        name: String,
        health: ConnectorHealthState,
        consecutive_failures: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        retry_after_ms: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// What the open `call_tool` request got: the tool's answer, cut at 64 KiB. Sent before the
    /// request's response, and only when the call went through. Not part of the transcript.
    CallOutput {
        request: String,
        output: String,
    },
    /// What the open `side_ask` request answered, sent before the request's response, and only
    /// when it succeeded. Not part of the transcript.
    SideAnswer {
        request: String,
        text: String,
    },
    /// The `side_ask` `request`, of a row, found no model that answers now: the limit of a server,
    /// a server or a connection that is down, or no model to ask. The next row would meet the same.
    /// Sent before the response, whose error says why. Not part of the transcript.
    SideHeld {
        request: String,
    },
    /// What one model request used, as the model server reported it. Sent after each request
    /// that was answered, also when the server reported nothing (`reported` false, the numbers
    /// 0). Not part of the transcript.
    Usage {
        reported: bool,
        /// The model that answered, at the server the service named for the request. Missing when
        /// another server answered, and from an installed agent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        /// The request answered a question asked aside, not the turn that may run beside it.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        side: bool,
        /// The `side_ask` it answered, when that was of a row.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
        #[serde(flatten)]
        tokens: Tokens,
    },
    /// How full the model is: `used` tokens of the `size` it holds. Sent after each request of the
    /// turn itself whose input the server counted (not a sub-agent's, a check's or a summary's),
    /// and after a summary took the older messages' place (then `used` is a guess). Part of the
    /// transcript: the windows show it.
    Context {
        used: u64,
        size: u64,
    },
    /// What an installed agent lets the person choose, as it reports it: its models and how
    /// hard they think, which of each is chosen, and the model that ran last. Sent when one of
    /// them changes. Not part of the transcript.
    AgentConfig {
        #[serde(default)]
        models: Vec<Choice>,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        model: String,
        #[serde(default)]
        efforts: Vec<Choice>,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        effort: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        running: String,
        /// The model, or the level, that was chosen and that the agent did not take; the
        /// fields above are what it is on.
        #[serde(
            rename = "refusedModel",
            default,
            skip_serializing_if = "String::is_empty"
        )]
        refused_model: String,
        #[serde(
            rename = "refusedEffort",
            default,
            skip_serializing_if = "String::is_empty"
        )]
        refused_effort: String,
    },
    /// How much of a limit of the person's own plan an installed agent says is used: `window`
    /// is the agent's name for it, `resets_at` Unix seconds. Sent when it changes. Not part of
    /// the transcript.
    PlanLimit {
        window: String,
        percent: u8,
        #[serde(rename = "resetsAt", default, skip_serializing_if = "Option::is_none")]
        resets_at: Option<u64>,
    },
    /// The turn that ends next with an error was refused by the limit of the person's own plan;
    /// `resets_at` (Unix seconds) when the provider says when that limit starts over. Not part of
    /// the transcript: the service puts it on the turn's end.
    PlanStopped {
        #[serde(rename = "resetsAt", default, skip_serializing_if = "Option::is_none")]
        resets_at: Option<u64>,
    },
    /// Context window breakdown for the open `context_report` request (`request` is the op's `id`).
    /// Sent before that request's response. Not part of the transcript.
    ContextReport {
        request: String,
        report: ContextReport,
    },
    /// The engine asks the service for the endpoint and token before a model call.
    /// The engine waits until the service sends `token` for `request`.
    Token {
        request: String,
        /// The request is for the check of an answer (see `Event::Checked`): the service may
        /// answer with the model that checks, and who.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        check: bool,
        /// The request is for a question asked aside, not for the turn that may run beside it.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        side: bool,
        /// The request is for a picture: the service answers with the model server and the
        /// picture model named for it.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        picture: bool,
        /// The model the engine was told to call; none: it takes the one the service names.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
    },
    /// A model call failed in a way that may pass; the engine asks again after `wait_ms`.
    /// This is retry `attempt` of at most `of`.
    Retry {
        attempt: u32,
        of: u32,
        wait_ms: u64,
        error: String,
    },
    /// Primary model failed after retries (or hit quota); engine switched to `to` for this turn.
    Fallback {
        from: String,
        to: String,
        error: String,
    },
    /// The server or the agent does not offer `model`, the one of the last `SetModel`, any more:
    /// the engine went on with that of `InsteadModel`. Only sent when it was told one.
    ModelGone {
        model: String,
    },
    /// Something `model` does not take, or did that was not acted on. The service says it in a
    /// plain sentence; the engine asked without it, so the turn went on.
    ModelLimit {
        model: String,
        limit: ModelLimit,
    },
    /// What the check of the bot's answer said, with the check's own words in `note`, and the
    /// `by` that made it: a model's name, or a bot's (empty when none was reached). Part of the transcript, between the
    /// bot's text and the end of the turn; never the bot's text.
    Checked {
        result: CheckResult,
        note: String,
        #[serde(default)]
        by: String,
    },
    /// An Actionable Brief Card emitted by `emit_brief_card` with pre-drafted Approve/Edit/Dismiss actions.
    BriefCard {
        id: String,
        title: String,
        summary: String,
        actions: Vec<brief::BriefAction>,
    },
    /// Short summary of a discarded branch produced by `rewind` with `keepLesson: true`.
    /// Sent before the rewind's `response`; recorded in the rewound or forked transcript by the service.
    RewindLesson {
        lesson: String,
    },
    /// Explicit silent no-op exit emitted by `nothing_to_report` during proactive routines/watches.
    Silent {
        #[serde(default)]
        reason: String,
    },
    /// What `note_for_next_run` keeps for the next run of the routine. Not part of the transcript.
    RunNote {
        note: String,
    },
    /// Validated structured output emitted by `final_output` when `Op::Prompt` carries `output_schema`.
    StructuredOutput {
        value: Value,
    },
    /// The pages the turn's reply rests on (see `sources`), just before the end of a turn that
    /// used the web and replied. At most `sources::MAX`, no page twice.
    Sources {
        sources: Vec<sources::Source>,
    },
    TurnEnd {
        reason: TurnEnd,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
}

/// Category of tokens contributing to a bot's model context window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContextCategory {
    Instructions,
    Memory,
    Skills,
    Connectors,
    History,
    ToolOutputs,
}

/// Byte and estimated token count for one category of a bot's context window.
/// Carries only aggregate counts — never raw file names, note text, connector URLs, or outputs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextSegment {
    pub kind: ContextCategory,
    pub bytes: usize,
    pub tokens: usize,
}

/// Breakdown of a bot's model context window and output-aware input room.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextReport {
    /// Fixed 6-item list, one per `ContextCategory`.
    pub segments: Vec<ContextSegment>,
    /// Exact sum of `segments.iter().map(|s| s.tokens)`.
    pub total_tokens: usize,
    /// Model's total context window in tokens.
    pub context_limit: usize,
    /// Tokens reserved for model output and thinking budget.
    pub output_reservation: usize,
    /// Effective input room after reserving output tokens (floored at 25% of `context_limit`).
    pub input_room: usize,
    /// Auto-compaction threshold (`input_room * 7 / 10`).
    pub compaction_threshold: usize,
    /// True when `total_tokens > compaction_threshold`.
    pub auto_compaction_pending: bool,
    /// Calibrated EMA bytes-per-token rate from the session, clamped to `[1.5, 8.0]`.
    pub bytes_per_token: f64,
}

/// Health and circuit-breaker state of a bot's MCP connector.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectorHealthState {
    Healthy,
    Degraded,
    Open,
    HalfOpen,
    Failed,
}

/// An inline base64-encoded image returned by a tool (e.g. a browser screenshot) for
/// vision-capable models.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Image {
    pub media_type: String,
    pub data: String,
}

/// The bot that makes a check: its name, and its own instructions, which the check's request
/// has after the rules of the check.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checker {
    pub name: String,
    pub instructions: String,
}

/// How a check of an answer went.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckResult {
    /// The check found nothing to fix.
    Passed,
    /// The check found something: its notes go to the bot, which works once more.
    Failed,
    /// The last check the turn allows found something: the turn ends with the answer as it is.
    NotPassed,
    /// The check could not be made (`note` says why): the turn ends as if it had no check.
    NotChecked,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// Tokens a model server said were used. `input` counts all the request's input, `cached`
/// is the part of it that came from the server's cache, and `cache_write` is the part written
/// into the server's cache (e.g. Anthropic `cache_creation_input_tokens`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tokens {
    #[serde(default)]
    pub input: u64,
    #[serde(default)]
    pub cached: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub cache_write: u64,
    #[serde(default)]
    pub output: u64,
}

impl Tokens {
    /// What a limit counts: input and output.
    pub fn total(&self) -> u64 {
        self.input.saturating_add(self.output)
    }
}

impl std::ops::AddAssign for Tokens {
    fn add_assign(&mut self, other: Tokens) {
        self.input = self.input.saturating_add(other.input);
        self.cached = self.cached.saturating_add(other.cached);
        self.cache_write = self.cache_write.saturating_add(other.cache_write);
        self.output = self.output.saturating_add(other.output);
    }
}

/// How a sub-agent ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentState {
    /// It answered.
    Done,
    /// It ended without an answer; `error` says why.
    Failed,
    /// It was stopped, alone or with the turn.
    Stopped,
}

/// How a turn ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnEnd {
    Done,
    Aborted,
    Error,
    /// A limit stopped the turn; `error` says which: the tool rounds it used up, or the
    /// bot's token limit.
    Limit,
}

/// Words in front of what was said in an imported conversation, where the bot is given it. An
/// engine that finds them in a session makes no memory notes of that session by itself.
pub const IMPORTED_RECORD: &str = "the record of an imported conversation";

/// Writes one frame. Frames over `limit` (newline included) are refused, not split.
pub fn write_frame(out: &mut impl Write, frame: &impl Serialize, limit: usize) -> io::Result<()> {
    let mut line = serde_json::to_vec(frame)?;
    line.push(b'\n');
    if line.len() > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("frame of {} bytes exceeds {limit}", line.len()),
        ));
    }
    out.write_all(&line)?;
    out.flush()
}

/// Reads one frame. `Ok(None)` at end of stream.
/// - A line over `limit` (newline included) is `Err(FileTooLarge)`: the rest of
///   that line is still unread, so the caller must drop the connection.
/// - A line that does not parse as `T` is `Err(InvalidData)` after it has been
///   consumed, so the caller may read on.
pub fn read_frame<T: DeserializeOwned>(
    input: &mut impl BufRead,
    limit: usize,
    buf: &mut Vec<u8>,
) -> io::Result<Option<T>> {
    buf.clear();
    loop {
        let chunk = input.fill_buf()?;
        if chunk.is_empty() {
            if buf.is_empty() {
                return Ok(None);
            }
            break;
        }
        let n = chunk
            .iter()
            .position(|&b| b == b'\n')
            .unwrap_or(chunk.len());
        buf.extend_from_slice(&chunk[..n]);
        if buf.len() >= limit {
            return Err(io::Error::new(
                io::ErrorKind::FileTooLarge,
                "frame too large",
            ));
        }
        if n < chunk.len() {
            input.consume(n + 1);
            break;
        }
        input.consume(n);
    }
    serde_json::from_slice(buf)
        .map(Some)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// The engine program: `$APPD_ENGINE`, else `agentcore` next to the running
/// executable, else `agentcore` on `PATH`. A relative `$APPD_ENGINE` resolves
/// against the service's working directory, not the bot's folder.
pub fn engine_program() -> PathBuf {
    if let Some(p) = std::env::var_os("APPD_ENGINE").filter(|p| !p.is_empty()) {
        let p = PathBuf::from(p);
        // The engine runs in the bot's folder, so a relative path would resolve there; a bare name stays a `PATH` lookup.
        return if p.components().count() > 1 {
            std::path::absolute(&p).unwrap_or(p)
        } else {
            p
        };
    }
    let sibling = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|d| d.join("agentcore")));
    sibling.unwrap_or_else(|| PathBuf::from("agentcore"))
}

/// A running engine program. `output` can move to its own reader thread.
pub struct Engine {
    pub child: Child,
    pub input: EngineInput,
    pub output: EngineOutput,
    /// The engine's own diagnostics; the service copies them into its log.
    pub stderr: ChildStderr,
}

pub struct EngineInput(ChildStdin);

pub struct EngineOutput {
    stdout: BufReader<ChildStdout>,
    buf: Vec<u8>,
}

impl Engine {
    /// Starts `program` with the bot's folder `workdir` as its working directory.
    /// The caller reads `ready` first, and must drain `stderr` so the engine never blocks on it.
    pub fn spawn(program: &Path, workdir: &Path) -> io::Result<Engine> {
        let mut command = Command::new(program);
        command.current_dir(workdir);
        Engine::run(command)
    }

    /// Starts an engine with a command the caller prepared (its program, folder and limits). It leads
    /// a process group: launchd may end the service's whole group at once, and only the engine can
    /// end what it runs in other groups, which it does when its input closes.
    pub fn run(mut command: Command) -> io::Result<Engine> {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()?;
        let stdin = child.stdin.take().expect("stdin is piped");
        let stdout = child.stdout.take().expect("stdout is piped");
        let stderr = child.stderr.take().expect("stderr is piped");
        Ok(Engine {
            child,
            input: EngineInput(stdin),
            output: EngineOutput {
                stdout: BufReader::new(stdout),
                buf: Vec::new(),
            },
            stderr,
        })
    }
}

impl EngineInput {
    pub fn send(&mut self, id: &str, op: &Op) -> io::Result<()> {
        #[derive(Serialize)]
        struct Borrowed<'a> {
            id: &'a str,
            #[serde(flatten)]
            op: &'a Op,
        }
        write_frame(&mut self.0, &Borrowed { id, op }, MAX_OP_FRAME)
    }
}

impl EngineOutput {
    /// Next event; `Ok(None)` once the engine closed its output. Errors as in `read_frame`.
    pub fn recv(&mut self) -> io::Result<Option<Event>> {
        read_frame(&mut self.stdout, MAX_EVENT_FRAME, &mut self.buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn turn_mode_serde_defaults_omits_act_round_trips_plan_and_rejects_invalid() {
        assert_eq!(TurnMode::default(), TurnMode::Act);
        assert!(TurnMode::Act.is_act() && !TurnMode::Act.is_plan());
        assert!(TurnMode::Plan.is_plan() && !TurnMode::Plan.is_act());
        assert_eq!(TurnMode::parse("act"), Some(TurnMode::Act));
        assert_eq!(TurnMode::parse("plan"), Some(TurnMode::Plan));
        assert_eq!(TurnMode::parse("bogus"), None);

        // Existing prompt JSON without `mode` deserializes cleanly as `TurnMode::Act`.
        let legacy: Op =
            serde_json::from_value(json!({"type": "prompt", "nonce": "n1", "text": "hello"}))
                .unwrap();
        assert_eq!(
            legacy,
            Op::Prompt {
                nonce: "n1".into(),
                text: "hello".into(),
                check: false,
                check_back: false,
                routine: false,
                mode: TurnMode::Act,
                ephemeral: false,
                output_schema: None,
                pictures: pictures::Maker::Nobody,
                search: sources::Searcher::Nobody,
            }
        );
        // `TurnMode::Act` is omitted on serialization so wire frames stay backward-compatible.
        assert_eq!(
            serde_json::to_value(&legacy).unwrap(),
            json!({"type": "prompt", "nonce": "n1", "text": "hello"})
        );

        // `"plan"` round-trips cleanly.
        let plan_json = json!({"type": "prompt", "nonce": "n2", "text": "inspect", "mode": "plan"});
        let plan_op: Op = serde_json::from_value(plan_json.clone()).unwrap();
        assert_eq!(
            plan_op,
            Op::Prompt {
                nonce: "n2".into(),
                text: "inspect".into(),
                check: false,
                check_back: false,
                routine: false,
                mode: TurnMode::Plan,
                ephemeral: false,
                output_schema: None,
                pictures: pictures::Maker::Nobody,
                search: sources::Searcher::Nobody,
            }
        );
        assert_eq!(serde_json::to_value(&plan_op).unwrap(), plan_json);

        // Invalid mode string fails deserialization.
        assert!(
            serde_json::from_value::<Op>(json!({
                "type": "prompt",
                "nonce": "n3",
                "text": "hi",
                "mode": "bogus"
            }))
            .is_err()
        );
        assert!(serde_json::from_str::<TurnMode>("\"invalid\"").is_err());
    }
}
