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
use weft_gfx::Cmd;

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
pub fn texts(rt: &mut Runtime<App>) -> Vec<String> {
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

/// How many times the window says that something works: a row of the sidebar for each bot that
/// does, and the mark under the last message when the open bot does.
pub fn workings(rt: &mut Runtime<App>) -> usize {
    texts(rt).iter().filter(|t| *t == "Working…").count()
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

/// The window at the size of the page's own picture, with `b1` open.
pub fn page_sized(size: (f32, f32)) -> World {
    page_sized_with(size, "b1")
}

/// `page_sized`, with `bot` open.
pub fn page_sized_with(size: (f32, f32), bot: &str) -> World {
    let service = Fixture::start(Data::sample());
    let bridge = Bridge::start(service.socket().to_path_buf());
    let app = App::new(bridge, Zone::Fixed(0), Some(picture_now()), Some(bot));
    let mut rt = runtime(app, size, 1.0, true);
    settle(&mut rt, native::window::picture_ready);
    rest(&mut rt);
    World { rt, service }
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

pub fn by_text(rt: &mut Runtime<App>, text: &str) -> Bounds {
    let tree = rt.tree();
    let node = find(&tree, &|n| n["text"] == text).unwrap_or_else(|| panic!("no text `{text}`"));
    bounds_of(node)
}

/// The text `text` inside the element with key `key`.
pub fn by_text_under(rt: &mut Runtime<App>, key: &str, text: &str) -> Bounds {
    let tree = rt.tree();
    let within = find(&tree, &|n| n["key"] == key).unwrap_or_else(|| panic!("no element `{key}`"));
    let node = find(within, &|n| n["text"] == text)
        .unwrap_or_else(|| panic!("no text `{text}` in `{key}`"));
    bounds_of(node)
}

/// The sizes of the glyphs drawn from the top left of `at`.
pub fn font_sizes(rt: &mut Runtime<App>, at: Bounds) -> Vec<f32> {
    let mut out = Vec::new();
    for cmd in &rt.frame().cmds {
        if let Cmd::Text { origin, layout, .. } = cmd
            && (origin.x - at.x).abs() < 1.0
            && (origin.y - at.y).abs() < 1.0
            && let Some(glyph) = layout.glyphs.first()
        {
            out.push(glyph.size);
        }
    }
    out
}

pub fn close(a: f32, b: f32, what: &str) {
    assert!(
        (a - b).abs() < 0.01,
        "{what}: the window has {a}, the stylesheet {b}"
    );
}

/// The size and the line height of the text `text`.
pub fn text_matches(rt: &mut Runtime<App>, text: &str, font: f32, line: f32, what: &str) {
    let at = by_text(rt, text);
    check_text(rt, at, text, font, line, what);
}

pub fn check_text(rt: &mut Runtime<App>, at: Bounds, text: &str, font: f32, line: f32, what: &str) {
    close(at.h, line, &format!("{what}: line height of `{text}`"));
    let sizes = font_sizes(rt, at);
    assert!(
        !sizes.is_empty() && sizes.iter().all(|s| (s - font).abs() < 0.01),
        "{what}: font size of `{text}` is {sizes:?}, the stylesheet {font}"
    );
}

/// Presses `key`, which must be there, and takes the rows in.
pub fn press(w: &mut World, key: &str) {
    assert!(w.rt.press_key(key), "{key} is there");
    rest(&mut w.rt);
}

/// The chat with the panel shut, and the pages the panel has, counted from 1.
pub const CHAT_PAGE: usize = 0;
pub const SETTINGS_PAGE: usize = 4;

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
pub fn has_key(rt: &mut Runtime<App>, key: &str) -> bool {
    find(&rt.tree(), &|n| n["key"] == key).is_some()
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

/// The service's requests of `command` after the first `skip` of any kind.
pub fn requests_since(service: &Fixture, command: &str, skip: usize) -> Vec<Value> {
    service
        .requests()
        .into_iter()
        .skip(skip)
        .filter(|r| r["type"] == command)
        .collect()
}

/// Runs the script `scripts/<name>.weft` against the built program and the made-up service, as
/// `tests/scripts.rs` does: its snapshots are compared with the goldens of `tests/snapshots`.
/// A script of an area lives in `scripts/<area>/`, and the area's own test runs it.
pub fn run_script(name: &str, flags: &[&str]) {
    let script = format!("scripts/{name}.weft");
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_native"))
        .args(["--script", &script, "--scale", "1"])
        .args(flags)
        .output()
        .expect("the program starts");
    assert!(
        out.status.success(),
        "{script} failed with {}:\n{}{}",
        out.status,
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(&out.stdout)
    );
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

/// The colour of the pixel at (`x`, `y`) of the window's picture, or `None` where there is no GPU.
pub fn pixel(rt: &mut Runtime<App>, x: usize, y: usize) -> Option<[u8; 3]> {
    if std::env::var_os("WEFT_NO_GPU").is_some() {
        return None;
    }
    let image = rt.snapshot().expect("a picture");
    let at = (y * image.width as usize + x) * 4;
    Some([image.data[at], image.data[at + 1], image.data[at + 2]])
}

pub fn rgb(color: weft::Color) -> [u8; 3] {
    let byte = |c: f32| (c * 255.0).round() as u8;
    [byte(color.r), byte(color.g), byte(color.b)]
}

/// An inset shadow of the window's picture: the box that has it, how it is moved, blurred and
/// spread, and its colour.
#[derive(Debug, Clone, Copy)]
pub struct Inset {
    pub rect: Bounds,
    pub dx: f32,
    pub dy: f32,
    pub blur: f32,
    pub spread: f32,
    pub color: weft::Color,
}

/// The inset shadows drawn for boxes inside `at`.
pub fn insets_in(rt: &mut Runtime<App>, at: Bounds) -> Vec<Inset> {
    rt.frame()
        .cmds
        .iter()
        .filter_map(|c| match c {
            weft_gfx::Cmd::Shadow {
                rect,
                offset,
                blur,
                spread,
                color,
                inset: true,
                ..
            } if rect.x >= at.x - 0.01
                && rect.y >= at.y - 0.01
                && rect.x + rect.w <= at.x + at.w + 0.01
                && rect.y + rect.h <= at.y + at.h + 0.01 =>
            {
                Some(Inset {
                    rect: Bounds {
                        x: rect.x,
                        y: rect.y,
                        w: rect.w,
                        h: rect.h,
                    },
                    dx: offset.x,
                    dy: offset.y,
                    blur: *blur,
                    spread: *spread,
                    color: *color,
                })
            }
            _ => None,
        })
        .collect()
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
