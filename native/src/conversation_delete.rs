//! The question before a conversation is deleted for good (`delete_conversation`): it names the
//! conversation, and says what goes and what stays.

use crate::app::App;
use crate::controls::{Kind, action, words};
use crate::conversations::{self, Conversation};
use crate::forms;
use crate::tokens::*;
use serde_json::json;
use weft::{Cx, El, col, row};

/// The conversation that is asked about.
pub struct Asked {
    bot: String,
    conversation: String,
    label: String,
}

impl Asked {
    fn key(&self) -> String {
        format!("conversation-delete:{}", self.conversation)
    }
}

/// Asks whether `c`, one of the open bot's, is to be deleted.
pub fn ask(app: &mut App, c: &Conversation) {
    let Some(bot) = app.state.open.as_ref().map(|o| o.bot.clone()) else {
        return;
    };
    app.close_popover();
    let asked = Asked {
        bot,
        conversation: c.id.clone(),
        label: conversations::label(c).to_owned(),
    };
    app.state.pages.saves.clear(&asked.key());
    app.state.pages.saves.forget_output(&asked.key());
    app.deleting = Some(asked);
}

/// The question goes once the service says that the conversation is gone.
pub fn follow(app: &mut App) {
    let Some(asked) = &app.deleting else {
        return;
    };
    let saves = &app.state.pages.saves;
    let gone = saves.output(&asked.key()).is_some();
    let left = (saves.failure(&asked.key())).is_some_and(|f| f.code == "not_all_deleted");
    if gone || left {
        app.search.forget(&asked.conversation);
    }
    if gone {
        app.deleting = None;
    }
}

fn close(app: &mut App) {
    app.deleting = None;
}

fn go(app: &mut App) {
    let Some(asked) = &app.deleting else {
        return;
    };
    let fields = json!({"bot": asked.bot, "conversation": asked.conversation});
    app.run(&asked.key(), "delete_conversation", fields, &[]);
}

/// The question over the window, when one is asked.
pub fn dialog(app: &App, cx: &Cx, k: &Tokens) -> Vec<El<App>> {
    let Some(asked) = &app.deleting else {
        return Vec::new();
    };
    let saves = &app.state.pages.saves;
    let bot = app.state.bots.iter().find(|b| b.id == asked.bot);
    let name = bot.map_or("The bot", |b| b.name.as_str());
    let mut stays = format!(
        "{name} keeps its memory notes and the files in its folder. A recorded meeting stays too, and \
         is listed in the bot's settings. What it told another bot stays \
         with that bot. The approval log and the usage stay too. A copy of its data \
         that Bate made before an update may still hold this conversation."
    );
    if bot.is_some_and(|b| b.agent.is_some()) {
        stays.push_str(" The agent it runs on may keep a record of its own.");
    }
    let failure = saves.failure(&asked.key());
    // It is deleted, and a file of it could not be: there is nothing more to ask.
    let left = failure.filter(|f| f.code == "not_all_deleted");
    let body = match left {
        Some(left) => col().child(words(
            format!(
                "Something of it is still on this Mac: {}. Bate tries again the next time it starts.",
                left.message
            ),
            SIZE_UI,
            LEADING,
            k.fg,
        )),
        None => col()
            .gap(SPACE_3)
            .child(words(
                format!(
                    "“{}” is deleted with all its messages. This cannot be undone.",
                    asked.label
                ),
                SIZE_UI,
                LEADING,
                k.fg,
            ))
            .child(words(stays, SIZE_UI, LEADING, k.fg_muted)),
    };
    let error = failure
        .filter(|_| left.is_none())
        .map(|why| forms::error(k, &why.message));
    let cancel = "conversation-delete-cancel";
    let free = !saves.busy(&asked.key());
    // Nothing is left to cancel once it is being deleted.
    let word = if left.is_some() || !free {
        "Close"
    } else {
        "Cancel"
    };
    let actions = row()
        .gap(SPACE_2)
        .child(forms::action(k, cancel, word, forms::Kind::Fill, false, true).on_press(close))
        .children(left.is_none().then(|| {
            action(
                k,
                "conversation-delete-go".to_owned(),
                // A large search index takes seconds to clear.
                if free { "Delete" } else { "Deleting…" },
                Kind::Destroy,
                false,
                free,
            )
            .on_press(go)
        }));
    let title = match left {
        Some(_) => "The conversation is deleted",
        None => "Delete this conversation?",
    };
    let ask = crate::dialog::Ask {
        key: "conversation-delete".to_owned(),
        title: title.to_owned(),
        body,
        error,
        actions,
        // A stray Enter does not delete.
        focus: Some(cancel.to_owned()),
    };
    crate::dialog::dialog(k, cx, ask, close).into()
}
