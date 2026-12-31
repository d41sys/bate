//! Work handed to another bot, where the person follows it: a row for each handover in the asking
//! bot's conversation, a card saying who asked in the worker's, and one group for a turn's
//! helpers. What a row says of a handover is `list_mail`'s ([`crate::mail`]).

use crate::addons;
use crate::app::App;
use crate::bot_settings_rows::thousands;
use crate::call_words;
use crate::chat::{self, Call, Item, Part, Shown};
use crate::controls::{self, words};
use crate::conversations;
use crate::forms::{self, Kind};
use crate::mail::{self, Mail};
use crate::routines::disclosure;
use crate::tokens::*;
use weft::{Align, Cx, El, Role, col, wrap_row};
use weft_kit::Tone;

type V = El<App>;

/// The characters of a task a row shows.
const TASK: usize = 300;

fn name<'a>(app: &'a App, bot: &str) -> &'a str {
    app.state
        .bots
        .iter()
        .find(|b| b.id == bot)
        .map_or("(deleted bot)", |b| b.name.as_str())
}

fn cut(text: &str) -> String {
    match text.char_indices().nth(TASK) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

/// The open conversation's bot and conversation.
fn open(app: &App) -> Option<(&str, &str)> {
    let open = app.state.open.as_ref()?;
    Some((&open.bot, open.conversation.as_deref()?))
}

/// The handover that the call `call` of the open conversation sent.
fn of_call(app: &App, call: &Call) -> Option<Mail> {
    let (bot, conversation) = open(app)?;
    mail::listed(app, bot)?.into_iter().rev().find(|m| {
        m.from == bot
            && m.call.as_deref() == Some(&call.call)
            && m.from_conversation.as_deref() == Some(conversation)
    })
}

/// The message a prompt of this nonce carries, or whose answer it is.
pub(crate) fn carried(nonce: &str) -> Option<i64> {
    numbered(nonce, "mail").or_else(|| numbered(nonce, "answer"))
}

/// The number of the message a prompt of this nonce carries: `<kind>-<number>`.
fn numbered(nonce: &str, kind: &str) -> Option<i64> {
    let number = nonce.strip_prefix(kind)?.strip_prefix('-')?;
    // Digits alone, as the service takes it: no sign.
    number
        .bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| number.parse().ok())?
}

fn of_seq(app: &App, seq: i64) -> Option<Mail> {
    let (bot, _) = open(app)?;
    mail::listed(app, bot)?.into_iter().find(|m| m.seq == seq)
}

/// Whether the open conversation shows the handover `m` of the open bot, so that the list above
/// it does not.
pub(crate) fn has_row(app: &App, bot: &str, m: &Mail) -> bool {
    app.shown.iter().any(|shown| match shown {
        Shown::Handover { call, .. } => m.from == bot && m.call.as_deref() == Some(&call.call),
        Shown::Item(Item::User(said)) => {
            m.to == bot && numbered(&said.nonce, "mail") == Some(m.seq)
        }
        _ => false,
    })
}

fn card(k: &Tokens, key: String, label: String) -> V {
    col()
        .key(key)
        .role(Role::Group)
        .label(label)
        .gap(SPACE_2)
        .pad(SPACE_3)
        .radius(RADIUS_M)
        .fill(k.bg_soft)
}

fn head(k: &Tokens, title: &str, state: Option<(&str, Tone)>, when: Option<String>) -> V {
    let mut head = wrap_row()
        .gap(SPACE_2)
        .line_gap(SPACE_1)
        .align(Align::Center)
        .child(words(title, SIZE_UI, LEADING, k.fg).weight(WEIGHT_STRONG));
    if let Some((word, tone)) = state {
        head = head.child(controls::tag(k, word, tone));
    }
    if let Some(when) = when {
        head = head.child(words(when, SIZE_SMALL, LEADING_SMALL, k.fg_muted));
    }
    head
}

fn small(k: &Tokens, said: impl Into<String>) -> V {
    words(said.into(), SIZE_SMALL, LEADING, k.fg_muted)
}

/// The buttons at the foot of a card, as far from the words as in every card.
fn foot(actions: Vec<V>) -> V {
    forms::actions(actions).pad_edges(weft::Edges {
        top: PART_GAP - SPACE_2,
        ..Default::default()
    })
}

/// A button to another conversation.
fn to(k: &Tokens, key: String, label: String, bot: &str, conversation: &str) -> V {
    let (bot, conversation) = (bot.to_owned(), conversation.to_owned());
    forms::action(k, key, &label, Kind::Fill, true, true)
        .on_press(move |app: &mut App| app.open_conversation(&bot, &conversation))
}

/// The whole of an answer, shut until asked for.
fn answer(app: &App, k: &Tokens, key: &str, title: &str, said: &str) -> V {
    disclosure(
        app,
        k,
        key,
        title,
        0.0,
        vec![small(k, title)],
        || vec![words(said, SIZE_UI, LEADING, k.fg)],
        |_| {},
    )
}

const REST_CANCELLED: &str = "What was still open was cancelled.";

/// How a handover stands, from its message when the service has one, else from its call. A call
/// that was sent and has no message here says only that: how the work went is not known.
fn stands(mail: Option<&Mail>, call: &Call, live: bool, asked: bool) -> Option<(String, Tone)> {
    if let Some(m) = mail {
        let word = match &m.still {
            Some(still) if !m.cancelled && m.state == "answered" => {
                format!("Answered; {still} {}", mail::still_part(m))
            }
            _ => mail::state_word(m).to_owned(),
        };
        let tone = if m.needs.is_some() {
            Tone::Warning
        } else if mail::failed(m) && !m.cancelled {
            Tone::Danger
        } else {
            Tone::Neutral
        };
        return Some((word, tone));
    }
    let said = call.output.as_deref().unwrap_or_default();
    let said = said.strip_prefix("error: ").unwrap_or(said);
    let (word, tone) = match (call.is_error, &call.output) {
        // The engine's words for no answer came before a refusal too, before the service
        // said `refused`: these claim neither.
        (Some(true), _) if !call.refused && said.starts_with("No reply from ") => {
            ("No answer", Tone::Neutral)
        }
        // And for a message it did send, when the person stopped it.
        (Some(true), _) if call.refused || !said.starts_with("Aborted by the user. ") => {
            ("Refused", Tone::Danger)
        }
        (_, Some(_)) => ("Sent", Tone::Neutral),
        _ if live && asked => ("Waiting for your approval", Tone::Warning),
        _ if live => ("Sending", Tone::Neutral),
        _ => return None,
    };
    Some((word.to_owned(), tone))
}

/// What the handover has used, and what its limit can do.
fn cost(k: &Tokens, m: &Mail) -> Vec<V> {
    if m.state == "waiting" {
        return Vec::new();
    }
    let mut said = match (m.unreported, m.tokens) {
        (true, 0) => "Tokens used: its engine does not say".to_owned(),
        (true, n) => format!("At least {} tokens used", thousands(n)),
        (false, n) => format!("{} tokens used", thousands(n)),
    };
    if let Some(limit) = m.limit {
        said.push_str(&format!(", limit {}", thousands(limit)));
    }
    let mut lines = vec![small(k, said)];
    if m.limit.is_some() && !m.stops {
        lines.push(small(
            k,
            "The limit cannot stop this part way: an installed agent works on it.",
        ));
    }
    lines
}

/// The row of one handover in the asking bot's conversation.
pub(crate) fn row(app: &App, k: &Tokens, call: &Call, live: bool) -> V {
    let mail = of_call(app, call);
    let (tool, args) = (call.args.get("bot"), call.args.get("text"));
    let (to_name, task) = match &mail {
        Some(m) => (name(app, &m.to).to_owned(), m.text.clone()),
        None => {
            let said =
                |v: Option<&chat::Json>| v.and_then(chat::Json::as_str).unwrap_or("").to_owned();
            (said(tool), said(args))
        }
    };
    let asked = live && !app.state.questions.is_empty();
    let stands = stands(mail.as_ref(), call, live, asked);
    let title = format!("Asked {to_name}");
    let id = call.id;
    let when = mail
        .as_ref()
        .map(|m| conversations::when(m.at_ms, app.now, &app.zone));
    let label = match &stands {
        Some((word, _)) => format!("{title}: {word}"),
        None => title.clone(),
    };
    let state = stands.as_ref().map(|(word, tone)| (word.as_str(), *tone));
    let mut out = card(k, format!("handover-{id}"), label).child(forms::named(
        head(k, &title, state, when),
        vec![words(cut(&task), SIZE_UI, LEADING, k.fg)],
    ));
    let Some(m) = mail else {
        let word = stands.as_ref().map(|s| s.0.as_str());
        if word == Some("No answer")
            && let Some(said) = &call.output
        {
            // What it said, without saying which it was.
            out = out.child(small(k, said.strip_prefix("error: ").unwrap_or(said)));
        }
        if word == Some("Refused")
            && let Some(why) = &call.output
        {
            let why = why.strip_prefix("error: ").unwrap_or(why);
            // Bate's engine puts "No reply from <name>: " before every error, a refusal too.
            let why = match why.strip_prefix("No reply from ") {
                Some(rest) if call.refused => rest.split_once(": ").map_or(why, |(_, why)| why),
                _ => why,
            };
            out = out.child(addons::small_error(k, why));
        }
        return out;
    };
    if let Some(needs) = &m.needs {
        let who = name(app, &needs.bot);
        out = out.child(words(
            format!("{who} waits for your answer: {}", needs.title),
            SIZE_UI,
            LEADING,
            k.warn,
        ));
    } else if let Some(step) = &m.step {
        out = out.child(small(k, format!("Now: {}", call_words::now(step))));
    }
    if let Some(check) = &m.check {
        out = out.child(mail::check_of(app, k, m.seq, check));
    }
    if m.cancelled {
        // The person's cancel says no more than that; anything else that ended it says why.
        let why = m.error.as_deref().filter(|e| *e != "the user cancelled it");
        out = out.child(small(
            k,
            why.map_or_else(|| "It was cancelled.".to_owned(), |why| format!("{why}.")),
        ));
    }
    if m.rest_cancelled {
        out = out.child(small(k, REST_CANCELLED));
    }
    if m.state == "answered" && (m.answer.is_some() || !m.cancelled) {
        out = if mail::failed(&m) {
            let why = m.error.as_deref().unwrap_or_default();
            out.child(addons::small_error(k, &format!("No answer: {why}")))
        } else {
            let said = m.answer.as_deref().unwrap_or_default();
            out.child(answer(
                app,
                k,
                &format!("handover-{id}-answer"),
                &format!("{to_name}\u{2019}s answer"),
                said,
            ))
        };
    }
    let used = cost(k, &m);
    out = out.children((!used.is_empty()).then(|| col().children(used)));
    if let Some(why) = mail::refusal(app, m.seq) {
        out = out.child(addons::small_error(k, why));
    }
    let mut actions = Vec::new();
    if let Some(needs) = &m.needs {
        let label = format!("Go to {}\u{2019}s question", name(app, &needs.bot));
        actions.push(to(
            k,
            format!("handover-{id}-needs"),
            label,
            &needs.bot,
            &needs.conversation,
        ));
    }
    // The button to the question already leads to the worker's conversation.
    let asked_there = |c: &str| m.needs.as_ref().is_some_and(|n| n.conversation == c);
    if let Some(conversation) = &m.to_conversation
        && !asked_there(conversation)
    {
        let label = format!("Open {to_name}\u{2019}s conversation");
        actions.push(to(
            k,
            format!("handover-{id}-open"),
            label,
            &m.to,
            conversation,
        ));
    }
    if mail::open(&m) {
        let (bot, seq) = (m.from.clone(), m.seq);
        actions.push(
            forms::action(
                k,
                format!("handover-{id}-cancel"),
                "Cancel",
                Kind::Fill,
                true,
                true,
            )
            .label(format!("Cancel: {title}"))
            .on_press(move |app: &mut App| mail::cancel(app, &bot, seq)),
        );
    }
    if !actions.is_empty() {
        out = out.child(foot(actions));
    }
    out
}

/// What is said of a prompt another bot caused while its message is not loaded, or is gone.
/// `None` for a prompt of anything else.
pub(crate) fn unnamed(nonce: &str) -> Option<&'static str> {
    if numbered(nonce, "mail").is_some() {
        Some("A message from another bot")
    } else {
        numbered(nonce, "answer").map(|_| "An answer from another bot")
    }
}

fn asked_title(app: &App, m: &Mail) -> String {
    format!("Asked by {}", name(app, &m.from))
}

fn answered_title(app: &App, m: &Mail) -> String {
    let who = name(app, &m.to);
    match (m.cancelled, mail::failed(m)) {
        (true, _) => format!("You cancelled what {who} was asked"),
        (false, true) => format!("{who} did not answer"),
        (false, false) => format!("{who} answered"),
    }
}

fn came_back(m: &Mail) -> &str {
    m.answer
        .as_deref()
        .or(m.error.as_deref())
        .unwrap_or_default()
}

/// The words of the card of [`prompt`], for a copy that reaches a card that is not built.
/// `None` for a prompt of anything else: it is shown as it was written.
pub(crate) fn plain(app: &App, nonce: &str) -> Option<String> {
    let unnamed = unnamed(nonce)?;
    let Some(m) = carried(nonce).and_then(|seq| of_seq(app, seq)) else {
        return Some(unnamed.to_owned());
    };
    Some(if numbered(nonce, "mail").is_some() {
        format!("{}: {}", asked_title(app, &m), m.text)
    } else {
        format!("{}: {}", answered_title(app, &m), came_back(&m))
    })
}

/// The card that stands where a prompt another bot caused would: a message from one, or the
/// answer of one, a quiet one while its message is not loaded or is gone. `None` for a prompt
/// of anything else.
pub(crate) fn prompt(app: &App, k: &Tokens, id: i64, nonce: &str) -> Option<V> {
    let unnamed = unnamed(nonce)?;
    let Some(m) = carried(nonce).and_then(|seq| of_seq(app, seq)) else {
        return Some(
            card(k, format!("caused-{id}"), unnamed.to_owned())
                .child(words(unnamed, SIZE_UI, LEADING, k.fg_muted)),
        );
    };
    if numbered(nonce, "mail").is_some() {
        let from = name(app, &m.from);
        let title = asked_title(app, &m);
        let tone = if mail::failed(&m) && !m.cancelled {
            Tone::Danger
        } else {
            Tone::Neutral
        };
        let mut out = card(k, format!("asked-{id}"), title.clone()).child(forms::named(
            head(
                k,
                &title,
                // "Done" would stand above what the bot writes in its next turns here.
                Some((
                    match mail::state_word(&m) {
                        "Done" => "Answered",
                        word => word,
                    },
                    tone,
                )),
                Some(conversations::when(m.at_ms, app.now, &app.zone)),
            ),
            vec![words(m.text.clone(), SIZE_UI, LEADING, k.fg)],
        ));
        if m.rest_cancelled {
            out = out.child(small(k, REST_CANCELLED));
        }
        if let Some(conversation) = &m.from_conversation {
            let label = format!("Open {from}\u{2019}s conversation");
            out = out.child(foot(vec![to(
                k,
                format!("asked-{id}-open"),
                label,
                &m.from,
                conversation,
            )]));
        }
        return Some(out);
    }
    let title = answered_title(app, &m);
    let mut out =
        card(k, format!("answered-{id}"), title.clone()).child(head(k, &title, None, None));
    if m.rest_cancelled {
        out = out.child(small(k, REST_CANCELLED));
    }
    let said = came_back(&m);
    out = out.child(answer(
        app,
        k,
        &format!("answered-{id}-answer"),
        "What came back",
        said,
    ));
    Some(out)
}

/// A turn's helpers as one group, a line each that opens to what it did and said. What one is
/// doing now is on the strip over the message box (`crate::helpers`).
pub(crate) fn helpers(
    app: &App,
    cx: &Cx,
    k: &Tokens,
    id: i64,
    parts: &[Part],
    live: bool,
    room: f32,
) -> V {
    let list = chat::helpers(parts);
    let going = |h: &chat::Helper| h.ok.is_none() && live;
    let failed = list.iter().filter(|h| h.ok == Some(false)).count();
    let working = list.iter().any(going);
    let title = match list.len() {
        1 => "1 helper".to_owned(),
        n => format!("{n} helpers"),
    };
    let state = if working {
        ("Working".to_owned(), Tone::Neutral)
    } else if failed > 0 {
        (format!("{failed} failed"), Tone::Danger)
    } else if list.iter().any(|h| h.ok.is_none()) {
        ("Not finished".to_owned(), Tone::Neutral)
    } else {
        ("Done".to_owned(), Tone::Neutral)
    };
    let label = format!("{title}: {}", state.0);
    let out = card(k, format!("helpers-{id}"), label.clone());
    let head = head(k, &title, Some((&state.0, state.1)), None);
    let mut lines = Vec::with_capacity(list.len());
    for (i, h) in list.iter().enumerate() {
        let word = match h.ok {
            Some(true) => "Done",
            Some(false) => "Failed",
            None if live => "Working",
            None => "Not finished",
        };
        let line = format!("{}: {word}", cut(h.task.lines().next().unwrap_or_default()));
        let ink = if h.ok == Some(false) { k.danger } else { k.fg };
        lines.push(disclosure(
            app,
            k,
            &format!("helper-{id}-{i}"),
            &line,
            SPACE_0,
            vec![words(line.clone(), SIZE_UI, LEADING, ink)],
            || {
                let mut inside: Vec<V> = h
                    .calls
                    .iter()
                    .map(|c| crate::view::call_row(app, cx, c, false, live, room, k))
                    .collect();
                if let Some(said) = &h.answer {
                    inside.push(words(said.clone(), SIZE_UI, LEADING, k.fg));
                }
                if inside.is_empty() {
                    inside.push(small(k, "Nothing to show yet."));
                }
                inside
            },
            |_| {},
        ));
    }
    // The strip has a line for each that is at work: here they are one press away, not said twice.
    if working && app.at_work().is_some_and(|i| !i.agents.is_empty()) {
        let key = format!("helpers-{id}-all");
        return out.child(disclosure(
            app,
            k,
            &key,
            &label,
            SPACE_0,
            vec![head],
            || lines,
            |_| {},
        ));
    }
    out.child(head).children(lines)
}

#[cfg(test)]
mod tests {
    use super::carried;

    #[test]
    fn only_a_number_after_the_prefix_makes_a_prompt_another_bots() {
        assert_eq!(carried("mail-3"), Some(3));
        assert_eq!(carried("answer-12"), Some(12));
        for nonce in ["mail-+5", "answer--5", "mail-draft", "mail-"] {
            assert_eq!(carried(nonce), None, "{nonce}");
        }
    }
}
