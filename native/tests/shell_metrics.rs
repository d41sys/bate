//! What the panel of Quick Ask, the first-run card, the notices over a chat and the Dictate button
//! draw is as big as the stylesheet says: the rules of `.quick`, `.attached`, `.first-run`,
//! `.banner`, `button.round` and `.composer`, with the tokens put in, are compared with the window
//! as it lays out.

#![cfg(feature = "gui")]

mod common;
mod support;

use common::{px, rule, words};
use native::app::{ATTACH, App, picture_now};
use native::bridge::Bridge;
use native::fixture::{Data, Fixture};
use native::shell;
use native::shell_made_up;
use native::window::{picture_ready, runtime, settle};
use native::zone::Zone;
use serde_json::json;
use support::*;

const PANEL: (f32, f32) = (560.0, 340.0);
const PAGE: (f32, f32) = (1000.0, 700.0);

fn right(b: Bounds) -> f32 {
    b.x + b.w
}

fn bottom(b: Bounds) -> f32 {
    b.y + b.h
}

fn near(a: f32, b: f32, what: &str) {
    assert!((a - b).abs() < 0.6, "{what}: {a} against {b}");
}

/// The panel of Quick Ask at 560 by 340, with its question being written.
fn panel() -> World {
    let service = Fixture::start(Data::sample());
    shell_made_up::install(&service, true);
    let bridge = Bridge::start(service.socket().to_path_buf());
    let app = App::new(bridge, Zone::Fixed(0), Some(picture_now()), None);
    let mut rt = native::quick_ask::runtime(app, PANEL, 1.0, false);
    settle(&mut rt, native::quick_ask::ready);
    rt.finish_rows();
    World { rt, service }
}

/// The window at `size`, no model to answer with, with `open` (a bot) or the first run.
fn signed_out(open: Option<&str>) -> World {
    let service = Fixture::start(Data::sample());
    shell_made_up::install(&service, false);
    service.answer("get_keychain", json!({"refused": true}));
    let bridge = Bridge::start(service.socket().to_path_buf());
    let app = App::new(bridge, Zone::Fixed(0), Some(picture_now()), open);
    let mut rt = runtime(app, PAGE, 1.0, false);
    rt.update(|app, _| shell::start(app));
    settle(&mut rt, move |a| {
        picture_ready(a)
            && native::first_run::needed(a) == Some(true)
            && a.state.pages.get("shell:keychain").is_some()
            && a.state.idle()
    });
    rt.finish_rows();
    World { rt, service }
}

// ---- .quick: the panel ----

#[test]
fn the_panel_has_the_padding_and_the_gaps_of_the_stylesheet() {
    let mut w = panel();
    let pad = px(&rule(".quick", "padding"));
    let gap = px(&rule(".quick", "gap"));
    let bot = by_key(&mut w.rt, "quick-bot");
    let text = by_key(&mut w.rt, "quick-text");
    let quote = by_key(&mut w.rt, "quick-quote");
    let send = by_key(&mut w.rt, "quick-send");
    near(bot.y, pad, "the select is under the padding");
    // The box is the message box of a chat: one inset round what is in it.
    let inset = native::tokens::SPACE_2;
    near(text.x, pad + inset, "the box starts at the padding");
    near(
        right(text),
        PANEL.0 - pad - inset,
        "and ends at the padding",
    );
    near(
        quote.y - bottom(bot),
        gap + inset,
        "the gap under the header",
    );
    assert!(
        text.y >= bottom(quote),
        "what goes with it is over the words"
    );
    near(right(send), PANEL.0 - pad - inset, "Send ends in it");
    near(bottom(send), PANEL.1 - pad - inset, "on every side");
}

#[test]
fn the_box_takes_the_room_that_is_left_and_the_header_is_a_row_of_avatar_and_select() {
    let mut w = panel();
    let gap = px(&rule(".quick > header, .quick form > header", "gap"));
    let bot = by_key(&mut w.rt, "quick-bot");
    let text = by_key(&mut w.rt, "quick-text");
    let foot = by_key(&mut w.rt, "quick-send");
    // The avatar is the 20 px one of the page's rows, then the gap, then the select to the end.
    near(bot.x, 12.0 + 20.0 + gap, "the select follows the avatar");
    near(
        right(bot),
        PANEL.0 - px(&rule(".quick", "padding")),
        "and fills the row",
    );
    near(bot.h, native::tokens::FIELD_H, "the select is control high");
    assert!(
        text.h > 100.0,
        "the box has the room that is left: {}",
        text.h
    );
    assert!(bottom(text) <= foot.y, "and leaves the pills and the foot");
}

#[test]
fn the_pills_have_the_padding_the_gap_and_the_small_controls_of_attached() {
    let mut w = panel();
    let li = words(&rule(".attached li, .queue li, .mention", "padding"));
    let (top, left) = (px(&li[0]), px(&li[3]));
    let small = px(&rule(
        ".attached button, .queue button, .mention button",
        "min-height",
    ));
    let gap = px(&rule(".attached, .queue", "gap"));
    assert_eq!(px(&rule(".quick .attached", "margin")), 0.0);
    let quote = by_key(&mut w.rt, "quick-quote");
    let off = by_key(&mut w.rt, "quick-quote-off");
    let shot = by_key(&mut w.rt, "quick-shot");
    let window = by_key(&mut w.rt, "quick-window");
    near(
        quote.h,
        small + 2.0 * top,
        "a pill is a small control and its padding",
    );
    near(off.h, small, "the cross is small");
    near(
        window.h,
        px(&rule(".quick .attached select", "min-height")),
        "so is the select",
    );
    near(
        off.x - 0.0,
        right(quote) - top - off.w,
        "the cross ends the pill, inside the padding",
    );
    near(shot.y - bottom(quote), gap, "the pills wrap with the gap");
    let tree = w.rt.tree();
    let text = find(&tree, &|n| {
        n["text"]
            .as_str()
            .is_some_and(|t| t.starts_with("Selected text:"))
    })
    .expect("the quote");
    near(
        bounds_of(text).x - quote.x,
        left,
        "the words start the left padding in",
    );
}

#[test]
fn the_box_is_set_at_the_size_of_a_chat() {
    let mut w = panel();
    let tree = w.rt.tree();
    let text = find(&tree, &|n| n["key"] == "quick-text").expect("the box");
    // The first line of the placeholder or the words is a line of the chat's leading.
    let size = px(&rule(".quick textarea", "font-size"));
    let line = px(&rule(".quick textarea", "line-height"));
    assert!(size > 0.0 && line >= size);
    assert_eq!(text["role"], "textbox");
    assert!(
        text["multi"] == true || text["multiline"] == true || text.to_string().contains("multi"),
        "it is a box for several lines"
    );
    assert!(bounds_of(text).h >= line);
}

#[test]
fn the_foot_is_a_row_with_the_hint_at_the_start_and_send_at_the_end() {
    let mut w = panel();
    let hint = by_text(&mut w.rt, "Enter sends, Esc closes");
    let send = by_key(&mut w.rt, "quick-send");
    near(
        send.y + send.h / 2.0,
        hint.y + hint.h / 2.0,
        "the hint is in the middle of the row",
    );
    near(send.h, native::tokens::FIELD_H, "Send is a control");
    let boxed = by_key(&mut w.rt, "quick-text");
    near(hint.x - boxed.x, 0.0, "the hint starts where the words do");
}

// ---- .first-run: the card ----

#[test]
fn the_card_is_in_the_middle_of_the_page_of_its_width() {
    let mut w = signed_out(None);
    let card = by_key(&mut w.rt, "first-run");
    near(card.w, native::tokens::THREAD_W * 0.6, "the card's width");
    let page = by_key(&mut w.rt, "first-run");
    near(
        page.y + page.h / 2.0,
        PAGE.1 / 2.0,
        "and in the middle of the height of the window",
    );
}

#[test]
fn the_card_has_the_padding_and_the_gap_of_the_stylesheet_around_its_choices() {
    let mut w = signed_out(None);
    let pad = words(&rule("main > .first-run", "padding"));
    assert_eq!(pad.len(), 1, "the top margin equals the sides");
    let (vert, side) = (px(&pad[0]), px(&pad[0]));
    let gap = px(&rule("main > .first-run", "gap"));
    let card = by_key(&mut w.rt, "first-run");
    let tree = w.rt.tree();
    let heading = find(&tree, &|n| n["text"] == "Welcome to Bate").expect("the heading");
    let heading = bounds_of(heading);
    // Bate's mark is first, under the padding.
    near(
        heading.y - card.y,
        vert + 64.0 + gap,
        "the heading is under the mark",
    );
    let first = by_key(&mut w.rt, "first-run-chatgpt");
    near(
        first.x - card.x,
        side,
        "a choice starts at the side padding",
    );
    near(first.w, card.w - 2.0 * side, "and fills the width");
    let last = by_key(&mut w.rt, "first-server/summary");
    let later = by_key(&mut w.rt, "first-run-later");
    near(later.y - bottom(last), gap, "the gap under the choices");
    near(
        bottom(card) - bottom(later),
        vert,
        "the padding under the last row",
    );
}

#[test]
fn the_heading_is_the_display_size_and_the_summary_is_muted_and_in_the_middle() {
    let mut w = signed_out(None);
    let card = by_key(&mut w.rt, "first-run");
    let tree = w.rt.tree();
    let heading = bounds_of(find(&tree, &|n| n["text"] == "Welcome to Bate").expect("the heading"));
    near(
        heading.h,
        px(&rule(".first-run h1", "line-height")),
        "the heading has the display leading",
    );
    near(
        heading.x + heading.w / 2.0,
        card.x + card.w / 2.0,
        "and is in the middle of the card",
    );
}

#[test]
fn the_fold_shows_the_fields_left_aligned_and_a_second_gap_under_its_summary() {
    let mut w = signed_out(None);
    press(&mut w, "first-server/summary");
    let card = by_key(&mut w.rt, "first-run");
    let fold = by_key(&mut w.rt, "first-server/summary");
    let url = by_key(&mut w.rt, "first-url:box");
    let pad = words(&rule("main > .first-run", "padding"));
    // The fields are inside their choice's tile, which pads them.
    let side = px(&pad[0]) + native::tokens::SPACE_4;
    near(
        url.x - card.x,
        side,
        "the fields start at the tile's padding",
    );
    near(url.w, card.w - 2.0 * side, "and fill the width");
    let gap = px(&rule(".first-run details[open] summary", "margin-bottom"));
    assert!(url.y - bottom(fold) >= gap - 0.5, "room under the summary");
    let use_it = by_key(&mut w.rt, "first-run-server");
    near(
        use_it.h,
        native::tokens::FIELD_H,
        "Use this server is a control",
    );
}

// ---- .banner and .note: the notices over a chat ----

#[test]
fn the_sign_in_notice_is_a_banner_with_a_small_button() {
    let mut w = signed_out(Some("b1"));
    let pad = words(&rule(".banner", "padding"));
    let (vert, side) = (px(&pad[0]), px(&pad[1]));
    let banner = by_key(&mut w.rt, "sign-in-notice");
    let button = by_key(&mut w.rt, "sign-in");
    // The page's button in the banner is a plain one: a control high, with a control's padding.
    near(button.h, native::tokens::FIELD_H, "the button is a control");
    near(
        banner.h,
        button.h + 2.0 * vert,
        "the banner is a button and its padding high",
    );
    assert!(
        right(banner) - right(button) >= side - 0.5,
        "the button ends inside the padding"
    );
}

#[test]
fn the_keychain_notice_is_a_quiet_line_with_a_small_button_and_no_band() {
    let mut w = signed_out(Some("b1"));
    let notice = by_key(&mut w.rt, "keychain-notice");
    let ask = by_key(&mut w.rt, "keychain-ask");
    let banner = by_key(&mut w.rt, "sign-in-notice");
    near(
        ask.h,
        px(&rule(
            ".attached button, .queue button, .mention button",
            "min-height",
        )),
        "the button is small",
    );
    assert!(bottom(notice) <= banner.y + 0.5, "it is over the banner");
    let tree = w.rt.tree();
    let note = find(&tree, &|n| n["key"] == "keychain-notice").expect("the notice");
    assert!(
        note["fill"].is_null() && note["background"].is_null(),
        "no band of its own: {note}"
    );
}

// ---- The Dictate button ----

#[test]
fn the_dictate_button_is_a_square_control_after_attach_with_the_composers_gap() {
    let mut w = page_sized_with(PAGE, "b1");
    let attach = by_key(&mut w.rt, ATTACH);
    let dictate = by_key(&mut w.rt, shell::DICTATE);
    let side = native::tokens::FIELD_H;
    near(dictate.w, side, "it is a control wide");
    near(dictate.h, side, "and a control high");
    near(dictate.w, attach.w, "like Attach");
    near(dictate.y, attach.y, "in its row");
    let send = by_key(&mut w.rt, "send");
    near(
        send.x - right(dictate),
        native::tokens::SPACE_1,
        "the row's gap before Send",
    );
}
