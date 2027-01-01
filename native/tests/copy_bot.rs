//! Make a copy, in a bot's settings, through the window and the made-up service.

#![cfg(feature = "gui")]

mod support;

use native::app::Screen;
use native::window::{picture_ready, rest, settle};
use serde_json::json;
use support::*;

#[test]
fn a_copy_takes_what_is_ticked_and_opens_with_what_it_still_needs() {
    let mut w = opened("b1");
    w.rt.update(|app, _| app.go(Screen::BotSettings));
    settle(&mut w.rt, picture_ready);
    rest(&mut w.rt);
    press(&mut w, "bot:b1:copy-open");
    settle(&mut w.rt, picture_ready);
    press(&mut w, "bot:b1:copy-not-skills");
    press(&mut w, "bot:b1:copy-not-notes");
    press(&mut w, "bot:b1:copy-go");
    // The service says that the bots changed after its answer.
    settle(&mut w.rt, |app| {
        picture_ready(app) && app.bot().is_some_and(|bot| bot.id != "b1")
    });
    rest(&mut w.rt);

    let asked = requests_of(&w.service, "copy_bot").remove(0);
    for (part, along) in [
        ("settings", true),
        ("skills", false),
        ("connectors", true),
        ("routines", false),
        ("notes", true),
    ] {
        assert_eq!(asked[part], json!(along), "{part}");
    }
    let app = w.rt.state();
    assert_eq!(app.screen, Screen::BotSettings);
    assert_eq!(
        app.bot().map(|b| json!(b.name)),
        Some(asked["name"].clone())
    );
    assert!(shows(&mut w.rt, "give their key again: docs."));
}
