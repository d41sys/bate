//! Updates (`Updates.tsx`): the version, a check, and the install of a release the service has
//! downloaded and verified.

use crate::app::App;
use crate::forms::{self, Kind};
use crate::settings::{Section, UPDATE, loading, problem, run_key, small};
use crate::tokens::*;
use serde::Deserialize;
use serde_json::json;
use weft::El;

type V = El<App>;

#[derive(Debug, Deserialize)]
struct Update {
    state: String,
    current: String,
    #[serde(default)]
    available: Option<String>,
    #[serde(default)]
    error: Option<String>,
}

/// What the state of the update says, under the version.
fn says(state: &str) -> &'static str {
    match state {
        "off" => "This build has no update key, so it does not update itself.",
        "current" => "It is up to date.",
        "checking" => "Checking…",
        "waiting" => "Waiting for the replies and tables to end. Bate restarts then.",
        "ready" => "Installs when no reply or table is running.",
        _ => "",
    }
}

pub fn group(app: &App, k: &Tokens) -> V {
    let pages = &app.state.pages;
    let update = pages.value::<Update>(UPDATE);
    let mut rows = Vec::new();
    rows.extend(loading(app, k, UPDATE));
    if let Some(update) = &update {
        let ready = update
            .available
            .as_deref()
            .filter(|_| update.state == "ready" || update.state == "waiting");
        let says = says(&update.state);
        let hint = match ready {
            Some(version) => format!("Version {version} is ready. {says}"),
            None => says.to_owned(),
        };
        let mut buttons = Vec::new();
        if update.state != "off" {
            buttons.push(
                small(
                    k,
                    "settings-check-update",
                    "Check for updates",
                    Kind::Fill,
                    update.state != "checking",
                )
                .on_press(|app: &mut App| {
                    app.run(&run_key("update"), "check_update", json!({}), &[UPDATE]);
                }),
            );
        }
        if let Some(version) = ready {
            buttons.push(
                small(
                    k,
                    "settings-install-update",
                    &format!("Install {version}"),
                    Kind::Primary,
                    update.state != "waiting",
                )
                .on_press(|app: &mut App| {
                    app.run(&run_key("update"), "install_update", json!({}), &[UPDATE]);
                }),
            );
        }
        rows.push(forms::setting(
            k,
            &format!("Bate {}", update.current),
            (!hint.is_empty()).then_some(hint.as_str()),
            weft::row()
                .gap(SPACE_2)
                .align(weft::Align::Center)
                .children(buttons),
        ));
    }
    let why = pages
        .saves
        .error(&run_key("update"))
        .or_else(|| pages.error(UPDATE))
        .or_else(|| update.as_ref().and_then(|u| u.error.as_deref()));
    rows.extend(why.filter(|why| !why.is_empty()).map(|why| problem(k, why)));
    forms::group(k, Section::Updates.id(), Section::Updates.title(), rows)
}
