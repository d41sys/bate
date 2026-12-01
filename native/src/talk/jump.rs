//! The way back to the latest message (`.jump`): a round button over the foot of the log while
//! the person reads further up. Pressed, the log goes to its end and holds on to it again.
//!
//! What weft gives the view at the pinned revision is no scroll position (`Cx` has none and there
//! is no `on_scroll`). So the one fact the button follows is [`Jump::away`], set by [`scrolled`];
//! the window sets it by what it does itself (a hit is shown, a message is sent, the button is
//! pressed) and, until weft has a scroll hook, by what the list tells the app: which rows it built.
//!
//! * The list builds the rows in and about the view (the view and 240 px past it): all of them when
//!   the view runs, in the order of the rows, then the rows that a scroll brings in. The last row is
//!   built only when the view is at the end, or near it. So the highest row built since the view
//!   last ran is the last row of the conversation exactly when the person is at (near) the end
//!   ([`Jump::built`]). A scroll down shows it at once; a scroll up shows it when the view runs
//!   again, which drops the rows that the scroll left far behind.
//! * [`Jump::sync`] reads that, and changes `away` when what it says changes. It runs at each run
//!   of the view ([`Jump::pass`], which also starts the count of the rows again) and when the pointer
//!   passes from one row to another, which is what a wheel does to a pointer that stands still over
//!   the log: that is how the button follows a scroll that changes nothing else of the app's.
//! * It is not the page's 40 px: it is as near the end as the list keeps its last row built, about
//!   a screen. A scroll by a bar, or by a key, with no pointer movement and no other change, is seen
//!   at the next run of the view.
//!
//! When weft has `Cx::scroll_from_end(key)` or an `on_scroll`, a handler (or the view) calls
//! [`scrolled`] with `from_end > 40.0`, and [`Jump::sync`], [`Jump::built`] and the hover handler
//! of the rows (`view::message`) go.

use super::Page;
use crate::app::{App, LOG};
use crate::controls;
use crate::icons::{Glyph, sign_icon};
use crate::tokens::*;
use std::cell::Cell;
use weft::{Act, Align, El, Justify, col};

type V = El<App>;

/// The key of the button.
pub const JUMP: &str = "jump";

#[derive(Debug)]
pub struct Jump {
    /// The person reads further up than the end: the button shows.
    away: Cell<bool>,
    /// The highest row the list built since the view ran, and how many rows there were: none
    /// before it built any.
    highest: Cell<Option<(usize, usize)>>,
    /// What the last sync said, so that only a change of it changes `away`.
    near: Cell<bool>,
    /// The log was sent to its end and the list has not yet built the last row: what the rows say
    /// until then is the way there, not where the person is.
    chasing: Cell<bool>,
    /// The list built the first row: the log is read near its top.
    top: Cell<bool>,
    /// A job that reads `top` is waiting for the window's next turn.
    poked: Cell<bool>,
}

impl Default for Jump {
    fn default() -> Jump {
        Jump {
            away: Cell::new(false),
            highest: Cell::new(None),
            near: Cell::new(true),
            chasing: Cell::new(false),
            top: Cell::new(false),
            poked: Cell::new(false),
        }
    }
}

impl Jump {
    /// Whether the button shows.
    pub fn away(&self) -> bool {
        self.away.get()
    }

    pub(super) fn reset(&mut self) {
        *self = Jump::default();
    }

    /// The list built row `i` of `count`.
    pub fn built(&self, i: usize, count: usize) {
        if self.highest.get().is_none_or(|(top, _)| i >= top) {
            self.highest.set(Some((i, count)));
        }
        if i == 0 {
            self.top.set(true);
        }
    }

    /// The view runs: what the rows built since the last run say is read, and they are counted
    /// again from this run's.
    pub fn pass(&self) {
        self.sync();
        self.highest.set(None);
    }

    /// The first row was built since this was last asked: once. It is the list's way of telling
    /// that the log is read near its top, where an older page is wanted.
    /// True once for each wait of the window's turn: a job is to be sent.
    pub(super) fn poke(&self) -> bool {
        !self.poked.replace(true)
    }

    pub(super) fn poked(&self) {
        self.poked.set(false);
    }

    /// Not while the log is on its way to its end: the first row is built where it was before.
    pub fn take_top(&self) -> bool {
        !self.chasing.get() && self.top.replace(false)
    }

    /// What the rows built say about where the person is: at the end when the highest one is the
    /// last of the conversation. `away` changes only when that changes, so that what the window set
    /// itself (a hit shown, the button pressed) stands until the rows say otherwise.
    pub fn sync(&self) {
        let Some((top, count)) = self.highest.get() else {
            return;
        };
        let near = top + 1 >= count;
        if self.chasing.get() {
            if !near {
                return;
            }
            self.chasing.set(false);
            // The first row was built on the way, not read.
            self.top.set(false);
        }
        if near != self.near.get() {
            self.near.set(near);
            self.away.set(!near);
        }
    }
}

/// The log is read at `away` (further up than the end) or at its end: the one hook for a view of
/// where the log is scrolled to.
pub fn scrolled(app: &mut App, away: bool) {
    app.talk.jump.away.set(away);
}

/// The log goes to its end and holds on to it: the button goes.
pub fn to_end(app: &mut App, act: &mut Act) {
    scrolled(app, false);
    app.talk.jump.chasing.set(true);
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
                .tooltip("Go to the latest message")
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

impl Page {
    /// The row builder's call: the list built row `i`.
    pub fn built(&self, i: usize, count: usize) {
        self.jump.built(i, count);
    }
}
