//! What the application has outside its windows, against the made-up service, as the web-view
//! window's shell has it: the menu bar with its items and chords, the item in the status bar, the
//! app that runs on with no window, and the note the service's start leaves. The system's own
//! parts (the menus, the Dock, `appd launch`) are not drawn here: a runtime with no window keeps
//! what it is asked (`take_app_requests`), and the menus are looked at and chosen from as the
//! person does (`press_menu`).

#![cfg(feature = "gui")]

mod support;

use native::app::{App, Screen};
use native::bridge::Bridge;
use native::shell;
use native::window::{runtime, settle};
use native::zone::Zone;
use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use support::*;
use weft::{AppRequest, KeyEvent};
use weft_platform::{Entry, Found, Lifetime, MenuTarget, Scene, SharedScene, route_menu};

/// The titles of the entries of the menu `menu`, separators as `-`.
fn entries(w: &mut World, menu: &str) -> Vec<String> {
    let app = w.rt.menu_bar().expect("a menu bar").app.clone();
    let bar = w.rt.menu_bar().expect("a menu bar");
    let menu = bar
        .menus
        .iter()
        .find(|m| m.title == menu)
        .unwrap_or_else(|| panic!("no menu {menu}"));
    menu.entries
        .iter()
        .map(|e| match e {
            Entry::Item(i) => i.title.clone(),
            Entry::Standard(s) => s.title(&app),
            Entry::Separator => "-".to_owned(),
            Entry::Submenu(m) => m.title.clone(),
            Entry::Windows => "Windows".to_owned(),
        })
        .collect()
}

#[test]
fn the_menu_bar_has_the_menus_of_the_web_view_window() {
    let mut w = world();
    let titles: Vec<String> =
        w.rt.menu_bar()
            .expect("a menu bar")
            .menus
            .iter()
            .map(|m| m.title.clone())
            .collect();
    assert_eq!(titles, ["Bate", "File", "Edit", "View", "Window"]);
    assert_eq!(
        entries(&mut w, "Bate"),
        [
            "About Bate",
            "-",
            "Settings…",
            "-",
            "Services",
            "-",
            "Hide Bate",
            "Hide Others",
            "Show All",
            "-",
            "Quit Bate"
        ]
    );
    assert_eq!(
        entries(&mut w, "File"),
        ["New Bot", "New Window", "-", "Close Window"]
    );
    assert_eq!(
        entries(&mut w, "Edit"),
        [
            "Undo",
            "Redo",
            "-",
            "Cut",
            "Copy",
            "Paste",
            "Select All",
            "-",
            "Find…"
        ]
    );
    assert_eq!(
        entries(&mut w, "View"),
        ["Command Palette…", "-", "Enter Full Screen"]
    );
    assert_eq!(entries(&mut w, "Window"), ["Minimise", "Zoom"]);
}

#[test]
fn the_items_have_the_chords_of_the_window() {
    let mut w = world();
    for (path, chord) in [
        (["Bate", "Settings…"], "⌘,"),
        (["File", "New Bot"], "⌘N"),
        (["File", "New Window"], "⇧⌘N"),
        (["Edit", "Find…"], "⌘F"),
        (["View", "Command Palette…"], "⌘K"),
    ] {
        assert_eq!(
            w.rt.menu_item_chord(&path).as_deref(),
            Some(chord),
            "{path:?}"
        );
    }
    assert_eq!(
        w.rt.menu_item_chord(&["Bate", "Quit Bate"]).as_deref(),
        Some("⌘Q")
    );
}

#[test]
fn an_item_does_what_its_chord_does_and_asks_for_the_window() {
    let mut w = world();
    assert!(w.rt.press_menu(&["Bate", "Settings…"]));
    assert_eq!(w.rt.state().screen, Screen::Settings);
    assert!(w.rt.press_menu(&["File", "New Bot"]));
    assert_eq!(w.rt.state().screen, Screen::NewBot);
    assert!(w.rt.press_menu(&["View", "Command Palette…"]));
    assert!(w.rt.state().palette.open);
    w.rt.update(|app, _| native::palette::close(app));
    assert!(w.rt.press_menu(&["File", "New Window"]));
    assert_eq!(w.rt.windows().len(), 1, "another window of the app");
    // The first window may have been closed with the app running on, or be behind other windows or
    // in the Dock: each of these brings it forward.
    let shown =
        w.rt.take_app_requests()
            .into_iter()
            .filter(|r| *r == AppRequest::ShowMain)
            .count();
    assert_eq!(
        shown, 3,
        "Settings, New Bot and the palette; a new window is not the first"
    );
}

#[test]
fn find_opens_the_search_of_the_conversation() {
    let mut w = opened("b1");
    assert!(!has_key(&mut w.rt, "find-input"));
    assert!(w.rt.press_menu(&["Edit", "Find…"]));
    assert!(w.rt.take_app_requests().contains(&AppRequest::ShowMain));
    assert!(w.rt.state().talk.find.open);
    assert!(has_key(&mut w.rt, "find-input"));
}

#[test]
fn behind_a_sheet_that_is_open_the_page_items_are_off() {
    let mut w = world();
    for path in [
        ["Bate", "Settings…"],
        ["File", "New Bot"],
        ["File", "New Window"],
        ["Edit", "Find…"],
        ["View", "Command Palette…"],
    ] {
        assert!(w.rt.menu_item_enabled(&path), "{path:?} is on");
    }
    assert!(w.rt.press_menu(&["View", "Command Palette…"]));
    for path in [
        ["Bate", "Settings…"],
        ["File", "New Bot"],
        ["File", "New Window"],
        ["Edit", "Find…"],
        ["View", "Command Palette…"],
    ] {
        assert!(!w.rt.menu_item_enabled(&path), "{path:?} is off");
        assert!(!w.rt.press_menu(&path), "{path:?} does nothing");
    }
    assert_eq!(w.rt.windows().len(), 0);
    assert_eq!(w.rt.state().screen, Screen::Today);
}

#[test]
fn the_edit_items_act_on_the_box_that_has_the_focus() {
    let mut w = opened("b1");
    w.rt.update(|_, act| act.blur());
    for item in ["Undo", "Cut", "Copy", "Paste"] {
        assert!(
            !w.rt.menu_item_enabled(&["Edit", item]),
            "{item}: nothing has the focus"
        );
    }
    type_into(&mut w, native::app::COMPOSER, "ripe pears");
    assert!(w.rt.menu_item_enabled(&["Edit", "Select All"]));
    assert!(w.rt.menu_item_enabled(&["Edit", "Undo"]));
    assert!(
        !w.rt.menu_item_enabled(&["Edit", "Copy"]),
        "nothing is selected"
    );
    assert!(w.rt.press_menu(&["Edit", "Select All"]));
    assert!(w.rt.menu_item_enabled(&["Edit", "Cut"]));
    assert!(w.rt.press_menu(&["Edit", "Cut"]));
    assert_eq!(w.rt.state().message(), "");
    assert!(w.rt.press_menu(&["Edit", "Undo"]));
    assert_eq!(w.rt.state().message(), "ripe pears");
}

#[test]
fn quit_and_close_window_are_asked_of_the_application_and_the_window() {
    let mut w = world();
    assert!(w.rt.press_menu(&["Bate", "Quit Bate"]));
    assert_eq!(w.rt.take_app_requests(), [AppRequest::Quit]);
}

#[test]
fn the_application_runs_on_when_its_window_is_closed() {
    let w = world();
    assert!(w.rt.keeps_running());
    assert_eq!(Scene::lifetime(&w.rt), Lifetime::KeepRunning);
}

#[test]
fn the_status_item_opens_bate_makes_a_window_and_quits() {
    let mut w = world();
    let tray = w.rt.tray().expect("a status item").clone();
    assert!(tray.visible);
    assert_eq!(tray.tooltip.as_deref(), Some("Bate"));
    assert!(
        tray.icon
            .as_deref()
            .is_some_and(|png| png.starts_with(b"\x89PNG"))
    );
    let items: Vec<String> = tray
        .menu
        .entries
        .iter()
        .map(|e| match e {
            Entry::Item(i) => i.title.clone(),
            Entry::Standard(s) => s.title("Bate"),
            Entry::Separator => "-".into(),
            Entry::Submenu(m) => m.title.clone(),
            Entry::Windows => "Windows".to_owned(),
        })
        .collect();
    assert_eq!(
        items,
        [
            "Open Bate",
            "Quick Ask…",
            "New Window",
            "-",
            "Pause All Bots",
            "Resume All Bots",
            "-",
            "Quit Bate"
        ]
    );

    assert!(w.rt.press_tray_item(&["Open Bate"]));
    assert_eq!(w.rt.take_app_requests(), [AppRequest::ShowMain]);
    assert!(w.rt.press_tray_item(&["New Window"]));
    assert_eq!(w.rt.windows().len(), 1);
    assert!(w.rt.press_tray_item(&["Quit Bate"]));
    assert_eq!(w.rt.take_app_requests(), [AppRequest::Quit]);
}

/// "Open Bate" with the window open is a request to bring it forward, and it is one whatever hides
/// it (behind other windows, behind other programs, in the Dock): weft's host does the stepping
/// out of the Dock, the raising and the activating (`Act::show_main_window`), and asks nothing of
/// a window that is in front already.
#[test]
fn open_bate_brings_the_window_forward_whether_it_is_open_or_not() {
    let mut w = world();
    w.rt.frame();
    assert!(w.rt.press_tray_item(&["Open Bate"]));
    assert_eq!(w.rt.take_app_requests(), [AppRequest::ShowMain]);
    // The notification's click and a chord that needs the window do the same.
    w.rt.update(|app, act| app.show(act));
    assert_eq!(w.rt.take_app_requests(), [AppRequest::ShowMain]);
}

// ---- Another window, and menu items that go to the window that has the keys ----

/// The item at `path` of the first window's bar: its number and its chord, as the host has them.
fn item(rt: &mut weft::Runtime<App>, path: &[&str]) -> (u32, Option<weft_platform::KeyEvent>) {
    match rt.menu_bar().expect("a menu bar").find(path) {
        Some(Found::Item(i)) => (i.id, i.key.clone()),
        other => panic!("no item at {path:?}: {other:?}"),
    }
}

#[test]
fn an_item_goes_to_a_second_window_that_has_the_keys_and_brings_that_window_forward() {
    let mut w = world();
    assert!(w.rt.press_menu(&["File", "New Window"]));
    let second = &w.rt.state().palette.windows[0];
    assert!(second.is_open());
    let id = second.id();
    // What the host does when the second window has the keys: ask it first, with the item's chord.
    for (chord, screen) in [
        (KeyEvent::new(",").cmd(), Some(Screen::Settings)),
        (KeyEvent::new("n").cmd(), Some(Screen::NewBot)),
    ] {
        assert!(Scene::shortcut_chosen(&mut *second.runtime(), &chord));
        assert_eq!(Some(second.runtime().state().screen), screen);
        // It brings itself forward, not the first window.
        assert_eq!(
            second.runtime().take_app_requests(),
            [AppRequest::BringForward(id)]
        );
    }
    assert!(Scene::shortcut_chosen(
        &mut *second.runtime(),
        &KeyEvent::new("k").cmd()
    ));
    assert!(second.runtime().state().palette.open);
    assert_eq!(
        second.runtime().take_app_requests(),
        [AppRequest::BringForward(id)]
    );
    // The first window has not moved.
    assert_eq!(w.rt.state().screen, Screen::Today);
    assert!(!w.rt.state().palette.open);
    assert!(w.rt.take_app_requests().is_empty());
}

#[test]
fn the_menu_routes_a_chord_to_the_key_window_and_the_rest_to_the_first() {
    let World { rt, service } = world();
    let main = Rc::new(RefCell::new(rt));
    let sibling = main.borrow().state().sibling();
    let key = Rc::new(RefCell::new(runtime(sibling, (900.0, 600.0), 1.0, false)));
    let (key_scene, main_scene): (SharedScene, SharedScene) = (key.clone(), main.clone());

    let (id, chord) = item(&mut main.borrow_mut(), &["View", "Command Palette…"]);
    assert_eq!(
        route_menu(Some(&key_scene), &main_scene, id, chord.as_ref()),
        MenuTarget::KeyWindow
    );
    assert!(
        key.borrow().state().palette.open,
        "the key window's palette"
    );
    assert!(
        !main.borrow().state().palette.open,
        "not the first window's"
    );

    // With no key window, or the first window having the keys, the item is the first window's.
    let (id, chord) = item(&mut main.borrow_mut(), &["Bate", "Settings…"]);
    assert_eq!(
        route_menu(None, &main_scene, id, chord.as_ref()),
        MenuTarget::Main
    );
    assert_eq!(main.borrow().state().screen, Screen::Settings);
    let (id, chord) = item(&mut main.borrow_mut(), &["File", "New Bot"]);
    assert_eq!(
        route_menu(Some(&main_scene), &main_scene, id, chord.as_ref()),
        MenuTarget::Main
    );
    assert_eq!(main.borrow().state().screen, Screen::NewBot);
    assert_eq!(key.borrow().state().screen, Screen::Chat);
    drop(service);
}

// ---- The service's start ----

/// A made-up `Bate.app` whose `appd` answers `appd launch` with `script`.
struct Bundle(std::path::PathBuf);

impl Bundle {
    fn with(name: &str, script: &str) -> Bundle {
        Bundle::answering("launch", name, script)
    }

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

/// A window whose service is not there.
fn unconnected() -> World {
    let service = native::fixture::Fixture::start(native::fixture::Data::sample());
    let gone = std::env::temp_dir().join(format!("bate-no-service-{}.sock", std::process::id()));
    let app = App::new(Bridge::start(gone), Zone::Fixed(0), None, None);
    World {
        rt: runtime(app, (1180.0, 760.0), 1.0, false),
        service,
    }
}

#[test]
fn a_start_that_needs_the_persons_approval_is_said_while_the_service_is_not_there() {
    let bundle = Bundle::with(
        "approval",
        "echo 'requires approval: switch on Bate in Login Items'",
    );
    let mut w = unconnected();
    assert!(!shows(&mut w.rt, "approval"), "nothing yet");
    w.rt.update(|app, _| shell::launch_service(app, Some(bundle.path().to_path_buf())));
    settle(&mut w.rt, |a| a.shell.service_note.is_some());
    assert!(shows(&mut w.rt, "Connecting to the service…"));
    assert!(shows(
        &mut w.rt,
        "macOS needs your approval: switch on Bate in Login Items."
    ));
    assert!(has_key(&mut w.rt, "service-note"));
}

#[test]
fn a_start_that_failed_says_why() {
    let bundle = Bundle::with(
        "failed",
        "echo 'appd: move it to /Applications' >&2\nexit 1",
    );
    let mut w = unconnected();
    w.rt.update(|app, _| shell::launch_service(app, Some(bundle.path().to_path_buf())));
    settle(&mut w.rt, |a| a.shell.service_note.is_some());
    assert!(shows(
        &mut w.rt,
        "Bate's service could not be started: appd: move it to /Applications"
    ));
}

#[test]
fn a_start_that_went_well_says_nothing_and_a_connected_window_never_shows_the_note() {
    let bundle = Bundle::with("fine", "echo enabled");
    assert_eq!(native::service::run(bundle.path(), "launch"), None);

    // A connected window shows no note, whatever was said.
    let mut connected = world();
    connected
        .rt
        .update(|app, _| app.shell.service_note = Some("macOS needs your approval: x.".into()));
    assert!(!has_key(&mut connected.rt, "service-note"));
}
