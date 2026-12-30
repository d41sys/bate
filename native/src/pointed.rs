//! The fill of a list: one for the whole list, on the row the pointer is on, else on the chosen
//! one, which slides from row to row. It is there at once on the row that scrolling brings under the
//! pointer, and in a list with no row chosen on the first one the pointer comes to; with reduced
//! motion it never slides (`El::shared`).

use crate::app::{App, Screen};
use crate::controls;
use crate::tokens::*;
use weft::{Color, El, Point};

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
    /// What was pressed moves the rows: whichever comes under the resting pointer is not pointed at.
    held: bool,
    /// Where the pointer rests meanwhile, in the window.
    rests: Option<Point>,
    /// One more for the first row reached after they moved: a fill of another run is another fill,
    /// which does not slide from the one before.
    run: u32,
}

impl Pointed {
    /// The row the pointer is on.
    pub fn row(&self) -> Option<&str> {
        self.row.as_deref().filter(|_| !self.held)
    }

    /// No row is pointed at until the pointer itself moves again.
    pub fn hold(&mut self) {
        self.held = self.row.is_some();
        self.rests = None;
    }

    pub fn held(&self) -> bool {
        self.held
    }

    /// The pointer is at `at`: told as well when what is under it moves and it does not.
    fn at(&mut self, at: Option<Point>) {
        if self.rests.is_some() && self.rests != at {
            self.held = false;
        }
        self.rests = at;
    }

    fn hover(&mut self, row: &str, on: bool) {
        if on {
            self.left = false;
            if self.row.as_deref() != Some(row) {
                self.row = Some(row.to_owned());
                self.run = self
                    .run
                    .wrapping_add(u32::from(std::mem::take(&mut self.moved)));
            }
        } else if self.row.as_deref() == Some(row) {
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
        self.held = false;
    }
}

/// `row`, with nothing in it yet, as the one of its list with this `key`: the fill is under what
/// is put in it.
pub fn row(app: &App, k: &Tokens, key: &str, current: bool, row: El<App>) -> El<App> {
    over(key, fill(app, k, key, current, row))
}

/// `whole` is all of the row `key`: the pointer is on that row while it is anywhere on this.
pub fn over(key: &str, whole: El<App>) -> El<App> {
    let own = key.to_owned();
    whole.on_hover(move |app: &mut App, on| app.pointed.hover(&own, on))
}

/// The fill of the list, put in the row `key` before anything else if that is the row that has it.
/// It is one shade wherever it is, and never opaque, as it slides over the words of the rows
/// between; what the `current` row has beside it is [`rest_of`].
pub fn fill(app: &App, k: &Tokens, key: &str, current: bool, row: El<App>) -> El<App> {
    if !has(app, key, current) {
        return row;
    }
    // The pages of Settings are another list, in the same place.
    let list = if app.screen == Screen::Settings {
        "settings"
    } else {
        "app"
    };
    // A key of its own: what else is first in a row has none, and weft would take one for the other.
    let mark = format!("pointed-{list}-{}", app.pointed.run);
    row.child(controls::sliding(
        format!("pointed:{key}"),
        mark,
        k.bg_hover,
    ))
}

/// The fill is on the row `key`: the one the pointer is on, else the `current` one.
fn has(app: &App, key: &str, current: bool) -> bool {
    app.pointed.row().map_or(current, |row| row == key)
}

/// What the `current` row has under the list's fill while that is on it, so that the two together
/// are `bg_current`. It fades where it is as the fill comes and goes: the shade changes with no step.
pub fn rest_of(app: &App, k: &Tokens, key: &str, current: bool) -> Option<Color> {
    (current && has(app, key, current)).then(|| rest(k))
}

/// Thin, as the fill is under it and not over it on the way to a row above.
fn rest(k: &Tokens) -> Color {
    const THIN: f32 = 0.15;
    let (ground, over, all) = (k.bg_side, k.bg_hover, k.bg_current);
    let one = |ground: f32, over_it: f32, all: f32| {
        let under = (all - over_it * over.a) / (1.0 - over.a);
        ground + (under - ground) / THIN
    };
    Color::new(
        one(ground.r, over.r, all.r),
        one(ground.g, over.g, all.g),
        one(ground.b, over.b, all.b),
        THIN,
    )
}

/// What is round the lists: the fill goes back to the chosen row once the pointer is on none.
pub fn list(app: &App, list: El<App>) -> El<App> {
    let mut list = list.on_hover(|app: &mut App, on| {
        if !on {
            app.pointed.forget();
        }
    });
    if app.pointed.held {
        list = list.on_pointer_move_with(|app: &mut App, act, _| app.pointed.at(act.pointer()));
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_every_set_of_colours_it_can_be_drawn() {
        for set in &crate::palettes::ALL {
            for scheme in [weft::Scheme::Light, weft::Scheme::Dark] {
                let c = rest(&Tokens::painted(scheme, set));
                for part in [c.r, c.g, c.b] {
                    assert!((0.0..=1.0).contains(&part), "{} {scheme:?}: {c:?}", set.id);
                }
            }
        }
    }
}
