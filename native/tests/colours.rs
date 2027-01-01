//! The sets of colours of Settings and how much of the window is glass, through the window. Each is
//! the whole program's, so what changes it stands in one test, in a program of its own.

#![cfg(feature = "gui")]

mod support;

use native::glass::{self, Glass};
use native::settings::{self};
use native::window::rest;
use support::*;

#[test]
fn how_much_is_glass_is_chosen_at_once_and_for_the_next_time() {
    let dir = std::env::temp_dir().join(format!("native-glass-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let file = dir.join("look");
    let mut w = world();
    w.rt.update(|app, _| app.settings.keep_in(file.clone()));
    press(&mut w, "settings");
    rest(&mut w.rt);
    assert_eq!(glass::chosen(), Glass::Off, "who chose nothing has none");

    let next = |file: &std::path::Path| settings::Page::default().keep_in(file.to_path_buf());
    for (at, one) in [(2, Glass::Window), (0, Glass::Off), (1, Glass::Sidebar)] {
        press(&mut w, &format!("settings-glass:{at}"));
        assert_eq!(glass::chosen(), one);
        assert!(shows(&mut w.rt, "✓ Saved"));
        glass::choose(Glass::ALL[(at + 1) % 3].name());
        next(&file);
        assert_eq!(glass::chosen(), one, "the next time");
    }

    // A file that says nothing known changes nothing.
    std::fs::write(dir.join("glass"), "fog").expect("the file");
    next(&file);
    assert_eq!(glass::chosen(), Glass::Sidebar);
    glass::choose(Glass::Off.name());
    let _ = std::fs::remove_dir_all(dir);
}
