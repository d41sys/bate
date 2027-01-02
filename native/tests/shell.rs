//! What the window does for the machine it runs on, against the made-up service: the shortcut that
//! opens Quick Ask and its panel, the notification for a bot that needs the person and the Dock's
//! badge, the first run and the sign-in notice of a chat, Dictation, and the Keychain notice. The
//! system's own parts (the hot key, the notification centre, Dictation) are replaced by ones that
//! keep what they are told; nothing is posted to the real machine.

#![cfg(feature = "gui")]

mod support;

use native::app::{App, COMPOSER, picture_now};
use native::bridge::Bridge;
use native::dictate;
use native::fixture::{Data, Fixture};
use native::notify::{FRONT_PID, Recorder};
use native::quick_ask::{self, Edge, Handed, RecordedKeys};
use native::shell::{self, RecordedDictation};
use native::shell_made_up::{self, Machine, SELECTED, SHOT};
use native::system::Quiet;
use native::voice::{VoiceEvent, VoiceState};
use native::window::{runtime, settle};
use native::zone::Zone;
use serde_json::{Value, json};
use std::rc::Rc;
use support::*;
use weft::{KeyEvent, Runtime, Window};

/// The window the person sits at, with every part that speaks to the machine put to be read.
struct Shell {
    w: World,
    machine: Machine,
    notes: Recorder,
    keys: RecordedKeys,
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
    /// What another app handed over before the service has answered.
    handed: Option<Handed>,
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
            handed: None,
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
    let bridge = Bridge::start(service.socket().to_path_buf());
    let mut app = App::new(bridge, Zone::Fixed(0), Some(picture_now()), setup.open);
    app.set_voice(Box::new(Quiet));
    notes.set_frontmost(setup.front);
    app.shell.notifier = Box::new(notes.clone());
    app.shell.dictation = Box::new(RecordedDictation::default());
    app.shell.quick.set_keys(Box::new(setup.keys.clone()));
    if let Some(home) = setup.home {
        app.shell.quick.keep_in(home.clone());
        app.shell.talk.keep_in(home.clone());
        app.shell.anywhere.key.keep_in(home.clone());
        app.shell.first_run.keep_in(home);
    }
    let mut rt = runtime(app, setup.size, 1.0, false);
    rt.update(|app, _| shell::start(app));
    if let Some(what) = setup.handed {
        rt.update(|app, act| quick_ask::handed(app, act, what));
    }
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
    }
}

fn shell() -> Shell {
    shell_from(Setup::new())
}

fn say(w: &mut World, bot: &str, entry: Value) {
    w.service.say(bot, entry);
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

/// The service is there again, another one than before, and answered all the panel asked it. What
/// it was asked last is held back, so the panel waits until then.
fn panel_connects_again(s: &Shell, p: &Window<App>) {
    s.w.service
        .send(json!({"type": "hello", "app": "appd", "protocols": [1], "pid": 2}));
    settle(&mut p.runtime(), |a| a.connected() && a.state.idle());
    p.runtime().finish_rows();
}

fn panel_loses_connection(s: &Shell, p: &Window<App>) {
    s.w.service.send(json!({"type": "connection_ended"}));
    settle(&mut p.runtime(), |a| !a.connected());
    p.runtime().finish_rows();
}

/// Asks `words` alone, with no selected text and no picture.
fn panel_asks(p: &Window<App>, words: &str) {
    panel_press(p, "quick-shot-off");
    panel_press(p, "quick-quote-off");
    panel_type(p, words);
    panel_press(p, "quick-send");
}

fn in_the_box(p: &Window<App>) -> Value {
    node_of(&mut p.runtime(), "quick-text").expect("the box")["value"].clone()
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
            "Which plums keep their shape?\n\n{}\n\nSelected text:\n{}\n\nAttached:\n- {SHOT}",
            quick_ask::TEXT_ALONE,
            quote.join("\n")
        )
    );
    assert!(sent[2]["nonce"].as_str().is_some_and(|n| !n.is_empty()));
}

#[test]
fn replace_puts_in_what_the_panel_shows_and_a_refusal_keeps_the_answer_to_copy() {
    let mut s = shell();
    shell_made_up::reply_to_prompts(&s.w.service, "```\nBlue **plums** hold.\n```");
    s.w.service
        .refuse("quick_replace", "helper_failed", "Other text is selected");
    let p = open_panel(&mut s);
    panel_press(&p, "quick-shot-off");
    panel_press(&p, "quick-request-shorter");
    panel_press(&p, "quick-send");
    settle(&mut p.runtime(), |a| {
        quick_ask::is_asked(a) && quick_ask::ready(a)
    });
    p.runtime().finish_rows();
    assert!(panel_shows(&p, "Blue **plums** hold."));
    panel_press(&p, "quick-replace");
    let sent = s.w.service.wait_request(|r| r["type"] == "quick_replace");
    assert_eq!(sent["field"], 7);
    assert_eq!(sent["text"], "Blue **plums** hold.");
    settle(&mut p.runtime(), |a| a.state.idle());
    p.runtime().finish_rows();
    assert!(p.is_open());
    assert!(panel_shows(&p, "Other text is selected"));
    assert!(has_key(&mut p.runtime(), "quick-copy"));
    assert!(has_key(&mut p.runtime(), "quick-replace"));

    // It may have gone in: not twice.
    s.w.service
        .refuse("quick_replace", "helper_unsure", "It may be there");
    panel_press(&p, "quick-replace");
    settle(&mut p.runtime(), |a| a.state.idle());
    p.runtime().finish_rows();
    assert!(panel_shows(&p, "It may be there"));
    assert!(!has_key(&mut p.runtime(), "quick-replace"));
    assert!(has_key(&mut p.runtime(), "quick-copy"));

    // It went in: the panel makes way for the app it stands in.
    let mut s = shell();
    shell_made_up::reply_to_prompts(&s.w.service, "Blue plums hold.");
    let p = open_panel(&mut s);
    panel_press(&p, "quick-shot-off");
    panel_press(&p, "quick-request-shorter");
    panel_press(&p, "quick-send");
    settle(&mut p.runtime(), |a| {
        quick_ask::is_asked(a) && quick_ask::ready(a)
    });
    p.runtime().finish_rows();
    panel_press(&p, "quick-replace");
    let open = p.clone();
    settle(&mut p.runtime(), move |a| a.state.idle() && !open.is_open());
}

#[test]
fn an_answer_to_a_question_that_went_before_the_selected_text_was_read_cannot_replace_it() {
    let mut s = shell();
    shell_made_up::reply_to_prompts(&s.w.service, "Blue plums hold.");
    s.w.service.hold("quick_context");
    press_shortcut(&mut s);
    let p = panel_of(&s);
    settle(&mut p.runtime(), |a| {
        a.connected() && !a.state.bots.is_empty()
    });
    p.runtime().finish_rows();
    panel_type(&p, "Which plums?");
    panel_press(&p, "quick-send");
    settle(&mut p.runtime(), |a| {
        a.state
            .open
            .as_ref()
            .is_some_and(|o| o.conversation.is_some())
    });
    let sent = s.w.service.wait_request(|r| r["type"] == "prompt");
    assert_eq!(sent["text"], "Which plums?");
    s.w.service.release("quick_context");
    settle(&mut p.runtime(), |a| {
        quick_ask::is_asked(a) && quick_ask::ready(a)
    });
    p.runtime().finish_rows();
    assert!(panel_shows(&p, "Blue plums hold."));
    assert!(!has_key(&mut p.runtime(), "quick-replace"));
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

// ---- "Ask Bate" in the Services menu ----

/// Another app hands `what` to Bate.
fn hand(s: &mut Shell, what: Handed) {
    s.w.rt.update(|app, act| quick_ask::handed(app, act, what));
    s.w.rt.run_proxied();
}

fn text_from_app(text: &str) -> Handed {
    Handed {
        text: text.to_owned(),
        ..Handed::default()
    }
}

/// A folder for a test's files, removed when dropped.
struct Files(std::path::PathBuf);

impl Files {
    fn new(tag: &str) -> Files {
        let dir =
            std::env::temp_dir().join(format!("native-services-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a folder");
        Files(dir)
    }

    fn file(&self, name: &str, bytes: u64) -> std::path::PathBuf {
        let path = self.0.join(name);
        let file = std::fs::File::create(&path).expect("a file");
        file.set_len(bytes).expect("its size");
        path
    }
}

impl Drop for Files {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn bots_attached_to(s: &Shell) -> Vec<(Value, Value)> {
    requests_of(&s.w.service, "attach")
        .iter()
        .map(|r| (r["bot"].clone(), r["name"].clone()))
        .collect()
}

#[test]
fn text_from_another_app_is_quoted_whole_and_what_is_written_stays() {
    let mut s = shell();
    let text = "Blue plums 🫐\n\nkeep their shape.\nĐúng vậy.";
    hand(&mut s, text_from_app(text));
    let p = panel_of(&s);
    assert!(p.is_open());
    settle_panel(&p);
    assert!(panel_shows(&p, "Blue plums"));
    panel_press(&p, "quick-shot-off");
    panel_type(&p, "Is this so?");
    // Again, with the panel up and words in it.
    hand(&mut s, text_from_app("And pears?"));
    assert!(
        Rc::ptr_eq(&p, &panel_of(&s)),
        "the panel that is up takes it"
    );
    p.runtime().run_proxied();
    p.runtime().finish_rows();
    assert!(requests_of(&s.w.service, "prompt").is_empty());
    panel_press(&p, "quick-send");
    settle(&mut p.runtime(), |a| {
        a.state.idle() && quick_ask::is_asked(a)
    });
    assert_eq!(
        requests_of(&s.w.service, "prompt")[0]["text"],
        format!(
            "Is this so?\n\n{}\n\nSelected text:\n> Blue plums 🫐\n> \n> keep their shape.\n> Đúng vậy.\n> \n> And pears?",
            quick_ask::TEXT_ALONE
        )
    );
}

#[test]
fn a_text_that_is_too_long_says_it_was_cut_beside_the_question_and_in_it() {
    let mut s = shell();
    // The longest a character can be in the line to the service, and a mark for each line.
    let most = "\u{1}\n".repeat(quick_ask::MOST_TEXT / 2);
    hand(&mut s, text_from_app(&most));
    let p = panel_of(&s);
    settle_panel(&p);
    assert!(panel_shows(&p, "Selected text: “"));
    hand(&mut s, text_from_app("And pears?"));
    p.runtime().run_proxied();
    p.runtime().finish_rows();
    assert!(panel_shows(
        &p,
        "Selected text (first 100,000 characters): “"
    ));
    panel_press(&p, "quick-shot-off");
    panel_type(&p, "Is this so?");
    panel_press(&p, "quick-send");
    settle(&mut p.runtime(), |a| {
        a.state.idle() && quick_ask::is_asked(a)
    });
    let sent = requests_of(&s.w.service, "prompt");
    let text = sent[0]["text"].as_str().expect("the question");
    assert!(text.contains("Selected text (only its first 100,000 characters):\n> \u{1}\n"));
    assert_eq!(text.matches('\u{1}').count(), quick_ask::MOST_TEXT / 2);
}

#[test]
fn the_return_that_chose_the_service_does_not_send_what_was_written_before() {
    let mut s = shell();
    let p = open_panel(&mut s);
    panel_type(&p, "Half a question");
    press_shortcut(&mut s);
    hand(&mut s, text_from_app("Blue plums"));
    let p = panel_of(&s);
    settle_panel(&p);
    assert!(p.runtime().focus("quick-text"));
    p.runtime().key_down(&KeyEvent::new("Enter"));
    assert!(quick_ask::is_writing(p.runtime().state()));
    assert!(requests_of(&s.w.service, "new_conversation").is_empty());
}

#[test]
fn files_from_another_app_go_to_the_chosen_bot_with_send_and_not_before() {
    let files = Files::new("send");
    let what = Handed {
        files: vec![
            files.file("plums.txt", 3),
            files.file("film.mov", native::attach::MAX + 1),
            files.0.clone(),
            files.file("pears.txt", 4),
        ],
        ..Handed::default()
    };
    let mut s = shell();
    hand(&mut s, what.clone());
    let p = panel_of(&s);
    settle_panel(&p);
    for words in [
        "plums.txt",
        "pears.txt",
        "film.mov",
        "a file may be at most 25 MiB",
        "a folder cannot be attached, only files",
    ] {
        assert!(panel_shows(&p, words), "{words}");
    }
    // Put away, it has left nothing anywhere, and the next panel has none of it.
    press_shortcut(&mut s);
    assert!(!p.is_open());
    let p = open_panel(&mut s);
    assert!(!panel_shows(&p, "plums.txt"));
    assert!(bots_attached_to(&s).is_empty());

    hand(&mut s, what);
    p.runtime().run_proxied();
    p.runtime().finish_rows();
    panel_press(&p, "quick-shot-off");
    panel_press(&p, "quick-quote-off");
    panel_type(&p, "Compare these");

    // One that cannot go is not left out of the question unsaid.
    s.w.service.refuse("attach", "internal", "the disk is full");
    panel_press(&p, "quick-send");
    settle(&mut p.runtime(), |a| {
        a.state.idle() && quick_ask::is_writing(a)
    });
    p.runtime().finish_rows();
    assert!(panel_shows(&p, "“plums.txt” could not be attached"));
    assert!(requests_of(&s.w.service, "prompt").is_empty());
    assert!(requests_of(&s.w.service, "new_conversation").is_empty());

    s.w.service.answer_with(
        "attach",
        |_, r| json!({"path": format!("attachments/{}", r["name"].as_str().unwrap())}),
    );
    let before = bots_attached_to(&s).len();
    choose_in(&p, "quick-bot", "Quill");
    panel_press(&p, "quick-send");
    settle(&mut p.runtime(), |a| {
        a.state.idle() && quick_ask::is_asked(a)
    });
    assert_eq!(
        bots_attached_to(&s)[before..],
        [
            (json!("b2"), json!("plums.txt")),
            (json!("b2"), json!("pears.txt"))
        ]
    );
    let prompts = requests_of(&s.w.service, "prompt");
    assert_eq!(prompts.len(), 1);
    assert_eq!(prompts[0]["bot"], "b2");
    assert_eq!(
        prompts[0]["text"],
        "Compare these\n\nAttached:\n- attachments/plums.txt\n- attachments/pears.txt"
    );
}

/// The panel goes on until the service was asked for what it holds back: no answer wakes the panel
/// then, as [`settle`] needs.
fn until_asked(p: &Window<App>, asked: impl Fn() -> bool) {
    let by = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !asked() {
        assert!(std::time::Instant::now() < by, "the service was not asked");
        p.runtime().run_proxied();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

#[test]
fn a_question_lost_with_the_connection_is_in_the_box_again_and_one_that_arrived_is_asked() {
    let mut s = shell();
    s.w.service.answer("prompt", json!({}));
    s.w.service.hold("prompt");
    let p = open_panel(&mut s);
    panel_asks(&p, "Which plums?");
    until_asked(&p, || !requests_of(&s.w.service, "prompt").is_empty());
    panel_connects_again(&s, &p);
    assert!(quick_ask::is_writing(p.runtime().state()));
    assert_eq!(in_the_box(&p), "Which plums?");
    assert!(panel_shows(&p, "The connection to the service was lost"));

    // This service wrote it down before it went away.
    let mut s = shell();
    s.w.service.hold("prompt");
    let p = open_panel(&mut s);
    panel_asks(&p, "Which plums?");
    until_asked(&p, || !requests_of(&s.w.service, "prompt").is_empty());
    panel_connects_again(&s, &p);
    assert!(quick_ask::is_asked(p.runtime().state()));
}

#[test]
fn a_panel_closed_while_the_service_is_away_gives_its_question_to_the_next_one() {
    let mut s = shell();
    s.w.service.hold("prompt");
    let p = open_panel(&mut s);
    panel_asks(&p, "Which plums?");
    until_asked(&p, || !requests_of(&s.w.service, "prompt").is_empty());
    panel_loses_connection(&s, &p);
    assert!(p.runtime().key_down(&KeyEvent::new("Escape")));
    assert!(!p.is_open());
    let q = open_panel(&mut s);
    assert_eq!(in_the_box(&q), "Which plums?");
}

#[test]
fn a_follow_up_lost_with_the_connection_can_be_asked_again() {
    let mut s = shell();
    shell_made_up::reply_to_prompts(&s.w.service, "Blue plums hold.");
    let p = open_panel(&mut s);
    panel_asks(&p, "Which plums?");
    settle(&mut p.runtime(), |a| {
        quick_ask::is_asked(a) && quick_ask::ready(a)
    });
    p.runtime().finish_rows();
    s.w.service.answer("prompt", json!({}));
    s.w.service.hold("prompt");
    panel_press(&p, "quick-refine-shorter");
    until_asked(&p, || requests_of(&s.w.service, "prompt").len() == 2);
    panel_connects_again(&s, &p);
    assert!(panel_shows(&p, "The connection to the service was lost"));
    assert!(has_key(&mut p.runtime(), quick_ask::REFINEMENTS_ROW));

    // Nothing is sent while there is no service, and that is said at once.
    panel_loses_connection(&s, &p);
    panel_press(&p, "quick-refine-shorter");
    assert!(has_key(&mut p.runtime(), quick_ask::REFINEMENTS_ROW));
    assert_eq!(requests_of(&s.w.service, "prompt").len(), 2);
}

#[test]
fn the_draft_of_the_bots_own_chat_does_not_take_the_place_of_the_question() {
    let mut s = shell();
    s.w.service.change(|d| {
        d.drafts
            .insert("c-b1".to_owned(), "Buy a ladder".to_owned());
        d.talks.get_mut("b1").expect("its chats").push(
            json!({"id": "c-b1-new", "bot": "b1", "createdAt": 0, "touchedAt": 0, "title": "",
                "name": "", "pinned": false, "archived": false, "busy": false}),
        );
    });
    s.w.service
        .answer("new_conversation", json!({"conversation": "c-b1-new"}));
    s.w.service.hold("new_conversation");
    let p = open_panel(&mut s);
    panel_press(&p, "quick-quote-off");
    panel_type(&p, "Which plums?");
    panel_press(&p, "quick-send");
    until_asked(&p, || {
        !requests_of(&s.w.service, "new_conversation").is_empty()
    });
    // The bot's own chat is read on the new connection, with its draft.
    panel_connects_again(&s, &p);
    assert!(quick_ask::is_writing(p.runtime().state()));
    s.w.service.release("new_conversation");
    panel_press(&p, "quick-send");
    settle(&mut p.runtime(), |a| {
        a.state.idle() && quick_ask::is_asked(a)
    });
    let prompt = &requests_of(&s.w.service, "prompt")[0];
    assert_eq!(
        prompt["text"],
        format!("Which plums?\n\nAttached:\n- {SHOT}")
    );
    assert!(requests_of(&s.w.service, "set_draft").is_empty());
}

/// A window that is slow takes in a whole reconnect before the panel looks: the service's `hello`,
/// its reply to the window's, and the bot's own chat read again.
#[test]
fn a_question_whose_conversation_was_lost_is_not_asked_in_the_bots_own_chat() {
    let mut s = shell();
    s.w.service.hold("new_conversation");
    let p = open_panel(&mut s);
    panel_asks(&p, "Which plums?");
    until_asked(&p, || {
        !requests_of(&s.w.service, "new_conversation").is_empty()
    });
    p.runtime().update(|app, act| {
        let reply = |line: &str, data: Value| {
            let asked: Value = serde_json::from_str(line).expect("a request");
            json!({"id": asked["id"], "type": "response", "command": asked["type"],
                "success": true, "data": data})
            .to_string()
        };
        let hello = json!({"type": "hello", "app": "appd", "protocols": [1], "pid": 2});
        let mine = app.state.line(&hello.to_string());
        let reads = app.state.line(&reply(&mine[0], json!({"protocol": 1})));
        let chat = (reads.iter())
            .find(|line| line.contains("\"open_bot\""))
            .expect("the bot's own chat is read");
        app.state
            .line(&reply(chat, json!({"conversation": "c-b1", "history": []})));
        app.take_in(act);
    });
    assert!(quick_ask::is_writing(p.runtime().state()));
}

#[test]
fn the_selected_text_is_asked_for_again_when_its_answer_was_lost() {
    let mut s = shell();
    s.w.service.hold("quick_context");
    press_shortcut(&mut s);
    let p = panel_of(&s);
    until_asked(&p, || requests_of(&s.w.service, "quick_context").len() == 1);
    s.w.service
        .send(json!({"type": "hello", "app": "appd", "protocols": [1], "pid": 2}));
    until_asked(&p, || requests_of(&s.w.service, "quick_context").len() == 2);
    s.w.service.release("quick_context");
    settle_panel(&p);
    assert!(has_key(&mut p.runtime(), "quick-quote"));
}

#[test]
fn an_answer_that_may_have_been_put_in_is_not_put_in_twice() {
    let mut s = shell();
    shell_made_up::reply_to_prompts(&s.w.service, "Blue plums hold.");
    let p = open_panel(&mut s);
    panel_press(&p, "quick-shot-off");
    panel_press(&p, "quick-request-shorter");
    panel_press(&p, "quick-send");
    settle(&mut p.runtime(), |a| {
        quick_ask::is_asked(a) && quick_ask::ready(a)
    });
    p.runtime().finish_rows();
    s.w.service.hold("quick_replace");
    panel_press(&p, "quick-replace");
    s.w.service.wait_request(|r| r["type"] == "quick_replace");
    panel_connects_again(&s, &p);
    assert!(p.is_open());
    assert!(panel_shows(&p, proto::desktop::MAYBE_PUT_IN));
    assert!(!has_key(&mut p.runtime(), "quick-replace"));
    assert!(has_key(&mut p.runtime(), "quick-copy"));
}

#[test]
fn a_question_on_its_way_arrives_when_another_app_is_clicked_and_esc_stops_its_files() {
    use weft_platform::Scene;

    let files = Files::new("away");
    let mut s = shell();
    s.w.service
        .answer("attach", json!({"path": "attachments/plums.txt"}));
    hand(
        &mut s,
        Handed {
            files: vec![files.file("plums.txt", 3)],
            ..Handed::default()
        },
    );
    let p = panel_of(&s);
    settle_panel(&p);
    panel_type(&p, "Compare these");
    s.w.service.hold("attach");
    panel_press(&p, "quick-send");
    until_asked(&p, || !bots_attached_to(&s).is_empty());
    assert!(p.runtime().key_down(&KeyEvent::new("Escape")));
    assert!(p.is_open());
    assert!(quick_ask::is_writing(p.runtime().state()));
    // What the service says of the file that was stopped is not for the next Send.
    s.w.service.release("attach");
    assert!(panel_shows(&p, "plums.txt"));
    assert!(requests_of(&s.w.service, "new_conversation").is_empty());

    for command in ["attach", "new_conversation", "quick_shot", "prompt"] {
        s.w.service.hold(command);
    }
    panel_press(&p, "quick-send");
    for command in ["attach", "new_conversation", "quick_shot", "prompt"] {
        // The file goes for the second time.
        let times = if command == "attach" { 2 } else { 1 };
        until_asked(&p, || requests_of(&s.w.service, command).len() == times);
        Scene::focus_changed(&mut *p.runtime(), false);
        assert!(p.is_open(), "{command}");
        press_shortcut(&mut s);
        assert!(p.is_open(), "{command}");
        s.w.service.release(command);
    }
    settle(&mut p.runtime(), |a| {
        a.state.idle() && quick_ask::is_asked(a)
    });
    assert_eq!(requests_of(&s.w.service, "prompt").len(), 1);
    Scene::focus_changed(&mut *p.runtime(), false);
    assert!(!p.is_open(), "nothing is lost with it now");
}

#[test]
fn what_comes_before_a_bot_can_answer_is_kept_until_one_can() {
    // Before the service is there: a call that started Bate.
    let mut setup = Setup::new();
    setup.handed = Some(text_from_app("Blue plums"));
    let mut s = shell_from(setup);
    s.w.rt.run_proxied();
    let p = panel_of(&s);
    settle_panel(&p);
    assert!(panel_shows(&p, "Blue plums"));

    // Before there is a bot.
    let mut setup = Setup::new();
    setup.bots = false;
    let mut s = shell_from(setup);
    hand(&mut s, text_from_app("Blue plums"));
    assert!(s.w.rt.state().shell.quick.window().is_none());
    s.w.service.change(|d| d.bots = Data::sample().bots);
    s.w.service.send(json!({"type": "bots_changed"}));
    settle(&mut s.w.rt, |a| a.shell.quick.is_open());
    let p = panel_of(&s);
    settle_panel(&p);
    assert!(panel_shows(&p, "Blue plums"));
}

// ---- Settings: the shortcut is taken from the system first ----

fn open_settings(s: &mut Shell) {
    press(&mut s.w, "settings");
    settle(&mut s.w.rt, |a| {
        a.state.pages.get("settings:quick").is_some()
    });
    s.w.rt.finish_rows();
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

/// The bot `b3` is done in its conversation, as the service says it.
fn done(s: &Shell) {
    s.w.service.send(
        json!({"type": "notice", "bot": "b3", "conversation": "c-b3", "kind": "done",
            "title": "Cedar is done", "message": "The rows are sorted."}),
    );
}

#[test]
fn a_finished_turn_is_told_away_from_bate_and_its_reply_goes_to_that_conversation() {
    let mut s = shell();
    s.notes.set_frontmost(true);
    let asked = requests_of(&s.w.service, "list_bots").len();
    done(&s);
    // The window asks for its bots again only after it took in what came before.
    s.w.service.send(json!({"type": "bots_changed"}));
    settle(&mut s.w.rt, |_| {
        requests_of(&s.w.service, "list_bots").len() > asked
    });
    assert!(s.notes.posts().is_empty(), "the person looks at Bate");

    s.notes.set_frontmost(false);
    done(&s);
    posted(&mut s, 1);
    let post = s.notes.posts().remove(0);
    assert_eq!(post.notice.body, "The rows are sorted.");
    assert!(post.notice.reply);
    s.notes.reply(&post.identifier(), "  Now by date. ");
    s.w.rt.run_proxied();
    s.w.service
        .wait_request(|r| r["type"] == "prompt" && r["text"] == "Now by date.");
    idle(&mut s.w);
    let sent = requests_of(&s.w.service, "prompt");
    assert_eq!(sent.len(), 1);
    assert_eq!(
        (&sent[0]["bot"], &sent[0]["conversation"]),
        (&json!("b3"), &json!("c-b3"))
    );
    assert_eq!(s.notes.posts().len(), 1);
}

#[test]
fn a_reply_the_service_did_not_take_waits_in_the_message_box_of_its_chat() {
    let mut s = shell();
    s.w.service
        .refuse("prompt", "queue_full", "20 messages wait already");
    done(&s);
    posted(&mut s, 1);
    let post = s.notes.posts().remove(0);
    s.notes.reply(&post.identifier(), "Now by date.");
    s.w.rt.run_proxied();
    posted(&mut s, 2);
    let told = s.notes.posts().remove(1);
    assert!(told.notice.body.contains("20 messages wait already"));
    assert_eq!(s.w.rt.state().text, "");
    s.notes.click(&told.identifier(), "body");
    s.w.rt.run_proxied();
    settle(&mut s.w.rt, |a| a.text == "Now by date.");
    let open = s.w.rt.state().state.open.as_ref().map(|o| o.bot.clone());
    assert_eq!(open.as_deref(), Some("b3"));
}

#[test]
fn a_reply_whose_answer_is_lost_with_the_connection_is_kept_after_the_draft_of_its_chat() {
    let mut s = shell();
    s.w.service.change(|d| {
        d.drafts.insert("c-b3".to_owned(), "By name.".to_owned());
    });
    s.w.service.hold("prompt");
    done(&s);
    posted(&mut s, 1);
    let post = s.notes.posts().remove(0);
    s.notes.reply(&post.identifier(), "Now by date.");
    s.w.rt.run_proxied();
    s.w.service.wait_request(|r| r["type"] == "prompt");
    // The service comes back, and knows nothing of it: the draft is as it was.
    s.w.service.change(|d| {
        d.drafts.insert("c-b3".to_owned(), "By name.".to_owned());
    });
    s.w.service
        .send(json!({"type": "hello", "app": "appd", "protocols": [1], "pid": 2}));
    posted(&mut s, 2);
    settle(&mut s.w.rt, |a| a.connected() && a.state.idle());
    s.w.service.wait_request(|r| r["type"] == "set_draft");
    // Kept by the service: another window, or this one started again, has it too.
    let mut kept = None;
    s.w.service.change(|d| kept = d.drafts.get("c-b3").cloned());
    assert_eq!(kept.as_deref(), Some("By name.\n\nNow by date."));
}

#[test]
fn a_reply_to_a_chat_that_is_gone_is_told_with_its_words() {
    let mut s = shell();
    for command in ["prompt", "set_draft"] {
        s.w.service
            .refuse(command, "no_such_conversation", "no conversation `c-b3`");
    }
    done(&s);
    posted(&mut s, 1);
    let post = s.notes.posts().remove(0);
    s.notes.reply(&post.identifier(), "Now by date.");
    s.w.rt.run_proxied();
    posted(&mut s, 3);
    let told = s.notes.posts().remove(2);
    assert!(
        told.notice.body.contains("Now by date."),
        "{}",
        told.notice.body
    );
}

#[test]
fn a_reply_that_comes_back_while_a_new_chat_is_made_is_not_put_in_that_one() {
    let mut s = shell_from(Setup {
        open: Some("b3"),
        ..Setup::new()
    });
    s.w.service
        .refuse("prompt", "queue_full", "20 messages wait already");
    // The stand-in's new chat has the id of the old one; the service's has one of its own.
    s.w.service
        .answer("new_conversation", json!({"conversation": "c-b3-new"}));
    s.w.service.hold("new_conversation");
    done(&s);
    posted(&mut s, 1);
    let post = s.notes.posts().remove(0);
    s.w.rt.update(|app, _| app.new_conversation());
    s.notes.reply(&post.identifier(), "Now by date.");
    s.w.rt.run_proxied();
    posted(&mut s, 2);
    assert_eq!(s.w.rt.state().text, "");
    s.w.service.release("new_conversation");
    // The window takes the answer in, and only then keeps the words.
    settle(&mut s.w.rt, |_| {
        !requests_of(&s.w.service, "set_draft").is_empty()
    });
    let draft = s.w.service.wait_request(|r| r["type"] == "set_draft");
    assert_eq!(
        (&draft["conversation"], &draft["text"]),
        (&json!("c-b3"), &json!("Now by date."))
    );
    assert_eq!(s.w.rt.state().text, "");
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
fn a_button_pressed_while_there_is_no_connection_answers_once_there_is_one() {
    let mut s = shell();
    say(&mut s.w, "b2", question("q1", "run", "ls -l"));
    posted(&mut s, 1);
    let post = s.notes.posts().remove(0);
    lose_connection(&mut s.w);
    s.notes.click(&post.identifier(), "allow");
    s.w.rt.run_proxied();
    assert!(requests_of(&s.w.service, "answer").is_empty());
    connect_again(&mut s.w);
    let sent = requests_of(&s.w.service, "answer");
    assert_eq!(sent.len(), 1);
    assert_eq!(
        (&sent[0]["question"], &sent[0]["choice"]),
        (&json!("q1"), &json!("Approve"))
    );
    assert_eq!(s.notes.posts().len(), 1, "nothing to tell");
}

#[test]
fn a_button_whose_answer_is_lost_or_refused_is_told_and_not_sent_again() {
    for lost in [true, false] {
        let mut s = shell();
        say(&mut s.w, "b2", question("q1", "run", "ls -l"));
        posted(&mut s, 1);
        let post = s.notes.posts().remove(0);
        if lost {
            s.w.service.hold("answer");
        } else {
            s.w.service
                .refuse("answer", "no_such_question", "it is not open");
        }
        s.notes.click(&post.identifier(), "allow");
        s.w.rt.run_proxied();
        s.w.service.wait_request(|r| r["type"] == "answer");
        if lost {
            connect_again(&mut s.w);
        }
        posted(&mut s, 2);
        let told = s.notes.posts().remove(1);
        assert_eq!((&*told.bot, &*told.conversation), ("b2", "c-b2"));
        assert!(!told.notice.actions);
        idle(&mut s.w);
        assert_eq!(requests_of(&s.w.service, "answer").len(), 1);
    }
}

#[test]
fn a_bot_that_was_deleted_leaves_no_chat_that_loads_for_ever() {
    let mut s = shell_from(Setup {
        open: Some("b1"),
        ..Setup::new()
    });
    s.w.service.change(|d| d.bots.retain(|b| b["id"] != "b1"));
    s.w.service.send(json!({"type": "bots_changed"}));
    settle(&mut s.w.rt, |a| a.state.open.is_none());
    s.w.rt.finish_rows();
    assert!(!shows(&mut s.w.rt, "Loading…"));
    assert!(shows(&mut s.w.rt, "deleted"));

    // A notification of its may still be there to click.
    s.w.rt.update(|app, _| app.state.error = None);
    s.w.service.refuse("open_bot", "no_such_bot", "no bot `b1`");
    s.w.service.send(
        json!({"type": "notice", "bot": "b1", "conversation": "c-b1", "kind": "done",
            "title": "Maple is done", "message": "The rows are sorted."}),
    );
    posted(&mut s, 1);
    let post = s.notes.posts().remove(0);
    s.notes.click(&post.identifier(), "body");
    s.w.rt.run_proxied();
    settle(&mut s.w.rt, |a| a.state.open.is_none());
    s.w.rt.finish_rows();
    assert!(!shows(&mut s.w.rt, "Loading…"));
    assert!(shows(&mut s.w.rt, "deleted"));
}

// ---- The first run ----

fn first_run() -> Shell {
    shell_from(Setup {
        signed_in: false,
        ..Setup::new()
    })
}

#[test]
fn sign_in_with_chatgpt_asks_the_service_and_opens_the_address_it_gives() {
    let mut s = first_run();
    press(&mut s.w, "first-run-chatgpt");
    s.w.service.wait_request(|r| r["type"] == "sign_in_chatgpt");
    settle(&mut s.w.rt, |a| a.state.idle());
    assert_eq!(s.w.rt.opened_urls(), ["https://auth.example.net/sign-in"]);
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
fn the_key_of_another_server_is_forgotten_with_the_card() {
    let ways: [fn(&mut Shell); 2] = [
        |s| press(&mut s.w, "first-run-later"),
        |s| {
            s.machine.sign_in(&s.w.service);
            settle(&mut s.w.rt, |a| {
                native::first_run::needed(a) == Some(false) && a.state.idle()
            });
        },
    ];
    for leave in ways {
        let mut s = first_run();
        press(&mut s.w, "first-server/summary");
        type_into(&mut s.w, "first-key", MADE_UP_KEY);
        leave(&mut s);
        // The card is not drawn: nothing on it could send a key that is forgotten.
        assert!(!has_key(&mut s.w.rt, "first-run-chatgpt"));
        assert_eq!(s.w.rt.state().forms.typed("first-key"), None);
    }
}

#[test]
fn a_typed_claude_key_is_forgotten_when_a_sign_in_takes_the_card_away() {
    let mut s = claude();
    s.machine.sign_in(&s.w.service);
    settle(&mut s.w.rt, |a| {
        native::first_run::needed(a) == Some(false) && a.state.idle()
    });
    assert_eq!(s.w.rt.state().forms.typed("claude-key"), None);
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

// ---- A chat with no model ----

// ---- Dictation ----

// ---- The Keychain notice ----

// ---- Hold to talk ----

const TALK: &str = "ctrl+alt+t";

fn focus(rt: &mut Runtime<App>, on: bool) {
    weft_platform::Scene::focus_changed(rt, on);
}

/// Bate comes to the front, with the first window in front of its others, or leaves it.
fn in_front(s: &mut Shell, front: bool) {
    s.notes.set_frontmost(front);
    focus(&mut s.w.rt, front);
    settle(&mut s.w.rt, |a| a.shell.talk.front == front);
}

/// Another window of the app, with the chat of `b1` read.
fn beside(s: &Shell) -> Runtime<App> {
    let mut other = runtime(s.w.rt.state().sibling(), (1180.0, 760.0), 1.0, false);
    settle(&mut other, |a| {
        a.connected() && a.state.listed && a.state.idle()
    });
    other.update(|app, _| app.open("b1"));
    settle(&mut other, |a| a.state.loaded && a.state.idle());
    other.finish_rows();
    other
}

/// The window's own microphone, which hears nothing.
fn microphone(rt: &mut Runtime<App>) -> native::voice::MockVoiceBackend {
    let mic = native::voice::MockVoiceBackend::default();
    let heard = mic.clone();
    rt.update(|app, _| app.set_voice_backend(std::sync::Arc::new(heard)));
    mic
}

#[test]
fn the_talk_key_is_for_the_window_with_the_focus_and_stops_no_bot_of_another() {
    let mut s = shell_from(Setup {
        open: Some("b2"),
        ..Setup::new()
    });
    let behind = microphone(&mut s.w.rt);
    s.w.rt.update(|app, _| {
        native::settings_voice::set(app, native::settings_voice::Which::Talk, Some("Ctrl+Alt+T"));
    });
    in_front(&mut s, true);
    let mut other = beside(&s);
    let mic = microphone(&mut other);
    focus(&mut s.w.rt, false);
    focus(&mut other, true);

    s.keys.edge(TALK, Edge::Down, 0);
    // The first window has the key, and tells every window.
    s.w.rt.run_proxied();
    s.w.rt.run_proxied();
    settle(&mut other, |a| *a.voice_state() == VoiceState::Listening);
    assert_eq!((mic.started_count(), behind.started_count()), (1, 0));

    s.keys.edge(TALK, Edge::Up, 2_000);
    s.w.rt.run_proxied();
    settle(&mut other, |a| *a.voice_state() == VoiceState::Transcribing);
    idle(&mut s.w);
    assert!(requests_of(&s.w.service, "abort").is_empty());
}

#[test]
fn an_answer_is_seen_only_in_the_window_with_the_focus() {
    let mut s = shell();
    in_front(&mut s, true);
    let mut other = beside(&s);
    let seen = |s: &Shell| requests_of(&s.w.service, "mark_seen").len();
    assert_eq!(seen(&s), 0);

    focus(&mut s.w.rt, false);
    focus(&mut other, true);
    settle(&mut other, |a| a.state.idle());
    assert_eq!(seen(&s), 1);

    focus(&mut other, false);
    let before = other.state().state.revision;
    say(
        &mut s.w,
        "b1",
        json!({"type": "text", "delta": "One more."}),
    );
    settle(&mut other, |a| a.state.revision > before && a.state.idle());
    assert_eq!(seen(&s), 1);
}

#[test]
fn a_window_that_is_closed_is_let_go_with_its_microphone() {
    let mut s = shell();
    s.w.rt.update(native::window::new_window);
    let mic = {
        let mut other = s.w.rt.state().palette.windows[0].runtime();
        settle(&mut other, |a| {
            a.connected() && a.state.listed && a.state.idle()
        });
        let mic = microphone(&mut other);
        other.update(|app, act| app.toggle_voice_ptt(act));
        assert!(other.close_by_person());
        mic
    };
    assert_eq!((mic.started_count(), mic.cancelled_count()), (1, 0));
    s.w.rt.run_proxied();
    assert!(s.w.rt.state().palette.windows.is_empty());
    assert_eq!(mic.cancelled_count(), 1);

    // So is Quick Ask's panel.
    let p = open_panel(&mut s);
    assert!(p.runtime().key_down(&KeyEvent::new("Escape")));
    s.w.rt.run_proxied();
    assert!(s.w.rt.state().shell.quick.window().is_none());
    assert_eq!(Rc::strong_count(&p), 1);

    // The first window stays, and listens no more.
    let mic = microphone(&mut s.w.rt);
    s.w.rt.update(|app, act| app.toggle_voice_ptt(act));
    assert!(s.w.rt.close_by_person());
    assert_eq!(mic.finished_count(), 1);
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
fn leaving_bate_while_the_key_is_held_stops_listening_and_lets_the_key_go() {
    let mut s = shell_from(Setup {
        open: Some("b1"),
        ..Setup::new()
    });
    let mock = native::voice::MockVoiceBackend::default();
    let mic = mock.clone();
    s.w.rt.update(move |app, _| {
        app.set_voice_backend(std::sync::Arc::new(mock));
        native::settings_voice::set(app, native::settings_voice::Which::Talk, Some("Ctrl+Alt+T"));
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

// ---- Dictation into any app ----

const DICTATE: &str = "ctrl+alt+d";

/// Another app is in front, and the person holds the key of dictation into any app.
fn dictating(s: &mut Shell) -> native::voice::MockVoiceBackend {
    let mic = native::voice::MockVoiceBackend::default();
    mic.set_on_finish(Some(VoiceEvent::Transcript("blue plums".to_owned())));
    let heard = mic.clone();
    s.w.rt.update(move |app, _| {
        app.set_voice_backend(std::sync::Arc::new(heard));
        dictate::turn(app, true);
    });
    assert_eq!(s.keys.held(), [SPACE, DICTATE]);
    s.keys.edge(DICTATE, Edge::Down, 0);
    s.w.rt.run_proxied();
    assert_eq!(mic.started_count(), 1);
    mic
}

fn let_go(s: &mut Shell) {
    s.keys.edge(DICTATE, Edge::Up, 2_000);
    s.w.rt.run_proxied();
    idle(&mut s.w);
}

/// What the sign says, and whether it offers Copy; none when it is not there.
fn sign_of(s: &Shell) -> Option<(Vec<String>, bool)> {
    let sign = s.w.rt.state().shell.anywhere.sign()?;
    let mut rt = sign.runtime();
    rt.run_proxied();
    Some((texts(&mut rt), has_key(&mut rt, "dictation-copy")))
}

#[test]
fn words_said_while_another_app_is_in_front_go_to_the_field_the_key_went_down_in() {
    let mut s = shell();
    s.w.service.answer("dictation_field", json!({"field": 3}));
    s.w.service.answer("dictation_put", json!({}));
    dictating(&mut s);
    let (said, _) = sign_of(&s).expect("the sign");
    assert!(said.contains(&"Listening…".to_owned()), "{said:?}");
    let asked = s.w.service.wait_request(|r| r["type"] == "dictation_field");
    assert_eq!(asked["pid"], FRONT_PID, "the app the key went down in");
    let_go(&mut s);
    let sent = s.w.service.wait_request(|r| r["type"] == "dictation_put");
    assert_eq!(
        (&sent["field"], &sent["text"]),
        (&json!(3), &json!("blue plums"))
    );
    settle(&mut s.w.rt, |a| a.shell.anywhere.sign().is_none());
    assert_eq!(
        s.keys.held(),
        [SPACE, DICTATE],
        "Escape is every app's again"
    );
}

#[test]
fn escape_drops_what_is_heard_and_is_held_only_while_bate_listens() {
    let mut s = shell();
    s.w.service.answer("dictation_field", json!({"field": 3}));
    let mic = dictating(&mut s);
    assert_eq!(
        s.keys.held(),
        [SPACE, DICTATE, "escape", "ctrl+alt+escape"],
        "the chord's modifiers are down while it is held"
    );
    s.keys.press("ctrl+alt+escape");
    s.w.rt.run_proxied();
    idle(&mut s.w);
    assert_eq!(mic.cancelled_count(), 1);
    assert!(sign_of(&s).is_none());
    assert_eq!(s.keys.held(), [SPACE, DICTATE]);
    assert!(requests_of(&s.w.service, "dictation_put").is_empty());
}

#[test]
fn words_that_cannot_be_put_in_stay_in_the_sign_with_copy() {
    let why = "Notes is not in front any more: nothing was changed.";
    // The app changed while the person spoke, and there was no field to begin with.
    for (field, why) in [(json!(3), why), (json!(null), "no text field")] {
        let mut s = shell();
        s.w.service
            .answer("dictation_field", json!({"field": field}));
        s.w.service.refuse("dictation_put", "helper_failed", why);
        dictating(&mut s);
        let_go(&mut s);
        settle(&mut s.w.rt, |a| {
            a.state.idle() && *a.shell.anywhere.state() == VoiceState::Idle
        });
        let (said, copy) = sign_of(&s).expect("the sign");
        assert!(said.contains(&"blue plums".to_owned()), "{said:?}");
        assert!(said.iter().any(|t| t.contains(why)), "{said:?}");
        assert!(copy);
    }
}

#[test]
fn a_password_field_ends_the_listening_at_once() {
    let mut s = shell();
    let why = "Bate does not dictate into a password field.";
    s.w.service.refuse("dictation_field", "helper_failed", why);
    let mic = dictating(&mut s);
    idle(&mut s.w);
    assert_eq!((mic.cancelled_count(), mic.finished_count()), (1, 0));
    let (said, copy) = sign_of(&s).expect("the sign");
    assert!(said.contains(&why.to_owned()), "{said:?}");
    assert!(!copy, "nothing was heard");
    assert!(requests_of(&s.w.service, "dictation_put").is_empty());
}

#[test]
fn dictation_into_any_app_is_off_until_it_is_turned_on_and_off_again_ends_it() {
    let home = Home::new("dictate-key");
    let mut s = shell_from(Setup {
        home: Some(home.0.clone()),
        ..Setup::new()
    });
    s.w.service.answer("dictation_field", json!({"field": 3}));
    assert_eq!(s.keys.held(), [SPACE], "no key is taken while it is off");
    let mic = dictating(&mut s);
    let mut next = native::settings_voice::Key::anywhere();
    next.keep_in(home.0.clone());
    assert!(next.on, "the switch is kept");

    s.w.rt.update(|app, _| dictate::turn(app, false));
    s.w.rt.run_proxied();
    assert_eq!(s.keys.held(), [SPACE]);
    assert_eq!(mic.cancelled_count(), 1);
    assert!(sign_of(&s).is_none());
}

#[test]
fn words_that_wait_for_the_field_are_dropped_by_escape_and_by_the_switch() {
    for off in [false, true] {
        let mut s = shell();
        s.w.service.answer("dictation_field", json!({"field": 3}));
        s.w.service.hold("dictation_field");
        dictating(&mut s);
        s.keys.edge(DICTATE, Edge::Up, 2_000);
        settle(&mut s.w.rt, |a| {
            *a.shell.anywhere.state() == VoiceState::Idle
        });
        let (said, _) = sign_of(&s).expect("the sign");
        assert!(said.contains(&"Esc cancels".to_owned()), "{said:?}");
        if off {
            s.w.rt.update(|app, _| dictate::turn(app, false));
        } else {
            s.keys.press("escape");
        }
        s.w.rt.run_proxied();
        s.w.service.release("dictation_field");
        idle(&mut s.w);
        assert!(sign_of(&s).is_none());
        assert!(requests_of(&s.w.service, "dictation_put").is_empty());
    }
}

#[test]
fn words_that_no_answer_came_for_are_left_in_the_sign() {
    let mut s = shell();
    s.w.service.answer("dictation_field", json!({"field": 3}));
    s.w.service.hold("dictation_field");
    dictating(&mut s);
    s.keys.edge(DICTATE, Edge::Up, 2_000);
    settle(&mut s.w.rt, |a| {
        *a.shell.anywhere.state() == VoiceState::Idle
    });
    s.w.rt.update(dictate::give_up);
    let (said, copy) = sign_of(&s).expect("the sign");
    assert!(said.contains(&"blue plums".to_owned()), "{said:?}");
    assert!(copy);
    s.w.rt.update(|app, _| dictate::turn(app, false));
    s.w.rt.run_proxied();
    assert!(
        sign_of(&s).is_some(),
        "the switch drops no words left there"
    );
    s.w.service.release("dictation_field");
    idle(&mut s.w);
    assert!(requests_of(&s.w.service, "dictation_put").is_empty());
}

#[test]
fn words_are_left_in_the_sign_when_the_connection_goes_before_the_field_is_found() {
    let mut s = shell();
    s.w.service.answer("dictation_field", json!({"field": 3}));
    s.w.service.hold("dictation_field");
    dictating(&mut s);
    s.keys.edge(DICTATE, Edge::Up, 2_000);
    settle(&mut s.w.rt, |a| {
        *a.shell.anywhere.state() == VoiceState::Idle
    });
    reconnect(&mut s.w);
    let (said, copy) = sign_of(&s).expect("the sign");
    assert!(said.contains(&"blue plums".to_owned()), "{said:?}");
    assert!(copy);
}

#[test]
fn words_are_kept_when_the_app_changed_before_the_field_was_found() {
    let why = proto::desktop::NO_CURSOR_IN_TIME;
    // The answer comes after the person let go, and while they still speak.
    for speaks in [false, true] {
        let mut s = shell();
        s.w.service.refuse("dictation_field", "helper_failed", why);
        s.w.service.hold("dictation_field");
        let mic = dictating(&mut s);
        if speaks {
            s.w.service.release("dictation_field");
            idle(&mut s.w);
            assert_eq!(
                *s.w.rt.state().shell.anywhere.state(),
                VoiceState::Listening
            );
        }
        s.keys.edge(DICTATE, Edge::Up, 2_000);
        settle(&mut s.w.rt, |a| {
            *a.shell.anywhere.state() == VoiceState::Idle
        });
        if !speaks {
            s.w.service.release("dictation_field");
            idle(&mut s.w);
        }
        assert_eq!((mic.finished_count(), mic.cancelled_count()), (1, 0));
        let (said, copy) = sign_of(&s).expect("the sign");
        assert!(said.contains(&"blue plums".to_owned()), "{said:?}");
        assert!(said.iter().any(|t| t.contains(why)), "{said:?}");
        assert!(copy);
        assert!(requests_of(&s.w.service, "dictation_put").is_empty());
    }
}

#[test]
fn the_answer_to_a_cancelled_press_is_not_taken_for_the_next_one() {
    let mut s = shell();
    s.w.service.answer("dictation_field", json!({"field": 3}));
    s.w.service.hold("dictation_field");
    let mic = dictating(&mut s);
    s.w.service.wait_request(|r| r["type"] == "dictation_field");
    s.keys.press("escape");
    s.w.rt.run_proxied();
    // The second press is in a password field.
    let why = "Bate does not dictate into a password field.";
    s.w.service.refuse("dictation_field", "helper_failed", why);
    s.keys.edge(DICTATE, Edge::Up, 100);
    s.keys.edge(DICTATE, Edge::Down, 5_000);
    s.w.rt.run_proxied();
    assert_eq!(mic.started_count(), 2);
    s.w.service.release("dictation_field");
    idle(&mut s.w);
    let (said, _) = sign_of(&s).expect("the sign");
    assert!(said.contains(&why.to_owned()), "{said:?}");
    assert_eq!(mic.cancelled_count(), 2);
}

#[test]
fn another_window_turns_the_first_ones_key_on_and_off_and_shows_it() {
    let mut s = shell();
    let other = s.w.rt.state().sibling();
    let mut other = runtime(other, (1200.0, 800.0), 1.0, false);
    for on in [true, false] {
        other.update(move |app, _| dictate::turn(app, on));
        other.run_proxied();
        s.w.rt.run_proxied();
        other.run_proxied();
        assert_eq!(s.keys.held().contains(&DICTATE.to_owned()), on);
        assert_eq!(other.state().shell.anywhere.key.on, on);
    }
    // Its own Dictate button ends what the first one hears: there is one microphone.
    s.w.service.answer("dictation_field", json!({"field": 3}));
    let mic = dictating(&mut s);
    other.update(|app, _| dictate::give_microphone(app));
    s.w.rt.run_proxied();
    assert_eq!(mic.cancelled_count(), 1);
}

// ---- Goldens ----

// ---- Found without luck: the menu bar, the offer, the draft ----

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
