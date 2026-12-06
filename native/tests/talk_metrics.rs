//! What the conversation's extras draw is as big as the page says: the find bar, the context
//! meter, the button to the latest message, the paused banner and the ring round a hit, read from
//! the window as it lays out and draws and compared with `window/ui/src/style.css` and `Chat.tsx`.

#![cfg(feature = "gui")]

mod common;
mod support;

use common::{px, rule, words};
use native::app::{App, LOG, picture_now};
use native::bridge::Bridge;
use native::fixture::{Data, Fixture};
use native::talk::{self, FIND, FIND_INPUT, JUMP, METER};
use native::tokens::Tokens;
use native::window::{picture_ready, runtime, settle};
use native::zone::Zone;
use support::*;
use weft::{KeyEvent, Scheme};
use weft_gfx::Cmd;

const PAGE: (f32, f32) = (1568.0, 917.0);

/// `page_sized`, with a conversation long enough to be read further up.
fn long_page(size: (f32, f32)) -> World {
    let service = Fixture::start(Data::long(60));
    let bridge = Bridge::start(service.socket().to_path_buf());
    let app = App::new(bridge, Zone::Fixed(0), Some(picture_now()), Some("b1"));
    let mut rt = runtime(app, size, 1.0, true);
    settle(&mut rt, picture_ready);
    rt.finish_rows();
    World { rt, service }
}

/// `font: var(--size-ui)/var(--leading) ...` of `body`: size and line height.
fn body_font() -> (f32, f32) {
    let font = rule("body", "font");
    let first = words(&font)[0].clone();
    let (size, line) = first.split_once('/').expect("size/line");
    (px(size), px(line))
}

const SMALL_BUTTON: &str = "button.small, .setting .control:not(:has(> input:not([type=color], [type=checkbox]), > select)) > button";
const FIELD: &str =
    "input:not([type=checkbox], [type=radio], [type=file], [type=range]), select, textarea";

/// ⌘F, and `words` searched, answered.
fn find_open(w: &mut World, search: &str) {
    assert!(w.rt.key_down(&KeyEvent::new("f").cmd()));
    w.rt.finish_rows();
    type_into(w, FIND_INPUT, search);
    native::window::settle(&mut w.rt, |a| a.talk.find.hits.is_some() && a.state.idle());
    w.rt.finish_rows();
}

#[test]
fn the_find_bar_has_the_gap_the_padding_and_the_controls_of_the_stylesheet() {
    let mut w = page_sized(PAGE);
    find_open(&mut w, "plum");
    let gap = px(&rule(".actions, .tools, .find", "gap"));
    let pad_y = px(&words(&rule(".tools, .find", "padding"))[0]);
    let control = px(&rule("button", "min-height"));
    let bar = by_key(&mut w.rt, FIND);
    close(
        bar.h,
        control + 2.0 * pad_y,
        "the bar is a control high with the padding",
    );
    let (input, count, newer, older, done) = (
        by_key(&mut w.rt, FIND_INPUT),
        by_key(&mut w.rt, "find-count"),
        by_key(&mut w.rt, "find-newer"),
        by_key(&mut w.rt, "find-older"),
        by_key(&mut w.rt, "find-done"),
    );
    // `.find input {flex: 1}`: the box takes what the others leave, the gap between all of them.
    close(input.x, bar.x, "the box begins the bar");
    close(count.x - (input.x + input.w), gap, "the gap after the box");
    close(
        newer.x - (count.x + count.w),
        gap,
        "the gap after the count",
    );
    close(
        older.x - (newer.x + newer.w),
        gap,
        "the gap between the two buttons",
    );
    close(done.x - (older.x + older.w), gap, "the gap before Done");
    close(done.x + done.w, bar.x + bar.w, "Done ends the bar");
    // The box is a field: a control high; the buttons are too, and the arrows are square-ish.
    close(input.h, px(&rule(FIELD, "min-height")), "the box");
    for (b, what) in [(newer, "Newer"), (older, "Older"), (done, "Done")] {
        close(b.h, control, what);
        close(b.y + b.h / 2.0, bar.y + bar.h / 2.0, "centred in the bar");
    }
    close(
        input.y + input.h / 2.0,
        bar.y + bar.h / 2.0,
        "the box is centred",
    );
    // A button is its words, or its sign (16), with the padding of a button.
    let pad = px(&words(&rule("button", "padding"))[1]);
    close(newer.w, px("var(--icon)") + 2.0 * pad, "an arrow button");
    close(older.w, newer.w, "both arrows");
    let (size, line) = body_font();
    let done_text = by_text_under(&mut w.rt, "find-done", "Done");
    check_text(&mut w.rt, done_text, "Done", size, line, "Done");
    close(
        done.w - done_text.w,
        2.0 * pad,
        "Done is its word with the padding of a button",
    );
    check_text(&mut w.rt, count, "1 of 3", size, line, "the count");
    // The words typed are in the page's font, a padding in from the box's edge.
    let field_pad = px(&words(&rule(FIELD, "padding"))[1]);
    let typed: Vec<(f32, f32)> =
        w.rt.frame()
            .cmds
            .iter()
            .filter_map(|cmd| match cmd {
                Cmd::Text { origin, layout, .. }
                    if origin.x >= input.x
                        && origin.x <= input.x + input.w
                        && origin.y >= input.y
                        && origin.y <= input.y + input.h =>
                {
                    // Only the words typed (the log's rows, scrolled up under the bar, are in the list too).
                    (layout.glyphs.len() == "plum".len())
                        .then(|| layout.glyphs.first().map(|g| (origin.x, g.size)))
                        .flatten()
                }
                _ => None,
            })
            .collect();
    assert!(!typed.is_empty(), "the words typed are drawn");
    for (x, s) in typed {
        // A text field of weft keeps its words a little further in for the caret (every field of
        // the window has it): the padding of the page, and no more than that and 2 px.
        assert!(
            x - input.x >= field_pad - 0.01 && x - input.x <= field_pad + 2.01,
            "the box's padding: the words are {} in, the page says {field_pad}",
            x - input.x
        );
        close(s, size, "the words typed");
    }
}

#[test]
fn the_find_bar_sits_above_the_log_and_the_log_keeps_the_rest() {
    let mut w = page_sized(PAGE);
    let before = by_key(&mut w.rt, LOG);
    find_open(&mut w, "plum");
    let (bar, log) = (by_key(&mut w.rt, FIND), by_key(&mut w.rt, LOG));
    assert!(bar.y + bar.h <= log.y + 0.01, "the bar is above the log");
    close(log.h, before.h - bar.h, "the log gave up the bar's height");
    close(
        by_key(&mut w.rt, "box").x,
        bar.x,
        "the same column as the box",
    );
}

#[test]
fn the_ring_of_a_hit_is_the_outline_of_the_stylesheet() {
    let mut w = page_sized(PAGE);
    find_open(&mut w, "plum");
    let outline = words(&rule(".item.marked", "outline"));
    assert_eq!(outline[1], "solid");
    assert_eq!(outline[2], "var(--mark)");
    let k = Tokens::of(Scheme::Dark);
    let mark = by_key(&mut w.rt, "marked");
    let radius = px(&rule(".item.marked", "border-radius"));
    let width = px(&outline[0]);
    let found = w.rt.frame().cmds.iter().any(|cmd| match cmd {
        Cmd::Border {
            rect,
            widths,
            colors,
            radii,
            ..
        } => {
            (rect.x - mark.x).abs() < 0.5
                && (rect.y - mark.y).abs() < 0.5
                && (rect.w - mark.w).abs() < 0.5
                && (widths.top - width).abs() < 0.01
                && (widths.left - width).abs() < 0.01
                && colors.top == k.mark
                && (radii.tl - radius).abs() < 0.01
        }
        _ => false,
    });
    let borders: Vec<_> =
        w.rt.frame()
            .cmds
            .iter()
            .filter(|c| matches!(c, Cmd::Border { .. }))
            .map(|c| format!("{c:?}"))
            .collect();
    assert!(
        found,
        "{mark:?} {borders:#?} a {width}px border in --mark with radius {radius} is drawn on the item"
    );
    // The offset is -2px: the ring is inside the item, so it takes no room and moves nothing.
    assert_eq!(rule(".item.marked", "outline-offset"), "-2px");
}

#[test]
fn the_meter_is_a_control_high_with_the_padding_and_the_icon_of_the_stylesheet() {
    let mut w = page_sized(PAGE);
    let ring = by_key(&mut w.rt, METER);
    let pad = px(&words(&rule(".meter", "padding"))[1]);
    let icon = px(&rule(".meter svg", "width"));
    assert_eq!(px(&rule(".meter svg", "height")), icon);
    close(
        ring.h,
        px(&rule(".meter", "height")),
        "the meter is a control high",
    );
    close(
        ring.w,
        icon + 2.0 * pad,
        "the meter is the icon with its padding",
    );
    // The two drawings are the icon, in the middle.
    let drawn: Vec<_> =
        w.rt.frame()
            .cmds
            .iter()
            .filter_map(|cmd| match cmd {
                Cmd::Image { rect, .. }
                    if rect.x >= ring.x - 0.5
                        && rect.x + rect.w <= ring.x + ring.w + 0.5
                        && rect.y >= ring.y - 0.5
                        && rect.y + rect.h <= ring.y + ring.h + 0.5 =>
                {
                    Some(*rect)
                }
                _ => None,
            })
            .collect();
    assert_eq!(drawn.len(), 2, "a track and an arc");
    for r in drawn {
        close(r.w, icon, "the icon's width");
        close(r.h, icon, "the icon's height");
        // An icon is drawn on whole pixels: the middle may be off by half of one.
        assert!(
            (r.x + r.w / 2.0 - (ring.x + ring.w / 2.0)).abs() <= 0.5,
            "centred across: {r:?} in {ring:?}"
        );
        assert!(
            (r.y + r.h / 2.0 - (ring.y + ring.h / 2.0)).abs() <= 0.5,
            "centred down: {r:?} in {ring:?}"
        );
    }
}

#[test]
fn the_ring_is_drawn_as_the_page_draws_it() {
    let page = include_str!("../../window/ui/src/Chat.tsx");
    assert!(page.contains(&format!("viewBox=\"0 0 {b} {b}\"", b = talk::RING_BOX)));
    assert!(page.contains(&format!(
        "cx=\"{c}\" cy=\"{c}\" r=\"{r}\"",
        c = talk::RING_BOX / 2.0,
        r = talk::RING_RADIUS
    )));
    assert!(page.contains(&format!("part >= {} ?", talk::RING_NEAR)));
    assert_eq!(
        px(&rule(".meter svg", "stroke-width")),
        talk::RING_LINE,
        "the line"
    );
    // Quiet and near: the ink and the colour of what needs the person; the track.
    assert_eq!(rule(".meter", "color"), "var(--fg-muted)");
    assert_eq!(rule(".meter.near", "color"), "var(--warn)");
    assert_eq!(rule(".meter .track", "stroke"), "var(--border-strong)");
    assert_eq!(rule(".meter svg", "rotate"), "-90deg");
}

#[test]
fn the_meter_is_in_the_row_of_the_box_with_the_gap_of_the_stylesheet() {
    let mut w = page_sized(PAGE);
    let gap = px(&rule(".composer .end", "gap"));
    let (ring, chip, send) = (
        by_key(&mut w.rt, METER),
        by_key(&mut w.rt, "model-chip"),
        by_key(&mut w.rt, "send"),
    );
    close(chip.x - (ring.x + ring.w), gap, "the gap after the meter");
    close(send.x - (chip.x + chip.w), gap, "the gap after the model");
    close(
        ring.y + ring.h / 2.0,
        send.y + send.h / 2.0,
        "centred with the button",
    );
}

#[test]
fn the_banner_has_the_padding_the_gap_and_the_small_button_of_the_stylesheet() {
    let mut w = page_sized_with(PAGE, "b4");
    let pad = words(&rule(".banner", "padding"));
    let (pad_y, pad_x) = (px(&pad[0]), px(&pad[1]));
    let gap = px(&rule(".actions, .tools, .find", "gap"));
    let small = px(&rule(SMALL_BUTTON, "min-height"));
    let banner = by_key(&mut w.rt, "paused");
    let resume = by_key(&mut w.rt, "resume");
    let text = by_text(&mut w.rt, "Moss is paused.");
    close(
        banner.h,
        small + 2.0 * pad_y,
        "the banner is the small button with the padding",
    );
    close(text.x - banner.x, pad_x, "the banner's side padding");
    close(resume.h, small, "Resume is a small button");
    close(
        resume.x - (text.x + text.w),
        gap,
        "the gap between the words and Resume",
    );
    close(resume.y - banner.y, pad_y, "the banner's top padding");
    let resume_pad = px(&words(&rule(SMALL_BUTTON, "padding"))[1]);
    let (_, line) = body_font();
    let (size, _) = body_font();
    check_text(&mut w.rt, text, "Moss is paused.", size, line, "the words");
    let small_size = px(&rule(SMALL_BUTTON, "font-size"));
    let label = by_text_under(&mut w.rt, "resume", "Resume");
    close(label.x - resume.x, resume_pad, "Resume's padding");
    let sizes = font_sizes(&mut w.rt, label);
    assert!(
        !sizes.is_empty() && sizes.iter().all(|s| (s - small_size).abs() < 0.01),
        "Resume's font size is {sizes:?}, the stylesheet {small_size}"
    );
    // The banner is as wide as the column, and the box follows at a margin of the paragraph and
    // of the box.
    let boxed = by_key(&mut w.rt, "box");
    close(banner.x, boxed.x, "the same column as the box");
    close(banner.w, boxed.w, "as wide as the box");
    let margin = px(&words(&rule("p", "margin"))[0]);
    let top = px(&rule(".composer", "margin-top"));
    close(
        boxed.y - (banner.y + banner.h),
        margin + top,
        "the room between the banner and the box",
    );
}

#[test]
fn the_button_to_the_latest_message_is_round_a_control_wide_and_a_gap_above_the_foot() {
    let mut w = long_page(PAGE);
    assert!(w.rt.scroll_by(LOG, 0.0, -2000.0));
    w.rt.finish_rows();
    let (log, button, boxed) = (
        by_key(&mut w.rt, LOG),
        by_key(&mut w.rt, JUMP),
        by_key(&mut w.rt, "jump-box"),
    );
    close(
        boxed.h,
        px(&rule(".jump", "height")),
        "the box has no height",
    );
    let control = px(&rule("button.round", "width"));
    close(button.w, control, "round: a control wide");
    close(button.h, px(&rule("button", "min-height")), "and as high");
    assert_eq!(rule("button.round", "border-radius"), "50%");
    close(
        log.y + log.h - (button.y + button.h),
        px(&rule(".jump button", "bottom")),
        "the gap under the button",
    );
    assert_eq!(rule(".jump button", "left"), "50%");
    close(
        button.x + button.w / 2.0,
        log.x + log.w / 2.0,
        "in the middle",
    );
}

#[test]
fn the_find_bar_takes_the_size_of_the_stylesheet_in_a_narrow_window_too() {
    // The words and buttons stay a control high where the box has less room.
    let mut w = page_sized((560.0, 640.0));
    find_open(&mut w, "plum");
    let (bar, input) = (by_key(&mut w.rt, FIND), by_key(&mut w.rt, FIND_INPUT));
    let control = px(&rule("button", "min-height"));
    assert!(input.w > 0.0 && input.x >= bar.x);
    close(input.h, control, "the box");
}
