//! A call of Bate's tools reads the same whatever engine made it, and its opened row shows the
//! pictures of its result.

#![cfg(feature = "gui")]

mod support;

use native::app::{App, picture_now};
use native::bridge::Bridge;
use native::chat::{self, Entry, Item, Row};
use native::fixture::{Data, Fixture};
use native::window::{rest, settle};
use native::zone::Zone;
use serde_json::json;
use support::*;
use weft::KeyEvent;

fn rows(entries: &[serde_json::Value]) -> Vec<Row> {
    entries
        .iter()
        .zip(1..)
        .map(|(entry, seq)| {
            serde_json::from_value(json!({"seq": seq, "entry": entry})).expect("a row")
        })
        .collect()
}

#[test]
fn a_call_over_the_bridge_is_named_as_the_engines_is() {
    let stored = rows(&[
        json!({"type": "tool_start", "call": "m1", "tool": "bate__apple",
            "args": {"tool": "mail", "args": {"action": "search"}}}),
        json!({"type": "tool_start", "call": "m2", "tool": "bate__browser",
            "args": {"action": "look"}}),
        json!({"type": "tool_start", "call": "m3", "tool": "bate__approve",
            "args": {"tool_name": "Bash"}}),
        json!({"type": "tool_end", "call": "m3", "output": "", "isError": false}),
    ]);
    assert!(matches!(stored[0].entry, Entry::ToolStart { .. }));
    let named: Vec<(String, String)> = chat::build(&stored)
        .iter()
        .filter_map(|item| match item {
            Item::Tool(call) => Some((call.tool.clone(), chat::aim(call).into_owned())),
            _ => None,
        })
        .collect();
    let named: Vec<(&str, &str)> = named.iter().map(|(t, a)| (&t[..], &a[..])).collect();
    assert_eq!(named, [("mail", "search"), ("browser", "look")]);
}

#[test]
fn the_opened_row_of_a_call_shows_its_pictures() {
    let service = Fixture::start(Data::sample());
    let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
    service.answer("get_step_frame", json!({"frame": {}, "data": png}));
    service.change(|d| {
        let entries = [
            json!({"type": "prompt", "nonce": "p", "text": "look at the page"}),
            json!({"type": "tool_start", "call": "p1", "tool": "bate__browser",
                "args": {"action": "screenshot"}}),
            json!({"type": "tool_end", "call": "p1", "output": "A picture.", "isError": false}),
            json!({"type": "tool_pictures", "call": "p1", "frames": ["f1"]}),
        ];
        let rows: Vec<_> = entries
            .into_iter()
            .zip(1..)
            .map(|(entry, seq)| json!({"seq": seq, "entry": entry}))
            .collect();
        for bot in d.bots.iter().filter_map(|b| b["id"].as_str()) {
            d.transcripts.insert(bot.to_owned(), rows.clone());
        }
    });
    let bridge = Bridge::start(service.socket().to_path_buf());
    let app = App::new(bridge, Zone::Fixed(0), Some(picture_now()), None);
    let mut rt = native::window::runtime(app, (1180.0, 760.0), 1.0, false);
    settle(&mut rt, |a| {
        a.connected() && !a.state.bots.is_empty() && a.state.idle()
    });
    rt.finish_rows();
    let bot = rt.state().state.bots[0].id.clone();
    assert!(rt.press_key(&format!("bot-{bot}")), "the row of {bot}");
    settle(&mut rt, |a| a.state.loaded && a.state.idle());
    rt.finish_rows();
    let mut w = World { rt, service };

    // The call is numbered by the entry that began it; its row is in the turn's run of calls.
    // A run's only call opens with its run.
    let call = 2;
    press(&mut w, &format!("run-{call}/summary"));
    settle(&mut w.rt, |a| a.state.idle());
    w.rt.finish_rows();
    comes(&mut w, &format!("call-{call}:picture-0"));
    if let Some(dir) = std::env::var_os("BATE_PICS") {
        let image = w.rt.snapshot().expect("a picture");
        let path = std::path::Path::new(&dir).join("call-picture.png");
        std::fs::write(path, weft_gfx::encode_png(&image)).expect("written");
    }
}

#[test]
fn pictures_that_arrive_while_a_call_is_open_are_shown() {
    let mut w = opened("b1");
    let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
    w.service
        .answer("get_step_frame", json!({"frame": {}, "data": png}));
    for entry in [
        json!({"type": "prompt", "nonce": "p", "text": "look at the page"}),
        json!({"type": "tool_start", "call": "p1", "tool": "bate__browser",
            "args": {"action": "screenshot"}}),
    ] {
        w.service.say("b1", entry);
    }
    let call = |a: &App| {
        a.state.items.iter().find_map(|item| match item {
            Item::Tool(call) if call.call == "p1" => Some(call.id),
            _ => None,
        })
    };
    settle(&mut w.rt, move |a| call(a).is_some());
    w.rt.finish_rows();
    let call = call(w.rt.state()).expect("the call");
    // The run's only call opens with its run.
    if !has_key(&mut w.rt, &format!("call-{call}/summary")) {
        press(&mut w, &format!("run-{call}/summary"));
    }
    w.service.say(
        "b1",
        json!({"type": "tool_end", "call": "p1", "output": "A picture.", "isError": false}),
    );
    w.service.say(
        "b1",
        json!({"type": "tool_pictures", "call": "p1", "frames": ["f1"]}),
    );
    let picture = format!("call-{call}:picture-0");
    let found = picture.clone();
    settle(&mut w.rt, move |a| {
        a.state
            .items
            .iter()
            .any(|item| matches!(item, Item::Tool(c) if c.call == "p1" && !c.pictures.is_empty()))
            && a.state.idle()
    });
    comes(&mut w, &found);
}

/// Waits until `key` is there: a picture is read on a thread of its own.
fn comes(w: &mut World, key: &str) {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        settle(&mut w.rt, |a| a.state.idle());
        rest(&mut w.rt);
        if has_key(&mut w.rt, key) {
            return;
        }
        assert!(std::time::Instant::now() < until, "{key} never came");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// A picture `w` by `h` of one grey, as the service answers with it.
fn png(w: u32, h: u32) -> String {
    let image = weft_gfx::RgbaImage {
        width: w,
        height: h,
        data: vec![200; (w * h * 4) as usize],
        space: weft_gfx::OutputSpace::Srgb,
    };
    native::attach::base64(&weft_gfx::encode_png(&image))
}

/// `b1` after a turn of five calls of the browser, each with a picture, `f0` to `f4`; `f0` is no
/// longer kept. The ids of the run and of its calls.
fn browsed() -> (World, i64, Vec<i64>) {
    let mut w = opened("b1");
    w.service.change(|d| {
        for n in 1..5 {
            let frame = format!("f{n}");
            let kept = d.step_frames.entry("b1".to_owned()).or_default();
            kept.push(json!({"id": frame}));
            d.step_frame_data.insert(frame, png(1280, 800));
        }
    });
    w.service.say(
        "b1",
        json!({"type": "prompt", "nonce": "p", "text": "look"}),
    );
    for n in 0..5 {
        let call = format!("p{n}");
        for entry in [
            json!({"type": "tool_start", "call": call, "tool": "browser",
                "args": {"action": "look"}}),
            json!({"type": "tool_end", "call": call, "output": "Shown.", "isError": false}),
            json!({"type": "tool_pictures", "call": call, "frames": [format!("f{n}")]}),
        ] {
            w.service.say("b1", entry);
        }
    }
    w.service
        .say("b1", json!({"type": "text", "delta": "That is all."}));
    w.service
        .say("b1", json!({"type": "turn_end", "reason": "done"}));
    let ids = |a: &App| -> Vec<i64> {
        a.state
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Tool(c) if c.call.starts_with('p') && !c.pictures.is_empty() => Some(c.id),
                _ => None,
            })
            .collect()
    };
    settle(&mut w.rt, move |a| {
        ids(a).len() == 5 && !a.working() && a.state.idle()
    });
    let calls = ids(w.rt.state());
    let run = calls[0];
    if has_key(&mut w.rt, &format!("call-{}/summary", calls[1])) {
        press(&mut w, &format!("run-{run}/summary"));
    }
    // They are read side by side, and any may be the last.
    for n in 0..3 {
        comes(&mut w, &format!("run-{run}:small-{n}"));
    }
    (w, run, calls)
}

fn asked(w: &World) -> Vec<String> {
    requests_of(&w.service, "get_step_frame")
        .iter()
        .map(|r| r["frameId"].as_str().unwrap_or_default().to_owned())
        .collect()
}

#[test]
fn a_shut_row_has_its_newest_pictures_and_is_no_higher_for_them() {
    let (mut w, run, calls) = browsed();
    let head = by_key(&mut w.rt, &format!("run-{run}/summary"));
    for n in 0..3 {
        let small = by_key(&mut w.rt, &format!("run-{run}:small-{n}"));
        let (above, under) = (small.y - head.y, head.y + head.h - small.y - small.h);
        close(above, under, "the room over and under a small picture");
        assert!(above >= 0.0, "{small:?} in {head:?}");
    }
    // Opened, each call has its own, the one that is gone none, and the run has none.
    press(&mut w, &format!("run-{run}/summary"));
    for call in &calls[1..] {
        comes(&mut w, &format!("call-{call}:small-0"));
    }
    assert!(!has_key(&mut w.rt, &format!("call-{}:small-0", calls[0])));
    assert!(!has_key(&mut w.rt, &format!("run-{run}:small-0")));
    // An opened call has its picture whole, and no small one.
    press(&mut w, &format!("call-{}/summary", calls[1]));
    comes(&mut w, &format!("call-{}:picture-0", calls[1]));
    assert!(!has_key(&mut w.rt, &format!("call-{}:small-0", calls[1])));
    let whole = by_key(&mut w.rt, &format!("call-{}:picture-0", calls[1]));
    close(whole.w / whole.h, 1280.0 / 800.0, "the picture's own shape");
}

#[test]
fn a_shut_row_asks_only_for_the_pictures_it_has_and_keeps_them() {
    let (mut w, run, _) = browsed();
    // The run was open while the bot was at it, so it asked for all; each once.
    let mut all = asked(&w);
    all.sort();
    let mut once = all.clone();
    once.dedup();
    assert_eq!(all, once);
    // Pressed again, the bot that is open keeps its pictures.
    press(&mut w, "bot-b1");
    comes(&mut w, &format!("run-{run}:small-2"));
    // Opened anew, only the row's three are asked for.
    press(&mut w, "bot-b2");
    settle(&mut w.rt, |a| a.state.loaded && a.state.idle());
    rest(&mut w.rt);
    let before = asked(&w).len();
    press(&mut w, "bot-b1");
    comes(&mut w, &format!("run-{run}:small-2"));
    let mut again = asked(&w)[before..].to_vec();
    again.sort();
    assert_eq!(again, ["f2", "f3", "f4"]);
}

#[test]
fn a_picture_is_enlarged_and_the_arrows_go_to_the_others_of_its_row() {
    let (mut w, run, _) = browsed();
    press(&mut w, &format!("run-{run}:small-1"));
    comes(&mut w, "picture-large:picture");
    let place = |w: &mut World| texts(&mut w.rt).into_iter().find(|t| t.ends_with(" of 4"));
    // The one that is gone is passed over: four are left, and this is the third.
    assert_eq!(place(&mut w).as_deref(), Some("3 of 4"));
    let (panel, shown) = (
        by_key(&mut w.rt, "picture-large"),
        by_key(&mut w.rt, "picture-large:picture"),
    );
    close(
        shown.x - panel.x,
        panel.x + panel.w - shown.x - shown.w,
        "the room at the sides of the picture",
    );
    assert!(panel.y >= 0.0 && panel.y + panel.h <= 760.0, "{panel:?}");
    close(shown.w / shown.h, 1280.0 / 800.0, "the picture's own shape");
    w.rt.key_down(&KeyEvent::new("ArrowRight"));
    rest(&mut w.rt);
    assert_eq!(place(&mut w).as_deref(), Some("4 of 4"));
    // The end is the end.
    w.rt.key_down(&KeyEvent::new("ArrowRight"));
    rest(&mut w.rt);
    assert_eq!(place(&mut w).as_deref(), Some("4 of 4"));
    press(&mut w, "picture-large:before");
    assert_eq!(place(&mut w).as_deref(), Some("3 of 4"));
    w.rt.key_down(&KeyEvent::new("Escape"));
    rest(&mut w.rt);
    assert!(!has_key(&mut w.rt, "picture-large"));
}
