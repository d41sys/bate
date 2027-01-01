//! Claude by the person's own plan: the steps say what is done and what is next, Bate installs
//! only its own connection, the sign-in is theirs, and then there is one bot on Claude Code and
//! its chat.

#![cfg(feature = "gui")]

mod support;

use native::app::{App, COMPOSER, picture_now};
use native::bridge::Bridge;
use native::first_run::FIRST_MESSAGE;
use native::fixture::{Data, Fixture};
use native::shell;
use native::shell_made_up;
use native::system::Quiet;
use native::window::settle;
use native::zone::Zone;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use support::*;

/// How far this Mac has got.
#[derive(Clone, Copy)]
struct Mac {
    claude: Option<&'static str>,
    too_old: bool,
    signed_in: Option<bool>,
    connection: bool,
    /// The version of a connection on this Mac that is too old to be run.
    old: Option<&'static str>,
    /// What the person types in Terminal to run `claude`.
    typed: &'static str,
}

const READY: Mac = Mac {
    claude: Some("2.1.330"),
    too_old: false,
    signed_in: Some(true),
    connection: true,
    old: None,
    typed: "claude",
};

fn answering(service: &Fixture, mac: Mac) -> Arc<Mutex<Mac>> {
    let mac = Arc::new(Mutex::new(mac));
    let held = Arc::clone(&mac);
    service.answer_with("claude_code", move |_, _| {
        let now = *held.lock().expect("lock");
        json!({"claude": now.claude.map(|_| "/Users/me/.local/bin/claude"),
            "version": now.claude, "tooOld": now.too_old, "signedIn": now.signed_in,
            "command": now.connection.then(|| json!(["claude-agent-acp"])),
            "typed": now.typed,
            "adapter": {"name": "claude-agent-acp", "version": null, "old": now.old}})
    });
    service.answer(
        "preview_agent",
        json!({"name": "claude-agent-acp", "description": "Connects Claude Code.",
            "version": "0.109.1", "home": "https://example.net", "installedVersion": null,
            "update": false, "packages": 3, "bytes": 4_200_000, "hosts": ["registry.example.net"],
            "node": 22, "runtime": {"path": "/usr/local/bin/node", "version": "22.1.0"},
            "missing": null}),
    );
    let held = Arc::clone(&mac);
    service.answer_with("install_agent", move |_, _| {
        held.lock().expect("lock").connection = true;
        json!({"name": "claude-agent-acp", "version": "0.109.1"})
    });
    service.answer("set_agent", json!({}));
    mac
}

/// The first screen of a new Mac, with the choice of Claude Code opened.
fn first_run(mac: Mac) -> (World, Arc<Mutex<Mac>>) {
    first_run_at(mac, (1180.0, 1100.0), false)
}

fn first_run_at(mac: Mac, size: (f32, f32), dark: bool) -> (World, Arc<Mutex<Mac>>) {
    let service = Fixture::start(Data::sample());
    shell_made_up::install(&service, false);
    service.change(|d| d.bots.clear());
    let mac = answering(&service, mac);
    let bridge = Bridge::start(service.socket().to_path_buf());
    let mut app = App::new(bridge, Zone::Fixed(0), Some(picture_now()), None);
    app.set_voice(Box::new(Quiet));
    let mut rt = native::window::runtime(app, size, 1.0, dark);
    rt.update(|app, _| shell::start(app));
    settle(&mut rt, |a| {
        a.connected() && native::first_run::needed(a) == Some(true) && a.state.idle()
    });
    rt.finish_rows();
    let mut w = World { rt, service };
    press(&mut w, "first-claude-plan/summary");
    done(&mut w);
    (w, mac)
}

fn done(w: &mut World) {
    settle(&mut w.rt, |a| a.state.idle());
    w.rt.finish_rows();
}

fn disabled(w: &mut World, key: &str) -> bool {
    node_of(&mut w.rt, key).expect("the button")["disabled"] == Value::Bool(true)
}

fn says(w: &mut World, words: &[&str]) {
    for words in words {
        assert!(shows(&mut w.rt, words), "{words}: {:#?}", texts(&mut w.rt));
    }
}

/// The word said of each step's mark.
fn stands(w: &mut World) -> [String; 4] {
    [1, 2, 3, 4].map(|n| {
        let step = node_of(&mut w.rt, &format!("claude-plan-step-{n}")).expect("the step");
        step["children"][0]["label"]
            .as_str()
            .expect("the mark is named")
            .to_owned()
    })
}

#[test]
fn the_connection_is_installed_with_one_press_that_says_what_it_downloads() {
    let (mut w, _) = first_run(Mac {
        connection: false,
        ..READY
    });
    assert_eq!(stands(&mut w), ["done", "to do now", "done", "not yet"]);
    says(&mut w, &["4.0 MiB from registry.example.net"]);
    assert!(requests_of(&w.service, "install_agent").is_empty());
    press(&mut w, "claude-plan-install");
    done(&mut w);
    assert_eq!(
        requests_of(&w.service, "install_agent")[0]["version"],
        "0.109.1"
    );
    assert_eq!(stands(&mut w), ["done", "done", "done", "to do now"]);
    says(&mut w, &["The connection to Claude Code is installed."]);
}

#[test]
fn a_sign_in_that_cannot_be_told_does_not_hold_the_setup_back() {
    let (mut w, _) = first_run(Mac {
        signed_in: None,
        ..READY
    });
    says(&mut w, &["your first message will show it"]);
    press(&mut w, "claude-plan-disk");
    w.rt.finish_rows();
    assert!(!disabled(&mut w, "claude-plan-start"));
}

#[test]
fn a_checked_setup_makes_one_bot_on_claude_code_and_opens_its_chat() {
    let (mut w, _) = first_run(READY);
    assert_eq!(stands(&mut w), ["done", "done", "done", "to do now"]);
    press(&mut w, "claude-plan-disk");
    w.rt.finish_rows();
    press(&mut w, "claude-plan-start");
    settle(&mut w.rt, |a| {
        a.state.compose.is_some() || !a.state.bots.is_empty()
    });
    done(&mut w);
    assert_eq!(requests_of(&w.service, "create_bot").len(), 1);
    let set = &requests_of(&w.service, "set_agent")[0];
    assert_eq!(set["command"], json!(["claude-agent-acp"]));
    assert_eq!(set["wholeDisk"], true);
    assert!(requests_of(&w.service, "set_disk_access").is_empty());
    let box_ = node_of(&mut w.rt, COMPOSER).expect("the box");
    assert!(box_.to_string().contains(FIRST_MESSAGE), "{box_}");
}

#[test]
fn a_retry_after_a_failure_goes_on_with_the_bot_it_made() {
    let (mut w, _) = first_run(READY);
    w.service
        .refuse("set_agent", "conflict", "Ada cannot have the whole disk");
    press(&mut w, "claude-plan-disk");
    w.rt.finish_rows();
    press(&mut w, "claude-plan-start");
    settle(&mut w.rt, |a| !a.state.bots.is_empty() && a.state.idle());
    done(&mut w);
    says(
        &mut w,
        &[
            "Ada cannot have the whole disk",
            "Finish setting up your bot",
        ],
    );
    press(&mut w, "claude-plan-start");
    done(&mut w);
    assert_eq!(requests_of(&w.service, "create_bot").len(), 1);
    assert_eq!(requests_of(&w.service, "set_agent").len(), 2);
}

#[test]
fn settings_and_a_bots_engine_offer_the_same_choice() {
    let mut w = opened("b1");
    answering(&w.service, READY);
    w.rt.update(|app, _| shell::start(app));
    press(&mut w, "settings");
    done(&mut w);
    category(&mut w, "claude-plan");
    press(
        &mut w,
        &format!("{}/summary", native::settings::CLAUDE_STEPS),
    );
    done(&mut w);
    says(
        &mut w,
        &[
            "with your own Claude plan",
            "You are signed in to Claude Code.",
        ],
    );

    press(&mut w, native::settings::BACK);
    press(&mut w, "bot-b1");
    go_page(&mut w, SETTINGS_PAGE);
    done(&mut w);
    choose(
        &mut w,
        "bot:b1:engine",
        "Claude Code on this Mac, with your own Claude plan",
    );
    done(&mut w);
    says(
        &mut w,
        &["You are signed in to Claude Code.", "Use Claude Code"],
    );
    // Choosing it, and allowing the disk, change nothing by themselves.
    press(&mut w, "claude-plan-disk");
    done(&mut w);
    says(&mut w, &["It takes effect when you press Use Claude Code."]);
    assert!(requests_of(&w.service, "set_disk_access").is_empty());
    assert!(requests_of(&w.service, "set_agent").is_empty());
    press(&mut w, "claude-plan-start");
    done(&mut w);
    let set = requests_of(&w.service, "set_agent");
    assert_eq!(set.len(), 1);
    assert_eq!(
        (&set[0]["bot"], &set[0]["wholeDisk"]),
        (&json!("b1"), &json!(true))
    );
}
