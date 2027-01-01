//! Who searches the web for a bot (PROTOCOL.md, Web search).

use super::*;

impl Core {
    /// Who searches for `bot` while its switch is on and its network is open: the provider where
    /// the bot runs on the ChatGPT sign-in, else Bate.
    pub(super) fn searcher(&self, bot: &str) -> rusqlite::Result<Searcher> {
        // An installed agent has tools of its own.
        if self.store.agent(bot)?.is_some() {
            return Ok(Searcher::Nobody);
        }
        let on_plan = self.store.bot_provider(bot)?.is_none()
            && matches!(self.store.chatgpt()?, Some(saved) if saved.signed_in());
        Ok(match on_plan {
            true => Searcher::Provider,
            false => Searcher::Bate,
        })
    }

    /// Who searches in a turn of `bot` that starts now.
    pub(super) fn searcher_now(&self, bot: &str, mode: TurnMode) -> rusqlite::Result<Searcher> {
        // A query goes round the list of a network limit, and can carry what a run has read.
        if mode == TurnMode::ReadOnly || self.store.network(bot)?.is_some() {
            return Ok(Searcher::Nobody);
        }
        let searcher = self.searcher(bot)?;
        Ok(match self.store.web_search(bot, searcher)? {
            true => searcher,
            false => Searcher::Nobody,
        })
    }
}
