//! Skills on their way into a bot: a thread of its own gets and checks the files, and the core moves
//! them in. What is kept of a skill (that it is off, the link it came from) never speaks of files
//! other than its own, also when the service stops halfway.

use super::*;
use crate::skill_link::Source;
use crate::skills::Staged;

/// A skill to be moved into a bot.
pub struct Incoming {
    pub staged: Staged,
    /// The link it came from, if it came from one.
    pub source: Option<Source>,
    /// It is not told to the bot until the person switches it on.
    pub off: bool,
    /// The bot and the skill there that it is a copy of.
    pub copy_of: Option<(String, String)>,
}

impl Incoming {
    /// One that did not come from a link.
    pub fn plain(staged: Staged) -> Incoming {
        Incoming {
            staged,
            source: None,
            off: false,
            copy_of: None,
        }
    }
}

impl Core {
    /// Gets a skill for `bot` on a thread of its own; [`Core::skill_ready`] moves it in and answers.
    pub(super) fn install_later(
        &self,
        client: u64,
        id: &Value,
        command: &'static str,
        bot: String,
        get: impl FnOnce() -> Result<Incoming, Refusal> + Send + 'static,
    ) {
        let (tx, id) = (self.tx.clone(), id.clone());
        thread::spawn(move || {
            let result = get().map(Box::new);
            let _ = tx.send(Msg::SkillReady {
                client,
                id,
                command,
                bot,
                result,
            });
        });
    }

    /// The link that the skill `name` of the bot `from` came from, and whether a copy of it is off as
    /// it is there. A skill of the person's own is put on, as one from a folder is.
    pub(super) fn copied_from(
        &self,
        from: &str,
        name: &str,
    ) -> Result<(Option<Source>, bool), Refusal> {
        let source = self.store.skill_source(from, name).map_err(internal)?;
        let off = source.is_some() && self.is_off(from, name)?;
        Ok((source, off))
    }

    fn is_off(&self, bot: &str, name: &str) -> Result<bool, Refusal> {
        let off = self.store.skills_off(bot).map_err(internal)?;
        Ok(off.iter().any(|n| n == name))
    }

    pub(super) fn skill_ready(&mut self, bot: &str, new: &Incoming) -> Result<Value, Refusal> {
        if self.deleting.contains(bot) || self.store.bot(bot).map_err(internal)?.is_none() {
            return Err(("no_such_bot", format!("no bot `{bot}`")));
        }
        let Staged { skill, folder, .. } = &new.staged;
        // The files were copied after this was read: another skill may have taken its place since.
        if let Some((from, name)) = &new.copy_of
            && self.copied_from(from, name)? != (new.source.clone(), new.off)
        {
            return Err((
                "skill_changed",
                format!("the skill {name} was changed while it was copied: look at it again"),
            ));
        }
        self.replace_skill(bot, &skill.name, new.source.as_ref(), new.off, || {
            skills::place(bot, folder, &skill.name)
                .map_err(|e| format!("cannot install the skill: {e}"))
        })?;
        Ok(json!({"skill": skill}))
    }

    /// `put` puts the files of the skill `name` in `bot`, in place of one of that name.
    pub(super) fn replace_skill(
        &mut self,
        bot: &str,
        name: &str,
        source: Option<&Source>,
        off: bool,
        put: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), Refusal> {
        let was_off = self.is_off(bot, name)?;
        let was_from = self.store.skill_source(bot, name).map_err(internal)?;
        if off && !was_off {
            // Off before it is there, so the bot is never told of it.
            self.store
                .set_skill_off(bot, name, true)
                .map_err(internal)?;
            self.skills_changed(bot);
        }
        // Before the files are there, so new ones never stand under the old link.
        self.store
            .set_skill_source(bot, name, None)
            .map_err(internal)?;
        let put = put();
        let (source, off) = match &put {
            Ok(()) => (source, off),
            Err(_) => (was_from.as_ref(), was_off),
        };
        self.store
            .set_skill_source(bot, name, source)
            .map_err(internal)?;
        self.store.set_skill_off(bot, name, off).map_err(internal)?;
        self.skills_changed(bot);
        put.map_err(|e| ("invalid_skill", e))
    }
}
