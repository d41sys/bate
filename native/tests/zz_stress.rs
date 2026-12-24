#![cfg(feature = "gui")]
mod support;
use native::app::{App, picture_now};
use native::bridge::Bridge;
use native::fixture::{Data, Fixture};
use native::window::{rest, runtime, settle};
use native::zone::Zone;
use serde_json::json;
use support::*;

const LONG: &str = "Quarterly orchard irrigation and frost-protection digest for the north slope, with every exception spelled out";

fn up(dark: bool, width: f32, prep: impl Fn(&Fixture)) -> World {
    let service = Fixture::start(Data::sample());
    prep(&service);
    let app = App::new(Bridge::start(service.socket().to_path_buf()), Zone::Fixed(0), Some(picture_now()), None);
    let mut rt = runtime(app, (width, 760.0), 1.0, dark);
    settle(&mut rt, |a| a.connected() && !a.state.bots.is_empty() && a.state.loaded);
    World { rt, service }
}

fn shot(w: &mut World, name: &str) {
    for _ in 0..200 {
        std::thread::sleep(std::time::Duration::from_millis(2));
        rest(&mut w.rt);
    }
    let shot = w.rt.snapshot().unwrap();
    let (wide, high) = shot.dimensions();
    let mut raw = format!("{wide} {high}\n").into_bytes();
    raw.extend_from_slice(shot.as_raw());
    std::fs::write(format!("/tmp/ui-pass-pics/after/stress-{name}.raw"), raw).unwrap();
}

#[test]
fn stress() {
    let routines = json!({"routines": (0..9).map(|n| json!({
        "id": format!("r{n}"), "name": if n == 0 { LONG.to_owned() } else { format!("Routine {n}") },
        "prompt": "Look.", "enabled": n % 2 == 0, "schedule": {"every": 1, "unit": "day", "time": "08:00"},
        "lastRun": {"atMs": 1_700_000_000_000i64, "outcome": "failed", "runId": "1",
            "error": "The model server refused the request: the account has no credit left, add some and run it again."}
    })).collect::<Vec<_>>()});
    for (dark, width, tag) in [(false, 840.0, "840-light"), (true, 1280.0, "1280-dark")] {
        for (name, answer) in [("routines-many", Some(routines.clone())), ("routines-loading", None), ("routines-error", Some(json!(null)))] {
            let mut w = up(dark, width, |s| match &answer {
                None => { s.hold("list_routines"); }
                Some(v) if v.is_null() => s.refuse("list_routines", "failed", "the routines file could not be read"),
                Some(v) => s.answer("list_routines", v.clone()),
            });
            press(&mut w, "bot-b1");
            press(&mut w, "page-menu-list:1");
            shot(&mut w, &format!("{name}-{tag}"));
            if name == "routines-many" {
                press(&mut w, "routines-new");
                shot(&mut w, &format!("routine-new-{tag}"));
                press(&mut w, "routines:dialog:more/summary");
                shot(&mut w, &format!("routine-more-{tag}"));
            }
        }
        let mut w = up(dark, width, |s| s.answer("list_today", json!({"briefs": [], "runs": [], "spend": []})));
        press(&mut w, "today");
        shot(&mut w, &format!("today-empty-{tag}"));
        let mut w = up(dark, width, |s| s.refuse("list_today", "failed", "today could not be read"));
        press(&mut w, "today");
        shot(&mut w, &format!("today-error-{tag}"));
        let mut w = up(dark, width, |_| {});
        press(&mut w, "bot-b1");
        press(&mut w, "page-menu-list:4");
        shot(&mut w, &format!("botsettings-{tag}"));
        press(&mut w, "bot-settings-jump-engine");
        shot(&mut w, &format!("botsettings-engine-{tag}"));
        press(&mut w, "settings");
        press(&mut w, "settings-nav-general");
        shot(&mut w, &format!("settings-general-{tag}"));
    }
}
