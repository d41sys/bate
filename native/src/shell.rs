//! What the window asks of the machine it runs on, apart from drawing: notifications and the Dock's
//! badge (`notify`), the shortcut that opens Quick Ask (`quick_ask`), and Dictation. Each is a
//! trait with an inert default and the system's own in `window::main`, so that a picture or a test
//! never speaks to the real machine, and a test puts a recording one in its place.

use crate::app::App;
use crate::controls::{self, words};
use crate::first_run;
use crate::notify::{self, Notifier, Quiet};
use crate::quick_ask::Hold;
use crate::resource::Resource;
use crate::tokens::*;
use serde::Deserialize;
use serde_json::json;
use weft::{Act, El, Role, col};

type V = El<App>;

/// The key of the Dictate button.
pub const DICTATE: &str = "dictate";
/// What the service says of macOS refusing it the Keychain (`get_keychain`), kept for the chat.
const KEYCHAIN: &str = "shell:keychain";
/// The key of "Ask again".
const ASK_KEYCHAIN: &str = "shell:keychain:ask";

/// What the person's Dictation does for the box: the system's own (the page's `Dictate` button
/// asks the system to start it, as the Edit menu's item does).
pub trait Dictation {
    /// Starts Dictation, for the box that has the focus. `Err` is the words to show when it cannot.
    fn start(&self) -> Result<(), String>;
}

/// Does nothing, and says it could not: a window nobody sits at.
pub struct NoDictation;

impl Dictation for NoDictation {
    fn start(&self) -> Result<(), String> {
        Err(UNAVAILABLE.to_owned())
    }
}

/// What the window says when Dictation cannot start.
pub const UNAVAILABLE: &str =
    "Dictation is not available here: turn it on in System Settings, Keyboard";

/// Counts the starts it is asked for, and fails as the system does when it is off. Clones share
/// what they count.
#[derive(Clone, Default)]
pub struct RecordedDictation {
    started: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    off: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl RecordedDictation {
    /// How many times Dictation was started.
    pub fn started(&self) -> usize {
        self.started.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Dictation is turned off in System Settings.
    pub fn turn_off(&self) {
        self.off.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

impl Dictation for RecordedDictation {
    fn start(&self) -> Result<(), String> {
        if self.off.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(UNAVAILABLE.to_owned());
        }
        self.started
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }
}

/// The Mac's Dictation: the action the Edit menu's "Start Dictation…" sends along the responder
/// chain, to whichever view has the focus. No view answers it when Dictation is off.
#[cfg(target_os = "macos")]
pub struct SystemDictation;

#[cfg(target_os = "macos")]
impl Dictation for SystemDictation {
    fn start(&self) -> Result<(), String> {
        use objc2::{MainThreadMarker, sel};
        use objc2_app_kit::NSApplication;
        let main = MainThreadMarker::new().ok_or_else(|| UNAVAILABLE.to_owned())?;
        let app = NSApplication::sharedApplication(main);
        // SAFETY: the selector is a plain action with a sender; no view that does not know it is
        // called with it.
        let answered = unsafe { app.sendAction_to_from(sel!(startDictation:), None, None) };
        if answered {
            Ok(())
        } else {
            Err(UNAVAILABLE.to_owned())
        }
    }
}

/// Why the window shows nothing of a service that is there: what every window of the app says.
pub const OTHER_BUILD: &str =
    "This window and the Bate service are from different builds, so they cannot connect.";

/// Where this window is with starting the service.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Start {
    #[default]
    Idle,
    /// With the app: one of another build that still runs makes way, and is not told of meanwhile.
    Launching,
    /// The person asked for this app's own.
    Restarting,
    /// It was restarted, and has not taken this window yet.
    Restarted,
}

/// What the window keeps of its machine.
pub struct Shell {
    /// This window has the keys, and Bate is in front: the person sits at it.
    pub focused: bool,
    pub notifier: Box<dyn Notifier>,
    pub notices: notify::Page,
    pub quick: Hold,
    /// The key that listens while it is held.
    pub talk: crate::settings_voice::Key,
    /// Dictation into any app.
    pub anywhere: crate::dictate::Anywhere,
    /// What the other windows were last told of the two keys.
    pub keys_told: [crate::settings_voice::Shown; 2],
    pub dictation: Box<dyn Dictation>,
    pub first_run: first_run::Page,
    pub claude: crate::claude_key::Page,
    pub claude_plan: crate::claude_plan::Page,
    /// The bots whose chosen model went with the model provider it belonged to, until the person
    /// puts the line away.
    pub models_reset: Vec<String>,
    /// The window follows the machine: the service is asked what it needs for it (see [`start`]).
    pub active: bool,
    /// Why Dictation did not start, said over the box until it is asked for again.
    pub dictation_error: Option<String>,
    /// What starting the service with the app said that the person must read (macOS wants an
    /// approval, or it could not start), shown while the service is not there.
    pub service_note: Option<String>,
    pub start: Start,
    /// The app this program is in, whose service it can restart.
    pub bundle: Option<std::path::PathBuf>,
}

impl Default for Shell {
    fn default() -> Shell {
        Shell {
            focused: false,
            notifier: Box::new(Quiet),
            notices: notify::Page::default(),
            quick: Hold::default(),
            talk: crate::settings_voice::Key::default(),
            anywhere: crate::dictate::Anywhere::default(),
            keys_told: Default::default(),
            dictation: Box::new(NoDictation),
            first_run: first_run::Page::default(),
            claude: crate::claude_key::Page::default(),
            claude_plan: crate::claude_plan::Page::default(),
            models_reset: Vec::new(),
            active: false,
            dictation_error: None,
            service_note: None,
            start: Start::Idle,
            bundle: proto::paths::bundle(),
        }
    }
}

/// The window is the one the person sits at: it asks the service for what the machine side needs
/// (the shortcut, whether a model can be reached, what is waiting for the person), and a click on a
/// notification reaches it through its `Proxy`. Not for a window nobody sits at, which asks for
/// none of it, nor for a panel.
pub fn start(app: &mut App) {
    app.shell.active = true;
    crate::quick_ask::start(app);
    first_run::start(app);
    app.watch(Resource::new(
        KEYCHAIN,
        "get_keychain",
        json!({}),
        &["keychain_changed"],
    ));
    app.watch(Resource::new(
        notify::POLICY,
        "get_notifications",
        json!({}),
        &["notifications_changed"],
    ));
    let Some(proxy) = app.proxy().cloned() else {
        return;
    };
    let front = proxy.clone();
    app.shell
        .notifier
        .watch_front(std::sync::Arc::new(move |front_now| {
            front.send(move |app: &mut App, _| {
                app.shell.talk.front = front_now;
                crate::settings_voice::sync(app);
                if front_now {
                    app.tell_windows(|app, _| crate::coming_up::came_back(app));
                } else {
                    app.tell_windows(|app, _| app.talk_lost());
                }
            });
        }));
    let away = proxy.clone();
    app.shell.notifier.watch_away(std::sync::Arc::new(move || {
        away.send(|app: &mut App, _| {
            app.shell.anywhere.away();
            app.tell_windows(|app, _| crate::talk_back::shut(app));
        });
    }));
    app.shell.talk.front = app.shell.notifier.frontmost();
    crate::settings_voice::sync(app);
    app.shell.notifier.listen(std::sync::Arc::new(move |click| {
        proxy.send(move |app: &mut App, act| notify::clicked(app, act, click));
    }));
}

/// The program started from `Bate.app` asks its `appd` to register itself as the app's login item,
/// as the web-view window does (`service`), and the window shows what that said while the service is
/// not there. `bundle` is the app to ask: none takes the one this program is in, if it is in one
/// and has no data folder of its own.
pub fn launch_service(app: &mut App, bundle: Option<std::path::PathBuf>) {
    if let Some(bundle) = bundle.or_else(crate::service::bundle) {
        start_service(app, bundle, "launch", Start::Launching, Start::Idle);
    }
}

/// The person wants this app's own service in the place of the one that refuses the window.
pub fn restart_service(app: &mut App) {
    if let Some(bundle) = app.shell.bundle.clone() {
        start_service(app, bundle, "restart", Start::Restarting, Start::Restarted);
    }
}

/// Runs `appd <command>` of `bundle`: the window is at `during` until it is over, then at `after`,
/// or at rest with a note when that says something the person must read.
fn start_service(
    app: &mut App,
    bundle: std::path::PathBuf,
    command: &'static str,
    during: Start,
    after: Start,
) {
    let Some(proxy) = app.proxy().cloned() else {
        return;
    };
    app.shell.start = during;
    app.shell.service_note = None;
    crate::service::start(bundle, command, move |note| {
        proxy.send(move |app: &mut App, _| {
            app.shell.start = if note.is_none() { after } else { Start::Idle };
            app.shell.service_note = note;
            // It may have taken this window before the command was over.
            follow_service(app);
            app.bridge().retry();
        });
    });
}

/// After the bridge woke the window: a service that refuses it answers nothing it may ask, and one
/// that has taken it leaves nothing to say of its start.
pub fn follow_service(app: &mut App) {
    if app.bridge().refused() {
        app.state.connection = crate::state::Connection::Connecting;
    } else if app.connected() && app.shell.start == Start::Restarted {
        app.shell.start = Start::Idle;
    }
}

/// The system's own notifications, Dock badge, shortcut and Dictation, and where the person's
/// things are kept (`home`), for the window that is the program's.
pub fn install_system(app: &mut App, home: std::path::PathBuf) {
    #[cfg(target_os = "macos")]
    {
        app.shell.notifier = Box::new(notify::Dock);
        app.shell.dictation = Box::new(SystemDictation);
        app.set_voice_backend(std::sync::Arc::new(crate::voice::MacVoiceBackend::default()));
        app.shell
            .quick
            .set_keys(Box::new(crate::quick_ask::SystemKeys));
        crate::coming_up::install_system(app);
    }
    let recorder = (std::env::current_exe().ok())
        .and_then(|exe| crate::meeting::Helper::beside(&exe))
        .map(|helper| std::sync::Arc::new(helper) as _);
    crate::meeting::install(app, recorder, &home);
    app.shell.quick.keep_in(home.clone());
    app.shell.talk.keep_in(home.clone());
    app.shell.anywhere.key.keep_in(home.clone());
    app.shell.first_run.keep_in(home.clone());
    crate::bot_lists::keep_in(app, home);
}

/// A line from the service, before the state takes it in.
pub fn observe(app: &mut App, line: &str) {
    if app.shell.active && app.panel.is_none() {
        notify::observe(app, line);
        first_run::observe(app, line);
        observe_reset(app, line);
    }
}

/// After the lines that came: what the machine side follows.
pub fn after_lines(app: &mut App, act: &mut Act) {
    if app.panel.is_some() {
        crate::quick_ask::after_lines(app, act);
    } else if app.shell.active {
        notify::after_lines(app, act);
        crate::quick_ask::after_lines(app, act);
        crate::dictate::follow(app, act);
        first_run::after_lines(app);
        crate::claude_plan::after_lines(app);
    }
    // Set up on the card or in Settings.
    if app.panel.is_none() {
        crate::claude_key::after_lines(app, act);
    }
}

/// The service says which bots lost the model chosen for them (`models_reset`).
fn observe_reset(app: &mut App, line: &str) {
    if !line.contains("models_reset") {
        return;
    }
    let Ok(frame) = serde_json::from_str::<serde_json::Value>(line) else {
        return;
    };
    if frame["type"] != "models_reset" {
        return;
    }
    // Every bot not yet put away, so it takes the place of what was said before.
    let names = frame["bots"].as_array().into_iter().flatten();
    app.shell.models_reset = names
        .filter_map(|n| n.as_str())
        .map(str::to_owned)
        .collect();
}

/// One line, over the box and in Settings: which bots no longer use the model chosen for them.
pub fn models_notice(app: &App, k: &Tokens) -> Option<V> {
    let (last, others) = app.shell.models_reset.split_last()?;
    let who = if others.is_empty() {
        format!("{last} no longer uses")
    } else {
        format!("{} and {last} no longer use", others.join(", "))
    };
    let says = format!(
        "{who} the model chosen before: it belonged to a model provider that is no longer used."
    );
    let ok = controls::small(k, "models-reset-ok".to_owned(), "OK", "OK", false).on_press(
        |app: &mut App| {
            app.shell.models_reset.clear();
            app.run("models-reset-seen", "models_reset_seen", json!({}), &[]);
        },
    );
    Some(notice(k, "models-reset", &says, ok))
}

/// The Dictate button: the box has the focus, and the system's Dictation starts for it. When it
/// cannot, the words say where to turn it on.
pub fn dictate(app: &mut App) {
    app.shell.dictation_error = app.shell.dictation.start().err();
}

/// `.error` over the box: why Dictation did not start.
pub fn dictation_error(app: &App, k: &Tokens) -> Option<V> {
    let why = app.shell.dictation_error.as_deref()?;
    Some(
        words(why, SIZE_UI, LEADING, k.danger)
            .key("dictation-error")
            .role(Role::Alert)
            .pad_xy(0.0, SPACE_1),
    )
}

/// What the service says of the Keychain.
#[derive(Deserialize)]
struct Keychain {
    refused: bool,
}

/// `KeychainNotice`: one quiet line over the box, only while macOS has refused the service its
/// secrets: the service asks again when told to, not by itself.
pub fn keychain_notice(app: &App, k: &Tokens) -> Option<V> {
    if !app.state.pages.value::<Keychain>(KEYCHAIN)?.refused {
        return None;
    }
    let ask = controls::small(
        k,
        "keychain-ask".to_owned(),
        "Ask again",
        "Ask again",
        false,
    )
    .on_press(|app: &mut App| {
        app.run(ASK_KEYCHAIN, "ask_keychain", json!({}), &[KEYCHAIN]);
    });
    Some(notice(
        k,
        "keychain-notice",
        "Bate asks macOS again only when you say so.",
        ask,
    ))
}

/// A line over the message box: the look of the chat's other banners.
fn notice(k: &Tokens, key: &str, says: &str, button: V) -> V {
    col()
        .key(key.to_owned())
        .role(Role::Status)
        .shrink(0.0)
        .pad_xy(0.0, SPACE_1)
        .child(controls::banner(k, says, false).child(button))
}
