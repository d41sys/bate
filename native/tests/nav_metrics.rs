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
fn the_list_and_its_lines_have_the_padding_and_the_height_the_stylesheet_says() {
    let mut w = palette_open();
    let list_padding = words(&rule(".sheet.palette ul[role=listbox]", "padding"));
    let (top, side) = (px(&list_padding[0]), px(&list_padding[1]));
    let list = by_key(&mut w.rt, palette::LIST);
    let line = by_key(&mut w.rt, "palette-0");
    close(
        line.x,
        list.x + side,
        "a line is inset by the list's padding",
    );
    close(line.w, list.w - 2.0 * side, "a line fills the list's width");
    let heading = px(&words(&rule(".palette [role=group] > small", "padding"))[0]);
    close(
        line.y,
        list.y
            + top
            + heading
            + 18.0
            + px(&words(&rule(".palette [role=group] > small", "padding"))[2]),
        "the first line is under its group's name",
    );
    close(
        line.h,
        native::tokens::CONTROL_H,
        "a plain line is a control high",
    );
}

#[test]
fn the_keys_have_the_padding_of_the_stylesheet() {
    let mut w = palette_open();
    let pad = words(&rule("button kbd, .palette kbd", "padding"));
    let side = px(&pad[1]);
    let keys = by_key(&mut w.rt, "palette-0-keys");
    let text = by_text_under(&mut w.rt, "palette-0-keys", "⌘N");
    close(text.x - keys.x, side, "the key's padding at its start");
    close(keys.h, 18.0, "a key is a line high");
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
