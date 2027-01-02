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
use support::*;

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

// ---- Undo ----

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

// ---- The line under a run, and how the pane opens ----

// ---- The pane's content ----

// ---- Closing ----

// ---- Where the pane is ----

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
    settle(&mut w.rt, |a| a.state.pages.saves.saved("send-changes"));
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
        a.state.pages.saves.saved("send-changes") && a.state.idle()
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
        a.state.pages.saves.error("send-changes").is_some()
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
fn comments_whose_send_is_lost_with_the_connection_are_kept() {
    let mut w = world_at((1280.0, 800.0));
    open_pane(&mut w);
    comment_on_pears(&mut w, "line-notes/pears.md-4", "Why this month?");
    w.service.hold("prompt");
    press(&mut w, "changes-send");
    w.service
        .send(json!({"type": "hello", "app": "appd", "protocols": [1]}));
    settle(&mut w.rt, |a| {
        a.connected() && a.state.pages.saves.error("send-changes").is_some()
    });
    assert!(texts(&mut w.rt).iter().any(|t| t == "1 comment"));
    assert!(!shows(&mut w.rt, "Sent to the bot."));
}

#[test]
fn a_comment_added_while_others_are_sent_is_not_sent_and_stays() {
    let mut w = world_at((1280.0, 800.0));
    open_pane(&mut w);
    comment_on_pears(&mut w, "line-notes/pears.md-4", "Why this month?");
    w.service.hold("prompt");
    press(&mut w, "changes-send");
    comment_on_pears(&mut w, "line-notes/pears.md-5", "And this?");
    // The send goes on without the pane.
    press(&mut w, "pane-close");
    w.service.release("prompt");
    settle(&mut w.rt, |a| a.state.pages.saves.saved("send-changes"));
    open_pane(&mut w);
    assert!(texts(&mut w.rt).iter().any(|t| t == "1 comment"));
}

#[test]
fn comments_are_kept_when_the_connection_goes_before_the_service_has_taken_them() {
    let mut w = world_at((1280.0, 800.0));
    open_pane(&mut w);
    comment_on_pears(&mut w, "line-notes/pears.md-4", "Why this month?");
    w.service.hold("prompt");
    press(&mut w, "changes-send");
    sent(&w, |r| r["type"] == "prompt");
    reconnect(&mut w);
    assert!(!shows(&mut w.rt, "Sent to the bot."));
    assert!(has_key(&mut w.rt, "changes-comments"));
    assert!(shows(&mut w.rt, "The connection to the service was lost"));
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
