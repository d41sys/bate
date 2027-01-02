//! The buttons that more than one part of the window has: `button.small` (a fill), `button.ghost`
//! (none until pointed at) and the one-glyph button of a message's tray — built on `weft-kit`.

use crate::app::App;
use crate::dots::{self, Dotted};
use crate::icons::Glyph;
use crate::tokens::*;
use std::rc::Rc;
use weft::motion::{Motion, Transition};
use weft::{
    Act, Align, Color, ColorExt, Cursor, Cx, El, Placement, Point, Role, Scheme, Side, TextSize,
    overlay, rich, row, span, text,
};
use weft_kit::{Button, ButtonSize, ButtonVariant, IconButton, Tone as KitTone};

type V = El<App>;

/// Runs `f` with a lightweight [`Cx`] carrying Bate's `weft` theme tuned for UI controls
/// (`SIZE_UI` / `LEADING`, instead of the larger chat-prose scale used by `weft-md`).
pub fn kit_cx<R>(scheme: Scheme, f: impl FnOnce(&Cx) -> R) -> R {
    kit_cx_sized(scheme, SIZE_UI, LEADING, f)
}

/// Runs `f` with a lightweight [`Cx`] whose small-control text scale matches `SIZE_SMALL`.
pub fn kit_cx_small<R>(scheme: Scheme, f: impl FnOnce(&Cx) -> R) -> R {
    kit_cx_sized(scheme, SIZE_SMALL, LEADING_SMALL, f)
}

pub fn kit_cx_sized<R>(scheme: Scheme, size: f32, line: f32, f: impl FnOnce(&Cx) -> R) -> R {
    kit_cx_of(theme(scheme), size, line, f)
}

/// [`kit_cx_sized`] for a main button: the kit fills one with the accent, which here is the amber
/// of what is the person's move and nowhere else.
pub fn kit_cx_lit<R>(k: &Tokens, size: f32, line: f32, f: impl FnOnce(&Cx) -> R) -> R {
    let mut t = theme(k.scheme);
    t.colors.accent = k.lit;
    t.colors.accent_hover = k.lit.mix(k.on_lit, 0.08);
    t.colors.on_accent = k.on_lit;
    kit_cx_of(t, size, line, f)
}

/// A field of the kit's own (a date): the fill of the app's fields, and no line. It is built with
/// the window's own context, for the kit asks it which part has the focus: that one is lit, and
/// shows what is typed in it.
pub fn kit_field(cx: &Cx, f: impl FnOnce(&Cx) -> V) -> V {
    let mut t = theme(cx.scheme());
    t.colors.raised = Tokens::of(cx.scheme()).bg_field;
    t.colors.line_strong = Color::TRANSPARENT;
    t.colors.text_faint = Color::TRANSPARENT;
    let ui_text = TextSize {
        size: SIZE_UI,
        line: LEADING,
    };
    t.text.sm = ui_text;
    t.text.md = ui_text;
    cx.themed(&Rc::new(t), f)
}

/// [`kit_cx`] for a checkbox: its edge is the one of the ticks in a list (`sheet::checkbox`), to be
/// seen while nothing is in it.
pub fn kit_cx_check<R>(k: &Tokens, f: impl FnOnce(&Cx) -> R) -> R {
    let mut t = theme(k.scheme);
    t.colors.line_strong = k.border_field;
    kit_cx_of(t, SIZE_UI, LEADING, f)
}

/// [`kit_cx`] for a kit part that stands on `ground` and fills itself with it.
pub fn kit_cx_on<R>(scheme: Scheme, ground: Color, f: impl FnOnce(&Cx) -> R) -> R {
    let mut t = theme(scheme);
    t.colors.raised = ground;
    kit_cx_of(t, SIZE_UI, LEADING, f)
}

fn kit_cx_of<R>(mut t: weft::Theme, size: f32, line: f32, f: impl FnOnce(&Cx) -> R) -> R {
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

/// How everything that opens and shuts gets to its height, and moves what is below it: the kit's
/// own spring for that, which never goes past its end. A fold in a fold sets the outer one a new
/// height at each frame, and a spring takes that on without starting again.
pub fn unfold() -> Motion {
    Motion::spring_bouncy(UNFOLD, 0.0)
}

/// How a mark goes from one item of a list to the next.
pub fn slip() -> Motion {
    Motion::spring_bouncy(SLOW, 0.0)
}

/// `line` with this fill, or with none. A fill that goes fades in its own colour; towards
/// `Color::TRANSPARENT`, which is black, it would darken on its way out.
pub fn filled(line: V, fill: Option<Color>) -> V {
    match fill {
        Some(fill) => line.fill(fill),
        None => line,
    }
}

/// The fill under the chosen one of a list, put in that one before its words: it slides there from
/// the one chosen before. `list` names the list, `item` the one.
pub fn chosen(k: &Tokens, list: &str, item: &str) -> V {
    let mark = format!("chosen-{list}");
    sliding(format!("{list}:{item}:chosen"), mark, k.bg_current)
}

/// A fill for the whole of the item it is put in, before its words; it slides there from the item
/// that had the same `mark` before. The pointer goes through it: on its way it lies on other items.
pub fn sliding(key: String, mark: String, fill: Color) -> V {
    weft::el()
        .key(key)
        .ignore_pointer()
        .absolute()
        .left(0.0)
        .right(0.0)
        .top(0.0)
        .bottom(0.0)
        .radius(RADIUS_M)
        .fill(fill)
        .shared(mark)
        .animate(slip())
}

/// Tells a pointer that moves from one that rests where a list came up, or scrolled, under it: in a
/// list whose line is chosen with the keys too, only the first chooses the line it is on.
#[derive(Default)]
pub struct Moves(Option<Point>);

impl Moves {
    /// Asked in a line's `on_pointer_move_with`. The first answer since the list came up is no: a
    /// pointer that rests there is told of the line as well.
    pub fn moved(&mut self, act: &Act) -> bool {
        let now = act.pointer();
        let was = std::mem::replace(&mut self.0, now);
        was.is_some() && was != now
    }
}

/// The arrow before the words of what opens and shuts: it turns down as it opens.
pub fn chevron(open: bool, color: Color) -> V {
    crate::icons::sign(Glyph::ChevronRight, SIZE_SMALL, color)
        .shrink(0.0)
        .rotate(if open { 90.0 } else { 0.0 })
        .animate(unfold())
}

/// What the person opens and shuts: `head` is always there and is the control (`<key>/summary`),
/// `body` (`<key>/body`) is built only while it is `open`. As `weft::disclosure_with`, with the
/// one motion of everything that folds: the height eases both ways, and the body fades as it goes.
pub fn fold(
    key: impl Into<String>,
    head: V,
    open: bool,
    toggle: impl Fn(&mut App, bool) + 'static,
    body: impl FnOnce() -> V,
) -> V {
    fold_beside(key, head, |head| head, open, toggle, body)
}

/// [`fold`] whose control is one part of its line: `line` puts `head` among what has a press of
/// its own.
pub fn fold_beside(
    key: impl Into<String>,
    head: V,
    line: impl FnOnce(V) -> V,
    open: bool,
    toggle: impl Fn(&mut App, bool) + 'static,
    body: impl FnOnce() -> V,
) -> V {
    let key = key.into();
    let head = head
        .key(format!("{key}/summary"))
        .role(Role::Summary)
        .focusable()
        .expanded(open)
        .on_press(move |app: &mut App| toggle(app, !open));
    let body = open.then(|| {
        weft::el()
            .key(format!("{key}/body"))
            .enter(arrive())
            .exit(arrive())
            .child(body())
    });
    weft::col()
        .key(key)
        .role(Role::Disclosure)
        .ease_height(unfold())
        .child(line(head))
        .children(body)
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
    // A dialog's title.
    t.text.lg = TextSize {
        size: SIZE_TITLE,
        line: LEADING,
    };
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

/// What a tooltip says, shown over the element `key` while the keyboard is on it: weft's own
/// tooltips answer the pointer alone.
pub fn focus_words(cx: &Cx, k: &Tokens, key: &str, said: &str) -> Option<V> {
    (cx.focus_within(key) && cx.focus_visible()).then(|| {
        overlay()
            .anchor(key)
            .placement(Placement::default().side(Side::Top).gap(SPACE_1))
            .passive()
            .max_w(TIP_W)
            .pad_xy(SPACE_2, SPACE_1)
            .radius(RADIUS_M)
            .fill(k.bg_raised)
            .border(1.0, k.border)
            .child(words(said, SIZE_SMALL, LEADING_SMALL, k.fg))
    })
}

/// A line of the UI's size, in the colour of the words.
pub fn words<T: 'static>(s: impl Into<String>, size: f32, line: f32, ink: Color) -> El<T> {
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

/// The kinds of button there are. Every button of words is one of these, in one of two heights
/// (`FIELD_H`, or `CONTROL_H_SMALL` for one in a row or a bar), rounded `RADIUS_M`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The quiet fill: what most buttons are.
    Fill,
    /// The one thing a form or a card is for.
    Primary,
    /// Refuses or starts to remove: words in the colour of danger.
    Danger,
    /// Takes something away for good: on the colour of danger.
    Destroy,
    /// Words only, a fill while pointed at.
    Ghost,
}

/// A button of words: [`weft_kit::Button`] in the window's two heights. `enabled` false dims it and
/// takes its press away.
pub fn action<T: 'static>(
    k: &Tokens,
    key: impl Into<String>,
    words_of: &str,
    kind: Kind,
    small: bool,
    enabled: bool,
) -> El<T> {
    // A button that cannot be pressed yet is not faded, which leaves its words hard to read: it
    // keeps its fill, and its words are quiet.
    let waits = !enabled && matches!(kind, Kind::Primary | Kind::Destroy | Kind::Fill);
    let (variant, danger) = match kind {
        _ if waits => (ButtonVariant::Secondary, false),
        Kind::Fill => (ButtonVariant::Secondary, false),
        Kind::Primary => (ButtonVariant::Primary, false),
        Kind::Danger => (ButtonVariant::Ghost, true),
        Kind::Destroy => (ButtonVariant::Primary, true),
        Kind::Ghost => (ButtonVariant::Ghost, false),
    };
    let (height, pad) = if small {
        (CONTROL_H_SMALL, SPACE_2)
    } else {
        (FIELD_H, SPACE_3)
    };
    let build = |cx: &Cx| {
        let b = Button::new(key.into(), words_of)
            .variant(variant)
            .size(if small {
                ButtonSize::Small
            } else {
                ButtonSize::Medium
            })
            .danger(danger)
            .disabled(!enabled);
        if waits {
            b.tone(KitTone::Neutral).build(cx)
        } else {
            b.build(cx)
        }
    };
    let (size, line) = if small {
        (SIZE_SMALL, LEADING_SMALL)
    } else {
        (SIZE_UI, LEADING)
    };
    let b = if kind == Kind::Primary {
        kit_cx_lit(k, size, line, build)
    } else {
        kit_cx_sized(k.scheme, size, line, build)
    }
    .h(height)
    .pad_xy(pad, 0.0)
    .radius(RADIUS_M);
    if waits {
        return b
            .fill(k.tile_fill())
            .hover_fill(k.tile_fill())
            .color(k.fg_muted)
            .opacity(1.0);
    }
    if variant != ButtonVariant::Secondary {
        return b;
    }
    b.fill(k.tile_fill()).hover_fill(if enabled {
        k.tile_fill_hover()
    } else {
        k.tile_fill()
    })
}

/// A button whose press is being answered: [`weft_kit::Button`] loading, its spinner before its
/// words, taking no press.
pub fn busy(k: &Tokens, key: impl Into<String>, words_of: &str, small: bool) -> V {
    let height = if small { CONTROL_H_SMALL } else { FIELD_H };
    let build = |cx: &Cx| {
        Button::new(key.into(), words_of)
            .variant(ButtonVariant::Secondary)
            .loading(true)
            .build(cx)
    };
    let b = if small {
        kit_cx_small(k.scheme, build)
    } else {
        kit_cx(k.scheme, build)
    };
    b.h(height)
        .pad_xy(if small { SPACE_2 } else { SPACE_3 }, 0.0)
        .radius(RADIUS_M)
        .fill(k.tile_fill())
}

/// A small button of words on the quiet fill, whose name for a screen reader is `label`.
pub fn small(k: &Tokens, key: String, label: &str, words: &str, disabled: bool) -> V {
    action(k, key, words, Kind::Fill, true, !disabled).label(label)
}

/// A small button of words with no fill until it is pointed at.
pub fn ghost(k: &Tokens, key: String, label: &str, words: &str, disabled: bool) -> V {
    action(k, key, words, Kind::Ghost, true, !disabled).label(label)
}

/// A button of one sign: [`weft_kit::IconButton`], square, as high as a button of words, quiet
/// until pointed at. Its tooltip is its label; a caller whose tip says more sets its own.
pub fn icon(
    k: &Tokens,
    key: impl Into<String>,
    label: &str,
    glyph: impl Into<weft::Icon>,
    small: bool,
    disabled: bool,
) -> V {
    icon_of(k, key, label, glyph, Kind::Ghost, small, disabled)
}

/// [`icon`] of another [`Kind`]: the composer's send is the main one, its stop a filled one.
pub fn icon_of(
    k: &Tokens,
    key: impl Into<String>,
    label: &str,
    glyph: impl Into<weft::Icon>,
    kind: Kind,
    small: bool,
    disabled: bool,
) -> V {
    // As with a button of words: a main button that cannot be pressed yet is the quiet fill.
    let (variant, tone) = match kind {
        Kind::Primary | Kind::Destroy if disabled => (ButtonVariant::Secondary, KitTone::Neutral),
        Kind::Fill => (ButtonVariant::Secondary, KitTone::Neutral),
        Kind::Primary => (ButtonVariant::Primary, KitTone::Accent),
        Kind::Danger => (ButtonVariant::Secondary, KitTone::Danger),
        Kind::Destroy => (ButtonVariant::Primary, KitTone::Danger),
        Kind::Ghost => (ButtonVariant::Ghost, KitTone::Neutral),
    };
    let side = if small { CONTROL_H_SMALL } else { FIELD_H };
    let build = |cx: &Cx| {
        IconButton::new(key.into(), label, glyph.into())
            .size(ButtonSize::Compact)
            .variant(variant)
            .tone(tone)
            .danger(kind == Kind::Destroy && !disabled)
            .disabled(disabled)
            .build(cx)
    };
    let b = if kind == Kind::Primary {
        kit_cx_lit(k, SIZE_SMALL, LEADING_SMALL, build)
    } else {
        kit_cx_small(k.scheme, build)
    }
    .tip(label)
    .size(side, side)
    .radius(RADIUS_M);
    // The same for a main button of one sign.
    if disabled && matches!(kind, Kind::Primary | Kind::Destroy) {
        return b.fill(k.tile_fill()).opacity(1.0);
    }
    match variant {
        ButtonVariant::Ghost if !disabled => b.hover_fill(k.bg_hover),
        _ => b,
    }
}

/// The cross that shuts a pane, a panel or a bar.
pub fn close(k: &Tokens, key: impl Into<String>, label: &str) -> V {
    icon(k, key, label, Glyph::X, false, false)
}

/// One action of a message: [`icon`], small.
pub fn tool(k: &Tokens, key: String, label: &str, glyph: Glyph, disabled: bool) -> V {
    icon(k, key, label, glyph, true, disabled)
}

/// A few views of one thing, one of them shown: [`weft_kit::Segmented`] on a fill that is seen on
/// a sheet and on the window's ground, with no line round it or round the chosen one.
pub fn segments(k: &Tokens, of: weft_kit::Segmented<App>) -> V {
    segments_of(k, of, SPACE_3)
}

/// The same where there is little room: each is as wide as its words, with less air beside them.
pub fn snug_segments(k: &Tokens, of: weft_kit::Segmented<App>) -> V {
    segments_of(k, of.equal(false), SPACE_2)
}

fn segments_of(k: &Tokens, of: weft_kit::Segmented<App>, air: f32) -> V {
    let mut t = theme(k.scheme);
    t.spacing.s3 = air;
    // Not `k`, whose fills are other ones on the ground.
    let of_sheet = Tokens::of(k.scheme);
    if k.scheme.is_dark() {
        t.colors.sunken = of_sheet.bg_soft;
        t.colors.overlay = of_sheet.bg_soft_3;
    } else {
        t.colors.sunken = of_sheet.bg_soft_2;
    }
    t.colors.line = Color::TRANSPARENT;
    t.colors.line_strong = Color::TRANSPARENT;
    kit_cx_of(t, SIZE_SMALL, LEADING_SMALL, |cx| {
        of.size(ButtonSize::Small).build(cx)
    })
    // The kit leaves out a line that is not seen, and with it the px that makes this 32 px high.
    .border(1.0, Color::TRANSPARENT)
}

/// A state said in a word or two on its own tint: [`weft_kit::Tag`].
pub fn tag(k: &Tokens, words_of: &str, tone: KitTone) -> V {
    kit_cx_small(k.scheme, |cx| {
        weft_kit::Tag::new(words_of).tone(tone).build(cx)
    })
    .h(LEADING)
    .border(0.0, Color::TRANSPARENT)
    .shrink(0.0)
}

/// How a row stands, at its end, in words alone: amber when it needs the person, else quiet.
pub fn stands(k: &Tokens, says: &str, needs: bool) -> V {
    words(
        says,
        SIZE_SMALL,
        LEADING,
        if needs { k.warn } else { k.fg_muted },
    )
    .weight(if needs { WEIGHT_STRONG } else { 400 })
    .shrink(0.0)
}

/// The one look of a line that says something about the screen and offers what to do about it:
/// quiet, or washed with the colour of what needs the person. The caller gives it its key, role
/// and name, and puts its buttons after the words.
pub fn banner(k: &Tokens, words_of: &str, warns: bool) -> V {
    let (fill, ink) = if warns {
        (k.warn_soft, k.warn)
    } else {
        (k.bg_soft, k.fg)
    };
    row()
        .gap(SPACE_2)
        .align(Align::Center)
        .pad(SPACE_3)
        .radius(RADIUS_M)
        .fill(fill)
        .child(words(words_of, SIZE_UI, LEADING, ink).w(0.0).grow(1.0))
}

/// The one look of a page with nothing in it: a sign in dots, what is so, and under it (`child`)
/// what can be done about it.
pub fn empty(k: &Tokens, key: &str, sign: Dotted, says: &str) -> V {
    weft::col()
        .key(key.to_owned())
        .role(Role::Group)
        .label(says)
        .shrink(0.0)
        .align(Align::Center)
        .gap(SPACE_3)
        .pad(SPACE_5)
        .child(dots::sign(k, sign))
        .child(words(says, SIZE_UI, LEADING, k.fg_muted))
}

/// A working mark, lit by steps: `turn` is its place in a row of marks that light one after
/// another. It asks the runtime for the step (`Cx::phased`), so a window with a bot at work
/// draws under three frames a second rather than one at every refresh of the screen, and none
/// while the mark is scrolled out of sight. A hidden window is not drawn, but weft still wakes it
/// for each step. With reduced motion it holds the middle.
pub fn beat<T: 'static>(cx: &Cx, mark: El<T>, turn: u64) -> El<T> {
    if cx.reduced_motion() {
        return mark.opacity(0.65);
    }
    let ask = cx.phased(BEAT / STEPS.len() as f32);
    let step = (ask.step + STEPS.len() as u64 - turn) % STEPS.len() as u64;
    mark.opacity(STEPS[step as usize]).phased(ask)
}

/// What a working mark is drawn with over one [`BEAT`]: out and back.
const STEPS: [f32; 4] = [1.0, 0.65, 0.3, 0.65];
