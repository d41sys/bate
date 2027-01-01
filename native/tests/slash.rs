//! What a `/` in the message box calls up, through the window against the made-up service: when the
//! list is there, what its keys and the pointer choose, and what the service is then asked.

#![cfg(feature = "gui")]

mod support;

use native::app::COMPOSER;
use native::slash::{LIST, prompt_key};
use native::window::{rest, settle};
use serde_json::json;
use support::*;
use weft::KeyEvent;

fn key(w: &mut World, name: &str) {
    w.rt.key_down(&KeyEvent::new(name));
    rest(&mut w.rt);
}

/// Types `words` in the message box, and waits for the skills the first `/` asks for.
fn typed(w: &mut World, words: &str) {
    type_into(w, COMPOSER, words);
    settle(&mut w.rt, |a| a.state.idle());
    rest(&mut w.rt);
}

/// What the message box holds.
fn held(w: &mut World) -> String {
    node_of(&mut w.rt, COMPOSER).expect("the box")["value"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

#[test]
fn a_path_and_a_word_that_names_nothing_are_sent_as_they_are() {
    for words in ["/usr/bin", "/zzz", "/plan the week"] {
        let mut w = opened("b1");
        typed(&mut w, words);
        assert!(!has_key(&mut w.rt, LIST), "{words}");
        key(&mut w, "Enter");
        sent(&w, |r| r["type"] == "prompt" && r["text"] == words);
    }
}

#[test]
fn a_draft_that_begins_with_a_slash_calls_up_nothing() {
    let mut w = opened("b1");
    typed(&mut w, "/");
    press(&mut w, "bot-b3");
    settle(&mut w.rt, |a| a.state.loaded && a.state.idle());
    rest(&mut w.rt);
    assert!(!has_key(&mut w.rt, LIST), "another conversation");
    press(&mut w, "bot-b1");
    settle(&mut w.rt, |a| a.state.loaded && a.state.idle());
    rest(&mut w.rt);
    assert_eq!(held(&mut w), "/", "the draft is back");
    assert!(!has_key(&mut w.rt, LIST));
}

#[test]
fn a_saved_prompt_goes_into_the_box_with_the_caret_at_its_mark_and_is_not_sent() {
    let mut w = opened("b1");
    w.service.answer(
        "list_saved_prompts",
        json!({"prompts": [{"name": "customer", "text": "Gửi khách $(date):\n{cursor}\nThanks"}]}),
    );
    typed(&mut w, "/cust");
    assert!(has_key(&mut w.rt, &prompt_key("customer")));
    assert!(shows(&mut w.rt, "Saved prompts"));
    key(&mut w, "Enter");
    assert_eq!(held(&mut w), "Gửi khách $(date):\n\nThanks");
    assert!(!has_key(&mut w.rt, LIST));
    assert!(requests_of(&w.service, "prompt").is_empty());
    // What is typed next lands where the mark was.
    assert!(w.rt.type_text("Lan"));
    rest(&mut w.rt);
    assert_eq!(held(&mut w), "Gửi khách $(date):\nLan\nThanks");
}
