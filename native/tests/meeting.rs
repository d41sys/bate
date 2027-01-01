//! A meeting is recorded by a made-up recorder: where its file is at each step, and that none is
//! lost or sent without the person.

mod support;

use native::app::{App, COMPOSER, NOTES_REQUEST, SEND};
use native::meeting::{
    self, DELETE, DISCARD, End, Event, Helper, MadeUp, OFFER, Recorder, SIGN, START, STOP, SYSTEM,
    USE,
};
use native::notify::Recorder as Recorded;
use native::window::{rest, settle};
use std::fs::{self, File};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use support::*;

/// `b1`'s conversation, and a recorder in place of the Mac's. The folder goes with the service's.
fn with(recorder: &MadeUp) -> (World, PathBuf) {
    let mut w = opened("b1");
    let home = w.service.socket().with_file_name("window");
    w.rt.update(|app, _| meeting::install(app, Some(Arc::new(recorder.clone())), &home));
    (w, home)
}

fn start(w: &mut World) {
    w.rt.update(|app, _| meeting::ask(app));
    rest(&mut w.rt);
    press(w, START);
}

/// The recordings that the person's own folder has.
fn kept(home: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, out);
            } else {
                out.push(path);
            }
        }
    }
    let mut out = Vec::new();
    walk(&home.join("recordings"), &mut out);
    out
}

fn attached(app: &App) -> bool {
    app.state.files.len() == 1 && app.state.files[0].path.is_some() && app.state.idle()
}

#[test]
fn stop_puts_the_recording_in_the_box_and_only_sending_it_lets_the_own_copy_go() {
    let recorder = MadeUp::default();
    let (mut w, home) = with(&recorder);
    start(&mut w);
    assert_eq!(
        recorder.starts(),
        [false],
        "the Mac's sound is not chosen for the person"
    );
    recorder.says(Event::Started);
    recorder.says(Event::Time(754));
    w.rt.run_proxied();
    rest(&mut w.rt);
    assert!(shows(&mut w.rt, "12:34"));
    let file = kept(&home).remove(0);
    let mode = fs::metadata(&file).unwrap().permissions().mode();
    assert_eq!(mode & 0o077, 0, "only the person can read it");

    press(&mut w, STOP);
    settle(&mut w.rt, attached);
    rest(&mut w.rt);
    assert!(!has_key(&mut w.rt, SIGN));
    assert_eq!(w.rt.state().text, NOTES_REQUEST);
    assert!(
        requests_of(&w.service, "prompt").is_empty(),
        "the person sends it"
    );
    assert!(file.exists());

    w.service.hold("prompt");
    press(&mut w, SEND);
    let prompt = sent(&w, |r| r["type"] == "prompt");
    assert!(
        prompt["text"]
            .as_str()
            .unwrap()
            .contains("attachments/meeting-")
    );
    rest(&mut w.rt);
    assert!(file.exists(), "the service has not taken the message yet");
    assert!(!has_key(&mut w.rt, OFFER));
    w.service.release("prompt");
    settle(&mut w.rt, |a| a.state.idle() && a.state.sending.is_empty());
    rest(&mut w.rt);
    assert!(kept(&home).is_empty());
}

/// A recording that stopped is in the message box.
fn recorded(w: &mut World) {
    start(w);
    press(w, STOP);
    settle(&mut w.rt, attached);
    rest(&mut w.rt);
}

#[test]
fn a_message_taken_out_of_the_queue_gives_its_recording_back() {
    let (mut w, home) = with(&MadeUp::default());
    w.service.say(
        "b1",
        serde_json::json!({"type": "turn_start", "nonce": "busy"}),
    );
    settle(&mut w.rt, |a| a.working());
    recorded(&mut w);
    press(&mut w, SEND);
    settle(&mut w.rt, |a| a.state.idle() && a.state.queue.len() == 1);
    rest(&mut w.rt);
    assert_eq!(kept(&home).len(), 1);
    assert!(
        !has_key(&mut w.rt, OFFER),
        "a message that waits has it: {:?}",
        texts(&mut w.rt)
    );
    let nonce = w.rt.state().state.queue[0].nonce.clone();
    w.rt.update(|app, _| app.remove_queued(&nonce));
    settle(&mut w.rt, |a| a.state.idle() && a.state.queue.is_empty());
    rest(&mut w.rt);
    press(&mut w, USE);
    settle(&mut w.rt, attached);
    assert_eq!(kept(&home).len(), 1);
}

#[test]
fn a_recording_whose_conversation_goes_while_it_waits_is_offered_in_another() {
    let (mut w, home) = with(&MadeUp::default());
    w.service.say(
        "b1",
        serde_json::json!({"type": "turn_start", "nonce": "busy"}),
    );
    settle(&mut w.rt, |a| a.working());
    recorded(&mut w);
    press(&mut w, SEND);
    settle(&mut w.rt, |a| a.state.idle() && a.state.queue.len() == 1);
    let (first, other) = {
        let state = &w.rt.state().state;
        let first = state.open.as_ref().unwrap().conversation.clone().unwrap();
        let mut all = state.conversations.iter();
        let other = all.find(|c| c.id != first).unwrap().id.clone();
        (first, other)
    };
    w.rt.update(|app, _| app.open_conversation("b1", &other));
    settle(&mut w.rt, |a| a.state.loaded && a.state.idle());
    rest(&mut w.rt);
    assert!(!has_key(&mut w.rt, OFFER), "its message still waits");
    w.rt.update(|app, _| {
        let all = &app.state.conversations;
        let gone = all.iter().find(|c| c.id == first).unwrap().clone();
        native::conversation_delete::ask(app, &gone);
    });
    rest(&mut w.rt);
    press(&mut w, "conversation-delete-go");
    settle(&mut w.rt, |a| {
        a.state.idle() && a.state.conversations.iter().all(|c| c.id != first)
    });
    rest(&mut w.rt);
    assert_eq!(kept(&home).len(), 1);
    press(&mut w, USE);
    settle(&mut w.rt, attached);
    assert_eq!(kept(&home).len(), 1);
}

#[test]
fn a_recording_sent_in_another_conversation_is_not_offered_in_the_first() {
    let (mut w, home) = with(&MadeUp::default());
    recorded(&mut w);
    let (first, other) = {
        let state = &w.rt.state().state;
        let first = state.open.as_ref().unwrap().conversation.clone().unwrap();
        let mut all = state.conversations.iter();
        let other = all.find(|c| c.id != first).unwrap().id.clone();
        (first, other)
    };
    let open = |w: &mut World, id: &str| {
        w.rt.update(|app, _| app.open_conversation("b1", id));
        settle(&mut w.rt, |a| {
            let open = a
                .state
                .open
                .as_ref()
                .and_then(|o| o.conversation.as_deref());
            open == Some(id) && a.state.loaded && a.state.idle()
        });
        rest(&mut w.rt);
    };
    open(&mut w, &other);
    assert!(attached(w.rt.state()), "the files stay with the bot");
    w.rt.update(|app, _| app.type_composer(NOTES_REQUEST));
    rest(&mut w.rt);
    w.service.hold("prompt");
    press(&mut w, SEND);
    let prompt = sent(&w, |r| r["type"] == "prompt");
    assert_eq!(prompt["conversation"], other.as_str());
    let file = kept(&home).remove(0);
    assert!(file.starts_with(home.join("recordings/b1").join(&other)));
    w.service.release("prompt");
    settle(&mut w.rt, |a| a.state.idle());
    open(&mut w, &first);
    assert!(!has_key(&mut w.rt, OFFER), "{:?}", texts(&mut w.rt));
    assert!(requests_of(&w.service, "delete_recording").is_empty());
}

#[test]
fn a_chip_taken_out_of_one_window_leaves_the_copy_that_another_has_sent() {
    let (mut one, _) = with(&MadeUp::default());
    recorded(&mut one);
    let mut two = opened("b1");
    let shared = one.rt.state().meeting.shared.clone();
    two.rt.update(|app, _| app.meeting.shared = shared);
    rest(&mut two.rt);
    press(&mut two, USE);
    settle(&mut two.rt, attached);
    let before = requests_of(&two.service, "delete_recording").len();
    one.service.hold("prompt");
    press(&mut one, SEND);
    sent(&one, |r| r["type"] == "prompt");
    two.rt.update(|app, _| {
        meeting::follow(app);
        let id = app.state.files[0].id;
        app.state.remove_file(id);
        meeting::follow(app);
    });
    settle(&mut two.rt, |a| a.state.idle());
    assert_eq!(requests_of(&two.service, "delete_recording").len(), before);
    one.service.release("prompt");
}

#[test]
fn a_recording_used_in_another_window_leaves_the_first_and_is_never_lost() {
    let (mut one, home) = with(&MadeUp::default());
    recorded(&mut one);
    let conversation = {
        let open = one.rt.state().state.open.as_ref().unwrap();
        open.conversation.clone().unwrap()
    };
    // Another window of the program, on the same service.
    let sibling = one.rt.state().sibling();
    let mut two = native::window::runtime(sibling, (1180.0, 760.0), 1.0, false);
    settle(&mut two, |a| {
        a.connected() && !a.state.bots.is_empty() && a.state.idle()
    });
    two.update(|app, _| app.open_conversation("b1", &conversation));
    settle(&mut two, |a| a.state.loaded && a.state.idle());
    rest(&mut two);
    assert!(two.press_key(USE));
    settle(&mut two, attached);
    one.rt.run_proxied();
    rest(&mut one.rt);
    assert!(
        one.rt.state().state.files.is_empty(),
        "one window has it at a time"
    );
    let deleted = requests_of(&one.service, "delete_recording").len();
    one.rt.update(|app, _| meeting::follow(app));
    settle(&mut one.rt, |a| a.state.idle());
    assert_eq!(
        requests_of(&one.service, "delete_recording").len(),
        deleted,
        "the other window needs the copy"
    );
    two.update(|app, _| {
        let id = app.state.files[0].id;
        app.state.remove_file(id);
        meeting::follow(app);
    });
    settle(&mut two, |a| a.state.idle());
    assert_eq!(kept(&home).len(), 1);
}

#[test]
fn a_message_whose_copy_is_gone_does_not_take_the_persons_own() {
    let (mut w, home) = with(&MadeUp::default());
    recorded(&mut w);
    w.service
        .answer("list_recordings", serde_json::json!({"recordings": []}));
    press(&mut w, SEND);
    sent(&w, |r| r["type"] == "prompt");
    settle(&mut w.rt, |a| a.state.idle() && a.state.sending.is_empty());
    rest(&mut w.rt);
    assert_eq!(kept(&home).len(), 1);
    assert!(has_key(&mut w.rt, OFFER));
}

#[test]
fn a_refused_message_keeps_the_recording_and_offers_it_when_it_is_taken_out() {
    let (mut w, home) = with(&MadeUp::default());
    // In one part, and where the service puts the files of a bot with no project.
    w.service.answer_with("attach", |_, r| {
        let name = r["name"].as_str().unwrap();
        serde_json::json!({"path": format!("attachments/{name}")})
    });
    recorded(&mut w);
    w.service.refuse("prompt", "paused", "The bot is paused.");
    press(&mut w, SEND);
    settle(&mut w.rt, |a| a.state.idle() && a.state.files.len() == 1);
    rest(&mut w.rt);
    assert!(!has_key(&mut w.rt, OFFER), "it is in the box again");
    w.rt.update(|app, _| {
        let id = app.state.files[0].id;
        app.state.remove_file(id);
        meeting::follow(app);
    });
    rest(&mut w.rt);
    assert!(has_key(&mut w.rt, OFFER));
    assert_eq!(kept(&home).len(), 1);
}

#[test]
fn every_end_that_was_not_asked_for_is_notified_and_so_is_a_lost_microphone() {
    for end in [
        End::Limit,
        End::Refused,
        End::NoMicrophone,
        End::Full,
        End::Lost,
        End::Done,
    ] {
        let recorder = MadeUp::default();
        let (mut w, _) = with(&recorder);
        let notes = Recorded::default();
        w.rt.update(|app, _| {
            app.shell.active = true;
            app.shell.notifier = Box::new(notes.clone());
        });
        start(&mut w);
        recorder.says(Event::Started);
        recorder.says(Event::Microphone { lost: true });
        w.rt.run_proxied();
        assert_eq!(notes.posts().len(), 1);
        recorder.says(Event::Microphone { lost: false });
        recorder.ends(end, b"sound");
        w.rt.run_proxied();
        let more = usize::from(end != End::Done);
        assert_eq!(notes.posts().len(), 1 + more, "{end:?}");
    }
}

#[test]
fn a_recording_of_a_deleted_bot_goes_with_the_bot_that_gets_it() {
    let mut w = opened("b1");
    let home = w.service.socket().with_file_name("window");
    let dir = home.join("recordings/gone/c-gone");
    fs::create_dir_all(&dir).unwrap();
    let name = "meeting-2026-11-30-101500.aac";
    fs::write(dir.join(name), b"sound").unwrap();
    w.rt.update(|app, _| meeting::install(app, None, &home));
    rest(&mut w.rt);
    press(&mut w, USE);
    settle(&mut w.rt, attached);
    rest(&mut w.rt);
    let file = kept(&home).remove(0);
    assert!(
        file.starts_with(home.join("recordings/b1")),
        "a restart knows who has it: {file:?}"
    );
    // As after a restart before it was sent: the copy goes before it is deleted for good.
    w.rt.update(|app, _| {
        app.state.files.clear();
        meeting::install(app, None, &home);
        meeting::follow(app);
    });
    settle(&mut w.rt, |a| a.state.idle());
    rest(&mut w.rt);
    press(&mut w, DISCARD);
    press(&mut w, DISCARD);
    settle(&mut w.rt, |a| a.state.idle());
    assert!(kept(&home).is_empty());
    let deleted = requests_of(&w.service, "delete_recording");
    assert!(!deleted.is_empty());
    assert!(
        deleted
            .iter()
            .all(|r| r["bot"] == "b1" && r["name"] == name)
    );
}

#[test]
fn quitting_while_a_meeting_is_recorded_is_asked_first() {
    let (mut w, home) = with(&MadeUp::default());
    assert!(w.rt.quit_for(weft::QuitReason::User));
    start(&mut w);
    assert!(w.rt.quit_for(weft::QuitReason::Shutdown));
    assert!(!w.rt.quit_for(weft::QuitReason::User));
    rest(&mut w.rt);
    press(&mut w, meeting::QUIT_STAY);
    assert!(has_key(&mut w.rt, SIGN));
    assert!(!w.rt.quit_for(weft::QuitReason::User));
    rest(&mut w.rt);
    press(&mut w, meeting::QUIT_SURE);
    assert!(w.rt.quit_for(weft::QuitReason::User));
    assert_eq!(kept(&home).len(), 1);
}

#[test]
fn at_the_limit_it_is_said_and_the_recording_is_attached() {
    let recorder = MadeUp::default();
    let (mut w, _) = with(&recorder);
    start(&mut w);
    recorder.says(Event::Started);
    recorder.says(Event::Time(13_790));
    recorder.says(Event::Ending(600));
    w.rt.run_proxied();
    rest(&mut w.rt);
    assert!(shows(&mut w.rt, "in 10 minutes"));
    recorder.ends(End::Limit, b"sound");
    settle(&mut w.rt, attached);
    rest(&mut w.rt);
    assert!(shows(&mut w.rt, "stopped by itself"));
}

#[test]
fn a_recording_left_by_a_crash_is_offered_in_its_conversation() {
    let mut w = opened("b1");
    let home = w.service.socket().with_file_name("window");
    let conversation = {
        let open = w.rt.state().state.open.as_ref().unwrap();
        open.conversation.clone().unwrap()
    };
    let dir = home.join("recordings/b1").join(conversation);
    fs::create_dir_all(&dir).unwrap();
    let left = dir.join("meeting-2026-11-30-101500.aac");
    fs::write(&left, b"sound").unwrap();
    // One that never began, and a file that is no recording of Bate's.
    fs::write(dir.join("meeting-2026-11-30-090000.aac"), b"").unwrap();
    fs::write(dir.join("other.aac"), b"sound").unwrap();
    w.rt.update(|app, _| meeting::install(app, None, &home));
    rest(&mut w.rt);

    // The bot's folder may have a copy from before the crash: it goes first.
    press(&mut w, USE);
    settle(&mut w.rt, attached);
    rest(&mut w.rt);
    let asked: Vec<_> = (w.service.requests().iter())
        .filter_map(|r| r["type"].as_str().map(str::to_owned))
        .filter(|t| t == "delete_recording" || t == "attach")
        .collect();
    assert_eq!(asked[..2], ["delete_recording", "attach"]);
    assert!(!has_key(&mut w.rt, OFFER), "it is in the box");
    // Taken out of the box it is offered again, and the bot's folder does not keep the copy.
    w.rt.update(|app, _| {
        let id = app.state.files[0].id;
        app.state.remove_file(id);
        meeting::follow(app);
    });
    rest(&mut w.rt);
    let gone = sent(&w, |r| r["type"] == "delete_recording");
    assert_eq!(gone["name"], "meeting-2026-11-30-101500.aac");
    assert!(left.exists());
    press(&mut w, DISCARD);
    assert!(left.exists(), "it is asked twice");
    press(&mut w, DISCARD);
    settle(&mut w.rt, |a| a.state.idle());
    rest(&mut w.rt);
    assert_eq!(kept(&home), [dir.join("other.aac")]);
    assert!(!has_key(&mut w.rt, OFFER));
}

#[test]
fn with_the_microphone_refused_nothing_is_recorded_and_it_is_said() {
    let recorder = MadeUp::default();
    let (mut w, home) = with(&recorder);
    start(&mut w);
    recorder.ends(End::Refused, b"");
    w.rt.run_proxied();
    rest(&mut w.rt);
    assert!(shows(&mut w.rt, "Privacy & Security > Microphone"));
    assert!(!has_key(&mut w.rt, SIGN));
    assert!(kept(&home).is_empty() && w.rt.state().state.files.is_empty());
}

#[test]
fn a_recording_that_ends_in_another_bots_sight_waits_in_its_own_conversation() {
    let recorder = MadeUp::default();
    let (mut w, home) = with(&recorder);
    start(&mut w);
    recorder.says(Event::Started);
    press(&mut w, "bot-b2");
    settle(&mut w.rt, |a| a.state.loaded && a.state.idle());
    rest(&mut w.rt);
    press(&mut w, STOP);
    w.rt.run_proxied();
    rest(&mut w.rt);
    assert!(w.rt.state().state.files.is_empty() && w.rt.state().text.is_empty());
    assert_eq!(kept(&home).len(), 1);
    press(&mut w, meeting::OPEN);
    settle(&mut w.rt, |a| a.state.loaded && a.state.idle());
    rest(&mut w.rt);
    press(&mut w, USE);
    settle(&mut w.rt, attached);
}

#[test]
fn a_mac_that_cannot_give_its_sound_is_not_asked_for_it() {
    let mut recorder = MadeUp::default();
    recorder.old = true;
    let (mut w, _) = with(&recorder);
    w.rt.update(|app, _| meeting::ask(app));
    rest(&mut w.rt);
    assert!(!has_key(&mut w.rt, SYSTEM));
    assert!(shows(&mut w.rt, "macOS 14.4"));
    press(&mut w, START);
    assert_eq!(recorder.starts(), [false]);
}

#[test]
fn the_button_under_the_notes_deletes_the_recording_at_the_second_press() {
    let recorder = MadeUp::default();
    let (mut w, _) = with(&recorder);
    start(&mut w);
    press(&mut w, STOP);
    settle(&mut w.rt, attached);
    rest(&mut w.rt);
    press(&mut w, SEND);
    let prompt = sent(&w, |r| r["type"] == "prompt");
    for entry in [
        serde_json::json!({"type": "prompt", "nonce": prompt["nonce"], "text": prompt["text"]}),
        serde_json::json!({"type": "turn_start", "nonce": prompt["nonce"]}),
        serde_json::json!({"type": "text", "delta": "The notes of the meeting."}),
        serde_json::json!({"type": "turn_end", "reason": "done"}),
    ] {
        w.service.say("b1", entry);
    }
    settle(&mut w.rt, |a| {
        !a.working()
            && a.state.idle()
            && a.state
                .pages
                .watched()
                .iter()
                .any(|r| r.key.starts_with("meetings:"))
    });
    rest(&mut w.rt);
    press(&mut w, DELETE);
    assert!(requests_of(&w.service, "delete_recording").is_empty());
    press(&mut w, DELETE);
    let gone = sent(&w, |r| r["type"] == "delete_recording");
    assert!(gone["name"].as_str().unwrap().starts_with("meeting-"));
    settle(&mut w.rt, |a| a.state.idle());
    rest(&mut w.rt);
    assert!(!has_key(&mut w.rt, DELETE));
    assert!(has_key(&mut w.rt, COMPOSER));
}

#[test]
fn settings_delete_the_recording_pressed_and_not_one_in_the_message_box() {
    let (mut w, home) = with(&MadeUp::default());
    recorded(&mut w);
    let held = w.rt.state().state.files[0].name.clone();
    let names = [
        "meeting-2026-06-02-090000.aac",
        "meeting-2026-10-27-140530.aac",
    ];
    w.service
        .change(|d| d.recordings.extend(names.map(str::to_owned)));
    go_page(&mut w, SETTINGS_PAGE);
    let list = "bot:b1:recordings";
    settle(&mut w.rt, |a| {
        a.state.pages.get(list).is_some() && a.state.idle()
    });
    rest(&mut w.rt);
    let delete = |name: &str| format!("bot:b1:recording-delete-{name}");
    assert!(
        !has_key(&mut w.rt, &delete(&held)),
        "the message needs the copy"
    );
    press(&mut w, &delete(names[0]));
    press(&mut w, &delete(names[1]));
    assert!(
        requests_of(&w.service, "delete_recording").is_empty(),
        "each is asked twice"
    );
    press(&mut w, &delete(names[1]));
    let gone = sent(&w, |r| r["type"] == "delete_recording");
    assert_eq!(gone["name"], names[1]);
    settle(&mut w.rt, |a| a.state.idle());
    rest(&mut w.rt);
    assert!(has_key(&mut w.rt, &delete(names[0])) && !has_key(&mut w.rt, &delete(names[1])));
    assert_eq!(kept(&home).len(), 1);
}

#[test]
fn each_of_two_recordings_in_a_message_can_be_deleted() {
    let (mut w, _) = with(&MadeUp::default());
    let names = [
        "meeting-2026-11-30-101500.aac",
        "meeting-2026-11-30-111500.aac",
    ];
    w.service
        .change(|d| d.recordings = names.map(str::to_owned).to_vec());
    let text = format!(
        "Notes, please.\n\nAttached:\n- attachments/{}\n- attachments/{}",
        names[0], names[1]
    );
    for entry in [
        serde_json::json!({"type": "prompt", "nonce": "two", "text": text, "own": true}),
        serde_json::json!({"type": "turn_start", "nonce": "two"}),
        serde_json::json!({"type": "text", "delta": "The notes."}),
        serde_json::json!({"type": "turn_end", "reason": "done"}),
    ] {
        w.service.say("b1", entry);
    }
    settle(&mut w.rt, |a| {
        let pages = &a.state.pages;
        let list = pages.watched();
        let list = list.iter().find(|r| r.key.starts_with("meetings:"));
        !a.working() && list.is_some_and(|r| pages.get(&r.key).is_some())
    });
    rest(&mut w.rt);
    let second = format!("{DELETE}-1");
    press(&mut w, &second);
    press(&mut w, &second);
    let gone = sent(&w, |r| r["type"] == "delete_recording");
    assert_eq!(gone["name"], names[1]);
    settle(&mut w.rt, |a| a.state.idle());
    rest(&mut w.rt);
    assert!(has_key(&mut w.rt, DELETE) && !has_key(&mut w.rt, &second));
}

/// The program itself is a script here: it says what the recorder says, and opens no microphone.
#[test]
fn the_recorder_ends_when_its_input_closes_and_its_reasons_come_through() {
    let dir = std::env::temp_dir().join(format!("bate-meeting-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let program = dir.join("bate-voice");
    let run = |script: &str, stop: bool| {
        // In one step, so that no other test's child holds it open while it is run.
        let made = dir.join("made");
        fs::write(&made, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(&made, fs::Permissions::from_mode(0o755)).unwrap();
        fs::rename(&made, &program).unwrap();
        let (tx, rx) = mpsc::channel();
        let recorder = Helper::beside(&dir.join("bate")).unwrap();
        let out = dir.join("out");
        let mut session = recorder
            .start(
                File::create(&out).unwrap(),
                true,
                Box::new(move |e| {
                    let _ = tx.send(e);
                }),
            )
            .unwrap();
        let mut events = Vec::new();
        for event in rx {
            events.push(event);
            if event == Event::Started && stop {
                session.stop();
            }
        }
        (events, fs::read_to_string(&out).unwrap())
    };
    let (events, wrote) = run(
        "echo bate-voice-ready >&2; cat >/dev/null; printf \"$*\"",
        true,
    );
    assert_eq!(events, [Event::Started, Event::Ended(End::Done)]);
    assert_eq!(wrote, "record --system");
    let (events, _) = run("echo noise >&2; exit 3", false);
    assert_eq!(events, [Event::Ended(End::Refused)]);
    let (events, _) = run("echo bate-voice-limit >&2", false);
    assert_eq!(events, [Event::Ended(End::Limit)]);
    let (events, _) = run("kill -9 $$", false);
    assert_eq!(events, [Event::Ended(End::Lost)]);
    fs::remove_dir_all(&dir).unwrap();
}
