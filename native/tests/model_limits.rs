//! A bot whose model takes no tools only talks: the message box says so where the model is
//! chosen, and one press from the other models.

#![cfg(feature = "gui")]

mod support;

use native::app::{App, picture_now};
use native::bridge::Bridge;
use native::fixture::{Data, Fixture};
use native::window::settle;
use native::zone::Zone;
use serde_json::json;
use support::*;

/// The window with the first bot open, its model `gemma`, lacking `lacks`.
fn window(lacks: &[&str]) -> World {
    let service = Fixture::start(Data::sample());
    let lacks = json!(lacks);
    service.change(|d| {
        for bot in &mut d.bots {
            bot["model"] = json!("gemma");
            bot["modelLacks"] = lacks.clone();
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
    World { rt, service }
}

#[test]
fn a_model_without_tools_is_marked_chat_only_where_the_model_is_chosen() {
    let mut w = window(&["tools"]);
    assert!(shows(&mut w.rt, "Chat only · gemma"));
    if let Some(dir) = std::env::var_os("BATE_PICS") {
        let image = w.rt.snapshot().expect("a picture");
        let path = std::path::Path::new(&dir).join("model-chat-only.png");
        std::fs::write(path, weft_gfx::encode_png(&image)).expect("written");
    }
    // The mark is the model's own button: a press gives the other models.
    press(&mut w, "model-chip");
    assert!(w.rt.state().popover.is_some());

    let mut w = window(&["images"]);
    assert!(shows(&mut w.rt, "No pictures · gemma"));
    let mut w = window(&[]);
    assert!(!shows(&mut w.rt, "Chat only · gemma"));
}
