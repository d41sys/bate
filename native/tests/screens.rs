//! The screens of the sidebar's foot and of a bot's header, and what a screen keeps of the service
//! (`State::watch`, `State::run`): the way every screen of Settings and Add-ons is reached and fed.

#![cfg(feature = "gui")]

mod support;

use native::app::Screen;
use native::resource::Resource;
use native::window::settle;
use serde_json::json;
use support::*;
use weft::KeyEvent;

/// What the header of the sheet says.
fn header_says(w: &mut World, words: &str) -> bool {
    let tree = w.rt.tree();
    let header = find(&tree, &|n| n["key"] == "header").expect("the header is there");
    find(header, &|n| n["text"] == words).is_some()
}

#[test]
fn the_foot_of_the_sidebar_opens_settings_and_add_ons_and_a_bot_goes_back_to_its_chat() {
    let mut w = opened("b1");
    press(&mut w, "settings");
    assert_eq!(w.rt.state().screen, Screen::Settings);
    assert!(header_says(&mut w, "Settings"));
    press(&mut w, "addons");
    assert_eq!(w.rt.state().screen, Screen::Addons);
    assert!(header_says(&mut w, "Add-ons"));
    // Its pages are a row of buttons; the page shown is named after the title.
    go_addons_page(&mut w, "Skills");
    assert_eq!(w.rt.state().addons.tab, native::addons::Tab::Skills);
    assert!(header_says(&mut w, "Skills"));
    press(&mut w, "bot-b1");
    assert_eq!(w.rt.state().screen, Screen::Chat);
    assert!(
        has_key(&mut w.rt, "composer"),
        "the conversation is shown again"
    );
}

#[test]
fn a_bots_title_is_a_menu_of_its_pages_and_chat_goes_back() {
    let mut w = opened("b1");
    // No gear and no Back button: the title is where the pages are.
    assert!(!has_key(&mut w.rt, "bot-settings") && !has_key(&mut w.rt, "back-to-chat"));
    assert!(!has_key(&mut w.rt, "page-menu-list"), "the menu is shut");
    press(&mut w, "page-menu");
    assert_eq!(w.rt.state().popover, Some(native::app::Popover::Pages));
    // The page shown is checked.
    let chat = node_of(&mut w.rt, "page-menu-list:0").expect("Chat is in the menu");
    let settings = node_of(&mut w.rt, "page-menu-list:4").expect("Settings is in the menu");
    assert_eq!(chat["label"], "Chat");
    assert_eq!(settings["label"], "Settings");
    // The pages between are the ones the page has: Routines, Memory, Channels.
    for (at, name) in ["Routines", "Memory", "Channels"].iter().enumerate() {
        let item = node_of(&mut w.rt, &format!("page-menu-list:{}", at + 1)).expect("an item");
        assert_eq!(item["label"], *name);
    }
    assert_eq!(chat["checked"], true, "{chat}");
    assert_ne!(settings["checked"], true, "{settings}");
    // Escape puts it away, and the page stays.
    assert!(w.rt.key_down(&KeyEvent::new("Escape")));
    assert!(!has_key(&mut w.rt, "page-menu-list"));
    assert_eq!(w.rt.state().screen, Screen::Chat);
    // A press on the title again, then an item.
    go_page(&mut w, SETTINGS_PAGE);
    assert_eq!(w.rt.state().screen, Screen::BotSettings);
    assert_eq!(w.rt.state().popover, None, "the menu closes with the pick");
    assert!(header_says(&mut w, "Maple") && header_says(&mut w, "Settings"));
    press(&mut w, "page-menu");
    assert_eq!(
        node_of(&mut w.rt, "page-menu-list:4").expect("Settings")["checked"],
        true
    );
    press(&mut w, "page-menu-list:0");
    assert_eq!(w.rt.state().screen, Screen::Chat);
    // With no bot open there is nothing to open settings of.
    let mut none = world();
    none.rt.update(|app, _| app.go(Screen::BotSettings));
    assert_eq!(none.rt.state().screen, Screen::Today);
}

#[test]
fn the_menu_is_against_its_title_and_a_press_elsewhere_closes_it() {
    let mut w = opened("b1");
    press(&mut w, "page-menu");
    let title = by_key(&mut w.rt, "page-menu");
    let list = by_key(&mut w.rt, "page-menu-list");
    assert!(
        (list.y - (title.y + title.h)).abs() < 8.0 && (list.x - title.x).abs() < 1.0,
        "the list is under the title's start: {list:?} {title:?}"
    );
    // A real press outside closes it and goes no further: the conversation was not touched.
    w.rt.press_at(700.0, 400.0);
    w.rt.finish_rows();
    assert!(!has_key(&mut w.rt, "page-menu-list"));
    assert_eq!(w.rt.state().screen, Screen::Chat);
}

#[test]
fn the_title_of_add_ons_is_a_menu_of_its_pages_with_the_one_shown_checked() {
    let mut w = opened("b1");
    press(&mut w, "addons");
    assert!(
        !has_key(&mut w.rt, "addons-page-Skills"),
        "no row of buttons"
    );
    press(&mut w, "page-menu");
    for (i, name) in ["Connectors", "Skills", "Workplaces"].iter().enumerate() {
        let item = node_of(&mut w.rt, &format!("page-menu-list:{i}")).expect("a page");
        assert_eq!(item["label"], *name);
        assert_eq!(item["checked"] == true, i == 0, "{item}");
    }
    press(&mut w, "page-menu-list:2");
    assert_eq!(w.rt.state().addons.tab, native::addons::Tab::Workplaces);
    assert!(header_says(&mut w, "Workplaces"));
    assert!(
        !has_key(&mut w.rt, "page-menu-list"),
        "it closed with the pick"
    );
}

fn update_resource() -> Resource {
    Resource::new(
        "settings:update",
        "get_update",
        json!({}),
        &["update_changed"],
    )
}

#[test]
fn a_screen_keeps_what_the_service_says_and_asks_again_when_it_changes() {
    let mut w = world();
    w.service.answer("get_update", json!({"current": "1.0"}));
    w.rt.update(|app, _| app.watch(update_resource()));
    settle(&mut w.rt, |a| {
        a.state.pages.get("settings:update").is_some()
    });
    assert_eq!(
        w.rt.state().state.pages.get("settings:update"),
        Some(&json!({"current": "1.0"}))
    );
    w.service.answer("get_update", json!({"current": "1.1"}));
    w.service.send(json!({"type": "update_changed"}));
    settle(&mut w.rt, |a| {
        a.state.pages.get("settings:update") == Some(&json!({"current": "1.1"}))
    });
    assert_eq!(requests_of(&w.service, "get_update").len(), 2);
}

#[test]
fn what_a_screen_asked_for_is_forgotten_when_it_is_left() {
    let mut w = world();
    w.service.answer("get_update", json!({"current": "1.0"}));
    press(&mut w, "settings");
    w.rt.update(|app, _| app.watch(update_resource()));
    settle(&mut w.rt, |a| {
        a.state.pages.get("settings:update").is_some()
    });
    w.rt.update(|app, _| app.go(Screen::Chat));
    assert!(w.rt.state().state.pages.get("settings:update").is_none());
    // A change of the service is no longer asked for.
    w.service.send(json!({"type": "update_changed"}));
    w.rt.update(|app, _| app.go(Screen::Activity));
    settle(&mut w.rt, |a| a.state.idle());
    // Once by Settings itself when it was opened, once by the watch above, and not after leaving.
    assert_eq!(requests_of(&w.service, "get_update").len(), 2);
}

#[test]
fn a_change_says_saved_or_why_not_and_reads_what_it_changed_again() {
    let mut w = world();
    w.service.answer("get_update", json!({"current": "1.0"}));
    w.rt.update(|app, _| app.watch(update_resource()));
    settle(&mut w.rt, |a| {
        a.state.pages.get("settings:update").is_some()
    });
    w.service.answer_with(
        "check_update",
        |_, request| json!({"checked": request["force"]}),
    );
    w.rt.update(|app, _| {
        app.run(
            "settings:check",
            "check_update",
            json!({"force": true}),
            &["settings:update"],
        )
    });
    settle(&mut w.rt, |a| a.state.pages.saves.saved("settings:check"));
    let saves = &w.rt.state().state.pages.saves;
    assert_eq!(
        saves.output("settings:check"),
        Some(&json!({"checked": true}))
    );
    settle(&mut w.rt, |a| a.state.idle());
    assert_eq!(
        requests_of(&w.service, "get_update").len(),
        2,
        "the resource it names is read again"
    );
    // A refusal is the words and the code of the service, by the control that asked; the
    // window's banner stays empty.
    w.service
        .refuse("check_update", "changed", "It is not as it was.");
    w.rt.update(|app, _| app.run("settings:check", "check_update", json!({}), &[]));
    settle(&mut w.rt, |a| {
        a.state.pages.saves.error("settings:check").is_some()
    });
    let state = w.rt.state();
    let failure = state.state.pages.saves.failure("settings:check").unwrap();
    assert_eq!(failure.message, "It is not as it was.");
    assert_eq!(failure.code, "changed");
    assert!(!state.state.pages.saves.saved("settings:check"));
    assert!(state.state.error.is_none());
}
