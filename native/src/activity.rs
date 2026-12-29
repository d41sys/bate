//! The Activity screen: a card for each conversation that is not idle, in groups (`Attention.tsx`,
//! `.attention`), plus a Briefs History tab (`list_briefs`) to inspect past briefs and act on
//! pending brief actions. A question on a card is the approval card, answered where it stands.

use crate::app::{App, COMPOSER, Screen};
use crate::ask;
use crate::attention::{self, AttentionItem, Section};
use crate::brief;
use crate::controls;
use crate::forms::{self};
use crate::helpers;
use crate::resource::Resource;
use crate::tokens::*;
use crate::view::avatar;
use proto::brief::BriefCard;
use proto::risk::RiskCategory;
use serde::Deserialize;
use serde_json::json;
use weft::motion::Motion;
use weft::{Align, Cursor, Cx, Edges, El, Role, col, row, text};

type V = El<App>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Live,
    Briefs,
}

#[derive(Debug, Default)]
pub struct Page {
    pub tab: Tab,
    watched_bots: Vec<String>,
}

/// Resource key holding `list_briefs` for one bot.
pub fn briefs_key(bot: &str) -> String {
    format!("activity:briefs:{bot}")
}

#[derive(Deserialize)]
struct BriefsListed {
    #[serde(default)]
    briefs: Vec<BriefCard>,
}

/// Enters Activity on the default Live tab.
pub fn enter(app: &mut App) -> Vec<String> {
    app.activity = Page::default();
    Vec::new()
}

/// Switches between the Live Activity feed and Briefs History (`list_briefs`).
pub fn show(app: &mut App, tab: Tab) {
    if app.activity.tab == tab {
        return;
    }
    app.activity.tab = tab;
    if tab == Tab::Briefs {
        watch_briefs(app);
    } else {
        app.state.unwatch("activity:briefs:");
        app.activity.watched_bots.clear();
    }
}

fn watch_briefs(app: &mut App) {
    let bots: Vec<String> = app.state.bots.iter().map(|b| b.id.clone()).collect();
    for id in &bots {
        app.watch(Resource::new(
            briefs_key(id),
            "list_briefs",
            json!({"bot": id}),
            &["brief_changed"],
        ));
    }
    app.activity.watched_bots = bots;
}

/// Keeps `list_briefs` watches in sync when the bot list changes while Briefs History is open.
pub fn after_lines(app: &mut App) {
    if app.screen != Screen::Activity || app.activity.tab != Tab::Briefs {
        return;
    }
    let bots: Vec<String> = app.state.bots.iter().map(|b| b.id.clone()).collect();
    if app.activity.watched_bots != bots {
        app.state.unwatch("activity:briefs:");
        watch_briefs(app);
    }
}

/// Trailing header buttons switching between Live Activity and Briefs History.
pub fn header_tabs(app: &App, k: &Tokens) -> Vec<V> {
    let live = app.activity.tab == Tab::Live;
    vec![crate::controls::segments(
        k,
        weft_kit::Segmented::new("activity-tab", "Activity view", ["Live", "Briefs"])
            .selected(Some(usize::from(!live)))
            .on_select(|app: &mut App, _, at| {
                show(app, if at == 0 { Tab::Live } else { Tab::Briefs })
            }),
    )]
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

/// The screen's body, under the header: live activity groups or Briefs History.
pub fn body(cx: &Cx, app: &App, k: &Tokens) -> V {
    if app.activity.tab == Tab::Briefs {
        return briefs_body(cx, app, k);
    }
    let mut groups = col().gap(SPACE_0).shrink(0.0).pad_xy(SPACE_5, 0.0);
    match app.state.attention.as_deref() {
        None => return quiet("Loading…", k),
        Some(items) if attention::grouped(items).is_empty() => {
            return controls::empty(
                k,
                "activity-empty",
                weft::Builtin::Check,
                "Nothing needs you, and no bot is working.",
            )
            .child(
                controls::action(
                    k,
                    "activity-to-chat",
                    "Back to the chat",
                    controls::Kind::Fill,
                    false,
                    true,
                )
                .on_press(|app: &mut App| app.go(crate::app::Screen::Chat)),
            );
        }
        Some(items) => {
            for (section, title, members) in attention::grouped(items) {
                // A question is a card of its own; the rest are lines of one card.
                let mut cards = col().shrink(0.0);
                cards = if section == Section::Needs {
                    cards.gap(SPACE_2)
                } else {
                    cards.pad(SPACE_2).radius(RADIUS_L).fill(k.bg_card)
                };
                for item in members {
                    cards = cards.child(card(cx, app, item, section, k));
                }
                groups = groups.child(
                    col()
                        .key(format!("group-{title}"))
                        .role(Role::Group)
                        .label(title)
                        .shrink(0.0)
                        .child(col().h(SPACE_5).shrink(0.0))
                        .child(crate::forms::heading(k, title))
                        .child(col().h(SPACE_1).shrink(0.0))
                        .child(cards),
                );
            }
        }
    }
    col()
        .key("activity")
        .grow(1.0)
        .h(0.0)
        .scroll_y()
        .enter(crate::controls::arrive())
        .align(Align::Center)
        .child(groups.w_full().max_w(THREAD_W + 2.0 * SPACE_5))
}

fn quiet(words: &str, k: &Tokens) -> V {
    col().pad_xy(SPACE_5, SPACE_2).shrink(0.0).child(
        text(words)
            .font_size(SIZE_UI)
            .line_height(LEADING)
            .color(k.fg_muted),
    )
}

fn briefs_body(cx: &Cx, app: &App, k: &Tokens) -> V {
    let (cards, loading, error) = all_briefs(app);
    let mut list = col()
        .key("activity-briefs-list")
        .gap(SPACE_3)
        .shrink(0.0)
        .pad_xy(SPACE_5, SPACE_3);
    if let Some(why) = error {
        list = list.child(forms::error(k, &why));
    }
    if cards.is_empty() {
        let msg = if loading {
            "Loading briefs…"
        } else {
            "No briefs yet. Briefs emitted by bots and routines appear here."
        };
        return quiet(msg, k);
    }
    for card in cards {
        list = list.child(brief::card(cx, app, k, "activity-brief", &card, None, true));
    }
    col()
        .key("activity-briefs")
        .grow(1.0)
        .h(0.0)
        .scroll_y()
        .enter(crate::controls::arrive())
        .align(Align::Center)
        .child(list.w_full().max_w(THREAD_W + 2.0 * SPACE_5))
}

/// `.attention > li`: the button that opens the conversation, and the questions it has.
fn card(cx: &Cx, app: &App, item: &AttentionItem, section: Section, k: &Tokens) -> V {
    let Some(bot) = app.state.bots.iter().find(|b| b.id == item.bot) else {
        return col().shrink(0.0);
    };
    let needs = section == Section::Needs;
    let risk = needs.then(|| attention::risk_category(item)).flatten();
    let (bot_id, conversation) = (item.bot.clone(), item.conversation.clone());
    let mut title_row = row().gap(SPACE_2).align(Align::Center).child(
        text(&bot.name)
            .max_lines(1)
            .font_size(SIZE_UI)
            .line_height(LEADING)
            .color(k.fg),
    );
    if let Some(category) = risk {
        let tone = match category {
            RiskCategory::Payment | RiskCategory::Delete => weft_kit::Tone::Danger,
            RiskCategory::ExternalSend | RiskCategory::SensitiveSubmit => weft_kit::Tone::Warning,
        };
        title_row = title_row.child(
            controls::tag(k, category.label(), tone)
                .key(format!("activity-risk-{}", item.conversation)),
        );
    }
    title_row = title_row.child(
        text(if item.title.is_empty() {
            "Untitled"
        } else {
            &item.title
        })
        .max_lines(1)
        .font_size(SIZE_SMALL)
        .line_height(LEADING)
        .color(k.fg_muted)
        .w(0.0)
        .grow(1.0),
    );
    let mut label = col().gap(SPACE_0).w(0.0).grow(1.0).child(title_row);
    if !item.asked_by.is_empty() {
        label = label.child(
            text(format!("Working for {}", item.asked_by.join(", ")))
                .max_lines(1)
                .font_size(SIZE_SMALL)
                .line_height(LEADING)
                .color(k.fg_muted),
        );
    }
    if !needs {
        label = label.child(
            text(attention::said(item))
                .max_lines(2)
                .font_size(SIZE_UI)
                .line_height(LEADING)
                .color(k.fg),
        );
    }
    let open = row()
        .key(format!("open-{}", item.conversation))
        .role(Role::Button)
        .label(format!("{}, {}", bot.name, item.title))
        .pad_xy(SPACE_2, SPACE_2)
        .gap(SPACE_2)
        .radius(RADIUS_S)
        .hover_fill(if needs {
            k.fg.with_alpha(0.08)
        } else {
            k.bg_hover
        })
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
    let stop_key = format!("activity-stop-{}", item.conversation);
    let stop = (section == Section::Working).then(|| {
        let stopping = app.state.pages.saves.busy(&stop_key);
        // Its words are on the line of the bot's name.
        col().pad_xy(0.0, SPACE_1).shrink(0.0).child(
            forms::action(
                k,
                stop_key.clone(),
                "Stop",
                forms::Kind::Danger,
                true,
                !stopping,
            )
            .label(format!("Stop {}", bot.name))
            .on_press(move |app: &mut App| {
                app.run(&stop_key, "abort", json!({"bot": bot_id}), &[]);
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
        .shrink(0.0);
    // What waits for the person is a tile; the rest are rows of the page.
    if needs {
        card = card
            .pad_edges(Edges {
                top: SPACE_2,
                right: SPACE_2,
                // Under the answers there is as much room as beside them.
                bottom: if item.questions.is_empty() || !item.agents.is_empty() {
                    SPACE_2
                } else {
                    SPACE_4
                },
                left: SPACE_2,
            })
            .radius(RADIUS_L)
            // It has the wash of what is at stake.
            .fill(ask::wash(risk, k));
    }
    card = card.child(open);
    for q in &item.questions {
        card = card.child(ask::card(
            cx,
            app,
            q,
            Some((item.bot.clone(), item.conversation.clone())),
            false,
            true,
            k,
        ));
    }
    if item.busy && !item.agents.is_empty() {
        card = card.child(
            col()
                .key(format!("helpers-{}", item.conversation))
                .shrink(0.0)
                // From the edge of the names to the edge of the buttons.
                .pad_edges(Edges {
                    top: if needs { SPACE_3 } else { SPACE_0 },
                    right: 0.0,
                    bottom: 0.0,
                    left: SPACE_2 + AVATAR + SPACE_2,
                })
                .child(helpers::lines(app, cx, item, &item.conversation, k)),
        );
    }
    card
}
