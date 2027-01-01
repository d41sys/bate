//! What the conversation has beyond its messages, through the window against the made-up service:
//! find, the context meter, going to the latest message and the paused banner. Each action is
//! driven by a press or a key and asserted by the request the service got and by what the window
//! then shows.

#![cfg(feature = "gui")]

mod support;

use native::app::{App, COMPOSER, SEND, STOP, picture_now};
use native::bridge::Bridge;
use native::fixture::{Data, Fixture, Reply};
use native::state::MAX_DRAFT_BYTES;
use native::talk::{ASIDE, ASIDE_INPUT, ASK, passage::TOO_LONG, passage::comment};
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

// ---- Comment on a passage ----

/// Selects from the start of the text that begins with `from` to the end of the one that begins
/// with `to`, as the pointer does, and asks for the menu of what is selected.
fn select(w: &mut World, from: &str, to: &str) {
    let tree = w.rt.tree();
    let at = |words: &str| {
        let is = |n: &Value| n["text"].as_str().is_some_and(|t| t.starts_with(words));
        bounds_of(find(&tree, &is).unwrap_or_else(|| panic!("`{words}` is drawn")))
    };
    let (a, b) = (at(from), at(to));
    w.rt.pointer_down(a.x + 1.0, a.y + 4.0);
    w.rt.pointer_move(b.x + b.w - 1.0, b.y + b.h - 4.0);
    w.rt.pointer_up(b.x + b.w - 1.0, b.y + b.h - 4.0);
    assert!(w.rt.context_click(a.x + 4.0, a.y + 8.0));
}

/// The item of weft's menu that Bate adds, after Copy.
const COMMENT: &str = "weft-context-menu:1";

#[test]
fn a_passage_goes_under_what_is_typed_as_a_quote_and_only_send_sends_it() {
    let mut w = opened_on(Data::sample(), "b1");
    w.rt.resize((1180.0, 1800.0), 1.0);
    w.rt.finish_rows();
    type_into(&mut w, COMPOSER, "Two things.");
    select(&mut w, "The index is small:", "fn ripe");
    assert_eq!(
        node(&mut w.rt, COMMENT).expect("the item")["label"],
        "Comment"
    );
    press(&mut w, COMMENT);
    assert_eq!(focused_key(&mut w).as_deref(), Some(COMPOSER));
    assert!(w.rt.type_text("Count them."));
    select(&mut w, "Started the plum note", "Started the plum note");
    press(&mut w, COMMENT);
    assert!(w.rt.type_text("Which facts?"));
    rest(&mut w.rt);
    assert!(requests_of(&w.service, "prompt").is_empty());

    press(&mut w, SEND);
    let sent = w.service.wait_request(|r| r["type"] == "prompt");
    assert_eq!(
        sent["text"],
        "Two things.\n\n\
         > The index is small:\n>\n> fn ripe(kind: &str) -> bool {\n\
         >     // Two of the three kinds are ready.\n\
         >     matches!(kind, \"pear\" | \"apple\")\n> }\nCount them.\n\n\
         > Started the plum note; it needs a few more facts, so I stopped here.\nWhich facts?"
    );
}

/// What is drawn is not what is written where there is a formula: what comes after one is still
/// what was selected.
#[test]
fn a_passage_after_a_formula_is_the_one_that_was_selected() {
    let mut data = Data::sample();
    let rows = [
        json!({"type": "prompt", "nonce": "n-f", "text": "What is left?"}),
        json!({"type": "turn_start", "nonce": "n-f"}),
        json!({"type": "text", "delta": "The rate $\\alpha$ is small. Delete the old folder.\n\n\
            - Keep $n \\le 5$ trees\n- Move the pears\n- Delete the plums\n- Done"}),
        json!({"type": "turn_end", "reason": "done"}),
    ];
    let rows = (1..).zip(rows);
    let rows = rows.map(|(seq, entry)| json!({"seq": seq, "at": picture_now(), "entry": entry}));
    data.transcripts.insert("b5".into(), rows.collect());
    let mut w = opened_on(data, "b5");

    select(&mut w, "Move the pears", "Delete the plums");
    press(&mut w, COMMENT);
    let items = "> - Move the pears\n> - Delete the plums\n";
    assert_eq!(w.rt.state().text, items);

    let tree = w.rt.tree();
    let line = find(&tree, &|n| {
        n["text"]
            .as_str()
            .is_some_and(|t| t.starts_with("The rate"))
    });
    let at = bounds_of(line.expect("the line is drawn"));
    let (x, y) = (at.x + 150.0, at.y + 8.0);
    w.rt.pointer_down(x, y);
    w.rt.pointer_move(at.x + at.w - 1.0, y);
    w.rt.pointer_up(at.x + at.w - 1.0, y);
    let lit = w.rt.selected_text().expect("words are selected");
    assert!(
        lit.ends_with("the old folder.") && !lit.contains("rate"),
        "{lit}"
    );
    assert!(w.rt.context_click(x + 10.0, y));
    press(&mut w, COMMENT);
    assert_eq!(
        w.rt.state().text,
        format!("{items}\n> {}\n", lit.trim_end())
    );
}

/// The service keeps no draft that long, so the quote would be gone with the conversation left.
#[test]
fn a_passage_that_makes_the_draft_too_long_is_refused_in_words() {
    let mut w = opened_on(Data::sample(), "b1");
    let typed = "x".repeat(MAX_DRAFT_BYTES - 10);
    // The box is emptied before it is drawn: to lay out that many words takes many seconds.
    w.rt.update(|app, act| {
        app.type_composer(&typed);
        comment(app, act, "Started the plum note");
        assert!(app.text == typed, "what was typed stays as it was");
        app.type_composer("");
    });
    rest(&mut w.rt);
    assert!(shows(&mut w.rt, TOO_LONG));
}

#[test]
fn a_passage_of_a_conversation_that_was_left_goes_into_no_box() {
    let mut w = opened_on(Data::sample(), "b1");
    select(&mut w, "Started the plum note", "Started the plum note");
    assert!(has_key(&mut w.rt, COMMENT));
    w.rt.update(|app, _| app.nth(5));
    w.rt.press_key(COMMENT);
    settled(&mut w);
    assert_ne!(
        w.rt.state().state.open.as_ref().map(|o| o.bot.as_str()),
        Some("b1")
    );
    assert_eq!(w.rt.state().text, "");
}

// ---- The pictures ----

// ---- Older pages of the conversation ----
