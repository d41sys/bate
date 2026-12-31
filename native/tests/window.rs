//! The window against a made-up service on a socket, run with weft's runtime and no window: what
//! a person would see and do, and what the service gets.

#![cfg(feature = "gui")]

mod support;

use native::app::Screen;
use native::app::{App, COMPOSER, LOG, STOP, picture_now};
use native::bridge::Bridge;
use native::fixture::{Data, Fixture};
use native::window::{rest, runtime, settle};
use native::zone::Zone;
use serde_json::{Value, json};
use support::*;
use weft::{KeyEvent, Rect, Runtime, Scheme};
use weft_gfx::Cmd;
use weft_platform::Scene;

#[test]
fn the_bots_are_listed_by_project_with_the_state_of_each() {
    let mut w = world();
    let all = texts(&mut w.rt);
    for words in [
        "Orchard", "Harbor", "Bots", "Maple", "Quill", "Bram", "Moss", "Wren", "Sedge",
    ] {
        assert!(
            all.iter().any(|t| t == words),
            "{words} is listed in {all:?}"
        );
    }
    // The projects come before the bots in none; each bot is under its project.
    let at = |name: &str| all.iter().position(|t| t == name).expect(name);
    assert!(at("Orchard") < at("Maple") && at("Maple") < at("Quill") && at("Quill") < at("Bram"));
    assert!(at("Bram") < at("Harbor") && at("Harbor") < at("Moss"));
    assert!(at("Moss") < at("Bots") && at("Bots") < at("Wren") && at("Wren") < at("Sedge"));
    // The states: working, needing the person, paused.
    for words in ["Working…", "Needs you", "Paused"] {
        assert!(all.iter().any(|t| t == words), "{words} in {all:?}");
    }
    assert!(
        all.contains(&"What needs you, and what your bots are doing.".to_owned()),
        "{all:?}"
    );
}

#[test]
fn a_press_on_a_bot_opens_its_conversation() {
    let mut w = opened("b1");
    // The conversation is taller than the window and opens at its end: what is read last is built.
    assert!(shows(&mut w.rt, "Started the plum note"));
    assert!(at_end(&mut w.rt), "a conversation opens at its end");
    assert!(w.rt.scroll_by(LOG, 0.0, -10000.0));
    native::window::rest(&mut w.rt);
    assert!(shows(
        &mut w.rt,
        "Can you tidy up the notes about the orchard"
    ));
    assert!(w.rt.scroll_to_end(LOG));
    native::window::rest(&mut w.rt);
    assert_eq!(
        placeholder(&mut w.rt),
        "Message Maple",
        "the message box names the bot"
    );
    // The service was asked for that bot's conversation, and the message box has the focus.
    assert_eq!(requests_of(&w.service, "open_bot")[0]["bot"], "b1");
    assert_eq!(w.rt.focused().as_ref().map(|k| k.as_str()), Some(COMPOSER));
    assert!(at_end(&mut w.rt), "a conversation opens at its end");
    // Another bot: its own (empty) conversation replaces it.
    assert!(w.rt.press_key("bot-b5"));
    settle(&mut w.rt, |a| {
        a.state.loaded && a.state.open.as_ref().is_some_and(|o| o.bot == "b5")
    });
    assert!(!shows(&mut w.rt, "Started the plum note"));
    assert_eq!(placeholder(&mut w.rt), "Message Wren");
}

#[test]
fn a_reply_that_streams_in_appears_and_the_log_stays_at_its_end() {
    let mut w = opened("b1");
    assert!(at_end(&mut w.rt));
    let others = workings(&mut w.rt);
    w.service.say(
        "b1",
        json!({"type": "prompt", "nonce": "n9", "text": "Count the crates."}),
    );
    w.service
        .say("b1", json!({"type": "turn_start", "nonce": "n9"}));
    for n in 1..=24 {
        w.service.say(
            "b1",
            json!({"type": "text", "delta": format!("Crate number {n} is full.\n\n")}),
        );
    }
    settle(&mut w.rt, |a| {
        a.state.items.iter().any(
            |i| matches!(i, native::chat::Item::Reply { text, .. } if text.contains("number 24")),
        )
    });
    native::window::rest(&mut w.rt);
    // The reply is taller than the window: the message it answers is above what is drawn.
    assert!(
        w.rt.state()
            .state
            .items
            .iter()
            .any(|i| matches!(i, native::chat::Item::User(s) if s.text == "Count the crates."))
    );
    assert!(
        shows(&mut w.rt, "Crate number 24 is full."),
        "the newest words are drawn"
    );
    assert!(
        at_end(&mut w.rt),
        "the log holds on to its end as the reply grows"
    );
    assert_eq!(
        workings(&mut w.rt),
        others + 1,
        "the mark under the last message"
    );
    // The reply is one message, which grew: one reply item holds all of it.
    let replies = w
        .rt
        .state()
        .state
        .items
        .iter()
        .filter(|i| matches!(i, native::chat::Item::Reply { text, .. } if text.contains("Crate number 1 ")))
        .count();
    assert_eq!(replies, 1);
    // And when the turn ends the mark goes.
    w.service
        .say("b1", json!({"type": "turn_end", "reason": "done"}));
    settle(&mut w.rt, |a| !a.state.running);
    native::window::rest(&mut w.rt);
    assert_eq!(workings(&mut w.rt), others);
    assert!(at_end(&mut w.rt));
}

#[test]
fn a_reader_who_scrolled_up_is_left_where_they_are_when_more_arrives() {
    let mut w = opened("b1");
    assert!(w.rt.scroll_by(LOG, 0.0, -400.0));
    let before = w.rt.scroll_offset(LOG).unwrap().1;
    w.service
        .say("b1", json!({"type": "turn_start", "nonce": "n8"}));
    w.service
        .say("b1", json!({"type": "text", "delta": "Something new."}));
    settle(&mut w.rt, |a| a.state.running);
    assert!(!at_end(&mut w.rt));
    assert!((w.rt.scroll_offset(LOG).unwrap().1 - before).abs() < 1.0);
}

#[test]
fn a_typed_message_is_sent_with_enter_and_reaches_the_service() {
    let mut w = opened("b1");
    assert!(w.rt.type_text("Please water the pears."));
    assert!(w.rt.key_down(&KeyEvent::new("Enter")));
    let sent = w.service.wait_request(|r| r["type"] == "prompt");
    assert_eq!(sent["bot"], "b1");
    assert_eq!(sent["text"], "Please water the pears.");
    assert!(sent["nonce"].as_str().is_some_and(|n| !n.is_empty()));
    // The box is empty again, and the service's echo of the message is in the conversation.
    assert_eq!(w.rt.state().text, "");
    settle(&mut w.rt, |a| {
        a.state.items.iter().any(
            |i| matches!(i, native::chat::Item::User(s) if s.text == "Please water the pears."),
        )
    });
    native::window::rest(&mut w.rt);
    assert!(shows(&mut w.rt, "Please water the pears."));
    assert!(at_end(&mut w.rt), "the message the person sent is in view");
}

#[test]
fn shift_enter_is_a_new_line_and_the_send_button_sends() {
    let mut w = opened("b1");
    w.rt.type_text("first");
    w.rt.key_down(&KeyEvent::new("Enter").shift());
    w.rt.type_text("second");
    assert_eq!(w.rt.state().text, "first\nsecond");
    assert!(
        requests_of(&w.service, "prompt").is_empty(),
        "nothing was sent yet"
    );
    assert!(w.rt.press_key("send"));
    let sent = w.service.wait_request(|r| r["type"] == "prompt");
    assert_eq!(sent["text"], "first\nsecond");
}

#[test]
fn an_empty_message_is_not_sent() {
    let mut w = opened("b1");
    w.rt.type_text("   ");
    w.rt.key_down(&KeyEvent::new("Enter"));
    w.rt.press_key("send");
    assert!(requests_of(&w.service, "prompt").is_empty());
}

#[test]
fn stop_sends_stop_while_the_bot_works() {
    let mut w = opened("b1");
    assert!(
        w.rt.rect_of(STOP).is_none(),
        "no stop button while the bot is idle"
    );
    w.service.say(
        "b1",
        json!({"type": "prompt", "nonce": "n7", "text": "Go on."}),
    );
    w.service
        .say("b1", json!({"type": "turn_start", "nonce": "n7"}));
    settle(&mut w.rt, |a| a.state.running);
    native::window::rest(&mut w.rt);
    assert!(w.rt.rect_of(STOP).is_some(), "the stop button shows");
    assert!(w.rt.press_key(STOP));
    let stop = w.service.wait_request(|r| r["type"] == "abort");
    assert_eq!(stop["bot"], "b1");
}

#[test]
fn escape_stops_the_bot_too() {
    let mut w = opened("b1");
    w.service
        .say("b1", json!({"type": "turn_start", "nonce": "n7"}));
    settle(&mut w.rt, |a| a.state.running);
    native::window::rest(&mut w.rt);
    assert!(w.rt.key_down(&KeyEvent::new("Escape")));
    w.service.wait_request(|r| r["type"] == "abort");
}

#[test]
fn the_keyboard_moves_between_bots() {
    let mut w = opened("b1");
    // The next bot in the sidebar's order: Quill, then Bram.
    w.rt.key_down(&KeyEvent::new("]").cmd());
    settle(&mut w.rt, |a| {
        a.state.open.as_ref().is_some_and(|o| o.bot == "b2")
    });
    w.rt.key_down(&KeyEvent::new("3").cmd());
    settle(&mut w.rt, |a| {
        a.state.open.as_ref().is_some_and(|o| o.bot == "b3")
    });
    w.rt.key_down(&KeyEvent::new("[").cmd());
    settle(&mut w.rt, |a| {
        a.state.open.as_ref().is_some_and(|o| o.bot == "b2")
    });
    // Ctrl+Tab goes on, Ctrl+Shift+Tab goes back.
    w.rt.key_down(&KeyEvent::new("Tab").ctrl());
    settle(&mut w.rt, |a| {
        a.state.open.as_ref().is_some_and(|o| o.bot == "b3")
    });
    w.rt.key_down(&KeyEvent::new("Tab").ctrl().shift());
    settle(&mut w.rt, |a| {
        a.state.open.as_ref().is_some_and(|o| o.bot == "b2")
    });
    // A row is reached with Tab and opened with Enter.
    assert!(w.rt.focus("bot-b5"));
    w.rt.key_down(&KeyEvent::new("Enter"));
    settle(&mut w.rt, |a| {
        a.state.open.as_ref().is_some_and(|o| o.bot == "b5")
    });
}

#[test]
fn a_reply_that_ends_in_a_bot_that_is_not_open_is_marked_new() {
    let mut w = opened("b1");
    assert!(!shows(&mut w.rt, "New reply"));
    w.service
        .say("b5", json!({"type": "turn_end", "reason": "done"}));
    settle(&mut w.rt, |a| a.state.unread.contains("b5"));
    assert!(shows(&mut w.rt, "New reply"));
    assert!(w.rt.press_key("bot-b5"));
    settle(&mut w.rt, |a| {
        a.state.open.as_ref().is_some_and(|o| o.bot == "b5")
    });
    assert!(!shows(&mut w.rt, "New reply"));
}

#[test]
fn what_is_shown_can_be_selected_and_copied() {
    let mut w = opened("b1");
    assert!(w.rt.select_all_content());
    assert!(w.rt.copy_selection());
    let copied = w.rt.clipboard().expect("something was copied");
    assert!(copied.contains("Started the plum note"), "{copied}");
    assert!(
        copied.contains("Yes, please. Start with the plums"),
        "{copied}"
    );
}

#[test]
fn a_run_of_calls_opens_to_its_calls_and_folds_again() {
    let mut w = opened("b1");
    assert!(w.rt.scroll_by(LOG, 0.0, -10000.0));
    native::window::rest(&mut w.rt);
    assert!(!shows(&mut w.rt, "ls notes | wc -l"));
    assert!(w.rt.press_key("run-3/summary"));
    native::window::rest(&mut w.rt);
    assert!(shows(&mut w.rt, "ls notes | wc -l"));
    assert!(w.rt.press_key("run-3/summary"));
    native::window::rest(&mut w.rt);
    assert!(!shows(&mut w.rt, "ls notes | wc -l"));
}

#[test]
fn a_conversation_can_be_started_anew() {
    let mut w = opened("b1");
    assert!(w.rt.press_key("new-conversation"));
    w.service.wait_request(|r| r["type"] == "new_conversation");
    settle(&mut w.rt, |a| {
        a.state
            .open
            .as_ref()
            .is_some_and(|o| o.conversation.as_deref() == Some("c-b1-new"))
            && a.state.loaded
    });
    native::window::rest(&mut w.rt);
    assert!(!shows(&mut w.rt, "Started the plum note"));
}

// ---- Nothing polls: the service's lines are what wake the window ----

#[test]
fn a_window_the_service_says_nothing_to_draws_no_frame() {
    let mut w = world();
    // The sample world has a bot at work, whose dot breathes: an idle window has none.
    w.service.change(|data| {
        for bot in &mut data.bots {
            bot["busy"] = json!(false);
        }
    });
    w.service.send(json!({"type": "bots_changed"}));
    settle(&mut w.rt, |a| {
        a.state.bots.iter().all(|b| !b.busy) && a.state.idle()
    });
    rest(&mut w.rt);
    w.rt.frame();
    let before = w.rt.stats();
    assert!(!Scene::is_dirty(&w.rt), "nothing waits for a frame");
    assert!(!Scene::is_animating(&w.rt), "nothing moves");
    assert_eq!(Scene::frame_delay(&w.rt), None, "no frame is asked for");
    // The window's turns come and find nothing.
    for _ in 0..20 {
        Scene::poll(&mut w.rt);
    }
    let after = w.rt.stats();
    assert_eq!(
        (after.views_run, after.layouts_run, after.lists_built),
        (before.views_run, before.layouts_run, before.lists_built)
    );
    assert!(!Scene::is_dirty(&w.rt));
}

#[test]
fn five_hundred_lines_from_the_bridge_thread_arrive_in_order_and_are_one_turn() {
    let mut w = opened("b1");
    w.rt.frame();
    let before = w.rt.stats();
    for n in 0..500 {
        w.service.say(
            "b1",
            json!({"type": "prompt", "nonce": format!("e{n}"), "text": format!("event {n}")}),
        );
    }
    let said = |a: &App| {
        a.state
            .items
            .iter()
            .filter_map(|i| match i {
                native::chat::Item::User(s) if s.text.starts_with("event ") => Some(s.text.clone()),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    settle(&mut w.rt, |a| said(a).len() == 500);
    let want: Vec<String> = (0..500).map(|n| format!("event {n}")).collect();
    assert_eq!(said(w.rt.state()), want);
    assert!(Scene::is_dirty(&w.rt), "what came waits for the next frame");
    w.rt.frame();
    // The lines that came in one burst may reach the window in a few turns, never one for each.
    let views = w.rt.stats().views_run - before.views_run;
    assert!(views < 100, "{views} views for 500 lines");
}

// ---- Bate's themes follow the system's appearance ----

/// Where the text `words` is drawn.
fn text_rect(rt: &mut Runtime<App>, words: &str) -> Rect {
    fn find(node: &Value, words: &str) -> Option<Rect> {
        if node["text"] == words {
            let b = &node["bounds"];
            let f = |k: &str| b[k].as_f64().expect("a number") as f32;
            return Some(Rect {
                x: f("x"),
                y: f("y"),
                w: f("w"),
                h: f("h"),
            });
        }
        node["children"]
            .as_array()?
            .iter()
            .find_map(|c| find(c, words))
    }
    find(&rt.tree(), words).unwrap_or_else(|| panic!("`{words}` is not drawn"))
}

/// The sidebar and the sheet are drawn from the tokens by the scheme of the view; the bar of a
/// quote in a reply is drawn by the engine from the theme, so it shows whose theme is in.
#[test]
fn the_system_switching_between_light_and_dark_keeps_bates_colours() {
    use native::tokens::Tokens;
    let mut w = opened("b1");
    let quote = "Nothing was deleted; every note is still where it was, one folder down.";
    for (dark, scheme) in [
        (true, Scheme::Dark),
        (false, Scheme::Light),
        (true, Scheme::Dark),
    ] {
        Scene::set_dark(&mut w.rt, dark);
        let k = Tokens::of(scheme);
        let at = text_rect(&mut w.rt, quote);
        // The bar stands the quote's padding before its words.
        let bar = native::tokens::theme(scheme);
        let x = (at.x - bar.prose.quote_pad_x - bar.prose.quote_bar / 2.0) as usize;
        let y = (at.y + at.h / 2.0) as usize;
        let (Some(side), Some(panel)) = (pixel(&mut w.rt, 88, 268), pixel(&mut w.rt, x, y)) else {
            return;
        };
        let close = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= 1);
        assert!(
            close(side, rgb(k.bg_side)),
            "{scheme:?}: the sidebar is {side:?}"
        );
        assert!(
            close(panel, rgb(bar.colors.line_strong)),
            "{scheme:?}: the quote's bar is {panel:?}, not {:?}",
            rgb(bar.colors.line_strong)
        );
    }
}

// ---- A working mark breathes, and holds still when motion is reduced ----

/// The alpha the mark with `key` is filled with: of the rectangle drawn where it is placed, in
/// the window's space or, inside the conversation's scroller, in the scroller's own.
fn mark_opacity(rt: &mut Runtime<App>, key: &str) -> f32 {
    let at: Rect = rt.rect_of(key).expect("the mark is there");
    let mut places = vec![(at.x, at.y)];
    if let (Some(log), Some((dx, dy))) = (rt.rect_of(LOG), rt.scroll_offset(LOG)) {
        places.push((at.x - log.x + dx, at.y - log.y + dy));
    }
    rt.frame()
        .cmds
        .iter()
        .find_map(|c| match c {
            Cmd::Rect {
                rect,
                paint: weft_gfx::Paint::Solid(color),
                ..
            } if (rect.w - at.w).abs() < 0.1
                && places
                    .iter()
                    .any(|p| (rect.x - p.0).abs() < 1.5 && (rect.y - p.1).abs() < 1.5) =>
            {
                Some(color.a)
            }
            _ => None,
        })
        .expect("the mark is drawn")
}

#[test]
fn the_working_dot_of_a_bot_steps_out_and_back_and_holds_the_middle_under_reduced_motion() {
    let mut w = world_from(true);
    w.rt.frame();
    let mut seen = Vec::new();
    for _ in 0..30 {
        w.rt.advance(0.1);
        seen.push(mark_opacity(&mut w.rt, "pulse-b2"));
    }
    let (low, high) = seen
        .iter()
        .fold((f32::MAX, f32::MIN), |(lo, hi), v| (lo.min(*v), hi.max(*v)));
    assert!(low < 0.45 && high > 0.9, "it goes out and back: {seen:?}");
    // The page's `beat`: 1.4 s round, so in three seconds it has been low twice.
    let dips = seen
        .windows(2)
        .filter(|t| t[1] < 0.45 && t[0] > 0.45)
        .count();
    assert!(dips >= 2, "it breathes again and again: {seen:?}");

    w.rt.set_reduced_motion(true);
    w.rt.frame();
    w.rt.advance(0.5);
    let held = mark_opacity(&mut w.rt, "pulse-b2");
    for _ in 0..10 {
        w.rt.advance(0.1);
        assert_eq!(
            mark_opacity(&mut w.rt, "pulse-b2"),
            held,
            "it stays where it is"
        );
    }
    assert!(held > 0.4 && held < 0.9, "in the middle of its two: {held}");
    assert!(!w.rt.is_moving(), "and nothing moves");
}

/// Where `key` is on the first frame after `press`, and where it comes to rest.
fn first_and_last(w: &mut World, press: &str, key: &str) -> (Rect, Rect) {
    assert!(w.rt.press_key(press), "{press} is there");
    w.rt.advance(1.0 / 60.0);
    let first = w.rt.rect_of(key).expect("it is there at once");
    native::window::rest(&mut w.rt);
    (first, w.rt.rect_of(key).expect("it stays"))
}

#[test]
fn the_drawer_slides_in_and_is_there_at_once_when_motion_is_reduced() {
    for reduced in [false, true] {
        let mut w = world();
        w.rt.resize((620.0, 760.0), 1.0);
        w.rt.set_reduced_motion(reduced);
        native::window::rest(&mut w.rt);
        let (first, last) = first_and_last(&mut w, "nav-toggle", "search");
        assert_eq!(
            (first.x - last.x).abs() < 0.5,
            reduced,
            "reduced {reduced}: from {first:?} to {last:?}"
        );
    }
}

#[test]
fn a_fold_opens_at_once_when_motion_is_reduced() {
    let mut w = opened("b1");
    w.rt.set_reduced_motion(true);
    native::window::rest(&mut w.rt);
    let head = keys_with(&mut w.rt, "run-")
        .into_iter()
        .find(|k| k.ends_with("/summary"))
        .expect("a run of the plum conversation");
    let (first, last) = first_and_last(&mut w, &head, &head);
    assert!(
        (first.y - last.y).abs() < 0.5,
        "nothing moves: from {first:?} to {last:?}"
    );
}

#[test]
fn the_dots_under_the_last_message_breathe_while_the_bot_works_and_go_when_it_stops() {
    let mut w = opened("b1");
    w.rt.frame();
    w.service
        .say("b1", json!({"type": "turn_start", "nonce": "n9"}));
    settle(&mut w.rt, |a| a.state.running);
    w.rt.frame();
    // Three seconds in steps of a twentieth: two turns of the page's 1.4 s `beat`.
    let seen: Vec<f32> = (0..60)
        .map(|_| {
            w.rt.advance(0.05);
            mark_opacity(&mut w.rt, "working-dot-0")
        })
        .collect();
    let (low, high) = seen
        .iter()
        .fold((f32::MAX, f32::MIN), |(lo, hi), v| (lo.min(*v), hi.max(*v)));
    assert!(low < 0.45 && high > 0.95, "they go out and back: {seen:?}");
    let falls = seen.windows(2).filter(|t| t[1] < t[0] - 0.01).count();
    assert!(falls >= 4, "they dim again after they brighten: {seen:?}");
    w.service
        .say("b1", json!({"type": "turn_end", "reason": "done"}));
    settle(&mut w.rt, |a| !a.state.running);
    w.rt.frame();
    assert!(
        keys_with(&mut w.rt, "working-dot-").is_empty(),
        "no dots once it is done"
    );
}

// ---- What is done with a message shows while it is pointed at ----

/// How many pictures (signs) are drawn inside `area`.
fn signs_in(rt: &mut Runtime<App>, area: Rect) -> usize {
    rt.frame()
        .cmds
        .iter()
        .filter(|c| match c {
            Cmd::Image { rect, .. } => {
                rect.x >= area.x - 0.5
                    && rect.y >= area.y - 0.5
                    && rect.x + rect.w <= area.x + area.w + 0.5
                    && rect.y + rect.h <= area.y + area.h + 0.5
            }
            _ => false,
        })
        .count()
}

#[test]
fn the_tray_under_a_reply_shows_while_the_pointer_is_over_it_and_copies_it() {
    let mut w = opened("b1");
    // Not the newest reply: its actions are in sight without the pointer.
    let mut keys = keys_with(&mut w.rt, "copy-reply-");
    keys.pop();
    let key = keys.pop().expect("an earlier reply has a tray");
    let tray = w.rt.rect_of(&key).expect("the button is placed");
    w.rt.advance(1.0);
    assert_eq!(signs_in(&mut w.rt, tray), 0, "it is not drawn yet");
    // Over the reply, away from the button.
    w.rt.pointer_move(tray.x - 200.0, tray.y + tray.h / 2.0);
    w.rt.advance(1.0);
    assert_eq!(signs_in(&mut w.rt, tray), 1, "it is there while pointed at");
    assert!(w.rt.press_key(&key));
    assert!(
        w.rt.clipboard()
            .is_some_and(|c| c.contains("I grouped the notes by tree")),
        "it copied the reply"
    );
    w.rt.pointer_move(5.0, 5.0);
    w.rt.advance(1.0);
    assert_eq!(
        signs_in(&mut w.rt, tray),
        0,
        "and goes when the pointer does"
    );
}

// ---- Approvals, questions, the queue, conversations and Today ----

/// The requests of `command` the service has had, in order, for what is in them.
fn answers(service: &Fixture) -> Vec<(String, String, String, String)> {
    requests_of(service, "answer")
        .iter()
        .map(|r| {
            let field = |k: &str| r[k].as_str().unwrap_or_default().to_owned();
            (
                field("bot"),
                field("conversation"),
                field("question"),
                field("choice"),
            )
        })
        .collect()
}

fn asks_nothing(a: &App) -> bool {
    a.state.questions.is_empty()
}

#[test]
fn a_question_that_waits_is_a_card_with_the_choices_and_a_press_sends_the_answer() {
    let mut w = opened("b3");
    // What the bot asks, all of it, and the choices the service offered, Deny apart at the end.
    for words in [
        "Run a command",
        "ls -la notes",
        "Allow once",
        "Allow in this conversation",
        "Deny",
    ] {
        assert!(shows(&mut w.rt, words), "the card says `{words}`");
    }
    assert!(
        w.rt.rect_of("answer-q-bram-Always").is_some(),
        "Always allow has its button"
    );
    assert!(w.rt.press_key("answer-q-bram-Approve"));
    // A second press while the first is on its way sends nothing.
    w.rt.press_key("answer-q-bram-Approve");
    w.rt.press_key("answer-q-bram-Deny");
    w.service.wait_request(|r| r["type"] == "answer");
    assert_eq!(
        answers(&w.service),
        [(
            "b3".into(),
            "c-b3".into(),
            "q-bram".into(),
            "Approve".into()
        )]
    );
    // The card goes when the service says the question is closed, not before.
    settle(&mut w.rt, asks_nothing);
    native::window::rest(&mut w.rt);
    assert!(w.rt.rect_of("question-q-bram").is_none());
}

#[test]
fn marker_text_in_an_approval_does_not_make_risk_badges() {
    let mut w = opened("b1");
    let title = "Read [destructive] notes";
    let target = "notes/[external].txt";
    w.service.say(
        "b1",
        json!({"type": "question", "question": "q-markers", "title": title,
            "options": ["Approve", "Deny"], "kind": "read", "target": target}),
    );
    settle(&mut w.rt, |a| !a.state.questions.is_empty());
    native::window::rest(&mut w.rt);
    assert!(shows(&mut w.rt, title));
    assert!(shows(&mut w.rt, target));
    let shown = texts(&mut w.rt);
    for badge in ["Destructive", "External"] {
        assert!(
            !shown.iter().any(|text| text == badge),
            "unexpected {badge} badge"
        );
    }
}

#[test]
fn deny_and_always_allow_send_their_own_choice() {
    let mut w = opened("b3");
    assert!(w.rt.press_key("answer-q-bram-Deny"));
    w.service.wait_request(|r| r["type"] == "answer");
    assert_eq!(answers(&w.service)[0].3, "Deny");
    let mut w = opened("b3");
    assert!(w.rt.press_key("answer-q-bram-Always"));
    w.service.wait_request(|r| r["type"] == "answer");
    assert_eq!(answers(&w.service)[0].3, "Always");
}

#[test]
fn a_question_that_comes_while_the_conversation_is_open_is_answered_with_the_keys() {
    let mut w = opened("b1");
    assert!(w.rt.rect_of("question-q-live").is_none());
    let ask = |id: &str| {
        json!({"type": "question", "question": id, "title": "Run a command",
            "options": ["Approve", "Deny"], "kind": "run", "target": "date"})
    };
    w.service.say("b1", ask("q-live"));
    settle(&mut w.rt, |a| !a.state.questions.is_empty());
    native::window::rest(&mut w.rt);
    assert!(w.rt.rect_of("question-q-live").is_some());
    assert_eq!(
        placeholder(&mut w.rt),
        "Or say what to do instead: that denies the request"
    );
    // ⌘Enter allows it once; the stray Enter of the message box does not.
    assert!(w.rt.key_down(&KeyEvent::new("Enter").cmd()));
    let first = w.service.wait_request(|r| r["type"] == "answer");
    assert_eq!(
        (first["question"].as_str(), first["choice"].as_str()),
        (Some("q-live"), Some("Approve"))
    );
    settle(&mut w.rt, asks_nothing);
    // Escape denies the next one instead of stopping the bot.
    w.service.say("b1", ask("q-live-2"));
    settle(&mut w.rt, |a| !a.state.questions.is_empty());
    assert!(w.rt.key_down(&KeyEvent::new("Escape")));
    w.service
        .wait_request(|r| r["type"] == "answer" && r["question"] == "q-live-2");
    assert_eq!(answers(&w.service)[1].3, "Deny");
    assert!(requests_of(&w.service, "abort").is_empty());
}

#[test]
fn a_message_written_while_a_question_waits_denies_it_and_steers() {
    let mut w = opened("b3");
    assert!(w.rt.type_text("Use cat instead."));
    assert!(w.rt.key_down(&KeyEvent::new("Enter")));
    w.service.wait_request(|r| r["type"] == "steer");
    let order: Vec<String> = w
        .service
        .requests()
        .iter()
        .filter(|r| r["type"] == "answer" || r["type"] == "steer")
        .map(|r| r["type"].as_str().unwrap_or_default().to_owned())
        .collect();
    assert_eq!(order, ["answer", "steer"], "the question is denied first");
    assert_eq!(answers(&w.service)[0].3, "Deny");
    let steer = &requests_of(&w.service, "steer")[0];
    assert_eq!(
        (steer["bot"].as_str(), steer["text"].as_str()),
        (Some("b3"), Some("Use cat instead."))
    );
    assert!(requests_of(&w.service, "prompt").is_empty());
}

#[test]
fn enter_queues_while_a_turn_runs_and_option_enter_steers() {
    let mut w = opened("b2");
    assert_eq!(
        placeholder(&mut w.rt),
        "Enter queues, ⌥Enter steers the turn"
    );
    // The two that wait are shown, each with a button to take it out.
    assert!(shows(&mut w.rt, "And then count what is left."));
    assert!(w.rt.rect_of("unqueue-n-q2").is_some());
    // Enter: a prompt, which the service queues.
    w.rt.type_text("Then rake the leaves.");
    assert!(w.rt.key_down(&KeyEvent::new("Enter")));
    let queued = w.service.wait_request(|r| r["type"] == "prompt");
    assert_eq!(queued["text"], "Then rake the leaves.");
    assert!(requests_of(&w.service, "steer").is_empty());
    settle(&mut w.rt, |a| a.state.queue.len() == 3);
    native::window::rest(&mut w.rt);
    assert!(
        shows(&mut w.rt, "Then rake the leaves."),
        "it waits in the queue"
    );
    // Option+Enter: into the turn that runs.
    w.rt.type_text("Do the barn first.");
    assert!(w.rt.key_down(&KeyEvent::new("Enter").alt()));
    let steered = w.service.wait_request(|r| r["type"] == "steer");
    assert_eq!(
        (
            steered["bot"].as_str(),
            steered["conversation"].as_str(),
            steered["text"].as_str()
        ),
        (Some("b2"), Some("c-b2"), Some("Do the barn first."))
    );
    assert_eq!(
        requests_of(&w.service, "prompt").len(),
        1,
        "it was not queued too"
    );
    assert_eq!(w.rt.state().text, "");
}

#[test]
fn option_enter_on_a_bot_that_does_not_work_is_a_plain_message() {
    let mut w = opened("b1");
    w.rt.type_text("Water the pears.");
    assert!(w.rt.key_down(&KeyEvent::new("Enter").alt()));
    w.service.wait_request(|r| r["type"] == "prompt");
    assert!(requests_of(&w.service, "steer").is_empty());
}

#[test]
fn a_message_that_waits_can_be_taken_out_of_the_queue() {
    let mut w = opened("b2");
    assert!(w.rt.press_key("unqueue-n-q2"));
    let removed = w.service.wait_request(|r| r["type"] == "remove_queued");
    assert_eq!(
        (
            removed["bot"].as_str(),
            removed["conversation"].as_str(),
            removed["nonce"].as_str()
        ),
        (Some("b2"), Some("c-b2"), Some("n-q2"))
    );
    settle(&mut w.rt, |a| a.state.queue.len() == 1);
    native::window::rest(&mut w.rt);
    assert!(!shows(&mut w.rt, "And then count what is left."));
    assert!(shows(&mut w.rt, "Tell me when it is done."));
}

#[test]
fn the_sidebar_lists_the_open_bots_conversations_and_one_is_opened_by_a_press() {
    let mut w = opened("b1");
    let all = texts(&mut w.rt);
    let at = |words: &str| {
        all.iter()
            .position(|t| t == words)
            .unwrap_or_else(|| panic!("no `{words}`"))
    };
    // The pinned one is first, then the newest.
    assert!(at("Pruning the pear trees") < at("Frost on the apple blossoms"));
    assert!(at("Frost on the apple blossoms") < at("Notes about the orchard"));
    assert!(at("Notes about the orchard") < at("Plum jam, three ways"));
    assert!(
        !all.iter().any(|t| t == "Last year's harvest"),
        "archived ones are not listed"
    );
    assert!(
        all.iter().any(|t| t == "Working…"),
        "a conversation that works says so"
    );
    // A press opens it: the service is asked for that conversation, and its history is shown.
    assert!(w.rt.press_key("talk-c-b1-plums"));
    let asked = w
        .service
        .wait_request(|r| r["type"] == "open_bot" && r["conversation"] == "c-b1-plums");
    assert_eq!(asked["bot"], "b1");
    settle(&mut w.rt, |a| {
        a.state.loaded
            && a.state
                .open
                .as_ref()
                .is_some_and(|o| o.conversation.as_deref() == Some("c-b1-plums"))
    });
    native::window::rest(&mut w.rt);
    assert!(shows(&mut w.rt, "they hold their shape"));
    assert!(
        !shows(&mut w.rt, "Started the plum note"),
        "the other conversation is gone"
    );
}

#[test]
fn today_says_how_many_need_the_person_and_what_the_bots_are_doing() {
    let mut w = world();
    let tile = node_of(&mut w.rt, "today").expect("the row");
    assert_eq!(tile["label"], "Today, 1 needs you");
    assert!(w.rt.press_key("today"));
    native::window::rest(&mut w.rt);
    for words in [
        "Needs you",
        "Working",
        "Done since you last looked",
        "Failed",
        "Bram",
        "Run a command",
        "Packing list",
        "That is everything for the trip.",
        "The model could not be reached.",
    ] {
        assert!(shows(&mut w.rt, words), "Today says `{words}`");
    }
    // The question is answered where it stands, for its own bot and conversation.
    assert!(w.rt.press_key("answer-q-bram-Deny"));
    let sent = w.service.wait_request(|r| r["type"] == "answer");
    assert_eq!(
        (
            sent["bot"].as_str(),
            sent["conversation"].as_str(),
            sent["question"].as_str(),
            sent["choice"].as_str()
        ),
        (Some("b3"), Some("c-b3"), Some("q-bram"), Some("Deny"))
    );
    settle(&mut w.rt, |a| native::today::waiting(a) == 0);
    native::window::rest(&mut w.rt);
    assert!(!shows(&mut w.rt, "1 needs you"));
    // A card opens its conversation: Quill's, which is working.
    assert!(w.rt.press_key("open-c-b2"));
    settle(&mut w.rt, |a| {
        a.screen == native::app::Screen::Chat
            && a.state.open.as_ref().is_some_and(|o| o.bot == "b2")
    });
}

// ---- What can be done with a message, the message box and the conversation ----

/// A request without the number the window gave it: what is left is what was asked.
fn asked(request: &Value) -> Value {
    let mut r = request.clone();
    r.as_object_mut()
        .expect("a request is an object")
        .remove("id");
    r
}

/// The keys of a message's tray that are `prefix` and a message's number, in order.
fn tray_keys(rt: &mut Runtime<App>, prefix: &str) -> Vec<String> {
    keys_with(rt, prefix)
        .into_iter()
        .filter(|k| k[prefix.len()..].parse::<i64>().is_ok())
        .collect()
}

/// The window with `bot` open on a service that has `data`.
fn opened_on(data: Data, bot: &str) -> World {
    let service = Fixture::start(data);
    let bridge = Bridge::start(service.socket().to_path_buf());
    let app = App::new(bridge, Zone::Fixed(0), Some(picture_now()), None);
    let mut rt = runtime(app, (1180.0, 760.0), 1.0, false);
    settle(&mut rt, |a| {
        a.connected() && !a.state.bots.is_empty() && !a.state.projects.is_empty()
    });
    assert!(rt.press_key(&format!("bot-{bot}")));
    let id = bot.to_owned();
    settle(&mut rt, move |a| {
        a.state.loaded && a.state.open.as_ref().is_some_and(|o| o.bot == id)
    });
    rt.finish_rows();
    World { rt, service }
}

/// The index of the first request of `command`.
fn position_of(service: &Fixture, command: &str) -> usize {
    service
        .requests()
        .iter()
        .position(|r| r["type"] == command)
        .unwrap_or_else(|| panic!("no `{command}` request"))
}

fn prompts_of(a: &App) -> Vec<(String, String)> {
    a.state
        .items
        .iter()
        .filter_map(|i| match i {
            native::chat::Item::User(s) => Some((s.nonce.clone(), s.text.clone())),
            _ => None,
        })
        .collect()
}

/// The node of the tree that has `key`.
fn node(rt: &mut Runtime<App>, key: &str) -> Option<Value> {
    fn find(node: &Value, key: &str) -> Option<Value> {
        if node["key"] == key {
            return Some(node.clone());
        }
        node["children"]
            .as_array()?
            .iter()
            .find_map(|c| find(c, key))
    }
    find(&rt.tree(), key)
}

const SECOND_MESSAGE: &str = "Yes, please. Start with the plums and keep it short.";

#[test]
fn retry_on_a_message_goes_back_to_before_it_and_sends_it_again() {
    let mut w = opened("b1");
    let key = tray_keys(&mut w.rt, "retry-")
        .pop()
        .expect("a message has Retry");
    assert!(w.rt.press_key(&key));
    let rewind = w.service.wait_request(|r| r["type"] == "rewind");
    assert_eq!(
        asked(&rewind),
        json!({"type": "rewind", "bot": "b1", "conversation": "c-b1", "entry": "n2", "fork": false})
    );
    settle(&mut w.rt, |a| !a.state.changing());
    let prompt = w.service.wait_request(|r| r["type"] == "prompt");
    assert!(position_of(&w.service, "rewind") < position_of(&w.service, "prompt"));
    assert_eq!(prompt["bot"], "b1");
    assert_eq!(prompt["conversation"], "c-b1");
    assert_eq!(prompt["text"], SECOND_MESSAGE);
    let nonce = prompt["nonce"].as_str().expect("a nonce").to_owned();
    assert_ne!(nonce, "n2", "it is a new message");
    // The conversation is read again: the message is once in it, and the stopped turn is gone.
    settle(&mut w.rt, move |a| {
        prompts_of(a)
            .iter()
            .any(|(n, t)| *n == nonce && t == SECOND_MESSAGE)
    });
    native::window::rest(&mut w.rt);
    assert_eq!(
        prompts_of(w.rt.state())
            .iter()
            .filter(|(_, t)| t == SECOND_MESSAGE)
            .count(),
        1
    );
    assert!(!shows(&mut w.rt, "Stopped."));
}

#[test]
fn retry_under_a_turn_that_stopped_or_failed_sends_the_newest_message_again() {
    let mut w = opened("b1");
    assert!(shows(&mut w.rt, "Stopped."));
    assert!(w.rt.press_key("retry-turn"));
    let rewind = w.service.wait_request(|r| r["type"] == "rewind");
    assert_eq!(rewind["entry"], "n2");
    assert_eq!(rewind["fork"], false);
    settle(&mut w.rt, |a| !a.state.changing());
    let prompt = w.service.wait_request(|r| r["type"] == "prompt");
    assert_eq!(prompt["text"], SECOND_MESSAGE);
    // A turn that failed has it too, with the reason.
    let mut w = opened("b5");
    assert!(shows(
        &mut w.rt,
        "The reply failed: The model could not be reached."
    ));
    assert!(w.rt.press_key("retry-turn"));
    let rewind = w.service.wait_request(|r| r["type"] == "rewind");
    assert_eq!(
        (rewind["bot"].as_str(), rewind["entry"].as_str()),
        (Some("b5"), Some("n-w1"))
    );
    settle(&mut w.rt, |a| !a.state.changing());
    let prompt = w.service.wait_request(|r| r["type"] == "prompt");
    assert_eq!(prompt["text"], "Pack the list for the trip.");
}

#[test]
fn continue_after_a_turn_at_its_limit_sends_continue() {
    let mut w = opened("b6");
    assert!(shows(
        &mut w.rt,
        "The turn stopped: it reached its step limit."
    ));
    assert!(w.rt.press_key("continue-turn"));
    let prompt = w.service.wait_request(|r| r["type"] == "prompt");
    assert_eq!(
        (
            prompt["bot"].as_str(),
            prompt["conversation"].as_str(),
            prompt["text"].as_str()
        ),
        (Some("b6"), Some("c-b6"), Some("Continue."))
    );
    assert!(prompt["nonce"].as_str().is_some_and(|n| !n.is_empty()));
    assert!(
        requests_of(&w.service, "rewind").is_empty(),
        "nothing is taken back"
    );
}

#[test]
fn edit_puts_the_message_in_the_box_and_sending_replaces_it() {
    let mut w = opened("b1");
    let key = tray_keys(&mut w.rt, "edit-")
        .pop()
        .expect("a message has Edit");
    assert!(w.rt.press_key(&key));
    assert_eq!(w.rt.state().text, SECOND_MESSAGE);
    assert_eq!(w.rt.state().editing.as_deref(), Some("n2"));
    assert!(shows(
        &mut w.rt,
        "Editing a message: sending replaces it and what followed."
    ));
    assert!(w.rt.type_text(" Thanks."));
    let written = w.rt.state().text.clone();
    assert!(written.contains("Thanks."));
    assert!(w.rt.key_down(&KeyEvent::new("Enter")));
    let rewind = w.service.wait_request(|r| r["type"] == "rewind");
    assert_eq!(
        asked(&rewind),
        json!({"type": "rewind", "bot": "b1", "conversation": "c-b1", "entry": "n2", "fork": false})
    );
    settle(&mut w.rt, |a| !a.state.changing());
    let prompt = w.service.wait_request(|r| r["type"] == "prompt");
    assert_eq!(prompt["text"], written.trim());
    // The words stay in the box until the service has them; then it is empty and not editing.
    settle(&mut w.rt, |a| a.text.is_empty() && a.editing.is_none());
    native::window::rest(&mut w.rt);
    assert!(!shows(&mut w.rt, "Editing a message"));
    assert!(
        prompts_of(w.rt.state())
            .iter()
            .any(|(_, t)| *t == written.trim())
    );
    assert!(!prompts_of(w.rt.state()).iter().any(|(n, _)| n == "n2"));
}

#[test]
fn cancel_leaves_an_edit_with_an_empty_box() {
    let mut w = opened("b1");
    let key = tray_keys(&mut w.rt, "edit-").pop().expect("Edit");
    assert!(w.rt.press_key(&key));
    assert!(w.rt.press_key("editing-cancel"));
    assert_eq!(w.rt.state().editing, None);
    assert_eq!(w.rt.state().text, "");
    assert!(requests_of(&w.service, "rewind").is_empty());
}

#[test]
fn fork_makes_a_conversation_from_before_the_message_and_opens_it_with_the_words_in_the_box() {
    let mut w = opened("b1");
    let key = tray_keys(&mut w.rt, "fork-")
        .pop()
        .expect("a message has Fork");
    assert!(w.rt.press_key(&key));
    let rewind = w.service.wait_request(|r| r["type"] == "rewind");
    assert_eq!(
        asked(&rewind),
        json!({"type": "rewind", "bot": "b1", "conversation": "c-b1", "entry": "n2", "fork": true})
    );
    settle(&mut w.rt, |a| {
        a.state.loaded
            && a.state
                .open
                .as_ref()
                .is_some_and(|o| o.conversation.as_deref() == Some("c-b1-fork"))
            && a.text == SECOND_MESSAGE
    });
    native::window::rest(&mut w.rt);
    let opened = w
        .service
        .wait_request(|r| r["type"] == "open_bot" && r["conversation"] == "c-b1-fork");
    assert_eq!(opened["bot"], "b1");
    // The earlier messages are read there; the one forked from is not.
    assert!(prompts_of(w.rt.state()).iter().any(|(n, _)| n == "n1"));
    assert!(!prompts_of(w.rt.state()).iter().any(|(n, _)| n == "n2"));
    assert_eq!(w.rt.state().editing, None);
}

#[test]
fn the_actions_that_go_back_are_not_offered_while_the_bot_works() {
    let mut w = opened("b2");
    for prefix in ["retry-", "edit-", "fork-", "read-"] {
        for key in tray_keys(&mut w.rt, prefix) {
            assert!(
                node(&mut w.rt, &key).is_some_and(|n| n["disabled"] == true),
                "{key} is disabled while the bot works"
            );
            w.rt.press_key(&key);
        }
    }
    assert!(requests_of(&w.service, "rewind").is_empty());
    assert_eq!(w.rt.state().editing, None);
}

#[test]
fn the_window_says_what_a_message_says_when_it_is_copied() {
    let mut w = opened("b1");
    assert!(w.rt.scroll_by(LOG, 0.0, -10000.0));
    native::window::rest(&mut w.rt);
    let key = tray_keys(&mut w.rt, "copy-")
        .first()
        .cloned()
        .expect("Copy");
    assert!(w.rt.press_key(&key));
    assert!(
        w.rt.clipboard()
            .is_some_and(|c| c.contains("Can you tidy up the notes")),
        "the message is copied"
    );
}

// ---- Read aloud ----

use native::system::Voice;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

#[derive(Default)]
struct Spoken {
    said: Vec<String>,
    stopped: usize,
    done: Option<Box<dyn FnOnce() + Send>>,
}

/// A voice that says nothing and writes down what it was asked to say.
struct Writes(Rc<RefCell<Spoken>>);

impl Voice for Writes {
    fn speak(&self, text: &str, done: Box<dyn FnOnce() + Send>) -> Result<(), String> {
        let mut spoken = self.0.borrow_mut();
        spoken.said.push(text.to_owned());
        spoken.done = Some(done);
        Ok(())
    }

    fn stop(&self) {
        self.0.borrow_mut().stopped += 1;
    }
}

#[test]
fn read_aloud_speaks_the_reply_without_its_marks_and_stop_reading_stops_it() {
    let mut w = opened("b1");
    let spoken = Rc::new(RefCell::new(Spoken::default()));
    let voice = Writes(Rc::clone(&spoken));
    w.rt.update(|app, _| app.set_voice(Box::new(voice)));
    let key = tray_keys(&mut w.rt, "read-")
        .pop()
        .expect("a reply has Read aloud");
    let id: i64 = key["read-".len()..].parse().expect("a number");
    assert_eq!(node(&mut w.rt, &key).expect("there")["label"], "Read aloud");
    assert!(w.rt.press_key(&key));
    assert_eq!(
        spoken.borrow().said,
        ["Started the plum note; it needs a few more facts, so I stopped here."]
    );
    assert_eq!(w.rt.state().reading, Some(id));
    native::window::rest(&mut w.rt);
    assert_eq!(
        node(&mut w.rt, &key).expect("there")["label"],
        "Stop reading"
    );
    // A press on it stops the voice.
    assert!(w.rt.press_key(&key));
    assert_eq!(spoken.borrow().stopped, 1);
    assert_eq!(w.rt.state().reading, None);
    // The voice that ends by itself is the end of reading.
    assert!(w.rt.press_key(&key));
    assert_eq!(w.rt.state().reading, Some(id));
    let done = spoken
        .borrow_mut()
        .done
        .take()
        .expect("the voice was given a callback");
    done();
    settle(&mut w.rt, |a| a.reading.is_none());
}

#[test]
fn what_is_read_aloud_has_no_code_or_link_addresses() {
    let words = native::system::readable(
        "Some **bold** words and a [link](https://example.test/x).\n\n```rust\nlet x = 1;\n```\n\n- one\n- two",
    );
    assert!(words.contains("bold"));
    assert!(words.contains("link"));
    assert!(!words.contains("example.test"));
    assert!(!words.contains("let x"));
    assert!(!words.contains('*'));
}

// ---- The model ----

#[test]
fn the_model_chip_lists_the_models_and_a_pick_sets_the_bots_model() {
    let mut w = opened("b1");
    assert!(w.rt.press_key("model-chip"));
    w.service.wait_request(|r| r["type"] == "list_models");
    settle(&mut w.rt, |a| a.state.models.len() == 3);
    native::window::rest(&mut w.rt);
    for words in [
        "App default",
        "model-one",
        "model-two",
        "model-three",
        "Thinking",
    ] {
        assert!(shows(&mut w.rt, words), "the list says `{words}`");
    }
    // A model with an effort on it is set together; the list closes.
    assert!(w.rt.press_key("model-model-two"));
    let set = w.service.wait_request(|r| r["type"] == "set_model");
    assert_eq!(
        asked(&set),
        json!({"type": "set_model", "bot": "b1", "model": "model-two"})
    );
    assert_eq!(w.rt.state().popover, None);
    settle(&mut w.rt, |a| {
        a.bot()
            .is_some_and(|b| b.model.as_deref() == Some("model-two"))
    });
    native::window::rest(&mut w.rt);
    assert!(shows(&mut w.rt, "model-two"), "the chip says the model");
    // The effort goes with the model.
    assert!(w.rt.press_key("model-chip"));
    assert_eq!(chosen(&mut w.rt, "effort"), "default");
    assert!(w.rt.press_key("effort"));
    assert_eq!(
        options_of(&mut w.rt, "effort"),
        ["default", "minimal", "low", "medium", "high"],
        "the options of the thinking effort, the default first"
    );
    let at = options_of(&mut w.rt, "effort")
        .iter()
        .position(|o| o == "high")
        .expect("high");
    assert!(w.rt.press_key(&format!("effort:list:{at}")));
    let set = w
        .service
        .wait_request(|r| r["type"] == "set_model" && r["effort"].is_string());
    assert_eq!(
        asked(&set),
        json!({"type": "set_model", "bot": "b1", "model": "model-two", "effort": "high"})
    );
    settle(&mut w.rt, |a| {
        a.bot().is_some_and(|b| b.effort.as_deref() == Some("high"))
    });
    // Another model keeps the effort, and the app's default has none.
    native::window::rest(&mut w.rt);
    assert!(w.rt.press_key("model-model-three"));
    settle(&mut w.rt, |a| {
        a.bot()
            .is_some_and(|b| b.model.as_deref() == Some("model-three"))
    });
    let sets = requests_of(&w.service, "set_model");
    assert_eq!(
        asked(sets.last().expect("a request")),
        json!({"type": "set_model", "bot": "b1", "model": "model-three", "effort": "high"})
    );
    assert!(w.rt.press_key("model-chip"));
    assert!(w.rt.press_key("model-default"));
    let sets = {
        let service = &w.service;
        service.wait_request(|r| r["type"] == "set_model" && r["model"] == "");
        requests_of(service, "set_model")
    };
    assert_eq!(
        asked(sets.last().expect("a request")),
        json!({"type": "set_model", "bot": "b1", "model": ""})
    );
}

#[test]
fn the_thinking_effort_waits_for_a_model_and_a_name_can_be_searched_for() {
    let mut data = Data::sample();
    data.bots[0].as_object_mut().expect("a bot").remove("model");
    let mut w = opened_on(data, "b1");
    assert!(w.rt.press_key("model-chip"));
    settle(&mut w.rt, |a| a.state.models.len() == 3);
    native::window::rest(&mut w.rt);
    assert!(node(&mut w.rt, "effort").is_some_and(|n| n["disabled"] == true));
    assert!(
        !w.rt.press_key("effort"),
        "a disabled select takes no press"
    );
    assert!(options_of(&mut w.rt, "effort").is_empty());
    // A search keeps the models that have what is typed; Enter takes the first.
    assert_eq!(
        w.rt.focused().map(|k| k.as_str().to_owned()).as_deref(),
        Some("model-search")
    );
    assert!(w.rt.type_text("THREE"));
    native::window::rest(&mut w.rt);
    assert!(node(&mut w.rt, "model-model-three").is_some());
    assert!(node(&mut w.rt, "model-model-one").is_none());
    assert!(w.rt.key_down(&KeyEvent::new("Enter")));
    let set = w.service.wait_request(|r| r["type"] == "set_model");
    assert_eq!(
        asked(&set),
        json!({"type": "set_model", "bot": "b1", "model": "model-three"})
    );
    assert_eq!(
        requests_of(&w.service, "set_model").len(),
        1,
        "the effort was not sent"
    );
}

#[test]
fn escape_and_a_press_outside_close_a_list() {
    let mut w = opened("b1");
    assert!(w.rt.press_key("model-chip"));
    assert_eq!(w.rt.state().popover, Some(native::app::Popover::Model));
    assert!(w.rt.key_down(&KeyEvent::new("Escape")));
    assert_eq!(w.rt.state().popover, None);
    assert!(
        requests_of(&w.service, "abort").is_empty(),
        "Escape did not stop a bot"
    );
    assert!(w.rt.press_key("conversation-chip"));
    assert_eq!(
        w.rt.state().popover,
        Some(native::app::Popover::Conversations)
    );
    native::window::rest(&mut w.rt);
    // A real press outside the list closes it and goes no further (the list is under the header,
    // so the press is on the conversation: no row of it opens).
    w.rt.press_at(700.0, 300.0);
    assert_eq!(w.rt.state().popover, None);
    native::window::rest(&mut w.rt);
    assert!(!has_key(&mut w.rt, "conversations-popover"));
    // One chip's press closes it again.
    assert!(w.rt.press_key("model-chip"));
    w.rt.update(|app, _| app.toggle(native::app::Popover::Model));
    assert_eq!(w.rt.state().popover, None);
}

// ---- The conversation chip ----

#[test]
fn the_conversation_chip_lists_the_conversations_and_a_press_opens_one() {
    let mut w = opened("b1");
    assert!(shows(&mut w.rt, "Notes about the orchard"));
    assert!(w.rt.press_key("conversation-chip"));
    native::window::rest(&mut w.rt);
    for words in [
        "Plum jam, three ways",
        "Pruning the pear trees",
        "New conversation",
        "Export chat",
        "Compact this conversation",
        "Show archived",
    ] {
        assert!(shows(&mut w.rt, words), "the list says `{words}`");
    }
    // The archived one is not listed until asked for.
    assert!(node(&mut w.rt, "talk-c-b1-old").is_none());
    assert!(w.rt.press_key("show-archived"));
    native::window::rest(&mut w.rt);
    assert!(node(&mut w.rt, "talk-c-b1-old").is_some());
    assert!(w.rt.press_key("talk-pick-c-b1-plums"));
    let opened = w
        .service
        .wait_request(|r| r["type"] == "open_bot" && r["conversation"] == "c-b1-plums");
    assert_eq!(opened["bot"], "b1");
    settle(&mut w.rt, |a| {
        a.state.loaded
            && a.state
                .open
                .as_ref()
                .is_some_and(|o| o.conversation.as_deref() == Some("c-b1-plums"))
    });
    native::window::rest(&mut w.rt);
    assert_eq!(w.rt.state().popover, None, "the list closes");
    assert!(shows(&mut w.rt, "Which plums make the best jam?"));
}

#[test]
fn pin_archive_and_rename_send_what_changed_and_the_list_follows() {
    let mut w = opened("b1");
    assert!(w.rt.press_key("conversation-chip"));
    assert!(w.rt.press_key("talk-more-c-b1-plums"));
    native::window::rest(&mut w.rt);
    assert!(w.rt.press_key("talk-pin-c-b1-plums"));
    let set = w.service.wait_request(|r| r["type"] == "set_conversation");
    assert_eq!(
        asked(&set),
        json!({"type": "set_conversation", "bot": "b1", "conversation": "c-b1-plums", "pinned": true})
    );
    settle(&mut w.rt, |a| {
        a.state
            .conversations
            .iter()
            .any(|c| c.id == "c-b1-plums" && c.pinned)
    });
    // The actions are put away after one; the next is for the same list.
    assert_eq!(w.rt.state().acting, None);
    native::window::rest(&mut w.rt);
    assert!(w.rt.press_key("talk-more-c-b1-plums"));
    native::window::rest(&mut w.rt);
    assert!(w.rt.press_key("talk-archive-c-b1-plums"));
    let set = w
        .service
        .wait_request(|r| r["type"] == "set_conversation" && r["archived"] == true);
    assert_eq!(
        asked(&set),
        json!({"type": "set_conversation", "bot": "b1", "conversation": "c-b1-plums", "archived": true})
    );
    settle(&mut w.rt, |a| {
        a.state
            .conversations
            .iter()
            .any(|c| c.id == "c-b1-plums" && c.archived)
    });
    native::window::rest(&mut w.rt);
    assert!(
        node(&mut w.rt, "talk-c-b1-plums").is_none(),
        "an archived one leaves the list"
    );
    // Rename: a form with the field in it.
    assert!(w.rt.press_key("talk-more-c-b1-frost"));
    native::window::rest(&mut w.rt);
    assert!(w.rt.press_key("talk-rename-c-b1-frost"));
    native::window::rest(&mut w.rt);
    assert_eq!(
        w.rt.focused().map(|k| k.as_str().to_owned()).as_deref(),
        Some("rename")
    );
    assert!(w.rt.type_text("Late frost"));
    assert!(w.rt.key_down(&KeyEvent::new("Enter")));
    let set = w
        .service
        .wait_request(|r| r["type"] == "set_conversation" && r["name"].is_string());
    assert_eq!(
        asked(&set),
        json!({"type": "set_conversation", "bot": "b1", "conversation": "c-b1-frost", "name": "Late frost"})
    );
    settle(&mut w.rt, |a| {
        a.state
            .conversations
            .iter()
            .any(|c| c.id == "c-b1-frost" && c.name == "Late frost")
    });
    assert_eq!(w.rt.state().renaming, None);
}

#[test]
fn export_compact_and_new_conversation_send_their_commands() {
    let mut w = opened("b1");
    assert!(w.rt.press_key("conversation-chip"));
    native::window::rest(&mut w.rt);
    assert!(w.rt.press_key("foot-export"));
    native::window::rest(&mut w.rt);
    assert!(w.rt.press_key("export-confirm"));
    let export = w.service.wait_request(|r| r["type"] == "export_chat");
    assert_eq!(
        asked(&export),
        json!({
            "type": "export_chat",
            "bot": "b1",
            "conversation": "c-b1",
            "format": "markdown",
            "includeTools": true,
            "includeThinking": false
        })
    );
    settle(&mut w.rt, |a| a.state.saved.is_some());
    native::window::rest(&mut w.rt);
    assert!(shows(&mut w.rt, "Saved to"));
    assert!(shows(&mut w.rt, "/exports/c-b1.md"));
    assert!(w.rt.press_key("conversation-chip"));
    native::window::rest(&mut w.rt);
    assert!(w.rt.press_key("foot-compact"));
    let compact = w.service.wait_request(|r| r["type"] == "compact");
    assert_eq!(
        asked(&compact),
        json!({"type": "compact", "bot": "b1", "conversation": "c-b1"})
    );
    settle(&mut w.rt, |a| a.state.compacted);
    native::window::rest(&mut w.rt);
    assert!(shows(
        &mut w.rt,
        "Done: the bot keeps the last four messages"
    ));
    assert!(w.rt.press_key("conversation-chip"));
    native::window::rest(&mut w.rt);
    assert!(w.rt.press_key("foot-new"));
    let made = w.service.wait_request(|r| r["type"] == "new_conversation");
    assert_eq!(made["bot"], "b1");
}

#[test]
fn compact_is_not_offered_while_the_bot_works() {
    let mut w = opened("b2");
    assert!(w.rt.press_key("conversation-chip"));
    native::window::rest(&mut w.rt);
    assert!(node(&mut w.rt, "foot-compact").is_some_and(|n| n["disabled"] == true));
    w.rt.press_key("foot-compact");
    assert!(requests_of(&w.service, "compact").is_empty());
}

// ---- Files ----

/// Files made for a test: the folder is removed when this is, which is after what reads them.
struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!("native-files-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a folder for the files");
        Scratch(dir)
    }

    fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, bytes).expect("a file");
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The button asks for the panel that picks files, and the person chooses `paths` in it.
fn attach_from(w: &mut World, paths: Vec<PathBuf>) {
    assert!(w.rt.press_key("attach"));
    assert!(w.rt.press_key("add-menu:0"));
    let panels = w.rt.pending_panels();
    assert_eq!(panels.len(), 1, "one panel is asked for");
    assert_eq!(panels[0].tag, native::app::ATTACH_PANEL);
    let weft::PanelOptions::Open(options) = &panels[0].options else {
        panic!("files are picked in an open panel");
    };
    assert!(options.multiple, "more than one file");
    assert!(!options.directories, "files, not folders");
    assert!(options.extensions.is_empty(), "any file");
    assert!(w.rt.answer_panel(paths));
}

fn attaches(service: &Fixture) -> Vec<Value> {
    requests_of(service, "attach").iter().map(asked).collect()
}

#[test]
fn an_attached_file_goes_up_in_parts_and_its_path_goes_with_the_message() {
    let scratch = Scratch::new("parts");
    // Bigger than a part, so that it goes in two.
    let bytes: Vec<u8> = (0..native::attach::PART + 100)
        .map(|i| (i % 251) as u8)
        .collect();
    let path = scratch.file("notes.txt", &bytes);
    let mut w = opened("b1");
    attach_from(&mut w, vec![path]);
    settle(&mut w.rt, |a| {
        a.state.files.len() == 1 && a.state.files[0].path.is_some()
    });
    let parts = attaches(&w.service);
    assert_eq!(parts.len(), 2);
    assert_eq!(parts[0]["bot"], "b1");
    assert_eq!(parts[0]["name"], "notes.txt");
    assert_eq!(parts[0]["last"], false);
    assert_eq!(
        parts[0]["data"].as_str(),
        Some(native::attach::base64(&bytes[..native::attach::PART]).as_str())
    );
    assert!(parts[0].get("upload").is_none());
    assert_eq!(parts[1]["last"], true);
    assert!(parts[1]["upload"].as_str().is_some_and(|u| !u.is_empty()));
    assert!(parts[1].get("name").is_none());
    assert_eq!(
        parts[1]["data"].as_str(),
        Some(native::attach::base64(&bytes[native::attach::PART..]).as_str())
    );
    native::window::rest(&mut w.rt);
    assert!(shows(&mut w.rt, "notes.txt"));
    // The path the service gave goes under the words; the list is empty again.
    assert!(w.rt.focus(native::app::COMPOSER));
    assert!(w.rt.type_text("Please read this."));
    assert!(w.rt.key_down(&KeyEvent::new("Enter")));
    let prompt = w.service.wait_request(|r| r["type"] == "prompt");
    assert_eq!(
        prompt["text"],
        "Please read this.\n\nAttached:\n- /attachments/notes.txt"
    );
    assert!(w.rt.state().state.files.is_empty());
}

#[test]
fn files_pasted_into_the_box_are_attached_and_one_can_be_taken_out() {
    let scratch = Scratch::new("paste");
    let one = scratch.file("one.txt", b"first");
    let two = scratch.file("two.txt", b"second");
    let mut w = opened("b1");
    w.rt.set_clipboard_item(weft::ClipboardItem {
        files: vec![one, two],
        ..weft::ClipboardItem::default()
    });
    assert!(w.rt.focus(native::app::COMPOSER));
    assert!(w.rt.key_down(&KeyEvent::new("v").cmd()));
    settle(&mut w.rt, |a| {
        a.state.files.len() == 2 && a.state.files.iter().all(|f| f.path.is_some())
    });
    let names: Vec<String> = attaches(&w.service)
        .iter()
        .filter_map(|r| r["name"].as_str().map(str::to_owned))
        .collect();
    assert_eq!(names, ["one.txt", "two.txt"], "one at a time, in order");
    native::window::rest(&mut w.rt);
    let id = w.rt.state().state.files[0].id;
    assert!(w.rt.press_key(&format!("file-remove-{id}")));
    assert_eq!(w.rt.state().state.files.len(), 1);
    assert_eq!(w.rt.state().message(), "Attached:\n- /attachments/two.txt");
}

#[test]
fn a_file_that_is_too_big_or_not_a_file_says_so_and_sends_nothing() {
    let scratch = Scratch::new("big");
    let big = scratch.0.join("big.bin");
    let handle = std::fs::File::create(&big).expect("a file");
    handle
        .set_len(native::attach::MAX + 1)
        .expect("a sparse file");
    let mut w = opened("b1");
    attach_from(&mut w, vec![big, scratch.0.clone()]);
    settle(&mut w.rt, |a| a.state.files.len() == 2);
    native::window::rest(&mut w.rt);
    assert!(shows(&mut w.rt, "a file may be at most 25 MiB"));
    assert!(shows(&mut w.rt, "this is not a file"));
    assert!(attaches(&w.service).is_empty());
    // Nothing that failed goes with a message.
    assert_eq!(w.rt.state().message(), "");
}

#[test]
fn a_recording_for_notes_may_be_large_and_brings_the_request_with_it() {
    let scratch = Scratch::new("notes");
    let long = scratch.0.join("Weekly.M4A");
    let handle = std::fs::File::create(&long).expect("a file");
    handle
        .set_len(native::attach::MAX + 1)
        .expect("a sparse file");
    let endless = scratch.0.join("endless.mp3");
    let handle = std::fs::File::create(&endless).expect("a file");
    handle
        .set_len(proto::recording::MAX_BYTES + 1)
        .expect("a sparse file");
    let choice = |path: &PathBuf| weft::FileChoice {
        tag: native::app::RECORDING_PANEL.to_owned(),
        kind: weft::PanelKind::Open,
        paths: vec![path.clone()],
    };
    let mut w = opened("b1");
    w.rt.update(|app, _| app.file_chosen(&choice(&long)));
    settle(&mut w.rt, |a| {
        a.state.files.iter().any(|f| f.path.is_some())
    });
    assert_eq!(w.rt.state().text, native::app::NOTES_REQUEST);
    // What the person wrote is kept.
    w.rt.update(|app, _| app.type_composer("Only the decisions"));
    w.rt.update(|app, _| app.file_chosen(&choice(&endless)));
    settle(&mut w.rt, |a| a.state.files.len() == 2);
    native::window::rest(&mut w.rt);
    assert_eq!(w.rt.state().text, "Only the decisions");
    assert!(shows(&mut w.rt, "a file may be at most 200 MiB"));
}

#[test]
fn a_message_waits_while_a_file_goes_up() {
    let scratch = Scratch::new("wait");
    let path = scratch.file("a.txt", b"x");
    let mut w = opened("b1");
    w.rt.update(|app, _| {
        let id = app.state.add_file("a.txt");
        assert_eq!(id, 1);
        app.text = "words".to_owned();
        assert!(!app.submit(false), "a file is not up yet");
    });
    assert!(requests_of(&w.service, "prompt").is_empty());
    drop(path);
}

// ---- A secret ----

/// A word that is no one's secret, made when the test runs.
fn made_up_secret() -> String {
    [
        "not",
        "a",
        "real",
        "secret",
        &std::process::id().to_string(),
    ]
    .join("-")
}

#[test]
fn a_secret_is_typed_hidden_and_goes_in_answer_secret_and_nowhere_else() {
    let mut w = opened_on(Data::with_secret(), "b3");
    let secret = made_up_secret();
    for words in [
        "Type the password for the shop",
        "shop.example",
        "shop-password",
        "Save",
        "Deny",
    ] {
        assert!(shows(&mut w.rt, words), "the card says `{words}`");
    }
    assert!(!shows(
        &mut w.rt,
        "Typing it is not built in this window yet."
    ));
    // Nothing to save yet: Save is disabled and a press sends nothing.
    assert!(node(&mut w.rt, "secret-save-q-secret").is_some_and(|n| n["disabled"] == true));
    w.rt.press_key("secret-save-q-secret");
    assert!(requests_of(&w.service, "answer_secret").is_empty());
    assert!(w.rt.focus("secret-q-secret"));
    assert!(w.rt.type_text(&secret));
    // The field is a password field: its text is in no tree, and it is as long as what was typed.
    native::window::rest(&mut w.rt);
    let field = node(&mut w.rt, "secret-q-secret").expect("the field");
    assert_eq!(field["masked"], true);
    assert_eq!(field["length"], secret.chars().count());
    let tree = w.rt.tree().to_string();
    assert!(!tree.contains(&secret), "the secret is not in the tree");
    // A button shows it, and hides it again.
    assert!(w.rt.press_key("secret-show-q-secret"));
    native::window::rest(&mut w.rt);
    assert!(node(&mut w.rt, "secret-q-secret").expect("the field")["masked"] != true);
    assert!(w.rt.press_key("secret-show-q-secret"));
    native::window::rest(&mut w.rt);
    assert_eq!(
        node(&mut w.rt, "secret-q-secret").expect("the field")["masked"],
        true
    );
    assert!(w.rt.press_key("secret-save-q-secret"));
    let sent = w.service.wait_request(|r| r["type"] == "answer_secret");
    assert_eq!(
        asked(&sent),
        json!({"type": "answer_secret", "bot": "b3", "conversation": "c-b3",
            "question": "q-secret", "value": secret})
    );
    assert!(
        requests_of(&w.service, "answer").is_empty(),
        "it is not an answer with a choice"
    );
    // The window does not keep it, and the card goes when the service closes the question.
    assert_eq!(w.rt.state().typed("q-secret"), "");
    settle(&mut w.rt, |a| {
        a.state.questions.iter().all(|q| q.question != "q-secret")
    });
    native::window::rest(&mut w.rt);
    assert!(w.rt.rect_of("question-q-secret").is_none());
    assert!(!w.rt.tree().to_string().contains(&secret));
}

#[test]
fn enter_in_the_secret_field_saves_and_deny_refuses_it() {
    let mut w = opened_on(Data::with_secret(), "b3");
    let secret = made_up_secret();
    assert!(w.rt.focus("secret-q-secret"));
    assert!(w.rt.type_text(&secret));
    assert!(w.rt.key_down(&KeyEvent::new("Enter")));
    let sent = w.service.wait_request(|r| r["type"] == "answer_secret");
    assert_eq!(sent["value"], secret.as_str());
    let mut w = opened_on(Data::with_secret(), "b3");
    assert!(w.rt.press_key("answer-q-secret-Deny"));
    let sent = w.service.wait_request(|r| r["type"] == "answer");
    assert_eq!(
        asked(&sent),
        json!({"type": "answer", "bot": "b3", "conversation": "c-b3",
            "question": "q-secret", "choice": "Deny"})
    );
    assert!(requests_of(&w.service, "answer_secret").is_empty());
}

// ---- The cards and the queue wrap ----

/// The window as narrow as a small one, with `bot` opened.
fn narrow(bot: &str) -> World {
    let mut w = world();
    w.rt.resize((520.0, 760.0), 1.0);
    // Too narrow for the sidebar: it is the drawer behind the header's button.
    assert!(w.rt.press_key("nav-toggle"));
    assert!(w.rt.press_key(&format!("bot-{bot}")));
    let id = bot.to_owned();
    settle(&mut w.rt, move |a| {
        a.state.loaded && a.state.open.as_ref().is_some_and(|o| o.bot == id)
    });
    native::window::rest(&mut w.rt);
    w
}

#[test]
fn the_buttons_of_a_card_and_the_pills_of_the_queue_wrap_in_a_narrow_window() {
    let mut w = narrow("b3");
    let card = w.rt.rect_of("question-q-bram").expect("the card");
    let keys = [
        "answer-q-bram-Approve",
        "answer-q-bram-Conversation",
        "answer-q-bram-Always",
        "answer-q-bram-Deny",
    ];
    let rects: Vec<Rect> = keys
        .iter()
        .map(|k| w.rt.rect_of(k).expect("a button"))
        .collect();
    for r in &rects {
        assert!(
            r.x >= card.x - 0.5 && r.x + r.w <= card.x + card.w + 0.5,
            "a button is inside the card: {r:?} in {card:?}"
        );
    }
    let mut lines: Vec<i32> = rects.iter().map(|r| r.y as i32).collect();
    lines.dedup();
    assert!(
        lines.len() > 1,
        "the buttons are on more than one line: {rects:?}"
    );
    let mut w = narrow("b2");
    let queue = w.rt.rect_of("queue").expect("the queue");
    for key in ["queued-n-q2", "queued-n-q3"] {
        let pill = w.rt.rect_of(key).expect("a pill");
        assert!(
            pill.x + pill.w <= queue.x + queue.w + 0.5,
            "{key} is inside the queue"
        );
    }
}

// ---- Files dropped on the chat, the chords of the window and links ----

#[test]
fn files_held_over_the_chat_light_the_box_and_the_ones_let_go_are_attached() {
    let scratch = Scratch::new("drop");
    let one = scratch.file("one.txt", b"first");
    let mut w = opened("b1");
    let at = by_key(&mut w.rt, native::app::BOX);
    let over_the_box = (at.x + at.w / 2.0, at.y + at.h / 2.0);
    // The sidebar is not the chat: nothing there takes files.
    let over_the_sidebar = (10.0, 300.0);
    let before = placeholder(&mut w.rt);
    assert_ne!(before, "Drop the files here to attach them");
    w.rt.drop_over(std::slice::from_ref(&one), over_the_box.0, over_the_box.1);
    native::window::rest(&mut w.rt);
    assert!(w.rt.state().dropping);
    assert_eq!(placeholder(&mut w.rt), "Drop the files here to attach them");
    w.rt.drop_over(
        std::slice::from_ref(&one),
        over_the_sidebar.0,
        over_the_sidebar.1,
    );
    native::window::rest(&mut w.rt);
    assert!(!w.rt.state().dropping, "they left the chat");
    assert_eq!(placeholder(&mut w.rt), before);
    w.rt.drop_over(std::slice::from_ref(&one), over_the_box.0, over_the_box.1);
    w.rt.drop_leave();
    native::window::rest(&mut w.rt);
    assert!(!w.rt.state().dropping, "the drag was cancelled");
    assert!(
        !w.rt
            .drop_files(vec![one.clone()], over_the_sidebar.0, over_the_sidebar.1)
    );
    assert!(w.rt.state().state.files.is_empty());
    // Let go over the chat: the file goes up, and the box is itself again.
    w.rt.drop_over(std::slice::from_ref(&one), over_the_box.0, over_the_box.1);
    assert!(w.rt.drop_files(vec![one], over_the_box.0, over_the_box.1));
    assert!(!w.rt.state().dropping, "the drag is over");
    settle(&mut w.rt, |a| {
        a.state.files.len() == 1 && a.state.files[0].path.is_some()
    });
    native::window::rest(&mut w.rt);
    assert_eq!(placeholder(&mut w.rt), before);
    let names: Vec<String> = attaches(&w.service)
        .iter()
        .filter_map(|r| r["name"].as_str().map(str::to_owned))
        .collect();
    assert_eq!(names, ["one.txt"]);
    assert_eq!(w.rt.state().message(), "Attached:\n- /attachments/one.txt");
}

#[test]
fn a_cancelled_panel_attaches_nothing() {
    let mut w = opened("b1");
    assert!(w.rt.press_key("attach"));
    assert!(w.rt.press_key("add-menu:0"));
    assert!(w.rt.answer_panel(Vec::new()));
    native::window::rest(&mut w.rt);
    assert!(w.rt.state().state.files.is_empty());
    assert!(w.rt.pending_panels().is_empty());
    assert!(attaches(&w.service).is_empty());
}

/// The bot open now.
fn open_bot(w: &mut World) -> Option<String> {
    w.rt.state().state.open.as_ref().map(|o| o.bot.clone())
}

#[test]
fn the_chords_of_the_window_are_the_tables_and_each_needs_exactly_its_keys() {
    let mut w = opened("b1");
    assert!(w.rt.focus(COMPOSER));
    // With the message box focused, a chord still goes to the window.
    assert!(w.rt.key_down(&KeyEvent::new("]").cmd()));
    assert_eq!(open_bot(&mut w).as_deref(), Some("b2"));
    assert_eq!(
        w.rt.focused().map(|k| k.to_string()).as_deref(),
        Some(COMPOSER),
        "the box of the bot opened has the focus"
    );
    settle(&mut w.rt, |a| a.state.loaded);
    // Another modifier, or none, is another chord (⇧⌘] types `}`, ⇧⌘2 types `@`).
    for ev in [
        KeyEvent::new("}").cmd().shift(),
        KeyEvent::new("]").cmd().alt(),
        KeyEvent::new("]").ctrl(),
        KeyEvent::new("@").cmd().shift(),
        KeyEvent::new("0").cmd(),
        KeyEvent::new("Tab").ctrl().cmd(),
    ] {
        w.rt.key_down(&ev);
        assert_eq!(open_bot(&mut w).as_deref(), Some("b2"), "{ev:?}");
    }
    // ⌘1 to ⌘9 go to the place in the sidebar's order, ⌘, to Settings, from any screen.
    assert!(w.rt.key_down(&KeyEvent::new(",").cmd()));
    assert_eq!(w.rt.state().screen, native::app::Screen::Settings);
    assert!(w.rt.key_down(&KeyEvent::new("3").cmd()));
    assert_eq!(w.rt.state().screen, native::app::Screen::Chat);
    assert_eq!(open_bot(&mut w).as_deref(), Some("b3"));
    // ⌘F finds in the conversation.
    settle(&mut w.rt, |a| a.state.loaded);
    assert!(w.rt.key_down(&KeyEvent::new("f").cmd()));
    assert!(w.rt.state().talk.find.open);
}

#[test]
fn a_link_in_a_reply_opens_in_the_browser_when_it_is_a_web_address() {
    let mut w = opened("b1");
    w.service.say(
        "b1",
        json!({"type": "prompt", "nonce": "n9", "text": "Where is it?"}),
    );
    w.service
        .say("b1", json!({"type": "turn_start", "nonce": "n9"}));
    w.service.say(
        "b1",
        json!({"type": "text", "delta": "Read [the notes](https://example.net/notes), [write](mailto:quill@example.net) or [skip](ftp://example.net/x) and [local](notes/index.md)."}),
    );
    settle(&mut w.rt, |a| {
        a.state
            .items
            .iter()
            .any(|i| matches!(i, native::chat::Item::Reply { text, .. } if text.contains("local")))
    });
    native::window::rest(&mut w.rt);
    let tree = w.rt.tree();
    let link = |label: &str| {
        let node = find(&tree, &|n| n["role"] == "link" && n["label"] == label)
            .unwrap_or_else(|| panic!("no link `{label}`"));
        let b = bounds_of(node);
        (b.x + b.w / 2.0, b.y + b.h / 2.0)
    };
    for label in ["the notes", "write", "skip", "local"] {
        let (x, y) = link(label);
        w.rt.press_at(x, y);
    }
    assert_eq!(
        w.rt.opened_urls(),
        ["https://example.net/notes", "mailto:quill@example.net"],
        "only a web address or a mail address goes to the system"
    );
}

#[test]
fn live_action_status_strip_shows_active_tool_step_and_controls_only_while_running_tools() {
    let mut w = opened("b1");
    // Idle conversation: strip is omitted.
    assert!(!has_key(&mut w.rt, native::live_strip::STRIP));

    // Running turn without tool calls yet: strip stays omitted.
    w.service.say(
        "b1",
        json!({"type": "prompt", "nonce": "n-live", "text": "Check the site"}),
    );
    w.service
        .say("b1", json!({"type": "turn_start", "nonce": "n-live"}));
    settle(&mut w.rt, |a| a.state.running);
    native::window::rest(&mut w.rt);
    assert!(!has_key(&mut w.rt, native::live_strip::STRIP));

    // Step 1 finishes, Step 2 (browser) is actively running: strip renders above composer.
    w.service.say(
        "b1",
        json!({"type": "tool_start", "call": "c1", "tool": "read", "args": {"path": "notes.md"}}),
    );
    w.service.say(
        "b1",
        json!({"type": "tool_end", "call": "c1", "output": "ok", "isError": false}),
    );
    w.service.say(
        "b1",
        json!({"type": "tool_start", "call": "c2", "tool": "browser", "args": {"url": "https://example.com/status"}}),
    );
    settle(&mut w.rt, |a| {
        a.state
            .items
            .iter()
            .any(|i| matches!(i, native::chat::Item::Tool(c) if c.call == "c2"))
    });
    native::window::rest(&mut w.rt);

    assert!(has_key(&mut w.rt, native::live_strip::STRIP));
    assert!(shows(&mut w.rt, "Browser · example.com"));
    assert!(shows(&mut w.rt, "Step 2"));
    assert!(has_key(&mut w.rt, native::live_strip::PAUSE));
    assert!(has_key(&mut w.rt, native::live_strip::STOP));
    let strip = by_key(&mut w.rt, native::live_strip::STRIP);
    let composer = by_key(&mut w.rt, "box");
    assert!(
        strip.y + strip.h <= composer.y + 1.0,
        "live status strip sits above the composer"
    );

    // 1-click Pause emits `set_paused` for this bot.
    assert!(w.rt.press_key(native::live_strip::PAUSE));
    let paused = w.service.wait_request(|r| r["type"] == "set_paused");
    assert_eq!(paused["bot"], "b1");
    assert_eq!(paused["paused"], true);

    // 1-click Stop emits `abort` for this bot.
    assert!(w.rt.press_key(native::live_strip::STOP));
    let aborted = w.service.wait_request(|r| r["type"] == "abort");
    assert_eq!(aborted["bot"], "b1");

    // Once the turn ends, the strip disappears.
    w.service
        .say("b1", json!({"type": "turn_end", "reason": "done"}));
    settle(&mut w.rt, |a| !a.state.running);
    native::window::rest(&mut w.rt);
    assert!(!has_key(&mut w.rt, native::live_strip::STRIP));
}

#[test]
fn live_action_status_strip_stays_hidden_when_bot_is_busy_elsewhere_or_turn_ended() {
    let mut w = opened("b1");

    // Run a turn with a tool call and end it abnormally (appending `Item::Ended`).
    w.service.say(
        "b1",
        json!({"type": "prompt", "nonce": "n-done", "text": "Inspect"}),
    );
    w.service
        .say("b1", json!({"type": "turn_start", "nonce": "n-done"}));
    w.service.say(
        "b1",
        json!({"type": "tool_start", "call": "c-done", "tool": "read", "args": {"path": "README.md"}}),
    );
    w.service.say(
        "b1",
        json!({"type": "tool_end", "call": "c-done", "output": "ok", "isError": false}),
    );
    settle(&mut w.rt, |a| {
        a.state.running
            && a.state
                .items
                .iter()
                .any(|i| matches!(i, native::chat::Item::Tool(c) if c.call == "c-done"))
    });
    native::window::rest(&mut w.rt);
    assert!(has_key(&mut w.rt, native::live_strip::STRIP));

    // End the turn with `aborted` (which pushes `Item::Ended`), while marking the bot busy
    // elsewhere (e.g. another conversation or routine).
    w.service
        .say("b1", json!({"type": "turn_end", "reason": "aborted"}));
    w.service.change(|d| d.bots[0]["busy"] = json!(true));
    w.service.send(json!({"type": "bots_changed"}));
    settle(&mut w.rt, |a| {
        !a.state.running
            && a.bot().is_some_and(|b| b.busy)
            && a.state
                .items
                .iter()
                .any(|i| matches!(i, native::chat::Item::Ended { .. }))
    });
    native::window::rest(&mut w.rt);

    assert!(w.rt.state().working(), "bot is busy elsewhere");
    assert!(
        !w.rt.state().state.running,
        "open conversation is not running"
    );
    assert!(
        !has_key(&mut w.rt, native::live_strip::STRIP),
        "live status strip stays hidden when only bot.busy is true or the turn ended"
    );
}

#[test]
fn sidebar_and_header_show_profile_pill_only_for_non_default_browser_profiles() {
    let mut data = Data::sample();
    data.bots[0]["browserProfile"] = json!("work");
    data.bots[4]["browserProfile"] = json!("default");
    let mut w = opened_on(data, "b1");

    assert!(has_key(&mut w.rt, "bot-profile-b1"));
    assert!(has_key(&mut w.rt, "header-browser-profile"));
    assert!(shows(&mut w.rt, "Work"));
    // Default and unspecified profiles show no badge.
    assert!(!has_key(&mut w.rt, "bot-profile-b5"));
    assert!(!has_key(&mut w.rt, "bot-profile-b6"));
}

#[test]
fn version_mismatch_banner_shows_only_on_mismatch_and_can_be_dismissed() {
    // Omitted version (default fixtures): no banner.
    let mut omitted = opened("b1");
    assert!(!has_key(&mut omitted.rt, "version-mismatch"));

    // Matching version: no banner.
    let mut matching_data = Data::sample();
    matching_data.version = Some(native::state::WINDOW_VERSION.to_owned());
    let mut matching = opened_on(matching_data, "b1");
    assert!(!has_key(&mut matching.rt, "version-mismatch"));

    // Mismatched version: calm status banner naming both versions, dismissible.
    let mut mismatched_data = Data::sample();
    mismatched_data.version = Some("9.9.9".to_owned());
    let mut w = opened_on(mismatched_data, "b1");
    assert!(has_key(&mut w.rt, "version-mismatch"));
    assert_eq!(
        node_of(&mut w.rt, "version-mismatch").expect("banner")["role"],
        "status"
    );
    let expected = native::state::mismatch_message(native::state::WINDOW_VERSION, "9.9.9");
    assert!(shows(&mut w.rt, &expected), "banner says `{expected}`");
    assert!(has_key(&mut w.rt, "version-mismatch-dismiss"));

    // Dismissing hides the banner for this version pair.
    assert!(w.rt.press_key("version-mismatch-dismiss"));
    native::window::rest(&mut w.rt);
    assert!(!has_key(&mut w.rt, "version-mismatch"));
}

fn idle(w: &mut World) {
    settle(&mut w.rt, |a| a.state.idle());
}

// ---- A working mark costs a few frames a second, and none where it cannot be seen ----

/// How many times the window wakes by itself in the two seconds from now.
fn wakes_in_two_seconds(rt: &mut Runtime<App>) -> usize {
    let (mut passed, mut wakes) = (0.0, 0);
    while let Some(delay) = rt.timer_delay() {
        passed += delay.max(0.001);
        if passed > 2.0 {
            break;
        }
        rt.advance(delay.max(0.001));
        rt.frame();
        wakes += 1;
    }
    wakes
}

#[test]
fn a_working_bot_wakes_the_window_a_few_times_a_second_and_not_at_all_out_of_sight() {
    let mut w = world();
    rest(&mut w.rt);
    w.rt.frame();
    assert!(w.rt.state().state.bots.iter().any(|b| b.busy));
    assert!(!Scene::is_animating(&w.rt), "no frame at the screen's rate");
    assert_eq!(Scene::frame_delay(&w.rt), None);
    let wakes = wakes_in_two_seconds(&mut w.rt);
    assert!((3..=8).contains(&wakes), "{wakes} wakes in two seconds");

    // The row of the bot at work is scrolled out of a short window.
    w.rt.resize((1180.0, 240.0), 1.0);
    w.rt.frame();
    assert_eq!(wakes_in_two_seconds(&mut w.rt), 0, "the row is out of view");
}

// ---- Pause all is never turned into Resume ----

fn press_at(rt: &mut Runtime<App>, x: f32, y: f32) {
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
}

#[test]
fn a_second_press_where_pause_all_was_resumes_nothing_and_the_focus_stays() {
    for part in [0.1, 0.5, 0.98] {
        let mut w = world();
        let at = by_key(&mut w.rt, "pause-all");
        let (x, y) = (at.x + at.w * part, at.y + at.h / 2.0);
        press_at(&mut w.rt, x, y);
        settle(&mut w.rt, |a| {
            a.state.bots.iter().all(|b| b.paused) && a.state.idle()
        });
        rest(&mut w.rt);
        press_at(&mut w.rt, x, y);
        idle(&mut w);
        assert_eq!(requests_of(&w.service, "set_paused").len(), 1, "at {part}");
        let again = node_of(&mut w.rt, "pause-all").expect("Pause all stays");
        assert_eq!(again["disabled"], true);
        assert_eq!(again["label"], "All bots paused");
        assert!(has_key(&mut w.rt, "resume-all"));
    }
    let mut w = world();
    assert!(w.rt.focus("pause-all"));
    w.rt.key_down(&KeyEvent::new("Enter"));
    settle(&mut w.rt, |a| {
        a.state.bots.iter().all(|b| b.paused) && a.state.idle()
    });
    rest(&mut w.rt);
    assert_eq!(
        w.rt.focused().map(|k| k.as_str().to_owned()).as_deref(),
        Some("pause-all")
    );
    w.rt.key_down(&KeyEvent::new("Enter"));
    idle(&mut w);
    assert_eq!(requests_of(&w.service, "set_paused").len(), 1);
}

// ---- The narrow window's drawer opens only when it is asked for ----

fn drawer_open(w: &mut World) -> bool {
    has_key(&mut w.rt, "nav-drawer")
}

fn resize_to(w: &mut World, width: f32) {
    w.rt.resize((width, 800.0), 1.0);
    Scene::window_info(
        &mut w.rt,
        weft_platform::WindowInfo {
            size: weft::Size::new(width, 800.0),
            // As a Mac says it for a content that runs under the title bar.
            inset: weft_platform::Inset {
                leading: 87.0,
                trailing: 0.0,
                height: 36.0,
            },
            ..Default::default()
        },
    );
    rest(&mut w.rt);
}

#[test]
fn the_drawer_is_open_only_when_it_is_asked_for() {
    let mut w = opened("b1");
    resize_to(&mut w, 620.0);
    let open = |w: &mut World| {
        press(w, "nav-toggle");
        assert!(drawer_open(w), "asked for");
    };
    // To another bot, and back by the key: it stays shut.
    open(&mut w);
    press(&mut w, "bot-b3");
    idle(&mut w);
    assert!(!drawer_open(&mut w));
    w.rt.update(|app, _| app.open("b1"));
    idle(&mut w);
    assert!(!drawer_open(&mut w), "coming back does not open it");
    // Pressing what is shown already shuts it.
    open(&mut w);
    press(&mut w, "bot-b1");
    idle(&mut w);
    assert!(!drawer_open(&mut w), "the bot shown");
    // Widening forgets it.
    open(&mut w);
    resize_to(&mut w, 1180.0);
    resize_to(&mut w, 620.0);
    assert!(!drawer_open(&mut w), "widened and narrowed");
}

#[test]
fn a_narrow_window_keeps_clear_of_its_own_buttons() {
    let mut w = opened("b1");
    resize_to(&mut w, 620.0);
    // In the bar of a chat the button is on the line of the window's own, after them.
    let toggle = by_key(&mut w.rt, "nav-toggle");
    assert!(toggle.x >= 70.0, "{toggle:?}");
    press(&mut w, "nav-toggle");
    rest(&mut w.rt);
    let new = by_key(&mut w.rt, "new-conversation");
    assert!(new.x > 90.0, "beside the buttons: {new:?}");
    let search = by_key(&mut w.rt, "search");
    assert!(search.y >= native::tokens::TITLEBAR_H, "{search:?}");
    // A press outside, which the page under it does not get.
    press_at(&mut w.rt, 560.0, 60.0);
    rest(&mut w.rt);
    assert!(!drawer_open(&mut w), "a press outside shuts it");
    // By the keyboard: the focus goes in, stays in, and comes back.
    press(&mut w, "nav-toggle");
    rest(&mut w.rt);
    assert_eq!(focused_key(&mut w).as_deref(), Some("search"));
    for _ in 0..40 {
        w.rt.key_down(&KeyEvent::new("Tab"));
        let at = focused_key(&mut w).expect("something has the focus");
        assert!(by_key(&mut w.rt, &at).x < 264.0, "{at} is under the drawer");
    }
    assert!(w.rt.key_down(&KeyEvent::new("Escape")));
    rest(&mut w.rt);
    assert!(!drawer_open(&mut w), "Escape shuts it");
}

#[test]
fn a_question_that_can_lose_data_is_red_in_the_chat_and_on_today() {
    use native::tokens::Tokens;
    let mut data = Data::sample();
    // A message out waits before it: the card of both is as grave as the gravest.
    let asked = data.questions.get_mut("b3").expect("Bram asks");
    let mut send = asked[0].clone();
    send["question"] = json!("q-send");
    send["risk"] = json!({
        "category": proto::risk::RiskCategory::ExternalSend, "action": "Send the notes",
        "target": "team@orchard", "impact": "It cannot be unsent."
    });
    asked[0]["risk"] = json!({
        "category": proto::risk::RiskCategory::Delete, "action": "Delete the notes",
        "target": "notes", "impact": "They cannot be brought back."
    });
    asked.insert(0, send);
    let mut w = opened_on(data, "b3");
    rest(&mut w.rt);
    let red = rgb(Tokens::of(Scheme::Light).diff_del);
    let is_red = |w: &mut World, prefix: &str| {
        let key = keys_with(&mut w.rt, prefix)
            .into_iter()
            .next()
            .unwrap_or_else(|| panic!("no {prefix}"));
        let card = by_key(&mut w.rt, &key);
        let at = ((card.x + 6.0) as usize, (card.y + card.h / 2.0) as usize);
        if let Some(seen) = pixel(&mut w.rt, at.0, at.1) {
            assert!(
                seen.iter().zip(red).all(|(a, b)| a.abs_diff(b) <= 2),
                "{key}: {seen:?}, not {red:?}"
            );
        }
    };
    is_red(&mut w, "question-q-bram");
    press(&mut w, "today");
    idle(&mut w);
    is_red(&mut w, "today-ask-");
}

#[test]
fn the_drawer_keeps_its_pages_in_sight_and_uses_a_window_800_high() {
    let mut w = opened("b1");
    resize_to(&mut w, 620.0);
    press(&mut w, "nav-toggle");
    rest(&mut w.rt);
    let rows = by_key(&mut w.rt, "sidebar");
    let last = by_key(&mut w.rt, "bot-b6");
    assert!(
        last.y + last.h <= rows.y + rows.h + 0.5,
        "the last bot: {last:?} in {rows:?}"
    );
    let settings = by_key(&mut w.rt, "settings");
    assert!(settings.y >= rows.y + rows.h && settings.y + settings.h <= 800.0);
    let new = by_key(&mut w.rt, "new-conversation");
    assert!(new.y + new.h <= rows.y, "{new:?} is over {rows:?}");
    assert!(rows.h > 470.0, "the list has the height: {rows:?}");
    let foot = by_key(&mut w.rt, "side-foot");
    assert!(
        foot.y + foot.h > 800.0 - 24.0,
        "no room is left unused: {foot:?}"
    );
}

// ---- One left edge ----

#[test]
fn the_bar_of_a_chat_is_one_line_at_every_width() {
    for width in [520.0, 620.0, 840.0, 1000.0, 1440.0] {
        let mut w = opened("b1");
        resize_to(&mut w, width);
        let header = by_key(&mut w.rt, "header");
        assert_eq!(header.h, native::tokens::WINDOW_BAR_H, "{width}");
        let name = by_text_under(&mut w.rt, "header", "Maple");
        assert!(name.w >= 38.0, "{width}: {name:?}");
        let last = by_key(&mut w.rt, "panel-toggle");
        assert!(last.x + last.w <= width, "{width}: {last:?}");
    }
}

#[test]
fn a_bot_that_is_reached_still_says_how_it_stands() {
    let mut w = opened("b1");
    assert_eq!(
        node_of(&mut w.rt, "bot-b3").expect("Bram")["label"],
        "Bram, needs you"
    );
    w.rt.key_down(&KeyEvent::new("Tab"));
    assert!(w.rt.focus("bot-b3"));
    rest(&mut w.rt);
    let says = by_text_under(&mut w.rt, "bot-b3", "Needs you");
    let more = by_key(&mut w.rt, "bot-more-b3");
    assert!(
        says.w > 50.0 && says.x + says.w <= more.x,
        "{says:?} {more:?}"
    );
}

#[test]
fn what_is_selected_is_seen_on_the_page_and_on_the_persons_words() {
    use native::tokens::{BG, BUBBLE_USER, SELECTION};
    use weft::ColorExt;
    for scheme in [Scheme::Light, Scheme::Dark] {
        for under in [BG, BUBBLE_USER] {
            let (over, under) = (SELECTION.of(scheme), under.of(scheme));
            let mixed = under.mix(over.with_alpha(1.0), over.a);
            let apart = (rgb(mixed).iter().zip(rgb(under)))
                .map(|(a, b)| a.abs_diff(b))
                .max();
            assert!(apart >= Some(24), "{scheme:?}: {apart:?}");
        }
    }
}

#[test]
fn the_actions_of_a_message_cover_none_of_its_words() {
    let mut w = opened("b1");
    for width in [1000.0, 1180.0] {
        resize_to(&mut w, width);
        rest(&mut w.rt);
        let key = keys_with(&mut w.rt, "said-").pop().expect("a message");
        let said = by_key(&mut w.rt, &key);
        w.rt.pointer_move(said.x + 20.0, said.y + 10.0);
        rest(&mut w.rt);
        let id = key.trim_start_matches("said-");
        let first = by_key(&mut w.rt, &format!("copy-{id}"));
        let words = by_text(
            &mut w.rt,
            "Yes, please. Start with the plums and keep it short.",
        );
        assert!(
            words.y + words.h <= first.y,
            "{width}: {words:?} under {first:?}"
        );
    }
}

#[test]
fn a_long_profile_leaves_a_waiting_bot_its_name_and_its_state() {
    let mut data = Data::sample();
    let bot = data
        .bots
        .iter_mut()
        .find(|b| b["id"] == "b3")
        .expect("Bram");
    bot["name"] = json!("Bramwell the keeper");
    bot["browserProfile"] = json!("a-profile-of-thirty-two-letters-x");
    let mut w = opened_on(data, "b3");
    for width in [1108.0, 1180.0, 1300.0] {
        resize_to(&mut w, width);
        rest(&mut w.rt);
        for place in ["header", "bot-b3"] {
            let name = by_text_under(&mut w.rt, place, "Bramwell the keeper");
            assert!(name.w >= 100.0, "{width} {place}: {name:?}");
        }
        let state = by_text_under(&mut w.rt, "bot-b3", "Needs you");
        assert!(state.w >= 50.0, "{width}: {state:?}");
        let (chip, page) = (
            by_key(&mut w.rt, "conversation-chip"),
            by_key(&mut w.rt, "header"),
        );
        assert!(
            chip.x + chip.w <= page.x + page.w - 8.0,
            "{width}: {chip:?}"
        );
    }
}

#[test]
fn more_conversations_than_are_listed_have_a_row_that_opens_them_all() {
    let mut data = Data::sample();
    let talks = data.talks.get_mut("b1").expect("Maple's conversations");
    for n in 0..9 {
        let mut one = talks[0].clone();
        one["id"] = json!(format!("c-more-{n}"));
        one["archived"] = json!(false);
        talks.push(one);
    }
    let mut w = opened_on(data, "b1");
    let count = keys_with(&mut w.rt, "talk-c-").len();
    assert_eq!(count, 8);
    assert!(shows(&mut w.rt, "All 13 conversations…"));
    press(&mut w, "talks-all-b1");
    rest(&mut w.rt);
    assert_eq!(
        w.rt.state().popover,
        Some(native::app::Popover::Conversations)
    );
}

#[test]
fn beside_a_pane_the_header_keeps_the_bots_name_clear_of_the_chip() {
    let mut w = opened("b1");
    for width in [1180.0, 1000.0, 940.0] {
        resize_to(&mut w, width);
        w.rt.update(|app, _| native::changes::show(app));
        assert!(w.rt.state().changes.is_open());
        rest(&mut w.rt);
        let title = by_key(&mut w.rt, "page-menu");
        let name = by_text_under(&mut w.rt, "page-menu", "Maple");
        let chip = by_key(&mut w.rt, "conversation-chip");
        assert!(name.w >= 38.0, "{width}: {name:?}");
        assert!(title.x + title.w <= chip.x, "{width}: {title:?} {chip:?}");
        if !keys_with(&mut w.rt, "crumb").is_empty() {
            let crumb = by_key(&mut w.rt, "crumb");
            assert!(crumb.x + crumb.w <= title.x, "{width}: {crumb:?} {title:?}");
        }
    }
}

#[test]
fn the_bar_of_a_chat_has_its_name_its_list_and_the_button_of_the_panel() {
    let mut w = opened("b1");
    let header = by_key(&mut w.rt, "header");
    assert_eq!(header.h, native::tokens::WINDOW_BAR_H);
    let name = by_text_under(&mut w.rt, "header", "Maple");
    let list = by_key(&mut w.rt, "conversation-chip");
    let toggle = by_key(&mut w.rt, "panel-toggle");
    assert!(name.x + name.w < list.x && list.x + list.w <= toggle.x);
    // The last button is as far from the window's end as from its top.
    let end = header.x + header.w - (toggle.x + toggle.w);
    assert!((end - (toggle.y - header.y)).abs() <= 0.5, "{toggle:?}");
    let middle = |b: Bounds| b.y + b.h / 2.0;
    assert!((middle(name) - middle(toggle)).abs() <= 1.5, "{name:?}");
}

#[test]
fn the_sheet_and_the_panel_go_from_the_windows_top_to_its_bottom() {
    let mut w = opened("b1");
    let (width, height) = (1180.0, 760.0);
    w.rt.resize((width, height), 1.0);
    press(&mut w, "panel-toggle");
    idle(&mut w);
    let sheet = by_key(&mut w.rt, "sheet");
    let panel = by_key(&mut w.rt, "panel");
    assert_eq!((sheet.y, sheet.h), (0.0, height));
    assert_eq!((panel.y, panel.h, panel.x + panel.w), (0.0, height, width));
}

#[test]
fn the_panel_opens_at_the_page_it_was_left_at_and_leaves_the_chat_as_it_is() {
    let mut w = opened("b1");
    assert!(w.rt.focus("composer"));
    w.rt.type_text("half a message");
    press(&mut w, "panel-toggle");
    press(&mut w, "page-menu-list:1");
    idle(&mut w);
    assert_eq!(w.rt.state().screen, Screen::Memory);
    assert_eq!(w.rt.state().text, "half a message", "what was typed stays");
    press(&mut w, "panel-toggle");
    assert_eq!(w.rt.state().screen, Screen::Chat);
    press(&mut w, "panel-toggle");
    assert_eq!(w.rt.state().screen, Screen::Memory);
    // Another bot has the same page open, and Escape shuts the panel, not the turn.
    press(&mut w, "bot-b2");
    idle(&mut w);
    assert_eq!(w.rt.state().screen, Screen::Memory);
    assert!(w.rt.focus("panel-close"));
    w.rt.key_down(&KeyEvent::new("Escape"));
    idle(&mut w);
    assert_eq!(w.rt.state().screen, Screen::Chat);
    assert_eq!(focused_key(&mut w).as_deref(), Some("panel-toggle"));
    assert!(requests_of(&w.service, "abort").is_empty());
}

#[test]
fn what_is_typed_in_a_bots_settings_and_not_saved_is_there_when_the_panel_opens_again() {
    let mut w = opened("b1");
    go_page(&mut w, SETTINGS_PAGE);
    idle(&mut w);
    let has = |w: &mut World| {
        let typed = w.rt.state().forms.typed("bot:b1:instructions");
        typed.is_some_and(|t| t.contains("Water the plums first."))
    };
    type_into(&mut w, "bot:b1:instructions", "Water the plums first.");
    w.rt.key_down(&KeyEvent::new("Escape"));
    idle(&mut w);
    assert_eq!(w.rt.state().screen, Screen::Chat);
    press(&mut w, "panel-toggle");
    idle(&mut w);
    assert!(has(&mut w));
    // Another page of the panel keeps it too; another bot does not.
    press(&mut w, "page-menu-list:0");
    press(&mut w, "page-menu-list:3");
    idle(&mut w);
    assert!(has(&mut w));
    press(&mut w, "bot-b2");
    idle(&mut w);
    assert!(!has(&mut w));
}

#[test]
fn what_was_typed_in_a_shut_panel_gives_way_to_a_change_made_elsewhere_since() {
    let mut w = opened("b1");
    go_page(&mut w, SETTINGS_PAGE);
    idle(&mut w);
    type_into(&mut w, "bot:b1:instructions", "Water the plums first.");
    press(&mut w, "panel-toggle");
    w.rt.update(|app, _| {
        let bot = app.state.bots.iter_mut().find(|b| b.id == "b1");
        bot.expect("the bot").instructions = "Prune in March.".to_owned();
    });
    press(&mut w, "panel-toggle");
    idle(&mut w);
    assert_eq!(w.rt.state().forms.typed("bot:b1:instructions"), None);
}

#[test]
fn cmd_enter_allows_a_question_only_while_the_chat_is_in_sight_and_written_in() {
    let mut w = opened("b1");
    go_page(&mut w, SETTINGS_PAGE);
    idle(&mut w);
    w.service.say(
        "b1",
        json!({"type": "question", "question": "q-live", "title": "Run a command",
            "options": ["Approve", "Deny"], "kind": "run", "target": "date"}),
    );
    settle(&mut w.rt, |a| !a.state.questions.is_empty());
    let chord = KeyEvent::new("Enter").cmd();
    // Beside the chat the chord is meant for what is written in the panel.
    assert!(w.rt.focus("bot:b1:instructions"));
    w.rt.key_down(&chord);
    idle(&mut w);
    assert!(answers(&w.service).is_empty(), "from a field of the panel");
    // Over the chat the question is not in sight.
    resize_to(&mut w, 900.0);
    rest(&mut w.rt);
    w.rt.update(|app, _| assert!(!app.approve(), "under the panel"));
    resize_to(&mut w, 1280.0);
    rest(&mut w.rt);
    // Nor from a comment on the changes, which has no use for the chord.
    press(&mut w, "conversation-chip");
    press(&mut w, "foot-changes");
    idle(&mut w);
    rest(&mut w.rt);
    press(&mut w, "line-notes/pears.md-4");
    assert!(w.rt.focus("changes:compose:notes/pears.md"));
    w.rt.key_down(&chord);
    idle(&mut w);
    assert!(answers(&w.service).is_empty(), "from a comment");
    // Nor behind the dialog of a room.
    w.rt.update(|app, _| {
        native::panel::uncover(app);
        native::panel::close(app);
        native::rooms::ask(app, None);
        assert!(!app.approve(), "behind a dialog");
        app.rooms.dialog = None;
    });
    assert!(w.rt.focus(COMPOSER));
    assert!(w.rt.key_down(&chord));
    w.service.wait_request(|r| r["type"] == "answer");
}

#[test]
fn a_page_that_is_asked_for_comes_out_from_under_the_changes() {
    let mut w = opened("b1");
    go_page(&mut w, 1);
    press(&mut w, "conversation-chip");
    press(&mut w, "foot-changes");
    idle(&mut w);
    assert!(has_key(&mut w.rt, "pane") && !has_key(&mut w.rt, "panel"));
    // The same page, and another one.
    for page in [Screen::Routines, Screen::Memory] {
        w.rt.update(move |app, _| app.go(page));
        idle(&mut w);
        rest(&mut w.rt);
        assert!(has_key(&mut w.rt, "panel") && !has_key(&mut w.rt, "pane"));
        press(&mut w, "conversation-chip");
        press(&mut w, "foot-changes");
        idle(&mut w);
    }
}

#[test]
fn in_a_window_with_no_room_beside_the_chat_the_panel_floats_over_it() {
    let mut w = opened("b1");
    resize_to(&mut w, 900.0);
    let before = by_key(&mut w.rt, "sheet");
    press(&mut w, "panel-toggle");
    rest(&mut w.rt);
    assert_eq!(
        by_key(&mut w.rt, "sheet"),
        before,
        "the chat keeps its room"
    );
    let panel = by_key(&mut w.rt, "panel");
    assert_eq!(panel.x + panel.w, 900.0);
    // A press beside it shuts it.
    press_at(&mut w.rt, 20.0, 400.0);
    rest(&mut w.rt);
    assert!(!has_key(&mut w.rt, "panel"));
}

#[test]
fn back_from_settings_is_the_screen_it_was_opened_from() {
    let mut w = opened("b1");
    press(&mut w, "panel-toggle");
    press(&mut w, "page-menu-list:1");
    press(&mut w, "settings");
    assert!(!has_key(&mut w.rt, "bot-b1"), "Settings has the sidebar");
    press(&mut w, "settings-nav-devices");
    press(&mut w, "settings-back");
    assert_eq!(w.rt.state().screen, Screen::Memory);
    assert!(has_key(&mut w.rt, "bot-b1") && has_key(&mut w.rt, "composer"));
}

#[test]
fn the_working_line_of_a_room_lines_up_with_its_messages() {
    let mut w = world();
    native::projects_made_up::install(&w.service);
    press(&mut w, "project-p1");
    idle(&mut w);
    rest(&mut w.rt);
    for width in [620.0, 1280.0] {
        resize_to(&mut w, width);
        let line = keys_with(&mut w.rt, "room-line-")
            .into_iter()
            .find(|k| shows_under(&mut w.rt, k, "Maple"))
            .expect("a line of Maple's");
        let name = by_text_under(&mut w.rt, &line, "Maple");
        let words = by_text_under(&mut w.rt, "room-working-b2", "Quill is working…");
        // Each stands after an avatar at the column's edge.
        assert!((words.x - name.x).abs() < 0.5, "{words:?} {name:?}");
    }
}

fn shows_under(rt: &mut Runtime<App>, key: &str, words: &str) -> bool {
    let tree = rt.tree();
    find(&tree, &|n| n["key"] == key)
        .is_some_and(|row| find(row, &|n| n["text"] == words).is_some())
}

#[test]
fn deny_is_never_under_allow_once() {
    for width in [520.0, 620.0, 840.0] {
        let mut w = opened("b3");
        resize_to(&mut w, width);
        let allow = by_key(&mut w.rt, "answer-q-bram-Approve");
        let deny = by_key(&mut w.rt, "answer-q-bram-Deny");
        assert!(deny.x >= allow.x + allow.w, "{width}: {allow:?} {deny:?}");
    }
}

#[test]
fn the_pages_of_the_panel_say_which_is_shown_and_move_with_the_arrows_home_and_end() {
    let mut w = opened("b1");
    press(&mut w, "panel-toggle");
    let selected = |w: &mut World| {
        w.rt.set_a11y_active(true);
        w.rt.a11y_update();
        let tree = w.rt.a11y_json().expect("the tree for assistive tools");
        (0..4)
            .filter(|i| {
                let key = format!("page-menu-list:{i}");
                let tab = find(&tree, &|n| n["key"] == key.as_str()).expect("a tab");
                tab["states"]
                    .as_array()
                    .is_some_and(|s| s.iter().any(|s| s == "checked" || s == "selected"))
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(selected(&mut w), [0]);
    assert!(w.rt.focus("page-menu-list:0"));
    for (name, at) in [("ArrowRight", 1), ("End", 3), ("ArrowLeft", 2), ("Home", 0)] {
        w.rt.key_down(&KeyEvent::new(name));
        idle(&mut w);
        assert_eq!(selected(&mut w), [at], "{name}");
    }
}

#[test]
fn a_plan_that_is_being_worked_on_says_which_step_and_does_not_redraw_by_itself() {
    let mut w = opened("b1");
    w.service
        .say("b1", json!({"type": "turn_start", "nonce": "n9"}));
    w.service.say(
        "b1",
        json!({"type": "tool_start", "call": "p1", "tool": "plan",
            "args": {"steps": [{"step": "Count the trees", "status": "in_progress"}]}}),
    );
    settle(&mut w.rt, |a| a.state.running);
    rest(&mut w.rt);
    w.rt.frame();
    assert!(shows(&mut w.rt, "Count the trees") && shows(&mut w.rt, "Now"));
    assert!(!w.rt.is_moving(), "nothing pulses");
}

#[test]
fn a_field_and_the_button_beside_it_are_one_height() {
    let mut w = opened("b1");
    go_page(&mut w, 2);
    idle(&mut w);
    let search = by_key(&mut w.rt, "memory:search:query:box");
    let go = by_key(&mut w.rt, "memory-search-go");
    assert_eq!((search.h, go.h), (32.0, 32.0));
}

#[test]
fn a_bot_that_is_opened_leaves_the_lists_of_the_others_and_every_row_above_it_where_they_are() {
    let mut w = opened("b1");
    rest(&mut w.rt);
    let first = keys_with(&mut w.rt, "talk-c-b1");
    assert!(!first.is_empty());
    let was = by_key(&mut w.rt, "bot-b2");
    press(&mut w, "bot-b2");
    settle(&mut w.rt, |a| a.state.loaded && a.state.idle());
    rest(&mut w.rt);
    assert_eq!(keys_with(&mut w.rt, "talk-c-b1"), first);
    assert!(!keys_with(&mut w.rt, "talk-c-b2").is_empty());
    assert_eq!(
        by_key(&mut w.rt, "bot-b2").y,
        was.y,
        "it is under the pointer still"
    );
    // A conversation of the bot that is not open opens with one press.
    press(&mut w, "talk-c-b1-plums");
    settle(&mut w.rt, |a| a.state.loaded && a.state.idle());
    let open =
        w.rt.state()
            .state
            .open
            .clone()
            .expect("an open conversation");
    assert_eq!(open.bot, "b1");
    assert_eq!(open.conversation.as_deref(), Some("c-b1-plums"));
}

#[test]
fn a_bots_list_folds_and_unfolds_by_its_arrow_and_by_the_keys_and_opens_nothing() {
    let mut w = opened("b1");
    rest(&mut w.rt);
    let listed = |w: &mut World, bot: &str| {
        rest(&mut w.rt);
        !keys_with(&mut w.rt, &format!("talk-c-{bot}")).is_empty()
    };
    press(&mut w, "bot-fold-b1");
    assert!(!listed(&mut w, "b1"));
    press(&mut w, "bot-fold-b2");
    settle(&mut w.rt, |a| a.state.idle());
    assert!(listed(&mut w, "b2"));
    let open = |w: &World| w.rt.state().state.open.as_ref().map(|o| o.bot.clone());
    assert_eq!(open(&w).as_deref(), Some("b1"));
    assert!(w.rt.focus("bot-b2"));
    w.rt.key_down(&KeyEvent::new("ArrowLeft"));
    assert!(!listed(&mut w, "b2"));
    w.rt.key_down(&KeyEvent::new("ArrowRight"));
    assert!(listed(&mut w, "b2"));
    // What a conversation of a bot that is only listed is called now is in its list.
    w.service.change(|data| {
        data.talks.insert("b2".into(), vec![json!({"id": "c-b2", "bot": "b2", "createdAt": 1, "touchedAt": 2, "title": "Pears", "name": "", "pinned": false, "archived": false, "busy": false})]);
    });
    w.service
        .send(json!({"type": "conversations_changed", "bot": "b2"}));
    settle(&mut w.rt, |a| {
        (a.state.conversations_of("b2").iter()).any(|c| c.title == "Pears")
    });
    assert!(shows(&mut w.rt, "Pears"));
}

#[test]
fn nothing_in_a_bots_row_moves_when_it_is_pointed_at() {
    let mut w = opened("b1");
    rest(&mut w.rt);
    for (key, name, says) in [
        ("bot-b2", "Quill", "Working…"),
        ("bot-b3", "Bram", "Needs you"),
    ] {
        let was = [name, says].map(|t| by_text_under(&mut w.rt, key, t).x);
        let at = by_key(&mut w.rt, key);
        w.rt.pointer_move(at.x + at.w / 2.0, at.y + at.h / 2.0);
        w.rt.advance(0.3);
        let is = [name, says].map(|t| by_text_under(&mut w.rt, key, t).x);
        assert_eq!(was, is, "{key}");
        // On the row's own menu the pointer is on the row still.
        let more = by_key(&mut w.rt, &key.replace("bot-", "bot-more-"));
        w.rt.pointer_move(more.x + more.w / 2.0, more.y + more.h / 2.0);
        w.rt.advance(0.3);
        assert_eq!(w.rt.state().pointed.as_deref(), key.strip_prefix("bot-"));
    }
}

#[test]
fn the_menu_button_of_a_bots_row_lies_on_none_of_its_words_when_it_has_the_focus() {
    let mut w = opened("b1");
    // Where the focus is once the menu is closed with the keyboard.
    w.rt.key_down(&KeyEvent::new("Tab"));
    assert!(w.rt.focus("bot-more-b3"));
    rest(&mut w.rt);
    let says = by_text_under(&mut w.rt, "bot-b3", "Needs you");
    let more = by_key(&mut w.rt, "bot-more-b3");
    assert!(says.x + says.w <= more.x, "{says:?} {more:?}");
}
