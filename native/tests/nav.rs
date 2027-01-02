//! Moving about: the command palette (⌘K), the page for a new bot (⌘N), another window (⇧⌘N), and
//! the sidebar's `+` buttons, row menus, order and page kept in front. Each test drives the window
//! by keys, presses and typing against the made-up service, and asserts what the service was
//! asked and what the window then shows.

#![cfg(feature = "gui")]

mod support;

use native::app::Screen;
use native::newbot;
use native::palette;
use native::window::settle;
use serde_json::Value;
use std::path::PathBuf;
use support::*;
use weft::KeyEvent;

/// A folder of a test's own, gone when the test ends.
struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!("native-nav-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a folder");
        Scratch(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Waits for every request to be answered, then takes the rows in.
fn quiet(w: &mut World) {
    settle(&mut w.rt, |a| a.state.idle() && !a.palette.waiting());
    native::window::rest(&mut w.rt);
}

fn chord(w: &mut World, ev: KeyEvent) {
    assert!(w.rt.key_down(&ev), "the chord is taken");
    native::window::rest(&mut w.rt);
}

fn key(w: &mut World, name: &str) {
    assert!(w.rt.key_down(&KeyEvent::new(name)), "{name} is taken");
    native::window::rest(&mut w.rt);
}

fn open_palette(w: &mut World) {
    chord(w, KeyEvent::new("k").cmd());
    assert!(has_key(&mut w.rt, palette::PANEL), "⌘K opens the palette");
}

fn screen(w: &World) -> Screen {
    w.rt.state().screen
}

fn open_bot(w: &World) -> Option<String> {
    w.rt.state().state.open.as_ref().map(|o| o.bot.clone())
}

/// What a line of the palette is: its key, its name and whether it is the chosen one.
#[derive(Debug, PartialEq, Eq)]
struct Line {
    key: String,
    name: String,
    chosen: bool,
}

fn lines(w: &mut World) -> Vec<Line> {
    fn walk(node: &Value, out: &mut Vec<Line>) {
        if node["role"] == "option"
            && node["key"]
                .as_str()
                .is_some_and(|k| k.starts_with("palette-"))
        {
            out.push(Line {
                key: node["key"].as_str().unwrap_or_default().to_owned(),
                name: node["label"].as_str().unwrap_or_default().to_owned(),
                chosen: node["selected"] == true,
            });
        }
        for child in node["children"].as_array().into_iter().flatten() {
            walk(child, out);
        }
    }
    let mut out = Vec::new();
    walk(&w.rt.tree(), &mut out);
    let at = w.rt.state().palette.at;
    let last = out.len().saturating_sub(1);
    for (i, line) in out.iter_mut().enumerate() {
        line.chosen = i == at.min(last);
    }
    out
}

fn names(w: &mut World) -> Vec<String> {
    lines(w).into_iter().map(|l| l.name).collect()
}

/// The names of the groups of the palette's list, in order.
fn groups(w: &mut World) -> Vec<String> {
    fn walk(node: &Value, out: &mut Vec<String>) {
        let inside = node["key"] == palette::LIST;
        if inside {
            for child in node["children"].as_array().into_iter().flatten() {
                if child["role"] == "group" {
                    out.push(child["label"].as_str().unwrap_or_default().to_owned());
                }
            }
        }
        for child in node["children"].as_array().into_iter().flatten() {
            walk(child, out);
        }
    }
    let mut out = Vec::new();
    walk(&w.rt.tree(), &mut out);
    out
}

/// The palette is opened, `words` typed, and the line called `name` pressed.
fn pick(w: &mut World, words: &str, name: &str) {
    open_palette(w);
    type_into(w, palette::INPUT, words);
    let at = lines(w)
        .into_iter()
        .find(|l| l.name == name)
        .unwrap_or_else(|| panic!("a line called {name}"));
    press(w, &at.key);
}

// ---- The palette ----

#[test]
fn a_search_with_no_connection_says_that_it_failed() {
    let mut w = world();
    lose_connection(&mut w);
    open_palette(&mut w);
    type_into(&mut w, palette::INPUT, "pears");
    settle(&mut w.rt, |a| !a.palette.waiting());
    native::window::rest(&mut w.rt);
    assert!(has_key(&mut w.rt, palette::FAILED));
    assert!(!has_key(&mut w.rt, palette::SEARCHING));
}

#[test]
fn the_lines_picked_last_come_first_and_are_kept_in_a_file() {
    let scratch = Scratch::new("recent");
    let file = scratch.0.join("palette").join("recent.json");
    let mut w = world();
    let at = file.clone();
    w.rt.update(move |app, _| app.palette.keep_in(at));
    pick(&mut w, "today", "Today");
    assert_eq!(screen(&w), Screen::Today);
    pick(&mut w, "maple", "Maple");
    quiet(&mut w);
    open_palette(&mut w);
    assert_eq!(groups(&mut w), ["Recent"]);
    assert_eq!(names(&mut w), ["Maple", "Today"], "the newest first");
    assert!(file.exists(), "kept for the next time");
    key(&mut w, "Escape");
    // Another window (or the next start) reads them from the file.
    let mut page = native::palette::Page::default();
    page.keep_in(file);
    assert_eq!(page.recent().len(), 2);
    assert!(page.recent()[0].contains("Maple"));
}

// ---- A new bot ----

fn on_new_bot() -> World {
    let mut w = world();
    chord(&mut w, KeyEvent::new("n").cmd());
    assert_eq!(
        screen(&w),
        Screen::NewBot,
        "⌘N opens the page for a new bot"
    );
    w
}

#[test]
fn a_card_fills_the_form_and_the_form_makes_the_bot() {
    let mut w = on_new_bot();
    press(&mut w, "newbot-card-researcher");
    let card = node_of(&mut w.rt, "newbot-card-researcher").expect("the card");
    assert!(card["checked"] == true);
    assert_eq!(
        node_of(&mut w.rt, newbot::NAME).expect("box")["value"],
        "Researcher"
    );
    assert_eq!(
        node_of(&mut w.rt, newbot::PURPOSE).expect("box")["value"],
        "Finds things out and reports what it found, with where each fact came from."
    );
    let icon = node_of(&mut w.rt, "newbot-icon-search").expect("the icon");
    assert!(icon["checked"] == true);
    press(&mut w, "newbot-create");
    settle(&mut w.rt, |a| {
        a.state.bots.iter().any(|b| b.name == "Researcher") && a.state.idle()
    });
    native::window::rest(&mut w.rt);
    let made = requests_of(&w.service, "create_bot");
    assert_eq!(made.len(), 1);
    assert_eq!(made[0]["name"], "Researcher");
    let set = requests_of(&w.service, "set_bot");
    assert_eq!(set.len(), 1);
    assert_eq!(
        set[0]["instructions"],
        "Finds things out and reports what it found, with where each fact came from."
    );
    assert_eq!(set[0]["avatar"], "search");
    let id =
        w.rt.state()
            .state
            .bots
            .iter()
            .find(|b| b.name == "Researcher")
            .expect("the bot")
            .id
            .clone();
    assert_eq!(set[0]["bot"], id.as_str());
    assert_eq!(
        open_bot(&w).as_deref(),
        Some(id.as_str()),
        "the new bot opens"
    );
    assert_eq!(screen(&w), Screen::Chat);
}

#[test]
fn a_bot_that_is_being_made_gets_its_purpose_when_the_page_is_left() {
    let mut w = on_new_bot();
    press(&mut w, "newbot-card-researcher");
    w.service.hold("create_bot");
    press(&mut w, "newbot-create");
    sent(&w, |r| r["type"] == "create_bot");
    press(&mut w, "today");
    w.service.release("create_bot");
    quiet(&mut w);
    let set = requests_of(&w.service, "set_bot");
    assert_eq!(set.len(), 1);
    assert_eq!(set[0]["avatar"], "search");
    assert_eq!(
        set[0]["instructions"],
        "Finds things out and reports what it found, with where each fact came from."
    );
    assert_eq!(
        screen(&w),
        Screen::Today,
        "the person is not taken to the bot"
    );
    // The page is ready for another.
    chord(&mut w, KeyEvent::new("n").cmd());
    type_into(&mut w, newbot::NAME, "Pip");
    press(&mut w, "newbot-create");
    quiet(&mut w);
    assert_eq!(requests_of(&w.service, "create_bot").len(), 2);
    assert_eq!(screen(&w), Screen::Chat);
}

#[test]
fn a_name_alone_makes_a_bot_without_a_second_request() {
    let mut w = on_new_bot();
    type_into(&mut w, newbot::NAME, "  Pip  ");
    let create = node_of(&mut w.rt, "newbot-create").expect("Create");
    assert!(create["disabled"] != true);
    key(&mut w, "Enter");
    settle(&mut w.rt, |a| {
        a.state.bots.iter().any(|b| b.name == "Pip") && a.state.idle()
    });
    assert_eq!(
        requests_of(&w.service, "create_bot")[0]["name"],
        "Pip",
        "the name is trimmed"
    );
    assert!(
        requests_of(&w.service, "set_bot").is_empty(),
        "no purpose, no icon"
    );
    assert_eq!(screen(&w), Screen::Chat);
    assert!(open_bot(&w).is_some());
}

#[test]
fn a_bot_whose_page_was_left_gets_its_purpose_and_does_not_open_by_itself() {
    let mut w = on_new_bot();
    type_into(&mut w, newbot::NAME, "Pip");
    type_into(&mut w, newbot::PURPOSE, "Keeps the notes tidy.");
    w.service.hold("create_bot");
    press(&mut w, "newbot-create");
    w.service.wait_request(|r| r["type"] == "create_bot");
    w.rt.update(|app, _| {
        app.go(Screen::Today);
        app.go(Screen::NewBot);
    });
    w.service.release("create_bot");
    settle(&mut w.rt, |a| {
        a.state.bots.iter().any(|b| b.name == "Pip") && a.state.idle()
    });
    let set = requests_of(&w.service, "set_bot");
    assert_eq!(set.len(), 1);
    assert_eq!(set[0]["instructions"], "Keeps the notes tidy.");
    assert_eq!(screen(&w), Screen::NewBot, "the new form stays");
}

#[test]
fn a_bot_file_is_read_and_shown_before_it_is_imported() {
    let mut w = on_new_bot();
    press(&mut w, "newbot-choose");
    let panels = w.rt.pending_panels();
    assert_eq!(panels.len(), 1);
    assert_eq!(panels[0].tag, newbot::IMPORT_PANEL);
    assert!(w.rt.answer_panel(vec!["/tmp/pip.bate-bot".into()]));
    quiet(&mut w);
    let asked = requests_of(&w.service, "preview_bot_file");
    assert_eq!(asked[0]["path"], "/tmp/pip.bate-bot");
    let shown = texts(&mut w.rt);
    assert!(shown.iter().any(|t| t == "Import Pip"));
    assert!(
        shown.iter().any(|t| t
            == "Made as a new bot, with the usual permissions and none of the old bot's answers.")
    );
    assert!(
        shown
            .iter()
            .any(|t| t == "A file you chose on this Mac. Bate cannot tell who made it.")
    );
    assert!(shown.iter().any(|t| t == "Instructions: 120 characters"));
    assert!(
        shown
            .iter()
            .any(|t| t == "Skills: tidy-notes, fetch-page (runs scripts; by Ada, not checked)")
    );
    assert!(
        requests_of(&w.service, "import_bot").is_empty(),
        "nothing is made yet"
    );
    press(&mut w, "newbot-import-go");
    settle(&mut w.rt, |a| a.state.idle() && a.screen == Screen::Chat);
    let import = requests_of(&w.service, "import_bot");
    assert_eq!(import[0]["path"], "/tmp/pip.bate-bot");
    assert_eq!(
        import[0]["sha256"],
        native::nav_fixture::FILE_HASH,
        "the file that was shown"
    );
    assert!(w.rt.state().state.bots.iter().any(|b| b.name == "Pip"));
    assert!(open_bot(&w).is_some());
}

#[test]
fn what_to_look_at_in_a_bot_file_is_shown_before_it_is_imported() {
    let mut w = on_new_bot();
    press(&mut w, "newbot-choose");
    assert!(w.rt.answer_panel(vec!["/tmp/pip-check.bate-bot".into()]));
    quiet(&mut w);
    assert!(has_key(&mut w.rt, "newbot-import-warnings"));
    assert!(shows(&mut w.rt, "Connector `wiki` runs `sh`"));
    assert!(shows(
        &mut w.rt,
        "You keep the notes of the orchard in order."
    ));
    assert!(requests_of(&w.service, "import_bot").is_empty());
}

#[test]
fn cancel_leaves_the_file_unimported() {
    let mut w = on_new_bot();
    press(&mut w, "newbot-choose");
    assert!(w.rt.answer_panel(vec!["/tmp/pip.bate-bot".into()]));
    quiet(&mut w);
    press(&mut w, "newbot-import-cancel");
    assert!(!has_key(&mut w.rt, "newbot-import-panel"));
    assert!(requests_of(&w.service, "import_bot").is_empty());
    assert_eq!(screen(&w), Screen::NewBot);
}

// ---- Another window ----

// ---- The sidebar ----

// ---- Pictures ----
