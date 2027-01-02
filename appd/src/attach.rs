//! Files the user attaches to a message, put in `attachments/` in the bot's folder, and a
//! chat written out as Markdown.

use crate::{memory, paths};
use proto::dir::Dir;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs::File;
use std::io::{self, Write};
use std::os::unix::fs::MetadataExt;
use std::path::Path;

/// Most bytes of one attached file.
pub const MAX_BYTES: usize = 25 * 1024 * 1024;

/// Most bytes of the attached file `name`: a recording may be larger, but not from another device,
/// whose parts wait in this Mac's memory.
pub fn most(name: &str, device: bool) -> usize {
    if !device && proto::recording::named(name) {
        proto::recording::MAX_BYTES as usize
    } else {
        MAX_BYTES
    }
}

/// Most files one window may be sending at a time.
pub const MAX_UPLOADS: usize = 4;
const DIR: &str = "attachments";

/// A file on its way in, part by part.
pub struct Upload {
    pub bot: String,
    pub name: String,
    pub bytes: Vec<u8>,
}

/// A name the file may have in the folder: one part, not hidden.
pub fn check_name(name: &str) -> Result<(), String> {
    if name.is_empty()
        || name.len() > 100
        || name.starts_with('.')
        || name.contains(['/', '\0'])
        || name.chars().any(char::is_control)
    {
        return Err("`name` must be a file name of 1 to 100 bytes, not starting with a dot".into());
    }
    Ok(())
}

/// Writes the file under `name`, or `1-name`, `2-name`… when taken, and gives its path in the
/// bot's folder (`full`: the full path). A link the bot left in the way is never followed.
pub fn save(bot: &str, name: &str, bytes: &[u8], full: bool) -> io::Result<String> {
    let dir = memory::made(bot, DIR)?;
    let file = under_free_name(name, |file| {
        let written = dir.create(file)?.write_all(bytes);
        if written.is_err() {
            // A part of the file must not keep the name.
            let _ = dir.remove(file);
        }
        written
    })?;
    let relative = format!("{DIR}/{file}");
    Ok(if full {
        paths::bot_dir(bot)
            .join(relative)
            .to_string_lossy()
            .into_owned()
    } else {
        relative
    })
}

/// The first of `name`, `1-name`, `2-name`… under which `make` can make its file: it fails with
/// `AlreadyExists` for one that is taken.
fn under_free_name(name: &str, mut make: impl FnMut(&str) -> io::Result<()>) -> io::Result<String> {
    for n in 0..1000 {
        let file = if n == 0 {
            name.to_owned()
        } else {
            format!("{n}-{name}")
        };
        match make(&file) {
            Ok(()) => return Ok(file),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other(format!("too many files named {name}")))
}

/// An attached file as it was when its message was set to go later. The copy's name is its place
/// in the list.
#[derive(Debug, Serialize, Deserialize)]
pub struct KeptFile {
    name: String,
    bytes: u64,
    /// When it was last changed, in seconds and nanoseconds: the bot can change it meanwhile.
    modified: (i64, i64),
}

impl KeptFile {
    fn of(name: &str, file: &File) -> io::Result<KeptFile> {
        let meta = file.metadata()?;
        Ok(KeptFile {
            name: name.to_owned(),
            bytes: meta.len(),
            modified: (meta.mtime(), meta.mtime_nsec()),
        })
    }

    fn same(&self, other: &KeptFile) -> bool {
        (self.bytes, self.modified) == (other.bytes, other.modified)
    }
}

/// What precedes the list of files under a message, and the list.
fn list_of(text: &str) -> Option<(&str, &str)> {
    let at = text.rfind("Attached:\n")? + "Attached:\n".len();
    let (before, list) = text.split_at(at);
    let words = &before[..before.len() - "Attached:\n".len()];
    (words.is_empty() || words.ends_with("\n\n")).then_some((before, list))
}

/// The name of the file in the bot's `attachments/` that a line of the list says.
fn attached_name<'l>(bot: &str, line: &'l str) -> Option<&'l str> {
    let (dir, name) = line.strip_prefix("- ")?.rsplit_once('/')?;
    (dir == DIR || Path::new(dir) == paths::bot_dir(bot).join(DIR)).then_some(name)
}

/// Copies the attached files that `text` lists into the folder `into`, made for them, where the
/// bot cannot change them. Without any, no folder is made.
pub fn keep(bot: &str, text: &str, into: &Path) -> io::Result<Vec<KeptFile>> {
    let Some((_, list)) = list_of(text) else {
        return Ok(Vec::new());
    };
    let Some(dir) = memory::folder(bot, DIR)? else {
        return Ok(Vec::new());
    };
    let mut kept = Vec::new();
    for name in list.lines().filter_map(|line| attached_name(bot, line)) {
        let Some(file) = dir.regular(name)? else {
            continue;
        };
        if kept.is_empty() {
            std::fs::create_dir_all(into)?;
        }
        Dir::open(into)?.copy_in(&file, &kept.len().to_string())?;
        kept.push(KeptFile::of(name, &file)?);
    }
    Ok(kept)
}

/// Has the attached files of `text` be in the bot's folder as they were when they were kept in
/// `from`, and gives the text that lists them: one that was changed meanwhile stays, and the kept
/// one goes beside it under another name.
pub fn put_back(bot: &str, text: &str, kept: &[KeptFile], from: &Path) -> io::Result<String> {
    let Some((before, list)) = list_of(text).filter(|_| !kept.is_empty()) else {
        return Ok(text.to_owned());
    };
    let dir = memory::made(bot, DIR)?;
    let mut renamed = Vec::new();
    for (n, file) in kept.iter().enumerate() {
        if let Some(now) = dir.regular(&file.name)?
            && KeptFile::of(&file.name, &now)?.same(file)
        {
            continue;
        }
        let Some(copy) = Dir::open(from)?.regular(&n.to_string())? else {
            crate::sys::log!("bot {bot}: the kept copy of an attached file is gone");
            continue;
        };
        let name = under_free_name(&file.name, |name| dir.copy_in(&copy, name))?;
        if name != file.name {
            renamed.push((file.name.as_str(), name));
        }
    }
    let list: Vec<String> = (list.lines())
        .map(|line| {
            let was = attached_name(bot, line);
            match renamed.iter().find(|(old, _)| Some(*old) == was) {
                Some((old, new)) => format!("{}{new}", &line[..line.len() - old.len()]),
                None => line.to_owned(),
            }
        })
        .collect();
    Ok(format!("{before}{}", list.join("\n")))
}

/// A file in the bot's folder that is a copy of a meeting Bate recorded.
pub struct Recording {
    pub name: String,
    pub bytes: u64,
    /// When the copy was made: no message from before then has it.
    pub copied_ms: u64,
}

/// The meetings Bate recorded that are in the bot's folder.
pub fn recordings(bot: &str) -> io::Result<Vec<Recording>> {
    let Some(dir) = memory::folder(bot, DIR)? else {
        return Ok(Vec::new());
    };
    let mut found = Vec::new();
    for name in dir.names()? {
        if proto::recording::is_meeting(&name)
            && let Some(file) = dir.regular(&name)?
        {
            let meta = file.metadata()?;
            let copied = meta.modified()?.duration_since(std::time::UNIX_EPOCH);
            found.push(Recording {
                name,
                bytes: meta.len(),
                copied_ms: copied.map_or(0, |t| t.as_millis() as u64),
            });
        }
    }
    Ok(found)
}

/// Whether a message with these words has a copy of the recorded meeting `meeting`.
pub fn has_meeting(text: &str, meeting: &str) -> bool {
    text.split(&format!("{DIR}/")).skip(1).any(|after| {
        let name = after.lines().next().unwrap_or_default().trim_end();
        proto::recording::meeting_of(name) == Some(meeting)
    })
}

/// Deletes the recorded meeting `meeting` ([`proto::recording::meeting_of`]) from the bot's folder,
/// every copy of it; false if there is none. No other attachment has such a name.
pub fn delete_recording(bot: &str, meeting: &str) -> io::Result<bool> {
    let Some(dir) = memory::folder(bot, DIR)? else {
        return Ok(false);
    };
    let mut deleted = false;
    for name in dir.names()? {
        if proto::recording::meeting_of(&name) == Some(meeting) {
            deleted |= dir.remove(&name)?;
        }
    }
    Ok(deleted)
}

/// Every line of `text` quoted, so nothing in it reads as a heading of the export.
fn quoted(text: &str) -> String {
    text.lines().map(|line| format!("> {line}\n")).collect()
}

/// Output format for `export_chat`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportFormat {
    Markdown,
    Json,
}

/// Options controlling how `export_chat` renders a conversation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExportOptions {
    pub format: ExportFormat,
    pub include_tools: bool,
    pub include_thinking: bool,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            format: ExportFormat::Markdown,
            include_tools: true,
            include_thinking: false,
        }
    }
}

const REDACTED: &str = "[redacted]";

/// Scrubs all known Keychain secret values (raw, URL-encoded, JSON-escaped, base64-encoded)
/// and targeted high-signal credential shapes, replacing matches with `[redacted]`.
pub fn scrub_export_text(text: &str, secrets: &[(&str, &str)]) -> String {
    let scrubbed = if secrets.is_empty() {
        text.to_owned()
    } else {
        let mut s = proto::secrets::scrub(text, secrets);
        for (name, _) in secrets {
            let tag = proto::secrets::marker(name);
            if s.contains(&tag) {
                s = s.replace(&tag, REDACTED);
            }
        }
        s
    };
    redact_credentials(&scrubbed)
}

/// Recursively scrubs every string inside a JSON value for export.
fn scrub_export_value(value: &mut Value, secrets: &[(&str, &str)]) {
    match value {
        Value::String(s) => *s = scrub_export_text(s, secrets),
        Value::Array(items) => {
            for item in items {
                scrub_export_value(item, secrets);
            }
        }
        Value::Object(map) => {
            for v in map.values_mut() {
                scrub_export_value(v, secrets);
            }
        }
        _ => {}
    }
}

/// Redacts common credential shapes (PEM private key blocks, `Authorization: Bearer/Basic/Token`
/// headers, standalone `Bearer` tokens, and high-signal provider token prefixes) with `[redacted]`.
pub fn redact_credentials(text: &str) -> String {
    let step1 = redact_pem_blocks(text);
    let step2 = redact_auth_headers(&step1);
    redact_provider_tokens(&step2)
}

fn redact_pem_blocks(text: &str) -> String {
    const BEGIN: &str = "-----BEGIN ";
    const END: &str = "-----END ";
    const SUFFIX: &str = "PRIVATE KEY-----";
    if !text.contains(BEGIN) {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = rest.find(BEGIN) {
        out.push_str(&rest[..pos]);
        let after_begin = &rest[pos + BEGIN.len()..];
        let header_end = after_begin
            .find("-----")
            .filter(|&end| end <= 80 && !after_begin[..end].contains(['\n', '\r']));
        let is_private_key = header_end.is_some_and(|end| {
            let label = &after_begin[..end];
            label == "PRIVATE KEY" || label.ends_with(" PRIVATE KEY")
        });
        let Some(end) = header_end.filter(|_| is_private_key) else {
            out.push_str(BEGIN);
            rest = after_begin;
            continue;
        };
        let body_start = pos + BEGIN.len() + end + "-----".len();
        let body = &rest[body_start..];
        let mut closing = None;
        let mut scan = body;
        let mut offset = 0;
        while let Some(end_pos) = scan.find(END) {
            let after_end = &scan[end_pos + END.len()..];
            if let Some(tail) = after_end
                .find(SUFFIX)
                .filter(|&t| t <= 80 && !after_end[..t].contains(['\n', '\r']))
            {
                closing = Some(offset + end_pos + END.len() + tail + SUFFIX.len());
                break;
            }
            let step = end_pos + END.len();
            offset += step;
            scan = &scan[step..];
        }
        out.push_str(REDACTED);
        if let Some(close_end) = closing {
            rest = &body[close_end..];
        } else {
            // Truncated private key block: stop at the first blank line or end of text.
            let stop = body
                .find("\n\n")
                .or_else(|| body.find("\r\n\r\n"))
                .unwrap_or(body.len());
            rest = &body[stop..];
        }
    }
    out.push_str(rest);
    out
}

fn starts_with_ascii_ci(bytes: &[u8], pos: usize, needle: &[u8]) -> bool {
    bytes
        .get(pos..pos + needle.len())
        .is_some_and(|slice| slice.eq_ignore_ascii_case(needle))
}

fn is_header_boundary_before(bytes: &[u8], pos: usize) -> bool {
    pos == 0 || !(bytes[pos - 1].is_ascii_alphanumeric() || matches!(bytes[pos - 1], b'_' | b'-'))
}

fn is_auth_token_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'~' | b'+' | b'/' | b'=' | b'-')
}

fn redact_auth_headers(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < bytes.len() {
        if is_header_boundary_before(bytes, i) {
            let header_len = if starts_with_ascii_ci(bytes, i, b"proxy-authorization") {
                Some("proxy-authorization".len())
            } else if starts_with_ascii_ci(bytes, i, b"authorization") {
                Some("authorization".len())
            } else {
                None
            };
            if let Some(hlen) = header_len {
                let mut p = i + hlen;
                while p < bytes.len() && matches!(bytes[p], b' ' | b'\t') {
                    p += 1;
                }
                if bytes.get(p) == Some(&b':') {
                    p += 1;
                    while p < bytes.len() && matches!(bytes[p], b' ' | b'\t') {
                        p += 1;
                    }
                    let scheme_len = if starts_with_ascii_ci(bytes, p, b"bearer") {
                        Some("bearer".len())
                    } else if starts_with_ascii_ci(bytes, p, b"basic") {
                        Some("basic".len())
                    } else if starts_with_ascii_ci(bytes, p, b"token") {
                        Some("token".len())
                    } else {
                        None
                    };
                    if let Some(slen) = scheme_len {
                        let after_scheme = p + slen;
                        if after_scheme < bytes.len() && matches!(bytes[after_scheme], b' ' | b'\t')
                        {
                            let mut tok_start = after_scheme;
                            while tok_start < bytes.len()
                                && matches!(bytes[tok_start], b' ' | b'\t')
                            {
                                tok_start += 1;
                            }
                            let mut tok_end = tok_start;
                            while tok_end < bytes.len() && is_auth_token_byte(bytes[tok_end]) {
                                tok_end += 1;
                            }
                            if tok_end - tok_start >= 6 {
                                out.push_str(&text[i..tok_start]);
                                out.push_str(REDACTED);
                                i = tok_end;
                                continue;
                            }
                        }
                    }
                }
            }
            // Standalone `Bearer <token>` (e.g. outside an explicit Authorization header).
            if starts_with_ascii_ci(bytes, i, b"bearer") {
                let after_scheme = i + "bearer".len();
                if after_scheme < bytes.len() && matches!(bytes[after_scheme], b' ' | b'\t') {
                    let mut tok_start = after_scheme;
                    while tok_start < bytes.len() && matches!(bytes[tok_start], b' ' | b'\t') {
                        tok_start += 1;
                    }
                    let mut tok_end = tok_start;
                    while tok_end < bytes.len() && is_auth_token_byte(bytes[tok_end]) {
                        tok_end += 1;
                    }
                    let tok = &bytes[tok_start..tok_end];
                    let looks_like_token = tok.len() >= 12
                        && (tok.iter().any(|b| {
                            b.is_ascii_digit()
                                || matches!(b, b'.' | b'_' | b'~' | b'+' | b'/' | b'=' | b'-')
                        }) || (tok.iter().any(u8::is_ascii_uppercase)
                            && tok.iter().any(u8::is_ascii_lowercase)));
                    if looks_like_token {
                        out.push_str(&text[i..tok_start]);
                        out.push_str(REDACTED);
                        i = tok_end;
                        continue;
                    }
                }
            }
        }
        let ch = text[i..].chars().next().expect("valid char boundary");
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

#[derive(Clone, Copy)]
enum TokenCharset {
    Alnum,
    AlnumUnderscore,
    AlnumDash,
    AlnumDashUnderscore,
}

impl TokenCharset {
    fn contains(self, b: u8) -> bool {
        match self {
            TokenCharset::Alnum => b.is_ascii_alphanumeric(),
            TokenCharset::AlnumUnderscore => b.is_ascii_alphanumeric() || b == b'_',
            TokenCharset::AlnumDash => b.is_ascii_alphanumeric() || b == b'-',
            TokenCharset::AlnumDashUnderscore => {
                b.is_ascii_alphanumeric() || b == b'-' || b == b'_'
            }
        }
    }
}

const PROVIDER_PREFIXES: &[(&[u8], usize, TokenCharset)] = &[
    (b"github_pat_", 16, TokenCharset::AlnumUnderscore),
    (b"sk-", 16, TokenCharset::AlnumDashUnderscore),
    (b"ghp_", 16, TokenCharset::AlnumUnderscore),
    (b"gho_", 16, TokenCharset::AlnumUnderscore),
    (b"ghu_", 16, TokenCharset::AlnumUnderscore),
    (b"ghs_", 16, TokenCharset::AlnumUnderscore),
    (b"ghr_", 16, TokenCharset::AlnumUnderscore),
    (b"xoxb-", 12, TokenCharset::AlnumDash),
    (b"xoxp-", 12, TokenCharset::AlnumDash),
    (b"xoxa-", 12, TokenCharset::AlnumDash),
    (b"xoxr-", 12, TokenCharset::AlnumDash),
    (b"xoxs-", 12, TokenCharset::AlnumDash),
    (b"xapp-", 12, TokenCharset::AlnumDash),
    (b"AIza", 20, TokenCharset::AlnumDashUnderscore),
    (b"glpat-", 16, TokenCharset::AlnumDashUnderscore),
    (b"npm_", 20, TokenCharset::Alnum),
    (b"pypi-", 20, TokenCharset::AlnumDashUnderscore),
    (b"hf_", 20, TokenCharset::Alnum),
];

fn is_token_boundary_before(bytes: &[u8], pos: usize) -> bool {
    pos == 0 || !(bytes[pos - 1].is_ascii_alphanumeric() || bytes[pos - 1] == b'_')
}

fn redact_provider_tokens(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < bytes.len() {
        if is_token_boundary_before(bytes, i) {
            // AWS Access Key ID: `AKIA` or `ASIA` + 16 uppercase alphanumeric chars at boundary.
            if (bytes[i..].starts_with(b"AKIA") || bytes[i..].starts_with(b"ASIA"))
                && i + 20 <= bytes.len()
                && bytes[i + 4..i + 20]
                    .iter()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
                && !bytes
                    .get(i + 20)
                    .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
            {
                out.push_str(REDACTED);
                i += 20;
                continue;
            }
            let mut matched_end = None;
            for &(prefix, min_tail, charset) in PROVIDER_PREFIXES {
                if bytes[i..].starts_with(prefix) {
                    let mut end = i + prefix.len();
                    while end < bytes.len() && charset.contains(bytes[end]) {
                        end += 1;
                    }
                    if end - (i + prefix.len()) >= min_tail {
                        matched_end = Some(end);
                        break;
                    }
                }
            }
            if let Some(end) = matched_end {
                out.push_str(REDACTED);
                i = end;
                continue;
            }
        }
        let ch = text[i..].chars().next().expect("valid char boundary");
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Renders a conversation as Markdown using `opts`, scrubbing all `secrets` and credential shapes.
pub fn markdown_with(
    name: &str,
    history: &[Value],
    opts: ExportOptions,
    secrets: &[(&str, &str)],
) -> String {
    let clean_name = scrub_export_text(name, secrets).replace(['\n', '\r'], " ");
    let mut out = format!("# {clean_name}\n");
    let mut reply = String::new();
    let mut thinking = String::new();
    let flush_thinking = |out: &mut String, thinking: &mut String| {
        if !thinking.is_empty() {
            out.push_str("\n### Thinking\n\n");
            let clean = scrub_export_text(thinking, secrets);
            out.push_str(&quoted(&clean));
            thinking.clear();
        }
    };
    let flush_reply = |out: &mut String, reply: &mut String| {
        if !reply.is_empty() {
            out.push_str("\n## Bot\n\n");
            let clean = scrub_export_text(reply, secrets);
            out.push_str(&quoted(&clean));
            reply.clear();
        }
    };
    for row in history {
        let entry = &row["entry"];
        match entry["type"].as_str().unwrap_or("") {
            "thinking" if opts.include_thinking => {
                flush_reply(&mut out, &mut reply);
                thinking.push_str(entry["delta"].as_str().unwrap_or(""));
            }
            "text" => {
                flush_thinking(&mut out, &mut thinking);
                reply.push_str(entry["delta"].as_str().unwrap_or(""));
            }
            "prompt" => {
                flush_thinking(&mut out, &mut thinking);
                flush_reply(&mut out, &mut reply);
                out.push_str("\n## You\n\n");
                let clean = scrub_export_text(entry["text"].as_str().unwrap_or(""), secrets);
                out.push_str(&quoted(&clean));
            }
            "tool_start" => {
                flush_thinking(&mut out, &mut thinking);
                flush_reply(&mut out, &mut reply);
                if opts.include_tools {
                    let tool =
                        scrub_export_text(entry["tool"].as_str().unwrap_or("a tool"), secrets)
                            .replace('`', "")
                            .replace(['\r', '\n'], " ");
                    out.push_str(&format!("\n_Used `{tool}`_\n"));
                }
            }
            // An answer the check found fault with and the one after it are two.
            "checked" => {
                flush_thinking(&mut out, &mut thinking);
                flush_reply(&mut out, &mut reply);
            }
            "turn_end" if entry["reason"] != "done" => {
                flush_thinking(&mut out, &mut thinking);
                flush_reply(&mut out, &mut reply);
                let what = if entry["reason"] == "aborted" {
                    "was stopped"
                } else if entry["interrupted"].is_object() {
                    "was interrupted"
                } else {
                    "failed"
                };
                out.push_str(&format!("\n_The reply {what}._\n"));
            }
            "fork" => {
                flush_thinking(&mut out, &mut thinking);
                flush_reply(&mut out, &mut reply);
                out.push_str("\n_Forked: the bot went on from an earlier message. What is above was kept to read._\n");
            }
            _ => {}
        }
    }
    flush_thinking(&mut out, &mut thinking);
    flush_reply(&mut out, &mut reply);
    out
}

/// Renders a conversation as a structured JSON value using `opts`, scrubbing all `secrets` and
/// credential shapes.
pub fn json_export(
    bot: &str,
    name: &str,
    conversation: &str,
    history: &[Value],
    opts: ExportOptions,
    secrets: &[(&str, &str)],
    now_ms: u64,
) -> Value {
    let mut entries: Vec<Value> = Vec::new();
    let mut reply = String::new();
    let mut reply_at: Option<u64> = None;
    let mut thinking = String::new();
    let mut thinking_at: Option<u64> = None;

    let flush_bot = |entries: &mut Vec<Value>,
                     reply: &mut String,
                     reply_at: &mut Option<u64>,
                     thinking: &mut String,
                     thinking_at: &mut Option<u64>| {
        let has_thinking = opts.include_thinking && !thinking.is_empty();
        if reply.is_empty() && !has_thinking {
            *reply_at = None;
            *thinking_at = None;
            return;
        }
        let mut obj = serde_json::Map::new();
        obj.insert("type".into(), Value::String("reply".into()));
        obj.insert(
            "at".into(),
            Value::from(thinking_at.or(*reply_at).unwrap_or(0)),
        );
        if !reply.is_empty() {
            obj.insert(
                "text".into(),
                Value::String(scrub_export_text(reply, secrets)),
            );
        }
        if has_thinking {
            obj.insert(
                "thinking".into(),
                Value::String(scrub_export_text(thinking, secrets)),
            );
        }
        entries.push(Value::Object(obj));
        reply.clear();
        thinking.clear();
        *reply_at = None;
        *thinking_at = None;
    };

    for row in history {
        let at = row["at"].as_u64().unwrap_or(0);
        let entry = &row["entry"];
        match entry["type"].as_str().unwrap_or("") {
            "thinking" if opts.include_thinking => {
                if !reply.is_empty() {
                    flush_bot(
                        &mut entries,
                        &mut reply,
                        &mut reply_at,
                        &mut thinking,
                        &mut thinking_at,
                    );
                }
                if thinking_at.is_none() {
                    thinking_at = Some(at);
                }
                thinking.push_str(entry["delta"].as_str().unwrap_or(""));
            }
            "text" => {
                if reply_at.is_none() {
                    reply_at = Some(at);
                }
                reply.push_str(entry["delta"].as_str().unwrap_or(""));
            }
            "prompt" => {
                flush_bot(
                    &mut entries,
                    &mut reply,
                    &mut reply_at,
                    &mut thinking,
                    &mut thinking_at,
                );
                entries.push(serde_json::json!({
                    "type": "prompt",
                    "at": at,
                    "text": scrub_export_text(entry["text"].as_str().unwrap_or(""), secrets),
                }));
            }
            "tool_start" => {
                flush_bot(
                    &mut entries,
                    &mut reply,
                    &mut reply_at,
                    &mut thinking,
                    &mut thinking_at,
                );
                if opts.include_tools {
                    let mut args = entry["args"].clone();
                    scrub_export_value(&mut args, secrets);
                    entries.push(serde_json::json!({
                        "type": "tool_start",
                        "at": at,
                        "call": entry["call"],
                        "tool": scrub_export_text(entry["tool"].as_str().unwrap_or("a tool"), secrets),
                        "args": args,
                    }));
                }
            }
            "tool_end" => {
                flush_bot(
                    &mut entries,
                    &mut reply,
                    &mut reply_at,
                    &mut thinking,
                    &mut thinking_at,
                );
                if opts.include_tools {
                    entries.push(serde_json::json!({
                        "type": "tool_end",
                        "at": at,
                        "call": entry["call"],
                        "output": scrub_export_text(entry["output"].as_str().unwrap_or(""), secrets),
                        "isError": entry["isError"].as_bool().unwrap_or(false),
                    }));
                }
            }
            "checked" => {
                flush_bot(
                    &mut entries,
                    &mut reply,
                    &mut reply_at,
                    &mut thinking,
                    &mut thinking_at,
                );
                let mut obj = serde_json::json!({
                    "type": "checked",
                    "at": at,
                    "result": entry["result"],
                    "note": scrub_export_text(entry["note"].as_str().unwrap_or(""), secrets),
                });
                if let Some(by) = entry["by"].as_str() {
                    obj["by"] = Value::String(scrub_export_text(by, secrets));
                }
                entries.push(obj);
            }
            "turn_end" if entry["reason"] != "done" => {
                flush_bot(
                    &mut entries,
                    &mut reply,
                    &mut reply_at,
                    &mut thinking,
                    &mut thinking_at,
                );
                let mut obj = serde_json::json!({
                    "type": "turn_end",
                    "at": at,
                    "reason": entry["reason"],
                });
                if let Some(err) = entry["error"].as_str() {
                    obj["error"] = Value::String(scrub_export_text(err, secrets));
                }
                entries.push(obj);
            }
            "fork" => {
                flush_bot(
                    &mut entries,
                    &mut reply,
                    &mut reply_at,
                    &mut thinking,
                    &mut thinking_at,
                );
                entries.push(serde_json::json!({"type": "fork", "at": at}));
            }
            _ => {}
        }
    }
    flush_bot(
        &mut entries,
        &mut reply,
        &mut reply_at,
        &mut thinking,
        &mut thinking_at,
    );

    let mut doc = serde_json::json!({
        "bot": bot,
        "name": scrub_export_text(name, secrets),
        "conversation": conversation,
        "exportedAtMs": now_ms,
        "entries": entries,
    });
    scrub_export_value(&mut doc, secrets);
    doc
}

/// Writes the scrubbed chat export to `exports/` in the service's home with `0o600` permissions
/// and returns its path.
pub fn export_with(
    bot: &str,
    name: &str,
    conversation: &str,
    history: &[Value],
    opts: ExportOptions,
    secrets: &[(&str, &str)],
    now_ms: u64,
) -> io::Result<String> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

    let dir = paths::home().join("exports");
    crate::sys::create_private_dir(&dir)?;
    let (ext, bytes) = match opts.format {
        ExportFormat::Markdown => (
            "md",
            markdown_with(name, history, opts, secrets).into_bytes(),
        ),
        ExportFormat::Json => {
            let doc = json_export(bot, name, conversation, history, opts, secrets, now_ms);
            let mut body = serde_json::to_vec_pretty(&doc).map_err(io::Error::other)?;
            body.push(b'\n');
            ("json", body)
        }
    };
    let mut at = now_ms;
    loop {
        let path = dir.join(format!("bate-chat-{bot}-{at}.{ext}"));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => at += 1,
            Ok(mut file) => {
                let written = file
                    .write_all(&bytes)
                    .and_then(|()| file.set_permissions(std::fs::Permissions::from_mode(0o600)));
                if let Err(e) = written {
                    let _ = std::fs::remove_file(&path);
                    return Err(e);
                }
                return Ok(path.to_string_lossy().into_owned());
            }
            Err(e) => return Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_plain_names_are_taken() {
        assert!(check_name("photo 1.png").is_ok());
        for bad in ["", ".env", "../x", "a/b", "a\nb", &"x".repeat(101)] {
            assert!(check_name(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn credential_redactor_scrubs_pem_bearer_and_provider_tokens_without_corrupting_prose() {
        let fake_sk = format!("{}{}", "sk-ant-test-", "x".repeat(28));
        let fake_gh = format!("{}{}", "ghp_", "A".repeat(24));
        let fake_slack = format!("{}{}", "xoxb-", "1234-5678-abcdefgh");
        let fake_aws = format!("{}{}", "AKIA", "Z9".repeat(8));
        let fake_bearer = format!("{}{}", "tok_", "9a8b".repeat(6));
        let fake_pem = [
            "-----BEGIN ",
            "PRIVATE KEY-----\n",
            &"M".repeat(32),
            "\n-----END ",
            "PRIVATE KEY-----",
        ]
        .concat();
        let keychain_val = format!("kc-{}-val", "secret".repeat(3));

        let input = format!(
            "Hello café 日本語! sk-nav bearer of news\n\
             Authorization: Bearer {fake_bearer}\n\
             key={fake_sk} gh={fake_gh} slack={fake_slack} aws={fake_aws}\n\
             {fake_pem}\n\
             saved={keychain_val}"
        );
        let cleaned = scrub_export_text(&input, &[("mykey", &keychain_val)]);
        for leaked in [
            &fake_sk,
            &fake_gh,
            &fake_slack,
            &fake_aws,
            &fake_bearer,
            &fake_pem,
            &keychain_val,
        ] {
            assert!(!cleaned.contains(leaked), "leaked {leaked} in: {cleaned}");
        }
        assert!(cleaned.contains("Hello café 日本語! sk-nav bearer of news"));
        assert!(cleaned.contains("Authorization: Bearer [redacted]"));
        assert!(!cleaned.contains("[secret mykey]"));
    }

    #[test]
    fn markdown_and_json_export_respect_tool_and_thinking_filters_and_quote_thinking() {
        let fake_tok = format!("{}{}", "sk-test-", "q".repeat(24));
        let rows: Vec<Value> = [
            json!({"type": "prompt", "nonce": "n", "text": format!("check {fake_tok}")}),
            json!({"type": "thinking", "delta": "step 1\n## Fake Heading\n```sh\nrm -rf\n```"}),
            json!({"type": "text", "delta": "All good."}),
            json!({"type": "tool_start", "call": "c1", "tool": "read", "args": {"token": fake_tok}}),
            json!({"type": "tool_end", "call": "c1", "output": format!("Bearer {fake_tok}"), "isError": false}),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, entry)| json!({"at": (i + 1) as u64, "entry": entry}))
        .collect();

        let md = markdown_with(
            "Ada",
            &rows,
            ExportOptions {
                format: ExportFormat::Markdown,
                include_tools: false,
                include_thinking: true,
            },
            &[],
        );
        assert!(!md.contains(&fake_tok), "{md}");
        assert!(!md.contains("_Used `read`_"), "{md}");
        assert!(md.contains("### Thinking"), "{md}");
        assert!(
            md.contains("> step 1\n> ## Fake Heading\n> ```sh\n> rm -rf\n> ```\n"),
            "{md}"
        );

        let doc = json_export(
            "ada",
            "Ada",
            "conv-1",
            &rows,
            ExportOptions {
                format: ExportFormat::Json,
                include_tools: false,
                include_thinking: true,
            },
            &[],
            42,
        );
        let rendered = doc.to_string();
        assert!(!rendered.contains(&fake_tok), "{rendered}");
        let entries = doc["entries"].as_array().unwrap();
        assert!(
            !entries
                .iter()
                .any(|e| e["type"] == "tool_start" || e["type"] == "tool_end")
        );
        let reply = entries.iter().find(|e| e["type"] == "reply").unwrap();
        assert_eq!(reply["text"], "All good.");
        assert!(reply["thinking"].as_str().unwrap().contains("step 1"));

        // With tools enabled and thinking disabled, tool blocks appear scrubbed and thinking is omitted.
        let doc_tools = json_export(
            "ada",
            "Ada",
            "conv-1",
            &rows,
            ExportOptions {
                format: ExportFormat::Json,
                include_tools: true,
                include_thinking: false,
            },
            &[],
            42,
        );
        assert!(!doc_tools.to_string().contains(&fake_tok));
        let entries = doc_tools["entries"].as_array().unwrap();
        assert!(entries.iter().any(|e| e["type"] == "tool_start"));
        assert!(entries.iter().any(|e| e["type"] == "tool_end"));
        let reply = entries.iter().find(|e| e["type"] == "reply").unwrap();
        assert!(reply.get("thinking").is_none());
    }

    #[test]
    fn tool_names_with_newlines_cannot_inject_markdown_headings() {
        let rows = vec![json!({
            "entry": {
                "type": "tool_start",
                "call": "c",
                "tool": "bad`tool\n## You\r\nspoof",
                "args": {}
            }
        })];
        let rendered = markdown_with("Bot", &rows, ExportOptions::default(), &[]);
        assert_eq!(rendered, "# Bot\n\n_Used `badtool ## You  spoof`_\n");
        assert!(!rendered.lines().any(|l| l.starts_with("## ")));
    }
}
