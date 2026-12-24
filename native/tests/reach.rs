//! Features a person did not find: who has a bot's browser, said in its chat, and teaching a bot
//! from the + of the message box.

#![cfg(feature = "gui")]

mod support;

use native::app::App;
use native::sheet;
use native::window::{rest, settle};
use serde_json::{Value, json};
use support::*;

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
    assert!(shows(&mut w.rt, "Maple is using the browser."));
    press(&mut w, "show-browser");
    assert_eq!(sent(&mut w, "show_browser")["bot"], "b1");
    press(&mut w, "take-over-browser");
    assert_eq!(sent(&mut w, "take_over_browser")["bot"], "b1");
    browser(&mut w, json!({"browserUse": "c-b1-plums"}));
    assert!(shows(
        &mut w.rt,
        "Maple is using the browser in another conversation."
    ));

    // The person has it.
    browser(&mut w, json!({"browserTaken": true}));
    assert!(shows(&mut w.rt, "You have the browser. Maple waits."));
    assert!(!has_key(&mut w.rt, "take-over-browser"));
    press(&mut w, "hand-back-browser");
    assert_eq!(sent(&mut w, "hand_back_browser")["bot"], "b1");
    // And has closed it.
    browser(&mut w, json!({"browserTaken": true, "browserClosed": true}));
    assert!(shows(&mut w.rt, "The browser is closed. Maple waits."));
    assert!(has_key(&mut w.rt, "show-browser"));
    assert!(has_key(&mut w.rt, "hand-back-browser"));

    // Bot's engine stops: the person still has the browser.
    w.service
        .send(json!({"type": "engine_stopped", "bot": "b1"}));
    browser(&mut w, json!({"browserTaken": true}));
    assert!(shows(&mut w.rt, "You have the browser. Maple waits."));

    browser(&mut w, json!({}));
    assert!(!has_key(&mut w.rt, "browser-banner"));
}

#[test]
fn teach_this_in_the_plus_menu_records_from_the_chat_and_saves_only_after_a_review() {
    let mut w = opened("b1");
    press(&mut w, "attach");
    assert!(shows(&mut w.rt, "Attach files…"));
    press(&mut w, "add-menu:1");
    assert!(shows(&mut w.rt, "Teach Maple a task"));
    assert!(shows(&mut w.rt, "Recorded: the pages you open"));
    assert!(shows(
        &mut w.rt,
        "Not recorded: what you type in password fields"
    ));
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

    press(&mut w, "stop-recording");
    assert_eq!(sent(&mut w, "stop_recording")["bot"], "b1");
    assert!(shows(&mut w.rt, "Review recorded skill"));
    assert!(requests_of(&w.service, "save_recorded_skill").is_empty());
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
