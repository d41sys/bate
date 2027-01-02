//! Projects, the project dialog and a project's Bots and Settings, through the window on the
//! made-up service: what each shows, in the page's words, and every change it makes: the request
//! the service gets (command and fields) and what the window then shows (the refusal, the new
//! state, the page it goes to).

#![cfg(feature = "gui")]

mod projects_world;
mod support;

use native::app::Screen;
use native::window::{rest, settle};
use projects_world::*;
use serde_json::json;
use support::*;

// ---- Projects ---------------------------------------------------------------------------------

// ---- The dialog -------------------------------------------------------------------------------

// ---- A project's Bots -------------------------------------------------------------------------

// ---- A project's Settings -----------------------------------------------------------------------

/// The label of the option of the select under `key` that starts with `start`.
fn option_with(w: &mut World, key: &str, start: &str) -> String {
    press(w, key);
    let found = options_of(&mut w.rt, key)
        .into_iter()
        .find(|o| o.starts_with(start))
        .unwrap_or_else(|| panic!("`{key}` has no option that starts `{start}`"));
    press(w, key);
    found
}

#[test]
fn saving_sends_the_project_with_what_was_changed_and_what_was_not() {
    let mut w = page_of("p1", Screen::ProjectSettings);
    replace(&mut w, "psettings:name", "Orchard Two");
    replace(&mut w, "psettings:instructions", "Be brief.");
    replace(&mut w, "psettings:hosts", "tide.example.com");
    choose(&mut w, "psettings:lead", "Quill");
    press(&mut w, "psettings-save");
    settle(&mut w.rt, |a| {
        a.state.projects.iter().any(|p| p.name == "Orchard Two")
    });
    assert_eq!(
        got(&w, "set_project"),
        vec![
            json!({"project": {"id": "p1", "name": "Orchard Two", "folder": "orchard",
            "bots": ["b1", "b2", "b3"], "lead": "b2", "instructions": "Be brief.",
            "hosts": ["tide.example.com"], "workplace": "field-notes"}})
        ]
    );
}

#[test]
fn what_is_typed_stays_while_the_panel_is_shut_but_gives_way_to_a_change_made_since() {
    let mut w = page_of("p1", Screen::ProjectSettings);
    replace(&mut w, "psettings:name", "Orchard Two");
    replace(&mut w, "psettings:hosts", "tide.example.com");
    press(&mut w, native::panel::TOGGLE);
    w.rt.update(|app, _| {
        assert_eq!(app.screen, Screen::Room);
        let project = app.state.projects.iter_mut().find(|p| p.id == "p1");
        project.expect("the project").hosts = Some(vec!["frost.example.com".to_owned()]);
    });
    press(&mut w, native::panel::TOGGLE);
    settle(&mut w.rt, |a| a.state.idle());
    rest(&mut w.rt);
    assert_eq!(value(&mut w, "psettings:name"), "Orchard Two");
    assert_eq!(value(&mut w, "psettings:hosts"), "frost.example.com");
    // Another project's form is its own.
    w.rt.update(|app, _| app.open_project("p2"));
    settle(&mut w.rt, |a| a.state.idle());
    rest(&mut w.rt);
    assert_eq!(value(&mut w, "psettings:name"), "Harbor");
}

#[test]
fn what_is_typed_while_a_save_is_on_its_way_stays() {
    let mut w = page_of("p1", Screen::ProjectSettings);
    replace(&mut w, "psettings:name", "Orchard Two");
    w.service.hold("set_project");
    press(&mut w, "psettings-save");
    w.service.wait_request(|r| r["type"] == "set_project");
    replace(&mut w, "psettings:name", "Orchard Three");
    w.service.release("set_project");
    settle(&mut w.rt, |a| {
        a.state.projects.iter().any(|p| p.name == "Orchard Two") && a.state.idle()
    });
    rest(&mut w.rt);
    assert_eq!(value(&mut w, "psettings:name"), "Orchard Three");
}

#[test]
fn a_workplace_to_switch_on_needs_its_confirmation_before_it_is_saved() {
    let mut w = made_up();
    open_project(&mut w, "p2");
    on(&mut w, Screen::ProjectSettings);
    let option = option_with(&mut w, "psettings:workplace", "field-notes");
    choose(&mut w, "psettings:workplace", &option);
    assert!(says_part(&mut w, "field-notes needs: "));
    assert!(has_key(&mut w.rt, "psettings-confirm"));
    assert!(disabled(&mut w, "psettings-save"), "not before it is read");
    assert!(says(
        &mut w,
        "A project has a workplace or a connector of its own, not both."
    ));
    press(&mut w, "psettings-confirm");
    assert!(!disabled(&mut w, "psettings-save"));
    press(&mut w, "psettings-save");
    settle(&mut w.rt, |a| {
        a.state
            .projects
            .iter()
            .any(|p| p.workplace.as_deref() == Some("field-notes"))
    });
    let sent = got(&w, "set_project");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["project"]["workplace"], "field-notes");
    assert!(
        sent[0]["project"].get("connector").is_none(),
        "a project has a workplace or a connector, not both"
    );
}

#[test]
fn deleting_asks_first_and_cancel_asks_nothing_of_the_service() {
    let mut w = page_of("p1", Screen::ProjectSettings);
    press(&mut w, "psettings-delete");
    assert!(says(&mut w, "Delete Orchard? Its folder stays."));
    assert!(says_part(
        &mut w,
        "Also delete its 3 bots (Maple, Quill, Bram)"
    ));
    press(&mut w, "psettings-delete-cancel");
    assert!(!has_key(&mut w.rt, "psettings-delete-go"));
    assert!(has_key(&mut w.rt, "psettings-delete"));
    assert!(got(&w, "delete_project").is_empty());
}

#[test]
fn a_deleting_goes_on_when_the_person_goes_to_another_project() {
    let mut w = page_of("p1", Screen::ProjectSettings);
    press(&mut w, "psettings-delete");
    press(&mut w, "psettings-delete-bots");
    w.service.hold("delete_bot");
    press(&mut w, "psettings-delete-go");
    w.service.wait_request(|r| r["type"] == "delete_bot");
    w.rt.update(|app, _| app.open_project("p2"));
    w.service.release("delete_bot");
    settle(&mut w.rt, |a| {
        a.state.projects.iter().all(|p| p.id != "p1") && a.state.idle()
    });
    assert_eq!(got(&w, "delete_project"), vec![json!({"projectId": "p1"})]);
    let app = w.rt.state();
    assert_eq!(app.project.as_deref(), Some("p2"), "and stays there");
    assert_eq!(app.screen, Screen::ProjectSettings);
}

#[test]
fn deleting_a_project_leaves_its_bots_and_goes_to_the_projects_page() {
    let mut w = page_of("p1", Screen::ProjectSettings);
    press(&mut w, "psettings-delete");
    press(&mut w, "psettings-delete-go");
    settle(&mut w.rt, |a| a.screen == Screen::Projects);
    assert_eq!(got(&w, "delete_project"), vec![json!({"projectId": "p1"})]);
    assert!(got(&w, "delete_bot").is_empty());
    settle(&mut w.rt, |a| a.state.projects.len() == 1);
    assert!(!has_key(&mut w.rt, "project-row-p1"));
    assert!(
        w.rt.state().state.bots.iter().any(|b| b.id == "b1"),
        "Maple stays"
    );
}
