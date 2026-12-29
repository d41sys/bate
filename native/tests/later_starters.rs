//! The later turns of a conversation and the page of a conversation with nothing said yet: what
//! the window asks for and sends, and what it shows then, against the made-up service.

#![cfg(feature = "gui")]

mod support;

use native::app::COMPOSER;
use native::later;
use native::starters::STARTERS;
use native::times::Fixed;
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
fn the_list_of_later_turns_is_asked_for_the_open_conversation_once_it_is_known() {
    let mut w = opened("b1");
    settle(&mut w.rt, |a| a.state.idle());
    let asked = list_later(&w);
    assert_eq!(asked.len(), 1, "one ask: {asked:?}");
    assert_eq!(about(&asked[0]), (Some("b1"), Some("c-b1")));
    // Not before the service has said which conversation is the bot's current one.
    let all = w.service.requests();
    let at = |command: &str| all.iter().position(|r| r["type"] == command).unwrap();
    assert!(at("open_bot") < at("list_later"));
    // Nothing waits in it: nothing is drawn, not even the list's own place.
    assert!(!has_key(&mut w.rt, "later"));
}

#[test]
fn the_later_turns_of_the_open_conversation_are_chips_with_their_time_and_note() {
    let mut w = plums();
    let asked = list_later(&w);
    assert_eq!(
        about(asked.last().unwrap()),
        (Some("b1"), Some("c-b1-plums"))
    );
    let tree = w.rt.tree();
    let list = find(&tree, &|n| n["key"] == "later").expect("the list is there");
    assert_eq!(list["label"], "Later turns");
    // Soonest first, as the service says them; the pear conversation's turn is not here.
    assert_eq!(
        texts_under(&mut w, "later"),
        [
            "Tomorrow 08:00",
            "Ask whether the jam has set.",
            "Thu 17:30",
            "Ask what to do with the leftover plums."
        ]
    );
    assert!(has_key(&mut w.rt, "later-1") && has_key(&mut w.rt, "later-2"));
    assert!(!has_key(&mut w.rt, "later-3"));
    let tree = w.rt.tree();
    let button = find(&tree, &|n| n["key"] == "later-cancel-1").expect("a cancel button");
    assert_eq!(button["role"], "button");
    assert_eq!(
        button["label"],
        "Cancel the later turn: Ask whether the jam has set."
    );
}

#[test]
fn the_times_are_said_against_now_in_the_pages_words() {
    let mut w = plums();
    let at = |day: u32, hour: u32, minute: u32| Fixed(0).ms(2026, 12, day, hour, minute);
    w.service.change(move |d| {
        d.later = vec![
            json!({"id": 1, "bot": "b1", "conversation": "c-b1-plums", "dueMs": at(1, 0, 5), "note": "a"}),
            json!({"id": 2, "bot": "b1", "conversation": "c-b1-plums", "dueMs": at(30, 9, 0), "note": "b"}),
            json!({"id": 3, "bot": "b1", "conversation": "c-b1-plums", "dueMs": Fixed(0).ms(2027, 2, 3, 9, 0), "note": "c"}),
        ];
    });
    w.service
        .send(json!({"type": "later_changed", "bot": "b1", "conversation": "c-b1-plums"}));
    settle(&mut w.rt, |a| later::listed(a).len() == 3);
    w.rt.finish_rows();
    let said: Vec<String> = texts_under(&mut w, "later")
        .into_iter()
        .step_by(2)
        .collect();
    // The day after tomorrow's midnight is not "Tomorrow"; a day further than six is the date.
    assert_eq!(said, ["Tomorrow 00:05", "30 Dec", "3 Feb 2027"]);
}

#[test]
fn a_later_changed_of_the_open_conversation_asks_again_and_the_list_follows() {
    let mut w = plums();
    let before = list_later(&w).len();
    w.service.change(|d| {
        d.later
            .push(json!({"id": 9, "bot": "b1", "conversation": "c-b1-plums",
            "dueMs": Fixed(0).ms(2026, 12, 5, 7, 30), "note": "Taste the jam."}));
    });
    w.service
        .send(json!({"type": "later_changed", "bot": "b1", "conversation": "c-b1-plums"}));
    settle(&mut w.rt, |a| later::listed(a).len() == 3);
    w.rt.finish_rows();
    assert_eq!(list_later(&w).len(), before + 1);
    assert!(has_key(&mut w.rt, "later-9"));
    assert!(shows(&mut w.rt, "Taste the jam."));
    // The last one goes: the list is gone with it.
    w.service.change(|d| d.later.clear());
    w.service
        .send(json!({"type": "later_changed", "bot": "b1", "conversation": "c-b1-plums"}));
    settle(&mut w.rt, |a| later::listed(a).is_empty());
    w.rt.finish_rows();
    assert!(!has_key(&mut w.rt, "later"));
    assert!(!shows(&mut w.rt, "Taste the jam."));
}

#[test]
fn a_later_changed_of_another_conversation_or_bot_asks_for_nothing() {
    let mut w = plums();
    let before = list_later(&w).len();
    w.service
        .send(json!({"type": "later_changed", "bot": "b1", "conversation": "c-b1-pears"}));
    w.service
        .send(json!({"type": "later_changed", "bot": "b2", "conversation": "c-b2"}));
    // A frame that comes after those is taken in after them: a bots list is what it asks for.
    barrier(&mut w);
    assert_eq!(list_later(&w).len(), before);
}

#[test]
fn a_watch_that_was_dropped_is_made_again_with_the_next_line_from_the_service() {
    let mut w = plums();
    w.rt.update(|app, _| app.state.unwatch("chat:"));
    let before = list_later(&w).len();
    w.service.send(json!({"type": "bots_changed"}));
    settle(&mut w.rt, |a| later::listed(a).len() == 2);
    w.rt.finish_rows();
    assert_eq!(list_later(&w).len(), before + 1);
    assert!(has_key(&mut w.rt, "later-1"));
}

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
fn a_cancel_the_service_refuses_says_why_by_the_list_and_the_turn_stays() {
    let mut w = plums();
    w.service.refuse(
        "cancel_later",
        "no_such_later",
        "that later turn is not waiting",
    );
    press(&mut w, "later-cancel-2");
    w.service.wait_request(|r| r["type"] == "cancel_later");
    settle(&mut w.rt, |a| {
        a.state.pages.saves.error(later::CANCEL).is_some()
    });
    w.rt.finish_rows();
    assert_eq!(
        w.rt.state()
            .state
            .pages
            .saves
            .failure(later::CANCEL)
            .map(|f| f.code.as_str()),
        Some("no_such_later")
    );
    assert_eq!(
        texts_under(&mut w, "later-error"),
        ["that later turn is not waiting"]
    );
    assert!(
        has_key(&mut w.rt, "later-2"),
        "a refused turn is still waiting"
    );
    // The refusal is by the list, not the red banner at the top of the sheet.
    assert!(w.rt.state().state.error.is_none());
    assert!(!has_key(&mut w.rt, "error"));
}

#[test]
fn a_turn_that_ran_meanwhile_is_refused_in_the_services_own_words_and_goes_from_the_list() {
    let mut w = plums();
    // It ran just now: the service has no such turn, and the window's list is not yet told.
    w.service.change(|d| d.later.retain(|l| l["id"] != 1));
    press(&mut w, "later-cancel-1");
    settle(&mut w.rt, |a| {
        a.state.pages.saves.error(later::CANCEL).is_some()
    });
    w.rt.finish_rows();
    assert_eq!(
        texts_under(&mut w, "later-error"),
        ["that later turn is not waiting"]
    );
    // The service told the window when the turn ran, as it does: the list is read again.
    w.service
        .send(json!({"type": "later_changed", "bot": "b1", "conversation": "c-b1-plums"}));
    settle(&mut w.rt, |a| later::listed(a).len() == 1);
    w.rt.finish_rows();
    assert!(!has_key(&mut w.rt, "later-1") && has_key(&mut w.rt, "later-2"));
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

#[test]
fn a_long_note_wraps_in_the_chip_and_stays_in_the_column() {
    let mut w = plums();
    let long = "Ask whether the jam has set, and if it has not, say what went wrong with the \
        fruit, the sugar and the pot, in as much detail as you can, so that the next batch is \
        better than this one was and nobody has to guess again."
        .to_owned();
    let note = long.clone();
    w.service.change(move |d| {
        d.later[0]["note"] = json!(note);
    });
    w.service
        .send(json!({"type": "later_changed", "bot": "b1", "conversation": "c-b1-plums"}));
    settle(&mut w.rt, move |a| later::listed(a)[0].note.len() > 100);
    w.rt.finish_rows();
    let chip = by_key(&mut w.rt, "later-1");
    let sheet = by_key(&mut w.rt, "sheet");
    assert!(
        chip.x >= sheet.x && chip.x + chip.w <= sheet.x + sheet.w + 0.5,
        "{chip:?}"
    );
    assert!(chip.h > 26.0, "a long note makes the chip taller: {chip:?}");
}

// ---- The conversation with nothing said ----

#[test]
fn a_conversation_with_nothing_said_is_a_greeting_the_box_and_the_starters() {
    let mut w = fresh();
    let all = texts(&mut w.rt);
    // The made-up now is 21:45.
    assert!(all.iter().any(|t| t == "Good evening."), "{all:?}");
    for (label, _, _) in STARTERS {
        assert!(all.iter().any(|t| t == label), "{label}: {all:?}");
    }
    assert!(has_key(&mut w.rt, "greeting") && has_key(&mut w.rt, COMPOSER));
    let tree = w.rt.tree();
    assert!(find(&tree, &|n| n["key"] == "starters").is_some());
    assert_eq!(
        [
            "Brief me",
            "Set up a routine",
            "Read a web page",
            "Explain a file"
        ],
        STARTERS.map(|(label, _, _)| label)
    );
    // The face is the bot's.
    assert!(shows(&mut w.rt, "W"));
}

#[test]
fn a_conversation_with_something_said_has_neither_the_greeting_nor_the_starters() {
    let mut w = opened("b1");
    assert!(!has_key(&mut w.rt, "greeting") && !has_key(&mut w.rt, "starters"));
    assert!(!shows(&mut w.rt, "Good evening."));
    assert!(has_key(&mut w.rt, COMPOSER));
}

#[test]
fn a_conversation_that_has_not_been_read_is_not_said_to_be_empty() {
    let mut w = world();
    w.service.change(|d| {
        d.transcripts.insert("b5".into(), Vec::new());
    });
    assert!(w.rt.press_key("bot-b5"));
    assert!(!w.rt.state().state.loaded, "its history has not come");
    assert!(!native::starters::fresh(w.rt.state()));
    settle(&mut w.rt, |a| a.state.loaded);
    assert!(native::starters::fresh(w.rt.state()));
}

#[test]
fn the_greeting_follows_the_hour_of_the_day() {
    let mut w = fresh();
    for (hour, words) in [
        (3, "It's late."),
        (8, "Good morning."),
        (14, "Good afternoon."),
        (22, "Good evening."),
    ] {
        w.rt.update(move |app, _| app.now = Fixed(0).ms(2026, 11, 30, hour, 15));
        w.rt.finish_rows();
        assert!(shows(&mut w.rt, words), "{hour}: {:?}", texts(&mut w.rt));
        assert_eq!(
            texts(&mut w.rt)
                .iter()
                .filter(|t| t.ends_with('.') && t.starts_with(['G', 'I']))
                .count(),
            1
        );
    }
}

#[test]
fn a_press_on_a_starter_puts_its_words_in_the_box_with_the_focus_and_sends_nothing() {
    let mut w = fresh();
    for (label, said, _) in STARTERS {
        press(&mut w, &native::starters::key(label));
        let tree = w.rt.tree();
        let field = find(&tree, &|n| n["key"] == COMPOSER).expect("the box");
        assert_eq!(field["value"], said, "{label}");
        assert_eq!(focused(&w).as_deref(), Some(COMPOSER), "{label}");
        // The caret is after the words, where the person goes on, with no key pressed.
        let tree = w.rt.tree();
        let field = find(&tree, &|n| n["key"] == COMPOSER).expect("the box");
        assert_eq!(
            field["caret"].as_u64(),
            Some(said.chars().count() as u64),
            "{label}"
        );
    }
    assert!(requests_of(&w.service, "prompt").is_empty());
    assert_eq!(
        w.rt.state().text,
        STARTERS[3].1,
        "the last press replaced the one before"
    );
}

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
fn a_bot_at_work_has_its_mark_not_the_page_of_an_empty_conversation() {
    let mut w = world();
    w.service.change(|d| {
        d.transcripts.insert("b2".into(), Vec::new());
    });
    assert!(w.rt.press_key("bot-b2"));
    settle(&mut w.rt, |a| a.state.loaded && a.state.idle());
    w.rt.finish_rows();
    assert!(!has_key(&mut w.rt, "greeting") && !has_key(&mut w.rt, "starters"));
    assert!(workings(&mut w.rt) >= 1);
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

#[test]
fn the_empty_conversation_of_a_new_conversation_shows_the_page_and_later_turns_by_the_box() {
    let mut w = opened("b1");
    settle(&mut w.rt, |a| a.state.idle());
    w.rt.finish_rows();
    press(&mut w, "talk-c-b1-pears");
    settle(&mut w.rt, |a| a.state.loaded && later::listed(a).len() == 1);
    // The turn comes in on a motion, which moves the box.
    native::window::rest(&mut w.rt);
    // Nothing is said in the pear conversation, and a turn waits in it: both are on the page, the
    // turn between what is above the box and the box.
    assert!(has_key(&mut w.rt, "greeting") && has_key(&mut w.rt, "starters"));
    let (chips, boxed) = (by_key(&mut w.rt, "later"), by_key(&mut w.rt, "box"));
    assert!(chips.y + chips.h <= boxed.y + 0.5, "{chips:?} {boxed:?}");
    let starters = by_key(&mut w.rt, "starters");
    assert!(boxed.y + boxed.h <= starters.y);
}

#[test]
fn the_box_of_the_empty_conversation_is_made_for_two_lines_and_the_other_for_one() {
    let mut empty = fresh();
    let two = by_key(&mut empty.rt, "box").h;
    let mut said = opened("b1");
    let one = by_key(&mut said.rt, "box").h;
    // `.chat.fresh .composer textarea`: two lines of the chat head's leading, not one.
    assert!(
        (two - one - native::tokens::LEADING_CHAT_HEAD).abs() < 0.5,
        "{two} {one}"
    );
}

/// The window with Sedge's conversation open, whose last turn the limit of a plan stopped.
fn stopped(resets_at: Option<i64>) -> World {
    let mut w = world();
    let entries = [
        json!({"type": "prompt", "nonce": "n-s1", "text": "Write the weekly report."}),
        json!({"type": "turn_start", "nonce": "n-s1"}),
        json!({"type": "turn_end", "reason": "error", "error": "the limit is reached",
            "planLimit": {"resetsAt": resets_at, "mode": "plan"}}),
    ];
    let at = w.rt.state().now - 60_000;
    w.service.change(|d| {
        let rows = entries.into_iter().zip(1..);
        let rows = rows.map(|(e, seq)| json!({"seq": seq, "at": at, "entry": e}));
        d.transcripts.insert("b6".into(), rows.collect());
    });
    assert!(w.rt.press_key("bot-b6"));
    settle(&mut w.rt, |a| a.state.loaded && a.state.idle());
    w.rt.finish_rows();
    w
}

#[test]
fn a_turn_the_plans_limit_stopped_offers_times_to_go_on_and_the_chosen_one_waits_as_a_chip() {
    // The limit starts over in two hours.
    let mut w = stopped(None);
    let resets_at = w.rt.state().now / 1000 + 7200;
    // A provider that does not say when the limit starts over: only times from now.
    press(&mut w, later::GO_ON_BUTTON);
    assert_eq!(
        texts_under(&mut w, "continue-later-menu"),
        ["In 1 hour", "In 3 hours", "In 5 hours", "Tomorrow 09:00"]
    );

    let mut w = stopped(Some(resets_at));
    press(&mut w, later::GO_ON_BUTTON);
    let words = texts_under(&mut w, "continue-later-menu");
    assert!(words[0].starts_with("When the limit ends: "), "{words:?}");
    press(&mut w, "continue-later-menu:0");
    let asked = w.service.wait_request(|r| r["type"] == "continue_later");
    assert_eq!(about(&asked).0, Some("b6"));
    assert_eq!(asked["atMs"], (resets_at + 60) * 1000);
    assert_eq!(asked["mode"], "plan");
    settle(&mut w.rt, |a| later::listed(a).len() == 1);
    w.rt.finish_rows();
    assert!(!has_key(&mut w.rt, later::GO_ON_BUTTON));
    // Taken back: it can be set again.
    press(&mut w, "later-cancel-90");
    settle(&mut w.rt, |a| later::listed(a).is_empty());
    w.rt.finish_rows();
    assert!(has_key(&mut w.rt, later::GO_ON_BUTTON));
}

// ---- Goldens ----

#[test]
fn the_later_turns_look_as_the_page_draws_them() {
    run_script("later/later", &["--snapshots", "tests/snapshots"]);
}

#[test]
fn the_conversation_with_nothing_said_looks_as_the_page_draws_it() {
    run_script("later/starters", &["--snapshots", "tests/snapshots"]);
}
