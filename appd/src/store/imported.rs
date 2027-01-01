//! Conversations that came in from the export of another app: how they are stored, found again and
//! handed to the bot. Each has a row in `imported`, which goes with its conversation.

use super::{Result, Store, parse, title_of};
use crate::sys::random_hex;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

/// The nonces of the prompts that came in with an import begin with this: the engine knows none
/// of them, so a conversation cannot be taken back to one.
pub const NONCE: &str = "imported-";

/// The order in which a bot's conversations are its current one: an imported conversation that
/// nobody has written in yet is no place for a prompt that names none.
pub(super) const CURRENT_FIRST: &str = "ORDER BY ephemeral, archived, \
     (archived AND id IN (SELECT conversation FROM imported WHERE told = '')), \
     touched_at DESC, rowid DESC LIMIT 1";

/// One message: the person's, or the other app's answer.
pub struct Said {
    pub at: u64,
    pub person: bool,
    pub text: String,
}

/// A conversation as it is stored.
pub struct Imported {
    /// The app it comes from.
    pub source: &'static str,
    /// The id that app gave it.
    pub id: String,
    pub title: String,
    pub created: u64,
    pub touched: u64,
    /// The messages it had in the export, before answers that follow each other were joined.
    pub messages: u64,
    pub said: Vec<Said>,
}

/// Whether a conversation of an export is here already.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Known {
    New,
    Same,
    /// It is here, and the export has more messages of it than came in then.
    Grown,
}

impl Store {
    /// Whether `bot` has a conversation besides `but` that a prompt which names none may go to:
    /// neither off the record nor an imported one that nobody has written in.
    pub fn has_other_to_write_in(&self, bot: &str, but: &str) -> Result<bool> {
        self.0.query_row(
            "SELECT EXISTS(SELECT 1 FROM conversations WHERE bot = ?1 AND id != ?2 AND ephemeral = 0 \
             AND NOT (archived AND id IN (SELECT conversation FROM imported WHERE told = '')))",
            [bot, but],
            |r| r.get(0),
        )
    }

    /// Whether any bot has the conversation `id` of `source`.
    pub fn imported_before(&self, source: &str, id: &str, messages: u64) -> Result<Known> {
        let had: Option<u64> = self
            .0
            .prepare_cached(
                "SELECT max(messages) FROM imported WHERE source = ?1 AND source_id = ?2",
            )?
            .query_row([source, id], |r| r.get(0))?;
        Ok(match had {
            None => Known::New,
            Some(had) if had < messages => Known::Grown,
            Some(_) => Known::Same,
        })
    }

    /// Stores conversations as `bot`'s, archived and read, all or none.
    pub fn add_imported(&self, bot: &str, all: &[Imported]) -> Result<()> {
        let tx = self.0.unchecked_transaction()?;
        {
            let mut add = tx.prepare_cached(
                "INSERT OR IGNORE INTO conversations(id, bot, created_at, touched_at, title, archived) \
                 VALUES (?1, ?2, ?3, ?4, ?5, 1)",
            )?;
            let mut write = tx.prepare_cached(
                "INSERT INTO transcript(conversation, at, entry) VALUES (?1, ?2, ?3)",
            )?;
            let mut index = tx.prepare_cached(
                "INSERT INTO search_items(seq, conversation, at, kind, text) VALUES (?1, ?2, ?3, ?4, ?5)",
            )?;
            for one in all {
                let first = one.said.iter().find(|s| s.person).or(one.said.first());
                let title = match one.title.as_str() {
                    "" => title_of(first.map_or("", |s| &s.text)),
                    title => title.to_owned(),
                };
                // The ids are short, and an import makes thousands: one that is taken is made anew.
                let id = loop {
                    let id = random_hex(4);
                    if add.execute(params![id, bot, one.created, one.touched, title])? > 0 {
                        break id;
                    }
                };
                for (n, said) in one.said.iter().enumerate() {
                    let (kind, entry) = if said.person {
                        let nonce = format!("{NONCE}{id}-{n}");
                        let entry = json!({"type": "prompt", "nonce": nonce, "text": said.text});
                        ("user", entry)
                    } else {
                        ("reply", json!({"type": "text", "delta": said.text}))
                    };
                    write.execute(params![id, said.at, entry.to_string()])?;
                    let seq = tx.last_insert_rowid();
                    index.execute(params![seq, id, said.at, kind, said.text])?;
                }
                tx.prepare_cached(
                    "INSERT INTO seen(conversation, seq) SELECT ?1, max(seq) FROM transcript WHERE conversation = ?1",
                )?
                .execute([&id])?;
                tx.prepare_cached(
                    "INSERT INTO imported(conversation, source, source_id, messages) VALUES (?1, ?2, ?3, ?4)",
                )?
                .execute(params![id, one.source, one.id, one.messages])?;
            }
        }
        tx.commit()
    }

    /// The app the conversation came from, when the bot has yet to be given what was said in it:
    /// no prompt that carried it is left in the conversation.
    pub fn imported_untold(&self, conversation: &str) -> Result<Option<String>> {
        self.0
            .prepare_cached(
                "SELECT source FROM imported WHERE conversation = ?1 AND (told = '' OR NOT EXISTS( \
                 SELECT 1 FROM transcript WHERE conversation = ?1 \
                 AND json_extract(entry, '$.type') = 'prompt' AND json_extract(entry, '$.nonce') = told))",
            )?
            .query_row([conversation], |r| r.get(0))
            .optional()
    }

    /// The prompt `nonce` carried what was said before; an empty one: nothing did.
    pub fn set_imported_told(&self, conversation: &str, nonce: &str) -> Result<()> {
        self.0
            .prepare_cached("UPDATE imported SET told = ?2 WHERE conversation = ?1")?
            .execute([conversation, nonce])
            .map(drop)
    }

    /// The newest messages of a conversation that fit in `room` bytes, the oldest first, each
    /// with who wrote it, and whether older ones were left out.
    pub fn said_before(&self, conversation: &str, room: usize) -> Result<(String, bool)> {
        let mut read = self.0.prepare_cached(
            "SELECT entry FROM transcript WHERE conversation = ?1 \
             AND json_extract(entry, '$.type') IN ('prompt', 'text') ORDER BY seq DESC",
        )?;
        let mut rows = read.query([conversation])?;
        // Newest first; the pieces of one answer follow each other, its last one first.
        let mut said: Vec<(bool, Vec<String>)> = Vec::new();
        let mut used = 0;
        let mut whole = true;
        while let Some(row) = rows.next()? {
            let mut entry: Value = parse(row.get(0)?)?;
            let person = entry["type"] == "prompt";
            let key = if person { "text" } else { "delta" };
            let Value::String(mut text) = entry[key].take() else {
                continue;
            };
            if used + text.len() > room {
                whole = false;
                // The very last message is cut rather than left out.
                if said.is_empty() {
                    text.truncate(text.floor_char_boundary(room));
                    said.push((person, vec![text]));
                }
                break;
            }
            used += text.len() + "\n\nPerson: ".len();
            match said.last_mut() {
                Some((false, pieces)) if !person => pieces.push(text),
                _ => said.push((person, vec![text])),
            }
        }
        let mut words = String::with_capacity(used);
        for (person, pieces) in said.iter().rev() {
            if !words.is_empty() {
                words.push_str("\n\n");
            }
            words.push_str(if *person { "Person: " } else { "Assistant: " });
            words.extend(pieces.iter().rev().map(String::as_str));
        }
        Ok((words, !whole))
    }
}

/// A fork of an imported conversation holds what was said too, and is no second copy of what the
/// export had.
pub(super) fn forked(conn: &Connection, from: &str, to: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO imported SELECT ?1, source, '', 0, told FROM imported WHERE conversation = ?2",
        [to, from],
    )
    .map(drop)
}
