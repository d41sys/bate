//! A project's Room and Surfaces, and the pane beside the conversation (a surface, a file of a bot),
//! through the window on the made-up service: what each shows in the page's words, and each action:
//! the request the service gets (command and fields) and what the window then shows.

#![cfg(feature = "gui")]

mod projects_world;
mod support;

use native::window::settle;
use projects_world::*;
use serde_json::json;
use support::*;

fn say(w: &mut World, key: &str, text: &str) {
    type_into(w, key, text);
}

fn sent_all(w: &mut World) {
    settle(&mut w.rt, |a| a.state.idle());
    native::window::rest(&mut w.rt);
}

// ---- Room ----------------------------------------------------------------------------------------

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

// ---- Surfaces ------------------------------------------------------------------------------------

// ---- The pane ----------------------------------------------------------------------------------

// ---- A file in the pane -----------------------------------------------------------------------

fn with_home(w: &mut World) {
    let dir = native::projects_made_up::home(&w.service);
    w.rt.update(move |a, _| a.projects.pane.keep_home(dir));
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

// ---- The crumb -----------------------------------------------------------------------------------

// ---- The pictures ----------------------------------------------------------------------------
