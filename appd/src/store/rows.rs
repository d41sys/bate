//! A table of which every row is asked the same thing (`core::rows`): the run in `row_runs`, and
//! in `run_rows` each row of its file with the answer it got. An answer is stored before the next
//! row is asked, so a row that has one is never asked again.

use super::{Result, Store};
use proto::rows::Table;
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde_json::{Value, json};

/// What a run that went says after the service was started again.
const STOPPED: &str = "Bate was closed while it worked.";
/// Rows written in one go, so that no other writer waits long.
const STEP: usize = 100;

/// A run, as the service needs it to ask its rows.
pub struct Run {
    pub id: i64,
    pub bot: String,
    pub file: String,
    pub semicolons: bool,
    /// The file was a workbook, whose cells are text or values and never run as they stand.
    pub workbook: bool,
    /// What the columns are called, and the cells of the file's first row.
    pub names: Vec<String>,
    pub columns: Vec<String>,
    pub request: String,
    /// The new column.
    pub column: String,
    pub state: String,
    /// Counts up when its answers are thrown away; an answer to an earlier round is nobody's.
    pub round: i64,
    /// Rows before this one are asked; the others wait until the person has seen these.
    pub upto: usize,
}

/// What came of one row.
pub enum Came<'a> {
    Answer(&'a str),
    Failed(&'a str),
}

const RUN: &str = "SELECT id, bot, file, semicolons, columns, request, name, state, round, upto, \
     sheet IS NOT NULL \
     FROM row_runs WHERE id = ?1 AND state != 'reading'";

fn run_of(r: &Row) -> Result<Run> {
    let columns: Vec<String> = super::parse(r.get(4)?)?;
    Ok(Run {
        id: r.get(0)?,
        bot: r.get(1)?,
        file: r.get(2)?,
        semicolons: r.get(3)?,
        names: proto::rows::names(&columns),
        columns,
        request: r.get(5)?,
        column: r.get(6)?,
        state: r.get(7)?,
        round: r.get(8)?,
        upto: r.get(9)?,
        workbook: r.get(10)?,
    })
}

/// At the start: nothing runs, and a file that was only half read is not there.
pub(super) fn interrupted(conn: &Connection) -> Result<()> {
    conn.execute("DELETE FROM row_runs WHERE state = 'reading'", [])?;
    conn.execute(
        "UPDATE row_runs SET state = 'paused', reason = ?1 WHERE state = 'running'",
        [STOPPED],
    )
    .map(drop)
}

impl Store {
    /// Stores `table`, out of the file called `file`, as a run nobody sees before
    /// [`Store::begin_rows`]. It writes in short steps.
    pub fn add_rows(&self, bot: &str, file: &str, table: &Table, now: u64) -> Result<i64> {
        self.0.execute(
            "INSERT INTO row_runs(bot, file, sheet, sheets, semicolons, columns, total, state, at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'reading', ?8)",
            params![
                bot,
                file,
                table.sheet,
                table.sheets,
                table.semicolons,
                json!(table.columns).to_string(),
                table.rows.len(),
                now
            ],
        )?;
        let run = self.0.last_insert_rowid();
        for (step, rows) in table.rows.chunks(STEP).enumerate() {
            let tx = self.0.unchecked_transaction()?;
            let mut add =
                tx.prepare_cached("INSERT INTO run_rows(run, row, cells) VALUES (?1, ?2, ?3)")?;
            for (at, cells) in rows.iter().enumerate() {
                add.execute(params![run, step * STEP + at, json!(cells).to_string()])?;
            }
            drop(add);
            tx.commit()?;
        }
        Ok(run)
    }

    /// Throws away the answers of `run` and sets what its rows are asked now: first the first
    /// `first` that have something in one of the columns `named`. One with nothing in them gets an
    /// empty answer and is not asked. `false`: no row has anything there, and nothing is changed.
    pub fn begin_rows(
        &self,
        run: i64,
        (request, column): (&str, &str),
        named: &[usize],
        first: usize,
    ) -> Result<bool> {
        let tx = self.0.unchecked_transaction()?;
        let mut asked = Vec::new();
        let mut blank = Vec::new();
        {
            let mut all =
                tx.prepare("SELECT row, cells FROM run_rows WHERE run = ?1 ORDER BY row")?;
            let mut rows = all.query([run])?;
            while let Some(r) = rows.next()? {
                let cells: Vec<String> = super::parse(r.get(1)?)?;
                let says = |at: &usize| cells.get(*at).is_some_and(|c| !c.trim().is_empty());
                match named.iter().any(says) {
                    true => asked.push(r.get::<_, usize>(0)?),
                    false => blank.push(r.get::<_, usize>(0)?),
                }
            }
        }
        let Some(last) = asked.get(first.saturating_sub(1)).or(asked.last()) else {
            return Ok(false);
        };
        // With no more to ask after them, the first ones are all.
        let upto = (asked.len() > first).then_some(last + 1);
        tx.execute(
            "UPDATE run_rows SET answer = NULL, error = NULL, tokens = NULL, cost = NULL \
             WHERE run = ?1 AND (answer IS NOT NULL OR error IS NOT NULL OR tokens IS NOT NULL)",
            [run],
        )?;
        for row in blank {
            tx.execute(
                "UPDATE run_rows SET answer = '' WHERE run = ?1 AND row = ?2",
                params![run, row],
            )?;
        }
        tx.execute(
            "UPDATE row_runs SET request = ?2, name = ?3, state = 'running', reason = NULL, \
             round = round + 1, upto = ifnull(?4, total) WHERE id = ?1",
            params![run, request, column, upto],
        )?;
        tx.commit()?;
        Ok(true)
    }

    pub fn rows_run(&self, run: i64) -> Result<Option<Run>> {
        self.0.query_row(RUN, [run], run_of).optional()
    }

    /// The run of `bot` that goes now; the first made, should there be two.
    pub fn running_rows(&self, bot: &str) -> Result<Option<i64>> {
        self.0
            .query_row(
                "SELECT id FROM row_runs WHERE bot = ?1 AND state = 'running' ORDER BY id LIMIT 1",
                [bot],
                |r| r.get(0),
            )
            .optional()
    }

    pub fn any_rows_running(&self) -> Result<bool> {
        self.0.query_row(
            "SELECT EXISTS(SELECT 1 FROM row_runs WHERE state = 'running')",
            [],
            |r| r.get(0),
        )
    }

    /// The next rows to ask, `most` of them, without those in `asked`, each with its cells.
    pub fn next_rows(
        &self,
        run: &Run,
        asked: &[usize],
        most: usize,
    ) -> Result<Vec<(usize, Vec<String>)>> {
        let mut next = self.0.prepare_cached(
            "SELECT row, cells FROM run_rows WHERE run = ?1 AND answer IS NULL AND error IS NULL \
             AND row < ?2 AND row NOT IN (SELECT value FROM json_each(?3)) ORDER BY row LIMIT ?4",
        )?;
        let asked = json!(asked).to_string();
        next.query_map(params![run.id, run.upto, asked, most], |r| {
            Ok((r.get(0)?, super::parse(r.get(1)?)?))
        })?
        .collect()
    }

    /// Stores what came of a row, unless it has something already.
    pub fn row_came(&self, run: i64, round: i64, row: usize, came: &Came) -> Result<bool> {
        let (answer, error) = match came {
            Came::Answer(text) => (Some(text), None),
            Came::Failed(why) => (None, Some(why)),
        };
        self.0
            .prepare_cached(
                "UPDATE run_rows SET answer = ?4, error = ?5 WHERE run = ?1 AND row = ?3 \
                 AND answer IS NULL AND error IS NULL \
                 AND (SELECT round FROM row_runs WHERE id = ?1) = ?2",
            )?
            .execute(params![run, round, row, answer, error])
            .map(|n| n > 0)
    }

    /// Adds what a request for a row used; `cost` in millionths of a dollar, when it is known.
    pub fn row_used(
        &self,
        run: i64,
        round: i64,
        row: usize,
        tokens: u64,
        cost: Option<u64>,
    ) -> Result<()> {
        self.0
            .execute(
                "UPDATE run_rows SET tokens = ifnull(tokens, 0) + ?4, \
                 cost = CASE WHEN tokens IS NULL THEN ?5 ELSE cost + ?5 END \
                 WHERE run = ?1 AND row = ?3 \
                 AND (SELECT round FROM row_runs WHERE id = ?1) = ?2",
                params![run, round, row, tokens, cost],
            )
            .map(drop)
    }

    /// Moves `run` from one of the states `from` on. `false`: it was in none of them.
    pub fn move_rows(
        &self,
        run: i64,
        from: &[&str],
        to: &str,
        reason: Option<&str>,
    ) -> Result<bool> {
        self.0
            .execute(
                "UPDATE row_runs SET state = ?2, reason = ?3 WHERE id = ?1 \
                 AND state IN (SELECT value FROM json_each(?4))",
                params![run, to, reason, json!(from).to_string()],
            )
            .map(|n| n > 0)
    }

    /// From now on every row of `run` is asked, not only the first.
    pub fn all_rows(&self, run: i64) -> Result<()> {
        self.0
            .execute("UPDATE row_runs SET upto = total WHERE id = ?1", [run])
            .map(drop)
    }

    /// The rows of `run` that failed are to be asked again.
    pub fn failed_rows_again(&self, run: i64) -> Result<usize> {
        self.0.execute(
            "UPDATE run_rows SET error = NULL WHERE run = ?1 AND error IS NOT NULL",
            [run],
        )
    }

    pub fn delete_rows(&self, run: i64) -> Result<()> {
        self.0
            .execute("DELETE FROM row_runs WHERE id = ?1", [run])
            .map(drop)
    }

    /// Every run, or the one asked for, the newest first: what it is and how far.
    pub fn rows_runs(&self, only: Option<i64>) -> Result<Vec<Value>> {
        let mut all = self.0.prepare_cached(
            "SELECT r.id, r.bot, r.file, r.sheet, r.sheets, r.columns, r.request, r.name, \
             r.state, r.reason, r.upto, r.total, r.at, \
             count(w.answer), count(w.error), count(w.tokens), ifnull(sum(w.tokens), 0), \
             count(w.cost), ifnull(sum(w.cost), 0) \
             FROM row_runs r JOIN run_rows w ON w.run = r.id \
             WHERE r.state != 'reading' AND (?1 IS NULL OR r.id = ?1) \
             GROUP BY r.id ORDER BY r.id DESC",
        )?;
        all.query_map([only], |r| {
            let columns: Vec<String> = super::parse(r.get(5)?)?;
            let (upto, total): (u64, u64) = (r.get(10)?, r.get(11)?);
            let (answered, failed): (u64, u64) = (r.get(13)?, r.get(14)?);
            let (counted, tokens): (u64, u64) = (r.get(15)?, r.get(16)?);
            let (priced, cost): (u64, u64) = (r.get(17)?, r.get(18)?);
            let left = total.saturating_sub(answered + failed);
            let known = priced == counted && counted > 0;
            let each = |sum: u64| (sum * left).div_ceil(counted.max(1));
            Ok(json!({
                "run": r.get::<_, i64>(0)?, "bot": r.get::<_, String>(1)?,
                "file": r.get::<_, String>(2)?, "sheet": r.get::<_, Option<String>>(3)?,
                "sheets": r.get::<_, u64>(4)?, "columns": proto::rows::names(&columns),
                "request": r.get::<_, String>(6)?, "column": r.get::<_, String>(7)?,
                "state": r.get::<_, String>(8)?, "reason": r.get::<_, Option<String>>(9)?,
                "trial": upto < total, "upto": upto, "total": total, "at": r.get::<_, u64>(12)?,
                "answered": answered, "failed": failed, "left": left,
                "tokens": tokens, "cost": known.then_some(cost),
                // What the rows that are left may use, when each uses what the others did.
                "guess": (counted > 0).then(|| json!({
                    "tokens": each(tokens), "cost": known.then(|| each(cost)),
                })),
            }))
        })?
        .collect()
    }

    /// `count` rows of `run` after the first `from` of those asked for: each with its place in the
    /// table, its cells and what it got. Long cells are cut, which the page shows one line of.
    pub fn some_rows(
        &self,
        run: i64,
        (from, count): (u64, u64),
        failed: bool,
        named: &[usize],
        cut: usize,
    ) -> Result<Vec<Value>> {
        let mut some = self.0.prepare_cached(
            "SELECT row, cells, answer, error FROM run_rows WHERE run = ?1 \
             AND (?2 = 0 OR error IS NOT NULL) ORDER BY row LIMIT ?3 OFFSET ?4",
        )?;
        let short = |text: String| match text.char_indices().nth(cut) {
            Some((at, _)) => format!("{}…", &text[..at]),
            None => text,
        };
        some.query_map(params![run, failed, count, from], |r| {
            let mut cells: Vec<String> = super::parse(r.get(1)?)?;
            let cells: Vec<String> = (named.iter())
                .filter_map(|at| cells.get_mut(*at).map(std::mem::take))
                .map(short)
                .collect();
            Ok(json!({
                "row": r.get::<_, u64>(0)? + 1, "cells": cells,
                "answer": r.get::<_, Option<String>>(2)?.map(short),
                "error": r.get::<_, Option<String>>(3)?.map(short),
            }))
        })?
        .collect()
    }

    /// Hands every row of `run` in turn to `on`: its cells and its answer.
    pub fn each_row(
        &self,
        run: i64,
        mut on: impl FnMut(Vec<String>, Option<String>),
    ) -> Result<()> {
        let mut all =
            (self.0).prepare("SELECT cells, answer FROM run_rows WHERE run = ?1 ORDER BY row")?;
        let mut rows = all.query([run])?;
        while let Some(r) = rows.next()? {
            on(super::parse(r.get(0)?)?, r.get(1)?);
        }
        Ok(())
    }
}
