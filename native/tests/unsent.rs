//! Messages that were written and not sent: the lists say so as soon as their conversation is left
//! and no longer once they are sent, and what Today throws away comes back whole, but never over
//! newer words. Against the made-up service.

#![cfg(feature = "gui")]

mod support;

use native::app::{COMPOSER, picture_now};
use native::window::{rest, settle};
use serde_json::json;
use support::*;

/// The service has `words` as the draft of `conversation`, written `hours` ago, and says so.
fn left(w: &mut World, conversation: &str, words: &str, hours: i64) {
    w.service.change(|d| {
        d.drafts.insert(conversation.into(), words.into());
        (d.draft_times).insert(conversation.into(), picture_now() - hours * 3_600_000);
    });
    let bot = &conversation[2..4];
    w.service
        .send(json!({"type": "draft_changed", "bot": bot, "conversation": conversation}));
    let asked = requests_of(&w.service, "list_drafts").len();
    let service = &w.service;
    settle(&mut w.rt, |a| {
        requests_of(service, "list_drafts").len() > asked && a.state.idle()
    });
    rest(&mut w.rt);
}

fn draft(w: &World, conversation: &str) -> Option<String> {
    let mut found = None;
    w.service
        .change(|d| found = d.drafts.get(conversation).cloned());
    found
}

fn press_and_wait(w: &mut World, key: &str) {
    press(w, key);
    settle(&mut w.rt, |a| a.state.idle());
    rest(&mut w.rt);
}

#[test]
fn what_is_left_in_the_box_is_a_sign_in_the_lists_until_it_is_sent() {
    let mut w = opened("b1");
    type_into(&mut w, COMPOSER, "Which pears keep best?");
    w.rt.advance(0.5);
    settle(&mut w.rt, |a| a.state.idle());
    rest(&mut w.rt);
    assert!(!has_key(&mut w.rt, "bot-unsent-b1"), "it is in front");
    assert!(!shows(&mut w.rt, "Draft:"));

    press_and_wait(&mut w, "talk-c-b1-plums");
    assert!(has_key(&mut w.rt, "bot-unsent-b1"));
    assert!(shows(&mut w.rt, "Draft: Which pears keep best?"));

    press_and_wait(&mut w, "talk-c-b1");
    assert!(!has_key(&mut w.rt, "bot-unsent-b1"), "in front again");
    press_and_wait(&mut w, "send");
    press_and_wait(&mut w, "talk-c-b1-plums");
    assert!(!has_key(&mut w.rt, "bot-unsent-b1"), "it was sent");
    assert!(!shows(&mut w.rt, "Draft:"));
}

#[test]
fn a_discarded_draft_comes_back_whole_but_never_over_newer_words() {
    let mut w = world();
    press_and_wait(&mut w, "today");
    left(&mut w, "c-b5", "Just now", 0);
    assert!(!shows(&mut w.rt, "Not Sent Yet"), "too young for Today");
    let words = "Less sugar next time. ".repeat(20);
    left(&mut w, "c-b1-plums", &words, 3);
    assert!(shows(&mut w.rt, "Not Sent Yet"));
    assert!(!has_key(&mut w.rt, "unsent-c-b5"));

    press_and_wait(&mut w, "unsent-discard-c-b1-plums");
    assert_eq!(draft(&w, "c-b1-plums"), None);
    press_and_wait(&mut w, "unsent-undo-c-b1-plums");
    assert_eq!(draft(&w, "c-b1-plums"), Some(words));
    assert!(has_key(&mut w.rt, "unsent-discard-c-b1-plums"));

    press_and_wait(&mut w, "unsent-discard-c-b1-plums");
    left(&mut w, "c-b1-plums", "Something newer", 0);
    press_and_wait(&mut w, "unsent-undo-c-b1-plums");
    assert_eq!(draft(&w, "c-b1-plums").as_deref(), Some("Something newer"));
    assert!(shows(&mut w.rt, "Not put back"));
}

#[test]
fn a_draft_discarded_on_today_is_not_saved_again_by_the_box_it_was_left_in() {
    let mut w = opened("b1");
    type_into(&mut w, COMPOSER, "Never mind");
    press_and_wait(&mut w, "today");
    left(&mut w, "c-b1", "Never mind", 3);
    press_and_wait(&mut w, "unsent-discard-c-b1");
    press_and_wait(&mut w, "bot-b1");
    assert_eq!(w.rt.state().text, "");

    // What is written there before the time for Undo is over stays.
    type_into(&mut w, COMPOSER, "Another thought");
    press_and_wait(&mut w, "talk-c-b1-plums");
    assert_eq!(draft(&w, "c-b1").as_deref(), Some("Another thought"));
    press_and_wait(&mut w, "talk-c-b1");
    assert_eq!(w.rt.state().text, "Another thought");
}
