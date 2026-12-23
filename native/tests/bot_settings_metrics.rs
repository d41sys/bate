//! A bot's Settings is as big as the page says: groups, rows, controls, the icon picker, the
//! switch, the "Saved" and the list rows are read from the window as it lays out and compared
//! with the rules of `window/ui/src/style.css`, with the tokens put in. (`.field` is not used by
//! this page.)

#![cfg(feature = "gui")]

mod bot_settings_world;
mod common;
mod support;

use bot_settings_world::*;
use common::{px, rule, words};
use support::*;

/// A group's rows are on the kit's card: its 1px line, then the padding.
const CARD_SIDE: f32 = 17.0;
const CARD_TOP: f32 = 9.0;

/// `font: var(--size-ui)/var(--leading) ...` of `body`: size and line height.
fn body_font() -> (f32, f32) {
    let font = rule("body", "font");
    let first = words(&font)[0].clone();
    let (size, line) = first.split_once('/').expect("size/line");
    (px(size), px(line))
}

/// Settings of Maple, on a window as wide as the page's tests use.
fn maple() -> World {
    settings("b1")
}

#[test]
fn a_group_has_its_margin_above_it_and_its_heading_is_the_h2_of_the_stylesheet() {
    let mut w = maple();
    let margin = rule(".group", "margin-block");
    let above = px(&words(&margin)[0]);
    let heading = rule("h2", "font-size");
    let (size, line) = (px(&heading), px(&rule("h2", "line-height")));
    let below = px(&words(&rule(".group > h2", "margin"))[2]);
    // One group ends where the next one's margin begins.
    let (a, b) = (
        by_key(&mut w.rt, "group-pause"),
        by_key(&mut w.rt, "group-bot"),
    );
    close(b.y - (a.y + a.h), above, "the margin above a group");
    // The first group is below the header by the same margin (`main` has no other padding above).
    let scroller = by_key(&mut w.rt, "bot-settings");
    close(
        a.y - scroller.y,
        above,
        "the first group's margin below the header",
    );
    // The heading is the first line of its group, and the first row is under it.
    let title = by_text_under(&mut w.rt, "group-tokens", "Tokens");
    let group = by_key(&mut w.rt, "group-tokens");
    close(title.y, group.y, "the heading is at the top of its group");
    check_text(&mut w.rt, title, "Tokens", size, line, "a group's heading");
    let first = by_text_under(&mut w.rt, "group-tokens", "Used today");
    // Under the heading: its margin, then the row's padding (a row with a hint is taller than its
    // minimum, so its text starts at the padding).
    close(
        first.y,
        title.y + title.h + below + px(&words(&rule(".setting", "padding"))[0]) + CARD_TOP,
        "the first row under a heading",
    );
}

#[test]
fn a_setting_has_the_height_the_padding_and_the_lines_of_the_stylesheet() {
    let mut w = maple();
    let min = px(&rule(".setting", "min-height"));
    let pad = px(&words(&rule(".setting", "padding"))[0]);
    let (body, leading) = body_font();
    // Rows with no hint are as tall as the minimum, or as their control with the padding: these
    // have a select, which is `--control-h` high (`.setting` has `box-sizing: border-box`).
    let selector =
        "input:not([type=checkbox], [type=radio], [type=file], [type=range]), select, textarea";
    let tall = min.max(px(&rule(selector, "min-height")) + 2.0 * pad);
    let (read, change, run) = (
        by_text(&mut w.rt, "Read files"),
        by_text(&mut w.rt, "Change files"),
        by_text(&mut w.rt, "Run commands"),
    );
    close(change.y - read.y, tall, "a row without a hint");
    close(run.y - change.y, tall, "a row without a hint");
    check_text(
        &mut w.rt,
        read,
        "Read files",
        body,
        leading,
        "a setting's title",
    );
    // The title is centred in the row.
    let row_top = read.y - (tall - read.h) / 2.0;
    let heading = by_text_under(&mut w.rt, "group-may", "What the bot may do");
    close(
        row_top,
        heading.y + heading.h + px(&words(&rule(".group > h2", "margin"))[2]) + CARD_TOP,
        "the first row begins under the heading",
    );
    // A hint is the small line under the title, with nothing between.
    let title = by_text(&mut w.rt, "Used today");
    let hint = by_text(
        &mut w.rt,
        "Input 182,000 (120,000 from the cache), output 6,400.",
    );
    close(
        hint.y,
        title.y + title.h,
        "the hint is right under the title",
    );
    check_text(
        &mut w.rt,
        hint,
        "Input 182,000 (120,000 from the cache), output 6,400.",
        px("var(--size-small)"),
        px(&rule(".what > small", "line-height")),
        "a setting's hint",
    );
    // A title and a hint are taller than the minimum: the row is padding, title, hint, padding.
    let next = by_text(&mut w.rt, "Used this month");
    close(
        next.y - title.y,
        pad + title.h + hint.h + pad,
        "a row that is taller than the minimum",
    );
    // The control is at the row's end, and a number box is `.short` wide.
    let group = by_key(&mut w.rt, "group-tokens");
    let day = by_key(&mut w.rt, &format!("{}:box", k("b1", "limit-day")));
    close(
        day.x + day.w,
        group.x + group.w - CARD_SIDE,
        "the control is at the end of the row",
    );
    close(
        day.w,
        px(&rule(".control > input.short", "width")),
        "a short box",
    );
    close(day.h, px("var(--control-h)"), "a box's height");
    // The title and the control are `gap` apart at least, and the row is a grid of two columns.
    let gap = px(&words(&rule(".setting", "gap"))[1]);
    let title = by_text(&mut w.rt, "Limit per day");
    let hint = by_text(
        &mut w.rt,
        "Input and output tokens, counted from midnight. Empty: no limit.",
    );
    assert!(
        day.x - (title.x + title.w).max(hint.x + hint.w) >= gap - 0.01,
        "the control is at least {gap} from the title"
    );
}

#[test]
fn a_wide_setting_has_its_control_under_its_title_a_row_gap_below() {
    let mut w = settings("b5");
    let gap = px(&rule(".setting.wide", "row-gap"));
    let hint = by_text(
        &mut w.rt,
        "One host per line: example.com, *.example.com (its subdomains), 10.0.0.5:8080. Without a port, 80 and 443. The hosts of the bot's project are added. A tool that ignores the proxy Bate sets cannot connect. The bot's model is reached as before. Needs the folder limit (not the whole disk).",
    );
    let hosts = by_key(&mut w.rt, &format!("{}:box", k("b5", "hosts")));
    // A hint of one or two lines: the control is under its last line.
    let lines = (hint.h / px(&rule(".what > small", "line-height"))).round();
    assert!(lines >= 1.0);
    close(
        hosts.y - (hint.y + hint.h),
        gap,
        "the control under the hint",
    );
    // The texts of a wide setting have the whole width of the column.
    let group = by_key(&mut w.rt, "group-files");
    assert!(hint.w <= group.w + 0.01);
    let mut w = maple();
    let area = by_key(&mut w.rt, &format!("{}:box", k("b1", "instructions")));
    let column = by_key(&mut w.rt, "group-bot");
    close(
        area.w,
        column.w - 2.0 * CARD_SIDE,
        "a text area has the row's whole width",
    );
}

#[test]
fn a_select_is_a_box_of_the_controls_width_and_height_at_the_end_of_its_row() {
    let mut w = maple();
    let width = px(&rule(
        ".control > :where(input:not([type=checkbox], [type=radio], [type=color], [type=range]), select)",
        "width",
    ));
    let selector =
        "input:not([type=checkbox], [type=radio], [type=file], [type=range]), select, textarea";
    let group = by_key(&mut w.rt, "group-check");
    for (name, shown) in [
        ("check", "Bot Quill"),
        ("perm-connector", "read-only tools without asking"),
        ("limit-stops", "Unattended work"),
    ] {
        let key = k("b1", name);
        let select = by_key(&mut w.rt, &key);
        let column = by_key(
            &mut w.rt,
            if name == "check" {
                "group-check"
            } else if name == "limit-stops" {
                "group-tokens"
            } else {
                "group-may"
            },
        );
        close(
            select.x + select.w,
            column.x + column.w - CARD_SIDE,
            &format!("{name} is at the end of its row"),
        );
        // Words that do not fit in it make it wider: they are not cut.
        assert!(select.w >= width - 0.01, "the width of {name}");
        if name != "perm-connector" {
            close(select.w, width, &format!("the width of {name}"));
        }
        close(
            select.h,
            px(&rule(selector, "min-height")),
            &format!("the height of {name}"),
        );
        // `weft_kit::Select` reserves right padding (`--space-3` = 12) + 15 px chevron + `--space-2` (8) gap = 35 px.
        let words_at = by_text_under(&mut w.rt, &key, shown);
        close(
            select.x + select.w - (words_at.x + words_at.w),
            35.0,
            &format!("the padding after the words of {name}"),
        );
    }
    assert!(group.w > width);
    // Pressed, its list opens under it, at least as wide as it is.
    let key = k("b1", "check");
    let select = by_key(&mut w.rt, &key);
    press(&mut w, &key);
    let list = by_key(&mut w.rt, &format!("{key}:list"));
    assert!(
        list.w >= select.w - 0.01,
        "the list is as wide as the select"
    );
    let (below, above) = (
        list.y >= select.y + select.h - 0.01,
        list.y + list.h <= select.y + 0.01,
    );
    assert!(
        below || above,
        "the list opens beside it: {select:?} {list:?}"
    );
    close(list.x, select.x, "the list starts where the select does");
}

#[test]
fn a_text_area_and_a_box_have_the_height_and_the_padding_of_the_stylesheet() {
    let mut w = maple();
    let lines = 6.0;
    let pad = px(&words(&rule("textarea", "padding"))[0]);
    let line = px(&rule("textarea", "line-height"));
    let area = by_key(&mut w.rt, &format!("{}:box", k("b1", "instructions")));
    close(
        area.h,
        lines * line + 2.0 * pad,
        "six lines of the text area (rows=6)",
    );
    let name = by_key(&mut w.rt, &format!("{}:box", k("b1", "name")));
    let selector =
        "input:not([type=checkbox], [type=radio], [type=file], [type=range]), select, textarea";
    close(name.h, px(&rule(selector, "min-height")), "a one-line box");
    // The hosts' box has four lines.
    let mut w = settings("b5");
    let hosts = by_key(&mut w.rt, &format!("{}:box", k("b5", "hosts")));
    close(
        hosts.h,
        4.0 * line + 2.0 * pad,
        "four lines of the hosts' box (rows=4)",
    );
}

#[test]
fn the_icon_picker_is_a_wrapping_row_of_square_cells_with_the_stylesheets_gap() {
    let mut w = maple();
    let gap = px(&rule(".icon-picker", "gap"));
    let side = px(&rule(".icon-picker > span", "width"));
    close(
        side,
        px(&rule(".icon-picker > span", "height")),
        "the cell is square",
    );
    let names: Vec<String> = native::avatars::names().map(str::to_owned).collect();
    let letter = by_key(&mut w.rt, &k("b1", "icon-letter"));
    let first = by_key(&mut w.rt, &k("b1", &format!("icon-{}", names[0])));
    let second = by_key(&mut w.rt, &k("b1", &format!("icon-{}", names[1])));
    for cell in [letter, first, second] {
        close(cell.w, side, "a cell's width");
        close(cell.h, side, "a cell's height");
    }
    close(
        first.x - (letter.x + letter.w),
        gap,
        "the gap between cells",
    );
    close(second.x - (first.x + first.w), gap, "the gap between cells");
    // It wraps: the cells after the last that fit go on a second line, a gap lower.
    let mut lines = std::collections::BTreeSet::new();
    let (mut left, mut right) = (f32::MAX, 0.0f32);
    let picker = by_key(&mut w.rt, &k("b1", "icons"));
    for name in std::iter::once("letter").chain(names.iter().map(String::as_str)) {
        let cell = by_key(&mut w.rt, &k("b1", &format!("icon-{name}")));
        lines.insert((cell.y * 100.0) as i64);
        left = left.min(cell.x);
        right = right.max(cell.x + cell.w);
    }
    assert_eq!(lines.len(), 2, "26 cells wrap in two lines");
    assert!(right <= picker.x + picker.w + 0.01 && left >= picker.x - 0.01);
    let ys: Vec<f32> = lines.iter().map(|y| *y as f32 / 100.0).collect();
    close(ys[1] - ys[0], side + gap, "the line gap is the gap");
}

#[test]
fn a_switch_is_as_big_as_the_stylesheets_and_ends_its_row() {
    let mut w = maple();
    let on = by_key(&mut w.rt, &k("b1", "search"));
    let off = by_key(&mut w.rt, &k("b1", "disk"));
    for switch in [on, off] {
        close(
            switch.w,
            px(&rule("input[role=switch]", "width")),
            "the switch's width",
        );
        close(
            switch.h,
            px(&rule("input[role=switch]", "height")),
            "the switch's height",
        );
    }
    let group = by_key(&mut w.rt, "group-files");
    close(
        off.x + off.w,
        group.x + group.w - CARD_SIDE,
        "a switch is at the end of its row",
    );
    // Its row is as tall as the minimum when it has no hint.
    let hosts = by_text(
        &mut w.rt,
        "Commands reach only these hosts (otherwise any host)",
    );
    let disk = by_text(&mut w.rt, "Whole disk (otherwise only the bot's folder)");
    close(
        hosts.y - disk.y,
        px(&rule(".setting", "min-height")),
        "a switch row",
    );
}

#[test]
fn saved_is_the_small_quiet_line_of_the_stylesheet() {
    let mut w = maple();
    press(&mut w, &k("b1", "paused"));
    bot_is(&mut w, |b| b.paused);
    saved(&mut w, &k("b1", "paused"));
    native::window::settle(&mut w.rt, |a| a.state.idle());
    w.rt.finish_rows();
    let at = by_text(&mut w.rt, "✓ Saved");
    let size = px(&rule(".saved", "font-size"));
    let (_, leading) = body_font();
    check_text(&mut w.rt, at, "✓ Saved", size, leading, ".saved");
}

#[test]
fn the_rows_of_a_list_have_the_minimum_and_the_padding_of_the_stylesheet_without_a_fill_or_side_padding()
 {
    let mut w = maple();
    press(&mut w, &k("b1", "export"));
    saved(&mut w, &k("b1", "export"));
    let row = by_key(&mut w.rt, &k("b1", "export-check-0"));
    let group = by_key(&mut w.rt, "group-export");
    let min = px(&rule(".rows li", "min-height"));
    let pad = px(&words(&rule(".rows li", "padding"))[0]);
    let (_, line) = body_font();
    close(row.h, min.max(line + 2.0 * pad), ".rows li");
    close(
        row.x,
        group.x + CARD_SIDE,
        ".group-rows .rows li has no padding at its sides",
    );
    close(
        row.w,
        group.w - 2.0 * CARD_SIDE,
        "a list row has the column's width",
    );
    let gap = px(&words(&rule(".rows li", "gap"))[0]);
    assert!(gap > 0.0);
}

#[test]
fn the_page_is_the_thread_wide_column_and_scrolls_under_its_header() {
    let mut w = maple();
    let scroller = by_key(&mut w.rt, "bot-settings");
    let group = by_key(&mut w.rt, "group-pause");
    let max = px("var(--thread-w)");
    assert!(group.w <= max + 0.01, "the column is at most {max} wide");
    let tree = w.rt.tree();
    let header = find(&tree, &|n| n["key"] == "header")
        .map(bounds_of)
        .expect("the header");
    close(
        scroller.y,
        header.y + header.h,
        "the page is under the header",
    );
}

/// `textarea { resize: vertical }`: a text area of a form has the handle at its corner, and is
/// dragged taller or as short as `min-height`, a control. It stays as it was dragged to.
#[test]
fn a_text_area_has_the_handle_of_the_stylesheet_and_is_no_shorter_than_a_control() {
    assert_eq!(rule("textarea", "resize"), "vertical");
    let selector =
        "input:not([type=checkbox], [type=radio], [type=file], [type=range]), select, textarea";
    let least = px(&rule(selector, "min-height"));
    let mut w = maple();
    let key = k("b1", "instructions");
    let grip = format!("{key}/grip");
    let before = by_key(&mut w.rt, &key);
    let at = w.rt.rect_of(&grip).expect("the handle");
    let (x, y) = (at.x + at.w / 2.0, at.y + at.h / 2.0);
    assert!(
        at.x + at.w <= before.x + before.w && at.y + at.h <= before.y + before.h,
        "the handle is in the corner: {at:?} in {before:?}"
    );

    w.rt.pointer_down(x, y);
    w.rt.pointer_move(x, y + 90.0);
    w.rt.pointer_up(x, y + 90.0);
    close(
        by_key(&mut w.rt, &key).h,
        before.h + 90.0,
        "dragged 90 px taller",
    );
    // The row under it moved with it, and it stays so when the page is drawn again.
    w.rt.update(|_, _| {});
    close(by_key(&mut w.rt, &key).h, before.h + 90.0, "kept");

    let at = w.rt.rect_of(&grip).expect("the handle");
    let (x, y) = (at.x + at.w / 2.0, at.y + at.h / 2.0);
    w.rt.pointer_down(x, y);
    w.rt.pointer_move(x, y - 900.0);
    w.rt.pointer_up(x, y - 900.0);
    close(
        by_key(&mut w.rt, &key).h,
        least,
        "no shorter than `min-height`",
    );
}

/// The message box has `resize: none`, as the Quick Ask box does: no handle.
#[test]
fn the_message_box_has_no_handle() {
    assert_eq!(rule(".composer textarea", "resize"), "none");
    assert_eq!(rule(".quick textarea", "resize"), "none");
    let mut w = opened("b1");
    assert!(has_key(&mut w.rt, native::app::COMPOSER));
    assert!(
        w.rt.rect_of(&format!("{}/grip", native::app::COMPOSER))
            .is_none()
    );
}
