//! The same request for every row of a table ("Every row"). Each row is a question aside of its
//! own (`Op::SideAsk` with `row`): no tools, no conversation, and the row's cells as outside text.
//! What comes back is stored before the next row is asked (`store::rows`). The file is read, and
//! a run is set up, on a thread of its own.

use super::*;
use crate::rows;
use crate::store::rows::{Came, Run};

/// Rows of one run that are asked at the same time.
const AT_ONCE: usize = 3;
/// Rows that are asked first, so that the person sees what comes of them.
const TRIAL: usize = 3;
/// Rows in a row that may fail before the run pauses, and times the bot may stop meanwhile.
const MAX_STRIKES: u32 = 5;
/// The longest request.
const MAX_REQUEST: usize = 20_000;
/// The most rows one `open_rows` gives, and the letters of a cell in it.
const MAX_PAGE: u64 = 200;
const MAX_CELL: usize = 300;

/// A row that the engine was asked about.
pub(super) struct AskedRow {
    pub(super) run: i64,
    round: i64,
    row: usize,
    pub(super) answer: Option<String>,
    /// The engine said that the next row would fail as this one does.
    pub(super) held: bool,
}

/// What a worker thread has to say of a run.
pub enum News {
    /// The file was read and its first rows may be asked, or why not.
    Ready {
        client: u64,
        id: Value,
        run: Result<i64, Refusal>,
    },
    /// The next rows of a run whose bot stopped.
    Go(i64),
}

fn refused(why: impl Into<String>) -> Refusal {
    ("bad_rows", why.into())
}

fn no_such_run() -> Refusal {
    ("no_such_run", "this table is not here any more".into())
}

fn run_id(f: &Value) -> Result<i64, Refusal> {
    (f.get("run").and_then(Value::as_i64)).ok_or_else(|| bad("`run` must be a number"))
}

/// What a request and the name of its column need to be, for a table with these columns. Gives
/// the columns the request uses.
fn fits(request: &str, column: &str, names: &[String]) -> Result<Vec<usize>, Refusal> {
    let used = proto::rows::used(request, names).map_err(refused)?;
    let same = |name: &&String| name.to_lowercase() == column.to_lowercase();
    if let Some(name) = names.iter().find(same) {
        return Err(refused(format!(
            "The file has a column “{name}” already. Give the new one another name."
        )));
    }
    Ok(used)
}

/// `why` as a sentence of its own.
fn sentence(why: &str) -> String {
    let why = why.trim();
    let mut letters = why.chars();
    let first = letters.next().map(|c| c.to_uppercase().to_string());
    let end = if why.ends_with(['.', '!', '?', '…']) {
        ""
    } else {
        "."
    };
    format!("{}{}{end}", first.unwrap_or_default(), letters.as_str())
}

impl Core {
    /// `read_table`: what is in a file, before anything is asked or stored.
    pub(super) fn read_table(&self, client: u64, id: &Value, f: &Value) -> Result<(), Refusal> {
        let path = str_field(f, "path")?.to_owned();
        self.reply_later(client, id, "read_table", move || {
            let table = rows::read(&path).map_err(refused)?;
            Ok(json!({
                "columns": proto::rows::names(&table.columns), "rows": table.rows.len(),
                "sheet": table.sheet, "sheets": table.sheets,
            }))
        });
        Ok(())
    }

    /// `try_rows`: asks the first rows of a file, or of a run with another request.
    pub(super) fn try_rows(&mut self, client: u64, id: &Value, f: &Value) -> Result<(), Refusal> {
        let request = str_field(f, "request")?.trim().to_owned();
        let column = str_field(f, "column")?.trim().to_owned();
        if request.is_empty() {
            return Err(refused("Write what the bot should do with each row."));
        }
        if request.len() > MAX_REQUEST {
            return Err(refused("The request is too long. Make it shorter."));
        }
        if column.is_empty() {
            return Err(refused("Give the new column a name."));
        }
        if column.chars().count() > proto::rows::MAX_NAME || column.contains(char::is_control) {
            return Err(refused(
                "The name of the new column must be one short line.",
            ));
        }
        let old = match f.get("run") {
            None | Some(Value::Null) => None,
            Some(_) => {
                let run = self.rows_of(run_id(f)?)?;
                if run.state == "running" {
                    return Err(("busy", "It is at work on this table. Stop it first.".into()));
                }
                Some(run)
            }
        };
        let bot = match &old {
            Some(run) => run.bot.clone(),
            None => self.bot_of(f)?,
        };
        self.may_ask_rows(&bot)?;
        let path = match &old {
            Some(_) => None,
            None => Some(str_field(f, "path")?.to_owned()),
        };
        if let Some(run) = &old {
            // What is still asked with the old words is nobody's answer.
            fits(&request, &column, &run.names)?;
            self.stop_asked_rows(&run.bot, run.id);
        }
        let (tx, id, db, now) = (self.tx.clone(), id.clone(), paths::db(), now_ms());
        thread::spawn(move || {
            let run = (|| {
                let store = Store::open_writer(&db).map_err(internal)?;
                let (run, used, new) = match (old, path) {
                    (Some(run), _) => {
                        let used = fits(&request, &column, &run.names)?;
                        (run.id, used, false)
                    }
                    (None, path) => {
                        let path = path.unwrap_or_default();
                        let table = rows::read(&path).map_err(refused)?;
                        let names = proto::rows::names(&table.columns);
                        let used = fits(&request, &column, &names)?;
                        let file = Path::new(&path).file_name().unwrap_or_default();
                        let file = file.to_string_lossy();
                        let run = store.add_rows(&bot, &file, &table, now).map_err(internal)?;
                        (run, used, true)
                    }
                };
                match store.begin_rows(run, (&request, &column), &used, TRIAL) {
                    Ok(true) => Ok(run),
                    other => {
                        if new {
                            let _ = store.delete_rows(run);
                        }
                        other.map_err(internal)?;
                        Err(refused(
                            "The columns you named are empty in every row. Name others.",
                        ))
                    }
                }
            })();
            let _ = tx.send(Msg::Rows(News::Ready { client, id, run }));
        });
        Ok(())
    }

    pub(super) fn on_rows(&mut self, news: News) {
        match news {
            News::Ready { client, id, run } => {
                if let Ok(run) = &run {
                    self.strikes.remove(run);
                    self.go_on_with_rows(*run);
                }
                let reply = run.map(|run| json!({"run": run}));
                self.reply(client, &id, "try_rows", reply);
            }
            News::Go(run) => self.go_on_with_rows(run),
        }
    }

    fn rows_of(&self, run: i64) -> Result<Run, Refusal> {
        (self.store.rows_run(run).map_err(internal)?).ok_or_else(no_such_run)
    }

    /// Whether `bot` can be asked about rows now, and no other table of its is at work.
    fn may_ask_rows(&self, bot: &str) -> Result<(), Refusal> {
        if self.store.agent(bot).map_err(internal)?.is_some() {
            return Err((
                "not_supported",
                "This bot runs on an installed agent, which cannot be asked row by row. Choose a \
                 bot that runs on Bate."
                    .into(),
            ));
        }
        if self.store.running_rows(bot).map_err(internal)?.is_some() {
            return Err((
                "busy",
                "This bot is at work on another table. Wait until it is done, or pause it.".into(),
            ));
        }
        Ok(())
    }

    /// `act_rows`: what the person does with a run that is there.
    pub(super) fn act_rows(&mut self, f: &Value) -> Result<Value, Refusal> {
        let run = self.rows_of(run_id(f)?)?;
        let id = run.id;
        let action = str_field(f, "action")?;
        match action {
            "pause" => {
                // What is asked already is paid for: its answers are kept as they come.
                (self.store.move_rows(id, &["running"], "paused", None)).map_err(internal)?;
            }
            "stop" => {
                (self
                    .store
                    .move_rows(id, &["running", "paused"], "stopped", None))
                .map_err(internal)?;
                self.stop_asked_rows(&run.bot, id);
            }
            "delete" => {
                self.stop_asked_rows(&run.bot, id);
                self.store.delete_rows(id).map_err(internal)?;
                self.strikes.remove(&id);
            }
            "go_on" | "run_all" | "again" => {
                if run.state == "running" {
                    return Ok(json!({"deleted": false}));
                }
                self.may_ask_rows(&run.bot)?;
                match action {
                    "run_all" => self.store.all_rows(id).map_err(internal)?,
                    "again" => {
                        self.store.failed_rows_again(id).map_err(internal)?;
                    }
                    _ => {}
                }
                let from = ["paused", "stopped", "done"];
                (self.store.move_rows(id, &from, "running", None)).map_err(internal)?;
                self.strikes.remove(&id);
                self.go_on_with_rows(id);
            }
            _ => {
                return Err(bad(
                    "`action` must be go_on, run_all, again, pause, stop or delete",
                ));
            }
        }
        self.broadcast(&json!({"type": "rows_changed", "run": id}));
        Ok(json!({"deleted": action == "delete"}))
    }

    /// `list_rows`: every run, the newest first.
    pub(super) fn list_rows(&self, client: u64, id: &Value) {
        let db = paths::db();
        self.reply_later(client, id, "list_rows", move || {
            let store = Store::open_readonly(&db).map_err(internal)?;
            Ok(json!({"runs": store.rows_runs(None).map_err(internal)?}))
        });
    }

    /// `open_rows`: how far a run is, and some of its rows.
    pub(super) fn open_rows(&self, client: u64, id: &Value, f: &Value) -> Result<(), Refusal> {
        let run = run_id(f)?;
        let from = f.get("from").and_then(Value::as_u64).unwrap_or(0);
        let count = f.get("count").and_then(Value::as_u64).unwrap_or(MAX_PAGE);
        let failed = f.get("failed").and_then(Value::as_bool).unwrap_or(false);
        let db = paths::db();
        self.reply_later(client, id, "open_rows", move || {
            let store = Store::open_readonly(&db).map_err(internal)?;
            let of = store.rows_run(run).map_err(internal)?;
            let of = of.ok_or_else(no_such_run)?;
            let used = proto::rows::used(&of.request, &of.names).unwrap_or_default();
            let named: Vec<&String> = used.iter().filter_map(|at| of.names.get(*at)).collect();
            let all = store.rows_runs(Some(run)).map_err(internal)?;
            let rows = store
                .some_rows(run, (from, count.min(MAX_PAGE)), failed, &used, MAX_CELL)
                .map_err(internal)?;
            Ok(json!({"run": all.first(), "named": named, "rows": rows}))
        });
        Ok(())
    }

    /// `save_rows`: the table with the new column as a file of its own, whatever is done of it.
    pub(super) fn save_rows(&self, client: u64, id: &Value, f: &Value) -> Result<(), Refusal> {
        let run = run_id(f)?;
        let (db, now) = (paths::db(), now_ms());
        self.reply_later(client, id, "save_rows", move || {
            let store = Store::open_readonly(&db).map_err(internal)?;
            let of = store.rows_run(run).map_err(internal)?;
            let path = rows::save(&store, &of.ok_or_else(no_such_run)?, now)
                .map_err(|e| ("export_failed", e.to_string()))?;
            Ok(json!({"path": path}))
        });
        Ok(())
    }

    /// The rows the engine of `bot` is asked about now for `run`, with their requests.
    fn asked_rows(&self, bot: &str, run: i64) -> Vec<(String, i64, usize)> {
        (self.engines.get(bot).iter())
            .flat_map(|r| &r.waiting)
            .filter_map(|(id, w)| match w {
                Waiter::Row(at) if at.run == run => Some((id.clone(), at.round, at.row)),
                _ => None,
            })
            .collect()
    }

    fn stop_asked_rows(&mut self, bot: &str, run: i64) {
        for (request, ..) in self.asked_rows(bot, run) {
            if let Err((_, e)) = self.send_op(bot, Op::StopSideAsk { request }, Waiter::Quiet) {
                log!("bot {bot}: a row is not stopped: {e}");
            }
        }
    }

    /// Asks the next rows of `run`, as many as may be asked at once, if it goes; with none left
    /// to ask, and none under way, it is done.
    fn go_on_with_rows(&mut self, id: i64) {
        if let Err((_, why)) = self.ask_next_rows(id) {
            self.pause_rows(id, &why);
        }
        self.broadcast(&json!({"type": "rows_changed", "run": id}));
    }

    fn ask_next_rows(&mut self, id: i64) -> Result<(), Refusal> {
        let Some(run) = self.store.rows_run(id).map_err(internal)? else {
            return Ok(());
        };
        let under_way: Vec<usize> = (self.asked_rows(&run.bot, id).into_iter())
            .filter(|(_, round, _)| *round == run.round)
            .map(|(_, _, row)| row)
            .collect();
        let free = AT_ONCE.saturating_sub(under_way.len());
        let next = (self.store.next_rows(&run, &under_way, free.max(1))).map_err(internal)?;
        if next.is_empty() {
            if under_way.is_empty() {
                // Also one that was paused while its last rows were asked.
                let from = ["running", "paused"];
                (self.store.move_rows(id, &from, "done", None)).map_err(internal)?;
            }
            return Ok(());
        }
        if run.state != "running" {
            return Ok(());
        }
        // Two files can be read for one bot at once.
        if self.store.running_rows(&run.bot).map_err(internal)? != Some(id) {
            return Err(refused("The bot is at work on another table."));
        }
        let used = proto::rows::used(&run.request, &run.names).map_err(refused)?;
        if self.store.agent(&run.bot).map_err(internal)?.is_some() {
            return Err(refused(
                "The bot runs on an installed agent now, which cannot be asked row by row.",
            ));
        }
        for (row, mut cells) in next.into_iter().take(free) {
            if self.is_paused(&run.bot) {
                return Err(refused("The bot is paused. Resume it, then go on."));
            }
            // Nobody may be looking, so what the bot may use with nobody there holds.
            if let Some(why) = self.token_stop(&run.bot, true) {
                return Err(("limit", why));
            }
            let mut named = serde_json::Map::new();
            for at in &used {
                if let (Some(name), Some(cell)) = (run.names.get(*at), cells.get_mut(*at)) {
                    named.insert(name.clone(), json!(std::mem::take(cell)));
                }
            }
            self.ensure_engine(&run.bot, None)?;
            let op = Op::SideAsk {
                text: run.request.clone(),
                session: None,
                row: Some(Value::Object(named).to_string()),
            };
            let asked = AskedRow {
                run: id,
                round: run.round,
                row,
                answer: None,
                held: false,
            };
            self.send_aside(&run.bot, "", op, Waiter::Row(asked))?;
        }
        Ok(())
    }

    fn pause_rows(&mut self, run: i64, why: &str) {
        let why = sentence(why);
        if let Err(e) = (self.store).move_rows(run, &["running"], "paused", Some(&why)) {
            log!("the run {run} over a table is not paused: {e}");
        }
    }

    /// The engine answered for a row, or said why not.
    pub(super) fn on_row(&mut self, bot: &str, asked: AskedRow, error: Option<String>) {
        let AskedRow {
            run, round, row, ..
        } = asked;
        let strikes = self.strikes.get(&run).copied().unwrap_or(0);
        let came = match (error, asked.answer) {
            (None, Some(answer)) => {
                self.strikes.remove(&run);
                let answer = self.scrub_text_for_bot(bot, &answer);
                self.store.row_came(run, round, row, &Came::Answer(&answer))
            }
            // It was stopped: the row is as if it had not been asked.
            (Some(e), _) if e == "aborted" => Ok(true),
            (Some(e), _) if asked.held => {
                let e = self.scrub_text_for_bot(bot, &e);
                self.pause_rows(run, &e);
                Ok(true)
            }
            (e, _) => {
                let e = e.unwrap_or_else(|| "the model returned no answer".to_owned());
                let e = sentence(&self.scrub_text_for_bot(bot, &e));
                let came = self.store.row_came(run, round, row, &Came::Failed(&e));
                if matches!(came, Ok(true)) {
                    self.strikes.insert(run, strikes + 1);
                    if strikes + 1 >= MAX_STRIKES {
                        self.pause_rows(
                            run,
                            &format!("{MAX_STRIKES} rows failed one after the other. {e}"),
                        );
                    }
                }
                came
            }
        };
        if let Err(e) = came {
            self.pause_rows(run, &format!("An answer could not be stored: {e}"));
        }
        self.go_on_with_rows(run);
    }

    /// The engine of a bot stopped while it was asked about rows of `runs`: they are asked again,
    /// unless that happens over and over.
    pub(super) fn rows_lost_engine(&mut self, runs: &[i64]) {
        for run in runs {
            let strikes = self.strikes.entry(*run).or_default();
            *strikes += 1;
            if *strikes >= MAX_STRIKES {
                self.pause_rows(*run, "The bot stopped again and again while it was asked");
            }
            let _ = self.tx.send(Msg::Rows(News::Go(*run)));
        }
    }

    /// Whether the engine `r` is asked about rows, which keeps the Mac awake as a turn does.
    pub(super) fn asks_rows(r: &Running) -> bool {
        r.waiting.values().any(|w| matches!(w, Waiter::Row(_)))
    }

    /// Whether a table is at work, or a row of a paused one is still under way: cut off now, those
    /// rows would be paid for twice. Between two rows only the store knows.
    pub(super) fn tables_at_work(&self) -> bool {
        self.engines.values().any(Self::asks_rows)
            || self.store.any_rows_running().unwrap_or_else(|e| {
                log!("whether a table is at work is not known: {e}");
                true
            })
    }

    /// A request for a row was answered: what it used is counted for it too.
    pub(super) fn count_for_row(
        &self,
        bot: &str,
        request: &str,
        used: proto::Tokens,
        cost: Option<u64>,
    ) {
        let waiting = self.engines.get(bot).and_then(|r| r.waiting.get(request));
        if let Some(Waiter::Row(at)) = waiting
            && let Err(e) = (self.store).row_used(at.run, at.round, at.row, used.total(), cost)
        {
            log!("bot {bot}: what a row used is not kept: {e}");
        }
    }
}
