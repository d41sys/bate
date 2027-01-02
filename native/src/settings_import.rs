//! Settings, "Import conversations": the export of ChatGPT or Claude is chosen, looked at, and
//! brought in to a bot once the person agrees. The service reads the file; the window shows what it
//! says, and how far an import is, also one that was started before the window was opened.

use crate::app::App;
use crate::controls;
use crate::forms::{self, Kind};
use crate::settings::{Section, load_problem, loading, run_key, with_error};
use crate::times::Calendar;
use crate::tokens::*;
use serde::Deserialize;
use serde_json::json;
use weft::{Cx, El, OpenOptions, Role, col, el, row};

type V = El<App>;

/// The import that runs, or how the last one ended.
pub const IMPORT: &str = "settings:import";
/// The file panel's tag.
pub const PANEL: &str = "settings-import";
/// The file that was chosen, until it is brought in or let go.
const PICKED: &str = "settings:import:path";
/// The bot the conversations go to; empty: a new one.
const INTO: &str = "settings:import:into";

/// Of each file its own: what is said of one that was let go is not said of the next.
fn look_key(path: &str) -> String {
    run_key(&format!("import-look:{path}"))
}

fn start_key() -> String {
    run_key("import")
}

#[derive(Deserialize)]
struct Read {
    import: Option<Status>,
}

#[derive(Deserialize)]
struct Status {
    state: String,
    bot: String,
    done: u64,
    total: u64,
    added: u64,
    known: u64,
    grown: u64,
    empty: u64,
    broken: u64,
    error: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Seen {
    sha256: String,
    app: String,
    new: u64,
    known: u64,
    grown: u64,
    empty: u64,
    broken: u64,
    from_ms: i64,
    to_ms: i64,
    left: Left,
}

#[derive(Deserialize)]
struct Left {
    pictures: u64,
    files: u64,
    tools: u64,
}

/// The panel was answered: the file is looked at, nothing is stored.
pub fn chosen(app: &mut App, path: &std::path::Path) {
    let path = path.to_string_lossy().into_owned();
    // The import before is over: that it was taken on must not let go of this file.
    app.state.pages.saves.edit(&start_key());
    app.forms.set(PICKED, &path);
    app.run(
        &look_key(&path),
        "preview_conversations",
        json!({"path": path}),
        &[],
    );
}

/// Nothing stays picked once the service took the import on.
pub fn forget_when_saved(app: &mut App) {
    if app.state.pages.saves.saved(&start_key()) && app.forms.as_sent(PICKED) {
        forget(app);
    }
}

fn forget(app: &mut App) {
    app.forms.forget(PICKED);
    app.forms.forget(INTO);
}

fn app_name(id: &str) -> &'static str {
    match id {
        "chatgpt" => "ChatGPT",
        _ => "Claude",
    }
}

/// "1 conversation", "12 conversations".
fn counted(n: u64, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

/// The parts that are not zero, as "1 picture, 2 files and 3 tool results"; `None`: all are.
fn listed(parts: &[(u64, &str)]) -> Option<String> {
    let mut said: Vec<String> = (parts.iter().filter(|(n, _)| *n > 0))
        .map(|(n, one)| counted(*n, one))
        .collect();
    let last = said.pop()?;
    Some(match said.is_empty() {
        true => last,
        false => format!("{} and {last}", said.join(", ")),
    })
}

/// What was, or will be, left out of the conversations of a file.
fn left_out(known: u64, grown: u64, empty: u64, broken: u64) -> Vec<String> {
    let mut says = Vec::new();
    if known > 0 {
        says.push(format!("{} here already.", counted(known, "conversation")));
    }
    if grown > 0 {
        says.push(format!(
            "{} of them went on in the other app since: the new messages are not added.",
            grown
        ));
    }
    if empty > 0 {
        says.push(format!(
            "{} without a message.",
            counted(empty, "conversation")
        ));
    }
    if broken > 0 {
        says.push(format!(
            "{} that could not be read.",
            counted(broken, "conversation")
        ));
    }
    says
}

/// What something is and the small lines that go with it.
fn told(k: &Tokens, what: &str, lines: &[String]) -> V {
    let under = (lines.iter())
        .map(|says| controls::words(says.as_str(), SIZE_SMALL, LEADING_SMALL, k.fg_muted))
        .collect();
    forms::named(controls::words(what, SIZE_UI, LEADING, k.fg), under).pad_xy(0.0, SPACE_2)
}

fn choose_button(k: &Tokens, words: &str) -> V {
    forms::action(k, "settings-import-choose", words, Kind::Fill, false, true).on_press_with(
        |_, act| {
            act.open_panel(
                PANEL,
                OpenOptions::new()
                    .extensions(["zip", "json"])
                    .title("Choose the exported conversations"),
            );
        },
    )
}

/// The chosen file: what is in it, where it goes, and the button that brings it in.
fn picked(app: &App, cx: &Cx, k: &Tokens, seen: Seen) -> Vec<V> {
    let other = app_name(&seen.app);
    let (from, to) = (
        app.zone.date(seen.from_ms, true),
        app.zone.date(seen.to_ms, true),
    );
    let mut lines = vec![match from == to {
        true => format!("From {from}."),
        false => format!("From {from} to {to}."),
    }];
    let left = [
        (seen.left.pictures, "picture"),
        (seen.left.files, "file"),
        (seen.left.tools, "tool result"),
    ];
    lines.extend(listed(&left).map(|what| format!("Without {what}: only the words come in.")));
    lines.extend(left_out(seen.known, seen.grown, seen.empty, seen.broken));
    let what = format!("{} from {other}", counted(seen.new, "new conversation"));
    let mut rows = vec![told(k, &what, &lines)];
    let cancel = forms::action(
        k,
        "settings-import-cancel",
        "Cancel",
        Kind::Ghost,
        false,
        true,
    )
    .on_press(forget);
    if seen.new == 0 {
        rows.push(buttons(vec![cancel, choose_button(k, "Choose another…")]));
        return rows;
    }
    let new_bot = format!("From {other}");
    let named = format!("New bot, “{new_bot}”");
    let mut options = vec![("", named.as_str())];
    options.extend(
        app.state
            .bots
            .iter()
            .map(|b| (b.id.as_str(), b.name.as_str())),
    );
    let into = app.forms.value(INTO, "");
    let select = forms::row_select(
        app,
        cx,
        "settings-import-into",
        "The bot they go to",
        &options,
        into,
        |app: &mut App, bot| app.forms.set(INTO, bot),
    );
    rows.push(forms::setting(
        k,
        "Goes to",
        Some("They are archived there: search finds them, and the bot knows what was said once you write on."),
        select.w(CONTROL_W),
    ));
    let words = format!("Import {}", counted(seen.new, "conversation"));
    let start = if app.state.pages.saves.busy(&start_key()) {
        controls::busy(k, "settings-import-start", &words, false)
    } else {
        let (into, sha256) = (into.to_owned(), seen.sha256);
        forms::action(
            k,
            "settings-import-start",
            &words,
            Kind::Primary,
            false,
            true,
        )
        .on_press(move |app: &mut App| {
            let path = app.forms.value(PICKED, "");
            let mut fields = json!({"path": path, "sha256": sha256});
            match into.as_str() {
                "" => fields["newBot"] = json!(new_bot),
                bot => fields["bot"] = json!(bot),
            }
            app.forms.send(&[PICKED]);
            app.run(&start_key(), "import_conversations", fields, &[IMPORT]);
        })
    };
    rows.push(buttons(vec![cancel, start]));
    rows
}

fn buttons(all: Vec<V>) -> V {
    forms::actions(all).pad_xy(0.0, SPACE_2)
}

fn stop_button(k: &Tokens) -> V {
    forms::action(k, "settings-import-stop", "Stop", Kind::Fill, false, true)
}

/// Ends the import, or the look at a file.
fn stop(app: &mut App) {
    app.run(&run_key("import-stop"), "stop_import", json!({}), &[]);
}

/// How far the import is.
fn running(app: &App, k: &Tokens, status: &Status) -> Vec<V> {
    let far = match status.total {
        0 => "Reading the file…".to_owned(),
        total => format!("{} of {}", status.done, counted(total, "conversation")),
    };
    let share = status.done as f32 / status.total.max(1) as f32;
    let track = row()
        .key("settings-import-progress")
        .role(Role::ProgressBar)
        .label(far.as_str())
        .w_full()
        .h(SPACE_1)
        .radius(RADIUS_PILL)
        .fill(k.bg_soft_2)
        .clip()
        .children((share > 0.0).then(|| {
            el().h(SPACE_1)
                .w(0.0)
                .grow(share)
                .radius(RADIUS_PILL)
                .fill(k.ink)
        }))
        .children((share < 1.0).then(|| el().h(SPACE_1).w(0.0).grow(1.0 - share)));
    let what = format!("Importing to {}", name_of(app, &status.bot));
    vec![
        told(k, &what, &[far]),
        track,
        forms::note(
            k,
            "You can go on working. What came in stays when you stop.",
        ),
        buttons(vec![stop_button(k).on_press(stop)]),
    ]
}

fn name_of(app: &App, bot: &str) -> String {
    (app.state.bots.iter())
        .find(|b| b.id == bot)
        .map_or_else(|| "a bot".to_owned(), |b| b.name.clone())
}

/// How the last import ended.
fn ended(app: &App, k: &Tokens, status: &Status) -> Vec<V> {
    let came = counted(status.added, "conversation");
    let bot = name_of(app, &status.bot);
    let what = match status.state.as_str() {
        "done" => format!("{came} imported to {bot}"),
        "stopped" => format!("Stopped: {came} imported to {bot}"),
        _ => format!("The import failed: {came} imported to {bot}"),
    };
    let mut lines = left_out(status.known, status.grown, status.empty, status.broken);
    if status.added > 0 {
        lines.push("They are in the list of conversations under Show archived.".to_owned());
    }
    if status.state != "done" {
        lines.push("Import the same file again to bring in the rest.".to_owned());
    }
    let mut rows = vec![told(k, &what, &lines)];
    rows.extend(status.error.iter().map(|why| forms::error(k, why)));
    rows.push(buttons(vec![choose_button(k, "Choose another…")]));
    rows
}

pub fn group(app: &App, cx: &Cx, k: &Tokens) -> V {
    let mut rows = vec![forms::paragraph(
        k,
        "Bring in your conversations from ChatGPT or Claude. Ask the app to export your data, then choose the .zip it sends you, or the conversations.json in it.",
    )];
    rows.extend(loading(app, k, IMPORT));
    rows.extend(load_problem(app, k, IMPORT));
    if let Some(Read { import }) = app.state.pages.value::<Read>(IMPORT) {
        let saves = &app.state.pages.saves;
        let look = app.forms.typed(PICKED).map(look_key);
        let seen = (look.as_ref())
            .filter(|key| saves.error(key).is_none())
            .and_then(|key| saves.output(key))
            .and_then(|out| Seen::deserialize(out).ok());
        let body = match (import, seen) {
            (Some(now), _) if now.state == "running" => running(app, k, &now),
            _ if look.as_ref().is_some_and(|key| saves.busy(key)) => vec![buttons(vec![
                controls::busy(k, "settings-import-choose", "Reading the file…", false),
                stop_button(k).on_press(|app: &mut App| {
                    forget(app);
                    stop(app);
                }),
            ])],
            (_, Some(seen)) => picked(app, cx, k, seen),
            (Some(last), None) => ended(app, k, &last),
            (None, None) => vec![buttons(vec![choose_button(k, "Choose file…")])],
        };
        let mut body = col().children(body);
        // A look that was stopped has no file any more, and nothing to say.
        if let Some(key) = &look {
            body = with_error(app, k, body, key);
        }
        rows.push(with_error(app, k, body, &start_key()));
    }
    forms::group(k, Section::Import.id(), Section::Import.title(), rows)
}
