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

#[test]
fn a_finished_turn_can_be_made_a_routine_with_its_message_as_the_prompt() {
    let mut w = opened("b1");
    let said =
        w.rt.state()
            .shown
            .iter()
            .rev()
            .find_map(|i| match i {
                native::chat::Shown::Item(native::chat::Item::User(s))
                    if s.took.is_some() && !s.past =>
                {
                    Some(s.clone())
                }
                _ => None,
            })
            .expect("a finished turn");
    let tool = format!("routine-{}", said.id);
    assert!(w.rt.press_key(&tool), "{tool}");
    native::window::rest(&mut w.rt);
    let prompt = node_of(&mut w.rt, "routines:dialog:prompt").expect("the dialog");
    assert_eq!(prompt["value"], said.text.trim());
    assert!(shows(&mut w.rt, "New routine"));
    press(&mut w, "routines-go");
    let sent = sent(&w, |r| r["type"] == "set_routine");
    assert_eq!(sent["routine"]["prompt"], said.text.trim());
    assert_eq!(sent["routine"]["schedule"]["frequency"], "daily");
    assert_eq!(sent["routine"]["schedule"]["time"], "09:00");
}

fn recipes(installed: &[&str]) -> Value {
    json!({"recipes": [
        {"id": "morning-brief", "name": "Morning Brief", "offer": "Reads your calendar and inbox.",
            "reads": ["mail", "calendar"], "readOnly": true, "installed": installed,
            "schedule": {"frequency": "daily", "time": "07:30"}},
        {"id": "research-scout", "name": "Research Scout", "offer": "Researches your question.",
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
    press(&mut w, "jobs-research-scout-install");
    let sent = sent(&w, |r| r["type"] == "install_recipe");
    assert_eq!(sent["recipeId"], "research-scout");
    assert!(
        sent["bot"].as_str().is_some_and(|b| !b.is_empty()),
        "{sent}"
    );
}
