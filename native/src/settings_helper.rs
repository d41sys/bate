//! Bate Helper (`Helper.tsx`): the app that holds the macOS permissions for seeing and controlling
//! other apps, and the three panes of System Settings where they are given.

use crate::app::App;
use crate::forms::{self, Kind};
use crate::settings::{HELPER, Section, load_problem, loading, run_key, small, spans, with_error};
use crate::tokens::*;
use serde::Deserialize;
use serde_json::json;
use weft::El;

type V = El<App>;

#[derive(Debug, Deserialize)]
pub struct Helper {
    pub installed: bool,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub accessibility: Option<bool>,
    #[serde(default, rename = "screenRecording")]
    pub screen_recording: Option<bool>,
    #[serde(default, rename = "fullDiskAccess")]
    pub full_disk_access: Option<bool>,
}

/// Whether Bate Helper is installed; none until the service has said.
pub fn installed(app: &App) -> Option<bool> {
    app.state.pages.value::<Helper>(HELPER).map(|h| h.installed)
}

/// Unknown until the helper runs: it starts when a bot first uses it, or when a button is pressed.
fn state(granted: Option<bool>) -> &'static str {
    match granted {
        None => "Not known yet",
        Some(true) => "Allowed",
        Some(false) => "Not allowed",
    }
}

pub fn group(app: &App, k: &Tokens) -> V {
    let mut rows = Vec::new();
    rows.extend(loading(app, k, HELPER));
    rows.extend(load_problem(app, k, HELPER));
    if let Some(helper) = app.state.pages.value::<Helper>(HELPER) {
        if !helper.installed {
            rows.push(
                spans(
                    k,
                    &[
                        (
                            false,
                            "Bots cannot see or control other apps until Bate Helper is installed at ",
                        ),
                        (true, &helper.path),
                        (false, ". Build it with "),
                        (true, "helper/bundle.sh"),
                        (false, "."),
                    ],
                    SIZE_UI,
                    LEADING,
                    k.fg,
                )
                .pad_xy(0.0, SPACE_2),
            );
        } else {
            let panes = [
                (
                    "accessibility",
                    "Accessibility",
                    "Read and control other apps",
                    helper.accessibility,
                ),
                (
                    "screen_recording",
                    "Screen Recording",
                    "Pictures of windows",
                    helper.screen_recording,
                ),
                (
                    "full_disk_access",
                    "Full Disk Access",
                    "Read your Messages history",
                    helper.full_disk_access,
                ),
            ];
            for (pane, name, what, granted) in panes {
                let extra = if pane == "full_disk_access" && granted == Some(false) {
                    ". If Bate Helper is not listed there, add it with the + button."
                } else {
                    ""
                };
                let key = run_key(pane);
                rows.push(with_error(
                    app,
                    k,
                    forms::setting(
                        k,
                        name,
                        Some(&format!("{what}: {}{extra}", state(granted))),
                        small(
                            k,
                            &format!("settings-open-{pane}"),
                            "Open System Settings",
                            Kind::Fill,
                            true,
                        )
                        .label(format!("Open System Settings: {name}"))
                        .on_press({
                            let key = key.clone();
                            move |app: &mut App| {
                                app.run(&key, "open_helper_settings", json!({"pane": pane}), &[]);
                            }
                        }),
                    ),
                    &key,
                ));
            }
        }
    }
    forms::group(k, Section::Helper.id(), Section::Helper.title(), rows)
}
