//! The window answers the person before the service does: a message is in the conversation from
//! the press on, a taken answer says so, and a conversation that was open is shown again at once.
//! Against the made-up service, whose replies are held back.

#![cfg(feature = "gui")]

mod support;

use native::app::{App, COMPOSER};
use native::window::{rest, settle};
use serde_json::{Value, json};
use support::*;
use weft::Scheme;

/// Types `words` into the message box and sends them.
fn send(w: &mut World, words: &str) {
    type_into(w, COMPOSER, words);
    press(w, "send");
}

#[test]
fn a_message_is_in_the_conversation_from_the_press_on_and_stays_there_once() {
    let mut w = opened("b1");
    w.service.hold("prompt");
    // The bot is free, and its entry of the message is kept back with the reply.
    let idle = !w.rt.state().working();
    send(&mut w, "Which pears keep best?");
    assert!(idle, "the bot of the picture is free");
    assert_eq!(w.rt.state().text, "", "the box is empty");
    let shown = |w: &mut World| {
        texts(&mut w.rt)
            .iter()
            .filter(|t| *t == "Which pears keep best?")
            .count()
    };
    assert_eq!(shown(&mut w), 1);
    assert!(at_end(&mut w.rt));
    w.service.release("prompt");
    settle(&mut w.rt, |a| a.state.idle() && a.state.sending.is_empty());
    rest(&mut w.rt);
    assert_eq!(shown(&mut w), 1);
}

#[test]
fn a_message_the_service_refuses_is_in_the_box_again_before_what_was_typed_since() {
    let mut w = opened("b1");
    w.service
        .refuse("prompt", "busy", "the bot is still answering");
    w.service.hold("prompt");
    send(&mut w, "Which pears keep best?");
    assert!(
        shows(&mut w.rt, "Which pears keep best?"),
        "shown meanwhile"
    );
    assert!(!shows(&mut w.rt, "the bot is still answering"));
    type_into(&mut w, COMPOSER, "And apples?");
    w.service.release("prompt");
    settle(&mut w.rt, |a| a.state.error.is_some());
    rest(&mut w.rt);
    assert_eq!(
        w.rt.state().text,
        "Which pears keep best?\n\nAnd apples?",
        "nothing the person wrote is lost"
    );
    assert!(shows(&mut w.rt, "the bot is still answering"));
}

#[test]
fn a_refused_message_waits_while_another_is_edited_and_is_in_the_box_after_cancel() {
    let mut w = opened("b1");
    w.service.refuse("prompt", "busy", "the bot is paused");
    w.service.hold("prompt");
    send(&mut w, "Which pears keep best?");
    w.rt.update(|app, _| {
        app.editing = Some("n1".to_owned());
        app.text = "An older message".to_owned();
    });
    w.service.release("prompt");
    settle(&mut w.rt, |a| a.state.error.is_some());
    assert_eq!(w.rt.state().text, "An older message");
    w.rt.update(|app, _| app.cancel_edit());
    assert_eq!(w.rt.state().text, "Which pears keep best?");
}

/// The newest message of `b1`'s conversation is edited to `words`, which are sent.
fn send_edit(w: &mut World, words: &str) {
    let edit = (keys_of(w, "edit-").into_iter())
        .rfind(|k| k["edit-".len()..].parse::<i64>().is_ok())
        .expect("a message has Edit");
    press(w, &edit);
    assert_eq!(w.rt.state().editing.as_deref(), Some("n2"));
    w.rt.update(|app, _| app.type_composer(words));
    press(w, "send");
}

/// The keys in the window that begin with `prefix`, from the top.
fn keys_of(w: &mut World, prefix: &str) -> Vec<String> {
    fn walk(node: &Value, prefix: &str, keys: &mut Vec<String>) {
        keys.extend((node["key"].as_str().filter(|k| k.starts_with(prefix))).map(str::to_owned));
        for child in node["children"].as_array().into_iter().flatten() {
            walk(child, prefix, keys);
        }
    }
    let mut keys = Vec::new();
    walk(&w.rt.tree(), prefix, &mut keys);
    keys
}

/// The service is there again, as after a restart: what it had not answered it never will.
fn service_again(w: &mut World) {
    let hellos = requests_of(&w.service, "hello").len();
    w.service
        .send(json!({"type": "hello", "app": "appd", "protocols": [1]}));
    let service = &w.service;
    settle(&mut w.rt, |_| requests_of(service, "hello").len() > hellos);
    settle(&mut w.rt, |a| a.connected() && a.state.loaded);
}

#[test]
fn an_edit_that_ends_leaves_what_was_typed_since_wherever_it_was_typed() {
    for elsewhere in [false, true] {
        let mut w = opened("b1");
        w.service.hold("prompt");
        send_edit(&mut w, "Start with the pears.");
        assert_eq!(w.rt.state().text, "", "the box is free at once");
        assert_eq!(w.rt.state().editing, None);
        assert!(shows(&mut w.rt, "Start with the pears."), "shown at once");
        if elsewhere {
            press(&mut w, "bot-b2");
            settle(&mut w.rt, |a| a.state.loaded);
        }
        type_into(&mut w, COMPOSER, "Something else");
        w.service.wait_request(|r| r["type"] == "prompt");
        w.service.release("prompt");
        settle(&mut w.rt, |a| !a.state.changing() && a.state.idle());
        rest(&mut w.rt);
        assert_eq!(
            w.rt.state().text,
            "Something else",
            "elsewhere: {elsewhere}"
        );
        assert_eq!(requests_of(&w.service, "prompt").len(), 1);
    }
}

#[test]
fn an_edit_borrows_the_box_from_the_draft_that_is_in_it() {
    let mut w = opened("b1");
    type_into(&mut w, COMPOSER, "A thought for later");
    let edit = keys_of(&mut w, "edit-").pop().expect("Edit");
    press(&mut w, &edit);
    press(&mut w, "editing-cancel");
    assert_eq!(w.rt.state().text, "A thought for later");

    send_edit(&mut w, "Start with the pears.");
    assert_eq!(w.rt.state().text, "A thought for later");
    settle(&mut w.rt, |a| !a.state.changing() && a.state.idle());
    rest(&mut w.rt);
    assert_eq!(w.rt.state().text, "A thought for later");
    // The service still has it, although it drops the draft with a message it takes.
    press(&mut w, "bot-b2");
    settle(&mut w.rt, |a| a.state.loaded && a.state.idle());
    assert_eq!(w.rt.state().text, "");
    press(&mut w, "bot-b1");
    settle(&mut w.rt, |a| a.state.loaded && a.state.idle());
    assert_eq!(w.rt.state().text, "A thought for later");
}

#[test]
fn an_edit_that_is_refused_is_gone_on_with_only_while_its_message_is_there() {
    for (command, editing) in [("rewind", Some("n2")), ("prompt", None)] {
        let mut w = opened("b1");
        w.service.refuse(command, "busy", "the bot is paused");
        send_edit(&mut w, "Start with the pears.");
        settle(&mut w.rt, |a| a.state.error.is_some() && a.state.idle());
        rest(&mut w.rt);
        assert_eq!(w.rt.state().text, "Start with the pears.", "{command}");
        assert_eq!(w.rt.state().editing.as_deref(), editing, "{command}");
    }
}

#[test]
fn a_fork_leaves_what_was_typed_since_in_the_conversation_it_was_typed_in() {
    let mut w = opened("b1");
    let fork = keys_of(&mut w, "fork-").pop().expect("Fork");
    w.service.hold("rewind");
    press(&mut w, &fork);
    type_into(&mut w, COMPOSER, "Something else");
    w.service.release("rewind");
    let is_open = |a: &App, conversation: &str| {
        let open = a
            .state
            .open
            .as_ref()
            .and_then(|o| o.conversation.as_deref());
        a.state.loaded && a.state.idle() && open == Some(conversation)
    };
    settle(&mut w.rt, |a| is_open(a, "c-b1-fork"));
    rest(&mut w.rt);
    assert!(w.rt.state().text.starts_with("Yes, please."));
    assert!(!w.rt.state().text.contains("Something else"));
    w.rt.update(|app, _| app.open_conversation("b1", "c-b1"));
    settle(&mut w.rt, |a| is_open(a, "c-b1"));
    assert_eq!(w.rt.state().text, "Something else");
}

#[test]
fn words_typed_while_the_service_is_away_outlast_the_draft_it_had() {
    let mut w = opened("b1");
    w.service
        .change(|d| drop(d.drafts.insert("c-b1".to_owned(), "Half".to_owned())));
    service_again(&mut w);
    settle(&mut w.rt, |a| a.text == "Half" && a.state.idle());
    w.rt.update(|app, _| app.type_composer("Half a thought"));
    // It goes away with the draft on its way: it never had it.
    w.service.hold("set_draft");
    w.rt.update(|app, _| app.flush_draft());
    w.service
        .wait_request(|r| r["type"] == "set_draft" && r["text"] == "Half a thought");
    w.service
        .change(|d| drop(d.drafts.insert("c-b1".to_owned(), "Half".to_owned())));
    service_again(&mut w);
    w.service.release("set_draft");
    settle(&mut w.rt, |a| a.state.idle());
    rest(&mut w.rt);
    assert_eq!(w.rt.state().text, "Half a thought");
    // And a switch right after does not lose it.
    press(&mut w, "bot-b2");
    settle(&mut w.rt, |a| a.state.loaded && a.state.idle());
    press(&mut w, "bot-b1");
    settle(&mut w.rt, |a| a.state.loaded && a.state.idle());
    assert_eq!(w.rt.state().text, "Half a thought");
}

/// The person opens another bot, and `bot` again.
fn away_and_back(w: &mut World, bot: &str) {
    for row in ["bot-b4", &format!("bot-{bot}")] {
        press(w, row);
        settle(&mut w.rt, |a| a.state.loaded && a.state.idle());
    }
    rest(&mut w.rt);
}

/// `words` are in the box, and the service has them as the draft.
fn drafted(w: &mut World, words: &str) {
    w.rt.update(|app, _| {
        app.type_composer(words);
        app.flush_draft();
    });
    settle(&mut w.rt, |a| a.state.idle());
}

#[test]
fn continue_leaves_the_draft_in_the_box() {
    let mut w = opened("b6");
    drafted(&mut w, "A thought");
    press(&mut w, "continue-turn");
    settle(&mut w.rt, |a| a.state.idle());
    w.service
        .change(|d| assert_eq!(d.drafts.get("c-b6").map(String::as_str), Some("A thought")));
    assert_eq!(w.rt.state().text, "A thought");
}

#[test]
fn words_in_the_box_outlast_a_message_from_another_window() {
    for edited in [false, true] {
        let mut w = opened("b1");
        drafted(&mut w, "A thought");
        // The service drops the draft with the message it takes from there.
        w.service.change(|d| drop(d.drafts.remove("c-b1")));
        w.service
            .send(json!({"type": "draft_changed", "bot": "b1", "conversation": "c-b1"}));
        settle(&mut w.rt, |a| a.state.draft.is_none() && a.state.idle());
        assert_eq!(w.rt.state().text, "A thought");
        if edited {
            let edit = keys_of(&mut w, "edit-").pop().expect("Edit");
            press(&mut w, &edit);
            press(&mut w, "editing-cancel");
            assert_eq!(w.rt.state().text, "A thought");
        }
        away_and_back(&mut w, "b1");
        assert_eq!(w.rt.state().text, "A thought", "edited: {edited}");
    }
}

#[test]
fn a_draft_too_long_to_be_saved_is_in_the_box_again_after_an_edit() {
    let mut w = opened("b1");
    let long = "word ".repeat(20_000);
    // In one step, so that it is never drawn: only what the box holds is asked here.
    let kept = long.clone();
    w.rt.update(move |app, act| {
        app.type_composer(&long);
        app.edit("n2", "An older message", act);
        assert_eq!(app.text, "An older message");
        app.cancel_edit();
        assert!(app.text == kept, "the words are in the box again");
        app.type_composer("");
    });
}

#[test]
fn a_steered_message_is_no_draft_afterwards_and_words_typed_since_are() {
    for (refused, since, back) in [
        (false, "", ""),
        (false, "And then right", "And then right"),
        (true, "And then right", "Go left\n\nAnd then right"),
    ] {
        let mut w = opened("b2");
        drafted(&mut w, "Go left");
        if refused {
            w.service.refuse("steer", "busy", "the turn has ended");
        }
        w.rt.update(|app, _| assert!(app.submit(true)));
        assert_eq!(w.rt.state().text, "");
        settle(&mut w.rt, |a| a.state.idle());
        // Taken: the draft goes, after it. Refused: the service keeps it.
        let requests = w.service.requests();
        let steer = (requests.iter())
            .position(|r| r["type"] == "steer")
            .expect("the steer");
        let saved: Vec<&Value> = (requests[steer..].iter())
            .filter(|r| r["type"] == "set_draft")
            .map(|r| &r["text"])
            .collect();
        assert_eq!(saved, vec![""; usize::from(!refused)]);
        w.rt.update(|app, _| {
            let words = format!("{}\n\n{since}", app.text);
            app.type_composer(words.trim());
        });
        away_and_back(&mut w, "b2");
        assert_eq!(w.rt.state().text, back, "refused: {refused}");
        assert_eq!(requests_of(&w.service, "steer").len(), 1);
    }
}

#[test]
fn words_put_in_the_box_in_any_way_outlast_the_draft_that_is_saved() {
    // `true`: the service comes back, and what is open is read again.
    for again in [false, true] {
        let mut w = opened("b6");
        drafted(&mut w, "Fix the");
        w.rt.update(|app, _| app.text = "Fix the tests".to_owned());
        if again {
            service_again(&mut w);
        } else {
            press(&mut w, "continue-turn");
        }
        settle(&mut w.rt, |a| a.state.idle());
        assert_eq!(w.rt.state().text, "Fix the tests", "again: {again}");
        away_and_back(&mut w, "b6");
        assert_eq!(w.rt.state().text, "Fix the tests", "again: {again}");
    }
}

#[test]
fn a_conversation_left_in_an_edit_keeps_what_was_in_the_box_before_it() {
    let mut w = opened("b1");
    drafted(&mut w, "A thought");
    let edit = keys_of(&mut w, "edit-").pop().expect("Edit");
    press(&mut w, &edit);
    // A message from another device takes the draft away.
    w.service.change(|d| drop(d.drafts.remove("c-b1")));
    w.service
        .send(json!({"type": "draft_changed", "bot": "b1", "conversation": "c-b1"}));
    settle(&mut w.rt, |a| a.state.draft.is_none() && a.state.idle());
    away_and_back(&mut w, "b1");
    assert_eq!(w.rt.state().text, "A thought");
    assert_eq!(w.rt.state().editing, None);
}

/// The service has `draft` for `b1`'s conversation, from another window; empty: it dropped it.
fn from_elsewhere(w: &mut World, draft: &str) {
    w.service.change(|d| {
        d.drafts.insert("c-b1".to_owned(), draft.to_owned());
    });
    let read = w.rt.state().state.draft_synced;
    w.service
        .send(json!({"type": "draft_changed", "bot": "b1", "conversation": "c-b1"}));
    settle(&mut w.rt, |a| {
        a.state.draft_synced != read && a.state.draft.as_deref().unwrap_or_default() == draft
    });
}

/// What the service was given last as the draft of `b1`'s first conversation.
fn last_saved(w: &World) -> Option<String> {
    (requests_of(&w.service, "set_draft").iter())
        .rfind(|r| r["bot"] == "b1" && r["conversation"] == "c-b1")
        .and_then(|r| r["text"].as_str().map(str::to_owned))
}

#[test]
fn words_typed_while_a_new_conversation_is_made_are_for_that_one() {
    for temporary in [false, true] {
        for end in ["made", "refused", "lost", "left"] {
            let mut w = opened("b1");
            drafted(&mut w, "A thought");
            if end == "refused" {
                w.service.refuse("new_conversation", "busy", "not now");
            }
            w.service.hold("new_conversation");
            w.rt.update(move |app, _| {
                if temporary {
                    app.new_ephemeral_conversation();
                } else {
                    app.new_conversation();
                }
                assert_eq!(app.text, "");
                app.type_composer("Something else");
                // The pause after typing ends before the service answers.
                app.flush_draft();
                assert!(!app.submit(false), "it would go to the old one");
            });
            // The old one's draft is read again, and is not for this box.
            from_elsewhere(&mut w, "A newer thought");
            assert_eq!(w.rt.state().text, "Something else");
            assert_eq!(last_saved(&w).as_deref(), Some("A thought"));
            match end {
                "left" => {
                    press(&mut w, "bot-b2");
                    settle(&mut w.rt, |a| a.state.loaded);
                    w.service.release("new_conversation");
                }
                "lost" => {
                    service_again(&mut w);
                    w.service.release("new_conversation");
                }
                _ => w.service.release("new_conversation"),
            }
            settle(&mut w.rt, |a| {
                !a.state.making() && a.state.loaded && a.state.idle()
            });
            let what = format!("{end}, temporary: {temporary}");
            let open = w.rt.state().state.open.clone().expect("a conversation");
            let both = "A newer thought\n\nSomething else";
            match end {
                "made" => {
                    assert_ne!(open.conversation.as_deref(), Some("c-b1"), "{what}");
                    assert_eq!(w.rt.state().text, "Something else", "{what}");
                    w.rt.update(|app, _| app.open_conversation("b1", "c-b1"));
                    settle(&mut w.rt, |a| a.state.loaded && a.state.idle());
                    assert_eq!(w.rt.state().text, "A newer thought", "{what}");
                }
                "left" => {
                    assert_eq!(open.bot, "b2", "{what}");
                    assert_eq!(w.rt.state().text, "", "{what}");
                    assert_eq!(last_saved(&w).as_deref(), Some(both), "{what}");
                }
                _ => {
                    assert_eq!(open.conversation.as_deref(), Some("c-b1"), "{what}");
                    assert_eq!(w.rt.state().text, both, "{what}");
                }
            }
        }
    }
}

#[test]
fn a_new_conversation_with_no_service_leaves_the_box_as_it_is() {
    let mut w = opened("b1");
    drafted(&mut w, "A thought");
    service_away(&mut w);
    w.rt.update(|app, _| {
        app.new_conversation();
        assert_eq!(app.text, "A thought");
        app.new_ephemeral_conversation();
        assert_eq!(app.text, "A thought");
    });
    assert!(requests_of(&w.service, "new_conversation").is_empty());
    w.service.release("hello");
}

/// The service stops answering, until `hello` is released.
fn service_away(w: &mut World) {
    w.service.hold("hello");
    w.service
        .send(json!({"type": "hello", "app": "appd", "protocols": [1]}));
    settle(&mut w.rt, |a| !a.connected());
}

#[test]
fn a_conversation_opened_again_has_its_draft_before_the_service_says_it() {
    for away in [false, true] {
        let mut w = opened("b2");
        drafted(&mut w, "A thought");
        press(&mut w, "bot-b1");
        settle(&mut w.rt, |a| a.state.loaded && a.state.idle());
        if away {
            service_away(&mut w);
        } else {
            w.service.hold("open_bot");
        }
        w.rt.update(|app, _| {
            app.open("b2");
            assert_eq!(app.text, "A thought", "away: {away}");
            app.type_composer("A thought and more");
            app.flush_draft();
        });
        w.service.release(if away { "hello" } else { "open_bot" });
        settle(&mut w.rt, |a| {
            a.connected() && a.state.loaded && a.state.idle()
        });
        assert_eq!(w.rt.state().text, "A thought and more", "away: {away}");
        away_and_back(&mut w, "b2");
        assert_eq!(w.rt.state().text, "A thought and more", "away: {away}");
    }
}

#[test]
fn words_typed_before_a_draft_is_seen_go_after_it() {
    for away in [false, true] {
        for named in [false, true] {
            // This window never had the draft, so it cannot show it.
            let mut w = opened("b2");
            w.service
                .change(|d| drop(d.drafts.insert("c-b1".to_owned(), "A thought".to_owned())));
            if away {
                service_away(&mut w);
            } else {
                w.service.hold("open_bot");
            }
            w.rt.update(|app, _| {
                if named {
                    app.open_conversation("b1", "c-b1");
                } else {
                    app.open("b1");
                }
                app.type_composer("Something else");
                // The pause after typing ends first.
                app.flush_draft();
            });
            w.service.release(if away { "hello" } else { "open_bot" });
            settle(&mut w.rt, |a| {
                a.connected() && a.state.loaded && a.state.idle()
            });
            let both = "A thought\n\nSomething else";
            assert_eq!(w.rt.state().text, both, "away: {away}, named: {named}");
            away_and_back(&mut w, "b1");
            assert_eq!(w.rt.state().text, both, "away: {away}, named: {named}");
        }
    }
}

#[test]
fn the_draft_of_a_conversation_does_not_go_to_the_one_that_is_current_now() {
    for added in ["", " and more"] {
        let mut w = opened("b2");
        drafted(&mut w, "A thought");
        press(&mut w, "bot-b1");
        settle(&mut w.rt, |a| a.state.loaded && a.state.idle());
        // Another device started a new conversation: that one is what opens.
        w.service.answer(
            "open_bot",
            json!({"conversation": "c-b2-new", "history": [], "draft": "Of the new one"}),
        );
        w.service.hold("open_bot");
        press(&mut w, "bot-b2");
        assert_eq!(w.rt.state().text, "A thought");
        w.rt.update(|app, _| app.type_composer(&format!("A thought{added}")));
        w.service.release("open_bot");
        settle(&mut w.rt, |a| a.state.loaded && a.state.idle());
        let open = w.rt.state().state.open.clone().expect("a conversation");
        assert_eq!(open.conversation.as_deref(), Some("c-b2-new"));
        assert_eq!(w.rt.state().text, "Of the new one");
        let mut drafts = Default::default();
        w.service.change(|d| drafts = d.drafts.clone());
        assert_eq!(drafts["c-b2"], format!("A thought{added}"));
        assert_eq!(drafts.get("c-b2-new"), None, "it was not written over");
    }
}

#[test]
fn words_too_long_to_be_saved_stay_in_the_box_when_another_conversation_is_current() {
    let mut w = opened("b2");
    drafted(&mut w, "A thought");
    press(&mut w, "bot-b1");
    settle(&mut w.rt, |a| a.state.loaded && a.state.idle());
    w.service.answer(
        "open_bot",
        json!({"conversation": "c-b2-new", "history": []}),
    );
    w.service.hold("open_bot");
    let long = "word ".repeat(20_000);
    let kept = long.clone();
    // Taken in by hand, so that it is never drawn: only what the box holds is asked here.
    w.rt.update(|app, _| {
        app.open("b2");
        app.type_composer(&long);
    });
    w.service.release("open_bot");
    settle(&mut w.rt, |a| a.state.loaded && a.state.idle());
    assert!(w.rt.state().text == kept);
    w.rt.update(|app, _| app.type_composer(""));
}

#[test]
fn a_draft_that_another_window_sent_is_no_draft_here() {
    let sent = json!({"type": "prompt", "nonce": "other-1", "text": "A thought"});
    let is_in = |a: &App| {
        (a.state.items.iter())
            .any(|i| matches!(i, native::chat::Item::User(said) if said.nonce == "other-1"))
    };
    // It is open here: the draft goes before the message is there, and the box is left as it is.
    for queued in [false, true] {
        let mut w = opened("b1");
        drafted(&mut w, "A thought");
        from_elsewhere(&mut w, "");
        assert_eq!(w.rt.state().text, "A thought");
        if queued {
            w.service.change(|d| {
                let waits = json!({"nonce": "other-1", "text": "A thought"});
                d.queue.insert("b1".to_owned(), vec![waits]);
            });
            w.service
                .send(json!({"type": "queue_changed", "bot": "b1", "conversation": "c-b1"}));
            settle(&mut w.rt, |a| !a.state.queue.is_empty());
        } else {
            w.service.say("b1", sent.clone());
            settle(&mut w.rt, is_in);
        }
        // To another page, and to another conversation.
        w.rt.update(|app, _| app.go(native::app::Screen::Today));
        away_and_back(&mut w, "b1");
        assert_eq!(w.rt.state().text, "", "queued: {queued}");
        assert_eq!(requests_of(&w.service, "set_draft").len(), 1);
    }

    // Another conversation is open here.
    let mut w = opened("b1");
    drafted(&mut w, "A thought");
    press(&mut w, "bot-b2");
    settle(&mut w.rt, |a| a.state.loaded && a.state.idle());
    w.service.change(|d| drop(d.drafts.remove("c-b1")));
    w.service.say("b1", sent);
    w.rt.update(|app, _| {
        app.open_conversation("b1", "c-b1");
        assert_eq!(app.text, "A thought", "as far as is known");
    });
    settle(&mut w.rt, |a| a.state.idle() && is_in(a));
    assert_eq!(w.rt.state().text, "");
}

#[test]
fn of_two_new_conversations_asked_for_the_last_is_opened_with_what_was_typed() {
    let mut w = opened("b1");
    drafted(&mut w, "A thought");
    w.service.hold("new_conversation");
    w.rt.update(|app, _| {
        app.new_conversation();
        app.type_composer("Something else");
        app.new_ephemeral_conversation();
        assert_eq!(app.text, "Something else");
    });
    w.service.release("new_conversation");
    settle(&mut w.rt, |a| {
        !a.state.making() && a.state.loaded && a.state.idle()
    });
    let open = w.rt.state().state.open.clone().expect("a conversation");
    assert_eq!(open.conversation.as_deref(), Some("c-b1-ephemeral"));
    assert_eq!(w.rt.state().text, "Something else");
    assert_eq!(last_saved(&w).as_deref(), Some("A thought"));
}

#[test]
fn words_typed_where_nothing_could_be_read_are_saved() {
    let mut w = opened("b2");
    w.service.refuse("open_bot", "busy", "not now");
    w.rt.update(|app, _| {
        app.open("b1");
        app.type_composer("Something else");
    });
    settle(&mut w.rt, |a| a.state.error.is_some());
    // The pause after typing ends.
    w.rt.update(|app, _| app.flush_draft());
    settle(&mut w.rt, |a| a.state.idle());
    let saved = requests_of(&w.service, "set_draft");
    assert!(saved.iter().any(|r| r["text"] == "Something else"));
}

#[test]
fn an_edit_begun_before_the_draft_is_read_keeps_both() {
    for read_in_the_edit in [false, true] {
        let mut w = opened("b1");
        press(&mut w, "bot-b2");
        settle(&mut w.rt, |a| a.state.loaded && a.state.idle());
        w.service
            .change(|d| drop(d.drafts.insert("c-b1".to_owned(), "A thought".to_owned())));
        w.service.hold("open_bot");
        w.rt.update(move |app, act| {
            app.open_conversation("b1", "c-b1");
            app.type_composer("Something else");
            app.edit("n2", "An older message", act);
            assert_eq!(app.editing.as_deref(), Some("n2"));
            if !read_in_the_edit {
                app.cancel_edit();
                assert_eq!(app.text, "Something else");
            }
        });
        w.service.release("open_bot");
        settle(&mut w.rt, |a| a.state.idle());
        if read_in_the_edit {
            w.rt.update(|app, _| app.cancel_edit());
        }
        let both = "A thought\n\nSomething else";
        assert_eq!(w.rt.state().text, both, "{read_in_the_edit}");
    }
}

#[test]
fn a_newer_draft_of_another_window_replaces_only_words_nobody_touched() {
    for (touched, shown) in [(false, "A newer thought"), (true, "A thought of mine")] {
        let mut w = opened("b1");
        drafted(&mut w, "A thought");
        from_elsewhere(&mut w, "");
        assert_eq!(w.rt.state().text, "A thought", "not lost with the message");
        if touched {
            w.rt.update(|app, _| app.type_composer("A thought of mine"));
        }
        from_elsewhere(&mut w, "A newer thought");
        assert_eq!(w.rt.state().text, shown);
        away_and_back(&mut w, "b1");
        assert_eq!(w.rt.state().text, shown);
    }
}

#[test]
fn an_answer_says_that_it_is_taken_moves_no_button_and_can_be_given_again_when_refused() {
    let mut w = opened("b3");
    let question = w.rt.state().state.questions[0].question.clone();
    let (allow, deny) = (
        format!("answer-{question}-Approve"),
        format!("answer-{question}-Deny"),
    );
    let before = (by_key(&mut w.rt, &allow), by_key(&mut w.rt, &deny));
    w.service.refuse("answer", "busy", "try again");
    w.service.hold("answer");
    press(&mut w, &allow);
    assert!(shows(&mut w.rt, "Allowing…"));
    let after = (by_key(&mut w.rt, &allow), by_key(&mut w.rt, &deny));
    for (was, is) in [(before.0, after.0), (before.1, after.1)] {
        assert!((was.x - is.x).abs() < 0.5 && (was.w - is.w).abs() < 0.5);
        assert!((was.y - is.y).abs() < 0.5 && (was.h - is.h).abs() < 0.5);
    }
    // A second answer cannot be given while the first is on its way.
    assert!(!w.rt.press_key(&deny));
    w.service.release("answer");
    settle(&mut w.rt, |a| a.state.error.is_some());
    rest(&mut w.rt);
    assert!(!shows(&mut w.rt, "Allowing…"));
    // Refused: it can be given again.
    press(&mut w, &deny);
    let service = &w.service;
    settle(&mut w.rt, |_| requests_of(service, "answer").len() == 2);
}

#[test]
fn a_bot_opened_again_shows_its_conversation_before_the_service_answers() {
    let mut w = opened("b2");
    let was = texts(&mut w.rt);
    press(&mut w, "bot-b1");
    settle(&mut w.rt, |a| a.state.loaded && a.state.idle());
    rest(&mut w.rt);
    w.service.hold("open_bot");
    press(&mut w, "bot-b2");
    assert!(w.rt.state().state.loaded);
    let said: Vec<String> = was.into_iter().filter(|t| t.len() > 40).collect();
    assert!(!said.is_empty());
    let is = texts(&mut w.rt);
    assert!(said.iter().all(|t| is.contains(t)), "{said:?} in {is:?}");
    w.service.release("open_bot");
    settle(&mut w.rt, |a| a.state.idle());
}

/// Where the fill under the pointed row is drawn, by where the row itself is.
fn over(w: &mut World, key: &str) {
    let at = by_key(&mut w.rt, key);
    w.rt.pointer_move(at.x + at.w / 2.0, at.y + at.h / 2.0);
}

#[test]
fn the_sidebars_fill_waits_for_the_next_row_and_goes_when_the_pointer_does() {
    let mut w = opened("b1");
    over(&mut w, "bot-b2");
    assert_eq!(w.rt.state().pointed.row(), Some("bot-b2"));
    // Off the row, in the gap to the next one: it is there still, and soon is not.
    let at = by_key(&mut w.rt, "bot-b2");
    w.rt.pointer_move(at.x - 2.0, at.y + at.h / 2.0);
    assert_eq!(w.rt.state().pointed.row(), Some("bot-b2"));
    w.rt.advance(0.2);
    assert_eq!(w.rt.state().pointed.row(), None);
    over(&mut w, "bot-b3");
    over(&mut w, "bot-b2");
    w.rt.advance(0.2);
    assert_eq!(w.rt.state().pointed.row(), Some("bot-b2"));
    // Out of the sidebar altogether.
    w.rt.pointer_move(700.0, 300.0);
    assert_eq!(w.rt.state().pointed.row(), None);
}

#[test]
fn the_fill_goes_between_the_chosen_row_and_another_without_a_break() {
    for scheme in [Scheme::Light, Scheme::Dark] {
        let mut w = opened("b1");
        w.rt.set_scheme(scheme);
        w.rt.pointer_move(700.0, 300.0);
        w.rt.advance(0.5);
        let chosen = by_key(&mut w.rt, "talk-c-b1");
        // Down the three rows, before their words.
        let x = (chosen.x + 12.0) as usize;
        let (from, to) = (chosen.y - 32.0, chosen.y + 64.0);
        let rows = |w: &mut World| -> Option<Vec<i32>> {
            let ground = i32::from(pixel(&mut w.rt, 3, chosen.y as usize)?[0]);
            let image = w.rt.snapshot().expect("a picture");
            let shade = |y: usize| i32::from(image.data[(y * image.width as usize + x) * 4]);
            let rows = (from as usize..to as usize).step_by(4);
            Some(rows.map(|y| (shade(y) - ground).abs()).collect())
        };
        let most = |rows: &[i32]| rows.iter().copied().max().unwrap_or(0);
        let Some(rest) = rows(&mut w) else {
            return;
        };
        let full = most(&rest);
        over(&mut w, "talk-c-b1");
        w.rt.advance(0.5);
        let on = most(&rows(&mut w).expect("a picture"));
        assert!((on - full).abs() <= 1, "one fill, not two: {on} {full}");
        over(&mut w, "talk-c-b1-plums");
        w.rt.advance(0.5);
        let light = most(&rows(&mut w).expect("a picture"));
        assert!(light > 4 && light + 3 < full, "{light} {full}");
        for to in [
            "talk-c-b1",
            "talk-c-b1-plums",
            "talk-c-b1-frost",
            "talk-c-b1",
        ] {
            over(&mut w, to);
            for _ in 0..10 {
                let now = most(&rows(&mut w).expect("a picture"));
                assert!(
                    (light - 1..=full + 1).contains(&now),
                    "{scheme:?} to {to}: {now}, not from {light} to {full}"
                );
                w.rt.advance(0.012);
            }
            w.rt.advance(0.3);
        }
    }
}

#[test]
fn the_fill_on_its_way_is_not_in_the_way_of_the_pointer() {
    let mut w = opened("b1");
    for (away, back) in [("talk-c-b1-plums", "talk-c-b1"), ("bot-b3", "bot-b2")] {
        over(&mut w, back);
        w.rt.advance(0.3);
        over(&mut w, away);
        w.rt.advance(0.02);
        over(&mut w, back);
        assert_eq!(w.rt.state().pointed.row(), Some(back));
    }
}

#[test]
fn the_chosen_row_has_the_fill_as_soon_as_settings_opens_and_closes() {
    let mut w = opened("b1");
    let filled = |w: &mut World| keys_with(&mut w.rt, "pointed:");
    let press_at = |w: &mut World, key: &str| {
        over(w, key);
        w.rt.advance(0.3);
        press(w, key);
        w.rt.advance(0.3);
    };
    assert_eq!(filled(&mut w), ["pointed:talk-c-b1"]);
    press_at(&mut w, "settings");
    assert_eq!(filled(&mut w), ["pointed:settings-nav-general"]);
    press_at(&mut w, native::settings::BACK);
    w.rt.pointer_move(700.0, 300.0);
    w.rt.advance(0.3);
    assert_eq!(filled(&mut w), ["pointed:talk-c-b1"]);
}
