//! "Archive all" of the conversation list, and the line that takes back what was archived last.

use crate::app::{App, Popover};
use crate::controls::{self, words};
use crate::conversations;
use crate::lists::foot_row;
use crate::tokens::*;
use weft::{Align, El, Role, row};

/// The line about what was archived last can be taken back now: the list that shows it is open,
/// and no name is being written in it.
pub fn can_undo(app: &App) -> bool {
    app.popover == Some(Popover::Conversations) && app.renaming.is_none() && here(app).is_some()
}

/// Undo of the line, and of ⌘Z.
pub fn undo(app: &mut App) {
    if can_undo(app) {
        let requests = app.state.undo_archive();
        app.send_all(requests);
    }
}

/// How many conversations of the open bot were archived last.
fn here(app: &App) -> Option<usize> {
    let away = app.state.put_away.as_ref()?;
    let open = app.state.open.as_ref()?;
    (away.bot == open.bot).then_some(away.conversations.len())
}

/// The lines of the list. One conversation has an Archive of its own, so "all" begins at two.
pub fn lines(app: &App, k: &Tokens) -> Vec<El<App>> {
    let mut lines = Vec::new();
    if let Some(n) = here(app) {
        lines.push(
            row()
                .key("archived-last")
                .role(Role::Status)
                .shrink(0.0)
                .h(CONTROL_H)
                .gap(SPACE_2)
                .align(Align::Center)
                .pad_edges(weft::Edges {
                    left: SPACE_3,
                    // Its word ends where the quiet words of the other lines do.
                    right: SPACE_1,
                    ..weft::Edges::default()
                })
                .child(
                    words(format!("{n} archived"), SIZE_UI, LEADING, k.fg_muted)
                        .w(0.0)
                        .grow(1.0),
                )
                .child(
                    controls::ghost(k, "archive-undo".to_owned(), "Undo", "Undo", false)
                        .on_press(undo),
                ),
        );
    }
    let shown = app
        .state
        .open
        .as_ref()
        .and_then(|o| o.conversation.as_deref())
        .unwrap_or_default();
    let many = conversations::archivable(&app.state.conversations, shown).count();
    if many > 1 {
        lines.push(
            foot_row(k, "archive-all", "Archive all", &many.to_string(), false)
                .describe("Not the open one, nor what is pinned, at work or waiting for you")
                .on_press(|app: &mut App| {
                    app.acting = None;
                    let requests = app.state.archive_all();
                    app.send_all(requests);
                }),
        );
    }
    lines
}
