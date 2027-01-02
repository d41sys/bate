//! Features a person did not find: who has a bot's browser, said in its chat, and teaching a bot
//! from the + of the message box.

#![cfg(feature = "gui")]

mod support;

use native::app::App;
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
fn teach_this_in_the_plus_menu_records_from_the_chat_and_saves_only_after_a_review() {
    let mut w = opened("b1");
    press(&mut w, "attach");
    assert!(shows(&mut w.rt, "Attach files…"));
    assert!(shows(&mut w.rt, "Teach Maple a task…"));
    press(&mut w, "add-menu:4");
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
fn a_picture_lost_with_the_connection_is_asked_for_again() {
    let mut w = world();
    w.service.change(|d| {
        d.step_frames
            .insert("b1".to_owned(), vec![json!({"id": "f1"})]);
    });
    w.service.hold("get_step_frame");
    for entry in [
        json!({"type": "tool_start", "call": "look", "tool": "browser", "args": {}}),
        json!({"type": "tool_end", "call": "look", "output": "", "isError": false}),
        json!({"type": "tool_pictures", "call": "look", "frames": ["f1"]}),
    ] {
        w.service.say("b1", entry);
    }
    press(&mut w, "bot-b1");
    settle(&mut w.rt, |a| a.state.loaded);
    rest(&mut w.rt);
    let asked = |w: &mut World, times: usize| {
        let service = &w.service;
        settle(&mut w.rt, |_| {
            requests_of(service, "get_step_frame").len() == times
        });
    };
    asked(&mut w, 1);
    lose_connection(&mut w);
    w.service
        .send(json!({"type": "hello", "app": "appd", "protocols": [1], "pid": 2}));
    asked(&mut w, 2);
}

#[test]
fn the_filmstrip_can_be_refreshed_again_after_the_connection_was_lost() {
    let mut w = opened("b1");
    w.service.hold("list_step_frames");
    w.rt.update(|app, _| native::filmstrip::toggle_open(app));
    w.service.wait_request(|r| r["type"] == "list_step_frames");
    lose_connection(&mut w);
    assert!(!w.rt.state().filmstrip.loading_list);
    // Pressed with no connection, it says so at once.
    w.rt.update(|app, _| native::filmstrip::refresh(app));
    let strip = &w.rt.state().filmstrip;
    assert!(!strip.loading_list && strip.error.is_some());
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
fn a_skill_from_the_chat_is_read_changed_and_saved_and_a_draft_that_is_not_waited_for_is_stopped() {
    let mut w = opened("b1");
    w.service.hold("draft_skill");
    press(&mut w, "attach");
    press(&mut w, "add-menu:5");
    let asked = w.service.wait_request(|r| r["type"] == "draft_skill");
    assert!(shows(&mut w.rt, "Writing the draft…"));
    press(&mut w, "sheet-cancel");
    let stopped = w.service.wait_request(|r| r["type"] == "stop_aside");
    assert_eq!(stopped["request"], asked["id"]);
    w.service.release("draft_skill");
    quiet(&mut w);
    assert!(
        !has_key(&mut w.rt, "sheet-panel"),
        "a late draft opens nothing"
    );

    press(&mut w, "attach");
    press(&mut w, "add-menu:5");
    quiet(&mut w);
    type_into(&mut w, "skills:draft:name", "-here");
    assert!(requests_of(&w.service, "save_skill").is_empty());
    press(&mut w, "sheet-go");
    let saved = sent(&mut w, "save_skill");
    assert_eq!(
        (&saved["bot"], &saved["name"]),
        (&json!("b1"), &json!("frost-dates-here"))
    );
    assert!(saved["text"].as_str().unwrap().contains("## Steps"));
    assert!(!has_key(&mut w.rt, "sheet-panel"));
}
