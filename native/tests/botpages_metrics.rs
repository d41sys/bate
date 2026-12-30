//! What the pages of a bot's Routines, Memory, Channels and the mail above its conversation draw is
//! as big as the stylesheet says: the rules of `.rows li`, `.head`, `.versions`, `.deleted`,
//! `.mail`, `.check`, `.badge`, `h2` and the form's labels, with the tokens put in, are compared
//! with the window as it lays out.

#![cfg(feature = "gui")]

mod common;
mod support;

use common::{pad2, px, rule, words};
use native::app::{App, picture_now};
use native::botpages_made_up::install;
use native::bridge::Bridge;
use native::fixture::{Data, Fixture};
use native::window::{runtime, settle};
use native::zone::Zone;
use support::*;

const PAGE: (f32, f32) = (1568.0, 917.0);

/// The window at `size` on the made-up world with `bot` opened, on page number `item` of its menu
/// (none: its conversation).
fn on(size: (f32, f32), bot: &str, item: Option<usize>) -> World {
    let service = Fixture::start(Data::sample());
    install(&service);
    let app = App::new(
        Bridge::start(service.socket().to_path_buf()),
        Zone::Fixed(0),
        Some(picture_now()),
        None,
    );
    let mut rt = runtime(app, size, 1.0, false);
    settle(&mut rt, |a| {
        a.connected()
            && !a.state.bots.is_empty()
            && !a.state.projects.is_empty()
            && a.state.attention.is_some()
    });
    // Nothing slides into its place: the sizes are those of the layout.
    rt.set_reduced_motion(true);
    let mut w = World { rt, service };
    assert!(w.rt.press_key(&format!("bot-{bot}")));
    let id = bot.to_owned();
    settle(&mut w.rt, move |a| {
        a.state.loaded && a.state.open.as_ref().is_some_and(|o| o.bot == id) && a.state.idle()
    });
    w.rt.finish_rows();
    if let Some(item) = item {
        go_page(&mut w, item);
        quiet(&mut w);
    }
    w
}

fn quiet(w: &mut World) {
    settle(&mut w.rt, |a| a.state.idle());
    w.rt.finish_rows();
}

fn right(b: Bounds) -> f32 {
    b.x + b.w
}

fn bottom(b: Bounds) -> f32 {
    b.y + b.h
}

fn token(name: &str) -> f32 {
    px(&format!("var(--{name})"))
}

/// The size and line height `body` sets, which every element inherits.
fn body_font() -> (f32, f32) {
    let font = rule("body", "font");
    let first = words(&font)[0].clone();
    let (size, line) = first.split_once('/').expect("size/line");
    (px(size), px(line))
}

// ---- Routines ----

#[test]
fn a_routines_tile_has_the_padding_the_lines_and_the_gap_of_the_stylesheet() {
    let mut w = on(PAGE, "b1", Some(1));
    let tile = by_key(&mut w.rt, "routine-r1");
    let (pad_y, pad_x) = pad2(".rows li");
    let min = px(&rule(".rows li", "min-height"));
    assert!(tile.h >= min);
    let title = by_text_under(&mut w.rt, "routine-r1", "Morning digest");
    close(title.x - tile.x, pad_x, ".rows li padding-left");
    close(title.y - tile.y, pad_y, ".rows li padding-top");
    let (_, leading) = body_font();
    let small = token("size-small");
    let small_line = token("leading-small");
    for line in ["Every day at 08:00, this Mac's time", "Used 18,840 tokens"] {
        let at = by_text_under(&mut w.rt, "routine-r1", line);
        check_text(&mut w.rt, at, line, small, small_line, ".what > small");
    }
    // The lines are one under the other with no gap, and the title is the page's strong line.
    let (first, second) = (
        by_text_under(
            &mut w.rt,
            "routine-r1",
            "Every day at 08:00, this Mac's time",
        ),
        by_text_under(&mut w.rt, "routine-r1", "Used 18,840 tokens"),
    );
    assert!(second.y > first.y);
    check_text(
        &mut w.rt,
        title,
        "Morning digest",
        token("size-ui"),
        leading,
        ".rows li strong",
    );
    // Past runs: a gap of the tile's own under what the tile says.
    let last = by_text_under(
        &mut w.rt,
        "routine-r1",
        "From a paired chat: write /run Morning digest",
    );
    let runs = by_key(&mut w.rt, "routines:b1:runs-open:r1/summary");
    close(
        runs.y - bottom(last),
        px(&rule(".rows li", "gap")),
        ".rows li gap before its details",
    );
    let summary = by_text_under(&mut w.rt, "routine-r1", "Past runs");
    check_text(
        &mut w.rt,
        summary,
        "Past runs",
        small,
        leading,
        ".rows li > details > summary",
    );
    // The tiles are a gap apart.
    let next = by_key(&mut w.rt, "routine-r2");
    close(next.y - bottom(tile), token("space-2"), ".rows gap");
    close(tile.w, next.w, "the tiles are as wide as the list");
}

#[test]
fn a_later_turns_tile_is_as_tall_as_its_two_lines_and_its_padding() {
    let mut w = on(PAGE, "b1", Some(1));
    let (pad_y, pad_x) = pad2(".rows li");
    let (_, leading) = body_font();
    let (first, second) = (by_key(&mut w.rt, "later-1"), by_key(&mut w.rt, "later-2"));
    close(
        first.h,
        2.0 * pad_y + leading + native::tokens::NAME_GAP + token("leading-small"),
        ".rows li height of two lines",
    );
    close(second.y - bottom(first), token("space-2"), ".rows gap");
    let button = by_key(&mut w.rt, "later-1-cancel");
    close(
        button.h,
        token("control-h-small"),
        "button.small min-height",
    );
    close(
        right(first) - right(button),
        pad_x,
        ".rows li padding-right",
    );
    let at = by_text_under(&mut w.rt, "later-1-cancel", "Cancel");
    close(at.x - button.x, token("space-2"), "button.small padding");
    let note = by_text_under(&mut w.rt, "later-1", "Ask whether the jam has set.");
    check_text(
        &mut w.rt,
        note,
        "Ask whether the jam has set.",
        token("size-small"),
        token("leading-small"),
        ".what > small",
    );
}

#[test]
fn the_buttons_of_a_routine_are_a_gap_apart_and_the_switch_has_its_least_width() {
    let mut w = on(PAGE, "b1", Some(1));
    let (test, on_, more) = (
        by_key(&mut w.rt, "routine-r1-test"),
        by_key(&mut w.rt, "routine-r1-on"),
        by_key(&mut w.rt, "routine-r1-more"),
    );
    let gap = px(&rule(".actions, .tools, .find", "gap"));
    close(on_.x - right(test), gap, ".actions gap before the switch");
    close(more.x - right(on_), gap, ".actions gap before the menu");
    close(test.h, token("control-h-small"), "button.small min-height");
    close(
        more.h,
        native::tokens::FIELD_H,
        "the menu button is a control high",
    );
    assert!(
        on_.w >= token("switch-w") + token("space-2"),
        "the switch label is at least the switch and its gap: {}",
        on_.w
    );
    let tile = by_key(&mut w.rt, "routine-r1");
    close(
        right(tile) - right(more),
        pad2(".rows li").1,
        ".rows li padding-right",
    );
}

#[test]
fn a_badge_has_the_size_and_weight_of_the_stylesheet() {
    let mut w = on(PAGE, "b1", Some(1));
    // Only a run that needs a look has a badge.
    w.service.answer(
        "list_routines",
        serde_json::json!({"routines": [{"id": "r1", "name": "Morning digest", "prompt": "x",
            "enabled": true, "webhook": false, "chat": false,
            "lastRun": {"atMs": picture_now(), "outcome": "failed"}}]}),
    );
    w.service
        .send(serde_json::json!({"type": "routines_changed", "bot": "b1"}));
    settle(&mut w.rt, |a| a.state.idle());
    let asked = std::time::Instant::now();
    while !texts(&mut w.rt).iter().any(|t| t == "Failed") {
        assert!(asked.elapsed().as_secs() < 10, "{:?}", texts(&mut w.rt));
        native::window::rest(&mut w.rt);
    }
    let sent = by_text_under(&mut w.rt, "routine-r1", "Failed");
    // `weft_kit::Badge` renders compact pill labels at `t.text.xs.size` (12 px) with natural line height.
    check_text(
        &mut w.rt,
        sent,
        "Failed",
        token("size-small"),
        sent.h,
        ".badge",
    );
    assert!(
        (14.0..=18.0).contains(&sent.h),
        "compact weft-kit badge line height: {}",
        sent.h
    );
    let pad = words(&rule(".badge", "padding"));
    let title = by_text_under(&mut w.rt, "routine-r1", "Morning digest");
    // The badge follows the name by the width of a gap in its line.
    assert!(sent.x > right(title));
    assert_eq!(px(&pad[1]), token("space-2"));
    assert_eq!(rule(".badge", "border-radius"), "var(--radius-s)");
}

// ---- The routine dialog ----

#[test]
fn the_dialog_is_a_thread_wide_card_with_the_forms_margins_and_the_prompts_four_rows() {
    let mut w = on(PAGE, "b1", Some(1));
    press(&mut w, "routines-new");
    let card = by_key(&mut w.rt, "routines-dialog");
    close(card.w, token("thread-w"), ".sheet > form width");
    let (_, leading) = body_font();
    let name = by_key(&mut w.rt, "routines:dialog:name:box");
    close(name.h, native::tokens::FIELD_H, "input min-height");
    // The kit's card: its padding inside its one line.
    close(
        name.x - card.x,
        token("space-5") + 1.0,
        ".sheet > form padding",
    );
    let prompt = by_key(&mut w.rt, "routines:dialog:prompt:box");
    close(
        prompt.h,
        4.0 * leading + 2.0 * token("space-2"),
        "textarea rows=4: line height and padding",
    );
    // `.fields label` is a margin of `--space-3` over and under, collapsed between two.
    let label = by_text_under(&mut w.rt, "routines-dialog", "Prompt");
    close(
        label.y - bottom(name),
        token("space-3"),
        ".fields label margin",
    );
    close(
        prompt.y - bottom(label),
        token("space-1"),
        ".fields.stack label gap",
    );
    let heading = by_text_under(&mut w.rt, "routines-dialog", "What starts it");
    check_text(
        &mut w.rt,
        heading,
        "What starts it",
        token("size-ui"),
        leading,
        ".sheet h3",
    );
    let schedule = by_key(&mut w.rt, "routines-scheduled");
    close(
        schedule.y - bottom(heading),
        token("space-3"),
        ".fields label margin under h3",
    );
    // A `weft_kit::Checkbox` is a 16 px box followed by a `--space-2` (8 px) gap before its label.
    let words_at = by_text_under(&mut w.rt, "routines-scheduled", "A schedule");
    close(
        words_at.x - schedule.x,
        16.0 + px(&rule(
            ".fields.stack label:has(> input[type=checkbox])",
            "gap",
        )),
        "the checkbox's box and its gap",
    );
}

// ---- Memory ----

#[test]
fn a_heading_of_notes_has_its_margins_its_gap_and_its_two_lines() {
    let mut w = on(PAGE, "b1", Some(2));
    let page = by_key(&mut w.rt, "memory-page");
    let title = by_text(&mut w.rt, "Maple's notes");
    let (_, leading) = body_font();
    assert!(title.y - page.y <= 6.0, "at the top of its page: {title:?}");
    check_text(
        &mut w.rt,
        title,
        "Maple's notes",
        token("size-ui"),
        leading,
        "h2",
    );
    let about = by_text(
        &mut w.rt,
        "Only this bot reads them, at the start of every turn.",
    );
    check_text(
        &mut w.rt,
        about,
        "Only this bot reads them, at the start of every turn.",
        token("size-small"),
        token("leading-small"),
        ".head .what > small",
    );
    close(
        about.y - bottom(title),
        native::tokens::NAME_GAP,
        ".head h2 margin",
    );
    let filter = by_key(&mut w.rt, "bot:b1-filter-bar");
    let margin_under = words(&rule(".head", "margin-block"))[1].clone();
    close(
        filter.y - bottom(about),
        px(&margin_under),
        ".head margin-bottom",
    );
    // The buttons are at its end, a gap apart, small.
    let (add, reload) = (
        by_key(&mut w.rt, "bot:b1-add"),
        by_key(&mut w.rt, "bot:b1-reload"),
    );
    close(add.h, token("control-h-small"), "button.small");
    close(
        reload.x - right(add),
        px(&rule(".actions, .tools, .find", "gap")),
        ".actions gap",
    );
}

#[test]
fn a_note_that_is_open_has_a_form_with_the_stacked_labels_and_twelve_rows() {
    let mut w = on(PAGE, "b1", Some(2));
    press(&mut w, "bot:b1-firmware-layout.md-open");
    quiet(&mut w);
    let (_, leading) = body_font();
    let form = by_key(&mut w.rt, "bot:b1-form");
    let label = by_text_under(&mut w.rt, "bot:b1-form", "Text");
    let area = by_key(&mut w.rt, "notes:bot:b1:text:box");
    close(
        label.y - form.y,
        token("space-3"),
        ".fields label margin-top in a form",
    );
    close(
        area.y - bottom(label),
        token("space-1"),
        ".fields.stack label gap",
    );
    close(
        area.h,
        12.0 * leading + 2.0 * token("space-2"),
        "textarea rows=12",
    );
    close(area.w, form.w, ".fields textarea width");
    let hint = by_text_under(&mut w.rt, "bot:b1-form", "A note is at most 64 KiB.");
    close(hint.y - bottom(area), token("space-1"), "the hint's gap");
    check_text(
        &mut w.rt,
        hint,
        "A note is at most 64 KiB.",
        token("size-small"),
        leading,
        "small in a label",
    );
    let save = by_key(&mut w.rt, "bot:b1-save");
    close(save.h, native::tokens::FIELD_H, "button min-height");
    close(
        save.y - bottom(hint),
        token("space-3"),
        ".fields label margin-bottom before the actions",
    );
    close(save.x - form.x, 0.0, "the form fills the tile's content");
}

#[test]
fn a_changed_note_has_discard_changes_a_gap_after_save() {
    let mut w = on(PAGE, "b1", Some(2));
    press(&mut w, "bot:b1-firmware-layout.md-open");
    quiet(&mut w);
    type_into(&mut w, "notes:bot:b1:text", "x");
    let (save, discard) = (
        by_key(&mut w.rt, "bot:b1-save"),
        by_key(&mut w.rt, "bot:b1-discard"),
    );
    close(discard.x - right(save), token("space-2"), ".actions gap");
    close(save.y, discard.y, "one line");
}

#[test]
fn the_versions_of_a_note_are_lines_of_its_tile_on_the_edges_of_its_own_line() {
    let mut w = on(PAGE, "b1", Some(2));
    press(&mut w, "bot:b1-firmware-layout.md-more");
    press(&mut w, "bot:b1-firmware-layout.md-menu:0");
    quiet(&mut w);
    let tile = by_key(&mut w.rt, "bot:b1-firmware-layout.md");
    let block = by_key(&mut w.rt, "bot:b1-firmware-layout.md-versions");
    let (_, pad_x) = pad2(".rows li");
    close(block.x - tile.x, pad_x, ".versions is a block of the tile");
    let title = by_text_under(
        &mut w.rt,
        "bot:b1-firmware-layout.md-versions",
        "Earlier versions",
    );
    close(title.x, block.x, "the words start where the note's do");
    let (_, leading) = body_font();
    check_text(
        &mut w.rt,
        title,
        "Earlier versions",
        token("size-small"),
        leading,
        ".versions > small",
    );
    let row = by_key(&mut w.rt, "bot:b1-firmware-layout.md-v-v2");
    close(row.x, block.x, "and so does each version");
    close(
        right(row),
        right(tile) - pad_x,
        "its button is under the note's",
    );
}

#[test]
fn the_deleted_notes_have_their_margin_and_a_summary_of_small_quiet_words() {
    let mut w = on(PAGE, "b1", Some(2));
    let list = by_key(&mut w.rt, "bot:b1-update-check.md");
    let deleted = by_key(&mut w.rt, "bot:b1-deleted/summary");
    close(
        deleted.y - bottom(list),
        px(&rule(".deleted", "margin-top")),
        ".deleted margin-top",
    );
    let (_, leading) = body_font();
    let pad = px(&words(&rule(".deleted > summary", "padding"))[0]);
    close(deleted.h, leading + 2.0 * pad, ".deleted > summary padding");
    let at = by_text(&mut w.rt, "Deleted notes (1)");
    check_text(
        &mut w.rt,
        at,
        "Deleted notes (1)",
        px(&rule(".deleted > summary", "font-size")),
        leading,
        ".deleted > summary",
    );
}

#[test]
fn the_empty_notes_say_so_in_the_middle_with_a_button_under() {
    let mut w = on(PAGE, "b1", None);
    w.service
        .answer("list_memory", serde_json::json!({"notes": []}));
    go_page(&mut w, 2);
    quiet(&mut w);
    let words_at = by_text(
        &mut w.rt,
        "No notes yet. The bot writes its own, or add one.",
    );
    let button = by_key(&mut w.rt, "bot:b1-add");
    close(button.h, native::tokens::FIELD_H, "button min-height");
    let page = by_key(&mut w.rt, "memory-page");
    let centre = |b: Bounds| b.x + b.w / 2.0;
    assert!(
        (centre(words_at) - centre(button)).abs() < 1.0,
        "the words and the button share a middle: {words_at:?} {button:?} in {page:?}"
    );
}

// ---- Channels ----

#[test]
fn every_app_is_a_card_with_equal_insets_and_the_connected_one_is_first() {
    let mut w = on(PAGE, "b1", Some(3));
    quiet(&mut w);
    let side = token("space-4");
    let telegram = by_key(&mut w.rt, "channels-telegram");
    let slack = by_key(&mut w.rt, "channels-slack");
    let discord = by_key(&mut w.rt, "channels-discord");
    close(
        slack.y - bottom(telegram),
        token("space-3"),
        "between cards",
    );
    close(discord.y - bottom(slack), token("space-3"), "between cards");

    let name = by_text_under(&mut w.rt, "channels-telegram", "Telegram");
    close(name.y - telegram.y, side, "the room over the name");
    let remove = by_key(&mut w.rt, "channels-telegram-remove");
    close(
        right(telegram) - right(remove),
        side,
        "Remove is at the end",
    );
    close(bottom(telegram) - bottom(remove), side, "the room under it");
    let switch = by_key(&mut w.rt, "channels-telegram-groups");
    close(
        right(telegram) - right(switch),
        side,
        "the switch at the end",
    );

    let button = by_key(&mut w.rt, "channels-discord-setup/summary");
    let what = by_text(&mut w.rt, "Chat with this bot in a Discord direct message.");
    close(button.y - discord.y, side, "the room over Set up");
    close(right(discord) - right(button), side, "the room after it");
    close(
        bottom(discord) - bottom(what),
        side,
        "the room under the line",
    );
}

#[test]
fn the_fields_of_an_app_being_set_up_keep_to_the_cards_edges() {
    let mut w = on(PAGE, "b1", Some(3));
    quiet(&mut w);
    assert!(w.rt.press_key("channels-discord-setup/summary"));
    native::window::rest(&mut w.rt);
    let side = token("space-4");
    let card = by_key(&mut w.rt, "channels-discord");
    let field = by_key(&mut w.rt, "channels:b1:token-discord:box");
    let save = by_key(&mut w.rt, "channels-discord-save");
    close(field.x - card.x, side, "the field's left edge");
    close(right(card) - right(save), side, "the room after Save");
    close(field.h, native::tokens::FIELD_H, "input min-height");
    close(save.y, field.y, "Save is on the field's line");
    close(
        save.x - right(field),
        token("space-2"),
        "the gap before Save",
    );
    close(bottom(card) - bottom(save), side, "the room under it");
}

#[test]
fn a_paired_chat_is_a_line_of_its_card_with_a_small_remove_at_its_end() {
    let mut w = on(PAGE, "b1", Some(3));
    quiet(&mut w);
    let card = by_key(&mut w.rt, "channels-telegram");
    let line = by_key(&mut w.rt, "channels-telegram-chat-1001");
    let remove = by_key(&mut w.rt, "channels-telegram-chat-1001-remove");
    close(remove.h, token("control-h-small"), "button.small");
    close(line.x - card.x, token("space-4"), "the line's left edge");
    close(
        right(card) - right(remove),
        token("space-4"),
        "the room after Remove",
    );
}

// ---- Mail ----

#[test]
fn the_closed_mail_is_a_banner_with_its_padding_one_strong_line_and_a_margin_under() {
    let mut w = on(PAGE, "b1", None);
    quiet(&mut w);
    let (_, leading) = body_font();
    let banner = by_key(&mut w.rt, "mail");
    let (pad_y, pad_x) = pad2(".banner");
    close(banner.h, leading + 2.0 * pad_y, ".banner padding");
    // The summary's own arrow is first in the line, at the banner's padding.
    let line = by_key(&mut w.rt, "mail-open/summary");
    close(line.x - banner.x, pad_x, ".banner padding-left");
    close(line.y - banner.y, pad_y, ".banner padding-top");
    let summary = by_text(&mut w.rt, "Messages with other bots, 2 open");
    check_text(
        &mut w.rt,
        summary,
        "Messages with other bots, 2 open",
        token("size-ui"),
        leading,
        ".mail > summary",
    );
    let lane = by_key(&mut w.rt, "mail-lane");
    close(
        bottom(lane) - bottom(banner),
        px(&rule(".mail", "margin-bottom")),
        ".mail margin-bottom",
    );
}

#[test]
fn a_message_is_a_row_with_no_padding_at_the_sides_and_a_control_high_at_the_least() {
    let mut w = on(PAGE, "b1", None);
    quiet(&mut w);
    press(&mut w, "mail-open/summary");
    let (_, leading) = body_font();
    let banner = by_key(&mut w.rt, "mail");
    let row = by_key(&mut w.rt, "mail-3");
    let (pad_y, side) = pad2(".mail .rows li");
    let (banner_y, banner_x) = pad2(".banner");
    // `.mail .rows li { padding: var(--space-2) 0; min-height: var(--control-h); background: none }`
    close(side, 0.0, ".mail .rows li has no padding at its sides");
    close(
        row.x - banner.x,
        banner_x,
        "the row starts at the banner's padding",
    );
    close(right(banner) - right(row), banner_x, "and ends at it");
    close(
        row.h,
        2.0 * pad_y + 2.0 * leading + native::tokens::NAME_GAP,
        "two lines and the padding of a row",
    );
    assert!(row.h >= px(&rule(".mail .rows li", "min-height")));
    let title = by_text_under(&mut w.rt, "mail-3", "To Quill");
    close(title.y - row.y, pad_y, ".rows li padding-top");
    check_text(
        &mut w.rt,
        title,
        "To Quill",
        token("size-ui"),
        leading,
        "strong in a row",
    );
    let cancel = by_key(&mut w.rt, "mail-3-cancel");
    close(cancel.h, token("control-h-small"), "button.small");
    close(
        right(row) - right(cancel),
        0.0,
        "the buttons end at the banner's padding",
    );
    let first = by_key(&mut w.rt, "mail-1");
    let second = by_key(&mut w.rt, "mail-2");
    assert!(second.y >= bottom(first) + px(&rule(".rows", "gap")) - 0.01);
    assert!(banner.h > 0.0 && banner_y > 0.0);
}

#[test]
fn a_check_is_a_small_quiet_line_with_the_padding_of_the_stylesheet() {
    let mut w = on(PAGE, "b1", None);
    quiet(&mut w);
    press(&mut w, "mail-open/summary");
    let (_, leading) = body_font();
    let check = by_key(&mut w.rt, "mail-check-1/summary");
    let pad = px(&words(&rule(".check > summary", "padding"))[0]);
    close(check.h, leading + 2.0 * pad, ".check > summary padding");
    let tree = w.rt.tree();
    let within = find(&tree, &|n| n["key"] == "mail-check-1").expect("the check");
    let said = find(within, &|n| {
        n["text"].as_str().is_some_and(|t| t.starts_with("Check: "))
    })
    .expect("its summary");
    let (line, text) = (
        bounds_of(said),
        said["text"].as_str().unwrap_or_default().to_owned(),
    );
    assert!(text.ends_with(", Passed"), "{text}");
    check_text(
        &mut w.rt,
        line,
        &text,
        px(&rule(".check", "font-size")),
        leading,
        ".check",
    );
}
