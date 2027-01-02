//! Quick Ask (PROTOCOL.md, "Quick Ask"; `QuickAsk.tsx`, `quick.ts`): a
//! global shortcut, or "Quick Ask…" in the menu bar, opens a small window over any app, to ask a
//! bot at once. A bot, one box and Send; the answer comes in the same window, with the card of a
//! question the bot raises, Copy, and "Open in Bate" goes on in the main window. What is written
//! and not sent is kept for the next time. "Ask Bate" in the Services menu of any app (`services`)
//! opens it with the text or the files chosen there ([`handed`]). Until the person has answered
//! it, a chat offers once to set a shortcut ([`offer`]).
//!
//! Two halves. The main window's [`Hold`] keeps the shortcut the service keeps (`get_quick_ask`)
//! with the system, through [`Keys`], and opens or puts away the panel when it is pressed. The
//! panel is a window of its own (weft's `Window`) over a second [`App`] with a connection of its
//! own to the service and a [`Panel`] for what only it knows; the view is [`view`].
//!
//! The panel is a window with no frame at a
//! status level, so that it shows over the windows of every app and a full-screen one's; it does
//! not take Bate forward (the app in front stays the active one, and keeps its window), it opens on
//! the screen the pointer is on, and it goes away when another window or app is clicked, unless the
//! question is on its way ([`busy`]). It takes no
//! selection and no screenshot of its own: the service's `quick_context` and `quick_shot` do,
//! through Bate Helper, and the window asks for them as the page does.

use crate::app::{App, Screen};
use crate::ask;
use crate::attach;
use crate::chat::{CheckResult, Item};
use crate::controls::{self, Tip, words};
use crate::forms::{self, Kind};
use crate::icons::Glyph;
use crate::resource::{Failure, Resource};
use crate::reveal;
use crate::settings::{Section, run_key};
use crate::settings_quick::display;
use crate::state::{Bot, Open};
use crate::text_size;
use crate::tokens::*;
use crate::view::{BOX_WORDS, message_box};
use proto::quick::Shortcut;
use serde::Deserialize;
use serde_json::json;
use std::any::Any;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use weft::{
    Act, Align, Anchor, Cx, El, ImageFit, Justify, KeyEvent, Picture, Proxy, Role, Runtime, Window,
    WindowLevel, WindowPlace, col, el, row, text, text_area,
};

type V = El<App>;

/// The panel's size in logical points; the view fills it and does not ask for another.
pub const WIDTH: f32 = 560.0;
pub const HEIGHT: f32 = 340.0;

/// Key of the 1-click follow-up refinement chip row shown once a Quick Ask answer finishes.
pub const REFINEMENTS_ROW: &str = "quick-refinements";

/// 1-click follow-up refinement chips shown once an answer finishes: `(key suffix, label, prompt)`.
pub const REFINEMENTS: &[(&str, &str, &str)] = &[
    ("shorter", "Shorter", "Make that shorter and more concise."),
    (
        "deeper",
        "Deeper",
        "Go deeper with more detail and concrete specifics.",
    ),
    (
        "simpler",
        "Simpler",
        "Explain that more simply in plain language.",
    ),
];

/// Requests ready to be made of the selected text: `(key suffix, label, question)`. A press only
/// fills in the question, which the person can change before it goes.
pub const REQUESTS: &[(&str, &str, &str)] = &[
    (
        "spelling",
        "Fix spelling",
        "Fix the spelling and grammar. Change nothing else.",
    ),
    ("shorter", "Shorter", "Make this shorter."),
    ("translate", "Translate", "Translate this into English."),
];

/// What goes with a question about selected text, so that an answer can take its place as it is.
pub const TEXT_ALONE: &str = "If this asks for a new version of the selected text, answer with that text alone, as plain text: no remarks, no quotation marks around it, no code fence.";

/// The most files the panel takes for one question.
pub const MOST_FILES: usize = 20;
/// The most characters of text another app hands over. As a block quote, with every character
/// written as JSON, they stay under the 1 MiB a line to the service may be.
pub const MOST_TEXT: usize = 100_000;
/// How long Enter sends nothing once something is handed over, and after each Enter in that time
/// (milliseconds): the Return that chose the menu item may still be held, and comes again and again.
/// It is longer where the person has keys repeat later or slower: by this much over their setting.
const ENTER_WAITS: i64 = 1000;
const ENTER_COMES_AGAIN: i64 = 500;
const ENTER_MARGIN: i64 = 300;
/// How many rows of what goes with the question are seen at once: half a row shows there are more.
const ROWS_SEEN: f32 = 2.5;

/// What the service keeps for Quick Ask, as the main window reads it.
pub(crate) const KEPT: &str = "shell:quick";
/// What the panel opens with.
const CONTEXT: &str = "quick:context";
/// The screenshot the panel asks for.
const SHOT: &str = "quick:shot";
/// The part of the screen the person draws a box round, which the main window asks for.
const PART: &str = "quick:part";
/// How long the box may take: Bate Helper takes it away after 9 minutes.
const DRAWING_WAITS: Duration = Duration::from_secs(9 * 60 + 30);
/// How long the answer may take once the box is to go.
const STOP_WAITS: Duration = Duration::from_secs(5);
/// The value of "Part of the screen…" among the windows a picture can be of.
const A_PART: &str = "part";
/// How high the small picture of that part is, and the widest it gets.
const PART_H: f32 = 48.0;
const PART_W: f32 = 120.0;
/// The answer going into the place of the selected text.
const REPLACE: &str = "quick:replace";

/// What the service keeps of Quick Ask (`get_quick_ask`).
#[derive(Debug, Deserialize)]
struct Kept {
    shortcut: Option<String>,
    #[serde(default)]
    selection: bool,
    #[serde(default)]
    screenshot: bool,
}

/// The shortcuts the offer tries, in order: the first one the system gives is suggested. None of
/// them is one macOS assigns by itself.
const SUGGESTED: &[&str] = &["Alt+Shift+Space", "Ctrl+Shift+Space", "Ctrl+Alt+B"];

/// The offer of a shortcut, as far as it has got.
#[derive(Default)]
struct Offer {
    /// The person has set a shortcut or said no: never offered again.
    answered: bool,
    /// The free shortcut to suggest, once the system was tried; `Some(None)`: none was free.
    suggested: Option<Option<Shortcut>>,
}

/// A question written in the panel and not sent, and the bot it is for.
#[derive(Default)]
struct Draft {
    text: String,
    bot: Option<String>,
}

/// The draft of the main window, which each panel writes to.
type KeptDraft = Arc<Mutex<Draft>>;

fn locked(draft: &KeptDraft) -> std::sync::MutexGuard<'_, Draft> {
    draft.lock().unwrap_or_else(|e| e.into_inner())
}

/// What another app handed to Bate to ask about: text, or files.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Handed {
    pub text: String,
    /// There was more text than [`MOST_TEXT`].
    pub cut: bool,
    pub files: Vec<PathBuf>,
}

impl Handed {
    fn add(&mut self, more: Handed) {
        let (text, cut) = joined(&self.text, &more.text);
        self.text = text;
        self.cut |= more.cut || cut;
        self.files.extend(more.files);
    }
}

/// One text after the other, and whether that is more than goes with one question.
fn joined(before: &str, after: &str) -> (String, bool) {
    let gap = if before.is_empty() || after.is_empty() {
        ""
    } else {
        "\n\n"
    };
    let parts = [before, gap, after];
    let mut chars = parts.iter().flat_map(|part| part.chars());
    let text = chars.by_ref().take(MOST_TEXT).collect();
    (text, chars.next().is_some())
}

// ---- The shortcut ----

/// Something that holds a key for the whole system, until it is let go. What it keeps is never
/// read: dropping it is what lets the key go.
pub struct Held {
    _kept: Box<dyn Any>,
}

impl Held {
    fn new(kept: impl Any) -> Held {
        Held {
            _kept: Box::new(kept),
        }
    }
}

/// What a press of the key does: called on the main thread, in the window's loop.
pub type Press = Box<dyn Fn() + Send + Sync>;

/// A chord goes down or its key comes up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Down,
    Up,
}

/// What a chord does when it goes down and when its key comes up, with the time of the edge in
/// milliseconds on a clock of the program's own: called on the main thread, in the window's loop.
pub type Edges = Box<dyn Fn(Edge, u64) + Send + Sync>;

/// What the window asks of the system about its shortcut: a trait, as the voice is, so that a test
/// puts [`RecordedKeys`] in place of the system's and no key of the machine is taken.
pub trait Keys {
    /// Takes `shortcut` from the system for as long as the answer is kept. `Err` with the system's
    /// reason when it cannot (another app holds the key).
    fn hold(&mut self, shortcut: &Shortcut, press: Press) -> Result<Held, String> {
        self.hold_edges(
            shortcut,
            Box::new(move |edge, _| {
                if edge == Edge::Down {
                    press();
                }
            }),
        )
    }

    /// `hold`, for a key that is told when it goes down and when it comes up (hold to talk).
    fn hold_edges(&mut self, shortcut: &Shortcut, on: Edges) -> Result<Held, String>;

    /// Takes Escape from every app, for as long as the answer is kept: alone, or pressed while the
    /// modifiers of `with` are down, which the system takes for another chord.
    fn hold_escape(&mut self, with: Option<&Shortcut>, press: Press) -> Result<Held, String>;
}

/// `Ctrl+Alt+Space` as the key event the system's hot key is registered by.
pub fn event_of(shortcut: &Shortcut) -> KeyEvent {
    let text = shortcut.to_string();
    let mut parts: Vec<&str> = text.split('+').collect();
    let key = parts.pop().unwrap_or_default();
    let mut event = KeyEvent::new(key);
    for modifier in parts {
        event = match modifier {
            "Ctrl" => event.ctrl(),
            "Alt" => event.alt(),
            "Shift" => event.shift(),
            _ => event.cmd(),
        };
    }
    event
}

/// `Ctrl+Alt+Space` in weft's chord syntax (`ctrl+alt+space`): what `Runtime::register_hotkey` and
/// `Shortcuts::bind` read.
pub fn weft_chord(shortcut: &Shortcut) -> String {
    shortcut.to_string().to_lowercase()
}

/// The system's own: a hot key of the whole machine (Carbon's, through weft), which needs no
/// permission and works whichever app is in front.
pub struct SystemKeys;

impl Keys for SystemKeys {
    fn hold_edges(&mut self, shortcut: &Shortcut, on: Edges) -> Result<Held, String> {
        weft_platform::register_hotkey_events(&event_of(shortcut), move |event| {
            let edge = match event {
                weft_platform::HotKeyEvent::Pressed => Edge::Down,
                weft_platform::HotKeyEvent::Released => Edge::Up,
            };
            on(edge, now_ms());
        })
        .map(Held::new)
        .map_err(|why| {
            if why.contains("already holds") {
                format!(
                    "{} is used by another app or by macOS: choose another",
                    display(&shortcut.to_string())
                )
            } else {
                format!(
                    "{} could not be taken: {why}",
                    display(&shortcut.to_string())
                )
            }
        })
    }

    fn hold_escape(&mut self, with: Option<&Shortcut>, press: Press) -> Result<Held, String> {
        let mut escape = KeyEvent::new("Escape");
        if let Some(chord) = with {
            escape.mods = event_of(chord).mods;
        }
        weft_platform::register_hotkey(&escape, press).map(Held::new)
    }
}

/// Milliseconds since the program first asked, on a clock that only goes forward.
fn now_ms() -> u64 {
    static START: std::sync::LazyLock<std::time::Instant> =
        std::sync::LazyLock::new(std::time::Instant::now);
    START.elapsed().as_millis() as u64
}

/// Takes no key of the system: for a window nobody sits at (a picture, a script).
pub struct NoKeys;

impl Keys for NoKeys {
    fn hold_edges(&mut self, _: &Shortcut, _: Edges) -> Result<Held, String> {
        Ok(Held::new(()))
    }

    fn hold_escape(&mut self, _: Option<&Shortcut>, _: Press) -> Result<Held, String> {
        Ok(Held::new(()))
    }
}

/// What a [`RecordedKeys`] holds.
#[derive(Default)]
struct Taken {
    /// The chords held now, in weft's syntax, each with what its press does.
    held: Vec<(u64, String, Arc<Edges>)>,
    /// The chords another app holds.
    refused: Vec<String>,
    next: u64,
}

/// Keeps the keys it is asked for instead of taking them from the system, and lets a test press
/// one. Clones share what they hold, so a test keeps one and gives the window the other.
#[derive(Clone, Default)]
pub struct RecordedKeys(Arc<Mutex<Taken>>);

struct Guard(Arc<Mutex<Taken>>, u64);

impl Drop for Guard {
    fn drop(&mut self) {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .held
            .retain(|(id, ..)| *id != self.1);
    }
}

impl RecordedKeys {
    fn lock(&self) -> std::sync::MutexGuard<'_, Taken> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn keep(&self, chord: String, on: Edges) -> Held {
        let mut taken = self.lock();
        taken.next += 1;
        let id = taken.next;
        taken.held.push((id, chord, Arc::new(on)));
        Held::new(Guard(Arc::clone(&self.0), id))
    }

    /// The chords held now, in weft's syntax.
    pub fn held(&self) -> Vec<String> {
        self.lock().held.iter().map(|(_, c, _)| c.clone()).collect()
    }

    /// Another app holds `chord` (weft's syntax): asking for it is refused.
    pub fn refuse(&self, chord: &str) {
        self.lock().refused.push(chord.to_owned());
    }

    /// The chord is free again: asking for it is not refused.
    pub fn allow(&self, chord: &str) {
        self.lock().refused.retain(|c| c != chord);
    }

    /// The person presses `chord`, which must be held.
    pub fn press(&self, chord: &str) {
        self.edge(chord, Edge::Down, 0);
    }

    /// The person presses `chord` at `at_ms` (a time of the test's own), or lets its key go.
    pub fn edge(&self, chord: &str, edge: Edge, at_ms: u64) {
        let call = self
            .lock()
            .held
            .iter()
            .find(|(_, c, _)| c == chord)
            .map(|(.., press)| Arc::clone(press))
            .unwrap_or_else(|| panic!("{chord} is not held"));
        call(edge, at_ms);
    }
}

impl Keys for RecordedKeys {
    fn hold_edges(&mut self, shortcut: &Shortcut, on: Edges) -> Result<Held, String> {
        let chord = weft_chord(shortcut);
        let taken = self.lock();
        if taken.refused.contains(&chord) || taken.held.iter().any(|(_, c, _)| *c == chord) {
            return Err(format!(
                "{} is used by another app or by macOS: choose another",
                display(&shortcut.to_string())
            ));
        }
        drop(taken);
        Ok(self.keep(chord, on))
    }

    fn hold_escape(&mut self, with: Option<&Shortcut>, press: Press) -> Result<Held, String> {
        let on = move |edge, _| {
            if edge == Edge::Down {
                press();
            }
        };
        let chord = with.map(weft_chord).unwrap_or_default();
        let modifiers = chord.rfind('+').map_or("", |at| &chord[..=at]);
        Ok(self.keep(format!("{modifiers}escape"), Box::new(on)))
    }
}

/// The main window's side: the shortcut it holds and the panel it opens.
pub struct Hold {
    pub(crate) keys: Box<dyn Keys>,
    /// The shortcut held, as the service writes it, and the system's hold on it.
    held: Option<(String, Held)>,
    /// A shortcut was sent to be saved and the service has not said how that went.
    pub(crate) saving: bool,
    /// How many replies of `get_quick_ask` were looked at.
    seen: u64,
    /// `get_quick_ask` was asked and not yet answered: the talk key waits for the answer, so it
    /// never takes a chord Quick Ask is about to hold.
    waiting: bool,
    /// Settings has asked again for the key since it was opened (the page does, once a page).
    rechecked: bool,
    /// The panel, once it has been opened: it is not shown until it is open.
    window: Option<Rc<Window<App>>>,
    /// Where the order of the bots used and the offer's answer are kept; none keeps nothing.
    home: Option<PathBuf>,
    draft: KeptDraft,
    /// What came from other apps and no panel has shown.
    handed: Handed,
    /// The panel has made way for a box to be drawn on the screen: Escape is held meanwhile, for
    /// the keys may be another app's.
    drawing: Option<Drawing>,
    /// How many boxes were asked for.
    turn: u64,
    offer: Offer,
}

impl Default for Hold {
    fn default() -> Hold {
        Hold {
            keys: Box::new(NoKeys),
            held: None,
            saving: false,
            seen: 0,
            waiting: false,
            rechecked: false,
            window: None,
            home: None,
            draft: KeptDraft::default(),
            handed: Handed::default(),
            drawing: None,
            turn: 0,
            offer: Offer::default(),
        }
    }
}

impl Hold {
    /// The system's keys, or another's.
    pub fn set_keys(&mut self, keys: Box<dyn Keys>) {
        self.keys = keys;
        self.held = None;
    }

    /// The folder in which the order of the bots used and the offer's answer are kept.
    pub fn keep_in(&mut self, home: PathBuf) {
        self.offer.answered = answered_file(&home).exists();
        self.home = Some(home);
    }

    /// The shortcut held now, as the service writes it.
    pub fn shortcut(&self) -> Option<&str> {
        self.held.as_ref().map(|(text, _)| text.as_str())
    }

    /// Whether the service has not yet said which shortcut Quick Ask has.
    pub fn waiting(&self) -> bool {
        self.waiting
    }

    /// Whether the panel is open.
    pub fn is_open(&self) -> bool {
        self.window.as_ref().is_some_and(|w| w.is_open())
    }

    /// The panel's window, while it has been opened and not let go.
    pub fn window(&self) -> Option<Rc<Window<App>>> {
        self.window.clone()
    }
}

/// Makes `shortcut` (the service's text, `Ctrl+Alt+Space`) the one that opens the panel, or none.
/// The new key is taken before the old one is let go, so a refused key leaves the old one working.
pub fn hold(app: &mut App, shortcut: Option<&str>) -> Result<(), String> {
    let done = take(app, shortcut);
    // The talk key yields the chord to Quick Ask, and has it back when Quick Ask lets it go.
    crate::settings_voice::sync(app);
    done
}

fn take(app: &mut App, shortcut: Option<&str>) -> Result<(), String> {
    let wanted = shortcut.map(Shortcut::parse).transpose()?;
    let wanted_text = wanted.map(|s| s.to_string());
    let quick = &mut app.shell.quick;
    if quick.shortcut() == wanted_text.as_deref() {
        return Ok(());
    }
    // Quick Ask comes first: the keys for speaking let go of a chord Quick Ask asks for.
    app.shell.talk.release();
    app.shell.anywhere.release();
    let fresh = match wanted {
        Some(shortcut) => {
            let proxy = app
                .proxy()
                .cloned()
                .ok_or("the window is not ready for a shortcut yet")?;
            let press: Press = Box::new(move || proxy.send(toggle));
            let held = app.shell.quick.keys.hold(&shortcut, press)?;
            Some((shortcut.to_string(), held))
        }
        None => None,
    };
    app.shell.quick.held = fresh;
    Ok(())
}

/// Opens the panel, or puts it away when it is up: what the shortcut does. One whose question is on
/// its way stays.
pub fn toggle(app: &mut App, act: &mut Act) {
    if app.shell.quick.drawing.is_some() {
        return stop_drawing(app, act);
    }
    let up = app.shell.quick.window.as_ref().filter(|w| w.is_open());
    if up.is_some_and(|window| busy(window.runtime().state())) {
        return;
    }
    if !put_away(app, act) {
        open(app, act);
    }
}

/// Closes the panel; false when it is not up.
fn put_away(app: &mut App, act: &mut Act) -> bool {
    let window = app.shell.quick.window.take().filter(|w| w.is_open());
    if let Some(window) = &window {
        act.close_window(window.id());
    }
    window.is_some()
}

/// Opens the panel, unless it is up: what "Quick Ask…" of the menu bar does, with a shortcut or
/// without one.
pub fn open(app: &mut App, act: &mut Act) {
    if !app.shell.quick.is_open() && app.shell.quick.drawing.is_none() {
        open_with(app, act, Handed::default());
    }
}

fn open_with(app: &mut App, act: &mut Act, what: Handed) {
    let Some(main) = app.proxy().cloned() else {
        return;
    };
    let window = panel(app, main);
    window.runtime().update(|app, _| take_up(app, what));
    act.open_window(&window);
    app.shell.quick.window = Some(window);
}

/// Another app handed `what` to Bate: the panel shows it, and nothing is sent. While no bot can
/// answer (the service is not there yet, there is no bot, the first run is to be done) it is kept,
/// and the main window shows what is missing.
pub fn handed(app: &mut App, act: &mut Act, what: Handed) {
    app.shell.quick.handed.add(what);
    if !can_ask(app) {
        act.show_main_window();
    }
    // A panel asked for in this turn is open in the next.
    app.later(show_handed);
}

/// A bot is there to be asked, and can answer.
fn can_ask(app: &App) -> bool {
    app.connected() && !app.state.bots.is_empty() && crate::first_run::needed(app) == Some(false)
}

/// What came goes into the panel, which opens for it unless it is up.
fn show_handed(app: &mut App, act: &mut Act) {
    let quick = &app.shell.quick;
    if quick.handed == Handed::default() || quick.drawing.is_some() || !can_ask(app) {
        return;
    }
    let what = std::mem::take(&mut app.shell.quick.handed);
    match app.shell.quick.window.as_ref().filter(|w| w.is_open()) {
        Some(window) => {
            let proxy = window.runtime().proxy();
            proxy.send(move |app: &mut App, _| take_up(app, what));
        }
        None => open_with(app, act, what),
    }
}

/// The box is being drawn: where its answer comes, and Escape while it does.
struct Drawing {
    turn: u64,
    /// The person went back: a picture that was being made already is not taken.
    stopped: bool,
    _escape: Option<Held>,
}

fn part_key(turn: u64) -> String {
    format!("{PART}:{turn}")
}

/// What the panel waits for cannot come any more.
const LOST: &str = "The connection to the service was lost.";

fn gone(app: &App) -> bool {
    !app.connected() || !app.bridge().is_up()
}

/// The panel makes way, and the person draws a box round a part of the screen: [`back`] brings the
/// panel back as it was, with what came of it.
fn draw(app: &mut App, act: &mut Act) {
    let quick = &app.shell.quick;
    let Some(window) = quick.window.clone().filter(|w| w.is_open()) else {
        return;
    };
    if gone(app) {
        window
            .runtime()
            .update(|app, _| take_part(app, Err(LOST.into())));
        return;
    }
    act.close_window(window.id());
    let escape = app.proxy().cloned().and_then(|proxy| {
        let press: Press = Box::new(move || proxy.send(stop_drawing));
        app.shell.quick.keys.hold_escape(None, press).ok()
    });
    let quick = &mut app.shell.quick;
    quick.turn += 1;
    let turn = quick.turn;
    quick.drawing = Some(Drawing {
        turn,
        stopped: false,
        _escape: escape,
    });
    app.run(&part_key(turn), "quick_area", json!({}), &[]);
    give_up_after(app, turn, DRAWING_WAITS);
}

/// No box is drawn after all: the service then answers what the panel waits for.
fn stop_drawing(app: &mut App, act: &mut Act) {
    let Some(drawing) = &mut app.shell.quick.drawing else {
        return;
    };
    drawing.stopped = true;
    let turn = drawing.turn;
    app.run("quick:stop", "quick_area_stop", json!({}), &[]);
    if !drawn(app, act) {
        give_up_after(app, turn, STOP_WAITS);
    }
}

/// Escape is not held for ever for an answer that does not come.
fn give_up_after(app: &App, turn: u64, wait: Duration) {
    let Some(proxy) = app.proxy().cloned() else {
        return;
    };
    // Not a timer of the window's, which stands still while that is closed.
    std::thread::spawn(move || {
        std::thread::sleep(wait);
        proxy.send(move |app: &mut App, act| {
            if app.shell.quick.drawing.as_ref().map(|d| d.turn) == Some(turn) {
                give_up_drawing(app, act);
            }
        });
    });
}

/// No answer came in time: the panel is back without a picture.
pub fn give_up_drawing(app: &mut App, act: &mut Act) {
    app.run("quick:stop", "quick_area_stop", json!({}), &[]);
    let why = "Bate Helper did not answer: no picture was taken.".to_owned();
    back(app, act, Err(why));
}

/// The panel is back once the service has answered: with the picture, without one, or with why
/// there is none. False while nothing was waited for, or still is.
fn drawn(app: &mut App, act: &mut Act) -> bool {
    let drawing = app.shell.quick.drawing.as_ref();
    let key = drawing.map(|d| part_key(d.turn));
    // A picture that came after its turn was over is nobody's.
    let saves = &mut app.state.pages.saves;
    saves.forget_outputs(PART, key.as_deref());
    let (Some(drawing), Some(key)) = (drawing, key) else {
        return false;
    };
    let saves = &app.state.pages.saves;
    let what = if gone(app) {
        Err(LOST.to_owned())
    } else if saves.busy(&key) {
        return false;
    } else if drawing.stopped {
        Ok(None)
    } else if let Some(why) = saves.error(&key) {
        Err(why.to_owned())
    } else if let Some(answer) = saves.output(&key) {
        Ok(answer["picture"].as_str().and_then(proto::base64::decode))
    } else {
        // Another connection has begun, which knows nothing of it.
        Err(LOST.to_owned())
    };
    back(app, act, what);
    true
}

fn back(app: &mut App, act: &mut Act, what: Result<Option<Vec<u8>>, String>) {
    app.state.unwatch(PART);
    app.shell.quick.drawing = None;
    if let Some(window) = app.shell.quick.window.clone() {
        window.runtime().update(|app, _| take_part(app, what));
        act.open_window(&window);
    }
    // The panel asked for in this turn is open in the next.
    app.later(show_handed);
}

/// Closes the panel. What it held goes with it, a picture of the screen most of all.
fn close(app: &App, act: &mut Act) {
    act.close();
    let_go(app);
}

/// The main window lets go of a panel that has closed, but for one that only makes way for a box.
fn let_go(app: &App) {
    if let Some(main) = &panel_of(app).main {
        main.send(|app: &mut App, _| {
            let quick = &mut app.shell.quick;
            if quick.drawing.is_none() {
                quick.window.take_if(|window| !window.is_open());
            }
        });
    }
}

/// What the panel's runtime needs before it opens: the colours, the lines of its connection
/// through its `Proxy`, and Esc.
fn prepare(rt: &mut Runtime<App>) {
    rt.set_themes(theme(weft::Scheme::Light), theme(weft::Scheme::Dark));
    crate::window::chosen_look(rt);
    let proxy = rt.proxy();
    rt.state().set_proxy(proxy.clone());
    rt.state().bridge().on_lines(move || {
        proxy.send(|app: &mut App, act| app.take_in(act));
    });
    rt.on_key_window(|app: &mut App, act, ev: &KeyEvent| {
        if ev.key == "Escape" {
            escape(app, act);
            return true;
        }
        false
    });
}

/// The question is on its way, and would be lost with the panel: a window that is closed hears no
/// more of its files, its picture or a refusal. Without the service there is nothing to wait for.
fn busy(app: &App) -> bool {
    let stage = panel_of(app).stage;
    app.connected() && !matches!(stage, Stage::Writing | Stage::Asked)
}

/// Esc closes the panel, whatever has the focus; a question that is open stays open in Bate. While
/// files go to the bot it stops them, and the question is written again with all it had. The moment
/// after that, until the question is asked, it does nothing.
fn escape(app: &mut App, act: &mut Act) {
    if !busy(app) {
        close(app, act);
    } else if panel_of(app).stage == Stage::Attaching {
        let gone = |id: u64| {
            let file = app.state.files.iter().find(|f| f.id == id);
            file.is_some_and(|f| f.path.is_some())
        };
        let files = panel_of(app).files.iter().map(|(id, _)| *id);
        let waiting: Vec<u64> = files.filter(|id| !gone(*id)).collect();
        app.state.stop_files();
        for id in waiting {
            app.state.hold_file(id);
        }
        panel_mut(app).stage = Stage::Writing;
        go_on(app);
    }
}

/// Where the panel goes: its top edge, in the middle of the width, a sixth of the pointer's screen
/// down.
pub const PLACE: WindowPlace = WindowPlace::PointerScreenAnchored {
    anchor: Anchor::TOP,
    x: 0.5,
    y: 1.0 / 6.0,
};

/// The panel's window: a connection to the service of its own, and nothing from the last time. A
/// panel with no frame over every other window, which does not bring Bate forward, opens on the
/// pointer's screen and closes when the person goes elsewhere while it is not [`busy`] (it is made
/// again the next time, with what was written and not sent: see [`toggle`]).
fn panel(of: &App, main: Proxy<App>) -> Rc<Window<App>> {
    let mut app = of.sibling();
    let mut panel = Panel::new(Some(main), of.shell.quick.home.clone());
    panel.draft = of.shell.quick.draft.clone();
    {
        let draft = locked(&panel.draft);
        app.text.clone_from(&draft.text);
        panel.picked.clone_from(&draft.bot);
    }
    app.panel = Some(panel);
    let window = Window::new(
        "Quick Ask",
        (WIDTH, HEIGHT),
        app,
        view as fn(&App, &Cx) -> V,
    )
    .level(WindowLevel::Status)
    .borderless()
    .resizable(false)
    .non_activating()
    .place(PLACE)
    .on_focus_lost(|app: &mut App, act| {
        if !busy(app) {
            close(app, act);
        }
    })
    .on_close_request(|app: &mut App, _| {
        let_go(app);
        true
    });
    prepare(&mut window.runtime());
    Rc::new(window)
}

/// The panel's runtime for a picture or a script: nothing of the main window is behind it.
pub fn runtime(mut app: App, size: (f32, f32), scale: f32, dark: bool) -> Runtime<App> {
    app.panel = Some(Panel::new(None, None));
    // The panel shows no screen of the window's.
    app.land = false;
    let view = view as fn(&App, &Cx) -> V;
    let mut rt = Runtime::new_with_fonts(app, view, size, scale, dark, crate::window::fonts());
    prepare(&mut rt);
    rt
}

/// The panel is ready to be drawn as a picture: connected, the bots listed and what it opens with
/// read while the question is written; and once it is sent, the answer is in and the turn is over.
pub fn ready(app: &App) -> bool {
    if !app.connected() || app.state.bots.is_empty() {
        return false;
    }
    let panel = panel_of(app);
    match panel.stage {
        Stage::Writing => panel.context_applied && app.state.idle(),
        Stage::Asked => {
            !panel.pending_followup
                && app.state.idle()
                && !app.state.running
                && !answer_of(&app.state.items).text.is_empty()
        }
        Stage::Attaching | Stage::Making | Stage::Shooting | Stage::Sending => false,
    }
}

/// The question was sent and is not refused: the answer is what the panel shows.
pub fn is_asked(app: &App) -> bool {
    app.panel.as_ref().is_some_and(|p| p.stage == Stage::Asked)
}

/// The question is being written: nothing is sent, or what was sent was refused.
pub fn is_writing(app: &App) -> bool {
    app.panel
        .as_ref()
        .is_some_and(|p| p.stage == Stage::Writing)
}

// ---- What the panel keeps ----

/// What `quick_context` found when the panel opened (`QuickContext` of `quick.ts`).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Context {
    pub quote: Option<String>,
    /// More may be selected than the quote has.
    pub quote_cut: bool,
    /// The number that `quick_replace` takes, while the quote can be replaced where it is.
    pub field: Option<u64>,
    pub quote_error: Option<String>,
    pub windows: Option<Vec<Win>>,
    pub windows_error: Option<String>,
}

/// A window of another app a screenshot can be of.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Win {
    pub id: i64,
    pub app: String,
    pub title: String,
}

/// Where the question has got to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// Being written.
    Writing,
    /// Its files are going to the bot's folder.
    Attaching,
    /// A conversation is being made for it.
    Making,
    /// The picture of the screen is being taken.
    Shooting,
    /// The question is on its way to the service, which may refuse it.
    Sending,
    /// Sent: the answer is shown.
    Asked,
}

/// Where a file that goes with the question comes from.
enum Source {
    Mac(PathBuf),
    /// The part of the screen that was drawn: it is nowhere else until Send.
    Part {
        bytes: Vec<u8>,
        shown: Picture,
        /// How wide and high it is shown.
        size: (f32, f32),
    },
}

/// What the panel keeps: the question as it is written, and what came of it.
pub struct Panel {
    /// The main window, for "Open in Bate"; none in a picture.
    main: Option<Proxy<App>>,
    home: Option<PathBuf>,
    /// The bots asked through Quick Ask, newest first.
    used: Vec<String>,
    /// The bot the person chose; none, and the first of the bots, until they have.
    picked: Option<String>,
    quote: Option<String>,
    /// The quote was handed over by another app, not read where it is selected.
    quote_handed: bool,
    /// The quote is only the beginning of the text.
    quote_cut: bool,
    /// Enter sends nothing until then.
    enter_from: i64,
    /// [`enter_waits`] as it was then.
    enter_waits: (i64, i64),
    /// What was handed over while the question was on its way.
    handed: Handed,
    /// Where each file of the list comes from.
    files: Vec<(u64, Source)>,
    /// The bot in whose folder the files are that have gone.
    files_of: Option<String>,
    /// The selected text the question went with, and the field it can be replaced in: the context
    /// can come after the question has gone without it.
    about: Option<(String, Option<u64>)>,
    /// A screenshot goes with the question: of the screen (empty) or of a window (its id).
    shot: Option<String>,
    context_asked: bool,
    context_applied: bool,
    stage: Stage,
    /// The conversation the question started: the frames of no other one are the panel's.
    asked: Option<(String, String)>,
    /// The question as it was sent, and the nonce it went with.
    sent_text: String,
    nonce: String,
    /// A follow-up refinement prompt was just sent and its user entry has not arrived yet.
    pending_followup: bool,
    paths: Vec<String>,
    error: Option<String>,
    draft: KeptDraft,
}

impl Panel {
    fn new(main: Option<Proxy<App>>, home: Option<PathBuf>) -> Panel {
        let used = home.as_deref().map(load_used).unwrap_or_default();
        Panel {
            main,
            home,
            used,
            picked: None,
            quote: None,
            quote_handed: false,
            quote_cut: false,
            enter_from: 0,
            enter_waits: (ENTER_WAITS, ENTER_COMES_AGAIN),
            handed: Handed::default(),
            files: Vec::new(),
            files_of: None,
            about: None,
            shot: None,
            context_asked: false,
            context_applied: false,
            stage: Stage::Writing,
            asked: None,
            sent_text: String::new(),
            nonce: String::new(),
            pending_followup: false,
            paths: Vec::new(),
            error: None,
            draft: KeptDraft::default(),
        }
    }
}

/// The file in `home` that keeps the order of the bots used.
fn used_file(home: &std::path::Path) -> PathBuf {
    home.join("quick-bots.json")
}

fn load_used(home: &std::path::Path) -> Vec<String> {
    std::fs::read_to_string(used_file(home))
        .ok()
        .and_then(|text| serde_json::from_str::<Vec<String>>(&text).ok())
        .unwrap_or_default()
}

fn save_used(home: &std::path::Path, ids: &[String]) {
    // A store that cannot be written only means the order is not kept.
    if std::fs::create_dir_all(home).is_ok() {
        let _ = std::fs::write(used_file(home), json!(ids).to_string());
    }
}

// ---- The rules (`quick.ts`) ----

/// What is sent: the question, then the quoted text as a block quote, then the files as the chat
/// lists them (`Attached:` and a line for each path in the bot's folder). A quote goes with what
/// is asked of an answer that may take its place; one that was `cut` says so. Empty when there is no
/// question.
pub fn message(text: &str, quote: Option<&str>, cut: bool, paths: &[String]) -> String {
    if text.trim().is_empty() {
        return String::new();
    }
    let quoted = quote
        .filter(|q| !q.trim().is_empty())
        .map(|q| {
            let lines: Vec<String> = q.split('\n').map(|line| format!("> {line}")).collect();
            let part = if cut {
                format!(" (only its first {} characters)", length(q))
            } else {
                String::new()
            };
            format!("{TEXT_ALONE}\n\nSelected text{part}:\n{}", lines.join("\n"))
        })
        .unwrap_or_default();
    let attached = if paths.is_empty() {
        String::new()
    } else {
        let lines: Vec<String> = paths.iter().map(|p| format!("- {p}")).collect();
        format!("Attached:\n{}", lines.join("\n"))
    };
    [text.trim(), quoted.as_str(), attached.as_str()]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// How many characters `text` has, as it is written.
fn length(text: &str) -> String {
    crate::bot_settings_rows::thousands(text.chars().count() as u64)
}

/// The bots, those last asked through Quick Ask first (newest first), then the rest in their own
/// order. A bot that is gone is skipped.
pub fn used_first<'a>(bots: &'a [Bot], used: &[String]) -> Vec<&'a Bot> {
    let mut out: Vec<&Bot> = used
        .iter()
        .flat_map(|id| bots.iter().filter(move |b| &b.id == id))
        .collect();
    out.extend(bots.iter().filter(|b| !used.contains(&b.id)));
    out
}

/// `id` is the newest of the bots used; the list keeps at most 50.
pub fn used(ids: &[String], id: &str) -> Vec<String> {
    std::iter::once(id.to_owned())
        .chain(ids.iter().filter(|i| i.as_str() != id).cloned())
        .take(50)
        .collect()
}

/// What the bot said to the question just asked, and how its turn ended, if it has.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Answer {
    pub text: String,
    /// Each of its replies. The last is the answer: what came before it in the turn is a word about
    /// a tool, or an answer the bot's own check turned down.
    pub replies: Vec<String>,
    /// `(reason, error)` of the turn's end.
    pub ended: Option<(String, Option<String>)>,
}

/// The bot's replies since the last message of the person, and how the turn ended.
pub fn answer_of(items: &[Item]) -> Answer {
    let after = items
        .iter()
        .rposition(|i| matches!(i, Item::User(_)))
        .map_or(items, |at| &items[at + 1..]);
    let mut replies: Vec<String> = Vec::new();
    // Whether the next piece goes on with the last reply, and whether the model stopped in between.
    let (mut goes_on, mut paused) = (false, false);
    for item in after {
        match item {
            Item::Reply { text, .. } => {
                match replies.last_mut().filter(|_| goes_on) {
                    Some(last) => {
                        // A sentence that had ended, and one that only now begins.
                        let apart = !last.ends_with(char::is_whitespace)
                            && !text.starts_with(char::is_whitespace);
                        if paused && apart && last.ends_with(['.', '!', '?', ':', '…', '`']) {
                            last.push_str("\n\n");
                        }
                        last.push_str(text);
                    }
                    None => replies.push(text.clone()),
                }
                (goes_on, paused) = (true, false);
            }
            // None of these ends an answer: they only came while it was written.
            Item::Notice { .. } => {}
            Item::Thinking { .. } => paused = true,
            // The provider's own, in the middle of what the model says.
            Item::Tool(call) if call.tool == "web_search" => paused = true,
            Item::Checked { result, .. } if *result != CheckResult::Failed => {}
            _ => goes_on = false,
        }
    }
    let ended = after.iter().find_map(|i| match i {
        Item::Ended { reason, error, .. } => Some((reason.clone(), error.clone())),
        _ => None,
    });
    Answer {
        text: replies.join("\n\n"),
        replies,
        ended,
    }
}

/// The answer as it would stand in the place of `quote`: without the code fence round the whole of
/// it, unless the quote is in one itself.
pub fn plain<'a>(answer: &'a str, quote: &str) -> &'a str {
    let answer = answer.trim();
    if quote.trim_start().starts_with("```") {
        return answer;
    }
    answer
        .strip_prefix("```")
        .and_then(|rest| rest.split_once('\n'))
        .and_then(|(_, rest)| rest.strip_suffix("\n```"))
        .filter(|inside| !inside.contains("```"))
        .unwrap_or(answer)
}

/// What the panel shows, copies and puts in: the last reply to a question about selected text, as
/// plain text; to any other, all of them as the bot wrote them.
fn shown_answer(app: &App) -> String {
    let answer = answer_of(&app.state.items);
    match &panel_of(app).about {
        Some((quote, _)) => {
            plain(answer.replies.last().map_or("", String::as_str), quote).to_owned()
        }
        None => answer.text,
    }
}

// ---- The main window follows what the service keeps ----

/// The screen asks for what it follows (the shortcut the service keeps), once, when the window is
/// made ready.
pub fn start(app: &mut App) {
    app.shell.quick.waiting = true;
    app.watch(Resource::new(
        KEPT,
        "get_quick_ask",
        json!({}),
        &["quick_ask_changed"],
    ));
}

/// Takes the shortcut the service keeps once it is read, and again whenever it changes (Settings
/// of this window or another sends `quick_ask_changed`). A refused key (another app took it) is said
/// where Settings shows the shortcut's own words. Settings asks once each time it is opened, as the
/// page does: a key another app held at the start may be free now.
fn follow(app: &mut App) {
    let replies = app.state.pages.replies(KEPT);
    let in_settings = app.screen == Screen::Settings;
    let again = in_settings && !app.shell.quick.rechecked;
    app.shell.quick.rechecked = in_settings;
    // A save that is refused lets the new key go: what the service still keeps is held again.
    let key = run_key("shortcut");
    let mut refused_save = false;
    if app.shell.quick.saving && !app.state.pages.saves.busy(&key) {
        app.shell.quick.saving = false;
        refused_save = app.state.pages.saves.error(&key).is_some();
    }
    if replies == app.shell.quick.seen && !again && !refused_save {
        return;
    }
    app.shell.quick.seen = replies;
    app.shell.quick.waiting = false;
    let Some(kept) = app.state.pages.value::<Kept>(KEPT) else {
        crate::settings_voice::sync(app);
        return;
    };
    if kept.shortcut.is_some() {
        answered(app);
    }
    if let Err(why) = hold(app, kept.shortcut.as_deref()) {
        refused(app, why);
    }
}

/// What Settings shows under the Shortcut when the system will not give the key.
pub fn refused(app: &mut App, why: String) {
    let failure = Failure {
        message: why,
        code: "refused".to_owned(),
    };
    app.state
        .pages
        .saves
        .failed(&crate::settings::run_key("shortcut"), failure);
}

/// What the window does after the lines that came: the main window follows the service, the panel
/// goes on with its question.
pub fn after_lines(app: &mut App, act: &mut Act) {
    if app.panel.is_some() {
        go_on(app);
        // The new text stands in the app in front: the panel makes way for it.
        if app.state.pages.saves.saved(REPLACE) {
            app.state.unwatch(REPLACE);
            close(app, act);
        }
    } else {
        follow(app);
        if !drawn(app, act) {
            show_handed(app, act);
        }
        // The offer's Set counts once the service has saved the shortcut.
        if app.state.pages.saves.saved(&run_key("shortcut")) && app.shell.quick.held.is_some() {
            answered(app);
        }
        suggest(app);
    }
}

// ---- The offer of a shortcut ----

fn answered_file(home: &std::path::Path) -> PathBuf {
    home.join("quick-offer-answered")
}

/// The person has answered the offer, here or in Settings: it is not made again.
fn answered(app: &mut App) {
    let quick = &mut app.shell.quick;
    if std::mem::replace(&mut quick.offer.answered, true) {
        return;
    }
    if let Some(home) = &quick.home {
        // A store that cannot be written only means the offer comes back.
        let _ =
            std::fs::create_dir_all(home).and_then(|()| std::fs::write(answered_file(home), ""));
    }
}

/// What the service keeps, while the offer is to be made: no answer yet, a bot that can answer
/// and no shortcut.
fn offered(app: &App) -> Option<Kept> {
    let quick = &app.shell.quick;
    let due = app.shell.active
        && !quick.offer.answered
        && !quick.waiting
        && quick.held.is_none()
        && !app.state.bots.is_empty()
        && crate::first_run::needed(app) == Some(false);
    due.then(|| app.state.pages.value::<Kept>(KEPT))
        .flatten()
        .filter(|kept| kept.shortcut.is_none())
}

/// `Alt+Shift+Space` as `Option-Shift-Space`.
fn spelled(shortcut: &str) -> String {
    shortcut
        .replace("Ctrl", "Control")
        .replace("Alt", "Option")
        .replace("Cmd", "Command")
        .replace('+', "-")
}

/// Finds a shortcut the system gives, to suggest it: each is taken and let go at once.
fn suggest(app: &mut App) {
    if app.shell.quick.offer.suggested.is_some() || offered(app).is_none() {
        return;
    }
    let keys = &mut app.shell.quick.keys;
    let free = SUGGESTED
        .iter()
        .filter_map(|text| Shortcut::parse(text).ok())
        .find(|shortcut| keys.hold(shortcut, Box::new(|| {})).is_ok());
    app.shell.quick.offer.suggested = Some(free);
}

/// The offer in a chat: a free shortcut with Set, Change and Not now; none once answered.
pub fn offer(app: &App, k: &Tokens) -> Option<V> {
    let kept = offered(app)?;
    let free = app.shell.quick.offer.suggested?;
    let mut words = match free {
        Some(shortcut) => format!(
            "Quick Ask from any app: {}.",
            display(&shortcut.to_string())
        ),
        None => "Quick Ask from any app with a shortcut of your own.".to_owned(),
    };
    if !kept.selection && !kept.screenshot {
        words.push_str(" Selected text and screenshots stay off.");
    }
    let button =
        |key: &'static str, label: &str, kind: Kind| forms::action(k, key, label, kind, true, true);
    let mut line = controls::banner(k, &words, false)
        .key("quick-offer")
        .role(Role::Status)
        .label(words.clone());
    if let Some(shortcut) = free {
        // The keys by name, for whoever does not know their signs.
        line = line.tip(spelled(&shortcut.to_string()));
    }
    if let Some(shortcut) = free {
        let shortcut = shortcut.to_string();
        line = line.child(button("quick-offer-set", "Set", Kind::Primary).on_press(
            move |app: &mut App| {
                crate::settings_quick::set_shortcut(app, Some(&shortcut));
                if app.shell.quick.held.is_none() {
                    // Taken meanwhile: another is tried.
                    app.shell.quick.offer.suggested = None;
                    suggest(app);
                }
            },
        ));
    }
    line = line
        .child(
            button("quick-offer-change", "Change", Kind::Fill).on_press_with(
                |app: &mut App, act| {
                    answered(app);
                    crate::settings::open_at(app, act, Section::Quick);
                    app.settings.recording = true;
                    act.focus(crate::settings_quick::SHORTCUT);
                },
            ),
        )
        .child(button("quick-offer-not-now", "Not now", Kind::Fill).on_press(answered));
    let mut out = col().key("quick-offer-box").shrink(0.0).child(line);
    if let Some(failure) = forms::failure(app, k, &run_key("shortcut")) {
        out = out.child(failure);
    }
    Some(out.pad_xy(0.0, SPACE_1))
}

// ---- The panel ----

fn panel_of(app: &App) -> &Panel {
    app.panel.as_ref().expect("this is the panel")
}

fn panel_mut(app: &mut App) -> &mut Panel {
    app.panel.as_mut().expect("this is the panel")
}

/// The bot the panel asks: the one chosen, else the first of the bots in the order of use.
fn bot_of(app: &App) -> Option<&Bot> {
    let panel = panel_of(app);
    let bots = used_first(&app.state.bots, &panel.used);
    panel
        .picked
        .as_deref()
        .and_then(|id| bots.iter().find(|b| b.id == id).copied())
        .or_else(|| bots.first().copied())
}

/// The panel's context, once the service has said.
fn context(app: &App) -> Option<Context> {
    app.state.pages.value::<Context>(CONTEXT)
}

/// What the person has written can be sent: a bot, words, and nothing on its way.
fn can_send(app: &App) -> bool {
    let panel = panel_of(app);
    bot_of(app).is_some() && !app.text.trim().is_empty() && panel.stage == Stage::Writing
}

/// After how many seconds a held key comes again, and how many lie between the next ones.
fn key_repeat() -> (f64, f64) {
    #[cfg(target_os = "macos")]
    {
        use objc2_app_kit::NSEvent;
        (NSEvent::keyRepeatDelay(), NSEvent::keyRepeatInterval())
    }
    #[cfg(not(target_os = "macos"))]
    (0.0, 0.0)
}

/// How long Enter sends nothing at first and after each that is held, where a held key comes again
/// after `delay` and then every `interval` (seconds). With repeating off macOS gives minutes: no
/// held key comes again then.
fn enter_waits(delay: f64, interval: f64) -> (i64, i64) {
    let after = |seconds: f64| match seconds {
        0.0..5.0 => (seconds * 1000.0) as i64 + ENTER_MARGIN,
        _ => 0,
    };
    (
        ENTER_WAITS.max(after(delay)),
        ENTER_COMES_AGAIN.max(after(interval)),
    )
}

/// Enter in the box, at `now`, is one that has been held since before the panel had it.
fn held_over(panel: &mut Panel, now: i64) -> bool {
    let (first, again) = panel.enter_waits;
    let held = (1..=first.max(again)).contains(&(panel.enter_from - now));
    if held {
        panel.enter_from = panel.enter_from.max(now + again);
    }
    held
}

/// Send: a conversation is made, a picture is taken if asked for, and the question goes.
fn send(app: &mut App) {
    if !can_send(app) {
        return;
    }
    let Some(bot) = bot_of(app).map(|b| b.id.clone()) else {
        return;
    };
    app.state.error = None;
    let panel = panel_mut(app);
    panel.error = None;
    panel.paths.clear();
    let elsewhere = panel.files_of.replace(bot.clone()) != Some(bot.clone());
    let going = app.state.let_go(elsewhere);
    if going.is_empty() {
        make(app, bot);
    } else {
        app.state.open = Some(Open {
            bot,
            conversation: None,
        });
        let panel = panel_mut(app);
        panel.stage = Stage::Attaching;
        let (mut files, mut part) = (Vec::new(), None);
        for (id, source) in panel.files.iter().filter(|(id, _)| going.contains(id)) {
            match source {
                Source::Mac(path) => files.push((*id, path.clone())),
                Source::Part { bytes, .. } => part = Some((*id, bytes.clone())),
            }
        }
        app.read_files(files);
        if let Some((id, bytes)) = part {
            app.file_read(id, Ok(bytes));
        }
    }
    go_on(app);
}

/// A conversation is made for the question.
fn make(app: &mut App, bot: String) {
    panel_mut(app).stage = Stage::Making;
    // The conversation is a new one: nothing is read of the bot's own.
    app.state.open = Some(Open {
        bot,
        conversation: None,
    });
    let lines = app.state.new_conversation();
    app.send_all(lines);
}

/// What another app handed over goes with the question: the text as the selected text, the files
/// as the list of a chat's message has them. Nothing of a file leaves its place before Send. A
/// question on its way is not changed, and one that is answered makes way for the next.
pub fn take_up(app: &mut App, what: Handed) {
    let now = app.now_ms();
    let panel = panel_mut(app);
    if what != Handed::default() {
        let (delay, interval) = key_repeat();
        panel.enter_waits = enter_waits(delay, interval);
        panel.enter_from = now + panel.enter_waits.0;
    }
    match panel.stage {
        Stage::Writing => {}
        Stage::Asked => {
            if let Some(main) = &panel.main {
                main.send(move |app: &mut App, act| {
                    put_away(app, act);
                    handed(app, act, what);
                });
            }
            return;
        }
        _ => return panel.handed.add(what),
    }
    if !what.text.is_empty() {
        let before = panel.quote.take().filter(|_| panel.quote_handed);
        let was_cut = before.is_some() && panel.quote_cut;
        let (quote, cut) = joined(before.as_deref().unwrap_or_default(), &what.text);
        panel.quote = Some(quote);
        panel.quote_cut = was_cut || what.cut || cut;
        panel.quote_handed = true;
    }
    let mut paths = what.files;
    let room = MOST_FILES.saturating_sub(app.state.files.len());
    let over = paths.split_off(room.min(paths.len()));
    for (id, path) in app.list_files(paths) {
        app.state.hold_file(id);
        panel_mut(app).files.push((id, Source::Mac(path)));
    }
    if let Some(first) = over.first() {
        let name = attach::shown(&attach::name_of(first));
        let (others, were) = match over.len() - 1 {
            0 => (String::new(), "was"),
            n => (format!(" and {n} more"), "were"),
        };
        panel_mut(app).error = Some(format!(
            "“{name}”{others} {were} not attached: at most {MOST_FILES} files go with one question."
        ));
    }
}

/// The part of the screen that was drawn goes with the question, in the place of one from before and
/// of a picture that was to be taken at Send; or nothing was drawn, or it could not be taken.
fn take_part(app: &mut App, what: Result<Option<Vec<u8>>, String>) {
    panel_mut(app).error = None;
    let bytes = match what {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return,
        Err(why) => {
            panel_mut(app).error = Some(why);
            return;
        }
    };
    remove_part(app);
    let name = if bytes.starts_with(b"\xff\xd8") {
        "part-of-screen.jpg"
    } else {
        "part-of-screen.png"
    };
    let id = app.state.add_file(name);
    app.state.hold_file(id);
    let shown = Picture::from_bytes(bytes.clone());
    let (wide, high) = Picture::validate_bytes(&bytes).unwrap_or((1, 1));
    let small = (PART_W / wide as f32).min(PART_H / high as f32);
    let size = (wide as f32 * small, high as f32 * small);
    let panel = panel_mut(app);
    panel.shot = None;
    panel.files.push((id, Source::Part { bytes, shown, size }));
}

fn remove_part(app: &mut App) {
    let of_part = |(id, source): &(u64, Source)| match source {
        Source::Part { .. } => Some(*id),
        Source::Mac(_) => None,
    };
    if let Some(id) = panel_of(app).files.iter().find_map(of_part) {
        panel_mut(app).files.retain(|(of, _)| *of != id);
        app.state.remove_file(id);
    }
}

/// The file `id` is the part of the screen that was drawn, which is shown as a picture.
pub(crate) fn is_part(app: &App, id: u64) -> bool {
    let files = app.panel.iter().flat_map(|panel| &panel.files);
    files
        .filter(|(of, _)| *of == id)
        .any(|(_, source)| matches!(source, Source::Part { .. }))
}

/// The person is to draw a box round a part of the screen, or another one.
fn ask_for_part(app: &mut App) {
    let panel = panel_of(app);
    if panel.stage == Stage::Writing
        && let Some(main) = &panel.main
    {
        main.send(draw);
    }
}

/// The files have gone, or one of them could not: then nothing is asked without it, and all stay
/// for the next Send.
fn attached(app: &mut App) {
    if app.state.uploading() {
        return;
    }
    let panel = app.panel.as_ref().expect("this is the panel");
    let of_panel = |id: u64| panel.files.iter().any(|(of, _)| *of == id);
    let failed: Vec<(u64, String)> = (app.state.files.iter())
        .filter(|f| of_panel(f.id))
        .filter_map(|f| {
            let why = f.error.as_ref()?;
            let name = attach::shown(&f.name);
            Some((f.id, format!("“{name}” could not be attached: {why}.")))
        })
        .collect();
    let Some((_, why)) = failed.first() else {
        if let Some(bot) = app.state.open.as_ref().map(|open| open.bot.clone()) {
            make(app, bot);
        }
        return;
    };
    let why = why.clone();
    for (id, _) in &failed {
        app.state.hold_file(*id);
    }
    let panel = panel_mut(app);
    panel.error = Some(why);
    panel.stage = Stage::Writing;
}

/// The panel's question goes on a step when what it waited for is there, then takes up what was
/// handed over meanwhile.
pub(crate) fn go_on(app: &mut App) {
    if app.panel.is_none() {
        return;
    }
    step(app);
    let panel = panel_mut(app);
    if matches!(panel.stage, Stage::Writing | Stage::Asked) && panel.handed != Handed::default() {
        let what = std::mem::take(&mut panel.handed);
        take_up(app, what);
    }
}

fn step(app: &mut App) {
    if app.connected() && !panel_of(app).context_asked {
        panel_mut(app).context_asked = true;
        app.read_now(CONTEXT, "quick_context", json!({}));
    }
    if !panel_of(app).context_applied {
        if let Some(found) = context(app) {
            let panel = panel_mut(app);
            panel.context_applied = true;
            // Nothing joins a question after Send that the person has not seen beside it.
            if panel.stage == Stage::Writing {
                if !panel.quote_handed {
                    panel.quote = found.quote.clone().filter(|q| !q.is_empty());
                    panel.quote_cut = found.quote_cut;
                }
                panel.shot = found.windows.is_some().then(String::new);
            }
        } else if let Some(why) = app.state.pages.error(CONTEXT).map(str::to_owned) {
            let panel = panel_mut(app);
            panel.context_applied = true;
            panel.error = Some(why);
        }
    }
    let stage = panel_of(app).stage;
    if matches!(stage, Stage::Making | Stage::Shooting | Stage::Sending)
        && let Some(why) = app.state.error.take()
    {
        // What was refused is not lost: the words stay in the box, as the page keeps them.
        app.state.forget_returned();
        // And is unsent again for the next panel.
        if stage == Stage::Sending {
            locked(&panel_of(app).draft).text.clone_from(&app.text);
        }
        let panel = panel_mut(app);
        panel.error = Some(why);
        panel.asked = None;
        panel.paths.clear();
        panel.stage = Stage::Writing;
        return;
    }
    match stage {
        Stage::Attaching => attached(app),
        Stage::Making => {
            let Some(open) = app.state.open.clone() else {
                return;
            };
            let Some(conversation) = open.conversation else {
                // The service went away and came back, and knows nothing of the request.
                if app.connected() && !app.state.making() {
                    let panel = panel_mut(app);
                    panel.error = Some("The connection to the service was lost.".to_owned());
                    panel.stage = Stage::Writing;
                }
                return;
            };
            panel_mut(app).asked = Some((open.bot.clone(), conversation));
            match panel_of(app).shot.clone() {
                Some(window) => {
                    let id = window.parse::<i64>().ok();
                    panel_mut(app).stage = Stage::Shooting;
                    app.state.unwatch(SHOT);
                    app.run(
                        SHOT,
                        "quick_shot",
                        json!({"bot": open.bot, "window": id}),
                        &[],
                    );
                }
                None => ask(app),
            }
        }
        Stage::Shooting => {
            if app.state.pages.saves.busy(SHOT) {
                return;
            }
            if let Some(why) = app.state.pages.saves.error(SHOT).map(str::to_owned) {
                let panel = panel_mut(app);
                panel.error = Some(why);
                panel.asked = None;
                panel.paths.clear();
                panel.stage = Stage::Writing;
            } else if let Some(path) = app
                .state
                .pages
                .saves
                .output(SHOT)
                .and_then(|out| out["path"].as_str())
                .filter(|p| !p.is_empty())
                .map(str::to_owned)
            {
                app.state.unwatch(SHOT);
                panel_mut(app).paths = vec![path];
                ask(app);
            } else {
                app.state.unwatch(SHOT);
                let panel = panel_mut(app);
                panel.error = Some("Could not take a screenshot.".to_owned());
                panel.asked = None;
                panel.paths.clear();
                panel.stage = Stage::Writing;
            }
        }
        // Asked, and nothing was refused: the answer is shown.
        Stage::Sending => {
            if app.state.idle() {
                app.state.files.clear();
                let panel = panel_mut(app);
                panel.files.clear();
                panel.stage = Stage::Asked;
            }
        }
        Stage::Writing => {}
        Stage::Asked => {
            if panel_of(app).pending_followup {
                if let Some(why) = app.state.error.take() {
                    let panel = panel_mut(app);
                    panel.error = Some(why);
                    panel.pending_followup = false;
                } else {
                    let nonce = panel_of(app).nonce.clone();
                    let seen = app
                        .state
                        .items
                        .iter()
                        .any(|item| matches!(item, Item::User(said) if said.nonce == nonce));
                    if seen || app.state.running {
                        panel_mut(app).pending_followup = false;
                    }
                }
            }
        }
    }
}

/// Sends a concise follow-up refinement prompt in the active Quick Ask conversation.
fn refine(app: &mut App, prompt: &str) {
    if panel_of(app).stage != Stage::Asked
        || panel_of(app).pending_followup
        || panel_of(app).asked.is_none()
        || app.state.running
    {
        return;
    }
    let nonce = app.nonce();
    app.state.error = None;
    app.state.unwatch(REPLACE);
    let panel = panel_mut(app);
    panel.error = None;
    panel.nonce = nonce.clone();
    panel.sent_text = prompt.to_owned();
    panel.pending_followup = true;
    let text = match &panel.about {
        Some(_) => format!("{prompt}\n\n{TEXT_ALONE}"),
        None => prompt.to_owned(),
    };
    let lines = app.state.send(&text, &nonce);
    app.send_all(lines);
}

/// The number of the field the answer may go into: the question was asked with its text.
fn field_of(app: &App) -> Option<u64> {
    panel_of(app).about.as_ref()?.1
}

/// "Replace": the answer goes where the selected text is.
fn replace(app: &mut App) {
    let Some(field) = field_of(app) else {
        return;
    };
    let text = shown_answer(app);
    app.run(
        REPLACE,
        "quick_replace",
        json!({"field": field, "text": text}),
        &[],
    );
}

/// The prompt goes, to the conversation made for it.
fn ask(app: &mut App) {
    let nonce = app.nonce();
    let typed = app.text.trim().to_owned();
    let found = context(app).unwrap_or_default();
    let files = app.state.files.iter().filter_map(|f| f.path.clone());
    let mut paths: Vec<String> = files.collect();
    let panel = panel_mut(app);
    // Text that was handed over can be replaced when it is the text that is selected.
    let field = found.field.filter(|_| found.quote == panel.quote);
    paths.extend(panel.paths.iter().cloned());
    panel.about = panel.quote.clone().map(|quote| (quote, field));
    let text = message(&typed, panel.quote.as_deref(), panel.quote_cut, &paths);
    panel.nonce = nonce.clone();
    panel.sent_text = typed;
    panel.stage = Stage::Sending;
    // It has gone: a panel closed from now on does not give it back as unsent.
    *locked(&panel.draft) = Draft::default();
    let bot = panel.asked.as_ref().map(|(b, _)| b.clone());
    let lines = app.state.send(&text, &nonce);
    app.send_all(lines);
    if let (Some(bot), Some(home)) = (bot, panel_of(app).home.clone()) {
        let ids = used(&panel_of(app).used, &bot);
        save_used(&home, &ids);
        panel_mut(app).used = ids;
    } else if let Some(bot) = panel_of(app).asked.as_ref().map(|(b, _)| b.clone()) {
        let ids = used(&panel_of(app).used, &bot);
        panel_mut(app).used = ids;
    }
}

/// "Open in Bate": the panel goes, and the main window shows the conversation just asked in.
fn open_in_bate(app: &mut App, act: &mut Act, bot: String, conversation: String) {
    if let Some(main) = &panel_of(app).main {
        main.send(move |app: &mut App, act| {
            app.open_conversation(&bot, &conversation);
            act.show_main_window();
        });
    }
    close(app, act);
}

// ---- The view (`QuickAsk.tsx`, `.quick`) ----

/// The panel: asking, or, once the question is sent, the answer.
pub fn view(app: &App, cx: &Cx) -> V {
    let k = Tokens::of(cx.scheme());
    let root = col()
        .key("quick")
        .role(Role::Group)
        .label("Quick Ask")
        .fill(k.bg_raised)
        .pad(SPACE_3)
        .gap(SPACE_2)
        .clip();
    let Some(panel) = &app.panel else {
        return root;
    };
    if panel.stage == Stage::Asked {
        answering(app, cx, &k, panel, root)
    } else {
        asking(app, cx, &k, panel, root)
    }
}

/// `.quick > form`: the bot, the box, what goes with it, and Send.
fn asking(app: &App, cx: &Cx, k: &Tokens, panel: &Panel, root: V) -> V {
    let bot = bot_of(app);
    let options: Vec<(String, String)> = used_first(&app.state.bots, &panel.used)
        .iter()
        .map(|b| (b.id.clone(), b.name.clone()))
        .collect();
    let options: Vec<(&str, &str)> = options
        .iter()
        .map(|(id, name)| (id.as_str(), name.as_str()))
        .collect();
    let mut head = row().gap(SPACE_2).align(Align::Center).shrink(0.0);
    if let Some(bot) = bot {
        head = head.child(crate::view::avatar(bot, AVATAR, k));
    }
    head = head.child(
        forms::select(
            app,
            cx,
            "quick-bot",
            "Ask",
            &options,
            bot.map_or("", |b| b.id.as_str()),
            |app: &mut App, id| {
                let panel = panel_mut(app);
                panel.picked = Some(id.to_owned());
                locked(&panel.draft).bot = Some(id.to_owned());
            },
        )
        .grow(1.0)
        .min_w(0.0),
    );
    let placeholder = bot.map_or_else(|| "Ask a bot…".to_owned(), |b| format!("Ask {}…", b.name));
    let writing = text_area("quick-text")
        .value(&app.text)
        .placeholder(&placeholder)
        .label("Your question")
        .on_change(|app: &mut App, _, new| {
            app.text = new.to_owned();
            locked(&panel_of(app).draft).text = new.to_owned();
        })
        .on_submit(|app: &mut App, _| {
            let now = app.now_ms();
            if !held_over(panel_mut(app), now) {
                send(app);
            }
        })
        .submit_on_enter(true)
        .grow(1.0)
        .h(0.0)
        .pad_xy(BOX_WORDS.0, BOX_WORDS.1)
        .font_size(text_size::of(SIZE_CHAT))
        .line_height(text_size::of(LEADING_CHAT))
        .color(k.fg)
        .focus_ring(weft::Color::TRANSPARENT);
    let mut body = root.child(head);
    let found = context(app);
    let mut pills = weft::wrap_row().gap(SPACE_1).line_gap(SPACE_1).shrink(0.0);
    let files = crate::lists::files(app, k);
    let mut any = !files.is_empty();
    if let Some(quote) = &panel.quote {
        any = true;
        pills = pills.child(pill(
            k,
            "quick-quote",
            words(
                quoted(quote, panel.quote_cut),
                SIZE_SMALL,
                LEADING_SMALL,
                k.fg,
            ),
            "Do not send the selected text",
            |app: &mut App| panel_mut(app).quote = None,
        ));
    }
    pills = pills.children(files);
    if let Some(chosen) = &panel.shot {
        any = true;
        let windows = found
            .as_ref()
            .and_then(|c| c.windows.clone())
            .unwrap_or_default();
        let mut choices: Vec<(String, String)> = vec![
            (String::new(), "the screen".to_owned()),
            (A_PART.to_owned(), "Part of the screen…".to_owned()),
        ];
        choices.extend(windows.iter().map(|w| {
            let said = if w.title.is_empty() {
                w.app.clone()
            } else {
                format!("{}: {}", w.app, w.title)
            };
            (w.id.to_string(), said)
        }));
        let choices: Vec<(&str, &str)> = choices
            .iter()
            .map(|(id, said)| (id.as_str(), said.as_str()))
            .collect();
        let which = forms::select(
            app,
            cx,
            "quick-window",
            "Screenshot of",
            &choices,
            chosen,
            |app: &mut App, id| {
                if id == A_PART {
                    ask_for_part(app);
                } else {
                    panel_mut(app).shot = Some(id.to_owned());
                }
            },
        )
        .h(CONTROL_H_SMALL);
        pills = pills.child(pill(
            k,
            "quick-shot",
            row()
                .gap(SPACE_1)
                .align(Align::Center)
                .child(words("Screenshot of", SIZE_SMALL, LEADING_SMALL, k.fg))
                .child(which),
            "Do not send a screenshot",
            |app: &mut App| panel_mut(app).shot = None,
        ));
    }
    if let Some(why) = found.as_ref().and_then(|c| c.quote_error.as_deref()) {
        body = body.child(note(k, &format!("Selected text: {why}")));
    }
    if let Some(why) = found.as_ref().and_then(|c| c.windows_error.as_deref()) {
        body = body.child(note(k, &format!("Screenshot: {why}")));
    }
    if let Some(why) = problem(app, panel) {
        body = body.child(error_line(k, &why));
    }
    let ready = can_send(app);
    let send_button = crate::controls::icon_of(
        k,
        "quick-send",
        "Send",
        Glyph::ArrowUp,
        Kind::Primary,
        false,
        !ready,
    )
    .radius(RADIUS_PILL)
    .on_press(|app: &mut App| send(app));
    // Only while nothing is written that a request would take the place of.
    let unwritten = app.text.trim().is_empty() || REQUESTS.iter().any(|(.., q)| *q == app.text);
    let requests = (panel.quote.is_some() && unwritten).then(|| {
        row()
            .key("quick-requests")
            .shrink(0.0)
            .gap(SPACE_1)
            .children(REQUESTS.iter().map(|&(suffix, label, question)| {
                forms::action(
                    k,
                    format!("quick-request-{suffix}"),
                    label,
                    Kind::Fill,
                    true,
                    true,
                )
                .on_press_with(move |app: &mut App, act| {
                    app.text = question.to_owned();
                    locked(&panel_of(app).draft).text = question.to_owned();
                    act.focus("quick-text");
                })
            }))
    });
    let hint = words(
        match panel.stage {
            Stage::Attaching if busy(app) => "Attaching files, Esc stops",
            _ if busy(app) => "Sending…",
            _ => "Enter sends, Esc closes",
        },
        SIZE_SMALL,
        LEADING_SMALL,
        k.fg_muted,
    )
    .grow(1.0)
    .pad_xy(BOX_WORDS.0 + crate::settings::CARET_ROOM, 0.0);
    let part = panel.files.iter().find_map(|(_, source)| match source {
        Source::Part { shown, size, .. } => Some(part_shown(k, shown, *size)),
        Source::Mac(_) => None,
    });
    // The box takes the room the panel has left, with what is wrong over it.
    body.child(
        message_box(
            k,
            (any || part.is_some()).then(|| {
                let pills = any.then(|| {
                    col()
                        .key("quick-with")
                        .max_h(ROWS_SEEN * (CONTROL_H_SMALL + 2.0 * SPACE_0 + SPACE_1))
                        .scroll_y()
                        .child(pills)
                });
                col()
                    .role(Role::Group)
                    .label("Goes with the question")
                    .gap(SPACE_1)
                    .shrink(0.0)
                    .children(pills)
                    .children(part)
            }),
            writing,
            std::iter::once(hint)
                .chain(requests)
                .chain([send_button])
                .collect(),
        )
        .grow(1.0)
        .h(0.0),
    )
}

/// `Selected text: “first line, cut at 60 characters…”`, and of a text that was `cut` how much of
/// it goes.
pub fn quoted(quote: &str, cut: bool) -> String {
    let part = if cut {
        format!(" (first {} characters)", length(quote))
    } else {
        String::new()
    };
    let quote = quote.trim();
    let first = quote.split('\n').next().unwrap_or_default();
    let head: String = first.chars().take(60).collect();
    let more = quote.chars().count() > 60 || quote.contains('\n');
    let head = reveal::mark_unseen(&head).unwrap_or(head);
    format!(
        "Selected text{part}: “{head}{}”",
        if more { "…" } else { "" }
    )
}

/// The part of the screen as it goes, small, with what takes another and what takes it off.
fn part_shown(k: &Tokens, shown: &Picture, (wide, high): (f32, f32)) -> V {
    let button = |key: &str, label: &str, glyph| controls::icon(k, key, label, glyph, true, false);
    row()
        .key("quick-part")
        .align(Align::Center)
        .align_self(Align::Start)
        .min_h(PART_H + 2.0 * SPACE_1)
        .gap(SPACE_1)
        .pad(SPACE_1)
        .radius(RADIUS_BOX - SPACE_2)
        .fill(k.bg_soft_2)
        .child(
            weft::image::<App>(shown)
                .fit(ImageFit::Contain)
                .w(wide)
                .h(high)
                .radius(RADIUS_BOX - SPACE_2 - SPACE_1)
                .clip()
                .shrink(0.0)
                .label("The part of the screen that goes with the question"),
        )
        .child(words("Part of the screen", SIZE_SMALL, LEADING_SMALL, k.fg).pad_xy(SPACE_1, 0.0))
        .child(button("quick-part-again", "Take another part", Glyph::Retry).on_press(ask_for_part))
        .child(button("quick-part-off", "Do not send this picture", Glyph::X).on_press(remove_part))
}

/// `.attached li`: what goes with the question, and a button that takes it off.
fn pill(k: &Tokens, key: &str, content: V, off: &str, press: impl Fn(&mut App) + 'static) -> V {
    row()
        .key(key)
        .align(Align::Center)
        .gap(SPACE_1)
        .pad_edges(weft::Edges {
            top: SPACE_0,
            right: SPACE_0,
            bottom: SPACE_0,
            left: SPACE_3,
        })
        .radius(RADIUS_BOX - SPACE_2)
        .fill(k.bg_soft_2)
        .child(content)
        .child(
            controls::icon(
                k,
                format!("{key}-off"),
                off,
                crate::icons::Glyph::X,
                true,
                false,
            )
            .on_press(press),
        )
}

fn note(k: &Tokens, why: &str) -> V {
    words(why, SIZE_UI, LEADING, k.fg_muted)
        .role(Role::Text)
        .shrink(0.0)
}

fn error_line(k: &Tokens, why: &str) -> V {
    words(why, SIZE_UI, LEADING, k.danger)
        .role(Role::Alert)
        .shrink(0.0)
}

/// What went wrong that the panel says: that the service does not take it, its own, or the
/// service's refusal of an answer.
fn problem(app: &App, panel: &Panel) -> Option<String> {
    if app.bridge().refused() {
        return Some(crate::shell::OTHER_BUILD.to_owned());
    }
    (panel.error.clone())
        .or_else(|| app.state.error.clone())
        .or_else(|| app.state.pages.saves.error(REPLACE).map(str::to_owned))
}

/// `.quick`, once asked: who answers, what was asked, the answer as it comes, and the question
/// the bot raises.
fn answering(app: &App, cx: &Cx, k: &Tokens, panel: &Panel, root: V) -> V {
    let reply = answer_of(&app.state.items);
    let queued = app.state.queue.iter().any(|q| q.nonce == panel.nonce);
    // A turn that ended as it should leaves no line of its own: it is over when it has answered and
    // does not run.
    let over = !app.state.running && !panel.pending_followup && !reply.text.is_empty();
    let working = !queued
        && (panel.pending_followup
            || (reply.ended.is_none() && app.state.questions.is_empty() && !over));
    let over = over && !queued && app.state.questions.is_empty();
    // Half an answer takes no text's place.
    let whole = over && reply.ended.is_none() && panel.about.is_some();
    // It may be there already: once more would put it in twice.
    let unsure =
        (app.state.pages.saves.failure(REPLACE)).is_some_and(|f| f.code == "helper_unsure");
    let (bot_id, conversation) = panel.asked.clone().unwrap_or_default();
    let holder = app.state.bots.iter().find(|b| b.id == bot_id);
    let mut head = row().gap(SPACE_2).align(Align::Center).shrink(0.0);
    if let Some(bot) = holder {
        head = head.child(crate::view::avatar(bot, AVATAR, k));
    }
    head = head
        .child(
            text(holder.map_or("", |b| b.name.as_str()))
                .max_lines(1)
                .grow(1.0)
                .min_w(0.0)
                .weight(WEIGHT_STRONG)
                .font_size(SIZE_UI)
                .line_height(LEADING)
                .color(k.fg),
        )
        .children((whole && !unsure && field_of(app).is_some()).then(|| {
            if app.state.pages.saves.busy(REPLACE) {
                return controls::busy(k, "quick-replace", "Replace", true);
            }
            forms::action(k, "quick-replace", "Replace", Kind::Primary, true, true)
                .label("Put the answer in place of the selected text")
                .on_press(replace)
        }))
        .children((!reply.text.is_empty()).then(|| {
            forms::action(k, "quick-copy", "Copy", Kind::Fill, true, true)
                .label("Copy the answer")
                .on_press_with(|app: &mut App, act| act.copy(shown_answer(app)))
        }))
        .child(
            forms::action(k, "quick-open", "Open in Bate", Kind::Fill, true, true).on_press_with(
                |app: &mut App, act| {
                    if let Some((bot, conversation)) = panel_of(app).asked.clone() {
                        open_in_bate(app, act, bot, conversation);
                    }
                },
            ),
        );
    let mut answer = col()
        .key("quick-answer")
        .grow(1.0)
        .h(0.0)
        .gap(SPACE_2)
        .scroll_y();
    let shown = shown_answer(app);
    let marked = (panel.about.is_some())
        .then(|| reveal::mark_unseen(&shown))
        .flatten();
    let hides = marked.is_some();
    if panel.about.is_some() {
        // What the bot said on the way is neither copied nor put in.
        let earlier = reply.replies.len().saturating_sub(1);
        answer = answer.children(reply.replies[..earlier].iter().map(|said| {
            words(said.trim(), SIZE_UI, LEADING, k.fg_muted)
                .shrink(0.0)
                .selectable()
        }));
    }
    if !reply.text.is_empty() {
        // On the panel itself, as the chat has it; what may be put in, letter for letter.
        let said = match panel.about {
            Some(_) => {
                let (size, line) = (text_size::of(SIZE_CHAT), text_size::of(LEADING_CHAT));
                words(marked.unwrap_or(shown), size, line, k.fg).selectable()
            }
            None => crate::view::reply(app, cx, 0, &reply.text),
        };
        answer = answer.child(col().shrink(0.0).child(said));
    }
    if queued {
        answer = answer.child(note(
            k,
            "The bot is busy with other work. Your question waits its turn.",
        ));
    }
    if working {
        answer = answer.child(crate::view::working(cx, k, "Working…"));
    }
    match reply.ended {
        Some((reason, _)) if reason == "limit" => {
            answer = answer.child(note(
                k,
                "The bot stopped at its step limit. Open it in Bate to go on.",
            ));
        }
        Some((reason, _)) if reason == "aborted" => answer = answer.child(note(k, "Stopped.")),
        Some((reason, error)) if reason == "error" => {
            let why = error.filter(|e| !e.is_empty());
            answer = answer.child(error_line(k, why.as_deref().unwrap_or("The turn failed.")));
        }
        _ => {}
    }
    let mut body = root
        .child(head)
        .child(
            text(&panel.sent_text)
                .max_lines(2)
                .font_size(SIZE_UI)
                .line_height(LEADING)
                .color(k.fg_muted)
                .shrink(0.0),
        )
        .child(answer);
    if whole && hides {
        body = body.child(note(
            k,
            "Some characters here cannot be seen or change the order of the text. They are marked, like U+200B, and go along with the text.",
        ));
    }
    if whole && field_of(app).is_none() {
        body = body.child(note(
            k,
            "This text cannot be replaced where it is. Copy the answer instead.",
        ));
    }
    if let Some(q) = app.state.questions.first() {
        body = body.child(ask::card(
            cx,
            app,
            q,
            Some((bot_id.clone(), conversation.clone())),
            true,
            true,
            k,
        ));
    }
    if let Some(why) = problem(app, panel) {
        body = body.child(error_line(k, &why));
    }
    let mut foot = row()
        .shrink(0.0)
        .align(Align::Center)
        .justify(Justify::SpaceBetween)
        .gap(SPACE_2)
        .child(words("Esc closes", SIZE_SMALL, LEADING_SMALL, k.fg_muted));
    if over {
        let chips = row()
            .key(REFINEMENTS_ROW)
            .shrink(0.0)
            .align(Align::Center)
            .gap(SPACE_1)
            .children(REFINEMENTS.iter().map(|&(suffix, label, prompt)| {
                forms::action(
                    k,
                    format!("quick-refine-{suffix}"),
                    label,
                    Kind::Fill,
                    true,
                    true,
                )
                .tip(prompt)
                .on_press(move |app: &mut App| refine(app, prompt))
            }));
        foot = foot.child(chips);
    }
    body.child(el().h(0.0).shrink(0.0)).child(foot)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bots(ids: &[&str]) -> Vec<Bot> {
        ids.iter()
            .map(|id| Bot {
                id: (*id).to_owned(),
                ..Bot::default()
            })
            .collect()
    }

    #[test]
    fn of_a_turn_with_more_than_one_reply_the_last_is_what_takes_the_texts_place() {
        let mut app = App::new(
            crate::bridge::Bridge::start("/none".into()),
            crate::zone::Zone::Fixed(0),
            Some(0),
            None,
        );
        let mut panel = Panel::new(None, None);
        panel.about = Some(("old".to_owned(), Some(7)));
        app.panel = Some(panel);
        let reply = |text: &str| Item::Reply {
            id: 1,
            text: text.to_owned(),
        };
        let tool = |tool: &str| {
            Item::Tool(crate::chat::Call {
                tool: tool.to_owned(),
                ..Default::default()
            })
        };
        let notice = Item::Notice {
            id: 1,
            text: "80% of the plan is used.".to_owned(),
        };
        let thinking = Item::Thinking {
            id: 1,
            text: "Hm.".to_owned(),
        };
        app.state.items = vec![reply("Let me look."), tool("read"), reply("```\nThe te")];
        // What comes in the middle of an answer does not cut it.
        app.state.items.extend([notice, reply("xt."), thinking]);
        app.state
            .items
            .extend([reply("It"), tool("web_search"), reply(" goes on.\n```")]);
        assert_eq!(shown_answer(&app), "The text.\n\nIt goes on.");
        assert_eq!(answer_of(&app.state.items).replies.len(), 2);
    }

    #[test]
    fn a_return_held_since_the_menu_sends_nothing_however_long_it_is_held() {
        let mut panel = Panel::new(None, None);
        assert!(!held_over(&mut panel, 5_000), "nothing was handed over");
        // As macOS has it at first, with both at their longest, and with repeating off.
        for (delay, interval, lets_go) in
            [(0.5, 0.083, 500), (1.8, 1.8, 2_100), (450.0, 1.8, 2_100)]
        {
            panel.enter_waits = enter_waits(delay, interval);
            panel.enter_from = 5_000 + panel.enter_waits.0;
            let mut now = 5_000;
            if delay < 5.0 {
                now += (delay * 1000.0) as i64;
                while now < 12_000 {
                    assert!(held_over(&mut panel, now), "{delay} {interval}: {now}");
                    now += (interval * 1000.0) as i64;
                }
            }
            assert!(!held_over(&mut panel, now + lets_go), "it was let go");
        }
        // The clock was set back.
        panel.enter_from = 5_000 + panel.enter_waits.0;
        assert!(!held_over(&mut panel, 1_000));
    }

    #[test]
    fn stale_screenshot_paths_are_cleared_on_send_error_and_before_retry() {
        let mut app = App::new(
            crate::bridge::Bridge::start(PathBuf::new()),
            crate::zone::Zone::Fixed(0),
            Some(0),
            None,
        );
        app.state.bots = bots(&["b1", "b2"]);
        app.text = "Hello".to_owned();
        let mut p = Panel::new(None, None);
        p.context_asked = true;
        p.context_applied = true;
        p.stage = Stage::Sending;
        p.asked = Some(("b1".to_owned(), "c1".to_owned()));
        p.paths = vec!["attachments/old.png".to_owned()];
        app.panel = Some(p);
        app.state.error = Some("refused".to_owned());

        go_on(&mut app);
        assert_eq!(panel_of(&app).stage, Stage::Writing);
        assert_eq!(panel_of(&app).error.as_deref(), Some("refused"));
        assert!(panel_of(&app).asked.is_none());
        assert!(panel_of(&app).paths.is_empty());

        // Starting a new send also clears any stale paths before asking.
        panel_mut(&mut app).paths = vec!["attachments/stale.png".to_owned()];
        panel_mut(&mut app).shot = None;
        send(&mut app);
        assert!(panel_of(&app).paths.is_empty());

        app.bridge().stop();
    }
}
