//! `Copy` (another bot like this one), `Export` (one file to import as a new bot) and `Delete` (`copy_bot`, `export_bot`, `delete_bot`). Where the
//! page asks to confirm in a dialog, the confirmation is a card in the group.

use crate::addons::Flow;
use crate::app::App;
use crate::bot_settings_rows::{Ctx, code_span, key, row_of, run, sheet, sheet_danger};
use crate::controls::words;
use crate::forms::{self, Kind};
use crate::state::Bot;
use crate::tokens::*;
use serde::Deserialize;
use serde_json::json;
use weft::{Align, El, rich, row, span};

type V = El<App>;

/// What `export_bot` answers: where the file is, and the commands and addresses in it to look at
/// before sharing.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct Exported {
    path: String,
    check: Vec<Checked>,
    /// What was taken out of it for looking like a key.
    warnings: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct Checked {
    name: String,
    command: String,
}

/// What `copy_bot` answers.
#[derive(Debug, Clone, Deserialize)]
pub struct Copied {
    pub bot: Made,
    /// The connectors that are off until their key or sign-in is given again.
    missing: Vec<String>,
    /// What was taken out of its texts for looking like a key.
    warnings: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Made {
    pub id: String,
}

/// What of a bot its copy may take along: the field of `copy_bot`, the switch's name, what it
/// says, and whether it is on at first.
const PARTS: [(&str, &str, &str, bool); 5] = [
    (
        "settings",
        "Model and limits",
        "Permissions you gave for good stay with the first bot.",
        true,
    ),
    ("skills", "Skills", "", true),
    (
        "connectors",
        "Connectors",
        "Keys and sign-ins are not copied.",
        true,
    ),
    ("routines", "Routines", "They arrive turned off.", false),
    ("notes", "Memory notes", "", false),
];

/// The copy of `bot` that was just made, once the window has it in its list. It is told once.
pub fn copied(app: &mut App, bot: &Bot) -> Option<Copied> {
    let of = key(&bot.id, "copy");
    let saves = &app.state.pages.saves;
    if !saves.saved(&of) {
        return None;
    }
    let made: Copied = serde_json::from_value(saves.output(&of)?.clone()).ok()?;
    if !app.state.bots.iter().any(|b| b.id == made.bot.id) {
        return None;
    }
    app.state.pages.saves.clear(&of);
    close_copy(app, &bot.id);
    Some(made)
}

fn close_copy(app: &mut App, id: &str) {
    app.forms.set_open(&key(id, "copy-ask"), false);
    app.forms.forget(&key(id, "copy-name"));
    for (part, ..) in PARTS {
        app.forms
            .set_open(&key(id, &format!("copy-not-{part}")), false);
    }
    app.state.pages.saves.clear(&key(id, "copy"));
}

/// Over the settings of a bot that is a copy, made just now.
pub fn was_copied(k: &Tokens, copied: &Copied) -> V {
    let mut lines = vec!["This is the copy. Change its instructions, and it is ready.".to_owned()];
    if !copied.missing.is_empty() {
        lines.push(format!(
            "These connectors are off until you sign in or give their key again: {}.",
            copied.missing.join(", ")
        ));
    }
    lines.extend(copied.warnings.iter().cloned());
    forms::tile(
        k,
        lines
            .iter()
            .map(|line| words(line, SIZE_UI, LEADING, k.fg))
            .collect(),
    )
    .key("bot-was-copied")
}

/// `Copy`: a button, and, once it is pressed, what the copy is called and what comes along.
pub fn copy(cx: Ctx<'_>) -> V {
    let k = cx.k;
    let (id, name) = (cx.bot.id.clone(), cx.bot.name.clone());
    let open = forms::action(
        k,
        cx.key("copy-open"),
        "Make a copy…",
        Kind::Fill,
        true,
        true,
    )
    .on_press_with({
        let id = id.clone();
        move |app: &mut App, act| {
            app.state.pages.saves.clear(&key(&id, "copy"));
            let field = key(&id, "copy-name");
            app.forms.set(&field, &format!("{name} copy"));
            app.forms.set_open(&key(&id, "copy-ask"), true);
            act.focus(field);
        }
    });
    let mut rows = vec![
        row_of(cx, "Make a copy")
            .hint("Another bot like this one, with an empty chat.")
            .control(open),
    ];
    if cx.app.forms.is_open(&cx.key("copy-ask")) {
        rows.extend(copy_sheet(cx));
    }
    forms::group(k, "copy", "Copy", rows)
}

fn copy_sheet(cx: Ctx<'_>) -> [V; 2] {
    let k = cx.k;
    let id = cx.bot.id.clone();
    let working = cx.app.state.pages.saves.busy(&cx.key("copy"));
    // A switch keeps that it was turned from what it is at first.
    let on = |app: &App, id: &str, part: &str, first: bool| {
        first != app.forms.is_open(&key(id, &format!("copy-not-{part}")))
    };
    let named = !cx.typed("copy-name", "").trim().is_empty();
    let go = forms::action(
        k,
        cx.key("copy-go"),
        "Make the copy",
        Kind::Primary,
        false,
        named && !working,
    )
    .on_press({
        let id = id.clone();
        move |app: &mut App| {
            let name = app
                .forms
                .value(&key(&id, "copy-name"), "")
                .trim()
                .to_owned();
            let mut fields = json!({"bot": id, "name": name});
            for (part, _, _, first) in PARTS {
                fields[part] = json!(on(app, &id, part, first));
            }
            run(app, &id, "copy", "copy_bot", fields);
        }
    });
    let leave = {
        let id = id.clone();
        move |app: &mut App| close_copy(app, &id)
    };
    let cancel = forms::action(k, cx.key("copy-cancel"), "Cancel", Kind::Ghost, false, true)
        .on_press(leave.clone());
    let mut flow = Flow::new();
    flow.p(forms::field(cx.app, k, &cx.key("copy-name"), "Name of the copy", "").build(cx.ui));
    let switches = PARTS.map(|(part, title, hint, first)| {
        let turned = cx.key(&format!("copy-not-{part}"));
        let now = on(cx.app, &id, part, first);
        row_of(cx, title)
            .hint(Some(hint).filter(|hint| !hint.is_empty()))
            .control(forms::bare_switch(
                k,
                turned.clone(),
                title,
                now,
                !working,
                move |app| app.forms.toggle(&turned),
            ))
    });
    flow.p(weft::col().children(switches));
    let error = cx.failure("copy").map(|why| forms::error(k, &why));
    sheet(
        cx,
        cx.key("copy-sheet"),
        "Make a copy",
        flow,
        error,
        forms::actions(vec![cancel, go]),
        Some(cx.key("copy-name")),
        leave,
    )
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
        if !exported.warnings.is_empty() {
            rows.push(forms::note(
                k,
                "What looked like a key was taken out of the file:",
            ));
            rows.extend(exported.warnings.iter().map(|w| forms::note(k, w)));
        }
        if !exported.check.is_empty() {
            rows.push(forms::note(
                k,
                "Before you share it, check these commands and addresses for keys:",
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
                                span(": "),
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
    .on_press_with(move |app: &mut App, act| {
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
            Kind::Ghost,
            false,
            true,
        )
        .on_press(leave.clone());
        let mut flow = Flow::new();
        flow.p(words(
            format!(
                "Remove {} from Bate and move its folder to the Trash?",
                cx.bot.name
            ),
            SIZE_UI,
            LEADING,
            k.fg,
        ));
        let error = cx.failure("delete").map(|why| forms::error(k, &why));
        rows.extend(sheet(
            cx,
            cx.key("confirm"),
            "Delete this bot?",
            flow,
            error,
            forms::actions(vec![cancel, go]),
            Some(cx.key("delete-cancel")),
            leave,
        ));
    }
    forms::group(k, "delete", "Delete", rows)
}
