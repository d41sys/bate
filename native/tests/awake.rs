//! Keeping the Mac awake, and routines that did not run, through the window.

#![cfg(feature = "gui")]

mod support;

use native::app::picture_now;
use native::window::settle;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use support::*;

/// The page menu's Routines.
const ROUTINES: usize = 1;

fn quiet(w: &mut World) {
    settle(&mut w.rt, |a| a.state.idle());
    native::window::rest(&mut w.rt);
}

fn said(w: &mut World, part: &str) -> bool {
    shows(&mut w.rt, part)
}

fn only(w: &World, command: &str) -> Value {
    let found = requests_of(&w.service, command);
    assert_eq!(found.len(), 1, "one {command}: {found:?}");
    let mut fields = found[0].clone();
    for name in ["id", "type"] {
        fields.as_object_mut().expect("an object").remove(name);
    }
    fields
}

#[test]
fn general_keeps_the_mac_awake_and_says_what_that_cannot_do() {
    let mut w = world();
    let state = Arc::new(Mutex::new(
        json!({"enabled": false, "onBattery": false, "holding": false}),
    ));
    let read = Arc::clone(&state);
    w.service
        .answer_with("get_awake", move |_, _| read.lock().expect("lock").clone());
    let write = Arc::clone(&state);
    w.service.answer_with("set_awake", move |_, request| {
        let mut state = write.lock().expect("lock");
        state["enabled"] = request["enabled"].clone();
        state["onBattery"] = request["onBattery"].clone();
        state["holding"] = request["enabled"].clone();
        json!({})
    });
    press(&mut w, "settings");
    quiet(&mut w);
    category(&mut w, "general");
    quiet(&mut w);
    assert!(said(
        &mut w,
        "A closed lid, or choosing Sleep, still puts the Mac to sleep"
    ));
    assert!(!said(&mut w, "Holding this Mac awake now."));
    press(&mut w, "settings-awake");
    quiet(&mut w);
    assert_eq!(
        only(&w, "set_awake"),
        json!({"enabled": true, "onBattery": false})
    );
    assert!(said(&mut w, "Holding this Mac awake now."));
    press(&mut w, "settings-awake-battery");
    quiet(&mut w);
    assert_eq!(
        requests_of(&w.service, "set_awake")[1]["onBattery"],
        json!(true)
    );
}

/// A daily routine that did not run while the Mac slept.
fn missed_routine() -> Value {
    let day = 24 * 3_600_000_i64;
    let now = picture_now();
    json!({"id": "r7", "name": "Brief", "prompt": "Look.", "enabled": true,
        "webhook": false, "chat": false, "afterMiss": "tell",
        "schedule": {"frequency": "daily", "interval": 1, "time": "09:00"},
        "nextRunMs": now + day, "sleepsAfterMin": 10,
        "miss": {"firstDueMs": now - 2 * day, "dueMs": now - day, "count": 2,
            "why": "asleep", "waiting": false}})
}

#[test]
fn a_routine_says_what_did_not_run_and_when_the_mac_will_be_asleep() {
    let mut w = opened("b1");
    w.service
        .answer("list_routines", json!({"routines": [missed_routine()]}));
    go_page(&mut w, ROUTINES);
    quiet(&mut w);
    assert!(said(
        &mut w,
        "Did not run 2 times. The last was due: Yesterday"
    ));
    assert!(said(&mut w, "This Mac was asleep"));
    assert!(said(&mut w, "Next run: Tomorrow"));
    assert!(said(&mut w, "this Mac sleeps after about 10 minutes"));
    press(&mut w, "routine-r7-missed-dismiss");
    quiet(&mut w);
    assert_eq!(
        only(&w, "dismiss_missed_run"),
        json!({"bot": "b1", "routineId": "r7"})
    );
    press(&mut w, "routine-r7-missed-run");
    quiet(&mut w);
    assert_eq!(
        only(&w, "run_routine"),
        json!({"bot": "b1", "routineId": "r7"})
    );
}

#[test]
fn the_dialog_chooses_what_happens_after_a_miss() {
    let mut w = opened("b1");
    w.service
        .answer("list_routines", json!({"routines": [missed_routine()]}));
    go_page(&mut w, ROUTINES);
    quiet(&mut w);
    press(&mut w, "routine-r7-more");
    press(&mut w, "routine-r7-menu:0");
    assert_eq!(chosen(&mut w.rt, "routines:dialog:after-miss"), "Tell me");
    choose(
        &mut w,
        "routines:dialog:after-miss",
        "Run it once when back",
    );
    press(&mut w, "routines-go");
    quiet(&mut w);
    assert_eq!(only(&w, "set_routine")["routine"]["afterMiss"], "run");
}

#[test]
fn today_says_what_did_not_run_with_run_now_and_dismiss() {
    let mut w = world();
    press(&mut w, "activity");
    quiet(&mut w);
    let miss = missed_routine()["miss"].clone();
    w.service.answer(
        "list_today",
        json!({"briefs": [], "runs": [], "spend": [],
            "missed": [{"bot": "b1", "routine": "r7", "name": "Brief", "miss": miss}]}),
    );
    press(&mut w, "today");
    quiet(&mut w);
    assert!(said(&mut w, "Did not run"));
    assert!(said(&mut w, "This Mac was asleep"));
    press(&mut w, "today-missed-b1-r7-dismiss");
    quiet(&mut w);
    assert_eq!(
        only(&w, "dismiss_missed_run"),
        json!({"bot": "b1", "routineId": "r7"})
    );
}

#[test]
fn a_notice_offers_run_now_once_and_not_after_the_routine_has_run_since() {
    let mut w = opened("b1");
    w.service
        .answer("list_routines", json!({"routines": [missed_routine()]}));
    go_page(&mut w, ROUTINES);
    quiet(&mut w);
    // One Run now: the notice's. The row's own is under the same words.
    assert!(has_key(&mut w.rt, "routine-r7-missed-run"));
    assert!(!has_key(&mut w.rt, "routine-r7-test"));
    assert!(said(&mut w, "Preview"));
    assert!(!said(&mut w, "Test run"));

    let mut ran = missed_routine();
    ran["lastRun"] = json!({"atMs": picture_now(), "outcome": "done"});
    w.service
        .answer("list_routines", json!({"routines": [ran]}));
    w.service
        .send(json!({"type": "routines_changed", "bot": "b1"}));
    let at = std::time::Instant::now();
    while !said(&mut w, "It has run since.") {
        assert!(at.elapsed().as_secs() < 10, "{:?}", texts(&mut w.rt));
        native::window::rest(&mut w.rt);
    }
    assert!(!has_key(&mut w.rt, "routine-r7-missed-run"));
    assert!(has_key(&mut w.rt, "routine-r7-missed-dismiss"));
    assert!(has_key(&mut w.rt, "routine-r7-test"));
}

#[test]
fn the_dialog_and_general_say_plainly_what_is_not_run_or_held() {
    let mut w = opened("b1");
    w.service
        .answer("list_routines", json!({"routines": [missed_routine()]}));
    go_page(&mut w, ROUTINES);
    quiet(&mut w);
    press(&mut w, "routine-r7-more");
    press(&mut w, "routine-r7-menu:0");
    assert!(said(&mut w, "A missed time is not run later."));

    let mut w = world();
    w.service.answer(
        "get_awake",
        json!({"enabled": true, "onBattery": false, "holding": false}),
    );
    press(&mut w, "settings");
    quiet(&mut w);
    category(&mut w, "general");
    quiet(&mut w);
    assert!(said(
        &mut w,
        "every 30 minutes or less keeps it awake only while a bot works, not in between."
    ));
    assert!(!said(&mut w, "Activity Monitor"));
}

#[test]
fn each_reason_is_said_as_what_it_was() {
    for (why, words) in [
        ("busy", "The bot was busy."),
        ("spend_cap", "The bot had reached its daily spend cap."),
        ("signed_out", "A connector needed a sign-in."),
        ("backoff", "It was held back after failed runs."),
        ("precheck", "Its check said not to run."),
        ("ended", "The routine reached its end first."),
        (
            "asleep",
            "This Mac was asleep, or its clock was set forward.",
        ),
    ] {
        let mut w = opened("b1");
        let mut routine = missed_routine();
        routine["miss"]["why"] = json!(why);
        w.service
            .answer("list_routines", json!({"routines": [routine]}));
        go_page(&mut w, ROUTINES);
        quiet(&mut w);
        assert!(said(&mut w, words), "{why}: {:?}", texts(&mut w.rt));
        assert!(said(&mut w, "Missed"));
    }
}
