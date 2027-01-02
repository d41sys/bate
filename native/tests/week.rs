//! The page Week ahead through the window.

#![cfg(feature = "gui")]

mod support;

use native::app::Screen;
use native::window::{picture_ready, rest, settle};
use serde_json::json;
use support::*;

#[test]
fn a_crowd_is_named_a_paused_routine_says_so_and_a_press_opens_the_bots_routines() {
    let mut w = opened("b1");
    w.rt.update(|app, _| app.go(Screen::Week));
    settle(&mut w.rt, picture_ready);
    rest(&mut w.rt);
    assert!(shows(&mut w.rt, "3 start together at 08:00"));
    assert!(shows(&mut w.rt, "Every 5 minutes"));
    assert!(shows(&mut w.rt, "Paused"));
    assert!(shows(&mut w.rt, "No runs."));
    press(&mut w, "week-0-2");
    settle(&mut w.rt, picture_ready);
    let app = w.rt.state();
    assert_eq!(app.screen, Screen::Routines);
    assert_eq!(app.bot().map(|bot| bot.id.as_str()), Some("b2"));

    let empty = json!({"days": [{"at": 0, "lines": []}], "waiting": [], "more": false});
    w.service.answer("list_week", empty);
    w.rt.update(|app, _| app.go(Screen::Week));
    settle(&mut w.rt, picture_ready);
    assert!(shows(&mut w.rt, "No bot has a routine"));
}

#[test]
fn a_new_day_is_asked_for_and_a_list_that_cannot_be_read_again_says_so() {
    let mut w = opened("b1");
    w.rt.update(|app, _| app.go(Screen::Week));
    settle(&mut w.rt, picture_ready);
    w.service.refuse("list_week", "busy", "try that later");
    w.rt.update(|app, _| app.now += 24 * 60 * 60 * 1000);
    // Any line from the service has the window look at its clock, as each minute does.
    w.service.send(json!({"type": "nothing"}));
    settle(&mut w.rt, |a| a.state.pages.error("week:list").is_some());
    rest(&mut w.rt);
    assert_eq!(requests_of(&w.service, "list_week").len(), 2);
    assert!(shows(&mut w.rt, "try that later"));
    assert!(shows(&mut w.rt, "Every 5 minutes"), "the list stays");
}
