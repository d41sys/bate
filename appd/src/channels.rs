//! Chat channels: a bot is messaged from Telegram, Discord or Slack. The service connects out from
//! this Mac (Telegram is asked what is new; Discord's gateway and Slack's socket are held open),
//! so nothing in between relays the messages. All of it talks to the network, so none of it runs on the
//! service's one thread.

use crate::browser;
use crate::core::Msg;
use crate::paths;
use crate::sys::{self, log, now_ms};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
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

pub const KINDS: [&str; 4] = ["telegram", "discord", "slack", "imessage"];

const TELEGRAM: (&str, &str) = ("BATE_TELEGRAM_API", "https://api.telegram.org");
const DISCORD: (&str, &str) = ("BATE_DISCORD_API", "https://discord.com/api/v10");
const SLACK: (&str, &str) = ("BATE_SLACK_API", "https://slack.com/api");
/// Where Slack keeps the files of messages, and where the press of a button is answered.
const SLACK_FILES: &str = "https://files.slack.com/";
const SLACK_HOOKS: &str = "https://hooks.slack.com/";
/// How often the socket is pinged, and how long it may say nothing at all.
const SLACK_PING: Duration = Duration::from_secs(30);
const SLACK_SILENT: Duration = Duration::from_secs(90);
/// Discord turns away clients that do not say what they are in this form.
const DISCORD_AGENT: &str = "DiscordBot (https://github.com/d41sys/bate, 0.1)";
/// Direct messages, and nothing else (default when `allow_groups` is `false`).
const DISCORD_DM_INTENTS: u64 = 1 << 12;
/// Direct messages plus guild messages and message content (only when `allow_groups` is `true`).
const DISCORD_GROUP_INTENTS: u64 = (1 << 12) | (1 << 9) | (1 << 15);

fn discord_intents(allow_groups: bool) -> u64 {
    if allow_groups {
        DISCORD_GROUP_INTENTS
    } else {
        DISCORD_DM_INTENTS
    }
}

/// Whether an inbound channel message arrived in a direct message or a group/guild chat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChatKind {
    Direct,
    Group,
}

/// Trust policy for a messaging channel. Fail-closed by default (`allow_groups = false`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelTrustPolicy {
    #[serde(default)]
    pub allow_groups: bool,
}

/// Built-in slash commands recognised in paired channel chats.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChannelCommand {
    Help,
    Status,
    Usage,
    Compact,
    New,
    Stop,
    Btw(String),
}

/// Parses a built-in channel slash command from `text`.
///
/// Trims surrounding whitespace, strips an optional `@bot_username` suffix on the command token,
/// and matches known commands case-insensitively. Filesystem paths (e.g. `/usr/bin/ls`),
/// unknown commands, and argument-less commands followed by extra arguments return `None` so
/// ordinary text passes through to the bot.
pub fn parse_channel_command(text: &str) -> Option<ChannelCommand> {
    let trimmed = text.trim();
    let after_slash = trimmed.strip_prefix('/')?;
    let (token, rest) = match after_slash.find(char::is_whitespace) {
        Some(i) => (&after_slash[..i], after_slash[i..].trim()),
        None => (after_slash, ""),
    };
    if token.is_empty() || token.contains('/') {
        return None;
    }
    let name = match token.split_once('@') {
        Some((cmd, mention)) => {
            if cmd.is_empty() || mention.is_empty() || mention.contains('@') {
                return None;
            }
            cmd
        }
        None => token,
    };
    match name.to_ascii_lowercase().as_str() {
        "btw" => Some(ChannelCommand::Btw(rest.to_owned())),
        "help" if rest.is_empty() => Some(ChannelCommand::Help),
        "status" if rest.is_empty() => Some(ChannelCommand::Status),
        "usage" if rest.is_empty() => Some(ChannelCommand::Usage),
        "compact" if rest.is_empty() => Some(ChannelCommand::Compact),
        "new" if rest.is_empty() => Some(ChannelCommand::New),
        "stop" if rest.is_empty() => Some(ChannelCommand::Stop),
        _ => None,
    }
}

/// Sender and chat context evaluated by the central owner-only trust guardrail.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InboundContext<'a> {
    pub chat_kind: ChatKind,
    pub sender_id: &'a str,
    pub owner_id: Option<&'a str>,
    pub mentioned: bool,
    pub reply_to_bot: bool,
}

/// Decision returned by `evaluate_inbound_trust` before any pairing or turn may run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrustDecision {
    Accept,
    NeedsPairing,
    IgnoreGroupDisabled,
    IgnoreGroupUnmentioned,
    RejectUntrustedSender,
}

/// Central owner-only trust guardrail for all inbound channel messages.
///
/// - Group chats are denied unless `policy.allow_groups` is `true`, the sender matches the
///   paired owner, and the bot was explicitly mentioned or directly replied to. Group chats
///   never enter the pairing flow.
/// - Direct messages are accepted only from the paired owner, rejected for any other sender
///   once paired, and routed to pairing only when no owner is paired yet.
pub fn evaluate_inbound_trust(
    policy: ChannelTrustPolicy,
    ctx: &InboundContext<'_>,
) -> TrustDecision {
    match ctx.chat_kind {
        ChatKind::Group => {
            if !policy.allow_groups {
                return TrustDecision::IgnoreGroupDisabled;
            }
            if ctx.sender_id.is_empty() || ctx.owner_id != Some(ctx.sender_id) {
                return TrustDecision::RejectUntrustedSender;
            }
            if !ctx.mentioned && !ctx.reply_to_bot {
                return TrustDecision::IgnoreGroupUnmentioned;
            }
            TrustDecision::Accept
        }
        ChatKind::Direct => match ctx.owner_id {
            Some(owner) if !ctx.sender_id.is_empty() && owner == ctx.sender_id => {
                TrustDecision::Accept
            }
            Some(_) => TrustDecision::RejectUntrustedSender,
            None => TrustDecision::NeedsPairing,
        },
    }
}

fn push_segment(out: &mut String, seg: &str) {
    if out.ends_with([' ', '\t']) {
        out.push_str(seg.trim_start_matches([' ', '\t']));
    } else {
        out.push_str(seg);
    }
}

fn strip_trailing_separator(text: &str, end: usize) -> usize {
    if let Some(sep) = text[end..].chars().next()
        && matches!(sep, ':' | ',')
    {
        let after_sep = &text[end + sep.len_utf8()..];
        if after_sep.is_empty() || after_sep.starts_with(char::is_whitespace) {
            return end + sep.len_utf8();
        }
    }
    end
}

/// Case-insensitively detects `@<bot_username>` at a token boundary (excluding email-like
/// prefixes such as `a@bot` and longer usernames such as `@bot2`), strips all occurrences
/// along with an adjacent `:` or `,` separator, and returns `Some(cleaned)`.
pub fn strip_telegram_mention(text: &str, bot_username: &str) -> Option<String> {
    let handle = bot_username.trim().trim_start_matches('@');
    if handle.is_empty() {
        return None;
    }
    let handle_chars: Vec<char> = handle.chars().collect();
    let mut matches: Vec<(usize, usize)> = Vec::new();
    let mut scan_from = 0usize;
    while scan_from < text.len() {
        let Some(rel_at) = text[scan_from..].find('@') else {
            break;
        };
        let at_idx = scan_from + rel_at;
        let after_at = at_idx + 1;
        let before_ok = text[..at_idx]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric() && !matches!(c, '_' | '.' | '+' | '-'));
        if before_ok {
            let rest = &text[after_at..];
            let mut rest_iter = rest.char_indices();
            let mut matched_end = None;
            let mut all_match = true;
            for &h_ch in &handle_chars {
                match rest_iter.next() {
                    Some((offset, r_ch)) if r_ch.to_lowercase().eq(h_ch.to_lowercase()) => {
                        matched_end = Some(offset + r_ch.len_utf8());
                    }
                    _ => {
                        all_match = false;
                        break;
                    }
                }
            }
            if all_match && let Some(end_rel) = matched_end {
                let end_idx = after_at + end_rel;
                let after_ok = text[end_idx..]
                    .chars()
                    .next()
                    .is_none_or(|c| !c.is_alphanumeric() && c != '_');
                if after_ok {
                    matches.push((at_idx, end_idx));
                    scan_from = end_idx;
                    continue;
                }
            }
        }
        scan_from = after_at;
    }
    if matches.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    for (start, end) in matches {
        push_segment(&mut out, &text[cursor..start]);
        cursor = strip_trailing_separator(text, end);
    }
    push_segment(&mut out, &text[cursor..]);
    Some(out.trim().to_owned())
}

/// Detects Discord bot mentions `<@bot_user_id>` and `<@!bot_user_id>`, strips all occurrences
/// (along with an adjacent `:` or `,` separator), trims whitespace, and returns `Some(cleaned)`.
pub fn strip_discord_mention(text: &str, bot_user_id: &str) -> Option<String> {
    let id = bot_user_id.trim();
    if id.is_empty() {
        return None;
    }
    let plain = format!("<@{id}>");
    let nick = format!("<@!{id}>");
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    let mut found = false;
    while cursor < text.len() {
        let rest = &text[cursor..];
        let next_plain = rest.find(&plain).map(|i| (i, plain.len()));
        let next_nick = rest.find(&nick).map(|i| (i, nick.len()));
        let chosen = match (next_plain, next_nick) {
            (Some(a), Some(b)) => Some(if a.0 <= b.0 { a } else { b }),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        let Some((rel_start, len)) = chosen else {
            push_segment(&mut out, rest);
            break;
        };
        found = true;
        push_segment(&mut out, &rest[..rel_start]);
        cursor = strip_trailing_separator(text, cursor + rel_start + len);
    }
    found.then(|| out.trim().to_owned())
}

fn utf16_range_to_bytes(text: &str, offset: usize, length: usize) -> Option<(usize, usize)> {
    if length == 0 {
        return None;
    }
    let target_end = offset.checked_add(length)?;
    let mut u16_pos = 0usize;
    let mut start_byte = None;
    let mut end_byte = None;
    for (byte_idx, ch) in text.char_indices() {
        if u16_pos == offset {
            start_byte = Some(byte_idx);
        }
        u16_pos += ch.len_utf16();
        if u16_pos == target_end {
            end_byte = Some(byte_idx + ch.len_utf8());
            break;
        }
        if u16_pos > target_end {
            return None;
        }
    }
    let (start, end) = (start_byte?, end_byte?);
    (start <= end && end <= text.len()).then_some((start, end))
}

fn strip_telegram_bot_command_mention(
    message: &Value,
    text: &str,
    bot_username: &str,
) -> Option<String> {
    let handle = bot_username.trim().trim_start_matches('@');
    if handle.is_empty() {
        return None;
    }
    let entities = if message["text"].is_string() {
        message["entities"].as_array()?
    } else {
        message["caption_entities"].as_array()?
    };
    for entity in entities {
        if entity["type"].as_str() != Some("bot_command") {
            continue;
        }
        let (Some(offset), Some(length)) = (entity["offset"].as_u64(), entity["length"].as_u64())
        else {
            continue;
        };
        let (Ok(offset), Ok(length)) = (usize::try_from(offset), usize::try_from(length)) else {
            continue;
        };
        let Some((start, end)) = utf16_range_to_bytes(text, offset, length) else {
            continue;
        };
        let cmd = &text[start..end];
        if let Some((head, tail)) = cmd.split_once('@')
            && tail.eq_ignore_ascii_case(handle)
        {
            let cleaned = format!("{}{}{}", &text[..start], head, &text[end..]);
            return Some(cleaned.trim().to_owned());
        }
    }
    None
}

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

/// Maximum number of queued inbound channel messages coalesced into one follow-up turn.
pub const MAX_COALESCE_MESSAGES: usize = 20;
/// Maximum joined UTF-8 byte length of a coalesced channel message batch (32 KiB).
pub const MAX_COALESCE_BYTES: usize = 32 * 1024;
/// Upper bound on the configurable idle inbound channel debounce window (10 s).
pub const MAX_DEBOUNCE_MS: u64 = 10_000;
/// Most delivery attempts for one routine outbox entry; the last failure dead-letters it.
pub const OUTBOX_MAX_ATTEMPTS: u32 = 8;
/// Retry wait before jitter after the first failure (30 s); it grows by `OUTBOX_FACTOR` per attempt.
const OUTBOX_BASE_MS: u64 = 30_000;
const OUTBOX_FACTOR: u64 = 4;
/// Longest retry wait, and longest wait a channel's "retry after" can ask for (1 hour).
const OUTBOX_CAP_MS: u64 = 3_600_000;
/// Shortest jittered retry wait (5 s).
const OUTBOX_MIN_MS: u64 = 5_000;

/// Why a delivery failed, which decides whether and when it is tried again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailClass {
    /// Timeout, connection error, 408 or 5xx: try again later.
    Transient,
    /// The channel refused for good (other 4xx: a gone chat, a revoked token): never retried.
    Permanent,
    /// The channel asked to wait this many milliseconds (429 or its own "retry after").
    RateLimited(u64),
}

/// A failed delivery: its class and the message, with the token scrubbed once it leaves here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeliveryError {
    pub class: FailClass,
    pub message: String,
}

impl DeliveryError {
    fn transient(message: String) -> Self {
        Self {
            class: FailClass::Transient,
            message,
        }
    }
}

impl std::fmt::Display for DeliveryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// How long to wait before the next try after a failure, or `None` to dead-letter at once.
/// `prev_attempts` counts the failures before this one. `fixed` (the test setting) replaces the
/// jittered wait; `rand` is the random source for the jitter: a wait between 5 s and
/// `min(cap, base * 4^prev_attempts)`. A rate-limited wait is never shorter than asked.
pub fn outbox_wait_ms(
    class: FailClass,
    prev_attempts: u32,
    fixed: Option<u64>,
    rand: u64,
) -> Option<u64> {
    let asked = match class {
        FailClass::Permanent => return None,
        FailClass::Transient => 0,
        FailClass::RateLimited(ms) => ms.min(OUTBOX_CAP_MS),
    };
    let wait = fixed.unwrap_or_else(|| {
        let hi = OUTBOX_BASE_MS
            .saturating_mul(OUTBOX_FACTOR.saturating_pow(prev_attempts))
            .min(OUTBOX_CAP_MS);
        let lo = OUTBOX_MIN_MS.min(hi);
        lo + rand % (hi - lo + 1)
    });
    Some(wait.max(asked))
}

/// Reads `BATE_OUTBOX_RETRY_MS`, a test setting: one fixed wait in milliseconds with no jitter.
pub fn outbox_fixed_wait_ms() -> Option<u64> {
    std::env::var("BATE_OUTBOX_RETRY_MS")
        .ok()
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .map(|v| v.min(OUTBOX_CAP_MS))
}

/// Reads `BATE_CHANNEL_DEBOUNCE_MS` (default `0`, clamped to `<= 10_000` ms).
pub fn channel_debounce_ms() -> u64 {
    std::env::var("BATE_CHANNEL_DEBOUNCE_MS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .map_or(0, |ms| ms.min(MAX_DEBOUNCE_MS))
}

/// Outcome of queueing an inbound channel message while a bot is busy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BusyEnqueue {
    /// Appended to the `(bot, kind, chat)` batch; `send_ack` is `true` at most once per batch.
    Queued { send_ack: bool },
    /// Message-count (`20`) or joined-byte (`32 KiB`) cap reached.
    QueueFull,
}

/// Outcome of submitting an inbound channel message while a bot is idle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IdleEnqueue {
    /// Debounce is disabled (`0` ms) or the batch reached its cap; start a turn immediately.
    Ready(String),
    /// Buffered until `next_flush_ms()` arrives.
    Buffered,
}

/// A debounced batch ready to be dispatched to a bot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoalescedBatch {
    pub bot: String,
    pub kind: &'static str,
    pub chat: String,
    pub messages: Vec<String>,
}

type ChatKey = (&'static str, String);
type IdleKey = (String, &'static str, String);

struct BusyBatch {
    messages: Vec<String>,
    joined_bytes: usize,
    ack_sent: bool,
}

#[derive(Default)]
struct BotBusyQueue {
    order: VecDeque<ChatKey>,
    batches: HashMap<ChatKey, BusyBatch>,
}

struct IdleBatch {
    messages: Vec<String>,
    joined_bytes: usize,
    first_at_ms: u64,
    flush_at_ms: u64,
}

fn joined_bytes_after(current_bytes: usize, empty: bool, added_len: usize) -> usize {
    if empty {
        added_len
    } else {
        current_bytes.saturating_add(1).saturating_add(added_len)
    }
}

/// Pure fake-clock coalescer for inbound channel bursts.
///
/// - While a bot is busy, messages from the same `(bot, kind, chat)` coalesce into one batch
///   (capped at `MAX_COALESCE_MESSAGES` and `MAX_COALESCE_BYTES`), sending the busy
///   acknowledgement at most once per `(bot, kind, chat)` until that batch drains. Distinct
///   `(kind, chat)` pairs drain strictly FIFO.
/// - While a bot is idle and `debounce_ms > 0`, rapid messages from `(bot, kind, chat)` wait
///   until `flush_at_ms` before flushing as one prompt. With `debounce_ms == 0` (the default),
///   idle messages pass straight through with zero delay.
pub struct ChannelCoalescer {
    debounce_ms: u64,
    busy: HashMap<String, BotBusyQueue>,
    idle: HashMap<IdleKey, IdleBatch>,
}

impl ChannelCoalescer {
    pub fn new(debounce_ms: u64) -> Self {
        Self {
            debounce_ms: debounce_ms.min(MAX_DEBOUNCE_MS),
            busy: HashMap::new(),
            idle: HashMap::new(),
        }
    }

    /// Enqueues a single inbound text message while `bot` is busy.
    /// Promotes any pending idle-debounce messages for `(bot, kind, chat)` ahead of `text`
    /// so ordering is preserved if the bot became busy mid-debounce.
    pub fn enqueue_busy(
        &mut self,
        bot: &str,
        kind: &'static str,
        chat: &str,
        text: String,
    ) -> BusyEnqueue {
        let idle_key = (bot.to_owned(), kind, chat.to_owned());
        if let Some(pending) = self.idle.remove(&idle_key) {
            let mut combined = pending.messages;
            combined.push(text);
            let res = self.enqueue_busy_messages(bot, kind, chat, combined.clone());
            if res == BusyEnqueue::QueueFull {
                // Keep the earlier idle messages queued if only the newly arrived text overflowed.
                combined.pop();
                let _ = self.enqueue_busy_messages(bot, kind, chat, combined);
            }
            return res;
        }
        self.enqueue_busy_messages(bot, kind, chat, vec![text])
    }

    /// Enqueues one or more already-ordered messages for `(bot, kind, chat)` while `bot` is busy.
    pub fn enqueue_busy_messages(
        &mut self,
        bot: &str,
        kind: &'static str,
        chat: &str,
        messages: Vec<String>,
    ) -> BusyEnqueue {
        if messages.is_empty() {
            return BusyEnqueue::Queued { send_ack: false };
        }
        let chat_key = (kind, chat.to_owned());
        let (cur_count, cur_bytes) = self
            .busy
            .get(bot)
            .and_then(|q| q.batches.get(&chat_key))
            .map_or((0, 0), |b| (b.messages.len(), b.joined_bytes));
        let mut next_count = cur_count;
        let mut next_bytes = cur_bytes;
        for msg in &messages {
            next_bytes = joined_bytes_after(next_bytes, next_count == 0, msg.len());
            next_count += 1;
            if next_count > MAX_COALESCE_MESSAGES || next_bytes > MAX_COALESCE_BYTES {
                return BusyEnqueue::QueueFull;
            }
        }
        let bot_queue = self.busy.entry(bot.to_owned()).or_default();
        let batch = bot_queue
            .batches
            .entry(chat_key.clone())
            .or_insert_with(|| {
                bot_queue.order.push_back(chat_key);
                BusyBatch {
                    messages: Vec::new(),
                    joined_bytes: 0,
                    ack_sent: false,
                }
            });
        for msg in messages {
            batch.joined_bytes =
                joined_bytes_after(batch.joined_bytes, batch.messages.is_empty(), msg.len());
            batch.messages.push(msg);
        }
        let send_ack = !batch.ack_sent;
        batch.ack_sent = true;
        BusyEnqueue::Queued { send_ack }
    }

    /// Pops and joins all queued busy messages for the head `(kind, chat)` of `bot`, preserving
    /// FIFO across distinct `(kind, chat)` pairs and resetting the ack flag for that chat.
    pub fn drain_busy(&mut self, bot: &str) -> Option<(&'static str, String, String)> {
        let bot_queue = self.busy.get_mut(bot)?;
        let key = bot_queue.order.pop_front()?;
        let batch = bot_queue.batches.remove(&key)?;
        if bot_queue.order.is_empty() {
            self.busy.remove(bot);
        }
        Some((key.0, key.1, batch.messages.join("\n")))
    }

    /// Submits an inbound text message while `bot` is idle at fake-clock timestamp `now_ms`.
    pub fn push_idle(
        &mut self,
        bot: &str,
        kind: &'static str,
        chat: &str,
        text: String,
        now_ms: u64,
    ) -> IdleEnqueue {
        if self.debounce_ms == 0 {
            return IdleEnqueue::Ready(text);
        }
        let key = (bot.to_owned(), kind, chat.to_owned());
        if let Some(existing) = self.idle.get_mut(&key) {
            let next_bytes = joined_bytes_after(existing.joined_bytes, false, text.len());
            if next_bytes > MAX_COALESCE_BYTES {
                // Flush the accumulated batch now and start a fresh idle window with `text`.
                let ready = existing.messages.join("\n");
                let text_len = text.len();
                *existing = IdleBatch {
                    messages: vec![text],
                    joined_bytes: text_len,
                    first_at_ms: now_ms,
                    flush_at_ms: now_ms.saturating_add(self.debounce_ms),
                };
                return IdleEnqueue::Ready(ready);
            }
            existing.joined_bytes = next_bytes;
            existing.messages.push(text);
            let max_flush = existing
                .first_at_ms
                .saturating_add(self.debounce_ms.saturating_mul(4).min(MAX_DEBOUNCE_MS));
            existing.flush_at_ms = now_ms.saturating_add(self.debounce_ms).min(max_flush);
            if existing.messages.len() >= MAX_COALESCE_MESSAGES {
                let batch = self.idle.remove(&key).expect("entry present");
                return IdleEnqueue::Ready(batch.messages.join("\n"));
            }
            return IdleEnqueue::Buffered;
        }
        if text.len() > MAX_COALESCE_BYTES {
            return IdleEnqueue::Ready(text);
        }
        let text_len = text.len();
        self.idle.insert(
            key,
            IdleBatch {
                messages: vec![text],
                joined_bytes: text_len,
                first_at_ms: now_ms,
                flush_at_ms: now_ms.saturating_add(self.debounce_ms),
            },
        );
        IdleEnqueue::Buffered
    }

    /// Earliest `flush_at_ms` across all buffered idle batches, or `None` when none are waiting.
    pub fn next_flush_ms(&self) -> Option<u64> {
        self.idle.values().map(|b| b.flush_at_ms).min()
    }

    /// Removes and returns all idle batches whose `flush_at_ms <= now_ms`, ordered FIFO by first
    /// arrival time.
    pub fn take_due_idle(&mut self, now_ms: u64) -> Vec<CoalescedBatch> {
        if self.idle.is_empty() {
            return Vec::new();
        }
        let mut due_keys: Vec<(u64, IdleKey)> = self
            .idle
            .iter()
            .filter(|(_, batch)| batch.flush_at_ms <= now_ms)
            .map(|(k, b)| (b.first_at_ms, k.clone()))
            .collect();
        due_keys.sort();
        let mut out = Vec::with_capacity(due_keys.len());
        for (_, key) in due_keys {
            if let Some(batch) = self.idle.remove(&key) {
                out.push(CoalescedBatch {
                    bot: key.0,
                    kind: key.1,
                    chat: key.2,
                    messages: batch.messages,
                });
            }
        }
        out
    }

    /// Clears all busy and idle state held for `bot`.
    pub fn remove_bot(&mut self, bot: &str) {
        self.busy.remove(bot);
        self.idle.retain(|(b, _, _), _| b != bot);
    }

    /// Counts pending coalesced batches (busy + idle-debounce) waiting for `bot`.
    pub fn pending_count(&self, bot: &str) -> usize {
        let busy = self.busy.get(bot).map_or(0, |q| q.batches.len());
        let idle = self.idle.keys().filter(|(b, _, _)| b == bot).count();
        busy + idle
    }

    /// Clears pending busy and idle-debounce batches for `(bot, kind, chat)`.
    pub fn clear_chat(&mut self, bot: &str, kind: &'static str, chat: &str) {
        if let Some(q) = self.busy.get_mut(bot) {
            let chat_key = (kind, chat.to_owned());
            q.batches.remove(&chat_key);
            q.order.retain(|k| k != &chat_key);
            if q.order.is_empty() {
                self.busy.remove(bot);
            }
        }
        self.idle.remove(&(bot.to_owned(), kind, chat.to_owned()));
    }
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
    SlackUrl(String),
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
    /// Someone wrote to the bot. `chat` is where the answer goes; `sender_id` is who wrote;
    /// `name` is their display name; `text` may be empty when only `attachments` were sent;
    /// `reply_to` is the inbound message/thread id for in-thread replies when the channel supplies one.
    Message {
        chat: String,
        chat_kind: ChatKind,
        sender_id: String,
        name: String,
        text: String,
        mentioned: bool,
        reply_to_bot: bool,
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
    /// The channel works, as whom when the app says, or why it does not.
    State(Result<Option<String>, String>),
    /// The reader exited permanently (for example on a fatal gateway close) and will not reconnect.
    Stopped,
}

/// Reads one bot's channel until `stop` is set.
struct Reader {
    bot: String,
    kind: &'static str,
    token: String,
    allow_groups: bool,
    tx: Sender<Msg>,
    stop: Arc<AtomicBool>,
    /// Who the app says the token is, once asked.
    account: Option<String>,
    /// The state last told to the service.
    told: Option<Result<Option<String>, String>>,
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
        let now = match error {
            Some(e) => Err(e),
            None => Ok(self.account.clone()),
        };
        if self.told.as_ref() != Some(&now) {
            if let Err(e) = &now {
                log!("bot {}: {}: {e}", self.bot, self.kind);
            }
            self.note(Note::State(now.clone()));
            self.told = Some(now);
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
pub fn start(
    bot: &str,
    kind: &'static str,
    token: &str,
    allow_groups: bool,
    tx: Sender<Msg>,
) -> Arc<AtomicBool> {
    let stop = Arc::new(AtomicBool::new(false));
    let reader = Reader {
        bot: bot.to_owned(),
        kind,
        token: token.to_owned(),
        allow_groups,
        tx,
        stop: stop.clone(),
        account: None,
        told: None,
        failures: 0,
    };
    thread::spawn(move || match kind {
        "telegram" => telegram(reader),
        "slack" => slack(reader),
        "imessage" => imessage(reader),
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
    answer_classed(result, token).map_err(|e| e.message)
}

/// Like `answer`, with the failure class: 429 (and a channel's own "retry after") is
/// `RateLimited`, other 4xx except 408 are `Permanent`, the rest `Transient`.
fn answer_classed(
    result: Result<ureq::http::Response<ureq::Body>, ureq::Error>,
    token: &str,
) -> Result<Value, DeliveryError> {
    let clean = |text: String| text.replace(token, "[removed]");
    let response =
        result.map_err(|e| DeliveryError::transient(clean(format!("no connection: {e}"))))?;
    let status = response.status();
    let header_retry: Option<f64> = response
        .headers()
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<f64>().ok());
    let mut text = String::new();
    let mut body = response.into_body().into_reader().take(MAX_ANSWER);
    body.read_to_string(&mut text)
        .map_err(|e| DeliveryError::transient(clean(format!("no answer: {e}"))))?;
    let json: Value = if text.trim().is_empty() && status.is_success() {
        json!({"ok": true})
    } else {
        serde_json::from_str(&text).unwrap_or(Value::Null)
    };
    if status.is_success() && !json.is_null() && json["ok"] != false {
        return Ok(json);
    }
    // Telegram says why in `description`, Discord in `message`, Slack in `error`.
    let why = json["description"]
        .as_str()
        .or(json["message"].as_str())
        .or(json["error"].as_str());
    let class = match status.as_u16() {
        // Slack refuses with a 200 and a word for why.
        _ if status.is_success() && json["error"].is_string() => match json["error"].as_str() {
            Some("ratelimited") => FailClass::RateLimited(
                (header_retry.unwrap_or(1.0) * 1000.0).min(OUTBOX_CAP_MS as f64) as u64,
            ),
            Some("internal_error" | "fatal_error" | "service_unavailable" | "request_timeout") => {
                FailClass::Transient
            }
            _ => FailClass::Permanent,
        },
        429 => {
            // Seconds: the header, Telegram's `parameters.retry_after`, Discord's `retry_after`.
            let secs = header_retry
                .or(json["parameters"]["retry_after"].as_f64())
                .or(json["retry_after"].as_f64())
                .filter(|s| s.is_finite() && *s > 0.0)
                .unwrap_or(0.0);
            FailClass::RateLimited((secs * 1000.0).ceil().min(OUTBOX_CAP_MS as f64) as u64)
        }
        408 => FailClass::Transient,
        400..=499 => FailClass::Permanent,
        _ => FailClass::Transient,
    };
    Err(DeliveryError {
        class,
        message: clean(format!("refused ({status}): {}", why.unwrap_or(""))),
    })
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

fn parse_telegram_message(
    message: &Value,
    now_s: u64,
    bot_id: Option<i64>,
    bot_username: Option<&str>,
) -> Option<Note> {
    let chat = message["chat"]["id"].as_i64()?;
    let chat_kind = match message["chat"]["type"].as_str()? {
        "private" => ChatKind::Direct,
        "group" | "supergroup" => ChatKind::Group,
        _ => return None,
    };
    let age_s = now_s.saturating_sub(message["date"].as_u64().unwrap_or(u64::MAX));
    if age_s > STALE_S {
        return None;
    }
    let from = &message["from"];
    if from["is_bot"] == true {
        return None;
    }
    let sender_id = from["id"].as_i64()?.to_string();
    let raw_text = message["text"]
        .as_str()
        .or_else(|| message["caption"].as_str())
        .unwrap_or("");
    let name = from["first_name"]
        .as_str()
        .or(from["username"].as_str())
        .unwrap_or("someone")
        .to_owned();
    let reply_to_bot =
        bot_id.is_some_and(|id| message["reply_to_message"]["from"]["id"].as_i64() == Some(id));
    let (mentioned, text) = if chat_kind == ChatKind::Group
        && let Some(cleaned) = bot_username.and_then(|u| {
            strip_telegram_mention(raw_text, u)
                .or_else(|| strip_telegram_bot_command_mention(message, raw_text, u))
        }) {
        (true, cleaned)
    } else {
        (false, raw_text.to_owned())
    };
    let reply_to = message["message_id"].as_i64().map(|id| id.to_string());
    Some(Note::Message {
        chat: chat.to_string(),
        chat_kind,
        sender_id,
        name,
        text,
        mentioned,
        reply_to_bot,
        attachments: telegram_attachments(message),
        reply_to,
    })
}

fn telegram(mut r: Reader) {
    let api = api(TELEGRAM);
    let agent = agent(Duration::from_secs(POLL_S + 15));
    let mut offset = 0;
    let mut me_fetched = false;
    let mut bot_id: Option<i64> = None;
    let mut bot_username: Option<String> = None;
    while !r.stopped() {
        // Asked first: it answers at once, while the first look for news waits `POLL_S`.
        if !me_fetched {
            let me_url = format!("{api}/bot{}/getMe", r.token);
            if let Ok(me) = answer(agent.get(&me_url).call(), &r.token) {
                me_fetched = true;
                bot_id = me["result"]["id"].as_i64();
                bot_username = me["result"]["username"].as_str().map(str::to_owned);
                r.account = bot_username.as_ref().map(|u| format!("@{u}"));
                r.state(None);
            }
        }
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
            if let Some(note) = parse_telegram_message(
                &update["message"],
                now_ms() / 1000,
                bot_id,
                bot_username.as_deref(),
            ) {
                r.note(note);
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

fn parse_discord_message(data: &Value, bot_user_id: Option<&str>) -> Option<Note> {
    let author = &data["author"];
    if author["bot"] == true {
        return None;
    }
    let chat = data["channel_id"].as_str()?;
    let raw_text = data["content"].as_str()?;
    let sender_id = author["id"].as_str()?;
    let chat_kind = if data["guild_id"].is_null() {
        ChatKind::Direct
    } else {
        ChatKind::Group
    };
    let name = author["global_name"]
        .as_str()
        .or(author["username"].as_str())
        .unwrap_or("someone")
        .to_owned();
    let reply_to_bot = bot_user_id
        .is_some_and(|id| data["referenced_message"]["author"]["id"].as_str() == Some(id));
    let (mentioned, text) = if chat_kind == ChatKind::Group
        && let Some(cleaned) = bot_user_id.and_then(|id| strip_discord_mention(raw_text, id))
    {
        (true, cleaned)
    } else {
        (false, raw_text.to_owned())
    };
    let reply_to = data["id"].as_str().map(str::to_owned);
    Some(Note::Message {
        chat: chat.to_owned(),
        chat_kind,
        sender_id: sender_id.to_owned(),
        name,
        text,
        mentioned,
        reply_to_bot,
        attachments: discord_attachments(data),
        reply_to,
    })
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
    /// The bot's own user id from `READY`, for mention handling after a resume.
    bot_user_id: Option<String>,
}

/// `text` without any of the tokens in `token`, which for Slack holds two.
pub fn scrub_token(mut text: String, token: &str) -> String {
    for part in token.split_whitespace() {
        if text.contains(part) {
            text = text.replace(part, "[removed]");
        }
    }
    text
}

/// Slack's two tokens are kept as one secret: the bot token (`xoxb-`), a space, then the app
/// token (`xapp-`). No token holds a space.
pub fn slack_tokens(stored: &str) -> (&str, &str) {
    stored.split_once(' ').unwrap_or((stored, ""))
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

/// Short waits for news, so that beats go out and a stop is noticed.
fn short_reads(socket: &mut tungstenite::WebSocket<MaybeTlsStream<TcpStream>>) {
    let wait = Some(Duration::from_secs(1));
    let _ = match socket.get_mut() {
        MaybeTlsStream::Plain(stream) => stream.set_read_timeout(wait),
        MaybeTlsStream::Rustls(stream) => stream.get_mut().set_read_timeout(wait),
        _ => Ok(()),
    };
}

/// Slack's API: its own, or a test's on this Mac.
fn slack_api() -> String {
    let asked = api(SLACK);
    if is_loopback_api(&asked) {
        asked
    } else {
        SLACK.1.to_owned()
    }
}

/// Whether `url` is Slack's `home`, or a test's server.
fn slack_url_allowed(url: &str, home: &str) -> bool {
    let api = slack_api();
    url.starts_with(home)
        || (is_loopback_api(&api) && url.starts_with(&format!("{}/", api.trim_end_matches('/'))))
}

/// The socket address Slack gave, if it is `wss` to Slack (or `ws` to a test's server).
fn slack_socket_url(url: &str, loopback: bool) -> Option<String> {
    let url = validate_resume_gateway_url(url, loopback)?;
    let uri: tungstenite::http::Uri = url.parse().ok()?;
    let host = uri.host()?;
    (host.ends_with(".slack.com") || (loopback && is_loopback_host(host))).then_some(url)
}

/// One call of Slack's Web API.
fn slack_call(
    agent: &ureq::Agent,
    api: &str,
    method: &str,
    token: &str,
    content_type: &str,
    body: &[u8],
) -> Result<Value, DeliveryError> {
    let sent = agent
        .post(format!("{api}/{method}"))
        .header("Authorization", format!("Bearer {token}"))
        .header("Content-Type", content_type)
        .send(body);
    answer_classed(sent, token)
}

fn slack_post(agent: &ureq::Agent, token: &str, payload: &Value) -> Result<Value, DeliveryError> {
    slack_call(
        agent,
        &slack_api(),
        "chat.postMessage",
        token,
        "application/json; charset=utf-8",
        payload.to_string().as_bytes(),
    )
}

const FORM: &str = "application/x-www-form-urlencoded";

/// Slack reads `<…>` in a text as a mention or a link: what a bot writes is only words.
fn slack_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn slack_unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

fn slack_attachments(event: &Value) -> Vec<Attachment> {
    let files = event["files"].as_array().into_iter().flatten();
    files
        .take(MAX_ATTACHMENTS)
        .filter_map(|file| {
            let url = file["url_private_download"]
                .as_str()
                .or(file["url_private"].as_str())?;
            Some(Attachment {
                source: AttachmentSource::SlackUrl(url.to_owned()),
                name: file["name"].as_str().unwrap_or("file").to_owned(),
                size: file["size"].as_u64(),
                voice: file["mimetype"]
                    .as_str()
                    .is_some_and(|m| m.starts_with("audio/")),
            })
        })
        .collect()
}

/// A person's message to the bot: a direct one, or one that mentions it in a channel. `name` is
/// left as the sender's id.
fn parse_slack_event(event: &Value, me: &str, now_s: u64) -> Option<Note> {
    let chat_kind = match (event["type"].as_str()?, event["channel_type"].as_str()) {
        ("app_mention", _) => ChatKind::Group,
        ("message", Some("im")) => ChatKind::Direct,
        _ => return None,
    };
    let subtype = event["subtype"].as_str();
    if !event["bot_id"].is_null()
        || subtype.is_some_and(|s| !matches!(s, "file_share" | "thread_broadcast"))
    {
        return None;
    }
    let sender = event["user"].as_str()?;
    let ts = event["ts"].as_str()?;
    let written: u64 = ts.split('.').next()?.parse().ok()?;
    // Slack sends again what was not taken: what was written long ago is not waited for.
    if sender == me || now_s.saturating_sub(written) > STALE_S {
        return None;
    }
    let raw = event["text"].as_str().unwrap_or("");
    let stripped = (chat_kind == ChatKind::Group)
        .then(|| strip_discord_mention(raw, me))
        .flatten();
    // A client trims no space before a `/`, which is how a command gets past Slack's own.
    let text = slack_unescape(stripped.as_deref().unwrap_or(raw).trim_start());
    Some(Note::Message {
        chat: event["channel"].as_str()?.to_owned(),
        chat_kind,
        sender_id: sender.to_owned(),
        name: sender.to_owned(),
        text,
        mentioned: chat_kind == ChatKind::Group,
        reply_to_bot: false,
        attachments: slack_attachments(event),
        reply_to: Some(event["thread_ts"].as_str().unwrap_or(ts).to_owned()),
    })
}

/// A press of a button of an approval card, in a direct message only.
fn parse_slack_press(payload: &Value) -> Option<Note> {
    if payload["type"] != "block_actions" {
        return None;
    }
    let chat = payload["channel"]["id"].as_str()?;
    if !chat.starts_with('D') {
        return None;
    }
    Some(Note::Callback {
        chat: chat.to_owned(),
        callback_id: payload["trigger_id"].as_str().unwrap_or("").to_owned(),
        callback_token: payload["response_url"].as_str().unwrap_or("").to_owned(),
        data: payload["actions"][0]["action_id"].as_str()?.to_owned(),
    })
}

/// The name a person goes by in their workspace, if the app may read it.
fn slack_name(agent: &ureq::Agent, api: &str, token: &str, user: &str) -> Option<String> {
    if !user.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return None;
    }
    let body = format!("user={user}");
    let found = slack_call(agent, api, "users.info", token, FORM, body.as_bytes()).ok()?;
    let user = &found["user"];
    [
        &user["profile"]["display_name"],
        &user["real_name"],
        &user["name"],
    ]
    .into_iter()
    .filter_map(Value::as_str)
    .find(|n| !n.is_empty())
    .map(str::to_owned)
}

/// What is known of a workspace across the connections of one reader.
#[derive(Default)]
struct SlackMet {
    /// The bot's own user id.
    me: Option<String>,
    names: HashMap<String, String>,
}

fn slack(mut r: Reader) {
    let api = slack_api();
    let agent = agent(Duration::from_secs(30));
    let mut met = SlackMet::default();
    while !r.stopped() {
        if let Err(e) = slack_session(&mut r, &api, &agent, &mut met) {
            r.state(Some(e));
            r.pause();
        }
    }
}

/// One connection of Socket Mode, for as long as it holds. `Ok` when the next one is to be
/// opened at once, as Slack asks every few hours.
fn slack_session(
    r: &mut Reader,
    api: &str,
    agent: &ureq::Agent,
    met: &mut SlackMet,
) -> Result<(), String> {
    let stored = r.token.clone();
    let (bot_token, app_token) = slack_tokens(&stored);
    let me = match &met.me {
        Some(me) => me.clone(),
        None => {
            let who = slack_call(agent, api, "auth.test", bot_token, FORM, b"")
                .map_err(|e| format!("bot token: {e}"))?;
            let id = who["user_id"]
                .as_str()
                .ok_or("Slack did not say who the bot is")?;
            r.account = who["user"].as_str().map(|user| match who["team"].as_str() {
                Some(team) => format!("@{user} in {team}"),
                None => format!("@{user}"),
            });
            met.me = Some(id.to_owned());
            id.to_owned()
        }
    };
    let opened = slack_call(agent, api, "apps.connections.open", app_token, FORM, b"")
        .map_err(|e| format!("app-level token: {e}"))?;
    let url = opened["url"]
        .as_str()
        .and_then(|url| slack_socket_url(url, is_loopback_api(api)))
        .ok_or("Slack named no safe socket")?;
    let mut socket = connect_gateway(&url, app_token)?;
    short_reads(&mut socket);
    let connected = Instant::now();
    let (mut hello, mut heard, mut pinged) = (false, Instant::now(), Instant::now());
    loop {
        if r.stopped() {
            let _ = socket.close(None);
            return Ok(());
        }
        if !hello && connected.elapsed() >= GATEWAY_WAIT {
            return Err("Slack did not say hello".into());
        }
        if heard.elapsed() >= SLACK_SILENT {
            return Err("Slack stopped answering".into());
        }
        if pinged.elapsed() >= SLACK_PING {
            socket
                .send(Message::Ping(Vec::new().into()))
                .map_err(|e| gateway_broke(e, app_token))?;
            pinged = Instant::now();
        }
        let text = match socket.read() {
            Ok(Message::Text(text)) => text,
            Ok(Message::Close(_)) if hello => return Ok(()),
            Ok(Message::Close(_)) => return Err("Slack closed the connection".into()),
            Ok(_) => {
                heard = Instant::now();
                continue;
            }
            Err(tungstenite::Error::Io(e))
                if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
            {
                continue;
            }
            Err(e) => return Err(gateway_broke(e, app_token)),
        };
        heard = Instant::now();
        // Not taken by a reader that was told to stop: Slack then gives it to the next one.
        if r.stopped() {
            continue;
        }
        let envelope: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        // Taken at once: what is not is sent again.
        if let Some(id) = envelope["envelope_id"].as_str() {
            socket
                .send(Message::text(json!({"envelope_id": id}).to_string()))
                .map_err(|e| gateway_broke(e, app_token))?;
        }
        match envelope["type"].as_str() {
            Some("hello") => {
                hello = true;
                r.state(None);
            }
            Some("disconnect") => {
                let _ = socket.close(None);
                return match envelope["reason"].as_str() {
                    Some("link_disabled") => {
                        Err("Socket Mode is switched off in the Slack app's settings".into())
                    }
                    _ if hello => Ok(()),
                    _ => Err("Slack asked to reconnect".into()),
                };
            }
            Some("events_api") => {
                let event = &envelope["payload"]["event"];
                if let Some(mut note) = parse_slack_event(event, &me, now_ms() / 1000) {
                    if let Note::Message {
                        sender_id, name, ..
                    } = &mut note
                    {
                        if !met.names.contains_key(sender_id.as_str())
                            && let Some(found) = slack_name(agent, api, bot_token, sender_id)
                        {
                            met.names.insert(sender_id.clone(), found);
                        }
                        if let Some(known) = met.names.get(sender_id.as_str()) {
                            name.clone_from(known);
                        }
                    }
                    r.note(note);
                }
            }
            Some("interactive") => {
                if let Some(note) = parse_slack_press(&envelope["payload"]) {
                    r.note(note);
                }
            }
            _ => {}
        }
    }
}

fn discord(r: Reader) {
    discord_with_api(r, api(DISCORD));
}

fn discord_with_api(mut r: Reader, api: String) {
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
    short_reads(&mut socket);
    // How often the gateway wants a heartbeat, when the last went, and whether it was answered.
    let (mut every, mut last, mut answered) = (None, Instant::now(), true);
    let mut last_seq: Option<u64> = resume.as_ref().map(|s| s.seq);
    // A resumed session gets no `READY`, so the bot's own id comes along in the resume state.
    let mut bot_user_id: Option<String> = resume.as_ref().and_then(|s| s.bot_user_id.clone());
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
                    r.stop.store(true, Ordering::SeqCst);
                    log!(
                        "bot {}: discord: fatal gateway close {}; stopping reader",
                        r.bot,
                        code
                    );
                    r.note(Note::Stopped);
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
                        "intents": discord_intents(r.allow_groups),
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
                bot_user_id = data["user"]["id"].as_str().map(str::to_owned);
                r.account = data["user"]["username"].as_str().map(|u| format!("@{u}"));
                r.state(None);
                if let Some(s) = event["s"].as_u64() {
                    last_seq = Some(s);
                }
                *resume = extract_ready_resume(data, &gateway_url, allow_ws_loopback).map(
                    |(session_id, resume_gateway_url)| DiscordResumeState {
                        session_id,
                        resume_gateway_url,
                        seq: last_seq.unwrap_or(0),
                        bot_user_id: bot_user_id.clone(),
                    },
                );
            }
            (Some(0), Some("RESUMED")) => r.state(None),
            (Some(0), Some("MESSAGE_CREATE")) => {
                if let Some(note) = parse_discord_message(data, bot_user_id.as_deref()) {
                    r.note(note);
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
pub const MAX_TARGET_CHARS: usize = 500;
/// Maximum characters per single outbound message chunk (fits both Discord 2000 and Telegram 4096).
const MAX_PIECE_CHARS: usize = 1900;

fn split_pieces(text: &str) -> Vec<String> {
    // shortcut: Telegram takes 4096 UTF-16 units and Discord 2000 characters; counting
    // characters with room to spare keeps every piece under both.
    let all: Vec<char> = text.chars().collect();
    all.chunks(MAX_PIECE_CHARS)
        .map(|piece| piece.iter().collect())
        .collect()
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    // Secrets go before the cut: one cut in two would not be found afterwards.
    let redacted;
    let text = if text.chars().count() > max_chars {
        redacted = crate::log::redact(text);
        &redacted
    } else {
        text
    };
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

/// `text` with nothing left in it that a messaging service would take for an address: such a
/// service fetches one to show a preview, and the address itself can carry what was read. The
/// colon of a `://`, and a dot inside a name or a path, are bracketed; a dot that ends a sentence, and one
/// in a plain number, are left.
pub fn without_addresses(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for word in text.split_inclusive(char::is_whitespace) {
        // With a path, a port or three dots, digits after a dot are part of a host too.
        let address = word.contains(['/', '?', '#', ':']) || word.matches('.').count() >= 3;
        let mut chars = word.chars().peekable();
        let mut first = true;
        while let Some(c) = chars.next() {
            let next = chars.peek().copied().filter(|n| !n.is_whitespace());
            let splits = match c {
                '.' => next.is_some_and(|n| n.is_alphabetic() || address && n.is_alphanumeric()),
                // The other full stops a host name may be written with; in prose they end a
                // sentence, and the next one begins right after.
                '。' | '．' | '｡' => next.is_some_and(|n| n.is_ascii_alphanumeric()),
                _ => false,
            };
            if splits && !first {
                out.push_str("[.]");
            } else {
                out.push(c);
            }
            first = false;
        }
    }
    out.replace("://", "[:]//")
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
            // No preview: fetching one would send what an address carries.
            let mut body = json!({"channel": chat, "text": slack_escape(text),
                "unfurl_links": false, "unfurl_media": false});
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
                {"type": "section", "text": {"type": "plain_text", "text": piece}},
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
    let pieces = split_pieces(text);
    SENDING.fetch_add(1, Ordering::SeqCst);
    thread::spawn(move || {
        if let Err(e) = deliver(kind, &token, &chat, pieces, reply_to.as_deref()) {
            log!("{kind}: a message was not sent: {e}");
        }
        SENDING.fetch_sub(1, Ordering::SeqCst);
    });
}

/// Sends `text` to `chat` off `Core::run` and posts `Msg::OutboxResult` with the outcome
/// (with `token` scrubbed on error).
pub fn send_tracked(
    outbox_id: i64,
    kind: &'static str,
    token: &str,
    chat: &str,
    text: &str,
    tx: Sender<Msg>,
) {
    let (token, chat) = (token.to_owned(), chat.to_owned());
    let pieces = split_pieces(text);
    SENDING.fetch_add(1, Ordering::SeqCst);
    thread::spawn(move || {
        let result = deliver(kind, &token, &chat, pieces, None).map_err(|mut e| {
            e.message = scrub_token(e.message, &token);
            e
        });
        SENDING.fetch_sub(1, Ordering::SeqCst);
        let _ = tx.send(Msg::OutboxResult {
            id: outbox_id,
            result,
        });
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
    let piece = truncate_chars(text, MAX_PIECE_CHARS);
    let payload = thread_question_payload(kind, &chat, &question_id, text, reply_to);
    SENDING.fetch_add(1, Ordering::SeqCst);
    thread::spawn(move || {
        if kind == "imessage" {
            if let Err(e) = send_imessage(&chat, &piece) {
                log!("imessage: approval prompt not sent: {e}");
            }
            SENDING.fetch_sub(1, Ordering::SeqCst);
            return;
        }
        let agent = agent(Duration::from_secs(30));
        if kind == "slack" {
            if let Err(e) = slack_post(&agent, slack_tokens(&token).0, &payload) {
                log!("slack: an approval card was not sent: {e}");
            }
            SENDING.fetch_sub(1, Ordering::SeqCst);
            return;
        }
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
        if kind == "imessage" {
            SENDING.fetch_sub(1, Ordering::SeqCst);
            return;
        }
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
    if kind == "slack" {
        // Slack gives each press an address of its own to answer at; it answers in bare words.
        if !slack_url_allowed(callback_token, SLACK_HOOKS) {
            return None;
        }
        let said = json!({"response_type": "ephemeral", "replace_original": false, "text": note});
        let sent = agent
            .post(callback_token)
            .header("Content-Type", "application/json")
            .send(said.to_string().as_bytes());
        Some(match sent {
            Ok(answered) if answered.status().is_success() => Ok(Value::Null),
            Ok(answered) => Err(format!("refused ({})", answered.status())),
            Err(e) => Err(scrub_token(format!("no connection: {e}"), callback_token)),
        })
    } else if kind == "telegram" {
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
    // Neither has a typing sign a bot can show.
    if kind == "imessage" || kind == "slack" {
        return stop;
    }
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
            reply_to,
            saved,
            skipped,
        });
    });
}

fn save_inbox_file(
    bot: &str,
    inbox: &proto::dir::Dir,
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
    let clean = |text: String| scrub_token(text, token);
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
        AttachmentSource::SlackUrl(url) => {
            if !slack_url_allowed(url, SLACK_FILES) {
                return Err("attachment host not allowed".into());
            }
            url.clone()
        }
    };
    let mut request = agent.get(&url);
    if matches!(source, AttachmentSource::SlackUrl(_)) {
        let (bot_token, _) = slack_tokens(token);
        request = request.header("Authorization", format!("Bearer {bot_token}"));
    }
    let response = request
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

fn deliver(
    kind: &str,
    token: &str,
    chat: &str,
    pieces: Vec<String>,
    reply_to: Option<&str>,
) -> Result<(), DeliveryError> {
    let agent = agent(Duration::from_secs(30));
    for (n, piece) in pieces.into_iter().enumerate() {
        // Both let a bot write about once a second to one chat.
        if n > 0 {
            thread::sleep(Duration::from_secs(1));
        }
        if kind == "imessage" {
            send_imessage(chat, &piece)
                .map_err(|e| DeliveryError::transient(scrub_token(e, token)))?;
            continue;
        }
        let payload = thread_message_payload(kind, chat, &piece, reply_to);
        if kind == "slack" {
            slack_post(&agent, slack_tokens(token).0, &payload)?;
            continue;
        }
        let sent = if kind == "telegram" {
            agent
                .post(format!("{}/bot{token}/sendMessage", api(TELEGRAM)))
                .header("Content-Type", "application/json")
                .send(payload.to_string().as_bytes())
        } else {
            // The chat's id becomes part of the address: digits or nothing.
            if !chat.bytes().all(|b| b.is_ascii_digit()) {
                return Err(DeliveryError {
                    class: FailClass::Permanent,
                    message: "invalid discord chat id".to_owned(),
                });
            }
            agent
                .post(format!("{}/channels/{chat}/messages", api(DISCORD)))
                .header("Authorization", format!("Bot {token}"))
                .header("User-Agent", DISCORD_AGENT)
                .header("Content-Type", "application/json")
                .send(payload.to_string().as_bytes())
        };
        answer_classed(sent, token)?;
    }
    Ok(())
}

/// Polls macOS Messages (`~/Library/Messages/chat.db` or `$BATE_IMESSAGE_DB`) read-only for
/// new incoming messages matching the owner-only allowlist stored in `r.token` (comma-separated
/// phone numbers / Apple IDs, e.g. `+15551234567,owner@icloud.com`).
fn imessage(mut r: Reader) {
    let allowed: Vec<String> = r
        .token
        .split(',')
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    if allowed.is_empty() {
        r.state(Some(
            "imessage requires at least one allowlisted owner handle (phone or email)".into(),
        ));
        r.wait_for_stop();
        return;
    }
    let db_path = std::env::var_os("BATE_IMESSAGE_DB")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let home = std::env::var_os("HOME").unwrap_or_default();
            PathBuf::from(home).join("Library/Messages/chat.db")
        });
    let mut last_rowid: i64 = -1;
    while !r.stopped() {
        let conn = rusqlite::Connection::open_with_flags(
            &db_path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        );
        let conn = match conn {
            Ok(c) => {
                r.state(None);
                c
            }
            Err(e) => {
                r.state(Some(format!(
                    "cannot read Messages database ({}): grant Full Disk Access or check path",
                    e
                )));
                r.pause();
                continue;
            }
        };
        if last_rowid < 0 {
            last_rowid = conn
                .query_row("SELECT COALESCE(MAX(ROWID), 0) FROM message", [], |row| {
                    row.get(0)
                })
                .unwrap_or(0);
        }
        let query = "SELECT m.ROWID, COALESCE(h.id, ''), COALESCE(m.text, '') \
                     FROM message m LEFT JOIN handle h ON m.handle_id = h.ROWID \
                     WHERE m.ROWID > ?1 AND m.is_from_me = 0 \
                     ORDER BY m.ROWID ASC LIMIT 25";
        if let Ok(mut stmt) = conn.prepare(query)
            && let Ok(rows) = stmt.query_map([last_rowid], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
        {
            for row in rows.flatten() {
                let (rowid, handle, text) = row;
                last_rowid = last_rowid.max(rowid);
                let normalized = handle.trim().to_ascii_lowercase();
                // Owner-only allowlist enforced before any event reaches Core.
                if !allowed.iter().any(|a| a == &normalized) {
                    continue;
                }
                if text.trim().is_empty() {
                    continue;
                }
                r.note(Note::Message {
                    chat: handle.clone(),
                    chat_kind: ChatKind::Direct,
                    sender_id: handle.clone(),
                    name: handle,
                    text,
                    mentioned: false,
                    reply_to_bot: false,
                    attachments: Vec::new(),
                    reply_to: None,
                });
            }
        }
        for _ in 0..10 {
            if r.stopped() {
                break;
            }
            thread::sleep(Duration::from_millis(200));
        }
    }
}

/// Sends an iMessage via `BATE_IMESSAGE_SEND_CMD` (for deterministic tests) or macOS `osascript`
/// passing recipient and body strictly as argv parameters (zero AppleScript injection).
fn send_imessage(chat: &str, text: &str) -> Result<(), String> {
    if let Ok(cmd) = std::env::var("BATE_IMESSAGE_SEND_CMD")
        && !cmd.trim().is_empty()
    {
        let status = Command::new(cmd.trim())
            .args([chat, text])
            .stdin(Stdio::null())
            .status()
            .map_err(|e| format!("send command failed: {e}"))?;
        return if status.success() {
            Ok(())
        } else {
            Err(format!("send command exited with {status}"))
        };
    }
    const SCRIPT: &str = r#"on run argv
  set targetBuddy to item 1 of argv
  set msgBody to item 2 of argv
  tell application "Messages"
    set targetService to 1st account whose service type = iMessage
    set targetHandle to participant targetBuddy of targetService
    send msgBody to targetHandle
  end tell
end run"#;
    let out = Command::new("/usr/bin/osascript")
        .args(["-e", SCRIPT, "--", chat, text])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("osascript failed: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::os::unix::fs::PermissionsExt;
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
            allow_groups: false,
            tx,
            stop: Arc::new(AtomicBool::new(false)),
            account: None,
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
    fn an_address_is_broken_and_ordinary_text_is_not() {
        for (text, clean) in [
            (
                "see https://a.example/x?d=1.",
                "see https[:]//a[.]example/x?d=1.",
            ),
            (
                "(www.a.example)\nor 10.0.0.1",
                "(www[.]a[.]example)\nor 10[.]0[.]0[.]1",
            ),
            ("x@a.example, a。example", "x@a[.]example, a[.]example"),
            (
                "It is 3.50. Done... 今天。明天",
                "It is 3.50. Done... 今天。明天",
            ),
        ] {
            assert_eq!(without_addresses(text), clean);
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
    fn discord_resume_payload_matches_opcode_6_shape() {
        let token = synthetic_token();
        let state = DiscordResumeState {
            session_id: "sess-42".to_owned(),
            resume_gateway_url: "wss://gateway-us-east1-d.discord.gg".to_owned(),
            seq: 99,
            bot_user_id: None,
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
                        "user": {"id": "bot-self"},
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
                bot_user_id: Some("bot-self".to_owned()),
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
                bot_user_id: None,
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
            bot_user_id: None,
        };
        let mut resume = Some(initial_state.clone());

        // 1. INVALID_SESSION(true) keeps resume state intact.
        let _ = discord_session(&mut reader, api_base, &http, &mut resume).unwrap_err();
        assert_eq!(resume, Some(initial_state));

        // 2. RESUMED clears prior error state; subsequent close 4007 clears resume state.
        reader.state(Some("prior disconnect".into()));
        let _ = discord_session(&mut reader, api_base, &http, &mut resume).unwrap_err();
        assert!(matches!(reader.told, Some(Ok(_))), "{:?}", reader.told);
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
            bot_user_id: None,
        });
        let err = discord_session(&mut reader, api_base, &http, &mut dead_resume).unwrap_err();
        assert!(!err.contains(&token));
        assert_eq!(dead_resume, None);
    }

    #[test]
    fn trust_policy_defaults_to_deny_groups_and_deserializes_backward_compatibly() {
        assert!(!ChannelTrustPolicy::default().allow_groups);
        let from_empty: ChannelTrustPolicy = serde_json::from_str("{}").unwrap();
        assert!(!from_empty.allow_groups);
        let enabled: ChannelTrustPolicy =
            serde_json::from_str(r#"{"allow_groups": true}"#).unwrap();
        assert!(enabled.allow_groups);
        let disabled: ChannelTrustPolicy =
            serde_json::from_str(r#"{"allow_groups": false}"#).unwrap();
        assert!(!disabled.allow_groups);
    }

    #[test]
    fn evaluate_inbound_trust_exhaustive_matrix() {
        #[derive(Clone, Copy, Debug)]
        enum SenderRole {
            Owner,
            NonOwner,
            Unpaired,
        }

        #[derive(Clone, Copy, Debug)]
        enum Signal {
            Mentioned,
            ReplyToBot,
            Unmentioned,
        }

        let chat_kinds = [ChatKind::Direct, ChatKind::Group];
        let roles = [
            SenderRole::Owner,
            SenderRole::NonOwner,
            SenderRole::Unpaired,
        ];
        let policies = [false, true];
        let signals = [Signal::Mentioned, Signal::ReplyToBot, Signal::Unmentioned];

        let mut checked = 0usize;
        for chat_kind in chat_kinds {
            for role in roles {
                let (sender_id, owner_id) = match role {
                    SenderRole::Owner => ("100", Some("100")),
                    SenderRole::NonOwner => ("200", Some("100")),
                    SenderRole::Unpaired => ("100", None),
                };
                for allow_groups in policies {
                    let policy = ChannelTrustPolicy { allow_groups };
                    for signal in signals {
                        let (mentioned, reply_to_bot) = match signal {
                            Signal::Mentioned => (true, false),
                            Signal::ReplyToBot => (false, true),
                            Signal::Unmentioned => (false, false),
                        };
                        let ctx = InboundContext {
                            chat_kind,
                            sender_id,
                            owner_id,
                            mentioned,
                            reply_to_bot,
                        };
                        let expected = match chat_kind {
                            ChatKind::Direct => match role {
                                SenderRole::Owner => TrustDecision::Accept,
                                SenderRole::NonOwner => TrustDecision::RejectUntrustedSender,
                                SenderRole::Unpaired => TrustDecision::NeedsPairing,
                            },
                            ChatKind::Group => {
                                if !allow_groups {
                                    TrustDecision::IgnoreGroupDisabled
                                } else {
                                    match role {
                                        SenderRole::Owner => match signal {
                                            Signal::Mentioned | Signal::ReplyToBot => {
                                                TrustDecision::Accept
                                            }
                                            Signal::Unmentioned => {
                                                TrustDecision::IgnoreGroupUnmentioned
                                            }
                                        },
                                        SenderRole::NonOwner | SenderRole::Unpaired => {
                                            TrustDecision::RejectUntrustedSender
                                        }
                                    }
                                }
                            }
                        };
                        assert_eq!(
                            evaluate_inbound_trust(policy, &ctx),
                            expected,
                            "cell failed: chat_kind={chat_kind:?} role={role:?} allow_groups={allow_groups} signal={signal:?}"
                        );
                        checked += 1;
                    }
                }
            }
        }
        assert_eq!(checked, 36);

        // Both mentioned and reply_to_bot for owner in enabled group -> Accept.
        let both = InboundContext {
            chat_kind: ChatKind::Group,
            sender_id: "100",
            owner_id: Some("100"),
            mentioned: true,
            reply_to_bot: true,
        };
        assert_eq!(
            evaluate_inbound_trust(ChannelTrustPolicy { allow_groups: true }, &both),
            TrustDecision::Accept
        );

        // Empty sender_id is never trusted even if owner_id is Some("").
        let empty_group = InboundContext {
            chat_kind: ChatKind::Group,
            sender_id: "",
            owner_id: Some(""),
            mentioned: true,
            reply_to_bot: true,
        };
        assert_eq!(
            evaluate_inbound_trust(ChannelTrustPolicy { allow_groups: true }, &empty_group),
            TrustDecision::RejectUntrustedSender
        );
        let empty_dm = InboundContext {
            chat_kind: ChatKind::Direct,
            sender_id: "",
            owner_id: Some(""),
            mentioned: false,
            reply_to_bot: false,
        };
        assert_eq!(
            evaluate_inbound_trust(ChannelTrustPolicy::default(), &empty_dm),
            TrustDecision::RejectUntrustedSender
        );
    }

    #[test]
    fn strip_telegram_mention_handles_boundaries_case_unicode_and_empty() {
        assert_eq!(
            strip_telegram_mention("@Bot: hi", "bot"),
            Some("hi".to_owned())
        );
        assert_eq!(
            strip_telegram_mention("@BOT, check status", "bot"),
            Some("check status".to_owned())
        );
        assert_eq!(
            strip_telegram_mention("hi @bot", "Bot"),
            Some("hi".to_owned())
        );
        assert_eq!(
            strip_telegram_mention("hey @Bot, can you help?", "bot"),
            Some("hey can you help?".to_owned())
        );
        assert_eq!(
            strip_telegram_mention("@my_bot hi @MY_BOT", "@my_bot"),
            Some("hi".to_owned())
        );
        // Email-like prefixes and longer usernames must NOT match.
        assert_eq!(strip_telegram_mention("a@bot", "bot"), None);
        assert_eq!(strip_telegram_mention("user.name@bot", "bot"), None);
        assert_eq!(strip_telegram_mention("user-1@bot", "bot"), None);
        assert_eq!(strip_telegram_mention("user+tag@bot", "bot"), None);
        assert_eq!(strip_telegram_mention("@bot2 hi", "bot"), None);
        assert_eq!(strip_telegram_mention("@bot_extra hi", "bot"), None);
        assert_eq!(strip_telegram_mention("@botextra", "bot"), None);
        assert_eq!(strip_telegram_mention("hello world", "bot"), None);
        assert_eq!(strip_telegram_mention("@bot hi", ""), None);
        assert_eq!(strip_telegram_mention("@bot hi", "@"), None);
        // Unicode safety across multi-byte characters and astral emojis.
        assert_eq!(
            strip_telegram_mention("héllo @Bot café", "bot"),
            Some("héllo café".to_owned())
        );
        assert_eq!(
            strip_telegram_mention("👋 @Bot こんにちは", "bot"),
            Some("👋 こんにちは".to_owned())
        );
        // Empty after strip still reports mention detected with empty text.
        assert_eq!(strip_telegram_mention("@bot", "bot"), Some(String::new()));
        assert_eq!(
            strip_telegram_mention("  @Bot:  ", "bot"),
            Some(String::new())
        );
        assert_eq!(strip_telegram_mention("@bot,", "bot"), Some(String::new()));
    }

    #[test]
    fn strip_discord_mention_handles_plain_nick_multiple_unicode_and_empty() {
        assert_eq!(
            strip_discord_mention("<@123> hi", "123"),
            Some("hi".to_owned())
        );
        assert_eq!(
            strip_discord_mention("<@!123> hi", "123"),
            Some("hi".to_owned())
        );
        assert_eq!(
            strip_discord_mention("<@123>: check disk", "123"),
            Some("check disk".to_owned())
        );
        assert_eq!(
            strip_discord_mention("<@!123>, check disk", "123"),
            Some("check disk".to_owned())
        );
        assert_eq!(
            strip_discord_mention("<@123> hello <@!123> world", "123"),
            Some("hello world".to_owned())
        );
        // Longer IDs must NOT match.
        assert_eq!(strip_discord_mention("<@1234> hi", "123"), None);
        assert_eq!(strip_discord_mention("<@!1234> hi", "123"), None);
        assert_eq!(strip_discord_mention("hello world", "123"), None);
        assert_eq!(strip_discord_mention("<@123> hi", ""), None);
        // Unicode safety.
        assert_eq!(
            strip_discord_mention("👋 <@123> こんにちは <@!123>", "123"),
            Some("👋 こんにちは".to_owned())
        );
        // Empty after strip.
        assert_eq!(strip_discord_mention("<@123>", "123"), Some(String::new()));
        assert_eq!(
            strip_discord_mention("  <@!123>  ", "123"),
            Some(String::new())
        );
    }

    #[test]
    fn parse_telegram_message_and_guardrail_matrix() {
        let now_s = 1_700_000_000u64;
        // Group mention strips @bot and detects mentioned=true.
        let group_mention = json!({
            "date": now_s,
            "chat": {"id": -10055, "type": "supergroup"},
            "from": {"id": 7, "is_bot": false, "first_name": "Ada"},
            "text": "@MyBot: check builds"
        });
        let Some(Note::Message {
            chat,
            chat_kind,
            sender_id,
            text,
            mentioned,
            reply_to_bot,
            ..
        }) = parse_telegram_message(&group_mention, now_s, Some(999), Some("mybot"))
        else {
            panic!("expected Note::Message");
        };
        assert_eq!(chat, "-10055");
        assert_eq!(chat_kind, ChatKind::Group);
        assert_eq!(sender_id, "7");
        assert_eq!(text, "check builds");
        assert!(mentioned);
        assert!(!reply_to_bot);
        assert_eq!(
            evaluate_inbound_trust(
                ChannelTrustPolicy { allow_groups: true },
                &InboundContext {
                    chat_kind,
                    sender_id: &sender_id,
                    owner_id: Some("7"),
                    mentioned,
                    reply_to_bot,
                },
            ),
            TrustDecision::Accept
        );
        assert_eq!(
            evaluate_inbound_trust(
                ChannelTrustPolicy { allow_groups: true },
                &InboundContext {
                    chat_kind,
                    sender_id: &sender_id,
                    owner_id: Some("8"),
                    mentioned,
                    reply_to_bot,
                },
            ),
            TrustDecision::RejectUntrustedSender
        );
        assert_eq!(
            evaluate_inbound_trust(
                ChannelTrustPolicy {
                    allow_groups: false
                },
                &InboundContext {
                    chat_kind,
                    sender_id: &sender_id,
                    owner_id: Some("7"),
                    mentioned,
                    reply_to_bot,
                },
            ),
            TrustDecision::IgnoreGroupDisabled
        );

        // Group reply to bot's own message sets reply_to_bot=true.
        let group_reply = json!({
            "date": now_s,
            "chat": {"id": -10055, "type": "group"},
            "from": {"id": 7, "is_bot": false, "first_name": "Ada"},
            "reply_to_message": {"from": {"id": 999, "is_bot": true}},
            "text": "follow up"
        });
        let Some(Note::Message {
            chat_kind,
            mentioned,
            reply_to_bot,
            text,
            ..
        }) = parse_telegram_message(&group_reply, now_s, Some(999), Some("mybot"))
        else {
            panic!("expected Note::Message");
        };
        assert_eq!(chat_kind, ChatKind::Group);
        assert!(!mentioned);
        assert!(reply_to_bot);
        assert_eq!(text, "follow up");

        // Group bot_command entity (/run@mybot report) strips @mybot and marks mentioned.
        let group_cmd = json!({
            "date": now_s,
            "chat": {"id": -10055, "type": "group"},
            "from": {"id": 7, "is_bot": false, "first_name": "Ada"},
            "text": "/run@MyBot report",
            "entities": [{"type": "bot_command", "offset": 0, "length": 10}]
        });
        let Some(Note::Message {
            mentioned, text, ..
        }) = parse_telegram_message(&group_cmd, now_s, Some(999), Some("mybot"))
        else {
            panic!("expected Note::Message");
        };
        assert!(mentioned);
        assert_eq!(text, "/run report");

        // Bot-authored and stale Telegram messages are ignored.
        let from_bot = json!({
            "date": now_s,
            "chat": {"id": -10055, "type": "group"},
            "from": {"id": 999, "is_bot": true, "first_name": "Bot"},
            "text": "@mybot hi"
        });
        assert!(parse_telegram_message(&from_bot, now_s, Some(999), Some("mybot")).is_none());
        let stale = json!({
            "date": now_s - STALE_S - 10,
            "chat": {"id": 7, "type": "private"},
            "from": {"id": 7, "is_bot": false, "first_name": "Ada"},
            "text": "old"
        });
        assert!(parse_telegram_message(&stale, now_s, Some(999), Some("mybot")).is_none());
    }

    #[test]
    fn parse_discord_message_and_intents() {
        assert_eq!(discord_intents(false), 1 << 12);
        assert_eq!(discord_intents(true), (1 << 12) | (1 << 9) | (1 << 15));

        // Guild message with nickname mention strips <@!id>.
        let guild_msg = json!({
            "channel_id": "900",
            "guild_id": "42",
            "content": "<@!555> deploy status",
            "author": {"id": "77", "username": "owner", "global_name": "Owner"}
        });
        let Some(Note::Message {
            chat,
            chat_kind,
            sender_id,
            text,
            mentioned,
            reply_to_bot,
            ..
        }) = parse_discord_message(&guild_msg, Some("555"))
        else {
            panic!("expected Note::Message");
        };
        assert_eq!(chat, "900");
        assert_eq!(chat_kind, ChatKind::Group);
        assert_eq!(sender_id, "77");
        assert_eq!(text, "deploy status");
        assert!(mentioned);
        assert!(!reply_to_bot);

        // Guild reply to bot sets reply_to_bot=true even without mention.
        let guild_reply = json!({
            "channel_id": "900",
            "guild_id": "42",
            "content": "thanks, run it again",
            "author": {"id": "77", "username": "owner"},
            "referenced_message": {"author": {"id": "555", "bot": true}}
        });
        let Some(Note::Message {
            chat_kind,
            mentioned,
            reply_to_bot,
            text,
            ..
        }) = parse_discord_message(&guild_reply, Some("555"))
        else {
            panic!("expected Note::Message");
        };
        assert_eq!(chat_kind, ChatKind::Group);
        assert!(!mentioned);
        assert!(reply_to_bot);
        assert_eq!(text, "thanks, run it again");

        // Bot-authored Discord messages are ignored.
        let bot_msg = json!({
            "channel_id": "900",
            "guild_id": "42",
            "content": "<@555> loop",
            "author": {"id": "88", "username": "otherbot", "bot": true}
        });
        assert!(parse_discord_message(&bot_msg, Some("555")).is_none());
    }

    #[test]
    fn utf16_range_to_bytes_rejects_empty_surrogate_and_oob_ranges_without_panicking() {
        // Zero-length entities must return None (never inverted start > end).
        for offset in [0, 1, 5, 99] {
            assert_eq!(utf16_range_to_bytes("hello", offset, 0), None);
        }
        // Mid-surrogate emoji (🚀 is 2 UTF-16 code units, 4 UTF-8 bytes) and OOB ranges.
        let emoji = "🚀/run@batebot hi";
        assert_eq!(utf16_range_to_bytes(emoji, 1, 5), None);
        assert_eq!(utf16_range_to_bytes(emoji, 0, 1), None);
        assert_eq!(utf16_range_to_bytes(emoji, 2, 12), Some((4, 16)));
        assert_eq!(utf16_range_to_bytes(emoji, 2, 999), None);
        assert_eq!(utf16_range_to_bytes(emoji, usize::MAX, 1), None);
        // Untrusted Telegram bot_command entity with length 0 does not panic.
        let zero_len_msg = json!({
            "text": "hello /run@batebot",
            "entities": [{"type": "bot_command", "offset": 1, "length": 0}]
        });
        assert_eq!(
            strip_telegram_bot_command_mention(&zero_len_msg, "hello /run@batebot", "batebot"),
            None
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

    #[test]
    fn coalescer_busy_burst_sends_single_ack_and_coalesces_fifo_across_chats() {
        let mut c = ChannelCoalescer::new(0);

        // 3 rapid messages from the same (bot, kind, chat) while busy -> 1 ack, 1 coalesced turn.
        assert_eq!(
            c.enqueue_busy("b1", "telegram", "7", "first".into()),
            BusyEnqueue::Queued { send_ack: true }
        );
        assert_eq!(
            c.enqueue_busy("b1", "telegram", "7", "second".into()),
            BusyEnqueue::Queued { send_ack: false }
        );
        assert_eq!(
            c.enqueue_busy("b1", "telegram", "7", "third".into()),
            BusyEnqueue::Queued { send_ack: false }
        );

        // A second chat on the same bot gets its own single ack and preserves FIFO behind chat 7.
        assert_eq!(
            c.enqueue_busy("b1", "discord", "99", "other-1".into()),
            BusyEnqueue::Queued { send_ack: true }
        );
        assert_eq!(
            c.enqueue_busy("b1", "discord", "99", "other-2".into()),
            BusyEnqueue::Queued { send_ack: false }
        );
        // Another message from chat 7 joins chat 7's head batch without a second ack.
        assert_eq!(
            c.enqueue_busy("b1", "telegram", "7", "fourth".into()),
            BusyEnqueue::Queued { send_ack: false }
        );

        // First drain pops chat 7 coalesced.
        assert_eq!(
            c.drain_busy("b1"),
            Some((
                "telegram",
                "7".to_owned(),
                "first\nsecond\nthird\nfourth".to_owned()
            ))
        );
        // Second drain pops discord chat 99 coalesced.
        assert_eq!(
            c.drain_busy("b1"),
            Some(("discord", "99".to_owned(), "other-1\nother-2".to_owned()))
        );
        assert_eq!(c.drain_busy("b1"), None);

        // After draining, the ack flag for (b1, telegram, 7) is reset for the next busy turn.
        assert_eq!(
            c.enqueue_busy("b1", "telegram", "7", "next-turn".into()),
            BusyEnqueue::Queued { send_ack: true }
        );
        c.remove_bot("b1");
        assert_eq!(c.drain_busy("b1"), None);
    }

    #[test]
    fn coalescer_enforces_20_message_and_32_kib_byte_caps() {
        // Count cap: 20 messages succeed, 21st returns QueueFull.
        let mut c = ChannelCoalescer::new(0);
        for i in 0..MAX_COALESCE_MESSAGES {
            assert_eq!(
                c.enqueue_busy("b1", "telegram", "7", format!("m{i}")),
                BusyEnqueue::Queued { send_ack: i == 0 }
            );
        }
        assert_eq!(
            c.enqueue_busy("b1", "telegram", "7", "overflow".into()),
            BusyEnqueue::QueueFull
        );
        // Distinct chat on the same bot is isolated and still accepted.
        assert_eq!(
            c.enqueue_busy("b1", "telegram", "8", "isolated".into()),
            BusyEnqueue::Queued { send_ack: true }
        );

        // Joined-byte cap: two 16 KiB messages plus '\n' = 32 KiB + 1 -> second overflows.
        let mut bytes_c = ChannelCoalescer::new(0);
        let half = "a".repeat(16 * 1024);
        assert_eq!(
            bytes_c.enqueue_busy("b1", "telegram", "7", half.clone()),
            BusyEnqueue::Queued { send_ack: true }
        );
        assert_eq!(
            bytes_c.enqueue_busy("b1", "telegram", "7", half),
            BusyEnqueue::QueueFull
        );
        // Exact boundary (16 KiB + '\n' + (16 KiB - 1) == 32 KiB) fits.
        let exact_fit = "b".repeat(16 * 1024 - 1);
        assert_eq!(
            bytes_c.enqueue_busy("b1", "telegram", "7", exact_fit),
            BusyEnqueue::Queued { send_ack: false }
        );
        let (_, _, joined) = bytes_c.drain_busy("b1").unwrap();
        assert_eq!(joined.len(), MAX_COALESCE_BYTES);
    }

    #[test]
    fn coalescer_idle_debounce_zero_immediate_and_fake_clock_window() {
        // Default 0ms debounce passes through immediately with no scheduled flush.
        let mut immediate = ChannelCoalescer::new(0);
        assert_eq!(
            immediate.push_idle("b1", "telegram", "7", "hi".into(), 1_000),
            IdleEnqueue::Ready("hi".into())
        );
        assert_eq!(immediate.next_flush_ms(), None);

        // 500ms debounce buffers at t0 and flushes at t0 + 500 (never before).
        let t0 = 10_000;
        let mut debounced = ChannelCoalescer::new(500);
        assert_eq!(
            debounced.push_idle("b1", "telegram", "7", "part 1".into(), t0),
            IdleEnqueue::Buffered
        );
        assert_eq!(debounced.next_flush_ms(), Some(t0 + 500));
        assert!(debounced.take_due_idle(t0 + 499).is_empty());

        let due = debounced.take_due_idle(t0 + 500);
        assert_eq!(
            due,
            vec![CoalescedBatch {
                bot: "b1".to_owned(),
                kind: "telegram",
                chat: "7".to_owned(),
                messages: vec!["part 1".to_owned()],
            }]
        );
        assert_eq!(debounced.next_flush_ms(), None);

        // Multi-message burst extends trailing edge and promotes cleanly if bot becomes busy.
        assert_eq!(
            debounced.push_idle("b1", "telegram", "7", "a".into(), t0),
            IdleEnqueue::Buffered
        );
        assert_eq!(
            debounced.push_idle("b1", "telegram", "7", "b".into(), t0 + 200),
            IdleEnqueue::Buffered
        );
        assert_eq!(debounced.next_flush_ms(), Some(t0 + 700));
        assert!(debounced.take_due_idle(t0 + 500).is_empty());
        assert_eq!(
            debounced.enqueue_busy("b1", "telegram", "7", "c".into()),
            BusyEnqueue::Queued { send_ack: true }
        );
        assert_eq!(debounced.next_flush_ms(), None);
        assert_eq!(
            debounced.drain_busy("b1"),
            Some(("telegram", "7".to_owned(), "a\nb\nc".to_owned()))
        );

        // remove_bot clears idle buffers too.
        assert_eq!(
            debounced.push_idle("b2", "telegram", "7", "drop me".into(), t0),
            IdleEnqueue::Buffered
        );
        debounced.remove_bot("b2");
        assert_eq!(debounced.next_flush_ms(), None);
    }

    #[test]
    fn outbox_waits_stay_in_jitter_bounds_and_grow_per_attempt() {
        let mut last_hi = 0;
        for attempt in 0..OUTBOX_MAX_ATTEMPTS {
            let hi = (OUTBOX_BASE_MS * 4u64.pow(attempt)).min(OUTBOX_CAP_MS);
            for rand in [0, 1, u64::MAX / 2, u64::MAX] {
                let wait = outbox_wait_ms(FailClass::Transient, attempt, None, rand).unwrap();
                assert!((OUTBOX_MIN_MS..=hi).contains(&wait), "{attempt}: {wait}");
            }
            assert_eq!(
                outbox_wait_ms(FailClass::Transient, attempt, None, 0),
                Some(OUTBOX_MIN_MS)
            );
            assert_eq!(
                outbox_wait_ms(FailClass::Transient, attempt, None, hi - OUTBOX_MIN_MS),
                Some(hi)
            );
            assert!(hi > last_hi || hi == OUTBOX_CAP_MS);
            last_hi = hi;
        }
        assert_eq!(last_hi, OUTBOX_CAP_MS);
        // Far past the table: no overflow, still capped.
        let wait = outbox_wait_ms(FailClass::Transient, u32::MAX, None, u64::MAX).unwrap();
        assert!(wait <= OUTBOX_CAP_MS);
    }

    #[test]
    fn outbox_permanent_has_no_wait_and_rate_limited_waits_at_least_as_asked() {
        assert_eq!(outbox_wait_ms(FailClass::Permanent, 0, None, 7), None);
        assert_eq!(outbox_wait_ms(FailClass::Permanent, 0, Some(10), 7), None);
        let asked = 20 * 60_000;
        for rand in [0, 12_345, u64::MAX] {
            let wait = outbox_wait_ms(FailClass::RateLimited(asked), 0, None, rand).unwrap();
            assert!(wait >= asked, "{wait}");
        }
        assert_eq!(
            outbox_wait_ms(FailClass::RateLimited(u64::MAX), 0, None, 0),
            Some(OUTBOX_CAP_MS)
        );
        // The fixed test wait has no jitter but still honours a longer ask.
        assert_eq!(
            outbox_wait_ms(FailClass::Transient, 3, Some(40), 99),
            Some(40)
        );
        assert_eq!(
            outbox_wait_ms(FailClass::RateLimited(1_000), 3, Some(40), 99),
            Some(1_000)
        );
    }

    #[test]
    fn parse_channel_command_covers_all_commands_mentions_case_and_ignores_paths_or_extra_args() {
        assert_eq!(parse_channel_command("/help"), Some(ChannelCommand::Help));
        assert_eq!(
            parse_channel_command("/status"),
            Some(ChannelCommand::Status)
        );
        assert_eq!(parse_channel_command("/usage"), Some(ChannelCommand::Usage));
        assert_eq!(
            parse_channel_command("/compact"),
            Some(ChannelCommand::Compact)
        );
        assert_eq!(parse_channel_command("/new"), Some(ChannelCommand::New));
        assert_eq!(parse_channel_command("/stop"), Some(ChannelCommand::Stop));
        assert_eq!(
            parse_channel_command("/btw what is the port?"),
            Some(ChannelCommand::Btw("what is the port?".to_owned()))
        );

        // Case-insensitivity and surrounding whitespace.
        assert_eq!(
            parse_channel_command("  /STATUS \n"),
            Some(ChannelCommand::Status)
        );
        assert_eq!(parse_channel_command("\t/Help"), Some(ChannelCommand::Help));
        assert_eq!(parse_channel_command("/USAGE"), Some(ChannelCommand::Usage));
        assert_eq!(
            parse_channel_command("/CoMpAcT"),
            Some(ChannelCommand::Compact)
        );
        assert_eq!(parse_channel_command("/NEW"), Some(ChannelCommand::New));
        assert_eq!(parse_channel_command("/STOP"), Some(ChannelCommand::Stop));

        // Telegram-style @bot_username suffix stripping.
        assert_eq!(
            parse_channel_command("/status@my_bot"),
            Some(ChannelCommand::Status)
        );
        assert_eq!(
            parse_channel_command("/Usage@BateBot  "),
            Some(ChannelCommand::Usage)
        );
        assert_eq!(
            parse_channel_command("/btw@my_bot   keep  inner\nspacing  "),
            Some(ChannelCommand::Btw("keep  inner\nspacing".to_owned()))
        );
        assert_eq!(
            parse_channel_command("/btw"),
            Some(ChannelCommand::Btw(String::new()))
        );
        assert_eq!(
            parse_channel_command("/BTW@my_bot   "),
            Some(ChannelCommand::Btw(String::new()))
        );

        // Paths, unknown commands, extra args on argument-less commands, and malformed tokens pass through.
        for ignored in [
            "",
            "hello",
            "status",
            "/",
            "/foo",
            "/run daily",
            "/usr/bin/ls",
            "/etc/hosts",
            "/status/sub",
            "/new project plan",
            "/status extra",
            "/usage today",
            "/compact now",
            "/stop everything",
            "/help me",
            "/@bot",
            "/status@",
            "/status@a@b",
            "/btw@a/b question",
        ] {
            assert_eq!(
                parse_channel_command(ignored),
                None,
                "expected None for {ignored:?}"
            );
        }
    }

    #[test]
    fn discord_reader_exits_cleanly_without_reconnecting_on_fatal_close_4004() {
        let token = synthetic_token();
        let api_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let ws_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let api_base = format!("http://{}", api_listener.local_addr().unwrap());
        let ws_url = format!("ws://{}", ws_listener.local_addr().unwrap());

        let api_hits = Arc::new(AtomicUsize::new(0));
        let api_hits_srv = api_hits.clone();
        let ws_url_for_api = ws_url.clone();
        let api_server = thread::spawn(move || {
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
                api_hits_srv.fetch_add(1, Ordering::SeqCst);
            }
            let body = json!({"url": ws_url_for_api, "shards": 1}).to_string();
            write!(
                stream,
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
            stream.flush().unwrap();
        });

        let ws_hits = Arc::new(AtomicUsize::new(0));
        let ws_hits_srv = ws_hits.clone();
        let ws_server = thread::spawn(move || {
            let (stream, _) = ws_listener.accept().unwrap();
            ws_hits_srv.fetch_add(1, Ordering::SeqCst);
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut ws = tungstenite::accept(stream).unwrap();
            ws_send(
                &mut ws,
                &json!({"op": 10, "d": {"heartbeat_interval": 60_000}}),
            );
            let identify = ws_read_json(&mut ws);
            let _ = ws.close(Some(CloseFrame {
                code: 4004u16.into(),
                reason: "Authentication failed".into(),
            }));
            let _ = ws.flush();
            while ws.read().is_ok() {}
            identify
        });

        let (reader, rx) = test_reader(&token);
        let stop = reader.stop.clone();
        let reader_thread = thread::spawn(move || discord_with_api(reader, api_base));

        reader_thread.join().unwrap();
        let identify = ws_server.join().unwrap();
        api_server.join().unwrap();

        assert!(stop.load(Ordering::SeqCst));
        assert_eq!(identify["op"], 2);
        assert_eq!(api_hits.load(Ordering::SeqCst), 1);
        assert_eq!(ws_hits.load(Ordering::SeqCst), 1);

        let notes: Vec<Note> = rx
            .try_iter()
            .filter_map(|msg| match msg {
                Msg::Channel { note, .. } => Some(note),
                _ => None,
            })
            .collect();
        let state_pos = notes.iter().position(
            |n| matches!(n, Note::State(Err(err)) if err.contains("4004") && !err.contains(&token)),
        );
        let stopped_pos = notes.iter().position(|n| matches!(n, Note::Stopped));
        assert!(
            matches!((state_pos, stopped_pos), (Some(s), Some(e)) if s < e),
            "expected State(4004) before Stopped"
        );
    }

    fn synthetic_secret(name: &str, value: &str) -> browser::Secret {
        browser::Secret {
            name: name.to_owned(),
            site: "example.com".to_owned(),
            profile: String::new(),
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
