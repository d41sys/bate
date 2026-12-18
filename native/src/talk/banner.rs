//! The paused banner (`.banner.actions` of `Chat.tsx`): "<bot> is paused." and a small Resume,
//! and the conditional browser takeover banner ("You have control of the browser" + "Hand back"),
//! both rendered over the message box only when active.

use super::{HAND_BACK_KEY, RESUME_KEY};
use crate::app::App;
use crate::forms::{self, Kind};
use crate::state::Bot;
use crate::tokens::*;
use crate::view::column_in;
use serde_json::json;
use weft::{Align, El, Justify, Role, Shadow, col, row, text};

type V = El<App>;

/// The key of the Resume button.
pub const RESUME: &str = "resume";
/// The key of the Hand back button in the chat browser takeover banner.
pub const HAND_BACK: &str = "hand-back-browser";
/// The key of the Keep conversation (Promote) button on an ephemeral conversation banner.
pub const PROMOTE: &str = "promote-conversation";

/// The person resumes the bot: `set_paused` with `paused: false`; `bots_changed` follows, and the
/// banner goes with it. A refusal is said under the banner.
pub fn resume(app: &mut App) {
    let Some(open) = &app.state.open else {
        return;
    };
    let fields = json!({"bot": open.bot, "paused": false});
    app.run(RESUME_KEY, "set_paused", fields, &[]);
}

/// `p.banner.actions`: who is paused, and Resume; none while the bot is not.
pub fn banner(app: &App, k: &Tokens, bot: &Bot) -> Option<V> {
    if !bot.paused {
        return None;
    }
    let words = format!("{} is paused.", bot.name);
    let line = row()
        .key("paused")
        .role(Role::Status)
        .label(words.clone())
        .gap(SPACE_2)
        .align(Align::Center)
        .pad_xy(SPACE_4, SPACE_3)
        .radius(RADIUS_M)
        .fill(k.bg_soft)
        .child(
            text(words)
                .font_size(SIZE_UI)
                .line_height(LEADING)
                .color(k.fg),
        )
        .child(
            forms::action(
                k,
                RESUME,
                "Resume",
                Kind::Fill,
                true,
                !app.state.pages.saves.busy(RESUME_KEY),
            )
            .on_press(resume),
        );
    let mut out = col()
        .key("paused-box")
        .shrink(0.0)
        .child(column_in(crate::starters::lane(app), line));
    if let Some(failure) = forms::failure(app, k, RESUME_KEY) {
        out = out.child(column_in(crate::starters::lane(app), failure));
    }
    Some(out.pad_xy(0.0, SPACE_2))
}

/// The person hands the open bot's browser back: `hand_back_browser`; `bots_changed` follows, and
/// the banner goes with it. A refusal is said under the banner.
pub fn hand_back(app: &mut App) {
    let Some(open) = &app.state.open else {
        return;
    };
    let fields = json!({"bot": open.bot});
    app.run(HAND_BACK_KEY, "hand_back_browser", fields, &[]);
}

/// Compact Zinc/amber banner over the message box while the person controls the bot's browser;
/// renders nothing when `bot.browser_taken` is false.
pub fn browser_banner(app: &App, k: &Tokens, bot: &Bot) -> Option<V> {
    if !bot.browser_taken {
        return None;
    }
    let words = "You have control of the browser";
    let line = row()
        .key("browser-taken")
        .role(Role::Status)
        .label(words)
        .gap(SPACE_2)
        .align(Align::Center)
        .justify(Justify::SpaceBetween)
        .pad_xy(SPACE_4, SPACE_2)
        .radius(RADIUS_M)
        .fill(k.warn_soft)
        .shadow(Shadow::inset(0.0, 0.0, 0.0, 1.0, k.warn.with_alpha(0.32)))
        .child(
            text(words)
                .font_size(SIZE_UI)
                .line_height(LEADING)
                .weight(500)
                .color(k.warn),
        )
        .child(
            forms::action(
                k,
                HAND_BACK,
                "Hand back",
                Kind::Fill,
                true,
                !app.state.pages.saves.busy(HAND_BACK_KEY),
            )
            .on_press(hand_back),
        );
    let mut out = col()
        .key("browser-taken-box")
        .shrink(0.0)
        .child(column_in(crate::starters::lane(app), line));
    if let Some(failure) = forms::failure(app, k, HAND_BACK_KEY) {
        out = out.child(column_in(crate::starters::lane(app), failure));
    }
    Some(out.pad_xy(0.0, SPACE_1))
}

/// Compact Zinc banner shown while the open conversation is temporary (ephemeral), with a
/// "Keep conversation" action calling `promote_conversation`.
pub fn ephemeral_banner(app: &App, k: &Tokens) -> Option<V> {
    let conv = app.open_conversation_meta()?;
    if !conv.ephemeral {
        return None;
    }
    let words = "Temporary conversation — off the record and not saved to memory.";
    let line = row()
        .key("ephemeral-banner")
        .role(Role::Status)
        .label(words)
        .gap(SPACE_2)
        .align(Align::Center)
        .justify(Justify::SpaceBetween)
        .pad_xy(SPACE_4, SPACE_2)
        .radius(RADIUS_M)
        .fill(k.bg_soft)
        .shadow(Shadow::inset(0.0, 0.0, 0.0, 1.0, k.border))
        .child(
            text(words)
                .font_size(SIZE_SMALL)
                .line_height(LEADING_SMALL)
                .color(k.fg_muted)
                .w(0.0)
                .grow(1.0),
        )
        .child(
            forms::action(k, PROMOTE, "Keep conversation", Kind::Fill, true, true)
                .on_press(|app: &mut App| app.promote_open_conversation()),
        );
    Some(
        col()
            .key("ephemeral-box")
            .shrink(0.0)
            .pad_xy(0.0, SPACE_1)
            .child(column_in(crate::starters::lane(app), line)),
    )
}
