//! MCP servers, as the bot's engine reaches them: through the service's local port. The
//! engine is given `http://127.0.0.1:<port>/mcp/<key>` in place of the server's address.
//! - A signed-in server: the service adds the token, so none is ever in the engine or in the
//!   bot's folder. The browser's way back from a sign-in ends here too.
//! - A project's connector: the program listens on a unix socket in a folder only the service
//!   (and the program) can reach, and this is the one way to it.
//! - A plugin attached to a bot: the service runs its worker, held to the plugin's hosts.

use crate::core::Msg;
use crate::hooks::{Answer, Request};
use crate::oauth::{self, Pending, Tokens};
use crate::sys::now_ms;
use crate::{plugins, project_server};
use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How long the service's one thread may take to look something up.
const WAIT: Duration = Duration::from_secs(5);
/// How long an MCP server may take over one call (the engine gives up sooner or later too).
const CALL: Duration = Duration::from_secs(600);
/// Most bytes of one answer passed back to the engine.
const MAX_ANSWER: u64 = 64 * 1024 * 1024;
/// An access token this close to its end is renewed before it is used.
const EARLY_MS: u64 = 30_000;
/// The request headers an MCP server gets from the engine; anything else stays here.
const PASSED: [&str; 5] = [
    "content-type",
    "accept",
    "mcp-protocol-version",
    "mcp-session-id",
    "last-event-id",
];

/// The server behind a key: where it is, and the sign-in, if there is one.
pub struct Upstream {
    pub bot: String,
    pub name: String,
    pub url: String,
    /// A project's connector: the socket its program listens on, in place of `url`.
    pub socket: Option<PathBuf>,
    /// An attached plugin: the service's own worker answers, in place of `url`.
    pub plugin: Option<Box<plugins::Attached>>,
    /// The connector's own headers.
    pub headers: Vec<(String, String)>,
    pub tokens: Option<Tokens>,
}

/// What the service's thread is asked from here.
pub enum Ask {
    /// The server behind `key`.
    Upstream(String, Sender<Option<Upstream>>),
    /// The sign-in that was given `state`; it is taken, and cannot come back twice.
    Take(String, Sender<Option<Pending>>),
    /// New tokens for the connector `name` of `bot`, made for the server at `resource`.
    /// `None`: the sign-in is no longer good. `after`: the access token they were renewed
    /// from; they take that one's place and no other's.
    Tokens {
        bot: String,
        name: String,
        resource: String,
        after: Option<String>,
        tokens: Option<Box<Tokens>>,
    },
}

fn ask<T>(tx: &Sender<Msg>, make: impl FnOnce(Sender<Option<T>>) -> Ask) -> Option<T> {
    let (answer, answered) = mpsc::channel();
    tx.send(Msg::Proxy(make(answer))).ok()?;
    answered.recv_timeout(WAIT).ok().flatten()
}

fn keep(tx: &Sender<Msg>, up: &Upstream, old: &Tokens, tokens: Option<Tokens>) {
    let _ = tx.send(Msg::Proxy(Ask::Tokens {
        bot: up.bot.clone(),
        name: up.name.clone(),
        resource: up.url.clone(),
        after: Some(old.access.clone()),
        tokens: tokens.map(Box::new),
    }));
}

/// Held while a connector's sign-in is renewed: a refresh token may be good for one use.
fn renewal(bot: &str, name: &str) -> Arc<Mutex<()>> {
    static ALL: Mutex<BTreeMap<String, Arc<Mutex<()>>>> = Mutex::new(BTreeMap::new());
    let mut all = ALL.lock().unwrap_or_else(|e| e.into_inner());
    all.entry(format!("{bot}/{name}")).or_default().clone()
}

/// The browser came back from a sign-in: trades its code for tokens. Gives the status and
/// the words for the page.
pub fn callback(tx: &Sender<Msg>, query: &str) -> (u16, String) {
    let mut issuers = query.split('&').filter_map(|pair| {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        (key == "iss" || (key.contains('%') && oauth::decode(key) == "iss")).then_some(value)
    });
    let iss = issuers.next();
    if issuers.next().is_some() {
        return (
            400,
            "The sign-in server returned more than one `iss` parameter.".into(),
        );
    }
    let field = |name: &str| {
        query
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .find(|(key, _)| *key == name)
            .map(|(_, value)| oauth::decode(value))
    };
    let state = field("state").unwrap_or_default();
    let Some(pending) = ask(tx, |answer| Ask::Take(state, answer)) else {
        return (
            400,
            "This sign-in is not one Bate started, or it was used already. Start again from Bate."
                .into(),
        );
    };
    let Some(code) = field("code") else {
        let why = field("error_description").or(field("error"));
        return (
            400,
            format!(
                "The server did not sign you in: {}.",
                why.unwrap_or("no reason given".into())
            ),
        );
    };
    let iss = iss.map(oauth::decode);
    if let Err(e) = oauth::verify_callback_iss(&pending, iss.as_deref()) {
        return (400, format!("Signing in failed: {e}"));
    }
    match oauth::finish(&pending, &code, iss.as_deref()) {
        Ok(tokens) => {
            let _ = tx.send(Msg::Proxy(Ask::Tokens {
                bot: pending.bot.clone(),
                name: pending.name.clone(),
                resource: tokens.resource.clone(),
                after: None,
                tokens: Some(Box::new(tokens)),
            }));
            (
                200,
                "Signed in. You can close this tab and go back to Bate.".into(),
            )
        }
        Err(e) => (502, format!("Signing in failed: {e}")),
    }
}

/// Sends the engine's message on to the server behind `key`, with the token, and the answer
/// back as it comes.
pub fn forward(
    tx: &Sender<Msg>,
    key: &str,
    request: &Request,
    stream: &TcpStream,
) -> Result<(), Answer> {
    let Some(mut up) = ask(tx, |answer| Ask::Upstream(key.to_owned(), answer)) else {
        return Err((404, "not found".into()));
    };
    if let Some(socket) = &up.socket {
        return forward_unix(socket, request, stream);
    }
    if let Some(plugin) = &up.plugin {
        return answer_plugin(plugin, request, stream);
    }
    let signed_out = || (401, "sign in to this connector in Bate first".to_owned());
    let mut tokens = up.tokens.take().ok_or_else(signed_out)?;
    let renewed = |up: &Upstream, old: &Tokens| -> Result<Tokens, Answer> {
        let one = renewal(&up.bot, &up.name);
        let _one = one.lock().unwrap_or_else(|e| e.into_inner());
        // Another request may have renewed it while this one waited.
        let now = ask(tx, |answer| Ask::Upstream(key.to_owned(), answer));
        let now = now.and_then(|up| up.tokens).ok_or_else(signed_out)?;
        if now.access != old.access {
            return Ok(now);
        }
        match oauth::renew(old) {
            Ok(new) => {
                keep(tx, up, old, Some(new.clone()));
                Ok(new)
            }
            Err(failed) => {
                // Not a reason to forget the sign-in when the server merely cannot be reached.
                if failed.refused {
                    keep(tx, up, old, None);
                }
                let why = failed.why;
                Err((
                    401,
                    format!("the sign-in ran out and was not renewed: {why}"),
                ))
            }
        }
    };
    if tokens.expires_ms.is_some_and(|at| at < now_ms() + EARLY_MS) {
        tokens = renewed(&up, &tokens)?;
    }
    let mut response = send(&up, &tokens, request)?;
    if response.status() == 401 {
        // The server ended the token early: once more with a new one.
        tokens = renewed(&up, &tokens)?;
        response = send(&up, &tokens, request)?;
    }
    let header = |name: &str| {
        let value = response.headers().get(name).and_then(|v| v.to_str().ok());
        value
            .map(|value| format!("{name}: {value}\r\n"))
            .unwrap_or_default()
    };
    // No length: the answer may be a stream. The end of the connection ends it.
    let head = format!(
        "HTTP/1.1 {} -\r\n{}{}connection: close\r\n\r\n",
        response.status().as_u16(),
        header("content-type"),
        header("mcp-session-id"),
    );
    let mut out: &TcpStream = stream;
    let _ = out.set_write_timeout(Some(CALL));
    let sent = out.write_all(head.as_bytes()).and_then(|()| {
        let mut body = response.into_body().into_reader().take(MAX_ANSWER);
        copy_flushing(&mut body, &mut out)
    });
    // The engine went away, or the server stopped mid-answer: nothing more to say to either.
    let _ = sent;
    Ok(())
}

/// RFC 9110 §5.5 / RFC 9112 §5.1: header field values may contain HTAB and visible ASCII /
/// obs-text, never CR (`\r`), LF (`\n`), NUL, or other ASCII control bytes.
fn valid_header_value(value: &str) -> bool {
    !value.bytes().any(|b| (b < 0x20 && b != b'\t') || b == 0x7f)
}

/// Sends the engine's message to a project's program on its socket and its answer back, head
/// and all, as it comes. No token: the program is not reachable but through here.
fn forward_unix(socket: &Path, request: &Request, stream: &TcpStream) -> Result<(), Answer> {
    let mut head = format!(
        "{} /mcp HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\ncontent-length: {}\r\n",
        request.method,
        request.body.len()
    );
    for name in PASSED {
        if let Some(value) = request.header(name) {
            if !valid_header_value(value) {
                return Err((400, "bad header".into()));
            }
            head.push_str(&format!("{name}: {value}\r\n"));
        }
    }
    head.push_str("\r\n");
    let down = |e: io::Error| (502, format!("cannot reach the project's connector: {e}"));
    let mut up = project_server::connect(socket).map_err(down)?;
    up.set_read_timeout(Some(CALL)).map_err(down)?;
    up.write_all(head.as_bytes())
        .and_then(|()| up.write_all(&request.body))
        .map_err(down)?;
    let mut out: &TcpStream = stream;
    let _ = out.set_write_timeout(Some(CALL));
    // The engine went away, or the program stopped mid-answer: nothing more to say to either.
    match copy_flushing(&mut up.take(MAX_ANSWER), &mut out) {
        Ok(0) => Err((502, "the project's connector sent no answer".into())),
        _ => Ok(()),
    }
}

/// Streamable HTTP with no stream of the server's own and no session to end.
fn answer_plugin(
    plugin: &plugins::Attached,
    request: &Request,
    stream: &TcpStream,
) -> Result<(), Answer> {
    let answer = match request.method.as_str() {
        "DELETE" => None,
        "POST" => {
            let message = serde_json::from_slice(&request.body)
                .map_err(|e| (400, format!("not a JSON message: {e}")))?;
            plugin.answer(&message)
        }
        _ => return Err((405, "use POST or DELETE".into())),
    };
    let (status, body) = match answer {
        Some(reply) => (200, reply.to_string()),
        None => (202, String::new()),
    };
    let head = format!(
        "HTTP/1.1 {status} -\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        body.len()
    );
    let mut out: &TcpStream = stream;
    let _ = out.set_write_timeout(Some(CALL));
    // The engine went away: nothing more to say to it.
    let _ = out
        .write_all(head.as_bytes())
        .and_then(|()| out.write_all(body.as_bytes()));
    Ok(())
}

/// Copies as the bytes come: an event of a stream must not wait for the next one.
fn copy_flushing(from: &mut impl Read, to: &mut impl Write) -> io::Result<u64> {
    let (mut buf, mut total) = ([0; 8192], 0);
    loop {
        match from.read(&mut buf)? {
            0 => return Ok(total),
            n => {
                to.write_all(&buf[..n])?;
                to.flush()?;
                total += n as u64;
            }
        }
    }
}

fn send(
    up: &Upstream,
    tokens: &Tokens,
    request: &Request,
) -> Result<ureq::http::Response<ureq::Body>, Answer> {
    let config = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(CALL))
        // A redirect would carry the token to another address.
        .max_redirects(0)
        .build();
    let agent = ureq::Agent::new_with_config(config);
    // Streamable HTTP: POST sends a message, GET resumes a stream, DELETE ends the session.
    let failed = |e: ureq::Error| (502, format!("cannot reach the server: {e}"));
    match request.method.as_str() {
        "GET" => passed(agent.get(&up.url), up, tokens, request)
            .call()
            .map_err(failed),
        "DELETE" => passed(agent.delete(&up.url), up, tokens, request)
            .call()
            .map_err(failed),
        _ => passed(agent.post(&up.url), up, tokens, request)
            .send(&request.body[..])
            .map_err(failed),
    }
}

/// The connector's own headers, the ones the engine may pass on, and the token.
fn passed<B>(
    mut call: ureq::RequestBuilder<B>,
    up: &Upstream,
    tokens: &Tokens,
    request: &Request,
) -> ureq::RequestBuilder<B> {
    for (name, value) in &up.headers {
        call = call.header(name.as_str(), value.as_str());
    }
    for name in PASSED {
        if let Some(value) = request.header(name) {
            call = call.header(name, value);
        }
    }
    call.header("Authorization", format!("Bearer {}", tokens.access))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::os::unix::net::UnixListener;

    #[test]
    fn callback_rejects_duplicate_issuers() {
        let (tx, _) = mpsc::channel();
        for duplicate in ["iss=other", "%69ss=other", "iss"] {
            let query = format!("state=s&code=c&iss=https%3A%2F%2Fauth.example&{duplicate}");
            let (status, reason) = callback(&tx, &query);
            assert_eq!(status, 400);
            assert!(reason.contains("more than one `iss`"), "{reason}");
        }
    }

    #[test]
    fn forward_unix_rejects_cr_lf_and_ctl_headers_before_connecting() {
        let sock_path = std::env::temp_dir().join(format!("bp-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&sock_path);
        let unix = UnixListener::bind(&sock_path).unwrap();
        unix.set_nonblocking(true).unwrap();

        let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = TcpStream::connect(tcp.local_addr().unwrap()).unwrap();
        let _server = tcp.accept().unwrap();

        for bad in [
            "ok\rX-Injected: 1",
            "ok\nX-Injected: 1",
            "ok\x00null",
            "ok\x7fdel",
        ] {
            let req = Request {
                method: "POST".into(),
                path: "/mcp/k".into(),
                query: String::new(),
                headers: vec![("mcp-session-id".into(), bad.into())],
                body: b"{}".to_vec(),
            };
            let err = forward_unix(&sock_path, &req, &client).unwrap_err();
            assert_eq!(err.0, 400, "expected 400 for {bad:?}");
            assert_eq!(err.1, "bad header");
            match unix.accept() {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                other => panic!("bad header {bad:?} must never reach unix socket: {other:?}"),
            }
        }

        // HTAB and visible ASCII remain valid header values.
        assert!(valid_header_value("application/json;\tcharset=utf-8"));

        let _ = std::fs::remove_file(&sock_path);
    }
}
