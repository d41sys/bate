//! Rooms of chosen bots: a person picks two to six bots, in or out of projects, and writes to them
//! in one room. The room's screen is a project Room's ([`crate::room`]), which sees such a room as
//! a project with a name, bots and a lead and nothing else.

use crate::app::{App, Screen};
use crate::controls::{self, words};
use crate::forms::{self, Kind};
use crate::pages;
use crate::projects::{Outcome, field_block, note, outcome};
use crate::resource::Resource;
use crate::sheet;
use crate::state::{Bot, Project};
use crate::tokens::*;
use crate::view::avatar;
use serde_json::json;
use weft::{Cx, El, Role, col, row};

type V = El<App>;

/// Where the list of rooms is kept.
const LIST: &str = "rooms:list";
const SAVE: &str = "rooms:save";
const DELETE: &str = "rooms:delete";
const NAME: &str = "rooms:dialog:name";
const LEAD: &str = "rooms:dialog:lead";
/// The fewest and most bots of a room, as the service holds them.
const FEWEST: usize = 2;
const MOST: usize = 6;

/// Whether `id` is of a room, not of a project.
pub fn is_room(id: &str) -> bool {
    id.starts_with("r-")
}

#[derive(Default)]
pub struct Page {
    /// The rooms as the service lists them.
    pub list: Vec<Project>,
    pub dialog: Option<Dialog>,
}

/// The dialog that makes a room or changes one.
pub struct Dialog {
    /// The room it changes; none for a new one.
    id: Option<String>,
    ticked: Vec<String>,
    error: String,
    /// The request that goes: `SAVE` or `DELETE`.
    going: Option<&'static str>,
}

/// Watches the list of rooms, and keeps what it last said.
pub fn follow(app: &mut App) {
    if !app.connected() {
        return;
    }
    if !app.state.pages.is_watched(LIST) {
        app.watch(Resource::new(
            LIST,
            "list_rooms",
            json!({}),
            &["rooms_changed", "bots_changed"],
        ));
    }
    let Some(value) = app.state.pages.get(LIST) else {
        return;
    };
    let list: Vec<Project> = value["rooms"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| serde_json::from_value(r.clone()).ok())
        .collect();
    if list != app.rooms.list {
        app.rooms.list = list;
    }
}

/// The person asks for a new room, or to change `room`.
pub fn ask(app: &mut App, room: Option<&Project>) {
    app.drawer = false;
    app.forms.forget_prefix("rooms:dialog:");
    if let Some(room) = room {
        app.forms.set(NAME, &room.name);
        if let Some(lead) = &room.lead {
            app.forms.set(LEAD, lead);
        }
    }
    app.rooms.dialog = Some(Dialog {
        id: room.map(|r| r.id.clone()),
        ticked: room.map(|r| r.bots.clone()).unwrap_or_default(),
        error: String::new(),
        going: None,
    });
}

fn close(app: &mut App) {
    app.rooms.dialog = None;
    app.forms.forget_prefix("rooms:dialog:");
}

fn tick(app: &mut App, bot: &str) {
    let Some(d) = &mut app.rooms.dialog else {
        return;
    };
    match d.ticked.iter().position(|b| b == bot) {
        Some(at) => {
            d.ticked.remove(at);
        }
        None => d.ticked.push(bot.to_owned()),
    }
    d.error.clear();
}

/// The lead as the dialog holds it: the one chosen, when it is still ticked, else the first.
fn lead<'a>(app: &'a App, d: &'a Dialog) -> Option<&'a str> {
    let chosen = app.forms.value(LEAD, "");
    d.ticked
        .iter()
        .find(|b| *b == chosen)
        .or_else(|| d.ticked.first())
        .map(String::as_str)
}

fn ready(app: &App, d: &Dialog) -> bool {
    d.going.is_none()
        && !app.forms.value(NAME, "").trim().is_empty()
        && (FEWEST..=MOST).contains(&d.ticked.len())
}

fn save(app: &mut App) {
    let Some(d) = &app.rooms.dialog else {
        return;
    };
    if !ready(app, d) {
        return;
    }
    let mut room =
        json!({"name": app.forms.value(NAME, ""), "bots": d.ticked, "lead": lead(app, d)});
    if let Some(id) = &d.id {
        room["id"] = json!(id);
    }
    if let Some(d) = &mut app.rooms.dialog {
        d.going = Some(SAVE);
    }
    app.run(SAVE, "set_room", json!({"room": room}), &[LIST]);
}

fn delete(app: &mut App) {
    let Some(d) = &mut app.rooms.dialog else {
        return;
    };
    let Some(id) = d.id.clone() else {
        return;
    };
    d.going = Some(DELETE);
    app.run(DELETE, "delete_room", json!({"roomId": id}), &[LIST]);
}

/// The person opens the room `id`.
pub fn open(app: &mut App, id: &str) {
    if app.project.as_deref() != Some(id) {
        app.go(Screen::Chat);
        app.project = Some(id.to_owned());
    }
    app.go(Screen::Room);
}

/// Takes in what became of a Create, Save or Delete.
pub fn advance(app: &mut App) {
    let Some(going) = app.rooms.dialog.as_ref().and_then(|d| d.going) else {
        return;
    };
    match outcome(app, going) {
        Outcome::Busy => {}
        Outcome::Failed(why) => {
            if let Some(d) = &mut app.rooms.dialog {
                d.going = None;
                d.error = why;
            }
        }
        Outcome::Done(reply) => {
            close(app);
            follow(app);
            if going == DELETE {
                app.go(Screen::Chat);
                app.project = None;
            } else if let Ok(room) = serde_json::from_value::<Project>(reply["room"].clone()) {
                // The list may not have it yet: the room is shown at once.
                match app.rooms.list.iter_mut().find(|r| r.id == room.id) {
                    Some(there) => *there = room.clone(),
                    None => app.rooms.list.push(room.clone()),
                }
                open(app, &room.id);
            }
        }
    }
}

fn bot_row(k: &Tokens, bot: &Bot, on: bool, full: bool) -> V {
    let off = !on && full;
    let id = bot.id.clone();
    let row_of = controls::button(k, format!("room-bot-{}", bot.id), &bot.name, off)
        .role(Role::Checkbox)
        .checked(on)
        .w_full()
        .min_h(ROW_H)
        .pad_xy(SPACE_2, 0.0)
        .gap(SPACE_2)
        .child(sheet::checkbox(k, on))
        .child(avatar(bot, AVATAR, k))
        .child(words(&bot.name, SIZE_UI, LEADING, k.fg).w(0.0).grow(1.0));
    if off {
        row_of.opacity(0.6)
    } else {
        row_of
            .hover_fill(k.bg_hover)
            .on_press(move |app: &mut App| tick(app, &id))
    }
}

/// The dialog over the window, when one is open.
pub fn dialog(app: &App, cx: &Cx, k: &Tokens) -> Vec<V> {
    let Some(d) = &app.rooms.dialog else {
        return Vec::new();
    };
    let mut body = col().gap(SPACE_3);
    body = body.child(field_block(
        k,
        "Name",
        NAME,
        forms::field(app, k, NAME, "Name", "")
            .max_len(80)
            .on_submit(|app: &mut App, _| save(app))
            .build(cx)
            .w_full(),
        None,
    ));
    let full = d.ticked.len() >= MOST;
    body = body.child(
        col()
            .role(Role::Group)
            .label("Bots in it")
            .gap(SPACE_1)
            .child(words(
                format!("Bots in it: {} chosen, {FEWEST} to {MOST}", d.ticked.len()),
                SIZE_SMALL,
                LEADING_SMALL,
                k.fg_muted,
            ))
            .children(
                app.state
                    .bots
                    .iter()
                    .map(|b| bot_row(k, b, d.ticked.contains(&b.id), full)),
            ),
    );
    if let Some(current) = lead(app, d) {
        let options: Vec<(&str, &str)> = d
            .ticked
            .iter()
            .filter_map(|id| app.state.bots.iter().find(|b| &b.id == id))
            .map(|b| (b.id.as_str(), b.name.as_str()))
            .collect();
        body = body.child(field_block(
            k,
            "Lead",
            LEAD,
            forms::select(app, cx, LEAD, "Lead", &options, current, |app, id| {
                app.forms.set(LEAD, id);
            })
            .w_full(),
            Some("It gets a message with no @name, and hands parts of the work to the others."),
        ));
    }
    body = body
        .child(note(k, SEEN))
        .child(note(k, HANDS))
        .child(note(k, "Each bot keeps its own permissions and folder."));
    if !d.error.is_empty() {
        body = body.child(forms::error(k, &d.error));
    }
    let mut actions = row().gap(SPACE_2);
    if d.id.is_some() {
        actions = actions.child(
            forms::action(
                k,
                "room-delete",
                "Delete room",
                Kind::Danger,
                false,
                d.going.is_none(),
            )
            .on_press(delete),
        );
    }
    actions = actions
        .child(forms::action(k, "room-cancel", "Cancel", Kind::Fill, false, true).on_press(close))
        .child(
            forms::action(
                k,
                "room-save",
                if d.id.is_some() { "Save" } else { "Make room" },
                Kind::Primary,
                false,
                ready(app, d),
            )
            .on_press(save),
        );
    let ask = crate::dialog::Ask {
        key: "room-dialog".to_owned(),
        title: if d.id.is_some() {
            "Edit room".to_owned()
        } else {
            "New room".to_owned()
        },
        body,
        actions,
        focus: Some(NAME.to_owned()),
    };
    crate::dialog::dialog(k, cx, ask, close).into()
}

/// What being in a room lets its bots do outside it.
pub const HANDS: &str = "Its bots can hand work to each other outside it too, also when a routine or a channel message starts them, and an answer can carry what the other bot read. The first time one asks a bot of another project, you are asked.";

/// What the bots of a room see of each other's words.
pub const SEEN: &str = "A bot sees what was said in this room since its last turn here, the last 10 lines of it. It does not see the others' own conversations or files.";

/// The header of a room of chosen bots: its name, who is in it, and the way to change it.
pub fn header(app: &App, cx: &Cx, k: &Tokens, room: &Project) -> V {
    let name = |id: &str| {
        (app.state.bots.iter())
            .find(|b| b.id == id)
            .map_or("(deleted bot)", |b| b.name.as_str())
    };
    let mut who = room
        .bots
        .iter()
        .map(|id| name(id))
        .collect::<Vec<_>>()
        .join(", ");
    if let Some(lead) = room
        .lead
        .as_deref()
        .or(room.bots.first().map(String::as_str))
    {
        who.push_str(&format!(" \u{b7} {} leads", name(lead)));
    }
    let id = room.id.clone();
    let edit = forms::action(k, "room-edit", "Edit room", Kind::Fill, true, true).on_press(
        move |app: &mut App| {
            let room = app.rooms.list.iter().find(|r| r.id == id).cloned();
            ask(app, room.as_ref());
        },
    );
    pages::header(
        app,
        cx,
        k,
        pages::title(k, &room.name, None),
        Some(pages::line(k, who)),
        vec![edit],
        None,
    )
}
