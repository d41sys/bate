//! The later turns of the open conversation (`useLater.ts`, `ol.queue` with the label "Later
//! turns"): the turns the bot set itself, soonest first, each with the time it is set for, its
//! note and a button that takes it back.
//!
//! The list is a watched resource under [`KEY`]: the window asks `list_later` for the open
//! conversation, and again at every `later_changed` of it. [`follow`] keeps the watch on the
//! conversation that is open and [`leave`] drops it when another is shown.

use crate::app::App;
use crate::forms;
use crate::icons::{Glyph, sign, sign_icon};
use crate::resource::Resource;
use crate::times;
use crate::tokens::*;
use serde::Deserialize;
use serde_json::json;
use weft::motion::Motion;
use weft::{Align, Cursor, Edges, El, Role, col, row, text, wrap_row};

type V = El<App>;

/// Where the open conversation's later turns are kept (`State::pages`).
pub const KEY: &str = "chat:later";
/// Where the outcome of taking one back is kept: a refusal shows under the list.
pub const CANCEL: &str = "chat:later:cancel";

/// What the window holds of the later turns besides what the service said.
#[derive(Debug, Default)]
pub struct Page {
    /// The bot and the conversation the watch is for.
    watching: Option<(String, String)>,
}

/// One later turn, as `list_later` says it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Later {
    pub id: i64,
    pub due_ms: i64,
    pub note: String,
}

#[derive(Deserialize)]
struct Listed {
    later: Vec<Later>,
}

/// The conversation that is open is the one the list is of: watches it once its id is known, and
/// not again while it stays the same.
pub fn follow(app: &mut App) {
    let Some(open) = app.state.open.as_ref() else {
        return;
    };
    let Some(conversation) = open.conversation.clone() else {
        return;
    };
    let wanted = (open.bot.clone(), conversation);
    if app.later.watching.as_ref() == Some(&wanted) && app.state.pages.is_watched(KEY) {
        return;
    }
    app.state.unwatch(KEY);
    let fields = json!({"bot": wanted.0, "conversation": wanted.1});
    app.later.watching = Some(wanted);
    app.watch(Resource::new(KEY, "list_later", fields, &["later_changed"]));
}

/// Another conversation is about to be shown: what was asked of this one and what came of it is
/// forgotten, so that no chip of it shows in the next.
pub fn leave(app: &mut App) {
    app.state.unwatch(KEY);
    app.later.watching = None;
}

/// The later turns of the open conversation, soonest first as the service says them.
pub fn listed(app: &App) -> Vec<Later> {
    app.state
        .pages
        .value::<Listed>(KEY)
        .map_or_else(Vec::new, |l| l.later)
}

/// The person takes back the later turn `id`: it will not run.
pub fn cancel(app: &mut App, id: i64) {
    let Some(open) = app.state.open.as_ref() else {
        return;
    };
    let fields = json!({"bot": open.bot, "later": id});
    app.run(CANCEL, "cancel_later", fields, &[KEY]);
}

/// `ol.queue` of the later turns, and why one could not be taken back; none when nothing waits.
/// `lane` is the width of the conversation's column.
pub fn chips(app: &App, k: &Tokens, lane: f32) -> Option<V> {
    let later = listed(app);
    let failure = forms::failure(app, k, CANCEL);
    if later.is_empty() && failure.is_none() {
        return None;
    }
    let mut out = col().shrink(0.0);
    if !later.is_empty() {
        out = out.child(list(app, k, &later, lane));
    }
    if let Some(failure) = failure {
        out = out.child(failure.key("later-error"));
    }
    Some(out)
}

/// `.queue`: one chip for each turn, in a row that wraps.
fn list(app: &App, k: &Tokens, later: &[Later], lane: f32) -> V {
    wrap_row()
        .key("later")
        .role(Role::Group)
        .label("Later turns")
        .shrink(0.0)
        .gap(SPACE_1)
        .line_gap(SPACE_1)
        .align(Align::Start)
        .pad_xy(0.0, SPACE_1)
        .children(later.iter().map(|l| chip(app, k, l, lane)))
}

/// `.queue li`: the sign of a later turn, its time in the strong weight, its note and the button
/// that takes it back.
fn chip(app: &App, k: &Tokens, l: &Later, lane: f32) -> V {
    let id = l.id;
    let when = times::day_time(&app.zone, l.due_ms, app.now);
    row()
        .key(format!("later-{id}"))
        .gap(SPACE_1)
        .align(Align::Center)
        .max_w(lane)
        .min_w(0.0)
        .pad_edges(Edges {
            top: SPACE_0,
            right: SPACE_0,
            bottom: SPACE_0,
            left: SPACE_3,
        })
        .radius(RADIUS_M)
        .fill(k.fill())
        .child(sign(Glyph::CalendarClock, SIZE_SMALL, k.fg_muted).shrink(0.0))
        .child(
            text(when)
                .max_lines(1)
                .shrink(0.0)
                .font_size(SIZE_SMALL)
                .line_height(LEADING)
                .weight(WEIGHT_STRONG)
                .color(k.fg),
        )
        .child(
            text(&l.note)
                .min_w(0.0)
                .shrink(1.0)
                .font_size(SIZE_SMALL)
                .line_height(LEADING)
                .color(k.fg),
        )
        .child(
            row()
                .key(format!("later-cancel-{id}"))
                .role(Role::Button)
                .label(format!("Cancel the later turn: {}", l.note))
                .h(CONTROL_H_SMALL)
                .shrink(0.0)
                .pad_xy(SPACE_2, 0.0)
                .radius(RADIUS_M)
                .hover_fill(k.fill_hover())
                .animate(Motion::ease(FAST))
                .cursor(Cursor::Pointer)
                .focusable()
                .focus_ring(k.accent)
                .align(Align::Center)
                .on_press(move |app: &mut App| cancel(app, id))
                .child(sign_icon(Glyph::X, k.fg)),
        )
}
