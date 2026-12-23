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
        {"path": format!("{DIR}/notes/index.md"), "name": "index.md", "kind": "Text", "bytes": 214, "opens": true},
        {"path": format!("{DIR}/harvest-plan.xlsx"), "name": "harvest-plan.xlsx", "kind": "Spreadsheet", "bytes": 12_600, "opens": true},
        {"path": format!("{DIR}/water.sh"), "name": "water.sh", "kind": "Script", "bytes": 88, "opens": false,
            "note": "Opening this kind of file could run it, so it is only shown in Finder."},
        {"path": format!("{DIR}/old.pdf"), "name": "old.pdf", "kind": "PDF", "opens": false,
            "refused": "It was moved or removed."},
        {"path": format!("{DIR}/notes/plums.md"), "name": "plums.md", "kind": "Text", "bytes": 41, "opens": true},
    ]})
}

fn world(size: (f32, f32), dark: bool) -> World {
    let service = Fixture::start(Data::with_changes());
    service.answer("turn_files", listed());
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
fn the_chat_says_which_files_bots_can_read_while_files_are_held_over_it() {
    let mut w = world((1180.0, 760.0), false);
    assert!(!has_key(&mut w.rt, "drop-kinds"));
    w.rt.update(|app, _| app.dropping = true);
    rest(&mut w.rt);
    let said = texts(&mut w.rt)
        .into_iter()
        .find(|t| t.starts_with("Attach files, up to 25 MiB each."))
        .expect("the kinds are said");
    for kind in ["PDF", ".docx", ".xlsx", ".pptx", "PNG"] {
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
            w.rt.update(|app: &mut App, _| app.dropping = true);
            shoot(&mut w, "drop");
        }
    }
}
