//! The meetings recorded with Bate that a bot holds, in its Settings: when, how large, the way to
//! the conversation, and Delete recording. Nothing here is deleted by itself.

use crate::app::App;
use crate::bot_settings_rows::{Ctx, row_of};
use crate::forms::{self, Kind};
use crate::meeting::{self, Listed};
use crate::tokens::*;
use crate::{addons, controls, conversations};
use weft::{Align, El, row};

type V = El<App>;

/// The recordings of the bot, the newest first.
fn all(cx: Ctx<'_>) -> Vec<Listed> {
    let pages = &cx.app.state.pages;
    (pages.get(&meeting::listed_key(&cx.bot.id))).map_or_else(Vec::new, meeting::listed)
}

/// Whether the page has the group.
pub fn there(cx: Ctx<'_>) -> bool {
    !all(cx).is_empty()
}

/// `Recordings`, when there is any.
pub fn recordings(cx: Ctx<'_>) -> Option<V> {
    let rows: Vec<V> = all(cx).iter().map(|of| line(cx, of)).collect();
    (!rows.is_empty()).then(|| forms::group(cx.k, "recordings", "Recordings", rows))
}

fn line(cx: Ctx<'_>, of: &Listed) -> V {
    let (app, k, bot) = (cx.app, cx.k, &cx.bot.id);
    let when = meeting::when(app, &of.name);
    let id = meeting::conversation_of(app, of);
    let conversation =
        (app.state.conversations_of(bot).iter()).find(|c| Some(&c.id) == id.as_ref());
    let title = conversation.map(conversations::label);
    let unsent = meeting::unsent(app, bot, of);
    let mut hint = addons::size_text(of.bytes);
    if let Some(title) = title {
        hint.push_str(&format!(", in “{title}”"));
    }
    if unsent {
        hint.push_str(". Its message is not sent yet.");
    } else if of.in_turn {
        hint.push_str(". The bot is working with it.");
    }
    let open = conversation.map(|c| {
        let (bot, id) = (bot.clone(), c.id.clone());
        let label = format!("Open the conversation “{}”", conversations::label(c));
        controls::small(
            k,
            cx.key(&format!("recording-open-{}", of.name)),
            &label,
            "Open",
            false,
        )
        .on_press(move |app: &mut App| app.open_conversation(&bot, &id))
    });
    // No Delete while a message needs it: it is taken out of the message, or sent, and the bot is
    // done with it, first.
    let delete = (!unsent && !of.in_turn).then(|| {
        let key = cx.key(&format!("recording-delete-{}", of.name));
        meeting::delete_listed(app, k, &key, Kind::Fill, bot, of)
    });
    let error = app.state.pages.saves.error(&meeting::deleting(&of.name));
    row_of(cx, &when)
        .hint(hint.as_str())
        .error(error.map(str::to_owned))
        .control(
            row()
                .gap(SPACE_2)
                .align(Align::Center)
                .children(open)
                .children(delete),
        )
}
