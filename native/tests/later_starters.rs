//! The later turns of a conversation and the page of a conversation with nothing said yet: what
//! the window asks for and sends, and what it shows then, against the made-up service.

#![cfg(feature = "gui")]

mod support;

use native::app::COMPOSER;
use native::later;
use native::window::settle;
use serde_json::{Value, json};
use support::*;

/// Takes in what the service has sent so far: a frame sent after it is answered once the ones
/// before it were taken in, so the answer says they were.
fn barrier(w: &mut World) {
    let lists = requests_of(&w.service, "list_bots").len();
    w.service.send(json!({"type": "bots_changed"}));
    let service = &w.service;
    settle(&mut w.rt, |_| {
        requests_of(service, "list_bots").len() > lists
    });
}
/// The window with `b1`'s plum conversation open: two later turns wait in it.
fn plums() -> World {
    let mut w = opened("b1");
    // The sidebar lists the bot's conversations when the service has said them.
    settle(&mut w.rt, |a| a.state.idle());
    w.rt.finish_rows();
    press(&mut w, "talk-c-b1-plums");
    settle(&mut w.rt, |a| a.state.loaded && later::listed(a).len() == 2);
    w.rt.finish_rows();
    w
}

/// The window with an empty conversation open: Wren has nothing said yet, and is not at work.
fn fresh() -> World {
    let mut w = world();
    w.service.change(|d| {
        d.transcripts.insert("b5".into(), Vec::new());
    });
    assert!(w.rt.press_key("bot-b5"));
    settle(&mut w.rt, |a| a.state.loaded && a.state.idle());
    w.rt.finish_rows();
    w
}

fn list_later(w: &World) -> Vec<Value> {
    requests_of(&w.service, "list_later")
}

/// The fields of a request that name what it is about.
fn about(request: &Value) -> (Option<&str>, Option<&str>) {
    (request["bot"].as_str(), request["conversation"].as_str())
}

fn texts_under(w: &mut World, key: &str) -> Vec<String> {
    fn walk(node: &Value, out: &mut Vec<String>) {
        if let Some(t) = node["text"].as_str() {
            out.push(t.to_owned());
        }
        for child in node["children"].as_array().into_iter().flatten() {
            walk(child, out);
        }
    }
    let tree = w.rt.tree();
    let mut out = Vec::new();
    walk(
        find(&tree, &|n| n["key"] == key).unwrap_or_else(|| panic!("no element `{key}`")),
        &mut out,
    );
    out
}

fn focused(w: &World) -> Option<String> {
    w.rt.focused().map(|k| k.as_str().to_owned())
}

// ---- Later turns ----

#[test]
fn a_press_on_the_cross_takes_the_later_turn_back_and_it_leaves_the_list() {
    let mut w = plums();
    press(&mut w, "later-cancel-1");
    let sent = w.service.wait_request(|r| r["type"] == "cancel_later");
    assert_eq!(
        (sent["bot"].as_str(), sent["later"].as_i64()),
        (Some("b1"), Some(1))
    );
    assert!(
        sent.get("conversation").is_none(),
        "the field is `later`, the request's own `id` is not the turn's"
    );
    settle(&mut w.rt, |a| later::listed(a).len() == 1);
    w.rt.finish_rows();
    assert!(!has_key(&mut w.rt, "later-1"));
    assert!(has_key(&mut w.rt, "later-2"));
    assert!(!shows(&mut w.rt, "Ask whether the jam has set."));
    // It was asked again, by the answer and by the service's own `later_changed`.
    assert!(list_later(&w).len() >= 3);
    assert!(!has_key(&mut w.rt, "later-error"));
    // The last one: nothing is drawn.
    press(&mut w, "later-cancel-2");
    settle(&mut w.rt, |a| later::listed(a).is_empty());
    w.rt.finish_rows();
    assert!(!has_key(&mut w.rt, "later"));
}

#[test]
fn another_conversation_shows_its_own_later_turns_and_none_of_the_one_left() {
    let mut w = plums();
    press(&mut w, "talk-c-b1");
    // At once, before anything is said: the turns of the plum conversation are not these.
    assert!(!has_key(&mut w.rt, "later"));
    settle(&mut w.rt, |a| a.state.loaded && a.state.idle());
    w.rt.finish_rows();
    assert!(!has_key(&mut w.rt, "later"));
    assert_eq!(
        about(list_later(&w).last().unwrap()),
        (Some("b1"), Some("c-b1"))
    );
    press(&mut w, "talk-c-b1-pears");
    settle(&mut w.rt, |a| a.state.loaded && later::listed(a).len() == 1);
    w.rt.finish_rows();
    assert_eq!(
        about(list_later(&w).last().unwrap()),
        (Some("b1"), Some("c-b1-pears"))
    );
    assert_eq!(
        texts_under(&mut w, "later"),
        ["Wed 09:00", "Look at the pear trees again."]
    );
    // A frame of the conversation left asks for nothing: it is not listened to.
    let before = list_later(&w).len();
    w.service
        .send(json!({"type": "later_changed", "bot": "b1", "conversation": "c-b1-plums"}));
    barrier(&mut w);
    assert_eq!(list_later(&w).len(), before);
}

#[test]
fn another_bot_has_its_own_list_and_a_new_conversation_starts_with_none() {
    let mut w = plums();
    press(&mut w, "bot-b2");
    settle(&mut w.rt, |a| a.state.loaded && a.state.idle());
    w.rt.finish_rows();
    assert!(!has_key(&mut w.rt, "later"));
    assert_eq!(
        about(list_later(&w).last().unwrap()),
        (Some("b2"), Some("c-b2"))
    );
    // Back to the bot whose conversation had two: its current one has none.
    press(&mut w, "bot-b1");
    settle(&mut w.rt, |a| a.state.loaded && a.state.idle());
    w.rt.finish_rows();
    assert_eq!(
        about(list_later(&w).last().unwrap()),
        (Some("b1"), Some("c-b1"))
    );
    // A new conversation is another conversation: when the service has made it, it is asked for.
    press(&mut w, "new-conversation");
    settle(&mut w.rt, |a| {
        a.state
            .open
            .as_ref()
            .and_then(|o| o.conversation.as_deref())
            == Some("c-b1-new")
            && a.state.loaded
            && a.state.idle()
    });
    w.rt.finish_rows();
    assert_eq!(
        about(list_later(&w).last().unwrap()),
        (Some("b1"), Some("c-b1-new"))
    );
    assert!(!has_key(&mut w.rt, "later"));
}

// ---- The conversation with nothing said ----

#[test]
fn a_starter_goes_on_in_the_box_and_the_page_is_left_when_the_message_is_sent() {
    let mut w = fresh();
    press(&mut w, "starter-read-a-web-page");
    assert!(w.rt.type_text("the garden."));
    w.rt.finish_rows();
    assert_eq!(
        w.rt.state().text,
        "Read this page and tell me what matters in it: the garden."
    );
    press(&mut w, "send");
    let sent = w.service.wait_request(|r| r["type"] == "prompt");
    assert_eq!(
        (sent["bot"].as_str(), sent["text"].as_str()),
        (
            Some("b5"),
            Some("Read this page and tell me what matters in it: the garden.")
        )
    );
    // The service writes the message down: the conversation has something said, and the page of
    // the empty one goes, the box where it was and with the focus still in it.
    settle(&mut w.rt, |a| !a.shown.is_empty());
    w.rt.finish_rows();
    assert!(!has_key(&mut w.rt, "greeting") && !has_key(&mut w.rt, "starters"));
    assert!(shows(
        &mut w.rt,
        "Read this page and tell me what matters in it: the garden."
    ));
    assert_eq!(focused(&w).as_deref(), Some(COMPOSER));
    assert!(w.rt.state().text.is_empty());
}

#[test]
fn a_question_that_waits_is_above_the_box_in_the_empty_conversation_too() {
    let mut w = world();
    w.service.change(|d| {
        d.transcripts.insert("b3".into(), Vec::new());
    });
    assert!(w.rt.press_key("bot-b3"));
    settle(&mut w.rt, |a| {
        a.state.loaded && !a.state.questions.is_empty()
    });
    w.rt.finish_rows();
    assert!(has_key(&mut w.rt, "greeting") && has_key(&mut w.rt, "starters"));
    let card = w.rt.tree().to_string();
    assert!(
        card.contains("Run a command"),
        "the card of the question is shown"
    );
    let (asks, boxed) = (by_key(&mut w.rt, "asks"), by_key(&mut w.rt, "box"));
    assert!(
        asks.y + asks.h <= boxed.y + 0.5,
        "the question is above the box"
    );
}

// ---- Goldens ----
