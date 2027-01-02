//! The messages that were written and not sent, in every conversation but those off the record
//! (`list_drafts`): the pen by a bot's name and the words by a conversation's in the lists, and
//! "Not Sent Yet" on Today. The conversation in front shows neither: its words are in the box.

use crate::addons;
use crate::app::{App, COMPOSER};
use crate::attention;
use crate::controls::{self, Kind, words};
use crate::forms;
use crate::resource::Resource;
use crate::today::whose;
use crate::tokens::*;
use serde::Deserialize;
use serde_json::json;
use std::cmp::Reverse;
use weft::{Edges, El, Role, col, rich, span};

type V = El<App>;

/// Kept on every screen, for the sidebar.
const LISTED: &str = "unsent:list";
/// What is younger may still be on the person's mind: Today does not list it.
const OLD_MS: i64 = 60 * 60 * 1000;
/// How many Today shows.
const SHOWN: usize = 5;
/// How long a discarded draft can be had back, in seconds.
const UNDO_FOR: f32 = 8.0;
/// How much of a draft the service gives, in characters: one as long as this goes on.
const START: usize = 80;

/// An unsent draft: its start, and the conversation it is in.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Unsent {
    bot: String,
    conversation: String,
    title: String,
    draft: String,
    draft_at: i64,
}

#[derive(Debug, Deserialize)]
struct Listed {
    drafts: Vec<Unsent>,
}

#[derive(Debug, Default)]
pub struct Page {
    /// The newest first.
    all: Vec<Unsent>,
    /// How many replies `all` was read from.
    replies: u64,
    /// What was discarded and can still be had back.
    gone: Vec<Gone>,
}

#[derive(Debug)]
struct Gone {
    what: Unsent,
    /// The service said so, and the box of its conversation no longer holds it.
    done: bool,
}

/// Where the outcome of Discard is kept, and with it the words that Undo gives back.
fn discard_key(conversation: &str) -> String {
    format!("unsent:discard:{conversation}")
}

fn undo_key(conversation: &str) -> String {
    format!("unsent:undo:{conversation}")
}

/// Takes in what the service said. Run after every line, before the box reads its draft again.
pub fn follow(app: &mut App) {
    if !app.state.pages.is_watched(LISTED) {
        app.watch(Resource::new(
            LISTED,
            "list_drafts",
            json!({}),
            &[
                "draft_changed",
                "conversations_changed",
                "bots_changed",
                "secrets_changed",
            ],
        ));
    }
    let replies = app.state.pages.replies(LISTED);
    if replies != app.unsent.replies {
        app.unsent.replies = replies;
        if let Some(listed) = app.state.pages.value::<Listed>(LISTED) {
            app.unsent.all = listed.drafts;
        }
    }
    let mut gone = std::mem::take(&mut app.unsent.gone);
    gone.retain_mut(|Gone { what: one, done }| {
        let saves = &app.state.pages.saves;
        let key = discard_key(&one.conversation);
        if saves.busy(&key) {
            return true;
        }
        // Refused, or never answered: the list says what is there.
        if saves.output(&key).is_none() {
            return false;
        }
        let back = saves.output(&undo_key(&one.conversation)).is_some();
        // Once: what is in that box later was written since.
        if !std::mem::replace(done, true) {
            app.drop_draft(&one.bot, &one.conversation);
        }
        // Put back, it stays until the list has it again, so that its row does not blink.
        !(back && (app.unsent.all.iter()).any(|u| u.conversation == one.conversation))
    });
    app.unsent.gone = gone;
}

/// Whether the person has `conversation` in front of them.
fn in_front(app: &App, conversation: &str) -> bool {
    app.screen.of_bot()
        && (app.state.open.as_ref())
            .is_some_and(|o| o.conversation.as_deref() == Some(conversation))
}

/// Whether a message waits unsent with `bot`, in another conversation than the one in front.
pub fn with_bot(app: &App, bot: &str) -> bool {
    (app.unsent.all.iter()).any(|u| u.bot == bot && !in_front(app, &u.conversation))
}

/// The start of a draft on one line.
fn one_line(draft: &str) -> String {
    let mut line = draft.split_whitespace().collect::<Vec<_>>().join(" ");
    if draft.chars().count() >= START {
        line.push('…');
    }
    line
}

/// "Draft:" and the words, at the end of the row of a conversation: not of the one in front, nor
/// while the bot works there, which the row then says.
pub fn words_of(app: &App, k: &Tokens, c: &crate::conversations::Conversation) -> Option<V> {
    let draft = (c.draft.as_deref()).filter(|_| !c.busy && !in_front(app, &c.id))?;
    Some(
        rich([
            span("Draft:").weight(500).color(k.fg),
            span(format!(" {}", one_line(draft))),
        ])
        .max_lines(1)
        .font_size(SIZE_SMALL)
        .line_height(LEADING_SMALL)
        .color(k.fg_muted)
        .max_w(CONTROL_W_SHORT)
        .shrink(0.0),
    )
}

/// "Not Sent Yet": what was written more than an hour ago, the newest first. None when there is
/// nothing.
pub fn section(app: &App, k: &Tokens) -> Option<V> {
    let page = &app.unsent;
    let gone = |u: &Unsent| (page.gone.iter()).any(|g| g.what.conversation == u.conversation);
    let mut rows: Vec<(&Unsent, bool)> = (page.all.iter())
        .filter(|u| app.now - u.draft_at > OLD_MS && !gone(u))
        .map(|u| (u, false))
        .chain(page.gone.iter().map(|g| (&g.what, true)))
        .collect();
    if rows.is_empty() {
        return None;
    }
    rows.sort_by_key(|(u, _)| Reverse(u.draft_at));
    rows.truncate(SHOWN);
    let rows = rows.into_iter().map(|(u, gone)| line(app, k, u, gone));
    let list = col()
        .key("unsent-list")
        .gap(SPACE_4)
        .ease_height(controls::unfold())
        .children(rows);
    Some(forms::section(
        k,
        "today-unsent",
        "Not Sent Yet",
        forms::tile(k, vec![list]),
    ))
}

fn line(app: &App, k: &Tokens, one: &Unsent, gone: bool) -> V {
    let id = &one.conversation;
    let saves = &app.state.pages.saves;
    let title = match one.title.as_str() {
        "" => "Untitled",
        title => title,
    };
    let failure = saves.failure(&if gone { undo_key(id) } else { discard_key(id) });
    let stands = match failure {
        Some(failure) => addons::small_error(k, &failure.message),
        None if gone => addons::small(k, "Discarded").role(Role::Status),
        None => addons::small(
            k,
            &format!("Written {}", attention::ago(one.draft_at, app.now)),
        ),
    };
    let ink = if gone { k.fg_muted } else { k.fg };
    let said = words(one_line(&one.draft), SIZE_UI, LEADING, ink).max_lines(2);
    // Under the bot's name, as the lines of a run are.
    let under = [said, stands].map(|line| {
        line.pad_edges(Edges {
            left: AVATAR + SPACE_2,
            ..Edges::all(0.0)
        })
    });
    let button = |name: &str, shown: &str| {
        controls::action(
            k,
            format!("unsent-{name}-{id}"),
            shown,
            Kind::Fill,
            true,
            true,
        )
        .label(format!("{shown}: {title}"))
    };
    let of = one.clone();
    let buttons = if !gone {
        let (bot, conversation) = (one.bot.clone(), one.conversation.clone());
        vec![
            button("open", "Open").on_press_with(move |app: &mut App, act| {
                app.open_conversation(&bot, &conversation);
                act.focus(COMPOSER);
            }),
            button("discard", "Discard").on_press_with(move |app: &mut App, act| {
                discard(app, act, &of);
            }),
        ]
    } else if failure.is_some_and(|f| f.code == "changed") {
        // There are newer words in its place: nothing is left to undo.
        Vec::new()
    } else {
        vec![
            button("undo", "Undo").on_press_with(move |app: &mut App, act| {
                undo(app, act, &of);
            }),
        ]
    };
    // The buttons are taller than the name by what lies between it and the words under it.
    let head = whose(app, k, &one.bot, title)
        .min_h(CONTROL_H_SMALL)
        .children(buttons);
    col()
        .key(format!("unsent-{id}"))
        .child(head)
        .children(under)
}

fn discard(app: &mut App, act: &mut weft::Act, one: &Unsent) {
    let id = &one.conversation;
    let key = discard_key(id);
    if app.state.pages.saves.busy(&key) {
        return;
    }
    forget(app, id);
    let fields = json!({"bot": one.bot, "conversation": id, "draftAt": one.draft_at});
    app.run(&key, "discard_draft", fields, &[]);
    if app.state.pages.saves.busy(&key) {
        app.unsent.gone.push(Gone {
            what: one.clone(),
            done: false,
        });
        act.focus(format!("unsent-undo-{id}"));
    }
    end_later(act, id);
}

fn undo(app: &mut App, act: &mut weft::Act, one: &Unsent) {
    let id = &one.conversation;
    let saves = &app.state.pages.saves;
    let key = undo_key(id);
    let said = saves.output(&discard_key(id));
    let Some(text) = said.and_then(|said| said["draft"].as_str()) else {
        return;
    };
    if saves.busy(&key) || saves.output(&key).is_some() {
        return;
    }
    let fields = json!({"bot": one.bot, "conversation": id, "text": text, "draftAt": one.draft_at});
    app.run(&key, "restore_draft", fields, &[]);
    // What comes of it is there to be read, and a failure to be tried again.
    end_later(act, id);
}

/// After a while the row goes, with the words that were kept for Undo and what was said there.
fn end_later(act: &mut weft::Act, conversation: &str) {
    let id = conversation.to_owned();
    act.after(format!("unsent/{id}"), UNDO_FOR, move |app: &mut App, _| {
        forget(app, &id);
    });
}

fn forget(app: &mut App, conversation: &str) {
    app.unsent
        .gone
        .retain(|g| g.what.conversation != conversation);
    for key in [discard_key(conversation), undo_key(conversation)] {
        app.state.pages.saves.forget_output(&key);
        app.state.pages.saves.clear(&key);
    }
}
