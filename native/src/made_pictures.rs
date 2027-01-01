//! The pictures a bot made (PROTOCOL.md, Pictures the bot makes): each stands in the chat under the
//! last thing of its turn, in its own proportions while it is on its way, and is opened large by a
//! press. They are asked for, kept and opened as the pictures of a call's result are
//! (`call_pictures`); the name of one is its file's path in the bot's folder.

use crate::app::App;
use crate::call_pictures::{self, GONE, Stands};
use crate::chat::{Call, Item, Made, Part, Shown};
use crate::controls::words;
use crate::tokens::*;
use weft::{Align, Cx, El, Justify, Picture, col, el, wrap_row};

type V = El<App>;

/// How high a picture is at most: one alone, and one of several.
const ALONE: f32 = 360.0;
const OF_SEVERAL: f32 = 200.0;

/// Whether `name` is a made picture's and not a frame's of the filmstrip.
pub fn is_made(name: &str) -> bool {
    proto::pictures::name_of(name).is_some()
}

/// Whether a turn's last item is at `i`, so far or for good.
fn is_last(shown: &[Shown], i: usize) -> bool {
    shown
        .get(i + 1)
        .is_none_or(|next| matches!(next, Shown::Item(Item::User(_))))
}

/// The calls of the turn whose last item is at `i`, the oldest first.
fn calls(shown: &[Shown], i: usize) -> impl DoubleEndedIterator<Item = &Call> {
    let turn = &shown[..=i];
    let from = turn
        .iter()
        .rposition(|item| matches!(item, Shown::Item(Item::User(_))))
        .map_or(0, |user| user + 1);
    turn[from..]
        .iter()
        .flat_map(|item| match item {
            Shown::Run { parts, .. } | Shown::Helpers { parts, .. } => parts.as_slice(),
            _ => &[],
        })
        .filter_map(|part| match part {
            Part::Tool(call) => Some(call),
            Part::Thinking { .. } => None,
        })
}

/// The pictures that stand under the item at `i`, each with its call.
fn at(shown: &[Shown], i: usize) -> Vec<(&Call, &Made)> {
    if !is_last(shown, i) {
        return Vec::new();
    }
    calls(shown, i)
        .flat_map(|call| call.made.iter().map(move |made| (call, made)))
        .collect()
}

/// The names of the pictures that stand under the item at `i`.
pub fn names(shown: &[Shown], i: usize) -> impl Iterator<Item = &String> {
    at(shown, i).into_iter().map(|(_, made)| &made.path)
}

/// The pictures of the turn that made `path`, each with its call.
pub fn beside<'a>(shown: &'a [Shown], path: &str) -> Vec<(&'a Call, &'a String)> {
    (0..shown.len())
        .rev()
        .map(|i| at(shown, i))
        .find(|made| made.iter().any(|(_, made)| made.path == path))
        .into_iter()
        .flatten()
        .map(|(call, made)| (call, &made.path))
        .collect()
}

/// What stands under the item at `i`, in a column `room` wide: the pictures of the turn that ends
/// there, or why there is none when the bot said nothing of it.
pub fn under(app: &App, cx: &Cx, i: usize, room: f32, k: &Tokens) -> Option<V> {
    let all = at(&app.shown, i);
    if all.is_empty() {
        return failed(app, i, k);
    }
    let high = if all.len() == 1 { ALONE } else { OF_SEVERAL };
    let pictures = all.into_iter().map(|(call, made)| {
        let own = (made.width.max(1) as f32, made.height.max(1) as f32);
        let size = call_pictures::fit(own, (room, high));
        let key = format!("made:{}", made.path);
        match call_pictures::stands(app, cx, &made.path) {
            Stands::Here(picture, _) => {
                let label = format!("Enlarge the picture: {}", call_pictures::said(call));
                call_pictures::pressable(k, key, &label, picture, size, RADIUS_L, &made.path)
            }
            Stands::Gone => words(GONE, SIZE_SMALL, LEADING_SMALL, k.fg_muted),
            // As large as the picture will be, so that nothing moves when it comes.
            Stands::Coming => col()
                .key(key)
                .size(size.0, size.1)
                .radius(RADIUS_L)
                .fill(k.bg_soft)
                .align(Align::Center)
                .justify(Justify::Center)
                .child(words(
                    call_pictures::COMING,
                    SIZE_SMALL,
                    LEADING_SMALL,
                    k.fg_muted,
                )),
        }
    });
    Some(
        wrap_row()
            .pad_xy(0.0, SPACE_2)
            .gap(SPACE_2)
            .line_gap(SPACE_2)
            .children(pictures),
    )
}

/// The provider can refuse a picture without the model saying a word: then the reason is said here
/// and not only in the shut row of the call.
fn failed(app: &App, i: usize, k: &Tokens) -> Option<V> {
    if !is_last(&app.shown, i)
        || !matches!(
            app.shown[i],
            Shown::Run { .. } | Shown::Item(Item::Ended { .. })
        )
    {
        return None;
    }
    if i + 1 == app.shown.len() && app.working() {
        return None;
    }
    let call = calls(&app.shown, i)
        .rev()
        .find(|call| call.tool == proto::pictures::TOOL)?;
    let why = call
        .output
        .as_deref()
        .filter(|_| call.is_error == Some(true))?;
    Some(
        el().pad_xy(0.0, SPACE_1)
            .child(words(why, SIZE_SMALL, LEADING_SMALL, k.danger)),
    )
}

/// The two things to do with a made picture that is shown large.
pub fn actions(k: &Tokens, picture: &Picture) -> [V; 2] {
    let (saved, copied) = (picture.clone(), picture.clone());
    let button = |key: &str, says| {
        let key = format!("{}:{key}", call_pictures::LARGE);
        crate::controls::action(k, key, says, crate::controls::Kind::Fill, false, true)
    };
    [
        button("copy", "Copy").on_press_with(move |_: &mut App, act| act.copy_picture(&copied)),
        button("save", "Save a copy…")
            .on_press_with(move |_: &mut App, act| act.save_picture(&saved)),
    ]
}
