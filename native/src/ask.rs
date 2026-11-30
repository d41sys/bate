//! What a bot asks and what waits: the approval card (`Question.tsx`, `.question`) and the
//! queue of messages that wait for the turn to end (`.queue`).

use crate::app::App;
use crate::chat::Question;
use crate::icons::{Glyph, sign};
use crate::reveal::{self, Piece};
use crate::state::Queued;
use crate::tokens::*;
use weft::motion::Motion;
use weft::{
    Align, Color, ColorExt, Cursor, Edges, El, Justify, Role, Span, col, el, rich, row, span, text,
};

type V = El<App>;

/// What each of a question's options says on its button.
fn choice_words(choice: &str) -> &str {
    match choice {
        "Approve" => "Allow once",
        "Conversation" => "Allow in this conversation",
        other => other,
    }
}

/// The first line of a target, cut to what a button holds; the card shows all of it above.
fn short(target: &str) -> String {
    let line = target.lines().next().unwrap_or_default();
    if line.chars().count() > 32 {
        let cut: String = line.chars().take(31).collect();
        format!("{cut}…")
    } else {
        line.to_owned()
    }
}

/// `Revealed`: a text, with each character nobody can see drawn as its code point.
fn revealed(words: &str, k: &Tokens) -> Vec<Span> {
    reveal::reveal(words)
        .into_iter()
        .map(|piece| match piece {
            Piece::Plain(text) => span(text),
            Piece::Hidden { code, .. } => span(format!("\u{2009}{code}\u{2009}"))
                .mono()
                .size(SIZE_SMALL)
                .weight(WEIGHT_STRONG)
                .color(k.warn)
                .background(k.warn_soft),
        })
        .collect()
}

/// A block of a card that scrolls inside the card when it is longer than `lines` lines.
fn scrolled(inner: V, lines: f32) -> V {
    col()
        .shrink(0.0)
        .max_h(LEADING * lines)
        .scroll_y()
        .child(inner)
}

/// One button of a card: `button`, with `.primary` and `.danger` for Allow once and Deny.
fn choice_button(q: &Question, choice: &str, place: Option<(String, String)>, k: &Tokens) -> V {
    let primary = choice == "Approve";
    let danger = choice == "Deny";
    let (fill, hover, ink) = if primary {
        (k.ink, k.ink.mix(k.bg, 0.16), k.on_ink)
    } else if danger {
        (Color::TRANSPARENT, k.danger.with_alpha(0.12), k.danger)
    } else {
        (k.fg.with_alpha(0.08), k.fg.with_alpha(0.14), k.fg)
    };
    let label = match choice {
        "Always" => format!(
            "Always allow {}",
            q.target
                .as_deref()
                .map_or_else(|| "this action".to_owned(), short)
        ),
        other => choice_words(other).to_owned(),
    };
    let words = if choice == "Always" {
        let mut spans = vec![span("Always allow ")];
        match q.target.as_deref() {
            Some(target) => spans.push(span(short(target)).mono()),
            None => spans.push(span("this action")),
        }
        rich(spans)
    } else {
        rich([span(label.clone())])
    }
    .max_lines(1)
    .font_size(SIZE_UI)
    .line_height(LEADING)
    .weight(500)
    .color(ink);
    let (id, picked) = (q.question.clone(), choice.to_owned());
    row()
        .key(format!("answer-{}-{choice}", q.question))
        .role(Role::Button)
        .label(label)
        .h(CONTROL_H)
        .pad_xy(SPACE_3, 0.0)
        .radius(RADIUS_M)
        .fill(fill)
        .hover_fill(hover)
        .animate(Motion::ease(FAST))
        .cursor(Cursor::Pointer)
        .focusable()
        .focus_ring(k.accent)
        .align(Align::Center)
        .justify(Justify::Center)
        .on_press(move |app: &mut App| match &place {
            Some((bot, conversation)) => app.answer_in(bot, conversation, &id, &picked),
            None => app.answer(&id, &picked),
        })
        .child(words)
}

/// The card of a bot's question: what it asks, all of what will run, where, who asked for it, and
/// the choices the service offered. `place` is the bot and conversation it is of when that is not
/// the open one, as on a card of Activity; `framed` is false there too, where the card of the
/// conversation is the box. A secret is not typed here yet: its card says so, and can be denied.
pub fn card(q: &Question, place: Option<(String, String)>, framed: bool, k: &Tokens) -> V {
    let fill = k.fg.with_alpha(0.08);
    let mut c = col()
        .key(format!("question-{}", q.question))
        .role(Role::Group)
        .label(&q.title)
        .shrink(0.0)
        .gap(SPACE_2);
    if framed {
        c = c
            .pad(SPACE_4)
            .radius(RADIUS_L)
            .fill(k.bg_raised.mix(k.warn_soft, 0.55))
            .shadows(shadow_1(k.scheme));
    } else {
        c = c.pad_edges(Edges {
            top: SPACE_1,
            right: SPACE_2,
            bottom: 0.0,
            left: SPACE_2,
        });
    }
    let title: Vec<Span> = revealed(&q.title, k)
        .into_iter()
        .map(|s| s.weight(WEIGHT_STRONG))
        .collect();
    c = c.child(scrolled(
        rich(title)
            .font_size(SIZE_UI)
            .line_height(LEADING)
            .color(k.fg),
        5.0,
    ));
    let target = q.target.as_deref().filter(|t| !t.is_empty());
    if let Some(target) = target {
        c = c.child(
            col()
                .shrink(0.0)
                .pad_xy(SPACE_4, SPACE_3)
                .radius(RADIUS_M)
                .fill(fill)
                .child(scrolled(
                    rich(
                        revealed(target, k)
                            .into_iter()
                            .map(Span::mono)
                            .collect::<Vec<_>>(),
                    )
                    .font_size(SIZE_SMALL)
                    .line_height(LEADING)
                    .color(k.fg),
                    10.0,
                )),
        );
    }
    if reveal::has_hidden([q.title.as_str()].into_iter().chain(target)) {
        c = c.child(
            text(
                "Some characters here cannot be seen or change the order of the text. They are marked, like U+200B. Check what you allow.",
            )
            .font_size(SIZE_SMALL)
            .line_height(LEADING)
            .color(k.warn),
        );
    }
    if let Some(folder) = q.folder.as_deref().filter(|f| !f.is_empty()) {
        c = c.child(
            rich([span("In "), span(folder.to_owned()).mono().background(fill)])
                .font_size(SIZE_SMALL)
                .line_height(LEADING)
                .color(k.fg_muted),
        );
    }
    if let Some(by) = q.asked_by.as_deref().filter(|b| !b.is_empty()) {
        c = c.child(
            text(format!("Asked for by {}", by.join(", who was asked by ")))
                .font_size(SIZE_SMALL)
                .line_height(LEADING)
                .color(k.fg_muted),
        );
    }
    if let Some(secret) = &q.secret {
        c = c.child(
            rich([
                span("For "),
                span(secret.site.clone()).weight(WEIGHT_STRONG),
                span(", saved as "),
                span(secret.name.clone()).mono().background(fill),
                span(". The bot never sees it: Bate types it only on that site. Typing it is not built in this window yet."),
            ])
            .font_size(SIZE_SMALL)
            .line_height(LEADING)
            .color(k.fg_muted),
        );
    }
    // The ones that allow, in the order offered; Deny apart, at the end.
    let mut actions = row().gap(SPACE_2).align(Align::Center).shrink(0.0);
    let offered = |choice: &&String| choice.as_str() != "Deny" && q.secret.is_none();
    for choice in q.options.iter().filter(offered) {
        actions = actions.child(choice_button(q, choice, place.clone(), k));
    }
    if q.options.iter().any(|o| o == "Deny") {
        actions = actions
            .child(el().grow(1.0))
            .child(choice_button(q, "Deny", place, k));
    }
    c.child(actions)
}

/// `ol.queue`: the messages that wait for the turn to end, each with a button that takes it out.
pub fn queue(waiting: &[Queued], k: &Tokens) -> V {
    col()
        .key("queue")
        .role(Role::Group)
        .label("Waiting to be sent")
        .shrink(0.0)
        .gap(SPACE_1)
        .align(Align::Start)
        .pad_xy(0.0, SPACE_1)
        .children(waiting.iter().map(|p| {
            let nonce = p.nonce.clone();
            row()
                .key(format!("queued-{}", p.nonce))
                .gap(SPACE_1)
                .align(Align::Center)
                .max_w(CHAT_W)
                .pad_edges(Edges {
                    top: SPACE_0,
                    right: SPACE_0,
                    bottom: SPACE_0,
                    left: SPACE_3,
                })
                .radius(RADIUS_M)
                .fill(k.fill())
                .child(sign(Glyph::Clock, SIZE_SMALL, k.fg_muted).shrink(0.0))
                .child(
                    text(&p.text)
                        .max_lines(1)
                        .font_size(SIZE_SMALL)
                        .line_height(LEADING)
                        .color(k.fg),
                )
                .child(
                    row()
                        .key(format!("unqueue-{}", p.nonce))
                        .role(Role::Button)
                        .label(format!("Remove from the queue: {}", p.text))
                        .h(CONTROL_H_SMALL)
                        .shrink(0.0)
                        .pad_xy(SPACE_2, 0.0)
                        .radius(RADIUS_M)
                        .hover_fill(k.fill_hover())
                        .animate(Motion::ease(FAST))
                        .cursor(Cursor::Pointer)
                        .focusable()
                        .focus_ring(k.accent)
                        .align(Align::Center)
                        .on_press(move |app: &mut App| app.remove_queued(&nonce))
                        .child(sign(Glyph::X, SIZE_SMALL, k.fg)),
                )
        }))
}
