//! Ready-made jobs: the recipes offered where there is nothing yet (a conversation with nothing
//! said, an empty Today), one line each. The first press opens what installing one allows, the
//! second installs it. A job the bot has is not offered.

use crate::app::{App, Screen};
use crate::controls::words;
use crate::forms::{self, Kind};
use crate::plugins::{self, Recipe, RecipesListed};
use crate::resource::Resource;
use crate::state::Bot;
use crate::tokens::*;
use weft::{Align, Cx, El, Role, col, row, wrap_row};

type V = El<App>;

/// The recipes, each with the bots that have it.
pub const LISTED: &str = "jobs:recipes";
const INSTALL: &str = "jobs:install";
const BOT_FIELD: &str = "jobs:bot";
const ANSWER: &str = "jobs:answer";
const CHAT_FIELD: &str = "jobs:chat";
const PICKS: &str = "jobs:read";

#[derive(Debug, Default)]
pub struct Page {
    /// The job whose terms are shown, and the bot they are about: its chats are the ones read.
    open: Option<(String, String)>,
    /// The bot it goes to where no conversation says (Today).
    bot: String,
    /// What was said once one was installed, and to which bot.
    done: Option<(String, String)>,
    /// The job and the bot the running install is for.
    installing: Option<(String, String)>,
}

pub fn resource() -> Resource {
    Resource::new(
        LISTED,
        "list_recipes",
        serde_json::json!({}),
        &["routines_changed", "bots_changed"],
    )
}

/// Called as the window takes in what the service said: where jobs are offered, they are read,
/// and an install that went is said.
pub fn sync(app: &mut App) {
    if app.screen.of_bot()
        && app.state.open.is_some()
        && crate::starters::fresh(app)
        && !app.state.pages.is_watched(LISTED)
    {
        app.watch(resource());
    }
    if app.state.pages.saves.saved(INSTALL) {
        let said = app
            .state
            .pages
            .saves
            .output(INSTALL)
            .map(plugins::installed_notice);
        app.state.pages.saves.edit(INSTALL);
        let installed = app.jobs.installing.take();
        // The terms of another job may be open by now.
        if app.jobs.open == installed {
            close(app);
        }
        app.jobs.done = installed.map(|(_, bot)| bot).zip(said);
    }
}

fn small(k: &Tokens, said: &str) -> V {
    words(said, SIZE_SMALL, LEADING_SMALL, k.fg_muted)
}

/// What the person should know before the second press, besides what it may read.
fn terms(recipe: &Recipe, bot: &str) -> Vec<String> {
    let mut said = recipe.uses();
    if recipe.schedule.is_none() && recipe.watch.is_none() {
        said.push("It has no schedule: you run it from Routines.".to_owned());
    }
    said.extend(recipe.after_miss(bot).map(str::to_owned));
    said.extend(recipe.allows());
    said
}

/// Closes the terms that are open, with what was typed under them.
pub fn close(app: &mut App) {
    app.jobs.open = None;
    app.forms.set(ANSWER, "");
    app.forms.forget(CHAT_FIELD);
    app.forms.forget_prefix(PICKS);
}

fn install(app: &mut App, bot: &str, recipe: &str, grant: &[String], send: bool) {
    if app.state.pages.saves.busy(INSTALL) {
        return;
    }
    let Ok(mut fields) = plugins::install_recipe_fields(bot, recipe, grant) else {
        return;
    };
    let answer = app.forms.value(ANSWER, "").trim();
    if !answer.is_empty() {
        fields["answer"] = serde_json::json!(answer);
    }
    if send {
        plugins::add_chat(app, CHAT_FIELD, bot, &mut fields);
    }
    app.jobs.installing = Some((recipe.to_owned(), bot.to_owned()));
    app.jobs.done = None;
    app.state.pages.saves.edit(INSTALL);
    app.run(INSTALL, "install_recipe", fields, &[LISTED]);
}

/// The jobs to offer: in `bot`'s conversation those it has not; on Today (`None`) those no bot
/// has, with the bot to be chosen. `None` when there is nothing to say.
pub fn view(app: &App, cx: &Cx, k: &Tokens, bot: Option<&str>) -> Option<V> {
    let listed: RecipesListed = app.state.pages.value(LISTED)?;
    let mut offered: Vec<(&Recipe, String)> = Vec::new();
    let mut unable: Vec<&str> = Vec::new();
    for recipe in &listed.recipes {
        let had = match bot {
            Some(bot) => recipe.installed.iter().any(|b| b == bot),
            None => !recipe.installed.is_empty(),
        };
        if had {
            continue;
        }
        let can = |id: &str| !recipe.unable.iter().any(|b| b == id);
        // The conversation's bot, or on Today the chosen one, or the first that can.
        let to = match bot {
            Some(bot) => Some(bot.to_owned()).filter(|b| can(b)),
            None => bot_for(app, &app.jobs.bot, |b| can(&b.id)).map(|b| b.id.clone()),
        };
        match to {
            Some(to) => offered.push((recipe, to)),
            None => unable.push(&recipe.name),
        }
    }
    let done = app
        .jobs
        .done
        .as_ref()
        .filter(|(on, _)| bot.is_none_or(|b| b == on));
    if offered.is_empty() && unable.is_empty() && done.is_none() {
        return None;
    }
    let mut list = col()
        .key("jobs")
        .role(Role::Group)
        .label("Ready-made jobs")
        .shrink(0.0)
        .gap(SPACE_2);
    if !offered.is_empty() || !unable.is_empty() {
        list = list.child(small(k, "Ready-made jobs").role(Role::Heading));
    }
    for (recipe, to) in offered {
        list = list.child(job(app, cx, k, recipe, &to, bot.is_none()));
    }
    if !unable.is_empty() {
        let need = if unable.len() == 1 { "needs" } else { "need" };
        let said = format!(
            "{} {need} a bot on Bate's own engine.",
            plugins::listed_names(&unable)
        );
        list = list.child(small(k, &said));
    }
    if let Some((on, said)) = done {
        let mut line = row()
            .key("jobs-done")
            .gap(SPACE_3)
            .align(Align::Center)
            .child(small(k, said).w(0.0).grow(1.0));
        let on = on.clone();
        line = line.child(
            forms::action(k, "jobs-open", "Open routines", Kind::Fill, true, true).on_press(
                move |app: &mut App| {
                    app.open(&on);
                    app.go(Screen::Routines);
                },
            ),
        );
        list = list.child(line);
    }
    if let Some(why) = app.state.pages.saves.error(INSTALL) {
        list = list.child(forms::error(k, why).key("jobs-error"));
    }
    Some(list)
}

/// The bot for what Today offers, where no conversation says which: the `chosen` one, or the first
/// that can.
pub(crate) fn bot_for<'a>(
    app: &'a App,
    chosen: &str,
    can: impl Fn(&Bot) -> bool,
) -> Option<&'a Bot> {
    let bots = &app.state.bots;
    (bots.iter())
        .find(|b| b.id == chosen && can(b))
        .or_else(|| bots.iter().find(|b| can(b)))
}

/// The choice of that bot: the words before it, and those a screen reader says.
#[allow(clippy::too_many_arguments)]
pub(crate) fn bot_choice(
    app: &App,
    cx: &Cx,
    k: &Tokens,
    key: &str,
    (says, label): (&str, &str),
    bots: &[(&str, &str)],
    bot: &str,
    pick: impl Fn(&mut App, &str) + 'static,
) -> V {
    row()
        .gap(SPACE_2)
        .align(Align::Center)
        .child(small(k, says))
        .child(forms::select(app, cx, key, label, bots, bot, pick).w(CONTROL_W_SHORT + SPACE_5))
}

fn job(app: &App, cx: &Cx, k: &Tokens, recipe: &Recipe, bot: &str, choose: bool) -> V {
    let id = recipe.id.clone();
    let open = (app.jobs.open.as_ref()).is_some_and(|(job, on)| *job == id && on == bot);
    let at = |name: &str| format!("jobs-{id}-{name}");
    let mut head = row().gap(SPACE_3).align(Align::Center).child(
        forms::named(
            words(&recipe.name, SIZE_UI, LEADING, k.fg).weight(500),
            vec![small(k, &recipe.offer)],
        )
        .w(0.0)
        .grow(1.0),
    );
    let send = plugins::asks_chat(recipe, bot);
    if !open {
        let id = id.clone();
        let on = bot.to_owned();
        head = head.child(
            forms::action(k, at("set-up"), "Set up…", Kind::Fill, true, true)
                .label(format!("Set up {}", recipe.name))
                .on_press(move |app: &mut App| {
                    close(app);
                    app.jobs.open = Some((id.clone(), on.clone()));
                    app.state.pages.saves.clear(INSTALL);
                    if send {
                        plugins::watch_chats(app, &on);
                    }
                }),
        );
    }
    // A card, as the other things offered or asked here are: its edge is the column's.
    let mut tile = forms::tile(k, vec![head]).key(format!("jobs-{id}"));
    if !open {
        return tile;
    }
    let pick = plugins::pick_choice(app, k, PICKS, recipe);
    let recipe = &plugins::picked(app, PICKS, recipe);
    // Above the terms, which grow with a tick: the ticks stay where they are.
    tile = tile.children(pick);
    let terms: Vec<V> = (terms(recipe, bot).iter()).map(|t| small(k, t)).collect();
    if !terms.is_empty() {
        tile = tile.child(col().gap(NAME_GAP).children(terms));
    }
    if let Some((label, example)) = recipe.question() {
        tile = tile.child(
            col()
                .gap(NAME_GAP)
                .child(words(label, SIZE_UI, LEADING, k.fg))
                .child(
                    forms::field(app, k, ANSWER, label, "")
                        .placeholder(example)
                        .max_len(2000)
                        .build(cx),
                )
                .children(recipe.question_note().map(|note| small(k, note))),
        );
    }
    if choose && app.state.bots.len() > 1 {
        let bots: Vec<(&str, &str)> = app
            .state
            .bots
            .iter()
            .filter(|b| !recipe.unable.contains(&b.id))
            .map(|b| (b.id.as_str(), b.name.as_str()))
            .collect();
        tile = tile.child(bot_choice(
            app,
            cx,
            k,
            BOT_FIELD,
            ("For", "Install for"),
            &bots,
            bot,
            move |app, v| {
                app.jobs.bot = v.to_owned();
                if let Some((_, on)) = &mut app.jobs.open {
                    v.clone_into(on);
                }
                app.forms.forget(CHAT_FIELD);
                plugins::watch_chats(app, v);
            },
        ));
    }
    if send {
        tile = tile.child(plugins::chat_choice(app, cx, k, CHAT_FIELD, bot));
    }
    let label = match recipe.allows() {
        Some(_) => "Allow and Install",
        None => "Install",
    };
    let (bot, grant, rid) = (bot.to_owned(), recipe.reads.clone(), id.clone());
    let ready = !app.state.pages.saves.busy(INSTALL)
        && (recipe.question().is_none() || !app.forms.value(ANSWER, "").trim().is_empty())
        && (!send || plugins::chats_known(app, &bot));
    tile.child(
        wrap_row()
            .gap(SPACE_2)
            .line_gap(SPACE_2)
            .child(
                forms::action(k, at("cancel"), "Cancel", Kind::Ghost, false, true).on_press(close),
            )
            .child(
                forms::action(k, at("install"), label, Kind::Primary, false, ready)
                    .label(format!("{label} {}", recipe.name))
                    .on_press(move |app: &mut App| install(app, &bot, &rid, &grant, send)),
            ),
    )
}
