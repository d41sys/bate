//! The helpers a turn has at work, as the person follows and stops them: on the strip over the
//! message box and on Today. `BATE_PICS=<dir>` also writes pictures of them.

#![cfg(feature = "gui")]

mod support;

use native::app::{App, picture_now};
use native::bridge::Bridge;
use native::fixture::{Data, Fixture};
use native::window::{rest, runtime, settle};
use native::zone::Zone;
use serde_json::{Value, json};
use support::*;

const TASKS: [&str; 3] = [
    "Count the ripe pears in every note of last week and say which trees they are from",
    "Find what was written about frost",
    "List the notes that name no tree",
];

fn started(at: usize) -> Value {
    json!({"type": "agent_start", "agent": format!("agent{at}"), "call": "f1",
        "calls": format!("fanout{at}/"), "task": TASKS[at], "readOnly": true})
}

fn reads(at: usize, tool: &str, args: Value) -> Value {
    json!({"type": "tool_start", "call": format!("fanout{at}/c{at}"), "tool": tool, "args": args})
}

/// A window of `size` with `b1` open.
fn window(size: (f32, f32), dark: bool) -> World {
    let service = Fixture::start(Data::sample());
    let bridge = Bridge::start(service.socket().to_path_buf());
    let app = App::new(bridge, Zone::Fixed(0), Some(picture_now()), Some("b1"));
    let mut rt = runtime(app, size, 1.0, dark);
    settle(&mut rt, |a| {
        a.connected() && a.state.loaded && a.state.idle() && a.state.attention.is_some()
    });
    rest(&mut rt);
    World { rt, service }
}

fn say(w: &mut World, entry: Value) {
    w.service.say("b1", entry);
}

fn helpers_at_work(w: &mut World, count: usize) {
    settle(&mut w.rt, move |a| {
        a.state.idle() && a.at_work().is_some_and(|i| i.agents.len() == count)
    });
    rest(&mut w.rt);
}

/// `b1` in a turn that has three helpers at work, each with a step of its own.
fn working(size: (f32, f32), dark: bool) -> World {
    let mut w = window(size, dark);
    w.service.change(|d| d.bots[0]["busy"] = json!(true));
    say(
        &mut w,
        json!({"type": "prompt", "nonce": "n-h", "text": "What do last week's notes say?"}),
    );
    say(&mut w, json!({"type": "turn_start", "nonce": "n-h"}));
    w.service.send(json!({"type": "bots_changed"}));
    settle(&mut w.rt, |a| {
        a.state.idle() && a.state.running && a.at_work().is_some()
    });
    say(
        &mut w,
        json!({"type": "tool_start", "call": "f1", "tool": "fan_out", "args": {"tasks": TASKS}}),
    );
    for at in 0..TASKS.len() {
        say(&mut w, started(at));
    }
    say(
        &mut w,
        reads(0, "search", json!({"pattern": "ripe", "path": "notes"})),
    );
    say(
        &mut w,
        reads(
            1,
            "read",
            json!({"path": "notes/2026/november/the-week-of-the-first-frost.md"}),
        ),
    );
    helpers_at_work(&mut w, 3);
    settle(&mut w.rt, |a| {
        a.at_work().is_some_and(|i| i.agents[1].step.is_some())
    });
    rest(&mut w.rt);
    w
}

#[test]
fn each_helper_has_a_line_with_its_task_and_its_own_step_and_is_stopped_alone() {
    let mut w = working((1180.0, 760.0), false);
    let once = (texts(&mut w.rt).iter().filter(|t| t.contains(TASKS[1]))).count();
    assert_eq!(
        once, 1,
        "the group in the conversation says it no second time"
    );
    for words in [
        "3 helpers at work",
        TASKS[1],
        "Searching for ripe in notes",
        // It has called nothing yet.
        "Thinking\u{2026}",
    ] {
        assert!(
            shows(&mut w.rt, words),
            "no `{words}`: {:?}",
            texts(&mut w.rt)
        );
    }

    press(&mut w, "strip-helper-stop-agent1");
    let asked = sent(&w, |r| r["type"] == "stop_agent");
    assert_eq!(
        (&asked["bot"], &asked["agent"]),
        (&json!("b1"), &json!("agent1"))
    );
    assert!(
        requests_of(&w.service, "abort").is_empty(),
        "the turn goes on"
    );
    // The service took it, and the helper has not ended yet: it is said, and asked once.
    assert!(shows(&mut w.rt, "Stopping\u{2026}"));
    w.rt.press_key("strip-helper-stop-agent1");
    assert_eq!(requests_of(&w.service, "stop_agent").len(), 1);

    say(
        &mut w,
        json!({"type": "agent_end", "agent": "agent1", "state": "stopped", "tokens": 9, "rounds": 1}),
    );
    helpers_at_work(&mut w, 2);
    assert!(shows(&mut w.rt, "2 helpers at work"));
    assert!(!has_key(&mut w.rt, "strip-helper-agent1"));
    assert!(has_key(&mut w.rt, "strip-helper-agent0"));
}

#[test]
fn a_helper_that_could_not_be_stopped_says_why_and_can_be_stopped_again() {
    let mut w = working((1180.0, 760.0), false);
    w.service
        .refuse("stop_agent", "engine_error", "the engine did not answer");
    press(&mut w, "strip-helper-stop-agent0");
    settle(&mut w.rt, |a| a.state.idle());
    assert!(
        shows(&mut w.rt, "Not stopped: the engine did not answer"),
        "{:?}",
        texts(&mut w.rt)
    );
    press(&mut w, "strip-helper-stop-agent0");
    settle(&mut w.rt, |a| a.state.idle());
    assert_eq!(requests_of(&w.service, "stop_agent").len(), 2);

    // Another helper by the same name was never asked to stop.
    say(&mut w, started(0));
    settle(&mut w.rt, |a| {
        (a.at_work().and_then(|i| i.helper("agent0"))).is_some_and(|h| !h.stopping)
    });
    rest(&mut w.rt);
    assert!(!texts(&mut w.rt).iter().any(|t| t.contains("Not stopped")));
}

#[test]
fn today_shows_the_same_lines_and_stops_a_helper_or_the_whole_turn() {
    let mut w = working((1180.0, 760.0), false);
    press(&mut w, "today");
    assert!(
        shows(&mut w.rt, "3 helpers at work"),
        "{:?}",
        texts(&mut w.rt)
    );
    assert!(shows(&mut w.rt, "Searching for ripe in notes"));
    let turn = by_key(&mut w.rt, "today-stop-c-b1");
    let last = by_key(&mut w.rt, "c-b1-helper-stop-agent2");
    close(
        turn.x + turn.w,
        last.x + last.w,
        "the stops end on one edge",
    );
    let card = by_key(&mut w.rt, "card-c-b1");
    let [top, right, ..] = room(card, turn);
    close(top, right, "Stop: over it as beside it");
    let [_, right, bottom, _] = room(card, last);
    close(right, bottom, "the last stop: under it as beside it");
    press(&mut w, "c-b1-helper-stop-agent2");
    assert_eq!(sent(&w, |r| r["type"] == "stop_agent")["agent"], "agent2");
    press(&mut w, "today-stop-c-b1");
    assert_eq!(sent(&w, |r| r["type"] == "abort")["bot"], "b1");
    assert!(shows(&mut w.rt, "Needs you"), "still on Today");
}

#[test]
fn a_turn_that_could_not_be_stopped_from_today_says_why_until_it_ends() {
    let mut w = working((1180.0, 760.0), false);
    press(&mut w, "today");
    w.service
        .refuse("abort", "engine_error", "the engine did not answer");
    press(&mut w, "today-stop-c-b1");
    settle(&mut w.rt, |a| a.state.idle());
    rest(&mut w.rt);
    assert!(shows(&mut w.rt, "Not stopped: the engine did not answer"));
    // It ends, and the next turn of the same conversation was never asked to stop.
    for busy in [false, true] {
        w.service.change(|d| d.bots[0]["busy"] = json!(busy));
        w.service.send(json!({"type": "bots_changed"}));
        w.service
            .send(json!({"type": "conversations_changed", "bot": "b1"}));
        settle(&mut w.rt, move |a| {
            let items = a.state.attention.iter().flatten();
            a.state.idle() && items.filter(|i| i.bot == "b1" && i.busy).count() == usize::from(busy)
        });
    }
    rest(&mut w.rt);
    assert!(has_key(&mut w.rt, "today-stop-c-b1"));
    assert!(!shows(&mut w.rt, "Not stopped"));
}

/// The room between `inner` and each edge of `outer`: top, right, bottom, left.
fn room(outer: Bounds, inner: Bounds) -> [f32; 4] {
    [
        inner.y - outer.y,
        outer.x + outer.w - inner.x - inner.w,
        outer.y + outer.h - inner.y - inner.h,
        inner.x - outer.x,
    ]
}
