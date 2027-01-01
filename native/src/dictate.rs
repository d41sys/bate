//! Dictation into any app: a key of its own, off until the person turns it on in Settings, listens
//! whichever app is in front, and the words go to the cursor there.
//!
//! The key, the tap that latches and Escape are the talk key's (`ptt_decide` in `voice`), and so is
//! the recognizer: nothing leaves the Mac, neither the sound nor the words are kept, and no model is
//! asked. Bate Helper keeps the field the cursor is in when the key goes down (`dictation_field`)
//! and puts the words there when they are ready (`dictation_put`), if it is still the one being
//! typed in. A small sign ([`Sign`]) over every app says that Bate listens; words that could not be
//! put in stay in it, with Copy. While Bate is in front the key is its talk key.

use crate::app::App;
use crate::controls::{self, Kind, words};
use crate::quick_ask::{Edge, Held, Press};
use crate::settings_voice::{self, Key};
use crate::tokens::*;
use crate::voice::{
    Action, PttEvent, PttState, PttVoice, VoiceController, VoiceEvent, VoiceState, ptt_decide,
};
use serde_json::json;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;
use weft::{
    Act, Align, Anchor, Cx, El, Justify, Proxy, Role, Runtime, SchemeChoice, Window, WindowLevel,
    WindowPlace, col, el, row,
};

/// The chord until the person chooses another.
pub const DEFAULT: &str = "Ctrl+Alt+D";
/// What the service answers is kept under this, the press it is for and what was asked.
const ASKED: &str = "dictate:";
/// How long the words wait for an answer before they are left in the sign. The helper writes
/// nothing by then any more.
const WAIT: Duration = Duration::from_secs(15);
const LOST: &str = "The connection to the service was lost.";
const NO_FIELD: &str = "There is no text field at the cursor that Bate can write into.";

/// Where the field at the cursor is with the service.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Field {
    /// Asked for; the words wait for it.
    Asked,
    /// Its number; none where no text can be put.
    Known(Option<u64>),
    /// The service went away before it said.
    Lost,
    /// The words are on their way to it.
    Writing,
}

/// What the window keeps of it.
pub struct Anywhere {
    pub key: Key,
    voice: VoiceController,
    /// When the key went down, while it is.
    down: Option<u64>,
    /// Escape is the whole Mac's only until the words are on their way: alone, and with the
    /// modifiers that are down while the key is held.
    escape: Vec<Held>,
    /// How often the key started: an answer to an earlier press is not taken for this one's.
    press: u64,
    field: Field,
    /// What was heard, until it is in the field or in the sign.
    words: Option<String>,
    sign: Option<(Rc<Window<Sign>>, Proxy<Sign>)>,
    /// The language the recognizer hears, once it has said.
    pub language: Option<String>,
}

impl Default for Anywhere {
    fn default() -> Anywhere {
        Anywhere {
            key: Key::anywhere(),
            voice: VoiceController::default(),
            down: None,
            escape: Vec::new(),
            press: 0,
            field: Field::Known(None),
            words: None,
            sign: None,
            language: None,
        }
    }
}

impl Anywhere {
    /// The sign's window, while it is open.
    pub fn sign(&self) -> Option<Rc<Window<Sign>>> {
        let (window, _) = self.sign.as_ref()?;
        window.is_open().then(|| window.clone())
    }

    pub fn state(&self) -> &VoiceState {
        self.voice.state()
    }

    /// The system takes the key away, so its release will not be told.
    pub fn release(&mut self) {
        self.key.release();
        if self.down.take().is_some() {
            self.voice.stop_listening();
        }
    }

    /// Nobody is there to see that Bate listens: what was heard is written down.
    pub fn away(&mut self) {
        self.down = None;
        self.voice.stop_listening();
    }

    fn asked(&self, what: &str) -> String {
        format!("{ASKED}{}:{what}", self.press)
    }
}

/// The person turns it on or off in Settings, of whichever window. Off holds no key, and what was
/// under way ends.
pub fn turn(app: &mut App, on: bool) {
    app.in_first(move |app| {
        app.shell.anywhere.key.on = on;
        settings_voice::sync(app);
        app.shell.anywhere.key.save();
        if !on {
            stop(app);
        }
    });
}

/// A box of Bate's wants the one microphone.
pub fn give_microphone(app: &mut App) {
    app.in_first(|app| {
        if app.shell.anywhere.voice.is_active() {
            stop(app);
        }
    });
}

/// What is under way ends, and what was heard is dropped, unless it is on its way into the field.
fn stop(app: &mut App) {
    let Some(proxy) = app.proxy().cloned() else {
        return;
    };
    let any = &mut app.shell.anywhere;
    // Words left in the sign stay there.
    let under_way = any.voice.is_active() || any.words.is_some() || any.field == Field::Asked;
    if under_way && any.field != Field::Writing {
        // At once; the sign goes with the next turn of the loop, which has an `Act`.
        any.voice.cancel();
        any.words = None;
        proxy.send(cancel);
    }
}

/// Asks the recognizer which language it hears, for Settings.
pub fn ask_language(app: &App) {
    let (Some(backend), Some(proxy)) = (app.voice_backend(), app.proxy().cloned()) else {
        return;
    };
    std::thread::spawn(move || {
        let language = backend.language();
        proxy.send(move |app: &mut App, _| app.shell.anywhere.language = language);
    });
}

/// The key went down or came up, at `at_ms` on the clock of the key's events.
pub fn edge(app: &mut App, edge: Edge, at_ms: u64, act: &mut Act) {
    let any = &app.shell.anywhere;
    if !any.voice.is_active() && any.down.is_none() && any.words.is_none() {
        // A tap in Bate may have left its box listening: the next one ends that, wherever it is.
        let box_hears = *app.voice_state() == VoiceState::Listening;
        if app.shell.notifier.frontmost() || box_hears {
            app.talk_edge(edge, at_ms, act);
            return;
        }
        if *app.voice_state() == VoiceState::Transcribing {
            return;
        }
    }
    let event = match edge {
        Edge::Down => PttEvent::Press,
        Edge::Up => PttEvent::Release,
    };
    let waits = any.words.is_some() && any.field != Field::Writing;
    let state = PttState {
        // Words that wait for the field are dropped by another press, as unwritten ones are.
        voice: if waits {
            PttVoice::Transcribing
        } else {
            any.voice.state().into()
        },
        down_at_ms: any.down,
    };
    match ptt_decide(event, at_ms, &state) {
        Action::Start => start(app, at_ms, act),
        Action::Stop => {
            app.shell.anywhere.down = None;
            app.shell.anywhere.voice.stop_listening();
            show_state(app, act);
        }
        Action::Cancel => cancel(app, act),
        Action::Latch | Action::Ignore => {
            if event == PttEvent::Release {
                app.shell.anywhere.down = None;
            }
        }
    }
}

fn start(app: &mut App, at_ms: u64, act: &mut Act) {
    // The words said before are still on their way.
    if app.shell.anywhere.words.is_some() {
        return;
    }
    if app.shell.quick.is_open() {
        // The panel has the keys, and the words would go to the app behind it.
        leave(
            app,
            act,
            String::new(),
            "Close Quick Ask to dictate into an app.",
        );
        return;
    }
    let (Some(backend), Some(proxy)) = (app.voice_backend(), app.proxy().cloned()) else {
        leave(app, act, String::new(), UNAVAILABLE);
        return;
    };
    app.state.unwatch(ASKED);
    app.shell.anywhere.press += 1;
    let key = app.shell.anywhere.asked("field");
    app.run(&key, "dictation_field", json!({}), &[]);
    if !app.state.pages.saves.busy(&key) {
        let why = app.state.pages.saves.error(&key).unwrap_or(LOST).to_owned();
        leave(app, act, String::new(), &why);
        return;
    }
    // One microphone: the box of another window that listens writes down what it heard.
    app.tell_windows(|app, _| app.stop_talking());
    // Without it (another app holds Escape) the key itself still ends what is under way.
    let chord = app.shell.anywhere.key.chord();
    let escape = [None, chord]
        .into_iter()
        .filter_map(|with| {
            let proxy = proxy.clone();
            let press: Press = Box::new(move || proxy.send(cancel));
            app.shell.quick.keys.hold_escape(with.as_ref(), press).ok()
        })
        .collect();
    let any = &mut app.shell.anywhere;
    any.voice.set_backend(backend);
    any.field = Field::Asked;
    any.down = Some(at_ms);
    any.escape = escape;
    let started = any.voice.start(move |generation, event| {
        proxy.send(move |app: &mut App, act| heard(app, generation, event, act));
    });
    match started {
        Ok(_) => show_state(app, act),
        Err(why) => leave(app, act, String::new(), &why),
    }
}

/// What the person sees when there is no recognizer.
const UNAVAILABLE: &str = "Bate cannot hear speech on this Mac.";

/// The recognizer said something of the capture `generation`.
fn heard(app: &mut App, generation: u64, event: VoiceEvent, act: &mut Act) {
    let voice = &mut app.shell.anywhere.voice;
    if !voice.is_current(generation) {
        return;
    }
    if event == VoiceEvent::Listening {
        // So that the voice that reads aloud is not heard by the microphone.
        app.stop_reading();
        return;
    }
    let unavailable = event == VoiceEvent::Unavailable;
    // Of a capture that fails, the last words heard are left.
    let partial = voice.partial().to_owned();
    if let Some(transcript) = voice.on_event(generation, event) {
        if transcript.is_empty() {
            end(app, act);
        } else {
            app.shell.anywhere.down = None;
            app.shell.anywhere.words = Some(transcript);
            put(app, act);
            if app.shell.anywhere.field == Field::Asked {
                wait(app);
            }
        }
        return;
    }
    match voice.state().clone() {
        VoiceState::Error(why) => leave(app, act, partial, &why),
        VoiceState::Idle if unavailable => leave(app, act, partial, UNAVAILABLE),
        VoiceState::Idle => end(app, act),
        VoiceState::Listening | VoiceState::Transcribing => show_state(app, act),
    }
}

/// Puts the words in, once the field is known.
fn put(app: &mut App, act: &mut Act) {
    let any = &mut app.shell.anywhere;
    let Some(text) = any.words.clone() else {
        return;
    };
    match any.field {
        Field::Known(Some(field)) => {
            any.field = Field::Writing;
            any.escape.clear();
            let key = any.asked("put");
            app.run(
                &key,
                "dictation_put",
                json!({"field": field, "text": text}),
                &[],
            );
            show_state(app, act);
            wait(app);
            follow(app, act);
        }
        Field::Lost => leave(app, act, text, LOST),
        Field::Known(None) => leave(app, act, text, NO_FIELD),
        Field::Asked | Field::Writing => show_state(app, act),
    }
}

/// The words do not wait for an answer for ever.
fn wait(app: &App) {
    let Some(proxy) = app.proxy().cloned() else {
        return;
    };
    let (press, field) = (app.shell.anywhere.press, app.shell.anywhere.field);
    // Not a timer of the window's, which stands still while that is closed.
    std::thread::spawn(move || {
        std::thread::sleep(WAIT);
        proxy.send(move |app: &mut App, act| {
            let any = &app.shell.anywhere;
            if (any.press, any.field) == (press, field) {
                give_up(app, act);
            }
        });
    });
}

/// No answer came in time: the words are left in the sign.
pub fn give_up(app: &mut App, act: &mut Act) {
    let any = &app.shell.anywhere;
    let Some(text) = any.words.clone() else {
        return;
    };
    let why = if any.field == Field::Writing {
        format!("No answer came. {}", proto::desktop::MAYBE_PUT_IN)
    } else {
        "Bate Helper did not answer in time: nothing was put in.".to_owned()
    };
    leave(app, act, text, &why);
}

/// Goes on with what the service answered.
pub fn follow(app: &mut App, act: &mut Act) {
    let any = &mut app.shell.anywhere;
    let asked = any.field;
    let key = match asked {
        Field::Asked => any.asked("field"),
        Field::Writing => any.asked("put"),
        Field::Known(_) | Field::Lost => return,
    };
    let saves = &app.state.pages.saves;
    if saves.busy(&key) {
        return;
    }
    if let Some(answer) = saves.output(&key) {
        if asked == Field::Writing {
            end(app, act);
        } else {
            any.field = Field::Known(answer["field"].as_u64());
            put(app, act);
        }
        return;
    }
    let why = saves.error(&key).map(str::to_owned);
    match why {
        // A password field or an app Bate keeps out of, most of all: it stops listening at once.
        Some(why) => {
            let words = any.words.take().unwrap_or_default();
            leave(app, act, words, &why);
        }
        None if asked == Field::Writing => give_up(app, act),
        // What the person says is not lost with the connection.
        None => {
            any.field = Field::Lost;
            put(app, act);
        }
    }
}

/// Escape: what is heard is dropped.
fn cancel(app: &mut App, act: &mut Act) {
    // What is on its way into the field cannot be called back.
    if app.shell.anywhere.field != Field::Writing {
        end(app, act);
    }
}

/// Nothing is under way any more.
fn end(app: &mut App, act: &mut Act) {
    rest(app);
    if let Some((window, _)) = app.shell.anywhere.sign.take() {
        act.close_window(window.id());
    }
}

fn rest(app: &mut App) {
    let any = &mut app.shell.anywhere;
    any.voice.cancel();
    any.voice.dismiss_error();
    any.down = None;
    any.escape.clear();
    any.words = None;
    any.field = Field::Known(None);
}

/// It ends with `text`, which could not be put in because of `why`, in the sign.
fn leave(app: &mut App, act: &mut Act, text: String, why: &str) {
    rest(app);
    show(
        app,
        act,
        Sign::Left {
            words: text,
            why: why.to_owned(),
        },
    );
}

fn show_state(app: &mut App, act: &mut Act) {
    let any = &app.shell.anywhere;
    let sign = if any.voice.is_listening() {
        Sign::Listening(any.voice.partial().to_owned())
    } else if any.field == Field::Writing {
        Sign::Writing
    } else {
        Sign::Transcribing
    };
    show(app, act, sign);
}

// ---- The sign ----

/// What the sign says.
#[derive(Clone, PartialEq, Eq)]
pub enum Sign {
    /// The microphone is open, and these words were heard so far.
    Listening(String),
    /// What was heard is written down, or waits for the field.
    Transcribing,
    /// The words are on their way into the field, and cannot be called back.
    Writing,
    /// What could not be put in (nothing, when nothing was heard), and why.
    Left { words: String, why: String },
}

const WIDTH: f32 = 360.0;
/// The most of the words heard so far that fits in its line.
const TAIL: usize = 34;
/// The least of a reason that fits in a line of it.
const WHY_LINE: usize = 48;
/// What its window is found by.
const TITLE: &str = "Bate Dictation";

impl Sign {
    pub fn size(&self) -> (f32, f32) {
        let height = match self {
            Sign::Listening(_) | Sign::Transcribing | Sign::Writing => {
                CONTROL_H_SMALL + 2.0 * SPACE_2
            }
            Sign::Left { words, why } if words.is_empty() => {
                let lines = why.chars().count().div_ceil(WHY_LINE).clamp(1, 6);
                2.0 * SPACE_3 + lines as f32 * LEADING_SMALL + SPACE_2 + CONTROL_H_SMALL
            }
            Sign::Left { .. } => 168.0,
        };
        (WIDTH, height)
    }
}

/// The sign says `sign`: in the window that is open, or in one of another size.
fn show(app: &mut App, act: &mut Act, sign: Sign) {
    let any = &mut app.shell.anywhere;
    if let Some((window, proxy)) = &any.sign {
        if window.is_open() && window.runtime().state().size() == sign.size() {
            proxy.send(move |shown: &mut Sign, _| *shown = sign);
            return;
        }
        // Also one that is only asked for, and not open yet: nothing would close it later.
        act.close_window(window.id());
    }
    any.sign = Some(open(act, sign, app.settings.look.choice()));
}

/// Opens the sign's window, which leaves the keys and the app in front as they are.
pub fn open(act: &mut Act, sign: Sign, scheme: SchemeChoice) -> (Rc<Window<Sign>>, Proxy<Sign>) {
    let size = sign.size();
    let window = Window::new(TITLE, size, sign, view as fn(&Sign, &Cx) -> El<Sign>)
        .level(WindowLevel::Status)
        .borderless()
        .resizable(false)
        // Over the foot of the screen, out of the way of what is written.
        .place(WindowPlace::PointerScreenAnchored {
            anchor: Anchor::BOTTOM,
            x: 0.5,
            y: 0.96,
        });
    let proxy = {
        let mut rt = window.runtime();
        prepare(&mut rt);
        rt.set_scheme(scheme);
        rt.proxy()
    };
    // weft takes in what was sent before the window was open once it is made and before it is
    // shown: the one moment in which the keys can be kept from it.
    #[cfg(target_os = "macos")]
    proxy.send(|_: &mut Sign, _| system::take_no_keys());
    act.open_window(&window);
    (Rc::new(window), proxy)
}

fn prepare(rt: &mut Runtime<Sign>) {
    rt.set_themes(theme(weft::Scheme::Light), theme(weft::Scheme::Dark));
}

/// The sign's runtime for a picture.
pub fn runtime(sign: Sign, scale: f32, dark: bool) -> Runtime<Sign> {
    let size = sign.size();
    let view = view as fn(&Sign, &Cx) -> El<Sign>;
    let mut rt = Runtime::new_with_fonts(sign, view, size, scale, dark, crate::window::fonts());
    prepare(&mut rt);
    rt
}

fn view(sign: &Sign, cx: &Cx) -> El<Sign> {
    let k = Tokens::of(cx.scheme());
    let (w, h) = sign.size();
    let root = |pad: f32| {
        col()
            .key("dictation")
            .size(w, h)
            .pad(pad)
            .fill(k.bg_raised)
            .clip()
    };
    let line = |mark: El<Sign>, said: String, ink, cancels: bool| {
        root(SPACE_2).child(
            row()
                .role(Role::Status)
                .h(CONTROL_H_SMALL)
                .gap(SPACE_2)
                .align(Align::Center)
                .pad_xy(SPACE_1, 0.0)
                .child(mark)
                .child(
                    words(said, SIZE_UI, LEADING, ink)
                        .max_lines(1)
                        .w(0.0)
                        .grow(1.0),
                )
                .children(cancels.then(|| {
                    words("Esc cancels", SIZE_SMALL, LEADING_SMALL, k.fg_muted).shrink(0.0)
                })),
        )
    };
    let dot = |ink| {
        el().size(8.0, 8.0)
            .shrink(0.0)
            .radius(RADIUS_PILL)
            .fill(ink)
    };
    match sign {
        Sign::Listening(heard) => {
            let said = if heard.is_empty() {
                "Listening…".to_owned()
            } else {
                tail(heard)
            };
            line(controls::beat(cx, dot(k.warn), 0), said, k.fg, true)
        }
        Sign::Transcribing => line(dot(k.fg_muted), "Transcribing…".into(), k.fg_muted, true),
        Sign::Writing => line(dot(k.fg_muted), "Writing…".into(), k.fg_muted, false),
        Sign::Left { words: text, why } => {
            let close = controls::action(&k, "dictation-close", "Close", Kind::Fill, true, true)
                .on_press_with(|_: &mut Sign, act: &mut Act| act.close());
            let copy = (!text.is_empty()).then(|| {
                controls::action(&k, "dictation-copy", "Copy", Kind::Primary, true, true)
                    .on_press_with(|sign: &mut Sign, act: &mut Act| {
                        if let Sign::Left { words, .. } = sign {
                            act.copy(words.clone());
                        }
                    })
            });
            let said = (!text.is_empty()).then(|| {
                col()
                    .key("dictation-words")
                    .grow(1.0)
                    .h(0.0)
                    .scroll_y()
                    .child(
                        words(text.clone(), SIZE_CHAT, LEADING_CHAT, k.fg)
                            .shrink(0.0)
                            .selectable(),
                    )
            });
            let why = words(why.clone(), SIZE_SMALL, LEADING_SMALL, k.fg_muted)
                .role(Role::Alert)
                .shrink(0.0);
            root(SPACE_3)
                .gap(SPACE_2)
                .justify(Justify::SpaceBetween)
                .children(said)
                .child(why)
                .child(
                    row()
                        .shrink(0.0)
                        .gap(SPACE_2)
                        .justify(Justify::End)
                        .child(close)
                        .children(copy),
                )
        }
    }
}

/// The end of `heard` that fits in the sign's line, from a word on.
fn tail(heard: &str) -> String {
    let count = heard.chars().count();
    if count <= TAIL {
        return heard.to_owned();
    }
    let cut: String = heard.chars().skip(count - TAIL).collect();
    let from = cut.find(' ').map_or(0, |at| at + 1);
    format!("…{}", &cut[from..])
}

/// The file the choice is kept in, in the window's folder.
pub(crate) fn file(home: &std::path::Path) -> PathBuf {
    home.join("dictate-key.json")
}

#[cfg(target_os = "macos")]
mod system {
    use super::TITLE;
    use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, Sel};
    use objc2::{MainThreadMarker, msg_send, sel};
    use objc2_app_kit::NSApplication;
    use std::sync::OnceLock;

    /// What the class of the window says itself when it is asked whether a window of it can be
    /// key, and whether it can be main.
    static SAID: OnceLock<[Imp; 2]> = OnceLock::new();

    type Can = extern "C-unwind" fn(&AnyObject, Sel) -> Bool;

    extern "C-unwind" fn can_be_key(window: &AnyObject, ask: Sel) -> Bool {
        can(window, ask, 0)
    }

    extern "C-unwind" fn can_be_main(window: &AnyObject, ask: Sel) -> Bool {
        can(window, ask, 1)
    }

    fn can(window: &AnyObject, ask: Sel, which: usize) -> Bool {
        // SAFETY: a plain getter of a window; what was there before has the same arguments and
        // result.
        unsafe {
            let title: objc2::rc::Retained<objc2_foundation::NSString> = msg_send![window, title];
            match SAID.get() {
                Some(said) if title.to_string() != TITLE => {
                    std::mem::transmute::<Imp, Can>(said[which])(window, ask)
                }
                _ => Bool::NO,
            }
        }
    }

    /// The style of a panel whose clicks do not bring its app forward.
    const NONACTIVATING: usize = 1 << 7;

    /// The sign's window takes no keys and does not bring Bate forward, shown or clicked. It keeps
    /// its class: AppKit and winit observe the window, and both throw when they stop observing one
    /// whose class is another by then. So its class is asked first here for every window, and is a
    /// panel's only while the style is set that a window of another class does not take.
    pub(super) fn take_no_keys() {
        let (Some(main), Some(panel)) = (MainThreadMarker::new(), AnyClass::get(c"NSPanel")) else {
            return;
        };
        for window in &NSApplication::sharedApplication(main).windows() {
            if window.title().to_string() != TITLE {
                continue;
            }
            let window: &AnyObject = window.as_ref();
            // SAFETY: plain messages to a window on the main thread. The functions given to its
            // class have the arguments and the result both selectors have. `NSPanel` is a subclass
            // of `NSWindow`, needs no more room than the object has, and is its class for one
            // setter alone.
            unsafe {
                SAID.get_or_init(|| {
                    let class: &AnyClass = msg_send![window, class];
                    let give = |ask: Sel, answer: Can| {
                        let method = class.instance_method(ask).expect("a window's own question");
                        method.set_implementation(std::mem::transmute::<Can, Imp>(answer))
                    };
                    [
                        give(sel!(canBecomeKeyWindow), can_be_key),
                        give(sel!(canBecomeMainWindow), can_be_main),
                    ]
                });
                let own = window.class();
                if panel.instance_size() <= own.instance_size() {
                    AnyObject::set_class(window, panel);
                    let style: usize = msg_send![window, styleMask];
                    let _: () = msg_send![window, setStyleMask: style | NONACTIVATING];
                    AnyObject::set_class(window, own);
                }
            }
        }
    }
}
