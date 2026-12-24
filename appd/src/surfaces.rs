//! Surfaces: a table, a tree, a code view, a declarative notice or a status frame that a
//! project's program fills and the window draws beside the conversation. A surface is an MCP
//! resource of the program whose `mimeType` is one of Bate's own (`TABLE`, `TREE`, `CODE`,
//! `NOTICE_MIME`, `FRAME_MIME`); the service is the one MCP client of the program
//! here: it lists and reads the resources, subscribes to their changes, and calls the tools
//! that the person's actions name. What reaches the window is data, cut to a hard size, and
//! the window shows it as text.

use crate::core::Msg;
use crate::project_server;
use proto::surfaces::{FRAME_MIME, Frame, NOTICE_MIME, Notice};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

const TABLE: &str = "application/vnd.bate.table+json";
const TREE: &str = "application/vnd.bate.tree+json";
const CODE: &str = "application/vnd.bate.code+json";
const BRIEF: &str = "application/vnd.bate.brief+json";

/// Most surfaces listed for a project, and most pages of the program's list that are read.
const MAX_SURFACES: usize = 100;
const MAX_PAGES: usize = 10;
/// Most rows, nodes or lines in one part, and the part that is sent when none is asked for.
pub const MAX_PART: usize = 500;
const PART: usize = 100;
/// Most bytes of text in one part: items are left out from the one that goes over.
const MAX_PART_BYTES: usize = 512 * 1024;
/// Most bytes of an HTTP response head from the program.
const MAX_HEAD: usize = 64 * 1024;
/// Most bytes of an answer of the program that are read.
const MAX_ANSWER: u64 = 16 << 20;
/// Most bytes of one server-sent event (line or accumulated data) from the program.
const MAX_EVENT: usize = 1024 * 1024;
/// Longest cell, label and line, in bytes; the rest is cut.
const MAX_CELL: usize = 1000;
const MAX_LINE: usize = 2000;
const MAX_COLUMNS: usize = 20;
const MAX_ACTIONS: usize = 20;
/// Most bytes of what the person writes for an action that takes words.
const MAX_WORDS: usize = 2000;
/// Deepest level of a tree's node.
const MAX_DEPTH: u64 = 64;
/// How long the program may take over one call.
const CALL: Duration = Duration::from_secs(30);

/// The service's MCP session with one program: made when first needed, and as long as it runs.
pub struct Link {
    socket: PathBuf,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    session: Option<Session>,
    /// The stream of the program's notifications is being read.
    listening: bool,
    /// Resources the program was asked to tell about.
    subscribed: HashSet<String>,
}

struct Session {
    id: Option<String>,
    resources: bool,
    subscribe: bool,
}

/// What the program answered: `Err` is its own error, or why there was no answer.
type Answered = Result<Value, String>;

/// A call of the program, made off the core's thread.
pub type Job = Box<dyn FnOnce(&Link) -> Answered + Send>;

impl Link {
    pub fn new(socket: PathBuf) -> Link {
        Link {
            socket,
            state: Mutex::default(),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// One HTTP request to the program, as 1.0: its answer cannot be chunked, and ends with
    /// the connection. Gives the stream after the answer's head, and the head.
    fn send(
        &self,
        method: &str,
        session: Option<&str>,
        body: &[u8],
    ) -> Result<(BufReader<std::os::unix::net::UnixStream>, Head), String> {
        let down = |e: std::io::Error| format!("cannot reach the program: {e}");
        let mut stream = project_server::connect(&self.socket).map_err(down)?;
        let mut head = format!(
            "{method} /mcp HTTP/1.0\r\nhost: localhost\r\naccept: application/json, text/event-stream\r\n"
        );
        if method == "POST" {
            head.push_str(&format!(
                "content-type: application/json\r\ncontent-length: {}\r\n",
                body.len()
            ));
        }
        if let Some(id) = session {
            head.push_str(&format!("mcp-session-id: {id}\r\n"));
        }
        head.push_str("\r\n");
        // A stream (GET) may be quiet as long as it likes.
        if method == "POST" {
            stream.set_read_timeout(Some(CALL)).map_err(down)?;
        }
        stream
            .write_all(head.as_bytes())
            .and_then(|()| stream.write_all(body))
            .map_err(down)?;
        let mut reader = BufReader::new(stream);
        let mut remaining = MAX_HEAD;
        let status = match read_line_capped(&mut reader, remaining).map_err(down)? {
            ReadLine::Line(line) if line.ends_with('\n') => {
                remaining -= line.len();
                line
            }
            ReadLine::TooLong => {
                return Err("the program's response headers are too large".into());
            }
            ReadLine::Eof | ReadLine::Line(_) => {
                return Err("the program did not answer in HTTP".into());
            }
        };
        let code = status
            .trim_end()
            .split(' ')
            .nth(1)
            .and_then(|c| c.parse().ok())
            .ok_or("the program did not answer in HTTP")?;
        let mut answer = Head {
            status: code,
            session: None,
            stream: false,
        };
        loop {
            let line = match read_line_capped(&mut reader, remaining).map_err(down)? {
                ReadLine::Line(line) if line.ends_with('\n') => {
                    remaining -= line.len();
                    line
                }
                ReadLine::TooLong => {
                    return Err("the program's response headers are too large".into());
                }
                ReadLine::Eof | ReadLine::Line(_) => {
                    return Err("the program ended its headers early".into());
                }
            };
            let trimmed = line.trim_end();
            if trimmed.is_empty() {
                break;
            }
            let Some((name, value)) = trimmed.split_once(':') else {
                return Err("the program sent a malformed header".into());
            };
            let value = value.trim();
            match name.to_ascii_lowercase().as_str() {
                "mcp-session-id" => answer.session = Some(value.to_owned()),
                "content-type" => {
                    answer.stream = value
                        .split(';')
                        .next()
                        .is_some_and(|m| m.trim().eq_ignore_ascii_case("text/event-stream"));
                }
                _ => {}
            }
        }
        Ok((reader, answer))
    }

    /// A JSON-RPC request and its result. The answer may be one JSON message or a stream of
    /// events that holds it.
    fn rpc(&self, session: Option<&str>, method: &str, params: Value) -> Answered {
        let body = json!({"jsonrpc": "2.0", "id": 2, "method": method, "params": params});
        let (mut reader, head) = self.send("POST", session, body.to_string().as_bytes())?;
        if !(200..300).contains(&head.status) {
            return Err(format!("the program answered {}", head.status));
        }
        let mut text = String::new();
        let read = (&mut reader).take(MAX_ANSWER).read_to_string(&mut text);
        read.map_err(|e| format!("the program's answer is not text: {e}"))?;
        let reply = if head.stream {
            events(&text)
                .into_iter()
                .find(|m| m.get("id") == Some(&json!(2)))
                .ok_or("the program's answer holds no reply")?
        } else {
            serde_json::from_str(&text).map_err(|e| format!("the program's answer: {e}"))?
        };
        if let Some(error) = reply.get("error") {
            let why = error.get("message").and_then(Value::as_str);
            return Err(why.unwrap_or("the program refused").to_owned());
        }
        Ok(reply.get("result").cloned().unwrap_or(Value::Null))
    }

    /// The session, started on first use: `initialize`, and what the program says it offers.
    fn session(&self) -> Result<(Option<String>, bool, bool), String> {
        let mut state = self.state();
        if state.session.is_none() {
            let init = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": {"name": "bate", "version": env!("CARGO_PKG_VERSION")},
            }});
            let (mut reader, head) = self.send("POST", None, init.to_string().as_bytes())?;
            if !(200..300).contains(&head.status) {
                return Err(format!("the program answered {}", head.status));
            }
            let mut text = String::new();
            let read = (&mut reader).take(MAX_ANSWER).read_to_string(&mut text);
            read.map_err(|e| format!("the program's answer is not text: {e}"))?;
            let reply: Value = if head.stream {
                events(&text)
                    .into_iter()
                    .find(|m| m.get("id") == Some(&json!(1)))
                    .ok_or("the program's answer holds no reply")?
            } else {
                serde_json::from_str(&text).map_err(|e| format!("the program's answer: {e}"))?
            };
            if let Some(error) = reply.get("error") {
                let why = error.get("message").and_then(Value::as_str);
                return Err(why.unwrap_or("the program refused").to_owned());
            }
            if !reply.get("result").is_some_and(Value::is_object) {
                return Err("the program's initialize answer has no result".into());
            }
            let caps = &reply["result"]["capabilities"]["resources"];
            let session = Session {
                id: head.session,
                resources: caps.is_object(),
                subscribe: caps["subscribe"] == json!(true),
            };
            let done = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
            let (_, done_head) =
                self.send("POST", session.id.as_deref(), done.to_string().as_bytes())?;
            if !(200..300).contains(&done_head.status) {
                return Err(format!("the program answered {}", done_head.status));
            }
            state.session = Some(session);
        }
        let s = state.session.as_ref().expect("just made");
        Ok((s.id.clone(), s.resources, s.subscribe))
    }

    fn call(&self, method: &str, params: Value) -> Answered {
        let (id, resources, _) = self.session()?;
        if !resources {
            return Err("the program offers no surfaces".into());
        }
        self.rpc(id.as_deref(), method, params)
    }

    /// The surfaces the program offers: its resources of Bate's own content types.
    pub fn list(&self) -> Answered {
        if !self.session()?.1 {
            return Ok(json!({"surfaces": []}));
        }
        let (mut found, mut cursor) = (Vec::new(), None::<String>);
        for _ in 0..MAX_PAGES {
            let params = cursor.as_ref().map_or(json!({}), |c| json!({"cursor": c}));
            let page = self.call("resources/list", params)?;
            for r in page["resources"].as_array().into_iter().flatten() {
                let kind = r["mimeType"].as_str().and_then(kind_of);
                let uri = r["uri"]
                    .as_str()
                    .filter(|u| !u.is_empty() && u.len() <= 500);
                if let (Some(kind), Some(uri)) = (kind, uri) {
                    let name = r["name"].as_str().unwrap_or(uri);
                    let mut s = json!({"uri": uri, "name": cut(name, 200), "kind": kind});
                    if let Some(d) = r["description"].as_str() {
                        s["description"] = json!(cut(d, 500));
                    }
                    found.push(s);
                }
            }
            cursor = page["nextCursor"].as_str().map(str::to_owned);
            if cursor.is_none() || found.len() >= MAX_SURFACES {
                break;
            }
        }
        found.truncate(MAX_SURFACES);
        Ok(json!({"surfaces": found}))
    }

    /// A part of a surface's content, from `offset`, at most `limit` items (and never more
    /// than `MAX_PART`): the program is asked for that part and cannot make it larger. Also
    /// subscribes to the surface's changes, once.
    pub fn read(&self, uri: &str, offset: Option<u64>, limit: Option<u64>) -> Answered {
        let offset = offset.map_or(0, |o| usize::try_from(o).unwrap_or(usize::MAX));
        let limit = limit
            .map_or(PART, |l| usize::try_from(l).unwrap_or(usize::MAX))
            .clamp(1, MAX_PART);
        let part = json!({"bate/part": {"offset": offset, "limit": limit}});
        let read = self.call("resources/read", json!({"uri": uri, "_meta": part}))?;
        let content = &read["contents"][0];
        let kind = content["mimeType"].as_str().and_then(kind_of);
        let kind = kind.ok_or("that is not a surface")?;
        let text = content["text"].as_str().ok_or("the content is not text")?;
        let doc = serde_json::from_str(text).map_err(|e| format!("the content: {e}"))?;
        let part = cut_part(kind, &doc, offset, limit)?;
        let (_, _, subscribe) = self.session()?;
        if subscribe && self.state().subscribed.insert(uri.to_owned()) {
            // A program that cannot is read again by the window after its own actions.
            let _ = self.call("resources/subscribe", json!({"uri": uri}));
        }
        Ok(part)
    }

    /// The person's action: the tool `tool` of the program, if the surface offers it, with the
    /// surface, what was chosen (`target`: a row's or node's id, or a line's number) and what
    /// the person wrote for an action that takes words (`text`).
    pub fn act(&self, uri: &str, tool: &str, target: Option<&str>, text: Option<&str>) -> Answered {
        let now = self.read(uri, Some(0), Some(1))?;
        let offered = ["select", "open"]
            .iter()
            .filter_map(|k| now[k].as_str())
            .chain(
                now["actions"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|a| a["tool"].as_str()),
            )
            .any(|t| t == tool);
        if !offered {
            return Err(format!("the surface does not offer `{tool}`"));
        }
        let mut arguments = json!({"uri": uri});
        if let Some(target) = target {
            arguments["target"] = json!(cut(target, 200));
        }
        if let Some(text) = text {
            arguments["text"] = json!(cut(text, MAX_WORDS));
        }
        let done = self.call("tools/call", json!({"name": tool, "arguments": arguments}))?;
        let said: Vec<&str> = done["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| c["text"].as_str())
            .collect();
        Ok(json!({"ok": done["isError"] != json!(true), "text": cut(&said.join("\n"), 2000)}))
    }

    /// Starts reading the program's notifications, once: what changed goes to the core as
    /// `Msg::SurfaceNews` for project `id`'s program of `generation`.
    pub fn listen(self: &Arc<Self>, id: &str, generation: u64, tx: &Sender<Msg>) {
        if std::mem::replace(&mut self.state().listening, true) {
            return;
        }
        let (link, id, tx) = (self.clone(), id.to_owned(), tx.clone());
        thread::spawn(move || link.stream(&id, generation, &tx));
    }

    /// Ends when the program cannot be reached, offers no stream, or sends an oversized event.
    fn stream(&self, id: &str, generation: u64, tx: &Sender<Msg>) {
        loop {
            let Ok((session, ..)) = self.session() else {
                return;
            };
            let Ok((mut reader, head)) = self.send("GET", session.as_deref(), &[]) else {
                return;
            };
            if head.status != 200 || !head.stream {
                return;
            }
            let mut data = String::new();
            loop {
                let raw = match read_line_capped(&mut reader, MAX_EVENT) {
                    Ok(ReadLine::Line(line)) => line,
                    Ok(ReadLine::Eof) | Err(_) => break,
                    Ok(ReadLine::TooLong) => return,
                };
                let line = raw.strip_suffix('\n').unwrap_or(&raw);
                let line = line.strip_suffix('\r').unwrap_or(line);
                if let Some(rest) = line.strip_prefix("data:") {
                    let value = rest.strip_prefix(' ').unwrap_or(rest);
                    let extra = value.len() + usize::from(!data.is_empty());
                    if data.len().saturating_add(extra) > MAX_EVENT {
                        return;
                    }
                    if !data.is_empty() {
                        data.push('\n');
                    }
                    data.push_str(value);
                } else if line.is_empty() && !data.is_empty() {
                    let news = news_of(&std::mem::take(&mut data));
                    let (id, generation) = (id.to_owned(), generation);
                    if let Some(uri) = news
                        && tx
                            .send(Msg::SurfaceNews {
                                id,
                                generation,
                                uri,
                            })
                            .is_err()
                    {
                        return;
                    }
                }
            }
            // The stream ended: tried again; a program that is gone cannot be reached, which ends this.
            thread::sleep(Duration::from_secs(1));
        }
    }
}

enum ReadLine {
    Line(String),
    Eof,
    TooLong,
}

fn read_line_capped(reader: &mut impl BufRead, max: usize) -> std::io::Result<ReadLine> {
    let mut buf = Vec::new();
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            if buf.is_empty() {
                return Ok(ReadLine::Eof);
            }
            let text = String::from_utf8(buf)
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
            return Ok(ReadLine::Line(text));
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            let take = pos + 1;
            if buf.len().saturating_add(take) > max {
                reader.consume(take);
                return Ok(ReadLine::TooLong);
            }
            buf.extend_from_slice(&available[..take]);
            reader.consume(take);
            let text = String::from_utf8(buf)
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
            return Ok(ReadLine::Line(text));
        }
        let len = available.len();
        if buf.len().saturating_add(len) > max {
            reader.consume(len);
            return Ok(ReadLine::TooLong);
        }
        buf.extend_from_slice(available);
        reader.consume(len);
    }
}

struct Head {
    status: u16,
    session: Option<String>,
    /// The answer is `text/event-stream`.
    stream: bool,
}

/// The JSON messages of server-sent events.
fn events(text: &str) -> Vec<Value> {
    let mut out = Vec::new();
    let mut data = String::new();
    for line in text.lines().chain(std::iter::once("")) {
        if let Some(rest) = line.strip_prefix("data:") {
            if !data.is_empty() {
                data.push('\n');
            }
            data.push_str(rest.strip_prefix(' ').unwrap_or(rest));
        } else if line.is_empty() && !data.is_empty() {
            out.extend(serde_json::from_str(&std::mem::take(&mut data)));
        }
    }
    out
}

fn kind_of(mime: &str) -> Option<&'static str> {
    match mime {
        TABLE => Some("table"),
        TREE => Some("tree"),
        CODE => Some("code"),
        NOTICE_MIME => Some("notice"),
        FRAME_MIME => Some("frame"),
        BRIEF => Some("brief"),
        _ => None,
    }
}

fn check_part_bytes(value: &Value) -> Result<(), String> {
    let bytes =
        serde_json::to_vec(value).map_err(|e| format!("surface serialization failed: {e}"))?;
    if bytes.len() > MAX_PART_BYTES {
        return Err(format!(
            "surface payload of {} bytes exceeds {MAX_PART_BYTES}",
            bytes.len()
        ));
    }
    Ok(())
}

/// Shortens `text` to at most `max` bytes, at a character's edge.
fn cut(text: &str, max: usize) -> String {
    // Secrets go before the cut: one cut in two would not be found afterwards.
    let redacted;
    let text = if text.len() > max {
        redacted = crate::log::redact(text);
        &redacted
    } else {
        text
    };
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

/// A value as the text it is shown as.
fn text(v: &Value, max: usize) -> String {
    match v {
        Value::String(s) => cut(s, max),
        Value::Null => String::new(),
        other => cut(&other.to_string(), max),
    }
}

/// What a notification says: `Some(None)`: the list changed; `Some(Some(uri))`: that
/// resource changed; `None`: nothing for the window.
fn news_of(data: &str) -> Option<Option<String>> {
    let m: Value = serde_json::from_str(data).ok()?;
    match m["method"].as_str()? {
        "notifications/resources/updated" => Some(Some(m["params"]["uri"].as_str()?.to_owned())),
        "notifications/resources/list_changed" => Some(None),
        _ => None,
    }
}

/// The part of a program's content that the window gets: validated, in the window's own
/// shape, and cut to `limit` items and `MAX_PART_BYTES`.
///
/// A program that sends `offset` says where its items begin in the whole and is taken at its
/// word; one that does not has sent the whole from its start, and the part is cut from it.
fn cut_part(kind: &str, doc: &Value, offset: usize, limit: usize) -> Answered {
    if kind == "notice" {
        let notice: Notice = serde_json::from_value(doc.clone())
            .map_err(|e| format!("invalid notice surface: {e}"))?;
        notice
            .validate()
            .map_err(|e| format!("invalid notice surface: {e}"))?;
        let mut out =
            serde_json::to_value(&notice).map_err(|e| format!("invalid notice surface: {e}"))?;
        if let Some(obj) = out.as_object_mut() {
            obj.insert("kind".into(), json!("notice"));
            obj.entry("actions").or_insert_with(|| json!([]));
        }
        check_part_bytes(&out)?;
        return Ok(out);
    }
    if kind == "frame" {
        let frame: Frame = serde_json::from_value(doc.clone())
            .map_err(|e| format!("invalid frame surface: {e}"))?;
        frame
            .validate()
            .map_err(|e| format!("invalid frame surface: {e}"))?;
        let mut out =
            serde_json::to_value(&frame).map_err(|e| format!("invalid frame surface: {e}"))?;
        if let Some(obj) = out.as_object_mut() {
            obj.insert("kind".into(), json!("frame"));
            obj.insert("actions".into(), json!([]));
        }
        check_part_bytes(&out)?;
        return Ok(out);
    }
    let key = match kind {
        "table" => "rows",
        "tree" => "nodes",
        "brief" => "actions",
        _ => "lines",
    };
    let all = doc[key]
        .as_array()
        .ok_or_else(|| format!("the content has no list `{key}`"))?;
    let (first, skip) = match doc["offset"].as_u64() {
        Some(o) => (usize::try_from(o).unwrap_or(usize::MAX), 0),
        None => (offset.min(all.len()), offset.min(all.len())),
    };
    let mut bytes = 0;
    let mut items = Vec::new();
    for (i, v) in all.iter().skip(skip).take(limit).enumerate() {
        let n = first.saturating_add(i);
        let item = match kind {
            "table" => {
                let id = v["id"]
                    .as_str()
                    .map_or_else(|| n.to_string(), |s| cut(s, 200));
                let cells: Vec<String> = v["cells"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .take(MAX_COLUMNS)
                    .map(|c| text(c, MAX_CELL))
                    .collect();
                bytes += cells.iter().map(String::len).sum::<usize>();
                json!({"id": id, "cells": cells})
            }
            "tree" => {
                let id = v["id"]
                    .as_str()
                    .map_or_else(|| n.to_string(), |s| cut(s, 200));
                let label = text(&v["label"], MAX_CELL);
                bytes += label.len();
                let depth = v["depth"].as_u64().unwrap_or(0).min(MAX_DEPTH);
                json!({"id": id, "label": label, "depth": depth})
            }
            _ => {
                let line = text(v, MAX_LINE);
                bytes += line.len();
                json!(line)
            }
        };
        bytes += 32;
        if bytes > MAX_PART_BYTES && !items.is_empty() {
            break;
        }
        items.push(item);
    }
    let total = doc["total"]
        .as_u64()
        .map_or(first.saturating_add(all.len().saturating_sub(skip)), |t| {
            usize::try_from(t).unwrap_or(usize::MAX)
        });
    let mut out = json!({
        "kind": kind,
        "offset": first,
        "total": total.max(first.saturating_add(items.len())),
        key: items,
    });
    match kind {
        "table" => {
            let columns = doc["columns"].as_array().into_iter().flatten();
            let columns: Vec<String> = columns.take(MAX_COLUMNS).map(|c| text(c, 200)).collect();
            out["columns"] = json!(columns);
        }
        "code" => out["language"] = json!(text(&doc["language"], 40)),
        _ => {}
    }
    for k in ["select", "open"] {
        if let Some(tool) = doc[k].as_str().filter(|t| !t.is_empty()) {
            out[k] = json!(cut(tool, 128));
        }
    }
    let actions: Vec<Value> = doc["actions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| {
            let tool = a["tool"].as_str().filter(|t| !t.is_empty())?;
            let label = a["label"].as_str().unwrap_or(tool);
            let mut action = json!({"tool": cut(tool, 128), "label": cut(label, 80)});
            // The window asks the person for words before it calls such an action.
            if a["input"] == json!(true) {
                action["input"] = json!(true);
            }
            Some(action)
        })
        .take(MAX_ACTIONS)
        .collect();
    out["actions"] = json!(actions);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_that_sends_everything_is_cut_to_the_part_asked_for() {
        let rows: Vec<Value> = (0..2000).map(|n| json!({"cells": [n]})).collect();
        let doc = json!({"columns": ["n"], "rows": rows});
        let part = cut_part("table", &doc, 10, 3).unwrap();
        assert_eq!(part["offset"], 10);
        assert_eq!(part["total"], 2000);
        assert_eq!(part["rows"][0], json!({"id": "10", "cells": ["10"]}));
        assert_eq!(part["rows"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn a_program_that_gives_its_offset_is_taken_at_its_word_but_not_past_the_limit() {
        let doc = json!({"lines": ["a", "b", "c"], "offset": 40, "total": 90});
        let part = cut_part("code", &doc, 40, 2).unwrap();
        assert_eq!(
            (part["offset"].clone(), part["total"].clone()),
            (json!(40), json!(90))
        );
        assert_eq!(part["lines"], json!(["a", "b"]));
    }

    #[test]
    fn content_is_bounded_in_bytes_and_stays_text() {
        let long = "é".repeat(5000);
        let doc = json!({"lines": [long, {"nested": [1, null]}, 3, true]});
        let part = cut_part("code", &doc, 0, 10).unwrap();
        assert_eq!(part["lines"][0].as_str().unwrap().len(), 2000);
        assert_eq!(part["lines"][1], r#"{"nested":[1,null]}"#);
        assert_eq!(part["lines"][2], "3");
        let wide = json!({"lines": vec!["x".repeat(2000); 500]});
        let part = cut_part("code", &wide, 0, 500).unwrap();
        assert!(part["lines"].as_array().unwrap().len() < 300);
        assert_eq!(part["total"], 500);
    }

    #[test]
    fn a_list_that_is_not_there_is_refused() {
        assert!(cut_part("tree", &json!({"rows": []}), 0, 10).is_err());
    }

    #[test]
    fn notice_and_frame_mime_types_are_recognized_and_validated() {
        assert_eq!(kind_of(NOTICE_MIME), Some("notice"));
        assert_eq!(kind_of(FRAME_MIME), Some("frame"));
        assert_eq!(kind_of("text/html"), None);

        let notice = json!({
            "severity": "warning",
            "title": "Disk nearly full",
            "body": "Free space below 10%.",
            "metrics": [{"label": "Free", "value": "8.2 GiB"}],
            "actions": [{"label": "Clean", "tool": "disk.clean", "args": {"dryRun": true}}]
        });
        let parsed = cut_part("notice", &notice, 0, 10).unwrap();
        assert_eq!(parsed["kind"], "notice");
        assert_eq!(parsed["severity"], "warning");
        assert_eq!(parsed["actions"][0]["tool"], "disk.clean");

        // Unknown HTML field and invalid titles are refused.
        assert!(
            cut_part(
                "notice",
                &json!({"severity": "info", "title": "Ok", "html": "<b>x</b>"}),
                0,
                10
            )
            .is_err()
        );
        assert!(
            cut_part(
                "notice",
                &json!({"severity": "info", "title": "   ", "body": ""}),
                0,
                10
            )
            .is_err()
        );

        let frame = json!({
            "title": "Build status",
            "subtitle": "main branch",
            "status": "ok",
            "sections": [
                {"kind": "key_value", "heading": "Info", "items": [{"label": "Commit", "value": "abc123"}]},
                {"kind": "list", "items": ["lint", "test"]},
                {"kind": "progress", "label": "Steps", "value": 2.0, "max": 2.0},
                {"kind": "markdown", "text": "All green."}
            ]
        });
        let parsed = cut_part("frame", &frame, 0, 10).unwrap();
        assert_eq!(parsed["kind"], "frame");
        assert_eq!(parsed["title"], "Build status");
        assert_eq!(parsed["sections"].as_array().unwrap().len(), 4);
        assert_eq!(parsed["actions"], json!([]));

        // Disallowed section kind and invalid progress bounds are refused.
        assert!(
            cut_part(
                "frame",
                &json!({"title": "Bad", "sections": [{"kind": "html", "body": "<p/>"}]}),
                0,
                10
            )
            .is_err()
        );
        assert!(
            cut_part(
                "frame",
                &json!({
                    "title": "Bad",
                    "sections": [{"kind": "progress", "label": "X", "value": 5.0, "max": 2.0}]
                }),
                0,
                10
            )
            .is_err()
        );
    }

    #[test]
    fn cut_part_handles_u64_max_offset_without_overflow() {
        let code = json!({"lines": ["a", "b"], "offset": u64::MAX});
        let part = cut_part("code", &code, 0, 10).unwrap();
        assert_eq!(part["offset"], json!(u64::MAX));
        assert_eq!(part["total"], json!(u64::MAX));
        assert_eq!(part["lines"], json!(["a", "b"]));

        let table = json!({
            "columns": ["c"],
            "rows": [{"cells": ["x"]}, {"cells": ["y"]}],
            "offset": u64::MAX,
        });
        let part = cut_part("table", &table, 0, 10).unwrap();
        assert_eq!(part["offset"], json!(u64::MAX));
        assert_eq!(part["total"], json!(u64::MAX));
        assert_eq!(part["rows"].as_array().unwrap().len(), 2);
    }

    struct TempSocket(PathBuf);

    impl TempSocket {
        fn bind(tag: &str) -> (TempSocket, std::os::unix::net::UnixListener) {
            let path = std::env::temp_dir().join(format!("s-{}-{tag}.sock", std::process::id()));
            let _ = std::fs::remove_file(&path);
            let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
            (TempSocket(path), listener)
        }
    }

    impl Drop for TempSocket {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    fn drain_http_request(stream: &std::os::unix::net::UnixStream) {
        let mut reader = BufReader::new(stream);
        let mut length = 0usize;
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 || line.trim_end().is_empty() {
                break;
            }
            if let Some((name, value)) = line.trim_end().split_once(':')
                && name.trim().eq_ignore_ascii_case("content-length")
            {
                length = value.trim().parse().unwrap_or(0);
            }
        }
        if length > 0 {
            let mut body = vec![0u8; length];
            let _ = reader.read_exact(&mut body);
        }
    }

    #[test]
    fn send_rejects_oversized_response_headers() {
        let (sock, listener) = TempSocket::bind("head");
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            drain_http_request(&stream);
            let pad = "a".repeat(MAX_HEAD + 1024);
            let _ = write!(stream, "HTTP/1.0 200 OK\r\nX-Pad: {pad}\r\n\r\n");
        });
        let link = Link::new(sock.0.clone());
        let err = link.send("GET", None, &[]).err().expect("oversized head");
        assert!(err.contains("too large"), "{err}");
        server.join().unwrap();
    }

    #[test]
    fn stream_aborts_on_oversized_sse_event_and_joins_multiline_data() {
        let (sock, listener) = TempSocket::bind("sse");
        let server = thread::spawn(move || {
            // 1. initialize
            {
                let (mut s1, _) = listener.accept().unwrap();
                drain_http_request(&s1);
                let init = json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "result": {"capabilities": {"resources": {"subscribe": true}}},
                })
                .to_string();
                write!(
                    s1,
                    "HTTP/1.0 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{init}",
                    init.len()
                )
                .unwrap();
            }
            // 2. notifications/initialized
            {
                let (mut s2, _) = listener.accept().unwrap();
                drain_http_request(&s2);
                write!(s2, "HTTP/1.0 202 Accepted\r\ncontent-length: 0\r\n\r\n").unwrap();
            }
            // 3. GET SSE: one valid multiline event, then an oversized event.
            {
                let (mut s3, _) = listener.accept().unwrap();
                drain_http_request(&s3);
                let big = "x".repeat(MAX_EVENT + 1024);
                let _ = write!(
                    s3,
                    "HTTP/1.0 200 OK\r\ncontent-type: text/event-stream\r\n\r\n\
                     data: {{\"method\":\"notifications/resources/updated\",\n\
                     data: \"params\":{{\"uri\":\"demo://one\"}}}}\n\n\
                     data: {big}\n\n"
                );
            }
        });
        let link = Link::new(sock.0.clone());
        let (tx, rx) = std::sync::mpsc::channel();
        link.stream("proj-1", 7, &tx);
        match rx.try_recv().unwrap() {
            Msg::SurfaceNews {
                id,
                generation,
                uri,
            } => {
                assert_eq!(id, "proj-1");
                assert_eq!(generation, 7);
                assert_eq!(uri.as_deref(), Some("demo://one"));
            }
            _ => panic!("expected SurfaceNews"),
        }
        server.join().unwrap();
    }

    #[test]
    fn session_recovers_after_transient_503() {
        let (sock, listener) = TempSocket::bind("503");
        let server = thread::spawn(move || {
            // 1. transient 503 on initialize
            {
                let (mut s1, _) = listener.accept().unwrap();
                drain_http_request(&s1);
                write!(
                    s1,
                    "HTTP/1.0 503 Service Unavailable\r\ncontent-length: 0\r\n\r\n"
                )
                .unwrap();
            }
            // 2. subsequent initialize succeeds
            {
                let (mut s2, _) = listener.accept().unwrap();
                drain_http_request(&s2);
                let init = json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "result": {"capabilities": {"resources": {"subscribe": true}}},
                })
                .to_string();
                write!(
                    s2,
                    "HTTP/1.0 200 OK\r\nmcp-session-id: s-42\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{init}",
                    init.len()
                )
                .unwrap();
            }
            // 3. notifications/initialized
            {
                let (mut s3, _) = listener.accept().unwrap();
                drain_http_request(&s3);
                write!(s3, "HTTP/1.0 202 Accepted\r\ncontent-length: 0\r\n\r\n").unwrap();
            }
        });
        let link = Link::new(sock.0.clone());
        let err = link.session().unwrap_err();
        assert!(err.contains("503"), "{err}");
        let (session_id, resources, subscribe) = link.session().unwrap();
        assert_eq!(session_id.as_deref(), Some("s-42"));
        assert!(resources);
        assert!(subscribe);
        server.join().unwrap();
    }
}
