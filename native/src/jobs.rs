//! Ready-made jobs: the recipes offered where there is nothing yet (a conversation with nothing
//! said, an empty Today), one line each. The first press opens what installing one allows, the
//! second installs it. A job the bot has is not offered.

use crate::app::{App, Screen};
use crate::controls::words;
use crate::forms::{self, Kind};
use crate::plugins::{self, Recipe, RecipesListed};
use crate::resource::Resource;
use crate::tokens::*;
use weft::{Align, Cx, El, Role, col, row, wrap_row};

type V = El<App>;

/// The recipes, each with the bots that have it.
pub const LISTED: &str = "jobs:recipes";
const INSTALL: &str = "jobs:install";
const BOT_FIELD: &str = "jobs:bot";

#[derive(Debug, Default)]
pub struct Page {
    /// The job whose terms are shown.
    open: Option<String>,
    /// The bot it goes to where no conversation says (Today).
    bot: String,
    /// What was said once one was installed, and to which bot.
    done: Option<(String, String)>,
    /// The bot the running install is for.
    installing: String,
}

pub fn resource() -> Resource {
    Resource::new(
        LISTED,
        "list_recipes",
        serde_json::json!({}),
        &["routines_changed"],
    )
}

/// Called as the window takes in what the service said: where jobs are offered, they are read,
/// and an install that went is said.
pub fn sync(app: &mut App) {
    if app.screen == Screen::Chat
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
        app.jobs.open = None;
        app.jobs.done = said.map(|said| (std::mem::take(&mut app.jobs.installing), said));
    }
}

fn small(k: &Tokens, said: &str) -> V {
    words(said, SIZE_SMALL, LEADING_SMALL, k.fg_muted)
}

/// What the person should know before the second press, besides what it may read.
fn terms(recipe: &Recipe) -> Vec<String> {
    let mut said = Vec::new();
    if let Some(url) = recipe
        .watch
        .as_ref()
        .and_then(|w| w["arguments"]["url"].as_str())
    {
        said.push(format!(
            "It watches {url} until you change the address in its routine."
        ));
    } else if recipe.schedule.is_none() {
        said.push("It has no schedule: you run it from Routines.".to_owned());
    }
    if !recipe.plugins.is_empty() {
        said.push(format!("Uses: {}", recipe.plugins.join(", ")));
    }
    said.extend(recipe.allows());
    said
}

fn install(app: &mut App, bot: &str, recipe: &str, grant: &[String]) {
    if app.state.pages.saves.busy(INSTALL) {
        return;
    }
    let Ok(fields) = plugins::install_recipe_fields(bot, recipe, grant) else {
        return;
    };
    app.jobs.installing = bot.to_owned();
    app.jobs.done = None;
    app.state.pages.saves.edit(INSTALL);
    app.run(INSTALL, "install_recipe", fields, &[LISTED]);
}

/// The jobs to offer: in `bot`'s conversation those it has not; on Today (`None`) those no bot
/// has, with the bot to be chosen. `None` when there is nothing to say.
pub fn view(app: &App, cx: &Cx, k: &Tokens, bot: Option<&str>) -> Option<V> {
    let listed: RecipesListed = app.state.pages.value(LISTED)?;
    let chosen = bot.map(str::to_owned).unwrap_or_else(|| {
        let known = app.state.bots.iter().any(|b| b.id == app.jobs.bot);
        match known {
            true => app.jobs.bot.clone(),
            false => app
                .state
                .bots
                .first()
                .map_or_else(String::new, |b| b.id.clone()),
        }
    });
    let offered: Vec<&Recipe> = listed
        .recipes
        .iter()
        .filter(|r| match bot {
            Some(bot) => !r.installed.iter().any(|b| b == bot),
            None => r.installed.is_empty(),
        })
        .collect();
    let done = app
        .jobs
        .done
        .as_ref()
        .filter(|(on, _)| bot.is_none_or(|b| b == on));
    if offered.is_empty() && done.is_none() {
        return None;
    }
    let mut list = col()
        .key("jobs")
        .role(Role::Group)
        .label("Ready-made jobs")
        .shrink(0.0)
        .gap(SPACE_1);
    if !offered.is_empty() {
        list = list.child(
            small(k, "Ready-made jobs")
                .role(Role::Heading)
                .pad_xy(SPACE_3, 0.0),
        );
    }
    for recipe in offered {
        list = list.child(job(app, cx, k, recipe, &chosen, bot.is_none()));
    }
    if let Some((on, said)) = done {
        let mut line = row()
            .key("jobs-done")
            .gap(SPACE_3)
            .align(Align::Center)
            .pad_xy(SPACE_3, 0.0)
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
        list = list.child(forms::error(k, why).key("jobs-error").pad_xy(SPACE_3, 0.0));
    }
    Some(list)
}

fn job(app: &App, cx: &Cx, k: &Tokens, recipe: &Recipe, bot: &str, choose: bool) -> V {
    let id = recipe.id.clone();
    let open = app.jobs.open.as_deref() == Some(id.as_str());
    let at = |name: &str| format!("jobs-{id}-{name}");
    let mut head = row().gap(SPACE_3).align(Align::Center).child(
        col()
            .w(0.0)
            .grow(1.0)
            .child(words(&recipe.name, SIZE_UI, LEADING, k.fg).weight(500))
            .child(small(k, &recipe.offer)),
    );
    if !open {
        let id = id.clone();
        head = head.child(
            forms::action(k, at("set-up"), "Set up…", Kind::Fill, true, true)
                .label(format!("Set up {}", recipe.name))
                .on_press(move |app: &mut App| {
                    app.jobs.open = Some(id.clone());
                    app.state.pages.saves.clear(INSTALL);
                }),
        );
    }
    let mut tile = col()
        .key(format!("jobs-{id}"))
        .gap(SPACE_2)
        .pad_xy(SPACE_3, SPACE_2)
        .radius(RADIUS_L)
        .child(head);
    if !open {
        return tile;
    }
    tile = tile.fill(k.bg_raised).border(1.0, k.border);
    for said in terms(recipe) {
        tile = tile.child(small(k, &said));
    }
    if choose && app.state.bots.len() > 1 {
        let bots: Vec<(&str, &str)> = app
            .state
            .bots
            .iter()
            .map(|b| (b.id.as_str(), b.name.as_str()))
            .collect();
        tile = tile.child(
            row()
                .gap(SPACE_2)
                .align(Align::Center)
                .child(small(k, "For"))
                .child(
                    forms::select(app, cx, BOT_FIELD, "Install for", &bots, bot, |app, v| {
                        app.jobs.bot = v.to_owned();
                    })
                    .w(CONTROL_W_SHORT + SPACE_5),
                ),
        );
    }
    let label = match recipe.allows() {
        Some(_) => "Allow and Install",
        None => "Install",
    };
    let (bot, grant, rid) = (bot.to_owned(), recipe.reads.clone(), id.clone());
    let busy = app.state.pages.saves.busy(INSTALL);
    tile.child(
        wrap_row()
            .gap(SPACE_2)
            .line_gap(SPACE_2)
            .child(
                forms::action(k, at("install"), label, Kind::Primary, false, !busy)
                    .label(format!("{label} {}", recipe.name))
                    .on_press(move |app: &mut App| install(app, &bot, &rid, &grant)),
            )
            .child(
                forms::action(k, at("cancel"), "Cancel", Kind::Ghost, false, true)
                    .on_press(|app: &mut App| app.jobs.open = None),
            ),
    )
}
