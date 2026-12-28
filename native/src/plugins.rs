//! The Bundles & Recipes tab of Add-ons: lists installed `.mcpb` capability bundles (`list_plugins`)
//! and workflow recipes (`list_recipes`), previews and installs local `.mcpb` bundles with SHA-256
//! verification (`preview_plugin`, `install_plugin`), and installs recipes onto a chosen bot
//! (`install_recipe`).

use crate::addons::{self, Flow};
use crate::app::App;
use crate::controls::{self, Tip, words};
use crate::forms::{self, Kind};
use crate::resource::Resource;
use crate::sheet;
use crate::tokens::*;
use serde::Deserialize;
use serde_json::{Value, json};
use weft::{Cx, El, MenuItem, Role, col};

type V = El<App>;

pub const PLUGINS_KEY: &str = "addons:plugins:list";
pub const RECIPES_KEY: &str = "addons:plugins:recipes";
pub const PREVIEW_KEY: &str = "addons:plugins:preview";
pub const INSTALL_PLUGIN_KEY: &str = "addons:plugins:install";
pub const INSTALL_RECIPE_KEY: &str = "addons:plugins:install-recipe";

pub const PATH_FIELD: &str = "addons:plugins:path";
pub const SHA256_FIELD: &str = "addons:plugins:sha256";
pub const RECIPE_BOT_FIELD: &str = "addons:plugins:recipe-bot";

#[derive(Debug, Default)]
pub struct Page {
    /// Local bundle path currently previewed by `preview_plugin`.
    pub preview_path: String,
    /// Optional SHA-256 pin entered for preview.
    pub preview_sha256: String,
    /// Client-side validation error for the bundle preview/install form.
    pub preview_error: Option<String>,
    /// Target bot ID selected for installing a recipe.
    pub recipe_bot: String,
    /// Confirmation note after installing a plugin bundle.
    pub plugin_notice: Option<String>,
    /// Confirmation note after installing a recipe.
    pub recipe_notice: Option<String>,
    /// The bot and recipe of the last install pressed, which a refusal is about.
    tried: (String, String),
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct PluginNeeds {
    pub folders: Vec<String>,
    pub hosts: Vec<String>,
    pub commands: Vec<String>,
    pub secrets: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct PluginManifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub author: Option<String>,
    pub needs: PluginNeeds,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct InstalledPlugin {
    pub id: String,
    pub version: String,
    pub sha256: String,
    pub manifest: PluginManifest,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// The bots that have it attached.
    pub used_by: Vec<String>,
}

fn yes() -> bool {
    true
}

impl InstalledPlugin {
    fn title(&self) -> &str {
        match self.manifest.name.trim() {
            "" => &self.id,
            name => name,
        }
    }
}

/// What the sheet over this page asks about an installed bundle.
#[derive(Debug, Clone)]
pub enum Ask {
    Remove { id: String },
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct PluginsListed {
    pub plugins: Vec<InstalledPlugin>,
    pub running: Vec<String>,
    pub running_count: usize,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct PermissionDiff {
    pub manifest: PluginManifest,
    pub sha256: String,
    pub is_update: bool,
    pub added_hosts: Vec<String>,
    pub added_folders: Vec<String>,
    pub added_commands: Vec<String>,
    pub added_secrets: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Recipe {
    pub id: String,
    pub name: String,
    pub description: String,
    pub offer: String,
    /// The bots that have it.
    pub installed: Vec<String>,
    pub schedule: Option<Value>,
    pub watch: Option<Value>,
    pub prompt: String,
    pub plugins: Vec<String>,
    /// The Apple apps it reads without asking once installed.
    pub reads: Vec<String>,
    pub read_only: bool,
    /// The bots whose engine cannot do it.
    pub unable: Vec<String>,
    /// What is asked before it is installed: `url` or `question`.
    pub asks: Option<String>,
}

impl Recipe {
    /// What follows a missed time of the routine this makes, if it has a schedule.
    pub(crate) fn after_miss(&self, bot: &str) -> Option<&'static str> {
        let often = matches!(
            self.schedule.as_ref()?["frequency"].as_str(),
            Some("minutes" | "hourly")
        );
        Some(if self.installed.iter().any(|has| has == bot) {
            "The routine you have keeps its own choice."
        } else if often && self.read_only {
            "If a time is missed, it runs once when the bot can take it."
        } else {
            crate::missed::TOLD
        })
    }

    /// What the recipe works with, in words.
    pub(crate) fn uses(&self) -> Vec<String> {
        let read: Vec<String> = self.reads.iter().map(|app| label(app)).collect();
        let mut said = Vec::new();
        if !read.is_empty() {
            said.push(format!("Reads {}", read.join(" and ")));
        }
        for id in &self.plugins {
            match id.as_str() {
                "apple" if !read.is_empty() => {}
                "apple" => said.push("Uses your Apple apps".to_owned()),
                "browser" => said.push("Opens web pages in Bate's browser".to_owned()),
                "web-search-fetch" => said.push("Searches and reads the web".to_owned()),
                other => said.push(format!("Uses the {other} add-on")),
            }
        }
        said
    }

    /// The label and example of the field for what it asks.
    pub(crate) fn question(&self) -> Option<(&'static str, &'static str)> {
        match self.asks.as_deref() {
            Some("url") => Some(("The web page to watch", "https://")),
            Some("question") => Some(("Your question", "What should it find out?")),
            _ => None,
        }
    }

    /// What installing it allows, said before the person does: `None` for one that asks for
    /// nothing.
    pub(crate) fn allows(&self) -> Option<String> {
        if self.reads.is_empty() {
            return None;
        }
        let apps: Vec<String> = self.reads.iter().map(|app| label(app)).collect();
        let runs = match self.read_only {
            true => {
                " When it runs on its own, Bate lets nothing act or reach the web through it. An installed agent's own tool servers, and what it does without asking, are not stopped by Bate."
            }
            false => "",
        };
        Some(format!(
            "Installing lets this bot read {} without asking.{runs}",
            apps.join(" and ")
        ))
    }
}

fn label(app: &str) -> String {
    let mut name = app.to_owned();
    if let Some(first) = name.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    name
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct RecipesListed {
    pub recipes: Vec<Recipe>,
}

/// Validates and builds the `preview_plugin` request payload.
pub fn preview_plugin_fields(path: &str, sha256: &str) -> Result<Value, String> {
    let path = path.trim();
    if path.is_empty() {
        return Err("Enter the path to a local .mcpb bundle file.".to_owned());
    }
    let sha = sha256.trim();
    if !sha.is_empty() {
        if sha.len() != 64
            || !sha
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err("SHA-256 pin must be 64 lowercase hex characters.".to_owned());
        }
        return Ok(json!({"path": path, "sha256": sha}));
    }
    Ok(json!({"path": path}))
}

/// Validates and builds the `install_plugin` request payload.
pub fn install_plugin_fields(path: &str, sha256: &str) -> Result<Value, String> {
    preview_plugin_fields(path, sha256)
}

/// Validates and builds the `install_recipe` request payload.
pub fn install_recipe_fields(
    bot: &str,
    recipe_id: &str,
    grant: &[String],
) -> Result<Value, String> {
    let bot = bot.trim();
    if bot.is_empty() {
        return Err("Choose a bot to install this recipe for.".to_owned());
    }
    let recipe_id = recipe_id.trim();
    if recipe_id.is_empty() {
        return Err("Recipe ID must not be empty.".to_owned());
    }
    let mut fields = json!({"bot": bot, "recipeId": recipe_id});
    if !grant.is_empty() {
        fields["grant"] = json!(grant);
    }
    Ok(fields)
}

/// Enters the Bundles & Recipes tab: watches `list_plugins` and `list_recipes`.
pub fn enter(app: &mut App) -> Vec<String> {
    let default_bot = app
        .state
        .open
        .as_ref()
        .map(|o| o.bot.clone())
        .or_else(|| app.state.bots.first().map(|b| b.id.clone()))
        .unwrap_or_default();
    app.plugins = Page {
        recipe_bot: default_bot,
        ..Page::default()
    };
    watch_all(app);
    Vec::new()
}

fn watch_all(app: &mut App) {
    app.watch(Resource::new(
        PLUGINS_KEY,
        "list_plugins",
        json!({}),
        &["plugins_changed"],
    ));
    app.watch(Resource::new(RECIPES_KEY, "list_recipes", json!({}), &[]));
}

/// Keeps confirmation banners and target bot selection synced after service lines arrive.
pub fn after_lines(app: &mut App) {
    if app.plugins.recipe_bot.is_empty()
        && let Some(bot) = app.state.bots.first()
    {
        app.plugins.recipe_bot = bot.id.clone();
    }
    if app.state.pages.saves.saved(INSTALL_PLUGIN_KEY) {
        let name = app
            .state
            .pages
            .saves
            .output(INSTALL_PLUGIN_KEY)
            .and_then(|v| {
                v["plugin"]["manifest"]["name"]
                    .as_str()
                    .or(v["plugin"]["id"].as_str())
            })
            .unwrap_or("Bundle")
            .to_owned();
        app.state.pages.saves.edit(INSTALL_PLUGIN_KEY);
        app.plugins.plugin_notice = Some(format!("Installed {name}."));
        app.plugins.preview_path.clear();
        app.plugins.preview_sha256.clear();
        app.state.unwatch(PREVIEW_KEY);
        app.forms.forget(PATH_FIELD);
        app.forms.forget(SHA256_FIELD);
    }
    if app.state.pages.saves.saved(INSTALL_RECIPE_KEY) {
        let notice = app
            .state
            .pages
            .saves
            .output(INSTALL_RECIPE_KEY)
            .map(installed_notice);
        app.state.pages.saves.edit(INSTALL_RECIPE_KEY);
        app.plugins.recipe_notice = notice;
    }
}

/// What is said once a recipe is installed, with what the install left as the person had it.
pub(crate) fn installed_notice(answer: &Value) -> String {
    let name = answer["recipe"]["name"]
        .as_str()
        .or(answer["routine"]["name"].as_str())
        .unwrap_or("Recipe");
    let mut said = format!("Installed {name}.");
    if answer["changesKept"] == true {
        said.push_str(" Your changes to its routine are kept.");
    }
    if answer["routine"]["enabled"] == false {
        said.push_str(" Its routine is still switched off.");
    }
    said
}

fn request_preview(app: &mut App) {
    let path = app.forms.value(PATH_FIELD, "").to_owned();
    let sha = app.forms.value(SHA256_FIELD, "").to_owned();
    match preview_plugin_fields(&path, &sha) {
        Ok(fields) => {
            app.plugins.preview_error = None;
            app.plugins.plugin_notice = None;
            app.plugins.preview_path = path.trim().to_owned();
            app.plugins.preview_sha256 = sha.trim().to_owned();
            app.state.unwatch(PREVIEW_KEY);
            app.read_now(PREVIEW_KEY, "preview_plugin", fields);
        }
        Err(why) => {
            app.plugins.preview_error = Some(why);
        }
    }
}

fn dismiss_preview(app: &mut App) {
    app.plugins.preview_path.clear();
    app.plugins.preview_sha256.clear();
    app.plugins.preview_error = None;
    app.state.unwatch(PREVIEW_KEY);
}

fn confirm_install(app: &mut App, path: &str, sha256: &str) {
    match install_plugin_fields(path, sha256) {
        Ok(fields) => {
            app.plugins.preview_error = None;
            app.state.pages.saves.edit(INSTALL_PLUGIN_KEY);
            app.run(INSTALL_PLUGIN_KEY, "install_plugin", fields, &[PLUGINS_KEY]);
        }
        Err(why) => {
            app.plugins.preview_error = Some(why);
        }
    }
}

fn install_recipe(app: &mut App, recipe_id: &str, grant: &[String], asked: Option<&str>) {
    let bot = effective_recipe_bot(app);
    match install_recipe_fields(&bot, recipe_id, grant) {
        Ok(mut fields) => {
            if let Some(field) = asked {
                fields["answer"] = json!(app.forms.value(field, "").trim());
            }
            if replaces(app, &bot, recipe_id) {
                fields["replaceAnswer"] = json!(true);
            }
            app.plugins.tried = (bot.clone(), recipe_id.to_owned());
            app.plugins.recipe_notice = None;
            app.state.pages.saves.edit(INSTALL_RECIPE_KEY);
            app.run(INSTALL_RECIPE_KEY, "install_recipe", fields, &[]);
        }
        Err(why) => {
            app.plugins.recipe_notice = Some(why);
        }
    }
}

/// Whether the last press was refused because this bot's routine holds another answer and
/// changes of the person's: the next press says that the new one takes its place.
fn replaces(app: &App, bot: &str, recipe_id: &str) -> bool {
    app.plugins.tried.0 == bot
        && app.plugins.tried.1 == recipe_id
        && app
            .state
            .pages
            .saves
            .failure(INSTALL_RECIPE_KEY)
            .is_some_and(|f| f.code == "answer_differs")
}

fn effective_recipe_bot(app: &App) -> String {
    if !app.plugins.recipe_bot.is_empty()
        && app
            .state
            .bots
            .iter()
            .any(|b| b.id == app.plugins.recipe_bot)
    {
        return app.plugins.recipe_bot.clone();
    }
    app.state
        .bots
        .first()
        .map(|b| b.id.clone())
        .unwrap_or_default()
}

fn short_hash(sha: &str) -> &str {
    let n = sha.len().min(12);
    &sha[..n]
}

/// Where the answer to switching the bundle `id` is kept.
fn switch_key(id: &str) -> String {
    format!("addons:plugins:switch:{id}")
}

/// Which bots have the bundle, in one line; how many when there are more than three.
fn used_by(app: &App, bots: &[String]) -> String {
    match bots {
        [] => "No bot uses it yet".to_owned(),
        few if few.len() <= 3 => format!("Used by {}", addons::bot_names(app, few)),
        many => format!("Used by {} of {} bots", many.len(), app.state.bots.len()),
    }
}

/// What the sheet of `ask` shows; none when the bundle is gone.
pub fn sheet(app: &App, ask: &Ask) -> Option<sheet::Content> {
    let Ask::Remove { id } = ask;
    let listed = app.state.pages.value::<PluginsListed>(PLUGINS_KEY)?;
    let bundle = listed.plugins.iter().find(|p| &p.id == id)?;
    let title = bundle.title();
    let about = match bundle.used_by.as_slice() {
        [] => format!("No bot uses {title}. Removing it deletes its files."),
        bots => format!(
            "{title} is used by {}. Removing it deletes its files and takes it from {}, with every permission given for it. Routines that need it stay, and run without it.",
            addons::bot_names(app, bots),
            if bots.len() == 1 {
                "that bot"
            } else {
                "those bots"
            },
        ),
    };
    let id = id.clone();
    Some(crate::workplaces::content(
        format!("Remove {title}"),
        Some(about),
        "Remove",
        true,
        Vec::new(),
        Box::new(move |_, _| {
            vec![sheet::Step {
                who: String::new(),
                command: "remove_plugin",
                fields: json!({"plugin": id}),
                then: vec![PLUGINS_KEY.to_owned(), RECIPES_KEY.to_owned()],
            }]
        }),
    ))
}

/// An installed bundle: its switch and its menu, and, opened, what it may reach and who made it.
fn tile(app: &App, cx: &Cx, k: &Tokens, p: &InstalledPlugin, running: bool) -> V {
    let title = p.title();
    let about = match p.manifest.description.trim() {
        "" => p.version.clone(),
        said => format!("{}, {said}", p.version),
    };
    let mut lines = vec![addons::small(k, &about)];
    if let Some(author) = p.manifest.author.as_deref().filter(|a| !a.is_empty()) {
        lines.push(addons::small(k, &addons::by_line(author)));
    }
    let switching = switch_key(&p.id);
    if let Some(why) = app.state.pages.saves.error(&switching) {
        lines.push(addons::small_error(k, why));
    }
    let (id, to) = (p.id.clone(), !p.enabled);
    let switch = forms::bare_switch(
        k,
        format!("bundle-{}-on", p.id),
        &format!("{title} is on"),
        p.enabled,
        true,
        move |app: &mut App| {
            app.run(
                &switching,
                "set_plugin_enabled",
                json!({"plugin": id, "enabled": to}),
                &[PLUGINS_KEY],
            );
        },
    )
    .tip(if p.enabled {
        "Switch it off for every bot"
    } else {
        "Switch it on for the bots that have it"
    });
    let id = p.id.clone();
    let menu = addons::row_menu(
        app,
        cx,
        k,
        &format!("bundle-{}", p.id),
        title,
        vec![MenuItem::new("Remove…").on_press(move |app: &mut App| {
            app.plugins.plugin_notice = None;
            sheet::open(app, sheet::Ask::Bundle(Ask::Remove { id: id.clone() }));
        })],
    );
    let used = used_by(app, &p.used_by);
    let summary = match (p.enabled, running) {
        (false, _) => format!("Switched off. {used}"),
        (true, true) => format!("Running. {used}"),
        (true, false) => used,
    };
    let inside = addons::details(
        app,
        k,
        &format!("addons:plugins:open:{}", p.id),
        &summary,
        vec![addons::summary_text(k, &summary)],
        || {
            let n = &p.manifest.needs;
            let needs = addons::needs(&[
                ("Folders", &n.folders),
                ("Network hosts", &n.hosts),
                ("Commands", &n.commands),
                ("Secrets", &n.secrets),
            ]);
            vec![addons::facts(vec![
                addons::small(k, &format!("Needs: {}", needs.join("; "))),
                crate::workplaces::code_line(k, "Id", &p.id),
                crate::workplaces::code_line(k, "SHA-256", short_hash(&p.sha256)),
            ])]
        },
    );
    addons::tile(
        k,
        format!("addons-plugin-{}", p.id),
        addons::tile_line(addons::what(k, title, lines), vec![switch, menu]),
        vec![inside],
    )
}

/// Renders the Bundles & Recipes tab body inside Add-ons.
pub fn body(app: &App, cx: &Cx, k: &Tokens) -> V {
    let mut flow = Flow::new();
    let reload = controls::ghost(
        k,
        "addons-plugins-reload".to_owned(),
        "Reload",
        "Reload",
        false,
    )
    .on_press(|app: &mut App| watch_all(app));
    flow.push(
        SPACE_5,
        SPACE_2,
        forms::head(k, "Installed bundles", Some(reload)),
    );

    let plugins_listed = app.state.pages.value::<PluginsListed>(PLUGINS_KEY);
    if let Some(why) = app.state.pages.error(PLUGINS_KEY) {
        flow.p(addons::error_line(k, why));
    } else if plugins_listed.is_none() {
        flow.p(addons::note(k, "Loading bundles…"));
    }

    let installed: &[InstalledPlugin] = plugins_listed.as_ref().map_or(&[], |l| &l.plugins);

    if let Some(listed) = &plugins_listed {
        if listed.plugins.is_empty() {
            flow.p(addons::note(
                k,
                "No bundles installed yet. Preview and install a local .mcpb bundle below.",
            ));
        } else {
            let running = |id: &String| listed.running.contains(id);
            let tiles = (listed.plugins.iter())
                .map(|p| tile(app, cx, k, p, running(&p.id)))
                .collect();
            flow.push(SPACE_2, SPACE_2, addons::rows(tiles));
        }
    }

    if let Some(notice) = &app.plugins.plugin_notice {
        flow.p(addons::note(k, notice).key("addons-plugins-notice"));
    }

    // ---- Bundle Preview & Install ----
    addons::head(&mut flow, k, "Install a bundle", Vec::new());
    let mut install_card = col()
        .key("addons-plugins-install-card")
        .pad(SPACE_4)
        .gap(SPACE_3)
        .radius(RADIUS_L)
        .fill(k.bg_card)
        .child(
            col()
                .gap(SPACE_1)
                .child(words(
                    "Bundle path (.mcpb)",
                    SIZE_SMALL,
                    LEADING_SMALL,
                    k.fg_muted,
                ))
                .child(
                    forms::field(app, k, PATH_FIELD, "Bundle path", "")
                        .placeholder("/path/to/bundle.mcpb")
                        .on_submit(|app: &mut App, _| request_preview(app))
                        .build(cx)
                        .w_full(),
                ),
        )
        .child(
            col()
                .gap(SPACE_1)
                .child(words(
                    "Expected SHA-256 (optional)",
                    SIZE_SMALL,
                    LEADING_SMALL,
                    k.fg_muted,
                ))
                .child(
                    forms::field(app, k, SHA256_FIELD, "Expected SHA-256", "")
                        .placeholder("64-character lowercase hex digest")
                        .max_len(64)
                        .on_submit(|app: &mut App, _| request_preview(app))
                        .build(cx)
                        .w_full(),
                ),
        )
        .child(forms::actions(vec![
            forms::action(
                k,
                "addons-plugins-preview",
                "Preview bundle",
                // Once a bundle is shown, the main button is the one that installs it.
                if app.plugins.preview_path.is_empty() {
                    Kind::Primary
                } else {
                    Kind::Fill
                },
                true,
                !app.forms.value(PATH_FIELD, "").trim().is_empty(),
            )
            .on_press(|app: &mut App| request_preview(app)),
        ]));
    if let Some(err) = app
        .plugins
        .preview_error
        .as_deref()
        .or_else(|| app.state.pages.error(PREVIEW_KEY))
        .or_else(|| app.state.pages.saves.error(INSTALL_PLUGIN_KEY))
    {
        install_card = install_card.child(addons::small_error(k, err));
    }
    flow.push(SPACE_1, SPACE_2, install_card);

    if !app.plugins.preview_path.is_empty() {
        if let Some(diff) = app.state.pages.value::<PermissionDiff>(PREVIEW_KEY) {
            let install_path = app.plugins.preview_path.clone();
            let install_sha = diff.sha256.clone();
            let verb = if diff.is_update {
                "Update bundle"
            } else {
                "Install bundle"
            };
            let title = if diff.manifest.name.trim().is_empty() {
                diff.manifest.id.clone()
            } else {
                diff.manifest.name.clone()
            };
            let mut preview_card = col()
                .key("addons-plugins-preview-card")
                .pad(SPACE_4)
                .gap(SPACE_2)
                .radius(RADIUS_L)
                .fill(k.bg_card)
                .child(
                    words(
                        format!("{title} v{}", diff.manifest.version),
                        SIZE_UI,
                        LEADING,
                        k.fg,
                    )
                    .weight(WEIGHT_STRONG)
                    .role(Role::Heading),
                )
                .child(addons::small(
                    k,
                    &format!("ID: {} · SHA-256: {}", diff.manifest.id, diff.sha256),
                ));
            if !diff.manifest.description.trim().is_empty() {
                preview_card = preview_card.child(words(
                    &diff.manifest.description,
                    SIZE_SMALL,
                    LEADING_SMALL,
                    k.fg,
                ));
            }
            if let Some(author) = diff.manifest.author.as_deref().filter(|s| !s.is_empty()) {
                preview_card = preview_card.child(addons::small(k, &addons::by_line(author)));
            }
            let mut added = Vec::new();
            if !diff.added_hosts.is_empty() {
                added.push(format!("Hosts: {}", diff.added_hosts.join(", ")));
            }
            if !diff.added_folders.is_empty() {
                added.push(format!("Folders: {}", diff.added_folders.join(", ")));
            }
            if !diff.added_commands.is_empty() {
                added.push(format!("Commands: {}", diff.added_commands.join(", ")));
            }
            if !diff.added_secrets.is_empty() {
                added.push(format!("Secrets: {}", diff.added_secrets.join(", ")));
            }
            if added.is_empty() {
                preview_card =
                    preview_card.child(addons::small(k, "No additional permissions requested."));
            } else {
                preview_card = preview_card.child(addons::small(
                    k,
                    &format!("New permissions: {}", added.join(" · ")),
                ));
            }
            preview_card = preview_card.child(forms::actions(vec![
                forms::action(
                    k,
                    "addons-plugins-install",
                    verb,
                    Kind::Primary,
                    true,
                    !app.state.pages.saves.busy(INSTALL_PLUGIN_KEY),
                )
                .on_press(move |app: &mut App| confirm_install(app, &install_path, &install_sha)),
                forms::action(
                    k,
                    "addons-plugins-preview-dismiss",
                    "Cancel",
                    Kind::Fill,
                    true,
                    true,
                )
                .on_press(|app: &mut App| dismiss_preview(app)),
            ]));
            flow.push(SPACE_1, SPACE_2, preview_card);
        } else if app.state.pages.error(PREVIEW_KEY).is_none() {
            flow.p(addons::note(k, "Inspecting bundle…"));
        }
    }

    // ---- Recipes ----
    let target_bot = effective_recipe_bot(app);
    let bot_options: Vec<(&str, &str)> = app
        .state
        .bots
        .iter()
        .map(|b| (b.id.as_str(), b.name.as_str()))
        .collect();
    let bot_picker = (!bot_options.is_empty()).then(|| {
        forms::select(
            app,
            cx,
            RECIPE_BOT_FIELD,
            "Install recipe for bot",
            &bot_options,
            &target_bot,
            |app, value| {
                app.plugins.recipe_bot = value.to_owned();
            },
        )
        .w(CONTROL_W_SHORT + SPACE_5)
    });
    flow.push(SPACE_5, SPACE_2, forms::head(k, "Recipes", bot_picker));

    if let Some(why) = app.state.pages.error(RECIPES_KEY) {
        flow.p(addons::error_line(k, why));
    } else if let Some(listed) = app.state.pages.value::<RecipesListed>(RECIPES_KEY) {
        if listed.recipes.is_empty() {
            flow.p(addons::note(k, "No recipes available."));
        } else {
            let can_install = !target_bot.is_empty();
            let tiles: Vec<V> = listed
                .recipes
                .iter()
                .map(|r| {
                    let mut lines = Vec::new();
                    if !r.description.trim().is_empty() {
                        lines.push(addons::small(k, &r.description));
                    }
                    for said in r
                        .uses()
                        .into_iter()
                        .chain(r.after_miss(&effective_recipe_bot(app)).map(str::to_owned))
                    {
                        lines.push(addons::small(k, &said));
                    }
                    let missing: Vec<&str> = r
                        .plugins
                        .iter()
                        .map(String::as_str)
                        .filter(|pid| !installed.iter().any(|p| &p.id == pid))
                        .collect();
                    if !missing.is_empty() {
                        let ids = missing.join(", ");
                        lines.push(addons::small(
                            k,
                            &format!("Install these add-ons first: {ids}"),
                        ));
                    }
                    let off: Vec<&str> = (installed.iter())
                        .filter(|p| !p.enabled && r.plugins.contains(&p.id))
                        .map(InstalledPlugin::title)
                        .collect();
                    if !off.is_empty() {
                        lines.push(addons::small(
                            k,
                            &format!("Switch on these bundles first: {}", off.join(", ")),
                        ));
                    }
                    let able = !r.unable.contains(&target_bot);
                    if !able {
                        lines.push(addons::small(
                            k,
                            "This bot cannot do it: choose a bot on Bate's own engine.",
                        ));
                    }
                    let field = format!("addons:recipe:answer:{}", r.id);
                    let answered = !app.forms.value(&field, "").trim().is_empty();
                    if let Some((label, example)) = r.question() {
                        lines.push(addons::small(k, label));
                        lines.push(
                            forms::field(app, k, &field, label, "")
                                .placeholder(example)
                                .max_len(2000)
                                .build(cx),
                        );
                    }
                    let asked = r.question().map(|_| field);
                    let allows = r.allows();
                    if let Some(said) = &allows {
                        lines.push(addons::small(k, said));
                    }
                    let install = match &allows {
                        _ if replaces(app, &effective_recipe_bot(app), &r.id) => {
                            "Replace and Install"
                        }
                        Some(_) => "Allow and Install",
                        None => "Install",
                    };
                    let (rid, grant) = (r.id.clone(), r.reads.clone());
                    let filled = asked.is_none() || answered;
                    let btn = forms::action(
                        k,
                        format!("addons-recipe-install-{}", r.id),
                        install,
                        Kind::Fill,
                        true,
                        can_install
                            && able
                            && filled
                            && off.is_empty()
                            && !app.state.pages.saves.busy(INSTALL_RECIPE_KEY),
                    )
                    .label(format!("{install} recipe {}", r.name))
                    .on_press(move |app: &mut App| {
                        install_recipe(app, &rid, &grant, asked.as_deref())
                    });
                    addons::tile(
                        k,
                        format!("addons-recipe-{}", r.id),
                        addons::tile_line(addons::what(k, &r.name, lines), vec![btn]),
                        Vec::new(),
                    )
                })
                .collect();
            flow.push(SPACE_2, SPACE_2, addons::rows(tiles));
        }
    } else {
        flow.p(addons::note(k, "Loading recipes…"));
    }

    if let Some(notice) = &app.plugins.recipe_notice {
        flow.p(addons::note(k, notice).key("addons-recipes-notice"));
    }
    if let Some(err) = app.state.pages.saves.error(INSTALL_RECIPE_KEY) {
        flow.p(addons::error_line(k, err).key("addons-recipes-error"));
    }

    flow.col()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_install_says_what_it_left_as_the_person_had_it() {
        let said = |kept: bool, enabled: bool| {
            installed_notice(&json!({"recipe": {"name": "Morning Brief"},
                "routine": {"enabled": enabled}, "changesKept": kept}))
        };
        assert_eq!(said(false, true), "Installed Morning Brief.");
        assert_eq!(
            said(true, true),
            "Installed Morning Brief. Your changes to its routine are kept."
        );
        assert_eq!(
            said(false, false),
            "Installed Morning Brief. Its routine is still switched off."
        );
        assert_eq!(
            said(true, false),
            "Installed Morning Brief. Your changes to its routine are kept. Its routine is still switched off."
        );
    }

    #[test]
    fn plugin_and_recipe_payload_builders_validate_inputs() {
        let sha = "a".repeat(64);
        assert_eq!(
            preview_plugin_fields("/tmp/demo.mcpb", "").unwrap(),
            json!({"path": "/tmp/demo.mcpb"})
        );
        assert_eq!(
            install_plugin_fields("/tmp/demo.mcpb", &sha).unwrap(),
            json!({"path": "/tmp/demo.mcpb", "sha256": sha})
        );
        assert!(preview_plugin_fields("   ", "").is_err());
        assert!(preview_plugin_fields("/tmp/demo.mcpb", "not-a-sha").is_err());
        assert_eq!(
            install_recipe_fields("b1", "daily-brief", &["mail".into()]).unwrap(),
            json!({"bot": "b1", "recipeId": "daily-brief", "grant": ["mail"]})
        );
        assert!(install_recipe_fields("", "daily-brief", &[]).is_err());
        assert!(install_recipe_fields("b1", "", &[]).is_err());
    }
}
