//! The helpers a turn has at work, as the person follows and stops them: on the strip over the
//! message box and on Today. `BATE_PICS=<dir>` also writes pictures of them.

#![cfg(feature = "gui")]

mod support;

use native::app::{App, picture_now};
use native::bridge::Bridge;
use native::fixture::{Data, Fixture};
use native::live_strip::{HELPERS, STOP, STRIP};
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

/// A helper that the third one started.
fn under() -> Value {
    json!({"type": "agent_start", "agent": "agent3", "parent": "agent2", "call": "fanout2/c4",
        "calls": "fanout2/c4/", "task": "Read the notes of October", "readOnly": true})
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

/// The second helper asks the person before it goes on.
fn asks(w: &mut World) {
    say(
        w,
        json!({"type": "question", "question": "q-h", "title": "Read `/etc/hosts`?",
            "options": ["Approve", "Always", "Deny"], "kind": "read", "target": "/etc/hosts",
            "agent": "agent1"}),
    );
    // The service lists the question and the helpers together.
    let agents: Vec<Value> = (0..3)
        .map(|at| {
            json!({"agent": format!("agent{at}"), "parent": null, "calls": format!("fanout{at}/"),
                "task": TASKS[at], "step": null})
        })
        .collect();
    let questions = json!([{"question": "q-h", "title": "Read `/etc/hosts`?",
        "options": ["Approve", "Always", "Deny"], "kind": "read", "target": "/etc/hosts",
        "agent": "agent1"}]);
    w.service.answer_with("list_attention", move |_, _| {
        json!({"items": [{"bot": "b1", "conversation": "c-b1", "title": "Notes about the orchard",
            "atMs": picture_now(), "busy": true, "line": "", "ended": null, "error": null,
            "questions": questions, "agents": agents}]})
    });
    w.service.send(json!({"type": "bots_changed"}));
    settle(&mut w.rt, |a| {
        a.state.idle() && a.at_work().is_some_and(|i| i.asks("agent1"))
    });
    rest(&mut w.rt);
}

fn picture(w: &mut World, name: &str) {
    let Some(dir) = std::env::var_os("BATE_PICS") else {
        return;
    };
    let image = w.rt.snapshot().expect("a picture");
    let path = std::path::Path::new(&dir).join(format!("{name}.png"));
    std::fs::write(path, weft_gfx::encode_png(&image)).expect("written");
}

/// The card of a question the bot of the open chat asks.
fn asked(dark: bool, question: Value) -> World {
    let mut w = window((1180.0, 760.0), dark);
    say(&mut w, question);
    settle(&mut w.rt, |a| a.state.questions.len() == 1);
    rest(&mut w.rt);
    w
}

#[test]
fn a_card_names_a_folder_and_what_is_clicked_in_the_persons_words() {
    for dark in [false, true] {
        let look = if dark { "dark" } else { "light" };
        let mut w = asked(
            dark,
            json!({"type": "question", "question": "q-f", "title": "Read and change the files in this folder",
                "options": ["Approve", "Deny"], "kind": "hard_stop",
                "target": "folder:write:/Users/mai/Documents"}),
        );
        picture(&mut w, &format!("ask-folder-{look}"));
        for words in [
            "/Users/mai/Documents",
            "The bot keeps this folder until you remove it in its Settings.",
            "Allow",
        ] {
            assert!(shows(&mut w.rt, words), "no `{words}`");
        }
        // It is kept, so it is not allowed once.
        assert!(!shows(&mut w.rt, "Allow once"));
        assert!(!shows(&mut w.rt, "folder:"));

        let mut w = asked(
            dark,
            json!({"type": "question", "question": "q-c", "title": "Browser: click element 12",
                "options": ["Approve", "Conversation", "Always", "Deny"], "kind": "browser_act",
                "target": "browser_act:click",
                "detail": "link \"Releases\"\nhttps://example.com/"}),
        );
        picture(&mut w, &format!("ask-click-{look}"));
        for words in [
            "Click this on the page",
            "link \"Releases\"",
            "Always allow clicks on any page",
        ] {
            assert!(shows(&mut w.rt, words), "no `{words}`");
        }
        assert!(!shows(&mut w.rt, "browser_act"));
    }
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
fn the_list_of_helpers_shuts_and_stays_shut_and_the_buttons_beside_it_do_not_shut_it() {
    let mut w = working((1180.0, 760.0), false);
    press(&mut w, STOP);
    assert!(has_key(&mut w.rt, HELPERS), "Stop is no part of the fold");
    press(&mut w, &format!("{STRIP}/summary"));
    assert!(!has_key(&mut w.rt, HELPERS));
    assert!(shows(&mut w.rt, "3 helpers at work"));
    say(
        &mut w,
        json!({"type": "agent_end", "agent": "agent2", "state": "done", "tokens": 9, "rounds": 1}),
    );
    helpers_at_work(&mut w, 2);
    assert!(!has_key(&mut w.rt, HELPERS));
    press(&mut w, &format!("{STRIP}/summary"));
    assert!(has_key(&mut w.rt, HELPERS));
}

#[test]
fn a_helper_that_asks_says_so_on_its_line_and_its_card_says_who_asks() {
    let mut w = working((1180.0, 760.0), false);
    asks(&mut w);
    let (says, first) = ("strip-helper-says-agent1", "strip-helper-says-agent0");
    let [says, first] = [says, first].map(|key| by_key(&mut w.rt, key));
    close(says.x, first.x, "what each is doing starts on one edge");
    // The wrapper of the question ends 4 px under its tile.
    let [question, strip, composer] =
        ["ask-q-h", "live-status", "box"].map(|key| by_key(&mut w.rt, key));
    close(
        strip.y - (question.y + question.h - 4.0),
        composer.y - (strip.y + strip.h),
        "the strip: from the question as from the message box",
    );
    assert!(
        shows(&mut w.rt, "Waiting for you"),
        "{:?}",
        texts(&mut w.rt)
    );
    assert!(says.w > 0.0);
    assert!(shows(
        &mut w.rt,
        "Asked by the helper: Find what was written about frost"
    ));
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

/// The room between `inner` and each edge of `outer`: top, right, bottom, left.
fn room(outer: Bounds, inner: Bounds) -> [f32; 4] {
    [
        inner.y - outer.y,
        outer.x + outer.w - inner.x - inner.w,
        outer.y + outer.h - inner.y - inner.h,
        inner.x - outer.x,
    ]
}

#[test]
fn the_strips_gaps_are_even_and_its_columns_stand_on_one_edge() {
    for size in [(480.0, 700.0), (900.0, 720.0), (1180.0, 760.0)] {
        let mut w = working(size, false);
        let tile = by_key(&mut w.rt, "live-status");
        let stop = by_key(&mut w.rt, STOP);
        let [top, right, ..] = room(tile, stop);
        close(top, right, "Stop: over it as beside it");
        let last = by_key(&mut w.rt, "strip-helper-stop-agent2");
        let [_, right, bottom, _] = room(tile, last);
        close(right, bottom, "the last line: under it as beside it");
        let edges = |rt: &mut _, part: &str| {
            [0, 1, 2].map(|at| by_key(rt, &format!("strip-helper{part}-agent{at}")))
        };
        let stops = edges(&mut w.rt, "-stop");
        for line in &stops {
            close(
                line.x + line.w,
                stop.x + stop.w,
                "every stop ends on one edge",
            );
            close(line.w, line.h, "a stop is square");
        }
        for says in edges(&mut w.rt, "-says") {
            close(
                says.x,
                edges(&mut w.rt, "-says")[0].x,
                "every step starts on one edge",
            );
        }
        let head = by_key(&mut w.rt, native::live_strip::DOT);
        for mark in edges(&mut w.rt, "-mark") {
            close(mark.x, head.x, "the marks stand on one edge");
        }
        let opens = by_key(&mut w.rt, &format!("{STRIP}/summary"));
        let [top, _, _, left] = room(tile, opens);
        close(top, left, "what opens the list: over it as beside it");
        say(&mut w, under());
        helpers_at_work(&mut w, 4);
        let (above, below) = ("strip-helper-says-agent2", "strip-helper-says-agent3");
        let [above, below] = [above, below].map(|key| by_key(&mut w.rt, key));
        close(
            above.x,
            below.x,
            "the step of a helper's helper: the same edge",
        );
        let composer = by_key(&mut w.rt, "box");
        close(tile.x, composer.x, "the strip starts with the message box");
        close(tile.w, composer.w, "and is as wide");
    }
}

#[test]
fn pictures() {
    if std::env::var_os("BATE_PICS").is_none() {
        return;
    }
    for dark in [false, true] {
        let scheme = if dark { "dark" } else { "light" };
        for (width, height) in [(480.0, 700.0), (900.0, 720.0), (1180.0, 760.0)] {
            let name = |what: &str| format!("{what}-{width}-{scheme}");
            let mut w = working((width, height), dark);
            picture(&mut w, &name("strip"));
            if width > 900.0 {
                let at = by_key(&mut w.rt, "strip-helper-stop-agent0");
                w.rt.pointer_move(at.x + at.w / 2.0, at.y + at.h / 2.0);
                rest(&mut w.rt);
                picture(&mut w, &name("hover"));
                w.rt.pointer_move(1.0, 1.0);
                press(&mut w, "strip-helper-stop-agent0");
                picture(&mut w, &name("stopping"));
                press(&mut w, &format!("{STRIP}/summary"));
                picture(&mut w, &name("shut"));
                let at = by_key(&mut w.rt, &format!("{STRIP}/summary"));
                w.rt.pointer_move(at.x + at.w / 2.0, at.y + at.h / 2.0);
                rest(&mut w.rt);
                picture(&mut w, &name("shut-hover"));
                w.rt.pointer_move(1.0, 1.0);
                press(&mut w, &format!("{STRIP}/summary"));
                // One that another helper started, and one that could not be stopped.
                say(&mut w, under());
                helpers_at_work(&mut w, 4);
                w.service
                    .refuse("stop_agent", "engine_error", "the engine did not answer");
                press(&mut w, "strip-helper-stop-agent1");
                settle(&mut w.rt, |a| a.state.idle());
                picture(&mut w, &name("nested-and-refused"));
                say(
                    &mut w,
                    json!({"type": "agent_end", "agent": "agent3", "state": "done", "tokens": 9, "rounds": 1}),
                );
                helpers_at_work(&mut w, 3);
            }
            if width > 480.0 {
                press(&mut w, "today");
                picture(&mut w, &name("today"));
                press(&mut w, "bot-b1");
            }
            asks(&mut w);
            picture(&mut w, &name("asks"));
            if width > 480.0 {
                press(&mut w, "today");
                picture(&mut w, &name("today-asks"));
            }
        }
    }
}
