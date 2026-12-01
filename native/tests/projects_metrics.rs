//! What a project's pages and the pane draw is as big as the page says: the crumb, the dialog, the
//! surfaces and what the pane shows of one, the hints of the room, compared with the rules of
//! `window/ui/src/style.css`.

#![cfg(feature = "gui")]

mod common;
mod projects_world;
mod support;

use common::{px, rule, words};
use native::app::Screen;
use native::window::settle;
use projects_world::*;
use support::*;

const TREES: &str = "surface://orchard/trees";
const PLOTS: &str = "surface://orchard/plots";
const PRUNE: &str = "surface://orchard/prune.py";

fn token(name: &str) -> f32 {
    px(&format!("var(--{name})"))
}

fn small_line() -> f32 {
    px(&rule(".what > small", "line-height"))
}

fn open_surface(uri: &str) -> World {
    let mut w = page_of("p1", Screen::Surfaces);
    settle(&mut w.rt, |a| a.state.pages.get("surfaces:list").is_some());
    quiet(&mut w);
    press(&mut w, &format!("surface-{uri}"));
    settle(&mut w.rt, |a| a.state.pages.get("pane:surface").is_some());
    quiet(&mut w);
    w
}

/// The key of the first row of the surface open.
fn first_row(w: &mut World) -> String {
    let tree = w.rt.tree();
    find(&tree, &|n| {
        n["key"]
            .as_str()
            .is_some_and(|k| k.starts_with("surface-row-"))
    })
    .unwrap_or_else(|| panic!("a row of the surface"))["key"]
        .as_str()
        .expect("a key")
        .to_owned()
}

#[test]
fn the_crumb_is_as_high_as_a_control_as_wide_as_two_and_padded_like_a_title() {
    let mut w = chat("b1");
    let min = rule("button.crumb", "min-width");
    assert!(
        min.contains("var(--control-h) * 2"),
        "the stylesheet says `{min}`"
    );
    let crumb = by_key(&mut w.rt, "crumb");
    close(crumb.h, token("control-h"), "the crumb's height");
    let padding = words(&rule("button.title, button.crumb", "padding"));
    assert_eq!(padding[1], "var(--space-2)");
    let name = by_text_under(&mut w.rt, "crumb", "Orchard");
    close(
        crumb.w,
        (name.w + 2.0 * token("space-2")).max(2.0 * token("control-h")),
        "the name and its padding, at least two controls",
    );
    close(name.x - crumb.x, token("space-2"), "the crumb's padding");
    assert!(
        crumb.w <= px(&rule("button.crumb", "max-width")) + 0.5,
        "the crumb is at most a chip wide"
    );
}

#[test]
fn the_dialog_is_a_thread_wide_card_padded_by_a_sheets_side_with_a_title_and_buttons() {
    let mut w = made_up();
    press(&mut w, "new-project");
    let card = by_key(&mut w.rt, "project-dialog");
    close(card.w, token("thread-w"), "the card's width");
    let form = rule(".sheet > form", "padding");
    assert_eq!(words(&form)[1], "var(--space-5)");
    let title = by_text_under(&mut w.rt, "project-dialog", "New project");
    close(
        title.x - card.x,
        token("space-5"),
        "the card's side padding",
    );
    let font = (
        px(&rule(".sheet > form > h2:first-child", "font-size")),
        px(&rule(".sheet > form > h2:first-child", "line-height")),
    );
    check_text(
        &mut w.rt,
        title,
        "New project",
        font.0,
        font.1,
        "the dialog's title",
    );
    for key in ["project-dialog-go", "project-dialog-cancel"] {
        let button = by_key(&mut w.rt, key);
        close(button.h, token("control-h"), "a dialog button's height");
    }
}

#[test]
fn a_surface_in_the_list_is_padded_and_has_its_name_over_its_kind() {
    let mut w = page_of("p1", Screen::Surfaces);
    settle(&mut w.rt, |a| a.state.pages.get("surfaces:list").is_some());
    quiet(&mut w);
    let padding = px(&rule(".surfaces .row", "padding-block"));
    let row = by_key(&mut w.rt, &format!("surface-{TREES}"));
    close(
        row.h,
        2.0 * padding + token("leading") + small_line(),
        "a surface's height: its padding, the name and the kind",
    );
    assert!(row.h >= token("row-h"), "at least a row high");
}

#[test]
fn the_pane_has_its_grip_a_space_wide_and_a_head_in_the_ui_size() {
    let mut w = open_surface(TREES);
    let grip = by_key(&mut w.rt, "pane-grip");
    close(
        grip.w,
        px(&rule(".pane .grip", "width")),
        "the grip's width",
    );
    let pane = by_key(&mut w.rt, "pane");
    close(
        grip.y - pane.y,
        px(&rule(".pane .grip", "top")),
        "the grip starts a space-4 under the pane's top",
    );
    let name = by_text_under(&mut w.rt, "pane-head", "Trees");
    check_text(
        &mut w.rt,
        name,
        "Trees",
        px(&rule(".pane-head h2", "font-size")),
        px(&rule(".pane-head h2", "line-height")),
        "the pane's title",
    );
    close(
        name.x - pane.x,
        px(&words(&rule(".pane", "padding"))[1]),
        "the pane's side padding",
    );
}

#[test]
fn a_table_row_is_as_high_as_a_control_and_its_cells_are_padded_by_a_space() {
    let mut w = open_surface(TREES);
    let height = px(&rule(".surface th, .surface td", "height"));
    let cells = px(&words(&rule(".surface th, .surface td", "padding"))[1]);
    let row = by_key(&mut w.rt, "surface-row-1");
    close(row.h, height, "a row's height");
    let cell = by_text_under(&mut w.rt, "surface-row-1", "Tree 2");
    close(cell.x - row.x, cells, "a cell's padding");
    let head = by_text(&mut w.rt, "Planted");
    check_text(
        &mut w.rt,
        head,
        "Planted",
        px(&rule(".surface th", "font-size")),
        token("leading-small"),
        "a column's head",
    );
}

#[test]
fn a_tree_row_is_a_control_high_and_a_code_line_a_line_of_text_high() {
    let mut w = open_surface(PLOTS);
    let first = first_row(&mut w);
    let row = by_key(&mut w.rt, &first);
    close(
        row.h,
        px(&rule(".surface .tree li", "min-height")),
        "a tree row's height",
    );
    let mut w = open_surface(PRUNE);
    let line = by_text_under(&mut w.rt, "surface-code", "import json");
    close(
        line.h,
        px(&rule(".surface .code .line", "min-height")),
        "a code line's height",
    );
}

#[test]
fn the_hints_under_the_room_are_in_the_small_size() {
    let mut w = room("p1");
    let hints = by_key(&mut w.rt, "room-hints");
    close(
        hints.h,
        token("leading")
            + px(rule(".hints", "margin-block")
                .split(' ')
                .next()
                .unwrap_or("0")),
        "one line of hints, in the body's line height, under its margin",
    );
    let font = px(&rule(".hints", "font-size"));
    let said = by_text(&mut w.rt, "A bot that is busy gets it when it is free.");
    check_text(
        &mut w.rt,
        said,
        "A bot that is busy gets it when it is free.",
        font,
        token("leading"),
        "a hint",
    );
}
