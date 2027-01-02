//! How large the words of a conversation are, through the window. It is the whole program's, so
//! what changes it stands in one test, in a program of its own.

#![cfg(feature = "gui")]

mod support;

use native::settings;
use native::text_size;
use native::window::rest;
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

#[test]
fn the_size_is_changed_by_its_chords_and_is_the_same_the_next_time() {
    let dir = std::env::temp_dir().join(format!("native-text-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let file = dir.join("look");
    let mut w = opened("b1");
    w.rt.update(|app, _| app.settings.keep_in(file.clone()));
    rest(&mut w.rt);
    chord(&mut w, "+");
    chord(&mut w, "=");
    assert_eq!(text_size::name(text_size::chosen()), "130%");
    chord(&mut w, "+");
    chord(&mut w, "+");
    assert_eq!(text_size::name(text_size::chosen()), "150%", "the last one");
    chord(&mut w, "0");
    for _ in 0..3 {
        chord(&mut w, "-");
    }
    assert_eq!(text_size::name(text_size::chosen()), "85%", "the first one");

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
