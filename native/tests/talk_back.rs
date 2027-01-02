//! Talk back and forth, with a made-up microphone and voice.

#![cfg(feature = "gui")]

mod support;

use native::app::App;
use native::notify::Recorder;
use native::shell::{self, DICTATE};
use native::system::Voice;
use native::talk_back::{self, SWITCH};
use native::voice::{MockVoiceBackend, VoiceEvent, VoiceState};
use native::window::{rest, settle};
use serde_json::json;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use support::*;
use weft::KeyEvent;

type Done = Box<dyn FnOnce() + Send>;

/// A voice that speaks until the test says it is through.
#[derive(Clone, Default)]
struct Says(Arc<Mutex<(Vec<String>, Option<Done>)>>);

impl Voice for Says {
    fn speak(&self, text: &str, done: Done) -> Result<(), String> {
        let mut says = self.0.lock().unwrap();
        says.0.push(text.to_owned());
        says.1 = Some(done);
        Ok(())
    }

    fn stop(&self) {
        let done = self.0.lock().unwrap().1.take();
        if let Some(done) = done {
            done();
        }
    }
}

impl Says {
    fn all(&self) -> Vec<String> {
        self.0.lock().unwrap().0.clone()
    }
}

/// The chat of `b1` with the mode on; the microphone is open.
fn talking() -> (World, MockVoiceBackend, Says) {
    let mut w = opened("b1");
    let (ear, mouth) = (MockVoiceBackend::default(), Says::default());
    w.rt.update(|app, _| {
        app.set_voice_backend(Arc::new(ear.clone()));
        app.set_voice(Box::new(mouth.clone()));
        // What these tests do not wait for does not come.
        app.talk_back.silence = Duration::from_secs(3600);
        app.talk_back.pause = Duration::from_secs(3600);
    });
    press(&mut w, "attach");
    press(&mut w, "add-menu:7");
    settle(&mut w.rt, |a| *a.voice_state() == VoiceState::Listening);
    rest(&mut w.rt);
    assert!(has_key(&mut w.rt, SWITCH));
    (w, ear, mouth)
}

fn escape(w: &mut World) {
    assert!(w.rt.key_down(&KeyEvent::new("Escape")));
    rest(&mut w.rt);
}

fn prompts(w: &World) -> Vec<String> {
    let all = requests_of(&w.service, "prompt");
    let text = |r: &serde_json::Value| r["text"].as_str().unwrap().to_owned();
    all.iter().map(text).collect()
}

/// The person says `words`, and the bot takes them up.
fn say(w: &mut World, ear: &MockVoiceBackend, words: &str) {
    press(w, DICTATE);
    ear.deliver(VoiceEvent::Transcript(words.to_owned()));
    let before = prompts(w).len();
    let service = &w.service;
    settle(&mut w.rt, |a| {
        requests_of(service, "prompt").len() > before && a.state.idle()
    });
    let nonce = requests_of(&w.service, "prompt").last().unwrap()["nonce"].clone();
    w.service
        .say("b1", json!({"type": "turn_start", "nonce": nonce}));
}

fn reply(w: &World, words: &str) {
    w.service.say("b1", json!({"type": "text", "delta": words}));
    w.service
        .say("b1", json!({"type": "turn_end", "reason": "done"}));
}

#[test]
fn what_is_said_is_sent_its_reply_is_read_and_it_listens_again() {
    let (mut w, ear, mouth) = talking();
    say(&mut w, &ear, "Are the plums ripe?");
    assert_eq!(prompts(&w), ["Are the plums ripe?"]);
    assert_eq!(w.rt.state().text, "");
    assert!(mouth.all().is_empty());

    reply(&w, "**Yes**, since Monday.");
    settle(&mut w.rt, talk_back::speaks);
    assert_eq!(mouth.all(), ["Yes, since Monday."]);
    assert_eq!(ear.started_count(), 1, "it does not hear itself");
    mouth.stop();
    settle(&mut w.rt, |a| *a.voice_state() == VoiceState::Listening);
    assert_eq!(ear.started_count(), 2);

    // With no words in the code alone, it says where the answer is.
    say(&mut w, &ear, "Show me the count");
    reply(&w, "```\n12\n```");
    settle(&mut w.rt, talk_back::speaks);
    assert_eq!(mouth.all()[1], "The answer is on the screen.");

    // Escape during it: silence, and no more listening.
    escape(&mut w);
    assert!(!talk_back::on(w.rt.state()) && !has_key(&mut w.rt, SWITCH));
    assert_eq!(w.rt.state().voice_state(), &VoiceState::Idle);
    assert_eq!(ear.started_count(), 2);

    // Off, dictation sends nothing by itself.
    press(&mut w, DICTATE);
    press(&mut w, DICTATE);
    ear.deliver(VoiceEvent::Transcript("and the pears".to_owned()));
    settle(&mut w.rt, |a| *a.voice_state() == VoiceState::Idle);
    assert_eq!(w.rt.state().text, "and the pears");
    assert_eq!(prompts(&w).len(), 2);
}

#[test]
fn a_locked_screen_ends_it_and_the_reply_is_not_read_to_an_empty_room() {
    let (mut w, ear, mouth) = talking();
    let notes = Recorder::default();
    let system = notes.clone();
    native::shell_made_up::install(&w.service, true);
    w.rt.update(|app, _| {
        app.shell.notifier = Box::new(system);
        shell::start(app);
    });
    say(&mut w, &ear, "Are the plums ripe?");
    settle(&mut w.rt, |a| a.state.running);
    notes.go_away();
    // The first window hears it, and tells every window.
    w.rt.run_proxied();
    w.rt.run_proxied();
    assert!(!talk_back::on(w.rt.state()));

    reply(&w, "Yes, since Monday.");
    settle(&mut w.rt, |a| !a.working() && a.state.idle());
    assert!(mouth.all().is_empty());
    assert_eq!(ear.started_count(), 1, "the microphone stays shut");
}

#[test]
fn a_question_is_announced_and_not_answered_by_voice() {
    let (mut w, ear, mouth) = talking();
    say(&mut w, &ear, "Tidy up the notes folder");
    w.service.say(
        "b1",
        json!({"type": "question", "question": "q-ls", "title": "Run a command",
            "options": ["Approve", "Conversation", "Always", "Deny"], "kind": "run",
            "target": "ls -la notes", "folder": "orchard"}),
    );
    settle(&mut w.rt, talk_back::speaks);
    assert_eq!(
        mouth.all(),
        ["Something waits for your answer on the screen."]
    );
    mouth.stop();
    settle(&mut w.rt, |a| !talk_back::speaks(a));
    assert_eq!(ear.started_count(), 1, "it does not listen for an answer");

    press(&mut w, DICTATE);
    press(&mut w, DICTATE);
    ear.deliver(VoiceEvent::Transcript("approve".to_owned()));
    settle(&mut w.rt, |a| *a.voice_state() == VoiceState::Idle);
    rest(&mut w.rt);
    assert_eq!(w.rt.state().text, "approve");
    for command in ["answer", "steer"] {
        assert!(requests_of(&w.service, command).is_empty(), "{command}");
    }
    assert_eq!(prompts(&w).len(), 1);
}

#[test]
fn a_pause_after_words_sends_them_and_silence_stops_listening() {
    let (mut w, ear, _) = talking();
    w.rt.update(|app, _| app.talk_back.pause = Duration::from_millis(30));
    ear.set_on_finish(Some(VoiceEvent::Transcript("Count the trees".to_owned())));
    // The look that is under way was set for the long pause.
    press(&mut w, DICTATE);
    settle(&mut w.rt, |a| a.state.idle() && !a.voice_active());
    assert_eq!(prompts(&w), ["Count the trees"]);
    w.service
        .say("b1", json!({"type": "turn_end", "reason": "aborted"}));
    settle(&mut w.rt, |a| !a.working());
    rest(&mut w.rt);

    press(&mut w, DICTATE);
    ear.deliver(VoiceEvent::Partial("Count the".to_owned()));
    let service = &w.service;
    settle(&mut w.rt, |_| requests_of(service, "prompt").len() == 2);
    w.service
        .say("b1", json!({"type": "turn_end", "reason": "aborted"}));
    settle(&mut w.rt, |a| !a.working());

    w.rt.update(|app, _| app.talk_back.silence = Duration::from_millis(60));
    ear.set_on_finish(Some(VoiceEvent::Transcript(String::new())));
    press(&mut w, DICTATE);
    settle(&mut w.rt, |a: &App| !a.voice_active());
    assert!(talk_back::on(w.rt.state()), "a press speaks again");
    assert_eq!(prompts(&w).len(), 2);
}

#[test]
fn leaving_the_chat_or_a_microphone_that_fails_turns_it_off() {
    let (mut w, ear, _) = talking();
    w.rt.update(|app, _| app.open("b2"));
    rest(&mut w.rt);
    assert!(!talk_back::on(w.rt.state()));
    assert_eq!(ear.cancelled_count(), 1);

    let (mut w, ear, _) = talking();
    ear.deliver(VoiceEvent::Error("No microphone".to_owned()));
    settle(&mut w.rt, |a| !talk_back::on(a));
    assert!(shows(&mut w.rt, "No microphone"));
}
