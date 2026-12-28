//! The context meter: weft's ring in the message box, filling as the model's context does, in the
//! tone of how full it is and named by the numbers.

use crate::app::App;
use crate::chat;
use crate::controls::{self, Tip};
use crate::tokens::*;
use weft::{Align, Cursor, Cx, El, Role, el, row};
use weft_kit::{ProgressCircle, Tone};

type V = El<App>;

/// The key of the meter.
pub const METER: &str = "meter";

/// From this share of the context the ring takes the colour of what needs the person.
pub const NEAR: f64 = 0.7;
/// And from this one that of what has gone wrong.
const FULL: f64 = 0.9;
/// How thick the ring is.
const RING: f32 = 2.5;

/// How full the model's context is, when the engine has said; none before. The share is in words
/// for whoever points at the ring or comes to it with the keyboard.
pub fn meter(app: &App, cx: &Cx, k: &Tokens) -> Option<V> {
    let agent = app.bot().is_some_and(crate::first_run::runs_agent);
    let full = chat::fullness_text(app.state.context?, agent);
    let tone = if full.part >= FULL {
        Tone::Danger
    } else if full.part >= NEAR {
        Tone::Warning
    } else {
        Tone::Success
    };
    let ring = controls::kit_cx(k.scheme, |kit| {
        ProgressCircle::new(format!("{METER}-ring"), "Context used")
            .value(Some(full.part.clamp(0.0, 1.0)))
            .size(ICON)
            .stroke(RING)
            .tone(tone)
            .build(kit)
    });
    Some(
        pressed_ring(k, ring)
            .key(METER)
            .role(Role::Image)
            .label(full.text.clone())
            .tip(full.text.clone())
            .children(controls::focus_words(cx, k, METER, &full.text)),
    )
}

/// What opens the context window before the engine has said how full it is: the ring with nothing
/// in it, which claims no share.
pub(crate) fn empty(k: &Tokens) -> V {
    let ring = el()
        .size(ICON, ICON)
        .radius(RADIUS_PILL)
        .border(RING, k.border_field);
    pressed_ring(k, ring)
}

fn pressed_ring(k: &Tokens, ring: V) -> V {
    row()
        .h(FIELD_H)
        .shrink(0.0)
        .pad_xy(SPACE_2, 0.0)
        .radius(RADIUS_PILL)
        .hover_fill(k.bg_hover)
        .cursor(Cursor::Pointer)
        .align(Align::Center)
        .focusable()
        .focus_ring(k.accent)
        .on_press(|app: &mut App| app.toggle(crate::app::Popover::Context))
        .child(ring)
}
