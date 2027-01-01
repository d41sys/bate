//! What a bot or a helper does now, said long enough to be read. Quick calls come many a second; a
//! name once shown stays [`HOLD`] seconds, then the newest takes its place, and those between are
//! not shown. What is not such a name (a question, a stop, an error, the end) never waits.

use crate::app::App;
use crate::attention::{self, AttentionItem, Helper};
use crate::call_words;
use crate::live_strip;
use std::collections::HashMap;
use weft::Act;

/// How long a name stays at the least, in seconds.
pub const HOLD: f32 = 1.0;

/// The names shown, each under its place.
#[derive(Default)]
pub struct Names(HashMap<String, Name>);

struct Name {
    says: Says,
    /// Its time is not over.
    held: bool,
}

/// A name, and the number of its step where that is shown with it.
type Says = (String, usize);

impl Names {
    /// What stands at `place` now that `newest` is the newest there.
    pub fn at(&self, place: &str, newest: Says) -> Says {
        match self.0.get(place) {
            Some(name) => name.says.clone(),
            None => newest,
        }
    }
}

/// The place of the strip over the message box of `bot`'s `conversation`.
pub fn strip(bot: &str, conversation: Option<&str>) -> String {
    format!("strip/{bot}/{}", conversation.unwrap_or_default())
}

/// The place of the card of a turn that runs.
pub fn card(item: &AttentionItem) -> String {
    format!("card/{}/{}", item.bot, item.conversation)
}

/// The place of the line of one of its helpers.
pub fn line(item: &AttentionItem, helper: &Helper) -> String {
    format!("line/{}/{}/{}", item.bot, item.conversation, helper.agent)
}

/// The newest name at every place.
fn newest(app: &App) -> Vec<(String, Says)> {
    let mut all = Vec::new();
    if let Some(bot) = app.bot()
        && let Some(status) = live_strip::status(app, bot)
    {
        let conversation = app
            .state
            .open
            .as_ref()
            .and_then(|o| o.conversation.as_deref());
        all.push((strip(&bot.id, conversation), (status.summary, status.step)));
    }
    for item in app.state.attention.iter().flatten().filter(|i| i.busy) {
        if let Some(step) = attention::own_step(item) {
            all.push((card(item), (call_words::now(step), 0)));
        }
        for helper in &item.agents {
            if let Some(step) = &helper.step {
                all.push((line(item, helper), (call_words::now(step), 0)));
            }
        }
    }
    all
}

/// Puts the newest names where the time of the old ones is over, and forgets the places that are
/// gone. Called once the window has taken in its lines, and when a name's time is over.
pub fn follow(app: &mut App, act: &mut Act) {
    let mut old = std::mem::take(&mut app.names.0);
    for (place, says) in newest(app) {
        let name = match old.remove(&place) {
            // The same words at a later step are nothing new to read.
            Some(was) if was.says.0 == says.0 => Name { says, ..was },
            Some(was) if was.held => was,
            _ => {
                let over = place.clone();
                act.after(format!("name/{place}"), HOLD, move |app: &mut App, act| {
                    if let Some(name) = app.names.0.get_mut(&over) {
                        name.held = false;
                    }
                    follow(app, act);
                });
                Name { says, held: true }
            }
        };
        app.names.0.insert(place, name);
    }
}
