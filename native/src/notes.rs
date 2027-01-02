//! Note changes on Today: what bots propose to write in the notes vault, the whole difference of
//! each before it is approved, and what became of it (`list_proposals`).

use crate::addons;
use crate::app::App;
use crate::changes::diff::{self, Kind as Line};
use crate::changes::gutter;
use crate::controls::{mono, words};
use crate::forms::{self, Kind};
use crate::resource::Resource;
use crate::tokens::*;
use serde::Deserialize;
use serde_json::json;
use std::path::PathBuf;
use weft::{Align, El, Justify, col, row};

type V = El<App>;

const LISTED: &str = "day:notes";

#[derive(Debug, Deserialize)]
struct Listed {
    proposals: Vec<Change>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Change {
    id: String,
    bot: String,
    path: String,
    status: String,
    reason: Option<String>,
    revision: u32,
    is_new: bool,
    new_folders: Vec<String>,
    notes: Vec<String>,
    diff: String,
    changed_at_ms: i64,
    can_approve: bool,
    can_undo: bool,
    /// The note's place on this Mac.
    file: Option<String>,
}

impl Change {
    /// The person has yet to decide, or has to look: shown however old.
    fn open(&self) -> bool {
        matches!(
            self.status.as_str(),
            "pending" | "stale" | "applying" | "undoing" | "uncertain"
        )
    }

    /// It is the person's turn: a change that is being written or undone waits for nobody.
    fn waits(&self) -> bool {
        self.open() && !matches!(self.status.as_str(), "applying" | "undoing")
    }

    fn says(&self) -> &'static str {
        match self.status.as_str() {
            "pending" => "proposes a change to",
            "stale" => "proposed a change to a note that has changed since:",
            "applying" => "is being written:",
            "applied" => "wrote",
            "undoing" => "is being undone:",
            "undone" => "was undone:",
            "uncertain" => "may or may not have been written:",
            _ => "",
        }
    }
}

pub fn resource() -> Resource {
    Resource::new(
        LISTED,
        "list_proposals",
        json!({}),
        &["notes_changed", "vault_changed", "bots_changed"],
    )
}

/// Whether the service has said which changes there are.
pub fn listed(app: &App) -> bool {
    app.state.pages.get(LISTED).is_some()
}

/// How many changes wait for the person.
pub fn count(app: &App) -> usize {
    (app.state.pages.value::<Listed>(LISTED))
        .map_or(0, |l| l.proposals.iter().filter(|c| c.waits()).count())
}

/// What is shown on the day starting at `day`: every open change, and what was written or
/// undone today.
fn shown(app: &App, day: i64) -> Vec<Change> {
    let listed = app.state.pages.value::<Listed>(LISTED);
    (listed.into_iter().flat_map(|l| l.proposals))
        .filter(|c| {
            c.open() || matches!(c.status.as_str(), "applied" | "undone") && c.changed_at_ms >= day
        })
        .collect()
}

/// The tiles of the changes that wait for the person. The first that can be approved has the
/// page's main button while it is not given (`main`).
pub fn waiting(app: &App, k: &Tokens, day: i64, main: &mut bool) -> Vec<V> {
    (shown(app, day).iter())
        .filter(|c| c.waits())
        .map(|c| tile(app, k, c, c.can_approve && std::mem::take(main)))
        .collect()
}

/// The tiles of the changes that are being made, or were made or undone today, none when there is nothing to show.
pub fn done(app: &App, k: &Tokens, day: i64) -> Vec<V> {
    let mut tiles: Vec<V> = (shown(app, day).iter())
        .filter(|c| !c.waits())
        .map(|c| tile(app, k, c, false))
        .collect();
    if let Some(why) = app.state.pages.error(LISTED) {
        tiles.push(forms::error(k, why));
    }
    tiles
}

fn tile(app: &App, k: &Tokens, change: &Change, main: bool) -> V {
    let who = (app.state.bots.iter())
        .find(|b| b.id == change.bot)
        .map_or(change.bot.as_str(), |b| b.name.as_str());
    let title = format!("{who} {}", change.says());
    let mut said = Vec::new();
    if change.is_new && change.open() {
        said.push(addons::small(k, "A new note."));
    }
    if !change.new_folders.is_empty() && change.open() {
        let folders = change.new_folders.join(", ");
        said.push(addons::small(k, &format!("Makes the folder {folders}.")));
    }
    // The service sends an empty reason when there is nothing to say.
    let why = change.reason.as_deref().filter(|why| !why.is_empty());
    said.extend(why.map(|why| forms::error(k, why)));
    said.extend(change.notes.iter().map(|n| addons::small(k, n)));
    let path = words(&change.path, SIZE_UI, LEADING, k.fg).weight(WEIGHT_STRONG);
    let mut content = vec![forms::named(
        words(&title, SIZE_UI, LEADING, k.fg_muted),
        vec![forms::named(path, said)],
    )];
    if change.open() && !change.diff.is_empty() {
        content.push(difference(k, &change.id, &change.diff));
    }
    let key = format!("today:note:{}", change.id);
    let saves = &app.state.pages.saves;
    if let Some(why) = saves.error(&key) {
        content.push(forms::error(k, why));
    }
    let free = !saves.busy(&key);
    let decide = |id: &str, words_of: &str, kind, decision: &'static str| {
        let (key, proposal, revision) = (key.clone(), change.id.clone(), change.revision);
        let id = format!("today-note-{}-{id}", change.id);
        forms::action(k, id, words_of, kind, true, free).on_press(move |app: &mut App| {
            if !app.state.pages.saves.busy(&key) {
                let fields =
                    json!({"proposal": proposal, "decision": decision, "revision": revision});
                app.run(&key, "act_note", fields, &[LISTED]);
            }
        })
    };
    let mut buttons = Vec::new();
    if change.can_approve {
        let kind = if main { Kind::Primary } else { Kind::Fill };
        buttons.push(decide("approve", "Approve", kind, "approve"));
    }
    if matches!(change.status.as_str(), "pending" | "stale" | "uncertain") {
        buttons.push(decide("dismiss", "Dismiss", Kind::Fill, "dismiss"));
    }
    if change.can_undo {
        buttons.push(decide("undo", "Undo", Kind::Fill, "undo"));
    }
    let look = matches!(change.status.as_str(), "applied" | "uncertain");
    if let Some(file) = (change.file.as_ref()).filter(|_| look) {
        let file = PathBuf::from(file);
        let id = format!("today-note-{}-open", change.id);
        buttons.push(
            forms::action(k, id, "Open", Kind::Fill, true, true)
                // A file opened as a folder is: by whatever the person has for it.
                .on_press_with(move |_, act| act.open_folder(file.clone())),
        );
    }
    if !buttons.is_empty() {
        content.push(forms::actions(buttons));
    }
    forms::tile(k, content).key(format!("today-note-{}", change.id))
}

/// Every line of the difference: what is approved is what is written.
pub fn difference(k: &Tokens, id: &str, diff: &str) -> V {
    let rows = diff::parse(diff);
    let numbers = gutter(&rows);
    let lines = rows.iter().enumerate().map(|(n, r)| {
        if r.kind == Line::Hunk {
            // Where lines are left out between two parts. Its numbers are for a program.
            let dots = mono("\u{22ef}", SIZE_SMALL, LEADING_SMALL, k.fg_muted);
            return row().pad_xy(SPACE_2, 0.0).children((n > 0).then_some(dots));
        }
        let (sign, fill) = match r.kind {
            Line::Add => ("+", Some(k.diff_add)),
            Line::Del => ("-", Some(k.diff_del)),
            _ => (" ", None),
        };
        let number = r.number().unwrap_or_default().to_string();
        let line = row()
            .key(format!("note-line-{id}-{n}"))
            .w_full()
            .align(Align::Start)
            .child(
                row()
                    .w(numbers)
                    .shrink(0.0)
                    .pad_xy(SPACE_2, 0.0)
                    .justify(Justify::End)
                    .child(mono(&number, SIZE_SMALL, LEADING_SMALL, k.fg_muted)),
            )
            // The padding is the box's: on the text itself, its height is measured as if it had
            // the whole width, and a wrapped line's end is cut off.
            .child(
                col().w(0.0).grow(1.0).pad_xy(SPACE_2, 0.0).child(
                    mono(
                        &format!("{sign}{}", r.text),
                        SIZE_SMALL,
                        LEADING_SMALL,
                        k.fg,
                    )
                    .selectable()
                    .w_full(),
                ),
            );
        match fill {
            Some(fill) => line.fill(fill),
            None => line,
        }
    });
    col().w_full().children(lines.collect::<Vec<_>>())
}
