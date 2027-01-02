//! The model of one conversation (`set_model` with a `conversation`): what the person asks there
//! runs on it. Work that nobody asked for at the message box (a routine, a webhook, a channel, a
//! message of another bot, a room) runs on the bot's, also in such a conversation. The bot's one
//! engine is told which before each turn.

use super::*;

/// A model and the thinking effort chosen with it; an empty model is the engine's default.
type Choice = (String, Option<String>);

/// What the engine was told to call.
#[derive(Default)]
pub(super) struct Told {
    model: Choice,
    /// What to go on with when `model` is gone: the bot's, when `model` is a conversation's own.
    instead: Option<Choice>,
    /// Whether `model` is the open conversation's own.
    own: bool,
}

impl Told {
    /// Takes note of a model that goes to the engine: the bot's, unless `put_on` says otherwise.
    pub(super) fn note(&mut self, op: &Op) {
        if let Op::SetModel { model, effort } = op {
            *self = Self {
                model: (model.clone(), effort.clone()),
                ..Self::default()
            };
        }
    }
}

/// Whether a turn that `waiter` begins is the person's own in the conversation, and so runs on
/// the conversation's model. A later turn goes on with what the person asked for there, unless it
/// was asked for in a channel.
fn persons(waiter: &Waiter) -> bool {
    match waiter {
        Waiter::Window { .. } => true,
        Waiter::Queued {
            prompt,
            caller: None,
            ..
        } => !["answer-", "room-", "study-"]
            .iter()
            .any(|kind| prompt.nonce.starts_with(kind)),
        Waiter::Later {
            caller: None,
            unpaired: false,
            ..
        } => true,
        _ => false,
    }
}

/// Whether a turn of `r` runs, or a prompt is with the engine and not answered yet.
fn at_work(r: &Running) -> bool {
    r.busy
        || r.waiting.values().any(|waiter| {
            matches!(
                waiter,
                Waiter::Routine { .. }
                    | Waiter::Peer { .. }
                    | Waiter::Queued { .. }
                    | Waiter::Later { .. }
                    | Waiter::Window {
                        settles: Settles::Prompt(..),
                        ..
                    }
            )
        })
}

impl Core {
    /// `set_model` where it does not simply change what the engine calls: for one conversation, or
    /// for the bot while the engine is on a conversation's own. `false`: neither is the case.
    pub(super) fn set_chat_model(
        &mut self,
        f: &Value,
        bot: &str,
        (model, effort): (&str, Option<&str>),
    ) -> Result<bool, Refusal> {
        let own = self.engines.get(bot).is_some_and(|r| r.told.own);
        if matches!(f.get("conversation"), None | Some(Value::Null)) {
            if !own {
                return Ok(false);
            }
            self.store.set_model(bot, model, effort).map_err(internal)?;
            self.broadcast(&json!({"type": "bots_changed"}));
            return Ok(true);
        }
        let conversation = self.conversation_of(f, bot)?;
        if model.is_empty() {
            self.remember_agents_own(bot, &conversation);
        } else {
            self.agents_own.remove(&conversation);
        }
        self.store
            .set_conversation_model(&conversation, model, effort)
            .map_err(internal)?;
        self.broadcast(&json!({"type": "conversations_changed", "bot": bot}));
        // Told now, so that an installed agent says at once what it does not take. Not into a turn
        // that runs on the bot's model.
        if (self.engines.get(bot))
            .is_some_and(|r| r.conversation == conversation && (own || !at_work(r)))
        {
            self.tell_model(bot, Some(&conversation))?;
        }
        Ok(true)
    }

    /// Before `op` goes to the engine of `bot`: has it on the model that `op` is to run on.
    pub(super) fn model_for(&mut self, bot: &str, op: &Op, waiter: &Waiter) -> Result<(), Refusal> {
        let r = &self.engines[bot];
        let own = match op {
            Op::Prompt { .. } => persons(waiter),
            Op::Rewind { .. } | Op::Compact { .. } | Op::ContextReport if !at_work(r) => {
                !matches!(waiter, Waiter::ChannelCompact { .. })
            }
            _ => return Ok(()),
        };
        let conversation = own.then(|| r.conversation.clone());
        self.tell_model(bot, conversation.as_deref())
    }

    /// Has the engine of `bot` on the model of `conversation`, else of the bot. Nothing is sent
    /// when it is.
    fn tell_model(&mut self, bot: &str, conversation: Option<&str>) -> Result<(), Refusal> {
        let bots = match self.store.model(bot).map_err(internal)? {
            Some(bots) => bots,
            None => self.agents_own_here(bot).unwrap_or_default(),
        };
        let own = match conversation {
            Some(c) => self.store.conversation_model(c).map_err(internal)?,
            None => None,
        };
        self.put_on(
            bot,
            match own {
                Some(model) => Told {
                    model,
                    instead: Some(bots),
                    own: true,
                },
                None => Told {
                    model: bots,
                    ..Told::default()
                },
            },
        )
    }

    fn put_on(&mut self, bot: &str, want: Told) -> Result<(), Refusal> {
        let told = &self.engines[bot].told;
        if told.model != want.model || told.instead != want.instead {
            let (model, effort) = want.model.clone();
            self.send_op(bot, Op::SetModel { model, effort }, Waiter::Quiet)?;
            if let Some((model, effort)) = want.instead.clone() {
                self.send_op(bot, Op::InsteadModel { model, effort }, Waiter::Quiet)?;
            }
        }
        if let Some(r) = self.engines.get_mut(bot) {
            r.told = want;
        }
        Ok(())
    }

    /// Sends a question asked aside, on the model of `conversation` when the person asked it, or
    /// for a skill, at a window. The engine takes its model as it comes, and then goes back to the one it was on:
    /// a prompt may wait in it.
    pub(super) fn send_aside(
        &mut self,
        bot: &str,
        conversation: &str,
        op: Op,
        waiter: Waiter,
    ) -> Result<(), Refusal> {
        let window = matches!(
            waiter,
            Waiter::Aside {
                asker: Asker::Window { .. } | Asker::Skill { .. },
                ..
            }
        );
        let told = &self.engines[bot].told;
        let was = Told {
            model: told.model.clone(),
            instead: told.instead.clone(),
            own: told.own,
        };
        self.tell_model(bot, window.then_some(conversation))?;
        self.send_op(bot, op, waiter)?;
        self.put_on(bot, was)
    }

    /// The model the engine asks the token `request` for: the one it said it was told, which
    /// was put with the request, else the bot's.
    pub(super) fn asked_model(&self, bot: &str, request: &str) -> Option<String> {
        (self.engines.get(bot))
            .and_then(|r| r.checking.get(request)?.model.clone())
            .or_else(|| self.model_of(bot))
    }

    /// The server or the agent of `bot` has `model` no more, which a conversation at work has for
    /// its own: the conversation is back on the bot's, as the engine is already.
    pub(super) fn model_gone(&mut self, bot: &str, model: &str) {
        let Some(r) = self.engines.get_mut(bot) else {
            return;
        };
        r.told.own = false;
        let mut at = vec![r.conversation.clone()];
        for waiter in r.waiting.values() {
            if let Waiter::Aside { conversation, .. } = waiter
                && !at.contains(conversation)
            {
                at.push(conversation.clone());
            }
        }
        for conversation in at {
            match self.store.conversation_model(&conversation) {
                Ok(Some((own, _))) if own == model => self.back_to_bots(bot, &conversation, model),
                Ok(_) => {}
                Err(e) => log!("bot {bot}: a conversation's model not read: {e}"),
            }
        }
    }

    /// The models chosen for conversations of `bot` were another server's or agent's.
    pub(super) fn drop_chat_models(&mut self, bot: &str) -> rusqlite::Result<()> {
        for c in self.store.conversations(bot)? {
            self.agents_own.remove(&c.id);
            if let Some(model) = c.model {
                self.back_to_bots(bot, &c.id, &model);
            }
        }
        Ok(())
    }

    /// Forgets the model of `conversation`, and says so there; what is forgotten is said once.
    fn back_to_bots(&mut self, bot: &str, conversation: &str, model: &str) {
        self.remember_agents_own(bot, conversation);
        if let Err(e) = self.store.set_conversation_model(conversation, "", None) {
            return log!("bot {bot}: a conversation's model not forgotten: {e}");
        }
        let offered = self.store.agent_choices(bot).ok().flatten();
        let name = (offered.iter())
            .flat_map(|said| said["models"].as_array().into_iter().flatten())
            .find(|choice| choice["value"] == model)
            .and_then(|choice| choice["name"].as_str())
            .unwrap_or(model);
        let text = format!(
            "{name} is not offered any more, so this conversation goes on with the bot's model."
        );
        self.record(bot, conversation, json!({"type": "notice", "text": text}));
        self.broadcast(&json!({"type": "conversations_changed", "bot": bot}));
    }

    /// The conversation whose own model the engine of `bot` is on.
    pub(super) fn on_own_model(&self, bot: &str) -> Option<String> {
        let r = self.engines.get(bot)?;
        r.told.own.then(|| r.conversation.clone())
    }

    fn has_own_model(&self, bot: &str) -> bool {
        let at = self.engines.get(bot).map(|r| &r.conversation);
        at.is_some_and(|at| matches!(self.store.conversation_model(at), Ok(Some(_))))
    }

    /// Before the model of `conversation` is forgotten: what the agent is on without it, which it
    /// is then told by name. Its session may have kept the conversation's over a restart.
    fn remember_agents_own(&mut self, bot: &str, conversation: &str) {
        let had = matches!(self.store.conversation_model(conversation), Ok(Some(_)));
        if had && let Some(own) = self.agents_own(bot) {
            self.agents_own.insert(conversation.to_owned(), own);
        }
    }

    /// What the agent is to be on in the open conversation, for a bot with no choice of its own,
    /// when that conversation has a model of its own or had one.
    fn agents_own_here(&self, bot: &str) -> Option<Choice> {
        if self.has_own_model(bot) {
            return self.agents_own(bot);
        }
        (self.agents_own)
            .get(&self.engines.get(bot)?.conversation)
            .cloned()
    }

    /// What an installed agent was on by itself, as the bot's row says it.
    fn agents_own(&self, bot: &str) -> Option<Choice> {
        let choices = self.store.agent_choices(bot).ok()??;
        let on = |key: &str| choices[key].as_str().filter(|s| !s.is_empty());
        Some((on("model")?.to_owned(), on("effort").map(str::to_owned)))
    }

    /// Whether no model is named for `bot` anywhere, so that its turns fail until the person picks
    /// one: not for it, nor by its server. The ChatGPT plan and an installed agent have their own.
    pub(super) fn needs_model(&self, bot: &str) -> bool {
        if !matches!(self.store.agent(bot), Ok(None)) || self.own_model(bot).is_some() {
            return false;
        }
        match self.bound_url(bot) {
            Ok(Some(_)) => true,
            Ok(None) => {
                matches!(self.store.chatgpt(), Ok(saved) if !saved.as_ref().is_some_and(|s| s.signed_in()))
            }
            Err(_) => false,
        }
    }

    /// What `bot` runs on, as `provider_of_bots` says it: the host of its own provider profile,
    /// else what all bots run on.
    pub(super) fn server_of(&self, bot: &str) -> rusqlite::Result<Option<String>> {
        match self.bound_url(bot)? {
            Some(url) => Ok(host_of(&url)),
            None => self.provider_of_bots(),
        }
    }

    /// The address of the provider profile that `bot` is bound to.
    fn bound_url(&self, bot: &str) -> rusqlite::Result<Option<String>> {
        let Some(id) = self.store.bot_provider(bot)? else {
            return Ok(None);
        };
        Ok(self.store.provider_profile(&id)?.map(|profile| profile.url))
    }

    /// While the open conversation has a model of its own, or had one, what the agent says it is on is not
    /// taken for the bot's: the bot's row keeps what it said before.
    pub(super) fn keep_agents_own(&self, bot: &str, choices: &mut Value) {
        if !self.has_own_model(bot) && self.agents_own_here(bot).is_none() {
            return;
        }
        let before = self.store.agent_choices(bot).ok().flatten();
        for key in ["model", "effort"] {
            match before.as_ref().and_then(|b| b.get(key)) {
                Some(was) => choices[key] = was.clone(),
                None => _ = choices.as_object_mut().and_then(|c| c.remove(key)),
            }
        }
    }

    /// What the model that `conversation` has for its own was found to take none of, as in the
    /// bot's `modelLacks`.
    pub(super) fn chat_model_lacks(&self, conversation: &Conversation) -> Option<Value> {
        let marks = self.model_limits.get(&conversation.bot)?;
        Some(json!(marks.get(conversation.model.as_ref()?)?))
    }
}
