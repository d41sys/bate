//! What is done with a reply's tables (`tables`): the button under the reply and its menu, the
//! view that shows one large, and the file one is saved as.

use crate::app::App;
use crate::bot_settings_rows::thousands;
use crate::chat::{Item, Shown};
use crate::controls::{self, Kind, kit_cx_window, words};
use crate::conversations;
use crate::icons::Glyph;
use crate::reveal::mark_unseen;
use crate::tables::{self, Table, on_one_line};
use crate::tokens::*;
use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use weft::{
    Act, Align, ClipboardItem, Cx, El, Family, FileChoice, MenuItem, Role, SaveOptions, SortOrder,
    col, el, row,
};
use weft_kit::{Column, TableModel, TableStyle};

type V = El<App>;

const LARGE: &str = "table-large";
const GRID: &str = "table-large:grid";
/// The tag of the panel that asks where a table goes: this and a number.
const PANEL: &str = "table-csv:";

/// The widest a column starts; it can be dragged wider.
const COLUMN_MOST: f32 = 320.0;
/// The edge at a title's end that is dragged, which the kit leaves out of the cells under it.
const EDGE: f32 = 7.0;
/// The most characters of a cell that are drawn, and that its tooltip says. A copy and a file have
/// them all.
const CELL_MOST: usize = 600;

#[derive(Default)]
pub struct Page {
    /// Whether the replies that were drawn have a table, by their id, and how long they were.
    known: RefCell<HashMap<i64, (usize, bool)>>,
    /// The reply whose menu is open, and its tables.
    menu: Option<(i64, Vec<Rc<Table>>)>,
    large: Option<Large>,
    /// The columns of the table that is large, made when it is first drawn.
    fit: OnceCell<Fit>,
    /// What goes in the files whose panels are open, by the panel's tag.
    saving: HashMap<String, String>,
    asked: u64,
}

struct Large {
    table: Rc<Table>,
    /// The rows in the order they are shown.
    order: Rc<[usize]>,
    /// Why the last file was not written.
    error: Option<String>,
}

struct Fit {
    columns: Vec<Column>,
    model: TableModel,
    /// How wide the columns are together at first.
    wide: f32,
}

impl Default for Fit {
    fn default() -> Fit {
        Fit {
            columns: Vec::new(),
            model: TableModel::new(&[], false),
            wide: 0.0,
        }
    }
}

impl Page {
    fn has(&self, id: i64, text: &str) -> bool {
        let mut known = self.known.borrow_mut();
        let (len, has) = known.entry(id).or_insert((0, false));
        if *len != text.len() {
            (*len, *has) = (text.len(), tables::any(text));
        }
        *has
    }

    pub fn menu_is_open(&self, id: i64) -> bool {
        self.menu.as_ref().is_some_and(|(of, _)| *of == id)
    }

    pub fn is_large(&self) -> bool {
        self.large.is_some()
    }
}

/// Another conversation is about to be shown. A panel that is open still saves its table.
pub fn forget(app: &mut App) {
    let page = &mut app.tables;
    page.known.borrow_mut().clear();
    page.menu = None;
    page.large = None;
}

/// The key of the button under the reply `id`.
fn button_of(id: i64) -> String {
    format!("table-{id}")
}

/// The button of a finished reply that has tables.
pub fn button(app: &App, id: i64, text: &str, k: &Tokens) -> Option<V> {
    if !app.tables.has(id, text) {
        return None;
    }
    let button = controls::tool(
        k,
        button_of(id),
        "Copy, save or enlarge a table",
        Glyph::Table,
        false,
    )
    .expanded(app.tables.menu_is_open(id))
    .on_press(move |app: &mut App| {
        app.tables.menu = match reply(app, id) {
            Some(text) if !app.tables.menu_is_open(id) => {
                let all = tables::of(text).into_iter().map(Rc::new).collect();
                Some((id, all))
            }
            _ => None,
        };
    });
    Some(button)
}

/// The menu of that button. It is drawn from the window, not from the reply: weft lifts no menu out
/// of a row of a list, and there every submenu of it would be drawn open.
pub fn menu(app: &App, cx: &Cx) -> Option<V> {
    let (id, all) = app.tables.menu.as_ref()?;
    let button = button_of(*id);
    let items = match all.as_slice() {
        [table] => entries(&button, table),
        all => (all.iter())
            .map(|table| MenuItem::new(name(table)).submenu(entries(&button, table)))
            .collect(),
    };
    let key = format!("{button}:menu");
    Some(weft::menu(cx, key, button, items, |app: &mut App| {
        app.tables.menu = None
    }))
}

fn reply(app: &App, id: i64) -> Option<&str> {
    app.shown.iter().find_map(|shown| match shown {
        Shown::Item(Item::Reply { id: of, text }) if *of == id => Some(text.as_str()),
        _ => None,
    })
}

/// What can be done with `table`; `button` is what gets the focus back.
fn entries(button: &str, table: &Rc<Table>) -> Vec<MenuItem<App>> {
    let (copied, saved, shown) = (Rc::clone(table), Rc::clone(table), Rc::clone(table));
    let button = button.to_owned();
    vec![
        MenuItem::new("Copy Table").on_press_with(move |_: &mut App, act| copy(act, &copied)),
        MenuItem::new("Save Table as CSV…")
            .on_press_with(move |app: &mut App, act| save(app, act, &saved)),
        MenuItem::new("Show Table Large").on_press_with(move |app: &mut App, act| {
            // What the dialog gives the focus back to.
            act.focus(button.clone());
            app.tables.fit = OnceCell::new();
            app.tables.large = Some(Large {
                order: shown.order(None).into(),
                table: Rc::clone(&shown),
                error: None,
            });
        }),
    ]
}

/// `text` on one line of at most `most` characters, with what hides in it marked.
fn line(text: &str, most: usize) -> String {
    let text = on_one_line(text);
    let mut text = mark_unseen(&text).unwrap_or_else(|| text.into_owned());
    if let Some((cut, _)) = text.char_indices().nth(most) {
        text.truncate(cut);
        text.push('…');
    }
    text
}

/// What a table is called: the titles of its first columns.
fn name(table: &Table) -> String {
    let titles: Vec<&str> = (table.head.iter())
        .map(String::as_str)
        .filter(|title| !title.is_empty())
        .collect();
    if titles.is_empty() {
        "Table".into()
    } else {
        line(&titles.join(", "), 40)
    }
}

fn title(table: &Table, column: usize) -> String {
    match table.head[column].as_str() {
        "" => format!("Column {}", column + 1),
        title => line(title, CELL_MOST),
    }
}

fn copy(act: &mut Act, table: &Table) {
    act.copy_rich(ClipboardItem::text_and_html(table.tabbed(), table.html()));
}

fn save(app: &mut App, act: &mut Act, table: &Table) {
    let options = SaveOptions::new()
        .name(file_name(app, table))
        .extensions(["csv"]);
    let page = &mut app.tables;
    page.asked += 1;
    let tag = format!("{PANEL}{}", page.asked);
    (page.saving).insert(tag.clone(), table.csv(tables::separator()));
    act.save_panel(tag, options);
}

/// The name a file is offered: the conversation's, else the table's first title. Both can be a
/// bot's words, so nothing in them leads to another folder or hides the file.
fn file_name(app: &App, table: &Table) -> String {
    let open = app
        .state
        .open
        .as_ref()
        .and_then(|o| o.conversation.as_ref());
    let conversation = (app.state.conversations.iter())
        .find(|c| Some(&c.id) == open && !(c.name.is_empty() && c.title.is_empty()))
        .map(conversations::label);
    let title = table.head.iter().find(|title| !title.is_empty());
    let wanted = conversation.or(title.map(String::as_str)).unwrap_or("");
    let mut name = String::new();
    for c in on_one_line(wanted).chars() {
        // A name has at most 255 bytes, and one this long is long enough to read.
        if name.len() > 120 {
            break;
        }
        match c {
            '/' | ':' | '\\' => name.push('-'),
            c if c.is_control()
                || crate::reveal::has_hidden([c.encode_utf8(&mut [0; 4]) as &str]) => {}
            c => name.push(c),
        }
    }
    let name = name.trim_start_matches(['.', ' ']).trim_end();
    format!("{}.csv", if name.is_empty() { "Table" } else { name })
}

/// A panel was answered: whether it was one of a table, whose file is written then.
pub fn file_chosen(app: &mut App, choice: &FileChoice) -> bool {
    let Some(csv) = app.tables.saving.remove(&choice.tag) else {
        return false;
    };
    let (Some(path), Some(proxy)) = (choice.paths.first().cloned(), app.proxy().cloned()) else {
        return true;
    };
    if let Some(large) = &mut app.tables.large {
        large.error = None;
    }
    // The place can be a slow disk, or one on the network.
    std::thread::spawn(move || {
        if let Err(why) = write(&path, csv.as_bytes()) {
            proxy.send(move |app: &mut App, _| {
                let error = Some(format!("The table was not saved: {why}"));
                match &mut app.tables.large {
                    Some(large) => large.error = error,
                    None => app.state.error = error,
                }
            });
        }
    });
    true
}

/// Writes the file whole or not at all: what was there stays until the new one is complete.
#[cfg(target_os = "macos")]
fn write(path: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    use objc2_foundation::{NSData, NSDataWritingOptions, NSString};
    let path = path
        .to_str()
        .ok_or("its place has a name that cannot be read.")?;
    NSData::with_bytes(bytes)
        .writeToFile_options_error(&NSString::from_str(path), NSDataWritingOptions::Atomic)
        .map_err(|e| e.localizedDescription().to_string())
}

#[cfg(not(target_os = "macos"))]
fn write(path: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    let part = path.with_extension("csv.part");
    std::fs::write(&part, bytes)
        .and_then(|()| std::fs::rename(&part, path))
        .map_err(|e| e.to_string())
}

fn model(app: &App) -> &TableModel {
    &app.tables.fit.get_or_init(Fit::default).model
}

fn model_mut(app: &mut App) -> &mut TableModel {
    app.tables.fit.get_or_init(Fit::default);
    &mut app
        .tables
        .fit
        .get_mut()
        .expect("made on the line above")
        .model
}

/// The columns as wide as their words, up to [`COLUMN_MOST`]; what `room` is left goes to those
/// that are cut. Only the longest cells are measured, as a table can have thousands.
fn fit(cx: &Cx, table: &Table, room: f32) -> Fit {
    // Figures in a column are all as wide as a 0.
    let measure = |text: &str, weight| {
        let text = text.replace(|c: char| c.is_ascii_digit(), "0");
        cx.measure_text(&text, SIZE_UI, weight, Family::Text, None)
            .width
    };
    // The kit's padding of a cell, and in a title the sign of the sort.
    let pad = 2.0 * cx.theme().spacing.s3 + EDGE + 1.0;
    let sign = SPACE_1 + 12.0;
    let columns = 0..table.head.len();
    let numbers: Vec<bool> = (columns.clone())
        .map(|c| table.at_end[c] || table.is_numbers(c))
        .collect();
    let want: Vec<f32> = (columns.clone())
        .map(|c| {
            let mut cells: Vec<(usize, &str)> = (table.rows.iter())
                .map(|row| (row[c].chars().count(), row[c].as_str()))
                .collect();
            let few = cells.len().min(6);
            if few < cells.len() {
                cells.select_nth_unstable_by(few, |a, b| b.0.cmp(&a.0));
            }
            let widest = (cells[..few].iter())
                .map(|(_, cell)| measure(&line(cell, CELL_MOST), 400))
                .fold(0.0, f32::max);
            let title = measure(&title(table, c), 500) + sign;
            (widest.max(title) + pad).ceil()
        })
        .collect();
    let mut widths: Vec<f32> = want.iter().map(|w| w.min(COLUMN_MOST)).collect();
    for c in columns.clone() {
        let left = (room - widths.iter().sum::<f32>()).max(0.0);
        widths[c] += (want[c] - widths[c]).min(left);
    }
    // A table of a few short words fills the least a dialog is.
    let wide = widths.iter().sum::<f32>();
    let least = (THREAD_W / 2.0).min(room);
    if wide < least {
        let more = (least - wide) / widths.len() as f32;
        widths.iter_mut().for_each(|w| *w += more);
    }
    let columns: Vec<Column> = (columns.zip(&widths))
        .map(|(c, &wide)| {
            let column = Column::new(format!("c{c}"), title(table, c))
                .range(48.0, 1200.0)
                .width(wide);
            if numbers[c] { column.numeric() } else { column }
        })
        .collect();
    Fit {
        model: TableModel::new(&columns, false),
        columns,
        wide: wide.max(least),
    }
}

/// The table that is large, as it is shown: its rows sorted, its columns where they were put.
fn shown(app: &App) -> Option<Table> {
    let large = app.tables.large.as_ref()?;
    Some(large.table.arranged(&large.order, model(app).order()))
}

fn sort(app: &mut App, act: &mut Act, by: Option<(usize, SortOrder)>) {
    if let Some(large) = &mut app.tables.large {
        large.order = large.table.order(by).into();
        act.scroll_to_row(GRID, 0, Align::Start);
    }
}

/// How many rows there are, and what they are sorted by.
fn says(app: &App, table: &Table) -> String {
    let rows = match table.rows.len() {
        1 => "1 row".into(),
        n => format!("{} rows", thousands(n as u64)),
    };
    match model(app).sort() {
        Some((column, way)) => {
            let way = match way {
                SortOrder::Descending => "descending",
                _ => "ascending",
            };
            let title = line(&title(table, column), 40);
            format!("{rows}, by {title}, {way}")
        }
        None => rows,
    }
}

/// The table that was asked for, as large as it is and the window lets it. Its rows are built as
/// they come in sight.
pub fn large(app: &App, cx: &Cx, k: &Tokens) -> Vec<V> {
    let Some(large) = &app.tables.large else {
        return Vec::new();
    };
    let window = cx.size();
    // What the dialog has round the table: its padding and its line, the title, the buttons.
    let edge = 2.0 * (SPACE_5 + 1.0);
    let error = large.error.as_ref().map(|why| {
        words(why.clone(), SIZE_UI, LEADING, k.danger)
            .key(format!("{LARGE}:error"))
            .role(Role::Alert)
            .max_lines(2)
            .tooltip_when_cut()
    });
    let said = error.as_ref().map_or(0.0, |_| 2.0 * LEADING + SPACE_4);
    let room = (
        window.0 - 2.0 * SPACE_5 - edge,
        window.1 - 2.0 * SPACE_5 - edge - CONTROL_H - SPACE_4 - said - SPACE_4 - FIELD_H,
    );
    let table = &large.table;
    let fit = app.tables.fit.get_or_init(|| fit(cx, table, room.0));
    let wide = fit.wide.min(room.0);
    let high = ((table.rows.len() + 1) as f32 * CONTROL_H).min(room.1);

    // The rows are parted by their room, not by lines: the kit's are drawn as the ground is.
    let mut theme = cx.theme().clone();
    theme.colors.line = theme.colors.raised;
    let grid = cx.themed(&Rc::new(theme), |cx| {
        let (cells, order, ids) = (
            Rc::clone(table),
            Rc::clone(&large.order),
            Rc::clone(&large.order),
        );
        weft_kit::Table::new(
            GRID,
            name(table),
            &fit.columns,
            table.rows.len(),
            move |at| ids[at] as u64,
            move |_: &App, cx: &Cx, at, column| {
                let cell = line(&cells.rows[order[at]][column], CELL_MOST);
                words(cell, SIZE_UI, LEADING, cx.theme().colors.text_strong)
                    .tabular_nums()
                    .max_lines(1)
                    .tooltip_when_cut()
                    .margin_end(EDGE)
            },
            &fit.model,
            model,
            model_mut,
        )
        .style(TableStyle::Plain)
        .row_height(CONTROL_H)
        .height(high)
        .resize_label("Resize")
        .on_sort(|app: &mut App, act, column, way| sort(app, act, way.map(|way| (column, way))))
        .build(cx)
    });

    let action = |key: &str, says: &str| {
        controls::action(k, format!("{LARGE}:{key}"), says, Kind::Fill, false, true)
    };
    let foot = row()
        .w_full()
        .align(Align::Center)
        .gap(SPACE_2)
        .child(
            words(says(app, table), SIZE_SMALL, LEADING_SMALL, k.fg_muted)
                .key(format!("{LARGE}:says"))
                .role(Role::Status)
                .max_lines(1)
                .tooltip_when_cut()
                .min_w(0.0)
                .shrink(1.0),
        )
        .child(el().grow(1.0))
        .child(
            action("copy", "Copy Table").on_press_with(|app: &mut App, act| {
                if let Some(table) = shown(app) {
                    copy(act, &table);
                }
            }),
        )
        .child(
            action("save", "Save as CSV…").on_press_with(|app: &mut App, act| {
                if let Some(table) = shown(app) {
                    save(app, act, &table);
                }
            }),
        );
    let body = col().gap(SPACE_4).child(grid).children(error).child(foot);
    let parts = kit_cx_window(k.scheme, window, |cx| {
        weft_kit::Dialog::new(LARGE, name(table))
            .size(wide + edge)
            .close_label("Close the table")
            .initial_focus(GRID)
            .child(body)
            .on_dismiss(|app: &mut App, _| app.tables.large = None)
            .build(cx)
    });
    parts.into()
}
