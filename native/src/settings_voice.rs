//! Hold to talk: the key that listens while it is down. It is held in the window, not saved by the
//! service: the person's choice is a small file in the window's folder, and the system's hot key is
//! taken only while Bate is the app in front, so the keys stay free for every other app. The key of
//! dictation into any app (`dictate`) is another of the same kind, taken while its switch is on.
//! (`ptt_decide` in `voice` says what a press, a release or Escape does.)

use crate::app::App;
use crate::forms::{self, Kind};
use crate::quick_ask::{Edge, Held};
use crate::settings::{Section, controls_of, run_key, small, under_row};
use crate::settings_quick::{Pressed, display, pressed};
use crate::tokens::*;
use proto::quick::Shortcut;
use serde_json::json;
use std::path::PathBuf;
use weft::{Cx, El};

type V = El<App>;

/// The chord that talks until the person chooses another, or none.
pub const DEFAULT: &str = "Ctrl+Alt+Space";
/// The Shortcut button, which takes the focus while it records.
pub const SHORTCUT: &str = "settings-talk-shortcut";
/// The same for dictation into any app.
pub const ANYWHERE_SHORTCUT: &str = "settings-dictate-shortcut";

/// What the window knows of its talk key.
pub struct Key {
    /// The chord the person chose; none is off.
    pub shortcut: Option<String>,
    /// The chord the system gave, and its hold on it.
    held: Option<(String, Held)>,
    /// Bate is the app in front: the talk key is taken from the system only then.
    pub front: bool,
    /// The key is wanted at all: the switch of dictation into any app, whose key is taken
    /// whichever app is in front.
    pub on: bool,
    everywhere: bool,
    /// Why the system would not give the key, said in Settings.
    pub error: Option<String>,
    /// Where the choice is kept; none keeps nothing.
    home: Option<PathBuf>,
}

impl Default for Key {
    fn default() -> Key {
        Key {
            shortcut: Some(DEFAULT.to_owned()),
            held: None,
            front: false,
            on: true,
            everywhere: false,
            error: None,
            home: None,
        }
    }
}

impl Key {
    /// The key of dictation into any app: off until the person turns it on.
    pub fn anywhere() -> Key {
        Key {
            shortcut: Some(crate::dictate::DEFAULT.to_owned()),
            on: false,
            everywhere: true,
            ..Key::default()
        }
    }

    fn file(&self, home: &std::path::Path) -> PathBuf {
        if self.everywhere {
            crate::dictate::file(home)
        } else {
            home.join("talk-key.json")
        }
    }

    /// The folder that keeps the choice; it is read now.
    pub fn keep_in(&mut self, home: PathBuf) {
        if let Some(text) = std::fs::read_to_string(self.file(&home))
            .ok()
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        {
            // `{"shortcut": null}` is off; a text nobody can parse is the default.
            self.shortcut = match text.get("shortcut") {
                Some(serde_json::Value::Null) => None,
                Some(serde_json::Value::String(s)) => {
                    Shortcut::parse(s).ok().map(|s| s.to_string())
                }
                _ => self.shortcut.take(),
            };
            if self.everywhere {
                self.on = text["on"] == true;
            }
        }
        self.home = Some(home);
    }

    /// Writes the choice down. A store that cannot be written only means that it is not kept.
    pub fn save(&self) {
        let Some(home) = &self.home else {
            return;
        };
        let mut kept = json!({"shortcut": self.shortcut});
        if self.everywhere {
            kept["on"] = json!(self.on);
        }
        if std::fs::create_dir_all(home).is_ok() {
            let _ = std::fs::write(self.file(home), kept.to_string());
        }
    }

    /// The chord the person chose.
    pub fn chord(&self) -> Option<Shortcut> {
        Shortcut::parse(self.shortcut.as_deref()?).ok()
    }

    /// The chord the system should hold now.
    fn wanted(&self) -> Option<String> {
        (self.on && (self.front || self.everywhere))
            .then(|| self.chord())
            .flatten()
            .map(|s| s.to_string())
    }

    /// What Settings shows of it, in every window.
    pub fn shown(&self) -> Shown {
        Shown {
            shortcut: self.shortcut.clone(),
            on: self.on,
            error: self.error.clone(),
        }
    }

    /// Shows what the window that holds the key said.
    pub fn show(&mut self, shown: Shown) {
        self.shortcut = shown.shortcut;
        self.on = shown.on;
        self.error = shown.error;
    }

    fn holds(&self, text: &str) -> bool {
        self.held.as_ref().is_some_and(|(held, _)| held == text)
    }

    /// Lets go of the system's key; `sync` takes it again when it is wanted.
    pub fn release(&mut self) {
        self.held = None;
    }

    /// The chord the system holds for talking now, as the Mac writes it, when it does.
    pub fn held(&self) -> Option<String> {
        self.held.as_ref().map(|(text, _)| display(text))
    }
}

/// A [`Key`] as Settings shows it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Shown {
    shortcut: Option<String>,
    on: bool,
    error: Option<String>,
}

/// Which of the window's two keys for speaking.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Which {
    /// Held while Bate is in front.
    Talk,
    /// Dictation into any app.
    Anywhere,
}

fn key(app: &mut App, which: Which) -> &mut Key {
    match which {
        Which::Talk => &mut app.shell.talk,
        Which::Anywhere => &mut app.shell.anywhere.key,
    }
}

/// Takes each key from the system when it is wanted (a chord is chosen, and Bate is in front or
/// dictation into any app is on) and lets it go when it is not. A refusal is kept for Settings, and
/// what was held stays.
pub fn sync(app: &mut App) {
    sync_one(app, Which::Talk);
    sync_one(app, Which::Anywhere);
    tell(app);
}

/// The other windows show the keys as they are: only the first window holds them.
fn tell(app: &mut App) {
    let now = [app.shell.talk.shown(), app.shell.anywhere.key.shown()];
    if !app.shell.active || app.shell.keys_told == now {
        return;
    }
    app.shell.keys_told.clone_from(&now);
    app.tell_windows(move |app, _| {
        if !app.shell.active {
            let [talk, anywhere] = now.clone();
            app.shell.talk.show(talk);
            app.shell.anywhere.key.show(anywhere);
        }
    });
}

fn sync_one(app: &mut App, which: Which) {
    let wanted = key(app, which).wanted();
    // Quick Ask comes first: not before it has said what it holds, and not the chord it holds.
    if let Some(text) = &wanted {
        if app.shell.quick.waiting() {
            if which == Which::Talk {
                app.shell.talk.held = None;
            }
            return;
        }
        let taken = if app.shell.quick.shortcut() == Some(text.as_str()) {
            Some("Quick Ask's shortcut")
        } else {
            match which {
                Which::Talk if app.shell.anywhere.key.holds(text) => {
                    Some("the shortcut of Dictate into any app")
                }
                // Also while the talk key is free: the two would clash once Bate is in front.
                Which::Anywhere if app.shell.talk.shortcut.as_deref() == Some(text.as_str()) => {
                    Some("the shortcut of Hold to talk")
                }
                _ => None,
            }
        };
        if let Some(whose) = taken {
            let key = key(app, which);
            key.held = None;
            key.error = Some(format!("{} is {whose}: choose another", display(text)));
            return;
        }
    }
    let now = key(app, which);
    if now.held.as_ref().map(|(text, _)| text) == wanted.as_ref() {
        now.error = None;
        return;
    }
    let fresh = match wanted {
        Some(text) => match take(app, which, &text) {
            Ok(held) => Some((text, held)),
            Err(why) => {
                key(app, which).error = Some(why);
                return;
            }
        },
        None => None,
    };
    let key = key(app, which);
    key.error = None;
    key.held = fresh;
}

fn take(app: &mut App, which: Which, text: &str) -> Result<Held, String> {
    let shortcut = Shortcut::parse(text)?;
    let proxy = app
        .proxy()
        .cloned()
        .ok_or("the window is not ready for a shortcut yet")?;
    let on = Box::new(move |edge: Edge, at_ms: u64| {
        proxy.send(move |app: &mut App, act| match which {
            Which::Talk => tell_edge(app, edge, at_ms),
            Which::Anywhere => crate::dictate::edge(app, edge, at_ms, act),
        });
    });
    app.shell.quick.keys.hold_edges(&shortcut, on)
}

/// The talk key goes down for the window that has the focus, whichever holds the key; that it comes
/// up is for the one that listens.
pub(crate) fn tell_edge(app: &App, edge: Edge, at_ms: u64) {
    app.tell_windows(move |app, act| {
        if edge == Edge::Up || app.shell.focused {
            app.talk_edge(edge, at_ms, act);
        } else {
            // One microphone.
            crate::talk_back::shut(app);
        }
    });
}

/// Makes `shortcut` (`None` is off) the key. The new key is taken before the old one is let go, so
/// a refused key leaves the old one working.
pub fn set(app: &mut App, which: Which, shortcut: Option<&str>) {
    app.settings.recording_talk = None;
    let shortcut = shortcut.map(str::to_owned);
    app.in_first(move |app| {
        set_here(app, which, shortcut.as_deref());
        tell(app);
    });
}

fn set_here(app: &mut App, which: Which, shortcut: Option<&str>) {
    let parsed = match shortcut.map(Shortcut::parse).transpose() {
        Ok(parsed) => parsed.map(|s| s.to_string()),
        Err(why) => {
            key(app, which).error = Some(why);
            return;
        }
    };
    let old = std::mem::replace(&mut key(app, which).shortcut, parsed);
    sync_one(app, which);
    if let Some(why) = key(app, which).error.take() {
        key(app, which).shortcut = old;
        sync_one(app, which);
        key(app, which).error = Some(why);
        return;
    }
    key(app, which).save();
    // The other may have waited for the chord this one had.
    sync(app);
}

/// The button that shows the chord and records another, and what is beside it.
fn recorder(app: &App, cx: &Cx, k: &Tokens, which: Which) -> Vec<V> {
    let (id, label, key) = match which {
        Which::Talk => (SHORTCUT, "Hold to talk shortcut", &app.shell.talk),
        Which::Anywhere => (
            ANYWHERE_SHORTCUT,
            "Dictate into any app shortcut",
            &app.shell.anywhere.key,
        ),
    };
    let recording = app.settings.recording_talk == Some(which) && cx.is_focused(id);
    let words = if recording {
        "Press the keys…".to_owned()
    } else {
        key.shortcut
            .as_deref()
            .map_or_else(|| "Set a shortcut".to_owned(), display)
    };
    let kind = if recording { Kind::Primary } else { Kind::Fill };
    let mut button =
        small(k, id, &words, kind, true)
            .label(label)
            .on_press_with(move |app: &mut App, act| {
                app.settings.recording_talk = Some(which);
                act.focus(id);
            });
    if recording {
        button = button.on_key(move |app: &mut App, ev| match pressed(ev) {
            Pressed::Chord(shortcut) => {
                set(app, which, Some(&shortcut));
                true
            }
            Pressed::Cancelled => {
                app.settings.recording_talk = None;
                true
            }
            Pressed::Left => {
                app.settings.recording_talk = None;
                false
            }
            Pressed::Ignored => true,
        });
    }
    vec![button]
}

fn with_error(k: &Tokens, key: &Key, setting: V) -> V {
    match &key.error {
        Some(why) => weft::col().child(setting).child(under_row(k, why)),
        None => setting,
    }
}

pub fn group(app: &App, cx: &Cx, k: &Tokens) -> V {
    let talk = &app.shell.talk;
    let mut items = recorder(app, cx, k, Which::Talk);
    if talk.shortcut.is_some() {
        items.push(
            small(k, "settings-talk-shortcut-clear", "Clear", Kind::Fill, true)
                .on_press(|app: &mut App| set(app, Which::Talk, None)),
        );
    }
    let hold = forms::setting(
        k,
        "Hold to talk",
        Some(
            "Hold the keys while Bate is in front to speak, and let go to stop. A quick tap keeps listening until the next tap. Esc cancels. It needs Ctrl, Alt or Cmd.",
        ),
        controls_of(app, k, &run_key("talk-shortcut"), items),
    );
    let any = &app.shell.anywhere;
    let hears = any.language.as_deref().map_or_else(
        || "It hears the language of this Mac.".to_owned(),
        |language| format!("It hears {language}, the language of this Mac."),
    );
    let on = any.key.on;
    let mut rows = vec![
        with_error(k, talk, hold),
        forms::setting(
            k,
            "Dictate into any app",
            Some(&format!(
                "Speak in any app, and the words go where the cursor is, never into a password field. {hears} Neither the sound nor the words are kept, and no model is asked."
            )),
            forms::bare_switch(
                k,
                "settings-dictate",
                "Dictate into any app",
                on,
                true,
                move |app: &mut App| crate::dictate::turn(app, !on),
            ),
        ),
    ];
    if on {
        rows.push(with_error(
            k,
            &any.key,
            forms::setting(
                k,
                "Dictation shortcut",
                Some(
                    "Hold the keys to speak, and let go to stop. A quick tap keeps listening until the next tap. Esc cancels.",
                ),
                controls_of(
                    app,
                    k,
                    &run_key("dictate-shortcut"),
                    recorder(app, cx, k, Which::Anywhere),
                ),
            ),
        ));
    }
    forms::group(k, Section::Voice.id(), Section::Voice.title(), rows)
}
