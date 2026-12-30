//! A bot's Channels (`Channels.tsx`): writing to the bot from Telegram, Discord or Slack. An app
//! that is not set up is one line with a button that unfolds the steps to a token and the fields
//! for it. One that is set up says how it is connected, the chats that may write, a code to pair
//! one more, whether it answers in groups, and lets its tokens be changed or removed. The
//! connected ones come first.
//!
//! What the service says is the watched resource `channels:<bot>:list` (`get_channels`, read again
//! at each `channels_changed` of the bot). A change is kept under its own key, so that its
//! "Saved" or its refusal is by the control that made it: `channels:<bot>:token-<kind>` for the
//! token (`…:apptoken-<kind>` is what is typed in Slack's second field), `…:groups-<kind>` for the
//! switch, `…:pair-<kind>-<n>` for a pairing, `…:chat-<kind>` for removing a chat.

use crate::addons::{self, Flow};
use crate::app::App;
use crate::brand_icons::{BrandNamespace, brand_glyph};
use crate::controls::{self, mono, words};
use crate::forms::{self, Kind};
use crate::panel::page;
use crate::resource::Resource;
use crate::state::Bot;
use crate::tokens::*;
use serde::Deserialize;
use serde_json::json;
use weft::{Align, Cx, Edges, El, col, el, row};

type V = El<App>;

/// The column of the commands, so that what each does starts on one line.
const COMMAND_W: f32 = SPACE_6 * 3.0;

/// What a chat can say besides a prompt (`parse_channel_command` of the service, and `/run`).
const COMMANDS: [(&str, &str); 8] = [
    ("/help", "Lists these commands."),
    ("/status", "Says what the bot is doing."),
    ("/usage", "Tokens used today and this month."),
    ("/new", "Starts a new conversation."),
    ("/stop", "Stops what the bot is doing."),
    ("/compact", "Shortens a long conversation."),
    (
        "/btw question",
        "Asks something aside, kept out of the conversation.",
    ),
    ("/run routine", "Runs a routine that a chat may start."),
];

/// The app Slack makes from this has Socket Mode, the scopes and the events Bate needs.
pub const SLACK_MANIFEST: &str = r#"{
  "display_information": { "name": "Bate" },
  "features": {
    "app_home": {
      "home_tab_enabled": false,
      "messages_tab_enabled": true,
      "messages_tab_read_only_enabled": false
    },
    "bot_user": { "display_name": "Bate", "always_online": false }
  },
  "oauth_config": {
    "scopes": {
      "bot": ["app_mentions:read", "chat:write", "files:read", "im:history", "users:read"]
    }
  },
  "settings": {
    "event_subscriptions": { "bot_events": ["app_mention", "message.im"] },
    "interactivity": { "is_enabled": true },
    "org_deploy_enabled": false,
    "socket_mode_enabled": true,
    "token_rotation_enabled": false
  }
}"#;

/// What this page knows of an app: how it is named, what to say of it and how to get its token.
struct ChatApp {
    kind: &'static str,
    name: &'static str,
    line: &'static str,
    steps: &'static [&'static str],
    opens: (&'static str, &'static str),
}

/// The apps of the page, in the order they come when none is connected.
const APPS: [ChatApp; 3] = [
    ChatApp {
        kind: "telegram",
        name: "Telegram",
        line: "Chat with this bot from your phone.",
        steps: &[
            "Open BotFather in Telegram.",
            "Send it /newbot and pick a name and a username.",
            "Copy the token it answers with, paste it below and save.",
        ],
        opens: ("Open BotFather", "https://t.me/BotFather"),
    },
    ChatApp {
        kind: "discord",
        name: "Discord",
        line: "Chat with this bot in a Discord direct message.",
        steps: &[
            "Open Discord's developer portal and create a New Application.",
            "On its Bot page, press Reset Token and copy it. To answer in servers, turn on Message Content Intent there too.",
            "Under OAuth2, in the URL Generator, tick bot, and open the address to add it to a server you are in.",
            "Paste the token below and save.",
        ],
        opens: (
            "Open developer portal",
            "https://discord.com/developers/applications",
        ),
    },
    ChatApp {
        kind: "slack",
        name: "Slack",
        line: "Chat with this bot in your Slack workspace.",
        steps: &[
            "Copy the manifest, open Slack's app page, choose Create New App, then From a manifest, and paste it.",
            "Under Basic Information, App-Level Tokens, make a token with the scope connections:write. It starts with xapp-.",
            "Press Install to Workspace, then copy the Bot User OAuth Token. It starts with xoxb-.",
            "Paste both below and save.",
        ],
        opens: (
            "Open Slack's app page",
            "https://api.slack.com/apps?new_app=1",
        ),
    },
];

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Chat {
    chat: String,
    name: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Channel {
    kind: String,
    has_token: bool,
    pairing: bool,
    chats: Vec<Chat>,
    error: Option<String>,
    #[serde(default)]
    connected: bool,
    /// Who the app says the token is.
    #[serde(default)]
    account: Option<String>,
    #[serde(default)]
    allow_groups: bool,
}

#[derive(Deserialize)]
struct Listed {
    channels: Vec<Channel>,
}

/// The code the service gave to pair a chat, and when it stops being good.
#[derive(Debug, Clone)]
struct Code {
    kind: String,
    code: String,
    expires_at: i64,
}

#[derive(Debug, Default)]
pub struct Page {
    code: Option<Code>,
    /// A pairing that was asked for: its kind and the key its outcome is under.
    pairing: Option<(String, String)>,
    /// Tokens that are being saved: the field is emptied when the save went.
    sending: Vec<String>,
    serial: u32,
}

/// The connected ones first, then the ones with a token, then the rest. The service's list also
/// has apps this page does not offer, which are left out.
fn in_order(channels: &[Channel]) -> Vec<(&'static ChatApp, &Channel)> {
    let mut all: Vec<_> = APPS
        .iter()
        .filter_map(|a| channels.iter().find(|c| c.kind == a.kind).map(|c| (a, c)))
        .collect();
    all.sort_by_key(|(_, c)| match (c.has_token, c.connected) {
        (true, true) => 0,
        (true, false) => 1,
        _ => 2,
    });
    all
}

/// Why it does not work, in words that say what to do where the service's answer is a code.
fn plain_error(name: &str, error: &str) -> String {
    let has = |part: &str| error.contains(part);
    if has("Unauthorized") || has("invalid_auth") || has("token_revoked") || has("4004") {
        let under = if name == "Slack" {
            "Change tokens"
        } else {
            "Change token"
        };
        format!("{name} did not accept the token. Save a new one under {under}.")
    } else if has("no connection") {
        format!("{name} could not be reached. Bate keeps trying.")
    } else if has("4014") {
        "Turn on Message Content Intent on the bot's page in Discord's developer portal.".to_owned()
    } else {
        format!("{name} is not connected: {error}")
    }
}

fn key(bot: &str, name: &str) -> String {
    format!("channels:{bot}:{name}")
}

fn open_bot(app: &App) -> Option<String> {
    app.state.open.as_ref().map(|o| o.bot.clone())
}

fn channels_of(app: &App, bot: &str) -> Option<Vec<Channel>> {
    app.state
        .pages
        .value::<Listed>(&key(bot, "list"))
        .map(|l| l.channels)
}

/// What the screen asks for when it is shown.
pub fn enter(app: &mut App) -> Vec<String> {
    app.channels.code = None;
    app.channels.pairing = None;
    app.channels.sending.clear();
    if let Some(bot) = open_bot(app) {
        app.watch(Resource::new(
            key(&bot, "list"),
            "get_channels",
            json!({"bot": bot}),
            &["channels_changed"],
        ));
    }
    Vec::new()
}

/// What the screen does when the service has said something: a token that was saved is emptied
/// from its field, and the code a pairing gave is kept. Called as the window takes in the lines.
pub fn sync(app: &mut App) {
    let Some(bot) = open_bot(app) else {
        return;
    };
    let saves = &app.state.pages.saves;
    let sent: Vec<String> = app
        .channels
        .sending
        .iter()
        .filter(|kind| saves.saved(&key(&bot, &format!("token-{kind}"))))
        .cloned()
        .collect();
    let failed: Vec<String> = app
        .channels
        .sending
        .iter()
        .filter(|kind| {
            saves
                .failure(&key(&bot, &format!("token-{kind}")))
                .is_some()
        })
        .cloned()
        .collect();
    for kind in sent {
        app.forms.set(&key(&bot, &format!("token-{kind}")), "");
        app.forms.set(&key(&bot, &format!("apptoken-{kind}")), "");
        app.channels.sending.retain(|k| *k != kind);
    }
    app.channels.sending.retain(|k| !failed.contains(k));
    if let Some((kind, at)) = app.channels.pairing.clone()
        && let Some(v) = app.state.pages.saves.output(&at)
    {
        let code = Code {
            kind,
            code: v["code"].as_str().unwrap_or_default().to_owned(),
            expires_at: v["expiresAt"].as_i64().unwrap_or_default(),
        };
        app.channels.code = Some(code);
        app.channels.pairing = None;
    }
}

/// The seconds a code has left.
pub fn seconds_left(expires_at: i64, now: i64) -> i64 {
    ((expires_at.saturating_sub(now) as f64 / 1000.0).round() as i64).max(0)
}

/// `m:ss`.
pub fn clock(left: i64) -> String {
    format!("{}:{:02}", left / 60, left % 60)
}

/// Saves what was typed: a token, or for Slack either or both of its two.
fn set_token(app: &mut App, bot: &str, kind: &str) {
    let typed = |name: &str| {
        let text = app.forms.value(&key(bot, &format!("{name}-{kind}")), "");
        (!text.trim().is_empty()).then(|| text.to_owned())
    };
    let (token, app_token) = (typed("token"), typed("apptoken"));
    if token.is_none() && app_token.is_none() {
        return;
    }
    let mut fields = json!({"bot": bot, "kind": kind});
    if let Some(token) = token {
        fields["token"] = json!(token);
    }
    if let Some(token) = app_token {
        fields["appToken"] = json!(token);
    }
    let at = key(bot, &format!("token-{kind}"));
    app.channels.sending.push(kind.to_owned());
    let list = key(bot, "list");
    app.run(&at, "set_channel", fields, &[&list]);
}

fn set_groups(app: &mut App, bot: &str, kind: &str, on: bool) {
    let at = key(bot, &format!("groups-{kind}"));
    let list = key(bot, "list");
    app.run(
        &at,
        "set_channel",
        json!({"bot": bot, "kind": kind, "allowGroups": on}),
        &[&list],
    );
}

fn remove_token(app: &mut App, bot: &str, kind: &str) {
    // Its line comes back shut.
    app.forms
        .set_open(&key(bot, &format!("setup-{kind}")), false);
    app.forms
        .set_open(&key(bot, &format!("tokens-{kind}")), false);
    let at = key(bot, &format!("token-{kind}"));
    let list = key(bot, "list");
    app.run(
        &at,
        "set_channel",
        json!({"bot": bot, "kind": kind, "token": ""}),
        &[&list],
    );
}

fn pair(app: &mut App, bot: &str, kind: &str) {
    app.channels.serial += 1;
    let at = key(bot, &format!("pair-{kind}-{}", app.channels.serial));
    app.channels.pairing = Some((kind.to_owned(), at.clone()));
    let list = key(bot, "list");
    app.run(
        &at,
        "pair_channel",
        json!({"bot": bot, "kind": kind}),
        &[&list],
    );
}

fn remove_chat(app: &mut App, bot: &str, kind: &str, chat: &str) {
    let at = key(bot, &format!("chat-{kind}"));
    let list = key(bot, "list");
    app.run(
        &at,
        "remove_chat",
        json!({"bot": bot, "kind": kind, "chat": chat}),
        &[&list],
    );
}

/// The screen's body, under its header.
pub fn body(app: &App, cx: &Cx, k: &Tokens, bot: &Bot) -> V {
    let pages = &app.state.pages;
    let list = key(&bot.id, "list");
    let channels = channels_of(app, &bot.id);
    let mut flow = Flow::new();
    flow.push(
        SPACE_4,
        SPACE_2,
        words(
            "Write to this bot from a chat app. It answers when its turn ends; what it asks you is still answered here.",
            SIZE_UI,
            LEADING,
            k.fg_muted,
        ),
    );
    if channels.is_none() && pages.error(&list).is_none() {
        flow.p(addons::note(k, "Loading…"));
    }
    if let Some(why) = pages.error(&list) {
        flow.p(addons::error_line(k, why).key("channels-error"));
    }
    if let Some(channels) = &channels {
        let mut cards = col().gap(SPACE_3);
        for (of, c) in in_order(channels) {
            cards = cards.child(if c.has_token {
                set_up(cx, app, k, bot, of, c)
            } else {
                not_set_up(cx, app, k, bot, of, c)
            });
        }
        flow.push(SPACE_4, 0.0, cards.child(commands(app, k, bot)));
    }
    page("channels-page", flow.flush().col())
}

fn card(k: &Tokens, id: String) -> V {
    col().key(id).pad(SPACE_4).radius(RADIUS_L).fill(k.bg_card)
}

/// The app's sign before its name, on the name's line.
fn sign(k: &Tokens, of: &ChatApp) -> V {
    row()
        .h(LEADING)
        .shrink(0.0)
        .align(Align::Center)
        .children(brand_glyph(
            BrandNamespace::Channel,
            of.kind,
            ICON,
            k.fg_muted,
        ))
}

fn name(k: &Tokens, of: &ChatApp) -> V {
    words(of.name, SIZE_UI, LEADING, k.fg).weight(WEIGHT_STRONG)
}

/// A fold of this page: shut until the person opens it, kept under `channels:<bot>:<at>`.
fn folded(app: &App, bot: &str, at: &str) -> (bool, impl Fn(&mut App, bool) + 'static) {
    let at = key(bot, at);
    (app.forms.is_open(&at), move |app: &mut App, open| {
        app.forms.set_open(&at, open)
    })
}

/// What a fold holds stands `--space-3` under its control.
fn under_control(parts: Vec<V>) -> V {
    col()
        .pad_edges(Edges {
            top: SPACE_3,
            ..Edges::all(0.0)
        })
        .gap(SPACE_3)
        .children(parts)
}

/// One line, and under it, once asked for, the steps to a token and the fields for it.
fn not_set_up(cx: &Cx, app: &App, k: &Tokens, bot: &Bot, of: &'static ChatApp, c: &Channel) -> V {
    let kind = of.kind;
    let (open, toggle) = folded(app, &bot.id, &format!("setup-{kind}"));
    let head = forms::action(
        k,
        format!("channels-{kind}-setup"),
        if open { "Close" } else { "Set up" },
        Kind::Fill,
        false,
        true,
    )
    .label(format!("Set up {}", of.name));
    let what = forms::named(name(k, of), vec![addons::small(k, of.line)])
        .w(0.0)
        .grow(1.0);
    let line = move |head: V| {
        row()
            .gap(SPACE_2)
            .align(Align::Start)
            .child(sign(k, of))
            .child(what)
            .child(head)
    };
    let fold = controls::fold_beside(
        format!("channels-{kind}-setup"),
        head,
        line,
        open,
        toggle,
        || {
            let steps =
                col()
                    .gap(SPACE_2)
                    .children(of.steps.iter().enumerate().map(|(n, step)| {
                        row()
                            .gap(SPACE_2)
                            .child(
                                words(format!("{}.", n + 1), SIZE_UI, LEADING, k.fg_muted)
                                    .w(SPACE_4)
                                    .shrink(0.0),
                            )
                            .child(words(*step, SIZE_UI, LEADING, k.fg).w(0.0).grow(1.0))
                    }));
            let (title, url) = of.opens;
            let mut buttons = vec![
                forms::action(
                    k,
                    format!("channels-{kind}-open"),
                    title,
                    Kind::Fill,
                    false,
                    true,
                )
                .on_press_with(move |_, act| act.open_url(url)),
            ];
            if kind == "slack" {
                buttons.push(
                    forms::action(
                        k,
                        "channels-slack-manifest",
                        "Copy manifest",
                        Kind::Fill,
                        false,
                        true,
                    )
                    .on_press_with(|_, act| act.copy(SLACK_MANIFEST.to_owned())),
                );
            }
            let mut parts = vec![steps, forms::actions(buttons)];
            parts.extend(token_fields(cx, app, k, bot, of, c));
            under_control(parts)
        },
    );
    card(k, format!("channels-{kind}")).child(fold)
}

/// The fields for an app's token or tokens, with Save.
fn token_fields(cx: &Cx, app: &App, k: &Tokens, bot: &Bot, of: &ChatApp, c: &Channel) -> Vec<V> {
    let kind = of.kind;
    let token = key(&bot.id, &format!("token-{kind}"));
    // What each field keeps under, its words, what a reader of the screen calls it, and how what
    // is pasted there begins.
    let fields: &[(&str, &str, &str, &str)] = if kind == "slack" {
        &[
            ("token", "Bot token", "bot token", "xoxb-…"),
            ("apptoken", "App-level token", "app-level token", "xapp-…"),
        ]
    } else {
        &[("token", "Bot token", "bot token", "")]
    };
    let typed: Vec<bool> = fields
        .iter()
        .map(|(at, ..)| {
            let at = key(&bot.id, &format!("{at}-{kind}"));
            !app.forms.value(&at, "").trim().is_empty()
        })
        .collect();
    // Slack needs both the first time; later either may be changed alone.
    let can = if c.has_token {
        typed.contains(&true)
    } else {
        !typed.contains(&false)
    };
    let b = bot.id.clone();
    let save = crate::routines::go_button(
        k,
        &format!("channels-{kind}-save"),
        "Save",
        can,
        move |app| set_token(app, &b, kind),
    );
    let mut save = Some(save);
    let mut out: Vec<V> = fields
        .iter()
        .map(|(at, shown, spoken, begins)| {
            let at = key(&bot.id, &format!("{at}-{kind}"));
            let b = bot.id.clone();
            let field = forms::field(app, k, &at, &format!("{} {spoken}", of.name), "")
                .masked(true)
                .placeholder(if c.has_token { "saved" } else { begins })
                .on_submit(move |app: &mut App, _| {
                    if can {
                        set_token(app, &b, kind);
                    }
                })
                .build(cx);
            let mut line = row()
                .gap(SPACE_2)
                .align(Align::Center)
                .child(field.w(0.0).grow(1.0));
            // One field has Save on its line; two have it under both.
            if fields.len() == 1 {
                line = line.children(save.take());
            }
            col()
                .gap(SPACE_1)
                .child(words(*shown, SIZE_UI, LEADING, k.fg))
                .child(line)
        })
        .collect();
    out.extend(save.map(|save| row().child(save)));
    if c.has_token {
        out.push(addons::small(
            k,
            "A saved token is never shown again; enter a new one to change it.",
        ));
    }
    if let Some(why) = app.state.pages.saves.error(&token) {
        out.push(addons::small_error(k, why));
    }
    out
}

/// An app with a token: how it is, who may write, a code, groups, its tokens.
fn set_up(cx: &Cx, app: &App, k: &Tokens, bot: &Bot, of: &'static ChatApp, c: &Channel) -> V {
    let (kind, name_of, bot_id) = (of.kind, of.name, bot.id.clone());
    let saves = &app.state.pages.saves;
    let state = if c.connected {
        let as_whom = c.account.as_ref().map_or_else(
            || "Connected".to_owned(),
            |account| format!("Connected as {account}"),
        );
        addons::small(k, &as_whom)
    } else if let Some(error) = &c.error {
        addons::small_error(k, &plain_error(name_of, error))
    } else {
        addons::small(k, "Connecting…")
    };
    let head = row().gap(SPACE_2).child(sign(k, of)).child(
        forms::named(
            name(k, of),
            vec![state.key(format!("channels-{kind}-state"))],
        )
        .w(0.0)
        .grow(1.0),
    );
    let mut card = card(k, format!("channels-{kind}")).gap(SPACE_3).child(head);

    if c.chats.is_empty() {
        card = card.child(addons::note(
            k,
            "No chat is paired yet. Choose Pair a chat, then send the code to the bot.",
        ));
    } else {
        let lines = c.chats.iter().map(|chat| {
            let (b, id) = (bot_id.clone(), chat.chat.clone());
            row()
                .key(format!("channels-{kind}-chat-{}", chat.chat))
                .min_h(ROW_H)
                .gap(SPACE_2)
                .align(Align::Center)
                .child(words(&chat.name, SIZE_UI, LEADING, k.fg).w(0.0).grow(1.0))
                .child(
                    forms::action(
                        k,
                        format!("channels-{kind}-chat-{}-remove", chat.chat),
                        "Remove",
                        Kind::Fill,
                        true,
                        true,
                    )
                    .label(format!("Remove {}", chat.name))
                    .on_press(move |app: &mut App| remove_chat(app, &b, kind, &id)),
                )
        });
        card = card.child(
            col()
                .child(addons::small(k, "Chats that may write"))
                .children(lines),
        );
    }

    let code = app
        .channels
        .code
        .as_ref()
        .filter(|code| code.kind == c.kind && c.pairing)
        .map(|code| (code, seconds_left(code.expires_at, app.now)))
        .filter(|(_, left)| *left > 0);
    if let Some((code, left)) = &code {
        card = card.child(
            col()
                .gap(SPACE_2)
                .child(words(
                    format!(
                        "Send this code to the bot in {name_of} ({} left):",
                        clock(*left)
                    ),
                    SIZE_UI,
                    LEADING,
                    k.fg,
                ))
                .child(forms::code(k, &format!("channels-{kind}-code"), &code.code)),
        );
    }

    let groups = key(&bot.id, &format!("groups-{kind}"));
    let (b, on) = (bot_id.clone(), c.allow_groups);
    card = card.child(
        row()
            .gap(SPACE_3)
            .align(Align::Start)
            .child(
                forms::named(
                    words("Answers in groups", SIZE_UI, LEADING, k.fg),
                    vec![addons::small(
                        k,
                        "In a group chat, it answers when you, the person paired, mention it.",
                    )],
                )
                .w(0.0)
                .grow(1.0),
            )
            .child(forms::bare_switch(
                k,
                format!("channels-{kind}-groups"),
                &format!("{name_of} answers in groups"),
                on,
                !saves.busy(&groups),
                move |app: &mut App| set_groups(app, &b, kind, !on),
            )),
    );
    if let Some(why) = saves.error(&groups) {
        card = card.child(addons::error_line(k, why));
    }

    let (open, toggle) = folded(app, &bot.id, &format!("tokens-{kind}"));
    let title = if kind == "slack" {
        "Change tokens"
    } else {
        "Change token"
    };
    let summary = row()
        .gap(SPACE_2)
        .align(Align::Center)
        .radius(RADIUS_S)
        .cursor(weft::Cursor::Pointer)
        .child(controls::chevron(open, k.fg_muted))
        .child(words(title, SIZE_UI, LEADING, k.fg));
    card = card.child(controls::fold(
        format!("channels-{kind}-tokens"),
        summary,
        open,
        toggle,
        || under_control(token_fields(cx, app, k, bot, of, c)),
    ));

    let mut buttons = Vec::new();
    if code.is_none() {
        let b = bot_id.clone();
        buttons.push(
            forms::action(
                k,
                format!("channels-{kind}-pair"),
                "Pair a chat",
                Kind::Fill,
                false,
                true,
            )
            .on_press(move |app: &mut App| pair(app, &b, kind)),
        );
    }
    let token = key(&bot.id, &format!("token-{kind}"));
    if let Some(saved) = forms::saved(app, k, &token) {
        buttons.push(saved.key(format!("channels-{kind}-saved")));
    }
    // What takes away is apart from the rest, at the end.
    buttons.push(el().grow(1.0));
    let (b, remove) = (
        bot_id.clone(),
        if kind == "slack" {
            "Remove tokens"
        } else {
            "Remove token"
        },
    );
    buttons.push(
        forms::action(
            k,
            format!("channels-{kind}-remove"),
            remove,
            Kind::Danger,
            false,
            true,
        )
        .label(format!("Remove the {name_of} token"))
        .on_press(move |app: &mut App| remove_token(app, &b, kind)),
    );
    card = card.child(forms::actions(buttons));
    if let Some((_, at)) = &app.channels.pairing
        && at.contains(&format!("pair-{kind}-"))
        && let Some(why) = saves.error(at)
    {
        card = card.child(addons::error_line(k, why));
    }
    if let Some(why) = saves.error(&key(&bot.id, &format!("chat-{kind}"))) {
        card = card.child(addons::error_line(k, why));
    }
    card
}

/// What can be written in a chat besides what the bot is asked, shut until wanted.
fn commands(app: &App, k: &Tokens, bot: &Bot) -> V {
    let (open, toggle) = folded(app, &bot.id, "commands");
    let summary = row()
        .gap(SPACE_2)
        .align(Align::Center)
        .radius(RADIUS_S)
        .cursor(weft::Cursor::Pointer)
        .child(controls::chevron(open, k.fg_muted))
        .child(words(
            "What you can write in a chat",
            SIZE_UI,
            LEADING,
            k.fg,
        ));
    let fold = controls::fold("channels-commands", summary, open, toggle, || {
        let lines = COMMANDS.iter().map(|&(command, does)| {
            row()
                .gap(SPACE_2)
                .child(
                    mono(command, SIZE_SMALL, LEADING, k.fg)
                        .w(COMMAND_W)
                        .shrink(0.0),
                )
                .child(words(does, SIZE_UI, LEADING, k.fg_muted).w(0.0).grow(1.0))
        });
        under_control(vec![
            col().gap(SPACE_1).children(lines),
            addons::small(
                k,
                "In Slack, type a space before the /, or Slack takes it for a command of its own.",
            ),
        ])
    });
    card(k, "channels-help".to_owned()).child(fold)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_counts_down_in_whole_seconds_and_stops_at_nought() {
        assert_eq!(seconds_left(300_000, 0), 300);
        assert_eq!(seconds_left(300_000, 1_400), 299);
        assert_eq!(seconds_left(300_000, 400_000), 0);
    }

    #[test]
    fn the_time_left_is_minutes_and_two_digits_of_seconds() {
        assert_eq!(clock(300), "5:00");
        assert_eq!(clock(61), "1:01");
        assert_eq!(clock(9), "0:09");
    }

    #[test]
    fn the_connected_apps_come_first_and_an_app_the_page_does_not_offer_is_left_out() {
        let channel = |kind: &str, has_token, connected| Channel {
            kind: kind.to_owned(),
            has_token,
            pairing: false,
            chats: Vec::new(),
            error: None,
            connected,
            account: None,
            allow_groups: false,
        };
        let listed = [
            channel("telegram", false, false),
            channel("discord", true, false),
            channel("slack", true, true),
            channel("imessage", false, false),
        ];
        let order: Vec<&str> = in_order(&listed).iter().map(|(a, _)| a.kind).collect();
        assert_eq!(order, ["slack", "discord", "telegram"]);
    }

    #[test]
    fn seconds_left_handles_extreme_timestamps_without_overflow() {
        assert_eq!(seconds_left(i64::MIN, 0), 0);
        assert_eq!(seconds_left(i64::MIN, i64::MAX), 0);
        assert!(seconds_left(i64::MAX, i64::MIN) > 0);
        assert!(seconds_left(0, i64::MIN) > 0);
    }

    #[test]
    fn sync_removes_failed_token_save_from_sending_without_clearing_field() {
        let gone =
            std::env::temp_dir().join(format!("bate-channels-test-{}.sock", std::process::id()));
        let mut app = App::new(
            crate::bridge::Bridge::start(gone),
            crate::zone::Zone::Fixed(0),
            Some(crate::app::picture_now()),
            None,
        );
        app.state.open = Some(crate::state::Open {
            bot: "b1".to_owned(),
            conversation: None,
        });
        let token_key = key("b1", "token-telegram");
        app.forms.set(&token_key, "draft-token");
        app.channels.sending.push("telegram".to_owned());
        app.state.pages.saves.failed(
            &token_key,
            crate::resource::Failure {
                message: "invalid token".to_owned(),
                code: "invalid".to_owned(),
            },
        );
        sync(&mut app);
        assert!(app.channels.sending.is_empty());
        assert_eq!(app.forms.value(&token_key, ""), "draft-token");
    }
}
