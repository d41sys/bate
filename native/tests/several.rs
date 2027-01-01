//! One question to several bots, through the window and the made-up service.

#![cfg(feature = "gui")]

mod support;

use native::app::Screen;
use native::window::{picture_ready, rest, settle};
use serde_json::{Value, json};
use support::*;

fn pages(w: &mut World) {
    settle(&mut w.rt, picture_ready);
    rest(&mut w.rt);
}

/// An entry of the chat made for `bot`.
fn say(w: &mut World, bot: &str, seq: i64, entry: Value) {
    let line = json!({"type": "transcript", "bot": bot, "conversation": format!("new-{bot}"),
        "seq": seq, "at": seq, "entry": entry});
    w.rt.update(|app, _| drop(app.state.line(&line.to_string())));
}

fn nonce_of(sent: &[Value], bot: &str) -> Value {
    sent.iter().find(|p| p["bot"] == *bot).unwrap()["nonce"].clone()
}

#[test]
fn each_ticked_bot_answers_in_its_own_column_and_a_stop_or_a_failure_is_its_own() {
    let mut w = opened("b1");
    let bots: Vec<String> = (w.rt.state().state.bots.iter())
        .map(|bot| bot.id.clone())
        .collect();
    assert!(bots.len() >= 4, "{bots:?}");
    let (a, b, c, paused) = (&bots[0], &bots[1], &bots[2], &bots[3]);
    w.rt.update(|app, _| {
        for bot in &mut app.state.bots {
            bot.paused = bot.id == bots[3];
        }
        app.go(Screen::Several);
    });
    w.service.answer_with("new_conversation", |_, request| {
        let bot = request["bot"].as_str().unwrap();
        json!({"conversation": format!("new-{bot}"), "ephemeral": false})
    });
    w.service.answer("prompt", json!({}));
    w.service.answer("abort", json!({}));
    pages(&mut w);
    for bot in [a, b, c] {
        press(&mut w, &format!("several-bot-{bot}"));
    }
    w.rt.press_key(&format!("several-bot-{paused}"));
    type_into(&mut w, "several:text", "Which is the longest river?");
    press(&mut w, "several-go");
    pages(&mut w);

    let sent = requests_of(&w.service, "prompt");
    let to: Vec<(&str, &str)> = (sent.iter())
        .map(|p| {
            assert_eq!(p["text"], "Which is the longest river?");
            (
                p["bot"].as_str().unwrap(),
                p["conversation"].as_str().unwrap(),
            )
        })
        .collect();
    let own = |bot: &str| format!("new-{bot}");
    assert_eq!(
        to,
        [(a.as_str(), own(a).as_str()), (b, &own(b)), (c, &own(c))],
        "one chat for each bot that can answer"
    );

    for (bot, at, river) in [(a, 9001, "The Nile."), (b, 9101, "The Amazon.")] {
        let nonce = nonce_of(&sent, bot);
        say(
            &mut w,
            bot,
            at,
            json!({"type": "prompt", "nonce": nonce, "text": "Which?"}),
        );
        say(
            &mut w,
            bot,
            at + 1,
            json!({"type": "turn_start", "nonce": nonce}),
        );
        say(&mut w, bot, at + 2, json!({"type": "text", "delta": river}));
    }
    let answer = |w: &World, at: usize| -> Vec<String> {
        (w.rt.state().state.several[at].items().iter())
            .filter_map(|item| match item {
                native::chat::Item::Reply { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    };
    assert_eq!(answer(&w, 0), ["The Nile."]);
    assert_eq!(answer(&w, 1), ["The Amazon."]);
    w.rt.frame();
    press(&mut w, &format!("several-stop-{b}"));
    let stopped = requests_of(&w.service, "abort");
    assert_eq!(stopped.len(), 1);
    assert_eq!(stopped[0]["bot"], **b);
    say(
        &mut w,
        b,
        9104,
        json!({"type": "turn_end", "reason": "aborted"}),
    );
    let all = &w.rt.state().state.several;
    assert!(all[0].running() && !all[1].running());

    // One that fails says why, and the first goes on.
    say(
        &mut w,
        c,
        9201,
        json!({"type": "prompt", "nonce": nonce_of(&sent, c), "text": "Which?"}),
    );
    let why = "the key is not right";
    say(
        &mut w,
        c,
        9202,
        json!({"type": "turn_end", "reason": "error", "error": why}),
    );
    w.rt.frame();
    assert!(shows(&mut w.rt, "The reply failed: the key is not right"));
    assert!(w.rt.state().state.several[0].running());
    // The open chat of the first bot is another one: nothing of this came into it.
    let here = format!("{:?}", w.rt.state().state.items);
    assert!(!here.contains("The Nile."));
}
