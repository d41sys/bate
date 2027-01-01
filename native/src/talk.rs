//! What the conversation has beyond its messages: find, the context meter, going to the latest
//! message, a question asked aside, the paused banner. (Later turns and the starters of an empty conversation are the
//! other half of what `Chat.tsx` has around the log.)
//!
//! Each part is a submodule with its own state in [`Page`], and the view reads it; the window's
//! own handlers call the functions named here (`open_find`, `to_end`, `took_in`, `forget`).

mod aside;
mod banner;
pub mod context;
mod find;
mod jump;
mod meter;
pub mod passage;

pub use aside::{
    ASK, Aside, CARD as ASIDE, INPUT as ASIDE_INPUT, card as aside_card, open_aside,
    refused as aside_refused, refused_by as aside_refused_by,
};
pub use banner::{
    HAND_BACK, PROMOTE, SHOW_BROWSER, STOP_RECORDING, TAKE_OVER, banner, browser_banner,
    ephemeral_banner, resume,
};
pub use context::{
    BUTTON as CONTEXT_BUTTON, POPOVER as CONTEXT_POPOVER, REFRESH as CONTEXT_REFRESH,
    button as context_button, popover as context_popover,
};
pub use find::{
    BAR as FIND, Find, INPUT as FIND_INPUT, bar as find_bar, close_find, item_at, marked,
    open_find, reach, step, typed,
};
pub use jump::{JUMP, Jump, button as jump_button, scrolled, to_end};
pub use meter::{METER, NEAR as RING_NEAR, meter};

use crate::app::App;
use weft::Act;

/// The key of the request that finds words in the conversation.
const FIND_KEY: &str = "chat:find";
/// The key of the change that resumes the bot.
pub const RESUME_KEY: &str = "chat:resume";
/// The key of the change that hands the bot's browser back.
pub const HAND_BACK_KEY: &str = "chat:hand-back";

#[derive(Debug, Default)]
pub struct Page {
    pub find: Find,
    pub jump: Jump,
    pub aside: Aside,
}

/// The conversation shown is another: what was found in the one before, and where it was being
/// read, is no longer true. The find bar stays as it is (it asks again in the new conversation).
pub fn forget(app: &mut App) {
    app.state.unwatch(FIND_KEY);
    app.state.unwatch(RESUME_KEY);
    app.state.unwatch(HAND_BACK_KEY);
    app.talk.find.forget();
    app.talk.jump.reset();
    aside::forget(app);
}

/// The service's replies came in: a search that was asked for shows its first hit, and the one
/// that waited for the conversation to be known is asked now. Run after every line taken in.
pub fn took_in(app: &mut App, act: &mut Act) {
    find::took_in(app, act);
    aside::took_in(app);
}
