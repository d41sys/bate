//! The window against a made-up service on a socket, run with weft's runtime and no window: what
//! a person would see and do, and what the service gets.

#![cfg(feature = "gui")]

use native::app::{App, COMPOSER, LOG, STOP, picture_now};
use native::bridge::Bridge;
use native::fixture::{Data, Fixture};
use native::window::{runtime, settle};
use native::zone::Zone;
use serde_json::{Value, json};
use weft::{KeyEvent, Rect, Runtime, Scheme};
use weft_gfx::Cmd;
use weft_platform::Scene;

/// The runtime, then the service: the window's connection ends before the service does.
struct World {
    rt: Runtime<App>,
    service: Fixture,
}

/// The window connected to the service, with no bot open.
fn world() -> World {
    world_from(false)
}

/// `world`, with the first frame drawn (`drawn`) before the service has said anything, as a
/// window's is.
fn world_from(drawn: bool) -> World {
    let service = Fixture::start(Data::sample());
    let bridge = Bridge::start(service.socket().to_path_buf());
    let app = App::new(bridge, Zone::Fixed(0), Some(picture_now()), None);
    let mut rt = runtime(app, (1180.0, 760.0), 1.0, false);
    if drawn {
        rt.frame();
    }
    settle(&mut rt, |a| {
        a.connected()
            && !a.state.bots.is_empty()
            && !a.state.projects.is_empty()
            && a.state.attention.is_some()
    });
    World { rt, service }
}

/// The window with `bot` opened by a press on its row, and its conversation in.
fn opened(bot: &str) -> World {
    let mut w = world();
    assert!(
        w.rt.press_key(&format!("bot-{bot}")),
        "the row of {bot} is there"
    );
    let id = bot.to_owned();
    settle(&mut w.rt, move |a| {
        a.state.loaded && a.state.open.as_ref().is_some_and(|o| o.bot == id)
    });
    w.rt.finish_rows();
    w
}

/// Every text the window shows, in order.
fn texts(rt: &mut Runtime<App>) -> Vec<String> {
    fn walk(node: &Value, out: &mut Vec<String>) {
        if let Some(t) = node["text"].as_str() {
            out.push(t.to_owned());
        }
        for child in node["children"].as_array().into_iter().flatten() {
            walk(child, out);
        }
    }
    let mut out = Vec::new();
    walk(&rt.tree(), &mut out);
    out
}

/// The placeholder of the message box.
fn placeholder(rt: &mut Runtime<App>) -> String {
    fn find(node: &Value) -> Option<String> {
        if node["key"] == COMPOSER {
            return node["placeholder"].as_str().map(str::to_owned);
        }
        node["children"].as_array()?.iter().find_map(find)
    }
    find(&rt.tree()).expect("the message box is there")
}

/// How many times the window says that something works: a row of the sidebar for each bot that
/// does, and the mark under the last message when the open bot does.
fn workings(rt: &mut Runtime<App>) -> usize {
    texts(rt).iter().filter(|t| *t == "Working…").count()
}

fn shows(rt: &mut Runtime<App>, words: &str) -> bool {
    texts(rt).iter().any(|t| t.contains(words))
}

fn at_end(rt: &mut Runtime<App>) -> bool {
    let (_, offset) = rt.scroll_offset(LOG).expect("the log scrolls");
    let (_, extent) = rt.scroll_extent(LOG).expect("the log scrolls");
    extent > 0.0 && (extent - offset).abs() < 1.0
}

fn requests_of(service: &Fixture, command: &str) -> Vec<Value> {
    service
        .requests()
        .into_iter()
        .filter(|r| r["type"] == command)
        .collect()
}

#[test]
fn the_bots_are_listed_by_project_with_the_state_of_each() {
    let mut w = world();
    let all = texts(&mut w.rt);
    for words in [
        "Projects", "Orchard", "Harbor", "Bots", "Maple", "Quill", "Bram", "Moss", "Wren", "Sedge",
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
    assert!(all.contains(&"Choose a bot to talk to.".to_owned()));
}

#[test]
fn a_press_on_a_bot_opens_its_conversation() {
    let mut w = opened("b1");
    assert!(shows(
        &mut w.rt,
        "Can you tidy up the notes about the orchard"
    ));
    assert!(shows(&mut w.rt, "Started the plum note"));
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
    w.rt.finish_rows();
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
    w.rt.finish_rows();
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
    w.rt.finish_rows();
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
    w.rt.finish_rows();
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
    w.rt.finish_rows();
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
    assert!(!shows(&mut w.rt, "ls notes | wc -l"));
    assert!(w.rt.press_key("run-3"));
    w.rt.finish_rows();
    assert!(shows(&mut w.rt, "ls notes | wc -l"));
    assert!(w.rt.press_key("run-3"));
    w.rt.finish_rows();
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
    w.rt.finish_rows();
    assert!(!shows(&mut w.rt, "Started the plum note"));
}

// ---- Nothing polls: the service's lines are what wake the window ----

#[test]
fn a_window_the_service_says_nothing_to_draws_no_frame() {
    let mut w = world();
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

/// The colour of the pixel at (`x`, `y`) of the window's picture, or `None` where there is no GPU.
fn pixel(rt: &mut Runtime<App>, x: usize, y: usize) -> Option<[u8; 3]> {
    if std::env::var_os("WEFT_NO_GPU").is_some() {
        return None;
    }
    let image = rt.snapshot().expect("a picture");
    let at = (y * image.width as usize + x) * 4;
    Some([image.data[at], image.data[at + 1], image.data[at + 2]])
}

fn rgb(color: weft::Color) -> [u8; 3] {
    let byte = |c: f32| (c * 255.0).round() as u8;
    [byte(color.r), byte(color.g), byte(color.b)]
}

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

/// The sidebar and the sheet are drawn from the tokens by the scheme of the view; the soft block
/// of a quote in a reply is drawn by the engine from the theme, so it shows whose theme is in.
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
        let (x, y) = ((at.x - 6.0) as usize, (at.y + at.h / 2.0) as usize);
        let (Some(side), Some(panel)) = (pixel(&mut w.rt, 5, 300), pixel(&mut w.rt, x, y)) else {
            return;
        };
        let close = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= 1);
        assert!(
            close(side, rgb(k.bg_side)),
            "{scheme:?}: the sidebar is {side:?}"
        );
        assert!(
            close(panel, rgb(k.bg_soft)),
            "{scheme:?}: the quote's block is {panel:?}, not {:?}",
            rgb(k.bg_soft)
        );
    }
}

// ---- The message box's ring follows the focus ----

/// The colours of the shadows under the box the message box is in.
fn box_shadows(rt: &mut Runtime<App>) -> Vec<weft::Color> {
    let boxed = rt.rect_of(native::app::BOX).expect("the box is there");
    rt.frame()
        .cmds
        .iter()
        .filter_map(|c| match c {
            Cmd::Shadow { rect, color, .. }
                if (rect.x - boxed.x).abs() < 0.5 && (rect.y - boxed.y).abs() < 0.5 =>
            {
                Some(*color)
            }
            _ => None,
        })
        .collect()
}

#[test]
fn the_message_boxs_ring_is_stronger_while_the_focus_is_in_it() {
    let mut w = opened("b1");
    // `opened` focuses the box by pressing a row; start from the box not focused.
    w.rt.update(|_, act| act.focus("bot-b2"));
    let resting = box_shadows(&mut w.rt);
    assert_eq!(resting.len(), 3, "a ring and two falls: {resting:?}");
    w.rt.update(|_, act| act.focus(COMPOSER));
    let writing = box_shadows(&mut w.rt);
    assert_eq!(writing.len(), 3);
    assert!(
        writing[0].a > resting[0].a,
        "the ring: {} then {}",
        resting[0].a,
        writing[0].a
    );
    assert_eq!(
        writing,
        native::tokens::shadow_box(Scheme::Light, true)
            .iter()
            .map(|s| s.color)
            .collect::<Vec<_>>()
    );
}

// ---- A working mark breathes, and holds still when motion is reduced ----

/// The opacity the mark with `key` is drawn with: of the small layer that is centred where it is
/// placed, in the window's space or, inside the conversation's scroller, in the scroller's own.
fn mark_opacity(rt: &mut Runtime<App>, key: &str) -> f32 {
    let at: Rect = rt.rect_of(key).expect("the mark is there");
    let centre = (at.x + at.w / 2.0, at.y + at.h / 2.0);
    let mut places = vec![centre];
    if let (Some(log), Some((dx, dy))) = (rt.rect_of(LOG), rt.scroll_offset(LOG)) {
        places.push((centre.0 - log.x + dx, centre.1 - log.y + dy));
    }
    rt.frame()
        .cmds
        .iter()
        .find_map(|c| match c {
            Cmd::PushLayer(l)
                if l.bounds.w < 20.0
                    && places.iter().any(|p| {
                        (l.bounds.x + l.bounds.w / 2.0 - p.0).abs() < 1.5
                            && (l.bounds.y + l.bounds.h / 2.0 - p.1).abs() < 1.5
                    }) =>
            {
                Some(l.opacity)
            }
            _ => None,
        })
        .unwrap_or(1.0)
}

/// The opacity the three dots under the last message are drawn with: the one layer of their size
/// that is not a finished call's dot (those are a muted `.45`, always).
fn dots_opacity(rt: &mut Runtime<App>) -> f32 {
    rt.frame()
        .cmds
        .iter()
        .find_map(|c| match c {
            Cmd::PushLayer(l)
                if (l.bounds.w - 5.0).abs() < 0.1 && (l.opacity - 0.45).abs() > 1e-3 =>
            {
                Some(l.opacity)
            }
            _ => None,
        })
        .unwrap_or(1.0)
}

#[test]
fn the_working_dot_of_a_bot_breathes_and_holds_the_middle_under_reduced_motion() {
    let mut w = world_from(true);
    w.rt.frame();
    assert!(
        Scene::is_animating(&w.rt),
        "a mark that breathes keeps the window drawing"
    );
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
        .windows(3)
        .filter(|t| t[1] < t[0] && t[1] < t[2])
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
    assert!(
        !Scene::is_animating(&w.rt),
        "and the window is not kept drawing"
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
            dots_opacity(&mut w.rt)
        })
        .collect();
    let (low, high) = seen
        .iter()
        .fold((f32::MAX, f32::MIN), |(lo, hi), v| (lo.min(*v), hi.max(*v)));
    assert!(low < 0.45 && high > 0.95, "they go out and back: {seen:?}");
    let falls = seen.windows(2).filter(|t| t[1] < t[0] - 0.01).count();
    assert!(falls > 5, "they dim again after they brighten: {seen:?}");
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

/// The keys of the elements that start with `prefix`.
fn keys_with(rt: &mut Runtime<App>, prefix: &str) -> Vec<String> {
    fn walk(node: &Value, prefix: &str, out: &mut Vec<String>) {
        if let Some(key) = node["key"].as_str().filter(|k| k.starts_with(prefix)) {
            out.push(key.to_owned());
        }
        for child in node["children"].as_array().into_iter().flatten() {
            walk(child, prefix, out);
        }
    }
    let mut out = Vec::new();
    walk(&rt.tree(), prefix, &mut out);
    out
}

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
    let key = keys_with(&mut w.rt, "copy-reply-")
        .pop()
        .expect("a reply has a tray");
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
            .is_some_and(|c| c.contains("Started the plum note")),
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

// ---- Approvals, questions, the queue, conversations and Activity ----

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
    w.rt.finish_rows();
    assert!(w.rt.rect_of("question-q-bram").is_none());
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
    w.rt.finish_rows();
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
        "Enter queues it for when the bot is done, ⌥Enter steers the turn now"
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
    w.rt.finish_rows();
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
    w.rt.finish_rows();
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
    // The count is of the ones that are not archived; the pinned one is first, then the newest.
    assert!(all.iter().any(|t| t == "Conversations"));
    assert!(all.iter().any(|t| t == "4"));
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
    assert!(all.iter().any(|t| t == "3 days ago"));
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
    w.rt.finish_rows();
    assert!(shows(&mut w.rt, "they hold their shape"));
    assert!(
        !shows(&mut w.rt, "Started the plum note"),
        "the other conversation is gone"
    );
}

#[test]
fn activity_says_how_many_need_the_person_and_opens_to_the_cards() {
    let mut w = world();
    assert!(shows(&mut w.rt, "Activity"));
    assert!(shows(&mut w.rt, "1 needs you"));
    assert!(w.rt.press_key("activity"));
    w.rt.finish_rows();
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
        assert!(shows(&mut w.rt, words), "Activity says `{words}`");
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
    settle(&mut w.rt, |a| a.needs() == 0);
    w.rt.finish_rows();
    assert!(!shows(&mut w.rt, "1 needs you"));
    // A card opens its conversation: Quill's, which is working.
    assert!(w.rt.press_key("open-c-b2"));
    settle(&mut w.rt, |a| {
        a.screen == native::app::Screen::Chat
            && a.state.open.as_ref().is_some_and(|o| o.bot == "b2")
    });
}
