//! Hold to talk: the key that listens while it is down. It is held in the window, not saved by the
//! service: the person's choice is a small file in the window's folder, and the system's hot key is
//! taken only while Bate is the app in front, so the keys stay free for every other app.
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

/// What the window knows of its talk key.
pub struct Key {
    /// The chord the person chose; none is off.
    pub shortcut: Option<String>,
    /// The chord the system gave, and its hold on it.
    held: Option<(String, Held)>,
    /// Bate is the app in front: the system's key is taken only then.
    pub front: bool,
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
            error: None,
            home: None,
        }
    }
}

impl Key {
    /// The folder that keeps the choice; it is read now.
    pub fn keep_in(&mut self, home: PathBuf) {
        if let Some(text) = std::fs::read_to_string(file(&home))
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
        }
        self.home = Some(home);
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

fn file(home: &std::path::Path) -> PathBuf {
    home.join("talk-key.json")
}

/// Takes the key from the system when it is wanted (a chord is chosen, and Bate is in front) and
/// lets it go when it is not. A refusal is kept for Settings, and what was held stays.
pub fn sync(app: &mut App) {
    let talk = &app.shell.talk;
    let wanted = talk
        .shortcut
        .as_deref()
        .filter(|_| talk.front)
        .and_then(|text| Shortcut::parse(text).ok());
    let wanted = wanted.map(|s| s.to_string());
    // Quick Ask comes first: not before it has said what it holds, and not the chord it holds.
    if let Some(text) = &wanted {
        let quick = &app.shell.quick;
        if quick.waiting() {
            app.shell.talk.held = None;
            return;
        }
        if quick.shortcut() == Some(text.as_str()) {
            app.shell.talk.held = None;
            app.shell.talk.error = Some(format!(
                "{} is Quick Ask's shortcut: choose another",
                display(text)
            ));
            return;
        }
    }
    let talk = &app.shell.talk;
    if talk.held.as_ref().map(|(text, _)| text) == wanted.as_ref() {
        return;
    }
    let fresh = match wanted {
        Some(text) => match take(app, &text) {
            Ok(held) => Some((text, held)),
            Err(why) => {
                app.shell.talk.error = Some(why);
                return;
            }
        },
        None => None,
    };
    app.shell.talk.error = None;
    app.shell.talk.held = fresh;
}

fn take(app: &mut App, text: &str) -> Result<Held, String> {
    let shortcut = Shortcut::parse(text)?;
    let proxy = app
        .proxy()
        .cloned()
        .ok_or("the window is not ready for a shortcut yet")?;
    let on = Box::new(move |edge: Edge, at_ms: u64| {
        proxy.send(move |app: &mut App, act| app.talk_edge(edge, at_ms, act));
    });
    app.shell.quick.keys.hold_edges(&shortcut, on)
}

/// Makes `shortcut` (`None` is off) the talk key. The new key is taken before the old one is let
/// go, so a refused key leaves the old one working.
pub fn set(app: &mut App, shortcut: Option<&str>) {
    app.settings.recording_talk = false;
    let parsed = match shortcut.map(Shortcut::parse).transpose() {
        Ok(parsed) => parsed.map(|s| s.to_string()),
        Err(why) => {
            app.shell.talk.error = Some(why);
            return;
        }
    };
    let old = std::mem::replace(&mut app.shell.talk.shortcut, parsed);
    sync(app);
    if app.shell.talk.error.is_some() {
        app.shell.talk.shortcut = old;
        return;
    }
    if let Some(home) = &app.shell.talk.home
        && std::fs::create_dir_all(home).is_ok()
    {
        // A store that cannot be written only means the choice is not kept.
        let _ = std::fs::write(
            file(home),
            json!({"shortcut": app.shell.talk.shortcut}).to_string(),
        );
    }
}

pub fn group(app: &App, cx: &Cx, k: &Tokens) -> V {
    let talk = &app.shell.talk;
    let focused = cx.is_focused(SHORTCUT);
    let recording = app.settings.recording_talk && focused;
    let words = if recording {
        "Press the keys…".to_owned()
    } else {
        talk.shortcut
            .as_deref()
            .map_or_else(|| "Set a shortcut".to_owned(), display)
    };
    let kind = if recording { Kind::Primary } else { Kind::Fill };
    let mut button = small(k, SHORTCUT, &words, kind, true)
        .label("Hold to talk shortcut")
        .on_press_with(|app: &mut App, act| {
            app.settings.recording_talk = true;
            act.focus(SHORTCUT);
        });
    if recording {
        button = button.on_key(|app: &mut App, ev| match pressed(ev) {
            Pressed::Chord(shortcut) => {
                set(app, Some(&shortcut));
                true
            }
            Pressed::Cancelled => {
                app.settings.recording_talk = false;
                true
            }
            Pressed::Left => {
                app.settings.recording_talk = false;
                false
            }
            Pressed::Ignored => true,
        });
    }
    let mut items = vec![button];
    if talk.shortcut.is_some() {
        items.push(
            small(k, "settings-talk-shortcut-clear", "Clear", Kind::Fill, true)
                .on_press(|app: &mut App| set(app, None)),
        );
    }
    let setting = forms::setting(
        k,
        "Hold to talk",
        Some(
            "Hold the keys while Bate is in front to speak, and let go to stop. A quick tap keeps listening until the next tap. Esc cancels. It needs Ctrl, Alt or Cmd.",
        ),
        controls_of(app, k, &run_key("talk-shortcut"), items),
    );
    let setting = match &talk.error {
        Some(why) => weft::col().child(setting).child(under_row(k, why)),
        None => setting,
    };
    forms::group(
        k,
        Section::Voice.id(),
        Section::Voice.title(),
        vec![setting],
    )
}
