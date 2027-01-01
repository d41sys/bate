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
    if let Some(asked) = &app.deleting
        && app.state.pages.saves.output(&asked.key()).is_some()
    {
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
        "{name} keeps its memory notes and the files in its folder. What it told another bot stays \
         with that bot. The approval log and the usage stay too."
    );
    if bot.is_some_and(|b| b.agent.is_some()) {
        stays.push_str(" The agent it runs on may keep a record of its own.");
    }
    let mut body = col()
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
        .child(words(stays, SIZE_UI, LEADING, k.fg_muted));
    if let Some(why) = saves.error(&asked.key()) {
        body = body.child(forms::error(k, why));
    }
    let free = !saves.busy(&asked.key());
    let cancel = "conversation-delete-cancel";
    let actions = row()
        .gap(SPACE_2)
        .child(forms::action(k, cancel, "Cancel", forms::Kind::Fill, false, true).on_press(close))
        .child(
            action(
                k,
                "conversation-delete-go".to_owned(),
                "Delete",
                Kind::Destroy,
                false,
                free,
            )
            .on_press(go),
        );
    let ask = crate::dialog::Ask {
        key: "conversation-delete".to_owned(),
        title: "Delete this conversation?".to_owned(),
        body,
        actions,
        // A stray Enter does not delete.
        focus: Some(cancel.to_owned()),
    };
    crate::dialog::dialog(k, cx, ask, close).into()
}
