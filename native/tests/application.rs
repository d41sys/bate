//! What the application has outside its windows, against the made-up service, as the web-view
//! window's shell has it: the menu bar with its items and chords, the item in the status bar, the
//! app that runs on with no window, and the note the service's start leaves. The system's own
//! parts (the menus, the Dock, `appd launch`) are not drawn here: a runtime with no window keeps
//! what it is asked (`take_app_requests`), and the menus are looked at and chosen from as the
//! person does (`press_menu`).

#![cfg(feature = "gui")]

mod support;

use native::app::App;
use native::bridge::Bridge;
use native::window::{runtime, settle};
use native::zone::Zone;
use std::path::Path;
use support::*;
use weft_platform::{Lifetime, Scene};

#[test]
fn the_application_runs_on_when_its_window_is_closed() {
    let w = world();
    assert!(w.rt.keeps_running());
    assert_eq!(Scene::lifetime(&w.rt), Lifetime::KeepRunning);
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
