//! What a page asks in a dialog: weft's [`weft_kit::Dialog`] with a body that scrolls when it is
//! long, and its buttons, always in sight at the end of the bottom line, the main one last. A body
//! that scrolls has a line under it and, until its end was seen, says that there is more.

use crate::app::App;
use crate::controls::{kit_cx_window, words};
use crate::tokens::*;
use weft::{Align, Cx, El, Justify, col, el, row};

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
pub fn dialog(k: &Tokens, cx: &Cx, ask: Ask, dismiss: impl Fn(&mut App) + 'static) -> [V; 2] {
    let window = cx.size();
    let width = THREAD_W.min(window.0 - 2.0 * SPACE_4);
    // What the dialog has above and below what scrolls: its padding, the title, the line and the
    // buttons.
    let room = window.1 - 2.0 * SPACE_4;
    let key = format!("{}-body", ask.key);
    // What the last frame showed: whether the body scrolls, and whether all of it was seen.
    let (scrolls, more) = cx.scroll(&key).map_or((false, false), |seen| {
        let scrolls = seen.content.h > seen.viewport.h + 0.5;
        (scrolls, scrolls && !seen.at_end)
    });
    let body = col()
        .key(key)
        .scroll_y()
        .max_h(room - CONTROL_H - ROW_H - 2.0 * SPACE_5 - 2.0 * SPACE_4 - 1.0)
        .child(ask.body);
    let line = scrolls.then(|| {
        el().key(format!("{}-rule", ask.key))
            .h(1.0)
            .shrink(0.0)
            .fill(k.border)
    });
    // A field can be cut under the line at any height, so it is said that the form goes on.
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
            .child(col().child(body).children(line))
            .child(actions)
            .on_dismiss(move |app: &mut App, _| dismiss(app));
        if let Some(focus) = ask.focus {
            d = d.initial_focus(focus);
        }
        d.build(cx)
    })
}
