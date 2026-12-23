//! A project's Bots (`ProjectBots` of `Projects.tsx`): who is in it, and the dialog that adds,
//! removes or makes them.

use crate::addons;
use crate::app::App;
use crate::controls::words;
use crate::forms::{self, Kind};
use crate::projects::{self, bot_label, note};
use crate::state::Project;
use crate::tokens::*;
use crate::view::avatar;
use weft::{Align, Cx, El, Justify, Role, row};

type V = El<App>;

/// The keys of the page.
pub const EDIT: &str = "pbots-edit";

/// What the screen asks for when it is shown.
pub fn enter(app: &mut App) -> Vec<String> {
    app.projects.dialog = None;
    Vec::new()
}

/// The screen's body, under its header.
pub fn body(app: &App, cx: &Cx, k: &Tokens, project: &Project) -> V {
    let members: Vec<_> = project
        .bots
        .iter()
        .map(|id| app.state.bots.iter().find(|b| &b.id == id))
        .collect();
    let agents: Vec<String> = project
        .bots
        .iter()
        .filter(|id| {
            app.state.bots.iter().any(|b| {
                // Only an agent run directly (`cli`) is left without them.
                &b.id == *id
                    && b.agent
                        .as_ref()
                        .is_some_and(|a| a.first().is_some_and(|w| w == "cli"))
            })
        })
        .map(|id| bot_label(app, id))
        .collect();
    let mut flow = addons::Flow::new();
    flow.p(note(
        k,
        "A bot kept in its folder can read and change everything in the project's folder.",
    ));
    if !agents.is_empty() {
        flow.p(note(
            k,
            &format!(
                "{}: an agent run this way is not given the project's notes, and may not be given its instructions.",
                agents.join(", ")
            ),
        ));
    }
    if project.bots.is_empty() {
        flow.p(
            words("No bots in this project yet.", SIZE_UI, LEADING, k.fg_muted)
                .key("pbots-empty")
                .role(Role::Text),
        );
    }
    let tiles: Vec<V> = members
        .iter()
        .zip(&project.bots)
        .map(|(bot, id)| {
            let mut line = row().gap(SPACE_3).align(Align::Center);
            if let Some(b) = bot {
                line = line.child(avatar(b, AVATAR, k));
            }
            let name = bot.map_or("(deleted bot)", |b| b.name.as_str());
            addons::tile(
                k,
                format!("pbots-row-{id}"),
                line.child(words(name, SIZE_UI, LEADING, k.fg)),
                Vec::new(),
            )
        })
        .collect();
    flow.push(SPACE_2, SPACE_2, addons::rows(tiles));
    let owned = project.clone();
    flow.push(
        0.0,
        0.0,
        row().justify(Justify::Start).child(
            forms::action(k, EDIT, "Add or remove bots…", Kind::Fill, false, true)
                .on_press(move |app: &mut App| projects::open_dialog(app, Some(&owned), "pbots:")),
        ),
    );
    addons::page_body("pbots-page", THREAD_W, flow.col()).children(projects::dialog(app, cx, k))
}
