//! A routine that starts when a file is added to a folder: how its row says it, and its part of
//! the dialog.

use super::{Dialog, edit, field_key, labelled, note, typed};
use crate::addons::Flow;
use crate::app::App;
use crate::changes::cut_middle;
use crate::controls::{Tip, words};
use crate::forms::{self, Kind};
use crate::tokens::*;
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::Path;
use weft::{Align, Cx, OpenOptions, row};

pub const PANEL: &str = "routines-folder";

/// The characters of a path that stay in view when it is cut: most folders' own names.
const PATH_END: usize = 24;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Folder {
    pub path: String,
    pub ending: Option<String>,
}

impl Folder {
    /// What starts the routine, in words.
    pub fn text(&self) -> String {
        let name = Path::new(&self.path)
            .file_name()
            .map_or(self.path.as_str().into(), |n| n.to_string_lossy());
        match self.ending.as_deref() {
            Some(ending) => format!("When a .{ending} file is added to {name}"),
            None => format!("When a file is added to {name}"),
        }
    }
}

/// The panel was answered.
pub fn chosen(app: &mut App, path: &Path) {
    let path = path.to_string_lossy().into_owned();
    edit(app, |d| d.folder = path);
}

/// What `set_routine` takes for the folder in the dialog.
pub(super) fn sent(app: &App, d: &Dialog) -> Value {
    let mut folder = json!({"path": d.folder});
    let ending = typed(app, "ending").trim();
    if !ending.is_empty() {
        folder["ending"] = json!(ending);
    }
    folder
}

/// The fields of "A file added to a folder".
pub(super) fn fields(flow: &mut Flow, app: &App, cx: &Cx, k: &Tokens, d: &Dialog) {
    let mut path = row()
        .key("routines-folder-path")
        .w(0.0)
        .grow(1.0)
        .align(Align::Center);
    if d.folder.is_empty() {
        path = path.child(words("No folder chosen", SIZE_UI, LEADING, k.fg_muted));
    } else {
        let (start, end) = cut_middle(&d.folder, PATH_END);
        if !start.is_empty() {
            path = path.child(
                words(start, SIZE_UI, LEADING, k.fg)
                    .max_lines(1)
                    .min_w(0.0)
                    .shrink(1.0),
            );
        }
        path = path
            .child(words(end, SIZE_UI, LEADING, k.fg).max_lines(1).shrink(0.0))
            .label(d.folder.clone())
            .tip(d.folder.clone());
    }
    let choose = forms::action(
        k,
        "routines-folder-choose",
        "Choose folder…",
        Kind::Fill,
        false,
        true,
    )
    .on_press_with(|_, act| {
        act.open_panel(
            PANEL,
            OpenOptions::new().directories(true).title("Choose folder"),
        )
    });
    let line = row()
        .gap(SPACE_2)
        .align(Align::Center)
        .child(path)
        .child(choose);
    flow.push(SPACE_3, SPACE_3, labelled(k, "Folder", line));
    flow.push(
        SPACE_3,
        SPACE_3,
        labelled(
            k,
            "Only files that end in (optional)",
            forms::field(
                app,
                k,
                &field_key("ending"),
                "Only files that end in (optional)",
                "",
            )
            .placeholder("pdf")
            .max_len(21)
            .build(cx),
        ),
    );
    flow.p(note(
        k,
        "Only files added after you save count, not those already in the folder. Files that come while it works may wait until you say so.",
    ));
}
