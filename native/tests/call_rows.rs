//! A call of Bate's tools reads the same whatever engine made it, and its opened row shows the
//! pictures of its result.

#![cfg(feature = "gui")]

mod support;

use native::app::{App, picture_now};
use native::bridge::Bridge;
use native::chat::{self, Entry, Item, Row};
use native::fixture::{Data, Fixture};
use native::window::settle;
use native::zone::Zone;
use serde_json::json;
use support::*;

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
    let call = 2;
    let key = format!("call-{call}/summary");
    if !w.rt.press_key(&key) {
        press(&mut w, &format!("run-{call}/summary"));
        press(&mut w, &key);
    }
    settle(&mut w.rt, |a| a.state.idle());
    w.rt.finish_rows();
    by_key(&mut w.rt, &format!("call-{call}:picture-0"));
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
    let key = format!("call-{call}/summary");
    if !w.rt.press_key(&key) {
        press(&mut w, &format!("run-{call}/summary"));
        press(&mut w, &key);
    }
    w.rt.finish_rows();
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
    w.rt.finish_rows();
    by_key(&mut w.rt, &found);
}
