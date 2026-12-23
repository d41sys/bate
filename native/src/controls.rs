//! The buttons that more than one part of the window has: `button.small` (a fill), `button.ghost`
//! (none until pointed at) and the one-glyph button of a message's tray — built on `weft-kit`.

use crate::app::App;
use crate::icons::{Glyph, sign};
use crate::tokens::*;
use weft::motion::Motion;
use weft::{Align, Color, Cursor, Cx, El, Role, Scheme, TextSize, rich, row, span, text};
use weft_kit::{Button, ButtonSize, ButtonVariant};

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

/// Runs `f` with the [`Cx`] of a box with words in it (a select): the kit draws those one px
/// smaller than its small text, and here they are `SIZE_UI` as everywhere.
pub fn kit_cx_field<R>(scheme: Scheme, f: impl FnOnce(&Cx) -> R) -> R {
    kit_cx_sized(scheme, SIZE_UI + 1.0, LEADING, f)
}

fn kit_cx_sized<R>(scheme: Scheme, size: f32, line: f32, f: impl FnOnce(&Cx) -> R) -> R {
    let mut t = theme(scheme);
    let ui_text = TextSize { size, line };
    t.text.sm = ui_text;
    t.text.md = ui_text;
    let cx = Cx::new(&t, (0.0, 0.0), 1.0, false);
    f(&cx)
}

/// `.badge`: one word in its tone, `pad` in from its edges, powered by [`weft_kit::Tag`].
pub fn badge(scheme: Scheme, word: &str, tone: weft_kit::Tone, pad: f32) -> V {
    kit_cx(scheme, |cx| weft_kit::Tag::new(word).tone(tone).build(cx))
        .h(BADGE_H)
        .pad_xy(pad, 0.0)
        .radius(RADIUS_S)
}

/// The height of a badge: a small line and its edge, so that it does not make its row taller.
const BADGE_H: f32 = 17.0;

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
    let b = button(k, key, label, disabled)
        .tip(label)
        .size(CONTROL_H_SMALL, CONTROL_H_SMALL)
        .center()
        .child(sign(glyph, ICON, k.fg_muted));
    if disabled {
        b
    } else {
        b.hover_fill(k.bg_hover)
    }
}
