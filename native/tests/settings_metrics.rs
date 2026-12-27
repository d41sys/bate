//! What the app's Settings draws is as big as the page says: the list of sections, a group, a row of
//! settings, a switch, a button, a field, a code with its Copy, the lines of "Saved", a note and an
//! error are read from the window as it lays out and compared with the rules of
//! `window/ui/src/style.css`, with the tokens put in.

#![cfg(feature = "gui")]

mod common;
mod support;

use common::{px, rule, words};
use native::settings;
use native::window::settle;
use serde_json::json;
use support::*;

/// A group's rows are on the kit's card: its 1px line, then the padding.
const CARD_SIDE: f32 = 17.0;
const CARD_TOP: f32 = 9.0;
use weft_gfx::Cmd;

const PAGE: (f32, f32) = (1568.0, 917.0);

/// `font: var(--size-ui)/var(--leading) ...` of `body`: size and line height.
fn body_font() -> (f32, f32) {
    let font = rule("body", "font");
    let first = words(&font)[0].clone();
    let (size, line) = first.split_once('/').expect("size/line");
    (px(size), px(line))
}

/// The big window, with Settings shown and everything it reads in.
fn shown() -> World {
    let mut w = page_sized(PAGE);
    open(&mut w);
    w
}

fn open(w: &mut World) {
    press(w, "settings");
    settle(&mut w.rt, |a| {
        [
            settings::CHATGPT,
            settings::KEYCHAIN,
            settings::PROVIDER,
            settings::LAN,
            settings::HELPER,
            settings::QUICK,
            settings::UPDATE,
            settings::NOTIFICATIONS,
        ]
        .iter()
        .all(|k| a.state.pages.get(k).is_some())
            && a.state.idle()
    });
    w.rt.finish_rows();
}

fn idle(w: &mut World) {
    settle(&mut w.rt, |a| a.state.idle());
    w.rt.finish_rows();
}

/// `a` and `b` and what is between them, for the group `key`.
fn under(w: &mut World, key: &str, text: &str) -> Bounds {
    by_text_under(&mut w.rt, key, text)
}

/// The size and the line height of the first text drawn at `at`'s corner and the font of the
/// glyphs: the stylesheet's `size` and `line`.
fn is_text(w: &mut World, at: Bounds, text: &str, size: f32, line: f32, what: &str) {
    check_text(&mut w.rt, at, text, size, line, what);
}

/// The origin of the first text drawn inside `at`.
fn first_text_in(w: &mut World, at: Bounds) -> (f32, f32, f32) {
    for cmd in &w.rt.frame().cmds {
        if let Cmd::Text { origin, layout, .. } = cmd
            && origin.x >= at.x - 0.5
            && origin.x <= at.x + at.w
            && origin.y >= at.y - 0.5
            && origin.y <= at.y + at.h
            && let Some(glyph) = layout.glyphs.first()
        {
            return (origin.x, origin.y, glyph.size);
        }
    }
    panic!("no text inside {at:?}");
}

// ---- `.settings` and its list ----

#[test]
fn the_list_of_sections_has_the_width_the_rows_and_the_gap_of_the_stylesheet() {
    let mut w = shown();
    let (size, line) = body_font();
    let nav = by_key(&mut w.rt, "settings-nav");
    let sheet = by_key(&mut w.rt, "sheet");
    let columns = words(&rule(".settings", "grid-template-columns"));
    let nav_w = px(&columns[0]);
    let margin = words(&rule(".settings nav", "margin"));
    let margin_left = px(&margin[3]);
    // The list begins at the margin of `nav`, and is its column and that margin wide.
    // The list and the category are together the column every page has, in the middle of the
    // sheet.
    let column_left = sheet.x + (sheet.w - px("var(--thread-w)")) / 2.0;
    close(nav.x - column_left, margin_left, "the list's left edge");
    close(nav.w, nav_w - margin_left, "the list's width");
    let row_pad = px(&words(&rule(".row", "padding"))[1]);
    let first = by_key(&mut w.rt, "settings-nav-appearance");
    close(
        first.h,
        px(&rule(".row.plain", "min-height")),
        "a row of the list",
    );
    close(first.w, nav.w, "a row is as wide as the list");
    // The words of a row start at the page's edge.
    let words_at = under(&mut w, "settings-nav-appearance", "Appearance");
    close(
        words_at.x,
        column_left,
        "the words of a row start at the title's edge",
    );
    close(words_at.x - first.x, row_pad, "a row's padding");
    is_text(
        &mut w,
        words_at,
        "Appearance",
        size,
        line,
        "a row of the list",
    );
    // The rows are `--space-0` apart.
    let second = by_key(&mut w.rt, "settings-nav-general");
    close(
        second.y - (first.y + first.h),
        px(&rule(".settings nav ul", "gap")),
        "the gap between two rows",
    );
    // The content is a gap from the list, and as wide as a column.
    let group = by_key(&mut w.rt, "group-appearance");
    close(
        group.x - (nav.x + nav.w),
        px(&rule(".settings", "gap")),
        "the gap between the list and the sections",
    );
    close(
        group.x + group.w - column_left,
        px("var(--thread-w)"),
        "the category ends where the column does",
    );
}

#[test]
fn the_first_row_of_the_list_is_centred_on_the_first_heading_and_the_list_stays_in_sight() {
    let mut w = shown();
    let heading = under(&mut w, "group-appearance", "Appearance");
    let first = by_key(&mut w.rt, "settings-nav-appearance");
    let margin_top = px(&words(&rule(".settings nav", "margin"))[0]);
    let (_, leading) = body_font();
    // The list starts `margin_top` below the heading's top, and its first row is a control high.
    close(
        (first.y + first.h / 2.0) - (heading.y + heading.h / 2.0),
        margin_top + px(&rule(".row.plain", "min-height")) / 2.0 - leading / 2.0,
        "the first row against the first heading",
    );
    press(&mut w, "settings-nav-report");
    w.rt.finish_rows();
    let after = by_key(&mut w.rt, "settings-nav-appearance");
    close(
        after.y,
        first.y,
        "the list stays in sight when the page scrolls",
    );
}

// ---- `.group` ----

#[test]
fn a_group_has_the_heading_the_space_and_the_rows_of_the_stylesheet() {
    let mut w = shown();
    let (size, line) = body_font();
    let heading = under(&mut w, "group-appearance", "Appearance");
    is_text(
        &mut w,
        heading,
        "Appearance",
        px(&rule("h2", "font-size")),
        px(&rule("h2", "line-height")),
        "a group's heading",
    );
    // `h2` has `--space-1` under it, and the row has its padding.
    let title = under(&mut w, "group-appearance", "Colours");
    let row_pad = px(&words(&rule(".setting", "padding"))[0]);
    close(
        title.y - (heading.y + heading.h),
        px(&words(&rule(".group > h2", "margin"))[2]) + row_pad + CARD_TOP,
        "the room between a heading and its first row",
    );
    is_text(&mut w, title, "Colours", size, line, "a row's name");
    // The two groups of Other devices are `--space-5` apart.
    let space = px(&words(&rule(".group", "margin-block"))[0]);
    category(&mut w, "devices");
    let (a, b) = (
        by_key(&mut w.rt, "group-devices"),
        by_key(&mut w.rt, "group-paired"),
    );
    close(b.y - (a.y + a.h), space, "the space between the groups");
    category(&mut w, "model");
    // A group is as wide as what the list leaves of the column.
    let sheet = by_key(&mut w.rt, "sheet");
    let group = by_key(&mut w.rt, "group-model");
    close(
        group.x + group.w - sheet.x,
        (sheet.w + px("var(--thread-w)")) / 2.0,
        "a group ends where the column does",
    );
}

// ---- `.setting` ----

#[test]
fn a_row_of_settings_has_the_height_the_lines_and_the_control_at_its_end_of_the_stylesheet() {
    let mut w = shown();
    category(&mut w, "chatgpt");
    let (size, line) = body_font();
    let small_line = px(&rule(".what > small", "line-height"));
    let small_size = px(&rule("small", "font-size"));
    let pad = px(&words(&rule(".setting", "padding"))[0]);
    // Beside its two buttons, the hint of "Signed in" takes two lines: its row is the name, those
    // lines and the padding, if that is more than the row's minimum height.
    let hint_h = 2.0 * small_line;
    let name = under(&mut w, "group-chatgpt", "Signed in");
    is_text(&mut w, name, "Signed in", size, line, "a row's name");
    let hint = under(
        &mut w,
        "group-chatgpt",
        "Every bot runs on your ChatGPT plan, not on the model server.",
    );
    is_text(
        &mut w,
        hint,
        "Every bot runs on your ChatGPT plan, not on the model server.",
        small_size,
        hint_h,
        "a row's small lines",
    );
    close(
        hint.y - (name.y + name.h),
        0.0,
        "the small line follows the name",
    );
    let row_h = (line + hint_h + 2.0 * pad).max(px(&rule(".setting", "min-height")));
    let button = by_key(&mut w.rt, "settings-sign-out");
    let last = by_key(&mut w.rt, "settings-another");
    let group = by_key(&mut w.rt, "group-chatgpt");
    // The controls are at the row's end, and centred on it.
    close(
        last.x + last.w,
        group.x + group.w - CARD_SIDE,
        "the last control is at the row's end",
    );
    let row_top = name.y - pad - ((row_h - (line + hint_h + 2.0 * pad)) / 2.0);
    close(
        button.y + button.h / 2.0,
        row_top + row_h / 2.0,
        "the control is centred on its row",
    );
    // The group's card ends where its row does.
    close(
        group.y + group.h,
        row_top + row_h + CARD_TOP,
        "the row's height",
    );
    // Its gap: the control and the name are a gap apart at least.
    let gap = px(&words(&rule(".setting", "gap"))[1]);
    assert!(
        button.x - (hint.x + hint.w) >= gap - 0.01,
        "the name and the control are {gap} apart at least"
    );
}

#[test]
fn a_field_under_its_title_is_as_wide_as_the_column_and_a_control_high() {
    let mut w = shown();
    category(&mut w, "model");
    let field = by_key(&mut w.rt, "settings:url:box");
    let group = by_key(&mut w.rt, "group-model");
    close(
        field.w,
        group.w - 2.0 * CARD_SIDE,
        "a field with a hint is as wide as the column",
    );
    close(field.h, native::tokens::FIELD_H, "a field");
    // A row's hint is `--space-2` above it (`.setting.wide`'s row gap, which a field with a hint has).
    let hint = under(
        &mut w,
        "group-model",
        "For when you are not signed in to ChatGPT. http:// or https:// with a host, and no user name, password or query.",
    );
    close(
        field.y - (hint.y + hint.h),
        px(&rule(".setting.wide", "row-gap")),
        "the space between the line and the field",
    );
    // Its words are inside the padding the stylesheet gives.
    let pad = words(&rule(
        "input:not([type=checkbox], [type=radio], [type=file], [type=range]), select, textarea",
        "padding",
    ));
    let (x, _, size) = first_text_in(&mut w, field);
    close(x - field.x, px(&pad[1]), "a field's side padding");
    close(size, body_font().0, "a field's font size");
}

#[test]
fn the_buttons_of_a_form_and_of_a_row_have_the_sizes_of_the_stylesheet() {
    let mut w = shown();
    category(&mut w, "chatgpt");
    let (size, _) = body_font();
    let small = "button.small, .setting .control:not(:has(> input:not([type=color], [type=checkbox]), > select)) > button";
    // A button at the end of a row is small by itself.
    let sign_out = by_key(&mut w.rt, "settings-sign-out");
    close(sign_out.h, px(&rule(small, "min-height")), "a small button");
    let (x, _, font) = first_text_in(&mut w, sign_out);
    close(
        x - sign_out.x,
        px(&words(&rule(small, "padding"))[1]),
        "a small button's padding",
    );
    close(
        font,
        px(&rule(small, "font-size")),
        "a small button's font size",
    );
    category(&mut w, "model");
    // The form's own button is a control high, with `--space-3` at its sides.
    let save = by_key(&mut w.rt, "settings-save");
    close(save.h, native::tokens::FIELD_H, "a button");
    let (x, _, font) = first_text_in(&mut w, save);
    close(
        x - save.x,
        px(&words(&rule("button", "padding"))[1]),
        "a button's padding",
    );
    close(font, size, "a button's font size");
    // `.actions` has `--space-2` above and below the buttons, under the last field.
    let key = by_key(&mut w.rt, "settings:key:box");
    let setting_pad = px(&words(&rule(".setting", "padding"))[0]);
    close(
        save.y - (key.y + key.h),
        setting_pad + px(&words(&rule(".group-rows .actions", "padding"))[0]),
        "the room above the buttons",
    );
}

#[test]
fn the_buttons_of_a_row_are_a_gap_apart_and_a_switch_is_as_the_stylesheet_draws_it() {
    let mut w = shown();
    category(&mut w, "quick");
    let gap = px(&rule(".control", "gap"));
    // The shortcut and Clear.
    let shortcut = by_key(&mut w.rt, "settings-shortcut");
    let clear = by_key(&mut w.rt, "settings-shortcut-clear");
    close(
        clear.x - (shortcut.x + shortcut.w),
        gap,
        "the gap between buttons of a row",
    );
    close(shortcut.h, clear.h, "the buttons of a row");
    // A switch is `--switch-w` by `--switch-h`; its knob is the kit's, the same gap from the
    // track's edge above, below and at the end it is at.
    let (switch_w, switch_h) = (
        px(&rule("input[role=switch]", "width")),
        px(&rule("input[role=switch]", "height")),
    );
    for (key, on, at) in [
        ("settings-lan", true, "devices"),
        ("settings-screenshot", false, "quick"),
    ] {
        category(&mut w, at);
        let switch = by_key(&mut w.rt, key);
        close(switch.w, switch_w, "a switch's width");
        close(switch.h, switch_h, "a switch's height");
        let knob = by_key(&mut w.rt, &format!("{key}:knob"));
        let gap = (switch_h - knob.h) / 2.0;
        assert!(gap >= 1.0, "the knob is inside the track: {knob:?}");
        close(knob.w, knob.h, "the knob is round");
        close(knob.y - switch.y, gap, "a knob's top");
        let at = if on { switch_w - gap - knob.w } else { gap };
        close(knob.x - switch.x, at, "a knob's place");
    }
}

// ---- `.codeblock` ----

#[test]
fn a_code_has_the_padding_the_words_and_the_copy_button_of_the_stylesheet() {
    let mut w = shown();
    category(&mut w, "devices");
    let (_, line) = body_font();
    let print = "AB:12:CD:34:EF:56:AB:12:CD:34:EF:56:AB:12:CD:34";
    let words_at = under(&mut w, "group-devices", print);
    let copy = by_key(&mut w.rt, "copy-fingerprint");
    let group = by_key(&mut w.rt, "group-devices");
    let pre = words(&rule("pre", "padding"));
    let (pad_y, pad_x) = (px(&pre[0]), px(&pre[1]));
    // `code`'s size: `max(.92em, --size-small)` of 13 is 12.
    let size = (0.92_f32 * body_font().0).max(px(&rule("small", "font-size")));
    is_text(&mut w, words_at, print, size, line, "a code's words");
    close(
        words_at.x - group.x,
        pad_x + CARD_SIDE,
        "the code's side padding",
    );
    // The box is the line and the padding high, and `.codeblock` has a margin round it.
    let hint = under(
        &mut w,
        "group-devices",
        "The browser warns about the certificate. Go on only if it shows this.",
    );
    let margin = px(&words(&rule(".codeblock", "margin"))[0]);
    close(
        words_at.y - (hint.y + hint.h),
        px(&rule(".setting.wide", "row-gap")) + margin + pad_y,
        "the room above a code's words",
    );
    // Copy is a small button at the end, `--space-2` after the box.
    close(
        copy.h,
        px(&rule(
            "button.small, .setting .control:not(:has(> input:not([type=color], [type=checkbox]), > select)) > button",
            "min-height",
        )),
        "Copy",
    );
    close(
        copy.x + copy.w,
        group.x + group.w - CARD_SIDE,
        "Copy is at the end of the row",
    );
    let gap = px(&rule(".codeblock", "gap"));
    let box_right = copy.x - gap;
    assert!(
        words_at.x + words_at.w + pad_x <= box_right + 0.01,
        "the box ends {gap} before Copy"
    );
    // The box's height: a line and its padding, which Copy is centred on.
    close(
        copy.y + copy.h / 2.0,
        words_at.y - pad_y + (line + 2.0 * pad_y) / 2.0,
        "Copy is centred on the box",
    );
}

// ---- `.saved`, `.note`, `.error` ----

#[test]
fn saved_is_small_and_sits_before_the_control_it_saved() {
    let mut w = shown();
    choose(&mut w, "settings-look", "Dark");
    w.rt.finish_rows();
    let saved = by_text(&mut w.rt, "✓ Saved");
    let (_, line) = body_font();
    check_text(
        &mut w.rt,
        saved,
        "✓ Saved",
        px(&rule(".saved", "font-size")),
        line,
        "Saved",
    );
    let first = by_key(&mut w.rt, "settings-look");
    close(
        first.x - (saved.x + saved.w),
        px(&rule(".control", "gap")),
        "the gap between Saved and the control",
    );
}

#[test]
fn a_note_and_an_error_are_the_size_and_have_the_room_of_the_stylesheet() {
    let mut w = page_sized(PAGE);
    w.service.answer("get_keychain", json!({"refused": true}));
    w.service.refuse(
        "export_report",
        "export_failed",
        "the folder cannot be written",
    );
    open(&mut w);
    settle(&mut w.rt, |a| {
        a.state.pages.get(settings::KEYCHAIN) == Some(&json!({"refused": true})) && a.state.idle()
    });
    w.rt.finish_rows();
    category(&mut w, "chatgpt");
    // `.group-rows > .note`: the small size and line, `--space-2` above and below as a `p`.
    let note = under(
        &mut w,
        "group-chatgpt",
        "Bate asks macOS again only when you say so.",
    );
    is_text(
        &mut w,
        note,
        "Bate asks macOS again only when you say so.",
        px(&rule(".group-rows > .note", "font-size")),
        px(&rule(".group-rows > .note", "line-height")),
        "a note",
    );
    let ask = by_key(&mut w.rt, "settings-ask-keychain");
    close(
        ask.h,
        px(&rule(
            "button.small, .setting .control:not(:has(> input:not([type=color], [type=checkbox]), > select)) > button",
            "min-height",
        )),
        "the button of the note",
    );
    // `.group-rows > p` has `--space-2` of padding above: the note is that far under `h2`'s margin.
    let heading = under(&mut w, "group-chatgpt", "ChatGPT");
    let pad = px(&words(&rule(".group-rows > p", "padding"))[0]);
    close(
        ask.y - (heading.y + heading.h),
        px(&words(&rule(".group > h2", "margin"))[2]) + pad + CARD_TOP,
        "the room above a note",
    );
    close(
        (note.y + note.h / 2.0) - (ask.y + ask.h / 2.0),
        0.0,
        "the words of a note are centred on its button",
    );
    // An error is a `p` of the group's own: the body's size and line with `--space-2` of padding
    // above and below, which the line's box has in it, under the row before it.
    category(&mut w, "report");
    press(&mut w, "settings-report");
    idle(&mut w);
    let (size, line) = body_font();
    let error = by_text_containing(&mut w, "group-report", "the folder cannot be written");
    close(error.h, line + 2.0 * pad, "an error with its padding");
    let inside = Bounds {
        y: error.y + pad,
        h: line,
        ..error
    };
    is_text(
        &mut w,
        inside,
        "the folder cannot be written",
        size,
        line,
        "an error",
    );
    let row_title = under(&mut w, "group-report", "Logs and a summary of the settings");
    let row_pad = px(&words(&rule(".setting", "padding"))[0]);
    let small_line = px(&rule(".what > small", "line-height"));
    let row_bottom = row_title.y - row_pad + (line + small_line + 2.0 * row_pad);
    close(error.y - row_bottom, 0.0, "the error is under its row");
}

/// The node under `key` whose text has `part` in it.
fn by_text_containing(w: &mut World, key: &str, part: &str) -> Bounds {
    let tree = w.rt.tree();
    let within = find(&tree, &|n| n["key"] == key).unwrap_or_else(|| panic!("no element `{key}`"));
    let node = find(within, &|n| {
        n["text"].as_str().is_some_and(|t| t.contains(part))
    })
    .unwrap_or_else(|| panic!("no text with `{part}` in `{key}`"));
    bounds_of(node)
}

#[test]
fn the_path_of_a_report_is_a_line_of_the_groups_own_with_its_path_as_code() {
    let mut w = shown();
    category(&mut w, "report");
    let (_, line) = body_font();
    let row_pad = px(&words(&rule(".setting", "padding"))[0]);
    let small_line = px(&rule(".what > small", "line-height"));
    press(&mut w, "settings-report");
    idle(&mut w);
    let pad = px(&words(&rule(".group-rows > p", "padding"))[0]);
    let said = by_text_containing(&mut w, "group-report", "/exports/report.zip");
    let title = under(&mut w, "group-report", "Logs and a summary of the settings");
    let row_bottom = title.y - row_pad + (line + small_line + 2.0 * row_pad);
    // It is a `p`: the body's line with `--space-2` above and below, in the box it has.
    close(said.y - row_bottom, 0.0, "the line is under its row");
    // The mono font's own metrics make weft's line box up to a pixel taller than `line-height`.
    let extra = said.h - (line + 2.0 * pad);
    assert!(
        (0.0..=1.0).contains(&extra),
        "a line of the group's own, with its padding: {extra} more than the stylesheet's"
    );
    let sizes = font_sizes(
        &mut w.rt,
        Bounds {
            y: said.y + pad,
            h: line,
            ..said
        },
    );
    assert!(
        !sizes.is_empty() && sizes.iter().all(|s| (s - body_font().0).abs() < 0.01),
        "its words start at the body's size: {sizes:?}"
    );
}

#[test]
fn a_short_window_scrolls_the_categories_so_that_the_last_can_be_pressed() {
    let mut w = shown();
    w.rt.resize((900.0, 520.0), 1.0);
    w.rt.finish_rows();
    assert!(
        by_key(&mut w.rt, "settings-nav-report").y > 520.0,
        "the window is too short for the whole list"
    );
    assert!(w.rt.scroll_by("settings-nav", 0.0, 1000.0));
    w.rt.finish_rows();
    let last = by_key(&mut w.rt, "settings-nav-report");
    assert!(last.y + last.h <= 520.0, "{last:?}");
}
