//! The buttons that more than one part of the window has: `button.small` (a fill), `button.ghost`
//! (none until pointed at) and the one-glyph button of a message's tray — built on `weft-kit`.

use crate::app::App;
use crate::icons::Glyph;
use crate::tokens::*;
use weft::motion::{Motion, Transition};
use weft::{Align, Color, Cursor, Cx, El, Role, Scheme, TextSize, rich, row, span, text};
use weft_kit::{Button, ButtonSize, ButtonVariant, IconButton};

type V = El<App>;

/// Runs `f` with a lightweight [`Cx`] carrying Bate's `weft` Zinc theme tuned for UI controls
/// (`SIZE_UI` / `LEADING`, instead of the larger chat-prose scale used by `weft-md`).
pub fn kit_cx<R>(scheme: Scheme, f: impl FnOnce(&Cx) -> R) -> R {
    kit_cx_sized(scheme, SIZE_UI, LEADING, f)
}

/// Runs `f` with a lightweight [`Cx`] whose small-control text scale matches `SIZE_SMALL`.
pub fn kit_cx_small<R>(scheme: Scheme, f: impl FnOnce(&Cx) -> R) -> R {
    kit_cx_sized(scheme, SIZE_SMALL, LEADING_SMALL, f)
}

pub fn kit_cx_sized<R>(scheme: Scheme, size: f32, line: f32, f: impl FnOnce(&Cx) -> R) -> R {
    let mut t = theme(scheme);
    let ui_text = TextSize { size, line };
    t.text.sm = ui_text;
    t.text.md = ui_text;
    let cx = Cx::new(&t, (0.0, 0.0), 1.0, false);
    f(&cx)
}

/// How something comes and goes where it is: the kit's fade of a popover. With reduced motion the
/// engine keeps a fade only and shortens it; nothing runs once it is there.
pub fn arrive() -> Transition {
    Transition::fade(Motion::ease(FAST))
}

/// How the card of a dialog comes in over its dim: the kit dialog's small rise.
pub fn rise() -> Transition {
    Transition::fade(Motion::ease(SLOW))
        .scale(0.97)
        .offset(0.0, 6.0)
}

/// How a pane comes in from the window's right edge.
pub fn slide() -> Transition {
    Transition::fade(Motion::ease(SLOW)).offset(24.0, 0.0)
}

/// [`kit_cx`] for a kit part that places itself against the window (a dialog and its scrim).
pub fn kit_cx_window<R>(scheme: Scheme, window: (f32, f32), f: impl FnOnce(&Cx) -> R) -> R {
    let mut t = theme(scheme);
    let ui_text = TextSize {
        size: SIZE_UI,
        line: LEADING,
    };
    t.text.sm = ui_text;
    t.text.md = ui_text;
    let cx = Cx::new(&t, window, 1.0, false);
    f(&cx)
}

/// `[data-tip]`: a hint that wraps at `--tip-w` and is shown on a disabled control too, which is
/// where a person most wants to be told why it is.
pub trait Tip {
    fn tip(self, words: impl Into<String>) -> Self;
}

impl Tip for V {
    fn tip(self, words: impl Into<String>) -> Self {
        self.tooltip(words).tooltip_max_width(TIP_W)
    }
}

/// A line of the UI's size, in the colour of the words.
pub fn words(s: impl Into<String>, size: f32, line: f32, ink: Color) -> V {
    text(s.into()).font_size(size).line_height(line).color(ink)
}

/// Words in the monospace font.
pub fn mono(words: &str, size: f32, line: f32, ink: Color) -> V {
    rich([span(words.to_owned()).mono()])
        .font_size(size)
        .line_height(line)
        .color(ink)
}

/// What every button is: a role, a place for the focus ring and a hand. A button that is
/// `disabled` is dimmed, and does not answer a press.
pub fn button(k: &Tokens, key: String, label: &str, disabled: bool) -> V {
    let b = row()
        .key(key)
        .role(Role::Button)
        .label(label)
        .shrink(0.0)
        .radius(RADIUS_M)
        .animate(Motion::ease(FAST))
        .cursor(Cursor::Pointer)
        .focusable()
        .focus_ring(k.accent)
        .align(Align::Center);
    if disabled {
        b.disabled(true).opacity(0.45).cursor(Cursor::Default)
    } else {
        b.pressed_scale(0.98)
    }
}

/// `button.small`: a line of words on a fill, built on [`weft_kit::Button`].
pub fn small(k: &Tokens, key: String, label: &str, words: &str, disabled: bool) -> V {
    kit_cx_small(k.scheme, |cx| {
        Button::new(key, words)
            .variant(ButtonVariant::Secondary)
            .size(ButtonSize::Small)
            .disabled(disabled)
            .build(cx)
    })
    .label(label)
    .h(CONTROL_H_SMALL)
    .pad_xy(SPACE_2, 0.0)
    .radius(RADIUS_M)
    .fill(k.fill())
    .hover_fill(if disabled { k.fill() } else { k.fill_hover() })
}

/// `button.ghost.small`: a line of quiet words, a fill only while pointed at, built on [`weft_kit::Button`].
pub fn ghost(k: &Tokens, key: String, label: &str, words: &str, disabled: bool) -> V {
    kit_cx_small(k.scheme, |cx| {
        Button::new(key, words)
            .variant(ButtonVariant::Ghost)
            .size(ButtonSize::Small)
            .disabled(disabled)
            .build(cx)
    })
    .label(label)
    .h(CONTROL_H_SMALL)
    .pad_xy(SPACE_2, 0.0)
    .radius(RADIUS_M)
    .hover_fill(if disabled {
        Color::TRANSPARENT
    } else {
        k.bg_hover
    })
}

/// `.item .actions button`: one sign, a control wide, quiet until pointed at. Its tooltip is its
/// label (`data-tip`); a caller whose tip says more sets its own.
pub fn tool(k: &Tokens, key: String, label: &str, glyph: Glyph, disabled: bool) -> V {
    let b = kit_cx_small(k.scheme, |cx| {
        IconButton::new(key, label, glyph.drawn())
            .size(ButtonSize::Compact)
            .disabled(disabled)
            .build(cx)
    })
    .tip(label)
    .size(CONTROL_H_SMALL, CONTROL_H_SMALL)
    .radius(RADIUS_M);
    if disabled {
        b
    } else {
        b.hover_fill(k.bg_hover)
    }
}

/// A working mark, lit by steps: `turn` is its place in a row of marks that light one after
/// another. It asks the runtime for the step (`Cx::phased`), so a window with a bot at work
/// draws under three frames a second rather than one at every refresh of the screen, and none
/// while the mark is out of sight or the window hidden. With reduced motion it holds the middle.
pub fn beat(cx: &Cx, mark: V, turn: u64) -> V {
    if cx.reduced_motion() {
        return mark.opacity(0.65);
    }
    let ask = cx.phased(BEAT / STEPS.len() as f32);
    let step = (ask.step + STEPS.len() as u64 - turn) % STEPS.len() as u64;
    mark.opacity(STEPS[step as usize]).phased(ask)
}

/// What a working mark is drawn with over one [`BEAT`]: out and back.
const STEPS: [f32; 4] = [1.0, 0.65, 0.3, 0.65];
