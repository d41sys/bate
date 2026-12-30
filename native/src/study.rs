//! Start Study on a Brief card of Today: what the service would hand to the Study bot is shown
//! before anything starts. The service builds it from the card it stored; here are only the
//! topic as the person may change it, what they add, and whether the summary goes too.

use crate::addons;
use crate::app::{App, COMPOSER};
use crate::brief;
use crate::controls::words;
use crate::forms::{self, Kind};
use crate::times;
use crate::tokens::*;
use proto::brief::BriefCard;
use serde::Deserialize;
use serde_json::json;
use weft::{Align, Cx, El, col, row};

type V = El<App>;

/// The card whose study is being looked at.
#[derive(Debug, Clone, PartialEq)]
pub struct Open {
    bot: String,
    brief: String,
}

impl Open {
    fn key(&self, what: &str) -> String {
        format!("study:{}:{}:{what}", self.bot, self.brief)
    }

    fn fields(&self) -> serde_json::Value {
        json!({"bot": self.bot, "brief": self.brief})
    }
}

const ADD: &str = "study:add";

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Preview {
    source_name: String,
    card_id: String,
    card_at_ms: i64,
    topic: Option<String>,
    topic_held: Option<String>,
    snippet: Option<String>,
    snippet_cut: bool,
    snippet_held: Option<String>,
    needs_study_bot: bool,
    blockers: Vec<String>,
    notes: Vec<String>,
    deeptutor: String,
    folder: String,
    started: Option<Started>,
}

#[derive(Debug, Deserialize)]
struct Started {
    bot: String,
    conversation: String,
}

/// Asks what would be handed over for the open card.
fn ask(app: &mut App, open: &Open) -> Vec<String> {
    let key = open.key("preview");
    app.state.pages.saves.clear(&key);
    app.state.run(&key, "preview_study", open.fields(), &[])
}

/// Today is shown again: what the panel says may have changed in Settings meanwhile.
pub fn enter(app: &mut App) -> Vec<String> {
    match app.study.clone() {
        Some(open) => ask(app, &open),
        None => Vec::new(),
    }
}

/// A started study is opened, and a Study bot just added is asked about. Run after every line
/// taken in.
pub fn after_lines(app: &mut App) {
    let Some(open) = app.study.clone() else {
        return;
    };
    if app.state.pages.saves.output(ADD).is_some() {
        app.state.pages.saves.forget_output(ADD);
        let lines = ask(app, &open);
        app.send_all(lines);
    }
    let start = open.key("start");
    let started =
        (app.state.pages.saves.output(&start)).and_then(|out| Started::deserialize(out).ok());
    if let Some(started) = started {
        app.state.pages.saves.forget_output(&start);
        close(app);
        if app.screen == crate::app::Screen::Today {
            app.open_conversation(&started.bot, &started.conversation);
        }
    }
}

fn close(app: &mut App) {
    if let Some(open) = app.study.take() {
        app.forms.forget_prefix(&open.key(""));
        for what in ["preview", "start"] {
            app.state.pages.saves.forget_output(&open.key(what));
            app.state.pages.saves.clear(&open.key(what));
        }
        app.state.pages.saves.clear(ADD);
    }
}

fn show(app: &mut App, open: Open) {
    close(app);
    app.study = Some(open.clone());
    let lines = ask(app, &open);
    app.send_all(lines);
}

/// `card`, as Today draws it, with what Study offers for it.
pub fn offer(cx: &Cx, app: &App, k: &Tokens, card: &BriefCard, main: bool) -> V {
    let drawn = |start| brief::card(cx, app, k, "today-brief", card, start, main);
    let Some(bot) = app.state.bots.iter().find(|b| b.id == card.bot) else {
        return drawn(None);
    };
    if bot.agent.is_some() {
        return drawn(None).child(addons::small(
            k,
            &format!(
                "Study takes Briefs of Bate's own engine only, and {} runs an installed agent.",
                bot.name
            ),
        ));
    }
    let open = Open {
        bot: card.bot.clone(),
        brief: card.id.clone(),
    };
    if app.study.as_ref() == Some(&open) {
        return drawn(None).child(panel(cx, app, k, open));
    }
    let id = format!("today-study-{}-{}", card.bot, card.id);
    drawn(Some(
        forms::action(k, id, "Start Study", Kind::Ghost, true, true)
            .on_press(move |app: &mut App| show(app, open.clone())),
    ))
}

fn panel(cx: &Cx, app: &App, k: &Tokens, open: Open) -> V {
    let saves = &app.state.pages.saves;
    let mut out = col()
        .key("today-study-panel")
        .shrink(0.0)
        .pad(SPACE_3)
        .gap(PART_GAP)
        .radius(RADIUS_M)
        .fill(k.tile_fill());
    let cancel = || {
        forms::action(k, "today-study-cancel", "Cancel", Kind::Ghost, true, true).on_press(close)
    };
    let asked = open.key("preview");
    let preview = saves.output(&asked).map(Preview::deserialize);
    let p = match preview {
        Some(Ok(p)) => p,
        other => {
            let why = match other {
                Some(Err(e)) => Some(e.to_string()),
                _ => saves.error(&asked).map(str::to_owned),
            };
            out = out.child(match why {
                Some(why) => forms::error(k, &why),
                None => addons::small(k, "Loading…"),
            });
            return out.child(forms::actions(vec![cancel()]));
        }
    };
    let when = times::day_time(&app.zone, p.card_at_ms, app.now);
    out = out.child(forms::named(
        words("What Study gets", SIZE_UI, LEADING, k.fg),
        vec![addons::small(
            k,
            &format!(
                "From {}, card {} of {when}. Its actions, with their words and arguments, are \
                 not handed over. Its summary goes only if you add it.",
                p.source_name, p.card_id
            ),
        )],
    ));
    if let Some(Started { bot, conversation }) = p.started {
        out = out.child(addons::small(
            k,
            "A study of this Brief was already started.",
        ));
        let go = forms::action(k, "today-study-open", "Open", Kind::Primary, true, true)
            .on_press_with(move |app: &mut App, act| {
                close(app);
                app.open_conversation(&bot, &conversation);
                act.focus(COMPOSER);
            });
        return out.child(forms::actions(vec![cancel(), go]));
    }
    let topic_key = open.key("topic");
    let saved = p.topic.clone().unwrap_or_default();
    let held = |why: &Option<String>| why.as_ref().map(|why| addons::small(k, why));
    out = out.child(
        col()
            .gap(NAME_GAP)
            .child(words("Topic", SIZE_UI, LEADING, k.fg))
            .child(forms::field(app, k, &topic_key, "Topic", &saved).build(cx))
            .children(held(&p.topic_held))
            .child(addons::small(
                k,
                "A title can still carry words from mail or your calendar. What is in the Topic \
                 field is sent as shown.",
            )),
    );
    let snippet_key = open.key("snippet");
    let added = app.forms.is_open(&snippet_key);
    if let Some(snippet) = &p.snippet {
        let toggled = snippet_key.clone();
        let added_words = col()
            .gap(SPACE_2)
            .child(row().align(Align::Center).gap(SPACE_2).child(forms::switch(
                k,
                snippet_key.clone(),
                "Add the card's summary",
                added,
                true,
                move |app: &mut App| app.forms.toggle(&toggled),
            )))
            .child(addons::small(
                k,
                match (added, p.snippet_cut) {
                    (true, false) => {
                        "Study gets this text too, as shown, marked as untrusted text of the card:"
                    }
                    (true, true) => {
                        "Study gets the start of the summary too, as shown, marked as untrusted \
                         text of the card:"
                    }
                    (false, false) => "Not handed over. Switched on, Study gets this text:",
                    (false, true) => {
                        "Not handed over. Switched on, Study gets this start of the summary:"
                    }
                },
            ))
            .child(
                col()
                    .pad(SPACE_3)
                    .radius(RADIUS_M)
                    .fill(k.bg_field)
                    .child(words(snippet, SIZE_UI, LEADING, k.fg)),
            );
        out = out.child(added_words);
    }
    out = out.children(held(&p.snippet_held));
    let snippet = p.snippet.filter(|_| added);
    let focus_key = open.key("focus");
    let proposes = format!(
        "Study proposes a new note in the {} folder of your vault. Nothing is written until you \
         approve it.",
        p.folder
    );
    let says = [&proposes, &p.deeptutor].into_iter().chain(&p.notes);
    out = out
        .child(
            col()
                .gap(NAME_GAP)
                .child(words("What to focus on (optional)", SIZE_UI, LEADING, k.fg))
                .child(forms::area(app, k, &focus_key, "What to focus on", "", 2).build(cx)),
        )
        .child(
            col()
                .gap(NAME_GAP)
                .children(says.map(|says| addons::small(k, says))),
        );
    for why in &p.blockers {
        out = out.child(forms::error(k, why));
    }
    let start_key = open.key("start");
    for why in [saves.error(&start_key), saves.error(ADD)]
        .into_iter()
        .flatten()
    {
        out = out.child(forms::error(k, why));
    }
    let topic = app.forms.value(&topic_key, &saved).trim().to_owned();
    let ready = p.blockers.is_empty() && !topic.is_empty() && !saves.busy(&start_key);
    let mut buttons = Vec::new();
    if p.needs_study_bot {
        buttons.push(
            forms::action(
                k,
                "today-study-add",
                "Add the Study bot",
                Kind::Fill,
                true,
                !saves.busy(ADD),
            )
            .on_press(|app: &mut App| {
                if !app.state.pages.saves.busy(ADD) {
                    app.run(ADD, "add_study_bot", json!({}), &[]);
                }
            }),
        );
    }
    let at = open.clone();
    buttons.push(
        forms::action(
            k,
            "today-study-start",
            "Start Study",
            Kind::Primary,
            true,
            ready,
        )
        .on_press(move |app: &mut App| {
            let key = at.key("start");
            if !ready || app.state.pages.saves.busy(&key) {
                return;
            }
            let mut fields = at.fields();
            fields["topic"] = json!(topic);
            if let Some(focus) = app.forms.typed(&at.key("focus")) {
                fields["focus"] = json!(focus);
            }
            if let Some(snippet) = &snippet {
                fields["snippet"] = json!(snippet);
            }
            app.run(&key, "start_study", fields, &[]);
        }),
    );
    buttons.insert(0, cancel());
    out.child(forms::actions(buttons))
}
