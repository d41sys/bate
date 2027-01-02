//! A bot's Settings, through the window on the made-up service: every group of the page, in its
//! order and its words, and every change it makes: the request the service gets (command and
//! fields), and what the window then shows (Saved, why not, the new state).

#![cfg(feature = "gui")]

mod bot_settings_world;
mod support;

use bot_settings_world::*;
use native::app::{App, picture_now};
use native::bot_settings_made_up::install;
use native::bridge::Bridge;
use native::fixture::{Data, Fixture};
use native::window::{runtime, settle};
use native::zone::Zone;
use serde_json::json;
use support::*;
use weft::KeyEvent;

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

#[test]
fn what_is_typed_while_the_form_is_saved_stays() {
    let mut w = settings("b1");
    replace(&mut w, &k("b1", "instructions"), "Be brief.");
    w.service.hold("set_bot");
    press(&mut w, &k("b1", "save"));
    sent(&w, |r| r["type"] == "set_bot");
    type_into(&mut w, &k("b1", "instructions"), " Be kind.");
    w.service.release("set_bot");
    bot_is(&mut w, |b| b.instructions == "Be brief.");
    assert_eq!(
        node(&mut w, &k("b1", "instructions"))["value"],
        "Be brief. Be kind."
    );
}

#[test]
fn a_secret_typed_on_while_it_is_saved_is_not_taken_away() {
    let mut w = settings("b1");
    press(&mut w, &k("b1", "secret-add"));
    type_into(&mut w, &k("b1", "secret-name"), "shop");
    type_into(&mut w, &k("b1", "secret-site"), "https://shop.example.net");
    type_into(&mut w, &k("b1", "secret-value"), "made-up");
    w.service.hold("put_secret");
    press(&mut w, &k("b1", "secret-save"));
    sent(&w, |r| r["type"] == "put_secret");
    type_into(&mut w, &k("b1", "secret-name"), "-two");
    w.service.release("put_secret");
    settle(&mut w.rt, |a| a.state.idle());
    native::window::rest(&mut w.rt);
    assert_eq!(node(&mut w, &k("b1", "secret-name"))["value"], "shop-two");
}

#[test]
fn a_folder_is_not_removed_from_a_list_that_is_being_saved() {
    let mut w = settings_where("b1", |service| {
        service.change(|d| {
            d.bots[0]["extraFolders"] = json!([
                {"path": "/Users/alice/one", "readOnly": true},
                {"path": "/Users/alice/two", "readOnly": true},
            ]);
        });
    });
    w.service.hold("set_bot");
    press(&mut w, &k("b1", "extra-folder-remove-0"));
    sent(&w, |r| r["type"] == "set_bot");
    assert!(disabled(&mut w, &k("b1", "extra-folder-remove-1")));
}

#[test]
fn a_limit_that_was_typed_and_not_saved_is_gone_when_the_page_is_left() {
    let mut w = settings("b1");
    let limit = k("b1", "limit-spend");
    w.rt.update(|app, _| app.forms.set(&limit, "5"));
    w.rt.update(|app, _| app.go(native::app::Screen::Today));
    assert_eq!(w.rt.state().forms.typed(&limit), None);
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
    assert!(shows(&mut w.rt, "✓ Saved"));
    // A number is taken whole, and what is typed now is not saved yet.
    replace(&mut w, &k("b1", "limit-day"), "10,000,000");
    assert_eq!(node(&mut w, &k("b1", "limit-day"))["value"], "10000000");
    assert!(!shows(&mut w.rt, "✓ Saved"));
    replace(&mut w, &k("b1", "limit-day"), "12345678901");
    assert_eq!(
        node(&mut w, &k("b1", "limit-day"))["value"],
        "10000000",
        "too long a number is not cut to another one"
    );
}

#[test]
fn a_spending_limit_that_was_typed_and_not_saved_goes_with_the_page() {
    let mut w = settings("b1");
    replace(&mut w, &k("b1", "limit-spend"), "9");
    w.rt.update(|app, _| native::bot_settings::shut(app));
    native::window::rest(&mut w.rt);
    assert_eq!(w.rt.state().forms.typed(&k("b1", "limit-spend")), None);
}

#[test]
fn an_adapter_is_looked_at_again_when_the_connection_took_the_first_answer() {
    let mut w = settings("b3");
    w.service.hold("preview_agent");
    press(&mut w, &k("b3", "adapter-check-scout-agent"));
    the_request(&w, "preview_agent");
    reconnect(&mut w);
    assert!(shows(
        &mut w.rt,
        "The connection to the service was lost before the answer came."
    ));
    press(&mut w, &k("b3", "adapter-check-scout-agent"));
    requests_waiting(&w, "preview_agent", 2);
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
    assert!(shows(&mut w.rt, "Redacted API key in instructions"));
    assert!(shows(
        &mut w.rt,
        "Before you share it, check these commands and addresses for keys:"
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
fn an_export_says_what_was_taken_out_of_the_file() {
    let mut w = settings("b1");
    w.service.answer(
        "export_bot",
        json!({"path": "/exports/maple.batebot", "check": [],
            "warnings": ["Redacted registered secret in connectors/hosted"]}),
    );
    press(&mut w, &k("b1", "export"));
    saved(&mut w, &k("b1", "export"));
    assert!(shows(
        &mut w.rt,
        "Redacted registered secret in connectors/hosted"
    ));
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
