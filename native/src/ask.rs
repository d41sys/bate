//! What a bot asks and what waits: the approval card (`Question.tsx`, `.question`) and the
//! queue of messages that wait for the turn to end (`.queue`).

use crate::app::App;
use crate::chat::Question;
use crate::controls::{self, Tip};
use crate::icons::{Glyph, sign};
use crate::reveal::{self, Piece};
use crate::state::Queued;
use crate::tokens::*;
use proto::risk::{RiskCategory, RiskSummary};
use weft::motion::Motion;
use weft::{
    Align, Color, ColorExt, Cursor, Edges, El, Justify, Role, Shadow, Span, col, el, rich, row,
    span, text, text_field, wrap_row,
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

/// What a button's tip says (`tip` of `Question.tsx`): the keys for Allow once and Deny on the
/// first card of the chat (`keys`), and what Always and Allow in this conversation cover.
fn tip(q: &Question, choice: &str, keys: bool) -> Option<String> {
    let covers = match q.kind.as_deref() {
        Some("read") => "this exact path",
        Some("write") => "this exact file",
        Some("run") => "this exact command",
        Some("connector") => "this connector tool, whatever it is given",
        _ => "this exact action",
    };
    match choice {
        "Approve" => keys.then(|| "Allow once (⌘Enter)".to_owned()),
        "Deny" => keys.then(|| "Deny (Esc)".to_owned()),
        "Conversation" => Some(format!(
            "Bate stops asking for {covers} in this conversation only. Another conversation, a fork and a routine's run still ask. Remove it in Settings."
        )),
        _ => Some(format!(
            "Bate stops asking for {covers}. The bot still asks again for anything else. Remove it in Settings."
        )),
    }
}

/// One button of a card: `button`, with `.primary` and `.danger` for Allow once and Deny.
fn choice_button(
    q: &Question,
    choice: &str,
    place: Option<(String, String)>,
    keys: bool,
    k: &Tokens,
) -> V {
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
    let mut b = row()
        .key(format!("answer-{}-{choice}", q.question))
        .role(Role::Button)
        .label(label)
        .h(CONTROL_H)
        .min_w(0.0)
        .pad_xy(SPACE_3, 0.0)
        .radius(RADIUS_M)
        .fill(fill)
        .hover_fill(hover)
        .pressed_scale(0.98)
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
        .child(words.min_w(0.0).shrink(1.0));
    if danger {
        b = b.shadow(Shadow::inset(0.0, 0.0, 0.0, 1.0, k.danger.with_alpha(0.35)));
    }
    if let Some(tip) = tip(q, choice, keys) {
        b = b.tip(tip);
    }
    b
}

/// The danger/warning accent color and subtle surface fill for a high-risk category.
fn risk_palette(category: RiskCategory, k: &Tokens) -> (Color, Color, Color) {
    match category {
        RiskCategory::Payment | RiskCategory::Delete => (
            k.danger,
            k.danger.with_alpha(0.14),
            k.bg_raised.mix(k.diff_del, 0.45),
        ),
        RiskCategory::ExternalSend | RiskCategory::SensitiveSubmit => {
            (k.warn, k.warn_soft, k.bg_raised.mix(k.warn_soft, 0.45))
        }
    }
}

/// Top risk badge pill and "confirm every time" cue for high-risk approval cards.
fn risk_badge(q: &Question, risk: &RiskSummary, k: &Tokens) -> V {
    let (ink, pill_fill, _) = risk_palette(risk.category, k);
    let badge = row()
        .key(format!("risk-badge-{}", q.question))
        .role(Role::Group)
        .label(risk.category.label())
        .gap(SPACE_1)
        .align(Align::Center)
        .pad_xy(SPACE_2, SPACE_0)
        .radius(RADIUS_PILL)
        .fill(pill_fill)
        .shrink(0.0)
        .child(sign(Glyph::CircleAlert, SIZE_SMALL, ink).shrink(0.0))
        .child(
            text(risk.category.label())
                .font_size(SIZE_SMALL)
                .line_height(LEADING_SMALL)
                .weight(WEIGHT_STRONG)
                .color(ink),
        );
    row()
        .gap(SPACE_2)
        .align(Align::Center)
        .shrink(0.0)
        .child(badge)
        .child(
            text("Requires confirmation every time")
                .font_size(SIZE_SMALL)
                .line_height(LEADING_SMALL)
                .color(k.fg_muted),
        )
}

/// Structured Action / Target / Impact summary block on high-risk approval cards.
fn risk_summary(q: &Question, risk: &RiskSummary, fill: Color, k: &Tokens) -> V {
    let (ink, _, _) = risk_palette(risk.category, k);
    let label_col = |name: &'static str| {
        text(name)
            .w(56.0)
            .shrink(0.0)
            .font_size(SIZE_SMALL)
            .line_height(LEADING)
            .weight(500)
            .color(k.fg_muted)
    };
    let action_row = row()
        .key(format!("risk-action-{}", q.question))
        .gap(SPACE_2)
        .align(Align::Start)
        .shrink(0.0)
        .child(label_col("Action"))
        .child(
            rich(
                revealed(&risk.action, k)
                    .into_iter()
                    .map(|s| s.weight(WEIGHT_STRONG))
                    .collect::<Vec<_>>(),
            )
            .min_w(0.0)
            .grow(1.0)
            .font_size(SIZE_SMALL)
            .line_height(LEADING)
            .color(k.fg),
        );
    let target_row = row()
        .key(format!("risk-target-{}", q.question))
        .gap(SPACE_2)
        .align(Align::Start)
        .shrink(0.0)
        .child(label_col("Target"))
        .child(
            rich(
                revealed(&risk.target, k)
                    .into_iter()
                    .map(Span::mono)
                    .collect::<Vec<_>>(),
            )
            .min_w(0.0)
            .grow(1.0)
            .font_size(SIZE_SMALL)
            .line_height(LEADING)
            .color(k.fg),
        );
    let impact_row = row()
        .key(format!("risk-impact-{}", q.question))
        .gap(SPACE_2)
        .align(Align::Start)
        .shrink(0.0)
        .child(label_col("Impact"))
        .child(
            text(&risk.impact)
                .min_w(0.0)
                .grow(1.0)
                .font_size(SIZE_SMALL)
                .line_height(LEADING)
                .color(ink),
        );
    col()
        .key(format!("risk-summary-{}", q.question))
        .shrink(0.0)
        .gap(SPACE_1)
        .pad_xy(SPACE_3, SPACE_2)
        .radius(RADIUS_M)
        .fill(fill)
        .child(action_row)
        .child(target_row)
        .child(impact_row)
}

/// The card of a bot's question: what it asks, all of what will run, where, who asked for it, and
/// the choices the service offered. `place` is the bot and conversation it is of when that is not
/// the open one, as on a card of Activity; `framed` is false there too, where the card of the
/// conversation is the box. A secret is typed into the card, hidden, and goes in `answer_secret`.
pub fn card(
    app: &App,
    q: &Question,
    place: Option<(String, String)>,
    framed: bool,
    k: &Tokens,
) -> V {
    let fill = k.fg.with_alpha(0.08);
    // Esc and ⌘Enter answer the first card of the chat.
    let keys = place.is_none()
        && app
            .state
            .questions
            .first()
            .is_some_and(|first| first.question == q.question);
    let mut c = col()
        .key(format!("question-{}", q.question))
        .role(Role::Group)
        .label(&q.title)
        .shrink(0.0)
        .gap(SPACE_2);
    if framed {
        let mut shadows = shadow_1(k.scheme);
        let (ring, surface) = match &q.risk {
            Some(risk) => {
                let (ink, _, bg) = risk_palette(risk.category, k);
                (ink.with_alpha(0.42), bg)
            }
            None => (k.warn.with_alpha(0.32), k.bg_raised.mix(k.warn_soft, 0.35)),
        };
        shadows.push(Shadow::inset(0.0, 0.0, 0.0, 1.0, ring));
        c = c
            .pad(SPACE_4)
            .radius(RADIUS_L)
            .fill(surface)
            .shadows(shadows);
    } else {
        c = c.pad_edges(Edges {
            top: SPACE_1,
            right: SPACE_2,
            bottom: 0.0,
            left: SPACE_2,
        });
    }
    if let Some(risk) = &q.risk {
        c = c.child(risk_badge(q, risk, k));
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
    if let Some(risk) = &q.risk {
        c = c.child(risk_summary(q, risk, fill, k));
    }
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
    let hidden_texts = [q.title.as_str()]
        .into_iter()
        .chain(target)
        .chain(q.risk.as_ref().map(|r| r.action.as_str()))
        .chain(q.risk.as_ref().map(|r| r.target.as_str()));
    if reveal::has_hidden(hidden_texts) {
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
                span(". The bot never sees it: Bate types it only on that site."),
            ])
            .font_size(SIZE_SMALL)
            .line_height(LEADING)
            .color(k.fg_muted),
        );
        c = c.child(secret_field(app, q, place.clone(), k));
    }
    // The ones that allow, in the order offered; Deny apart, at the end. A secret is given, not
    // allowed: its card offers Save and Deny. High-risk cards offer only Allow once and Deny.
    let mut actions = wrap_row()
        .gap(SPACE_2)
        .line_gap(SPACE_2)
        .align(Align::Center)
        .shrink(0.0);
    if q.secret.is_some() {
        actions = actions.child(save_button(app, q, place.clone(), k));
    }
    let offered = |choice: &&String| {
        choice.as_str() != "Deny"
            && q.secret.is_none()
            && (q.risk.is_none() || choice.as_str() == "Approve")
    };
    for choice in q.options.iter().filter(offered) {
        actions = actions.child(choice_button(q, choice, place.clone(), keys, k));
    }
    if q.options.iter().any(|o| o == "Deny") {
        actions = actions
            .child(el().grow(1.0))
            .child(choice_button(q, "Deny", place, keys, k));
    }
    c.child(actions)
}

/// What Save does: the secret goes to the service in `answer_secret`, to the conversation the card
/// is of.
fn give(app: &mut App, question: &str, place: &Option<(String, String)>) {
    let place = place.as_ref().map(|(b, c)| (b.as_str(), c.as_str()));
    app.save_secret(question, place);
}

/// The box the secret is typed in, dots by default, and the button that shows it.
fn secret_field(app: &App, q: &Question, place: Option<(String, String)>, k: &Tokens) -> V {
    let shown = app.secret_shown(&q.question);
    let (typed, toggled, entered) = (q.question.clone(), q.question.clone(), q.question.clone());
    let field = text_field(format!("secret-{}", q.question))
        .label("The secret")
        .masked(!shown)
        .value(app.typed(&q.question))
        .max_len(proto::secrets::MAX_VALUE)
        .on_change(move |app: &mut App, _, new| app.type_secret(&typed, new))
        .on_submit(move |app: &mut App, _| give(app, &entered, &place))
        .w(0.0)
        .grow(1.0)
        .h(CONTROL_H)
        .pad_xy(SPACE_3, 0.0)
        .radius(RADIUS_M)
        .fill(k.bg_field)
        .font_size(SIZE_UI)
        .line_height(LEADING)
        .color(k.fg)
        .focus_ring(k.accent);
    let toggle = controls::button(
        k,
        format!("secret-show-{}", q.question),
        if shown {
            "Hide the secret"
        } else {
            "Show the secret"
        },
        false,
    )
    .size(CONTROL_H, CONTROL_H)
    .center()
    .hover_fill(k.bg_hover)
    .on_press(move |app: &mut App| app.toggle_secret(&toggled))
    .child(sign(
        if shown { Glyph::EyeOff } else { Glyph::Eye },
        ICON,
        k.fg_muted,
    ));
    row()
        .gap(SPACE_1)
        .align(Align::Center)
        .shrink(0.0)
        .child(field)
        .child(toggle)
}

/// Save: primary once there is something to save.
fn save_button(app: &App, q: &Question, place: Option<(String, String)>, k: &Tokens) -> V {
    let empty = app.typed(&q.question).is_empty();
    let (fill, hover, ink) = if empty {
        (k.fill(), k.fill(), k.fg_muted)
    } else {
        (k.ink, k.ink.mix(k.bg, 0.16), k.on_ink)
    };
    let question = q.question.clone();
    controls::button(k, format!("secret-save-{}", q.question), "Save", empty)
        .opacity(1.0)
        .h(CONTROL_H)
        .pad_xy(SPACE_3, 0.0)
        .justify(Justify::Center)
        .fill(fill)
        .hover_fill(hover)
        .on_press(move |app: &mut App| give(app, &question, &place))
        .child(
            text("Save")
                .font_size(SIZE_UI)
                .line_height(LEADING)
                .weight(500)
                .color(ink),
        )
}

/// `ol.queue`: the messages that wait for the turn to end, each with a button that takes it out.
pub fn queue(waiting: &[Queued], k: &Tokens) -> V {
    wrap_row()
        .key("queue")
        .role(Role::Group)
        .label("Waiting to be sent")
        .shrink(0.0)
        .gap(SPACE_1)
        .line_gap(SPACE_1)
        .align(Align::Start)
        .pad_xy(0.0, SPACE_1)
        .children(waiting.iter().map(|p| {
            let nonce = p.nonce.clone();
            let mut pill = row()
                .key(format!("queued-{}", p.nonce))
                .gap(SPACE_1)
                .align(Align::Center)
                .max_w(CHAT_W)
                .min_w(0.0)
                .pad_edges(Edges {
                    top: SPACE_0,
                    right: SPACE_0,
                    bottom: SPACE_0,
                    left: SPACE_3,
                })
                .radius(RADIUS_M)
                .fill(k.fill())
                .child(sign(Glyph::Clock, SIZE_SMALL, k.fg_muted).shrink(0.0));
            if p.mode.as_deref() == Some("plan") {
                pill = pill.child(
                    row()
                        .shrink(0.0)
                        .pad_xy(SPACE_1, 0.0)
                        .radius(RADIUS_S)
                        .fill(k.bg_soft_2)
                        .child(
                            text("Plan")
                                .font_size(SIZE_SMALL)
                                .line_height(LEADING_SMALL)
                                .weight(WEIGHT_STRONG)
                                .color(k.fg_muted),
                        ),
                );
            }
            pill.child(
                text(&p.text)
                    .max_lines(1)
                    .min_w(0.0)
                    .shrink(1.0)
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

/// Key of the Resume queue button shown while a bot's prompt queue is paused after `abort`.
pub const RESUME_QUEUE: &str = "resume-queue";

/// Compact status banner over the composer when the bot's prompt queue is paused (`queuePaused`).
pub fn queue_paused_banner(app: &App, k: &Tokens) -> Option<V> {
    if !app.state.queue_paused {
        return None;
    }
    let paused_bot = app.bot().is_some_and(|b| b.paused);
    let words = "Queue paused after stopping the last turn.";
    Some(
        row()
            .key("queue-paused-banner")
            .role(Role::Status)
            .label(words)
            .gap(SPACE_2)
            .align(Align::Center)
            .justify(Justify::SpaceBetween)
            .pad_xy(SPACE_4, SPACE_2)
            .radius(RADIUS_M)
            .fill(k.warn_soft)
            .shadow(Shadow::inset(0.0, 0.0, 0.0, 1.0, k.warn.with_alpha(0.32)))
            .child(
                text(words)
                    .font_size(SIZE_SMALL)
                    .line_height(LEADING_SMALL)
                    .weight(500)
                    .color(k.warn)
                    .w(0.0)
                    .grow(1.0),
            )
            .child(
                controls::small(
                    k,
                    RESUME_QUEUE.to_owned(),
                    "Resume queue",
                    "Resume queue",
                    paused_bot,
                )
                .on_press(|app: &mut App| app.resume_queue()),
            ),
    )
}

#[cfg(test)]
mod tests {
    use crate::app::{App, picture_now};
    use crate::bridge::Bridge;
    use crate::fixture::{Data, Fixture};
    use crate::window::{runtime, settle};
    use crate::zone::Zone;
    use serde_json::{Value, json};

    fn find<'a>(node: &'a Value, pred: &dyn Fn(&Value) -> bool) -> Option<&'a Value> {
        if pred(node) {
            return Some(node);
        }
        node.get("children")
            .and_then(Value::as_array)?
            .iter()
            .find_map(|c| find(c, pred))
    }

    fn collect_text(node: &Value, out: &mut String) {
        if let Some(t) = node.get("text").and_then(Value::as_str) {
            out.push_str(t);
            out.push('\n');
        }
        if let Some(children) = node.get("children").and_then(Value::as_array) {
            for c in children {
                collect_text(c, out);
            }
        }
    }

    #[test]
    fn high_risk_card_renders_badge_structured_impact_and_only_allow_once_and_deny() {
        let mut data = Data::sample();
        // Deliberately include Conversation and Always in options to verify defense-in-depth UI omission.
        let risky = json!({
            "type": "question",
            "question": "q-risk-1",
            "title": "Browser: click element 2",
            "options": ["Approve", "Conversation", "Always", "Deny"],
            "kind": "browser_act",
            "target": "browser_act:click",
            "risk": {
                "category": "payment",
                "action": "Click \"Place order\"",
                "target": "shop.example/checkout",
                "impact": "May charge money, authorize a transfer, or complete a purchase. This cannot be undone."
            }
        });
        data.questions.insert("b3".into(), vec![risky]);

        let service = Fixture::start(data);
        let bridge = Bridge::start(service.socket().to_path_buf());
        let app = App::new(bridge, Zone::Fixed(0), Some(picture_now()), None);
        let mut rt = runtime(app, (1180.0, 760.0), 1.0, false);
        settle(&mut rt, |a| a.connected() && !a.state.bots.is_empty());
        assert!(rt.press_key("bot-b3"));
        settle(&mut rt, |a| {
            a.state.loaded && a.state.open.as_ref().is_some_and(|o| o.bot == "b3")
        });
        rt.finish_rows();

        let tree = rt.tree();
        let card = find(&tree, &|n| n["key"] == "question-q-risk-1")
            .expect("high-risk question card rendered");

        // Badge + structured Action/Target/Impact rows are present.
        assert!(find(card, &|n| n["key"] == "risk-badge-q-risk-1").is_some());
        assert!(find(card, &|n| n["key"] == "risk-action-q-risk-1").is_some());
        assert!(find(card, &|n| n["key"] == "risk-target-q-risk-1").is_some());
        assert!(find(card, &|n| n["key"] == "risk-impact-q-risk-1").is_some());

        let mut all_text = String::new();
        collect_text(card, &mut all_text);
        assert!(all_text.contains("Payment"), "{all_text}");
        assert!(all_text.contains("Click \"Place order\""), "{all_text}");
        assert!(all_text.contains("shop.example/checkout"), "{all_text}");
        assert!(
            all_text.contains("May charge money"),
            "impact text missing: {all_text}"
        );

        // Allow once and Deny buttons are present; Conversation and Always are strictly omitted.
        assert!(find(card, &|n| n["key"] == "answer-q-risk-1-Approve").is_some());
        assert!(find(card, &|n| n["key"] == "answer-q-risk-1-Deny").is_some());
        assert!(find(card, &|n| n["key"] == "answer-q-risk-1-Conversation").is_none());
        assert!(find(card, &|n| n["key"] == "answer-q-risk-1-Always").is_none());
    }

    #[test]
    fn non_risk_card_omits_risk_sections_and_keeps_grant_buttons() {
        let data = Data::sample();
        let service = Fixture::start(data);
        let bridge = Bridge::start(service.socket().to_path_buf());
        let app = App::new(bridge, Zone::Fixed(0), Some(picture_now()), None);
        let mut rt = runtime(app, (1180.0, 760.0), 1.0, false);
        settle(&mut rt, |a| a.connected() && !a.state.bots.is_empty());
        assert!(rt.press_key("bot-b3"));
        settle(&mut rt, |a| {
            a.state.loaded && a.state.open.as_ref().is_some_and(|o| o.bot == "b3")
        });
        rt.finish_rows();

        let tree = rt.tree();
        let card = find(&tree, &|n| n["key"] == "question-q-bram")
            .expect("standard question card rendered");
        assert!(find(card, &|n| n["key"] == "risk-badge-q-bram").is_none());
        assert!(find(card, &|n| n["key"] == "risk-summary-q-bram").is_none());
        assert!(find(card, &|n| n["key"] == "answer-q-bram-Approve").is_some());
        assert!(find(card, &|n| n["key"] == "answer-q-bram-Deny").is_some());
        assert!(find(card, &|n| n["key"] == "answer-q-bram-Always").is_some());
    }
}
