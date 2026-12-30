//! Claude by the person's own plan: the steps say what is done and what is next, Bate installs
//! only its own connection, the sign-in is theirs, and then there is one bot on Claude Code and
//! its chat.

#![cfg(feature = "gui")]

mod support;

use native::app::{App, COMPOSER, Screen, picture_now};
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
const NOTHING: Mac = Mac {
    claude: None,
    too_old: false,
    signed_in: None,
    connection: false,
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
fn a_mac_with_nothing_is_sent_to_anthropics_install_page_first() {
    let (mut w, _) = first_run(NOTHING);
    assert_eq!(
        stands(&mut w),
        ["to do now", "not yet", "not yet", "not yet"]
    );
    says(
        &mut w,
        &[
            "Install Claude Code",
            "To go on, install Claude Code (step 1).",
            "Your own Claude Code settings, deny rules, hooks and key helpers do not apply in Bate.",
        ],
    );
    assert!(!shows(&mut w.rt, "adapter"));
    assert!(disabled(&mut w, "claude-plan-start"));
    assert!(
        !has_key(&mut w.rt, "claude-plan-install"),
        "one step at a time"
    );
    press(&mut w, "claude-plan-get");
    assert_eq!(
        w.rt.opened_urls(),
        ["https://code.claude.com/docs/en/setup"]
    );
    // Anthropic's own line for Terminal, to be copied, and what is not enough.
    says(
        &mut w,
        &[
            "The Claude desktop app is not enough: it does not add the claude command that Bate \
           runs.",
        ],
    );
    let line = "curl -fsSL https://claude.ai/install.sh | bash";
    press(
        &mut w,
        &format!("claude-plan-copy-{}", line.replace(' ', "-")),
    );
    assert_eq!(w.rt.clipboard().as_deref(), Some(line));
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
fn a_connection_too_old_to_be_run_is_not_called_installed() {
    let (mut w, _) = first_run(Mac {
        connection: false,
        old: Some("0.107.1"),
        ..READY
    });
    assert_eq!(stands(&mut w)[1], "to do now");
    says(
        &mut w,
        &[
            "The one on this Mac (version 0.107.1) is too old: it would show your secrets to \
             other programs. Bate installs its own and leaves yours as it is.",
        ],
    );
    assert!(!shows(&mut w.rt, "is installed."));
}

#[test]
fn the_list_of_downloads_is_read_only_when_one_is_offered_and_that_is_said() {
    let said = "To show what it would download, Bate reads its list of connections from the \
                internet. Nothing is installed until you press the button.";
    for mac in [READY, NOTHING] {
        let (mut w, _) = first_run(mac);
        assert!(requests_of(&w.service, "preview_agent").is_empty());
        assert!(!shows(&mut w.rt, said));
    }
    let (mut w, _) = first_run(Mac {
        connection: false,
        ..READY
    });
    assert_eq!(requests_of(&w.service, "preview_agent").len(), 1);
    says(&mut w, &[said]);
    // Looking again asks again.
    press(&mut w, "claude-plan-check");
    done(&mut w);
    assert_eq!(requests_of(&w.service, "preview_agent").len(), 2);
}

#[test]
fn a_claude_code_too_old_is_said_before_anything_is_started() {
    let (mut w, mac) = first_run(Mac {
        claude: Some("2.1.300"),
        too_old: true,
        signed_in: None,
        ..READY
    });
    assert_eq!(stands(&mut w)[0], "to do now");
    says(
        &mut w,
        &[
            "Update Claude Code: version 2.1.300 is too old to be given Bate's tools privately.",
            "To go on, update Claude Code (step 1).",
        ],
    );
    press(&mut w, "claude-plan-copy-claude-update");
    assert_eq!(w.rt.clipboard().as_deref(), Some("claude update"));
    *mac.lock().expect("lock") = READY;
    press(&mut w, "claude-plan-check");
    done(&mut w);
    assert_eq!(stands(&mut w)[0], "done");
}

#[test]
fn the_sign_in_is_the_persons_own_in_terminal_and_check_again_sees_it() {
    let (mut w, mac) = first_run(Mac {
        signed_in: Some(false),
        ..READY
    });
    assert_eq!(stands(&mut w), ["done", "done", "to do now", "not yet"]);
    says(
        &mut w,
        &[
            "You are not signed in yet.",
            "Open Terminal",
            "Bate never does this for you and never sees your sign-in.",
            "To go on, sign in (step 3), then press Check again.",
        ],
    );
    press(&mut w, "claude-plan-copy-claude");
    assert_eq!(w.rt.clipboard().as_deref(), Some("claude"));
    mac.lock().expect("lock").signed_in = Some(true);
    press(&mut w, "claude-plan-check");
    done(&mut w);
    assert_eq!(stands(&mut w), ["done", "done", "done", "to do now"]);
    says(&mut w, &["You are signed in to Claude Code."]);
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
fn a_bot_on_claude_code_ends_the_first_run_and_today_shows_also_at_the_next_start() {
    let (mut w, _) = first_run(READY);
    press(&mut w, "claude-plan-disk");
    w.rt.finish_rows();
    press(&mut w, "claude-plan-start");
    settle(&mut w.rt, |a| !a.state.bots.is_empty());
    done(&mut w);
    // What the service says of the bot once `set_agent` has gone.
    let on_claude = |d: &mut Data| {
        d.bots[0]["agent"] = json!(["claude-agent-acp"]);
        d.bots[0]["wholeDisk"] = json!(true);
    };
    w.service.change(on_claude);
    w.rt.update(|app, _| {
        app.state.bots[0].agent = Some(vec!["claude-agent-acp".to_owned()]);
    });
    w.rt.finish_rows();
    assert!(
        has_key(&mut w.rt, "model-chip"),
        "the bot has its model chip"
    );
    press(&mut w, "today");
    done(&mut w);
    assert!(!has_key(&mut w.rt, "first-run"), "Today, not the card");
    assert!(!has_key(&mut w.rt, "first-run-sign-in"));
    says(&mut w, &["What needs you, and what your bots are doing."]);

    let bridge = Bridge::start(w.service.socket().to_path_buf());
    let mut app = App::new(bridge, Zone::Fixed(0), Some(picture_now()), None);
    app.set_voice(Box::new(Quiet));
    let mut rt = native::window::runtime(app, (1180.0, 760.0), 1.0, false);
    rt.update(|app, _| shell::start(app));
    settle(&mut rt, |a| {
        a.state.listed && a.screen == Screen::Today && a.state.idle()
    });
    rt.finish_rows();
    let mut next = World {
        rt,
        service: w.service,
    };
    assert!(!has_key(&mut next.rt, "first-run"), "nor at the next start");
    says(
        &mut next,
        &["What needs you, and what your bots are doing."],
    );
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

#[test]
fn a_bot_already_on_claude_code_gets_the_disk_on_the_press_that_allows_it() {
    let mut w = opened("b1");
    w.service.change(|d| {
        d.bots[0]["agent"] = json!(["claude-agent-acp"]);
        d.bots[0]["wholeDisk"] = json!(false);
    });
    w.service.refuse(
        "set_disk_access",
        "busy",
        "the bot is in a turn; stop it first",
    );
    answering(&w.service, READY);
    w.rt.update(|app, _| {
        shell::start(app);
        app.state.bots[0].agent = Some(vec!["claude-agent-acp".to_owned()]);
        app.state.bots[0].whole_disk = false;
    });
    done(&mut w);
    go_page(&mut w, SETTINGS_PAGE);
    done(&mut w);
    says(&mut w, &["You are signed in to Claude Code."]);
    assert_eq!(stands(&mut w)[3], "to do now");
    press(&mut w, "claude-plan-disk");
    done(&mut w);
    let asked = requests_of(&w.service, "set_disk_access");
    assert_eq!(asked.len(), 1);
    assert_eq!(
        (&asked[0]["bot"], &asked[0]["wholeDisk"]),
        (&json!("b1"), &json!(true))
    );
    // Refused: no tick, why it was, and the button is there to press again.
    says(&mut w, &["the bot is in a turn; stop it first"]);
    assert_eq!(stands(&mut w)[3], "to do now");
    assert!(!disabled(&mut w, "claude-plan-disk"));
}

#[test]
fn what_copy_takes_works_where_the_persons_terminal_does_not_find_claude() {
    let installed_only = Mac {
        typed: "~/.local/bin/claude",
        ..READY
    };
    for (mac, button, line) in [
        (
            Mac {
                signed_in: Some(false),
                ..installed_only
            },
            "claude-plan-copy-claude",
            "~/.local/bin/claude",
        ),
        (
            Mac {
                claude: Some("2.1.300"),
                too_old: true,
                signed_in: None,
                ..installed_only
            },
            "claude-plan-copy-claude-update",
            "~/.local/bin/claude update",
        ),
    ] {
        let (mut w, _) = first_run(mac);
        says(&mut w, &[line]);
        press(&mut w, button);
        assert_eq!(w.rt.clipboard().as_deref(), Some(line));
    }
}

/// Writes every state of the setup, at the window's widths, to `BATE_PICS`, where one is asked
/// for.
#[test]
fn pictures_of_every_state() {
    let Some(dir) = std::env::var_os("BATE_PICS") else {
        return;
    };
    let states = [
        ("nothing", NOTHING),
        (
            "connection-missing",
            Mac {
                connection: false,
                ..READY
            },
        ),
        (
            "connection-too-old",
            Mac {
                connection: false,
                old: Some("0.107.1"),
                ..READY
            },
        ),
        ("ready", READY),
        (
            "too-old",
            Mac {
                claude: Some("2.1.300"),
                too_old: true,
                signed_in: None,
                ..READY
            },
        ),
        (
            "sign-in-needed",
            Mac {
                signed_in: Some(false),
                ..READY
            },
        ),
        ("failure", READY),
    ];
    let save = |w: &mut World, name: &str| {
        // What opens has moved to its place.
        native::window::rest(&mut w.rt);
        let image = w.rt.snapshot().expect("a picture");
        let path = std::path::Path::new(&dir).join(format!("{name}.png"));
        std::fs::write(path, weft_gfx::encode_png(&image)).expect("written");
    };
    for (name, mac) in states {
        for (width, height) in [(620.0, 1200.0), (840.0, 1100.0), (1280.0, 1000.0)] {
            for (scheme, dark) in [("light", false), ("dark", true)] {
                let (mut w, _) = first_run_at(mac, (width, height), dark);
                if name == "ready" || name == "failure" {
                    press(&mut w, "claude-plan-disk");
                    w.rt.finish_rows();
                }
                if name == "failure" {
                    w.service
                        .refuse("set_agent", "conflict", "Ada cannot have the whole disk");
                    press(&mut w, "claude-plan-start");
                    settle(&mut w.rt, |a| !a.state.bots.is_empty() && a.state.idle());
                    done(&mut w);
                }
                save(&mut w, &format!("first-run-{name}-{width}-{scheme}"));
            }
        }
    }
    let mut w = opened("b1");
    answering(
        &w.service,
        Mac {
            signed_in: Some(false),
            ..READY
        },
    );
    w.rt.update(|app, _| shell::start(app));
    press(&mut w, "settings");
    done(&mut w);
    category(&mut w, "claude-plan");
    done(&mut w);
    save(&mut w, "settings-sign-in-needed");
    press(&mut w, "bot-b1");
    go_page(&mut w, SETTINGS_PAGE);
    done(&mut w);
    choose(
        &mut w,
        "bot:b1:engine",
        "Claude Code on this Mac, with your own Claude plan",
    );
    done(&mut w);
    w.rt.update(|_, act| act.scroll_into_view("claude-plan-check"));
    w.rt.finish_rows();
    save(&mut w, "engine-sign-in-needed");
}

#[test]
fn a_bot_on_claude_code_shows_the_plans_limit_in_its_engine_settings() {
    let mut w = opened("b1");
    w.service.change(|d| {
        d.bots[0]["agent"] = json!(["claude-agent-acp"]);
        d.bots[0]["wholeDisk"] = json!(true);
    });
    let used = "85% of your Claude plan's weekly limit is used.";
    w.service.answer(
        "claude_code",
        json!({"claude": "/Users/me/.local/bin/claude", "version": "2.1.330", "tooOld": false,
            "signedIn": true, "command": ["claude-agent-acp"], "typed": "claude",
            "adapter": {"name": "claude-agent-acp", "version": null, "old": null},
            "limits": [{"window": "seven_day", "percent": 85, "text": used}]}),
    );
    w.rt.update(|app, _| {
        shell::start(app);
        app.state.bots[0].agent = Some(vec!["claude-agent-acp".to_owned()]);
        app.state.bots[0].whole_disk = true;
    });
    done(&mut w);
    go_page(&mut w, SETTINGS_PAGE);
    done(&mut w);
    says(&mut w, &[used]);
}
