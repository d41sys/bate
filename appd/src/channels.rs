//! Chat channels: a bot is messaged from Telegram or Discord. The service connects out from
//! this Mac (Telegram is asked what is new; Discord's gateway is held open), so nothing in
//! between relays the messages. All of it talks to the network, so none of it runs on the
//! service's one thread.

use crate::core::Msg;
use crate::paths;
use crate::sys::{self, log, now_ms};
use serde_json::{Value, json};
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::Sender;
use std::thread;
use std::time::{Duration, Instant};
use tungstenite::Message;
use tungstenite::stream::MaybeTlsStream;

pub const KINDS: [&str; 2] = ["telegram", "discord"];

const TELEGRAM: (&str, &str) = ("BATE_TELEGRAM_API", "https://api.telegram.org");
const DISCORD: (&str, &str) = ("BATE_DISCORD_API", "https://discord.com/api/v10");
/// Discord turns away clients that do not say what they are in this form.
const DISCORD_AGENT: &str = "DiscordBot (https://github.com/d41sys/bate, 0.1)";
/// Direct messages, and nothing else.
const DISCORD_INTENTS: u64 = 1 << 12;

/// How long Telegram may hold a request for news, in seconds.
const POLL_S: u64 = 25;
/// Updates asked for at a time; Telegram lets one be 256 KB at most.
const UPDATES: u64 = 10;
/// Most bytes read of any answer: more than `UPDATES` of them can be.
const MAX_ANSWER: u64 = 4 << 20;
/// Largest inbound attachment saved from a paired chat (10 MiB).
pub const MAX_ATTACHMENT: u64 = 10 << 20;
/// Most attachments taken from one chat message.
pub const MAX_ATTACHMENTS: usize = 4;
/// Most bytes read from a local on-device voice transcription.
const MAX_TRANSCRIPT: usize = 8 * 1024;
/// How long an on-device transcription may run before falling back to the raw audio file.
const TRANSCRIBE_TIMEOUT: Duration = Duration::from_secs(15);
/// How often a typing action is refreshed while a bot turn is running.
const TYPING_EVERY: Duration = Duration::from_secs(4);
/// Safety cap on any single typing-indicator loop.
const TYPING_CAP: Duration = Duration::from_secs(10 * 60);
/// A Telegram message older than this is not run: it was written while the service was
/// off, and whoever wrote it no longer waits. (Discord keeps none.)
const STALE_S: u64 = 120;
/// How long connecting to Discord's gateway, and its first word, may take.
const GATEWAY_WAIT: Duration = Duration::from_secs(30);
/// Messages on their way out.
static SENDING: AtomicUsize = AtomicUsize::new(0);

/// Whether so many messages are on their way out that one nobody waits for should not be
/// sent: every one is a thread and a request.
pub fn crowded() -> bool {
    SENDING.load(Ordering::SeqCst) >= 8
}

/// How long a code lets a chat in, and how many wrong guesses end it sooner.
pub const CODE_LIFE: Duration = Duration::from_secs(5 * 60);
pub const CODE_TRIES: u8 = 5;

/// The code the window shows; sent in a chat, it lets that chat in.
pub struct Code {
    pub code: String,
    pub until: Instant,
    pub tries: u8,
}

impl Code {
    pub fn new() -> Code {
        Code {
            code: crate::sys::pair_code(),
            until: Instant::now() + CODE_LIFE,
            tries: 0,
        }
    }
}

/// Where an inbound attachment comes from; downloaded only after `Core` confirms the chat is paired.
#[derive(Clone, Debug)]
pub enum AttachmentSource {
    TelegramFile(String),
    DiscordUrl(String),
}

/// Metadata for an attachment received in a chat message.
#[derive(Clone, Debug)]
pub struct Attachment {
    pub source: AttachmentSource,
    pub name: String,
    pub size: Option<u64>,
    pub voice: bool,
}

/// An attachment that passed bounds checks and was saved into the bot's `inbox/` directory.
#[derive(Clone, Debug)]
pub struct SavedAttachment {
    pub path: PathBuf,
    pub voice: bool,
    pub transcript: Option<String>,
}

/// What a channel's reader tells the service.
pub enum Note {
    /// Someone wrote to the bot. `chat` is where the answer goes; `name` is who wrote; `text`
    /// may be empty when only `attachments` were sent.
    Message {
        chat: String,
        name: String,
        text: String,
        attachments: Vec<Attachment>,
    },
    /// Someone pressed an inline approval button (`Allow once` or `Deny`) on a question card.
    Callback {
        chat: String,
        callback_id: String,
        callback_token: String,
        data: String,
    },
    /// The channel works (`None`), or why it does not.
    State(Option<String>),
}

/// Reads one bot's channel until `stop` is set.
struct Reader {
    bot: String,
    kind: &'static str,
    token: String,
    tx: Sender<Msg>,
    stop: Arc<AtomicBool>,
    /// The state last told to the service.
    told: Option<Option<String>>,
    failures: u32,
}

impl Reader {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    fn note(&self, note: Note) {
        let _ = self.tx.send(Msg::Channel {
            bot: self.bot.clone(),
            kind: self.kind,
            reader: self.stop.clone(),
            note,
        });
    }

    /// Tells the service how the channel is, when that has changed.
    fn state(&mut self, error: Option<String>) {
        self.failures = if error.is_some() {
            self.failures + 1
        } else {
            0
        };
        if self.told.as_ref() != Some(&error) {
            if let Some(e) = &error {
                log!("bot {}: {}: {e}", self.bot, self.kind);
            }
            self.note(Note::State(error.clone()));
            self.told = Some(error);
        }
    }

    /// Waits until the reader is stopped: there is nothing to try again.
    fn wait_for_stop(&self) {
        while !self.stopped() {
            thread::sleep(Duration::from_millis(200));
        }
    }

    /// Waits before the next try: a second after the first failure, a minute after many.
    fn pause(&self) {
        let wait = Duration::from_secs((1u64 << (self.failures.clamp(1, 7) - 1)).min(60));
        let until = Instant::now() + wait;
        while !self.stopped() && Instant::now() < until {
            thread::sleep(Duration::from_millis(200));
        }
    }
}

/// Starts reading `kind` for `bot`. Setting the flag it returns stops the reader; what it
/// still sends after that names the flag, so the service can tell.
pub fn start(bot: &str, kind: &'static str, token: &str, tx: Sender<Msg>) -> Arc<AtomicBool> {
    let stop = Arc::new(AtomicBool::new(false));
    let reader = Reader {
        bot: bot.to_owned(),
        kind,
        token: token.to_owned(),
        tx,
        stop: stop.clone(),
        told: None,
        failures: 0,
    };
    thread::spawn(move || match kind {
        "telegram" => telegram(reader),
        _ => discord(reader),
    });
    stop
}

fn api((variable, default): (&str, &str)) -> String {
    std::env::var(variable).unwrap_or_else(|_| default.to_owned())
}

fn agent(timeout: Duration) -> ureq::Agent {
    let config = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(timeout))
        // A redirect could carry the token to another host.
        .max_redirects(0)
        .build();
    ureq::Agent::new_with_config(config)
}

/// The JSON of an answer, or why there is none. The token is in Telegram's URLs, and so
/// could be in an error: it is taken out.
fn answer(
    result: Result<ureq::http::Response<ureq::Body>, ureq::Error>,
    token: &str,
) -> Result<Value, String> {
    let clean = |text: String| text.replace(token, "[removed]");
    let response = result.map_err(|e| clean(format!("no connection: {e}")))?;
    let status = response.status();
    let mut text = String::new();
    let mut body = response.into_body().into_reader().take(MAX_ANSWER);
    body.read_to_string(&mut text)
        .map_err(|e| clean(format!("no answer: {e}")))?;
    let json: Value = if text.trim().is_empty() && status.is_success() {
        json!({"ok": true})
    } else {
        serde_json::from_str(&text).unwrap_or(Value::Null)
    };
    if status.is_success() && !json.is_null() && json["ok"] != false {
        return Ok(json);
    }
    // Telegram says why in `description`, Discord in `message`.
    let why = json["description"].as_str().or(json["message"].as_str());
    Err(clean(format!("refused ({status}): {}", why.unwrap_or(""))))
}

fn telegram_attachments(message: &Value) -> Vec<Attachment> {
    let mut out = Vec::new();
    if let Some(photos) = message["photo"].as_array()
        && let Some(best) = photos
            .iter()
            .rev()
            .find(|p| p["file_size"].as_u64().is_none_or(|s| s <= MAX_ATTACHMENT))
            .or_else(|| photos.last())
        && let Some(id) = best["file_id"].as_str()
    {
        out.push(Attachment {
            source: AttachmentSource::TelegramFile(id.to_owned()),
            name: "photo.jpg".to_owned(),
            size: best["file_size"].as_u64(),
            voice: false,
        });
    }
    if let Some(doc) = message["document"].as_object()
        && let Some(id) = doc.get("file_id").and_then(Value::as_str)
    {
        out.push(Attachment {
            source: AttachmentSource::TelegramFile(id.to_owned()),
            name: doc
                .get("file_name")
                .and_then(Value::as_str)
                .unwrap_or("file")
                .to_owned(),
            size: doc.get("file_size").and_then(Value::as_u64),
            voice: false,
        });
    }
    if let Some(voice) = message["voice"].as_object()
        && let Some(id) = voice.get("file_id").and_then(Value::as_str)
    {
        out.push(Attachment {
            source: AttachmentSource::TelegramFile(id.to_owned()),
            name: "voice.ogg".to_owned(),
            size: voice.get("file_size").and_then(Value::as_u64),
            voice: true,
        });
    }
    if let Some(audio) = message["audio"].as_object()
        && let Some(id) = audio.get("file_id").and_then(Value::as_str)
    {
        out.push(Attachment {
            source: AttachmentSource::TelegramFile(id.to_owned()),
            name: audio
                .get("file_name")
                .and_then(Value::as_str)
                .unwrap_or("audio.mp3")
                .to_owned(),
            size: audio.get("file_size").and_then(Value::as_u64),
            voice: true,
        });
    }
    out.truncate(MAX_ATTACHMENTS);
    out
}

fn telegram(mut r: Reader) {
    let api = api(TELEGRAM);
    let agent = agent(Duration::from_secs(POLL_S + 15));
    let mut offset = 0;
    while !r.stopped() {
        let url = format!(
            "{api}/bot{}/getUpdates?timeout={POLL_S}&limit={UPDATES}&offset={offset}&allowed_updates=%5B%22message%22%2C%22callback_query%22%5D",
            r.token
        );
        let updates = match answer(agent.get(&url).call(), &r.token) {
            Ok(updates) => updates,
            Err(e) => {
                r.state(Some(e));
                r.pause();
                continue;
            }
        };
        r.state(None);
        for update in updates["result"].as_array().into_iter().flatten() {
            offset = update["update_id"].as_i64().map_or(offset, |id| id + 1);
            let message = &update["message"];
            let age_s =
                (now_ms() / 1000).saturating_sub(message["date"].as_u64().unwrap_or(u64::MAX));
            if let (Some(chat), Some("private"), true) = (
                message["chat"]["id"].as_i64(),
                message["chat"]["type"].as_str(),
                age_s <= STALE_S,
            ) {
                let text = message["text"]
                    .as_str()
                    .or_else(|| message["caption"].as_str())
                    .unwrap_or("");
                let from = &message["from"];
                let name = from["first_name"].as_str().or(from["username"].as_str());
                let attachments = telegram_attachments(message);
                r.note(Note::Message {
                    chat: chat.to_string(),
                    name: name.unwrap_or("someone").to_owned(),
                    text: text.to_owned(),
                    attachments,
                });
            }
            let cq = &update["callback_query"];
            if let (Some(callback_id), Some(data), Some(chat), Some("private")) = (
                cq["id"].as_str(),
                cq["data"].as_str(),
                cq["message"]["chat"]["id"].as_i64(),
                cq["message"]["chat"]["type"].as_str(),
            ) {
                r.note(Note::Callback {
                    chat: chat.to_string(),
                    callback_id: callback_id.to_owned(),
                    callback_token: String::new(),
                    data: data.to_owned(),
                });
            }
        }
    }
}

fn discord_attachments(data: &Value) -> Vec<Attachment> {
    let Some(items) = data["attachments"].as_array() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items.iter().take(MAX_ATTACHMENTS) {
        let Some(url) = item["url"].as_str() else {
            continue;
        };
        let name = item["filename"].as_str().unwrap_or("file").to_owned();
        let size = item["size"].as_u64();
        let voice = item["content_type"]
            .as_str()
            .is_some_and(|ct| ct.starts_with("audio/"));
        out.push(Attachment {
            source: AttachmentSource::DiscordUrl(url.to_owned()),
            name,
            size,
            voice,
        });
    }
    out
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct DiscordResumeState {
    session_id: String,
    resume_gateway_url: String,
    seq: u64,
}

fn scrub_token(text: String, token: &str) -> String {
    if token.is_empty() {
        text
    } else {
        text.replace(token, "[removed]")
    }
}

fn gateway_broke(e: tungstenite::Error, token: &str) -> String {
    scrub_token(format!("the gateway connection broke: {e}"), token)
}

fn is_loopback_host(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "localhost" | "[::1]")
}

fn is_loopback_api(api: &str) -> bool {
    let Ok(uri) = api.parse::<tungstenite::http::Uri>() else {
        return false;
    };
    matches!(uri.scheme_str(), Some("http" | "https")) && uri.host().is_some_and(is_loopback_host)
}

fn validate_resume_gateway_url(url: &str, allow_ws_loopback: bool) -> Option<String> {
    if url.is_empty()
        || url.chars().any(|c| c.is_control() || c.is_whitespace())
        || url.contains(['#', '\\'])
    {
        return None;
    }
    let uri: tungstenite::http::Uri = url.parse().ok()?;
    let authority = uri.authority()?;
    if authority.as_str().contains('@') {
        return None;
    }
    let host = authority.host();
    if host.is_empty() {
        return None;
    }
    match uri.scheme_str() {
        Some("wss") => Some(url.to_owned()),
        Some("ws") if allow_ws_loopback && is_loopback_host(host) => Some(url.to_owned()),
        _ => None,
    }
}

fn discord_gateway_uri(url: &str) -> Result<tungstenite::http::Uri, String> {
    let parsed: tungstenite::http::Uri = url
        .parse()
        .map_err(|e| format!("no connection to the gateway: {e}"))?;
    if parsed.query().is_some() {
        return Ok(parsed);
    }
    let has_path = url
        .split_once("://")
        .is_some_and(|(_, rest)| rest.contains('/'));
    let full = if has_path {
        format!("{url}?v=10&encoding=json")
    } else {
        format!("{url}/?v=10&encoding=json")
    };
    full.parse()
        .map_err(|e| format!("no connection to the gateway: {e}"))
}

fn discord_resume_payload(token: &str, state: &DiscordResumeState) -> Value {
    json!({
        "op": 6,
        "d": {
            "token": token,
            "session_id": state.session_id,
            "seq": state.seq,
        }
    })
}

/// Non-resumable Discord gateway close codes: auth/sharding/version/intents failures
/// (`4004`, `4010..=4014`), invalid sequence (`4007`), and timed-out session (`4009`).
fn should_clear_resume_on_close(code: u16) -> bool {
    matches!(code, 4004 | 4007 | 4009..=4014)
}

fn extract_ready_resume(
    d: &Value,
    fallback_url: &str,
    allow_ws_loopback: bool,
) -> Option<(String, String)> {
    let session_id = d["session_id"].as_str()?;
    if session_id.trim().is_empty() {
        return None;
    }
    let candidate = match d.get("resume_gateway_url") {
        Some(Value::String(url)) => url.as_str(),
        Some(Value::Null) | None => fallback_url,
        Some(_) => return None,
    };
    let resume_gateway_url = validate_resume_gateway_url(candidate, allow_ws_loopback)?;
    Some((session_id.to_owned(), resume_gateway_url))
}

fn connect_gateway(
    url: &str,
    token: &str,
) -> Result<tungstenite::WebSocket<MaybeTlsStream<TcpStream>>, String> {
    // Connected by hand, for the time limits `tungstenite::connect` does not set.
    let no_gateway = |e: &dyn std::fmt::Display| {
        scrub_token(format!("no connection to the gateway: {e}"), token)
    };
    let uri = discord_gateway_uri(url).map_err(|e| scrub_token(e, token))?;
    let port = uri.port_u16().unwrap_or(if uri.scheme_str() == Some("ws") {
        80
    } else {
        443
    });
    let host = uri.host().unwrap_or_default();
    let host = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host);
    let found = (host, port).to_socket_addrs();
    let address = found.map_err(|e| no_gateway(&e))?.next();
    let address = address.ok_or_else(|| no_gateway(&"its name names no address"))?;
    let stream = TcpStream::connect_timeout(&address, GATEWAY_WAIT).map_err(|e| no_gateway(&e))?;
    let _ = stream.set_read_timeout(Some(GATEWAY_WAIT));
    let _ = stream.set_write_timeout(Some(GATEWAY_WAIT));
    let (socket, _) = tungstenite::client_tls(uri, stream).map_err(|e| no_gateway(&e))?;
    Ok(socket)
}

fn discord(mut r: Reader) {
    let api = api(DISCORD);
    let agent = agent(Duration::from_secs(30));
    let mut resume: Option<DiscordResumeState> = None;
    while !r.stopped() {
        if let Err(e) = discord_session(&mut r, &api, &agent, &mut resume) {
            r.state(Some(e));
            r.pause();
        }
    }
}

/// One connection to Discord's gateway, for as long as it holds. Resumes the previous session
/// via opcode `6` (`RESUME`) when `resume` holds a valid session state; otherwise calls
/// `GET /gateway/bot` and sends opcode `2` (`IDENTIFY`).
fn discord_session(
    r: &mut Reader,
    api: &str,
    agent: &ureq::Agent,
    resume: &mut Option<DiscordResumeState>,
) -> Result<(), String> {
    let allow_ws_loopback = is_loopback_api(api);
    let (gateway_url, resuming) = if let Some(state) = resume.as_ref() {
        (state.resume_gateway_url.clone(), true)
    } else {
        let asked = agent
            .get(format!("{api}/gateway/bot"))
            .header("Authorization", format!("Bot {}", r.token))
            .header("User-Agent", DISCORD_AGENT)
            .call();
        let gateway = answer(asked, &r.token)?;
        let url = gateway["url"].as_str().ok_or("Discord named no gateway")?;
        (url.to_owned(), false)
    };
    let mut socket = match connect_gateway(&gateway_url, &r.token) {
        Ok(socket) => socket,
        Err(e) => {
            if resuming {
                *resume = None;
            }
            return Err(e);
        }
    };
    let connected = Instant::now();
    // Short waits for news, so that heartbeats go out and a stop is noticed.
    let wait = Some(Duration::from_secs(1));
    let _ = match socket.get_mut() {
        MaybeTlsStream::Plain(stream) => stream.set_read_timeout(wait),
        MaybeTlsStream::Rustls(stream) => stream.get_mut().set_read_timeout(wait),
        _ => Ok(()),
    };
    // How often the gateway wants a heartbeat, when the last went, and whether it was answered.
    let (mut every, mut last, mut answered) = (None, Instant::now(), true);
    let mut last_seq: Option<u64> = resume.as_ref().map(|s| s.seq);
    loop {
        if r.stopped() {
            let _ = socket.close(None);
            return Ok(());
        }
        if every.is_none() && connected.elapsed() >= GATEWAY_WAIT {
            if resuming {
                *resume = None;
            }
            return Err("the gateway did not say hello".into());
        }
        if every.is_some_and(|every| last.elapsed() >= every) {
            if !answered {
                return Err("the gateway stopped answering".into());
            }
            let beat = json!({"op": 1, "d": last_seq});
            socket
                .send(Message::text(beat.to_string()))
                .map_err(|e| gateway_broke(e, &r.token))?;
            (last, answered) = (Instant::now(), false);
        }
        let text = match socket.read() {
            Ok(Message::Text(text)) => text,
            Ok(Message::Close(frame)) => {
                let code = frame.as_ref().map_or(0, |f| u16::from(f.code));
                let reason = frame.map(|f| f.reason.to_string()).unwrap_or_default();
                let why = scrub_token(format!("the gateway closed: {code} {reason}"), &r.token);
                if should_clear_resume_on_close(code) || (resuming && every.is_none()) {
                    *resume = None;
                }
                // What this token is refused for it is refused for again, and Discord counts
                // the tries: none until the token is set anew.
                if matches!(code, 4004 | 4010..=4014) {
                    r.state(Some(why));
                    r.wait_for_stop();
                    return Ok(());
                }
                return Err(why);
            }
            Ok(_) => continue,
            Err(tungstenite::Error::Io(e))
                if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
            {
                continue;
            }
            Err(e) => {
                if resuming && every.is_none() {
                    *resume = None;
                }
                return Err(gateway_broke(e, &r.token));
            }
        };
        let event: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        if let Some(s) = event["s"].as_u64() {
            let next = last_seq.map_or(s, |prev| prev.max(s));
            last_seq = Some(next);
            if let Some(state) = resume.as_mut() {
                state.seq = state.seq.max(next);
            }
        }
        let data = &event["d"];
        match (event["op"].as_u64(), event["t"].as_str()) {
            // Hello: resume the previous session when available, otherwise identify.
            (Some(10), _) => {
                let interval = data["heartbeat_interval"].as_u64().unwrap_or(41_250);
                (every, last) = (Some(Duration::from_millis(interval)), Instant::now());
                let payload = if let Some(state) = resume.as_ref() {
                    discord_resume_payload(&r.token, state)
                } else {
                    json!({"op": 2, "d": {
                        "token": r.token,
                        "intents": DISCORD_INTENTS,
                        "properties": {"os": "macos", "browser": "bate", "device": "bate"},
                    }})
                };
                socket
                    .send(Message::text(payload.to_string()))
                    .map_err(|e| gateway_broke(e, &r.token))?;
            }
            (Some(11), _) => answered = true,
            // Asked for a heartbeat now.
            (Some(1), _) => {
                let beat = json!({"op": 1, "d": last_seq});
                socket
                    .send(Message::text(beat.to_string()))
                    .map_err(|e| gateway_broke(e, &r.token))?;
            }
            // Reconnect: retain resume state so the next connect sends opcode 6 (`RESUME`).
            (Some(7), _) => {
                let _ = socket.close(None);
                return Err("the gateway asked to reconnect".into());
            }
            // Invalid session: `d == true` is resumable; otherwise clear resume state.
            (Some(9), _) => {
                if data.as_bool() != Some(true) {
                    *resume = None;
                }
                let _ = socket.close(None);
                return Err("the gateway invalidated the session".into());
            }
            (Some(0), Some("READY")) => {
                r.state(None);
                if let Some(s) = event["s"].as_u64() {
                    last_seq = Some(s);
                }
                *resume = extract_ready_resume(data, &gateway_url, allow_ws_loopback).map(
                    |(session_id, resume_gateway_url)| DiscordResumeState {
                        session_id,
                        resume_gateway_url,
                        seq: last_seq.unwrap_or(0),
                    },
                );
            }
            (Some(0), Some("RESUMED")) => r.state(None),
            (Some(0), Some("MESSAGE_CREATE")) => {
                let author = &data["author"];
                // shortcut: direct messages only, as for Telegram; a bot's own are not news.
                if let (Some(chat), Some(text), true) = (
                    data["channel_id"].as_str(),
                    data["content"].as_str(),
                    data["guild_id"].is_null() && author["bot"] != true,
                ) {
                    let name = author["global_name"]
                        .as_str()
                        .or(author["username"].as_str());
                    r.note(Note::Message {
                        chat: chat.to_owned(),
                        name: name.unwrap_or("someone").to_owned(),
                        text: text.to_owned(),
                        attachments: discord_attachments(data),
                    });
                }
            }
            (Some(0), Some("INTERACTION_CREATE")) => {
                // Message component button press in a direct message only.
                if data["type"].as_u64() == Some(3)
                    && data["guild_id"].is_null()
                    && let (Some(chat), Some(callback_id), Some(callback_token), Some(custom_id)) = (
                        data["channel_id"].as_str(),
                        data["id"].as_str(),
                        data["token"].as_str(),
                        data["data"]["custom_id"].as_str(),
                    )
                {
                    r.note(Note::Callback {
                        chat: chat.to_owned(),
                        callback_id: callback_id.to_owned(),
                        callback_token: callback_token.to_owned(),
                        data: custom_id.to_owned(),
                    });
                }
            }
            _ => {}
        }
    }
}

/// Sends `text` to `chat`, in as many messages as it takes. Does not wait for it.
pub fn send(kind: &'static str, token: &str, chat: &str, text: &str) {
    let (token, chat) = (token.to_owned(), chat.to_owned());
    // shortcut: Telegram takes 4096 UTF-16 units and Discord 2000 characters; counting
    // characters with room to spare keeps every piece under both.
    let all: Vec<char> = text.chars().collect();
    let pieces: Vec<String> = all
        .chunks(1900)
        .map(|piece| piece.iter().collect())
        .collect();
    SENDING.fetch_add(1, Ordering::SeqCst);
    thread::spawn(move || {
        deliver(kind, &token, &chat, pieces);
        SENDING.fetch_sub(1, Ordering::SeqCst);
    });
}

/// Sends an interactive approval card with `Allow once` and `Deny` buttons only (never `Always`).
/// Never called for Secret prompts. Does not wait for the network.
pub fn send_question(kind: &'static str, token: &str, chat: &str, question_id: &str, text: &str) {
    let (token, chat, question_id) = (token.to_owned(), chat.to_owned(), question_id.to_owned());
    let mut piece: String = text.chars().take(1900).collect();
    if text.chars().count() > 1900 {
        piece.push('…');
    }
    SENDING.fetch_add(1, Ordering::SeqCst);
    thread::spawn(move || {
        let agent = agent(Duration::from_secs(30));
        let approve_id = format!("approve:{question_id}");
        let deny_id = format!("deny:{question_id}");
        let sent = if kind == "telegram" {
            let chat_id = chat.parse::<i64>().map_or(json!(chat), Value::from);
            agent
                .post(format!("{}/bot{token}/sendMessage", api(TELEGRAM)))
                .header("Content-Type", "application/json")
                .send(
                    json!({
                        "chat_id": chat_id,
                        "text": piece,
                        "reply_markup": {
                            "inline_keyboard": [[
                                {"text": "Allow once", "callback_data": approve_id},
                                {"text": "Deny", "callback_data": deny_id},
                            ]]
                        }
                    })
                    .to_string()
                    .as_bytes(),
                )
        } else {
            if !chat.bytes().all(|b| b.is_ascii_digit()) {
                SENDING.fetch_sub(1, Ordering::SeqCst);
                return;
            }
            agent
                .post(format!("{}/channels/{chat}/messages", api(DISCORD)))
                .header("Authorization", format!("Bot {token}"))
                .header("User-Agent", DISCORD_AGENT)
                .header("Content-Type", "application/json")
                .send(
                    json!({
                        "content": piece,
                        "components": [{
                            "type": 1,
                            "components": [
                                {"type": 2, "style": 3, "label": "Allow once", "custom_id": approve_id},
                                {"type": 2, "style": 4, "label": "Deny", "custom_id": deny_id},
                            ]
                        }]
                    })
                    .to_string()
                    .as_bytes(),
                )
        };
        if let Err(e) = answer(sent, &token) {
            log!("{kind}: an approval card was not sent: {e}");
        }
        SENDING.fetch_sub(1, Ordering::SeqCst);
    });
}

/// Acknowledges an inline button press (`answerCallbackQuery` for Telegram, interaction callback
/// for Discord). Does not wait for the network.
pub fn answer_callback(
    kind: &'static str,
    token: &str,
    callback_id: &str,
    callback_token: &str,
    note: &str,
) {
    let (token, callback_id, callback_token, note) = (
        token.to_owned(),
        callback_id.to_owned(),
        callback_token.to_owned(),
        note.to_owned(),
    );
    SENDING.fetch_add(1, Ordering::SeqCst);
    thread::spawn(move || {
        let agent = agent(Duration::from_secs(15));
        let sent = if kind == "telegram" {
            agent
                .post(format!("{}/bot{token}/answerCallbackQuery", api(TELEGRAM)))
                .header("Content-Type", "application/json")
                .send(
                    json!({"callback_query_id": callback_id, "text": note})
                        .to_string()
                        .as_bytes(),
                )
        } else {
            if !callback_id.bytes().all(|b| b.is_ascii_digit())
                || callback_token.is_empty()
                || callback_token.contains(['/', '?', '#', '\\'])
            {
                SENDING.fetch_sub(1, Ordering::SeqCst);
                return;
            }
            agent
                .post(format!(
                    "{}/interactions/{callback_id}/{callback_token}/callback",
                    api(DISCORD)
                ))
                .header("User-Agent", DISCORD_AGENT)
                .header("Content-Type", "application/json")
                .send(
                    json!({"type": 4, "data": {"content": note, "flags": 64}})
                        .to_string()
                        .as_bytes(),
                )
        };
        if let Err(e) = answer(sent, &token) {
            log!("{kind}: callback acknowledgement failed: {e}");
        }
        SENDING.fetch_sub(1, Ordering::SeqCst);
    });
}

/// Sends periodic typing indicators to `chat` until the returned flag is set to `true` (or the
/// safety cap elapses). Runs off `Core::run`.
pub fn start_typing(kind: &'static str, token: &str, chat: &str) -> Arc<AtomicBool> {
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    let (token, chat) = (token.to_owned(), chat.to_owned());
    thread::spawn(move || {
        let agent = agent(Duration::from_secs(10));
        let started = Instant::now();
        while !flag.load(Ordering::SeqCst) && started.elapsed() < TYPING_CAP {
            let sent = if kind == "telegram" {
                let chat_id = chat.parse::<i64>().map_or(json!(chat), Value::from);
                agent
                    .post(format!("{}/bot{token}/sendChatAction", api(TELEGRAM)))
                    .header("Content-Type", "application/json")
                    .send(
                        json!({"chat_id": chat_id, "action": "typing"})
                            .to_string()
                            .as_bytes(),
                    )
            } else {
                if !chat.bytes().all(|b| b.is_ascii_digit()) {
                    return;
                }
                agent
                    .post(format!("{}/channels/{chat}/typing", api(DISCORD)))
                    .header("Authorization", format!("Bot {token}"))
                    .header("User-Agent", DISCORD_AGENT)
                    .send(&[] as &[u8])
            };
            if let Err(e) = answer(sent, &token) {
                log!("{kind}: typing indicator failed: {e}");
                return;
            }
            let next = Instant::now() + TYPING_EVERY;
            while !flag.load(Ordering::SeqCst) && Instant::now() < next {
                thread::sleep(Duration::from_millis(200));
            }
        }
    });
    stop
}

/// Downloads bounded inbound attachments for a paired chat on a background thread, runs local-only
/// on-device transcription on voice notes, and delivers the result back to `Core` via
/// `Msg::ChannelAttachments`.
pub fn fetch_attachments(
    bot: String,
    kind: &'static str,
    token: String,
    chat: String,
    text: String,
    attachments: Vec<Attachment>,
    tx: Sender<Msg>,
) {
    thread::spawn(move || {
        let agent = agent(Duration::from_secs(30));
        let inbox = paths::bot_dir(&bot).join("inbox");
        let mut saved = Vec::new();
        let mut skipped = Vec::new();
        if let Err(e) = sys::create_private_dir(&inbox) {
            skipped.push(format!("could not prepare inbox folder: {e}"));
        } else {
            for att in attachments.into_iter().take(MAX_ATTACHMENTS) {
                let display_name = sanitize_name(&att.name);
                if att.size.is_some_and(|s| s > MAX_ATTACHMENT) {
                    skipped.push(format!("{display_name} is over 10 MB"));
                    continue;
                }
                let bytes = match download_attachment(&agent, &token, &att.source) {
                    Ok(bytes) => bytes,
                    Err(why) => {
                        skipped.push(format!("{display_name}: {why}"));
                        continue;
                    }
                };
                let filename = format!("{}-{display_name}", sys::random_hex(4));
                let path = inbox.join(&filename);
                match write_private(&path, &bytes) {
                    Ok(()) => {
                        let transcript = if att.voice {
                            transcribe_offline(&path)
                        } else {
                            None
                        };
                        saved.push(SavedAttachment {
                            path,
                            voice: att.voice,
                            transcript,
                        });
                    }
                    Err(e) => skipped.push(format!("{display_name}: could not save ({e})")),
                }
            }
        }
        let _ = tx.send(Msg::ChannelAttachments {
            bot,
            kind,
            chat,
            text,
            saved,
            skipped,
        });
    });
}

fn sanitize_name(raw: &str) -> String {
    let base = Path::new(raw)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("file");
    let cleaned: String = base
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        .take(80)
        .collect();
    let trimmed = cleaned.trim_start_matches('.');
    if trimmed.is_empty() {
        "file".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(bytes)
}

fn allowed_discord_url(url: &str) -> bool {
    if url.starts_with("https://cdn.discordapp.com/")
        || url.starts_with("https://media.discordapp.net/")
    {
        return true;
    }
    if let Ok(override_api) = std::env::var(DISCORD.0) {
        let origin = override_api.trim_end_matches('/');
        if !origin.is_empty() && url.starts_with(origin) {
            return true;
        }
    }
    false
}

fn download_attachment(
    agent: &ureq::Agent,
    token: &str,
    source: &AttachmentSource,
) -> Result<Vec<u8>, String> {
    let clean = |text: String| text.replace(token, "[removed]");
    let url = match source {
        AttachmentSource::TelegramFile(file_id) => {
            if file_id.is_empty() || file_id.contains(['/', '?', '#', '&', '\\']) {
                return Err("invalid file id".into());
            }
            let api = api(TELEGRAM);
            let meta = answer(
                agent
                    .get(format!("{api}/bot{token}/getFile?file_id={file_id}"))
                    .call(),
                token,
            )?;
            let file_path = meta["result"]["file_path"]
                .as_str()
                .ok_or("no file path returned")?;
            if file_path.is_empty()
                || file_path.starts_with('/')
                || file_path.contains("..")
                || file_path.contains(['?', '#', '\\'])
            {
                return Err("invalid file path".into());
            }
            format!("{api}/file/bot{token}/{file_path}")
        }
        AttachmentSource::DiscordUrl(url) => {
            if !allowed_discord_url(url) {
                return Err("attachment host not allowed".into());
            }
            url.clone()
        }
    };
    let response = agent
        .get(&url)
        .call()
        .map_err(|e| clean(format!("download failed: {e}")))?;
    if !response.status().is_success() {
        return Err(format!("refused ({})", response.status()));
    }
    let mut buf = Vec::new();
    response
        .into_body()
        .into_reader()
        .take(MAX_ATTACHMENT + 1)
        .read_to_end(&mut buf)
        .map_err(|e| clean(format!("read failed: {e}")))?;
    if buf.len() as u64 > MAX_ATTACHMENT {
        return Err("is over 10 MB".into());
    }
    Ok(buf)
}

/// Transcribes a voice note strictly on-device (never calls a cloud speech API).
/// Uses `BATE_TRANSCRIBE_CMD` when configured (for offline testing or custom local transcribers),
/// otherwise attempts macOS on-device `SFSpeechRecognizer` (`requiresOnDeviceRecognition = true`).
fn transcribe_offline(path: &Path) -> Option<String> {
    if let Ok(cmd) = std::env::var("BATE_TRANSCRIBE_CMD") {
        let trimmed = cmd.trim();
        if !trimmed.is_empty() {
            return run_bounded_transcriber(trimmed, &[path.to_string_lossy().as_ref()]);
        }
    }
    #[cfg(target_os = "macos")]
    {
        // Only runs strictly on-device when Speech recognition is already authorized on this Mac.
        // Never uploads audio to any network service.
        const SWIFT: &str = r#"
import Foundation
import Speech
guard CommandLine.arguments.count > 1 else { exit(2) }
guard SFSpeechRecognizer.authorizationStatus() == .authorized else { exit(3) }
guard let rec = SFSpeechRecognizer(), rec.isAvailable, rec.supportsOnDeviceRecognition else { exit(4) }
let url = URL(fileURLWithPath: CommandLine.arguments[1])
let req = SFSpeechURLRecognitionRequest(url: url)
req.requiresOnDeviceRecognition = true
let sem = DispatchSemaphore(value: 0)
var out: String? = nil
rec.recognitionTask(with: req) { res, err in
    if let r = res, r.isFinal {
        out = r.bestTranscription.formattedString
        sem.signal()
    } else if err != nil {
        sem.signal()
    }
}
_ = sem.wait(timeout: .now() + 12)
if let text = out, !text.isEmpty {
    print(text)
    exit(0)
}
exit(5)
"#;
        let path_arg = path.to_string_lossy().into_owned();
        if let Some(script) = write_temp_swift(SWIFT) {
            let result = run_bounded_transcriber(
                "/usr/bin/swift",
                &[script.to_string_lossy().as_ref(), &path_arg],
            );
            let _ = fs::remove_file(script);
            return result;
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn write_temp_swift(source: &str) -> Option<PathBuf> {
    let dir = paths::home().join("tmp");
    sys::create_private_dir(&dir).ok()?;
    let path = dir.join(format!("transcribe-{}.swift", sys::random_hex(4)));
    write_private(&path, source.as_bytes()).ok()?;
    Some(path)
}

fn run_bounded_transcriber(program: &str, args: &[&str]) -> Option<String> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = (&mut stdout)
            .take(MAX_TRANSCRIPT as u64)
            .read_to_end(&mut buf);
        buf
    });
    let deadline = Instant::now() + TRANSCRIBE_TIMEOUT;
    let ok = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };
    let bytes = reader.join().ok().unwrap_or_default();
    if !ok {
        return None;
    }
    let text = String::from_utf8_lossy(&bytes).trim().to_owned();
    if text.is_empty() { None } else { Some(text) }
}

fn deliver(kind: &str, token: &str, chat: &str, pieces: Vec<String>) {
    {
        let agent = agent(Duration::from_secs(30));
        for (n, piece) in pieces.into_iter().enumerate() {
            // Both let a bot write about once a second to one chat.
            if n > 0 {
                thread::sleep(Duration::from_secs(1));
            }
            let sent = if kind == "telegram" {
                let chat_id = chat.parse::<i64>().map_or(json!(chat), Value::from);
                agent
                    .post(format!("{}/bot{token}/sendMessage", api(TELEGRAM)))
                    .header("Content-Type", "application/json")
                    .send(
                        json!({"chat_id": chat_id, "text": piece})
                            .to_string()
                            .as_bytes(),
                    )
            } else {
                // The chat's id becomes part of the address: digits or nothing.
                if !chat.bytes().all(|b| b.is_ascii_digit()) {
                    return;
                }
                agent
                    .post(format!("{}/channels/{chat}/messages", api(DISCORD)))
                    .header("Authorization", format!("Bot {token}"))
                    .header("User-Agent", DISCORD_AGENT)
                    .header("Content-Type", "application/json")
                    .send(json!({"content": piece}).to_string().as_bytes())
            };
            if let Err(e) = answer(sent, token) {
                log!("{kind}: a message was not sent: {e}");
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::sync::mpsc;
    use tungstenite::protocol::CloseFrame;

    fn synthetic_token() -> String {
        ["synthetic", "discord", "gateway", "test"].join("-")
    }

    fn test_reader(token: &str) -> (Reader, mpsc::Receiver<Msg>) {
        let (tx, rx) = mpsc::channel();
        let reader = Reader {
            bot: "bot-test".to_owned(),
            kind: "discord",
            token: token.to_owned(),
            tx,
            stop: Arc::new(AtomicBool::new(false)),
            told: None,
            failures: 0,
        };
        (reader, rx)
    }

    fn ws_send(ws: &mut tungstenite::WebSocket<TcpStream>, payload: &Value) {
        ws.send(Message::text(payload.to_string())).unwrap();
    }

    fn ws_read_json(ws: &mut tungstenite::WebSocket<TcpStream>) -> Value {
        match ws.read().unwrap() {
            Message::Text(text) => serde_json::from_str(&text).unwrap(),
            other => panic!("expected text frame, got {other:?}"),
        }
    }

    #[test]
    fn validate_resume_gateway_url_enforces_scheme_and_loopback() {
        assert_eq!(
            validate_resume_gateway_url("wss://gateway-us-east1-d.discord.gg", false).as_deref(),
            Some("wss://gateway-us-east1-d.discord.gg")
        );
        assert_eq!(
            validate_resume_gateway_url("wss://gateway.discord.gg/?v=10&encoding=json", false)
                .as_deref(),
            Some("wss://gateway.discord.gg/?v=10&encoding=json")
        );
        // Plain ws:// is always rejected in production mode.
        assert_eq!(
            validate_resume_gateway_url("ws://127.0.0.1:12345", false),
            None
        );
        assert_eq!(
            validate_resume_gateway_url("ws://localhost:12345", false),
            None
        );
        // Loopback ws:// is allowed only when test loopback mode is enabled.
        assert_eq!(
            validate_resume_gateway_url("ws://127.0.0.1:12345", true).as_deref(),
            Some("ws://127.0.0.1:12345")
        );
        assert_eq!(
            validate_resume_gateway_url("ws://localhost:12345/?v=10&encoding=json", true)
                .as_deref(),
            Some("ws://localhost:12345/?v=10&encoding=json")
        );
        // Non-loopback ws:// remains rejected even in loopback mode.
        assert_eq!(
            validate_resume_gateway_url("ws://example.com:12345", true),
            None
        );
        assert_eq!(
            validate_resume_gateway_url("ws://127.0.0.1.example.com:12345", true),
            None
        );
        // Non-WebSocket schemes, userinfo, whitespace, control characters, and empty hosts are rejected.
        for bad in [
            "",
            "wss://",
            "wss:///path",
            "http://127.0.0.1:12345",
            "https://gateway.discord.gg",
            "javascript:alert(1)",
            "wss://user:pass@gateway.discord.gg",
            "wss://user@gateway.discord.gg",
            "ws://127.0.0.1@example.com:12345",
            "wss://gateway.discord.gg/a b",
            "wss://gateway.discord.gg\r\n",
            "wss://gateway.discord.gg#frag",
        ] {
            assert_eq!(
                validate_resume_gateway_url(bad, true),
                None,
                "expected rejection for {bad:?}"
            );
        }
    }

    #[test]
    fn discord_gateway_uri_appends_query_only_when_missing() {
        let bare = discord_gateway_uri("wss://gateway.discord.gg").unwrap();
        assert_eq!(
            bare.to_string(),
            "wss://gateway.discord.gg/?v=10&encoding=json"
        );

        let slash = discord_gateway_uri("wss://gateway.discord.gg/").unwrap();
        assert_eq!(
            slash.to_string(),
            "wss://gateway.discord.gg/?v=10&encoding=json"
        );

        let existing = discord_gateway_uri("wss://gateway.discord.gg/?v=10&encoding=json").unwrap();
        assert_eq!(
            existing.to_string(),
            "wss://gateway.discord.gg/?v=10&encoding=json"
        );
    }

    #[test]
    fn discord_resume_payload_matches_opcode_6_shape() {
        let token = synthetic_token();
        let state = DiscordResumeState {
            session_id: "sess-42".to_owned(),
            resume_gateway_url: "wss://gateway-us-east1-d.discord.gg".to_owned(),
            seq: 99,
        };
        assert_eq!(
            discord_resume_payload(&token, &state),
            json!({
                "op": 6,
                "d": {
                    "token": token,
                    "session_id": "sess-42",
                    "seq": 99,
                }
            })
        );
        assert!(!format!("{state:?}").contains(&token));
    }

    #[test]
    fn extract_ready_resume_handles_explicit_fallback_and_invalid_urls() {
        let explicit = json!({
            "session_id": "sess-1",
            "resume_gateway_url": "wss://gateway-us-east1-d.discord.gg",
        });
        assert_eq!(
            extract_ready_resume(&explicit, "wss://gateway.discord.gg", false),
            Some((
                "sess-1".to_owned(),
                "wss://gateway-us-east1-d.discord.gg".to_owned(),
            ))
        );

        let missing_url = json!({"session_id": "sess-2"});
        assert_eq!(
            extract_ready_resume(&missing_url, "wss://gateway.discord.gg", false),
            Some(("sess-2".to_owned(), "wss://gateway.discord.gg".to_owned()))
        );

        let null_url = json!({"session_id": "sess-3", "resume_gateway_url": null});
        assert_eq!(
            extract_ready_resume(&null_url, "ws://127.0.0.1:8080", true),
            Some(("sess-3".to_owned(), "ws://127.0.0.1:8080".to_owned()))
        );

        assert_eq!(
            extract_ready_resume(&json!({}), "wss://gateway.discord.gg", false),
            None
        );
        assert_eq!(
            extract_ready_resume(
                &json!({"session_id": "   ", "resume_gateway_url": "wss://gateway.discord.gg"}),
                "wss://gateway.discord.gg",
                false
            ),
            None
        );
        assert_eq!(
            extract_ready_resume(
                &json!({"session_id": "sess-bad", "resume_gateway_url": "http://example.com"}),
                "wss://gateway.discord.gg",
                false
            ),
            None
        );
        assert_eq!(
            extract_ready_resume(
                &json!({"session_id": "sess-ws", "resume_gateway_url": "ws://127.0.0.1:8080"}),
                "wss://gateway.discord.gg",
                false
            ),
            None
        );
    }

    #[test]
    fn should_clear_resume_on_close_classifies_discord_codes() {
        for clear in [4004, 4007, 4009, 4010, 4011, 4012, 4013, 4014] {
            assert!(
                should_clear_resume_on_close(clear),
                "expected code {clear} to clear resume state"
            );
        }
        for keep in [0, 1000, 1001, 1006, 4000, 4001, 4002, 4003, 4005, 4008] {
            assert!(
                !should_clear_resume_on_close(keep),
                "expected code {keep} to preserve resume state"
            );
        }
    }

    #[test]
    fn discord_session_lifecycle_identify_resume_and_invalid_session_fallback() {
        let token = synthetic_token();
        let api_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let initial_ws_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let resume_ws_listener = TcpListener::bind("127.0.0.1:0").unwrap();

        let api_base = format!("http://{}", api_listener.local_addr().unwrap());
        let initial_ws_url = format!("ws://{}", initial_ws_listener.local_addr().unwrap());
        let resume_ws_url = format!("ws://{}", resume_ws_listener.local_addr().unwrap());

        let api_hits = Arc::new(AtomicUsize::new(0));
        let hits_for_server = api_hits.clone();
        let initial_url_for_api = initial_ws_url.clone();
        let api_server = thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = api_listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut first = String::new();
                reader.read_line(&mut first).unwrap();
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if line == "\r\n" || line.is_empty() {
                        break;
                    }
                }
                if first.starts_with("GET /gateway/bot ") {
                    hits_for_server.fetch_add(1, Ordering::SeqCst);
                }
                let body = json!({"url": initial_url_for_api, "shards": 1}).to_string();
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
                stream.flush().unwrap();
            }
        });

        let resume_url_for_initial = resume_ws_url.clone();
        let initial_server = thread::spawn(move || {
            // Connection 1: IDENTIFY -> READY -> dispatch (s=42) -> RECONNECT (op 7).
            let (stream1, _) = initial_ws_listener.accept().unwrap();
            stream1
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut ws1 = tungstenite::accept(stream1).unwrap();
            ws_send(
                &mut ws1,
                &json!({"op": 10, "d": {"heartbeat_interval": 60_000}}),
            );
            let first_frame = ws_read_json(&mut ws1);
            ws_send(
                &mut ws1,
                &json!({
                    "op": 0,
                    "t": "READY",
                    "s": 1,
                    "d": {
                        "session_id": "sess-alpha",
                        "resume_gateway_url": resume_url_for_initial,
                    }
                }),
            );
            ws_send(
                &mut ws1,
                &json!({
                    "op": 0,
                    "t": "MESSAGE_CREATE",
                    "s": 42,
                    "d": {
                        "channel_id": "999",
                        "content": "hi",
                        "guild_id": null,
                        "author": {"id": "1", "username": "alice", "bot": false}
                    }
                }),
            );
            ws_send(&mut ws1, &json!({"op": 7, "d": null}));
            while ws1.read().is_ok() {}

            // Connection 3: fresh IDENTIFY after INVALID_SESSION(false).
            let (stream3, _) = initial_ws_listener.accept().unwrap();
            stream3
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut ws3 = tungstenite::accept(stream3).unwrap();
            ws_send(
                &mut ws3,
                &json!({"op": 10, "d": {"heartbeat_interval": 60_000}}),
            );
            let third_frame = ws_read_json(&mut ws3);
            ws_send(
                &mut ws3,
                &json!({
                    "op": 0,
                    "t": "READY",
                    "s": 1,
                    "d": {
                        "session_id": "sess-beta",
                        "resume_gateway_url": resume_url_for_initial,
                    }
                }),
            );
            let _ = ws3.close(Some(CloseFrame {
                code: 1000u16.into(),
                reason: "done".into(),
            }));
            let _ = ws3.flush();
            while ws3.read().is_ok() {}

            (first_frame, third_frame)
        });

        let resume_server = thread::spawn(move || {
            // Connection 2: RESUME (op 6) on resume_gateway_url -> INVALID_SESSION (op 9, d: false).
            let (stream2, _) = resume_ws_listener.accept().unwrap();
            stream2
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut ws2 = tungstenite::accept(stream2).unwrap();
            ws_send(
                &mut ws2,
                &json!({"op": 10, "d": {"heartbeat_interval": 60_000}}),
            );
            let resume_frame = ws_read_json(&mut ws2);
            ws_send(&mut ws2, &json!({"op": 9, "d": false}));
            while ws2.read().is_ok() {}
            resume_frame
        });

        let (mut reader, rx) = test_reader(&token);
        let http = agent(Duration::from_secs(5));
        let mut resume = None;

        // 1. Initial session: IDENTIFY -> READY -> dispatch s:42 -> RECONNECT (keeps resume state).
        let err1 = discord_session(&mut reader, &api_base, &http, &mut resume).unwrap_err();
        assert!(!err1.contains(&token));
        assert_eq!(api_hits.load(Ordering::SeqCst), 1);
        assert_eq!(
            resume,
            Some(DiscordResumeState {
                session_id: "sess-alpha".to_owned(),
                resume_gateway_url: resume_ws_url.clone(),
                seq: 42,
            })
        );

        // 2. Reconnect: dials resume_gateway_url (no /gateway/bot call) -> RESUME -> INVALID_SESSION(false).
        let err2 = discord_session(&mut reader, &api_base, &http, &mut resume).unwrap_err();
        assert!(!err2.contains(&token));
        assert_eq!(api_hits.load(Ordering::SeqCst), 1);
        assert_eq!(resume, None);

        // 3. Third connect: calls /gateway/bot and sends fresh IDENTIFY.
        let err3 = discord_session(&mut reader, &api_base, &http, &mut resume).unwrap_err();
        assert!(!err3.contains(&token));
        assert_eq!(api_hits.load(Ordering::SeqCst), 2);
        assert_eq!(
            resume,
            Some(DiscordResumeState {
                session_id: "sess-beta".to_owned(),
                resume_gateway_url: resume_ws_url,
                seq: 1,
            })
        );

        api_server.join().unwrap();
        let (first_frame, third_frame) = initial_server.join().unwrap();
        let second_frame = resume_server.join().unwrap();

        assert_eq!(first_frame["op"], 2);
        assert_eq!(first_frame["d"]["token"], token);
        assert_eq!(second_frame["op"], 6);
        assert_eq!(second_frame["d"]["token"], token);
        assert_eq!(second_frame["d"]["session_id"], "sess-alpha");
        assert_eq!(second_frame["d"]["seq"], 42);
        assert_eq!(third_frame["op"], 2);
        assert_eq!(third_frame["d"]["token"], token);

        let saw_message = rx.try_iter().any(|msg| {
            matches!(
                msg,
                Msg::Channel {
                    note: Note::Message { chat, text, .. },
                    ..
                } if chat == "999" && text == "hi"
            )
        });
        assert!(saw_message);
    }

    #[test]
    fn discord_session_handles_resumable_invalid_session_4007_close_and_dead_resume_host() {
        let token = synthetic_token();
        let resume_ws_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let resume_ws_url = format!("ws://{}", resume_ws_listener.local_addr().unwrap());

        let server = thread::spawn(move || {
            // Connection 1: INVALID_SESSION with d: true (resumable).
            let (stream1, _) = resume_ws_listener.accept().unwrap();
            stream1
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut ws1 = tungstenite::accept(stream1).unwrap();
            ws_send(
                &mut ws1,
                &json!({"op": 10, "d": {"heartbeat_interval": 60_000}}),
            );
            let frame1 = ws_read_json(&mut ws1);
            ws_send(&mut ws1, &json!({"op": 9, "d": true}));
            while ws1.read().is_ok() {}

            // Connection 2: RESUMED clears channel error, then close 4007 clears resume state.
            let (stream2, _) = resume_ws_listener.accept().unwrap();
            stream2
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut ws2 = tungstenite::accept(stream2).unwrap();
            ws_send(
                &mut ws2,
                &json!({"op": 10, "d": {"heartbeat_interval": 60_000}}),
            );
            let frame2 = ws_read_json(&mut ws2);
            ws_send(&mut ws2, &json!({"op": 0, "t": "RESUMED", "s": 8, "d": {}}));
            let _ = ws2.close(Some(CloseFrame {
                code: 4007u16.into(),
                reason: "invalid seq".into(),
            }));
            let _ = ws2.flush();
            while ws2.read().is_ok() {}

            (frame1, frame2)
        });

        let (mut reader, _rx) = test_reader(&token);
        let http = agent(Duration::from_secs(5));
        let api_base = "http://127.0.0.1:9";
        let initial_state = DiscordResumeState {
            session_id: "sess-resumable".to_owned(),
            resume_gateway_url: resume_ws_url,
            seq: 7,
        };
        let mut resume = Some(initial_state.clone());

        // 1. INVALID_SESSION(true) keeps resume state intact.
        let _ = discord_session(&mut reader, api_base, &http, &mut resume).unwrap_err();
        assert_eq!(resume, Some(initial_state));

        // 2. RESUMED clears prior error state; subsequent close 4007 clears resume state.
        reader.state(Some("prior disconnect".into()));
        let _ = discord_session(&mut reader, api_base, &http, &mut resume).unwrap_err();
        assert_eq!(reader.told, Some(None));
        assert_eq!(reader.failures, 0);
        assert_eq!(resume, None);

        let (frame1, frame2) = server.join().unwrap();
        assert_eq!(frame1["op"], 6);
        assert_eq!(frame1["d"]["seq"], 7);
        assert_eq!(frame2["op"], 6);
        assert_eq!(frame2["d"]["seq"], 7);

        // 3. Dialing a dead resume host clears resume state so next retry fetches /gateway/bot.
        let dead_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let dead_addr = dead_listener.local_addr().unwrap();
        drop(dead_listener);
        let mut dead_resume = Some(DiscordResumeState {
            session_id: "sess-dead".to_owned(),
            resume_gateway_url: format!("ws://{dead_addr}"),
            seq: 11,
        });
        let err = discord_session(&mut reader, api_base, &http, &mut dead_resume).unwrap_err();
        assert!(!err.contains(&token));
        assert_eq!(dead_resume, None);
    }
}
