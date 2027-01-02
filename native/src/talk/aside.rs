//! Ask aside: one question about the conversation, answered while the bot goes on with its work.
//! The card is over the message box; the question and its answer are kept nowhere, so they are
//! gone when it is closed or another conversation is opened.

use crate::app::{App, COMPOSER, Screen};
use crate::controls;
use crate::forms::{self, Kind};
use crate::icons::Glyph;
use crate::state::Bot;
use crate::tokens::*;
use serde::Deserialize;
use serde_json::json;
use weft::{Act, Align, Cx, El, Role, col, row};

type V = El<App>;

/// The key of the card.
pub const CARD: &str = "aside";
/// The key of the box for the question.
pub const INPUT: &str = "aside-text";
/// The key of Ask, and of Stop in its place while the answer is on its way.
pub const ASK: &str = "aside-ask";
/// What the answer is kept under; the request that stops it has the same beginning.
const KEY: &str = "chat:aside";
const STOP: &str = "chat:aside-stop";
/// The most of the window's height an answer takes before it scrolls.
const TALL: f32 = 0.4;
/// The corner of the field with the card's room round it.
const CORNER: f32 = RADIUS_M + SPACE_3;

#[derive(Debug, Default)]
pub struct Aside {
    open: bool,
    asked: Option<Asked>,
    /// Why the last question was not answered; the question is in the box again.
    failed: Option<String>,
}

#[derive(Debug)]
struct Asked {
    question: String,
    bot: String,
    /// The id of the `ask_aside`, which its stop names.
    request: u64,
}

#[derive(Deserialize)]
struct Answer {
    text: String,
}

/// Why `bot` cannot be asked aside, whatever the conversation.
pub fn refused_by(bot: &Bot) -> Option<&'static str> {
    if bot.agent.as_ref().is_some_and(|a| !a.is_empty()) {
        Some("only with Bate's own engine")
    } else if bot.paused {
        Some("the bot is paused")
    } else {
        None
    }
}

/// Why the open conversation cannot be asked aside, for the line that offers it.
pub fn refused(app: &App) -> Option<&'static str> {
    let fresh = app.shown.is_empty().then_some("nothing is said yet");
    refused_by(app.bot()?).or(fresh)
}

/// The card opens over the message box, with the focus in it. False when nothing can be asked.
pub fn open_aside(app: &mut App, act: &mut Act) -> bool {
    if app.bot().is_none() || refused(app).is_some() {
        return false;
    }
    if app.screen.of_bot() {
        crate::panel::make_way(app);
    } else {
        app.go(Screen::Chat);
    }
    app.talk.aside.open = true;
    act.focus(INPUT);
    true
}

fn answer(app: &App) -> Option<String> {
    app.talk.aside.asked.as_ref()?;
    Some(app.state.pages.value::<Answer>(KEY)?.text)
}

fn ask(app: &mut App) {
    let question = app.forms.value(INPUT, "").trim().to_owned();
    let waits = app.talk.aside.asked.is_some() && answer(app).is_none();
    let Some(open) = app
        .state
        .open
        .clone()
        .filter(|_| !question.is_empty() && !waits)
    else {
        return;
    };
    let mut fields = json!({"bot": open.bot, "text": question});
    if let Some(conversation) = open.conversation {
        fields["conversation"] = json!(conversation);
    }
    app.state.unwatch(KEY);
    let lines = app.state.read_now(KEY, "ask_aside", fields);
    if lines.is_empty() {
        return;
    }
    let request = app.state.last_request();
    app.send_all(lines);
    app.forms.forget(INPUT);
    app.talk.aside.failed = None;
    app.talk.aside.asked = Some(Asked {
        question,
        bot: open.bot,
        request,
    });
}

/// The answer is not wanted any more: it is stopped where it is made, and the question is in the
/// box again.
fn stop(app: &mut App) {
    if answer(app).is_some() {
        return;
    }
    let Some(asked) = app.talk.aside.asked.take() else {
        return;
    };
    app.state.unwatch(KEY);
    let fields = json!({"bot": asked.bot, "request": asked.request});
    app.run(STOP, "stop_aside", fields, &[]);
    app.forms.set(INPUT, &asked.question);
}

fn close(app: &mut App, act: &mut Act) {
    forget(app);
    act.focus(COMPOSER);
}

/// The card goes, with what was asked and answered.
pub(super) fn forget(app: &mut App) {
    stop(app);
    app.state.unwatch(KEY);
    app.forms.forget(INPUT);
    app.talk.aside = Aside::default();
}

/// A question that was refused, or whose answer the connection took with it, goes back into the
/// box, with the reason.
pub(super) fn took_in(app: &mut App) {
    if app.talk.aside.asked.is_none() || answer(app).is_some() {
        return;
    }
    let pages = &app.state.pages;
    let why = match pages.error(KEY).filter(|_| !pages.lost(KEY)) {
        Some(why) => why.to_owned(),
        None if app.state.pages.awaits(KEY) => return,
        None => "The connection to the service was lost before the answer came.".to_owned(),
    };
    app.state.unwatch(KEY);
    if let Some(asked) = app.talk.aside.asked.take()
        && app.forms.value(INPUT, "").is_empty()
    {
        app.forms.set(INPUT, &asked.question);
    }
    app.talk.aside.failed = Some(why);
}

pub fn card(app: &App, cx: &Cx, k: &Tokens) -> Option<V> {
    let aside = &app.talk.aside;
    if !aside.open {
        return None;
    }
    let answer = answer(app);
    let waits = aside.asked.is_some() && answer.is_none();
    let small = |words| controls::words(words, SIZE_SMALL, LEADING_SMALL, k.fg_muted);
    let head = row()
        .gap(SPACE_1)
        .align(Align::Start)
        .shrink(0.0)
        .child(
            forms::named(
                controls::words("Ask aside", SIZE_UI, LEADING, k.fg).weight(WEIGHT_STRONG),
                vec![small(
                    "Answered from this conversation, without stopping the bot. Not kept.",
                )],
            )
            .grow(1.0)
            .min_w(0.0),
        )
        .children(answer.clone().map(|words| {
            controls::icon(
                k,
                "aside-copy",
                "Copy the answer",
                Glyph::Copy,
                false,
                false,
            )
            .on_press_with(move |_: &mut App, act| act.copy(words.clone()))
        }))
        .child(controls::close(k, "aside-close", "Close").on_press_with(close));
    let said = aside.asked.as_ref().map(|asked| {
        let mut said = col()
            .key(format!("aside-{}", asked.request))
            .shrink(0.0)
            .gap(SPACE_2)
            .child(
                controls::words(&asked.question, SIZE_UI, LEADING, k.fg)
                    .weight(WEIGHT_STRONG)
                    .max_lines(4),
            );
        if waits {
            said = said.child(crate::view::working(cx, k, "Answering…"));
        }
        if let Some(words) = &answer {
            // An id of its own among the replies whose text is kept drawn.
            let id = i64::MIN + asked.request as i64;
            said = said.child(
                col()
                    .key("aside-answer")
                    .role(Role::Status)
                    .max_h(cx.size().1 * TALL)
                    .scroll_y()
                    .selectable()
                    .child(crate::view::reply(app, cx, id, words).shrink(0.0)),
            );
        }
        said
    });
    let hint = if answer.is_some() {
        "Ask something else"
    } else {
        "Ask about this conversation"
    };
    let typed = !app.forms.value(INPUT, "").trim().is_empty();
    let button = if waits {
        controls::action(k, ASK, "Stop", Kind::Fill, false, true).on_press_with(
            |app: &mut App, act| {
                stop(app);
                act.focus(INPUT);
            },
        )
    } else {
        controls::action(k, ASK, "Ask", Kind::Fill, false, typed).on_press_with(
            |app: &mut App, act| {
                ask(app);
                act.focus(INPUT);
            },
        )
    };
    let field = forms::field(app, k, INPUT, "Question", "")
        .placeholder(hint)
        .on_submit(|app: &mut App, _| ask(app))
        .build(cx);
    Some(
        col()
            .key(CARD)
            .role(Role::Group)
            .label("Ask aside")
            .shrink(0.0)
            .pad(SPACE_3)
            .gap(PART_GAP)
            .radius(CORNER)
            .fill(k.bg_card)
            .on_key_with(|app: &mut App, act, ev| {
                let shuts = ev.key == "Escape";
                if shuts {
                    close(app, act);
                }
                shuts
            })
            .child(head)
            .children(said)
            .children(aside.failed.as_deref().map(|why| forms::error(k, why)))
            .child(
                // Keyed, so that the box keeps the focus as the answer comes in over it.
                row()
                    .key("aside-line")
                    .shrink(0.0)
                    .gap(SPACE_2)
                    .align(Align::Center)
                    .child(col().grow(1.0).min_w(0.0).child(field))
                    .child(button),
            ),
    )
}
