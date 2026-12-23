//! What a page asks in a dialog: weft's [`weft_kit::Dialog`] with a body that scrolls when it is
//! long, and its buttons under it, always in sight.

use crate::app::App;
use crate::controls::kit_cx_window;
use crate::tokens::*;
use weft::{El, col};

type V = El<App>;

/// A dialog's words and buttons.
pub struct Ask {
    /// The panel's key; the dim is `<key>:scrim`.
    pub key: String,
    pub title: String,
    pub body: V,
    pub actions: V,
    /// What holds the focus when it opens, else the first thing that can.
    pub focus: Option<String>,
}

/// The dim and the panel, one after the other. Esc, a press outside the panel and whatever else
/// calls `dismiss` shut it.
pub fn dialog(
    k: &Tokens,
    window: (f32, f32),
    ask: Ask,
    dismiss: impl Fn(&mut App) + 'static,
) -> [V; 2] {
    let width = THREAD_W.min(window.0 - 2.0 * SPACE_4);
    // What the dialog has above and below what scrolls: its padding, the title and the buttons.
    let room = window.1 - 2.0 * SPACE_4;
    let body = col()
        .key(format!("{}-body", ask.key))
        .scroll_y()
        .max_h(room - CONTROL_H - ROW_H - 2.0 * SPACE_5 - 2.0 * SPACE_4)
        .child(ask.body);
    kit_cx_window(k.scheme, window, |cx| {
        let mut d = weft_kit::Dialog::new(ask.key, ask.title)
            .size(width)
            .child(body)
            .child(ask.actions)
            .on_dismiss(move |app: &mut App, _| dismiss(app));
        if let Some(focus) = ask.focus {
            d = d.initial_focus(focus);
        }
        d.build(cx)
    })
}
