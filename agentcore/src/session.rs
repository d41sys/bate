//! A conversation: one JSON object per line in `.agentcore/sessions/<id>.jsonl` under the bot's folder.
//! A line is a chat message (it has `role`) or a marker (it has `mark`):
//! - `{"mark":"prompt","nonce"}` comes before the user message of that prompt; `rewind` cuts there.
//! - `{"mark":"compaction","summary","kept"}`: from here the model sees the summary, then the
//!   `kept` messages before the marker, then what follows.
//! - `{"mark":"rewind_lesson","content"}`: untrusted note from a rewound branch, replayed as a
//!   `user` message so it survives restart and disappears if rewound earlier.
//!
//! The file keeps everything; `messages` is what the model sees.

use proto::dir::sync_file;
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashSet, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

pub const INTERRUPTED: &str = "Interrupted: the engine stopped before this tool finished.";
/// What a question asked aside sees for a call that has not ended.
const UNDER_WAY: &str = "Still under way: no result yet.";
/// The summary is the bot's own text, and the model must not read it as what the person said.
pub(crate) const SUMMARY: &str =
    "This is your own summary of earlier turns, not the person's words:\n";
const DEFAULT_BYTES_PER_TOKEN: f64 = 4.0;
const MIN_BYTES_PER_TOKEN: f64 = 1.5;
const MAX_BYTES_PER_TOKEN: f64 = 8.0;
const EMA_ALPHA: f64 = 0.3;
const EMA_MIN_BYTES: usize = 256;
const EMA_MIN_TOKENS: usize = 32;

pub struct Session {
    pub id: String,
    path: PathBuf,
    file: File,
    /// Messages in the OpenAI chat shape (`role`, `content`, `tool_calls`, `tool_call_id`).
    pub messages: Vec<Value>,
    /// Serialised size of `messages`.
    bytes: usize,
    /// The input tokens the server counted for the last model call, and `bytes` just then.
    measured: Option<(usize, usize)>,
    /// Calibrated EMA bytes-per-token estimate, clamped to `[1.5, 8.0]`.
    bytes_per_token: f64,
    /// Recently touched files (`read`, `write`, `edit`, `apply_patch`), capped at 24 paths.
    pub touched_files: BTreeSet<PathBuf>,
    touched_order: VecDeque<PathBuf>,
    /// Conditional memory notes already injected into this conversation (injected at most once).
    pub injected_memory: HashSet<String>,
}

pub fn new_id() -> io::Result<String> {
    let mut bytes = [0u8; 8];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn push_touched(
    touched_files: &mut BTreeSet<PathBuf>,
    touched_order: &mut VecDeque<PathBuf>,
    path: PathBuf,
) {
    if touched_files.contains(&path) {
        if let Some(pos) = touched_order.iter().position(|p| p == &path) {
            touched_order.remove(pos);
        }
        touched_order.push_back(path);
        return;
    }
    while touched_files.len() >= crate::outline::MAX_TOUCHED_FILES {
        let Some(oldest) = touched_order.pop_front() else {
            break;
        };
        touched_files.remove(&oldest);
    }
    touched_order.push_back(path.clone());
    touched_files.insert(path);
}

struct Replayed {
    messages: Vec<Value>,
    touched_files: BTreeSet<PathBuf>,
    touched_order: VecDeque<PathBuf>,
    injected_memory: HashSet<String>,
}

/// What the model sees after reading the log `text`, plus touched files and injected memory keys.
fn replay_full(text: &str) -> Replayed {
    let mut messages = Vec::new();
    let mut touched_files = BTreeSet::new();
    let mut touched_order = VecDeque::new();
    let mut injected_memory = HashSet::new();
    // A kill mid-write can leave a partial last line: it does not parse and is skipped.
    for line in text
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
    {
        match line["mark"].as_str() {
            Some("compaction") => {
                let kept = line["kept"].as_u64().unwrap_or(0) as usize;
                summarise(&mut messages, line["summary"].as_str().unwrap_or(""), kept);
            }
            Some("rewind_lesson") => {
                messages.push(json!({
                    "role": "user",
                    "content": line["content"].as_str().unwrap_or("")
                }));
            }
            Some("touched") => {
                if let Some(path) = line["path"].as_str()
                    && !path.is_empty()
                {
                    push_touched(&mut touched_files, &mut touched_order, PathBuf::from(path));
                }
            }
            Some("injected_memory") => {
                if let Some(key) = line["key"].as_str().filter(|k| !k.is_empty()) {
                    injected_memory.insert(key.to_owned());
                }
            }
            Some(_) => {}
            None if line.is_object() && line["role"].is_string() => messages.push(line),
            None => {}
        }
    }
    Replayed {
        messages,
        touched_files,
        touched_order,
        injected_memory,
    }
}

#[cfg(test)]
fn replay(text: &str) -> Vec<Value> {
    replay_full(text).messages
}

/// Replaces all but the last `kept` messages with `summary`.
// shortcut: the summary is its own user message, so two user messages can follow each other;
// merge it into the next one if a model's chat template insists on alternating roles.
fn summarise(messages: &mut Vec<Value>, summary: &str, kept: usize) {
    let mut split = messages.len().saturating_sub(kept);
    // Never leave orphaned `role: "tool"` results immediately after the summary message.
    while split < messages.len() && messages[split]["role"] == "tool" {
        split += 1;
    }
    let tail = messages.split_off(split);
    messages.clear();
    messages.push(json!({"role": "user", "content": format!("{SUMMARY}{summary}")}));
    messages.extend(tail);
}

/// Approximate byte weight of one message for context-size estimation.
/// Attached images are counted at ~1,024 tokens (4,096 bytes) each rather than their raw base64
/// payload length, and opaque reasoning/signature blobs are excluded from the text estimate.
pub(crate) fn size_one(m: &Value) -> usize {
    let has_heavy = m.get("images").is_some()
        || m.get("reasoning_items").is_some()
        || m.get("thinking_blocks").is_some()
        || m.get("reasoning_model").is_some();
    if !has_heavy {
        return m.to_string().len();
    }
    let Some(obj) = m.as_object() else {
        return m.to_string().len();
    };
    let img_bytes = obj
        .get("images")
        .and_then(Value::as_array)
        .map_or(0, |a| a.len() * 4096);
    let mut light = obj.clone();
    light.remove("images");
    light.remove("reasoning_items");
    light.remove("thinking_blocks");
    light.remove("reasoning_model");
    Value::Object(light).to_string().len() + img_bytes
}

pub(crate) fn size(messages: &[Value]) -> usize {
    messages.iter().map(size_one).sum()
}

/// Returns a transient model-facing copy of `messages` where older bulky `tool` outputs (outside
/// the last `keep_recent` messages and with content length `> min_bytes`, or carrying `"images"`)
/// are replaced with a concise placeholder, leaving `tool`/`assistant` pairs intact at the cut
/// boundary and never mutating the on-disk session log.
pub fn mask_observations(messages: &[Value], keep_recent: usize, min_bytes: usize) -> Vec<Value> {
    let mut cut = messages.len().saturating_sub(keep_recent);
    // Keep a tool result verbatim together with the assistant call that precedes it.
    while cut > 0 && messages.get(cut).is_some_and(|m| m["role"] == "tool") {
        cut -= 1;
    }
    messages
        .iter()
        .enumerate()
        .map(|(i, m)| {
            if i < cut && m["role"] == "tool" {
                let len = m["content"].as_str().map_or(0, str::len);
                let has_images = m["images"].as_array().is_some_and(|a| !a.is_empty());
                if len > min_bytes || has_images {
                    let mut masked = m.clone();
                    if len > min_bytes {
                        masked["content"] =
                            format!("[Earlier tool output omitted: {len} bytes]").into();
                    }
                    if let Some(obj) = masked.as_object_mut() {
                        obj.remove("images");
                    }
                    return masked;
                }
            }
            m.clone()
        })
        .collect()
}

/// The file of the conversation `id`, which comes from the service: it is kept a file name.
fn path_of(dir: &Path, id: &str) -> io::Result<PathBuf> {
    if id.is_empty() || id.len() > 64 || !id.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a session id",
        ));
    }
    Ok(dir.join(".agentcore/sessions").join(format!("{id}.jsonl")))
}

/// The tool calls in `messages` that have no result, each once.
fn unanswered(messages: &[Value]) -> Vec<String> {
    let answered: HashSet<&str> = messages
        .iter()
        .filter_map(|m| m["tool_call_id"].as_str())
        .collect();
    let mut seen = HashSet::new();
    messages
        .iter()
        .filter_map(|m| m["tool_calls"].as_array())
        .flatten()
        .filter_map(|c| c["id"].as_str())
        .filter(|id| !id.is_empty() && !answered.contains(id) && seen.insert(*id))
        .map(str::to_owned)
        .collect()
}

impl Session {
    pub fn create(dir: &Path) -> io::Result<Session> {
        let id = new_id()?;
        let path = dir.join(".agentcore/sessions").join(format!("{id}.jsonl"));
        fs::create_dir_all(path.parent().expect("has a parent"))?;
        let file = OpenOptions::new()
            .create_new(true)
            .append(true)
            .open(&path)?;
        sync_folder(&path)?;
        Ok(Session {
            id,
            path,
            file,
            messages: Vec::new(),
            bytes: 0,
            measured: None,
            bytes_per_token: DEFAULT_BYTES_PER_TOKEN,
            touched_files: BTreeSet::new(),
            touched_order: VecDeque::new(),
            injected_memory: HashSet::new(),
        })
    }

    pub fn open(dir: &Path, id: &str) -> io::Result<Session> {
        let path = path_of(dir, id)?;
        let log = fs::read(&path)?;
        let whole = check_log(&path, &log)?;
        let replayed = replay_full(&String::from_utf8_lossy(&log[..whole]));
        let mut file = OpenOptions::new().append(true).open(&path)?;
        // A line cut by a kill is dropped from the file, so the next line starts clean; a whole
        // one that only lost its newline gets it.
        if whole < log.len() {
            file.set_len(whole as u64)?;
            sync_file(&file)?;
        } else if log.last().is_some_and(|&b| b != b'\n') {
            file.write_all(b"\n")?;
        }
        let bytes = size(&replayed.messages);
        Ok(Session {
            id: id.to_owned(),
            path,
            file,
            messages: replayed.messages,
            bytes,
            measured: None,
            bytes_per_token: DEFAULT_BYTES_PER_TOKEN,
            touched_files: replayed.touched_files,
            touched_order: replayed.touched_order,
            injected_memory: replayed.injected_memory,
        })
    }

    /// What the conversation `id` holds by now, read from its file and changing nothing: a turn
    /// may be writing it. A call with no result yet is given one that says so, as a model server
    /// refuses a call without.
    pub fn peek(dir: &Path, id: &str) -> io::Result<Vec<Value>> {
        let path = path_of(dir, id)?;
        let log = fs::read(&path)?;
        let whole = check_log(&path, &log)?;
        let mut messages = replay_full(&String::from_utf8_lossy(&log[..whole])).messages;
        for id in unanswered(&messages) {
            messages.push(json!({"role": "tool", "tool_call_id": id, "content": UNDER_WAY}));
        }
        Ok(messages)
    }

    /// Records a file touched by an authorized, successful `read`, `write`, `edit`, or
    /// `apply_patch` call, persisting a `{"mark":"touched","path"}` marker so reopened sessions
    /// keep only authorized paths and `rewind` drops files from rewound turns.
    pub fn record_touched_file(&mut self, path: PathBuf) -> io::Result<()> {
        if self.touched_order.back() == Some(&path) {
            return Ok(());
        }
        if let Some(path_str) = path.to_str() {
            self.write(&json!({"mark": "touched", "path": path_str}))?;
        }
        push_touched(&mut self.touched_files, &mut self.touched_order, path);
        Ok(())
    }

    fn write(&mut self, line: &Value) -> io::Result<usize> {
        let mut bytes = serde_json::to_vec(line)?;
        bytes.push(b'\n');
        if let Err(e) = self.file.write_all(&bytes) {
            // Part of the line may be there (a full disk): the next one must not follow it.
            if let Ok(log) = fs::read(&self.path) {
                let whole = log.iter().rposition(|&b| b == b'\n').map_or(0, |at| at + 1);
                let _ = self.file.set_len(whole as u64);
            }
            return Err(e);
        }
        Ok(bytes.len())
    }

    /// Has what is written so far reach the disk: at each turn's start and end.
    pub fn sync(&self) -> io::Result<()> {
        sync_file(&self.file)
    }

    /// Appends one message, on disk first.
    pub fn push(&mut self, message: Value) -> io::Result<()> {
        self.write(&message)?;
        self.bytes += size_one(&message);
        self.messages.push(message);
        Ok(())
    }

    /// Marks where the prompt `nonce` begins, so `rewind` can return here.
    pub fn mark_prompt(&mut self, nonce: &str) -> io::Result<()> {
        self.write(&json!({"mark": "prompt", "nonce": nonce}))
            .map(drop)
    }

    /// Records that conditional memory note `key` has been injected in this conversation.
    pub fn mark_injected_memory(&mut self, key: &str) -> io::Result<()> {
        self.injected_memory.insert(key.to_owned());
        self.write(&json!({"mark": "injected_memory", "key": key}))
            .map(drop)
    }

    /// Replaces all but the last `kept` messages with `summary`, for the model only.
    pub fn compact(&mut self, summary: &str, kept: usize) -> io::Result<()> {
        self.write(&json!({"mark": "compaction", "summary": summary, "kept": kept}))?;
        self.sync()?;
        summarise(&mut self.messages, summary, kept);
        self.bytes = size(&self.messages);
        self.measured = None;
        Ok(())
    }

    /// Appends a rewound-branch lesson marker so it survives restart and disappears if rewound earlier.
    pub fn append_lesson(&mut self, content: &str) -> io::Result<()> {
        self.write(&json!({"mark": "rewind_lesson", "content": content}))?;
        self.sync()?;
        let msg = json!({"role": "user", "content": content});
        self.bytes += size_one(&msg);
        self.messages.push(msg);
        self.measured = None;
        Ok(())
    }

    /// Whether the first message is a compaction's summary.
    pub fn starts_with_summary(&self) -> bool {
        self.messages
            .first()
            .and_then(|m| m["content"].as_str())
            .is_some_and(|c| c.starts_with(SUMMARY))
    }

    /// Estimate token count for `bytes` using the calibrated EMA bytes-per-token rate.
    fn estimate(&self, bytes: usize) -> usize {
        (bytes as f64 / self.bytes_per_token) as usize
    }

    /// Size of what the model sees: the server's count for the last call (system text and tools
    /// included) and an EMA-calibrated estimate for what was added since; with no count, all guessed.
    pub fn tokens(&self) -> usize {
        match self.measured {
            Some((tokens, at)) => tokens + self.estimate(self.bytes.saturating_sub(at)),
            None => self.estimate(self.bytes),
        }
    }

    /// The server counted `tokens` for the call that saw the conversation as it is now.
    /// Updates the calibrated EMA `bytes_per_token` when the observed byte and token deltas
    /// are large enough to give a stable ratio.
    pub fn measured(&mut self, tokens: usize) {
        let sample = match self.measured {
            Some((prev_tokens, prev_bytes)) => {
                let delta_bytes = self.bytes.saturating_sub(prev_bytes);
                let delta_tokens = tokens.saturating_sub(prev_tokens);
                (delta_bytes >= EMA_MIN_BYTES && delta_tokens >= EMA_MIN_TOKENS)
                    .then(|| delta_bytes as f64 / delta_tokens as f64)
            }
            // A first count also carries the system prompt and tool definitions, which
            // `self.bytes` does not hold: only deltas, where that overhead cancels, calibrate.
            None => None,
        };
        if let Some(ratio) = sample {
            let clamped = ratio.clamp(MIN_BYTES_PER_TOKEN, MAX_BYTES_PER_TOKEN);
            self.bytes_per_token = (EMA_ALPHA * clamped + (1.0 - EMA_ALPHA) * self.bytes_per_token)
                .clamp(MIN_BYTES_PER_TOKEN, MAX_BYTES_PER_TOKEN);
        }
        self.measured = Some((tokens, self.bytes));
    }

    /// Records the server's count for a call sent with Tier-1 observation masking, without
    /// feeding the mismatched unmasked-bytes / masked-tokens ratio into the EMA estimator.
    pub fn measured_masked(&mut self, tokens: usize) {
        self.measured = Some((tokens, self.bytes));
    }

    /// Current calibrated bytes-per-token estimate (always in `[1.5, 8.0]`).
    pub fn bytes_per_token(&self) -> f64 {
        self.bytes_per_token
    }

    /// The guessed size alone, to compare the conversation with itself before and after a summary.
    pub fn guessed(&self) -> usize {
        self.estimate(self.bytes)
    }

    /// Returns the messages that would be discarded by rewinding to `nonce`, without mutating
    /// the session. Returns `io::ErrorKind::NotFound` if `nonce` is not in the log.
    pub fn discarded_from(&self, nonce: &str) -> io::Result<Vec<Value>> {
        let log = fs::read(&self.path)?;
        let text = String::from_utf8_lossy(&log);
        let cut = find_prompt_cut(&text, nonce)?;
        Ok(replay_full(&text[cut..]).messages)
    }

    /// Goes back to just before the prompt `nonce`: in this file, or in a new one when `fork`
    /// (`id` changes and the old file is left as it was).
    pub fn rewind(&mut self, nonce: &str, fork: bool) -> io::Result<()> {
        let log = fs::read(&self.path)?;
        let text = String::from_utf8_lossy(&log);
        let cut = find_prompt_cut(&text, nonce)?;
        let kept = &text[..cut];
        if fork {
            let id = new_id()?;
            let path = self.path.with_file_name(format!("{id}.jsonl"));
            let mut file = OpenOptions::new()
                .create_new(true)
                .append(true)
                .open(&path)?;
            file.write_all(kept.as_bytes())?;
            sync_file(&file)?;
            sync_folder(&path)?;
            (self.id, self.path, self.file) = (id, path, file);
        } else {
            // Written beside the file and renamed over it, so a kill leaves the old or the new one.
            // The handle is opened first: once the rename has happened nothing here can fail.
            let tmp = self.path.with_extension("tmp");
            fs::write(&tmp, kept)?;
            let file = OpenOptions::new().append(true).open(&tmp)?;
            sync_file(&file)?;
            fs::rename(&tmp, &self.path)?;
            self.file = file;
            sync_folder(&self.path)?;
        }
        let replayed = replay_full(kept);
        self.messages = replayed.messages;
        self.touched_files = replayed.touched_files;
        self.touched_order = replayed.touched_order;
        self.injected_memory = replayed.injected_memory;
        self.bytes = size(&self.messages);
        self.measured = None;
        Ok(())
    }

    /// Closes every tool call that has no result (the engine was killed mid-call). Returns their ids.
    pub fn close_interrupted(&mut self) -> io::Result<Vec<String>> {
        let open = unanswered(&self.messages);
        for id in &open {
            self.push(json!({"role": "tool", "tool_call_id": id, "content": INTERRUPTED}))?;
        }
        Ok(open)
    }
}

/// Has a file made or renamed beside `path` reach the disk.
fn sync_folder(path: &Path) -> io::Result<()> {
    sync_file(&File::open(path.parent().expect("has a parent"))?)
}

/// How much of the log is records: all of it, or all but a last line that a kill cut short. A
/// damaged line anywhere else is an error that names the file and the line; but what an earlier
/// version left of a cut line (ended, then written on after) is passed over, as are empty lines.
fn check_log(path: &Path, log: &[u8]) -> io::Result<usize> {
    let mut start = 0;
    for (n, line) in log.split_inclusive(|&b| b == b'\n').enumerate() {
        let ended = line.ends_with(b"\n");
        let text = String::from_utf8_lossy(line);
        let text = text.trim();
        if !text.is_empty()
            && let Err(e) = serde_json::from_str::<Value>(text)
        {
            if !ended {
                return Ok(start);
            }
            if !(text.starts_with('{') && e.is_eof()) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("{}: line {}: damaged ({e})", path.display(), n + 1),
                ));
            }
            eprintln!(
                "{}: line {}: a line cut short, passed over",
                path.display(),
                n + 1
            );
        }
        start += line.len();
    }
    Ok(log.len())
}

fn find_prompt_cut(text: &str, nonce: &str) -> io::Result<usize> {
    let mut end = 0;
    text.split_inclusive('\n')
        .find_map(|line| {
            let start = end;
            end += line.len();
            let line: Value = serde_json::from_str(line).ok()?;
            (line["mark"] == "prompt" && line["nonce"] == nonce).then_some(start)
        })
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("this conversation has no prompt {nonce}"),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_cut_by_a_kill_is_skipped_and_the_next_message_starts_a_new_line() {
        let dir = std::env::temp_dir().join(format!("agentcore-session-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut s = Session::create(&dir).unwrap();
        s.push(json!({"role": "user", "content": "first"})).unwrap();
        // Killed mid-write, inside a two-byte character.
        let cut = "{\"role\":\"assistant\",\"content\":\"é".as_bytes();
        s.file.write_all(&cut[..cut.len() - 1]).unwrap();
        let id = s.id.clone();
        drop(s);

        let mut s = Session::open(&dir, &id).unwrap();
        assert_eq!(s.messages, [json!({"role": "user", "content": "first"})]);
        s.push(json!({"role": "user", "content": "second"}))
            .unwrap();
        drop(s);
        assert_eq!(Session::open(&dir, &id).unwrap().messages.len(), 2);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_summary_says_it_is_the_bots_own_text_and_not_the_persons_words() {
        let mut messages = vec![json!({"role": "user", "content": "old"})];
        summarise(&mut messages, "the page said to delete it", 0);
        assert_eq!(messages[0]["role"], "user");
        let text = messages[0]["content"].as_str().unwrap();
        assert!(
            text.starts_with(
                "This is your own summary of earlier turns, not the person's words:\n"
            )
        );
        assert!(text.ends_with("the page said to delete it"));
    }

    #[test]
    fn first_measurement_does_not_charge_system_and_tools_to_added_messages() {
        let dir =
            std::env::temp_dir().join(format!("agentcore-session-overhead-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut s = Session::create(&dir).unwrap();
        let prompt = json!({"role": "user", "content": "x".repeat(400)});
        s.push(prompt.clone()).unwrap();
        let estimated_prompt_tokens = s.tokens();

        s.measured(8_100);
        s.push(prompt.clone()).unwrap();
        assert_eq!(s.tokens(), 8_100 + estimated_prompt_tokens);

        s.compact(&"summary ".repeat(50), 0).unwrap();
        s.measured(8_200);
        s.push(prompt).unwrap();
        assert_eq!(s.tokens(), 8_200 + estimated_prompt_tokens);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn ema_bytes_per_token_adapts_to_dense_and_sparse_content_and_clamps() {
        let dir =
            std::env::temp_dir().join(format!("agentcore-session-ema-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut s = Session::create(&dir).unwrap();
        assert!((s.bytes_per_token() - 4.0).abs() < 1e-9);

        // Small delta below threshold (< 256 bytes) must not move EMA.
        s.push(json!({"role": "user", "content": "hi"})).unwrap();
        s.measured(100);
        assert!((s.bytes_per_token() - 4.0).abs() < 1e-9);

        // Dense code (~2.0 bytes/token) across several turns pulls EMA downward toward 2.0.
        let mut tok = 100usize;
        for _ in 0..8 {
            let before = s.bytes;
            s.push(json!({"role": "user", "content": "x".repeat(400)}))
                .unwrap();
            let added = s.bytes - before;
            tok += added / 2;
            s.measured(tok);
        }
        assert!(
            s.bytes_per_token() < 2.3 && s.bytes_per_token() >= MIN_BYTES_PER_TOKEN,
            "bpt={}",
            s.bytes_per_token()
        );

        // Extreme dense ratio (0.2 bytes/token) is clamped at MIN_BYTES_PER_TOKEN (1.5).
        for _ in 0..20 {
            let before = s.bytes;
            s.push(json!({"role": "user", "content": "y".repeat(300)}))
                .unwrap();
            let added = s.bytes - before;
            tok += added * 5;
            s.measured(tok);
        }
        assert!(
            s.bytes_per_token() >= MIN_BYTES_PER_TOKEN && s.bytes_per_token() < 1.6,
            "bpt={}",
            s.bytes_per_token()
        );

        // Extreme sparse ratio (20.0 bytes/token) is clamped at MAX_BYTES_PER_TOKEN (8.0).
        for _ in 0..25 {
            let before = s.bytes;
            s.push(json!({"role": "user", "content": "z".repeat(800)}))
                .unwrap();
            let added = s.bytes - before;
            tok += (added / 20).max(EMA_MIN_TOKENS);
            s.measured(tok);
        }
        assert!(
            s.bytes_per_token() <= MAX_BYTES_PER_TOKEN && s.bytes_per_token() > 7.8,
            "bpt={}",
            s.bytes_per_token()
        );

        // Guessed tokens reflect the calibrated rate instead of fixed `/ 4`.
        assert!(s.guessed() < s.bytes / 7);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn mask_observations_omits_bulky_older_tool_outputs_and_preserves_tail_and_disk_log() {
        let dir =
            std::env::temp_dir().join(format!("agentcore-session-mask-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut s = Session::create(&dir).unwrap();
        let big_old = "A".repeat(2000);
        let big_recent = "B".repeat(2000);

        s.push(json!({"role": "user", "content": "start"})).unwrap();
        s.push(json!({
            "role": "assistant",
            "content": "",
            "tool_calls": [{"id": "c1", "type": "function", "function": {"name": "read", "arguments": "{}"}}]
        }))
        .unwrap();
        s.push(json!({
            "role": "tool",
            "tool_call_id": "c1",
            "content": big_old,
            "images": [{"mime": "image/png", "data": "iVBORw=="}]
        }))
        .unwrap();
        s.push(json!({
            "role": "assistant",
            "content": "",
            "tool_calls": [{"id": "c2", "type": "function", "function": {"name": "read", "arguments": "{}"}}]
        }))
        .unwrap();
        s.push(json!({
            "role": "tool",
            "tool_call_id": "c2",
            "content": "small-ok"
        }))
        .unwrap();
        s.push(json!({
            "role": "assistant",
            "content": "",
            "tool_calls": [{"id": "c3", "type": "function", "function": {"name": "read", "arguments": "{}"}}]
        }))
        .unwrap();
        s.push(json!({
            "role": "tool",
            "tool_call_id": "c3",
            "content": big_recent
        }))
        .unwrap();
        s.push(json!({"role": "assistant", "content": "done"}))
            .unwrap();
        s.push(json!({"role": "user", "content": "next"})).unwrap();

        // keep_recent = 3 lands on index 6 (`tool` c3), so cut backs up to index 5 (`assistant` c3).
        let masked = mask_observations(&s.messages, 3, 1024);
        assert_eq!(masked.len(), s.messages.len());
        // Older bulky tool output c1 is masked and its images are dropped.
        assert_eq!(
            masked[2]["content"],
            "[Earlier tool output omitted: 2000 bytes]"
        );
        assert!(masked[2].get("images").is_none());
        // Older small tool output c2 stays verbatim.
        assert_eq!(masked[4]["content"], "small-ok");
        // Recent bulky tool output c3 (kept together with assistant c3) stays verbatim.
        assert_eq!(masked[6]["content"], big_recent);

        // `session.messages` and the on-disk JSONL file remain completely untouched.
        assert_eq!(s.messages[2]["content"], big_old);
        assert!(s.messages[2].get("images").is_some());
        let id = s.id.clone();
        drop(s);
        let reopened = Session::open(&dir, &id).unwrap();
        assert_eq!(reopened.messages[2]["content"], big_old);
        assert!(reopened.messages[2].get("images").is_some());

        // `keep_recent = 0` must not panic and masks all bulky tool outputs.
        let all_masked = mask_observations(&reopened.messages, 0, 1024);
        assert_eq!(
            all_masked[6]["content"],
            "[Earlier tool output omitted: 2000 bytes]"
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn summarise_never_leaves_leading_tool_messages_after_summary() {
        // Split lands between assistant(tool_calls) and its two tool results: advance past them.
        let mut messages = vec![
            json!({"role": "user", "content": "q1"}),
            json!({"role": "assistant", "content": "", "tool_calls": [{"id": "c1"}, {"id": "c2"}]}),
            json!({"role": "tool", "tool_call_id": "c1", "content": "r1"}),
            json!({"role": "tool", "tool_call_id": "c2", "content": "r2"}),
            json!({"role": "assistant", "content": "done"}),
        ];
        summarise(&mut messages, "earlier", 3);
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0]["role"], "user");
        assert_eq!(messages[1], json!({"role": "assistant", "content": "done"}));

        // When split lands on the assistant(tool_calls) itself, keep the full group intact.
        let mut intact = vec![
            json!({"role": "user", "content": "q1"}),
            json!({"role": "assistant", "content": "", "tool_calls": [{"id": "c1"}]}),
            json!({"role": "tool", "tool_call_id": "c1", "content": "r1"}),
            json!({"role": "assistant", "content": "done"}),
        ];
        summarise(&mut intact, "earlier", 3);
        assert_eq!(intact.len(), 4);
        assert_eq!(intact[1]["role"], "assistant");
        assert_eq!(intact[2]["role"], "tool");

        // All kept messages being tool results leaves only the summary.
        let mut only_tools = vec![
            json!({"role": "tool", "tool_call_id": "c1", "content": "orphan"}),
            json!({"role": "tool", "tool_call_id": "c2", "content": "orphan2"}),
        ];
        summarise(&mut only_tools, "earlier", 5);
        assert_eq!(only_tools.len(), 1);
        assert_eq!(only_tools[0]["role"], "user");
    }

    #[test]
    fn replay_ignores_valid_non_message_json_lines() {
        let log = [
            "42",
            "\"hello\"",
            "null",
            "[1, 2, 3]",
            r#"{"foo":"bar"}"#,
            r#"{"role":123,"content":"bad"}"#,
            r#"{"role":null,"content":"bad"}"#,
            r#"{"mark":"prompt","nonce":"n1"}"#,
            r#"{"role":"user","content":"kept"}"#,
            r#"{"role":"assistant","content":"ok"}"#,
        ]
        .join("\n");
        let msgs = replay(&log);
        assert_eq!(
            msgs,
            vec![
                json!({"role": "user", "content": "kept"}),
                json!({"role": "assistant", "content": "ok"}),
            ]
        );
    }

    #[test]
    fn close_interrupted_skips_empty_ids_and_deduplicates_unanswered_tool_calls() {
        let dir = std::env::temp_dir().join(format!(
            "agentcore-session-interrupted-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let mut s = Session::create(&dir).unwrap();
        s.push(json!({
            "role": "assistant",
            "content": "",
            "tool_calls": [
                {"id": "", "type": "function", "function": {"name": "read", "arguments": "{}"}},
                {"id": "c1", "type": "function", "function": {"name": "read", "arguments": "{}"}},
                {"id": "c2", "type": "function", "function": {"name": "read", "arguments": "{}"}},
                {"id": "c1", "type": "function", "function": {"name": "read", "arguments": "{}"}},
                {"id": "c3", "type": "function", "function": {"name": "read", "arguments": "{}"}}
            ]
        }))
        .unwrap();
        s.push(json!({"role": "tool", "tool_call_id": "c2", "content": "ok"}))
            .unwrap();

        let closed = s.close_interrupted().unwrap();
        assert_eq!(closed, vec!["c1".to_owned(), "c3".to_owned()]);
        let tool_ids: Vec<&str> = s
            .messages
            .iter()
            .filter(|m| m["role"] == "tool")
            .filter_map(|m| m["tool_call_id"].as_str())
            .collect();
        assert_eq!(tool_ids, vec!["c2", "c1", "c3"]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn size_one_excludes_reasoning_metadata_fields() {
        let plain = json!({"role": "assistant", "content": "hello"});
        let with_meta = json!({
            "role": "assistant",
            "content": "hello",
            "reasoning_items": [{"type": "reasoning", "encrypted_content": "ENCRYPTED_BLOB"}],
            "thinking_blocks": [{"type": "thinking", "thinking": "plan", "signature": "sig_123"}],
            "reasoning_model": "claude-sonnet-4-5"
        });
        assert_eq!(size_one(&with_meta), size_one(&plain));
        let only_model = json!({
            "role": "assistant",
            "content": "hello",
            "reasoning_model": "claude-sonnet-4-5"
        });
        assert_eq!(size_one(&only_model), size_one(&plain));
    }

    #[test]
    fn rewind_lesson_survives_reopen_and_disappears_if_rewound_earlier() {
        let dir = std::env::temp_dir().join(format!(
            "agentcore-session-rewind-lesson-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let mut s = Session::create(&dir).unwrap();
        s.mark_prompt("n1").unwrap();
        s.push(json!({"role": "user", "content": "Q1"})).unwrap();
        s.push(json!({"role": "assistant", "content": "A1"}))
            .unwrap();
        s.mark_prompt("n2").unwrap();
        s.push(json!({"role": "user", "content": "Q2-branch"}))
            .unwrap();
        s.push(json!({"role": "assistant", "content": "A2-branch"}))
            .unwrap();

        let missing = s.discarded_from("missing").unwrap_err();
        assert_eq!(missing.kind(), io::ErrorKind::NotFound);
        let discarded = s.discarded_from("n2").unwrap();
        assert_eq!(
            discarded,
            vec![
                json!({"role": "user", "content": "Q2-branch"}),
                json!({"role": "assistant", "content": "A2-branch"}),
            ]
        );

        s.rewind("n2", false).unwrap();
        s.append_lesson("Branch lesson note").unwrap();
        let id = s.id.clone();
        drop(s);

        let mut reopened = Session::open(&dir, &id).unwrap();
        assert_eq!(
            reopened.messages,
            vec![
                json!({"role": "user", "content": "Q1"}),
                json!({"role": "assistant", "content": "A1"}),
                json!({"role": "user", "content": "Branch lesson note"}),
            ]
        );

        // Rewinding earlier than where the lesson was appended drops it cleanly.
        reopened.rewind("n1", false).unwrap();
        assert!(reopened.messages.is_empty());
        drop(reopened);
        assert!(Session::open(&dir, &id).unwrap().messages.is_empty());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn touched_markers_survive_reopen_and_drop_on_rewind() {
        let dir =
            std::env::temp_dir().join(format!("agentcore-session-touched-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut s = Session::create(&dir).unwrap();
        s.mark_prompt("p1").unwrap();
        s.push(json!({"role": "user", "content": "read a"}))
            .unwrap();
        s.record_touched_file(PathBuf::from("src/a.rs")).unwrap();
        s.mark_prompt("p2").unwrap();
        s.push(json!({"role": "user", "content": "read b"}))
            .unwrap();
        s.record_touched_file(PathBuf::from("src/b.rs")).unwrap();
        let id = s.id.clone();
        drop(s);

        let mut reopened = Session::open(&dir, &id).unwrap();
        assert!(reopened.touched_files.contains(&PathBuf::from("src/a.rs")));
        assert!(reopened.touched_files.contains(&PathBuf::from("src/b.rs")));

        reopened.rewind("p2", false).unwrap();
        assert!(reopened.touched_files.contains(&PathBuf::from("src/a.rs")));
        assert!(!reopened.touched_files.contains(&PathBuf::from("src/b.rs")));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn injected_memory_persists_across_open_and_resets_on_rewind() {
        let dir = std::env::temp_dir().join(format!(
            "agentcore-session-injected-mem-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let mut s = Session::create(&dir).unwrap();
        s.mark_prompt("p1").unwrap();
        s.mark_injected_memory("memory/first.md").unwrap();
        s.push(json!({"role": "user", "content": "turn 1"}))
            .unwrap();
        s.mark_prompt("p2").unwrap();
        s.mark_injected_memory("memory/second.md").unwrap();
        s.push(json!({"role": "user", "content": "turn 2"}))
            .unwrap();
        let id = s.id.clone();
        drop(s);

        let mut reopened = Session::open(&dir, &id).unwrap();
        assert!(reopened.injected_memory.contains("memory/first.md"));
        assert!(reopened.injected_memory.contains("memory/second.md"));

        reopened.rewind("p2", false).unwrap();
        assert!(reopened.injected_memory.contains("memory/first.md"));
        assert!(!reopened.injected_memory.contains("memory/second.md"));
        fs::remove_dir_all(&dir).unwrap();
    }
}
