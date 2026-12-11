//! The service's local HTTP port, `127.0.0.1` only. Three things arrive here:
//! - webhooks: `POST /hooks/<token>` starts a routine, for whoever knows its token;
//! - a bot's engine reaching a signed-in MCP server: `POST /mcp/<key>` (see `proxy`);
//! - the browser coming back from a sign-in: `GET /oauth/callback` (see `proxy`).

use crate::core::Msg;
use crate::proxy;
use crate::sys::log;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Sender};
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

/// What the service answers a webhook: the status and a line for whoever called.
pub type Answer = (u16, String);

/// A webhook request for the routine with `token`.
pub struct Hit {
    pub token: String,
    pub data: String,
    pub answer: Sender<Answer>,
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
    static OPEN: AtomicUsize = AtomicUsize::new(0);
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let Some(guard) = OpenGuard::acquire(&OPEN, MAX_OPEN) else {
                continue;
            };
            let tx = tx.clone();
            thread::spawn(move || {
                if let Err((status, line)) = serve(&stream, &tx) {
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
fn serve(stream: &TcpStream, tx: &Sender<Msg>) -> Result<(), Answer> {
    let request = request(stream)?;
    let only = |method: &str| match request.method == method {
        true => Ok(()),
        false => Err((405, format!("use {method}"))),
    };
    if let Some(token) = request.path.strip_prefix("/hooks/") {
        only("POST")?;
        let data = String::from_utf8_lossy(&request.body).into_owned();
        Err(ask(tx, token.to_owned(), data))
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

/// Hands the request to the service's one thread and waits for what it says.
fn ask(tx: &Sender<Msg>, token: String, data: String) -> Answer {
    let (answer, answered) = mpsc::channel();
    let hit = Hit {
        token,
        data,
        answer,
    };
    if tx.send(Msg::Hook(hit)).is_err() {
        return (503, "the service is stopping".into());
    }
    answered
        .recv_timeout(WAIT)
        .unwrap_or((503, "the service is busy".into()))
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

pub fn respond(mut stream: &TcpStream, status: u16, line: &str) -> io::Result<()> {
    // The words may be another server's: none of them may end the status line.
    let line = &line.replace(char::is_control, " ");
    let body = if status < 300 {
        serde_json::json!({"ok": true})
    } else {
        serde_json::json!({"error": line})
    }
    .to_string();
    if status >= 500 {
        log!("local port answered {status}: {line}");
    }
    write!(
        stream,
        "HTTP/1.1 {status} {line}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    )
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

    fn serve_wire(raw: &[u8], on_msg: impl FnOnce(Msg) + Send + 'static) -> String {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = mpsc::channel();
        let handler = thread::spawn(move || {
            if let Ok(msg) = rx.recv() {
                on_msg(msg);
            }
        });
        let server_thread = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            if let Err((status, line)) = serve(&stream, &tx) {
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
            let (stream, _) = listener.accept().unwrap();
            if let Err((status, line)) = serve(&stream, &tx) {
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
            b"POST /hooks/secret-tok HTTP/1.1\r\nHost: 127.0.0.1:47821\r\nContent-Length: 11\r\n\r\nhello world",
            |msg| match msg {
                Msg::Hook(hit) => {
                    assert_eq!(hit.token, "secret-tok");
                    assert_eq!(hit.data, "hello world");
                    let _ = hit.answer.send((202, "queued".into()));
                }
                _ => panic!("expected Msg::Hook"),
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
}
