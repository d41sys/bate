//! A conversation with nothing said yet (`.chat.fresh` in `Chat.tsx`): one group in the middle of
//! the page, as wide as a page's column. The bot's face beside a line for the hour, the message
//! box (room for two lines) under it and the starters under the box: a press puts the words of a
//! starter in the box and sends nothing.

use crate::app::{App, COMPOSER, LOG};
use crate::avatars::{Alive, MASCOT_GREETING};
use crate::controls::words;
use crate::icons::{Glyph, sign_icon};
use crate::jobs;
use crate::state::Bot;
use crate::times::{self, Calendar};
use crate::tokens::*;
use crate::view;
use weft::{Align, Cursor, Cx, Edges, El, Justify, Role, col, row, text, wrap_row};

type V = El<App>;

/// What an empty conversation offers under the box: the label, the words a press puts in the
/// box, and the sign.
pub const STARTERS: [(&str, &str, Glyph); 4] = [
    (
        "Brief me",
        "What is on my calendar today, and which unread mail needs an answer?",
        Glyph::Inbox,
    ),
    (
        "Set up a routine",
        "Every weekday at 8, summarise my unread mail.",
        Glyph::CalendarClock,
    ),
    (
        "Read a web page",
        "Read this page and tell me what matters in it: ",
        Glyph::Search,
    ),
    (
        "Explain a file",
        "Explain what this file does: ",
        Glyph::FileText,
    ),
];

/// The key of the starter with this label.
pub fn key(label: &str) -> String {
    let slug: Vec<String> = label.split_whitespace().map(|w| w.to_lowercase()).collect();
    format!("starter-{}", slug.join("-"))
}

/// Nothing is said in the open conversation, and it has been read: the page is the greeting with
/// the box under it. A bot at work is not nothing (its mark is a row of the conversation), unless
/// it waits for a question.
pub fn fresh(app: &App) -> bool {
    app.state.loaded && app.shown.is_empty() && !(app.working() && app.state.questions.is_empty())
}

/// What the conversation's place holds while it is fresh: the bot's face and the line for the
/// hour, at the foot of the room above the box, so that the group of this, the box and the
/// starters is in the middle of the page.
pub fn greeting(app: &App, k: &Tokens, bot: &Bot) -> V {
    // A mascot is shown large. It moves only after the pointer: a window that is only open draws
    // nothing.
    let face = view::mascot_tile(bot, MASCOT_GREETING, k, Alive::LOOKING)
        .unwrap_or_else(|| view::avatar_sized(bot, SIZE_GREETING, SIZE_GREETING / 2.0, k));
    // `.items` reaches past the column by `--space-5` at its start edge only, so the line is that
    // much off the middle of the box.
    col()
        .key(LOG)
        .enter(crate::controls::arrive())
        .grow(1.0)
        .shrink(0.0)
        .justify(Justify::End)
        .child(
            row()
                .key("greeting")
                .gap(SPACE_4)
                .align(Align::Center)
                .justify(Justify::Center)
                .pad_edges(Edges {
                    top: 0.0,
                    right: 0.0,
                    bottom: SPACE_5,
                    left: SPACE_5,
                })
                .child(face)
                .child(
                    text(times::greeting(app.zone.hour(app.now)))
                        .max_lines(1)
                        .font_size(SIZE_GREETING)
                        .line_height(LEADING_GREETING)
                        .letter_spacing(SIZE_GREETING * TRACKING_HEAD)
                        .weight(500)
                        .color(k.fg),
                ),
        )
}

/// `.prompts`: the starters in a row that wraps, in the middle, and what is under them: the
/// room to the page's foot, which is `.chat.fresh`'s padding and the sheet's own.
pub fn foot(app: &App, cx: &Cx, k: &Tokens, lane: f32, bot: &str) -> V {
    // It gives way, and scrolls, where the jobs are more than the window holds.
    col()
        .key("starters-foot")
        .grow(1.0)
        .shrink(1.0)
        .min_h(0.0)
        .scroll_y()
        .pad_edges(Edges {
            top: 0.0,
            right: 0.0,
            bottom: SPACE_6 + SPACE_5,
            left: 0.0,
        })
        .child(view::column_in(lane, prompts(k)))
        .children(
            jobs::view(app, cx, k, Some(bot))
                .map(|jobs| view::column_in(lane, jobs.pad_xy(0.0, SPACE_4))),
        )
}

fn prompts(k: &Tokens) -> V {
    wrap_row()
        .key("starters")
        .shrink(0.0)
        .justify(Justify::Center)
        .gap(SPACE_3)
        .line_gap(SPACE_1)
        .pad_edges(Edges {
            top: SPACE_4,
            right: 0.0,
            bottom: 0.0,
            left: 0.0,
        })
        .children(STARTERS.iter().map(|(label, said, glyph)| {
            row()
                .key(key(label))
                .role(Role::Button)
                .label(*label)
                .h(CONTROL_H)
                .shrink(0.0)
                .pad_xy(SPACE_3, 0.0)
                .gap(SPACE_1)
                .radius(RADIUS_PILL)
                .hover_fill(k.bg_hover)
                .animate(weft::motion::Motion::ease(FAST))
                .cursor(Cursor::Pointer)
                .focusable()
                .focus_ring(k.accent)
                .align(Align::Center)
                .on_press_with(move |app: &mut App, act| {
                    app.type_composer(said);
                    act.focus(COMPOSER);
                    // The box takes the words as typed: the caret is after them.
                    act.set_caret(COMPOSER, said.len());
                })
                .child(sign_icon(*glyph, k.fg_muted))
                .child(words(*label, SIZE_TITLE, LEADING, k.fg_muted).weight(500))
        }))
}
