//! The paused banner (`.banner.actions` of `Chat.tsx`): "<bot> is paused." and a small Resume,
//! and the banner of the bot's browser (who has it, whether it records), both rendered over the
//! message box only when active.

use super::{HAND_BACK_KEY, RESUME_KEY};
use crate::app::App;
use crate::controls;
use crate::forms::{self, Kind};
use crate::state::Bot;
use crate::tokens::*;
use crate::view::column_in;
use serde_json::json;
use weft::{El, Role, col};

type V = El<App>;

/// The key of the Resume button.
pub const RESUME: &str = "resume";
/// The keys of the buttons of the browser's banner.
pub const HAND_BACK: &str = "hand-back-browser";
pub const TAKE_OVER: &str = "take-over-browser";
pub const SHOW_BROWSER: &str = "show-browser";
pub const STOP_RECORDING: &str = "stop-recording";
pub const DISCARD_RECORDING: &str = "discard-recording";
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
    let line = controls::banner(k, &words, false)
        .key("paused")
        .role(Role::Status)
        .label(words.clone())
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
        .child(column_in(crate::tokens::THREAD_W, line));
    if let Some(failure) = forms::failure(app, k, RESUME_KEY) {
        out = out.child(column_in(crate::tokens::THREAD_W, failure));
    }
    Some(out.pad_xy(0.0, SPACE_2))
}

/// What the person does with the open bot's browser: `command` is `hand_back_browser`,
/// `take_over_browser` or `show_browser`; `bots_changed` follows what it changes. A refusal is
/// said under the banner.
fn browser(app: &mut App, command: &'static str) {
    let Some(open) = &app.state.open else {
        return;
    };
    let fields = json!({"bot": open.bot});
    app.run(HAND_BACK_KEY, command, fields, &[]);
}

/// The banner over the message box while the person has the bot's browser, records in it, or
/// the bot uses it; nothing otherwise. Who has it is the service's word (`list_bots`).
pub fn browser_banner(app: &App, k: &Tokens, bot: &Bot) -> Option<V> {
    let name = &bot.name;
    let here = app
        .state
        .open
        .as_ref()
        .and_then(|o| o.conversation.as_deref());
    let button = |key: &'static str, label: &str| {
        forms::action(
            k,
            key,
            label,
            Kind::Fill,
            true,
            !app.state.pages.saves.busy(HAND_BACK_KEY),
        )
    };
    let open = || {
        button(SHOW_BROWSER, "Show browser").on_press(|app: &mut App| browser(app, "show_browser"))
    };
    // Said only while a call of the bot's does wait.
    let waits = if bot.browser_waiting {
        format!(" {name} waits.")
    } else {
        String::new()
    };
    // Show browser is first in each.
    let (words, warns, buttons) = if bot.recording {
        let stopping = app
            .skills
            .stopping
            .as_ref()
            .is_some_and(|(_, of)| *of == bot.id);
        let words = if stopping {
            "Stopping…".to_owned()
        } else if bot.browser_closed {
            format!("{name}'s browser is closed. Stop to review what was recorded.{waits}")
        } else {
            format!("Recording what you do in {name}'s browser.{waits}")
        };
        let id = bot.id.clone();
        let stop = forms::action(
            k,
            STOP_RECORDING,
            "Stop",
            Kind::Fill,
            true,
            app.skills.stopping.is_none(),
        )
        .on_press(move |app: &mut App| crate::skills::stop_recording(app, &id));
        let id = bot.id.clone();
        // Asked once: a press beside Stop loses every step.
        let sure = app.skills.discarding.as_deref() == Some(bot.id.as_str());
        let discard = forms::action(
            k,
            DISCARD_RECORDING,
            if sure { "Discard all steps" } else { "Discard" },
            Kind::Ghost,
            true,
            !app.state.pages.saves.busy(HAND_BACK_KEY),
        )
        .on_press(move |app: &mut App| {
            if app.skills.discarding.take().as_deref() != Some(id.as_str()) {
                app.skills.discarding = Some(id.clone());
                return;
            }
            // The Stop still waited for is thrown away with the rest: its refusal is not news.
            app.skills.stopping.take_if(|(_, of)| *of == id);
            let fields = json!({"bot": id, "discard": true});
            app.run(HAND_BACK_KEY, "stop_recording", fields, &[]);
        });
        (words, true, vec![open(), stop, discard])
    } else if bot.browser_taken {
        let words = if bot.browser_closed {
            format!("You have {name}'s browser, which is closed.{waits}")
        } else {
            format!("You have {name}'s browser.{waits}")
        };
        let back = button(HAND_BACK, "Hand it back")
            .on_press(|app: &mut App| browser(app, "hand_back_browser"));
        (words, true, vec![open(), back])
    } else {
        let used = bot.browser_use.as_deref()?;
        let words = if here == Some(used) {
            format!("{name} is using its browser.")
        } else {
            format!("{name} is using its browser in another conversation.")
        };
        let take = button(TAKE_OVER, "Take over")
            .on_press(|app: &mut App| browser(app, "take_over_browser"));
        (words, false, vec![open(), take])
    };
    let line = controls::banner(k, &words, warns)
        .key("browser-banner")
        .role(Role::Status)
        .label(words.clone())
        .children(buttons);
    let mut out = col()
        .key("browser-banner-box")
        .shrink(0.0)
        .child(column_in(crate::tokens::THREAD_W, line));
    if let Some(failure) = forms::failure(app, k, HAND_BACK_KEY) {
        out = out.child(column_in(crate::tokens::THREAD_W, failure));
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
    let line = controls::banner(k, words, false)
        .key("ephemeral-banner")
        .role(Role::Status)
        .label(words)
        .child(
            forms::action(k, PROMOTE, "Keep conversation", Kind::Fill, true, true)
                .on_press(|app: &mut App| app.promote_open_conversation()),
        );
    Some(
        col()
            .key("ephemeral-box")
            .shrink(0.0)
            .pad_xy(0.0, SPACE_1)
            .child(column_in(crate::tokens::THREAD_W, line)),
    )
}
