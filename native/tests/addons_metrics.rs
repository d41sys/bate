//! What Add-ons draws is as big as the page says: the rows and their tiles, the head over each
//! list, the buttons, the fields, and the sheet (its width, its padding, its title and headings,
//! the spaces between its blocks), compared with the rules of `window/ui/src/style.css`.

#![cfg(feature = "gui")]

mod common;
mod support;

use common::{px, rule, words};
use native::tokens::SPACE_4;
use native::window::settle;
use support::*;

/// `button.small`: a button in a row of a list.
const SMALL: &str = "button.small, .setting .control:not(:has(> input:not([type=color], [type=checkbox]), > select)) > button";
fn quiet(w: &mut World) {
    settle(&mut w.rt, |a| a.state.idle());
    // The dialog comes in on the kit's motion.
    native::window::rest(&mut w.rt);
}

fn on_page(page: &str) -> World {
    let mut w = world();
    press(&mut w, "addons");
    if page != "Connectors" {
        go_addons_page(&mut w, page);
    }
    quiet(&mut w);
    w
}

fn body_font() -> (f32, f32) {
    let font = rule("body", "font");
    let first = words(&font)[0].clone();
    let (size, line) = first.split_once('/').expect("size/line");
    (px(size), px(line))
}

fn small_font() -> (f32, f32) {
    (
        px(&rule("small", "font-size")),
        px(&rule(".what > small", "line-height")),
    )
}

#[test]
fn a_row_is_a_tile_with_the_padding_the_gap_and_the_height_of_the_stylesheet() {
    let mut w = on_page("Connectors");
    let docs = by_key(&mut w.rt, "connector-docs");
    let tracker = by_key(&mut w.rt, "connector-tracker");
    close(
        tracker.y - (docs.y + docs.h),
        native::tokens::SPACE_2,
        "the gap between two rows",
    );
    let pad = words(&rule(".rows li", "padding"));
    let (pad_y, pad_x) = (px(&pad[0]), px(&pad[1]));
    let min = px(&rule(".rows li", "min-height"));
    assert!(tracker.h >= min, "a row is at least {min} high");
    let name = by_text_under(&mut w.rt, "connector-tracker", "tracker");
    let brand_w = px(&rule(".brand-mark", "width"));
    let brand_gap = px(&rule(".what.branded", "gap"));
    close(
        name.x - tracker.x,
        pad_x + brand_w + brand_gap,
        "the padding and brand mark at the side of a connector row",
    );
    assert!(
        name.y - tracker.y >= pad_y - 0.5,
        "the padding above a row: {} of {pad_y}",
        name.y - tracker.y
    );
    // The `⋯` is at the end of the row: `.rows li > .actions { margin-left: auto }`; a round
    // button is a control high and wide (`button.round`).
    let more = by_key(&mut w.rt, "connector-tracker-more");
    close(
        (tracker.x + tracker.w) - (more.x + more.w),
        pad_x,
        "the padding at the end of a row",
    );
    close(
        more.w,
        native::tokens::FIELD_H,
        "the width of a round button",
    );
    close(
        more.h,
        native::tokens::FIELD_H,
        "the height of a round button",
    );
    // A row is as wide as the list: the tiles of one list have one width.
    close(docs.w, tracker.w, "the width of a row");
    close(docs.x, tracker.x, "the left of a row");
}

#[test]
fn a_name_and_the_small_lines_under_it_have_the_sizes_of_the_stylesheet() {
    let mut w = on_page("Skills");
    let (size, line) = body_font();
    text_matches(&mut w.rt, "harvest-log", size, line, "a name");
    let (small, leading) = small_font();
    text_matches(
        &mut w.rt,
        "Keeps a dated log of each harvest.",
        small,
        leading,
        "a small line",
    );
    // The lines of `.what` are stacked with no gap: a small line is `leading-small` high.
    let name = by_text(&mut w.rt, "harvest-log");
    let first = by_text(&mut w.rt, "Keeps a dated log of each harvest.");
    close(first.y, name.y + name.h, "a small line follows its name");
    close(first.h, leading, "the height of a small line");
    // The line that says how many bots have it, in the row's `details > summary`.
    text_matches(
        &mut w.rt,
        "On for none of your bots",
        px(&rule(".rows li > details > summary", "font-size")),
        body_font().1,
        "the summary of a row",
    );
}

#[test]
fn a_head_has_the_margins_of_the_stylesheet_and_its_button_is_in_line_with_its_title() {
    let mut w = on_page("Connectors");
    let margin = words(&rule(".head", "margin-block"));
    let below = px(&margin[1]);
    let title = by_text(&mut w.rt, "Installed");
    let (size, line) = (px(&rule("h2", "font-size")), px(&rule("h2", "line-height")));
    text_matches(&mut w.rt, "Installed", size, line, "a head's title");
    let new = by_key(&mut w.rt, "connectors-new");
    close(
        (new.y + new.h / 2.0) - (title.y + title.h / 2.0),
        0.0,
        "the button is centred on the title",
    );
    close(
        new.h,
        px(&rule(SMALL, "min-height")),
        "the button of a head",
    );
    // The first row is the head's lower margin and the list's own margin below the title (the
    // taller button makes the head higher than its title).
    let first = by_key(&mut w.rt, "connector-docs");
    close(
        first.y - (title.y + title.h),
        below.max(px(&words(&rule(".rows", "margin"))[0])) + (new.h - title.h).max(0.0) / 2.0,
        "the space under the head",
    );
}

#[test]
fn a_search_is_a_field_of_the_height_of_the_stylesheet() {
    let mut w = on_page("Connectors");
    press(&mut w, "catalog-connectors-load");
    quiet(&mut w);
    let search = by_key(&mut w.rt, "addons:catalog:connectors:query:box");
    close(search.h, native::tokens::FIELD_H, "the search");
    let rows = by_key(&mut w.rt, "catalog-connectors-row-calendar");
    close(
        rows.y - (search.y + search.h),
        px(&words(&rule(".rows", "margin"))[0]) + px(&words(&rule(".tools, .find", "padding"))[0]),
        "the space between the search and the rows",
    );
}

#[test]
fn the_sheet_is_a_raised_card_of_the_width_and_the_padding_of_the_stylesheet() {
    let mut w = on_page("Skills");
    press(&mut w, "skill-pruning-guide-more");
    press(&mut w, "skill-pruning-guide-menu:1");
    let panel = by_key(&mut w.rt, "sheet-panel");
    let scrim = by_key(&mut w.rt, "sheet-panel:scrim");
    let width = rule(".sheet > form", "width").replace("min(", "");
    let thread = px(width.split(',').next().unwrap());
    close(panel.w, thread, "the width of the card");
    close(
        (panel.x + panel.w / 2.0) - (scrim.x + scrim.w / 2.0),
        0.0,
        "the card is in the middle",
    );
    close(
        (panel.y + panel.h / 2.0) - (scrim.y + scrim.h / 2.0),
        0.0,
        "the card is in the middle of the height",
    );
    let pad = words(&rule(".sheet > form", "padding"));
    let side = px(&pad[1]);
    let title = by_key(&mut w.rt, "sheet-panel:title");
    close(
        title.x - panel.x,
        side + 1.0,
        "the padding at the side of the card",
    );
    // The kit dialog's title starts at the card's padding, inside its line.
    close(title.y - panel.y, side + 1.0, "the space above the title");
    // The scrim is the page's whole area, with `padding` around the card.
    let edge = px(&rule(".sheet", "padding"));
    assert!(panel.w <= scrim.w - 2.0 * edge + 0.5);
}

#[test]
fn a_connectors_buttons_stay_in_its_tile_with_a_long_name_and_a_narrow_window() {
    let mut w = page_sized((480.0, 700.0));
    press(&mut w, "nav-toggle");
    press(&mut w, "addons");
    quiet(&mut w);
    w.rt.update(|app, _| {
        let bot = app.state.bots.iter_mut().find(|b| b.id == "b2");
        bot.expect("the bot").name = "Quill the keeper of every list ".repeat(2);
    });
    press(&mut w, "addons:connectors:open:docs/summary");
    quiet(&mut w);
    let tile = by_key(&mut w.rt, "connector-docs");
    for key in ["connector-docs-b2-on", "connector-docs-b2-signin"] {
        let at = by_key(&mut w.rt, key);
        assert!(
            at.x >= tile.x + SPACE_4 - 0.01 && at.x + at.w <= tile.x + tile.w - SPACE_4 + 0.01,
            "{key} {at:?} in {tile:?}"
        );
    }
}

#[test]
fn a_narrow_window_keeps_the_card_inside_the_scrim_with_its_padding() {
    let mut w = page_sized((740.0, 700.0));
    press(&mut w, "nav-toggle");
    press(&mut w, "addons");
    quiet(&mut w);
    press(&mut w, "connectors-new");
    let panel = by_key(&mut w.rt, "sheet-panel");
    let scrim = by_key(&mut w.rt, "sheet-panel:scrim");
    let edge = px(&rule(".sheet", "padding"));
    assert!(
        panel.w <= scrim.w - 2.0 * edge + 0.5,
        "the card ({}) is inside the scrim ({}) less its padding {edge}",
        panel.w,
        scrim.w
    );
    assert!(
        panel.h <= scrim.h - 2.0 * edge + 0.5,
        "and not higher than it"
    );
}

#[test]
fn the_blocks_of_the_sheet_are_spaced_as_the_stylesheet_spaces_them() {
    let mut w = on_page("Skills");
    press(&mut w, "skill-pruning-guide-more");
    press(&mut w, "skill-pruning-guide-menu:0");
    quiet(&mut w);
    let (size, line) = body_font();
    let about = by_text_under(
        &mut w.rt,
        "sheet-panel",
        "Explains when and how to prune each kind of tree.",
    );
    let title = by_key(&mut w.rt, "sheet-panel:title");
    // The kit dialog's gap under its title, then the paragraph's margin.
    close(
        about.y - (title.y + title.h),
        SPACE_4 + px(&words(&rule("p", "margin"))[0]),
        "the space under the title",
    );
    // `.sheet h3 { margin-top: space-3 }` over the p's margin below.
    let made = by_text_under(&mut w.rt, "sheet-panel", "Made by");
    close(
        made.y - (about.y + about.h),
        px(&rule(".sheet h3", "margin-top")).max(px(&words(&rule("p", "margin"))[0])),
        "the space over a heading",
    );
    check_text(
        &mut w.rt,
        made,
        "Made by",
        size,
        line,
        "a heading of the sheet",
    );
    let who = by_text_under(
        &mut w.rt,
        "sheet-panel",
        "Maple's copy. Bate cannot tell who made it.",
    );
    close(
        who.y - (made.y + made.h),
        px(&words(&rule("h3", "margin"))[2]).max(px(&words(&rule("p", "margin"))[0])),
        "the space under a heading",
    );
}

#[test]
fn the_actions_of_the_sheet_are_buttons_of_the_stylesheet_at_the_foot_of_the_card() {
    let mut w = on_page("Skills");
    press(&mut w, "skill-pruning-guide-more");
    press(&mut w, "skill-pruning-guide-menu:1");
    let panel = by_key(&mut w.rt, "sheet-panel");
    let go = by_key(&mut w.rt, "sheet-go");
    let cancel = by_key(&mut w.rt, "sheet-cancel");
    close(go.h, native::tokens::FIELD_H, "the action");
    close(cancel.h, go.h, "Cancel");
    close(go.y, cancel.y, "the buttons are in one line");
    close(
        go.x - (cancel.x + cancel.w),
        px(&rule(".actions, .tools, .find", "gap")),
        "the gap between the buttons",
    );
    close(
        (panel.y + panel.h) - (go.y + go.h),
        // The kit dialog pads the card evenly, inside its 1px line.
        px(&words(&rule(".sheet > form", "padding"))[1]) + 1.0,
        "the space under the buttons",
    );
    // Bate's window ends the line with the main button, as macOS does.
    close(
        (panel.x + panel.w) - (go.x + go.w),
        px(&words(&rule(".sheet > form", "padding"))[1]) + 1.0,
        "the buttons end at the padding",
    );
}

#[test]
fn the_fields_of_the_sheet_are_a_label_over_a_box_with_the_gap_of_the_stylesheet() {
    let mut w = on_page("Connectors");
    press(&mut w, "connectors-new");
    let label = by_text(&mut w.rt, "Name");
    let field = by_key(&mut w.rt, "addons:sheet:name:box");
    close(
        field.y - (label.y + label.h),
        px(&rule(".fields.stack label, .fields.stack .field", "gap")),
        "the gap between a label and its box",
    );
    close(field.h, native::tokens::FIELD_H, "the height of a box");
    let panel = by_key(&mut w.rt, "sheet-panel");
    let side = px(&words(&rule(".sheet > form", "padding"))[1]);
    close(
        field.x - panel.x,
        side + 1.0,
        "a box starts at the card's padding",
    );
    close(
        field.w,
        panel.w - 2.0 * (side + 1.0),
        "a box is as wide as the card's content",
    );
    // `Reached` is a select under its label: a box as high as a field's, and as wide.
    let reached = by_key(&mut w.rt, "addons:sheet:type");
    close(reached.h, native::tokens::FIELD_H, "the height of a select");
    close(reached.w, field.w, "a select is as wide as a box");
    // The program's arguments are a box of lines: padding as `textarea` says.
    choose(&mut w, "addons:sheet:type", "by running a program");
    let args = by_key(&mut w.rt, "addons:sheet:args:box");
    assert!(args.h > field.h, "a box of lines is higher than a line");
}

#[test]
fn a_checkbox_row_of_the_sheet_is_as_high_as_a_control() {
    let mut w = on_page("Skills");
    press(&mut w, "skill-pruning-guide-more");
    press(&mut w, "skill-pruning-guide-menu:0");
    quiet(&mut w);
    let row = by_key(&mut w.rt, "sheet-who-b4");
    assert!(
        row.h >= px(&rule(".rows li", "min-height")).min(px(&rule("button", "min-height"))) - 0.5,
        "a row of people is a control high: {}",
        row.h
    );
    let all = by_key(&mut w.rt, "sheet-all");
    close(all.h, px(&rule(SMALL, "min-height")), "Select all");
}

#[test]
fn a_line_parts_what_scrolls_from_the_buttons_under_it() {
    let mut w = on_page("Connectors");
    press(&mut w, "connectors-new");
    quiet(&mut w);
    let body = by_key(&mut w.rt, "sheet-panel-body");
    let line = by_key(&mut w.rt, "sheet-panel-rule");
    let actions = by_key(&mut w.rt, "sheet-actions");
    close(line.h, 1.0, "a hairline");
    close(line.w, body.w, "as wide as what scrolls");
    close(line.y, body.y + body.h, "right under it");
    assert!(actions.y > line.y, "the buttons are under the line");
}
