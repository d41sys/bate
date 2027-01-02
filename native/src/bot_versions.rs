//! The earlier texts of a bot's instructions (`list_instruction_versions`): each with what changed
//! from it to the present one, and Bring back.

use crate::addons::Flow;
use crate::app::App;
use crate::bot_settings_rows::{Ctx, key, run, sheet};
use crate::controls::words;
use crate::conversations;
use crate::forms::{self, Kind};
use crate::tokens::*;
use serde::Deserialize;
use serde_json::json;
use weft::{Align, El, col, row};

type V = El<App>;

#[derive(Debug, Clone, Deserialize)]
struct Listed {
    versions: Vec<Version>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Version {
    version: i64,
    /// None for a text from before versions were kept.
    at_ms: Option<i64>,
    diff: String,
}

/// Under the instructions: opens the list, which is read then.
pub fn open(cx: Ctx<'_>) -> V {
    let id = cx.bot.id.clone();
    forms::action(
        cx.k,
        cx.key("versions-open"),
        "Earlier versions…",
        Kind::Fill,
        true,
        true,
    )
    .on_press(move |app: &mut App| {
        app.forms.set_open(&key(&id, "versions"), true);
        app.read_now(
            &key(&id, "versions-read"),
            "list_instruction_versions",
            json!({"bot": id}),
        );
    })
}

pub fn close(app: &mut App, id: &str) {
    app.forms.set_open(&key(id, "versions"), false);
    app.state.pages.saves.clear(&key(id, "versions-back"));
}

/// The list, while it is open.
pub fn sheet_of(cx: Ctx<'_>) -> Option<[V; 2]> {
    if !cx.app.forms.is_open(&cx.key("versions")) {
        return None;
    }
    let k = cx.k;
    let pages = &cx.app.state.pages;
    let read = cx.key("versions-read");
    let listed: Option<Listed> = pages.value(&read);
    let mut flow = Flow::new();
    match &listed {
        _ if pages.error(&read).is_some() => {}
        None => flow.p(forms::note(k, "Reading the earlier versions…")),
        Some(listed) if listed.versions.is_empty() => flow.p(forms::note(
            k,
            "None yet. When you change the instructions, the text from before is kept here.",
        )),
        Some(listed) => {
            let says = "Each shows what changed from it to the instructions the bot has now.";
            flow.p(words(says, SIZE_SMALL, LEADING_SMALL, k.fg_muted));
            flow.p(col()
                .gap(SPACE_5)
                .children(listed.versions.iter().map(|v| version(cx, v))));
        }
    }
    let why = (pages.error(&read).map(str::to_owned)).or_else(|| cx.failure("versions-back"));
    let leave = {
        let id = cx.bot.id.clone();
        move |app: &mut App| close(app, &id)
    };
    let done = forms::action(
        k,
        cx.key("versions-close"),
        "Close",
        Kind::Ghost,
        false,
        true,
    )
    .on_press(leave.clone());
    Some(sheet(
        cx,
        cx.key("versions-sheet"),
        "Earlier versions of the instructions",
        flow.flush(),
        why.map(|why| forms::error(k, &why)),
        forms::actions(vec![done]),
        None,
        leave,
    ))
}

fn version(cx: Ctx<'_>, v: &Version) -> V {
    let k = cx.k;
    let (app, id, number) = (cx.app, cx.bot.id.clone(), v.version);
    let when = match v.at_ms {
        Some(at) => conversations::when(at, app.now, &app.zone),
        None => "The first one kept".to_owned(),
    };
    let working = app.state.pages.saves.busy(&cx.key("versions-back"));
    let back = forms::action(
        k,
        cx.key(&format!("versions-back-{number}")),
        "Bring back",
        Kind::Fill,
        true,
        !working,
    )
    .on_press(move |app: &mut App| {
        run(
            app,
            &id,
            "versions-back",
            "restore_instructions",
            json!({"bot": id, "version": number}),
        );
    });
    col()
        .gap(SPACE_2)
        .child(
            row()
                .align(Align::Center)
                .gap(SPACE_2)
                .child(
                    words(&when, SIZE_UI, LEADING, k.fg)
                        .weight(WEIGHT_STRONG)
                        .w(0.0)
                        .grow(1.0),
                )
                .child(back),
        )
        .child(
            col()
                .radius(RADIUS_L)
                .clip()
                .fill(k.bg_soft)
                .pad_xy(0.0, SPACE_2)
                .child(crate::notes::difference(
                    k,
                    &format!("version-{number}"),
                    &v.diff,
                )),
        )
}
