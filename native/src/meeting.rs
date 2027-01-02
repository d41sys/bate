//! "Record a meeting": from the person's press to the notes (see "Recordings" in `PROTOCOL.md`).
//!
//! `bate-voice record` (`window/voice-helper/record.swift`) listens and writes. This window gives
//! it an open file of the person's own, `recordings/<bot>/<conversation>/` in the folder where the
//! window keeps things, so that no bot can read a meeting that still runs, and the name of the file
//! says whose it is after a crash. When the recording ends the file is attached to the message box
//! with the request for notes, and the person sends it. This copy is deleted only once the message
//! is in the conversation ([`follow`]). One that is in no message (a crash, another conversation in
//! sight, a file taken out of the box, a message taken out of the queue or refused) is offered until
//! it is used or deleted, and what the bot's folder may have of it is deleted first ([`clean`]).
//!
//! One recording runs at a time, and all windows share it ([`Shared`]). Only a press in a window
//! starts one: no bot, routine or device has a command for it.

use crate::app::{App, NOTES_REQUEST};
use crate::chat::{Item, Shown};
use crate::controls::{self, words};
use crate::forms::{self, Kind};
use crate::notify::{self, Notice, Post};
use crate::resource::Resource;
use crate::times;
use crate::tokens::*;
use proto::recording::{is_meeting, meeting_of};
use serde_json::{Value, json};
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use weft::{Act, Align, Cx, El, Role, col, el, row};

type V = El<App>;

/// The keys of the dialog, of what runs, and of what waits.
pub const DIALOG: &str = "meeting-dialog";
pub const SYSTEM: &str = "meeting-system";
pub const START: &str = "meeting-start";
pub const CANCEL: &str = "meeting-cancel";
pub const SIGN: &str = "meeting-sign";
pub const STOP: &str = "meeting-stop";
pub const SAID: &str = "meeting-said";
pub const SAID_OK: &str = "meeting-said-ok";
pub const OFFER: &str = "meeting-offer";
pub const USE: &str = "meeting-use";
pub const OPEN: &str = "meeting-open";
pub const DISCARD: &str = "meeting-discard";
pub const KEPT: &str = "meeting-kept";
pub const DELETE: &str = "meeting-delete";
pub const QUIT: &str = "meeting-quit";
pub const QUIT_STAY: &str = "meeting-quit-stay";
pub const QUIT_SURE: &str = "meeting-quit-sure";

/// Where the recordings of the open bot's folder are kept (`State::pages`).
const LIST: &str = "meetings:";
/// What is said in the sign, and in a notification while the person looks elsewhere.
const NO_MICROPHONE: &str = "The microphone gives no sound. Is it muted or unplugged?";
const NO_SYSTEM: &str = "Only the microphone: macOS does not give what this Mac plays.";
/// How long the recorder may take to end the file after Stop.
const ENDS_WITHIN: Duration = Duration::from_secs(10);

/// Room for both of what Delete says, so that the second press is where the first was.
const DELETE_W: f32 = 116.0;

// ---- The recorder ----

/// What the recorder says while it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// The microphone is open.
    Started,
    /// So many seconds are recorded.
    Time(u32),
    /// It stops by itself in so many seconds.
    Ending(u32),
    Microphone {
        lost: bool,
    },
    System(System),
    Ended(End),
}

/// What is known of the Mac's own sound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum System {
    /// The person did not choose it.
    Off,
    On,
    /// macOS did not give it.
    None,
    /// Programs play and for some time none of it was heard: they are silent, or the permission is
    /// refused, which macOS does not say.
    Silent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    Done,
    /// It reached the most that is listened to.
    Limit,
    Refused,
    NoMicrophone,
    /// The file takes no more.
    Full,
    /// The recorder is gone with no reason given.
    Lost,
}

impl End {
    /// What the person is told, if it is not what they asked for.
    fn says(self) -> Option<&'static str> {
        Some(match self {
            End::Done => return None,
            End::Limit => {
                "The recording stopped by itself: it reached 4 hours, the most a bot listens to."
            }
            End::Refused => {
                "Bate may not use the microphone. Allow it in System Settings > Privacy & Security > Microphone, then record again."
            }
            End::NoMicrophone => "No microphone was found, so nothing was recorded.",
            End::Full => "The recording stopped: the disk took no more.",
            End::Lost => "The recording stopped: the recorder quit.",
        })
    }
}

/// Called on any thread.
pub type Callback = Box<dyn Fn(Event) + Send + Sync>;

/// What records: the Mac's own, or a made-up one.
pub trait Recorder: Send + Sync {
    /// Whether this Mac can give its own sound.
    fn hears_mac(&self) -> bool;
    /// Writes a recording to `file` until the session is stopped or dropped. `Ended` is the last
    /// event, always.
    fn start(&self, file: File, system: bool, tell: Callback) -> Result<Box<dyn Session>, String>;
}

pub trait Session: Send {
    fn stop(&mut self);
}

/// `bate-voice record`, next to the running program.
pub struct Helper {
    program: PathBuf,
}

impl Helper {
    pub fn beside(exe: &Path) -> Option<Helper> {
        let program = exe.parent()?.join(crate::voice::HELPER_NAME);
        Some(Helper { program })
    }
}

/// The recorder's end of the pipe it stops by, and the program.
struct Running {
    hold: Option<ChildStdin>,
    child: Arc<Mutex<Child>>,
}

impl Session for Running {
    fn stop(&mut self) {
        if self.hold.take().is_none() {
            return;
        }
        let child = self.child.clone();
        std::thread::spawn(move || {
            std::thread::sleep(ENDS_WITHIN);
            let mut child = lock(&child);
            if matches!(child.try_wait(), Ok(None)) {
                // What it wrote so far can be played.
                let _ = child.kill();
            }
        });
    }
}

impl Recorder for Helper {
    fn hears_mac(&self) -> bool {
        macos().is_some_and(|version| version >= (14, 4))
    }

    fn start(&self, file: File, system: bool, tell: Callback) -> Result<Box<dyn Session>, String> {
        let mut command = Command::new(&self.program);
        crate::voice::safe_env(
            command
                .arg("record")
                .args(system.then_some("--system"))
                .stdin(Stdio::piped())
                .stdout(file)
                .stderr(Stdio::piped())
                .process_group(0),
        );
        let mut child =
            (command.spawn()).map_err(|e| format!("The recorder did not start: {e}"))?;
        let hold = child.stdin.take();
        let says = child.stderr.take();
        let child = Arc::new(Mutex::new(child));
        let ends = child.clone();
        std::thread::spawn(move || {
            let mut limit = false;
            for line in says
                .into_iter()
                .flat_map(|s| BufReader::new(s).split(b'\n').map_while(Result::ok))
            {
                match event(&String::from_utf8_lossy(&line)) {
                    Some(Event::Ended(End::Limit)) => limit = true,
                    Some(event) => tell(event),
                    None => {}
                }
            }
            let code = loop {
                if let Ok(Some(status)) = lock(&ends).try_wait() {
                    break status.code();
                }
                std::thread::sleep(Duration::from_millis(20));
            };
            tell(Event::Ended(match code {
                Some(0) if limit => End::Limit,
                Some(0) => End::Done,
                Some(3) => End::Refused,
                Some(6) => End::NoMicrophone,
                Some(7) => End::Full,
                _ => End::Lost,
            }));
        });
        Ok(Box::new(Running { hold, child }))
    }
}

/// A line of the recorder's (the list is at the head of `record.swift`).
fn event(line: &str) -> Option<Event> {
    let mut parts = line.strip_prefix("bate-voice-")?.split(' ');
    let (what, of) = (parts.next()?, parts.next().unwrap_or_default());
    Some(match (what, of) {
        ("ready", _) => Event::Started,
        ("time", n) => Event::Time(n.parse().ok()?),
        ("ending", n) => Event::Ending(n.parse().ok()?),
        ("microphone", of) => Event::Microphone { lost: of == "lost" },
        ("system", "none") => Event::System(System::None),
        ("system", "silent") => Event::System(System::Silent),
        ("system", _) => Event::System(System::On),
        ("limit", _) => Event::Ended(End::Limit),
        _ => return None,
    })
}

/// The version of macOS, its first two numbers.
fn macos() -> Option<(u32, u32)> {
    #[cfg(target_os = "macos")]
    {
        let mut text = [0u8; 32];
        let mut size = text.len();
        // SAFETY: the name is a C string, and `text` has the room that `size` says.
        let failed = unsafe {
            libc::sysctlbyname(
                c"kern.osproductversion".as_ptr(),
                text.as_mut_ptr().cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if failed != 0 {
            return None;
        }
        let text = std::ffi::CStr::from_bytes_until_nul(&text)
            .ok()?
            .to_str()
            .ok()?;
        let mut parts = text.split('.').map(|n| n.parse().unwrap_or(0));
        Some((parts.next()?, parts.next().unwrap_or(0)))
    }
    #[cfg(not(target_os = "macos"))]
    None
}

/// The file of a made-up recording that runs, and who is told of it.
type Open = (File, Arc<Callback>);

/// A recorder for tests and pictures: it hears nothing, and says what it is told to.
#[derive(Clone, Default)]
pub struct MadeUp {
    /// It is on a Mac that cannot give its own sound.
    pub old: bool,
    now: Arc<Mutex<Option<Open>>>,
    /// What it says as soon as it starts.
    first: Arc<Mutex<Vec<Event>>>,
    /// Whether the Mac's sound was asked for, for each start.
    starts: Arc<Mutex<Vec<bool>>>,
}

impl MadeUp {
    pub fn begins_with(&self, events: &[Event]) {
        *lock(&self.first) = events.to_vec();
    }

    pub fn starts(&self) -> Vec<bool> {
        lock(&self.starts).clone()
    }

    pub fn says(&self, event: Event) {
        let tell = lock(&self.now).as_ref().map(|(_, tell)| tell.clone());
        tell.expect("a recording runs")(event);
    }

    /// The recording ends; `wrote` is what is in its file.
    pub fn ends(&self, end: End, wrote: &[u8]) {
        use std::io::Write;
        if let Some((mut file, tell)) = lock(&self.now).take() {
            file.write_all(wrote).expect("write the recording");
            tell(Event::Ended(end));
        }
    }
}

impl Recorder for MadeUp {
    fn hears_mac(&self) -> bool {
        !self.old
    }

    fn start(&self, file: File, system: bool, tell: Callback) -> Result<Box<dyn Session>, String> {
        lock(&self.starts).push(system);
        *lock(&self.now) = Some((file, Arc::new(tell)));
        for event in lock(&self.first).iter() {
            self.says(*event);
        }
        Ok(Box::new(self.clone()))
    }
}

impl Session for MadeUp {
    fn stop(&mut self) {
        self.ends(End::Done, b"made-up sound");
    }
}

// ---- What all windows share ----

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A recording in the person's own folder, and the conversation it is for: the one it was made in,
/// or that the person attached it in last. Its folder is named so, which holds over a restart.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Kept {
    bot: String,
    conversation: String,
    name: String,
    path: PathBuf,
    /// When it began, in Unix milliseconds.
    at: i64,
    /// A message that has it was sent, and is not seen in the conversation yet.
    sent: bool,
}

struct Now {
    of: Kept,
    session: Option<Box<dyn Session>>,
    started: bool,
    seconds: u32,
    /// The second it stops at by itself, once that is near.
    ends_at: Option<u32>,
    microphone_lost: bool,
    system: System,
    stopping: bool,
}

#[derive(Default)]
struct Inner {
    recorder: Option<Arc<dyn Recorder>>,
    /// `recordings` in the window's own folder.
    dir: Option<PathBuf>,
    now: Option<Now>,
    kept: Vec<Kept>,
    /// The one that just ended, until a window takes it in its message box.
    fresh: Option<Kept>,
    /// What the person is told of a recording that did not start, or stopped by itself.
    said: Option<String>,
    /// The choice of the last recording, while the app runs.
    system: bool,
}

#[derive(Clone, Default)]
pub struct Shared(Arc<Mutex<Inner>>);

/// A file of the message box that is a copy of a kept recording.
struct Given {
    file: u64,
    of: Kept,
}

/// What is done with a recording once the bot's folder has no copy of it.
#[derive(Clone)]
enum Then {
    /// It goes in the message box of this bot's conversation.
    Give(String, String),
    Delete,
}

#[derive(Default, PartialEq, Eq)]
enum Quit {
    #[default]
    No,
    /// The person is asked whether to quit while a meeting is recorded.
    Asked,
    Sure,
}

/// What one window keeps.
#[derive(Default)]
pub struct Page {
    pub shared: Shared,
    /// Tells this window from the others.
    me: Arc<()>,
    /// The bot and the conversation the dialog asks about.
    asking: Option<(String, String)>,
    given: Vec<Given>,
    /// The recordings that the service is asked to delete its copy of, and what follows.
    cleaned: Vec<(Kept, Then)>,
    quit: Quit,
    /// The recordings that this window has seen in a message on its way: it alone can say that the
    /// message did not go.
    going: Vec<String>,
    /// The recording whose Delete was pressed once.
    sure: Option<String>,
}

/// What records for `app`, and where its recordings are kept. The ones of an earlier run that were
/// not used are offered.
pub fn install(app: &App, recorder: Option<Arc<dyn Recorder>>, home: &Path) {
    let dir = home.join("recordings");
    let mut inner = lock(&app.meeting.shared.0);
    inner.kept = left(&dir);
    inner.recorder = recorder;
    inner.dir = Some(dir);
}

/// The recordings in `dir`, the oldest first. An empty file is of a recording that never began.
fn left(dir: &Path) -> Vec<Kept> {
    let inside = |dir: &Path| {
        let found = fs::read_dir(dir).into_iter().flatten().flatten();
        found
            .filter_map(|e| Some((e.file_name().into_string().ok()?, e.path())))
            .collect::<Vec<_>>()
    };
    let mut kept = Vec::new();
    for (bot, path) in inside(dir) {
        for (conversation, path) in inside(&path) {
            for (name, path) in inside(&path) {
                let Ok(meta) = fs::symlink_metadata(&path) else {
                    continue;
                };
                if !is_meeting(&name) || !meta.is_file() {
                    continue;
                }
                if meta.len() == 0 {
                    let _ = fs::remove_file(&path);
                    continue;
                }
                let at = meta.created().or_else(|_| meta.modified()).ok();
                let at = at.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
                kept.push(Kept {
                    bot: bot.clone(),
                    conversation: conversation.clone(),
                    name,
                    path,
                    at: at.map_or(0, |d| d.as_millis() as i64),
                    sent: false,
                });
            }
        }
    }
    kept.sort_by_key(|k| k.at);
    kept
}

/// Whether a meeting is recorded now, in any window.
pub fn runs(app: &App) -> bool {
    lock(&app.meeting.shared.0).now.is_some()
}

/// Why no recording can start now; `None` for the menu's plain words.
pub fn refused(app: &App) -> Option<&'static str> {
    runs(app).then_some("already recording")
}

/// "Record a meeting…": the dialog opens for the conversation in sight.
pub fn ask(app: &mut App) {
    if refused(app).is_some() {
        return;
    }
    let open = app.state.open.as_ref();
    app.meeting.asking = open.and_then(|o| Some((o.bot.clone(), o.conversation.clone()?)));
}

/// "Record" in the dialog.
fn start(app: &mut App) {
    let Some((bot, conversation)) = app.meeting.asking.take() else {
        return;
    };
    if refused(app).is_some() {
        return;
    }
    // An answer about an earlier recording does not hold for this one.
    app.meeting.quit = Quit::No;
    // A reply that is read aloud, in any window, would be in the recording.
    app.stop_reading();
    app.tell_windows(|app, _| {
        crate::talk_back::off(app);
        app.stop_reading();
    });
    let now = app.now_ms();
    let minutes = app.zone.minutes(now);
    let clock = format!(
        "{:02}{:02}{:02}",
        minutes / 60,
        minutes % 60,
        now.div_euclid(1000).rem_euclid(60)
    );
    let name = proto::recording::meeting(&app.zone.iso_date(now), &clock);
    let shared = app.meeting.shared.clone();
    let (recorder, dir, system) = {
        let mut inner = lock(&shared.0);
        inner.said = None;
        let (Some(recorder), Some(dir)) = (inner.recorder.clone(), inner.dir.clone()) else {
            inner.said = Some("This Bate has no recorder.".to_owned());
            return;
        };
        let system = inner.system && recorder.hears_mac();
        (recorder, dir, system)
    };
    let made: std::io::Result<_> = (|| {
        let path = folder(&dir, &bot, &conversation)?.join(&name);
        let file = File::options()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)?;
        Ok((path, file))
    })();
    let (path, file) = match made {
        Ok(made) => made,
        Err(e) => {
            lock(&shared.0).said = Some(format!("The recording has no file to go to: {e}"));
            return;
        }
    };
    let of = Kept {
        bot,
        conversation,
        name,
        path: path.clone(),
        at: now,
        sent: false,
    };
    lock(&shared.0).now = Some(Now {
        of: of.clone(),
        session: None,
        started: false,
        seconds: 0,
        ends_at: None,
        microphone_lost: false,
        system: if system { System::On } else { System::Off },
        stopping: false,
    });
    let windows = app.windows_teller();
    let told = shared.clone();
    let tell: Callback = Box::new(move |event| {
        take_in(&told, event);
        let says = match event {
            Event::Ended(end) => end.says().map(str::to_owned),
            Event::Ending(left) => Some(format!(
                "The recording stops by itself in {} minutes.",
                left.div_ceil(60)
            )),
            Event::Microphone { lost: true } => Some(NO_MICROPHONE.to_owned()),
            Event::System(System::None) => Some(NO_SYSTEM.to_owned()),
            _ => None,
        };
        let ends = matches!(event, Event::Ended(_));
        let of = of.clone();
        windows(move |app: &mut App, _: &mut Act| {
            if let Some(says) = &says {
                notice(app, &of, says);
            }
            if ends {
                ended(app);
            }
        });
    });
    match recorder.start(file, system, tell) {
        Ok(session) => {
            if let Some(now) = &mut lock(&shared.0).now {
                now.session = Some(session);
            }
        }
        Err(why) => {
            let _ = fs::remove_file(&path);
            let mut inner = lock(&shared.0);
            inner.now = None;
            inner.said = Some(why);
        }
    }
}

/// Where the recordings of a conversation are, made if it is not there.
fn folder(dir: &Path, bot: &str, conversation: &str) -> std::io::Result<PathBuf> {
    // They are folder names: nothing else the service says gets in there.
    if !notify::is_id(bot) || !notify::is_id(conversation) {
        return Err(std::io::Error::other("the conversation has no usable name"));
    }
    let dir = dir.join(bot).join(conversation);
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)?;
    Ok(dir)
}

/// What the recorder says, as all windows then know it. Runs on the recorder's thread.
fn take_in(shared: &Shared, event: Event) {
    let mut inner = lock(&shared.0);
    let Some(now) = &mut inner.now else {
        return;
    };
    match event {
        Event::Started => now.started = true,
        Event::Time(seconds) => now.seconds = seconds,
        Event::Ending(left) => now.ends_at = Some(now.seconds + left),
        Event::Microphone { lost } => now.microphone_lost = lost,
        Event::System(system) => now.system = system,
        Event::Ended(end) => {
            inner.said = end.says().map(str::to_owned);
            let Some(Now { of, session, .. }) = inner.now.take() else {
                return;
            };
            if fs::metadata(&of.path).is_ok_and(|m| m.len() > 0) {
                inner.fresh = Some(of.clone());
                inner.kept.push(of);
            } else {
                let _ = fs::remove_file(&of.path);
            }
            drop(inner);
            drop(session);
        }
    }
}

/// The recording has ended: a window that shows its conversation has it in the message box.
fn ended(app: &mut App) {
    if app.panel.is_some() {
        return;
    }
    let open = app.state.open.as_ref();
    let here = open.and_then(|o| Some((o.bot.clone(), o.conversation.clone()?)));
    let fresh = lock(&app.meeting.shared.0).fresh.take_if(|k| {
        here.is_some_and(|(bot, conversation)| k.bot == bot && k.conversation == conversation)
    });
    if let Some(of) = fresh {
        give(app, of);
    }
}

/// A notification, for the person who looks at the call and not at Bate. The first window posts it.
fn notice(app: &App, of: &Kept, body: &str) {
    if !app.shell.active || app.shell.notifier.frontmost() {
        return;
    }
    let post = Post {
        bot: of.bot.clone(),
        conversation: of.conversation.clone(),
        question: String::new(),
        notice: Notice {
            title: "Recording a meeting".to_owned(),
            body: body.to_owned(),
            ..Notice::default()
        },
    };
    // With no leave to post, the sign in the window and the menu bar say it.
    let _ = app.shell.notifier.post(&post);
}

/// "Stop", in any window or in the menu bar.
pub fn stop(app: &mut App) {
    let session = {
        let mut inner = lock(&app.meeting.shared.0);
        let Some(now) = &mut inner.now else {
            return;
        };
        now.stopping = true;
        now.session.take()
    };
    // Not under the lock: the recorder may say at once that it has ended.
    if let Some(mut session) = session {
        session.stop();
    }
}

/// The recording `of` goes in the message box, with the request for its notes.
fn give(app: &mut App, of: Kept) {
    app.meeting.sure = None;
    let before = app.state.files.last().map(|f| f.id);
    app.attach(vec![of.path.clone()]);
    let Some(file) = app
        .state
        .files
        .last()
        .map(|f| f.id)
        .filter(|id| Some(*id) != before)
    else {
        return;
    };
    app.meeting.given.push(Given { file, of });
    if app.text.trim().is_empty() {
        app.type_composer(NOTES_REQUEST);
    }
}

fn forget(app: &mut App, of: &Kept) {
    // Gone already is as good.
    if let Err(e) = fs::remove_file(&of.path)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        lock(&app.meeting.shared.0).said = Some(format!("The recording was not deleted: {e}"));
        return;
    }
    lock(&app.meeting.shared.0)
        .kept
        .retain(|k| k.path != of.path);
}

/// The service's copy of a recording is being deleted.
fn cleaning(of: &Kept) -> String {
    format!("meeting-clean:{}", of.name)
}

/// Deletes what the bot's folder may have of `of`, which is in no message: attached before a crash,
/// or taken out of the box.
fn clean(app: &mut App, of: &Kept) {
    let key = cleaning(of);
    app.state.pages.saves.forget_output(&key);
    let fields = json!({"bot": of.bot, "name": of.name});
    app.run(&key, "delete_recording", fields, &[]);
}

/// This window has the recording `name` now: one in two message boxes would be taken from the bot by
/// the first and missed by the second.
fn take(app: &App, name: &str) {
    let (me, name) = (app.meeting.me.clone(), name.to_owned());
    app.tell_windows(move |app, _| {
        if Arc::ptr_eq(&me, &app.meeting.me) {
            return;
        }
        // Before the file, so that its going is not taken for the person's wish.
        app.meeting.given.retain(|g| g.of.name != name);
        app.meeting.cleaned.retain(|(of, _)| of.name != name);
        let files: Vec<u64> = (app.state.files.iter())
            .filter(|f| meeting_of(&f.name) == Some(name.as_str()))
            .map(|f| f.id)
            .collect();
        for id in files {
            app.state.remove_file(id);
        }
    });
}

/// "Write notes" and "Delete for good": first no copy of it may be left with the bot.
fn clean_then(app: &mut App, of: Kept, then: Then) {
    app.meeting.sure = None;
    // Another window may have sent or deleted it since this one was drawn.
    if !(lock(&app.meeting.shared.0).kept.iter()).any(|k| k.name == of.name && !k.sent) {
        return;
    }
    take(app, &of.name);
    if app.state.bots.iter().any(|b| b.id == of.bot) {
        clean(app, &of);
        app.meeting.cleaned.push((of, then));
        cleaned(app);
    } else {
        // The bot's folder went with it.
        go_on(app, of, then);
    }
}

/// Goes on with the recordings whose copies are gone.
fn cleaned(app: &mut App) {
    for (of, then) in std::mem::take(&mut app.meeting.cleaned) {
        let key = cleaning(&of);
        let saves = &app.state.pages.saves;
        if saves.busy(&key) {
            app.meeting.cleaned.push((of, then));
            continue;
        }
        let why = match saves.failure(&key) {
            Some(f) if f.code == "no_such_recording" => None,
            Some(f) => Some(f.message.clone()),
            None if saves.output(&key).is_some() => None,
            None => Some("the connection to the service was lost".to_owned()),
        };
        match why {
            None => go_on(app, of, then),
            Some(why) => {
                let says = format!("The bot's copy of the recording was not deleted: {why}");
                lock(&app.meeting.shared.0).said = Some(says);
            }
        }
    }
}

fn go_on(app: &mut App, of: Kept, then: Then) {
    let Then::Give(bot, conversation) = then else {
        forget(app, &of);
        return;
    };
    let open = app.state.open.as_ref();
    if open.is_none_or(|o| o.bot != bot || o.conversation.as_ref() != Some(&conversation)) {
        return;
    }
    match moved(app, &of, bot, conversation) {
        Ok(of) => give(app, of),
        Err(e) => {
            let says = format!("The recording was not attached: {e}");
            lock(&app.meeting.shared.0).said = Some(says);
        }
    }
}

/// `of` belongs to the conversation that it is attached in.
fn moved(app: &App, of: &Kept, bot: String, conversation: String) -> std::io::Result<Kept> {
    let mut inner = lock(&app.meeting.shared.0);
    let mut to = of.clone();
    if of.bot != bot || of.conversation != conversation {
        let dir = (inner.dir.as_deref())
            .ok_or_else(|| std::io::Error::other("this Bate keeps no recordings"))?;
        to.path = folder(dir, &bot, &conversation)?.join(&of.name);
        fs::rename(&of.path, &to.path)?;
        (to.bot, to.conversation) = (bot, conversation);
    }
    if let Some(kept) = inner.kept.iter_mut().find(|k| k.name == of.name) {
        *kept = to.clone();
    }
    Ok(to)
}

/// The message goes, in the open conversation, with the files in the box: they stay there when the
/// person goes to another conversation of the bot, so it may not be the one of the recording.
pub fn sent(app: &mut App) {
    app.meeting.given.clear();
    let open = app.state.open.as_ref();
    let Some((bot, conversation)) =
        open.and_then(|o| Some((o.bot.clone(), o.conversation.clone()?)))
    else {
        return;
    };
    let mut going = lock(&app.meeting.shared.0).kept.clone();
    going.retain(|k| !k.sent && app.state.has_sent(|text| has(text, &k.name)));
    for mut of in going {
        of.sent = true;
        app.meeting.going.push(of.name.clone());
        if let Err(e) = moved(app, &of, bot.clone(), conversation.clone()) {
            let says = format!("The recording was sent, but your own copy was not moved: {e}");
            let mut inner = lock(&app.meeting.shared.0);
            inner.said = Some(says);
            if let Some(kept) = inner.kept.iter_mut().find(|k| k.name == of.name) {
                kept.sent = true;
            }
        }
    }
}

/// Whether the message box has the recording `name`. A refused message of a project's bot is back
/// with its list of files as words.
fn in_box(app: &App, name: &str) -> bool {
    (app.state.files.iter()).any(|f| meeting_of(&f.name) == Some(name)) || has(&app.text, name)
}

/// Whether a message with these words has the recording `name`.
fn has(text: &str, name: &str) -> bool {
    recorded(text).any(|file| meeting_of(file) == Some(name))
}

/// Follows what becomes of each recording: taken out of the box it is not left in the bot's folder,
/// and once its message is in the conversation the person's own copy is done with. And the
/// recordings of the messages in sight are asked for.
pub fn follow(app: &mut App) {
    let mut given = std::mem::take(&mut app.meeting.given);
    given.retain(|g| {
        // Its last part may still be on its way: it is deleted when it is there.
        if app.state.files.iter().any(|f| f.id == g.file) || app.state.transferring(g.file) {
            return true;
        }
        // Another window may have sent it: the message needs the copy.
        let unsent =
            (lock(&app.meeting.shared.0).kept.iter()).any(|k| k.name == g.of.name && !k.sent);
        if unsent {
            clean(app, &g.of);
        }
        false
    });
    app.meeting.given = given;
    cleaned(app);
    release(app);
    settle(app);
    settle_listed(app);

    let Some(key) = list_key(app) else {
        return;
    };
    if app.connected()
        && !app.state.pages.is_watched(&key)
        && let Some(open) = &app.state.open
    {
        let fields = json!({"bot": open.bot});
        app.watch(Resource::new(key, "list_recordings", fields, &[]));
    }
}

/// A recording whose message was on its way to a conversation, or to a bot, that is gone: it is
/// offered again, for another one. What is not read yet is not taken for gone.
fn release(app: &mut App) {
    let bots = &app.state.bots;
    for kept in &mut lock(&app.meeting.shared.0).kept {
        let known = app.state.conversations_of(&kept.bot);
        let gone = (!bots.is_empty() && !bots.iter().any(|b| b.id == kept.bot))
            || (!known.is_empty() && !known.iter().any(|c| c.id == kept.conversation));
        // One just made may not be in the list yet.
        if kept.sent && gone && !app.state.has_sent(|text| has(text, &kept.name)) {
            kept.sent = false;
            app.meeting.going.retain(|name| *name != kept.name);
        }
    }
}

/// The recordings of the open conversation: whether a message of it has them. The person's own copy
/// goes only when the service says that the bot's is there.
fn settle(app: &mut App) {
    let Some((bot, conversation)) = (app.state.open.as_ref().filter(|_| app.state.loaded))
        .and_then(|o| Some((&o.bot, o.conversation.as_ref()?)))
    else {
        return;
    };
    let list = list_key(app);
    let there = |name: &str| {
        let list = list.as_ref().filter(|key| key.contains(name))?;
        let found = app.state.pages.get(list)?["recordings"].as_array()?;
        Some((found.iter()).any(|r| r["name"].as_str().and_then(meeting_of) == Some(name)))
    };
    let mut done = Vec::new();
    let going = &mut app.meeting.going;
    for kept in &mut lock(&app.meeting.shared.0).kept {
        if kept.bot != *bot || kept.conversation != *conversation {
            continue;
        }
        let in_it = app.state.items.iter().rev().any(|item| match item {
            Item::User(said) => said.own && has(&said.text, &kept.name),
            Item::Steered { text, .. } => has(text, &kept.name),
            _ => false,
        });
        if app.state.has_sent(|text| has(text, &kept.name)) {
            kept.sent = true;
            if !going.contains(&kept.name) {
                going.push(kept.name.clone());
            }
        } else if in_it {
            match there(&kept.name) {
                Some(true) => done.push(kept.clone()),
                Some(false) => kept.sent = false,
                None => kept.sent = true,
            }
        } else if let Some(at) = going.iter().position(|name| *name == kept.name) {
            going.remove(at);
            kept.sent = false;
        }
    }
    for of in done {
        forget(app, &of);
    }
}

/// A message whose conversation was left before it was in it is settled where the bot's Settings
/// list the recordings.
fn settle_listed(app: &mut App) {
    let Some(bot) = app.state.open.as_ref().map(|o| o.bot.clone()) else {
        return;
    };
    let Some(found) = app.state.pages.get(&listed_key(&bot)).map(listed) else {
        return;
    };
    let mut done = lock(&app.meeting.shared.0).kept.clone();
    done.retain(|k| {
        let of = found.iter().find(|of| of.name == k.name);
        k.bot == bot && k.sent && of.is_some_and(|of| !unsent(app, &bot, of))
    });
    for of in done {
        forget(app, &of);
    }
}

/// Another conversation is about to be shown.
pub fn leave(app: &mut App) {
    app.state.unwatch(LIST);
    unsure(app);
    app.meeting.asking = None;
}

/// Whether Bate may quit now: the person is asked first while a meeting is recorded. A Mac that
/// shuts down is not held up; the recorder ends the file by itself.
pub fn may_quit(app: &mut App, act: &mut Act, why: weft::QuitReason) -> bool {
    if why != weft::QuitReason::User || app.meeting.quit == Quit::Sure || !runs(app) {
        return true;
    }
    app.meeting.quit = Quit::Asked;
    act.show_main_window();
    false
}

/// Whether one of the dialogs below is open: no key may reach what is behind it.
pub fn asks(app: &App) -> bool {
    app.meeting.asking.is_some() || (app.meeting.quit == Quit::Asked && runs(app))
}

/// Escape shuts the dialog that is open. True when there was one.
pub fn escape(app: &mut App) -> bool {
    let asked = asks(app);
    if asked {
        app.meeting.asking = None;
        app.meeting.quit = Quit::No;
    }
    asked
}

// ---- The dialogs ----

/// What the person is asked before Bate quits while a meeting is recorded.
fn quit_dialog(cx: &Cx, k: &Tokens) -> Vec<V> {
    let stay = |app: &mut App| app.meeting.quit = Quit::No;
    let actions = row()
        .gap(SPACE_2)
        .child(
            forms::action(k, QUIT_STAY, "Keep recording", Kind::Ghost, false, true).on_press(stay),
        )
        .child(
            forms::action(k, QUIT_SURE, "Stop and quit", Kind::Primary, false, true).on_press_with(
                |app: &mut App, act| {
                    app.meeting.quit = Quit::Sure;
                    stop(app);
                    act.quit();
                },
            ),
        );
    let ask = crate::dialog::Ask {
        key: QUIT.to_owned(),
        title: "A meeting is being recorded".to_owned(),
        body: words(
            "Quitting Bate stops the recording. What is recorded so far waits for you in Bate.",
            SIZE_UI,
            LEADING,
            k.fg,
        ),
        error: None,
        actions,
        focus: Some(QUIT_STAY.to_owned()),
    };
    crate::dialog::dialog(k, cx, ask, stay).into()
}

/// What the person is asked before a recording, or before Bate quits while there is one.
pub fn dialog(app: &App, cx: &Cx, k: &Tokens) -> Vec<V> {
    if app.meeting.quit == Quit::Asked && runs(app) {
        return quit_dialog(cx, k);
    }
    let Some((bot, _)) = &app.meeting.asking else {
        return Vec::new();
    };
    let name = bot_name(app, bot);
    let (system, hears_mac) = {
        let inner = lock(&app.meeting.shared.0);
        let hears = inner.recorder.as_ref().is_some_and(|r| r.hears_mac());
        (inner.system, hears)
    };
    let quiet = |s: String| words(s, SIZE_SMALL, LEADING_SMALL, k.fg_muted);
    let body = col()
        .gap(SPACE_3)
        .child(words(
            "Tell the others that you record them before you start.",
            SIZE_UI,
            LEADING,
            k.fg,
        ))
        .child(quiet(format!(
            "Bate records the microphone for up to 4 hours, also while the screen is locked. When you stop, the recording goes in your message to {name}, and you send it to get the notes."
        )))
        .child(if hears_mac {
        controls::kit_cx_check(k, |cx| {
            weft_kit::Checkbox::new(
                SYSTEM.to_owned(),
                "Also record what this Mac plays, to hear the others in a call",
            )
            .state(weft_kit::Check::from(system))
            .on_change(|app: &mut App, _, _| {
                let mut inner = lock(&app.meeting.shared.0);
                inner.system = !inner.system;
            })
            .build(cx)
        })
    } else {
        quiet("Only the microphone is recorded: what this Mac plays needs macOS 14.4 or later.".to_owned())
    });
    let close = |app: &mut App| app.meeting.asking = None;
    let actions = row()
        .gap(SPACE_2)
        .child(forms::action(k, CANCEL, "Cancel", Kind::Ghost, false, true).on_press(close))
        .child(forms::action(k, START, "Record", Kind::Primary, false, true).on_press(start));
    let ask = crate::dialog::Ask {
        key: DIALOG.to_owned(),
        title: "Record a meeting".to_owned(),
        body,
        error: None,
        actions,
        focus: Some(START.to_owned()),
    };
    crate::dialog::dialog(k, cx, ask, close).into()
}

fn bot_name(app: &App, id: &str) -> String {
    let bot = app.state.bots.iter().find(|b| b.id == id);
    bot.map_or_else(|| "a deleted bot".to_owned(), |b| b.name.clone())
}

// ---- What runs, and what waits ----

/// "12:34", or "1:02:34" from an hour on.
fn clock(seconds: u32) -> String {
    let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// How long the recording that runs is, for the menu bar.
pub fn running_time(app: &App) -> Option<String> {
    let inner = lock(&app.meeting.shared.0);
    inner.now.as_ref().map(|now| clock(now.seconds))
}

/// What is said on every screen at the top of the sheet: the recording that runs, what became of
/// one that stopped by itself, and one that waits to be used.
pub fn signs(app: &App, k: &Tokens) -> Vec<V> {
    let inner = lock(&app.meeting.shared.0);
    let place = |line: V| col().pad_xy(SPACE_5, SPACE_2).shrink(0.0).child(line);
    let mut out = Vec::new();
    if let Some(said) = &inner.said {
        let ok = forms::action(k, SAID_OK, "Dismiss", Kind::Fill, true, true)
            .on_press(|app: &mut App| lock(&app.meeting.shared.0).said = None);
        out.push(place(
            controls::banner(k, said, true)
                .key(SAID)
                .role(Role::Alert)
                .label(said.clone())
                .child(ok),
        ));
    }
    if let Some(now) = &inner.now {
        out.push(place(sign(app, k, now)));
    } else if let Some(line) = offer(app, k, &inner.kept) {
        out.push(place(line));
    }
    out
}

fn sign(app: &App, k: &Tokens, now: &Now) -> V {
    let title = if now.stopping {
        "Saving the recording…".to_owned()
    } else if now.started {
        format!("Recording a meeting: {}", clock(now.seconds))
    } else {
        "Opening the microphone…".to_owned()
    };
    // The worst of what there is to say; the line is always there, so the sign keeps its height.
    let (line, warns) = if now.microphone_lost {
        (NO_MICROPHONE.to_owned(), true)
    } else if let Some(end) = now.ends_at {
        let minutes = end.saturating_sub(now.seconds).div_ceil(60);
        let unit = if minutes == 1 { "minute" } else { "minutes" };
        (format!("It stops by itself in {minutes} {unit}."), true)
    } else {
        match now.system {
            System::None => (NO_SYSTEM.to_owned(), true),
            System::Silent => (
                "No sound from this Mac. If others speak, check Privacy & Security > Screen & System Audio Recording."
                    .to_owned(),
                true,
            ),
            System::Off => (format!("For {}. Microphone only.", bot_name(app, &now.of.bot)), false),
            System::On => (
                format!("For {}. Microphone and what this Mac plays.", bot_name(app, &now.of.bot)),
                false,
            ),
        }
    };
    let ink = if warns { k.warn } else { k.fg_muted };
    row()
        .key(SIGN)
        .enter(controls::arrive())
        .role(Role::Status)
        // Without the time, which would be read out every second.
        .label(format!("Recording a meeting. {line}"))
        .gap(SPACE_3)
        .align(Align::Center)
        .pad(SPACE_3)
        .radius(RADIUS_M)
        .fill(if warns { k.warn_soft } else { k.bg_soft })
        .child(
            el().w(SPACE_2)
                .h(SPACE_2)
                .radius(RADIUS_PILL)
                .fill(k.danger)
                .shrink(0.0),
        )
        .child(
            col()
                .w(0.0)
                .grow(1.0)
                .gap(SPACE_1)
                .child(words(title, SIZE_UI, LEADING, k.fg))
                .child(words(line, SIZE_SMALL, LEADING_SMALL, ink)),
        )
        .child(forms::action(k, STOP, "Stop", Kind::Fill, true, !now.stopping).on_press(stop))
}

/// A kept recording that is in no message box of this window: here, or the way to where it is.
fn offer(app: &App, k: &Tokens, kept: &[Kept]) -> Option<V> {
    if !(app.screen.of_bot() || app.screen == crate::app::Screen::Today) {
        return None;
    }
    // Until they are read, every bot looks deleted.
    if app.state.bots.is_empty() {
        return None;
    }
    let open = app.state.open.as_ref().filter(|_| app.screen.of_bot());
    // Until the conversation is read, a message of it may have the recording.
    let unread = app.state.open.as_ref().filter(|_| !app.state.loaded);
    let waits = |of: &&Kept| {
        !of.sent
            && !in_box(app, &of.name)
            && unread.is_none_or(|o| {
                o.bot != of.bot
                    || o.conversation
                        .as_ref()
                        .is_some_and(|c| *c != of.conversation)
            })
    };
    let bot_there = |of: &Kept| app.state.bots.iter().any(|b| b.id == of.bot);
    // With its conversation or its bot deleted, it can be used in any.
    let here = |of: &&Kept| {
        open.is_some_and(|o| {
            let known = app.state.conversations_of(&of.bot);
            !bot_there(of)
                || (o.bot == of.bot
                    && (o.conversation.as_deref() == Some(of.conversation.as_str())
                        || (!known.is_empty() && !known.iter().any(|c| c.id == of.conversation))))
        })
    };
    let first = kept.iter().filter(waits).find(here);
    let is_here = first.is_some();
    let of = first.or_else(|| kept.iter().find(waits))?;
    let now = app.now_ms();
    let when = times::day_time(&app.zone, of.at, now);
    let says = if is_here {
        format!("{when}: a meeting you recorded waits here. It is in no message yet.")
    } else {
        format!(
            "{when}: a meeting you recorded for {} waits. It is in no message yet.",
            bot_name(app, &of.bot)
        )
    };
    let free = app.connected() && !app.state.pages.saves.busy(&cleaning(of));
    let main = if is_here {
        let of = of.clone();
        Some(
            forms::action(k, USE, "Write notes", Kind::Fill, true, free).on_press(
                move |app: &mut App| {
                    let open = app.state.open.as_ref();
                    let here = open.and_then(|o| Some((o.bot.clone(), o.conversation.clone()?)));
                    if let Some((bot, conversation)) = here {
                        clean_then(app, of.clone(), Then::Give(bot, conversation));
                    }
                },
            ),
        )
    } else if bot_there(of) {
        let (bot, conversation) = (of.bot.clone(), of.conversation.clone());
        Some(
            forms::action(k, OPEN, "Open", Kind::Fill, true, true)
                .on_press(move |app: &mut App| app.open_conversation(&bot, &conversation)),
        )
    } else {
        None
    };
    let sure = app.meeting.sure.as_deref() == Some(of.name.as_str());
    let gone = of.clone();
    // Where its conversation is not in sight, it is not known whether a message waits with it.
    let discard = (is_here || !bot_there(of)).then(|| {
        delete_button(k, DISCARD, Kind::Ghost, sure, free).on_press(move |app: &mut App| {
            if twice(app, &gone.name) {
                clean_then(app, gone.clone(), Then::Delete);
            }
        })
    });
    Some(
        controls::banner(k, &says, false)
            .key(OFFER)
            .enter(controls::arrive())
            .role(Role::Status)
            .label(says.clone())
            .children(main)
            .children(discard),
    )
}

/// Asked twice: what it deletes cannot be had back. `rests` is how it looks before the first press.
fn delete_button(k: &Tokens, key: &str, rests: Kind, sure: bool, enabled: bool) -> V {
    let (says, kind) = if sure {
        ("Delete for good", Kind::Danger)
    } else {
        ("Delete recording", rests)
    };
    forms::action(k, key, says, kind, true, enabled).w(DELETE_W)
}

/// True at the second press for `name`.
fn twice(app: &mut App, name: &str) -> bool {
    if app.meeting.sure.take().as_deref() == Some(name) {
        return true;
    }
    app.meeting.sure = Some(name.to_owned());
    false
}

/// A Delete that was pressed once is asked from the start again.
pub fn unsure(app: &mut App) {
    app.meeting.sure = None;
}

// ---- The bot's copies: under the notes, and in its Settings ----

/// A recording that the bot's folder has, its numbered copies taken together: they are deleted
/// together.
#[derive(Clone)]
pub struct Listed {
    pub name: String,
    pub bytes: u64,
    /// The conversation that has its message.
    pub conversation: Option<String>,
    /// A message in the bot's queue has it.
    waits: bool,
    /// A message of the turn that runs has it.
    pub in_turn: bool,
}

/// What `list_recordings` said, the newest first.
pub fn listed(found: &Value) -> Vec<Listed> {
    let mut all: Vec<Listed> = Vec::new();
    for copy in found["recordings"].as_array().into_iter().flatten() {
        let Some(name) = copy["name"].as_str().and_then(meeting_of) else {
            continue;
        };
        let bytes = copy["bytes"].as_u64().unwrap_or(0);
        let conversation = copy["conversation"].as_str().map(str::to_owned);
        let waits = copy["waits"] == true;
        let in_turn = copy["inTurn"] == true;
        if let Some(of) = all.iter_mut().find(|of| of.name == name) {
            of.bytes += bytes;
            of.conversation = of.conversation.take().or(conversation);
            of.waits |= waits;
            of.in_turn |= in_turn;
        } else {
            all.push(Listed {
                name: name.to_owned(),
                bytes,
                conversation,
                waits,
                in_turn,
            });
        }
    }
    // The name is when it began.
    all.sort_by(|a, b| b.name.cmp(&a.name));
    all
}

/// Where the Settings of `bot` keep its recordings.
pub fn listed_key(bot: &str) -> String {
    crate::bot_settings_rows::key(bot, "recordings")
}

/// When the recording `name` began, in words.
pub fn when(app: &App, name: &str) -> String {
    began(app, name).map_or_else(
        || name.to_owned(),
        |at| {
            let day = times::day(&app.zone, at, app.now_ms());
            format!("{day} {}", times::clock(&app.zone, at))
        },
    )
}

/// When the recording `name` began, by its name.
fn began(app: &App, name: &str) -> Option<i64> {
    let when = name.strip_prefix("meeting-")?.strip_suffix(".aac")?;
    let (date, clock) = when.rsplit_once('-')?;
    let (year, month, day) = times::parse_date(date)?;
    let (hour, minute) = (
        clock.get(..2)?.parse().ok()?,
        clock.get(2..4)?.parse().ok()?,
    );
    (hour < 24 && minute < 60).then(|| app.zone.local_ms(year, month, day, hour, minute))
}

/// Whether the message that `of` was attached for may still need it: it is in a message box, on its
/// way, or its own copy is still offered. Such a one is not deleted here.
pub fn unsent(app: &App, bot: &str, of: &Listed) -> bool {
    of.waits
        || in_box(app, &of.name)
        || app.state.has_sent(|text| has(text, &of.name))
        || (lock(&app.meeting.shared.0).kept.iter())
            .filter(|k| k.name == of.name && k.bot == bot)
            .any(|k| !k.sent || of.conversation.as_ref() != Some(&k.conversation))
}

/// The conversation that `of` was recorded for or is in.
pub fn conversation_of(app: &App, of: &Listed) -> Option<String> {
    let inner = lock(&app.meeting.shared.0);
    let kept = inner.kept.iter().find(|k| k.name == of.name);
    kept.map(|k| k.conversation.clone())
        .or_else(|| of.conversation.clone())
}

/// The change that deletes the recording `name`.
pub fn deleting(name: &str) -> String {
    format!("meeting-delete:{name}")
}

/// **Delete recording** for `of`, a recording that `bot` holds.
pub fn delete_listed(app: &App, k: &Tokens, key: &str, rests: Kind, bot: &str, of: &Listed) -> V {
    let sure = app.meeting.sure.as_deref() == Some(of.name.as_str());
    let free = !app.state.pages.saves.busy(&deleting(&of.name)) && !unsent(app, bot, of);
    let does = if sure {
        "Delete for good"
    } else {
        "Delete recording"
    };
    let label = format!("{does}: {}", when(app, &of.name));
    let (bot, of) = (bot.to_owned(), of.clone());
    delete_button(k, key, rests, sure, free)
        .label(label)
        .on_press(move |app: &mut App| {
            // It may have gone in a message since this was drawn.
            if unsent(app, &bot, &of) || !twice(app, &of.name) {
                return;
            }
            let change = deleting(&of.name);
            app.state.pages.saves.edit(&change);
            let fields = json!({"bot": bot, "name": of.name});
            let mut lists = vec![listed_key(&bot)];
            lists.extend(list_key(app));
            let lists: Vec<&str> = lists.iter().map(String::as_str).collect();
            app.run(&change, "delete_recording", fields, &lists);
        })
}

/// The recorded meetings that a message of the person's has in its list of files: their names in
/// the bot's folder.
fn recorded(text: &str) -> impl Iterator<Item = &str> {
    let files = text.rsplit_once("Attached:\n").map(|(_, files)| files);
    files
        .into_iter()
        .flat_map(str::lines)
        .filter_map(|line| Some(Path::new(line.strip_prefix("- ")?)))
        .filter(|path| {
            path.parent()
                .and_then(Path::file_name)
                .is_some_and(|d| d == "attachments")
        })
        .filter_map(|path| path.file_name()?.to_str())
        .filter(|name| is_meeting(name))
}

/// The words of a message of the person's, or of one put into a turn that ran.
fn message(shown: &Shown) -> Option<&str> {
    match shown {
        Shown::Item(Item::User(said)) => Some(&said.text),
        Shown::Item(Item::Steered { text, .. }) => Some(text),
        _ => None,
    }
}

/// Where the recordings are kept while a message in sight has one. It names them, so that one more
/// makes another key and they are asked for again.
fn list_key(app: &App) -> Option<String> {
    let bot = &app.state.open.as_ref()?.bot;
    let names: Vec<&str> = (app.shown.iter())
        .filter_map(message)
        .flat_map(recorded)
        .collect();
    (!names.is_empty()).then(|| format!("{LIST}{bot}:{}", names.join(",")))
}

/// Under the last thing of a turn that was given recorded meetings, for each that is there: that it
/// is kept, and the button that deletes it.
pub fn kept_row(app: &App, i: usize, k: &Tokens) -> Option<V> {
    if !crate::turn_files::ends_at(app, i) {
        return None;
    }
    let turn = (app.shown[..=i].iter()).rposition(|s| matches!(s, Shown::Item(Item::User(_))))?;
    let mut names = (app.shown[turn..=i].iter())
        .filter_map(message)
        .flat_map(recorded)
        .peekable();
    names.peek()?;
    let list = list_key(app)?;
    let found = app.state.pages.get(&list)?;
    let found = listed(found);
    let bot = &app.state.open.as_ref()?.bot;
    let rows: Vec<V> = names
        .filter_map(|name| {
            found
                .iter()
                .find(|of| Some(of.name.as_str()) == meeting_of(name))
        })
        .enumerate()
        .map(|(n, of)| kept_line(app, k, bot, n, of))
        .collect();
    (!rows.is_empty()).then(|| col().key(format!("{KEPT}-{i}")).gap(SPACE_1).children(rows))
}

/// The line of one recording, the `n`th under its turn.
fn kept_line(app: &App, k: &Tokens, bot: &str, n: usize, of: &Listed) -> V {
    let key = if n == 0 {
        DELETE.to_owned()
    } else {
        format!("{DELETE}-{n}")
    };
    let size = crate::addons::size_text(of.bytes);
    let says = format!("The recording is kept, {size}.");
    col()
        .gap(SPACE_1)
        .child(
            row()
                .gap(SPACE_2)
                .align(Align::Center)
                .child(words(says, SIZE_SMALL, LEADING_SMALL, k.fg_muted))
                .child(delete_listed(app, k, &key, Kind::Ghost, bot, of)),
        )
        .children(forms::failure(app, k, &deleting(&of.name)))
}
