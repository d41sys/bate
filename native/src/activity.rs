//! What the bots are doing, for Today: the conversations that work, that ended since the person
//! last looked and that failed, a line each, and every Brief card there was (`list_briefs`).

use crate::app::{App, COMPOSER};
use crate::attention::{self, AttentionItem, Section};
use crate::brief;
use crate::call_words;
use crate::forms;
use crate::helpers;
use crate::resource::Resource;
use crate::steady;
use crate::tokens::*;
use crate::view::avatar;
use proto::brief::BriefCard;
use serde::Deserialize;
use serde_json::json;
use weft::motion::Motion;
use weft::{Align, Cursor, Cx, Edges, El, Role, col, row, text};

type V = El<App>;

/// What the keys of the past briefs start with.
pub const BRIEFS: &str = "today:briefs:";

/// Resource key holding `list_briefs` for one bot.
pub fn briefs_key(bot: &str) -> String {
    format!("{BRIEFS}{bot}")
}

#[derive(Deserialize)]
struct BriefsListed {
    #[serde(default)]
    briefs: Vec<BriefCard>,
}

/// The past briefs of every bot are asked for, and again when there is another bot
/// (`today::after_lines`).
pub fn watch_briefs(app: &mut App) {
    let bots: Vec<String> = app.state.bots.iter().map(|b| b.id.clone()).collect();
    if app.today.briefs_of.as_ref() == Some(&bots) {
        return;
    }
    app.state.unwatch(BRIEFS);
    for id in &bots {
        app.watch(Resource::new(
            briefs_key(id),
            "list_briefs",
            json!({"bot": id}),
            &["brief_changed"],
        ));
    }
    app.today.briefs_of = Some(bots);
}

/// Collects and sorts all loaded briefs across bots, newest first.
pub fn all_briefs(app: &App) -> (Vec<BriefCard>, bool, Option<String>) {
    let mut cards = Vec::new();
    let mut loading = false;
    let mut error = None;
    for bot in &app.state.bots {
        let key = briefs_key(&bot.id);
        match app.state.pages.value::<BriefsListed>(&key) {
            Some(listed) => cards.extend(listed.briefs),
            None => match app.state.pages.error(&key) {
                Some(why) => {
                    error.get_or_insert_with(|| why.to_owned());
                }
                None => loading = true,
            },
        }
    }
    cards.sort_by(|a, b| b.at_ms.cmp(&a.at_ms).then_with(|| a.id.cmp(&b.id)));
    (cards, loading, error)
}

/// The groups of what does not wait for the person, each a card of lines; none for an empty one.
pub fn groups(cx: &Cx, app: &App, k: &Tokens) -> Vec<V> {
    let items = app.state.attention.as_deref().unwrap_or_default();
    (attention::grouped(items).into_iter())
        .filter(|(section, ..)| *section != Section::Needs)
        .map(|(section, title, members)| {
            let lines = (members.into_iter()).map(|item| line(cx, app, item, section, k));
            let id = match section {
                Section::Needs => "today-needs",
                Section::Working => "today-working",
                Section::Done => "today-done",
                Section::Failed => "today-failed",
            };
            let card = col()
                .pad(SPACE_2)
                .radius(RADIUS_L)
                .fill(k.bg_card)
                .children(lines);
            forms::section(k, id, title, card)
        })
        .collect()
}

/// Every Brief card there was, the newest first.
pub fn past_briefs(cx: &Cx, app: &App, k: &Tokens) -> V {
    let (cards, loading, error) = all_briefs(app);
    let mut list = col().gap(SPACE_3);
    if let Some(why) = &error {
        list = list.child(forms::error(k, why));
    } else if cards.is_empty() && loading {
        list = list.child(forms::note(k, "Loading briefs…"));
    } else if cards.is_empty() {
        list = list.child(crate::controls::empty(
            k,
            "briefs-empty",
            crate::dots::Dotted::Note,
            "No briefs yet. Briefs emitted by bots and routines appear here.",
        ));
    }
    list.children(
        (cards.iter()).map(|card| brief::card(cx, app, k, "past-brief", card, None, true)),
    )
}

/// The change that stops the turn of a conversation, from here: this and its id.
const STOP_SAVE: &str = "today:stop:";

/// A turn that ended is not one that could not be stopped (`today::after_lines`).
pub fn forget_stops(app: &mut App) {
    let Some(items) = &app.state.attention else {
        return;
    };
    (app.state.pages.saves).clear_others(STOP_SAVE, |conversation| {
        (items.iter()).any(|i| i.busy && i.conversation == conversation)
    });
}

/// The button that opens the conversation, Stop while it works, and its helpers.
fn line(cx: &Cx, app: &App, item: &AttentionItem, section: Section, k: &Tokens) -> V {
    let Some(bot) = app.state.bots.iter().find(|b| b.id == item.bot) else {
        return col().shrink(0.0);
    };
    let (bot_id, conversation) = (item.bot.clone(), item.conversation.clone());
    let title_row = row()
        .gap(SPACE_2)
        .align(Align::Center)
        .child(
            text(&bot.name)
                .max_lines(1)
                .font_size(SIZE_UI)
                .weight(500)
                .line_height(LEADING)
                .color(k.fg),
        )
        .child(
            text(if item.title.is_empty() {
                "Untitled"
            } else {
                &item.title
            })
            .max_lines(1)
            .font_size(SIZE_UI)
            .line_height(LEADING)
            .color(k.fg_muted)
            .w(0.0)
            .grow(1.0),
        );
    let mut said = Vec::new();
    if !item.asked_by.is_empty() {
        said.push(
            text(format!("Working for {}", item.asked_by.join(", ")))
                .max_lines(1)
                .font_size(SIZE_SMALL)
                .line_height(LEADING)
                .color(k.fg_muted),
        );
    }
    said.push(
        text(attention::said(item, |step| {
            let newest = (call_words::now(step), 0);
            app.names.at(&steady::card(item), newest).0
        }))
        .max_lines(2)
        .font_size(SIZE_UI)
        .line_height(LEADING)
        .color(k.fg),
    );
    let label = forms::named(title_row, said).w(0.0).grow(1.0);
    let open = row()
        .key(format!("open-{}", item.conversation))
        .role(Role::Button)
        .label(format!("{}, {}", bot.name, item.title))
        .pad_xy(SPACE_2, SPACE_2)
        .gap(SPACE_2)
        .radius(RADIUS_S)
        .hover_fill(k.bg_hover)
        .animate(Motion::ease(FAST))
        .cursor(Cursor::Pointer)
        .focusable()
        .focus_ring(k.accent)
        .align(Align::Start)
        .on_press_with(move |app: &mut App, act| {
            app.open_conversation(&bot_id, &conversation);
            act.focus(COMPOSER);
        })
        .child(avatar(bot, AVATAR, k))
        .child(label)
        .child(
            text(attention::ago(item.at_ms, app.now))
                .font_size(SIZE_SMALL)
                .line_height(LEADING)
                .color(k.fg_muted)
                .shrink(0.0),
        );
    let bot_id = item.bot.clone();
    let save = format!("{STOP_SAVE}{}", item.conversation);
    let not_stopped =
        (app.state.pages.saves.failure(&save)).filter(|_| section == Section::Working);
    let stop = (section == Section::Working).then(|| {
        let stopping = app.state.pages.saves.busy(&save);
        // Its words are on the line of the bot's name, and it is as far from the card's end.
        let room = Edges {
            top: SPACE_1,
            right: SPACE_1,
            bottom: SPACE_1,
            left: 0.0,
        };
        col().pad_edges(room).shrink(0.0).child(
            forms::action(
                k,
                format!("today-stop-{}", item.conversation),
                "Stop",
                forms::Kind::Danger,
                true,
                !stopping,
            )
            .label(format!("Stop {}", bot.name))
            .on_press(move |app: &mut App| {
                app.run(&save, "abort", json!({"bot": bot_id}), &[]);
            }),
        )
    });
    let open = row()
        .gap(SPACE_1)
        .align(Align::Start)
        .shrink(0.0)
        .child(open.w(0.0).grow(1.0))
        .children(stop);
    let mut card = col()
        .key(format!("card-{}", item.conversation))
        .shrink(0.0)
        .child(open);
    if let Some(failure) = not_stopped {
        // Under the bot's name, where the helpers' own lines start.
        card = card.child(
            col()
                .shrink(0.0)
                .pad_edges(Edges {
                    top: SPACE_0,
                    right: SPACE_2,
                    bottom: SPACE_2,
                    left: SPACE_2 + AVATAR + SPACE_2,
                })
                .child(crate::addons::small_error(
                    k,
                    &helpers::stop_failed(failure),
                )),
        );
    }
    if item.busy && !item.agents.is_empty() {
        card = card.child(
            col()
                .key(format!("helpers-{}", item.conversation))
                .shrink(0.0)
                // From the edge of the names to the edge of the buttons.
                .pad_edges(Edges {
                    top: SPACE_0,
                    right: SPACE_1,
                    bottom: SPACE_1,
                    left: SPACE_2 + AVATAR + SPACE_2,
                })
                .child(helpers::lines(app, cx, item, &item.conversation, k)),
        );
    }
    card
}
