//! The page Usage through the window.

#![cfg(feature = "gui")]

mod support;

use native::app::Screen;
use native::window::{picture_ready, rest, settle};
use serde_json::{Value, json};
use support::*;

fn asked(w: &World) -> Vec<Value> {
    let fields = |r: &Value| json!([r["days"], r["bot"]]);
    requests_of(&w.service, "list_usage")
        .iter()
        .map(fields)
        .collect()
}

fn go(w: &mut World, key: &str) {
    press(w, key);
    settle(&mut w.rt, picture_ready);
    rest(&mut w.rt);
}

#[test]
fn a_bot_narrows_the_page_and_a_model_with_no_price_says_so() {
    let mut w = opened("b1");
    w.rt.update(|app, _| app.go(Screen::Usage));
    settle(&mut w.rt, picture_ready);
    rest(&mut w.rt);
    assert!(shows(&mut w.rt, "Price not known"));
    assert!(shows(&mut w.rt, "85,300 tokens"));
    assert!(!has_key(&mut w.rt, "usage-one"));

    go(&mut w, "usage-bot-b2");
    assert!(has_key(&mut w.rt, "usage-one"));
    assert!(
        has_key(&mut w.rt, "usage-bot-b1"),
        "the others stay in the list"
    );
    go(&mut w, "usage-span:2");
    go(&mut w, "usage-all");
    let wanted = [
        json!([30, null]),
        json!([30, "b2"]),
        json!([90, "b2"]),
        json!([90, null]),
    ];
    assert_eq!(asked(&w), wanted);

    w.service.answer(
        "list_usage",
        json!({"days": [{"at": 0}], "bots": [], "models": [], "starts": [], "month": {},
            "lastMonth": {}, "lastMonthByNow": {}}),
    );
    go(&mut w, "usage-span:0");
    assert!(shows(&mut w.rt, "Nothing was used in these days."));
}

#[test]
fn a_page_of_a_bot_that_is_deleted_is_of_every_bot_again() {
    let mut w = opened("b1");
    w.rt.update(|app, _| app.go(Screen::Usage));
    settle(&mut w.rt, picture_ready);
    rest(&mut w.rt);
    go(&mut w, "usage-bot-b2");
    w.service.change(|d| d.bots.retain(|bot| bot["id"] != "b2"));
    w.service.send(json!({"type": "bots_changed"}));
    settle(&mut w.rt, |a| {
        a.state.bots.iter().all(|bot| bot.id != "b2") && a.state.idle()
    });
    assert_eq!(asked(&w).last(), Some(&json!([30, null])));
}
