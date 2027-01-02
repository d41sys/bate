//! What the window holds between two frames: the state the service's lines make, the connection,
//! and what only this window knows (what is typed, what is folded open, what is pointed at).
//!
//! Lines from the service reach the state in [`App::take_in`], which the window runs when the
//! bridge's thread has a line for it (`window::prepare` joins the two through weft's `Proxy`): a
//! window that nothing is sent to draws no frame.

use crate::attach;
use crate::bridge::Bridge;
use crate::chat::{self, Interrupted, Item, Shown};
use crate::conversations::Conversation;
use crate::forms::Forms;
use crate::models;
use crate::nav;
use crate::resource::Resource;
use crate::state::{Bot, Change, Connection, ExportOptions, State};
use crate::system::{SystemVoice, Voice};
use crate::times::{Calendar, Fixed};
use crate::zone::Zone;
use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use weft::{Act, DropEvent, DropPhase, FileChoice, KeyEvent, OpenOptions, Proxy, WindowId};
use weft_md::Markdown;

/// How long typing in the message box pauses before the draft is saved, in seconds.
const DRAFT_PAUSE: f32 = 0.45;
/// The key of the message box.
pub const COMPOSER: &str = "composer";
/// The key of the box the message box is in: its ring is stronger while the focus is in it.
pub const BOX: &str = "box";
/// The key of the conversation's scroller.
pub const LOG: &str = "log";
/// The key of the button that stops a turn.
pub const STOP: &str = "stop";
/// The key of the button that sends the message.
pub const SEND: &str = "send";
/// The key of the button that attaches files.
pub const ATTACH: &str = "attach";
/// What the panel that picks files to attach is asked for (`file_chosen` takes its answer).
pub const ATTACH_PANEL: &str = "attach";
/// What the panel that picks a recording for notes is asked for.
pub const RECORDING_PANEL: &str = "recording";
/// What a bot is asked for with a recording: the person can change it before it goes.
pub const NOTES_REQUEST: &str = "Listen to this recording and write the notes of the meeting: a short summary, the decisions, the action items with who does each and by when, and the open questions. Give the time in the recording for each decision and action item.";
/// What Continue says to a bot whose turn was interrupted.
const GO_ON: &str = "Continue. You were interrupted: look first at what you have already done, and do not repeat an action that may have been done.";
/// The key of the model chip's search box.
pub const MODEL_SEARCH: &str = "model-search";
/// The key of the box in which a conversation is renamed.
pub const RENAME: &str = "rename";

/// The longest text of a call's arguments or output that is drawn: a bot's output is data, and a
/// megabyte of it must not become a megabyte of laid-out text.
pub const SHOWN_CHARS: usize = 20_000;

/// What the sheet shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    /// The open bot's conversation.
    Chat,
    /// The app's Settings.
    Settings,
    /// The open bot's Settings.
    BotSettings,
    /// Connectors, Skills and Workplaces: what a bot can be given.
    Addons,
    /// The page for making a bot (⌘N).
    NewBot,
    /// The projects, and the dialog for a new one.
    Projects,
    /// The open bot's Routines.
    Routines,
    /// The open bot's notes (and its project's).
    Memory,
    /// What the open bot made or changed.
    Files,
    /// The open bot's Channels.
    Channels,
    /// The open project's Room.
    Room,
    /// The open project's Bots.
    ProjectBots,
    /// The open project's Surfaces.
    Surfaces,
    /// The open project's notes.
    ProjectMemory,
    /// The open project's Settings.
    ProjectSettings,
    /// The day at a glance: the first screen when bots exist.
    Today,
    /// What all bots used and cost.
    Usage,
    /// The replies the person keeps.
    Kept,
    /// When every routine runs in the next days.
    Week,
    /// One question to several bots.
    Several,
}

impl Screen {
    /// What the keys of what this screen asks for and what is typed in it start with (the
    /// resources of `State::watch`, the fields of `Forms`).
    pub fn prefix(self) -> Option<&'static str> {
        match self {
            // A question that is half written waits for the person.
            Screen::Chat | Screen::Several => None,
            Screen::Today => Some("today:"),
            Screen::Usage => Some("usage:"),
            Screen::Kept => Some("kept:"),
            Screen::Week => Some("week:"),
            Screen::Settings => Some("settings:"),
            Screen::BotSettings => Some("bot:"),
            Screen::Addons => Some("addons:"),
            Screen::NewBot => Some("newbot:"),
            Screen::Projects => Some("projects:"),
            Screen::Routines => Some("routines:"),
            Screen::Memory | Screen::ProjectMemory => Some("memory:"),
            Screen::Files => Some("files:"),
            Screen::Channels => Some("channels:"),
            Screen::Room => Some("room:"),
            Screen::ProjectBots => Some("pbots:"),
            Screen::Surfaces => Some("surfaces:"),
            Screen::ProjectSettings => Some("psettings:"),
        }
    }

    /// The open bot's chat, alone or with one of the bot's pages in the panel beside it.
    pub fn of_bot(self) -> bool {
        matches!(
            self,
            Screen::Chat
                | Screen::Routines
                | Screen::Memory
                | Screen::Files
                | Screen::Channels
                | Screen::BotSettings
        )
    }

    /// A page of a bot or a project that is shown in the panel beside the conversation.
    pub fn in_panel(self) -> bool {
        self != self.conversation()
    }

    /// What the sheet shows on this screen: the chat of a page of a bot, the Room of one of a
    /// project, and any other screen itself.
    pub fn conversation(self) -> Screen {
        if self.of_bot() {
            Screen::Chat
        } else if self.of_project() {
            Screen::Room
        } else {
            self
        }
    }

    /// The open project's Room, alone or with one of the project's pages in the panel beside it.
    pub fn of_project(self) -> bool {
        matches!(
            self,
            Screen::Room
                | Screen::ProjectBots
                | Screen::Surfaces
                | Screen::ProjectMemory
                | Screen::ProjectSettings
        )
    }
}

/// The list or menu that is open; only one is at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Popover {
    /// The conversations of the open bot, with what can be done to them.
    Conversations,
    /// The open bot's model and thinking effort.
    Model,
    /// The pages of the screen shown, from its title.
    /// Read-only context window breakdown (`context_report`).
    Context,
    /// Export options (`format`, `includeTools`, `includeThinking`).
    Export,
    /// The parts of a bot's settings, to go to one.
    Parts,
}

/// A secret as it is typed into a card, and whether the card shows it.
#[derive(Default)]
pub struct Typed {
    pub value: String,
    pub shown: bool,
}

/// What is shown: the screen, and whose.
pub type Place = (Screen, Option<String>, Option<String>, Option<String>);

/// What was in the message box of a conversation when it was left.
struct Left {
    bot: String,
    conversation: Option<String>,
    /// The draft it was written from.
    draft: String,
    text: String,
}

/// What one window holds.
pub struct App {
    pub state: State,
    bridge: Bridge,
    pub zone: Zone,
    /// Now, in Unix milliseconds, as the times of the conversation are said against.
    pub now: i64,
    /// `now` follows the system's clock (a window), or stays as it was given (a picture).
    follow_clock: bool,
    /// What the conversation shows, folded: runs of calls are one row. Made again when `state`'s
    /// items change.
    pub shown: Vec<Shown>,
    /// The messages that are the first of their day: they say the day too.
    pub days: BTreeSet<i64>,
    made_from: (u64, u64),
    /// The Markdown of the replies that were drawn lately: one that streams adds to what is there.
    pub markdown: RefCell<Replies>,
    /// Runs and calls the person opened or folded, by the id of their first entry.
    pub runs: HashMap<i64, bool>,
    pub calls: HashMap<i64, bool>,
    /// Long messages the person opened.
    pub whole: HashMap<i64, bool>,
    /// The details of calls, by their blocks' keys, that are shown whole.
    pub unfolded: HashSet<String>,
    /// The person shut the list of helpers at work over the message box.
    pub helpers_shut: bool,
    /// The narrow window's sidebar drawer is open. Only its button opens it; going anywhere,
    /// pressing what is shown already and widening the window shut it.
    pub drawer: bool,
    /// What is typed in the message box.
    pub text: String,
    /// When true, the next prompt is sent with `"mode": "plan"` (read-only planning turn).
    pub plan_mode: bool,
    /// When true, `rewind` sends `"keepLesson": true` to preserve a summary of the discarded branch.
    pub rewind_keep_lesson: bool,
    /// Options chosen in the Export popover (`format`, `includeTools`, `includeThinking`).
    pub export_options: ExportOptions,
    pub several: crate::several::Form,
    /// What the service has as the draft of the open conversation, as far as the box knows. Whatever
    /// else is in the box, however it came there, is unsaved: no draft that is read replaces it.
    saved: String,
    /// The service dropped the draft `saved` with a message it took, and the box holds it still: it
    /// is saved again when the conversation is left, but a newer draft replaces it.
    dropped: bool,
    /// The conversation `saved` is the draft of, once that is known.
    saved_in: Option<String>,
    /// The conversation was opened and its draft is not read yet: nothing is saved over it.
    unread: bool,
    /// What was in the box of conversations that were left and could not be saved as their draft:
    /// it is in the box again when its conversation is.
    left: Vec<Left>,
    /// A new conversation is asked for and not made yet: what is in the box is for that one, and
    /// not for the one that is still open.
    anew: bool,
    /// Last `state.draft_synced` generation applied to `self.text`.
    draft_seen_sync: u64,
    /// What the box held before the message in `editing` was put in it.
    aside: String,
    /// Last `(bot, conversation, revision)` for which `mark_seen` was sent.
    seen_sent: Option<(String, String, u64)>,
    nonce_prefix: String,
    sent: u64,
    was_loaded: bool,
    /// The conversation was shown just now: its scroller goes to its end.
    pub to_end: bool,
    /// What the sheet shows.
    pub screen: Screen,
    /// The window has yet to show its first screen: Today, once the bots are known.
    pub(crate) land: bool,
    /// The local day Today asked about.
    pub today: crate::today::Page,
    pub usage: crate::usage::Page,
    pub kept: crate::kept::Page,
    /// The next events of the calendars of this Mac, on Today.
    pub coming_up: crate::coming_up::Page,
    /// The new bot the service is making.
    pub making: Option<crate::newbot::Making>,
    /// The Brief actions whose editor is open.
    pub brief_editors: crate::brief::Editors,
    /// The Brief card of Today whose Start Study is open.
    pub study: Option<crate::study::Open>,
    /// The nonce of the message being edited: sending replaces it and what followed.
    pub editing: Option<String>,
    /// The secrets being typed into cards, by the id of the question. Not kept past the answer.
    pub secrets: HashMap<String, Typed>,
    /// The list that is open, if one is.
    pub popover: Option<Popover>,
    /// The bot whose row in the sidebar the pointer is on.
    pub pointed: Option<String>,
    /// Where the bots whose conversations the sidebar lists are kept (`bot_lists`).
    pub lists_home: Option<PathBuf>,
    /// What is typed in the model list's search box.
    pub model_query: String,
    /// The conversations list shows the archived ones too.
    pub archived: bool,
    /// The conversation being renamed, and the name so far.
    pub renaming: Option<(String, String)>,
    /// The conversation whose actions are shown in the list.
    pub acting: Option<String>,
    /// The reply being read aloud, by the id of its message.
    pub reading: Option<i64>,
    /// What is typed into the fields of the screens of settings and add-ons, and what is opened.
    pub forms: Forms,
    pub settings: crate::settings::Page,
    pub bot_settings: crate::bot_settings::Page,
    pub addons: crate::addons::Page,
    pub connectors: crate::connectors::Page,
    pub skills: crate::skills::Page,
    pub skill_draft: crate::skill_draft::Draft,
    pub workplaces: crate::workplaces::Page,
    pub plugins: crate::plugins::Page,
    pub changes: crate::changes::Page,
    pub turn_files: crate::turn_files::Page,
    pub files: crate::files::Page,
    /// The meeting that is recorded, and the recordings that wait to be used.
    pub meeting: crate::meeting::Page,
    pub filmstrip: crate::filmstrip::Page,
    pub call_pictures: crate::call_pictures::Pictures,
    pub tables: crate::table_view::Page,
    /// The list a `/` in the message box calls up.
    pub slash: crate::slash::Page,
    /// The list an `@` in the message box calls up.
    pub at_files: crate::at_files::Page,
    /// What goes on now, as it is said.
    pub names: crate::steady::Names,
    pub projects: crate::projects::Page,
    /// The panel of a bot's or a project's pages.
    pub side: crate::panel::Panel,
    /// The rooms of chosen bots, and the dialog that makes one.
    pub rooms: crate::rooms::Page,
    /// The conversation the person is asked about before it is deleted.
    pub deleting: Option<crate::conversation_delete::Asked>,
    pub talk: crate::talk::Page,
    pub later: crate::later::Page,
    pub routines: crate::routines::Page,
    pub jobs: crate::jobs::Page,
    pub memory: crate::memory::Page,
    pub channels: crate::channels::Page,
    pub mail: crate::mail::Page,
    /// Files are being dragged over the chat (`.chat.dropping`).
    pub dropping: bool,
    /// The project whose pages are shown (`Screen::of_project`): its id.
    pub project: Option<String>,
    /// The command palette, the menu of a bot's row and the windows this one opened.
    pub palette: crate::palette::Page,
    /// What the window asks of the machine: notifications, the Dock's badge, the shortcut of Quick
    /// Ask, Dictation, and the first run.
    pub shell: crate::shell::Shell,
    /// This window is Quick Ask's panel: what only it keeps.
    pub panel: Option<crate::quick_ask::Panel>,
    /// Version pair (`"{win}\0{svc}"`) whose mismatch banner the person dismissed.
    pub dismissed_version: Option<String>,
    /// The id of this window when it is one the person opened beside the first (`new_window`);
    /// `None` for the first window. What a chord of the window does to bring "the window" forward
    /// is this window, not the first.
    pub window: Option<WindowId>,
    voice: Box<dyn Voice>,
    voice_ptt: crate::voice::VoiceController,
    /// When the talk key went down, on the clock of its events, while it is held.
    talk_down: Option<u64>,
    pub talk_back: crate::talk_back::TalkBack,
    proxy: OnceCell<Proxy<App>>,
    /// The way in to every window like this one, itself too.
    windows: Arc<Mutex<Vec<Proxy<App>>>>,
}

/// The rule of `App::maybe_mark_seen`: `mark_seen` goes once per `(bot, conversation, revision)`,
/// only while the window has the focus and the conversation is on screen. `open` is the open
/// conversation with the state's revision; `last_sent` is what was last sent.
pub fn should_mark_seen(
    in_sight: bool,
    loaded: bool,
    focused: bool,
    open: Option<(&str, &str, u64)>,
    last_sent: Option<&(String, String, u64)>,
) -> bool {
    if !in_sight || !loaded || !focused {
        return false;
    }
    let Some((bot, conversation, revision)) = open else {
        return false;
    };
    !last_sent.is_some_and(|(b, c, r)| b == bot && c == conversation && *r == revision)
}

fn tell(
    windows: &Mutex<Vec<Proxy<App>>>,
    what: impl Fn(&mut App, &mut Act) + Clone + Send + 'static,
) {
    let windows = windows.lock().unwrap_or_else(PoisonError::into_inner);
    for window in windows.iter() {
        window.send(what.clone());
    }
}

/// The words of two messages in one box.
pub(crate) fn one_after_other(first: &str, then: &str) -> String {
    let between = if first.is_empty() || then.is_empty() {
        ""
    } else {
        "\n\n"
    };
    format!("{first}{between}{then}")
}

impl App {
    /// What is shown now.
    pub fn place(&self) -> Place {
        let open = self.state.open.as_ref();
        (
            self.screen,
            open.map(|o| o.bot.clone()),
            open.and_then(|o| o.conversation.clone()),
            self.project.clone(),
        )
    }

    /// `want` is a bot to open as soon as the service answers; `now` is the moment the times are
    /// said against, or `None` to follow the system's clock.
    pub fn new(bridge: Bridge, zone: Zone, now: Option<i64>, want: Option<&str>) -> App {
        let started = system_ms();
        let mut app = App {
            state: State::new(),
            bridge,
            zone,
            now: now.unwrap_or(started),
            follow_clock: now.is_none(),
            shown: Vec::new(),
            days: BTreeSet::new(),
            made_from: (u64::MAX, u64::MAX),
            markdown: RefCell::new(Replies::default()),
            runs: HashMap::new(),
            calls: HashMap::new(),
            whole: HashMap::new(),
            unfolded: HashSet::new(),
            helpers_shut: false,
            drawer: false,
            text: String::new(),
            plan_mode: false,
            rewind_keep_lesson: false,
            export_options: ExportOptions::default(),
            several: Default::default(),
            saved: String::new(),
            dropped: false,
            saved_in: None,
            unread: false,
            left: Vec::new(),
            anew: false,
            draft_seen_sync: 0,
            aside: String::new(),
            seen_sent: None,
            nonce_prefix: format!("w{}-{started:x}", std::process::id()),
            sent: 0,
            was_loaded: false,
            to_end: false,
            screen: Screen::Chat,
            land: want.is_none(),
            today: Default::default(),
            usage: Default::default(),
            kept: Default::default(),
            coming_up: Default::default(),
            making: None,
            brief_editors: Default::default(),
            study: None,
            editing: None,
            secrets: HashMap::new(),
            popover: None,
            pointed: None,
            lists_home: None,
            model_query: String::new(),
            archived: false,
            renaming: None,
            acting: None,
            reading: None,
            forms: Forms::default(),
            settings: Default::default(),
            bot_settings: Default::default(),
            addons: Default::default(),
            connectors: Default::default(),
            skills: Default::default(),
            skill_draft: Default::default(),
            workplaces: Default::default(),
            plugins: Default::default(),
            changes: Default::default(),
            turn_files: Default::default(),
            files: Default::default(),
            meeting: Default::default(),
            filmstrip: Default::default(),
            call_pictures: Default::default(),
            tables: Default::default(),
            slash: Default::default(),
            at_files: Default::default(),
            names: Default::default(),
            projects: Default::default(),
            side: Default::default(),
            rooms: Default::default(),
            deleting: None,
            talk: Default::default(),
            later: Default::default(),
            routines: Default::default(),
            jobs: Default::default(),
            memory: Default::default(),
            channels: Default::default(),
            mail: Default::default(),
            dropping: false,
            project: None,
            palette: Default::default(),
            shell: Default::default(),
            panel: None,
            dismissed_version: None,
            window: None,
            voice: Box::new(SystemVoice::default()),
            voice_ptt: crate::voice::VoiceController::default(),
            talk_down: None,
            talk_back: Default::default(),
            proxy: OnceCell::new(),
            windows: Arc::default(),
        };
        if let Some(bot) = want {
            app.open(bot);
        }
        app
    }

    /// A window of the same kind as this one, to show beside it: its own connection to the same
    /// service and its own state, and nothing open. A picture or a test (its clock is fixed) is
    /// as silent as this one.
    pub fn sibling(&self) -> App {
        let now = (!self.follow_clock).then_some(self.now);
        let mut app = App::new(
            Bridge::start(self.bridge.socket().to_path_buf()),
            self.zone,
            now,
            None,
        );
        if !self.follow_clock {
            app.voice = Box::new(crate::system::Quiet);
        } else if let Some(backend) = self.voice_ptt.backend() {
            app.voice_ptt.set_backend(backend);
        }
        app.settings.look = self.settings.look;
        if let Some(viewer) = self.projects.pane.viewer() {
            app.projects.pane.view_with(viewer);
        }
        app.windows = self.windows.clone();
        app.coming_up.share(&self.coming_up);
        app.shell.talk.show(self.shell.talk.shown());
        app.shell.anywhere.key.show(self.shell.anywhere.key.shown());
        app.meeting.shared = self.meeting.shared.clone();
        app
    }

    /// Brings this window in front of the others, whatever hides it: another of the app's windows,
    /// another program's, the Dock. The first window is opened again when it was closed with the
    /// app running on; another window that was closed cannot be asked for, and is not.
    pub fn show(&self, act: &mut Act) {
        match self.window {
            Some(id) => act.bring_window_forward(id),
            None => act.show_main_window(),
        }
    }

    pub fn bridge(&self) -> &Bridge {
        &self.bridge
    }

    /// Notice text and dismissal key when the window and service report different versions
    /// and the person has not dismissed this pair yet.
    pub fn version_notice(&self) -> Option<(String, String)> {
        let (win, svc) = self.state.version_mismatch()?;
        let key = format!("{win}\0{svc}");
        if self.dismissed_version.as_deref() == Some(key.as_str()) {
            return None;
        }
        Some((crate::state::mismatch_message(win, svc), key))
    }

    /// The way in for other threads: what a file read, a voice or a panel has to say comes
    /// through it. Set once, when the window is made ready.
    pub fn set_proxy(&self, proxy: Proxy<App>) {
        let _ = self.proxy.set(proxy);
    }

    /// This window hears from now on what [`App::tell_windows`] says.
    pub fn join_windows(&self, proxy: Proxy<App>) {
        self.windows
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(proxy);
    }

    /// Does `what` in the first window, which alone has the system's keys: now when this is it.
    pub fn in_first(&mut self, what: impl Fn(&mut App) + Clone + Send + 'static) {
        if self.shell.active {
            what(self);
        } else {
            self.tell_windows(move |app, _| {
                if app.shell.active {
                    what(app);
                }
            });
        }
    }

    /// The window the app began with, which opens again when it was closed.
    pub fn first_window(&self) -> Option<Proxy<App>> {
        let windows = self.windows.lock().unwrap_or_else(PoisonError::into_inner);
        windows.first().cloned()
    }

    /// Does `what` in every window that joined, each on its own turn.
    pub fn tell_windows(&self, what: impl Fn(&mut App, &mut Act) + Clone + Send + 'static) {
        tell(&self.windows, what);
    }

    /// [`App::tell_windows`] for another thread, whichever windows are there by then.
    pub fn windows_teller<F>(&self) -> impl Fn(F) + Send + Sync + 'static
    where
        F: Fn(&mut App, &mut Act) + Clone + Send + 'static,
    {
        let windows = self.windows.clone();
        move |what| tell(&windows, what)
    }

    /// The way in for other threads, once the window is made ready.
    pub fn proxy(&self) -> Option<&Proxy<App>> {
        self.proxy.get()
    }

    /// A voice other than the system's.
    pub fn set_voice(&mut self, voice: Box<dyn Voice>) {
        self.voice = voice;
    }

    /// Configures the local click-to-dictate voice capture and transcription backend.
    pub fn set_voice_backend(&mut self, backend: std::sync::Arc<dyn crate::voice::VoiceBackend>) {
        self.voice_ptt.set_backend(backend);
    }

    /// Whether the window records and transcribes by itself (else the system's Dictation).
    pub fn has_voice_backend(&self) -> bool {
        self.voice_ptt.has_backend()
    }

    /// The recognizer, for dictation into another app.
    pub fn voice_backend(&self) -> Option<std::sync::Arc<dyn crate::voice::VoiceBackend>> {
        self.voice_ptt.backend()
    }

    /// The words heard so far while listening, shown dimmed until the final text comes.
    pub fn voice_partial(&self) -> &str {
        self.voice_ptt.partial()
    }

    /// Current state of the click-to-dictate voice controller.
    pub fn voice_state(&self) -> &crate::voice::VoiceState {
        self.voice_ptt.state()
    }

    /// Current window clock in Unix milliseconds: live system time when following the clock,
    /// or the fixed clock for tests and snapshots.
    pub fn now_ms(&self) -> i64 {
        if self.follow_clock {
            system_ms()
        } else {
            self.now
        }
    }

    /// Takes in every line that has come, and scrolls the conversation to its end if it was just
    /// shown.
    pub fn take_in(&mut self, act: &mut Act) {
        if self.follow_clock {
            self.now = system_ms();
        }
        while let Some(line) = self.bridge.try_recv() {
            crate::shell::observe(self, &line);
            let requests = self.state.line(&line);
            self.send_all(requests);
        }
        crate::shell::follow_service(self);
        crate::shell::after_lines(self, act);
        crate::brief::after_lines(self);
        crate::study::after_lines(self);
        crate::today::after_lines(self);
        crate::usage::after_lines(self);
        self.land();
        crate::settings::after_lines(self);
        crate::addons::after_lines(self);
        crate::skill_draft::took_in(self, act);
        crate::projects::after_lines(self);
        crate::later::follow(self);
        crate::routines::sync(self);
        crate::jobs::sync(self);
        crate::memory::sync(self);
        crate::channels::sync(self);
        self.refold();
        // The rows it asks for are those of the conversation as it now stands.
        crate::mail::follow(self);
        crate::turn_files::follow(self);
        crate::meeting::follow(self);
        crate::talk_back::follow(self, act);
        if self.screen == Screen::Files {
            crate::files::sync(self);
        }
        if self.screen == Screen::BotSettings {
            crate::bot_settings::sync(self);
        }
        if self.screen == Screen::ProjectSettings {
            crate::project_settings::sync(self);
        }
        crate::changes::after(self);
        crate::filmstrip::after_lines(self);
        crate::call_pictures::after_lines(self);
        crate::steady::follow(self, act);
        crate::palette::after_lines(self);
        crate::newbot::after(self);
        crate::conversation_delete::follow(self);
        if let Some((bot, current)) = self.state.gone.take()
            && self.state.open.as_ref().is_some_and(|o| o.bot == bot)
        {
            // What was being written there goes with it: nothing is left to save it to.
            self.editing = None;
            self.saved.clone_from(&self.text);
            self.dropped = false;
            self.switch(&bot, &current);
        }
        // The open bot was deleted. While something is asked it may be one just made, which the
        // list does not have yet.
        if self.panel.is_none()
            && self.state.listed
            && self.state.idle()
            && self.state.open.is_some()
            && self.bot().is_none()
        {
            self.editing = None;
            self.saved.clone_from(&self.text);
            self.dropped = false;
            if self.screen.of_bot() {
                self.close_bot();
                self.state.error = Some("That bot was deleted.".to_owned());
            } else {
                // The person is at something else, and stays there.
                self.leave_box();
                self.state.close();
                self.forget_view();
                self.refold();
                self.was_loaded = false;
            }
        }
        if self.anew && !self.state.making() {
            if std::mem::take(&mut self.state.made) {
                self.anew = false;
                if !self.text.is_empty() {
                    self.save_soon();
                }
            } else {
                self.end_anew();
            }
        }
        // Hydrate composer draft when the service delivers one (`open_bot` or `draft_changed`),
        // without clobbering active local edits or an edit-rewind in progress.
        if self.state.draft_synced != self.draft_seen_sync {
            self.draft_seen_sync = self.state.draft_synced;
            // The box of Quick Ask has its own draft, for no conversation there is.
            if self.editing.is_none() && !self.anew && self.panel.is_none() {
                self.read_draft();
            }
        }
        // It could not be read: what is written is saved all the same.
        if self.unread && self.editing.is_none() && self.connected() && !self.state.opening() {
            self.unread = false;
            self.save_soon();
        }
        self.left_back();
        // After the draft was read: no other line may come that would bring them.
        crate::notify::words_back(self);
        // Mark the open conversation seen on focus/load and whenever new entries arrive while open.
        if self.screen.of_bot() && self.state.loaded && !self.state.running {
            self.maybe_mark_seen();
        }
        // A conversation just read starts at its end, unless a hit of it waits to be shown.
        if self.state.loaded && !self.was_loaded && !self.talk.find.reaching() {
            self.to_end = true;
        }
        self.was_loaded = self.state.loaded;
        if let Some(words) = self.state.compose.take() {
            self.editing = None;
            self.type_composer(&words);
            self.focus_box(act);
        }
        if let Some((bot, conversation)) = self.state.forked.take() {
            self.switch(&bot, &conversation);
        }
        if self.panel.is_some() {
            self.state.forget_returned();
        } else if self.take_returned() {
            self.focus_box(act);
        }
        if std::mem::take(&mut self.to_end) {
            crate::talk::to_end(self, act);
        }
        for url in std::mem::take(&mut self.state.links) {
            act.open_url(url);
        }
        crate::talk::took_in(self, act);
    }

    /// The messages that did not go are in the box again, if there are any. While one is edited the
    /// box holds that one, and the others wait until it is over.
    fn take_returned(&mut self) -> bool {
        if self.editing.is_some() || self.anew {
            return false;
        }
        let mut returned = self.state.take_returned();
        let any = !returned.is_empty();
        // An edit whose message is there still is gone on with, if it has the box to itself.
        if self.text.is_empty()
            && self.state.files.is_empty()
            && let [one] = returned.as_mut_slice()
        {
            self.editing = one.instead.take();
            self.aside.clear();
        }
        // Each goes before what is there, so the last one first.
        for message in returned.iter().rev() {
            self.take_back(&message.text);
        }
        any
    }

    /// A message that did not go is in the box again, before what was typed since, and its files
    /// are attached again.
    fn take_back(&mut self, message: &str) {
        let (typed, files) = chat::attached(message);
        for path in files {
            self.state.attach_again(path);
        }
        self.type_composer(&one_after_other(typed, &self.text));
    }

    /// `job` runs on the app at the window's next turn, after the view that asks for it has been
    /// drawn: what a view that is only told how the log was scrolled does about it. Nothing when
    /// the window has no event loop to wake.
    pub fn later(&self, job: impl FnOnce(&mut App, &mut Act) + Send + 'static) {
        if let Some(proxy) = self.proxy.get() {
            proxy.send(job);
        }
    }

    /// Asks for the page of the conversation before the oldest one read, if there is one.
    pub fn read_older(&mut self) {
        let lines = self.state.older();
        self.send_all(lines);
    }

    /// Sends the request lines the state made. One that is longer than the service takes is refused
    /// here, as the service would refuse it.
    pub fn send_all(&mut self, lines: Vec<String>) {
        for line in lines {
            if !Bridge::fits(&line) {
                let more = self.state.too_long(&line);
                self.send_all(more);
            } else if let Err(e) = self.bridge.send(&line) {
                self.state.error = Some(e);
            }
        }
    }

    /// Whether the service takes a message as long as `words`; else the person is told, and what
    /// they wrote stays where it is.
    pub fn may_send(&mut self, words: &str) -> bool {
        // Room for the names beside it. Quotes and line breaks are longer in a request.
        let fits = serde_json::to_string(words)
            .is_ok_and(|said| said.len() + 4096 < proto::MAX_WINDOW_FRAME);
        if !fits {
            self.state.error = Some(
                "This is too long for one message. Put it in a file and attach that.".to_owned(),
            );
        }
        fits
    }

    /// A window that no bot was asked for starts on Today, unless the person went somewhere
    /// while the bots were being read.
    fn land(&mut self) {
        if !self.land || !self.state.listed {
            return;
        }
        self.land = false;
        // A conversation opened meanwhile, from a notification, stays.
        if self.screen == Screen::Chat && self.state.open.is_none() && !self.state.bots.is_empty() {
            self.go(Screen::Today);
        }
    }

    /// A minute passed: the clock moves, and a new day is asked about.
    pub(crate) fn tick(&mut self) {
        if self.follow_clock {
            self.now = system_ms();
        }
        crate::today::follow(self);
        crate::coming_up::again(self);
    }

    /// The screen wants `resource` kept as the service says it is (`State::watch`).
    pub fn watch(&mut self, resource: Resource) {
        let lines = self.state.watch(resource);
        self.send_all(lines);
    }

    /// A read that is made when the person asks, kept under `key` (`State::read_now`).
    pub fn read_now(&mut self, key: &str, command: &'static str, fields: serde_json::Value) {
        let lines = self.state.read_now(key, command, fields);
        self.send_asked(lines);
    }

    /// Sends `lines`. None: what was asked for has failed already, and no line of the service will
    /// come to tell the screen that waits for it.
    fn send_asked(&mut self, lines: Vec<String>) {
        if lines.is_empty() {
            self.later(|app, act| app.take_in(act));
        }
        self.send_all(lines);
    }

    /// A change the person makes (`State::run`): `then` are the resources to read again after it.
    pub fn run(&mut self, key: &str, command: &str, fields: serde_json::Value, then: &[&str]) {
        let lines = self.state.run(key, command, fields, then);
        self.send_asked(lines);
    }

    /// A sign-in the person asks for: the browser opens at the address the service answers with
    /// (`State::sign_in`).
    pub fn sign_in(&mut self, key: &str, command: &str, fields: serde_json::Value) {
        let lines = self.state.sign_in(key, command, fields);
        self.send_asked(lines);
    }

    /// Makes `shown` and `days` again if the conversation's items changed.
    fn refold(&mut self) {
        let from = (self.state.revision, self.state.sending_revision);
        if self.made_from == from {
            return;
        }
        self.made_from = from;
        self.shown = chat::fold(&self.state.items);
        self.shown
            .extend(self.state.sending.iter().map(|s| Shown::Item(s.item())));
        self.days = chat::day_starts(&self.state.items, &self.zone);
    }

    /// The message with `nonce` was sent from this window: it was on the screen already when the
    /// service made its entry.
    pub fn sent_here(&self, nonce: &str) -> bool {
        nonce.starts_with(&self.nonce_prefix)
    }

    /// The bot the person has open.
    pub fn bot(&self) -> Option<&Bot> {
        let open = self.state.open.as_ref()?;
        self.state.bots.iter().find(|b| b.id == open.bot)
    }

    /// The mark that the bot works shows under the last message, unless that is a run of calls,
    /// which says so itself.
    pub fn show_working(&self) -> bool {
        // A bot that waits for the person says so in its header, once, and is not at work.
        self.working()
            && self.state.questions.is_empty()
            && !matches!(
                self.shown.last(),
                Some(Shown::Run { .. } | Shown::Handover { .. } | Shown::Helpers { .. })
            )
    }

    /// The bot works: a turn runs in the conversation shown, or the service says it is busy.
    pub fn working(&self) -> bool {
        self.state.running || self.bot().is_some_and(|b| b.busy)
    }

    /// What runs in the open conversation: its newest call and its helpers.
    pub fn at_work(&self) -> Option<&crate::attention::AttentionItem> {
        let open = self.state.open.as_ref()?;
        self.state.at_work(&open.bot, open.conversation.as_deref()?)
    }

    /// The person opens `bot`.
    pub fn open(&mut self, bot: &str) {
        if self.screen.of_bot() && self.state.open.as_ref().is_some_and(|o| o.bot == bot) {
            self.drawer = false;
            self.routines.ask = None;
            crate::panel::close(self);
            if crate::panel::over_chat(self) {
                crate::panel::uncover(self);
            }
            return;
        }
        self.leave_screen();
        if self.state.open.as_ref().is_some_and(|o| o.bot == bot) {
            // Back from another screen to the conversation that was open: it is still read.
            self.to_end = true;
            self.maybe_mark_seen();
            return;
        }
        // A job's terms are about the bot they were opened in.
        crate::jobs::close(self);
        self.leave_box();
        let requests = self.state.open(bot, None);
        self.send_all(requests);
        crate::bot_lists::set(self, bot, true);
        self.forget_view();
        self.fill_box();
        self.unread = true;
        self.refold();
        self.was_loaded = false;
    }

    /// The person opens `bot` from its row or by a key: the page of a bot that is in the panel
    /// (Routines, Memory, Files, Channels, Settings) stays open, as the new bot's.
    pub fn open_keeping_page(&mut self, bot: &str) {
        self.drawer = false;
        let page = if self.screen.of_bot() {
            self.screen
        } else {
            Screen::Chat
        };
        if page != Screen::Chat && self.state.open.as_ref().is_some_and(|o| o.bot == bot) {
            return;
        }
        self.open(bot);
        if page != Screen::Chat {
            self.go(page);
        }
    }

    /// The open bot is gone (deleted): no bot is open, and the sheet says so.
    pub fn close_bot(&mut self) {
        self.leave_box();
        self.leave_screen();
        crate::pane::sync(self);
        if let Some(open) = &self.state.open {
            self.left.retain(|left| left.bot != open.bot);
        }
        self.state.close();
        self.forget_view();
        self.refold();
        self.was_loaded = false;
    }

    /// The person opens `conversation` of `bot`: one of the open bot's in the sidebar, or one a
    /// card of Today names. The panel beside the bot's chat stays open: its pages are the
    /// bot's, not the conversation's.
    pub fn open_conversation(&mut self, bot: &str, conversation: &str) {
        let shown = self.screen;
        if self.state.open.as_ref().is_some_and(|o| o.bot == bot) {
            self.leave_for_chat();
        } else {
            self.leave_screen();
        }
        let same = self
            .state
            .open
            .as_ref()
            .is_some_and(|o| o.bot == bot && o.conversation.as_deref() == Some(conversation));
        if same {
            if !shown.of_bot() {
                self.to_end = true;
                self.maybe_mark_seen();
            }
            return;
        }
        if self.state.open.as_ref().is_none_or(|o| o.bot != bot) {
            crate::jobs::close(self);
        }
        self.switch(bot, conversation);
    }

    /// Puts `conversation` of `bot` in the place of the open one, whatever page is in front.
    fn switch(&mut self, bot: &str, conversation: &str) {
        self.leave_box();
        let requests = self.state.open(bot, Some(conversation));
        self.send_all(requests);
        crate::bot_lists::set(self, bot, true);
        self.forget_view();
        self.fill_box();
        self.unread = true;
        self.refold();
        self.was_loaded = false;
    }

    /// The person opens `project`: the page of a project that is shown, else its Room.
    pub fn open_project(&mut self, project: &str) {
        self.drawer = false;
        let to = if self.screen.of_project() {
            self.screen
        } else {
            Screen::Room
        };
        if self.project.as_deref() != Some(project) {
            self.leave_screen();
            self.project = Some(project.to_owned());
        }
        self.go(to);
    }

    /// The project whose pages are shown, as the service lists it, or the room of chosen bots.
    pub fn project(&self) -> Option<&crate::state::Project> {
        let id = self.project.as_deref()?;
        (self.state.projects.iter().chain(&self.rooms.list)).find(|p| p.id == id)
    }

    /// The person goes to another screen of the sheet, or to another page of the panel beside the
    /// chat. Leaving a screen forgets what it asked for and what was typed in it, and coming to one
    /// asks for what it shows; what was typed in a page beside the chat is kept while the chat is
    /// (`leave_page`). Back to the chat from another screen,
    /// its scroller goes to its end.
    pub fn go(&mut self, to: Screen) {
        self.drawer = false;
        let needs_bot = matches!(
            to,
            Screen::BotSettings
                | Screen::Routines
                | Screen::Memory
                | Screen::Files
                | Screen::Channels
        ) && self.state.open.is_none();
        // A page that is asked for comes out from under the changes or a shown file.
        if to.in_panel() && !needs_bot {
            crate::panel::uncover(self);
        }
        if self.screen == to || needs_bot || (to.of_project() && self.project.is_none()) {
            return;
        }
        // Beside the chat or the Room it is a page that changes: what is there stays.
        let beside =
            (self.screen.of_bot() && to.of_bot()) || (self.screen.of_project() && to.of_project());
        self.close_popover();
        if to == Screen::Settings {
            crate::settings::opened_from(self, self.screen);
        }
        if beside {
            self.leave_page();
        } else {
            if self.screen.of_bot() {
                self.flush_draft();
            }
            self.leave_screen();
            if to.of_project() {
                let requests = crate::room::enter(self);
                self.send_all(requests);
            }
        }
        self.screen = to;
        crate::panel::remember(self, to);
        let requests = match to {
            Screen::Settings => crate::settings::enter(self),
            Screen::BotSettings => crate::bot_settings::enter(self),
            Screen::Addons => crate::addons::enter(self),
            Screen::NewBot => crate::newbot::enter(self),
            Screen::Projects => crate::projects::enter(self),
            Screen::Routines => crate::routines::enter(self),
            Screen::Memory => crate::memory::enter(self),
            Screen::Files => crate::files::enter(self),
            Screen::Channels => crate::channels::enter(self),
            Screen::Room | Screen::Several => Vec::new(),
            Screen::ProjectBots => crate::project_bots::enter(self),
            Screen::Surfaces => crate::surfaces::enter(self),
            Screen::ProjectMemory => crate::memory::enter(self),
            Screen::ProjectSettings => crate::project_settings::enter(self),
            Screen::Chat => {
                self.to_end |= !beside;
                self.maybe_mark_seen();
                Vec::new()
            }
            Screen::Today => crate::today::enter(self),
            Screen::Usage => crate::usage::enter(self),
            Screen::Kept => crate::kept::enter(self),
            Screen::Week => crate::week::enter(self),
        };
        self.send_all(requests);
        crate::pane::sync(self);
    }

    /// The sheet shows the chat again, and what the screen it leaves asked for is forgotten.
    /// Returns the screen that was shown.
    fn leave_screen(&mut self) -> Screen {
        self.drawer = false;
        let shown = self.leave_page();
        // What the panel kept is of the conversation that is left.
        for page in [Screen::BotSettings, Screen::ProjectSettings] {
            self.forget_asked(page);
        }
        if shown.of_project() {
            self.forget_asked(Screen::Room);
        }
        self.screen = Screen::Chat;
        shown
    }

    /// What the keys of `screen` asked for and what was typed under them is forgotten.
    fn forget_asked(&mut self, screen: Screen) {
        if let Some(prefix) = screen.prefix() {
            self.state.unwatch(prefix);
            self.forms.forget_prefix(prefix);
        }
    }

    /// The page shown is left: in the panel, the conversation beside it is not, so what the Room
    /// has is kept, and what was typed in a Settings page and not saved, but no secret. Returns the
    /// screen that is shown.
    fn leave_page(&mut self) -> Screen {
        let shown = self.screen;
        // A routine's dialog over the conversation belongs to the bot that was open.
        self.routines.ask = None;
        if shown == Screen::Addons {
            crate::sheet::leave(self);
        } else if shown == Screen::Settings {
            crate::claude_key::end(self);
            crate::forms::wipe_string(&mut self.settings.profile_api_key);
            self.settings.backup.shut();
        } else if shown == Screen::BotSettings {
            crate::forms::wipe_string(&mut self.bot_settings.secret_value);
        }
        match shown {
            Screen::Room => {}
            Screen::BotSettings => {
                self.state.unwatch("bot:");
                crate::bot_settings::shut(self);
            }
            Screen::ProjectSettings => self.state.unwatch("psettings:"),
            Screen::NewBot => {
                crate::newbot::leave(self);
                self.forget_asked(shown);
            }
            _ => self.forget_asked(shown),
        }
        shown
    }

    /// What the open conversation drew is no longer wanted: another is about to be shown.
    fn forget_view(&mut self) {
        self.markdown.borrow_mut().clear();
        self.runs.clear();
        self.calls.clear();
        self.whole.clear();
        self.unfolded.clear();
        self.editing = None;
        self.text.clear();
        self.saved.clear();
        self.dropped = false;
        self.saved_in = None;
        self.unread = false;
        self.seen_sent = None;
        self.rewind_keep_lesson = false;
        self.plan_mode = false;
        self.secrets.clear();
        self.close_popover();
        // The files of this bot are no answer to an `@` in the next one's chat.
        self.state.unwatch(crate::at_files::FOUND);
        crate::talk::forget(self);
        crate::changes::forget(self);
        crate::turn_files::leave(self);
        crate::meeting::leave(self);
        crate::filmstrip::forget(self);
        crate::call_pictures::forget(self);
        crate::table_view::forget(self);
        crate::slash::forget(self);
        self.at_files = Default::default();
        crate::later::leave(self);
        crate::later::follow(self);
        crate::mail::follow(self);
    }

    /// The person starts a new conversation with the open bot.
    pub fn new_conversation(&mut self) {
        self.leave_for_chat();
        let requests = self.state.new_conversation();
        self.start_anew(requests);
    }

    /// A new conversation with `bot` with `words` in its box, not sent; what was written in
    /// another stays its draft. Nothing, and false, while the service is not there.
    pub fn new_conversation_with(&mut self, bot: &str, words: &str) -> bool {
        if !self.connected() {
            return false;
        }
        self.open(bot);
        self.new_conversation();
        self.type_composer(&one_after_other(&self.text, words));
        true
    }

    /// Starts a new temporary (ephemeral) off-the-record conversation with the open bot.
    pub fn new_ephemeral_conversation(&mut self) {
        self.leave_for_chat();
        let requests = self.state.new_ephemeral_conversation();
        self.start_anew(requests);
    }

    /// The chat of the open bot is to be in sight: any other screen is left, and the panel
    /// beside the chat stays.
    pub fn leave_for_chat(&mut self) {
        if self.screen.of_bot() {
            self.drawer = false;
            crate::panel::make_way(self);
        } else {
            self.leave_screen();
        }
    }

    /// `requests` ask for a new conversation. With none there is no connection: the open one stays.
    fn start_anew(&mut self, requests: Vec<String>) {
        if requests.is_empty() {
            return;
        }
        // Asked again before the first is made: the box is that one's already.
        if self.anew {
            self.send_all(requests);
            return;
        }
        // The draft goes first: it is that of the conversation which is the current one until then.
        self.leave_box();
        self.send_all(requests);
        self.forget_view();
        self.anew = true;
    }

    /// No new conversation is made, or the person does not wait for it: the box is that of the open
    /// one again, with what was typed meanwhile after its draft.
    fn end_anew(&mut self) {
        self.anew = false;
        let typed = std::mem::take(&mut self.text);
        self.fill_box();
        self.type_composer(&one_after_other(&self.text, &typed));
    }

    /// Metadata of the open conversation from `list_conversations`, if known.
    pub fn open_conversation_meta(&self) -> Option<&Conversation> {
        let conv = self.state.open.as_ref()?.conversation.as_deref()?;
        self.state.conversations.iter().find(|c| c.id == conv)
    }

    /// Promotes an ephemeral conversation to a permanent conversation (`promote_conversation`).
    pub fn promote_conversation(&mut self, conversation: &str) {
        let requests = self.state.promote_conversation(conversation);
        self.send_all(requests);
    }

    /// Promotes the currently open ephemeral conversation to permanent.
    pub fn promote_open_conversation(&mut self) {
        if let Some(conv) = self
            .state
            .open
            .as_ref()
            .and_then(|o| o.conversation.clone())
        {
            self.promote_conversation(&conv);
        }
    }

    /// Toggles read-only Plan mode (`mode: "plan"`) for the next prompt.
    pub fn toggle_plan_mode(&mut self) {
        self.plan_mode = !self.plan_mode;
    }

    /// Requests a fresh `context_report` for the open conversation.
    pub fn refresh_context_report(&mut self) {
        let requests = self.state.context_report();
        self.send_all(requests);
    }

    /// Resumes an abort-paused prompt queue on the open bot (`resume_queue`).
    pub fn resume_queue(&mut self) {
        let requests = self.state.resume_queue();
        self.send_all(requests);
    }

    /// Sends `mark_seen` once per `(bot, conversation, revision)` when the open conversation is
    /// visible on `Screen::Chat` and this window has the focus (PROTOCOL.md: `mark_seen`).
    pub fn maybe_mark_seen(&mut self) {
        let open = self.state.open.as_ref().and_then(|o| {
            o.conversation
                .as_deref()
                .map(|c| (o.bot.as_str(), c, self.state.revision))
        });
        if !should_mark_seen(
            self.chat_in_sight(),
            self.state.loaded,
            self.shell.focused,
            open,
            self.seen_sent.as_ref(),
        ) {
            return;
        }
        let stamp = open.map(|(b, c, r)| (b.to_owned(), c.to_owned(), r));
        let requests = self.state.mark_seen();
        if !requests.is_empty() {
            self.seen_sent = stamp;
            self.send_all(requests);
        }
    }

    /// Puts `new` in the box, whoever wrote it (typed, dictated, chosen), and saves it as the draft
    /// when nothing follows for a moment; not while a message is edited, which is no draft.
    pub fn type_composer(&mut self, new: &str) {
        if self.text == new {
            return;
        }
        self.text = new.to_owned();
        if self.editing.is_some() || self.state.open.is_none() {
            return;
        }
        self.save_soon();
    }

    /// The draft is saved when nothing is typed for a moment: each call begins the wait again.
    fn save_soon(&self) {
        self.later(|_, act| {
            act.after("draft", DRAFT_PAUSE, |app: &mut App, _| {
                // What the service dropped is saved when it is left, not by a pause begun before.
                if app.text != app.saved {
                    app.flush_draft();
                }
            });
        });
    }

    /// Saves what is in the box as the draft of the open conversation, if the service has it not.
    pub fn flush_draft(&mut self) {
        if self.dropped && self.text == self.saved && self.was_sent() {
            self.dropped = false;
        }
        // Too long to be saved: it stays what the box has.
        if self.editing.is_some()
            || self.anew
            || self.unread
            || (self.text == self.saved && !self.dropped)
            || self.text.len() > crate::state::MAX_DRAFT_BYTES
        {
            return;
        }
        let Some(open) = self.state.open.clone() else {
            return;
        };
        let requests = self
            .state
            .set_draft(&open.bot, open.conversation.as_deref(), &self.text);
        self.saved.clone_from(&self.text);
        self.dropped = false;
        self.send_all(requests);
    }

    /// The box of the conversation just opened has the draft it was last known to have, until the
    /// service says what it is.
    fn fill_box(&mut self) {
        self.state.draft_here().clone_into(&mut self.saved);
        self.text.clone_from(&self.saved);
        self.dropped = false;
        self.saved_in = self.open_conversation_id().map(str::to_owned);
    }

    /// The box holds what is written to the open conversation: its draft was read, no message of it
    /// is edited, and no other conversation is being made.
    pub(crate) fn box_is_of_open(&self) -> bool {
        !self.unread && self.editing.is_none() && !self.anew
    }

    /// The draft of the open conversation was read. It replaces what the box holds only if nothing
    /// was written there since that was saved.
    fn read_draft(&mut self) {
        let draft = self.state.draft_here().to_owned();
        let here = self.open_conversation_id().map(str::to_owned);
        let was_in = std::mem::replace(&mut self.saved_in, here);
        let first = std::mem::take(&mut self.unread);
        // Too long to be saved there, it stays in the box.
        if was_in.is_some()
            && was_in != self.saved_in
            && !self.saved.is_empty()
            && self.text.len() <= crate::state::MAX_DRAFT_BYTES
        {
            // Another device made another conversation the current one: the box had the draft of the
            // old one, which keeps it with what was added.
            if self.text != self.saved
                && let Some(bot) = self.state.open.as_ref().map(|open| open.bot.clone())
            {
                let requests = self.state.set_draft(&bot, was_in.as_deref(), &self.text);
                self.send_all(requests);
            }
            self.text.clone_from(&draft);
            self.saved = draft;
            self.dropped = false;
            return;
        }
        let untouched = self.text == self.saved;
        self.dropped = untouched && draft.is_empty() && !self.text.is_empty() && !self.was_sent();
        if self.dropped {
            return;
        }
        let unseen = std::mem::replace(&mut self.saved, draft).is_empty();
        if untouched {
            self.text.clone_from(&self.saved);
        } else if first {
            // Written before there was a draft to see: it goes after it.
            if unseen {
                self.text = one_after_other(&self.saved, &self.text);
            }
            self.save_soon();
        }
    }

    /// What the box holds is a message of the open conversation, or waits in its queue: another
    /// window sent it.
    fn was_sent(&self) -> bool {
        let words = self.text.trim();
        let is = |message: &str| chat::attached(message).0.trim() == words;
        self.state.queue.iter().any(|queued| is(&queued.text))
            || (self.state.items.iter().rev())
                .any(|item| matches!(item, chat::Item::User(said) if is(&said.text)))
    }

    fn open_conversation_id(&self) -> Option<&str> {
        self.state.open.as_ref()?.conversation.as_deref()
    }

    /// The conversation is about to be left: what its box holds is saved, and of an edit what it
    /// held before. What is read aloud and what is dictated are for the conversation they began in.
    fn leave_box(&mut self) {
        crate::talk_back::off(self);
        self.stop_reading();
        self.cancel_voice_ptt();
        if self.anew {
            self.end_anew();
        }
        let unread = std::mem::take(&mut self.unread);
        if self.editing.is_some() {
            self.end_edit();
        }
        // Saved, it would replace a draft nobody has seen, or be refused for its length.
        if (unread && self.text != self.saved) || self.text.len() > crate::state::MAX_DRAFT_BYTES {
            if let Some(open) = &self.state.open {
                self.left.push(Left {
                    bot: open.bot.clone(),
                    conversation: open.conversation.clone(),
                    draft: self.saved.clone(),
                    text: std::mem::take(&mut self.text),
                });
            }
            self.saved.clear();
            return;
        }
        self.flush_draft();
    }

    /// What was in the box when the open conversation was left is there again, once its draft was
    /// read: in the place of the draft it was written from, or after another.
    fn left_back(&mut self) {
        if self.left.is_empty() || !self.box_is_of_open() {
            return;
        }
        let Some(open) = self.state.open.as_ref().filter(|_| !self.state.opening()) else {
            return;
        };
        let here = |left: &mut Left| {
            left.bot == open.bot
                && (left.conversation.is_none() || left.conversation == open.conversation)
        };
        let back: Vec<Left> = self.left.extract_if(.., here).collect();
        for left in back {
            let words = if self.text == left.draft {
                left.text
            } else {
                one_after_other(&self.text, &left.text)
            };
            self.type_composer(&words);
        }
    }

    /// What the next message says: the box's words, with the files that went to the service
    /// listed under them (`Attached:`), each by the path the service gave.
    pub fn message(&self) -> String {
        let attached: Vec<String> = self
            .state
            .files
            .iter()
            .filter(|f| f.error.is_none())
            .filter_map(|f| f.path.as_deref().map(|p| format!("- {p}")))
            .collect();
        let words = self.text.trim();
        let files = if attached.is_empty() {
            String::new()
        } else {
            format!("Attached:\n{}", attached.join("\n"))
        };
        [words, files.as_str()]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    /// The bot can go back in a conversation unless it is an installed agent's.
    pub fn can_go_back(&self) -> bool {
        self.bot()
            .is_some_and(|b| b.agent.as_ref().is_none_or(Vec::is_empty))
    }

    /// A change to the conversation can be made now: the bot is not at work and none is half done.
    pub fn free(&self) -> bool {
        !self.working() && !self.state.changing() && !self.anew
    }

    pub(crate) fn nonce(&mut self) -> String {
        self.sent += 1;
        format!("{}-{}", self.nonce_prefix, self.sent)
    }

    /// Retry on a message of the person's: the conversation goes back to just before it and it is
    /// sent again.
    pub fn retry(&mut self, entry: &str, text: &str) {
        if !self.free() || !self.can_go_back() {
            return;
        }
        let nonce = self.nonce();
        let keep = self.rewind_keep_lesson;
        let requests = self.state.retry_with_lesson(entry, text, &nonce, keep);
        self.send_all(requests);
        self.rewind_keep_lesson = false;
        self.to_end = true;
    }

    /// Retry under a turn that failed or stopped: the person's newest message is sent again.
    pub fn again(&mut self) {
        if let Some((entry, text)) = self.last_prompt() {
            self.retry(&entry, &text);
        }
    }

    /// The newest message of the person's that the bot still has: its `nonce` and words. None
    /// when there is none, another bot caused the newest prompt, or the bot cannot go back.
    pub fn last_prompt(&self) -> Option<(String, String)> {
        if !self.can_go_back() {
            return None;
        }
        self.state.items.iter().rev().find_map(|item| match item {
            Item::User(said) => Some(
                (!said.past && !said.only_reads && crate::handover::carried(&said.nonce).is_none())
                    .then(|| (said.nonce.clone(), said.text.clone())),
            ),
            _ => None,
        })?
    }

    /// Whether the newest turn is a run that only reads: no turn that may act goes on with it.
    pub fn last_only_read(&self) -> bool {
        let said = self.state.items.iter().rev().find_map(|item| match item {
            Item::User(said) => Some(said.only_reads),
            _ => None,
        });
        said == Some(true)
    }

    /// Continue, after a turn that stopped at its step limit, or that was `interrupted`: that one
    /// goes on in its own mode, and the bot is asked to look before it acts again. `end` is the
    /// entry of the turn's end: pressed in two windows, it is one prompt.
    pub fn proceed(&mut self, end: i64, interrupted: Option<&Interrupted>) {
        let conversation = (self.state.open.as_ref()).and_then(|open| open.conversation.as_deref());
        let Some(conversation) = conversation.filter(|_| self.free()) else {
            return;
        };
        let nonce = format!("continue-{conversation}-{end}");
        let words = interrupted.map_or("Continue.", |_| GO_ON);
        let plan = interrupted.is_some_and(|turn| turn.mode == "plan");
        let mut requests = self.state.send_with_mode(words, &nonce, plan);
        if let (false, Some(open)) = (requests.is_empty(), self.state.open.clone()) {
            requests.extend(
                self.state
                    .draft_again(&open.bot, open.conversation.as_deref()),
            );
        }
        self.send_all(requests);
        self.refold();
        self.to_end = true;
    }

    /// Edit on a message of the person's: its words go into the box, and sending replaces it and
    /// what followed.
    pub fn edit(&mut self, entry: &str, text: &str, act: &mut Act) {
        if !self.free() || !self.can_go_back() {
            return;
        }
        self.flush_draft();
        let was = std::mem::replace(&mut self.text, text.to_owned());
        if self.editing.replace(entry.to_owned()).is_none() {
            self.aside = was;
        }
        act.focus(COMPOSER);
    }

    /// Cancel, on the line that says a message is being edited.
    pub fn cancel_edit(&mut self) {
        self.end_edit();
        self.take_returned();
    }

    /// The box holds again what it held before a message was edited in it.
    fn end_edit(&mut self) {
        self.editing = None;
        self.rewind_keep_lesson = false;
        self.text = std::mem::take(&mut self.aside);
        // Another window may have changed it meanwhile. One that is still to be read comes later.
        if !(self.unread && self.state.opening()) {
            self.read_draft();
        }
    }

    /// Fork on a message of the person's: a new conversation from before it, with its words in the
    /// box.
    pub fn fork(&mut self, entry: &str, text: &str) {
        if !self.free() || !self.can_go_back() {
            return;
        }
        let keep = self.rewind_keep_lesson;
        let requests = self.state.fork_with_lesson(entry, text, keep);
        self.send_all(requests);
        self.rewind_keep_lesson = false;
        if self.editing.is_some() {
            self.end_edit();
        }
    }

    /// The bot goes on from a summary of the older messages: offered while it can take one.
    pub fn can_compact(&self) -> bool {
        !self.working()
            && self
                .bot()
                .is_some_and(|b| b.agent.as_ref().is_none_or(Vec::is_empty))
    }

    pub fn compact(&mut self) {
        if !self.free() || !self.can_compact() {
            return;
        }
        let requests = self.state.compact();
        self.send_all(requests);
    }

    // ---- The lists the chips open ----

    pub fn close_popover(&mut self) {
        self.popover = None;
        self.renaming = None;
        self.acting = None;
    }

    /// A chip's press: its list opens, or, when it was open, closes.
    pub fn toggle(&mut self, list: Popover) {
        if self.popover == Some(list) {
            self.close_popover();
            return;
        }
        self.close_popover();
        self.popover = Some(list);
        if list == Popover::Model {
            self.model_query.clear();
            let requests = self.state.ask_models();
            self.send_all(requests);
        } else if list == Popover::Context {
            self.refresh_context_report();
        }
    }

    /// The rows of the model list for what is typed in its search box.
    pub fn model_choices(&self) -> models::Choices {
        // An installed agent takes the names it listed, and no other.
        if let Some(offered) = self.bot().and_then(crate::state::Bot::offered) {
            let query = self.model_query.trim().to_lowercase();
            let models = (offered.models.iter())
                .filter(|m| m.name.to_lowercase().contains(&query))
                .map(|m| m.value.clone())
                .collect();
            return models::Choices {
                models,
                typed: None,
            };
        }
        let seen: Vec<String> = self
            .state
            .bots
            .iter()
            .filter_map(|b| b.model.clone())
            .chain(
                self.state
                    .conversations
                    .iter()
                    .filter_map(|c| c.model.clone()),
            )
            .collect();
        let model = self.shown_model().model;
        models::choices(&self.state.models, &seen, model, &self.model_query)
    }

    /// Enter in the model list's search box takes the typed name, else the first row.
    pub fn pick_first_model(&mut self) {
        let choices = self.model_choices();
        if let Some(first) = choices.typed.or_else(|| choices.models.first().cloned()) {
            self.pick_model(&first);
        }
    }

    /// Pin, rename or archive the conversation `id` of the open bot.
    pub fn change_conversation(&mut self, id: &str, change: Change<'_>) {
        let requests = self.state.change_conversation(id, change);
        self.send_all(requests);
    }

    /// The conversation `id` is shown (the list closes).
    pub fn show_conversation(&mut self, id: &str) {
        if let Some(bot) = self.state.open.as_ref().map(|o| o.bot.clone()) {
            self.open_conversation(&bot, id);
        }
    }

    /// The models are asked for again, after the list could not be read.
    pub fn reload_models(&mut self) {
        let requests = self.state.ask_models();
        self.send_all(requests);
    }

    /// The name typed for the conversation `id` is kept; empty takes the name away.
    pub fn save_name(&mut self, id: &str) {
        let Some((renaming, name)) = self.renaming.take() else {
            return;
        };
        if renaming == id {
            self.change_conversation(id, Change::Name(name.trim()));
        }
    }

    pub fn export_chat(&mut self) {
        let requests = self.state.export_chat();
        self.send_all(requests);
    }

    /// Exports the open conversation using the options currently selected in `export_options`.
    pub fn export_chat_with_options(&mut self) {
        let requests = self.state.export_chat_with(self.export_options);
        self.send_all(requests);
        self.close_popover();
    }

    // ---- Files ----

    /// The system's panel picks files to attach: they come back to [`App::file_chosen`].
    pub fn choose_files(&self, act: &mut Act) {
        act.open_panel(
            ATTACH_PANEL,
            OpenOptions::new().title("Attach files").multiple(true),
        );
    }

    /// The system's panel picks a recording to write notes from.
    pub fn choose_recording(&self, act: &mut Act) {
        act.open_panel(
            RECORDING_PANEL,
            OpenOptions::new()
                .title("Choose a recording")
                .extensions(proto::recording::KINDS),
        );
    }

    /// A file panel was answered. A panel that was cancelled changes nothing.
    pub fn file_chosen(&mut self, choice: &FileChoice) {
        if crate::table_view::file_chosen(self, choice) || choice.cancelled() {
            return;
        }
        let paths = choice.paths.clone();
        match choice.tag.as_str() {
            ATTACH_PANEL => self.attach(paths),
            RECORDING_PANEL => {
                self.attach(paths);
                // What the person wrote already says what they want.
                if self.text.trim().is_empty() {
                    self.type_composer(NOTES_REQUEST);
                }
            }
            crate::skills::FOLDER_PANEL => crate::skills::chosen(self, &paths[0]),
            crate::workplaces::FOLDER_PANEL => crate::workplaces::chosen(self, &paths[0]),
            crate::connectors::PROGRAM_PANEL => crate::connectors::chose_program(self, &paths[0]),
            crate::newbot::IMPORT_PANEL => crate::newbot::chosen(self, &paths[0]),
            crate::settings_backup::FOLDER_PANEL | crate::settings_backup::FILE_PANEL => {
                crate::settings_backup::chosen(self, &choice.tag, &paths[0])
            }
            crate::settings_vault::PANEL => crate::settings_vault::chosen(self, &paths[0]),
            crate::settings_import::PANEL => crate::settings_import::chosen(self, &paths[0]),
            crate::bot_settings::EXTRA_FOLDER_PANEL => {
                crate::bot_settings::chosen_extra_folder(self, &paths[0])
            }
            tag if tag.starts_with("projects-") => crate::projects::chosen(self, tag, &paths[0]),
            _ => {}
        }
    }

    /// Files are dragged over the chat, leave it, or are let go on it, where they are attached.
    pub fn dropped(&mut self, ev: &DropEvent) {
        match ev.phase {
            DropPhase::Enter => self.dropping = true,
            DropPhase::Leave => self.dropping = false,
            DropPhase::Drop => self.attach(ev.paths.clone()),
        }
    }

    /// Files are attached to the next message: each is read off this thread, then sent one at a
    /// time. One that is too big, or is not a file, says so in the list.
    pub fn attach(&mut self, paths: Vec<PathBuf>) {
        if self.proxy.get().is_none() || self.state.open.is_none() {
            return;
        }
        let good = self.list_files(paths);
        self.read_files(good);
    }

    /// Puts each file in the list of what is attached. Gives those that can go; the others say in
    /// the list why not.
    pub(crate) fn list_files(&mut self, paths: Vec<PathBuf>) -> Vec<(u64, PathBuf)> {
        let mut good = Vec::new();
        for path in paths {
            let name = attach::name_of(&path);
            let id = self.state.add_file(&name);
            match attach::check(&path, &name) {
                Ok(()) => good.push((id, path)),
                Err(why) => self.state.fail_file(id, &why),
            }
        }
        good
    }

    /// Reads the files one after the other on a thread of their own, so that they go up in the
    /// order they were attached in.
    pub(crate) fn read_files(&self, files: Vec<(u64, PathBuf)>) {
        let Some(proxy) = self.proxy.get().cloned().filter(|_| !files.is_empty()) else {
            return;
        };
        std::thread::spawn(move || {
            for (id, path) in files {
                // Since it was listed it may have grown, or gone.
                let bytes = attach::check(&path, &attach::name_of(&path))
                    .and_then(|()| std::fs::read(&path).map_err(|e| e.to_string()));
                proxy.send(move |app: &mut App, _| app.file_read(id, bytes));
            }
        });
    }

    fn file_read(&mut self, id: u64, bytes: Result<Vec<u8>, String>) {
        match bytes {
            Ok(bytes) => {
                let requests = self.state.upload(id, bytes);
                self.send_all(requests);
            }
            Err(e) => self.state.fail_file(id, &e),
        }
        crate::quick_ask::go_on(self);
    }

    // ---- Read aloud ----

    /// The reply `id`, whose Markdown is `markdown`, is read aloud; what was being read stops.
    pub fn read_aloud(&mut self, id: i64, markdown: &str) {
        let words = proto::readable::readable(markdown);
        let Some(proxy) = self.proxy.get().cloned() else {
            return;
        };
        if words.is_empty() {
            return;
        }
        if crate::meeting::runs(self) {
            self.state.error = Some(
                "A meeting is being recorded: a reply read aloud would be in it. Stop the recording first."
                    .to_owned(),
            );
            return;
        }
        let done = move || proxy.send(move |app: &mut App, act| app.reading_ended(id, act));
        match self.voice.speak(&words, Box::new(done)) {
            Ok(()) => self.reading = Some(id),
            Err(e) => self.state.error = Some(e),
        }
    }

    pub fn stop_reading(&mut self) {
        self.voice.stop();
        self.reading = None;
        crate::talk_back::hushed(self);
    }

    pub(crate) fn speak(&self, words: &str, done: Box<dyn FnOnce() + Send>) -> Result<(), String> {
        self.voice.speak(words, done)
    }

    /// The voice has said the reply `id`, or was stopped.
    pub fn reading_ended(&mut self, id: i64, act: &mut Act) {
        if self.reading == Some(id) {
            self.reading = None;
            crate::talk_back::read(self, id, act);
        }
    }

    // ---- Click-to-dictate voice steering & barge-in ----

    /// Starts, finishes, or cancels voice capture: one click starts it, the next one stops it.
    ///
    /// Barge-in comes only once the microphone is really open (`barge_in`): until then a
    /// running turn and a read-aloud go on, so a start that fails costs the person nothing. The
    /// system's Dictation is used when there is no on-device backend, or when it cannot run on
    /// this Mac.
    pub fn toggle_voice_ptt(&mut self, act: &mut Act) {
        match self.voice_ptt.state() {
            crate::voice::VoiceState::Idle | crate::voice::VoiceState::Error(_) => {
                act.focus(COMPOSER);
                // One microphone.
                crate::dictate::give_microphone(self);
                if self.voice_ptt.has_backend() {
                    self.shell.dictation_error = None;
                    if let Some(proxy) = self.proxy.get().cloned() {
                        let _ = self.voice_ptt.start(move |generation, event| {
                            proxy.send(move |app: &mut App, act| {
                                app.on_voice_event(generation, event, act);
                            });
                        });
                    } else {
                        let _ = self.voice_ptt.start(|_, _| {});
                    }
                } else {
                    self.dictate_with_system();
                }
            }
            crate::voice::VoiceState::Listening => {
                self.voice_ptt.stop_listening();
            }
            crate::voice::VoiceState::Transcribing => {
                self.voice_ptt.cancel();
            }
        }
    }

    /// The system's Dictation starts; when it does, the bot and the voice yield to it.
    fn dictate_with_system(&mut self) {
        crate::shell::dictate(self);
        if self.shell.dictation_error.is_none() {
            self.barge_in();
        }
    }

    /// The microphone is open: the voice that reads aloud is stopped, so that it is not heard
    /// by the microphone, and a running turn is stopped, so that the bot yields.
    fn barge_in(&mut self) {
        self.stop_reading();
        if self.working() {
            self.stop();
        }
    }

    /// The capture `generation` hears now.
    pub(crate) fn listens_as(&self, generation: u64) -> bool {
        self.voice_ptt.is_current(generation) && self.voice_ptt.is_listening()
    }

    /// The box listens, or writes down what it heard.
    pub fn voice_active(&self) -> bool {
        self.voice_ptt.is_active()
    }

    /// The talk key is down.
    pub(crate) fn talk_held(&self) -> bool {
        self.talk_down.is_some()
    }

    /// Cancels any active voice capture or transcription session.
    pub fn cancel_voice_ptt(&mut self) {
        crate::talk_back::closed(self);
        self.talk_down = None;
        self.voice_ptt.cancel();
    }

    /// The talk key went down or came up (`Edge`, at `at_ms` on the clock of the key's events).
    /// What that does is [`ptt_decide`](crate::voice::ptt_decide)'s: holding listens, a tap latches
    /// it on, a press while transcribing cancels. Listening starts only where the Dictate button
    /// is: the chat, with nothing laid over it.
    pub fn talk_edge(&mut self, edge: crate::quick_ask::Edge, at_ms: u64, act: &mut Act) {
        use crate::voice::{Action, PttEvent, PttState, ptt_decide};
        let event = match edge {
            crate::quick_ask::Edge::Down => PttEvent::Press,
            crate::quick_ask::Edge::Up => PttEvent::Release,
        };
        let state = PttState {
            voice: self.voice_ptt.state().into(),
            down_at_ms: self.talk_down,
        };
        match ptt_decide(event, at_ms, &state) {
            Action::Start => {
                if self.screen.of_bot()
                    && self.state.open.is_some()
                    && !crate::palette::covered(self)
                {
                    self.talk_down = Some(at_ms);
                    self.toggle_voice_ptt(act);
                }
            }
            Action::Stop => {
                self.talk_down = None;
                self.voice_ptt.stop_listening();
            }
            Action::Cancel => self.cancel_voice_ptt(),
            Action::Latch | Action::Ignore => {
                if event == PttEvent::Release {
                    self.talk_down = None;
                }
            }
        }
    }

    /// Bate is no longer in front, so the talk key is let go and its release will not be told: what
    /// a held key was listening for stops, as if it had been let go.
    pub fn talk_lost(&mut self) {
        if self.talk_down.is_some() {
            self.stop_talking();
        }
    }

    /// The box listens no more, and what it heard is written down.
    pub fn stop_talking(&mut self) {
        self.talk_down = None;
        self.voice_ptt.stop_listening();
    }

    /// Dismisses an inline voice error and returns to Idle.
    pub fn dismiss_voice_error(&mut self) {
        self.voice_ptt.dismiss_error();
        self.shell.dictation_error = None;
    }

    /// Applies an asynchronous voice backend event and inserts completed transcription visibly
    /// into the focused composer (never sending unshown text silently).
    pub fn on_voice_event(
        &mut self,
        generation: u64,
        event: crate::voice::VoiceEvent,
        act: &mut Act,
    ) {
        let current = self.voice_ptt.is_current(generation);
        match event {
            crate::voice::VoiceEvent::Listening if current && self.voice_ptt.is_listening() => {
                if !crate::talk_back::opened(self, generation) {
                    self.cancel_voice_ptt();
                    return;
                }
                self.barge_in();
            }
            crate::voice::VoiceEvent::Unavailable if current => {
                // The system's Dictation types by itself and never says when it is done.
                crate::talk_back::end(self);
                self.voice_ptt.on_event(generation, event);
                self.dictate_with_system();
                return;
            }
            _ => {}
        }
        let before = self.voice_ptt.partial().len();
        let transcript = self.voice_ptt.on_event(generation, event);
        if current && self.voice_ptt.error().is_some() {
            crate::talk_back::end(self);
        } else if current && self.voice_ptt.partial().len() != before {
            crate::talk_back::heard(self);
        }
        if let Some(transcript) = transcript.filter(|heard| !heard.is_empty()) {
            let words = crate::voice::append_transcript(&self.text, &transcript);
            self.type_composer(&words);
            self.focus_box(act);
            crate::talk_back::written(self);
        }
    }

    /// Words came into the message box by themselves. Behind a dialog it does not take the focus:
    /// Enter meant for the dialog would send them.
    fn focus_box(&self, act: &mut Act) {
        if !crate::palette::covered(self) {
            act.focus(COMPOSER);
        }
    }

    // ---- Secrets ----

    /// The secret typed into the card of `question` so far.
    pub fn typed(&self, question: &str) -> &str {
        self.secrets.get(question).map_or("", |t| t.value.as_str())
    }

    /// The person types into the card of `question`.
    pub fn type_secret(&mut self, question: &str, value: &str) {
        self.secrets.entry(question.to_owned()).or_default().value = value.to_owned();
    }

    /// The card shows what is typed in it, or dots.
    pub fn toggle_secret(&mut self, question: &str) {
        let typed = self.secrets.entry(question.to_owned()).or_default();
        typed.shown = !typed.shown;
    }

    /// The card shows what is typed in it, rather than dots.
    pub fn secret_shown(&self, question: &str) -> bool {
        self.secrets.get(question).is_some_and(|t| t.shown)
    }

    /// The secret of `question` is given: it goes in `answer_secret`, to the conversation it is of
    /// (`place`: a card of Today names its own), and is not kept here after that.
    pub fn save_secret(&mut self, question: &str, place: Option<(&str, &str)>) {
        let Some(typed) = self
            .secrets
            .remove(question)
            .filter(|t| !t.value.is_empty())
        else {
            return;
        };
        let requests = match place {
            Some((bot, conversation)) => {
                self.state
                    .answer_secret_in(bot, conversation, question, &typed.value)
            }
            None => self.state.answer_secret(question, &typed.value),
        };
        self.send_all(requests);
    }

    /// The person sends what is in the message box. While the bot works the service queues the
    /// message, or, with `steer`, it goes into the turn that runs (not for an installed agent,
    /// which cannot take it). A message while a question waits denies the question: "not this,
    /// do that", and the bot reads it as a steer. After a message that replaces another (Edit) the
    /// box holds again what it held before. True when it went.
    pub fn submit(&mut self, steer: bool) -> bool {
        if self.state.lost_files() {
            return false;
        }
        let message = self.message();
        let Some(bot) = self.bot() else {
            return false;
        };
        if message.is_empty()
            || bot.paused
            || self.state.open.is_none()
            || self.state.uploading()
            || self.state.changing()
            || self.anew
            || crate::first_run::signs_in(self, bot)
        {
            return false;
        }
        let agent = bot.agent.as_ref().is_some_and(|a| !a.is_empty());
        let working = self.working();
        if (working && self.editing.is_some()) || !self.may_send(&message) {
            return false;
        }
        let instead = !self.state.questions.is_empty() && !agent;
        let mut requests = Vec::new();
        if instead {
            let denied: Vec<String> = self
                .state
                .questions
                .iter()
                .filter(|q| q.options.iter().any(|o| o == "Deny"))
                .map(|q| q.question.clone())
                .collect();
            for question in denied {
                requests.extend(self.state.answer(&question, "Deny"));
            }
        }
        let nonce = self.nonce();
        let steered = (steer && working && !agent) || instead;
        let plan_mode = self.plan_mode && !agent;
        if let Some(entry) = self.editing.clone() {
            let keep = self.rewind_keep_lesson;
            requests.extend(
                self.state
                    .replace_with_options(&entry, &message, &nonce, steered, keep, plan_mode),
            );
            if requests.is_empty() {
                return false;
            }
            self.stop_reading();
            self.cancel_voice_ptt();
            crate::talk_back::sent(self, &nonce, false);
            self.send_all(requests);
            self.end_edit();
            crate::meeting::sent(self);
            self.state.files.clear();
            self.state.compacted = false;
            self.refold();
            self.to_end = true;
            return true;
        }
        if steered {
            requests.extend(self.state.steer(&message));
        } else {
            requests.extend(self.state.send_with_mode(&message, &nonce, plan_mode));
        }
        if requests.is_empty() {
            return false;
        }
        self.stop_reading();
        self.cancel_voice_ptt();
        crate::talk_back::sent(self, &nonce, steered);
        self.send_all(requests);
        self.text.clear();
        self.saved.clear();
        self.dropped = false;
        self.state.draft_sent();
        crate::meeting::sent(self);
        self.state.files.clear();
        self.state.compacted = false;
        self.refold();
        self.to_end = true;
        true
    }

    /// The person answers a question of the open conversation.
    pub fn answer(&mut self, question: &str, choice: &str) {
        let requests = self.state.answer(question, choice);
        self.send_all(requests);
    }

    /// The person answers a question on a card of Today, which may be of any conversation.
    pub fn answer_in(&mut self, bot: &str, conversation: &str, question: &str, choice: &str) {
        let requests = self.state.answer_in(bot, conversation, question, choice);
        self.send_all(requests);
    }

    /// The person takes a message out of the queue.
    pub fn remove_queued(&mut self, nonce: &str) {
        let requests = self.state.remove_queued(nonce);
        self.send_all(requests);
    }

    /// Escape denies the question that waits (the first one, when it has a Deny), else stops a
    /// bot that works. True when it did one of them. A pane or the panel beside the conversation is
    /// shut first. A list, the sheet and a pane over the conversation are overlays: weft gives them
    /// the key first.
    pub fn escape(&mut self) -> bool {
        if crate::meeting::escape(self) {
            return true;
        }
        if crate::changes::escape(self) || crate::pane::escape(self) {
            return true;
        }
        if self.filmstrip.open {
            crate::filmstrip::close(self);
            return true;
        }
        if crate::talk_back::escape(self) {
            return true;
        }
        if self.screen.of_bot() && self.voice_ptt.is_active() {
            self.cancel_voice_ptt();
            return true;
        }
        if crate::panel::close(self) {
            return true;
        }
        if self.screen != Screen::Chat {
            return false;
        }
        if let Some(question) = self.state.questions.first()
            && question.options.iter().any(|o| o == "Deny")
        {
            let id = question.question.clone();
            self.answer(&id, "Deny");
            return true;
        }
        let working = self.working();
        self.stop();
        working
    }

    /// The open bot's chat is where the person can read it: on the sheet, with nothing over it.
    pub fn chat_in_sight(&self) -> bool {
        self.screen.of_bot() && !crate::panel::over_chat(self)
    }

    /// A dialog is open over the window: nothing under it takes a key. Every dialog that `view`
    /// draws over the chat is named here, and only here; one of a page in the panel goes with it.
    pub fn modal(&self) -> bool {
        self.addons.sheet.is_some()
            || self.rooms.dialog.is_some()
            || self.deleting.is_some()
            || crate::call_pictures::is_large(self)
            || self.tables.is_large()
            || crate::meeting::asks(self)
    }

    /// ⌘Enter allows the question that waits once: a chord, so that a stray Enter cannot approve.
    /// It allows only what is in sight. True when there was one to allow.
    pub fn approve(&mut self) -> bool {
        // The sidebar of a narrow window lies over the chat too.
        let over = self.drawer || self.routines.ask.is_some() || crate::palette::covered(self);
        if !self.chat_in_sight() || over {
            return false;
        }
        let Some(question) = self.state.questions.first() else {
            return false;
        };
        if !question.options.iter().any(|o| o == "Approve") || question.secret.is_some() {
            return false;
        }
        let id = question.question.clone();
        self.answer(&id, "Approve");
        true
    }

    /// A key pressed in the message box, before the box reads it: the list of a `/` has the keys
    /// that choose in it, ⌘Enter allows the question that waits (else the box's own ⌘Enter sends),
    /// ⌥Enter puts the message into the turn that runs.
    pub fn composer_key(&mut self, act: &mut Act, ev: &KeyEvent) -> bool {
        if crate::slash::key(self, act, ev) || crate::at_files::key(self, act, ev) {
            return true;
        }
        if ev.key != "Enter" {
            return false;
        }
        let m = ev.mods;
        if m.shift || m.ctrl {
            return false;
        }
        if m.cmd && !m.alt {
            return self.approve();
        }
        if m.alt && !m.cmd {
            if self.submit(true) {
                crate::talk::to_end(self, act);
            }
            return true;
        }
        false
    }

    /// The person stops the turn that runs.
    pub fn stop(&mut self) {
        if self.working() {
            let requests = self.state.stop();
            self.send_all(requests);
        }
    }

    /// The person stops one helper of `bot`'s running turn; the turn goes on.
    pub fn stop_helper(&mut self, bot: &str, conversation: &str, agent: &str) {
        let key = crate::helpers::stop_key(bot, agent);
        let requests = self.state.stop_helper(&key, bot, conversation, agent);
        self.send_all(requests);
    }

    /// The bot `by` places from the open one in the sidebar's order, as ⌘[ and ⌘] go.
    pub fn step(&mut self, by: i32) {
        let target = {
            let list = nav::shown_bots(&self.state.bots, &self.state.projects);
            let from = self.state.open.as_ref().map(|o| o.bot.as_str());
            nav::step_bot(&list, from, by).map(|b| b.id.clone())
        };
        if let Some(id) = target {
            self.open_keeping_page(&id);
        }
    }

    /// The bot at place `n` (from 1) of the sidebar's order, as ⌘1 to ⌘9 go.
    pub fn nth(&mut self, n: usize) {
        let target = nav::shown_bots(&self.state.bots, &self.state.projects)
            .get(n.wrapping_sub(1))
            .map(|b| b.id.clone());
        if let Some(id) = target {
            self.open_keeping_page(&id);
        }
    }

    /// Whether the message `id` was written on a different day from the one before it.
    pub fn first_of_day(&self, id: i64) -> bool {
        self.days.contains(&id)
    }

    /// When a message was sent, short: the clock, with the day first for the first of a day.
    pub fn said_at(&self, item: &Item) -> Option<String> {
        let Item::User(said) = item else { return None };
        let at = said.at?;
        let clock = self.zone.clock(at);
        Some(if self.first_of_day(said.id) {
            format!("{} {clock}", crate::times::day(&self.zone, at, self.now))
        } else {
            clock
        })
    }

    pub fn connected(&self) -> bool {
        self.state.connection == Connection::Connected
    }
}

/// How many replies' Markdown are kept before the ones drawn longest ago are let go.
const REPLIES_KEPT: usize = 128;

/// The Markdown of replies by the id of their message. A conversation of thousands of messages
/// draws a screenful at a time, so only the replies drawn lately are kept; one that scrolls into
/// view again is parsed again.
#[derive(Default)]
pub struct Replies {
    kept: HashMap<i64, (u64, Markdown<App>)>,
    tick: u64,
}

impl Replies {
    /// The Markdown of reply `id`, made by `make` when there is none.
    pub fn get(&mut self, id: i64, make: impl FnOnce() -> Markdown<App>) -> &mut Markdown<App> {
        self.tick += 1;
        if !self.kept.contains_key(&id) && self.kept.len() >= 2 * REPLIES_KEPT {
            let mut ticks: Vec<u64> = self.kept.values().map(|(t, _)| *t).collect();
            ticks.sort_unstable();
            let oldest_kept = ticks[ticks.len() - REPLIES_KEPT];
            self.kept.retain(|_, (t, _)| *t >= oldest_kept);
        }
        let entry = self.kept.entry(id).or_insert_with(|| (0, make()));
        entry.0 = self.tick;
        &mut entry.1
    }

    pub fn clear(&mut self) {
        self.kept.clear();
    }

    pub fn len(&self) -> usize {
        self.kept.len()
    }

    pub fn is_empty(&self) -> bool {
        self.kept.is_empty()
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.voice_ptt.cancel();
        self.voice.stop();
        self.bridge.stop();
    }
}

/// A link of a reply is opened in the browser, as the page lets it (`web` in `Markdown.ts`): an
/// address with `http:`, `https:` or `mailto:`; any other goes nowhere.
pub fn open_link(act: &mut Act, url: &str) {
    let scheme = url.split_once(':').map_or("", |(scheme, _)| scheme);
    if ["http", "https", "mailto"]
        .iter()
        .any(|s| scheme.eq_ignore_ascii_case(s))
    {
        act.open_url(url);
    }
}

/// The system's clock, in Unix milliseconds.
pub fn system_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// A moment for pictures and tests, so that "Today" and the clock read the same every time.
pub fn picture_now() -> i64 {
    Fixed(0).ms(2026, 11, 30, 21, 45)
}
