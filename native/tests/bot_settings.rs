//! A bot's Settings, through the window on the made-up service: every group of the page, in its
//! order and its words, and every change it makes: the request the service gets (command and
//! fields), and what the window then shows (Saved, why not, the new state).

#![cfg(feature = "gui")]

mod bot_settings_world;
mod support;

use bot_settings_world::*;
use native::app::{App, Screen, picture_now};
use native::bot_settings_made_up::install;
use native::bridge::Bridge;
use native::fixture::{Data, Fixture};
use native::window::rest;
use native::window::{runtime, settle};
use native::zone::Zone;
use serde_json::{Value, json};
use support::*;
use weft::KeyEvent;

#[test]
fn the_groups_come_in_the_pages_order_with_its_words() {
    let mut w = settings("b1");
    let tree = w.rt.tree();
    let y = |id: &str| {
        let n = find(&tree, &|n| n["key"] == format!("group-{id}"))
            .unwrap_or_else(|| panic!("no group {id}"));
        bounds_of(n).y
    };
    let order = [
        "pause",
        "bot",
        "may",
        "always",
        "in-conversation",
        "blocked",
        "check",
        "fallback",
        "tokens",
        "secrets",
        "files",
        "engine",
        "export",
        "delete",
    ];
    for pair in order.windows(2) {
        assert!(
            y(pair[0]) < y(pair[1]),
            "{} comes before {}",
            pair[0],
            pair[1]
        );
    }
    assert!(
        find(&tree, &|n| n["key"] == "group-browser").is_none(),
        "the bot's browser is not taken: no Browser"
    );
    for words in [
        "Pause",
        "The bot",
        "Check",
        "Fallback",
        "Tokens",
        "What the bot may do",
        "Always allowed",
        "Allowed in one conversation",
        "Blocked tools",
        "Secrets",
        "Files and network",
        "Engine",
        "Export",
        "Delete",
        "Pause this bot",
        "Name",
        "Instructions",
        "Icon",
        "Tool rounds per turn",
        "Colour",
        "Check answers before the turn ends",
        "Fallback model",
        "Used today",
        "Used this month",
        "Limit per day",
        "Limit per month",
        "Spend limit per day",
        "The limits stop",
        "Read files",
        "Change files",
        "Run commands",
        "Use connectors",
        "See and control other apps",
        "Read Messages, Mail, Notes, Reminders, Calendar, Contacts",
        "Send and change in those apps (always shows what it sends)",
        "Whole disk (otherwise only the bot's folder)",
        "Commands reach only these hosts (otherwise any host)",
        "Search the web",
        "With notes",
        "Export bot",
        "Delete this bot",
    ] {
        assert!(shows(&mut w.rt, words), "the screen says `{words}`");
    }
    // The chat's header names the bot, and the panel's the page.
    for (at, words) in [("header", "Maple"), ("panel-head", "Settings")] {
        let head = find(&tree, &|n| n["key"] == at).expect("a header");
        assert!(
            find(head, &|n| n["text"] == words || n["label"] == words).is_some(),
            "{at} says `{words}`"
        );
    }
}

#[test]
fn the_browser_group_is_there_while_the_person_has_the_browser_and_hands_it_back() {
    let mut w = settings("b4");
    assert!(has_key(&mut w.rt, "group-browser"));
    assert!(shows(&mut w.rt, "You have the bot's browser"));
    press(&mut w, &k("b4", "hand-back"));
    assert_eq!(the_request(&w, "hand_back_browser"), json!({"bot": "b4"}));
    bot_is(&mut w, |b| !b.browser_taken);
    assert!(
        !has_key(&mut w.rt, "group-browser"),
        "nothing to hand back now"
    );
}

#[test]
fn a_refused_hand_back_says_why_by_its_button() {
    let mut w = settings("b4");
    w.service
        .refuse("hand_back_browser", "failed", "The browser is not there.");
    press(&mut w, &k("b4", "hand-back"));
    failed(&mut w, &k("b4", "browser"));
    assert!(shows(&mut w.rt, "The browser is not there."));
    assert!(has_key(&mut w.rt, "group-browser"));
}

#[test]
fn browser_profile_selector_lists_presets_and_saves_changes_via_set_bot() {
    let service = Fixture::start(Data::sample());
    install(&service);
    service.answer(
        "list_browser_profiles",
        json!({
            "active": "default",
            "profiles": [
                {"id": "default", "label": "Default", "preset": true, "exists": true},
                {"id": "work", "label": "Work", "preset": true, "exists": false},
                {"id": "personal", "label": "Personal", "preset": true, "exists": false},
                {"id": "dev", "label": "Dev", "preset": true, "exists": false},
                {"id": "client-a", "label": "client-a", "preset": false, "exists": true},
            ]
        }),
    );
    service.change(|d| {
        d.bots[0]["browserProfile"] = json!("default");
    });
    let app = App::new(
        Bridge::start(service.socket().to_path_buf()),
        Zone::Fixed(0),
        Some(picture_now()),
        Some("b1"),
    );
    let mut rt = runtime(app, (1180.0, 760.0), 1.0, false);
    settle(&mut rt, native::window::picture_ready);
    let mut w = World { rt, service };
    go_page(&mut w, SETTINGS_PAGE);
    settle(&mut w.rt, |a| {
        [
            "permissions",
            "usage",
            "secrets",
            "agents",
            "browser-profiles",
        ]
        .iter()
        .all(|n| a.state.pages.get(&k("b1", n)).is_some())
            && a.state.idle()
    });
    native::window::rest(&mut w.rt);
    assert_eq!(w.rt.state().screen, Screen::BotSettings);
    assert_eq!(
        the_request(&w, "list_browser_profiles"),
        json!({"bot": "b1"})
    );
    assert!(has_key(&mut w.rt, "group-browser"));
    assert!(shows(&mut w.rt, "Browser profile"));
    let sel = k("b1", "browser-profile");
    assert_eq!(chosen(&mut w.rt, &sel), "Default");

    // Verify all presets plus the custom on-disk profile from `list_browser_profiles` render.
    press(&mut w, &sel);
    assert_eq!(
        options_of(&mut w.rt, &sel),
        ["Default", "Work", "Personal", "Dev", "client-a"]
    );
    assert!(w.rt.key_down(&KeyEvent::new("Escape")));
    native::window::rest(&mut w.rt);

    choose(&mut w, &sel, "client-a");
    assert_eq!(
        the_request(&w, "set_bot"),
        json!({"bot": "b1", "browserProfile": "client-a"})
    );
    bot_is(&mut w, |b| b.browser_profile.as_deref() == Some("client-a"));
    saved(&mut w, &sel);
    assert_eq!(chosen(&mut w.rt, &sel), "client-a");

    choose(&mut w, &sel, "Work");
    let all = requests_waiting(&w, "set_bot", 2);
    assert_eq!(all[1], json!({"bot": "b1", "browserProfile": "work"}));
    bot_is(&mut w, |b| b.browser_profile.as_deref() == Some("work"));
    saved(&mut w, &sel);
    assert_eq!(chosen(&mut w.rt, &sel), "Work");

    // Refusal renders beside the control, not in the banner.
    w.service.refuse(
        "set_bot",
        "forbidden",
        "Only Bate's own window can do this.",
    );
    choose(&mut w, &sel, "Personal");
    failed(&mut w, &sel);
    assert!(shows(&mut w.rt, "Only Bate's own window can do this."));
    assert_eq!(chosen(&mut w.rt, &sel), "Work");
}

#[test]
fn a_writable_folder_shows_the_protected_line_only_when_the_service_lists_protected_entries() {
    let service = Fixture::start(Data::sample());
    install(&service);
    service.change(|d| {
        d.bots[0]["extraFolders"] = json!([
            {"path": "/Users/alice/reference", "readOnly": true, "protected": [".ssh", ".env"]},
            {"path": "/Users/alice/repo", "readOnly": false, "protected": [".git/hooks", ".ssh"]},
            {"path": "/Users/alice/plain", "readOnly": false, "protected": []}
        ]);
    });
    let app = App::new(
        Bridge::start(service.socket().to_path_buf()),
        Zone::Fixed(0),
        Some(picture_now()),
        Some("b1"),
    );
    let mut rt = runtime(app, (1180.0, 760.0), 1.0, false);
    settle(&mut rt, native::window::picture_ready);
    let mut w = World { rt, service };
    go_page(&mut w, SETTINGS_PAGE);
    settle(&mut w.rt, |a| {
        ["permissions", "usage", "secrets", "agents"]
            .iter()
            .all(|n| a.state.pages.get(&k("b1", n)).is_some())
            && a.state.idle()
    });
    native::window::rest(&mut w.rt);

    assert!(shows(&mut w.rt, "/Users/alice/plain"));
    assert!(shows(
        &mut w.rt,
        "Git hooks and shell settings in this folder stay read-only."
    ));
}

#[test]
fn extra_folders_hydrate_render_badges_and_save_via_set_bot() {
    let service = Fixture::start(Data::sample());
    install(&service);
    service.change(|d| {
        d.bots[0]["extraFolders"] = json!([
            {"path": "/Users/alice/reference", "readOnly": true, "protected": [".ssh", ".env"]}
        ]);
    });
    let app = App::new(
        Bridge::start(service.socket().to_path_buf()),
        Zone::Fixed(0),
        Some(picture_now()),
        Some("b1"),
    );
    let mut rt = runtime(app, (1180.0, 760.0), 1.0, false);
    settle(&mut rt, native::window::picture_ready);
    let mut w = World { rt, service };
    go_page(&mut w, SETTINGS_PAGE);
    settle(&mut w.rt, |a| {
        ["permissions", "usage", "secrets", "agents"]
            .iter()
            .all(|n| a.state.pages.get(&k("b1", n)).is_some())
            && a.state.idle()
    });
    native::window::rest(&mut w.rt);

    // Hydrated read-only folder renders with its path and Read-only badge.
    assert!(shows(&mut w.rt, "Extra folders"));
    assert!(shows(&mut w.rt, "/Users/alice/reference"));
    assert!(shows(&mut w.rt, "Read-only"));
    assert!(!shows(
        &mut w.rt,
        "Git hooks and shell settings in this folder stay read-only."
    ));
    assert!(on(&mut w, &k("b1", "extra-folder-ro")));
    assert!(disabled(&mut w, &k("b1", "extra-folder-add")));

    // Toggle Read-only off, type a second folder, and add it as Read & write.
    press(&mut w, &k("b1", "extra-folder-ro"));
    assert!(!on(&mut w, &k("b1", "extra-folder-ro")));
    replace(&mut w, &k("b1", "extra-folder-path"), "/Users/alice/shared");
    press(&mut w, &k("b1", "extra-folder-add"));
    assert_eq!(
        the_request(&w, "set_bot"),
        json!({
            "bot": "b1",
            "extraFolders": [
                {"path": "/Users/alice/reference", "readOnly": true},
                {"path": "/Users/alice/shared", "readOnly": false}
            ]
        })
    );
    bot_is(&mut w, |b| {
        b.extra_folders.as_ref().is_some_and(|v| v.len() == 2)
    });
    saved(&mut w, &k("b1", "extra-folders"));
    assert!(shows(&mut w.rt, "/Users/alice/shared"));
    assert!(shows(&mut w.rt, "Read & write"));
    // Nothing is claimed for a folder the service lists no protected entries for.
    assert!(!shows(
        &mut w.rt,
        "Git hooks and shell settings in this folder stay read-only."
    ));
    // Input clears and Read-only resets to safe default ON after save.
    assert_eq!(node(&mut w, &k("b1", "extra-folder-path"))["value"], "");
    assert!(on(&mut w, &k("b1", "extra-folder-ro")));

    // Remove the first folder and verify the updated `set_bot` frame.
    press(&mut w, &k("b1", "extra-folder-remove-0"));
    let all = requests_waiting(&w, "set_bot", 2);
    assert_eq!(
        all[1],
        json!({
            "bot": "b1",
            "extraFolders": [
                {"path": "/Users/alice/shared", "readOnly": false}
            ]
        })
    );
    bot_is(&mut w, |b| {
        b.extra_folders
            .as_ref()
            .is_some_and(|v| v.len() == 1 && v[0].path == "/Users/alice/shared")
    });

    // Server refusal (e.g., forbidden path) renders inline under Extra folders.
    w.service.refuse(
        "set_bot",
        "bad_request",
        "extra folder path `~/.ssh` points into a sensitive credential directory",
    );
    replace(&mut w, &k("b1", "extra-folder-path"), "~/.ssh");
    press(&mut w, &k("b1", "extra-folder-add"));
    failed(&mut w, &k("b1", "extra-folders"));
    assert!(shows(
        &mut w.rt,
        "extra folder path `~/.ssh` points into a sensitive credential directory"
    ));
}

#[test]
fn pause_stops_the_bot_and_resume_lets_it_go_on() {
    let mut w = settings("b1");
    assert!(shows(&mut w.rt, "Pause this bot"));
    assert!(shows(
        &mut w.rt,
        "Stops its turn, skips its routines and holds the messages other bots send it. It takes no message from you until you resume."
    ));
    press(&mut w, &k("b1", "paused"));
    assert_eq!(
        the_request(&w, "set_paused"),
        json!({"bot": "b1", "paused": true})
    );
    bot_is(&mut w, |b| b.paused);
    saved(&mut w, &k("b1", "paused"));
    assert!(shows(&mut w.rt, "Paused"), "the title says it is paused");
    assert!(shows(&mut w.rt, "✓ Saved"));
    assert!(texts(&mut w.rt).contains(&"Resume".to_owned()));
    press(&mut w, &k("b1", "paused"));
    bot_is(&mut w, |b| !b.paused);
    let all = requests_waiting(&w, "set_paused", 2);
    assert_eq!(all[1], json!({"bot": "b1", "paused": false}));
    assert!(shows(&mut w.rt, "Pause this bot"));
}

#[test]
fn a_refused_pause_says_why_by_its_button_and_not_in_the_banner() {
    let mut w = settings("b1");
    w.service
        .refuse("set_paused", "failed", "It could not be paused.");
    press(&mut w, &k("b1", "paused"));
    failed(&mut w, &k("b1", "paused"));
    assert!(shows(&mut w.rt, "It could not be paused."));
    assert!(!w.rt.state().bot().unwrap().paused);
}

#[test]
fn the_bot_form_saves_what_was_typed_and_picked_in_one_set_bot() {
    let mut w = settings("b1");
    replace(&mut w, &k("b1", "name"), "Maplewood");
    replace(&mut w, &k("b1", "instructions"), "Keep the notes short.");
    replace(&mut w, &k("b1", "about"), "Keeps the notes.");
    press(&mut w, &k("b1", "icon-wrench"));
    replace(&mut w, &k("b1", "rounds"), "12");
    replace(&mut w, &k("b1", "color"), "2F8F83");
    assert!(
        on(&mut w, &k("b1", "icon-wrench")),
        "the chosen icon is the one on"
    );
    assert!(!on(&mut w, &k("b1", "icon-sprout")));
    assert!(
        requests_of(&w.service, "set_bot").is_empty(),
        "nothing goes before Save"
    );
    press(&mut w, &k("b1", "save"));
    assert_eq!(
        the_request(&w, "set_bot"),
        json!({"bot": "b1", "name": "Maplewood", "instructions": "Keep the notes short.",
            "about": "Keeps the notes.", "avatar": "wrench", "color": "#2f8f83", "stepLimit": 12})
    );
    bot_is(&mut w, |b| b.name == "Maplewood");
    saved(&mut w, &k("b1", "look"));
    assert!(shows(&mut w.rt, "✓ Saved"));
    // The service has it now: the window shows what the service has, not what was typed.
    assert!(w.rt.state().forms.typed(&k("b1", "name")).is_none());
    let name = node(&mut w, &k("b1", "name"));
    assert_eq!(name["value"], "Maplewood");
    assert_eq!(node(&mut w, &k("b1", "rounds"))["value"], "12");
    assert!(on(&mut w, &k("b1", "icon-wrench")));
}

/// How many faces in the window are the mascot `name` of the bot `bot`.
fn mascots(w: &mut World, bot: &str, name: &str) -> usize {
    fn count(node: &Value, key: &str) -> usize {
        let under = node["children"].as_array().into_iter().flatten();
        usize::from(node["key"] == key) + under.map(|c| count(c, key)).sum::<usize>()
    }
    count(&w.rt.tree(), &format!("mascot-{bot}-{name}"))
}

#[test]
fn a_mascot_is_saved_and_is_the_bots_face_in_the_sidebar_and_the_chat() {
    let mut w = settings("b1");
    press(&mut w, &k("b1", "icon-m-cat"));
    assert!(on(&mut w, &k("b1", "icon-m-cat")));
    assert_eq!(mascots(&mut w, "b1", "m-cat"), 0, "nothing before Save");
    press(&mut w, &k("b1", "save"));
    assert_eq!(the_request(&w, "set_bot")["avatar"], "m-cat");
    bot_is(&mut w, |b| b.avatar == "m-cat");
    // Its row of the sidebar and the header of its chat.
    assert_eq!(mascots(&mut w, "b1", "m-cat"), 2);
}

#[test]
fn a_bot_at_work_is_there_as_its_mascot_and_an_unknown_name_is_none() {
    let mut w = settings("b2");
    w.service.change(|d| d.bots[1]["avatar"] = json!("m-ghost"));
    w.service.send(json!({"type": "bots_changed"}));
    native::window::rest(&mut w.rt);
    bot_is(&mut w, |b| b.avatar == "m-ghost");
    assert!(has_key(&mut w.rt, "working-mascot"));
    w.service.change(|d| d.bots[1]["avatar"] = json!("m-nope"));
    w.service.send(json!({"type": "bots_changed"}));
    native::window::rest(&mut w.rt);
    bot_is(&mut w, |b| b.avatar == "m-nope");
    assert_eq!(mascots(&mut w, "b2", "m-nope"), 0);
    assert!(!has_key(&mut w.rt, "working-mascot"));
}

#[test]
fn enter_in_the_name_saves_the_form_too() {
    let mut w = settings("b1");
    replace(&mut w, &k("b1", "name"), "Maples");
    assert!(w.rt.key_down(&KeyEvent::new("Enter")));
    native::window::rest(&mut w.rt);
    let sent = the_request(&w, "set_bot");
    assert_eq!(sent["name"], "Maples");
}

#[test]
fn the_form_cannot_be_saved_without_a_name_or_with_rounds_the_service_would_refuse() {
    let mut w = settings("b1");
    replace(&mut w, &k("b1", "name"), "");
    assert!(disabled(&mut w, &k("b1", "save")), "a bot has a name");
    replace(&mut w, &k("b1", "name"), "Maple");
    assert!(!disabled(&mut w, &k("b1", "save")));
    replace(&mut w, &k("b1", "rounds"), "0");
    assert!(disabled(&mut w, &k("b1", "save")), "at least one round");
    replace(&mut w, &k("b1", "rounds"), "1001");
    assert!(disabled(&mut w, &k("b1", "save")), "at most a thousand");
    replace(&mut w, &k("b1", "rounds"), "30");
    replace(&mut w, &k("b1", "color"), "purple");
    assert!(disabled(&mut w, &k("b1", "save")), "a colour is #rrggbb");
    replace(&mut w, &k("b1", "color"), "#7c5cd6");
    assert!(!disabled(&mut w, &k("b1", "save")));
}

#[test]
fn no_colour_clears_the_colour_and_the_first_letter_is_the_choice_of_no_icon() {
    let mut w = settings("b1");
    assert!(has_key(&mut w.rt, &k("b1", "no-colour")), "it has a colour");
    press(&mut w, &k("b1", "no-colour"));
    assert!(
        !has_key(&mut w.rt, &k("b1", "no-colour")),
        "no colour is offered when there is none"
    );
    press(&mut w, &k("b1", "icon-letter"));
    assert!(on(&mut w, &k("b1", "icon-letter")));
    press(&mut w, &k("b1", "save"));
    let sent = the_request(&w, "set_bot");
    assert_eq!(sent["color"], "");
    assert_eq!(sent["avatar"], "");
    bot_is(&mut w, |b| b.color.is_empty() && b.avatar.is_empty());
}

#[test]
fn a_refused_save_says_why_by_the_form_and_keeps_what_was_typed() {
    let mut w = settings("b1");
    replace(&mut w, &k("b1", "name"), "Maplewood");
    w.service
        .refuse("set_bot", "changed", "The bot changed meanwhile.");
    press(&mut w, &k("b1", "save"));
    failed(&mut w, &k("b1", "look"));
    assert!(shows(&mut w.rt, "The bot changed meanwhile."));
    assert_eq!(node(&mut w, &k("b1", "name"))["value"], "Maplewood");
    assert!(!shows(&mut w.rt, "✓ Saved"));
}

#[test]
fn what_another_window_changes_shows_instead_of_what_was_typed() {
    let mut w = settings("b1");
    replace(&mut w, &k("b1", "name"), "Typed here");
    w.service.change(|d| d.bots[0]["name"] = json!("Elm"));
    w.service.send(json!({"type": "bots_changed"}));
    bot_is(&mut w, |b| b.name == "Elm");
    assert_eq!(node(&mut w, &k("b1", "name"))["value"], "Elm");
}

#[test]
fn what_was_typed_is_forgotten_when_the_chat_beside_it_is_left() {
    let mut w = settings("b1");
    replace(&mut w, &k("b1", "name"), "Typed here");
    press(&mut w, "today");
    press(&mut w, "bot-b1");
    go_page(&mut w, SETTINGS_PAGE);
    settle(&mut w.rt, |a| a.state.idle());
    native::window::rest(&mut w.rt);
    assert_eq!(node(&mut w, &k("b1", "name"))["value"], "Maple");
}

#[test]
fn the_check_is_chosen_among_off_its_own_model_a_model_and_a_bot_of_its_project() {
    let mut w = settings("b1");
    assert!(shows(&mut w.rt, "Check answers before the turn ends"));
    let check = k("b1", "check");
    assert_eq!(chosen(&mut w.rt, &check), "Bot Quill", "Quill checks it");
    assert!(
        options_of(&mut w.rt, &check).is_empty(),
        "the list is shut until the select is pressed"
    );
    press(&mut w, &check);
    let options = options_of(&mut w.rt, &check);
    assert_eq!(
        options,
        [
            "Off",
            "Its own model (model-one)",
            "Model model-one",
            "Model model-two",
            "Model model-three",
            "Bot Quill"
        ],
        "Bram runs on an agent and Moss is in another project: neither can check"
    );
    assert!(w.rt.key_down(&KeyEvent::new("Escape")));
    rest(&mut w.rt);
    assert!(options_of(&mut w.rt, &check).is_empty(), "Escape shuts it");
    choose(&mut w, &check, "Model model-two");
    assert_eq!(
        the_request(&w, "set_bot"),
        json!({"bot": "b1", "check": "model", "checkModel": "model-two"})
    );
    bot_is(&mut w, |b| b.check == "model");
    saved(&mut w, &k("b1", "check"));
    assert_eq!(chosen(&mut w.rt, &check), "Model model-two");
    choose(&mut w, &check, "Its own model (model-one)");
    choose(&mut w, &check, "Bot Quill");
    choose(&mut w, &check, "Off");
    let all = requests_waiting(&w, "set_bot", 4);
    assert_eq!(all[1], json!({"bot": "b1", "check": "own"}));
    assert_eq!(
        all[2],
        json!({"bot": "b1", "check": "bot", "checkBot": "b2"})
    );
    assert_eq!(all[3], json!({"bot": "b1", "check": "off"}));
}

#[test]
fn fallback_model_is_chosen_and_cleared_with_set_bot() {
    let mut w = settings("b1");
    assert!(shows(&mut w.rt, "Fallback model"));
    let fb = k("b1", "fallback");
    assert_eq!(chosen(&mut w.rt, &fb), "None");
    choose(&mut w, &fb, "model-two");
    assert_eq!(
        the_request(&w, "set_bot"),
        json!({"bot": "b1", "fallbackModel": "model-two"})
    );
    bot_is(&mut w, |b| b.fallback_model.as_deref() == Some("model-two"));
    saved(&mut w, &fb);
    assert_eq!(chosen(&mut w.rt, &fb), "model-two");
    choose(&mut w, &fb, "None");
    let all = requests_waiting(&w, "set_bot", 2);
    assert_eq!(all[1], json!({"bot": "b1", "fallbackModel": ""}));
    bot_is(&mut w, |b| b.fallback_model.as_deref() == Some(""));
    assert_eq!(chosen(&mut w.rt, &fb), "None");
}

#[test]
fn a_check_that_cannot_run_is_said_and_a_failed_change_of_it_is_too() {
    let mut w = settings("b1");
    w.service.change(|d| {
        d.bots[0]["check"] = json!("bot");
        d.bots[0]["checkBot"] = json!("gone");
        d.bots[0]["checkBroken"] = json!("that bot left the project");
    });
    w.service.send(json!({"type": "bots_changed"}));
    bot_is(&mut w, |b| b.check_broken.is_some());
    assert!(shows(
        &mut w.rt,
        "Not checked: that bot left the project. Choose again."
    ));
    w.service.refuse("set_bot", "failed", "No check today.");
    assert_eq!(
        chosen(&mut w.rt, &k("b1", "check")),
        "A bot that cannot check"
    );
    choose(&mut w, &k("b1", "check"), "Off");
    failed(&mut w, &k("b1", "check"));
    assert!(
        shows(
            &mut w.rt,
            "Not checked: that bot left the project. Choose again."
        ),
        "what is wrong with the check is said before the failure"
    );
}

#[test]
fn a_bot_on_an_installed_agent_is_not_checked_and_says_so() {
    let mut w = settings("b3");
    assert!(shows(
        &mut w.rt,
        "This bot runs on an installed agent, which runs its own loop: its answers are not checked."
    ));
    assert!(!has_key(&mut w.rt, &k("b3", "check")));
    assert!(shows(
        &mut w.rt,
        "This bot runs on an installed agent: it is counted only if the agent says what it used, and a limit does not stop it."
    ));
}

#[test]
fn the_tokens_say_what_was_used_and_the_limits_are_saved_with_what_they_stop() {
    let mut w = settings("b1");
    assert!(shows(&mut w.rt, "188,400 tokens"));
    assert!(shows(
        &mut w.rt,
        "Input 182,000 (120,000 from the cache), output 6,400."
    ));
    assert!(shows(&mut w.rt, "2,991,000 tokens"));
    assert!(shows(
        &mut w.rt,
        "Input 2,900,000 (1,800,000 from the cache), output 91,000. 2 requests were not reported and are not in it."
    ));
    assert_eq!(node(&mut w, &k("b1", "limit-day"))["value"], "500000");
    assert_eq!(node(&mut w, &k("b1", "limit-month"))["value"], "6000000");
    replace(&mut w, &k("b1", "limit-day"), "250000");
    replace(&mut w, &k("b1", "limit-month"), "");
    assert!(shows(&mut w.rt, "≈ $1.12"));
    assert_eq!(node(&mut w, &k("b1", "limit-spend"))["value"], "2.00");
    replace(&mut w, &k("b1", "limit-spend"), "3,5");
    assert_eq!(
        chosen(&mut w.rt, &k("b1", "limit-stops")),
        "Unattended work"
    );
    choose(
        &mut w,
        &k("b1", "limit-stops"),
        "Everything, your messages too",
    );
    assert!(requests_of(&w.service, "set_token_limit").is_empty());
    press(&mut w, &k("b1", "save-limits"));
    assert_eq!(
        the_request(&w, "set_token_limit"),
        json!({"bot": "b1", "day": 250000, "month": null, "stops": "everything",
            "handover": null, "dailySpendCents": 350})
    );
    saved(&mut w, &k("b1", "limits"));
    // The limits are read again after they were saved, and the boxes hold what the service has.
    settle(&mut w.rt, |a| a.state.idle());
    native::window::rest(&mut w.rt);
    assert!(
        requests_of(&w.service, "get_usage").len() >= 2,
        "the usage is read again"
    );
    assert_eq!(node(&mut w, &k("b1", "limit-day"))["value"], "250000");
    assert_eq!(node(&mut w, &k("b1", "limit-month"))["value"], "");
    assert_eq!(
        chosen(&mut w.rt, &k("b1", "limit-stops")),
        "Everything, your messages too"
    );
}

#[test]
fn a_limit_of_nothing_cannot_be_saved_and_a_refused_one_says_why() {
    let mut w = settings("b1");
    replace(&mut w, &k("b1", "limit-day"), "0");
    assert!(disabled(&mut w, &k("b1", "save-limits")));
    replace(&mut w, &k("b1", "limit-day"), "100");
    assert!(!disabled(&mut w, &k("b1", "save-limits")));
    w.service
        .refuse("set_token_limit", "failed", "That is not a limit.");
    press(&mut w, &k("b1", "save-limits"));
    failed(&mut w, &k("b1", "limits"));
    assert!(shows(&mut w.rt, "That is not a limit."));
}

#[test]
fn what_could_not_be_read_of_the_usage_is_said_in_its_group() {
    let mut w = settings("b1");
    w.service
        .refuse("get_usage", "failed", "Nothing was counted.");
    w.service.send(json!({"type": "bots_changed"}));
    settle(&mut w.rt, |a| {
        a.state.pages.error(&k("b1", "usage")).is_some()
    });
    native::window::rest(&mut w.rt);
    assert!(shows(&mut w.rt, "Nothing was counted."));
}

#[test]
fn each_kind_has_its_level_and_a_choice_changes_it() {
    let mut w = settings("b1");
    assert_eq!(chosen(&mut w.rt, &k("b1", "perm-read")), "Always");
    assert_eq!(chosen(&mut w.rt, &k("b1", "perm-run")), "Ask me");
    assert_eq!(chosen(&mut w.rt, &k("b1", "perm-desktop")), "Never");
    press(&mut w, &k("b1", "perm-apple_change"));
    assert_eq!(
        options_of(&mut w.rt, &k("b1", "perm-apple_change")),
        ["Ask me", "Never"],
        "what changes other apps is never always allowed"
    );
    assert!(w.rt.key_down(&KeyEvent::new("Escape")));
    native::window::rest(&mut w.rt);
    choose(&mut w, &k("b1", "perm-run"), "Always");
    assert_eq!(
        the_request(&w, "set_permission"),
        json!({"bot": "b1", "kind": "run", "level": "always"})
    );
    saved(&mut w, &k("b1", "perm-run"));
    settle(&mut w.rt, |a| a.state.idle());
    native::window::rest(&mut w.rt);
    assert_eq!(
        chosen(&mut w.rt, &k("b1", "perm-run")),
        "Always",
        "read again after permissions_changed"
    );
}

#[test]
fn connectors_may_run_their_read_only_tools_without_a_question() {
    let mut w = settings("b1");
    assert_eq!(
        chosen(&mut w.rt, &k("b1", "perm-connector")),
        "Read-only tools without asking"
    );
    assert!(shows(
        &mut w.rt,
        "A tool its connector marks read-only runs without a question once you have confirmed it under Add-ons. Every other tool asks."
    ));
    choose(&mut w, &k("b1", "perm-connector"), "Ask me");
    settle(&mut w.rt, |a| a.state.idle());
    native::window::rest(&mut w.rt);
    assert_eq!(chosen(&mut w.rt, &k("b1", "perm-connector")), "Ask me");
    press(&mut w, &k("b1", "perm-connector"));
    assert!(
        options_of(&mut w.rt, &k("b1", "perm-connector"))
            .contains(&"Read-only tools without asking".to_owned()),
        "a bot on Bate's own engine is offered it"
    );
}

#[test]
fn a_bot_on_an_agent_is_not_offered_read_only_tools_unless_it_has_them() {
    let mut w = settings("b3");
    assert_eq!(
        chosen(&mut w.rt, &k("b3", "perm-connector")),
        "Read-only tools without asking",
        "the made-up level is read-only, so it is shown as chosen"
    );
    choose(&mut w, &k("b3", "perm-connector"), "Ask me");
    settle(&mut w.rt, |a| a.state.idle());
    native::window::rest(&mut w.rt);
    press(&mut w, &k("b3", "perm-connector"));
    assert!(
        !options_of(&mut w.rt, &k("b3", "perm-connector"))
            .contains(&"Read-only tools without asking".to_owned())
    );
    assert!(shows(
        &mut w.rt,
        "An installed agent runs connector tools itself, so read-only tools without asking is not offered."
    ));
}

#[test]
fn a_refused_level_says_why_by_its_row() {
    let mut w = settings("b1");
    w.service
        .refuse("set_permission", "forbidden", "Not from this window.");
    choose(&mut w, &k("b1", "perm-write"), "Never");
    failed(&mut w, &k("b1", "perm-write"));
    assert!(shows(&mut w.rt, "Not from this window."));
    assert_eq!(
        chosen(&mut w.rt, &k("b1", "perm-write")),
        "Ask me",
        "nothing changed"
    );
}

#[test]
fn what_is_always_allowed_is_listed_and_a_grant_is_removed() {
    let mut w = settings("b1");
    assert!(shows(&mut w.rt, "ls -l"));
    assert!(shows(&mut w.rt, "notes/pears.md"));
    press(&mut w, &k("b1", "grant-0"));
    assert_eq!(
        the_request(&w, "delete_grant"),
        json!({"bot": "b1", "kind": "run", "target": "ls -l"})
    );
    settle(&mut w.rt, |a| {
        a.state
            .pages
            .value::<native::bot_settings_perms::Permissions>(&k("b1", "permissions"))
            .is_some_and(|p| p.grants.len() == 1)
    });
    native::window::rest(&mut w.rt);
    assert!(!shows(&mut w.rt, "ls -l"));
    press(&mut w, &k("b1", "grant-0"));
    settle(&mut w.rt, |a| {
        a.state
            .pages
            .value::<native::bot_settings_perms::Permissions>(&k("b1", "permissions"))
            .is_some_and(|p| p.grants.is_empty())
    });
    native::window::rest(&mut w.rt);
    assert!(shows(
        &mut w.rt,
        "Nothing yet. Choose Always on a question and it shows here."
    ));
}

#[test]
fn a_refused_removal_of_a_grant_says_why_in_the_group() {
    let mut w = settings("b1");
    w.service
        .refuse("delete_grant", "failed", "That grant is gone already.");
    press(&mut w, &k("b1", "grant-0"));
    failed(&mut w, &k("b1", "grants"));
    assert!(shows(&mut w.rt, "That grant is gone already."));
    assert!(shows(&mut w.rt, "ls -l"), "it is still listed");
}

#[test]
fn what_is_allowed_in_one_conversation_names_the_conversation_and_ends_with_it() {
    let mut w = settings("b1");
    assert!(has_key(&mut w.rt, "group-in-conversation"));
    assert!(shows(&mut w.rt, "notes/plums.md"));
    assert!(shows(
        &mut w.rt,
        " in “Plum jam, three ways”. It ends with that conversation."
    ));
    press(&mut w, &k("b1", "conversation-grant-0"));
    assert_eq!(
        the_request(&w, "delete_grant"),
        json!({"bot": "b1", "kind": "write", "target": "notes/plums.md", "conversation": "c-b1-plums"})
    );
    settle(&mut w.rt, |a| {
        a.state
            .pages
            .value::<native::bot_settings_perms::Permissions>(&k("b1", "permissions"))
            .is_some_and(|p| p.conversation_grants.is_empty())
    });
    native::window::rest(&mut w.rt);
    assert!(
        !has_key(&mut w.rt, "group-in-conversation"),
        "the group is there only while it has something"
    );
}

#[test]
fn the_approval_history_says_what_was_decided_and_by_whom() {
    let mut w = settings("b1");
    assert!(has_key(&mut w.rt, "group-history"));
    assert!(shows(&mut w.rt, "git status"));
    assert!(shows(&mut w.rt, "Allowed always, by a standing permission"));
    assert!(shows(&mut w.rt, "Denied once, from a paired device"));
    assert!(shows(&mut w.rt, "Removed always, in this window"));
    assert_eq!(
        the_request(&w, "list_approvals"),
        json!({"bot": "b1", "limit": 50})
    );
}

#[test]
fn a_history_that_does_not_match_its_record_is_said_so() {
    let mut w = settings("b1");
    assert!(!shows(&mut w.rt, "does not match its record"));
    w.service.answer(
        "list_approvals",
        json!({"chainOk": false, "entries": [
            {"id": 1, "at": 0, "kind": "run", "target": "ls", "decision": "allowed",
                "scope": "once", "answeredBy": "window"}]}),
    );
    w.service
        .send(json!({"type": "approvals_changed", "bot": "b1"}));
    settle(&mut w.rt, |a| {
        a.state
            .pages
            .value::<native::bot_settings_perms::Approvals>(&k("b1", "approvals"))
            .is_some_and(|p| !p.chain_ok)
    });
    native::window::rest(&mut w.rt);
    assert!(shows(&mut w.rt, "does not match its record"));
}

#[test]
fn a_conversation_with_no_title_yet_is_said_so() {
    let mut w = settings("b1");
    w.service.answer(
        "get_permissions",
        json!({"levels": {}, "grants": [], "blocked": [], "conversationGrants": [
            {"kind": "run", "target": "ls", "atMs": 0, "conversation": "c9", "title": ""}]}),
    );
    w.service
        .send(json!({"type": "permissions_changed", "bot": "b1"}));
    settle(&mut w.rt, |a| {
        a.state
            .pages
            .value::<native::bot_settings_perms::Permissions>(&k("b1", "permissions"))
            .is_some_and(|p| {
                p.conversation_grants
                    .first()
                    .is_some_and(|g| g.title.is_empty())
            })
    });
    native::window::rest(&mut w.rt);
    assert!(shows(
        &mut w.rt,
        " in a conversation with no title yet. It ends with that conversation."
    ));
}

#[test]
fn a_blocked_tool_is_unblocked_and_the_group_goes_when_none_is_left() {
    let mut w = settings("b1");
    assert!(shows(&mut w.rt, "docs__delete_page"));
    assert!(shows(
        &mut w.rt,
        ": not offered to the bot, and refused if called."
    ));
    press(&mut w, &k("b1", "unblock-0"));
    assert_eq!(
        the_request(&w, "block_tool"),
        json!({"bot": "b1", "tool": "docs__delete_page", "blocked": false})
    );
    settle(&mut w.rt, |a| {
        a.state
            .pages
            .value::<native::bot_settings_perms::Permissions>(&k("b1", "permissions"))
            .is_some_and(|p| p.blocked.is_empty())
    });
    native::window::rest(&mut w.rt);
    assert!(!has_key(&mut w.rt, "group-blocked"));
}

#[test]
fn a_refused_unblock_says_why_and_a_bot_on_an_agent_is_told_blocking_does_not_reach_it() {
    let mut w = settings("b3");
    assert!(shows(
        &mut w.rt,
        "This bot runs on an installed agent, which uses its connectors itself: blocking does not reach it."
    ));
    w.service
        .refuse("block_tool", "failed", "Cannot unblock it.");
    press(&mut w, &k("b3", "unblock-0"));
    failed(&mut w, &k("b3", "blocked"));
    assert!(shows(&mut w.rt, "Cannot unblock it."));
}

#[test]
fn the_secrets_are_listed_by_name_and_site_and_removed() {
    let mut w = settings("b1");
    assert!(shows(&mut w.rt, "portal-login"));
    assert!(shows(&mut w.rt, "portal.example.net"));
    assert!(shows(
        &mut w.rt,
        ". The bot types it there and never sees it."
    ));
    press(&mut w, &k("b1", "secret-0"));
    assert_eq!(
        the_request(&w, "remove_secret"),
        json!({"bot": "b1", "name": "portal-login"})
    );
    settle(&mut w.rt, |a| {
        a.state
            .pages
            .value::<native::bot_settings_perms::Secrets>(&k("b1", "secrets"))
            .is_some_and(|s| s.secrets.is_empty())
    });
    native::window::rest(&mut w.rt);
    assert!(shows(
        &mut w.rt,
        "Nothing yet. A bot asks for one in a card when a page needs a sign-in."
    ));
}

#[test]
fn a_refused_removal_of_a_secret_says_why_in_the_group() {
    let mut w = settings("b1");
    w.service
        .refuse("remove_secret", "forbidden", "Only the window may do that.");
    press(&mut w, &k("b1", "secret-0"));
    failed(&mut w, &k("b1", "secrets"));
    assert!(shows(&mut w.rt, "Only the window may do that."));
    assert!(shows(&mut w.rt, "portal-login"));
}

#[test]
fn the_whole_disk_is_switched_and_the_folder_limit_is_the_way_back() {
    let mut w = settings("b1");
    assert!(!on(&mut w, &k("b1", "disk")));
    press(&mut w, &k("b1", "disk"));
    assert_eq!(
        the_request(&w, "set_disk_access"),
        json!({"bot": "b1", "wholeDisk": true})
    );
    bot_is(&mut w, |b| b.whole_disk);
    saved(&mut w, &k("b1", "disk"));
    assert!(on(&mut w, &k("b1", "disk")));
    assert!(
        disabled(&mut w, &k("b1", "network")),
        "the host limit needs the folder limit"
    );
    assert!(shows(
        &mut w.rt,
        "Needs the folder limit: turn off the whole disk first."
    ));
    press(&mut w, &k("b1", "disk"));
    bot_is(&mut w, |b| !b.whole_disk);
    let all = requests_waiting(&w, "set_disk_access", 2);
    assert_eq!(all[1], json!({"bot": "b1", "wholeDisk": false}));
}

#[test]
fn the_host_limit_is_switched_on_with_no_hosts_and_its_hosts_are_saved_one_to_a_line() {
    let mut w = settings("b1");
    assert!(!has_key(&mut w.rt, &k("b1", "hosts")));
    press(&mut w, &k("b1", "network"));
    assert_eq!(
        the_request(&w, "set_network"),
        json!({"bot": "b1", "hosts": []})
    );
    bot_is(&mut w, |b| b.network.is_some());
    assert!(
        has_key(&mut w.rt, &k("b1", "hosts")),
        "the hosts' box is there"
    );
    assert!(shows(&mut w.rt, "Hosts"));
    assert!(shows(
        &mut w.rt,
        "One host per line: example.com, *.example.com (its subdomains), 10.0.0.5:8080. Without a port, 80 and 443. The hosts of the bot's project are added. A tool that ignores the proxy Bate sets cannot connect. The bot's model is reached as before. Needs the folder limit (not the whole disk)."
    ));
    // The whole disk and the web search are off while commands reach only some hosts.
    assert!(disabled(&mut w, &k("b1", "disk")));
    assert!(disabled(&mut w, &k("b1", "search")));
    assert!(!on(&mut w, &k("b1", "search")));
    assert!(shows(
        &mut w.rt,
        "Off while commands reach only some hosts."
    ));
    replace(
        &mut w,
        &k("b1", "hosts"),
        "updates.example.net\n*.docs.example.net, 10.0.0.5:8080",
    );
    press(&mut w, &k("b1", "save-hosts"));
    let all = requests_waiting(&w, "set_network", 2);
    assert_eq!(
        all[1],
        json!({"bot": "b1", "hosts": ["updates.example.net", "*.docs.example.net", "10.0.0.5:8080"]})
    );
    bot_is(&mut w, |b| b.network.as_ref().is_some_and(|n| n.len() == 3));
    saved(&mut w, &k("b1", "hosts"));
    assert_eq!(
        node(&mut w, &k("b1", "hosts"))["value"],
        "updates.example.net\n*.docs.example.net\n10.0.0.5:8080"
    );
    // Off again: any host.
    press(&mut w, &k("b1", "network"));
    let all = requests_waiting(&w, "set_network", 3);
    assert_eq!(all[2], json!({"bot": "b1", "hosts": null}));
    bot_is(&mut w, |b| b.network.is_none());
    assert!(!has_key(&mut w.rt, &k("b1", "hosts")));
}

#[test]
fn a_bot_that_has_hosts_shows_them_and_a_refused_save_of_them_says_why() {
    let mut w = settings("b5");
    assert_eq!(
        node(&mut w, &k("b5", "hosts"))["value"],
        "updates.example.net\n*.docs.example.net"
    );
    w.service
        .refuse("set_network", "failed", "A host is not valid.");
    replace(&mut w, &k("b5", "hosts"), "not a host!");
    press(&mut w, &k("b5", "save-hosts"));
    failed(&mut w, &k("b5", "hosts"));
    assert!(shows(&mut w.rt, "A host is not valid."));
    assert_eq!(node(&mut w, &k("b5", "hosts"))["value"], "not a host!");
}

#[test]
fn a_refused_switch_says_why_by_its_row() {
    let mut w = settings("b1");
    w.service
        .refuse("set_disk_access", "failed", "No disk for you.");
    press(&mut w, &k("b1", "disk"));
    failed(&mut w, &k("b1", "disk"));
    assert!(shows(&mut w.rt, "No disk for you."));
    assert!(!on(&mut w, &k("b1", "disk")));
}

#[test]
fn the_web_search_is_switched_and_says_where_it_runs() {
    let mut w = settings("b1");
    assert!(on(&mut w, &k("b1", "search")), "Maple has it on");
    assert!(shows(&mut w.rt, "The search runs at ChatGPT."));
    press(&mut w, &k("b1", "search"));
    assert_eq!(
        the_request(&w, "set_bot"),
        json!({"bot": "b1", "webSearch": false})
    );
    bot_is(&mut w, |b| !b.web_search);
    saved(&mut w, &k("b1", "search"));
    assert!(!on(&mut w, &k("b1", "search")));
}

#[test]
fn without_the_chatgpt_sign_in_the_search_says_it_needs_it() {
    let mut w = settings("b1");
    w.service.answer("get_chatgpt", json!({"signedIn": false}));
    w.service.send(json!({"type": "chatgpt_changed"}));
    settle(&mut w.rt, |a| {
        a.state
            .pages
            .get(&k("b1", "chatgpt"))
            .is_some_and(|c| c["signedIn"] == false)
    });
    native::window::rest(&mut w.rt);
    assert!(shows(
        &mut w.rt,
        "Needs the ChatGPT sign-in: this bot runs on the model server, which has no search."
    ));
}

#[test]
fn the_engine_is_the_bots_own_or_an_installed_agent_and_picking_one_saves_its_command() {
    let mut w = settings("b1");
    let engine = k("b1", "engine");
    assert_eq!(chosen(&mut w.rt, &engine), "Bate's own engine");
    press(&mut w, &engine);
    assert_eq!(
        options_of(&mut w.rt, &engine),
        [
            "Bate's own engine",
            "Claude Code on this Mac, with your own Claude plan",
            "Scout agent",
            "Other…"
        ]
    );
    assert!(w.rt.key_down(&KeyEvent::new("Escape")));
    native::window::rest(&mut w.rt);
    choose(&mut w, &engine, "Scout agent");
    assert_eq!(
        the_request(&w, "set_agent"),
        json!({"bot": "b1", "command": ["scout-agent", "--acp"]})
    );
    bot_is(&mut w, |b| b.agent.is_some());
    saved(&mut w, &k("b1", "agent"));
    assert_eq!(chosen(&mut w.rt, &engine), "Scout agent");
    assert!(
        shows(&mut w.rt, "/usr/local/bin/scout-agent"),
        "its program is shown"
    );
    choose(&mut w, &engine, "Bate's own engine");
    let all = requests_waiting(&w, "set_agent", 2);
    assert_eq!(all[1], json!({"bot": "b1", "command": null}));
    bot_is(&mut w, |b| b.agent.is_none());
}

#[test]
fn a_list_opens_on_the_side_that_has_the_room() {
    let mut w = settings("b1");
    let key = k("b1", "check");
    let list_key = format!("{key}:list");
    let (_, window_h) = w.rt.size();
    let to = |w: &mut World, y: f32| {
        let at = by_key(&mut w.rt, &key).y;
        assert!(w.rt.scroll_by("bot-settings", 0.0, at - y));
        native::window::rest(&mut w.rt);
        by_key(&mut w.rt, &key)
    };
    // The check is low in the window: there is no room under it, so its list is above it.
    let check = to(&mut w, window_h - 60.0);
    press(&mut w, &key);
    let list = by_key(&mut w.rt, &list_key);
    assert!(list.y + list.h <= check.y + 0.01, "above the select");
    assert!(list.y >= 0.0, "inside the window");
    assert!(w.rt.key_down(&KeyEvent::new("Escape")));
    native::window::rest(&mut w.rt);
    // Scrolled up the window, it has the room: the list is under it.
    let check = to(&mut w, 200.0);
    assert!(
        check.y + check.h + 208.0 < window_h,
        "room under it: {check:?}"
    );
    press(&mut w, &key);
    let list = by_key(&mut w.rt, &list_key);
    assert!(list.y >= check.y + check.h - 0.01, "under the select");
}

#[test]
fn another_command_is_typed_and_saved_as_words() {
    let mut w = settings("b1");
    assert!(!has_key(&mut w.rt, &k("b1", "agent")));
    choose(&mut w, &k("b1", "engine"), "Other…");
    assert_eq!(chosen(&mut w.rt, &k("b1", "engine")), "Other…");
    assert!(
        requests_of(&w.service, "set_agent").is_empty(),
        "Other… saves nothing yet"
    );
    assert!(shows(&mut w.rt, "Command"));
    assert!(shows(
        &mut w.rt,
        "The program, then its arguments. It uses its own login, model and tools. To connect \
         Claude Code this way, it must start claude-agent-acp 0.108.0 or newer: an older one shows \
         your secrets to other programs on this Mac, and Bate cannot recognise every command that \
         starts one."
    ));
    type_into(&mut w, &k("b1", "agent"), "  my-agent   --stdio  --fast ");
    press(&mut w, &k("b1", "save-agent"));
    assert_eq!(
        the_request(&w, "set_agent"),
        json!({"bot": "b1", "command": ["my-agent", "--stdio", "--fast"]})
    );
    bot_is(&mut w, |b| b.agent.is_some());
    saved(&mut w, &k("b1", "agent"));
    // It is none of the listed agents: it stays Other, with its command.
    assert_eq!(chosen(&mut w.rt, &k("b1", "engine")), "Other…");
    assert_eq!(
        node(&mut w, &k("b1", "agent"))["value"],
        "my-agent --stdio --fast"
    );
    // An empty command is Bate's own engine.
    replace(&mut w, &k("b1", "agent"), "");
    press(&mut w, &k("b1", "save-agent"));
    let all = requests_waiting(&w, "set_agent", 2);
    assert_eq!(all[1], json!({"bot": "b1", "command": null}));
    bot_is(&mut w, |b| b.agent.is_none());
}

#[test]
fn a_refused_command_says_why_by_its_box() {
    let mut w = settings("b1");
    choose(&mut w, &k("b1", "engine"), "Other…");
    w.service
        .refuse("set_agent", "failed", "That program is not here.");
    type_into(&mut w, &k("b1", "agent"), "missing-agent");
    press(&mut w, &k("b1", "save-agent"));
    failed(&mut w, &k("b1", "agent"));
    assert!(shows(&mut w.rt, "That program is not here."));
}

#[test]
fn a_bot_on_an_agent_shows_which_and_what_is_not_installed_with_its_install_command() {
    let mut w = settings("b3");
    assert_eq!(chosen(&mut w.rt, &k("b3", "engine")), "Scout agent");
    assert!(shows(&mut w.rt, "/usr/local/bin/scout-agent"));
    assert!(shows(&mut w.rt, "Other agent (not installed)"));
    assert!(shows(&mut w.rt, "install-other-agent --global"));
    assert!(shows(
        &mut w.rt,
        "Bate looks again each time these settings are opened."
    ));
    assert!(has_key(
        &mut w.rt,
        &format!("copy-{}", k("b3", "install-0"))
    ));
}

#[test]
fn an_adapter_with_an_update_asks_what_it_would_fetch_and_installs_it() {
    let mut w = settings("b3");
    assert!(shows(&mut w.rt, "Scout agent adapter, installed by Bate"));
    assert!(shows(&mut w.rt, "Version 0.4.0."));
    press(&mut w, &k("b3", "adapter-check-scout-agent"));
    assert_eq!(
        the_request(&w, "preview_agent"),
        json!({"name": "scout-agent"})
    );
    settle(&mut w.rt, |a| {
        a.state.pages.get(&k("b3", "preview-scout-agent")).is_some()
    });
    native::window::rest(&mut w.rt);
    for words in [
        "Update the Scout agent adapter",
        "Lets Bate run Scout's agent program.",
        "Made by",
        "Another party's program, not Bate's. Its page: https://example.net/scout-agent",
        "What it is",
        "Version 0.4.1: 3 packages, 4.0 MiB to download from registry.example.net.",
        "Each package is checked against the size and checksum Bate lists for it. No install script is run.",
        "It runs on the Node.js you have: 22.1.0, /usr/local/bin/node.",
        "What it may do",
        "It runs on this Mac, with your access, whenever a bot uses this agent.",
        "It goes in Bate's own folder, not in your global packages.",
    ] {
        assert!(shows(&mut w.rt, words), "the sheet says `{words}`");
    }
    press(&mut w, &k("b3", "adapter-go"));
    assert_eq!(
        the_request(&w, "install_agent"),
        json!({"name": "scout-agent", "version": "0.4.1"})
    );
    // The sheet closes and the list of agents is asked for again, with Bate's copy as it is now.
    settle(&mut w.rt, |a| {
        a.bot_settings.ask.is_none()
            && a.state
                .pages
                .get(&k("b3", "agents"))
                .is_some_and(|f| f["agents"][0]["adapter"]["version"] == "0.4.1")
    });
    native::window::rest(&mut w.rt);
    assert!(shows(&mut w.rt, "Version 0.4.1."));
    assert!(!shows(&mut w.rt, "Update the Scout agent adapter"));
    // Nothing newer is listed: a check says so, and opens nothing.
    press(&mut w, &k("b3", "adapter-check-scout-agent"));
    settle(&mut w.rt, |a| {
        a.state
            .pages
            .value::<native::bot_settings_engine::Preview>(&k("b3", "preview-scout-agent"))
            .is_some_and(|p| !p.update)
    });
    native::window::rest(&mut w.rt);
    assert!(shows(
        &mut w.rt,
        "Up to date: version 0.4.1 is the newest listed."
    ));
    assert!(!has_key(&mut w.rt, &k("b3", "adapter-sheet")));
}

#[test]
fn an_adapter_is_removed_after_the_sheet_asks() {
    let mut w = settings("b3");
    press(&mut w, &k("b3", "adapter-remove-scout-agent"));
    assert!(shows(&mut w.rt, "Remove the Scout agent adapter"));
    assert!(shows(
        &mut w.rt,
        "This deletes Bate's copy, in Bate's own folder. A copy you installed yourself is not touched. A bot set to this agent cannot start until an adapter is installed again."
    ));
    assert!(requests_of(&w.service, "remove_agent").is_empty());
    press(&mut w, &k("b3", "adapter-cancel"));
    assert!(!has_key(&mut w.rt, &k("b3", "adapter-sheet")));
    press(&mut w, &k("b3", "adapter-remove-scout-agent"));
    press(&mut w, &k("b3", "adapter-go"));
    assert_eq!(
        the_request(&w, "remove_agent"),
        json!({"name": "scout-agent"})
    );
    settle(&mut w.rt, |a| {
        a.bot_settings.ask.is_none()
            && a.state
                .pages
                .get(&k("b3", "agents"))
                .is_some_and(|f| f["agents"][0]["adapter"]["version"].is_null())
    });
    native::window::rest(&mut w.rt);
    // It can be installed again.
    assert!(!shows(&mut w.rt, "Scout agent adapter, installed by Bate"));
    assert!(!has_key(&mut w.rt, &k("b3", "adapter-check-scout-agent")));
    assert!(has_key(&mut w.rt, &k("b3", "adapter-install-scout-agent")));
}

#[test]
fn an_adapter_that_cannot_run_here_says_why_and_cannot_be_installed() {
    let mut w = settings("b3");
    press(&mut w, &k("b3", "adapter-install-other-agent"));
    settle(&mut w.rt, |a| {
        a.state.pages.get(&k("b3", "preview-other-agent")).is_some()
    });
    native::window::rest(&mut w.rt);
    assert!(shows(&mut w.rt, "Install the Other agent adapter"));
    assert!(shows(
        &mut w.rt,
        "It needs Node.js 20 or newer, which Bate does not install."
    ));
    assert!(shows(&mut w.rt, "Node.js 20 or newer is not on this Mac."));
    assert!(disabled(&mut w, &k("b3", "adapter-go")));
    press(&mut w, &k("b3", "adapter-cancel"));
    assert!(!has_key(&mut w.rt, &k("b3", "adapter-sheet")));
}

#[test]
fn a_refused_install_stays_in_the_sheet_with_the_reason() {
    let mut w = settings("b3");
    press(&mut w, &k("b3", "adapter-check-scout-agent"));
    settle(&mut w.rt, |a| {
        a.state.pages.get(&k("b3", "preview-scout-agent")).is_some()
    });
    native::window::rest(&mut w.rt);
    w.service
        .refuse("install_agent", "failed", "The download failed.");
    press(&mut w, &k("b3", "adapter-go"));
    failed(&mut w, &k("b3", "adapter"));
    assert!(shows(&mut w.rt, "The download failed."));
    assert!(
        has_key(&mut w.rt, &k("b3", "adapter-sheet")),
        "the sheet stays"
    );
}

#[test]
fn what_cannot_be_looked_at_says_why_by_the_adapters_row() {
    let mut w = settings("b3");
    w.service
        .refuse("preview_agent", "failed", "The list is not reachable.");
    press(&mut w, &k("b3", "adapter-check-scout-agent"));
    settle(&mut w.rt, |a| {
        a.state
            .pages
            .error(&k("b3", "preview-scout-agent"))
            .is_some()
    });
    native::window::rest(&mut w.rt);
    assert!(shows(&mut w.rt, "The list is not reachable."));
    assert!(!has_key(&mut w.rt, &k("b3", "adapter-sheet")));
    // It was said of that look: another press, even one that is taken back, is past it.
    press(&mut w, &k("b3", "adapter-remove-scout-agent"));
    press(&mut w, &k("b3", "adapter-cancel"));
    assert!(!shows(&mut w.rt, "The list is not reachable."));
}

/// b3's Settings where the scout agent was found as `command` with `adapter`, and the list has
/// `listed`.
fn scout_with(command: Value, adapter: Value, listed: &str) -> World {
    let preview = json!({"name": "scout-agent", "version": listed,
        "installedVersion": adapter["version"], "update": listed == "0.5.0"});
    settings_where("b3", |service| {
        service.answer(
            "list_agents",
            json!({"agents": [{"label": "Scout agent", "command": command,
                "path": "/opt/tools/scout-agent", "adapter": adapter}], "missing": []}),
        );
        service.answer("preview_agent", preview);
    })
}

fn check_scout(w: &mut World) {
    press(w, &k("b3", "adapter-check-scout-agent"));
    settle(&mut w.rt, |a| {
        a.state.pages.get(&k("b3", "preview-scout-agent")).is_some() && a.state.idle()
    });
    rest(&mut w.rt);
}

const OLDER: &str = "Version 0.4.0. It is older than the one this Bate was tested with, 0.5.0.";

fn older() -> Value {
    json!({"name": "scout-agent", "version": "0.4.0", "used": true, "olderThan": "0.5.0"})
}

#[test]
fn an_older_adapter_is_said_to_be_older_until_a_check_finds_none_newer() {
    let mut w = scout_with(json!(["scout-agent"]), older(), "0.4.0");
    assert!(shows(&mut w.rt, OLDER));
    assert!(!shows(&mut w.rt, "Update…"));
    assert!(requests_of(&w.service, "preview_agent").is_empty());
    check_scout(&mut w);
    let none = "Version 0.4.0. No newer version is listed yet.";
    assert!(shows(&mut w.rt, none));
    assert!(!has_key(&mut w.rt, &k("b3", "adapter-sheet")));
    // The reminder does not come back for another button of the row.
    press(&mut w, &k("b3", "adapter-remove-scout-agent"));
    press(&mut w, &k("b3", "adapter-cancel"));
    assert!(shows(&mut w.rt, none));
    assert!(!shows(&mut w.rt, "Update…"));
}

#[test]
fn an_older_adapter_can_be_updated_once_the_list_has_a_newer_one() {
    let mut w = scout_with(json!(["scout-agent"]), older(), "0.5.0");
    check_scout(&mut w);
    assert!(shows(&mut w.rt, "Update the Scout agent adapter"));
    press(&mut w, &k("b3", "adapter-cancel"));
    assert!(shows(
        &mut w.rt,
        "Version 0.4.0. Version 0.5.0 is newer and can be installed."
    ));
    assert!(shows(&mut w.rt, "Update…"));
}

#[test]
fn an_older_list_offers_nothing_for_a_newer_adapter() {
    let newer = json!({"name": "scout-agent", "version": "0.6.0", "used": true});
    let mut w = scout_with(json!(["scout-agent"]), newer, "0.4.0");
    check_scout(&mut w);
    assert!(shows(
        &mut w.rt,
        "Version 0.6.0. Up to date: the newest listed is 0.4.0, which is older."
    ));
    assert!(!has_key(&mut w.rt, &k("b3", "adapter-sheet")));
    assert!(!shows(&mut w.rt, "Update…"));
}

#[test]
fn a_persons_own_adapter_is_theirs_to_update() {
    let theirs = "Bate does not update yours: you do, the way you installed it.";
    let none = json!({"name": "scout-agent", "version": null, "used": false});
    let mut w = scout_with(json!(["scout-agent"]), none.clone(), "0.5.0");
    assert!(shows(&mut w.rt, "Scout agent adapter, your own"));
    assert!(shows(
        &mut w.rt,
        &format!("/opt/tools/scout-agent {theirs}")
    ));
    assert!(!has_key(&mut w.rt, &k("b3", "adapter-install-scout-agent")));

    // With an old copy of Bate's beside it: only that one can be removed.
    let mut both = older();
    both["used"] = json!(false);
    let mut w = scout_with(json!(["scout-agent"]), both, "0.5.0");
    assert!(shows(
        &mut w.rt,
        &format!(
            "Version 0.4.0. Your own copy comes first on the PATH, so this one is not used. {theirs}"
        )
    ));
    assert!(!has_key(&mut w.rt, &k("b3", "adapter-check-scout-agent")));
    assert!(has_key(&mut w.rt, &k("b3", "adapter-remove-scout-agent")));

    // The agent without any adapter is not an adapter of their own.
    let mut w = scout_with(json!(["cli", "scout-agent"]), none, "0.5.0");
    assert!(!shows(&mut w.rt, "Scout agent adapter, your own"));
    assert!(has_key(&mut w.rt, &k("b3", "adapter-install-scout-agent")));
}

#[test]
fn the_engine_group_has_its_rows_even_when_the_agents_cannot_be_listed() {
    let service = Fixture::start(Data::sample());
    install(&service);
    service.refuse("list_agents", "failed", "No list.");
    let app = App::new(
        Bridge::start(service.socket().to_path_buf()),
        Zone::Fixed(0),
        Some(picture_now()),
        Some("b1"),
    );
    let mut rt = runtime(app, (1180.0, 760.0), 1.0, false);
    settle(&mut rt, native::window::picture_ready);
    let mut w = World { rt, service };
    go_page(&mut w, SETTINGS_PAGE);
    settle(&mut w.rt, |a| {
        a.state.pages.fetched(&k("b1", "agents")).is_some()
    });
    native::window::rest(&mut w.rt);
    assert!(has_key(&mut w.rt, "group-engine"));
    assert!(shows(&mut w.rt, "Bate's own engine"));
}

#[test]
fn the_model_server_picker_shows_changes_and_clears_the_saved_profile() {
    let service = Fixture::start(Data::sample());
    install(&service);
    service.change(|data| {
        let bot = data.bots.iter_mut().find(|b| b["id"] == "b1").unwrap();
        bot["providerId"] = json!("local");
    });
    service.answer(
        "list_providers",
        json!({"providers": [
            {"id": "local", "name": "Local server", "url": "http://127.0.0.1:1234/v1",
                "defaultModel": "model-one", "hasKey": true},
            {"id": "staging", "name": "Staging server", "url": "https://models.example.net/v1",
                "defaultModel": null, "hasKey": false}
        ]}),
    );
    let app = App::new(
        Bridge::start(service.socket().to_path_buf()),
        Zone::Fixed(0),
        Some(picture_now()),
        Some("b1"),
    );
    let mut rt = runtime(app, (1180.0, 760.0), 1.0, false);
    settle(&mut rt, native::window::picture_ready);
    let mut w = World { rt, service };
    go_page(&mut w, SETTINGS_PAGE);
    settle(&mut w.rt, |a| a.state.idle());
    native::window::rest(&mut w.rt);

    let picker = k("b1", "provider-profile");
    assert_eq!(chosen(&mut w.rt, &picker), "Local server (model-one)");

    choose(&mut w, &picker, "Staging server");
    settle(&mut w.rt, |a| a.state.idle());
    let sent = |w: &World| {
        requests_of(&w.service, "set_bot_provider")
            .iter()
            .map(fields)
            .collect::<Vec<_>>()
    };
    let staging = json!({"bot": "b1", "providerId": "staging"});
    assert_eq!(sent(&w), std::slice::from_ref(&staging));
    bot_is(&mut w, |b| b.provider_id.as_deref() == Some("staging"));
    assert_eq!(chosen(&mut w.rt, &picker), "Staging server");

    choose(&mut w, &picker, "Default");
    settle(&mut w.rt, |a| a.state.idle());
    assert_eq!(
        sent(&w),
        [staging, json!({"bot": "b1", "providerId": null})]
    );
    bot_is(&mut w, |b| b.provider_id.is_none());
    assert_eq!(chosen(&mut w.rt, &picker), "Default");
}

#[test]
fn an_export_names_where_the_file_is_and_what_to_look_at_before_sharing_it() {
    let mut w = settings("b1");
    assert!(!on(&mut w, &k("b1", "export-notes")));
    press(&mut w, &k("b1", "export-notes"));
    assert!(on(&mut w, &k("b1", "export-notes")));
    press(&mut w, &k("b1", "export"));
    assert_eq!(
        the_request(&w, "export_bot"),
        json!({"bot": "b1", "notes": true})
    );
    saved(&mut w, &k("b1", "export"));
    assert!(shows(&mut w.rt, "Saved to "));
    assert!(shows(&mut w.rt, "/exports/bate-bot-maple.batebot"));
    assert!(shows(
        &mut w.rt,
        "Before you share it, check these commands for keys:"
    ));
    assert!(shows(&mut w.rt, "tracker"));
    assert!(shows(&mut w.rt, "tracker-mcp --stdio"));
    // Without the notes.
    press(&mut w, &k("b1", "export-notes"));
    press(&mut w, &k("b1", "export"));
    let all = requests_waiting(&w, "export_bot", 2);
    assert_eq!(all[1], json!({"bot": "b1", "notes": false}));
}

#[test]
fn a_refused_export_says_why_by_its_button() {
    let mut w = settings("b1");
    w.service
        .refuse("export_bot", "failed", "There is no room for the file.");
    press(&mut w, &k("b1", "export"));
    failed(&mut w, &k("b1", "export"));
    assert!(shows(&mut w.rt, "There is no room for the file."));
    assert!(!shows(&mut w.rt, "Saved to "));
}

#[test]
fn delete_asks_first_and_cancel_asks_nothing_of_the_service() {
    let mut w = settings("b1");
    assert!(shows(&mut w.rt, "Its folder moves to the Trash."));
    assert!(!has_key(&mut w.rt, &k("b1", "confirm")));
    press(&mut w, &k("b1", "delete"));
    assert!(has_key(&mut w.rt, &k("b1", "confirm")));
    assert!(shows(&mut w.rt, "Delete this bot?"));
    assert!(shows(
        &mut w.rt,
        "Remove Maple from Bate and move its folder to the Trash?"
    ));
    press(&mut w, &k("b1", "delete-cancel"));
    assert!(!has_key(&mut w.rt, &k("b1", "confirm")));
    assert!(requests_of(&w.service, "delete_bot").is_empty());
}

#[test]
fn delete_removes_the_bot_and_the_window_has_no_bot_open() {
    let mut w = settings("b1");
    press(&mut w, &k("b1", "delete"));
    press(&mut w, &k("b1", "delete-go"));
    assert_eq!(the_request(&w, "delete_bot"), json!({"bot": "b1"}));
    settle(&mut w.rt, |a| {
        a.screen == Screen::Chat && a.state.open.is_none()
    });
    settle(&mut w.rt, |a| !a.state.bots.iter().any(|b| b.id == "b1"));
    native::window::rest(&mut w.rt);
    assert!(shows(&mut w.rt, "Choose a bot or a project."));
    assert!(
        !has_key(&mut w.rt, "bot-b1"),
        "its row is gone from the sidebar"
    );
}

#[test]
fn a_delete_is_done_when_its_reply_and_the_list_without_the_bot_are_taken_in_together() {
    // The reply and the list that `bots_changed` asked for come in one go (a loaded machine reads
    // them together): the bot is no longer in the list when the window looks at the reply.
    let mut w = settings("b1");
    w.rt.update(|app, act| {
        let id = k("b1", "delete");
        app.state.pages.saves.start(&id);
        app.state.pages.saves.done(&id, json!({}));
        app.state.bots.retain(|b| b.id != "b1");
        app.take_in(act);
    });
    native::window::rest(&mut w.rt);
    assert_eq!(w.rt.state().screen, Screen::Chat);
    assert!(w.rt.state().state.open.is_none());
}

#[test]
fn a_refused_delete_says_why_in_the_question_and_keeps_the_bot() {
    let mut w = settings("b1");
    w.service.refuse("delete_bot", "failed", "It is working.");
    press(&mut w, &k("b1", "delete"));
    press(&mut w, &k("b1", "delete-go"));
    failed(&mut w, &k("b1", "delete"));
    assert!(shows(&mut w.rt, "It is working."));
    assert!(
        has_key(&mut w.rt, &k("b1", "confirm")),
        "the question stays"
    );
    assert_eq!(w.rt.state().screen, Screen::BotSettings);
    assert!(w.rt.state().bot().is_some());
}

#[test]
fn the_icons_are_the_pages_and_a_bots_face_draws_the_one_it_has() {
    assert_eq!(native::avatars::names().count(), 25);
    for name in [
        "bot", "search", "pen", "code", "terminal", "folder", "compass", "brain", "book", "bug",
        "chart", "data", "globe", "shield", "wrench", "rocket", "flask", "mail", "calendar",
        "camera", "music", "sprout", "leaf", "zap", "key",
    ] {
        assert!(native::avatars::has(name), "the icon {name}");
    }
    assert!(
        !native::avatars::has("constructor"),
        "an avatar is data from a bot file"
    );
    // Maple has an icon: its row says no letter. Wren (b5) has the mail icon; Sedge has none, and shows its letter.
    let mut w = settings("b1");
    let tree = w.rt.tree();
    let letters_of = |key: &str| {
        let row = find(&tree, &|n| n["key"] == key).expect("a row");
        let mut out = Vec::new();
        fn walk(n: &Value, out: &mut Vec<String>) {
            if let Some(t) = n["text"].as_str() {
                out.push(t.to_owned());
            }
            for c in n["children"].as_array().into_iter().flatten() {
                walk(c, out);
            }
        }
        walk(row, &mut out);
        out
    };
    assert!(
        !letters_of("bot-b1").contains(&"M".to_owned()),
        "an icon, not a letter"
    );
    assert!(
        letters_of("bot-b6").contains(&"S".to_owned()),
        "no icon: the first letter"
    );
}

/// The pictures of the screen, in the light and the dark appearance, against the goldens.
mod pictures {
    use super::support::run_script;

    fn pictures(name: &str) {
        // The goldens of an area's scripts are with all the others.
        run_script(
            &format!("bot-settings/{name}"),
            &["--bot-settings", "--snapshots", "tests/snapshots"],
        );
    }

    #[test]
    fn the_top_looks_as_it_did() {
        pictures("look");
    }

    #[test]
    fn the_list_of_the_parts_looks_as_it_did() {
        pictures("parts");
    }

    #[test]
    fn the_check_and_the_tokens_look_as_they_did() {
        pictures("check");
    }

    #[test]
    fn the_checks_select_looks_as_it_did() {
        pictures("select");
    }

    #[test]
    fn what_the_bot_may_do_looks_as_it_did() {
        pictures("permissions");
    }

    #[test]
    fn the_secrets_the_files_and_the_engine_look_as_they_did() {
        pictures("secrets");
    }

    #[test]
    fn a_bot_with_hosts_looks_as_it_did() {
        pictures("hosts");
    }

    #[test]
    fn the_end_looks_as_it_did() {
        pictures("end");
    }

    #[test]
    fn a_bot_on_an_agent_looks_as_it_did() {
        pictures("agent");
    }

    #[test]
    fn a_paused_bot_looks_as_it_did() {
        pictures("paused");
    }

    #[test]
    fn the_browser_looks_as_it_did() {
        pictures("browser");
    }

    #[test]
    fn an_export_looks_as_it_did() {
        pictures("export");
    }

    #[test]
    fn the_sheet_of_an_adapter_looks_as_it_did() {
        pictures("adapter");
    }

    #[test]
    fn the_question_before_removing_an_adapter_looks_as_it_did() {
        pictures("remove");
    }

    #[test]
    fn the_question_before_a_delete_looks_as_it_did() {
        pictures("delete");
    }
}

#[test]
fn the_question_before_a_delete_is_the_kit_dialog() {
    let mut w = settings("b1");
    press(&mut w, &k("b1", "delete"));
    for part in ["scrim", "title"] {
        let key = format!("{}:{part}", k("b1", "confirm"));
        assert!(has_key(&mut w.rt, &key), "no {key}");
    }
}

#[test]
fn the_engine_says_the_disk_and_who_decides_first_and_the_rest_when_asked() {
    let mut w = settings("b1");
    w.rt.update(|app, _| {
        app.state.bots[0].agent = Some(vec!["codex-acp".to_owned()]);
        app.state.bots[0].whole_disk = true;
    });
    w.rt.finish_rows();
    let first = "This installed agent runs with your whole disk, with no Seatbelt or network \
        confinement. Unless your Codex settings already allow it, Codex asks Bate before it \
        changes a file or lets a command use the network; this bot's permissions then decide. It \
        reads without asking.";
    assert!(shows(&mut w.rt, first), "{:#?}", texts(&mut w.rt));
    let held_back = |w: &mut World| {
        texts(&mut w.rt)
            .iter()
            .any(|t| t.contains("Plan mode is only an instruction"))
    };
    assert!(!held_back(&mut w), "the rest is closed");
    let in_sight = |w: &mut World, said: &str| texts(&mut w.rt).iter().any(|t| t.contains(said));
    assert!(in_sight(&mut w, "Its file changes have no Undo."));
    press(&mut w, &format!("{}/summary", k("b1", "engine-more")));
    w.rt.finish_rows();
    assert!(held_back(&mut w));

    w.rt.update(|app, _| {
        app.state.bots[0].agent = Some(vec!["cli".to_owned(), "codex".to_owned()]);
    });
    press(&mut w, &format!("{}/summary", k("b1", "engine-more")));
    w.rt.finish_rows();
    assert!(!held_back(&mut w), "the rest is closed again");
    assert!(in_sight(
        &mut w,
        "Codex runs here without your own network and extra-folder settings."
    ));
    assert!(in_sight(&mut w, "Its file changes have no Undo."));
}

#[test]
fn a_part_chosen_from_the_headers_list_comes_into_sight() {
    let mut w = settings("b1");
    let height = w.rt.tree()["rect"]["h"].as_f64().unwrap_or(760.0);
    assert!(f64::from(by_key(&mut w.rt, "group-export").y) > height);
    press(&mut w, "bot-settings-parts");
    press(&mut w, "bot-settings-jump-export");
    assert!(!has_key(&mut w.rt, "bot-settings-jump-export"), "it closes");
    assert!(f64::from(by_key(&mut w.rt, "group-export").y) < height);
    assert_eq!(
        w.rt.focused().map(|k| k.as_str().to_owned()).as_deref(),
        Some("group-export"),
        "Tab goes on inside the group"
    );
}

#[test]
fn opening_web_pages_is_set_and_listed_in_words_for_a_bot_on_an_installed_agent() {
    let mut w = settings("b1");
    w.service
        .change(|d| d.bots[0]["agent"] = json!(["codex-acp"]));
    w.service.answer(
        "get_permissions",
        json!({"levels": {"browser_read": "ask"}, "blocked": [], "conversationGrants": [],
            "grants": [{"kind": "browser_read", "target": "site:example.com", "atMs": 0}]}),
    );
    w.rt.update(|app, _| app.state.bots[0].agent = Some(vec!["codex-acp".to_owned()]));
    w.service
        .send(json!({"type": "permissions_changed", "bot": "b1"}));
    settle(&mut w.rt, |a| {
        a.state
            .pages
            .value::<native::bot_settings_perms::Permissions>(&k("b1", "permissions"))
            .is_some_and(|p| !p.grants.is_empty())
    });
    native::window::rest(&mut w.rt);
    assert!(shows(&mut w.rt, "Open web pages"));
    assert!(shows(&mut w.rt, "example.com"));
    assert!(!shows(&mut w.rt, "site:example.com"));
}
