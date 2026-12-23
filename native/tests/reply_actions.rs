//! What can be done with a reply is found without hunting: the newest one says it under itself.
#![cfg(feature = "gui")]

mod support;

use native::app::{App, picture_now};
use native::bridge::Bridge;
use native::fixture::{Data, Fixture};
use native::window::{rest, runtime, settle};
use native::zone::Zone;
use serde_json::json;
use support::*;

#[test]
fn the_newest_replys_actions_are_seen_without_pointing_at_it() {
    let mut data = Data::sample();
    let entries = [
        json!({"type": "prompt", "nonce": "a", "text": "First?"}),
        json!({"type": "text", "delta": "The first answer."}),
        json!({"type": "turn_end", "reason": "done"}),
        json!({"type": "prompt", "nonce": "b", "text": "Second?"}),
        json!({"type": "text", "delta": "The second answer."}),
        json!({"type": "turn_end", "reason": "done"}),
    ];
    let rows = entries
        .into_iter()
        .enumerate()
        .map(|(i, e)| json!({"seq": i + 1, "at": picture_now() - 60_000, "entry": e}))
        .collect();
    data.transcripts.insert("b6".into(), rows);
    let service = Fixture::start(data);
    let bridge = Bridge::start(service.socket().to_path_buf());
    let app = App::new(bridge, Zone::Fixed(0), Some(picture_now()), None);
    let mut rt = runtime(app, (1000.0, 700.0), 1.0, false);
    settle(&mut rt, |a| a.connected() && !a.state.bots.is_empty());
    rt.update(|app, _| app.open("b6"));
    settle(&mut rt, |a| {
        a.state.loaded && a.state.open.as_ref().is_some_and(|o| o.bot == "b6") && a.state.idle()
    });
    rest(&mut rt);

    let replies: Vec<i64> = rt
        .state()
        .shown
        .iter()
        .filter_map(|item| match item {
            native::chat::Shown::Item(native::chat::Item::Reply { id, .. }) => Some(*id),
            _ => None,
        })
        .collect();
    let [old, new] = replies[..] else {
        panic!("two replies, not {replies:?}");
    };
    let copy = |rt: &mut _, id| by_key(rt, &format!("copy-reply-{id}"));
    // Nobody points at the message: the newest reply's Copy is drawn all the same.
    let button = copy(&mut rt, new);
    let Some(ground) = pixel(&mut rt, button.x as usize, button.y as usize) else {
        return;
    };
    let drawn = (6..20).any(|dy| {
        (6..20).any(|dx| {
            pixel(&mut rt, button.x as usize + dx, button.y as usize + dy) != Some(ground)
        })
    });
    assert!(drawn, "the newest reply's Copy is not to be seen");
    let button = copy(&mut rt, old);
    let ground = pixel(&mut rt, button.x as usize, button.y as usize);
    let hidden = (6..20).all(|dy| {
        (6..20).all(|dx| pixel(&mut rt, button.x as usize + dx, button.y as usize + dy) == ground)
    });
    assert!(hidden, "an older reply's actions wait to be pointed at");
}
