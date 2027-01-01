//! Where a bot's skill came from, for one that came from a link.

use super::{Result, Store};
use crate::skill_link::Source;
use rusqlite::{OptionalExtension, params};

impl Store {
    pub fn skill_source(&self, bot: &str, name: &str) -> Result<Option<Source>> {
        self.0
            .prepare_cached(
                "SELECT repository, folder, commit_id, unverified FROM skill_sources WHERE bot = ?1 AND name = ?2",
            )?
            .query_row([bot, name], |r| {
                Ok(Source {
                    repository: r.get(0)?,
                    folder: r.get(1)?,
                    commit: r.get(2)?,
                    unverified: r.get(3)?,
                })
            })
            .optional()
    }

    /// Keeps where the skill `name` of `bot` came from, or forgets it.
    pub fn set_skill_source(&self, bot: &str, name: &str, source: Option<&Source>) -> Result<()> {
        match source {
            Some(s) => self.0.execute(
                "INSERT OR REPLACE INTO skill_sources(bot, name, repository, folder, commit_id, unverified) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![bot, name, s.repository, s.folder, s.commit, s.unverified],
            )?,
            None => self.0.execute(
                "DELETE FROM skill_sources WHERE bot = ?1 AND name = ?2",
                [bot, name],
            )?,
        };
        Ok(())
    }
}
