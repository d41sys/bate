//! The fill under the row of a list that the pointer is on: one for the whole list, which slides
//! from row to row. It is there at once on the first row the pointer comes to, and on the row that
//! scrolling brings under it; with reduced motion it never slides (`El::shared`).

use crate::app::App;
use crate::controls;
use crate::tokens::*;
use weft::{El, el};

/// How long the fill waits on a row the pointer has left, so that it is still there to slide on
/// from when the pointer has crossed the gap to the next row.
const LINGER: f32 = 0.08;

/// The row the pointer is on, of the one list it can be on.
#[derive(Debug, Default)]
pub struct Pointed {
    row: Option<String>,
    left: bool,
    /// How far the list is scrolled.
    offset: f32,
    /// The rows have moved since the pointer came to one.
    moved: bool,
    /// One more for the first row reached after they moved: a fill of another run is another fill,
    /// which does not slide from the one before.
    run: u32,
}

impl Pointed {
    /// The row that has the fill.
    pub fn row(&self) -> Option<&str> {
        self.row.as_deref()
    }

    fn hover(&mut self, row: &str, on: bool) {
        if on {
            self.left = false;
            if self.row() != Some(row) {
                self.row = Some(row.to_owned());
                self.run = self
                    .run
                    .wrapping_add(u32::from(std::mem::take(&mut self.moved)));
            }
        } else if self.row() == Some(row) {
            self.left = true;
        }
    }

    /// The list is scrolled to `offset`: the rows moved under the pointer, unless only their number
    /// changed.
    pub fn scrolled(&mut self, offset: f32) {
        self.moved |= offset != self.offset;
        self.offset = offset;
    }

    pub fn forget(&mut self) {
        self.row = None;
        self.left = false;
    }
}

/// `row`, with nothing in it yet, as the one of its list with this `key`: the fill is under what
/// is put in it.
pub fn row(app: &App, k: &Tokens, key: &str, row: El<App>) -> El<App> {
    let own = key.to_owned();
    let row = row.on_hover(move |app: &mut App, on| app.pointed.hover(&own, on));
    if app.pointed.row() != Some(key) {
        return row;
    }
    row.child(
        // A key of its own: what else is first in a row has none, and weft would take one for the other.
        el().key(format!("{key}:pointed"))
            .absolute()
            .left(0.0)
            .right(0.0)
            .top(0.0)
            .bottom(0.0)
            .radius(RADIUS_M)
            .fill(k.bg_hover)
            .shared(format!("pointed-{}", app.pointed.run))
            .animate(controls::slip()),
    )
}

/// What is round the lists: it takes the fill away once the pointer is on no row of them.
pub fn list(app: &App, list: El<App>) -> El<App> {
    let list = list.on_hover(|app: &mut App, on| {
        if !on {
            app.pointed.forget();
        }
    });
    if app.pointed.left {
        list.on_interval(LINGER, |app: &mut App| {
            if app.pointed.left {
                app.pointed.forget();
            }
        })
    } else {
        list
    }
}
