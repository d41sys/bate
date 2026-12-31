//! The sets of colours of Settings and how much of the window is glass, through the window. Each is
//! the whole program's, so what changes it stands in one test, in a program of its own.

#![cfg(feature = "gui")]

mod support;

use native::app::Screen;
use native::glass::{self, Glass};
use native::palettes::{ALL, chosen};
use native::settings::{self, Look};
use native::tokens::Tokens;
use native::window::rest;
use support::*;
use weft::{KeyEvent, Scheme, SchemeChoice};

fn checked(w: &mut World) -> Vec<usize> {
    let tree = w.rt.tree();
    (0..ALL.len())
        .filter(|at| {
            find(&tree, &|n| n["key"] == format!("settings-set:{at}"))
                .unwrap_or_else(|| panic!("no set {at}"))["checked"]
                == true
        })
        .collect()
}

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

#[test]
fn a_set_of_colours_is_chosen_for_every_window_and_for_the_next_time() {
    let dir = std::env::temp_dir().join(format!("native-colours-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let file = dir.join("look");
    let mut w = world();
    w.rt.update(|app, _| app.settings.keep_in(file.clone()));
    w.rt.update(native::window::new_window);
    press(&mut w, "settings");
    rest(&mut w.rt);
    assert_eq!(ALL[chosen()].id, "zinc", "who chose nothing has the first");
    assert_eq!(checked(&mut w), [0]);

    // A press: this window at once, the other on its next turn.
    let pine = ALL.iter().position(|set| set.id == "pine").expect("Pine");
    press(&mut w, &format!("settings-set:{pine}"));
    assert_eq!(checked(&mut w), [pine]);
    assert!(shows(&mut w.rt, "✓ Saved"));
    let page = Tokens::painted(Scheme::Light, &ALL[pine]).bg_side;
    assert_eq!(Tokens::of(Scheme::Light).bg_side, page);
    press(&mut w, "settings-look:2");
    {
        let mut other = w.rt.state().palette.windows[0].runtime();
        other.frame();
        assert_eq!(other.scheme_choice(), SchemeChoice::Dark);
        assert_eq!(other.state().settings.look, Look::Dark);
        let theme = native::tokens::theme(Scheme::Dark);
        assert_eq!(other.theme().colors.page, theme.colors.page);
    }

    // The arrows go on from the chosen one, and round the ends.
    w.rt.update(move |_, act| act.focus(format!("settings-set:{pine}")));
    rest(&mut w.rt);
    for (key, at) in [
        ("ArrowRight", pine + 1),
        ("End", ALL.len() - 1),
        ("ArrowRight", 0),
        ("ArrowLeft", ALL.len() - 1),
        ("Home", 0),
        ("ArrowDown", 1),
    ] {
        assert!(w.rt.key_down(&KeyEvent::new(key)), "{key}");
        rest(&mut w.rt);
        assert_eq!(checked(&mut w), [at], "{key}");
    }

    // The next time: what was chosen, and a file that says nothing known changes nothing.
    let next = |file: &std::path::Path| settings::Page::default().keep_in(file.to_path_buf());
    native::palettes::choose("slate");
    next(&file);
    assert_eq!(chosen(), 1);
    std::fs::write(dir.join("colours"), "purple").expect("the file");
    next(&file);
    assert_eq!(chosen(), 1);

    // Where nothing can be written the set holds, and is said not to be kept.
    w.rt.update(|app, _| app.settings.keep_in(file.join("inside-a-file")));
    press(&mut w, &format!("settings-set:{pine}"));
    assert_eq!(chosen(), pine);
    assert!(w.rt.state().screen == Screen::Settings);
    assert!(
        find(&w.rt.tree(), &|n| (n["text"].as_str())
            .is_some_and(|s| s.starts_with("It could not be kept")))
        .is_some()
    );
    let _ = std::fs::remove_dir_all(dir);
}
