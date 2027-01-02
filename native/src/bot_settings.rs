//! A bot's Settings: Pause, the bot, Check, Tokens, what the bot may do, Secrets, Files and
//! network, Recordings, Browser, Engine, Export and Delete (`Settings.tsx`).
//!
//! Each group is in a module of its own (`bot_settings_*`); this one holds what the screen keeps
//! (what was asked of an adapter) and what it asks of the service when it is shown: the keys of
//! all of it start `bot:<id>:` and are forgotten when the screen is left.

use crate::app::{App, Popover, Screen};
use crate::bot_settings_access as access;
use crate::bot_settings_engine::{self as engine, Ask};
use crate::bot_settings_export as export;
use crate::bot_settings_look as look;
use crate::bot_settings_perms as perms;
use crate::bot_settings_recordings as recordings;
use crate::bot_settings_rows::{Ctx, key};
use crate::bot_settings_usage as usage;
use crate::icons::{Glyph, sign};
use crate::resource::Resource;
use crate::state::{Bot, ExtraFolder};
use crate::tokens::*;
use crate::{controls, forms, lists};
use serde_json::json;
use weft::{Cx, El, Role, Side, col};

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
    /// The part last chosen in the list of them, and where the page stood once it
    /// got there: scrolled on from there, no part is marked.
    part: Option<(&'static str, Option<f32>)>,
    /// Set while the page shows a bot that was copied just now.
    copied: Option<export::Copied>,
}

impl Drop for Page {
    fn drop(&mut self) {
        forms::wipe_string(&mut self.secret_value);
    }
}

/// What of a bot a typed text stands for until it is saved.
#[derive(Debug, Clone, PartialEq)]
struct Seen {
    look: (String, String, String, String, String, u32),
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
                bot.about.clone(),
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

/// The page is shut. The question whether to delete the bot is not kept with what was typed, and
/// neither are the limits: whether they changed since is not known (`Seen`).
pub fn shut(app: &mut App) {
    let Some(id) = app.state.open.as_ref().map(|o| o.bot.clone()) else {
        return;
    };
    app.forms.set_open(&key(&id, "confirm-delete"), false);
    crate::bot_versions::close(app, &id);
    crate::meeting::unsure(app);
    for name in [
        "limit-day",
        "limit-month",
        "limit-spend",
        "limit-stops",
        "limit-handover",
    ] {
        app.forms.forget(&key(&id, name));
    }
}

/// The screen is shown: what it needs is asked for (`State::watch`, keys start `bot:`).
pub fn enter(app: &mut App) -> Vec<String> {
    // What the bot had when the page was shut stays, so that a text typed then gives way to a change
    // made elsewhere since.
    let seen = app.bot_settings.seen.take();
    app.bot_settings = Page::default();
    app.bot_settings.seen = seen;
    let Some(id) = app.state.open.as_ref().map(|o| o.bot.clone()) else {
        return Vec::new();
    };
    // Pressed once under the notes is not pressed once here.
    crate::meeting::unsure(app);
    sync(app);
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
    // A message that has one goes, and a conversation is made or ends, with a turn.
    app.watch(of_bot("recordings", "list_recordings", &["bots_changed"]));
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
    if let Some(copied) = export::copied(app, &bot) {
        app.open(&copied.bot.id);
        app.go(Screen::BotSettings);
        app.bot_settings.copied = Some(copied);
        return;
    }
    let saves = &mut app.state.pages.saves;
    if saves.saved(&key(&bot.id, "versions-back")) {
        // Said once: the list may be opened again.
        saves.edit(&key(&bot.id, "versions-back"));
        crate::bot_versions::close(app, &bot.id);
    }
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
        for name in look::LOOK_FIELDS {
            app.forms.give_way(&key(&bot.id, name));
        }
    }
    if before.hosts != now.hosts {
        app.forms.give_way(&key(&bot.id, "hosts"));
    }
    if before.agent != now.agent {
        let typed = key(&bot.id, "agent");
        app.forms.give_way(&typed);
        if app.forms.typed(&typed).is_none() {
            app.forms.set_open(&key(&bot.id, "other"), false);
        }
    }
    if before.fast_model != now.fast_model {
        let typed = key(&bot.id, "fast-model-custom");
        app.forms.give_way(&typed);
        if app.forms.typed(&typed).is_none() {
            app.forms.set_open(&key(&bot.id, "fast-model-other"), false);
        }
    }
    if app.state.pages.saves.saved(&key(&bot.id, "secret-put")) {
        app.state.pages.saves.edit(&key(&bot.id, "secret-put"));
        // The form may be another by now, or be written on in.
        if perms::secret_fields(&bot.id)
            .iter()
            .all(|field| app.forms.as_sent(field))
        {
            perms::close_secret_form(app, &bot.id);
        }
    }
    if before.extra_folders != now.extra_folders {
        let typed = key(&bot.id, "extra-folder-path");
        app.forms.give_way(&typed);
        if app.forms.typed(&typed).is_none() {
            app.bot_settings.extra_folder_writable = false;
        }
    }
}

/// What is under the header of the open bot (`bot`).
pub fn screen(app: &App, ui: &Cx, k: &Tokens, bot: &Bot) -> V {
    let cx = Ctx { app, ui, k, bot };
    // The part the list led to takes the focus, so that Tab goes on inside it.
    let current = app.bot_settings.part.map(|(part, _)| part);
    let led = |id: &str, group: V| match current == Some(id) {
        true => group.focusable().focus_ring(k.accent),
        false => group,
    };
    let mut groups: Vec<V> = (app.bot_settings.copied.iter())
        .filter(|copied| copied.bot.id == bot.id)
        .map(|copied| export::was_copied(k, copied))
        .collect();
    groups.extend([
        look::pause(cx),
        led("bot", look::the_bot(cx)),
        // What it may do is what a person comes back to change, so it is not under the rest.
        led("may", perms::may(cx)),
    ]);
    groups.extend(perms::always(cx));
    groups.extend(perms::in_conversation(cx));
    groups.extend(perms::blocked(cx));
    groups.extend(perms::history(cx));
    groups.push(look::check(cx));
    groups.extend(look::fallback(cx));
    groups.push(led("tokens", usage::tokens(cx)));
    groups.push(led("secrets", perms::secrets(cx)));
    groups.push(led("files", access::files_and_network(cx)));
    groups.extend(recordings::recordings(cx).map(|group| led("recordings", group)));
    groups.extend(access::browser(cx));
    groups.extend(engine::engine(cx).map(|group| led("engine", group)));
    groups.push(led("copy", export::copy(cx)));
    groups.push(led("export", export::export(cx)));
    groups.push(led("delete", export::delete(cx)));
    let page = crate::panel::page(PAGE, forms::stack(groups)).on_scroll(|app: &mut App, at| {
        let y = at.offset.y;
        app.bot_settings.part = match app.bot_settings.part {
            Some((part, None)) => Some((part, Some(y))),
            Some((_, Some(got))) if (got - y).abs() > 4.0 => None,
            kept => kept,
        };
    });
    col()
        .grow(1.0)
        .h(0.0)
        .child(crate::panel::tools(
            k,
            "What it is, and what it may do",
            vec![parts_chip(k)],
        ))
        .child(page)
}

const PAGE: &str = "bot-settings";

/// The page is long: its main groups, each a choice of the list at its top.
const PARTS: [(&str, &str); 10] = [
    ("bot", "The bot"),
    ("may", "What it may do"),
    ("tokens", "Tokens"),
    ("secrets", "Secrets"),
    ("files", "Files"),
    ("recordings", "Recordings"),
    ("engine", "Engine"),
    ("copy", "Copy"),
    ("export", "Export"),
    ("delete", "Delete"),
];

const PARTS_CHIP: &str = "bot-settings-parts";

/// The chip over the page, at its end: pressed, the list of the page's parts.
fn parts_chip(k: &Tokens) -> V {
    let label = "Go to a part of the settings".to_owned();
    lists::chip(k, PARTS_CHIP, label, "Go to", CONTROL_H_SMALL, true)
        .on_press(|app: &mut App| app.toggle(Popover::Parts))
}

/// The list the chip opens: a press brings the part to the top of the page.
pub fn parts_list(app: &App, ui: &Cx, k: &Tokens) -> Option<V> {
    let bot = app.bot()?;
    let cx = Ctx { app, ui, k, bot };
    let (has_engine, has_recordings) = (engine::there(cx), recordings::there(cx));
    let current = app.bot_settings.part.map(|(part, _)| part);
    let rows = PARTS
        .into_iter()
        .filter(|(id, _)| match *id {
            "engine" => has_engine,
            "recordings" => has_recordings,
            _ => true,
        })
        .map(|(id, label)| {
            lists::pick_row(k, format!("bot-settings-jump-{id}"), label)
                .on_press_with(move |app: &mut App, act| {
                    app.close_popover();
                    app.bot_settings.part = Some((id, None));
                    forms::to_top(act, PAGE, format!("group-{id}"));
                    act.focus(format!("group-{id}"));
                })
                .child(controls::words(label, SIZE_UI, LEADING, k.fg))
                .children(
                    (current == Some(id)).then(|| sign(Glyph::Check, ICON, k.fg_muted).shrink(0.0)),
                )
        });
    Some(
        lists::popover(
            k,
            "bot-settings-parts-list",
            "Parts of the settings",
            PARTS_CHIP,
            Side::Bottom,
            SPACE_1,
        )
        .w(CHIP_W)
        .child(col().role(Role::List).label("Parts").children(rows)),
    )
}
