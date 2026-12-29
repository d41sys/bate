//! What the window does for the machine it runs on, against the made-up service: the shortcut that
//! opens Quick Ask and its panel, the notification for a bot that needs the person and the Dock's
//! badge, the first run and the sign-in notice of a chat, Dictation, and the Keychain notice. The
//! system's own parts (the hot key, the notification centre, Dictation) are replaced by ones that
//! keep what they are told; nothing is posted to the real machine.

#![cfg(feature = "gui")]

mod support;

use native::app::{App, COMPOSER, picture_now};
use native::attention::needs_count;
use native::bridge::Bridge;
use native::fixture::{Data, Fixture, Reply};
use native::notify::{Notifier, Recorder};
use native::quick_ask::{self, RecordedKeys};
use native::shell::{self, RecordedDictation, UNAVAILABLE};
use native::shell_made_up::{self, Machine, SELECTED, SHOT};
use native::system::Quiet;
use native::window::{runtime, settle};
use native::zone::Zone;
use serde_json::{Value, json};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use support::*;
use weft::{Anchor, AppRequest, KeyEvent, Window, WindowLevel, WindowPlace};
use weft_platform::{Area, EditCommand, Scene, place_anchored};

/// The window the person sits at, with every part that speaks to the machine put to be read.
struct Shell {
    w: World,
    machine: Machine,
    notes: Recorder,
    keys: RecordedKeys,
    dictation: RecordedDictation,
}

/// What a test may arrange before the window is made.
struct Setup {
    signed_in: bool,
    open: Option<&'static str>,
    bots: bool,
    keys: RecordedKeys,
    /// Bate is in front before the window starts.
    front: bool,
    home: Option<std::path::PathBuf>,
    after: Box<dyn Fn(&Fixture)>,
    size: (f32, f32),
}

impl Setup {
    fn new() -> Setup {
        Setup {
            signed_in: true,
            open: None,
            bots: true,
            keys: RecordedKeys::default(),
            front: false,
            home: None,
            after: Box::new(|_| {}),
            size: (1180.0, 760.0),
        }
    }
}

fn shell_from(setup: Setup) -> Shell {
    let service = Fixture::start(Data::sample());
    let machine = shell_made_up::install(&service, setup.signed_in);
    if !setup.bots {
        service.change(|d| d.bots.clear());
    }
    (setup.after)(&service);
    let notes = Recorder::default();
    let dictation = RecordedDictation::default();
    let bridge = Bridge::start(service.socket().to_path_buf());
    let mut app = App::new(bridge, Zone::Fixed(0), Some(picture_now()), setup.open);
    app.set_voice(Box::new(Quiet));
    notes.set_frontmost(setup.front);
    app.shell.notifier = Box::new(notes.clone());
    app.shell.dictation = Box::new(dictation.clone());
    app.shell.quick.set_keys(Box::new(setup.keys.clone()));
    if let Some(home) = setup.home {
        app.shell.quick.keep_in(home.clone());
        app.shell.talk.keep_in(home.clone());
        app.shell.first_run.keep_in(home);
    }
    let mut rt = runtime(app, setup.size, 1.0, false);
    rt.update(|app, _| shell::start(app));
    let bots = setup.bots;
    let open = setup.open.is_some();
    settle(&mut rt, move |a| {
        a.connected()
            && (!bots || !a.state.bots.is_empty())
            && a.state.attention.is_some()
            && (!open || a.state.loaded)
            && native::first_run::needed(a).is_some()
            && a.state.pages.get("shell:quick").is_some()
            && a.state.pages.get(native::notify::POLICY).is_some()
            && a.state.idle()
    });
    rt.finish_rows();
    Shell {
        w: World { rt, service },
        machine,
        notes,
        keys: setup.keys,
        dictation,
    }
}

fn shell() -> Shell {
    shell_from(Setup::new())
}

fn say(w: &mut World, bot: &str, entry: Value) {
    w.service.say(bot, entry);
}

/// Takes in what the service has sent so far: a frame sent after it is answered once the ones
/// before it were taken in, so the answer says they were.
fn barrier(w: &mut World) {
    let lists = requests_of(&w.service, "list_bots").len();
    w.service.send(json!({"type": "bots_changed"}));
    let service = &w.service;
    settle(&mut w.rt, |_| {
        requests_of(service, "list_bots").len() > lists
    });
    w.rt.finish_rows();
}

fn idle(w: &mut World) {
    settle(&mut w.rt, |a| a.state.idle());
    w.rt.finish_rows();
}

const SPACE: &str = "ctrl+alt+space";

// ---- The shortcut and the panel ----

fn panel_of(s: &Shell) -> Rc<Window<App>> {
    s.w.rt
        .state()
        .shell
        .quick
        .window()
        .expect("the panel was opened")
}

/// What the panel shows once it has what it opens with.
fn settle_panel(p: &Window<App>) {
    settle(&mut p.runtime(), quick_ask::ready);
    p.runtime().finish_rows();
}

/// The shortcut is pressed: the panel opens (or is put away), and shows what it opens with.
fn press_shortcut(s: &mut Shell) {
    s.keys.press(SPACE);
    s.w.rt.run_proxied();
}

fn open_panel(s: &mut Shell) -> Rc<Window<App>> {
    press_shortcut(s);
    let p = panel_of(s);
    assert!(p.is_open());
    settle_panel(&p);
    p
}

fn panel_texts(p: &Window<App>) -> Vec<String> {
    texts(&mut p.runtime())
}

fn panel_shows(p: &Window<App>, words: &str) -> bool {
    panel_texts(p).iter().any(|t| t.contains(words))
}

fn panel_press(p: &Window<App>, key: &str) {
    let mut rt = p.runtime();
    assert!(rt.press_key(key), "{key} is there");
    rt.finish_rows();
}

fn panel_type(p: &Window<App>, words: &str) {
    let mut rt = p.runtime();
    assert!(rt.focus("quick-text"), "the box is there");
    assert!(rt.type_text(words));
    rt.finish_rows();
}

#[test]
fn the_shortcut_the_service_keeps_is_held_with_the_system() {
    let s = shell();
    assert_eq!(s.keys.held(), [SPACE]);
    assert_eq!(requests_of(&s.w.service, "get_quick_ask").len(), 1);
    assert_eq!(
        s.w.rt.state().shell.quick.shortcut(),
        Some("Ctrl+Alt+Space")
    );
}

#[test]
fn a_window_that_is_not_made_ready_asks_for_none_of_it() {
    let w = world();
    for command in [
        "get_quick_ask",
        "get_chatgpt",
        "get_provider",
        "get_keychain",
        "get_notifications",
    ] {
        assert!(requests_of(&w.service, command).is_empty(), "{command}");
    }
}

#[test]
fn the_shortcut_opens_the_panel_and_a_second_press_puts_it_away() {
    let mut s = shell();
    assert!(s.w.rt.windows().is_empty());
    press_shortcut(&mut s);
    assert_eq!(s.w.rt.windows().len(), 1);
    let first = panel_of(&s);
    assert!(first.is_open());
    press_shortcut(&mut s);
    assert!(!first.is_open());
    assert!(s.w.rt.windows().is_empty());
    // Pressed again, it is a new panel, with nothing of the last one in it.
    press_shortcut(&mut s);
    let second = panel_of(&s);
    assert!(second.is_open());
    assert_ne!(first.id(), second.id());
}

#[test]
fn the_panel_asks_what_it_opens_with_and_shows_the_selection_and_the_screenshot() {
    let mut s = shell();
    let p = open_panel(&mut s);
    assert_eq!(requests_of(&s.w.service, "quick_context").len(), 1);
    let said = panel_texts(&p);
    assert!(said.contains(&"Enter sends, Esc closes".to_owned()));
    assert!(
        said.contains(&"Selected text: “Late blue plums keep their shape in the pan.…”".to_owned())
    );
    assert!(said.contains(&"Screenshot of".to_owned()));
    assert_eq!(chosen(&mut p.runtime(), "quick-bot"), "Maple");
    assert_eq!(chosen(&mut p.runtime(), "quick-window"), "the screen");
    assert_eq!(
        node_of(&mut p.runtime(), "quick-text").expect("the box")["placeholder"],
        "Ask Maple…"
    );
}

#[test]
fn what_the_selection_and_the_picture_could_not_find_is_said_under_the_box() {
    let mut s = shell();
    s.w.service.answer(
        "quick_context",
        json!({"quote": null, "quoteError": "Accessibility is not allowed",
            "windows": null, "windowsError": "Screen Recording is not allowed"}),
    );
    let p = open_panel(&mut s);
    assert!(panel_shows(
        &p,
        "Selected text: Accessibility is not allowed"
    ));
    assert!(panel_shows(
        &p,
        "Screenshot: Screen Recording is not allowed"
    ));
    assert!(!panel_shows(&p, "Screenshot of"));
    assert!(!has_key(&mut p.runtime(), "quick-quote"));
}

#[test]
fn a_question_is_a_new_conversation_a_picture_and_one_prompt_with_the_quote_and_the_file() {
    let mut s = shell();
    let p = open_panel(&mut s);
    panel_type(&p, "Which plums keep their shape?");
    let before = s.w.service.requests().len();
    panel_press(&p, "quick-send");
    settle(&mut p.runtime(), |a| {
        a.state.idle() && quick_ask::is_asked(a)
    });
    let sent: Vec<Value> = s.w.service.requests().into_iter().skip(before).collect();
    // The window reads the conversation it made between them; those are not what is looked at.
    let sent: Vec<&Value> = sent
        .iter()
        .filter(|r| {
            ["new_conversation", "quick_shot", "prompt"]
                .contains(&r["type"].as_str().unwrap_or_default())
        })
        .collect();
    let kinds: Vec<&str> = sent.iter().filter_map(|r| r["type"].as_str()).collect();
    assert_eq!(kinds, ["new_conversation", "quick_shot", "prompt"]);
    assert_eq!(sent[0]["bot"], "b1");
    // The screen, not a window.
    assert_eq!(sent[1]["bot"], "b1");
    assert_eq!(sent[1]["window"], Value::Null);
    assert_eq!(sent[2]["bot"], "b1");
    assert_eq!(sent[2]["conversation"], "c-b1");
    let text = sent[2]["text"].as_str().expect("words");
    let quote: Vec<String> = SELECTED.lines().map(|l| format!("> {l}")).collect();
    assert_eq!(
        text,
        format!(
            "Which plums keep their shape?\n\nSelected text:\n{}\n\nAttached:\n- {SHOT}",
            quote.join("\n")
        )
    );
    assert!(sent[2]["nonce"].as_str().is_some_and(|n| !n.is_empty()));
}

#[test]
fn a_chosen_window_is_the_one_the_picture_is_of_and_a_pill_taken_off_sends_nothing_of_it() {
    let mut s = shell();
    let p = open_panel(&mut s);
    choose_in(&p, "quick-window", "Notes: Jam");
    panel_press(&p, "quick-quote-off");
    assert!(!has_key(&mut p.runtime(), "quick-quote"));
    panel_type(&p, "What is in it?");
    panel_press(&p, "quick-send");
    settle(&mut p.runtime(), |a| {
        a.state.idle() && quick_ask::is_asked(a)
    });
    let shot = requests_of(&s.w.service, "quick_shot");
    assert_eq!(shot.len(), 1);
    assert_eq!(shot[0]["window"], 41);
    let prompt = &requests_of(&s.w.service, "prompt")[0];
    assert_eq!(
        prompt["text"],
        format!("What is in it?\n\nAttached:\n- {SHOT}")
    );

    // With the picture taken off too, only the words go, and no picture is asked for.
    let mut t = shell();
    let q = open_panel(&mut t);
    panel_press(&q, "quick-shot-off");
    panel_press(&q, "quick-quote-off");
    panel_type(&q, "  Plain words  ");
    panel_press(&q, "quick-send");
    settle(&mut q.runtime(), |a| {
        a.state.idle() && quick_ask::is_asked(a)
    });
    assert!(requests_of(&t.w.service, "quick_shot").is_empty());
    assert_eq!(
        requests_of(&t.w.service, "prompt")[0]["text"],
        "Plain words"
    );
}

/// Opens the select `key` of the panel and presses the option that says `words`.
fn choose_in(p: &Window<App>, key: &str, words: &str) {
    panel_press(p, key);
    let at = options_of(&mut p.runtime(), key)
        .iter()
        .position(|o| o == words)
        .unwrap_or_else(|| panic!("`{key}` has no option `{words}`"));
    panel_press(p, &format!("{key}:list:{at}"));
}

#[test]
fn nothing_is_sent_without_a_question_and_the_bot_chosen_is_the_one_asked() {
    let mut s = shell();
    let p = open_panel(&mut s);
    let send = node_of(&mut p.runtime(), "quick-send").expect("Send");
    assert_eq!(send["disabled"], true);
    assert!(
        !p.runtime().press_key("quick-send")
            || requests_of(&s.w.service, "new_conversation").is_empty()
    );
    choose_in(&p, "quick-bot", "Quill");
    assert_eq!(
        node_of(&mut p.runtime(), "quick-text").expect("the box")["placeholder"],
        "Ask Quill…"
    );
    panel_press(&p, "quick-shot-off");
    panel_press(&p, "quick-quote-off");
    panel_type(&p, "Hello");
    panel_press(&p, "quick-send");
    settle(&mut p.runtime(), |a| {
        a.state.idle() && quick_ask::is_asked(a)
    });
    assert_eq!(
        requests_of(&s.w.service, "new_conversation")[0]["bot"],
        "b2"
    );
}

#[test]
fn the_answer_comes_in_the_panel_while_the_bot_works_and_when_it_is_done() {
    let mut s = shell();
    let p = open_panel(&mut s);
    panel_press(&p, "quick-shot-off");
    panel_press(&p, "quick-quote-off");
    panel_type(&p, "Which plums keep their shape?");
    panel_press(&p, "quick-send");
    settle(&mut p.runtime(), |a| {
        a.state.idle() && quick_ask::is_asked(a)
    });
    // Who answers, what was asked, and that the bot works.
    assert!(panel_shows(&p, "Maple"));
    assert!(panel_shows(&p, "Which plums keep their shape?"));
    assert!(panel_shows(&p, "Open in Bate"));
    assert!(panel_shows(&p, "Esc closes"));
    assert!(panel_shows(&p, "Working…"));
    say(&mut s.w, "b1", json!({"type": "turn_start", "nonce": "x"}));
    say(
        &mut s.w,
        "b1",
        json!({"type": "text", "delta": "The **late blue** plums."}),
    );
    settle(&mut p.runtime(), |a| {
        a.state
            .items
            .iter()
            .any(|i| matches!(i, native::chat::Item::Reply { .. }))
    });
    p.runtime().finish_rows();
    assert!(
        panel_shows(&p, "The late blue plums."),
        "{:?}",
        panel_texts(&p)
    );
    assert!(panel_shows(&p, "Working…"));
    say(
        &mut s.w,
        "b1",
        json!({"type": "turn_end", "reason": "done"}),
    );
    settle(&mut p.runtime(), |a| !a.state.running);
    p.runtime().finish_rows();
    assert!(!panel_shows(&p, "Working…"));
    assert!(panel_shows(&p, "The late blue plums."));
}

#[test]
fn quick_ask_refinement_chips_appear_only_after_an_answer_and_send_follow_ups_in_same_conversation()
{
    let mut s = shell();
    let p = open_panel(&mut s);
    // Idle/writing state: no refinement chips.
    assert!(!has_key(&mut p.runtime(), quick_ask::REFINEMENTS_ROW));

    panel_press(&p, "quick-shot-off");
    panel_press(&p, "quick-quote-off");
    panel_type(&p, "Which plums keep their shape?");
    panel_press(&p, "quick-send");
    settle(&mut p.runtime(), |a| {
        a.state.idle() && quick_ask::is_asked(a)
    });

    // While running/streaming: refinement chips stay hidden.
    say(&mut s.w, "b1", json!({"type": "turn_start", "nonce": "x"}));
    say(
        &mut s.w,
        "b1",
        json!({"type": "text", "delta": "The late blue plums hold their shape."}),
    );
    settle(&mut p.runtime(), |a| a.state.running);
    p.runtime().finish_rows();
    assert!(!has_key(&mut p.runtime(), quick_ask::REFINEMENTS_ROW));

    // Once the answer finishes: Shorter, Deeper, Simpler chips appear.
    say(
        &mut s.w,
        "b1",
        json!({"type": "turn_end", "reason": "done"}),
    );
    settle(&mut p.runtime(), |a| !a.state.running);
    p.runtime().finish_rows();
    assert!(has_key(&mut p.runtime(), quick_ask::REFINEMENTS_ROW));
    for (suffix, label) in [
        ("shorter", "Shorter"),
        ("deeper", "Deeper"),
        ("simpler", "Simpler"),
    ] {
        assert!(has_key(&mut p.runtime(), &format!("quick-refine-{suffix}")));
        assert!(panel_shows(&p, label));
    }

    // Clicking Shorter sends a follow-up prompt in the SAME Quick Ask conversation.
    let new_convs_before = requests_of(&s.w.service, "new_conversation").len();
    let prompts_before = requests_of(&s.w.service, "prompt").len();
    panel_press(&p, "quick-refine-shorter");
    // Chips hide immediately while the follow-up is pending.
    assert!(!has_key(&mut p.runtime(), quick_ask::REFINEMENTS_ROW));

    let sent = s.w.service.wait_request(|r| {
        r["type"] == "prompt" && r["text"] == "Make that shorter and more concise."
    });
    assert_eq!(sent["bot"], "b1");
    assert_eq!(sent["conversation"], "c-b1");
    assert_eq!(
        requests_of(&s.w.service, "new_conversation").len(),
        new_convs_before,
        "follow-up reuses the active Quick Ask conversation"
    );
    assert_eq!(
        requests_of(&s.w.service, "prompt").len(),
        prompts_before + 1
    );

    // When the follow-up answer arrives and finishes, the chips return.
    let nonce = sent["nonce"].as_str().unwrap().to_owned();
    say(
        &mut s.w,
        "b1",
        json!({"type": "prompt", "nonce": nonce, "text": "Make that shorter and more concise."}),
    );
    say(
        &mut s.w,
        "b1",
        json!({"type": "turn_start", "nonce": nonce}),
    );
    say(
        &mut s.w,
        "b1",
        json!({"type": "text", "delta": "Late blue plums."}),
    );
    say(
        &mut s.w,
        "b1",
        json!({"type": "turn_end", "reason": "done"}),
    );
    settle(&mut p.runtime(), quick_ask::ready);
    p.runtime().finish_rows();
    assert!(panel_shows(&p, "Late blue plums."));
    assert!(has_key(&mut p.runtime(), quick_ask::REFINEMENTS_ROW));
}

#[test]
fn quick_ask_queued_followup_shows_queued_notice_without_working_indicator() {
    let mut s = shell();
    let p = open_panel(&mut s);

    panel_press(&p, "quick-shot-off");
    panel_press(&p, "quick-quote-off");
    panel_type(&p, "Which plums keep their shape?");
    panel_press(&p, "quick-send");
    settle(&mut p.runtime(), |a| {
        a.state.idle() && quick_ask::is_asked(a)
    });

    say(&mut s.w, "b1", json!({"type": "turn_start", "nonce": "x"}));
    say(
        &mut s.w,
        "b1",
        json!({"type": "text", "delta": "The late blue plums hold their shape."}),
    );
    say(
        &mut s.w,
        "b1",
        json!({"type": "turn_end", "reason": "done"}),
    );
    settle(&mut p.runtime(), quick_ask::ready);
    p.runtime().finish_rows();
    assert!(has_key(&mut p.runtime(), quick_ask::REFINEMENTS_ROW));

    // Bot becomes busy with another queued prompt before the follow-up is clicked.
    s.w.service.change(|d| {
        d.queue.insert(
            "b1".into(),
            vec![json!({"nonce": "other", "text": "earlier work"})],
        );
    });
    panel_press(&p, "quick-refine-shorter");
    let sent = s.w.service.wait_request(|r| {
        r["type"] == "prompt" && r["text"] == "Make that shorter and more concise."
    });
    let nonce = sent["nonce"].as_str().unwrap().to_owned();
    settle(&mut p.runtime(), |a| {
        a.state.queue.iter().any(|q| q.nonce == nonce)
    });
    p.runtime().finish_rows();

    assert!(panel_shows(
        &p,
        "The bot is busy with other work. Your question waits its turn."
    ));
    assert!(
        !panel_shows(&p, "Working…"),
        "queued follow-up must not overlap the working indicator"
    );
    assert!(
        !has_key(&mut p.runtime(), "working-dot-0"),
        "queued follow-up must not render breathing dots alongside the queued notice"
    );
    assert!(!has_key(&mut p.runtime(), quick_ask::REFINEMENTS_ROW));
}

#[test]
fn how_a_turn_ended_is_said_in_the_panel() {
    for (end, words, absent) in [
        (
            json!({"type": "turn_end", "reason": "limit"}),
            "The bot stopped at its step limit. Open it in Bate to go on.",
            "Working…",
        ),
        (
            json!({"type": "turn_end", "reason": "aborted"}),
            "Stopped.",
            "Working…",
        ),
        (
            json!({"type": "turn_end", "reason": "error", "error": "The model could not be reached."}),
            "The model could not be reached.",
            "The turn failed.",
        ),
        (
            json!({"type": "turn_end", "reason": "error"}),
            "The turn failed.",
            "Working…",
        ),
    ] {
        let mut s = shell();
        let p = open_panel(&mut s);
        panel_press(&p, "quick-shot-off");
        panel_press(&p, "quick-quote-off");
        panel_type(&p, "Hello");
        panel_press(&p, "quick-send");
        settle(&mut p.runtime(), |a| {
            a.state.idle() && quick_ask::is_asked(a)
        });
        say(&mut s.w, "b1", json!({"type": "turn_start", "nonce": "x"}));
        say(&mut s.w, "b1", end);
        settle(&mut p.runtime(), |a| {
            a.state
                .items
                .iter()
                .any(|i| matches!(i, native::chat::Item::Ended { .. }))
        });
        p.runtime().finish_rows();
        assert!(panel_shows(&p, words), "{words}: {:?}", panel_texts(&p));
        assert!(!panel_shows(&p, absent), "{absent}");
    }
}

#[test]
fn a_question_that_waits_for_the_bot_is_said_to_wait() {
    let mut s = shell();
    s.w.service.change(|d| {
        d.queue.insert(
            "b1".into(),
            vec![json!({"nonce": "other", "text": "an earlier one"})],
        );
    });
    let p = open_panel(&mut s);
    panel_press(&p, "quick-shot-off");
    panel_press(&p, "quick-quote-off");
    panel_type(&p, "Hello");
    panel_press(&p, "quick-send");
    settle(&mut p.runtime(), |a| {
        a.state.idle() && quick_ask::is_asked(a) && !a.state.queue.is_empty()
    });
    p.runtime().finish_rows();
    assert!(panel_shows(
        &p,
        "The bot is busy with other work. Your question waits its turn."
    ));
    assert!(!panel_shows(&p, "Working…"));
}

#[test]
fn a_refused_question_says_why_and_is_not_lost() {
    let mut s = shell();
    s.w.service.refuse("prompt", "bot_gone", "the bot is gone");
    let p = open_panel(&mut s);
    panel_press(&p, "quick-shot-off");
    panel_press(&p, "quick-quote-off");
    panel_type(&p, "Hello there");
    panel_press(&p, "quick-send");
    settle(&mut p.runtime(), |a| {
        a.state.idle() && quick_ask::is_writing(a)
    });
    p.runtime().finish_rows();
    assert!(panel_shows(&p, "the bot is gone"));
    assert!(!panel_shows(&p, "Open in Bate"), "still the form");
    assert_eq!(
        node_of(&mut p.runtime(), "quick-text").expect("the box")["value"],
        "Hello there"
    );
    assert_ne!(
        node_of(&mut p.runtime(), "quick-send").expect("Send")["disabled"],
        true,
        "it can be sent again"
    );
}

#[test]
fn a_picture_that_could_not_be_taken_says_why_and_nothing_is_asked() {
    let mut s = shell();
    s.w.service.refuse(
        "quick_shot",
        "helper_failed",
        "Screen Recording is not allowed",
    );
    let p = open_panel(&mut s);
    panel_press(&p, "quick-quote-off");
    panel_type(&p, "Hello");
    panel_press(&p, "quick-send");
    settle(&mut p.runtime(), |a| {
        a.state.idle() && quick_ask::is_writing(a)
    });
    p.runtime().finish_rows();
    assert!(panel_shows(&p, "Screen Recording is not allowed"));
    assert!(requests_of(&s.w.service, "prompt").is_empty());
}

#[test]
fn a_question_the_bot_raises_is_answered_in_the_panel() {
    let mut s = shell();
    let p = open_panel(&mut s);
    panel_press(&p, "quick-shot-off");
    panel_press(&p, "quick-quote-off");
    panel_type(&p, "Tidy the notes");
    panel_press(&p, "quick-send");
    settle(&mut p.runtime(), |a| {
        a.state.idle() && quick_ask::is_asked(a)
    });
    say(&mut s.w, "b1", json!({"type": "turn_start", "nonce": "x"}));
    say(
        &mut s.w,
        "b1",
        json!({"type": "question", "question": "q9", "title": "Run a command?",
            "options": ["Approve", "Conversation", "Always", "Deny"], "kind": "run", "target": "ls -l"}),
    );
    settle(&mut p.runtime(), |a| !a.state.questions.is_empty());
    p.runtime().finish_rows();
    assert!(panel_shows(&p, "Run a command?"));
    assert!(panel_shows(&p, "ls -l"));
    assert!(!panel_shows(&p, "Working…"), "the bot waits for the person");
    panel_press(&p, "answer-q9-Approve");
    let answered = s.w.service.wait_request(|r| r["type"] == "answer");
    assert_eq!(answered["bot"], "b1");
    assert_eq!(answered["conversation"], "c-b1");
    assert_eq!(answered["question"], "q9");
    assert_eq!(answered["choice"], "Approve");
}

#[test]
fn open_in_bate_shows_the_bot_in_the_main_window_and_puts_the_panel_away() {
    let mut s = shell();
    let p = open_panel(&mut s);
    panel_press(&p, "quick-shot-off");
    panel_press(&p, "quick-quote-off");
    choose_in(&p, "quick-bot", "Quill");
    panel_type(&p, "Hello");
    panel_press(&p, "quick-send");
    settle(&mut p.runtime(), |a| {
        a.state.idle() && quick_ask::is_asked(a)
    });
    panel_press(&p, "quick-open");
    assert!(!p.is_open());
    s.w.rt.run_proxied();
    settle(&mut s.w.rt, |a| {
        a.state.open.as_ref().is_some_and(|o| o.bot == "b2")
    });
    assert_eq!(s.w.rt.state().screen, native::app::Screen::Chat);
    // The main window may be closed, the app running on: it is asked for again.
    assert!(s.w.rt.take_app_requests().contains(&AppRequest::ShowMain));
}

#[test]
fn the_panel_is_raised_has_no_frame_does_not_bring_bate_forward_and_goes_with_the_focus() {
    let mut s = shell();
    let p = open_panel(&mut s);
    let options = Scene::window_options(&*p.runtime()).clone();
    // `NSStatusWindowLevel`, as the web-view window's panel has.
    assert_eq!(options.level, WindowLevel::Status);
    assert!(options.borderless, "no title bar, buttons or border");
    assert!(!options.activating, "the app in front stays the active one");
    assert!(!options.resizable);
    // On the screen the pointer is on, as the web-view window places it.
    assert_eq!(options.place, quick_ask::PLACE);
    assert_eq!(
        options.place,
        WindowPlace::PointerScreenAnchored {
            anchor: Anchor::TOP,
            x: 0.5,
            y: 1.0 / 6.0
        }
    );

    // Gaining the keys keeps it; another window or app taking them puts it away.
    Scene::focus_changed(&mut *p.runtime(), true);
    assert!(p.is_open());
    Scene::focus_changed(&mut *p.runtime(), false);
    assert!(!p.is_open());
    assert!(s.w.rt.windows().is_empty());
    // The next press makes it again, empty.
    press_shortcut(&mut s);
    let again = panel_of(&s);
    assert!(again.is_open());
    assert_ne!(again.id(), p.id());
}

/// The Quick Ask panel is 560x340, placed with its top edge a sixth of the pointer screen down
/// and centred across the screen's width. The anchor and fraction come to the same corner across
/// screens of several sizes and places (the origin is the bottom left of the main screen, y going
/// up).
#[test]
fn the_panel_is_placed_centred_one_sixth_down_the_pointer_screen() {
    assert_eq!((quick_ask::WIDTH, quick_ask::HEIGHT), (560.0, 340.0));
    let WindowPlace::PointerScreenAnchored { anchor, x, y } = quick_ask::PLACE else {
        panic!("placed by an anchor");
    };
    let size = (f64::from(quick_ask::WIDTH), f64::from(quick_ask::HEIGHT));
    for (screen_x, screen_y, w, h) in [
        (0.0, 0.0, 1512.0, 982.0),
        (0.0, 0.0, 1280.0, 800.0),
        (-2560.0, 120.0, 2560.0, 1440.0),
        (1512.0, -300.0, 1920.0, 1080.0),
    ] {
        let area = Area::new(screen_x, screen_y, w, h);
        let (left, bottom) = place_anchored(area, size, anchor, f64::from(x), f64::from(y));
        let across = (w - size.0) / 2.0;
        let down = h / 6.0;
        assert!(
            (left - (screen_x + across)).abs() < 1.0,
            "left on {w}x{h}: {left}"
        );
        let top = screen_y + h - bottom - size.1;
        assert!(
            (top - down).abs() < 1.0,
            "the top edge's distance from the screen's top on {w}x{h}: {top}"
        );
    }
}

/// The menu bar is the first window's. With the panel in front, the items that show a chord go to
/// the panel when it has a shortcut for that chord, and it has none: they are the first window's,
/// which comes forward (the panel goes away as the keys leave it). The Edit items go to the box in
/// the panel that has the keys.
#[test]
fn with_the_panel_in_front_the_items_are_the_first_windows_and_the_edits_are_the_panels() {
    let mut s = shell();
    let p = open_panel(&mut s);
    s.w.rt.take_app_requests();
    p.runtime().take_app_requests();
    for chord in [
        KeyEvent::new(",").cmd(),
        KeyEvent::new("n").cmd(),
        KeyEvent::new("n").cmd().shift(),
        KeyEvent::new("f").cmd(),
        KeyEvent::new("k").cmd(),
    ] {
        assert!(
            !Scene::shortcut_chosen(&mut *p.runtime(), &chord),
            "{chord:?} is not the panel's"
        );
    }
    // Nothing of the first window moved by that, and the panel did not bring anything forward.
    assert!(p.runtime().take_app_requests().is_empty());
    assert!(s.w.rt.take_app_requests().is_empty());
    // The first window's item runs, and asks for its window.
    assert!(s.w.rt.press_menu(&["View", "Command Palette…"]));
    assert!(s.w.rt.take_app_requests().contains(&AppRequest::ShowMain));
    assert!(s.w.rt.state().palette.open);

    // The box has the keys: the Edit items are its own.
    panel_type(&p, "ripe pears");
    assert!(Scene::can_edit(&mut *p.runtime(), EditCommand::SelectAll));
    assert!(Scene::edit(&mut *p.runtime(), EditCommand::SelectAll));
    assert!(Scene::edit(&mut *p.runtime(), EditCommand::Cut));
    assert_eq!(
        node_of(&mut p.runtime(), "quick-text").expect("the box")["value"],
        ""
    );
    assert!(Scene::edit(&mut *p.runtime(), EditCommand::Undo));
    assert_eq!(
        node_of(&mut p.runtime(), "quick-text").expect("the box")["value"],
        "ripe pears"
    );
}

#[test]
fn escape_puts_the_panel_away() {
    let mut s = shell();
    let p = open_panel(&mut s);
    assert!(p.runtime().key_down(&KeyEvent::new("Escape")));
    assert!(!p.is_open());
    assert!(s.w.rt.windows().is_empty());
}

#[test]
fn the_bot_asked_last_is_first_the_next_time() {
    let home = Home::new("used");
    let mut setup = Setup::new();
    setup.home = Some(home.0.clone());
    let mut s = shell_from(setup);
    let p = open_panel(&mut s);
    choose_in(&p, "quick-bot", "Quill");
    panel_press(&p, "quick-shot-off");
    panel_press(&p, "quick-quote-off");
    panel_type(&p, "Hello");
    panel_press(&p, "quick-send");
    settle(&mut p.runtime(), |a| {
        a.state.idle() && quick_ask::is_asked(a)
    });
    press_shortcut(&mut s);
    assert!(!p.is_open());
    let again = open_panel(&mut s);
    assert_eq!(chosen(&mut again.runtime(), "quick-bot"), "Quill");
    assert_eq!(options_of_open(&again), ["Quill", "Maple"]);
}

/// The first two options of the bot select.
fn options_of_open(p: &Window<App>) -> Vec<String> {
    panel_press(p, "quick-bot");
    let options = options_of(&mut p.runtime(), "quick-bot");
    panel_press(p, "quick-bot");
    options.into_iter().take(2).collect()
}

// ---- Settings: the shortcut is taken from the system first ----

fn open_settings(s: &mut Shell) {
    press(&mut s.w, "settings");
    settle(&mut s.w.rt, |a| {
        a.state.pages.get("settings:quick").is_some()
    });
    s.w.rt.finish_rows();
}

#[test]
fn a_shortcut_the_system_gives_is_held_then_saved_and_the_old_one_is_let_go() {
    let mut s = shell();
    open_settings(&mut s);
    category(&mut s.w, "quick");
    press(&mut s.w, "settings-shortcut");
    assert!(s.w.rt.key_down(&KeyEvent::new("j").ctrl().alt()));
    assert_eq!(s.keys.held(), ["ctrl+alt+j"]);
    s.w.service.wait_request(|r| r["type"] == "set_quick_ask");
    assert_eq!(
        requests_of(&s.w.service, "set_quick_ask")[0]["shortcut"],
        "Ctrl+Alt+J"
    );
    settle(&mut s.w.rt, |a| {
        a.state
            .pages
            .get("settings:quick")
            .is_some_and(|q| q["shortcut"] == "Ctrl+Alt+J")
            && a.state.idle()
    });
    assert_eq!(
        s.keys.held(),
        ["ctrl+alt+j"],
        "the service's words change nothing"
    );
    // The new key opens the panel; the old one does nothing.
    s.keys.press("ctrl+alt+j");
    s.w.rt.run_proxied();
    assert_eq!(s.w.rt.windows().len(), 1);
}

#[test]
fn a_shortcut_cleared_is_let_go() {
    let mut s = shell();
    open_settings(&mut s);
    category(&mut s.w, "quick");
    press(&mut s.w, "settings-shortcut-clear");
    assert!(s.keys.held().is_empty());
    s.w.service.wait_request(|r| r["type"] == "set_quick_ask");
    assert_eq!(
        requests_of(&s.w.service, "set_quick_ask")[0]["shortcut"],
        Value::Null
    );
}

#[test]
fn a_key_another_app_holds_is_told_by_the_shortcut_and_is_not_kept() {
    let mut s = shell();
    s.keys.refuse("ctrl+alt+k");
    open_settings(&mut s);
    category(&mut s.w, "quick");
    press(&mut s.w, "settings-shortcut");
    assert!(s.w.rt.key_down(&KeyEvent::new("k").ctrl().alt()));
    s.w.rt.finish_rows();
    assert!(shows(
        &mut s.w.rt,
        "⌃⌥K is used by another app or by macOS: choose another"
    ));
    assert!(requests_of(&s.w.service, "set_quick_ask").is_empty());
    assert_eq!(s.keys.held(), [SPACE], "the old one still works");
    // Not the red banner of the window.
    assert!(!has_key(&mut s.w.rt, "error"));
}

#[test]
fn a_key_that_was_taken_at_the_start_is_asked_for_again_when_settings_opens() {
    let keys = RecordedKeys::default();
    keys.refuse(SPACE);
    let mut setup = Setup::new();
    setup.keys = keys.clone();
    let mut s = shell_from(setup);
    assert!(s.keys.held().is_empty());
    open_settings(&mut s);
    category(&mut s.w, "quick");
    s.w.rt.finish_rows();
    assert!(shows(
        &mut s.w.rt,
        "⌃⌥Space is used by another app or by macOS: choose another"
    ));
    // The other app lets go; the next visit gets the key.
    keys.allow(SPACE);
    press(&mut s.w, native::settings::BACK);
    settle(&mut s.w.rt, |a| a.state.idle());
    open_settings(&mut s);
    settle(&mut s.w.rt, |a| a.state.idle());
    assert_eq!(keys.held(), [SPACE]);
}

// ---- Notifications and the Dock's badge ----

fn question(id: &str, kind: &str, target: &str) -> Value {
    json!({"type": "question", "question": id, "title": "Run a command?",
        "options": ["Approve", "Conversation", "Always", "Deny"], "kind": kind, "target": target,
        "folder": "orchard"})
}

fn posted(s: &mut Shell, count: usize) {
    let notes = s.notes.clone();
    settle(&mut s.w.rt, move |_| notes.posts().len() >= count);
}

#[test]
fn a_turn_that_ends_in_the_background_is_marked_seen_once_when_the_window_comes_back() {
    let mut s = shell_from(Setup {
        open: Some("b1"),
        ..Setup::new()
    });
    s.notes.set_frontmost(false);
    say(
        &mut s.w,
        "b1",
        json!({"type": "turn_end", "reason": "done"}),
    );
    barrier(&mut s.w);
    assert!(
        requests_of(&s.w.service, "mark_seen").is_empty(),
        "nothing is marked while Bate is in the background"
    );
    s.notes.set_frontmost(true);
    let service = &s.w.service;
    settle(&mut s.w.rt, |_| {
        !requests_of(service, "mark_seen").is_empty()
    });
    barrier(&mut s.w);
    assert_eq!(requests_of(&s.w.service, "mark_seen").len(), 1);
}

#[test]
fn a_question_for_a_bot_that_is_not_in_front_is_posted_with_what_it_asks() {
    let mut s = shell_from(Setup {
        open: Some("b1"),
        ..Setup::new()
    });
    s.notes.set_frontmost(true);
    say(&mut s.w, "b2", question("q1", "run", "ls -l"));
    posted(&mut s, 1);
    let post = &s.notes.posts()[0];
    assert_eq!(post.bot, "b2");
    assert_eq!(post.conversation, "c-b2");
    assert_eq!(post.question, "q1");
    assert_eq!(post.notice.title, "Needs you");
    assert_eq!(post.notice.body, "Quill: Run a command?\nls -l");
    assert!(post.notice.actions);
    assert_eq!(post.identifier(), "b2\nc-b2\nq1");
}

#[test]
fn a_question_for_the_chat_in_front_is_not_posted_but_is_when_bate_is_not_in_front() {
    let mut s = shell_from(Setup {
        open: Some("b1"),
        ..Setup::new()
    });
    s.notes.set_frontmost(true);
    say(&mut s.w, "b1", question("q1", "run", "ls -l"));
    barrier(&mut s.w);
    assert!(s.notes.posts().is_empty(), "the card is in the chat");
    s.notes.set_frontmost(false);
    say(&mut s.w, "b1", question("q2", "run", "ls -a"));
    posted(&mut s, 1);
    assert_eq!(s.notes.posts()[0].question, "q2");
}

#[test]
fn a_question_is_posted_when_another_screen_is_in_front_of_the_chat() {
    let mut s = shell_from(Setup {
        open: Some("b1"),
        ..Setup::new()
    });
    s.notes.set_frontmost(true);
    open_settings(&mut s);
    say(&mut s.w, "b1", question("q1", "run", "ls -l"));
    posted(&mut s, 1);
}

#[test]
fn a_chat_under_the_panel_is_not_in_sight_and_one_beside_it_is() {
    let mut s = shell_from(Setup {
        open: Some("b1"),
        ..Setup::new()
    });
    s.notes.set_frontmost(true);
    barrier(&mut s.w);
    s.w.rt.update(|app, _| {
        app.side.fit(1280.0);
        app.go(native::app::Screen::Routines);
    });
    say(&mut s.w, "b1", question("q1", "run", "ls -l"));
    barrier(&mut s.w);
    assert!(s.notes.posts().is_empty(), "the card is in the chat");
    let seen = requests_of(&s.w.service, "mark_seen").len();
    s.w.rt.update(|app, _| app.side.fit(900.0));
    say(&mut s.w, "b1", question("q2", "run", "ls -a"));
    posted(&mut s, 1);
    assert_eq!(s.notes.posts()[0].question, "q2");
    say(
        &mut s.w,
        "b1",
        json!({"type": "turn_end", "reason": "done"}),
    );
    barrier(&mut s.w);
    assert_eq!(requests_of(&s.w.service, "mark_seen").len(), seen);
    // The panel is shut: now it is read.
    s.w.rt.update(|app, _| {
        native::panel::close(app);
    });
    barrier(&mut s.w);
    assert_eq!(requests_of(&s.w.service, "mark_seen").len(), seen + 1);
}

#[test]
fn a_notified_question_is_not_left_under_the_changes_when_its_bot_is_opened() {
    let mut s = shell_from(Setup {
        open: Some("b1"),
        ..Setup::new()
    });
    s.notes.set_frontmost(true);
    barrier(&mut s.w);
    s.w.rt.update(|app, _| app.side.fit(900.0));
    press(&mut s.w, "conversation-chip");
    press(&mut s.w, "foot-changes");
    barrier(&mut s.w);
    say(&mut s.w, "b1", question("q1", "run", "ls -l"));
    posted(&mut s, 1);
    s.w.rt.update(|app, _| {
        app.open("b1");
        assert!(app.chat_in_sight() && !app.changes.is_open());
    });
}

#[test]
fn a_secret_and_a_question_that_is_asked_every_time_have_no_buttons() {
    let mut s = shell();
    say(
        &mut s.w,
        "b2",
        json!({"type": "question", "question": "q1", "title": "Type the password for the shop",
            "options": ["Deny"], "kind": "secret", "secret": {"name": "shop-password", "site": "shop.example"}}),
    );
    say(
        &mut s.w,
        "b3",
        question("q2", "apple_change", "Send a message to Ada"),
    );
    posted(&mut s, 2);
    let posts = s.notes.posts();
    assert!(posts.iter().all(|p| !p.notice.actions));
    assert!(
        posts[0]
            .notice
            .body
            .contains("asks for a secret for shop.example")
    );
}

#[test]
fn a_click_on_the_notification_shows_the_bot() {
    let mut s = shell();
    say(&mut s.w, "b2", question("q1", "run", "ls -l"));
    posted(&mut s, 1);
    let id = s.notes.posts()[0].identifier();
    s.notes
        .click(&id, "com.apple.UNNotificationDefaultActionIdentifier");
    s.w.rt.run_proxied();
    settle(&mut s.w.rt, |a| {
        a.state.open.as_ref().is_some_and(|o| o.bot == "b2")
    });
    assert_eq!(requests_of(&s.w.service, "answer").len(), 0);
    // The app runs on with no window: the click asks for the first one to be shown.
    assert!(s.w.rt.take_app_requests().contains(&AppRequest::ShowMain));
}

#[test]
fn what_the_service_tells_is_posted_while_bate_is_not_in_front() {
    let mut s = shell();
    let notice = |kind: &str, title: &str| {
        json!({"type": "notice", "bot": "b2", "kind": kind, "title": title,
            "message": "Sorrel: the model server refused"})
    };
    s.w.service.send(notice("routine_failed", "Digest failed"));
    s.w.service
        .send(notice("routine_missed", "Digest\u{202e} did not run"));
    // A soft warning of the token limit is for the window only.
    s.w.service.send(
        json!({"type": "notice", "bot": "b2", "kind": "token_limit_warning",
            "message": "80%", "used": 8, "limit": 10, "percent": 80}),
    );
    barrier(&mut s.w);
    let posts = s.notes.posts();
    let said: Vec<_> = (posts.iter())
        .map(|p| (p.notice.title.as_str(), p.notice.actions))
        .collect();
    assert_eq!(said, [("Digest failed", false), ("A bot needs you", false)]);
    assert_eq!(posts[0].notice.body, "Sorrel: the model server refused");
    s.notes.click(&posts[0].identifier(), "");
    s.w.rt.run_proxied();
    settle(&mut s.w.rt, |a| {
        a.state.open.as_ref().is_some_and(|o| o.bot == "b2")
    });

    // In front, the row and the page say it.
    s.notes.set_frontmost(true);
    s.w.service.send(notice("several", "2 things to look at"));
    barrier(&mut s.w);
    assert_eq!(s.notes.posts().len(), 2);
}

#[test]
fn the_buttons_answer_that_question_once_or_deny_it() {
    let mut s = shell();
    say(&mut s.w, "b2", question("q1", "run", "ls -l"));
    say(&mut s.w, "b3", question("q2", "write", "notes/pears.md"));
    posted(&mut s, 2);
    let posts = s.notes.posts();
    s.notes.click(&posts[0].identifier(), "allow");
    s.notes.click(&posts[1].identifier(), "deny");
    s.w.rt.run_proxied();
    s.w.service
        .wait_request(|r| r["type"] == "answer" && r["question"] == "q2");
    let sent = requests_of(&s.w.service, "answer");
    let of = |question: &str| {
        sent.iter()
            .find(|r| r["question"] == question)
            .cloned()
            .expect("sent")
    };
    assert_eq!(of("q1")["bot"], "b2");
    assert_eq!(of("q1")["conversation"], "c-b2");
    assert_eq!(of("q1")["choice"], "Approve");
    assert_eq!(of("q2")["bot"], "b3");
    assert_eq!(of("q2")["choice"], "Deny");
}

#[test]
fn the_dock_badge_counts_the_conversations_that_need_the_person() {
    let mut s = shell();
    let now = needs_count(s.w.rt.state().state.attention.as_deref().expect("read"));
    assert_eq!(
        native::today::waiting(s.w.rt.state()),
        now,
        "the sidebar says the same"
    );
    assert_eq!(
        s.w.rt.state().shell.notices.badge(),
        Some(now),
        "set once the service has said"
    );
    // A bot asks: the count follows it, and is said once for each change.
    say(&mut s.w, "b2", question("q1", "run", "ls -l"));
    settle(&mut s.w.rt, |a| {
        a.state.idle() && a.shell.notices.badge() == Some(now + 1)
    });
    // An unchanged refresh does not set the badge again.
    let asks = requests_of(&s.w.service, "list_attention").len();
    barrier(&mut s.w);
    idle(&mut s.w);
    assert!(
        requests_of(&s.w.service, "list_attention").len() > asks,
        "the refresh ran"
    );
    let badges: Vec<Option<String>> =
        s.w.rt
            .take_app_requests()
            .into_iter()
            .map(|request| match request {
                AppRequest::Badge(label) => label,
                other => panic!("the window asked the application for {other:?}"),
            })
            .collect();
    let said = |n: usize| (n > 0).then(|| n.to_string());
    assert!(badges.len() >= 2, "{badges:?}");
    assert_eq!(badges.first(), Some(&said(now)), "{badges:?}");
    assert_eq!(badges.last(), Some(&said(now + 1)), "{badges:?}");
    assert_eq!(badges, [said(now), said(now + 1)]);
    assert!(
        badges.windows(2).all(|pair| pair[0] != pair[1]),
        "{badges:?}"
    );
    // A run that did not happen is counted too, though Today is not in front.
    let miss = json!({"firstDueMs": 1, "dueMs": 1, "count": 1, "why": "asleep"});
    s.w.service.answer(
        "list_today",
        json!({"runs": [], "spend": [], "briefs": [],
            "missed": [{"bot": "b1", "routine": "r7", "name": "Brief", "miss": miss}]}),
    );
    s.w.rt.update(|app, _| app.go(native::app::Screen::Chat));
    s.w.service
        .send(json!({"type": "routines_changed", "bot": "b1"}));
    settle(&mut s.w.rt, |a| {
        a.state.idle() && a.shell.notices.badge() == Some(now + 2)
    });
}

#[test]
fn notification_banners_obey_silent_quiet_hours_and_snooze_while_dock_badge_counts_on() {
    let mut s = shell();
    let initial_badge = s.w.rt.state().shell.notices.badge().unwrap_or(0);
    // Visiting and leaving Settings must never drop the shell-scoped notification policy.
    open_settings(&mut s);
    press(&mut s.w, native::settings::BACK);
    idle(&mut s.w);
    assert!(
        s.w.rt
            .state()
            .state
            .pages
            .get(native::notify::POLICY)
            .is_some(),
        "shell:notifications stays cached after leaving Settings"
    );

    let set_policy = |s: &mut Shell, policy: Value| {
        s.w.service.answer("get_notifications", policy.clone());
        s.w.service.send(json!({"type": "notifications_changed"}));
        settle(&mut s.w.rt, |a| {
            a.state.pages.get(native::notify::POLICY) == Some(&policy) && a.state.idle()
        });
        s.w.rt.finish_rows();
    };

    // 1. Silent suppresses banners while still updating the Dock badge.
    set_policy(
        &mut s,
        json!({"level": "silent", "quietStart": "", "quietEnd": "", "snoozeUntilMs": 0}),
    );
    say(&mut s.w, "b2", question("q-silent", "run", "ls -l"));
    settle(&mut s.w.rt, |a| {
        a.state.idle() && a.shell.notices.badge() == Some(initial_badge + 1)
    });
    barrier(&mut s.w);
    assert!(
        s.notes.posts().is_empty(),
        "silent policy must suppress macOS banners"
    );

    // 2. Active quiet hours (`21:00`..`08:00` covers `picture_now` 21:45) suppress banners.
    set_policy(
        &mut s,
        json!({"level": "approvals_only", "quietStart": "21:00", "quietEnd": "08:00", "snoozeUntilMs": 0}),
    );
    say(&mut s.w, "b2", question("q-quiet", "run", "ls -a"));
    barrier(&mut s.w);
    assert!(
        s.notes.posts().is_empty(),
        "quiet hours must suppress macOS banners"
    );

    // 3. Active temporary snooze suppresses banners even outside quiet hours.
    set_policy(
        &mut s,
        json!({
            "level": "approvals_only",
            "quietStart": "",
            "quietEnd": "",
            "snoozeUntilMs": picture_now() + 3_600_000,
        }),
    );
    say(&mut s.w, "b2", question("q-snoozed", "run", "pwd"));
    barrier(&mut s.w);
    assert!(
        s.notes.posts().is_empty(),
        "snooze must suppress macOS banners"
    );

    // 4. Clearing snooze resumes banners immediately.
    set_policy(
        &mut s,
        json!({"level": "approvals_only", "quietStart": "", "quietEnd": "", "snoozeUntilMs": 0}),
    );
    say(&mut s.w, "b2", question("q-live", "run", "whoami"));
    posted(&mut s, 1);
    assert_eq!(s.notes.posts()[0].question, "q-live");
}

#[test]
fn follow_clock_refreshes_now_before_observe_so_expired_snooze_does_not_suppress_banner() {
    let service = Fixture::start(Data::sample());
    let _machine = shell_made_up::install(&service, true);
    // A snooze far in the past (1970) that is expired under live system time, but would appear
    // active if a stale `app.now` (< 1_000_000) were used inside `notify::observe`.
    let expired_snooze_ms: i64 = 1_000_000;
    service.answer(
        "get_notifications",
        json!({
            "level": "approvals_only",
            "quietStart": "",
            "quietEnd": "",
            "snoozeUntilMs": expired_snooze_ms,
        }),
    );
    let notes = Recorder::default();
    let bridge = Bridge::start(service.socket().to_path_buf());
    // `now: None` enables `follow_clock == true`.
    let mut app = App::new(bridge, Zone::Fixed(0), None, None);
    app.set_voice(Box::new(Quiet));
    app.shell.notifier = Box::new(notes.clone());
    let mut rt = runtime(app, (1180.0, 760.0), 1.0, false);
    rt.update(|app, _| shell::start(app));
    settle(&mut rt, |a| {
        a.connected()
            && !a.state.bots.is_empty()
            && a.state.pages.get(native::notify::POLICY).is_some()
            && a.state.idle()
    });
    // Rewind `app.now` behind `expired_snooze_ms` to simulate an idle window whose cached clock
    // went stale before the incoming question frame arrived.
    rt.update(|app, _| {
        app.now = 500_000;
        assert!(
            app.now_ms() > expired_snooze_ms,
            "now_ms() returns live system time when follow_clock is true"
        );
    });
    service.say("b2", question("q-after-snooze", "run", "ls -l"));
    let seen = notes.clone();
    settle(&mut rt, move |_| !seen.posts().is_empty());
    assert!(
        rt.state().now > expired_snooze_ms,
        "take_in must refresh app.now before shell::observe"
    );
    assert_eq!(notes.posts().len(), 1);
    assert_eq!(notes.posts()[0].question, "q-after-snooze");
}

// ---- The first run ----

fn first_run() -> Shell {
    shell_from(Setup {
        signed_in: false,
        ..Setup::new()
    })
}

#[test]
fn with_no_model_the_middle_of_the_window_is_the_first_run() {
    let mut s = first_run();
    for words in [
        "Welcome to Bate",
        "Choose how your bots reach a model.",
        "Sign in with ChatGPT",
        "Claude API key",
        "Another model server",
        "Set up later",
    ] {
        assert!(shows(&mut s.w.rt, words), "{words}");
    }
    assert!(!shows(&mut s.w.rt, "Choose a bot"));
    assert!(
        !has_key(&mut s.w.rt, "first-url") && !has_key(&mut s.w.rt, "claude-key"),
        "the fields are folded"
    );
    // The three are one kind of choice: as wide and as high as each other.
    let [chatgpt, claude, server] = [
        "first-run-chatgpt",
        "first-claude/summary",
        "first-server/summary",
    ]
    .map(|key| by_key(&mut s.w.rt, key));
    for other in [claude, server] {
        assert_eq!(
            (other.x, other.w, other.h),
            (chatgpt.x, chatgpt.w, chatgpt.h)
        );
    }
    for command in ["get_chatgpt", "get_provider"] {
        assert!(!requests_of(&s.w.service, command).is_empty(), "{command}");
    }
}

#[test]
fn a_model_that_can_be_reached_shows_no_first_run() {
    let mut s = shell();
    assert!(!shows(&mut s.w.rt, "Welcome to Bate"));
    assert!(shows(
        &mut s.w.rt,
        "What needs you, and what your bots are doing."
    ));
}

#[test]
fn the_first_run_offers_another_account_and_shows_a_waiting_sign_in() {
    let mut s = first_run();
    assert!(!has_key(&mut s.w.rt, "first-run-another"));
    let state = Arc::new(Mutex::new(
        json!({"signedIn": false, "registered": true, "signingIn": null}),
    ));
    let answered = Arc::clone(&state);
    s.w.service.answer_with("get_chatgpt", move |_, _| {
        answered.lock().expect("lock").clone()
    });
    let changed = |s: &mut Shell, waiting: Value| {
        state.lock().expect("lock")["signingIn"] = waiting.clone();
        s.w.service.send(json!({"type": "chatgpt_changed"}));
        settle(&mut s.w.rt, |a| {
            a.state
                .pages
                .get("shell:chatgpt")
                .is_some_and(|c| c["signingIn"] == waiting && c["registered"] == true)
                && a.state.idle()
        });
        s.w.rt.finish_rows();
    };
    changed(&mut s, json!(null));
    press(&mut s.w, "first-run-another");
    let sent = s.w.service.wait_request(|r| r["type"] == "sign_in_chatgpt");
    assert_eq!(sent["another"], true);

    state.lock().expect("lock")["reusing"] = json!(true);
    changed(&mut s, json!("https://auth.example.net/waiting"));
    assert!(shows(&mut s.w.rt, "Waiting for your browser…"));
    assert!(shows(
        &mut s.w.rt,
        "If the page shows an error, cancel and sign in again."
    ));
    assert!(!has_key(&mut s.w.rt, "first-run-chatgpt"));
    for key in ["first-run-reopen", "first-run-another", "first-run-cancel"] {
        assert!(has_key(&mut s.w.rt, key), "{key}");
    }
    press(&mut s.w, "first-run-cancel");
    s.w.service
        .wait_request(|r| r["type"] == "cancel_chatgpt_sign_in");
    changed(&mut s, json!(null));
    assert!(has_key(&mut s.w.rt, "first-run-chatgpt"));
}

#[test]
fn a_failed_chatgpt_sign_in_is_gone_from_the_card_and_settings_with_the_next_news() {
    let mut s = first_run();
    let why = "ChatGPT did not come back to Bate.";
    s.w.service
        .send(json!({"type": "chatgpt_changed", "error": why}));
    settle(&mut s.w.rt, |a| {
        a.state.pages.saves.error("settings:run:chatgpt") == Some(why) && a.state.idle()
    });
    s.w.rt.finish_rows();
    assert!(shows(&mut s.w.rt, why));
    // A new attempt or a success, begun here or elsewhere: its frame has no error.
    s.w.service
        .send(json!({"type": "chatgpt_changed", "error": null}));
    settle(&mut s.w.rt, |a| {
        a.state.pages.saves.error("settings:run:chatgpt").is_none() && a.state.idle()
    });
    s.w.rt.finish_rows();
    assert!(!shows(&mut s.w.rt, why));
}

#[test]
fn sign_in_with_chatgpt_asks_the_service_and_opens_the_address_it_gives() {
    let mut s = first_run();
    press(&mut s.w, "first-run-chatgpt");
    s.w.service.wait_request(|r| r["type"] == "sign_in_chatgpt");
    settle(&mut s.w.rt, |a| a.state.idle());
    assert_eq!(s.w.rt.opened_urls(), ["https://auth.example.net/sign-in"]);
}

#[test]
fn a_sign_in_that_failed_in_the_browser_says_why_on_the_card() {
    let mut s = first_run();
    s.machine
        .sign_in_failed(&s.w.service, "The sign-in was cancelled.");
    settle(&mut s.w.rt, |a| native::first_run::failed(a).is_some());
    s.w.rt.finish_rows();
    assert!(shows(&mut s.w.rt, "The sign-in was cancelled."));
    assert!(shows(&mut s.w.rt, "Welcome to Bate"));
}

#[test]
fn a_model_server_needs_its_address_and_a_model_and_is_sent_trimmed() {
    let mut s = first_run();
    press(&mut s.w, "first-server/summary");
    assert!(has_key(&mut s.w.rt, "first-url"));
    let use_it = |s: &mut Shell| {
        node_of(&mut s.w.rt, "first-run-server").expect("the button")["disabled"] == true
    };
    assert!(use_it(&mut s), "no address and no model yet");
    type_into(&mut s.w, "first-url", " http://127.0.0.1:1234/v1 ");
    assert!(use_it(&mut s), "no model yet");
    type_into(&mut s.w, "first-model", " plum-1 ");
    type_into(&mut s.w, "first-key", " secret-key ");
    assert!(!use_it(&mut s));
    press(&mut s.w, "first-run-server");
    let sent = s.w.service.wait_request(|r| r["type"] == "set_provider");
    assert_eq!(sent["url"], "http://127.0.0.1:1234/v1");
    assert_eq!(sent["key"], "secret-key");
    // The service has a server now: the card goes, without a frame of the service's.
    settle(&mut s.w.rt, |a| native::first_run::needed(a) == Some(false));
    s.w.rt.finish_rows();
    assert!(!shows(&mut s.w.rt, "Welcome to Bate"));
    assert_eq!(
        s.machine.server().as_deref(),
        Some("http://127.0.0.1:1234/v1")
    );
}

#[test]
fn a_server_the_service_refuses_says_why_on_the_card() {
    let mut s = first_run();
    s.w.service.refuse(
        "set_provider",
        "bad_request",
        "that address is not a server",
    );
    press(&mut s.w, "first-server/summary");
    type_into(&mut s.w, "first-url", "nonsense");
    type_into(&mut s.w, "first-model", "plum-1");
    press(&mut s.w, "first-run-server");
    settle(&mut s.w.rt, |a| a.state.idle());
    s.w.rt.finish_rows();
    assert!(shows(&mut s.w.rt, "that address is not a server"));
    assert!(shows(&mut s.w.rt, "Welcome to Bate"));
}

/// A folder in the system's temporary files that is removed when it is dropped.
struct Home(std::path::PathBuf);

impl Home {
    fn new(name: &str) -> Home {
        let dir = std::env::temp_dir().join(format!("native-shell-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Home(dir)
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn set_up_later_puts_the_card_away_until_sign_in_is_pressed_and_is_kept() {
    let home = Home::new("later");
    let mut s = shell_from(Setup {
        signed_in: false,
        home: Some(home.0.clone()),
        ..Setup::new()
    });
    press(&mut s.w, "first-run-later");
    assert!(!shows(&mut s.w.rt, "Welcome to Bate"));
    assert!(shows(
        &mut s.w.rt,
        "What needs you, and what your bots are doing."
    ));
    assert!(has_key(&mut s.w.rt, "first-run-sign-in"));
    assert!(shows(&mut s.w.rt, "Set up a model"));
    // Kept: the next window of this home does not show the card.
    drop(s);
    let mut next = shell_from(Setup {
        signed_in: false,
        home: Some(home.0.clone()),
        ..Setup::new()
    });
    assert!(!shows(&mut next.w.rt, "Welcome to Bate"));
    press(&mut next.w, "first-run-sign-in");
    assert!(shows(&mut next.w.rt, "Welcome to Bate"));
    // And the sign-in's press is kept too: the card is back at the next start.
    drop(next);
    let again = shell_from(Setup {
        signed_in: false,
        home: Some(home.0.clone()),
        ..Setup::new()
    });
    let mut again = again;
    assert!(shows(&mut again.w.rt, "Welcome to Bate"));
}

#[test]
fn the_page_says_to_make_a_bot_when_there_is_none() {
    let mut s = shell_from(Setup {
        bots: false,
        after: Box::new(|service| service.change(|d| d.projects.clear())),
        ..Setup::new()
    });
    assert!(shows(
        &mut s.w.rt,
        "Make a bot with +, or start a project, to begin."
    ));
}

#[test]
fn signing_in_with_no_bot_makes_the_first_bot_and_opens_it_with_the_first_message() {
    let mut s = shell_from(Setup {
        signed_in: false,
        bots: false,
        ..Setup::new()
    });
    s.machine.sign_in(&s.w.service);
    settle(&mut s.w.rt, |a| {
        a.state.open.is_some() && a.state.loaded && a.state.idle()
    });
    s.w.rt.finish_rows();
    let created = requests_of(&s.w.service, "create_bot");
    assert_eq!(created.len(), 1);
    assert_eq!(created[0]["name"], "Scout");
    let set = &requests_of(&s.w.service, "set_bot")[0];
    assert_eq!(
        set["instructions"],
        "Answers questions and works on the files in its folder."
    );
    assert_eq!(set["avatar"], "compass");
    assert!(
        requests_of(&s.w.service, "set_model").is_empty(),
        "ChatGPT chooses its own"
    );
    let open = s.w.rt.state().state.open.clone().expect("open");
    assert_eq!(open.bot, set["bot"].as_str().expect("a bot"));
    assert_eq!(
        s.w.rt.state().text,
        "Say hello, then tell me three things you can do for me here."
    );
    assert_eq!(
        s.w.rt.focused().map(|k| k.to_string()),
        Some(COMPOSER.to_owned())
    );
    assert!(!shows(&mut s.w.rt, "Welcome to Bate"));
}

#[test]
fn a_model_server_chosen_on_the_card_is_the_model_of_the_first_bot() {
    let mut s = shell_from(Setup {
        signed_in: false,
        bots: false,
        ..Setup::new()
    });
    press(&mut s.w, "first-server/summary");
    type_into(&mut s.w, "first-url", "http://127.0.0.1:1234/v1");
    type_into(&mut s.w, "first-model", "plum-1");
    press(&mut s.w, "first-run-server");
    settle(&mut s.w.rt, |a| {
        a.state.open.is_some() && a.state.loaded && a.state.idle()
    });
    let saved = &requests_of(&s.w.service, "set_provider")[0];
    assert_eq!(saved["model"], "plum-1");
    // The service looks the model up at each turn: the bot gets none of its own.
    assert!(requests_of(&s.w.service, "set_model").is_empty());
}

#[test]
fn signing_in_when_there_are_bots_makes_none() {
    let mut s = first_run();
    s.machine.sign_in(&s.w.service);
    settle(&mut s.w.rt, |a| native::first_run::needed(a) == Some(false));
    idle(&mut s.w);
    assert!(requests_of(&s.w.service, "create_bot").is_empty());
}

#[test]
fn a_failure_while_making_the_first_bot_is_said_and_the_making_stops() {
    let mut s = shell_from(Setup {
        signed_in: false,
        bots: false,
        ..Setup::new()
    });
    s.w.service
        .refuse("create_bot", "bad_request", "a bot needs a folder");
    s.machine.sign_in(&s.w.service);
    settle(&mut s.w.rt, |a| native::first_run::failed(a).is_some());
    s.w.rt.finish_rows();
    assert!(shows(&mut s.w.rt, "a bot needs a folder"));
    assert!(requests_of(&s.w.service, "set_bot").is_empty());
}

// ---- A Claude API key ----

const MADE_UP_KEY: &str = "sk-ant-made-up";

/// The first run with no bot, the Claude choice open and the key typed.
fn claude() -> Shell {
    let mut s = shell_from(Setup {
        signed_in: false,
        bots: false,
        ..Setup::new()
    });
    press(&mut s.w, "first-claude/summary");
    type_into(&mut s.w, "claude-key", &format!(" {MADE_UP_KEY} "));
    s
}

/// What was asked of `check_provider`, once there are `count`.
fn checks(s: &mut Shell, count: usize) -> Vec<Value> {
    idle(&mut s.w);
    let asked = requests_of(&s.w.service, "check_provider");
    assert_eq!(asked.len(), count, "{asked:?}");
    asked
}

fn picked(s: &mut Shell, model: &str) -> bool {
    node_of(&mut s.w.rt, &format!("claude-pick-{model}")).expect("a model")["checked"] == true
}

#[test]
fn the_claude_choice_asks_for_the_key_alone_and_the_console_opens_only_when_pressed() {
    let mut s = claude();
    assert!(!has_key(&mut s.w.rt, "first-url"));
    assert!(!has_key(&mut s.w.rt, "claude-model"));
    assert!(shows(
        &mut s.w.rt,
        "Get a key in the Claude Console. Anthropic bills you for what the key uses."
    ));
    assert!(s.w.rt.opened_urls().is_empty(), "nothing opens by itself");
    press(&mut s.w, "claude-console/link-0");
    assert_eq!(
        s.w.rt.opened_urls(),
        ["https://platform.claude.com/settings/keys"]
    );
    assert!(
        !s.w.rt.tree().to_string().contains(MADE_UP_KEY),
        "the key is masked"
    );
    // One choice is open at a time.
    press(&mut s.w, "first-server/summary");
    assert!(!has_key(&mut s.w.rt, "claude-key") && has_key(&mut s.w.rt, "first-url"));
}

#[test]
fn a_claude_key_lists_its_models_is_checked_saved_and_makes_the_first_bot() {
    let mut s = claude();
    press(&mut s.w, "claude-continue");
    let asked = checks(&mut s, 1);
    assert_eq!(asked[0]["url"], "https://api.anthropic.com/v1");
    assert_eq!(asked[0]["key"], MADE_UP_KEY);
    assert!(asked[0].get("model").is_none());
    assert!(picked(&mut s, "claude-sonnet-made-up"), "preselected");
    press(&mut s.w, "claude-pick-claude-haiku-made-up");
    assert!(picked(&mut s, "claude-haiku-made-up"));
    assert!(!picked(&mut s, "claude-sonnet-made-up"));
    assert!(
        requests_of(&s.w.service, "set_provider").is_empty(),
        "nothing is kept before it was tried"
    );
    press(&mut s.w, "claude-use");
    settle(&mut s.w.rt, |a| {
        a.state.open.is_some() && a.state.loaded && a.state.idle()
    });
    s.w.rt.finish_rows();
    let tried = &requests_of(&s.w.service, "check_provider")[1];
    assert_eq!(tried["model"], "claude-haiku-made-up");
    let saved = &requests_of(&s.w.service, "set_provider")[0];
    assert_eq!(saved["url"], "https://api.anthropic.com/v1");
    assert_eq!(saved["key"], MADE_UP_KEY);
    assert_eq!(saved["model"], "claude-haiku-made-up");
    assert!(requests_of(&s.w.service, "set_model").is_empty());
    assert_eq!(requests_of(&s.w.service, "create_bot").len(), 1);
    assert_eq!(
        s.w.rt.state().text,
        "Say hello, then tell me three things you can do for me here."
    );
    assert_eq!(s.w.rt.state().forms.typed("claude-key"), None, "forgotten");
}

#[test]
fn a_claude_key_that_fails_says_why_and_keeps_what_was_typed() {
    let mut s = claude();
    s.w.service.refuse(
        "check_provider",
        "key_refused",
        "Anthropic does not accept this key.",
    );
    press(&mut s.w, "claude-continue");
    checks(&mut s, 1);
    assert!(shows(&mut s.w.rt, "Anthropic does not accept this key."));
    // A key that is refused gets no name to type: the key is what is wrong.
    assert!(!has_key(&mut s.w.rt, "claude-model"));
    assert_eq!(
        s.w.rt.state().forms.typed("claude-key"),
        Some(" sk-ant-made-up ")
    );
    // A new key takes the words about the old one away.
    type_into(&mut s.w, "claude-key", "x");
    assert!(!shows(&mut s.w.rt, "does not accept"));
}

#[test]
fn a_list_that_cannot_be_had_says_why_and_takes_a_typed_model() {
    for (code, why) in [
        ("unreachable", "Bate cannot reach api.anthropic.com."),
        ("server_error", "Anthropic's server answered with an error."),
    ] {
        let mut s = claude();
        s.w.service.refuse("check_provider", code, why);
        press(&mut s.w, "claude-continue");
        checks(&mut s, 1);
        assert!(shows(&mut s.w.rt, why), "{why}");
        assert!(has_key(&mut s.w.rt, "claude-continue"), "to try again");
        type_into(&mut s.w, "claude-model", "typed-1");
        // The check of the typed model says what is wrong with the account, and nothing is kept.
        s.w.service.refuse(
            "check_provider",
            "no_credit",
            "The account of this key has no credit.",
        );
        press(&mut s.w, "claude-use");
        checks(&mut s, 2);
        assert!(shows(&mut s.w.rt, "The account of this key has no credit."));
        assert_eq!(s.w.rt.state().forms.typed("claude-model"), Some("typed-1"));
        assert!(requests_of(&s.w.service, "set_provider").is_empty());
        // Put right, the same press goes through.
        s.w.service.answer("check_provider", json!({}));
        press(&mut s.w, "claude-use");
        settle(&mut s.w.rt, |a| native::first_run::needed(a) == Some(false));
        let saved = &requests_of(&s.w.service, "set_provider")[0];
        assert_eq!(saved["model"], "typed-1");
    }
}

#[test]
fn a_claude_key_is_added_replaced_and_removed_in_settings() {
    let mut s = shell_from(Setup {
        signed_in: false,
        open: Some("b1"),
        ..Setup::new()
    });
    press(&mut s.w, "settings");
    settle(&mut s.w.rt, |a| {
        a.state.pages.get("settings:provider").is_some() && a.state.idle()
    });
    s.w.rt.finish_rows();
    category(&mut s.w, "claude");
    let add = |s: &mut Shell, key: &str| {
        type_into(&mut s.w, "claude-key", key);
        press(&mut s.w, "claude-continue");
        idle(&mut s.w);
        press(&mut s.w, "claude-use");
        settle(&mut s.w.rt, |a| {
            a.forms.typed("claude-key").is_none() && a.state.idle()
        });
        s.w.rt.finish_rows();
    };
    add(&mut s, MADE_UP_KEY);
    assert!(shows(&mut s.w.rt, "Key saved"));
    assert!(!has_key(&mut s.w.rt, "claude-key"));
    // The window knows there is a model now, wherever it said there was none.
    settle(&mut s.w.rt, |a| native::first_run::needed(a) == Some(false));
    press(&mut s.w, "settings-claude-replace");
    add(&mut s, "sk-ant-made-up-two");
    let saved = requests_of(&s.w.service, "set_provider");
    assert_eq!(saved.last().expect("saved")["key"], "sk-ant-made-up-two");
    assert!(shows(&mut s.w.rt, "Key saved"));
    press(&mut s.w, "settings-claude-remove");
    settle(&mut s.w.rt, |a| {
        native::first_run::needed(a) == Some(true) && a.state.idle()
    });
    s.w.rt.finish_rows();
    let saved = requests_of(&s.w.service, "set_provider");
    assert_eq!(saved.last().expect("saved")["url"], "");
    assert!(has_key(&mut s.w.rt, "claude-key"));
    assert_eq!(s.machine.server(), None);
}

// ---- A check that is still running ----

/// Presses `use_key` while the answer to the check is kept back.
fn check_held(s: &mut Shell) {
    press(&mut s.w, "claude-continue");
    idle(&mut s.w);
    s.w.service.hold("check_provider");
    press(&mut s.w, "claude-use");
    s.w.service
        .wait_request(|r| r["type"] == "check_provider" && r.get("model").is_some());
}

/// The late answer comes: the Claude key was not saved.
fn came_late(s: &mut Shell, way: &str) {
    s.w.service.release("check_provider");
    idle(&mut s.w);
    for saved in requests_of(&s.w.service, "set_provider") {
        assert!(saved["key"] != MADE_UP_KEY, "{way}: {saved}");
    }
}

#[test]
fn a_check_left_on_the_card_saves_nothing_and_the_key_is_forgotten() {
    type Way = fn(&mut Shell);
    let ways: [(&str, Way); 4] = [
        ("Set up later", |s| press(&mut s.w, "first-run-later")),
        ("ChatGPT", |s| press(&mut s.w, "first-run-chatgpt")),
        ("Use this server", |s| {
            press(&mut s.w, "first-server/summary");
            type_into(&mut s.w, "first-url", "http://127.0.0.1:1234/v1");
            type_into(&mut s.w, "first-model", "plum-1");
            press(&mut s.w, "first-run-server");
        }),
        ("a changed key", |s| type_into(&mut s.w, "claude-key", "x")),
    ];
    for (way, leave) in ways {
        let mut s = claude();
        check_held(&mut s);
        leave(&mut s);
        came_late(&mut s, way);
        if way != "a changed key" {
            assert_eq!(s.w.rt.state().forms.typed("claude-key"), None, "{way}");
        }
        if way != "Use this server" {
            assert!(requests_of(&s.w.service, "create_bot").is_empty(), "{way}");
        }
    }
}

#[test]
fn a_typed_model_that_changes_ends_its_check() {
    let mut s = claude();
    s.w.service
        .refuse("check_provider", "server_error", "An error.");
    press(&mut s.w, "claude-continue");
    checks(&mut s, 1);
    s.w.service.answer("check_provider", json!({}));
    type_into(&mut s.w, "claude-model", "typed-1");
    s.w.service.hold("check_provider");
    press(&mut s.w, "claude-use");
    s.w.service.wait_request(|r| r["model"] == "typed-1");
    type_into(&mut s.w, "claude-model", "2");
    came_late(&mut s, "a changed model");
}

/// Settings, with a Claude key typed where there is no model yet.
fn claude_in_settings() -> Shell {
    let mut s = shell_from(Setup {
        signed_in: false,
        open: Some("b1"),
        ..Setup::new()
    });
    press(&mut s.w, "settings");
    settle(&mut s.w.rt, |a| {
        a.state.pages.get("settings:provider").is_some() && a.state.idle()
    });
    s.w.rt.finish_rows();
    category(&mut s.w, "claude");
    type_into(&mut s.w, "claude-key", MADE_UP_KEY);
    s
}

/// The typed key is checked and saved.
fn saved_claude(s: &mut Shell) {
    press(&mut s.w, "claude-continue");
    idle(&mut s.w);
    press(&mut s.w, "claude-use");
    settle(&mut s.w.rt, |a| {
        a.forms.typed("claude-key").is_none() && a.state.idle()
    });
    s.w.rt.finish_rows();
}

#[test]
fn a_check_left_in_settings_saves_nothing_and_the_key_is_forgotten() {
    type Way = fn(&mut Shell);
    let ways: [(&str, Way); 3] = [
        ("leaving Settings", |s| {
            press(&mut s.w, native::settings::BACK)
        }),
        ("ChatGPT", |s| {
            category(&mut s.w, "chatgpt");
            press(&mut s.w, "settings-sign-in");
        }),
        ("saving a server", |s| {
            category(&mut s.w, "model");
            type_into(&mut s.w, "settings:url", "http://127.0.0.1:1234/v1");
            press(&mut s.w, "settings-save");
        }),
    ];
    for (way, leave) in ways {
        let mut s = claude_in_settings();
        check_held(&mut s);
        leave(&mut s);
        came_late(&mut s, way);
        assert_eq!(s.w.rt.state().forms.typed("claude-key"), None, "{way}");
    }
    // Cancel, of a key that was to replace the saved one.
    let mut s = claude_in_settings();
    saved_claude(&mut s);
    press(&mut s.w, "settings-claude-replace");
    type_into(&mut s.w, "claude-key", "sk-ant-made-up-two");
    check_held(&mut s);
    press(&mut s.w, "settings-claude-cancel");
    s.w.service.release("check_provider");
    idle(&mut s.w);
    let saved = requests_of(&s.w.service, "set_provider");
    assert_eq!(saved.len(), 1, "{saved:?}");
    assert_eq!(s.w.rt.state().forms.typed("claude-key"), None);
}

#[test]
fn no_model_is_picked_while_the_check_runs() {
    let mut s = claude();
    check_held(&mut s);
    s.w.rt.press_key("claude-pick-claude-haiku-made-up");
    s.w.rt.finish_rows();
    assert!(picked(&mut s, "claude-sonnet-made-up"));
    assert!(!picked(&mut s, "claude-haiku-made-up"));
    s.w.service.release("check_provider");
}

#[test]
fn continue_is_answered_for_a_new_key_while_the_old_ones_list_is_on_its_way() {
    let mut s = claude();
    s.w.service.hold("check_provider");
    press(&mut s.w, "claude-continue");
    s.w.service.wait_request(|r| r["type"] == "check_provider");
    type_into(&mut s.w, "claude-key", "x");
    press(&mut s.w, "claude-continue");
    s.w.service.release("check_provider");
    checks(&mut s, 2);
    assert!(picked(&mut s, "claude-sonnet-made-up"), "of the new key");
}

#[test]
fn a_key_that_no_model_can_mend_gets_no_field_for_one() {
    for code in [
        "needs_workspace",
        "redirected",
        "no_credit",
        "request_refused",
    ] {
        let mut s = claude();
        s.w.service
            .refuse("check_provider", code, "Why it was refused.");
        press(&mut s.w, "claude-continue");
        checks(&mut s, 1);
        assert!(shows(&mut s.w.rt, "Why it was refused."), "{code}");
        assert!(!has_key(&mut s.w.rt, "claude-model"), "{code}");
    }
}

#[test]
fn the_window_says_which_bots_lost_their_model_until_that_is_put_away() {
    let mut s = shell_from(Setup {
        open: Some("b1"),
        ..Setup::new()
    });
    s.w.service
        .send(json!({"type": "models_reset", "bots": ["Maple", "Quill", "Bram"]}));
    barrier(&mut s.w);
    assert!(shows(
        &mut s.w.rt,
        "Maple, Quill and Bram no longer use the model chosen before: it belonged to a model \
         provider that is no longer used."
    ));
    press(&mut s.w, "models-reset-ok");
    assert!(!has_key(&mut s.w.rt, "models-reset"));
    // The service is told, so it does not say it again to the next window.
    s.w.service
        .wait_request(|r| r["type"] == "models_reset_seen");
}

#[test]
fn a_saved_claude_key_is_not_shown_again_as_a_model_server() {
    let mut s = claude_in_settings();
    saved_claude(&mut s);
    category(&mut s.w, "model");
    let url = node_of(&mut s.w.rt, "settings:url").expect("the server's field");
    assert_eq!(url["value"].as_str().unwrap_or(""), "", "{url}");
    assert!(!has_key(&mut s.w.rt, "settings-remove-key"));
    assert!(!shows(&mut s.w.rt, "(key saved; enter new to change)"));
}

#[test]
fn a_card_taller_than_its_window_keeps_the_main_button_in_view_and_says_that_it_scrolls() {
    let mut s = shell_from(Setup {
        signed_in: false,
        bots: false,
        size: (640.0, 640.0),
        ..Setup::new()
    });
    assert!(!has_key(&mut s.w.rt, "first-run-more"), "it all fits");
    press(&mut s.w, "first-claude/summary");
    type_into(&mut s.w, "claude-key", MADE_UP_KEY);
    press(&mut s.w, "claude-continue");
    idle(&mut s.w);
    for _ in 0..60 {
        s.w.rt.advance(1.0 / 60.0);
    }
    let button = by_key(&mut s.w.rt, "claude-use");
    assert!(button.y >= 0.0 && button.y + button.h <= 640.0);
    assert!(has_key(&mut s.w.rt, "first-run-more"));
}

#[test]
fn a_first_run_too_high_for_its_window_says_that_there_is_more_below() {
    let mut s = shell_from(Setup {
        signed_in: false,
        bots: false,
        size: (640.0, 480.0),
        ..Setup::new()
    });
    assert!(has_key(&mut s.w.rt, "first-run-more"));
}

// ---- A chat with no model ----

#[test]
fn a_chat_with_no_model_says_so_with_a_sign_in_and_cannot_send() {
    let mut s = shell_from(Setup {
        signed_in: false,
        open: Some("b1"),
        ..Setup::new()
    });
    assert!(shows(&mut s.w.rt, "Maple has no model to answer with yet."));
    assert!(has_key(&mut s.w.rt, "sign-in"));
    assert!(shows(&mut s.w.rt, "Set up a model"));
    assert!(!shows(&mut s.w.rt, "Sign in"));
    assert!(
        !has_key(&mut s.w.rt, "model-chip"),
        "the model is the sign-in's"
    );
    type_into(&mut s.w, COMPOSER, "Hello");
    assert_eq!(
        node_of(&mut s.w.rt, native::app::SEND).expect("Send")["disabled"],
        true
    );
    s.w.rt.update(|app, _| {
        assert!(!app.submit(false), "Enter does not send either");
    });
    assert!(requests_of(&s.w.service, "prompt").is_empty());
}

#[test]
fn the_sign_in_of_a_chat_closes_the_bot_and_shows_the_first_run() {
    let mut s = shell_from(Setup {
        signed_in: false,
        open: Some("b1"),
        ..Setup::new()
    });
    press(&mut s.w, "sign-in");
    assert!(s.w.rt.state().state.open.is_none());
    assert!(shows(&mut s.w.rt, "Welcome to Bate"));
}

#[test]
fn beside_a_bot_on_claude_code_the_sign_in_of_another_offers_no_second_one() {
    let mut s = shell_from(Setup {
        signed_in: false,
        open: Some("b1"),
        after: Box::new(|service| {
            service.change(|d| {
                d.bots[1]["agent"] = json!(["claude-agent-acp"]);
                d.bots[1]["wholeDisk"] = json!(true);
            });
        }),
        ..Setup::new()
    });
    assert!(
        !has_key(&mut s.w.rt, "model-chip"),
        "the model is the sign-in's"
    );
    press(&mut s.w, "sign-in");
    assert!(shows(&mut s.w.rt, "Welcome to Bate"));
    assert!(has_key(&mut s.w.rt, "first-run-chatgpt"));
    assert!(!has_key(&mut s.w.rt, "first-claude-plan/summary"));
    assert!(shows(
        &mut s.w.rt,
        "This bot can use Claude Code too: choose it in the bot's Settings, under Engine."
    ));
}

#[test]
fn an_agents_model_is_asked_for_and_not_said_to_be_in_use() {
    let mut s = shell_from(Setup {
        open: Some("b1"),
        after: Box::new(|service| {
            service.change(|d| {
                d.bots[0]["agent"] = json!(["scout-agent", "--acp"]);
                d.bots[0]["model"] = json!("model-one");
            });
        }),
        ..Setup::new()
    });
    assert_eq!(
        node_of(&mut s.w.rt, "model-chip").expect("the chip")["tooltip"],
        "Bate asks this bot's agent for model-one. Other bots keep their own."
    );
    press(&mut s.w, "model-chip");
    assert!(shows(
        &mut s.w.rt,
        "This bot's agent takes only model names it knows."
    ));
}

#[test]
fn an_installed_agent_needs_no_sign_in_and_has_its_model_chip() {
    let mut s = shell_from(Setup {
        signed_in: false,
        open: Some("b1"),
        after: Box::new(|service| {
            service.change(|d| d.bots[0]["agent"] = json!(["scout-agent", "--acp"]));
        }),
        ..Setup::new()
    });
    assert!(!shows(&mut s.w.rt, "has no model to answer with yet."));
    assert!(!has_key(&mut s.w.rt, "sign-in"));
    assert!(has_key(&mut s.w.rt, "model-chip"));
}

#[test]
fn a_chat_with_a_model_has_none_of_it() {
    let mut s = shell_from(Setup {
        open: Some("b1"),
        ..Setup::new()
    });
    assert!(!shows(&mut s.w.rt, "has no model to answer with yet."));
    assert!(has_key(&mut s.w.rt, "model-chip"));
}

// ---- Dictation ----

#[test]
fn the_dictate_button_focuses_the_box_and_starts_the_systems_dictation() {
    let mut s = shell_from(Setup {
        open: Some("b1"),
        ..Setup::new()
    });
    assert_eq!(s.dictation.started(), 0);
    press(&mut s.w, shell::DICTATE);
    assert_eq!(s.dictation.started(), 1);
    assert_eq!(
        s.w.rt.focused().map(|k| k.to_string()),
        Some(COMPOSER.to_owned())
    );
    assert!(!shows(&mut s.w.rt, UNAVAILABLE));
    // No request of the service: it is the Mac's own.
    assert!(requests_of(&s.w.service, "dictate").is_empty());
}

#[test]
fn dictation_that_is_off_says_where_to_turn_it_on_and_goes_when_it_starts() {
    let mut s = shell_from(Setup {
        open: Some("b1"),
        ..Setup::new()
    });
    s.dictation.turn_off();
    press(&mut s.w, shell::DICTATE);
    assert_eq!(s.dictation.started(), 0);
    assert!(shows(
        &mut s.w.rt,
        "Dictation is not available here: turn it on in System Settings, Keyboard"
    ));
    assert!(!has_key(&mut s.w.rt, "error"), "not the red banner");
}

// ---- The Keychain notice ----

#[test]
fn the_keychain_notice_shows_in_a_chat_only_while_macos_has_refused_the_service() {
    let mut s = shell_from(Setup {
        open: Some("b1"),
        after: Box::new(|service| service.answer("get_keychain", json!({"refused": true}))),
        ..Setup::new()
    });
    settle(&mut s.w.rt, |a| {
        a.state.pages.get("shell:keychain").is_some()
    });
    s.w.rt.finish_rows();
    assert!(shows(
        &mut s.w.rt,
        "Bate asks macOS again only when you say so."
    ));
    press(&mut s.w, "keychain-ask");
    let asked = s.w.service.wait_request(|r| r["type"] == "ask_keychain");
    assert_eq!(asked["type"], "ask_keychain");
    // The service says it is allowed now: the line goes.
    s.w.service
        .answer("get_keychain", json!({"refused": false}));
    s.w.service.send(json!({"type": "keychain_changed"}));
    settle(&mut s.w.rt, |a| {
        a.state
            .pages
            .get("shell:keychain")
            .is_some_and(|k| k["refused"] == false)
    });
    s.w.rt.finish_rows();
    assert!(!shows(
        &mut s.w.rt,
        "Bate asks macOS again only when you say so."
    ));
}

#[test]
fn a_quiet_notifier_says_nothing_and_a_window_not_made_ready_is_not_followed() {
    let quiet = native::notify::Quiet;
    assert!(
        quiet
            .post(&native::notify::Post {
                bot: "b1".into(),
                conversation: "c1".into(),
                question: "q".into(),
                notice: native::notify::notice_for(
                    "A",
                    &native::chat::Question {
                        question: "q".into(),
                        title: "t".into(),
                        detail: None,
                        options: vec![],
                        kind: None,
                        target: None,
                        secret: None,
                        folder: None,
                        asked_by: None,
                        agent: None,
                        risk: None,
                    }
                ),
            })
            .is_ok()
    );
    assert!(quiet.frontmost());
}

// ---- Hold to talk ----

fn in_front(s: &mut Shell, front: bool) {
    s.notes.set_frontmost(front);
    settle(&mut s.w.rt, |a| a.shell.talk.front == front);
}

#[test]
fn the_talk_key_is_taken_from_the_system_only_while_bate_is_in_front() {
    let mut s = shell();
    s.keys.allow(SPACE);
    // Quick Ask holds the sample's chord; the talk key is another one.
    s.w.rt
        .update(|app, _| native::settings_voice::set(app, Some("Ctrl+Alt+T")));
    assert_eq!(s.keys.held(), [SPACE], "in the background nothing is taken");
    in_front(&mut s, true);
    assert_eq!(s.keys.held(), [SPACE, "ctrl+alt+t"]);
    in_front(&mut s, false);
    assert_eq!(s.keys.held(), [SPACE]);
}

#[test]
fn a_talk_key_recorded_in_settings_is_kept_for_the_next_start_and_clear_turns_it_off() {
    let home = Home::new("talk-key");
    let mut s = shell_from(Setup {
        home: Some(home.0.clone()),
        ..Setup::new()
    });
    in_front(&mut s, true);
    open_settings(&mut s);
    category(&mut s.w, "voice");
    press(&mut s.w, "settings-talk-shortcut");
    assert!(s.w.rt.key_down(&KeyEvent::new("t").ctrl().alt()));
    s.w.rt.finish_rows();
    assert_eq!(s.keys.held(), [SPACE, "ctrl+alt+t"]);
    assert!(shows(&mut s.w.rt, "⌃⌥T"));
    let mut next = native::settings_voice::Key::default();
    next.keep_in(home.0.clone());
    assert_eq!(next.shortcut.as_deref(), Some("Ctrl+Alt+T"));

    press(&mut s.w, "settings-talk-shortcut-clear");
    assert_eq!(s.keys.held(), [SPACE]);
    assert!(shows(&mut s.w.rt, "Set a shortcut"));
    let mut off = native::settings_voice::Key::default();
    off.keep_in(home.0.clone());
    assert_eq!(off.shortcut, None, "off stays off");
}

#[test]
fn a_talk_key_another_app_holds_is_told_in_settings_and_the_old_one_stays() {
    let mut s = shell();
    s.w.rt
        .update(|app, _| native::settings_voice::set(app, Some("Ctrl+Alt+T")));
    in_front(&mut s, true);
    s.keys.refuse("ctrl+alt+j");
    open_settings(&mut s);
    category(&mut s.w, "voice");
    press(&mut s.w, "settings-talk-shortcut");
    assert!(s.w.rt.key_down(&KeyEvent::new("j").ctrl().alt()));
    s.w.rt.finish_rows();
    assert!(shows(
        &mut s.w.rt,
        "⌃⌥J is used by another app or by macOS: choose another"
    ));
    assert_eq!(s.keys.held(), [SPACE, "ctrl+alt+t"]);
    assert!(
        requests_of(&s.w.service, "set_quick_ask").is_empty(),
        "the service is not asked about a window's own key"
    );
}

#[test]
fn the_talk_key_yields_the_chord_to_quick_ask_whichever_comes_first() {
    // Bate is in front at the start and the talk key is the default, Quick Ask's chord: Quick
    // Ask has not been heard from when the window starts, and still gets its key.
    let s = shell_from(Setup {
        front: true,
        ..Setup::new()
    });
    assert_eq!(s.keys.held(), [SPACE]);
    assert_eq!(
        s.w.rt.state().shell.quick.shortcut(),
        Some("Ctrl+Alt+Space")
    );
    assert_eq!(s.w.rt.state().shell.talk.held(), None);

    // The other way round: the talk key holds the chord while Quick Ask has none, and lets it
    // go when Quick Ask is given it.
    let mut s = shell_from(Setup {
        front: true,
        after: Box::new(|service| {
            service.answer(
                "get_quick_ask",
                json!({"shortcut": null, "selection": true, "screenshot": false}),
            )
        }),
        ..Setup::new()
    });
    assert_eq!(s.keys.held(), [SPACE]);
    assert!(s.w.rt.state().shell.talk.held().is_some());
    s.w.service.answer(
        "get_quick_ask",
        json!({"shortcut": "Ctrl+Alt+Space", "selection": true, "screenshot": false}),
    );
    s.w.service.send(json!({"type": "quick_ask_changed"}));
    settle(&mut s.w.rt, |a| a.shell.quick.shortcut().is_some());
    assert_eq!(s.keys.held(), [SPACE]);
    assert_eq!(s.w.rt.state().shell.talk.held(), None);
    // Quick Ask lets go of it: the talk key has it back.
    s.w.service.answer(
        "get_quick_ask",
        json!({"shortcut": null, "selection": true, "screenshot": false}),
    );
    s.w.service.send(json!({"type": "quick_ask_changed"}));
    settle(&mut s.w.rt, |a| a.shell.quick.shortcut().is_none());
    assert!(s.w.rt.state().shell.talk.held().is_some());
    assert_eq!(s.keys.held(), [SPACE]);
}

#[test]
fn leaving_bate_while_the_key_is_held_stops_listening_and_lets_the_key_go() {
    let mut s = shell_from(Setup {
        open: Some("b1"),
        ..Setup::new()
    });
    let mock = native::voice::MockVoiceBackend::default();
    let mic = mock.clone();
    s.w.rt.update(move |app, _| {
        app.set_voice_backend(std::sync::Arc::new(mock));
        native::settings_voice::set(app, Some("Ctrl+Alt+T"));
    });
    in_front(&mut s, true);
    s.keys.edge("ctrl+alt+t", native::quick_ask::Edge::Down, 0);
    settle(&mut s.w.rt, |a| {
        *a.voice_state() == native::voice::VoiceState::Listening
    });
    in_front(&mut s, false);
    settle(&mut s.w.rt, |a| {
        *a.voice_state() == native::voice::VoiceState::Transcribing
    });
    assert_eq!(mic.finished_count(), 1);
    assert_eq!(s.keys.held(), [SPACE], "the key is free for other apps");
}

// ---- Goldens ----

#[test]
fn quick_ask_asking_looks_as_the_page_draws_it() {
    run_script(
        "shell/quick-asking",
        &["--quick", "--snapshots", "tests/snapshots"],
    );
}

#[test]
fn quick_ask_answering_looks_as_the_page_draws_it() {
    run_script(
        "shell/quick-answer",
        &["--quick", "--snapshots", "tests/snapshots"],
    );
}

#[test]
fn the_first_run_looks_as_the_page_draws_it() {
    run_script(
        "shell/first-run",
        &["--first-run", "--snapshots", "tests/snapshots"],
    );
}

#[test]
fn the_notices_of_a_chat_look_as_the_page_draws_them() {
    run_script(
        "shell/sign-in-notice",
        &["--signed-out", "--snapshots", "tests/snapshots"],
    );
}

// ---- Found without luck: the menu bar, the offer, the draft ----

/// The service keeps no shortcut, and neither switch is on.
/// No shortcut is kept until one is set, as the service would say it.
fn no_shortcut(service: &Fixture) {
    let kept = Arc::new(Mutex::new(
        json!({"shortcut": null, "selection": false, "screenshot": false}),
    ));
    let read = Arc::clone(&kept);
    service.answer_with("get_quick_ask", move |_, _| {
        read.lock().expect("lock").clone()
    });
    service.answer_with("set_quick_ask", move |_, request| {
        let mut now = kept.lock().expect("lock");
        now["shortcut"] = request["shortcut"].clone();
        Reply {
            data: now.clone(),
            then: vec![json!({"type": "quick_ask_changed"})],
        }
    });
}

const OFFER: &str = "quick-offer";

#[test]
fn ask_bate_in_the_menu_bar_opens_the_panel_without_a_shortcut() {
    let mut s = shell_from(Setup {
        after: Box::new(no_shortcut),
        ..Setup::new()
    });
    assert!(s.keys.held().is_empty());
    assert!(s.w.rt.press_tray_item(&["Quick Ask…"]));
    let p = panel_of(&s);
    assert!(p.is_open());
    settle_panel(&p);
    assert!(has_key(&mut p.runtime(), "quick-text"));
    // Pressed again, the panel that is open stays.
    assert!(s.w.rt.press_tray_item(&["Quick Ask…"]));
    assert!(Rc::ptr_eq(&p, &panel_of(&s)));
}

#[test]
fn the_offer_of_a_shortcut_suggests_a_free_one_and_is_answered_once() {
    let home = Home::new("offer");
    let offered = |keys: RecordedKeys| {
        shell_from(Setup {
            open: Some("b1"),
            home: Some(home.0.clone()),
            keys,
            after: Box::new(no_shortcut),
            ..Setup::new()
        })
    };
    // Another app holds the first candidate.
    let keys = RecordedKeys::default();
    keys.refuse("alt+shift+space");
    let mut s = offered(keys);
    assert!(shows(
        &mut s.w.rt,
        "Quick Ask from any app: ⌃⇧Space. Selected text and screenshots stay off."
    ));
    // The probe holds nothing.
    assert!(s.keys.held().is_empty());
    assert!(requests_of(&s.w.service, "set_quick_ask").is_empty());
    assert!(s.w.rt.press_key("quick-offer-set"));
    let set = s.w.service.wait_request(|r| r["type"] == "set_quick_ask");
    assert_eq!(set["shortcut"], "Ctrl+Shift+Space");
    assert_eq!(s.keys.held(), ["ctrl+shift+space"]);
    idle(&mut s.w);
    assert!(!has_key(&mut s.w.rt, OFFER));
    // What the service then says it keeps is what was set: the key stays held.
    barrier(&mut s.w);
    idle(&mut s.w);
    assert_eq!(s.keys.held(), ["ctrl+shift+space"]);
    drop(s);
    // Answered: not offered again, though no shortcut is kept.
    let mut s = offered(RecordedKeys::default());
    assert!(!has_key(&mut s.w.rt, OFFER));
}

#[test]
fn an_answer_asked_before_set_does_not_let_the_new_key_go() {
    let home = Home::new("offer-late");
    let mut s = shell_from(Setup {
        open: Some("b1"),
        home: Some(home.0.clone()),
        after: Box::new(no_shortcut),
        ..Setup::new()
    });
    // The service is asked what it keeps, and its answer is on the way when Set is pressed. It
    // is busy with that: what it says of the Set comes after.
    s.w.service.hold("get_quick_ask");
    s.w.service
        .answer("set_quick_ask", json!({"shortcut": "Alt+Shift+Space"}));
    s.w.service.hold("set_quick_ask");
    s.w.service.send(json!({"type": "quick_ask_changed"}));
    barrier(&mut s.w);
    assert!(s.w.rt.press_key("quick-offer-set"));
    s.w.service.wait_request(|r| r["type"] == "set_quick_ask");
    assert_eq!(s.keys.held(), ["alt+shift+space"]);
    // The service answers in the order it was asked: the old answer first.
    s.w.service.release("get_quick_ask");
    barrier(&mut s.w);
    assert_eq!(s.keys.held(), ["alt+shift+space"]);
    // Then the Set: the frame that says so, and its reply.
    s.w.service
        .answer("get_quick_ask", json!({"shortcut": "Alt+Shift+Space"}));
    s.w.service.send(json!({"type": "quick_ask_changed"}));
    s.w.service.release("set_quick_ask");
    idle(&mut s.w);
    barrier(&mut s.w);
    idle(&mut s.w);
    assert_eq!(s.keys.held(), ["alt+shift+space"]);
    assert!(!has_key(&mut s.w.rt, OFFER));
}

#[test]
fn not_now_ends_the_offer_and_change_opens_the_setting() {
    for (button, settings) in [("quick-offer-not-now", false), ("quick-offer-change", true)] {
        let home = Home::new(button);
        let offered = || {
            shell_from(Setup {
                open: Some("b1"),
                home: Some(home.0.clone()),
                after: Box::new(no_shortcut),
                ..Setup::new()
            })
        };
        let mut s = offered();
        assert!(s.w.rt.press_key(button), "{button} is there");
        idle(&mut s.w);
        assert!(!has_key(&mut s.w.rt, OFFER));
        assert_eq!(
            s.w.rt.state().screen == native::app::Screen::Settings,
            settings
        );
        assert!(requests_of(&s.w.service, "set_quick_ask").is_empty());
        drop(s);
        let mut s = offered();
        assert!(!has_key(&mut s.w.rt, OFFER));
    }
}

#[test]
fn no_shortcut_is_offered_before_a_bot_can_answer() {
    let mut s = shell_from(Setup {
        signed_in: false,
        open: Some("b1"),
        after: Box::new(no_shortcut),
        ..Setup::new()
    });
    assert!(!has_key(&mut s.w.rt, OFFER));
}

#[test]
fn escape_closes_the_panel_and_keeps_the_draft_until_it_is_sent() {
    let mut s = shell();
    let p = open_panel(&mut s);
    choose_in(&p, "quick-bot", "Quill");
    panel_type(&p, "Which plums");
    assert!(p.runtime().key_down(&KeyEvent::new("Escape")));
    let q = open_panel(&mut s);
    assert!(!Rc::ptr_eq(&p, &q));
    assert_eq!(
        node_of(&mut q.runtime(), "quick-text").expect("the box")["value"],
        "Which plums"
    );
    assert_eq!(chosen(&mut q.runtime(), "quick-bot"), "Quill");
}

#[test]
fn the_answer_can_be_copied_and_a_sent_question_leaves_no_draft() {
    let mut s = shell();
    let p = open_panel(&mut s);
    panel_type(&p, "Which plums?");
    panel_press(&p, "quick-send");
    settle(&mut p.runtime(), |a| {
        a.state.idle() && quick_ask::is_asked(a)
    });
    assert!(!has_key(&mut p.runtime(), "quick-copy"));
    s.w.service.say(
        "b1",
        json!({"type": "text", "delta": "The late blue ones."}),
    );
    settle(&mut p.runtime(), quick_ask::ready);
    p.runtime().finish_rows();
    panel_press(&p, "quick-copy");
    assert_eq!(
        p.runtime().clipboard().as_deref(),
        Some("The late blue ones.")
    );
    press_shortcut(&mut s);
    let q = open_panel(&mut s);
    assert_eq!(
        node_of(&mut q.runtime(), "quick-text").expect("the box")["value"],
        ""
    );
}

#[test]
fn an_offer_is_answered_only_by_a_shortcut_that_was_saved() {
    let home = Home::new("offer-save");
    let offered = |after: fn(&Fixture)| {
        shell_from(Setup {
            open: Some("b1"),
            home: Some(home.0.clone()),
            after: Box::new(after),
            ..Setup::new()
        })
    };
    // Another app takes the suggested one between the offer and the press: another is suggested.
    let mut s = offered(|service| {
        no_shortcut(service);
        service.refuse("set_quick_ask", "failed", "The disk is full.");
    });
    s.keys.refuse("alt+shift+space");
    assert!(s.w.rt.press_key("quick-offer-set"));
    s.w.rt.finish_rows();
    assert!(shows(&mut s.w.rt, "Quick Ask from any app: ⌃⇧Space."));
    // The service does not save it: the offer is made again the next time.
    assert!(s.w.rt.press_key("quick-offer-set"));
    s.w.service.wait_request(|r| r["type"] == "set_quick_ask");
    idle(&mut s.w);
    assert!(s.keys.held().is_empty(), "a refused save lets the key go");
    drop(s);
    let s = offered(no_shortcut);
    let mut s = s;
    assert!(has_key(&mut s.w.rt, OFFER));
}

#[test]
fn a_shortcut_already_kept_ends_the_offer_for_good() {
    let home = Home::new("offer-settings");
    let offered = |after: fn(&Fixture)| {
        shell_from(Setup {
            open: Some("b1"),
            home: Some(home.0.clone()),
            after: Box::new(after),
            ..Setup::new()
        })
    };
    drop(offered(|_| {}));
    let mut s = offered(no_shortcut);
    assert!(!has_key(&mut s.w.rt, OFFER));
}

#[test]
fn a_question_sent_and_then_closed_does_not_come_back_as_unsent() {
    let mut s = shell();
    // The service's answer to the question is late.
    s.w.service.hold("prompt");
    let p = open_panel(&mut s);
    panel_type(&p, "Which plums?");
    panel_press(&p, "quick-send");
    // Once it is sent the window shows it as on its way. Nothing comes back for it that would wake
    // the window: from then on it is the service that is waited for.
    settle(&mut p.runtime(), |a| !a.state.sending.is_empty());
    s.w.service.wait_request(|r| r["type"] == "prompt");
    assert!(p.runtime().key_down(&KeyEvent::new("Escape")));
    let q = open_panel(&mut s);
    assert_eq!(
        node_of(&mut q.runtime(), "quick-text").expect("the box")["value"],
        ""
    );
}
