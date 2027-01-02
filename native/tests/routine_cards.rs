//! A proposed routine's card, "Make this a routine" and the ready-made jobs: what the window
//! shows and sends, against the made-up service.

#![cfg(feature = "gui")]

mod support;

use native::app::{App, picture_now};
use native::bridge::Bridge;
use native::fixture::{Data, Fixture};
use native::window::{rest, runtime, settle};
use native::zone::Zone;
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
fn an_install_that_went_leaves_the_terms_of_another_job_open() {
    let mut w = fresh(recipes(&[]));
    press(&mut w, "jobs-morning-brief-set-up");
    w.service.hold("install_recipe");
    press(&mut w, "jobs-morning-brief-install");
    sent(&w, |r| r["type"] == "install_recipe");
    press(&mut w, "jobs-research-scout-set-up");
    type_into(&mut w, "jobs:answer", "Which plums keep best?");
    w.service.release("install_recipe");
    settle(&mut w.rt, |a| a.state.idle());
    rest(&mut w.rt);
    w.rt.finish_rows();
    assert!(has_key(&mut w.rt, "jobs-research-scout-install"));
    assert_eq!(
        w.rt.state().forms.typed("jobs:answer"),
        Some("Which plums keep best?")
    );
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

/// `recipes`, where Morning Brief ends in a card, as the shipped one does.
fn card_jobs() -> Value {
    let mut listed = recipes(&[]);
    listed["recipes"][0]["needs"] = json!(["emit_brief_card"]);
    listed
}

/// `get_channels` of a bot with these Telegram chats.
fn telegram_chats(chats: &[(&str, &str)]) -> Value {
    let chats: Vec<Value> = (chats.iter())
        .map(|(chat, name)| json!({"chat": chat, "name": name}))
        .collect();
    json!({"channels": [{"kind": "telegram", "hasToken": true, "pairing": false,
        "chats": chats, "error": null}]})
}

/// `b5` open with nothing said, drawn light or dark, its job with a card set up and `chats`
/// paired with it.
fn setting_up(chats: &[(&str, &str)], dark: bool) -> World {
    let service = Fixture::start(Data::sample());
    service.change(|d| {
        d.transcripts.insert("b5".into(), Vec::new());
    });
    let bridge = Bridge::start(service.socket().to_path_buf());
    let app = App::new(bridge, Zone::Fixed(0), Some(picture_now()), Some("b5"));
    let mut rt = runtime(app, (900.0, 760.0), 1.0, dark);
    settle(&mut rt, |a| {
        a.state.loaded && a.state.pages.get(native::jobs::LISTED).is_some() && a.state.idle()
    });
    rest(&mut rt);
    let mut w = World { rt, service };
    w.service.answer("get_channels", telegram_chats(chats));
    listed_now(&mut w, card_jobs());
    press(&mut w, "jobs-morning-brief-set-up");
    settle(&mut w.rt, |a| {
        a.state.pages.get("recipe:channels:b5").is_some() && a.state.idle()
    });
    rest(&mut w.rt);
    w.rt.finish_rows();
    w
}

/// Where the install sends the card.
fn installed_to(w: &mut World) -> (String, String) {
    press(w, "jobs-morning-brief-install");
    let sent = sent(w, |r| r["type"] == "install_recipe");
    let field = |name: &str| sent[name].as_str().expect(name).to_owned();
    (field("deliverChannel"), field("deliverChat"))
}

#[test]
fn with_two_chats_none_is_chosen_for_the_person() {
    let two = [("7", "Dat"), ("9", "Family")];
    let mut w = setting_up(&two, false);
    assert_eq!(installed_to(&mut w), (String::new(), String::new()));
    let mut w = setting_up(&two, false);
    press(&mut w, "jobs:chat");
    press(&mut w, "jobs:chat:list:1");
    assert_eq!(installed_to(&mut w), ("telegram".into(), "9".into()));
}

#[test]
fn the_terms_opened_for_one_bot_are_not_shown_as_another_bots() {
    let mut w = setting_up(&[("7", "Dat")], false);
    // Today offers the job to another bot than the one it was set up in.
    w.rt.update(|app, _| app.go(native::app::Screen::Today));
    settle(&mut w.rt, |a| a.state.idle());
    rest(&mut w.rt);
    w.rt.finish_rows();
    assert!(!has_key(&mut w.rt, "jobs-morning-brief-install"));
    // Set up there, that bot's chats are read and the install can be pressed.
    press(&mut w, "jobs-morning-brief-set-up");
    settle(&mut w.rt, |a| a.state.idle());
    rest(&mut w.rt);
    press(&mut w, "jobs-morning-brief-install");
    let sent = sent(&w, |r| r["type"] == "install_recipe");
    assert_ne!(sent["bot"], "b5", "{sent}");
}
