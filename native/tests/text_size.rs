//! How large the words of a conversation are, through the window. It is the whole program's, so
//! what changes it stands in one test, in a program of its own.

#![cfg(feature = "gui")]

mod support;

use native::app::{COMPOSER, LOG};
use native::settings;
use native::text_size;
use native::window::rest;
use serde_json::Value;
use support::*;
use weft::{KeyEvent, Mods};

fn chord(w: &mut World, key: &str) {
    let mods = Mods {
        cmd: true,
        ..Mods::default()
    };
    assert!(w.rt.key_down(&KeyEvent {
        key: key.to_owned(),
        mods,
    }));
    rest(&mut w.rt);
}

/// Where the text that starts with `words` stands.
fn said(w: &mut World, words: &str) -> Option<Bounds> {
    let starts = |n: &Value| n["text"].as_str().is_some_and(|t| t.starts_with(words));
    find(&w.rt.tree(), &starts).map(bounds_of)
}

#[test]
fn the_words_of_a_chat_grow_with_their_chord_and_are_as_large_the_next_time() {
    let dir = std::env::temp_dir().join(format!("native-text-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let file = dir.join("look");
    let mut w = opened("b1");
    w.rt.update(|app, _| app.settings.keep_in(file.clone()));
    rest(&mut w.rt);
    let size = |w: &mut World, words: &str| said(w, words).unwrap_or_else(|| panic!("{words}")).h;
    const REPLY: &str = "Started the plum note";
    const PERSON: &str = "Yes, please. Start";
    let (reply, person) = (size(&mut w, REPLY), size(&mut w, PERSON));
    let (aside, written) = (size(&mut w, "Search"), by_key(&mut w.rt, COMPOSER).h);

    chord(&mut w, "+");
    chord(&mut w, "=");
    assert_eq!(text_size::name(text_size::chosen()), "130%");
    close(size(&mut w, REPLY), reply * 1.3, "a reply");
    close(size(&mut w, PERSON), person * 1.3, "what the person said");
    assert!(by_key(&mut w.rt, COMPOSER).h > written, "the message box");
    close(size(&mut w, "Search"), aside, "the sidebar");
    // It goes no further than its last step.
    chord(&mut w, "+");
    chord(&mut w, "+");
    assert_eq!(text_size::name(text_size::chosen()), "150%");

    // The message at the top stays where it is, though all that is over it changes its height.
    const READ: &str = "I grouped the notes by tree";
    chord(&mut w, "0");
    assert_eq!(size(&mut w, REPLY), reply);
    let top = by_key(&mut w.rt, LOG).y;
    let at = said(&mut w, READ).expect("the row is built").y;
    w.rt.scroll_by(LOG, 0.0, at - top - 4.0);
    rest(&mut w.rt);
    let before = said(&mut w, READ).expect("it is in view").y;
    assert!(!at_end(&mut w.rt), "there is more under it");
    for key in ["+", "+", "+", "-", "0", "-"] {
        chord(&mut w, key);
        let after = said(&mut w, READ).expect("it is in view").y;
        assert!((after - before).abs() < 12.0, "{key}: {before} and {after}");
    }
    assert_eq!(text_size::name(text_size::chosen()), "85%");

    // The next time, and the same choice in Settings.
    text_size::choose("100%");
    settings::Page::default().keep_in(file.clone());
    assert_eq!(text_size::name(text_size::chosen()), "85%");
    press(&mut w, "settings");
    press(&mut w, "settings-text:4");
    assert_eq!(text_size::name(text_size::chosen()), "150%");
    assert!(shows(&mut w.rt, "✓ Saved"));
    std::fs::write(dir.join("text-size"), "huge").expect("the file");
    settings::Page::default().keep_in(file);
    assert_eq!(text_size::name(text_size::chosen()), "150%", "not a size");
    let _ = std::fs::remove_dir_all(dir);
}
