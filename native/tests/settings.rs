//! The app's Settings, through the window: every section reads what the service says, every
//! change is made by pressing or typing and sends the request the page sends, and what the service
//! answers or refuses shows by the control that made it.

#![cfg(feature = "gui")]

mod support;

use native::settings::{self, Look};
use native::window::rest;
use native::window::settle;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use support::*;
use weft::SchemeChoice;

const KEYS: [&str; 12] = [
    native::settings_about::ABOUT,
    native::settings_prompts::PROMPTS,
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

// ---- Appearance ----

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

// ---- ChatGPT ----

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
        json!({"url": "http://127.0.0.1:1234/v1", "key": "sk-test", "pictureModel": ""}),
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

// ---- Bate Helper ----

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

// ---- Quick Ask ----

// ---- Updates ----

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

// ---- Backup ----

#[test]
fn a_backup_needs_the_same_password_twice_and_a_restore_says_what_comes_back_first() {
    let mut w = shown();
    category(&mut w, "backup");
    press(&mut w, "settings-backup");
    type_into(&mut w, "settings-backup-password", "orchard");
    assert!(shows(&mut w.rt, "At least 8 characters."));
    type_into(&mut w, "settings-backup-again", "orchard in June");
    assert!(shows(&mut w.rt, "The two passwords are not the same."));
    assert!(
        !w.rt.press_key("settings-backup-go"),
        "no folder is asked for yet"
    );
    type_into(&mut w, "settings-backup-password", " in June");
    press(&mut w, "settings-backup-go");
    assert!(w.rt.answer_panel(vec!["/Volumes/Orchard".into()]));
    idle(&mut w);
    assert_eq!(
        fields_of(&only(&w, "make_backup")),
        json!({"folder": "/Volumes/Orchard", "password": "orchard in June"})
    );
    rest(&mut w.rt);
    assert!(!has_key(&mut w.rt, "settings-backup-sheet"));
    assert!(shows(
        &mut w.rt,
        "Saved to /Volumes/Orchard/Bate 2026-07-01 at 09.30.05.batebackup: 3 bots and 12 chats, 46.1 MiB."
    ));

    press(&mut w, "settings-restore");
    assert!(w.rt.answer_panel(vec!["/Volumes/Orchard/one.batebackup".into()]));
    idle(&mut w);
    type_into(&mut w, "settings-backup-password", "orchard in June");
    press(&mut w, "settings-restore-go");
    idle(&mut w);
    let fields = json!({"path": "/Volumes/Orchard/one.batebackup", "password": "orchard in June"});
    assert_eq!(fields_of(&only(&w, "check_backup")), fields);
    assert!(requests_of(&w.service, "restore_backup").is_empty());
    press(&mut w, "settings-restore-go");
    idle(&mut w);
    let mut fields = fields;
    fields["backup"] = json!("b1");
    assert_eq!(fields_of(&only(&w, "restore_backup")), fields);
    rest(&mut w.rt);
    assert!(!has_key(&mut w.rt, "settings-restore-sheet"));

    press(&mut w, "settings-go-back");
    rest(&mut w.rt);
    assert!(requests_of(&w.service, "undo_restore").is_empty());
    press(&mut w, "settings-go-back-go");
    idle(&mut w);
    assert_eq!(fields_of(&only(&w, "undo_restore")), json!({}));
}

/// The sheet of a new backup is filled in and its folder chosen.
fn back_up(w: &mut World) {
    press(w, "settings-backup");
    type_into(w, "settings-backup-password", "orchard in June");
    type_into(w, "settings-backup-again", "orchard in June");
    press(w, "settings-backup-go");
    assert!(w.rt.answer_panel(vec!["/Volumes/Orchard".into()]));
}

#[test]
fn a_backup_that_went_does_not_shut_the_next_sheet_and_one_that_did_not_is_said_without_it() {
    let mut w = shown();
    category(&mut w, "backup");
    back_up(&mut w);
    idle(&mut w);
    press(&mut w, "settings-backup");
    hear(&mut w);
    assert!(has_key(&mut w.rt, "settings-backup-sheet"));
    press(&mut w, "settings-backup-cancel");

    w.service
        .refuse("make_backup", "no_space", "The disk has no room for it.");
    back_up(&mut w);
    idle(&mut w);
    press(&mut w, "settings-backup-cancel");
    assert!(!has_key(&mut w.rt, "settings-backup-sheet"));
    assert!(shows(&mut w.rt, "The disk has no room for it."));
}

#[test]
fn what_one_backup_holds_is_not_taken_for_the_next_one() {
    let mut w = shown();
    category(&mut w, "backup");
    let choose = |w: &mut World, path: &str| {
        press(w, "settings-restore");
        assert!(w.rt.answer_panel(vec![path.into()]));
        rest(&mut w.rt);
        type_into(w, "settings-backup-password", "orchard in June");
    };
    w.service.hold("check_backup");
    choose(&mut w, "/Volumes/Orchard/one.batebackup");
    press(&mut w, "settings-restore-go");
    sent(&w, |r| r["type"] == "check_backup");
    press(&mut w, "settings-backup-cancel");
    choose(&mut w, "/Volumes/Orchard/two.batebackup");
    // The answer about the first one comes late.
    w.service.release("check_backup");
    hear(&mut w);
    press(&mut w, "settings-restore-go");
    sent(&w, |r| {
        r["type"] == "check_backup" && r["path"] == "/Volumes/Orchard/two.batebackup"
    });
    idle(&mut w);
    assert!(requests_of(&w.service, "restore_backup").is_empty());
}

// ---- Notifications ----

// ---- What is typed while a save is on its way ----

#[test]
fn what_is_typed_while_a_save_is_on_its_way_stays() {
    use native::settings_prompts::{NAME, NEW, SAVE, TEXT};
    let mut w = shown();
    w.service.answer("set_provider", json!({}));
    w.service.hold("set_provider");
    category(&mut w, "model");
    type_into(&mut w, "settings:url", "/one");
    press(&mut w, "settings-save");
    sent(&w, |r| r["type"] == "set_provider");
    type_into(&mut w, "settings:url", "/two");
    let typed = node(&mut w, "settings:url")["value"].clone();
    w.service.release("set_provider");
    idle(&mut w);
    assert_eq!(node(&mut w, "settings:url")["value"], typed);

    w.service.answer("set_saved_prompt", json!({}));
    w.service.hold("set_saved_prompt");
    category(&mut w, "prompts");
    press(&mut w, NEW);
    type_into(&mut w, NAME, "letter");
    type_into(&mut w, TEXT, "Hello");
    press(&mut w, SAVE);
    sent(&w, |r| r["type"] == "set_saved_prompt");
    type_into(&mut w, TEXT, " there");
    w.service.release("set_saved_prompt");
    idle(&mut w);
    rest(&mut w.rt);
    assert_eq!(node(&mut w, TEXT)["value"], "Hello there");
}

// ---- Bug report ----

// ---- Pictures ----

/// What the field `key` holds is chosen whole, so that what is typed next takes its place.
fn again(w: &mut World, key: &str) {
    assert!(w.rt.focus(key));
    w.rt.key_down(&weft::KeyEvent::new("a").cmd());
}

#[test]
fn a_saved_prompt_is_written_changed_and_deleted_and_no_command_gives_up_its_name() {
    use native::settings_prompts::{NAME, NEW, SAVE, TEXT};
    let kept = Arc::new(Mutex::new(json!({"prompts": []})));
    let mut w = world();
    keeps(&w, "list_saved_prompts", &kept);
    open(&mut w);
    press(&mut w, NEW);
    rest(&mut w.rt);
    type_into(&mut w, NAME, "Plan");
    type_into(&mut w, TEXT, "Hello {cursor}");
    press(&mut w, SAVE);
    idle(&mut w);
    assert!(shows(&mut w.rt, "/plan is a command of the chat already."));
    assert!(requests_of(&w.service, "set_saved_prompt").is_empty());

    // What the service refuses shows in the form too, which keeps what was typed.
    w.service.refuse(
        "set_saved_prompt",
        "taken",
        "Maple has a skill with this name.",
    );
    again(&mut w, NAME);
    type_into(&mut w, NAME, "My Letter");
    press(&mut w, SAVE);
    idle(&mut w);
    assert!(shows(&mut w.rt, "Maple has a skill with this name."));
    *kept.lock().unwrap() = json!({"prompts": [{"name": "my-letter", "text": "Hello {cursor}"}]});
    w.service.answer("set_saved_prompt", json!({}));
    press(&mut w, SAVE);
    idle(&mut w);
    rest(&mut w.rt);
    assert!(!has_key(&mut w.rt, SAVE), "the form is shut");
    let asked = requests_of(&w.service, "set_saved_prompt");
    assert_eq!(asked.last().unwrap()["name"], "my-letter");
    assert_eq!(asked.last().unwrap()["text"], "Hello {cursor}");

    press(&mut w, "settings-prompt-edit-my-letter");
    rest(&mut w.rt);
    assert_eq!(node(&mut w, TEXT)["value"], "Hello {cursor}");
    again(&mut w, NAME);
    type_into(&mut w, NAME, "letter");
    // The service goes on saying things while the person writes: the form stays.
    w.service.send(json!({"type": "saved_prompts_changed"}));
    idle(&mut w);
    rest(&mut w.rt);
    assert_eq!(node(&mut w, NAME)["value"], "letter");
    press(&mut w, SAVE);
    sent(&w, |r| {
        r["type"] == "set_saved_prompt" && r["name"] == "letter" && r["was"] == "my-letter"
    });
    idle(&mut w);
    rest(&mut w.rt);

    press(&mut w, "settings-prompt-delete-my-letter");
    rest(&mut w.rt);
    assert!(requests_of(&w.service, "delete_saved_prompt").is_empty());
    press(&mut w, "settings-prompt-gone-my-letter");
    sent(&w, |r| {
        r["type"] == "delete_saved_prompt" && r["name"] == "my-letter"
    });
}
