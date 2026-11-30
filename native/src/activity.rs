//! The Activity screen: a card for each conversation that is not idle, in groups (`Attention.tsx`,
//! `.attention`). A question on a card is the approval card, answered where it stands.

use crate::app::{App, COMPOSER};
use crate::ask;
use crate::attention::{self, AttentionItem, Section};
use crate::tokens::*;
use crate::view::avatar;
use weft::motion::Motion;
use weft::{Align, ColorExt, Cursor, El, Role, col, row, text};

type V = El<App>;

/// The screen's body, under the header: the groups, or a line that says why there are none.
pub fn body(app: &App, k: &Tokens) -> V {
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

/// `.attention > li`: the button that opens the conversation, and the questions it has.
fn card(app: &App, item: &AttentionItem, section: Section, k: &Tokens) -> V {
    let Some(bot) = app.state.bots.iter().find(|b| b.id == item.bot) else {
        return col().shrink(0.0);
    };
    let needs = section == Section::Needs;
    let (bot_id, conversation) = (item.bot.clone(), item.conversation.clone());
    let mut label = col().gap(SPACE_0).w(0.0).grow(1.0).child(
        text(&bot.name)
            .max_lines(1)
            .font_size(SIZE_UI)
            .line_height(LEADING)
            .color(k.fg),
    );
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
        .fill(if needs {
            k.bg_raised.mix(k.warn_soft, 0.55)
        } else {
            k.bg_soft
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
