//! Pictures in the made-up world (`--pictures`): Wren made one, Sedge made two and a third whose
//! file is gone, and Moss was refused one.

use crate::fixture::{Fixture, Reply};
use crate::projects_made_up::PEARS_DRAWN;
use serde_json::{Value, json};

const GONE: &str = "pictures/picture-2026-03-02-0000000c.png";

fn asked(nonce: &str, text: &str) -> Vec<Value> {
    vec![
        json!({"type": "prompt", "nonce": nonce, "text": text}),
        json!({"type": "turn_start", "nonce": nonce}),
    ]
}

fn made(call: &str, prompt: &str, path: &str) -> Vec<Value> {
    vec![
        json!({"type": "tool_start", "call": call, "tool": "make_picture", "args": {"prompt": prompt}}),
        json!({"type": "picture", "call": call, "path": path, "mime": "image/png", "width": 960,
            "height": 600, "bytes": PEARS_DRAWN.len()}),
        json!({"type": "tool_end", "call": call, "output": format!("Made {path}."), "isError": false}),
    ]
}

pub fn install(service: &Fixture) {
    let done = || vec![json!({"type": "turn_end", "reason": "done"})];
    let says = |words: &str| vec![json!({"type": "text", "delta": words})];
    let one = "pictures/picture-2026-03-02-0000000a.png";
    let talks = [
        (
            "b5",
            [
                asked("n-p1", "Draw a chart of the pears we picked each week."),
                made(
                    "p1",
                    "Pears picked, baskets a week, green bars on white",
                    one,
                ),
                says(
                    "The best week was the one of 21 September. Tell me if you want other colours.",
                ),
                done(),
            ]
            .concat(),
        ),
        (
            "b6",
            [
                asked("n-p2", "Draw the harvest three ways."),
                made("p2", "Pears picked, green bars", one),
                made(
                    "p3",
                    "Pears picked, for a slide",
                    "pictures/picture-2026-03-02-0000000b.png",
                ),
                made("p4", "Pears picked, in ink", GONE),
                done(),
            ]
            .concat(),
        ),
        (
            "b4",
            [
                asked("n-p3", "Draw the harbor at night."),
                vec![
                    json!({"type": "tool_start", "call": "p5", "tool": "make_picture",
                        "args": {"prompt": "The harbor at night"}}),
                    json!({"type": "tool_end", "call": "p5", "isError": true,
                        "output": "ChatGPT did not make the picture."}),
                ],
                done(),
            ]
            .concat(),
        ),
    ];
    service.change(|data| {
        for (bot, entries) in talks {
            let rows = crate::fixture::numbered(entries, crate::app::picture_now());
            data.transcripts.insert(bot.into(), rows);
        }
    });
    service.answer_with("get_picture", |_, request| {
        // No bytes: the window says that it cannot be shown.
        let data = if request["path"] == GONE {
            Value::Null
        } else {
            json!(proto::base64::encode(PEARS_DRAWN))
        };
        Reply::from(json!({"mime": "image/png", "data": data}))
    });
}
