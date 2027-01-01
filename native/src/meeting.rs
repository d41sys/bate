//! "Record a meeting": from the person's press to the notes (see "Recordings" in `PROTOCOL.md`).
//!
//! `bate-voice record` (`window/voice-helper/record.swift`) listens and writes. This window gives
//! it an open file of the person's own, `recordings/<bot>/<conversation>/` in the folder where the
//! window keeps things, so that no bot can read a meeting that still runs, and the name of the file
//! says whose it is after a crash. When the recording ends the file is attached to the message box
//! with the request for notes, and the person sends it; only then is this copy deleted. One that
//! was not used (a crash, another conversation in sight, a file taken out of the box) is offered
//! again until it is used or deleted.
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
use proto::recording::is_meeting;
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

/// Where the recordings of the open bot's folder are kept (`State::pages`).
const LIST: &str = "meetings:";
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
    /// Programs play and none of it is heard: the permission is most likely refused, which macOS
    /// does not say.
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

/// A recording in the person's own folder, and the conversation it was made for.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Kept {
    bot: String,
    conversation: String,
    name: String,
    path: PathBuf,
    /// When it began, in Unix milliseconds.
    at: i64,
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
    /// Its name in the bot's folder, once it is there.
    there: Option<String>,
}

/// What one window keeps.
#[derive(Default)]
pub struct Page {
    pub shared: Shared,
    /// The bot and the conversation the dialog asks about.
    asking: Option<(String, String)>,
    given: Vec<Given>,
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
    // A reply that is read aloud would be in the recording.
    app.stop_reading();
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
    let made = (|| {
        // They are folder names: nothing else the service says gets in there.
        if !notify::is_id(&bot) || !notify::is_id(&conversation) {
            return Err(std::io::Error::other("the conversation has no usable name"));
        }
        let dir = dir.join(&bot).join(&conversation);
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)?;
        let path = dir.join(&name);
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
    };
    lock(&shared.0).now = Some(Now {
        of,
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
        windows(move |app: &mut App, _: &mut Act| match event {
            Event::Ended(end) => ended(app, end),
            Event::Ending(left) => {
                let minutes = left.div_ceil(60);
                notice(
                    app,
                    format!("The recording stops by itself in {minutes} minutes."),
                );
            }
            _ => {}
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
fn ended(app: &mut App, end: End) {
    if end == End::Limit {
        notice(app, End::Limit.says().unwrap_or_default().to_owned());
    }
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
fn notice(app: &App, body: String) {
    let shared = lock(&app.meeting.shared.0);
    let of = shared.now.as_ref().map(|n| &n.of).or(shared.fresh.as_ref());
    let Some(of) = of.filter(|_| app.shell.active && !app.shell.notifier.frontmost()) else {
        return;
    };
    let post = Post {
        bot: of.bot.clone(),
        conversation: of.conversation.clone(),
        question: String::new(),
        notice: Notice {
            title: "Recording a meeting".to_owned(),
            body,
            actions: false,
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
    app.meeting.given.push(Given {
        file,
        of,
        there: None,
    });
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

/// The message goes with the files in the box: the bot's folder has the recordings now, and the
/// person's own copies are done with.
pub fn sent(app: &mut App) {
    for given in std::mem::take(&mut app.meeting.given) {
        let went = app
            .state
            .files
            .iter()
            .any(|f| f.id == given.file && f.path.is_some());
        if went {
            forget(app, &given.of);
        }
    }
}

/// A recording that was taken out of the box is not left in the bot's folder; the person's own
/// copy is offered again. And the recordings of the messages in sight are asked for.
pub fn follow(app: &mut App) {
    let mut given = std::mem::take(&mut app.meeting.given);
    given.retain_mut(|g| {
        if let Some(file) = app.state.files.iter().find(|f| f.id == g.file) {
            let name = |p: &String| Some(Path::new(p).file_name()?.to_str()?.to_owned());
            g.there = file.path.as_ref().and_then(name);
            return true;
        }
        if let Some(name) = &g.there {
            let fields = json!({"bot": g.of.bot, "name": name});
            app.run(
                &format!("meeting-taken:{name}"),
                "delete_recording",
                fields,
                &[],
            );
        }
        false
    });
    app.meeting.given = given;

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

/// Another conversation is about to be shown.
pub fn leave(app: &mut App) {
    app.state.unwatch(LIST);
    app.meeting.sure = None;
    app.meeting.asking = None;
}

// ---- The dialog ----

/// What the person is asked before a recording.
pub fn dialog(app: &App, cx: &Cx, k: &Tokens) -> Vec<V> {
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
            "Bate records the microphone for up to 4 hours. When you stop, the recording goes in your message to {name}, and you send it to get the notes."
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
        .child(forms::action(k, CANCEL, "Cancel", Kind::Fill, false, true).on_press(close))
        .child(forms::action(k, START, "Record", Kind::Primary, false, true).on_press(start));
    let ask = crate::dialog::Ask {
        key: DIALOG.to_owned(),
        title: "Record a meeting".to_owned(),
        body,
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
        (
            "The microphone gives no sound. Is it still connected?".to_owned(),
            true,
        )
    } else if let Some(end) = now.ends_at {
        let minutes = end.saturating_sub(now.seconds).div_ceil(60);
        let unit = if minutes == 1 { "minute" } else { "minutes" };
        (format!("It stops by itself in {minutes} {unit}."), true)
    } else {
        match now.system {
            System::None => (
                "Only the microphone: macOS did not give what this Mac plays.".to_owned(),
                true,
            ),
            System::Silent => (
                "No sound from this Mac. Allow Bate in Privacy & Security > Screen & System Audio Recording.".to_owned(),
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
    let waits = |of: &&Kept| !app.meeting.given.iter().any(|g| g.of.path == of.path);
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
    let main = if is_here {
        let of = of.clone();
        Some(
            forms::action(k, USE, "Write notes", Kind::Fill, true, app.connected())
                .on_press(move |app: &mut App| give(app, of.clone())),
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
    let discard = delete_button(k, DISCARD, sure, true).on_press(move |app: &mut App| {
        if twice(app, &gone.name) {
            forget(app, &gone);
        }
    });
    Some(
        controls::banner(k, &says, false)
            .key(OFFER)
            .enter(controls::arrive())
            .role(Role::Status)
            .label(says.clone())
            .children(main)
            .child(discard),
    )
}

/// Asked twice: what it deletes cannot be had back.
fn delete_button(k: &Tokens, key: &str, sure: bool, enabled: bool) -> V {
    let (says, kind) = if sure {
        ("Delete for good", Kind::Danger)
    } else {
        ("Delete recording", Kind::Ghost)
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

// ---- Under the notes ----

/// The recorded meeting that a message of the person's has in its list of files: its name in the
/// bot's folder.
fn recorded(text: &str) -> Option<&str> {
    let (_, files) = text.rsplit_once("Attached:\n")?;
    files
        .lines()
        .filter_map(|line| Some(Path::new(line.strip_prefix("- ")?)))
        .filter(|path| {
            path.parent()
                .and_then(Path::file_name)
                .is_some_and(|d| d == "attachments")
        })
        .filter_map(|path| path.file_name()?.to_str())
        .find(|name| is_meeting(name))
}

/// Where the recordings are kept while a message in sight has one. A message more makes another
/// key, so they are asked for again.
fn list_key(app: &App) -> Option<String> {
    let bot = &app.state.open.as_ref()?.bot;
    let count = (app.shown.iter())
        .filter(|s| matches!(s, Shown::Item(Item::User(said)) if recorded(&said.text).is_some()))
        .count();
    (count > 0).then(|| format!("{LIST}{bot}:{count}"))
}

/// Under the last thing of a turn that was given a recorded meeting, while the recording is there:
/// that it is kept, and the button that deletes it.
pub fn kept_row(app: &App, i: usize, k: &Tokens) -> Option<V> {
    if !crate::turn_files::ends_at(app, i) {
        return None;
    }
    let said = app.shown[..=i].iter().rev().find_map(|s| match s {
        Shown::Item(Item::User(said)) => Some(said),
        _ => None,
    })?;
    let name = recorded(&said.text)?;
    let list = list_key(app)?;
    let found = app.state.pages.get(&list)?;
    let bytes = (found["recordings"].as_array()?.iter())
        .find(|r| r["name"] == name)
        .and_then(|r| r["bytes"].as_u64())?;
    let bot = app.state.open.as_ref()?.bot.clone();
    let change = format!("meeting-delete:{name}");
    let sure = app.meeting.sure.as_deref() == Some(name);
    let delete = {
        let (name, change) = (name.to_owned(), change.clone());
        delete_button(k, DELETE, sure, !app.state.pages.saves.busy(&change)).on_press(
            move |app: &mut App| {
                if twice(app, &name) {
                    let fields: Value = json!({"bot": bot, "name": name});
                    app.run(&change, "delete_recording", fields, &[&list]);
                }
            },
        )
    };
    let says = format!(
        "The recording is kept, {}.",
        crate::addons::size_text(bytes)
    );
    Some(
        col()
            .key(format!("{KEPT}-{i}"))
            .gap(SPACE_1)
            .child(
                row()
                    .gap(SPACE_2)
                    .align(Align::Center)
                    .child(words(says, SIZE_SMALL, LEADING_SMALL, k.fg_muted))
                    .child(delete),
            )
            .children(forms::failure(app, k, &change)),
    )
}
