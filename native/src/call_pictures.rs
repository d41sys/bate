//! The pictures of a call's result, in its opened row. The service keeps them as frames of the
//! bot's step filmstrip; they are asked for when the row is opened, and as they come to a row
//! that is open.

use crate::app::App;
use crate::chat::{Part, Shown};
use crate::tokens::{LEADING_SMALL, SIZE_SMALL, Tokens};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

const KEY: &str = "call-picture:";
const HEIGHT: f32 = 240.0;

/// The pictures that came, by frame; `None`: that frame cannot be shown.
#[derive(Default)]
pub struct Pictures {
    asked: HashSet<String>,
    came: HashMap<String, Option<weft::Picture>>,
    /// The revision of the conversation whose open rows were last looked through.
    seen: u64,
}

/// Asks for the frames that are not there yet.
fn ask(app: &mut App, frames: &[String]) {
    let Some(bot) = app.state.open.as_ref().map(|o| o.bot.clone()) else {
        return;
    };
    for frame in frames {
        if app.call_pictures.asked.insert(frame.clone()) {
            app.read_now(
                &format!("{KEY}{frame}"),
                "get_step_frame",
                json!({"bot": bot, "frameId": frame}),
            );
        }
    }
}

/// Asks for the frames of every call whose row is open: one pressed open, and a run's only call,
/// which opens with its run.
pub fn ask_open(app: &mut App) {
    let mut frames = Vec::new();
    for (at, shown) in app.shown.iter().enumerate() {
        let Shown::Run { id, parts } = shown else {
            continue;
        };
        let live = app.working() && at + 1 == app.shown.len();
        if !app.runs.get(id).copied().unwrap_or(live) {
            continue;
        }
        let calls = || {
            parts.iter().filter_map(|part| match part {
                Part::Tool(call) => Some(call),
                Part::Thinking { .. } => None,
            })
        };
        let alone = calls().nth(1).is_none();
        for call in calls() {
            if app.calls.get(&call.id).copied().unwrap_or(alone) {
                let new = call.pictures.iter();
                frames.extend(
                    new.filter(|f| !app.call_pictures.asked.contains(*f))
                        .cloned(),
                );
            }
        }
    }
    ask(app, &frames);
}

/// Takes in the frames that have arrived: each is made into a picture once.
pub fn after_lines(app: &mut App) {
    if app.call_pictures.seen != app.state.revision {
        app.call_pictures.seen = app.state.revision;
        ask_open(app);
    }
    let Pictures { asked, came, .. } = &mut app.call_pictures;
    for frame in asked.iter() {
        if came.contains_key(frame) {
            continue;
        }
        let key = format!("{KEY}{frame}");
        if let Some(reply) = app.state.pages.get(&key) {
            came.insert(frame.clone(), picture(reply));
        } else if app.state.pages.error(&key).is_some() {
            came.insert(frame.clone(), None);
        }
    }
}

fn picture(reply: &Value) -> Option<weft::Picture> {
    let bytes = crate::attach::unbase64(reply["data"].as_str()?)?;
    weft::Picture::validate_bytes(&bytes).ok()?;
    Some(weft::Picture::from_bytes(bytes))
}

/// What the opened row of a call with `frames` shows of them.
pub fn shown(app: &App, call: i64, frames: &[String], k: &Tokens) -> Vec<weft::El<App>> {
    frames
        .iter()
        .enumerate()
        .map(|(n, frame)| match app.call_pictures.came.get(frame) {
            Some(Some(picture)) => weft::image::<App>(picture)
                .key(format!("call-{call}:picture-{n}"))
                .label(format!("Picture {} of the result", n + 1))
                .fit(weft::ImageFit::Contain)
                .w_full()
                .h(HEIGHT),
            Some(None) => crate::controls::words(
                "This picture cannot be shown.",
                SIZE_SMALL,
                LEADING_SMALL,
                k.fg_muted,
            ),
            None => crate::controls::words(
                "Loading the picture…",
                SIZE_SMALL,
                LEADING_SMALL,
                k.fg_muted,
            ),
        })
        .collect()
}
