//! What is drawn is as big as the page says: sizes, line heights, rows, paddings and the width of
//! the column are read from the window as it lays out (and as it draws) and compared with the
//! values of `window/ui/src/style.css` and `tokens.css`, with the tokens put in. When the
//! stylesheet changes and the window does not, one of these fails.

#![cfg(feature = "gui")]

mod common;

use common::{px, rule, words};
use native::app::{App, COMPOSER, picture_now};
use native::bridge::Bridge;
use native::fixture::{Data, Fixture};
use native::window::{runtime, settle};
use native::zone::Zone;
use serde_json::Value;
use weft::Runtime;
use weft_gfx::Cmd;

struct World {
    rt: Runtime<App>,
    _service: Fixture,
}

/// The window at the size of the page's own picture, with `b1` open.
fn page_sized(size: (f32, f32)) -> World {
    page_sized_with(size, "b1")
}

/// `page_sized`, with `bot` open.
fn page_sized_with(size: (f32, f32), bot: &str) -> World {
    let service = Fixture::start(Data::sample());
    let bridge = Bridge::start(service.socket().to_path_buf());
    let app = App::new(bridge, Zone::Fixed(0), Some(picture_now()), Some(bot));
    let mut rt = runtime(app, size, 1.0, true);
    settle(&mut rt, native::window::picture_ready);
    rt.finish_rows();
    World {
        rt,
        _service: service,
    }
}

#[derive(Debug, Clone, Copy)]
struct Bounds {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

fn bounds_of(node: &Value) -> Bounds {
    let b = &node["bounds"];
    let f = |k: &str| b[k].as_f64().expect("a number") as f32;
    Bounds {
        x: f("x"),
        y: f("y"),
        w: f("w"),
        h: f("h"),
    }
}

fn find<'a>(node: &'a Value, is: &dyn Fn(&Value) -> bool) -> Option<&'a Value> {
    if is(node) {
        return Some(node);
    }
    node["children"]
        .as_array()?
        .iter()
        .find_map(|c| find(c, is))
}

fn by_key(rt: &mut Runtime<App>, key: &str) -> Bounds {
    let tree = rt.tree();
    let node = find(&tree, &|n| n["key"] == key).unwrap_or_else(|| panic!("no element `{key}`"));
    bounds_of(node)
}

fn by_text(rt: &mut Runtime<App>, text: &str) -> Bounds {
    let tree = rt.tree();
    let node = find(&tree, &|n| n["text"] == text).unwrap_or_else(|| panic!("no text `{text}`"));
    bounds_of(node)
}

/// The text `text` inside the element with key `key`.
fn by_text_under(rt: &mut Runtime<App>, key: &str, text: &str) -> Bounds {
    let tree = rt.tree();
    let within = find(&tree, &|n| n["key"] == key).unwrap_or_else(|| panic!("no element `{key}`"));
    let node = find(within, &|n| n["text"] == text)
        .unwrap_or_else(|| panic!("no text `{text}` in `{key}`"));
    bounds_of(node)
}

/// The sizes of the glyphs drawn from the top left of `at`.
fn font_sizes(rt: &mut Runtime<App>, at: Bounds) -> Vec<f32> {
    let mut out = Vec::new();
    for cmd in &rt.frame().cmds {
        if let Cmd::Text { origin, layout, .. } = cmd
            && (origin.x - at.x).abs() < 1.0
            && (origin.y - at.y).abs() < 1.0
            && let Some(glyph) = layout.glyphs.first()
        {
            out.push(glyph.size);
        }
    }
    out
}

fn close(a: f32, b: f32, what: &str) {
    assert!(
        (a - b).abs() < 0.01,
        "{what}: the window has {a}, the stylesheet {b}"
    );
}

/// The size and the line height of the text `text`.
fn text_matches(rt: &mut Runtime<App>, text: &str, font: f32, line: f32, what: &str) {
    let at = by_text(rt, text);
    check_text(rt, at, text, font, line, what);
}

fn check_text(rt: &mut Runtime<App>, at: Bounds, text: &str, font: f32, line: f32, what: &str) {
    close(at.h, line, &format!("{what}: line height of `{text}`"));
    let sizes = font_sizes(rt, at);
    assert!(
        !sizes.is_empty() && sizes.iter().all(|s| (s - font).abs() < 0.01),
        "{what}: font size of `{text}` is {sizes:?}, the stylesheet {font}"
    );
}

const PAGE: (f32, f32) = (1568.0, 917.0);

/// `font: var(--size-ui)/var(--leading) ...` of `body`: size and line height.
fn body_font() -> (f32, f32) {
    let font = rule("body", "font");
    let first = words(&font)[0].clone();
    let (size, line) = first.split_once('/').expect("size/line");
    (px(size), px(line))
}

#[test]
fn the_sidebar_has_the_width_the_padding_and_the_rows_of_the_stylesheet() {
    let mut w = page_sized(PAGE);
    let columns = rule(".app", "grid-template-columns");
    close(
        by_key(&mut w.rt, "sidebar").w,
        px(&words(&columns)[0]),
        "sidebar width",
    );
    let pad = rule(".sidebar", "padding");
    let pad = words(&pad);
    let (pad_y, pad_x) = (px(&pad[0]), px(&pad[1]));
    let row = by_key(&mut w.rt, "bot-b5");
    close(
        row.h,
        px(&rule(".sidebar .row", "min-height")),
        "a bot's row",
    );
    close(row.x, pad_x, "the sidebar's side padding");
    close(
        row.w,
        px(&words(&columns)[0]) - 2.0 * pad_x,
        "a row's width",
    );
    let heading = by_text(&mut w.rt, "Projects");
    close(
        heading.x,
        pad_x + px(&words(&rule(".sidebar h2", "margin"))[1]),
        "a heading's left margin",
    );
    close(
        heading.y,
        // The Activity row is first, then the sidebar's gap, then the heading.
        pad_y
            + px(&rule(".sidebar .row", "min-height"))
            + px(&rule(".sidebar", "gap"))
            + px(&words(&rule(".sidebar h2", "margin"))[0]),
        "the first heading's top",
    );
    let new = by_key(&mut w.rt, "new-conversation");
    close(
        new.h,
        px(&rule(".sidebar .foot .new", "min-height")),
        "the new conversation row",
    );
}

#[test]
fn the_text_of_the_sidebar_has_the_sizes_of_the_stylesheet() {
    let mut w = page_sized(PAGE);
    let (size, line) = body_font();
    text_matches(
        &mut w.rt,
        "Wren",
        size,
        line,
        "a bot's name (the body's font)",
    );
    text_matches(
        &mut w.rt,
        "Projects",
        px(&rule(".sidebar h2", "font-size")),
        px(&rule(".sidebar h2", "line-height")),
        "a heading",
    );
}

#[test]
fn the_header_is_as_tall_as_the_stylesheet_says() {
    let mut w = page_sized(PAGE);
    close(
        by_key(&mut w.rt, "header").h,
        px(&rule("main > header", "min-height")),
        "header",
    );
    let title = by_text_under(&mut w.rt, "header", "Maple");
    check_text(
        &mut w.rt,
        title,
        "Maple",
        px(&rule(".who h1", "font-size")),
        px(&rule(".who h1", "line-height")),
        "the title",
    );
}

/// The conversation's column is `--chat-w` wide at most and in the middle of the main area, whose
/// padding (`main`) is on both sides; the message box and the messages share it.
#[test]
fn the_column_is_centred_and_as_wide_as_the_chat_width_at_most() {
    let main_pad = px(&words(&rule("main", "padding"))[1]);
    let chat_w = px("var(--chat-w)");
    let side_w = px(&words(&rule(".app", "grid-template-columns"))[0]);
    let app_pad = words(&rule(".app", "padding"))
        .iter()
        .map(|p| px(p))
        .collect::<Vec<_>>();
    let (right, left) = (app_pad[1], app_pad[3]);
    for width in [1568.0, 1200.0, 900.0, 700.0] {
        let mut w = page_sized((width, 917.0));
        let main_x = side_w + left;
        let main_w = width - side_w - left - right;
        let room = main_w - 2.0 * main_pad;
        let column = by_key(&mut w.rt, "box");
        close(
            column.w,
            room.min(chat_w),
            &format!("column width at {width}"),
        );
        close(
            column.x + column.w / 2.0,
            main_x + main_w / 2.0,
            &format!("column centre at {width}"),
        );
        // A message of the person's ends at the column's end, inside its bubble's padding.
        let said = by_text(
            &mut w.rt,
            "Yes, please. Start with the plums and keep it short.",
        );
        let bubble_pad = px(&words(&rule(".bubble", "padding"))[1]);
        close(
            said.x + said.w + bubble_pad,
            column.x + column.w,
            &format!("a message's end at {width}"),
        );
    }
}

#[test]
fn what_the_person_and_the_bot_say_has_the_sizes_of_the_stylesheet() {
    let mut w = page_sized(PAGE);
    text_matches(
        &mut w.rt,
        "Yes, please. Start with the plums and keep it short.",
        px(&rule(".item.user .bubble", "font-size")),
        px(&rule(".item.user .bubble", "line-height")),
        "the person's message",
    );
    text_matches(
        &mut w.rt,
        "Started the plum note; it needs a few more facts, so I stopped here.",
        px(&rule(".bubble", "font-size")),
        px(&rule(".bubble", "line-height")),
        "a reply",
    );
    let (_, line) = body_font();
    let quiet = ".item.run, .item.plan, .item.working, .item.forked, .item.steered, .item.checked, .item.ended, .item.retrying";
    text_matches(
        &mut w.rt,
        "Stopped.",
        px(&rule(quiet, "font-size")),
        line,
        "a quiet line",
    );
    // The name at the head of a turn.
    let from = by_text_under(&mut w.rt, "rows-b1-c-b1", "Maple");
    check_text(
        &mut w.rt,
        from,
        "Maple",
        px(&rule(".item .from", "font-size")),
        line,
        "a turn's name",
    );
}

#[test]
fn the_message_box_has_the_padding_the_text_and_the_height_of_the_stylesheet() {
    let mut w = page_sized(PAGE);
    let area = by_key(&mut w.rt, COMPOSER);
    let boxed = by_key(&mut w.rt, "box");
    let pad = words(&rule(".composer", "padding"));
    close(area.x - boxed.x, px(&pad[1]), "the box's side padding");
    close(area.y - boxed.y, px(&pad[0]), "the box's top padding");
    let field_pad = words(&rule(".composer textarea", "padding"));
    let line = px(&rule(".composer textarea", "line-height"));
    close(
        area.h,
        line + 2.0 * px(&field_pad[0]),
        "a one-line message box",
    );
    // The placeholder is drawn somewhere inside the field.
    let sizes: Vec<f32> =
        w.rt.frame()
            .cmds
            .iter()
            .filter_map(|cmd| match cmd {
                Cmd::Text { origin, layout, .. }
                    if origin.x >= area.x
                        && origin.x <= area.x + area.w
                        && origin.y >= area.y
                        && origin.y <= area.y + area.h =>
                {
                    layout.glyphs.first().map(|g| g.size)
                }
                _ => None,
            })
            .collect();
    let want = px(&rule(".composer textarea", "font-size"));
    assert!(
        sizes.iter().all(|s| (s - want).abs() < 0.01) && !sizes.is_empty(),
        "{sizes:?} against {want}"
    );
    // The button under the words is a control tall.
    close(
        by_key(&mut w.rt, "send").h,
        px(&rule("button", "min-height")),
        "a button",
    );
    // The box ends at the sheet's foot with the main area's bottom padding under it.
    let sheet = by_key(&mut w.rt, "sheet");
    let main_pad_bottom = px(&words(&rule("main", "padding"))[2]);
    close(
        sheet.y + sheet.h - (boxed.y + boxed.h),
        main_pad_bottom,
        "the room under the message box",
    );
}

#[test]
fn a_long_message_is_cut_where_the_stylesheet_cuts_it() {
    close(
        native::tokens::BUBBLE_FOLDED_H,
        px(&rule(".bubble.folded", "max-height")),
        "a folded message",
    );
}

/// A `padding` or `margin` of one to four values as top, right, bottom and left.
fn sides(value: &str) -> [String; 4] {
    let w = words(value);
    let pick = |i: usize| w[i.min(w.len() - 1)].clone();
    match w.len() {
        1 => std::array::from_fn(|_| pick(0)),
        2 => [pick(0), pick(1), pick(0), pick(1)],
        3 => [pick(0), pick(1), pick(2), pick(1)],
        _ => [pick(0), pick(1), pick(2), pick(3)],
    }
}

/// The room in and between the blocks of a reply: the stylesheet's margins collapse into the step
/// between two blocks, so what lies between two lines of text is the larger of the two.
#[test]
fn the_blocks_of_a_reply_have_the_room_the_stylesheet_gives_them() {
    // Tall enough that the whole reply is built.
    let mut w = page_sized((1568.0, 3000.0));
    let rt = &mut w.rt;
    let step = px(&words(&rule("p", "margin"))[0]);
    let between = |above: Bounds, below: Bounds| below.y - (above.y + above.h);

    // A heading: its margin above and below is at least the step. The line of its text is drawn
    // inside the room it has been given.
    let head = words(&rule(".bubble :is(h1, h2, h3, h4, h5, h6)", "margin"));
    let head_line = px(&rule(".bubble :is(h1, h2)", "line-height"));
    let para = by_key(rt, "m14/b1");
    let item = by_key(rt, "m14/b3/i0");
    let heading = by_key(rt, "m14/b2");
    let origin = rt
        .frame()
        .cmds
        .iter()
        .find_map(|cmd| match cmd {
            Cmd::Text { origin, .. }
                if origin.y >= heading.y && origin.y < heading.y + heading.h =>
            {
                Some(origin.y)
            }
            _ => None,
        })
        .expect("the heading's text is drawn");
    let line = Bounds {
        y: origin,
        h: head_line,
        ..heading
    };
    close(
        between(para, line),
        px(&head[0]).max(step),
        "the room above a heading",
    );
    close(
        between(line, item),
        px(&head[2]).max(step),
        "the room below a heading",
    );

    // A rule: a line, with its margin above and below.
    let hr = px(&words(&rule(".bubble hr", "margin"))[0]).max(step);
    let rule_line = by_key(rt, "m14/b4/line");
    close(
        rule_line.h,
        px(&rule(".bubble hr", "height")),
        "the line of a rule",
    );
    let last = by_key(rt, "m14/b3/i2");
    let next = by_text(rt, "The index is small:");
    close(between(last, rule_line), hr, "the room above a rule");
    close(between(rule_line, next), hr, "the room below a rule");

    // A block of code: the stylesheet's padding is the room round its text.
    let pre = words(&rule("pre", "padding"));
    let code = by_key(rt, "m14/b6");
    let text = by_key(rt, "m14/b6/code");
    close(text.y - code.y, px(&pre[0]), "the room above code");
    close(
        code.y + code.h - (text.y + text.h),
        px(&pre[0]),
        "the room below code",
    );
    close(text.x - code.x, px(&pre[1]), "the room at the left of code");
    close(
        code.x + code.w - (text.x + text.w),
        px(&pre[1]),
        "the room at the right of code",
    );

    // A quote: its text is at the padding of the page, in the muted colour.
    let quote = sides(&rule(".bubble blockquote", "padding"));
    let boxed = by_key(rt, "m14/b8");
    let words_of = by_key(rt, "m14/b8/0");
    close(
        words_of.y - boxed.y,
        px(&quote[0]),
        "the room above a quote",
    );
    close(
        boxed.y + boxed.h - (words_of.y + words_of.h),
        px(&quote[2]),
        "the room below a quote",
    );
    close(
        words_of.x - boxed.x,
        px(&quote[1]),
        "the room at a quote's side",
    );
    close(
        boxed.x + boxed.w - (words_of.x + words_of.w),
        px(&quote[3]),
        "the room at a quote's other side",
    );

    // A table: a cell's text is the reply's, and the room round it is the page's.
    let cell_pad = words(&rule(".bubble th, .bubble td", "padding"));
    let cell = by_key(rt, "m14/b7/r1c1");
    let cell_text = by_key(rt, "m14/b7/r1c1/t");
    check_text(
        rt,
        cell_text,
        "yes",
        px(&rule(".bubble", "font-size")),
        px(&rule(".bubble", "line-height")),
        "a table's cell",
    );
    close(
        cell_text.y - cell.y,
        px(&cell_pad[0]),
        "the room above a cell's text",
    );
    close(
        cell.y + cell.h - (cell_text.y + cell_text.h),
        px(&cell_pad[2]),
        "the room below a cell's text",
    );
    close(
        cell.x + cell.w - (cell_text.x + cell_text.w),
        px(&cell_pad[1]),
        "the room at the right of a cell's text",
    );
    close(
        cell_text.x - cell.x,
        px(&cell_pad[3]),
        "the room at the left of a cell's text",
    );
}

#[test]
fn a_question_is_as_big_as_the_stylesheets_card_and_its_buttons() {
    let mut w = page_sized_with(PAGE, "b3");
    let card_rule = ".card, .question, .first-run";
    let pad = px(&rule(card_rule, "padding"));
    let card = by_key(&mut w.rt, "question-q-bram");
    let (font, line) = body_font();
    // The title is the first thing in the card, at its padding, in the body's size and line.
    let title = by_text(&mut w.rt, "Run a command");
    close(title.x - card.x, pad, "the card's side padding");
    close(title.y - card.y, pad, "the card's top padding");
    text_matches(
        &mut w.rt,
        "Run a command",
        font,
        line,
        "the question's title",
    );
    // The command is in a block of `pre`'s padding, `p`'s margin under the title.
    let block = words(&rule("pre", "padding"));
    let (pre_y, pre_x) = (px(&block[0]), px(&block[1]));
    let margin = px(&words(&rule(".question > p", "margin"))[0]);
    let target = by_text(&mut w.rt, "ls -la notes");
    close(
        target.x - title.x,
        pre_x,
        "the command block's side padding",
    );
    close(
        target.y - (title.y + title.h),
        margin + pre_y,
        "the margin under the title and the block's top padding",
    );
    // A button is the height of a button; Deny is at the end of the card's room.
    let allow = by_key(&mut w.rt, "answer-q-bram-Approve");
    close(
        allow.h,
        px(&rule("button", "min-height")),
        "a button's height",
    );
    close(allow.x - card.x, pad, "the first button is at the padding");
    let deny = by_key(&mut w.rt, "answer-q-bram-Deny");
    close(
        deny.x + deny.w,
        card.x + card.w - pad,
        "Deny is at the end of the card's room",
    );
    close(
        by_key(&mut w.rt, "answer-q-bram-Conversation").x - (allow.x + allow.w),
        px(&rule(".actions, .tools, .find", "gap")),
        "the gap between buttons",
    );
}

/// Presses `key` and settles, then takes the rows in.
fn press(w: &mut World, key: &str) {
    assert!(w.rt.press_key(key), "{key} is there");
    w.rt.finish_rows();
}

#[test]
fn the_buttons_of_a_tray_and_the_chips_have_the_sizes_of_the_stylesheet() {
    let mut w = page_sized(PAGE);
    let small = px(&rule(".item .actions button, .code .tools button", "width"));
    assert_eq!(small, native::tokens::CONTROL_H_SMALL);
    let keys = w.rt.tree().to_string();
    let copy = keys
        .split("\"key\":\"copy-")
        .nth(1)
        .and_then(|s| s.split('"').next())
        .expect("a Copy button");
    let at = by_key(&mut w.rt, &format!("copy-{copy}"));
    close(at.w, small, "the tray button's width");
    close(
        at.h,
        px(&rule(
            ".item .actions button, .code .tools button",
            "min-height",
        )),
        "the tray button's height",
    );
    // The chip of the header is a small button; the one in the box is as tall as the buttons beside it.
    let head = by_key(&mut w.rt, "conversation-chip");
    close(
        head.h,
        native::tokens::CONTROL_H_SMALL,
        "the chip of the header",
    );
    assert!(head.w <= px(&rule(".chip", "max-width")) + 0.5);
    let model = by_key(&mut w.rt, "model-chip");
    close(
        model.h,
        px(&rule(".composer .chip", "min-height")),
        "the chip of the box",
    );
    assert!(model.w <= px(&rule(".chip", "max-width")) + 0.5);
}

#[test]
fn a_list_is_as_wide_and_its_rows_as_tall_as_the_stylesheet_says() {
    let mut w = page_sized(PAGE);
    press(&mut w, "model-chip");
    let list = by_key(&mut w.rt, "model-popover");
    close(list.w, px(&rule(".popover", "width")), "the popover");
    press(&mut w, "model-chip");
    press(&mut w, "conversation-chip");
    let list = by_key(&mut w.rt, "conversations-popover");
    close(list.w, px(&rule(".popover", "width")), "the popover");
    // A row is the control and the room the stylesheet adds to it, the foot's rows the control.
    let control = words(&rule(".popover li > .row", "min-height"));
    assert_eq!(control.len(), 1);
    assert!(control[0].contains("--control-h") && control[0].contains("--space-2"));
    let row = by_key(&mut w.rt, "talk-pick-c-b1-plums");
    assert!(
        row.h >= native::tokens::CONTROL_H + native::tokens::SPACE_2 - 0.5,
        "a row of the list is {} tall",
        row.h
    );
    let foot = by_key(&mut w.rt, "foot-export");
    close(
        foot.h,
        px(&rule(".popover .foot .row", "min-height")),
        "a row of the foot",
    );
}
