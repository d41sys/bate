use proto::{
    AgentState, CheckResult, ConnectorHealthState, ContextReport, Event, Op, Tokens, TurnEnd,
};
use serde_json::Map;
use std::collections::BTreeSet;

const PROTOCOL_DOC: &str = include_str!("../../PROTOCOL.md");

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum OpKind {
    Start,
    Open,
    Prompt,
    Steer,
    Abort,
    StopAgent,
    Answer,
    SetModel,
    InsteadModel,
    FallbackModel,
    FastModel,
    Rewind,
    Compact,
    ContextReport,
    SideAsk,
    StopSideAsk,
    CallTool,
    Connectors,
    Renew,
    RetryConnector,
    Instructions,
    SkillFolders,
    SkillsOff,
    BlockedTools,
    StepLimit,
    Peers,
    Reply,
    BrowserResult,
    DesktopResult,
    CheckBackResult,
    ProposeRoutineResult,
    SendFileResult,
    RecogniseResult,
    AppleResult,
    Vault,
    VaultResult,
    Token,
    KeepResult,
    Asked,
    Stop,
}

impl OpKind {
    const ALL: &[Self] = &[
        Self::Start,
        Self::Open,
        Self::Prompt,
        Self::Steer,
        Self::Abort,
        Self::StopAgent,
        Self::Answer,
        Self::SetModel,
        Self::InsteadModel,
        Self::FallbackModel,
        Self::FastModel,
        Self::Rewind,
        Self::Compact,
        Self::ContextReport,
        Self::SideAsk,
        Self::StopSideAsk,
        Self::CallTool,
        Self::Connectors,
        Self::Renew,
        Self::RetryConnector,
        Self::Instructions,
        Self::SkillFolders,
        Self::SkillsOff,
        Self::BlockedTools,
        Self::StepLimit,
        Self::Peers,
        Self::Reply,
        Self::BrowserResult,
        Self::DesktopResult,
        Self::CheckBackResult,
        Self::ProposeRoutineResult,
        Self::SendFileResult,
        Self::RecogniseResult,
        Self::AppleResult,
        Self::Vault,
        Self::VaultResult,
        Self::Token,
        Self::KeepResult,
        Self::Asked,
        Self::Stop,
    ];

    fn sample(self) -> Op {
        match self {
            Self::Start => Op::Start { bot: String::new() },
            Self::Open => Op::Open {
                bot: String::new(),
                session: String::new(),
            },
            Self::Prompt => Op::Prompt {
                nonce: String::new(),
                text: String::new(),
                check: false,
                check_back: false,
                routine: false,
                mode: proto::TurnMode::Act,
                ephemeral: false,
                output_schema: None,
                pictures: proto::pictures::Maker::Nobody,
                search: proto::sources::Searcher::Nobody,
            },
            Self::Steer => Op::Steer {
                text: String::new(),
            },
            Self::Abort => Op::Abort,
            Self::StopAgent => Op::StopAgent {
                agent: String::new(),
            },
            Self::Answer => Op::Answer {
                question: String::new(),
                choice: String::new(),
            },
            Self::SetModel => Op::SetModel {
                model: String::new(),
                effort: None,
            },
            Self::InsteadModel => Op::InsteadModel {
                model: String::new(),
                effort: None,
            },
            Self::FallbackModel => Op::FallbackModel {
                model: String::new(),
            },
            Self::FastModel => Op::FastModel {
                model: String::new(),
                auto_route: false,
            },
            Self::Rewind => Op::Rewind {
                entry: String::new(),
                fork: false,
                keep_lesson: false,
            },
            Self::Compact => Op::Compact { ephemeral: false },
            Self::ContextReport => Op::ContextReport,
            Self::SideAsk => Op::SideAsk {
                text: String::new(),
                session: None,
            },
            Self::StopSideAsk => Op::StopSideAsk {
                request: String::new(),
            },
            Self::CallTool => Op::CallTool {
                tool: String::new(),
                args: Map::new(),
            },
            Self::Connectors => Op::Connectors {
                connectors: Vec::new(),
            },
            Self::Renew => Op::Renew {
                connectors: Vec::new(),
                load: false,
            },
            Self::RetryConnector => Op::RetryConnector {
                name: String::new(),
            },
            Self::Instructions => Op::Instructions {
                text: String::new(),
            },
            Self::SkillFolders => Op::SkillFolders {
                folders: Vec::new(),
            },
            Self::SkillsOff => Op::SkillsOff { names: Vec::new() },
            Self::BlockedTools => Op::BlockedTools { names: Vec::new() },
            Self::StepLimit => Op::StepLimit { steps: 1 },
            Self::Peers => Op::Peers {
                peers: Vec::new(),
                leads: false,
            },
            Self::Reply => Op::Reply {
                message: String::new(),
                text: None,
                error: None,
            },
            Self::BrowserResult => Op::BrowserResult {
                request: String::new(),
                output: None,
                error: None,
                images: Vec::new(),
                active_profile: None,
            },
            Self::DesktopResult => Op::DesktopResult {
                request: String::new(),
                output: None,
                error: None,
                reading: None,
            },
            Self::ProposeRoutineResult => Op::ProposeRoutineResult {
                request: String::new(),
                output: None,
                error: None,
            },
            Self::RecogniseResult => Op::RecogniseResult {
                request: String::new(),
                output: None,
                error: None,
            },
            Self::SendFileResult => Op::SendFileResult {
                request: String::new(),
                output: None,
                error: None,
            },
            Self::CheckBackResult => Op::CheckBackResult {
                request: String::new(),
                output: None,
                error: None,
            },
            Self::AppleResult => Op::AppleResult {
                request: String::new(),
                output: None,
                error: None,
            },
            Self::Vault => Op::Vault { on: false },
            Self::VaultResult => Op::VaultResult {
                request: String::new(),
                output: None,
                error: None,
            },
            Self::Token => Op::Token {
                request: String::new(),
                url: None,
                key: None,
                api: None,
                model: None,
                context: None,
                checker: None,
                error: None,
            },
            Self::KeepResult => Op::KeepResult {
                operation: String::new(),
                error: None,
            },
            Self::Asked => Op::Asked {
                question: String::new(),
                error: None,
            },
            Self::Stop => Op::Stop,
        }
    }

    fn of(op: &Op) -> Self {
        match op {
            Op::Start { .. } => Self::Start,
            Op::Open { .. } => Self::Open,
            Op::Prompt { .. } => Self::Prompt,
            Op::Steer { .. } => Self::Steer,
            Op::Abort => Self::Abort,
            Op::StopAgent { .. } => Self::StopAgent,
            Op::Answer { .. } => Self::Answer,
            Op::SetModel { .. } => Self::SetModel,
            Op::InsteadModel { .. } => Self::InsteadModel,
            Op::FallbackModel { .. } => Self::FallbackModel,
            Op::FastModel { .. } => Self::FastModel,
            Op::Rewind { .. } => Self::Rewind,
            Op::Compact { .. } => Self::Compact,
            Op::ContextReport => Self::ContextReport,
            Op::SideAsk { .. } => Self::SideAsk,
            Op::StopSideAsk { .. } => Self::StopSideAsk,
            Op::CallTool { .. } => Self::CallTool,
            Op::Connectors { .. } => Self::Connectors,
            Op::Renew { .. } => Self::Renew,
            Op::RetryConnector { .. } => Self::RetryConnector,
            Op::Instructions { .. } => Self::Instructions,
            Op::SkillFolders { .. } => Self::SkillFolders,
            Op::SkillsOff { .. } => Self::SkillsOff,
            Op::BlockedTools { .. } => Self::BlockedTools,
            Op::StepLimit { .. } => Self::StepLimit,
            Op::Peers { .. } => Self::Peers,
            Op::Reply { .. } => Self::Reply,
            Op::BrowserResult { .. } => Self::BrowserResult,
            Op::DesktopResult { .. } => Self::DesktopResult,
            Op::CheckBackResult { .. } => Self::CheckBackResult,
            Op::ProposeRoutineResult { .. } => Self::ProposeRoutineResult,
            Op::SendFileResult { .. } => Self::SendFileResult,
            Op::RecogniseResult { .. } => Self::RecogniseResult,
            Op::AppleResult { .. } => Self::AppleResult,
            Op::Vault { .. } => Self::Vault,
            Op::VaultResult { .. } => Self::VaultResult,
            Op::Token { .. } => Self::Token,
            Op::KeepResult { .. } => Self::KeepResult,
            Op::Asked { .. } => Self::Asked,
            Op::Stop => Self::Stop,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum EventKind {
    Ready,
    Response,
    Session,
    TurnStart,
    Steered,
    Text,
    Thinking,
    ToolStart,
    ToolEnd,
    Picture,
    BridgeReport,
    Keep,
    Changed,
    AgentStart,
    AgentEnd,
    Question,
    Message,
    Browser,
    Desktop,
    Apple,
    Vault,
    CheckBack,
    ProposeRoutine,
    SendFile,
    Recognise,
    ConnectorLoaded,
    ConnectorHealth,
    CallOutput,
    SideAnswer,
    Usage,
    Context,
    ContextReport,
    AgentConfig,
    PlanLimit,
    PlanStopped,
    Token,
    Retry,
    Fallback,
    Checked,
    BriefCard,
    RewindLesson,
    Silent,
    RunNote,
    NoteUnsaved,
    StructuredOutput,
    Sources,
    TurnEnd,
    ModelLimit,
    ModelGone,
}

impl EventKind {
    const ALL: &[Self] = &[
        Self::Ready,
        Self::Response,
        Self::Session,
        Self::TurnStart,
        Self::Steered,
        Self::Text,
        Self::Thinking,
        Self::ToolStart,
        Self::ToolEnd,
        Self::Picture,
        Self::BridgeReport,
        Self::Keep,
        Self::Changed,
        Self::AgentStart,
        Self::AgentEnd,
        Self::Question,
        Self::Message,
        Self::Browser,
        Self::Desktop,
        Self::Apple,
        Self::Vault,
        Self::CheckBack,
        Self::ProposeRoutine,
        Self::SendFile,
        Self::Recognise,
        Self::ConnectorLoaded,
        Self::ConnectorHealth,
        Self::CallOutput,
        Self::SideAnswer,
        Self::Usage,
        Self::Context,
        Self::ContextReport,
        Self::AgentConfig,
        Self::PlanLimit,
        Self::PlanStopped,
        Self::Token,
        Self::Retry,
        Self::Fallback,
        Self::Checked,
        Self::BriefCard,
        Self::RewindLesson,
        Self::Silent,
        Self::RunNote,
        Self::NoteUnsaved,
        Self::ModelLimit,
        Self::ModelGone,
        Self::StructuredOutput,
        Self::Sources,
        Self::TurnEnd,
    ];

    fn sample(self) -> Event {
        match self {
            Self::Ready => Event::Ready { protocol: 1 },
            Self::Response => Event::Response {
                id: String::new(),
                error: None,
            },
            Self::Session => Event::Session {
                session: String::new(),
            },
            Self::TurnStart => Event::TurnStart {
                nonce: String::new(),
            },
            Self::Steered => Event::Steered {
                text: String::new(),
            },
            Self::Text => Event::Text {
                delta: String::new(),
            },
            Self::Thinking => Event::Thinking {
                delta: String::new(),
            },
            Self::ToolStart => Event::ToolStart {
                call: String::new(),
                tool: String::new(),
                args: Map::new(),
            },
            Self::BridgeReport => Event::BridgeReport {
                call: String::new(),
                tool: String::new(),
                args: serde_json::Map::new(),
                output: String::new(),
                is_error: false,
            },
            Self::Picture => Event::Picture {
                call: String::new(),
                path: String::new(),
                mime: String::new(),
                width: 0,
                height: 0,
                bytes: 0,
            },
            Self::ToolEnd => Event::ToolEnd {
                call: String::new(),
                output: String::new(),
                is_error: false,
                undo: None,
            },
            Self::Keep => Event::Keep {
                operation: String::new(),
                copies: Vec::new(),
            },
            Self::Changed => Event::Changed {
                operation: String::new(),
                files: Vec::new(),
            },
            Self::Question => Event::Question {
                question: String::new(),
                title: String::new(),
                options: Vec::new(),
                kind: None,
                target: None,
                detail: None,
                secret: None,
                risk: None,
                agent: None,
            },
            Self::AgentStart => Event::AgentStart {
                agent: String::new(),
                parent: None,
                call: String::new(),
                calls: String::new(),
                task: String::new(),
                model: None,
                read_only: false,
            },
            Self::AgentEnd => Event::AgentEnd {
                agent: String::new(),
                state: AgentState::Done,
                tokens: 0,
                rounds: 0,
                error: None,
            },
            Self::Message => Event::Message {
                message: String::new(),
                to: String::new(),
                text: String::new(),
                check: None,
            },
            Self::Browser => Event::Browser {
                request: String::new(),
                action: Map::new(),
            },
            Self::Desktop => Event::Desktop {
                request: String::new(),
                action: Map::new(),
                reading: None,
            },
            Self::Vault => Event::Vault {
                request: String::new(),
                args: Map::new(),
            },
            Self::Apple => Event::Apple {
                request: String::new(),
                tool: String::new(),
                args: Map::new(),
            },
            Self::ProposeRoutine => Event::ProposeRoutine {
                request: String::new(),
                args: Map::new(),
            },
            Self::Recognise => Event::Recognise {
                request: String::new(),
                path: String::new(),
            },
            Self::SendFile => Event::SendFile {
                request: String::new(),
                args: Map::new(),
            },
            Self::CheckBack => Event::CheckBack {
                request: String::new(),
                args: Map::new(),
            },
            Self::ConnectorLoaded => Event::ConnectorLoaded {
                name: String::new(),
                names: Vec::new(),
                read_only: Vec::new(),
                destructive: Vec::new(),
            },
            Self::ConnectorHealth => Event::ConnectorHealth {
                name: String::new(),
                health: ConnectorHealthState::Degraded,
                consecutive_failures: 1,
                retry_after_ms: None,
                error: None,
            },
            Self::CallOutput => Event::CallOutput {
                request: String::new(),
                output: String::new(),
            },
            Self::SideAnswer => Event::SideAnswer {
                request: String::new(),
                text: String::new(),
            },
            Self::Usage => Event::Usage {
                reported: false,
                model: None,
                side: false,
                tokens: Tokens::default(),
            },
            Self::Context => Event::Context { used: 0, size: 0 },
            Self::AgentConfig => Event::AgentConfig {
                models: Vec::new(),
                model: String::new(),
                efforts: Vec::new(),
                effort: String::new(),
                running: String::new(),
                refused_model: String::new(),
                refused_effort: String::new(),
            },
            Self::PlanStopped => Event::PlanStopped { resets_at: Some(0) },
            Self::PlanLimit => Event::PlanLimit {
                window: String::new(),
                percent: 0,
                resets_at: None,
            },
            Self::ContextReport => Event::ContextReport {
                request: String::new(),
                report: ContextReport {
                    segments: Vec::new(),
                    total_tokens: 0,
                    context_limit: 0,
                    output_reservation: 0,
                    input_room: 0,
                    compaction_threshold: 0,
                    auto_compaction_pending: false,
                    bytes_per_token: 4.0,
                },
            },
            Self::Token => Event::Token {
                request: String::new(),
                check: false,
                side: false,
                picture: false,
                model: None,
            },
            Self::Retry => Event::Retry {
                attempt: 1,
                of: 5,
                wait_ms: 1000,
                error: String::new(),
            },
            Self::Fallback => Event::Fallback {
                from: String::new(),
                to: String::new(),
                error: String::new(),
            },
            Self::Checked => Event::Checked {
                result: CheckResult::Passed,
                note: String::new(),
                by: String::new(),
            },
            Self::BriefCard => Event::BriefCard {
                id: String::new(),
                title: String::new(),
                summary: String::new(),
                actions: Vec::new(),
            },
            Self::RewindLesson => Event::RewindLesson {
                lesson: String::new(),
            },
            Self::ModelGone => Event::ModelGone {
                model: String::new(),
            },
            Self::ModelLimit => Event::ModelLimit {
                model: String::new(),
                limit: proto::ModelLimit::Tools,
            },
            Self::Silent => Event::Silent {
                reason: String::new(),
            },
            Self::NoteUnsaved => Event::NoteUnsaved {
                note: String::new(),
                error: String::new(),
            },
            Self::RunNote => Event::RunNote {
                note: String::new(),
            },
            Self::StructuredOutput => Event::StructuredOutput {
                value: serde_json::Value::Null,
            },
            Self::Sources => Event::Sources {
                sources: Vec::new(),
            },
            Self::TurnEnd => Event::TurnEnd {
                reason: TurnEnd::Done,
                error: None,
            },
        }
    }

    fn of(ev: &Event) -> Self {
        match ev {
            Event::Ready { .. } => Self::Ready,
            Event::Response { .. } => Self::Response,
            Event::Session { .. } => Self::Session,
            Event::TurnStart { .. } => Self::TurnStart,
            Event::Steered { .. } => Self::Steered,
            Event::Text { .. } => Self::Text,
            Event::Thinking { .. } => Self::Thinking,
            Event::ToolStart { .. } => Self::ToolStart,
            Event::ToolEnd { .. } => Self::ToolEnd,
            Event::Picture { .. } => Self::Picture,
            Event::BridgeReport { .. } => Self::BridgeReport,
            Event::Keep { .. } => Self::Keep,
            Event::Changed { .. } => Self::Changed,
            Event::Question { .. } => Self::Question,
            Event::AgentStart { .. } => Self::AgentStart,
            Event::AgentEnd { .. } => Self::AgentEnd,
            Event::Message { .. } => Self::Message,
            Event::Browser { .. } => Self::Browser,
            Event::Desktop { .. } => Self::Desktop,
            Event::Apple { .. } => Self::Apple,
            Event::Vault { .. } => Self::Vault,
            Event::CheckBack { .. } => Self::CheckBack,
            Event::ProposeRoutine { .. } => Self::ProposeRoutine,
            Event::SendFile { .. } => Self::SendFile,
            Event::Recognise { .. } => Self::Recognise,
            Event::ConnectorLoaded { .. } => Self::ConnectorLoaded,
            Event::ConnectorHealth { .. } => Self::ConnectorHealth,
            Event::CallOutput { .. } => Self::CallOutput,
            Event::SideAnswer { .. } => Self::SideAnswer,
            Event::Usage { .. } => Self::Usage,
            Event::Context { .. } => Self::Context,
            Event::ContextReport { .. } => Self::ContextReport,
            Event::AgentConfig { .. } => Self::AgentConfig,
            Event::PlanLimit { .. } => Self::PlanLimit,
            Event::PlanStopped { .. } => Self::PlanStopped,
            Event::Token { .. } => Self::Token,
            Event::Retry { .. } => Self::Retry,
            Event::Fallback { .. } => Self::Fallback,
            Event::Checked { .. } => Self::Checked,
            Event::BriefCard { .. } => Self::BriefCard,
            Event::RewindLesson { .. } => Self::RewindLesson,
            Event::ModelGone { .. } => Self::ModelGone,
            Event::ModelLimit { .. } => Self::ModelLimit,
            Event::Silent { .. } => Self::Silent,
            Event::RunNote { .. } => Self::RunNote,
            Event::NoteUnsaved { .. } => Self::NoteUnsaved,
            Event::StructuredOutput { .. } => Self::StructuredOutput,
            Event::Sources { .. } => Self::Sources,
            Event::TurnEnd { .. } => Self::TurnEnd,
        }
    }
}

fn parse_table_types(doc: &str, heading: &str) -> BTreeSet<String> {
    let mut lines = doc.lines();
    let found = lines.by_ref().any(|line| line.trim() == heading);
    assert!(found, "heading `{heading}` not found in PROTOCOL.md");

    let header_found = lines
        .by_ref()
        .any(|line| line.trim_start().starts_with("| `type` |"));
    assert!(
        header_found,
        "table header not found under `{heading}` in PROTOCOL.md"
    );
    let sep = lines
        .next()
        .expect("missing markdown table separator row in PROTOCOL.md");
    assert!(
        sep.trim_start().starts_with("|---"),
        "unexpected separator row under `{heading}`: {sep}"
    );

    let mut types = BTreeSet::new();
    for line in lines {
        let trimmed = line.trim();
        if !trimmed.starts_with('|') {
            break;
        }
        let first_cell = trimmed
            .split('|')
            .nth(1)
            .expect("markdown table row missing first cell")
            .trim();
        let tag = first_cell
            .strip_prefix('`')
            .and_then(|s| s.strip_suffix('`'))
            .unwrap_or_else(|| {
                panic!("expected backtick-wrapped type under `{heading}`, got `{first_cell}`")
            });
        assert!(
            types.insert(tag.to_owned()),
            "duplicate `{tag}` row under `{heading}` in PROTOCOL.md"
        );
    }
    types
}

#[test]
fn protocol_doc_tables_match_proto_op_and_event_variants() {
    let unique_ops: BTreeSet<OpKind> = OpKind::ALL.iter().copied().collect();
    assert_eq!(unique_ops.len(), OpKind::ALL.len());

    let mut proto_ops = BTreeSet::new();
    for &kind in OpKind::ALL {
        let op = kind.sample();
        assert_eq!(OpKind::of(&op), kind);
        let value = serde_json::to_value(&op).expect("Op serializes to JSON");
        let tag = value["type"]
            .as_str()
            .expect("Op JSON has string `type` tag")
            .to_owned();
        assert!(proto_ops.insert(tag), "duplicate Op type tag for {kind:?}");
    }
    let doc_ops = parse_table_types(PROTOCOL_DOC, "## Operations (service → engine)");
    assert_eq!(proto_ops, doc_ops, "PROTOCOL.md Operations table drifted");

    let unique_events: BTreeSet<EventKind> = EventKind::ALL.iter().copied().collect();
    assert_eq!(unique_events.len(), EventKind::ALL.len());

    let mut proto_events = BTreeSet::new();
    for &kind in EventKind::ALL {
        let ev = kind.sample();
        assert_eq!(EventKind::of(&ev), kind);
        let value = serde_json::to_value(&ev).expect("Event serializes to JSON");
        let tag = value["type"]
            .as_str()
            .expect("Event JSON has string `type` tag")
            .to_owned();
        assert!(
            proto_events.insert(tag),
            "duplicate Event type tag for {kind:?}"
        );
    }
    let doc_events = parse_table_types(PROTOCOL_DOC, "## Events (engine → service)");
    assert_eq!(proto_events, doc_events, "PROTOCOL.md Events table drifted");
}
