//! The search page against a made-up service: what a person could lose by it. That an answer to
//! older words never stands under newer ones, that reading on brings every hit once, that what is
//! chosen is what is asked, and that the way back finds the page as it was left.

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
    let asked = requests_of(&w.service, "search").len();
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
    assert_eq!(requests_of(&w.service, "search").len(), asked);
}
