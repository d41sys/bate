//! The pictures of a call's result: small beside the words of its shut row, whole in the opened
//! one, and as large as the window lets them when one is pressed. The service keeps them as frames
//! of the bot's step filmstrip; they are asked for when their row comes into view.

use crate::app::App;
use crate::call_words;
use crate::chat::{Call, Part, Shown};
use crate::controls::{self, kit_cx_window, words};
use crate::icons::Glyph;
use crate::made_pictures;
use crate::resource::LOST;
use crate::tokens::*;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use weft::{Align, Cx, El, ImageFit, Picture, PictureState, Role, col, el, row};

type V = El<App>;

const KEY: &str = "call-picture:";
/// The key of the dialog that shows one large.
pub const LARGE: &str = "picture-large";
/// How high a picture of an opened row is at most.
const HEIGHT: f32 = 240.0;
/// A small picture, which leaves the row as high as its words make it.
const SMALL: (f32, f32) = (SPACE_6, AVATAR_CHAT);
/// How many small ones a shut row has: the newest, which say how it ended.
const MOST: usize = 3;

/// The pictures that came, by frame; `None`: that frame cannot be shown.
#[derive(Default)]
pub struct Pictures {
    asked: HashSet<String>,
    came: HashMap<String, Option<Picture>>,
    /// The revision of the conversation whose rows were last looked through.
    seen: u64,
    /// The rows of the conversation that are built.
    rows: Range<usize>,
    /// The connection took a frame with it that is not asked for again yet.
    lost: bool,
    /// The frame that is shown large.
    large: Option<String>,
}

impl Pictures {
    fn gone(&self, frame: &str) -> bool {
        matches!(self.came.get(frame), Some(None))
    }
}

/// Another conversation is opened: what this one showed is put away. The rows stay as they are
/// built: the list says them again only when they are others, and it may be the same conversation.
pub fn forget(app: &mut App) {
    app.state.unwatch(KEY);
    let rows = app.call_pictures.rows.clone();
    app.call_pictures = Pictures {
        rows,
        ..Pictures::default()
    };
}

/// Asks for the frames that are not there yet.
fn ask(app: &mut App, frames: Vec<String>) {
    let Some(bot) = app.state.open.as_ref().map(|o| o.bot.clone()) else {
        return;
    };
    if !app.connected() {
        app.call_pictures.lost |= !frames.is_empty();
        return;
    }
    for frame in frames {
        if app.call_pictures.asked.insert(frame.clone()) {
            let (command, fields) = if made_pictures::is_made(&frame) {
                ("get_picture", json!({"bot": bot, "path": frame}))
            } else {
                ("get_step_frame", json!({"bot": bot, "frameId": frame}))
            };
            app.read_now(&format!("{KEY}{frame}"), command, fields);
        }
    }
}

/// The calls of a row, with the pictures of each.
fn calls(parts: &[Part]) -> impl Iterator<Item = &Call> {
    parts.iter().filter_map(|part| match part {
        Part::Tool(call) => Some(call),
        Part::Thinking { .. } => None,
    })
}

/// The rows `rows` of the conversation are built.
pub fn built(app: &mut App, rows: Range<usize>) {
    app.call_pictures.rows = rows;
    ask_shown(app);
}

/// Asks for the frames of the rows that are built: the few of a shut run, all of an open one.
pub fn ask_shown(app: &mut App) {
    let rows = app.call_pictures.rows.clone();
    let mut frames = Vec::new();
    for (at, shown) in app.shown.iter().enumerate().take(rows.end).skip(rows.start) {
        frames.extend(
            made_pictures::names(&app.shown, at)
                .filter(|name| !app.call_pictures.asked.contains(*name))
                .cloned(),
        );
        let (parts, open) = match shown {
            Shown::Run { id, parts } => {
                let live = app.working() && at + 1 == app.shown.len();
                (parts, app.runs.get(id).copied().unwrap_or(live))
            }
            Shown::Helpers { parts, .. } => (parts, true),
            _ => continue,
        };
        let all: Vec<&String> = calls(parts).flat_map(|c| &c.pictures).collect();
        let from = if open {
            0
        } else {
            all.len().saturating_sub(MOST)
        };
        frames.extend(
            (all[from..].iter())
                .filter(|f| !app.call_pictures.asked.contains(**f))
                .map(|f| (*f).clone()),
        );
    }
    ask(app, frames);
}

/// Takes in the frames that have arrived: each is made into a picture once.
pub fn after_lines(app: &mut App) {
    if app.call_pictures.seen != app.state.revision {
        app.call_pictures.seen = app.state.revision;
        ask_shown(app);
    }
    let Pictures { asked, came, .. } = &mut app.call_pictures;
    let mut lost = false;
    asked.retain(|frame| {
        let key = format!("{KEY}{frame}");
        if came.contains_key(frame) || app.state.pages.awaits(&key) {
            return true;
        }
        let Some(fetched) = app.state.pages.fetched(&key) else {
            return true;
        };
        if let Some(reply) = &fetched.value {
            came.insert(frame.clone(), picture(reply));
        } else if fetched.error.as_ref().is_some_and(|e| e.code == LOST) {
            // It is there still: it is asked for again.
            lost = true;
            return false;
        } else if fetched.error.is_some() {
            came.insert(frame.clone(), None);
        }
        true
    });
    app.call_pictures.lost |= lost;
    if app.call_pictures.lost && app.connected() {
        app.call_pictures.lost = false;
        ask_shown(app);
        if let Some(frame) = app.call_pictures.large.clone() {
            open(app, &frame);
        }
    }
}

/// Its bytes are read by weft, not on the thread of the window: whether they are a picture is what
/// [`Cx::picture`] says.
fn picture(reply: &Value) -> Option<Picture> {
    let bytes = crate::attach::unbase64(reply["data"].as_str()?)?;
    Some(Picture::from_bytes(bytes))
}

/// How far a frame has come.
pub(crate) enum Stands<'a> {
    Coming,
    /// The picture and its own size.
    Here(&'a Picture, (f32, f32)),
    Gone,
}

pub(crate) fn stands<'a>(app: &'a App, cx: &Cx, frame: &str) -> Stands<'a> {
    match app.call_pictures.came.get(frame) {
        None => Stands::Coming,
        Some(None) => Stands::Gone,
        Some(Some(picture)) => match cx.picture(picture) {
            PictureState::Loading => Stands::Coming,
            PictureState::Ready { width, height } => {
                Stands::Here(picture, (width as f32, height as f32))
            }
            PictureState::Failed(_) => Stands::Gone,
        },
    }
}

/// `size` made to fit in `room`, never larger than it is.
pub(crate) fn fit(size: (f32, f32), room: (f32, f32)) -> (f32, f32) {
    let by = (room.0 / size.0).min(room.1 / size.1).min(1.0);
    (size.0 * by, size.1 * by)
}

/// A picture that is a button: pressed, it is shown large. The hairline is what parts a white page
/// from the white sheet it is on.
pub(crate) fn pressable(
    k: &Tokens,
    key: String,
    label: &str,
    picture: &Picture,
    (w, h): (f32, f32),
    radius: f32,
    frame: &str,
) -> V {
    let frame = frame.to_owned();
    controls::button(k, key, label, false)
        .size(w, h)
        .radius(radius)
        .clip()
        .border(1.0, k.border)
        .hover_border(k.border_strong)
        .on_press(move |app: &mut App| open(app, &frame))
        .child(
            weft::image::<App>(picture)
                .fit(ImageFit::Cover)
                .w_full()
                .h_full()
                .a11y_hidden(true),
        )
}

/// The newest pictures of `of`, small, for the end of a shut row; `None` until one is there. The
/// keys are `<key>:small-<n>`.
fn small<'a>(
    app: &App,
    cx: &Cx,
    k: &Tokens,
    key: &str,
    of: impl Iterator<Item = &'a Call>,
) -> Option<V> {
    let all: Vec<(&Call, &String)> = of
        .flat_map(|call| call.pictures.iter().map(move |frame| (call, frame)))
        .collect();
    let from = all.len().saturating_sub(MOST);
    let there: Vec<V> = all[from..]
        .iter()
        .enumerate()
        .filter_map(|(n, (call, frame))| {
            let Stands::Here(picture, _) = stands(app, cx, frame) else {
                return None;
            };
            let label = format!("Enlarge the picture: {}", said(call));
            let key = format!("{key}:small-{n}");
            let one = pressable(k, key, &label, picture, SMALL, RADIUS_S, frame);
            Some(one.enter(controls::arrive()))
        })
        .collect();
    (!there.is_empty()).then(|| {
        row()
            .key(format!("{key}:small"))
            .shrink(0.0)
            // As high as the row's words are, so that it stands on their line.
            .h(CONTROL_H)
            .align(Align::Center)
            .gap(SPACE_1)
            .children(there)
    })
}

/// The small pictures of a shut run.
pub fn of_run(app: &App, cx: &Cx, run: i64, parts: &[Part], k: &Tokens) -> Option<V> {
    small(app, cx, k, &format!("run-{run}"), calls(parts))
}

/// The small pictures of a shut call.
pub fn of_call(app: &App, cx: &Cx, call: &Call, k: &Tokens) -> Option<V> {
    let key = format!("call-{}", call.id);
    small(app, cx, k, &key, std::iter::once(call))
}

/// What the call did, in words.
pub(crate) fn said(call: &Call) -> String {
    call_words::line(call, call_words::state(call, false, false))
}

/// What the opened row of `call` shows of its pictures, in a column `room` wide.
pub fn shown(app: &App, cx: &Cx, call: &Call, room: f32, k: &Tokens) -> Vec<V> {
    let id = call.id;
    call.pictures
        .iter()
        .enumerate()
        .map(|(n, frame)| match stands(app, cx, frame) {
            Stands::Here(picture, size) => pressable(
                k,
                format!("call-{id}:picture-{n}"),
                &format!("Enlarge picture {} of the result", n + 1),
                picture,
                fit(size, (room, HEIGHT)),
                RADIUS_M,
                frame,
            )
            .align_self(Align::Start),
            Stands::Gone => quiet(k, GONE),
            Stands::Coming => quiet(k, COMING),
        })
        .collect()
}

pub(crate) const GONE: &str = "This picture cannot be shown.";
pub(crate) const COMING: &str = "Loading the picture…";

fn quiet(k: &Tokens, says: &str) -> V {
    words(says, SIZE_SMALL, LEADING_SMALL, k.fg_muted)
}

// ---- One picture, large ----

/// The pictures of the row that `frame` is in, each with its call: those that are known to be gone
/// are passed over.
fn beside<'a>(app: &'a App, frame: &str) -> Vec<(&'a Call, &'a String)> {
    if made_pictures::is_made(frame) {
        return made_pictures::beside(&app.shown, frame);
    }
    app.shown
        .iter()
        .find_map(|shown| match shown {
            Shown::Run { parts, .. } | Shown::Helpers { parts, .. } => calls(parts)
                .any(|c| c.pictures.iter().any(|f| f == frame))
                .then_some(parts),
            _ => None,
        })
        .into_iter()
        .flat_map(|parts| calls(parts))
        .flat_map(|call| call.pictures.iter().map(move |f| (call, f)))
        .filter(|(_, f)| f.as_str() == frame || !app.call_pictures.gone(f))
        .collect()
}

fn open(app: &mut App, frame: &str) {
    app.call_pictures.large = Some(frame.to_owned());
    let all = beside(app, frame)
        .into_iter()
        .map(|(_, f)| f.clone())
        .collect();
    ask(app, all);
}

fn close(app: &mut App) {
    app.call_pictures.large = None;
}

/// The picture `by` after the one that is shown; false at the end.
fn step(app: &mut App, by: isize) -> bool {
    let Some(frame) = &app.call_pictures.large else {
        return false;
    };
    let all = beside(app, frame);
    let next = (all.iter().position(|(_, f)| *f == frame))
        .and_then(|at| at.checked_add_signed(by))
        .and_then(|at| all.get(at))
        .map(|(_, f)| (*f).clone());
    let moved = next.is_some();
    if moved {
        app.call_pictures.large = next;
    }
    moved
}

/// A picture is shown large: one that was pressed, while its row is still there.
pub fn is_large(app: &App) -> bool {
    (app.call_pictures.large.as_ref())
        .is_some_and(|frame| beside(app, frame).iter().any(|(_, f)| *f == frame))
}

/// The picture that was pressed, as large as the window lets it, with the way to the others of its
/// row: the two buttons under it, or the arrow keys.
pub fn large(app: &App, cx: &Cx, k: &Tokens) -> Vec<V> {
    let Some(frame) = &app.call_pictures.large else {
        return Vec::new();
    };
    let all = beside(app, frame);
    let Some(at) = all.iter().position(|(_, f)| *f == frame) else {
        return Vec::new();
    };
    // The next one is read meanwhile, so that it is there at once.
    for near in [at.wrapping_sub(1), at + 1] {
        if let Some((_, f)) = all.get(near) {
            stands(app, cx, f);
        }
    }
    let many = all.len() > 1;
    let made = made_pictures::is_made(frame);
    let window = cx.size();
    // What the dialog has round the picture: its padding and its line, the title, the buttons.
    let edge = 2.0 * (SPACE_5 + 1.0);
    let foot = if many || made { FIELD_H + SPACE_4 } else { 0.0 };
    let room = (
        window.0 - 2.0 * SPACE_5 - edge,
        window.1 - 2.0 * SPACE_5 - edge - CONTROL_H - SPACE_4 - foot,
    );
    let least = (THREAD_W / 2.0).min(room.0);
    let mut actions = None;
    let (picture, wide) = match stands(app, cx, frame) {
        Stands::Here(picture, size) => {
            actions = made.then(|| made_pictures::actions(k, picture));
            let (w, h) = fit(size, room);
            let shown = weft::image::<App>(picture)
                .key(format!("{LARGE}:picture"))
                .label(said(all[at].0))
                .fit(ImageFit::Cover)
                .size(w, h)
                .border(1.0, k.border)
                .radius(RADIUS_S);
            (shown, w.max(least))
        }
        Stands::Gone => (quiet(k, GONE), least),
        Stands::Coming => (quiet(k, COMING), least),
    };
    // One line, whatever the call was given.
    let mut title = said(all[at].0);
    let most = ((wide - CONTROL_H) / (SIZE_TITLE * 0.6)) as usize;
    if let Some((cut, _)) = title.char_indices().nth(most) {
        title.truncate(cut);
        title.push('…');
    }
    let mut body = col().gap(SPACE_4).align(Align::Center).child(picture);
    let places = many.then(|| {
        let go = |key: &str, says: &str, glyph, by: isize, on: bool| {
            controls::icon(k, format!("{LARGE}:{key}"), says, glyph, false, !on).on_press(
                move |app: &mut App| {
                    step(app, by);
                },
            )
        };
        row()
            .align(Align::Center)
            .gap(SPACE_2)
            .child(go(
                "before",
                "Previous picture",
                Glyph::ChevronLeft,
                -1,
                at > 0,
            ))
            .child(
                words(
                    format!("{} of {}", at + 1, all.len()),
                    SIZE_SMALL,
                    LEADING_SMALL,
                    k.fg_muted,
                )
                .key(format!("{LARGE}:place"))
                .role(Role::Status),
            )
            .child(go(
                "after",
                "Next picture",
                Glyph::ChevronRight,
                1,
                at + 1 < all.len(),
            ))
    });
    // What can be done with a picture the bot made stands at the right, as the buttons of every
    // dialog do.
    if let Some(actions) = actions {
        let actions = row().gap(SPACE_2).children(actions);
        let foot = row().w_full().align(Align::Center).children(places);
        body = body.child(foot.child(el().grow(1.0)).child(actions));
    } else {
        body = body.children(places);
    }
    let [dim, panel] = kit_cx_window(k.scheme, window, |cx| {
        weft_kit::Dialog::new(LARGE, title)
            .size(wide + edge)
            .close_label("Close the picture")
            .child(body)
            .on_dismiss(|app: &mut App, _| close(app))
            .build(cx)
    });
    let panel = panel.on_key(|app: &mut App, ev| match ev.key.as_str() {
        "ArrowLeft" => step(app, -1),
        "ArrowRight" => step(app, 1),
        _ => false,
    });
    vec![dim, panel]
}
