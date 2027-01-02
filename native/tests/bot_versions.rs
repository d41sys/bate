//! Earlier versions of a bot's instructions, through the window and the made-up service.

#![cfg(feature = "gui")]

mod support;

use native::app::Screen;
use native::window::{picture_ready, rest, settle};
use serde_json::json;
use support::*;

#[test]
fn an_earlier_version_is_brought_back_into_the_field() {
    let mut w = opened("b1");
    w.rt.update(|app, _| app.go(Screen::BotSettings));
    settle(&mut w.rt, picture_ready);
    rest(&mut w.rt);
    press(&mut w, "bot:b1:versions-open");
    settle(&mut w.rt, picture_ready);
    press(&mut w, "bot:b1:versions-back-3");
    settle(&mut w.rt, picture_ready);

    let asked = requests_of(&w.service, "restore_instructions").remove(0);
    assert_eq!(
        (&asked["bot"], &asked["version"]),
        (&json!("b1"), &json!(3))
    );
    let app = w.rt.state();
    assert!(!app.forms.is_open("bot:b1:versions"), "the list closes");
    assert_eq!(app.bot().unwrap().instructions, "Be brief.\n");
    // That it was brought back is no reason to shut the list again.
    press(&mut w, "bot:b1:versions-open");
    hear(&mut w);
    assert!(w.rt.state().forms.is_open("bot:b1:versions"));
}
