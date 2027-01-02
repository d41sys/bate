//! A bot's Routines, Memory, Channels and the mail above its conversation, through the window on
//! the made-up service: every page in its words and its states, and every action: the request the
//! service gets (command and fields) and what the window then shows (Saved, why not, the change).

#![cfg(feature = "gui")]

mod support;

use native::app::{App, Screen, picture_now};
use native::botpages_made_up::install;
use native::bridge::Bridge;
use native::fixture::{Data, Fixture};
use native::window::{runtime, settle};
use native::zone::Zone;
use serde_json::{Value, json};
use support::*;
use weft::KeyEvent;

const ROUTINES: usize = 1;
const MEMORY: usize = 2;
const FILES: usize = 3;
const CHANNELS: usize = 4;

/// The window on the made-up world, with `bot` opened and its conversation in.
fn open(bot: &str) -> World {
    let service = Fixture::start(Data::sample());
    install(&service);
    let app = App::new(
        Bridge::start(service.socket().to_path_buf()),
        Zone::Fixed(0),
        Some(picture_now()),
        None,
    );
    let mut rt = runtime(app, (1180.0, 760.0), 1.0, false);
    settle(&mut rt, |a| {
        a.connected()
            && !a.state.bots.is_empty()
            && !a.state.projects.is_empty()
            && a.state.attention.is_some()
    });
    let mut w = World { rt, service };
    assert!(w.rt.press_key(&format!("bot-{bot}")));
    let id = bot.to_owned();
    settle(&mut w.rt, move |a| {
        a.state.loaded && a.state.open.as_ref().is_some_and(|o| o.bot == id) && a.state.idle()
    });
    native::window::rest(&mut w.rt);
    w
}

/// Waits for every request to be answered, then takes the rows in.
fn quiet(w: &mut World) {
    settle(&mut w.rt, |a| a.state.idle());
    native::window::rest(&mut w.rt);
}

/// `bot`'s page number `item` of its menu, everything it asks for in.
fn on_page(bot: &str, item: usize) -> World {
    let mut w = open(bot);
    go_page(&mut w, item);
    quiet(&mut w);
    w
}

/// Opens what the dialog keeps behind "More options".
fn more_options(w: &mut World) {
    press(w, "routines:dialog:more/summary");
}

fn routines() -> World {
    let mut w = on_page("b1", ROUTINES);
    assert_eq!(w.rt.state().screen, Screen::Routines);
    quiet(&mut w);
    w
}

fn memory(bot: &str) -> World {
    let mut w = on_page(bot, MEMORY);
    assert_eq!(w.rt.state().screen, Screen::Memory);
    quiet(&mut w);
    w
}

fn channels() -> World {
    let w = on_page("b1", CHANNELS);
    assert_eq!(w.rt.state().screen, Screen::Channels);
    w
}

/// Replaces what the field `key` holds with `words`.
fn retype(w: &mut World, key: &str, words: &str) {
    assert!(w.rt.focus(key), "the field {key} is there");
    assert!(w.rt.select_all(), "{key} has text to select");
    if words.is_empty() {
        assert!(w.rt.key_down(&KeyEvent::new("Backspace")));
    } else {
        assert!(w.rt.type_text(words), "{key} takes text");
    }
    native::window::rest(&mut w.rt);
}

fn node(w: &mut World, key: &str) -> Value {
    node_of(&mut w.rt, key).unwrap_or_else(|| panic!("no element `{key}`"))
}

fn said(w: &mut World, words: &str) -> bool {
    texts(&mut w.rt).iter().any(|t| t == words)
}

fn said_part(w: &mut World, words: &str) -> bool {
    shows(&mut w.rt, words)
}

fn last(w: &World, command: &str) -> Value {
    requests_of(&w.service, command)
        .pop()
        .unwrap_or_else(|| panic!("no `{command}` was sent"))
}

fn count(w: &World, command: &str) -> usize {
    requests_of(&w.service, command).len()
}

// ---- Files ----

#[test]
fn a_file_is_opened_by_its_own_turn_one_that_is_gone_is_not_and_its_chat_is_gone_to() {
    let mut w = on_page("b1", FILES);
    let row = |name: &str| format!("files:/Users/sam/orchard/{name}");
    press(&mut w, &format!("{}-open", row("notes/plum-jam.md")));
    quiet(&mut w);
    let asked = last(&w, "turn_file");
    assert_eq!(asked["path"], "/Users/sam/orchard/notes/plum-jam.md");
    assert_eq!(
        (asked["turnId"].as_str(), asked["action"].as_str()),
        (Some("turn-1560"), Some("open"))
    );

    let gone = row("old/frost.csv");
    assert!(said(&mut w, "It was moved or removed."));
    assert!(!has_key(&mut w.rt, &format!("{gone}-open")));
    assert!(!has_key(&mut w.rt, &format!("{gone}-reveal")));
    // Gone by the time it is opened: then it says so too, and cannot be opened again.
    let report = row("reports/harvest.pdf");
    w.service.refuse(
        "turn_file",
        "refused",
        "It was changed since the last version Bate has on record.",
    );
    press(&mut w, &format!("{report}-open"));
    quiet(&mut w);
    assert!(said(
        &mut w,
        "It was changed since the last version Bate has on record."
    ));
    assert!(!has_key(&mut w.rt, &format!("{report}-open")));

    let jam = row("notes/plum-jam.md");
    press(&mut w, &format!("{jam}-more"));
    press(&mut w, &format!("{jam}-menu:2"));
    quiet(&mut w);
    let open = w.rt.state().state.open.clone().unwrap();
    assert_eq!(
        (open.bot.as_str(), open.conversation.as_deref()),
        ("b1", Some("c-b1-plums"))
    );
}

// ---- Routines ----

#[test]
fn test_runs_the_routine_once_now_and_the_row_then_says_it_was_started_by_you() {
    let mut w = routines();
    press(&mut w, "routine-r2-test");
    quiet(&mut w);
    let r = last(&w, "run_routine");
    assert_eq!(
        (r["bot"].as_str(), r["routineId"].as_str()),
        (Some("b1"), Some("r2"))
    );
    assert!(
        said_part(&mut w, "(started by you)"),
        "the list was read again and has the run"
    );
}

#[test]
fn the_switch_sends_the_routine_as_it_was_with_enabled_flipped_and_says_saved() {
    let mut w = routines();
    press(&mut w, "routine-r3-on");
    quiet(&mut w);
    let r = last(&w, "set_routine");
    assert_eq!(r["bot"], "b1");
    let routine = &r["routine"];
    assert_eq!(routine["id"], "r3");
    assert_eq!(routine["enabled"], true);
    assert_eq!(routine["name"], "New issues");
    assert_eq!(routine["watch"]["tool"], "list_issues");
    assert_eq!(routine["watch"]["arguments"], json!({"state": "open"}));
    assert_eq!(node(&mut w, "routine-r3-on")["checked"], true);
    assert!(said(&mut w, "Saved"));
    press(&mut w, "routine-r3-on");
    quiet(&mut w);
    assert_eq!(last(&w, "set_routine")["routine"]["enabled"], false);
}

// ---- The routine dialog ----

#[test]
fn routine_delivery_selects_a_paired_channel_chat_and_sends_it() {
    let mut w = routines();
    press(&mut w, "routines-new");
    more_options(&mut w);
    quiet(&mut w);
    type_into(&mut w, "routines:dialog:name", "Phone brief");
    type_into(&mut w, "routines:dialog:prompt", "Send a summary.");
    assert_eq!(
        chosen(&mut w.rt, "routines:dialog:deliver"),
        "Nowhere (Bate only)"
    );
    choose(&mut w, "routines:dialog:deliver", "Telegram: Sam's phone");
    press(&mut w, "routines-go");
    quiet(&mut w);
    let sent = last(&w, "set_routine");
    assert_eq!(sent["routine"]["deliverChannel"], "telegram");
    assert_eq!(sent["routine"]["deliverChat"], "1001");
    assert!(said(&mut w, "Sends reply to Telegram (1001)"));
}

#[test]
fn a_routine_sends_files_only_to_the_chat_it_was_allowed_for() {
    let mut w = routines();
    press(&mut w, "routines-new");
    more_options(&mut w);
    quiet(&mut w);
    type_into(&mut w, "routines:dialog:name", "Phone brief");
    type_into(&mut w, "routines:dialog:prompt", "Send a summary.");
    assert!(!has_key(&mut w.rt, "routines-files"), "no chat, no files");
    choose(&mut w, "routines:dialog:deliver", "Telegram: Sam's phone");
    press(&mut w, "routines-files");
    // Another choice of chat takes the leave back.
    choose(&mut w, "routines:dialog:deliver", "Nowhere (Bate only)");
    choose(&mut w, "routines:dialog:deliver", "Telegram: Sam's phone");
    press(&mut w, "routines-go");
    quiet(&mut w);
    assert!(last(&w, "set_routine")["routine"]["deliverFiles"].is_null());

    press(&mut w, "routines-new");
    more_options(&mut w);
    type_into(&mut w, "routines:dialog:name", "Phone files");
    type_into(&mut w, "routines:dialog:prompt", "Send the chart.");
    choose(&mut w, "routines:dialog:deliver", "Telegram: Sam's phone");
    press(&mut w, "routines-files");
    press(&mut w, "routines-go");
    quiet(&mut w);
    assert_eq!(last(&w, "set_routine")["routine"]["deliverFiles"], true);
    assert!(said(&mut w, "Sends reply and files to Telegram (1001)"));

    // Switched off again, it is off.
    press(&mut w, "routine-r-made-5-more");
    press(&mut w, "routine-r-made-5-menu:0");
    if !has_key(&mut w.rt, "routines-files") {
        more_options(&mut w);
    }
    press(&mut w, "routines-files");
    press(&mut w, "routines-go");
    quiet(&mut w);
    let off = last(&w, "set_routine");
    assert_eq!(off["routine"]["id"], "r-made-5");
    assert!(off["routine"]["deliverFiles"].is_null(), "{off}");
}

#[test]
fn a_routine_saved_before_keeps_its_dialog_open_until_this_save_is_answered() {
    let mut w = routines();
    let edit = |w: &mut World| {
        press(w, "routine-r1-more");
        press(w, "routine-r1-menu:0");
        type_into(w, "routines:dialog:name", " more");
        press(w, "routines-go");
    };
    edit(&mut w);
    quiet(&mut w);
    assert!(!has_key(&mut w.rt, "routines-dialog"));

    w.service
        .refuse("set_routine", "invalid_routine", "the name is taken");
    w.service.hold("set_routine");
    edit(&mut w);
    // Something else the service says is not the answer.
    w.service.change(|d| d.bots[1]["name"] = json!("Pip"));
    w.service.send(json!({"type": "bots_changed"}));
    settle(&mut w.rt, |a| a.state.bots.iter().any(|b| b.name == "Pip"));
    native::window::rest(&mut w.rt);
    assert!(has_key(&mut w.rt, "routines-dialog"));
    w.service.release("set_routine");
    quiet(&mut w);
    assert!(has_key(&mut w.rt, "routines-dialog"));
    assert!(said_part(&mut w, "the name is taken"));
}

#[test]
fn a_described_schedule_is_added_only_as_it_is_understood_and_a_change_by_hand_is_what_counts() {
    let mut w = routines();
    press(&mut w, "routines-new");
    type_into(&mut w, "routines:dialog:name", "Frost");
    type_into(&mut w, "routines:dialog:prompt", "Look for frost.");
    type_into(
        &mut w,
        "routines:dialog:describe",
        "monthly on the 15th at 9am America/New_York",
    );
    quiet(&mut w);
    retype(
        &mut w,
        "routines:dialog:describe",
        "when the pears are ripe",
    );
    assert!(
        !w.rt.press_key("routines-go"),
        "the schedule from before is not what the words say"
    );

    retype(
        &mut w,
        "routines:dialog:describe",
        "monthly on the 15th at 9am America/New_York",
    );
    quiet(&mut w);
    if !has_key(&mut w.rt, "routines:dialog:time") {
        press(&mut w, "routines:dialog:exact/summary");
    }
    retype(&mut w, "routines:dialog:time", "10:15");
    assert_eq!(node(&mut w, "routines:dialog:describe")["value"], "");
    press(&mut w, "routines-go");
    quiet(&mut w);
    let schedule = last(&w, "set_routine")["routine"]["schedule"].clone();
    assert_eq!(schedule["frequency"], "monthly");
    assert_eq!(schedule["time"], "10:15");
    assert_eq!(schedule["monthDay"], 15);
    assert_eq!(schedule["timezone"], "America/New_York");
}

#[test]
fn one_shot_once_routine_can_be_created_and_edited_without_losing_schedule() {
    let mut w = routines();
    press(&mut w, "routines-new");
    press(&mut w, "routines:dialog:exact/summary");
    quiet(&mut w);
    type_into(&mut w, "routines:dialog:name", "Launch checklist");
    type_into(
        &mut w,
        "routines:dialog:prompt",
        "Verify the release notes.",
    );

    // Pick "once" in the frequency select: interval is replaced by Date (YYYY-MM-DD).
    choose(&mut w, "routines:dialog:unit", "once");
    assert_eq!(chosen(&mut w.rt, "routines:dialog:unit"), "once");
    assert!(!has_key(&mut w.rt, "routines:dialog:interval"));
    assert!(has_key(&mut w.rt, "routines:dialog:date"));

    // Invalid calendar date disables Add.
    retype(&mut w, "routines:dialog:date", "2026-02-30");
    assert!(
        !w.rt.press_key("routines-go"),
        "invalid date cannot be submitted"
    );
    assert_eq!(count(&w, "set_routine"), 0);

    // Valid date + time submits a valid `once` schedule with `runAtMs`.
    retype(&mut w, "routines:dialog:date", "2026-12-01");
    retype(&mut w, "routines:dialog:time", "14:30");
    press(&mut w, "routines-go");
    quiet(&mut w);

    let sent = last(&w, "set_routine");
    let expected_ms = native::times::Fixed(0).ms(2026, 12, 1, 14, 30) as u64;
    let schedule: proto::routines::Schedule =
        serde_json::from_value(sent["routine"]["schedule"].clone())
            .expect("valid proto::routines::Schedule");
    assert_eq!(schedule.frequency, proto::routines::Frequency::Once);
    assert_eq!(schedule.interval, 1);
    assert_eq!(schedule.time, "14:30");
    assert_eq!(schedule.run_at_ms, Some(expected_ms));
    assert!(!has_key(&mut w.rt, "routines-dialog"));
    assert!(said(&mut w, "Launch checklist"));
    assert!(said_part(&mut w, "Once, Tomorrow 14:30, this Mac's time"));

    // Edit the existing `once` routine without touching its date/time: schedule is preserved.
    press(&mut w, "routine-r-made-4-more");
    press(&mut w, "routine-r-made-4-menu:0");
    assert!(said(&mut w, "Edit routine"));
    assert_eq!(chosen(&mut w.rt, "routines:dialog:unit"), "once");
    assert_eq!(node(&mut w, "routines:dialog:date")["value"], "2026-12-01");
    assert_eq!(node(&mut w, "routines:dialog:time")["value"], "14:30");
    type_into(&mut w, "routines:dialog:name", " v2");
    press(&mut w, "routines-go");
    quiet(&mut w);

    let edited = last(&w, "set_routine");
    assert_eq!(edited["routine"]["id"], "r-made-4");
    assert_eq!(edited["routine"]["name"], "Launch checklist v2");
    assert_eq!(edited["routine"]["schedule"]["frequency"], "once");
    assert_eq!(edited["routine"]["schedule"]["time"], "14:30");
    assert_eq!(edited["routine"]["schedule"]["runAtMs"], expected_ms);

    // Edit its date/time and confirm `runAtMs` updates accordingly.
    press(&mut w, "routine-r-made-4-more");
    press(&mut w, "routine-r-made-4-menu:0");
    retype(&mut w, "routines:dialog:date", "2026-12-02");
    retype(&mut w, "routines:dialog:time", "16:15");
    press(&mut w, "routines-go");
    quiet(&mut w);

    let moved = last(&w, "set_routine");
    let moved_ms = native::times::Fixed(0).ms(2026, 12, 2, 16, 15) as u64;
    assert_eq!(moved["routine"]["schedule"]["frequency"], "once");
    assert_eq!(moved["routine"]["schedule"]["time"], "16:15");
    assert_eq!(moved["routine"]["schedule"]["runAtMs"], moved_ms);
}

// ---- Memory ----

fn note_key(whose: &str, name: &str) -> String {
    format!("{whose}-{name}")
}

#[test]
fn a_changed_note_says_it_is_unsaved_and_nothing_else_opens_until_it_is_saved_or_discarded() {
    let mut w = memory("b1");
    press(&mut w, "bot:b1-firmware-layout.md-open");
    quiet(&mut w);
    type_into(&mut w, "notes:bot:b1:text", "More. ");
    assert!(said(
        &mut w,
        "Unsaved. Save or discard before opening another note."
    ));
    assert!(said(&mut w, "Discard changes"));
    for key in [
        "bot:b1-add",
        "bot:b1-update-check.md-open",
        "bot:b1-firmware-layout.md-open",
    ] {
        assert!(
            !w.rt.press_key(key),
            "{key} is held while a note is unsaved"
        );
    }
    press(&mut w, "bot:b1-discard");
    let text = node(&mut w, "notes:bot:b1:text")["value"].clone();
    assert!(text.as_str().is_some_and(|t| t.starts_with("# Layout")));
    assert!(!said(&mut w, "Discard changes"));
    assert!(w.rt.press_key("bot:b1-update-check.md-open"), "open again");
}

#[test]
fn save_writes_the_note_and_the_editor_says_saved_once_the_list_has_it() {
    let mut w = memory("b1");
    press(&mut w, "bot:b1-update-check.md-open");
    quiet(&mut w);
    type_into(
        &mut w,
        "notes:bot:b1:text",
        "# Update check\n\nEvery 4 hours.\n",
    );
    press(&mut w, "bot:b1-save");
    quiet(&mut w);
    let r = last(&w, "write_memory");
    assert_eq!(r["bot"], "b1");
    assert_eq!(r["name"], "update-check.md");
    assert!(
        r["text"]
            .as_str()
            .is_some_and(|t| t.contains("Every 4 hours."))
    );
    assert!(r.get("projectId").is_none());
    assert!(said(&mut w, "Saved"));
    assert!(!said(&mut w, "Discard changes"));
    assert!(!w.rt.press_key("bot:b1-save"), "clean again");
}

#[test]
fn what_is_written_while_a_note_is_saved_stays_and_is_not_saved_yet() {
    let mut w = memory("b1");
    press(&mut w, "bot:b1-add");
    type_into(&mut w, "notes:bot:b1:name", "tools.md");
    type_into(&mut w, "notes:bot:b1:text", "A ladder.");
    w.service.hold("write_memory");
    press(&mut w, "bot:b1-save");
    w.service.wait_request(|r| r["type"] == "write_memory");
    type_into(&mut w, "notes:bot:b1:text", " A saw.");
    w.service.release("write_memory");
    quiet(&mut w);
    assert_eq!(
        node(&mut w, "notes:bot:b1:text")["value"],
        "A ladder. A saw."
    );
    press(&mut w, "bot:b1-save");
    quiet(&mut w);
    let r = last(&w, "write_memory");
    assert_eq!(
        (r["name"].as_str(), r["text"].as_str()),
        (Some("tools.md"), Some("A ladder. A saw."))
    );
}

#[test]
fn a_save_and_a_forget_lost_with_the_connection_can_be_pressed_again() {
    let mut w = memory("b1");
    press(&mut w, "bot:b1-update-check.md-open");
    quiet(&mut w);
    type_into(&mut w, "notes:bot:b1:text", "Every 4 hours.");
    w.service.hold("write_memory");
    press(&mut w, "bot:b1-save");
    w.service.wait_request(|r| r["type"] == "write_memory");
    lose_connection(&mut w);
    connect_again(&mut w);
    press(&mut w, "bot:b1-save");
    w.service.release("write_memory");
    quiet(&mut w);
    assert!(said(&mut w, "Saved"));

    press(&mut w, "bot:b1-forget/summary");
    type_into(&mut w, "notes:bot:b1:forget", "update");
    w.service.hold("forget_memory");
    press(&mut w, "bot:b1-forget-preview");
    w.service.wait_request(|r| r["type"] == "forget_memory");
    lose_connection(&mut w);
    connect_again(&mut w);
    press(&mut w, "bot:b1-forget-preview");
    w.service.release("forget_memory");
    quiet(&mut w);
    assert!(has_key(&mut w.rt, "bot:b1-forget-hit-update-check.md"));
}

#[test]
fn what_is_typed_while_a_note_is_being_saved_stays_and_is_unsaved() {
    let mut w = memory("b1");
    press(&mut w, "bot:b1-update-check.md-open");
    quiet(&mut w);
    type_into(&mut w, "notes:bot:b1:text", "First. ");
    w.service.hold("write_memory");
    press(&mut w, "bot:b1-save");
    sent(&w, |r| r["type"] == "write_memory");
    type_into(&mut w, "notes:bot:b1:text", "Second. ");
    w.service.release("write_memory");
    quiet(&mut w);
    let text = node(&mut w, "notes:bot:b1:text")["value"].clone();
    let text = text.as_str().expect("the text");
    assert!(
        text.contains("First. ") && text.contains("Second. "),
        "{text}"
    );
    assert!(said(
        &mut w,
        "Unsaved. Save or discard before opening another note."
    ));
}

#[test]
fn the_notes_of_a_project_come_when_the_bot_is_put_in_it() {
    let mut w = memory("b5");
    w.service
        .change(|d| d.bots[4]["project"] = json!({"id": "p1", "name": "Orchard"}));
    w.service.send(json!({"type": "bots_changed"}));
    settle(&mut w.rt, |a| {
        a.state.idle() && a.bot().is_some_and(|b| b.project.is_some())
    });
    quiet(&mut w);
    assert!(
        (requests_of(&w.service, "list_memory").iter()).any(|r| r["projectId"] == "p1"),
        "the project's notes are asked for"
    );
    assert!(said_part(&mut w, "findings.md"));
}

#[test]
fn a_refused_save_says_why_in_the_row_and_keeps_the_text() {
    let mut w = memory("b1");
    press(&mut w, "bot:b1-update-check.md-open");
    quiet(&mut w);
    w.service
        .refuse("write_memory", "too_large", "a note is at most 64 KiB");
    type_into(&mut w, "notes:bot:b1:text", "tiny");
    press(&mut w, "bot:b1-save");
    quiet(&mut w);
    assert!(said(&mut w, "a note is at most 64 KiB"));
    assert!(said(
        &mut w,
        "Unsaved. Save or discard before opening another note."
    ));
    assert!(!said(&mut w, "Saved"));
}

#[test]
fn a_new_note_has_a_name_and_text_and_save_adds_its_row_open() {
    let mut w = memory("b1");
    press(&mut w, "bot:b1-add");
    assert!(said(
        &mut w,
        "A file name ending in .md, at most 100 bytes, not starting with a dot, without /."
    ));
    type_into(&mut w, "notes:bot:b1:name", "tools.md");
    type_into(&mut w, "notes:bot:b1:text", "# Tools\n\nA ladder.\n");
    press(&mut w, "bot:b1-save");
    quiet(&mut w);
    let r = last(&w, "write_memory");
    assert_eq!(
        (r["bot"].as_str(), r["name"].as_str()),
        (Some("b1"), Some("tools.md"))
    );
    assert!(
        has_key(&mut w.rt, &note_key("bot:b1", "tools.md")),
        "the row is in the list"
    );
    assert!(said(&mut w, "Tools"), "titled by its first line");
    assert_eq!(
        node(&mut w, "bot:b1-tools.md-open")["label"],
        "Close tools.md",
        "the editor moved to the new row"
    );
    assert!(said(&mut w, "Saved"));
    assert!(
        !has_key(&mut w.rt, "notes:bot:b1:name"),
        "no name field once it has a name"
    );
}

#[test]
fn delete_asks_in_the_row_and_only_the_yes_sends_it() {
    let mut w = memory("b1");
    press(&mut w, "bot:b1-update-check.md-more");
    assert_eq!(
        node(&mut w, "bot:b1-update-check.md-menu:0")["label"],
        "History"
    );
    assert_eq!(
        node(&mut w, "bot:b1-update-check.md-menu:1")["label"],
        "Delete"
    );
    press(&mut w, "bot:b1-update-check.md-menu:1");
    assert!(said(&mut w, "Delete update-check.md?"));
    assert_eq!(count(&w, "delete_memory"), 0);
    press(&mut w, "bot:b1-update-check.md-delete-no");
    assert!(!said(&mut w, "Delete update-check.md?"));
    press(&mut w, "bot:b1-update-check.md-more");
    press(&mut w, "bot:b1-update-check.md-menu:1");
    press(&mut w, "bot:b1-update-check.md-delete-yes");
    quiet(&mut w);
    let r = last(&w, "delete_memory");
    assert_eq!(
        (r["bot"].as_str(), r["name"].as_str()),
        (Some("b1"), Some("update-check.md"))
    );
    assert!(
        !has_key(&mut w.rt, "bot:b1-update-check.md"),
        "the row is gone"
    );
    assert!(
        said_part(&mut w, "Deleted notes (2)"),
        "it is among the deleted"
    );
}

#[test]
fn history_lists_the_earlier_versions_and_restore_puts_one_back() {
    let mut w = memory("b1");
    press(&mut w, "bot:b1-firmware-layout.md-more");
    press(&mut w, "bot:b1-firmware-layout.md-menu:0");
    quiet(&mut w);
    let r = last(&w, "list_memory_versions");
    assert_eq!(
        (r["bot"].as_str(), r["name"].as_str()),
        (Some("b1"), Some("firmware-layout.md"))
    );
    assert!(said(&mut w, "Earlier versions"));
    assert!(said_part(&mut w, "410 B, changed by the bot"));
    assert!(said_part(&mut w, "380 B, changed by you"));
    let label = node(&mut w, "bot:b1-firmware-layout.md-restore-v2")["label"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(
        label.starts_with("Restore the version of firmware-layout.md from "),
        "{label}"
    );
    press(&mut w, "bot:b1-firmware-layout.md-restore-v2");
    quiet(&mut w);
    let r = last(&w, "restore_memory_version");
    assert_eq!(
        (r["bot"].as_str(), r["name"].as_str(), r["version"].as_str()),
        (Some("b1"), Some("firmware-layout.md"), Some("v2"))
    );
    // The history is of the one note: Hide history closes it.
    press(&mut w, "bot:b1-firmware-layout.md-more");
    assert_eq!(
        node(&mut w, "bot:b1-firmware-layout.md-menu:0")["label"],
        "Hide history"
    );
    press(&mut w, "bot:b1-firmware-layout.md-menu:0");
    assert!(!said(&mut w, "Earlier versions"));
}

#[test]
fn the_deleted_notes_are_closed_until_asked_for_and_restore_brings_one_back() {
    let mut w = memory("b1");
    assert!(!said(&mut w, "draft-plan.md"), "closed");
    press(&mut w, "bot:b1-deleted/summary");
    assert!(said(&mut w, "draft-plan.md"));
    assert!(said_part(&mut w, "96 B, last changed by you, "));
    assert_eq!(
        node(&mut w, "bot:b1-gone-draft-plan.md-restore")["label"],
        "Restore draft-plan.md"
    );
    press(&mut w, "bot:b1-gone-draft-plan.md-restore");
    quiet(&mut w);
    let r = last(&w, "restore_memory_version");
    assert_eq!(
        (r["bot"].as_str(), r["name"].as_str(), r["version"].as_str()),
        (Some("b1"), Some("draft-plan.md"), Some("v3"))
    );
    assert!(
        has_key(&mut w.rt, "bot:b1-draft-plan.md"),
        "it is a note again"
    );
    assert!(!said_part(&mut w, "Deleted notes"), "none are gone");
}

#[test]
fn what_was_typed_and_not_saved_is_kept_when_the_page_is_left_and_comes_back_with_a_line_saying_so()
{
    let mut w = memory("b1");
    press(&mut w, "bot:b1-update-check.md-open");
    quiet(&mut w);
    retype(&mut w, "notes:bot:b1:text", "Kept.");
    go_page(&mut w, CHAT_PAGE);
    quiet(&mut w);
    go_page(&mut w, MEMORY);
    quiet(&mut w);
    assert_eq!(node(&mut w, "notes:bot:b1:text")["value"], "Kept.");
    assert!(said(
        &mut w,
        "Unsaved, kept from before you left this tab. Save or discard before opening another note."
    ));
}

#[test]
fn forget_a_topic_previews_first_invalidates_on_edit_and_removes_on_confirm() {
    let mut w = memory("b1");
    assert!(said_part(&mut w, "Forget a topic…"));
    press(&mut w, "bot:b1-forget/summary");

    // Two bytes a letter: more than the service takes, which is said.
    type_into(&mut w, "notes:bot:b1:forget", &"é".repeat(150));
    assert!(!w.rt.press_key("bot:b1-forget-preview"));
    assert!(said_part(&mut w, "This topic is too long"));
    retype(&mut w, "notes:bot:b1:forget", "");

    // Empty-match preview disables Confirm.
    type_into(&mut w, "notes:bot:b1:forget", "no-such-topic-xyz");
    press(&mut w, "bot:b1-forget-preview");
    quiet(&mut w);
    let r = last(&w, "forget_memory");
    assert_eq!(
        (r["bot"].as_str(), r["text"].as_str(), r["dryRun"].as_bool()),
        (Some("b1"), Some("no-such-topic-xyz"), Some(true))
    );
    assert!(said(&mut w, "Nothing matches “no-such-topic-xyz”."));
    assert!(
        !w.rt.press_key("bot:b1-forget-confirm"),
        "Confirm is disabled when nothing matches"
    );

    // Editing the topic invalidates the stale preview.
    retype(&mut w, "notes:bot:b1:forget", "update");
    assert!(!has_key(&mut w.rt, "bot:b1-forget-confirm"));

    // Preview shows exact matched note without removing it.
    press(&mut w, "bot:b1-forget-preview");
    quiet(&mut w);
    let r = last(&w, "forget_memory");
    assert_eq!(
        (r["bot"].as_str(), r["text"].as_str(), r["dryRun"].as_bool()),
        (Some("b1"), Some("update"), Some(true))
    );
    assert!(has_key(&mut w.rt, "bot:b1-forget-hit-update-check.md"));
    assert!(
        has_key(&mut w.rt, "bot:b1-update-check.md"),
        "dry-run must not remove the note"
    );

    // Confirm runs live forget_memory, removes the note, and updates Deleted notes.
    press(&mut w, "bot:b1-forget-confirm");
    quiet(&mut w);
    let r = last(&w, "forget_memory");
    assert_eq!(
        (r["bot"].as_str(), r["text"].as_str(), r["dryRun"].as_bool()),
        (Some("b1"), Some("update"), Some(false))
    );
    assert!(
        !has_key(&mut w.rt, "bot:b1-update-check.md"),
        "confirmed forget removes the matched note"
    );
    assert!(r["revision"].as_str().is_some_and(|r| !r.is_empty()));
    assert!(said_part(&mut w, "Deleted notes (2)"));
    assert!(said_part(&mut w, "Removed 1 note"));
}

#[test]
fn a_forget_of_what_was_not_shown_is_shown_again_and_says_why() {
    let mut w = memory("b1");
    press(&mut w, "bot:b1-forget/summary");
    type_into(&mut w, "notes:bot:b1:forget", "UPDATE");
    press(&mut w, "bot:b1-forget-preview");
    quiet(&mut w);
    assert!(has_key(&mut w.rt, "bot:b1-forget-hit-update-check.md"));

    w.service
        .refuse("forget_memory", "stale_revision", "It changed.");
    press(&mut w, "bot:b1-forget-confirm");
    quiet(&mut w);
    quiet(&mut w);
    let r = last(&w, "forget_memory");
    assert_eq!(
        (r["text"].as_str(), r["dryRun"].as_bool()),
        (Some("UPDATE"), Some(true))
    );
    assert!(said_part(&mut w, "It changed."));
    assert!(
        !has_key(&mut w.rt, "bot:b1-forget-confirm"),
        "what was shown before cannot be confirmed"
    );
    assert!(has_key(&mut w.rt, "bot:b1-update-check.md"));
}

// ---- Channels ----

#[test]
fn a_token_typed_on_while_it_is_saved_stays_in_its_field() {
    let mut w = channels();
    quiet(&mut w);
    let token = "channels:b1:token-discord";
    w.service.hold("set_channel");
    w.rt.update(|app, _| {
        app.forms.set_open("channels:b1:setup-discord", true);
        app.forms.set(token, "made-up");
    });
    native::window::rest(&mut w.rt);
    press(&mut w, "channels-discord-save");
    w.service.wait_request(|r| r["type"] == "set_channel");
    type_into(&mut w, token, "-two");
    w.service.release("set_channel");
    quiet(&mut w);
    assert_eq!(w.rt.state().forms.typed(token), Some("made-up-two"));
}

#[test]
fn remove_takes_the_token_and_its_chats_away() {
    let mut w = channels();
    quiet(&mut w);
    press(&mut w, "channels-telegram-remove");
    quiet(&mut w);
    let r = last(&w, "set_channel");
    assert_eq!(
        (r["bot"].as_str(), r["kind"].as_str(), r["token"].as_str()),
        (Some("b1"), Some("telegram"), Some(""))
    );
    assert!(!has_key(&mut w.rt, "channels-telegram-pair"));
    assert!(!said(&mut w, "Sam's phone"));
    assert!(
        !has_key(&mut w.rt, "channels:b1:token-telegram"),
        "its line comes back shut"
    );
}

#[test]
fn remove_a_chat_sends_which_and_the_list_loses_it() {
    let mut w = channels();
    quiet(&mut w);
    press(&mut w, "channels-telegram-chat-1001-remove");
    quiet(&mut w);
    let r = last(&w, "remove_chat");
    assert_eq!(
        (r["bot"].as_str(), r["kind"].as_str(), r["chat"].as_str()),
        (Some("b1"), Some("telegram"), Some("1001"))
    );
    assert!(!said(&mut w, "Sam's phone"));
    assert!(said(
        &mut w,
        "No chat is paired yet. Choose Pair a chat, then send the code to the bot."
    ));
}

// ---- Mail ----

#[test]
fn cancel_sends_the_message_number_and_the_row_then_says_it_got_no_answer() {
    let mut w = open("b1");
    quiet(&mut w);
    press(&mut w, "mail-open/summary");
    press(&mut w, "mail-3-cancel");
    quiet(&mut w);
    assert_eq!(last(&w, "cancel_mail")["seq"], 3);
    assert!(said(&mut w, "Cancelled"));
    assert!(said_part(&mut w, "No answer: the user cancelled it"));
    assert!(!has_key(&mut w.rt, "mail-3-cancel"));
    assert!(said(&mut w, "Messages with other bots, 1 open"));
}

#[test]
fn another_bots_mail_replaces_the_first_bots_when_it_is_opened() {
    let mut w = open("b1");
    quiet(&mut w);
    assert!(said_part(&mut w, "Messages with other bots"));
    press(&mut w, "bot-b5");
    settle(&mut w.rt, |a| {
        a.state.open.as_ref().is_some_and(|o| o.bot == "b5") && a.state.loaded && a.state.idle()
    });
    native::window::rest(&mut w.rt);
    assert!(!said_part(&mut w, "Messages with other bots"));
}

#[test]
fn a_routines_limit_is_changed_in_the_dialog() {
    let mut w = routines();
    press(&mut w, "routine-r1-more");
    press(&mut w, "routine-r1-menu:0");
    retype(&mut w, "routines:dialog:limit", "50,000");
    press(&mut w, "routines-go");
    let sent = w.service.wait_request(|r| r["type"] == "set_routine");
    assert_eq!(sent["routine"]["tokenLimit"], 50_000, "{sent}");
}
