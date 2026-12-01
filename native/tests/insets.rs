//! What the stylesheet draws with `box-shadow: inset …` is drawn with an inset shadow of the
//! engine, not with a border or a bar laid in: the checked icon, a chosen starter, a turn that
//! failed, the palette's box in focus. Each is read from the picture's commands and compared with
//! the rule of `window/ui/src/style.css`.

#![cfg(feature = "gui")]

mod bot_settings_world;
mod common;
mod support;

use bot_settings_world::*;
use common::{px, rule, words};
use native::tokens::Tokens;
use support::*;
use weft::{Color, KeyEvent, Scheme};

/// `inset X Y BLUR SPREAD colour`: the numbers of a declaration, in px (the spread may be left
/// out, as it is where the colour follows the blur).
fn numbers(declaration: &str) -> (f32, f32, f32, f32) {
    let w = words(declaration);
    assert_eq!(w[0], "inset", "{declaration}");
    let length = |s: &str| s == "0" || s.ends_with("px");
    let spread = if length(&w[4]) { px(&w[4]) } else { 0.0 };
    (px(&w[1]), px(&w[2]), px(&w[3]), spread)
}

fn near(a: Color, b: Color) -> bool {
    [a.r - b.r, a.g - b.g, a.b - b.b, a.a - b.a]
        .iter()
        .all(|d| d.abs() < 0.01)
}

/// The one inset shadow inside `at` with this colour; its numbers are the declaration's.
fn assert_inset(w: &mut World, at: Bounds, declaration: &str, color: Color, what: &str) {
    let (dx, dy, blur, spread) = numbers(declaration);
    let found = insets_in(&mut w.rt, at);
    let ours: Vec<_> = found.iter().filter(|i| near(i.color, color)).collect();
    assert_eq!(ours.len(), 1, "{what}: {found:?}");
    let i = ours[0];
    assert_eq!(
        (i.dx, i.dy, i.blur, i.spread),
        (dx, dy, blur, spread),
        "{what}: `{declaration}`"
    );
}

fn light() -> Tokens {
    Tokens::of(Scheme::Light)
}

#[test]
fn the_checked_icon_of_a_bots_settings_is_ringed_by_an_inset_shadow_not_a_border() {
    let mut w = settings("b1");
    press(&mut w, &k("b1", "icon-letter"));
    let cell = by_key(&mut w.rt, &k("b1", "icon-letter"));
    let ring = rule(".icon-picker > span:has(:checked)", "box-shadow");
    assert_inset(&mut w, cell, &ring, light().ink, "the checked icon");
    // The ring is in the cell, not around it: the cell is the stylesheet's size.
    close(
        cell.w,
        px(&rule(".icon-picker > span", "width")),
        "the cell's width",
    );
    // One that is not checked has none.
    let name = native::avatars::names().next().expect("an icon");
    let other = by_key(&mut w.rt, &k("b1", &format!("icon-{name}")));
    assert!(
        insets_in(&mut w.rt, other)
            .iter()
            .all(|i| !near(i.color, light().ink)),
        "an icon that is not checked has no ring"
    );
}

#[test]
fn the_icon_and_the_card_chosen_for_a_new_bot_are_ringed_the_same_way() {
    let mut w = world();
    assert!(w.rt.key_down(&KeyEvent::new("n").cmd()));
    w.rt.finish_rows();
    press(&mut w, "newbot-card-researcher");
    let card = by_key(&mut w.rt, "newbot-card-researcher");
    assert_inset(
        &mut w,
        card,
        &rule(".starters button[aria-pressed=true]", "box-shadow"),
        light().ink,
        "the chosen starter",
    );
    let icon = by_key(&mut w.rt, "newbot-icon-search");
    press(&mut w, "newbot-icon-search");
    assert_inset(
        &mut w,
        icon,
        &rule(".icon-picker > span:has(:checked)", "box-shadow"),
        light().ink,
        "the checked icon",
    );
}

#[test]
fn a_turn_that_failed_has_the_one_pixel_ring_of_the_danger_colour_at_30_percent() {
    let mut w = opened("b5");
    let whole = Bounds {
        x: 0.0,
        y: 0.0,
        w: 4000.0,
        h: 4000.0,
    };
    let declaration = rule(".item.ended .error", "box-shadow");
    // `inset 0 0 0 1px color-mix(in oklab, var(--danger) 30%, transparent)`.
    let colour = light().danger;
    assert_inset(
        &mut w,
        whole,
        &declaration,
        Color { a: 0.30, ..colour },
        "the failed turn's row",
    );
}

#[test]
fn the_palettes_box_in_focus_has_a_two_pixel_line_of_the_accent_under_it() {
    let mut w = world();
    assert!(w.rt.key_down(&KeyEvent::new("k").cmd()));
    w.rt.finish_rows();
    let input = by_key(&mut w.rt, native::palette::INPUT);
    let boxed = by_key(&mut w.rt, "palette-box");
    assert!(boxed.y <= input.y && boxed.y + boxed.h >= input.y + input.h);
    assert_inset(
        &mut w,
        boxed,
        &rule(".sheet.palette input:focus-visible", "box-shadow"),
        light().accent,
        "the focused box",
    );
}
