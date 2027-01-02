//! Notes vault: the one folder of the person's notes. A folder is checked first, so that what
//! choosing it takes away is shown before it is used; the service keeps and enforces it.

use crate::app::App;
use crate::forms::{self, Kind};
use crate::settings::{Section, load_problem, loading, run_key, with_error};
use crate::tokens::*;
use serde::Deserialize;
use serde_json::json;
use weft::{El, OpenOptions, col, row};

type V = El<App>;

/// The folder panel's tag.
pub const PANEL: &str = "settings-vault";
/// The resource of the chosen vault.
pub const VAULT: &str = "settings:vault";
/// The folder the person picked and has not used yet.
const PICKED: &str = "settings:vault:picked";
const BOT: &str = "settings:vault:bot:";

fn check_key() -> String {
    run_key("vault-check")
}

fn save_key() -> String {
    run_key("vault")
}

#[derive(Debug, Deserialize)]
struct Read {
    vault: Option<Vault>,
}

#[derive(Debug, Deserialize)]
struct Vault {
    path: String,
    bots: Vec<String>,
    blocked: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Checked {
    path: String,
    blockers: Vec<Blocker>,
    losses: Vec<String>,
    warnings: Vec<String>,
    accept: String,
}

#[derive(Debug, Deserialize)]
struct Blocker {
    what: String,
}

/// The panel was answered: the folder is checked, not yet used.
pub fn chosen(app: &mut App, path: &std::path::Path) {
    let path = path.to_string_lossy().into_owned();
    app.forms.set(PICKED, &path);
    app.forms.forget_prefix(BOT);
    app.run(&check_key(), "check_vault", json!({"path": path}), &[]);
}

/// Nothing stays picked once the service has kept the choice.
pub fn forget_when_saved(app: &mut App) {
    // A folder picked since is another question.
    if app.state.pages.saves.saved(&save_key()) && app.forms.as_sent(PICKED) {
        forget(app);
    }
}

fn forget(app: &mut App) {
    app.forms.forget(PICKED);
    app.forms.forget_prefix(BOT);
}

fn save(app: &mut App, command: &str, fields: serde_json::Value) {
    app.run(&save_key(), command, fields, &[VAULT]);
}

fn choose_button(k: &Tokens, words: &str) -> V {
    forms::action(k, "settings-vault-choose", words, Kind::Fill, false, true).on_press_with(
        |_, act| {
            act.open_panel(
                PANEL,
                OpenOptions::new()
                    .directories(true)
                    .title("Choose the notes vault"),
            );
        },
    )
}

/// A switch for each bot: may it read the notes and propose changes. `on` says how it stands,
/// `toggle` what a press does.
fn bots(
    app: &App,
    k: &Tokens,
    on: impl Fn(&str) -> bool,
    able: bool,
    toggle: impl Fn(&mut App, &str) + Clone + 'static,
) -> Vec<V> {
    (app.state.bots.iter())
        .map(|bot| {
            let (id, toggle) = (bot.id.clone(), toggle.clone());
            forms::setting(
                k,
                &bot.name,
                None,
                forms::bare_switch(
                    k,
                    format!("settings-vault-bot-{}", bot.id),
                    &format!("{} may read the notes and propose changes", bot.name),
                    on(&bot.id),
                    able,
                    move |app: &mut App| toggle(app, &id),
                ),
            )
        })
        .collect()
}

/// The picked folder: what stands in its way, what it takes away, who reads it.
fn picked(app: &App, k: &Tokens, checked: &Checked) -> Vec<V> {
    let mut rows = vec![forms::note(k, &checked.path)];
    rows.extend(checked.blockers.iter().map(|b| forms::error(k, &b.what)));
    let mut buttons = Vec::new();
    if checked.blockers.is_empty() {
        rows.extend(
            (checked.losses.iter().chain(&checked.warnings)).map(|says| forms::paragraph(k, says)),
        );
        rows.push(forms::paragraph(
            k,
            "Which bots may read the notes and propose changes:",
        ));
        rows.extend(bots(
            app,
            k,
            |id| app.forms.is_open(&format!("{BOT}{id}")),
            true,
            |app, id| app.forms.toggle(&format!("{BOT}{id}")),
        ));
        let (path, accept) = (checked.path.clone(), checked.accept.clone());
        buttons.push(
            forms::action(
                k,
                "settings-vault-use",
                "Use this folder",
                Kind::Primary,
                false,
                true,
            )
            .on_press(move |app: &mut App| {
                let bots: Vec<&str> = (app.state.bots.iter())
                    .filter(|b| app.forms.is_open(&format!("{BOT}{}", b.id)))
                    .map(|b| b.id.as_str())
                    .collect();
                let fields = json!({"path": path, "bots": bots, "accept": accept});
                app.forms.send(&[PICKED]);
                save(app, "set_vault", fields);
            }),
        );
    }
    buttons.push(choose_button(k, "Choose another…"));
    buttons.push(
        forms::action(
            k,
            "settings-vault-cancel",
            "Cancel",
            Kind::Fill,
            false,
            true,
        )
        .on_press(forget),
    );
    rows.push(forms::actions(buttons).pad_xy(0.0, SPACE_2));
    rows
}

fn kept(app: &App, k: &Tokens, vault: &Vault) -> Vec<V> {
    let mut rows = vec![forms::note(k, &vault.path)];
    rows.extend(vault.blocked.iter().map(|why| forms::error(k, why)));
    rows.push(forms::paragraph(
        k,
        "A bot switched on here also reads the notes and proposes changes in its scheduled routines and channel conversations, so an answer in a channel can hold text from your notes. A run that only reads gets nothing.",
    ));
    let now = vault.bots.clone();
    rows.extend(bots(
        app,
        k,
        |id| vault.bots.iter().any(|b| b == id),
        // The whole list is sent: a second change before the first is known would undo it.
        !app.state.pages.saves.busy(&save_key()),
        move |app, id| {
            let mut bots = now.clone();
            match bots.iter().position(|b| b == id) {
                Some(at) => drop(bots.remove(at)),
                None => bots.push(id.to_owned()),
            }
            save(app, "set_vault_bots", json!({"bots": bots}));
        },
    ));
    rows.push(
        forms::actions(vec![
            choose_button(k, "Choose another…"),
            forms::action(
                k,
                "settings-vault-leave",
                "Stop using",
                Kind::Fill,
                false,
                true,
            )
            .on_press(|app: &mut App| save(app, "set_vault", json!({"path": null}))),
        ])
        .pad_xy(0.0, SPACE_2),
    );
    rows
}

pub fn group(app: &App, k: &Tokens) -> V {
    let mut rows = vec![forms::paragraph(
        k,
        "Bots read your notes through Bate and propose changes. Nothing is written until you approve it on Today.",
    )];
    rows.extend(loading(app, k, VAULT));
    rows.extend(load_problem(app, k, VAULT));
    if let Some(Read { vault }) = app.state.pages.value::<Read>(VAULT) {
        let saves = &app.state.pages.saves;
        let checked = app
            .forms
            .typed(PICKED)
            .and_then(|_| saves.output(&check_key()))
            .and_then(|out| Checked::deserialize(out).ok());
        let body = match (checked, vault) {
            (Some(checked), _) => picked(app, k, &checked),
            (None, Some(vault)) => kept(app, k, &vault),
            (None, None) => vec![
                row()
                    .child(choose_button(k, "Choose folder…"))
                    .pad_xy(0.0, SPACE_2),
            ],
        };
        rows.push(with_error(
            app,
            k,
            with_error(app, k, col().children(body), &check_key()),
            &save_key(),
        ));
    }
    forms::group(k, Section::Vault.id(), Section::Vault.title(), rows)
}
