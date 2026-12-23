//! What the later turns and the page of an empty conversation draw is as big as the stylesheet
//! says: the rules of `.queue`, `.chat.fresh`, `.items > .empty` and `.prompts`, with the tokens
//! put in, are compared with the window as it lays out.

#![cfg(feature = "gui")]

mod common;
mod support;

use common::{px, rule, words};
use native::app::COMPOSER;
use native::window::settle;
use support::*;

const PAGE: (f32, f32) = (1568.0, 917.0);

/// The size and line height `body` sets, which every element inherits.
fn body_font() -> (f32, f32) {
    let font = rule("body", "font");
    let first = words(&font)[0].clone();
    let (size, line) = first.split_once('/').expect("size/line");
    (px(size), px(line))
}

/// The window at `size` with the plum conversation of `b1` open: two later turns wait in it.
fn plums(size: (f32, f32)) -> World {
    let mut w = page_sized_with(size, "b1");
    // A narrow window's drawer lists no conversations: the header's chip does.
    if size.0 < native::tokens::DRAWER_W {
        press(&mut w, "conversation-chip");
        press(&mut w, "talk-pick-c-b1-plums");
    } else {
        press(&mut w, "talk-c-b1-plums");
    }
    settle(&mut w.rt, |a| {
        a.state.loaded && native::later::listed(a).len() == 2 && a.state.idle()
    });
    w.rt.finish_rows();
    w
}

/// The window at `size` with an empty conversation open (Wren, who is not at work).
fn fresh(size: (f32, f32)) -> World {
    let mut w = page_sized_with(size, "b1");
    w.service.change(|d| {
        d.transcripts.insert("b5".into(), Vec::new());
    });
    press(&mut w, "bot-b5");
    settle(&mut w.rt, |a| {
        a.state.loaded && a.state.idle() && native::starters::fresh(a)
    });
    w.rt.finish_rows();
    w
}

/// The first descendant of `key` that is an icon: it has no label and is drawn from a sign.
fn icon_in(w: &mut World, key: &str) -> Bounds {
    let tree = w.rt.tree();
    let chip = find(&tree, &|n| n["key"] == key).expect("the element");
    let icon = chip["children"]
        .as_array()
        .and_then(|c| c.iter().find(|n| n["decorative"] == true))
        .expect("a sign");
    bounds_of(icon)
}

fn node_bounds(w: &mut World, key: &str) -> Bounds {
    by_key(&mut w.rt, key)
}

fn right(b: Bounds) -> f32 {
    b.x + b.w
}

fn bottom(b: Bounds) -> f32 {
    b.y + b.h
}

// ---- .queue: the later turns ----

#[test]
fn the_list_of_later_turns_has_the_margin_the_gap_and_the_size_of_the_stylesheet() {
    let mut w = plums(PAGE);
    let list = node_bounds(&mut w, "later");
    let (first, second) = (
        node_bounds(&mut w, "later-1"),
        node_bounds(&mut w, "later-2"),
    );
    let margin = words(&rule(".attached, .queue", "margin"));
    assert_eq!(margin[1], "0", "no margin at the sides");
    let (margin_y, gap) = (px(&margin[0]), px(&rule(".attached, .queue", "gap")));
    close(first.y - list.y, margin_y, ".queue top margin");
    close(
        bottom(list) - bottom(first),
        margin_y,
        ".queue bottom margin",
    );
    // The chips of a line are a gap apart.
    close(first.y, second.y, "both chips are on one line");
    close(second.x - right(first), gap, ".queue gap");
    // Nothing else is above the box but the chips: the box's own margin is all that is left.
    let boxed = node_bounds(&mut w, "box");
    close(
        boxed.y - bottom(list),
        px(&rule(".composer", "margin-top")),
        ".composer margin-top under the chips",
    );
    // `.queue` is `display: flex; flex-wrap: wrap`.
    assert_eq!(rule(".attached, .queue", "display"), "flex");
    assert_eq!(rule(".attached, .queue", "flex-wrap"), "wrap");
}

#[test]
fn a_later_turns_chip_has_the_padding_the_gap_and_the_height_of_the_stylesheet() {
    let mut w = plums(PAGE);
    let chip = node_bounds(&mut w, "later-1");
    let pad = words(&rule(".attached li, .queue li, .mention", "padding"));
    let (pad_right, pad_left) = (px(&pad[1]), px(&pad[3]));
    let gap = px(&rule(".attached li, .queue li, .mention", "gap"));
    let button = node_bounds(&mut w, "later-cancel-1");
    // A chip is as tall as its button: `min-height` of `.queue button`.
    let control = px(&rule(
        ".attached button, .queue button, .mention button",
        "min-height",
    ));
    close(button.h, control, ".queue button min-height");
    // The chip's padding is above and below its button: the page's `li` is padded `--space-0`.
    close(
        chip.h,
        control + px(&pad[0]) + px(&pad[2]),
        ".queue li height",
    );
    close(button.y - chip.y, px(&pad[0]), ".queue li padding-top");
    // The sign: the small size, after the left padding.
    let sign = icon_in(&mut w, "later-1");
    let small = px(&rule(
        ".title .chevron, .chip > svg.solar, .attached li > svg.solar, .queue li > svg.solar",
        "width",
    ));
    close(sign.w, small, ".queue li > svg width");
    close(sign.h, small, ".queue li > svg height");
    close(sign.x - chip.x, pad_left, ".queue li padding-left");
    // The time, the note, the button: a gap apart.
    let (time, note) = (
        by_text_under(&mut w.rt, "later-1", "Tomorrow 08:00"),
        by_text_under(&mut w.rt, "later-1", "Ask whether the jam has set."),
    );
    close(time.x - right(sign), gap, ".queue li gap after the sign");
    close(note.x - right(time), gap, ".queue li gap after the time");
    close(
        button.x - right(note),
        gap,
        ".queue li gap before the button",
    );
    // The button reaches the chip's end edge: no padding right.
    close(
        right(chip) - right(button),
        pad_right,
        ".queue li padding-right",
    );
    // The button: its padding at the sides of one sign (the icon's own size).
    let button_pad = words(&rule(
        ".attached button, .queue button, .mention button",
        "padding",
    ));
    let cross = icon_in(&mut w, "later-cancel-1");
    close(
        button.w,
        cross.w + 2.0 * px(&button_pad[1]),
        ".queue button padding",
    );
    close(
        cross.w,
        px(&rule("svg.solar", "width")),
        "the cross is an icon",
    );
}

#[test]
fn the_words_of_a_chip_have_the_size_and_line_height_of_the_stylesheet() {
    let mut w = plums(PAGE);
    let (_, line) = body_font();
    let small = px(&rule(".attached, .queue", "font-size"));
    for words in [
        "Tomorrow 08:00",
        "Ask whether the jam has set.",
        "Thu 17:30",
    ] {
        let at = by_text(&mut w.rt, words);
        check_text(&mut w.rt, at, words, small, line, ".queue li");
    }
}

#[test]
fn chips_that_do_not_fit_one_line_go_on_the_next_a_gap_below() {
    let mut w = plums((640.0, 760.0));
    let (first, second) = (
        node_bounds(&mut w, "later-1"),
        node_bounds(&mut w, "later-2"),
    );
    assert!(
        second.y > first.y,
        "the second goes below: {first:?} {second:?}"
    );
    let gap = px(&rule(".attached, .queue", "gap"));
    close(second.y - bottom(first), gap, ".queue gap between lines");
}

// ---- .chat.fresh: the page of an empty conversation ----

#[test]
fn the_group_of_an_empty_conversation_is_in_the_middle_with_the_stylesheets_room_below() {
    assert_eq!(rule(".chat.fresh", "justify-content"), "center");
    let mut w = fresh(PAGE);
    let header = node_bounds(&mut w, "header");
    let sheet = node_bounds(&mut w, "sheet");
    let greeting = node_bounds(&mut w, "greeting");
    let starters = node_bounds(&mut w, "starters");
    // The room above the group is as much as the room below it less what the page leaves under:
    // the padding of `.chat.fresh` and the padding of `main`.
    let above = greeting.y - bottom(header);
    let below = bottom(sheet) - bottom(starters);
    let left_under =
        px(&rule(".chat.fresh", "padding-bottom")) + px(&words(&rule("main", "padding"))[2]);
    close(below - above, left_under, "the group's place in the middle");
    assert!(above > 0.0, "{above}");
}

#[test]
fn the_column_of_an_empty_conversation_is_as_wide_as_a_page() {
    let mut w = fresh(PAGE);
    let boxed = node_bounds(&mut w, "box");
    close(
        boxed.w,
        px("var(--thread-w)"),
        "the width of every page's content",
    );
    // And in the middle of the sheet.
    let sheet = node_bounds(&mut w, "sheet");
    close(
        boxed.x - sheet.x,
        right(sheet) - right(boxed),
        "the box is in the middle",
    );
    // A conversation with something said is in the same column.
    let mut said = page_sized(PAGE);
    close(
        node_bounds(&mut said, "box").w,
        px("var(--thread-w)"),
        "the conversation's column",
    );
}

#[test]
fn the_box_of_an_empty_conversation_has_room_for_two_lines() {
    let mut w = fresh(PAGE);
    assert_eq!(
        rule(".chat.fresh .composer textarea", "min-height"),
        "calc(2 * var(--leading-chat-head) + 2 * var(--space-2))"
    );
    let least = 2.0 * px("var(--leading-chat-head)") + 2.0 * px("var(--space-2)");
    let field = node_bounds(&mut w, COMPOSER);
    close(field.h, least, ".chat.fresh .composer textarea min-height");
    let mut said = page_sized(PAGE);
    let one = node_bounds(&mut said, COMPOSER).h;
    close(
        one,
        px("var(--leading-chat-head)") + 2.0 * px("var(--space-2)"),
        "one line",
    );
}

// ---- .items > .empty: the greeting ----

#[test]
fn the_greeting_has_the_face_the_gap_the_size_and_the_room_of_the_stylesheet() {
    let mut w = fresh(PAGE);
    // The face is a square `--size-greeting` wide, and its letter is `--size-chat-head`.
    let avatar_size = px(&rule(".items > .empty .avatar", "width"));
    assert_eq!(
        rule(".items > .empty .avatar", "height"),
        rule(".items > .empty .avatar", "width")
    );
    let row = node_bounds(&mut w, "greeting");
    let tree = w.rt.tree();
    let group = find(&tree, &|n| n["key"] == "greeting").expect("the greeting");
    let kids = group["children"].as_array().expect("two children");
    let (avatar, said) = (bounds_of(&kids[0]), bounds_of(&kids[1]));
    close(avatar.w, avatar_size, ".empty .avatar width");
    close(avatar.h, avatar_size, ".empty .avatar height");
    close(
        said.x - right(avatar),
        px(&rule(".items > .empty", "gap")),
        ".empty gap",
    );
    let letter = by_text_under(&mut w.rt, "greeting", "W");
    let sizes = font_sizes(&mut w.rt, letter);
    let chat_head = px(&rule(".items > .empty .avatar", "font-size"));
    assert!(
        !sizes.is_empty() && sizes.iter().all(|s| (s - chat_head).abs() < 0.01),
        "the letter of the face is {sizes:?}, the stylesheet {chat_head}"
    );
    // The line of the greeting: `strong` at the greeting's size and leading.
    let size = px(&rule(".items > .empty strong", "font-size"));
    let line = px(&rule(".items > .empty strong", "line-height"));
    assert_eq!(rule(".items > .empty strong", "font-weight"), "500");
    let at = by_text(&mut w.rt, "Good evening.");
    check_text(&mut w.rt, at, "Good evening.", size, line, ".empty strong");
    // It is under the box's margin: `margin: 0 0 var(--space-5)`, then the box's own `margin-top`.
    let margin = words(&rule(".items > .empty", "margin"));
    let boxed = node_bounds(&mut w, "box");
    close(
        boxed.y - bottom(said),
        px(&margin[2]) + px(&rule(".composer", "margin-top")),
        ".empty margin-bottom and .composer margin-top",
    );
    // `justify-content: center` of the row.
    assert_eq!(rule(".items > .empty", "justify-content"), "center");
    assert!(row.w > avatar.w + said.w);
}

// ---- .prompts: the starters ----

#[test]
fn the_starters_have_the_margin_the_gap_and_the_buttons_of_the_stylesheet() {
    let mut w = fresh(PAGE);
    let list = node_bounds(&mut w, "starters");
    let boxed = node_bounds(&mut w, "box");
    close(
        node_bounds(
            &mut w,
            &native::starters::key(native::starters::STARTERS[0].0),
        )
        .y - bottom(boxed),
        px(&rule(".prompts", "margin-top")),
        ".prompts margin-top",
    );
    assert_eq!(rule(".prompts", "justify-content"), "center");
    assert_eq!(rule(".prompts", "flex-wrap"), "wrap");
    let gap = words(&rule(".prompts", "gap"));
    let keys: Vec<String> = native::starters::STARTERS
        .iter()
        .map(|(label, _, _)| native::starters::key(label))
        .collect();
    let buttons: Vec<Bounds> = keys.iter().map(|k| node_bounds(&mut w, k)).collect();
    let (control, pad_x) = (
        px(&rule(".prompts button", "min-height")),
        px(&rule(".prompts button", "padding-inline")),
    );
    for (b, key) in buttons.iter().zip(&keys) {
        close(b.h, control, &format!(".prompts button min-height ({key})"));
    }
    for pair in buttons.windows(2) {
        close(
            pair[1].x - right(pair[0]),
            px(&gap[1]),
            ".prompts column gap",
        );
        close(pair[0].y, pair[1].y, "the starters are on one line");
    }
    // In the middle of the column.
    close(
        buttons[0].x - list.x,
        right(list) - right(*buttons.last().unwrap()),
        ".prompts justify-content: center",
    );
    // A button: its padding, the sign, a gap, the words.
    let size = px(&rule(".prompts button", "font-size"));
    let (_, line) = body_font();
    let first = buttons[0];
    let sign = icon_in(&mut w, &keys[0]);
    close(sign.x - first.x, pad_x, ".prompts button padding-inline");
    close(
        sign.w,
        px(&rule("svg.solar", "width")),
        "a starter's sign is an icon",
    );
    let said = by_text_under(&mut w.rt, &keys[0], "Plan a task");
    close(
        said.x - right(sign),
        px(&rule("button", "gap")),
        "button gap between sign and words",
    );
    check_text(
        &mut w.rt,
        said,
        "Plan a task",
        size,
        line,
        ".prompts button",
    );
    close(
        right(first) - right(said),
        pad_x,
        ".prompts button padding-inline at the end",
    );
}

#[test]
fn starters_that_do_not_fit_one_line_wrap_a_row_gap_apart_and_stay_in_the_middle() {
    let mut w = fresh((760.0, 760.0));
    let keys: Vec<String> = native::starters::STARTERS
        .iter()
        .map(|(label, _, _)| native::starters::key(label))
        .collect();
    let buttons: Vec<Bounds> = keys.iter().map(|k| node_bounds(&mut w, k)).collect();
    let lines: Vec<f32> = {
        let mut ys: Vec<f32> = buttons.iter().map(|b| b.y).collect();
        ys.dedup_by(|a, b| (*a - *b).abs() < 0.5);
        ys
    };
    assert!(
        lines.len() >= 2,
        "they wrap in a narrow column: {buttons:?}"
    );
    let gap = words(&rule(".prompts", "gap"));
    let first_line = buttons[0];
    let below = buttons.iter().find(|b| b.y > first_line.y + 0.5).unwrap();
    close(
        below.y - bottom(first_line),
        px(&gap[0]),
        ".prompts row gap",
    );
}

/// The glyphs of the text drawn at `at`.
fn glyphs_at(w: &mut World, at: Bounds) -> Vec<weft_text::GlyphPos> {
    for cmd in &w.rt.frame().cmds {
        if let weft_gfx::Cmd::Text { origin, layout, .. } = cmd
            && (origin.x - at.x).abs() < 1.0
            && (origin.y - at.y).abs() < 1.0
        {
            return layout.glyphs.clone();
        }
    }
    panic!("no text at {at:?}");
}

#[test]
fn the_greeting_is_in_the_serif_face_and_tracked_as_the_stylesheet_has_it() {
    let mut w = fresh(PAGE);
    assert_eq!(
        rule(".items > .empty strong", "font-family"),
        "var(--font-greeting)"
    );
    assert_eq!(
        rule(".items > .empty strong", "letter-spacing"),
        "var(--tracking-head)"
    );
    let at = by_text(&mut w.rt, "Good evening.");
    let said = glyphs_at(&mut w, at);
    let name = by_text_under(&mut w.rt, "greeting", "W");
    let face = glyphs_at(&mut w, name);
    assert_ne!(
        said[0].font, face[0].font,
        "the greeting is not in the face of the page's text"
    );
}
