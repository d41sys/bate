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
use std::os::unix::process::CommandExt;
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

/// The JSON of an answer, or why there is none. The secret token is in Telegram's URLs and
/// Discord's interaction callback URLs, and so could be in an error: it is taken out.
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

fn discord(mut r: Reader) {
    let api = api(DISCORD);
    let agent = agent(Duration::from_secs(30));
    while !r.stopped() {
        if let Err(e) = discord_session(&mut r, &api, &agent) {
            r.state(Some(e));
            r.pause();
        }
    }
}

/// One connection to Discord's gateway, for as long as it holds.
// shortcut: a broken connection starts a new session rather than resuming the old one, so
// what was written in the seconds between is lost. Resume when that is missed.
fn discord_session(r: &mut Reader, api: &str, agent: &ureq::Agent) -> Result<(), String> {
    let asked = agent
        .get(format!("{api}/gateway/bot"))
        .header("Authorization", format!("Bot {}", r.token))
        .header("User-Agent", DISCORD_AGENT)
        .call();
    let gateway = answer(asked, &r.token)?;
    let url = gateway["url"].as_str().ok_or("Discord named no gateway")?;
    // Connected by hand, for the time limits `tungstenite::connect` does not set.
    let no_gateway = |e: &dyn std::fmt::Display| format!("no connection to the gateway: {e}");
    let uri: tungstenite::http::Uri = format!("{url}/?v=10&encoding=json")
        .parse()
        .map_err(|e| no_gateway(&e))?;
    let port = uri.port_u16();
    let port = port.unwrap_or(if uri.scheme_str() == Some("ws") {
        80
    } else {
        443
    });
    let found = (uri.host().unwrap_or_default(), port).to_socket_addrs();
    let address = found.map_err(|e| no_gateway(&e))?.next();
    let address = address.ok_or_else(|| no_gateway(&"its name names no address"))?;
    let stream = TcpStream::connect_timeout(&address, GATEWAY_WAIT).map_err(|e| no_gateway(&e))?;
    let _ = stream.set_read_timeout(Some(GATEWAY_WAIT));
    let _ = stream.set_write_timeout(Some(GATEWAY_WAIT));
    let (mut socket, _) = tungstenite::client_tls(uri, stream).map_err(|e| no_gateway(&e))?;
    let connected = Instant::now();
    // Short waits for news, so that heartbeats go out and a stop is noticed.
    let wait = Some(Duration::from_secs(1));
    let _ = match socket.get_mut() {
        MaybeTlsStream::Plain(stream) => stream.set_read_timeout(wait),
        MaybeTlsStream::Rustls(stream) => stream.get_mut().set_read_timeout(wait),
        _ => Ok(()),
    };
    let broke = |e: tungstenite::Error| format!("the gateway connection broke: {e}");
    // How often the gateway wants a heartbeat, when the last went, and whether it was answered.
    let (mut every, mut last, mut answered) = (None, Instant::now(), true);
    let mut sequence = Value::Null;
    loop {
        if r.stopped() {
            let _ = socket.close(None);
            return Ok(());
        }
        if every.is_none() && connected.elapsed() >= GATEWAY_WAIT {
            return Err("the gateway did not say hello".into());
        }
        if every.is_some_and(|every| last.elapsed() >= every) {
            if !answered {
                return Err("the gateway stopped answering".into());
            }
            let beat = json!({"op": 1, "d": sequence});
            socket
                .send(Message::text(beat.to_string()))
                .map_err(broke)?;
            (last, answered) = (Instant::now(), false);
        }
        let text = match socket.read() {
            Ok(Message::Text(text)) => text,
            Ok(Message::Close(frame)) => {
                let code = frame.as_ref().map_or(0, |f| u16::from(f.code));
                let reason = frame.map(|f| f.reason.to_string()).unwrap_or_default();
                let why = format!("the gateway closed: {code} {reason}");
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
            Err(e) => return Err(broke(e)),
        };
        let event: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        if !event["s"].is_null() {
            sequence = event["s"].clone();
        }
        let data = &event["d"];
        match (event["op"].as_u64(), event["t"].as_str()) {
            // Hello: say who this is.
            (Some(10), _) => {
                let interval = data["heartbeat_interval"].as_u64().unwrap_or(41_250);
                (every, last) = (Some(Duration::from_millis(interval)), Instant::now());
                let identify = json!({"op": 2, "d": {
                    "token": r.token,
                    "intents": DISCORD_INTENTS,
                    "properties": {"os": "macos", "browser": "bate", "device": "bate"},
                }});
                socket
                    .send(Message::text(identify.to_string()))
                    .map_err(broke)?;
            }
            (Some(11), _) => answered = true,
            // Asked for a heartbeat now.
            (Some(1), _) => {
                let beat = json!({"op": 1, "d": sequence});
                socket
                    .send(Message::text(beat.to_string()))
                    .map_err(broke)?;
            }
            (Some(7 | 9), _) => return Err("the gateway asked for a new connection".into()),
            (Some(0), Some("READY")) => r.state(None),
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
        let base_api = if kind == "telegram" {
            api(TELEGRAM)
        } else {
            api(DISCORD)
        };
        if let Some(Err(e)) = post_callback(
            kind,
            &base_api,
            &token,
            &callback_id,
            &callback_token,
            &note,
        ) {
            log!("{kind}: callback acknowledgement failed: {e}");
        }
        SENDING.fetch_sub(1, Ordering::SeqCst);
    });
}

fn post_callback(
    kind: &str,
    base_api: &str,
    token: &str,
    callback_id: &str,
    callback_token: &str,
    note: &str,
) -> Option<Result<Value, String>> {
    let agent = agent(Duration::from_secs(15));
    if kind == "telegram" {
        let sent = agent
            .post(format!("{base_api}/bot{token}/answerCallbackQuery"))
            .header("Content-Type", "application/json")
            .send(
                json!({"callback_query_id": callback_id, "text": note})
                    .to_string()
                    .as_bytes(),
            );
        Some(answer(sent, token))
    } else {
        if !callback_id.bytes().all(|b| b.is_ascii_digit())
            || callback_token.is_empty()
            || callback_token.contains(['/', '?', '#', '\\'])
        {
            return None;
        }
        let sent = agent
            .post(format!(
                "{base_api}/interactions/{callback_id}/{callback_token}/callback"
            ))
            .header("User-Agent", DISCORD_AGENT)
            .header("Content-Type", "application/json")
            .send(
                json!({"type": 4, "data": {"content": note, "flags": 64}})
                    .to_string()
                    .as_bytes(),
            );
        Some(answer(sent, callback_token))
    }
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
        let mut saved = Vec::new();
        let mut skipped = Vec::new();
        match crate::memory::made(&bot, "inbox") {
            Err(e) => skipped.push(format!("could not prepare inbox folder: {e}")),
            Ok(inbox) => {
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
                    match save_inbox_file(&bot, &inbox, &filename, &bytes) {
                        Ok(path) => {
                            let transcript = if att.voice {
                                transcribe_voice_bytes(&display_name, &bytes)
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

fn save_inbox_file(
    bot: &str,
    inbox: &sys::Dir,
    filename: &str,
    bytes: &[u8],
) -> std::io::Result<PathBuf> {
    let mut out = inbox.create(filename)?;
    if let Err(e) = out.write_all(bytes) {
        // A partial file must not keep the name.
        let _ = inbox.remove(filename);
        return Err(e);
    }
    Ok(paths::bot_dir(bot).join("inbox").join(filename))
}

/// Removes a temporary file when dropped so transcription scratch files never linger.
struct TempFile(PathBuf);

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Copies voice bytes to a service-private `0600` temp file under `$APPD_HOME/tmp` before
/// running local transcription, so a bot cannot swap its `inbox/` file before `/usr/bin/swift`
/// reads it.
fn transcribe_voice_bytes(display_name: &str, bytes: &[u8]) -> Option<String> {
    let dir = paths::home().join("tmp");
    sys::create_private_dir(&dir).ok()?;
    let tmp_path = dir.join(format!("voice-{}-{display_name}", sys::random_hex(8)));
    write_private(&tmp_path, bytes).ok()?;
    let guard = TempFile(tmp_path);
    transcribe_offline(&guard.0)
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
    if let Err(e) = file.write_all(bytes) {
        let _ = fs::remove_file(path);
        return Err(e);
    }
    Ok(())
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
            let guard = TempFile(script);
            return run_bounded_transcriber(
                "/usr/bin/swift",
                &[guard.0.to_string_lossy().as_ref(), &path_arg],
            );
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
    run_bounded_transcriber_with_timeout(program, args, TRANSCRIBE_TIMEOUT)
}

fn run_bounded_transcriber_with_timeout(
    program: &str,
    args: &[&str],
    timeout: Duration,
) -> Option<String> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0);
    let mut child = {
        let _spawning = sys::SPAWN.lock().unwrap_or_else(|e| e.into_inner());
        cmd.spawn().ok()?
    };
    let mut stdout = child.stdout.take()?;
    let reader = thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = (&mut stdout)
            .take(MAX_TRANSCRIPT as u64)
            .read_to_end(&mut buf);
        buf
    });
    let deadline = Instant::now() + timeout;
    let ok = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(50)),
            _ => {
                // SAFETY: `child` was spawned with `process_group(0)` and has not been reaped,
                // so its pid is its own process group id.
                unsafe { libc::killpg(child.id() as i32, libc::SIGKILL) };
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
    use std::os::unix::fs::PermissionsExt;

    struct TempDir(PathBuf);

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn temp_dir(label: &str) -> TempDir {
        let path = std::env::temp_dir().join(format!(
            "bate-channels-{label}-{}-{}",
            std::process::id(),
            sys::random_hex(4)
        ));
        fs::create_dir_all(&path).unwrap();
        TempDir(fs::canonicalize(&path).unwrap())
    }

    #[test]
    fn symlinked_inbox_is_refused_without_writing_or_chmodding_target() {
        let root = temp_dir("inbox-symlink");
        let bot_dir = root.0.join("bots").join("b1");
        let outside = root.0.join("outside");
        fs::create_dir_all(&bot_dir).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::set_permissions(&outside, fs::Permissions::from_mode(0o755)).unwrap();
        std::os::unix::fs::symlink(&outside, bot_dir.join("inbox")).unwrap();

        // Passing an absolute bot path makes `paths::bot_dir` resolve to `bot_dir`
        // without mutating process-global `$APPD_HOME`.
        let bot_arg = bot_dir.to_str().unwrap();
        let err = crate::memory::made(bot_arg, "inbox")
            .err()
            .expect("symlinked inbox must be refused");
        assert!(
            err.to_string().contains("not a folder"),
            "unexpected error: {err}"
        );
        assert_eq!(
            fs::read_dir(&outside).unwrap().count(),
            0,
            "nothing may be written through symlinked inbox"
        );
        assert_eq!(
            fs::metadata(&outside).unwrap().permissions().mode() & 0o777,
            0o755,
            "target directory permissions must not be changed"
        );

        // Positive check: a real bot folder creates `inbox/` and writes `0600` files via `dir.create`.
        let ok_bot = root.0.join("bots").join("b2");
        fs::create_dir_all(&ok_bot).unwrap();
        let ok_bot_arg = ok_bot.to_str().unwrap();
        let inbox = crate::memory::made(ok_bot_arg, "inbox").unwrap();
        let full = save_inbox_file(ok_bot_arg, &inbox, "abcd-note.txt", b"hello").unwrap();
        assert!(full.is_absolute());
        assert_eq!(full, ok_bot.join("inbox").join("abcd-note.txt"));
        assert_eq!(fs::read(&full).unwrap(), b"hello");
        assert_eq!(
            fs::metadata(&full).unwrap().permissions().mode() & 0o777,
            0o600
        );

        // TempFile removes private voice scratch files unconditionally on drop.
        let scratch = root.0.join("voice-scratch.ogg");
        write_private(&scratch, b"audio").unwrap();
        assert_eq!(
            fs::metadata(&scratch).unwrap().permissions().mode() & 0o777,
            0o600
        );
        {
            let _guard = TempFile(scratch.clone());
            assert!(scratch.exists());
        }
        assert!(!scratch.exists());
    }

    #[test]
    fn discord_callback_error_redacts_callback_token() {
        let bot_token = "bot-secret-token-should-not-match";
        let callback_token = "discord-callback-bearer-secret-99";
        // An empty base API yields a relative URI, which `ureq` rejects synchronously with
        // `BadUri` containing the full callback path (including `callback_token`) and no network.
        let err = post_callback(
            "discord",
            "",
            bot_token,
            "123456789",
            callback_token,
            "Allowed once",
        )
        .expect("valid discord callback should attempt request")
        .expect_err("missing scheme must return a transport error");
        assert!(
            !err.contains(callback_token),
            "callback_token leaked in error: {err}"
        );
        assert!(
            err.contains("[removed]"),
            "expected redacted placeholder in error: {err}"
        );

        // Telegram still redacts the bot token in its URL.
        let tg_err = post_callback("telegram", "", bot_token, "cb-1", "", "Allowed once")
            .expect("telegram callback should attempt request")
            .expect_err("missing scheme must return a transport error");
        assert!(
            !tg_err.contains(bot_token),
            "telegram bot token leaked in error: {tg_err}"
        );
        assert!(
            tg_err.contains("[removed]"),
            "expected redacted placeholder in telegram error: {tg_err}"
        );
    }

    #[test]
    fn bounded_transcriber_kills_grandchild_holding_stdout_on_timeout() {
        let root = temp_dir("transcriber-timeout");
        let pid_file = root.0.join("grandchild.pid");
        let pid_arg = pid_file.to_str().unwrap();

        let started = Instant::now();
        let result = run_bounded_transcriber_with_timeout(
            "/bin/sh",
            &[
                "-c",
                "sleep 60 & printf '%s\\n' \"$!\" > \"$1\"; wait",
                "_",
                pid_arg,
            ],
            Duration::from_millis(200),
        );
        assert_eq!(result, None, "timed-out transcriber must return None");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "transcriber hung waiting on grandchild stdout: {:?}",
            started.elapsed()
        );

        if let Ok(raw) = fs::read_to_string(&pid_file)
            && let Ok(gpid) = raw.trim().parse::<i32>()
        {
            let deadline = Instant::now() + Duration::from_secs(2);
            loop {
                // SAFETY: signal 0 queries whether the grandchild process still exists.
                let alive = unsafe { libc::kill(gpid, 0) } == 0;
                if !alive {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "grandchild {gpid} survived transcriber timeout"
                );
                thread::sleep(Duration::from_millis(10));
            }
        }

        // Positive check: fast output succeeds.
        assert_eq!(
            run_bounded_transcriber_with_timeout(
                "/bin/sh",
                &["-c", "printf 'hello world\\n'"],
                Duration::from_secs(5),
            ),
            Some("hello world".to_owned())
        );
    }
}
