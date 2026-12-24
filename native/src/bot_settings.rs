//! A bot's Settings: Pause, the bot, Check, Tokens, what the bot may do, Secrets, Files and
//! network, Browser, Engine, Export and Delete (`Settings.tsx`).
//!
//! Each group is in a module of its own (`bot_settings_*`); this one holds what the screen keeps
//! (what was asked of an adapter) and what it asks of the service when it is shown: the keys of
//! all of it start `bot:<id>:` and are forgotten when the screen is left.

use crate::app::App;
use crate::bot_settings_access as access;
use crate::bot_settings_engine::{self as engine, Ask};
use crate::bot_settings_export as export;
use crate::bot_settings_look as look;
use crate::bot_settings_perms as perms;
use crate::bot_settings_rows::{Ctx, key};
use crate::bot_settings_usage as usage;
use crate::forms;
use crate::resource::Resource;
use crate::state::{Bot, ExtraFolder};
use crate::tokens::*;
use serde_json::json;
use weft::{Align, Cx, El, Role, col, el, wrap_row};

type V = El<App>;

/// Panel tag for choosing an extra sandbox folder in a bot's Settings.
pub const EXTRA_FOLDER_PANEL: &str = "bot-settings-extra-folder";

#[derive(Debug, Default)]
pub struct Page {
    /// What the bot had when the screen last looked: a change of it elsewhere shows.
    seen: Option<Seen>,
    /// The adapter row that was pressed, while its sheet or its answer is shown.
    pub ask: Option<Ask>,
    /// Secret value being typed in the direct-add Secrets form; wiped immediately on submit/cancel/leave.
    pub secret_value: String,
    /// Client-side validation error for the direct-add Secrets form.
    pub secret_error: Option<String>,
    /// Whether the "Add folder" control creates a read-write mount (defaults to read-only).
    pub extra_folder_writable: bool,
}

impl Drop for Page {
    fn drop(&mut self) {
        forms::wipe_string(&mut self.secret_value);
    }
}

/// What of a bot a typed text stands for until it is saved.
#[derive(Debug, Clone, PartialEq)]
struct Seen {
    look: (String, String, String, String, u32),
    hosts: Vec<String>,
    agent: Vec<String>,
    fast_model: Option<String>,
    extra_folders: Vec<ExtraFolder>,
}

impl Seen {
    fn of(bot: &Bot) -> Seen {
        Seen {
            look: (
                bot.name.clone(),
                bot.instructions.clone(),
                bot.avatar.clone(),
                bot.color.clone(),
                bot.step_limit,
            ),
            hosts: bot.network.clone().unwrap_or_default(),
            agent: bot.agent.clone().unwrap_or_default(),
            fast_model: bot.fast_model.clone(),
            extra_folders: bot.extra_folders.clone().unwrap_or_default(),
        }
    }
}

/// Fills the extra-folder path field when the person picks a directory from the system panel.
pub fn chosen_extra_folder(app: &mut App, path: &std::path::Path) {
    let Some(id) = app.state.open.as_ref().map(|o| o.bot.clone()) else {
        return;
    };
    let path = path.to_string_lossy().into_owned();
    app.forms.set(&key(&id, "extra-folder-path"), &path);
}

/// The screen is shown: what it needs is asked for (`State::watch`, keys start `bot:`).
pub fn enter(app: &mut App) -> Vec<String> {
    app.bot_settings = Page::default();
    let Some(id) = app.state.open.as_ref().map(|o| o.bot.clone()) else {
        return Vec::new();
    };
    app.bot_settings.seen = app.bot().map(Seen::of);
    let of_bot = |name: &str, command: &'static str, events: &'static [&'static str]| {
        Resource::new(key(&id, name), command, json!({"bot": id}), events)
    };
    app.watch(of_bot(
        "permissions",
        "get_permissions",
        &["permissions_changed"],
    ));
    app.watch(Resource::new(
        key(&id, "approvals"),
        "list_approvals",
        json!({"bot": id, "limit": 50}),
        &["approvals_changed"],
    ));
    // A turn that ended has counted.
    app.watch(of_bot("usage", "get_usage", &["bots_changed"]));
    app.watch(of_bot("secrets", "list_secrets", &["secrets_changed"]));
    if app.bot().is_some_and(|b| b.browser_profile.is_some()) {
        app.watch(of_bot(
            "browser-profiles",
            "list_browser_profiles",
            &["bots_changed"],
        ));
    }
    let on_claude = app.bot().and_then(|b| b.agent.as_deref());
    if on_claude.is_some_and(crate::claude_plan::is_claude) {
        crate::claude_plan::look(app);
    }
    app.watch(Resource::new(
        key(&id, "agents"),
        "list_agents",
        json!({}),
        &[],
    ));
    app.watch(Resource::new(
        key(&id, "providers"),
        "list_providers",
        json!({}),
        &[],
    ));
    app.watch(Resource::new(
        key(&id, "chatgpt"),
        "get_chatgpt",
        json!({}),
        &["chatgpt_changed"],
    ));
    // What can check the bot's answers: the models on offer.
    app.state.ask_models()
}

/// What the screen does when the service has said something: a bot that was deleted closes, a
/// sheet whose change went closes, and what was typed for what changed elsewhere gives way to it.
/// Called as the window takes in what the service said.
pub fn sync(app: &mut App) {
    // A deleted bot is left by the open one's id, not by the list: the service says `bots_changed`
    // after its reply, and the list that was asked for may be taken in with the reply, the bot no
    // longer in it.
    if let Some(open) = app.state.open.as_ref().map(|o| o.bot.clone()) {
        let saves = &mut app.state.pages.saves;
        if saves.saved(&key(&open, "delete")) {
            saves.edit(&key(&open, "delete"));
            app.close_bot();
            return;
        }
    }
    let Some(bot) = app.bot().cloned() else {
        return;
    };
    let saves = &mut app.state.pages.saves;
    if app.bot_settings.ask.is_some() && saves.saved(&key(&bot.id, "adapter")) {
        saves.edit(&key(&bot.id, "adapter"));
        app.bot_settings.ask = None;
    }
    let now = Seen::of(&bot);
    let Some(before) = app.bot_settings.seen.replace(now.clone()) else {
        return;
    };
    if before.look != now.look {
        for name in ["name", "instructions", "avatar", "color", "rounds"] {
            app.forms.forget(&key(&bot.id, name));
        }
    }
    if before.hosts != now.hosts {
        app.forms.forget(&key(&bot.id, "hosts"));
    }
    if before.agent != now.agent {
        app.forms.forget(&key(&bot.id, "agent"));
        app.forms.set_open(&key(&bot.id, "other"), false);
    }
    if before.fast_model != now.fast_model {
        app.forms.forget(&key(&bot.id, "fast-model-custom"));
        app.forms.set_open(&key(&bot.id, "fast-model-other"), false);
    }
    if app.state.pages.saves.saved(&key(&bot.id, "secret-put")) {
        app.state.pages.saves.edit(&key(&bot.id, "secret-put"));
        forms::wipe_string(&mut app.bot_settings.secret_value);
        app.bot_settings.secret_error = None;
        app.forms.forget(&key(&bot.id, "secret-name"));
        app.forms.forget(&key(&bot.id, "secret-site"));
        app.forms.set_open(&key(&bot.id, "secret-add-open"), false);
    }
    if before.extra_folders != now.extra_folders {
        app.forms.forget(&key(&bot.id, "extra-folder-path"));
        app.bot_settings.extra_folder_writable = false;
    }
}

/// What is under the header of the open bot (`bot`).
pub fn screen(app: &App, ui: &Cx, k: &Tokens, bot: &Bot) -> V {
    let cx = Ctx { app, ui, k, bot };
    let mut groups = vec![look::pause(cx), look::the_bot(cx), look::check(cx)];
    groups.extend(look::fallback(cx));
    groups.push(usage::tokens(cx));
    groups.push(perms::may(cx));
    groups.extend(perms::always(cx));
    groups.extend(perms::in_conversation(cx));
    groups.extend(perms::blocked(cx));
    groups.extend(perms::history(cx));
    groups.push(perms::secrets(cx));
    groups.push(access::files_and_network(cx));
    groups.extend(access::browser(cx));
    let engine = engine::engine(cx);
    let has_engine = engine.is_some();
    groups.extend(engine);
    groups.push(export::export(cx));
    groups.push(export::delete(cx));
    // `.group` has a margin above it, the first too: the page's own padding is part of it.
    let page = forms::page(
        PAGE,
        THREAD_W,
        col()
            .child(el().h(SPACE_5 - SPACE_2).shrink(0.0))
            .child(forms::stack(groups))
            .child(el().h(SPACE_5 - SPACE_2).shrink(0.0)),
    );
    col()
        .grow(1.0)
        .h(0.0)
        .child(links(k, has_engine))
        .child(page)
}

const PAGE: &str = "bot-settings";

/// The page is long: its main groups are a press away, always in sight above it.
fn links(k: &Tokens, has_engine: bool) -> V {
    let links = [
        ("bot", "The bot"),
        ("tokens", "Tokens"),
        ("may", "Permissions"),
        ("secrets", "Secrets"),
        ("files", "Files"),
        ("engine", "Engine"),
        ("export", "Export"),
        ("delete", "Delete"),
    ];
    let buttons = links
        .into_iter()
        .filter(|(id, _)| has_engine || *id != "engine")
        .map(|(id, label)| {
            forms::action(
                k,
                format!("bot-settings-jump-{id}"),
                label,
                forms::Kind::Ghost,
                true,
                true,
            )
            .on_press_with(move |_: &mut App, act| {
                // From the end, so that the group comes to the top and not to the bottom.
                act.scroll_to_end(PAGE);
                act.scroll_into_view(format!("group-{id}"));
            })
        })
        .collect::<Vec<_>>();
    col()
        .key("bot-settings-links")
        .role(Role::Group)
        .label("Parts of the settings")
        .shrink(0.0)
        .align(Align::Center)
        .pad_xy(SPACE_5, SPACE_1)
        .child(wrap_row().w_full().max_w(THREAD_W).children(buttons))
}
