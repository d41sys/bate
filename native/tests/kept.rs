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
