//! Headless GUI & state integration tests for native click-to-dictate voice steering,
//! instant echo-safe barge-in interruption, and local read-aloud TTS lifecycle.

#![cfg(feature = "gui")]

mod support;

use native::app::COMPOSER;
use native::quick_ask::{Edge, RecordedKeys};
use native::shell::{self, Dictation};
use native::system::Voice;
use native::voice::{
    MockVoiceBackend, VOICE_ERROR, VOICE_ERROR_DISMISS, VOICE_STATUS, VoiceEvent, VoiceState,
};
use native::window::settle;
use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use support::*;
use weft::KeyEvent;

#[derive(Clone, Default)]
struct RecordingVoice {
    said: Arc<Mutex<Vec<String>>>,
    stopped: Arc<AtomicUsize>,
}

impl RecordingVoice {
    fn stopped_count(&self) -> usize {
        self.stopped.load(Ordering::SeqCst)
    }

    fn said_count(&self) -> usize {
        self.said.lock().unwrap_or_else(|e| e.into_inner()).len()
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
fn ptt_barge_in_aborts_running_turn_and_halts_active_tts() {
    let mut w = opened("b1");
    let tts = RecordingVoice::default();
    let mock = MockVoiceBackend::default();
    w.rt.update(|app, _| {
        app.set_voice(Box::new(tts.clone()));
        app.set_voice_backend(Arc::new(mock.clone()));
    });

    // Start local read-aloud TTS on a reply.
    w.rt.update(|app, _| app.read_aloud(14, "Reading a long reply aloud."));
    assert_eq!(tts.said_count(), 1);
    assert_eq!(w.rt.state().reading, Some(14));
    assert_eq!(tts.stopped_count(), 0);

    // Simulate a running/streaming turn in the active conversation.
    w.service
        .say("b1", json!({"type": "turn_start", "nonce": "live-1"}));
    settle(&mut w.rt, |a| a.working());
    assert!(requests_of(&w.service, "abort").is_empty());

    // Activating click-to-dictate must immediately stop TTS AND dispatch `abort`.
    press(&mut w, shell::DICTATE);
    settle(&mut w.rt, |a| a.reading.is_none());

    assert_eq!(
        tts.stopped_count(),
        1,
        "barge-in must halt active TTS before capture"
    );
    assert_eq!(w.rt.state().reading, None);
    let abort = w
        .service
        .wait_request(|r| r["type"] == "abort" && r["bot"] == "b1");
    assert_eq!(abort["type"], "abort");
    assert_eq!(abort["bot"], "b1");

    assert_eq!(w.rt.state().voice_state(), &VoiceState::Listening);
    assert_eq!(mock.started_count(), 1);
    assert!(has_key(&mut w.rt, VOICE_STATUS));
    assert!(shows(&mut w.rt, "Listening…"));
    assert_eq!(
        node_of(&mut w.rt, shell::DICTATE).expect("mic button")["label"],
        "Stop listening"
    );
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

#[test]
fn backend_error_surfaces_inline_dismissible_banner_and_recovers_to_idle() {
    let mut w = opened("b1");
    let mock = MockVoiceBackend::default();
    mock.set_start_error(Some(
        "Microphone access is denied. Allow Bate in System Settings.".to_owned(),
    ));
    w.rt.update(|app, _| {
        app.set_voice_backend(Arc::new(mock.clone()));
    });

    press(&mut w, shell::DICTATE);
    assert_eq!(
        w.rt.state().voice_state(),
        &VoiceState::Error(
            "Microphone access is denied. Allow Bate in System Settings.".to_owned()
        )
    );
    assert!(has_key(&mut w.rt, VOICE_ERROR));
    assert!(shows(&mut w.rt, "Microphone access is denied"));
    assert!(
        !has_key(&mut w.rt, "error"),
        "voice errors render inline, not in the top service banner"
    );

    // Dismissing inline error recovers cleanly to Idle.
    press(&mut w, VOICE_ERROR_DISMISS);
    assert_eq!(w.rt.state().voice_state(), &VoiceState::Idle);
    assert!(!has_key(&mut w.rt, VOICE_ERROR));

    // After granting permission, starting PTT succeeds and async backend errors also recover.
    mock.set_start_error(None);
    press(&mut w, shell::DICTATE);
    assert_eq!(w.rt.state().voice_state(), &VoiceState::Listening);

    mock.deliver(VoiceEvent::Error(
        "On-device speech recognition is unavailable.".to_owned(),
    ));
    settle(&mut w.rt, |a| {
        matches!(a.voice_state(), VoiceState::Error(_))
    });
    w.rt.finish_rows();
    assert!(has_key(&mut w.rt, VOICE_ERROR));
    assert!(shows(
        &mut w.rt,
        "On-device speech recognition is unavailable."
    ));

    press(&mut w, VOICE_ERROR_DISMISS);
    assert_eq!(w.rt.state().voice_state(), &VoiceState::Idle);
}

#[test]
fn escape_cancels_active_ptt_and_tts_stops_on_submit_and_conversation_switch() {
    let mut w = opened("b1");
    let tts = RecordingVoice::default();
    let mock = MockVoiceBackend::default();
    w.rt.update(|app, _| {
        app.set_voice(Box::new(tts.clone()));
        app.set_voice_backend(Arc::new(mock.clone()));
    });

    // Escape cancels active listening session cleanly.
    press(&mut w, shell::DICTATE);
    assert_eq!(w.rt.state().voice_state(), &VoiceState::Listening);
    assert!(w.rt.key_down(&KeyEvent::new("Escape")));
    w.rt.finish_rows();
    assert_eq!(w.rt.state().voice_state(), &VoiceState::Idle);
    assert_eq!(mock.cancelled_count(), 1);
    assert!(!has_key(&mut w.rt, VOICE_STATUS));

    // Submitting a typed prompt halts active read-aloud TTS.
    w.rt.update(|app, _| {
        app.read_aloud(14, "Reading before submit.");
        app.text = "A typed prompt".to_owned();
    });
    let stops_before_submit = tts.stopped_count();
    w.rt.update(|app, _| {
        assert!(app.submit(false));
    });
    assert!(
        tts.stopped_count() > stops_before_submit,
        "submitting a prompt must stop active TTS"
    );
    assert_eq!(w.rt.state().reading, None);

    // Switching conversations halts active read-aloud TTS.
    w.rt.update(|app, _| app.read_aloud(14, "Reading before switch."));
    let stops_before_switch = tts.stopped_count();
    w.rt.update(|app, _| app.new_conversation());
    assert!(
        tts.stopped_count() > stops_before_switch,
        "starting a new conversation must stop active TTS"
    );
    assert_eq!(w.rt.state().reading, None);
}

#[derive(Clone, Default)]
struct CountingDictation(Arc<AtomicUsize>);

impl Dictation for CountingDictation {
    fn start(&self) -> Result<(), String> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

#[test]
fn a_failed_start_leaves_the_running_turn_and_the_reading_alone() {
    let mut w = opened("b1");
    let tts = RecordingVoice::default();
    let mock = MockVoiceBackend::default();
    mock.set_start_error(Some("Microphone access is denied.".to_owned()));
    w.rt.update(|app, _| {
        app.set_voice(Box::new(tts.clone()));
        app.set_voice_backend(Arc::new(mock.clone()));
        app.read_aloud(14, "Reading a reply aloud.");
    });
    w.service
        .say("b1", json!({"type": "turn_start", "nonce": "live-1"}));
    settle(&mut w.rt, |a| a.working());

    press(&mut w, shell::DICTATE);

    assert!(matches!(w.rt.state().voice_state(), VoiceState::Error(_)));
    assert!(w.rt.state().working(), "the turn is still running");
    assert_eq!(w.rt.state().reading, Some(14));
    assert_eq!(tts.stopped_count(), 0);
    assert!(requests_of(&w.service, "abort").is_empty());
}

#[test]
fn the_turn_yields_only_when_the_microphone_is_open() {
    let mut w = opened("b1");
    let tts = RecordingVoice::default();
    let mock = MockVoiceBackend::default();
    mock.set_hold_listening(true);
    w.rt.update(|app, _| {
        app.set_voice(Box::new(tts.clone()));
        app.set_voice_backend(Arc::new(mock.clone()));
        app.read_aloud(14, "Reading a reply aloud.");
    });
    w.service
        .say("b1", json!({"type": "turn_start", "nonce": "live-1"}));
    settle(&mut w.rt, |a| a.working());

    press(&mut w, shell::DICTATE);
    assert_eq!(w.rt.state().voice_state(), &VoiceState::Listening);
    assert!(w.rt.state().working());
    assert_eq!(w.rt.state().reading, Some(14));
    assert!(requests_of(&w.service, "abort").is_empty());

    mock.deliver(VoiceEvent::Listening);
    settle(&mut w.rt, |a| a.reading.is_none());
    w.service
        .wait_request(|r| r["type"] == "abort" && r["bot"] == "b1");
    assert_eq!(tts.stopped_count(), 1);
}

#[test]
fn an_unavailable_backend_falls_back_to_the_systems_dictation() {
    let mut w = opened("b1");
    let mock = MockVoiceBackend::default();
    mock.set_hold_listening(true);
    let dictation = CountingDictation::default();
    w.rt.update(|app, _| {
        app.shell.dictation = Box::new(dictation.clone());
        app.set_voice_backend(Arc::new(mock.clone()));
    });

    press(&mut w, shell::DICTATE);
    assert_eq!(dictation.0.load(Ordering::SeqCst), 0);

    mock.deliver(VoiceEvent::Unavailable);
    settle(&mut w.rt, |a| *a.voice_state() == VoiceState::Idle);
    assert_eq!(dictation.0.load(Ordering::SeqCst), 1);
    assert!(!has_key(&mut w.rt, VOICE_ERROR));
}

// ---- Hold to talk ----

const TALK: &str = "ctrl+alt+space";

/// A window whose talk key is the made-up system's, with Bate in front, and a made-up microphone.
fn talking() -> (World, MockVoiceBackend, RecordedKeys) {
    let mut w = opened("b1");
    let mock = MockVoiceBackend::default();
    let keys = RecordedKeys::default();
    w.rt.update(|app, _| {
        app.set_voice_backend(Arc::new(mock.clone()));
        app.shell.quick.set_keys(Box::new(keys.clone()));
        app.shell.talk.front = true;
        native::settings_voice::sync(app);
    });
    assert_eq!(keys.held(), [TALK]);
    (w, mock, keys)
}

fn voice_is(w: &mut World, state: VoiceState) {
    settle(&mut w.rt, |a| *a.voice_state() == state);
    w.rt.finish_rows();
}

#[test]
fn holding_the_talk_key_listens_and_letting_go_puts_the_final_words_in_the_box_unsent() {
    let (mut w, mock, keys) = talking();
    keys.edge(TALK, Edge::Down, 1_000);
    voice_is(&mut w, VoiceState::Listening);
    assert_eq!(mock.started_count(), 1);
    assert_eq!(
        w.rt.focused().map(|k| k.to_string()),
        Some(COMPOSER.to_owned())
    );
    // The status names the key to hold.
    assert!(shows(&mut w.rt, "Listening · ⌃⌥Space"));

    keys.edge(TALK, Edge::Up, 1_000 + native::voice::HOLD_MS);
    voice_is(&mut w, VoiceState::Transcribing);
    assert_eq!(mock.finished_count(), 1);

    mock.deliver(VoiceEvent::Transcript(
        "Check the failing unit tests".to_owned(),
    ));
    voice_is(&mut w, VoiceState::Idle);
    assert_eq!(w.rt.state().text, "Check the failing unit tests");
    assert!(requests_of(&w.service, "prompt").is_empty());
}

#[test]
fn a_tap_keeps_listening_until_the_next_tap() {
    let (mut w, mock, keys) = talking();
    keys.edge(TALK, Edge::Down, 1_000);
    voice_is(&mut w, VoiceState::Listening);
    keys.edge(TALK, Edge::Up, 1_100);
    // The release of a tap is the last event it sends: wait for what follows it, then look.
    keys.edge(TALK, Edge::Down, 5_000);
    voice_is(&mut w, VoiceState::Transcribing);
    assert_eq!(
        mock.finished_count(),
        1,
        "the tap's release did not stop it; the second tap did"
    );
    keys.edge(TALK, Edge::Up, 5_050);
    mock.deliver(VoiceEvent::Transcript("hello".to_owned()));
    voice_is(&mut w, VoiceState::Idle);
    assert_eq!(w.rt.state().text, "hello");
}

#[test]
fn a_press_while_transcribing_cancels_and_the_microphone_button_still_toggles() {
    let (mut w, mock, keys) = talking();
    keys.edge(TALK, Edge::Down, 0);
    voice_is(&mut w, VoiceState::Listening);
    keys.edge(TALK, Edge::Up, 2_000);
    voice_is(&mut w, VoiceState::Transcribing);
    keys.edge(TALK, Edge::Down, 3_000);
    voice_is(&mut w, VoiceState::Idle);
    assert_eq!(mock.cancelled_count(), 1);
    assert_eq!(w.rt.state().text, "");
    keys.edge(TALK, Edge::Up, 3_010);

    // The button starts it, a tap of the key stops it, as one click stops it.
    press(&mut w, shell::DICTATE);
    assert_eq!(w.rt.state().voice_state(), &VoiceState::Listening);
    keys.edge(TALK, Edge::Down, 9_000);
    voice_is(&mut w, VoiceState::Transcribing);
}

#[test]
fn escape_cancels_a_held_talk_key_and_its_release_does_nothing() {
    let (mut w, mock, keys) = talking();
    keys.edge(TALK, Edge::Down, 0);
    voice_is(&mut w, VoiceState::Listening);
    assert!(w.rt.key_down(&KeyEvent::new("Escape")));
    voice_is(&mut w, VoiceState::Idle);
    assert_eq!(mock.cancelled_count(), 1);
    keys.edge(TALK, Edge::Up, 5_000);
    // An Idle window is not started by a release.
    keys.edge(TALK, Edge::Down, 6_000);
    voice_is(&mut w, VoiceState::Listening);
    assert_eq!(mock.started_count(), 2);
}

#[test]
fn the_words_heard_so_far_show_dimmed_and_are_neither_text_nor_sent_until_the_final_result() {
    let (mut w, mock, keys) = talking();
    w.rt.update(|app, _| app.type_composer("Please"));
    keys.edge(TALK, Edge::Down, 0);
    voice_is(&mut w, VoiceState::Listening);
    mock.deliver(VoiceEvent::Partial("check the fail".to_owned()));
    settle(&mut w.rt, |a| a.voice_partial() == "check the fail");
    w.rt.finish_rows();
    assert!(has_key(&mut w.rt, native::voice::VOICE_PARTIAL));
    assert!(shows(&mut w.rt, "check the fail"));
    assert_eq!(w.rt.state().text, "Please", "heard words are not the draft");
    // A message sent now is the draft alone.
    assert!(requests_of(&w.service, "prompt").is_empty());

    keys.edge(TALK, Edge::Up, 1_000);
    voice_is(&mut w, VoiceState::Transcribing);
    mock.deliver(VoiceEvent::Transcript("check the failing tests".to_owned()));
    voice_is(&mut w, VoiceState::Idle);
    assert_eq!(w.rt.state().text, "Please check the failing tests");
    assert!(!has_key(&mut w.rt, native::voice::VOICE_PARTIAL));
    assert!(requests_of(&w.service, "prompt").is_empty());
}

#[test]
fn listening_looks_as_the_page_draws_it() {
    support::run_script(
        "shell/listening",
        &["--shell", "--voice", "--snapshots", "tests/snapshots"],
    );
}
