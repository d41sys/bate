//! A conversation deleted for good: by the person, or an off-the-record one when it expires.
//! `Store` forgets what the database holds of it; its files and what the search index still
//! keeps of its words go here, off the core thread.

use super::*;

impl Core {
    /// `delete_conversation`: refused while the bot works in it. Answered once the files are
    /// gone too, so that the window does not say so before.
    pub(super) fn delete_conversation(
        &mut self,
        client: u64,
        id: &Value,
        bot: &str,
        conversation: &str,
    ) -> Result<(), Refusal> {
        let works = self.engines.get(bot).is_some_and(|r| {
            let here = r.conversation == conversation
                || (r.opening > 0 && r.was == conversation)
                || (r.waiting.values()).any(
                    |w| matches!(w, Waiter::Aside { conversation: c, .. } if c == conversation),
                );
            here && (r.busy || r.compacting > 0 || r.opening > 0 || !r.waiting.is_empty())
        });
        if works || self.undoing.contains(bot) {
            return Err(("busy", "the bot is working in it; stop it first".into()));
        }
        if let Some(why) = self.store.holds_open(conversation).map_err(internal)? {
            return Err(("busy", why.into()));
        }
        // The bot always has a conversation that is kept. And what comes from a chat app goes into
        // the one last used: not into another of the person's, when it is this one that goes.
        let last = !(self.store.has_other_to_write_in(bot, conversation)).map_err(internal)?;
        let chats_here = self.has_chats(bot)?
            && (self.store.current_conversation_apart(bot))
                .map_err(internal)?
                .is_some_and(|c| c == conversation);
        if last || chats_here {
            self.store
                .new_conversation_ephemeral(bot, now_ms(), false)
                .map_err(internal)?;
        }
        let gone = self
            .store
            .delete_conversation(bot, conversation, &self.note_folders(bot))
            .map_err(internal)?;
        self.forgotten(bot, conversation);
        self.sweep_kept_files();
        if gone.undelivered {
            self.undelivered_changed();
        }
        self.broadcast(&json!({"type": "notes_changed"}));
        for changed in ["later_changed", "queue_changed", "timed_changed"] {
            self.broadcast(&json!({"type": changed, "bot": bot, "conversation": conversation}));
        }
        self.broadcast(&json!({"type": "conversations_changed", "bot": bot}));
        let current = self.current_conversation(bot)?;
        let gone = conversation.to_owned();
        self.reply_later(client, id, "delete_conversation", move || {
            remove_words(Some(&gone)).map_err(|e| ("not_all_deleted", e))?;
            Ok(json!({"current": current}))
        });
        Ok(())
    }

    /// Whether a chat app writes to `bot`.
    fn has_chats(&self, bot: &str) -> Result<bool, Refusal> {
        for kind in channels::KINDS {
            if !self.store.chats(bot, kind).map_err(internal)?.is_empty() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Archives conversations of `bot`, as `archive` does, and says which went. What chat apps,
    /// routines and other bots write goes into the conversation used last: when that one is archived they get a
    /// new one, not another of the person's. `all`: an empty one is left where it is instead, or
    /// each time would add one.
    pub(super) fn archive_keeping_current(
        &self,
        bot: &str,
        all: bool,
        archive: impl FnOnce(&Store) -> rusqlite::Result<Vec<String>>,
    ) -> Result<Vec<String>, Refusal> {
        let current = (self.store.current_conversation_apart(bot)).map_err(internal)?;
        let mut changed = archive(&self.store).map_err(internal)?;
        let Some(current) = current.filter(|c| changed.contains(c)) else {
            return Ok(changed);
        };
        let written_to = self.has_chats(bot)?
            || !self.store.routines(bot).map_err(internal)?.is_empty()
            || !self.peers_of(bot).map_err(internal)?.0.is_empty();
        if !written_to && (self.store.has_other_to_write_in(bot, "")).map_err(internal)? {
            return Ok(changed);
        }
        let (said, _) = (self.store.history(&current, i64::MAX, 1)).map_err(internal)?;
        if all && said.is_empty() {
            self.store
                .archive_conversations(bot, &[current.as_str()], false, None)
                .map_err(internal)?;
            changed.retain(|c| *c != current);
            return Ok(changed);
        }
        // Used just before the one it stands in for, which is the current one again when the
        // person takes the archiving back.
        let used = (self.store.conversation(&current))
            .map_err(internal)?
            .map_or_else(now_ms, |c| c.touched_at.saturating_sub(1));
        self.store
            .new_conversation_ephemeral(bot, used, false)
            .map_err(internal)?;
        Ok(changed)
    }

    /// The folders of notes `bot` may have changed: its own and every project's, for it may have
    /// been in another. Their earlier versions are the notes' history, not a conversation's.
    pub(super) fn note_folders(&self, bot: &str) -> Vec<String> {
        let projects = self.store.projects().unwrap_or_default();
        std::iter::once(memory::Place::bot(bot))
            .chain((projects.iter()).map(|p| memory::Place::project(&p.folder)))
            .map(|place| place.path(""))
            .collect()
    }

    /// Lets go of what the core itself still holds of a conversation that is no longer stored.
    pub(super) fn forgotten(&mut self, bot: &str, conversation: &str) {
        self.remote_codes.retain(|_, (_, c, _)| c != conversation);
        if let Some(r) = self.engines.get_mut(bot)
            && r.conversation == conversation
            && !r.busy
            && r.compacting == 0
        {
            r.conversation.clear();
            self.stop_engine(bot);
        }
        self.shrunk.insert(bot.to_owned());
    }
}

/// Removes the files of the deleted conversations that still have some, then what the search index
/// and the write-ahead log hold of their words. Slow: never on `Core::run`. What could not be
/// removed is logged, and tried again at the next delete or start; an error is what is left of
/// `conversation`.
pub(super) fn remove_words(conversation: Option<&str>) -> Result<(), String> {
    let mut left = Vec::new();
    if let Err(e) = remove_all(&mut left) {
        let of = conversation.unwrap_or_default().to_owned();
        left.push((of, format!("the search index was not cleared: {e}")));
    }
    for (of, why) in &left {
        log!("the deleted conversation {of} left something behind: {why}");
    }
    let own: Vec<String> = (left.into_iter())
        .filter(|(of, _)| Some(of.as_str()) == conversation)
        .map(|(_, why)| why)
        .collect();
    match own.is_empty() {
        true => Ok(()),
        false => Err(own.join("; ")),
    }
}

/// Puts what could not be removed in `all_left`, with the conversation it is of.
fn remove_all(all_left: &mut Vec<(String, String)>) -> Result<(), String> {
    let store = Store::open_writer(&paths::home().join("app.db")).map_err(|e| e.to_string())?;
    let mut done = Vec::new();
    for one in store.deleting().map_err(|e| e.to_string())? {
        let mut left = Vec::new();
        let bot_dir = paths::bot_dir(&one.bot);
        left.extend(crate::filmstrip::remove_files(&bot_dir, &one.frames));
        for session in &one.sessions {
            let safe = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
            if session.is_empty() || session.len() > 64 || !session.bytes().all(safe) {
                continue;
            }
            let name = format!("{session}.jsonl");
            // The last ones are those of `cli pi` and `cli omp`.
            for path in [
                bot_dir.join(".agentcore").join("sessions").join(&name),
                bot_dir.join("sessions").join(&name),
                bot_dir.join(&name),
            ] {
                left.extend(still_there(&path, fs::remove_file(&path)));
            }
            let folder = bot_dir.join(".omp-sessions").join(session);
            left.extend(still_there(&folder, fs::remove_dir_all(&folder)));
        }
        if left.is_empty() {
            done.push(one.conversation);
        } else {
            all_left.extend(left.into_iter().map(|why| (one.conversation.clone(), why)));
        }
    }
    store.clear_deleted_words()?;
    for conversation in done {
        store.deleted(&conversation).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn still_there(path: &Path, removed: std::io::Result<()>) -> Option<String> {
    let e = removed.err()?;
    (e.kind() != std::io::ErrorKind::NotFound)
        .then(|| format!("{} was not removed: {e}", path.display()))
}
