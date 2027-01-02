//! Whose model the message box shows: the open conversation's own, else the bot's. What is picked
//! there is for this conversation; the first pick for a bot that has no model at all is the bot's.

use crate::app::App;

/// The model and thinking effort the open conversation runs on.
#[derive(Default)]
pub struct Shown<'a> {
    /// Empty: the app's default.
    pub model: &'a str,
    pub effort: &'a str,
    /// What the model was found to take none of (`modelLacks`).
    pub lacks: &'a [String],
    /// It is the conversation's own, not the bot's.
    pub own: bool,
}

impl App {
    pub fn shown_model(&self) -> Shown<'_> {
        let talk = self.open_conversation_meta();
        if let Some(talk) = talk
            && let Some(model) = &talk.model
        {
            return Shown {
                model,
                effort: talk.effort.as_deref().unwrap_or_default(),
                lacks: &talk.model_lacks,
                own: true,
            };
        }
        self.bot().map_or_else(Shown::default, |bot| Shown {
            model: bot.chosen_model(),
            effort: bot.chosen_effort(),
            lacks: &bot.model_lacks,
            own: false,
        })
    }

    fn set_model(&mut self, model: &str, effort: &str) {
        let Some(talk) = self
            .state
            .open
            .as_ref()
            .and_then(|o| o.conversation.clone())
        else {
            return;
        };
        let requests = self.state.set_model(Some(&talk), model, effort);
        self.send_all(requests);
    }

    /// The open conversation uses `model` from its next turn (empty: the bot's). A bot without any
    /// model gets it: else what nobody asks here, a routine or a chat app, would go on failing.
    pub fn pick_model(&mut self, model: &str) {
        let mut effort = self.shown_model().effort.to_owned();
        if let Some(offered) = self.bot().and_then(crate::state::Bot::offered)
            && !offered.efforts.iter().any(|e| e.value == effort)
        {
            effort.clear();
        }
        let needed = self.bot().is_some_and(|b| b.needs_model) && !self.shown_model().own;
        if needed && !model.is_empty() {
            let requests = self.state.set_model(None, model, &effort);
            self.send_all(requests);
        } else {
            self.set_model(model, &effort);
        }
        self.close_popover();
    }

    /// The thinking effort of the model the open conversation has (`""`: the default one).
    pub fn pick_effort(&mut self, effort: &str) {
        let Some(bot) = self.bot() else {
            return;
        };
        let known = match bot.offered() {
            Some(offered) => offered.efforts.iter().any(|e| e.value == effort),
            None => effort.is_empty() || crate::models::EFFORTS.contains(&effort),
        };
        let model = self.shown_model().model.to_owned();
        if !model.is_empty() && known {
            self.set_model(&model, effort);
        }
    }

    /// The open conversation's own model becomes the bot's, which it then uses too.
    pub fn make_bots_model(&mut self) {
        let shown = self.shown_model();
        let (model, effort) = (shown.model.to_owned(), shown.effort.to_owned());
        let requests = self.state.set_model(None, &model, &effort);
        self.send_all(requests);
        self.pick_model("");
    }

    /// The bot goes back to the app's default.
    pub fn clear_bots_model(&mut self) {
        let requests = self.state.set_model(None, "", "");
        self.send_all(requests);
        self.close_popover();
    }
}
