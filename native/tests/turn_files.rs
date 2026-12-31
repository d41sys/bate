//! The files of a turn under its answer, what a press on one asks the service, and what the chat
//! says it can read before a file is attached.

#![cfg(feature = "gui")]

mod support;

use native::app::{App, picture_now};
use native::bridge::Bridge;
use native::fixture::{Data, Fixture};
use native::window::{picture_ready, rest, runtime, settle};
use native::zone::Zone;
use serde_json::{Value, json};
use support::*;

const DIR: &str = "/Users/ada/orchard";

fn listed() -> Value {
    json!({"more": false, "files": [
        {"path": format!("{DIR}/notes/index.md"), "name": "index.md", "kind": "Text", "bytes": 214, "opens": true, "changes": "notes/index.md"},
        {"path": format!("{DIR}/harvest-plan.xlsx"), "name": "harvest-plan.xlsx", "kind": "Spreadsheet", "bytes": 12_600, "opens": true},
        {"path": format!("{DIR}/water.sh"), "name": "water.sh", "kind": "Script", "bytes": 88, "opens": false,
            "note": "Opening this kind of file could run it, so it is only shown in Finder."},
        {"path": format!("{DIR}/old.pdf"), "name": "old.pdf", "kind": "PDF", "opens": false,
            "refused": "It was moved or removed."},
        {"path": format!("{DIR}/notes/plums.md"), "name": "plums.md", "kind": "Text", "bytes": 41, "opens": true, "changes": "notes/plums.md"},
    ]})
}

fn world(size: (f32, f32), dark: bool) -> World {
    world_of(Data::with_changes(), size, dark)
}

fn world_of(data: Data, size: (f32, f32), dark: bool) -> World {
    let long = data.transcripts["b1"].len() > 100;
    let service = Fixture::start(data);
    let mut answered = listed();
    // The long talk's turns each say that more changed than they list.
    answered["more"] = json!(long);
    service.answer("turn_files", answered);
    service.answer_with("turn_file", |_, request| {
        match (request["path"].as_str(), request["action"].as_str()) {
            (Some(path), Some(action)) if path.ends_with("water.sh") => {
                assert_ne!(action, "open", "a script is never asked to be opened");
                json!({"path": path, "opens": false,
                    "note": "Opening this kind of file could run it, so it is only shown in Finder."})
            }
            (path, _) => json!({"path": path, "opens": true}),
        }
    });
    let bridge = Bridge::start(service.socket().to_path_buf());
    let app = App::new(bridge, Zone::Fixed(0), Some(picture_now()), Some("b1"));
    let mut rt = runtime(app, size, 1.0, dark);
    settle(&mut rt, |a| picture_ready(a) && a.state.idle());
    rest(&mut rt);
    World { rt, service }
}

fn chip(w: &mut World, at: usize) -> String {
    let key = format!("file-n3-{at}");
    let tree = w.rt.tree();
    find(&tree, &|n| n["key"] == key.as_str()).unwrap_or_else(|| panic!("no chip {key}"))["label"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// Presses and takes in the service's answer.
fn act(w: &mut World, key: &str) {
    press(w, key);
    settle(&mut w.rt, |a| a.state.idle());
    rest(&mut w.rt);
}

#[test]
fn a_turns_files_are_chips_under_its_answer_with_open_reveal_copy_and_changes() {
    let mut w = world((1180.0, 900.0), false);
    let asked = w
        .service
        .wait_request(|r| r["type"] == "turn_files" && r["turnId"] == "n3");
    assert_eq!(asked["bot"], "b1");
    assert_eq!(chip(&mut w, 0), "index.md, Text · 214 B");
    assert_eq!(chip(&mut w, 1), "harvest-plan.xlsx, Spreadsheet · 12.3 KiB");
    assert_eq!(chip(&mut w, 3), "old.pdf, PDF · unavailable");
    assert!(!has_key(&mut w.rt, "turn-file-open"));

    // A press looks again, and offers what can be done.
    act(&mut w, "file-n3-0");
    let looked = w.service.wait_request(|r| r["type"] == "turn_file");
    assert_eq!(looked["action"], "check");
    assert_eq!(looked["path"], format!("{DIR}/notes/index.md"));
    assert_eq!(looked["turnId"], "n3");
    for key in [
        "turn-file-open",
        "turn-file-reveal",
        "turn-file-copy",
        "turn-file-changes",
    ] {
        assert!(has_key(&mut w.rt, key), "{key}");
    }
    act(&mut w, "turn-file-open");
    w.service
        .wait_request(|r| r["type"] == "turn_file" && r["action"] == "open");
    act(&mut w, "turn-file-reveal");
    w.service
        .wait_request(|r| r["type"] == "turn_file" && r["action"] == "reveal");

    // A script is only shown.
    act(&mut w, "file-n3-2");
    assert!(!has_key(&mut w.rt, "turn-file-open"));
    assert!(has_key(&mut w.rt, "turn-file-reveal"));
    assert!(shows(&mut w.rt, "could run it"));

    // A refused one says why and offers neither.
    w.service
        .refuse("turn_file", "refused", "It was moved or removed.");
    act(&mut w, "file-n3-3");
    assert!(!has_key(&mut w.rt, "turn-file-open") && !has_key(&mut w.rt, "turn-file-reveal"));
    assert!(shows(&mut w.rt, "It was moved or removed."));
    // Pressed again, the chip closes.
    act(&mut w, "file-n3-3");
    assert!(!has_key(&mut w.rt, "turn-file-copy"));
}

#[test]
fn a_turn_with_chips_does_not_count_its_files_again() {
    // Two writes in the run, which without chips would be counted on its row.
    let mut data = Data::with_changes();
    let rows = data.transcripts.get_mut("b1").expect("b1 has a transcript");
    let after = rows
        .iter()
        .position(|r| r["entry"]["type"] == "tool_end" && r["entry"]["call"] == "t7")
        .expect("the write of the last turn");
    let at = rows[after]["at"].clone();
    for (n, entry) in [
        json!({"type": "tool_start", "call": "t8", "tool": "write", "args": {"path": "notes/pears.md"}}),
        json!({"type": "tool_end", "call": "t8", "output": "ok", "isError": false}),
    ]
    .into_iter()
    .enumerate()
    {
        rows.insert(after + 1 + n, json!({"seq": 0, "at": at, "entry": entry}));
    }
    for (row, seq) in rows.iter_mut().zip(1..) {
        row["seq"] = json!(seq);
    }
    let mut w = world_of(data, (1180.0, 900.0), false);
    assert!(has_key(&mut w.rt, "file-n3-0"));
    assert!(shows(&mut w.rt, "See changes"));
    let said = texts(&mut w.rt);
    assert!(
        !said
            .iter()
            .any(|t| t.starts_with("Changed ") && t.contains(" file")),
        "{said:?}"
    );
}

#[test]
fn the_chat_says_which_files_bots_can_read_while_files_are_held_over_it() {
    let mut w = world((1180.0, 760.0), false);
    assert!(!has_key(&mut w.rt, "drop-kinds"));
    w.rt.update(|app, _| app.dropping = true);
    rest(&mut w.rt);
    let said = texts(&mut w.rt)
        .into_iter()
        .find(|t| t.starts_with("Attach files, up to 25 MiB each"))
        .expect("the kinds are said");
    for kind in ["PDF", ".docx", ".xlsx", ".pptx", "PNG", ".m4a"] {
        assert!(said.contains(kind), "{said}");
    }
}

#[test]
fn a_fresh_look_replaces_an_old_refusal_and_a_gone_file_looks_gone() {
    let mut w = world((1180.0, 900.0), false);
    // Moved away when it was listed, and back since: the look at it now is what counts.
    act(&mut w, "file-n3-3");
    assert!(
        has_key(&mut w.rt, "turn-file-open"),
        "it can be opened again"
    );
    assert!(!shows(&mut w.rt, "moved or removed"));
    assert_eq!(chip(&mut w, 3), "old.pdf, PDF");
    // And the other way round: there when listed, gone at the press.
    w.service
        .refuse("turn_file", "refused", "It was moved or removed.");
    act(&mut w, "file-n3-0");
    assert_eq!(chip(&mut w, 0), "index.md, Text · unavailable");
    assert!(!has_key(&mut w.rt, "turn-file-open"));
}

#[test]
fn an_open_of_a_file_that_is_only_shown_leaves_it_usable_and_in_reach_of_finder() {
    let mut w = world((1180.0, 900.0), false);
    let words = "It is only shown in Finder, because no app on this Mac opens this kind of file.";
    // Open is pressed before the look at the file has answered.
    w.service.hold("turn_file");
    press(&mut w, "file-n3-1");
    w.service.refuse("turn_file", "only_shown", words);
    press(&mut w, "turn-file-open");
    w.service
        .wait_request(|r| r["type"] == "turn_file" && r["action"] == "open");
    w.service.release("turn_file");
    settle(&mut w.rt, |a| a.state.idle());
    rest(&mut w.rt);
    assert_eq!(chip(&mut w, 1), "harvest-plan.xlsx, Spreadsheet · 12.3 KiB");
    assert!(!has_key(&mut w.rt, "turn-file-open"));
    assert!(has_key(&mut w.rt, "turn-file-reveal"));
    let said = texts(&mut w.rt);
    assert_eq!(said.iter().filter(|t| *t == words).count(), 1, "{said:?}");
}

#[test]
fn a_look_that_failed_for_another_reason_does_not_call_the_file_unavailable() {
    let mut w = world((1180.0, 900.0), false);
    w.service
        .refuse("turn_file", "internal", "the database is locked");
    act(&mut w, "file-n3-0");
    assert_eq!(chip(&mut w, 0), "index.md, Text · 214 B");
    assert!(has_key(&mut w.rt, "turn-file-open") && has_key(&mut w.rt, "turn-file-reveal"));
}

#[test]
fn a_turn_that_also_proposed_a_routine_has_its_card_and_under_it_the_files() {
    let mut w = world((1180.0, 900.0), false);
    w.service.say(
        "b1",
        json!({"type": "routine_card", "id": "abc", "status": "pending", "routineId": null,
            "when": "Every day at 08:00, UTC time",
            "proposal": {"name": "Index", "prompt": "Check the index.",
                "schedule": {"frequency": "daily", "interval": 1, "time": "08:00", "timezone": "UTC"}}}),
    );
    settle(&mut w.rt, |a| {
        a.shown.iter().any(|i| i.kind() == "routine_card") && a.state.idle()
    });
    w.rt.finish_rows();
    assert_eq!(chip(&mut w, 0), "index.md, Text · 214 B");
    let card = bounds(&mut w, "routine-card-abc-create");
    assert!(bounds(&mut w, "file-n3-0").1 > card.1);
    act(&mut w, "file-n3-0");
    assert!(has_key(&mut w.rt, "turn-file-open") && has_key(&mut w.rt, "routine-card-abc-create"));
}

#[test]
fn copy_path_takes_the_path_and_changes_shows_that_file_first_and_open() {
    let mut w = world((1280.0, 900.0), false);
    act(&mut w, "file-n3-4");
    act(&mut w, "turn-file-copy");
    assert_eq!(
        w.rt.clipboard().as_deref(),
        Some(format!("{DIR}/notes/plums.md").as_str())
    );
    act(&mut w, "turn-file-changes");
    let order = |w: &mut World| {
        let tree = w.rt.tree();
        let mut rows = Vec::new();
        collect(&tree, &mut rows);
        rows
    };
    assert_eq!(
        order(&mut w)[0],
        "file-notes/plums.md",
        "{:?}",
        order(&mut w)
    );
    assert!(shows(&mut w.rt, "Not ready until October."));
    // Folded by the person, and asked for again: it opens.
    press(&mut w, "file-notes/plums.md");
    assert!(!shows(&mut w.rt, "Not ready until October."));
    act(&mut w, "file-n3-4");
    act(&mut w, "turn-file-changes");
    assert!(shows(&mut w.rt, "Not ready until October."));
}

/// The keys of the changes pane's file rows, in order.
fn collect(node: &Value, out: &mut Vec<String>) {
    if let Some(key) = node["key"].as_str()
        && key.starts_with("file-notes/")
    {
        out.push(key.to_owned());
    }
    for child in node["children"].as_array().into_iter().flatten() {
        collect(child, out);
    }
}

fn bounds(w: &mut World, key: &str) -> (f32, f32) {
    let tree = w.rt.tree();
    let node = find(&tree, &|n| n["key"] == key).unwrap_or_else(|| panic!("no {key}"));
    let at = bounds_of(node);
    (at.x, at.y)
}

#[test]
fn the_pressed_chip_stays_under_the_pointer_and_a_second_press_closes_its_actions() {
    let mut w = world((1180.0, 900.0), false);
    let keys = [0, 1, 2, 3, 4].map(|at| format!("file-n3-{at}"));
    let before = keys.clone().map(|key| bounds(&mut w, &key));
    act(&mut w, "file-n3-1");
    assert!(has_key(&mut w.rt, "turn-file-open"));
    assert_eq!(keys.clone().map(|key| bounds(&mut w, &key)), before);
    act(&mut w, "file-n3-1");
    assert!(!has_key(&mut w.rt, "turn-file-copy"));
}

#[test]
fn a_chip_keeps_the_newest_answer_once_its_actions_are_closed() {
    let mut w = world((1180.0, 900.0), false);
    // Listed as gone, found again.
    act(&mut w, "file-n3-3");
    act(&mut w, "file-n3-3");
    assert_eq!(chip(&mut w, 3), "old.pdf, PDF");
    // Listed as there, found gone.
    w.service
        .refuse("turn_file", "refused", "It was moved or removed.");
    act(&mut w, "file-n3-0");
    act(&mut w, "file-n3-0");
    assert_eq!(chip(&mut w, 0), "index.md, Text · unavailable");
}

#[test]
fn an_open_that_macos_could_not_do_is_said_and_the_chip_stays_usable() {
    let mut w = world((1180.0, 900.0), false);
    act(&mut w, "file-n3-0");
    w.service
        .refuse("turn_file", "open_failed", "macOS could not open it.");
    act(&mut w, "turn-file-open");
    assert!(shows(&mut w.rt, "macOS could not open it."));
    assert_eq!(chip(&mut w, 0), "index.md, Text · 214 B");
    assert!(has_key(&mut w.rt, "turn-file-open"));
}

#[test]
fn a_file_outside_the_bots_folder_offers_no_changes() {
    let mut w = world((1180.0, 900.0), false);
    act(&mut w, "file-n3-1");
    assert!(has_key(&mut w.rt, "turn-file-copy"));
    assert!(!has_key(&mut w.rt, "turn-file-changes"));
}

/// How often the files of the turn `nonce` were asked for.
fn asked(w: &World, nonce: &str) -> usize {
    let asked = w.service.requests();
    asked
        .iter()
        .filter(|r| r["type"] == "turn_files" && r["turnId"] == nonce)
        .count()
}

fn idle(w: &mut World) {
    settle(&mut w.rt, |a| a.state.idle());
    rest(&mut w.rt);
}

#[test]
fn an_undo_asks_for_the_turns_files_again() {
    let mut w = world((1180.0, 900.0), false);
    assert_eq!(asked(&w, "n3"), 1);
    w.service
        .answer("turn_files", json!({"more": false, "files": []}));
    w.service.say("b1", json!({"type": "undone", "undo": "k7"}));
    settle(&mut w.rt, |a| {
        a.shown.iter().any(|s| {
            matches!(s, native::chat::Shown::Run { parts, .. }
                if parts.iter().any(|p| matches!(p, native::chat::Part::Tool(c) if c.undone)))
        }) && a.state.idle()
    });
    rest(&mut w.rt);
    assert_eq!(asked(&w, "n3"), 2);
    assert!(!has_key(&mut w.rt, "file-n3-0"));
}

#[test]
fn another_conversation_closes_the_actions_of_a_chip() {
    let mut w = world((1180.0, 900.0), false);
    act(&mut w, "file-n3-0");
    assert!(has_key(&mut w.rt, "turn-file-copy"));
    act(&mut w, "bot-b2");
    act(&mut w, "bot-b1");
    assert!(has_key(&mut w.rt, "file-n3-0"));
    assert!(!has_key(&mut w.rt, "turn-file-copy"));
}

#[test]
fn a_running_turn_has_no_chips_until_it_ends() {
    let mut w = world((1180.0, 900.0), false);
    for entry in [
        json!({"type": "prompt", "nonce": "n9", "text": "Once more."}),
        json!({"type": "turn_start", "nonce": "n9"}),
        json!({"type": "tool_start", "call": "t9", "tool": "write",
            "args": {"path": "notes/more.md", "content": "more"}}),
        json!({"type": "tool_end", "call": "t9", "output": "wrote notes/more.md", "isError": false}),
    ] {
        w.service.say("b1", entry);
    }
    settle(&mut w.rt, |a| a.working() && a.state.idle());
    rest(&mut w.rt);
    assert_eq!(asked(&w, "n9"), 0);
    w.service
        .say("b1", json!({"type": "turn_end", "reason": "done"}));
    settle(&mut w.rt, |a| !a.working() && a.state.idle());
    rest(&mut w.rt);
    assert_eq!(asked(&w, "n9"), 1);
}

#[test]
fn only_the_newest_thirty_turns_are_asked_about_and_a_longer_list_says_so() {
    let mut data = Data::sample();
    let rows = data.transcripts.get_mut("b1").expect("b1 has a transcript");
    for n in 0..31 {
        let nonce = format!("n-cap-{n}");
        for entry in [
            json!({"type": "prompt", "nonce": nonce, "text": "Again."}),
            json!({"type": "turn_start", "nonce": nonce}),
            json!({"type": "tool_start", "call": format!("cap{n}"), "tool": "write",
                "args": {"path": "notes/more.md", "content": "more"}}),
            json!({"type": "tool_end", "call": format!("cap{n}"), "output": "wrote notes/more.md",
                "isError": false}),
            json!({"type": "turn_end", "reason": "done"}),
        ] {
            let seq = rows.len() as i64 + 1;
            let at = rows.last().map_or(0, |r| r["at"].as_i64().unwrap_or(0)) + 1_000;
            rows.push(json!({"seq": seq, "at": at, "entry": entry}));
        }
    }
    let mut w = world_of(data, (1180.0, 900.0), false);
    w.service
        .wait_request(|r| r["type"] == "turn_files" && r["turnId"] == "n-cap-30");
    idle(&mut w);
    let all = w.service.requests();
    let mut turns: Vec<&str> = all
        .iter()
        .filter(|r| r["type"] == "turn_files")
        .filter_map(|r| r["turnId"].as_str())
        .collect();
    turns.sort_unstable();
    turns.dedup();
    assert_eq!(turns.len(), 30, "{turns:?}");
    assert!(!turns.contains(&"n-cap-0"), "{turns:?}");
    assert!(shows(&mut w.rt, "More files changed than are listed here."));
}

/// Pictures for a person to look at, written only when `BATE_PICS` names a folder.
#[test]
fn pictures() {
    let Some(folder) = std::env::var_os("BATE_PICS") else {
        return;
    };
    let folder = std::path::PathBuf::from(folder);
    std::fs::create_dir_all(&folder).unwrap();
    for width in [620.0, 840.0, 1280.0] {
        for dark in [false, true] {
            let mut w = world((width, 860.0), dark);
            let theme = if dark { "dark" } else { "light" };
            let shoot = |w: &mut World, name: &str| {
                rest(&mut w.rt);
                let image = w.rt.snapshot().unwrap();
                std::fs::write(
                    folder.join(format!("{name}-{width}-{theme}.png")),
                    weft_gfx::encode_png(&image),
                )
                .unwrap();
            };
            shoot(&mut w, "chips");
            act(&mut w, "file-n3-1");
            shoot(&mut w, "pressed");
            act(&mut w, "file-n3-2");
            shoot(&mut w, "script");
            w.service
                .refuse("turn_file", "refused", "It was moved or removed.");
            act(&mut w, "file-n3-0");
            shoot(&mut w, "refused");
            w.service.answer(
                "turn_file",
                json!({"path": format!("{DIR}/notes/plums.md"), "opens": true}),
            );
            act(&mut w, "file-n3-0");
            act(&mut w, "file-n3-4");
            shoot(&mut w, "plums");
            w.rt.update(|app: &mut App, _| app.dropping = true);
            shoot(&mut w, "drop");
        }
    }
}
