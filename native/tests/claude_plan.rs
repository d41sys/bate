//! Claude by the person's own plan, from the first screen: what is missing is said with one button
//! for each step Bate may take, the sign-in is theirs, and then there is a bot and its chat.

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

/// Where this Mac has got to: whether the adapter is installed.
fn first_run(adapter: bool) -> (World, Arc<Mutex<bool>>) {
    let service = Fixture::start(Data::sample());
    shell_made_up::install(&service, false);
    service.change(|d| d.bots.clear());
    let installed = Arc::new(Mutex::new(adapter));
    let held = Arc::clone(&installed);
    service.answer_with("claude_code", move |_, _| {
        let there = *held.lock().expect("lock");
        json!({"claude": "/Users/me/.local/bin/claude",
            "command": there.then(|| json!(["claude-agent-acp"])),
            "adapter": {"name": "claude-agent-acp", "version": there.then_some("0.109.1")}})
    });
    service.answer(
        "preview_agent",
        json!({"name": "claude-agent-acp", "description": "Connects Claude Code.",
            "version": "0.109.1", "home": "https://example.net", "installedVersion": null,
            "update": false, "packages": 3, "bytes": 4_200_000, "hosts": ["registry.example.net"],
            "node": 22, "runtime": {"path": "/usr/local/bin/node", "version": "22.1.0"},
            "missing": null}),
    );
    let held = Arc::clone(&installed);
    service.answer_with("install_agent", move |_, _| {
        *held.lock().expect("lock") = true;
        json!({"name": "claude-agent-acp", "version": "0.109.1"})
    });
    for command in ["set_disk_access", "set_agent"] {
        service.answer(command, json!({}));
    }
    let bridge = Bridge::start(service.socket().to_path_buf());
    let mut app = App::new(bridge, Zone::Fixed(0), Some(picture_now()), None);
    app.set_voice(Box::new(Quiet));
    let mut rt = native::window::runtime(app, (1180.0, 900.0), 1.0, false);
    rt.update(|app, _| shell::start(app));
    settle(&mut rt, |a| {
        a.connected() && native::first_run::needed(a) == Some(true) && a.state.idle()
    });
    rt.finish_rows();
    (World { rt, service }, installed)
}

fn open_the_choice(w: &mut World) {
    press(w, "first-claude-plan/summary");
    settle(&mut w.rt, |a| {
        a.state.pages.get("shell:claude-code").is_some() && a.state.idle()
    });
    w.rt.finish_rows();
}

fn done(w: &mut World) {
    settle(&mut w.rt, |a| a.state.idle());
    w.rt.finish_rows();
}

/// Writes the window's picture to `BATE_PICS`, where one is asked for.
fn picture(w: &mut World, name: &str) {
    let Some(dir) = std::env::var_os("BATE_PICS") else {
        return;
    };
    let image = w.rt.snapshot().expect("a picture");
    let path = std::path::Path::new(&dir).join(format!("{name}.png"));
    std::fs::write(path, weft_gfx::encode_png(&image)).expect("written");
}

#[test]
fn what_is_missing_is_said_with_a_button_for_each_step_bate_may_take() {
    let (mut w, _) = first_run(false);
    assert!(shows(
        &mut w.rt,
        "Claude Code on this Mac, with your own Claude plan"
    ));
    open_the_choice(&mut w);
    for words in [
        "It is on this Mac: /Users/me/.local/bin/claude",
        "Do this yourself: open Terminal, run claude and sign in",
        "Allow the whole disk",
    ] {
        assert!(shows(&mut w.rt, words), "{words}");
    }
    picture(&mut w, "first-run-claude-missing");
    press(&mut w, "claude-plan-look");
    done(&mut w);
    assert!(shows(&mut w.rt, "Version 0.109.1: 3 packages"));
    assert!(requests_of(&w.service, "install_agent").is_empty());
    press(&mut w, "claude-plan-install");
    done(&mut w);
    assert_eq!(
        requests_of(&w.service, "install_agent")[0]["version"],
        "0.109.1"
    );
    assert!(shows(&mut w.rt, "It is on this Mac."));
    // Nothing is made before the whole disk is allowed.
    let start = |w: &mut World| node_of(&mut w.rt, "claude-plan-start").expect("the button");
    assert_eq!(start(&mut w)["disabled"], Value::Bool(true));
    assert!(requests_of(&w.service, "set_disk_access").is_empty());
}

#[test]
fn a_checked_setup_makes_the_first_bot_on_claude_code_and_opens_its_chat() {
    let (mut w, _) = first_run(true);
    open_the_choice(&mut w);
    press(&mut w, "claude-plan-disk");
    w.rt.finish_rows();
    picture(&mut w, "first-run-claude-ready");
    press(&mut w, "claude-plan-start");
    settle(&mut w.rt, |a| {
        a.state.compose.is_some() || a.state.bots.len() == 1 && a.state.idle()
    });
    done(&mut w);
    let made = requests_of(&w.service, "create_bot");
    assert_eq!(made.len(), 1);
    assert_eq!(
        requests_of(&w.service, "set_disk_access")[0]["wholeDisk"],
        true
    );
    assert_eq!(
        requests_of(&w.service, "set_agent")[0]["command"],
        json!(["claude-agent-acp"])
    );
    let box_ = node_of(&mut w.rt, COMPOSER).expect("the box");
    assert!(box_.to_string().contains(FIRST_MESSAGE), "{box_}");
    picture(&mut w, "first-run-claude-chat");
}

#[test]
fn settings_and_a_bots_engine_offer_the_same_choice() {
    let mut w = opened("b1");
    w.service.answer(
        "claude_code",
        json!({"claude": "/Users/me/.local/bin/claude", "command": ["claude-agent-acp"],
            "adapter": {"name": "claude-agent-acp", "version": "0.109.1"}}),
    );
    press(&mut w, "settings");
    done(&mut w);
    category(&mut w, "claude-plan");
    assert!(shows(&mut w.rt, "with your own Claude plan"));
    assert!(shows(&mut w.rt, "Do this yourself: open Terminal"));
    picture(&mut w, "settings-claude-plan");

    press(&mut w, "bot-b1");
    go_page(&mut w, SETTINGS_PAGE);
    done(&mut w);
    let engine = "bot:b1:engine";
    choose(
        &mut w,
        engine,
        "Claude Code on this Mac, with your own Claude plan",
    );
    done(&mut w);
    assert!(shows(&mut w.rt, "Do this yourself: open Terminal"));
    assert!(shows(&mut w.rt, "Allow the whole disk"));
    // Choosing it changes nothing by itself.
    assert!(requests_of(&w.service, "set_agent").is_empty());
    w.rt.update(|_, act| act.scroll_into_view("claude-plan-check"));
    w.rt.finish_rows();
    picture(&mut w, "engine-claude-plan");
}
