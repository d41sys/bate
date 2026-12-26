//! The window answers the person before the service does: a message is in the conversation from
//! the press on, a taken answer says so, and a conversation that was open is shown again at once.
//! Against the made-up service, whose replies are held back.

#![cfg(feature = "gui")]

mod support;

use native::app::COMPOSER;
use native::window::{rest, settle};
use support::*;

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
    assert_eq!(requests_of(&w.service, "answer").len(), 2);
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
