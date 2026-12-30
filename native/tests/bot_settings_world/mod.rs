//! The window on the made-up service that answers a bot's Settings, and what the tests of that
//! screen read from it.

#![allow(dead_code)]

use crate::support::*;
use native::app::{App, Screen, picture_now};
use native::bot_settings_made_up::install;
use native::bridge::Bridge;
use native::fixture::{Data, Fixture};
use native::window::{rest, runtime, settle};
use native::zone::Zone;
use serde_json::Value;

/// The key of `name` of the bot `id`'s Settings.
pub fn k(id: &str, name: &str) -> String {
    format!("bot:{id}:{name}")
}

/// The window on the made-up service that answers a bot's Settings, with `bot`'s Settings open
/// and everything it reads in.
pub fn settings(bot: &str) -> World {
    settings_where(bot, |_| {})
}

/// As `settings`, of a service that answers as `change` has it.
pub fn settings_where(bot: &str, change: impl FnOnce(&Fixture)) -> World {
    let service = Fixture::start(Data::sample());
    install(&service);
    change(&service);
    let app = App::new(
        Bridge::start(service.socket().to_path_buf()),
        Zone::Fixed(0),
        Some(picture_now()),
        None,
    );
    let mut rt = runtime(app, (1180.0, 760.0), 1.0, false);
    settle(&mut rt, |a| {
        a.connected()
            && !a.state.bots.is_empty()
            && !a.state.projects.is_empty()
            && a.state.attention.is_some()
            && a.state.idle()
    });
    rest(&mut rt);
    let mut w = World { rt, service };
    let id = bot.to_owned();
    assert!(w.rt.press_key(&format!("bot-{bot}")));
    settle(&mut w.rt, move |a| {
        a.state.loaded && a.state.open.as_ref().is_some_and(|o| o.bot == id) && a.state.idle()
    });
    rest(&mut w.rt);
    go_page(&mut w, SETTINGS_PAGE);
    let id = bot.to_owned();
    settle(&mut w.rt, move |a| {
        ["permissions", "usage", "secrets", "agents"]
            .iter()
            .all(|n| a.state.pages.get(&k(&id, n)).is_some())
            && a.state.idle()
    });
    rest(&mut w.rt);
    assert_eq!(w.rt.state().screen, Screen::BotSettings);
    w
}

/// The fields of a request the service got: not its number or its command.
pub fn fields(request: &Value) -> Value {
    let mut fields = request.clone();
    let object = fields.as_object_mut().expect("a request is an object");
    object.remove("id");
    object.remove("type");
    fields
}

/// The fields of the requests of `command` the service gets, waiting until `count` have come.
pub fn requests_waiting(w: &World, command: &str, count: usize) -> Vec<Value> {
    let mut after = -1;
    let mut out = Vec::new();
    for _ in 0..count {
        let request = w.service.wait_request(|r| {
            r["type"] == command && r["id"].as_i64().is_some_and(|id| id > after)
        });
        after = request["id"].as_i64().expect("a request has a number");
        out.push(fields(&request));
    }
    out
}

/// The fields of the one request of `command` the service got, once it has come.
pub fn the_request(w: &World, command: &str) -> Value {
    let one = requests_waiting(w, command, 1).remove(0);
    let all = requests_of(&w.service, command);
    assert_eq!(all.len(), 1, "one `{command}`: {all:?}");
    one
}

/// Replaces what the field `key` holds with `words`.
pub fn replace(w: &mut World, key: &str, words: &str) {
    assert!(w.rt.focus(key), "the field {key} is there");
    assert!(w.rt.select_all());
    if words.is_empty() {
        assert!(w.rt.key_down(&weft::KeyEvent::new("Backspace")));
    } else {
        assert!(w.rt.type_text(words));
    }
    rest(&mut w.rt);
}

pub fn node(w: &mut World, key: &str) -> Value {
    find(&w.rt.tree(), &|n| n["key"] == key)
        .unwrap_or_else(|| panic!("no element `{key}`"))
        .clone()
}

/// Whether the choice or switch `key` is on.
pub fn on(w: &mut World, key: &str) -> bool {
    node(w, key)["checked"] == true
}

pub fn disabled(w: &mut World, key: &str) -> bool {
    node(w, key)["disabled"] == true
}

/// Waits for the service to say the open bot has `holds`, as the window has it.
pub fn bot_is(w: &mut World, holds: impl Fn(&native::state::Bot) -> bool + 'static) {
    settle(&mut w.rt, move |a| {
        a.bot().is_some_and(&holds) && a.state.idle()
    });
    rest(&mut w.rt);
}

pub fn saved(w: &mut World, key: &str) {
    let key = key.to_owned();
    settle(&mut w.rt, move |a| {
        a.state.pages.saves.saved(&key) && a.state.idle()
    });
    rest(&mut w.rt);
}

pub fn failed(w: &mut World, key: &str) {
    let key = key.to_owned();
    settle(&mut w.rt, move |a| {
        a.state.pages.saves.error(&key).is_some() && a.state.idle()
    });
    rest(&mut w.rt);
    assert!(
        w.rt.state().state.error.is_none(),
        "a refusal is shown by its control, not in the banner"
    );
}
