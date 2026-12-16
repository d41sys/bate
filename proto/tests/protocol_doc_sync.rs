use proto::{CheckResult, ConnectorHealthState, ContextReport, Event, Op, Tokens, TurnEnd};
use serde_json::Map;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const PROTOCOL_DOC: &str = include_str!("../../PROTOCOL.md");

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum OpKind {
    Start,
    Open,
    Prompt,
    Steer,
    Abort,
    Answer,
    SetModel,
    FallbackModel,
    FastModel,
    Rewind,
    Compact,
    ContextReport,
    SideAsk,
    CallTool,
    Connectors,
    RetryConnector,
    Instructions,
    SkillFolders,
    SkillsOff,
    BlockedTools,
    StepLimit,
    WebSearch,
    Peers,
    Reply,
    BrowserResult,
    DesktopResult,
    CheckBackResult,
    AppleResult,
    Token,
    Stop,
}

impl OpKind {
    const ALL: &[Self] = &[
        Self::Start,
        Self::Open,
        Self::Prompt,
        Self::Steer,
        Self::Abort,
        Self::Answer,
        Self::SetModel,
        Self::FallbackModel,
        Self::FastModel,
        Self::Rewind,
        Self::Compact,
        Self::ContextReport,
        Self::SideAsk,
        Self::CallTool,
        Self::Connectors,
        Self::RetryConnector,
        Self::Instructions,
        Self::SkillFolders,
        Self::SkillsOff,
        Self::BlockedTools,
        Self::StepLimit,
        Self::WebSearch,
        Self::Peers,
        Self::Reply,
        Self::BrowserResult,
        Self::DesktopResult,
        Self::CheckBackResult,
        Self::AppleResult,
        Self::Token,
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
                mode: proto::TurnMode::Act,
                ephemeral: false,
                output_schema: None,
            },
            Self::Steer => Op::Steer {
                text: String::new(),
            },
            Self::Abort => Op::Abort,
            Self::Answer => Op::Answer {
                question: String::new(),
                choice: String::new(),
            },
            Self::SetModel => Op::SetModel {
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
            Self::Compact => Op::Compact,
            Self::ContextReport => Op::ContextReport,
            Self::SideAsk => Op::SideAsk {
                text: String::new(),
            },
            Self::CallTool => Op::CallTool {
                tool: String::new(),
                args: Map::new(),
            },
            Self::Connectors => Op::Connectors {
                connectors: Vec::new(),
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
            Self::WebSearch => Op::WebSearch { on: true },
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
            },
            Self::DesktopResult => Op::DesktopResult {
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
            Op::Answer { .. } => Self::Answer,
            Op::SetModel { .. } => Self::SetModel,
            Op::FallbackModel { .. } => Self::FallbackModel,
            Op::FastModel { .. } => Self::FastModel,
            Op::Rewind { .. } => Self::Rewind,
            Op::Compact => Self::Compact,
            Op::ContextReport => Self::ContextReport,
            Op::SideAsk { .. } => Self::SideAsk,
            Op::CallTool { .. } => Self::CallTool,
            Op::Connectors { .. } => Self::Connectors,
            Op::RetryConnector { .. } => Self::RetryConnector,
            Op::Instructions { .. } => Self::Instructions,
            Op::SkillFolders { .. } => Self::SkillFolders,
            Op::SkillsOff { .. } => Self::SkillsOff,
            Op::BlockedTools { .. } => Self::BlockedTools,
            Op::StepLimit { .. } => Self::StepLimit,
            Op::WebSearch { .. } => Self::WebSearch,
            Op::Peers { .. } => Self::Peers,
            Op::Reply { .. } => Self::Reply,
            Op::BrowserResult { .. } => Self::BrowserResult,
            Op::DesktopResult { .. } => Self::DesktopResult,
            Op::CheckBackResult { .. } => Self::CheckBackResult,
            Op::AppleResult { .. } => Self::AppleResult,
            Op::Token { .. } => Self::Token,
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
    Kept,
    Question,
    Message,
    Browser,
    Desktop,
    Apple,
    CheckBack,
    ConnectorLoaded,
    ConnectorHealth,
    CallOutput,
    SideAnswer,
    Usage,
    Context,
    ContextReport,
    Token,
    Retry,
    Fallback,
    Checked,
    BriefCard,
    RewindLesson,
    Silent,
    StructuredOutput,
    TurnEnd,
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
        Self::Kept,
        Self::Question,
        Self::Message,
        Self::Browser,
        Self::Desktop,
        Self::Apple,
        Self::CheckBack,
        Self::ConnectorLoaded,
        Self::ConnectorHealth,
        Self::CallOutput,
        Self::SideAnswer,
        Self::Usage,
        Self::Context,
        Self::ContextReport,
        Self::Token,
        Self::Retry,
        Self::Fallback,
        Self::Checked,
        Self::BriefCard,
        Self::RewindLesson,
        Self::Silent,
        Self::StructuredOutput,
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
            Self::ToolEnd => Event::ToolEnd {
                call: String::new(),
                output: String::new(),
                is_error: false,
                undo: None,
            },
            Self::Kept => Event::Kept {
                id: String::new(),
                path: String::new(),
                earlier: None,
                after: None,
                change: None,
                copies: None,
            },
            Self::Question => Event::Question {
                question: String::new(),
                title: String::new(),
                options: Vec::new(),
                kind: None,
                target: None,
                secret: None,
                risk: None,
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
            },
            Self::Apple => Event::Apple {
                request: String::new(),
                tool: String::new(),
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
                tokens: Tokens::default(),
            },
            Self::Context => Event::Context { used: 0, size: 0 },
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
            Self::Silent => Event::Silent {
                reason: String::new(),
            },
            Self::StructuredOutput => Event::StructuredOutput {
                value: serde_json::Value::Null,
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
            Event::Kept { .. } => Self::Kept,
            Event::Question { .. } => Self::Question,
            Event::Message { .. } => Self::Message,
            Event::Browser { .. } => Self::Browser,
            Event::Desktop { .. } => Self::Desktop,
            Event::Apple { .. } => Self::Apple,
            Event::CheckBack { .. } => Self::CheckBack,
            Event::ConnectorLoaded { .. } => Self::ConnectorLoaded,
            Event::ConnectorHealth { .. } => Self::ConnectorHealth,
            Event::CallOutput { .. } => Self::CallOutput,
            Event::SideAnswer { .. } => Self::SideAnswer,
            Event::Usage { .. } => Self::Usage,
            Event::Context { .. } => Self::Context,
            Event::ContextReport { .. } => Self::ContextReport,
            Event::Token { .. } => Self::Token,
            Event::Retry { .. } => Self::Retry,
            Event::Fallback { .. } => Self::Fallback,
            Event::Checked { .. } => Self::Checked,
            Event::BriefCard { .. } => Self::BriefCard,
            Event::RewindLesson { .. } => Self::RewindLesson,
            Event::Silent { .. } => Self::Silent,
            Event::StructuredOutput { .. } => Self::StructuredOutput,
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

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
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

#[test]
fn check_frames_script_is_valid_and_hardened() {
    let script_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../window/check-frames.sh");
    let script = fs::read_to_string(&script_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", script_path.display()));

    assert!(
        script.contains("set +e"),
        "done_() must disable errexit before cleanup"
    );
    assert!(
        script.contains("$APPD_HOME/opened.txt"),
        "opener script must read $APPD_HOME instead of interpolating $home"
    );
    assert!(
        script.contains(r#"-S "$home/run/appd.sock""#),
        "check-frames.sh must poll appd.sock readiness instead of blind sleep"
    );

    let status = Command::new("sh")
        .arg("-n")
        .arg(&script_path)
        .status()
        .expect("failed to invoke sh -n");
    assert!(
        status.success(),
        "sh -n failed on {}",
        script_path.display()
    );

    let opener_line = script
        .lines()
        .find(|line| line.contains("$APPD_HOME/opened.txt"))
        .expect("opener creation line not found in check-frames.sh");

    let tmp_dir = TempDir(
        std::env::temp_dir().join(format!("bate check-frames opener {}", std::process::id())),
    );
    let _ = fs::remove_dir_all(&tmp_dir.0);
    fs::create_dir_all(&tmp_dir.0).expect("create temp dir with spaces");

    let create_status = Command::new("sh")
        .args(["-eu", "-c", opener_line])
        .env("home", &tmp_dir.0)
        .status()
        .expect("run opener creation line");
    assert!(create_status.success(), "opener creation command failed");

    let opener_path = tmp_dir.0.join("opener");
    let chmod_status = Command::new("chmod")
        .arg("+x")
        .arg(&opener_path)
        .status()
        .expect("chmod +x opener");
    assert!(chmod_status.success(), "chmod +x opener failed");

    for arg in ["-n", "-e", "https://example.com/?from=page&x=1"] {
        let run_status = Command::new(&opener_path)
            .arg(arg)
            .env("APPD_HOME", &tmp_dir.0)
            .status()
            .expect("execute generated opener");
        assert!(run_status.success(), "opener failed for arg `{arg}`");
    }

    let opened = fs::read_to_string(tmp_dir.0.join("opened.txt")).expect("read opened.txt");
    assert_eq!(opened, "-n\n-e\nhttps://example.com/?from=page&x=1\n");
}
