//! `agentcore`: Bate's own engine. Speaks the engine protocol (`PROTOCOL.md`) on
//! stdin/stdout in the bot's folder; one turn at a time runs on its own thread.

/// The standard one panics when nobody reads our diagnostics, which is so once the service is
/// gone: what the engine runs has to be ended then, not left behind by a panic.
macro_rules! eprintln {
    ($($words:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr(), $($words)*);
    }};
}

mod acp;
mod cli;
mod diff;
mod document;
mod files;
mod loop_guard;
mod mcp;
mod memory;
mod model;
mod office;
mod outline;
mod pictures;
mod processes;
#[cfg(target_os = "macos")]
mod recording;
mod router;
mod safety;
mod scan;
mod session;
mod skills;
mod table;
mod tools;
mod turn;
mod web_search;

use proto::deadlines;
use proto::{Event, MAX_EVENT_FRAME, MAX_OP_FRAME, Op, Request, TurnMode};
use session::Session;
use std::collections::{HashMap, HashSet};
use std::io::{self, BufReader};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Instant;
use tools::{Control, lock};

/// Event output, shared by the operation loop and the turn thread.
#[derive(Clone)]
pub struct Out(Arc<Mutex<io::Stdout>>);

impl Out {
    pub fn send(&self, event: &Event) {
        if let Err(e) = proto::write_frame(&mut *lock(&self.0), event, MAX_EVENT_FRAME) {
            // The service stopped reading: our input ends with it, and the engine then ends
            // its connectors before it exits. Leaving at once would leave them running.
            if e.kind() == io::ErrorKind::BrokenPipe {
                return;
            }
            // Without our output there is nothing left to do.
            eprintln!("cannot send an event: {e}");
            #[allow(clippy::disallowed_methods)]
            std::process::exit(1);
        }
    }

    /// Tells the service that these tool calls were closed with `INTERRUPTED`.
    pub fn interrupted(&self, calls: Vec<String>) {
        for call in calls {
            self.send(&Event::ToolEnd {
                call,
                output: session::INTERRUPTED.into(),
                is_error: true,
                undo: None,
            });
        }
    }
}

/// What came of a request the service did for the turn.
fn reply(text: Option<String>, error: Option<String>) -> Result<String, String> {
    match (text, error) {
        (Some(text), None) => Ok(text),
        (_, error) => Err(error.unwrap_or_else(|| "no reply".into())),
    }
}

const NO_SESSION: &str = "no conversation is open: send start or open first";

enum Input {
    Op(Request),
    /// The worker thread is done (a turn, `compact`, or `rewind` with `keepLesson`) and hands its
    /// state back, with the events that end its work.
    Idle(Work, Vec<Event>),
    /// A `call_tool` is over: the servers come back, with the events that end it.
    Called(mcp::Servers, Vec<Event>),
    /// The question asked aside with this `side_ask` is answered, or why it is not.
    Aside(String, Result<String, String>),
    Closed,
}

/// A question asked aside that a thread of its own answers, with what ends it and what it
/// waits on.
struct Aside {
    control: Arc<Control>,
    waits: Arc<turn::Waits>,
}

/// What a turn works on. It is on the worker thread while one runs.
pub struct Work {
    pub session: Session,
    pub mcp: mcp::Servers,
}

/// Work in progress: the conversation is on the worker thread until `Idle`.
struct Running {
    control: Arc<Control>,
    waits: Arc<turn::Waits>,
    helpers: turn::Helpers,
    steer: Sender<String>,
}

struct Engine {
    out: Out,
    inputs: Sender<Input>,
    /// The bot's own folder: its conversations, notes and skills.
    dir: PathBuf,
    /// Where its tools work: the folder of its project, or `dir`.
    work: PathBuf,
    session: Option<Session>,
    /// Running MCP servers; they outlive a conversation.
    mcp: mcp::Servers,
    /// Connector retries queued while a turn or `call_tool` holds `mcp` on the worker thread.
    pending_connector_retries: HashSet<String>,
    connectors: Vec<proto::connectors::Connector>,
    /// The bots this one may message, and whether it leads its project.
    peers: (Vec<proto::projects::Peer>, bool),
    /// Folders whose `skills/` are offered beside the bot's own; set by the service.
    skill_folders: Vec<PathBuf>,
    /// Names of the bot's own skills that are off; set by the service.
    skills_off: Vec<String>,
    /// Connector tools that are blocked, by the model's name; set by the service.
    blocked_tools: Vec<String>,
    /// From the user, through the service; first in the system prompt.
    instructions: String,
    /// Per-session random nonce delimiting untrusted tool outputs and workspace instruction files.
    session_nonce: String,
    /// Tool rounds a turn may take; set by the service.
    steps: u32,
    /// Whether the `vault` tool is offered; set by the service.
    vault: bool,
    /// What each model server refused (its web search tool, the usage option, reasoning
    /// effort): left out of that server's requests until the engine ends.
    refused: Arc<model::Refused>,
    running: Option<Running>,
    /// The questions asked aside that are not answered yet, by the id of their `side_ask`.
    asides: HashMap<String, Aside>,
    model: Option<String>,
    effort: Option<String>,
    /// What to go on with when the server has `model` no more (`Op::InsteadModel`).
    instead: Option<turn::Choice>,
    fallback_model: Option<String>,
    fallback: Option<(model::FallbackPolicy, Arc<Mutex<model::CircuitBreaker>>)>,
    fast_model: Option<String>,
    /// Shared live context snapshot served immediately when `Op::ContextReport` arrives mid-turn.
    context_snapshot: Arc<Mutex<Option<proto::ContextReport>>>,
    /// Last model context window reported by a `token` answer.
    last_context: Arc<Mutex<Option<usize>>>,
    auto_route_fast: bool,
    browser_ctx: Arc<Mutex<Option<proto::risk::BrowserContext>>>,
    desktop_ctx: Arc<Mutex<std::collections::HashMap<String, proto::risk::DesktopContext>>>,
}

/// The model from the environment (`BATE_MODEL`), if any.
fn default_model() -> Option<String> {
    std::env::var("BATE_MODEL").ok().filter(|m| !m.is_empty())
}

/// Optional Fast-slot model from the environment (`BATE_FAST_MODEL`), if any.
fn default_fast_model() -> Option<String> {
    std::env::var("BATE_FAST_MODEL")
        .ok()
        .filter(|m| !m.is_empty())
}

/// The folder the tools work in: `BATE_WORK_DIR`, the folder of the bot's project, or else the
/// one the engine was started in.
fn work_dir() -> PathBuf {
    match std::env::var_os("BATE_WORK_DIR").filter(|dir| !dir.is_empty()) {
        Some(dir) => {
            let dir = PathBuf::from(dir);
            dir.canonicalize().unwrap_or(dir)
        }
        None => std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
    }
}

fn main() {
    // Another engine in the same program: an installed agent in place of our own turns.
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|arg| arg == document::ARG) {
        // The reader of one document, which the engine starts; its exit code says how it went.
        #[allow(clippy::disallowed_methods)]
        std::process::exit(document::child(args.get(1).map(String::as_str)));
    }
    if args.first().is_some_and(|arg| arg == document::LISTEN_ARG) {
        // The words of one recording, for the service (its `read_recording` tool).
        #[allow(clippy::disallowed_methods)]
        std::process::exit(document::listen(args.get(1).map_or("", String::as_str)));
    }
    if args.first().is_some_and(|arg| arg == proto::rows::ARG) {
        // The rows of one table, for the service, which has a bot asked about each.
        #[allow(clippy::disallowed_methods)]
        std::process::exit(document::table(args.get(1).map_or("", String::as_str)));
    }
    if args.first().is_some_and(|arg| arg == document::OPEN_ARG) {
        // The bytes of one PDF, for the service, which has its pages looked at with the next one.
        #[allow(clippy::disallowed_methods)]
        std::process::exit(document::open(args.get(1).map_or("", String::as_str)));
    }
    if args.first().is_some_and(|arg| arg == scan::ARG) {
        #[allow(clippy::disallowed_methods)]
        std::process::exit(document::look());
    }
    if args.first().is_some_and(|arg| arg == "acp") {
        // Top-level dispatch to the ACP engine mode; forward its exact process exit code.
        #[allow(clippy::disallowed_methods)]
        std::process::exit(acp::run(&args[1..]));
    }
    if args.first().is_some_and(|arg| arg == "cli") {
        // Top-level dispatch to the direct headless CLI engine mode.
        #[allow(clippy::disallowed_methods)]
        std::process::exit(cli::run(&args[1..]));
    }
    let out = Out(Arc::new(Mutex::new(io::stdout())));
    out.send(&Event::Ready {
        protocol: proto::PROTOCOL,
    });
    let asks = out.clone();
    scan::ask_through(move |event| asks.send(event));
    let (inputs, rx) = mpsc::channel();
    let reader = inputs.clone();
    thread::spawn(move || {
        let mut stdin = BufReader::new(io::stdin());
        let mut buf = Vec::new();
        loop {
            match proto::read_frame::<Request>(&mut stdin, MAX_OP_FRAME, &mut buf) {
                Ok(Some(request)) => {
                    if reader.send(Input::Op(request)).is_err() {
                        return;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                    eprintln!("unreadable operation: {e}")
                }
                // End of input: the service stopped or crashed, so the engine exits too.
                end => {
                    if let Err(e) = end {
                        eprintln!("cannot read operations: {e}");
                    }
                    let _ = reader.send(Input::Closed);
                    return;
                }
            }
        }
    });
    let fallback = model::FallbackPolicy::from_env().map(|policy| {
        let breaker = Arc::new(Mutex::new(model::CircuitBreaker::new(
            policy.failure_threshold,
            policy.cooldown,
        )));
        (policy, breaker)
    });
    let mut engine = Engine {
        out,
        inputs,
        dir: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
        work: work_dir(),
        session: None,
        mcp: mcp::Servers::default(),
        pending_connector_retries: HashSet::new(),
        connectors: Vec::new(),
        peers: (Vec::new(), false),
        skill_folders: Vec::new(),
        skills_off: Vec::new(),
        blocked_tools: Vec::new(),
        instructions: String::new(),
        session_nonce: turn::new_session_nonce(),
        steps: proto::STEP_LIMIT,
        vault: false,
        refused: Arc::default(),
        running: None,
        asides: HashMap::new(),
        model: default_model(),
        effort: None,
        instead: None,
        fallback_model: None,
        fallback,
        fast_model: default_fast_model(),
        context_snapshot: Arc::new(Mutex::new(None)),
        last_context: Arc::new(Mutex::new(None)),
        auto_route_fast: false,
        browser_ctx: Arc::default(),
        desktop_ctx: Arc::default(),
    };
    while let Ok(input) = rx.recv() {
        match input {
            Input::Op(Request { id, op: Op::Stop }) => {
                engine.finish_turn(&rx);
                engine.finish_asides(&rx);
                // The answer is the last thing written: nothing follows `stop`'s response.
                engine.respond(id, Ok(()));
                break;
            }
            Input::Op(Request { id, op }) => engine.handle(id, op),
            Input::Idle(Work { session, mut mcp }, events) => {
                // Sent here, not on the worker thread: a `prompt` that follows `turn_end` must find the engine idle.
                engine.running = None;
                engine.session = Some(session);
                for name in engine.pending_connector_retries.drain() {
                    mcp.reset_connector(&name);
                }
                engine.mcp = mcp;
                events.iter().for_each(|e| engine.out.send(e));
            }
            Input::Closed => {
                // A turn under way has the connectors: wait for it, so they are ended below.
                engine.finish_turn(&rx);
                engine.finish_asides(&rx);
                break;
            }
            Input::Aside(id, answer) => engine.answered_aside(id, answer),
            Input::Called(mut mcp, events) => {
                engine.running = None;
                for name in engine.pending_connector_retries.drain() {
                    mcp.reset_connector(&name);
                }
                engine.mcp = mcp;
                events.iter().for_each(|e| engine.out.send(e));
            }
        }
    }
    if let Some(r) = &engine.running {
        r.control.abort();
    }
    drop(engine);
    proto::pipe::reap();
}

impl Engine {
    fn respond(&self, id: String, result: Result<(), String>) {
        self.out.send(&Event::Response {
            id,
            error: result.err(),
        });
    }

    fn idle(&self) -> Result<(), String> {
        match self.running {
            Some(_) => Err("the engine is busy with a turn or a compaction".into()),
            None => Ok(()),
        }
    }

    fn env_context() -> Result<Option<usize>, String> {
        match std::env::var("BATE_MODEL_CONTEXT") {
            Ok(tokens) => tokens
                .parse()
                .map(Some)
                .map_err(|_| "BATE_MODEL_CONTEXT is not a number of tokens".into()),
            Err(_) => Ok(None),
        }
    }

    fn current_context_limit(&self) -> usize {
        Self::env_context()
            .ok()
            .flatten()
            .or(*lock(&self.last_context))
            .unwrap_or(turn::CONTEXT)
    }

    fn compute_context_report(&self) -> Option<proto::ContextReport> {
        let session = self.session.as_ref()?;
        let inputs = turn::ContextInputs {
            dir: &self.dir,
            work: &self.work,
            instructions: &self.instructions,
            session_nonce: &self.session_nonce,
            peers: &self.peers.0,
            leads: self.peers.1,
            skill_folders: &self.skill_folders,
            skills_off: &self.skills_off,
            blocked_tools: &self.blocked_tools,
            hydrated_tools: None,
            effort: self.effort.as_deref(),
            context_limit: self.current_context_limit(),
        };
        Some(turn::inspect_context(&inputs, session, &self.mcp))
    }

    /// An `open` or `start` failed: the engine has no conversation open now, not the one it had,
    /// which a prompt for the one asked for would go into. A turn that runs keeps its own.
    fn opening_failed(&mut self, id: String, error: String) {
        if self.running.is_none() {
            self.session = None;
            *lock(&self.context_snapshot) = None;
        }
        self.respond(id, Err(error));
    }

    fn handle(&mut self, id: String, op: Op) {
        // What a `reply`, a `browser_result`, a `desktop_result`, an `apple_result` or a
        // `check_back_result` may answer: a message, or a browser, desktop, Apple app,
        // `check_back`, `vault` or `send_file` request.
        let prefix = match op {
            Op::BrowserResult { .. } => "b",
            Op::DesktopResult { .. } => "d",
            Op::AppleResult { .. } => "a",
            Op::VaultResult { .. } => "v",
            Op::CheckBackResult { .. } => "c",
            Op::ProposeRoutineResult { .. } => "r",
            Op::SendFileResult { .. } => "f",
            _ => "m",
        };
        let saved = |e: io::Error| format!("cannot save the conversation: {e}");
        match op {
            Op::Start { .. } => match self
                .idle()
                .and_then(|()| Session::create(&self.dir).map_err(saved))
            {
                Ok(session) => {
                    self.session_nonce = turn::new_session_nonce();
                    *lock(&self.context_snapshot) = None;
                    self.respond(id, Ok(()));
                    self.out.send(&Event::Session {
                        session: session.id.clone(),
                    });
                    self.session = Some(session);
                }
                Err(e) => self.opening_failed(id, e),
            },
            Op::Open { session, .. } => {
                let opened = self.idle().and_then(|()| {
                    let mut s = Session::open(&self.dir, &session)
                        .map_err(|e| format!("cannot open conversation {session}: {e}"))?;
                    let interrupted = s.close_interrupted().map_err(saved)?;
                    Ok((s, interrupted))
                });
                match opened {
                    Ok((session, interrupted)) => {
                        self.session_nonce = turn::new_session_nonce();
                        *lock(&self.context_snapshot) = None;
                        self.respond(id, Ok(()));
                        self.out.send(&Event::Session {
                            session: session.id.clone(),
                        });
                        self.out.interrupted(interrupted);
                        self.session = Some(session);
                    }
                    Err(e) => self.opening_failed(id, e),
                }
            }
            Op::Prompt {
                nonce,
                text,
                check,
                check_back,
                routine,
                mode,
                ephemeral,
                output_schema,
                pictures,
                search,
            } => match self.begin_turn(check, mode) {
                Ok((mut turn, mut work)) => {
                    turn.check_back = check_back;
                    turn.routine = routine;
                    turn.ephemeral = ephemeral;
                    turn.output_schema = output_schema;
                    turn.pictures = pictures;
                    turn.search = search;
                    // The response goes first: the service records the prompt before the turn's events.
                    self.respond(id, Ok(()));
                    let inputs = self.inputs.clone();
                    thread::spawn(move || {
                        let end = turn.whole().run(&mut work, nonce, text);
                        let _ = inputs.send(Input::Idle(work, vec![end]));
                    });
                }
                Err(e) => self.respond(id, Err(e)),
            },
            Op::Steer { text } => {
                let sent = match &self.running {
                    Some(r) => r.steer.send(text).map_err(|_| "the turn has ended".into()),
                    None => Err("no turn is running".into()),
                };
                self.respond(id, sent);
            }
            Op::Abort => {
                // Respond first, so the response precedes the aborted turn's events.
                self.respond(id, Ok(()));
                if let Some(r) = &self.running {
                    r.control.abort();
                }
            }
            Op::StopAgent { agent } => {
                let helpers = self.running.as_ref().map(|r| lock(&r.helpers));
                match helpers.and_then(|h| h.get(&agent).cloned()) {
                    Some(control) => {
                        self.respond(id, Ok(()));
                        control.abort();
                    }
                    None => self.respond(id, Err(format!("sub-agent {agent} is not at work"))),
                }
            }
            Op::Answer { question, choice } => {
                let known = turn::OPTIONS.contains(&choice.as_str());
                let open = self.running.as_ref().is_some_and(|r| r.waits.holds(&question));
                if open && !known && question.starts_with('q') {
                    let why = format!("`{choice}` is not one of {:?}", turn::OPTIONS);
                    return self.respond(id, Err(why));
                }
                // A message the turn waits on (`m…`) takes a `reply`, never an `answer`.
                self.settle(id, ("question", "q"), &question, Ok(choice), None);
            }
            Op::SetModel { model, effort } => {
                // Empty: back to the default.
                self.model = Some(model).filter(|m| !m.is_empty()).or_else(default_model);
                self.effort = effort;
                self.instead = None;
                *lock(&self.last_context) = None;
                self.respond(id, Ok(()));
            }
            Op::InsteadModel { model, effort } => {
                let model = Some(model).filter(|m| !m.is_empty()).or_else(default_model);
                self.instead = Some(turn::Choice { model, effort });
                self.respond(id, Ok(()));
            }
            Op::FallbackModel { model } => {
                self.fallback_model = Some(model).filter(|m| !m.is_empty());
                self.respond(id, Ok(()));
            }
            Op::FastModel { model, auto_route } => {
                self.fast_model = Some(model)
                    .filter(|m| !m.is_empty())
                    .or_else(default_fast_model);
                self.auto_route_fast = auto_route;
                self.respond(id, Ok(()));
            }
            Op::Rewind {
                entry,
                fork,
                keep_lesson: false,
            } => {
                let rewound = self.idle().and_then(|()| {
                    let session = self.session.as_mut().ok_or(NO_SESSION)?;
                    session.rewind(&entry, fork).map_err(|e| e.to_string())?;
                    Ok(session.id.clone())
                });
                match rewound {
                    Ok(session) => {
                        *lock(&self.context_snapshot) = None;
                        self.respond(id, Ok(()));
                        if fork {
                            self.out.send(&Event::Session { session });
                        }
                    }
                    Err(e) => self.respond(id, Err(e)),
                }
            }
            // Summarising the discarded branch calls the model, so run off-thread like `compact`:
            // `abort` and `stop` reach it, and events are emitted in exact order on completion.
            Op::Rewind {
                entry,
                fork,
                keep_lesson: true,
            } => match self.begin_turn(false, proto::TurnMode::Act) {
                Ok((turn, mut work)) => {
                    let inputs = self.inputs.clone();
                    thread::spawn(move || {
                        let mut events = Vec::new();
                        match turn.whole().rewind_with_lesson(&mut work, &entry, fork) {
                            Ok(lesson) => {
                                if let Some(lesson) = lesson {
                                    events.push(Event::RewindLesson { lesson });
                                }
                                events.push(Event::Response { id, error: None });
                                if fork {
                                    events.push(Event::Session {
                                        session: work.session.id.clone(),
                                    });
                                }
                            }
                            Err(e) => {
                                events.push(Event::Response { id, error: Some(e) });
                            }
                        }
                        let _ = inputs.send(Input::Idle(work, events));
                    });
                }
                Err(e) => self.respond(id, Err(e)),
            },
            // A model call, so it runs like a turn: `abort` and `stop` reach it, and the response comes when it is done.
            Op::Compact => match self.begin_turn(false, TurnMode::Act) {
                Ok((turn, mut work)) => {
                    let inputs = self.inputs.clone();
                    thread::spawn(move || {
                        let error = turn.whole().compact_now(&mut work).err();
                        let _ = inputs.send(Input::Idle(work, vec![Event::Response { id, error }]));
                    });
                }
                Err(e) => self.respond(id, Err(e)),
            },
            // Beside a turn, never in its place: it takes nothing the turn has.
            Op::SideAsk { text, session, row } => {
                let context = match Self::env_context() {
                    Ok(context) => context,
                    Err(e) => return self.respond(id, Err(e)),
                };
                let control = Arc::new(Control::default());
                let waits = Arc::new(turn::Waits::default());
                let (_, steer) = mpsc::channel();
                let mut turn = self.turn(context, control.clone(), waits.clone(), steer);
                turn.side = true;
                self.asides.insert(id.clone(), Aside { control, waits });
                let inputs = self.inputs.clone();
                thread::spawn(move || {
                    let answer =
                        (turn.whole()).side_ask(&id, session.as_deref(), row.as_deref(), &text);
                    let _ = inputs.send(Input::Aside(id, answer));
                });
            }
            Op::StopSideAsk { request } => match self.asides.get(&request) {
                Some(aside) => {
                    self.respond(id, Ok(()));
                    aside.control.abort();
                }
                None => self.respond(id, Err(format!("side question {request} is not open"))),
            },
            // Strictly non-blocking: answers immediately from the live snapshot while busy, or
            // computes synchronously while idle.
            Op::ContextReport => {
                let report = if self.running.is_some() {
                    lock(&self.context_snapshot).clone()
                } else {
                    self.compute_context_report()
                };
                match report {
                    Some(report) => {
                        self.out.send(&Event::ContextReport {
                            request: id.clone(),
                            report,
                        });
                        self.respond(id, Ok(()));
                    }
                    None => self.respond(id, Err(NO_SESSION.into())),
                }
            }
            // No model and no turn: the servers go to a thread, as in a turn, so `abort` and `stop` reach it.
            Op::CallTool { tool, args } => match self.idle() {
                Ok(()) if self.blocked_tools.contains(&tool) => self.respond(
                    id,
                    Err("This tool is blocked: the user does not allow it.".into()),
                ),
                Ok(()) => {
                    *lock(&self.context_snapshot) = self.compute_context_report();
                    // One deadline for loading the servers and the call, with room left to
                    // cancel within it.
                    let whole = deadlines::CALL_TOOL.get();
                    let cleanup = deadlines::CANCEL_WRITE.get().min(whole / 10);
                    let control = Arc::new(Control::default());
                    *lock(&control.until) = Some(Instant::now() + whole - cleanup);
                    let (steer, _) = mpsc::channel();
                    self.running = Some(Running {
                        control: control.clone(),
                        waits: Default::default(),
                        helpers: Default::default(),
                        steer,
                    });
                    let mut mcp = std::mem::take(&mut self.mcp);
                    let (out, inputs) = (self.out.clone(), self.inputs.clone());
                    let (connectors, dir) = (self.connectors.clone(), self.dir.clone());
                    thread::spawn(move || {
                        // The engine's own: it needs none of the servers.
                        if tool == proto::routines::PAGE_TOOL {
                            let page = tools::page_text(&args, &control);
                            let mut events = Vec::new();
                            let error = page.map(|output| {
                                events.push(Event::CallOutput {
                                    request: id.clone(),
                                    output,
                                });
                            });
                            events.push(Event::Response {
                                id,
                                error: error.err(),
                            });
                            let _ = inputs.send(Input::Called(mcp, events));
                            return;
                        }
                        for (name, names, read_only, destructive) in
                            mcp.sync(&connectors, &dir, &control)
                        {
                            out.send(&Event::ConnectorLoaded {
                                name,
                                names,
                                read_only,
                                destructive,
                            });
                        }
                        for ev in mcp.drain_health_events() {
                            out.send(&ev);
                        }
                        let mut events = Vec::new();
                        let limit = control.left(deadlines::MCP_CALL.get());
                        let call_result = mcp.call_within(&tool, &args, &control, limit);
                        events.extend(mcp.drain_health_events());
                        let error = match call_result {
                            Ok(output) => {
                                events.push(Event::CallOutput {
                                    request: id.clone(),
                                    output,
                                });
                                None
                            }
                            Err(e) => Some(e),
                        };
                        events.push(Event::Response { id, error });
                        let _ = inputs.send(Input::Called(mcp, events));
                    });
                }
                Err(e) => self.respond(id, Err(e)),
            },
            Op::Connectors { connectors } => {
                self.connectors = connectors;
                self.respond(id, Ok(()));
            }
            Op::RetryConnector { name } => {
                if self.running.is_none() {
                    self.mcp.reset_connector(&name);
                } else {
                    self.pending_connector_retries.insert(name);
                }
                self.respond(id, Ok(()));
            }
            Op::Renew { .. } => self.respond(id, Err("only an ACP agent is started anew".into())),
            Op::Peers { peers, leads } => {
                self.peers = (peers, leads);
                self.respond(id, Ok(()));
            }
            Op::SkillFolders { folders } => {
                self.skill_folders = folders;
                self.respond(id, Ok(()));
            }
            Op::SkillsOff { names } => {
                self.skills_off = names;
                self.respond(id, Ok(()));
            }
            Op::BlockedTools { names } => {
                self.blocked_tools = names;
                self.respond(id, Ok(()));
            }
            Op::Instructions { text } => {
                self.instructions = text;
                self.respond(id, Ok(()));
            }
            Op::Vault { on } => {
                self.vault = on;
                self.respond(id, Ok(()));
            }
            Op::StepLimit { steps } => match steps {
                0 => self.respond(id, Err("`steps` must be at least 1".into())),
                steps => {
                    self.steps = steps;
                    self.respond(id, Ok(()));
                }
            },
            Op::BrowserResult {
                request: message,
                output: text,
                error,
                images,
            } => {
                let image = images
                    .into_iter()
                    .next()
                    .filter(|_| error.is_none())
                    .and_then(|first| {
                        let mime = match first.media_type.as_str() {
                            "image/png" => "image/png",
                            "image/jpeg" => "image/jpeg",
                            "image/gif" => "image/gif",
                            "image/webp" => "image/webp",
                            _ => return None,
                        };
                        let data = first.data;
                        Some(tools::ImageData { mime, data })
                    });
                self.settle(id, ("message", prefix), &message, reply(text, error), image);
            }
            Op::RecogniseResult {
                request,
                output,
                error,
            } => self.respond(id, scan::answered(&request, output, error)),
            Op::DesktopResult {
                request,
                output,
                error,
                reading,
            } => {
                let answer = reply(output, error);
                self.hand(id, ("message", prefix), &request, |w| {
                    w.answer_desktop(answer, reading);
                });
            }
            Op::Reply {
                message,
                text,
                error,
            }
            // What an app, a later turn or a proposal did is waited on as a message is (`a…`, `c…` or `r…` in place of `m…`).
            | Op::CheckBackResult {
                request: message,
                output: text,
                error,
            }
            | Op::ProposeRoutineResult {
                request: message,
                output: text,
                error,
            }
            | Op::SendFileResult {
                request: message,
                output: text,
                error,
            }
            | Op::VaultResult {
                request: message,
                output: text,
                error,
            }
            | Op::AppleResult {
                request: message,
                output: text,
                error,
            } => {
                self.settle(id, ("message", prefix), &message, reply(text, error), None);
            }
            Op::Token {
                request,
                url,
                key,
                api,
                model,
                context,
                checker,
                error,
            } => {
                let answer = match (url, error) {
                            (Some(u), None) => {
                                let k = key.unwrap_or_default();
                                let a = api.unwrap_or_default();
                                let m = model.unwrap_or_default();
                                let c = context.map(|c| c.to_string()).unwrap_or_default();
                                let (who, rules) = match checker {
                                    Some(c) => (c.name.replace('\n', " "), c.instructions),
                                    None => Default::default(),
                                };
                                Ok(format!("{u}\n{k}\n{a}\n{m}\n{c}\n{who}\n{rules}"))
                            }
                            (_, Some(e)) => Err(e),
                            _ => Err("no model server is set up".into()),
                        };
                self.settle(id, ("token request", "tok"), &request, answer, None);
            }
            Op::KeepResult { operation, error } => {
                let answer = error.map_or(Ok(String::new()), Err);
                self.settle(id, ("keep", ""), &operation, answer, None);
            }
            Op::Asked { question, error } => match error {
                Some(why) => self.settle(id, ("question", "q"), &question, Err(why), None),
                // A stored question stays open, for its answer.
                None => {
                    let running = self.running.as_ref().filter(|_| question.starts_with('q'));
                    let result = match running.is_some_and(|r| r.waits.stored(&question)) {
                        true => Ok(()),
                        false => Err(format!("question {question} is not open")),
                    };
                    self.respond(id, result);
                }
            },
            Op::Stop => unreachable!("handled by the operation loop"),
        }
    }

    /// Gives `answer` to what the running turn, or a question asked aside, waits on as `waited`,
    /// a `what` whose ids begin with `prefix`. It takes one answer: a second one is refused, not accepted and dropped.
    fn settle(
        &self,
        id: String,
        (what, prefix): (&str, &str),
        waited: &str,
        answer: Result<String, String>,
        image: Option<tools::ImageData>,
    ) {
        self.hand(id, (what, prefix), waited, |w| w.answer(answer, image));
    }

    /// Gives what waits as `waited` to `hand`, which answers it.
    fn hand(
        &self,
        id: String,
        (what, prefix): (&str, &str),
        waited: &str,
        hand: impl FnOnce(turn::Waiter),
    ) {
        let waits = (self.running.iter().map(|r| &r.waits))
            .chain(self.asides.values().map(|a| &a.waits))
            .filter(|_| waited.starts_with(prefix));
        match waits.into_iter().find_map(|w| w.close(waited)) {
            Some(waiter) => {
                // Said before the turn goes on, so the response precedes the tool's events.
                self.respond(id, Ok(()));
                hand(waiter);
            }
            None => self.respond(id, Err(format!("{what} {waited} is not open"))),
        }
    }

    /// Aborts a running turn and waits a bounded time for its `turn_end`.
    fn finish_turn(&mut self, rx: &mpsc::Receiver<Input>) {
        let Some(r) = &self.running else { return };
        r.control.abort();
        while let Ok(input) = rx.recv_timeout(std::time::Duration::from_secs(5)) {
            match input {
                Input::Idle(_, events) => return events.iter().for_each(|e| self.out.send(e)),
                Input::Called(_, events) => return events.iter().for_each(|e| self.out.send(e)),
                Input::Op(Request { id, .. }) => {
                    self.respond(id, Err("the engine is stopping".into()))
                }
                Input::Aside(id, answer) => self.answered_aside(id, answer),
                Input::Closed => return,
            }
        }
    }

    fn answered_aside(&mut self, id: String, answer: Result<String, String>) {
        self.asides.remove(&id);
        let error = match answer {
            Ok(text) => {
                self.out.send(&Event::SideAnswer {
                    request: id.clone(),
                    text,
                });
                None
            }
            Err(e) => Some(e),
        };
        self.out.send(&Event::Response { id, error });
    }

    /// Aborts the questions asked aside and waits a bounded time for their responses.
    fn finish_asides(&mut self, rx: &mpsc::Receiver<Input>) {
        for aside in self.asides.values() {
            aside.control.abort();
        }
        let until = Instant::now() + std::time::Duration::from_secs(5);
        while !self.asides.is_empty()
            && let Ok(input) = rx.recv_timeout(until.saturating_duration_since(Instant::now()))
        {
            match input {
                Input::Aside(id, answer) => self.answered_aside(id, answer),
                Input::Op(Request { id, .. }) => {
                    self.respond(id, Err("the engine is stopping".into()))
                }
                Input::Idle(..) | Input::Called(..) | Input::Closed => {}
            }
        }
    }

    fn begin_turn(&mut self, check: bool, mode: TurnMode) -> Result<(turn::Turn, Work), String> {
        self.idle()?;
        let context = Self::env_context()?;
        if self.session.is_none() {
            return Err(NO_SESSION.into());
        }
        *lock(&self.context_snapshot) = self.compute_context_report();
        let session = self.session.take().ok_or(NO_SESSION)?;
        let control = Arc::new(Control::default());
        let waits = Arc::new(turn::Waits::default());
        let helpers = turn::Helpers::default();
        let (steer, steer_rx) = mpsc::channel();
        self.running = Some(Running {
            control: control.clone(),
            waits: waits.clone(),
            helpers: helpers.clone(),
            steer,
        });
        let mut turn = self.turn(context, control, waits, steer_rx);
        turn.check = check;
        turn.mode = mode;
        turn.helpers = helpers;
        let mcp = std::mem::take(&mut self.mcp);
        Ok((turn, Work { session, mcp }))
    }

    /// A turn as the service has set the engine up, with nothing of the conversation in it.
    fn turn(
        &self,
        context: Option<usize>,
        control: Arc<Control>,
        waits: Arc<turn::Waits>,
        steer: mpsc::Receiver<String>,
    ) -> turn::Turn {
        let mut turn = turn::Turn {
            out: self.out.clone(),
            dir: self.dir.clone(),
            work: self.work.clone(),
            provider: model::Provider::new(self.refused.clone()),
            model: self.model.clone(),
            effort: self.effort.clone(),
            instead: self.instead.clone(),
            gone: AtomicBool::new(false),
            fallback_model: self.fallback_model.clone(),
            fast_model: self.fast_model.clone(),
            auto_route_fast: self.auto_route_fast,
            used_fallback: AtomicBool::new(false),
            side: false,
            plan_stopped: AtomicBool::new(false),
            fallback: None,
            subagents_spawned: AtomicUsize::new(0),
            hydrated_tools: std::sync::Mutex::new(std::collections::HashSet::new()),
            context,
            check_back: false,
            routine: false,
            ephemeral: false,
            output_schema: None,
            structured_output: std::sync::Mutex::new(None),
            called_silent: AtomicBool::new(false),
            folder_opened: AtomicBool::new(false),
            connectors: self.connectors.clone(),
            peers: self.peers.0.clone(),
            leads: self.peers.1,
            skill_folders: self.skill_folders.clone(),
            skills_off: self.skills_off.clone(),
            blocked_tools: self.blocked_tools.clone(),
            instructions: self.instructions.clone(),
            session_nonce: self.session_nonce.clone(),
            steps: self.steps,
            search: proto::sources::Searcher::Nobody,
            seen: Mutex::default(),
            pictures: proto::pictures::Maker::Nobody,
            vault: self.vault,
            check: false,
            mode: TurnMode::Act,
            control,
            waits,
            helpers: turn::Helpers::default(),
            asking: std::sync::Mutex::new(()),
            steer: std::sync::Mutex::new(steer),
            context_snapshot: self.context_snapshot.clone(),
            last_context: self.last_context.clone(),
            pinned_system: std::sync::OnceLock::new(),
            browser_ctx: self.browser_ctx.clone(),
            desktop_ctx: self.desktop_ctx.clone(),
        };
        if let Some((policy, breaker)) = &self.fallback {
            turn.set_fallback_policy(policy.clone(), breaker.clone());
        }
        turn
    }
}
