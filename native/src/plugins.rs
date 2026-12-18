//! The Plugins & Recipes tab of Add-ons: lists installed `.mcpb` capability bundles (`list_plugins`)
//! and workflow recipes (`list_recipes`), previews and installs local `.mcpb` bundles with SHA-256
//! verification (`preview_plugin`, `install_plugin`), and installs recipes onto a chosen bot
//! (`install_recipe`).

use crate::addons::{self, Flow};
use crate::app::App;
use crate::controls::{self, words};
use crate::forms::{self, Kind};
use crate::resource::Resource;
use crate::tokens::*;
use serde::Deserialize;
use serde_json::{Value, json};
use weft::{Cx, El, Role, Shadow, col};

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

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct Recipe {
    pub id: String,
    pub name: String,
    pub description: String,
    pub prompt: String,
    pub plugins: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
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
pub fn install_recipe_fields(bot: &str, recipe_id: &str) -> Result<Value, String> {
    let bot = bot.trim();
    if bot.is_empty() {
        return Err("Choose a bot to install this recipe for.".to_owned());
    }
    let recipe_id = recipe_id.trim();
    if recipe_id.is_empty() {
        return Err("Recipe ID must not be empty.".to_owned());
    }
    Ok(json!({"bot": bot, "recipeId": recipe_id}))
}

/// Enters the Plugins & Recipes tab: watches `list_plugins` and `list_recipes`.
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
    app.watch(Resource::new(PLUGINS_KEY, "list_plugins", json!({}), &[]));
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
            .unwrap_or("Plugin")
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
        let name = app
            .state
            .pages
            .saves
            .output(INSTALL_RECIPE_KEY)
            .and_then(|v| {
                v["recipe"]["name"]
                    .as_str()
                    .or(v["routine"]["name"].as_str())
            })
            .unwrap_or("Recipe")
            .to_owned();
        app.state.pages.saves.edit(INSTALL_RECIPE_KEY);
        app.plugins.recipe_notice = Some(format!("Installed {name}."));
    }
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

fn install_recipe(app: &mut App, recipe_id: &str) {
    let bot = effective_recipe_bot(app);
    match install_recipe_fields(&bot, recipe_id) {
        Ok(fields) => {
            app.plugins.recipe_notice = None;
            app.state.pages.saves.edit(INSTALL_RECIPE_KEY);
            app.run(INSTALL_RECIPE_KEY, "install_recipe", fields, &[]);
        }
        Err(why) => {
            app.plugins.recipe_notice = Some(why);
        }
    }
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

fn needs_summary(needs: &PluginNeeds) -> Option<String> {
    let mut parts = Vec::new();
    if !needs.hosts.is_empty() {
        parts.push(format!("Hosts: {}", needs.hosts.join(", ")));
    }
    if !needs.folders.is_empty() {
        parts.push(format!("Folders: {}", needs.folders.join(", ")));
    }
    if !needs.commands.is_empty() {
        parts.push(format!("Commands: {}", needs.commands.join(", ")));
    }
    if !needs.secrets.is_empty() {
        parts.push(format!("Secrets: {}", needs.secrets.join(", ")));
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// Renders the Plugins & Recipes tab body inside Add-ons.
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
        forms::head(k, "Installed plugins", Some(reload)),
    );

    let plugins_listed = app.state.pages.value::<PluginsListed>(PLUGINS_KEY);
    if let Some(why) = app.state.pages.error(PLUGINS_KEY) {
        flow.p(addons::error_line(k, why));
    } else if plugins_listed.is_none() {
        flow.p(addons::note(k, "Loading plugins…"));
    }

    let installed_ids: Vec<String> = plugins_listed
        .as_ref()
        .map(|l| l.plugins.iter().map(|p| p.id.clone()).collect())
        .unwrap_or_default();

    if let Some(listed) = &plugins_listed {
        if listed.plugins.is_empty() {
            flow.p(addons::note(
                k,
                "No plugins installed yet. Preview and install a local .mcpb bundle below.",
            ));
        } else {
            let tiles: Vec<V> = listed
                .plugins
                .iter()
                .map(|p| {
                    let running = listed.running.iter().any(|id| id == &p.id);
                    let title = if p.manifest.name.trim().is_empty() {
                        p.id.clone()
                    } else {
                        p.manifest.name.clone()
                    };
                    let mut lines = vec![addons::small(
                        k,
                        &format!(
                            "{} · v{} · sha256 {}",
                            p.id,
                            p.version,
                            short_hash(&p.sha256)
                        ),
                    )];
                    if !p.manifest.description.trim().is_empty() {
                        lines.push(addons::small(k, &p.manifest.description));
                    }
                    if let Some(needs) = needs_summary(&p.manifest.needs) {
                        lines.push(addons::small(k, &needs));
                    }
                    let actions = if running {
                        vec![
                            controls::kit_cx(k.scheme, |cx| {
                                weft_kit::Badge::new("Running")
                                    .tone(weft_kit::Tone::Neutral)
                                    .build(cx)
                            })
                            .pad_xy(SPACE_2, 0.0)
                            .radius(RADIUS_S),
                        ]
                    } else {
                        Vec::new()
                    };
                    addons::tile(
                        k,
                        format!("addons-plugin-{}", p.id),
                        addons::tile_line(addons::what(k, &title, lines), actions),
                        Vec::new(),
                    )
                })
                .collect();
            flow.push(SPACE_2, SPACE_2, addons::rows(tiles));
        }
    }

    if let Some(notice) = &app.plugins.plugin_notice {
        flow.p(addons::note(k, notice).key("addons-plugins-notice"));
    }

    // ---- Bundle Preview & Install ----
    flow.push(
        SPACE_4,
        SPACE_2,
        forms::head(k, "Install a plugin bundle", None),
    );
    let mut install_card = col()
        .key("addons-plugins-install-card")
        .pad_xy(SPACE_3, SPACE_3)
        .gap(SPACE_2)
        .radius(RADIUS_M)
        .fill(k.bg_soft)
        .shadow(Shadow::inset(0.0, 0.0, 0.0, 1.0, k.border))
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
                        .placeholder("/path/to/plugin.mcpb")
                        .on_submit(|app: &mut App, _| request_preview(app))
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
                        .w_full(),
                ),
        )
        .child(forms::actions(vec![
            forms::action(
                k,
                "addons-plugins-preview",
                "Preview bundle",
                Kind::Primary,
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
                "Update plugin"
            } else {
                "Install plugin"
            };
            let title = if diff.manifest.name.trim().is_empty() {
                diff.manifest.id.clone()
            } else {
                diff.manifest.name.clone()
            };
            let mut preview_card = col()
                .key("addons-plugins-preview-card")
                .pad_xy(SPACE_3, SPACE_3)
                .gap(SPACE_2)
                .radius(RADIUS_M)
                .fill(k.bg_soft)
                .shadow(Shadow::inset(0.0, 0.0, 0.0, 1.0, k.border))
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
            flow.p(addons::note(k, "Inspecting plugin bundle…"));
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
                    if !r.plugins.is_empty() {
                        let deps: Vec<String> = r
                            .plugins
                            .iter()
                            .map(|pid| {
                                if installed_ids.iter().any(|i| i == pid) {
                                    format!("{pid} (installed)")
                                } else {
                                    pid.clone()
                                }
                            })
                            .collect();
                        lines.push(addons::small(k, &format!("Uses: {}", deps.join(", "))));
                    }
                    let rid = r.id.clone();
                    let btn = forms::action(
                        k,
                        format!("addons-recipe-install-{}", r.id),
                        "Install",
                        Kind::Fill,
                        true,
                        can_install && !app.state.pages.saves.busy(INSTALL_RECIPE_KEY),
                    )
                    .label(format!("Install recipe {}", r.name))
                    .on_press(move |app: &mut App| install_recipe(app, &rid));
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
            install_recipe_fields("b1", "daily-brief").unwrap(),
            json!({"bot": "b1", "recipeId": "daily-brief"})
        );
        assert!(install_recipe_fields("", "daily-brief").is_err());
        assert!(install_recipe_fields("b1", "").is_err());
    }
}
