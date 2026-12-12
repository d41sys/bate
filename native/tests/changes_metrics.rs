//! What the changes features draw is as big as the page says: the pane, its head, the rows of its
//! files, the lines of a diff, the box a comment is written in, the footer with the comments, and
//! the buttons and the line under a run. Sizes, paddings, gaps and fonts are read from the window
//! as it lays out and draws, and compared with the values of `window/ui/src/style.css`.

#![cfg(feature = "gui")]

mod common;
mod support;

use common::{px, rule, words};
use native::app::{App, picture_now};
use native::bridge::Bridge;
use native::fixture::{Data, Fixture};
use native::tokens::{Tokens, *};
use native::window::{picture_ready, runtime, settle};
use native::zone::Zone;
use serde_json::json;
use support::*;
use weft::Scheme;
use weft_gfx::{Cmd, Paint};

const PEARS: &str = "notes/pears.md";

/// The stylesheet's selector of the quiet lines of a run.
const RUN: &str = ".item.run, .item.plan, .item.working, .item.forked, .item.steered, .item.checked, .item.ended, .item.retrying";

/// Where the words inside `at` are drawn from, left to right.
fn drawn_x(w: &mut World, at: Bounds) -> f32 {
    w.rt.frame()
        .cmds
        .iter()
        .find_map(|c| match c {
            Cmd::Text { origin, .. }
                if origin.x >= at.x - 1.0
                    && origin.x <= at.x + at.w
                    && origin.y >= at.y - 1.0
                    && origin.y <= at.y + at.h =>
            {
                Some(origin.x)
            }
            _ => None,
        })
        .expect("the words are drawn")
}

/// The stylesheet's selector of a small button.
const SMALL: &str = "button.small, .setting .control:not(:has(> input:not([type=color], [type=checkbox]), > select)) > button";

/// The size of the glyphs drawn inside `at`: a button's line height is its own, not the text's,
/// and a line of mono words is drawn from the middle of its line.
fn font_is(w: &mut World, at: Bounds, size: f32, what: &str) {
    let sizes: Vec<f32> =
        w.rt.frame()
            .cmds
            .iter()
            .filter_map(|c| match c {
                Cmd::Text { origin, layout, .. }
                    if origin.x >= at.x - 1.0
                        && origin.x <= at.x + at.w
                        && origin.y >= at.y - 1.0
                        && origin.y <= at.y + at.h =>
                {
                    layout.glyphs.first().map(|g| g.size)
                }
                _ => None,
            })
            .collect();
    assert!(
        !sizes.is_empty() && sizes.iter().all(|s| (s - size).abs() < 0.01),
        "{what}: the font is {sizes:?}, the stylesheet {size}"
    );
}

fn world_at(size: (f32, f32)) -> World {
    let service = Fixture::start(Data::with_changes());
    let bridge = Bridge::start(service.socket().to_path_buf());
    let app = App::new(bridge, Zone::Fixed(0), Some(picture_now()), Some("b1"));
    let mut rt = runtime(app, size, 1.0, false);
    settle(&mut rt, picture_ready);
    rt.finish_rows();
    World { rt, service }
}

/// The pane with the sample files, open and read.
fn pane_at(size: (f32, f32)) -> World {
    let mut w = world_at(size);
    press(&mut w, "conversation-chip");
    press(&mut w, "foot-changes");
    settle(&mut w.rt, |a| {
        (0..4).all(|i| {
            let name = ["notes/index.md", PEARS, "notes/plums.md", "assets/map.png"][i];
            a.state.pages.get(&format!("changes:file:{name}")).is_some()
        }) && a.state.idle()
    });
    w.rt.finish_rows();
    w
}

/// The rectangles filled with a solid colour inside `at`, with their colours.
fn fills_in(w: &mut World, at: Bounds) -> Vec<(Bounds, weft::Color)> {
    w.rt.frame()
        .cmds
        .iter()
        .filter_map(|c| match c {
            Cmd::Rect {
                rect,
                paint: Paint::Solid(color),
                ..
            } if color.a > 0.0
                && rect.x >= at.x - 0.01
                && rect.y >= at.y - 0.01
                && rect.x + rect.w <= at.x + at.w + 0.01
                && rect.y + rect.h <= at.y + at.h + 0.01 =>
            {
                Some((
                    Bounds {
                        x: rect.x,
                        y: rect.y,
                        w: rect.w,
                        h: rect.h,
                    },
                    *color,
                ))
            }
            _ => None,
        })
        .collect()
}

/// The radii of the rectangle drawn exactly at `at`.
fn radii_of(w: &mut World, at: Bounds) -> Vec<[f32; 4]> {
    w.rt.frame()
        .cmds
        .iter()
        .filter_map(|c| match c {
            Cmd::Rect { rect, radii, .. }
                if (rect.x - at.x).abs() < 0.01
                    && (rect.y - at.y).abs() < 0.01
                    && (rect.w - at.w).abs() < 0.01
                    && (rect.h - at.h).abs() < 0.01 =>
            {
                Some([radii.tl, radii.tr, radii.br, radii.bl])
            }
            _ => None,
        })
        .collect()
}

fn light() -> Tokens {
    Tokens::of(Scheme::Light)
}

fn has_fill(w: &mut World, at: Bounds, color: weft::Color) -> bool {
    fills_in(w, at).iter().any(|(_, c)| *c == color)
}

/// The width of one character of the mono font, from a path drawn in it.
fn advance(w: &mut World) -> f32 {
    let at = by_text(&mut w.rt, "notes/pears.md");
    at.w / "notes/pears.md".chars().count() as f32
}

#[test]
fn the_pane_has_the_margin_the_padding_the_corners_and_the_grip_of_the_stylesheet() {
    let mut w = pane_at((1280.0, 760.0));
    let sheet = by_key(&mut w.rt, "sheet");
    let pane = by_key(&mut w.rt, "pane");
    close(
        pane.x - (sheet.x + sheet.w),
        px(&rule(".pane", "margin-left")),
        "the pane's left margin",
    );
    close(pane.y, sheet.y, "the pane starts where the sheet does");
    close(pane.h, sheet.h, "and is as tall");
    let pad = words(&rule(".pane", "padding"));
    let (top, side, bottom) = (px(&pad[0]), px(&pad[1]), px(&pad[2]));
    let head = by_key(&mut w.rt, "pane-head");
    close(head.x - pane.x, side, "the pane's side padding");
    close(pane.x + pane.w - (head.x + head.w), side, "on both sides");
    close(head.y - pane.y, top, "the pane's top padding");
    let changes = by_key(&mut w.rt, "changes");
    close(
        pane.y + pane.h - (changes.y + changes.h),
        bottom,
        "the pane's bottom padding",
    );
    let radius = px(&rule(".pane", "border-radius"));
    let drawn = radii_of(&mut w, pane);
    assert!(
        drawn.contains(&[radius; 4]),
        "the pane is drawn with radius {radius}: {drawn:?}"
    );
    assert!(
        has_fill(&mut w, pane, light().bg),
        "the pane is the page's colour"
    );
    // The grip is a strip along the pane's left edge, between the room above and below it.
    let grip = by_key(&mut w.rt, "pane-grip");
    close(
        grip.w,
        px(&rule(".pane .grip", "width")),
        "the grip's width",
    );
    close(
        grip.x + grip.w,
        pane.x,
        "the grip is outside the pane's left edge (left: -space-2)",
    );
    close(
        grip.y - pane.y,
        px(&rule(".pane .grip", "top")),
        "the grip's top",
    );
    close(
        pane.y + pane.h - (grip.y + grip.h),
        px(&rule(".pane .grip", "bottom")),
        "the grip's bottom",
    );
}

#[test]
fn a_floating_pane_has_no_margin_and_stands_at_the_windows_edge_from_top_to_bottom() {
    let mut w = pane_at((820.0, 700.0));
    let pane = by_key(&mut w.rt, "pane");
    let overlay = words(&rule(".pane.overlay", "margin"));
    assert_eq!(overlay, ["0"]);
    close(
        pane.x + pane.w,
        820.0 - px(&rule(".pane.overlay", "right")),
        "right: 0",
    );
    close(pane.y, px(&rule(".pane.overlay", "top")), "top: 0");
    close(
        pane.h,
        700.0 - px(&rule(".pane.overlay", "bottom")),
        "bottom: 0",
    );
    // `border-radius: var(--radius-l) 0 0 var(--radius-l)`: round at the start, square at the edge.
    assert_eq!(
        words(&rule(".pane.overlay", "border-radius")),
        ["var(--radius-l)", "0", "0", "var(--radius-l)"]
    );
    let radius = px(&rule(".pane", "border-radius"));
    let drawn = radii_of(&mut w, pane);
    assert!(
        drawn.contains(&[radius, 0.0, 0.0, radius]),
        "the floating pane is drawn with corners {radius} 0 0 {radius}: {drawn:?}"
    );
    let scrim = by_key(&mut w.rt, "pane-scrim");
    close(scrim.w, 820.0, "the scrim covers the window");
    close(scrim.h, 700.0, "all of it");
}

#[test]
fn the_head_of_the_pane_has_the_padding_the_title_and_the_close_button_of_the_stylesheet() {
    let mut w = pane_at((1280.0, 760.0));
    let head = by_key(&mut w.rt, "pane-head");
    let close_button = by_key(&mut w.rt, "pane-close");
    let pad = words(&rule(".pane-head", "padding"));
    close(
        head.h,
        2.0 * px(&pad[0]) + px(&rule("button", "min-height")),
        "the head is its padding and a button tall",
    );
    close(
        close_button.w,
        px(&rule("button.round", "width")),
        "the close button is round",
    );
    close(
        close_button.h,
        px(&rule("button", "min-height")),
        "and a control tall",
    );
    close(
        head.x + head.w,
        close_button.x + close_button.w,
        "the close button is at the end of the head",
    );
    close(
        close_button.y - head.y,
        px(&pad[0]),
        "the button is under the head's padding",
    );
    let title = by_text(&mut w.rt, "Changes: Maple");
    close(title.x, head.x, "the title starts the head");
    check_text(
        &mut w.rt,
        title,
        "Changes: Maple",
        px(&rule(".pane-head h2", "font-size")),
        px(&rule(".pane-head h2", "line-height")),
        "the pane's title",
    );
    close(
        title.y + title.h / 2.0,
        head.y + head.h / 2.0,
        "the title is centred in the head (align-items: center)",
    );
    assert!(
        head.w - close_button.w - px(&rule(".pane-head", "gap")) >= title.w,
        "the title and the gap fit before the button"
    );
}

#[test]
fn the_tools_the_notes_and_the_banners_above_the_files_have_the_margins_of_the_stylesheet() {
    let mut w = pane_at((1280.0, 760.0));
    let changes = by_key(&mut w.rt, "changes");
    let reload = by_key(&mut w.rt, "changes-reload");
    let status = by_key(&mut w.rt, "changes-status");
    let tools_pad = px(&words(&rule(".tools, .find", "padding"))[0]);
    // `.tools, .find` is one rule: the key of the page's own selector is the first.
    close(
        reload.y - changes.y,
        tools_pad,
        "the tools' top padding (.tools, .find)",
    );
    close(
        reload.h,
        px(&rule(SMALL, "min-height")),
        "Reload is a small button",
    );
    close(
        status.y,
        reload.y,
        "the status stands where the tools begin (align-items: flex-start)",
    );
    assert_eq!(rule(".changes > .tools .note", "margin"), "0");
    close(
        reload.x + reload.w + 0.0,
        changes.x + changes.w,
        "Reload is at the end of the tools (space-between)",
    );
    assert!(
        status.x + status.w + px(&rule(".actions, .tools, .find", "gap")) <= reload.x + 0.01,
        "the status and the gap fit before Reload"
    );
    let body = words(&rule("body", "font"))[0].clone();
    let (size, line) = body.split_once('/').expect("size/line");
    font_is(&mut w, status, px(size), "the status line");
    close(
        status.h % px(line),
        0.0,
        "the status takes whole lines of the body's leading",
    );
    let margin = px(&words(&rule(
        ".changes .note, .changes .error, .changes .banner, .changes .empty",
        "margin",
    ))[0]);
    // Without Git, the banner stands that margin under the tools.
    w.service.answer(
        "list_changes",
        json!({"source": "copies", "git": false, "more": true, "files": [{"path": "notes/plums.md", "status": "added"}]}),
    );
    press(&mut w, "changes-reload");
    settle(&mut w.rt, |a| {
        a.state
            .pages
            .get("changes:list")
            .is_some_and(|l| l["source"] == "copies")
            && a.state.idle()
    });
    w.rt.finish_rows();
    let banner = by_text(
        &mut w.rt,
        "This list may be incomplete: files that the bot changed with a command, or through an installed agent, are not in it.",
    );
    let tools = by_key(&mut w.rt, "changes-reload");
    let status = by_key(&mut w.rt, "changes-status");
    let pad = words(&rule(".banner", "padding"));
    let boxed = banner_box(&mut w, banner);
    close(
        boxed.y
            - ((tools.y + tools.h).max(status.y + status.h)
                + px(&words(&rule(".tools, .find", "padding"))[0])),
        margin,
        "a banner's margin under the tools",
    );
    close(banner.x - boxed.x, px(&pad[1]), "a banner's side padding");
    close(banner.y - boxed.y, px(&pad[0]), "a banner's top padding");
    close(boxed.x - changes.x, 0.0, "a banner has no side margin");
    let note = by_text(&mut w.rt, "Only the first files are listed.");
    let files = by_key(&mut w.rt, "changes-files");
    close(note.y, files.y + files.h, "the note is under the files");
    close(
        note.h,
        LEADING + 2.0 * margin,
        "and has its margin above and below",
    );
}

/// The box of a banner: the smallest drawn rectangle with the banner's colour round the words.
fn banner_box(w: &mut World, words: Bounds) -> Bounds {
    let k = light();
    let wide = Bounds {
        x: words.x - 100.0,
        y: words.y - 100.0,
        w: words.w + 200.0,
        h: words.h + 200.0,
    };
    fills_in(w, wide)
        .into_iter()
        .filter(|(b, c)| {
            *c == k.bg_soft
                && b.x <= words.x
                && b.y <= words.y
                && b.x + b.w >= words.x + words.w
                && b.y + b.h >= words.y + words.h
        })
        .map(|(b, _)| b)
        .min_by(|a, b| (a.w * a.h).total_cmp(&(b.w * b.h)))
        .expect("the banner is drawn")
}

#[test]
fn a_file_row_has_the_height_the_padding_the_gap_the_corners_and_the_colour_of_the_stylesheet() {
    let mut w = pane_at((1280.0, 760.0));
    let row = by_key(&mut w.rt, "file-notes/pears.md");
    let pad = words(&rule(".changes summary", "padding"));
    close(
        row.h,
        px(&rule(".changes summary", "min-height")),
        "a file's row",
    );
    let path = by_text_under(&mut w.rt, "file-notes/pears.md", "notes/pears.md");
    close(path.x - row.x, px(&pad[1]), "a file's side padding");
    let badge = by_text_under(&mut w.rt, "file-notes/pears.md", "Changed");
    let badge_pad = px(&words(&rule(".badge", "padding"))[1]);
    close(
        badge.x - badge_pad - (path.x + path.w),
        px(&rule(".changes summary", "gap")),
        "the gap between the name and the badge",
    );
    // The badge is a chip: small, strong, with its padding and corners.
    let size = px(&rule(".badge", "font-size"));
    check_text(&mut w.rt, badge, "Changed", size, LEADING, "the badge");
    let chip = Bounds {
        x: badge.x - badge_pad,
        y: row.y,
        w: badge.w + 2.0 * badge_pad,
        h: row.h,
    };
    let chips: Vec<Bounds> = fills_in(&mut w, row)
        .into_iter()
        .filter(|(b, _)| (b.x - chip.x).abs() < 0.01 && b.w < row.w)
        .map(|(b, _)| b)
        .collect();
    assert!(!chips.is_empty(), "the badge has a box of its own");
    close(
        chips[0].w,
        chip.w,
        "the badge's box is its words and the padding",
    );
    assert!(
        radii_of(&mut w, chips[0])
            .iter()
            .any(|r| *r == [px(&rule(".badge", "border-radius")); 4]),
        "the badge's corners"
    );
    let counts = by_text_under(&mut w.rt, "file-notes/pears.md", "+3 \u{2212}2");
    close(
        counts.x - (badge.x + badge.w + badge_pad),
        px(&rule(".changes summary", "gap")),
        "the gap between the badge and the counts",
    );
    close(
        row.y + row.h / 2.0,
        path.y + path.h / 2.0,
        "the name is centred in its row (align-items: center)",
    );
    let radius = px(&rule(".changes summary", "border-radius"));
    assert!(
        radii_of(&mut w, row).contains(&[radius; 4]),
        "a file's row has radius {radius}"
    );
    assert!(
        has_fill(&mut w, row, light().bg_soft),
        "a file's row is --bg-soft"
    );
}

#[test]
fn file_rows_of_folded_files_are_a_gap_apart_and_an_open_one_is_followed_by_its_margin() {
    let mut w = pane_at((1280.0, 760.0));
    for path in ["notes/index.md", PEARS, "notes/plums.md"] {
        press(&mut w, &format!("file-{path}"));
    }
    let gap = px(&rule(".changes .files > li + li", "margin-top"));
    let a = by_key(&mut w.rt, "file-notes/index.md");
    let b = by_key(&mut w.rt, "file-notes/pears.md");
    let c = by_key(&mut w.rt, "file-notes/plums.md");
    let d = by_key(&mut w.rt, "file-assets/map.png");
    close(b.y - (a.y + a.h), gap, "between folded files");
    close(c.y - (b.y + b.h), gap, "and again");
    // The last is open (a binary file's note) and has its margin before the next.
    close(
        d.y - (c.y + c.h),
        gap,
        "and again before the one that is open",
    );
    let note = by_text(&mut w.rt, "A binary file: not shown.");
    close(
        note.y
            + px(&words(&rule(
                ".changes .note, .changes .error, .changes .banner, .changes .empty",
                "margin",
            ))[0])
            - (d.y + d.h),
        px(&words(&rule(
            ".changes .note, .changes .error, .changes .banner, .changes .empty",
            "margin",
        ))[0]),
        "a note under an open file has its margin above",
    );
    // `.changes .files` fills the room that is left, and scrolls.
    let files = by_key(&mut w.rt, "changes-files");
    assert!(files.h > 0.0 && files.w > 0.0);
    close(
        a.w,
        files.w,
        "a file's row is as wide as the list (width: auto of a block)",
    );
}

#[test]
fn the_lines_of_a_diff_have_the_font_the_height_the_padding_and_the_colours_of_the_stylesheet() {
    let mut w = pane_at((1280.0, 760.0));
    let font = words(&rule(".diff", "font"));
    let (size, line) = (px(&font[0]), px(&font[2]));
    let ch = advance(&mut w);
    // The mono font's width: the page's `5ch` and the size are in proportion to it.
    close(ch, MONO_ADVANCE_USED * size, "the mono font's advance");
    let (plums_1, plums_2) = (
        by_key(&mut w.rt, "line-notes/plums.md-1"),
        by_key(&mut w.rt, "line-notes/plums.md-2"),
    );
    close(plums_1.w, 5.0 * ch, "the number's column is 5ch");
    assert_eq!(rule(".diff .no", "width"), "5ch");
    close(plums_2.h, line, "a line of a diff is a leading tall");
    close(
        plums_2.y - plums_1.y,
        line,
        "and the lines are one below the other",
    );
    // The words of a line: the sign and the text, in the font of the stylesheet, a padding in.
    let added = by_text(&mut w.rt, "+# Plums");
    font_is(&mut w, added, size, "a line");
    close(added.h, line, "a line's height");
    close(
        drawn_x(&mut w, added) - (plums_1.x + plums_1.w),
        px(&words(&rule(".diff .text", "padding"))[1]),
        "the text's side padding",
    );
    // The colours: an added line and a removed one, and the header of a hunk.
    let k = light();
    let row = Bounds {
        x: plums_1.x,
        y: plums_1.y,
        w: 456.0,
        h: line,
    };
    assert!(
        has_fill(&mut w, row, k.diff_add),
        "an added line is --diff-add"
    );
    let removed = by_key(&mut w.rt, "line-notes/pears.md-3");
    let row = Bounds {
        x: removed.x,
        y: removed.y,
        w: 456.0,
        h: line,
    };
    assert!(
        has_fill(&mut w, row, k.diff_del),
        "a removed line is --diff-del"
    );
    let kept = by_key(&mut w.rt, "line-notes/pears.md-1");
    let row = Bounds {
        x: kept.x,
        y: kept.y,
        w: 456.0,
        h: line,
    };
    assert!(
        !has_fill(&mut w, row, k.diff_add) && !has_fill(&mut w, row, k.diff_del),
        "a kept line has no colour of its own"
    );
    // A hunk's header: its padding, colour and the muted words.
    let header = by_text(&mut w.rt, "@@ -1,5 +1,6 @@");
    let hunk = by_key(&mut w.rt, "hunk-notes/pears.md-0");
    close(
        drawn_x(&mut w, header) - hunk.x,
        px(&words(&rule(".diff .hunk td", "padding"))[1]),
        "a hunk header's side padding",
    );
    close(hunk.h, line, "a hunk header is a leading tall");
    assert!(
        has_fill(&mut w, hunk, k.bg_soft),
        "a hunk header is --bg-soft"
    );
}

/// The advance of the mono font in em, as the window counts it.
const MONO_ADVANCE_USED: f32 = native::changes::MONO_ADVANCE;

#[test]
fn the_line_picked_is_the_colour_of_a_chosen_row_and_the_line_with_a_comment_has_the_bar() {
    let mut w = pane_at((1280.0, 760.0));
    let k = light();
    press(&mut w, "line-notes/pears.md-4");
    let picked = by_key(&mut w.rt, "line-notes/pears.md-4");
    let row = Bounds {
        x: picked.x,
        y: picked.y,
        w: 456.0,
        h: picked.h,
    };
    assert!(
        has_fill(&mut w, row, k.bg_current),
        ".diff .chosen > td is --bg-current"
    );
    assert!(
        !has_fill(&mut w, row, k.diff_add),
        "and not the colour of an added line"
    );
    type_into(&mut w, "changes:compose:notes/pears.md", "Why?");
    press(&mut w, "comment-add-notes/pears.md");
    let marked = by_key(&mut w.rt, "line-notes/pears.md-4");
    // `inset 3px 0 0 var(--warn)`: an inset shadow of the number's cell, not a bar laid over it.
    let declaration = rule(".diff .marked > .no", "box-shadow");
    let bar = px(words(&declaration).get(1).expect("the bar's width"));
    let bars: Vec<Inset> = insets_in(&mut w.rt, marked)
        .into_iter()
        .filter(|i| i.color == k.warn)
        .collect();
    assert_eq!(bars.len(), 1, "{bars:?}");
    assert_eq!(
        (bars[0].dx, bars[0].dy, bars[0].blur, bars[0].spread),
        (bar, 0.0, 0.0, 0.0)
    );
    assert!(
        (bars[0].rect.x - marked.x).abs() < 0.01,
        "at the start of its number"
    );
}

#[test]
fn the_box_to_comment_in_has_the_padding_the_gaps_the_font_and_the_colour_of_the_stylesheet() {
    let mut w = pane_at((1280.0, 760.0));
    press(&mut w, "line-notes/pears.md-4");
    let boxed = by_key(&mut w.rt, "compose-notes/pears.md");
    let pad = px(&rule(".diff .compose td", "padding"));
    let label = by_text(&mut w.rt, "Comment on line 3");
    close(label.x - boxed.x, pad, "the box's side padding");
    close(label.y - boxed.y, pad, "the box's top padding");
    let font = words(&rule(".diff .compose td", "font"));
    check_text(
        &mut w.rt,
        label,
        "Comment on line 3",
        px(&font[0]),
        px(&font[2]),
        "the label",
    );
    let field = by_key(&mut w.rt, "changes:compose:notes/pears.md");
    close(
        field.y - (label.y + label.h),
        px(&rule(".diff .compose label", "gap")),
        "the gap between the label and the field",
    );
    close(field.x - boxed.x, pad, "the field starts at the padding");
    close(
        boxed.x + boxed.w - (field.x + field.w),
        pad,
        "and ends at it (width: 100%)",
    );
    let add = by_key(&mut w.rt, "comment-add-notes/pears.md");
    close(
        add.y - (field.y + field.h),
        px(&rule(".diff .compose .actions", "margin-top")),
        "the buttons' margin",
    );
    close(add.x - boxed.x, pad, "the buttons start at the padding");
    close(
        add.h,
        px(&rule("button", "min-height")),
        "Add comment is a control tall",
    );
    close(
        boxed.y + boxed.h - (add.y + add.h),
        pad,
        "the bottom padding under the buttons",
    );
    let cancel = by_key(&mut w.rt, "comment-cancel-notes/pears.md");
    close(
        cancel.x - (add.x + add.w),
        px(&rule(".actions, .tools, .find", "gap")),
        "the gap between the buttons",
    );
    let above = by_key(&mut w.rt, "comment-above-notes/pears.md");
    close(
        above.h,
        px(&rule(SMALL, "min-height")),
        "Line above is a small button",
    );
    assert!(
        has_fill(&mut w, boxed, light().bg_soft),
        "the box is --bg-soft"
    );
}

#[test]
fn the_comments_at_the_foot_have_the_padding_the_rows_and_the_least_height_of_the_stylesheet() {
    let mut w = pane_at((1280.0, 900.0));
    for (path, n) in [
        (PEARS, 4),
        (PEARS, 5),
        ("notes/plums.md", 2),
        ("notes/index.md", 2),
    ] {
        press(&mut w, &format!("line-{path}-{n}"));
        type_into(&mut w, &format!("changes:compose:{path}"), "A comment");
        press(&mut w, &format!("comment-add-{path}"));
    }
    let foot = by_key(&mut w.rt, "changes-comments");
    let files = by_key(&mut w.rt, "changes-files");
    close(
        foot.y - (files.y + files.h),
        0.0,
        "the comments follow the files (flex: none under flex: 1)",
    );
    let summary = by_key(&mut w.rt, "changes-comments-list/summary");
    close(
        summary.y - foot.y,
        px(&rule(".changes .comments", "padding-top")),
        "the comments' top padding",
    );
    close(
        summary.h,
        px(&rule(".changes summary", "min-height")),
        "the summary is a row tall",
    );
    press(&mut w, "changes-comments-list/summary");
    let ids: Vec<String> = {
        let tree = w.rt.tree();
        let mut out = Vec::new();
        fn walk(n: &serde_json::Value, out: &mut Vec<String>) {
            if let Some(k) = n["key"].as_str()
                && k.starts_with("comment-c")
                && !k.starts_with("comment-cancel-")
            {
                out.push(k.to_owned());
            }
            for c in n["children"].as_array().into_iter().flatten() {
                walk(c, out);
            }
        }
        walk(&tree, &mut out);
        out
    };
    assert_eq!(ids.len(), 4, "four comments are listed");
    let first = by_key(&mut w.rt, &ids[0]);
    let pad = words(&rule(".rows li", "padding"));
    assert!(
        first.h >= px(&rule(".rows li", "min-height")),
        "a comment's row is at least a tall row"
    );
    let path = by_text_under(&mut w.rt, &ids[0], "notes/pears.md");
    close(path.x - first.x, px(&pad[1]), "a comment's side padding");
    assert!(
        path.y - first.y >= px(&pad[0]) - 0.01,
        "and its top padding"
    );
    let remove = by_key(
        &mut w.rt,
        &format!("comment-remove-{}", ids[0].trim_start_matches("comment-")),
    );
    close(
        first.x + first.w - (remove.x + remove.w),
        px(&pad[1]),
        "Remove is a padding from the row's end",
    );
    close(
        remove.y + remove.h / 2.0,
        first.y + first.h / 2.0,
        "Remove is centred (align-items: center)",
    );
    let second = by_key(&mut w.rt, &ids[1]);
    close(
        second.y - (first.y + first.h),
        px(&rule(".rows", "gap")),
        "the rows' gap",
    );
    // Four rows are more than the list shows: it is three rows tall, a margin under the summary,
    // and scrolls.
    let list = by_key(&mut w.rt, "changes-comment-rows");
    let summary = by_key(&mut w.rt, "changes-comments-list/summary");
    close(
        list.h,
        px(&rule(".changes .comments .rows", "max-height")),
        "the list's greatest height",
    );
    close(
        list.y - (summary.y + summary.h),
        px(&words(&rule(".rows", "margin"))[0]),
        "the list's margin under the summary",
    );
    let send = by_key(&mut w.rt, "changes-send");
    close(
        send.y - (list.y + list.h),
        px(&words(&rule(".rows", "margin"))[0]),
        "and the margin above the buttons",
    );
}

#[test]
fn the_buttons_under_a_run_and_its_line_have_the_size_the_padding_the_gap_and_the_font_of_the_stylesheet()
 {
    let mut w = world_at((1180.0, 760.0));
    let small = rule(SMALL, "min-height");
    let see = by_key(&mut w.rt, "see-changes-19");
    close(see.h, px(&small), "See changes is a small button");
    let word = by_text_under(&mut w.rt, "see-changes-19", "See changes");
    close(
        word.x - see.x,
        px(&words(&rule(SMALL, "padding"))[1]),
        "a small button's side padding",
    );
    font_is(&mut w, word, px(&rule(SMALL, "font-size")), "See changes");
    // It is a ghost: no box of its own at rest.
    assert!(
        fills_in(&mut w, see).is_empty(),
        "button.ghost has no background"
    );
    assert_eq!(rule("button.ghost", "background"), "none");
    let line = by_text(&mut w.rt, "Changed 1 file");
    close(
        see.x - (line.x + line.w),
        px(&rule(".item.run .changed", "gap")),
        "the gap between the words and the button",
    );
    close(
        see.y + see.h / 2.0,
        line.y + line.h / 2.0,
        "the words and the button share a middle (align-items: center)",
    );
    check_text(
        &mut w.rt,
        line,
        "Changed 1 file",
        px(&rule(RUN, "font-size")),
        LEADING,
        "the changed line",
    );
    // Undo, in the calls of the opened runs.
    press(&mut w, "run-19/summary");
    let undo = by_key(&mut w.rt, "undo-19");
    close(undo.h, px(&small), "Undo is a small button");
    let word = by_text_under(&mut w.rt, "undo-19", "Undo");
    font_is(&mut w, word, px(&rule(SMALL, "font-size")), "Undo");
    // Used, it says so in small words, at the end of the row.
    press(&mut w, "undo-19");
    settle(&mut w.rt, |a| {
        a.shown.iter().any(|s| {
            matches!(s, native::chat::Shown::Run { parts, .. }
                if parts.iter().any(|p| matches!(p, native::chat::Part::Tool(c) if c.undone)))
        }) && a.state.idle()
    });
    w.rt.finish_rows();
    let done = by_key(&mut w.rt, "undone-19");
    check_text(
        &mut w.rt,
        done,
        "Undone",
        px(&rule("small", "font-size")),
        LEADING_SMALL,
        "Undone",
    );
    // Refused with `changed`, it gives the reason and Undo anyway, a gap apart.
    press(&mut w, "run-26/summary");
    press(&mut w, "undo-26");
    settle(&mut w.rt, |a| {
        a.state.pages.saves.failure("undo:k7").is_some() && a.state.idle()
    });
    w.rt.finish_rows();
    let why = by_key(&mut w.rt, "undo-changed-26");
    let anyway = by_key(&mut w.rt, "undo-anyway-26");
    check_text(
        &mut w.rt,
        why,
        "No longer as the bot left it.",
        px(&rule("small", "font-size")),
        LEADING_SMALL,
        "the reason",
    );
    close(
        anyway.x - (why.x + why.w),
        px(&rule(".run .undo", "gap")),
        "the gap between the reason and Undo anyway",
    );
    close(anyway.h, px(&small), "Undo anyway is a small button");
    close(
        why.y + why.h / 2.0,
        anyway.y + anyway.h / 2.0,
        "they share a middle (align-items: center)",
    );
}
