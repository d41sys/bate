//! The helper app: `Bate Helper.app`, at a fixed path, holds the macOS permissions Accessibility,
//! Screen Recording and Full Disk Access, so the service and the window never need them. The service listens on
//! a socket in its run dir, starts the helper on the first desktop action, and passes each
//! call of a bot to it. Only the helper's own program may connect.

use crate::core::Msg;
use crate::sys::{self, log, now_ms};
use crate::{attach, filmstrip, paths};
use proto::desktop::{
    ActiveContext, Call, Denylist, Frame, MAX_CONTEXT_BYTES, MAX_FRAME, MAX_TREE_BYTES,
    MAYBE_PUT_IN, Request, SENSITIVE_APP_ERROR, truncate_utf8_bytes,
};
use proto::{read_frame, write_frame};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, BufReader};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

/// How long the helper may take to start and connect.
const START: Duration = Duration::from_secs(10);
/// How long it may take over one call.
const CALL: Duration = Duration::from_secs(30);
/// How long a text to put in may wait for the helper to get to it: well within `CALL`, so that it
/// never goes in after the person was told that it did not.
const PUT_IN: Duration = Duration::from_secs(10);
/// How long the person may take to draw a box on the screen. Ends only what was forgotten: closing
/// the panel, Esc and a lost connection end it before.
const AREA: Duration = Duration::from_secs(10 * 60);
/// How long after the key went down the field at the cursor may still be looked for: a helper that
/// has to start has the time, and a person who goes to another field of the same app seldom.
const FIELD: Duration = Duration::from_secs(3);

/// The helper program: `$APPD_HELPER`, else inside `Bate Helper.app` in `Bate.app`'s
/// `Contents/Helpers` when the service runs from the app, else in the user's Applications folder.
pub(crate) fn exe() -> PathBuf {
    const PROGRAM: &str = "Bate Helper.app/Contents/MacOS/bate-helper";
    match std::env::var_os("APPD_HELPER").filter(|p| !p.is_empty()) {
        Some(path) => path.into(),
        None => match paths::bundle() {
            Some(app) => app.join("Contents/Helpers").join(PROGRAM),
            None => PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
                .join("Applications")
                .join(PROGRAM),
        },
    }
}

/// The app around the program: `<Name>.app/Contents/MacOS/<bin>`, else `exe` itself.
pub(crate) fn app(exe: &Path) -> &Path {
    let Some(macos) = exe.parent() else {
        return exe;
    };
    let Some(contents) = macos.parent() else {
        return exe;
    };
    let Some(bundle) = contents.parent() else {
        return exe;
    };
    if macos.file_name() == Some(OsStr::new("MacOS"))
        && contents.file_name() == Some(OsStr::new("Contents"))
        && bundle.extension() == Some(OsStr::new("app"))
    {
        bundle
    } else {
        exe
    }
}

/// What starts apps: `$APPD_OPEN` (tests), else `open`.
pub(crate) fn opener() -> PathBuf {
    std::env::var_os("APPD_OPEN")
        .filter(|p| !p.is_empty())
        .map_or_else(|| "/usr/bin/open".into(), PathBuf::from)
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Default)]
struct State {
    /// Counts connections, so the end of an old one does not undo a newer.
    connection: u64,
    writer: Option<UnixStream>,
    /// The helper's macOS permissions, from its latest `status`: accessibility, screen recording,
    /// full disk access.
    status: Option<(bool, bool, bool)>,
    /// The helper that is connected can have a part of the screen chosen.
    area: bool,
    /// The number of the latest `area`, or of the stop after it: an older one is not sent.
    area_turn: u64,
    next: u64,
    waiting: HashMap<u64, Sender<Frame>>,
}

struct Inner {
    state: Mutex<State>,
    write_lock: Mutex<()>,
    connected: Condvar,
    tx: Sender<Msg>,
}

/// The service's side of the helper app, shared by the core and the threads that wait on it.
#[derive(Clone)]
pub struct Link(Arc<Inner>);

impl Link {
    /// Listens for the helper. Without the socket (it could not be made) every action fails
    /// with a message that says so.
    pub fn start(tx: Sender<Msg>) -> Link {
        let link = Link(Arc::new(Inner {
            state: Mutex::default(),
            write_lock: Mutex::new(()),
            connected: Condvar::new(),
            tx,
        }));
        match listen() {
            Ok(listener) => {
                let link = link.clone();
                thread::spawn(move || link.accept(listener));
            }
            Err(e) => log!("the helper app cannot connect: {e}"),
        }
        link
    }

    fn accept(&self, listener: UnixListener) {
        static REFUSED: crate::log::Repeated = crate::log::Repeated::new(
            "refused a connection to the helper's socket from another program",
        );
        for stream in listener.incoming().flatten() {
            // The user's own, and the helper's own program: not another program of theirs.
            let expected = exe().canonicalize().ok();
            let actual = proto::desktop::peer_exe(&stream).and_then(|p| p.canonicalize().ok());
            if !sys::peer_is_self(&stream)
                || actual.is_none()
                || actual != expected
                || !proto::signer::peer_is_same_signer(&stream)
            {
                REFUSED.write();
                continue;
            }
            self.attach(stream);
        }
    }

    fn attach(&self, stream: UnixStream) {
        let Ok(writer) = stream.try_clone() else {
            return;
        };
        if let Err(e) = writer.set_write_timeout(Some(CALL)) {
            log!("the helper's socket write timeout could not be set: {e}");
            return;
        }
        let mut state = lock(&self.0.state);
        // Any waiter of the previous connection cannot be answered by the new one.
        state.waiting.clear();
        state.connection += 1;
        let connection = state.connection;
        if let Some(old) = state.writer.replace(writer) {
            let _ = old.shutdown(std::net::Shutdown::Both);
        }
        state.status = None;
        state.area = false;
        drop(state);
        self.0.connected.notify_all();
        let link = self.clone();
        thread::spawn(move || link.read(stream, connection));
    }

    fn read(&self, stream: UnixStream, connection: u64) {
        let mut input = BufReader::new(stream);
        let mut buf = Vec::new();
        loop {
            match read_frame::<Frame>(&mut input, MAX_FRAME, &mut buf) {
                Ok(Some(Frame::Status {
                    accessibility,
                    screen_recording,
                    full_disk_access,
                    area,
                })) => {
                    let mut state = lock(&self.0.state);
                    if state.connection == connection {
                        state.status = Some((accessibility, screen_recording, full_disk_access));
                        state.area = area;
                        drop(state);
                        self.0.connected.notify_all();
                        let _ = self.0.tx.send(Msg::HelperChanged);
                    }
                }
                Ok(Some(reply @ Frame::Reply { id, .. })) => {
                    let waiter = {
                        let mut state = lock(&self.0.state);
                        if state.connection == connection {
                            state.waiting.remove(&id)
                        } else {
                            None
                        }
                    };
                    if let Some(waiter) = waiter {
                        let _ = waiter.send(reply);
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::InvalidData => {}
                Ok(None) | Err(_) => break,
            }
        }
        let mut state = lock(&self.0.state);
        if state.connection == connection {
            state.writer = None;
            state.status = None;
            // Waiters see a closed channel: the helper quit before it answered.
            state.waiting.clear();
            drop(state);
            let _ = self.0.tx.send(Msg::HelperChanged);
        }
    }

    /// The helper's state for `get_helper`; the permissions are `null` while it is not running.
    pub fn info(&self) -> Value {
        let exe = exe();
        let installed = exe.exists();
        let state = lock(&self.0.state);
        json!({
            "installed": installed,
            "path": app(&exe),
            "connected": state.writer.is_some(),
            "accessibility": state.status.map(|s| s.0),
            "screenRecording": state.status.map(|s| s.1),
            "fullDiskAccess": state.status.map(|s| s.2),
        })
    }

    /// Opens the privacy pane where the user allows the helper, starting the helper first when
    /// it is not running: that is what makes macOS list it there.
    pub fn open_settings(&self, pane: &str) -> Result<(), String> {
        let pane = match pane {
            "accessibility" => "Privacy_Accessibility",
            "screen_recording" => "Privacy_ScreenCapture",
            "full_disk_access" => "Privacy_AllFiles",
            _ => {
                return Err(
                    "`pane` must be accessibility, screen_recording or full_disk_access".into(),
                );
            }
        };
        let link = self.clone();
        thread::spawn(move || {
            if exe().exists() && lock(&link.0.state).writer.is_none() {
                let _ = launch(false);
            }
            let url = format!("x-apple.systempreferences:com.apple.preference.security?{pane}");
            let mut cmd = Command::new(opener());
            cmd.arg(url)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            let child = {
                let _spawning = lock(&sys::SPAWN);
                cmd.spawn()
            };
            if let Err(e) = child.and_then(|mut c| c.wait()) {
                log!("System Settings not opened: {e}");
            }
        });
        Ok(())
    }

    /// Whether the helper app is where it should be (it may not be running).
    pub fn installed(&self) -> bool {
        exe().exists()
    }

    /// Does one call of `bot` in the helper and gives the text for the bot. A screenshot is
    /// saved in the bot's folder and its path given (`full_path`: by its full path). Blocks:
    /// not for the core's thread.
    pub fn call(&self, bot: &str, call: Call, full_path: bool) -> Result<String, String> {
        self.call_with_picture(bot, call, None, full_path)
            .map(|answer| answer.text)
    }

    /// Like [`Link::call`], with all the helper answered. `reading`: the one that the element
    /// the call names was shown from.
    pub fn call_with_picture(
        &self,
        bot: &str,
        call: Call,
        reading: Option<u64>,
        full_path: bool,
    ) -> Result<Answer, String> {
        let mut answer = self.exchange(call, reading)?;
        if let Some(png) = &answer.png {
            let path = save_picture(bot, png, full_path)?;
            answer.text = format!("{} Saved in your folder as {path}.", answer.text);
        }
        Ok(answer)
    }

    /// A call of Quick Ask that gives text: the selected text, or the list of windows.
    /// Blocks: not for the core's thread.
    pub fn text(&self, call: Call) -> Result<String, String> {
        self.exchange(call, None).map(|answer| answer.text)
    }

    /// The text selected in the app in front, and the number `put_in` takes while that text can
    /// be replaced. Blocks: not for the core's thread.
    pub fn selection(&self) -> Result<Answer, String> {
        self.exchange(Call::Selection, None)
    }

    /// The number `put_in` takes for the field at whose cursor the person is in the app `pid`, if
    /// text can be put there. Blocks: not for the core's thread.
    pub fn field(&self, pid: i32) -> Result<Option<u64>, String> {
        let until = now_ms() + FIELD.as_millis() as u64;
        self.exchange(Call::Field { pid, until }, None)
            .map(|answer| answer.reading)
    }

    /// Puts `text` into the field the helper keeps under `field`. Blocks: not for the core's thread.
    pub fn put_in(&self, field: u64, text: String) -> Result<(), String> {
        let until = now_ms() + PUT_IN.as_millis() as u64;
        self.exchange(Call::PutIn { text, until }, Some(field))
            .map(|_| ())
    }

    /// A call of Quick Ask that gives a picture: it is saved in the bot's folder as a
    /// bot's screenshot is, and its path given. Blocks: not for the core's thread.
    pub fn picture(&self, bot: &str, call: Call, full_path: bool) -> Result<String, String> {
        match self.exchange(call, None)?.png {
            Some(png) => {
                let picture = filmstrip::fit_in(png, MOST_READ, &[2560, 1600]).ok_or(TOO_LARGE)?;
                save_picture(bot, &picture, full_path)
            }
            None => Err("Bate Helper sent no picture.".into()),
        }
    }

    /// A part of the screen is to be chosen now: its number, for [`Link::area`]. What was asked for
    /// before is over.
    pub fn next_area(&self) -> u64 {
        let mut state = lock(&self.0.state);
        state.area_turn += 1;
        state.area_turn
    }

    /// The picture of the part of the screen the person draws a box round, none when they draw
    /// none. Nothing of it is saved. Blocks for as long as they take: not for the core's thread.
    pub fn area(&self, turn: u64) -> Result<Option<Vec<u8>>, String> {
        self.start_helper(true)?;
        // It says what it can do once it is connected.
        let (state, _) = self
            .0
            .connected
            .wait_timeout_while(lock(&self.0.state), START, |s| {
                s.writer.is_some() && s.status.is_none()
            })
            .unwrap_or_else(|e| e.into_inner());
        let able = state.area;
        drop(state);
        if !able {
            return Err("The Bate Helper that is running is older than Bate and cannot do this. Quit Bate Helper in Activity Monitor, or restart your Mac, and try again.".into());
        }
        let sent = |state: &State| state.area_turn == turn;
        match self.exchange_if(Call::Area, None, sent)? {
            Some(Answer { png: Some(png), .. }) => filmstrip::fit_in(png, MOST_READ, &[2560, 1600])
                .map(Some)
                .ok_or_else(|| TOO_LARGE.into()),
            _ => Ok(None),
        }
    }

    /// The person is no longer asked for a part of the screen. Call it after [`Link::next_area`],
    /// so that one not sent yet is not sent any more. Blocks: not for the core's thread.
    pub fn stop_area(&self) {
        let writer = {
            let state = lock(&self.0.state);
            state.writer.as_ref().and_then(|w| w.try_clone().ok())
        };
        if let Some(mut writer) = writer {
            let _writing = lock(&self.0.write_lock);
            let stop = Request {
                id: 0,
                reading: None,
                call: Call::AreaStop,
            };
            // A helper that does not take it is gone, and its box with it.
            let _ = write_frame(&mut writer, &stop, MAX_FRAME);
        }
    }

    /// The helper's answer to one call.
    fn exchange(&self, call: Call, reading: Option<u64>) -> Result<Answer, String> {
        self.exchange_if(call, reading, |_| true)
            .map(|answer| answer.expect("nothing kept it back"))
    }

    /// [`Link::exchange`], unless `still` says no when it is the call's turn to be written: then
    /// nothing was asked.
    fn exchange_if(
        &self,
        call: Call,
        reading: Option<u64>,
        still: impl Fn(&State) -> bool,
    ) -> Result<Option<Answer>, String> {
        let denylist = Denylist::load_local(&paths::home());
        check_call_allowed(&call, &denylist)?;
        let reply_kind = ReplyKind::of(&call);
        // The person's own calls start the helper so that each permission is asked for when it is first needed.
        let ask_when_used = matches!(
            call,
            Call::Selection
                | Call::Field { .. }
                | Call::PutIn { .. }
                | Call::Windows
                | Call::Screen { .. }
                | Call::Area
        );
        let wait = match call {
            Call::Area => AREA,
            _ => CALL,
        };
        self.start_helper(ask_when_used)?;
        let (waiter, answer) = mpsc::channel();
        let (id, connection, mut writer) = {
            let mut state = lock(&self.0.state);
            let writer = match state.writer.as_ref() {
                Some(writer) => writer
                    .try_clone()
                    .map_err(|e| format!("Bate Helper did not take the request: {e}"))?,
                None => return Err("Bate Helper did not take the request: not connected".into()),
            };
            state.next += 1;
            let id = state.next;
            let connection = state.connection;
            state.waiting.insert(id, waiter);
            (id, connection, writer)
        };
        let sent = {
            let _writing = lock(&self.0.write_lock);
            let mut state = lock(&self.0.state);
            if !still(&state) {
                if state.connection == connection {
                    state.waiting.remove(&id);
                }
                return Ok(None);
            }
            drop(state);
            write_frame(&mut writer, &Request { id, reading, call }, MAX_FRAME)
        };
        if let Err(e) = sent {
            let mut state = lock(&self.0.state);
            if state.connection == connection {
                state.waiting.remove(&id);
            }
            return Err(format!("Bate Helper did not take the request: {e}"));
        }
        let unseen = |why: String| match reply_kind {
            ReplyKind::PutIn => format!("{why} {MAYBE_PUT_IN}"),
            _ => why,
        };
        match answer.recv_timeout(wait) {
            Ok(Frame::Reply {
                error: Some(error), ..
            }) => Err(error),
            Ok(Frame::Reply {
                output: Some(output),
                png,
                reading,
                ..
            }) => {
                let selected = matches!(reply_kind, ReplyKind::Selection).then(|| output.clone());
                let full = (selected.as_ref())
                    .is_some_and(|whole| whole.chars().count() >= proto::desktop::MAX_TEXT);
                let text = sanitize_reply(reply_kind, output, &denylist)?;
                // A secret was taken out of what is shown: to replace it all would lose the secret.
                let reading = reading.filter(|_| selected.is_none_or(|whole| whole == text));
                let png = match png {
                    None => None,
                    Some(png) => Some(
                        proto::base64::decode(&png)
                            .filter(|png| png.len() <= attach::MAX_BYTES)
                            .ok_or("Bate Helper sent a picture that is not usable.")?,
                    ),
                };
                Ok(Some(Answer {
                    text,
                    png,
                    reading,
                    full,
                }))
            }
            Ok(_) => Err("Bate Helper answered with nothing.".into()),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let mut state = lock(&self.0.state);
                if state.connection == connection {
                    state.waiting.remove(&id);
                }
                Err(unseen(format!(
                    "Bate Helper did not answer within {} s.",
                    wait.as_secs()
                )))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                Err(unseen("Bate Helper quit before it answered.".into()))
            }
        }
    }

    /// Waits for the helper to be connected, starting it if it is not running.
    fn start_helper(&self, ask_when_used: bool) -> Result<(), String> {
        if lock(&self.0.state).writer.is_some() {
            return Ok(());
        }
        let exe = exe();
        if !exe.exists() {
            return Err(format!(
                "Bate Helper is not installed: {} is missing. The user installs it with helper/bundle.sh.",
                app(&exe).display()
            ));
        }
        launch(ask_when_used).map_err(|e| format!("Bate Helper did not start: {e}"))?;
        let state = lock(&self.0.state);
        let (state, _) = self
            .0
            .connected
            .wait_timeout_while(state, START, |s| s.writer.is_none())
            .unwrap_or_else(|e| e.into_inner());
        if state.writer.is_none() {
            return Err("Bate Helper did not connect: it may be blocked, or it quit.".into());
        }
        Ok(())
    }
}

/// What the helper answered.
#[derive(Debug)]
pub struct Answer {
    /// The text for the bot.
    pub text: String,
    /// The PNG of a picture.
    pub png: Option<Vec<u8>>,
    /// The number of the reading a `look` made, or of a field that text can be put into.
    pub reading: Option<u64>,
    /// The selected text is as long as the helper gives: there may be more of it.
    pub full: bool,
}

/// What a bot can read of a picture (`IMAGE_CAP` of `agentcore`): one of a large screen is more.
const MOST_READ: usize = 5 << 20;
const TOO_LARGE: &str = "The picture is larger than a bot can read, and could not be made smaller.";

/// Puts a picture in the bot's `attachments/` folder and gives its path.
fn save_picture(bot: &str, picture: &[u8], full_path: bool) -> Result<String, String> {
    let ext = if picture.starts_with(b"\xff\xd8") {
        "jpg"
    } else {
        "png"
    };
    let name = format!("screenshot-{}.{ext}", now_ms());
    attach::save(bot, &name, picture, full_path)
        .map_err(|e| format!("The picture was not saved: {e}"))
}

/// Starts the helper app in the background, telling it where the service listens. Through
/// the system's `open`, so that macOS attributes the permissions to the app and not to the
/// service. `ask_when_used`: the helper asks for each permission when a call first needs it, not
/// all of them as it starts.
fn launch(ask_when_used: bool) -> io::Result<()> {
    let exe = exe();
    let mut open = Command::new(opener());
    open.args(["-g", "-a"])
        .arg(app(&exe))
        .arg("--args")
        .arg(paths::helper_socket());
    if ask_when_used {
        open.arg("--ask-when-used");
    }
    open.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = {
        let _spawning = lock(&sys::SPAWN);
        open.spawn()?
    };
    let status = child.wait()?;
    status
        .success()
        .then_some(())
        .ok_or_else(|| io::Error::other(format!("open exited with {status}")))
}

fn listen() -> io::Result<UnixListener> {
    let socket = paths::helper_socket();
    // The service's lock is held, so a socket file left here is stale.
    let _ = fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket)?;
    fs::set_permissions(&socket, fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

#[derive(Clone, Copy)]
enum ReplyKind {
    Look,
    ActiveContext,
    Windows,
    Selection,
    PutIn,
    Other,
}

impl ReplyKind {
    fn of(call: &Call) -> ReplyKind {
        match call {
            Call::Look { .. } => ReplyKind::Look,
            Call::ActiveContext => ReplyKind::ActiveContext,
            Call::Windows => ReplyKind::Windows,
            Call::Selection => ReplyKind::Selection,
            Call::PutIn { .. } => ReplyKind::PutIn,
            _ => ReplyKind::Other,
        }
    }
}

/// Refuses fail-closed at the service boundary before contacting the helper if `call` targets a
/// denylisted application.
/// Enforces the built-in and local sensitive-app denylist for `call` before risk gating or IPC.
pub fn check_call_allowed_for_home(call: &Call) -> Result<(), String> {
    let denylist = Denylist::load_local(&crate::paths::home());
    check_call_allowed(call, &denylist)
}

fn check_call_allowed(call: &Call, denylist: &Denylist) -> Result<(), String> {
    match call {
        Call::Look { app, .. }
        | Call::Screenshot { app, .. }
        | Call::Press { app, .. }
        | Call::SetValue { app, .. }
        | Call::Type { app, .. }
        | Call::KeyChord { app, .. }
        | Call::Menu { app, .. }
        | Call::Scroll { app, .. }
        | Call::Click { app, .. } => {
            if denylist.is_sensitive_app(app, None, None) {
                return Err(SENSITIVE_APP_ERROR.into());
            }
            Ok(())
        }
        Call::Apps
        | Call::ActiveContext
        | Call::Messages { .. }
        | Call::Selection
        | Call::Field { .. }
        | Call::PutIn { .. }
        | Call::Windows
        | Call::Screen { .. }
        | Call::Area
        | Call::AreaStop => Ok(()),
    }
}

/// Defense-in-depth enforcement on helper replies: enforces byte caps and re-checks active
/// context and window listings against the local denylist.
fn sanitize_reply(kind: ReplyKind, output: String, denylist: &Denylist) -> Result<String, String> {
    // Secrets go before any of the cuts below: one cut in two would not be found afterwards.
    let output = crate::log::redact(&output);
    match kind {
        ReplyKind::Look => Ok(truncate_utf8_bytes(&output, MAX_TREE_BYTES).0),
        ReplyKind::ActiveContext => {
            if let Ok(ctx) = serde_json::from_str::<ActiveContext>(&output) {
                if denylist.is_sensitive_app(
                    ctx.app.as_deref().unwrap_or(""),
                    ctx.bundle_id.as_deref(),
                    ctx.title.as_deref(),
                ) {
                    return Err(SENSITIVE_APP_ERROR.into());
                }
                Ok(ctx.to_bounded_json())
            } else {
                Ok(truncate_utf8_bytes(&output, MAX_CONTEXT_BYTES).0)
            }
        }
        ReplyKind::Windows => {
            let mut kept = String::new();
            for line in output.lines() {
                let mut parts = line.splitn(3, '\t');
                let (Some(_id), Some(app), Some(title)) =
                    (parts.next(), parts.next(), parts.next())
                else {
                    continue;
                };
                if denylist.is_sensitive_app(app, None, Some(title)) {
                    continue;
                }
                kept.push_str(line);
                kept.push('\n');
            }
            Ok(kept)
        }
        ReplyKind::Selection | ReplyKind::PutIn | ReplyKind::Other => Ok(output),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proto::desktop::Permissions;
    use std::io::Write;
    use std::net::Shutdown;
    use std::sync::TryLockError;
    use std::time::Instant;

    fn test_link() -> Link {
        let (tx, _rx) = mpsc::channel();
        Link(Arc::new(Inner {
            state: Mutex::default(),
            write_lock: Mutex::new(()),
            connected: Condvar::new(),
            tx,
        }))
    }

    #[test]
    fn info_does_not_block_while_exchange_stalls_on_full_socket() {
        let link = test_link();
        let (mut server, client) = UnixStream::pair().unwrap();
        // Fill the socket buffer so the next blocking write stalls in the kernel.
        server.set_nonblocking(true).unwrap();
        let chunk = [b' '; 4096];
        for slice in [&chunk[..], &[b' '][..]] {
            loop {
                match server.write(slice) {
                    Ok(0) => break,
                    Ok(n) => assert!(n <= slice.len()),
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(e) => panic!("unexpected write error while filling buffer: {e}"),
                }
            }
        }
        server.set_nonblocking(false).unwrap();

        link.attach(server);

        let caller_link = link.clone();
        let caller = thread::spawn(move || caller_link.exchange(Call::Apps, None));

        // Wait until `exchange` holds `write_lock` (blocked inside `write_frame`).
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if matches!(link.0.write_lock.try_lock(), Err(TryLockError::WouldBlock)) {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "exchange did not block in write_frame"
            );
            thread::yield_now();
        }

        // `info()` (called on `Core::run`) must return immediately without waiting on `write_lock`.
        let info = link.info();
        assert_eq!(info["connected"], true);

        // Shut down the peer so the stalled writer fails immediately instead of waiting for `CALL`.
        let _ = client.shutdown(Shutdown::Both);
        drop(client);

        let err = caller.join().unwrap().unwrap_err();
        assert!(
            err.starts_with("Bate Helper did not take the request:"),
            "{err}"
        );
        assert!(lock(&link.0.state).waiting.is_empty());
    }

    #[test]
    fn reconnecting_fails_superseded_waiters_immediately() {
        let link = test_link();
        let (s1, c1) = UnixStream::pair().unwrap();
        link.attach(s1);

        let caller_link = link.clone();
        let caller = thread::spawn(move || caller_link.exchange(Call::Apps, None));

        // Reading the request proves `exchange` registered its waiter and is waiting for a reply.
        let mut c1_reader = BufReader::new(c1);
        let mut buf = Vec::new();
        let req: Request = read_frame(&mut c1_reader, MAX_FRAME, &mut buf)
            .unwrap()
            .unwrap();
        assert_eq!(req.id, 1);
        assert_eq!(req.call, Call::Apps);

        // Attach a replacement connection while `c1` is still open.
        let (s2, mut c2) = UnixStream::pair().unwrap();
        link.attach(s2);

        let err = caller.join().unwrap().unwrap_err();
        assert_eq!(err, "Bate Helper quit before it answered.");

        // A new call on the replacement connection succeeds.
        let caller2_link = link.clone();
        let caller2 = thread::spawn(move || caller2_link.exchange(Call::Apps, None));
        let mut c2_reader = BufReader::new(c2.try_clone().unwrap());
        let req2: Request = read_frame(&mut c2_reader, MAX_FRAME, &mut buf)
            .unwrap()
            .unwrap();
        assert_eq!(req2.id, 2);
        write_frame(
            &mut c2,
            &Frame::Reply {
                id: req2.id,
                output: Some("ok".to_owned()),
                png: None,
                error: None,
                reading: None,
            },
            MAX_FRAME,
        )
        .unwrap();
        assert_eq!(caller2.join().unwrap().unwrap().text, "ok");

        drop(c1_reader);
        drop(c2_reader);
        drop(c2);
    }

    #[test]
    fn check_call_allowed_blocks_sensitive_apps_and_local_extras() {
        let dl = Denylist::with_extras(["CorpVault"]);
        for call in [
            Call::Look {
                app: "1Password".into(),
                window: None,
            },
            Call::Screenshot {
                app: "Keychain Access".into(),
                window: None,
            },
            Call::Press {
                app: "Bitwarden".into(),
                window: None,
                element: 1,
            },
            Call::SetValue {
                app: "KeePassXC".into(),
                window: None,
                element: 1,
                value: "x".into(),
            },
            Call::Type {
                app: "CorpVault".into(),
                window: None,
                text: "x".into(),
                element: None,
            },
            Call::KeyChord {
                app: "1Password".into(),
                window: None,
                key: "c".into(),
                modifiers: vec![proto::desktop::Modifier::Command],
            },
            Call::Menu {
                app: "Keychain Access".into(),
                path: vec!["File".into(), "Lock All Keychains".into()],
            },
            Call::Scroll {
                app: "Bitwarden".into(),
                window: None,
                element: None,
                dx: 0,
                dy: -100,
            },
            Call::Click {
                app: "CorpVault".into(),
                window: None,
                x: 10.0,
                y: 20.0,
                double: false,
            },
        ] {
            assert_eq!(
                check_call_allowed(&call, &dl).unwrap_err(),
                SENSITIVE_APP_ERROR
            );
        }
        assert!(
            check_call_allowed(
                &Call::Look {
                    app: "TextEdit".into(),
                    window: None,
                },
                &dl,
            )
            .is_ok()
        );
        assert!(check_call_allowed(&Call::ActiveContext, &dl).is_ok());
    }

    #[test]
    fn sanitize_reply_enforces_denylist_and_byte_caps() {
        let dl = Denylist::new();

        // ActiveContext for a banking page is refused fail-closed even if returned by helper.
        let banking = serde_json::to_string(&ActiveContext {
            app: Some("Safari".into()),
            bundle_id: Some("com.apple.Safari".into()),
            title: Some("Online Banking - Chase".into()),
            ax_summary: "[1] Window".into(),
            truncated: false,
            permissions: Permissions {
                accessibility: true,
                screen_recording: true,
            },
            permission_missing: None,
            guidance: None,
        })
        .unwrap();
        assert_eq!(
            sanitize_reply(ReplyKind::ActiveContext, banking, &dl).unwrap_err(),
            SENSITIVE_APP_ERROR
        );

        // Oversized Look output is capped at MAX_TREE_BYTES.
        let huge_tree = "é".repeat(MAX_TREE_BYTES);
        let bounded = sanitize_reply(ReplyKind::Look, huge_tree, &dl).unwrap();
        assert!(bounded.len() <= MAX_TREE_BYTES);
        assert!(bounded.contains("[truncated]"));

        // Windows listing strips sensitive entries defensively.
        let raw_windows = "1\t1Password\tVault\n2\tSafari\tChase - Sign in\n3\tTextEdit\tNotes\n";
        let cleaned = sanitize_reply(ReplyKind::Windows, raw_windows.into(), &dl).unwrap();
        assert_eq!(cleaned, "3\tTextEdit\tNotes\n");
    }
}
