//! `Engine`: Bate's own, or an installed agent the service found (`list_agents`, `set_agent`), and
//! the adapters Bate can fetch for those that need one (`preview_agent`, `install_agent`,
//! `remove_agent`), as `Settings.tsx`, `agents.ts` and `AdapterRow.tsx` have them.

use crate::addons::{self, Flow};
use crate::app::App;
use crate::bot_settings_rows::{
    Ctx, Hint, Place, code_span, key, row_of, run, sheet, sheet_danger, sheet_heading, sheet_list,
    switch_row,
};
use crate::brand_icons::{BrandNamespace, brand_glyph};
use crate::claude_plan;
use crate::controls::{self, words};
use crate::forms::{self, Kind};
use crate::state::Bot;
use crate::tokens::*;
use proto::agents::{Agent as InstalledAgent, Plan, Resume};
use serde::Deserialize;
use serde_json::{Value, json};
use weft::{El, col, span};

type V = El<App>;

/// The choice for Bate's own engine, and for a command that is none of the listed agents.
pub const OWN: &str = "";
pub const OTHER: &str = "other";

/// What the box of a command that is none of the listed agents holds for an example.
const EXAMPLE_COMMAND: &str = "scout-agent --acp";

/// Bate's own copy of an agent's adapter: `version` is none when it has none, `used` when the
/// program found is that copy, `older_than` the version this Bate was tried with when the copy is
/// older.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Adapter {
    pub name: String,
    pub version: Option<String>,
    pub used: bool,
    pub older_than: Option<String>,
}

/// An installed agent the service found.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Agent {
    pub label: String,
    pub command: Vec<String>,
    pub path: String,
    pub adapter: Option<Adapter>,
}

/// A known agent that is not installed, with the command that gets it.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Missing {
    pub label: String,
    pub install: Option<String>,
    pub adapter: Option<Adapter>,
}

/// What `list_agents` answers.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Found {
    pub agents: Vec<Agent>,
    pub missing: Vec<Missing>,
}

/// What `preview_agent` answers: what installing an adapter would fetch, and what it runs on.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Preview {
    pub name: String,
    pub description: String,
    pub version: String,
    pub home: String,
    pub installed_version: Option<String>,
    pub update: bool,
    pub packages: u64,
    pub bytes: u64,
    pub hosts: Vec<String>,
    pub node: u64,
    pub runtime: Option<Runtime>,
    pub missing: Option<String>,
}

impl Preview {
    /// Whether the list has a newer one than the copy of `version`, which may have been put there
    /// since it was read.
    fn offers_update(&self, version: &str) -> bool {
        self.update && self.version != version
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Runtime {
    pub path: String,
    pub version: String,
}

/// What the person asked of an adapter's row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Fetch it: its sheet shows what would be fetched.
    Install,
    /// Look for a newer one: a sheet only if there is one, else a line that there is none.
    Check,
    /// Remove Bate's copy: a sheet asks first.
    Remove,
}

/// The adapter row that was pressed: `name` is the adapter's, `label` the agent's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ask {
    pub name: String,
    pub label: String,
    pub mode: Mode,
}

/// `42 B`, `3.5 KiB`: a size as the page says it.
pub fn size_text(bytes: u64) -> String {
    let units = ["B", "KiB", "MiB", "GiB"];
    let mut n = bytes as f64;
    let mut i = 0;
    while n >= 1024.0 && i < units.len() - 1 {
        n /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{bytes} B")
    } else {
        format!("{n:.1} {}", units[i])
    }
}

/// The lines of a preview that say what is fetched, from where, and what it runs on.
pub fn adapter_facts(p: &Preview) -> Vec<String> {
    vec![
        format!(
            "Version {}: {} packages, {} to download from {}.",
            p.version,
            p.packages,
            size_text(p.bytes),
            p.hosts.join(", ")
        ),
        "Each package is checked against the size and checksum Bate lists for it. No install script is run.".to_owned(),
        match &p.runtime {
            Some(r) => format!("It runs on the Node.js you have: {}, {}.", r.version, r.path),
            None => format!(
                "It needs Node.js {} or newer, which Bate does not install.",
                p.node
            ),
        },
    ]
}

/// What the Engine group says of an installed agent, from the same table the service checks: first
/// what a person decides by (the disk it has, and who decides what it does), then the rest, which
/// stays closed until asked for. `None` for Bate's own engine.
pub fn engine_notice(agent: Option<&[String]>, whole_disk: bool) -> Option<(String, String)> {
    let caps = InstalledAgent::of(agent?)?.capabilities();
    let words: Vec<&str> = agent?.iter().map(String::as_str).collect();
    // What is said of Codex and Gemini is true only while the engine holds them to such a mode.
    let asks = match proto::claude::run_name(&words) {
        Some("codex-acp") => Some(
            "Unless your Codex settings already allow it, Codex asks Bate before it changes a file \
             or lets a command use the network; this bot's permissions then decide. It reads without \
             asking.",
        ),
        Some("gemini" | "gemini-cli") => Some(
            "Unless its own settings already allow it, Gemini CLI asks Bate before it changes a \
             file or runs a command; this bot's permissions then decide. It reads without asking.",
        ),
        Some("opencode" | "opencode-ai") => Some(
            "OpenCode asks Bate before it changes a file, runs a command, opens or searches the web, \
             works outside its folder, or uses a tool of an MCP server, and what your own settings \
             refuse stays refused; this bot's permissions then decide. It reads without asking, and \
             starts no helper agents. Tools of your OpenCode plugins and custom tool files run \
             without asking.",
        ),
        Some("omp") => Some(
            "Unless your omp settings already allow the tool, omp asks Bate before it changes a \
             file, runs a command or uses a tool of an extension or an MCP server; this bot's \
             permissions then decide. It reads files and web pages, and runs tools that declare \
             they only read, without asking, and starts no helper agents.",
        ),
        _ => None,
    }
    .filter(|_| whole_disk);
    const REACH: &str = "Bate's permissions reach only what it asks Bate for.";
    let mut rest = Vec::new();
    let mut first = if caps.confinement && !whole_disk {
        format!(
            "This installed agent runs inside the Seatbelt folder limit and the bot's network \
             limit. {REACH}"
        )
    } else if !whole_disk {
        "This installed agent has no Seatbelt or network confinement, so it will not start until \
         the bot has the whole disk."
            .to_owned()
    } else {
        rest.extend(asks.map(|_| REACH));
        format!(
            "This installed agent runs with your whole disk, with no Seatbelt or network \
             confinement. {}",
            asks.unwrap_or(REACH)
        )
    };
    rest.push(match caps.plan {
        Plan::Enforced => "Plan mode is enforced.",
        Plan::Instructed => "Plan mode is only an instruction to it.",
        Plan::Refused => "Plan mode cannot be enforced, so Plan turns are refused.",
    });
    // What cannot be taken back, and what of the person's own is left out, stay in sight.
    if caps.undo {
        rest.push("Its file changes can be undone.");
    } else {
        first.push_str(" Its file changes have no Undo.");
    }
    if caps.resume == Resume::Load {
        rest.push("Its model requests are not seen, so no token limit is enforced on it.");
    }
    if matches!(words[..], ["cli", "codex", ..]) {
        first.push_str(
            " Codex runs here without your own network and extra-folder settings. It asks before \
             it changes a file or runs a command, unless your own Codex rules already allow the \
             command; this bot's permissions then decide.",
        );
    }
    match words[..] {
        ["cli", "pi", ..] => first.push_str(
            " pi asks before it changes a file, runs a command or uses a tool of an extension or \
             an MCP server; this bot's permissions then decide. It reads without asking.",
        ),
        ["cli", "opencode", ..] => first.push_str(
            " Run this way it cannot ask: a turn starts only while this bot's permissions to write \
             and to run commands are both Always. To be asked instead, choose `opencode acp`, which \
             needs the whole disk.",
        ),
        ["cli", "omp" | "oh-my-pi", ..] => first.push_str(
            " Run this way it cannot ask: unless this bot's permissions to write and to run \
             commands are both Always, it is given only tools that read. To be asked instead, \
             choose `omp acp`, which needs the whole disk.",
        ),
        _ => {}
    }
    Some((first, rest.join(" ")))
}

/// Choice sentinel for entering a custom fast-model name not in the server's list.
pub const CUSTOM_FAST_MODEL: &str = "__custom__";

/// Builds the `set_bot` payload for updating or clearing `fastModel`.
pub fn fast_model_fields(bot_id: &str, model: &str) -> Value {
    let trimmed = model.trim();
    if trimmed.is_empty() {
        json!({"bot": bot_id, "fastModel": Value::Null})
    } else {
        json!({"bot": bot_id, "fastModel": trimmed})
    }
}

/// Builds the `set_bot` payload for toggling `autoRouteFast`.
pub fn auto_route_fast_fields(bot_id: &str, enabled: bool) -> Value {
    json!({"bot": bot_id, "autoRouteFast": enabled})
}

fn save_fast_model(app: &mut App) {
    let Some(bot) = app.bot().cloned() else {
        return;
    };
    let saved = bot.fast_model.as_deref().unwrap_or("");
    let typed = app
        .forms
        .value(&key(&bot.id, "fast-model-custom"), saved)
        .to_owned();
    run(
        app,
        &bot.id,
        "fast-model",
        "set_bot",
        fast_model_fields(&bot.id, &typed),
    );
}

/// Renders the per-bot `Fast model` picker/input and `Auto-route simple turns` toggle for Bate's
/// own engine (an installed agent ignores `fast_model`).
pub fn fast_routing_rows(cx: Ctx<'_>) -> Vec<V> {
    if cx.bot.agent.is_some() {
        return Vec::new();
    }
    let k = cx.k;
    let bot = cx.bot;
    let saved = bot.fast_model.as_deref().unwrap_or("");
    let custom_open = cx.app.forms.is_open(&cx.key("fast-model-other"));
    let choice = if custom_open {
        CUSTOM_FAST_MODEL.to_owned()
    } else {
        saved.to_owned()
    };
    let mut options: Vec<(String, String)> = vec![(String::new(), "None".to_owned())];
    let mut models: Vec<&str> = cx.app.state.models.iter().map(String::as_str).collect();
    if !saved.is_empty() && !models.contains(&saved) {
        models.push(saved);
    }
    for model in models {
        options.push((model.to_owned(), model.to_owned()));
    }
    options.push((CUSTOM_FAST_MODEL.to_owned(), "Custom…".to_owned()));
    let shown: Vec<(&str, &str)> = options
        .iter()
        .map(|(v, l)| (v.as_str(), l.as_str()))
        .collect();
    let bot_id = bot.id.clone();
    let picker = cx.select(
        "fast-model",
        "Fast model",
        &shown,
        &choice,
        move |app, value| {
            let is_custom = value == CUSTOM_FAST_MODEL;
            app.forms
                .set_open(&key(&bot_id, "fast-model-other"), is_custom);
            if is_custom {
                app.state.pages.saves.edit(&key(&bot_id, "fast-model"));
                return;
            }
            run(
                app,
                &bot_id,
                "fast-model",
                "set_bot",
                fast_model_fields(&bot_id, value),
            );
        },
    );
    let mut rows = vec![
        row_of(cx, "Fast model")
            .hint("Used for compaction, summaries, read-only helper turns, and auto-routed simple turns.")
            .saved_if("fast-model", !custom_open)
            .failing("fast-model")
            .control(picker),
    ];
    if custom_open {
        let field = forms::field(
            cx.app,
            k,
            &cx.key("fast-model-custom"),
            "Custom fast model",
            saved,
        )
        .placeholder("fast-model-name")
        .on_submit(|app: &mut App, _| save_fast_model(app))
        .build(cx.ui)
        .grow(1.0)
        .w(0.0);
        let save = forms::action(
            k,
            cx.key("save-fast-model"),
            "Save",
            Kind::Primary,
            false,
            true,
        )
        .on_press(|app: &mut App| save_fast_model(app));
        rows.push(
            row_of(cx, "Custom fast model")
                .hint("Leave empty and save to clear.")
                .place(Place::Under)
                .saved("fast-model")
                .failing("fast-model")
                .control(
                    weft::row()
                        .gap(SPACE_2)
                        .align(weft::Align::Center)
                        .child(field)
                        .child(save),
                ),
        );
    }
    let id = bot.id.clone();
    let auto_on = bot.auto_route_fast;
    let route_hint = if bot.fast_model.as_deref().is_some_and(|m| !m.is_empty()) {
        "Route simple first-round prompts to the fast model and escalate automatically when tools are needed."
    } else {
        "Choose a fast model to route simple first-round prompts automatically."
    };
    rows.push(switch_row(
        cx,
        "auto-route-fast",
        "Auto-route simple turns",
        Some(route_hint),
        auto_on,
        true,
        move |app| {
            run(
                app,
                &id,
                "auto-route-fast",
                "set_bot",
                auto_route_fast_fields(&id, !auto_on),
            );
        },
    ));
    rows
}

/// Renders a compact per-bot provider profile selector row when named profiles exist, or `None`
/// when `profiles` is empty so existing Bot Settings screens stay unchanged.
pub fn provider_profile_row(
    cx: Ctx<'_>,
    profiles: &[crate::settings::ProviderProfile],
    selected: &str,
) -> Option<V> {
    if profiles.is_empty() {
        return None;
    }
    let labels: Vec<(String, String)> = std::iter::once((String::new(), "Default".to_owned()))
        .chain(profiles.iter().map(|p| {
            let label = match &p.default_model {
                Some(model) => format!("{} ({model})", p.name),
                None => p.name.clone(),
            };
            (p.id.clone(), label)
        }))
        .collect();
    let options: Vec<(&str, &str)> = labels
        .iter()
        .map(|(v, l)| (v.as_str(), l.as_str()))
        .collect();
    let bot_id = cx.bot.id.clone();
    let picker = cx.select(
        "provider-profile",
        "Model server",
        &options,
        selected,
        move |app, value| {
            let provider_id = (!value.is_empty()).then_some(value);
            run(
                app,
                &bot_id,
                "provider-profile",
                "set_bot_provider",
                json!({"bot": bot_id, "providerId": provider_id}),
            );
        },
    );
    Some(
        row_of(cx, "Model server")
            .saved("provider-profile")
            .failing("provider-profile")
            .control(picker),
    )
}

/// The choice of Claude Code with the person's own plan, and what `list_agents` calls it.
const CLAUDE_PLAN: &str = "claude-plan";
const CLAUDE_LABEL: &str = "Claude Code";

/// The choice that shows the bot's saved command: Bate's own for none, an installed agent (its
/// label) for its exact command, else Other. A known agent that is not installed now is Other too.
pub fn agent_choice(saved: Option<&[String]>, agents: &[Agent]) -> String {
    match saved {
        None | Some([]) => OWN.to_owned(),
        Some(saved) => agents
            .iter()
            .find(|a| a.command == saved)
            .map_or(OTHER.to_owned(), |a| a.label.clone()),
    }
}

fn found(cx: Ctx<'_>) -> Option<Found> {
    let kept = cx.app.state.pages.fetched(&cx.key("agents"))?;
    Some(
        kept.value
            .as_ref()
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default(),
    )
}

/// The command typed for another agent, as words.
fn typed_command(app: &App, bot: &Bot) -> Vec<String> {
    let saved = bot.agent.clone().unwrap_or_default().join(" ");
    app.forms
        .value(&key(&bot.id, "agent"), &saved)
        .split_whitespace()
        .map(str::to_owned)
        .collect()
}

/// Save (Enter) in the box of the command.
fn save_command(app: &mut App) {
    let Some(bot) = app.bot().cloned() else {
        return;
    };
    let words = typed_command(app, &bot);
    let command = if words.is_empty() {
        Value::Null
    } else {
        json!(words)
    };
    run(
        app,
        &bot.id,
        "agent",
        "set_agent",
        json!({"bot": bot.id, "command": command}),
    );
}

/// What the list said of the adapter `name`, kept until the screen is left.
fn preview_key(bot: &str, name: &str) -> String {
    key(bot, &format!("preview-{name}"))
}

/// A press on a button of an adapter's row.
fn ask(app: &mut App, name: &str, label: &str, mode: Mode) {
    let Some(bot) = app.bot().cloned() else {
        return;
    };
    app.state.pages.saves.clear(&key(&bot.id, "adapter"));
    app.bot_settings.ask = Some(Ask {
        name: name.to_owned(),
        label: label.to_owned(),
        mode,
    });
    let preview = preview_key(&bot.id, name);
    // Why the last look at the list failed is over with the next press.
    if mode != Mode::Remove || app.state.pages.error(&preview).is_some() {
        app.state.unwatch(&preview);
    }
    if mode != Mode::Remove {
        app.read_now(&preview, "preview_agent", json!({"name": name}));
    }
}

/// The sheet is closed.
fn dismiss(app: &mut App) {
    app.bot_settings.ask = None;
    if let Some(bot) = app.bot().cloned() {
        app.state.pages.saves.clear(&key(&bot.id, "adapter"));
    }
}

/// What is said of the version of Bate's copy. That a newer one can be had is said only when the
/// list, read because the person asked, has it.
fn adapter_note(
    adapter: &Adapter,
    version: &str,
    preview: Option<&Preview>,
    busy: bool,
) -> Option<String> {
    match (preview, &adapter.older_than) {
        _ if busy => Some("Looking for a newer version…".to_owned()),
        (None, Some(tried)) => Some(format!(
            "It is older than the one this Bate was tested with, {tried}."
        )),
        (None, None) => None,
        (Some(p), _) if p.offers_update(version) => Some(format!(
            "Version {} is newer and can be installed.",
            p.version
        )),
        (Some(_), Some(_)) => Some("No newer version is listed yet.".to_owned()),
        (Some(p), None) if p.version == version => Some(format!(
            "Up to date: version {version} is the newest listed."
        )),
        (Some(p), None) => Some(format!(
            "Up to date: the newest listed is {}, which is older.",
            p.version
        )),
    }
}

/// `AdapterRow`: a row for an agent's adapter, and its sheet when it is asked for. `own` is where
/// the person's own copy is, when that is the one used: they update it, not Bate.
fn adapter_rows(cx: Ctx<'_>, label: &str, adapter: &Adapter, own: Option<&str>) -> Vec<V> {
    const THEIRS: &str = "Bate does not update yours: you do, the way you installed it.";
    let k = cx.k;
    let mine = cx
        .app
        .bot_settings
        .ask
        .as_ref()
        .filter(|a| a.name == adapter.name);
    let preview_key = preview_key(&cx.bot.id, &adapter.name);
    let preview: Option<Preview> = cx.app.state.pages.value(&preview_key);
    let preview_failure = cx.app.state.pages.error(&preview_key).map(str::to_owned);
    let busy = mine
        .is_some_and(|a| a.mode != Mode::Remove && preview.is_none() && preview_failure.is_none());
    let update = (adapter.version.as_deref())
        .is_some_and(|version| preview.as_ref().is_some_and(|p| p.offers_update(version)));
    let button = |what: &str, shown: &str, mode: Mode| {
        let (name, label) = (adapter.name.clone(), label.to_owned());
        controls::small(
            k,
            cx.key(&format!("adapter-{what}-{}", adapter.name)),
            shown,
            shown,
            busy,
        )
        .on_press(move |app: &mut App| ask(app, &name, &label, mode))
    };
    let mark = || {
        brand_glyph(BrandNamespace::Agent, &adapter.name, ICON, k.fg_muted)
            .filter(|_| label != CLAUDE_LABEL)
    };
    let mut out = Vec::new();
    match (&adapter.version, own) {
        (None, Some(path)) => out.push(
            row_of(cx, &format!("{label} adapter, your own"))
                .icon(mark())
                .hint(Hint::Rich(vec![
                    code_span(k, path),
                    span(format!(" {THEIRS}")),
                ]))
                .control(col()),
        ),
        (None, None) => out.push(
            row_of(cx, &format!("{label} adapter"))
                .icon(mark())
                .hint("Bate can fetch the program that connects it, into its own folder.")
                .error(preview_failure.clone())
                .control(button("install", "Install…", Mode::Install)),
        ),
        (Some(version), own) => {
            let mut hint = format!("Version {version}.");
            let mut buttons = Vec::new();
            if own.is_some() {
                hint += " Your own copy comes first on the PATH, so this one is not used. ";
                hint += THEIRS;
            } else {
                if let Some(note) = adapter_note(adapter, version, preview.as_ref(), busy) {
                    hint = format!("{hint} {note}");
                }
                let shown = if update {
                    "Update…"
                } else {
                    "Check for updates"
                };
                buttons.push(button("check", shown, Mode::Check));
            }
            buttons.push(button("remove", "Remove…", Mode::Remove));
            out.push(
                row_of(cx, &format!("{label} adapter, installed by Bate"))
                    .icon(mark())
                    .hint(hint.as_str())
                    .error(preview_failure.clone())
                    .control(forms::actions(buttons).gap(SPACE_2)),
            );
        }
    }
    let Some(a) = mine else {
        return out;
    };
    let run_key = cx.key("adapter");
    let working = cx.app.state.pages.saves.busy(&run_key);
    let agents = cx.key("agents");
    let (name, then) = (adapter.name.clone(), agents);
    let cancel = forms::action(
        k,
        cx.key("adapter-cancel"),
        "Cancel",
        Kind::Ghost,
        false,
        true,
    )
    .on_press(|app: &mut App| dismiss(app));
    let failure = cx.failure("adapter").map(|m| forms::error(k, &m));
    match (a.mode, preview) {
        (Mode::Remove, _) => {
            let go = sheet_danger(k, cx.key("adapter-go"), "Remove", !working).on_press(
                move |app: &mut App| {
                    let key = key(
                        &app.bot().map(|b| b.id.clone()).unwrap_or_default(),
                        "adapter",
                    );
                    app.run(&key, "remove_agent", json!({"name": name}), &[&then]);
                },
            );
            let title = format!("Remove the {label} adapter");
            let mut flow = Flow::new();
            flow.p(words(
                "This deletes Bate's copy, in Bate's own folder. A copy you installed yourself is not touched. A bot set to this agent cannot start until an adapter is installed again.",
                SIZE_UI,
                LEADING,
                k.fg,
            ));
            if let Some(why) = failure {
                flow.p(why);
            }
            out.extend(sheet(
                cx,
                cx.key("adapter-sheet"),
                &title,
                flow,
                forms::actions(vec![cancel, go]),
                None,
                dismiss,
            ));
        }
        (mode, Some(p)) if mode == Mode::Install || update => {
            let verb = if p.installed_version.is_some() {
                "Update"
            } else {
                "Install"
            };
            let version = p.version.clone();
            let blocked = p.missing.clone();
            let go = forms::action(
                k,
                cx.key("adapter-go"),
                verb,
                Kind::Primary,
                false,
                !working && blocked.is_none(),
            )
            .on_press(move |app: &mut App| {
                let key = key(
                    &app.bot().map(|b| b.id.clone()).unwrap_or_default(),
                    "adapter",
                );
                app.run(
                    &key,
                    "install_agent",
                    json!({"name": name, "version": version}),
                    &[&then],
                );
            });
            let title = format!("{verb} the {label} adapter");
            let mut flow = Flow::new();
            flow.p(words(&p.description, SIZE_UI, LEADING, k.fg));
            flow.push(SPACE_3, SPACE_1, sheet_heading(k, "Made by"));
            flow.p(words(
                format!("Another party's program, not Bate's. Its page: {}", p.home),
                SIZE_UI,
                LEADING,
                k.fg,
            ));
            flow.push(SPACE_3, SPACE_1, sheet_heading(k, "What it is"));
            flow.push(SPACE_1, SPACE_1, sheet_list(k, &adapter_facts(&p)));
            flow.push(SPACE_3, SPACE_1, sheet_heading(k, "What it may do"));
            flow.push(
                SPACE_1,
                SPACE_1,
                sheet_list(
                    k,
                    &[
                        "It runs on this Mac, with your access, whenever a bot uses this agent."
                            .to_owned(),
                        "It goes in Bate's own folder, not in your global packages.".to_owned(),
                    ],
                ),
            );
            if let Some(why) = &blocked {
                flow.p(forms::error(k, why));
            }
            if let Some(why) = failure {
                flow.p(why);
            }
            out.extend(sheet(
                cx,
                cx.key("adapter-sheet"),
                &title,
                flow,
                forms::actions(vec![cancel, go]),
                None,
                dismiss,
            ));
        }
        _ => {}
    }
    out
}

/// Whether the group is there: once the agents on this Mac are known.
pub fn there(cx: Ctx<'_>) -> bool {
    found(cx).is_some()
}

/// `Engine`: shown once the service has said what is installed.
pub fn engine(cx: Ctx<'_>) -> Option<V> {
    let k = cx.k;
    let bot = cx.bot;
    let found = found(cx)?;
    let other = cx.app.forms.is_open(&cx.key("other"));
    let plan_open = cx.app.forms.is_open(&cx.key("claude-plan"));
    let on_claude = bot.agent.as_deref().is_some_and(claude_plan::is_claude);
    let choice = if other {
        OTHER.to_owned()
    } else if plan_open || on_claude {
        CLAUDE_PLAN.to_owned()
    } else {
        agent_choice(bot.agent.as_deref(), &found.agents)
    };
    let chosen = found.agents.iter().find(|a| a.label == choice);
    let mut options: Vec<(&str, &str)> = vec![(OWN, "Bate's own engine")];
    options.push((CLAUDE_PLAN, claude_plan::CHOICE));
    options.extend(
        found
            .agents
            .iter()
            // Claude Code behind its adapter is the choice above.
            .filter(|a| !claude_plan::is_claude(&a.command))
            .map(|a| (a.label.as_str(), a.label.as_str())),
    );
    options.push((OTHER, "Other…"));
    let id = bot.id.clone();
    let agents_key = cx.key("agents");
    let picker = cx.select("engine", "Engine", &options, &choice, move |app, value| {
        app.state.pages.saves.edit(&key(&id, "agent"));
        app.forms.set_open(&key(&id, "other"), value == OTHER);
        app.forms
            .set_open(&key(&id, "claude-plan"), value == CLAUDE_PLAN);
        if value == CLAUDE_PLAN {
            claude_plan::look(app);
        }
        if value == OTHER || value == CLAUDE_PLAN {
            return;
        }
        let command = app
            .state
            .pages
            .value::<Found>(&agents_key)
            .and_then(|f| f.agents.into_iter().find(|a| a.label == value))
            .map_or(Value::Null, |a| json!(a.command));
        run(
            app,
            &id,
            "agent",
            "set_agent",
            json!({"bot": id, "command": command}),
        );
    });
    let hint = chosen.map(|a| Hint::Rich(vec![code_span(k, &a.path)]));
    // No mark of Anthropic's on anything that runs Claude Code.
    let chosen_mark = chosen
        .filter(|a| a.label != CLAUDE_LABEL)
        .and_then(|a| brand_glyph(BrandNamespace::Agent, &a.label, ICON, k.fg_muted));
    let mut row = row_of(cx, "Engine")
        .icon(chosen_mark)
        .saved_if("agent", choice != OTHER && !plan_open);
    if choice != OTHER {
        row = row.failing("agent");
    }
    if let Some(hint) = hint {
        row = row.hint(hint);
    }
    let mut rows: Vec<V> = vec![row.control(picker)];
    if choice == CLAUDE_PLAN {
        rows.push(claude_plan::steps(cx.app, k, Some(bot)).pad_xy(0.0, SPACE_2));
    }
    if let Some((first, rest)) = engine_notice(bot.agent.as_deref(), bot.whole_disk) {
        rows.push(forms::note(k, &first));
        let label = "More about this agent";
        rows.push(addons::details(
            cx.app,
            k,
            &cx.key("engine-more"),
            label,
            vec![addons::summary_text(k, label)],
            || vec![forms::note(k, &rest)],
        ));
    }

    if choice == OTHER {
        let command = forms::field(
            cx.app,
            k,
            &cx.key("agent"),
            "Command",
            &bot.agent.clone().unwrap_or_default().join(" "),
        )
        .placeholder(EXAMPLE_COMMAND)
        .on_submit(|app: &mut App, _| save_command(app))
        .build(cx.ui)
        .grow(1.0)
        .w(0.0);
        let save = forms::action(k, cx.key("save-agent"), "Save", Kind::Primary, false, true)
            .on_press(|app: &mut App| save_command(app));
        rows.push(
            row_of(cx, "Command")
                .hint(
                    "The program, then its arguments. It uses its own login, model and tools. To \
                     connect Claude Code this way, it must start claude-agent-acp 0.108.0 or \
                     newer: an older one shows your secrets to other programs on this Mac, and \
                     Bate cannot recognise every command that starts one.",
                )
                .place(Place::Under)
                .saved("agent")
                .failing("agent")
                .control(
                    weft::row()
                        .gap(SPACE_2)
                        .align(weft::Align::Center)
                        .child(command)
                        .child(save),
                ),
        );
    }
    for agent in &found.agents {
        if let Some(adapter) = &agent.adapter {
            // `cli <name>` is the agent itself, found where no adapter is.
            let is_adapter = agent.command.first().is_some_and(|word| word != "cli");
            let own = (is_adapter && !adapter.used).then_some(agent.path.as_str());
            rows.extend(adapter_rows(cx, &agent.label, adapter, own));
        }
    }
    for (n, missing) in found.missing.iter().enumerate() {
        let title = format!("{} (not installed)", missing.label);
        let mark = brand_glyph(BrandNamespace::Agent, &missing.label, ICON, k.fg_muted)
            .filter(|_| missing.label != CLAUDE_LABEL);
        match &missing.install {
            Some(install) => rows.push(
                row_of(cx, &title)
                    .icon(mark)
                    .place(Place::Under)
                    .control(forms::code(k, &cx.key(&format!("install-{n}")), install)),
            ),
            None => rows.push(row_of(cx, &title).icon(mark).control(col())),
        }
        if let Some(adapter) = &missing.adapter {
            rows.extend(adapter_rows(cx, &missing.label, adapter, None));
        }
    }
    if !found.missing.is_empty() {
        rows.push(forms::note(
            k,
            "Bate looks again each time these settings are opened.",
        ));
    }
    if let Some(raw) = cx.app.state.pages.get(&cx.key("providers")) {
        let profiles = crate::settings::parse_provider_profiles(raw);
        let selected = bot.provider_id.as_deref().unwrap_or("");
        if let Some(row) = provider_profile_row(cx, &profiles, selected) {
            rows.push(row);
        }
    }
    rows.extend(fast_routing_rows(cx));
    Some(forms::group(k, "engine", "Engine", rows))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(label: &str, command: &[&str]) -> Agent {
        Agent {
            label: label.to_owned(),
            command: command.iter().map(|s| (*s).to_owned()).collect(),
            ..Agent::default()
        }
    }

    #[test]
    fn the_choice_shows_the_saved_command() {
        let agents = [agent("Scout agent", &["scout-agent", "--acp"])];
        let saved = |c: &[&str]| c.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(agent_choice(None, &agents), OWN);
        assert_eq!(agent_choice(Some(&[]), &agents), OWN);
        assert_eq!(
            agent_choice(Some(&saved(&["scout-agent", "--acp"])), &agents),
            "Scout agent"
        );
        assert_eq!(
            agent_choice(Some(&saved(&["scout-agent"])), &agents),
            OTHER,
            "a command that differs is another"
        );
    }

    #[test]
    fn a_size_is_said_in_the_biggest_unit_it_fills() {
        assert_eq!(size_text(512), "512 B");
        assert_eq!(size_text(3584), "3.5 KiB");
        assert_eq!(size_text(5 * 1024 * 1024), "5.0 MiB");
    }

    #[test]
    fn the_engine_notice_says_what_holds_each_installed_agent() {
        let command = |words: &str| words.split(' ').map(str::to_owned).collect::<Vec<_>>();
        let notice = |words: &str, whole_disk| {
            let (first, rest) = engine_notice(Some(command(words).as_slice()), whole_disk)
                .expect("an installed agent");
            format!("{first} {rest}")
        };
        assert_eq!(engine_notice(None, false), None);
        let kept = notice("scout acp", false);
        assert!(
            kept.contains("will not start until the bot has the whole disk")
                && !kept.contains("runs with your whole disk"),
            "{kept}"
        );

        let trusted = "no Seatbelt or network confinement";
        let spoken = notice("scout acp", true);
        assert!(spoken.contains(trusted), "{spoken}");
        assert!(spoken.contains("no token limit"), "{spoken}");
        assert!(spoken.contains("only an instruction"), "{spoken}");

        let confined = notice("cli codex", false);
        assert!(!confined.contains(trusted), "{confined}");
        assert!(confined.contains("folder limit"), "{confined}");
        assert!(confined.contains("Plan mode is enforced"), "{confined}");
        assert!(notice("cli codex", true).contains(trusted));
        assert!(notice("cli opencode", false).contains("Plan turns are refused"));
        // What Codex and Gemini CLI are kept asking about, and what not.
        for words in ["codex-acp", "gemini --experimental-acp"] {
            let said = notice(words, true);
            assert!(
                said.contains("this bot's permissions then decide"),
                "{said}"
            );
            assert!(said.contains("reads without asking"), "{said}");
            assert!(!said.contains("Bate asks you"), "{said}");
        }
        for words in ["opencode acp", "omp acp"] {
            let said = notice(words, true);
            assert!(
                said.contains("this bot's permissions then decide"),
                "{said}"
            );
            assert!(said.contains("starts no helper agents"), "{said}");
        }
        assert!(notice("cli pi", false).contains("this bot's permissions then decide"));
        for words in ["cli opencode", "cli omp"] {
            let said = notice(words, false);
            assert!(said.contains("cannot ask"), "{said}");
            assert!(said.contains("needs the whole disk"), "{said}");
        }
        let codex = notice("cli codex", false);
        assert!(
            codex.contains("this bot's permissions then decide"),
            "{codex}"
        );
        assert!(
            codex.contains("without your own network and extra-folder settings"),
            "{codex}"
        );
        assert!(!notice("scout acp", true).contains("reads without asking"));
    }
    #[test]
    fn fast_model_and_auto_route_payloads_match_set_bot_contract() {
        assert_eq!(
            fast_model_fields("b1", " small-model "),
            json!({"bot": "b1", "fastModel": "small-model"})
        );
        assert_eq!(
            fast_model_fields("b1", "   "),
            json!({"bot": "b1", "fastModel": null})
        );
        assert_eq!(
            auto_route_fast_fields("b1", true),
            json!({"bot": "b1", "autoRouteFast": true})
        );
        assert_eq!(
            auto_route_fast_fields("b1", false),
            json!({"bot": "b1", "autoRouteFast": false})
        );
    }
}
