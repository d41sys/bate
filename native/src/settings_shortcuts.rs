//! Shortcuts: the one folder of the Shortcuts app that a bot may list and run from. The service
//! keeps it (`shortcutsFolder`) and only this window may set it; empty means every shortcut.

use crate::app::App;
use crate::forms::{self, Kind};
use crate::settings::{CARET_ROOM, SHORTCUTS, Section, load_problem, loading, run_key, with_error};
use crate::tokens::*;
use serde::Deserialize;
use serde_json::json;
use weft::{Cx, El};

type V = El<App>;

/// The field the folder is typed in.
pub const FIELD: &str = "settings:shortcuts-folder";
/// Where the change is run: its "Saved" and its error.
pub fn save_key() -> String {
    run_key("shortcuts-folder")
}

#[derive(Debug, Deserialize)]
struct Folder {
    #[serde(rename = "shortcutsFolder")]
    folder: Option<String>,
}

fn save(app: &mut App, folder: &str) {
    app.forms.send(&[FIELD]);
    app.run(
        &save_key(),
        "set_shortcuts_folder",
        json!({"shortcutsFolder": folder.trim()}),
        &[SHORTCUTS],
    );
}

pub fn group(cx: &Cx, app: &App, k: &Tokens) -> V {
    let mut rows = Vec::new();
    rows.extend(loading(app, k, SHORTCUTS));
    rows.extend(load_problem(app, k, SHORTCUTS));
    if let Some(Folder { folder }) = app.state.pages.value::<Folder>(SHORTCUTS) {
        let kept = folder.clone().unwrap_or_default();
        let field = forms::field(app, k, FIELD, "Shortcuts folder", &kept)
            .placeholder("Every shortcut")
            .on_change(|app: &mut App, _, new| {
                app.state.pages.saves.edit(&save_key());
                app.forms.set(FIELD, new);
            })
            .on_submit(|app: &mut App, _| {
                let typed = app.forms.value(FIELD, "").to_owned();
                save(app, &typed);
            })
            .build(cx)
            .pad_xy(SPACE_3 - CARET_ROOM, 0.0)
            .w_full();
        rows.push(with_error(
            app,
            k,
            forms::setting_wide(
                k,
                "Folder",
                Some("Bots list and run only the shortcuts in this folder of the Shortcuts app: its name or its identifier. Empty: every shortcut."),
                field,
            ),
            &save_key(),
        ));
        let typed = app.forms.value(FIELD, &kept).to_owned();
        let mut buttons = vec![
            forms::action(
                k,
                "settings-shortcuts-save",
                "Save",
                Kind::Primary,
                false,
                typed.trim() != kept,
            )
            .on_press(move |app: &mut App| save(app, &typed)),
        ];
        if folder.is_some() {
            buttons.push(
                forms::action(
                    k,
                    "settings-shortcuts-clear",
                    "Clear",
                    Kind::Fill,
                    false,
                    true,
                )
                .on_press(|app: &mut App| save(app, "")),
            );
        }
        buttons.extend(forms::saved(app, k, &save_key()));
        rows.push(forms::actions(buttons).pad_xy(0.0, SPACE_2));
    }
    forms::group(k, Section::Shortcuts.id(), Section::Shortcuts.title(), rows)
}

/// The typed text is dropped once the service has kept it, so the field shows what is kept.
pub fn forget_when_saved(app: &mut App) {
    if app.state.pages.saves.saved(&save_key()) {
        app.forms.took(FIELD);
    }
}
