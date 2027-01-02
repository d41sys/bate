//! Messages the person sends later: what the window asks the service for, and where the words are
//! when it does not go as asked, against the made-up service.

#![cfg(feature = "gui")]

mod support;

use native::app::COMPOSER;
use native::send_later;
use native::window::settle;
use support::*;

/// The window with `b1`'s pear conversation open: one message was too late to go, two wait.
fn pears() -> World {
    let mut w = opened("b1");
    settle(&mut w.rt, |a| a.state.idle());
    w.rt.finish_rows();
    press(&mut w, "talk-c-b1-pears");
    settle(&mut w.rt, |a| a.state.loaded && waiting(a) == 3);
    w.rt.finish_rows();
    w
}

fn waiting(app: &native::app::App) -> usize {
    send_later::listed(&app.state.pages).len()
}

#[test]
fn a_message_goes_later_and_the_box_is_empty() {
    let mut w = pears();
    type_into(&mut w, COMPOSER, "Water the young trees.");
    press(&mut w, "send-later");
    // In an hour, tonight, tomorrow.
    press(&mut w, "send-later-menu:2");
    let request = sent(&w, |r| r["type"] == "send_later");
    assert_eq!(request["text"], "Water the young trees.");
    assert_eq!(request["conversation"], "c-b1-pears");
    let at = request["at"].as_str().expect("a time of the clock");
    assert!(at.ends_with("T08:00"), "{at}");
    assert!(request["nonce"].is_string());
    assert!(requests_of(&w.service, "prompt").is_empty());
    settle(&mut w.rt, |a| waiting(a) == 4);
    assert_eq!(w.rt.state().text, "");
}

#[test]
fn a_message_that_cannot_wait_is_in_the_box_again() {
    let mut w = pears();
    let why = "20 messages already wait to be sent later by this bot.";
    w.service.refuse("send_later", "timed_full", why);
    type_into(&mut w, COMPOSER, "Water the young trees.");
    press(&mut w, "send-later");
    press(&mut w, "send-later-menu:0");
    settle(&mut w.rt, |a| a.text == "Water the young trees.");
    assert!(shows(&mut w.rt, why));
}

#[test]
fn a_message_taken_back_stands_before_what_is_typed_with_its_files() {
    let mut w = pears();
    type_into(&mut w, COMPOSER, "And the plums?");
    press(&mut w, "timed-back-3");
    settle(&mut w.rt, |a| waiting(a) == 2 && a.state.idle());
    let app = w.rt.state();
    assert!(app.text.starts_with("Compare these two photos"));
    assert!(app.text.ends_with("And the plums?"));
    assert_eq!(app.state.files.len(), 2);
}
