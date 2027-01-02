//! The page Every row through the window.

#![cfg(feature = "gui")]

mod support;

use native::app::Screen;
use native::every_row;
use native::window::{picture_ready, rest, settle};
use serde_json::json;
use support::*;

fn come(w: &mut World) {
    settle(&mut w.rt, picture_ready);
    rest(&mut w.rt);
}

#[test]
fn all_rows_are_only_asked_with_the_request_that_was_tried() {
    let mut w = opened("b1");
    w.rt.update(|app, _| app.go(Screen::EveryRow));
    come(&mut w);
    let path = std::path::Path::new("/tables/comments.xlsx");
    w.rt.update(|app, _| every_row::chosen(app, path));
    come(&mut w);
    assert!(shows(&mut w.rt, "Only the first sheet, “Comments”"));
    // With no request there is nothing to try.
    w.rt.press_key("rows-try");
    come(&mut w);
    assert!(requests_of(&w.service, "try_rows").is_empty());

    w.service.answer("try_rows", json!({"run": 1}));
    type_into(&mut w, "rows:request", "Describe");
    press(&mut w, "rows-column-1");
    press(&mut w, "rows-try");
    come(&mut w);
    let asked = requests_of(&w.service, "try_rows");
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0]["request"], "Describe {City}");
    assert_eq!(
        (&asked[0]["column"], &asked[0]["bot"]),
        (&json!("Answer"), &json!("b1"))
    );
    assert!(requests_of(&w.service, "act_rows").is_empty());

    assert!(shows(
        &mut w.rt,
        "The other 125 rows may use about 51,500 tokens"
    ));
    assert!(has_key(&mut w.rt, "rows-all"));
    type_into(&mut w, "rows:column", "x");
    come(&mut w);
    assert!(
        !has_key(&mut w.rt, "rows-all"),
        "these words were not tried"
    );
    press(&mut w, "rows-try");
    come(&mut w);
    let again = requests_of(&w.service, "try_rows").pop().unwrap();
    assert_eq!((&again["run"], &again["path"]), (&json!(1), &json!(null)));
    press(&mut w, "rows-all");
    come(&mut w);
    let act = requests_of(&w.service, "act_rows").pop().unwrap();
    assert_eq!(
        (&act["run"], &act["action"]),
        (&json!(1), &json!("run_all"))
    );
}

#[test]
fn a_large_table_is_shown_a_part_at_a_time() {
    let mut w = opened("b1");
    w.rt.update(|app, _| app.go(Screen::EveryRow));
    come(&mut w);
    press(&mut w, "rows-open-5");
    come(&mut w);
    assert!(has_key(&mut w.rt, "rows-line-50") && !has_key(&mut w.rt, "rows-line-51"));
    press(&mut w, "rows-next");
    come(&mut w);
    assert!(has_key(&mut w.rt, "rows-line-51") && !has_key(&mut w.rt, "rows-line-50"));
    press(&mut w, "rows-which:1");
    come(&mut w);
    let part = requests_of(&w.service, "open_rows").pop().unwrap();
    assert_eq!((&part["from"], &part["failed"]), (&json!(0), &json!(true)));
    // Those that are asked again are no longer among the failed ones.
    press(&mut w, "rows-again");
    come(&mut w);
    let part = requests_of(&w.service, "open_rows").pop().unwrap();
    assert_eq!((&part["from"], &part["failed"]), (&json!(0), &json!(false)));
    press(&mut w, "rows-save");
    come(&mut w);
    assert!(has_key(&mut w.rt, "rows-saved"));
    press(&mut w, "rows-delete");
    press(&mut w, "rows-delete-yes");
    come(&mut w);
    assert!(
        has_key(&mut w.rt, "rows-empty"),
        "the page is at its start again"
    );
}
