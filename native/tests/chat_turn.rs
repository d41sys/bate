//! A turn in the conversation: each thing is said once.
#![cfg(feature = "gui")]

mod support;

use native::app::{App, picture_now};
use native::bridge::Bridge;
use native::fixture::{Data, Fixture};
use native::window::{rest, runtime, settle};
use native::zone::Zone;
use serde_json::{Value, json};
use support::*;
use weft::Runtime;

fn open(data: Data, bot: &'static str) -> (Fixture, Runtime<App>) {
    let service = Fixture::start(data);
    let bridge = Bridge::start(service.socket().to_path_buf());
    let app = App::new(bridge, Zone::Fixed(0), Some(picture_now()), None);
    let mut rt = runtime(app, (1000.0, 700.0), 1.0, false);
    settle(&mut rt, |a| a.connected() && !a.state.bots.is_empty());
    rt.update(|app, _| app.open(bot));
    settle(&mut rt, move |a| {
        a.state.loaded && a.state.open.as_ref().is_some_and(|o| o.bot == bot) && a.state.idle()
    });
    rest(&mut rt);
    (service, rt)
}

/// Every word and name on the screen, a line each.
fn said(rt: &mut Runtime<App>) -> String {
    fn walk(node: &Value, out: &mut String) {
        for key in ["text", "label", "value"] {
            if let Some(words) = node[key].as_str() {
                out.push_str(words);
                out.push('\n');
            }
        }
        for child in node["children"].as_array().into_iter().flatten() {
            walk(child, out);
        }
    }
    let mut out = String::new();
    walk(&rt.tree(), &mut out);
    out
}

fn transcript(entries: Vec<Value>) -> Data {
    let mut data = Data::sample();
    let rows = entries
        .into_iter()
        .enumerate()
        .map(|(i, e)| json!({"seq": i + 1, "at": picture_now() - 60_000, "entry": e}))
        .collect();
    data.transcripts.insert("b6".into(), rows);
    data
}

#[test]
fn one_written_file_is_one_row_that_names_it() {
    let data = transcript(vec![
        json!({"type": "prompt", "nonce": "a", "text": "Write it down."}),
        json!({"type": "tool_start", "call": "c", "tool": "write", "args": {"path": "notes/plums.md", "content": "x"}}),
        json!({"type": "tool_end", "call": "c", "output": "ok", "isError": false}),
        json!({"type": "turn_end", "reason": "done"}),
    ]);
    let (_service, mut rt) = open(data, "b6");
    let words = said(&mut rt);
    assert!(words.contains("Wrote notes/plums.md"), "{words}");
    assert!(!words.contains("Wrote 1 file"), "{words}");
    assert!(!words.contains("Changed 1 file"), "{words}");
    assert!(words.contains("See changes"), "{words}");
}

#[test]
fn attached_files_are_named_and_not_listed_as_text() {
    let data = transcript(vec![
        json!({"type": "prompt", "nonce": "a", "text": "Read these.\n\nAttached:\n- attachments/9f2c/harvest-plan.pdf"}),
        json!({"type": "turn_end", "reason": "done"}),
    ]);
    let (_service, mut rt) = open(data, "b6");
    let words = said(&mut rt);
    assert!(words.contains("Attached file harvest-plan.pdf"), "{words}");
    assert!(!words.contains("Attached:"), "{words}");
    assert!(!words.contains("attachments/9f2c"), "{words}");
}

#[test]
fn a_bot_that_waits_for_an_answer_is_not_said_to_be_working() {
    let (_service, mut rt) = open(Data::sample(), "b3");
    assert!(!rt.state().state.questions.is_empty(), "b3 asks");
    let words = said(&mut rt);
    assert!(words.contains("Waiting for you"), "{words}");
    assert!(
        find(&rt.tree(), &|n| n["role"] == "status"
            && n["label"] == "Working…")
        .is_none()
    );
}

#[test]
fn the_context_window_is_a_ring_and_not_a_stray_word() {
    let (_service, mut rt) = open(Data::sample(), "b3");
    let tree = rt.tree();
    let button = find(&tree, &|n| {
        n["role"] == "button" && n["label"] == "Inspect context window"
    });
    assert!(button.is_some(), "{}", said(&mut rt));
    assert!(!said(&mut rt).lines().any(|l| l == "Context"));
}

#[test]
fn the_stop_sign_is_a_filled_square() {
    let (_service, mut rt) = open(Data::sample(), "b2");
    let stop = by_key(&mut rt, native::app::STOP);
    let (x, y) = (
        (stop.x + stop.w / 2.0) as usize,
        (stop.y + stop.h / 2.0) as usize,
    );
    let (Some(middle), Some(ground)) = (
        pixel(&mut rt, x, y),
        pixel(&mut rt, (stop.x + 4.0) as usize, y),
    ) else {
        return;
    };
    assert_ne!(middle, ground, "the sign has a hole in its middle");
}

#[test]
fn what_enter_does_while_a_bot_works_is_said_short_enough_for_a_narrow_window() {
    let (_service, mut rt) = open(Data::sample(), "b2");
    assert_eq!(placeholder(&mut rt), "Enter queues, ⌥Enter steers the turn");
}

#[test]
fn a_bots_state_stands_beside_its_name() {
    let (_service, mut rt) = open(Data::sample(), "b1");
    let name = by_text_under(&mut rt, "header", "Maple");
    let state = by_text_under(&mut rt, "header", "Ready");
    assert!(
        state.x >= name.x + name.w,
        "the state {state:?} is not after the name {name:?}"
    );
    let middle = state.y + state.h / 2.0;
    assert!(
        middle > name.y && middle < name.y + name.h,
        "the state {state:?} is not on the name's line {name:?}"
    );
}
