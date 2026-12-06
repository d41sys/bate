//! Other devices on this network (`Devices.tsx`): the switch, where to go, the certificate, pairing,
//! and who is paired.

use crate::app::App;
use crate::forms::{self, Kind};
use crate::settings::{
    LAN, Section, controls_of, hint_spans, load_problem, loading, rich_setting, run_key,
    run_problem, small, with_error,
};
use crate::times;
use crate::tokens::*;
use serde::Deserialize;
use serde_json::json;
use weft::{Align, Color, El, Icon, col, el, icon, row};

type V = El<App>;

#[derive(Debug, Deserialize)]
struct Lan {
    on: bool,
    #[serde(default)]
    urls: Vec<String>,
    #[serde(default, rename = "tailscaleUrls")]
    tailscale_urls: Vec<String>,
    #[serde(default)]
    fingerprint: Option<String>,
    #[serde(default)]
    devices: Vec<Device>,
}

#[derive(Debug, Deserialize)]
struct Device {
    id: String,
    name: String,
    #[serde(rename = "lastSeen")]
    last_seen: i64,
}

#[derive(Debug, Deserialize)]
struct Code {
    code: String,
    #[serde(rename = "expiresAt")]
    expires_at: i64,
    #[serde(default)]
    url: Option<String>,
}

const SWITCH: &str = "settings-lan";

/// Where the pairing code is kept: the key changes when the network is opened or closed, so that
/// a code of before is not shown.
fn pair_key(app: &App) -> String {
    run_key(&format!("pair:{}", app.settings.pairing))
}

/// How many seconds the pairing code has left at the window's now.
fn seconds_left(code: &Code, now: i64) -> i64 {
    (code.expires_at.saturating_sub(now) as f64 / 1000.0)
        .round()
        .max(0.0) as i64
}

/// `<code>` for each address, a space after each.
fn urls(k: &Tokens, list: &[String]) -> V {
    let parts: Vec<(bool, String)> = list.iter().map(|u| (true, format!("{u} "))).collect();
    let parts: Vec<(bool, &str)> = parts.iter().map(|(c, s)| (*c, s.as_str())).collect();
    hint_spans(k, &parts)
}

/// The "Other devices" group, and the "Paired devices" group after it when there is one.
pub fn groups(app: &App, k: &Tokens) -> Vec<V> {
    let lan = app.state.pages.value::<Lan>(LAN);
    let mut rows = Vec::new();
    rows.extend(loading(app, k, LAN));
    rows.extend(load_problem(app, k, LAN));
    if let Some(lan) = &lan {
        let on = lan.on;
        rows.push(with_error(
            app,
            k,
            forms::setting(
                k,
                "Let devices on this network open Bate",
                None,
                controls_of(
                    app,
                    k,
                    &run_key("lan"),
                    vec![forms::bare_switch(
                        k,
                        SWITCH,
                        "Let devices on this network open Bate",
                        on,
                        true,
                        move |app: &mut App| {
                            app.settings.pairing += 1;
                            app.run(&run_key("lan"), "set_lan", json!({"on": !on}), &[LAN]);
                        },
                    )],
                ),
            ),
            &run_key("lan"),
        ));
    }
    if let Some(lan) = lan.as_ref().filter(|lan| lan.on) {
        rows.push(if lan.urls.is_empty() {
            forms::setting(
                k,
                "Open on the other device",
                Some("This Mac is on no network."),
                weft::el(),
            )
        } else {
            rich_setting(
                k,
                "Open on the other device",
                urls(k, &lan.urls),
                weft::el(),
            )
        });
        if !lan.tailscale_urls.is_empty() {
            rows.push(rich_setting(
                k,
                "From anywhere on your Tailscale network",
                urls(k, &lan.tailscale_urls),
                weft::el(),
            ));
        }
        if let Some(print) = lan.fingerprint.as_deref().filter(|p| !p.is_empty()) {
            rows.push(forms::setting_wide(
                k,
                "Certificate fingerprint (SHA-256)",
                Some("The browser warns about the certificate. Go on only if it shows this."),
                forms::code(k, "fingerprint", print),
            ));
        }
        let key = pair_key(app);
        let code = app
            .state
            .pages
            .saves
            .output(&key)
            .and_then(|out| serde_json::from_value::<Code>(out.clone()).ok());
        match code.map(|c| (seconds_left(&c, app.now), c)) {
            Some((left, code)) if left > 0 => {
                let pair_url = code.url.clone().or_else(|| {
                    lan.tailscale_urls
                        .first()
                        .or_else(|| lan.urls.first())
                        .map(|base| format!("{base}?pair={}", code.code))
                });
                let qr = pair_url
                    .as_deref()
                    .and_then(proto::qr::encode)
                    .and_then(|q| {
                        Icon::from_svg(&format!("pair-qr-{}", code.code), &q.to_svg()).ok()
                    });
                let body = match qr {
                    Some(qr_icon) => row()
                        .gap(SPACE_3)
                        .align(Align::Start)
                        .child(
                            col()
                                .grow(1.0)
                                .child(forms::code(k, "pair-code", &code.code)),
                        )
                        .child(
                            el().key("pair-qr")
                                .w(148.0)
                                .h(148.0)
                                .shrink(0.0)
                                .radius(RADIUS_L)
                                .fill(Color::WHITE)
                                .border(1.0, k.border)
                                .child(icon(qr_icon).size(146.0).color(Color::BLACK).el()),
                        ),
                    None => forms::code(k, "pair-code", &code.code),
                };
                rows.push(forms::setting_wide(
                    k,
                    &format!(
                        "Enter this code on the other device ({}:{:02} left)",
                        left / 60,
                        left % 60
                    ),
                    pair_url
                        .as_ref()
                        .map(|_| "Or scan the QR code with your phone to open Bate and fill in the code."),
                    body,
                ));
            }
            _ => rows.push(forms::setting(
                k,
                "Pairing",
                Some("Shows a code to enter on the other device."),
                small(k, "settings-pair", "Pair a device", Kind::Fill, true).on_press(
                    move |app: &mut App| {
                        let key = pair_key(app);
                        app.run(&key, "pair_device", json!({}), &[]);
                    },
                ),
            )),
        }
        rows.extend(run_problem(app, k, &key));
    }
    let mut out = vec![forms::group(
        k,
        Section::Devices.id(),
        Section::Devices.title(),
        rows,
    )];
    if let Some(lan) = lan.filter(|lan| !lan.devices.is_empty()) {
        let mut rows: Vec<V> = lan
            .devices
            .iter()
            .map(|d| {
                let id = d.id.clone();
                forms::setting(
                    k,
                    &d.name,
                    Some(&format!(
                        "Last seen {}",
                        times::day_time(&app.zone, d.last_seen, app.now)
                    )),
                    small(
                        k,
                        &format!("settings-remove-device-{}", d.id),
                        "Remove",
                        Kind::Fill,
                        true,
                    )
                    .label(format!("Remove {}", d.name))
                    .on_press(move |app: &mut App| {
                        app.run(
                            &run_key("remove-device"),
                            "remove_device",
                            json!({"device": id}),
                            &[LAN],
                        );
                    }),
                )
            })
            .collect();
        rows.extend(run_problem(app, k, &run_key("remove-device")));
        out.push(forms::group(k, "paired", "Paired devices", rows));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code_expiring_at(expires_at: i64) -> Code {
        Code {
            code: "123456".to_owned(),
            expires_at,
            url: None,
        }
    }

    #[test]
    fn seconds_left_saturates_on_extreme_timestamps() {
        assert_eq!(seconds_left(&code_expiring_at(i64::MIN), i64::MAX), 0);
        assert!(seconds_left(&code_expiring_at(i64::MAX), i64::MIN) > 0);
        assert_eq!(seconds_left(&code_expiring_at(10_000), 5_000), 5);
        assert_eq!(seconds_left(&code_expiring_at(5_000), 10_000), 0);
    }
}
