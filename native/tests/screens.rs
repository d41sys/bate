//! The screens of the sidebar's foot and of a bot's header, and what a screen keeps of the service
//! (`State::watch`, `State::run`): the way every screen of Settings and Add-ons is reached and fed.

#![cfg(feature = "gui")]

mod support;

use native::app::Screen;
use native::resource::Resource;
use native::window::settle;
use serde_json::json;
use support::*;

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
    assert!(header_says(&mut w, "General"));
    // The sidebar has the pages of Settings, and the way back.
    assert!(!has_key(&mut w.rt, "addons") && !has_key(&mut w.rt, "bot-b1"));
    press(&mut w, native::settings::BACK);
    press(&mut w, "addons");
    assert_eq!(w.rt.state().screen, Screen::Addons);
    assert!(header_says(&mut w, "Add-ons"));
    // Its pages are a choice under its title.
    go_addons_page(&mut w, "Skills");
    assert_eq!(w.rt.state().addons.tab, native::addons::Tab::Skills);
    press(&mut w, "bot-b1");
    assert_eq!(w.rt.state().screen, Screen::Chat);
    assert!(
        has_key(&mut w.rt, "composer"),
        "the conversation is shown again"
    );
}

#[test]
fn a_bots_pages_are_in_the_panel_beside_its_chat() {
    let mut w = opened("b1");
    assert!(!has_key(&mut w.rt, "page-menu-list") && !has_key(&mut w.rt, "bot-settings"));
    press(&mut w, "panel-toggle");
    let names = ["Routines", "Memory", "Channels", "Settings"];
    for (at, name) in names.iter().enumerate() {
        let tab = node_of(&mut w.rt, &format!("page-menu-list:{at}")).expect("a page");
        assert_eq!(tab["label"], *name);
    }
    go_page(&mut w, SETTINGS_PAGE);
    assert_eq!(w.rt.state().screen, Screen::BotSettings);
    assert!(header_says(&mut w, "Maple"));
    assert!(
        has_key(&mut w.rt, "composer"),
        "the chat stays in sight beside it"
    );
    go_page(&mut w, 0);
    assert_eq!(w.rt.state().screen, Screen::Chat);
    assert!(!has_key(&mut w.rt, "bot-settings"));
    // With no bot open there is nothing to open settings of.
    let mut none = world();
    none.rt.update(|app, _| app.go(Screen::BotSettings));
    assert_eq!(none.rt.state().screen, Screen::Today);
}

#[test]
fn the_pages_of_add_ons_are_a_choice_under_its_title() {
    let mut w = opened("b1");
    press(&mut w, "addons");
    for (i, name) in ["Connectors", "Skills", "Workplaces"].iter().enumerate() {
        let tab = node_of(&mut w.rt, &format!("addons-pages:{i}")).expect("a page");
        assert_eq!(tab["label"], *name);
    }
    press(&mut w, "addons-pages:2");
    assert_eq!(w.rt.state().addons.tab, native::addons::Tab::Workplaces);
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
