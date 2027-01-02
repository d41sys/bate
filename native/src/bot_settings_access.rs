//! `Files and network` (the whole disk, the hosts commands may reach, the web search) and
//! `Browser` (`set_disk_access`, `set_network`, `set_bot`, `hand_back_browser`).

use crate::app::App;
use crate::bot_settings::EXTRA_FOLDER_PANEL;
use crate::bot_settings_rows::{Ctx, Hint, Place, key, row_of, run, saved_by, switch_row};
use crate::controls::{self, mono};
use crate::forms::{self, Kind};
use crate::state::ExtraFolder;
use crate::tokens::*;
use proto::sources::Searcher;
use serde_json::json;
use weft::{Align, El, OpenOptions, col, row, text};

type V = El<App>;

/// What the hosts' box says under its title (`network.ts`).
pub(crate) const HOSTS_HINT: &str = "One host per line: example.com, *.example.com (its subdomains), 10.0.0.5:8080. Without a port, 80 and 443.";

/// The hosts typed one per line (or separated by commas or spaces), without the empty ones.
pub fn host_lines(text: &str) -> Vec<&str> {
    text.split(|c: char| c.is_whitespace() || c == ',')
        .filter(|h| !h.is_empty())
        .collect()
}

/// What the hosts' box shows: what is typed, else the bot's hosts, one to a line.
fn hosts_typed(app: &App, bot: &crate::state::Bot) -> String {
    let saved = bot.network.clone().unwrap_or_default().join("\n");
    app.forms.value(&key(&bot.id, "hosts"), &saved).to_owned()
}

/// Save hosts.
fn save_hosts(app: &mut App) {
    let Some(bot) = app.bot().cloned() else {
        return;
    };
    let typed = hosts_typed(app, &bot);
    let hosts: Vec<&str> = host_lines(&typed);
    app.forms.send(&[&key(&bot.id, "hosts")]);
    run(
        app,
        &bot.id,
        "hosts",
        "set_network",
        json!({"bot": bot.id, "hosts": hosts}),
    );
}

/// Sends an updated `extraFolders` list via `set_bot`.
fn save_extra_folders(app: &mut App, bot_id: &str, folders: &[ExtraFolder]) {
    run(
        app,
        bot_id,
        "extra-folders",
        "set_bot",
        json!({"bot": bot_id, "extraFolders": folders}),
    );
}

/// Appends the typed extra folder path with the current Read-only toggle state.
fn add_extra_folder(app: &mut App) {
    let Some(bot) = app.bot().cloned() else {
        return;
    };
    let path_key = key(&bot.id, "extra-folder-path");
    let path = app.forms.value(&path_key, "").trim().to_owned();
    if path.is_empty() {
        return;
    }
    let mut next = bot.extra_folders.unwrap_or_default();
    next.push(ExtraFolder {
        path,
        read_only: !app.bot_settings.extra_folder_writable,
        ..Default::default()
    });
    app.forms.send(&[&path_key]);
    save_extra_folders(app, &bot.id, &next);
}

/// Removes the extra folder at `index`.
fn remove_extra_folder(app: &mut App, index: usize) {
    let Some(bot) = app.bot().cloned() else {
        return;
    };
    let mut next = bot.extra_folders.unwrap_or_default();
    if index >= next.len() {
        return;
    }
    next.remove(index);
    save_extra_folders(app, &bot.id, &next);
}

/// Renders the extra mounted folders list and add-folder controls beside the disk/sandbox setting.
fn extra_folders_rows(cx: Ctx<'_>) -> Vec<V> {
    let Some(folders) = cx.bot.extra_folders.as_deref() else {
        return Vec::new();
    };
    let k = cx.k;
    let bot = cx.bot;
    let enabled = !bot.whole_disk;
    let hint = if bot.whole_disk {
        "Needs the folder limit: turn off the whole disk first."
    } else {
        "Additional host folders this bot may reach inside its folder limit. Changes apply on the next turn."
    };
    let typed = cx.typed("extra-folder-path", "");
    let read_only = !cx.app.bot_settings.extra_folder_writable;
    // The whole list is sent: a second change before the first is known would undo it.
    let free = !cx.app.state.pages.saves.busy(&cx.key("extra-folders"));
    let can_add = enabled && free && !typed.trim().is_empty();

    let mut content = col().gap(SPACE_2);
    for (idx, folder) in folders.iter().enumerate() {
        let badge = if folder.read_only {
            crate::controls::tag(k, "Read-only", weft_kit::Tone::Neutral)
        } else {
            crate::controls::tag(k, "Read & write", weft_kit::Tone::Warning)
        };
        let remove = forms::action(
            k,
            cx.key(&format!("extra-folder-remove-{idx}")),
            "Remove",
            Kind::Danger,
            true,
            free,
        )
        .on_press(move |app: &mut App| remove_extra_folder(app, idx));
        content = content.child(
            row()
                .min_h(ROW_H)
                .gap(SPACE_2)
                .align(Align::Center)
                .child(
                    mono(&folder.path, SIZE_SMALL, LEADING_SMALL, k.fg)
                        .w(0.0)
                        .grow(1.0),
                )
                .child(badge)
                .child(remove),
        );
        if !folder.read_only && !folder.protected.is_empty() {
            content = content.child(
                text("Git hooks and shell settings in this folder stay read-only.")
                    .font_size(SIZE_SMALL)
                    .line_height(LEADING_SMALL)
                    .color(k.fg_muted),
            );
        }
    }

    let path_input = forms::field(
        cx.app,
        k,
        &cx.key("extra-folder-path"),
        "Extra folder path",
        "",
    )
    .placeholder("Pick a folder, or type its full path")
    .build(cx.ui)
    .w(0.0)
    .grow(1.0);
    let pick_btn = forms::action(
        k,
        cx.key("extra-folder-pick"),
        "Choose folder…",
        Kind::Fill,
        false,
        enabled,
    )
    .on_press_with(|_, act| {
        act.open_panel(
            EXTRA_FOLDER_PANEL,
            OpenOptions::new().directories(true).title("Choose folder"),
        )
    });
    let input_row = row()
        .gap(SPACE_2)
        .align(Align::Center)
        .child(path_input)
        .child(pick_btn);

    let ro_switch = forms::switch(
        k,
        cx.key("extra-folder-ro"),
        "Read-only",
        read_only,
        enabled,
        |app: &mut App| {
            app.bot_settings.extra_folder_writable = !app.bot_settings.extra_folder_writable;
        },
    );
    let add_btn = forms::action(
        k,
        cx.key("extra-folder-add"),
        "Add folder",
        Kind::Fill,
        false,
        can_add,
    )
    .on_press(|app: &mut App| add_extra_folder(app));

    let mut actions_row = row()
        .gap(SPACE_3)
        .align(Align::Center)
        .child(ro_switch)
        .child(add_btn);
    if let Some(saved) = saved_by(cx, "extra-folders") {
        actions_row = actions_row.child(saved);
    }

    content = content.child(input_row).child(actions_row);

    vec![
        row_of(cx, "Extra folders")
            .hint(hint)
            .place(Place::Under)
            .failing("extra-folders")
            .control(content),
    ]
}

/// `Files and network`.
pub fn files_and_network(cx: Ctx<'_>) -> V {
    let k = cx.k;
    let bot = cx.bot;
    let limited = bot.network.is_some();
    let mut rows: Vec<V> = Vec::new();

    let (id, whole) = (bot.id.clone(), bot.whole_disk);
    rows.push(switch_row(
        cx,
        "disk",
        "Whole disk (otherwise only the bot's folder)",
        limited.then_some("Off while commands reach only some hosts."),
        whole,
        !limited,
        move |app| {
            run(
                app,
                &id,
                "disk",
                "set_disk_access",
                json!({"bot": id, "wholeDisk": !whole}),
            )
        },
    ));

    rows.extend(extra_folders_rows(cx));

    let (id, hosts) = (bot.id.clone(), hosts_typed(cx.app, bot));
    rows.push(switch_row(
        cx,
        "network",
        "Commands reach only these hosts (otherwise any host)",
        bot.whole_disk
            .then_some("Needs the folder limit: turn off the whole disk first."),
        limited,
        !bot.whole_disk,
        move |app| {
            let hosts = if limited {
                json!(null)
            } else {
                json!(host_lines(&hosts))
            };
            run(
                app,
                &id,
                "network",
                "set_network",
                json!({"bot": id, "hosts": hosts}),
            )
        },
    ));

    if limited {
        let area = forms::area(
            cx.app,
            k,
            &cx.key("hosts"),
            "Hosts",
            &bot.network.clone().unwrap_or_default().join("\n"),
            4,
        )
        .placeholder("example.com")
        .build(cx.ui);
        rows.push(
            row_of(cx, "Hosts")
                .hint(Hint::Plain(format!("{HOSTS_HINT} The hosts of the bot's project are added. A tool that ignores the proxy Bate sets cannot connect. The bot's model is reached as before. Needs the folder limit (not the whole disk).")))
                .place(Place::Under)
                .failing("hosts")
                .control(area),
        );
        let mut buttons = vec![
            forms::action(
                k,
                cx.key("save-hosts"),
                "Save hosts",
                Kind::Primary,
                false,
                true,
            )
            .on_press(|app: &mut App| save_hosts(app)),
        ];
        buttons.extend(saved_by(cx, "hosts"));
        rows.push(forms::actions(buttons).pad_xy(0.0, SPACE_2));
    }

    let searcher = bot.searcher;
    // An installed agent has tools of its own.
    if searcher == Searcher::Nobody {
        return forms::group(k, "files", "Files and network", rows);
    }
    let on_plan = searcher == Searcher::Provider;
    let search_hint = match on_plan {
        _ if limited => "Off while commands reach only some hosts.",
        true => "The search runs at ChatGPT.",
        false => {
            "Bate asks exa.ai. It sees what the bot looks for, may keep it, and may train on it. Free, up to a limit it does not publish."
        }
    };
    let (id, on) = (bot.id.clone(), bot.web_search && !limited);
    rows.push(switch_row(
        cx,
        "search",
        "Search the web",
        Some(search_hint),
        on,
        !limited,
        move |app| {
            run(
                app,
                &id,
                "search",
                "set_bot",
                json!({"bot": id, "webSearch": !on}),
            )
        },
    ));
    // The provider makes them as it searches; the model server makes them for the engine, which
    // no network limit stops.
    let (off, pictures_hint) = match on_plan {
        false => (
            false,
            "Made by the model server, with the picture model named in Settings, Models.",
        ),
        true if limited => (true, "Off while commands reach only some hosts."),
        true => (
            false,
            "Made at ChatGPT. They count in your plan, not in this bot's limits.",
        ),
    };
    let (id, on) = (bot.id.clone(), bot.make_pictures && !off);
    rows.push(switch_row(
        cx,
        "pictures",
        "Make pictures",
        Some(pictures_hint),
        on,
        !off,
        move |app| {
            run(
                app,
                &id,
                "pictures",
                "set_bot",
                json!({"bot": id, "makePictures": !on}),
            )
        },
    ));
    forms::group(k, "files", "Files and network", rows)
}

/// `Browser`: profile selector (when the service reports `browserProfile`) and hand-back while the
/// person has the bot's browser.
pub fn browser(cx: Ctx<'_>) -> Option<V> {
    let mut rows: Vec<V> = Vec::new();
    if let Some(raw) = cx.bot.browser_profile.as_deref() {
        let current = if raw.is_empty() {
            proto::browser::DEFAULT_PROFILE
        } else {
            raw
        };
        let mut options: Vec<(String, String)> = proto::browser::PRESET_PROFILES
            .iter()
            .map(|&slug| (slug.to_owned(), proto::browser::label(slug)))
            .collect();
        if let Some(items) = cx
            .app
            .state
            .pages
            .get(&cx.key("browser-profiles"))
            .and_then(|v| v["profiles"].as_array())
        {
            for item in items {
                let Some(id) = item["id"].as_str().filter(|s| !s.is_empty()) else {
                    continue;
                };
                if !options.iter().any(|(existing, _)| existing == id) {
                    let label = item["label"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .unwrap_or_else(|| proto::browser::label(id));
                    options.push((id.to_owned(), label));
                }
            }
        }
        if !options.iter().any(|(existing, _)| existing == current) {
            options.push((current.to_owned(), proto::browser::label(current)));
        }
        let shown: Vec<(&str, &str)> = options
            .iter()
            .map(|(v, l)| (v.as_str(), l.as_str()))
            .collect();
        let id = cx.bot.id.clone();
        let choice = cx.select(
            "browser-profile",
            "Browser profile",
            &shown,
            current,
            move |app, value| {
                run(
                    app,
                    &id,
                    "browser-profile",
                    "set_bot",
                    json!({"bot": id, "browserProfile": value}),
                );
            },
        );
        rows.push(
            row_of(cx, "Browser profile")
                .hint("Each profile keeps its own cookies and sign-ins in a separate folder. Switching restarts this bot's browser.")
                .saved("browser-profile")
                .failing("browser-profile")
                .control(choice),
        );
    }
    if cx.bot.browser_taken {
        let id = cx.bot.id.clone();
        let button = controls::small(
            cx.k,
            cx.key("hand-back"),
            "Hand it back",
            "Hand it back",
            false,
        )
        .on_press(move |app: &mut App| {
            run(app, &id, "browser", "hand_back_browser", json!({"bot": id}))
        });
        rows.push(
            row_of(cx, "You have the bot's browser")
                .failing("browser")
                .control(button),
        );
    }
    if rows.is_empty() {
        return None;
    }
    Some(forms::group(cx.k, "browser", "Browser", rows))
}
