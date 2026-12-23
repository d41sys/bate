//! The context meter (`.meter` of `Chat.tsx`): a ring in the message box that fills as the model's
//! context does, in the quiet colour and in `--warn` from 70 %, named by the numbers.
//!
//! The ring is drawn as two icons one over the other, because an icon has one tint: the track
//! (`--border-strong`) and the arc, which is generated, one drawing for each percent step and kept.
//! The arc starts at the top and goes clockwise, as the page's circle does with its rotation.

use crate::app::App;
use crate::chat;
use crate::controls::Tip;
use crate::tokens::*;
use std::f32::consts::TAU;
use std::sync::OnceLock;
use weft::{Align, Cursor, El, Icon, Role, el, icon, row};

type V = El<App>;

/// The key of the meter.
pub const METER: &str = "meter";

/// From this share of the context the ring takes the colour of what needs the person.
pub const NEAR: f64 = 0.7;

/// The page draws the ring in a 16 by 16 box, a circle of radius 6 with a line 2.5 wide.
pub const BOX: f32 = 16.0;
pub const RADIUS: f32 = 6.0;
pub const LINE: f32 = 2.5;

fn svg(body: &str) -> String {
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {BOX} {BOX}\" fill=\"none\" \
         stroke=\"#000\" stroke-width=\"{LINE}\" stroke-linecap=\"round\">{body}</svg>"
    )
}

fn track() -> Icon {
    static TRACK: OnceLock<Icon> = OnceLock::new();
    TRACK
        .get_or_init(|| {
            Icon::from_svg(
                "meter-track",
                &svg(&format!("<circle cx=\"8\" cy=\"8\" r=\"{RADIUS}\"/>")),
            )
            .expect("the ring is valid SVG")
        })
        .clone()
}

/// The drawing of the arc that is `percent` of the ring: made the first time it is asked for.
fn arc(percent: usize) -> Icon {
    static ARCS: [OnceLock<Icon>; 101] = [const { OnceLock::new() }; 101];
    let percent = percent.min(100);
    ARCS[percent]
        .get_or_init(|| {
            let c = BOX / 2.0;
            let body = match percent {
                // A line of no length with round ends: the dot the page's dash is.
                0 => format!("<path d=\"M{c} {}h.01\"/>", c - RADIUS),
                100 => format!("<circle cx=\"{c}\" cy=\"{c}\" r=\"{RADIUS}\"/>"),
                n => {
                    let turn = TAU * n as f32 / 100.0;
                    format!(
                        "<path d=\"M{c} {} A{RADIUS} {RADIUS} 0 {} 1 {:.3} {:.3}\"/>",
                        c - RADIUS,
                        u8::from(n > 50),
                        c + RADIUS * turn.sin(),
                        c - RADIUS * turn.cos(),
                    )
                }
            };
            Icon::from_svg(&format!("meter-{percent}"), &svg(&body)).expect("the arc is valid SVG")
        })
        .clone()
}

/// `.meter`: how full the model's context is, when the engine has said; none before.
pub fn meter(app: &App, k: &Tokens) -> Option<V> {
    let full = chat::fullness_text(app.state.context?);
    let ink = if full.part >= NEAR {
        k.warn
    } else {
        k.fg_muted
    };
    let percent = (full.part * 100.0).round() as usize;
    let ring = el()
        .size(ICON, ICON)
        .child(
            icon(track())
                .size(ICON)
                .color(k.border_strong)
                .el()
                .absolute()
                .left(0.0)
                .top(0.0),
        )
        .child(
            icon(arc(percent))
                .size(ICON)
                .color(ink)
                .el()
                .absolute()
                .left(0.0)
                .top(0.0),
        );
    Some(
        pressed_ring(k, ring)
            .key(METER)
            .role(Role::Image)
            .label(full.text.clone())
            .tip(full.text),
    )
}

/// The ring with nothing in it yet: what opens the context window before the engine has said how
/// full it is.
pub(crate) fn empty(k: &Tokens) -> V {
    let ring = el()
        .size(ICON, ICON)
        .child(icon(track()).size(ICON).color(k.border_strong).el());
    pressed_ring(k, ring)
}

fn pressed_ring(k: &Tokens, ring: V) -> V {
    row()
        .h(CONTROL_H)
        .shrink(0.0)
        .pad_xy(SPACE_1, 0.0)
        .radius(RADIUS_M)
        .hover_fill(k.bg_hover)
        .cursor(Cursor::Pointer)
        .align(Align::Center)
        .focusable()
        .focus_ring(k.accent)
        .on_press(|app: &mut App| app.toggle(crate::app::Popover::Context))
        .child(ring)
}
