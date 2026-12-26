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
use serde_json::{Value, json};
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
fn the_palette_opens_on_the_commands_and_closes_on_escape() {
    let mut w = world();
    open_palette(&mut w);
    let panel = node_of(&mut w.rt, palette::PANEL).expect("the panel");
    assert_eq!(panel["role"], "dialog");
    assert_eq!(panel["label"], "Command palette");
    let input = node_of(&mut w.rt, palette::INPUT).expect("the search box");
    assert_eq!(input["label"], "Search commands, bots and conversations");
    assert_eq!(input["placeholder"], "Find a command, bot or conversation");
    assert!(input["focused"] == true, "the box has the focus");
    let list = node_of(&mut w.rt, palette::LIST).expect("the list");
    assert_eq!(list["role"], "listbox");
    assert_eq!(list["label"], "Results");
    assert_eq!(groups(&mut w), ["Commands"]);
    assert_eq!(
        names(&mut w),
        [
            "New bot",
            "New project",
            "New window",
            "Pause all bots",
            "Resume all bots"
        ]
    );
    key(&mut w, "Escape");
    assert!(!has_key(&mut w.rt, palette::PANEL), "Escape closes it");
    assert_eq!(screen(&w), Screen::Today);
}

#[test]
fn a_press_on_the_scrim_closes_the_palette() {
    let mut w = world();
    open_palette(&mut w);
    let scrim = by_key(&mut w.rt, palette::SCRIM);
    w.rt.pointer_down(scrim.x + 4.0, scrim.y + scrim.h - 4.0);
    w.rt.pointer_up(scrim.x + 4.0, scrim.y + scrim.h - 4.0);
    native::window::rest(&mut w.rt);
    assert!(!has_key(&mut w.rt, palette::PANEL));
}

#[test]
fn nothing_else_runs_behind_the_palette() {
    let mut w = world();
    open_palette(&mut w);
    chord(&mut w, KeyEvent::new("n").cmd());
    assert_eq!(screen(&w), Screen::Today, "⌘N waits");
    chord(&mut w, KeyEvent::new(",").cmd());
    assert_eq!(screen(&w), Screen::Today, "⌘, waits");
    assert!(has_key(&mut w.rt, palette::PANEL));
}

#[test]
fn typing_lists_what_matches_in_groups_and_enter_runs_the_first() {
    let mut w = world();
    open_palette(&mut w);
    type_into(&mut w, palette::INPUT, "maple");
    assert_eq!(groups(&mut w), ["Bots"]);
    assert_eq!(names(&mut w), ["Maple"]);
    assert!(lines(&mut w)[0].chosen, "the first line is chosen");
    key(&mut w, "Enter");
    assert!(!has_key(&mut w.rt, palette::PANEL), "the palette closes");
    quiet(&mut w);
    assert_eq!(open_bot(&w).as_deref(), Some("b1"));
    assert_eq!(screen(&w), Screen::Chat);
}

#[test]
fn the_arrows_choose_and_stop_at_the_ends() {
    let mut w = world();
    open_palette(&mut w);
    type_into(&mut w, palette::INPUT, "new");
    assert_eq!(names(&mut w), ["New bot", "New project", "New window"]);
    key(&mut w, "ArrowDown");
    key(&mut w, "ArrowDown");
    key(&mut w, "ArrowDown");
    let chosen: Vec<bool> = lines(&mut w).iter().map(|l| l.chosen).collect();
    assert_eq!(chosen, [false, false, true], "the last stays chosen");
    key(&mut w, "ArrowUp");
    key(&mut w, "ArrowUp");
    key(&mut w, "ArrowUp");
    let chosen: Vec<bool> = lines(&mut w).iter().map(|l| l.chosen).collect();
    assert_eq!(chosen, [true, false, false]);
    key(&mut w, "ArrowDown");
    key(&mut w, "ArrowDown");
    key(&mut w, "Enter");
    assert_eq!(
        w.rt.state().palette.open_windows().count(),
        1,
        "Enter runs the chosen line: New window"
    );
}

#[test]
fn a_press_on_a_line_runs_it_and_the_pointer_chooses() {
    let mut w = world();
    open_palette(&mut w);
    type_into(&mut w, palette::INPUT, "activity");
    let at = by_key(&mut w.rt, "palette-0");
    w.rt.pointer_move(at.x + 20.0, at.y + at.h / 2.0);
    native::window::rest(&mut w.rt);
    assert!(lines(&mut w)[0].chosen);
    press(&mut w, "palette-0");
    assert_eq!(screen(&w), Screen::Activity);
    assert!(!has_key(&mut w.rt, palette::PANEL));
}

#[test]
fn the_keys_of_the_commands_are_shown_at_the_end_of_the_line() {
    let mut w = world();
    open_palette(&mut w);
    let at = by_text_under(&mut w.rt, "palette-0", "⌘N");
    let line = by_key(&mut w.rt, "palette-0");
    assert!(at.x + at.w <= line.x + line.w, "inside the line");
    assert!(at.x > line.x + line.w / 2.0, "at its end");
    let shown = texts(&mut w.rt);
    assert!(shown.iter().any(|t| t == "⌘N"));
    assert!(shown.iter().any(|t| t == "⇧⌘N"));
}

#[test]
fn a_command_that_needs_a_bot_is_listed_only_with_one_open() {
    let mut w = world();
    open_palette(&mut w);
    assert!(!names(&mut w).contains(&"Find in chat".to_owned()));
    key(&mut w, "Escape");
    let mut w = opened("b1");
    open_palette(&mut w);
    assert_eq!(names(&mut w)[0], "Find in chat");
    type_into(&mut w, palette::INPUT, "rout");
    assert_eq!(groups(&mut w), ["In Maple"]);
    press(&mut w, "palette-0");
    quiet(&mut w);
    assert_eq!(screen(&w), Screen::Routines);
}

#[test]
fn find_in_chat_opens_the_find_bar_of_the_open_bot() {
    let mut w = opened("b1");
    pick(&mut w, "find", "Find in chat");
    assert_eq!(screen(&w), Screen::Chat);
    assert!(w.rt.state().talk.find.open, "the find bar is open");
}

#[test]
fn the_search_asks_for_conversations_from_two_characters_and_lists_the_hits() {
    let mut w = world();
    open_palette(&mut w);
    let before = w.service.requests().len();
    type_into(&mut w, palette::INPUT, "t");
    assert!(
        requests_since(&w.service, "search", before).is_empty(),
        "one character asks nothing"
    );
    type_into(&mut w, palette::INPUT, "idy up");
    quiet(&mut w);
    let asked = sent(&w, |r| r["type"] == "search");
    assert_eq!(asked["text"], "tidy up");
    assert_eq!(asked["limit"], 20);
    assert!(asked.get("bot").is_none(), "every bot's conversations");
    assert_eq!(groups(&mut w), ["In conversations"]);
    let hit = lines(&mut w).remove(0);
    assert!(
        hit.name.contains("tidy up the notes about the orchard"),
        "{}",
        hit.name
    );
    assert!(
        texts(&mut w.rt)
            .iter()
            .any(|t| t.starts_with("Maple, ") && t.ends_with(", you")),
        "who said it, and when"
    );
}

#[test]
fn a_hit_opens_its_conversation_at_the_words() {
    let mut w = world();
    open_palette(&mut w);
    type_into(&mut w, palette::INPUT, "tidy up");
    quiet(&mut w);
    press(&mut w, "palette-0");
    settle(&mut w.rt, |a| a.state.loaded && a.state.idle());
    assert_eq!(open_bot(&w).as_deref(), Some("b1"));
    assert_eq!(
        w.rt.state()
            .state
            .open
            .as_ref()
            .and_then(|o| o.conversation.clone())
            .as_deref(),
        Some("c-b1")
    );
    assert!(!has_key(&mut w.rt, palette::PANEL));
}

#[test]
fn a_hit_is_not_remembered_for_the_next_time() {
    let scratch = Scratch::new("hit");
    let file = scratch.0.join("recent.json");
    let mut w = world();
    let at = file.clone();
    w.rt.update(move |app, _| app.palette.keep_in(at));
    open_palette(&mut w);
    type_into(&mut w, palette::INPUT, "tidy up");
    quiet(&mut w);
    press(&mut w, "palette-0");
    assert!(!file.exists(), "nothing was kept");
}

#[test]
fn while_the_conversations_are_searched_a_line_says_so() {
    let mut w = world();
    let (release, wait) = std::sync::mpsc::channel::<()>();
    let wait = std::sync::Mutex::new(wait);
    w.service.answer_with("search", move |_, _| {
        // The reply comes when the test lets it.
        let _ = wait.lock().expect("lock").recv();
        json!({"hits": []})
    });
    open_palette(&mut w);
    type_into(&mut w, palette::INPUT, "orchard");
    assert!(has_key(&mut w.rt, palette::SEARCHING));
    assert!(
        texts(&mut w.rt)
            .iter()
            .any(|t| t == "Searching conversations…"),
        "the line is there while the service has not answered"
    );
    release.send(()).expect("sent");
    quiet(&mut w);
    assert!(!has_key(&mut w.rt, palette::SEARCHING));
}

#[test]
fn a_search_that_failed_says_why() {
    let mut w = world();
    w.service
        .refuse("search", "bad_request", "the index is being rebuilt");
    open_palette(&mut w);
    type_into(&mut w, palette::INPUT, "orchard");
    quiet(&mut w);
    assert!(has_key(&mut w.rt, palette::FAILED));
    assert!(
        texts(&mut w.rt)
            .iter()
            .any(|t| t == "Search failed: the index is being rebuilt")
    );
    // The lines the window has itself are still there to be chosen.
    assert_eq!(names(&mut w), ["Orchard"]);
}

#[test]
fn the_pause_before_a_search_is_the_pages_200_ms() {
    assert_eq!(palette::TYPING_PAUSE, std::time::Duration::from_millis(200));
    let mut w = world();
    assert_eq!(
        w.rt.state().palette.pause(),
        palette::TYPING_PAUSE,
        "the window waits as long as the page"
    );
    open_palette(&mut w);
    // A word typed in several strokes is one search, asked for when typing pauses.
    for stroke in ["t", "i", "d", "y", " ", "u", "p"] {
        type_into(&mut w, palette::INPUT, stroke);
    }
    quiet(&mut w);
    let asked = requests_of(&w.service, "search");
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!(asked[0]["text"], "tidy up");
}

#[test]
fn while_typing_has_not_paused_the_line_says_the_conversations_are_searched_and_nothing_is_asked() {
    let mut w = world();
    w.rt.update(|app, _| app.palette.set_pause(std::time::Duration::from_secs(3600)));
    open_palette(&mut w);
    type_into(&mut w, palette::INPUT, "orchard");
    assert!(has_key(&mut w.rt, palette::SEARCHING));
    assert!(requests_of(&w.service, "search").is_empty(), "nothing yet");
    let round = w.rt.state().palette.round();
    // A pause that ends for words that were typed over is no search.
    type_into(&mut w, palette::INPUT, "s");
    w.rt.update(move |app, _| palette::pause_over(app, round));
    assert!(requests_of(&w.service, "search").is_empty());
    // The latest one is.
    let round = w.rt.state().palette.round();
    w.rt.update(move |app, _| palette::pause_over(app, round));
    quiet(&mut w);
    let asked = requests_of(&w.service, "search");
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0]["text"], "orchards");
    assert!(!has_key(&mut w.rt, palette::SEARCHING));
}

#[test]
fn clearing_or_closing_ends_a_pause_that_was_going() {
    let mut w = world();
    w.rt.update(|app, _| app.palette.set_pause(std::time::Duration::from_secs(3600)));
    open_palette(&mut w);
    type_into(&mut w, palette::INPUT, "orchard");
    let round = w.rt.state().palette.round();
    w.rt.update(|app, _| palette::typed(app, ""));
    native::window::rest(&mut w.rt);
    assert!(
        !has_key(&mut w.rt, palette::SEARCHING),
        "nothing is searched for"
    );
    w.rt.update(move |app, _| palette::pause_over(app, round));
    assert!(requests_of(&w.service, "search").is_empty());

    type_into(&mut w, palette::INPUT, "orchard");
    let round = w.rt.state().palette.round();
    key(&mut w, "Escape");
    assert!(!has_key(&mut w.rt, palette::PANEL));
    w.rt.update(move |app, _| palette::pause_over(app, round));
    quiet(&mut w);
    assert!(requests_of(&w.service, "search").is_empty());
}

#[test]
fn a_late_reply_to_an_older_search_is_dropped() {
    let mut w = world();
    w.rt.update(|app, _| app.palette.set_pause(std::time::Duration::from_secs(3600)));
    open_palette(&mut w);
    type_into(&mut w, palette::INPUT, "tidy");
    let round = w.rt.state().palette.round();
    w.rt.update(move |app, _| palette::pause_over(app, round));
    // The first search is asked, and is typed over before its reply is taken in.
    settle(&mut w.rt, |_| !requests_of(&w.service, "search").is_empty());
    type_into(&mut w, palette::INPUT, " up");
    let round = w.rt.state().palette.round();
    w.rt.update(move |app, _| palette::pause_over(app, round));
    quiet(&mut w);
    assert_eq!(requests_of(&w.service, "search").len(), 2);
    let last = requests_of(&w.service, "search").pop().expect("a search");
    assert_eq!(last["text"], "tidy up");
    assert_eq!(groups(&mut w), ["In conversations"]);
}

#[test]
fn nothing_that_matches_says_so_and_a_button_clears_the_search() {
    let mut w = world();
    open_palette(&mut w);
    type_into(&mut w, palette::INPUT, "zzzz");
    quiet(&mut w);
    assert!(
        texts(&mut w.rt)
            .iter()
            .any(|t| t == "Nothing matches “zzzz”.")
    );
    assert!(names(&mut w).is_empty());
    press(&mut w, palette::CLEAR);
    assert!(
        !texts(&mut w.rt)
            .iter()
            .any(|t| t.starts_with("Nothing matches"))
    );
    assert_eq!(w.rt.state().palette.query, "");
    assert_eq!(names(&mut w)[0], "New bot");
    let input = node_of(&mut w.rt, palette::INPUT).expect("the box");
    assert!(input["focused"] == true, "the box has the focus again");
}

#[test]
fn the_lines_picked_last_come_first_and_are_kept_in_a_file() {
    let scratch = Scratch::new("recent");
    let file = scratch.0.join("palette").join("recent.json");
    let mut w = world();
    let at = file.clone();
    w.rt.update(move |app, _| app.palette.keep_in(at));
    pick(&mut w, "activity", "Activity");
    assert_eq!(screen(&w), Screen::Activity);
    pick(&mut w, "maple", "Maple");
    quiet(&mut w);
    open_palette(&mut w);
    assert_eq!(groups(&mut w), ["Recent"]);
    assert_eq!(names(&mut w), ["Maple", "Activity"], "the newest first");
    assert!(file.exists(), "kept for the next time");
    key(&mut w, "Escape");
    // Another window (or the next start) reads them from the file.
    let mut page = native::palette::Page::default();
    page.keep_in(file);
    assert_eq!(page.recent().len(), 2);
    assert!(page.recent()[0].contains("Maple"));
}

#[test]
fn only_five_lines_are_remembered() {
    let mut w = world();
    for name in ["Maple", "Quill", "Bram", "Moss", "Wren", "Sedge"] {
        pick(&mut w, name, name);
        quiet(&mut w);
    }
    open_palette(&mut w);
    assert_eq!(names(&mut w), ["Sedge", "Wren", "Moss", "Bram", "Quill"]);
}

#[test]
fn a_project_opens_on_its_room_and_a_page_of_the_project_is_listed_in_it() {
    let mut w = world();
    pick(&mut w, "orchard", "Orchard");
    quiet(&mut w);
    assert_eq!(screen(&w), Screen::Room);
    open_palette(&mut w);
    type_into(&mut w, palette::INPUT, "surfaces");
    assert_eq!(groups(&mut w), ["In Orchard"]);
}

#[test]
fn pause_all_and_resume_all_send_set_paused_for_no_bot_in_particular() {
    let mut w = world();
    pick(&mut w, "pause", "Pause all bots");
    quiet(&mut w);
    let asked = requests_of(&w.service, "set_paused");
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0]["paused"], true);
    assert!(asked[0].get("bot").is_none());
    assert!(
        w.rt.state().state.bots.iter().all(|b| b.paused),
        "every bot is paused now"
    );
    open_palette(&mut w);
    type_into(&mut w, palette::INPUT, "resume");
    assert_eq!(
        names(&mut w),
        ["Resume all bots"],
        "no bot is left to pause"
    );
    press(&mut w, "palette-0");
    quiet(&mut w);
    let asked = requests_of(&w.service, "set_paused");
    assert_eq!(asked[1]["paused"], false);
    assert!(w.rt.state().state.bots.iter().all(|b| !b.paused));
}

#[test]
fn a_refused_pause_is_the_red_banners() {
    let mut w = world();
    w.service
        .refuse("set_paused", "denied", "the service will not pause now");
    pick(&mut w, "pause", "Pause all bots");
    quiet(&mut w);
    assert_eq!(
        w.rt.state().state.error.as_deref(),
        Some("the service will not pause now")
    );
}

#[test]
fn the_commands_go_where_their_names_say() {
    let mut w = world();
    pick(&mut w, "settings", "App settings");
    quiet(&mut w);
    assert_eq!(screen(&w), Screen::Settings);
    pick(&mut w, "devices", "Devices");
    quiet(&mut w);
    assert_eq!(screen(&w), Screen::Settings);
    pick(&mut w, "skills", "Add-ons: Skills");
    quiet(&mut w);
    assert_eq!(screen(&w), Screen::Addons);
    assert_eq!(w.rt.state().addons.tab, native::addons::Tab::Skills);
    pick(&mut w, "new bot", "New bot");
    assert_eq!(screen(&w), Screen::NewBot);
    pick(&mut w, "new project", "New project");
    assert_eq!(screen(&w), Screen::Projects);
    assert!(has_key(&mut w.rt, native::projects::DIALOG));
}

#[test]
fn new_window_in_the_palette_opens_another_window() {
    let mut w = world();
    pick(&mut w, "window", "New window");
    assert_eq!(w.rt.state().palette.open_windows().count(), 1);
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

fn focused_key(w: &mut World) -> Option<String> {
    w.rt.focused().map(|k| k.as_str().to_owned())
}

#[test]
fn the_page_for_a_new_bot_has_the_name_box_ready_and_says_what_it_offers() {
    let mut w = on_new_bot();
    assert_eq!(focused_key(&mut w).as_deref(), Some(newbot::NAME));
    let shown = texts(&mut w.rt);
    for words in [
        "New bot",
        "Start from a card",
        "Or write your own",
        "Or import a bot from a file",
        "A file made by Export bot, in a bot's settings.",
        "Researcher",
        "Finds things out and reports what it found, with where each fact came from.",
        "Organiser",
    ] {
        assert!(shown.iter().any(|t| t == words), "{words} is shown");
    }
    let name = node_of(&mut w.rt, newbot::NAME).expect("the name box");
    assert_eq!(name["label"], "Name");
    let purpose = node_of(&mut w.rt, newbot::PURPOSE).expect("the purpose box");
    assert_eq!(
        purpose["placeholder"],
        "What this bot is for and how it should answer"
    );
    let create = node_of(&mut w.rt, "newbot-create").expect("Create");
    assert!(create["disabled"] == true, "Create waits for a name");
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
fn a_purpose_and_an_icon_chosen_by_hand_are_sent_with_the_new_bot() {
    let mut w = on_new_bot();
    type_into(&mut w, newbot::NAME, "Pip");
    type_into(&mut w, newbot::PURPOSE, "Keeps the garden diary");
    press(&mut w, "newbot-icon-pen");
    press(&mut w, "newbot-create");
    settle(&mut w.rt, |a| a.state.idle() && a.screen == Screen::Chat);
    let set = requests_of(&w.service, "set_bot");
    assert_eq!(set[0]["instructions"], "Keeps the garden diary");
    assert_eq!(set[0]["avatar"], "pen");
}

#[test]
fn a_refused_name_is_said_by_the_button_and_nothing_opens() {
    let mut w = on_new_bot();
    w.service
        .refuse("create_bot", "taken", "a bot with that name exists");
    type_into(&mut w, newbot::NAME, "Maple");
    press(&mut w, "newbot-create");
    quiet(&mut w);
    assert!(
        texts(&mut w.rt)
            .iter()
            .any(|t| t == "a bot with that name exists")
    );
    assert!(has_key(&mut w.rt, "newbot-error"));
    assert_eq!(w.rt.state().state.error, None, "not the banner's");
    assert_eq!(screen(&w), Screen::NewBot);
    assert_eq!(open_bot(&w), None);
}

#[test]
fn a_purpose_that_could_not_be_saved_is_the_banners_and_the_bot_opens_all_the_same() {
    let mut w = on_new_bot();
    w.service
        .refuse("set_bot", "denied", "the purpose was too long");
    type_into(&mut w, newbot::NAME, "Pip");
    type_into(&mut w, newbot::PURPOSE, "Keeps the garden diary");
    press(&mut w, "newbot-create");
    settle(&mut w.rt, |a| a.state.idle() && a.screen == Screen::Chat);
    assert_eq!(
        w.rt.state().state.error.as_deref(),
        Some("the purpose was too long")
    );
    assert!(open_bot(&w).is_some());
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

#[test]
fn a_file_that_cannot_be_read_is_said_by_the_button() {
    let mut w = on_new_bot();
    w.service
        .refuse("preview_bot_file", "bad_file", "this is not a bot file");
    press(&mut w, "newbot-choose");
    assert!(w.rt.answer_panel(vec!["/tmp/other.txt".into()]));
    quiet(&mut w);
    assert!(
        texts(&mut w.rt)
            .iter()
            .any(|t| t == "this is not a bot file")
    );
    assert!(!has_key(&mut w.rt, "newbot-import-panel"));
}

#[test]
fn leaving_the_page_forgets_what_was_typed() {
    let mut w = on_new_bot();
    type_into(&mut w, newbot::NAME, "Pip");
    press(&mut w, "activity");
    chord(&mut w, KeyEvent::new("n").cmd());
    assert_eq!(node_of(&mut w.rt, newbot::NAME).expect("box")["value"], "");
}

// ---- Another window ----

#[test]
fn shift_command_n_opens_another_window_with_its_own_connection() {
    let mut w = opened("b1");
    chord(&mut w, KeyEvent::new("n").cmd().shift());
    assert_eq!(w.rt.state().palette.windows.len(), 1, "a window was opened");
    let second = &w.rt.state().palette.windows[0];
    assert!(second.is_open());
    {
        let mut rt = second.runtime();
        settle(&mut rt, |a| {
            a.connected() && !a.state.bots.is_empty() && a.state.attention.is_some()
        });
        rt.finish_rows();
        assert_eq!(rt.state().state.open, None, "nothing is open in it");
        assert_eq!(rt.state().screen, Screen::Today);
        assert!(rt.press_key("bot-b2"), "its sidebar lists the bots");
    }
    settle(&mut second.runtime(), |a| a.state.loaded && a.state.idle());
    assert_eq!(
        open_bot(&w).as_deref(),
        Some("b1"),
        "the first window keeps its bot"
    );
    assert_eq!(
        second
            .runtime()
            .state()
            .state
            .open
            .as_ref()
            .map(|o| o.bot.clone())
            .as_deref(),
        Some("b2")
    );
    // A second chord opens a third.
    chord(&mut w, KeyEvent::new("n").cmd().shift());
    assert_eq!(w.rt.state().palette.windows.len(), 2);
}

// ---- The sidebar ----

#[test]
fn the_plus_beside_bots_opens_the_page_for_a_new_bot() {
    let mut w = world();
    let node = node_of(&mut w.rt, "new-bot").expect("the button");
    assert_eq!(node["label"], "New bot");
    press(&mut w, "new-bot");
    assert_eq!(screen(&w), Screen::NewBot);
    assert_eq!(focused_key(&mut w).as_deref(), Some(newbot::NAME));
}

#[test]
fn the_plus_beside_projects_asks_for_a_new_project() {
    let mut w = world();
    let node = node_of(&mut w.rt, "new-project").expect("the button");
    assert_eq!(node["label"], "New project");
    press(&mut w, "new-project");
    assert_eq!(screen(&w), Screen::Projects);
    assert!(
        has_key(&mut w.rt, native::projects::DIALOG),
        "the dialog for a new project is open"
    );
}

/// The row of a bot has its `⋯` while the row has the focus.
fn more_of(w: &mut World, bot: &str) {
    assert!(w.rt.focus(&format!("bot-{bot}")), "the row is there");
    native::window::rest(&mut w.rt);
    assert!(
        has_key(&mut w.rt, &format!("bot-more-{bot}")),
        "the ⋯ shows"
    );
}

#[test]
fn the_menu_of_a_bots_row_pauses_it_and_lets_it_work_again() {
    let mut w = world();
    more_of(&mut w, "b1");
    let more = node_of(&mut w.rt, "bot-more-b1").expect("the ⋯");
    assert_eq!(more["label"], "More actions: Maple");
    press(&mut w, "bot-more-b1");
    let item = node_of(&mut w.rt, "bot-menu-b1:0").expect("the item");
    assert_eq!(item["label"], "Pause");
    press(&mut w, "bot-menu-b1:0");
    quiet(&mut w);
    let asked = requests_of(&w.service, "set_paused");
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0]["bot"], "b1");
    assert_eq!(asked[0]["paused"], true);
    assert!(
        w.rt.state()
            .state
            .bots
            .iter()
            .find(|b| b.id == "b1")
            .expect("Maple")
            .paused
    );
    assert!(!has_key(&mut w.rt, "bot-menu-b1:0"), "the menu closed");
    assert!(texts(&mut w.rt).iter().any(|t| t == "Paused"));
    more_of(&mut w, "b1");
    press(&mut w, "bot-more-b1");
    assert_eq!(
        node_of(&mut w.rt, "bot-menu-b1:0").expect("the item")["label"],
        "Resume"
    );
    press(&mut w, "bot-menu-b1:0");
    quiet(&mut w);
    assert_eq!(requests_of(&w.service, "set_paused")[1]["paused"], false);
}

#[test]
fn a_paused_bot_offers_resume_and_a_refusal_is_the_banners() {
    let mut w = world();
    w.service.refuse("set_paused", "denied", "not now");
    more_of(&mut w, "b4");
    press(&mut w, "bot-more-b4");
    assert_eq!(
        node_of(&mut w.rt, "bot-menu-b4:0").expect("the item")["label"],
        "Resume"
    );
    press(&mut w, "bot-menu-b4:0");
    quiet(&mut w);
    assert_eq!(w.rt.state().state.error.as_deref(), Some("not now"));
}

#[test]
fn escape_closes_the_menu_of_a_row_and_a_second_press_of_the_button_too() {
    let mut w = world();
    more_of(&mut w, "b2");
    press(&mut w, "bot-more-b2");
    assert!(has_key(&mut w.rt, "bot-menu-b2:0"));
    key(&mut w, "Escape");
    assert!(!has_key(&mut w.rt, "bot-menu-b2:0"));
    assert_eq!(w.rt.state().palette.menu, None);
    assert!(requests_of(&w.service, "set_paused").is_empty());
}

fn order_of(w: &World) -> Vec<String> {
    w.rt.state()
        .state
        .bots
        .iter()
        .map(|b| b.id.clone())
        .collect()
}

#[test]
fn alt_arrows_move_a_bot_among_the_bots_shown_with_it() {
    let mut w = world();
    assert_eq!(order_of(&w), ["b1", "b2", "b3", "b4", "b5", "b6"]);
    assert!(w.rt.focus("bot-b2"));
    chord(&mut w, KeyEvent::new("ArrowUp").alt());
    quiet(&mut w);
    let asked = requests_of(&w.service, "order_bots");
    assert_eq!(asked.len(), 1);
    assert_eq!(
        asked[0]["bots"],
        json!(["b2", "b1", "b3", "b4", "b5", "b6"]),
        "the whole list"
    );
    assert_eq!(order_of(&w), ["b2", "b1", "b3", "b4", "b5", "b6"]);
    assert_eq!(
        focused_key(&mut w).as_deref(),
        Some("bot-b2"),
        "it keeps the focus"
    );
    chord(&mut w, KeyEvent::new("ArrowUp").alt());
    assert_eq!(
        requests_of(&w.service, "order_bots").len(),
        1,
        "the first of its project stays"
    );
    chord(&mut w, KeyEvent::new("ArrowDown").alt());
    quiet(&mut w);
    assert_eq!(
        requests_of(&w.service, "order_bots")[1]["bots"],
        json!(["b1", "b2", "b3", "b4", "b5", "b6"])
    );
}

#[test]
fn a_bot_does_not_leave_its_project_by_the_arrows() {
    let mut w = world();
    assert!(w.rt.focus("bot-b3"));
    chord(&mut w, KeyEvent::new("ArrowDown").alt());
    assert!(
        requests_of(&w.service, "order_bots").is_empty(),
        "b4 is in another project"
    );
    assert!(w.rt.focus("bot-b5"));
    chord(&mut w, KeyEvent::new("ArrowDown").alt());
    quiet(&mut w);
    assert_eq!(
        requests_of(&w.service, "order_bots")[0]["bots"],
        json!(["b1", "b2", "b3", "b4", "b6", "b5"])
    );
}

/// Picks the row `from` up and carries it to `dy` of the middle of the row `to` (down is
/// positive), one step short of letting go.
fn carry(w: &mut World, from: &str, to: &str, dy: f32) -> (f32, f32) {
    let start = by_key(&mut w.rt, &format!("bot-{from}"));
    let end = by_key(&mut w.rt, &format!("bot-{to}"));
    let (x, y) = (start.x + 40.0, start.y + start.h / 2.0);
    let at = (end.x + 40.0, end.y + end.h / 2.0 + dy);
    w.rt.pointer_down(x, y);
    w.rt.pointer_move(x, y + 6.0);
    w.rt.pointer_move(at.0, at.1);
    native::window::rest(&mut w.rt);
    at
}

fn let_go(w: &mut World, at: (f32, f32)) {
    w.rt.pointer_up(at.0, at.1);
    native::window::rest(&mut w.rt);
    quiet(w);
}

#[test]
fn a_row_dragged_onto_the_lower_half_of_another_goes_after_it() {
    let mut w = world();
    let at = carry(&mut w, "b1", "b2", 8.0);
    assert!(
        has_key(&mut w.rt, "bot-b2:line"),
        "the line shows where it lands"
    );
    let_go(&mut w, at);
    assert_eq!(
        requests_of(&w.service, "order_bots")[0]["bots"],
        json!(["b2", "b1", "b3", "b4", "b5", "b6"])
    );
    assert_eq!(open_bot(&w), None, "a drag does not open the bot");
}

#[test]
fn a_row_dragged_onto_the_upper_half_of_another_goes_before_it() {
    let mut w = world();
    let at = carry(&mut w, "b1", "b3", -8.0);
    assert!(has_key(&mut w.rt, "bot-b3:line"));
    let_go(&mut w, at);
    assert_eq!(
        requests_of(&w.service, "order_bots")[0]["bots"],
        json!(["b2", "b1", "b3", "b4", "b5", "b6"])
    );
    // And up: a loose bot to the top of the loose ones.
    let mut w = world();
    let at = carry(&mut w, "b6", "b5", -8.0);
    let_go(&mut w, at);
    assert_eq!(
        requests_of(&w.service, "order_bots")[0]["bots"],
        json!(["b1", "b2", "b3", "b4", "b6", "b5"])
    );
}

#[test]
fn a_row_let_go_where_it_was_or_on_another_list_or_after_escape_moves_nothing() {
    // Where it was: the half of itself that does not move it.
    let mut w = world();
    let at = carry(&mut w, "b2", "b2", 8.0);
    assert!(
        !has_key(&mut w.rt, "bot-b2:line"),
        "no line where nothing moves"
    );
    let_go(&mut w, at);
    assert!(requests_of(&w.service, "order_bots").is_empty());

    // On a bot of another project, or of none: each list orders its own.
    let mut w = world();
    let at = carry(&mut w, "b1", "b5", 8.0);
    assert!(!has_key(&mut w.rt, "bot-b5:line"));
    let_go(&mut w, at);
    assert!(requests_of(&w.service, "order_bots").is_empty());

    // Escape puts it back.
    let mut w = world();
    let at = carry(&mut w, "b1", "b3", 8.0);
    assert!(has_key(&mut w.rt, "bot-b3:line"));
    assert!(w.rt.key_down(&KeyEvent::new("Escape")));
    let_go(&mut w, at);
    assert!(requests_of(&w.service, "order_bots").is_empty());
    assert!(!has_key(&mut w.rt, "bot-b3:line"));
}

#[test]
fn alt_home_and_end_send_a_bot_to_the_ends_of_its_list() {
    let mut w = world();
    assert!(w.rt.focus("bot-b1"));
    chord(&mut w, KeyEvent::new("End").alt());
    quiet(&mut w);
    assert_eq!(
        requests_of(&w.service, "order_bots")[0]["bots"],
        json!(["b2", "b3", "b1", "b4", "b5", "b6"]),
        "the end of its project, not of every bot"
    );
    assert!(w.rt.focus("bot-b6"));
    chord(&mut w, KeyEvent::new("Home").alt());
    quiet(&mut w);
    assert_eq!(
        requests_of(&w.service, "order_bots")[1]["bots"],
        json!(["b2", "b3", "b1", "b4", "b6", "b5"])
    );
}

#[test]
fn a_refused_order_is_the_banners() {
    let mut w = world();
    w.service
        .refuse("order_bots", "denied", "the order is kept by someone else");
    assert!(w.rt.focus("bot-b2"));
    chord(&mut w, KeyEvent::new("ArrowUp").alt());
    quiet(&mut w);
    assert_eq!(
        w.rt.state().state.error.as_deref(),
        Some("the order is kept by someone else")
    );
}

#[test]
fn a_click_on_a_bots_row_keeps_the_page_that_is_in_front() {
    let mut w = opened("b1");
    go_page(&mut w, SETTINGS_PAGE);
    assert_eq!(screen(&w), Screen::BotSettings);
    press(&mut w, "bot-b5");
    quiet(&mut w);
    assert_eq!(open_bot(&w).as_deref(), Some("b5"));
    assert_eq!(screen(&w), Screen::BotSettings, "Settings stays in front");
    // So do the keys that go from bot to bot.
    chord(&mut w, KeyEvent::new("]").cmd());
    quiet(&mut w);
    assert_eq!(open_bot(&w).as_deref(), Some("b6"));
    assert_eq!(screen(&w), Screen::BotSettings);
    chord(&mut w, KeyEvent::new("1").cmd());
    quiet(&mut w);
    assert_eq!(open_bot(&w).as_deref(), Some("b1"));
    assert_eq!(screen(&w), Screen::BotSettings);
}

#[test]
fn a_page_that_is_not_a_bots_is_left_for_the_conversation() {
    let mut w = opened("b1");
    press(&mut w, "activity");
    assert_eq!(screen(&w), Screen::Activity);
    press(&mut w, "bot-b2");
    quiet(&mut w);
    assert_eq!(screen(&w), Screen::Chat);
    assert_eq!(open_bot(&w).as_deref(), Some("b2"));
    assert_eq!(focused_key(&mut w).as_deref(), Some(native::app::COMPOSER));
}

#[test]
fn the_palette_switches_browser_profile_when_the_open_bot_reports_one() {
    // Bot without a browser profile: no profile switch commands appear.
    let mut plain = opened("b1");
    open_palette(&mut plain);
    type_into(&mut plain, palette::INPUT, "browser profile");
    assert!(names(&mut plain).is_empty());

    // Bot with a browser profile: quick switch commands appear and emit `set_bot`.
    let mut w = opened("b1");
    w.service
        .change(|d| d.bots[0]["browserProfile"] = json!("work"));
    w.service.send(json!({"type": "bots_changed"}));
    settle(&mut w.rt, |a| {
        a.bot().and_then(|b| b.browser_profile.as_deref()) == Some("work")
    });
    native::window::rest(&mut w.rt);
    open_palette(&mut w);
    type_into(&mut w, palette::INPUT, "browser profile");
    assert_eq!(
        names(&mut w),
        [
            "Switch browser profile: Default",
            "Switch browser profile: Work",
            "Switch browser profile: Personal",
            "Switch browser profile: Dev",
        ]
    );
    let dev = lines(&mut w)
        .into_iter()
        .find(|l| l.name == "Switch browser profile: Dev")
        .expect("Dev profile switch command");
    press(&mut w, &dev.key);
    assert!(!has_key(&mut w.rt, palette::PANEL), "the palette closes");
    let sent = w.service.wait_request(|r| r["type"] == "set_bot");
    assert_eq!(sent["bot"], "b1");
    assert_eq!(sent["browserProfile"], "dev");
}

#[test]
fn clicking_the_header_browser_profile_pill_opens_the_palette_filtered_to_profile_switches() {
    let mut w = opened("b1");
    w.service
        .change(|d| d.bots[0]["browserProfile"] = json!("work"));
    w.service.send(json!({"type": "bots_changed"}));
    settle(&mut w.rt, |a| {
        a.bot().and_then(|b| b.browser_profile.as_deref()) == Some("work")
    });
    native::window::rest(&mut w.rt);

    assert!(has_key(&mut w.rt, "header-browser-profile"));
    press(&mut w, "header-browser-profile");
    assert!(
        has_key(&mut w.rt, palette::PANEL),
        "clicking header-browser-profile opens the command palette"
    );
    assert_eq!(w.rt.state().palette.query, "Switch browser profile");
    assert!(
        !has_key(&mut w.rt, palette::SEARCHING),
        "pre-filtered profile switch opens without launching a conversation search"
    );
    assert_eq!(
        names(&mut w),
        [
            "Switch browser profile: Default",
            "Switch browser profile: Work",
            "Switch browser profile: Personal",
            "Switch browser profile: Dev",
        ]
    );

    let personal = lines(&mut w)
        .into_iter()
        .find(|l| l.name == "Switch browser profile: Personal")
        .expect("Personal profile switch command");
    press(&mut w, &personal.key);
    assert!(!has_key(&mut w.rt, palette::PANEL), "the palette closes");
    let sent = w.service.wait_request(|r| r["type"] == "set_bot");
    assert_eq!(sent["bot"], "b1");
    assert_eq!(sent["browserProfile"], "personal");
}

// ---- Pictures ----

#[test]
fn the_palette_looks_as_its_goldens() {
    run_script("nav/palette", &["--snapshots", "tests/snapshots"]);
}

#[test]
fn the_page_for_a_new_bot_looks_as_its_goldens() {
    run_script("nav/newbot", &["--snapshots", "tests/snapshots"]);
}

#[test]
fn the_sidebar_with_a_row_menu_looks_as_its_goldens() {
    run_script("nav/sidebar", &["--snapshots", "tests/snapshots"]);
}

#[test]
fn the_fill_under_the_pointed_row_goes_from_row_to_row_as_in_its_goldens() {
    run_script("nav/fill", &["--snapshots", "tests/snapshots"]);
}

#[test]
fn the_import_of_a_bot_is_asked_in_the_kit_dialog() {
    let mut w = on_new_bot();
    press(&mut w, "newbot-choose");
    assert!(w.rt.answer_panel(vec!["/tmp/pip.bate-bot".into()]));
    quiet(&mut w);
    assert!(has_key(&mut w.rt, "newbot-import-panel:scrim"));
    assert!(has_key(&mut w.rt, "newbot-import-panel:title"));
}
