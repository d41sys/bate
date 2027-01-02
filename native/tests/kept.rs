//! Keeping a reply, and the page Kept, through the window.

#![cfg(feature = "gui")]

mod support;

use native::app::Screen;
use native::window::{picture_ready, rest, settle};
use serde_json::json;
use support::*;

fn go(w: &mut World, key: &str) {
    press(w, key);
    settle(&mut w.rt, picture_ready);
    rest(&mut w.rt);
}

#[test]
fn a_reply_that_could_not_be_let_go_and_a_search_that_failed_are_said_over_the_list() {
    let mut w = opened("b1");
    w.service.answer(
        "list_kept",
        json!({"kept": [{"bot": "b1", "conversation": "c-b1", "title": "Pears", "seq": 3,
            "atMs": 1_700_000_000_000_i64, "snippet": "Pick in September."}], "more": false}),
    );
    w.rt.update(|app, _| app.go(Screen::Kept));
    settle(&mut w.rt, picture_ready);
    rest(&mut w.rt);
    w.service.refuse("keep_reply", "busy", "Try again later.");
    press(&mut w, "kept-drop-3");
    settle(&mut w.rt, |a| a.state.idle());
    assert!(has_key(&mut w.rt, "kept-drop-error"));
    w.service.refuse("list_kept", "busy", "Try again later.");
    type_into(&mut w, "kept-search", "pears");
    settle(&mut w.rt, |a| a.state.idle());
    assert!(has_key(&mut w.rt, "kept-list-error"));
    assert!(has_key(&mut w.rt, "kept-row-3"));
}

#[test]
fn a_reply_is_kept_found_on_the_page_and_opened_where_it_was_said() {
    let mut w = opened("b1");
    let newest = (w.rt.state().shown.iter().rev())
        .find_map(|s| match s {
            native::chat::Shown::Item(native::chat::Item::Reply { id, .. }) => Some(*id),
            _ => None,
        })
        .expect("a reply");
    go(&mut w, &format!("keep-{newest}"));
    assert!(has_key(&mut w.rt, &format!("kept-{newest}")));
    let asked = requests_of(&w.service, "keep_reply");
    assert_eq!(
        (&asked[0]["seq"], &asked[0]["on"]),
        (&json!(newest), &json!(true))
    );

    w.rt.update(|app, _| app.go(Screen::Kept));
    settle(&mut w.rt, picture_ready);
    rest(&mut w.rt);
    type_into(&mut w, "kept-search", "no such words");
    settle(&mut w.rt, picture_ready);
    assert!(shows(&mut w.rt, "No reply you kept has these words."));
    w.rt.update(|app, _| app.go(Screen::Today));
    w.rt.update(|app, _| app.go(Screen::Kept));
    settle(&mut w.rt, picture_ready);
    rest(&mut w.rt);
    go(&mut w, &format!("kept-open-{newest}"));
    assert_eq!(w.rt.state().screen, Screen::Chat);
    assert!(
        has_key(&mut w.rt, "marked"),
        "it is shown where it was said"
    );

    go(&mut w, &format!("keep-{newest}"));
    assert!(!has_key(&mut w.rt, &format!("kept-{newest}")));
    w.rt.update(|app, _| app.go(Screen::Kept));
    settle(&mut w.rt, picture_ready);
    assert!(shows(
        &mut w.rt,
        "Press Keep under a reply, and it is here."
    ));
}
