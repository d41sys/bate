//! The app's Settings, through the window: every section reads what the service says, every
//! change is made by pressing or typing and sends the request the page sends, and what the service
//! answers or refuses shows by the control that made it.

#![cfg(feature = "gui")]

mod support;

use native::app::Screen;
use native::fixture::Reply;
use native::settings::{self, Look, Section, Topic};
use native::settings_quick::{Pressed, chord, display, pressed};
use native::window::rest;
use native::window::settle;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use support::*;
use weft::{KeyEvent, SchemeChoice};

const KEYS: [&str; 11] = [
    native::settings_about::ABOUT,
    native::settings_general::AWAKE,
    settings::CHATGPT,
    settings::KEYCHAIN,
    settings::PROVIDER,
    settings::LAN,
    settings::HELPER,
    settings::QUICK,
    settings::SHORTCUTS,
    settings::UPDATE,
    settings::NOTIFICATIONS,
];

/// Settings, shown, with everything it asks for in.
fn shown() -> World {
    let mut w = world();
    open(&mut w);
    w
}

/// Presses the sidebar's Settings and waits for what the screen reads.
fn open(w: &mut World) {
    press(w, "settings");
    settle(&mut w.rt, |a| {
        KEYS.iter().all(|k| a.state.pages.get(k).is_some()) && a.state.idle()
    });
    w.rt.finish_rows();
}

/// Presses Settings without waiting for `idle()` (used when the recurring `lan_status` ticker is
/// enabled and may keep a poll in flight).
fn open_polling(w: &mut World) {
    press(w, "settings");
    settle(&mut w.rt, |a| {
        KEYS.iter().all(|k| a.state.pages.get(k).is_some())
    });
    w.rt.finish_rows();
}

/// Waits until the service has answered everything the window asked.
fn idle(w: &mut World) {
    settle(&mut w.rt, |a| a.state.idle());
    w.rt.finish_rows();
}

/// The service's `command` is answered from `state`, which a change of the test's own makes.
fn keeps(w: &World, command: &str, state: &Arc<Mutex<Value>>) {
    let state = Arc::clone(state);
    w.service
        .answer_with(command, move |_, _| state.lock().expect("lock").clone());
}

fn node(w: &mut World, key: &str) -> Value {
    let tree = w.rt.tree();
    find(&tree, &|n| n["key"] == key)
        .unwrap_or_else(|| panic!("no element `{key}`"))
        .clone()
}

fn error_banner(w: &World) -> Option<String> {
    w.rt.state().state.error.clone()
}

fn only(w: &World, command: &str) -> Value {
    let found = requests_of(&w.service, command);
    assert_eq!(found.len(), 1, "one {command}: {found:?}");
    found[0].clone()
}

fn fields_of(request: &Value) -> Value {
    let mut fields = request.clone();
    for name in ["id", "type"] {
        fields.as_object_mut().expect("an object").remove(name);
    }
    fields
}

// ---- The screen ----

#[test]
fn settings_shows_one_page_at_a_time_and_asks_for_what_each_shows() {
    let mut w = shown();
    for topic in Topic::ALL {
        press(&mut w, &format!("settings-nav-{}", topic.id()));
        w.rt.finish_rows();
        for section in Section::ALL {
            assert_eq!(
                has_key(&mut w.rt, &format!("group-{}", section.id())),
                topic.sections().contains(&section),
                "{} on {}",
                section.title(),
                topic.title()
            );
        }
        for other in Topic::ALL {
            assert_eq!(
                node(&mut w, &format!("settings-nav-{}", other.id()))["checked"],
                other == topic
            );
        }
        assert_eq!(
            has_key(&mut w.rt, "group-paired"),
            topic == Topic::Devices,
            "the paired devices go with the other devices"
        );
    }
    for command in [
        "get_chatgpt",
        "get_keychain",
        "get_provider",
        "lan_status",
        "get_helper",
        "get_quick_ask",
        "get_about_you",
        "get_awake",
        "get_shortcuts_folder",
        "get_update",
        "get_notifications",
    ] {
        assert_eq!(requests_of(&w.service, command).len(), 1, "{command}");
    }
    assert_eq!(error_banner(&w), None);
    // Leaving forgets what the screen read and was told.
    press(&mut w, settings::BACK);
    assert!(w.rt.state().state.pages.get(settings::UPDATE).is_none());
    assert!(w.rt.state().forms.typed("settings:url").is_none());
}

#[test]
fn another_part_of_the_window_opens_settings_at_a_section() {
    let mut w = opened("b1");
    w.rt.update(|app, act| settings::open_at(app, act, Section::Devices));
    w.rt.finish_rows();
    assert_eq!(w.rt.state().screen, Screen::Settings);
    assert_eq!(w.rt.state().settings.current, Section::Devices);
    assert_eq!(node(&mut w, "settings-nav-devices")["checked"], true);
}

#[test]
fn every_section_is_on_the_page_it_says() {
    for section in Section::ALL {
        assert!(section.topic().sections().contains(&section), "{section:?}");
    }
    let listed: usize = Topic::ALL.iter().map(|t| t.sections().len()).sum();
    assert_eq!(listed, Section::ALL.len(), "and on no other");
}

// ---- Appearance ----

#[test]
fn the_colours_are_the_windows_own_and_are_kept_while_it_is_open() {
    let mut w = shown();
    assert_eq!(w.rt.scheme_choice(), SchemeChoice::System);
    let checked = |w: &mut World, at: usize| {
        (0..3).all(|i| node(w, &format!("settings-look:{i}"))["checked"] == (i == at))
    };
    assert!(checked(&mut w, 0));
    for (at, look, choice) in [
        (2, Look::Dark, SchemeChoice::Dark),
        (1, Look::Light, SchemeChoice::Light),
        (0, Look::System, SchemeChoice::System),
    ] {
        let before = w.service.requests().len();
        press(&mut w, &format!("settings-look:{at}"));
        assert_eq!(w.rt.scheme_choice(), choice);
        assert_eq!(w.rt.state().settings.look, look);
        assert!(checked(&mut w, at));
        assert!(shows(&mut w.rt, "✓ Saved"));
        assert_eq!(
            w.service.requests().len(),
            before,
            "the service is not asked"
        );
    }
    press(&mut w, "settings-look:2");
    press(&mut w, settings::BACK);
    press(&mut w, "settings");
    assert!(checked(&mut w, 2), "the choice lasts");
}

/// The colours are chosen once: a window that opens later has them, and a file that says nothing
/// known is macOS's own.
#[test]
fn the_colours_are_there_the_next_time() {
    let dir = std::env::temp_dir().join(format!("native-look-{}", std::process::id()));
    let file = dir.join("look");
    let next = |file: &std::path::Path| {
        let mut page = settings::Page::default();
        page.keep_in(file.to_path_buf());
        page.look
    };
    let mut w = shown();
    w.rt.update(|app, _| app.settings.keep_in(file.clone()));
    press(&mut w, "settings-look:2");
    assert_eq!(next(&file), Look::Dark);
    press(&mut w, "settings-look:0");
    assert_eq!(next(&file), Look::System);
    std::fs::write(&file, "purple").expect("the file");
    assert_eq!(next(&file), Look::System);

    // Where nothing can be written the choice holds, and is said not to be kept.
    w.rt.update(|app, _| app.settings.keep_in(file.join("inside-a-file")));
    press(&mut w, "settings-look:2");
    assert_eq!(w.rt.scheme_choice(), SchemeChoice::Dark);
    assert!(!shows(&mut w.rt, "✓ Saved"));
    let _ = std::fs::remove_dir_all(dir);
}

/// The steps to Claude Code are the longest thing on the page of the models: whoever is signed in
/// to ChatGPT opens them.
#[test]
fn the_steps_to_claude_are_folded_for_who_has_chatgpt() {
    let mut w = shown();
    press(&mut w, "settings-nav-models");
    rest(&mut w.rt);
    let first = format!("{}/summary", settings::CLAUDE_STEPS);
    assert!(!has_key(&mut w.rt, "claude-plan"));
    press(&mut w, &first);
    rest(&mut w.rt);
    assert!(has_key(&mut w.rt, "claude-plan"));
}

/// Settings at its notifications, of a service that has the level Approvals only.
fn notified() -> World {
    let mut w = world();
    let policy =
        json!({"level": "approvals_only", "quietStart": "", "quietEnd": "", "snoozeUntilMs": 0});
    w.service.answer("get_notifications", policy.clone());
    w.service.answer("set_notifications", policy);
    open(&mut w);
    category(&mut w, "notifications");
    w
}

const LEVEL: &str = "settings-notify-level";

#[test]
fn a_select_opens_with_its_choices_and_shuts_on_escape_and_on_a_press_outside() {
    let mut w = notified();
    assert!(options_of(&mut w.rt, LEVEL).is_empty());
    press(&mut w, LEVEL);
    assert_eq!(
        options_of(&mut w.rt, LEVEL),
        ["Approvals and problems", "Everything", "Silent"]
    );
    assert!(w.rt.key_down(&KeyEvent::new("Escape")));
    rest(&mut w.rt);
    assert!(options_of(&mut w.rt, LEVEL).is_empty());
    press(&mut w, LEVEL);
    w.rt.press_at(2.0, 2.0);
    rest(&mut w.rt);
    assert!(options_of(&mut w.rt, LEVEL).is_empty());
    assert!(
        requests_of(&w.service, "set_notifications").is_empty(),
        "shutting it chooses nothing"
    );
}

#[test]
fn a_select_is_chosen_from_the_keyboard() {
    let mut w = notified();
    assert!(w.rt.focus(LEVEL));
    assert!(w.rt.key_down(&KeyEvent::new("ArrowDown")));
    rest(&mut w.rt);
    assert_eq!(options_of(&mut w.rt, LEVEL).len(), 3);
    // The list opens on the chosen one; the arrow moves to the next, Enter presses it.
    assert!(w.rt.key_down(&KeyEvent::new("ArrowDown")));
    assert!(w.rt.key_down(&KeyEvent::new("Enter")));
    rest(&mut w.rt);
    w.service.wait_request(|r| r["type"] == "set_notifications");
    assert_eq!(
        only(&w, "set_notifications")["level"],
        "briefs_and_approvals"
    );
    assert!(options_of(&mut w.rt, LEVEL).is_empty());
}

// ---- ChatGPT ----

#[test]
fn chatgpt_signed_in_says_so_and_signs_out() {
    let mut w = world();
    let state = Arc::new(Mutex::new(json!({"signedIn": true})));
    keeps(&w, "get_chatgpt", &state);
    let flip = Arc::clone(&state);
    w.service.answer_with("sign_out_chatgpt", move |_, _| {
        *flip.lock().expect("lock") = json!({"signedIn": false});
        json!({})
    });
    open(&mut w);
    category(&mut w, "chatgpt");
    assert!(shows(&mut w.rt, "Signed in"));
    assert!(shows(
        &mut w.rt,
        "Every bot runs on your ChatGPT plan, not on the model server."
    ));
    press(&mut w, "settings-sign-out");
    w.service.wait_request(|r| r["type"] == "sign_out_chatgpt");
    settle(&mut w.rt, |a| {
        a.state.pages.get(settings::CHATGPT) == Some(&json!({"signedIn": false})) && a.state.idle()
    });
    w.rt.finish_rows();
    assert!(shows(&mut w.rt, "Not signed in"));
    assert!(has_key(&mut w.rt, "settings-sign-in"));
    assert!(!has_key(&mut w.rt, "settings-sign-out"));
}

#[test]
fn chatgpt_not_signed_in_asks_for_the_sign_in_and_opens_the_browser_at_its_address() {
    let mut w = world();
    w.service.answer("get_chatgpt", json!({"signedIn": false}));
    open(&mut w);
    category(&mut w, "chatgpt");
    assert!(shows(
        &mut w.rt,
        "Bots then run on your ChatGPT plan. The sign-in happens in your browser."
    ));
    assert!(w.rt.opened_urls().is_empty());
    press(&mut w, "settings-sign-in");
    idle(&mut w);
    assert_eq!(fields_of(&only(&w, "sign_in_chatgpt")), json!({}));
    assert_eq!(w.rt.opened_urls(), ["https://auth.example.net/sign-in"]);
    assert!(
        !shows(&mut w.rt, "https://auth.example.net/sign-in"),
        "the page shows no address: the browser has it"
    );
}

#[test]
fn another_chatgpt_account_is_offered_where_a_registration_is_saved() {
    for (signed_in, registered) in [(false, false), (false, true), (true, true)] {
        let mut w = world();
        w.service.answer(
            "get_chatgpt",
            json!({"signedIn": signed_in, "registered": registered, "signingIn": null}),
        );
        open(&mut w);
        category(&mut w, "chatgpt");
        assert_eq!(has_key(&mut w.rt, "settings-another"), registered);
        assert!(!shows(&mut w.rt, "Waiting for your browser…"));
        if registered {
            press(&mut w, "settings-another");
            idle(&mut w);
            assert_eq!(
                fields_of(&only(&w, "sign_in_chatgpt")),
                json!({"another": true})
            );
            assert_eq!(w.rt.opened_urls(), ["https://auth.example.net/sign-in"]);
        }
    }
}

#[test]
fn a_waiting_chatgpt_sign_in_can_be_opened_again_replaced_or_cancelled() {
    for signed_in in [false, true] {
        let mut w = world();
        // Signed out, the wait is for the saved registration; signed in, for another account.
        let state = Arc::new(Mutex::new(
            json!({"signedIn": signed_in, "registered": true,
            "signingIn": "https://auth.example.net/waiting", "reusing": !signed_in}),
        ));
        keeps(&w, "get_chatgpt", &state);
        let flip = Arc::clone(&state);
        w.service
            .answer_with("cancel_chatgpt_sign_in", move |_, _| {
                flip.lock().expect("lock")["signingIn"] = json!(null);
                json!({})
            });
        open(&mut w);
        category(&mut w, "chatgpt");
        assert!(shows(&mut w.rt, "Waiting for your browser…"));
        let refused = "If the page shows an error, cancel and sign in again.";
        assert_eq!(shows(&mut w.rt, refused), !signed_in);
        assert!(!has_key(&mut w.rt, "settings-sign-in"));
        assert_eq!(has_key(&mut w.rt, "settings-sign-out"), signed_in);
        press(&mut w, "settings-reopen");
        assert_eq!(w.rt.opened_urls(), ["https://auth.example.net/waiting"]);
        assert!(has_key(&mut w.rt, "settings-another"));
        press(&mut w, "settings-cancel");
        w.service
            .wait_request(|r| r["type"] == "cancel_chatgpt_sign_in");
        w.service.send(json!({"type": "chatgpt_changed"}));
        settle(&mut w.rt, |a| {
            a.state
                .pages
                .get(settings::CHATGPT)
                .is_some_and(|c| c["signingIn"].is_null())
                && a.state.idle()
        });
        w.rt.finish_rows();
        assert!(!shows(&mut w.rt, "Waiting for your browser…"));
        assert_eq!(has_key(&mut w.rt, "settings-sign-in"), !signed_in);
    }
}

#[test]
fn a_refused_sign_in_and_a_sign_in_that_failed_show_by_the_button() {
    let mut w = world();
    w.service.answer("get_chatgpt", json!({"signedIn": false}));
    w.service.refuse(
        "sign_in_chatgpt",
        "sign_in_failed",
        "the sign-in could not start",
    );
    open(&mut w);
    category(&mut w, "chatgpt");
    press(&mut w, "settings-sign-in");
    idle(&mut w);
    assert!(shows(&mut w.rt, "the sign-in could not start"));
    assert_eq!(error_banner(&w), None, "a refusal is not the red banner");
    // The browser came back with a failure: the frame says why.
    w.service
        .send(json!({"type": "chatgpt_changed", "error": "the account was not allowed"}));
    settle(&mut w.rt, |a| {
        a.state.pages.saves.error("settings:run:chatgpt") == Some("the account was not allowed")
            && a.state.idle()
    });
    w.rt.finish_rows();
    assert!(shows(&mut w.rt, "the account was not allowed"));
    assert_eq!(
        requests_of(&w.service, "get_chatgpt").len(),
        2,
        "and it is read again"
    );
}

#[test]
fn the_keychain_notice_shows_only_while_macos_has_refused_and_asks_again() {
    let mut w = world();
    let state = Arc::new(Mutex::new(json!({"refused": true})));
    keeps(&w, "get_keychain", &state);
    let ask = Arc::clone(&state);
    w.service.answer_with("ask_keychain", move |_, _| {
        *ask.lock().expect("lock") = json!({"refused": false});
        Reply {
            data: json!({}),
            then: vec![json!({"type": "keychain_changed"})],
        }
    });
    open(&mut w);
    category(&mut w, "chatgpt");
    assert!(shows(
        &mut w.rt,
        "Bate asks macOS again only when you say so."
    ));
    press(&mut w, "settings-ask-keychain");
    w.service.wait_request(|r| r["type"] == "ask_keychain");
    settle(&mut w.rt, |a| {
        a.state.pages.get(settings::KEYCHAIN) == Some(&json!({"refused": false})) && a.state.idle()
    });
    w.rt.finish_rows();
    assert!(!shows(&mut w.rt, "Bate asks macOS again"));
    assert_eq!(fields_of(&only(&w, "ask_keychain")), json!({}));
}

#[test]
fn a_group_says_loading_until_the_service_answers_and_why_when_it_does_not() {
    let mut w = world();
    w.service.refuse(
        "get_chatgpt",
        "keychain_refused",
        "macOS has not let the service read the sign-in",
    );
    w.service.refuse(
        "get_update",
        "unavailable",
        "the update feed cannot be read",
    );
    press(&mut w, "settings");
    settle(&mut w.rt, |a| a.state.idle());
    w.rt.finish_rows();
    category(&mut w, "chatgpt");
    assert!(shows(
        &mut w.rt,
        "macOS has not let the service read the sign-in"
    ));
    assert!(!has_key(&mut w.rt, "settings-sign-out"));
    category(&mut w, "updates");
    assert!(shows(&mut w.rt, "the update feed cannot be read"));
    assert!(!has_key(&mut w.rt, "settings-sign-out"));
    assert!(!has_key(&mut w.rt, "settings-check-update"));
    assert_eq!(error_banner(&w), None);
}

// ---- Model server ----

#[test]
fn the_model_server_is_saved_as_typed_and_the_key_is_not_kept() {
    let mut w = world();
    let state = Arc::new(Mutex::new(
        json!({"url": null, "hasKey": false, "fromEnv": false}),
    ));
    keeps(&w, "get_provider", &state);
    let kept = Arc::clone(&state);
    w.service.answer_with("set_provider", move |_, request| {
        let key = &request["key"];
        let has = key.as_str().is_some_and(|k| !k.is_empty());
        let mut now = kept.lock().expect("lock");
        let had = now["hasKey"] == true;
        *now = json!({"url": request["url"], "hasKey": has || (had && !key.is_null()), "fromEnv": false});
        json!({})
    });
    open(&mut w);
    category(&mut w, "model");
    assert_eq!(
        node(&mut w, "settings:url")["placeholder"],
        "http://127.0.0.1:1234/v1"
    );
    assert_eq!(node(&mut w, "settings:key")["placeholder"], "optional");
    assert_eq!(node(&mut w, "settings:key")["masked"], true);
    assert!(!has_key(&mut w.rt, "settings-remove-key"));
    type_into(&mut w, "settings:url", "  http://127.0.0.1:1234/v1 ");
    type_into(&mut w, "settings:key", " sk-test ");
    press(&mut w, "settings-save");
    idle(&mut w);
    assert_eq!(
        fields_of(&only(&w, "set_provider")),
        json!({"url": "http://127.0.0.1:1234/v1", "key": "sk-test"}),
        "both are trimmed"
    );
    settle(&mut w.rt, |a| {
        a.state
            .pages
            .value::<Value>(settings::PROVIDER)
            .is_some_and(|p| p["hasKey"] == true)
            && a.state.idle()
    });
    w.rt.finish_rows();
    assert!(shows(&mut w.rt, "✓ Saved"));
    assert_eq!(
        node(&mut w, "settings:url")["value"],
        "http://127.0.0.1:1234/v1"
    );
    assert_eq!(
        node(&mut w, "settings:key")["length"],
        0,
        "the key is not kept"
    );
    assert_eq!(
        node(&mut w, "settings:key")["placeholder"],
        "(key saved; enter new to change)"
    );
    // Typing again takes the "Saved" away.
    type_into(&mut w, "settings:url", "x");
    assert!(!shows(&mut w.rt, "✓ Saved"));
    // Remove key keeps the saved server and sends a key of null.
    press(&mut w, "settings-remove-key");
    idle(&mut w);
    let removed = requests_of(&w.service, "set_provider")[1].clone();
    assert_eq!(
        fields_of(&removed),
        json!({"url": "http://127.0.0.1:1234/v1", "key": null})
    );
    settle(&mut w.rt, |a| {
        a.state
            .pages
            .value::<Value>(settings::PROVIDER)
            .is_some_and(|p| p["hasKey"] == false)
            && a.state.idle()
    });
    w.rt.finish_rows();
    assert!(!has_key(&mut w.rt, "settings-remove-key"));
    assert!(shows(&mut w.rt, "✓ Saved"));
}

#[test]
fn enter_in_a_field_of_the_model_server_saves_it() {
    let mut w = shown();
    category(&mut w, "model");
    type_into(&mut w, "settings:url", "https://models.example.net/v1");
    assert!(w.rt.key_down(&KeyEvent::new("Enter")));
    w.service.wait_request(|r| r["type"] == "set_provider");
    assert_eq!(
        fields_of(&only(&w, "set_provider")),
        json!({"url": "https://models.example.net/v1", "key": ""})
    );
}

#[test]
fn a_key_from_the_environment_cannot_be_removed_and_a_refused_server_shows_by_its_field() {
    let mut w = world();
    w.service.answer(
        "get_provider",
        json!({"url": "http://127.0.0.1:1234/v1", "hasKey": true, "fromEnv": true}),
    );
    w.service
        .refuse("set_provider", "bad_request", "the address needs a host");
    open(&mut w);
    category(&mut w, "model");
    assert_eq!(
        node(&mut w, "settings:key")["placeholder"],
        "(key from the environment)"
    );
    assert!(!has_key(&mut w.rt, "settings-remove-key"));
    assert_eq!(
        node(&mut w, "settings:url")["value"],
        "http://127.0.0.1:1234/v1"
    );
    type_into(&mut w, "settings:url", "http://");
    press(&mut w, "settings-save");
    idle(&mut w);
    assert!(shows(&mut w.rt, "the address needs a host"));
    assert_eq!(error_banner(&w), None);
    assert!(!shows(&mut w.rt, "✓ Saved"));
    assert_eq!(
        node(&mut w, "settings:url")["value"],
        "http://127.0.0.1:1234/v1http://",
        "what was typed stays to be mended"
    );
}

#[test]
fn saved_provider_profiles_are_fetched_and_rendered_in_model_server_section() {
    let mut w = world();
    w.service.answer(
        "list_providers",
        json!({"providers": [
            {"id": "local", "name": "Local server", "url": "http://127.0.0.1:1234/v1",
                "defaultModel": "model-one", "hasKey": true}
        ]}),
    );
    open(&mut w);
    category(&mut w, "model");
    idle(&mut w);

    assert!(shows(&mut w.rt, "Saved profiles"));
    assert!(shows(&mut w.rt, "Local server"));
    assert!(shows(&mut w.rt, "http://127.0.0.1:1234/v1 · model-one"));
    assert_eq!(error_banner(&w), None);
}

// ---- Other devices ----

fn lan(on: bool) -> Value {
    json!({"on": on, "port": 8443, "urls": ["https://192.168.1.20:8443"], "tailscaleUrls": [],
        "fingerprint": "AB:12:CD:34", "devices": [{"id": "dev1", "name": "Sam's phone",
        "createdAt": 0, "lastSeen": native::app::picture_now() - 12 * 60_000}]})
}

#[test]
fn the_network_switch_sends_set_lan_and_says_saved() {
    let mut w = world();
    let state = Arc::new(Mutex::new(lan(true)));
    keeps(&w, "lan_status", &state);
    let kept = Arc::clone(&state);
    w.service.answer_with("set_lan", move |_, request| {
        *kept.lock().expect("lock") = lan(request["on"] == true);
        json!({})
    });
    open(&mut w);
    category(&mut w, "devices");
    assert_eq!(node(&mut w, "settings-lan")["checked"], true);
    assert!(shows(&mut w.rt, "Open on the other device"));
    assert!(shows(&mut w.rt, "https://192.168.1.20:8443"));
    assert!(shows(&mut w.rt, "Certificate fingerprint (SHA-256)"));
    assert!(shows(
        &mut w.rt,
        "The browser warns about the certificate. Go on only if it shows this."
    ));
    press(&mut w, "settings-lan");
    w.service.wait_request(|r| r["type"] == "set_lan");
    assert_eq!(
        fields_of(&requests_of(&w.service, "set_lan")[0]),
        json!({"on": false})
    );
    settle(&mut w.rt, |a| {
        a.state
            .pages
            .get(settings::LAN)
            .is_some_and(|l| l["on"] == false)
            && a.state.idle()
    });
    w.rt.finish_rows();
    assert_eq!(node(&mut w, "settings-lan")["checked"], false);
    assert!(shows(&mut w.rt, "✓ Saved"));
    assert!(!shows(&mut w.rt, "Open on the other device"));
    assert!(
        !has_key(&mut w.rt, "settings-pair"),
        "pairing is for a network that is open"
    );
    assert!(shows(&mut w.rt, "Paired devices"), "who is paired stays");
}

#[test]
fn a_refused_network_switch_shows_by_the_switch() {
    let mut w = shown();
    category(&mut w, "devices");
    w.service.refuse(
        "set_lan",
        "lan_failed",
        "the port is taken by another program",
    );
    press(&mut w, "settings-lan");
    idle(&mut w);
    assert!(shows(&mut w.rt, "the port is taken by another program"));
    assert_eq!(error_banner(&w), None);
}

#[test]
fn pairing_shows_the_code_with_its_time_and_a_copy_and_closing_the_network_forgets_it() {
    let mut w = shown();
    category(&mut w, "devices");
    assert!(shows(
        &mut w.rt,
        "Shows a code to enter on the other device."
    ));
    press(&mut w, "settings-pair");
    idle(&mut w);
    assert_eq!(fields_of(&only(&w, "pair_device")), json!({}));
    assert!(shows(&mut w.rt, "739204"));
    assert!(
        has_key(&mut w.rt, "pair-qr"),
        "QR code renders beside pairing code"
    );
    assert!(shows(
        &mut w.rt,
        "Enter this code on the other device (5:00 left)"
    ));
    assert!(!has_key(&mut w.rt, "settings-pair"));
    press(&mut w, "copy-pair-code");
    assert_eq!(w.rt.clipboard().as_deref(), Some("739204"));
    // The seconds are counted against the window's own now.
    w.rt.update(|app, _| app.now += 4 * 60_000 + 5_000);
    w.rt.finish_rows();
    assert!(shows(&mut w.rt, "(0:55 left)"));
    // At the end of the five minutes it is a button again.
    w.rt.update(|app, _| app.now += 60_000);
    w.rt.finish_rows();
    assert!(!shows(&mut w.rt, "739204"));
    assert!(has_key(&mut w.rt, "settings-pair"));
    w.service.answer(
        "pair_device",
        json!({"code": "481516", "expiresAt": native::app::picture_now() + 11 * 60_000}),
    );
    press(&mut w, "settings-pair");
    idle(&mut w);
    assert!(shows(&mut w.rt, "481516"));
    // Switching the network off and on does not bring the old code back.
    press(&mut w, "settings-lan");
    idle(&mut w);
    press(&mut w, "settings-lan");
    idle(&mut w);
    assert!(!shows(&mut w.rt, "481516"));
    assert!(has_key(&mut w.rt, "settings-pair"));
}

#[test]
fn a_refused_pairing_shows_why_under_the_group() {
    let mut w = shown();
    category(&mut w, "devices");
    w.service
        .refuse("pair_device", "busy", "a code is open already");
    press(&mut w, "settings-pair");
    idle(&mut w);
    assert!(shows(&mut w.rt, "a code is open already"));
    assert!(has_key(&mut w.rt, "settings-pair"));
}

#[test]
fn the_addresses_say_when_the_mac_is_on_no_network_and_name_the_tailscale_ones() {
    let mut w = world();
    let mut status = lan(true);
    status["urls"] = json!([]);
    status["tailscaleUrls"] = json!(["https://mac.tail-net.example:8443"]);
    w.service.answer("lan_status", status);
    open(&mut w);
    category(&mut w, "devices");
    assert!(shows(&mut w.rt, "This Mac is on no network."));
    assert!(shows(&mut w.rt, "From anywhere on your Tailscale network"));
    assert!(shows(&mut w.rt, "https://mac.tail-net.example:8443"));
}

#[test]
fn a_paired_device_says_when_it_was_seen_and_is_removed() {
    let mut w = world();
    let state = Arc::new(Mutex::new(lan(true)));
    keeps(&w, "lan_status", &state);
    let kept = Arc::clone(&state);
    w.service.answer_with("remove_device", move |_, _| {
        kept.lock().expect("lock")["devices"] = json!([]);
        json!({})
    });
    open(&mut w);
    category(&mut w, "devices");
    assert!(shows(&mut w.rt, "Sam's phone"));
    let says = texts(&mut w.rt);
    // The window's now is the pictures' (21:45), the device was seen 12 minutes before it.
    assert!(
        says.iter().any(|t| t == "Last seen Today 21:33"),
        "{:?}",
        says.iter()
            .filter(|t| t.contains("seen"))
            .collect::<Vec<_>>()
    );
    assert_eq!(
        node(&mut w, "settings-remove-device-dev1")["label"],
        "Remove Sam's phone"
    );
    press(&mut w, "settings-remove-device-dev1");
    w.service.wait_request(|r| r["type"] == "remove_device");
    assert_eq!(
        fields_of(&requests_of(&w.service, "remove_device")[0]),
        json!({"device": "dev1"})
    );
    settle(&mut w.rt, |a| {
        a.state
            .pages
            .get(settings::LAN)
            .is_some_and(|l| l["devices"] == json!([]))
            && a.state.idle()
    });
    w.rt.finish_rows();
    assert!(!shows(&mut w.rt, "Paired devices"));
}

#[test]
fn a_device_that_could_not_be_removed_says_why() {
    let mut w = shown();
    category(&mut w, "devices");
    w.service
        .refuse("remove_device", "no_such_device", "no such device");
    press(&mut w, "settings-remove-device-dev1");
    idle(&mut w);
    assert!(shows(&mut w.rt, "no such device"));
}

#[test]
fn the_devices_are_looked_for_again_only_while_settings_is_shown() {
    let mut w = shown();
    assert_eq!(requests_of(&w.service, "lan_status").len(), 1);
    w.rt.update(|app, _| settings::poll(app));
    idle(&mut w);
    assert_eq!(requests_of(&w.service, "lan_status").len(), 2);
    press(&mut w, settings::BACK);
    w.rt.update(|app, _| settings::poll(app));
    idle(&mut w);
    assert_eq!(
        requests_of(&w.service, "lan_status").len(),
        2,
        "nothing is asked elsewhere"
    );
}

#[test]
fn the_devices_are_looked_for_by_the_clock_only_while_settings_is_shown() {
    let mut w = world();
    w.rt.update(|app, _| app.settings.poll_every(settings::POLL));
    open_polling(&mut w);
    let asked = |w: &World| requests_of(&w.service, "lan_status").len();
    for _ in 0..2 {
        let before = asked(&w);
        w.rt.advance(settings::POLL.as_secs_f32());
        settle(&mut w.rt, |a| a.state.idle());
        assert_eq!(asked(&w), before + 1);
    }
    press(&mut w, settings::BACK);
    idle(&mut w);
    let before = asked(&w);
    w.rt.advance(3.0 * settings::POLL.as_secs_f32());
    idle(&mut w);
    assert_eq!(asked(&w), before, "nothing is asked elsewhere");
}

// ---- Bate Helper ----

#[test]
fn the_helper_says_what_each_permission_is_and_opens_its_pane() {
    let mut w = shown();
    category(&mut w, "helper");
    for (words, key) in [
        (
            "Read and control other apps: Allowed",
            "settings-open-accessibility",
        ),
        (
            "Pictures of windows: Not allowed",
            "settings-open-screen_recording",
        ),
        (
            "Read your Messages history: Not known yet",
            "settings-open-full_disk_access",
        ),
    ] {
        assert!(shows(&mut w.rt, words), "{words}");
        assert!(has_key(&mut w.rt, key));
    }
    assert_eq!(
        node(&mut w, "settings-open-screen_recording")["label"],
        "Open System Settings: Screen Recording"
    );
    for (key, pane) in [
        ("settings-open-accessibility", "accessibility"),
        ("settings-open-screen_recording", "screen_recording"),
        ("settings-open-full_disk_access", "full_disk_access"),
    ] {
        press(&mut w, key);
        idle(&mut w);
        assert!(
            requests_of(&w.service, "open_helper_settings")
                .iter()
                .any(|r| fields_of(r) == json!({"pane": pane})),
            "{pane}"
        );
    }
}

#[test]
fn the_helper_that_is_not_installed_says_where_it_goes_and_a_pane_it_could_not_open_says_why() {
    let mut w = world();
    w.service.answer(
        "get_helper",
        json!({"installed": false, "path": "/Applications/Bate Helper.app", "connected": false,
        "accessibility": null, "screenRecording": null, "fullDiskAccess": null}),
    );
    open(&mut w);
    category(&mut w, "helper");
    assert!(shows(
        &mut w.rt,
        "Bots cannot see or control other apps until Bate Helper is installed at "
    ));
    assert!(shows(&mut w.rt, "/Applications/Bate Helper.app"));
    assert!(shows(&mut w.rt, "helper/bundle.sh"));
    assert!(!has_key(&mut w.rt, "settings-open-accessibility"));

    let mut w = world();
    w.service.answer(
        "get_helper",
        json!({"installed": true, "path": "/Applications/Bate Helper.app", "connected": true,
        "accessibility": true, "screenRecording": true, "fullDiskAccess": false}),
    );
    w.service.refuse(
        "open_helper_settings",
        "helper_failed",
        "the helper did not start",
    );
    open(&mut w);
    category(&mut w, "helper");
    assert!(shows(
        &mut w.rt,
        "Read your Messages history: Not allowed. If Bate Helper is not listed there, add it with the + button."
    ));
    press(&mut w, "settings-open-full_disk_access");
    idle(&mut w);
    assert!(shows(&mut w.rt, "the helper did not start"));
}

#[test]
fn the_helper_is_read_again_when_it_says_it_changed() {
    let mut w = shown();
    category(&mut w, "helper");
    w.service.answer(
        "get_helper",
        json!({"installed": true, "path": "/Applications/Bate Helper.app", "connected": true,
        "accessibility": true, "screenRecording": true, "fullDiskAccess": true}),
    );
    w.service.send(json!({"type": "helper_changed"}));
    settle(&mut w.rt, |a| {
        a.state
            .pages
            .get(settings::HELPER)
            .is_some_and(|h| h["screenRecording"] == true)
            && a.state.idle()
    });
    w.rt.finish_rows();
    assert!(shows(&mut w.rt, "Pictures of windows: Allowed"));
}

// ---- About you ----

#[test]
fn the_note_about_you_is_typed_saved_and_kept_when_it_is_refused() {
    let mut w = world();
    let state = Arc::new(Mutex::new(json!({"text": ""})));
    keeps(&w, "get_about_you", &state);
    let kept = Arc::clone(&state);
    w.service.answer_with("set_about_you", move |_, request| {
        let mut now = kept.lock().expect("lock");
        now["text"] = request["text"].clone();
        now.clone()
    });
    open(&mut w);
    let save = |w: &mut World| node(w, "settings-about-save")["disabled"] == true;
    assert!(save(&mut w), "nothing was changed");
    type_into(&mut w, "settings:about:text", "  Call me Sam. ");
    assert!(!save(&mut w));
    press(&mut w, "settings-about-save");
    w.service.wait_request(|r| r["type"] == "set_about_you");
    idle(&mut w);
    assert_eq!(
        fields_of(&requests_of(&w.service, "set_about_you")[0]),
        json!({"text": "Call me Sam."})
    );
    assert!(shows(&mut w.rt, "✓ Saved"));
    assert!(save(&mut w), "it is as the service has it");
    assert_eq!(node(&mut w, "settings:about:text")["value"], "Call me Sam.");
    // Another window changed it: this one, with nothing typed, follows.
    *state.lock().expect("lock") = json!({"text": "Call me Alex."});
    w.service.send(json!({"type": "about_you_changed"}));
    settle(&mut w.rt, |a| {
        (a.state.pages.get(native::settings_about::ABOUT))
            .is_some_and(|n| n["text"] == "Call me Alex.")
    });
    rest(&mut w.rt);
    assert_eq!(
        node(&mut w, "settings:about:text")["value"],
        "Call me Alex."
    );
    // One that is refused stays in the box, with why.
    w.service
        .refuse("set_about_you", "internal", "the disk is full");
    type_into(&mut w, "settings:about:text", " Short answers.");
    press(&mut w, "settings-about-save");
    idle(&mut w);
    assert!(shows(&mut w.rt, "the disk is full"));
    let typed = node(&mut w, "settings:about:text")["value"].clone();
    assert!(
        typed.as_str().is_some_and(|t| t.contains("Short answers.")),
        "{typed}"
    );
    assert!(!save(&mut w));
}

// ---- Shortcuts ----

#[test]
fn the_shortcuts_folder_is_typed_saved_and_cleared() {
    let mut w = world();
    let state = Arc::new(Mutex::new(json!({"shortcutsFolder": null})));
    keeps(&w, "get_shortcuts_folder", &state);
    let kept = Arc::clone(&state);
    w.service
        .answer_with("set_shortcuts_folder", move |_, request| {
            let mut now = kept.lock().expect("lock");
            let text = request["shortcutsFolder"].as_str().unwrap_or("");
            now["shortcutsFolder"] = if text.is_empty() {
                json!(null)
            } else {
                json!(text)
            };
            now.clone()
        });
    open(&mut w);
    category(&mut w, "shortcuts");
    assert!(has_key(&mut w.rt, "settings-shortcuts-save"));
    assert!(!has_key(&mut w.rt, "settings-shortcuts-clear"));
    type_into(&mut w, "settings:shortcuts-folder", "  Work ");
    press(&mut w, "settings-shortcuts-save");
    w.service
        .wait_request(|r| r["type"] == "set_shortcuts_folder");
    assert_eq!(
        fields_of(&requests_of(&w.service, "set_shortcuts_folder")[0]),
        json!({"shortcutsFolder": "Work"})
    );
    settle(&mut w.rt, |a| {
        a.state
            .pages
            .get(settings::SHORTCUTS)
            .is_some_and(|s| s["shortcutsFolder"] == "Work")
            && a.state.idle()
    });
    w.rt.finish_rows();
    assert!(has_key(&mut w.rt, "settings-shortcuts-clear"));
    press(&mut w, "settings-shortcuts-clear");
    w.service
        .wait_request(|r| r["type"] == "set_shortcuts_folder" && r["shortcutsFolder"] == "");
    settle(&mut w.rt, |a| {
        a.state
            .pages
            .get(settings::SHORTCUTS)
            .is_some_and(|s| s["shortcutsFolder"].is_null())
            && a.state.idle()
    });
    w.rt.finish_rows();
    assert!(!has_key(&mut w.rt, "settings-shortcuts-clear"));
}

// ---- Quick Ask ----

#[test]
fn the_shortcut_is_shown_as_the_mac_writes_it_and_a_chord_needs_ctrl_alt_or_cmd() {
    assert_eq!(display("Ctrl+Alt+Space"), "⌃⌥Space");
    assert_eq!(display("Shift+Cmd+K"), "⇧⌘K");
    let ev = |key: &str| KeyEvent::new(key);
    assert_eq!(chord(&ev("k").ctrl().alt()).as_deref(), Some("Ctrl+Alt+K"));
    assert_eq!(
        chord(&ev("Space").cmd().shift()).as_deref(),
        Some("Shift+Cmd+Space")
    );
    assert_eq!(chord(&ev("7").alt()).as_deref(), Some("Alt+7"));
    assert_eq!(chord(&ev("F12").ctrl()).as_deref(), Some("Ctrl+F12"));
    assert_eq!(chord(&ev("F13").ctrl()), None);
    assert_eq!(chord(&ev("k")), None, "no Ctrl, Alt or Cmd");
    assert_eq!(chord(&ev("k").shift()), None);
    assert_eq!(chord(&ev("Enter").ctrl()), None);
    assert_eq!(pressed(&ev("Escape")), Pressed::Cancelled);
    assert_eq!(pressed(&ev("Tab")), Pressed::Left);
    assert_eq!(pressed(&ev("Shift")), Pressed::Ignored);
    assert_eq!(pressed(&ev("k").cmd()), Pressed::Chord("Cmd+K".to_owned()));
}

/// The shortcut button, after the press that makes it record.
fn recording(w: &mut World) {
    press(w, "settings-shortcut");
    w.rt.finish_rows();
    assert!(shows(&mut w.rt, "Press the keys…"));
}

#[test]
fn a_shortcut_is_recorded_from_the_next_chord_and_sent() {
    let mut w = world();
    let state = Arc::new(Mutex::new(
        json!({"shortcut": null, "selection": false, "screenshot": false}),
    ));
    keeps(&w, "get_quick_ask", &state);
    let kept = Arc::clone(&state);
    w.service.answer_with("set_quick_ask", move |_, request| {
        let mut now = kept.lock().expect("lock");
        for name in ["shortcut", "selection", "screenshot"] {
            if let Some(value) = request.get(name) {
                now[name] = value.clone();
            }
        }
        now.clone()
    });
    open(&mut w);
    category(&mut w, "quick");
    assert!(shows(&mut w.rt, "Set a shortcut"));
    assert!(!has_key(&mut w.rt, "settings-shortcut-clear"));
    recording(&mut w);
    // A key that cannot be a shortcut waits for the next.
    assert!(w.rt.key_down(&KeyEvent::new("k")));
    assert!(shows(&mut w.rt, "Press the keys…"));
    assert!(requests_of(&w.service, "set_quick_ask").is_empty());
    assert!(w.rt.key_down(&KeyEvent::new("k").ctrl().alt()));
    w.service.wait_request(|r| r["type"] == "set_quick_ask");
    assert_eq!(
        fields_of(&requests_of(&w.service, "set_quick_ask")[0]),
        json!({"shortcut": "Ctrl+Alt+K"})
    );
    settle(&mut w.rt, |a| {
        a.state
            .pages
            .get(settings::QUICK)
            .is_some_and(|q| q["shortcut"] == "Ctrl+Alt+K")
            && a.state.idle()
    });
    w.rt.finish_rows();
    assert!(shows(&mut w.rt, "⌃⌥K"));
    assert!(!shows(&mut w.rt, "Press the keys…"));
    assert!(shows(&mut w.rt, "✓ Saved"));
    // Clear sends a shortcut of null.
    press(&mut w, "settings-shortcut-clear");
    idle(&mut w);
    assert_eq!(
        fields_of(&requests_of(&w.service, "set_quick_ask")[1]),
        json!({"shortcut": null})
    );
    assert!(shows(&mut w.rt, "Set a shortcut"));
}

#[test]
fn escape_and_tab_end_the_recording_and_send_nothing() {
    let mut w = shown();
    category(&mut w, "quick");
    recording(&mut w);
    assert!(w.rt.key_down(&KeyEvent::new("Escape")));
    w.rt.finish_rows();
    assert!(!shows(&mut w.rt, "Press the keys…"));
    assert!(shows(&mut w.rt, "⌃⌥Space"));
    recording(&mut w);
    w.rt.key_down(&KeyEvent::new("Tab"));
    w.rt.finish_rows();
    assert!(!shows(&mut w.rt, "Press the keys…"));
    assert!(requests_of(&w.service, "set_quick_ask").is_empty());
}

#[test]
fn a_chord_pressed_while_recording_is_the_shortcut_and_no_chord_of_the_window() {
    let mut w = shown();
    category(&mut w, "quick");
    recording(&mut w);
    let open = |w: &mut World| w.rt.state().state.open.as_ref().map(|o| o.bot.clone());
    let was = open(&mut w);
    // ⌘3 would open the third bot: here it is a key to record.
    assert!(w.rt.key_down(&KeyEvent::new("3").cmd()));
    w.service.wait_request(|r| r["type"] == "set_quick_ask");
    assert_eq!(
        fields_of(&requests_of(&w.service, "set_quick_ask")[0]),
        json!({"shortcut": "Cmd+3"})
    );
    assert_eq!(open(&mut w), was);
    assert_eq!(w.rt.state().screen, Screen::Settings);
}

#[test]
fn a_shortcut_the_service_refuses_shows_by_the_button() {
    let mut w = shown();
    category(&mut w, "quick");
    w.service.refuse(
        "set_quick_ask",
        "bad_request",
        "that shortcut is not one Quick Ask can use",
    );
    recording(&mut w);
    assert!(w.rt.key_down(&KeyEvent::new("Space").cmd()));
    idle(&mut w);
    assert!(shows(
        &mut w.rt,
        "that shortcut is not one Quick Ask can use"
    ));
    assert_eq!(error_banner(&w), None);
    assert!(shows(&mut w.rt, "⌃⌥Space"), "the saved one stays");
}

#[test]
fn the_switches_of_quick_ask_send_their_own_field() {
    let mut w = world();
    let state = Arc::new(Mutex::new(
        json!({"shortcut": "Ctrl+Alt+Space", "selection": true, "screenshot": false}),
    ));
    keeps(&w, "get_quick_ask", &state);
    let kept = Arc::clone(&state);
    w.service.answer_with("set_quick_ask", move |_, request| {
        let mut now = kept.lock().expect("lock");
        for name in ["selection", "screenshot"] {
            if let Some(value) = request.get(name) {
                now[name] = value.clone();
            }
        }
        now.clone()
    });
    open(&mut w);
    category(&mut w, "quick");
    assert_eq!(node(&mut w, "settings-selection")["checked"], true);
    assert_eq!(node(&mut w, "settings-screenshot")["checked"], false);
    press(&mut w, "settings-screenshot");
    w.service.wait_request(|r| r["type"] == "set_quick_ask");
    assert_eq!(
        fields_of(&requests_of(&w.service, "set_quick_ask")[0]),
        json!({"screenshot": true})
    );
    settle(&mut w.rt, |a| {
        a.state
            .pages
            .get(settings::QUICK)
            .is_some_and(|q| q["screenshot"] == true)
            && a.state.idle()
    });
    w.rt.finish_rows();
    assert_eq!(node(&mut w, "settings-screenshot")["checked"], true);
    press(&mut w, "settings-selection");
    idle(&mut w);
    assert_eq!(
        fields_of(&requests_of(&w.service, "set_quick_ask")[1]),
        json!({"selection": false})
    );
}

#[test]
fn without_the_helper_a_switch_that_is_off_cannot_be_turned_on() {
    let mut w = world();
    w.service.answer(
        "get_helper",
        json!({"installed": false, "path": "/Applications/Bate Helper.app", "connected": false,
        "accessibility": null, "screenRecording": null, "fullDiskAccess": null}),
    );
    open(&mut w);
    category(&mut w, "quick");
    assert!(shows(
        &mut w.rt,
        "Needs Bate Helper, on the Devices page. The screen, or a window you pick, goes with your question as a picture. macOS asks for Screen Recording the first time."
    ));
    assert!(
        !w.rt.press_key("settings-screenshot"),
        "it is off, and the helper is not there"
    );
    assert!(
        w.rt.press_key("settings-selection"),
        "one that is on can be turned off"
    );
    idle(&mut w);
    assert_eq!(
        fields_of(&only(&w, "set_quick_ask")),
        json!({"selection": false})
    );
}

// ---- Updates ----

fn update(state: &str, available: Option<&str>, error: Option<&str>) -> Value {
    json!({"state": state, "current": "0.9.0", "available": available, "error": error})
}

#[test]
fn a_release_that_is_ready_is_installed_when_the_person_says() {
    let mut w = shown();
    category(&mut w, "updates");
    assert!(shows(&mut w.rt, "Bate 0.9.0"));
    assert!(shows(
        &mut w.rt,
        "Version 0.9.1 is ready. Installs when no reply is running."
    ));
    assert!(has_key(&mut w.rt, "settings-check-update"));
    press(&mut w, "settings-install-update");
    idle(&mut w);
    assert_eq!(fields_of(&only(&w, "install_update")), json!({}));
}

#[test]
fn updates_say_what_each_state_means_and_which_buttons_it_has() {
    for (state, available, hint, check, install) in [
        (
            "off",
            None,
            "This build has no update key, so it does not update itself.",
            false,
            false,
        ),
        ("current", None, "It is up to date.", true, false),
        ("checking", None, "Checking…", true, false),
        (
            "waiting",
            Some("0.9.1"),
            "Version 0.9.1 is ready. Waiting for the replies to end. Bate restarts then.",
            true,
            true,
        ),
        ("error", None, "", true, false),
    ] {
        let mut w = world();
        w.service
            .answer("get_update", update(state, available, None));
        open(&mut w);
        category(&mut w, "updates");
        assert!(shows(&mut w.rt, "Bate 0.9.0"), "{state}");
        if !hint.is_empty() {
            assert!(shows(&mut w.rt, hint), "{state}: {hint}");
        }
        assert_eq!(
            has_key(&mut w.rt, "settings-check-update"),
            check,
            "{state}"
        );
        assert_eq!(
            has_key(&mut w.rt, "settings-install-update"),
            install,
            "{state}"
        );
        // A check is not pressed while one runs; an install not while it waits.
        if state == "checking" {
            assert!(!w.rt.press_key("settings-check-update"));
        }
        if state == "waiting" {
            assert!(!w.rt.press_key("settings-install-update"));
        }
    }
}

#[test]
fn a_check_asks_and_shows_what_the_service_says_is_wrong() {
    let mut w = world();
    w.service
        .answer("get_update", update("current", None, None));
    open(&mut w);
    category(&mut w, "updates");
    press(&mut w, "settings-check-update");
    idle(&mut w);
    assert_eq!(fields_of(&only(&w, "check_update")), json!({}));
    assert_eq!(
        requests_of(&w.service, "get_update").len(),
        2,
        "and the state is read again"
    );
    w.service.refuse(
        "check_update",
        "update_failed",
        "the release did not pass its check",
    );
    press(&mut w, "settings-check-update");
    idle(&mut w);
    assert!(shows(&mut w.rt, "the release did not pass its check"));
    assert_eq!(error_banner(&w), None);
}

#[test]
fn the_reason_the_last_check_failed_shows_under_the_version() {
    let mut w = world();
    w.service.answer(
        "get_update",
        update("error", None, Some("the feed could not be reached")),
    );
    open(&mut w);
    category(&mut w, "updates");
    assert!(shows(&mut w.rt, "the feed could not be reached"));
}

#[test]
fn the_update_is_read_again_when_the_service_says_it_changed() {
    let mut w = shown();
    category(&mut w, "updates");
    w.service
        .answer("get_update", update("current", None, None));
    w.service.send(json!({"type": "update_changed"}));
    settle(&mut w.rt, |a| {
        a.state
            .pages
            .get(settings::UPDATE)
            .is_some_and(|u| u["state"] == "current")
            && a.state.idle()
    });
    w.rt.finish_rows();
    assert!(shows(&mut w.rt, "It is up to date."));
}

// ---- Notifications ----

#[test]
fn notifications_section_changes_level_saves_quiet_hours_and_snoozes_deterministically() {
    let mut w = world();
    let state = Arc::new(Mutex::new(json!({
        "level": "approvals_only",
        "quietStart": "22:00",
        "quietEnd": "08:00",
        "snoozeUntilMs": 0
    })));
    keeps(&w, "get_notifications", &state);
    let kept = Arc::clone(&state);
    w.service
        .answer_with("set_notifications", move |_, request| {
            let mut now = kept.lock().expect("lock");
            for field in ["level", "quietStart", "quietEnd", "snoozeUntilMs"] {
                if let Some(value) = request.get(field) {
                    now[field] = value.clone();
                }
            }
            Reply {
                data: now.clone(),
                then: vec![json!({"type": "notifications_changed"})],
            }
        });
    open(&mut w);
    category(&mut w, "notifications");

    assert_eq!(
        chosen(&mut w.rt, "settings-notify-level"),
        "Approvals and problems"
    );
    assert_eq!(node(&mut w, "settings:quiet-start")["value"], "22:00");
    assert_eq!(node(&mut w, "settings:quiet-end")["value"], "08:00");
    assert!(shows(
        &mut w.rt,
        "Hold all notifications for a while. What still waits is told after."
    ));
    assert_eq!(
        node(&mut w, "settings-notify-snooze-clear")["disabled"],
        true
    );

    // Change level.
    choose(&mut w, "settings-notify-level", "Silent");
    settle(&mut w.rt, |a| {
        a.state
            .pages
            .get(settings::NOTIFICATIONS)
            .is_some_and(|p| p["level"] == "silent")
            && a.state.idle()
    });
    w.rt.finish_rows();
    assert_eq!(
        fields_of(&requests_of(&w.service, "set_notifications")[0]),
        json!({"level": "silent"})
    );
    assert_eq!(chosen(&mut w.rt, "settings-notify-level"), "Silent");
    assert!(shows(&mut w.rt, "✓ Saved"));

    // Clear quiet hours.
    press(&mut w, "settings-notify-quiet-clear");
    settle(&mut w.rt, |a| {
        a.state
            .pages
            .get(settings::NOTIFICATIONS)
            .is_some_and(|p| p["quietStart"] == "" && p["quietEnd"] == "")
            && a.state.idle()
    });
    w.rt.finish_rows();
    assert_eq!(
        fields_of(&requests_of(&w.service, "set_notifications")[1]),
        json!({"quietStart": "", "quietEnd": ""})
    );

    // Save new quiet hours.
    type_into(&mut w, "settings:quiet-start", "23:15");
    type_into(&mut w, "settings:quiet-end", "07:30");
    press(&mut w, "settings-notify-quiet-save");
    settle(&mut w.rt, |a| {
        a.state
            .pages
            .get(settings::NOTIFICATIONS)
            .is_some_and(|p| p["quietStart"] == "23:15" && p["quietEnd"] == "07:30")
            && a.state.idle()
    });
    w.rt.finish_rows();
    assert_eq!(
        fields_of(&requests_of(&w.service, "set_notifications")[2]),
        json!({"quietStart": "23:15", "quietEnd": "07:30"})
    );

    // Snooze 1 hour (deterministic from `picture_now()` 21:45 -> Today 22:45).
    let expected_1h = native::app::picture_now() as u64 + 3_600_000;
    press(&mut w, "settings-notify-snooze-1h");
    settle(&mut w.rt, |a| {
        a.state
            .pages
            .get(settings::NOTIFICATIONS)
            .is_some_and(|p| p["snoozeUntilMs"] == expected_1h)
            && a.state.idle()
    });
    w.rt.finish_rows();
    assert_eq!(
        fields_of(&requests_of(&w.service, "set_notifications")[3]),
        json!({"snoozeUntilMs": expected_1h})
    );
    assert!(shows(&mut w.rt, "Snoozed until Today 22:45."));
    assert_ne!(
        node(&mut w, "settings-notify-snooze-clear")["disabled"],
        true
    );

    // Snooze until tomorrow (Tomorrow 08:00).
    let expected_tomorrow =
        settings::until_tomorrow_ms(native::zone::Zone::Fixed(0), native::app::picture_now());
    press(&mut w, "settings-notify-snooze-tomorrow");
    settle(&mut w.rt, |a| {
        a.state
            .pages
            .get(settings::NOTIFICATIONS)
            .is_some_and(|p| p["snoozeUntilMs"] == expected_tomorrow)
            && a.state.idle()
    });
    w.rt.finish_rows();
    assert!(shows(&mut w.rt, "Snoozed until Tomorrow 08:00."));

    // Clear snooze.
    press(&mut w, "settings-notify-snooze-clear");
    settle(&mut w.rt, |a| {
        a.state
            .pages
            .get(settings::NOTIFICATIONS)
            .is_some_and(|p| p["snoozeUntilMs"] == 0)
            && a.state.idle()
    });
    w.rt.finish_rows();
    assert_eq!(
        fields_of(&requests_of(&w.service, "set_notifications")[5]),
        json!({"snoozeUntilMs": 0})
    );
    assert!(shows(
        &mut w.rt,
        "Hold all notifications for a while. What still waits is told after."
    ));
    assert_eq!(
        node(&mut w, "settings-notify-snooze-clear")["disabled"],
        true
    );
}

#[test]
fn a_refused_notifications_change_shows_by_its_row() {
    let mut w = shown();
    category(&mut w, "notifications");
    w.service.refuse(
        "set_notifications",
        "bad_request",
        "`99:00` is outside 00:00..23:59",
    );
    type_into(&mut w, "settings:quiet-start", "99:00");
    press(&mut w, "settings-notify-quiet-save");
    idle(&mut w);
    assert!(shows(&mut w.rt, "`99:00` is outside 00:00..23:59"));
    assert_eq!(error_banner(&w), None);
}

// ---- Bug report ----

#[test]
fn a_bug_report_is_exported_and_its_path_is_shown() {
    let mut w = shown();
    category(&mut w, "report");
    assert!(shows(&mut w.rt, "Logs and a summary of the settings"));
    assert!(shows(&mut w.rt, "Conversations are not included."));
    assert!(!shows(&mut w.rt, "Saved to"));
    press(&mut w, "settings-report");
    idle(&mut w);
    assert_eq!(fields_of(&only(&w, "export_report")), json!({}));
    assert!(shows(&mut w.rt, "Saved to"));
    assert!(shows(&mut w.rt, "/exports/report.zip"));
}

#[test]
fn a_bug_report_that_could_not_be_made_says_why() {
    let mut w = shown();
    category(&mut w, "report");
    w.service.refuse(
        "export_report",
        "export_failed",
        "the folder cannot be written",
    );
    press(&mut w, "settings-report");
    idle(&mut w);
    assert!(shows(&mut w.rt, "the folder cannot be written"));
    assert!(!shows(&mut w.rt, "Saved to"));
    assert_eq!(error_banner(&w), None);
}

// ---- Pictures ----

/// The goldens are in `tests/snapshots`, beside the scripts' folder and not beside this area's.
const SNAPSHOTS: [&str; 2] = ["--snapshots", "tests/snapshots"];

#[test]
fn settings_and_its_groups_look_as_they_did() {
    run_script("settings/screen", &SNAPSHOTS);
}

#[test]
fn the_shortcut_that_waits_for_the_keys_looks_as_it_did() {
    run_script("settings/recording", &SNAPSHOTS);
}

#[test]
fn a_select_looks_as_it_did() {
    run_script("settings/select", &SNAPSHOTS);
}

#[test]
fn the_code_for_pairing_a_device_looks_as_it_did() {
    run_script("settings/pairing", &SNAPSHOTS);
}

#[test]
fn a_page_of_settings_chosen_again_is_shown_from_its_top() {
    let mut w = shown();
    w.rt.resize((900.0, 420.0), 1.0);
    category(&mut w, "model");
    assert!(w.rt.scroll_to_end(settings::PAGE));
    native::window::rest(&mut w.rt);
    let offset = |w: &mut World| w.rt.scroll_offset(settings::PAGE).expect("it scrolls").1;
    let low = offset(&mut w);
    assert!(low > 40.0, "{low}");
    press(&mut w, "settings-nav-models");
    native::window::rest(&mut w.rt);
    let top = offset(&mut w);
    assert!(top < 40.0 && top < low, "{top}");
}
