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
const CHANNELS: usize = 3;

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

/// The project Orchard's Memory, from its row in the sidebar.
fn project_memory() -> World {
    let mut w = open("b1");
    press(&mut w, "project-p1");
    quiet(&mut w);
    go_page(&mut w, 3);
    quiet(&mut w);
    assert_eq!(w.rt.state().screen, Screen::ProjectMemory);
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

/// What was typed into the field `key`.
fn typed(w: &World, key: &str) -> String {
    w.rt.state().forms.value(key, "").to_owned()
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

fn ticked(w: &mut World, key: &str) -> bool {
    node(w, key)["checked"].as_bool().unwrap_or(false)
}

fn last(w: &World, command: &str) -> Value {
    requests_of(&w.service, command)
        .pop()
        .unwrap_or_else(|| panic!("no `{command}` was sent"))
}

fn count(w: &World, command: &str) -> usize {
    requests_of(&w.service, command).len()
}

// ---- Routines ----

#[test]
fn the_routines_come_in_their_words_each_with_what_starts_it_and_how_it_went() {
    let mut w = routines();
    for words in [
        "Morning digest",
        "Check Quill's work",
        "New issues",
        "Every day at 08:00, this Mac's time",
        "After Quill finishes a turn",
        "Watches tracker: list_issues, every 15 minutes",
        "From a paired chat: write /run Morning digest",
        "New routine…",
    ] {
        assert!(said_part(&mut w, words), "the page says `{words}`");
    }
    // A routine that has run says so and how; one that is off has no next run.
    assert!(said_part(&mut w, "Last run: "), "the last run");
    assert!(said_part(&mut w, "Used "), "the tokens of the last run");
    assert!(
        said_part(&mut w, "Last check "),
        "the last check of the watch"
    );
    assert!(said_part(&mut w, ", done"), "the outcome of a run");
    assert!(!said(&mut w, "Done"), "a run that went well has no badge");
    for key in [
        "routine-r1-test",
        "routine-r1-on",
        "routine-r1-more",
        "routines-new",
    ] {
        assert!(has_key(&mut w.rt, key), "{key} is there");
    }
    assert_eq!(node(&mut w, "routine-r1-on")["checked"], true);
    assert_eq!(node(&mut w, "routine-r3-on")["checked"], false);
    assert_eq!(node(&mut w, "routine-r1-on")["label"], "Morning digest");
    assert_eq!(
        requests_of(&w.service, "list_routines")[0]["bot"],
        "b1",
        "the list is asked for the open bot"
    );
}

#[test]
fn a_bot_with_no_routine_says_what_a_routine_is_and_offers_the_first() {
    let mut w = open("b1");
    w.service.answer("list_routines", json!({"routines": []}));
    go_page(&mut w, ROUTINES);
    quiet(&mut w);
    assert!(said(
        &mut w,
        "A routine is a prompt the bot gets by itself: on a schedule, from a web address or from a chat."
    ));
    press(&mut w, "routines-new");
    assert!(has_key(&mut w.rt, "routines-dialog"));
    assert!(said(&mut w, "New routine"));
}

#[test]
fn before_the_list_is_in_the_page_says_it_is_loading() {
    let mut w = open("b1");
    assert!(w.rt.press_key(native::panel::TOGGLE));
    native::window::rest(&mut w.rt);
    assert!(
        said(&mut w, "Loading routines…") || said_part(&mut w, "Morning digest"),
        "loading, or already in"
    );
}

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
fn a_refused_test_says_why_on_the_page_and_changes_nothing() {
    let mut w = routines();
    w.service
        .refuse("run_routine", "busy", "the bot is busy with a turn");
    press(&mut w, "routine-r2-test");
    quiet(&mut w);
    assert!(said(&mut w, "the bot is busy with a turn"));
    assert!(has_key(&mut w.rt, "routines-error"));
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

#[test]
fn a_refused_switch_says_why_and_the_routine_stays_as_it_was() {
    let mut w = routines();
    w.service
        .refuse("set_routine", "bad", "the watch was refused");
    press(&mut w, "routine-r3-on");
    quiet(&mut w);
    assert!(said(&mut w, "the watch was refused"));
    assert_eq!(node(&mut w, "routine-r3-on")["checked"], false);
    assert!(!said(&mut w, "Saved"));
}

#[test]
fn delete_in_the_menu_removes_the_routine() {
    let mut w = routines();
    press(&mut w, "routine-r2-more");
    assert_eq!(node(&mut w, "routine-r2-menu:0")["label"], "Edit…");
    assert_eq!(node(&mut w, "routine-r2-menu:1")["label"], "Preview");
    assert_eq!(node(&mut w, "routine-r2-menu:2")["label"], "Delete");
    press(&mut w, "routine-r2-menu:2");
    quiet(&mut w);
    let r = last(&w, "delete_routine");
    assert_eq!(
        (r["bot"].as_str(), r["routineId"].as_str()),
        (Some("b1"), Some("r2"))
    );
    assert!(!has_key(&mut w.rt, "routine-r2"), "the row is gone");
    assert!(has_key(&mut w.rt, "routine-r1"));
}

#[test]
fn a_refused_delete_says_why_and_keeps_the_row() {
    let mut w = routines();
    w.service
        .refuse("delete_routine", "no_such_routine", "that routine is gone");
    press(&mut w, "routine-r2-more");
    press(&mut w, "routine-r2-menu:2");
    quiet(&mut w);
    assert!(said(&mut w, "that routine is gone"));
    assert!(has_key(&mut w.rt, "routine-r2"));
}

#[test]
fn past_runs_are_read_when_opened_and_say_how_each_went() {
    let mut w = routines();
    assert_eq!(
        count(&w, "list_routine_runs"),
        0,
        "not before they are asked for"
    );
    press(&mut w, "routines:b1:runs-open:r1/summary");
    quiet(&mut w);
    let r = last(&w, "list_routine_runs");
    assert_eq!(
        (r["bot"].as_str(), r["routineId"].as_str()),
        (Some("b1"), Some("r1"))
    );
    assert!(said(&mut w, "Skipped"));
    assert!(said(&mut w, "The bot was busy."));
    assert!(said(&mut w, "Started by you"));
    press(&mut w, "routines:b1:runs-open:r1/summary");
    assert!(!said(&mut w, "The bot was busy."), "closing hides them");
}

#[test]
fn a_run_with_a_structured_result_shows_it_and_what_changed_since_the_run_before() {
    let mut w = routines();
    w.service.answer(
        "list_routine_runs",
        json!({"runs": [
            {"atMs": picture_now() - 60_000, "outcome": "sent",
                "structuredOutput": {"open": 3, "items": ["a"]},
                "diff": {"changes": [
                    {"path": "open", "before": "2", "after": "3"},
                    {"path": "items[0]", "after": "\"a\""},
                    {"path": "old", "before": "true"}], "truncated": true}},
            {"atMs": picture_now() - 120_000, "outcome": "sent",
                "structuredOutput": {"open": 2}},
            {"atMs": picture_now() - 180_000, "outcome": "sent"}]}),
    );
    press(&mut w, "routines:b1:runs-open:r1/summary");
    quiet(&mut w);
    assert!(said(&mut w, "Result: {\"items\":[\"a\"],\"open\":3}"));
    assert!(said(&mut w, "Result: {\"open\":2}"));
    assert!(said(&mut w, "Changed since last run"));
    assert!(said_part(&mut w, "open changed from 2 to 3"));
    assert!(said_part(&mut w, "items[0] added \"a\""));
    assert!(said_part(&mut w, "old removed true"));
    assert!(said(&mut w, "More changes are not shown."));
    assert!(!said_part(&mut w, "\"open\": 3"), "closed until asked");
    let first = format!(
        "routines:b1:run-result:r1:{}/summary",
        picture_now() - 60_000
    );
    press(&mut w, &first);
    assert!(
        said_part(&mut w, "\"open\": 3"),
        "the whole result, indented"
    );
}

#[test]
fn a_routine_with_no_past_runs_says_so() {
    let mut w = routines();
    w.service.answer("list_routine_runs", json!({"runs": []}));
    press(&mut w, "routines:b1:runs-open:r1/summary");
    quiet(&mut w);
    assert!(said(&mut w, "No runs yet."));
}

#[test]
fn a_run_that_was_skipped_for_a_sign_in_has_a_button_that_opens_the_browser() {
    let mut w = open("b1");
    w.service.answer(
        "list_routines",
        json!({"routines": [{"id": "r9", "name": "Read the docs", "prompt": "Read.", "enabled": true,
            "webhook": false, "chat": false, "precheck": "test -d notes",
            "schedule": {"frequency": "hourly", "interval": 2, "time": "09:00"},
            "lastRun": {"atMs": picture_now() - 60_000, "outcome": "skipped", "reason": "signed_out", "detail": "docs"},
            "backoff": {"failures": 3}}]}),
    );
    go_page(&mut w, ROUTINES);
    quiet(&mut w);
    assert!(said(&mut w, "The connector docs needs a sign-in."));
    assert!(said_part(&mut w, "3 failed in a row"));
    assert!(said_part(&mut w, "Checks first: "));
    assert!(said(&mut w, "Every 2 hours from 09:00, this Mac's time"));
    press(&mut w, "routine-r9-signin");
    let r = sent(&w, |r| r["type"] == "sign_in_connector");
    assert_eq!(
        (r["bot"].as_str(), r["name"].as_str()),
        (Some("b1"), Some("docs"))
    );
    quiet(&mut w);
    assert_eq!(w.rt.opened_urls(), ["https://docs.example.net/sign-in"]);
}

#[test]
fn a_refused_sign_in_says_why() {
    let mut w = open("b1");
    w.service.answer(
        "list_routines",
        json!({"routines": [{"id": "r9", "name": "Read the docs", "prompt": "Read.", "enabled": true,
            "webhook": false, "chat": false,
            "lastRun": {"atMs": picture_now() - 60_000, "outcome": "skipped", "reason": "signed_out", "detail": "docs"}}]}),
    );
    w.service
        .refuse("sign_in_connector", "forbidden", "sign in on the Mac");
    go_page(&mut w, ROUTINES);
    quiet(&mut w);
    press(&mut w, "routine-r9-signin");
    quiet(&mut w);
    assert!(said(&mut w, "sign in on the Mac"));
    assert!(w.rt.opened_urls().is_empty());
}

#[test]
fn the_later_turns_of_the_bot_are_under_the_list_and_cancel_takes_one_back() {
    let mut w = routines();
    assert!(said(&mut w, "Later turns"));
    assert!(said(
        &mut w,
        "Turns that start by themselves. Each runs once, when it is due, or when the bot is free after that."
    ));
    assert!(said(&mut w, "Ask whether the jam has set."));
    assert!(said(&mut w, "Look at the pear trees again."));
    assert_eq!(
        node(&mut w, "later-1-cancel")["label"],
        "Cancel the later turn: Ask whether the jam has set."
    );
    press(&mut w, "later-1-cancel");
    quiet(&mut w);
    let r = last(&w, "cancel_later");
    assert_eq!(
        (r["bot"].as_str(), r["later"].as_i64()),
        (Some("b1"), Some(1))
    );
    assert!(!said(&mut w, "Ask whether the jam has set."));
    assert!(said(&mut w, "Look at the pear trees again."));
}

#[test]
fn a_refused_cancel_says_why_and_keeps_the_turn() {
    let mut w = routines();
    w.service.refuse(
        "cancel_later",
        "no_such_later",
        "that later turn is not waiting",
    );
    press(&mut w, "later-2-cancel");
    quiet(&mut w);
    assert!(said(&mut w, "that later turn is not waiting"));
    assert!(said(&mut w, "Ask what to do with the leftover plums."));
}

// ---- The routine dialog ----

fn name_is(w: &mut World, name: &str) {
    assert_eq!(node(w, "routines:dialog:name")["value"], name);
}

#[test]
fn edit_opens_the_dialog_with_the_routine_and_save_sends_it_back_with_the_changes() {
    let mut w = routines();
    press(&mut w, "routine-r1-more");
    press(&mut w, "routine-r1-menu:0");
    assert!(said(&mut w, "Edit routine"));
    name_is(&mut w, "Morning digest");
    assert_eq!(
        node(&mut w, "routines:dialog:prompt")["value"],
        "Summarise what the project's bots did since yesterday."
    );
    assert_eq!(node(&mut w, "routines:dialog:time")["value"], "08:00");
    assert_eq!(node(&mut w, "routines:dialog:interval")["value"], "1");
    assert!(ticked(&mut w, "routines-scheduled"));
    assert!(!ticked(&mut w, "routines-after"));
    assert!(ticked(&mut w, "routines-chat"));
    assert_eq!(chosen(&mut w.rt, "routines:dialog:unit"), "day");
    assert!(
        w.rt.focus("routines:dialog:name"),
        "the name is where the cursor goes"
    );
    type_into(&mut w, "routines:dialog:name", " daily");
    choose(&mut w, "routines:dialog:unit", "week");
    assert!(!w.rt.press_key("routines-go"), "a week needs a day");
    press(&mut w, "routines-day-mon");
    press(&mut w, "routines-go");
    quiet(&mut w);
    let r = last(&w, "set_routine");
    let routine = &r["routine"];
    assert_eq!(routine["id"], "r1");
    assert_eq!(routine["name"], "Morning digest daily");
    assert_eq!(routine["enabled"], true);
    assert_eq!(
        routine["schedule"],
        json!({"frequency": "weekly", "interval": 1, "time": "08:00", "daysOfWeek": ["mon"]})
    );
    assert_eq!(routine["chat"], true);
    assert_eq!(routine["webhook"], false);
    assert!(routine.get("precheck").is_none());
    assert!(
        !has_key(&mut w.rt, "routines-dialog"),
        "the dialog closes when it went"
    );
    assert!(said(&mut w, "Saved"));
    assert!(said_part(&mut w, "Mon at 08:00, this Mac's time"));
}

#[test]
fn a_new_routine_needs_a_name_and_a_prompt_and_add_sends_it_without_an_id() {
    let mut w = routines();
    press(&mut w, "routines-new");
    press(&mut w, "routines:dialog:exact/summary");
    assert!(said(&mut w, "New routine"));
    assert!(
        ticked(&mut w, "routines-scheduled"),
        "a schedule is the first choice"
    );
    assert_eq!(node(&mut w, "routines:dialog:time")["value"], "09:00");
    assert!(
        !w.rt.press_key("routines-go"),
        "Add does nothing while the name and the prompt are empty"
    );
    assert_eq!(count(&w, "set_routine"), 0);
    type_into(&mut w, "routines:dialog:name", "Weekly tidy");
    assert!(!w.rt.press_key("routines-go"), "still no prompt");
    type_into(&mut w, "routines:dialog:prompt", "Tidy the notes.");
    choose(&mut w, "routines:dialog:unit", "week");
    press(&mut w, "routines-day-mon");
    retype(&mut w, "routines:dialog:time", "");
    assert!(
        !w.rt.press_key("routines-go"),
        "an empty time of day is not one"
    );
    retype(&mut w, "routines:dialog:time", "07:30");
    press(&mut w, "routines-go");
    quiet(&mut w);
    let r = last(&w, "set_routine");
    assert_eq!(r["bot"], "b1");
    assert_eq!(
        r["routine"],
        json!({"name": "Weekly tidy", "prompt": "Tidy the notes.", "enabled": true,
            "webhook": false, "chat": false,
            "schedule": {"frequency": "weekly", "interval": 1, "time": "07:30",
                "daysOfWeek": ["mon"]}})
    );
    assert!(!has_key(&mut w.rt, "routines-dialog"));
    assert!(said(&mut w, "Weekly tidy"));
    assert!(has_key(&mut w.rt, "routine-r-made-4"));
}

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
fn describe_schedule_previews_and_applies_parsed_fields_before_saving() {
    let mut w = routines();
    press(&mut w, "routines-new");
    press(&mut w, "routines:dialog:exact/summary");
    quiet(&mut w);
    assert!(
        !has_key(&mut w.rt, "routines-schedule-preview"),
        "preview banner is hidden while Describe schedule is empty"
    );
    type_into(&mut w, "routines:dialog:name", "Weekday standup");
    type_into(&mut w, "routines:dialog:prompt", "Summarize open tasks.");
    type_into(
        &mut w,
        "routines:dialog:describe",
        "every weekday at 9:30 AM America/New_York",
    );
    quiet(&mut w);
    assert!(
        has_key(&mut w.rt, "routines-schedule-preview"),
        "preview banner appears once Describe schedule has input"
    );
    assert!(said(&mut w, "Weekdays at 09:30 (America/New_York)"));
    assert!(said_part(
        &mut w,
        "Next runs: Mon, 2026-11-23 09:30 (-05:00)"
    ));
    assert_eq!(node(&mut w, "routines:dialog:time")["value"], "09:30");
    assert_eq!(node(&mut w, "routines:dialog:interval")["value"], "1");
    assert_eq!(chosen(&mut w.rt, "routines:dialog:unit"), "week");
    press(&mut w, "routines-go");
    quiet(&mut w);
    let sent = last(&w, "set_routine");
    assert_eq!(
        sent["routine"]["schedule"],
        json!({
            "frequency": "weekly",
            "interval": 1,
            "time": "09:30",
            "daysOfWeek": ["mon", "tue", "wed", "thu", "fri"],
            "timezone": "America/New_York",
        })
    );
}

#[test]
fn describe_schedule_does_not_clobber_manual_unit_change_on_subsequent_sync() {
    let mut w = routines();
    press(&mut w, "routines-new");
    press(&mut w, "routines:dialog:exact/summary");
    quiet(&mut w);
    type_into(&mut w, "routines:dialog:name", "Adjusted standup");
    type_into(&mut w, "routines:dialog:prompt", "Summarize open tasks.");
    type_into(
        &mut w,
        "routines:dialog:describe",
        "every weekday at 9:30 AM America/New_York",
    );
    quiet(&mut w);
    assert_eq!(chosen(&mut w.rt, "routines:dialog:unit"), "week");

    // Manually override the Unit dropdown after the preview has arrived.
    choose(&mut w, "routines:dialog:unit", "day");
    assert_eq!(chosen(&mut w.rt, "routines:dialog:unit"), "day");

    // Trigger subsequent sync() ticks from service frames; manual edit must NOT be reverted.
    w.service
        .send(json!({"type": "channels_changed", "bot": "b1"}));
    quiet(&mut w);
    assert_eq!(
        chosen(&mut w.rt, "routines:dialog:unit"),
        "day",
        "subsequent sync() must not revert manual dropdown edits"
    );

    press(&mut w, "routines-go");
    quiet(&mut w);
    let sent = last(&w, "set_routine");
    assert_eq!(
        sent["routine"]["schedule"],
        json!({
            "frequency": "daily",
            "interval": 1,
            "time": "09:30",
            "timezone": "America/New_York",
        })
    );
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

#[test]
fn cancel_and_escape_close_the_dialog_and_send_nothing() {
    let mut w = routines();
    press(&mut w, "routines-new");
    type_into(&mut w, "routines:dialog:name", "Draft");
    press(&mut w, "routines-cancel");
    assert!(!has_key(&mut w.rt, "routines-dialog"));
    press(&mut w, "routines-new");
    assert_eq!(
        node(&mut w, "routines:dialog:name")["value"],
        "",
        "a new dialog starts empty"
    );
    assert!(w.rt.key_down(&KeyEvent::new("Escape")));
    native::window::rest(&mut w.rt);
    assert!(!has_key(&mut w.rt, "routines-dialog"));
    assert_eq!(count(&w, "set_routine"), 0);
}

#[test]
fn a_dialog_that_starts_nothing_is_not_sent_and_says_what_to_choose() {
    let mut w = routines();
    press(&mut w, "routines-new");
    type_into(&mut w, "routines:dialog:name", "Never");
    type_into(&mut w, "routines:dialog:prompt", "Never runs.");
    press(&mut w, "routines-scheduled");
    press(&mut w, "routines-go");
    assert!(said(
        &mut w,
        "Choose what starts it: a schedule, another bot, a change in a connected app, a web address or a chat."
    ));
    assert_eq!(count(&w, "set_routine"), 0);
    assert!(has_key(&mut w.rt, "routines-dialog"), "it stays open");
}

#[test]
fn a_schedule_after_another_bot_and_a_watch_turn_each_other_off() {
    let mut w = routines();
    press(&mut w, "routines-new");
    more_options(&mut w);
    assert!(ticked(&mut w, "routines-scheduled"));
    press(&mut w, "routines-after");
    assert!(ticked(&mut w, "routines-after"));
    assert!(!ticked(&mut w, "routines-scheduled"));
    assert!(
        !has_key(&mut w.rt, "routines:dialog:interval"),
        "no schedule fields"
    );
    press(&mut w, "routines-watching");
    assert!(ticked(&mut w, "routines-watching"));
    assert!(!ticked(&mut w, "routines-after"));
    press(&mut w, "routines-scheduled");
    assert!(ticked(&mut w, "routines-scheduled"));
    assert!(!ticked(&mut w, "routines-watching"));
    press(&mut w, "routines-webhook");
    press(&mut w, "routines-chat");
    assert!(
        ticked(&mut w, "routines-scheduled"),
        "a web address and a chat go with a schedule"
    );
    assert!(ticked(&mut w, "routines-webhook") && ticked(&mut w, "routines-chat"));
}

#[test]
fn a_routine_after_another_bot_names_the_bot_and_how_its_turn_ends() {
    let mut w = routines();
    press(&mut w, "routines-new");
    more_options(&mut w);
    type_into(&mut w, "routines:dialog:name", "Follow");
    type_into(&mut w, "routines:dialog:prompt", "Check it.");
    press(&mut w, "routines-after");
    assert!(said(
        &mut w,
        "The routine gets the bot's last line in front of its prompt. A chain of these starts stops after 3 steps, and the routine starts at most 20 times an hour. A bot that is paused or busy is skipped."
    ));
    press(&mut w, "routines-go");
    assert!(said(&mut w, "Choose the bot it follows."));
    assert_eq!(count(&w, "set_routine"), 0);
    let options = {
        press(&mut w, "routines:dialog:after-bot");
        let o = options_of(&mut w.rt, "routines:dialog:after-bot");
        press(&mut w, "routines:dialog:after-bot");
        o
    };
    assert!(!options.contains(&"Maple".to_owned()), "not the bot itself");
    assert!(options.contains(&"Quill".to_owned()));
    choose(&mut w, "routines:dialog:after-bot", "Quill");
    assert_eq!(chosen(&mut w.rt, "routines:dialog:outcome"), "finishes");
    choose(&mut w, "routines:dialog:outcome", "ends either way");
    press(&mut w, "routines-go");
    quiet(&mut w);
    let routine = last(&w, "set_routine")["routine"].clone();
    assert_eq!(routine["after"], json!({"bot": "b2", "outcome": "any"}));
    assert!(routine.get("schedule").is_none());
}

#[test]
fn a_web_address_and_a_paired_chat_are_choices_of_their_own_with_their_notes() {
    let mut w = routines();
    press(&mut w, "routines-new");
    type_into(&mut w, "routines:dialog:name", "Hooked");
    type_into(&mut w, "routines:dialog:prompt", "Run on a call.");
    press(&mut w, "routines-scheduled");
    press(&mut w, "routines-webhook");
    assert!(said(
        &mut w,
        "The address is shown under the routine. Anyone on this Mac who knows it can start the routine. For a new address, turn this off and save, then turn it on and save."
    ));
    press(&mut w, "routines-chat");
    assert!(said(
        &mut w,
        "From Telegram, Discord or Slack: write /run and the routine's name in a paired chat."
    ));
    press(&mut w, "routines-go");
    quiet(&mut w);
    let routine = last(&w, "set_routine")["routine"].clone();
    assert_eq!(
        (routine["webhook"].clone(), routine["chat"].clone()),
        (json!(true), json!(true))
    );
    assert!(routine.get("schedule").is_none());
    assert!(said_part(
        &mut w,
        "Web address: http://127.0.0.1:47474/hook/"
    ));
}

#[test]
fn a_watch_chooses_a_connector_and_a_tool_and_sends_the_arguments_as_json() {
    let mut w = routines();
    press(&mut w, "routines-new");
    more_options(&mut w);
    type_into(&mut w, "routines:dialog:name", "Watch issues");
    type_into(&mut w, "routines:dialog:prompt", "Say what changed.");
    press(&mut w, "routines-watching");
    assert!(
        !w.rt.press_key("routines-go"),
        "a connector and a tool come first"
    );
    assert!(
        requests_of(&w.service, "list_connectors")
            .iter()
            .any(|r| r["bot"] == "b1"),
        "the bot's connectors are read for the dialog"
    );
    quiet(&mut w);
    let connectors = {
        press(&mut w, "routines:dialog:connector");
        let o = options_of(&mut w.rt, "routines:dialog:connector");
        press(&mut w, "routines:dialog:connector");
        o
    };
    // `<option value="" disabled>Choose…</option>` heads the list and cannot be chosen.
    assert_eq!(connectors, ["Choose…", "docs", "tracker"]);
    press(&mut w, "routines:dialog:connector");
    assert!(
        !w.rt.press_key("routines:dialog:connector:list:0"),
        "the placeholder takes no press"
    );
    press(&mut w, "routines:dialog:connector");
    choose(&mut w, "routines:dialog:connector", "tracker");
    let tools = {
        press(&mut w, "routines:dialog:tool-pick");
        let o = options_of(&mut w.rt, "routines:dialog:tool-pick");
        press(&mut w, "routines:dialog:tool-pick");
        o
    };
    assert_eq!(
        tools.len(),
        3,
        "the placeholder and the connector's own tools: {tools:?}"
    );
    assert!(tools.iter().any(|t| t.starts_with("list_issues")));
    let issues = tools
        .iter()
        .find(|t| t.starts_with("list_issues"))
        .cloned()
        .unwrap_or_default();
    choose(&mut w, "routines:dialog:tool-pick", &issues);
    retype(&mut w, "routines:dialog:args", "{\"state\": \"open\"}");
    assert_eq!(node(&mut w, "routines:dialog:every")["value"], "5");
    retype(&mut w, "routines:dialog:every", "4");
    assert!(
        !w.rt.press_key("routines-go"),
        "a watch looks every 5 minutes at the least"
    );
    retype(&mut w, "routines:dialog:every", "1441");
    assert!(!w.rt.press_key("routines-go"), "and every day at the most");
    retype(&mut w, "routines:dialog:every", "30");
    press(&mut w, "routines-go");
    quiet(&mut w);
    assert_eq!(
        last(&w, "set_routine")["routine"]["watch"],
        json!({"connector": "tracker", "tool": "list_issues",
            "arguments": {"state": "open"}, "every": 30})
    );
}

#[test]
fn the_arguments_of_a_watch_must_be_a_json_object() {
    let mut w = routines();
    press(&mut w, "routines-new");
    more_options(&mut w);
    type_into(&mut w, "routines:dialog:name", "Watch issues");
    type_into(&mut w, "routines:dialog:prompt", "Say what changed.");
    press(&mut w, "routines-watching");
    quiet(&mut w);
    choose(&mut w, "routines:dialog:connector", "tracker");
    let issues = {
        press(&mut w, "routines:dialog:tool-pick");
        let o = options_of(&mut w.rt, "routines:dialog:tool-pick");
        press(&mut w, "routines:dialog:tool-pick");
        o.into_iter()
            .find(|t| t.starts_with("list_issues"))
            .expect("a tool")
    };
    choose(&mut w, "routines:dialog:tool-pick", &issues);
    retype(&mut w, "routines:dialog:args", "{state");
    press(&mut w, "routines-go");
    assert!(said(
        &mut w,
        "The arguments must be JSON, like {\"state\": \"open\"}."
    ));
    assert_eq!(count(&w, "set_routine"), 0);
    retype(&mut w, "routines:dialog:args", "[1]");
    press(&mut w, "routines-go");
    assert!(said(
        &mut w,
        "The arguments must be a JSON object, like {\"state\": \"open\"}."
    ));
    retype(&mut w, "routines:dialog:args", "{\"state\": \"open\"}");
    press(&mut w, "routines-go");
    quiet(&mut w);
    let routine = last(&w, "set_routine")["routine"].clone();
    assert_eq!(
        routine["watch"],
        json!({"connector": "tracker", "tool": "list_issues",
            "arguments": {"state": "open"}, "every": 5})
    );
    assert!(routine.get("schedule").is_none());
}

#[test]
fn the_precheck_is_sent_trimmed_and_comes_with_its_note() {
    let mut w = routines();
    press(&mut w, "routines-new");
    more_options(&mut w);
    type_into(&mut w, "routines:dialog:name", "Checked");
    type_into(&mut w, "routines:dialog:prompt", "Go.");
    assert!(!said_part(&mut w, "Saving allows exactly this command"));
    type_into(
        &mut w,
        "routines:dialog:precheck",
        "  test -s notes/todo.md  ",
    );
    assert!(said(
        &mut w,
        "Runs before each run, without a model, in the bot's folder and under its limits. If it ends with 0, the bot runs and gets what it printed; any other end skips the run. Saving allows exactly this command for this routine, without asking again."
    ));
    press(&mut w, "routines-go");
    quiet(&mut w);
    assert_eq!(
        last(&w, "set_routine")["routine"]["precheck"],
        "test -s notes/todo.md"
    );
    assert!(said_part(&mut w, "Checks first: test -s notes/todo.md"));
}

#[test]
fn a_refused_save_says_why_in_the_dialog_which_stays_open_with_what_was_typed() {
    let mut w = routines();
    w.service
        .refuse("set_routine", "invalid_routine", "the name is already used");
    press(&mut w, "routines-new");
    type_into(&mut w, "routines:dialog:name", "Morning digest");
    type_into(&mut w, "routines:dialog:prompt", "Again.");
    press(&mut w, "routines-go");
    quiet(&mut w);
    assert!(has_key(&mut w.rt, "routines-dialog"));
    assert!(said(&mut w, "the name is already used"));
    name_is(&mut w, "Morning digest");
    assert!(
        !said(&mut w, "Saved"),
        "the page behind the dialog does not say Saved"
    );
    w.service
        .answer_with("set_routine", |_, _| json!({"routine": {}}));
    press(&mut w, "routines-go");
    quiet(&mut w);
    assert!(
        !has_key(&mut w.rt, "routines-dialog"),
        "it closes when the save went"
    );
}

// ---- Memory ----

fn note_key(whose: &str, name: &str) -> String {
    format!("{whose}-{name}")
}

#[test]
fn the_bots_notes_then_its_projects_each_in_its_words() {
    let mut w = memory("b1");
    for words in [
        "Maple's notes",
        "Only this bot reads them, at the start of every turn.",
        "Project notes",
        "Every bot in this project reads them, and can add to them.",
        "Layout",
        "firmware-layout.md, ",
        " B, ",
        "Update check",
        "Findings",
        "Words",
        "Deleted notes (1)",
    ] {
        assert!(said_part(&mut w, words), "the page says `{words}`");
    }
    assert!(!said_part(
        &mut w,
        "An installed agent keeps its own memory"
    ));
    let tree = w.rt.tree();
    let y = |text: &str| bounds_of(find(&tree, &|n| n["text"] == text).expect(text)).y;
    assert!(y("Maple's notes") < y("Layout"));
    assert!(y("Layout") < y("Project notes"));
    assert!(y("Project notes") < y("Findings"));
    assert!(has_key(&mut w.rt, "bot:b1-add"));
    assert!(has_key(&mut w.rt, "bot:b1-reload"));
    assert_eq!(
        node(&mut w, "bot:b1-firmware-layout.md-open")["label"],
        "Open firmware-layout.md"
    );
    // Each list was asked for the bot, and for the project; previews came with list_memory,
    // so zero N+1 read_memory requests were issued on initial load.
    let lists = requests_of(&w.service, "list_memory");
    assert!(
        lists
            .iter()
            .any(|r| r["bot"] == "b1" && r.get("projectId").is_none())
    );
    assert!(
        lists
            .iter()
            .any(|r| r["projectId"] == "p1" && r.get("bot").is_none())
    );
    assert!(
        requests_of(&w.service, "read_memory").is_empty(),
        "initial load must not issue N+1 read_memory requests"
    );
}

#[test]
fn a_bot_that_an_installed_agent_runs_says_its_memory_is_not_read() {
    let mut w = memory("b3");
    assert!(said(
        &mut w,
        "An installed agent is given these notes and the project's when a new conversation starts, so a change reaches it in the next one. It also keeps a memory of its own."
    ));
    assert!(said(&mut w, "Bram's notes"));
}

#[test]
fn a_bot_with_no_notes_says_so_and_offers_the_first() {
    let mut w = open("b1");
    w.service.answer("list_memory", json!({"notes": []}));
    go_page(&mut w, MEMORY);
    quiet(&mut w);
    assert!(said(
        &mut w,
        "No notes yet. The bot writes its own, or add one."
    ));
    assert!(said(
        &mut w,
        "No notes yet. The project's bots write them, or add one."
    ));
    press(&mut w, "bot:b1-add");
    assert!(said(&mut w, "Name"));
}

#[test]
fn a_note_opens_in_its_row_and_save_waits_for_a_change() {
    let mut w = memory("b1");
    press(&mut w, "bot:b1-firmware-layout.md-open");
    quiet(&mut w);
    let r = last(&w, "read_memory");
    assert_eq!(r["name"], "firmware-layout.md");
    let text = node(&mut w, "notes:bot:b1:text");
    assert!(
        text["value"]
            .as_str()
            .is_some_and(|t| t.starts_with("# Layout"))
    );
    assert_eq!(
        node(&mut w, "bot:b1-firmware-layout.md-open")["label"],
        "Close firmware-layout.md"
    );
    assert!(said(&mut w, "Text"));
    assert!(said(&mut w, "A note is at most 64 KiB."));
    assert!(
        !said(&mut w, "Name"),
        "an open note has its name in its row"
    );
    assert!(
        !w.rt.press_key("bot:b1-save"),
        "Save does nothing for a note that has not changed"
    );
    assert!(!said(&mut w, "Discard changes"));
    press(&mut w, "bot:b1-firmware-layout.md-open");
    assert!(!has_key(&mut w.rt, "notes:bot:b1:text"), "Close shuts it");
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
fn discarding_a_new_note_closes_it() {
    let mut w = memory("b1");
    press(&mut w, "bot:b1-add");
    type_into(&mut w, "notes:bot:b1:name", "idea.md");
    assert!(said(
        &mut w,
        "Unsaved. Save or discard before opening another note."
    ));
    press(&mut w, "bot:b1-discard");
    assert!(!has_key(&mut w.rt, "bot:b1-form"));
    assert_eq!(count(&w, "write_memory"), 0);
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
fn deleting_the_open_note_closes_the_editor() {
    let mut w = memory("b1");
    press(&mut w, "bot:b1-update-check.md-open");
    quiet(&mut w);
    press(&mut w, "bot:b1-update-check.md-more");
    press(&mut w, "bot:b1-update-check.md-menu:1");
    press(&mut w, "bot:b1-update-check.md-delete-yes");
    quiet(&mut w);
    assert!(!has_key(&mut w.rt, "notes:bot:b1:text"));
}

#[test]
fn a_refused_delete_says_why_in_the_row() {
    let mut w = memory("b1");
    w.service
        .refuse("delete_memory", "no_such_note", "that note is gone");
    press(&mut w, "bot:b1-update-check.md-more");
    press(&mut w, "bot:b1-update-check.md-menu:1");
    press(&mut w, "bot:b1-update-check.md-delete-yes");
    quiet(&mut w);
    assert!(said(&mut w, "that note is gone"));
    assert!(has_key(&mut w.rt, "bot:b1-update-check.md"));
    assert!(
        !said(&mut w, "Delete update-check.md?"),
        "the question is closed"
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
fn a_note_with_no_earlier_version_says_so() {
    let mut w = memory("b1");
    press(&mut w, "bot:b1-update-check.md-more");
    press(&mut w, "bot:b1-update-check.md-menu:0");
    quiet(&mut w);
    assert!(said(
        &mut w,
        "No earlier versions yet. One is kept each time this note is replaced or deleted."
    ));
}

#[test]
fn a_refused_restore_says_why_in_the_row() {
    let mut w = memory("b1");
    press(&mut w, "bot:b1-firmware-layout.md-more");
    press(&mut w, "bot:b1-firmware-layout.md-menu:0");
    quiet(&mut w);
    w.service.refuse(
        "restore_memory_version",
        "no_such_change",
        "that version is gone",
    );
    press(&mut w, "bot:b1-firmware-layout.md-restore-v1");
    quiet(&mut w);
    assert!(said(&mut w, "that version is gone"));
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
fn reload_asks_for_the_lists_again() {
    let mut w = memory("b1");
    let before = count(&w, "list_memory");
    press(&mut w, "bot:b1-reload");
    quiet(&mut w);
    assert!(count(&w, "list_memory") > before);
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
fn filter_notes_narrows_by_name_or_preview_and_clears() {
    let mut w = memory("b1");
    assert!(has_key(&mut w.rt, "bot:b1-firmware-layout.md"));
    assert!(has_key(&mut w.rt, "bot:b1-update-check.md"));
    assert!(!has_key(&mut w.rt, "bot:b1-filter-clear"));

    type_into(&mut w, "notes:bot:b1:filter", "layout");
    assert!(has_key(&mut w.rt, "bot:b1-firmware-layout.md"));
    assert!(!has_key(&mut w.rt, "bot:b1-update-check.md"));
    assert!(has_key(&mut w.rt, "bot:b1-filter-clear"));

    retype(&mut w, "notes:bot:b1:filter", "no-such-note");
    assert!(!has_key(&mut w.rt, "bot:b1-firmware-layout.md"));
    assert!(!has_key(&mut w.rt, "bot:b1-update-check.md"));
    assert!(said(&mut w, "No notes match “no-such-note”."));

    press(&mut w, "bot:b1-filter-clear");
    assert!(has_key(&mut w.rt, "bot:b1-firmware-layout.md"));
    assert!(has_key(&mut w.rt, "bot:b1-update-check.md"));
    assert!(!has_key(&mut w.rt, "bot:b1-filter-clear"));
}

#[test]
fn forget_a_topic_previews_first_invalidates_on_edit_and_removes_on_confirm() {
    let mut w = memory("b1");
    assert!(said_part(&mut w, "Forget a topic…"));
    press(&mut w, "bot:b1-forget/summary");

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
    assert!(said_part(&mut w, "Deleted notes (2)"));
    assert!(said_part(&mut w, "Removed 1 note"));
}

#[test]
fn a_project_has_its_own_notes_page() {
    let mut w = project_memory();
    assert!(said(&mut w, "Project notes"));
    assert!(said(
        &mut w,
        "Every bot in this project reads them, and can add to them."
    ));
    assert!(said_part(&mut w, "Findings"));
    assert!(!said_part(&mut w, "Maple's notes"));
    assert!(
        !said_part(&mut w, "Forget a topic…"),
        "forget_memory is bot-only"
    );
    press(&mut w, "project:p1-findings.md-open");
    quiet(&mut w);
    let r = last(&w, "read_memory");
    assert_eq!((r["projectId"].as_str(), r.get("bot")), (Some("p1"), None));
    type_into(&mut w, "notes:project:p1:text", "# Findings\n\nOne more.\n");
    press(&mut w, "project:p1-save");
    quiet(&mut w);
    let r = last(&w, "write_memory");
    assert_eq!(
        (r["projectId"].as_str(), r["name"].as_str(), r.get("bot")),
        (Some("p1"), Some("findings.md"), None)
    );
    assert!(said(&mut w, "Saved"));
}

// ---- Channels ----

/// Unfolds the steps and fields of an app that is not set up.
fn set_up(w: &mut World, kind: &str) {
    press(w, &format!("channels-{kind}-setup/summary"));
}

/// The page with no app set up.
fn with_no_app() -> World {
    let mut w = open("b1");
    let unset = |kind: &str| json!({"kind": kind, "hasToken": false, "pairing": false, "chats": [], "error": null});
    w.service.answer(
        "get_channels",
        json!({"channels": [unset("telegram"), unset("discord"), unset("slack")]}),
    );
    go_page(&mut w, CHANNELS);
    quiet(&mut w);
    w
}

#[test]
fn slack_is_set_up_from_its_steps_with_both_of_its_tokens() {
    let mut w = with_no_app();
    set_up(&mut w, "slack");
    assert!(said_part(&mut w, "Copy the manifest"));
    assert!(has_key(&mut w.rt, "channels-slack-open"));
    assert!(has_key(&mut w.rt, "channels-slack-manifest"));
    type_into(&mut w, "channels:b1:token-slack", "xoxb-made-up");
    assert!(
        !w.rt.press_key("channels-slack-save"),
        "Slack needs both the first time"
    );
    type_into(&mut w, "channels:b1:apptoken-slack", "xapp-made-up");
    press(&mut w, "channels-slack-save");
    quiet(&mut w);
    let r = last(&w, "set_channel");
    assert_eq!(
        (
            r["kind"].as_str(),
            r["token"].as_str(),
            r["appToken"].as_str()
        ),
        (Some("slack"), Some("xoxb-made-up"), Some("xapp-made-up"))
    );
    assert_eq!(typed(&w, "channels:b1:token-slack"), "");
    assert_eq!(typed(&w, "channels:b1:apptoken-slack"), "");
}

#[test]
fn the_groups_switch_sends_only_whether_it_answers_in_groups() {
    let mut w = channels();
    quiet(&mut w);
    assert!(
        !has_key(&mut w.rt, "channels-discord-groups"),
        "no token, no groups"
    );
    press(&mut w, "channels-telegram-groups");
    quiet(&mut w);
    let r = last(&w, "set_channel");
    assert_eq!(
        (
            r["kind"].as_str(),
            r["allowGroups"].as_bool(),
            r.get("token")
        ),
        (Some("telegram"), Some(true), None)
    );
    press(&mut w, "channels-telegram-groups");
    quiet(&mut w);
    assert_eq!(last(&w, "set_channel")["allowGroups"], false);
}

#[test]
fn what_a_chat_can_say_is_listed_once_asked_for() {
    let mut w = channels();
    quiet(&mut w);
    assert!(!said(&mut w, "/run routine"));
    press(&mut w, "channels-commands/summary");
    assert!(said(&mut w, "/run routine"));
    assert!(said_part(&mut w, "type a space before the /"));
}

#[test]
fn each_kind_has_its_token_its_chats_and_the_words_of_the_page() {
    let mut w = channels();
    quiet(&mut w);
    assert!(
        !has_key(&mut w.rt, "channels:b1:token-discord"),
        "an app that is not set up is one line"
    );
    assert!(said(
        &mut w,
        "Chat with this bot in a Discord direct message."
    ));
    set_up(&mut w, "discord");
    press(&mut w, "channels-telegram-tokens/summary");
    for words in [
        "Channels",
        "Write to this bot from a chat app. It answers when its turn ends; what it asks you is still answered here.",
        "Telegram",
        "Discord",
        "Slack",
        "Bot token",
        "Connected as @maple_bot",
        "Slack did not accept the token. Save a new one under Change tokens.",
        "Paste the token below and save.",
        "A saved token is never shown again; enter a new one to change it.",
        "Sam's phone",
    ] {
        assert!(said(&mut w, words), "the page says `{words}`");
    }
    assert_eq!(
        node(&mut w, "channels:b1:token-telegram")["placeholder"],
        "saved"
    );
    assert_eq!(node(&mut w, "channels:b1:token-discord")["placeholder"], "");
    assert_eq!(
        node(&mut w, "channels:b1:token-telegram")["label"],
        "Telegram bot token",
        "the words over both fields are the same, their spoken names are not"
    );
    assert_eq!(
        node(&mut w, "channels:b1:token-telegram")["role"],
        "password",
        "a token is not shown"
    );
    assert!(has_key(&mut w.rt, "channels-telegram-pair"));
    assert!(has_key(&mut w.rt, "channels-telegram-remove"));
    assert!(
        !has_key(&mut w.rt, "channels-discord-pair"),
        "no token, nothing to pair"
    );
    assert!(!has_key(&mut w.rt, "channels-discord-remove"));
    assert!(
        said_part(&mut w, "No chat is paired yet"),
        "Slack has a token and no chat"
    );
    assert_eq!(
        node(&mut w, "channels-telegram-remove")["label"],
        "Remove the Telegram token"
    );
    assert_eq!(
        node(&mut w, "channels-telegram-chat-1001-remove")["label"],
        "Remove Sam's phone"
    );
    assert_eq!(requests_of(&w.service, "get_channels")[0]["bot"], "b1");
}

#[test]
fn save_is_for_a_typed_token_and_sends_it_then_empties_the_field() {
    let mut w = channels();
    quiet(&mut w);
    set_up(&mut w, "discord");
    assert!(
        !w.rt.press_key("channels-discord-save"),
        "nothing typed, nothing to save"
    );
    type_into(&mut w, "channels:b1:token-discord", "  ");
    assert!(
        !w.rt.press_key("channels-discord-save"),
        "blanks are nothing"
    );
    type_into(&mut w, "channels:b1:token-discord", "made-up-token");
    press(&mut w, "channels-discord-save");
    quiet(&mut w);
    let r = last(&w, "set_channel");
    assert_eq!(
        (r["bot"].as_str(), r["kind"].as_str(), r["token"].as_str()),
        (Some("b1"), Some("discord"), Some("  made-up-token"))
    );
    assert_eq!(typed(&w, "channels:b1:token-discord"), "");
    assert!(said(&mut w, "✓ Saved"));
    assert!(said(&mut w, "Connecting…"));
    press(&mut w, "channels-discord-tokens/summary");
    assert_eq!(
        node(&mut w, "channels:b1:token-discord")["placeholder"],
        "saved"
    );
    assert!(
        has_key(&mut w.rt, "channels-discord-pair"),
        "with a token a chat can be paired"
    );
    assert!(said(
        &mut w,
        "No chat is paired yet. Choose Pair a chat, then send the code to the bot."
    ));
}

#[test]
fn enter_in_the_token_field_saves_it() {
    let mut w = channels();
    quiet(&mut w);
    set_up(&mut w, "discord");
    type_into(&mut w, "channels:b1:token-discord", "made-up-token");
    assert!(w.rt.key_down(&KeyEvent::new("Enter")));
    quiet(&mut w);
    assert_eq!(last(&w, "set_channel")["kind"], "discord");
}

#[test]
fn a_refused_token_says_why_by_its_field_and_keeps_what_was_typed() {
    let mut w = channels();
    quiet(&mut w);
    set_up(&mut w, "discord");
    w.service.refuse(
        "set_channel",
        "bad_token",
        "Discord did not accept that token",
    );
    type_into(&mut w, "channels:b1:token-discord", "made-up-token");
    press(&mut w, "channels-discord-save");
    quiet(&mut w);
    assert!(said(&mut w, "Discord did not accept that token"));
    assert_eq!(typed(&w, "channels:b1:token-discord"), "made-up-token");
    assert!(!said(&mut w, "✓ Saved"));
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
fn pair_a_chat_shows_the_code_with_the_time_left_and_takes_the_button_away() {
    let mut w = channels();
    quiet(&mut w);
    press(&mut w, "channels-telegram-pair");
    quiet(&mut w);
    let r = last(&w, "pair_channel");
    assert_eq!(
        (r["bot"].as_str(), r["kind"].as_str()),
        (Some("b1"), Some("telegram"))
    );
    assert!(said(
        &mut w,
        "Send this code to the bot in Telegram (5:00 left):"
    ));
    assert!(said(&mut w, "482913"));
    assert!(
        !has_key(&mut w.rt, "channels-telegram-pair"),
        "while a code is good"
    );
    assert!(has_key(&mut w.rt, "copy-channels-telegram-code"));
}

#[test]
fn a_refused_pairing_says_why_by_the_button() {
    let mut w = channels();
    quiet(&mut w);
    w.service
        .refuse("pair_channel", "no_channel", "set the token first");
    press(&mut w, "channels-telegram-pair");
    quiet(&mut w);
    assert!(said(&mut w, "set the token first"));
    assert!(!said_part(&mut w, "Send this code"));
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

#[test]
fn a_refused_chat_removal_says_why() {
    let mut w = channels();
    quiet(&mut w);
    w.service
        .refuse("remove_chat", "no_such_chat", "that chat is not paired");
    press(&mut w, "channels-telegram-chat-1001-remove");
    quiet(&mut w);
    assert!(said(&mut w, "that chat is not paired"));
    assert!(said(&mut w, "Sam's phone"));
}

#[test]
fn a_channel_that_is_not_connected_says_why_and_the_service_can_change_it_by_a_frame() {
    let mut w = open("b1");
    w.service.answer(
        "get_channels",
        json!({"channels": [
            {"kind": "telegram", "hasToken": true, "pairing": false, "chats": [],
                "error": "the token was refused"},
            {"kind": "discord", "hasToken": false, "pairing": false, "chats": [], "error": null}]}),
    );
    go_page(&mut w, CHANNELS);
    quiet(&mut w);
    assert!(said(
        &mut w,
        "Telegram is not connected: the token was refused"
    ));
    w.service.answer(
        "get_channels",
        json!({"channels": [
            {"kind": "telegram", "hasToken": true, "pairing": false,
                "chats": [{"chat": "7", "name": "Ola"}], "error": null},
            {"kind": "discord", "hasToken": false, "pairing": false, "chats": [], "error": null}]}),
    );
    w.service
        .send(json!({"type": "channels_changed", "bot": "b1"}));
    settle(&mut w.rt, |a| a.state.idle());
    settle(&mut w.rt, |a| {
        a.state
            .pages
            .get("channels:b1:list")
            .is_some_and(|v| v["channels"][0]["chats"][0]["name"] == "Ola")
    });
    native::window::rest(&mut w.rt);
    assert!(said(&mut w, "Ola"));
    assert!(!said_part(&mut w, "is not connected"));
}

// ---- Mail ----

#[test]
fn a_bot_with_mail_has_a_closed_line_with_the_count_of_the_open_ones() {
    let mut w = open("b1");
    quiet(&mut w);
    assert!(said(&mut w, "Messages with other bots, 2 open"));
    assert!(
        !said_part(&mut w, "Trace the updater's network calls."),
        "closed"
    );
    assert!(
        requests_of(&w.service, "list_mail")
            .iter()
            .any(|r| r["bot"] == "b1")
    );
}

#[test]
fn a_bot_with_no_mail_has_no_line() {
    let mut w = open("b5");
    quiet(&mut w);
    assert!(!said_part(&mut w, "Messages with other bots"));
}

#[test]
fn the_rows_say_to_whom_or_from_whom_what_and_how_it_stands() {
    let mut w = open("b1");
    quiet(&mut w);
    press(&mut w, "mail-open/summary");
    for words in [
        "To Quill",
        "From Quill",
        "Read updater and list the functions that touch the manifest.",
        "Which key signs the manifest, if any?",
        "Trace the updater's network calls.",
        "Answer: Fourteen, in four groups; the list is in notes/functions.md.",
        "Done",
        "Working",
        "Queued",
    ] {
        assert!(said(&mut w, words), "the page says `{words}`");
    }
    assert!(said_part(&mut w, "Today, "), "when it was sent");
    assert!(
        has_key(&mut w.rt, "mail-3-cancel") && has_key(&mut w.rt, "mail-2-cancel"),
        "what is waiting or under way can be cancelled"
    );
    assert!(!has_key(&mut w.rt, "mail-1-cancel"));
    assert_eq!(node(&mut w, "mail-3-cancel")["label"], "Cancel: To Quill");
}

#[test]
fn the_check_of_a_message_says_its_state_and_opens_to_the_command() {
    let mut w = open("b1");
    quiet(&mut w);
    press(&mut w, "mail-open/summary");
    assert!(said_part(&mut w, "Check: "));
    assert!(said_part(&mut w, ", Passed"));
    assert!(said_part(&mut w, ", Not run yet"));
    assert!(
        !said(&mut w, "test -s notes/functions.md"),
        "the command is in its own block once opened"
    );
    press(&mut w, "mail-check-1/summary");
    assert!(said(&mut w, "test -s notes/functions.md"));
}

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
fn a_refused_cancel_says_why_under_its_message() {
    let mut w = open("b1");
    quiet(&mut w);
    press(&mut w, "mail-open/summary");
    w.service
        .refuse("cancel_mail", "not_waiting", "the bot has taken it");
    press(&mut w, "mail-3-cancel");
    quiet(&mut w);
    assert!(said(&mut w, "the bot has taken it"));
    assert!(has_key(&mut w.rt, "mail-3-cancel"));
}

#[test]
fn mail_that_arrives_is_added_when_the_service_says_so() {
    let mut w = open("b1");
    quiet(&mut w);
    w.service.answer(
        "list_mail",
        json!({"mail": [{"seq": 9, "from": "b2", "to": "b1", "state": "waiting",
            "atMs": picture_now(), "text": "A new message."}]}),
    );
    w.service.send(json!({"type": "mail_changed"}));
    settle(&mut w.rt, |a| {
        a.state
            .pages
            .get("mail:b1")
            .is_some_and(|v| v["mail"][0]["seq"] == 9)
    });
    native::window::rest(&mut w.rt);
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

// ---- The pictures ----

#[test]
fn the_pictures_of_the_pages_are_what_they_were() {
    for name in [
        "routines",
        "routines-runs",
        "routines-later",
        "routine-dialog",
        "routine-watch",
        "memory",
        "memory-open",
        "channels",
        "mail",
    ] {
        run_script(
            &format!("botpages/{name}"),
            &["--bot-pages", "--snapshots", "tests/snapshots"],
        );
    }
}

#[test]
fn a_new_routine_is_made_in_the_kit_dialog() {
    let mut w = open("b1");
    go_page(&mut w, ROUTINES);
    quiet(&mut w);
    press(&mut w, "routines-new");
    assert!(has_key(&mut w.rt, "routines-dialog:scrim"));
    assert!(has_key(&mut w.rt, "routines-dialog:title"));
}

#[test]
fn a_listed_routine_says_the_days_and_the_zone_its_dialog_says() {
    let mut w = opened("b1");
    w.service.answer(
        "list_routines",
        json!({"routines": [{"id": "r8", "name": "Mail", "prompt": "Look.", "enabled": true,
            "webhook": false, "chat": false,
            "schedule": {"frequency": "weekly", "interval": 1, "time": "09:00",
                "daysOfWeek": ["mon", "tue", "wed", "thu", "fri"], "timezone": "Europe/Berlin"}}]}),
    );
    go_page(&mut w, ROUTINES);
    quiet(&mut w);
    assert!(said(&mut w, "Weekdays at 09:00, Europe/Berlin time"));
}

#[test]
fn a_new_routine_shows_the_common_fields_and_keeps_the_rest_behind_more_options() {
    let mut w = routines();
    press(&mut w, "routines-new");
    for key in [
        "routines:dialog:name",
        "routines:dialog:prompt",
        "routines-scheduled",
    ] {
        assert!(has_key(&mut w.rt, key), "{key} is there");
    }
    for key in ["routines:dialog:output_schema", "routines:dialog:time"] {
        assert!(!has_key(&mut w.rt, key), "{key} waits behind More options");
    }
    assert!(
        by_key(&mut w.rt, "routines-cancel").x < by_key(&mut w.rt, "routines-go").x,
        "the main button is the last one"
    );
    press(&mut w, "routines:dialog:exact/summary");
    assert!(has_key(&mut w.rt, "routines:dialog:time"));
    more_options(&mut w);
    assert!(has_key(&mut w.rt, "routines:dialog:output_schema"));
}

#[test]
fn what_can_start_a_routine_is_all_in_sight_at_once() {
    let mut w = routines();
    press(&mut w, "routines-new");
    for key in [
        "routines-scheduled",
        "routines-after",
        "routines-watching",
        "routines-webhook",
        "routines-chat",
    ] {
        assert!(has_key(&mut w.rt, key), "{key}");
    }
}
