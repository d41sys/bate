//! The way back to the latest message (`.jump`): a round button over the foot of the log while
//! the person reads further up. Pressed, the log goes to its end and holds on to it again.
//!
//! Where the person reads is what the log's scroll view says (`El::on_scroll`, [`scrolled`]): as the
//! page's `onScroll` has it, the person is reading further up when the view is 40 px or more from
//! the end of the log, and the page before the oldest one read is asked for when the view is less
//! than 300 px from the top.

use crate::app::{App, LOG};
use crate::controls::{self, Tip};
use crate::icons::{Glyph, sign_icon};
use crate::tokens::*;
use weft::{Act, Align, El, Justify, ScrollState, col};

type V = El<App>;

/// The key of the button.
pub const JUMP: &str = "jump";

/// How far from the end of the log the view is still at it, in px (`scrollHeight - scrollTop -
/// clientHeight < 40`).
pub const AT_END: f32 = 40.0;
/// How near the top of the log the view is read for an older page to be asked for, in px
/// (`scrollTop < 300`).
pub const NEAR_TOP: f32 = 300.0;

#[derive(Debug, Default)]
pub struct Jump {
    /// The person reads further up than the end: the button shows.
    away: bool,
}

impl Jump {
    /// Whether the button shows.
    pub fn away(&self) -> bool {
        self.away
    }

    pub(super) fn reset(&mut self) {
        *self = Jump::default();
    }
}

/// The log's view moved, or its content or its size changed: the button shows while the person
/// reads further up, and an older page is asked for (if there is one and none is on its way) when
/// the view is near the top.
pub fn scrolled(app: &mut App, view: ScrollState) {
    let from_end = view.content.h - view.offset.y - view.viewport.h;
    app.talk.jump.away = from_end >= AT_END;
    if view.offset.y < NEAR_TOP {
        app.read_older();
    }
}

/// The log goes to its end and holds on to it: the button goes with the scroll.
pub fn to_end(_app: &mut App, act: &mut Act) {
    act.scroll_to_end(LOG);
}

/// `.jump button.round`: an arrow down on a raised round, over the log's foot, when the person
/// reads further up. The box with no height is always there, so that what follows it in the sheet
/// (the message box, and the focus in it) keeps its place whether the button shows or not.
pub fn button(app: &App, k: &Tokens) -> V {
    // As the page has it: a box with no height after the log, the button over the log's foot.
    let mut jump = col()
        .key("jump-box")
        .h(0.0)
        .shrink(0.0)
        .align(Align::Center);
    if app.talk.jump.away() && !app.shown.is_empty() {
        jump = jump.child(
            controls::button(k, JUMP.to_owned(), "Go to the latest message", false)
                .tip("Go to the latest message")
                .size(CONTROL_H, CONTROL_H)
                .radius(RADIUS_PILL)
                .fill(k.bg_raised)
                .shadows(shadow_2(k.scheme))
                .hover_fill(k.fill_hover())
                .justify(Justify::Center)
                .child(sign_icon(Glyph::ArrowDown, k.fg))
                .on_press_with(|app: &mut App, act| to_end(app, act))
                .absolute()
                .bottom(SPACE_2),
        );
    }
    jump
}
