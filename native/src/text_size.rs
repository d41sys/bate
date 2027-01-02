//! How large the words of a conversation are: what is read there (replies, the person's messages,
//! code, tables, a room, an answer in Quick Ask) and what is written in the message box. Lists,
//! menus and settings keep their size.
//!
//! One choice for every window of the program, kept as `glass` keeps its own.

use crate::app::App;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use weft::{Act, Cx, El, Theme};

/// The sizes there are, in percent of the usual one.
pub const STEPS: [u32; 5] = [85, 100, 115, 130, 150];
const USUAL: usize = 1;

/// The place in [`STEPS`] of the one in use.
static CHOSEN: AtomicUsize = AtomicUsize::new(USUAL);

pub fn chosen() -> usize {
    CHOSEN.load(Ordering::Relaxed)
}

/// What it is kept as, and what Settings calls it.
pub fn name(at: usize) -> String {
    format!("{}%", STEPS[at])
}

/// Draws with the size of this `name` from now on; one that is not there changes nothing.
pub fn choose(name: &str) {
    if let Some(at) = (0..STEPS.len()).find(|&at| self::name(at) == name) {
        CHOSEN.store(at, Ordering::Relaxed);
    }
}

/// Uses the size at `at` of [`STEPS`] in every window, and keeps it.
pub fn set(app: &mut App, act: &mut Act, at: usize) {
    if at == chosen() || at >= STEPS.len() {
        return;
    }
    CHOSEN.store(at, Ordering::Relaxed);
    crate::window::repaint(app, act);
    crate::settings::keep_text_size(app, &name(at));
}

pub fn bigger(app: &mut App, act: &mut Act) {
    set(app, act, chosen() + 1);
}

pub fn smaller(app: &mut App, act: &mut Act) {
    if let Some(at) = chosen().checked_sub(1) {
        set(app, act, at);
    }
}

pub fn usual(app: &mut App, act: &mut Act) {
    set(app, act, USUAL);
}

/// `px`, a size or the height of a line of a conversation, as it is drawn now.
pub fn of(px: f32) -> f32 {
    px * STEPS[chosen()] as f32 / 100.0
}

/// `build` with the theme of what is read in a conversation: a reply's Markdown takes every size
/// from it.
pub fn read(cx: &Cx, build: impl FnOnce(&Cx) -> El<App>) -> El<App> {
    thread_local! {
        /// The window's theme, the size, and the theme made of the two: a window asks for it for
        /// each reply it draws.
        static MADE: RefCell<Option<(Theme, usize, Rc<Theme>)>> = const { RefCell::new(None) };
    }
    let at = chosen();
    if at == USUAL {
        return build(cx);
    }
    let theme = MADE.with_borrow_mut(|made| match made {
        Some((of, size, theme)) if *size == at && of == cx.theme() => Rc::clone(theme),
        _ => {
            let theme = Rc::new(scaled(cx.theme().clone()));
            *made = Some((cx.theme().clone(), at, Rc::clone(&theme)));
            theme
        }
    });
    cx.themed(&theme, build)
}

fn scaled(theme: Theme) -> Theme {
    let small = theme.text.xs;
    let mut theme = theme.with_text_scale(of(1.0));
    // The language over a block of code is no part of what is read.
    theme.text.xs = small;
    theme
}
