//! Add-ons: Connectors, Skills and Workplaces, the catalog of each and the sheet every install
//! and removal goes through. Each test drives the window by presses and typing, against the
//! made-up service, and asserts what the service was asked and what the window then shows.

#![cfg(feature = "gui")]

mod support;

use native::sheet;
use native::window::settle;
use serde_json::json;
use support::*;

/// Waits for every request to be answered, then takes the rows in.
fn quiet(w: &mut World) {
    settle(&mut w.rt, |a| a.state.idle());
    w.rt.finish_rows();
}

/// The button asks for a panel under `tag` (folders or files), which the person answers with
/// `path`.
fn choose_in_panel(w: &mut World, button: &str, tag: &str, folders: bool, path: &str) {
    press(w, button);
    let panels = w.rt.pending_panels();
    assert_eq!(panels.len(), 1, "one panel is asked for");
    assert_eq!(panels[0].tag, tag);
    let weft::PanelOptions::Open(options) = &panels[0].options else {
        panic!("a file or a folder is picked in an open panel");
    };
    assert_eq!(options.directories, folders);
    assert!(!options.multiple, "one file or folder");
    assert!(options.extensions.is_empty());
    assert!(w.rt.answer_panel(vec![path.into()]));
}

/// The window on one page of Add-ons, its lists in.
fn on_page(page: &str) -> World {
    let mut w = world();
    press(&mut w, "addons");
    if page != "Connectors" {
        go_addons_page(&mut w, page);
    }
    quiet(&mut w);
    w
}

fn sheet_is_open(w: &mut World) -> bool {
    // A sheet that was closed stays in the tree while it leaves.
    native::window::rest(&mut w.rt);
    has_key(&mut w.rt, "sheet-panel")
}

/// The sheet's action is pressed and its steps are waited for.
fn confirm(w: &mut World) {
    press(w, "sheet-go");
    settle(&mut w.rt, |a| !sheet::busy(a));
    quiet(w);
}

fn count(w: &mut World, command: &str) -> usize {
    requests_of(&w.service, command).len()
}

// ---- the page and its tabs --------------------------------------------------------------

// ---- Connectors -------------------------------------------------------------------------

#[test]
fn read_only_tools_are_confirmed_and_a_tool_is_blocked_or_let_back() {
    let mut w = on_page("Connectors");
    press(&mut w, "addons:connectors:open:docs/summary");
    press(&mut w, "connector-docs-b1-confirm");
    let r = sent(&w, |r| r["type"] == "confirm_read_tools");
    assert_eq!(r["bot"], "b1");
    assert_eq!(r["tools"], json!(["docs__read_page"]));
    quiet(&mut w);
    press(&mut w, "addons:connectors:open:docs:b1:tools/summary");
    assert!(shows(&mut w.rt, "4 tools, 2 marked read-only, 1 blocked"));
    press(&mut w, "connector-docs-b1-block-docs__create_page");
    let r = sent(&w, |r| r["type"] == "block_tool");
    assert_eq!(r["tool"], "docs__create_page");
    assert_eq!(r["blocked"], true);
    quiet(&mut w);
    press(&mut w, "connector-docs-b1-block-docs__delete_page");
    let r = w
        .service
        .wait_request(|r| r["type"] == "block_tool" && r["blocked"] == false);
    assert_eq!(r["tool"], "docs__delete_page");
}

#[test]
fn connectors_of_one_name_and_address_that_differ_have_a_row_each() {
    let mut w = world();
    w.service.change(|d| {
        for (bot, team) in [("b4", "north"), ("b6", "south")] {
            let one = json!({"name": "wiki", "enabled": true, "transport": {"type": "http",
                "url": "https://wiki.example.net/mcp", "headers": {"X-Team": team}}});
            d.addons.connectors.insert(bot.into(), vec![one]);
        }
    });
    press(&mut w, "addons");
    quiet(&mut w);
    assert!(has_key(&mut w.rt, "connector-wiki@b4"));
    assert!(has_key(&mut w.rt, "connector-wiki@b6"));
}

// ---- Skills -----------------------------------------------------------------------------

#[test]
fn what_to_look_at_in_a_skill_is_shown_before_it_is_installed() {
    for (folder, warned) in [("/tmp/storm-watch", true), ("/tmp/greenhouse", false)] {
        let mut w = on_page("Skills");
        choose_in_panel(&mut w, "skills-choose", "skills-folder", true, folder);
        quiet(&mut w);
        assert!(sheet_is_open(&mut w));
        assert_eq!(has_key(&mut w.rt, "skill-warnings"), warned, "{folder}");
        assert_eq!(
            shows(&mut w.rt, "words that are not shown"),
            warned,
            "{folder}"
        );
        assert_eq!(count(&mut w, "install_skill"), 0);
    }
}

#[test]
fn two_skills_of_one_name_found_on_this_mac_are_each_looked_at() {
    let mut w = world();
    w.service.change(|d| {
        d.addons.discovered = ["/made-up/one/pruning", "/made-up/two/pruning"]
            .iter()
            .map(|path| json!({"name": "pruning", "description": "Prunes.", "path": path}))
            .collect();
    });
    press(&mut w, "addons");
    go_addons_page(&mut w, "Skills");
    quiet(&mut w);
    press(&mut w, "install-discovered-/made-up/two/pruning");
    let asked = sent(&w, |r| r["type"] == "preview_skill");
    assert_eq!(asked["path"], "/made-up/two/pruning");
    assert!(has_key(&mut w.rt, "discovered-skill-/made-up/one/pruning"));
}

#[test]
fn a_recording_starts_for_the_one_bot_that_was_chosen() {
    let mut w = on_page("Skills");
    press(&mut w, "skills-record");
    assert!(!has_key(&mut w.rt, "sheet-who-b1"));
    choose(&mut w, "skills:record:bot", "Quill");
    assert_eq!(chosen(&mut w.rt, "skills:record:bot"), "Quill");
    confirm(&mut w);
    let asked = requests_of(&w.service, "start_recording");
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0]["bot"], "b2");
}

#[test]
fn a_skill_of_the_catalog_is_installed_by_the_archive_that_was_shown() {
    let mut w = on_page("Skills");
    assert!(has_key(&mut w.rt, "catalog-skills-frost-watch"));
    press(&mut w, "catalog-skills-frost-watch");
    let r = sent(&w, |r| r["type"] == "preview_skill_catalog");
    assert_eq!(r["name"], "frost-watch");
    quiet(&mut w);
    assert!(shows(&mut w.rt, "Install frost-watch"));
    assert!(shows(
        &mut w.rt,
        "Each entry pins the exact archive by its hash, but is not a recommendation"
    ));
    press(&mut w, "sheet-who-b2");
    confirm(&mut w);
    let i = requests_of(&w.service, "install_skill_catalog").remove(0);
    assert_eq!(i["bot"], "b2");
    assert_eq!(i["name"], "frost-watch");
    assert_eq!(i["sha256"].as_str().map(str::len), Some(64));
    // The service now lists it for that bot.
    assert!(shows(&mut w.rt, "frost-watch"));
}

#[test]
fn a_skill_from_a_link_is_chosen_read_and_installed_as_the_one_that_was_shown() {
    let mut w = on_page("Skills");
    press(&mut w, "skills-link");
    type_into(&mut w, "skills:link", "https://github.com/orchard/tools");
    press(&mut w, "sheet-go");
    quiet(&mut w);
    press(&mut w, "skill-link-choice-3");
    quiet(&mut w);
    assert!(sheet_is_open(&mut w));
    // The file the bot reads is open, and what hides in a warning is marked.
    assert!(shows(&mut w.rt, "Never open a valve yourself."));
    assert!(shows(&mut w.rt, "with[U+200B]out asking"));
    assert_eq!(count(&mut w, "install_skill_link"), 0);
    press(&mut w, "sheet-who-b2");
    confirm(&mut w);
    let i = requests_of(&w.service, "install_skill_link").remove(0);
    assert_eq!(i["bot"], "b2");
    assert_eq!(i["repository"], "orchard/tools");
    assert_eq!(i["folder"], "skills/watering-plan");
    assert_eq!(i["commit"].as_str().map(str::len), Some(40));
    assert_eq!(i["sha256"], "c".repeat(64));
    assert!(!sheet_is_open(&mut w));
    assert!(shows(
        &mut w.rt,
        "From github.com/orchard/tools, folder skills/watering-plan, commit 4f1d0c6"
    ));
}

#[test]
fn a_skill_chosen_from_someone_elses_copy_is_not_said_to_be_the_repositorys() {
    for (link, theirs) in [
        ("https://github.com/orchard/tools/tree/4f1d0c6", true),
        ("https://github.com/orchard/tools", false),
    ] {
        let mut w = on_page("Skills");
        press(&mut w, "skills-link");
        type_into(&mut w, "skills:link", link);
        press(&mut w, "sheet-go");
        quiet(&mut w);
        press(&mut w, "skill-link-choice-3");
        quiet(&mut w);
        let warned = shows(&mut w.rt, "It may come from someone else's copy");
        let vouched = shows(&mut w.rt, "Whoever may change orchard/tools");
        assert_eq!((warned, vouched), (theirs, !theirs), "{link}");
    }
}

#[test]
fn a_look_at_a_link_whose_sheet_is_closed_says_nothing_in_another_sheet() {
    let mut w = on_page("Skills");
    w.service.hold("preview_skill_link");
    press(&mut w, "skills-link");
    type_into(&mut w, "skills:link", "https://github.com/orchard/empty");
    press(&mut w, "sheet-go");
    sent(&w, |r| r["type"] == "preview_skill_link");
    press(&mut w, "sheet-cancel");
    assert!(!sheet_is_open(&mut w));
    press(&mut w, "skill-pruning-guide-more");
    press(&mut w, "skill-pruning-guide-menu:1");
    assert!(sheet_is_open(&mut w));
    w.service.release("preview_skill_link");
    quiet(&mut w);
    assert!(!shows(&mut w.rt, "There is no skill in orchard/empty"));
}

// ---- Workplaces -------------------------------------------------------------------------

#[test]
fn the_files_of_a_changed_workplace_are_approved_as_they_are() {
    let mut w = on_page("Workplaces");
    press(&mut w, "workplace-tide-tables-approve");
    let r = sent(&w, |r| r["type"] == "approve_workplace");
    assert_eq!(r["name"], "tide-tables");
    quiet(&mut w);
    assert!(!has_key(&mut w.rt, "workplace-tide-tables-approve"));
    assert!(!shows(
        &mut w.rt,
        "Its files changed since they were approved"
    ));
}

#[test]
fn a_workplace_is_switched_on_in_a_project_after_the_sheet_says_what_it_needs_and_off_at_once() {
    let mut w = on_page("Workplaces");
    press(&mut w, "workplace-tide-tables-approve");
    quiet(&mut w);
    press(&mut w, "addons:workplaces:open:tide-tables/summary");
    // A project with a connector of its own cannot have one.
    assert!(shows(&mut w.rt, "Has a connector of its own"));
    press(&mut w, "workplace-tide-tables-p1");
    assert!(shows(&mut w.rt, "Switch tide-tables on in Orchard"));
    assert!(shows(&mut w.rt, "Nothing beyond its own folder."));
    assert_eq!(
        count(&mut w, "set_project"),
        0,
        "nothing before the person agrees"
    );
    confirm(&mut w);
    let r = requests_of(&w.service, "set_project").remove(0);
    assert_eq!(r["project"]["id"], "p1");
    assert_eq!(r["project"]["workplace"], "tide-tables");
    assert!(!sheet_is_open(&mut w));
    assert!(shows(&mut w.rt, "On in 1 of 2 projects"));
    // Off needs no sheet: the project is sent without it.
    press(&mut w, "workplace-tide-tables-p1");
    let off = w
        .service
        .wait_request(|r| r["type"] == "set_project" && r["project"].get("workplace").is_none());
    assert_eq!(off["project"]["id"], "p1");
    assert!(!sheet_is_open(&mut w));
    quiet(&mut w);
    assert!(shows(&mut w.rt, "On in 0 of 2 projects"));
}

#[test]
fn a_workplace_of_the_catalog_is_installed_with_the_downloads_agreed_to_and_switched_on() {
    let mut w = on_page("Workplaces");
    press(&mut w, "catalog-workplaces-load");
    let r = sent(&w, |r| {
        r["type"] == "list_catalog" && r["kind"] == "workplaces"
    });
    assert_eq!(r["kind"], "workplaces");
    quiet(&mut w);
    assert!(shows(&mut w.rt, "1.3.0"));
    assert!(shows(&mut w.rt, "installed: 1.2.0"));
    assert!(shows(&mut w.rt, "Update to 1.3.0…"));
    assert!(shows(&mut w.rt, "installed: 0.9.0, up to date"));
    assert!(
        !has_key(&mut w.rt, "catalog-workplaces-tide-tables"),
        "up to date: no button"
    );
    press(&mut w, "catalog-workplaces-weather-station");
    let r = sent(&w, |r| r["type"] == "preview_catalog");
    assert_eq!(r["name"], "weather-station");
    quiet(&mut w);
    assert!(shows(&mut w.rt, "Install weather-station 0.4.0"));
    assert!(shows(
        &mut w.rt,
        "Installing weather-station downloads 1 file, 17.2 MiB in all, from downloads.example.net."
    ));
    assert!(shows(&mut w.rt, "Nothing is downloaded until you agree."));
    assert!(shows(&mut w.rt, "Downloads: data (17.2 MiB)"));
    // The service says how far the downloads are while the sheet is open.
    w.service.send(
        json!({"type": "workplace_progress", "name": "weather-station",
        "done": 1_048_576, "total": 2_097_152}),
    );
    settle(&mut w.rt, |a| a.state.pages.progress.is_some());
    w.rt.finish_rows();
    assert!(shows(&mut w.rt, "Downloading 1.0 MiB of 2.0 MiB (50%)"));
    press(&mut w, "sheet-who-p1");
    confirm(&mut w);
    let i = requests_of(&w.service, "install_catalog").remove(0);
    assert_eq!(i["name"], "weather-station");
    assert_eq!(i["download"], true);
    assert_eq!(i["sha256"].as_str().map(str::len), Some(64));
    let set = requests_of(&w.service, "set_project").remove(0);
    assert_eq!(set["project"]["id"], "p1");
    assert_eq!(set["project"]["workplace"], "weather-station");
    assert!(!sheet_is_open(&mut w));
    assert!(
        w.rt.state().state.pages.progress.is_none(),
        "the line is gone with the sheet"
    );
}

#[test]
fn an_update_says_only_what_it_newly_needs_and_switches_nothing() {
    let mut w = on_page("Workplaces");
    press(&mut w, "catalog-workplaces-load");
    quiet(&mut w);
    press(&mut w, "catalog-workplaces-field-notes");
    quiet(&mut w);
    assert!(shows(&mut w.rt, "Update field-notes to 1.3.0"));
    assert!(shows(
        &mut w.rt,
        "Installed now: 1.2.0. What follows is only what it newly needs."
    ));
    assert!(
        !has_key(&mut w.rt, "sheet-who-p1"),
        "no one to switch it on in"
    );
    confirm(&mut w);
    assert_eq!(count(&mut w, "install_catalog"), 1);
    assert_eq!(count(&mut w, "set_project"), 0);
    assert!(!sheet_is_open(&mut w));
    assert!(shows(&mut w.rt, "1.3.0"));
    // The catalog is read again: it now says up to date.
    settle(&mut w.rt, |a| {
        a.state.idle() && a.state.pages.get("addons:catalog:workplaces").is_some()
    });
    w.rt.finish_rows();
    assert!(shows(&mut w.rt, "installed: 1.3.0, up to date"));
}

#[test]
fn a_look_that_comes_late_does_not_take_the_place_of_an_open_sheet() {
    let mut w = on_page("Workplaces");
    w.service.hold("preview_workplace");
    choose_in_panel(
        &mut w,
        "workplaces-choose",
        native::workplaces::FOLDER_PANEL,
        true,
        "/tmp/weather-station",
    );
    sent(&w, |r| r["type"] == "preview_workplace");
    press(&mut w, "workplace-tide-tables-more");
    press(&mut w, "workplace-tide-tables-menu:0");
    assert!(shows(&mut w.rt, "Remove tide-tables"));
    w.service.release("preview_workplace");
    quiet(&mut w);
    assert!(sheet_is_open(&mut w));
    assert!(shows(&mut w.rt, "Remove tide-tables"));
}

#[test]
fn a_workplace_in_a_folder_is_looked_at_then_installed() {
    let mut w = on_page("Workplaces");
    choose_in_panel(
        &mut w,
        "workplaces-choose",
        native::workplaces::FOLDER_PANEL,
        true,
        "/tmp/weather-station",
    );
    let r = sent(&w, |r| r["type"] == "preview_workplace");
    assert_eq!(r["path"], "/tmp/weather-station");
    quiet(&mut w);
    assert!(sheet_is_open(&mut w));
    assert!(shows(
        &mut w.rt,
        "A folder you chose on this Mac. Bate cannot tell who made it."
    ));
    assert!(shows(&mut w.rt, "Program: "));
    confirm(&mut w);
    let i = requests_of(&w.service, "install_workplace").remove(0);
    assert_eq!(i["path"], "/tmp/weather-station");
    assert!(i.get("download").is_some());
    assert!(!sheet_is_open(&mut w));
}

// ---- the sheet --------------------------------------------------------------------------

#[test]
fn a_connector_that_takes_a_key_asks_for_it_alone_and_forgets_it_with_the_sheet() {
    let mut w = on_page("Connectors");
    press(&mut w, "catalog-connectors-github");
    assert!(sheet_is_open(&mut w));
    assert!(has_key(&mut w.rt, "addons:sheet:token"));
    assert!(!has_key(&mut w.rt, "addons:sheet:headers"));
    assert!(shows(&mut w.rt, "sent only to issues.example.net"));
    press(&mut w, "addons:sheet:token:about/link-0");
    assert_eq!(w.rt.opened_urls(), ["https://example.net/token"]);
    press(&mut w, "sheet-who-b1");
    // Nothing goes without the key, nor with one that is more than one word.
    let _ = w.rt.press_key("sheet-go");
    type_into(&mut w, "addons:sheet:token", "two words");
    let _ = w.rt.press_key("sheet-go");
    quiet(&mut w);
    assert!(requests_of(&w.service, "set_connector").is_empty());
    // It is not on the screen, and Cancel forgets it.
    let typed = "pruned-pear";
    type_into(&mut w, "addons:sheet:token", typed);
    assert!(!shows(&mut w.rt, typed));
    press(&mut w, "sheet-cancel");
    assert!(w.rt.state().connectors.token.is_empty());
    press(&mut w, "catalog-connectors-github");
    press(&mut w, "sheet-who-b1");
    type_into(&mut w, "addons:sheet:token", typed);
    confirm(&mut w);
    let set = requests_of(&w.service, "set_connector").remove(0);
    assert_eq!(set["bot"], "b1");
    assert_eq!(
        set["connector"]["transport"]["headers"],
        json!({"Authorization": format!("Bearer {typed}")})
    );
    assert!(!sheet_is_open(&mut w));
    assert!(w.rt.state().connectors.token.is_empty());
}

#[test]
fn connectors_of_claude_are_ticked_and_go_to_the_bots_that_have_none_of_the_name() {
    let mut w = on_page("Connectors");
    press(&mut w, "connectors-claude");
    quiet(&mut w);
    assert!(sheet_is_open(&mut w));
    assert!(shows(
        &mut w.rt,
        "The Keychain keeps ORDERS_REGION, ORDERS_TOKEN."
    ));
    // Nothing goes without a connector, and one that cannot be added cannot be ticked.
    press(&mut w, "sheet-who-b1");
    let _ = w.rt.press_key("sheet-go");
    let _ = w.rt.press_key("sheet-claude-tickets");
    let _ = w.rt.press_key("sheet-go");
    quiet(&mut w);
    assert_eq!(count(&mut w, "add_claude_connector"), 0);
    // `docs` is a name b1 has: it keeps its own and gets the other.
    press(&mut w, "sheet-claude-docs");
    press(&mut w, "sheet-claude-blender");
    assert!(shows(&mut w.rt, "Has docs already, and keeps its own"));
    confirm(&mut w);
    let asked = requests_of(&w.service, "add_claude_connector");
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!(
        (&asked[0]["bot"], &asked[0]["connector"]),
        (&json!("b1"), &json!("c1"))
    );
    assert!(!sheet_is_open(&mut w));
    assert!(has_key(&mut w.rt, "connector-blender"));
    // Opened again it starts with nothing ticked.
    press(&mut w, "connectors-claude");
    quiet(&mut w);
    press(&mut w, "sheet-who-b2");
    let _ = w.rt.press_key("sheet-go");
    quiet(&mut w);
    assert_eq!(count(&mut w, "add_claude_connector"), 1);

    // Two that fail for one bot are said by name, and tried once more each.
    w.service
        .refuse("add_claude_connector", "internal", "the disk is full");
    press(&mut w, "sheet-claude-blender");
    press(&mut w, "sheet-claude-shop-orders");
    confirm(&mut w);
    assert!(shows(&mut w.rt, "blender: the disk is full"));
    assert!(shows(&mut w.rt, "shop-orders: the disk is full"));
    assert_eq!(count(&mut w, "add_claude_connector"), 3);
    confirm(&mut w);
    assert_eq!(count(&mut w, "add_claude_connector"), 5);
}

// ---- Bundles & Recipes ------------------------------------------------------------------

const BUNDLES: &str = "Bundles & Recipes";

#[test]
fn a_sheet_goes_with_the_page_and_with_what_it_is_about() {
    let mut w = on_page(BUNDLES);
    press(&mut w, "bundle-weather-kit-more");
    press(&mut w, "bundle-weather-kit-menu:0");
    assert!(w.rt.state().modal());
    w.rt.update(|app, _| app.go(native::app::Screen::Today));
    assert!(!w.rt.state().modal(), "the page was left");

    let mut w = on_page(BUNDLES);
    press(&mut w, "bundle-weather-kit-more");
    press(&mut w, "bundle-weather-kit-menu:0");
    assert!(w.rt.state().modal());
    // It is removed from another window.
    w.service.answer("list_plugins", json!({"plugins": []}));
    w.service.send(json!({"type": "plugins_changed"}));
    settle(&mut w.rt, |a| !a.modal());
}

#[test]
fn a_bundle_is_removed_after_the_person_saw_which_bots_lose_it() {
    let mut w = on_page(BUNDLES);
    press(&mut w, "bundle-weather-kit-more");
    press(&mut w, "bundle-weather-kit-menu:0");
    assert!(sheet_is_open(&mut w));
    assert!(shows(&mut w.rt, "Weather Kit is used by Maple, Quill."));
    press(&mut w, "sheet-cancel");
    assert_eq!(count(&mut w, "remove_plugin"), 0);
    assert!(has_key(&mut w.rt, "addons-plugin-weather-kit"));

    press(&mut w, "bundle-weather-kit-more");
    press(&mut w, "bundle-weather-kit-menu:0");
    confirm(&mut w);
    let asked = requests_of(&w.service, "remove_plugin");
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0]["plugin"], "weather-kit");
    assert!(!sheet_is_open(&mut w));
    assert!(!has_key(&mut w.rt, "addons-plugin-weather-kit"));
    assert!(has_key(&mut w.rt, "addons-plugin-press-notes"));
}

// ---- the pictures -----------------------------------------------------------------------
