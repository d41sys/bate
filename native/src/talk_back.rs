//! Talk back and forth: while it is on, what the person says is sent once it is text, the reply is
//! read by the system's voice, and the microphone opens again for the next message.
//!
//! It is for the open chat only and off at each start. The microphone is the message box's
//! (`App::toggle_voice_ptt`), the voice is Read aloud's, and both stay on this Mac. It never
//! listens while it speaks. A request for approval is announced and never answered by voice: with
//! one on the screen, what is heard stays in the message box.

use crate::app::{App, Screen};
use crate::chat::Item;
use crate::voice::VoiceState;
use std::time::{Duration, Instant};
use weft::Act;

/// The choice in the `+` of the message box, and the chip that turns it off.
pub const SWITCH: &str = "talk-back-toggle";
const WAITS: &str = "Something waits for your answer on the screen.";
const FAILED: &str = "There is no answer. What happened is on the screen.";
const NO_WORDS: &str = "The answer is on the screen.";

pub struct TalkBack {
    on: bool,
    /// The message whose reply is to be read.
    expects: Option<Sent>,
    /// The reply that is being read, or a sentence of Bate's own.
    says: Option<Says>,
    /// Counts the sentences, so that the end of an earlier one is not taken for this one's.
    sentence: u64,
    /// The question that was announced.
    told: Option<String>,
    /// The turn it expects was seen at work.
    began: bool,
    /// The microphone is to open as soon as the bot is free.
    next: bool,
    /// Bate opened the microphone by itself: a turn that runs by then is not stopped for it.
    by_itself: bool,
    /// When words were heard last, or the microphone opened, and whether there were any.
    heard_at: Instant,
    spoke: bool,
    /// How long it is quiet after words until they are sent, and with none until it stops
    /// listening.
    pub pause: Duration,
    pub silence: Duration,
}

impl Default for TalkBack {
    fn default() -> TalkBack {
        TalkBack {
            on: false,
            expects: None,
            says: None,
            sentence: 0,
            told: None,
            began: false,
            next: false,
            by_itself: false,
            heard_at: Instant::now(),
            spoke: false,
            pause: Duration::from_millis(2_000),
            silence: Duration::from_secs(8),
        }
    }
}

enum Sent {
    Message(String),
    /// What went into the running turn: nothing before this item is an answer to it.
    After(i64),
}

#[derive(PartialEq)]
enum Says {
    Reply(i64),
    Sentence { id: u64, listen: bool },
}

pub fn on(app: &App) -> bool {
    app.talk_back.on
}

/// The voice is heard now.
pub fn speaks(app: &App) -> bool {
    app.talk_back.says.is_some()
}

/// Why it cannot be turned on, in a few words.
pub fn refused(app: &App) -> Option<&'static str> {
    if !app.has_voice_backend() {
        Some("Bate cannot hear speech here")
    } else if crate::meeting::runs(app) {
        Some("a meeting is recorded")
    } else if app.bot().is_none_or(|bot| bot.paused) {
        Some("the bot is paused")
    } else {
        None
    }
}

pub fn toggle(app: &mut App, act: &mut Act) {
    if app.talk_back.on {
        off(app);
        return;
    }
    if refused(app).is_some() {
        return;
    }
    // One voice and one microphone.
    let me = app.window;
    app.tell_windows(move |app, _| {
        if app.window != me {
            off(app);
        }
    });
    app.stop_reading();
    app.talk_back.on = true;
    app.talk_back.told = None;
    listen(app, act);
}

/// It ends, with what is said and what is heard.
pub fn off(app: &mut App) {
    if app.talk_back.on {
        end(app);
        app.cancel_voice_ptt();
    }
}

/// It ends, and what is being heard is still written into the box.
pub fn end(app: &mut App) {
    if std::mem::take(&mut app.talk_back.on) {
        app.talk_back.expects = None;
        app.talk_back.next = false;
        app.talk_back.by_itself = false;
        app.stop_reading();
    }
}

/// Nobody sits at this window any more: the microphone does not open again by itself, and what was
/// heard waits in the box, not sent.
pub fn shut(app: &mut App) {
    end(app);
    app.stop_talking();
}

/// Escape while it speaks or listens, or while it only waits for the person. A turn that runs and
/// a question keep theirs.
pub fn escape(app: &mut App) -> bool {
    let free = !app.working() && app.state.questions.is_empty();
    let ends = app.talk_back.on && (speaks(app) || app.voice_active() || free);
    if ends {
        off(app);
    }
    ends
}

/// The microphone opens by itself, unless the person is at something else.
fn listen(app: &mut App, act: &mut Act) {
    // The list of the bots may still say that it works.
    app.talk_back.next = app.working();
    let free = app.screen == Screen::Chat
        && !app.talk_back.next
        && app.state.questions.is_empty()
        && app.text.trim().is_empty()
        && !app.voice_active()
        && !crate::palette::covered(app);
    if free {
        app.talk_back.by_itself = true;
        app.toggle_voice_ptt(act);
        if matches!(app.voice_state(), VoiceState::Error(_)) {
            end(app);
        }
    }
}

/// The microphone is open. False when it is not wanted any more: Bate opened it by itself, and
/// meanwhile the bot went to work.
pub fn opened(app: &mut App, generation: u64) -> bool {
    if !app.talk_back.on {
        return true;
    }
    if std::mem::take(&mut app.talk_back.by_itself) && app.working() {
        return false;
    }
    app.talk_back.heard_at = Instant::now();
    app.talk_back.spoke = false;
    watch(app, generation, app.talk_back.silence);
    true
}

/// More words were heard.
pub fn heard(app: &mut App) {
    app.talk_back.heard_at = Instant::now();
    app.talk_back.spoke = true;
}

/// Looks again after `wait` whether it has been quiet long enough.
fn watch(app: &App, generation: u64, wait: Duration) {
    let Some(proxy) = app.proxy().cloned() else {
        return;
    };
    // Words may come at any moment, so it looks as often as the shorter of the two asks.
    let wait = wait.min(app.talk_back.pause);
    std::thread::spawn(move || {
        std::thread::sleep(wait);
        proxy.send(move |app: &mut App, _| quiet(app, generation));
    });
}

fn quiet(app: &mut App, generation: u64) {
    if !app.talk_back.on || !app.listens_as(generation) {
        return;
    }
    let (now, talk) = (app.talk_back.heard_at.elapsed(), &app.talk_back);
    let limit = if talk.spoke { talk.pause } else { talk.silence };
    if app.talk_held() {
        // While the key is down the person decides.
        watch(app, generation, limit);
    } else if now < limit {
        watch(
            app,
            generation,
            limit.saturating_sub(now).max(Duration::from_millis(50)),
        );
    } else {
        app.stop_talking();
    }
}

/// What was heard is in the box: it is sent, but never as the answer to a question.
pub fn written(app: &mut App) {
    if app.talk_back.on && app.state.questions.is_empty() {
        app.submit(false);
    }
}

/// A message goes to the bot, spoken or typed: its reply is the one to read.
pub fn sent(app: &mut App, nonce: &str, steered: bool) {
    if app.talk_back.on {
        app.talk_back.next = false;
        app.talk_back.began = false;
        app.talk_back.expects = Some(if steered {
            Sent::After(app.state.items.last().map_or(0, Item::id))
        } else {
            Sent::Message(nonce.to_owned())
        });
    }
}

/// After every line of the service: a question is announced, and a reply that is whole is read.
pub fn follow(app: &mut App, act: &mut Act) {
    if !app.talk_back.on {
        return;
    }
    if app.screen != Screen::Chat || app.state.open.is_none() {
        off(app);
        return;
    }
    if let Some(question) = app.state.questions.first() {
        let id = question.question.clone();
        if app.talk_back.told.as_ref() != Some(&id) {
            app.talk_back.told = Some(id);
            if *app.voice_state() == VoiceState::Listening {
                app.stop_talking();
            }
            say(app, WAITS, false);
        }
        return;
    }
    let Some(expects) = &app.talk_back.expects else {
        if app.talk_back.next {
            listen(app, act);
        }
        return;
    };
    let items = &app.state.items;
    let from = match expects {
        Sent::Message(nonce) => (items.iter())
            .rposition(|i| matches!(i, Item::User(said) if said.nonce == *nonce))
            .map(|at| at + 1),
        Sent::After(id) => items.iter().position(|item| item.id() > *id),
    };
    let Some(answer) = from.map(|at| &items[at..]) else {
        return;
    };
    // A turn that ended well leaves no mark: the bot is at rest after it, or at the next message.
    let next = answer.iter().position(|i| matches!(i, Item::User(_)));
    if next.is_none() && app.state.running {
        app.talk_back.began = true;
        return;
    }
    let answer = &answer[..next.unwrap_or(answer.len())];
    if next.is_none() && answer.is_empty() && !app.talk_back.began {
        return;
    }
    let reply = answer.iter().rev().find_map(|item| match item {
        Item::Reply { id, text } => Some((*id, text.clone())),
        _ => None,
    });
    let stopped = (answer.iter())
        .any(|item| matches!(item, Item::Ended { reason, .. } if reason == "aborted"));
    app.talk_back.expects = None;
    match reply {
        // The person stopped it.
        _ if stopped => {}
        Some((id, text)) if !proto::readable::readable(&text).is_empty() => {
            app.read_aloud(id, &text);
            if app.reading == Some(id) {
                app.talk_back.says = Some(Says::Reply(id));
            } else {
                off(app);
            }
        }
        Some(_) => say(app, NO_WORDS, true),
        None => say(app, FAILED, false),
    }
}

/// Says a sentence of Bate's own; `listen`: the microphone opens after it.
fn say(app: &mut App, words: &str, listen: bool) {
    let Some(proxy) = app.proxy().cloned() else {
        return;
    };
    app.stop_reading();
    app.talk_back.sentence += 1;
    let id = app.talk_back.sentence;
    let done = move || {
        proxy.send(move |app: &mut App, act| said(app, &Says::Sentence { id, listen }, act));
    };
    match app.speak(words, Box::new(done)) {
        Ok(()) => app.talk_back.says = Some(Says::Sentence { id, listen }),
        Err(why) => {
            off(app);
            app.state.error = Some(why);
        }
    }
}

/// The reply `id` was read to its end.
pub fn read(app: &mut App, id: i64, act: &mut Act) {
    said(app, &Says::Reply(id), act);
}

fn said(app: &mut App, what: &Says, act: &mut Act) {
    if app.talk_back.says.as_ref() != Some(what) {
        return;
    }
    app.talk_back.says = None;
    if app.talk_back.on && !matches!(what, Says::Sentence { listen: false, .. }) {
        listen(app, act);
    }
}

/// The microphone was closed before it opened.
pub fn closed(app: &mut App) {
    app.talk_back.by_itself = false;
}

/// The voice was stopped.
pub fn hushed(app: &mut App) {
    app.talk_back.says = None;
}
