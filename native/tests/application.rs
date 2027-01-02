//! What the application has outside its windows, against the made-up service, as the web-view
//! window's shell has it: the menu bar with its items and chords, the item in the status bar, the
//! app that runs on with no window, and the note the service's start leaves. The system's own
//! parts (the menus, the Dock, `appd launch`) are not drawn here: a runtime with no window keeps
//! what it is asked (`take_app_requests`), and the menus are looked at and chosen from as the
//! person does (`press_menu`).

#![cfg(feature = "gui")]

mod support;

use native::app::{App, Screen};
use native::attention::AttentionItem;
use native::bridge::Bridge;
use native::window::{runtime, settle};
use native::zone::Zone;
use serde_json::{Value, json};
use std::path::Path;
use support::*;
use weft::{AppRequest, Runtime};
use weft_platform::{Entry, Item, Lifetime, Scene};

#[test]
fn the_application_runs_on_when_its_window_is_closed() {
    let w = world();
    assert!(w.rt.keeps_running());
    assert_eq!(Scene::lifetime(&w.rt), Lifetime::KeepRunning);
}

// ---- What waits and what works, in the menu bar ----

/// A conversation as `list_attention` says it: one that waits for an answer, or one at work.
fn chat(bot: &str, conversation: &str, title: &str, waits: bool) -> Value {
    let questions = if waits {
        json!([{"question": format!("q-{conversation}"), "title": "Run it?", "options": ["Allow", "Deny"]}])
    } else {
        json!([])
    };
    json!({"bot": bot, "conversation": conversation, "title": title, "atMs": 1,
        "busy": !waits, "questions": questions})
}

fn set(w: &mut World, chats: Value) {
    let items: Vec<AttentionItem> = serde_json::from_value(chats).expect("items");
    w.rt.update(|app, _| app.state.attention = Some(items));
}

/// The items of the status item's menu that are the app's own.
fn items(rt: &mut Runtime<App>) -> Vec<Item> {
    let tray = rt.tray().expect("a status item");
    (tray.menu.entries.iter())
        .filter_map(|e| match e {
            Entry::Item(item) => Some(item.clone()),
            _ => None,
        })
        .collect()
}

/// The lines over Open Bate.
fn lines(rt: &mut Runtime<App>) -> Vec<String> {
    (items(rt).into_iter().map(|i| i.title))
        .take_while(|t| t != "Open Bate")
        .collect()
}

fn number(rt: &mut Runtime<App>) -> Option<String> {
    rt.tray().expect("a status item").title.clone()
}

fn open_chat(rt: &Runtime<App>) -> (String, String) {
    let open = rt.state().state.open.as_ref().expect("an open chat");
    (
        open.bot.clone(),
        open.conversation.clone().unwrap_or_default(),
    )
}

fn name_of(w: &World, bot: &str) -> String {
    let mut bots = w.rt.state().state.bots.iter();
    bots.find(|b| b.id == bot).expect("the bot").name.clone()
}

#[test]
fn the_menu_bar_counts_what_waits_and_a_line_opens_its_chat_with_no_window() {
    let mut w = world();
    let (b1, b2) = (name_of(&w, "b1"), name_of(&w, "b2"));
    set(
        &mut w,
        json!([
            chat("b1", "c-b1-plums", "Plums", true),
            chat("b2", "c-b2", "", true),
            chat("b1", "c-b1-pears", "Pears\u{202E}", false),
        ]),
    );
    assert_eq!(number(&mut w.rt).as_deref(), Some("2"));
    let plums = format!("{b1}: Plums");
    assert_eq!(
        lines(&mut w.rt),
        [
            "Needs You (2)".to_owned(),
            plums.clone(),
            format!("{b2}: Untitled"),
            "Working".to_owned(),
            format!("{b1}: Pears[U+202E]"),
        ]
    );
    w.rt.update(native::notify::after_lines);
    assert_eq!(
        w.rt.take_app_requests(),
        [AppRequest::Badge(Some("2".to_owned()))],
        "the Dock has the same number"
    );

    // No window is open here: choosing a line asks for one.
    assert!(w.rt.press_tray_item(&[&plums]));
    assert_eq!(w.rt.take_app_requests(), [AppRequest::ShowMain]);
    assert_eq!(open_chat(&w.rt), ("b1".into(), "c-b1-plums".into()));

    set(&mut w, json!([]));
    assert_eq!(number(&mut w.rt), None);
    assert!(lines(&mut w.rt).is_empty());
}

#[test]
fn an_answered_question_takes_its_line_away_and_nothing_new_makes_no_new_menu() {
    let mut w = world();
    let line = format!("{}: Notes about the orchard", name_of(&w, "b3"));
    assert!(lines(&mut w.rt).contains(&line));
    let asked = (w.rt.state().state.attention.iter().flatten())
        .find(|i| i.bot == "b3")
        .expect("b3 waits")
        .clone();
    let _ = Scene::tray(&mut w.rt);
    w.rt.update(|_, _| {});
    assert!(Scene::tray(&mut w.rt).is_none(), "nothing changed");

    // The list is not asked again before the line is gone.
    w.service.hold("list_attention");
    let question = asked.questions[0].question.clone();
    (w.rt).update(|app, _| app.answer_in("b3", &asked.conversation, &question, "Deny"));
    settle(&mut w.rt, |a| {
        (a.state.attention.iter().flatten()).all(|i| i.questions.is_empty())
    });
    assert!(!lines(&mut w.rt).contains(&line));
    assert_eq!(number(&mut w.rt), None);
    w.service.release("list_attention");
}

#[test]
fn what_is_over_five_is_on_today_and_a_bot_is_called_what_it_is_called_now() {
    let mut w = world();
    let many = |n: usize, waits: bool| -> Vec<Value> {
        (0..n)
            .map(|i| chat("b1", &format!("c{waits}{i}"), &format!("Chat {i}"), waits))
            .collect()
    };
    let mut all = many(7, true);
    all.extend(many(6, false));
    set(&mut w, json!(all));
    assert_eq!(number(&mut w.rt).as_deref(), Some("7"));
    let shown = lines(&mut w.rt);
    assert_eq!(shown.len(), 1 + 5 + 1 + 5 + 1, "{shown:?}");
    assert!(w.rt.press_tray_item(&["Show All on Today"]));
    assert_eq!(w.rt.state().screen, Screen::Today);
    assert_eq!(w.rt.take_app_requests(), [AppRequest::ShowMain]);

    set(&mut w, json!(many(5, true)));
    assert!(!lines(&mut w.rt).contains(&"Show All on Today".to_owned()));
    // What waits and is no conversation is in the number, and on Today.
    w.service.answer(
        "list_today",
        json!({"briefs": [], "runs": [], "spend": [], "missed": [],
            "undelivered": native::fixture::undelivered(1)}),
    );
    w.service.send(json!({"type": "outbox_changed"}));
    settle(&mut w.rt, |a| native::today::waiting(a) == 6);
    assert_eq!(number(&mut w.rt).as_deref(), Some("6"));
    assert!(lines(&mut w.rt).contains(&"Show All on Today".to_owned()));
    w.rt.update(|app, _| {
        let mut bots = app.state.bots.iter_mut();
        bots.find(|b| b.id == "b1").expect("b1").name = "Renamed".into();
    });
    assert_eq!(lines(&mut w.rt)[1], "Renamed: Chat 0");
    w.rt.update(|app, _| app.state.bots.retain(|b| b.id != "b1"));
    assert!(!lines(&mut w.rt).iter().any(|l| l.contains("Chat")));
}

/// The system keeps an open menu as it was and says only the place of the line that was chosen.
#[test]
fn a_line_of_an_open_menu_opens_the_chat_it_says_whatever_changed_meanwhile() {
    let mut w = world();
    let plums = chat("b1", "c-b1-plums", "Plums", true);
    let pears = chat("b1", "c-b1-pears", "Pears", true);
    set(&mut w, json!([plums, pears]));
    let seen = items(&mut w.rt);
    let aimed = seen.iter().find(|i| i.title.ends_with("Pears")).unwrap().id;
    let _ = Scene::tray(&mut w.rt);

    let open = w.rt.state().shell.menus.open.clone();
    let first = open.began();
    set(&mut w, json!([pears]));
    assert!(Scene::tray(&mut w.rt).is_none(), "the open menu is let be");
    Scene::menu_chosen(&mut w.rt, aimed);
    assert_eq!(open_chat(&w.rt), ("b1".into(), "c-b1-pears".into()));

    // Opened again before the first was done with: the second still holds.
    let second = open.began();
    assert!(!open.ended(first));
    w.rt.update(|_, _| {});
    assert!(Scene::tray(&mut w.rt).is_none());
    // The bot is deleted while its line is in sight.
    w.rt.update(|app, _| app.state.bots.retain(|b| b.id != "b1"));
    Scene::menu_chosen(&mut w.rt, aimed);
    assert_eq!(w.rt.state().screen, Screen::Today);
    assert!(open.ended(second));
    w.rt.update(|_, _| {});
    assert!(Scene::tray(&mut w.rt).is_some());
    assert!(!lines(&mut w.rt).iter().any(|l| l.ends_with("Pears")));
}

#[test]
fn the_switch_takes_the_number_away_and_is_kept_for_the_next_time() {
    let dir = std::env::temp_dir().join(format!("native-number-{}", std::process::id()));
    let file = dir.join("look");
    let next = |file: &Path| {
        let mut page = native::settings::Page::default();
        page.keep_in(file.to_path_buf());
        page.menu_number
    };
    let mut w = world();
    w.rt.update(|app, _| app.settings.keep_in(file.clone()));
    set(&mut w, json!([chat("b1", "c-b1-plums", "Plums", true)]));
    assert_eq!(number(&mut w.rt).as_deref(), Some("1"), "on at first");
    category(&mut w, "appearance");
    press(&mut w, "settings-menu-number");
    w.rt.run_proxied();
    set(&mut w, json!([chat("b1", "c-b1-plums", "Plums", true)]));
    assert_eq!(number(&mut w.rt), None);
    assert_eq!(lines(&mut w.rt)[0], "Needs You (1)");
    assert!(!next(&file));
    press(&mut w, "settings-menu-number");
    assert!(next(&file));
    assert_eq!(number(&mut w.rt).as_deref(), Some("1"));
    let _ = std::fs::remove_dir_all(dir);
}

// ---- Another window, and menu items that go to the window that has the keys ----

// ---- The service's start ----

/// A made-up `Bate.app` whose `appd` answers `appd launch` with `script`.
struct Bundle(std::path::PathBuf);

impl Bundle {
    /// One whose `appd` knows `command` and no other.
    fn answering(command: &str, name: &str, script: &str) -> Bundle {
        let app = std::env::temp_dir().join(format!("bate-app-{name}-{}.app", std::process::id()));
        let bin = app.join("Contents/MacOS");
        std::fs::create_dir_all(&bin).expect("a folder");
        let appd = bin.join("appd");
        std::fs::write(
            &appd,
            format!("#!/bin/sh\n[ \"$1\" = {command} ] || exit 2\n{script}\n"),
        )
        .expect("a script");
        std::process::Command::new("chmod")
            .arg("+x")
            .arg(&appd)
            .status()
            .expect("chmod");
        Bundle(app)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Bundle {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_service_of_another_build_is_said_and_restarting_it_connects_or_says_what_is_left_to_do() {
    use std::io::Write;
    use std::os::unix::net::UnixListener;
    let socket = std::env::temp_dir().join(format!("bate-other-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket).expect("a socket");
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let line = b"{\"type\":\"refused\",\"code\":\"other_signer\",\"error\":\"no\"}\n";
            let _ = stream.and_then(|mut s| s.write_all(line));
        }
    });
    let app = App::new(Bridge::start(socket.clone()), Zone::Fixed(0), None, None);
    let mut rt = runtime(app, (1180.0, 760.0), 1.0, false);
    settle(&mut rt, |a| a.bridge().refused());
    let words = native::shell::OTHER_BUILD;
    assert!(shows(&mut rt, words));
    assert!(!shows(&mut rt, "Connecting to the service…"));
    assert!(
        !has_key(&mut rt, "service-restart"),
        "this program is in no app whose service it could restart"
    );

    // One that cannot be restarted says why, and it can be asked again.
    let failing = Bundle::answering("restart", "restart-no", "echo 'appd: not now' >&2\nexit 1");
    rt.update(|app, _| app.shell.bundle = Some(failing.path().to_path_buf()));
    assert!(rt.press_key("service-restart"));
    settle(&mut rt, |a| a.shell.service_note.is_some());
    assert!(shows(&mut rt, "appd: not now"));
    assert!(shows(&mut rt, words));

    // Restarted, and still of another build: the window is the one to open again.
    let fine = Bundle::answering("restart", "restart-yes", "echo enabled");
    rt.update(|app, _| app.shell.bundle = Some(fine.path().to_path_buf()));
    assert!(rt.press_key("service-restart"));
    settle(&mut rt, |a| {
        a.shell.start == native::shell::Start::Restarted
    });
    assert!(shows(&mut rt, "quit Bate and open it again"));
    assert!(!has_key(&mut rt, "service-note"), "the old reason is gone");
    let _ = std::fs::remove_file(&socket);
}
