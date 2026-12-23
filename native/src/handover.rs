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
use weft::{Align, El, Role, col, wrap_row};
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

/// The number of the message a prompt of this nonce carries: `<kind>-<number>`.
fn numbered(nonce: &str, kind: &str) -> Option<i64> {
    nonce.strip_prefix(kind)?.strip_prefix('-')?.parse().ok()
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
        .gap(SPACE_1)
        .pad_xy(SPACE_3, SPACE_2)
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

/// How a handover stands, from its message when the service has one, else from its call.
fn stands(mail: Option<&Mail>, call: &Call, live: bool, asked: bool) -> (&'static str, Tone) {
    if let Some(m) = mail {
        let word = mail::state_word(m);
        let tone = if m.needs.is_some() {
            Tone::Warning
        } else if mail::failed(m) && !m.cancelled {
            Tone::Danger
        } else {
            Tone::Neutral
        };
        return (word, tone);
    }
    match (call.is_error, &call.output) {
        // The service sent nothing: the engine says why.
        (Some(true), _) => ("Refused", Tone::Danger),
        (_, Some(_)) => ("Done", Tone::Neutral),
        _ if live && asked => ("Waiting for your approval", Tone::Warning),
        _ if live => ("Sending", Tone::Neutral),
        _ => ("Not sent", Tone::Neutral),
    }
}

/// What the handover has used, and what its limit can do.
fn cost(app: &App, k: &Tokens, m: &Mail) -> Vec<V> {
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
            format!(
                "The limit cannot stop {} part way: it runs an installed agent.",
                name(app, &m.to)
            ),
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
    let (word, tone) = stands(mail.as_ref(), call, live, asked);
    let title = format!("Asked {to_name}");
    let id = call.id;
    let when = mail
        .as_ref()
        .map(|m| conversations::when(m.at_ms, app.now, &app.zone));
    let mut out = card(k, format!("handover-{id}"), format!("{title}: {word}"))
        .child(head(k, &title, Some((word, tone)), when))
        .child(words(cut(&task), SIZE_UI, LEADING, k.fg));
    let Some(m) = mail else {
        if call.is_error == Some(true)
            && let Some(why) = &call.output
        {
            out = out.child(addons::small_error(
                k,
                why.strip_prefix("error: ").unwrap_or(why),
            ));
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
        let (tool, args) =
            call_words::own_name(&step.tool, &step.args).unwrap_or((&step.tool, &step.args));
        let doing = Call {
            tool: tool.to_owned(),
            args: args.clone(),
            ..Call::default()
        };
        out = out.child(small(k, format!("Now: {}", call_words::doing(&doing))));
    }
    if let Some(check) = &m.check {
        out = out.child(mail::check_of(app, k, m.seq, check));
    }
    if m.state == "answered" {
        out = if m.cancelled {
            out.child(small(k, "You cancelled it."))
        } else if mail::failed(&m) {
            let why = m.error.as_deref().unwrap_or_default();
            out.child(addons::small_error(k, &format!("No answer: {why}")))
        } else {
            let said = m.answer.as_deref().unwrap_or_default();
            out.child(answer(
                app,
                k,
                &format!("handover-{id}-answer"),
                "Answer",
                said,
            ))
        };
    }
    out = out.children(cost(app, k, &m));
    if let Some(why) = mail::refusal(app, m.seq) {
        out = out.child(addons::small_error(k, why));
    }
    let mut actions = Vec::new();
    if let Some(needs) = &m.needs {
        let label = format!("Answer {}", name(app, &needs.bot));
        actions.push(to(
            k,
            format!("handover-{id}-needs"),
            label,
            &needs.bot,
            &needs.conversation,
        ));
    }
    if let Some(conversation) = &m.to_conversation {
        let label = format!("Open {to_name}\u{2019}s conversation");
        actions.push(to(
            k,
            format!("handover-{id}-open"),
            label,
            &m.to,
            conversation,
        ));
    }
    if m.state != "answered" {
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
        out = out.child(forms::actions(actions).pad_xy(0.0, SPACE_1));
    }
    out
}

/// The card that stands where a prompt another bot caused would: a message from one, or the
/// answer of one. `None` for a prompt of anything else.
pub(crate) fn prompt(app: &App, k: &Tokens, id: i64, nonce: &str) -> Option<V> {
    if let Some(seq) = numbered(nonce, "mail") {
        let m = of_seq(app, seq)?;
        let from = name(app, &m.from);
        let title = format!("Asked by {from}");
        let tone = if mail::failed(&m) && !m.cancelled {
            Tone::Danger
        } else {
            Tone::Neutral
        };
        let mut out = card(k, format!("asked-{id}"), title.clone())
            .child(head(
                k,
                &title,
                Some((mail::state_word(&m), tone)),
                Some(conversations::when(m.at_ms, app.now, &app.zone)),
            ))
            .child(words(m.text.clone(), SIZE_UI, LEADING, k.fg));
        if let Some(conversation) = &m.from_conversation {
            let label = format!("Open {from}\u{2019}s conversation");
            out = out.child(forms::actions(vec![to(
                k,
                format!("asked-{id}-open"),
                label,
                &m.from,
                conversation,
            )]));
        }
        return Some(out);
    }
    let m = of_seq(app, numbered(nonce, "answer")?)?;
    let who = name(app, &m.to);
    let title = match (m.cancelled, mail::failed(&m)) {
        (true, _) => format!("You cancelled what {who} was asked"),
        (false, true) => format!("{who} did not answer"),
        (false, false) => format!("{who} answered"),
    };
    let mut out =
        card(k, format!("answered-{id}"), title.clone()).child(head(k, &title, None, None));
    let said = m
        .answer
        .as_deref()
        .or(m.error.as_deref())
        .unwrap_or_default();
    out = out.child(answer(
        app,
        k,
        &format!("answered-{id}-answer"),
        "What came back",
        said,
    ));
    Some(out)
}

/// A turn's helpers as one group, a line each that opens to what it did and said.
pub(crate) fn helpers(app: &App, k: &Tokens, id: i64, parts: &[Part], live: bool, room: f32) -> V {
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
    let mut out = card(k, format!("helpers-{id}"), format!("{title}: {}", state.0)).child(head(
        k,
        &title,
        Some((&state.0, state.1)),
        None,
    ));
    for (i, h) in list.iter().enumerate() {
        let word = match h.ok {
            Some(true) => "Done",
            Some(false) => "Failed",
            None if live => "Working",
            None => "Not finished",
        };
        let line = format!("{}: {word}", cut(h.task.lines().next().unwrap_or_default()));
        let newest = h
            .calls
            .last()
            .filter(|_| going(h))
            .map(|c| format!("Now: {}", call_words::doing(c)));
        let ink = if h.ok == Some(false) { k.danger } else { k.fg };
        out = out.child(disclosure(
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
                    .map(|c| crate::view::call_row(app, c, false, live, room, k))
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
        if let Some(newest) = newest {
            out = out.child(small(k, newest));
        }
    }
    out
}
