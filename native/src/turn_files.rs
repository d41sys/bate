//! The files a turn wrote or changed, as chips under its answer: name, kind and size; pressed,
//! Open, Show in Finder, Copy path and the changes (see "Files of a turn" in `PROTOCOL.md`).
//!
//! The list of a turn is a watched resource (`turn_files`), asked once the turn has ended and
//! again after an undo in it. A press asks the service to look at the file again (`turn_file`),
//! and so does each of Open and Show in Finder; a refusal is said under the chips in the
//! service's words. Nothing here touches the file.

use crate::app::App;
use crate::chat::{self, Item, Part, Shown};
use crate::controls::{self, Tip};
use crate::icons::{Glyph, sign};
use crate::resource::Resource;
use crate::reveal::mark_plain;
use crate::tokens::*;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use weft::{
    Align, Color, Cross, Cursor, El, Placement, Role, Side, col, overlay, row, text, wrap_row,
};

type V = El<App>;

/// Where the lists are kept (`State::pages`): one for each turn that changed files.
const LISTS: &str = "turnfiles:";
/// What the look at the pressed file answered.
const CHECK: &str = "turnfile:check";
/// The outcome of Open and Show in Finder.
const ACT: &str = "turnfile:act";
/// The turns of a long conversation whose files are asked about: the newest.
const TURNS: usize = 30;

#[derive(Debug, Default)]
pub struct Page {
    /// The turn and the path of the chip that is pressed.
    open: Option<(String, String)>,
    /// The chip whose Open or Show in Finder was last asked for.
    acted: Option<(String, String)>,
    /// What the newest look at a chip's file said, where one was made since its turn was listed:
    /// why it cannot be used, or nothing. It wins over the list, whether the chip is pressed or
    /// not.
    seen: HashMap<(String, String), Option<String>>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Entry {
    pub path: String,
    pub name: String,
    pub kind: String,
    #[serde(default)]
    pub bytes: Option<u64>,
    pub opens: bool,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub refused: Option<String>,
    /// The name `list_changes` has for the file, when it is in the bot's folder.
    #[serde(default)]
    pub changes: Option<String>,
}

#[derive(Deserialize)]
struct Listed {
    files: Vec<Entry>,
    #[serde(default)]
    more: bool,
}

/// What the calls of one turn say of its files.
struct Turn<'a> {
    nonce: &'a str,
    /// The index of the turn's last shown item.
    end: usize,
    changes: usize,
    undone: usize,
}

impl Turn<'_> {
    /// An undo, or a call more, makes another key, so the list is asked again.
    fn key(&self) -> String {
        format!("{LISTS}{}:{}:{}", self.nonce, self.changes, self.undone)
    }
}

/// The turn that ends at `end`, if it changed files.
fn turn_ending(shown: &[Shown], end: usize) -> Option<Turn<'_>> {
    let (mut changes, mut undone) = (0, 0);
    for item in shown[..=end].iter().rev() {
        match item {
            Shown::Item(Item::User(said)) => {
                return (changes > 0 && !said.nonce.is_empty()).then_some(Turn {
                    nonce: &said.nonce,
                    end,
                    changes,
                    undone,
                });
            }
            Shown::Run { parts, .. } | Shown::Helpers { parts, .. } => {
                changes += chat::changed_files(parts).len();
                undone += parts
                    .iter()
                    .filter(|p| matches!(p, Part::Tool(call) if call.undone))
                    .count();
            }
            _ => {}
        }
    }
    None
}

/// Whether the turn's last item is at `i`, and the turn is over.
fn ends_at(app: &App, i: usize) -> bool {
    match app.shown.get(i + 1) {
        Some(next) => matches!(next, Shown::Item(Item::User(_))),
        None => !app.working(),
    }
}

/// Asks for the files of each ended turn that changed some and has not been asked about.
pub fn follow(app: &mut App) {
    look(app);
    let Some(bot) = app.state.open.as_ref().map(|o| o.bot.clone()) else {
        return;
    };
    let wanted: Vec<(String, String)> = (0..app.shown.len())
        .rev()
        .filter(|&i| ends_at(app, i))
        .filter_map(|i| turn_ending(&app.shown, i))
        .take(TURNS)
        .filter(|turn| !app.state.pages.is_watched(&turn.key()))
        .map(|turn| (turn.key(), turn.nonce.to_owned()))
        .collect();
    for (key, nonce) in wanted {
        // A new list is newer than any look made before it.
        app.turn_files.seen.retain(|(turn, _), _| *turn != nonce);
        if app
            .turn_files
            .open
            .as_ref()
            .is_some_and(|(turn, _)| *turn == nonce)
        {
            close(app);
        }
        let fields = json!({"bot": bot, "turnId": nonce});
        app.watch(Resource::new(key, "turn_files", fields, &[]));
    }
}

/// Keeps what the service said of a file: a look at the pressed one, or a refused Open.
fn look(app: &mut App) {
    if let Some(chip) = &app.turn_files.open
        && let Some(looked) = app.state.pages.fetched(CHECK)
        // Only `refused` says the file cannot be used: a look that failed otherwise says nothing
        // of it.
        && (looked.value.is_some() || looked.error.as_ref().is_some_and(|e| e.code == "refused"))
    {
        let why = looked.error.as_ref().map(|e| e.message.clone());
        app.turn_files.seen.insert(chip.clone(), why);
    }
    if let Some(chip) = &app.turn_files.acted
        && let Some(failed) = app.state.pages.saves.failure(ACT)
        && failed.code == "refused"
    {
        let why = failed.message.clone();
        app.turn_files.seen.insert(chip.clone(), Some(why));
    }
}

/// The pressed chip's actions go away.
fn close(app: &mut App) {
    app.state.unwatch("turnfile:");
    app.state.pages.saves.clear(ACT);
    app.turn_files.open = None;
    app.turn_files.acted = None;
}

/// Another conversation is about to be shown.
pub fn leave(app: &mut App) {
    app.state.unwatch(LISTS);
    close(app);
    app.turn_files.seen.clear();
}

/// A chip is pressed: its actions show, and the service looks at the file again.
fn press(app: &mut App, nonce: &str, path: &str) {
    let chip = (nonce.to_owned(), path.to_owned());
    let again = app.turn_files.open.as_ref() == Some(&chip);
    close(app);
    if again {
        return;
    }
    app.turn_files.open = Some(chip);
    ask(app, nonce, path, "check");
}

fn ask(app: &mut App, nonce: &str, path: &str, action: &str) {
    let Some(bot) = app.state.open.as_ref().map(|o| o.bot.clone()) else {
        return;
    };
    let fields = json!({"bot": bot, "turnId": nonce, "path": path, "action": action});
    if action == "check" {
        app.read_now(CHECK, "turn_file", fields);
    } else {
        app.state.pages.saves.clear(ACT);
        app.turn_files.acted = Some((nonce.to_owned(), path.to_owned()));
        app.run(ACT, "turn_file", fields, &[]);
    }
}

fn small(words: String, ink: Color) -> V {
    text(words)
        .font_size(SIZE_SMALL)
        .line_height(LEADING_SMALL)
        .color(ink)
}

/// Whether the turn that the item at `at` is part of has chips under its answer.
pub fn listed_from(app: &App, at: usize) -> bool {
    (at..app.shown.len())
        .find(|&end| ends_at(app, end))
        .and_then(|end| turn_ending(&app.shown, end))
        .and_then(|turn| app.state.pages.value::<Listed>(&turn.key()))
        .is_some_and(|listed| !listed.files.is_empty())
}

/// The chips under the answer of the turn whose last item is `shown[i]`, if it changed files.
pub fn chips(app: &App, i: usize, k: &Tokens) -> Option<V> {
    if !ends_at(app, i) {
        return None;
    }
    let turn = turn_ending(&app.shown, i)?;
    debug_assert_eq!(turn.end, i);
    let listed: Listed = app.state.pages.value(&turn.key())?;
    if listed.files.is_empty() {
        return None;
    }
    let pressed = app
        .turn_files
        .open
        .as_ref()
        .filter(|(nonce, _)| nonce == turn.nonce);
    let mut chips = wrap_row()
        .key(format!("turn-files-{}", turn.nonce))
        .role(Role::Group)
        .label("Files of this turn")
        .gap(SPACE_1)
        .line_gap(SPACE_1);
    let mut card = None;
    for (at, file) in listed.files.iter().enumerate() {
        let is_open = pressed.is_some_and(|(_, path)| *path == file.path);
        let gone = refusal(app, turn.nonce, file).is_some();
        chips = chips.child(chip(turn.nonce, at, file, is_open, gone, k));
        if is_open {
            card = Some(actions(app, turn.nonce, at, file, k));
        }
    }
    // Drawn over everything, against the pressed chip: no chip moves for it.
    let mut out = col()
        .gap(SPACE_2)
        .pad_xy(0.0, SPACE_1)
        .child(chips)
        .children(card);
    if listed.more {
        out = out.child(small(
            "More files changed than are listed here.".to_owned(),
            k.fg_muted,
        ));
    }
    Some(out)
}

/// Why the file cannot be acted on now: the newest look wins over the list, both ways, for the
/// file may have gone, or come back, since it was listed.
fn refusal(app: &App, nonce: &str, file: &Entry) -> Option<String> {
    let chip = (nonce.to_owned(), file.path.clone());
    let seen = app.turn_files.seen.get(&chip);
    seen.map_or_else(|| file.refused.clone(), Clone::clone)
}

/// `gone`: it cannot be acted on, and looks it.
fn chip(nonce: &str, at: usize, file: &Entry, is_open: bool, gone: bool, k: &Tokens) -> V {
    let name = mark_plain(&file.name);
    let about = match (gone, file.bytes) {
        (true, _) => format!("{} · unavailable", file.kind),
        (false, Some(bytes)) => format!("{} · {}", file.kind, crate::addons::size_text(bytes)),
        (false, None) => file.kind.clone(),
    };
    let (owned_nonce, path) = (nonce.to_owned(), file.path.clone());
    let (ink, glyph) = if gone {
        (k.fg_muted, Glyph::CircleAlert)
    } else {
        (k.fg, Glyph::FileText)
    };
    row()
        .key(format!("file-{nonce}-{at}"))
        .role(Role::Button)
        .label(format!("{name}, {about}"))
        .expanded(is_open)
        .gap(SPACE_2)
        .align(Align::Center)
        .min_h(CONTROL_H_SMALL)
        .max_w(THREAD_W / 2.0)
        .pad_xy(SPACE_2, SPACE_0)
        .radius(RADIUS_M)
        // One that cannot be used is an outline with nothing in it.
        .fill(if gone {
            Color::TRANSPARENT
        } else if is_open {
            k.bg_current
        } else {
            k.fill()
        })
        // The pressed one is ringed: its fill alone is faint, most of all in the dark.
        .border(
            1.0,
            if is_open {
                k.fg_muted
            } else if gone {
                k.border
            } else {
                Color::TRANSPARENT
            },
        )
        .hover_fill(if is_open {
            k.bg_current
        } else {
            k.fill_hover()
        })
        .cursor(Cursor::Pointer)
        .focusable()
        .focus_ring(k.accent)
        .tip(mark_plain(&file.path))
        .child(sign(glyph, 14.0, k.fg_muted))
        .child(
            text(name)
                .max_lines(1)
                .shrink(1.0)
                .font_size(SIZE_UI)
                .line_height(LEADING)
                .color(ink),
        )
        .child(small(about, k.fg_muted).shrink(0.0))
        .on_press(move |app: &mut App| press(app, &owned_nonce, &path))
}

/// What can be done with the pressed file, in a box against its chip.
fn actions(app: &App, nonce: &str, at: usize, file: &Entry, k: &Tokens) -> V {
    let looked = app.state.pages.fetched(CHECK);
    let refused = refusal(app, nonce, file);
    let now = looked.and_then(|f| f.value.as_ref());
    // An Open may be asked before the look has answered: that it is only shown is not that it
    // cannot be used.
    let shown_only = (app.state.pages.saves.failure(ACT))
        .filter(|failed| failed.code == "only_shown")
        .map(|failed| failed.message.clone());
    let opens = shown_only.is_none() && now.map_or(file.opens, |v| v["opens"] == Value::Bool(true));
    let note = shown_only
        .clone()
        .or_else(|| now.and_then(|v| v["note"].as_str().map(str::to_owned)))
        .or_else(|| file.note.clone());

    let mut buttons = wrap_row()
        .key("turn-file-actions")
        .role(Role::Group)
        .label(format!("Actions for {}", mark_plain(&file.name)))
        .gap(SPACE_1)
        .line_gap(SPACE_1)
        .align(Align::Center);
    let button = |key: &str, words: &str| controls::small(k, key.to_owned(), words, words, false);
    if refused.is_none() {
        let act = |action: &'static str, key: &str, words: &str| {
            let (nonce, path) = (nonce.to_owned(), file.path.clone());
            button(key, words).on_press(move |app: &mut App| ask(app, &nonce, &path, action))
        };
        if opens {
            buttons = buttons.child(act("open", "turn-file-open", "Open"));
        }
        buttons = buttons.child(act("reveal", "turn-file-reveal", "Show in Finder"));
    }
    let path = file.path.clone();
    buttons = buttons.child(
        button("turn-file-copy", "Copy path")
            .on_press_with(move |_: &mut App, act| act.copy(path.clone())),
    );
    if let Some(changed) = file.changes.clone() {
        buttons = buttons.child(button("turn-file-changes", "Changes").on_press(
            move |app: &mut App| {
                close(app);
                crate::changes::show_file(app, &changed);
            },
        ));
    }
    let mut out = overlay()
        .key("turn-file-card")
        .role(Role::Dialog)
        .label(mark_plain(&file.name))
        .enter(controls::arrive())
        .exit(controls::arrive())
        .anchor(format!("file-{nonce}-{at}"))
        .placement(
            Placement::default()
                .side(Side::Top)
                .cross(Cross::Start)
                .gap(SPACE_1),
        )
        .on_dismiss(|app: &mut App| close(app))
        .max_w(THREAD_W / 2.0)
        .gap(SPACE_2)
        .pad(SPACE_2)
        .fill(k.bg_raised)
        .radius(RADIUS_L)
        .shadows(shadow_2(k.scheme))
        .child(buttons);
    // A refused Open is said once, as why the file cannot be used, and one that is only shown
    // as the note under it.
    if let Some(error) = app.state.pages.saves.error(ACT)
        && refused.as_deref() != Some(error)
        && shown_only.as_deref() != Some(error)
    {
        out = out.child(small(error.to_owned(), k.danger).role(Role::Alert));
    }
    if let Some(words) = refused {
        out = out.child(small(words, k.warn).role(Role::Status));
    } else if let Some(words) = note {
        out = out.child(small(words, k.fg_muted));
    }
    out
}
