//! The window on the made-up service that answers a project's pages, and what the tests of
//! Projects, the project dialog, the project's pages and the pane read from it.

#![allow(dead_code)]

use crate::support::*;
use native::app::{App, Screen, picture_now};
use native::bridge::Bridge;
use native::fixture::{Data, Fixture};
use native::projects_made_up::install;
use native::window::{runtime, settle};
use native::zone::Zone;
use serde_json::Value;

pub const SIZE: (f32, f32) = (1180.0, 760.0);

/// The window on the made-up service with `data`, connected and with its lists in.
pub fn start(data: Data) -> World {
    start_sized(data, SIZE)
}

pub fn start_sized(data: Data, size: (f32, f32)) -> World {
    let projects = data.projects.len();
    let service = Fixture::start(data);
    install(&service);
    let app = App::new(
        Bridge::start(service.socket().to_path_buf()),
        Zone::Fixed(0),
        Some(picture_now()),
        None,
    );
    let mut rt = runtime(app, size, 1.0, false);
    settle(&mut rt, move |a| {
        a.connected()
            && !a.state.bots.is_empty()
            && a.state.projects.len() == projects
            && a.state.attention.is_some()
            && a.state.idle()
    });
    rt.finish_rows();
    World { rt, service }
}

/// Waits for every request to be answered, then takes the rows in.
pub fn quiet(w: &mut World) {
    settle(&mut w.rt, |a| a.state.idle());
    w.rt.finish_rows();
}

/// The made-up world as the pictures have it.
pub fn made_up() -> World {
    start(Data::sample())
}

/// The window on a page of the screen `screen`, with nothing open.
pub fn on(w: &mut World, screen: Screen) {
    w.rt.update(|a, _| a.go(screen));
    quiet(w);
}

/// The window with the project `id` open on its Room, its list read.
pub fn room(id: &str) -> World {
    let mut w = made_up();
    open_project(&mut w, id);
    w
}

/// Opens the project `id` from the sidebar, and waits for its Room.
pub fn open_project(w: &mut World, id: &str) {
    press(w, &format!("project-{id}"));
    let id = id.to_owned();
    settle(&mut w.rt, move |a| {
        a.screen == Screen::Room
            && a.project.as_deref() == Some(id.as_str())
            && a.state.pages.get("room:list").is_some()
    });
    quiet(w);
}

/// The window on the project `id`'s page `screen`, read in.
pub fn page_of(id: &str, screen: Screen) -> World {
    let mut w = room(id);
    on(&mut w, screen);
    w
}

/// Waits until the service has taken what the window sent so far: it takes the requests of a
/// connection in order, so a request of no meaning, sent last and waited for, comes after them.
/// What a press sent is on its way to the service when the window shows the press's result.
pub fn barrier(w: &World) {
    static MARKS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let mark = MARKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let line = serde_json::json!({"id": 4_000_000_000u64 + mark, "type": "barrier", "mark": mark});
    w.rt.state()
        .bridge()
        .send(&line.to_string())
        .expect("the barrier is sent");
    w.service.wait_request(|r| r["mark"] == mark);
}

/// What the service got of `command`, without the number and the type.
pub fn got(w: &World, command: &str) -> Vec<Value> {
    barrier(w);
    requests_of(&w.service, command)
        .iter()
        .map(fields)
        .collect()
}

/// The fields of a request: not its number or its command.
pub fn fields(request: &Value) -> Value {
    let mut fields = request.clone();
    let object = fields.as_object_mut().expect("a request is an object");
    object.remove("id");
    object.remove("type");
    fields
}

/// The commands the service got, in order, of the ones named.
pub fn order(w: &World, only: &[&str]) -> Vec<String> {
    w.service
        .requests()
        .iter()
        .filter_map(|r| r["type"].as_str())
        .filter(|t| only.contains(t))
        .map(str::to_owned)
        .collect()
}

pub fn node(w: &mut World, key: &str) -> Value {
    node_of(&mut w.rt, key).unwrap_or_else(|| panic!("no element `{key}`"))
}

pub fn value(w: &mut World, key: &str) -> String {
    node(w, key)["value"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

pub fn checked(w: &mut World, key: &str) -> bool {
    node(w, key)["checked"] == true
}

pub fn disabled(w: &mut World, key: &str) -> bool {
    node(w, key)["disabled"] == true
}

/// Whether a text with exactly `words` is shown.
pub fn says(w: &mut World, words: &str) -> bool {
    texts(&mut w.rt).iter().any(|t| t == words)
}

/// Whether some text that contains `part` is shown.
pub fn says_part(w: &mut World, part: &str) -> bool {
    texts(&mut w.rt).iter().any(|t| t.contains(part))
}

/// Presses the button that asks for a panel, and answers it with `path`: the panel is asked for
/// under `tag`, for folders or files.
pub fn pick(w: &mut World, button: &str, tag: &str, folders: bool, path: &str) {
    press(w, button);
    let panels = w.rt.pending_panels();
    assert_eq!(panels.len(), 1, "one panel is asked for");
    assert_eq!(panels[0].tag, tag);
    let weft::PanelOptions::Open(options) = &panels[0].options else {
        panic!("a file or a folder is picked in an open panel");
    };
    assert_eq!(options.directories, folders);
    assert!(!options.multiple, "one file or folder");
    assert!(w.rt.answer_panel(vec![path.into()]));
    w.rt.finish_rows();
}

pub fn key(w: &mut World, name: &str) -> bool {
    let done = w.rt.key_down(&weft::KeyEvent::new(name));
    w.rt.finish_rows();
    done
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
    w.rt.finish_rows();
}

/// The window on the made-up projects world, with `bot`'s conversation open.
pub fn chat(bot: &str) -> World {
    let mut w = made_up();
    press(&mut w, &format!("bot-{bot}"));
    let id = bot.to_owned();
    settle(&mut w.rt, move |a| {
        a.state.loaded && a.state.open.as_ref().is_some_and(|o| o.bot == id) && a.state.idle()
    });
    w.rt.finish_rows();
    w
}
