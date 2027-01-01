//! Skills from a link: the download runs on a thread of its own, and the core moves in what it
//! got, switched off.

use super::*;
use crate::skill_link::{Ready, Source};

impl Core {
    /// Downloads the skill of `source` again for `bot`; [`Core::skill_ready`] gets it.
    pub(super) fn install_skill_link(
        &self,
        client: u64,
        id: &Value,
        bot: String,
        source: Source,
        shown: String,
    ) {
        let (tx, id) = (self.tx.clone(), id.clone());
        thread::spawn(move || {
            let result = skill_link::ready(source, &shown);
            let _ = tx.send(Msg::SkillReady {
                client,
                id,
                bot,
                result: result.map(Box::new),
            });
        });
    }

    pub(super) fn skill_ready(&mut self, bot: &str, ready: &Ready) -> Result<Value, Refusal> {
        if self.deleting.contains(bot) || self.store.bot(bot).map_err(internal)?.is_none() {
            return Err(("no_such_bot", format!("no bot `{bot}`")));
        }
        let name = &ready.skill.name;
        let was_off = self.store.skills_off(bot).map_err(internal)?.contains(name);
        // Off before it is there, so the bot is never told of it.
        self.store
            .set_skill_off(bot, name, true)
            .map_err(internal)?;
        self.skills_changed(bot);
        if let Err(e) = skills::place(bot, ready.folder(), name) {
            self.store
                .set_skill_off(bot, name, was_off)
                .map_err(internal)?;
            self.skills_changed(bot);
            return Err(("internal", format!("cannot install the skill: {e}")));
        }
        self.store
            .set_skill_source(bot, name, Some(&ready.source))
            .map_err(internal)?;
        self.skills_changed(bot);
        Ok(json!({"skill": ready.skill}))
    }
}
