//! Headless GUI & state integration tests for native click-to-dictate voice steering,
//! instant echo-safe barge-in interruption, and local read-aloud TTS lifecycle.

#![cfg(feature = "gui")]

mod support;

use native::app::COMPOSER;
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
