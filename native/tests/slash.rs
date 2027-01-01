//! What a `/` in the message box calls up, through the window against the made-up service: when the
//! list is there, what its keys and the pointer choose, and what the service is then asked.

#![cfg(feature = "gui")]

mod support;

use native::app::{App, BOX, COMPOSER, picture_now};
use native::bridge::Bridge;
use native::fixture::{Data, Fixture};
use native::slash::{LIST, line_key, skill_key};
use native::window::{rest, runtime, settle};
use native::zone::Zone;
use serde_json::{Value, json};
use support::*;
use weft::{KeyEvent, Runtime};

fn key(w: &mut World, name: &str) {
    w.rt.key_down(&KeyEvent::new(name));
    rest(&mut w.rt);
}

/// Types `words` in the message box, and waits for the skills the first `/` asks for.
fn typed(w: &mut World, words: &str) {
    type_into(w, COMPOSER, words);
    settle(&mut w.rt, |a| a.state.idle());
    rest(&mut w.rt);
}

/// What the message box holds.
fn held(w: &mut World) -> String {
    node_of(&mut w.rt, COMPOSER).expect("the box")["value"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

fn has(w: &mut World, word: &str) -> bool {
    has_key(&mut w.rt, &line_key(word))
}

/// The keys of the lines that have the light: never more than one.
fn chosen(rt: &mut Runtime<App>) -> Vec<String> {
    fn walk(n: &Value, out: &mut Vec<String>) {
        let key = n["key"].as_str().unwrap_or_default();
        let word = key.strip_prefix(LIST).and_then(|k| k.strip_prefix(':'));
        out.extend(
            word.and_then(|w| w.strip_suffix(":chosen"))
                .map(str::to_owned),
        );
        for c in n["children"].as_array().into_iter().flatten() {
            walk(c, out);
        }
    }
    let mut out = Vec::new();
    walk(&rt.tree(), &mut out);
    out
}

fn is_chosen(w: &mut World, word: &str) {
    assert_eq!(chosen(&mut w.rt), [line_key(word)]);
}

fn is_chosen_skill(w: &mut World, name: &str) {
    assert_eq!(chosen(&mut w.rt), [skill_key(name)]);
}

fn asked(w: &World, command: &str) -> usize {
    requests_of(&w.service, command).len()
}

#[test]
fn a_slash_calls_up_the_list_over_the_box_and_the_box_keeps_the_focus() {
    let mut w = opened("b1");
    assert_eq!(asked(&w, "list_skills"), 0, "not asked before it is needed");
    typed(&mut w, "/");
    is_chosen(&mut w, "new");
    assert!(w.rt.focused().is_some_and(|k| k.as_str() == COMPOSER));
    let (list, message) = (by_key(&mut w.rt, LIST), by_key(&mut w.rt, BOX));
    close(message.y - (list.y + list.h), 8.0, "between list and box");
    close(list.x, message.x, "the list's start");
    // Off: `harvest-log`.
    assert!(has_key(&mut w.rt, &skill_key("pruning-guide")));
    assert!(!has_key(&mut w.rt, &skill_key("harvest-log")));

    typed(&mut w, "co");
    is_chosen(&mut w, "compact");
    assert!(!has(&mut w, "plan"));
    assert_eq!(asked(&w, "list_skills"), 1);
}

#[test]
fn enter_and_tab_do_what_the_line_says_and_send_nothing() {
    for how in ["Enter", "Tab"] {
        let mut w = opened("b1");
        typed(&mut w, "/pl");
        key(&mut w, how);
        assert!(has_key(&mut w.rt, "plan-mode-toggle"), "{how}: plan is on");
        assert_eq!(held(&mut w), "");
        assert!(!has_key(&mut w.rt, LIST));
        assert_eq!(asked(&w, "prompt"), 0);
    }
    let mut w = opened("b1");
    typed(&mut w, "/compact");
    key(&mut w, "Enter");
    sent(&w, |r| r["type"] == "compact" && r["bot"] == "b1");
    assert_eq!(asked(&w, "prompt"), 0);
}

#[test]
fn a_press_on_a_line_does_what_it_says() {
    let mut w = opened("b1");
    typed(&mut w, "/");
    press(&mut w, &line_key("new"));
    sent(&w, |r| r["type"] == "new_conversation" && r["bot"] == "b1");
    assert_eq!(held(&mut w), "");
    assert!(!has_key(&mut w.rt, LIST));
}

#[test]
fn a_skill_starts_the_message_that_names_it() {
    let mut w = opened("b1");
    typed(&mut w, "/prun");
    is_chosen_skill(&mut w, "pruning-guide");
    key(&mut w, "Enter");
    assert_eq!(held(&mut w), "Use the pruning-guide skill: ");
    // The caret is after it.
    typed(&mut w, "the pear");
    assert_eq!(held(&mut w), "Use the pruning-guide skill: the pear");
    assert_eq!(asked(&w, "prompt"), 0);
}

#[test]
fn a_skill_named_as_a_command_is_a_line_of_its_own() {
    let mut w = opened("b1");
    let skill = json!({"name": "plan", "description": "Plans the beds.", "enabled": true});
    w.service.answer("list_skills", json!({"skills": [skill]}));
    // The last line, out of view until the keys come to it; the command is far above.
    typed(&mut w, "/");
    key(&mut w, "ArrowUp");
    is_chosen_skill(&mut w, "plan");
    let list = by_key(&mut w.rt, LIST);
    let line = by_key(&mut w.rt, &skill_key("plan"));
    assert!(line.y >= list.y && line.y + line.h <= list.y + list.h);

    typed(&mut w, "plan");
    is_chosen(&mut w, "plan");
    key(&mut w, "ArrowDown");
    is_chosen_skill(&mut w, "plan");
    key(&mut w, "Enter");
    assert_eq!(held(&mut w), "Use the plan skill: ");
    assert!(!has_key(&mut w.rt, "plan-mode-toggle"), "not the command");
}

#[test]
fn a_path_and_a_word_that_names_nothing_are_sent_as_they_are() {
    for words in ["/usr/bin", "/zzz", "/plan the week"] {
        let mut w = opened("b1");
        typed(&mut w, words);
        assert!(!has_key(&mut w.rt, LIST), "{words}");
        key(&mut w, "Enter");
        sent(&w, |r| r["type"] == "prompt" && r["text"] == words);
    }
}

#[test]
fn escape_and_a_press_elsewhere_put_the_list_away_until_more_is_typed() {
    let mut w = opened("b1");
    typed(&mut w, "/");
    key(&mut w, "Escape");
    assert!(!has_key(&mut w.rt, LIST));
    assert_eq!(held(&mut w), "/");
    typed(&mut w, "p");
    assert!(has_key(&mut w.rt, LIST));

    w.rt.pointer_down(1000.0, 300.0);
    w.rt.pointer_up(1000.0, 300.0);
    rest(&mut w.rt);
    assert!(!has_key(&mut w.rt, LIST));
    assert_eq!(held(&mut w), "/p");
}

#[test]
fn the_arrows_go_round_and_pass_what_cannot_be_done_now() {
    let mut w = opened("b1");
    typed(&mut w, "/");
    key(&mut w, "ArrowUp");
    is_chosen_skill(&mut w, "pruning-guide");
    key(&mut w, "ArrowDown");
    is_chosen(&mut w, "new");

    // Quill works: there is something to stop, and nothing to compact.
    let mut w = opened("b2");
    typed(&mut w, "/");
    assert!(has(&mut w, "stop"));
    key(&mut w, "ArrowDown");
    is_chosen(&mut w, "temp");
    key(&mut w, "ArrowDown");
    is_chosen(&mut w, "plan");
    typed(&mut w, "compact");
    assert_eq!(chosen(&mut w.rt), Vec::<String>::new());
    key(&mut w, "Enter");
    assert_eq!(held(&mut w), "/compact", "nothing is done, and it stays");
    assert_eq!((asked(&w, "compact"), asked(&w, "prompt")), (0, 0));
}

#[test]
fn a_pointer_that_rests_chooses_nothing_and_one_that_moves_does() {
    let mut w = opened("b1");
    typed(&mut w, "/");
    let at = by_key(&mut w.rt, &line_key("find"));
    let (x, y) = (at.x + 40.0, at.y + at.h / 2.0);
    key(&mut w, "Escape");
    key(&mut w, "Backspace");
    w.rt.pointer_move(x, y);
    rest(&mut w.rt);

    typed(&mut w, "/");
    is_chosen(&mut w, "new");
    w.rt.pointer_move(x + 1.0, y);
    rest(&mut w.rt);
    is_chosen(&mut w, "find");
    key(&mut w, "ArrowDown");
    is_chosen(&mut w, "changes");
}

#[test]
fn an_installed_agent_has_no_command_that_only_a_bots_own_engine_does() {
    let mut data = Data::sample();
    for bot in &mut data.bots {
        if bot["id"] == "b1" {
            bot["agent"] = json!(["claude-agent-acp"]);
        }
    }
    let service = Fixture::start(data);
    let bridge = Bridge::start(service.socket().to_path_buf());
    let app = App::new(bridge, Zone::Fixed(0), Some(picture_now()), Some("b1"));
    let mut rt = runtime(app, (1180.0, 760.0), 1.0, false);
    settle(&mut rt, |a| a.state.loaded && a.state.idle());
    rest(&mut rt);
    let mut w = World { rt, service };
    typed(&mut w, "/");
    assert!(has(&mut w, "new"));
    for word in ["compact", "plan", "aside"] {
        assert!(!has(&mut w, word), "{word}");
    }
}

#[test]
fn a_draft_that_begins_with_a_slash_calls_up_nothing() {
    let mut w = opened("b1");
    typed(&mut w, "/");
    press(&mut w, "bot-b3");
    settle(&mut w.rt, |a| a.state.loaded && a.state.idle());
    rest(&mut w.rt);
    assert!(!has_key(&mut w.rt, LIST), "another conversation");
    press(&mut w, "bot-b1");
    settle(&mut w.rt, |a| a.state.loaded && a.state.idle());
    rest(&mut w.rt);
    assert_eq!(held(&mut w), "/", "the draft is back");
    assert!(!has_key(&mut w.rt, LIST));
}

#[test]
fn the_list_looks_as_it_did() {
    run_script("talk/slash", &["--snapshots", "tests/snapshots"]);
}
