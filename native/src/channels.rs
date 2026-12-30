//! A bot's Channels (`Channels.tsx`): writing to the bot from Telegram or Discord. Each has its
//! bot token (saved, never shown again), the chats that may write, and a code to pair one more.
//!
//! What the service says is the watched resource `channels:<bot>:list` (`get_channels`, read again
//! at each `channels_changed` of the bot). A change is kept under its own key, so that its
//! "Saved" or its refusal is by the control that made it: `channels:<bot>:token-<kind>` for the
//! token, `…:pair-<kind>-<n>` for a pairing, `…:chat-<kind>` for removing a chat.

use crate::addons::{self, Flow};
use crate::app::App;
use crate::brand_icons::{BrandNamespace, brand_glyph};
use crate::controls::words;
use crate::forms::{self, Kind};
use crate::panel::page;
use crate::resource::Resource;
use crate::state::Bot;
use crate::tokens::*;
use serde::Deserialize;
use serde_json::json;
use weft::{Align, Cx, El, col, el, row};

type V = El<App>;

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

fn name_of(kind: &str) -> &str {
    match kind {
        "telegram" => "Telegram",
        "discord" => "Discord",
        other => other,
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

fn set_token(app: &mut App, bot: &str, kind: &str, token: &str) {
    let at = key(bot, &format!("token-{kind}"));
    app.channels.sending.push(kind.to_owned());
    let list = key(bot, "list");
    app.run(
        &at,
        "set_channel",
        json!({"bot": bot, "kind": kind, "token": token}),
        &[&list],
    );
}

fn remove_token(app: &mut App, bot: &str, kind: &str) {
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
    for c in channels.iter().flatten() {
        flow.push(SPACE_4, 0.0, one(cx, app, k, bot, c));
    }
    page("channels-page", flow.flush().col())
}

/// One chat app: its name over a card with the token, what can be done with it, the code of a
/// pairing and the chats that may write.
fn one(cx: &Cx, app: &App, k: &Tokens, bot: &Bot, c: &Channel) -> V {
    let name = name_of(&c.kind);
    let (token, kind, bot_id) = (
        key(&bot.id, &format!("token-{}", c.kind)),
        c.kind.clone(),
        bot.id.clone(),
    );
    let head = row()
        .gap(SPACE_2)
        .align(Align::Center)
        .children(brand_glyph(
            BrandNamespace::Channel,
            &c.kind,
            ICON,
            k.fg_muted,
        ))
        .child(forms::heading(k, name));
    let mut card = col()
        .key(format!("channels-{kind}"))
        .pad(SPACE_4)
        .gap(SPACE_3)
        .radius(RADIUS_L)
        .fill(k.bg_card);

    let typed = app.forms.value(&token, "").to_owned();
    let can = !typed.trim().is_empty();
    let (b, kd, tk) = (bot_id.clone(), kind.clone(), token.clone());
    let field = forms::field(app, k, &token, &format!("{name} bot token"), "")
        .masked(true)
        .placeholder(if c.has_token { "saved" } else { "" })
        .on_submit(move |app: &mut App, _| {
            let text = app.forms.value(&tk, "").to_owned();
            if !text.trim().is_empty() {
                set_token(app, &b, &kd, &text);
            }
        })
        .build(cx);
    let (b, kd, tk) = (bot_id.clone(), kind.clone(), token.clone());
    let save = crate::routines::go_button(
        k,
        &format!("channels-{kind}-save"),
        "Save",
        can,
        move |app| {
            let text = app.forms.value(&tk, "").to_owned();
            set_token(app, &b, &kd, &text);
        },
    );
    let mut given = col()
        .gap(SPACE_1)
        .child(words("Bot token", SIZE_UI, LEADING, k.fg))
        .child(
            row()
                .gap(SPACE_2)
                .align(Align::Center)
                .child(field.w(0.0).grow(1.0))
                .child(save),
        );
    if c.has_token {
        given = given.child(addons::small(
            k,
            "A saved token is never shown again; enter a new one to change it.",
        ));
    }
    if let Some(why) = app.state.pages.saves.error(&token) {
        given = given.child(addons::small_error(k, why));
    }
    card = card.child(given);
    if let Some(error) = &c.error {
        card = card.child(addons::error_line(
            k,
            &format!("{name} is not connected: {error}"),
        ));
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
                        "Send this code to the bot in {name} ({} left):",
                        clock(*left)
                    ),
                    SIZE_UI,
                    LEADING,
                    k.fg,
                ))
                .child(forms::code(k, &format!("channels-{kind}-code"), &code.code)),
        );
    }
    if !c.chats.is_empty() {
        let rows = c.chats.iter().map(|chat| {
            let (b, kd, id) = (bot_id.clone(), kind.clone(), chat.chat.clone());
            addons::tile_line(
                addons::what_of(vec![words(&chat.name, SIZE_UI, LEADING, k.fg)]),
                vec![
                    forms::action(
                        k,
                        format!("channels-{kind}-chat-{}-remove", chat.chat),
                        "Remove",
                        Kind::Fill,
                        true,
                        true,
                    )
                    .label(format!("Remove {}", chat.name))
                    .on_press(move |app: &mut App| remove_chat(app, &b, &kd, &id)),
                ],
            )
            .key(format!("channels-{kind}-chat-{}", chat.chat))
            .min_h(ROW_H)
        });
        card = card.child(
            col()
                .child(addons::small(k, "Chats that may write"))
                .children(rows),
        );
    } else if c.has_token {
        card = card.child(addons::note(
            k,
            "No chat is paired yet. Choose Pair a chat, then send the code to the bot.",
        ));
    }

    let mut buttons = Vec::new();
    if c.has_token {
        if code.is_none() {
            let (b, kd) = (bot_id.clone(), kind.clone());
            buttons.push(
                forms::action(
                    k,
                    format!("channels-{kind}-pair"),
                    "Pair a chat",
                    Kind::Fill,
                    false,
                    true,
                )
                .on_press(move |app: &mut App| pair(app, &b, &kd)),
            );
        }
        if let Some(saved) = forms::saved(app, k, &token) {
            buttons.push(saved.key(format!("channels-{kind}-saved")));
        }
        // What takes away is apart from the rest, at the end.
        buttons.push(el().grow(1.0));
        let (b, kd) = (bot_id.clone(), kind.clone());
        buttons.push(
            forms::action(
                k,
                format!("channels-{kind}-remove"),
                "Remove token",
                Kind::Danger,
                false,
                true,
            )
            .label(format!("Remove the {name} token"))
            .on_press(move |app: &mut App| remove_token(app, &b, &kd)),
        );
    }
    if !c.has_token
        && let Some(saved) = forms::saved(app, k, &token)
    {
        buttons.push(saved.key(format!("channels-{kind}-saved")));
    }
    if !buttons.is_empty() {
        card = card.child(forms::actions(buttons));
    }
    if let Some((_, at)) = &app.channels.pairing
        && at.contains(&format!("pair-{kind}-"))
        && let Some(why) = app.state.pages.saves.error(at)
    {
        card = card.child(addons::error_line(k, why));
    }
    if let Some(why) = app
        .state
        .pages
        .saves
        .error(&key(&bot.id, &format!("chat-{kind}")))
    {
        card = card.child(addons::error_line(k, why));
    }
    col().gap(SPACE_2).child(head).child(card)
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
    fn a_kind_the_page_does_not_know_keeps_its_own_name() {
        assert_eq!(name_of("telegram"), "Telegram");
        assert_eq!(name_of("matrix"), "matrix");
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
