//! The model providers: the OpenAI-compatible streaming chat API (LM Studio, Ollama,
//! llama.cpp server, or an API key), and OpenAI's Responses API, which is what a ChatGPT
//! sign-in may call. The server, the key and which of the two come from the service, for
//! each call.

use proto::deadlines;
use proto::{ModelLimit, Tokens};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;
use std::io::{BufRead, BufReader, Read};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

/// The variable with the model server's key. The service keeps it from its engines; should an
/// engine run by hand have it, what the model starts (commands, connectors) does not get it.
pub const KEY: &str = "BATE_MODEL_API_KEY";

/// The variable with the cross-provider fallback server's key. Stripped from child processes
/// everywhere `KEY` is stripped, and never written to logs, errors, or emitted events.
pub const FALLBACK_KEY: &str = "BATE_FALLBACK_API_KEY";

/// Default consecutive eligible primary failures before opening the failover circuit breaker.
pub const DEFAULT_FALLBACK_THRESHOLD: u32 = 2;

/// Default cooldown window during which an open circuit routes directly to the fallback target.
pub const DEFAULT_FALLBACK_COOLDOWN: Duration = Duration::from_secs(60);

/// The stream's last line.
const DONE: &str = "[DONE]";

/// What a `data:` line of the stream carries.
fn data(line: &str) -> Option<&str> {
    line.trim_end().strip_prefix("data:").map(str::trim_start)
}

/// How often a wait for the server looks for `abort`.
const POLL: Duration = Duration::from_millis(100);

/// The namespace the tools are sent in: a ChatGPT sign-in takes function tools only so.
const NAMESPACE: &str = "bate";

/// Which API the model server speaks.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Api {
    Chat,
    Responses,
    Anthropic,
}

impl Api {
    /// Parses an explicit API tag (`chat`, `responses`, `anthropic`).
    pub fn parse(raw: &str) -> Option<Api> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "chat" => Some(Api::Chat),
            "responses" => Some(Api::Responses),
            "anthropic" => Some(Api::Anthropic),
            _ => None,
        }
    }
}

/// Infer API style from a server URL when no explicit `api` tag was provided.
pub fn detect_api(url: &str) -> Api {
    let lower = url.trim_end_matches('/').to_ascii_lowercase();
    if lower.contains("://api.anthropic.com")
        || lower.ends_with("/anthropic")
        || lower.ends_with("/anthropic/v1")
    {
        Api::Anthropic
    } else {
        Api::Chat
    }
}

/// Failure category eligible for cross-provider failover.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FallbackReason {
    /// HTTP 429 (rate limit or quota exhaustion).
    RateLimit,
    /// HTTP 5xx server error.
    ServerError,
    /// Network, connection, timeout, or stream transport error.
    Transport,
}

impl FallbackReason {
    /// All default failover reasons.
    pub const ALL: [FallbackReason; 3] = [
        FallbackReason::RateLimit,
        FallbackReason::ServerError,
        FallbackReason::Transport,
    ];

    fn parse(raw: &str) -> Option<FallbackReason> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "rate_limit" | "ratelimit" | "rate-limit" | "429" => Some(FallbackReason::RateLimit),
            "server_error" | "servererror" | "server-error" | "5xx" => {
                Some(FallbackReason::ServerError)
            }
            "transport" | "network" | "timeout" => Some(FallbackReason::Transport),
            _ => None,
        }
    }
}

/// Secondary provider target used when cross-provider failover triggers or the circuit is open.
#[derive(Clone, PartialEq, Eq)]
pub struct FallbackTarget {
    pub url: String,
    pub api: Option<Api>,
    pub model: String,
    pub api_key: Option<String>,
}

impl FallbackTarget {
    /// Resolves the API protocol, inferring from `url` when `api` is omitted.
    pub fn effective_api(&self) -> Api {
        self.api.unwrap_or_else(|| detect_api(&self.url))
    }
}

impl std::fmt::Debug for FallbackTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FallbackTarget")
            .field("url", &self.url)
            .field("api", &self.api)
            .field("model", &self.model)
            .field("api_key", &self.api_key.as_ref().map(|_| "[redacted]"))
            .finish()
    }
}

/// Policy configuring cross-provider failover triggers and circuit-breaker thresholds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FallbackPolicy {
    pub target: FallbackTarget,
    pub on: Vec<FallbackReason>,
    pub failure_threshold: u32,
    pub cooldown: Duration,
}

impl FallbackPolicy {
    /// Creates a policy with all default failover reasons, threshold 2, and 60s cooldown.
    pub fn new(target: FallbackTarget) -> Self {
        Self {
            target,
            on: FallbackReason::ALL.to_vec(),
            failure_threshold: DEFAULT_FALLBACK_THRESHOLD,
            cooldown: DEFAULT_FALLBACK_COOLDOWN,
        }
    }

    /// Loads an optional cross-provider fallback policy from the process environment.
    pub fn from_env() -> Option<Self> {
        Self::from_lookup(|k| std::env::var(k).ok())
    }

    fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Option<Self> {
        let url = get("BATE_FALLBACK_URL")
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())?;
        let model = get("BATE_FALLBACK_MODEL")
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())?;
        let api = get("BATE_FALLBACK_API").and_then(|s| Api::parse(&s));
        let api_key = get(FALLBACK_KEY).filter(|s| !s.is_empty());
        let mut policy = Self::new(FallbackTarget {
            url,
            api,
            model,
            api_key,
        });
        if let Some(raw_on) = get("BATE_FALLBACK_ON") {
            let parsed: Vec<FallbackReason> = raw_on
                .split(',')
                .filter_map(FallbackReason::parse)
                .collect();
            if !parsed.is_empty() {
                policy.on = parsed;
            }
        }
        if let Some(threshold) =
            get("BATE_FALLBACK_THRESHOLD").and_then(|v| v.trim().parse::<u32>().ok())
        {
            policy.failure_threshold = threshold.max(1);
        }
        policy.cooldown = get("BATE_FALLBACK_COOLDOWN_MS")
            .and_then(|v| v.trim().parse::<u64>().ok())
            .map_or(DEFAULT_FALLBACK_COOLDOWN, Duration::from_millis);
        Some(policy)
    }

    /// Whether `fail` is eligible to trigger cross-provider failover under this policy.
    /// Never matches once any output delta has already streamed (`fail.streamed == true`).
    pub fn matches(&self, fail: &Fail) -> bool {
        fail.fallback_eligible
            && !fail.streamed
            && fail.reason.is_some_and(|r| self.on.contains(&r))
    }
}

/// Deterministic state of the primary-provider circuit breaker.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CircuitState {
    Closed { consecutive_failures: u32 },
    Open { until: Instant },
    HalfOpen,
}

/// Routing decision returned by `CircuitBreaker::route_at`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Route {
    Primary,
    PrimaryProbe,
    Fallback,
}

/// Pure, deterministic cooldown circuit breaker driven by caller-supplied `Instant`.
#[derive(Clone, Debug)]
pub struct CircuitBreaker {
    failure_threshold: u32,
    cooldown: Duration,
    state: CircuitState,
}

impl CircuitBreaker {
    /// Creates a closed circuit breaker, clamping `failure_threshold` to at least 1.
    pub fn new(failure_threshold: u32, cooldown: Duration) -> Self {
        Self {
            failure_threshold: failure_threshold.max(1),
            cooldown,
            state: CircuitState::Closed {
                consecutive_failures: 0,
            },
        }
    }

    /// Chooses the route for the next call at `now`, moving `Open -> HalfOpen` once cooldown ends.
    pub fn route_at(&mut self, now: Instant) -> Route {
        match self.state {
            CircuitState::Closed { .. } => Route::Primary,
            CircuitState::Open { until } if now < until => Route::Fallback,
            CircuitState::Open { .. } => {
                self.state = CircuitState::HalfOpen;
                Route::PrimaryProbe
            }
            CircuitState::HalfOpen => Route::PrimaryProbe,
        }
    }

    /// Records a successful primary call, closing the circuit and resetting its failure count.
    pub fn record_primary_success(&mut self) {
        self.state = CircuitState::Closed {
            consecutive_failures: 0,
        };
    }

    /// Records a primary failure at `now`. Ineligible failures leave circuit state unchanged.
    pub fn record_primary_failure_at(&mut self, now: Instant, eligible: bool) {
        if !eligible {
            return;
        }
        let until = now.checked_add(self.cooldown).unwrap_or(now);
        match self.state {
            CircuitState::HalfOpen | CircuitState::Open { .. } => {
                self.state = CircuitState::Open { until };
            }
            CircuitState::Closed {
                consecutive_failures,
            } => {
                let count = consecutive_failures.saturating_add(1);
                if count >= self.failure_threshold {
                    self.state = CircuitState::Open { until };
                } else {
                    self.state = CircuitState::Closed {
                        consecutive_failures: count,
                    };
                }
            }
        }
    }

    /// Returns the current circuit state for inspection in tests.
    #[cfg(test)]
    pub fn state(&self) -> CircuitState {
        self.state
    }
}

/// Why a model call failed.
pub struct Fail {
    pub why: String,
    /// A network error, a rate limit or a server error: asking again may work.
    transient: bool,
    /// Rate limit, quota exhaustion, server error, or network error: switching to a fallback model
    /// may succeed.
    pub fallback_eligible: bool,
    /// Failure classification for `FallbackPolicy::matches`.
    pub reason: Option<FallbackReason>,
    /// True if any output delta had already been streamed to the caller before failing.
    pub streamed: bool,
    /// How long the server asked us to wait (`Retry-After`).
    wait: Option<Duration>,
    /// The long wait for a first line ran out: one more request, then no more.
    once: bool,
}

/// How the reason of a call that the limit of the person's ChatGPT plan refused begins.
const PLAN_LIMIT: &str = "the ChatGPT plan's usage limit is reached";

impl Fail {
    /// Whether the limit of the person's own plan refused the call.
    pub fn plan_limit(&self) -> bool {
        self.why.starts_with(PLAN_LIMIT)
    }
}

impl From<String> for Fail {
    /// Anything else (a bad key, a refused request, bad data) will not go away by asking again.
    fn from(why: String) -> Fail {
        Fail {
            why,
            transient: false,
            fallback_eligible: false,
            reason: None,
            streamed: false,
            wait: None,
            once: false,
        }
    }
}

fn transient(why: String) -> Fail {
    Fail {
        transient: true,
        fallback_eligible: true,
        reason: Some(FallbackReason::Transport),
        ..Fail::from(why)
    }
}

fn is_transient_stream_error(code: &str) -> bool {
    const TRANSIENT: &[&str] = &[
        "overloaded_error",
        "rate_limit_error",
        "api_error",
        "server_error",
        "rate_limit_exceeded",
        "model_overloaded",
        "slow_down",
    ];
    TRANSIENT.iter().any(|t| code.eq_ignore_ascii_case(t))
}

/// A stream's `error` event. A transient `code` is retried by `Provider::stream` only while
/// nothing has streamed yet; the caller's retry loop decides that, not the parser.
fn stream_fail(why: String, code: Option<&str>) -> Fail {
    let Some(code) = code.filter(|c| is_transient_stream_error(c)) else {
        return Fail::from(why);
    };
    let rate_limited = ["rate_limit_error", "rate_limit_exceeded", "slow_down"]
        .iter()
        .any(|r| code.eq_ignore_ascii_case(r));
    Fail {
        transient: true,
        fallback_eligible: true,
        reason: Some(if rate_limited {
            FallbackReason::RateLimit
        } else {
            FallbackReason::ServerError
        }),
        ..Fail::from(why)
    }
}

/// The lines of an answer, as the thread that reads them sends them.
type Lines = mpsc::Receiver<Result<String, Fail>>;

/// Tries a failed call is asked again.
pub const RETRIES: u32 = 5;
/// The first wait before a retry; each later one is twice the one before.
const RETRY_WAIT: Duration = Duration::from_secs(2);
/// The longest wait a server may ask for; one that asks for more is asked after this.
// shortcut: a longer `Retry-After` is cut here and may be refused again; give up instead
// when servers ask for minutes.
const MAX_ASKED: Duration = Duration::from_secs(120);
/// How long a call may send nothing before it counts as failed.
const IDLE: Duration = Duration::from_secs(180);
/// The first line of a reply may take this many times `IDLE`: a server reads the whole prompt
/// before it sends anything.
const FIRST_LINE: u32 = 4;

/// What a wait for the next line of the stream gave.
enum Next {
    Line(String),
    Aborted,
    /// The body ended.
    End,
}

/// The next line. The `first` line of a reply may take `FIRST_LINE` times `idle`.
fn next(lines: &Lines, abort: &AtomicBool, idle: Duration, first: bool) -> Result<Next, Fail> {
    let idle = if first { idle * FIRST_LINE } else { idle };
    let since = Instant::now();
    loop {
        let received = lines.recv_timeout(POLL);
        if abort.load(Ordering::SeqCst) {
            return Ok(Next::Aborted);
        }
        match received {
            Ok(line) => return line.map(Next::Line),
            Err(RecvTimeoutError::Timeout) if since.elapsed() >= idle => {
                return Err(Fail {
                    once: first,
                    ..transient(format!("the model server sent nothing for {idle:?}"))
                });
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Ok(Next::End),
        }
    }
}

/// A body that just ends (a crashed server, a dropped proxy) is not a whole reply.
fn cut_off() -> Fail {
    transient("the model's reply was cut off".into())
}

/// Whether a line of a chat stream is its last.
fn chat_done(line: &str) -> bool {
    data(line) == Some(DONE)
}

/// Whether a line of a Responses stream carries the event that ends it.
fn responses_done(line: &str) -> bool {
    #[derive(Deserialize)]
    struct Kind<'a> {
        #[serde(borrow, rename = "type")]
        kind: std::borrow::Cow<'a, str>,
    }
    let kind = data(line).and_then(|data| serde_json::from_str::<Kind>(data).ok());
    kind.is_some_and(|k| {
        matches!(
            &*k.kind,
            "response.completed" | "response.failed" | "response.incomplete" | "error"
        )
    })
}

/// Whether a line of an Anthropic Messages stream ends the reply.
fn anthropic_done(line: &str) -> bool {
    #[derive(Deserialize)]
    struct Kind<'a> {
        #[serde(borrow, rename = "type")]
        kind: std::borrow::Cow<'a, str>,
    }
    let kind = data(line).and_then(|d| serde_json::from_str::<Kind>(d).ok());
    kind.is_some_and(|k| matches!(&*k.kind, "message_stop" | "error"))
}

/// Whether a saved message's reasoning/thinking metadata belongs to `target_model` (or came from a
/// legacy session before `reasoning_model` was stamped).
fn reasoning_matches_model(m: &Value, target_model: &str) -> bool {
    match m.get("reasoning_model") {
        None | Some(Value::Null) => true,
        Some(v) => v.as_str() == Some(target_model),
    }
}

/// Whether one Anthropic thinking block is structurally valid to replay on `/v1/messages`.
fn valid_anthropic_thinking_block(tb: &Value) -> bool {
    match tb["type"].as_str() {
        Some("thinking") => {
            tb["thinking"].is_string() && tb["signature"].as_str().is_some_and(|s| !s.is_empty())
        }
        Some("redacted_thinking") => tb["data"].as_str().is_some_and(|d| !d.is_empty()),
        _ => false,
    }
}

/// Convert chat-shaped messages into Anthropic Messages format (strictly alternating user/assistant,
/// consecutive tool outputs grouped into a single user message with `tool_result` blocks).
fn anthropic_messages<'a>(
    messages: impl Iterator<Item = &'a Value>,
    target_model: &str,
    replay_thinking: bool,
) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    let push_blocks = |out: &mut Vec<Value>, role: &str, mut blocks: Vec<Value>| {
        if blocks.is_empty() {
            return;
        }
        if let Some(last) = out.last_mut()
            && last["role"].as_str() == Some(role)
            && let Some(arr) = last["content"].as_array_mut()
        {
            arr.append(&mut blocks);
            return;
        }
        out.push(json!({"role": role, "content": blocks}));
    };

    for m in messages {
        let text = |v: &Value| v.as_str().map_or_else(|| v.to_string(), str::to_owned);
        match m["role"].as_str().unwrap_or("") {
            "tool" => {
                let content = if let Some(imgs) = m["images"].as_array().filter(|a| !a.is_empty()) {
                    let mut parts = vec![json!({"type": "text", "text": text(&m["content"])})];
                    for img in imgs {
                        if let (Some(mime), Some(data)) =
                            (img["mime"].as_str(), img["data"].as_str())
                        {
                            parts.push(json!({
                                "type": "image",
                                "source": {
                                    "type": "base64",
                                    "media_type": mime,
                                    "data": data,
                                },
                            }));
                        }
                    }
                    Value::Array(parts)
                } else {
                    Value::String(text(&m["content"]))
                };
                let block = json!({
                    "type": "tool_result",
                    "tool_use_id": m["tool_call_id"].as_str().unwrap_or(""),
                    "content": content,
                });
                push_blocks(&mut out, "user", vec![block]);
            }
            "assistant" => {
                let mut blocks = Vec::new();
                if replay_thinking
                    && reasoning_matches_model(m, target_model)
                    && let Some(tbs) = m["thinking_blocks"].as_array()
                    && tbs.iter().all(valid_anthropic_thinking_block)
                {
                    blocks.extend_from_slice(tbs);
                }
                if let Some(t) = m["content"].as_str().filter(|t| !t.is_empty()) {
                    blocks.push(json!({"type": "text", "text": t}));
                }
                for c in m["tool_calls"].as_array().into_iter().flatten() {
                    let raw_args = c["function"]["arguments"].as_str().unwrap_or("{}");
                    let parsed = serde_json::from_str::<Value>(raw_args)
                        .ok()
                        .filter(Value::is_object)
                        .unwrap_or_else(|| json!({}));
                    blocks.push(json!({
                        "type": "tool_use",
                        "id": c["id"].as_str().unwrap_or(""),
                        "name": c["function"]["name"].as_str().unwrap_or(""),
                        "input": parsed,
                    }));
                }
                push_blocks(&mut out, "assistant", blocks);
            }
            // Mid-turn system nudges (steer / doom-loop / check) and user prompts become user blocks.
            _ => {
                let mut blocks = Vec::new();
                let t = text(&m["content"]);
                if !t.is_empty() {
                    blocks.push(json!({"type": "text", "text": t}));
                }
                for img in m["images"].as_array().into_iter().flatten() {
                    if let (Some(mime), Some(data)) = (img["mime"].as_str(), img["data"].as_str()) {
                        blocks.push(json!({
                            "type": "image",
                            "source": {
                                "type": "base64",
                                "media_type": mime,
                                "data": data,
                            },
                        }));
                    }
                }
                push_blocks(&mut out, "user", blocks);
            }
        }
    }
    out
}

/// Thinking budget tokens for a given reasoning effort setting, when enabled.
pub fn thinking_budget(effort: Option<&str>) -> Option<u64> {
    match effort {
        Some("minimal") => Some(1024),
        Some("low") => Some(2048),
        Some("medium") => Some(4096),
        Some("high") => Some(8192),
        Some("xhigh") => Some(16384),
        Some("max") => Some(32768),
        _ => None,
    }
}

/// Output tokens reserved for model replies (and thinking budget, when enabled).
pub fn output_reservation(effort: Option<&str>) -> usize {
    thinking_budget(effort).map_or(8192, |b| b + 8192) as usize
}

/// Build an Anthropic `/v1/messages` streaming request body for `ask`.
fn anthropic_body(ask: &Ask) -> Value {
    let budget = thinking_budget(ask.effort);
    let max_tokens = output_reservation(ask.effort) as u64;
    let mut messages = anthropic_messages(
        ask.messages.iter().chain(ask.last),
        ask.model,
        budget.is_some(),
    );
    // 3rd prompt cache breakpoint on the conversation tail (system + tools + latest message).
    // Anthropic forbids `cache_control` on thinking blocks, so mark the last non-thinking block.
    if ask.prompt_cache
        && let Some(last_msg) = messages.last_mut()
        && let Some(blocks) = last_msg["content"].as_array_mut()
        && let Some(block) = blocks
            .iter_mut()
            .rev()
            .find(|b| !matches!(b["type"].as_str(), Some("thinking" | "redacted_thinking")))
    {
        block["cache_control"] = json!({"type": "ephemeral"});
    }
    let mut body = json!({
        "model": ask.model,
        "max_tokens": max_tokens,
        "stream": true,
        "messages": messages,
    });
    if !ask.system.is_empty() {
        let mut sys_block = json!({
            "type": "text",
            "text": ask.system,
        });
        if ask.prompt_cache {
            sys_block["cache_control"] = json!({"type": "ephemeral"});
        }
        body["system"] = json!([sys_block]);
    }
    let mut tools: Vec<Value> = ask
        .tools
        .as_array()
        .into_iter()
        .flatten()
        .map(|t| {
            let f = &t["function"];
            let schema = if f["parameters"].is_object() {
                f["parameters"].clone()
            } else {
                json!({"type": "object", "properties": {}})
            };
            json!({
                "name": f["name"],
                "description": f["description"].as_str().unwrap_or(""),
                "input_schema": schema,
            })
        })
        .collect();
    if ask.prompt_cache
        && let Some(last) = tools.last_mut()
    {
        last["cache_control"] = json!({"type": "ephemeral"});
    }
    if !tools.is_empty() {
        body["tools"] = json!(tools);
    }
    if let Some(b) = budget {
        if adaptive_thinking(ask.model) {
            // Claude 4.7 and later send empty thinking text unless asked to summarise it.
            body["thinking"] = json!({"type": "adaptive", "display": "summarized"});
            let mut effort = ask.effort.filter(|e| *e != "minimal").unwrap_or("low");
            if lowers_xhigh(ask.model, ask.effort) {
                effort = "high";
            }
            body["output_config"] = json!({"effort": effort});
        } else {
            body["thinking"] = json!({"type": "enabled", "budget_tokens": b});
        }
    }
    body
}

/// Build Chat Completions `messages`, stripping internal metadata fields (`reasoning_items`,
/// `thinking_blocks`, `reasoning_model`, `images`) and attaching tool-result images as a follow-up
/// user vision turn.
fn chat_messages<'a>(system: &Value, messages: impl Iterator<Item = &'a Value>) -> Vec<Value> {
    let mut out = vec![system.clone()];
    let mut pending_images: Vec<Value> = Vec::new();
    let flush_images = |out: &mut Vec<Value>, pending: &mut Vec<Value>| {
        if pending.is_empty() {
            return;
        }
        let mut parts = vec![json!({
            "type": "text",
            "text": "Attached image(s) from the preceding tool result:",
        })];
        parts.append(pending);
        out.push(json!({"role": "user", "content": parts}));
    };
    for m in messages {
        let is_tool = m["role"].as_str() == Some("tool");
        if !is_tool {
            flush_images(&mut out, &mut pending_images);
        }
        if !is_tool
            && m["role"].as_str() == Some("user")
            && let Some(imgs) = m["images"].as_array().filter(|a| !a.is_empty())
        {
            let txt = m["content"]
                .as_str()
                .map_or_else(|| m["content"].to_string(), str::to_owned);
            let mut parts = vec![json!({"type": "text", "text": txt})];
            for img in imgs {
                if let (Some(mime), Some(data)) = (img["mime"].as_str(), img["data"].as_str()) {
                    parts.push(json!({
                        "type": "image_url",
                        "image_url": {"url": format!("data:{mime};base64,{data}")},
                    }));
                }
            }
            out.push(json!({"role": "user", "content": parts}));
            continue;
        }
        if is_tool && let Some(imgs) = m["images"].as_array() {
            for img in imgs {
                if let (Some(mime), Some(data)) = (img["mime"].as_str(), img["data"].as_str()) {
                    pending_images.push(json!({
                        "type": "image_url",
                        "image_url": {"url": format!("data:{mime};base64,{data}")},
                    }));
                }
            }
        }
        let has_internal = m.get("reasoning_items").is_some()
            || m.get("thinking_blocks").is_some()
            || m.get("reasoning_model").is_some()
            || m.get("images").is_some();
        if has_internal && let Some(obj) = m.as_object() {
            let mut clean = obj.clone();
            clean.remove("reasoning_items");
            clean.remove("thinking_blocks");
            clean.remove("reasoning_model");
            clean.remove("images");
            out.push(Value::Object(clean));
        } else {
            out.push(m.clone());
        }
    }
    flush_images(&mut out, &mut pending_images);
    out
}

/// The chat-shaped conversation as Responses input items, replaying encrypted reasoning items
/// for `target_model` and multimodal tool-result images.
fn input<'a>(messages: impl Iterator<Item = &'a Value>, target_model: &str) -> Vec<Value> {
    let mut items = Vec::new();
    for m in messages {
        let text = |v: &Value| v.as_str().map_or_else(|| v.to_string(), str::to_owned);
        match m["role"].as_str().unwrap_or("") {
            "tool" => {
                let output = if let Some(imgs) = m["images"].as_array().filter(|a| !a.is_empty()) {
                    let mut parts =
                        vec![json!({"type": "input_text", "text": text(&m["content"])})];
                    for img in imgs {
                        if let (Some(mime), Some(data)) =
                            (img["mime"].as_str(), img["data"].as_str())
                        {
                            parts.push(json!({
                                "type": "input_image",
                                "image_url": format!("data:{mime};base64,{data}"),
                            }));
                        }
                    }
                    Value::Array(parts)
                } else {
                    Value::String(text(&m["content"]))
                };
                items.push(json!({
                    "type": "function_call_output",
                    "call_id": m["tool_call_id"],
                    "output": output,
                }));
            }
            "assistant" => {
                if reasoning_matches_model(m, target_model)
                    && let Some(ris) = m["reasoning_items"].as_array()
                {
                    items.extend_from_slice(ris);
                }
                if m["content"].as_str().is_some_and(|t| !t.is_empty()) {
                    items.push(json!({"role": "assistant", "content": m["content"]}));
                }
                for c in m["tool_calls"].as_array().into_iter().flatten() {
                    items.push(json!({
                        "type": "function_call",
                        "call_id": c["id"],
                        "namespace": NAMESPACE,
                        "name": c["function"]["name"],
                        "arguments": c["function"]["arguments"],
                    }));
                }
            }
            // A system message as an item is refused; a developer one says the same.
            "system" => items.push(json!({"role": "developer", "content": m["content"]})),
            "user" if m["images"].as_array().is_some_and(|a| !a.is_empty()) => {
                let mut parts = vec![json!({"type": "input_text", "text": text(&m["content"])})];
                for img in m["images"].as_array().into_iter().flatten() {
                    if let (Some(mime), Some(data)) = (img["mime"].as_str(), img["data"].as_str()) {
                        parts.push(json!({
                            "type": "input_image",
                            "image_url": format!("data:{mime};base64,{data}"),
                        }));
                    }
                }
                items.push(json!({"role": "user", "content": parts}));
            }
            role => items.push(json!({"role": role, "content": m["content"]})),
        }
    }
    items
}

/// The tool the provider runs itself: its search is done at the provider, not by this app.
const WEB_SEARCH: &str = "web_search";

/// The body of a Responses request for `ask`; `search` adds the hosted web search tool.
fn responses_body(ask: &Ask, search: bool) -> Value {
    let mut body = json!({
        "model": ask.model,
        "instructions": ask.system,
        "input": input(ask.messages.iter().chain(ask.last), ask.model),
        "store": false,
        "stream": true,
        "truncation": "disabled",
    });
    let mut tools: Vec<Value> = ask
        .tools
        .as_array()
        .into_iter()
        .flatten()
        .map(|t| {
            let f = &t["function"];
            json!({"type": "function", "name": f["name"], "description": f["description"], "parameters": f["parameters"]})
        })
        .collect();
    if !tools.is_empty() {
        tools = vec![json!({
            "type": "namespace",
            "name": NAMESPACE,
            "description": "The tools of this app.",
            "tools": tools,
        })];
    }
    if search {
        tools.push(json!({"type": WEB_SEARCH}));
    }
    if !tools.is_empty() {
        body["tools"] = json!(tools);
    }
    if let Some(effort) = ask.effort.filter(|e| !matches!(*e, "off" | "none")) {
        body["reasoning"] = json!({"effort": effort, "summary": "auto"});
        body["include"] = json!(["reasoning.encrypted_content"]);
    }
    if let Some(key) = ask.cache_key {
        body["prompt_cache_key"] = json!(key);
    }
    body
}

/// What each model refused, by its server's address and its name: a fallback model's 400 must
/// not change what the primary is asked, nor the other way, even on the same server. Kept by
/// the engine beyond one turn.
#[derive(Default)]
pub struct Refused(std::sync::Mutex<HashMap<(String, String), Refusals>>);

#[derive(Default, Clone, Copy)]
struct Refusals {
    /// Its web search tool: no later request offers the tool again.
    search: bool,
    /// `stream_options` on a chat server, which took the request without it.
    usage: bool,
    /// `reasoning_effort` / `reasoning`, taken without.
    effort: bool,
    /// Tools: every later request is sent without them.
    tools: bool,
    /// Pictures, likewise.
    images: bool,
    /// Said that `xhigh` is sent to it as `high`.
    lowered: bool,
}

impl Refused {
    /// `server` with and without a trailing `/` is the same server.
    fn key(server: &str, model: &str) -> (String, String) {
        (server.trim_end_matches('/').to_owned(), model.to_owned())
    }

    fn of(&self, server: &str, model: &str) -> Refusals {
        let map = self.0.lock().unwrap_or_else(|e| e.into_inner());
        map.get(&Self::key(server, model))
            .copied()
            .unwrap_or_default()
    }

    fn mark(&self, server: &str, model: &str, set: impl FnOnce(&mut Refusals)) {
        let mut map = self.0.lock().unwrap_or_else(|e| e.into_inner());
        set(map.entry(Self::key(server, model)).or_default());
    }
}

pub struct Provider {
    agent: ureq::Agent,
    refused: Arc<Refused>,
    /// How long a call may send nothing; `BATE_MODEL_IDLE_MS`.
    idle: Duration,
    /// The first wait before a retry; `BATE_MODEL_RETRY_MS`.
    wait: Duration,
}

pub enum Delta<'a> {
    Text(&'a str),
    Thinking(&'a str),
    /// The provider ran a search of the web itself (`id` names it); `query` is what it looked
    /// for, empty when the provider did not say.
    Search {
        id: &'a str,
        query: &'a str,
        failed: bool,
    },
    /// The call failed in a way that may pass; it is asked again after `wait`.
    Retry {
        attempt: u32,
        wait: Duration,
        error: &'a str,
    },
    /// The server refused something, and the reply was had without it.
    Limit(ModelLimit),
}

#[derive(Default)]
pub struct Reply {
    pub text: String,
    pub calls: Vec<Call>,
    /// OpenAI Responses encrypted reasoning items to replay on subsequent tool rounds.
    pub reasoning_items: Vec<Value>,
    /// Anthropic signed `thinking` / `redacted_thinking` blocks to replay on subsequent rounds.
    pub thinking_blocks: Vec<Value>,
    /// The model name that produced this reply, used to scope reasoning/thinking replay.
    pub model: String,
    /// The turn was aborted mid-stream; `text` holds what arrived, `calls` is empty.
    pub aborted: bool,
    /// The model hit its output token limit while emitting tool calls; none of `calls` may run.
    pub truncated: bool,
    /// What the server said the request used; `None` when it said nothing.
    pub usage: Option<Tokens>,
}

#[derive(Default)]
pub struct Call {
    /// Empty when the server sent none.
    pub id: String,
    pub name: String,
    pub arguments: String,
}

#[derive(Serialize)]
struct Body<'a> {
    model: &'a str,
    messages: Vec<Value>,
    /// Left out when empty: some servers refuse an empty list (a check offers no tool).
    #[serde(skip_serializing_if = "no_tools")]
    tools: &'a Value,
    stream: bool,
    /// Without this a chat stream carries no `usage`; a server that refuses it is asked without.
    #[serde(skip_serializing_if = "Option::is_none")]
    stream_options: Option<StreamOptions>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_effort: Option<&'a str>,
}

fn no_tools(tools: &&Value) -> bool {
    tools.as_array().is_some_and(Vec::is_empty)
}

#[derive(Serialize)]
struct StreamOptions {
    include_usage: bool,
}

/// One model call.
pub struct Ask<'a> {
    pub model: &'a str,
    pub effort: Option<&'a str>,
    pub system: &'a str,
    pub messages: &'a [Value],
    /// One more message after `messages`.
    pub last: Option<&'a Value>,
    pub tools: &'a Value,
    /// Offer the provider's web search tool; only a Responses call does.
    pub web_search: bool,
    /// The conversation's id, so a Responses provider sends its calls to the same prompt cache.
    pub cache_key: Option<&'a str>,
    /// Attach Anthropic ephemeral `cache_control` breakpoints; disabled on one-shot auxiliary calls.
    pub prompt_cache: bool,
}

/// `wait` give or take a fifth, so engines that failed together do not all ask again at once.
fn jitter(wait: Duration) -> Duration {
    let random = BuildHasher::hash_one(&RandomState::new(), ());
    wait.mul_f64(0.8 + (random % 1001) as f64 / 2500.0)
}

/// A time from the environment in milliseconds (the tests make these short).
pub fn millis(var: &str, default: Duration) -> Duration {
    let set = std::env::var(var).ok().and_then(|v| v.parse().ok());
    set.map_or(default, Duration::from_millis)
}

/// Waits `wait`; false when `abort` was set first.
fn pause(wait: Duration, abort: &AtomicBool) -> bool {
    let end = Instant::now() + wait;
    while !abort.load(Ordering::SeqCst) {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return true;
        }
        std::thread::sleep(left.min(POLL));
    }
    false
}

impl Provider {
    pub fn new(refused: Arc<Refused>) -> Provider {
        // The thread of a request that got no answer ends by these; `lines` gives up by its
        // own absolute deadline.
        let first_byte = Some(deadlines::MODEL_FIRST_BYTE.get() + Duration::from_secs(1));
        let config = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_connect(first_byte)
            .timeout_recv_response(first_byte)
            // A redirect is not followed: it would take the server's key along.
            .max_redirects(0)
            .max_redirects_will_error(false)
            .build();
        Provider {
            agent: ureq::Agent::new_with_config(config),
            refused,
            idle: millis("BATE_MODEL_IDLE_MS", IDLE),
            wait: millis("BATE_MODEL_RETRY_MS", RETRY_WAIT),
        }
    }

    /// A call that fails with a network error, a rate limit or a server error before anything
    /// came back is asked again up to `RETRIES` times, `on` told of each wait first.
    // shortcut: a failure after text arrived is not retried, since the window shows that text
    // already and would show it twice; make the window drop a retried reply to change that.
    pub fn stream(
        &self,
        base_url: &str,
        key: Option<&str>,
        api: Api,
        ask: &Ask,
        abort: &AtomicBool,
        mut on: impl FnMut(Delta),
    ) -> Result<Reply, Fail> {
        let mut retries = 0;
        // The reason of a 400 that may have been the web search tool, until the request
        // without it shows which it was.
        let mut tried_search = None;
        let refused = self.refused.of(base_url, ask.model);
        let mut search = ask.web_search && api == Api::Responses && !refused.search;
        // The same for a chat server and the option that asks it for `usage`.
        let mut tried_usage = None;
        let mut usage = api == Api::Chat && !refused.usage;
        // The same for servers that refuse `reasoning_effort` / `reasoning` (issue #18).
        let mut tried_effort = None;
        let mut use_effort = ask.effort.is_some() && !refused.effort;
        // Tools and pictures are left out only when the server's words say it takes none.
        let (mut no_tools, mut no_images) = (refused.tools, refused.images);
        let (mut tried_tools, mut tried_images) = (false, false);
        let none = Value::Array(Vec::new());
        let mut last = false;
        loop {
            let mut streamed = false;
            let mut effective_ask = Ask { ..*ask };
            if !use_effort {
                effective_ask.effort = None;
            }
            let offers_tools = ask.tools.as_array().is_some_and(|t| !t.is_empty());
            let chat_only;
            if no_tools && offers_tools {
                chat_only = format!("{}\n\n{NO_TOOLS}", ask.system);
                effective_ask.system = &chat_only;
                effective_ask.tools = &none;
                effective_ask.web_search = false;
            }
            let seen: Vec<Value>;
            let called = no_tools && ask.messages.iter().chain(ask.last).any(tooled);
            if called || (no_images && pictured(ask)) {
                // What the conversation holds that this model would refuse is put in words.
                let in_words = |message: &Value| {
                    let mut message = match no_images {
                        true => unpictured(message),
                        false => message.clone(),
                    };
                    if no_tools {
                        untooled(&mut message);
                    }
                    message
                };
                seen = ask.messages.iter().chain(ask.last).map(in_words).collect();
                effective_ask.messages = &seen;
                effective_ask.last = None;
            }
            let once = self
                .once(
                    base_url,
                    key,
                    api,
                    (search && !no_tools, usage),
                    &effective_ask,
                    abort,
                    |d| {
                        streamed = true;
                        on(d)
                    },
                )
                .map_err(|mut fail| {
                    if let Some(k) = key.filter(|k| !k.is_empty())
                        && fail.why.contains(k)
                    {
                        fail.why = fail.why.replace(k, "[redacted]");
                    }
                    fail
                });
            // The request without the option was not refused as a bad request: the option was why.
            if let Some(first) = tried_search.take()
                && !matches!(&once, Err(fail) if bad_request(&fail.why))
            {
                self.refused.mark(base_url, ask.model, |r| r.search = true);
                eprintln!("web search is left out: {first}");
            }
            if let Some(first) = tried_usage.take()
                && !matches!(&once, Err(fail) if bad_request(&fail.why))
            {
                self.refused.mark(base_url, ask.model, |r| r.usage = true);
                eprintln!("usage is not counted: {first}");
            }
            if let Some(first) = tried_effort.take()
                && !matches!(&once, Err(fail) if bad_request(&fail.why))
            {
                self.refused.mark(base_url, ask.model, |r| r.effort = true);
                eprintln!("reasoning effort is left out: {first}");
                if once.is_ok() {
                    on(Delta::Limit(ModelLimit::Effort));
                }
            }
            if let Err(fail) = &once {
                if !no_tools && offers_tools && refuses(&fail.why, TOOLS_REFUSED) {
                    (no_tools, tried_tools) = (true, true);
                    continue;
                }
                if !no_images && pictured(ask) && refuses(&fail.why, IMAGES_REFUSED) {
                    (no_images, tried_images) = (true, true);
                    continue;
                }
            }
            let fail = match once {
                // Any 400 may be `reasoning_effort`; if the request without it still fails, try next fallback.
                Err(fail) if use_effort && bad_request(&fail.why) => {
                    tried_effort = Some(fail.why);
                    use_effort = false;
                    continue;
                }
                // Any 400 may be `stream_options`; if the request without it is refused too, it was not.
                Err(fail) if usage && bad_request(&fail.why) => {
                    tried_usage = Some(fail.why);
                    usage = false;
                    continue;
                }
                // The backend's wording is not known, so any 400 may be the tool: ask again without it.
                Err(fail) if search && bad_request(&fail.why) => {
                    tried_search = Some(fail.why);
                    search = false;
                    continue;
                }
                Err(fail) if fail.transient && !streamed && retries < RETRIES && !last => fail,
                Err(mut fail) => {
                    fail.streamed = streamed;
                    return Err(fail);
                }
                Ok(mut reply) => {
                    // Said once, when the request without it has shown that it was the reason.
                    if tried_tools {
                        self.refused.mark(base_url, ask.model, |r| r.tools = true);
                        on(Delta::Limit(ModelLimit::Tools));
                    }
                    if tried_images {
                        self.refused.mark(base_url, ask.model, |r| r.images = true);
                        on(Delta::Limit(ModelLimit::Images));
                    }
                    if api == Api::Anthropic
                        && !refused.lowered
                        && lowers_xhigh(ask.model, effective_ask.effort)
                    {
                        self.refused.mark(base_url, ask.model, |r| r.lowered = true);
                        on(Delta::Limit(ModelLimit::EffortHigh));
                    }
                    reply.model = ask.model.to_owned();
                    return Ok(reply);
                }
            };
            let wait = fail.wait.map_or_else(
                || jitter(self.wait * 2u32.pow(retries)),
                |w| w.min(MAX_ASKED),
            );
            retries += 1;
            last = fail.once;
            on(Delta::Retry {
                attempt: retries,
                wait,
                error: &fail.why,
            });
            if !pause(wait, abort) {
                return Ok(Reply {
                    model: ask.model.to_owned(),
                    aborted: true,
                    ..Reply::default()
                });
            }
        }
    }

    /// `base_url` and `key` are the service's answer to this call's `token` request, and the
    /// only source: a key in the engine's own environment may belong to another server.
    // shortcut: after an abort or an idle call the reading thread and its connection stay until
    // the server next sends or closes (ureq cannot be closed from here); switch HTTP client if
    // servers keep generating into it.
    #[allow(clippy::too_many_arguments)]
    fn once(
        &self,
        base_url: &str,
        key: Option<&str>,
        api: Api,
        (search, usage): (bool, bool),
        ask: &Ask,
        abort: &AtomicBool,
        on: impl FnMut(Delta),
    ) -> Result<Reply, Fail> {
        let base = base_url.trim_end_matches('/');
        match api {
            Api::Chat => {
                let system = json!({"role": "system", "content": ask.system});
                let body = Body {
                    model: ask.model,
                    messages: chat_messages(&system, ask.messages.iter().chain(ask.last)),
                    tools: ask.tools,
                    stream: true,
                    stream_options: usage.then_some(StreamOptions {
                        include_usage: true,
                    }),
                    reasoning_effort: ask.effort.filter(|e| !matches!(*e, "off" | "none")),
                };
                let body = serde_json::to_vec(&body).map_err(|e| e.to_string())?;
                let url = format!("{base}/chat/completions");
                chat(
                    &self.lines(url, key, api, body, chat_done, abort),
                    abort,
                    self.idle,
                    on,
                )
            }
            Api::Responses => {
                let body =
                    serde_json::to_vec(&responses_body(ask, search)).map_err(|e| e.to_string())?;
                let url = format!("{base}/responses");
                let lines = self.lines(url, key, api, body, responses_done, abort);
                responses(&lines, abort, self.idle, on).map_err(|mut fail| {
                    let e = &fail.why;
                    // Comes as a 429 or as `response.failed` mid-stream; it may be the plan's limit
                    // or one ChatGPT sets for Bate, and says nothing of when it ends.
                    if e.contains("subscription_sharing_usage_limit_exceeded") {
                        fail.why = format!(
                            "{PLAN_LIMIT} (for the plan, or for \
                             Bate): see https://chatgpt.com/settings/usage ({e})"
                        );
                    } else if e
                        .contains("subscription_sharing_workplace_individual_usage_limit_exceeded")
                    {
                        // A ChatGPT Business plan: only the workspace's admin can raise it.
                        fail.why = format!(
                            "your ChatGPT workspace's usage limit is reached: ask its admin to \
                             raise it at admin.openai.com, Workspace, Usage limits ({e})"
                        );
                    }
                    fail
                })
            }
            Api::Anthropic => {
                let body = serde_json::to_vec(&anthropic_body(ask)).map_err(|e| e.to_string())?;
                let url = if base.ends_with("/messages") {
                    base.to_owned()
                } else if base.ends_with("/v1") {
                    format!("{base}/messages")
                } else {
                    format!("{base}/v1/messages")
                };
                let lines = self.lines(url, key, api, body, anthropic_done, abort);
                anthropic_stream(&lines, abort, self.idle, on)
            }
        }
    }

    /// Posts `body` to `url` on a thread of its own and gives the lines of the answer, up to
    /// and with the one `done` knows as the last. The answer has `MODEL_FIRST_BYTE` from here
    /// to begin, connecting included.
    fn lines(
        &self,
        url: String,
        key: Option<&str>,
        api: Api,
        body: Vec<u8>,
        done: fn(&str) -> bool,
        abort: &AtomicBool,
    ) -> Lines {
        let due = Instant::now() + deadlines::MODEL_FIRST_BYTE.get();
        let key = key.map(String::from);
        let agent = self.agent.clone();
        // The request is made and read on its own thread: a server that sends nothing must not
        // hold `abort` up. Bounded, so a fast server waits for us.
        let (tx, lines) = mpsc::sync_channel::<Result<String, Fail>>(64);
        let failed = tx.clone();
        // Dropped once the answer has begun, or has failed to.
        let (answered, begins) = mpsc::channel::<()>();
        std::thread::spawn(move || {
            let read = move || -> Result<(), Fail> {
                let mut request = agent
                    .post(&url)
                    .header("Content-Type", "application/json")
                    .header("User-Agent", "bate-agentcore/0.1");
                if api == Api::Anthropic {
                    request = request.header("anthropic-version", "2023-06-01");
                    if let Some(key) = &key {
                        request = request.header("x-api-key", key);
                    }
                } else if let Some(key) = &key {
                    request = request.header("Authorization", format!("Bearer {key}"));
                }
                let sent = request.send(&body[..]);
                drop(answered);
                let response = sent.map_err(|e| {
                    let why = format!("cannot reach the model server at {url}: {e}");
                    // An address that cannot be used stays so; anything else is the network.
                    if matches!(e, ureq::Error::BadUri(_)) {
                        Fail::from(why)
                    } else {
                        transient(why)
                    }
                })?;
                let status = response.status();
                // Seconds; the date form is not read.
                let asked = response
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.trim().parse().ok())
                    .map(Duration::from_secs);
                let mut reader = BufReader::new(response.into_body().into_reader());
                if status.is_redirection() {
                    return Err(Fail {
                        why: format!(
                            "the model server answered {status}, a redirect to another address. \
                             Bate does not follow redirects, so nothing was sent on. Check the \
                             server's address in Settings."
                        ),
                        transient: false,
                        fallback_eligible: false,
                        reason: None,
                        streamed: false,
                        wait: asked,
                        once: false,
                    });
                }
                if !status.is_success() {
                    let mut text = String::new();
                    let _ = reader.take(4096).read_to_string(&mut text);
                    // A rate limit that is a quota (the plan's or the account's) does not lift in minutes.
                    let quota = ["usage_limit_exceeded", "insufficient_quota"]
                        .iter()
                        .any(|q| text.contains(q));
                    let retryable = status.as_u16() == 408
                        || (status.as_u16() == 429 && !quota)
                        || status.is_server_error();
                    let reason = match status.as_u16() {
                        408 => Some(FallbackReason::Transport),
                        429 => Some(FallbackReason::RateLimit),
                        _ if status.is_server_error() => Some(FallbackReason::ServerError),
                        _ => None,
                    };
                    return Err(Fail {
                        why: format!("the model server answered {status}: {}", text.trim()),
                        transient: retryable,
                        fallback_eligible: reason.is_some(),
                        reason,
                        streamed: false,
                        wait: asked,
                        once: false,
                    });
                }
                loop {
                    let mut line = String::new();
                    let n = reader
                        .read_line(&mut line)
                        .map_err(|e| transient(format!("the model stream broke: {e}")))?;
                    let done = n == 0 || done(&line);
                    // The end of the reply (a server may keep the body open after it), or nobody
                    // listens any more. Returning closes the connection.
                    if tx.send(Ok(line)).is_err() || done {
                        return Ok(());
                    }
                }
            };
            if let Err(e) = read() {
                let _ = failed.send(Err(e));
            }
        });
        while begins.recv_timeout(POLL) == Err(RecvTimeoutError::Timeout) {
            if abort.load(Ordering::SeqCst) {
                break;
            }
            if Instant::now() >= due {
                let (tx, lines) = mpsc::sync_channel(1);
                let why = format!(
                    "the model server did not answer within {:?}",
                    deadlines::MODEL_FIRST_BYTE.get()
                );
                let _ = tx.send(Err(transient(why)));
                return lines;
            }
        }
        lines
    }
}

/// Whether `why`, a failed call's reason, is an HTTP 400 (and no other status).
fn bad_request(why: &str) -> bool {
    why.starts_with("the model server answered 400")
}

/// What a model that takes no tools is told, under the instructions that speak of them.
const NO_TOOLS: &str = "You have no tools with this model: none of those named above can be \
     called. Answer in words, and say so when something needs a tool.";

/// Words a model server uses when it takes no tools.
const TOOLS_REFUSED: &[&str] = &[
    "does not support tool",
    "doesn't support tool",
    "tools are not supported",
    "tools is not supported",
    "tools` is not supported",
    "tools' is not supported",
    "tool calling is not supported",
    "tool use is not supported",
    "tool use or function calling",
    "support tool use",
    "\"auto\" tool choice requires",
    "does not support function call",
    "function calling is not supported",
    "unsupported parameter: 'tools'",
    "unrecognized request argument supplied: tools",
];

/// Words a model server uses when it takes no pictures.
const IMAGES_REFUSED: &[&str] = &[
    "does not support image",
    "doesn't support image",
    "does not support vision",
    "does not support multimodal",
    "images are not supported",
    "image input is not supported",
    "support image input",
    "not a multimodal model",
    "is not multimodal",
    "image_url is only supported",
];

/// Whether a refused request (400, or the 404 of a router with no endpoint for it) says one of
/// `words`. Any other bad request is left as it is.
fn refuses(why: &str, words: &[&str]) -> bool {
    if !(bad_request(why) || why.starts_with("the model server answered 404")) {
        return false;
    }
    let why = why.to_lowercase();
    words.iter().any(|w| why.contains(w))
}

fn has_images(message: &Value) -> bool {
    message["images"].as_array().is_some_and(|a| !a.is_empty())
}

fn pictured(ask: &Ask) -> bool {
    ask.messages.iter().chain(ask.last).any(has_images)
}

/// `message` for a model that sees no pictures: without them, and saying one was there.
fn unpictured(message: &Value) -> Value {
    let mut message = message.clone();
    if has_images(&message)
        && let Some(fields) = message.as_object_mut()
    {
        fields.remove("images");
        let text = fields.get("content").and_then(Value::as_str).unwrap_or("");
        let text = format!("{text}\n[A picture was here. This model cannot see pictures.]");
        fields.insert("content".into(), text.into());
    }
    message
}

fn tooled(message: &Value) -> bool {
    message["role"] == "tool"
        || message["tool_calls"]
            .as_array()
            .is_some_and(|c| !c.is_empty())
}

/// Puts a call or its result, from before the bot's model was one that takes no tools, into
/// words any model takes.
fn untooled(message: &mut Value) {
    if !tooled(message) {
        return;
    }
    let result = message["role"] == "tool";
    let Some(fields) = message.as_object_mut() else {
        return;
    };
    let text = fields.get("content").and_then(Value::as_str).unwrap_or("");
    let text = if result {
        format!("[A tool answered]\n{text}")
    } else {
        let names: Vec<&str> = (fields.get("tool_calls").and_then(Value::as_array))
            .into_iter()
            .flatten()
            .filter_map(|c| c["function"]["name"].as_str())
            .collect();
        format!("{text}\n[Called the tools: {}]", names.join(", "))
    };
    fields.insert("content".into(), text.into());
    if result {
        fields.insert("role".into(), "user".into());
    }
    for field in [
        "tool_calls",
        "tool_call_id",
        "name",
        "reasoning_items",
        "thinking_blocks",
    ] {
        fields.remove(field);
    }
}

/// The `<major>[-<minor>]` of a model named `claude-<family>-…`.
fn claude_version(model: &str) -> Option<(u32, u32)> {
    let (_, name) = model.split_once("claude-")?;
    let mut parts = name.split(['-', '.', '@', ':']);
    if parts.next()?.parse::<u32>().is_ok() {
        return None;
    }
    let major = parts.next()?.parse::<u32>().ok()?;
    // Eight digits after the major number are a date.
    let minor = parts
        .next()
        .filter(|p| p.len() <= 2)
        .and_then(|p| p.parse::<u32>().ok())
        .unwrap_or(0);
    Some((major, minor))
}

/// Whether the Claude model `model` takes adaptive thinking: Claude 4.6 and later, of which 4.7
/// and later refuse a token budget. Named `claude-<family>-<major>[-<minor>]`, however a server
/// prefixes it; the older `claude-3-…` names and names not of this shape keep the budget.
fn adaptive_thinking(model: &str) -> bool {
    claude_version(model).is_some_and(|v| v >= (4, 6))
}

/// Claude 4.6 takes `low`, `medium`, `high` and `max`: `xhigh` is sent to it as `high`.
fn lowers_xhigh(model: &str, effort: Option<&str>) -> bool {
    effort == Some("xhigh") && claude_version(model) == Some((4, 6))
}

/// What a hosted search looked for: its query, else the first of its queries, else the page.
fn searched(action: &Value) -> &str {
    [&action["query"], &action["queries"][0], &action["url"]]
        .into_iter()
        .find_map(|v| v.as_str().filter(|s| !s.is_empty()))
        .unwrap_or("")
}

/// What the `usage` object of a reply says was used, under the names `input` and `output` for
/// the counts; `None` when it names neither (no `usage`, or `null`).
fn tokens(usage: &Value, input: &str, output: &str) -> Option<Tokens> {
    let (i, o) = (usage[input].as_u64(), usage[output].as_u64());
    if i.is_none() && o.is_none() {
        return None;
    }
    // `prompt_tokens_details` of the chat form, `input_tokens_details` of the Responses form.
    let details = if usage["prompt_tokens_details"].is_object() {
        &usage["prompt_tokens_details"]
    } else {
        &usage["input_tokens_details"]
    };
    Some(Tokens {
        input: i.unwrap_or(0),
        cached: details["cached_tokens"].as_u64().unwrap_or(0),
        cache_write: details["cache_write_tokens"].as_u64().unwrap_or(0),
        output: o.unwrap_or(0),
    })
}

/// Reads a Responses stream to its `response.completed`.
fn responses(
    lines: &Lines,
    abort: &AtomicBool,
    idle: Duration,
    mut on: impl FnMut(Delta),
) -> Result<Reply, Fail> {
    let mut reply = Reply::default();
    let mut searches = 0;
    let mut first = true;
    loop {
        let line = match next(lines, abort, idle, first)? {
            Next::Line(line) => {
                first = false;
                line
            }
            Next::Aborted => {
                reply.calls.clear();
                reply.aborted = true;
                return Ok(reply);
            }
            Next::End => return Err(cut_off()),
        };
        let Some(event) = data(&line).and_then(|d| serde_json::from_str::<Value>(d).ok()) else {
            continue;
        };
        let item = &event["item"];
        match event["type"].as_str().unwrap_or("") {
            "response.output_text.delta" => {
                if let Some(t) = event["delta"].as_str().filter(|t| !t.is_empty()) {
                    reply.text.push_str(t);
                    on(Delta::Text(t));
                }
            }
            "response.reasoning_summary_text.delta" | "response.reasoning_text.delta" => {
                if let Some(t) = event["delta"].as_str().filter(|t| !t.is_empty()) {
                    on(Delta::Thinking(t));
                }
            }
            "response.output_item.done" if item["type"] == "reasoning" => {
                if item["encrypted_content"]
                    .as_str()
                    .is_some_and(|s| !s.is_empty())
                {
                    reply.reasoning_items.push(item.clone());
                }
            }
            "response.output_item.done" if item["type"] == "function_call" => {
                let field = |name: &str| item[name].as_str().unwrap_or("").to_owned();
                reply.calls.push(Call {
                    id: field("call_id"),
                    name: field("name"),
                    arguments: field("arguments"),
                });
            }
            // The provider ran it: there is no result to send back, and the item is not kept.
            "response.output_item.done" if item["type"] == "web_search_call" => {
                searches += 1;
                let numbered = format!("{WEB_SEARCH}_{searches}");
                on(Delta::Search {
                    id: item["id"]
                        .as_str()
                        .filter(|i| !i.is_empty())
                        .unwrap_or(&numbered),
                    query: searched(&item["action"]),
                    failed: item["status"] == "failed",
                });
            }
            "response.completed" => {
                reply.usage = tokens(&event["response"]["usage"], "input_tokens", "output_tokens");
                return Ok(reply);
            }
            kind @ ("response.failed" | "response.incomplete" | "error") => {
                // Where the reason is depends on the event.
                let error = [&event["response"]["error"], &event["error"], &event]
                    .into_iter()
                    .find(|e| e["message"].is_string() || e["code"].is_string());
                let reason = &event["response"]["incomplete_details"]["reason"];
                let why = match error {
                    Some(e) => format!(
                        "{}: {}",
                        e["code"].as_str().unwrap_or("error"),
                        e["message"].as_str().unwrap_or("")
                    ),
                    None => reason.as_str().unwrap_or(kind).to_owned(),
                };
                let err_code = error.and_then(|e| {
                    e["code"]
                        .as_str()
                        .filter(|s| is_transient_stream_error(s))
                        .or_else(|| e["type"].as_str().filter(|s| is_transient_stream_error(s)))
                });
                return Err(stream_fail(
                    format!("the model server failed: {why}"),
                    err_code,
                ));
            }
            _ => {}
        }
    }
}

/// Reads a chat stream to its end.
fn chat(
    lines: &Lines,
    abort: &AtomicBool,
    idle: Duration,
    mut on: impl FnMut(Delta),
) -> Result<Reply, Fail> {
    let mut reply = Reply::default();
    // Where the call of each server-side `index` is in `reply.calls`.
    let mut at = HashMap::<u64, usize>::new();
    let mut finished = false;
    let mut length = false;
    let mut first = true;
    loop {
        let line = match next(lines, abort, idle, first)? {
            Next::Line(line) => {
                first = false;
                line
            }
            Next::Aborted => {
                reply.calls.clear();
                reply.aborted = true;
                return Ok(reply);
            }
            Next::End if finished => break,
            Next::End => return Err(cut_off()),
        };
        let Some(data) = data(&line) else {
            continue;
        };
        if data.is_empty() {
            continue;
        }
        if data == DONE {
            break;
        }
        let chunk: Value =
            serde_json::from_str(data).map_err(|e| format!("the model sent bad data: {e}"))?;
        // Some servers end the body after the last chunk, with no `[DONE]` line.
        finished |= !chunk["choices"][0]["finish_reason"].is_null();
        length |= chunk["choices"][0]["finish_reason"] == "length";
        // The last chunk before `[DONE]` has it and no choice; some servers repeat it with each
        // chunk, adding up as they go, so the newest is the whole.
        reply.usage = tokens(&chunk["usage"], "prompt_tokens", "completion_tokens").or(reply.usage);
        if let Some(error) = chunk.get("error").filter(|e| !e.is_null()) {
            let err_code = error["code"]
                .as_str()
                .filter(|s| is_transient_stream_error(s))
                .or_else(|| {
                    error["type"]
                        .as_str()
                        .filter(|s| is_transient_stream_error(s))
                });
            return Err(stream_fail(
                format!(
                    "the model server failed: {}",
                    error["message"].as_str().unwrap_or(&error.to_string())
                ),
                err_code,
            ));
        }
        let delta = &chunk["choices"][0]["delta"];
        if let Some(t) = delta["reasoning_content"]
            .as_str()
            .or(delta["reasoning"].as_str())
            && !t.is_empty()
        {
            on(Delta::Thinking(t));
        }
        if let Some(t) = delta["content"].as_str()
            && !t.is_empty()
        {
            reply.text.push_str(t);
            on(Delta::Text(t));
        }
        for c in delta["tool_calls"].as_array().into_iter().flatten() {
            let index = c["index"].as_u64().unwrap_or(0);
            let id = c["id"].as_str().filter(|id| !id.is_empty());
            // The server's `index` only says which pieces belong together; calls are kept in
            // the order they began, so a wild index cannot allocate or panic.
            // An id seen before names its call, whatever the index says.
            let by_id = id.and_then(|id| reply.calls.iter().position(|call| call.id == id));
            let known = by_id.or(at.get(&index).copied());
            // Some servers number every call 0, or not at all: another id under a known
            // index is the next call.
            let other = known.is_some_and(|i| {
                let had = &reply.calls[i].id;
                !had.is_empty() && id.is_some_and(|id| id != had)
            });
            let i = match known {
                Some(i) if !other => {
                    at.insert(index, i);
                    i
                }
                _ => {
                    reply.calls.push(Call::default());
                    at.insert(index, reply.calls.len() - 1);
                    reply.calls.len() - 1
                }
            };
            let call = &mut reply.calls[i];
            if let Some(id) = id {
                call.id = id.to_owned();
            }
            // A name comes whole; some servers send it again with every piece of the arguments.
            if call.name.is_empty() {
                call.name = c["function"]["name"].as_str().unwrap_or("").to_owned();
            }
            call.arguments
                .push_str(c["function"]["arguments"].as_str().unwrap_or(""));
        }
    }
    // The server stopped the model at its output limit: this is half an answer, not a whole one.
    // When tool calls were emitted, mark the whole batch truncated so the caller refuses every
    // call before execution or approval without burning transport retries.
    if length {
        if reply.calls.is_empty() {
            return Err(cut_off());
        }
        reply.truncated = true;
    }
    Ok(reply)
}

/// Reads an Anthropic `/v1/messages` SSE stream to its `message_stop`.
fn anthropic_stream(
    lines: &Lines,
    abort: &AtomicBool,
    idle: Duration,
    mut on: impl FnMut(Delta),
) -> Result<Reply, Fail> {
    let mut reply = Reply::default();
    let mut call_at = HashMap::<u64, (usize, Option<String>)>::new();
    let mut thinking_at = HashMap::<u64, (String, String)>::new();
    let mut in_tokens: u64 = 0;
    let mut cached_tokens: u64 = 0;
    let mut cache_write_tokens: u64 = 0;
    let mut out_tokens: u64 = 0;
    let mut saw_usage = false;
    let mut max_tokens_hit = false;
    let mut first = true;
    let finalize_call = |call: &mut Call, initial: Option<String>| {
        if call.arguments.trim().is_empty() {
            call.arguments = initial.unwrap_or_else(|| "{}".to_owned());
        }
    };
    loop {
        let line = match next(lines, abort, idle, first)? {
            Next::Line(line) => {
                first = false;
                line
            }
            Next::Aborted => {
                reply.calls.clear();
                reply.aborted = true;
                return Ok(reply);
            }
            Next::End => return Err(cut_off()),
        };
        let Some(event) = data(&line).and_then(|d| serde_json::from_str::<Value>(d).ok()) else {
            continue;
        };
        match event["type"].as_str().unwrap_or("") {
            "message_start" => {
                let u = &event["message"]["usage"];
                if u.is_object() {
                    let base_in = u["input_tokens"].as_u64().unwrap_or(0);
                    let cache_create = u["cache_creation_input_tokens"].as_u64().unwrap_or(0);
                    let cache_read = u["cache_read_input_tokens"].as_u64().unwrap_or(0);
                    in_tokens = base_in + cache_create + cache_read;
                    cached_tokens = cache_read;
                    cache_write_tokens = cache_create;
                    out_tokens = u["output_tokens"].as_u64().unwrap_or(0);
                    saw_usage = true;
                }
            }
            "content_block_start" => {
                let index = event["index"].as_u64().unwrap_or(0);
                let block = &event["content_block"];
                match block["type"].as_str().unwrap_or("") {
                    "tool_use" => {
                        let id = block["id"].as_str().unwrap_or("").to_owned();
                        let name = block["name"].as_str().unwrap_or("").to_owned();
                        let initial = match &block["input"] {
                            Value::Object(m) if !m.is_empty() => {
                                serde_json::to_string(&block["input"]).ok()
                            }
                            Value::Null | Value::Object(_) => None,
                            other => serde_json::to_string(other).ok(),
                        };
                        reply.calls.push(Call {
                            id,
                            name,
                            arguments: String::new(),
                        });
                        call_at.insert(index, (reply.calls.len() - 1, initial));
                    }
                    "thinking" => {
                        let txt = block["thinking"].as_str().unwrap_or("").to_owned();
                        let sig = block["signature"].as_str().unwrap_or("").to_owned();
                        thinking_at.insert(index, (txt, sig));
                    }
                    "redacted_thinking" => {
                        if let Some(data) = block["data"].as_str().filter(|s| !s.is_empty()) {
                            reply.thinking_blocks.push(json!({
                                "type": "redacted_thinking",
                                "data": data,
                            }));
                        }
                    }
                    _ => {}
                }
            }
            "content_block_delta" => {
                let index = event["index"].as_u64().unwrap_or(0);
                let delta = &event["delta"];
                match delta["type"].as_str().unwrap_or("") {
                    "text_delta" => {
                        if let Some(t) = delta["text"].as_str().filter(|t| !t.is_empty()) {
                            reply.text.push_str(t);
                            on(Delta::Text(t));
                        }
                    }
                    "thinking_delta" => {
                        if let Some(t) = delta["thinking"].as_str().filter(|t| !t.is_empty()) {
                            if let Some((txt, _)) = thinking_at.get_mut(&index) {
                                txt.push_str(t);
                            }
                            on(Delta::Thinking(t));
                        }
                    }
                    "signature_delta" => {
                        if let Some(sig) = delta["signature"].as_str()
                            && let Some((_, s)) = thinking_at.get_mut(&index)
                        {
                            s.push_str(sig);
                        }
                    }
                    "input_json_delta" => {
                        if let Some((i, _)) = call_at.get(&index) {
                            reply.calls[*i]
                                .arguments
                                .push_str(delta["partial_json"].as_str().unwrap_or(""));
                        }
                    }
                    _ => {}
                }
            }
            "content_block_stop" => {
                let index = event["index"].as_u64().unwrap_or(0);
                if let Some((i, initial)) = call_at.remove(&index) {
                    finalize_call(&mut reply.calls[i], initial);
                }
                if let Some((txt, sig)) = thinking_at.remove(&index)
                    && !sig.is_empty()
                {
                    reply.thinking_blocks.push(json!({
                        "type": "thinking",
                        "thinking": txt,
                        "signature": sig,
                    }));
                }
            }
            "message_delta" => {
                if event["delta"]["stop_reason"] == "max_tokens" {
                    max_tokens_hit = true;
                }
                if let Some(o) = event["usage"]["output_tokens"].as_u64() {
                    out_tokens = o;
                    saw_usage = true;
                }
            }
            "message_stop" => {
                // Flush any unstopped signed thinking blocks (in index order).
                let mut rem: Vec<(u64, (String, String))> = thinking_at.drain().collect();
                rem.sort_by_key(|(idx, _)| *idx);
                for (_, (txt, sig)) in rem {
                    if !sig.is_empty() {
                        reply.thinking_blocks.push(json!({
                            "type": "thinking",
                            "thinking": txt,
                            "signature": sig,
                        }));
                    }
                }
                // Finalize any unstopped tool_use blocks and ensure valid `{}` JSON when empty.
                for (i, initial) in call_at.drain().map(|(_, v)| v) {
                    finalize_call(&mut reply.calls[i], initial);
                }
                for call in &mut reply.calls {
                    if call.arguments.trim().is_empty() {
                        call.arguments = "{}".to_owned();
                    }
                }
                if saw_usage {
                    reply.usage = Some(Tokens {
                        input: in_tokens,
                        cached: cached_tokens,
                        cache_write: cache_write_tokens,
                        output: out_tokens,
                    });
                }
                if max_tokens_hit {
                    if reply.calls.is_empty() {
                        return Err(cut_off());
                    }
                    reply.truncated = true;
                }
                return Ok(reply);
            }
            "error" => {
                let msg = event["error"]["message"]
                    .as_str()
                    .unwrap_or("unknown error");
                let kind = event["error"]["type"].as_str().unwrap_or("error");
                return Err(stream_fail(
                    format!("the model server failed: {kind}: {msg}"),
                    Some(kind),
                ));
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stream that has these lines and then ends.
    fn stream(lines: &[&str]) -> Lines {
        let (tx, rx) = mpsc::channel();
        for line in lines {
            tx.send(Ok((*line).to_owned())).unwrap();
        }
        rx
    }

    fn read_chat(lines: &[&str]) -> Reply {
        let idle = Duration::from_secs(5);
        chat(&stream(lines), &AtomicBool::new(false), idle, |_| {})
            .unwrap_or_else(|e| panic!("{}", e.why))
    }

    fn read_responses(lines: &[&str]) -> Reply {
        let idle = Duration::from_secs(5);
        responses(&stream(lines), &AtomicBool::new(false), idle, |_| {})
            .unwrap_or_else(|e| panic!("{}", e.why))
    }

    #[test]
    fn a_fallback_models_refusal_of_web_search_leaves_the_primary_its_search() {
        use std::io::Write;
        use std::net::TcpListener;

        fn offers_search(body: &Value) -> bool {
            body["tools"]
                .as_array()
                .is_some_and(|tools| tools.iter().any(|t| t["type"] == WEB_SEARCH))
        }

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1", listener.local_addr().unwrap());
        // Four requests: `fb` with search (refused), `fb` without, `primary` with search, and
        // `fb` again at `url/`, without.
        let server = std::thread::spawn(move || {
            let mut bodies = Vec::new();
            for _ in 0..4 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut length = 0;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if line.trim_end().is_empty() {
                        break;
                    }
                    if let Some((name, value)) = line.split_once(':')
                        && name.eq_ignore_ascii_case("content-length")
                    {
                        length = value.trim().parse().unwrap();
                    }
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let body: Value = serde_json::from_slice(&body).unwrap();
                let reply = if offers_search(&body) && body["model"] == "fb" {
                    "HTTP/1.1 400 Bad Request\r\ncontent-type: application/json\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{}".to_owned()
                } else {
                    let event = r#"data: {"type":"response.completed","response":{}}"#;
                    format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n{event}\n\n"
                    )
                };
                stream.write_all(reply.as_bytes()).unwrap();
                bodies.push(body);
            }
            bodies
        });

        let provider = Provider::new(Arc::default());
        let tools = json!([]);
        let ask = |model: &'static str| Ask {
            model,
            effort: None,
            system: "",
            messages: &[],
            last: None,
            tools: &tools,
            web_search: true,
            cache_key: None,
            prompt_cache: true,
        };
        let abort = AtomicBool::new(false);
        provider
            .stream(&url, None, Api::Responses, &ask("fb"), &abort, |_| {})
            .unwrap_or_else(|e| panic!("{}", e.why));
        provider
            .stream(&url, None, Api::Responses, &ask("primary"), &abort, |_| {})
            .unwrap_or_else(|e| panic!("{}", e.why));
        // The same server with a trailing `/`: `fb`'s refusal holds there too.
        let slashed = format!("{url}/");
        provider
            .stream(&slashed, None, Api::Responses, &ask("fb"), &abort, |_| {})
            .unwrap_or_else(|e| panic!("{}", e.why));

        let bodies = server.join().unwrap();
        assert_eq!(bodies[0]["model"], "fb");
        assert!(offers_search(&bodies[0]), "{}", bodies[0]);
        assert_eq!(bodies[1]["model"], "fb");
        assert!(!offers_search(&bodies[1]), "{}", bodies[1]);
        assert_eq!(bodies[2]["model"], "primary");
        assert!(offers_search(&bodies[2]), "{}", bodies[2]);
        assert_eq!(bodies[3]["model"], "fb");
        assert!(!offers_search(&bodies[3]), "{}", bodies[3]);
    }

    #[test]
    fn a_chat_stream_counts_the_last_usage_it_carries_and_none_when_it_carries_none() {
        let reply = read_chat(&[
            r#"data: {"choices":[{"delta":{"content":"hi"}}],"usage":null}"#,
            r#"data: {"choices":[{"delta":{},"finish_reason":"stop"}]}"#,
            r#"data: {"choices":[],"usage":{"prompt_tokens":100,"completion_tokens":20,"prompt_tokens_details":{"cached_tokens":40}}}"#,
            "data: [DONE]",
        ]);
        let want = Tokens {
            input: 100,
            cached: 40,
            cache_write: 0,
            output: 20,
        };
        assert_eq!((reply.text.as_str(), reply.usage), ("hi", Some(want)));

        // A server that adds up as it goes, or has no cache figure.
        let reply = read_chat(&[
            r#"data: {"choices":[{"delta":{"content":"a"}}],"usage":{"prompt_tokens":10,"completion_tokens":1}}"#,
            r#"data: {"choices":[{"delta":{"content":"b"}}],"usage":{"prompt_tokens":10,"completion_tokens":2}}"#,
            "data: [DONE]",
        ]);
        assert_eq!(
            reply.usage,
            Some(Tokens {
                input: 10,
                cached: 0,
                cache_write: 0,
                output: 2
            })
        );

        let reply = read_chat(&[
            r#"data: {"choices":[{"delta":{"content":"hi"},"finish_reason":"stop"}]}"#,
            "data: [DONE]",
        ]);
        assert_eq!(reply.usage, None);
    }

    #[test]
    fn a_responses_stream_counts_the_usage_of_its_completed_event() {
        let reply = read_responses(&[
            r#"data: {"type":"response.output_text.delta","delta":"hi"}"#,
            r#"data: {"type":"response.completed","response":{"usage":{"input_tokens":50,"output_tokens":7,"input_tokens_details":{"cached_tokens":10,"cache_write_tokens":30}}}}"#,
        ]);
        assert_eq!(
            reply.usage,
            Some(Tokens {
                input: 50,
                cached: 10,
                cache_write: 30,
                output: 7
            })
        );
        let reply = read_responses(&[r#"data: {"type":"response.completed","response":{}}"#]);
        assert_eq!(reply.usage, None);
    }

    #[test]
    fn an_anthropic_stream_parses_thinking_text_tool_calls_and_cache_usage() {
        let mut thinking = String::new();
        let mut text = String::new();
        let lines = stream(&[
            r#"data: {"type":"message_start","message":{"usage":{"input_tokens":100,"cache_creation_input_tokens":20,"cache_read_input_tokens":80,"output_tokens":1}}}"#,
            r#"data: {"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}"#,
            r#"data: {"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"plan"}}"#,
            r#"data: {"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}"#,
            r#"data: {"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"checking"}}"#,
            r#"data: {"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":"toolu_1","name":"read","input":{}}}"#,
            r#"data: {"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"{\"path\":"}}"#,
            r#"data: {"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"\"a.txt\"}"}}"#,
            r#"data: {"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":35}}"#,
            r#"data: {"type":"message_stop"}"#,
        ]);
        let reply = anthropic_stream(
            &lines,
            &AtomicBool::new(false),
            Duration::from_secs(5),
            |d| match d {
                Delta::Thinking(t) => thinking.push_str(t),
                Delta::Text(t) => text.push_str(t),
                _ => {}
            },
        )
        .unwrap_or_else(|e| panic!("{}", e.why));
        assert_eq!(thinking, "plan");
        assert_eq!(text, "checking");
        assert_eq!(reply.text, "checking");
        assert_eq!(reply.calls.len(), 1);
        assert_eq!(reply.calls[0].id, "toolu_1");
        assert_eq!(reply.calls[0].name, "read");
        assert_eq!(reply.calls[0].arguments, r#"{"path":"a.txt"}"#);
        assert_eq!(
            reply.usage,
            Some(Tokens {
                input: 200,
                cached: 80,
                cache_write: 20,
                output: 35,
            })
        );
    }

    #[test]
    fn anthropic_messages_groups_consecutive_tool_results_and_auto_detects_url() {
        let msgs = [
            json!({"role": "user", "content": "check two files"}),
            json!({
                "role": "assistant",
                "content": "",
                "tool_calls": [
                    {"id": "c1", "type": "function", "function": {"name": "read", "arguments": "{\"path\":\"a\"}"}},
                    {"id": "c2", "type": "function", "function": {"name": "read", "arguments": "{\"path\":\"b\"}"}}
                ]
            }),
            json!({"role": "tool", "tool_call_id": "c1", "content": "alpha"}),
            json!({"role": "tool", "tool_call_id": "c2", "content": "beta"}),
        ];
        let out = anthropic_messages(msgs.iter(), "claude-sonnet-4-5", false);
        assert_eq!(out.len(), 3);
        assert_eq!(out[2]["role"], "user");
        assert_eq!(out[2]["content"].as_array().unwrap().len(), 2);
        assert_eq!(out[2]["content"][0]["tool_use_id"], "c1");
        assert_eq!(out[2]["content"][1]["tool_use_id"], "c2");
        assert_eq!(detect_api("https://api.anthropic.com/v1"), Api::Anthropic);
        assert_eq!(detect_api("http://127.0.0.1:4100/v1"), Api::Chat);
    }

    #[test]
    fn the_first_line_may_take_four_times_as_long_as_a_later_silence() {
        let idle = Duration::from_millis(100);
        let line = r#"data: {"choices":[{"delta":{"content":"hi"},"finish_reason":"stop"}]}"#;
        // A server that reads a long prompt: 150 ms is over `idle` but well inside four times it.
        let (tx, lines) = mpsc::channel();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(150));
            tx.send(Ok(line.to_owned())).unwrap();
            tx.send(Ok("data: [DONE]".to_owned())).unwrap();
        });
        let reply = chat(&lines, &AtomicBool::new(false), idle, |_| {});
        assert_eq!(reply.unwrap_or_else(|e| panic!("{}", e.why)).text, "hi");

        // After the first line, `idle` of silence ends the call.
        let (tx, lines) = mpsc::channel();
        tx.send(Ok(
            r#"data: {"choices":[{"delta":{"content":"hi"}}]}"#.to_owned()
        ))
        .unwrap();
        let silent = chat(&lines, &AtomicBool::new(false), idle, |_| {});
        assert!(silent.is_err_and(|e| e.why.contains("sent nothing")));
        drop(tx);
    }

    #[test]
    fn multimodal_tool_images_format_natively_for_chat_responses_and_anthropic() {
        let msgs = [json!({
            "role": "tool",
            "tool_call_id": "t1",
            "content": "Image: shot.png (image/png, 1x1, 8 bytes)",
            "images": [{"mime": "image/png", "data": "iVBORw=="}]
        })];
        let sys = json!({"role": "system", "content": "sys"});

        // Chat Completions strips `images` from tool message and appends a user vision message.
        let chat_out = chat_messages(&sys, msgs.iter());
        assert_eq!(chat_out.len(), 3);
        assert!(chat_out[1].get("images").is_none());
        assert_eq!(chat_out[2]["role"], "user");
        assert_eq!(
            chat_out[2]["content"][1]["image_url"]["url"],
            "data:image/png;base64,iVBORw=="
        );

        // Responses API emits `input_text` + `input_image` directly inside `function_call_output`.
        let resp_out = input(msgs.iter(), "gpt-5");
        assert_eq!(resp_out[0]["type"], "function_call_output");
        assert_eq!(resp_out[0]["output"][0]["type"], "input_text");
        assert_eq!(resp_out[0]["output"][1]["type"], "input_image");
        assert_eq!(
            resp_out[0]["output"][1]["image_url"],
            "data:image/png;base64,iVBORw=="
        );

        // Anthropic Messages emits `text` + `image` base64 source directly inside `tool_result`.
        let anth_out = anthropic_messages(msgs.iter(), "claude-sonnet-4-5", false);
        let tr = &anth_out[0]["content"][0];
        assert_eq!(tr["type"], "tool_result");
        assert_eq!(tr["content"][1]["type"], "image");
        assert_eq!(tr["content"][1]["source"]["media_type"], "image/png");
        assert_eq!(tr["content"][1]["source"]["data"], "iVBORw==");
    }

    #[test]
    fn circuit_breaker_transitions_closed_open_half_open_closed_deterministically() {
        let t0 = Instant::now();
        let cooldown = Duration::from_secs(60);
        let mut cb = CircuitBreaker::new(2, cooldown);
        assert_eq!(
            cb.state(),
            CircuitState::Closed {
                consecutive_failures: 0
            }
        );
        assert_eq!(cb.route_at(t0), Route::Primary);

        // 1st eligible failure stays Closed with count = 1.
        cb.record_primary_failure_at(t0, true);
        assert_eq!(
            cb.state(),
            CircuitState::Closed {
                consecutive_failures: 1
            }
        );
        assert_eq!(cb.route_at(t0 + Duration::from_secs(1)), Route::Primary);

        // 2nd consecutive eligible failure opens circuit until t1 + 60s.
        let t1 = t0 + Duration::from_secs(5);
        cb.record_primary_failure_at(t1, true);
        let until = t1 + cooldown;
        assert_eq!(cb.state(), CircuitState::Open { until });

        // Before cooldown ends, route goes straight to Fallback.
        assert_eq!(cb.route_at(t1 + Duration::from_secs(30)), Route::Fallback);
        assert_eq!(cb.state(), CircuitState::Open { until });

        // At cooldown boundary (now >= until), transitions to HalfOpen and probes primary.
        assert_eq!(cb.route_at(until), Route::PrimaryProbe);
        assert_eq!(cb.state(), CircuitState::HalfOpen);
        assert_eq!(
            cb.route_at(until + Duration::from_secs(1)),
            Route::PrimaryProbe
        );

        // Primary success resets circuit back to Closed { 0 }.
        cb.record_primary_success();
        assert_eq!(
            cb.state(),
            CircuitState::Closed {
                consecutive_failures: 0
            }
        );
        assert_eq!(cb.route_at(until + Duration::from_secs(2)), Route::Primary);
    }

    #[test]
    fn circuit_breaker_reopens_from_half_open_and_ignores_ineligible_failures() {
        let t0 = Instant::now();
        let cooldown = Duration::from_secs(30);
        // Threshold 0 clamps to 1.
        let mut cb = CircuitBreaker::new(0, cooldown);

        // Ineligible failure (e.g. 400 bad request or streamed error) leaves circuit unchanged.
        cb.record_primary_failure_at(t0, false);
        assert_eq!(
            cb.state(),
            CircuitState::Closed {
                consecutive_failures: 0
            }
        );

        // One eligible failure opens immediately (clamped threshold = 1).
        cb.record_primary_failure_at(t0, true);
        let first_until = t0 + cooldown;
        assert_eq!(cb.state(), CircuitState::Open { until: first_until });

        // After cooldown, enter HalfOpen.
        assert_eq!(cb.route_at(first_until), Route::PrimaryProbe);
        assert_eq!(cb.state(), CircuitState::HalfOpen);

        // Ineligible failure during HalfOpen does not re-open circuit.
        cb.record_primary_failure_at(first_until + Duration::from_secs(1), false);
        assert_eq!(cb.state(), CircuitState::HalfOpen);

        // Eligible failure during HalfOpen immediately re-opens for another cooldown.
        let t_fail = first_until + Duration::from_secs(2);
        cb.record_primary_failure_at(t_fail, true);
        assert_eq!(
            cb.state(),
            CircuitState::Open {
                until: t_fail + cooldown
            }
        );
        assert_eq!(
            cb.route_at(t_fail + Duration::from_secs(10)),
            Route::Fallback
        );
    }

    #[test]
    fn circuit_breaker_success_resets_partial_failure_streak() {
        let t0 = Instant::now();
        let mut cb = CircuitBreaker::new(2, Duration::from_secs(60));
        cb.record_primary_failure_at(t0, true);
        assert_eq!(
            cb.state(),
            CircuitState::Closed {
                consecutive_failures: 1
            }
        );
        cb.record_primary_success();
        assert_eq!(
            cb.state(),
            CircuitState::Closed {
                consecutive_failures: 0
            }
        );
        // One more failure after a success still stays closed.
        cb.record_primary_failure_at(t0 + Duration::from_secs(1), true);
        assert_eq!(
            cb.state(),
            CircuitState::Closed {
                consecutive_failures: 1
            }
        );
    }

    #[test]
    fn fallback_policy_matches_filters_reasons_and_rejects_streamed_or_ineligible_errors() {
        let target = FallbackTarget {
            url: "http://127.0.0.1:9999/v1".into(),
            api: None,
            model: "backup-model".into(),
            api_key: None,
        };
        let mut policy = FallbackPolicy::new(target);

        let make_fail = |reason: Option<FallbackReason>, eligible: bool, streamed: bool| Fail {
            why: "err".into(),
            transient: eligible,
            fallback_eligible: eligible,
            reason,
            streamed,
            wait: None,
            once: false,
        };

        // Default policy matches all three unstreamed eligible reasons.
        assert!(policy.matches(&make_fail(Some(FallbackReason::RateLimit), true, false)));
        assert!(policy.matches(&make_fail(Some(FallbackReason::ServerError), true, false)));
        assert!(policy.matches(&make_fail(Some(FallbackReason::Transport), true, false)));

        // Never matches once output has streamed.
        assert!(!policy.matches(&make_fail(Some(FallbackReason::Transport), true, true)));
        assert!(!policy.matches(&make_fail(Some(FallbackReason::ServerError), true, true)));

        // Never matches ineligible errors (e.g. 400 / 401).
        assert!(!policy.matches(&make_fail(None, false, false)));
        assert!(!policy.matches(&make_fail(Some(FallbackReason::RateLimit), false, false)));

        // Respects restricted `on` reasons.
        policy.on = vec![FallbackReason::RateLimit];
        assert!(policy.matches(&make_fail(Some(FallbackReason::RateLimit), true, false)));
        assert!(!policy.matches(&make_fail(Some(FallbackReason::ServerError), true, false)));
        assert!(!policy.matches(&make_fail(Some(FallbackReason::Transport), true, false)));
    }

    #[test]
    fn fallback_target_debug_redacts_api_key_and_from_lookup_parses_settings() {
        let synthetic = format!("unit-fb-key-{}", std::process::id());
        let with_key = FallbackTarget {
            url: "http://127.0.0.1:4101/v1".into(),
            api: Some(Api::Anthropic),
            model: "backup-m".into(),
            api_key: Some(synthetic.clone()),
        };
        let dbg = format!("{with_key:?}");
        assert!(!dbg.contains(&synthetic), "key leaked into Debug: {dbg}");
        assert!(dbg.contains("[redacted]"), "expected redacted tag: {dbg}");

        let without_key = FallbackTarget {
            api_key: None,
            ..with_key
        };
        let dbg_none = format!("{without_key:?}");
        assert!(dbg_none.contains("api_key: None"), "{dbg_none}");

        // Missing URL or model yields None.
        assert!(FallbackPolicy::from_lookup(|_| None).is_none());

        let parsed = FallbackPolicy::from_lookup(|k| match k {
            "BATE_FALLBACK_URL" => Some("http://127.0.0.1:4200/v1".into()),
            "BATE_FALLBACK_MODEL" => Some("secondary-m".into()),
            "BATE_FALLBACK_API" => Some("responses".into()),
            FALLBACK_KEY => Some(synthetic.clone()),
            "BATE_FALLBACK_ON" => Some("429,5xx".into()),
            "BATE_FALLBACK_THRESHOLD" => Some("0".into()),
            "BATE_FALLBACK_COOLDOWN_MS" => Some("250".into()),
            _ => None,
        })
        .expect("policy parsed");
        assert_eq!(parsed.target.url, "http://127.0.0.1:4200/v1");
        assert_eq!(parsed.target.model, "secondary-m");
        assert_eq!(parsed.target.api, Some(Api::Responses));
        assert_eq!(parsed.target.effective_api(), Api::Responses);
        assert_eq!(parsed.target.api_key.as_deref(), Some(synthetic.as_str()));
        assert_eq!(
            parsed.on,
            vec![FallbackReason::RateLimit, FallbackReason::ServerError]
        );
        assert_eq!(parsed.failure_threshold, 1);
        assert_eq!(parsed.cooldown, Duration::from_millis(250));
    }

    #[test]
    fn responses_body_sets_truncation_disabled() {
        let msgs = [json!({"role": "user", "content": "hello"})];
        let tools = json!([]);
        let ask = Ask {
            model: "gpt-5",
            effort: None,
            system: "sys",
            messages: &msgs,
            last: None,
            tools: &tools,
            web_search: false,
            cache_key: Some("sess-1"),
            prompt_cache: true,
        };
        let body = responses_body(&ask, false);
        assert_eq!(body["truncation"], "disabled");
        assert_eq!(body["store"], false);
        assert_eq!(body["stream"], true);
    }

    #[test]
    fn transient_sse_error_events_are_classified_for_retry_and_fallback() {
        let idle = Duration::from_secs(5);
        let abort = AtomicBool::new(false);
        let classify = |got: Result<Reply, Fail>| {
            let fail = got.err().expect("an error event fails the call");
            (fail.transient, fail.fallback_eligible, fail.reason)
        };
        let server = (true, true, Some(FallbackReason::ServerError));
        let rate = (true, true, Some(FallbackReason::RateLimit));
        let refused = (false, false, None);

        let anthropic =
            |line: &str| classify(anthropic_stream(&stream(&[line]), &abort, idle, |_| {}));
        assert_eq!(
            anthropic(
                r#"data: {"type":"error","error":{"type":"overloaded_error","message":"busy"}}"#
            ),
            server
        );
        assert_eq!(
            anthropic(
                r#"data: {"type":"error","error":{"type":"invalid_request_error","message":"bad"}}"#
            ),
            refused
        );

        let responses = |line: &str| classify(responses(&stream(&[line]), &abort, idle, |_| {}));
        assert_eq!(
            responses(
                r#"data: {"type":"response.failed","response":{"error":{"code":"rate_limit_exceeded","message":"slow"}}}"#
            ),
            rate
        );
        assert_eq!(
            responses(
                r#"data: {"type":"response.failed","response":{"error":{"code":"invalid_prompt","message":"no"}}}"#
            ),
            refused
        );

        let chat = |line: &str| classify(chat(&stream(&[line]), &abort, idle, |_| {}));
        assert_eq!(
            chat(r#"data: {"error":{"type":"model_overloaded","message":"try again"}}"#),
            server
        );
        assert_eq!(
            chat(r#"data: {"error":{"code":"slow_down","message":"backoff"}}"#),
            rate
        );
    }

    #[test]
    fn chat_stream_ignores_null_error_field_and_empty_keepalive_data_lines() {
        let reply = read_chat(&[
            "data:",
            "data:   ",
            r#"data: {"choices":[{"delta":{"content":"hello"}}],"error":null}"#,
            "data: \t ",
            r#"data: {"choices":[{"delta":{"content":" world"},"finish_reason":"stop"}],"error":null}"#,
            "data: [DONE]",
        ]);
        assert_eq!(reply.text, "hello world");
    }

    #[test]
    fn anthropic_stream_preserves_initial_tool_input_and_handles_whitespace_partial_json() {
        let idle = Duration::from_secs(5);
        let abort = AtomicBool::new(false);
        let reply = anthropic_stream(
            &stream(&[
                // 1) Initial non-empty input with no deltas, closed via content_block_stop.
                r#"data: {"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"t1","name":"read","input":{"path":"a.txt"}}}"#,
                r#"data: {"type":"content_block_stop","index":0}"#,
                // 2) Initial non-empty input with whitespace-only partial_json delta.
                r#"data: {"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"t2","name":"read","input":{"path":"b.txt"}}}"#,
                r#"data: {"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"  \n "}}"#,
                r#"data: {"type":"content_block_stop","index":1}"#,
                // 3) Empty input with whitespace-only partial_json -> `{}`.
                r#"data: {"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":"t3","name":"ping","input":{}}}"#,
                r#"data: {"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"   "}}"#,
                r#"data: {"type":"content_block_stop","index":2}"#,
                // 4) Initial input without content_block_stop (finalized at message_stop).
                r#"data: {"type":"content_block_start","index":3,"content_block":{"type":"tool_use","id":"t4","name":"read","input":{"path":"c.txt"}}}"#,
                r#"data: {"type":"message_stop"}"#,
            ]),
            &abort,
            idle,
            |_| {},
        )
        .unwrap_or_else(|e| panic!("{}", e.why));
        assert_eq!(reply.calls.len(), 4);
        assert_eq!(reply.calls[0].arguments, r#"{"path":"a.txt"}"#);
        assert_eq!(reply.calls[1].arguments, r#"{"path":"b.txt"}"#);
        assert_eq!(reply.calls[2].arguments, "{}");
        assert_eq!(reply.calls[3].arguments, r#"{"path":"c.txt"}"#);
    }

    #[test]
    fn anthropic_body_replays_valid_thinking_for_same_model_and_legacy_sessions_only() {
        let tools = json!([]);
        let valid_tb = json!({"type": "thinking", "thinking": "plan", "signature": "sig_1"});
        let redacted_tb = json!({"type": "redacted_thinking", "data": "REDACT_1"});
        let msgs = [
            json!({"role": "user", "content": "q1"}),
            json!({
                "role": "assistant",
                "content": "a1",
                "thinking_blocks": [valid_tb, redacted_tb],
                "reasoning_model": "claude-sonnet-4-5"
            }),
            json!({"role": "user", "content": "q2"}),
            json!({
                "role": "assistant",
                "content": "a2",
                "thinking_blocks": [{"type": "thinking", "thinking": "legacy", "signature": "sig_legacy"}]
            }),
            json!({"role": "user", "content": "q3"}),
        ];

        let make_ask = |model: &'static str, effort: Option<&'static str>| Ask {
            model,
            effort,
            system: "sys",
            messages: &msgs,
            last: None,
            tools: &tools,
            web_search: false,
            cache_key: None,
            prompt_cache: true,
        };

        // Same model with active effort replays both same-model and legacy thinking blocks.
        let same = anthropic_body(&make_ask("claude-sonnet-4-5", Some("medium")));
        assert_eq!(same["thinking"]["budget_tokens"], 4096);
        assert_eq!(
            same["messages"][1]["content"],
            json!([
                {"type": "thinking", "thinking": "plan", "signature": "sig_1"},
                {"type": "redacted_thinking", "data": "REDACT_1"},
                {"type": "text", "text": "a1"}
            ])
        );
        assert_eq!(
            same["messages"][3]["content"],
            json!([
                {"type": "thinking", "thinking": "legacy", "signature": "sig_legacy"},
                {"type": "text", "text": "a2"}
            ])
        );

        // Switching to a different model strips stamped foreign thinking blocks while keeping
        // legacy (unstamped) thinking blocks and preserving assistant text.
        let other = anthropic_body(&make_ask("claude-opus-4-1", Some("medium")));
        assert_eq!(
            other["messages"][1]["content"],
            json!([{"type": "text", "text": "a1"}])
        );
        assert_eq!(
            other["messages"][3]["content"],
            json!([
                {"type": "thinking", "thinking": "legacy", "signature": "sig_legacy"},
                {"type": "text", "text": "a2"}
            ])
        );

        // With effort disabled (`None` or `"off"`), thinking blocks are stripped and `thinking` is omitted.
        for effort in [None, Some("off"), Some("none")] {
            let no_effort = anthropic_body(&make_ask("claude-sonnet-4-5", effort));
            assert!(no_effort.get("thinking").is_none());
            assert_eq!(
                no_effort["messages"][1]["content"],
                json!([{"type": "text", "text": "a1"}])
            );
            assert_eq!(
                no_effort["messages"][3]["content"],
                json!([{"type": "text", "text": "a2"}])
            );
        }

        // An assistant turn containing only stripped thinking blocks is not emitted as an empty turn.
        let thinking_only = [
            json!({"role": "user", "content": "q1"}),
            json!({
                "role": "assistant",
                "content": "",
                "thinking_blocks": [{"type": "thinking", "thinking": "only", "signature": "sig_only"}],
                "reasoning_model": "claude-sonnet-4-5"
            }),
            json!({"role": "user", "content": "q2"}),
        ];
        let stripped_only = anthropic_body(&Ask {
            model: "claude-opus-4-1",
            effort: Some("medium"),
            system: "sys",
            messages: &thinking_only,
            last: None,
            tools: &tools,
            web_search: false,
            cache_key: None,
            prompt_cache: true,
        });
        assert_eq!(stripped_only["messages"].as_array().unwrap().len(), 1);
        assert_eq!(stripped_only["messages"][0]["role"], "user");
    }

    #[test]
    fn anthropic_body_strips_unsigned_or_malformed_thinking_blocks() {
        let tools = json!([]);
        let cases = [
            json!([{"type": "thinking", "thinking": "empty sig", "signature": ""}]),
            json!([{"type": "thinking", "thinking": "missing sig"}]),
            json!([
                {"type": "thinking", "thinking": "ok", "signature": "sig_1"},
                {"type": "thinking", "thinking": "broken", "signature": ""}
            ]),
            json!([{"type": "redacted_thinking", "data": ""}]),
            json!([{"type": "unknown", "data": "x"}]),
        ];
        for tb in cases {
            let msgs = [
                json!({"role": "user", "content": "q"}),
                json!({
                    "role": "assistant",
                    "content": "answer",
                    "thinking_blocks": tb,
                    "reasoning_model": "claude-sonnet-4-5"
                }),
                json!({"role": "user", "content": "next"}),
            ];
            let body = anthropic_body(&Ask {
                model: "claude-sonnet-4-5",
                effort: Some("medium"),
                system: "sys",
                messages: &msgs,
                last: None,
                tools: &tools,
                web_search: false,
                cache_key: None,
                prompt_cache: true,
            });
            assert_eq!(
                body["messages"][1]["content"],
                json!([{"type": "text", "text": "answer"}])
            );
        }
    }

    #[test]
    fn responses_body_scopes_reasoning_items_by_model_and_allows_legacy_sessions() {
        let tools = json!([]);
        let call = json!({
            "id": "fc_1",
            "type": "function",
            "function": {"name": "read", "arguments": "{\"path\":\"a.txt\"}"}
        });
        let msgs = [
            json!({"role": "user", "content": "read a.txt"}),
            json!({
                "role": "assistant",
                "content": "",
                "tool_calls": [call],
                "reasoning_items": [{"type": "reasoning", "id": "rs_1", "encrypted_content": "ENC_1"}],
                "reasoning_model": "gpt-5.6-luna"
            }),
            json!({"role": "tool", "tool_call_id": "fc_1", "content": "alpha"}),
            json!({
                "role": "assistant",
                "content": "legacy reply",
                "reasoning_items": [{"type": "reasoning", "id": "rs_old", "encrypted_content": "ENC_OLD"}]
            }),
            json!({"role": "user", "content": "next"}),
        ];

        // Same model replays both stamped and legacy reasoning items.
        let same = responses_body(
            &Ask {
                model: "gpt-5.6-luna",
                effort: Some("medium"),
                system: "sys",
                messages: &msgs,
                last: None,
                tools: &tools,
                web_search: false,
                cache_key: None,
                prompt_cache: true,
            },
            false,
        );
        let same_input = same["input"].as_array().unwrap();
        assert!(same_input.iter().any(|i| i["id"] == "rs_1"));
        assert!(same_input.iter().any(|i| i["id"] == "rs_old"));

        // Different model strips foreign `rs_1`, keeps legacy `rs_old`, and keeps `function_call`.
        let other = responses_body(
            &Ask {
                model: "gpt-5.6-mini",
                effort: Some("medium"),
                system: "sys",
                messages: &msgs,
                last: None,
                tools: &tools,
                web_search: false,
                cache_key: None,
                prompt_cache: true,
            },
            false,
        );
        let other_input = other["input"].as_array().unwrap();
        assert!(!other_input.iter().any(|i| i["id"] == "rs_1"));
        assert!(other_input.iter().any(|i| i["id"] == "rs_old"));
        assert!(
            other_input
                .iter()
                .any(|i| i["type"] == "function_call" && i["call_id"] == "fc_1")
        );
    }

    #[test]
    fn chat_messages_strips_reasoning_model_and_other_internal_fields() {
        let sys = json!({"role": "system", "content": "sys"});
        let msgs = [
            json!({
                "role": "assistant",
                "content": "hello",
                "reasoning_items": [{"type": "reasoning", "encrypted_content": "ENC"}],
                "thinking_blocks": [{"type": "thinking", "thinking": "t", "signature": "s"}],
                "reasoning_model": "claude-sonnet-4-5"
            }),
            json!({
                "role": "assistant",
                "content": "only model tag",
                "reasoning_model": "gpt-5"
            }),
        ];
        let out = chat_messages(&sys, msgs.iter());
        assert_eq!(out.len(), 3);
        for m in &out[1..] {
            assert!(m.get("reasoning_items").is_none());
            assert!(m.get("thinking_blocks").is_none());
            assert!(m.get("reasoning_model").is_none());
        }
        assert_eq!(out[1]["content"], "hello");
        assert_eq!(out[2]["content"], "only model tag");
    }

    #[test]
    fn truncated_tool_batches_mark_reply_truncated_while_text_only_cutoff_still_errors() {
        let idle = Duration::from_secs(5);
        let abort = AtomicBool::new(false);

        // Chat Completions: finish_reason=length with tool calls returns Ok(reply) with truncated=true.
        let chat_reply = read_chat(&[
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","type":"function","function":{"name":"read","arguments":"{\"path\":\"a.txt\"}"}}]}}]}"#,
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":1,"id":"c2","type":"function","function":{"name":"write","arguments":"{\"path\":\"b.txt\",\"content\":\"cut"}}]}}]}"#,
            r#"data: {"choices":[{"delta":{},"finish_reason":"length"}]}"#,
            "data: [DONE]",
        ]);
        assert!(chat_reply.truncated);
        assert_eq!(chat_reply.calls.len(), 2);

        // Chat Completions: finish_reason=length with no tool calls still returns cut_off Err.
        let chat_text_cutoff = chat(
            &stream(&[
                r#"data: {"choices":[{"delta":{"content":"halfway"}}]}"#,
                r#"data: {"choices":[{"delta":{},"finish_reason":"length"}]}"#,
                "data: [DONE]",
            ]),
            &abort,
            idle,
            |_| {},
        );
        assert!(chat_text_cutoff.is_err_and(|e| e.why.contains("cut off")));

        // Anthropic Messages: stop_reason=max_tokens with tool_use blocks sets truncated=true,
        // even though empty arguments normalize to `{}`.
        let anth_reply = anthropic_stream(
            &stream(&[
                r#"data: {"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"t1","name":"read","input":{}}}"#,
                r#"data: {"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"path\":\"a.txt\"}"}}"#,
                r#"data: {"type":"content_block_stop","index":0}"#,
                r#"data: {"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"t2","name":"write","input":{}}}"#,
                r#"data: {"type":"message_delta","delta":{"stop_reason":"max_tokens"},"usage":{"output_tokens":64}}"#,
                r#"data: {"type":"message_stop"}"#,
            ]),
            &abort,
            idle,
            |_| {},
        )
        .unwrap_or_else(|e| panic!("{}", e.why));
        assert!(anth_reply.truncated);
        assert_eq!(anth_reply.calls.len(), 2);
        assert_eq!(anth_reply.calls[1].arguments, "{}");

        // Anthropic Messages: stop_reason=max_tokens with no tool calls still returns cut_off Err.
        let anth_text_cutoff = anthropic_stream(
            &stream(&[
                r#"data: {"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}"#,
                r#"data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"half"}}"#,
                r#"data: {"type":"message_delta","delta":{"stop_reason":"max_tokens"},"usage":{"output_tokens":64}}"#,
                r#"data: {"type":"message_stop"}"#,
            ]),
            &abort,
            idle,
            |_| {},
        );
        assert!(anth_text_cutoff.is_err_and(|e| e.why.contains("cut off")));
    }

    #[test]
    fn responses_incomplete_after_function_call_returns_error_and_discards_batch() {
        let idle = Duration::from_secs(5);
        let abort = AtomicBool::new(false);
        let res = responses(
            &stream(&[
                r#"data: {"type":"response.output_item.done","item":{"type":"function_call","call_id":"fc_1","name":"write","arguments":"{\"path\":\"a.txt\",\"content\":\"ok\"}"}}"#,
                r#"data: {"type":"response.incomplete","response":{"incomplete_details":{"reason":"max_output_tokens"}}}"#,
            ]),
            &abort,
            idle,
            |_| {},
        );
        assert!(res.is_err_and(|e| e.why.contains("max_output_tokens")));
    }

    #[test]
    fn anthropic_body_toggles_all_cache_control_breakpoints_via_prompt_cache() {
        fn count_cache_controls(v: &Value) -> usize {
            match v {
                Value::Object(map) => {
                    usize::from(map.contains_key("cache_control"))
                        + map.values().map(count_cache_controls).sum::<usize>()
                }
                Value::Array(arr) => arr.iter().map(count_cache_controls).sum(),
                _ => 0,
            }
        }

        let msgs = [json!({"role": "user", "content": "hello"})];
        let tools = json!([
            {"type": "function", "function": {"name": "read", "description": "Read", "parameters": {"type": "object", "properties": {}}}},
            {"type": "function", "function": {"name": "write", "description": "Write", "parameters": {"type": "object", "properties": {}}}}
        ]);
        let make = |prompt_cache: bool| {
            anthropic_body(&Ask {
                model: "claude-sonnet-4-5",
                effort: None,
                system: "You are helpful.",
                messages: &msgs,
                last: None,
                tools: &tools,
                web_search: false,
                cache_key: None,
                prompt_cache,
            })
        };

        let cached = make(true);
        assert_eq!(count_cache_controls(&cached), 3, "{cached}");
        assert_eq!(cached["system"][0]["cache_control"]["type"], "ephemeral");
        assert_eq!(cached["tools"][1]["cache_control"]["type"], "ephemeral");
        assert_eq!(
            cached["messages"][0]["content"][0]["cache_control"]["type"],
            "ephemeral"
        );

        let uncached = make(false);
        assert_eq!(count_cache_controls(&uncached), 0, "{uncached}");
        assert!(uncached["system"][0].get("cache_control").is_none());
        assert!(uncached["tools"][1].get("cache_control").is_none());
        assert!(
            uncached["messages"][0]["content"][0]
                .get("cache_control")
                .is_none()
        );
    }
}
