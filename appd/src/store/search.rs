//! Finding words in what was said: the prompts and replies of conversations, the newest first,
//! read a page at a time.

use super::{Result, Store, caused_words, fallback_snippet, parse_search_query, sentence, snippet};
use rusqlite::params;
use serde::Serialize;

/// A place `search` found the words.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Hit {
    pub bot: String,
    pub conversation: String,
    pub seq: i64,
    /// When the words were written, in Unix milliseconds.
    pub at_ms: u64,
    /// `user` (a prompt) or `reply`.
    pub kind: &'static str,
    /// Another bot wrote it: a prompt it caused.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub by_bot: bool,
    /// Its conversation is archived.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub archived: bool,
    /// What its conversation is called: the person's name for it, else its title, if any.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub title: String,
    pub snippet: String,
}

/// Who wrote the words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Author {
    /// The person: their prompts, without those another bot caused.
    Person,
    /// A bot: its replies, and the prompts a bot caused.
    Bot,
}

/// The last hit of a page: the next page has what comes after it. It names a place in the order
/// and no number of hits, so what is said between two pages moves nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mark {
    at: i64,
    seq: i64,
}

impl Mark {
    pub fn parse(words: &str) -> Option<Mark> {
        let (at, seq) = words.split_once('-')?;
        Some(Mark {
            at: at.parse().ok()?,
            seq: seq.parse().ok()?,
        })
    }
}

impl std::fmt::Display for Mark {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}-{}", self.at, self.seq)
    }
}

/// What is looked for, and where. What is left out narrows nothing.
#[derive(Clone, Debug, Default)]
pub struct Search {
    pub text: String,
    pub bot: Option<String>,
    /// Of the bots of this project.
    pub project: Option<String>,
    pub conversation: Option<String>,
    /// Written at this time or later, in Unix milliseconds.
    pub since: Option<u64>,
    /// Written before this time.
    pub until: Option<u64>,
    pub author: Option<Author>,
    /// Archived conversations are left out.
    pub no_archived: bool,
    /// The page after this one's last hit.
    pub from: Option<Mark>,
    /// Snippets are the whole sentence, when it is not too long.
    pub sentence: bool,
    pub limit: usize,
}

/// A page of hits.
#[derive(Debug, Serialize)]
pub struct Found {
    pub hits: Vec<Hit>,
    /// Where the next page goes on, when there is one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
}

/// The rows that may be hits, in order. Only the numbers are sorted: the words are read for the
/// hits that are shown. By time and not by `seq`, which an imported conversation of years ago has
/// the newest of.
const WHERE: &str = "c.ephemeral = 0 \
     AND (?1 IS NULL OR c.bot = ?1) \
     AND (?2 IS NULL OR c.bot IN (SELECT id FROM bots WHERE project = ?2)) \
     AND (?3 IS NULL OR s.conversation = ?3) \
     AND (?4 IS NULL OR s.at >= ?4) \
     AND (?5 IS NULL OR s.at < ?5) \
     AND (?6 = 0 OR c.archived = 0) \
     AND (?7 = 0 OR s.kind = 'user') \
     AND (?8 IS NULL OR (s.at, s.seq) < (?8, ?9)) \
     ORDER BY s.at DESC, s.seq DESC";

impl Store {
    /// The newest prompts and replies matching the structured query `text` (any case), at most
    /// `limit` of them. A reply is searched whole, as the chat shows it: a run of text pieces,
    /// found at the `seq` of its first.
    pub fn search_page(&self, of: &Search) -> Result<Found> {
        let mut found = Found {
            hits: Vec::new(),
            next: None,
        };
        let parsed = parse_search_query(&of.text, false);
        if of.limit == 0 || parsed.is_empty() {
            return Ok(found);
        }
        let number = |ms: u64| i64::try_from(ms).unwrap_or(i64::MAX);
        let since = parsed.after_ms.max(of.since).map(number);
        let until = [parsed.before_ms, of.until]
            .into_iter()
            .flatten()
            .min()
            .map(number);
        let fts = parsed.can_use_fts().then(|| parsed.fts_match_query());
        let sql = match fts {
            Some(_) => format!(
                "SELECT s.seq FROM search_fts f JOIN search_items s ON s.seq = f.rowid \
                 JOIN conversations c ON c.id = s.conversation \
                 WHERE search_fts MATCH ?10 AND {WHERE}"
            ),
            None => format!(
                "SELECT s.seq FROM search_items s JOIN conversations c ON c.id = s.conversation \
                 WHERE ?10 IS NULL AND {WHERE}"
            ),
        };
        let mut list = self.0.prepare_cached(&sql)?;
        let mut rows = list.query(params![
            of.bot,
            of.project,
            of.conversation,
            since,
            until,
            of.no_archived,
            of.author == Some(Author::Person),
            of.from.map(|m| m.at),
            of.from.map(|m| m.seq),
            fts,
        ])?;
        let mut read = self.0.prepare_cached(
            "SELECT s.conversation, c.bot, s.at, s.kind, s.text, \
             (SELECT json_extract(t.entry, '$.nonce') FROM transcript t WHERE t.seq = s.seq), \
             c.archived, CASE c.name WHEN '' THEN c.title ELSE c.name END \
             FROM search_items s JOIN conversations c ON c.id = s.conversation WHERE s.seq = ?1",
        )?;
        while let Some(row) = rows.next()? {
            let seq: i64 = row.get(0)?;
            let hit = read.query_row([seq], |row| {
                let kind: String = row.get(3)?;
                let text: String = row.get(4)?;
                let nonce: Option<String> = row.get(5)?;
                let kind = match kind.as_str() {
                    "user" => "user",
                    "reply" => "reply",
                    _ => return Ok(None),
                };
                // The index holds the whole prompt; the chat shows only another bot's words.
                let caused = (kind == "user")
                    .then(|| caused_words(nonce.as_deref().unwrap_or(""), &text))
                    .flatten();
                let by_bot = caused.is_some();
                let author = match kind == "user" && !by_bot {
                    true => Author::Person,
                    false => Author::Bot,
                };
                if of.author.is_some_and(|asked| asked != author) {
                    return Ok(None);
                }
                let text = caused.unwrap_or(&text);
                let folded = proto::fold::fold(text);
                let has = |term: &String| folded.contains(term.as_str());
                if parsed.excluded_folded.iter().any(has) || !parsed.positive_folded.iter().all(has)
                {
                    return Ok(None);
                }
                let shown = match parsed.positive_folded.first() {
                    Some(first) if of.sentence => sentence(text, first),
                    Some(first) => snippet(text, first),
                    None => Some(fallback_snippet(text, false)),
                };
                let Some(snippet) = shown else {
                    return Ok(None);
                };
                Ok(Some(Hit {
                    conversation: row.get(0)?,
                    bot: row.get(1)?,
                    seq,
                    at_ms: row.get(2)?,
                    kind,
                    by_bot,
                    archived: row.get(6)?,
                    title: row.get(7)?,
                    snippet,
                }))
            })?;
            let Some(hit) = hit else { continue };
            if let Some(last) = found.hits.last().filter(|_| found.hits.len() == of.limit) {
                let mark = Mark {
                    at: number(last.at_ms),
                    seq: last.seq,
                };
                found.next = Some(mark.to_string());
                break;
            }
            found.hits.push(hit);
        }
        Ok(found)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    impl Store {
        /// The newest hits of a bot, of a conversation or of all.
        pub fn search(
            &self,
            bot: Option<&str>,
            conversation: Option<&str>,
            text: &str,
            limit: usize,
        ) -> Result<Vec<Hit>> {
            let of = Search {
                text: text.to_owned(),
                bot: bot.map(str::to_owned),
                conversation: conversation.map(str::to_owned),
                limit,
                ..Search::default()
            };
            Ok(self.search_page(&of)?.hits)
        }
    }

    /// A store in a folder of its own, gone with it.
    struct Made(Store, std::path::PathBuf);

    impl Drop for Made {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.1);
        }
    }

    fn made(tag: &str) -> Made {
        let dir = std::env::temp_dir().join(format!("appd-search-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Made(Store::open(&dir.join("app.db")).unwrap(), dir)
    }

    fn asked(text: &str) -> Search {
        Search {
            text: text.to_owned(),
            limit: 50,
            ..Search::default()
        }
    }

    fn said(nonce: &str, text: &str) -> serde_json::Value {
        json!({"type": "prompt", "nonce": nonce, "text": text})
    }

    fn times(store: &Store, of: &Search) -> Vec<u64> {
        let found = store.search_page(of).unwrap();
        assert_eq!(found.next, None);
        found.hits.iter().map(|h| h.at_ms).collect()
    }

    #[test]
    fn each_choice_leaves_out_what_it_says_and_nothing_else() {
        let Made(store, _) = &made("choices");
        for (at, bot) in ["a", "b"].into_iter().enumerate() {
            store.create_bot(bot, bot, 1 + at as u64).unwrap();
        }
        store
            .0
            .execute_batch(
                "INSERT INTO projects(id, project) VALUES ('p', '{}'); \
                 UPDATE bots SET project = 'p' WHERE id = 'b';",
            )
            .unwrap();
        let first = store.current_conversation("a").unwrap();
        let old = store.new_conversation_ephemeral("a", 2, false).unwrap().id;
        let other = store.current_conversation("b").unwrap();
        let hidden = store.new_conversation_ephemeral("a", 3, true).unwrap().id;
        store.append(&first, 10, &said("n1", "một cà phê")).unwrap();
        let reply = json!({"type": "text", "delta": "hai cà phê"});
        store.append(&first, 20, &reply).unwrap();
        store.append(&old, 30, &said("n2", "ba CÀ PHÊ")).unwrap();
        store.append(&other, 40, &said("n3", "bốn cà phê")).unwrap();
        store
            .append(&other, 50, &said("mail-7", "năm cà phê"))
            .unwrap();
        store
            .append(&hidden, 60, &said("n4", "sáu cà phê"))
            .unwrap();
        store
            .0
            .execute(
                "UPDATE conversations SET archived = 1, name = 'Kept' WHERE id = ?1",
                [&old],
            )
            .unwrap();

        // `phe` is a word the index has, `ca` one it is too short for.
        for text in ["ca phe", "ca"] {
            let all = asked(text);
            assert_eq!(times(store, &all), [50, 40, 30, 20, 10], "{text}");
            let of = |change: &dyn Fn(&mut Search)| {
                let mut of = all.clone();
                change(&mut of);
                times(store, &of)
            };
            assert_eq!(of(&|s| s.bot = Some("a".into())), [30, 20, 10]);
            assert_eq!(of(&|s| s.project = Some("p".into())), [50, 40]);
            assert_eq!(of(&|s| s.since = Some(20)), [50, 40, 30, 20]);
            assert_eq!(of(&|s| s.until = Some(20)), [10]);
            assert_eq!(of(&|s| s.author = Some(Author::Person)), [40, 30, 10]);
            assert_eq!(of(&|s| s.author = Some(Author::Bot)), [50, 20]);
            assert_eq!(of(&|s| s.no_archived = true), [50, 40, 20, 10]);
        }
        let hits = store.search_page(&asked("ca phe")).unwrap().hits;
        let archived: Vec<_> = hits.iter().filter(|h| h.archived).collect();
        assert_eq!((archived.len(), &*archived[0].title), (1, "Kept"));
    }

    #[test]
    fn many_hits_are_read_to_the_end_each_once_while_messages_arrive() {
        let Made(store, _) = &made("pages");
        store.create_bot("a", "A", 1).unwrap();
        let talk = store.current_conversation("a").unwrap();
        let mut wanted = Vec::new();
        for n in 0..1100u64 {
            // Seven messages share each time, so a page also ends between two of one time.
            let seq = store
                .append(&talk, 1000 + n / 7, &said("n", "plum jam"))
                .unwrap();
            wanted.push(seq);
        }
        wanted.reverse();
        let mut of = asked("plum");
        of.limit = 90;
        let mut read = Vec::new();
        loop {
            let page = store.search_page(&of).unwrap();
            assert!(page.hits.len() <= 90);
            read.extend(page.hits.iter().map(|h| h.seq));
            let Some(next) = page.next else { break };
            of.from = Some(Mark::parse(&next).unwrap());
            store.append(&talk, 5000, &said("n", "a new plum")).unwrap();
        }
        assert_eq!(read, wanted);
    }

    #[test]
    fn marks_alone_after_a_hit_and_a_word_of_one_character_are_read() {
        let Made(store, _) = &made("marks");
        store.create_bot("a", "A", 1).unwrap();
        let talk = store.current_conversation("a").unwrap();
        for (at, text) in [(10, "a plum\n\u{301}\u{301}"), (20, "一杯水。两杯茶。")] {
            store.append(&talk, at, &said("n", text)).unwrap();
        }
        for (text, begins) in [("plum", "a plum"), ("水", "一杯水。两杯茶。")] {
            let mut of = asked(text);
            of.sentence = true;
            let hits = store.search_page(&of).unwrap().hits;
            assert_eq!(hits.len(), 1, "{text}");
            assert!(hits[0].snippet.starts_with(begins), "{}", hits[0].snippet);
        }
    }

    /// Run by hand, for how long a page takes: 100,000 messages, half of them hits.
    #[test]
    #[ignore = "a measurement, not a check"]
    fn how_long_a_page_takes() {
        let Made(store, _) = &made("speed");
        store.create_bot("a", "A", 1).unwrap();
        let talk = store.current_conversation("a").unwrap();
        store.0.execute_batch("BEGIN").unwrap();
        for n in 0..100_000u64 {
            let text = match n % 2 {
                0 => format!("The orchard has plum tree number {n} by the old wall."),
                _ => format!("Nothing but pears in row {n}, and they want water."),
            };
            store.append(&talk, 1000 + n, &said("n", &text)).unwrap();
        }
        store.0.execute_batch("COMMIT").unwrap();
        for text in ["plum tree number 77", "plum", "pl"] {
            let mut of = asked(text);
            for page in ["first", "second"] {
                let began = std::time::Instant::now();
                let found = store.search_page(&of).unwrap();
                println!(
                    "{text:?} {page}: {} hits in {:?}",
                    found.hits.len(),
                    began.elapsed()
                );
                of.from = found.next.as_deref().and_then(Mark::parse);
            }
        }
    }
}
