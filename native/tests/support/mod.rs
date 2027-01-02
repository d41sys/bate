//! What the window tests share: the window connected to a made-up service on a socket, run with
//! weft's runtime and no window; what it shows, by text and by key; where things are; what the
//! service was asked.

#![allow(dead_code)]

use native::app::{App, COMPOSER, LOG, picture_now};
use native::bridge::Bridge;
use native::fixture::{Data, Fixture};
use native::window::{rest, runtime, settle};
use native::zone::Zone;
use serde_json::Value;
use weft::Runtime;

/// The runtime, then the service: the window's connection ends before the service does.
pub struct World {
    pub rt: Runtime<App>,
    pub service: Fixture,
}

/// The window connected to the service, with no bot open.
pub fn world() -> World {
    world_from(false)
}

/// `world`, with the first frame drawn (`drawn`) before the service has said anything, as a
/// window's is.
pub fn world_from(drawn: bool) -> World {
    let service = Fixture::start(Data::sample());
    let bridge = Bridge::start(service.socket().to_path_buf());
    let app = App::new(bridge, Zone::Fixed(0), Some(picture_now()), None);
    let mut rt = runtime(app, (1180.0, 760.0), 1.0, false);
    if drawn {
        rt.frame();
    }
    settle(&mut rt, |a| {
        a.connected()
            && !a.state.bots.is_empty()
            && !a.state.projects.is_empty()
            && a.state.attention.is_some()
            && a.state.idle()
    });
    rt.finish_rows();
    World { rt, service }
}

/// The window with `bot` opened by a press on its row, and its conversation in.
pub fn opened(bot: &str) -> World {
    let mut w = world();
    assert!(
        w.rt.press_key(&format!("bot-{bot}")),
        "the row of {bot} is there"
    );
    let id = bot.to_owned();
    settle(&mut w.rt, move |a| {
        a.state.loaded && a.state.open.as_ref().is_some_and(|o| o.bot == id) && a.state.idle()
    });
    rest(&mut w.rt);
    w
}

/// Every text the window shows, in order.
pub fn texts<T: 'static>(rt: &mut Runtime<T>) -> Vec<String> {
    fn walk(node: &Value, out: &mut Vec<String>) {
        if let Some(t) = node["text"].as_str() {
            out.push(t.to_owned());
        }
        for child in node["children"].as_array().into_iter().flatten() {
            walk(child, out);
        }
    }
    let mut out = Vec::new();
    walk(&rt.tree(), &mut out);
    out
}

/// The placeholder of the message box.
pub fn placeholder(rt: &mut Runtime<App>) -> String {
    fn find(node: &Value) -> Option<String> {
        if node["key"] == COMPOSER {
            return node["placeholder"].as_str().map(str::to_owned);
        }
        node["children"].as_array()?.iter().find_map(find)
    }
    find(&rt.tree()).expect("the message box is there")
}

pub fn shows(rt: &mut Runtime<App>, words: &str) -> bool {
    texts(rt).iter().any(|t| t.contains(words))
}

pub fn at_end(rt: &mut Runtime<App>) -> bool {
    let (_, offset) = rt.scroll_offset(LOG).expect("the log scrolls");
    let (_, extent) = rt.scroll_extent(LOG).expect("the log scrolls");
    extent > 0.0 && (extent - offset).abs() < 1.0
}

pub fn requests_of(service: &Fixture, command: &str) -> Vec<Value> {
    service
        .requests()
        .into_iter()
        .filter(|r| r["type"] == command)
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bounds {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

pub fn bounds_of(node: &Value) -> Bounds {
    let b = &node["bounds"];
    let f = |k: &str| b[k].as_f64().expect("a number") as f32;
    Bounds {
        x: f("x"),
        y: f("y"),
        w: f("w"),
        h: f("h"),
    }
}

pub fn find<'a>(node: &'a Value, is: &dyn Fn(&Value) -> bool) -> Option<&'a Value> {
    if is(node) {
        return Some(node);
    }
    node["children"]
        .as_array()?
        .iter()
        .find_map(|c| find(c, is))
}

pub fn by_key(rt: &mut Runtime<App>, key: &str) -> Bounds {
    let tree = rt.tree();
    let node = find(&tree, &|n| n["key"] == key).unwrap_or_else(|| panic!("no element `{key}`"));
    bounds_of(node)
}

pub fn close(a: f32, b: f32, what: &str) {
    assert!(
        (a - b).abs() < 0.01,
        "{what}: the window has {a}, the stylesheet {b}"
    );
}

/// Presses `key`, which must be there, and takes the rows in.
pub fn press(w: &mut World, key: &str) {
    assert!(w.rt.press_key(key), "{key} is there");
    rest(&mut w.rt);
}

/// The chat with the panel shut, and the pages the panel has, counted from 1.
pub const CHAT_PAGE: usize = 0;
pub const SETTINGS_PAGE: usize = 5;

/// The page `item` of the bot or the project in the panel, which is opened for it; with
/// [`CHAT_PAGE`] the panel is shut.
pub fn go_page(w: &mut World, item: usize) {
    let open = has_key(&mut w.rt, native::panel::PANEL);
    if open == (item == CHAT_PAGE) {
        press(w, native::panel::TOGGLE);
    }
    if item != CHAT_PAGE {
        press(w, &format!("{}:{}", native::panel::LIST, item - 1));
    }
}

/// A page of Add-ons, by name.
pub fn go_addons_page(w: &mut World, name: &str) {
    let item = ["Connectors", "Skills", "Workplaces", "Bundles & Recipes"]
        .iter()
        .position(|p| *p == name)
        .expect("a page of Add-ons");
    press(w, &format!("{}:{item}", native::addons::PAGES));
}

/// The element with `key`, as data: role, name, state and bounds.
pub fn node_of(rt: &mut Runtime<App>, key: &str) -> Option<Value> {
    find(&rt.tree(), &|n| n["key"] == key).cloned()
}

/// Whether an element with `key` is drawn.
pub fn has_key<T: 'static>(rt: &mut Runtime<T>, key: &str) -> bool {
    find(&rt.tree(), &|n| n["key"] == key).is_some()
}

/// The connection to the service ends, and stays away.
pub fn lose_connection(w: &mut World) {
    w.service
        .send(serde_json::json!({"type": "connection_ended"}));
    settle(&mut w.rt, |a| !a.connected());
    rest(&mut w.rt);
}

/// The service is there again, another one than before.
pub fn connect_again(w: &mut World) {
    w.service
        .send(serde_json::json!({"type": "hello", "app": "appd", "protocols": [1], "pid": 2}));
    settle(&mut w.rt, |a| a.connected() && a.state.idle());
    rest(&mut w.rt);
}

/// The service says something else, and the window has taken it in.
pub fn hear(w: &mut World) {
    let lists = requests_of(&w.service, "list_bots").len();
    w.service.send(serde_json::json!({"type": "bots_changed"}));
    let service = &w.service;
    settle(&mut w.rt, |a| {
        requests_of(service, "list_bots").len() > lists && a.state.idle()
    });
    rest(&mut w.rt);
}

/// Focuses the field `key`, types `words` into it and takes the rows in.
pub fn type_into(w: &mut World, key: &str, words: &str) {
    assert!(w.rt.focus(key), "the field {key} is there");
    assert!(w.rt.type_text(words), "{key} takes text");
    rest(&mut w.rt);
}

/// Waits until the service has had a request that `found` accepts, and gives it; the window's
/// own `wait`, which takes in the replies, is what the scripts use.
pub fn sent(w: &World, found: impl FnMut(&Value) -> bool) -> Value {
    w.service.wait_request(found)
}

/// The connection goes and comes back while the service still holds an answer.
pub fn reconnect(w: &mut World) {
    w.service
        .send(serde_json::json!({"type": "hello", "app": "appd", "protocols": [1], "pid": 2}));
    settle(&mut w.rt, |a| a.connected() && a.state.idle());
    rest(&mut w.rt);
}

/// What the select under `key` shows: the words of the option it has chosen.
pub fn chosen(rt: &mut Runtime<App>, key: &str) -> String {
    let tree = rt.tree();
    let node = find(&tree, &|n| n["key"] == key).unwrap_or_else(|| panic!("no select `{key}`"));
    node["label"].as_str().unwrap_or_default().to_owned()
}

/// The words of the options of the select under `key`, in order, while its list is open; none
/// when it is shut.
pub fn options_of(rt: &mut Runtime<App>, key: &str) -> Vec<String> {
    fn walk(node: &Value, prefix: &str, out: &mut Vec<String>) {
        if node["key"].as_str().is_some_and(|k| k.starts_with(prefix)) && node["role"] == "option" {
            out.push(node["label"].as_str().unwrap_or_default().to_owned());
        }
        for child in node["children"].as_array().into_iter().flatten() {
            walk(child, prefix, out);
        }
    }
    let mut out = Vec::new();
    walk(&rt.tree(), &format!("{key}:list:"), &mut out);
    out
}

/// Opens the select under `key` and presses the option that says `words`.
pub fn choose(w: &mut World, key: &str, words: &str) {
    press(w, key);
    let at = options_of(&mut w.rt, key)
        .iter()
        .position(|o| o == words)
        .unwrap_or_else(|| panic!("`{key}` has no option `{words}`"));
    press(w, &format!("{key}:list:{at}"));
    assert!(
        options_of(&mut w.rt, key).is_empty(),
        "the list shuts with the choice"
    );
}

/// The page of Settings that has the section `id`, from that section.
pub fn category(w: &mut World, id: &str) {
    let section = (native::settings::Section::ALL.into_iter())
        .find(|s| s.id() == id)
        .expect("a section of Settings");
    (w.rt).update(|app, act| native::settings::open_at(app, act, section));
    rest(&mut w.rt);
    w.rt.finish_rows();
}

/// The keys of the elements that start with `prefix`.
pub fn keys_with(rt: &mut Runtime<App>, prefix: &str) -> Vec<String> {
    fn walk(node: &Value, prefix: &str, out: &mut Vec<String>) {
        if let Some(key) = node["key"].as_str().filter(|k| k.starts_with(prefix)) {
            out.push(key.to_owned());
        }
        for child in node["children"].as_array().into_iter().flatten() {
            walk(child, prefix, out);
        }
    }
    let mut out = Vec::new();
    walk(&rt.tree(), prefix, &mut out);
    out
}

pub fn focused_key(w: &mut World) -> Option<String> {
    w.rt.focused().map(|k| k.as_str().to_owned())
}
