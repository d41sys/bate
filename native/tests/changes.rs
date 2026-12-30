//! The changes of a bot: Undo on a write, the "Changed" line under a run, and the pane with its
//! files, their diffs and the comments on their lines. Every action is driven through the window
//! and the made-up service is asked what it got.

#![cfg(feature = "gui")]

mod support;

use native::app::{App, picture_now};
use native::bridge::Bridge;
use native::fixture::{Data, Fixture};
use native::window::{picture_ready, runtime, settle};
use native::zone::Zone;
use serde_json::{Value, json};
use std::sync::Mutex;
use std::sync::mpsc;
use support::*;
use weft::KeyEvent;

const LIST: &str = "changes:list";

/// The window at `size` with Maple's conversation open, on a service whose Maple wrote files.
fn world_at(size: (f32, f32)) -> World {
    world_data(size, Data::with_changes())
}

fn world_data(size: (f32, f32), data: Data) -> World {
    let service = Fixture::start(data);
    let bridge = Bridge::start(service.socket().to_path_buf());
    let app = App::new(bridge, Zone::Fixed(0), Some(picture_now()), Some("b1"));
    let mut rt = runtime(app, size, 1.0, false);
    settle(&mut rt, picture_ready);
    rt.finish_rows();
    World { rt, service }
}

/// Every key of what is drawn that starts with `prefix`.
fn keys(rt: &mut weft::Runtime<App>, prefix: &str) -> Vec<String> {
    fn walk(n: &Value, prefix: &str, out: &mut Vec<String>) {
        if let Some(k) = n["key"].as_str()
            && k.starts_with(prefix)
        {
            out.push(k.to_owned());
        }
        for c in n["children"].as_array().into_iter().flatten() {
            walk(c, prefix, out);
        }
    }
    let mut out = Vec::new();
    walk(&rt.tree(), prefix, &mut out);
    out
}

/// The element with `key`, without its children.
fn node(rt: &mut weft::Runtime<App>, key: &str) -> Value {
    let tree = rt.tree();
    let mut n = find(&tree, &|n| n["key"] == key)
        .unwrap_or_else(|| panic!("no element `{key}`"))
        .clone();
    n["children"] = Value::Null;
    n
}

fn count_of(rt: &mut weft::Runtime<App>, words: &str) -> usize {
    texts(rt).iter().filter(|t| *t == words).count()
}

/// The run of the plum note and the run of the index's edit, and their calls (the id of a call is
/// the entry it started at).
const PLUMS: &str = "19";
const INDEX: &str = "26";

/// Folds open the two runs that wrote, so that their calls are there.
fn open_runs(w: &mut World) {
    press(w, &format!("run-{PLUMS}/summary"));
    press(w, &format!("run-{INDEX}/summary"));
}

/// The pane opened by the conversation list's Show changes, with the list and every open file
/// answered.
fn open_pane(w: &mut World) {
    press(w, "conversation-chip");
    press(w, "foot-changes");
    pane_ready(w);
}

fn pane_ready(w: &mut World) {
    settle(&mut w.rt, |a| {
        let pages = &a.state.pages;
        let Some(listed) = pages.get(LIST) else {
            return false;
        };
        let files = listed["files"].as_array().map_or(0, Vec::len);
        let open = |p: &str| a.state.pages.get(&format!("changes:file:{p}")).is_some();
        listed["files"].as_array().is_some_and(|fs| {
            fs.iter()
                .filter_map(|f| f["path"].as_str())
                .all(|p| files > 5 || open(p))
        })
    });
    native::window::rest(&mut w.rt);
}

/// From now on the service answers `command` with `data` only once the returned sender is told
/// to: until then the window has asked and heard nothing.
fn hold(w: &World, command: &str, data: Value) -> mpsc::Sender<()> {
    let (tx, rx) = mpsc::channel::<()>();
    let rx = Mutex::new(rx);
    w.service.answer_with(command, move |_, _| {
        let _ = rx.lock().expect("lock").recv();
        data.clone()
    });
    tx
}

fn escape(w: &mut World) {
    w.rt.key_down(&KeyEvent::new("Escape"));
    native::window::rest(&mut w.rt);
}

// ---- Undo ----

#[test]
fn a_write_that_kept_the_earlier_file_offers_undo_which_asks_the_service_and_then_says_undone() {
    let mut w = world_at((1180.0, 760.0));
    open_runs(&mut w);
    assert!(has_key(&mut w.rt, "undo-19"), "the plum note has an Undo");
    assert!(
        has_key(&mut w.rt, "undo-26"),
        "so has the edit of the index"
    );
    assert_eq!(count_of(&mut w.rt, "Undo"), 2);
    press(&mut w, "undo-19");
    let asked = w.service.wait_request(|r| r["type"] == "undo_change");
    assert_eq!(asked["bot"], "b1");
    assert_eq!(asked["change"], "k6");
    assert_eq!(asked["force"], false);
    // The service writes `undone` into the transcript, which is what the line shows.
    settle(&mut w.rt, |a| {
        a.shown.iter().any(|s| {
            matches!(s, native::chat::Shown::Run { parts, .. }
                if parts.iter().any(|p| matches!(p, native::chat::Part::Tool(c) if c.undone)))
        })
    });
    native::window::rest(&mut w.rt);
    assert!(shows(&mut w.rt, "Undone"));
    assert!(
        !has_key(&mut w.rt, "undo-19"),
        "Undo is gone once it was used"
    );
    assert!(
        has_key(&mut w.rt, "undo-26"),
        "the other call keeps its own"
    );
}

#[test]
fn a_file_that_is_no_longer_as_the_call_left_it_says_so_and_offers_undo_anyway_which_forces_it() {
    let mut w = world_at((1180.0, 760.0));
    open_runs(&mut w);
    press(&mut w, "undo-26");
    let first = w.service.wait_request(|r| r["type"] == "undo_change");
    assert_eq!(
        (first["change"].clone(), first["force"].clone()),
        (json!("k7"), json!(false))
    );
    settle(&mut w.rt, |a| {
        a.state
            .pages
            .saves
            .failure("undo:k7")
            .is_some_and(|f| f.code == "changed")
    });
    native::window::rest(&mut w.rt);
    assert!(shows(&mut w.rt, "No longer as the bot left it."));
    assert!(
        !has_key(&mut w.rt, "undo-26"),
        "Undo gives way to Undo anyway"
    );
    assert!(has_key(&mut w.rt, "undo-anyway-26"));
    assert!(!shows(&mut w.rt, "Undone"), "nothing was touched");
    press(&mut w, "undo-anyway-26");
    let forced = w
        .service
        .wait_request(|r| r["type"] == "undo_change" && r["force"] == true);
    assert_eq!(
        (forced["bot"].clone(), forced["change"].clone()),
        (json!("b1"), json!("k7"))
    );
    settle(&mut w.rt, |a| {
        a.shown.iter().any(|s| {
            matches!(s, native::chat::Shown::Run { parts, .. }
                if parts.iter().any(|p| matches!(p, native::chat::Part::Tool(c) if c.undo.as_deref() == Some("k7") && c.undone)))
        })
    });
    native::window::rest(&mut w.rt);
    assert!(shows(&mut w.rt, "Undone"));
    assert!(!shows(&mut w.rt, "No longer as the bot left it."));
    assert!(!has_key(&mut w.rt, "undo-anyway-26"));
}

#[test]
fn another_failure_shows_the_services_words_by_the_call_and_keeps_undo() {
    let mut w = world_at((1180.0, 760.0));
    open_runs(&mut w);
    w.service.refuse(
        "undo_change",
        "no_such_change",
        "that copy is no longer kept",
    );
    press(&mut w, "undo-19");
    settle(&mut w.rt, |a| {
        a.state.pages.saves.error("undo:k6").is_some()
    });
    native::window::rest(&mut w.rt);
    assert!(shows(&mut w.rt, "that copy is no longer kept"));
    assert!(has_key(&mut w.rt, "undo-19"), "Undo is still offered");
    assert!(
        !has_key(&mut w.rt, "undo-anyway-19"),
        "only `changed` offers to force it"
    );
    assert!(!shows(&mut w.rt, "No longer as the bot left it."));
    assert!(
        w.rt.tree()["error"].is_null(),
        "the window's own banner is not used for it"
    );
    assert!(!has_key(&mut w.rt, "error"), "no red banner");
    // Trying again is a new request, and the words go while it is under way.
    w.service.answer("undo_change", json!({}));
    press(&mut w, "undo-19");
    settle(&mut w.rt, |a| a.state.pages.saves.saved("undo:k6"));
    native::window::rest(&mut w.rt);
    assert!(!shows(&mut w.rt, "that copy is no longer kept"));
    assert_eq!(requests_of(&w.service, "undo_change").len(), 2);
}

#[test]
fn undo_is_dimmed_while_the_request_is_on_its_way() {
    let mut w = world_at((1180.0, 760.0));
    open_runs(&mut w);
    let release = hold(&w, "undo_change", json!({}));
    press(&mut w, "undo-19");
    assert_eq!(node(&mut w.rt, "undo-19")["disabled"], true);
    assert_eq!(
        node(&mut w.rt, "undo-26")["disabled"],
        serde_json::Value::Null,
        "another call's is not"
    );
    release.send(()).expect("the service waits");
    settle(&mut w.rt, |a| !a.state.pages.saves.busy("undo:k6"));
    native::window::rest(&mut w.rt);
    assert_ne!(
        node(&mut w.rt, "undo-19")["disabled"],
        true,
        "and it is not once answered"
    );
}

#[test]
fn a_failed_call_and_a_call_with_no_copy_have_no_undo() {
    let mut w = world_at((1180.0, 760.0));
    let say = |entry: Value| w.service.say("b1", entry);
    say(json!({"type": "turn_start", "nonce": "n9"}));
    say(json!({"type": "tool_start", "call": "x1", "tool": "write", "args": {"path": "a.txt"}}));
    say(json!({"type": "tool_end", "call": "x1", "output": "no", "isError": true, "undo": "kx"}));
    say(json!({"type": "tool_start", "call": "x2", "tool": "write", "args": {"path": "b.txt"}}));
    say(json!({"type": "tool_end", "call": "x2", "output": "wrote", "isError": false}));
    say(json!({"type": "turn_end", "reason": "done"}));
    settle(&mut w.rt, |a| {
        a.shown.iter().any(|s| {
            matches!(s, native::chat::Shown::Run { parts, .. }
                if parts.iter().any(|p| matches!(p, native::chat::Part::Tool(c) if c.call == "x2" && c.output.is_some())))
        }) && !a.working()
    });
    native::window::rest(&mut w.rt);
    open_runs(&mut w);
    for run in keys(&mut w.rt, "run-") {
        if run.ends_with("/summary") && !run.contains(PLUMS) && !run.contains(INDEX) {
            press(&mut w, &run);
        }
    }
    assert_eq!(keys(&mut w.rt, "undo-"), ["undo-19", "undo-26"]);
}

#[test]
fn a_call_the_service_says_was_undone_shows_undone_also_after_a_reload() {
    let mut w = world_at((1180.0, 760.0));
    w.service.say("b1", json!({"type": "undone", "undo": "k6"}));
    settle(&mut w.rt, |a| {
        a.shown.iter().any(|s| {
            matches!(s, native::chat::Shown::Run { parts, .. }
                if parts.iter().any(|p| matches!(p, native::chat::Part::Tool(c) if c.undone)))
        })
    });
    open_runs(&mut w);
    assert!(shows(&mut w.rt, "Undone"));
    assert!(!has_key(&mut w.rt, "undo-19"));
    assert!(has_key(&mut w.rt, "undo-26"));
}

#[test]
fn undo_outcome_shows_a_dismissible_status_in_the_changes_pane_for_success_and_conflict() {
    let mut w = world_at((1400.0, 900.0));
    open_runs(&mut w);
    open_pane(&mut w);
    assert!(!has_key(&mut w.rt, "changes-undo-status"));

    press(&mut w, "undo-19");
    w.service.wait_request(|r| r["type"] == "undo_change");
    settle(&mut w.rt, |a| {
        a.state.pages.saves.saved("undo:k6") && !a.state.pages.saves.busy("undo:k6")
    });
    native::window::rest(&mut w.rt);
    let status = node(&mut w.rt, "changes-undo-status");
    assert_eq!(status["role"], "status");
    assert!(shows(&mut w.rt, "Undid the file change."));
    assert_eq!(node(&mut w.rt, "changes-undo-dismiss")["role"], "button");
    press(&mut w, "changes-undo-dismiss");
    assert!(!has_key(&mut w.rt, "changes-undo-status"));

    press(&mut w, "undo-26");
    w.service
        .wait_request(|r| r["type"] == "undo_change" && r["change"] == "k7");
    settle(&mut w.rt, |a| {
        a.state
            .pages
            .saves
            .failure("undo:k7")
            .is_some_and(|f| f.code == "changed")
    });
    native::window::rest(&mut w.rt);
    let alert = node(&mut w.rt, "changes-undo-status");
    assert_eq!(alert["role"], "alert");
    assert!(shows(
        &mut w.rt,
        "File changed since the bot wrote it. Use Undo anyway on that call to force it."
    ));
    press(&mut w, "changes-undo-dismiss");
    assert!(!has_key(&mut w.rt, "changes-undo-status"));
}

// ---- The line under a run, and how the pane opens ----

#[test]
fn a_run_that_wrote_files_offers_see_changes_until_the_bot_works_again() {
    let mut w = world_at((1180.0, 760.0));
    assert_eq!(count_of(&mut w.rt, "See changes"), 2);
    assert!(has_key(&mut w.rt, "see-changes-19") && has_key(&mut w.rt, "see-changes-26"));
    // A run that wrote two files says so in the plural.
    let say = |entry: Value| w.service.say("b1", entry);
    say(json!({"type": "prompt", "nonce": "n9", "text": "Two more."}));
    say(json!({"type": "turn_start", "nonce": "n9"}));
    say(json!({"type": "tool_start", "call": "y1", "tool": "write", "args": {"path": "a.txt"}}));
    say(json!({"type": "tool_end", "call": "y1", "output": "wrote", "isError": false}));
    say(json!({"type": "tool_start", "call": "y2", "tool": "edit", "args": {"path": "b.txt"}}));
    say(json!({"type": "tool_end", "call": "y2", "output": "edited", "isError": false}));
    // While it works, no run says what it changed.
    settle(&mut w.rt, |a| a.working() && a.shown.len() > 12);
    native::window::rest(&mut w.rt);
    assert_eq!(
        count_of(&mut w.rt, "See changes"),
        0,
        "not while the bot works"
    );
    w.service
        .say("b1", json!({"type": "turn_end", "reason": "done"}));
    settle(&mut w.rt, |a| !a.working());
    native::window::rest(&mut w.rt);
    // The run's own row counts the calls; beside its button the files are counted, each once.
    assert_eq!(count_of(&mut w.rt, "Wrote 1 file, edited 1 file"), 1);
    assert_eq!(count_of(&mut w.rt, "Changed 2 files"), 1);
    assert_eq!(count_of(&mut w.rt, "See changes"), 3);
}

#[test]
fn a_run_that_changed_nothing_has_no_changed_line() {
    let mut w = world_at((1180.0, 760.0));
    // The first run of the conversation only read, and ran commands.
    assert!(!has_key(&mut w.rt, "see-changes-3"));
}

#[test]
fn see_changes_opens_the_pane_which_asks_for_the_list_and_for_every_file_of_a_short_one() {
    let mut w = world_at((1180.0, 760.0));
    assert!(!has_key(&mut w.rt, "pane"));
    press(&mut w, "see-changes-26");
    let listed = w.service.wait_request(|r| r["type"] == "list_changes");
    assert_eq!(
        (listed["bot"].clone(), listed["conversation"].clone()),
        (json!("b1"), json!("c-b1"))
    );
    pane_ready(&mut w);
    assert!(has_key(&mut w.rt, "pane"));
    assert!(shows(&mut w.rt, "Changes: Maple"));
    let mut read: Vec<(String, Value, Value)> = requests_of(&w.service, "read_change")
        .iter()
        .map(|r| {
            (
                r["path"].as_str().unwrap().to_owned(),
                r["bot"].clone(),
                r["conversation"].clone(),
            )
        })
        .collect();
    read.sort_by(|a, b| a.0.cmp(&b.0));
    let paths: Vec<&str> = read.iter().map(|r| r.0.as_str()).collect();
    assert_eq!(
        paths,
        [
            "assets/map.png",
            "notes/index.md",
            "notes/pears.md",
            "notes/plums.md"
        ]
    );
    assert!(read.iter().all(|r| r.1 == "b1" && r.2 == "c-b1"));
    assert!(
        !w.rt.tree().to_string().contains("conversation-popover"),
        "no list is open"
    );
}

#[test]
fn show_changes_in_the_conversation_list_opens_the_pane_and_shuts_the_list() {
    let mut w = world_at((1180.0, 760.0));
    press(&mut w, "conversation-chip");
    assert!(has_key(&mut w.rt, "foot-changes"));
    assert!(shows(&mut w.rt, "Show changes"));
    press(&mut w, "foot-changes");
    pane_ready(&mut w);
    assert!(has_key(&mut w.rt, "pane"));
    assert!(!has_key(&mut w.rt, "foot-changes"), "the list closed");
    assert_eq!(requests_of(&w.service, "list_changes").len(), 1);
}

// ---- The pane's content ----

#[test]
fn the_pane_lists_the_files_with_what_became_of_them_and_how_much_and_shows_their_diffs() {
    let mut w = world_at((1280.0, 760.0));
    open_pane(&mut w);
    let t = texts(&mut w.rt);
    let has = |s: &str| t.iter().any(|x| x == s);
    assert!(has(
        "From Git: what is not committed yet in the bot's folder. Files that Git ignores are not shown."
    ));
    for words in [
        "notes/index.md",
        "notes/pears.md",
        "notes/plums.md",
        "assets/map.png",
    ] {
        assert!(has(words), "{words}");
    }
    assert_eq!(t.iter().filter(|x| *x == "New").count(), 2);
    assert_eq!(t.iter().filter(|x| *x == "Changed").count(), 2);
    assert!(has("+6 \u{2212}0") && has("+3 \u{2212}2") && has("+3 \u{2212}0"));
    // A hunk's header, each line with its sign, and a binary file named and not shown.
    assert!(has("@@ -1,5 +1,6 @@") && has("@@ -20,3 +21,3 @@ Harvest log"));
    assert!(has("+# Orchard notes") && has("-Pick in late September."));
    assert!(has(" # Pears"), "a kept line starts with a space");
    assert!(has("A binary file: not shown."));
    // A line has the number of the new file, and a removed one the old file's.
    assert!(has_key(&mut w.rt, "line-notes/pears.md-3"));
    let del = node(&mut w.rt, "line-notes/pears.md-3");
    assert_eq!(del["label"], "Comment on removed line 3");
    let add = node(&mut w.rt, "line-notes/pears.md-4");
    assert_eq!(add["label"], "Comment on line 3");
    assert_eq!(
        node(&mut w.rt, "file-notes/pears.md")["label"],
        "notes/pears.md"
    );
}

#[test]
fn what_the_service_says_of_a_file_it_does_not_show_is_said_in_its_place() {
    let mut w = world_at((1280.0, 760.0));
    w.service.answer(
        "list_changes",
        json!({"source": "git", "git": true, "more": false, "files": [
            {"path": "a.bin", "status": "added"}, {"path": "big.log", "status": "modified"},
            {"path": "same.txt", "status": "modified"}, {"path": "gone.txt", "status": "deleted"},
            {"path": "short.txt", "status": "modified"}]}),
    );
    w.service.answer_with("read_change", |_, r| match r["path"].as_str().unwrap() {
        "a.bin" => json!({"kind": "binary", "diff": ""}),
        "big.log" => json!({"kind": "large", "diff": ""}),
        "same.txt" => json!({"kind": "none", "diff": ""}),
        "gone.txt" => json!({"kind": "text", "diff": "--- a/gone.txt\n+++ /dev/null\n@@ -1 +0,0 @@\n-bye\n"}),
        _ => json!({"kind": "text", "diff": ""}),
    });
    open_pane(&mut w);
    let t = texts(&mut w.rt);
    let has = |s: &str| t.iter().any(|x| x == s);
    assert!(has("A binary file: not shown."));
    assert!(has("A large file: not shown."));
    assert!(has(
        "Nothing to show: the file is as it was, or is not a plain file."
    ));
    assert!(has("No lines to show."));
    assert!(has("Removed") && has("-bye"));
}

#[test]
fn a_file_that_cannot_be_read_says_why_in_its_place() {
    let mut w = world_at((1280.0, 760.0));
    w.service.refuse(
        "read_change",
        "git_refused",
        "the repository defines a Git filter",
    );
    press(&mut w, "conversation-chip");
    press(&mut w, "foot-changes");
    settle(&mut w.rt, |a| {
        a.state.pages.error("changes:file:notes/plums.md").is_some()
    });
    native::window::rest(&mut w.rt);
    assert!(shows(&mut w.rt, "the repository defines a Git filter"));
    assert!(!has_key(&mut w.rt, "error"), "not in the window's banner");
}

#[test]
fn the_pane_says_it_is_loading_until_the_list_has_come() {
    let mut w = world_at((1280.0, 760.0));
    let release = hold(
        &w,
        "list_changes",
        json!({"source": "git", "git": true, "more": false, "files": []}),
    );
    press(&mut w, "conversation-chip");
    press(&mut w, "foot-changes");
    assert!(shows(&mut w.rt, "Loading the changes…"));
    assert!(!shows(&mut w.rt, "No changes to show."));
    release.send(()).expect("the service waits");
    settle(&mut w.rt, |a| a.state.pages.get(LIST).is_some());
    native::window::rest(&mut w.rt);
    assert!(shows(&mut w.rt, "No changes to show."));
    assert!(!shows(&mut w.rt, "Loading the changes…"));
}

#[test]
fn a_list_that_cannot_be_read_says_why_where_the_source_would_be() {
    let mut w = world_at((1280.0, 760.0));
    w.service.refuse(
        "list_changes",
        "no_folder",
        "the bot has no folder to look at",
    );
    press(&mut w, "conversation-chip");
    press(&mut w, "foot-changes");
    settle(&mut w.rt, |a| a.state.pages.error(LIST).is_some());
    native::window::rest(&mut w.rt);
    assert!(
        texts(&mut w.rt)
            .iter()
            .filter(|t| *t == "the bot has no folder to look at")
            .count()
            >= 1
    );
    assert!(!has_key(&mut w.rt, "error"), "not in the window's banner");
    assert!(has_key(&mut w.rt, RELOAD));
}

const RELOAD: &str = "changes-reload";

#[test]
fn a_list_from_the_copies_and_one_with_no_git_carry_a_notice_and_an_empty_one_says_so() {
    let mut w = world_at((1280.0, 760.0));
    w.service.answer(
        "list_changes",
        json!({"source": "copies", "git": false, "more": true, "files": []}),
    );
    open_pane(&mut w);
    let t = texts(&mut w.rt);
    let has = |s: &str| t.iter().any(|x| x == s);
    assert!(has(
        "From the copies Bate keeps of what the bot's own write and edit replaced."
    ));
    assert!(has(
        "This list may be incomplete: files that the bot changed with a command, or through an installed agent, are not in it."
    ));
    assert!(has(
        "Git is not installed on this Mac. A folder under Git is not listed from Git, and a changed file cannot be compared with its earlier version."
    ));
    assert!(has("No changes to show."));
    assert!(has("Only the first files are listed."));
}

fn six_files(w: &World) {
    w.service.answer(
        "list_changes",
        json!({"source": "git", "git": true, "more": false, "files": [
            {"path": "f1.txt", "status": "added"}, {"path": "f2.txt", "status": "added"},
            {"path": "f3.txt", "status": "added"}, {"path": "f4.txt", "status": "added"},
            {"path": "f5.txt", "status": "added"}, {"path": "f6.txt", "status": "modified"}]}),
    );
    w.service.answer_with("read_change", |_, r| {
        json!({"kind": "text", "diff": format!("--- /dev/null\n+++ b/{0}\n@@ -0,0 +1,2 @@\n+one in {0}\n+two\n", r["path"].as_str().unwrap())})
    });
}

#[test]
fn a_long_list_has_its_files_closed_and_each_is_read_when_it_first_opens() {
    let mut w = world_at((1280.0, 900.0));
    six_files(&w);
    open_pane(&mut w);
    assert!(
        requests_of(&w.service, "read_change").is_empty(),
        "nothing is read for a closed file"
    );
    assert!(!shows(&mut w.rt, "+one in f2.txt"));
    press(&mut w, "file-f2.txt");
    let read = w.service.wait_request(|r| r["type"] == "read_change");
    assert_eq!(read["path"], "f2.txt");
    assert_eq!(
        (read["bot"].clone(), read["conversation"].clone()),
        (json!("b1"), json!("c-b1"))
    );
    settle(&mut w.rt, |a| {
        a.state.pages.get("changes:file:f2.txt").is_some()
    });
    native::window::rest(&mut w.rt);
    assert!(shows(&mut w.rt, "+one in f2.txt"));
    // Folded and opened again it is not read again.
    press(&mut w, "file-f2.txt");
    assert!(!shows(&mut w.rt, "+one in f2.txt"));
    press(&mut w, "file-f2.txt");
    assert!(shows(&mut w.rt, "+one in f2.txt"));
    assert_eq!(requests_of(&w.service, "read_change").len(), 1);
}

#[test]
fn a_short_list_has_its_files_open_and_one_can_be_folded() {
    let mut w = world_at((1280.0, 760.0));
    open_pane(&mut w);
    assert!(shows(&mut w.rt, "+# Plums"));
    press(&mut w, "file-notes/plums.md");
    assert!(!shows(&mut w.rt, "+# Plums"));
    assert!(shows(&mut w.rt, "+# Orchard notes"), "the others stay open");
}

#[test]
fn reload_lists_the_files_and_reads_the_open_ones_again() {
    let mut w = world_at((1280.0, 760.0));
    open_pane(&mut w);
    let (lists, reads) = (
        requests_of(&w.service, "list_changes").len(),
        requests_of(&w.service, "read_change").len(),
    );
    w.service.answer(
        "list_changes",
        json!({"source": "git", "git": true, "more": false, "files": [{"path": "notes/plums.md", "status": "added"}]}),
    );
    press(&mut w, RELOAD);
    settle(&mut w.rt, |a| {
        a.state
            .pages
            .get(LIST)
            .is_some_and(|l| l["files"].as_array().is_some_and(|f| f.len() == 1))
            && a.state.pages.get("changes:file:notes/plums.md").is_some()
    });
    native::window::rest(&mut w.rt);
    assert_eq!(requests_of(&w.service, "list_changes").len(), lists + 1);
    assert_eq!(requests_of(&w.service, "read_change").len(), reads + 1);
    assert!(!has_key(&mut w.rt, "file-notes/index.md"));
    assert!(has_key(&mut w.rt, "file-notes/plums.md"));
    assert!(shows(&mut w.rt, "+# Plums"));
}

#[test]
fn a_rewind_of_the_conversation_makes_the_pane_ask_again_and_one_of_another_does_not() {
    let mut w = world_at((1280.0, 760.0));
    open_pane(&mut w);
    let (lists, reads) = (
        requests_of(&w.service, "list_changes").len(),
        requests_of(&w.service, "read_change").len(),
    );
    w.service
        .send(json!({"type": "history_changed", "bot": "b2", "conversation": "c-b2"}));
    w.service.send(json!({"type": "mail_changed"}));
    w.service.answer(
        "list_changes",
        json!({"source": "copies", "git": true, "more": false, "files": [{"path": "notes/plums.md", "status": "added"}]}),
    );
    w.service
        .send(json!({"type": "history_changed", "bot": "b1", "conversation": "c-b1"}));
    settle(&mut w.rt, |a| {
        a.state
            .pages
            .get(LIST)
            .is_some_and(|l| l["source"] == "copies")
    });
    native::window::rest(&mut w.rt);
    assert_eq!(requests_of(&w.service, "list_changes").len(), lists + 1);
    assert!(
        requests_of(&w.service, "read_change").len() > reads,
        "the open files are read again"
    );
    assert!(shows(
        &mut w.rt,
        "From the copies Bate keeps of what the bot's own write and edit replaced."
    ));
}

// ---- Closing ----

#[test]
fn close_and_escape_shut_the_pane_and_it_stops_asking() {
    let mut w = world_at((1280.0, 760.0));
    open_pane(&mut w);
    press(&mut w, "pane-close");
    assert!(!has_key(&mut w.rt, "pane"));
    let lists = requests_of(&w.service, "list_changes").len();
    w.service
        .send(json!({"type": "history_changed", "bot": "b1", "conversation": "c-b1"}));
    // A round trip that the window does answer, so that the frame has been read.
    press(&mut w, "bot-b1");
    w.service.send(json!({"type": "bots_changed"}));
    settle(&mut w.rt, |a| a.connected());
    assert_eq!(
        requests_of(&w.service, "list_changes").len(),
        lists,
        "nothing is kept up to date"
    );
    // Escape does it too, and does not stop the bot.
    press(&mut w, "see-changes-26");
    pane_ready(&mut w);
    assert!(has_key(&mut w.rt, "pane"));
    escape(&mut w);
    assert!(!has_key(&mut w.rt, "pane"));
    assert!(requests_of(&w.service, "abort").is_empty());
}

#[test]
fn another_conversation_closes_the_pane() {
    let mut w = world_at((1280.0, 760.0));
    open_pane(&mut w);
    press(&mut w, "bot-b2");
    settle(&mut w.rt, |a| {
        a.state.open.as_ref().is_some_and(|o| o.bot == "b2")
    });
    native::window::rest(&mut w.rt);
    assert!(!has_key(&mut w.rt, "pane"));
    assert!(
        w.rt.state().state.pages.get(LIST).is_none(),
        "what it asked for is forgotten"
    );
}

// ---- Where the pane is ----

#[test]
fn beside_the_conversation_it_takes_its_width_from_the_sheet_and_in_a_narrow_window_floats_over_it()
{
    let mut w = world_at((1180.0, 760.0));
    let before = by_key(&mut w.rt, "sheet");
    open_pane(&mut w);
    let sheet = by_key(&mut w.rt, "sheet");
    let pane = by_key(&mut w.rt, "pane");
    close(pane.w, 480.0, "the pane's width");
    assert!(sheet.w < before.w);
    close(
        pane.x,
        sheet.x + sheet.w + 8.0,
        "the gap between the sheets",
    );
    assert!(!has_key(&mut w.rt, "pane-scrim"));
    // 755 px is too narrow for the sidebar, a conversation and the least pane: it floats.
    let mut narrow = world_at((755.0, 700.0));
    open_pane(&mut narrow);
    let pane = by_key(&mut narrow.rt, "pane");
    assert!(has_key(&mut narrow.rt, "pane-scrim"));
    close(
        pane.x + pane.w,
        755.0,
        "a sheet over the conversation sits at the window's edge",
    );
    close(pane.y, 0.0, "from the top");
    close(pane.h, 700.0, "to the bottom");
    let sheet = by_key(&mut narrow.rt, "sheet");
    assert!(
        sheet.w > pane.w - 1.0 && sheet.x + sheet.w > pane.x,
        "the conversation is under it"
    );
    // A real press on the pane reaches the pane and not the scrim under it...
    let file = by_key(&mut narrow.rt, "file-notes/plums.md");
    assert!(shows(&mut narrow.rt, "+# Plums"));
    assert!(
        narrow
            .rt
            .press_at(file.x + file.w / 2.0, file.y + file.h / 2.0)
    );
    native::window::rest(&mut narrow.rt);
    assert!(has_key(&mut narrow.rt, "pane"), "the pane stays");
    assert!(!shows(&mut narrow.rt, "+# Plums"), "the file folded");
    // ...and one on the conversation under the scrim closes it (the pane is an overlay: the press
    // goes no further than that).
    narrow.rt.press_at(20.0, 300.0);
    native::window::rest(&mut narrow.rt);
    assert!(!has_key(&mut narrow.rt, "pane"));
    assert_eq!(narrow.rt.state().screen, native::app::Screen::Chat);
    open_pane(&mut narrow);
    press(&mut narrow, "pane-scrim");
    assert!(!has_key(&mut narrow.rt, "pane"));
    assert!(!has_key(&mut narrow.rt, "pane-scrim"));
}

#[test]
fn the_pane_is_resized_by_dragging_its_edge_or_with_the_arrow_keys_within_what_the_window_allows() {
    let mut w = world_at((1280.0, 760.0));
    open_pane(&mut w);
    close(by_key(&mut w.rt, "pane").w, 480.0, "the first width");
    let grip = by_key(&mut w.rt, "pane-grip");
    let (x, y) = (grip.x + grip.w / 2.0, grip.y + grip.h / 2.0);
    w.rt.pointer_down(x, y);
    w.rt.pointer_move(x - 60.0, y);
    w.rt.pointer_up(x - 60.0, y);
    native::window::rest(&mut w.rt);
    close(
        by_key(&mut w.rt, "pane").w,
        540.0,
        "dragged 60 px to the left",
    );
    assert!(w.rt.focus("pane-grip"));
    w.rt.key_down(&KeyEvent::new("ArrowRight"));
    native::window::rest(&mut w.rt);
    close(
        by_key(&mut w.rt, "pane").w,
        516.0,
        "an arrow key moves the edge by 24 px",
    );
    w.rt.key_down(&KeyEvent::new("ArrowLeft"));
    w.rt.key_down(&KeyEvent::new("ArrowLeft"));
    native::window::rest(&mut w.rt);
    // 1280 - 272 - 420 = 588 is all the conversation leaves.
    close(by_key(&mut w.rt, "pane").w, 564.0, "two steps wider");
    for _ in 0..10 {
        w.rt.key_down(&KeyEvent::new("ArrowLeft"));
    }
    native::window::rest(&mut w.rt);
    close(
        by_key(&mut w.rt, "pane").w,
        588.0,
        "never more than the room",
    );
    for _ in 0..30 {
        w.rt.key_down(&KeyEvent::new("ArrowRight"));
    }
    native::window::rest(&mut w.rt);
    close(
        by_key(&mut w.rt, "pane").w,
        300.0,
        "never less than the least",
    );
}

// ---- Comments on lines ----

const PEARS: &str = "notes/pears.md";
const FIELD: &str = "changes:compose:notes/pears.md";

/// The ids of the comments kept, in the order they are listed.
fn kept(rt: &mut weft::Runtime<App>) -> Vec<String> {
    keys(rt, "comment-c")
        .into_iter()
        .filter(|k| !k.starts_with("comment-cancel-"))
        .collect()
}

/// A comment on the line `n` of the pears (the new file's numbering), written and added.
fn comment_on_pears(w: &mut World, line_key: &str, words: &str) {
    press(w, line_key);
    type_into(w, FIELD, words);
    press(w, &format!("comment-add-{PEARS}"));
}

#[test]
fn a_line_opens_a_box_to_comment_on_it_which_adds_nothing_until_something_is_written() {
    let mut w = world_at((1280.0, 800.0));
    open_pane(&mut w);
    assert!(!has_key(&mut w.rt, "compose-notes/pears.md"));
    press(&mut w, "line-notes/pears.md-4");
    assert!(has_key(&mut w.rt, "compose-notes/pears.md"));
    assert_eq!(node(&mut w.rt, FIELD)["label"], "Comment on line 3");
    assert!(shows(&mut w.rt, "Comment on line 3"));
    for words in ["Add comment", "Cancel", "Line above", "Line below"] {
        assert!(texts(&mut w.rt).iter().any(|t| t == words), "{words}");
    }
    assert!(
        w.rt.focused().is_some_and(|f| f.as_str() == FIELD),
        "the cursor is in the box"
    );
    // Nothing written: Add comment is dimmed and does nothing; writing makes it ready.
    assert_eq!(
        node(&mut w.rt, "comment-add-notes/pears.md")["disabled"],
        true
    );
    assert!(!w.rt.press_key("comment-add-notes/pears.md"));
    assert!(!has_key(&mut w.rt, "changes-comments"));
    type_into(&mut w, FIELD, "  ");
    assert_eq!(
        node(&mut w.rt, "comment-add-notes/pears.md")["disabled"],
        true,
        "spaces are nothing"
    );
    type_into(&mut w, FIELD, "Why?");
    assert_ne!(
        node(&mut w.rt, "comment-add-notes/pears.md")["disabled"],
        true
    );
}

#[test]
fn adding_a_comment_keeps_it_marks_its_line_and_lists_it_at_the_foot() {
    let mut w = world_at((1280.0, 800.0));
    open_pane(&mut w);
    let before = node(&mut w.rt, "line-notes/pears.md-4");
    comment_on_pears(&mut w, "line-notes/pears.md-4", "  Why this month?  ");
    assert!(!has_key(&mut w.rt, "compose-notes/pears.md"));
    assert!(has_key(&mut w.rt, "changes-comments"));
    assert!(texts(&mut w.rt).iter().any(|t| t == "1 comment"));
    let _ = before;
    assert_eq!(
        count_of(&mut w.rt, "1 comment"),
        2,
        "the file and the foot say it"
    );
    assert!(has_key(&mut w.rt, "changes-send") && has_key(&mut w.rt, "changes-discard"));
    // The list of them is folded away until it is asked for.
    assert!(!shows(&mut w.rt, "Why this month?"));
    press(&mut w, "changes-comments-list/summary");
    assert!(shows(&mut w.rt, "Why this month?"), "trimmed, in the list");
    assert!(texts(&mut w.rt).iter().any(|t| t == "line 3"));
    // A second comment, on lines of the other file.
    press(&mut w, "line-notes/plums.md-2");
    type_into(&mut w, "changes:compose:notes/plums.md", "Any more facts?");
    press(&mut w, "comment-add-notes/plums.md");
    assert_eq!(kept(&mut w.rt).len(), 2);
    assert!(texts(&mut w.rt).iter().any(|t| t == "2 comments"));
}

#[test]
fn remove_takes_one_comment_away_and_discard_all_of_them() {
    let mut w = world_at((1280.0, 800.0));
    open_pane(&mut w);
    comment_on_pears(&mut w, "line-notes/pears.md-4", "First");
    press(&mut w, "line-notes/plums.md-2");
    type_into(&mut w, "changes:compose:notes/plums.md", "Second");
    press(&mut w, "comment-add-notes/plums.md");
    press(&mut w, "changes-comments-list/summary");
    let ids = kept(&mut w.rt);
    assert_eq!(ids.len(), 2);
    let first = ids[0].trim_start_matches("comment-").to_owned();
    press(&mut w, &format!("comment-remove-{first}"));
    assert_eq!(kept(&mut w.rt).len(), 1);
    assert!(!shows(&mut w.rt, "First") && shows(&mut w.rt, "Second"));
    assert!(texts(&mut w.rt).iter().any(|t| t == "1 comment"));
    press(&mut w, "changes-discard");
    assert!(kept(&mut w.rt).is_empty());
    assert!(!has_key(&mut w.rt, "changes-comments"));
    assert!(
        requests_of(&w.service, "prompt").is_empty(),
        "nothing was sent"
    );
}

#[test]
fn send_puts_all_comments_in_one_message_to_the_bot_and_clears_them_when_it_is_in() {
    let mut w = world_at((1280.0, 800.0));
    open_pane(&mut w);
    comment_on_pears(&mut w, "line-notes/pears.md-4", "Why this month?");
    press(&mut w, "line-notes/plums.md-2");
    type_into(&mut w, "changes:compose:notes/plums.md", "Any more facts?");
    press(&mut w, "comment-add-notes/plums.md");
    press(&mut w, "changes-send");
    let sent = w.service.wait_request(|r| {
        r["type"] == "prompt"
            && r["text"]
                .as_str()
                .is_some_and(|t| t.starts_with("Comments on your changes"))
    });
    assert_eq!(
        (sent["bot"].clone(), sent["conversation"].clone()),
        (json!("b1"), json!("c-b1"))
    );
    assert!(sent["nonce"].as_str().is_some_and(|n| !n.is_empty()));
    let text = sent["text"].as_str().unwrap();
    assert!(
        text.starts_with("Comments on your changes (2 comments):\n\n1. notes/pears.md, line 3:\n"),
        "{text}"
    );
    assert!(
        text.contains("+Pick in late September, when the skin turns from green to yellow."),
        "{text}"
    );
    assert!(text.contains("\nWhy this month?"), "{text}");
    assert!(
        text.contains("2. notes/plums.md, line 1:\n")
            || text.contains("2. notes/plums.md, line 2:\n"),
        "{text}"
    );
    assert!(text.ends_with("Any more facts?"), "{text}");
    settle(&mut w.rt, |a| a.state.pages.saves.saved("changes:send"));
    native::window::rest(&mut w.rt);
    assert!(kept(&mut w.rt).is_empty());
    assert!(!has_key(&mut w.rt, "changes-comments"));
    assert!(shows(&mut w.rt, "Sent to the bot."));
    // Writing another comment takes the note away.
    press(&mut w, "line-notes/pears.md-4");
    type_into(&mut w, FIELD, "More");
    press(&mut w, "comment-add-notes/pears.md");
    assert!(!shows(&mut w.rt, "Sent to the bot."));
}

#[test]
fn sending_comments_leaves_the_draft_in_the_box() {
    let mut w = world_at((1280.0, 800.0));
    w.rt.update(|app, _| {
        app.type_composer("A thought");
        app.flush_draft();
    });
    open_pane(&mut w);
    comment_on_pears(&mut w, "line-notes/pears.md-4", "Why this month?");
    press(&mut w, "changes-send");
    settle(&mut w.rt, |a| {
        a.state.pages.saves.saved("changes:send") && a.state.idle()
    });
    // The service drops the draft with the message, and has it again after it.
    w.service
        .change(|d| assert_eq!(d.drafts.get("c-b1").map(String::as_str), Some("A thought")));
    assert_eq!(w.rt.state().text, "A thought");
}

#[test]
fn a_send_the_service_refuses_keeps_the_comments_and_says_why_by_the_button() {
    let mut w = world_at((1280.0, 800.0));
    open_pane(&mut w);
    comment_on_pears(&mut w, "line-notes/pears.md-4", "Why this month?");
    w.service
        .refuse("prompt", "busy", "the bot is still answering");
    press(&mut w, "changes-send");
    settle(&mut w.rt, |a| {
        a.state.pages.saves.error("changes:send").is_some()
    });
    native::window::rest(&mut w.rt);
    assert!(shows(&mut w.rt, "the bot is still answering"));
    assert_eq!(
        kept(&mut w.rt).len() + usize::from(has_key(&mut w.rt, "changes-comments")),
        1
    );
    assert!(!shows(&mut w.rt, "Sent to the bot."));
    assert!(!has_key(&mut w.rt, "error"), "not in the window's banner");
}

#[test]
fn escape_ends_the_box_first_and_the_pane_next() {
    let mut w = world_at((1280.0, 800.0));
    open_pane(&mut w);
    press(&mut w, "line-notes/pears.md-4");
    type_into(&mut w, FIELD, "half a thought");
    escape(&mut w);
    assert!(!has_key(&mut w.rt, "compose-notes/pears.md"));
    assert!(has_key(&mut w.rt, "pane"), "the pane stays");
    assert!(kept(&mut w.rt).is_empty());
    // Cancel does the same, and forgets what was typed.
    press(&mut w, "line-notes/pears.md-4");
    assert_eq!(w.rt.state().forms.value(FIELD, ""), "");
    press(&mut w, "comment-cancel-notes/pears.md");
    assert!(!has_key(&mut w.rt, "compose-notes/pears.md"));
    escape(&mut w);
    assert!(!has_key(&mut w.rt, "pane"));
}

#[test]
fn line_above_and_line_below_widen_what_the_comment_is_about() {
    let mut w = world_at((1280.0, 800.0));
    open_pane(&mut w);
    press(&mut w, "line-notes/pears.md-4");
    assert_eq!(node(&mut w.rt, FIELD)["label"], "Comment on line 3");
    press(&mut w, "comment-below-notes/pears.md");
    assert_eq!(node(&mut w.rt, FIELD)["label"], "Comment on lines 3-4");
    // The line above is the one the bot removed: it is part of what is quoted, not of the numbers.
    press(&mut w, "comment-above-notes/pears.md");
    assert_eq!(node(&mut w.rt, FIELD)["label"], "Comment on lines 3-4");
    press(&mut w, "comment-above-notes/pears.md");
    assert_eq!(node(&mut w.rt, FIELD)["label"], "Comment on lines 2-4");
    type_into(&mut w, FIELD, "Together");
    press(&mut w, "comment-add-notes/pears.md");
    press(&mut w, "changes-send");
    let sent = w.service.wait_request(|r| r["type"] == "prompt");
    let text = sent["text"].as_str().unwrap();
    assert!(text.contains("notes/pears.md, lines 2-4:"), "{text}");
    assert!(
        text.contains("-Pick in late September.\n"),
        "the removed line is quoted: {text}"
    );
}

#[test]
fn dragging_over_the_numbers_of_lines_picks_all_of_them() {
    let mut w = world_at((1280.0, 800.0));
    open_pane(&mut w);
    let a = by_key(&mut w.rt, "line-notes/plums.md-1");
    let b = by_key(&mut w.rt, "line-notes/plums.md-3");
    let (x, y0, y1) = (a.x + a.w / 2.0, a.y + a.h / 2.0, b.y + b.h / 2.0);
    w.rt.pointer_down(x, y0);
    w.rt.pointer_move(x, (y0 + y1) / 2.0);
    w.rt.pointer_move(x, y1);
    w.rt.pointer_up(x, y1);
    native::window::rest(&mut w.rt);
    assert!(has_key(&mut w.rt, "compose-notes/plums.md"));
    assert_eq!(
        node(&mut w.rt, "changes:compose:notes/plums.md")["label"],
        "Comment on lines 1-3"
    );
}

#[test]
fn comments_outlast_the_pane_and_belong_to_their_conversation() {
    let mut w = world_at((1280.0, 800.0));
    open_pane(&mut w);
    comment_on_pears(&mut w, "line-notes/pears.md-4", "Keep me");
    press(&mut w, "pane-close");
    assert!(!has_key(&mut w.rt, "pane"));
    open_pane(&mut w);
    assert!(texts(&mut w.rt).iter().any(|t| t == "1 comment"));
    // Another conversation of the bot has none.
    press(&mut w, "pane-close");
    press(&mut w, "talk-c-b1-pears");
    settle(&mut w.rt, |a| {
        a.state
            .open
            .as_ref()
            .is_some_and(|o| o.conversation.as_deref() == Some("c-b1-pears"))
    });
    native::window::rest(&mut w.rt);
    press(&mut w, "conversation-chip");
    press(&mut w, "foot-changes");
    pane_ready(&mut w);
    assert!(!has_key(&mut w.rt, "changes-comments"));
}

#[test]
fn comments_are_kept_in_a_file_when_the_window_has_a_place_for_them() {
    struct Scratch(std::path::PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let dir =
        Scratch(std::env::temp_dir().join(format!("bate-changes-test-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    let mut w = world_at((1280.0, 800.0));
    let there = dir.0.clone();
    w.rt.update(move |app, _| app.changes.keep_in(there));
    open_pane(&mut w);
    comment_on_pears(&mut w, "line-notes/pears.md-4", "Outlast the window");
    assert_eq!(std::fs::read_dir(&dir.0).expect("a folder").count(), 1);
    drop(w);
    // A new window, as after a restart, has it.
    let mut again = world_at((1280.0, 800.0));
    let there = dir.0.clone();
    again.rt.update(move |app, _| app.changes.keep_in(there));
    open_pane(&mut again);
    assert!(texts(&mut again.rt).iter().any(|t| t == "1 comment"));
    press(&mut again, "changes-discard");
    assert_eq!(
        std::fs::read_dir(&dir.0).expect("a folder").count(),
        0,
        "gone with them"
    );
}

// ---- Pictures ----

/// The pictures of the changes, on the made-up service where Maple wrote files. They need the GPU;
/// the others skip the pictures where there is none.
#[test]
fn the_pictures_of_the_changes() {
    for name in ["changed", "undo", "pane", "overlay"] {
        run_script(
            &format!("changes/{name}"),
            &["--changes", "--snapshots", "tests/snapshots"],
        );
    }
}
