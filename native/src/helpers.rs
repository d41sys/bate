//! The helpers a turn has at work (sub-agents: `agent`, and the workers of `fan_out`), a line
//! each: what it was given, what it is doing now, and the button that stops it alone. The strip
//! over the message box and the cards of Today draw the same lines.

use crate::app::App;
use crate::attention::{AttentionItem, Helper};
use crate::call_words;
use crate::controls::{self, Tip};
use crate::icons::Glyph;
use crate::resource::{Failure, LOST};
use crate::steady;
use crate::tokens::*;
use weft::{Align, Color, Cx, Edges, El, Role, col, el, row};

type V = El<App>;

/// Where the answer to stopping `agent` of `bot` is kept.
pub(crate) fn stop_key(bot: &str, agent: &str) -> String {
    format!("helper-stop:{bot}:{agent}")
}

/// The mark of something under way, in `ink`; lit by turns with its neighbours' while it works.
pub fn mark(cx: &Cx, key: String, ink: Color, turn: Option<u64>) -> V {
    let mark = el()
        .key(key)
        .size(SPACE_2, SPACE_2)
        .shrink(0.0)
        .radius(SPACE_1)
        .fill(ink);
    match turn {
        Some(turn) => controls::beat(cx, mark, turn),
        None => mark,
    }
}

/// Why the person's stop of `helper` failed. A name can come again: what is kept of an earlier
/// helper by it is not this one's.
fn not_stopped(app: &App, item: &AttentionItem, helper: &Helper) -> Option<String> {
    let saves = &app.state.pages.saves;
    (helper.stopping)
        .then(|| saves.failure(&stop_key(&item.bot, &helper.agent)))?
        .map(stop_failed)
}

/// Why a stop did not go. One whose answer was lost may have gone.
pub(crate) fn stop_failed(failure: &Failure) -> String {
    match failure.code.as_str() {
        LOST => failure.message.clone(),
        _ => format!("Not stopped: {}", failure.message),
    }
}

/// What a helper's line says after its task, and in which colour.
fn says(app: &App, item: &AttentionItem, helper: &Helper, k: &Tokens) -> (String, Color) {
    if let Some(why) = not_stopped(app, item, helper) {
        (why, k.danger)
    } else if helper.stopping {
        ("Stopping\u{2026}".to_owned(), k.fg_muted)
    } else if item.asks(&helper.agent) {
        ("Waiting for you".to_owned(), k.warn)
    } else {
        let doing = helper.step.as_ref().map(|step| {
            let newest = (call_words::now(step), 0);
            app.names.at(&steady::line(item, helper), newest).0
        });
        (
            doing.unwrap_or_else(|| "Thinking\u{2026}".to_owned()),
            k.fg_muted,
        )
    }
}

/// The lines, [`SPACE_1`] apart, of the helpers `item` has at work, in the order they began; one
/// that another started is set in. `place` tells the lines of two places on one page apart.
pub fn lines(app: &App, cx: &Cx, item: &AttentionItem, place: &str, k: &Tokens) -> V {
    let line = |(at, helper): (usize, &Helper)| {
        let key = |part: &str| format!("{place}-helper{part}-{}", helper.agent);
        let (says, ink) = says(app, item, helper, k);
        let task = call_words::shut(helper.task.lines().next().unwrap_or_default());
        let waits = item.asks(&helper.agent);
        let stopping = helper.stopping && not_stopped(app, item, helper).is_none();
        let (bot, conversation) = (item.bot.clone(), item.conversation.clone());
        let agent = helper.agent.clone();
        let stop = controls::icon(
            k,
            key("-stop"),
            &format!("Stop helper: {task}"),
            Glyph::Stop,
            true,
            stopping,
        )
        .tip("Stop this helper. The bot goes on without it.")
        .on_press(move |app: &mut App| app.stop_helper(&bot, &conversation, &agent));
        row()
            .key(key(""))
            .role(Role::Group)
            .label(format!("{task}: {says}"))
            .enter(controls::arrive())
            .exit(controls::arrive())
            .shrink(0.0)
            .min_h(CONTROL_H_SMALL)
            .gap(SPACE_2)
            .align(Align::Center)
            // Set in within its own half, so that what each is doing starts on one edge.
            .child(
                col().w(0.0).grow(1.0).child(
                    row()
                        .gap(SPACE_2)
                        .align(Align::Center)
                        .pad_edges(Edges {
                            top: 0.0,
                            right: 0.0,
                            bottom: 0.0,
                            left: SPACE_4 * item.depth(helper) as f32,
                        })
                        .child(mark(
                            cx,
                            key("-mark"),
                            if stopping { k.fg_muted } else { k.lit },
                            (!waits && !stopping).then_some(at as u64),
                        ))
                        .child(
                            controls::words(&task, SIZE_UI, LEADING, k.fg)
                                .max_lines(1)
                                .w(0.0)
                                .grow(1.0)
                                .tip(call_words::shut(&helper.task)),
                        ),
                ),
            )
            .child(
                controls::words(says, SIZE_SMALL, LEADING, ink)
                    .key(key("-says"))
                    .max_lines(1)
                    .w(0.0)
                    .grow(1.0),
            )
            .child(stop)
    };
    col()
        .shrink(0.0)
        .gap(SPACE_1)
        .children(item.agents.iter().enumerate().map(line))
}
