//! A bot's Files: everything it made or changed, each file once by its newest change, the newest
//! first, with a search by name (see "Files of a bot" in `PROTOCOL.md`).
//!
//! The list is a watched resource (`bot_files`), asked again when typing in the search pauses and
//! when the bot ends a turn. Open and Show in Finder are `turn_file`'s, as for the files of a turn:
//! the service looks at the file again, and a refusal is said on its row in the service's words.
//! Nothing here touches the file.

use crate::addons::{self, Flow};
use crate::app::App;
use crate::controls::{self, Kind, Tip, words};
use crate::conversations;
use crate::dots::Dotted;
use crate::forms;
use crate::icons::{Glyph, sign};
use crate::panel::page;
use crate::resource::Resource;
use crate::reveal::mark_plain;
use crate::state::Bot;
use crate::times;
use crate::tokens::*;
use crate::turn_files::Entry;
use serde::Deserialize;
use serde_json::json;
use weft::{Act, Align, Cx, El, MenuItem, row};

type V = El<App>;

const LIST: &str = "files:list";
pub const FIND: &str = "files:find";
/// How many files are asked for at first, and how many more each time.
const STEP: usize = 50;
/// The most the service lists.
const MOST: usize = 200;

#[derive(Debug, Default)]
pub struct Page {
    limit: usize,
    /// The words last asked for, and those the list shown is the answer to.
    asked: String,
    answered: String,
    replies: u64,
    /// `State::settled` when the list was asked for, and the conversations the bot had.
    settled: u64,
    chats: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct File {
    #[serde(flatten)]
    entry: Entry,
    at_ms: i64,
    #[serde(default)]
    turn_id: Option<String>,
    #[serde(default)]
    conversation: Option<String>,
}

#[derive(Deserialize)]
struct Listed {
    files: Vec<File>,
    more: bool,
}

fn act_key(path: &str) -> String {
    format!("files:act:{path}")
}

/// What the screen asks for when it is shown.
pub fn enter(app: &mut App) -> Vec<String> {
    app.files = Page {
        limit: STEP,
        ..Page::default()
    };
    ask(app);
    Vec::new()
}

fn ask(app: &mut App) {
    let Some(bot) = app.state.open.as_ref().map(|o| o.bot.clone()) else {
        return;
    };
    // The new list says how each file is now.
    if let Some(listed) = app.state.pages.value::<Listed>(LIST) {
        for file in listed.files {
            app.state.pages.saves.clear(&act_key(&file.entry.path));
        }
    }
    let text = app.forms.value(FIND, "").trim().to_owned();
    let fields = json!({"bot": bot, "text": text, "limit": app.files.limit});
    app.files.asked = text;
    app.files.settled = app.state.settled;
    app.files.chats = chats(app);
    app.watch(Resource::new(LIST, "bot_files", fields, &[]));
}

/// The conversations of the open bot.
fn chats(app: &App) -> Vec<String> {
    let bot = app.state.open.as_ref().map(|o| o.bot.as_str());
    (app.state.conversations.iter())
        .filter(|c| Some(c.bot.as_str()) == bot)
        .map(|c| c.id.clone())
        .collect()
}

/// The list is asked again when a turn of the bot ended, something was undone, or a conversation
/// is gone: what it changed is then no longer on record. Called as the window takes in what the
/// service said.
pub fn sync(app: &mut App) {
    let replies = app.state.pages.replies(LIST);
    if app.files.replies != replies {
        app.files.replies = replies;
        app.files.answered = app.files.asked.clone();
    }
    let now = chats(app);
    let gone = app.files.chats.iter().any(|id| !now.contains(id));
    if gone || app.files.settled != app.state.settled {
        ask(app);
    } else {
        app.files.chats = now;
    }
}

/// The search changed: the list is asked for once typing pauses.
fn typed(app: &mut App, act: &mut Act, new: &str) {
    app.forms.set(FIND, new);
    act.after(FIND, crate::palette::TYPING_PAUSE, |app: &mut App, _| {
        let now = app.forms.value(FIND, "").trim();
        if app.screen == crate::app::Screen::Files && now != app.files.asked {
            app.files.limit = STEP;
            ask(app);
        }
    });
}

fn act(app: &mut App, turn: &str, path: &str, action: &str) {
    let key = act_key(path);
    let Some(bot) = app.state.open.as_ref().map(|o| o.bot.clone()) else {
        return;
    };
    if app.state.pages.saves.busy(&key) {
        return;
    }
    app.state.pages.saves.clear(&key);
    let fields = json!({"bot": bot, "turnId": turn, "path": path, "action": action});
    app.run(&key, "turn_file", fields, &[]);
}

pub fn body(app: &App, cx: &Cx, k: &Tokens, bot: &Bot) -> V {
    let mut flow = Flow::new();
    let pages = &app.state.pages;
    let listed: Option<Listed> = pages.value(LIST);
    let answered = &app.files.answered;
    let none = listed.as_ref().is_some_and(|l| l.files.is_empty());
    let unlisted = if bot.agent.is_some() {
        "Pictures it makes, and files made by shell commands, by its agent on its own, or in a deleted chat, are not listed."
    } else {
        "Pictures it makes, and files made by shell commands or in a deleted chat, are not listed."
    };
    if none && answered.is_empty() && app.forms.value(FIND, "").is_empty() {
        let says = format!("No files yet. What {} makes or changes is here.", bot.name);
        flow.p(controls::empty(k, "files-empty", Dotted::Note, &says)
            .child(addons::small(k, unlisted)));
        return page("files-page", flow.flush().col());
    }
    flow.push(
        0.0,
        SPACE_2,
        forms::field(app, k, FIND, "Find a file by name", "")
            .placeholder("Find a file by name…")
            .max_len(200)
            .search()
            .on_change(typed)
            .build(cx)
            .fill(k.bg_soft),
    );
    flow.push(SPACE_2, SPACE_3, addons::small(k, unlisted));
    if let Some(why) = pages.error(LIST) {
        flow.p(addons::error_line(k, why).key("files-error"));
        flow.p(row().child(
            controls::action(k, "files-again", "Try again", Kind::Fill, false, true).on_press(ask),
        ));
    } else if let Some(listed) = listed {
        if none {
            let says = format!("No file has “{}” in its name.", mark_plain(answered));
            flow.p(addons::note(k, &says).key("files-no-match"));
        }
        let rows = listed.files.iter().map(|file| file_row(app, cx, k, file));
        flow.push(0.0, SPACE_3, addons::rows(rows.collect()));
        if listed.more && app.files.limit < MOST {
            flow.p(row().child(
                controls::action(k, "files-more", "Show more", Kind::Fill, false, true).on_press(
                    |app: &mut App| {
                        app.files.limit += STEP;
                        ask(app);
                    },
                ),
            ));
        } else if listed.more {
            let says = format!("Only the newest {MOST} are listed. Find an older one by its name.");
            flow.p(addons::small(k, &says));
        }
    } else {
        flow.p(addons::note(k, "Loading…"));
    }
    page("files-page", flow.flush().col())
}

fn file_row(app: &App, cx: &Cx, k: &Tokens, file: &File) -> V {
    let (entry, saves) = (&file.entry, &app.state.pages.saves);
    let (path, key) = (&entry.path, format!("files:{}", entry.path));
    let name = mark_plain(&entry.name);
    // What the last Open or Show in Finder said is newer than the list.
    let tried = act_key(path);
    let failed = |code: &str| {
        let failure = saves.failure(&tried).filter(|f| f.code == code);
        failure.map(|f| f.message.as_str())
    };
    let refused = failed("refused").or(entry.refused.as_deref());
    let only_shown = failed("only_shown");
    let opens = entry.opens && only_shown.is_none();
    let note = only_shown
        .or_else(|| saves.output(&tried)?["note"].as_str())
        .or(entry.note.as_deref());

    let mut about = vec![entry.kind.clone()];
    match entry.bytes {
        _ if refused.is_some() => about.push("unavailable".to_owned()),
        Some(bytes) => about.push(addons::size_text(bytes)),
        None => {}
    }
    about.push(times::day_time(&app.zone, file.at_ms, app.now));
    let chat = (file.conversation.as_ref())
        .and_then(|id| app.state.conversations.iter().find(|c| c.id == *id));
    let from = match chat {
        Some(chat) => Some(format!("From “{}”", mark_plain(conversations::label(chat)))),
        None if file.conversation.is_none() => Some("Its chat is gone".to_owned()),
        None => None,
    };

    let mut actions = Vec::new();
    let mut items = Vec::new();
    if let (None, Some(turn)) = (refused, &file.turn_id) {
        let does = |action: &'static str| {
            let (turn, path) = (turn.clone(), path.clone());
            move |app: &mut App| act(app, &turn, &path, action)
        };
        let button = |key: String, label: &str| {
            controls::small(k, key, &format!("{label}: {name}"), label, false)
        };
        if opens {
            actions.push(button(format!("{key}-open"), "Open").on_press(does("open")));
            items.push(MenuItem::new("Show in Finder").on_press(does("reveal")));
        } else {
            actions
                .push(button(format!("{key}-reveal"), "Show in Finder").on_press(does("reveal")));
        }
    }
    let copied = path.clone();
    items.push(
        MenuItem::new("Copy path").on_press_with(move |_: &mut App, act| act.copy(copied.clone())),
    );
    if let Some(chat) = chat {
        let (bot, id) = (chat.bot.clone(), chat.id.clone());
        items.push(
            MenuItem::new("Go to chat")
                .on_press(move |app: &mut App| app.open_conversation(&bot, &id)),
        );
    }
    actions.push(addons::row_menu(app, cx, k, &key, &name, items));

    let (glyph, ink) = if refused.is_some() {
        (Glyph::CircleAlert, k.fg_muted)
    } else {
        (Glyph::FileText, k.fg)
    };
    let why = if let Some(why) = refused {
        Some(words(why, SIZE_SMALL, LEADING_SMALL, k.warn))
    } else if let Some(failure) = saves.failure(&tried).filter(|_| only_shown.is_none()) {
        Some(addons::small_error(k, &failure.message))
    } else {
        note.map(|note| addons::small(k, note))
    };
    let mut lines = vec![
        words(name.clone(), SIZE_UI, LEADING, ink)
            .max_lines(2)
            .tip(mark_plain(path)),
        addons::small(k, &about.join(" · ")),
    ];
    lines.extend(from.map(|from| addons::small(k, &from).max_lines(1)));
    lines.extend(why);
    let what = row()
        .w(0.0)
        .grow(1.0)
        .gap(SPACE_3)
        .align(Align::Start)
        // In the middle of the name's line.
        .child(
            row()
                .h(LEADING)
                .shrink(0.0)
                .align(Align::Center)
                .child(sign(glyph, ICON, k.fg_muted)),
        )
        .child(addons::what_of(lines));
    addons::tile(k, key, addons::tile_line(what, actions), Vec::new())
}
