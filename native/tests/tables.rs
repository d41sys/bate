//! A reply's tables taken out of it: what their cells are in a spreadsheet, and what the button
//! under the reply copies, saves and shows large.

#![cfg(feature = "gui")]

mod support;

use native::tables::{Table, of};
use native::window::{rest, settle};
use serde_json::{Value, json};
use support::*;
use weft::SortOrder;

fn one(markdown: &str) -> Table {
    let mut all = of(markdown);
    assert_eq!(all.len(), 1, "one table");
    all.remove(0)
}

/// The rows of a table of one column, sorted by it.
fn sorted(cells: &[&str], way: SortOrder) -> Vec<String> {
    let rows: String = cells.iter().map(|c| format!("| {c} |\n")).collect();
    let table = one(&format!("| A |\n| --- |\n{rows}"));
    let order = table.order(Some((0, way)));
    order.iter().map(|&r| table.rows[r][0].clone()).collect()
}

#[test]
fn a_cell_is_its_words_and_every_row_has_a_cell_for_each_title() {
    let table = one("| Món | `b` |\n| --- | --- |\n\
         | **Phở** [bò](https://a.b) | `x \\| y` |\n\
         | một<br>hai<br/>ba | Vec<String> $5$ \\| \\* |\n\
         | short |\n\
         | long | 2 | 3 |\n\n\
         ```\n| not | a table |\n| --- | --- |\n| 1 | 2 |\n```\n");
    assert_eq!(table.head, ["Món", "b"]);
    assert_eq!(
        table.rows,
        [
            ["Phở bò", "x | y"],
            ["một\nhai\nba", "Vec<String> $5$ | *"],
            ["short", ""],
            ["long", "2"],
        ]
    );
    assert!(!native::tables::any("a | b\n\n```\n| a |\n| - |\n```"));
}

#[test]
fn a_file_keeps_every_word_and_runs_no_cell_as_a_formula() {
    let table = one("| Tên, họ | Giá |\n| --- | --- |\n\
         | Ánh \"Tư\" | =1+1 |\n| a<br>b | -5 |\n| @SUM(A1) | +84 912 |\n| -2+3 | -1,234.50 |\n| - | 0 |\n\
         | `\"=1+1\"` | x;=1+1 |\n");
    assert_eq!(
        table.csv(','),
        "\u{feff}\"Tên, họ\",Giá\r\n\
         \"Ánh \"\"Tư\"\"\",'=1+1\r\n\
         \"a\nb\",-5\r\n\
         '@SUM(A1),'+84 912\r\n\
         '-2+3,\"-1,234.50\"\r\n\
         -,0\r\n\
         \"\"\"=1+1\"\"\",\"x;=1+1\"\r\n"
    );
    // As Excel reads it where a comma is the mark before a fraction.
    let there = one("| A | B |\n| - | - |\n| 1,5 | x;=1+1 |\n| a | b |\n").csv(';');
    assert_eq!(there, "\u{feff}A;B\r\n\"1,5\";\"x;=1+1\"\r\na;b\r\n");
    assert_eq!(
        table.tabbed(),
        "Tên, họ\tGiá\nÁnh \"Tư\"\t'=1+1\na b\t-5\n'@SUM(A1)\t'+84 912\n'-2+3\t-1,234.50\n-\t0\n\
         \"\"\"=1+1\"\"\"\tx;=1+1"
    );
    // Words stay words where the HTML is pasted.
    let html = one("| A |\n| - |\n| `<img src=x>` & co |\n").html();
    assert!(
        html.contains("<td>&lt;img src=x&gt; &amp; co</td>"),
        "{html}"
    );
}

#[test]
fn numbers_sort_by_what_they_are_and_empty_cells_are_last_both_ways() {
    use SortOrder::{Ascending, Descending};
    let cells = ["$1,040", "", "n/a", "-$5", "9", "12%", "–"];
    assert_eq!(
        sorted(&cells, Ascending),
        ["-$5", "12%", "9", "$1,040", "n/a", "", "–"]
    );
    assert_eq!(
        sorted(&cells, Descending),
        ["n/a", "$1,040", "9", "12%", "-$5", "", "–"]
    );
    // A comma before the fraction, as in Vietnam.
    assert_eq!(
        sorted(&["1.234,5", "2.000", "7,25"], Ascending),
        ["7,25", "1.234,5", "2.000"]
    );
    assert_eq!(
        sorted(&["12.000 đ", "900 đ", "1.500 đ"], Ascending),
        ["900 đ", "1.500 đ", "12.000 đ"]
    );
    // A point before three figures is no thousand when the column says so.
    for cells in [["0.125", "12", "3.142"], ["1.5", "2", "1.234"]] {
        let mut by_value = cells.to_vec();
        by_value.sort_by(|a, b| {
            let value = |s: &str| s.parse::<f64>().unwrap();
            value(a).total_cmp(&value(b))
        });
        assert_eq!(sorted(&cells, Ascending), by_value);
    }
    assert_eq!(
        sorted(&["Em", "Đào", "ánh", "Bình", "an"], Ascending),
        ["an", "ánh", "Bình", "Đào", "Em"]
    );
}

/// The parser adds only so many of the cells that rows lack.
#[test]
fn every_row_has_all_its_cells_however_many_are_not_written() {
    let titles = "| a ".repeat(600);
    let rows = "| b |\n".repeat(600);
    let table = one(&format!("{titles}|\n{}|\n{rows}", "| - ".repeat(600)));
    assert!(table.rows.len() > 400);
    assert!(table.rows.iter().all(|row| row.len() == 600));
}

/// The window on `bot` of the made-up world with tables.
fn tables_of(bot: &str) -> World {
    let mut w = world();
    native::tables_made_up::install(&w.service);
    assert!(w.rt.press_key(&format!("bot-{bot}")));
    settle(&mut w.rt, |a| a.state.loaded && a.state.idle());
    rest(&mut w.rt);
    w
}

/// The button under a reply that has tables.
fn button(w: &mut World) -> Option<String> {
    fn is(n: &Value) -> bool {
        n["key"]
            .as_str()
            .is_some_and(|k| (k.strip_prefix("table-")).is_some_and(|id| id.parse::<i64>().is_ok()))
    }
    find(&w.rt.tree(), &is).map(|n| n["key"].as_str().expect("a key").to_owned())
}

fn show_large(w: &mut World) {
    let button = button(w).expect("the reply has a table");
    press(w, &button);
    press(w, &format!("{button}:menu:2"));
}

fn copied(w: &World) -> String {
    (w.rt.clipboard_item().text)
        .clone()
        .expect("text is copied")
}

#[test]
fn a_reply_offers_its_tables_once_it_is_written() {
    let mut w = opened("b5");
    let say = |w: &World, entry: Value| w.service.say("b5", entry);
    say(
        &w,
        json!({"type": "prompt", "nonce": "t", "text": "Which trees?"}),
    );
    say(&w, json!({"type": "turn_start", "nonce": "t"}));
    say(
        &w,
        json!({"type": "text", "delta": "| Tree |\n| --- |\n| Pear |\n"}),
    );
    settle(&mut w.rt, |a| {
        a.state
            .items
            .iter()
            .any(|i| matches!(i, native::chat::Item::Reply { text, .. } if text.contains("Pear")))
    });
    rest(&mut w.rt);
    assert_eq!(button(&mut w), None);
    say(&w, json!({"type": "turn_end", "reason": "done"}));
    settle(&mut w.rt, |a| !a.working());
    rest(&mut w.rt);
    assert!(button(&mut w).is_some());
}

#[test]
fn the_table_that_is_chosen_is_the_one_copied() {
    let mut w = tables_of("b5");
    let button = button(&mut w).expect("the reply has tables");
    press(&mut w, &button);
    press(&mut w, &format!("{button}:menu:1"));
    press(&mut w, &format!("{button}:menu:1:sub:0"));
    assert_eq!(copied(&w), "Picker\tDays\nÁnh\t12\nBình\t9\nĐào\t15");
    let html = w.rt.clipboard_item().html.clone().expect("HTML too");
    assert!(html.contains("<th>Picker</th>") && html.contains("<td>Đào</td>"));
}

#[test]
fn a_large_table_is_copied_and_saved_as_it_is_sorted() {
    let mut w = tables_of("b6");
    show_large(&mut w);
    press(&mut w, "table-large:grid:h:c4");
    press(&mut w, "table-large:grid:h:c4");
    press(&mut w, "table-large:copy");
    let text = copied(&w);
    let orchards: Vec<&str> = (text.lines().skip(1))
        .map(|l| l.split('\t').next().expect("a cell"))
        .collect();
    assert_eq!(orchards, ["Mill", "Hill", "Gate", "River"]);

    let folder = std::env::temp_dir().join(format!("bate-tables-{}", std::process::id()));
    std::fs::create_dir_all(&folder).expect("a folder");
    let file = folder.join("orchards.csv");
    press(&mut w, "table-large:save");
    assert!(w.rt.answer_panel(vec![file.clone()]));
    settle(&mut w.rt, |_| file.exists());
    let saved = std::fs::read_to_string(&file).expect("the file is UTF-8");
    let saved = saved.replace(native::tables::separator(), "|");
    assert!(saved.starts_with("\u{feff}Orchard|Town|"), "{saved}");
    assert!(saved.contains("\r\nMill|Hội An|Comice|"), "{saved}");

    w.rt.key_down(&weft::KeyEvent::new("Escape"));
    rest(&mut w.rt);
    assert!(!w.rt.state().tables.is_large());

    // A place that cannot be written to is said.
    let button = button(&mut w).expect("the reply has a table");
    press(&mut w, &button);
    press(&mut w, &format!("{button}:menu:1"));
    assert!(w.rt.answer_panel(vec![folder.join("gone/orchards.csv")]));
    settle(&mut w.rt, |a| a.state.error.is_some());
    rest(&mut w.rt);
    assert!(shows(&mut w.rt, "The table was not saved"));
    let _ = std::fs::remove_dir_all(&folder);
}
