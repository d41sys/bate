//! What the palette, the sidebar's `+` and the page for a new bot draw is as big as the stylesheet
//! says: the rules of `.sheet.palette`, `.palette kbd`, `button.round` and `.starters`, with the
//! tokens put in, are compared with the window as it lays out.

#![cfg(feature = "gui")]

mod common;
mod support;

use common::{px, rule, words};
use native::palette;
use support::*;
use weft::KeyEvent;
use weft_gfx::Cmd;

fn palette_open() -> World {
    let mut w = world();
    assert!(w.rt.key_down(&KeyEvent::new("k").cmd()));
    native::window::rest(&mut w.rt);
    w
}

#[test]
fn the_panel_is_a_thread_wide_and_starts_a_twelfth_of_the_window_down() {
    let mut w = palette_open();
    let margin = words(&rule(".sheet.palette > form", "margin"));
    assert_eq!(margin[0], "12vh");
    let panel = by_key(&mut w.rt, palette::PANEL);
    let window_h = 760.0;
    // The dialog's own padding (`--space-4`) is above the margin.
    close(
        panel.y,
        px(&rule(".sheet", "padding")) + 0.12 * window_h,
        "the panel's top",
    );
    close(panel.w, 720.0, "the panel is `--thread-w` wide");
}

#[test]
fn the_search_box_has_the_padding_and_the_text_the_stylesheet_says() {
    let mut w = palette_open();
    let padding = words(&rule(".sheet.palette input", "padding"));
    let (v, h) = (px(&padding[0]), px(&padding[1]));
    let input = by_key(&mut w.rt, palette::INPUT);
    close(
        input.h,
        18.0 + 2.0 * v,
        "the box is a line and its padding high",
    );
    let panel = by_key(&mut w.rt, palette::PANEL);
    close(input.w, panel.w, "the box is as wide as the panel");
    assert!(h > 0.0);
}

#[test]
fn the_list_and_its_lines_have_the_padding_the_stylesheet_says() {
    let mut w = palette_open();
    let list_padding = words(&rule(".sheet.palette ul[role=listbox]", "padding"));
    let side = px(&list_padding[1]);
    let list = by_key(&mut w.rt, palette::LIST);
    let line = by_key(&mut w.rt, "palette-0");
    close(
        line.x,
        list.x + side,
        "a line is inset by the list's padding",
    );
    close(line.w, list.w - 2.0 * side, "a line fills the list's width");
    // weft's list: the group's name on the list's padding, the lines right under it, each a row
    // of the list high.
    let heading = by_text_under(&mut w.rt, palette::LIST, "Commands");
    close(
        heading.y,
        list.y + side / 2.0,
        "the group's name is at the top",
    );
    close(line.y, heading.y + heading.h, "the first line is under it");
    close(line.h, ROW, "a plain line");
}

/// How high weft draws a row of its command list.
const ROW: f32 = 28.0;

#[test]
fn a_lines_keys_end_it_on_its_middle() {
    let mut w = palette_open();
    let line = by_key(&mut w.rt, "palette-0");
    let name = by_text_under(&mut w.rt, "palette-0", "New bot");
    let keys = by_text_under(&mut w.rt, "palette-0", "⌘N");
    close(
        line.x + line.w - (keys.x + keys.w),
        name.x - line.x,
        "as far from the end as the name from the start",
    );
    assert!(
        (keys.y + keys.h / 2.0 - (line.y + line.h / 2.0)).abs() <= 0.5,
        "{keys:?} in {line:?}"
    );
}

#[test]
fn the_plus_beside_a_heading_is_a_small_square_control() {
    let mut w = world();
    let plus = by_key(&mut w.rt, "new-bot");
    let control = native::tokens::CONTROL_H_SMALL;
    close(plus.w, control, "the width of the plus");
    close(plus.h, control, "a small control high");
    let new_project = by_key(&mut w.rt, "new-project");
    close(new_project.w, control, "both are round controls");
}

#[test]
fn the_cards_of_a_new_bot_have_the_padding_of_the_stylesheet() {
    let mut w = world();
    assert!(w.rt.key_down(&KeyEvent::new("n").cmd()));
    native::window::rest(&mut w.rt);
    let padding = px(&words(&rule(".starters button", "padding"))[0]);
    let card = by_key(&mut w.rt, "newbot-card-researcher");
    let face = native_face(&mut w, "newbot-card-researcher");
    close(face.x - card.x, padding, "the face is a padding in");
    close(face.y - card.y, padding, "and a padding down");
}

/// The first icon inside the card.
fn native_face(w: &mut World, key: &str) -> Bounds {
    let tree = w.rt.tree();
    let card = find(&tree, &|n| n["key"] == key).expect("the card");
    let face = card["children"]
        .as_array()
        .and_then(|c| c.first())
        .expect("a face");
    bounds_of(face)
}

/// As the kit's lists are: the heading of a group of bots stands over their names, not over
/// their faces.
#[test]
fn a_groups_name_starts_where_its_lines_words_start() {
    let mut w = palette_open();
    w.rt.type_text("Quill");
    native::window::rest(&mut w.rt);
    let heading = by_text_under(&mut w.rt, palette::LIST, "Bots");
    let name = by_text_under(&mut w.rt, "palette-0", "Quill");
    // A heading is padded: where the first letter of each is drawn.
    let heading_x = drawn_at(&mut w, heading);
    let name_x = drawn_at(&mut w, name);
    close(
        heading_x,
        name_x,
        "the heading and the names are one column",
    );
}

/// Where the words in `at` start.
fn drawn_at(w: &mut World, at: Bounds) -> f32 {
    w.rt.frame()
        .cmds
        .iter()
        // The last drawn is the one on top: the palette, not the window behind it.
        .rev()
        .find_map(|c| match c {
            Cmd::Text { origin, .. }
                if (at.x - 0.5..at.x + at.w).contains(&origin.x)
                    && (at.y - 0.5..at.y + at.h).contains(&origin.y) =>
            {
                Some(origin.x)
            }
            _ => None,
        })
        .expect("the words are drawn")
}
