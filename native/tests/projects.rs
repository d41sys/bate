//! Projects, the project dialog and a project's Bots and Settings, through the window on the
//! made-up service: what each shows, in the page's words, and every change it makes: the request
//! the service gets (command and fields) and what the window then shows (the refusal, the new
//! state, the page it goes to).

#![cfg(feature = "gui")]

mod projects_world;
mod support;

use native::app::Screen;
use native::fixture::Data;
use native::window::{rest, settle};
use projects_world::*;
use serde_json::json;
use support::*;

fn projects_page() -> World {
    let mut w = made_up();
    on(&mut w, Screen::Projects);
    w
}

/// The dialog of a new project, over the Projects page.
fn new_project() -> World {
    let mut w = made_up();
    press(&mut w, "new");
    press(&mut w, "new-menu:1");
    assert_eq!(w.rt.state().screen, Screen::Projects);
    assert!(has_key(&mut w.rt, "project-dialog"), "the dialog is open");
    w
}

// ---- Projects ---------------------------------------------------------------------------------

#[test]
fn the_projects_page_lists_each_project_with_its_folder_and_its_bots() {
    let mut w = projects_page();
    assert!(says(&mut w, "New project…"));
    for words in [
        "Orchard",
        "orchard",
        "Bots: Maple, Quill, Bram",
        "Harbor",
        "harbor",
        "Bots: Moss",
    ] {
        assert!(says(&mut w, words), "the page says `{words}`");
    }
    assert!(has_key(&mut w.rt, "project-row-p1"));
    assert!(has_key(&mut w.rt, "project-row-p2"));
    assert_eq!(node(&mut w, "project-open-p1")["label"], "Open Orchard");
}

#[test]
fn with_no_project_the_page_says_so() {
    let mut data = Data::sample();
    data.projects.clear();
    let mut w = start(data);
    on(&mut w, Screen::Projects);
    assert!(says(&mut w, "No projects yet."));
    assert!(!has_key(&mut w.rt, "project-row-p1"));
}

#[test]
fn a_project_with_no_bot_says_none() {
    let mut data = Data::sample();
    data.projects[1]["bots"] = json!([]);
    let mut w = start(data);
    on(&mut w, Screen::Projects);
    assert!(says(&mut w, "Bots: none"));
}

#[test]
fn open_on_a_project_opens_its_room() {
    let mut w = projects_page();
    press(&mut w, "project-open-p2");
    settle(&mut w.rt, |a| {
        a.screen == Screen::Room && a.project.as_deref() == Some("p2")
    });
    assert_eq!(got(&w, "list_room"), vec![json!({"projectId": "p2"})]);
}

// ---- The dialog -------------------------------------------------------------------------------

#[test]
fn new_project_opens_the_dialog_over_the_projects_page_and_cancel_shuts_it() {
    let mut w = new_project();
    for words in [
        "New project",
        "Folder",
        "Name",
        "Find a bot",
        "Bots in it: 0 of 20",
        "New bot in this project",
        "Or from a role file",
        "Or a ready-made role",
        "Add a Lead",
        "Choose folder…",
        "Make project",
        "Cancel",
    ] {
        assert!(says(&mut w, words), "the dialog says `{words}`");
    }
    assert!(disabled(&mut w, "project-dialog-go"), "no name: no project");
    press(&mut w, "project-dialog-cancel");
    assert!(!has_key(&mut w.rt, "project-dialog"));
    assert!(got(&w, "set_project").is_empty());
}

#[test]
fn the_scrim_and_escape_shut_the_dialog() {
    let mut w = new_project();
    // A real press on the dim, far from the card.
    w.rt.press_at(4.0, 4.0);
    rest(&mut w.rt);
    assert!(!has_key(&mut w.rt, "project-dialog"));
    let mut w = new_project();
    assert!(key(&mut w, "Escape"));
    assert!(!has_key(&mut w.rt, "project-dialog"));
}

#[test]
fn a_project_is_made_from_its_folder_name_and_bots_and_then_opened() {
    let mut w = new_project();
    type_into(&mut w, "projects:dialog:folder", "/work/pears");
    assert_eq!(
        value(&mut w, "projects:dialog:name"),
        "pears",
        "the name follows the folder until one is typed"
    );
    replace(&mut w, "projects:dialog:name", "pears2");
    assert_eq!(value(&mut w, "projects:dialog:name"), "pears2");
    press(&mut w, "dialog-bot-b5");
    assert!(checked(&mut w, "dialog-bot-b5"));
    assert!(says(&mut w, "Bots in it: 1 of 20"));
    press(&mut w, "project-dialog-go");
    settle(&mut w.rt, |a| {
        a.screen == Screen::Room && a.project().is_some_and(|p| p.id == "p3")
    });
    assert_eq!(
        got(&w, "set_project"),
        vec![
            json!({"project": {"name": "pears2", "folder": "/work/pears", "bots": ["b5"], "hosts": []}})
        ]
    );
    native::window::rest(&mut w.rt);
    assert!(!has_key(&mut w.rt, "project-dialog"), "the dialog shut");
    assert_eq!(
        w.rt.state().project().map(|p| p.name.as_str()),
        Some("pears2")
    );
}

#[test]
fn a_ticked_bot_is_unticked_by_a_second_press_and_is_not_sent() {
    let mut w = new_project();
    type_into(&mut w, "projects:dialog:name", "Quince");
    press(&mut w, "dialog-bot-b5");
    press(&mut w, "dialog-bot-b6");
    press(&mut w, "dialog-bot-b5");
    assert!(!checked(&mut w, "dialog-bot-b5"));
    press(&mut w, "project-dialog-go");
    settle(&mut w.rt, |a| a.screen == Screen::Room);
    let sent = got(&w, "set_project");
    assert_eq!(sent[0]["project"]["bots"], json!(["b6"]));
    assert_eq!(sent[0]["project"]["folder"], "");
}

#[test]
fn a_bot_of_another_project_cannot_be_ticked_and_says_where_it_is() {
    let mut w = new_project();
    assert!(disabled(&mut w, "dialog-bot-b4"));
    assert!(says(&mut w, "In Harbor: a bot is in one project"));
    assert!(!w.rt.press_key("dialog-bot-b4") || !checked(&mut w, "dialog-bot-b4"));
    assert!(!checked(&mut w, "dialog-bot-b4"));
}

#[test]
fn the_list_of_bots_finds_by_name() {
    let mut w = new_project();
    type_into(&mut w, "projects:dialog:query", "qu");
    assert!(has_key(&mut w.rt, "dialog-bot-b2"));
    assert!(!has_key(&mut w.rt, "dialog-bot-b1"));
    type_into(&mut w, "projects:dialog:query", "zzz");
    assert!(says(&mut w, "No bot has that name."));
}

#[test]
fn a_folder_picked_in_the_panel_fills_the_field_and_names_the_project() {
    let mut w = new_project();
    pick(
        &mut w,
        "dialog-choose-folder",
        "projects-folder",
        true,
        "/work/plums",
    );
    assert_eq!(value(&mut w, "projects:dialog:folder"), "/work/plums");
    assert_eq!(value(&mut w, "projects:dialog:name"), "plums");
    assert!(!disabled(&mut w, "project-dialog-go"));
}

#[test]
fn new_bots_are_made_from_a_name_a_role_file_and_the_ready_made_lead_in_order() {
    let mut w = new_project();
    type_into(&mut w, "projects:dialog:name", "Quince");
    type_into(&mut w, "projects:dialog:botname", "Hazel");
    press(&mut w, "dialog-add-name");
    assert!(says(&mut w, "Hazel"));
    assert!(says(&mut w, "Bots in it: 1 of 20"));
    pick(
        &mut w,
        "dialog-choose-role",
        "projects-role",
        false,
        "/roles/scout.md",
    );
    settle(&mut w.rt, |a| a.state.idle());
    native::window::rest(&mut w.rt);
    assert_eq!(
        got(&w, "read_roles"),
        vec![json!({"paths": ["/roles/scout.md"]})]
    );
    press(&mut w, "dialog-add-lead");
    settle(&mut w.rt, |a| a.state.idle());
    native::window::rest(&mut w.rt);
    assert_eq!(got(&w, "read_roles")[1], json!({"shipped": ["lead"]}));
    assert!(says(&mut w, "Bots in it: 3 of 20"));
    assert!(says(&mut w, "Scout"));
    assert!(says(&mut w, "Lead"));
    assert!(disabled(&mut w, "dialog-add-lead"), "one Lead at a time");
    assert!(has_key(&mut w.rt, "dialog-raise"));
    assert!(says_part(&mut w, "Let them do without asking: Lead: run."));
    press(&mut w, "dialog-raise");
    press(&mut w, "project-dialog-go");
    settle(&mut w.rt, |a| {
        a.screen == Screen::Room && a.project.as_deref() == Some("p3")
    });
    assert_eq!(
        order(&w, &["set_project", "create_bot", "add_roles"]),
        ["set_project", "create_bot", "set_project", "add_roles"]
    );
    assert_eq!(got(&w, "create_bot"), vec![json!({"name": "Hazel"})]);
    let projects = got(&w, "set_project");
    assert_eq!(projects[0]["project"]["bots"], json!([]));
    assert_eq!(projects[1]["project"]["id"], "p3");
    assert_eq!(projects[1]["project"]["bots"], json!(["b7"]));
    assert_eq!(
        got(&w, "add_roles"),
        vec![
            json!({"projectId": "p3", "paths": ["/roles/scout.md"], "shipped": ["lead"], "raise": true})
        ]
    );
}

#[test]
fn a_new_bot_that_is_not_wanted_any_more_is_not_made() {
    let mut w = new_project();
    type_into(&mut w, "projects:dialog:name", "Quince");
    type_into(&mut w, "projects:dialog:botname", "Hazel");
    press(&mut w, "dialog-add-name");
    press(&mut w, "dialog-fresh-remove-0");
    assert!(!has_key(&mut w.rt, "dialog-fresh-0"));
    press(&mut w, "project-dialog-go");
    settle(&mut w.rt, |a| a.screen == Screen::Room);
    assert!(got(&w, "create_bot").is_empty());
}

#[test]
fn a_role_file_the_service_cannot_read_says_why_by_the_field() {
    let mut w = new_project();
    w.service
        .refuse("read_roles", "invalid_role", "that file is not a role");
    type_into(&mut w, "projects:dialog:rolepath", "/roles/none.md");
    press(&mut w, "dialog-add-role");
    settle(&mut w.rt, |a| a.state.idle());
    native::window::rest(&mut w.rt);
    assert!(says_part(&mut w, "that file is not a role"));
    assert!(!has_key(&mut w.rt, "dialog-fresh-0"));
}

#[test]
fn a_refused_project_says_why_and_a_second_try_makes_it_once() {
    let mut w = new_project();
    w.service
        .refuse("set_project", "invalid_project", "that folder is not there");
    type_into(&mut w, "projects:dialog:name", "Quince");
    press(&mut w, "project-dialog-go");
    settle(&mut w.rt, |a| a.state.idle());
    native::window::rest(&mut w.rt);
    assert!(says_part(&mut w, "that folder is not there"));
    assert!(has_key(&mut w.rt, "project-dialog"), "the dialog stays");
    assert_eq!(w.rt.state().screen, Screen::Projects);
    native::projects_made_up::install(&w.service);
    press(&mut w, "project-dialog-go");
    settle(&mut w.rt, |a| {
        a.screen == Screen::Room && a.state.projects.len() == 3
    });
    assert_eq!(
        got(&w, "set_project").len(),
        2,
        "the refused one and the one that made it"
    );
}

#[test]
fn the_dialog_stops_at_twenty_bots() {
    let mut w = new_project();
    type_into(&mut w, "projects:dialog:name", "Many");
    for i in 0..20 {
        type_into(&mut w, "projects:dialog:botname", &format!("Bot {i}"));
        press(&mut w, "dialog-add-name");
    }
    assert!(says(&mut w, "Bots in it: 20 of 20"));
    assert!(disabled(&mut w, "dialog-add-lead"));
    assert!(disabled(&mut w, "dialog-bot-b5"), "no more can be ticked");
}

// ---- A project's Bots -------------------------------------------------------------------------

#[test]
fn the_bots_page_lists_who_is_in_the_project_and_its_edit_opens_the_dialog() {
    let mut w = page_of("p1", Screen::ProjectBots);
    for words in ["Maple", "Quill", "Bram"] {
        assert!(says(&mut w, words), "the page says `{words}`");
    }
    for id in ["b1", "b2", "b3"] {
        assert!(has_key(&mut w.rt, &format!("pbots-row-{id}")));
    }
    press(&mut w, "pbots-edit");
    assert!(has_key(&mut w.rt, "project-dialog"));
    assert!(says(&mut w, "Bots in it: 3 of 20"));
    assert!(checked(&mut w, "dialog-bot-b1"));
    assert!(!checked(&mut w, "dialog-bot-b5"));
}

#[test]
fn bots_are_added_to_and_removed_from_the_project_from_the_dialog() {
    let mut w = page_of("p1", Screen::ProjectBots);
    press(&mut w, "pbots-edit");
    press(&mut w, "dialog-bot-b3");
    press(&mut w, "dialog-bot-b5");
    press(&mut w, "project-dialog-go");
    settle(&mut w.rt, |a| {
        a.state
            .projects
            .iter()
            .any(|p| p.id == "p1" && p.bots == ["b1", "b2", "b5"])
    });
    quiet(&mut w);
    assert_eq!(
        got(&w, "set_project"),
        vec![
            json!({"project": {"id": "p1", "name": "Orchard", "folder": "orchard",
            "bots": ["b1", "b2", "b5"], "workplace": "field-notes"}})
        ]
    );
    assert!(!has_key(&mut w.rt, "project-dialog"));
    assert_eq!(w.rt.state().screen, Screen::ProjectBots);
    assert!(has_key(&mut w.rt, "pbots-row-b5"));
    assert!(!has_key(&mut w.rt, "pbots-row-b3"));
}

#[test]
fn a_project_with_no_bots_says_so_on_its_bots_page() {
    let mut data = Data::sample();
    data.projects[1]["bots"] = json!([]);
    let mut w = start(data);
    open_project(&mut w, "p2");
    on(&mut w, Screen::ProjectBots);
    assert!(has_key(&mut w.rt, "pbots-empty"));
}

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
fn the_settings_page_has_its_groups_in_the_pages_order_with_the_projects_values() {
    let mut w = page_of("p1", Screen::ProjectSettings);
    let tree = w.rt.tree();
    let y = |id: &str| {
        let n = find(&tree, &|n| n["key"] == format!("group-{id}"))
            .unwrap_or_else(|| panic!("no group {id}"));
        bounds_of(n).y
    };
    let order = ["project", "network", "workplace", "connector", "delete"];
    for pair in order.windows(2) {
        assert!(y(pair[0]) < y(pair[1]), "{} is above {}", pair[0], pair[1]);
    }
    assert_eq!(value(&mut w, "psettings:name"), "Orchard");
    assert_eq!(value(&mut w, "psettings:folder"), "orchard");
    for words in [
        "Lead, who gets a room message with no @name",
        "Instructions for all its bots, after their own",
        "Hosts its bots with a network limit may also reach",
        "Delete this project",
        "Save",
    ] {
        assert!(says(&mut w, words), "the page says `{words}`");
    }
    assert_eq!(
        got(&w, "list_workplaces").len(),
        1,
        "the workplaces are read once"
    );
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
fn a_folder_picked_in_the_panel_goes_into_the_field() {
    let mut w = page_of("p1", Screen::ProjectSettings);
    pick(
        &mut w,
        "psettings-choose-folder",
        "projects-settings-folder",
        true,
        "/work/orchard-two",
    );
    assert_eq!(value(&mut w, "psettings:folder"), "/work/orchard-two");
    press(&mut w, "psettings-save");
    settle(&mut w.rt, |a| {
        a.state
            .projects
            .iter()
            .any(|p| p.folder == "/work/orchard-two")
    });
    assert_eq!(
        got(&w, "set_project")[0]["project"]["folder"],
        "/work/orchard-two"
    );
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
fn a_workplace_that_cannot_be_switched_on_now_is_listed_dimmed_and_cannot_be_chosen() {
    let mut w = made_up();
    open_project(&mut w, "p2");
    on(&mut w, Screen::ProjectSettings);
    let option = option_with(&mut w, "psettings:workplace", "tide-tables");
    assert!(option.ends_with("(cannot be switched on now)"), "{option}");
    press(&mut w, "psettings:workplace");
    let names = options_of(&mut w.rt, "psettings:workplace");
    let at = names.iter().position(|o| *o == option).expect("listed");
    let off = format!("psettings:workplace:list:{at}");
    // `<option disabled>`: it takes no press and no focus, and the arrows go past it.
    assert!(disabled(&mut w, &off), "the option is disabled");
    assert!(!w.rt.press_key(&off), "a press on it does nothing");
    assert!(!w.rt.focus(&off), "and it takes no focus");
    assert!(
        has_key(&mut w.rt, &format!("psettings:workplace:list:{at}")),
        "the list is still open"
    );
    assert!(!has_key(&mut w.rt, "psettings-confirm"));
    assert!(!says_part(&mut w, "tide-tables needs: "));
    // The ones that can be chosen are not disabled.
    let first = "psettings:workplace:list:0";
    assert!(!disabled(&mut w, first));
    assert!(w.rt.focus(first));
    for _ in 0..names.len() {
        assert!(w.rt.key_down(&weft::KeyEvent::new("ArrowDown")));
        native::window::rest(&mut w.rt);
        let at = w.rt.focused().map(|k| k.as_str().to_owned());
        assert_ne!(at.as_deref(), Some(off.as_str()), "the arrows go past it");
    }
}

#[test]
fn a_workplace_that_cannot_be_switched_on_now_can_be_chosen_when_it_is_the_projects_own() {
    let mut data = Data::sample();
    for p in data.projects.iter_mut().filter(|p| p["id"] == "p2") {
        p["workplace"] = json!("tide-tables");
    }
    let mut w = start(data);
    open_project(&mut w, "p2");
    on(&mut w, Screen::ProjectSettings);
    press(&mut w, "psettings:workplace");
    let names = options_of(&mut w.rt, "psettings:workplace");
    let at = names
        .iter()
        .position(|o| o.starts_with("tide-tables"))
        .expect("listed");
    assert!(!disabled(&mut w, &format!("psettings:workplace:list:{at}")));
}

#[test]
fn a_refused_save_says_why_by_the_button_and_leaves_the_form() {
    let mut w = page_of("p1", Screen::ProjectSettings);
    w.service
        .refuse("set_project", "invalid_project", "that folder is not there");
    replace(&mut w, "psettings:name", "Orchard Two");
    press(&mut w, "psettings-save");
    settle(&mut w.rt, |a| a.state.idle());
    native::window::rest(&mut w.rt);
    assert!(says_part(&mut w, "that folder is not there"));
    assert_eq!(value(&mut w, "psettings:name"), "Orchard Two");
    assert_eq!(
        w.rt.state().project().map(|p| p.name.as_str()),
        Some("Orchard")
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

#[test]
fn deleting_a_project_with_its_bots_deletes_the_bots_first() {
    let mut w = page_of("p1", Screen::ProjectSettings);
    press(&mut w, "psettings-delete");
    press(&mut w, "psettings-delete-bots");
    assert!(checked(&mut w, "psettings-delete-bots"));
    press(&mut w, "psettings-delete-go");
    settle(&mut w.rt, |a| a.screen == Screen::Projects);
    assert_eq!(
        got(&w, "delete_bot"),
        vec![
            json!({"bot": "b1"}),
            json!({"bot": "b2"}),
            json!({"bot": "b3"})
        ]
    );
    assert_eq!(
        order(&w, &["delete_bot", "delete_project"]),
        ["delete_bot", "delete_bot", "delete_bot", "delete_project"]
    );
    settle(&mut w.rt, |a| {
        a.state.projects.len() == 1 && a.state.bots.len() == 3
    });
}

#[test]
fn a_bot_that_cannot_be_deleted_stops_the_delete_and_says_why() {
    let mut w = page_of("p1", Screen::ProjectSettings);
    w.service.refuse("delete_bot", "busy", "Quill is working");
    press(&mut w, "psettings-delete");
    press(&mut w, "psettings-delete-bots");
    press(&mut w, "psettings-delete-go");
    settle(&mut w.rt, |a| a.state.idle());
    native::window::rest(&mut w.rt);
    assert!(says_part(&mut w, "Quill is working"));
    assert!(got(&w, "delete_project").is_empty());
    assert_eq!(w.rt.state().screen, Screen::ProjectSettings);
}

#[test]
fn the_dialog_of_a_project_is_the_kit_dialog() {
    let mut w = new_project();
    assert!(has_key(&mut w.rt, "project-dialog:scrim"));
    assert!(has_key(&mut w.rt, "project-dialog:title"));
}
