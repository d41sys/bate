//! End-to-end native window tests for Wave 2A chat, steering, undo, context, draft, queue,
//! export, and filmstrip controls.

#![cfg(feature = "gui")]

mod support;

use native::app::{App, COMPOSER, picture_now};
use native::bridge::Bridge;
use native::fixture::{Data, Fixture};
use native::window::{picture_ready, runtime, settle};
use native::zone::Zone;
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

#[test]
fn plan_mode_toggle_sends_mode_plan_on_prompt_and_clears_when_toggled_off() {
    let mut w = opened("b1");
    assert!(!w.rt.state().plan_mode && !has_key(&mut w.rt, "plan-mode-toggle"));
    // It is one of the choices of the `+`, and a chip in the box while it is on.
    press(&mut w, "attach");
    press(&mut w, "add-menu:6");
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
fn a_conversation_is_deleted_only_when_the_question_is_answered_with_delete() {
    let mut w = opened("b1");
    let open = |w: &World| {
        let open = w.rt.state().state.open.as_ref().unwrap();
        open.conversation.clone().unwrap()
    };
    let first = open(&w);
    let ask = |w: &mut World| {
        press(w, "conversation-chip");
        press(w, &format!("talk-more-{first}"));
        press(w, &format!("talk-delete-{first}"));
        native::window::rest(&mut w.rt);
        assert!(has_key(&mut w.rt, "conversation-delete-go"));
    };
    // A stray Enter closes the question and deletes nothing.
    ask(&mut w);
    assert!(w.rt.key_down(&KeyEvent::new("Enter")));
    native::window::rest(&mut w.rt);
    assert!(!has_key(&mut w.rt, "conversation-delete-go"));
    assert!(requests_of(&w.service, "delete_conversation").is_empty());

    ask(&mut w);
    press(&mut w, "conversation-delete-go");
    let sent = w
        .service
        .wait_request(|r| r["type"] == "delete_conversation");
    assert_eq!(
        (&sent["bot"], &sent["conversation"]),
        (&"b1".into(), &first.as_str().into())
    );
    // The window goes to one that is there, and the question is over.
    let gone = first.clone();
    settle(&mut w.rt, move |a| {
        a.state.idle()
            && a.deleting.is_none()
            && (a.state.open.as_ref()).is_some_and(|o| o.conversation.as_ref() != Some(&gone))
    });
    let now = open(&w);
    assert!(w.rt.state().state.conversations.iter().any(|c| c.id == now));
}

#[test]
fn a_delete_that_left_something_says_so_and_cannot_be_asked_for_again() {
    let mut w = opened("b1");
    w.service.refuse(
        "delete_conversation",
        "not_all_deleted",
        "/Users/sam/Library/Application Support/Bate/bots/b1/.agentcore/sessions/3f2a9c51.jsonl was not removed: Permission denied (os error 13)",
    );
    w.service.hold("delete_conversation");
    press(&mut w, "conversation-chip");
    press(&mut w, "talk-more-c-b1-plums");
    press(&mut w, "talk-delete-c-b1-plums");
    press(&mut w, "conversation-delete-go");
    native::window::rest(&mut w.rt);
    // It is on its way: a second press asks for nothing.
    assert!(shows(&mut w.rt, "Deleting…") && !shows(&mut w.rt, "Cancel"));
    w.rt.press_key("conversation-delete-go");
    w.service.release("delete_conversation");
    settle(&mut w.rt, |a| a.state.idle());
    native::window::rest(&mut w.rt);
    assert!(shows(&mut w.rt, "The conversation is deleted") && shows(&mut w.rt, "Close"));
    assert!(!has_key(&mut w.rt, "conversation-delete-go"));
    assert_eq!(requests_of(&w.service, "delete_conversation").len(), 1);
    press(&mut w, "conversation-delete-cancel");
    assert!(w.rt.state().deleting.is_none());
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
fn the_first_model_picked_for_a_bot_without_one_is_the_bots_and_the_next_the_conversations() {
    let mut data = Data::sample();
    let row = data.bots[0].as_object_mut().unwrap();
    row.remove("model");
    row.insert("needsModel".into(), true.into());
    let mut w = world_with(data, "b1");
    let mut pick = |model: &str| {
        press(&mut w, "model-chip");
        press(&mut w, &format!("model-{model}"));
        let asked = (w.service).wait_request(|r| r["type"] == "set_model" && r["model"] == model);
        assert_eq!(asked["bot"], "b1");
        let picked = model.to_owned();
        settle(&mut w.rt, move |a| {
            a.shown_model().model == picked && a.state.idle()
        });
        native::window::rest(&mut w.rt);
        asked["conversation"].as_str().map(str::to_owned)
    };
    // Else its routines and chat apps would still have none.
    assert_eq!(pick("model-one"), None);
    assert!(pick("model-two").is_some());
}
