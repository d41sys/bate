//! General: whether the Mac is kept awake for bots and routines, and what that cannot do.

use crate::app::App;
use crate::forms;
use crate::settings::{Section, controls_of, loading, run_key, with_error};
use crate::tokens::*;
use serde::Deserialize;
use serde_json::json;
use weft::El;

type V = El<App>;

/// What the service says of the setting (`get_awake`).
pub const AWAKE: &str = "settings:awake";

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Awake {
    enabled: bool,
    on_battery: bool,
    holding: bool,
}

fn set(app: &mut App, what: &str, enabled: bool, on_battery: bool) {
    app.run(
        &run_key(what),
        "set_awake",
        json!({"enabled": enabled, "onBattery": on_battery}),
        &[AWAKE],
    );
}

pub fn group(app: &App, k: &Tokens) -> V {
    let pages = &app.state.pages;
    let mut rows = Vec::new();
    rows.extend(loading(app, k, AWAKE));
    rows.extend(pages.error(AWAKE).map(|why| forms::error(k, why)));
    if let Some(awake) = pages.value::<Awake>(AWAKE) {
        // Each switch sends both: a second press before the first is known would undo it.
        let busy = |what| pages.saves.busy(&run_key(what));
        let able = !busy("awake") && !busy("awake-battery");
        let keep = forms::setting(
            k,
            "Keep this Mac awake",
            Some(
                "While a bot works, or a routine is due within 30 minutes. A routine or a watch that runs every 30 minutes or less keeps it awake only while a bot works, not in between. The display still sleeps as you have set it.",
            ),
            controls_of(
                app,
                k,
                &run_key("awake"),
                vec![forms::bare_switch(
                    k,
                    "settings-awake",
                    "Keep this Mac awake",
                    awake.enabled,
                    able,
                    move |app: &mut App| set(app, "awake", !awake.enabled, awake.on_battery),
                )],
            ),
        );
        rows.push(with_error(app, k, keep, &run_key("awake")));
        let battery = forms::setting(
            k,
            "Also on battery",
            Some("Off: on battery the Mac sleeps as it is set to."),
            controls_of(
                app,
                k,
                &run_key("awake-battery"),
                vec![forms::bare_switch(
                    k,
                    "settings-awake-battery",
                    "Also on battery",
                    awake.on_battery,
                    awake.enabled && able,
                    move |app: &mut App| {
                        set(app, "awake-battery", awake.enabled, !awake.on_battery)
                    },
                )],
            ),
        );
        rows.push(with_error(app, k, battery, &run_key("awake-battery")));
        if awake.holding {
            rows.push(forms::note(k, "Holding this Mac awake now."));
        }
        rows.push(forms::note(
            k,
            "A closed lid, or choosing Sleep, still puts the Mac to sleep, and Bate cannot wake a Mac that sleeps. Your energy settings are not changed.",
        ));
    }
    forms::group(k, Section::General.id(), Section::General.title(), rows)
}
