//! How much of the window lets the desktop through: none of it, the sidebar, or all of it. The
//! system blurs what is behind (`Material::Sidebar`); the window's own tones lie over that as a
//! tint, so that words are read on them whatever the desktop shows.

use crate::app::App;
use crate::tokens::Tokens;
use std::sync::atomic::{AtomicUsize, Ordering};
use weft::{BlendMode, Color, ColorExt, El, el};
use weft_platform::Material;

type V = El<App>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Glass {
    Off,
    Sidebar,
    Window,
}

/// How much of its own tone the sidebar keeps over the glass.
const SIDE: f32 = 0.55;
/// The same of the page and of what stands beside it: more is read there, and for longer.
const PAGE: f32 = 0.78;
/// How much darker the page's tint is by night: the glass is lighter than the page, and without
/// this what lies on the page (the message box, a block of code) would be lost in it.
const NIGHT: f32 = 0.4;

impl Glass {
    pub const ALL: [Glass; 3] = [Glass::Off, Glass::Sidebar, Glass::Window];

    /// What it is kept as, and what `--glass` takes.
    pub fn name(self) -> &'static str {
        match self {
            Glass::Off => "off",
            Glass::Sidebar => "sidebar",
            Glass::Window => "window",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Glass::Off => "Off",
            Glass::Sidebar => "Sidebar",
            Glass::Window => "Whole window",
        }
    }

    /// The colours of what is in the window's row, with the tones the glass is under let through.
    /// What floats over the row keeps the whole colours: the page is behind it, not the desktop.
    pub fn tint(self, k: &Tokens) -> Tokens {
        let mut k = k.clone();
        if self != Glass::Off {
            k.bg_side = k.bg_side.with_alpha(SIDE);
        }
        if self == Glass::Window {
            let tone = if k.scheme.is_dark() {
                k.bg.mix(Color::rgba8(0, 0, 0, 255), NIGHT)
            } else {
                k.bg
            };
            k.bg = tone.with_alpha(PAGE);
        }
        k
    }
}

/// The place in [`Glass::ALL`] of the one every window of the program is drawn with.
static CHOSEN: AtomicUsize = AtomicUsize::new(0);

pub fn chosen() -> Glass {
    Glass::ALL[CHOSEN.load(Ordering::Relaxed)]
}

/// Draws with the one of this `name` from now on; false when there is none.
pub fn choose(name: &str) -> bool {
    let at = Glass::ALL.iter().position(|glass| glass.name() == name);
    if let Some(at) = at {
        CHOSEN.store(at, Ordering::Relaxed);
    }
    at.is_some()
}

/// The whole of the window's row: glass, or the page's tone.
pub fn window(row: V, k: &Tokens) -> V {
    match chosen() {
        Glass::Window => row.material(Material::Sidebar),
        _ => row.fill(k.bg),
    }
}

/// The sidebar beside the page. In a window that is glass the glass is under it already.
pub fn side(bar: V) -> V {
    match chosen() {
        Glass::Sidebar => bar.material(Material::Sidebar),
        _ => bar,
    }
}

/// `ground` lets the desktop through.
pub fn seen_through(ground: Color) -> bool {
    ground.a < 1.0
}

/// `scrolls`, what is in it dissolving over its last or first `height` px. On glass there is no
/// tone to fade into, so the words themselves are taken out.
pub fn dissolve(scrolls: V, top: bool, height: f32) -> V {
    let gone = Color::rgba8(255, 255, 255, 255);
    let edge = el()
        .absolute()
        .left(0.0)
        .right(0.0)
        .h(height)
        .blend(BlendMode::DestinationOut)
        .linear_gradient(
            if top { 0.0 } else { 180.0 },
            [(0.0, gone.with_alpha(0.0)), (1.0, gone)],
        );
    // A hair under whole makes it a picture of its own: only its words are taken out, and not the
    // tint they lie on.
    scrolls
        .opacity(0.999)
        .child(if top { edge.top(0.0) } else { edge.bottom(0.0) })
}
