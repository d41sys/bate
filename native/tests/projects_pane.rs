//! A project's Room and Surfaces, and the pane beside the conversation (a surface, a file of a bot),
//! through the window on the made-up service: what each shows in the page's words, and each action:
//! the request the service gets (command and fields) and what the window then shows.

#![cfg(feature = "gui")]

mod projects_world;
mod support;

use native::app::Screen;
use native::fixture::Data;
use native::pane::{Drawn, Seen, Viewer};
use native::tokens::{POPOVER_W, SPACE_2};
use native::window::settle;
use projects_world::*;
use serde_json::json;
use std::cell::RefCell;
use std::rc::Rc;
use support::*;

const TREES: &str = "surface://orchard/trees";
const PLOTS: &str = "surface://orchard/plots";
const PRUNE: &str = "surface://orchard/prune.py";

fn say(w: &mut World, key: &str, text: &str) {
    type_into(w, key, text);
}

fn sent_all(w: &mut World) {
    settle(&mut w.rt, |a| a.state.idle());
    native::window::rest(&mut w.rt);
}

// ---- Room ----------------------------------------------------------------------------------------

#[test]
fn the_room_shows_what_was_said_by_whom_and_to_whom() {
    let mut w = room("p1");
    for words in [
        "Which trees need pruning before the frost?",
        "You",
        "to Maple",
        "Maple",
        "Quill",
        "to Quill",
    ] {
        assert!(says_part(&mut w, words), "the room says `{words}`");
    }
    assert_eq!(
        node(&mut w, "room-text")["placeholder"],
        "Message the project's bots"
    );
    assert_eq!(got(&w, "list_room"), vec![json!({"projectId": "p1"})]);
    assert!(
        says_part(&mut w, "goes to Maple, the lead."),
        "{:?}",
        texts(&mut w.rt)
    );
    assert!(says_part(&mut w, " to write to one bot."));
    assert!(says(&mut w, "A bot that is busy gets it when it is free."));
}

#[test]
fn a_room_that_nobody_has_written_in_says_so() {
    let mut w = made_up();
    open_project(&mut w, "p2");
    assert!(says(&mut w, "Nothing said here yet."));
}

#[test]
fn a_message_with_no_name_goes_to_the_lead_and_empties_the_box() {
    let mut w = room("p1");
    assert!(disabled(&mut w, "room-send"), "nothing to send yet");
    say(&mut w, "room-text", "Hello all");
    assert!(!disabled(&mut w, "room-send"));
    press(&mut w, "room-send");
    settle(&mut w.rt, |a| {
        a.state
            .pages
            .get("room:list")
            .and_then(|v| v["room"].as_array())
            .is_some_and(|r| r.len() == 5)
    });
    quiet(&mut w);
    assert_eq!(
        got(&w, "send_room"),
        vec![json!({"projectId": "p1", "text": "Hello all"})]
    );
    assert_eq!(value(&mut w, "room-text"), "");
    assert!(says_part(&mut w, "Hello all"), "the line is in the room");
}

#[test]
fn enter_sends_the_message_as_the_button_does() {
    let mut w = room("p1");
    say(&mut w, "room-text", "On Enter");
    assert!(key(&mut w, "Enter"));
    sent_all(&mut w);
    assert_eq!(
        got(&w, "send_room"),
        vec![json!({"projectId": "p1", "text": "On Enter"})]
    );
}

#[test]
fn a_name_after_an_at_calls_up_the_bots_and_a_pick_sends_to_it() {
    let mut w = room("p1");
    say(&mut w, "room-text", "@Qu");
    assert!(has_key(&mut w.rt, "room-mention-b2"));
    assert!(!has_key(&mut w.rt, "room-mention-b1"));
    press(&mut w, "room-mention-b2");
    assert!(has_key(&mut w.rt, "room-chip"), "the pick is a chip");
    assert_eq!(value(&mut w, "room-text"), "");
    assert!(!has_key(&mut w.rt, "room-mentions"), "the list is put away");
    say(&mut w, "room-text", "Hi");
    assert_eq!(node(&mut w, "room-text")["placeholder"], "Message Quill");
    press(&mut w, "room-send");
    sent_all(&mut w);
    assert_eq!(
        got(&w, "send_room"),
        vec![json!({"projectId": "p1", "text": "Hi", "to": "b2"})]
    );
    assert!(!has_key(&mut w.rt, "room-chip"), "sent: the chip goes");
}

#[test]
fn enter_in_the_list_of_bots_picks_the_one_marked_and_escape_puts_the_list_away() {
    let mut w = room("p1");
    say(&mut w, "room-text", "@");
    assert!(has_key(&mut w.rt, "room-mentions"));
    assert!(key(&mut w, "ArrowDown"));
    assert!(key(&mut w, "Enter"));
    assert!(has_key(&mut w.rt, "room-chip"));
    assert!(
        got(&w, "send_room").is_empty(),
        "Enter picked: it did not send"
    );
    say(&mut w, "room-text", "@");
    assert!(key(&mut w, "Escape"));
    assert!(!has_key(&mut w.rt, "room-mentions"));
}

#[test]
fn the_list_of_bots_is_over_the_box_and_takes_no_focus_from_it() {
    let mut w = room("p1");
    say(&mut w, "room-text", "@");
    let focused = |w: &World| w.rt.focused().map(|k| k.as_str().to_owned());
    assert_eq!(
        focused(&w).as_deref(),
        Some("room-text"),
        "the box keeps the focus"
    );
    // Over the box, a `--space-2` above the composer, and no wider than the page's `--popover-w`.
    let list = by_key(&mut w.rt, "room-mentions");
    let boxed = by_key(&mut w.rt, "room-box");
    assert!(
        (boxed.y - (list.y + list.h) - SPACE_2).abs() < 0.5,
        "the list ends a gap above the box: {list:?} over {boxed:?}"
    );
    assert!((list.x - boxed.x).abs() < 0.5, "from the box's start");
    assert!((list.w - POPOVER_W).abs() < 0.5);
    // The keys the box has choose a line, and typing goes on.
    say(&mut w, "room-text", "Q");
    assert!(has_key(&mut w.rt, "room-mentions"));
    assert!(has_key(&mut w.rt, "room-mention-b2"));
    assert_eq!(focused(&w).as_deref(), Some("room-text"));
    // A press on the pointer's way elsewhere puts it away, and the box keeps the focus.
    w.rt.press_at(2.0, 2.0);
    native::window::rest(&mut w.rt);
    assert!(
        !has_key(&mut w.rt, "room-mentions"),
        "a press elsewhere puts it away"
    );
}

#[test]
fn backspace_in_an_empty_box_takes_the_chip_away() {
    let mut w = room("p1");
    say(&mut w, "room-text", "@Qu");
    press(&mut w, "room-mention-b2");
    assert!(has_key(&mut w.rt, "room-chip"));
    w.rt.focus("room-text");
    assert!(key(&mut w, "Backspace"));
    assert!(!has_key(&mut w.rt, "room-chip"));
}

#[test]
fn a_bot_that_is_working_has_a_stop_that_aborts_it() {
    let mut w = room("p1");
    assert!(says(&mut w, "Quill is working…"));
    assert!(!has_key(&mut w.rt, "room-stop-b1"));
    press(&mut w, "room-stop-b2");
    sent_all(&mut w);
    assert_eq!(got(&w, "abort"), vec![json!({"bot": "b2"})]);
}

#[test]
fn a_refused_message_says_why_and_keeps_the_words() {
    let mut w = room("p1");
    w.service
        .refuse("send_room", "no_lead", "nobody could take it");
    say(&mut w, "room-text", "Hello all");
    press(&mut w, "room-send");
    sent_all(&mut w);
    assert!(says_part(&mut w, "nobody could take it"));
    assert_eq!(value(&mut w, "room-text"), "Hello all");
}

#[test]
fn a_project_with_no_bot_cannot_be_written_to() {
    let mut data = Data::sample();
    data.projects[1]["bots"] = json!([]);
    let mut w = start(data);
    open_project(&mut w, "p2");
    assert!(says(
        &mut w,
        "No bot is in this project yet. Add some on its Bots page."
    ));
    assert_eq!(
        node(&mut w, "room-text")["placeholder"],
        "No bot is in this project yet"
    );
    assert!(disabled(&mut w, "room-text"));
    assert!(disabled(&mut w, "room-send"));
}

// ---- Surfaces ------------------------------------------------------------------------------------

fn surfaces_page() -> World {
    let mut w = page_of("p1", Screen::Surfaces);
    settle(&mut w.rt, |a| a.state.pages.get("surfaces:list").is_some());
    quiet(&mut w);
    w
}

fn open_surface(w: &mut World, uri: &str) {
    press(w, &format!("surface-{uri}"));
    settle(&mut w.rt, |a| a.state.pages.get("pane:surface").is_some());
    quiet(w);
}

#[test]
fn the_surfaces_page_lists_each_surface_with_its_kind_and_what_it_is() {
    let mut w = surfaces_page();
    for words in [
        "Trees",
        "Table: What grows where",
        "Plots",
        "Tree",
        "Pruning script",
        "Code: Sorts the trees by age",
    ] {
        assert!(
            says(&mut w, words),
            "the page says `{words}`; has {:?}",
            texts(&mut w.rt)
        );
    }
    assert_eq!(got(&w, "list_surfaces"), vec![json!({"projectId": "p1"})]);
}

#[test]
fn a_project_without_surfaces_says_so_and_leads_to_the_workplaces() {
    let mut w = made_up();
    open_project(&mut w, "p2");
    on(&mut w, Screen::Surfaces);
    settle(&mut w.rt, |a| a.state.pages.get("surfaces:list").is_some());
    quiet(&mut w);
    assert!(has_key(&mut w.rt, "surfaces-empty"));
    press(&mut w, "surfaces-workplaces");
    assert_eq!(w.rt.state().screen, Screen::Addons);
}

#[test]
fn surfaces_that_cannot_be_read_say_why_and_try_again() {
    let mut w = made_up();
    w.service.refuse(
        "list_surfaces",
        "unavailable",
        "the workplace did not answer",
    );
    open_project(&mut w, "p1");
    on(&mut w, Screen::Surfaces);
    sent_all(&mut w);
    assert!(says_part(&mut w, "the workplace did not answer"));
    native::projects_made_up::install(&w.service);
    press(&mut w, "surfaces-again");
    settle(&mut w.rt, |a| a.state.pages.get("surfaces:list").is_some());
    quiet(&mut w);
    assert!(has_key(&mut w.rt, "surfaces"));
}

#[test]
fn opening_a_surface_reads_its_first_part_and_asks_to_watch_it() {
    let mut w = surfaces_page();
    open_surface(&mut w, TREES);
    assert!(has_key(&mut w.rt, "pane"));
    assert_eq!(
        got(&w, "read_surface"),
        vec![json!({"projectId": "p1", "uri": TREES, "offset": 0, "limit": 100})]
    );
    assert_eq!(
        got(&w, "watch_surfaces"),
        vec![
            json!({"projectId": "p1"}),
            json!({"projectId": "p1", "uri": TREES})
        ]
    );
    for words in [
        "Tree",
        "Row",
        "Planted",
        "Notes",
        "Tree 1",
        "1 to 100 of 250",
        "Water",
        "Add a note",
    ] {
        assert!(says_part(&mut w, words), "the table says `{words}`");
    }
    assert!(disabled(&mut w, "surface-previous"));
    assert!(!disabled(&mut w, "surface-next"));
}

#[test]
fn the_pager_reads_the_next_and_the_previous_part() {
    let mut w = surfaces_page();
    open_surface(&mut w, TREES);
    press(&mut w, "surface-next");
    settle(&mut w.rt, |a| a.projects.pane.view.offset == 100);
    quiet(&mut w);
    assert!(says_part(&mut w, "101 to 200 of 250"));
    assert!(says_part(&mut w, "Tree 101"));
    press(&mut w, "surface-next");
    settle(&mut w.rt, |a| a.projects.pane.view.offset == 200);
    quiet(&mut w);
    assert!(says_part(&mut w, "201 to 250 of 250"));
    assert!(disabled(&mut w, "surface-next"));
    press(&mut w, "surface-previous");
    settle(&mut w.rt, |a| a.projects.pane.view.offset == 100);
    quiet(&mut w);
    let offsets: Vec<_> = got(&w, "read_surface")
        .iter()
        .map(|r| r["offset"].clone())
        .collect();
    assert_eq!(offsets, [json!(0), json!(100), json!(200), json!(100)]);
}

#[test]
fn choosing_a_row_runs_the_surfaces_select_tool_on_it() {
    let mut w = surfaces_page();
    open_surface(&mut w, TREES);
    press(&mut w, "surface-row-0");
    sent_all(&mut w);
    assert_eq!(
        got(&w, "act_surface"),
        vec![json!({"projectId": "p1", "uri": TREES, "tool": "pick", "target": "t1"})]
    );
    assert_eq!(
        w.rt.state().projects.pane.view.selected.as_deref(),
        Some("t1")
    );
}

/// A click on the middle of the row with this key, as the `clicks`th of a row of them.
fn click(w: &mut World, key: &str, clicks: u8) {
    let at = by_key(&mut w.rt, key);
    w.rt.press_at_with(
        at.x + at.w / 2.0,
        at.y + at.h / 2.0,
        clicks,
        weft_platform::Mods::default(),
    );
    native::window::rest(&mut w.rt);
}

#[test]
fn a_row_is_chosen_by_a_click_and_opened_by_a_double_click_as_the_pages_is() {
    let mut w = surfaces_page();
    open_surface(&mut w, TREES);
    click(&mut w, "surface-row-1", 1);
    sent_all(&mut w);
    let tools = |w: &World| -> Vec<_> {
        got(w, "act_surface")
            .iter()
            .map(|r| r["tool"].clone())
            .collect()
    };
    assert_eq!(tools(&w), [json!("pick")], "one click only chooses");
    // A second press on the row that is chosen is no longer an opening: only a double click is.
    click(&mut w, "surface-row-1", 1);
    sent_all(&mut w);
    assert_eq!(tools(&w), [json!("pick"), json!("pick")]);
    click(&mut w, "surface-row-1", 2);
    sent_all(&mut w);
    assert_eq!(tools(&w).last(), Some(&json!("open")), "{:?}", tools(&w));
    assert_eq!(
        got(&w, "act_surface").last().map(|r| r["target"].clone()),
        Some(json!("t2"))
    );
    assert!(says(&mut w, "Opened t2."), "{:?}", texts(&mut w.rt));
}

#[test]
fn the_chosen_row_has_the_chosen_fill_from_its_start() {
    use native::tokens::Tokens;
    use weft::Scheme;
    let mut w = surfaces_page();
    open_surface(&mut w, TREES);
    click(&mut w, "surface-row-1", 1);
    sent_all(&mut w);
    for (dark, scheme) in [(false, Scheme::Light), (true, Scheme::Dark)] {
        weft_platform::Scene::set_dark(&mut w.rt, dark);
        let k = Tokens::of(scheme);
        let cell = by_key(&mut w.rt, "surface-row-1");
        let y = (cell.y + cell.h / 2.0) as usize;
        let x = cell.x as usize;
        let (Some(start), Some(fill)) = (pixel(&mut w.rt, x + 1, y), pixel(&mut w.rt, x + 12, y))
        else {
            return;
        };
        let near = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(p, q)| p.abs_diff(q) <= 2);
        assert!(
            near(start, rgb(k.bg_current)),
            "{scheme:?}: its start is {start:?}"
        );
        assert!(
            near(fill, rgb(k.bg_current)),
            "{scheme:?}: the row is {fill:?}"
        );
    }
}

#[test]
fn the_head_of_a_table_stays_at_the_top_of_its_scroller_while_the_rows_pass() {
    let mut w = surfaces_page();
    open_surface(&mut w, TREES);
    let body = by_key(&mut w.rt, "surface-body");
    let head = by_text(&mut w.rt, "Planted");
    let first = by_text(&mut w.rt, "Tree 1");
    assert!(
        head.y >= body.y && head.y < first.y,
        "the head is over the rows"
    );
    assert!(w.rt.scroll_by("surface-body", 0.0, 900.0));
    native::window::rest(&mut w.rt);
    let after = by_text(&mut w.rt, "Planted");
    assert!(
        (after.y - head.y).abs() < 0.5,
        "the head was at {} and is at {} after the rows scrolled",
        head.y,
        after.y
    );
    assert!(
        w.rt.scroll_offset("surface-body")
            .is_some_and(|(_, y)| y > 100.0),
        "the rows did scroll"
    );
}

#[test]
fn a_table_wider_than_its_pane_is_moved_sideways_and_one_that_fits_is_not() {
    let mut w = surfaces_page();
    open_surface(&mut w, TREES);
    let at = w.rt.scroll_state("surface-table").expect("a scroller");
    assert!(at.content.w <= at.viewport.w + 0.01, "it fits: {at:?}");
    assert!(w.rt.focus("pane-grip"));
    for _ in 0..30 {
        key(&mut w, "ArrowRight");
    }
    let at = w.rt.scroll_state("surface-table").expect("a scroller");
    assert!(at.content.w > at.viewport.w, "it is wider: {at:?}");
    w.rt.scroll_by("surface-table", 1000.0, 0.0);
    native::window::rest(&mut w.rt);
    let moved = w.rt.scroll_state("surface-table").expect("a scroller");
    assert!(
        moved.offset.x > 0.0,
        "the last column can be reached: {moved:?}"
    );
}

#[test]
fn a_row_of_a_table_is_as_high_as_its_longest_words() {
    let mut w = surfaces_page();
    open_surface(&mut w, TREES);
    let words = by_text_under(
        &mut w.rt,
        "surface-table",
        "Grafted from the old tree by the gate, so it needs more care in a dry spring",
    );
    let row = by_key(&mut w.rt, "surface-row-0");
    let next = by_key(&mut w.rt, "surface-row-1");
    assert!(
        words.y >= row.y - 0.01 && words.y + words.h <= row.y + row.h + 0.01,
        "{words:?} in {row:?}"
    );
    assert!(next.y >= row.y + row.h - 0.01, "{next:?} under {row:?}");
}

#[test]
fn enter_on_a_row_opens_it_and_space_chooses_it() {
    let mut w = surfaces_page();
    open_surface(&mut w, TREES);
    assert!(w.rt.focus("surface-row-1"));
    assert!(w.rt.key_down(&weft::KeyEvent::new("Enter")));
    sent_all(&mut w);
    assert_eq!(got(&w, "act_surface")[0]["tool"], "open");
    assert!(w.rt.key_down(&weft::KeyEvent::new(" ")));
    sent_all(&mut w);
    assert_eq!(got(&w, "act_surface")[1]["tool"], "pick");
}

#[test]
fn a_tool_acts_on_the_chosen_row_and_says_what_it_did() {
    let mut w = surfaces_page();
    open_surface(&mut w, TREES);
    press(&mut w, "surface-row-2");
    press(&mut w, "surface-act-water");
    sent_all(&mut w);
    assert_eq!(
        got(&w, "act_surface")[1],
        json!({"projectId": "p1", "uri": TREES, "tool": "water", "target": "t3"})
    );
    assert!(says(&mut w, "Watered t3."));
}

#[test]
fn a_tool_with_a_field_sends_the_words_with_the_row() {
    let mut w = surfaces_page();
    open_surface(&mut w, TREES);
    press(&mut w, "surface-row-3");
    type_into(&mut w, "pane:input:note", "Prune in March");
    press(&mut w, "surface-act-note");
    sent_all(&mut w);
    assert_eq!(
        got(&w, "act_surface")[1],
        json!({"projectId": "p1", "uri": TREES, "tool": "note", "target": "t4", "text": "Prune in March"})
    );
    assert_eq!(value(&mut w, "pane:input:note"), "", "the field is emptied");
}

#[test]
fn a_tool_the_service_refuses_says_why_in_the_pane() {
    let mut w = surfaces_page();
    open_surface(&mut w, TREES);
    w.service
        .refuse("act_surface", "failed", "the tree is not there");
    press(&mut w, "surface-act-water");
    sent_all(&mut w);
    assert!(says_part(&mut w, "the tree is not there"));
}

#[test]
fn a_tree_shows_its_nodes_by_depth_and_a_fold_hides_what_is_under_it() {
    let mut w = surfaces_page();
    open_surface(&mut w, PLOTS);
    assert!(has_key(&mut w.rt, "surface-tree"));
    for words in [
        "Orchard",
        "North side",
        "Plums",
        "Pears",
        "South side",
        "Apples",
    ] {
        assert!(says(&mut w, words), "the tree says `{words}`");
    }
    press(&mut w, "surface-fold-1");
    assert!(
        !says(&mut w, "Plums"),
        "folded: what is under North side goes"
    );
    assert!(says(&mut w, "South side"));
    press(&mut w, "surface-fold-1");
    assert!(says(&mut w, "Plums"));
}

#[test]
fn code_shows_its_lines_numbered_in_mono() {
    let mut w = surfaces_page();
    open_surface(&mut w, PRUNE);
    assert!(has_key(&mut w.rt, "surface-code"));
    assert!(says_part(&mut w, "def oldest_first(trees):"));
    assert!(says(&mut w, "7"));
    assert!(says_part(&mut w, "1 to 7 of 7") || !has_key(&mut w.rt, "surface-next"));
}

#[test]
fn a_notice_surface_shows_severity_metrics_and_dispatches_its_actions() {
    const NOTICE: &str = "surface://orchard/frost-notice";
    let mut w = surfaces_page();
    w.service.answer(
        "read_surface",
        json!({
            "kind": "notice",
            "severity": "warning",
            "title": "Frost expected tonight",
            "body": "Cover the young plum trees before sunset.",
            "metrics": [
                {"label": "Low", "value": "-2 C"},
                {"label": "Affected", "value": "12 trees"}
            ],
            "actions": [
                {"tool": "ack_frost", "label": "Acknowledge", "input": false}
            ]
        }),
    );
    w.service
        .answer("act_surface", json!({"ok": true, "text": "Acknowledged."}));
    w.rt.update(|a, _| native::pane::show_surface(a, "p1", NOTICE, "Frost notice"));
    quiet(&mut w);
    assert!(has_key(&mut w.rt, "surface-notice"));
    assert!(has_key(&mut w.rt, "surface-notice-severity"));
    assert!(has_key(&mut w.rt, "surface-notice-metrics"));
    for words in [
        "Warning",
        "Frost expected tonight",
        "Cover the young plum trees before sunset.",
        "Low",
        "-2 C",
        "Affected",
        "12 trees",
    ] {
        assert!(says(&mut w, words), "the notice says `{words}`");
    }
    press(&mut w, "surface-act-ack_frost");
    sent_all(&mut w);
    assert_eq!(
        got(&w, "act_surface"),
        vec![json!({"projectId": "p1", "uri": NOTICE, "tool": "ack_frost"})]
    );
    assert!(says(&mut w, "Acknowledged."));
}

#[test]
fn a_frame_surface_renders_declarative_sections_in_order() {
    const FRAME: &str = "surface://orchard/harvest-frame";
    let mut w = surfaces_page();
    w.service.answer(
        "read_surface",
        json!({
            "kind": "frame",
            "title": "Harvest status",
            "subtitle": "North orchard block",
            "status": "Running",
            "sections": [
                {
                    "kind": "key_value",
                    "heading": "Counts",
                    "entries": [
                        {"label": "Crates", "value": "18"},
                        {"label": "Crew", "value": "3"}
                    ]
                },
                {
                    "kind": "list",
                    "heading": "Checklist",
                    "items": ["Sort pears", "Close south gate"]
                },
                {
                    "kind": "progress",
                    "label": "Picking progress",
                    "value": 3,
                    "max": 4
                },
                {
                    "kind": "markdown",
                    "heading": "Field notes",
                    "text": "# Evening check\n- Inspect `gate-2` latch\nDry weather ahead."
                }
            ]
        }),
    );
    w.rt.update(|a, _| native::pane::show_surface(a, "p1", FRAME, "Harvest status"));
    quiet(&mut w);
    assert!(has_key(&mut w.rt, "surface-frame"));
    assert!(has_key(&mut w.rt, "surface-frame-status"));
    assert!(has_key(&mut w.rt, "surface-frame-subtitle"));
    for i in 0..4 {
        assert!(has_key(&mut w.rt, &format!("surface-frame-section-{i}")));
    }
    for words in [
        "Harvest status",
        "North orchard block",
        "Running",
        "Counts",
        "Crates",
        "18",
        "Checklist",
        "Sort pears",
        "Picking progress",
        "75%",
        "Field notes",
        "Evening check",
        "Dry weather ahead.",
    ] {
        assert!(says_part(&mut w, words), "the frame says `{words}`");
    }
}

// ---- The pane ----------------------------------------------------------------------------------

#[test]
fn closing_the_pane_stops_watching_the_surface_and_leaving_the_project_stops_watching_all() {
    let mut w = surfaces_page();
    open_surface(&mut w, TREES);
    press(&mut w, "pane-close");
    sent_all(&mut w);
    assert!(!has_key(&mut w.rt, "pane"));
    let watched = got(&w, "watch_surfaces");
    assert_eq!(watched.last(), Some(&json!({"projectId": "p1"})));
    on(&mut w, Screen::Chat);
    sent_all(&mut w);
    assert_eq!(
        got(&w, "watch_surfaces").last(),
        Some(&json!({"projectId": null}))
    );
}

#[test]
fn escape_closes_the_pane_before_it_stops_a_bot() {
    let mut w = made_up();
    press(&mut w, "bot-b2");
    settle(&mut w.rt, |a| a.state.loaded && a.state.idle());
    native::window::rest(&mut w.rt);
    w.rt.update(|a, _| native::pane::show_surface(a, "p1", TREES, "Trees"));
    quiet(&mut w);
    assert!(has_key(&mut w.rt, "pane"));
    assert!(key(&mut w, "Escape"));
    assert!(!has_key(&mut w.rt, "pane"));
    sent_all(&mut w);
    assert!(
        got(&w, "abort").is_empty(),
        "the first Escape closed the pane only"
    );
    assert!(key(&mut w, "Escape"));
    sent_all(&mut w);
    assert_eq!(got(&w, "abort"), vec![json!({"bot": "b2"})]);
}

#[test]
fn the_scrim_of_an_overlay_pane_closes_it_and_the_window_is_too_narrow_for_it_beside() {
    let mut w = start_sized(Data::sample(), (840.0, 700.0));
    open_project(&mut w, "p1");
    on(&mut w, Screen::Surfaces);
    open_surface(&mut w, TREES);
    assert!(
        has_key(&mut w.rt, "pane-scrim"),
        "too narrow for both, so the pane floats"
    );
    let pane = by_key(&mut w.rt, "pane");
    assert!(
        (pane.x + pane.w - 840.0).abs() < 1.0,
        "against the window's right edge"
    );
    press(&mut w, "pane-scrim");
    assert!(!has_key(&mut w.rt, "pane"));
}

#[test]
fn a_wide_window_has_the_pane_beside_the_sheet_with_no_scrim() {
    let mut w = surfaces_page();
    open_surface(&mut w, TREES);
    assert!(!has_key(&mut w.rt, "pane-scrim"));
    let pane = by_key(&mut w.rt, "pane");
    assert!(
        (pane.w - 480.0).abs() < 1.0,
        "the pane is 480 wide: {}",
        pane.w
    );
}

#[test]
fn the_grip_resizes_the_pane_by_the_arrow_keys_and_by_a_drag() {
    let mut w = surfaces_page();
    open_surface(&mut w, TREES);
    assert!(w.rt.focus("pane-grip"));
    // From a width that leaves room to grow.
    assert!(key(&mut w, "ArrowRight"));
    let start = by_key(&mut w.rt, "pane").w;
    assert!(key(&mut w, "ArrowLeft"));
    let wider = by_key(&mut w.rt, "pane").w;
    assert!((wider - start - 24.0).abs() < 1.0, "{start} -> {wider}");
    assert!(key(&mut w, "ArrowRight"));
    assert!(key(&mut w, "ArrowRight"));
    let narrower = by_key(&mut w.rt, "pane").w;
    assert!(
        (start - narrower - 24.0).abs() < 1.0,
        "{start} -> {narrower}"
    );
    let grip = by_key(&mut w.rt, "pane-grip");
    let (x, y) = (grip.x + grip.w / 2.0, grip.y + grip.h / 2.0);
    w.rt.pointer_down(x, y);
    w.rt.pointer_move(x - 40.0, y);
    w.rt.pointer_up(x - 40.0, y);
    native::window::rest(&mut w.rt);
    let dragged = by_key(&mut w.rt, "pane").w;
    assert!(
        (dragged - narrower - 40.0).abs() < 2.0,
        "{narrower} -> {dragged}"
    );
}

#[test]
fn the_pane_stays_beside_the_room_and_gives_way_to_the_list_of_surfaces() {
    let mut w = surfaces_page();
    open_surface(&mut w, TREES);
    on(&mut w, Screen::Room);
    assert!(has_key(&mut w.rt, "pane"), "the pane belongs to the window");
    // The list that is asked for comes out from under it.
    on(&mut w, Screen::Surfaces);
    assert!(!has_key(&mut w.rt, "pane"));
    open_surface(&mut w, PRUNE);
    assert_eq!(node(&mut w, "pane")["label"], "Surface");
    assert!(has_key(&mut w.rt, "surface-code"));
    assert!(!has_key(&mut w.rt, "surface-table"));
}

#[test]
fn only_one_pane_is_open_at_a_time_with_the_changes_pane() {
    let mut w = start(Data::with_changes());
    press(&mut w, "bot-b1");
    settle(&mut w.rt, |a| a.state.loaded && a.state.idle());
    native::window::rest(&mut w.rt);
    press(&mut w, "conversation-chip");
    press(&mut w, "foot-changes");
    settle(&mut w.rt, |a| a.state.idle());
    native::window::rest(&mut w.rt);
    assert_eq!(node(&mut w, "pane")["label"], "Changes");
    w.rt.update(|a, _| native::pane::show_surface(a, "p1", TREES, "Trees"));
    quiet(&mut w);
    assert_eq!(node(&mut w, "pane")["label"], "Surface");
    assert!(!w.rt.state().changes.is_open());
    press(&mut w, "conversation-chip");
    press(&mut w, "foot-changes");
    settle(&mut w.rt, |a| a.state.idle());
    native::window::rest(&mut w.rt);
    assert_eq!(node(&mut w, "pane")["label"], "Changes");
    assert!(w.rt.state().projects.pane.open.is_none());
}

// ---- A file in the pane -----------------------------------------------------------------------

fn with_home(w: &mut World) {
    let dir = native::projects_made_up::home(&w.service);
    w.rt.update(move |a, _| a.projects.pane.keep_home(dir));
}

#[test]
fn a_file_of_the_bot_opens_in_the_pane_as_text_and_closes() {
    let mut w = chat("b1");
    with_home(&mut w);
    w.rt.update(|a, _| native::pane::show_file(a, "b1", "notes/pears.md"));
    quiet(&mut w);
    assert_eq!(node(&mut w, "pane")["label"], "Shown file");
    assert!(says(&mut w, "# Pears"));
    assert!(says(&mut w, "Pick in late September."));
    assert!(says(&mut w, "notes/pears.md"));
    press(&mut w, "pane-close");
    assert!(!has_key(&mut w.rt, "pane"));
}

#[test]
fn a_png_is_drawn_whole_in_the_pane_and_a_page_is_shown_as_its_text() {
    let mut w = chat("b1");
    with_home(&mut w);
    w.rt.update(|a, _| native::pane::show_file(a, "b1", "chart.png"));
    quiet(&mut w);
    assert!(w.rt.wait_for_pictures(std::time::Duration::from_secs(10)));
    let image = node(&mut w, "file-image");
    assert_eq!(image["role"], "image");
    assert_eq!(image["label"], "chart.png");
    let (pane, file) = (by_key(&mut w.rt, "pane"), by_key(&mut w.rt, "file-image"));
    assert!(
        file.w > 0.0 && file.h > 0.0 && file.x >= pane.x,
        "{file:?} in {pane:?}"
    );
    assert!(!says(&mut w, "chart.png cannot be shown in this window."));
    // A page (html) is not drawn: its source is the text of the file.
    let dir = native::projects_made_up::home(&w.service);
    let page = dir.join("bots").join("b1").join("page.html");
    std::fs::write(&page, "<h1>Pears</h1>\n<p>Late September.</p>\n").expect("a page");
    w.rt.update(|a, _| native::pane::show_file(a, "b1", "page.html"));
    quiet(&mut w);
    assert!(says(&mut w, "<h1>Pears</h1>"));
    assert!(!has_key(&mut w.rt, "file-image"));
}

#[test]
fn a_file_that_is_not_there_or_cannot_be_shown_says_so() {
    let mut w = chat("b1");
    with_home(&mut w);
    w.rt.update(|a, _| native::pane::show_file(a, "b1", "notes/plums.md"));
    quiet(&mut w);
    assert!(says(&mut w, "That file is not here."));
    w.rt.update(|a, _| native::pane::show_file(a, "b1", "report.pdf"));
    quiet(&mut w);
    assert!(says(&mut w, "report.pdf cannot be shown in this window."));
    w.rt.update(|a, _| native::pane::show_file(a, "b1", "../outside.md"));
    quiet(&mut w);
    assert!(says(&mut w, "That file is not here."));
}

#[test]
fn a_link_to_a_file_in_a_reply_opens_it_in_the_pane() {
    let mut w = made_up();
    press(&mut w, "bot-b1");
    settle(&mut w.rt, |a| a.state.loaded && a.state.idle());
    native::window::rest(&mut w.rt);
    with_home(&mut w);
    let tree = w.rt.tree();
    let link = find(&tree, &|n| {
        n["role"] == "link" && n["label"] == "the pear note"
    })
    .unwrap_or_else(|| panic!("a link in the reply"))["key"]
        .as_str()
        .expect("a key")
        .to_owned();
    press(&mut w, &link);
    assert_eq!(node(&mut w, "pane")["label"], "Shown file");
    assert!(says(&mut w, "Pick in late September."));
}

type Owed = Box<dyn FnOnce(Drawn)>;

/// Stands in for the system's web view: keeps the pages it was given, and the drawings it owes.
#[derive(Default)]
struct Looks {
    seen: RefCell<Vec<Seen>>,
    owed: RefCell<Vec<Owed>>,
}

impl Viewer for Looks {
    fn show(&self, page: Seen) {
        self.seen.borrow_mut().push(page);
    }

    fn draw(&self, _: Vec<u8>, done: Owed) {
        self.owed.borrow_mut().push(done);
    }
}

fn with_viewer() -> (World, Rc<Looks>, std::path::PathBuf) {
    let mut w = chat("b1");
    with_home(&mut w);
    let looks = Rc::new(Looks::default());
    let viewer = Rc::clone(&looks);
    w.rt.update(move |a, _| a.projects.pane.view_with(viewer));
    let own = native::projects_made_up::home(&w.service).join("bots/b1");
    (w, looks, own)
}

#[test]
fn a_page_is_seen_in_a_window_of_its_own_as_it_is_now_with_its_source_a_press_away() {
    let (mut w, looks, own) = with_viewer();
    w.rt.update(|a, _| native::pane::open_file(a, "b1", "pears.html"));
    quiet(&mut w);
    assert!(!has_key(&mut w.rt, "pane"), "the conversation stays alone");
    assert_eq!(looks.seen.borrow()[0].title, "pears.html");
    let now = || (looks.seen.borrow()[0].read)();
    assert_eq!(now().as_deref(), Ok(native::projects_made_up::PAGE));
    std::fs::write(own.join("pears.html"), "<h1>Plums</h1>").unwrap();
    assert_eq!(now().as_deref(), Ok(&b"<h1>Plums</h1>"[..]));
    // Neither what is larger than can be drawn nor a link out of the folder is given to it.
    let large = std::fs::File::create(own.join("pears.html")).unwrap();
    large.set_len((20 << 20) + 1).unwrap();
    assert!(now().unwrap_err().contains("too large"));
    std::fs::remove_file(own.join("pears.html")).unwrap();
    std::fs::write(own.join("../../outside.html"), "x").unwrap();
    std::os::unix::fs::symlink(own.join("../../outside.html"), own.join("pears.html")).unwrap();
    assert!(now().is_err());
    std::fs::remove_file(own.join("pears.html")).unwrap();
    std::fs::write(own.join("pears.html"), "<h1>Plums</h1>").unwrap();

    (looks.seen.borrow()[0].source)();
    w.rt.run_proxied();
    quiet(&mut w);
    assert_eq!(node(&mut w, "pane")["label"], "Shown file");
    assert!(says(&mut w, "<h1>Plums</h1>"));
    assert_eq!(node(&mut w, "pane-other-way")["label"], "See page");
    press(&mut w, "pane-other-way");
    assert_eq!(looks.seen.borrow().len(), 2);

    // A page that is not there is said in the pane.
    w.rt.update(|a, _| native::pane::open_file(a, "b1", "gone.html"));
    quiet(&mut w);
    assert_eq!(looks.seen.borrow().len(), 2);
    assert!(says(&mut w, "That file is not here."));
    // It is there now: the button shows it.
    std::fs::write(own.join("gone.html"), "<p>back</p>").unwrap();
    press(&mut w, "pane-other-way");
    assert_eq!(looks.seen.borrow()[2].title, "gone.html");
}

#[test]
fn an_svg_is_a_picture_with_its_source_a_press_away_and_a_late_one_is_not_shown() {
    let (mut w, looks, _) = with_viewer();
    let give = |w: &mut World, drawn: Drawn| {
        let done = looks.owed.borrow_mut().remove(0);
        done(drawn);
        w.rt.run_proxied();
        quiet(w);
    };
    let png = || Ok(include_bytes!("../src/made_up_pages/pears.png").to_vec());
    w.rt.update(|a, _| native::pane::open_file(a, "b1", "pears.svg"));
    quiet(&mut w);
    assert!(has_key(&mut w.rt, "pane"));
    give(&mut w, png());
    assert_eq!(node(&mut w, "file-image")["label"], "pears.svg");
    assert_eq!(node(&mut w, "pane-other-way")["label"], "Source");
    press(&mut w, "pane-other-way");
    quiet(&mut w);
    assert!(!has_key(&mut w.rt, "file-image"));
    assert!(has_key(&mut w.rt, "file-line-0"));
    assert_eq!(node(&mut w, "pane-other-way")["label"], "Picture");

    // Drawn again, but another file was opened meanwhile.
    press(&mut w, "pane-other-way");
    w.rt.update(|a, _| native::pane::open_file(a, "b1", "notes/pears.md"));
    give(&mut w, png());
    assert!(!has_key(&mut w.rt, "file-image"));
    assert!(says(&mut w, "# Pears"));
    assert!(!has_key(&mut w.rt, "pane-other-way"));

    w.rt.update(|a, _| native::pane::open_file(a, "b1", "pears.svg"));
    give(&mut w, Err("It took too long to draw.".to_owned()));
    assert!(says(&mut w, "It took too long to draw."));
    assert_eq!(node(&mut w, "pane-other-way")["label"], "Source");
}

// ---- The crumb -----------------------------------------------------------------------------------

#[test]
fn the_project_crumb_in_a_bots_header_opens_the_projects_room() {
    // Where the sidebar does not say it.
    let mut w = page_sized((740.0, 760.0));
    let crumb = node(&mut w, "crumb");
    assert_eq!(crumb["role"], "button");
    assert_eq!(crumb["label"], "Orchard");
    press(&mut w, "crumb");
    settle(&mut w.rt, |a| {
        a.screen == Screen::Room && a.project.as_deref() == Some("p1")
    });
}

// ---- The pictures ----------------------------------------------------------------------------

#[test]
fn the_pictures_of_projects_and_their_pages_are_as_they_were() {
    if std::env::var_os("WEFT_NO_GPU").is_some() {
        return;
    }
    for script in [
        "projects", "dialog", "room", "bots", "settings", "surfaces", "narrow", "file", "page",
    ] {
        run_script(
            &format!("projects/{script}"),
            &["--projects", "--snapshots", "tests/snapshots"],
        );
    }
}
