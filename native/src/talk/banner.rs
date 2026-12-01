//! The paused banner (`.banner.actions` of `Chat.tsx`): "<bot> is paused." and a small Resume, over
//! the message box. While the bot is paused the box says "Resume the bot to send a message" and
//! sending is not offered (`App::submit`, the Send button), as the page has it.

use super::RESUME_KEY;
use crate::app::App;
use crate::forms::{self, Kind};
use crate::state::Bot;
use crate::tokens::*;
use crate::view::column_in;
use serde_json::json;
use weft::{Align, El, Role, col, row, text};

type V = El<App>;

/// The key of the Resume button.
pub const RESUME: &str = "resume";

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
