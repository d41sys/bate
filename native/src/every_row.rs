//! The page Every row: the same request for each row of a table in a CSV or Excel file. The first
//! rows are asked before the rest, so that the person sees what comes of them and what all would
//! use. The service reads the file, asks and keeps the answers (`Every row of a table` in
//! `PROTOCOL.md`); the window shows one part of the rows at a time.

use crate::app::{App, Screen};
use crate::bot_settings_rows::thousands;
use crate::bot_settings_usage::{Tally, cost_text, token_count};
use crate::controls::{self, words};
use crate::dots::Dotted;
use crate::forms::{self, Kind};
use crate::pages;
use crate::resource::Resource;
use crate::tokens::*;
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use weft::{Align, Cx, El, Justify, OpenOptions, col, row};

type V = El<App>;

pub const PREFIX: &str = "rows:";
/// The file panel's tag.
pub const PANEL: &str = "every-row";

/// What is kept of the service: the tables there are, and the open one.
const RUNS: &str = "rows:runs";
const RUN: &str = "rows:run";
/// The changes: a look at a file, the first rows, what is done with a run, and the new file.
const LOOK: &str = "rows:look";
const TRY: &str = "rows:try";
const ACT: &str = "rows:act";
const SAVE: &str = "rows:save";
/// What is typed and chosen.
const PATH: &str = "rows:path";
const BOT: &str = "rows:bot";
const REQUEST: &str = "rows:request";
const COLUMN: &str = "rows:column";
/// More columns are shown than a few.
const ALL_COLUMNS: &str = "rows:all-columns";

/// Rows shown at a time.
const SHOWN: u64 = 50;
/// Columns offered before the person asks for all, and the letters of a name on its button.
const OFFERED: usize = 24;
const NAME_LETTERS: usize = 32;
const NUMBER_W: f32 = 40.0;

/// Which table is open, and which of its rows.
#[derive(Debug, Default)]
pub struct Page {
    run: Option<i64>,
    from: u64,
    failed: bool,
    /// Delete was pressed and not yet confirmed.
    deleting: bool,
}

/// What `read_table` says of a file.
#[derive(Debug, Deserialize)]
struct Seen {
    columns: Vec<String>,
    rows: u64,
    sheet: Option<String>,
    sheets: u64,
}

#[derive(Debug, Clone, Deserialize)]
struct Guess {
    tokens: u64,
    cost: Option<u64>,
}

#[derive(Debug, Clone, Deserialize)]
struct Run {
    run: i64,
    bot: String,
    file: String,
    sheet: Option<String>,
    sheets: u64,
    columns: Vec<String>,
    request: String,
    column: String,
    state: String,
    reason: Option<String>,
    trial: bool,
    upto: u64,
    total: u64,
    answered: u64,
    failed: u64,
    left: u64,
    tokens: u64,
    cost: Option<u64>,
    guess: Option<Guess>,
}

#[derive(Debug, Deserialize)]
struct Line {
    row: u64,
    cells: Vec<String>,
    answer: Option<String>,
    error: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Listed {
    runs: Vec<Run>,
}

#[derive(Debug, Deserialize)]
struct Opened {
    run: Run,
    named: Vec<String>,
    rows: Vec<Line>,
}

fn runs() -> Resource {
    Resource::new(RUNS, "list_rows", json!({}), &["rows_changed"])
}

/// The screen is shown: the table that was open, or the ones there are.
pub fn enter(app: &mut App) -> Vec<String> {
    app.every_row.deleting = false;
    let of = resource(&app.every_row);
    app.state.watch(of)
}

fn resource(page: &Page) -> Resource {
    match page.run {
        None => runs(),
        Some(run) => {
            let part =
                json!({"run": run, "from": page.from, "count": SHOWN, "failed": page.failed});
            Resource::new(RUN, "open_rows", part, &["rows_changed"])
        }
    }
}

/// Opens the table `run`, or with none the start of the page. What was typed is let go.
fn open(app: &mut App, run: Option<i64>) {
    app.forms.forget_prefix(PREFIX);
    app.state.pages.unwatch(PREFIX);
    app.every_row = Page {
        run,
        ..Page::default()
    };
    app.watch(resource(&app.every_row));
}

/// Shows the rows from `from` on, all or those that failed.
fn turn_to(app: &mut App, from: u64, failed: bool) {
    app.every_row.from = from;
    app.every_row.failed = failed;
    app.watch(resource(&app.every_row));
}

/// The panel was answered: the file is looked at, and nothing is asked or stored.
pub fn chosen(app: &mut App, path: &Path) {
    if app.screen != Screen::EveryRow {
        return;
    }
    if app.every_row.run.is_some() {
        open(app, None);
    }
    let path = path.to_string_lossy().into_owned();
    app.forms.set(PATH, &path);
    app.state.pages.saves.clear(TRY);
    app.state.pages.saves.forget_output(LOOK);
    app.run(LOOK, "read_table", json!({"path": path}), &[]);
}

/// What the service said is in: the table whose first rows are asked now is open.
pub fn after_lines(app: &mut App) {
    if app.screen != Screen::EveryRow {
        return;
    }
    let run = (app.state.pages.saves.output(TRY)).and_then(|out| out["run"].as_i64());
    if let Some(run) = run {
        open(app, Some(run));
    }
    let gone = (app.state.pages.saves.output(ACT)).is_some_and(|out| out["deleted"] == true);
    if gone {
        open(app, None);
    }
}

fn choose(k: &Tokens, key: &str, name: &str, kind: Kind) -> V {
    forms::action(k, key, name, kind, false, true).on_press_with(|_, act| {
        act.open_panel(
            PANEL,
            OpenOptions::new()
                .extensions(proto::rows::KINDS)
                .title("Choose a table"),
        );
    })
}

fn counted(n: u64, one: &str, many: &str) -> String {
    format!("{} {}", thousands(n), if n == 1 { one } else { many })
}

/// Tokens and cost in a few words.
fn used(tokens: u64, cost: Option<u64>) -> String {
    let count = token_count(&Tally {
        input: tokens,
        ..Tally::default()
    });
    // Rounded up: what cost something is never shown as nothing.
    let cost = cost_text(
        cost.unwrap_or(0).div_ceil(10_000),
        u64::from(cost.is_none()),
    );
    format!("{count}. {cost}")
}

pub fn view(app: &App, cx: &Cx, k: &Tokens) -> V {
    let back = (app.every_row.run.is_some() || app.forms.typed(PATH).is_some()).then(|| {
        forms::action(k, "rows-back", "All tables", Kind::Ghost, false, true)
            .on_press(|app: &mut App| open(app, None))
    });
    let header = pages::header(
        app,
        cx,
        k,
        pages::page_title(k, "Every row"),
        pages::line(k, "The same request for each row of a table."),
        back.into_iter().collect(),
        None,
    );
    let body = match (app.every_row.run, app.forms.typed(PATH)) {
        (Some(_), _) => opened(app, cx, k),
        (None, Some(path)) => picked(app, cx, k, path),
        (None, None) => start(app, k),
    };
    col().grow(1.0).h(0.0).child(header).child(forms::page(
        "rows-page",
        THREAD_W,
        body.gap(SPACE_5).pad_xy(0.0, SPACE_2),
    ))
}

/// Nothing is open: a file is chosen here, and the tables of before are listed.
fn start(app: &App, k: &Tokens) -> V {
    let page = col();
    let Some(Listed { runs }) = app.state.pages.value::<Listed>(RUNS) else {
        return page.children(forms::loading(app, k, RUNS));
    };
    let says = "Choose a CSV or Excel file. Its first row has the names of the columns.";
    let empty = controls::empty(k, "rows-empty", Dotted::Note, says).child(choose(
        k,
        "rows-choose",
        "Choose File…",
        Kind::Primary,
    ));
    let lines: Vec<V> = (runs.iter())
        .map(|run| {
            let id = run.run;
            let what = format!("{}, {}", bot_name(app, &run.bot), stands(run));
            forms::list_row(
                k,
                &run.file,
                Some(&what),
                vec![
                    forms::action(k, format!("rows-open-{id}"), "Open", Kind::Fill, true, true)
                        .label(format!("Open {}", run.file))
                        .on_press(move |app: &mut App| open(app, Some(id))),
                ],
            )
        })
        .collect();
    page.child(empty)
        .children((!lines.is_empty()).then(|| forms::group(k, "rows-runs", "Tables", lines)))
}

fn bot_name(app: &App, id: &str) -> String {
    (app.state.bots.iter())
        .find(|bot| bot.id == id)
        .map_or_else(|| "A bot".to_owned(), |bot| bot.name.clone())
}

/// How far a run is, in a few words.
fn stands(run: &Run) -> String {
    let far = match run.trial {
        true => "first rows".to_owned(),
        false => format!(
            "{} of {} rows",
            thousands(run.answered),
            thousands(run.total)
        ),
    };
    let failed = match run.failed {
        0 => String::new(),
        n => format!(", {} failed", thousands(n)),
    };
    let state = match run.state.as_str() {
        "running" => ", at work",
        "paused" => ", paused",
        "stopped" => ", stopped",
        _ => "",
    };
    format!("{far}{failed}{state}")
}

/// A file is chosen: what is in it, or why it is not read.
fn picked(app: &App, cx: &Cx, k: &Tokens, path: &str) -> V {
    let name = Path::new(path).file_name().unwrap_or_default();
    let name = name.to_string_lossy();
    let saves = &app.state.pages.saves;
    let another = || choose(k, "rows-choose", "Choose Another…", Kind::Fill);
    if let Some(why) = saves.error(LOOK) {
        let rows = vec![
            forms::error(k, why).pad_xy(0.0, SPACE_2),
            forms::actions(vec![another()]).pad_xy(0.0, SPACE_2),
        ];
        return col().child(forms::group(k, "rows-file", &name, rows));
    }
    let seen = saves
        .output(LOOK)
        .and_then(|out| Seen::deserialize(out).ok());
    let Some(seen) = seen else {
        let rows = vec![
            forms::actions(vec![controls::busy(
                k,
                "rows-choose",
                "Reading the file…",
                false,
            )])
            .pad_xy(0.0, SPACE_2),
        ];
        return col().child(forms::group(k, "rows-file", &name, rows));
    };
    // A bot on an installed agent answers in its own way, with its own tools.
    let bots: Vec<(&str, &str)> = (app.state.bots.iter())
        .filter(|bot| bot.agent.is_none())
        .map(|bot| (bot.id.as_str(), bot.name.as_str()))
        .collect();
    let bot = app.forms.value(BOT, bots.first().map_or("", |bot| bot.0));
    let mut rows = vec![forms::setting(
        k,
        &counted(seen.rows, "row", "rows"),
        about_sheets(seen.sheet.as_deref(), seen.sheets).as_deref(),
        another(),
    )];
    if bots.is_empty() {
        rows.push(forms::paragraph(
            k,
            "No bot can do this. Make a bot that runs on Bate, not on an installed agent.",
        ));
        return col().child(forms::group(k, "rows-file", &name, rows));
    }
    rows.push(forms::setting(
        k,
        "Bot",
        Some(
            "It answers from the row and what it knows, with its own model and instructions. It \
             uses no tools and no web.",
        ),
        forms::row_select(
            app,
            cx,
            "rows-bot",
            "Bot",
            &bots,
            bot,
            |app: &mut App, bot| app.forms.set(BOT, bot),
        )
        .w(CONTROL_W),
    ));
    rows.extend(asks(app, cx, k, &seen.columns, ("", "")));
    let fields = json!({"bot": bot, "path": path});
    rows.extend(forms::failure(app, k, TRY));
    let first = seen.rows.min(3);
    rows.push(
        forms::actions(vec![try_button(app, k, ("", ""), fields, first, true)])
            .pad_xy(0.0, SPACE_2),
    );
    col().child(forms::group(k, "rows-file", &name, rows))
}

fn about_sheets(sheet: Option<&str>, sheets: u64) -> Option<String> {
    let merged = "Of merged cells, only the top left one has the value.";
    sheet.map(|sheet| match sheets {
        0 | 1 => merged.to_owned(),
        _ => format!("Only the first sheet, “{sheet}”, is read. The file has {sheets}. {merged}"),
    })
}

/// The request with the columns it can name, and the name of the new one. `saved` is what the
/// rows were asked already.
fn asks(app: &App, cx: &Cx, k: &Tokens, columns: &[String], saved: (&str, &str)) -> Vec<V> {
    let all = app.forms.is_open(ALL_COLUMNS) || columns.len() <= OFFERED;
    let offered = if all { columns.len() } else { OFFERED };
    let mut names: Vec<V> = (columns.iter().take(offered))
        .enumerate()
        .map(|(at, name)| {
            let (put, was) = (format!("{{{name}}}"), saved.0.to_owned());
            forms::action(
                k,
                format!("rows-column-{at}"),
                &short(name),
                Kind::Fill,
                true,
                true,
            )
            .label(format!("Put {put} into the request"))
            .on_press_with(move |app: &mut App, act| {
                let mut text = app.forms.value(REQUEST, &was).to_owned();
                if !(text.is_empty() || text.ends_with([' ', '\n', '(', '"', '“'])) {
                    text.push(' ');
                }
                text.push_str(&put);
                app.forms.set(REQUEST, &text);
                act.focus(REQUEST);
                act.set_caret(REQUEST, text.len());
            })
        })
        .collect();
    if !all {
        let more = format!("{} more", columns.len() - OFFERED);
        names.push(
            forms::action(k, "rows-columns-all", &more, Kind::Ghost, true, true)
                .on_press(|app: &mut App| app.forms.set_open(ALL_COLUMNS, true)),
        );
    }
    let first = columns.first().map_or("Name", String::as_str);
    let request = forms::area(app, k, REQUEST, "Request", saved.0, 3)
        .placeholder(&format!("Write what to do with {{{}}}", short(first)))
        .build(cx);
    vec![
        forms::setting_wide(
            k,
            "Request",
            Some("Press a column to put it in. Only the columns in the request are sent."),
            col()
                .gap(SPACE_2)
                .child(request)
                .child(forms::actions(names)),
        ),
        forms::setting(
            k,
            "New column",
            Some("The answers go under this name."),
            forms::field(app, k, COLUMN, "New column", saved.1)
                .placeholder("Answer")
                .max_len(proto::rows::MAX_NAME)
                .build(cx)
                .w(CONTROL_W),
        ),
    ]
}

fn short(name: &str) -> String {
    match name.char_indices().nth(NAME_LETTERS) {
        Some((at, _)) => format!("{}…", name[..at].trim_end()),
        None => name.to_owned(),
    }
}

/// What is typed: the request and the name of the new column.
fn typed(app: &App, saved: (&str, &str)) -> (String, String) {
    let request = app.forms.value(REQUEST, saved.0).trim().to_owned();
    let column = app.forms.value(COLUMN, saved.1).trim();
    let column = if column.is_empty() { "Answer" } else { column };
    (request, column.to_owned())
}

/// Asks the first rows, with what is typed put to `fields`.
fn try_button(
    app: &App,
    k: &Tokens,
    saved: (&str, &str),
    fields: Value,
    first: u64,
    main: bool,
) -> V {
    let name = format!("Try {}", counted(first, "Row", "Rows"));
    if app.state.pages.saves.busy(TRY) {
        return controls::busy(k, "rows-try", &name, false);
    }
    let (request, column) = typed(app, saved);
    let kind = if main { Kind::Primary } else { Kind::Fill };
    forms::action(k, "rows-try", &name, kind, false, !request.is_empty()).on_press(
        move |app: &mut App| {
            let mut fields = fields.clone();
            fields["request"] = json!(request);
            fields["column"] = json!(column);
            app.run(TRY, "try_rows", fields, &[]);
        },
    )
}

/// The open table.
fn opened(app: &App, cx: &Cx, k: &Tokens) -> V {
    let page = col();
    let Some(Opened { run, named, rows }) = app.state.pages.value::<Opened>(RUN) else {
        return page.children(forms::loading(app, k, RUN));
    };
    let saved = (run.request.as_str(), run.column.as_str());
    let same = typed(app, saved) == (run.request.clone(), run.column.clone());
    let about = format!(
        "{}, answered by {}",
        counted(run.total, "row", "rows"),
        bot_name(app, &run.bot)
    );
    let mut file = vec![forms::setting(
        k,
        &about,
        about_sheets(run.sheet.as_deref(), run.sheets).as_deref(),
        delete(app, k, run.run),
    )];
    if run.trial && run.state != "running" {
        file.extend(asks(app, cx, k, &run.columns, saved));
        file.extend(forms::failure(app, k, TRY));
    } else {
        file.push(forms::setting_wide(
            k,
            "Request",
            None,
            words(run.request.as_str(), SIZE_UI, LEADING, k.fg_muted),
        ));
    }
    let of = (run.trial && run.state != "running").then(|| {
        let first = run.total.min(3);
        try_button(app, k, saved, json!({"run": run.run}), first, !same)
    });
    page.child(forms::group(k, "rows-file", &run.file, file))
        .child(forms::group(
            k,
            "rows-far",
            "Progress",
            far(app, k, &run, same, of),
        ))
        .children(
            (!rows.is_empty() || app.every_row.failed).then(|| table(app, k, &run, &named, &rows)),
        )
}

/// "Delete", and once it is pressed the question.
fn delete(app: &App, k: &Tokens, run: i64) -> V {
    if !app.every_row.deleting {
        return forms::action(k, "rows-delete", "Delete…", Kind::Ghost, false, true)
            .on_press(|app: &mut App| app.every_row.deleting = true);
    }
    forms::actions(vec![
        words("The answers go too.", SIZE_SMALL, LEADING_SMALL, k.fg_muted),
        forms::action(k, "rows-delete-no", "Cancel", Kind::Ghost, false, true)
            .on_press(|app: &mut App| app.every_row.deleting = false),
        forms::action(k, "rows-delete-yes", "Delete", Kind::Danger, false, true)
            .on_press(move |app: &mut App| act_on(app, run, "delete")),
    ])
}

fn act_on(app: &mut App, run: i64, action: &str) {
    app.state.pages.saves.forget_output(SAVE);
    app.run(ACT, "act_rows", json!({"run": run, "action": action}), &[]);
    if action == "again" {
        // None counts as failed while it is asked again, so those alone would be an empty list.
        turn_to(app, 0, false);
    }
}

/// How far the run is, what it used, and what can be done about it. `same`: the request that is
/// typed is the one that was tried.
fn far(app: &App, k: &Tokens, run: &Run, same: bool, again: Option<V>) -> Vec<V> {
    let id = run.run;
    let button = |key: &str, name: &str, kind: Kind, action: &'static str| {
        forms::action(k, format!("rows-{key}"), name, kind, false, true)
            .on_press(move |app: &mut App| act_on(app, id, action))
    };
    let going = run.state == "running";
    let waits = matches!(run.state.as_str(), "paused" | "stopped");
    let settled = run.answered + run.failed;
    let what = match (run.trial, going) {
        (true, true) => "Asking the first rows…".to_owned(),
        (true, false) if waits => "The first rows are not all asked.".to_owned(),
        (true, false) => "These are the first rows. Are they what you want?".to_owned(),
        (false, _) => format!(
            "{} of {} answered",
            thousands(run.answered),
            counted(run.total, "row", "rows")
        ),
    };
    let mut under = Vec::new();
    if run.failed > 0 {
        under.push(format!("{} failed.", counted(run.failed, "row", "rows")));
    }
    if run.tokens > 0 {
        under.push(format!("Used so far: {}.", used(run.tokens, run.cost)));
    }
    if let Some(guess) = (run.guess.as_ref()).filter(|_| run.left > 0) {
        under.push(format!(
            "The other {} may use about {}.",
            counted(run.left, "row", "rows"),
            used(guess.tokens, guess.cost)
        ));
    }
    let under = (under.iter())
        .map(|says| words(says.as_str(), SIZE_SMALL, LEADING_SMALL, k.fg_muted).tabular_nums())
        .collect();
    let said = forms::named(words(what, SIZE_UI, LEADING, k.fg).tabular_nums(), under);
    let mut rows = vec![said.pad_xy(0.0, SPACE_2)];
    if !run.trial {
        let share = settled as f32 / run.total.max(1) as f32;
        let label = format!("{settled} of {}", run.total);
        let line = controls::progress(k, "rows-progress", &label, share);
        rows.push(col().pad_xy(0.0, SPACE_2).child(line));
    }
    if let Some(why) = run.reason.as_deref().filter(|_| waits) {
        rows.push(
            col()
                .pad_xy(0.0, SPACE_2)
                .child(controls::banner(k, why, true).key("rows-reason")),
        );
    }
    let mut buttons = Vec::new();
    if going {
        buttons.push(button("pause", "Pause", Kind::Fill, "pause"));
        buttons.push(button("stop", "Stop", Kind::Ghost, "stop"));
    } else if waits {
        // With other words typed, the first rows are asked anew.
        if same {
            buttons.push(button("go-on", "Go On", Kind::Primary, "go_on"));
        }
    } else if run.trial && same {
        let all = format!("Run All {}", counted(run.total, "Row", "Rows"));
        buttons.push(button("all", &all, Kind::Primary, "run_all"));
    }
    buttons.extend(again);
    if !going && run.failed > 0 {
        let name = format!("Try {} Again", counted(run.failed, "Row", "Rows"));
        buttons.push(button("again", &name, Kind::Fill, "again"));
    }
    if !going && !run.trial && run.answered > 0 {
        buttons.push(save(app, k, run));
    }
    rows.push(forms::actions(buttons).pad_xy(0.0, SPACE_2));
    rows.extend(forms::failure(app, k, ACT));
    rows.extend(forms::failure(app, k, SAVE));
    let saved = app.state.pages.saves.output(SAVE);
    if let Some(path) = saved.and_then(|out| out["path"].as_str()) {
        let path = PathBuf::from(path);
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        rows.push(
            forms::setting(
                k,
                "Saved as a new file",
                Some(&name),
                forms::action(k, "rows-reveal", "Show in Finder", Kind::Fill, false, true)
                    .on_press_with({
                        let path = path.clone();
                        move |_, act| act.reveal_in_file_manager(path.clone())
                    }),
            )
            .key("rows-saved"),
        );
    }
    rows
}

/// The button that writes the new file; the main one once all is done.
fn save(app: &App, k: &Tokens, run: &Run) -> V {
    let done = run.state == "done";
    let name = if done {
        "Save as CSV"
    } else {
        "Save What Is Done"
    };
    if app.state.pages.saves.busy(SAVE) {
        return controls::busy(k, "rows-save", name, false);
    }
    let kind = if done && run.failed == 0 {
        Kind::Primary
    } else {
        Kind::Fill
    };
    let id = run.run;
    forms::action(k, "rows-save", name, kind, false, true)
        .on_press(move |app: &mut App| app.run(SAVE, "save_rows", json!({"run": id}), &[]))
}

/// Some of the rows, each with what it was asked about and what it got.
fn table(app: &App, k: &Tokens, run: &Run, named: &[String], lines: &[Line]) -> V {
    let page = &app.every_row;
    let small = |says: &str, ink| words(says, SIZE_SMALL, LEADING_SMALL, ink);
    let line = |number: V, cells: V, answer: V| {
        row()
            .gap(SPACE_3)
            .pad_xy(0.0, SPACE_2)
            .align(Align::Start)
            .child(number.w(NUMBER_W).shrink(0.0))
            .child(cells.w(0.0).grow(2.0))
            .child(answer.w(0.0).grow(3.0))
    };
    let head = line(
        small("Row", k.fg_muted),
        small(&named.join(", "), k.fg_muted).max_lines(1),
        small(&run.column, k.fg_muted).max_lines(1),
    );
    let mut rows = vec![head];
    // While only the first are asked, the others would all say that they wait.
    let shown = (lines.iter()).filter(|at| !run.trial || at.row <= run.upto);
    rows.extend(shown.map(|at| {
        let (says, ink) = match (&at.answer, &at.error) {
            (_, Some(why)) => (why.as_str(), k.danger),
            (Some(answer), _) if answer.is_empty() => ("Nothing to ask about", k.fg_muted),
            (Some(answer), _) => (answer.as_str(), k.fg),
            _ => ("Not asked yet", k.fg_muted),
        };
        line(
            words(thousands(at.row), SIZE_UI, LEADING, k.fg_muted).tabular_nums(),
            words(at.cells.join(", "), SIZE_UI, LEADING, k.fg_muted).max_lines(2),
            words(says, SIZE_UI, LEADING, ink).max_lines(4),
        )
        .key(format!("rows-line-{}", at.row))
    }));
    if lines.is_empty() {
        rows.push(forms::note(k, "No row failed."));
    }
    let all = match (page.failed, run.trial) {
        (true, _) => run.failed,
        (false, true) => run.upto,
        (false, false) => run.total,
    };
    if all > SHOWN {
        let (from, failed) = (page.from, page.failed);
        let last = (from + SHOWN).min(all);
        let step = |key: &str, name: &str, to: Option<u64>| {
            forms::action(
                k,
                format!("rows-{key}"),
                name,
                Kind::Fill,
                true,
                to.is_some(),
            )
            .on_press(move |app: &mut App| turn_to(app, to.unwrap_or(0), failed))
        };
        rows.push(
            row()
                .gap(SPACE_2)
                .pad_xy(0.0, SPACE_2)
                .align(Align::Center)
                .justify(Justify::SpaceBetween)
                .child(
                    small(
                        &format!(
                            "{} to {} of {}",
                            thousands(from + 1),
                            thousands(last),
                            thousands(all)
                        ),
                        k.fg_muted,
                    )
                    .tabular_nums(),
                )
                .child(forms::actions(vec![
                    step(
                        "before",
                        "Before",
                        (from > 0).then(|| from.saturating_sub(SHOWN)),
                    ),
                    step("next", "Next", (last < all).then_some(last)),
                ])),
        );
    }
    let which = (run.failed > 0 || page.failed).then(|| {
        controls::segments(
            k,
            weft_kit::Segmented::new("rows-which", "Which rows", ["All", "Failed"])
                .selected(Some(usize::from(page.failed)))
                .on_select(|app: &mut App, _, at| turn_to(app, 0, at == 1)),
        )
    });
    col()
        .gap(SPACE_2)
        .child(forms::head(k, "Rows", which))
        .child(forms::card(k, "rows-table", rows))
}

/// What the made-up service answers: a table for each state a run can be in, by its number.
#[cfg(feature = "gui")]
pub fn made_up(request: &Value) -> Result<Value, &'static str> {
    const COMMENTS: [(&str, &str); 6] = [
        ("The plum jam was gone in a day. Thank you!", "Praise"),
        ("Two jars in my box were broken.", "Complaint"),
        ("Do you send to Đà Lạt?", "Question"),
        ("Bánh mì ngon, giao nhanh.", "Praise"),
        (
            "The pear tree came dry, and nobody has answered my letter.",
            "Complaint",
        ),
        ("When are the apples ready?", "Question"),
    ];
    let run = |id: i64| {
        let (state, upto, answered, failed) = match id {
            1 => ("done", 3, 3, 0),
            2 => ("running", 128, 47, 0),
            3 => ("paused", 128, 61, 0),
            4 => ("done", 128, 128, 0),
            5 => ("done", 128, 124, 4),
            _ => ("running", 3, 1, 0),
        };
        let reason = (id == 3).then_some(
            "The daily spend limit of this bot, $2.00, is reached. Raise it in the bot's \
             settings, or go on tomorrow.",
        );
        let asked: u64 = answered + failed;
        json!({
            "run": id, "bot": "b1", "file": "comments.xlsx", "sheet": "Comments", "sheets": 3,
            "columns": ["Comment", "City", "Name", "Date"],
            "request": "Is {Comment} praise, a complaint or a question? Answer with one word.",
            "column": "Kind", "state": state, "reason": reason, "trial": upto < 128,
            "upto": upto, "total": 128, "answered": answered, "failed": failed,
            "left": 128 - asked, "tokens": asked * 412, "cost": asked * 2_300,
            "guess": {"tokens": (128 - asked) * 412, "cost": (128 - asked) * 2_300}, "at": 0,
        })
    };
    Ok(match request["type"].as_str().unwrap_or_default() {
        "read_table" => {
            if request["path"]
                .as_str()
                .is_some_and(|path| path.ends_with(".csv"))
            {
                return Err(
                    "The file is not written in UTF-8 (line 12). Save it as “CSV UTF-8” and \
                     choose that file.",
                );
            }
            json!({"columns": ["Comment", "City", "Name", "Date"], "rows": 128,
                "sheet": "Comments", "sheets": 3})
        }
        "try_rows" => json!({"run": 6}),
        "act_rows" if request["action"] == "delete" => json!({"deleted": true}),
        "act_rows" => json!({}),
        "save_rows" => json!({"path": "/exports/bate-rows-comments-1754000000000.csv"}),
        "list_rows" => json!({"runs": (1..=6).rev().map(run).collect::<Vec<_>>()}),
        _ => {
            let id = request["run"].as_i64().unwrap_or(1);
            let run = run(id);
            let count = |name: &str| run[name].as_u64().unwrap_or(0);
            let (settled, failed) = (count("answered") + count("failed"), count("failed"));
            let only = request["failed"] == true;
            let from = request["from"].as_u64().unwrap_or(0);
            let rows: Vec<Value> = (1..=count("total"))
                .filter(|n| !only || (failed > 0 && n % 41 == 2))
                .skip(from as usize)
                .take(SHOWN as usize)
                .map(|n| {
                    let (comment, kind) = COMMENTS[(n as usize - 1) % COMMENTS.len()];
                    let wrong = failed > 0 && n % 41 == 2;
                    let answer = (n <= settled && !wrong).then_some(kind);
                    let why = wrong.then_some("The model returned no answer.");
                    json!({"row": n, "cells": [comment], "answer": answer, "error": why})
                })
                .collect();
            json!({"run": run, "named": ["Comment"], "rows": rows})
        }
    })
}
