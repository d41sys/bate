//! Pictures a bot makes in the chat: who can make one for it, the model server's picture model,
//! and the picture for a window. The engine makes and keeps them (PROTOCOL.md, Pictures the bot
//! makes).

use super::*;
use proto::pictures::{DIR, MAX_BYTES, Maker, kind, name_of};

/// A field that names a picture model: `None` when it was not sent, `Some(None)` for none.
pub(super) fn model_field(f: &Value) -> Result<Option<Option<String>>, Refusal> {
    match f.get("pictureModel") {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(Value::String(s)) => {
            let model = s.trim();
            if model.chars().count() > 200 || model.contains(char::is_control) {
                return Err(bad(
                    "`pictureModel` must be at most 200 characters on one line",
                ));
            }
            Ok(Some((!model.is_empty()).then(|| model.to_owned())))
        }
        Some(_) => Err(bad("`pictureModel` must be a string or null")),
    }
}

impl Core {
    /// Who can make a picture in a turn of `bot` that starts now, in the order its model
    /// requests are answered: its own server, the ChatGPT sign-in, the model server.
    pub(super) fn maker(&self, bot: &str, mode: TurnMode) -> rusqlite::Result<Maker> {
        // An installed agent has tools of its own.
        if mode != TurnMode::Act
            || !self.store.make_pictures(bot)?
            || self.store.agent(bot)?.is_some()
        {
            return Ok(Maker::Nobody);
        }
        let own = match self.store.bot_provider(bot)? {
            Some(id) => self.store.provider_profile(&id)?,
            None => None,
        };
        let model = match own {
            Some(profile) => profile.picture_model,
            None if matches!(self.store.chatgpt()?, Some(saved) if saved.signed_in()) => {
                // Made at the provider, so it would go round the limit's list, as a search would.
                return Ok(match self.store.network(bot)? {
                    None => Maker::Provider,
                    Some(_) => Maker::Nobody,
                });
            }
            None => self.store.provider_picture_model()?,
        };
        Ok(match model {
            Some(_) => Maker::Server,
            None => Maker::NoModel,
        })
    }

    /// Answers a `token` request for a picture: the model server of `bot` and the picture model
    /// named for it.
    pub(super) fn give_picture_token(&mut self, bot: &str, request: &str) {
        let (url, key, model, error) = match self.picture_server(bot) {
            Ok((url, key, model)) => (Some(url), key, Some(model), None),
            Err(why) => (None, None, None, Some(why)),
        };
        let op = Op::Token {
            request: request.to_owned(),
            url,
            key,
            api: None,
            model,
            context: None,
            checker: None,
            error,
        };
        if let Err((_, e)) = self.send_op(bot, op, Waiter::Quiet) {
            log!("bot {bot}: token response not sent: {e}");
        }
    }

    fn picture_server(&self, bot: &str) -> Result<(String, Option<String>, String), String> {
        // Settings may have changed since the prompt was sent.
        if self.maker(bot, TurnMode::Act).map_err(|e| internal(e).1)? != Maker::Server {
            return Err("No picture model is named for this bot's model server now.".into());
        }
        let (url, key, model) = match self.bot_provider_profile(bot).map_err(|e| internal(e).1)? {
            Some((profile, key)) => (Some(profile.url), key, profile.picture_model),
            None => {
                let (url, key, _) = self.provider().map_err(|e| internal(e).1)?;
                let model = self.store.provider_picture_model();
                (url, key, model.map_err(|e| internal(e).1)?)
            }
        };
        match (url, model) {
            (Some(url), Some(model)) => Ok((url, key, model)),
            _ => Err("No model server is set up.".into()),
        }
    }

    /// `get_picture`: one picture of the bot's folder `pictures`, for a window to show.
    pub(super) fn get_picture(&self, client: u64, id: &Value, f: &Value) -> Result<(), Refusal> {
        let bot = self.bot_of(f)?;
        let path = str_field(f, "path")?.to_owned();
        let Some(name) = name_of(&path).map(str::to_owned) else {
            return Err(bad("`path` must be `pictures/<name>`"));
        };
        let dir = paths::bot_dir(&bot);
        self.reply_later(client, id, "get_picture", move || {
            let bytes = read(&dir, &name)
                .map_err(|e| ("no_such_picture", format!("{path} was not read: {e}")))?
                .ok_or_else(|| ("no_such_picture", format!("there is no picture {path}")))?;
            let (mime, _) =
                kind(&bytes).ok_or_else(|| ("no_such_picture", format!("{path} is no picture")))?;
            Ok(json!({"mime": mime, "data": proto::base64::encode(&bytes)}))
        });
        Ok(())
    }
}

/// The bytes of the picture `name`, read without following a link; `None` when there is none, or
/// it is larger than one that is kept.
fn read(bot_dir: &Path, name: &str) -> std::io::Result<Option<Vec<u8>>> {
    let folder = match proto::dir::Dir::open(bot_dir).and_then(|d| d.subdir(DIR, false)) {
        Ok(folder) => folder,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let Some(file) = folder.read(name)? else {
        return Ok(None);
    };
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(
        &mut std::io::Read::take(file, MAX_BYTES as u64 + 1),
        &mut bytes,
    )?;
    Ok((bytes.len() <= MAX_BYTES).then_some(bytes))
}
