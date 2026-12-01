//! `Export` (one file to import as a new bot) and `Delete` (`export_bot`, `delete_bot`). Where the
//! page asks to confirm in a dialog, the confirmation is a card in the group.

use crate::addons::Flow;
use crate::app::App;
use crate::bot_settings_rows::{
    Ctx, code_span, key, row_of, run, sheet, sheet_danger, sheet_title,
};
use crate::controls::words;
use crate::forms::{self, Kind};
use crate::tokens::*;
use serde::Deserialize;
use serde_json::json;
use weft::{Align, El, rich, row, span};

type V = El<App>;

/// What `export_bot` answers: where the file is, and the commands in it to look at before sharing.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct Exported {
    path: String,
    check: Vec<Checked>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct Checked {
    name: String,
    command: String,
}

pub fn export(cx: Ctx<'_>) -> V {
    let k = cx.k;
    let notes_key = cx.key("export-notes");
    let with_notes = cx.app.forms.is_open(&notes_key);
    let (id, notes) = (cx.bot.id.clone(), notes_key.clone());
    let mut rows: Vec<V> = vec![
        row_of(cx, "With notes")
            .hint("Its memory notes go in the file too.")
            .control(forms::bare_switch(
                k,
                notes_key,
                "With notes",
                with_notes,
                true,
                move |app| app.forms.toggle(&notes),
            )),
        row_of(cx, "Export bot")
            .hint("One file to import as a new bot. No sign-ins, keys or chats.")
            .saved("export")
            .failing("export")
            .control(
                crate::controls::small(k, cx.key("export"), "Export bot", "Export bot", false)
                    .on_press(move |app: &mut App| {
                        let notes = app.forms.is_open(&key(&id, "export-notes"));
                        run(
                            app,
                            &id,
                            "export",
                            "export_bot",
                            json!({"bot": id, "notes": notes}),
                        )
                    }),
            ),
    ];
    let exported = cx
        .app
        .state
        .pages
        .saves
        .output(&cx.key("export"))
        .and_then(|v| serde_json::from_value::<Exported>(v.clone()).ok());
    if let Some(exported) = exported {
        rows.push(
            rich([span("Saved to "), code_span(k, &exported.path)])
                .key(cx.key("exported"))
                .font_size(SIZE_SMALL)
                .line_height(LEADING_SMALL)
                .color(k.fg_muted)
                .pad_xy(0.0, SPACE_2),
        );
        if !exported.check.is_empty() {
            rows.push(forms::note(
                k,
                "Before you share it, check these commands for keys:",
            ));
            rows.push(weft::col().gap(SPACE_1).pad_xy(0.0, SPACE_2).children(
                exported.check.iter().enumerate().map(|(n, c)| {
                    row()
                        .key(cx.key(&format!("export-check-{n}")))
                        .min_h(ROW_H_L)
                        .pad_xy(0.0, SPACE_2)
                        .gap(SPACE_3)
                        .align(Align::Center)
                        .child(
                            rich([
                                span(c.name.clone()).weight(WEIGHT_STRONG),
                                code_span(k, &c.command),
                            ])
                            .font_size(SIZE_UI)
                            .line_height(LEADING)
                            .color(k.fg)
                            .w(0.0)
                            .grow(1.0),
                        )
                }),
            ));
        }
    }
    forms::group(k, "export", "Export", rows)
}

/// `Delete`: a button, and, once it is pressed, the question.
pub fn delete(cx: Ctx<'_>) -> V {
    let k = cx.k;
    let asked = cx.app.forms.is_open(&cx.key("confirm-delete"));
    let (id, confirm, cancel) = (
        cx.bot.id.clone(),
        cx.key("confirm-delete"),
        cx.key("delete-cancel"),
    );
    let ask = forms::action(
        k,
        cx.key("delete"),
        "Delete this bot…",
        Kind::Danger,
        true,
        true,
    )
    .on_press_with(move |app, act| {
        app.forms.set_open(&confirm, true);
        app.state.pages.saves.clear(&key(&id, "delete"));
        // Cancel holds the focus, so that a stray Enter does not delete.
        act.focus(cancel.clone());
    });
    let mut rows: Vec<V> = vec![
        row_of(cx, "Delete this bot")
            .hint("Its folder moves to the Trash.")
            .control(ask),
    ];
    if asked {
        let working = cx.app.state.pages.saves.busy(&cx.key("delete"));
        let id = cx.bot.id.clone();
        let leave = {
            let (id, confirm) = (id.clone(), cx.key("confirm-delete"));
            move |app: &mut App| {
                app.forms.set_open(&confirm, false);
                app.state.pages.saves.clear(&key(&id, "delete"));
            }
        };
        let go = sheet_danger(k, cx.key("delete-go"), "Delete", !working).on_press({
            let id = id.clone();
            move |app: &mut App| {
                app.state.pages.saves.start(&key(&id, "delete"));
                app.run(&key(&id, "delete"), "delete_bot", json!({"bot": id}), &[]);
            }
        });
        let cancel = forms::action(
            k,
            cx.key("delete-cancel"),
            "Cancel",
            Kind::Fill,
            false,
            true,
        )
        .on_press(leave.clone());
        let mut flow = Flow::new();
        flow.push(SPACE_5, SPACE_2, sheet_title(k, "Delete this bot?"));
        flow.p(words(
            format!(
                "Remove {} from Bate and move its folder to the Trash?",
                cx.bot.name
            ),
            SIZE_UI,
            LEADING,
            k.fg,
        ));
        if let Some(why) = cx.failure("delete") {
            flow.p(forms::error(k, &why));
        }
        rows.push(sheet(
            cx,
            cx.key("confirm"),
            "Delete this bot?",
            flow,
            forms::actions(vec![go, cancel]),
            Some(cx.key("delete-cancel")),
            leave,
        ));
    }
    forms::group(k, "delete", "Delete", rows)
}
