//! Setting up a Claude API key, on the first run's card and in Settings: the key alone is typed,
//! the models it may use are asked for (`check_provider`) and one is chosen from them, and one
//! small request of that model says the key works before it is kept (`set_provider`). What was
//! typed stays until then, and goes when the person leaves ([`end`]).

use crate::app::{App, open_link};
use crate::controls::{self, words};
use crate::forms::{self, Kind};
use crate::icons::{Glyph, sign};
use crate::tokens::*;
use serde::Deserialize;
use serde_json::json;
use weft::{Act, Align, Cx, El, Role, col, rich, row, span, text};

type V = El<App>;

/// Anthropic's API.
pub const API: &str = "https://api.anthropic.com/v1";
/// Where a key is made.
pub const CONSOLE: &str = "https://platform.claude.com/settings/keys";

/// The key and, when the list could not be had, the model's name, as typed.
const KEY: &str = "claude-key";
const NAME: &str = "claude-model";

/// Whether `url` is Anthropic's own API.
pub fn is_anthropic(url: &str) -> bool {
    url.trim_end_matches('/') == "https://api.anthropic.com" || url.starts_with(API)
}

/// What is being set up.
#[derive(Debug, Default)]
pub struct Page {
    /// How many requests have been made: each is kept under a key of its own, so the answer to
    /// one that was left is not taken for the answer to the next.
    asks: u32,
    /// What the list and its answer are kept under.
    list: String,
    /// The request whose answer was brought into view.
    shown: String,
    /// The key the list was asked with: the list is that key's alone.
    listed_for: String,
    /// The model picked from the list, when not the preferred one.
    picked: Option<String>,
    /// The key and the model being checked, then saved.
    checking: Option<Checking>,
}

#[derive(Debug, Clone)]
struct Checking {
    key: String,
    model: String,
    /// What the check, and then the saving, is kept under.
    step: String,
    saving: bool,
}

/// What a new request is kept under.
fn ask_as(page: &mut Page, what: &str) -> String {
    page.asks += 1;
    format!("shell:claude:{what}:{}", page.asks)
}

/// The person left: nothing that is on its way is kept, and the typed key is forgotten.
pub fn end(app: &mut App) {
    app.forms.forget(KEY);
    app.forms.forget(NAME);
    app.shell.claude = Page {
        asks: app.shell.claude.asks,
        ..Page::default()
    };
}

/// What `check_provider` lists.
#[derive(Debug, Deserialize)]
struct Listed {
    models: Vec<Model>,
    preferred: String,
}

#[derive(Debug, Deserialize)]
struct Model {
    id: String,
    name: String,
}

fn typed<'a>(app: &'a App, field: &str) -> &'a str {
    app.forms.typed(field).unwrap_or_default().trim()
}

/// The list that was asked for with the key as it is now typed.
fn listed(app: &App) -> Option<Listed> {
    let saves = &app.state.pages.saves;
    let list = &app.shell.claude.list;
    if !asked(app) || saves.busy(list) || saves.failure(list).is_some() {
        return None;
    }
    Listed::deserialize(saves.output(list)?).ok()
}

fn asked(app: &App) -> bool {
    let key = typed(app, KEY);
    !key.is_empty() && app.shell.claude.listed_for == key
}

/// "Continue": the models of the typed key are asked for.
fn list(app: &mut App) {
    let key = typed(app, KEY).to_owned();
    let on_its_way = asked(app) && app.state.pages.saves.busy(&app.shell.claude.list);
    if key.is_empty() || on_its_way {
        return;
    }
    let page = &mut app.shell.claude;
    page.listed_for.clone_from(&key);
    page.picked = None;
    page.checking = None;
    page.list = ask_as(page, "list");
    let list = page.list.clone();
    app.run(
        &list,
        "check_provider",
        json!({"url": API, "key": key}),
        &[],
    );
}

/// The model "Use Claude" would use: the one picked from the list or preferred by the service,
/// else the name typed.
fn model(app: &App) -> Option<String> {
    let model = match listed(app) {
        Some(list) => app.shell.claude.picked.clone().unwrap_or(list.preferred),
        None => typed(app, NAME).to_owned(),
    };
    (!model.is_empty()).then_some(model)
}

fn busy(app: &App) -> bool {
    let checking = app.shell.claude.checking.as_ref();
    checking.is_some_and(|c| app.state.pages.saves.busy(&c.step))
}

/// "Use Claude": the key is tried with the model before anything is kept.
fn check(app: &mut App) {
    let key = typed(app, KEY).to_owned();
    let Some(model) = model(app) else {
        return;
    };
    if key.is_empty() || busy(app) {
        return;
    }
    let step = ask_as(&mut app.shell.claude, "check");
    app.shell.claude.checking = Some(Checking {
        key: key.clone(),
        model: model.clone(),
        step: step.clone(),
        saving: false,
    });
    app.run(
        &step,
        "check_provider",
        json!({"url": API, "key": key, "model": model}),
        &[],
    );
}

/// What was typed changed: an answer about what was typed before is not wanted any more.
fn retyped(app: &mut App, field: &str, new: &str) {
    app.state.pages.saves.edit(field);
    app.forms.set(field, new);
    app.shell.claude.checking = None;
}

/// After the lines that came: a key that was checked is saved, one that was saved is no longer
/// kept in the window, and what an answer added is brought into view.
pub fn after_lines(app: &mut App, act: &mut Act) {
    let checking = app.shell.claude.checking.as_ref();
    let newest = checking.map_or(&app.shell.claude.list, |c| &c.step);
    if !newest.is_empty()
        && !app.state.pages.saves.busy(newest)
        && app.shell.claude.shown != *newest
    {
        app.shell.claude.shown = newest.clone();
        // Whichever of the two main buttons is there.
        act.scroll_into_view("claude-continue");
        act.scroll_into_view("claude-use");
    }
    let Some(checking) = app.shell.claude.checking.clone() else {
        return;
    };
    let saves = &app.state.pages.saves;
    let step = checking.step.as_str();
    if saves.busy(step) || saves.failure(step).is_some() || saves.output(step).is_none() {
        return;
    }
    if checking.saving {
        app.forms.set_open(crate::settings::REPLACE_KEY, false);
        end(app);
    } else {
        let step = ask_as(&mut app.shell.claude, "save");
        app.shell.claude.checking = Some(Checking {
            saving: true,
            step: step.clone(),
            ..checking.clone()
        });
        app.run(
            &step,
            "set_provider",
            json!({"url": API, "key": checking.key, "model": checking.model}),
            &[crate::first_run::PROVIDER, crate::settings::PROVIDER],
        );
    }
}

/// What the last step said, for the key as it is typed now.
fn failed(app: &App) -> Option<&str> {
    let saves = &app.state.pages.saves;
    let checking = app.shell.claude.checking.as_ref();
    let checked = checking.and_then(|c| saves.error(&c.step));
    let list = &app.shell.claude.list;
    checked.or_else(|| asked(app).then(|| saves.error(list)).flatten())
}

/// A primary button that says what it is doing while it does it.
fn primary(k: &Tokens, key: &str, label: &str, ready: bool, press: fn(&mut App)) -> V {
    let button =
        forms::action(k, key, label, Kind::Primary, false, ready).justify(weft::Justify::Center);
    if ready {
        button.on_press(press)
    } else {
        button
    }
}

fn labelled(k: &Tokens, label: &str, field: V) -> V {
    col()
        .gap(SPACE_1)
        .child(words(label, SIZE_UI, LEADING, k.fg))
        .child(field)
}

/// Where a key is had and who bills for it, the Console a link that opens only when pressed.
fn where_from(k: &Tokens) -> V {
    rich([
        span("Get a key in the ").color(k.fg_muted),
        span("Claude Console")
            .color(k.accent)
            .underline()
            .link(CONSOLE),
        span(". Anthropic bills you for what the key uses.").color(k.fg_muted),
    ])
    .key("claude-console")
    .font_size(SIZE_SMALL)
    .line_height(LEADING_SMALL)
    .on_link(|_: &mut App, act, url| open_link(act, url))
}

/// The list of the key's models, one of which is taken. It scrolls past a few.
fn models(app: &App, k: &Tokens, list: &Listed) -> V {
    let picked = app.shell.claude.picked.as_ref().unwrap_or(&list.preferred);
    // The model being tried is the one that will be saved.
    let held = busy(app);
    let rows = list.models.iter().map(|model| {
        let on = model.id == *picked;
        let id = model.id.clone();
        let row = controls::button(k, format!("claude-pick-{}", model.id), &model.name, false);
        row.checked(on)
            .fill(weft::Color::TRANSPARENT)
            .h(CONTROL_H)
            .pad_xy(SPACE_2, 0.0)
            .gap(SPACE_2)
            .hover_fill(if on {
                weft::Color::TRANSPARENT
            } else {
                k.bg_hover
            })
            .children(on.then(|| controls::chosen(k, "claude-models", &model.id)))
            .disabled(held)
            .on_press(move |app: &mut App| {
                if !busy(app) {
                    app.shell.claude.picked = Some(id.clone());
                    app.shell.claude.checking = None;
                }
            })
            .child(
                sign(
                    if on {
                        Glyph::CircleCheck
                    } else {
                        Glyph::Circle
                    },
                    ICON,
                    if on { k.fg } else { k.fg_muted },
                )
                .shrink(0.0),
            )
            .child(
                text(model.name.as_str())
                    .max_lines(1)
                    .font_size(SIZE_UI)
                    .line_height(LEADING)
                    .color(k.fg),
            )
    });
    col()
        .key("claude-models")
        .role(Role::Group)
        .label("Model")
        // Five rows and a half: the half says that there is more.
        .max_h(5.5 * CONTROL_H + 2.0 * SPACE_1)
        .scroll_y()
        .pad(SPACE_1)
        .radius(RADIUS_M)
        .fill(k.bg_field)
        .shadow(weft::Shadow::inset(0.0, 0.0, 0.0, 1.0, k.border))
        .children(rows)
}

/// The fields of a Claude key, in the order they are filled.
pub fn form(cx: &Cx, app: &App, k: &Tokens) -> V {
    let key = forms::field(app, k, KEY, "Claude API key", "")
        .placeholder("sk-ant-…")
        .masked(true)
        .on_change(|app: &mut App, _, new| retyped(app, KEY, new))
        .on_submit(|app: &mut App, _| list(app))
        .build(cx)
        .w_full();
    let mut form = col()
        .key("claude-form")
        .gap(SPACE_3)
        .child(labelled(k, "API key", key))
        .child(where_from(k));
    let error = failed(app);
    let saves = &app.state.pages.saves;
    let say = |why: &str| {
        words(why, SIZE_UI, LEADING, k.danger)
            .key("claude-error")
            .role(Role::Alert)
    };
    let use_it = |ready: bool| {
        let label = if busy(app) {
            "Checking…"
        } else {
            "Use Claude"
        };
        primary(k, "claude-use", label, ready && !busy(app), check)
    };
    let page_list = app.shell.claude.list.as_str();
    if asked(app) && saves.busy(page_list) {
        return form.child(primary(
            k,
            "claude-continue",
            "Checking the key…",
            false,
            list,
        ));
    }
    if let Some(list) = listed(app) {
        form = form.child(labelled(k, "Model", models(app, k, &list)));
        form = form.children(error.map(say));
        return form.child(use_it(true));
    }
    form = form.children(error.map(say));
    // Only when the list could not be had is a model's name of any use: not when the key, its
    // account or the server is what is wrong.
    let listless = asked(app)
        && saves.failure(page_list).is_some_and(|f| {
            matches!(
                f.code.as_str(),
                "models_failed" | "unreachable" | "server_error" | "rate_limited"
            )
        });
    if !listless {
        let ready = !typed(app, KEY).is_empty();
        return form.child(primary(k, "claude-continue", "Continue", ready, list));
    }
    // The list could not be had: a model's name can be typed, or the list asked for again.
    let name = forms::field(app, k, NAME, "Model", "")
        .placeholder("the model's name")
        .on_change(|app: &mut App, _, new| retyped(app, NAME, new))
        .on_submit(|app: &mut App, _| check(app))
        .build(cx)
        .w_full();
    form.child(labelled(k, "Model", name)).child(
        row()
            .align(Align::Center)
            .gap(SPACE_2)
            .child(use_it(!typed(app, NAME).is_empty()).grow(1.0))
            .child(
                forms::action(
                    k,
                    "claude-continue",
                    "Try the list again",
                    Kind::Ghost,
                    false,
                    true,
                )
                .on_press(list),
            ),
    )
}
