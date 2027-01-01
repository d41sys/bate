//! What a page asks in a dialog: weft's [`weft_kit::Dialog`] with a body that scrolls when it is
//! long, and its buttons, always in sight at the end of the bottom line, the main one last. A body
//! that scrolls says that there is more until its end was seen.

use crate::app::App;
use crate::controls::{kit_cx_window, words};
use crate::tokens::*;
use weft::{Align, Cx, El, Justify, col, row};

type V = El<App>;

/// The height of three lines of an error; a longer one scrolls.
const ERROR_MAX_H: f32 = 3.0 * LEADING;

/// A dialog's words and buttons.
pub struct Ask {
    /// The panel's key; the dim is `<key>:scrim`.
    pub key: String,
    pub title: String,
    pub body: V,
    /// Why what was asked for did not happen. It stays in sight over the buttons: in a body that
    /// scrolls nobody would see that it came.
    pub error: Option<V>,
    pub actions: V,
    /// What holds the focus when it opens, else the first thing that can.
    pub focus: Option<String>,
}

/// The dim and the panel, one after the other. Esc, a press outside the panel and whatever else
/// calls `dismiss` shut it.
pub fn dialog(k: &Tokens, cx: &Cx, ask: Ask, dismiss: impl Fn(&mut App) + 'static) -> [V; 2] {
    let window = cx.size();
    let width = THREAD_W.min(window.0 - 2.0 * SPACE_4);
    // What the dialog has above and below what scrolls: its padding, the title, the line and the
    // buttons.
    let mut room = window.1 - 2.0 * SPACE_4;
    if ask.error.is_some() {
        room -= ERROR_MAX_H + SPACE_4;
    }
    let key = format!("{}-body", ask.key);
    let error_key = format!("{}-why", ask.key);
    // What the last frame showed: whether there is more of the body than was seen.
    let more = (cx.scroll(&key))
        .is_some_and(|seen| seen.content.h > seen.viewport.h + 0.5 && !seen.at_end);
    let body = col()
        .key(key)
        .scroll_y()
        .max_h(room - CONTROL_H - ROW_H - 2.0 * SPACE_5 - 2.0 * SPACE_4)
        .child(ask.body);
    // A field can be cut at any height, so it is said that the form goes on.
    let actions = row()
        .align(Align::Center)
        .justify(Justify::End)
        .gap(SPACE_2)
        .children(more.then(|| {
            words("More below ↓", SIZE_SMALL, LEADING_SMALL, k.fg_muted)
                .w(0.0)
                .grow(1.0)
        }))
        .child(ask.actions);
    kit_cx_window(k.scheme, window, |cx| {
        let mut d = weft_kit::Dialog::new(ask.key, ask.title)
            .size(width)
            .child(col().child(body))
            .on_dismiss(move |app: &mut App, _| dismiss(app));
        if let Some(why) = ask.error {
            let why = col()
                .key(error_key)
                .scroll_y()
                .max_h(ERROR_MAX_H)
                .child(why);
            d = d.child(why);
        }
        d = d.child(actions);
        if let Some(focus) = ask.focus {
            d = d.initial_focus(focus);
        }
        d.build(cx)
    })
}
