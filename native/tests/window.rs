//! The window against a made-up service on a socket, run with weft's runtime and no window: what
//! a person would see and do, and what the service gets.

#![cfg(feature = "gui")]

use native::app::{App, COMPOSER, LOG, STOP, picture_now};
use native::bridge::Bridge;
use native::fixture::{Data, Fixture};
use native::window::{runtime, settle};
use native::zone::Zone;
use serde_json::{Value, json};
use weft::{KeyEvent, Runtime};

/// The runtime, then the service: the window's connection ends before the service does.
struct World {
    rt: Runtime<App>,
    service: Fixture,
}

/// The window connected to the service, with no bot open.
fn world() -> World {
    let service = Fixture::start(Data::sample());
    let bridge = Bridge::start(service.socket().to_path_buf());
    let app = App::new(bridge, Zone::Fixed(0), Some(picture_now()), None);
    let mut rt = runtime(app, (1180.0, 760.0), 1.0, false);
    settle(&mut rt, |a| {
        a.connected() && !a.state.bots.is_empty() && !a.state.projects.is_empty()
    });
    World { rt, service }
}

/// The window with `bot` opened by a press on its row, and its conversation in.
fn opened(bot: &str) -> World {
    let mut w = world();
    assert!(
        w.rt.press_key(&format!("bot-{bot}")),
        "the row of {bot} is there"
    );
    let id = bot.to_owned();
    settle(&mut w.rt, move |a| {
        a.state.loaded && a.state.open.as_ref().is_some_and(|o| o.bot == id)
    });
    w.rt.finish_rows();
    w
}

/// Every text the window shows, in order.
fn texts(rt: &mut Runtime<App>) -> Vec<String> {
    fn walk(node: &Value, out: &mut Vec<String>) {
        if let Some(t) = node["text"].as_str() {
            out.push(t.to_owned());
        }
        for child in node["children"].as_array().into_iter().flatten() {
            walk(child, out);
        }
    }
    let mut out = Vec::new();
    walk(&rt.tree(), &mut out);
    out
}

/// The placeholder of the message box.
fn placeholder(rt: &mut Runtime<App>) -> String {
    fn find(node: &Value) -> Option<String> {
        if node["key"] == COMPOSER {
            return node["placeholder"].as_str().map(str::to_owned);
        }
        node["children"].as_array()?.iter().find_map(find)
    }
    find(&rt.tree()).expect("the message box is there")
}

/// How many times the window says that something works: a row of the sidebar for each bot that
/// does, and the mark under the last message when the open bot does.
fn workings(rt: &mut Runtime<App>) -> usize {
    texts(rt).iter().filter(|t| *t == "Working…").count()
}

fn shows(rt: &mut Runtime<App>, words: &str) -> bool {
    texts(rt).iter().any(|t| t.contains(words))
}

fn at_end(rt: &mut Runtime<App>) -> bool {
    let (_, offset) = rt.scroll_offset(LOG).expect("the log scrolls");
    let (_, extent) = rt.scroll_extent(LOG).expect("the log scrolls");
    extent > 0.0 && (extent - offset).abs() < 1.0
}

fn requests_of(service: &Fixture, command: &str) -> Vec<Value> {
    service
        .requests()
        .into_iter()
        .filter(|r| r["type"] == command)
        .collect()
}

#[test]
fn the_bots_are_listed_by_project_with_the_state_of_each() {
    let mut w = world();
    let all = texts(&mut w.rt);
    for words in [
        "Projects", "Orchard", "Harbor", "Bots", "Maple", "Quill", "Bram", "Moss", "Wren", "Sedge",
    ] {
        assert!(
            all.iter().any(|t| t == words),
            "{words} is listed in {all:?}"
        );
    }
    // The projects come before the bots in none; each bot is under its project.
    let at = |name: &str| all.iter().position(|t| t == name).expect(name);
    assert!(at("Orchard") < at("Maple") && at("Maple") < at("Quill") && at("Quill") < at("Bram"));
    assert!(at("Bram") < at("Harbor") && at("Harbor") < at("Moss"));
    assert!(at("Moss") < at("Bots") && at("Bots") < at("Wren") && at("Wren") < at("Sedge"));
    // The states: working, needing the person, paused.
    for words in ["Working…", "Needs you", "Paused"] {
        assert!(all.iter().any(|t| t == words), "{words} in {all:?}");
    }
    assert!(all.contains(&"Choose a bot to talk to.".to_owned()));
}

#[test]
fn a_press_on_a_bot_opens_its_conversation() {
    let mut w = opened("b1");
    assert!(shows(
        &mut w.rt,
        "Can you tidy up the notes about the orchard"
    ));
    assert!(shows(&mut w.rt, "Started the plum note"));
    assert_eq!(
        placeholder(&mut w.rt),
        "Message Maple",
        "the message box names the bot"
    );
    // The service was asked for that bot's conversation, and the message box has the focus.
    assert_eq!(requests_of(&w.service, "open_bot")[0]["bot"], "b1");
    assert_eq!(w.rt.focused().as_ref().map(|k| k.as_str()), Some(COMPOSER));
    assert!(at_end(&mut w.rt), "a conversation opens at its end");
    // Another bot: its own (empty) conversation replaces it.
    assert!(w.rt.press_key("bot-b5"));
    settle(&mut w.rt, |a| {
        a.state.loaded && a.state.open.as_ref().is_some_and(|o| o.bot == "b5")
    });
    assert!(!shows(&mut w.rt, "Started the plum note"));
    assert_eq!(placeholder(&mut w.rt), "Message Wren");
}

#[test]
fn a_reply_that_streams_in_appears_and_the_log_stays_at_its_end() {
    let mut w = opened("b1");
    assert!(at_end(&mut w.rt));
    let others = workings(&mut w.rt);
    w.service.say(
        "b1",
        json!({"type": "prompt", "nonce": "n9", "text": "Count the crates."}),
    );
    w.service
        .say("b1", json!({"type": "turn_start", "nonce": "n9"}));
    for n in 1..=24 {
        w.service.say(
            "b1",
            json!({"type": "text", "delta": format!("Crate number {n} is full.\n\n")}),
        );
    }
    settle(&mut w.rt, |a| {
        a.state.items.iter().any(
            |i| matches!(i, native::chat::Item::Reply { text, .. } if text.contains("number 24")),
        )
    });
    w.rt.finish_rows();
    // The reply is taller than the window: the message it answers is above what is drawn.
    assert!(
        w.rt.state()
            .state
            .items
            .iter()
            .any(|i| matches!(i, native::chat::Item::User(s) if s.text == "Count the crates."))
    );
    assert!(
        shows(&mut w.rt, "Crate number 24 is full."),
        "the newest words are drawn"
    );
    assert!(
        at_end(&mut w.rt),
        "the log holds on to its end as the reply grows"
    );
    assert_eq!(
        workings(&mut w.rt),
        others + 1,
        "the mark under the last message"
    );
    // The reply is one message, which grew: one reply item holds all of it.
    let replies = w
        .rt
        .state()
        .state
        .items
        .iter()
        .filter(|i| matches!(i, native::chat::Item::Reply { text, .. } if text.contains("Crate number 1 ")))
        .count();
    assert_eq!(replies, 1);
    // And when the turn ends the mark goes.
    w.service
        .say("b1", json!({"type": "turn_end", "reason": "done"}));
    settle(&mut w.rt, |a| !a.state.running);
    w.rt.finish_rows();
    assert_eq!(workings(&mut w.rt), others);
    assert!(at_end(&mut w.rt));
}

#[test]
fn a_reader_who_scrolled_up_is_left_where_they_are_when_more_arrives() {
    let mut w = opened("b1");
    assert!(w.rt.scroll_by(LOG, 0.0, -400.0));
    let before = w.rt.scroll_offset(LOG).unwrap().1;
    w.service
        .say("b1", json!({"type": "turn_start", "nonce": "n8"}));
    w.service
        .say("b1", json!({"type": "text", "delta": "Something new."}));
    settle(&mut w.rt, |a| a.state.running);
    assert!(!at_end(&mut w.rt));
    assert!((w.rt.scroll_offset(LOG).unwrap().1 - before).abs() < 1.0);
}

#[test]
fn a_typed_message_is_sent_with_enter_and_reaches_the_service() {
    let mut w = opened("b1");
    assert!(w.rt.type_text("Please water the pears."));
    assert!(w.rt.key_down(&KeyEvent::new("Enter")));
    let sent = w.service.wait_request(|r| r["type"] == "prompt");
    assert_eq!(sent["bot"], "b1");
    assert_eq!(sent["text"], "Please water the pears.");
    assert!(sent["nonce"].as_str().is_some_and(|n| !n.is_empty()));
    // The box is empty again, and the service's echo of the message is in the conversation.
    assert_eq!(w.rt.state().text, "");
    settle(&mut w.rt, |a| {
        a.state.items.iter().any(
            |i| matches!(i, native::chat::Item::User(s) if s.text == "Please water the pears."),
        )
    });
    w.rt.finish_rows();
    assert!(shows(&mut w.rt, "Please water the pears."));
    assert!(at_end(&mut w.rt), "the message the person sent is in view");
}

#[test]
fn shift_enter_is_a_new_line_and_the_send_button_sends() {
    let mut w = opened("b1");
    w.rt.type_text("first");
    w.rt.key_down(&KeyEvent::new("Enter").shift());
    w.rt.type_text("second");
    assert_eq!(w.rt.state().text, "first\nsecond");
    assert!(
        requests_of(&w.service, "prompt").is_empty(),
        "nothing was sent yet"
    );
    assert!(w.rt.press_key("send"));
    let sent = w.service.wait_request(|r| r["type"] == "prompt");
    assert_eq!(sent["text"], "first\nsecond");
}

#[test]
fn an_empty_message_is_not_sent() {
    let mut w = opened("b1");
    w.rt.type_text("   ");
    w.rt.key_down(&KeyEvent::new("Enter"));
    w.rt.press_key("send");
    assert!(requests_of(&w.service, "prompt").is_empty());
}

#[test]
fn stop_sends_stop_while_the_bot_works() {
    let mut w = opened("b1");
    assert!(
        w.rt.rect_of(STOP).is_none(),
        "no stop button while the bot is idle"
    );
    w.service.say(
        "b1",
        json!({"type": "prompt", "nonce": "n7", "text": "Go on."}),
    );
    w.service
        .say("b1", json!({"type": "turn_start", "nonce": "n7"}));
    settle(&mut w.rt, |a| a.state.running);
    w.rt.finish_rows();
    assert!(w.rt.rect_of(STOP).is_some(), "the stop button shows");
    assert!(w.rt.press_key(STOP));
    let stop = w.service.wait_request(|r| r["type"] == "abort");
    assert_eq!(stop["bot"], "b1");
}

#[test]
fn escape_stops_the_bot_too() {
    let mut w = opened("b1");
    w.service
        .say("b1", json!({"type": "turn_start", "nonce": "n7"}));
    settle(&mut w.rt, |a| a.state.running);
    w.rt.finish_rows();
    assert!(w.rt.key_down(&KeyEvent::new("Escape")));
    w.service.wait_request(|r| r["type"] == "abort");
}

#[test]
fn the_keyboard_moves_between_bots() {
    let mut w = opened("b1");
    // The next bot in the sidebar's order: Quill, then Bram.
    w.rt.key_down(&KeyEvent::new("]").cmd());
    settle(&mut w.rt, |a| {
        a.state.open.as_ref().is_some_and(|o| o.bot == "b2")
    });
    w.rt.key_down(&KeyEvent::new("3").cmd());
    settle(&mut w.rt, |a| {
        a.state.open.as_ref().is_some_and(|o| o.bot == "b3")
    });
    w.rt.key_down(&KeyEvent::new("[").cmd());
    settle(&mut w.rt, |a| {
        a.state.open.as_ref().is_some_and(|o| o.bot == "b2")
    });
    // Ctrl+Tab goes on, Ctrl+Shift+Tab goes back.
    w.rt.key_down(&KeyEvent::new("Tab").ctrl());
    settle(&mut w.rt, |a| {
        a.state.open.as_ref().is_some_and(|o| o.bot == "b3")
    });
    w.rt.key_down(&KeyEvent::new("Tab").ctrl().shift());
    settle(&mut w.rt, |a| {
        a.state.open.as_ref().is_some_and(|o| o.bot == "b2")
    });
    // A row is reached with Tab and opened with Enter.
    assert!(w.rt.focus("bot-b5"));
    w.rt.key_down(&KeyEvent::new("Enter"));
    settle(&mut w.rt, |a| {
        a.state.open.as_ref().is_some_and(|o| o.bot == "b5")
    });
}

#[test]
fn a_reply_that_ends_in_a_bot_that_is_not_open_is_marked_new() {
    let mut w = opened("b1");
    assert!(!shows(&mut w.rt, "New reply"));
    w.service
        .say("b5", json!({"type": "turn_end", "reason": "done"}));
    settle(&mut w.rt, |a| a.state.unread.contains("b5"));
    assert!(shows(&mut w.rt, "New reply"));
    assert!(w.rt.press_key("bot-b5"));
    settle(&mut w.rt, |a| {
        a.state.open.as_ref().is_some_and(|o| o.bot == "b5")
    });
    assert!(!shows(&mut w.rt, "New reply"));
}

#[test]
fn what_is_shown_can_be_selected_and_copied() {
    let mut w = opened("b1");
    assert!(w.rt.select_all_content());
    assert!(w.rt.copy_selection());
    let copied = w.rt.clipboard().expect("something was copied");
    assert!(copied.contains("Started the plum note"), "{copied}");
    assert!(
        copied.contains("Yes, please. Start with the plums"),
        "{copied}"
    );
}

#[test]
fn a_run_of_calls_opens_to_its_calls_and_folds_again() {
    let mut w = opened("b1");
    assert!(!shows(&mut w.rt, "ls notes | wc -l"));
    assert!(w.rt.press_key("run-3"));
    w.rt.finish_rows();
    assert!(shows(&mut w.rt, "ls notes | wc -l"));
    assert!(w.rt.press_key("run-3"));
    w.rt.finish_rows();
    assert!(!shows(&mut w.rt, "ls notes | wc -l"));
}

#[test]
fn a_conversation_can_be_started_anew() {
    let mut w = opened("b1");
    assert!(w.rt.press_key("new-conversation"));
    w.service.wait_request(|r| r["type"] == "new_conversation");
    settle(&mut w.rt, |a| {
        a.state
            .open
            .as_ref()
            .is_some_and(|o| o.conversation.as_deref() == Some("c-b1-new"))
            && a.state.loaded
    });
    w.rt.finish_rows();
    assert!(!shows(&mut w.rt, "Started the plum note"));
}
