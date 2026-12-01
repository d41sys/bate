//! What the conversation has beyond its messages: find, the context meter, going to the latest
//! message, the paused banner. (Later turns and the starters of an empty conversation are the
//! other half of what `Chat.tsx` has around the log.)
//!
//! Each part is a submodule with its own state in [`Page`], and the view reads it; the window's
//! own handlers call the functions named here (`open_find`, `to_end`, `took_in`, `forget`).

mod banner;
mod find;
mod jump;
mod meter;

pub use banner::{banner, resume};
pub use find::{
    BAR as FIND, Find, INPUT as FIND_INPUT, bar as find_bar, close_find, item_at, marked,
    open_find, step, typed,
};
pub use jump::{JUMP, Jump, button as jump_button, scrolled, to_end};
pub use meter::{
    BOX as RING_BOX, LINE as RING_LINE, METER, NEAR as RING_NEAR, RADIUS as RING_RADIUS, meter,
};

use crate::app::App;
use weft::Act;

/// The key of the request that finds words in the conversation.
const FIND_KEY: &str = "chat:find";
/// The key of the change that resumes the bot.
pub const RESUME_KEY: &str = "chat:resume";

#[derive(Debug, Default)]
pub struct Page {
    pub find: Find,
    pub jump: Jump,
}

/// The conversation shown is another: what was found in the one before, and where it was being
/// read, is no longer true. The find bar stays as it is (it asks again in the new conversation).
pub fn forget(app: &mut App) {
    app.state.unwatch(FIND_KEY);
    app.state.unwatch(RESUME_KEY);
    app.talk.find.forget();
    app.talk.jump.reset();
}

/// The service's replies came in: a search that was asked for shows its first hit, and the one
/// that waited for the conversation to be known is asked now. Run after every line taken in.
pub fn took_in(app: &mut App, act: &mut Act) {
    read_top(app);
    find::took_in(app, act);
}

/// The row builder built the first row: the older page is asked for at the window's next turn,
/// whether or not the pointer moves (the person may stop scrolling at the top).
pub fn top_built(app: &App) {
    if app.state.more && app.talk.jump.poke() {
        app.later(|app, _| read_top(app));
    }
}

/// The log is read near its top while the service has older entries: the page before is asked for
/// (the page's `onScroll` does it at 300 px from the top). Weft has no scroll position, so the
/// list tells: it builds the first row only then (`Jump::built`). Run after every line taken in
/// and when the pointer passes from one row to another.
pub fn read_top(app: &mut App) {
    app.talk.jump.poked();
    if app.talk.jump.take_top() {
        app.read_older();
    }
}
