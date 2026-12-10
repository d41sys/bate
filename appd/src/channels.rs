//! Chat channels: a bot is messaged from Telegram or Discord. The service connects out from
//! this Mac (Telegram is asked what is new; Discord's gateway is held open), so nothing in
//! between relays the messages. All of it talks to the network, so none of it runs on the
//! service's one thread.

use crate::browser;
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
    /// may be empty when only `attachments` were sent; `reply_to` is the inbound message/thread id
    /// for in-thread replies when the channel supplies one.
    Message {
        chat: String,
        name: String,
        text: String,
        attachments: Vec<Attachment>,
        reply_to: Option<String>,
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
                let reply_to = message["message_id"].as_i64().map(|id| id.to_string());
                r.note(Note::Message {
                    chat: chat.to_string(),
                    name: name.unwrap_or("someone").to_owned(),
                    text: text.to_owned(),
                    attachments,
                    reply_to,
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
                    let reply_to = data["id"].as_str().map(str::to_owned);
                    r.note(Note::Message {
                        chat: chat.to_owned(),
                        name: name.unwrap_or("someone").to_owned(),
                        text: text.to_owned(),
                        attachments: discord_attachments(data),
                        reply_to,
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

/// Maximum characters kept in a formatted routine finish summary before truncation.
pub const MAX_STATUS_SUMMARY_CHARS: usize = 3500;
/// Maximum characters kept in an approval card's target field.
const MAX_TARGET_CHARS: usize = 500;
/// Maximum characters per single outbound message chunk (fits both Discord 2000 and Telegram 4096).
const MAX_PIECE_CHARS: usize = 1900;

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut out: String = text.chars().take(max_chars).collect();
    if text.chars().count() > max_chars {
        out.push('…');
    }
    out
}

/// Formats a structured status update announcing that a remote-triggered routine has started.
pub fn format_run_started(routine_name: &str, trigger: &str, run_id: Option<&str>) -> String {
    let name = truncate_chars(&proto::reveal::mark_plain(routine_name.trim()), 120);
    let trigger = proto::reveal::mark_plain(trigger.trim());
    match run_id.map(str::trim).filter(|id| !id.is_empty()) {
        Some(id) => format!(
            "Running routine \"{name}\" (triggered by {trigger}; run {}).",
            proto::reveal::mark_plain(id)
        ),
        None => format!("Running routine \"{name}\" (triggered by {trigger})."),
    }
}

/// Formats a structured approval or attention handoff notice when a turn or remote-triggered
/// routine pauses on a `Question`. Secret prompts never reveal secret names, sites, or buttons.
pub fn format_run_approval_needed(
    routine_name: Option<&str>,
    title: &str,
    target: Option<&str>,
    is_secret: bool,
    inline_actions: bool,
) -> String {
    if is_secret {
        return "The bot needs a secret in Bate on your Mac.".to_owned();
    }
    let marked_title = truncate_chars(&proto::reveal::mark_plain(title), 500);
    let routine_prefix = routine_name
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(|n| {
            format!(
                "Routine \"{}\" paused — ",
                truncate_chars(&proto::reveal::mark_plain(n), 120)
            )
        });

    if !inline_actions {
        return match routine_prefix {
            Some(prefix) => {
                format!("{prefix}the bot waits for your answer in Bate: {marked_title}")
            }
            None => format!("The bot waits for your answer in Bate: {marked_title}"),
        };
    }

    let mut card = match &routine_prefix {
        Some(prefix) => format!("{prefix}Needs you: {marked_title}"),
        None => format!("Needs you: {marked_title}"),
    };
    if let Some(t) = target.map(str::trim).filter(|t| !t.is_empty()) {
        let marked_target = proto::reveal::mark_plain(t);
        card.push('\n');
        card.push_str(&truncate_chars(&marked_target, MAX_TARGET_CHARS));
    }
    if routine_prefix.is_some() {
        card.push_str("\nApprove once or Deny below, or review in Bate on your Mac.");
    }
    if proto::reveal::has_hidden([title].into_iter().chain(target)) {
        card.push_str("\n(Hidden or reordering characters are shown in brackets.)");
    }
    card
}

/// Formats a structured completion summary for a routine run, scrubbing all active bot secrets
/// (raw and URL/form-encoded) and marking hidden Unicode before bounding length.
pub fn format_run_finished(
    routine_name: &str,
    outcome: &str,
    summary: &str,
    secrets: &[browser::Secret],
) -> String {
    let name = truncate_chars(&proto::reveal::mark_plain(routine_name.trim()), 120);
    let status = match outcome {
        "done" | "sent" => "Finished",
        "limit" => "Stopped at limit",
        "aborted" => "Stopped",
        "failed" | "error" => "Failed",
        other => other,
    };
    let clean = browser::redact(summary.trim(), secrets);
    let marked = proto::reveal::mark_plain(&clean);
    let bounded = truncate_chars(&marked, MAX_STATUS_SUMMARY_CHARS);
    if bounded.is_empty() {
        format!("[Routine: {name} — {status}]")
    } else {
        format!("[Routine: {name} — {status}]\n{bounded}")
    }
}

fn valid_slack_thread_ts(ts: &str) -> bool {
    if ts.is_empty() || ts.len() > 64 {
        return false;
    }
    let Some((secs, frac)) = ts.split_once('.') else {
        return false;
    };
    !secs.is_empty()
        && !frac.is_empty()
        && secs.bytes().all(|b| b.is_ascii_digit())
        && frac.bytes().all(|b| b.is_ascii_digit())
}

fn valid_discord_message_id(id: &str) -> bool {
    (1..=20).contains(&id.len())
        && id.bytes().all(|b| b.is_ascii_digit())
        && id.parse::<u64>().is_ok_and(|n| n > 0)
}

/// Builds a channel-specific outbound text message JSON payload with optional thread/reply
/// correlation ID (`thread_ts` for Slack, `reply_to_message_id` for Telegram,
/// `message_reference` for Discord).
pub fn thread_message_payload(
    kind: &str,
    chat: &str,
    text: &str,
    thread_id: Option<&str>,
) -> Value {
    let thread = thread_id.map(str::trim).filter(|t| !t.is_empty());
    match kind {
        "slack" => {
            let mut body = json!({"channel": chat, "text": text});
            if let Some(ts) = thread.filter(|t| valid_slack_thread_ts(t)) {
                body["thread_ts"] = json!(ts);
            }
            body
        }
        "telegram" => {
            let chat_id = chat.parse::<i64>().map_or(json!(chat), Value::from);
            let mut body = json!({"chat_id": chat_id, "text": text});
            if let Some(msg_id) = thread
                .and_then(|t| t.parse::<i64>().ok())
                .filter(|&id| id > 0)
            {
                body["reply_to_message_id"] = json!(msg_id);
                body["allow_sending_without_reply"] = json!(true);
            }
            body
        }
        _ => {
            let mut body = json!({"content": text});
            if let Some(msg_id) = thread.filter(|t| valid_discord_message_id(t)) {
                body["message_reference"] =
                    json!({"message_id": msg_id, "fail_if_not_exists": false});
            }
            body
        }
    }
}

/// Builds a channel-specific interactive approval card payload (`Allow once` and `Deny` only,
/// never `Always`) with optional thread/reply correlation ID.
pub fn thread_question_payload(
    kind: &str,
    chat: &str,
    question_id: &str,
    text: &str,
    thread_id: Option<&str>,
) -> Value {
    let piece = truncate_chars(text, MAX_PIECE_CHARS);
    let approve_id = format!("approve:{question_id}");
    let deny_id = format!("deny:{question_id}");
    let mut body = thread_message_payload(kind, chat, &piece, thread_id);
    match kind {
        "slack" => {
            body["blocks"] = json!([
                {"type": "section", "text": {"type": "mrkdwn", "text": piece}},
                {
                    "type": "actions",
                    "elements": [
                        {"type": "button", "text": {"type": "plain_text", "text": "Allow once"}, "style": "primary", "action_id": approve_id, "value": approve_id},
                        {"type": "button", "text": {"type": "plain_text", "text": "Deny"}, "style": "danger", "action_id": deny_id, "value": deny_id}
                    ]
                }
            ]);
        }
        "telegram" => {
            body["reply_markup"] = json!({
                "inline_keyboard": [[
                    {"text": "Allow once", "callback_data": approve_id},
                    {"text": "Deny", "callback_data": deny_id},
                ]]
            });
        }
        _ => {
            body["components"] = json!([{
                "type": 1,
                "components": [
                    {"type": 2, "style": 3, "label": "Allow once", "custom_id": approve_id},
                    {"type": 2, "style": 4, "label": "Deny", "custom_id": deny_id},
                ]
            }]);
        }
    }
    body
}

/// Sends `text` to `chat`, replying in-thread to `reply_to` when supported by the channel.
/// Does not wait for the network.
pub fn send_in_thread(
    kind: &'static str,
    token: &str,
    chat: &str,
    text: &str,
    reply_to: Option<&str>,
) {
    let (token, chat) = (token.to_owned(), chat.to_owned());
    let reply_to = reply_to.map(str::to_owned);
    // shortcut: Telegram takes 4096 UTF-16 units and Discord 2000 characters; counting
    // characters with room to spare keeps every piece under both.
    let all: Vec<char> = text.chars().collect();
    let pieces: Vec<String> = all
        .chunks(MAX_PIECE_CHARS)
        .map(|piece| piece.iter().collect())
        .collect();
    SENDING.fetch_add(1, Ordering::SeqCst);
    thread::spawn(move || {
        deliver(kind, &token, &chat, pieces, reply_to.as_deref());
        SENDING.fetch_sub(1, Ordering::SeqCst);
    });
}

/// Sends an interactive approval card with `Allow once` and `Deny` buttons only (never `Always`),
/// replying in-thread when `reply_to` is present. Never called for Secret prompts.
/// Does not wait for the network.
pub fn send_question_in_thread(
    kind: &'static str,
    token: &str,
    chat: &str,
    question_id: &str,
    text: &str,
    reply_to: Option<&str>,
) {
    let (token, chat, question_id) = (token.to_owned(), chat.to_owned(), question_id.to_owned());
    let payload = thread_question_payload(kind, &chat, &question_id, text, reply_to);
    SENDING.fetch_add(1, Ordering::SeqCst);
    thread::spawn(move || {
        let agent = agent(Duration::from_secs(30));
        let sent = if kind == "telegram" {
            agent
                .post(format!("{}/bot{token}/sendMessage", api(TELEGRAM)))
                .header("Content-Type", "application/json")
                .send(payload.to_string().as_bytes())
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
                .send(payload.to_string().as_bytes())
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
        loop {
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
            if flag.load(Ordering::SeqCst) || started.elapsed() >= TYPING_CAP {
                break;
            }
        }
    });
    stop
}

/// Inbound paired chat message whose attachments are downloaded off `Core::run`.
pub struct AttachmentJob {
    pub bot: String,
    pub kind: &'static str,
    pub token: String,
    pub chat: String,
    pub text: String,
    pub reply_to: Option<String>,
    pub attachments: Vec<Attachment>,
}

/// Downloads bounded inbound attachments for a paired chat on a background thread, runs local-only
/// on-device transcription on voice notes, and delivers the result back to `Core` via
/// `Msg::ChannelAttachments`.
pub fn fetch_attachments(job: AttachmentJob, tx: Sender<Msg>) {
    let AttachmentJob {
        bot,
        kind,
        token,
        chat,
        text,
        reply_to,
        attachments,
    } = job;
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
            reply_to,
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

fn deliver(kind: &str, token: &str, chat: &str, pieces: Vec<String>, reply_to: Option<&str>) {
    {
        let agent = agent(Duration::from_secs(30));
        for (n, piece) in pieces.into_iter().enumerate() {
            // Both let a bot write about once a second to one chat.
            if n > 0 {
                thread::sleep(Duration::from_secs(1));
            }
            let payload = thread_message_payload(kind, chat, &piece, reply_to);
            let sent = if kind == "telegram" {
                agent
                    .post(format!("{}/bot{token}/sendMessage", api(TELEGRAM)))
                    .header("Content-Type", "application/json")
                    .send(payload.to_string().as_bytes())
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
                    .send(payload.to_string().as_bytes())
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

    fn synthetic_secret(name: &str, value: &str) -> browser::Secret {
        browser::Secret {
            name: name.to_owned(),
            site: "example.com".to_owned(),
            value: value.to_owned(),
        }
    }

    #[test]
    fn thread_message_payloads_carry_correlation_ids_for_slack_discord_and_telegram() {
        let slack = thread_message_payload("slack", "C123", "hello", Some("1700000000.000100"));
        assert_eq!(slack["channel"], "C123");
        assert_eq!(slack["text"], "hello");
        assert_eq!(slack["thread_ts"], "1700000000.000100");

        let tg = thread_message_payload("telegram", "42", "hello", Some("999"));
        assert_eq!(tg["chat_id"], 42);
        assert_eq!(tg["text"], "hello");
        assert_eq!(tg["reply_to_message_id"], 999);
        assert_eq!(tg["allow_sending_without_reply"], true);

        let dc = thread_message_payload("discord", "123456", "hello", Some("789012"));
        assert_eq!(dc["content"], "hello");
        assert_eq!(dc["message_reference"]["message_id"], "789012");
        assert_eq!(dc["message_reference"]["fail_if_not_exists"], false);

        // Non-numeric thread IDs are safely ignored for Telegram and Discord.
        let bad_tg = thread_message_payload("telegram", "42", "hello", Some("not-a-number"));
        assert!(bad_tg.get("reply_to_message_id").is_none());
        let bad_dc = thread_message_payload("discord", "123456", "hello", Some("abc"));
        assert!(bad_dc.get("message_reference").is_none());
    }

    #[test]
    fn thread_payloads_enforce_strict_thread_id_bounds() {
        // Discord: 1..=20 ASCII digits parseable as u64 (> 0).
        let max_u64 = u64::MAX.to_string();
        assert_eq!(
            thread_message_payload("discord", "123", "hi", Some(&max_u64))["message_reference"]["message_id"],
            max_u64
        );
        for bad in [
            "",
            "0",
            "-1",
            "+123",
            "18446744073709551616",  // u64::MAX + 1 (20 digits)
            "123456789012345678901", // 21 digits
            "123abc",
        ] {
            let msg = thread_message_payload("discord", "123", "hi", Some(bad));
            assert!(
                msg.get("message_reference").is_none(),
                "discord message should reject `{bad}`: {msg}"
            );
            let q = thread_question_payload("discord", "123", "q-1", "Approve?", Some(bad));
            assert!(
                q.get("message_reference").is_none(),
                "discord question should reject `{bad}`: {q}"
            );
        }

        // Telegram: i64 > 0 only.
        assert_eq!(
            thread_message_payload("telegram", "42", "hi", Some("1"))["reply_to_message_id"],
            1
        );
        for bad in ["", "0", "-1", "-99999", "99999999999999999999999", "abc"] {
            let msg = thread_message_payload("telegram", "42", "hi", Some(bad));
            assert!(
                msg.get("reply_to_message_id").is_none(),
                "telegram message should reject `{bad}`: {msg}"
            );
            let q = thread_question_payload("telegram", "42", "q-1", "Approve?", Some(bad));
            assert!(
                q.get("reply_to_message_id").is_none(),
                "telegram question should reject `{bad}`: {q}"
            );
        }

        // Slack: non-empty <= 64 bytes matching `<digits>.<digits>`.
        let exact_64 = format!("{}.{}", "1".repeat(57), "0".repeat(6));
        assert_eq!(exact_64.len(), 64);
        assert_eq!(
            thread_message_payload("slack", "C123", "hi", Some(&exact_64))["thread_ts"],
            exact_64
        );
        let too_long = format!("{}.{}", "1".repeat(58), "0".repeat(6));
        assert_eq!(too_long.len(), 65);
        for bad in [
            "",
            "1700000000",
            ".000100",
            "1700000000.",
            "1700000000.000100.1",
            "1700000000.000100x",
            "abc.def",
            too_long.as_str(),
        ] {
            let msg = thread_message_payload("slack", "C123", "hi", Some(bad));
            assert!(
                msg.get("thread_ts").is_none(),
                "slack message should reject `{bad}`: {msg}"
            );
            let q = thread_question_payload("slack", "C123", "q-1", "Approve?", Some(bad));
            assert!(
                q.get("thread_ts").is_none(),
                "slack question should reject `{bad}`: {q}"
            );
        }
    }

    #[test]
    fn thread_question_payloads_offer_allow_once_and_deny_only_with_thread_ids() {
        for (kind, chat, thread) in [
            ("slack", "C123", "1700000000.000100"),
            ("telegram", "42", "999"),
            ("discord", "123456", "789012"),
        ] {
            let p = thread_question_payload(kind, chat, "q-7", "Needs you: Run test", Some(thread));
            let s = p.to_string();
            assert!(s.contains("Allow once"), "{kind}: {s}");
            assert!(s.contains("Deny"), "{kind}: {s}");
            assert!(s.contains("approve:q-7"), "{kind}: {s}");
            assert!(s.contains("deny:q-7"), "{kind}: {s}");
            assert!(!s.contains("Always"), "{kind} must never offer Always: {s}");
        }
    }

    #[test]
    fn structured_status_formatting_handles_started_approval_and_redacted_finished() {
        let started = format_run_started("Nightly Sync", "webhook", Some("hook-abcd"));
        assert!(
            started.contains("Nightly Sync")
                && started.contains("webhook")
                && started.contains("hook-abcd"),
            "{started}"
        );

        let secret_card = format_run_approval_needed(
            Some("Nightly Sync"),
            "Enter github password",
            Some("github.com"),
            true,
            true,
        );
        assert_eq!(secret_card, "The bot needs a secret in Bate on your Mac.");
        assert!(!secret_card.contains("github"));

        let approval = format_run_approval_needed(
            Some("Nightly Sync"),
            "Run deploy script?",
            Some("deploy.sh"),
            false,
            true,
        );
        assert!(
            approval.contains("Routine \"Nightly Sync\" paused")
                && approval.contains("Needs you: Run deploy script?")
                && approval.contains("deploy.sh")
                && approval.contains("Approve once or Deny"),
            "{approval}"
        );

        // Synthetic secret value built at runtime; verify both raw and URL-encoded forms are scrubbed.
        let val = format!("syn-{}/key+part", std::process::id());
        let encoded_upper = val.replace('/', "%2F").replace('+', "%2B");
        let encoded_lower = val.replace('/', "%2f").replace('+', "%2b");
        let secrets = vec![synthetic_secret("deploy-key", &val)];
        let raw_summary = format!("Done. raw={val} up={encoded_upper} lo={encoded_lower}");
        let finished = format_run_finished("Nightly Sync", "done", &raw_summary, &secrets);
        assert!(
            finished.starts_with("[Routine: Nightly Sync — Finished]\n"),
            "{finished}"
        );
        assert!(!finished.contains(&val), "raw secret leaked: {finished}");
        assert!(
            !finished.contains(&encoded_upper),
            "uppercase URL secret leaked: {finished}"
        );
        assert!(
            !finished.contains(&encoded_lower),
            "lowercase URL secret leaked: {finished}"
        );
        assert!(finished.contains("[secret deploy-key]"), "{finished}");

        // Long summaries are bounded cleanly.
        let huge = "a".repeat(MAX_STATUS_SUMMARY_CHARS + 500);
        let bounded = format_run_finished("Long", "done", &huge, &[]);
        assert!(bounded.chars().count() < MAX_STATUS_SUMMARY_CHARS + 100);
        assert!(bounded.ends_with('…'));
    }
}
