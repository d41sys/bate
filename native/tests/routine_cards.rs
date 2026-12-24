//! A proposed routine's card, "Make this a routine" and the ready-made jobs: what the window
//! shows and sends, against the made-up service.

#![cfg(feature = "gui")]

mod support;

use native::window::settle;
use serde_json::{Value, json};
use support::*;

const CARD: &str = "abc";

fn card_entry(status: &str) -> Value {
    json!({"type": "routine_card", "id": CARD, "status": status, "routineId": null,
        "when": "Weekdays at 08:00, Europe/Berlin time",
        "proposal": {"name": "Weekday mail", "prompt": "Summarise my unread mail.\nName who waits.",
            "schedule": {"frequency": "weekly", "interval": 1, "time": "08:00",
                "daysOfWeek": ["mon", "tue", "wed", "thu", "fri"], "timezone": "Europe/Berlin"},
            "precheck": "test -s inbox.txt", "rationale": "You asked for it each morning."}})
}

/// `b1` open with the card at the end of its conversation.
fn carded() -> World {
    let mut w = opened("b1");
    w.service.say("b1", card_entry("pending"));
    settle(&mut w.rt, |a| {
        a.shown.iter().any(|i| i.kind() == "routine_card")
    });
    w.rt.finish_rows();
    w
}

fn changed(w: &mut World, status: &str) {
    w.service.send(json!({"type": "routine_card_changed", "bot": "b1", "card": {
        "id": CARD, "bot": "b1", "conversation": "c-b1", "when": "Weekdays at 08:00, Europe/Berlin time",
        "status": status, "atMs": 1, "proposal": card_entry(status)["proposal"]}}));
    let words = match status {
        "created" => "Created.",
        "dismissed" => "Dismissed. Nothing was created.",
        _ => "Created, and deleted since.",
    };
    let at = std::time::Instant::now();
    while !shows(&mut w.rt, words) {
        assert!(
            at.elapsed().as_secs() < 10,
            "no `{words}`: {:?}",
            texts(&mut w.rt)
        );
        native::window::rest(&mut w.rt);
    }
}

/// The key of the card's button `name`, which must be there.
fn button(w: &mut World, name: &str) -> String {
    let key = format!("routine-card-{CARD}-{name}");
    assert!(has_key(&mut w.rt, &key), "{key}: {:?}", texts(&mut w.rt));
    key
}

#[test]
fn a_proposed_routine_says_all_of_it_and_only_a_press_sends_create() {
    let mut w = carded();
    for words in [
        "Weekday mail",
        "Weekdays at 08:00, Europe/Berlin time",
        "Summarise my unread mail.\nName who waits.",
        "test -s inbox.txt",
        "this command runs on this Mac without asking you",
        "You asked for it each morning.",
    ] {
        assert!(shows(&mut w.rt, words), "{words}: {:?}", texts(&mut w.rt));
    }
    assert!(requests_of(&w.service, "create_proposed_routine").is_empty());
    // The answer is held back: a second press while the first is out sends nothing.
    w.service.hold("create_proposed_routine");
    let create = button(&mut w, "create");
    press(&mut w, &create);
    let sent = sent(&w, |r| r["type"] == "create_proposed_routine");
    assert_eq!(
        (sent["bot"].as_str(), sent["card"].as_str()),
        (Some("b1"), Some(CARD))
    );
    assert!(sent.get("routine").is_none(), "{sent}");
    w.rt.press_key(&create);
    native::window::rest(&mut w.rt);
    w.service.release("create_proposed_routine");
    changed(&mut w, "created");
    assert_eq!(requests_of(&w.service, "create_proposed_routine").len(), 1);
    assert!(!has_key(&mut w.rt, &create));
    let open = button(&mut w, "open");
    press(&mut w, &open);
    settle(&mut w.rt, |a| a.screen == native::app::Screen::Routines);
}

#[test]
fn a_dismissed_card_says_so_and_a_refusal_is_said_by_the_card() {
    let mut w = carded();
    w.service.refuse(
        "create_proposed_routine",
        "expired",
        "The time of this proposal has passed. Choose Edit first and give another.",
    );
    let create = button(&mut w, "create");
    press(&mut w, &create);
    settle(&mut w.rt, |a| {
        a.state
            .pages
            .saves
            .error(&native::routine_card::key(CARD))
            .is_some()
    });
    w.rt.finish_rows();
    assert!(shows(&mut w.rt, "The time of this proposal has passed."));
    assert!(w.rt.state().state.error.is_none());
    let dismiss = button(&mut w, "dismiss");
    press(&mut w, &dismiss);
    let sent = sent(&w, |r| r["type"] == "dismiss_proposed_routine");
    assert_eq!(sent["card"], CARD);
    changed(&mut w, "dismissed");
    assert!(!has_key(&mut w.rt, &create));
}

#[test]
fn edit_first_opens_the_dialog_filled_and_add_settles_the_card_with_what_it_holds() {
    let mut w = carded();
    let edit = button(&mut w, "edit");
    press(&mut w, &edit);
    // The schedule field by field.
    press(&mut w, "routines:dialog:exact/summary");
    w.rt.finish_rows();
    for (key, value) in [
        ("routines:dialog:name", "Weekday mail"),
        (
            "routines:dialog:prompt",
            "Summarise my unread mail.\nName who waits.",
        ),
        ("routines:dialog:time", "08:00"),
        ("routines:dialog:precheck", "test -s inbox.txt"),
    ] {
        let node = node_of(&mut w.rt, key).unwrap_or_else(|| panic!("{key}"));
        assert_eq!(node["value"], value, "{key}");
    }
    assert!(shows(&mut w.rt, "New routine"));
    assert!(shows(
        &mut w.rt,
        "Runs: Weekdays at 08:00, Europe/Berlin time"
    ));
    type_into(&mut w, "routines:dialog:name", " (short)");
    press(&mut w, "routines-go");
    let sent = sent(&w, |r| r["type"] == "create_proposed_routine");
    assert_eq!(sent["card"], CARD);
    let routine = &sent["routine"];
    assert_eq!(routine["name"], "Weekday mail (short)");
    assert!(routine.get("id").is_none(), "{routine}");
    assert_eq!(routine["precheck"], "test -s inbox.txt");
    assert_eq!(
        routine["schedule"]["daysOfWeek"],
        json!(["mon", "tue", "wed", "thu", "fri"])
    );
    assert_eq!(routine["schedule"]["timezone"], "Europe/Berlin");
    assert!(requests_of(&w.service, "set_routine").is_empty());
    settle(&mut w.rt, |a| a.routines.ask.is_none());
}

/// `b5` with one finished turn of `text`: the person's own when `own`.
fn said(text: &str, own: bool) -> (World, i64) {
    let mut w = world();
    let mut entry = json!({"type": "prompt", "nonce": "said", "text": text});
    if own {
        entry["own"] = json!(true);
    }
    let rows = [
        entry,
        json!({"type": "turn_start", "nonce": "said"}),
        json!({"type": "turn_end", "reason": "done"}),
    ];
    w.service.change(|d| {
        d.transcripts.insert(
            "b5".into(),
            (1..)
                .zip(rows)
                .map(|(seq, entry)| json!({"seq": seq, "at": seq * 1000, "entry": entry}))
                .collect(),
        );
    });
    assert!(w.rt.press_key("bot-b5"));
    settle(&mut w.rt, |a| {
        a.state.loaded && !a.shown.is_empty() && a.state.idle()
    });
    w.rt.finish_rows();
    let id =
        w.rt.state()
            .shown
            .iter()
            .rev()
            .find_map(|i| match i {
                native::chat::Shown::Item(native::chat::Item::User(s)) => Some(s.id),
                _ => None,
            })
            .unwrap();
    (w, id)
}

fn value(w: &mut World, key: &str) -> Value {
    node_of(&mut w.rt, key).unwrap_or_else(|| panic!("{key}"))["value"].clone()
}

fn make_routine_of(w: &mut World, id: i64) {
    assert!(w.rt.press_key(&format!("routine-{id}")));
    native::window::rest(&mut w.rt);
}

#[test]
fn only_what_the_person_wrote_can_be_made_a_routine() {
    let (mut w, id) = said("[Routine: Job]\nCheck the mail.", false);
    assert!(!has_key(&mut w.rt, &format!("routine-{id}")));
    let (mut w, id) = said("Check the mail.", true);
    assert!(has_key(&mut w.rt, &format!("routine-{id}")));
}

#[test]
fn a_sure_schedule_in_the_message_fills_the_dialog_and_leaves_its_words_out() {
    let (mut w, id) = said("Every weekday morning at 8, summarise my mail", true);
    make_routine_of(&mut w, id);
    press(&mut w, "routines:dialog:exact/summary");
    assert_eq!(value(&mut w, "routines:dialog:prompt"), "Summarise my mail");
    assert_eq!(value(&mut w, "routines:dialog:time"), "08:00");
    assert!(shows(&mut w.rt, "Runs: Weekdays at 08:00, this Mac's time"));
    press(&mut w, "routines-go");
    let sent = sent(&w, |r| r["type"] == "set_routine");
    assert_eq!(sent["routine"]["schedule"]["frequency"], "weekly");
    assert_eq!(
        sent["routine"]["schedule"]["daysOfWeek"],
        json!(["mon", "tue", "wed", "thu", "fri"])
    );
}

#[test]
fn a_message_that_says_no_sure_time_makes_the_dialog_ask_and_offers_the_weekdays() {
    let (mut w, id) = said("Summarise my mail.", true);
    make_routine_of(&mut w, id);
    assert_eq!(value(&mut w, "routines:dialog:time"), "");
    assert!(shows(&mut w.rt, "Choose when it runs."));
    assert!(shows(&mut w.rt, "Repeat every"));
    assert_eq!(chosen(&mut w.rt, "routines:dialog:unit"), "day");
    assert!(!w.rt.press_key("routines-go"), "no time, no routine");
    choose(&mut w, "routines:dialog:unit", "week");
    type_into(&mut w, "routines:dialog:time", "17:30");
    assert!(shows(&mut w.rt, "Choose at least one day."));
    assert!(!w.rt.press_key("routines-go"), "no day, no weekly routine");
    for day in ["mon", "thu"] {
        press(&mut w, &format!("routines-day-{day}"));
    }
    assert!(shows(&mut w.rt, "Runs: Mon, Thu at 17:30, this Mac's time"));
    press(&mut w, "routines-go");
    let sent = sent(&w, |r| r["type"] == "set_routine");
    assert_eq!(
        sent["routine"]["schedule"]["daysOfWeek"],
        json!(["mon", "thu"])
    );
}

#[test]
fn the_command_of_a_proposal_stands_above_the_schedule_when_edited_first() {
    let mut w = carded();
    let edit = button(&mut w, "edit");
    press(&mut w, &edit);
    // The schedule field by field.
    press(&mut w, "routines:dialog:exact/summary");
    w.rt.finish_rows();
    let command = by_key(&mut w.rt, "routines:dialog:precheck");
    let starts = by_text(&mut w.rt, "What starts it");
    assert!(command.y < starts.y, "{command:?} {starts:?}");
    press(&mut w, "routines-day-fri");
    press(&mut w, "routines-go");
    let sent = sent(&w, |r| r["type"] == "create_proposed_routine");
    assert_eq!(
        sent["routine"]["schedule"]["daysOfWeek"],
        json!(["mon", "tue", "wed", "thu"])
    );
}

fn recipes(installed: &[&str]) -> Value {
    json!({"recipes": [
        {"id": "morning-brief", "name": "Morning Brief", "offer": "Reads your calendar and inbox.",
            "reads": ["mail", "calendar"], "readOnly": true, "installed": installed,
            "schedule": {"frequency": "daily", "time": "07:30"}},
        {"id": "research-scout", "name": "Research Scout", "offer": "Researches your question.",
            "asks": "question", "plugins": ["web-search-fetch", "browser"],
            "installed": []}]})
}

/// The jobs as the service now lists them: a routine changed somewhere, so they are read again.
fn listed_now(w: &mut World, listed: Value) {
    let ids: Vec<Value> = listed["recipes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].clone())
        .collect();
    w.service.answer("list_recipes", listed);
    w.service
        .send(json!({"type": "routines_changed", "bot": "b5"}));
    settle(&mut w.rt, |a| {
        a.state.pages.get(native::jobs::LISTED).is_some_and(|l| {
            l["recipes"]
                .as_array()
                .is_some_and(|r| r.iter().map(|r| r["id"].clone()).eq(ids.iter().cloned()))
        }) && a.state.idle()
    });
    w.rt.finish_rows();
}

/// `b5` open with nothing said.
fn fresh(listed: Value) -> World {
    let mut w = world();
    w.service.change(|d| {
        d.transcripts.insert("b5".into(), Vec::new());
    });
    assert!(w.rt.press_key("bot-b5"));
    settle(&mut w.rt, |a| {
        a.state.loaded && a.state.pages.get(native::jobs::LISTED).is_some() && a.state.idle()
    });
    listed_now(&mut w, listed);
    w
}

#[test]
fn an_empty_conversation_offers_the_jobs_the_bot_has_not_and_installs_one_in_two_presses() {
    let mut w = fresh(recipes(&[]));
    assert!(shows(&mut w.rt, "Reads your calendar and inbox."));
    assert!(!shows(&mut w.rt, "Installing lets this bot read"));
    press(&mut w, "jobs-morning-brief-set-up");
    assert!(shows(
        &mut w.rt,
        "Installing lets this bot read Mail and Calendar without asking."
    ));
    assert!(requests_of(&w.service, "install_recipe").is_empty());
    press(&mut w, "jobs-morning-brief-install");
    let sent = sent(&w, |r| r["type"] == "install_recipe");
    assert_eq!(
        (
            sent["bot"].as_str(),
            sent["recipeId"].as_str(),
            &sent["grant"]
        ),
        (
            Some("b5"),
            Some("morning-brief"),
            &json!(["mail", "calendar"])
        )
    );
}

#[test]
fn an_installed_job_is_not_offered_again() {
    let mut w = fresh(recipes(&["b5"]));
    assert!(
        !has_key(&mut w.rt, "jobs-morning-brief"),
        "{:?}",
        texts(&mut w.rt)
    );
    assert!(has_key(&mut w.rt, "jobs-research-scout"));
}

#[test]
fn an_empty_today_offers_the_jobs_no_bot_has() {
    let mut w = world();
    w.rt.update(|app, _| app.go(native::app::Screen::Today));
    settle(&mut w.rt, |a| {
        a.state.pages.get(native::jobs::LISTED).is_some() && a.state.idle()
    });
    listed_now(&mut w, recipes(&["b2"]));
    assert!(
        !has_key(&mut w.rt, "jobs-morning-brief"),
        "{:?}",
        texts(&mut w.rt)
    );
    press(&mut w, "jobs-research-scout-set-up");
    assert!(shows(&mut w.rt, "Searches and reads the web"));
    assert!(!shows(&mut w.rt, "Uses:"), "{:?}", texts(&mut w.rt));
    assert!(shows(&mut w.rt, "Your question"));
    assert!(
        !w.rt.press_key("jobs-research-scout-install"),
        "no question yet"
    );
    type_into(&mut w, "jobs:answer", "How do tides work?");
    press(&mut w, "jobs-research-scout-install");
    let sent = sent(&w, |r| r["type"] == "install_recipe");
    assert_eq!(sent["answer"], "How do tides work?");
    assert_eq!(sent["recipeId"], "research-scout");
    assert!(
        sent["bot"].as_str().is_some_and(|b| !b.is_empty()),
        "{sent}"
    );
}

#[test]
fn a_bot_that_cannot_do_a_job_is_told_which_kind_can() {
    let mut listed = recipes(&[]);
    for job in listed["recipes"].as_array_mut().unwrap() {
        job["unable"] = json!(["b5"]);
    }
    let mut w = fresh(listed);
    assert!(!has_key(&mut w.rt, "jobs-morning-brief"));
    assert!(
        shows(
            &mut w.rt,
            "Morning Brief and Research Scout need a bot on Bate's own engine."
        ),
        "{:?}",
        texts(&mut w.rt)
    );
}

#[test]
fn the_terms_of_a_job_close_when_the_bot_is_changed() {
    let mut w = fresh(recipes(&[]));
    press(&mut w, "jobs-morning-brief-set-up");
    assert!(has_key(&mut w.rt, "jobs-morning-brief-install"));
    assert!(w.rt.press_key("bot-b1"));
    native::window::rest(&mut w.rt);
    assert!(w.rt.press_key("bot-b5"));
    settle(&mut w.rt, |a| a.state.idle());
    w.rt.finish_rows();
    assert!(has_key(&mut w.rt, "jobs-morning-brief-set-up"));
    assert!(!has_key(&mut w.rt, "jobs-morning-brief-install"));
}

#[test]
fn the_terms_of_a_job_close_when_another_bots_conversation_is_opened() {
    let mut w = fresh(recipes(&[]));
    press(&mut w, "jobs-morning-brief-set-up");
    let mine =
        w.rt.state()
            .state
            .open
            .as_ref()
            .unwrap()
            .conversation
            .clone()
            .unwrap();
    w.rt.update(|app, _| app.open_conversation("b1", "c-b1"));
    native::window::rest(&mut w.rt);
    w.rt.update(|app, _| app.open_conversation("b5", &mine));
    settle(&mut w.rt, |a| a.state.loaded && a.state.idle());
    w.rt.finish_rows();
    assert!(has_key(&mut w.rt, "jobs-morning-brief-set-up"));
    assert!(!has_key(&mut w.rt, "jobs-morning-brief-install"));
}

#[test]
fn a_new_address_is_asked_about_before_it_takes_the_place_of_the_old_one() {
    let mut w = world();
    w.service.answer(
        "list_recipes",
        json!({"recipes": [{"id": "page-watch", "name": "Page Watch",
            "description": "Watches a page.", "asks": "url"}]}),
    );
    w.service.refuse(
        "install_recipe",
        "answer_differs",
        "Page Watch has your changes here and watches another page.",
    );
    press(&mut w, "addons");
    go_addons_page(&mut w, "Bundles & Recipes");
    settle(&mut w.rt, |a| a.state.idle());
    w.rt.finish_rows();
    type_into(
        &mut w,
        "addons:recipe:answer:page-watch",
        "https://news.example.org/new",
    );
    press(&mut w, "addons-recipe-install-page-watch");
    let first = sent(&w, |r| r["type"] == "install_recipe");
    assert!(first.get("replaceAnswer").is_none(), "{first}");
    settle(&mut w.rt, |a| a.state.idle());
    w.rt.finish_rows();
    assert!(shows(&mut w.rt, "watches another page."));
    assert!(
        shows(&mut w.rt, "Replace and Install"),
        "{:?}",
        texts(&mut w.rt)
    );
    press(&mut w, "addons-recipe-install-page-watch");
    let second = sent(&w, |r| {
        r["type"] == "install_recipe" && r["replaceAnswer"] == true
    });
    assert_eq!(second["answer"], "https://news.example.org/new");
}

fn ticked(w: &mut World, key: &str) -> bool {
    let tree = w.rt.tree();
    find(&tree, &|n| n["key"] == key).is_some_and(|n| n["checked"] == true)
}

/// The Routines page of `b1` with one weekly routine saved without days, anchored on a
/// Wednesday in its own zone, its dialog open.
fn editing_a_week_without_days() -> (World, Value) {
    let mut w = world();
    let schedule = json!({"frequency": "weekly", "interval": 2, "time": "08:00",
        "timezone": "Asia/Tokyo"});
    w.service.answer(
        "list_routines",
        json!({"routines": [{"id": "r1", "name": "Tidy", "prompt": "Tidy the notes.",
            "enabled": true, "schedule": schedule, "anchor": "2026-06-03"}]}),
    );
    press(&mut w, "bot-b1");
    settle(&mut w.rt, |a| a.state.idle());
    w.rt.finish_rows();
    go_page(&mut w, 1);
    settle(&mut w.rt, |a| a.state.idle());
    w.rt.finish_rows();
    press(&mut w, "routine-r1-more");
    press(&mut w, "routine-r1-menu:0");
    w.rt.finish_rows();
    (w, schedule)
}

#[test]
fn a_weekly_routine_saved_without_days_shows_its_day_and_keeps_its_timing() {
    let (mut w, schedule) = editing_a_week_without_days();
    assert!(ticked(&mut w, "routines-day-wed"));
    assert!(!ticked(&mut w, "routines-day-mon"));
    assert!(!shows(&mut w.rt, "Choose at least one day."));
    type_into(&mut w, "routines:dialog:prompt", " Say what changed.");
    press(&mut w, "routines-go");
    let saved = sent(&w, |r| r["type"] == "set_routine");
    assert_eq!(saved["routine"]["schedule"], schedule);

    // A new time starts the count again, so the day is then written out.
    let (mut w, _) = editing_a_week_without_days();
    assert!(w.rt.focus("routines:dialog:time"));
    assert!(w.rt.select_all());
    type_into(&mut w, "routines:dialog:time", "10:00");
    press(&mut w, "routines-go");
    let saved = sent(&w, |r| r["type"] == "set_routine");
    assert_eq!(saved["routine"]["schedule"]["daysOfWeek"], json!(["wed"]));
}

#[test]
fn an_offered_job_is_a_card_whose_edge_is_the_columns() {
    let mut w = fresh(recipes(&[]));
    let card = bounds_of(&node_of(&mut w.rt, "jobs-morning-brief").expect("the job"));
    let lined = w.rt.frame().cmds.iter().any(|c| {
        matches!(c, weft_gfx::Cmd::Border { rect, .. }
            if (rect.x - card.x).abs() < 1.0 && (rect.y - card.y).abs() < 1.0
                && (rect.w - card.w).abs() < 1.0)
    });
    assert!(lined, "the closed job has no edge to line up with");
}

#[test]
fn a_proposal_and_a_job_say_what_follows_a_missed_time_before_they_are_made() {
    const TOLD: &str = "If a time is missed, Bate tells you and does not run it later.";
    let mut w = carded();
    assert!(shows(&mut w.rt, TOLD), "{:?}", texts(&mut w.rt));
    changed(&mut w, "created");
    assert!(!shows(&mut w.rt, TOLD));

    let mut w = fresh(recipes(&[]));
    press(&mut w, "jobs-morning-brief-set-up");
    assert!(shows(&mut w.rt, TOLD), "{:?}", texts(&mut w.rt));

    let mut often = recipes(&[]);
    often["recipes"][0]["schedule"] = json!({"frequency": "hourly", "time": "00:00"});
    let mut w = fresh(often);
    press(&mut w, "jobs-morning-brief-set-up");
    assert!(shows(
        &mut w.rt,
        "If a time is missed, it runs once when the bot can take it."
    ));
}
