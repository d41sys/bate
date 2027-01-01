//! What the conversation has beyond its messages, through the window against the made-up service:
//! find, the context meter, going to the latest message and the paused banner. Each action is
//! driven by a press or a key and asserted by the request the service got and by what the window
//! then shows.

#![cfg(feature = "gui")]

mod support;

use native::app::{App, COMPOSER, SEND, STOP, picture_now};
use native::bridge::Bridge;
use native::fixture::{Data, Fixture, Reply};
use native::talk::{ASIDE, ASIDE_INPUT, ASK};
use native::window::{rest, runtime, settle};
use native::zone::Zone;
use serde_json::{Value, json};
use support::*;
use weft::{KeyEvent, Runtime};

/// The window with `bot` open on a service that has `data`.
fn opened_on(data: Data, bot: &str) -> World {
    let service = Fixture::start(data);
    let bridge = Bridge::start(service.socket().to_path_buf());
    let app = App::new(bridge, Zone::Fixed(0), Some(picture_now()), None);
    let mut rt = runtime(app, (1180.0, 760.0), 1.0, false);
    settle(&mut rt, |a| {
        a.connected() && !a.state.bots.is_empty() && !a.state.projects.is_empty() && a.state.idle()
    });
    rt.finish_rows();
    assert!(rt.press_key(&format!("bot-{bot}")));
    let id = bot.to_owned();
    settle(&mut rt, move |a| {
        a.state.loaded && a.state.open.as_ref().is_some_and(|o| o.bot == id) && a.state.idle()
    });
    rt.finish_rows();
    World { rt, service }
}

/// The node with `key`, if drawn.
fn node(rt: &mut Runtime<App>, key: &str) -> Option<Value> {
    find(&rt.tree(), &|n| n["key"] == key).cloned()
}

// ---- Find ----

#[test]
fn while_working_typed_words_show_queue_send_alongside_stop_and_empty_shows_stop_only() {
    let mut w = opened_on(Data::sample(), "b1");
    w.service
        .say("b1", json!({"type": "turn_start", "nonce": "n-busy"}));
    settle(&mut w.rt, |a| a.state.running);
    w.rt.finish_rows();
    assert!(has_key(&mut w.rt, STOP), "Stop renders while working");
    assert!(
        !has_key(&mut w.rt, SEND),
        "Send stays hidden while the composer is empty during a turn"
    );
    assert_eq!(
        node(&mut w.rt, STOP).expect("stop")["label"],
        "Stop the bot"
    );

    type_into(&mut w, COMPOSER, "Follow up next.");
    let send = node(&mut w.rt, SEND).expect("Send shows when words are typed while working");
    assert_eq!(send["label"], "Queue message");
    assert_ne!(send["disabled"], true);
    let stop = node(&mut w.rt, STOP).expect("Stop stays visible alongside Queue message");
    assert_eq!(stop["label"], "Stop the bot");
    assert_ne!(stop["disabled"], true);
    let (send_rect, stop_rect) = (by_key(&mut w.rt, SEND), by_key(&mut w.rt, STOP));
    assert!(
        send_rect.x + send_rect.w <= stop_rect.x + 0.01,
        "Queue message sits right before Stop"
    );

    press(&mut w, SEND);
    let sent = w.service.wait_request(|r| r["type"] == "prompt");
    assert_eq!(sent["bot"], "b1");
    assert_eq!(sent["text"], "Follow up next.");
    assert!(
        requests_of(&w.service, "abort").is_empty(),
        "queueing a message does not abort the turn"
    );
    assert_eq!(w.rt.state().text, "");
    assert!(
        !has_key(&mut w.rt, SEND),
        "after queueing, empty composer shows Stop only again"
    );
    assert!(has_key(&mut w.rt, STOP));

    // When a question waits during a turn, Send is labelled "Send instead".
    w.service.say(
        "b1",
        json!({"type": "question", "question": "q-busy", "title": "Run a command",
            "options": ["Approve", "Deny"], "kind": "run", "target": "date"}),
    );
    settle(&mut w.rt, |a| !a.state.questions.is_empty());
    w.rt.finish_rows();
    type_into(&mut w, COMPOSER, "Do something else.");
    assert_eq!(
        node(&mut w.rt, SEND).expect("Send instead")["label"],
        "Send instead"
    );
}

// ---- The context meter ----

// ---- Go to the latest message ----

// ---- The paused banner ----

fn banner_text(w: &mut World) -> Option<String> {
    let tree = w.rt.tree();
    let banner = find(&tree, &|n| n["key"] == "paused")?;
    Some(
        find(banner, &|n| n["text"].as_str().is_some())?["text"]
            .as_str()?
            .to_owned(),
    )
}

#[test]
fn a_paused_bot_is_sent_nothing_by_enter_or_the_send_button() {
    let mut w = opened_on(Data::sample(), "b4");
    assert!(w.rt.focus("composer"));
    assert!(w.rt.type_text("Are you there?"));
    w.rt.finish_rows();
    assert!(node(&mut w.rt, "send").is_some_and(|n| n["disabled"] == true));
    w.rt.key_down(&KeyEvent::new("Enter"));
    w.rt.finish_rows();
    assert!(!w.rt.press_key("send"), "a disabled Send takes no press");
    assert!(requests_of(&w.service, "prompt").is_empty());
    assert!(requests_of(&w.service, "steer").is_empty());
    assert_eq!(
        w.rt.state().text,
        "Are you there?",
        "what was typed is kept"
    );
}

#[test]
fn resume_sends_set_paused_false_for_this_bot_and_the_banner_goes_when_the_list_says_so() {
    let mut w = opened_on(Data::sample(), "b4");
    w.service
        .answer_with("set_paused", |data: &mut Data, request: &Value| {
            let id = request["bot"].clone();
            for bot in &mut data.bots {
                if bot["id"] == id {
                    bot["paused"] = request["paused"].clone();
                }
            }
            Reply {
                data: json!({}),
                then: vec![json!({"type": "bots_changed"})],
            }
        });
    press(&mut w, "resume");
    let sent = w.service.wait_request(|r| r["type"] == "set_paused");
    assert_eq!(sent["bot"], "b4");
    assert_eq!(sent["paused"], false);
    settle(&mut w.rt, |a| a.bot().is_some_and(|b| !b.paused));
    w.rt.finish_rows();
    assert!(banner_text(&mut w).is_none(), "the banner went");
    assert_eq!(placeholder(&mut w.rt), "Message Moss");
    assert_eq!(requests_of(&w.service, "set_paused").len(), 1);
}

// ---- The browser takeover banner ----

// ---- A question asked aside ----

/// ⌘J, and `words` asked with Enter.
fn ask_aside(w: &mut World, words: &str) -> Value {
    if !has_key(&mut w.rt, ASIDE) {
        assert!(w.rt.key_down(&KeyEvent::new("j").cmd()), "⌘J");
        w.rt.finish_rows();
    }
    type_into(w, ASIDE_INPUT, words);
    assert!(w.rt.key_down(&KeyEvent::new("Enter")));
    w.service
        .wait_request(|r| r["type"] == "ask_aside" && r["text"] == words)
}

fn settled(w: &mut World) {
    settle(&mut w.rt, |a| a.state.idle());
    rest(&mut w.rt);
}

#[test]
fn escape_in_the_card_stops_the_question_and_not_the_bot() {
    let mut w = opened_on(Data::sample(), "b2");
    w.service.hold("ask_aside");
    let asked = ask_aside(&mut w, "Why the valley?");
    assert!(w.rt.key_down(&KeyEvent::new("Escape")));
    let stopped = w.service.wait_request(|r| r["type"] == "stop_aside");
    assert_eq!(
        (&stopped["bot"], &stopped["request"]),
        (&json!("b2"), &asked["id"])
    );
    rest(&mut w.rt);
    assert!(!has_key(&mut w.rt, ASIDE));
    assert!(requests_of(&w.service, "abort").is_empty());
    // What comes after all is nothing to show, now or when the card is opened again.
    w.service.release("ask_aside");
    settled(&mut w);
    assert!(w.rt.key_down(&KeyEvent::new("j").cmd()));
    rest(&mut w.rt);
    assert!(!shows(&mut w.rt, "last frost") && !shows(&mut w.rt, "Why the valley?"));
}

#[test]
fn stop_in_the_card_gives_the_question_back_to_be_changed() {
    let mut w = opened_on(Data::sample(), "b2");
    w.service.hold("ask_aside");
    let asked = ask_aside(&mut w, "Why the valley?");
    rest(&mut w.rt);
    press(&mut w, ASK);
    let stopped = w.service.wait_request(|r| r["type"] == "stop_aside");
    assert_eq!(stopped["request"], asked["id"]);
    assert_eq!(w.rt.state().forms.value(ASIDE_INPUT, ""), "Why the valley?");
    assert!(has_key(&mut w.rt, ASIDE));
}

#[test]
fn a_question_aside_that_is_refused_or_lost_says_why_and_is_in_the_box_again() {
    let mut w = opened_on(Data::sample(), "b2");
    w.service
        .refuse("ask_aside", "limit", "The daily limit is reached.");
    ask_aside(&mut w, "Why the valley?");
    settled(&mut w);
    assert!(shows(&mut w.rt, "The daily limit is reached."));
    assert_eq!(w.rt.state().forms.value(ASIDE_INPUT, ""), "Why the valley?");

    w.service
        .answer("ask_aside", json!({"text": "Never seen."}));
    w.service.hold("ask_aside");
    press(&mut w, ASK);
    assert!(!shows(&mut w.rt, "The daily limit is reached."));
    w.service
        .send(json!({"type": "hello", "app": "appd", "protocols": [1], "pid": 2}));
    settle(&mut w.rt, |a| {
        a.state.idle() && a.forms.value(ASIDE_INPUT, "") == "Why the valley?"
    });
    rest(&mut w.rt);
    assert!(shows(&mut w.rt, "The connection to the service was lost"));
}

// ---- The pictures ----

// ---- Older pages of the conversation ----
