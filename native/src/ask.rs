//! What a bot asks and what waits: the approval card (`Question.tsx`, `.question`) and the
//! queue of messages that wait for the turn to end (`.queue`).

use crate::app::App;
use crate::call_words;
use crate::chat::Question;
use crate::controls::{self, Tip};
use crate::forms;
use crate::icons::{Glyph, sign};
use crate::reveal::{self, Piece};
use crate::state::Queued;
use crate::tokens::*;
use proto::risk::{RiskCategory, RiskSummary};
use std::borrow::Cow;
use weft::motion::Motion;
use weft::{Align, Color, Cursor, Cx, Edges, El, Role, Span, col, rich, row, span, text, wrap_row};

type V = El<App>;

/// The folder a question asks for: it is kept, not used once.
fn folder_of(q: &Question) -> Option<&str> {
    let (path, _) = proto::permissions::asked_folder(q.target.as_deref()?)?;
    Some(path)
}

/// The action of a click or a key on a web page; none for a page's own tool, which is named
/// with its site.
fn page_action(target: &str) -> Option<&str> {
    let action = target.strip_prefix("browser_act:")?;
    let action = action.strip_prefix("submit:true:").unwrap_or(action);
    (!action.contains(':')).then_some(action)
}

/// The question's title as the person reads it: a number of the page's list says nothing to them,
/// and `detail` says what it stands for. Only a title that is that number and no more.
fn title_words(q: &Question) -> &str {
    let only_number = |what: &str| {
        (q.title.strip_prefix(what))
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    };
    if q.detail.is_none() {
        &q.title
    } else if only_number("Browser: click element ") {
        "Click this on the page"
    } else if only_number("Browser: hover element ") {
        "Point at this on the page"
    } else {
        &q.title
    }
}

/// A permission's target as the person knows it: a site by its host, a folder by its path.
pub(crate) fn named(target: &str) -> Cow<'_, str> {
    if let Some(action) = page_action(target) {
        let doing = match action {
            "click" | "click_at" => "clicks",
            "type" => "typing",
            "press" => "key presses",
            other => other,
        };
        return format!("{doing} on any page").into();
    }
    if let Some((path, _)) = proto::permissions::asked_folder(target) {
        return path.into();
    }
    ["site:", proto::browser::PAGE_TOOL_TARGET_PREFIX]
        .iter()
        .find_map(|prefix| target.strip_prefix(prefix))
        .unwrap_or(target)
        .into()
}

/// What each of a question's options says on its button.
fn choice_words<'a>(q: &Question, choice: &'a str) -> &'a str {
    match choice {
        "Approve" if folder_of(q).is_some() => "Allow",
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
        _ if q.target.as_deref().is_some_and(|t| t.starts_with("site:")) => "any page of this site",
        Some("read") => "this exact path",
        Some("write") => "this exact file",
        Some("run") => "this exact command",
        Some("connector") => "this connector tool, whatever it is given",
        _ => "this exact action",
    };
    match choice {
        "Approve" => keys.then(|| format!("{} (⌘Enter)", choice_words(q, choice))),
        "Deny" => keys.then(|| "Deny (Esc)".to_owned()),
        "Conversation" => Some(format!(
            "Bate stops asking for {covers} in this conversation only. Another conversation, a fork and a routine's run still ask. Remove it in Settings."
        )),
        _ => Some(format!(
            "Bate stops asking for {covers}. The bot still asks again for anything else. Remove it in Settings."
        )),
    }
}

/// One button of a card: weft's button. Allow once alone is lit, so that one thing leads.
fn choice_button(
    q: &Question,
    choice: &str,
    place: Option<(String, String)>,
    keys: bool,
    main: bool,
    given: bool,
    k: &Tokens,
) -> V {
    let label = match choice {
        "Always" => format!(
            "Always allow {}",
            q.target
                .as_deref()
                .map_or_else(|| "this action".to_owned(), |t| short(&named(t)))
        ),
        other => choice_words(q, other).to_owned(),
    };
    let (variant, danger) = match choice {
        "Approve" if main => (weft_kit::ButtonVariant::Primary, false),
        "Approve" => (weft_kit::ButtonVariant::Secondary, false),
        "Deny" => (weft_kit::ButtonVariant::Ghost, true),
        _ => (weft_kit::ButtonVariant::Ghost, false),
    };
    let (id, picked) = (q.question.clone(), choice.to_owned());
    let mut b = controls::kit_cx_lit(k, SIZE_UI, LEADING, |cx| {
        weft_kit::Button::new(format!("answer-{}-{choice}", q.question), label)
            .variant(variant)
            .danger(danger)
            .size(weft_kit::ButtonSize::Small)
            .disabled(given)
            .on_press(move |app: &mut App, _| match &place {
                Some((bot, conversation)) => app.answer_in(bot, conversation, &id, &picked),
                None => app.answer(&id, &picked),
            })
            .build(cx)
    })
    .min_w(0.0);
    // What allows more than once is a button too, quieter than the one that leads.
    if !matches!(choice, "Approve" | "Deny") {
        b = b.fill(k.tile_fill()).hover_fill(k.tile_fill_hover());
    }
    b = b
        // The press that turns it off leaves the focus on it, for when the answer is refused.
        .focus_when_disabled();
    if let Some(tip) = tip(q, choice, keys) {
        b = b.tip(tip);
    }
    b
}

/// The ink of a high-risk category on its card.
fn risk_ink(category: RiskCategory, k: &Tokens) -> Color {
    match category {
        RiskCategory::Payment | RiskCategory::Delete => k.danger,
        RiskCategory::ExternalSend | RiskCategory::SensitiveSubmit => k.warn,
    }
}

/// The fill of a card that asks: red where money or data can be lost, else a tile's, where its lit
/// button is the one thing of colour. The chat and
/// Today take it from here.
pub(crate) fn wash(risk: Option<RiskCategory>, k: &Tokens) -> Color {
    match risk {
        Some(RiskCategory::Payment | RiskCategory::Delete) => k.diff_del,
        _ => k.bg_card,
    }
}

/// The fill of a command and of a name in such a card: a tile's, and on the red a veil of the ink,
/// which keeps it red.
fn well(risk: Option<RiskCategory>, k: &Tokens) -> Color {
    match risk {
        Some(RiskCategory::Payment | RiskCategory::Delete) => k.fg.with_alpha(0.08),
        _ => k.tile_fill(),
    }
}

/// Top risk badge pill and "confirm every time" cue for high-risk approval cards.
fn risk_badge(q: &Question, risk: &RiskSummary, k: &Tokens) -> V {
    let tone = match risk.category {
        RiskCategory::Payment | RiskCategory::Delete => weft_kit::Tone::Danger,
        RiskCategory::ExternalSend | RiskCategory::SensitiveSubmit => weft_kit::Tone::Warning,
    };
    let badge = controls::kit_cx_small(k.scheme, |cx| {
        weft_kit::Tag::new(risk.category.label())
            .tone(tone)
            .icon(weft::Builtin::CircleAlert)
            .build(cx)
    })
    .key(format!("risk-badge-{}", q.question))
    .role(Role::Group)
    .label(risk.category.label())
    .border(0.0, Color::TRANSPARENT)
    .shrink(0.0);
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
fn risk_summary(q: &Question, risk: &RiskSummary, k: &Tokens) -> V {
    let ink = risk_ink(risk.category, k);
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
        // On the wash itself: a darker layer took the impact's words under 4.5:1.
        .gap(SPACE_1)
        .child(action_row)
        .child(target_row)
        .child(impact_row)
}

/// The card of a bot's question: what it asks, all of what will run, where, who asked for it, and
/// the choices the service offered. `place` is the bot and conversation it is of when that is not
/// the open one, as on a card of Today; `framed` is false there too, where the card of the
/// conversation is the box. A secret is typed into the card, hidden, and goes in `answer_secret`.
/// `main`: Allow once, or Save for a secret, is the main button of the page.
pub fn card(
    cx: &Cx,
    app: &App,
    q: &Question,
    place: Option<(String, String)>,
    framed: bool,
    main: bool,
    k: &Tokens,
) -> V {
    let risk = q.risk.as_ref().map(|r| r.category);
    let fill = well(risk, k);
    let answer = app.state.answered(&q.question);
    let given = answer.is_some();
    // Esc and ⌘Enter answer the first card of the chat, while nothing is open beside it that they
    // would go to first.
    let keys = place.is_none()
        && !crate::panel::is_open(app)
        && !crate::panel::covered(app)
        && app
            .state
            .questions
            .first()
            .is_some_and(|first| first.question == q.question);
    let mut c = col()
        .key(format!("question-{}", q.question))
        .role(Role::Group)
        .label(title_words(q))
        .shrink(0.0)
        .gap(PART_GAP);
    if framed {
        // Its button is the one lit thing on the page.
        c = c.pad(SPACE_4).radius(RADIUS_L).fill(wash(risk, k));
    } else {
        c = c.pad_edges(Edges {
            top: SPACE_1,
            right: SPACE_2,
            bottom: 0.0,
            left: SPACE_2,
        });
    }
    let title: Vec<Span> = revealed(title_words(q), k)
        .into_iter()
        .map(|s| s.weight(WEIGHT_STRONG))
        .collect();
    let title = scrolled(
        rich(title)
            .font_size(SIZE_UI)
            .line_height(LEADING)
            .color(k.fg),
        5.0,
    );
    c = c.child(
        col()
            .shrink(0.0)
            .gap(SPACE_2)
            .children(q.risk.as_ref().map(|risk| risk_badge(q, risk, k)))
            .child(title),
    );
    if let Some(risk) = &q.risk {
        c = c.child(risk_summary(q, risk, k));
    }
    // What a click is on is in the detail: its target says no more than the title.
    let target = (q.target.as_deref()).filter(|t| !t.is_empty() && page_action(t).is_none());
    let target = target.map(named);
    let target = target.as_deref();
    let detail = q.detail.as_deref().filter(|t| !t.is_empty());
    // What is asked for in full, and under it the small lines that say more of it.
    let mut about: Vec<V> = Vec::new();
    let mut lines: Vec<V> = Vec::new();
    for shown in target.into_iter().chain(detail) {
        about.push(
            col()
                .shrink(0.0)
                .pad_xy(SPACE_4, SPACE_3)
                .radius(RADIUS_M)
                .fill(fill)
                .child(scrolled(
                    rich(
                        revealed(shown, k)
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
        .chain(detail)
        .chain(q.risk.as_ref().map(|r| r.action.as_str()))
        .chain(q.risk.as_ref().map(|r| r.target.as_str()));
    if reveal::has_hidden(hidden_texts) {
        lines.push(
            text(
                "Some characters here cannot be seen or change the order of the text. They are marked, like U+200B. Check what you allow.",
            )
            .font_size(SIZE_SMALL)
            .line_height(LEADING)
            .color(k.warn),
        );
    }
    if let Some(folder) = q.folder.as_deref().filter(|f| !f.is_empty()) {
        lines.push(
            rich([span("In "), span(folder.to_owned()).mono().background(fill)])
                .font_size(SIZE_SMALL)
                .line_height(LEADING)
                .color(k.fg_muted),
        );
    }
    if folder_of(q).is_some() {
        lines.push(
            text("The bot keeps this folder until you remove it in its Settings.")
                .font_size(SIZE_SMALL)
                .line_height(LEADING)
                .color(k.fg_muted),
        );
    }
    let of = match &place {
        Some((bot, conversation)) => app.state.at_work(bot, conversation),
        None => app.at_work(),
    };
    if let Some(helper) = (q.agent.as_deref()).and_then(|agent| of?.helper(agent)) {
        let task = helper.task.lines().next().unwrap_or_default();
        lines.push(
            text(format!("Asked by the helper: {}", call_words::shut(task)))
                .max_lines(1)
                .font_size(SIZE_SMALL)
                .line_height(LEADING)
                .color(k.fg_muted),
        );
    }
    if let Some(by) = q.asked_by.as_deref().filter(|b| !b.is_empty()) {
        lines.push(
            text(format!("Asked for by {}", by.join(", who was asked by ")))
                .font_size(SIZE_SMALL)
                .line_height(LEADING)
                .color(k.fg_muted),
        );
    }
    if let Some(secret) = &q.secret {
        lines.push(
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
    }
    if !lines.is_empty() {
        about.push(col().shrink(0.0).children(lines));
    }
    if q.secret.is_some() {
        about.push(secret_field(cx, app, q, place.clone(), k));
    }
    if !about.is_empty() {
        c = c.child(col().shrink(0.0).gap(SPACE_2).children(about));
    }
    // The ones that allow, in the order offered; Deny apart, at the end. A secret is given, not
    // allowed: its card offers Save and Deny. High-risk cards offer only Allow once and Deny.
    let mut actions = wrap_row()
        .gap(SPACE_2)
        .line_gap(SPACE_2)
        .align(Align::Center)
        .shrink(0.0);
    if q.secret.is_some() {
        actions = actions.child(save_button(app, q, place.clone(), main, k));
    }
    let offered = |choice: &&String| {
        choice.as_str() != "Deny"
            && q.secret.is_none()
            && (q.risk.is_none() || choice.as_str() == "Approve")
    };
    for choice in q.options.iter().filter(offered) {
        actions = actions.child(choice_button(
            q,
            choice,
            place.clone(),
            keys,
            main,
            given,
            k,
        ));
    }
    // The answer shows as taken from the press on, until the service closes the question. It
    // stands in the empty room before Deny, so that no button moves.
    let taken = answer.map(|allows| {
        let says = match (allows, q.secret.is_some()) {
            (true, true) => "Saving…",
            (true, false) => "Allowing…",
            (false, _) => "Denying…",
        };
        controls::words(says, SIZE_SMALL, LEADING, k.fg_muted)
            .key(format!("answering-{}", q.question))
            .role(Role::Status)
            .shrink(0.0)
            .enter(controls::arrive())
    });
    let deny = (q.options.iter().any(|o| o == "Deny"))
        .then(|| choice_button(q, "Deny", place, keys, main, given, k));
    if taken.is_some() || deny.is_some() {
        // The room before Deny and Deny are one item of the row, so that a Deny that does not
        // fit is at the end of the next line and never under Allow once.
        actions = actions.child(
            row()
                .grow(1.0)
                .gap(SPACE_2)
                .align(Align::Center)
                .justify(weft::Justify::End)
                .children(taken)
                .children(deny),
        );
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
fn secret_field(
    cx: &Cx,
    app: &App,
    q: &Question,
    place: Option<(String, String)>,
    k: &Tokens,
) -> V {
    let shown = app.secret_shown(&q.question);
    let (typed, toggled, entered) = (q.question.clone(), q.question.clone(), q.question.clone());
    let field = forms::secret_field(
        k,
        &format!("secret-{}", q.question),
        "The secret",
        app.typed(&q.question),
        move |app: &mut App, _, new| app.type_secret(&typed, new),
    )
    .masked(!shown)
    .max_len(proto::secrets::MAX_VALUE)
    .on_submit(move |app: &mut App, _| give(app, &entered, &place))
    .build(cx)
    .w(0.0)
    .grow(1.0);
    let toggle = controls::icon(
        k,
        format!("secret-show-{}", q.question),
        if shown {
            "Hide the secret"
        } else {
            "Show the secret"
        },
        if shown { Glyph::EyeOff } else { Glyph::Eye },
        false,
        false,
    )
    .on_press(move |app: &mut App| app.toggle_secret(&toggled));
    row()
        .gap(SPACE_1)
        .align(Align::Center)
        .shrink(0.0)
        .child(field)
        .child(toggle)
}

/// Save: primary, as `main` says, once there is something to save.
fn save_button(
    app: &App,
    q: &Question,
    place: Option<(String, String)>,
    main: bool,
    k: &Tokens,
) -> V {
    let ready = !app.typed(&q.question).is_empty() && app.state.answered(&q.question).is_none();
    let question = q.question.clone();
    controls::action(
        k,
        format!("secret-save-{}", q.question),
        "Save",
        if main {
            controls::Kind::Primary
        } else {
            controls::Kind::Fill
        },
        false,
        ready,
    )
    .on_press(move |app: &mut App| give(app, &question, &place))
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
            // Another bot's answer waits here as the whole prompt the bot will read.
            let said = crate::handover::unnamed(&p.nonce).unwrap_or(&p.text);
            let mut pill = row()
                .key(format!("queued-{}", p.nonce))
                .gap(SPACE_1)
                .align(Align::Center)
                .max_w(THREAD_W)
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
                text(said)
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
                    .label(format!("Remove from the queue: {said}"))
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
    let words = "Queue paused. Waiting prompts go when you resume.";
    Some(
        controls::banner(k, words, true)
            .key("queue-paused-banner")
            .role(Role::Status)
            .label(words)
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
    use super::tip;
    use crate::app::{App, picture_now};
    use crate::bridge::Bridge;
    use crate::chat::Question;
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
    fn a_card_shows_the_notes_text_and_names_the_site_it_would_always_allow() {
        let mut data = Data::sample();
        let note = json!({"type": "question", "question": "q-note", "title": "Write memory note n.md",
            "options": ["Approve", "Deny"], "kind": "write", "target": "memory/n.md",
            "detail": "Owes Bo 12 EUR."});
        let site = json!({"type": "question", "question": "q-site", "title": "Browser: open https://example.com/a",
            "options": ["Approve", "Always", "Deny"], "kind": "browser_read", "target": "site:example.com"});
        data.questions.insert("b3".into(), vec![note, site]);
        let service = Fixture::start(data);
        let bridge = Bridge::start(service.socket().to_path_buf());
        let app = App::new(bridge, Zone::Fixed(0), Some(picture_now()), None);
        let mut rt = runtime(app, (1180.0, 760.0), 1.0, false);
        settle(&mut rt, |a| a.connected() && a.state.listed);
        assert!(rt.press_key("bot-b3"));
        settle(&mut rt, |a| {
            a.state.loaded && a.state.open.as_ref().is_some_and(|o| o.bot == "b3")
        });
        rt.finish_rows();
        let tree = rt.tree().to_string();
        assert!(tree.contains("Owes Bo 12 EUR."), "{tree}");
        assert!(tree.contains("Always allow example.com"), "{tree}");
        // The tip says all that Always covers, and the box names the host, not `site:`.
        assert!(!tree.contains("site:example.com"), "{tree}");
        let site: Question = serde_json::from_value(json!({"question": "q", "title": "t",
            "options": [], "kind": "browser_read", "target": "site:example.com"}))
        .expect("a question");
        let covered = tip(&site, "Always", false).expect("a tip");
        assert!(covered.contains("any page of this site"), "{covered}");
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
        settle(&mut rt, |a| a.connected() && a.state.listed);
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
        settle(&mut rt, |a| a.connected() && a.state.listed);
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
