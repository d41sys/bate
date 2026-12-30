//! About you: the one note the person writes about themselves, which every bot is told.

use crate::app::App;
use crate::forms::{self, Kind};
use crate::settings::{Section, controls_of, load_problem, loading, run_key, with_error};
use crate::tokens::*;
use serde_json::json;
use weft::{Cx, El, Justify, col, row};

type V = El<App>;

/// The note as the service keeps it (`get_about_you`).
pub const ABOUT: &str = "settings:about";
/// What is typed, until it is saved.
const TEXT: &str = "settings:about:text";
/// As many characters as the service takes.
const MOST: usize = 4000;

/// What was typed is no longer kept apart from the note once the service has it.
pub fn forget_when_saved(app: &mut App) {
    let saves = &app.state.pages.saves;
    if saves.saved(&run_key("about"))
        && let Some(kept) = saves
            .output(&run_key("about"))
            .and_then(|o| o["text"].as_str())
        && (app.forms.typed(TEXT)).is_some_and(|typed| typed.trim() == kept)
        && (app.state.pages.get(ABOUT)).is_some_and(|note| note["text"] == kept)
    {
        app.forms.forget(TEXT);
    }
}

pub fn group(cx: &Cx, app: &App, k: &Tokens) -> V {
    let mut rows = vec![forms::paragraph(
        k,
        "What every bot should know about you: what to call you, what you do, how you like answers. Bots read it and cannot change it.",
    )];
    rows.extend(loading(app, k, ABOUT));
    rows.extend(load_problem(app, k, ABOUT));
    let note = app.state.pages.get(ABOUT);
    if let Some(kept) = note.and_then(|n| n["text"].as_str()) {
        let changed = (app.forms.typed(TEXT)).is_some_and(|typed| typed.trim() != kept);
        let busy = app.state.pages.saves.busy(&run_key("about"));
        let field = forms::area(app, k, TEXT, "About you", kept, 6)
            .placeholder("Call me Sam. I run a small orchard. Short answers, metric units.")
            .max_len(MOST)
            .build(cx);
        let save = forms::action(
            k,
            "settings-about-save",
            "Save",
            Kind::Primary,
            false,
            changed && !busy,
        )
        .on_press(|app: &mut App| {
            let text = app.forms.typed(TEXT).unwrap_or_default().trim().to_owned();
            app.run(
                &run_key("about"),
                "set_about_you",
                json!({"text": text}),
                &[ABOUT],
            );
        });
        let warns = forms::note(
            k,
            "It goes to whatever model a bot answers with, and a bot that answers others in a channel knows it too: leave out what only you should know. An installed agent, such as Claude Code, has it from its next conversation.",
        );
        let foot =
            row()
                .justify(Justify::End)
                .child(controls_of(app, k, &run_key("about"), vec![save]));
        rows.push(with_error(
            app,
            k,
            col()
                .gap(SPACE_2)
                .pad_xy(0.0, SPACE_2)
                .child(field)
                .child(warns)
                .child(foot),
            &run_key("about"),
        ));
    }
    forms::group(k, Section::About.id(), Section::About.title(), rows)
}
