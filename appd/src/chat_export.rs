//! The file with a person's conversations that ChatGPT and Claude give out: a zip with a
//! `conversations.json` (or several numbered ones), or that file by itself. Each is a list, read one
//! conversation at a time, so a file of gigabytes takes the memory of its longest conversation.
//! Everything in it is data from outside: sizes are bounded, no path in it is used, and a
//! conversation that is not as it should be is counted and left out.

use crate::download::hex;
use crate::store::imported::{Imported, Said};
use ring::digest;
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use zip::ZipArchive;

/// The JSON of one conversation. A longer one counts as broken.
const MAX_ONE: usize = 64 << 20;
/// What one conversation may take in memory once it is read, by the two costs below, which are
/// about what `Value` takes for a list or an object and for what follows a comma. A file of a few
/// bytes an object takes a hundred times its size; an export has far fewer than this allows.
const MAX_TREE: usize = 512 << 20;
const BRACKET_COST: usize = 640;
const COMMA_COST: usize = 120;
/// The words that are kept of one conversation. One with more counts as broken: it is not cut.
const MAX_WORDS: usize = 8 << 20;
/// What is unpacked of a zip in all.
const MAX_UNPACKED: u64 = 16 << 30;
const MAX_CONVERSATIONS: u64 = 50_000;
const MAX_TITLE: usize = 200;

const NOT_ONE: &str = "this is not the export of ChatGPT or Claude: choose the .zip as you downloaded it, or the \
     conversations.json in it";
const STOPPED: &str = "stopped";

/// The apps, as they are named in the database and the protocol.
const CHATGPT: &str = "chatgpt";
const CLAUDE: &str = "claude";

/// The name of an app as people know it.
pub fn name_of(source: &str) -> &'static str {
    match source {
        CHATGPT => "ChatGPT",
        _ => "Claude",
    }
}

/// What a conversation had that is not brought in.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Left {
    pub pictures: u64,
    pub files: u64,
    pub tools: u64,
}

/// One entry of the list.
pub enum Entry {
    /// It may have no words at all: `said` is empty then.
    Read(Imported, Left),
    Broken,
}

pub struct Export {
    file: File,
    /// The places in the zip of the files with conversations, in order; `None`: not a zip.
    parts: Option<(ZipArchive<File>, Vec<usize>)>,
    /// Once set, whatever reads the file ends with an error.
    stop: Arc<AtomicBool>,
}

fn said(e: impl std::fmt::Display) -> String {
    format!("the file could not be read: {e}")
}

/// Where a file of a zip stands among those with conversations; `None` for any other file.
fn part(name: &str) -> Option<u64> {
    let name = name.rsplit(['/', '\\']).next()?;
    let middle = name.strip_prefix("conversations")?.strip_suffix(".json")?;
    if middle.is_empty() {
        return Some(0);
    }
    let number = middle.strip_prefix('-')?;
    number.parse::<u64>().ok()?.checked_add(1)
}

impl Export {
    pub fn open(path: &Path, stop: Arc<AtomicBool>) -> Result<Export, String> {
        let mut file = OpenOptions::new()
            .read(true)
            // Not a link, and not a pipe that would wait.
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
            .map_err(|e| match e.raw_os_error() {
                Some(libc::ELOOP) => "this is a link: choose the file itself".to_owned(),
                _ => said(e),
            })?;
        if !file.metadata().map_err(said)?.is_file() {
            return Err(NOT_ONE.into());
        }
        let mut magic = Vec::with_capacity(4);
        (&mut file).take(4).read_to_end(&mut magic).map_err(said)?;
        if magic != b"PK\x03\x04" {
            return Ok(Export {
                file,
                parts: None,
                stop,
            });
        }
        let zip = ZipArchive::new(file.try_clone().map_err(said)?).map_err(said)?;
        let mut parts: Vec<(u64, usize)> = (0..zip.len())
            .filter_map(|at| Some((part(&zip.name_for_index(at)?.ok()?)?, at)))
            .collect();
        parts.sort_unstable();
        if parts.is_empty() {
            let inner = (0..zip.len())
                .filter_map(|at| zip.name_for_index(at)?.ok())
                .any(|name| name.ends_with(".zip"));
            return Err(if inner {
                "the conversations are in another .zip inside this one: open it in Finder and \
                 choose the .zip in it whose name begins with conversations"
                    .into()
            } else {
                NOT_ONE.into()
            });
        }
        let parts = parts.into_iter().map(|(_, at)| at).collect();
        Ok(Export {
            file,
            parts: Some((zip, parts)),
            stop,
        })
    }

    /// The SHA-256 of the whole file (hex).
    pub fn sha256(&mut self) -> Result<String, String> {
        self.file.seek(SeekFrom::Start(0)).map_err(said)?;
        let mut sum = digest::Context::new(&digest::SHA256);
        let mut piece = vec![0; 1 << 20];
        loop {
            if self.stop.load(Ordering::Relaxed) {
                return Err(STOPPED.into());
            }
            match self.file.read(&mut piece).map_err(said)? {
                0 => return Ok(hex(sum.finish().as_ref())),
                n => sum.update(&piece[..n]),
            }
        }
    }

    /// Calls `take` with the JSON of each conversation, in order; with `None` for one that is too
    /// long or that the file ends in. Ends early, and well, when `take` says `false`.
    fn each(&mut self, mut take: impl FnMut(Option<&[u8]>) -> bool) -> Result<(), String> {
        let mut one = Vec::new();
        let mut count = 0;
        let stop = &*self.stop;
        let mut list = |from: &mut dyn Read| -> Result<bool, String> {
            let mut list = List::begin(from, stop)?;
            loop {
                let found = list.next(&mut one).map_err(said)?;
                if found == Found::End {
                    return Ok(true);
                }
                count += 1;
                if count > MAX_CONVERSATIONS {
                    return Err(format!(
                        "the file holds more than {MAX_CONVERSATIONS} conversations"
                    ));
                }
                if !take((found == Found::One).then_some(&one)) {
                    return Ok(false);
                }
                if found == Found::Cut {
                    return Ok(true);
                }
            }
        };
        match &mut self.parts {
            None => {
                self.file.seek(SeekFrom::Start(0)).map_err(said)?;
                list(&mut self.file)?;
            }
            Some((zip, parts)) => {
                let mut room = MAX_UNPACKED;
                for at in parts.iter() {
                    let entry = zip.by_index(*at).map_err(said)?;
                    let mut entry = entry.take(room);
                    let more = list(&mut entry)?;
                    room = entry.limit();
                    if room == 0 {
                        return Err("the file is too large once unpacked".into());
                    }
                    if !more {
                        break;
                    }
                }
            }
        }
        Ok(())
    }

    /// How many entries the list has.
    pub fn count(&mut self) -> Result<u64, String> {
        let mut count = 0;
        self.each(|_| {
            count += 1;
            true
        })?;
        Ok(count)
    }

    /// Calls `take` with each entry of the list as it is stored, until it says `false`. `now`:
    /// no time is later than that.
    pub fn read(&mut self, now: u64, mut take: impl FnMut(Entry) -> bool) -> Result<(), String> {
        let mut known = false;
        let mut any = false;
        self.each(|json| {
            any = true;
            let entry = match json.and_then(parse) {
                // Another app's file, and not one broken conversation.
                Some(Parsed::Other) | None => Entry::Broken,
                Some(Parsed::Known(found)) => {
                    known = true;
                    found
                        .and_then(|found| found.done(now))
                        .map_or(Entry::Broken, |(one, left)| Entry::Read(one, left))
                }
            };
            take(entry)
        })?;
        match (any, known) {
            (true, false) => Err(NOT_ONE.into()),
            (false, _) => Err("there are no conversations in the file".into()),
            _ => Ok(()),
        }
    }
}

/// What [`List::next`] came upon.
#[derive(PartialEq, Eq)]
enum Found {
    One,
    TooLong,
    /// The file ends in the middle of it.
    Cut,
    End,
}

/// The entries of a JSON list, cut out of a stream without reading what is in them.
struct List<'a, R> {
    from: BufReader<R>,
    stop: &'a AtomicBool,
}

impl<'a, R: Read> List<'a, R> {
    fn begin(from: R, stop: &'a AtomicBool) -> Result<List<'a, R>, String> {
        let mut from = BufReader::with_capacity(1 << 16, from);
        loop {
            let bytes = from.fill_buf().map_err(said)?;
            let Some(&first) = bytes.first() else {
                return Err(NOT_ONE.into());
            };
            from.consume(1);
            match first {
                b'[' => return Ok(List { from, stop }),
                // White space, or the mark some programs put before UTF-8.
                b' ' | b'\t' | b'\r' | b'\n' | 0xEF | 0xBB | 0xBF => {}
                _ => return Err(NOT_ONE.into()),
            }
        }
    }

    /// Puts the next entry in `one`.
    fn next(&mut self, one: &mut Vec<u8>) -> io::Result<Found> {
        one.clear();
        let (mut begun, mut in_string, mut escaped, mut long) = (false, false, false, false);
        let (mut depth, mut tree) = (0u64, 0usize);
        loop {
            if self.stop.load(Ordering::Relaxed) {
                return Err(io::Error::other(STOPPED));
            }
            let bytes = self.from.fill_buf()?;
            if bytes.is_empty() {
                return Ok(Found::Cut);
            }
            let (mut first, mut used) = (0, 0);
            let mut over = false;
            for &b in bytes {
                if !begun {
                    match b {
                        b' ' | b'\t' | b'\r' | b'\n' | b',' => {
                            used += 1;
                            first = used;
                            continue;
                        }
                        b']' => {
                            self.from.consume(used + 1);
                            return Ok(Found::End);
                        }
                        _ => begun = true,
                    }
                }
                if in_string {
                    match b {
                        _ if escaped => escaped = false,
                        b'\\' => escaped = true,
                        b'"' => in_string = false,
                        _ => {}
                    }
                } else {
                    match b {
                        b'"' => in_string = true,
                        b'{' | b'[' => {
                            depth += 1;
                            tree = tree.saturating_add(BRACKET_COST);
                        }
                        // What is no object or list ends where the next entry begins.
                        b',' | b']' | b'}' if depth == 0 => over = true,
                        b'}' | b']' => {
                            depth -= 1;
                            over = depth == 0;
                            used += usize::from(over);
                        }
                        b',' => tree = tree.saturating_add(COMMA_COST),
                        _ => {}
                    }
                    if over {
                        break;
                    }
                }
                used += 1;
            }
            long |= one.len() + used - first > MAX_ONE || tree > MAX_TREE;
            if !long {
                one.extend_from_slice(&bytes[first..used]);
            }
            // A closing bracket too many is stepped over, or it would be met again and again.
            let stray = over && used == first && bytes[used] == b'}';
            self.from.consume(used + usize::from(stray));
            if over {
                return Ok(if long { Found::TooLong } else { Found::One });
            }
        }
    }
}

enum Parsed {
    /// A conversation of an app; `None`: a broken one.
    Known(Option<Reading>),
    Other,
}

fn parse(json: &[u8]) -> Option<Parsed> {
    let one: Value = serde_json::from_slice(json)
        .or_else(|_| serde_json::from_slice(&mended(json)))
        .ok()?;
    Some(if one["mapping"].is_object() {
        Parsed::Known(chatgpt(&one))
    } else if one["chat_messages"].is_array() {
        Parsed::Known(claude(&one))
    } else {
        Parsed::Other
    })
}

/// The JSON with each half of a surrogate pair that stands alone as the sign for a character that
/// is not known: the exports have some, where a name or a text was cut.
fn mended(json: &[u8]) -> Vec<u8> {
    let code = |at: usize| -> Option<u32> {
        let digits = json.get(at..at + 6)?.strip_prefix(b"\\u")?;
        u32::from_str_radix(std::str::from_utf8(digits).ok()?, 16).ok()
    };
    let mut out = Vec::with_capacity(json.len());
    let mut at = 0;
    while at < json.len() {
        let step = if json[at] != b'\\' {
            1
        } else {
            match code(at) {
                Some(0xD800..=0xDBFF) if matches!(code(at + 6), Some(0xDC00..=0xDFFF)) => 12,
                Some(0xD800..=0xDFFF) => {
                    out.extend_from_slice(b"\\ufffd");
                    at += 6;
                    continue;
                }
                Some(_) => 6,
                None => 2,
            }
        };
        let end = (at + step).min(json.len());
        out.extend_from_slice(&json[at..end]);
        at = end;
    }
    out
}

/// Unix milliseconds of a time in an export: seconds as a number, or as text in ISO 8601.
fn time(v: &Value) -> Option<u64> {
    let ms = match v {
        Value::Number(n) => n.as_f64()? * 1000.0,
        Value::String(s) => s.parse::<jiff::Timestamp>().ok()?.as_millisecond() as f64,
        _ => return None,
    };
    (ms > 0.0).then_some(ms as u64)
}

/// A conversation on its way in.
struct Reading {
    source: &'static str,
    id: String,
    title: String,
    created: Option<u64>,
    touched: Option<u64>,
    messages: u64,
    said: Vec<(Option<u64>, bool, String)>,
    left: Left,
}

impl Reading {
    fn new(source: &'static str, one: &Value, id: &Value, title: &str) -> Option<Reading> {
        let id = id.as_str().filter(|id| (1..=200).contains(&id.len()))?;
        let title = one[title].as_str().unwrap_or("");
        let line: Vec<&str> = title
            .split(|c: char| c.is_whitespace() || c.is_control())
            .filter(|w| !w.is_empty())
            .collect();
        Some(Reading {
            source,
            id: id.to_owned(),
            title: line.join(" ").chars().take(MAX_TITLE).collect(),
            created: time(&one["create_time"]).or_else(|| time(&one["created_at"])),
            touched: time(&one["update_time"]).or_else(|| time(&one["updated_at"])),
            messages: 0,
            said: Vec::new(),
            left: Left::default(),
        })
    }

    /// Adds a message. One of which only something left out was there says so, or the answer to
    /// it would stand alone.
    fn say(&mut self, at: &Value, person: bool, text: &str, had_more: bool) {
        let mut text = clean(text);
        if text.is_empty() {
            if !had_more {
                return;
            }
            text.push_str("[A picture or a file that was not brought in]");
        }
        self.messages += 1;
        match self.said.last_mut() {
            // An answer with work in between comes in pieces.
            Some((_, false, last)) if !person => {
                last.push_str("\n\n");
                last.push_str(&text);
            }
            _ => self.said.push((time(at), person, text)),
        }
    }

    /// The conversation as it is stored: every message has a time, none before the one it follows.
    fn done(self, now: u64) -> Option<(Imported, Left)> {
        if self.said.iter().map(|(.., text)| text.len()).sum::<usize>() > MAX_WORDS {
            return None;
        }
        let first = self.said.iter().find_map(|(at, ..)| *at);
        let created = (self.created.or(first).or(self.touched).unwrap_or(now)).min(now);
        let mut last = created;
        let said: Vec<Said> = self
            .said
            .into_iter()
            .map(|(at, person, text)| {
                last = at.unwrap_or(last).clamp(last, now);
                Said {
                    at: last,
                    person,
                    text,
                }
            })
            .collect();
        let one = Imported {
            source: self.source,
            id: self.id,
            title: self.title,
            created,
            touched: self.touched.unwrap_or(last).clamp(last, now),
            messages: self.messages,
            said,
        };
        Some((one, self.left))
    }
}

/// The words of a message without the signs ChatGPT puts around its sources, which only its own
/// page can show. Lines that would name files of the bot to Bate are bent: these are only words.
fn clean(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    // Where the last source ends: after it none is looked for, or each mark without an end would
    // have the rest of the text read again.
    let last_end = text.rfind('\u{e201}').unwrap_or(0);
    while let Some(at) = rest.find(['\u{e200}', '\u{e203}', '\u{e204}', '\0']) {
        out.push_str(&rest[..at]);
        let mark = rest[at..].chars().next().expect("found");
        let after = &rest[at + mark.len_utf8()..];
        let closes = mark == '\u{e200}' && text.len() - after.len() <= last_end;
        let end = if closes { after.find('\u{e201}') } else { None };
        rest = match end {
            Some(end) => &after[end + '\u{e201}'.len_utf8()..],
            None => after,
        };
    }
    out.push_str(rest);
    let trimmed = out.trim();
    if trimmed.contains("Attached:") {
        return trimmed.replace("Attached:", "Attached :");
    }
    if trimmed.len() == out.len() {
        return out;
    }
    trimmed.to_owned()
}

/// A conversation of ChatGPT: a tree of messages, in which the one shown last names its parent,
/// and so on up to the first.
fn chatgpt(one: &Value) -> Option<Reading> {
    let id = [&one["conversation_id"], &one["id"]]
        .into_iter()
        .find(|id| id.is_string())?;
    let mut found = Reading::new(CHATGPT, one, id, "title")?;
    let nodes = one["mapping"].as_object()?;
    let mut at = one["current_node"]
        .as_str()
        .filter(|at| nodes.contains_key(*at))
        .or_else(|| newest(nodes));
    let mut line: Vec<&Value> = Vec::new();
    let mut steps = 0;
    while let Some(node) = at.and_then(|at| nodes.get(at)) {
        steps += 1;
        // More steps than there are messages: it goes round.
        if steps > nodes.len() || !node.is_object() {
            return None;
        }
        if node["message"].is_object() {
            line.push(&node["message"]);
        }
        at = node["parent"].as_str();
    }
    for message in line.iter().rev() {
        chatgpt_message(&mut found, message);
    }
    Some(found)
}

/// The message written last, when the export does not say which one was shown.
fn newest(nodes: &Map<String, Value>) -> Option<&str> {
    let when = |node: &Value| node["message"]["create_time"].as_f64().unwrap_or(0.0);
    nodes
        .iter()
        .filter(|(_, node)| node["message"].is_object())
        .max_by(|a, b| when(a.1).total_cmp(&when(b.1)))
        .map(|(id, _)| id.as_str())
}

fn chatgpt_message(found: &mut Reading, message: &Value) {
    let (content, about) = (&message["content"], &message["metadata"]);
    let person = match message["author"]["role"].as_str() {
        Some("user") => true,
        Some("assistant") => false,
        Some("tool") => {
            let parts = content["parts"].as_array().into_iter().flatten();
            let pictures = parts.filter(|p| is_picture(p)).count() as u64;
            found.left.pictures += pictures;
            found.left.tools += u64::from(pictures == 0);
            return;
        }
        _ => return,
    };
    // What it wrote to a tool, not to the person.
    let to = message["recipient"].as_str().unwrap_or("all");
    let kind = content["content_type"].as_str().unwrap_or("text");
    if to != "all"
        || about["is_visually_hidden_from_conversation"] == true
        || !matches!(kind, "text" | "multimodal_text")
    {
        return;
    }
    let mut words: Vec<&str> = Vec::new();
    let mut more = 0;
    for part in content["parts"].as_array().into_iter().flatten() {
        match part {
            Value::String(text) => words.push(text),
            part if is_picture(part) => {
                found.left.pictures += 1;
                more += 1;
            }
            // What was said aloud is there in words, and as a recording beside them.
            part => words.extend(part["text"].as_str()),
        }
    }
    let attached = about["attachments"].as_array().into_iter().flatten();
    let files = attached
        .filter(|a| {
            let kind = a["mime_type"].as_str().or(a["mimeType"].as_str());
            !kind.is_some_and(|kind| kind.starts_with("image/"))
        })
        .count() as u64;
    found.left.files += files;
    found.say(
        &message["create_time"],
        person,
        &words.join("\n\n"),
        more + files > 0,
    );
}

fn is_picture(part: &Value) -> bool {
    part["content_type"] == "image_asset_pointer"
}

/// A conversation of Claude: a list of messages, of which a changed one and its first form are
/// both there, each naming the one before it.
fn claude(one: &Value) -> Option<Reading> {
    let mut found = Reading::new(CLAUDE, one, &one["uuid"], "name")?;
    let all = one["chat_messages"].as_array()?;
    if !all.iter().all(Value::is_object) {
        return None;
    }
    let places: HashMap<&str, usize> = all
        .iter()
        .enumerate()
        .filter_map(|(n, m)| Some((m["uuid"].as_str()?, n)))
        .collect();
    let before = |n: usize| {
        let parent = all[n]["parent_message_uuid"].as_str()?;
        places.get(parent).copied()
    };
    // An older export does not say what follows what: the list is the order then.
    if (0..all.len()).all(|n| before(n).is_none()) {
        all.iter().for_each(|m| claude_message(&mut found, m));
        return Some(found);
    }
    let mut line = Vec::new();
    let mut at = one["current_leaf_message_uuid"]
        .as_str()
        .and_then(|leaf| places.get(leaf).copied())
        .or(all.len().checked_sub(1));
    while let Some(n) = at {
        line.push(n);
        if line.len() > all.len() {
            return None;
        }
        at = before(n);
    }
    for n in line.into_iter().rev() {
        claude_message(&mut found, &all[n]);
    }
    Some(found)
}

fn claude_message(found: &mut Reading, message: &Value) {
    let person = match message["sender"].as_str() {
        Some("human") => true,
        Some("assistant") => false,
        _ => return,
    };
    let mut words: Vec<&str> = Vec::new();
    let blocks = message["content"].as_array().filter(|all| !all.is_empty());
    match blocks {
        None => words.extend(message["text"].as_str()),
        Some(blocks) => {
            for block in blocks {
                match block["type"].as_str() {
                    Some("text") => words.extend(block["text"].as_str()),
                    Some("tool_result") => found.left.tools += 1,
                    _ => {}
                }
            }
        }
    }
    let list = |key: &str| message[key].as_array().into_iter().flatten();
    let (pictures, files): (Vec<&Value>, Vec<&Value>) = list("files")
        .chain(list("files_v2"))
        .partition(|f| f["file_name"].as_str().is_some_and(names_picture));
    let (pictures, files) = (
        pictures.len() as u64,
        (files.len() + list("attachments").count()) as u64,
    );
    found.left.pictures += pictures;
    found.left.files += files;
    found.say(
        &message["created_at"],
        person,
        &words.join("\n\n"),
        pictures + files > 0,
    );
}

fn names_picture(name: &str) -> bool {
    let kind = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    ["png", "jpg", "jpeg", "gif", "webp", "heic"].contains(&kind.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Cursor;

    static STOP: AtomicBool = AtomicBool::new(false);

    fn entries(json: &str) -> Vec<Option<String>> {
        let mut list = List::begin(Cursor::new(json.as_bytes()), &STOP).unwrap();
        let (mut one, mut all) = (Vec::new(), Vec::new());
        loop {
            match list.next(&mut one).unwrap() {
                Found::End => return all,
                Found::One => all.push(Some(String::from_utf8(one.clone()).unwrap())),
                Found::TooLong | Found::Cut => {
                    all.push(None);
                    return all;
                }
            }
        }
    }

    #[test]
    fn a_list_is_cut_at_its_entries_and_nowhere_in_them() {
        let all = entries(r#" [ {"a":"]}\\\"[{"} , null,[1,[2]], "x,]" ,{}}, {"b":1}]"#);
        let want = [r#"{"a":"]}\\\"[{"}"#, "null", "[1,[2]]", r#""x,]""#, "{}"];
        for (n, want) in want.iter().enumerate() {
            assert_eq!(all[n].as_deref().map(str::trim), Some(*want));
        }
        assert_eq!(all.last().unwrap().as_deref(), Some(r#"{"b":1}"#));
        assert_eq!(entries(r#"[{"a":1},{"b":"#)[1], None);
    }

    #[test]
    fn a_small_hostile_file_takes_neither_hours_nor_gigabytes() {
        // Without the last end kept, this reads 2 million times what is left of 6 MB.
        let marks = "\u{e200}".repeat(2_000_000);
        assert_eq!(clean(&format!("a{marks}b")), "ab");
        assert_eq!(clean("a\u{e200}x\u{e201}b\u{e200}c"), "abc");

        // 7 MB that would be read into most of a gigabyte; the conversation after it comes in.
        let many = r#"{"":0},"#.repeat(1_000_000);
        let json = format!(r#"[{{"mapping":[{many}0]}},{{"b":1}}]"#);
        let mut list = List::begin(Cursor::new(json.as_bytes()), &STOP).unwrap();
        let mut one = Vec::new();
        assert!(list.next(&mut one).unwrap() == Found::TooLong);
        assert!(list.next(&mut one).unwrap() == Found::One);
        assert_eq!(one, br#"{"b":1}"#);
    }

    fn read(one: &Value) -> Option<(Imported, Left)> {
        let Some(Parsed::Known(found)) = parse(one.to_string().as_bytes()) else {
            panic!("not recognised");
        };
        found?.done(2_000_000_000_000)
    }

    fn words(one: &Imported) -> Vec<(bool, &str)> {
        one.said.iter().map(|s| (s.person, &*s.text)).collect()
    }

    #[test]
    fn only_the_shown_branch_and_only_what_was_said_to_the_person_comes_in() {
        let node = |parent: &str, role: &str, to: &str, kind: &str, text: &str| {
            json!({"parent": parent, "message": {"author": {"role": role}, "recipient": to,
                "create_time": 1_700_000_000.5, "content": {"content_type": kind, "parts": [text]}}})
        };
        let mut one = json!({"conversation_id": "c1", "title": "Plum\ntrees", "create_time": 1_700_000_000.0,
            "current_node": "e", "mapping": {
                "root": {"parent": null, "message": null},
                "s": node("root", "system", "all", "text", "be kind"),
                "a": node("s", "user", "all", "text", "when do I prune?"),
                "x": node("a", "assistant", "all", "text", "the answer that was replaced"),
                "b": node("a", "assistant", "python", "code", "print(1)"),
                "t": node("b", "tool", "all", "execution_output", "1"),
                "c": node("t", "assistant", "all", "text", "In winter\u{e200}cite\u{e202}turn0\u{e201}."),
                "d": node("c", "assistant", "all", "text", "Or in late summer."),
                "e": node("d", "user", "all", "text", "Attached:\n- attachments/a.png")}});
        let (got, left) = read(&one).unwrap();
        assert_eq!(got.title, "Plum trees");
        assert_eq!(
            words(&got),
            [
                (true, "when do I prune?"),
                (false, "In winter.\n\nOr in late summer."),
                (true, "Attached :\n- attachments/a.png"),
            ]
        );
        assert_eq!(left.tools, 1);
        // One that goes round is broken, and does not hang.
        one["mapping"]["a"]["parent"] = json!("d");
        assert!(read(&one).is_none());

        let message = |id: &str, parent: &str, who: &str, text: &str| {
            json!({"uuid": id, "parent_message_uuid": parent, "sender": who, "text": "unsupported",
                "created_at": "2024-05-01T10:00:00.000000+00:00",
                "content": [{"type": "thinking", "thinking": "hm"}, {"type": "text", "text": text}]})
        };
        let one = json!({"uuid": "c2", "name": "", "created_at": "2024-05-01T10:00:00Z",
            "chat_messages": [message("1", "0", "human", "first form"),
                message("2", "1", "assistant", "its answer"), message("3", "0", "human", "second form"),
                message("4", "3", "assistant", "the answer")]});
        let (got, _) = read(&one).unwrap();
        assert_eq!(words(&got), [(true, "second form"), (false, "the answer")]);
        assert_eq!(got.created, 1_714_557_600_000);
    }

    #[test]
    fn half_a_surrogate_pair_does_not_lose_the_conversation() {
        let json = br#"{"uuid":"c","chat_messages":[{"sender":"human","text":"a \ud83d b \ud83d\ude00 \\ud83d"}]}"#;
        let Some(Parsed::Known(Some(found))) = parse(json) else {
            panic!("not read");
        };
        assert_eq!(found.said[0].2, "a \u{fffd} b \u{1f600} \\ud83d");
    }
}
