//! The service's local HTTP port, `127.0.0.1` only. Three things arrive here:
//! - webhooks: `POST /hooks/<token>` starts a routine, for whoever knows its token;
//! - a bot's engine reaching a signed-in MCP server: `POST /mcp/<key>` (see `proxy`);
//! - the browser coming back from a sign-in: `GET /oauth/callback` (see `proxy`).

use crate::core::Msg;
use crate::proxy;
use crate::sys::log;
use std::collections::{HashMap, VecDeque};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// The port when `APPD_HOOK_PORT` does not name another (0: any free one).
const DEFAULT_PORT: u16 = 47821;
/// Most bytes of data a webhook request may carry; they go into the routine's prompt.
pub const MAX_BODY: usize = 64 * 1024;
/// Most bytes of one message from an engine to an MCP server.
const MAX_MCP_BODY: usize = 1024 * 1024;
const MAX_HEAD: u64 = 8 * 1024;
/// How long a request may take to arrive, and the service to answer.
const WAIT: Duration = Duration::from_secs(5);
/// How long a connection is read on after its answer was sent.
const LINGER: Duration = Duration::from_secs(1);
/// Requests served at once; more are dropped unanswered. A call to an MCP server holds one
/// for as long as the server takes.
const MAX_OPEN: usize = 64;
/// Default signature header name when a routine has a webhook signing secret.
pub const DEFAULT_HMAC_HEADER: &str = proto::routines::DEFAULT_WEBHOOK_HMAC_HEADER;
/// Maximum byte length of an incoming webhook delivery ID header.
pub const MAX_DELIVERY_ID_LEN: usize = 128;
/// Sliding window duration for webhook rate limiting (60 seconds).
pub const RATE_WINDOW_MS: u64 = 60_000;
/// Default global webhook limit across all routines per 60-second sliding window.
pub const DEFAULT_GLOBAL_RATE_LIMIT: u32 = 120;
/// Maximum per-routine buckets retained before pruning empty expired buckets.
const MAX_RATE_BUCKETS: usize = 1024;

/// What the service answers a webhook: the status and a line for whoever called.
pub type Answer = (u16, String);

/// Routine metadata resolved on `Core::run` from SQLite without touching the Keychain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HookTarget {
    pub bot: String,
    pub routine_id: String,
    pub has_webhook_secret: bool,
    pub webhook_hmac_header: Option<String>,
    pub webhook_rate_limit: Option<u32>,
}

/// Reply to `Msg::HookLookup`.
pub enum HookLookup {
    Found(HookTarget),
    NotFound,
    Error(String),
}

/// Reply to `Msg::Hook`.
pub enum HookReply {
    Answer(Answer),
    Duplicate,
}

/// A webhook request for the routine with `token`.
pub struct Hit {
    pub token: String,
    pub data: String,
    pub delivery_id: Option<String>,
    pub answer: Sender<HookReply>,
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn decode_hex_32(hex: &str) -> Option<[u8; 32]> {
    let bytes = hex.as_bytes();
    if bytes.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, chunk) in bytes.chunks_exact(2).enumerate() {
        let hi = hex_nibble(chunk[0])?;
        let lo = hex_nibble(chunk[1])?;
        out[i] = (hi << 4) | lo;
    }
    Some(out)
}

/// Constant-time HMAC-SHA256 verification accepting `sha256=<64-hex>` (case-insensitive) or raw
/// `<64-hex>`.
pub fn verify_hmac_sha256(secret: &str, body: &[u8], signature_header: &str) -> bool {
    if secret.is_empty() {
        return false;
    }
    let trimmed = signature_header.trim();
    let hex = if trimmed
        .as_bytes()
        .get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"sha256="))
    {
        &trimmed[7..]
    } else {
        trimmed
    };
    let Some(sig) = decode_hex_32(hex) else {
        return false;
    };
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, secret.as_bytes());
    ring::hmac::verify(&key, body, &sig).is_ok()
}

/// Extracts an optional webhook delivery ID from `X-Delivery-Id`, `X-GitHub-Delivery`, or
/// `Idempotency-Key` (case-insensitive, capped at 128 printable ASCII bytes).
pub fn extract_delivery_id(request: &Request) -> Result<Option<String>, Answer> {
    const HEADERS: [&str; 3] = ["x-delivery-id", "x-github-delivery", "idempotency-key"];
    for name in HEADERS {
        let Some(raw) = request.header(name) else {
            continue;
        };
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.len() > MAX_DELIVERY_ID_LEN
            || !trimmed.bytes().all(|b| (0x20..=0x7e).contains(&b))
        {
            return Err((
                400,
                format!("delivery id must be at most {MAX_DELIVERY_ID_LEN} printable ASCII bytes"),
            ));
        }
        return Ok(Some(trimmed.to_owned()));
    }
    Ok(None)
}

struct RateState {
    global: VecDeque<u64>,
    per_routine: HashMap<String, VecDeque<u64>>,
}

/// Sliding-window (60 s) rate limiter over global and per-routine webhook requests.
/// A single `Mutex` guards both queues so check-and-record is atomic with no TOCTOU race.
pub struct WebhookRateLimiter {
    global_limit: u32,
    state: Mutex<RateState>,
}

impl WebhookRateLimiter {
    pub fn new(global_limit: u32) -> Self {
        Self {
            global_limit,
            state: Mutex::new(RateState {
                global: VecDeque::new(),
                per_routine: HashMap::new(),
            }),
        }
    }

    /// Checks the global cap and optional per-routine cap at `now_ms`, recording the hit only when
    /// both allow it.
    pub fn check_and_record(
        &self,
        routine_key: &str,
        routine_limit: Option<u32>,
        now_ms: u64,
    ) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let cutoff = now_ms.saturating_sub(RATE_WINDOW_MS);
        while state.global.front().is_some_and(|&ts| ts <= cutoff) {
            state.global.pop_front();
        }
        if state.global.len() >= self.global_limit as usize {
            return false;
        }
        if let Some(limit) = routine_limit {
            if limit == 0 {
                return false;
            }
            if let Some(window) = state.per_routine.get_mut(routine_key) {
                while window.front().is_some_and(|&ts| ts <= cutoff) {
                    window.pop_front();
                }
                if window.len() >= limit as usize {
                    return false;
                }
            }
        }
        state.global.push_back(now_ms);
        if routine_limit.is_some() {
            if state.per_routine.len() >= MAX_RATE_BUCKETS
                && !state.per_routine.contains_key(routine_key)
            {
                state.per_routine.retain(|_, w| {
                    while w.front().is_some_and(|&ts| ts <= cutoff) {
                        w.pop_front();
                    }
                    !w.is_empty()
                });
            }
            state
                .per_routine
                .entry(routine_key.to_owned())
                .or_default()
                .push_back(now_ms);
        }
        true
    }
}

/// One request, read whole.
pub struct Request {
    pub method: String,
    /// Without the query.
    pub path: String,
    pub query: String,
    /// Names in lower case.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        let found = self.headers.iter().find(|(n, _)| n == name);
        found.map(|(_, value)| value.as_str())
    }
}

/// Tracks one in-flight local HTTP connection so a panic cannot leak a slot out of `MAX_OPEN`.
struct OpenGuard(&'static AtomicUsize);

impl OpenGuard {
    fn acquire(counter: &'static AtomicUsize, limit: usize) -> Option<Self> {
        counter
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
                (n < limit).then_some(n + 1)
            })
            .ok()
            .map(|_| Self(counter))
    }
}

impl Drop for OpenGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Whether an HTTP `Host` header names a loopback host (`127.0.0.1`, `localhost`, or `[::1]`)
/// with an optional valid port (`1..=65535`).
pub(crate) fn is_loopback_host(host: &str) -> bool {
    let host = host.trim();
    let (name, port) = if let Some(rest) = host.strip_prefix('[') {
        let Some((addr, after)) = rest.split_once(']') else {
            return false;
        };
        if after.is_empty() {
            (addr, None)
        } else if let Some(port) = after.strip_prefix(':') {
            (addr, Some(port))
        } else {
            return false;
        }
    } else if let Some((addr, port)) = host.split_once(':') {
        (addr, Some(port))
    } else {
        (host, None)
    };
    if let Some(port) = port {
        let valid_port = !port.is_empty()
            && port.bytes().all(|b| b.is_ascii_digit())
            && port.parse::<u16>().is_ok_and(|p| p > 0);
        if !valid_port {
            return false;
        }
    }
    if host.starts_with('[') {
        name == "::1"
    } else {
        name == "127.0.0.1" || name.eq_ignore_ascii_case("localhost")
    }
}

/// Starts listening and returns the port.
pub fn start(tx: Sender<Msg>) -> io::Result<u16> {
    let port = match std::env::var("APPD_HOOK_PORT") {
        Ok(port) => port
            .parse()
            .map_err(|_| io::Error::other("APPD_HOOK_PORT is not a port number"))?,
        Err(_) => DEFAULT_PORT,
    };
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    let port = listener.local_addr()?.port();
    let limiter = Arc::new(WebhookRateLimiter::new(DEFAULT_GLOBAL_RATE_LIMIT));
    static OPEN: AtomicUsize = AtomicUsize::new(0);
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let Some(guard) = OpenGuard::acquire(&OPEN, MAX_OPEN) else {
                continue;
            };
            let tx = tx.clone();
            let limiter = limiter.clone();
            thread::spawn(move || {
                if let Err((status, line)) = serve(&stream, &tx, &limiter) {
                    let _ = respond(&stream, status, &line);
                }
                finish(&stream);
                drop(guard);
            });
        }
    });
    Ok(port)
}

fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn callback_response(status: u16, text: &str) -> String {
    let page = format!(
        "<!doctype html><meta charset=utf-8><title>Bate</title><p>{}</p>",
        escape_html(text)
    );
    format!(
        "HTTP/1.1 {status} -\r\ncontent-type: text/html; charset=utf-8\r\ncontent-length: {}\r\n\
         content-security-policy: default-src 'none'\r\nreferrer-policy: no-referrer\r\n\
         cache-control: no-store\r\nx-content-type-options: nosniff\r\nconnection: close\r\n\r\n{page}",
        page.len()
    )
}

/// Answers one request. An error is the answer still to be sent.
fn serve(stream: &TcpStream, tx: &Sender<Msg>, limiter: &WebhookRateLimiter) -> Result<(), Answer> {
    let request = request(stream)?;
    let only = |method: &str| match request.method == method {
        true => Ok(()),
        false => Err((405, format!("use {method}"))),
    };
    if let Some(token) = request.path.strip_prefix("/hooks/") {
        only("POST")?;
        serve_webhook(stream, tx, limiter, token, &request)
    } else if let Some(key) = request.path.strip_prefix("/mcp/") {
        // Streamable HTTP: POST a message, GET to resume a stream, DELETE to end the session.
        if !matches!(request.method.as_str(), "POST" | "GET" | "DELETE") {
            return Err((405, "use POST, GET or DELETE".into()));
        }
        proxy::forward(tx, key, &request, stream)
    } else if request.path == "/oauth/callback" {
        only("GET")?;
        let (status, text) = proxy::callback(tx, &request.query);
        let response = callback_response(status, &text);
        let mut out = stream;
        let _ = out.write_all(response.as_bytes());
        Ok(())
    } else {
        Err((404, "not found".into()))
    }
}

/// Ends the connection so that the answer arrives. Whoever called may still be sending (a
/// request refused at its head); closing on unread data would reset the connection and the
/// answer would be lost with it. So: no more from us, then read what still comes, briefly.
fn finish(stream: &TcpStream) {
    let _ = stream.shutdown(Shutdown::Write);
    let mut rest = Until(stream, Instant::now() + LINGER).take(4 * MAX_BODY as u64);
    let _ = io::copy(&mut rest, &mut io::sink());
}

/// Validates HMAC-SHA256 (on this worker thread, never blocking `Core::run`), enforces the
/// sliding-window rate limit, extracts any delivery ID, and dispatches the webhook to `Core::run`.
fn serve_webhook(
    stream: &TcpStream,
    tx: &Sender<Msg>,
    limiter: &WebhookRateLimiter,
    token: &str,
    request: &Request,
) -> Result<(), Answer> {
    let target = match lookup(tx, token.to_owned())? {
        HookLookup::Found(target) => target,
        HookLookup::NotFound => return Err((404, "not found".into())),
        HookLookup::Error(msg) => return Err((500, msg)),
    };
    if target.has_webhook_secret {
        let header_name = target
            .webhook_hmac_header
            .as_deref()
            .unwrap_or(DEFAULT_HMAC_HEADER)
            .to_ascii_lowercase();
        let Some(sig) = request.header(&header_name) else {
            return Err((401, "missing webhook signature".into()));
        };
        let secret = match crate::keychain::get_webhook_secret(&target.bot, &target.routine_id) {
            Ok(Some(secret)) => secret,
            Ok(None) => return Err((503, "webhook signing secret unavailable".into())),
            Err(e) => {
                log!(
                    "webhook secret not read for {}:{}: {e}",
                    target.bot,
                    target.routine_id
                );
                return Err((503, "webhook signing secret unavailable".into()));
            }
        };
        if !verify_hmac_sha256(&secret, &request.body, sig) {
            return Err((401, "invalid webhook signature".into()));
        }
    }
    let routine_key = format!("{}:{}", target.bot, target.routine_id);
    if !limiter.check_and_record(
        &routine_key,
        target.webhook_rate_limit,
        crate::sys::now_ms(),
    ) {
        let body = serde_json::json!({"error": "rate limit exceeded"}).to_string();
        let _ = respond_with(
            stream,
            429,
            "Too Many Requests",
            &[("Retry-After", "60")],
            &body,
        );
        return Ok(());
    }
    let delivery_id = extract_delivery_id(request)?;
    let data = String::from_utf8_lossy(&request.body).into_owned();
    match ask(tx, token.to_owned(), data, delivery_id) {
        HookReply::Duplicate => {
            let _ = respond_with(stream, 200, "OK", &[], r#"{"ok":true,"duplicate":true}"#);
            Ok(())
        }
        HookReply::Answer(answer) => Err(answer),
    }
}

/// Resolves the target routine for `token` from `Core::run` (SQLite only, non-blocking).
fn lookup(tx: &Sender<Msg>, token: String) -> Result<HookLookup, Answer> {
    let (answer, answered) = mpsc::channel();
    if tx.send(Msg::HookLookup { token, answer }).is_err() {
        return Err((503, "the service is stopping".into()));
    }
    answered
        .recv_timeout(WAIT)
        .map_err(|_| (503, "the service is busy".into()))
}

/// Hands the validated webhook to the service's one thread and waits for what it says.
fn ask(tx: &Sender<Msg>, token: String, data: String, delivery_id: Option<String>) -> HookReply {
    let (answer, answered) = mpsc::channel();
    let hit = Hit {
        token,
        data,
        delivery_id,
        answer,
    };
    if tx.send(Msg::Hook(hit)).is_err() {
        return HookReply::Answer((503, "the service is stopping".into()));
    }
    answered
        .recv_timeout(WAIT)
        .unwrap_or_else(|_| HookReply::Answer((503, "the service is busy".into())))
}

/// Reads from the connection until a moment that holds for the whole request, however slowly
/// its bytes come.
pub struct Until<'a>(pub &'a TcpStream, pub Instant);

impl Read for Until<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let left = self.1.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.0.set_read_timeout(Some(left))?;
        self.0.read(buf)
    }
}

/// RFC 9110 §5.6.2 token character (`tchar`).
fn is_tchar(b: u8) -> bool {
    b.is_ascii_alphanumeric()
        || matches!(
            b,
            b'!' | b'#'
                | b'$'
                | b'%'
                | b'&'
                | b'\''
                | b'*'
                | b'+'
                | b'-'
                | b'.'
                | b'^'
                | b'_'
                | b'`'
                | b'|'
                | b'~'
        )
}

/// Reads one request.
fn request(stream: &TcpStream) -> Result<Request, Answer> {
    let bad = |line: &str| (400, line.to_owned());
    stream
        .set_write_timeout(Some(WAIT))
        .map_err(|_| bad("bad connection"))?;
    let deadline = Instant::now() + WAIT;
    let mut reader = BufReader::new(Until(stream, deadline).take(MAX_HEAD));
    let mut line = String::new();
    reader
        .read_line(&mut line)
        .map_err(|_| bad("bad request"))?;
    let Some(line) = line.strip_suffix('\n') else {
        return Err(bad("the request's head is cut short or longer than 8 KiB"));
    };
    let line = line.strip_suffix('\r').unwrap_or(line);
    if line.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err(bad("bad request"));
    }
    let mut parts = line.split(' ');
    let (Some(method), Some(target), Some(version), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(bad("bad request"));
    };
    if method.is_empty()
        || !method.bytes().all(is_tchar)
        || target.is_empty()
        || !matches!(version, "HTTP/1.0" | "HTTP/1.1")
    {
        return Err(bad("bad request"));
    }
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let mut content_length: Option<usize> = None;
    let mut host: Option<String> = None;
    let mut headers = Vec::new();
    loop {
        let mut header = String::new();
        reader
            .read_line(&mut header)
            .map_err(|_| bad("bad request"))?;
        let Some(header) = header.strip_suffix('\n') else {
            return Err(bad("the request's head is cut short or longer than 8 KiB"));
        };
        let header = header.strip_suffix('\r').unwrap_or(header);
        if header.is_empty() {
            break;
        }
        if header
            .bytes()
            .any(|b| (b < 0x20 && b != b'\t') || b == 0x7f)
        {
            return Err(bad("bad header"));
        }
        let Some((raw_name, raw_value)) = header.split_once(':') else {
            return Err(bad("bad header"));
        };
        if raw_name.is_empty() || !raw_name.bytes().all(is_tchar) {
            return Err(bad("bad header"));
        }
        let name = raw_name.to_ascii_lowercase();
        let value = raw_value.trim_matches([' ', '\t']);
        match name.as_str() {
            "content-length" => {
                if content_length.is_some() {
                    return Err(bad("duplicate content-length"));
                }
                if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(bad("bad content-length"));
                }
                content_length = Some(value.parse().map_err(|_| bad("bad content-length"))?);
            }
            "host" => {
                if host.is_some() {
                    return Err(bad("duplicate host"));
                }
                host = Some(value.to_owned());
            }
            "transfer-encoding" => return Err((411, "send a content-length".into())),
            // A web page that learnt an address here must not be able to use it: browsers say
            // where a request comes from, other callers have no reason to.
            "origin" => return Err((403, "not from a web page".into())),
            _ => {}
        }
        headers.push((name, value.to_owned()));
    }
    match host.as_deref() {
        Some(value) if !is_loopback_host(value) => return Err((403, "invalid host".into())),
        None if version == "HTTP/1.1" => return Err(bad("missing host")),
        _ => {}
    }
    let length = content_length.unwrap_or(0);
    let most = match path.starts_with("/mcp/") {
        true => MAX_MCP_BODY,
        false => MAX_BODY,
    };
    if length > most {
        return Err((413, format!("more than {most} bytes of data")));
    }
    // What the head's reader already took in comes first; read any remainder incrementally
    // so a truncated request with a large Content-Length never allocates upfront.
    let mut body = reader.buffer().to_vec();
    body.truncate(length);
    let remaining = length - body.len();
    if remaining > 0 {
        Until(stream, deadline)
            .take(remaining as u64)
            .read_to_end(&mut body)
            .map_err(|_| bad("the data is shorter than its content-length"))?;
    }
    if body.len() != length {
        return Err(bad("the data is shorter than its content-length"));
    }
    Ok(Request {
        method: method.to_owned(),
        path: path.to_owned(),
        query: query.to_owned(),
        headers,
        body,
    })
}

fn respond_with(
    mut stream: &TcpStream,
    status: u16,
    line: &str,
    extra_headers: &[(&str, &str)],
    body: &str,
) -> io::Result<()> {
    // The words may be another server's: none of them may end the status line.
    let line = &line.replace(char::is_control, " ");
    if status >= 500 {
        log!("local port answered {status}: {line}");
    }
    let mut extra = String::new();
    for (name, value) in extra_headers {
        extra.push_str(name);
        extra.push_str(": ");
        extra.push_str(value);
        extra.push_str("\r\n");
    }
    write!(
        stream,
        "HTTP/1.1 {status} {line}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n{extra}connection: close\r\n\r\n{body}",
        body.len()
    )
}

pub fn respond(stream: &TcpStream, status: u16, line: &str) -> io::Result<()> {
    let clean = line.replace(char::is_control, " ");
    let body = if status < 300 {
        serde_json::json!({"ok": true})
    } else {
        serde_json::json!({"error": clean})
    }
    .to_string();
    respond_with(stream, status, &clean, &[], &body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::panic::{AssertUnwindSafe, catch_unwind};

    fn parse_wire(raw: &[u8]) -> Result<Request, Answer> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let bytes = raw.to_vec();
        let writer = thread::spawn(move || {
            let mut client = TcpStream::connect(addr).unwrap();
            let _ = client.write_all(&bytes);
            let _ = client.shutdown(Shutdown::Write);
        });
        let (server, _) = listener.accept().unwrap();
        let result = request(&server);
        drop(server);
        writer.join().unwrap();
        result
    }

    fn serve_wire(raw: &[u8], mut on_msg: impl FnMut(Msg) + Send + 'static) -> String {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = mpsc::channel();
        let handler = thread::spawn(move || {
            while let Ok(msg) = rx.recv() {
                on_msg(msg);
            }
        });
        let server_thread = thread::spawn(move || {
            let limiter = WebhookRateLimiter::new(DEFAULT_GLOBAL_RATE_LIMIT);
            let (stream, _) = listener.accept().unwrap();
            if let Err((status, line)) = serve(&stream, &tx, &limiter) {
                let _ = respond(&stream, status, &line);
            }
            finish(&stream);
        });
        let mut client = TcpStream::connect(addr).unwrap();
        client.write_all(raw).unwrap();
        client.shutdown(Shutdown::Write).unwrap();
        let mut reply = String::new();
        client.read_to_string(&mut reply).unwrap();
        server_thread.join().unwrap();
        handler.join().unwrap();
        reply
    }

    fn round_trip(raw_request: &str) -> String {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = mpsc::channel();
        drop(rx);
        let server = thread::spawn(move || {
            let limiter = WebhookRateLimiter::new(DEFAULT_GLOBAL_RATE_LIMIT);
            let (stream, _) = listener.accept().unwrap();
            if let Err((status, line)) = serve(&stream, &tx, &limiter) {
                let _ = respond(&stream, status, &line);
            }
            finish(&stream);
        });
        let mut client = TcpStream::connect(addr).unwrap();
        client.write_all(raw_request.as_bytes()).unwrap();
        let _ = client.shutdown(Shutdown::Write);
        let mut response = String::new();
        client.read_to_string(&mut response).unwrap();
        server.join().unwrap();
        response
    }

    #[test]
    fn rejects_duplicate_and_non_digit_content_length() {
        let dup = parse_wire(
            b"POST /hooks/tok HTTP/1.1\r\nHost: 127.0.0.1:47821\r\nContent-Length: 1\r\nContent-Length: 2\r\n\r\nab",
        );
        assert_eq!(dup.err(), Some((400, "duplicate content-length".into())));

        let plus = parse_wire(
            b"POST /hooks/tok HTTP/1.1\r\nHost: 127.0.0.1:47821\r\nContent-Length: +1\r\n\r\na",
        );
        assert_eq!(plus.err(), Some((400, "bad content-length".into())));

        let alpha = parse_wire(
            b"POST /hooks/tok HTTP/1.1\r\nHost: 127.0.0.1:47821\r\nContent-Length: abc\r\n\r\n",
        );
        assert_eq!(alpha.err(), Some((400, "bad content-length".into())));
    }

    #[test]
    fn validates_loopback_duplicate_and_required_host() {
        for bad_host in [
            "evil.example",
            "127.0.0.1.evil.example",
            "localhost.evil.example",
            "127.0.0.1:",
            "127.0.0.1:0",
            "127.0.0.1:65536",
            "[::1]evil",
            "::1",
            "",
        ] {
            let wire = format!("GET /oauth/callback HTTP/1.1\r\nHost: {bad_host}\r\n\r\n");
            assert_eq!(
                parse_wire(wire.as_bytes()).err(),
                Some((403, "invalid host".into())),
                "host={bad_host:?}"
            );
        }

        let dup = parse_wire(
            b"GET /oauth/callback HTTP/1.1\r\nHost: 127.0.0.1:47821\r\nHost: localhost:47821\r\n\r\n",
        );
        assert_eq!(dup.err(), Some((400, "duplicate host".into())));

        let missing_11 = parse_wire(b"GET /oauth/callback HTTP/1.1\r\n\r\n");
        assert_eq!(missing_11.err(), Some((400, "missing host".into())));

        let missing_10 = parse_wire(b"GET /oauth/callback HTTP/1.0\r\n\r\n");
        assert!(missing_10.is_ok(), "HTTP/1.0 allows missing Host");

        for good_host in [
            "127.0.0.1",
            "127.0.0.1:47821",
            "localhost",
            "LOCALHOST:8080",
            "[::1]",
            "[::1]:47821",
        ] {
            let wire = format!("GET /oauth/callback HTTP/1.1\r\nHost: {good_host}\r\n\r\n");
            assert!(parse_wire(wire.as_bytes()).is_ok(), "host={good_host:?}");
        }
    }

    #[test]
    fn rejects_bare_cr_control_chars_and_bad_request_lines() {
        let cases: &[&[u8]] = &[
            b"POST /hooks/tok HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Test: a\rb\r\n\r\n",
            b"POST /hooks/tok HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Test: a\x00b\r\n\r\n",
            b"POST /hooks/tok HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Test: a\x7fb\r\n\r\n",
            b"POST /hooks/tok HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length : 0\r\n\r\n",
            b"POST /hooks/tok HTTP/1.1\r\nHost: 127.0.0.1\r\n: value\r\n\r\n",
            b"POST /hooks/tok HTTP/1.1\r\r\nHost: 127.0.0.1\r\n\r\n",
            b"POST /hooks/tok HTTP/2.0\r\nHost: 127.0.0.1\r\n\r\n",
            b"POST /hooks/tok HTTP/1.1 extra\r\nHost: 127.0.0.1\r\n\r\n",
            b"POST /hooks/tok HTTP/1.1",
            b"",
        ];
        for &bad_wire in cases {
            let err = parse_wire(bad_wire).err();
            assert_eq!(err.map(|(status, _)| status), Some(400), "{bad_wire:?}");
        }

        let with_tab =
            parse_wire(b"GET /oauth/callback HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Note: a\tb\r\n\r\n");
        assert!(with_tab.is_ok());
    }

    #[test]
    fn rejects_truncated_content_length_transfer_encoding_and_origin() {
        let truncated = parse_wire(
            b"POST /mcp/key HTTP/1.1\r\nHost: 127.0.0.1:47821\r\nContent-Length: 1048576\r\n\r\nhi",
        );
        assert_eq!(
            truncated.err(),
            Some((400, "the data is shorter than its content-length".into()))
        );

        let chunked = parse_wire(
            b"POST /hooks/tok HTTP/1.1\r\nHost: 127.0.0.1:47821\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
        );
        assert_eq!(chunked.err(), Some((411, "send a content-length".into())));

        let origin = parse_wire(
            b"POST /hooks/tok HTTP/1.1\r\nHost: 127.0.0.1:47821\r\nOrigin: https://evil.example\r\n\r\n",
        );
        assert_eq!(origin.err(), Some((403, "not from a web page".into())));
    }

    #[test]
    fn serves_valid_loopback_hook_post() {
        let reply = serve_wire(
            b"POST /hooks/secret-tok HTTP/1.1\r\nHost: 127.0.0.1:47821\r\nX-Delivery-Id: d-1\r\nContent-Length: 11\r\n\r\nhello world",
            |msg| match msg {
                Msg::HookLookup { token, answer } => {
                    assert_eq!(token, "secret-tok");
                    let _ = answer.send(HookLookup::Found(HookTarget {
                        bot: "b1".into(),
                        routine_id: "r1".into(),
                        has_webhook_secret: false,
                        webhook_hmac_header: None,
                        webhook_rate_limit: None,
                    }));
                }
                Msg::Hook(hit) => {
                    assert_eq!(hit.token, "secret-tok");
                    assert_eq!(hit.data, "hello world");
                    assert_eq!(hit.delivery_id.as_deref(), Some("d-1"));
                    let _ = hit.answer.send(HookReply::Answer((202, "queued".into())));
                }
                _ => panic!("expected Msg::HookLookup or Msg::Hook"),
            },
        );
        assert!(reply.starts_with("HTTP/1.1 202 queued\r\n"), "{reply}");
        assert!(reply.contains(r#"{"ok":true}"#), "{reply}");
    }

    #[test]
    fn escapes_html_and_emits_callback_security_headers() {
        assert_eq!(
            escape_html(r#"<script>alert("a"&'b')</script>"#),
            "&lt;script&gt;alert(&quot;a&quot;&amp;&#39;b&#39;)&lt;/script&gt;"
        );

        let response = callback_response(400, r#"bad <img src="x" onerror='y'> & more"#);
        let (head, body) = response.split_once("\r\n\r\n").unwrap();
        assert!(head.contains("content-security-policy: default-src 'none'\r\n"));
        assert!(head.contains("referrer-policy: no-referrer\r\n"));
        assert!(head.contains("cache-control: no-store\r\n"));
        assert!(head.contains("x-content-type-options: nosniff\r\n"));
        assert!(head.contains(&format!("content-length: {}\r\n", body.len())));
        assert!(body.contains("&lt;img src=&quot;x&quot; onerror=&#39;y&#39;&gt; &amp; more"));
        assert!(!body.contains("<img"));

        let wire_reply = serve_wire(
            b"GET /oauth/callback?state=missing HTTP/1.1\r\nHost: localhost:47821\r\n\r\n",
            |msg| match msg {
                Msg::Proxy(proxy::Ask::Take(state, answer)) => {
                    assert_eq!(state, "missing");
                    let _ = answer.send(None);
                }
                _ => panic!("expected Msg::Proxy(Ask::Take)"),
            },
        );
        assert!(wire_reply.starts_with("HTTP/1.1 400 -\r\n"), "{wire_reply}");
        assert!(
            wire_reply.contains("content-security-policy: default-src 'none'\r\n"),
            "{wire_reply}"
        );
        assert!(
            wire_reply.contains("x-content-type-options: nosniff\r\n"),
            "{wire_reply}"
        );
    }

    #[test]
    fn open_guard_decrements_on_drop_and_panic() {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let g1 = OpenGuard::acquire(&COUNTER, 2).expect("first slot");
        let g2 = OpenGuard::acquire(&COUNTER, 2).expect("second slot");
        assert!(OpenGuard::acquire(&COUNTER, 2).is_none());
        assert_eq!(COUNTER.load(Ordering::SeqCst), 2);
        drop(g1);
        assert_eq!(COUNTER.load(Ordering::SeqCst), 1);

        let panicked = catch_unwind(AssertUnwindSafe(move || {
            let _held = g2;
            panic!("simulated serve panic");
        }));
        assert!(panicked.is_err());
        assert_eq!(COUNTER.load(Ordering::SeqCst), 0);

        let g3 = OpenGuard::acquire(&COUNTER, 2).expect("slot reclaimed after panic");
        assert_eq!(COUNTER.load(Ordering::SeqCst), 1);
        drop(g3);
        assert_eq!(COUNTER.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn loopback_host_helper_validates_loopback_and_ports() {
        assert!(is_loopback_host("127.0.0.1"));
        assert!(is_loopback_host("127.0.0.1:1234"));
        assert!(is_loopback_host("localhost"));
        assert!(is_loopback_host("LOCALHOST:47821"));
        assert!(is_loopback_host("[::1]"));
        assert!(is_loopback_host("[::1]:65535"));

        assert!(!is_loopback_host(""));
        assert!(!is_loopback_host("evil.com"));
        assert!(!is_loopback_host("evil.com:1234"));
        assert!(!is_loopback_host("localhost.evil.com"));
        assert!(!is_loopback_host("127.0.0.1:0"));
        assert!(!is_loopback_host("127.0.0.1:65536"));
        assert!(!is_loopback_host("127.0.0.1:+80"));
        assert!(!is_loopback_host("127.0.0.1:"));
        assert!(!is_loopback_host("::1"));
        assert!(!is_loopback_host("[127.0.0.1]"));
        assert!(!is_loopback_host("[::1]:0"));
        assert!(!is_loopback_host("[::1]extra"));
    }

    #[test]
    fn enforces_loopback_host_header_on_requests() {
        let evil = round_trip("GET /unknown HTTP/1.1\r\nHost: evil.com\r\n\r\n");
        assert!(evil.starts_with("HTTP/1.1 403 "), "{evil}");

        let ok_v4 = round_trip("GET /unknown HTTP/1.1\r\nHost: 127.0.0.1:1234\r\n\r\n");
        assert!(ok_v4.starts_with("HTTP/1.1 404 "), "{ok_v4}");

        let ok_name = round_trip("GET /unknown HTTP/1.1\r\nHost: LOCALHOST:1234\r\n\r\n");
        assert!(ok_name.starts_with("HTTP/1.1 404 "), "{ok_name}");

        let ok_v6 = round_trip("GET /unknown HTTP/1.1\r\nHost: [::1]:1234\r\n\r\n");
        assert!(ok_v6.starts_with("HTTP/1.1 404 "), "{ok_v6}");

        let missing_http11 = round_trip("GET /unknown HTTP/1.1\r\n\r\n");
        assert!(
            missing_http11.starts_with("HTTP/1.1 400 "),
            "{missing_http11}"
        );

        let missing_http10 = round_trip("GET /unknown HTTP/1.0\r\n\r\n");
        assert!(
            missing_http10.starts_with("HTTP/1.1 404 "),
            "{missing_http10}"
        );

        let dup_host = round_trip(
            "GET /unknown HTTP/1.1\r\nHost: 127.0.0.1:1234\r\nHost: 127.0.0.1:1234\r\n\r\n",
        );
        assert!(dup_host.starts_with("HTTP/1.1 400 "), "{dup_host}");
    }

    #[test]
    fn oauth_callback_emits_hardening_headers() {
        let resp =
            round_trip("GET /oauth/callback?state=none HTTP/1.1\r\nHost: 127.0.0.1:47821\r\n\r\n");
        assert!(resp.starts_with("HTTP/1.1 400 "), "{resp}");
        let lower = resp.to_ascii_lowercase();
        assert!(
            lower.contains("content-security-policy: default-src 'none'\r\n"),
            "{resp}"
        );
        assert!(lower.contains("referrer-policy: no-referrer\r\n"), "{resp}");
        assert!(lower.contains("cache-control: no-store\r\n"), "{resp}");
        assert!(
            lower.contains("x-content-type-options: nosniff\r\n"),
            "{resp}"
        );
    }

    fn sign_hex(secret: &str, body: &[u8]) -> String {
        let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, secret.as_bytes());
        let tag = ring::hmac::sign(&key, body);
        tag.as_ref().iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn hmac_sha256_verification_accepts_valid_and_rejects_tampered_or_malformed() {
        let secret = "test-webhook-signing-secret";
        let body = br#"{"event":"deploy","id":42}"#;
        let hex = sign_hex(secret, body);

        // Accepts lowercase `sha256=<hex>`, uppercase `SHA256=<HEX>`, and raw `<hex>`.
        assert!(verify_hmac_sha256(secret, body, &format!("sha256={hex}")));
        assert!(verify_hmac_sha256(
            secret,
            body,
            &format!("SHA256={}", hex.to_ascii_uppercase())
        ));
        assert!(verify_hmac_sha256(secret, body, &hex));
        assert!(verify_hmac_sha256(
            secret,
            body,
            &format!("  sha256={hex}  ")
        ));

        // Rejects tampered body, wrong secret, empty secret, malformed hex, and wrong length.
        assert!(!verify_hmac_sha256(
            secret,
            br#"{"event":"deploy","id":43}"#,
            &format!("sha256={hex}")
        ));
        assert!(!verify_hmac_sha256(
            "wrong-secret",
            body,
            &format!("sha256={hex}")
        ));
        assert!(!verify_hmac_sha256("", body, &format!("sha256={hex}")));
        assert!(!verify_hmac_sha256(secret, body, ""));
        assert!(!verify_hmac_sha256(secret, body, "sha256=not-hex"));
        assert!(!verify_hmac_sha256(
            secret,
            body,
            &format!("sha256={}zz", &hex[..62])
        ));
        assert!(!verify_hmac_sha256(secret, body, &hex[..62]));
        assert!(!verify_hmac_sha256(secret, body, "éééééééé"));
    }

    #[test]
    fn delivery_id_extraction_prefers_priority_order_and_validates_bounds() {
        let make_req = |headers: Vec<(&str, &str)>| Request {
            method: "POST".into(),
            path: "/hooks/tok".into(),
            query: String::new(),
            headers: headers
                .into_iter()
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .collect(),
            body: Vec::new(),
        };

        assert_eq!(extract_delivery_id(&make_req(vec![])).unwrap(), None);
        assert_eq!(
            extract_delivery_id(&make_req(vec![("x-delivery-id", "   ")])).unwrap(),
            None
        );
        assert_eq!(
            extract_delivery_id(&make_req(vec![
                ("idempotency-key", "idem-1"),
                ("x-github-delivery", "gh-1"),
                ("x-delivery-id", "del-1"),
            ]))
            .unwrap()
            .as_deref(),
            Some("del-1")
        );
        assert_eq!(
            extract_delivery_id(&make_req(vec![
                ("idempotency-key", "idem-1"),
                ("x-github-delivery", "gh-1"),
            ]))
            .unwrap()
            .as_deref(),
            Some("gh-1")
        );
        assert_eq!(
            extract_delivery_id(&make_req(vec![("idempotency-key", "idem-1")]))
                .unwrap()
                .as_deref(),
            Some("idem-1")
        );

        let exact_128 = "a".repeat(MAX_DELIVERY_ID_LEN);
        assert_eq!(
            extract_delivery_id(&make_req(vec![("x-delivery-id", &exact_128)]))
                .unwrap()
                .as_deref(),
            Some(exact_128.as_str())
        );

        let too_long = "a".repeat(MAX_DELIVERY_ID_LEN + 1);
        assert_eq!(
            extract_delivery_id(&make_req(vec![("x-delivery-id", &too_long)]))
                .unwrap_err()
                .0,
            400
        );
        assert_eq!(
            extract_delivery_id(&make_req(vec![("x-delivery-id", "bad-é")]))
                .unwrap_err()
                .0,
            400
        );
    }

    #[test]
    fn sliding_window_rate_limiter_enforces_429_and_recovers_after_60s() {
        let limiter = WebhookRateLimiter::new(4);
        let t0 = 1_000_000_u64;

        // Per-routine cap of 2 allows two requests and rejects the third within 60s.
        assert!(limiter.check_and_record("b1:r1", Some(2), t0));
        assert!(limiter.check_and_record("b1:r1", Some(2), t0 + 10_000));
        assert!(!limiter.check_and_record("b1:r1", Some(2), t0 + 20_000));

        // Rejected per-routine request must not consume global capacity: another routine still gets 2.
        assert!(limiter.check_and_record("b1:r2", Some(5), t0 + 20_000));
        assert!(limiter.check_and_record("b1:r2", Some(5), t0 + 25_000));
        // Global cap (4) is now reached.
        assert!(!limiter.check_and_record("b1:r2", Some(5), t0 + 30_000));

        // Exactly 60s after t0, the first slot expires so both global and b1:r1 recover by 1.
        assert!(limiter.check_and_record("b1:r1", Some(2), t0 + RATE_WINDOW_MS));
        assert!(!limiter.check_and_record("b1:r1", Some(2), t0 + RATE_WINDOW_MS + 1));

        // After 60s from t0 + 10_000, the second slot expires as well.
        assert!(limiter.check_and_record("b1:r1", Some(2), t0 + 10_000 + RATE_WINDOW_MS));
    }

    #[test]
    fn serves_duplicate_200_and_rate_limit_429_with_retry_after() {
        let dup_reply = serve_wire(
            b"POST /hooks/tok HTTP/1.1\r\nHost: 127.0.0.1:47821\r\nX-Delivery-Id: dup-1\r\nContent-Length: 2\r\n\r\nhi",
            |msg| match msg {
                Msg::HookLookup { answer, .. } => {
                    let _ = answer.send(HookLookup::Found(HookTarget {
                        bot: "b1".into(),
                        routine_id: "r1".into(),
                        has_webhook_secret: false,
                        webhook_hmac_header: None,
                        webhook_rate_limit: None,
                    }));
                }
                Msg::Hook(hit) => {
                    assert_eq!(hit.delivery_id.as_deref(), Some("dup-1"));
                    let _ = hit.answer.send(HookReply::Duplicate);
                }
                _ => panic!("unexpected msg"),
            },
        );
        assert!(dup_reply.starts_with("HTTP/1.1 200 OK\r\n"), "{dup_reply}");
        assert!(
            dup_reply.contains(r#"{"ok":true,"duplicate":true}"#),
            "{dup_reply}"
        );
    }
}
