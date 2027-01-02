//! Headless GUI & state integration tests for native click-to-dictate voice steering,
//! instant echo-safe barge-in interruption, and local read-aloud TTS lifecycle.

#![cfg(feature = "gui")]

mod support;

use native::app::COMPOSER;
use native::shell::{self};
use native::system::Voice;
use native::voice::{MockVoiceBackend, VOICE_STATUS, VoiceEvent, VoiceState};
use native::window::settle;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use support::*;

#[derive(Clone, Default)]
struct RecordingVoice {
    said: Arc<Mutex<Vec<String>>>,
    stopped: Arc<AtomicUsize>,
}

impl RecordingVoice {
    fn stopped_count(&self) -> usize {
        self.stopped.load(Ordering::SeqCst)
    }
}

impl Voice for RecordingVoice {
    fn speak(&self, text: &str, _done: Box<dyn FnOnce() + Send>) -> Result<(), String> {
        self.said
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(text.to_owned());
        Ok(())
    }

    fn stop(&self) {
        self.stopped.fetch_add(1, Ordering::SeqCst);
    }
}

#[test]
fn completed_mock_transcription_populates_composer_visibly_and_resets_to_idle() {
    let mut w = opened("b1");
    let mock = MockVoiceBackend::default();
    w.rt.update(|app, _| {
        app.set_voice_backend(Arc::new(mock.clone()));
    });

    // 1. Start listening.
    press(&mut w, shell::DICTATE);
    assert_eq!(w.rt.state().voice_state(), &VoiceState::Listening);
    assert!(shows(&mut w.rt, "Listening…"));

    // 2. Finish capture -> enters Transcribing state.
    press(&mut w, shell::DICTATE);
    assert_eq!(w.rt.state().voice_state(), &VoiceState::Transcribing);
    assert_eq!(mock.finished_count(), 1);
    assert!(shows(&mut w.rt, "Transcribing…"));

    // 3. Deliver deterministic mock transcript -> visibly populates composer, never auto-sends.
    mock.deliver(VoiceEvent::Transcript(
        "Check the failing unit tests".to_owned(),
    ));
    settle(&mut w.rt, |a| *a.voice_state() == VoiceState::Idle);
    w.rt.finish_rows();

    assert_eq!(w.rt.state().text, "Check the failing unit tests");
    assert_eq!(
        w.rt.focused().map(|k| k.to_string()),
        Some(COMPOSER.to_owned())
    );
    assert!(!has_key(&mut w.rt, VOICE_STATUS));
    assert_eq!(
        node_of(&mut w.rt, shell::DICTATE).expect("mic button")["label"],
        "Dictate"
    );
    assert!(
        requests_of(&w.service, "prompt").is_empty(),
        "voice transcript must be shown in composer, never silently sent"
    );
    assert!(
        requests_of(&w.service, "steer").is_empty(),
        "voice transcript must not silently steer without user review"
    );

    // 4. Subsequent dictation appends cleanly to existing draft.
    mock.set_on_finish(Some(VoiceEvent::Transcript("in native".to_owned())));
    press(&mut w, shell::DICTATE);
    press(&mut w, shell::DICTATE);
    settle(&mut w.rt, |a| *a.voice_state() == VoiceState::Idle);
    assert_eq!(w.rt.state().text, "Check the failing unit tests in native");
}

#[test]
fn the_persons_words_are_expected_and_put_right_until_they_are_taken_off_the_list() {
    let mut w = opened("b1");
    w.service.answer(
        "list_words",
        serde_json::json!({"words": [{"word": "Mai"}, {"word": "Thảo", "heard": "tao"}]}),
    );
    let mock = MockVoiceBackend::default();
    w.rt.update(|app, _| app.set_voice_backend(Arc::new(mock.clone())));
    settle(&mut w.rt, |a| a.state.idle());
    mock.set_heard("ask tao");
    mock.set_on_finish(Some(VoiceEvent::Transcript("Ask Tao now.".to_owned())));
    press(&mut w, shell::DICTATE);
    settle(&mut w.rt, |a| !a.voice_partial().is_empty());
    assert_eq!(mock.words(), ["Mai", "Thảo"]);
    // What is still coming in is not touched: it changes once, when it is finished.
    assert_eq!(w.rt.state().voice_partial(), "ask tao");
    press(&mut w, shell::DICTATE);
    settle(&mut w.rt, |a| *a.voice_state() == VoiceState::Idle);
    assert_eq!(w.rt.state().text, "Ask Thảo now.");

    w.service
        .answer("list_words", serde_json::json!({"words": []}));
    w.service.send(serde_json::json!({"type": "words_changed"}));
    settle(&mut w.rt, |a| {
        a.state.idle() && native::settings_words::kept(a).is_empty()
    });
    press(&mut w, shell::DICTATE);
    press(&mut w, shell::DICTATE);
    settle(&mut w.rt, |a| *a.voice_state() == VoiceState::Idle);
    assert_eq!(w.rt.state().text, "Ask Thảo now. Ask Tao now.");
}

#[test]
fn dictated_words_are_saved_with_the_draft_they_were_added_to() {
    // Read, not typed: no save of it is on its way that would take the dictated words along.
    let mut w = opened("b1");
    w.service
        .change(|d| drop(d.drafts.insert("c-b6".to_owned(), "Fix the".to_owned())));
    press(&mut w, "bot-b6");
    settle(&mut w.rt, |a| a.state.loaded && a.state.idle());
    assert_eq!(w.rt.state().text, "Fix the");
    let mock = MockVoiceBackend::default();
    w.rt.update(|app, _| app.set_voice_backend(Arc::new(mock.clone())));
    mock.set_on_finish(Some(VoiceEvent::Transcript("tests".to_owned())));
    press(&mut w, shell::DICTATE);
    press(&mut w, shell::DICTATE);
    settle(&mut w.rt, |a| *a.voice_state() == VoiceState::Idle);
    assert_eq!(w.rt.state().text, "Fix the tests");
    // They are saved with nothing else done.
    let service = &w.service;
    settle(&mut w.rt, |_| {
        (requests_of(service, "set_draft").iter()).any(|r| r["text"] == "Fix the tests")
    });
    press(&mut w, "continue-turn");
    settle(&mut w.rt, |a| a.state.idle());
    assert_eq!(w.rt.state().text, "Fix the tests");
    // And when the service is there again after it was away.
    let hellos = requests_of(&w.service, "hello").len();
    w.service
        .send(serde_json::json!({"type": "hello", "app": "appd", "protocols": [1]}));
    let service = &w.service;
    settle(&mut w.rt, |_| requests_of(service, "hello").len() > hellos);
    settle(&mut w.rt, |a| a.connected() && a.state.idle());
    assert_eq!(w.rt.state().text, "Fix the tests");
}

#[test]
fn dictation_ends_with_the_conversation_it_began_in() {
    type Leave = fn(&mut native::app::App);
    let ways: [Leave; 5] = [
        |app| app.new_conversation(),
        |app| app.new_ephemeral_conversation(),
        |app| app.open("b2"),
        |app| app.open_conversation("b1", "c-b1-other"),
        |app| app.close_bot(),
    ];
    for (way, leave) in ways.into_iter().enumerate() {
        let mut w = opened("b1");
        let tts = RecordingVoice::default();
        let mock = MockVoiceBackend::default();
        w.rt.update(|app, _| {
            app.set_voice(Box::new(tts.clone()));
            app.set_voice_backend(Arc::new(mock.clone()));
        });
        press(&mut w, shell::DICTATE);
        let stopped = tts.stopped_count();
        w.rt.update(move |app, _| leave(app));
        assert_eq!(*w.rt.state().voice_state(), VoiceState::Idle, "way {way}");
        assert!(tts.stopped_count() > stopped, "way {way}");
    }
}

// ---- Hold to talk ----
