//! The helper app: `Bate Helper.app`, at a fixed path, holds the macOS permissions Accessibility,
//! Screen Recording and Full Disk Access, so the service and the window never need them. The service listens on
//! a socket in its run dir, starts the helper on the first desktop action, and passes each
//! call of a bot to it. Only the helper's own program may connect.

use crate::core::Msg;
use crate::sys::{self, log, now_ms};
use crate::{attach, paths};
use proto::desktop::{Call, Frame, MAX_FRAME, Request};
use proto::{read_frame, write_frame};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fs;
use std::io::{self, BufReader};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::process::Command;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

/// How long the helper may take to start and connect.
const START: Duration = Duration::from_secs(10);
/// How long it may take over one call.
const CALL: Duration = Duration::from_secs(30);

/// The helper program: `$APPD_HELPER`, else inside `Bate Helper.app` in `Bate.app`'s
/// `Contents/Helpers` when the service runs from the app, else in the user's Applications folder.
fn exe() -> PathBuf {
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

/// The app around the program: `Bate Helper.app/Contents/MacOS/bate-helper`.
fn app(exe: &std::path::Path) -> &std::path::Path {
    exe.ancestors().nth(3).unwrap_or(exe)
}

/// What starts apps: `$APPD_OPEN` (tests), else `open`.
fn opener() -> PathBuf {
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
    next: u64,
    waiting: HashMap<u64, Sender<Frame>>,
}

struct Inner {
    state: Mutex<State>,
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
        for stream in listener.incoming().flatten() {
            // The user's own, and the helper's own program: not another program of theirs.
            let expected = exe().canonicalize().ok();
            let actual = proto::desktop::peer_exe(&stream).and_then(|p| p.canonicalize().ok());
            if !sys::peer_is_self(&stream)
                || actual.is_none()
                || actual != expected
                || !proto::signer::peer_is_same_signer(&stream)
            {
                log!("refused a connection to the helper's socket from another program");
                continue;
            }
            self.attach(stream);
        }
    }

    fn attach(&self, stream: UnixStream) {
        let Ok(writer) = stream.try_clone() else {
            return;
        };
        let mut state = lock(&self.0.state);
        state.connection += 1;
        let connection = state.connection;
        if let Some(old) = state.writer.replace(writer) {
            let _ = old.shutdown(std::net::Shutdown::Both);
        }
        state.status = None;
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
                })) => {
                    let mut state = lock(&self.0.state);
                    if state.connection == connection {
                        state.status = Some((accessibility, screen_recording, full_disk_access));
                        drop(state);
                        let _ = self.0.tx.send(Msg::HelperChanged);
                    }
                }
                Ok(Some(reply @ Frame::Reply { id, .. })) => {
                    if let Some(waiter) = lock(&self.0.state).waiting.remove(&id) {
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
        let state = lock(&self.0.state);
        let exe = exe();
        json!({
            "installed": exe.exists(),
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
            if let Err(e) = Command::new(opener()).arg(url).status() {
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
        self.call_with_picture(bot, call, full_path)
            .map(|(output, _)| output)
    }

    /// Like [`Link::call`], also returning the raw picture bytes when the helper returned one.
    pub fn call_with_picture(
        &self,
        bot: &str,
        call: Call,
        full_path: bool,
    ) -> Result<(String, Option<Vec<u8>>), String> {
        match self.exchange(call)? {
            (output, None) => Ok((output, None)),
            (output, Some(png)) => {
                let path = save_picture(bot, &png, full_path)?;
                Ok((
                    format!("{output} Saved in your folder as {path}."),
                    Some(png),
                ))
            }
        }
    }

    /// A call of Quick Ask that gives text: the selected text, or the list of windows.
    /// Blocks: not for the core's thread.
    pub fn text(&self, call: Call) -> Result<String, String> {
        self.exchange(call).map(|(output, _)| output)
    }

    /// A call of Quick Ask that gives a picture: it is saved in the bot's folder as a
    /// bot's screenshot is, and its path given. Blocks: not for the core's thread.
    pub fn picture(&self, bot: &str, call: Call, full_path: bool) -> Result<String, String> {
        match self.exchange(call)? {
            (_, Some(png)) => save_picture(bot, &png, full_path),
            (_, None) => Err("Bate Helper sent no picture.".into()),
        }
    }

    /// The helper's answer to one call: its text, and the PNG of a picture.
    fn exchange(&self, call: Call) -> Result<(String, Option<Vec<u8>>), String> {
        // Quick Ask's own calls start the helper so that each permission is asked for when it is first needed.
        let ask_when_used = matches!(call, Call::Selection | Call::Windows | Call::Screen { .. });
        self.start_helper(ask_when_used)?;
        let (waiter, answer) = mpsc::channel();
        let id = {
            let mut state = lock(&self.0.state);
            state.next += 1;
            let id = state.next;
            state.waiting.insert(id, waiter);
            let sent = match state.writer.as_mut() {
                Some(writer) => write_frame(writer, &Request { id, call }, MAX_FRAME),
                None => Err(io::Error::other("not connected")),
            };
            if let Err(e) = sent {
                state.waiting.remove(&id);
                return Err(format!("Bate Helper did not take the request: {e}"));
            }
            id
        };
        match answer.recv_timeout(CALL) {
            Ok(Frame::Reply {
                error: Some(error), ..
            }) => Err(error),
            Ok(Frame::Reply {
                output: Some(output),
                png,
                ..
            }) => match png {
                None => Ok((output, None)),
                Some(png) => {
                    let png = attach::base64(&png)
                        .filter(|png| png.len() <= attach::MAX_BYTES)
                        .ok_or("Bate Helper sent a picture that is not usable.")?;
                    Ok((output, Some(png)))
                }
            },
            Ok(_) => Err("Bate Helper answered with nothing.".into()),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                lock(&self.0.state).waiting.remove(&id);
                Err(format!(
                    "Bate Helper did not answer within {} s.",
                    CALL.as_secs()
                ))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                Err("Bate Helper quit before it answered.".into())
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

/// Puts a picture in the bot's `attachments/` folder and gives its path.
fn save_picture(bot: &str, png: &[u8], full_path: bool) -> Result<String, String> {
    let name = format!("screenshot-{}.png", now_ms());
    attach::save(bot, &name, png, full_path).map_err(|e| format!("The picture was not saved: {e}"))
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
    let status = open.status()?;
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
