//! What an `@` in the message box calls up, through the window against the made-up service.

#![cfg(feature = "gui")]

mod support;

use native::app::COMPOSER;
use native::at_files::{LIST, line_key};
use native::window::{rest, settle};
use support::*;
use weft::KeyEvent;

fn key(w: &mut World, name: &str) {
    w.rt.key_down(&KeyEvent::new(name));
    rest(&mut w.rt);
}

fn list_for(w: &mut World, words: &str) {
    type_into(w, COMPOSER, words);
    settle(&mut w.rt, |a| {
        a.state.pages.get("at:files").is_some() && a.state.idle()
    });
    rest(&mut w.rt);
}

#[test]
fn the_file_chosen_is_named_in_the_message_by_where_it_is() {
    let dir = std::env::temp_dir().join(format!("native-at-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("report.md");
    std::fs::write(&file, "x").unwrap();
    let path = file.to_str().unwrap().to_owned();
    let mut w = opened("b1");
    let found = path.clone();
    w.service.answer_with("find_files", move |_, _| {
        serde_json::json!({"files": [
            {"path": "/gone/old report.md", "name": "old report.md", "folder": "gone", "isDir": false},
            {"path": found, "name": "report.md", "folder": "orchard", "isDir": false}]})
    });
    list_for(&mut w, "Read @rep");
    assert!(has_key(&mut w.rt, LIST));
    press(&mut w, &line_key("/gone/old report.md"));
    assert_eq!(w.rt.state().text, "Read ");
    assert!(!has_key(&mut w.rt, LIST));
    type_into(&mut w, COMPOSER, "@report");
    rest(&mut w.rt);
    key(&mut w, "ArrowDown");
    key(&mut w, "Enter");
    assert!(
        requests_of(&w.service, "prompt").is_empty(),
        "Enter chose a line"
    );

    // One of them is gone: that is said first, and the message then goes without it.
    key(&mut w, "Enter");
    assert!(requests_of(&w.service, "prompt").is_empty());
    assert!(shows(
        &mut w.rt,
        "It is not there any more, and is not sent."
    ));
    key(&mut w, "Enter");
    sent(&w, |r| {
        r["type"] == "prompt" && r["text"] == format!("Read\n\nAttached:\n- {path}")
    });
    std::fs::remove_dir_all(&dir).unwrap();
}
