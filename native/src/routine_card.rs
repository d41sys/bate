//! The card of a routine a bot proposed: all that would be made, in the words it would be made
//! with, and the person's three answers. The service keeps what became of it; nothing here
//! makes a routine but the person's press.

use crate::app::{App, Screen};
use crate::forms::{self, Kind};
use crate::tokens::*;
use proto::brief::shown_text;
use proto::routines::{CardStatus, RoutineProposal};
use serde_json::json;
use weft::{Align, El, Family, col, row, text, wrap_row};

type V = El<App>;

/// Where the outcome of a press on the card `id` is kept.
pub fn key(id: &str) -> String {
    format!("routine-card:{id}")
}

fn send(app: &mut App, command: &str, bot: &str, id: &str) {
    let key = key(id);
    if app.state.pages.saves.busy(&key) {
        return;
    }
    app.run(&key, command, json!({"bot": bot, "card": id}), &[]);
}

fn line(said: impl Into<String>, color: weft::Color) -> V {
    text(said.into())
        .font_size(SIZE_UI)
        .line_height(LEADING)
        .color(color)
}

/// What is asked or run, whole, in a well of its own.
fn well(k: &Tokens, key: String, said: &str, command: bool) -> V {
    let mut words = line(shown_text(said).replace("\n  ", "\n"), k.fg).selectable();
    if command {
        words = words.family(Family::Mono);
    }
    col()
        .key(key)
        .pad_xy(SPACE_3, SPACE_2)
        .radius(RADIUS_M)
        .fill(k.bg_field)
        .child(words)
}

fn part(k: &Tokens, label: &str, body: V) -> V {
    col()
        .gap(SPACE_1)
        .child(line(label, k.fg_muted))
        .child(body)
}

pub fn view(
    app: &App,
    k: &Tokens,
    bot: &str,
    id: &str,
    proposal: &RoutineProposal,
    when: &str,
    status: CardStatus,
) -> V {
    let at = |name: &str| format!("routine-card-{id}-{name}");
    let mut card = col()
        .key(format!("routine-card-{id}"))
        .role(weft::Role::Group)
        .label(format!("Proposed routine {}", proposal.name))
        .gap(SPACE_3)
        .pad(SPACE_4)
        .radius(RADIUS_L)
        .fill(k.bg_raised)
        .border(1.0, k.border)
        .child(
            col()
                .child(line(
                    match status {
                        CardStatus::Pending => "Proposed routine",
                        _ => "Routine",
                    },
                    k.fg_muted,
                ))
                .child(line(&proposal.name, k.fg).weight(WEIGHT_STRONG))
                .child(line(when, k.fg).key(at("when"))),
        );
    // A settled card keeps its name and time; what it would have asked is in the routine.
    if status == CardStatus::Pending {
        card = card.child(line(crate::missed::TOLD, k.fg_muted).key(at("miss")));
        card = card.child(part(
            k,
            "Each time, the bot is asked",
            well(k, at("prompt"), &proposal.prompt, false),
        ));
        if let Some(command) = &proposal.precheck {
            card = card.child(part(
                k,
                "Before each run, this command runs on this Mac without asking you. If it ends with 0 the bot is asked; otherwise the run is skipped.",
                well(k, at("precheck"), command, true),
            ));
        }
        if let Some(why) = &proposal.rationale {
            card = card.child(part(
                k,
                "Why the bot suggests it",
                line(shown_text(why).replace("\n  ", "\n"), k.fg).key(at("why")),
            ));
        }
    }
    let busy = app.state.pages.saves.busy(&key(id));
    let button =
        |name: &str, words: &str, kind: Kind| forms::action(k, at(name), words, kind, false, !busy);
    let (owner, card_id) = (bot.to_owned(), id.to_owned());
    let settled = |said: &str, open: bool| {
        let mut r = row()
            .gap(SPACE_3)
            .align(Align::Center)
            .child(line(said, k.fg_muted).key(at("status")));
        if open {
            r = r.child(
                forms::action(k, at("open"), "Open routines", Kind::Fill, true, true)
                    .on_press(|app: &mut App| app.go(Screen::Routines)),
            );
        }
        r
    };
    card =
        card.child(match status {
            CardStatus::Pending => {
                let edit = (proposal.clone(), card_id.clone());
                let (b1, c1) = (owner.clone(), card_id.clone());
                let (b2, c2) = (owner, card_id);
                wrap_row()
                    .gap(SPACE_2)
                    .line_gap(SPACE_2)
                    .child(button("create", "Create", Kind::Primary).on_press(
                        move |app: &mut App| send(app, "create_proposed_routine", &b1, &c1),
                    ))
                    .child(button("edit", "Edit first", Kind::Fill).on_press(
                        move |app: &mut App| crate::routines::edit_proposal(app, &edit.1, &edit.0),
                    ))
                    .child(button("dismiss", "Dismiss", Kind::Ghost).on_press(
                        move |app: &mut App| send(app, "dismiss_proposed_routine", &b2, &c2),
                    ))
            }
            CardStatus::Created => settled("Created.", true),
            CardStatus::Dismissed => settled("Dismissed. Nothing was created.", false),
            CardStatus::Removed => settled("Created, and deleted since.", false),
        });
    if let Some(why) = app.state.pages.saves.error(&key(id)) {
        card = card.child(forms::error(k, why).key(at("error")));
    }
    card
}
