//! The Activity screen: a card for each conversation that is not idle, in groups (`Attention.tsx`,
//! `.attention`), plus a Briefs History tab (`list_briefs`) to inspect past briefs and act on
//! pending brief actions. A question on a card is the approval card, answered where it stands.

use crate::app::{App, COMPOSER, Screen};
use crate::ask;
use crate::attention::{self, AttentionItem, Section};
use crate::controls;
use crate::forms::{self, Kind};
use crate::icons::{Glyph, sign};
use crate::resource::Resource;
use crate::times;
use crate::tokens::*;
use crate::view::avatar;
use proto::brief::{ActionStatus, BriefCard, Risk};
use proto::risk::RiskCategory;
use serde::Deserialize;
use serde_json::json;
use weft::motion::Motion;
use weft::{Align, ColorExt, Cursor, El, Role, Shadow, col, row, text};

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
    vec![
        forms::action(
            k,
            "activity-tab-live",
            "Live",
            if live { Kind::Primary } else { Kind::Fill },
            true,
            true,
        )
        .on_press(|app: &mut App| show(app, Tab::Live)),
        forms::action(
            k,
            "activity-tab-briefs",
            "Briefs",
            if !live { Kind::Primary } else { Kind::Fill },
            true,
            true,
        )
        .on_press(|app: &mut App| show(app, Tab::Briefs)),
    ]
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
pub fn body(app: &App, k: &Tokens) -> V {
    if app.activity.tab == Tab::Briefs {
        return briefs_body(app, k);
    }
    let mut groups = col().gap(SPACE_0).shrink(0.0).pad_xy(SPACE_5, 0.0);
    match app.state.attention.as_deref() {
        None => return quiet("Loading…", k),
        Some(items) if attention::grouped(items).is_empty() => {
            return quiet("Nothing needs you, and no bot is working.", k);
        }
        Some(items) => {
            for (section, title, members) in attention::grouped(items) {
                let mut cards = col().gap(SPACE_2).shrink(0.0);
                for item in members {
                    cards = cards.child(card(app, item, section, k));
                }
                groups = groups.child(
                    col()
                        .key(format!("group-{title}"))
                        .role(Role::Group)
                        .label(title)
                        .shrink(0.0)
                        .child(col().h(SPACE_5).shrink(0.0))
                        .child(
                            text(title)
                                .role(Role::Heading)
                                .font_size(SIZE_UI)
                                .line_height(LEADING)
                                .weight(500)
                                .color(k.fg_muted),
                        )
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

fn briefs_body(app: &App, k: &Tokens) -> V {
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
        list = list.child(brief_history_card(app, &card, k));
    }
    col()
        .key("activity-briefs")
        .grow(1.0)
        .h(0.0)
        .scroll_y()
        .align(Align::Center)
        .child(list.w_full().max_w(THREAD_W + 2.0 * SPACE_5))
}

/// What became of a Brief action, in the person's words.
pub(crate) fn brief_status(status: ActionStatus) -> &'static str {
    match status {
        ActionStatus::Pending => "Waiting for you",
        ActionStatus::Executing => "Running…",
        ActionStatus::Completed => "Done",
        ActionStatus::Failed => "Failed",
        ActionStatus::Uncertain => "Outcome unknown: it may have happened",
        ActionStatus::Dismissed => "Dismissed",
        ActionStatus::Quarantined => "Cannot be run",
    }
}

fn brief_history_card(app: &App, card: &BriefCard, k: &Tokens) -> V {
    let bot = app.state.bots.iter().find(|b| b.id == card.bot);
    let bot_name = bot.map_or(card.bot.as_str(), |b| b.name.as_str());
    let when = times::day_time(&app.zone, card.at_ms as i64, app.now);
    let (open_bot, open_conv) = (card.bot.clone(), card.conversation.clone());
    let mut header = row().gap(SPACE_2).align(Align::Center);
    if let Some(bot) = bot {
        header = header.child(avatar(bot, AVATAR, k));
    }
    header = header
        .child(
            text(bot_name)
                .font_size(SIZE_UI)
                .line_height(LEADING)
                .weight(WEIGHT_STRONG)
                .color(k.fg),
        )
        .child(
            text(when)
                .font_size(SIZE_SMALL)
                .line_height(LEADING_SMALL)
                .color(k.fg_muted)
                .w(0.0)
                .grow(1.0),
        );
    if !card.conversation.is_empty() {
        header = header.child(
            forms::action(
                k,
                format!("activity-brief-open-{}-{}", card.bot, card.id),
                "Open",
                Kind::Fill,
                true,
                true,
            )
            .on_press_with(move |app: &mut App, act| {
                app.open_conversation(&open_bot, &open_conv);
                act.focus(COMPOSER);
            }),
        );
    }
    let mut box_el = col()
        .key(format!("activity-brief-{}-{}", card.bot, card.id))
        .shrink(0.0)
        .pad_xy(SPACE_4, SPACE_3)
        .gap(SPACE_2)
        .radius(RADIUS_L)
        .fill(k.bg_soft)
        .shadow(Shadow::inset(0.0, 0.0, 0.0, 1.0, k.border))
        .child(header)
        .child(
            text(&card.title)
                .font_size(SIZE_UI)
                .line_height(LEADING)
                .weight(WEIGHT_STRONG)
                .color(k.fg),
        )
        .child(
            text(&card.summary)
                .font_size(SIZE_SMALL)
                .line_height(LEADING_SMALL)
                .color(k.fg_muted),
        );
    for act in &card.actions {
        let risk_tone = match act.risk {
            Risk::Low => weft_kit::Tone::Neutral,
            Risk::Medium => weft_kit::Tone::Warning,
            Risk::High => weft_kit::Tone::Danger,
        };
        let risk_word = match act.risk {
            Risk::Low => "Low risk",
            Risk::Medium => "Medium risk",
            Risk::High => "High risk",
        };
        let mut act_row = col()
            .key(format!("activity-brief-{}-{}", card.id, act.id))
            .pad_xy(SPACE_3, SPACE_2)
            .gap(SPACE_1)
            .radius(RADIUS_M)
            .fill(k.bg_raised)
            .shadow(Shadow::inset(0.0, 0.0, 0.0, 1.0, k.border))
            .child(
                row()
                    .gap(SPACE_2)
                    .align(Align::Center)
                    .child(
                        text(&act.label)
                            .font_size(SIZE_UI)
                            .line_height(LEADING)
                            .weight(WEIGHT_STRONG)
                            .color(k.fg)
                            .w(0.0)
                            .grow(1.0),
                    )
                    .child(
                        controls::kit_cx(k.scheme, |cx| {
                            weft_kit::Badge::new(risk_word).tone(risk_tone).build(cx)
                        })
                        .pad_xy(SPACE_2, 0.0)
                        .radius(RADIUS_S),
                    ),
            );
        if !act.preview.trim().is_empty() {
            act_row = act_row.child(
                text(&act.preview)
                    .font_size(SIZE_SMALL)
                    .line_height(LEADING_SMALL)
                    .color(k.fg_muted),
            );
        }
        let footer = match act.status {
            ActionStatus::Pending => {
                let (b1, id1, aid1) = (card.bot.clone(), card.id.clone(), act.id.clone());
                let (b2, id2, aid2) = (card.bot.clone(), card.id.clone(), act.id.clone());
                let revision = act.revision;
                forms::actions(vec![
                    forms::action(
                        k,
                        format!("activity-brief-{}-{}-approve", card.id, act.id),
                        "Approve",
                        Kind::Primary,
                        true,
                        true,
                    )
                    .on_press(move |app: &mut App| {
                        app.act_brief_for(&b1, &id1, &aid1, "approve", revision);
                    }),
                    forms::action(
                        k,
                        format!("activity-brief-{}-{}-dismiss", card.id, act.id),
                        "Dismiss",
                        Kind::Fill,
                        true,
                        true,
                    )
                    .on_press(move |app: &mut App| {
                        app.act_brief_for(&b2, &id2, &aid2, "dismiss", revision);
                    }),
                ])
            }
            settled => text(brief_status(settled))
                .font_size(SIZE_SMALL)
                .line_height(LEADING_SMALL)
                .color(k.fg_muted),
        };
        box_el = box_el.child(act_row.child(footer));
    }
    box_el
}

/// `.attention > li`: the button that opens the conversation, and the questions it has.
fn card(app: &App, item: &AttentionItem, section: Section, k: &Tokens) -> V {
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
        let (ink, pill_fill) = match category {
            RiskCategory::Payment | RiskCategory::Delete => (k.danger, k.danger.with_alpha(0.14)),
            RiskCategory::ExternalSend | RiskCategory::SensitiveSubmit => (k.warn, k.warn_soft),
        };
        title_row = title_row.child(
            row()
                .key(format!("activity-risk-{}", item.conversation))
                .gap(SPACE_1)
                .align(Align::Center)
                .pad_xy(SPACE_2, SPACE_0)
                .radius(RADIUS_PILL)
                .fill(pill_fill)
                .shrink(0.0)
                .child(sign(Glyph::CircleAlert, SIZE_SMALL, ink).shrink(0.0))
                .child(
                    text(category.label())
                        .font_size(SIZE_SMALL)
                        .line_height(LEADING_SMALL)
                        .weight(WEIGHT_STRONG)
                        .color(ink),
                ),
        );
    }
    let mut label = col()
        .gap(SPACE_0)
        .w(0.0)
        .grow(1.0)
        .child(if risk.is_some() {
            title_row
        } else {
            text(&bot.name)
                .max_lines(1)
                .font_size(SIZE_UI)
                .line_height(LEADING)
                .color(k.fg)
        });
    label = label.child(
        text(if item.title.is_empty() {
            "Untitled"
        } else {
            &item.title
        })
        .max_lines(1)
        .font_size(SIZE_SMALL)
        .line_height(LEADING)
        .color(k.fg_muted),
    );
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
        .radius(RADIUS_M)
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
    let mut card = col()
        .key(format!("card-{}", item.conversation))
        .shrink(0.0)
        .pad_edges(weft::Edges {
            top: SPACE_1,
            right: SPACE_2,
            bottom: SPACE_2,
            left: SPACE_2,
        })
        .radius(RADIUS_L)
        .fill(match (needs, risk) {
            (true, Some(RiskCategory::Payment | RiskCategory::Delete)) => {
                k.bg_raised.mix(k.diff_del, 0.55)
            }
            (true, _) => k.bg_raised.mix(k.warn_soft, 0.55),
            (false, _) => k.bg_soft,
        })
        .child(open);
    for q in &item.questions {
        card = card.child(ask::card(
            app,
            q,
            Some((item.bot.clone(), item.conversation.clone())),
            false,
            k,
        ));
    }
    card
}
