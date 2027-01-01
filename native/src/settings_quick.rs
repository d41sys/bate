//! Quick Ask (`QuickSettings.tsx`): the shortcut that opens its panel, and the two things it may
//! take from the screen. The shortcut is recorded from the next chord pressed in the window and
//! registered with the system (`quick_ask`) before the service keeps it, so that a key another app
//! holds is told to the person here and not kept.

use crate::app::App;
use crate::forms::{self, Kind};
use crate::settings::{
    HELPER, QUICK, Section, controls_of, load_problem, loading, run_key, small, with_error,
};
use crate::settings_helper;
use crate::tokens::*;
use serde::Deserialize;
use serde_json::json;
use weft::{Cx, El, KeyEvent};

type V = El<App>;

/// The Shortcut button, which takes the focus while it records.
pub const SHORTCUT: &str = "settings-shortcut";

#[derive(Debug, Deserialize)]
struct Quick {
    shortcut: Option<String>,
    selection: bool,
    screenshot: bool,
}

/// What a key press makes of a shortcut recorded: a chord to save, nothing yet (a key that cannot
/// be one, or a modifier), or the end of the recording.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pressed {
    Chord(String),
    Ignored,
    Cancelled,
    Left,
}

/// The shortcut a key press makes, in the service's words (`Ctrl+Alt+Space`): the key a letter, a
/// digit, `Space` or `F1` to `F12`, with Ctrl, Alt or Cmd held. A press that cannot be a shortcut
/// is `None`.
pub fn chord(ev: &KeyEvent) -> Option<String> {
    let key = match ev.key.as_str() {
        "Space" | " " => "Space".to_owned(),
        other => {
            let mut chars = other.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) if c.is_ascii_alphanumeric() => c.to_ascii_uppercase().to_string(),
                _ => {
                    let n: u32 = other.strip_prefix('F')?.parse().ok()?;
                    if !(1..=12).contains(&n) || other.starts_with("F0") {
                        return None;
                    }
                    other.to_owned()
                }
            }
        }
    };
    let m = ev.mods;
    if !(m.ctrl || m.alt || m.cmd) {
        return None;
    }
    let mut parts = Vec::new();
    for (held, name) in [
        (m.ctrl, "Ctrl"),
        (m.alt, "Alt"),
        (m.shift, "Shift"),
        (m.cmd, "Cmd"),
    ] {
        if held {
            parts.push(name.to_owned());
        }
    }
    parts.push(key);
    Some(parts.join("+"))
}

/// What the recorder does with `ev`.
pub fn pressed(ev: &KeyEvent) -> Pressed {
    match ev.key.as_str() {
        "Escape" => Pressed::Cancelled,
        "Tab" => Pressed::Left,
        "Shift" | "Control" | "Alt" | "Meta" => Pressed::Ignored,
        _ => chord(ev).map_or(Pressed::Ignored, Pressed::Chord),
    }
}

/// `Shift+Cmd+Space` as the Mac writes it.
pub fn display(shortcut: &str) -> String {
    shortcut
        .split('+')
        .map(|part| match part {
            "Ctrl" => "⌃",
            "Alt" => "⌥",
            "Shift" => "⇧",
            "Cmd" => "⌘",
            other => other,
        })
        .collect()
}

/// Sets the shortcut (`None` clears it): the system takes it first, and the service keeps it only
/// when the system does.
pub(crate) fn set_shortcut(app: &mut App, shortcut: Option<&str>) {
    app.settings.recording = false;
    if let Err(why) = crate::quick_ask::hold(app, shortcut) {
        crate::quick_ask::refused(app, why);
        return;
    }
    // What was asked before this does not say what is kept now, and must not let the key go.
    app.state.pages.outdate(crate::quick_ask::KEPT);
    app.shell.quick.saving = true;
    app.run(
        &run_key("shortcut"),
        "set_quick_ask",
        json!({"shortcut": shortcut}),
        &[QUICK],
    );
}

pub fn group(app: &App, cx: &Cx, k: &Tokens) -> V {
    let mut rows = Vec::new();
    rows.extend(loading(app, k, QUICK));
    rows.extend(load_problem(app, k, QUICK));
    rows.extend(load_problem(app, k, HELPER).filter(|_| app.state.pages.error(QUICK).is_none()));
    if let Some(quick) = app.state.pages.value::<Quick>(QUICK) {
        // The view runs again when the focus leaves, so a button that lost it stops recording.
        let focused = cx.is_focused(SHORTCUT);
        let recording = app.settings.recording && focused;
        let words = if recording {
            "Press the keys…".to_owned()
        } else {
            quick
                .shortcut
                .as_deref()
                .map_or_else(|| "Set a shortcut".to_owned(), display)
        };
        let kind = if recording { Kind::Primary } else { Kind::Fill };
        let mut button = small(k, SHORTCUT, &words, kind, true)
            .label("Shortcut")
            .on_press_with(|app: &mut App, act| {
                app.settings.recording = true;
                act.focus(SHORTCUT);
            });
        if recording {
            button = button.on_key(|app: &mut App, ev| match pressed(ev) {
                Pressed::Chord(shortcut) => {
                    set_shortcut(app, Some(&shortcut));
                    true
                }
                Pressed::Cancelled => {
                    app.settings.recording = false;
                    true
                }
                Pressed::Left => {
                    app.settings.recording = false;
                    false
                }
                Pressed::Ignored => true,
            });
        }
        let mut items = vec![button];
        if quick.shortcut.is_some() {
            items.push(
                small(k, "settings-shortcut-clear", "Clear", Kind::Fill, true)
                    .on_press(|app: &mut App| set_shortcut(app, None)),
            );
        }
        rows.push(with_error(
            app,
            k,
            forms::setting(
                k,
                "Shortcut",
                Some("Opens a small panel over any app, to ask a bot at once. Off until you set one. It needs Ctrl, Alt or Cmd. “Quick Ask…” in the menu bar opens the same panel."),
                controls_of(app, k, &run_key("shortcut"), items),
            ),
            &run_key("shortcut"),
        ));
        let missing = settings_helper::installed(app) == Some(false);
        let switches = [
            (
                "selection",
                "Use selected text",
                "The text selected in the front app goes with your question as a quote, and the answer can take its place when you press Replace. macOS asks for Accessibility the first time.",
                quick.selection,
            ),
            (
                "screenshot",
                "Attach a screenshot",
                "The screen, or a window you pick, goes with your question as a picture. macOS asks for Screen Recording the first time.",
                quick.screenshot,
            ),
        ];
        for (name, title, hint, on) in switches {
            let hint = if missing {
                format!("Needs Bate Helper, on the Devices page. {hint}")
            } else {
                hint.to_owned()
            };
            let key = run_key(name);
            rows.push(with_error(
                app,
                k,
                forms::setting(
                    k,
                    title,
                    Some(&hint),
                    forms::bare_switch(k, format!("settings-{name}"), title, on, !missing || on, {
                        let key = key.clone();
                        move |app: &mut App| {
                            app.run(&key, "set_quick_ask", json!({ (name): !on }), &[QUICK]);
                        }
                    }),
                ),
                &key,
            ));
        }
    }
    forms::group(k, Section::Quick.id(), Section::Quick.title(), rows)
}
