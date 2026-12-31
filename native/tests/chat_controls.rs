//! End-to-end native window tests for Wave 2A chat, steering, undo, context, draft, queue,
//! export, and filmstrip controls.

#![cfg(feature = "gui")]

mod support;

use native::app::{App, COMPOSER, picture_now};
use native::bridge::Bridge;
use native::fixture::{Data, Fixture};
use native::window::{picture_ready, runtime, settle};
use native::zone::Zone;
use serde_json::{Value, json};
use support::{World, has_key, opened, press, requests_of, shows};
use weft::KeyEvent;

fn world_with(data: Data, bot: &str) -> World {
    let service = Fixture::start(data);
    let bridge = Bridge::start(service.socket().to_path_buf());
    let app = App::new(bridge, Zone::Fixed(0), Some(picture_now()), Some(bot));
    let mut rt = runtime(app, (1180.0, 760.0), 1.0, false);
    settle(&mut rt, picture_ready);
    rt.finish_rows();
    World { rt, service }
}

fn find_key<'a>(node: &'a Value, key: &str) -> Option<&'a Value> {
    if node.get("key").and_then(Value::as_str) == Some(key) {
        return Some(node);
    }
    node.get("children")
        .and_then(Value::as_array)?
        .iter()
        .find_map(|c| find_key(c, key))
}

#[test]
fn focusing_a_conversation_sends_mark_seen() {
    let w = opened("b1");
    let seen = w.service.wait_request(|r| r["type"] == "mark_seen");
    assert_eq!(seen["bot"], "b1");
    assert_eq!(seen["conversation"], "c-b1");
}

#[test]
fn a_picture_of_a_window_is_picked_in_the_plus_menu_and_goes_with_the_message() {
    let mut w = opened("b1");
    press(&mut w, "attach");
    press(&mut w, "add-menu:1");
    w.service.wait_request(|r| r["type"] == "list_windows");
    settle(&mut w.rt, |a| a.state.idle());
    w.rt.finish_rows();
    assert!(shows(&mut w.rt, "The whole screen"));
    // A long title is cut; a window with none is its app.
    assert!(shows(
        &mut w.rt,
        "Safari: Frost dates for the valley and what to c…"
    ));
    assert!(shows(&mut w.rt, "Finder"));
    press(&mut w, "picture-menu:2");
    let taken = w.service.wait_request(|r| r["type"] == "take_picture");
    assert_eq!(
        (&taken["bot"], &taken["window"]),
        (&json!("b1"), &json!(41))
    );
    settle(&mut w.rt, |a| {
        a.state.idle() && a.state.files.iter().all(|f| f.path.is_some())
    });
    w.rt.finish_rows();
    assert!(shows(&mut w.rt, "Picture of Notes: Plum jam, the slow way"));
    // The list is shut, and the person goes on writing.
    native::window::rest(&mut w.rt);
    assert!(!has_key(&mut w.rt, "picture-menu"));
    assert!(w.rt.type_text("What is wrong here?"));
    assert!(w.rt.key_down(&KeyEvent::new("Enter")));
    let sent = w.service.wait_request(|r| r["type"] == "prompt");
    let text = sent["text"].as_str().unwrap();
    assert!(
        text.contains("What is wrong here?") && text.contains("- attachments/screenshot-1.png")
    );

    // One that cannot be taken says why, in its place.
    w.service.refuse(
        "take_picture",
        "helper_failed",
        "Bate Helper is not allowed to record the screen.",
    );
    press(&mut w, "attach");
    press(&mut w, "add-menu:1");
    settle(&mut w.rt, |a| a.state.idle());
    w.rt.finish_rows();
    press(&mut w, "picture-menu:0");
    settle(&mut w.rt, |a| {
        a.state.files.iter().any(|f| f.error.is_some())
    });
    w.rt.finish_rows();
    assert!(shows(&mut w.rt, "Picture of the screen"));
    assert!(shows(&mut w.rt, "not allowed to record the screen"));
}

#[test]
fn plan_mode_toggle_sends_mode_plan_on_prompt_and_clears_when_toggled_off() {
    let mut w = opened("b1");
    assert!(!w.rt.state().plan_mode && !has_key(&mut w.rt, "plan-mode-toggle"));
    // It is one of the choices of the `+`, and a chip in the box while it is on.
    press(&mut w, "attach");
    press(&mut w, "add-menu:4");
    assert!(w.rt.state().plan_mode && has_key(&mut w.rt, "plan-mode-toggle"));
    native::window::rest(&mut w.rt);

    assert!(w.rt.focus(COMPOSER));
    assert!(w.rt.type_text("Draft a migration plan"));
    assert!(w.rt.key_down(&KeyEvent::new("Enter")));
    let plan_req = w
        .service
        .wait_request(|r| r["type"] == "prompt" && r["text"] == "Draft a migration plan");
    assert_eq!(plan_req["mode"], "plan");

    assert!(w.rt.press_key("plan-mode-toggle"));
    assert!(!w.rt.state().plan_mode);
    assert!(w.rt.focus(COMPOSER));
    assert!(w.rt.type_text("Run the migration"));
    assert!(w.rt.key_down(&KeyEvent::new("Enter")));
    let act_req = w
        .service
        .wait_request(|r| r["type"] == "prompt" && r["text"] == "Run the migration");
    assert!(act_req.get("mode").is_none());
}

#[test]
fn ephemeral_conversation_shows_banner_and_promote_clears_it() {
    let mut w = opened("b1");
    assert!(w.rt.press_key("conversation-chip"));
    native::window::rest(&mut w.rt);
    assert!(w.rt.press_key("foot-new-ephemeral"));
    let created = w
        .service
        .wait_request(|r| r["type"] == "new_conversation" && r["ephemeral"] == true);
    assert_eq!(created["bot"], "b1");

    settle(&mut w.rt, |a| {
        a.open_conversation_meta().is_some_and(|c| c.ephemeral) && a.state.idle()
    });
    native::window::rest(&mut w.rt);
    assert!(shows(&mut w.rt, "Temporary conversation"));
    assert!(shows(&mut w.rt, "Keep conversation"));

    assert!(w.rt.press_key("promote-conversation"));
    let promoted = w
        .service
        .wait_request(|r| r["type"] == "promote_conversation");
    assert_eq!(promoted["bot"], "b1");
    assert_eq!(promoted["conversation"], "c-b1-ephemeral");

    settle(&mut w.rt, |a| {
        a.open_conversation_meta().is_some_and(|c| !c.ephemeral) && a.state.idle()
    });
    native::window::rest(&mut w.rt);
    assert!(!shows(&mut w.rt, "Temporary conversation"));
}

#[test]
fn context_inspector_popover_loads_and_renders_breakdown() {
    let mut w = opened("b1");
    assert!(w.rt.press_key("meter"));
    let req = w.service.wait_request(|r| r["type"] == "context_report");
    assert_eq!(req["bot"], "b1");
    assert_eq!(req["conversation"], "c-b1");

    settle(&mut w.rt, |a| {
        a.state.context_report.is_some() && !a.state.context_report_loading
    });
    native::window::rest(&mut w.rt);
    assert!(shows(&mut w.rt, "Context window"));
    assert!(shows(&mut w.rt, "System instructions"));
    assert!(shows(&mut w.rt, "Memory"));
    assert!(shows(&mut w.rt, "Skills"));
    assert!(shows(&mut w.rt, "History"));
    assert!(shows(&mut w.rt, "Input room"));
}

#[test]
fn turn_batch_undo_previews_files_and_supports_normal_and_forced_undo() {
    let mut w = world_with(Data::with_changes(), "b1");

    // Clean turn (`n2` / run-19): preview has `canUndo: true`, confirm runs `undo_turn` without force.
    assert!(w.rt.press_key("turn-undo-19"));
    let preview = w
        .service
        .wait_request(|r| r["type"] == "preview_undo_turn" && r["turnId"] == "n2");
    assert_eq!(preview["bot"], "b1");

    settle(&mut w.rt, |a| {
        a.state.idle() && a.state.pages.get("turn-undo:preview").is_some()
    });
    native::window::rest(&mut w.rt);
    assert!(shows(&mut w.rt, "Undo turn changes"));
    assert!(shows(&mut w.rt, "notes/plums.md"));

    assert!(w.rt.press_key("turn-undo-confirm"));
    let undo = w
        .service
        .wait_request(|r| r["type"] == "undo_turn" && r["turnId"] == "n2");
    assert_eq!(undo["bot"], "b1");
    assert!(undo.get("force").is_none());

    settle(&mut w.rt, |a| a.state.idle());
    native::window::rest(&mut w.rt);
    assert!(shows(&mut w.rt, "Undid 1 file from that turn."));

    // Conflicting turn (`n3` / run-26): preview has `canUndo: false`, UI offers Undo anyway (`force: true`).
    assert!(w.rt.press_key("turn-undo-26"));
    let conflict_preview = w
        .service
        .wait_request(|r| r["type"] == "preview_undo_turn" && r["turnId"] == "n3");
    assert_eq!(conflict_preview["bot"], "b1");
    settle(&mut w.rt, |a| a.state.idle());
    native::window::rest(&mut w.rt);
    assert!(shows(&mut w.rt, "notes/index.md"));
    assert!(shows(&mut w.rt, "Undo anyway"));

    assert!(w.rt.press_key("turn-undo-force"));
    let forced = w
        .service
        .wait_request(|r| r["type"] == "undo_turn" && r["turnId"] == "n3");
    assert_eq!(forced["force"], true);
}

#[test]
fn rewind_keep_lesson_checkbox_sends_keep_lesson_true() {
    let mut w = opened("b1");
    let tree = w.rt.tree();
    // Press Edit on the second prompt (`n2`, id 17 in Data::sample).
    let edit_key = find_key(&tree, "edit-17")
        .map(|_| "edit-17")
        .expect("edit button for second message");
    assert!(w.rt.press_key(edit_key));
    native::window::rest(&mut w.rt);
    assert!(shows(&mut w.rt, "Keep lesson"));
    assert!(w.rt.press_key("editing-keep-lesson"));
    assert!(w.rt.state().rewind_keep_lesson);

    assert!(w.rt.key_down(&KeyEvent::new("Enter")));
    let rewind = w.service.wait_request(|r| r["type"] == "rewind");
    assert_eq!(rewind["entry"], "n2");
    assert_eq!(rewind["fork"], false);
    assert_eq!(rewind["keepLesson"], true);
}

#[test]
fn draft_sync_hydrates_on_open_and_flushes_on_conversation_switch() {
    let mut data = Data::sample();
    data.drafts
        .insert("c-b1".into(), "Saved draft for orchard".into());
    let mut w = world_with(data, "b1");
    assert_eq!(w.rt.state().text, "Saved draft for orchard");

    assert!(w.rt.focus(COMPOSER));
    assert!(w.rt.type_text(" + updated"));
    assert_eq!(w.rt.state().text, "Saved draft for orchard + updated");

    // Switching conversations flushes the unsent draft immediately without spamming.
    assert!(w.rt.press_key("talk-c-b1-plums"));
    let save = w.service.wait_request(|r| r["type"] == "set_draft");
    assert_eq!(save["bot"], "b1");
    assert_eq!(save["conversation"], "c-b1");
    assert_eq!(save["text"], "Saved draft for orchard + updated");
}

#[test]
fn a_draft_is_saved_once_when_typing_pauses() {
    let mut w = world_with(Data::sample(), "b1");
    assert!(w.rt.focus(COMPOSER));
    for word in ["one", " two", " three"] {
        assert!(w.rt.type_text(word));
        w.rt.run_proxied();
        w.rt.advance(0.3);
    }
    assert!(requests_of(&w.service, "set_draft").is_empty());
    w.rt.advance(0.16);
    settle(&mut w.rt, |a| a.state.idle());
    let saved = requests_of(&w.service, "set_draft");
    assert_eq!(saved.len(), 1, "{saved:?}");
    assert_eq!(saved[0]["text"], "one two three");
}

#[test]
fn queue_paused_banner_shows_and_resume_queue_clears_it() {
    let mut data = Data::sample();
    data.queue_paused.insert("b2".into(), true);
    let mut w = world_with(data, "b2");
    assert!(w.rt.state().state.queue_paused);
    assert!(shows(
        &mut w.rt,
        "Queue paused. Waiting prompts go when you resume."
    ));
    assert!(shows(&mut w.rt, "Resume queue"));

    assert!(w.rt.press_key("resume-queue"));
    let req = w.service.wait_request(|r| r["type"] == "resume_queue");
    assert_eq!(req["bot"], "b2");

    settle(&mut w.rt, |a| !a.state.queue_paused && a.state.idle());
    native::window::rest(&mut w.rt);
    assert!(!shows(
        &mut w.rt,
        "Queue paused. Waiting prompts go when you resume."
    ));
}

#[test]
fn export_options_popover_sends_format_and_flags() {
    let mut w = opened("b1");
    assert!(w.rt.press_key("conversation-chip"));
    native::window::rest(&mut w.rt);
    assert!(w.rt.press_key("foot-export"));
    native::window::rest(&mut w.rt);
    assert!(shows(&mut w.rt, "Export conversation"));

    assert!(w.rt.press_key("export-format:1"));
    assert!(w.rt.press_key("export-include-tools"));
    assert!(w.rt.press_key("export-include-thinking"));
    assert!(w.rt.press_key("export-confirm"));

    let export = w.service.wait_request(|r| r["type"] == "export_chat");
    assert_eq!(export["bot"], "b1");
    assert_eq!(export["conversation"], "c-b1");
    assert_eq!(export["format"], "json");
    assert_eq!(export["includeTools"], false);
    assert_eq!(export["includeThinking"], true);

    settle(&mut w.rt, |a| a.state.saved.is_some());
    native::window::rest(&mut w.rt);
    assert!(shows(&mut w.rt, "/exports/c-b1.json"));
}

#[test]
fn filmstrip_mounts_in_conversation_fetches_frames_and_scrubs() {
    let mut data = Data::sample();
    data.step_frames.insert(
        "b1".into(),
        vec![
            json!({
                "id": "frame-1",
                "stepIndex": 0,
                "label": "Browser: Orchard Home",
                "mime": "image/png",
                "bytes": 2048,
                "sha256": "abcdef0123456789",
                "atMs": 1_700_000_000_000u64
            }),
            json!({
                "id": "frame-2",
                "stepIndex": 1,
                "label": "Browser: Harvest Form",
                "mime": "image/png",
                "bytes": 4096,
                "sha256": "1234567890abcdef",
                "atMs": 1_700_000_005_000u64
            }),
        ],
    );
    let mut w = world_with(data, "b1");

    assert!(w.rt.press_key("conversation-chip"));
    native::window::rest(&mut w.rt);
    assert!(w.rt.press_key("foot-filmstrip"));

    let listed = w.service.wait_request(|r| r["type"] == "list_step_frames");
    assert_eq!(listed["bot"], "b1");
    assert_eq!(listed["conversation"], "c-b1");

    settle(&mut w.rt, |a| {
        a.filmstrip.payload.is_some() && a.state.idle()
    });
    let fetched = w
        .service
        .wait_request(|r| r["type"] == "get_step_frame" && r["frameId"] == "frame-1");
    assert_eq!(fetched["bot"], "b1");
    native::window::rest(&mut w.rt);
    assert!(shows(&mut w.rt, "Step filmstrip"));
    assert!(shows(&mut w.rt, "1 / 2"));
    assert!(shows(&mut w.rt, "Browser: Orchard Home"));
    assert!(w.rt.state().filmstrip.picture.is_some());

    // Scrub forward to frame-2.
    assert!(w.rt.press_key("filmstrip-next"));
    let fetched2 = w
        .service
        .wait_request(|r| r["type"] == "get_step_frame" && r["frameId"] == "frame-2");
    assert_eq!(fetched2["bot"], "b1");
    settle(&mut w.rt, |a| {
        a.filmstrip.selected.as_deref() == Some("frame-2")
            && a.filmstrip.payload.is_some()
            && a.state.idle()
    });
    native::window::rest(&mut w.rt);
    assert!(shows(&mut w.rt, "2 / 2"));
    assert!(shows(&mut w.rt, "Browser: Harvest Form"));

    // Close filmstrip.
    assert!(w.rt.press_key("filmstrip-close"));
    native::window::rest(&mut w.rt);
    assert!(!w.rt.state().filmstrip.open);
    assert!(!shows(&mut w.rt, "Step filmstrip"));
}
