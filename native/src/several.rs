//! The page Ask several bots: one question goes to two to four bots, each in a new chat of its
//! own, and their answers grow side by side. A bot sees no other bot's answer. What was asked
//! stays in `State::several`, so that leaving the page stops nothing.

use crate::app::{App, COMPOSER};
use crate::controls::{self, words};
use crate::forms::{self, Kind};
use crate::state::{Asking, Bot};
use crate::tokens::*;
use crate::view::avatar;
use crate::{addons, ask, chat, pages, times};
use serde_json::json;
use weft::{Align, Cx, Edges, El, Role, col, el, row};

type V = El<App>;

const TEXT: &str = "several:text";
const MIN_BOTS: usize = 2;
const MAX_BOTS: usize = 4;
/// The narrowest an answer is read in.
const COLUMN_W: f32 = 280.0;

/// What the page asks for, before it is asked.
#[derive(Debug, Default)]
pub struct Form {
    ticked: Vec<String>,
}

pub fn view(app: &App, cx: &Cx, k: &Tokens) -> V {
    let asked = !app.state.several.is_empty();
    let trailing = match asked {
        true => vec![
            forms::action(
                k,
                "several-new",
                "Ask something else",
                Kind::Fill,
                true,
                true,
            )
            .on_press_with(|app: &mut App, act| {
                app.state.several.clear();
                act.focus(TEXT);
            }),
        ],
        false => Vec::new(),
    };
    let header = pages::header(
        app,
        cx,
        k,
        pages::page_title(k, "Ask several bots"),
        pages::line(k, "Each answers in a new chat of its own."),
        trailing,
        None,
    );
    let (content, wide) = match asked {
        true => answers(app, cx, k),
        false => (form(app, cx, k), THREAD_W),
    };
    let page = forms::page("several-page", wide, content.pad_xy(0.0, SPACE_2));
    col().grow(1.0).h(0.0).child(header).child(page)
}

/// The bots that are ticked and can still be asked.
fn chosen(app: &App) -> Vec<String> {
    (app.state.bots.iter())
        .filter(|bot| !bot.paused && app.several.ticked.contains(&bot.id))
        .map(|bot| bot.id.clone())
        .collect()
}

fn ready(app: &App) -> bool {
    (MIN_BOTS..=MAX_BOTS).contains(&chosen(app).len())
        && !app.forms.value(TEXT, "").trim().is_empty()
}

fn send(app: &mut App) {
    if !ready(app) {
        return;
    }
    let text = app.forms.value(TEXT, "").trim().to_owned();
    if !app.may_send(&text) {
        return;
    }
    let bots = (chosen(app).into_iter())
        .map(|bot| (bot, app.nonce()))
        .collect();
    app.forms.forget(TEXT);
    let lines = app.state.ask_several(text, bots);
    app.send_all(lines);
}

fn form(app: &App, cx: &Cx, k: &Tokens) -> V {
    let many = chosen(app).len();
    let rows = (app.state.bots.iter())
        .map(|bot| choice(app, k, bot, many >= MAX_BOTS))
        .collect::<Vec<_>>();
    let says = match many {
        _ if app.state.bots.len() < MIN_BOTS => "This needs two bots. Make another one with ⌘N.",
        0 | 1 => "Tick two to four bots.",
        _ => "",
    };
    col()
        .gap(SPACE_5)
        .child(
            forms::area(app, k, TEXT, "Your question", "", 4)
                .placeholder("What do you want to ask them?")
                .on_submit(|app: &mut App, _| send(app))
                .build(cx),
        )
        .child(forms::section(
            k,
            "several-bots",
            "Bots",
            col()
                .pad(SPACE_2)
                .radius(RADIUS_L)
                .fill(k.bg_card)
                .children(rows),
        ))
        .child(
            (row().gap(SPACE_3).align(Align::Center))
                .child(
                    forms::action(k, "several-go", "Ask", Kind::Primary, true, ready(app))
                        .on_press(send),
                )
                .children((!says.is_empty()).then(|| addons::small(k, says))),
        )
}

/// The model a bot answers with, in the words of its agent.
fn model(bot: &Bot) -> String {
    let chosen = bot.chosen_model();
    let named = (bot.offered())
        .and_then(|offered| offered.models.iter().find(|m| m.value == chosen))
        .map_or(chosen, |m| m.name.as_str());
    match named {
        "" => "The app's model".to_owned(),
        named => named.to_owned(),
    }
}

fn choice(app: &App, k: &Tokens, bot: &Bot, full: bool) -> V {
    let on = !bot.paused && app.several.ticked.contains(&bot.id);
    let off = bot.paused || (full && !on);
    let under = match bot.paused {
        true => "Paused: it answers nothing until it is resumed".to_owned(),
        false => model(bot),
    };
    let id = bot.id.clone();
    let line = controls::button(k, format!("several-bot-{}", bot.id), &bot.name, off)
        .role(Role::Checkbox)
        .checked(on)
        .opacity(1.0)
        .w_full()
        .pad(SPACE_2)
        .radius(RADIUS_L - SPACE_2)
        .gap(SPACE_2)
        .child(
            row()
                .gap(SPACE_2)
                .align(Align::Center)
                .w(0.0)
                .grow(1.0)
                .opacity(if off { 0.5 } else { 1.0 })
                .child(crate::sheet::checkbox(k, on))
                .child(avatar(bot, AVATAR, k))
                .child(
                    forms::named(
                        words(&bot.name, SIZE_UI, LEADING, k.fg),
                        vec![addons::small(k, &under)],
                    )
                    .w(0.0)
                    .grow(1.0),
                ),
        );
    match off {
        true => line,
        false => line.hover_fill(k.bg_hover).on_press(move |app: &mut App| {
            let ticked = &mut app.several.ticked;
            match ticked.iter().position(|of| *of == id) {
                Some(at) => drop(ticked.remove(at)),
                None => ticked.push(id.clone()),
            }
        }),
    }
}

/// The question, and under it the answers: as many beside each other as can be read.
fn answers(app: &App, cx: &Cx, k: &Tokens) -> (V, f32) {
    let all = &app.state.several;
    let have = cx.size().0 - crate::view::side_taken(cx) - 2.0 * SPACE_5;
    let fit = ((have + SPACE_3) / (COLUMN_W + SPACE_3)).floor().max(1.0) as usize;
    // Four in two rows of two, and not three and one.
    let beside = match all.len() {
        4 if fit == 3 => 2,
        many => fit.min(many),
    };
    let wide = match beside {
        1 => THREAD_W,
        many => THREAD_W.max(many as f32 * (THREAD_W / 2.0)),
    };
    // Only one button of a page is the main one: the first question's.
    let mut main = true;
    let columns: Vec<V> = (all.iter())
        .map(|asking| column(app, cx, k, asking, &mut main))
        .collect();
    let mut rows = Vec::new();
    let mut columns = columns.into_iter().peekable();
    while columns.peek().is_some() {
        let mut line: Vec<V> = columns.by_ref().take(beside).collect();
        // A last row that is not full keeps the width of the others.
        line.resize_with(beside, || el().w(0.0).grow(1.0));
        rows.push(row().gap(SPACE_3).align(Align::Start).children(line));
    }
    let question = words(&app.state.several_text, SIZE_UI, LEADING, k.fg)
        .key("several-question")
        .weight(WEIGHT_STRONG);
    let content = col()
        .gap(SPACE_4)
        .child(question)
        .child(col().gap(SPACE_3).children(rows));
    (content, wide)
}

fn column(app: &App, cx: &Cx, k: &Tokens, asking: &Asking, main: &mut bool) -> V {
    let bot = app.state.bots.iter().find(|bot| bot.id == asking.bot);
    let name = bot.map_or("A removed bot", |bot| bot.name.as_str());
    let took = asking.items().iter().find_map(|item| match item {
        chat::Item::User(said) => said.took,
        _ => None,
    });
    let under: Vec<String> = (bot.map(model).into_iter())
        .chain(took.map(times::took))
        .collect();
    let head = (row().gap(SPACE_2).align(Align::Center))
        .children(bot.map(|bot| avatar(bot, AVATAR, k)))
        .child(
            forms::named(
                words(name, SIZE_UI, LEADING, k.fg).weight(WEIGHT_STRONG),
                vec![addons::small(k, &under.join(", "))],
            )
            .w(0.0)
            .grow(1.0),
        );
    let mut body = Vec::new();
    let mut steps = 0;
    for item in asking.items() {
        match item {
            chat::Item::Reply { id, text } => body.push(crate::view::reply(app, cx, *id, text)),
            chat::Item::Tool(_) => steps += 1,
            chat::Item::Ended { reason, error, .. } if reason == "aborted" && error.is_none() => {
                body.push(addons::small(k, "Stopped."));
            }
            chat::Item::Ended { reason, error, .. } => {
                let why = error.as_deref().unwrap_or(reason);
                body.push(forms::error(k, &format!("The reply failed: {why}")));
            }
            _ => {}
        }
    }
    let questions = (app.state.attention.iter().flatten())
        .filter(|item| {
            item.bot == asking.bot && asking.conversation.as_ref() == Some(&item.conversation)
        })
        .flat_map(|item| &item.questions);
    let at = (asking.conversation.clone()).map(|chat| (asking.bot.clone(), chat));
    let questions: Vec<V> = questions
        .map(|q| {
            ask::card(cx, app, q, at.clone(), false, std::mem::take(main), k)
                .pad_edges(Edges::all(0.0))
        })
        .collect();
    let doing = match (&asking.error, asking.running()) {
        (Some(_), _) => None,
        _ if !questions.is_empty() => None,
        (None, true) => Some(match steps {
            0 => "Working…".to_owned(),
            1 => "Working, 1 step so far…".to_owned(),
            many => format!("Working, {many} steps so far…"),
        }),
        (None, false) if asking.queued => Some(format!(
            "{name} is at work in another chat and answers after that."
        )),
        (None, false) if asking.items().is_empty() => Some("Starting…".to_owned()),
        _ => None,
    };
    let answer: Vec<&str> = (asking.items().iter())
        .filter_map(|item| match item {
            chat::Item::Reply { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    let id = &asking.bot;
    let mut foot = Vec::new();
    if let Some(chat) = asking.conversation.clone() {
        let bot = asking.bot.clone();
        foot.push(
            forms::action(
                k,
                format!("several-open-{id}"),
                "Go on here",
                Kind::Fill,
                true,
                true,
            )
            .on_press_with(move |app: &mut App, act| {
                app.open_conversation(&bot, &chat);
                act.focus(COMPOSER);
            }),
        );
    }
    if asking.running() {
        let bot = asking.bot.clone();
        foot.push(
            forms::action(
                k,
                format!("several-stop-{id}"),
                "Stop",
                Kind::Fill,
                true,
                true,
            )
            .on_press(move |app: &mut App| {
                let key = format!("several:stop:{bot}");
                app.run(&key, "abort", json!({"bot": bot}), &[]);
            }),
        );
    } else if !answer.is_empty() {
        let words = answer.join("\n\n");
        foot.push(
            forms::action(
                k,
                format!("several-copy-{id}"),
                "Copy",
                Kind::Fill,
                true,
                true,
            )
            .on_press_with(move |_: &mut App, act| act.copy(words.clone())),
        );
    }
    let failed = app.state.pages.saves.error(&format!("several:stop:{id}"));
    col()
        .key(format!("several-{id}"))
        .w(0.0)
        .grow(1.0)
        .gap(SPACE_3)
        .pad(SPACE_4)
        .radius(RADIUS_L)
        .fill(k.bg_card)
        .child(head)
        .children(body)
        .children(questions)
        .children(doing.map(|says| addons::small(k, &says).key(format!("several-doing-{id}"))))
        .children(asking.error.as_deref().map(|why| forms::error(k, why)))
        .children(failed.map(|why| forms::error(k, why)))
        .children((!foot.is_empty()).then(|| row().gap(SPACE_2).children(foot)))
}
