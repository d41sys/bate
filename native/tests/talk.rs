//! What the conversation has beyond its messages, through the window against the made-up service:
//! find, the context meter, going to the latest message and the paused banner. Each action is
//! driven by a press or a key and asserted by the request the service got and by what the window
//! then shows.

#![cfg(feature = "gui")]

mod support;

use native::app::{App, COMPOSER, LOG, SEND, STOP, picture_now};
use native::bridge::Bridge;
use native::fixture::{Data, Fixture, Reply};
use native::talk::{self, ASIDE, ASIDE_INPUT, ASK, FIND, FIND_INPUT, JUMP, METER};
use native::window::{rest, runtime, settle};
use native::zone::Zone;
use serde_json::{Value, json};
use support::*;
use weft::{KeyEvent, Runtime, Scheme};
use weft_gfx::{Cmd, Paint};

/// The window with `bot` open on a service that has `data`.
fn opened_on(data: Data, bot: &str) -> World {
    let service = Fixture::start(data);
    let bridge = Bridge::start(service.socket().to_path_buf());
    let app = App::new(bridge, Zone::Fixed(0), Some(picture_now()), None);
    let mut rt = runtime(app, (1180.0, 760.0), 1.0, false);
    settle(&mut rt, |a| {
        a.connected() && !a.state.bots.is_empty() && !a.state.projects.is_empty() && a.state.idle()
    });
    rt.finish_rows();
    assert!(rt.press_key(&format!("bot-{bot}")));
    let id = bot.to_owned();
    settle(&mut rt, move |a| {
        a.state.loaded && a.state.open.as_ref().is_some_and(|o| o.bot == id) && a.state.idle()
    });
    rt.finish_rows();
    World { rt, service }
}

/// The node with `key`, if drawn.
fn node(rt: &mut Runtime<App>, key: &str) -> Option<Value> {
    find(&rt.tree(), &|n| n["key"] == key).cloned()
}

/// What the find bar says of the hits.
fn count(w: &mut World) -> String {
    node(&mut w.rt, "find-count")
        .and_then(|n| n["text"].as_str().map(str::to_owned))
        .expect("the bar has its count")
}

/// ⌘F, and the first search for `words`, answered.
fn find_for(w: &mut World, words: &str) {
    assert!(w.rt.key_down(&KeyEvent::new("f").cmd()), "⌘F is taken");
    w.rt.finish_rows();
    type_into(w, FIND_INPUT, words);
    settle(&mut w.rt, |a| a.talk.find.hits.is_some() && a.state.idle());
    w.rt.finish_rows();
}

/// The id of the item the last jump showed.
fn marked(w: &mut World) -> Option<i64> {
    w.rt.state().talk.find.marked
}

// ---- Find ----

#[test]
fn cmd_f_opens_the_find_bar_with_its_box_focused_and_escape_closes_it() {
    let mut w = opened_on(Data::sample(), "b1");
    assert!(!has_key(&mut w.rt, FIND), "the bar is not there before");
    assert!(w.rt.key_down(&KeyEvent::new("f").cmd()));
    w.rt.finish_rows();
    assert!(has_key(&mut w.rt, FIND));
    assert_eq!(
        w.rt.focused().map(|k| k.as_str().to_owned()).as_deref(),
        Some(FIND_INPUT)
    );
    let tree = w.rt.tree();
    let input = find(&tree, &|n| n["key"] == FIND_INPUT).expect("the box");
    assert_eq!(input["placeholder"], "Find in this conversation");
    assert_eq!(input["label"], "Find in this conversation");
    // Nothing is asked for while nothing is typed; Esc closes the bar and does not stop anything.
    assert!(requests_of(&w.service, "search").is_empty());
    assert!(w.rt.key_down(&KeyEvent::new("Escape")));
    w.rt.finish_rows();
    assert!(!has_key(&mut w.rt, FIND));
    assert!(requests_of(&w.service, "abort").is_empty());
}

#[test]
fn the_conversations_list_has_a_find_row_that_opens_the_bar() {
    let mut w = opened_on(Data::sample(), "b1");
    press(&mut w, "conversation-chip");
    assert!(w.rt.press_key("foot-find"));
    w.rt.finish_rows();
    native::window::rest(&mut w.rt);
    assert!(has_key(&mut w.rt, FIND), "the bar is open");
    assert!(
        !has_key(&mut w.rt, "foot-find"),
        "the list closed after its row was pressed"
    );
    assert_eq!(
        w.rt.focused().map(|k| k.as_str().to_owned()).as_deref(),
        Some(FIND_INPUT)
    );
}

#[test]
fn typing_searches_this_conversation_and_shows_the_newest_hit_marked() {
    let mut w = opened_on(Data::sample(), "b1");
    find_for(&mut w, "plum");
    let asked = requests_of(&w.service, "search");
    assert_eq!(asked.len(), 1, "one search for the words typed at once");
    assert_eq!(asked[0]["bot"], "b1");
    assert_eq!(asked[0]["conversation"], "c-b1");
    assert_eq!(asked[0]["text"], "plum");
    assert_eq!(asked[0]["limit"], 200);
    // Three hits: the stopped reply, the second message of the person's, the first reply.
    assert_eq!(count(&mut w), "1 of 3");
    let hits = w.rt.state().talk.find.hits.clone().expect("hits");
    assert_eq!(hits.len(), 3);
    assert!(hits[0] > hits[1] && hits[1] > hits[2], "newest first");
    // The item that has the newest hit is the one outlined, and is in view.
    let item = marked(&mut w).expect("an item is marked");
    let shown = &w.rt.state().shown;
    assert_eq!(
        talk::item_at(shown, hits[0]).map(|i| shown[i].id()),
        Some(item)
    );
    assert!(has_key(&mut w.rt, "marked"), "the outline is drawn");
}

#[test]
fn enter_goes_to_the_next_older_hit_shift_enter_to_a_newer_one_and_both_go_round() {
    let mut w = opened_on(Data::sample(), "b1");
    find_for(&mut w, "plum");
    let hits = w.rt.state().talk.find.hits.clone().expect("hits");
    let item_of = |w: &mut World, seq: i64| {
        let shown = &w.rt.state().shown;
        talk::item_at(shown, seq).map(|i| shown[i].id())
    };
    assert!(w.rt.key_down(&KeyEvent::new("Enter")));
    w.rt.finish_rows();
    assert_eq!(count(&mut w), "2 of 3");
    assert_eq!(marked(&mut w), item_of(&mut w, hits[1]));
    assert!(w.rt.key_down(&KeyEvent::new("Enter")));
    assert_eq!(count(&mut w), "3 of 3");
    assert_eq!(marked(&mut w), item_of(&mut w, hits[2]));
    // Round the end to the newest.
    assert!(w.rt.key_down(&KeyEvent::new("Enter")));
    assert_eq!(count(&mut w), "1 of 3");
    // Shift+Enter goes the other way, round the start to the oldest.
    assert!(w.rt.key_down(&KeyEvent::new("Enter").shift()));
    assert_eq!(count(&mut w), "3 of 3");
    assert_eq!(marked(&mut w), item_of(&mut w, hits[2]));
    // Stepping asks for nothing: the hits are known.
    assert_eq!(requests_of(&w.service, "search").len(), 1);
}

#[test]
fn the_buttons_older_and_newer_step_like_the_keys() {
    let mut w = opened_on(Data::sample(), "b1");
    find_for(&mut w, "plum");
    press(&mut w, "find-older");
    assert_eq!(count(&mut w), "2 of 3");
    press(&mut w, "find-older");
    assert_eq!(count(&mut w), "3 of 3");
    press(&mut w, "find-newer");
    assert_eq!(count(&mut w), "2 of 3");
    press(&mut w, "find-newer");
    press(&mut w, "find-newer");
    assert_eq!(count(&mut w), "3 of 3", "newer goes round the start");
    let tree = w.rt.tree();
    for (key, label) in [("find-newer", "Newer"), ("find-older", "Older")] {
        let button = find(&tree, &|n| n["key"] == key).expect(key);
        assert_eq!(button["label"], label);
    }
}

#[test]
fn words_that_are_nowhere_say_not_found_and_the_buttons_have_nothing_to_go_to() {
    let mut w = opened_on(Data::sample(), "b1");
    find_for(&mut w, "zzzz");
    assert_eq!(count(&mut w), "Not found");
    assert!(w.rt.state().talk.find.marked.is_none());
    for key in ["find-newer", "find-older"] {
        assert!(
            node(&mut w.rt, key).is_some_and(|n| n["disabled"] == true),
            "{key} is disabled"
        );
    }
    assert!(
        !w.rt.press_key("find-older"),
        "a disabled button takes no press"
    );
    // Found again: the buttons work.
    w.rt.update(|app, _| talk::typed(app, "plum"));
    settle(&mut w.rt, |a| {
        a.talk.find.hits.as_ref().is_some_and(|h| !h.is_empty())
    });
    w.rt.finish_rows();
    assert_eq!(count(&mut w), "1 of 3");
    assert!(node(&mut w.rt, "find-older").is_some_and(|n| n["disabled"] != true));
}

#[test]
fn the_count_has_a_plus_at_the_service_s_limit_of_200() {
    let mut w = opened_on(Data::sample(), "b1");
    let hits: Vec<Value> = (1..=200)
        .rev()
        .map(|seq| json!({"bot": "b1", "conversation": "c-b1", "seq": seq, "atMs": 0, "kind": "user", "snippet": "x"}))
        .collect();
    w.service.answer("search", json!({"hits": hits}));
    find_for(&mut w, "a");
    assert_eq!(count(&mut w), "1 of 200+");
    press(&mut w, "find-older");
    assert_eq!(count(&mut w), "2 of 200+");
}

#[test]
fn clearing_the_words_asks_for_nothing_and_says_nothing() {
    let mut w = opened_on(Data::sample(), "b1");
    find_for(&mut w, "plum");
    let before = requests_of(&w.service, "search").len();
    assert!(w.rt.focus(FIND_INPUT));
    w.rt.select_all();
    w.rt.key_down(&KeyEvent::new("Backspace"));
    w.rt.finish_rows();
    assert_eq!(w.rt.state().talk.find.needle, "");
    assert_eq!(count(&mut w), "");
    assert!(w.rt.state().talk.find.hits.is_none());
    assert_eq!(requests_of(&w.service, "search").len(), before);
}

#[test]
fn a_search_the_service_refuses_is_said_in_the_bar_and_not_in_the_banner() {
    let mut w = opened_on(Data::sample(), "b1");
    w.service
        .refuse("search", "bad_request", "the words are too long");
    assert!(w.rt.key_down(&KeyEvent::new("f").cmd()));
    w.rt.finish_rows();
    type_into(&mut w, FIND_INPUT, "plum");
    settle(&mut w.rt, |a| a.state.pages.error("chat:find").is_some());
    w.rt.finish_rows();
    assert!(shows(&mut w.rt, "the words are too long"));
    assert!(
        w.rt.state().state.error.is_none(),
        "not the window's banner"
    );
    assert!(!has_key(&mut w.rt, "error"));
    // Typing again asks again, and the words go once it is answered.
    w.service.answer("search", json!({"hits": []}));
    type_into(&mut w, FIND_INPUT, "s");
    settle(&mut w.rt, |a| a.talk.find.hits.is_some() && a.state.idle());
    w.rt.finish_rows();
    assert!(!shows(&mut w.rt, "the words are too long"));
    assert_eq!(count(&mut w), "Not found");
}

#[test]
fn done_closes_the_bar_keeps_the_words_and_searches_them_again_when_it_is_opened() {
    let mut w = opened_on(Data::sample(), "b1");
    find_for(&mut w, "plum");
    press(&mut w, "find-done");
    assert!(!has_key(&mut w.rt, FIND));
    assert!(w.rt.state().talk.find.hits.is_none());
    // The item that was shown stays outlined, as on the page.
    assert!(marked(&mut w).is_some());
    assert!(w.rt.key_down(&KeyEvent::new("f").cmd()));
    settle(&mut w.rt, |a| a.talk.find.hits.is_some() && a.state.idle());
    w.rt.finish_rows();
    let input = node(&mut w.rt, FIND_INPUT).expect("the box");
    assert_eq!(input["value"], "plum");
    assert_eq!(count(&mut w), "1 of 3");
    assert_eq!(requests_of(&w.service, "search").len(), 2);
}

#[test]
fn closing_find_by_escape_or_done_restores_focus_to_the_composer() {
    let mut w = opened_on(Data::sample(), "b1");
    find_for(&mut w, "plum");
    assert_eq!(
        w.rt.focused().map(|k| k.as_str().to_owned()).as_deref(),
        Some(FIND_INPUT)
    );
    assert!(w.rt.key_down(&KeyEvent::new("Escape")));
    w.rt.finish_rows();
    assert!(!has_key(&mut w.rt, FIND));
    assert_eq!(
        w.rt.focused().map(|k| k.as_str().to_owned()).as_deref(),
        Some(COMPOSER),
        "Escape returns focus to the composer"
    );
    assert!(w.rt.type_text("After escape."));
    w.rt.finish_rows();
    assert_eq!(w.rt.state().text, "After escape.");

    w.rt.update(|app, _| app.text.clear());
    w.rt.finish_rows();
    assert!(w.rt.key_down(&KeyEvent::new("f").cmd()));
    w.rt.finish_rows();
    type_into(&mut w, FIND_INPUT, "s");
    settle(&mut w.rt, |a| a.talk.find.hits.is_some() && a.state.idle());
    w.rt.finish_rows();
    press(&mut w, "find-done");
    assert!(!has_key(&mut w.rt, FIND));
    assert_eq!(
        w.rt.focused().map(|k| k.as_str().to_owned()).as_deref(),
        Some(COMPOSER),
        "Done returns focus to the composer"
    );
    assert!(w.rt.type_text("After done."));
    w.rt.finish_rows();
    assert_eq!(w.rt.state().text, "After done.");
}

#[test]
fn while_working_typed_words_show_queue_send_alongside_stop_and_empty_shows_stop_only() {
    let mut w = opened_on(Data::sample(), "b1");
    w.service
        .say("b1", json!({"type": "turn_start", "nonce": "n-busy"}));
    settle(&mut w.rt, |a| a.state.running);
    w.rt.finish_rows();
    assert!(has_key(&mut w.rt, STOP), "Stop renders while working");
    assert!(
        !has_key(&mut w.rt, SEND),
        "Send stays hidden while the composer is empty during a turn"
    );
    assert_eq!(
        node(&mut w.rt, STOP).expect("stop")["label"],
        "Stop the bot"
    );

    type_into(&mut w, COMPOSER, "Follow up next.");
    let send = node(&mut w.rt, SEND).expect("Send shows when words are typed while working");
    assert_eq!(send["label"], "Queue message");
    assert_ne!(send["disabled"], true);
    let stop = node(&mut w.rt, STOP).expect("Stop stays visible alongside Queue message");
    assert_eq!(stop["label"], "Stop the bot");
    assert_ne!(stop["disabled"], true);
    let (send_rect, stop_rect) = (by_key(&mut w.rt, SEND), by_key(&mut w.rt, STOP));
    assert!(
        send_rect.x + send_rect.w <= stop_rect.x + 0.01,
        "Queue message sits right before Stop"
    );

    press(&mut w, SEND);
    let sent = w.service.wait_request(|r| r["type"] == "prompt");
    assert_eq!(sent["bot"], "b1");
    assert_eq!(sent["text"], "Follow up next.");
    assert!(
        requests_of(&w.service, "abort").is_empty(),
        "queueing a message does not abort the turn"
    );
    assert_eq!(w.rt.state().text, "");
    assert!(
        !has_key(&mut w.rt, SEND),
        "after queueing, empty composer shows Stop only again"
    );
    assert!(has_key(&mut w.rt, STOP));

    // When a question waits during a turn, Send is labelled "Send instead".
    w.service.say(
        "b1",
        json!({"type": "question", "question": "q-busy", "title": "Run a command",
            "options": ["Approve", "Deny"], "kind": "run", "target": "date"}),
    );
    settle(&mut w.rt, |a| !a.state.questions.is_empty());
    w.rt.finish_rows();
    type_into(&mut w, COMPOSER, "Do something else.");
    assert_eq!(
        node(&mut w.rt, SEND).expect("Send instead")["label"],
        "Send instead"
    );
}

#[test]
fn another_conversation_is_searched_for_the_same_words_while_the_bar_stays() {
    let mut w = opened_on(Data::sample(), "b1");
    find_for(&mut w, "plum");
    w.rt.update(|app, _| app.open_conversation("b1", "c-b1-plums"));
    settle(&mut w.rt, |a| {
        a.state.loaded
            && a.state
                .open
                .as_ref()
                .and_then(|o| o.conversation.as_deref())
                == Some("c-b1-plums")
            && a.talk.find.hits.is_some()
    });
    w.rt.finish_rows();
    assert!(has_key(&mut w.rt, FIND), "the bar stays");
    let asked = requests_of(&w.service, "search");
    let last = asked.last().expect("a search");
    assert_eq!(last["conversation"], "c-b1-plums");
    assert_eq!(last["text"], "plum");
    // The one prompt and the one reply of that conversation that hold the words.
    assert_eq!(count(&mut w), "1 of 2");
}

#[test]
fn the_row_of_a_hit_is_the_item_that_begins_at_it_or_the_one_it_is_part_of() {
    use native::chat::{Item, Part, Shown};
    let run = |id: i64| Shown::Run {
        id,
        parts: Vec::<Part>::new(),
    };
    let reply = |id: i64| {
        Shown::Item(Item::Reply {
            id,
            text: String::new(),
        })
    };
    let shown = vec![run(2), reply(10), run(14), reply(20)];
    assert_eq!(
        talk::item_at(&shown, 10),
        Some(1),
        "an item begins at the hit"
    );
    assert_eq!(
        talk::item_at(&shown, 12),
        Some(1),
        "the hit is part of the item before"
    );
    assert_eq!(
        talk::item_at(&shown, 1),
        Some(0),
        "before the first: the first"
    );
    assert_eq!(
        talk::item_at(&shown, 99),
        Some(3),
        "past the last: the last"
    );
    assert_eq!(talk::item_at(&shown[..0], 5), None);
}

#[test]
fn a_late_reply_to_an_older_search_is_not_taken() {
    let mut w = opened_on(Data::sample(), "b1");
    assert!(w.rt.key_down(&KeyEvent::new("f").cmd()));
    w.rt.finish_rows();
    // Two searches before any reply: only the newest is shown.
    w.rt.update(|app, _| {
        talk::typed(app, "pl");
        talk::typed(app, "plums");
    });
    settle(&mut w.rt, |a| a.talk.find.hits.is_some() && a.state.idle());
    w.rt.finish_rows();
    let asked = requests_of(&w.service, "search");
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[1]["text"], "plums");
    assert_eq!(w.rt.state().talk.find.needle, "plums");
}

#[test]
fn a_hit_far_above_is_scrolled_to_and_a_newer_one_brings_the_view_back() {
    let mut w = opened_on(Data::long(200), "b1");
    assert!(at_end(&mut w.rt));
    find_for(&mut w, "Question 3:");
    assert_eq!(count(&mut w), "1 of 1");
    assert!(!at_end(&mut w.rt), "the log went up to the hit");
    let log = by_key(&mut w.rt, LOG);
    let at = by_key(&mut w.rt, "marked");
    assert!(
        at.y >= log.y - 1.0 && at.y + at.h <= log.y + log.h + 1.0,
        "the outlined item {at:?} is in the log {log:?}"
    );
    // `scrollToIndex(index, {align: "center"})`: the item is in the middle of the view.
    close_to(
        at.y + at.h / 2.0,
        log.y + log.h / 2.0,
        native::tokens::SPACE_5,
        "the middle of the hit and of the log",
    );
    // The newest hit of a word that is everywhere is at the end.
    w.rt.update(|app, _| talk::typed(app, "harvest"));
    settle(&mut w.rt, |a| {
        a.talk.find.hits.as_ref().is_some_and(|h| h.len() > 1)
    });
    w.rt.finish_rows();
    assert!(count(&mut w).starts_with("1 of "));
    let log = by_key(&mut w.rt, LOG);
    let at = by_key(&mut w.rt, "marked");
    assert!(at.y >= log.y - 1.0 && at.y + at.h <= log.y + log.h + 1.0);
}

// ---- The context meter ----

/// The colours of the circles stroked inside the meter: weft's track, then its arc.
fn ring_tints(w: &mut World) -> Vec<weft::Color> {
    let at = by_key(&mut w.rt, METER);
    w.rt.frame()
        .cmds
        .iter()
        .filter_map(|cmd| match cmd {
            Cmd::Path {
                transform,
                stroke: Some(stroke),
                ..
            } => {
                let origin = transform.apply(weft::Point::new(0.0, 0.0));
                match stroke.paint {
                    Paint::Solid(ink)
                        if (at.x - 0.5..at.x + at.w).contains(&origin.x)
                            && (at.y - 0.5..at.y + at.h).contains(&origin.y) =>
                    {
                        Some(ink)
                    }
                    _ => None,
                }
            }
            _ => None,
        })
        .collect()
}

/// The ink weft gives what has gone well, in the light appearance.
fn well() -> weft::Color {
    native::tokens::theme(Scheme::Light).colors.success
}

#[test]
fn the_ring_in_the_message_box_says_how_full_the_context_is_in_the_pages_words() {
    let mut w = opened_on(Data::sample(), "b1");
    let ring = node(&mut w.rt, METER).expect("the meter is in the box");
    assert_eq!(
        ring["label"],
        "Context 40% full: 109k of 272k tokens. Past 80% the bot summarises the older messages."
    );
    assert_eq!(ring["role"], "image");
    // It sits in the box before the model chip, which is before the round button.
    let (meter, chip, send) = (
        by_key(&mut w.rt, METER),
        by_key(&mut w.rt, "model-chip"),
        by_key(&mut w.rt, "send"),
    );
    assert!(meter.x + meter.w <= chip.x + 0.01 && chip.x + chip.w <= send.x + 0.01);
    // weft's ring: the track in the line colour, the arc in the tone of a share with room.
    let k = native::tokens::Tokens::of(Scheme::Light);
    assert_eq!(ring_tints(&mut w), vec![k.border, well()]);
    assert_eq!(
        w.rt.state().state.context.map(|c| (c.used, c.size)),
        Some((109_000, 272_000))
    );
}

#[test]
fn from_70_percent_the_ring_takes_the_colour_of_what_needs_the_person() {
    let mut w = opened_on(Data::sample(), "b6");
    let ring = node(&mut w.rt, METER).expect("the meter");
    assert_eq!(
        ring["label"],
        "Context 84% full: 228k of 272k tokens. Past 80% the bot summarises the older messages."
    );
    let k = native::tokens::Tokens::of(Scheme::Light);
    assert_eq!(ring_tints(&mut w), vec![k.border, k.warn]);
    // Just under 70% there is still room; at 70% it warns.
    for (used, ink) in [(69_999u64, well()), (70_000, k.warn), (90_000, k.danger)] {
        w.service.say(
            "b6",
            json!({"type": "context", "used": used, "size": 100_000}),
        );
        settle(&mut w.rt, move |a| {
            a.state.context.is_some_and(|c| c.used == used)
        });
        w.rt.finish_rows();
        assert_eq!(ring_tints(&mut w), vec![k.border, ink], "{used} of 100k");
    }
}

#[test]
fn a_new_context_entry_moves_the_ring_and_a_conversation_without_one_has_none() {
    let mut w = opened_on(Data::sample(), "b1");
    w.service.say(
        "b1",
        json!({"type": "context", "used": 136_000, "size": 272_000}),
    );
    settle(&mut w.rt, |a| {
        a.state.context.is_some_and(|c| c.used == 136_000)
    });
    w.rt.finish_rows();
    let label = node(&mut w.rt, METER).expect("the meter")["label"].clone();
    assert!(
        label
            .as_str()
            .unwrap()
            .starts_with("Context 50% full: 136k of 272k")
    );
    // An entry with no size says nothing: the newest one with a size stands.
    w.service
        .say("b1", json!({"type": "context", "used": 5, "size": 0}));
    w.service
        .say("b1", json!({"type": "turn_start", "nonce": "n9"}));
    settle(&mut w.rt, |a| a.state.running);
    assert_eq!(w.rt.state().state.context.map(|c| c.used), Some(136_000));
    // Another bot's conversation has its own, or none.
    press(&mut w, "bot-b5");
    settle(&mut w.rt, |a| {
        a.state.loaded && a.state.open.as_ref().is_some_and(|o| o.bot == "b5")
    });
    w.rt.finish_rows();
    assert!(w.rt.state().state.context.is_none());
    assert!(
        !has_key(&mut w.rt, METER),
        "no ring until the engine has said"
    );
}

#[test]
fn the_arc_is_drawn_for_each_step_of_the_ring_and_a_full_one_is_a_circle() {
    // Every share the ring can be at draws: none of the 101 drawings is malformed.
    let mut w = opened_on(Data::sample(), "b5");
    for used in (0..=100u64).step_by(7).chain([1, 49, 50, 51, 99, 100, 250]) {
        w.service
            .say("b5", json!({"type": "context", "used": used, "size": 100}));
        settle(&mut w.rt, move |a| {
            a.state.context.is_some_and(|c| c.used == used)
        });
        w.rt.finish_rows();
        assert_eq!(
            ring_tints(&mut w).len(),
            2,
            "{used}% draws a track and an arc"
        );
    }
}

// ---- Go to the latest message ----

/// `a` is within `by` of `b`.
fn close_to(a: f32, b: f32, by: f32, what: &str) {
    assert!(
        (a - b).abs() <= by,
        "{what}: {a} and {b} are more than {by} apart"
    );
}

/// How far the log's view is from the end of its content, as the page measures it
/// (`scrollHeight - scrollTop - clientHeight`).
fn from_end(w: &mut World) -> f32 {
    let view = w.rt.scroll_state(LOG).expect("the log scrolls");
    view.content.h - view.offset.y - view.viewport.h
}

#[test]
fn the_button_shows_from_forty_pixels_up_and_not_before() {
    let mut w = opened_on(Data::long(200), "b1");
    assert!(at_end(&mut w.rt));
    // 30 px up: still at the end, as `scrollHeight - scrollTop - clientHeight < 40` has it.
    assert!(w.rt.scroll_by(LOG, 0.0, -30.0));
    w.rt.finish_rows();
    let up = from_end(&mut w);
    assert!((up - 30.0).abs() < 1.0, "{up} from the end");
    assert!(!has_key(&mut w.rt, JUMP), "{up} px from the end: no button");
    // 50 px up: away.
    assert!(w.rt.scroll_by(LOG, 0.0, -20.0));
    w.rt.finish_rows();
    let up = from_end(&mut w);
    assert!((up - 50.0).abs() < 1.0, "{up} from the end");
    assert!(has_key(&mut w.rt, JUMP), "{up} px from the end: the button");
    // And back within 40: it goes.
    assert!(w.rt.scroll_by(LOG, 0.0, 20.0));
    w.rt.finish_rows();
    assert!(!has_key(&mut w.rt, JUMP));
}

#[test]
fn the_jump_button_follows_where_the_log_is_read_and_pressing_it_goes_to_the_end() {
    let mut w = opened_on(Data::long(200), "b1");
    assert!(at_end(&mut w.rt));
    assert!(!has_key(&mut w.rt, JUMP), "no button at the end");
    // The log is read further up: its scroll view says so.
    assert!(w.rt.scroll_by(LOG, 0.0, -2000.0));
    w.rt.finish_rows();
    let button = node(&mut w.rt, JUMP).expect("the button shows");
    assert_eq!(button["label"], "Go to the latest message");
    assert!(!at_end(&mut w.rt));
    press(&mut w, JUMP);
    assert!(at_end(&mut w.rt), "the log is at its end");
    assert!(!has_key(&mut w.rt, JUMP), "the button went");
    assert!(!w.rt.state().talk.jump.away());
    // It holds on to the end again: what comes in is shown.
    w.service
        .say("b1", json!({"type": "text", "delta": "More words."}));
    settle(&mut w.rt, |a| {
        a.state.items.iter().any(
            |i| matches!(i, native::chat::Item::Reply { text, .. } if text.contains("More words.")),
        )
    });
    w.rt.finish_rows();
    assert!(at_end(&mut w.rt));
}

#[test]
fn the_button_is_in_the_message_boxs_row_and_takes_no_room_from_the_log() {
    let mut w = opened_on(Data::long(200), "b1");
    let before = by_key(&mut w.rt, LOG);
    assert!(w.rt.scroll_by(LOG, 0.0, -2000.0));
    w.rt.finish_rows();
    let (log, button, send) = (
        by_key(&mut w.rt, LOG),
        by_key(&mut w.rt, JUMP),
        by_key(&mut w.rt, "send"),
    );
    close(log.h, before.h, "the log keeps its room");
    assert!(button.y >= log.y + log.h - 0.01, "under the log");
    close(
        button.y + button.h / 2.0,
        send.y + send.h / 2.0,
        "level with the box's other buttons",
    );
}

#[test]
fn a_reply_that_comes_while_the_person_reads_further_up_brings_the_button_and_leaves_the_view() {
    let mut w = opened_on(Data::long(200), "b1");
    assert!(w.rt.scroll_by(LOG, 0.0, -3000.0));
    w.rt.finish_rows();
    let at = w.rt.scroll_offset(LOG).unwrap().1;
    // The conversation grows, as a reply streams in: the view stays where it was read.
    for n in 0..3 {
        w.service.say(
            "b1",
            json!({"type": "text", "delta": format!("Word {n}. ")}),
        );
        settle(&mut w.rt, move |a| {
            a.state.items.iter().any(|i| matches!(i, native::chat::Item::Reply { text, .. } if text.contains(&format!("Word {n}."))))
        });
        w.rt.finish_rows();
    }
    assert!(has_key(&mut w.rt, JUMP), "the button shows");
    assert!(
        (w.rt.scroll_offset(LOG).unwrap().1 - at).abs() < 1.0,
        "the view stayed"
    );
    press(&mut w, JUMP);
    assert!(at_end(&mut w.rt));
    assert!(!has_key(&mut w.rt, JUMP));
}

#[test]
fn scrolling_back_to_the_end_takes_the_button_away() {
    let mut w = opened_on(Data::long(200), "b1");
    assert!(w.rt.scroll_by(LOG, 0.0, -3000.0));
    w.rt.finish_rows();
    assert!(has_key(&mut w.rt, JUMP), "away shows the button");
    assert!(w.rt.scroll_to_end(LOG));
    w.rt.finish_rows();
    assert!(!has_key(&mut w.rt, JUMP), "at the end it goes");
}

#[test]
fn a_message_sent_goes_to_the_end_and_the_button_goes() {
    let mut w = opened_on(Data::long(200), "b1");
    assert!(w.rt.scroll_by(LOG, 0.0, -3000.0));
    w.rt.finish_rows();
    assert!(has_key(&mut w.rt, JUMP));
    assert!(w.rt.focus("composer"));
    assert!(w.rt.type_text("Hello again."));
    assert!(w.rt.key_down(&KeyEvent::new("Enter")));
    w.service.wait_request(|r| r["type"] == "prompt");
    settle(&mut w.rt, |a| {
        a.state
            .items
            .iter()
            .any(|i| matches!(i, native::chat::Item::User(s) if s.text == "Hello again."))
    });
    w.rt.finish_rows();
    assert!(!has_key(&mut w.rt, JUMP));
    assert!(at_end(&mut w.rt));
}

#[test]
fn another_conversation_starts_at_its_end_with_no_button() {
    let mut w = opened_on(Data::long(200), "b1");
    assert!(w.rt.scroll_by(LOG, 0.0, -2000.0));
    w.rt.finish_rows();
    assert!(has_key(&mut w.rt, JUMP));
    press(&mut w, "bot-b5");
    settle(&mut w.rt, |a| {
        a.state.loaded && a.state.open.as_ref().is_some_and(|o| o.bot == "b5")
    });
    w.rt.finish_rows();
    assert!(!has_key(&mut w.rt, JUMP));
}

// ---- The paused banner ----

fn banner_text(w: &mut World) -> Option<String> {
    let tree = w.rt.tree();
    let banner = find(&tree, &|n| n["key"] == "paused")?;
    Some(
        find(banner, &|n| n["text"].as_str().is_some())?["text"]
            .as_str()?
            .to_owned(),
    )
}

#[test]
fn a_paused_bot_says_so_over_the_box_and_the_box_says_to_resume() {
    let mut w = opened_on(Data::sample(), "b4");
    assert_eq!(banner_text(&mut w).as_deref(), Some("Moss is paused."));
    assert!(has_key(&mut w.rt, "resume"));
    let tree = w.rt.tree();
    let resume = find(&tree, &|n| n["key"] == "resume").expect("Resume");
    assert_eq!(resume["label"], "Resume");
    assert_eq!(placeholder(&mut w.rt), "Resume the bot to send a message");
    // Over the box, not under it.
    let (banner, boxed) = (by_key(&mut w.rt, "paused"), by_key(&mut w.rt, "box"));
    assert!(banner.y + banner.h <= boxed.y);
    // A bot that runs has no banner.
    press(&mut w, "bot-b1");
    settle(&mut w.rt, |a| {
        a.state.loaded && a.state.open.as_ref().is_some_and(|o| o.bot == "b1")
    });
    w.rt.finish_rows();
    assert!(banner_text(&mut w).is_none());
    assert_eq!(placeholder(&mut w.rt), "Message Maple");
}

#[test]
fn a_paused_bot_is_sent_nothing_by_enter_or_the_send_button() {
    let mut w = opened_on(Data::sample(), "b4");
    assert!(w.rt.focus("composer"));
    assert!(w.rt.type_text("Are you there?"));
    w.rt.finish_rows();
    assert!(node(&mut w.rt, "send").is_some_and(|n| n["disabled"] == true));
    w.rt.key_down(&KeyEvent::new("Enter"));
    w.rt.finish_rows();
    assert!(!w.rt.press_key("send"), "a disabled Send takes no press");
    assert!(requests_of(&w.service, "prompt").is_empty());
    assert!(requests_of(&w.service, "steer").is_empty());
    assert_eq!(
        w.rt.state().text,
        "Are you there?",
        "what was typed is kept"
    );
}

#[test]
fn resume_sends_set_paused_false_for_this_bot_and_the_banner_goes_when_the_list_says_so() {
    let mut w = opened_on(Data::sample(), "b4");
    w.service
        .answer_with("set_paused", |data: &mut Data, request: &Value| {
            let id = request["bot"].clone();
            for bot in &mut data.bots {
                if bot["id"] == id {
                    bot["paused"] = request["paused"].clone();
                }
            }
            Reply {
                data: json!({}),
                then: vec![json!({"type": "bots_changed"})],
            }
        });
    press(&mut w, "resume");
    let sent = w.service.wait_request(|r| r["type"] == "set_paused");
    assert_eq!(sent["bot"], "b4");
    assert_eq!(sent["paused"], false);
    settle(&mut w.rt, |a| a.bot().is_some_and(|b| !b.paused));
    w.rt.finish_rows();
    assert!(banner_text(&mut w).is_none(), "the banner went");
    assert_eq!(placeholder(&mut w.rt), "Message Moss");
    assert_eq!(requests_of(&w.service, "set_paused").len(), 1);
}

#[test]
fn a_resume_the_service_refuses_is_said_under_the_banner_which_stays() {
    let mut w = opened_on(Data::sample(), "b4");
    w.service.refuse(
        "set_paused",
        "forbidden",
        "this device may not resume the bot",
    );
    press(&mut w, "resume");
    settle(&mut w.rt, |a| {
        a.state.pages.saves.failure("chat:resume").is_some()
    });
    w.rt.finish_rows();
    assert!(shows(&mut w.rt, "this device may not resume the bot"));
    assert_eq!(banner_text(&mut w).as_deref(), Some("Moss is paused."));
    assert!(
        w.rt.state().state.error.is_none(),
        "not the window's banner"
    );
    // Resume can be pressed again, and the words go with the next try.
    w.service.answer("set_paused", json!({}));
    press(&mut w, "resume");
    settle(&mut w.rt, |a| a.state.pages.saves.saved("chat:resume"));
    w.rt.finish_rows();
    assert!(!shows(&mut w.rt, "this device may not resume the bot"));
}

// ---- The browser takeover banner ----

#[test]
fn a_browser_takeover_banner_shows_above_the_composer_only_when_taken_and_hands_back() {
    let mut data = Data::sample();
    data.bots[0]["browserTaken"] = json!(true);
    let mut w = opened_on(data, "b1");
    assert!(has_key(&mut w.rt, "browser-banner"));
    assert!(shows(&mut w.rt, "You have Maple's browser."));
    let hand_back = node(&mut w.rt, talk::HAND_BACK).expect("Hand back button");
    assert_eq!(hand_back["label"], "Hand it back");
    let (banner, boxed) = (
        by_key(&mut w.rt, "browser-banner"),
        by_key(&mut w.rt, "box"),
    );
    assert!(banner.y + banner.h <= boxed.y, "over the composer");

    // Another bot without takeover shows no browser banner.
    press(&mut w, "bot-b5");
    settle(&mut w.rt, |a| {
        a.state.loaded && a.state.open.as_ref().is_some_and(|o| o.bot == "b5")
    });
    w.rt.finish_rows();
    assert!(!has_key(&mut w.rt, "browser-banner"));

    // Back to b1: pressing Hand back dispatches hand_back_browser and clears the banner on update.
    press(&mut w, "bot-b1");
    settle(&mut w.rt, |a| {
        a.state.loaded && a.state.open.as_ref().is_some_and(|o| o.bot == "b1")
    });
    w.rt.finish_rows();
    assert!(has_key(&mut w.rt, "browser-banner"));
    w.service
        .answer_with("hand_back_browser", |data: &mut Data, request: &Value| {
            let id = request["bot"].clone();
            for bot in &mut data.bots {
                if bot["id"] == id {
                    bot["browserTaken"] = json!(false);
                }
            }
            Reply {
                data: json!({}),
                then: vec![json!({"type": "bots_changed"})],
            }
        });
    press(&mut w, talk::HAND_BACK);
    let sent = w.service.wait_request(|r| r["type"] == "hand_back_browser");
    assert_eq!(sent["bot"], "b1");
    settle(&mut w.rt, |a| a.bot().is_some_and(|b| !b.browser_taken));
    w.rt.finish_rows();
    assert!(!has_key(&mut w.rt, "browser-banner"));
}

#[test]
fn a_hand_back_the_service_refuses_is_said_under_the_banner() {
    let mut data = Data::sample();
    data.bots[0]["browserTaken"] = json!(true);
    let mut w = opened_on(data, "b1");
    w.service
        .refuse("hand_back_browser", "failed", "The browser is not there.");
    press(&mut w, talk::HAND_BACK);
    settle(&mut w.rt, |a| {
        a.state.pages.saves.failure(talk::HAND_BACK_KEY).is_some()
    });
    w.rt.finish_rows();
    assert!(shows(&mut w.rt, "The browser is not there."));
    assert!(has_key(&mut w.rt, "browser-banner"));
}

// ---- A question asked aside ----

/// ⌘J, and `words` asked with Enter.
fn ask_aside(w: &mut World, words: &str) -> Value {
    if !has_key(&mut w.rt, ASIDE) {
        assert!(w.rt.key_down(&KeyEvent::new("j").cmd()), "⌘J");
        w.rt.finish_rows();
    }
    type_into(w, ASIDE_INPUT, words);
    assert!(w.rt.key_down(&KeyEvent::new("Enter")));
    w.service
        .wait_request(|r| r["type"] == "ask_aside" && r["text"] == words)
}

fn settled(w: &mut World) {
    settle(&mut w.rt, |a| a.state.idle());
    rest(&mut w.rt);
}

#[test]
fn a_question_asked_aside_is_answered_while_the_bot_works_and_stays_out_of_the_log() {
    let mut w = opened_on(Data::sample(), "b2");
    assert!(has_key(&mut w.rt, STOP), "Quill works");
    press(&mut w, "attach");
    press(&mut w, "add-menu:4");
    assert!(
        w.rt.type_text("Why the valley?"),
        "the focus is in the card"
    );
    w.service.hold("ask_aside");
    press(&mut w, ASK);
    let asked = w.service.wait_request(|r| r["type"] == "ask_aside");
    assert_eq!(asked["bot"], "b2");
    assert_eq!(asked["text"], "Why the valley?");
    assert!(asked["conversation"].is_string());
    assert!(shows(&mut w.rt, "Why the valley?") && shows(&mut w.rt, "Answering…"));
    w.service.release("ask_aside");
    settled(&mut w);
    let card = node(&mut w.rt, ASIDE).expect("the card stays");
    assert!(
        find(&card, &|n| {
            n["text"]
                .as_str()
                .is_some_and(|t| t.contains("last frost 14 April"))
        })
        .is_some()
    );
    let log = node(&mut w.rt, LOG).expect("the log");
    assert!(
        find(&log, &|n| {
            n["text"]
                .as_str()
                .is_some_and(|t| t.contains("Why the valley?") || t.contains("last frost"))
        })
        .is_none()
    );
    // The work went on, and nothing was sent to the bot.
    assert!(has_key(&mut w.rt, STOP));
    assert!(
        requests_of(&w.service, "prompt").is_empty() && requests_of(&w.service, "abort").is_empty()
    );
    // Another one takes its place, typed where the first was.
    assert!(w.rt.type_text("And the plums?"));
    assert!(w.rt.key_down(&KeyEvent::new("Enter")));
    w.service
        .wait_request(|r| r["type"] == "ask_aside" && r["text"] == "And the plums?");
    settled(&mut w);
    assert!(shows(&mut w.rt, "And the plums?") && !shows(&mut w.rt, "Why the valley?"));
    press(&mut w, "aside-close");
    assert!(!has_key(&mut w.rt, ASIDE));
    assert!(
        requests_of(&w.service, "stop_aside").is_empty(),
        "it was answered"
    );
}

#[test]
fn escape_in_the_card_stops_the_question_and_not_the_bot() {
    let mut w = opened_on(Data::sample(), "b2");
    w.service.hold("ask_aside");
    let asked = ask_aside(&mut w, "Why the valley?");
    assert!(w.rt.key_down(&KeyEvent::new("Escape")));
    let stopped = w.service.wait_request(|r| r["type"] == "stop_aside");
    assert_eq!(
        (&stopped["bot"], &stopped["request"]),
        (&json!("b2"), &asked["id"])
    );
    rest(&mut w.rt);
    assert!(!has_key(&mut w.rt, ASIDE));
    assert!(requests_of(&w.service, "abort").is_empty());
    // What comes after all is nothing to show, now or when the card is opened again.
    w.service.release("ask_aside");
    settled(&mut w);
    assert!(w.rt.key_down(&KeyEvent::new("j").cmd()));
    rest(&mut w.rt);
    assert!(!shows(&mut w.rt, "last frost") && !shows(&mut w.rt, "Why the valley?"));
}

#[test]
fn stop_in_the_card_gives_the_question_back_to_be_changed() {
    let mut w = opened_on(Data::sample(), "b2");
    w.service.hold("ask_aside");
    let asked = ask_aside(&mut w, "Why the valley?");
    rest(&mut w.rt);
    press(&mut w, ASK);
    let stopped = w.service.wait_request(|r| r["type"] == "stop_aside");
    assert_eq!(stopped["request"], asked["id"]);
    assert_eq!(w.rt.state().forms.value(ASIDE_INPUT, ""), "Why the valley?");
    assert!(has_key(&mut w.rt, ASIDE));
}

#[test]
fn a_question_aside_that_is_refused_or_lost_says_why_and_is_in_the_box_again() {
    let mut w = opened_on(Data::sample(), "b2");
    w.service
        .refuse("ask_aside", "limit", "The daily limit is reached.");
    ask_aside(&mut w, "Why the valley?");
    settled(&mut w);
    assert!(shows(&mut w.rt, "The daily limit is reached."));
    assert_eq!(w.rt.state().forms.value(ASIDE_INPUT, ""), "Why the valley?");

    w.service
        .answer("ask_aside", json!({"text": "Never seen."}));
    w.service.hold("ask_aside");
    press(&mut w, ASK);
    assert!(!shows(&mut w.rt, "The daily limit is reached."));
    w.service
        .send(json!({"type": "hello", "app": "appd", "protocols": [1], "pid": 2}));
    settle(&mut w.rt, |a| {
        a.state.idle() && a.forms.value(ASIDE_INPUT, "") == "Why the valley?"
    });
    rest(&mut w.rt);
    assert!(shows(&mut w.rt, "The connection to the service was lost"));
}

#[test]
fn another_conversation_shuts_the_card_and_stops_what_it_waits_for() {
    let mut w = opened_on(Data::sample(), "b2");
    w.service.hold("ask_aside");
    let asked = ask_aside(&mut w, "Why the valley?");
    assert!(w.rt.press_key("bot-b1"));
    let stopped = w.service.wait_request(|r| r["type"] == "stop_aside");
    assert_eq!(
        (&stopped["bot"], &stopped["request"]),
        (&json!("b2"), &asked["id"])
    );
    w.service.release("ask_aside");
    settled(&mut w);
    assert!(!has_key(&mut w.rt, ASIDE));
}

#[test]
fn a_bot_that_runs_an_installed_agent_cannot_be_asked_aside_and_the_menu_says_so() {
    let mut data = Data::sample();
    let bot = data.bots.iter_mut().find(|b| b["id"] == "b1").expect("b1");
    bot["agent"] = json!(["scout-agent", "--acp"]);
    let mut w = opened_on(data, "b1");
    w.rt.key_down(&KeyEvent::new("j").cmd());
    rest(&mut w.rt);
    assert!(!has_key(&mut w.rt, ASIDE));
    press(&mut w, "attach");
    assert!(shows(&mut w.rt, "Ask aside… (only with Bate's own engine)"));
}

#[test]
fn the_card_aside_has_one_room_on_every_side() {
    for size in [(1180.0, 760.0), (480.0, 760.0)] {
        let mut w = opened_on(Data::sample(), "b2");
        w.rt.resize(size, 1.0);
        ask_aside(&mut w, "Why the valley?");
        settled(&mut w);
        let mut at =
            |key: &str| bounds_of(&node(&mut w.rt, key).unwrap_or_else(|| panic!("{key}")));
        let (card, close, copy, ask) = (at(ASIDE), at("aside-close"), at("aside-copy"), at(ASK));
        let (answer, field) = (at("aside-answer"), at("aside-text:box"));
        let room = [
            close.y - card.y,
            card.x + card.w - close.x - close.w,
            card.x + card.w - ask.x - ask.w,
            card.y + card.h - ask.y - ask.h,
            field.x - card.x,
            card.y + card.h - field.y - field.h,
            answer.x - card.x,
            field.y - answer.y - answer.h,
        ];
        assert!(
            room.iter().all(|r| (r - 12.0).abs() <= 0.5),
            "{size:?}: {room:?}"
        );
        assert!((close.y - copy.y).abs() <= 0.5 && (field.h - ask.h).abs() <= 0.5);
    }
}

// ---- The pictures ----

/// Where the goldens of a script in `scripts/talk/` are: with the others.
const SNAPSHOTS: [&str; 2] = ["--snapshots", "tests/snapshots"];

#[test]
fn find_looks_as_it_did() {
    run_script("talk/find", &SNAPSHOTS);
}

#[test]
fn the_meter_looks_as_it_did() {
    run_script("talk/meter", &SNAPSHOTS);
}

#[test]
fn the_jump_button_looks_as_it_did() {
    run_script(
        "talk/jump",
        &["--snapshots", "tests/snapshots", "--messages", "60"],
    );
}

#[test]
fn a_question_asked_aside_looks_as_it_did() {
    run_script("talk/aside", &SNAPSHOTS);
}

#[test]
fn the_paused_banner_looks_as_it_did() {
    run_script("talk/banner", &SNAPSHOTS);
}

#[test]
fn the_wheel_over_the_log_brings_the_button_a_screen_up_and_scrolling_back_takes_it_away() {
    let mut w = opened_on(Data::long(200), "b1");
    // A pointer that stands over the log while the wheel turns: what the person does.
    w.rt.pointer_move(700.0, 300.0);
    assert!(!has_key(&mut w.rt, JUMP));
    let start = w.rt.scroll_offset(LOG).unwrap().1;
    let mut ticks = 0;
    while !has_key(&mut w.rt, JUMP) {
        ticks += 1;
        assert!(ticks < 40, "the button shows within a few screens");
        w.rt.wheel(700.0, 300.0, 0.0, 120.0);
        w.rt.finish_rows();
    }
    let up = start - w.rt.scroll_offset(LOG).unwrap().1;
    assert!(up > 0.0 && up < 3000.0, "after {up} px up");
    while has_key(&mut w.rt, JUMP) {
        ticks += 1;
        assert!(ticks < 120, "back at the end the button goes");
        w.rt.wheel(700.0, 300.0, 0.0, -120.0);
        w.rt.finish_rows();
    }
    assert!(w.rt.scroll_offset(LOG).unwrap().1 >= start - 3000.0);
}

// ---- Older pages of the conversation ----

/// A long conversation that the service gives in pages of 60 entries.
fn in_pages() -> Data {
    let mut data = Data::long(200);
    data.page = Some(60);
    data
}

/// The `before` of each `open_bot` the window sent that has one, in the order they were sent.
fn befores(w: &World) -> Vec<i64> {
    requests_of(&w.service, "open_bot")
        .iter()
        .filter_map(|r| r["before"].as_i64())
        .collect()
}

#[test]
fn the_service_gives_the_newest_page_and_says_there_is_more() {
    let w = opened_on(in_pages(), "b1");
    let app = w.rt.state();
    assert!(app.state.more);
    assert!(app.state.items.len() <= 60);
    let opens = requests_of(&w.service, "open_bot");
    assert_eq!(opens[0]["limit"], 2000, "the window asks for its page size");
    assert!(
        opens[0].get("before").is_none(),
        "the first read has no before"
    );
}

#[test]
fn a_hit_in_an_older_page_is_reached_by_reading_pages_until_it_is_in() {
    let mut w = opened_on(in_pages(), "b1");
    let newest = w.rt.state().state.oldest.expect("a page was read");
    find_for(&mut w, "Question 3:");
    // The hit is far back: pages are asked for one after the other, each before the oldest
    // entry read so far, until the one that has the hit is in.
    settle(&mut w.rt, |a| a.talk.find.marked.is_some());
    w.rt.finish_rows();
    let asked = befores(&w);
    assert!(asked.len() >= 3, "{asked:?}");
    assert_eq!(
        asked[0], newest,
        "the first page is before the oldest entry read"
    );
    assert!(
        asked.windows(2).all(|p| p[1] < p[0]),
        "each one further back: {asked:?}"
    );
    let hit = w.rt.state().talk.find.hits.as_ref().unwrap()[0];
    let app = w.rt.state();
    assert!(app.state.oldest.unwrap() <= hit, "the hit is read");
    assert!(app.state.more, "and there is still more before it");
    let marked = app.talk.find.marked.expect("an item is outlined");
    assert!(app.shown.iter().any(|s| s.id() == marked));
    for r in requests_of(&w.service, "open_bot")
        .iter()
        .filter(|r| r.get("before").is_some())
    {
        assert_eq!(r["bot"], "b1");
        assert_eq!(r["conversation"], "c-b1");
        assert_eq!(r["limit"], 2000);
    }
    // The item is in the log's view, outlined.
    assert!(has_key(&mut w.rt, "marked"));
    let log = by_key(&mut w.rt, LOG);
    let at = by_key(&mut w.rt, "marked");
    assert!(
        at.y >= log.y - 1.0 && at.y + at.h <= log.y + log.h + 1.0,
        "{at:?} in {log:?}"
    );
    assert!(shows(
        &mut w.rt,
        "Question 3: how does step 3 of the harvest plan go?"
    ));
    // Stepping to the newest hit again needs no page, and no page is asked for twice.
    let before = befores(&w).len();
    w.rt.update(|app, act| native::talk::step(app, act, -1));
    w.rt.finish_rows();
    assert_eq!(befores(&w).len(), before);
}

#[test]
fn a_hit_of_another_conversation_opens_it_reads_back_to_the_hit_and_shows_it() {
    let mut w = opened_on(in_pages(), "b5");
    // A hit of Maple's conversation, far back: what the palette gives.
    let base = Data::sample().transcripts["b1"].len() as i64;
    let seq = base + 3 * 4 + 1;
    w.rt.update(|app, act| native::talk::reach(app, act, "b1", "c-b1", seq));
    settle(&mut w.rt, |a| a.talk.find.marked.is_some());
    // The rows that were not built are built and measured, and the hit stays where it was put.
    for _ in 0..2 {
        w.rt.update(|_, _| ());
        w.rt.finish_rows();
    }
    let app = w.rt.state();
    assert_eq!(app.state.open.as_ref().map(|o| o.bot.as_str()), Some("b1"));
    assert_eq!(app.screen, native::app::Screen::Chat);
    assert!(app.state.oldest.unwrap() <= seq, "read back to the hit");
    assert!(!befores(&w).is_empty());
    let log = by_key(&mut w.rt, LOG);
    let at = by_key(&mut w.rt, "marked");
    assert!(at.y >= log.y - 1.0 && at.y + at.h <= log.y + log.h + 1.0);
    close_to(
        at.y + at.h / 2.0,
        log.y + log.h / 2.0,
        native::tokens::SPACE_5,
        "the hit is in the middle of the log",
    );
    assert!(!at_end(&mut w.rt), "the log is not at its end");
    assert!(shows(
        &mut w.rt,
        "Question 3: how does step 3 of the harvest plan go?"
    ));
}

#[test]
fn a_hit_that_no_page_has_shows_the_oldest_entry_read_when_the_service_has_no_more() {
    // The hit is in a conversation of one page: nothing older to ask for.
    let mut w = opened_on(Data::sample(), "b1");
    find_for(&mut w, "plum");
    assert!(befores(&w).is_empty());
    assert!(has_key(&mut w.rt, "marked"));
}

#[test]
fn the_log_read_near_its_top_asks_for_the_page_before_and_keeps_its_place() {
    let mut w = opened_on(in_pages(), "b1");
    w.rt.pointer_move(700.0, 300.0);
    let newest = w.rt.state().state.oldest.unwrap();
    let mut ticks = 0;
    while w.rt.scroll_offset(LOG).is_some_and(|(_, y)| y > 0.0) {
        ticks += 1;
        assert!(ticks < 400, "the log gets to its top");
        w.rt.wheel(700.0, 300.0, 0.0, 600.0);
        w.rt.finish_rows();
    }
    // The person stops there: the page before is asked for all the same.
    let first = w.rt.state().shown.first().map(|s| s.id()).unwrap();
    settle(&mut w.rt, move |a| {
        a.state.oldest.is_some_and(|o| o < newest)
    });
    assert_eq!(
        befores(&w),
        [newest],
        "one page, before the oldest entry read"
    );
    // The words of the first row read before the page: it is where it was read.
    w.rt.finish_rows();
    let app = w.rt.state();
    let index = app.shown.iter().position(|s| s.id() == first).unwrap();
    assert!(index > 0, "the older rows are in front of it");
    assert!(
        app.shown.windows(2).all(|p| p[0].id() < p[1].id()),
        "in the order of the conversation"
    );
    let native::chat::Shown::Item(native::chat::Item::User(said)) = &app.shown[index] else {
        panic!("the first row of the page read first is a message of the person's");
    };
    let text = said.text.clone();
    // The log is not at its end, and the row that was first is built: it is where the view is.
    assert!(!at_end(&mut w.rt));
    assert!(
        shows(&mut w.rt, &text),
        "the row that was read is still in view"
    );
    assert!(
        has_key(&mut w.rt, JUMP),
        "away from the end: the way back shows"
    );
}

#[test]
fn the_page_before_is_asked_for_when_the_view_is_less_than_300_px_from_the_top() {
    let mut w = opened_on(in_pages(), "b1");
    let to = |w: &mut World, y: f32| {
        let now = w.rt.scroll_offset(LOG).unwrap().1;
        assert!(w.rt.scroll_by(LOG, 0.0, y - now));
        w.rt.finish_rows();
    };
    // 320 px from the top: nothing is asked for.
    to(&mut w, 320.0);
    w.rt.update(|_, _| ());
    w.rt.finish_rows();
    assert!(
        befores(&w).is_empty(),
        "320 px from the top asks for nothing"
    );
    // 280 px from the top: the page before the oldest read.
    let newest = w.rt.state().state.oldest.unwrap();
    to(&mut w, 280.0);
    settle(&mut w.rt, move |a| {
        a.state.oldest.is_some_and(|o| o < newest)
    });
    assert_eq!(befores(&w), [newest]);
}

#[test]
fn a_page_is_not_asked_for_while_one_is_awaited_and_a_refused_one_says_why() {
    let mut w = opened_on(in_pages(), "b1");
    w.service
        .refuse("open_bot", "unavailable", "the history is not readable");
    w.rt.update(|app, _| {
        app.read_older();
        app.read_older();
    });
    settle(&mut w.rt, |a| a.state.error.is_some());
    assert_eq!(befores(&w).len(), 1, "one request for two asks");
    assert_eq!(
        w.rt.state().state.error.as_deref(),
        Some("the history is not readable")
    );
    assert!(!w.rt.state().state.paging);
}
