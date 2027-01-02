//! The search page against a made-up service: what a person could lose by it. That an answer to
//! older words never stands under newer ones, that reading on brings every hit once, that what is
//! chosen is what is asked, that the way back finds the page as it was left, and that nothing that
//! was deleted is shown there.

#![cfg(feature = "gui")]

mod support;

use native::app::Screen;
use native::search_page as page;
use native::window::{rest, settle};
use serde_json::json;
use support::*;
use weft::KeyEvent;

fn quiet(w: &mut World) {
    settle(&mut w.rt, |a| a.state.idle() && !a.search.waiting());
    rest(&mut w.rt);
}

/// The page, with `words` searched for.
fn searched(words: &str) -> World {
    let mut w = world();
    native::search_made_up::install(&w.service);
    assert!(w.rt.key_down(&KeyEvent::new("f").cmd().shift()));
    rest(&mut w.rt);
    type_into(&mut w, page::INPUT, words);
    quiet(&mut w);
    w
}

/// Types `words` in the place of what the box has.
fn instead(w: &mut World, words: &str) {
    assert!(w.rt.focus(page::INPUT));
    w.rt.key_down(&KeyEvent::new("a").cmd());
    assert!(w.rt.type_text(words));
    rest(&mut w.rt);
}

fn press(w: &mut World, key: &str) {
    assert!(w.rt.press_key(key), "{key} is there");
    quiet(w);
}

fn found(w: &World) -> Vec<(String, i64)> {
    let all = w.rt.state().search.found();
    all.into_iter().map(|h| (h.1.to_owned(), h.2)).collect()
}

#[test]
fn an_answer_to_older_words_never_takes_the_place_of_a_newer_one() {
    let mut w = searched("market");
    w.service.hold("search");
    instead(&mut w, "crates");
    settle(&mut w.rt, |a| !a.search.waiting());
    w.service
        .wait_request(|r| r["type"] == "search" && r["text"] == "crates");
    instead(&mut w, "sensors");
    settle(&mut w.rt, |a| !a.search.waiting());
    w.service
        .wait_request(|r| r["type"] == "search" && r["text"] == "sensors");
    w.service.release("search");
    quiet(&mut w);
    assert_eq!(found(&w), [("c-b2-sensors".to_owned(), 1)]);
}

#[test]
fn the_way_back_finds_the_words_the_choices_the_hits_and_the_place() {
    let mut w = searched("orchard");
    press(&mut w, page::ARCHIVED);
    let asked = requests_of(&w.service, "search");
    assert_eq!(asked.last().unwrap()["archived"], json!(false));
    assert!(found(&w).iter().all(|h| h.0 != "c-b1-old"));
    // The last line reads on, until every hit is there, each once.
    let last = |w: &mut World| {
        w.rt.update(|app, act| (0..60).for_each(|_| page::step(app, act, 1)));
        w.rt.update(page::pick_chosen);
        quiet(w);
    };
    last(&mut w);
    last(&mut w);
    let hits = found(&w);
    let mut once = hits.clone();
    once.sort();
    once.dedup();
    assert_eq!((hits.len(), once.len()), (240, 240));

    // The last line now unfolds the longest conversation; the light goes far down in it.
    last(&mut w);
    for _ in 0..80 {
        w.rt.update(|app, act| page::step(app, act, 1));
        rest(&mut w.rt);
    }
    let top = w.rt.state().search.top();
    assert!(top > 0);
    w.rt.update(page::pick_chosen);
    quiet(&mut w);
    assert_eq!(w.rt.state().screen, Screen::Chat);
    press(&mut w, page::BACK);
    let app = w.rt.state();
    assert_eq!(app.screen, Screen::Search);
    assert_eq!(
        (app.search.query.as_str(), app.search.choices.no_archived),
        ("orchard", true)
    );
    assert_eq!(app.search.top(), top);
    assert_eq!(found(&w), hits);
}

/// Another window deletes `conversation`; the service tells of it when asked to.
fn deleted_elsewhere(w: &World, bot: &str, conversation: &str) {
    w.service.change(|data| {
        let talks = data.talks.get_mut(bot).expect("the bot has conversations");
        talks.retain(|t| t["id"] != conversation);
    });
    w.service
        .send(json!({"type": "conversations_changed", "bot": bot}));
}

fn has(w: &World, conversation: &str) -> bool {
    found(w).iter().any(|h| h.0 == conversation)
}

#[test]
fn a_conversation_deleted_here_is_gone_before_the_search_is_made_again() {
    let mut w = searched("orchard");
    press(&mut w, "search-hit-c-b1-graft-7");
    w.rt.update(|app, _| {
        let talks = &app.state.conversations;
        let talk = talks.iter().find(|c| c.id == "c-b1-graft").cloned();
        native::conversation_delete::ask(app, &talk.expect("it is listed"));
    });
    rest(&mut w.rt);
    press(&mut w, "conversation-delete-go");
    w.service.hold("search");
    assert!(w.rt.key_down(&KeyEvent::new("f").cmd().shift()));
    rest(&mut w.rt);
    assert!(!has(&w, "c-b1-graft") && has(&w, "c-b2-sensors"));
    assert!(!has_key(&mut w.rt, "search-of-c-b1-graft"));
    w.service.release("search");
    quiet(&mut w);
    assert!(!has(&w, "c-b1-graft") && has(&w, "c-b2-sensors"));
}

#[test]
fn what_another_window_deletes_goes_from_the_page_and_from_an_answer_on_its_way() {
    let mut w = searched("orchard");
    press(&mut w, "search-hit-c-b1-graft-7");
    deleted_elsewhere(&w, "b2", "c-b2-sensors");
    press(&mut w, page::BACK);
    assert!(!has(&w, "c-b2-sensors") && has(&w, "c-b1-graft"));

    // While the page is shown.
    deleted_elsewhere(&w, "b4", "c-b4-market");
    settle(&mut w.rt, |a| {
        a.search.found().iter().all(|h| h.1 != "c-b4-market")
    });
    quiet(&mut w);

    // The answer was made before, and comes after.
    w.service.hold("search");
    instead(&mut w, "grafted");
    settle(&mut w.rt, |a| !a.search.waiting());
    w.service
        .wait_request(|r| r["type"] == "search" && r["text"] == "grafted");
    let changes = w.rt.state().state.changes;
    deleted_elsewhere(&w, "b1", "c-b1-graft");
    settle(&mut w.rt, |a| a.state.changes > changes);
    w.service.release("search");
    quiet(&mut w);
    assert_eq!(found(&w), []);
}

#[test]
fn reading_on_while_new_words_wait_searches_for_the_new_words() {
    let mut w = searched("orchard");
    assert!(w.rt.focus(page::INPUT));
    w.rt.key_down(&KeyEvent::new("a").cmd());
    assert!(w.rt.type_text("sensors"));
    assert!(w.rt.state().search.waiting());
    w.rt.update(|app, act| (0..60).for_each(|_| page::step(app, act, 1)));
    assert!(w.rt.press_key("search-more"));
    quiet(&mut w);
    assert_eq!(found(&w), [("c-b2-sensors".to_owned(), 1)]);
    let asked = requests_of(&w.service, "search");
    assert!(asked.iter().all(|r| r["next"].is_null()));
}

#[test]
fn the_notes_and_the_words_of_a_deleted_bot_go_with_it() {
    let mut w = searched("orchard");
    press(&mut w, "search-tab:1");
    assert!(has_key(&mut w.rt, "search-note-b1-people.md"));
    assert!(has_key(&mut w.rt, "search-note-p1-picking.md"));
    // No answer comes any more: what goes is what the page takes away itself.
    w.service.hold("search_memory");
    w.service
        .change(|data| data.bots.retain(|b| b["id"] != "b1"));
    w.service.send(json!({"type": "bots_changed"}));
    settle(&mut w.rt, |a| a.state.bots.iter().all(|b| b.id != "b1"));
    rest(&mut w.rt);
    assert!(!has_key(&mut w.rt, "search-note-b1-people.md"));
    assert!(has_key(&mut w.rt, "search-note-p1-picking.md"));
    w.service.release("search_memory");
    press(&mut w, "search-tab:0");
    assert!(has(&w, "c-b2-sensors") && !has(&w, "c-b1-graft"));
}

#[test]
fn what_is_read_again_is_as_much_as_is_shown() {
    let mut w = searched("orchard");
    assert_eq!(found(&w).len(), 100);
    press(&mut w, "search-hit-c-b1-graft-7");
    deleted_elsewhere(&w, "b2", "c-b2-sensors");
    press(&mut w, page::BACK);
    assert!(!has(&w, "c-b2-sensors"));
    assert_eq!(found(&w).len(), 100);
}

#[test]
fn a_reading_of_several_parts_ends_while_changes_keep_coming() {
    let mut w = searched("orchard");
    for _ in 0..2 {
        w.rt.update(|app, act| (0..60).for_each(|_| page::step(app, act, 1)));
        w.rt.update(page::pick_chosen);
        quiet(&mut w);
    }
    let all = found(&w).len();
    assert!(all > 200, "it takes more than one part");
    // Every answer is followed by a change, which makes the next one old.
    w.service.answer_with("search", |data, request| {
        let mut reply = native::search_made_up::search(data, request);
        reply
            .then
            .push(json!({"type": "conversations_changed", "bot": "b1"}));
        reply
    });
    let gone = found(&w).iter().filter(|h| h.0 == "c-b2-sensors").count();
    deleted_elsewhere(&w, "b2", "c-b2-sensors");
    settle(&mut w.rt, |a| {
        a.search.found().iter().all(|h| h.1 != "c-b2-sensors")
    });
    assert_eq!(found(&w).len(), all - gone);
}
