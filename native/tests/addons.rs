//! Add-ons: Connectors, Skills and Workplaces, the catalog of each and the sheet every install
//! and removal goes through. Each test drives the window by presses and typing, against the
//! made-up service, and asserts what the service was asked and what the window then shows.

#![cfg(feature = "gui")]

mod support;

use native::app::Screen;
use native::sheet;
use native::window::settle;
use serde_json::json;
use support::*;
use weft::KeyEvent;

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

fn ticked(w: &mut World) -> Vec<String> {
    w.rt.state()
        .addons
        .sheet
        .as_ref()
        .map(|o| o.ticked.clone())
        .unwrap_or_default()
}

fn count(w: &mut World, command: &str) -> usize {
    requests_of(&w.service, command).len()
}

// ---- the page and its tabs --------------------------------------------------------------

#[test]
fn the_three_pages_are_asked_for_when_shown_and_forgotten_when_left() {
    let mut w = on_page("Connectors");
    assert_eq!(w.rt.state().screen, Screen::Addons);
    assert!(
        count(&mut w, "list_connectors") >= 6,
        "every bot's connectors are asked for"
    );
    assert_eq!(count(&mut w, "list_skills"), 0, "the others wait");
    go_addons_page(&mut w, "Skills");
    quiet(&mut w);
    assert!(count(&mut w, "list_skills") >= 6);
    // Leaving the screen forgets the lists: a change of the service is no longer read.
    w.rt.update(|app, _| app.go(Screen::Chat));
    let before = count(&mut w, "list_skills");
    w.service.send(json!({"type": "skills_changed"}));
    w.rt.update(|app, _| app.go(Screen::Today));
    quiet(&mut w);
    assert_eq!(count(&mut w, "list_skills"), before);
}

#[test]
fn a_page_says_loading_and_then_that_there_is_nothing() {
    let mut w = world();
    w.service.change(|d| {
        d.addons.connectors.clear();
        d.addons.skills.clear();
        d.addons.workplaces.clear();
    });
    press(&mut w, "addons");
    quiet(&mut w);
    assert!(shows(&mut w.rt, "No connectors yet."));
    go_addons_page(&mut w, "Skills");
    quiet(&mut w);
    assert!(shows(
        &mut w.rt,
        "No skills yet. Choose a folder with a SKILL.md in it."
    ));
    go_addons_page(&mut w, "Workplaces");
    quiet(&mut w);
    assert!(shows(
        &mut w.rt,
        "No workplaces installed. Find one in the catalog."
    ));
}

// ---- Connectors -------------------------------------------------------------------------

#[test]
fn connectors_are_one_row_each_with_how_many_bots_have_it_on_and_what_needs_a_look() {
    let mut w = on_page("Connectors");
    for words in [
        "Installed",
        "docs",
        "tracker",
        "https://docs.example.net/mcp",
        "tracker-mcp --stdio",
        "On for 2 of 6 bots",
        "On for 2 of 6 bots",
        "1 to look at",
    ] {
        assert!(shows(&mut w.rt, words), "`{words}` is shown");
    }
    for key in ["connector-docs", "connector-tracker", "connectors-new"] {
        assert!(has_key(&mut w.rt, key), "{key}");
    }
    // The lines of each bot are behind the row until it is opened.
    assert!(!has_key(&mut w.rt, "connector-docs-b1-on"));
    press(&mut w, "addons:connectors:open:docs/summary");
    assert!(has_key(&mut w.rt, "connector-docs-b1-on"));
    assert!(shows(&mut w.rt, "On, but not signed in"));
    assert!(shows(&mut w.rt, "Working, 4 tools"));
}

#[test]
fn a_switch_turns_a_connector_on_or_off_for_one_bot() {
    let mut w = on_page("Connectors");
    press(&mut w, "addons:connectors:open:docs/summary");
    press(&mut w, "connector-docs-b1-on");
    let set = sent(&w, |r| r["type"] == "set_connector");
    assert_eq!(set["bot"], "b1");
    assert_eq!(set["connector"]["name"], "docs");
    assert_eq!(set["connector"]["enabled"], false);
    assert!(
        set["connector"].get("tools").is_none() && set["connector"].get("signedIn").is_none(),
        "what the service says of its own is not sent back: {set}"
    );
    quiet(&mut w);
    let list =
        w.rt.state()
            .state
            .pages
            .get("addons:list:connectors:b1")
            .cloned();
    assert_eq!(list.unwrap()["connectors"][0]["enabled"], false);
}

#[test]
fn a_refused_change_is_shown_by_the_list_and_not_in_the_banner() {
    let mut w = on_page("Connectors");
    w.service
        .refuse("set_connector", "forbidden", "not on this device");
    press(&mut w, "addons:connectors:open:docs/summary");
    press(&mut w, "connector-docs-b1-on");
    settle(&mut w.rt, |a| {
        a.state.pages.saves.error("addons:connectors:act").is_some()
    });
    w.rt.finish_rows();
    assert!(shows(&mut w.rt, "not on this device"));
    assert!(has_key(&mut w.rt, "addons-error"));
    assert_eq!(w.rt.state().state.error, None, "the banner stays empty");
}

#[test]
fn sign_in_opens_the_browser_at_the_address_and_sign_out_leaves() {
    let mut w = on_page("Connectors");
    press(&mut w, "addons:connectors:open:docs/summary");
    press(&mut w, "connector-docs-b2-signin");
    let r = sent(&w, |r| r["type"] == "sign_in_connector");
    assert_eq!(
        (r["bot"].as_str(), r["name"].as_str()),
        (Some("b2"), Some("docs"))
    );
    assert!(w.rt.opened_urls().is_empty(), "not before the service says");
    quiet(&mut w);
    assert_eq!(w.rt.opened_urls(), ["https://docs.example.net/sign-in"]);
    assert!(
        !shows(&mut w.rt, "https://docs.example.net/sign-in"),
        "the page shows no address: the browser has it"
    );
    press(&mut w, "connector-docs-b1-signout");
    let r = sent(&w, |r| r["type"] == "sign_out_connector");
    assert_eq!(
        (r["bot"].as_str(), r["name"].as_str()),
        (Some("b1"), Some("docs"))
    );
    assert_eq!(w.rt.opened_urls().len(), 1, "signing out opens nothing");
}

#[test]
fn a_refused_sign_in_says_why_by_the_button() {
    let mut w = on_page("Connectors");
    w.service
        .refuse("sign_in_connector", "forbidden", "sign in on the Mac");
    press(&mut w, "addons:connectors:open:docs/summary");
    press(&mut w, "connector-docs-b2-signin");
    settle(&mut w.rt, |a| {
        a.state
            .pages
            .saves
            .error("addons:connectors:signin:b2:docs")
            .is_some()
    });
    w.rt.finish_rows();
    assert!(shows(&mut w.rt, "sign in on the Mac"));
}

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
fn a_new_connector_is_made_in_the_sheet_and_goes_to_each_bot_ticked() {
    let mut w = on_page("Connectors");
    press(&mut w, "connectors-new");
    assert!(sheet_is_open(&mut w));
    assert!(shows(&mut w.rt, "New connector"));
    // Nothing to add until it has a name, an address and a bot.
    assert!(!w.rt.press_key("sheet-go"), "the action is off");
    type_into(&mut w, "addons:sheet:name", "weather");
    type_into(
        &mut w,
        "addons:sheet:url",
        "https://weather.example.net/mcp",
    );
    type_into(
        &mut w,
        "addons:sheet:headers",
        "X-Team: orchard\nX-Mode: dry",
    );
    assert!(!w.rt.press_key("sheet-go"), "no bot is ticked");
    press(&mut w, "sheet-who-b4");
    press(&mut w, "sheet-who-b5");
    assert_eq!(ticked(&mut w), vec!["b4".to_owned(), "b5".to_owned()]);
    confirm(&mut w);
    assert!(!sheet_is_open(&mut w), "it closes when every bot has it");
    let sets = requests_of(&w.service, "set_connector");
    assert_eq!(sets.len(), 2);
    assert_eq!(sets[0]["bot"], "b4");
    assert_eq!(sets[0]["connector"]["name"], "weather");
    assert_eq!(
        sets[0]["connector"]["transport"]["url"],
        "https://weather.example.net/mcp"
    );
    assert_eq!(
        sets[0]["connector"]["transport"]["headers"],
        json!({"X-Team": "orchard", "X-Mode": "dry"})
    );
    assert_eq!(sets[1]["bot"], "b5");
    assert!(shows(&mut w.rt, "weather"));
}

#[test]
fn a_program_is_one_argument_on_each_line() {
    let mut w = on_page("Connectors");
    press(&mut w, "connectors-new");
    assert_eq!(chosen(&mut w.rt, "addons:sheet:type"), "over the web");
    assert!(!has_key(&mut w.rt, "addons:sheet:command"));
    press(&mut w, "addons:sheet:type");
    assert_eq!(
        options_of(&mut w.rt, "addons:sheet:type"),
        ["over the web", "by running a program"]
    );
    press(&mut w, "addons:sheet:type:list:1");
    assert_eq!(
        chosen(&mut w.rt, "addons:sheet:type"),
        "by running a program"
    );
    assert!(
        has_key(&mut w.rt, "addons:sheet:command"),
        "a program has its own fields"
    );
    // The arguments are no place for a key, and the sheet says why where they are typed.
    assert!(shows(
        &mut w.rt,
        "Do not type a password or key here: other programs on this Mac can read a \
         program's arguments. Put it under Environment."
    ));
    type_into(&mut w, "addons:sheet:name", "files");
    type_into(&mut w, "addons:sheet:command", "npx");
    type_into(&mut w, "addons:sheet:args", "files-mcp\n--root\nmy folder");
    type_into(&mut w, "addons:sheet:env", "REGION=eu\nMODE=dry");
    press(&mut w, "sheet-who-b6");
    confirm(&mut w);
    let set = requests_of(&w.service, "set_connector").remove(0);
    assert_eq!(set["bot"], "b6");
    assert_eq!(set["connector"]["transport"]["type"], "stdio");
    assert_eq!(set["connector"]["transport"]["command"], "npx");
    assert_eq!(
        set["connector"]["transport"]["args"],
        json!(["files-mcp", "--root", "my folder"])
    );
    assert_eq!(
        set["connector"]["transport"]["env"],
        json!({"REGION": "eu", "MODE": "dry"})
    );
}

#[test]
fn the_list_of_connectors_is_there_at_once_and_filled_in_to_add() {
    let mut w = on_page("Connectors");
    let r = sent(&w, |r| r["type"] == "list_catalog");
    assert_eq!(r["kind"], "connectors");
    assert!(!has_key(&mut w.rt, "catalog-connectors-load"));
    assert!(has_key(&mut w.rt, "catalog-connectors-calendar"));
    assert!(has_key(&mut w.rt, "catalog-connectors-files"));
    // The search narrows the rows.
    type_into(&mut w, "addons:catalog:connectors:query", "zzz");
    assert!(shows(&mut w.rt, "Nothing in the catalog matches."));
    type_into(&mut w, "addons:catalog:connectors:query", "");
    w.rt.update(|app, _| app.forms.set("addons:catalog:connectors:query", "files"));
    w.rt.finish_rows();
    assert!(has_key(&mut w.rt, "catalog-connectors-files"));
    assert!(!has_key(&mut w.rt, "catalog-connectors-calendar"));
    // An entry fills the form in, and names the line the person must still fill in.
    press(&mut w, "catalog-connectors-files");
    assert!(sheet_is_open(&mut w));
    assert!(shows(&mut w.rt, "Fill in before you add it:"));
    assert!(shows(&mut w.rt, "the folder it may read."));
    assert_eq!(w.rt.state().forms.value("addons:sheet:name", ""), "files");
    assert_eq!(w.rt.state().forms.value("addons:sheet:command", ""), "npx");
}

#[test]
fn read_from_is_a_link_that_opens_the_makers_page_in_the_browser() {
    let mut w = on_page("Connectors");
    assert!(shows(&mut w.rt, "Read from "));
    assert!(shows(&mut w.rt, "https://example.net/calendar"));
    assert!(w.rt.opened_urls().is_empty());
    press(&mut w, "read-from-calendar/link-0");
    assert_eq!(w.rt.opened_urls(), ["https://example.net/calendar"]);
    press(&mut w, "read-from-files/link-0");
    assert_eq!(
        w.rt.opened_urls(),
        ["https://example.net/calendar", "https://example.net/files"]
    );
}

#[test]
fn a_program_is_chosen_in_the_panel_for_a_file_and_a_cancelled_panel_changes_nothing() {
    let mut w = on_page("Connectors");
    press(&mut w, "connectors-new");
    assert!(
        !has_key(&mut w.rt, "addons:sheet:choose"),
        "an address is typed, not chosen"
    );
    choose(&mut w, "addons:sheet:type", "by running a program");
    type_into(&mut w, "addons:sheet:command", "npx");
    press(&mut w, "addons:sheet:choose");
    assert!(w.rt.answer_panel(Vec::new()));
    w.rt.finish_rows();
    assert_eq!(w.rt.state().forms.value("addons:sheet:command", ""), "npx");
    choose_in_panel(
        &mut w,
        "addons:sheet:choose",
        native::connectors::PROGRAM_PANEL,
        false,
        "/opt/tools/files-mcp",
    );
    w.rt.finish_rows();
    assert_eq!(
        w.rt.state().forms.value("addons:sheet:command", ""),
        "/opt/tools/files-mcp"
    );
    assert!(shows(&mut w.rt, "Choose file…"));
}

#[test]
fn a_folder_panel_that_is_cancelled_looks_at_nothing() {
    for (page, button) in [
        ("Skills", "skills-choose"),
        ("Workplaces", "workplaces-choose"),
    ] {
        let mut w = on_page(page);
        press(&mut w, button);
        assert!(w.rt.answer_panel(Vec::new()));
        quiet(&mut w);
        assert!(requests_of(&w.service, "preview_skill").is_empty());
        assert!(requests_of(&w.service, "preview_workplace").is_empty());
        assert!(!sheet_is_open(&mut w));
    }
}

#[test]
fn the_catalog_is_refused_with_the_words_of_the_service() {
    let mut w = on_page("Workplaces");
    assert!(
        requests_of(&w.service, "list_catalog")
            .iter()
            .all(|r| r["kind"] != "workplaces"),
        "reading it contacts GitHub: it waits"
    );
    assert!(shows(
        &mut w.rt,
        "A list in Bate's repository on GitHub. Reading it contacts GitHub, so it waits until you ask."
    ));
    w.service
        .refuse("list_catalog", "unavailable", "GitHub did not answer");
    press(&mut w, "catalog-workplaces-load");
    settle(&mut w.rt, |a| a.state.idle());
    w.rt.finish_rows();
    assert!(shows(&mut w.rt, "GitHub did not answer"));
}

#[test]
fn a_connector_is_added_to_more_bots_that_do_not_have_it() {
    let mut w = on_page("Connectors");
    press(&mut w, "connector-docs-more");
    press(&mut w, "connector-docs-menu:0");
    assert!(shows(&mut w.rt, "Add docs to more bots"));
    assert!(shows(
        &mut w.rt,
        "Maple's copy. Bate cannot tell who made it."
    ));
    // The bots that have it are listed with a note, and cannot be ticked.
    assert!(shows(&mut w.rt, "Has it already"));
    assert!(
        !w.rt.press_key("sheet-who-b1"),
        "a bot that has it cannot be ticked"
    );
    assert!(ticked(&mut w).is_empty());
    press(&mut w, "sheet-all");
    assert_eq!(
        ticked(&mut w),
        vec!["b4".to_owned(), "b5".to_owned(), "b6".to_owned()]
    );
    press(&mut w, "sheet-all");
    assert!(ticked(&mut w).is_empty(), "again: none");
    press(&mut w, "sheet-who-b4");
    confirm(&mut w);
    let set = requests_of(&w.service, "set_connector").remove(0);
    assert_eq!(set["bot"], "b4");
    assert_eq!(set["connector"]["name"], "docs");
    assert_eq!(
        set["connector"]["transport"]["url"],
        "https://docs.example.net/mcp"
    );
    assert!(!sheet_is_open(&mut w));
}

#[test]
fn a_connector_is_removed_from_the_bots_ticked_and_the_sheet_keeps_a_refusal() {
    let mut w = on_page("Connectors");
    press(&mut w, "connector-tracker-more");
    press(&mut w, "connector-tracker-menu:1");
    assert!(shows(&mut w.rt, "Remove tracker"));
    assert_eq!(
        ticked(&mut w),
        vec!["b1".to_owned(), "b5".to_owned()],
        "every bot that has it"
    );
    press(&mut w, "sheet-who-b5");
    w.service
        .refuse("delete_connector", "forbidden", "not on this device");
    confirm(&mut w);
    assert!(sheet_is_open(&mut w), "a refusal stays in the sheet");
    assert!(shows(&mut w.rt, "Maple: not on this device"));
    assert_eq!(
        ticked(&mut w),
        vec!["b1".to_owned()],
        "the one that failed is still ticked"
    );
    // Cancel closes it; the service has not been asked to delete anything else.
    press(&mut w, "sheet-cancel");
    assert!(!sheet_is_open(&mut w));
    w.service.answer_with("delete_connector", |_, _| json!({}));
    press(&mut w, "connector-tracker-more");
    press(&mut w, "connector-tracker-menu:1");
    press(&mut w, "sheet-who-b5");
    confirm(&mut w);
    assert!(!sheet_is_open(&mut w));
    let deletes = w
        .service
        .requests()
        .into_iter()
        .filter(|r| r["type"] == "delete_connector" && r["bot"] == "b1" && r["name"] == "tracker")
        .count();
    assert_eq!(deletes, 2);
}

// ---- Skills -----------------------------------------------------------------------------

#[test]
fn skills_are_one_row_each_and_a_switch_tells_a_bot_of_it_or_not() {
    let mut w = on_page("Skills");
    for words in [
        "pruning-guide",
        "harvest-log",
        "jam-recipes",
        "On for 2 of 6 bots",
        "On for none of your bots",
        "By Orchard Society (not checked)",
    ] {
        assert!(shows(&mut w.rt, words), "`{words}` is shown");
    }
    press(&mut w, "addons:skills:open:harvest-log/summary");
    assert!(shows(&mut w.rt, "Off: the bot is not told of it"));
    press(&mut w, "skill-harvest-log-b1-on");
    let r = sent(&w, |r| r["type"] == "set_skill_enabled");
    assert_eq!(r["bot"], "b1");
    assert_eq!(r["name"], "harvest-log");
    assert_eq!(r["enabled"], true);
    quiet(&mut w);
    assert!(!shows(&mut w.rt, "Off: the bot is not told of it"));
}

#[test]
fn a_skill_is_looked_at_in_a_folder_and_installed_for_the_bots_ticked() {
    let mut w = on_page("Skills");
    choose_in_panel(
        &mut w,
        "skills-choose",
        native::skills::FOLDER_PANEL,
        true,
        "/tmp/frost-watch",
    );
    let r = sent(&w, |r| r["type"] == "preview_skill");
    assert_eq!(r["path"], "/tmp/frost-watch");
    quiet(&mut w);
    assert!(sheet_is_open(&mut w));
    assert!(shows(
        &mut w.rt,
        "A folder you chose on this Mac. Bate cannot tell who made it."
    ));
    press(&mut w, "sheet-who-b4");
    press(&mut w, "sheet-who-b6");
    confirm(&mut w);
    let installs = requests_of(&w.service, "install_skill");
    assert_eq!(installs.len(), 2);
    assert_eq!(installs[0]["bot"], "b4");
    assert_eq!(installs[0]["path"], "/tmp/frost-watch");
    assert_eq!(installs[1]["bot"], "b6");
    assert!(!sheet_is_open(&mut w));
}

#[test]
fn a_folder_without_a_skill_is_refused_by_the_page() {
    let mut w = on_page("Skills");
    w.service.refuse(
        "preview_skill",
        "bad_request",
        "there is no SKILL.md in that folder",
    );
    choose_in_panel(
        &mut w,
        "skills-choose",
        native::skills::FOLDER_PANEL,
        true,
        "/tmp/nothing",
    );
    settle(&mut w.rt, |a| a.state.idle());
    w.rt.finish_rows();
    assert!(!sheet_is_open(&mut w));
    assert!(shows(&mut w.rt, "there is no SKILL.md in that folder"));
}

#[test]
fn a_skill_a_bot_has_is_added_to_more_bots() {
    let mut w = on_page("Skills");
    press(&mut w, "skill-pruning-guide-more");
    press(&mut w, "skill-pruning-guide-menu:0");
    let r = sent(&w, |r| r["type"] == "preview_skill");
    assert_eq!(r["fromBot"], "b1");
    assert_eq!(r["name"], "pruning-guide");
    quiet(&mut w);
    assert!(shows(&mut w.rt, "Install pruning-guide"));
    assert!(shows(
        &mut w.rt,
        "Maple's copy. Bate cannot tell who made it."
    ));
    assert!(shows(&mut w.rt, "Has it already: this replaces it"));
    press(&mut w, "sheet-who-b3");
    confirm(&mut w);
    let i = requests_of(&w.service, "install_skill").remove(0);
    assert_eq!(i["bot"], "b3");
    assert_eq!(i["fromBot"], "b1");
    assert_eq!(i["name"], "pruning-guide");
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
fn a_skill_is_removed_from_each_bot_ticked_and_a_failure_keeps_that_bot_ticked() {
    let mut w = on_page("Skills");
    press(&mut w, "skill-pruning-guide-more");
    press(&mut w, "skill-pruning-guide-menu:1");
    assert!(shows(&mut w.rt, "Remove pruning-guide"));
    assert_eq!(ticked(&mut w), vec!["b1".to_owned(), "b2".to_owned()]);
    // The skill is gone from b2 behind the window's back.
    w.service
        .change(|d| d.addons.skills.get_mut("b2").unwrap().clear());
    confirm(&mut w);
    let deletes = requests_of(&w.service, "delete_skill");
    assert_eq!(deletes.len(), 2);
    assert_eq!(deletes[0]["bot"], "b1");
    assert!(sheet_is_open(&mut w), "one failed: the sheet stays");
    assert!(shows(&mut w.rt, "Quill: no such skill"));
    assert_eq!(ticked(&mut w), vec!["b2".to_owned()]);
    press(&mut w, "sheet-cancel");
    assert!(!sheet_is_open(&mut w));
}

#[test]
fn discovered_local_skills_appear_under_on_this_mac_and_open_the_install_sheet() {
    let mut w = world();
    w.service.change(|d| {
        d.addons.discovered.push(json!({
            "name": "local-helper",
            "description": "Found in a local skills folder.",
            "author": "Ada",
            "path": "/Users/demo/.agents/skills/local-helper",
            "from": "~/.agents/skills",
        }));
    });
    press(&mut w, "addons");
    go_addons_page(&mut w, "Skills");
    quiet(&mut w);
    assert!(shows(&mut w.rt, "On this Mac"));
    assert!(shows(&mut w.rt, "local-helper"));
    assert!(shows(&mut w.rt, "~/.agents/skills"));
    press(&mut w, "install-discovered-local-helper");
    let r = sent(&w, |r| r["type"] == "preview_skill");
    assert_eq!(r["path"], "/Users/demo/.agents/skills/local-helper");
    quiet(&mut w);
    assert!(shows(&mut w.rt, "Install local-helper"));
    assert!(shows(&mut w.rt, "A skill folder found on this Mac."));
    press(&mut w, "sheet-who-b1");
    confirm(&mut w);
    let i = requests_of(&w.service, "install_skill").remove(0);
    assert_eq!(i["bot"], "b1");
    assert_eq!(i["path"], "/Users/demo/.agents/skills/local-helper");
}

#[test]
fn record_skill_from_browser_and_review_sheet_saves_skill() {
    let mut w = on_page("Skills");
    assert!(has_key(&mut w.rt, "skills-record"));
    press(&mut w, "skills-record");
    assert!(shows(&mut w.rt, "Teach a bot a task"));
    confirm(&mut w);
    quiet(&mut w);
    let started = requests_of(&w.service, "start_recording").remove(0);
    assert_eq!(started["bot"], "b1");
    assert!(has_key(&mut w.rt, "skills-stop-record"));

    press(&mut w, "skills-stop-record");
    quiet(&mut w);
    assert!(shows(&mut w.rt, "Review recorded skill"));
    assert!(shows(&mut w.rt, "Captured 2 steps."));
    assert!(has_key(&mut w.rt, "skills:review:markdown"));
    confirm(&mut w);
    quiet(&mut w);
    let saved = requests_of(&w.service, "save_recorded_skill").remove(0);
    assert_eq!(saved["bot"], "b1");
    assert!(
        saved["markdown"]
            .as_str()
            .unwrap()
            .contains("name: recorded-workflow")
    );
    assert!(shows(&mut w.rt, "recorded-workflow"));
}

// ---- Workplaces -------------------------------------------------------------------------

#[test]
fn workplaces_say_where_they_are_on_what_they_need_and_what_changed() {
    let mut w = on_page("Workplaces");
    for words in [
        "field-notes",
        "tide-tables",
        "On in 1 of 2 projects",
        "On in 0 of 2 projects",
        "Its files changed since they were approved, so it is off in every project until you approve it.",
    ] {
        assert!(shows(&mut w.rt, words), "`{words}`");
    }
    press(&mut w, "addons:workplaces:open:field-notes/summary");
    for words in [
        "Needs: Folders: notes; Commands: sort",
        "Skills: note-taking",
        "Roles: scribe.md",
        "Has a connector of its own",
    ] {
        assert!(shows(&mut w.rt, words), "`{words}`");
    }
    assert!(has_key(&mut w.rt, "workplace-tide-tables-approve"));
    assert!(!has_key(&mut w.rt, "workplace-field-notes-approve"));
}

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
fn a_workplace_in_use_is_removed_with_force_after_saying_where() {
    let mut w = on_page("Workplaces");
    press(&mut w, "workplace-field-notes-more");
    press(&mut w, "workplace-field-notes-menu:0");
    assert!(shows(&mut w.rt, "Remove field-notes"));
    assert!(shows(
        &mut w.rt,
        "field-notes is on in Orchard. Removing it deletes its folder and switches it off there; what it kept for those projects stays."
    ));
    confirm(&mut w);
    let r = requests_of(&w.service, "remove_workplace").remove(0);
    assert_eq!(r["name"], "field-notes");
    assert_eq!(r["force"], true);
    assert!(!sheet_is_open(&mut w));
    assert!(!has_key(&mut w.rt, "workplace-field-notes"));
    // One no project has on needs no force.
    press(&mut w, "workplace-tide-tables-more");
    press(&mut w, "workplace-tide-tables-menu:0");
    assert!(shows(
        &mut w.rt,
        "Removing tide-tables deletes its folder. What it kept for projects stays."
    ));
    confirm(&mut w);
    let r = requests_of(&w.service, "remove_workplace").remove(1);
    assert_eq!(r["force"], false);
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
fn a_refused_switch_is_shown_by_the_sheet() {
    let mut w = on_page("Workplaces");
    press(&mut w, "workplace-tide-tables-approve");
    quiet(&mut w);
    press(&mut w, "addons:workplaces:open:tide-tables/summary");
    press(&mut w, "workplace-tide-tables-p1");
    w.service
        .refuse("set_project", "forbidden", "not on this device");
    confirm(&mut w);
    assert!(sheet_is_open(&mut w));
    assert!(shows(&mut w.rt, "not on this device"));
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
fn a_failed_project_keeps_the_sheet_ticked_and_the_install_is_not_done_twice() {
    let mut w = on_page("Workplaces");
    press(&mut w, "catalog-workplaces-load");
    quiet(&mut w);
    press(&mut w, "catalog-workplaces-weather-station");
    quiet(&mut w);
    press(&mut w, "sheet-who-p1");
    w.service
        .refuse("set_project", "forbidden", "not on this device");
    confirm(&mut w);
    assert!(sheet_is_open(&mut w));
    assert!(shows(&mut w.rt, "Orchard: not on this device"));
    assert_eq!(ticked(&mut w), vec!["p1".to_owned()]);
    assert_eq!(count(&mut w, "install_catalog"), 1);
    w.service.answer_with("set_project", |d, r| {
        let id = r["project"]["id"].clone();
        if let Some(p) = d.projects.iter_mut().find(|p| p["id"] == id) {
            *p = r["project"].clone();
        }
        json!({})
    });
    confirm(&mut w);
    assert!(!sheet_is_open(&mut w));
    assert_eq!(
        count(&mut w, "install_catalog"),
        1,
        "it was installed already"
    );
    assert_eq!(count(&mut w, "set_project"), 2);
}

#[test]
fn a_catalog_that_changed_is_refused_by_the_sheet() {
    let mut w = on_page("Workplaces");
    press(&mut w, "catalog-workplaces-load");
    quiet(&mut w);
    press(&mut w, "catalog-workplaces-weather-station");
    quiet(&mut w);
    w.service.refuse(
        "install_catalog",
        "bad_request",
        "the catalog lists another archive now",
    );
    confirm(&mut w);
    assert!(sheet_is_open(&mut w));
    assert!(shows(&mut w.rt, "the catalog lists another archive now"));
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

#[test]
fn a_folder_without_a_manifest_is_refused_by_the_page() {
    let mut w = on_page("Workplaces");
    w.service.refuse(
        "preview_workplace",
        "bad_request",
        "there is no workplace.json in that folder",
    );
    choose_in_panel(
        &mut w,
        "workplaces-choose",
        native::workplaces::FOLDER_PANEL,
        true,
        "/tmp/none",
    );
    settle(&mut w.rt, |a| a.state.idle());
    w.rt.finish_rows();
    assert!(!sheet_is_open(&mut w));
    assert!(shows(
        &mut w.rt,
        "there is no workplace.json in that folder"
    ));
}

// ---- the sheet --------------------------------------------------------------------------

#[test]
fn the_sheet_closes_with_cancel_with_the_scrim_and_with_escape() {
    let mut w = on_page("Connectors");
    for closer in ["cancel", "press at the corner", "escape"] {
        press(&mut w, "connectors-new");
        assert!(sheet_is_open(&mut w));
        match closer {
            "cancel" => press(&mut w, "sheet-cancel"),
            // A real press on the scrim, far from the card.
            "press at the corner" => {
                w.rt.press_at(4.0, 4.0);
                w.rt.finish_rows();
            }
            // The sheet is an overlay: the key is its, not the window's.
            _ => {
                assert!(w.rt.key_down(&KeyEvent::new("Escape")));
                w.rt.finish_rows();
            }
        }
        assert!(!sheet_is_open(&mut w), "{closer}");
    }
    assert_eq!(count(&mut w, "set_connector"), 0, "closing changes nothing");
}

#[test]
fn the_actions_of_a_row_are_in_its_menu_which_closes_with_escape_and_with_an_item() {
    let mut w = on_page("Connectors");
    assert!(!has_key(&mut w.rt, "connector-docs-menu"));
    let more = node_of(&mut w.rt, "connector-docs-more").expect("the row's menu button");
    assert_eq!(more["label"], "More actions: docs");
    press(&mut w, "connector-docs-more");
    assert!(has_key(&mut w.rt, "connector-docs-menu"));
    assert_eq!(
        node_of(&mut w.rt, "connector-docs-menu:0").expect("first item")["label"],
        "Add to bots…"
    );
    assert_eq!(
        node_of(&mut w.rt, "connector-docs-menu:1").expect("second item")["label"],
        "Remove…"
    );
    assert!(w.rt.key_down(&KeyEvent::new("Escape")));
    w.rt.finish_rows();
    assert!(
        !has_key(&mut w.rt, "connector-docs-menu"),
        "Escape closes it"
    );
    assert!(!sheet_is_open(&mut w));
    press(&mut w, "connector-docs-more");
    press(&mut w, "connector-docs-menu:1");
    assert!(
        !has_key(&mut w.rt, "connector-docs-menu"),
        "an item closes it"
    );
    assert!(sheet_is_open(&mut w), "and does what it says");
}

#[test]
fn the_sheet_holds_the_whole_window_and_the_focus_is_in_it() {
    let mut w = on_page("Connectors");
    press(&mut w, "connectors-new");
    let scrim = by_key(&mut w.rt, "sheet-panel:scrim");
    close(scrim.w, 1180.0, "the scrim is as wide as the window");
    close(scrim.x, 0.0, "from its edge");
    let focused = w.rt.focused().expect("the focus is in the sheet");
    let panel = by_key(&mut w.rt, "sheet-panel");
    let at = by_key(&mut w.rt, focused.as_str());
    assert!(
        at.x >= panel.x && at.y >= panel.y && at.x + at.w <= panel.x + panel.w + 0.5,
        "{focused:?} is in the card"
    );
    // What is behind it does not hear the pointer: a press on the sidebar only closes the sheet.
    let side = by_key(&mut w.rt, "settings");
    w.rt.press_at(side.x + side.w / 2.0, side.y + side.h / 2.0);
    w.rt.finish_rows();
    assert!(!sheet_is_open(&mut w));
    assert_eq!(w.rt.state().screen, Screen::Addons);
}

#[test]
fn a_press_inside_the_sheet_does_not_close_it() {
    let mut w = on_page("Connectors");
    press(&mut w, "connectors-new");
    let panel = by_key(&mut w.rt, "sheet-panel");
    w.rt.press_at(panel.x + 4.0, panel.y + 4.0);
    w.rt.finish_rows();
    assert!(sheet_is_open(&mut w));
}

#[test]
fn leaving_add_ons_forgets_the_sheet_and_the_catalog() {
    let mut w = on_page("Workplaces");
    press(&mut w, "catalog-workplaces-load");
    quiet(&mut w);
    press(&mut w, "catalog-workplaces-weather-station");
    quiet(&mut w);
    assert!(sheet_is_open(&mut w));
    w.rt.update(|app, _| app.go(Screen::Chat));
    w.rt.update(|app, _| app.go(Screen::Addons));
    quiet(&mut w);
    assert!(!sheet_is_open(&mut w));
    go_addons_page(&mut w, "Workplaces");
    quiet(&mut w);
    assert!(!has_key(&mut w.rt, "catalog-workplaces-weather-station"));
}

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

// ---- Bundles & Recipes ------------------------------------------------------------------

const BUNDLES: &str = "Bundles & Recipes";

#[test]
fn a_bundle_is_switched_off_and_on_and_says_who_goes_without_it() {
    let mut w = on_page(BUNDLES);
    assert!(shows(&mut w.rt, "Running. Used by Maple, Quill"));
    assert!(shows(&mut w.rt, "Switched off. No bot uses it yet"));
    for (at, on) in [(1, false), (2, true)] {
        press(&mut w, "bundle-weather-kit-on");
        quiet(&mut w);
        let asked = requests_of(&w.service, "set_plugin_enabled");
        assert_eq!(asked.len(), at);
        assert_eq!(asked[at - 1]["plugin"], "weather-kit");
        assert_eq!(asked[at - 1]["enabled"], on);
        let says = if on { "Running" } else { "Switched off" };
        assert!(
            shows(&mut w.rt, &format!("{says}. Used by Maple, Quill")),
            "{:?}",
            texts(&mut w.rt)
        );
    }
}

#[test]
fn a_switch_the_service_refuses_stays_as_it_was_and_says_why() {
    let mut w = on_page(BUNDLES);
    w.service
        .refuse("set_plugin_enabled", "internal", "the disk is full");
    press(&mut w, "bundle-weather-kit-on");
    quiet(&mut w);
    assert!(shows(&mut w.rt, "the disk is full"));
    assert!(shows(&mut w.rt, "Running. Used by Maple, Quill"));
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

#[test]
fn a_removal_the_service_refuses_keeps_the_bundle_and_says_why() {
    let mut w = on_page(BUNDLES);
    w.service
        .refuse("remove_plugin", "internal", "the disk is full");
    press(&mut w, "bundle-press-notes-more");
    press(&mut w, "bundle-press-notes-menu:0");
    assert!(shows(&mut w.rt, "No bot uses Press Notes."));
    confirm(&mut w);
    assert!(sheet_is_open(&mut w));
    assert!(shows(&mut w.rt, "the disk is full"));
    assert!(has_key(&mut w.rt, "addons-plugin-press-notes"));
}

/// The colour of the button `key` clear of its words, or `None` where there is no GPU.
fn button_colour(w: &mut World, key: &str) -> Option<[u8; 3]> {
    w.rt.pointer_move(1.0, 1.0);
    native::window::rest(&mut w.rt);
    let b = by_key(&mut w.rt, key);
    pixel(&mut w.rt, (b.x + b.w / 2.0) as usize, (b.y + 3.0) as usize)
}

#[test]
fn the_form_has_the_main_button_unless_a_bundle_waits_to_be_installed() {
    let mut w = page_sized_with((1000.0, 1100.0), "b1");
    w.service.answer(
        "preview_plugin",
        json!({"manifest": {"id": "calendar-kit", "name": "Calendar Kit", "version": "0.2.0",
            "description": "Checks daily events.", "needs": {}}, "sha256": "b".repeat(64),
            "isUpdate": false, "addedHosts": [], "addedFolders": [], "addedCommands": [],
            "addedSecrets": []}),
    );
    press(&mut w, "addons");
    go_addons_page(&mut w, BUNDLES);
    quiet(&mut w);
    type_into(&mut w, "addons:plugins:path", "/tmp/calendar-kit.mcpb");
    let lit = button_colour(&mut w, "addons-plugins-preview");

    press(&mut w, "addons-plugins-preview");
    quiet(&mut w);
    assert_eq!(button_colour(&mut w, "addons-plugins-install"), lit);
    if lit.is_some() {
        assert_ne!(button_colour(&mut w, "addons-plugins-preview"), lit);
    }
    let cancel = by_key(&mut w.rt, "addons-plugins-preview-dismiss");
    let install = by_key(&mut w.rt, "addons-plugins-install");
    assert!(
        cancel.x + cancel.w < install.x,
        "Cancel first, the main one last"
    );

    // Looked at again and refused: there is nothing to install, so the form has it back.
    w.service
        .refuse("preview_plugin", "invalid", "the bundle cannot be read");
    press(&mut w, "addons-plugins-preview");
    quiet(&mut w);
    assert!(shows(&mut w.rt, "the bundle cannot be read"));
    assert!(!has_key(&mut w.rt, "addons-plugins-install"));
    assert_eq!(button_colour(&mut w, "addons-plugins-preview"), lit);
}

#[test]
fn a_switch_or_a_removal_from_elsewhere_shows_at_once() {
    let mut w = on_page(BUNDLES);
    w.service.change(|d| {
        d.addons.bundles.remove(0);
        d.addons.bundles[0]["enabled"] = json!(false);
    });
    w.service.send(json!({"type": "plugins_changed"}));
    settle(&mut w.rt, |a| {
        a.state.idle()
            && (a.state.pages)
                .value::<native::plugins::PluginsListed>(native::plugins::PLUGINS_KEY)
                .is_some_and(|l| l.plugins.len() == 1)
    });
    w.rt.finish_rows();
    assert!(!has_key(&mut w.rt, "addons-plugin-press-notes"));
    assert!(shows(&mut w.rt, "Switched off. Used by Maple, Quill"));
}

#[test]
fn a_recipe_waits_until_the_bundle_it_needs_is_switched_on() {
    let mut w = on_page("Connectors");
    w.service.answer(
        "list_recipes",
        json!({"recipes": [{"id": "press-day", "name": "Press Day", "prompt": "Write it down.",
            "description": "Writes down the day at the press.", "plugins": ["press-notes"]}]}),
    );
    go_addons_page(&mut w, BUNDLES);
    quiet(&mut w);
    assert!(shows(
        &mut w.rt,
        "Switch on these bundles first: Press Notes"
    ));
    w.rt.press_key("addons-recipe-install-press-day");
    assert_eq!(count(&mut w, "install_recipe"), 0);
    press(&mut w, "bundle-press-notes-on");
    quiet(&mut w);
    assert!(!shows(&mut w.rt, "Switch on these bundles first"));
    press(&mut w, "addons-recipe-install-press-day");
    quiet(&mut w);
    assert_eq!(count(&mut w, "install_recipe"), 1);
}

#[test]
fn a_connector_whose_bundle_is_off_says_so_and_offers_no_retry() {
    let mut w = world();
    w.service.change(|d| {
        let off = json!({"name": "press-notes", "enabled": true, "health": "switched_off",
            "error": "its add-on is switched off",
            "transport": {"type": "stdio", "command": "press-notes", "args": []}});
        d.addons.connectors.insert("b6".into(), vec![off]);
    });
    press(&mut w, "addons");
    quiet(&mut w);
    let tile = texts(&mut w.rt);
    assert!(tile.iter().any(|t| t == "press-notes"), "{tile:?}");
    press(&mut w, "addons:connectors:open:press-notes/summary");
    assert!(shows(&mut w.rt, "Off: its bundle is switched off"));
    assert!(!has_key(&mut w.rt, "connector-press-notes-b6-retry"));
}

#[test]
fn the_cards_of_bundles_have_one_edge_and_the_same_room_round_what_is_in_them() {
    for size in [(480.0, 760.0), (760.0, 760.0), (1180.0, 1000.0)] {
        let mut w = page_sized_with(size, "b1");
        if size.0 < 760.0 {
            press(&mut w, "nav-toggle");
        }
        press(&mut w, "addons");
        go_addons_page(&mut w, BUNDLES);
        quiet(&mut w);
        let kit = by_key(&mut w.rt, "addons-plugin-weather-kit");
        let notes = by_key(&mut w.rt, "addons-plugin-press-notes");
        let install = by_key(&mut w.rt, "addons-plugins-install-card");
        for card in [notes, install] {
            close(card.x, kit.x, "every card starts on one edge");
            close(card.w, kit.w, "and is as wide");
        }
        let path = by_key(&mut w.rt, "addons:plugins:path:box");
        let go = by_key(&mut w.rt, "addons-plugins-preview");
        let left = path.x - install.x;
        close(left, 16.0, "a field: from the card's side");
        close(
            install.x + install.w - path.x - path.w,
            left,
            "a field: right as left",
        );
        close(
            install.y + install.h - go.y - go.h,
            left,
            "the button: from the card's foot as from its side",
        );
        close(go.x, path.x, "the button starts with the fields");
        let edges = ["press-notes", "weather-kit"].map(|id| {
            let switch = by_key(&mut w.rt, &format!("bundle-{id}-on"));
            let more = by_key(&mut w.rt, &format!("bundle-{id}-more"));
            close(
                switch.y + switch.h / 2.0,
                more.y + more.h / 2.0,
                "the switch and the menu have one middle",
            );
            (switch.x, more.x + more.w)
        });
        close(edges[0].0, edges[1].0, "the switches stand on one edge");
        if size.0 > 760.0 {
            close(kit.x + kit.w - edges[1].1, left, "the menu: from the side");
        }
        press(&mut w, "bundle-weather-kit-more");
        let menu = by_key(&mut w.rt, "bundle-weather-kit-menu");
        assert!(
            menu.x >= kit.x - 0.5 && menu.x + menu.w <= kit.x + kit.w + 0.5,
            "the menu stays over its card: {menu:?} {kit:?}"
        );
    }
}

// ---- the pictures -----------------------------------------------------------------------

#[test]
fn the_pictures_of_add_ons_are_as_they_were() {
    if std::env::var_os("WEFT_NO_GPU").is_some() {
        return;
    }
    for page in [
        "bundles",
        "connectors",
        "connectors-reached",
        "skills",
        "workplaces",
    ] {
        run_script(
            &format!("addons/{page}"),
            &["--snapshots", "tests/snapshots"],
        );
    }
}
