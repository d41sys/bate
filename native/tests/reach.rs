//! Features a person did not find: who has a bot's browser, said in its chat, and teaching a bot
//! from the + of the message box.

#![cfg(feature = "gui")]

mod support;

use native::app::App;
use native::palette;
use native::sheet;
use native::window::{rest, settle};
use serde_json::{Value, json};
use support::*;
use weft::KeyEvent;

fn press(w: &mut World, key: &str) {
    assert!(w.rt.press_key(key), "{key} is there");
    w.rt.finish_rows();
}

/// Waits for what the last press asked for, and for the rows it moved.
fn quiet(w: &mut World) {
    settle(&mut w.rt, |a| a.state.idle() && !sheet::busy(a));
    rest(&mut w.rt);
}

/// The service's row of `b1` gets `fields`, and the window is told the bots changed.
fn browser(w: &mut World, fields: Value) {
    let lists = requests_of(&w.service, "list_bots").len();
    w.service.change(move |d| {
        let row = d.bots.iter_mut().find(|b| b["id"] == "b1").expect("b1");
        let row = row.as_object_mut().expect("a row");
        for gone in ["browserTaken", "browserClosed", "browserUse", "recording"] {
            row.remove(gone);
        }
        row.extend(fields.as_object().expect("fields").clone());
    });
    w.service.send(json!({"type": "bots_changed"}));
    let service = &w.service;
    settle(&mut w.rt, |a: &App| {
        requests_of(service, "list_bots").len() > lists && a.state.idle()
    });
    rest(&mut w.rt);
}

fn sent(w: &mut World, command: &str) -> Value {
    let found = w.service.wait_request(|r| r["type"] == command);
    quiet(w);
    found
}

#[test]
fn the_chat_says_who_has_the_bots_browser_and_offers_what_can_be_done() {
    let mut w = opened("b1");
    assert!(!has_key(&mut w.rt, "browser-banner"));

    // The bot uses it, in this conversation.
    browser(&mut w, json!({"browserUse": "c-b1"}));
    assert!(shows(&mut w.rt, "Maple is using its browser."));
    // The same button comes first in every banner.
    let first = |w: &mut World, other: &str| {
        by_key(&mut w.rt, "show-browser").x < by_key(&mut w.rt, other).x
    };
    assert!(first(&mut w, "take-over-browser"));
    press(&mut w, "show-browser");
    assert_eq!(sent(&mut w, "show_browser")["bot"], "b1");
    press(&mut w, "take-over-browser");
    assert_eq!(sent(&mut w, "take_over_browser")["bot"], "b1");
    browser(&mut w, json!({"browserUse": "c-b1-plums"}));
    assert!(shows(
        &mut w.rt,
        "Maple is using its browser in another conversation."
    ));

    // The person has it.
    browser(&mut w, json!({"browserTaken": true}));
    // Nothing of the bot's waits for it yet.
    assert!(shows(&mut w.rt, "You have Maple's browser."));
    assert!(!shows(&mut w.rt, "Maple waits."));
    assert!(first(&mut w, "hand-back-browser"));
    browser(
        &mut w,
        json!({"browserTaken": true, "browserWaiting": true}),
    );
    assert!(shows(&mut w.rt, "You have Maple's browser. Maple waits."));
    assert!(!has_key(&mut w.rt, "take-over-browser"));
    press(&mut w, "hand-back-browser");
    assert_eq!(sent(&mut w, "hand_back_browser")["bot"], "b1");
    // And has closed it.
    browser(&mut w, json!({"browserTaken": true, "browserClosed": true}));
    assert!(shows(
        &mut w.rt,
        "You have Maple's browser, which is closed."
    ));
    assert!(has_key(&mut w.rt, "show-browser"));
    assert!(has_key(&mut w.rt, "hand-back-browser"));

    // The bot's engine stops: the person still has the browser, with no new row to say so.
    // That it no longer uses it shows that the frame is in.
    browser(
        &mut w,
        json!({"browserTaken": true, "browserClosed": true, "browserUse": "c-b1"}),
    );
    w.service
        .send(json!({"type": "engine_stopped", "bot": "b1"}));
    settle(&mut w.rt, |a| {
        a.state.bots.iter().all(|b| b.browser_use.is_none())
    });
    rest(&mut w.rt);
    assert!(shows(
        &mut w.rt,
        "You have Maple's browser, which is closed."
    ));
    browser(&mut w, json!({"browserUse": "c-b1"}));
    w.service
        .send(json!({"type": "engine_stopped", "bot": "b1"}));
    settle(&mut w.rt, |a| {
        a.state.bots.iter().all(|b| b.browser_use.is_none())
    });
    rest(&mut w.rt);
    assert!(!has_key(&mut w.rt, "browser-banner"));

    browser(&mut w, json!({}));
    assert!(!has_key(&mut w.rt, "browser-banner"));
}

#[test]
fn teach_this_in_the_plus_menu_records_from_the_chat_and_saves_only_after_a_review() {
    let mut w = opened("b1");
    press(&mut w, "attach");
    assert!(shows(&mut w.rt, "Attach files…"));
    assert!(shows(&mut w.rt, "Teach Maple a task…"));
    press(&mut w, "add-menu:1");
    assert!(shows(&mut w.rt, "Teach Maple a task"));
    assert!(shows(&mut w.rt, "Recorded: the pages you open"));
    assert!(shows(
        &mut w.rt,
        "Not recorded: what you type, which option you choose"
    ));
    assert!(shows(&mut w.rt, "Up to 100 steps are kept."));
    assert!(requests_of(&w.service, "start_recording").is_empty());

    press(&mut w, "sheet-go");
    let started = sent(&mut w, "start_recording");
    assert_eq!(started["bot"], "b1");
    settle(&mut w.rt, |a| a.state.bots.iter().any(|b| b.recording));
    rest(&mut w.rt);
    assert!(shows(
        &mut w.rt,
        "Recording what you do in Maple's browser."
    ));

    // Pressed twice before the reply: one stop, so the steps are not asked for again and lost.
    w.service.hold("stop_recording");
    assert!(w.rt.press_key("stop-recording"));
    w.rt.finish_rows();
    let _ = w.rt.press_key("stop-recording");
    w.service.wait_request(|r| r["type"] == "stop_recording");
    w.service.release("stop_recording");
    assert_eq!(sent(&mut w, "stop_recording")["bot"], "b1");
    assert_eq!(requests_of(&w.service, "stop_recording").len(), 1);
    // A press beside the review does not throw it away.
    w.rt.pointer_down(4.0, 700.0);
    w.rt.pointer_up(4.0, 700.0);
    let _ = w.rt.key_down(&KeyEvent::new("Escape"));
    rest(&mut w.rt);
    assert!(
        shows(&mut w.rt, "Review recorded skill"),
        "only Cancel does"
    );
    assert!(requests_of(&w.service, "save_recorded_skill").is_empty());
    assert!(shows(&mut w.rt, "Write no password here"));
    assert!(!has_key(&mut w.rt, "browser-banner"));
    press(&mut w, "sheet-go");
    let saved = sent(&mut w, "save_recorded_skill");
    assert_eq!(saved["bot"], "b1");
    assert!(
        saved["markdown"]
            .as_str()
            .is_some_and(|m| m.contains("recorded-workflow"))
    );
}

fn run(w: &mut World, words: &str) {
    assert!(w.rt.key_down(&KeyEvent::new("k").cmd()), "⌘K is taken");
    rest(&mut w.rt);
    type_into(w, palette::INPUT, words);
    assert!(w.rt.key_down(&KeyEvent::new("Enter")));
    rest(&mut w.rt);
}

#[test]
fn the_palette_teaches_starts_a_temporary_conversation_and_shows_the_changes() {
    let mut w = opened("b1");
    run(&mut w, "Teach Maple");
    assert!(shows(&mut w.rt, "Start recording"));
    press(&mut w, "sheet-cancel");

    run(&mut w, "Show what Maple changed");
    assert!(has_key(&mut w.rt, "changes"));

    run(&mut w, "New temporary conversation");
    let made = sent(&mut w, "new_conversation");
    assert_eq!(
        (&made["bot"], &made["ephemeral"]),
        (&json!("b1"), &json!(true))
    );
}

#[test]
fn teaching_is_not_offered_while_the_bot_records_or_works() {
    for row in [json!({"recording": true}), json!({"busy": true})] {
        let mut w = opened("b1");
        browser(&mut w, row);
        assert!(w.rt.key_down(&KeyEvent::new("k").cmd()));
        rest(&mut w.rt);
        type_into(&mut w, palette::INPUT, "Teach Maple");
        assert!(!shows(&mut w.rt, "Teach Maple a task…"));
        assert!(w.rt.key_down(&KeyEvent::new("Escape")));
        rest(&mut w.rt);
        press(&mut w, "attach");
        // The item is there, and off.
        let _ = w.rt.press_key("add-menu:1");
        w.rt.finish_rows();
        assert!(!shows(&mut w.rt, "Start recording"), "the item is off");
    }
}

#[test]
fn steps_left_out_of_a_recording_are_said_in_its_review() {
    let mut w = opened("b1");
    browser(&mut w, json!({"recording": true}));
    w.service.answer(
        "stop_recording",
        json!({"name": "long", "description": "Long.", "steps": 100, "cut": true,
               "markdown": "---\nname: long\ndescription: Long.\n---\n1. Open.\n"}),
    );
    press(&mut w, "stop-recording");
    sent(&mut w, "stop_recording");
    assert!(shows(&mut w.rt, "Only the first 100 steps were kept."));
}

#[test]
fn a_recording_is_thrown_away_from_its_banner() {
    let mut w = opened("b1");
    browser(&mut w, json!({"recording": true}));
    press(&mut w, "discard-recording");
    assert!(shows(&mut w.rt, "Discard all steps"), "asked once");
    assert!(requests_of(&w.service, "stop_recording").is_empty());
    press(&mut w, "discard-recording");
    let asked = sent(&mut w, "stop_recording");
    assert_eq!(
        (&asked["bot"], &asked["discard"]),
        (&json!("b1"), &json!(true))
    );
    assert!(!shows(&mut w.rt, "Review recorded skill"));
}

#[test]
fn a_stop_whose_reply_is_lost_with_the_connection_is_said_and_can_be_pressed_again() {
    let mut w = opened("b1");
    browser(&mut w, json!({"recording": true}));
    w.service.hold("stop_recording");
    press(&mut w, "stop-recording");
    let first = w.service.wait_request(|r| r["type"] == "stop_recording");
    // The service that comes back never had the stop: its rows still say that it records.
    w.service.change(|d| {
        let row = d.bots.iter_mut().find(|b| b["id"] == "b1").expect("b1");
        row["recording"] = json!(true);
    });
    w.service
        .send(json!({"type": "hello", "app": "appd", "protocols": [1], "pid": 2}));
    settle(&mut w.rt, |a| a.state.error.is_some() && a.state.idle());
    rest(&mut w.rt);
    assert!(shows(&mut w.rt, "The connection was lost"));
    press(&mut w, "stop-recording");
    w.service
        .wait_request(|r| r["type"] == "stop_recording" && r["id"] != first["id"]);
}

#[test]
fn an_armed_discard_does_not_outlive_its_recording() {
    let mut w = opened("b1");
    browser(&mut w, json!({"recording": true}));
    press(&mut w, "discard-recording");
    assert!(shows(&mut w.rt, "Discard all steps"));
    // It ends another way, and another recording starts.
    browser(&mut w, json!({}));
    browser(&mut w, json!({"recording": true}));
    assert!(!shows(&mut w.rt, "Discard all steps"), "asked again first");
}

#[test]
fn while_stop_is_waited_for_the_banner_says_so_and_a_discard_opens_no_review() {
    let mut w = opened("b1");
    browser(&mut w, json!({"recording": true}));
    w.service.hold("stop_recording");
    press(&mut w, "stop-recording");
    w.service.wait_request(|r| r["type"] == "stop_recording");
    assert!(shows(&mut w.rt, "Stopping…"));
    press(&mut w, "discard-recording");
    press(&mut w, "discard-recording");
    w.service
        .wait_request(|r| r["type"] == "stop_recording" && r["discard"] == true);
    // The Stop's answer comes after the Discard: it is nothing to show.
    w.service.release("stop_recording");
    quiet(&mut w);
    assert!(!shows(&mut w.rt, "Review recorded skill"));
    assert!(!shows(&mut w.rt, "Stopping…"));
}
