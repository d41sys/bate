//! What the page draws as `<details>` is a disclosure here: its summary row is the control, with
//! the role, the expanded state, the keyboard and the name of a summary, and what it opens is built
//! only while it is open. A run of calls and each call in it are such a part; the same goes for the
//! add-ons' tiles, the first run, the mail, the notes and the comments of the changes (their
//! presses are in the tests of those pages). Against the made-up service.

#![cfg(feature = "gui")]

mod support;

use native::app::LOG;
use serde_json::Value;
use support::*;
use weft::{KeyEvent, Runtime};

/// The element with `key` as an assistive tool is told of it: its role, name and states.
fn told(rt: &mut Runtime<native::app::App>, key: &str) -> Value {
    rt.set_a11y_active(true);
    rt.a11y_update();
    let tree = rt.a11y_json().expect("the tree for assistive tools");
    find(&tree, &|n| n["key"] == key)
        .unwrap_or_else(|| panic!("`{key}` is not in the tree"))
        .clone()
}

fn states(node: &Value) -> Vec<String> {
    node["states"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s.as_str().map(str::to_owned))
        .collect()
}

fn at_the_top(w: &mut World) {
    assert!(w.rt.scroll_by(LOG, 0.0, -10000.0));
    w.rt.finish_rows();
}

#[test]
fn a_run_of_calls_is_a_disclosure_that_the_summary_opens_with_the_keys_and_the_pointer() {
    let mut w = opened("b1");
    at_the_top(&mut w);
    let run = told(&mut w.rt, "run-3");
    assert_eq!(run["role"], "details");
    let summary = told(&mut w.rt, "run-3/summary");
    assert_eq!(summary["role"], "disclosure-triangle");
    assert!(
        states(&summary).contains(&"collapsed".to_owned()),
        "{summary}"
    );
    assert_eq!(summary["name"], "1 failed, read 2 files, ran 1 command");
    // Like `details.run > summary { display: inline-flex }`: shrink-wrapped, not the whole row.
    let run_box = by_key(&mut w.rt, "run-3");
    let summary_box = by_key(&mut w.rt, "run-3/summary");
    assert!(
        summary_box.w < run_box.w,
        "summary should shrink-wrap: {summary_box:?} inside {run_box:?}"
    );
    assert!(!has_key(&mut w.rt, "run-3/body"), "nothing is built shut");
    assert!(!shows(&mut w.rt, "ls notes | wc -l"));

    // Enter with the summary focused opens it, Space closes it.
    assert!(w.rt.focus("run-3/summary"));
    assert!(w.rt.key_down(&KeyEvent::new("Enter")));
    w.rt.finish_rows();
    assert!(has_key(&mut w.rt, "run-3/body"));
    assert!(shows(&mut w.rt, "ls notes | wc -l"));
    assert!(states(&told(&mut w.rt, "run-3/summary")).contains(&"expanded".to_owned()));
    assert!(w.rt.key_down(&KeyEvent::new("Space")));
    native::window::rest(&mut w.rt);
    assert!(!has_key(&mut w.rt, "run-3/body"));
    assert!(states(&told(&mut w.rt, "run-3/summary")).contains(&"collapsed".to_owned()));

    // The pointer too, and an assistive tool's press is the same.
    press(&mut w, "run-3/summary");
    assert!(has_key(&mut w.rt, "run-3/body"));
}

#[test]
fn a_call_opens_to_what_it_was_given_and_what_it_returned() {
    let mut w = opened("b1");
    at_the_top(&mut w);
    press(&mut w, "run-3/summary");
    let call = told(&mut w.rt, "call-6/summary");
    assert_eq!(call["role"], "disclosure-triangle");
    assert!(states(&call).contains(&"collapsed".to_owned()));
    assert!(!has_key(&mut w.rt, "call-6/body"));
    press(&mut w, "call-6/summary");
    assert!(has_key(&mut w.rt, "call-6/body"));
    assert!(states(&told(&mut w.rt, "call-6/summary")).contains(&"expanded".to_owned()));
    press(&mut w, "call-6/summary");
    assert!(!has_key(&mut w.rt, "call-6/body"));
}

#[test]
fn what_a_run_has_opened_stays_as_the_person_left_it_when_the_conversation_is_read_again() {
    let mut w = opened("b1");
    at_the_top(&mut w);
    press(&mut w, "run-3/summary");
    assert!(has_key(&mut w.rt, "run-3/body"));
    // Another line comes in; the person's choice is not undone by the redraw.
    w.service.send(serde_json::json!({"type": "bots_changed"}));
    settle_idle(&mut w);
    assert!(has_key(&mut w.rt, "run-3/body"));
}

fn settle_idle(w: &mut World) {
    native::window::settle(&mut w.rt, |a| a.state.idle());
    w.rt.finish_rows();
}
