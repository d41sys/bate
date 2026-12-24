//! A bot on an installed agent is given a model from the list its agent reports.

#![cfg(feature = "gui")]

mod support;

use native::app::{App, picture_now};
use native::bridge::Bridge;
use native::fixture::{Data, Fixture};
use native::window::settle;
use native::zone::Zone;
use serde_json::json;
use support::*;

#[test]
fn the_chip_of_a_bot_on_claude_offers_the_models_claude_reports() {
    let service = Fixture::start(Data::sample());
    service.change(|d| {
        for bot in &mut d.bots {
            bot.as_object_mut().expect("a bot").remove("model");
            bot["agent"] = json!(["claude-agent-acp"]);
            bot["agentModels"] = json!({
                "models": [{"value": "opus", "name": "Opus 5.6"}, {"value": "haiku", "name": "Haiku 5.5"}],
                "model": "opus",
                "efforts": [{"value": "default", "name": "Default"}, {"value": "low", "name": "Low"}],
                "effort": "default",
            });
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

    assert!(shows(&mut w.rt, "Opus 5.6"), "the model Claude is on");
    press(&mut w, "model-chip");
    assert!(!has_key(&mut w.rt, "model-default"), "Claude has its own");
    assert!(shows(&mut w.rt, "Haiku 5.5"));
    assert!(has_key(&mut w.rt, "effort"), "the levels of this model");
    press(&mut w, "model-haiku");
    let set = sent(&w, |r| r["type"] == "set_model");
    assert_eq!(
        (&set["model"], &set["effort"]),
        (&json!("haiku"), &json!(null))
    );
}

#[test]
fn a_model_without_thinking_levels_has_no_thinking_list() {
    let service = Fixture::start(Data::sample());
    service.change(|d| {
        for bot in &mut d.bots {
            bot["agent"] = json!(["claude-agent-acp"]);
            bot["agentModels"] = json!({
                "models": [{"value": "haiku", "name": "Haiku 5.5"}],
                "model": "haiku",
                "efforts": [],
            });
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
    press(&mut w, "model-chip");
    assert!(!has_key(&mut w.rt, "effort"));
}
