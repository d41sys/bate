//! `Files and network` (the whole disk, the hosts commands may reach, the web search) and
//! `Browser` (`set_disk_access`, `set_network`, `set_bot`, `hand_back_browser`).

use crate::app::App;
use crate::bot_settings_rows::{Ctx, Hint, Place, key, row_of, run, saved_by, switch_row};
use crate::controls;
use crate::forms::{self, Kind};
use crate::tokens::*;
use serde_json::json;
use weft::El;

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
    run(
        app,
        &bot.id,
        "hosts",
        "set_network",
        json!({"bot": bot.id, "hosts": hosts}),
    );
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
        .placeholder("example.com");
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

    let on_plan = cx
        .app
        .state
        .pages
        .get(&cx.key("chatgpt"))
        .and_then(|c| c["signedIn"].as_bool());
    let search_hint = if limited {
        "Off while commands reach only some hosts."
    } else if on_plan == Some(false) {
        "Needs the ChatGPT sign-in: this bot runs on the model server, which has no search."
    } else {
        "The search runs at ChatGPT."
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

#[cfg(test)]
mod tests {
    use super::host_lines;

    #[test]
    fn hosts_are_split_on_lines_commas_and_spaces() {
        assert_eq!(
            host_lines("a.example, b.example\n\n*.c.example  10.0.0.5:8080"),
            ["a.example", "b.example", "*.c.example", "10.0.0.5:8080"]
        );
        assert!(host_lines("  \n ").is_empty());
    }
}
