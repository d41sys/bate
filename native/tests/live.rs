//! A line that the page marks `role="status"` or `role="alert"` is a live region here too, so that
//! a screen reader hears it when it appears: an error is an alert, a note on what happened or is
//! going on a status. Each is found in the tree of the window against the made-up service.

#![cfg(feature = "gui")]

mod support;

use native::palette;
use native::window::settle;
use support::*;
use weft::KeyEvent;

fn role(w: &mut World, key: &str) -> String {
    node_of(&mut w.rt, key).unwrap_or_else(|| panic!("`{key}` is not drawn"))["role"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

fn open_palette(w: &mut World) {
    assert!(w.rt.key_down(&KeyEvent::new("k").cmd()));
    w.rt.finish_rows();
}

#[test]
fn the_line_that_says_the_conversations_are_searched_is_a_status() {
    let mut w = world();
    w.rt.update(|app, _| app.palette.set_pause(std::time::Duration::from_secs(3600)));
    open_palette(&mut w);
    type_into(&mut w, palette::INPUT, "orchard");
    assert_eq!(role(&mut w, palette::SEARCHING), "status");
}

#[test]
fn a_search_that_failed_is_an_alert() {
    let mut w = world();
    w.service
        .refuse("search", "bad_request", "the index is being rebuilt");
    open_palette(&mut w);
    type_into(&mut w, palette::INPUT, "orchard");
    settle(&mut w.rt, |a| a.state.idle() && !a.palette.waiting());
    w.rt.finish_rows();
    assert_eq!(role(&mut w, palette::FAILED), "alert");
}

#[test]
fn a_refused_request_is_an_alert() {
    let mut w = opened("b1");
    w.rt.update(|app, _| app.state.error = Some("the service said no".to_owned()));
    w.rt.finish_rows();
    assert_eq!(role(&mut w, "error"), "alert");
}

#[test]
fn the_error_banner_exposes_a_focusable_dismiss_button_that_clears_it() {
    let mut w = opened("b1");
    w.rt.update(|app, _| app.state.error = Some("the service said no".to_owned()));
    w.rt.finish_rows();
    assert_eq!(role(&mut w, "error"), "alert");
    assert_eq!(role(&mut w, "error-dismiss"), "button");
    assert!(w.rt.focus("error-dismiss"), "Dismiss is keyboard-focusable");
    assert_eq!(
        w.rt.focused().map(|k| k.as_str().to_owned()).as_deref(),
        Some("error-dismiss")
    );
    press(&mut w, "error-dismiss");
    assert!(w.rt.state().state.error.is_none());
    assert!(!has_key(&mut w.rt, "error"));
    assert!(!has_key(&mut w.rt, "error-dismiss"));
}
