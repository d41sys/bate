//! The window's page for other devices on the local network, over HTTPS with a certificate Bate
//! makes itself. Off until the user turns it on. A device pairs once with a code shown in the
//! window (5 minutes, 5 tries) and keeps a cookie; each page it opens is relayed to the
//! service's socket as one more window, so it can do what the window can.

use crate::keychain;
use crate::paths;
use crate::push::Push;
use crate::sys::{self, log, now_ms};
use proto::MAX_WINDOW_FRAME;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};
use tungstenite::protocol::{Role, WebSocketConfig};
use tungstenite::{Message, WebSocket};

/// The port when `APPD_LAN_PORT` does not name another (0: any free one).
const DEFAULT_PORT: u16 = 47822;
const CODE_LIFE: Duration = Duration::from_secs(5 * 60);
const CODE_TRIES: u8 = 5;
/// How long a WebSocket relay waits for a client frame before draining service lines.
const WS_POLL: Duration = Duration::from_millis(25);
/// How long a page's `recv` waits for a line.
const POLL: Duration = Duration::from_secs(25);
/// A page that has not asked for lines this long is gone.
const IDLE: Duration = Duration::from_secs(90);
const MAX_HEAD: u64 = 8 * 1024;
/// Connections served at once; more are closed.
const MAX_OPEN: usize = 32;
/// How long a whole request may take to arrive, the TLS handshake with it.
const REQUEST: Duration = Duration::from_secs(30);
/// Most bytes of lines one `recv` answers with (more wait for the next).
const MAX_BATCH: usize = 4 << 20;
const COOKIE: &str = "bate_device";

/// The window's page, built into the service (see `build.rs`).
mod page {
    include!(concat!(env!("OUT_DIR"), "/page.rs"));
}

/// The page's own policy, as in the window, with the service as the one place it talks to.
const PAGE_POLICY: &str = "default-src 'self'; script-src 'self'; style-src 'self'; \
    img-src 'self' data:; font-src 'self'; connect-src 'self'; object-src 'none'; \
    base-uri 'none'; form-action 'none'; frame-src 'none'; frame-ancestors 'none'";

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Device {
    id: String,
    name: String,
    /// SHA-256 of its cookie, in hex; the cookie itself is not kept.
    hash: String,
    created_at: u64,
    last_seen: u64,
}

struct Code {
    code: String,
    until: Instant,
    tries: u8,
}

/// One page open on a device: its own connection to the service's socket.
struct Session {
    device: String,
    to: Mutex<UnixStream>,
    tx: mpsc::Sender<String>,
    lines: Mutex<Receiver<String>>,
    seen: Mutex<Instant>,
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = lock(&self.to).shutdown(Shutdown::Both);
    }
}

#[derive(Default)]
struct State {
    /// Set while serving; cleared to stop the listener.
    on: Option<Arc<AtomicBool>>,
    port: u16,
    fingerprint: String,
    /// This Mac's MagicDNS name on the user's tailnet, as of when serving began.
    magic_dns: Option<String>,
    code: Option<Code>,
    devices: Vec<Device>,
    sessions: HashMap<String, Arc<Session>>,
    /// How many times the window asked to turn serving on or off: the last one decides.
    asked: u64,
}

/// The state, the switch (held while serving is turned on or off), and the Web Push store.
pub struct Lan(
    Mutex<State>,
    Mutex<Option<thread::JoinHandle<()>>>,
    Arc<Push>,
);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn dir() -> PathBuf {
    paths::home().join("lan")
}

fn sha256(bytes: &[u8]) -> Vec<u8> {
    ring::digest::digest(&ring::digest::SHA256, bytes)
        .as_ref()
        .to_vec()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Constant-time byte-slice equality (no early exit on mismatching bytes).
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    std::hint::black_box(diff) == 0
}

/// Whether an `Origin` header value (`https://host[:port]`) matches the request `Host` header.
fn origin_matches_host(origin: &str, host: &str) -> bool {
    let Some((scheme, authority)) = origin.trim().split_once("://") else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("https")
        || authority.is_empty()
        || authority
            .bytes()
            .any(|b| b.is_ascii_control() || matches!(b, b'/' | b'?' | b'#' | b'@' | b' ' | b'\t'))
    {
        return false;
    }
    let host = host.trim();
    fn strip_443(h: &str) -> &str {
        h.strip_suffix(":443").unwrap_or(h)
    }
    let (origin_host, req_host) = (strip_443(authority), strip_443(host));
    !origin_host.is_empty() && !req_host.is_empty() && origin_host.eq_ignore_ascii_case(req_host)
}

impl Lan {
    /// Loads the paired devices, and serves if the user left it on.
    pub fn start() -> Arc<Lan> {
        let devices = fs::read(dir().join("devices.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let state = State {
            devices,
            ..State::default()
        };
        let lan = Arc::new(Lan(Mutex::new(state), Mutex::new(None), Push::load()));
        lan.resume();
        lan
    }

    /// Sends a Web Push notification to all subscribed paired devices on a background thread.
    pub fn notify_push(&self, payload: Value) {
        self.2.notify(payload);
    }

    /// Whether a paired device takes push notifications.
    pub fn pushes(&self) -> bool {
        self.2.any()
    }

    /// Serves if the user left it on and it is not serving: at start, and again when the
    /// Keychain, which held back the certificate's key, has been answered.
    pub fn resume(self: &Arc<Self>) {
        let mut switch = lock(&self.1);
        let serving = lock(&self.0).on.is_some();
        if !serving
            && dir().join("on").exists()
            && let Err(e) = self.turn(true, &mut switch)
        {
            log!("the page for other devices is off: {e}");
        }
    }

    /// What the window shows: whether it is on, where, the certificate, and the devices.
    pub fn status(&self) -> Value {
        let state = lock(&self.0);
        let devices: Vec<Value> = state
            .devices
            .iter()
            .map(|d| json!({"id": d.id, "name": d.name, "createdAt": d.created_at, "lastSeen": d.last_seen}))
            .collect();
        match state.on {
            Some(_) => {
                let (lan, tailnet) = split(addresses());
                let url = |host: String| format!("https://{host}:{}/", state.port);
                json!({
                "on": true,
                "port": state.port,
                "urls": lan.into_iter().map(|ip| url(ip.to_string())).collect::<Vec<_>>(),
                "tailscaleUrls": state.magic_dns.iter().cloned().chain(tailnet.iter().map(Ipv4Addr::to_string)).map(url).collect::<Vec<_>>(),
                "fingerprint": state.fingerprint,
                "devices": devices,
                })
            }
            None => json!({"on": false, "devices": devices}),
        }
    }

    /// Takes a place in the order of requests to turn serving on or off: `set` carries out only
    /// the last one made. Does not wait.
    pub fn ask(&self) -> u64 {
        let mut state = lock(&self.0);
        state.asked += 1;
        state.asked
    }

    /// Turns serving on or off, and remembers it, unless a request was made after `asked`.
    /// Turning it on asks Tailscale and may make a certificate: not for the core's thread.
    pub fn set(self: &Arc<Self>, on: bool, asked: u64) -> Result<(), String> {
        let mut switch = lock(&self.1);
        if lock(&self.0).asked != asked {
            return Ok(());
        }
        self.turn(on, &mut switch)
    }

    /// What `set` does, for a caller that holds the switch: `serving` is the thread that accepts
    /// connections, if one runs.
    fn turn(
        self: &Arc<Self>,
        on: bool,
        serving: &mut Option<thread::JoinHandle<()>>,
    ) -> Result<(), String> {
        {
            let mut state = lock(&self.0);
            if let Some(flag) = state.on.take() {
                flag.store(false, Ordering::Relaxed);
                state.sessions.clear();
                state.code = None;
            }
        }
        // The port is free once the thread that accepted on it is over: it looks every 100 ms.
        if let Some(old) = serving.take() {
            let _ = old.join();
        }
        let mark = dir().join("on");
        if !on {
            let _ = fs::remove_file(mark);
            return Ok(());
        }
        sys::create_private_dir(&dir()).map_err(|e| e.to_string())?;
        let magic_dns = tailscale_status().and_then(|j| magic_dns(&j));
        let names = cert_names(
            &sys::hostname(),
            &split(addresses()).1,
            magic_dns.as_deref(),
        );
        let (config, fingerprint) = tls(&names).map_err(|e| format!("no certificate: {e}"))?;
        let port = match std::env::var("APPD_LAN_PORT") {
            Ok(p) => p
                .parse()
                .map_err(|_| "APPD_LAN_PORT is not a port number")?,
            Err(_) => DEFAULT_PORT,
        };
        let listener = TcpListener::bind(("0.0.0.0", port)).map_err(|e| e.to_string())?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let mut state = lock(&self.0);
        state.port = listener.local_addr().map_err(|e| e.to_string())?.port();
        state.fingerprint = fingerprint;
        state.magic_dns = magic_dns;
        let flag = Arc::new(AtomicBool::new(true));
        state.on = Some(flag.clone());
        let _ = sys::write_private_atomic(&mark, b"");
        let lan = self.clone();
        *serving = Some(thread::spawn(move || {
            lan.accept(listener, Arc::new(config), flag)
        }));
        Ok(())
    }

    /// A new pairing code, in place of any other.
    pub fn pair_code(&self) -> Result<Value, String> {
        let mut state = lock(&self.0);
        if state.on.is_none() {
            return Err("turn on the page for other devices first".into());
        }
        let code = sys::pair_code();
        let port = state.port;
        let magic_dns = state.magic_dns.clone();
        state.code = Some(Code {
            code: code.clone(),
            until: Instant::now() + CODE_LIFE,
            tries: 0,
        });
        let (lan, tailnet) = split(addresses());
        let first_host = magic_dns
            .or_else(|| tailnet.first().map(Ipv4Addr::to_string))
            .or_else(|| lan.first().map(Ipv4Addr::to_string));
        let mut out = json!({
            "code": code,
            "expiresAt": now_ms() + CODE_LIFE.as_millis() as u64,
        });
        if let Some(host) = first_host {
            let url = format!("https://{host}:{port}/?pair={code}");
            if let Some(qr) = proto::qr::encode(&url) {
                out["qr"] = json!({"size": qr.size, "rows": qr.rows()});
            }
            out["url"] = json!(url);
        }
        Ok(out)
    }

    /// Forgets a device; its open pages lose their connection at once.
    pub fn remove(&self, device: &str) -> Result<(), String> {
        let mut state = lock(&self.0);
        let before = state.devices.len();
        state.devices.retain(|d| d.id != device);
        if state.devices.len() == before {
            return Err(format!("no device `{device}`"));
        }
        state.sessions.retain(|_, s| s.device != device);
        self.2.remove_device(device);
        save(&state.devices)
    }

    fn accept(
        self: Arc<Self>,
        listener: TcpListener,
        config: Arc<ServerConfig>,
        on: Arc<AtomicBool>,
    ) {
        static OPEN: AtomicUsize = AtomicUsize::new(0);
        let mut swept = Instant::now();
        while on.load(Ordering::Relaxed) {
            if swept.elapsed() > Duration::from_secs(10) {
                swept = Instant::now();
                lock(&self.0)
                    .sessions
                    .retain(|_, s| lock(&s.seen).elapsed() < IDLE);
            }
            let stream = match listener.accept() {
                Ok((stream, _)) => stream,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(100));
                    continue;
                }
                Err(e) => {
                    log!("the page for other devices: accept failed: {e}");
                    thread::sleep(Duration::from_millis(100));
                    continue;
                }
            };
            if OPEN.fetch_add(1, Ordering::SeqCst) >= MAX_OPEN {
                OPEN.fetch_sub(1, Ordering::SeqCst);
                continue;
            }
            let (lan, config, on) = (self.clone(), config.clone(), on.clone());
            thread::spawn(move || {
                let _ = lan.connection(stream, config, &on);
                OPEN.fetch_sub(1, Ordering::SeqCst);
            });
        }
    }

    fn connection(
        &self,
        tcp: TcpStream,
        config: Arc<ServerConfig>,
        on: &AtomicBool,
    ) -> io::Result<()> {
        tcp.set_nonblocking(false)?;
        tcp.set_write_timeout(Some(Duration::from_secs(10)))?;
        let tls = ServerConnection::new(config).map_err(io::Error::other)?;
        let stream = StreamOwned::new(tls, Timed(tcp, Instant::now() + REQUEST));
        self.serve_stream(stream, &paths::socket(), on)
    }

    fn serve_stream<S: LanTransport>(
        &self,
        mut stream: S,
        socket_path: &Path,
        on: &AtomicBool,
    ) -> io::Result<()> {
        let (request, leftover) = match read(&mut stream) {
            Ok(pair) if on.load(Ordering::Relaxed) => pair,
            Ok(_) => return Ok(()),
            Err(answer) => {
                answer.send(&mut stream)?;
                stream.finish();
                return Ok(());
            }
        };
        if request.path == "/ws" {
            return self.serve_ws(&request, leftover, stream, socket_path, on);
        }
        let answer = self.answer(&request);
        answer.send(&mut stream)?;
        stream.finish();
        Ok(())
    }

    fn has_device(&self, id: &str) -> bool {
        lock(&self.0).devices.iter().any(|d| d.id == id)
    }

    fn touch_device(&self, id: &str) {
        let mut state = lock(&self.0);
        if let Some(device) = state.devices.iter_mut().find(|d| d.id == id) {
            device.last_seen = now_ms();
        }
    }

    fn check_ws_upgrade(&self, r: &Request) -> Result<(String, String), Answer> {
        if r.method != "GET" {
            return Err(Answer::error(405, "use GET"));
        }
        let Some(device) = self.device(r) else {
            return Err(Answer::error(401, "pair this device first"));
        };
        if !is_same_origin_ws(r) {
            return Err(Answer::error(403, "not from Bate's page"));
        }
        let Some(key) = ws_upgrade_key(r) else {
            return Err(Answer::error(400, "invalid websocket upgrade"));
        };
        let accept = tungstenite::handshake::derive_accept_key(key.as_bytes());
        Ok((device, accept))
    }

    fn serve_ws<S: LanTransport>(
        &self,
        request: &Request,
        leftover: Vec<u8>,
        mut stream: S,
        socket_path: &Path,
        on: &AtomicBool,
    ) -> io::Result<()> {
        let (device, accept) = match self.check_ws_upgrade(request) {
            Ok(ok) => ok,
            Err(answer) => {
                answer.send(&mut stream)?;
                stream.finish();
                return Ok(());
            }
        };
        let mut service = match UnixStream::connect(socket_path) {
            Ok(s) => s,
            Err(e) => {
                Answer::error(503, &format!("the service is not there: {e}")).send(&mut stream)?;
                stream.finish();
                return Ok(());
            }
        };
        let reader = match service.try_clone() {
            Ok(r) => r,
            Err(_) => {
                let _ = service.shutdown(Shutdown::Both);
                Answer::error(500, "no connection").send(&mut stream)?;
                stream.finish();
                return Ok(());
            }
        };
        let head = format!(
            "HTTP/1.1 101 Switching Protocols\r\n\
             Upgrade: websocket\r\n\
             Connection: Upgrade\r\n\
             Sec-WebSocket-Accept: {accept}\r\n\r\n"
        );
        stream.write_all(head.as_bytes())?;
        stream.flush()?;

        let upgraded = stream.into_upgraded(WS_POLL)?;
        let ws_config = WebSocketConfig::default()
            .max_message_size(Some(MAX_WINDOW_FRAME))
            .max_frame_size(Some(MAX_WINDOW_FRAME));
        let mut ws = if leftover.is_empty() {
            WebSocket::from_raw_socket(upgraded, Role::Server, Some(ws_config))
        } else {
            WebSocket::from_partially_read(upgraded, leftover, Role::Server, Some(ws_config))
        };

        let (tx, rx) = mpsc::channel::<String>();
        let reader_thread = thread::spawn(move || {
            for line in BufReader::new(reader).lines() {
                let Ok(line) = line else { break };
                if tx.send(line).is_err() {
                    break;
                }
            }
        });

        'relay: loop {
            if !on.load(Ordering::Relaxed) || !self.has_device(&device) {
                let _ = ws.close(None);
                break;
            }
            loop {
                match rx.try_recv() {
                    Ok(line) => {
                        if ws.send(Message::text(line)).is_err() {
                            break 'relay;
                        }
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        let _ = ws.close(None);
                        break 'relay;
                    }
                }
            }
            match ws.read() {
                Ok(Message::Text(text)) => {
                    self.touch_device(&device);
                    if text.len() > MAX_WINDOW_FRAME {
                        let _ = ws.close(None);
                        break;
                    }
                    match filter_lan_frame(text.as_bytes()) {
                        LanFrame::Forward(bytes) => {
                            if service
                                .write_all(&bytes)
                                .and_then(|()| service.write_all(b"\n"))
                                .is_err()
                            {
                                let _ = ws.close(None);
                                break;
                            }
                        }
                        LanFrame::Refused(error) => {
                            if ws.send(Message::text(error)).is_err() {
                                break;
                            }
                        }
                        LanFrame::Invalid(msg) => {
                            let error = json!({
                                "type": "response",
                                "id": Value::Null,
                                "success": false,
                                "code": "invalid",
                                "error": msg
                            });
                            if ws.send(Message::text(error.to_string())).is_err() {
                                break;
                            }
                        }
                    }
                }
                Ok(Message::Ping(_)) => {
                    self.touch_device(&device);
                    if ws.flush().is_err() {
                        break;
                    }
                }
                Ok(Message::Pong(_) | Message::Binary(_) | Message::Frame(_)) => {}
                Ok(Message::Close(_)) => {
                    let _ = ws.flush();
                    break;
                }
                Err(tungstenite::Error::Io(e))
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) => {}
                Err(tungstenite::Error::Capacity(_)) => {
                    let _ = ws.close(None);
                    break;
                }
                Err(_) => break,
            }
        }

        let _ = service.shutdown(Shutdown::Both);
        drop(rx);
        let _ = reader_thread.join();
        let mut upgraded = ws.into_inner();
        S::finish_upgraded(&mut upgraded);
        Ok(())
    }
}

/// Connection transport before and after a WebSocket upgrade.
trait LanTransport: Read + Write {
    type Upgraded: Read + Write;

    fn finish(&mut self);
    fn into_upgraded(self, poll: Duration) -> io::Result<Self::Upgraded>;
    fn finish_upgraded(stream: &mut Self::Upgraded);
}

impl LanTransport for StreamOwned<ServerConnection, Timed> {
    type Upgraded = StreamOwned<ServerConnection, TcpStream>;

    fn finish(&mut self) {
        self.conn.send_close_notify();
        let _ = self.flush();
    }

    fn into_upgraded(self, poll: Duration) -> io::Result<Self::Upgraded> {
        let (conn, timed) = self.into_parts();
        timed.0.set_read_timeout(Some(poll))?;
        Ok(StreamOwned::new(conn, timed.0))
    }

    fn finish_upgraded(stream: &mut Self::Upgraded) {
        stream.conn.send_close_notify();
        let _ = stream.flush();
    }
}

fn single_header<'a>(r: &'a Request, name: &str) -> Option<&'a str> {
    let mut iter = r
        .headers
        .iter()
        .filter_map(|(n, v)| (n == name).then_some(v.trim()));
    let first = iter.next()?;
    iter.next().is_none().then_some(first)
}

/// Same-origin check for WebSocket upgrades: requires `Origin: https://<host>` matching `Host`
/// case-insensitively and rejects cross-site or same-site `Sec-Fetch-Site`.
fn is_same_origin_ws(r: &Request) -> bool {
    if r.headers.iter().any(|(name, value)| {
        name == "sec-fetch-site"
            && (value.trim().eq_ignore_ascii_case("cross-site")
                || value.trim().eq_ignore_ascii_case("same-site"))
    }) {
        return false;
    }
    let Some(host) = single_header(r, "host").filter(|h| !h.is_empty()) else {
        return false;
    };
    if host
        .bytes()
        .any(|b| matches!(b, b'/' | b'?' | b'#' | b'@' | b' ' | b'\t'))
    {
        return false;
    }
    let Some(origin) = single_header(r, "origin") else {
        return false;
    };
    let Some((scheme, authority)) = origin.split_once("://") else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("https")
        || authority.is_empty()
        || authority
            .bytes()
            .any(|b| matches!(b, b'/' | b'?' | b'#' | b'@' | b' ' | b'\t'))
    {
        return false;
    }
    fn norm(h: &str) -> &str {
        h.strip_suffix(":443").unwrap_or(h)
    }
    norm(authority).eq_ignore_ascii_case(norm(host))
}

/// Validates RFC 6455 upgrade headers and returns the non-empty `Sec-WebSocket-Key`.
fn ws_upgrade_key(r: &Request) -> Option<&str> {
    let has_upgrade = r.headers.iter().any(|(name, value)| {
        name == "upgrade"
            && value
                .split(',')
                .any(|token| token.trim().eq_ignore_ascii_case("websocket"))
    });
    let has_connection = r.headers.iter().any(|(name, value)| {
        name == "connection"
            && value
                .split(',')
                .any(|token| token.trim().eq_ignore_ascii_case("upgrade"))
    });
    let version_ok = single_header(r, "sec-websocket-version") == Some("13");
    let key = single_header(r, "sec-websocket-key").filter(|k| !k.is_empty())?;
    (has_upgrade && has_connection && version_ok).then_some(key)
}

/// The connection with one deadline for all that is read of it, however slowly the bytes come:
/// a device that is not paired cannot hold a place by sending a byte now and then.
struct Timed(TcpStream, Instant);

impl Read for Timed {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        crate::hooks::Until(&self.0, self.1).read(buf)
    }
}

impl Write for Timed {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        (&self.0).write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        (&self.0).flush()
    }
}

impl Lan {
    fn answer(&self, r: &Request) -> Answer {
        let mut answer = self.route(r);
        if r.method == "HEAD" {
            answer.head = true;
        }
        answer
    }

    fn route(&self, r: &Request) -> Answer {
        let api = r.path.starts_with("/api/");
        if !api {
            return match r.method.as_str() {
                "GET" | "HEAD" => static_file(&r.path),
                _ => Answer::error(405, "use GET"),
            };
        }
        // Only the page itself sends this; a page of another site cannot without asking.
        let is_get_ok =
            r.method == "GET" && matches!(r.path.as_str(), "/api/recv" | "/api/push/key");
        if (r.method != "POST" && !is_get_ok) || r.header("x-bate") != Some("1") {
            return Answer::error(403, "not from Bate's page");
        }
        if r.headers
            .iter()
            .any(|(n, v)| n == "sec-fetch-site" && v.trim().eq_ignore_ascii_case("cross-site"))
        {
            return Answer::error(403, "cross-site request refused");
        }
        let mut hosts = r
            .headers
            .iter()
            .filter(|(n, _)| n == "host")
            .map(|(_, v)| v.as_str());
        let first_host = hosts.next();
        let single_host = if hosts.next().is_none() {
            first_host
        } else {
            None
        };
        if r.headers
            .iter()
            .filter(|(n, _)| n == "origin")
            .any(|(_, origin)| !single_host.is_some_and(|host| origin_matches_host(origin, host)))
        {
            return Answer::error(403, "origin mismatch");
        }
        if r.path == "/api/pair" {
            return self.pair(r);
        }
        let Some(device) = self.device(r) else {
            return Answer::error(401, "pair this device first");
        };
        let session = query(&r.query, "session");
        match r.path.as_str() {
            "/api/session" => self.open_session(&device),
            "/api/push/key" => match self.2.public_key() {
                Ok(public_key) => Answer::json(200, &json!({"publicKey": public_key})),
                Err(e) => Answer::error(500, &e),
            },
            "/api/push/subscribe" => {
                let Ok(v) = serde_json::from_slice::<Value>(&r.body) else {
                    return Answer::error(400, "send {endpoint, keys: {p256dh, auth}}");
                };
                let endpoint = v["endpoint"].as_str().unwrap_or("");
                let p256dh = v["keys"]["p256dh"]
                    .as_str()
                    .or_else(|| v["p256dh"].as_str())
                    .unwrap_or("");
                let auth = v["keys"]["auth"]
                    .as_str()
                    .or_else(|| v["auth"].as_str())
                    .unwrap_or("");
                match self.2.subscribe(&device, endpoint, p256dh, auth) {
                    Ok(()) => Answer::json(200, &json!({})),
                    Err(e) => Answer::error(400, &e),
                }
            }
            "/api/push/unsubscribe" => {
                let endpoint = serde_json::from_slice::<Value>(&r.body)
                    .ok()
                    .and_then(|v| v["endpoint"].as_str().map(str::to_owned));
                match self.2.unsubscribe(&device, endpoint.as_deref()) {
                    Ok(()) => Answer::json(200, &json!({})),
                    Err(e) => Answer::error(500, &e),
                }
            }
            "/api/send" | "/api/recv" => {
                let found = lock(&self.0).sessions.get(session).cloned();
                let Some(s) = found.filter(|s| s.device == device) else {
                    return Answer::error(410, "this page's connection is gone");
                };
                if r.path == "/api/send" {
                    send(&s, &r.body)
                } else {
                    recv(&s)
                }
            }
            _ => Answer::error(404, "not found"),
        }
    }

    /// The device whose cookie came with `r`, seen now.
    fn device(&self, r: &Request) -> Option<String> {
        let prefix = format!("{COOKIE}=");
        let token = r
            .headers("cookie")
            .flat_map(|cookies| cookies.split(';'))
            .find_map(|c| c.trim().strip_prefix(&prefix))?;
        let hash = hex(&sha256(token.as_bytes()));
        let mut state = lock(&self.0);
        let mut matched = None;
        for (idx, d) in state.devices.iter().enumerate() {
            if constant_time_eq(d.hash.as_bytes(), hash.as_bytes()) && matched.is_none() {
                matched = Some(idx);
            }
        }
        let device = &mut state.devices[matched?];
        device.last_seen = now_ms();
        Some(device.id.clone())
    }

    fn pair(&self, r: &Request) -> Answer {
        self.pair_with(r, save)
    }

    fn pair_with(
        &self,
        r: &Request,
        persist: impl FnOnce(&[Device]) -> Result<(), String>,
    ) -> Answer {
        let Ok(asked) = serde_json::from_slice::<Value>(&r.body) else {
            return Answer::error(400, "send {code, name}");
        };
        let given = asked["code"].as_str().unwrap_or("");
        let name: String = asked["name"]
            .as_str()
            .unwrap_or("")
            .trim()
            .chars()
            .take(60)
            .collect();
        let mut state = lock(&self.0);
        let Some(code) = state.code.as_mut().filter(|c| c.until > Instant::now()) else {
            state.code = None;
            return Answer::error(403, "no pairing code is open: make one in the window");
        };
        // Compared whole, so the time taken tells nothing.
        if !constant_time_eq(code.code.as_bytes(), given.as_bytes()) {
            code.tries += 1;
            if code.tries >= CODE_TRIES {
                state.code = None;
            }
            return Answer::error(403, "that is not the code");
        }
        state.code = None;
        let token = sys::random_hex(32);
        let device = Device {
            id: sys::random_hex(4),
            name: if name.is_empty() {
                "A device".into()
            } else {
                name
            },
            hash: hex(&sha256(token.as_bytes())),
            created_at: now_ms(),
            last_seen: now_ms(),
        };
        let mut candidate = state.devices.clone();
        candidate.push(device);
        if let Err(e) = persist(&candidate) {
            return Answer::error(500, &e);
        }
        state.devices = candidate;
        let mut answer = Answer::json(200, &json!({}));
        answer.headers.push((
            "set-cookie",
            format!(
                "{COOKIE}={token}; Path=/; Secure; HttpOnly; SameSite=Strict; Max-Age=31536000"
            ),
        ));
        answer
    }

    fn open_session(&self, device: &str) -> Answer {
        let stream = match UnixStream::connect(paths::socket()) {
            Ok(s) => s,
            Err(e) => return Answer::error(503, &format!("the service is not there: {e}")),
        };
        let Ok(reader) = stream.try_clone() else {
            return Answer::error(500, "no connection");
        };
        let (tx, lines) = mpsc::channel();
        let loop_tx = tx.clone();
        thread::spawn(move || {
            for line in BufReader::new(reader).lines() {
                let Ok(line) = line else { break };
                if loop_tx.send(line).is_err() {
                    break;
                }
            }
        });
        let id = sys::random_hex(16);
        let session = Session {
            device: device.to_owned(),
            to: Mutex::new(stream),
            tx,
            lines: Mutex::new(lines),
            seen: Mutex::new(Instant::now()),
        };
        lock(&self.0).sessions.insert(id.clone(), Arc::new(session));
        Answer::json(200, &json!({"session": id}))
    }
}

/// The commands a paired device may call: what the window does, less changing local credentials,
/// file access or network settings, adding devices, and installing an update. Any other command,
/// a new one too, is for the window on this Mac until it is listed here.
const ALLOWED_OVER_LAN: &[&str] = &[
    "hello",
    "list_bots",
    "create_bot",
    "open_bot",
    "prompt",
    "answer",
    "steer",
    "set_paused",
    "get_usage",
    "abort",
    // Less than `abort`: it ends a part of the turn that `abort` ends whole.
    "stop_agent",
    "set_model",
    "rewind",
    "compact",
    "context_report",
    // Less than `prompt`: no tools, and nothing kept. A window stops only what it asked itself.
    "ask_aside",
    "stop_aside",
    "list_later",
    "cancel_later",
    "list_queue",
    "remove_queued",
    "resume_queue",
    "get_draft",
    "set_draft",
    "list_conversations",
    "list_attention",
    "mark_seen",
    "new_conversation",
    "promote_conversation",
    "set_conversation",
    "list_routines",
    // Pure deterministic schedule parser/preview: mutates zero state and exposes no secrets.
    "preview_schedule",
    "set_routine",
    "run_routine",
    "list_routine_runs",
    "delete_routine",
    "list_projects",
    "list_workplaces",
    "list_mail",
    "list_room",
    "send_room",
    "cancel_mail",
    "list_skills",
    "set_skill_enabled",
    "delete_skill",
    "list_memory",
    "read_memory",
    "write_memory",
    "delete_memory",
    "list_memory_versions",
    "restore_memory_version",
    "list_deleted_memory",
    "forget_memory",
    "list_briefs",
    // Named here so that `Core` answers a device `forbidden`: it may settle no Brief action.
    "act_brief",
    "get_notifications",
    "set_notifications",
    "list_plugins",
    "list_recipes",
    "hand_back_browser",
    "get_helper",
    "list_agents",
    "get_permissions",
    "list_approvals",
    "set_permission",
    "block_tool",
    "delete_grant",
    "attach",
    "export_chat",
    "export_bot",
    "set_bot",
    "order_bots",
    "delete_bot",
    "search",
    "search_memory",
    "get_update",
    "service_health",
    "check_update",
    "list_models",
    "list_providers",
    "export_report",
    "list_connectors",
    "sign_in_connector",
    "sign_out_connector",
    "set_connector",
    "delete_connector",
    "retry_connector",
    "list_step_frames",
    "get_step_frame",
    // Read-only routine delivery outbox metadata (omits message body, chat id, and secrets).
    "list_outbox",
];

enum LanFrame {
    Forward(Vec<u8>),
    Refused(String),
    Invalid(&'static str),
}

fn filter_lan_frame(body: &[u8]) -> LanFrame {
    if body.contains(&b'\n') || body.contains(&b'\r') {
        return LanFrame::Invalid("one line, with no line break");
    }
    let mut frame = serde_json::from_slice::<Value>(body).ok();
    if let Some(f) = &frame
        && let Some(cmd) = f.get("type").and_then(Value::as_str)
        // A routine's precheck is a command that runs on this computer, its watch calls a
        // connector by itself, its delivery chat sends replies to a local-only channel, and its
        // output schema changes what the routine validates and chains, and its webhook
        // auth/rate-limit settings guard incoming triggers: only the person at Bate's own window
        // sets them, so a device may not add, change or clear any of them.
        && (!ALLOWED_OVER_LAN.contains(&cmd)
            || cmd == "set_routine"
                && ([
                    "precheck",
                    "watch",
                    "deliverChannel",
                    "deliverChat",
                    "outputSchema",
                    "webhookSecret",
                    "webhookHmacHeader",
                    "webhookRateLimit",
                    "activeHours",
                    "cooldownSecs",
                    "dedupeHistory",
                ]
                .iter()
                .any(|k| f.pointer(&format!("/routine/{k}")).is_some())
                    || ["webhookSecret", "webhookHmacHeader", "webhookRateLimit"]
                        .iter()
                        .any(|k| f.get(*k).is_some()))
            // The person at the window decides whether answers are checked, fast-routed, which
            // browser profile a bot uses, and which extra host folders are mounted into its
            // sandbox: a device on the network must never change those or expand sandbox mounts.
            || cmd == "set_bot"
                && [
                    "check",
                    "checkModel",
                    "checkBot",
                    "fastModel",
                    "autoRouteFast",
                    "browserProfile",
                    "extraFolders",
                    // What the other bots are told of this one goes into their prompts.
                    "about",
                ]
                    .iter()
                    .any(|k| f.get(*k).is_some()))
    {
        let id = f.get("id").cloned().unwrap_or(Value::Null);
        let error = json!({
            "type": "response",
            "id": id,
            "command": cmd,
            "success": false,
            "code": "forbidden",
            "error": "only Bate's own window can do this"
        });
        return LanFrame::Refused(error.to_string());
    }
    // The rest of a routine may be edited: the precheck and the watch stay as they are. The frame is
    // sent as parsed here, so the service reads what was checked.
    let bytes = match &mut frame {
        Some(f) if f.get("type").and_then(Value::as_str) == Some("set_routine") => {
            f["keepPrecheck"] = Value::Bool(true);
            f.to_string().into_bytes()
        }
        // The service tells a device's page from a window on this Mac by this mark, which the
        // page cannot leave out.
        Some(f) if f.get("type").and_then(Value::as_str) == Some("hello") => {
            f["device"] = Value::Bool(true);
            f.to_string().into_bytes()
        }
        _ => body.to_vec(),
    };
    LanFrame::Forward(bytes)
}

fn send(s: &Session, body: &[u8]) -> Answer {
    match filter_lan_frame(body) {
        LanFrame::Invalid(msg) => Answer::error(400, msg),
        LanFrame::Refused(error) => {
            let _ = s.tx.send(error);
            Answer::json(200, &json!({}))
        }
        LanFrame::Forward(bytes) => {
            let mut to = lock(&s.to);
            match to.write_all(&bytes).and_then(|()| to.write_all(b"\n")) {
                Ok(()) => Answer::json(200, &json!({})),
                Err(e) => Answer::error(410, &format!("not sent: {e}")),
            }
        }
    }
}

/// The lines the service sent, waiting up to `POLL` for the first.
fn recv(s: &Session) -> Answer {
    *lock(&s.seen) = Instant::now();
    let lines = lock(&s.lines);
    let mut batch = Vec::new();
    match lines.recv_timeout(POLL) {
        Ok(line) => batch.push(line),
        Err(RecvTimeoutError::Timeout) => {}
        Err(RecvTimeoutError::Disconnected) => {
            return Answer::error(410, "the service closed this page's connection");
        }
    }
    let mut bytes = batch.first().map_or(0, String::len);
    while bytes < MAX_BATCH
        && let Ok(line) = lines.try_recv()
    {
        bytes += line.len();
        batch.push(line);
    }
    *lock(&s.seen) = Instant::now();
    // Each is a JSON line already: an array of them is JSON too.
    let body = format!("[{}]", batch.join(","));
    Answer {
        status: 200,
        headers: vec![("content-type", "application/json".into())],
        body: body.into_bytes(),
        head: false,
    }
}

fn save(devices: &[Device]) -> Result<(), String> {
    sys::create_private_dir(&dir()).map_err(|e| format!("devices not saved: {e}"))?;
    let path = dir().join("devices.json");
    let bytes = serde_json::to_vec(devices).map_err(|e| e.to_string())?;
    sys::write_private_atomic(&path, &bytes).map_err(|e| format!("devices not saved: {e}"))
}

/// Whether the TLS library takes this private key. `/usr/bin/openssl` (LibreSSL) writes the
/// private number without its leading zero byte, about one key in 256, and such a key is refused.
fn usable(pem: &str) -> bool {
    PrivateKeyDer::from_pem_slice(pem.as_bytes())
        .is_ok_and(|key| rustls::crypto::ring::sign::any_supported_type(&key).is_ok())
}

/// The certificate (made on first use, kept in `lan/`) and its SHA-256 fingerprint. It is made
/// again when `names` (what it must cover) are not what it was made for, or its key is not
/// [`usable`]. The private key is made beside it, then moved into the Keychain (`lan.key`) and its
/// file removed; a key file an older version left is moved the same way.
fn tls(names: &str) -> io::Result<(ServerConfig, String)> {
    const ACCOUNT: &str = "lan.key";
    let kc = io::Error::other;
    let (cert, key) = (dir().join("cert.pem"), dir().join("key.pem"));
    let made_for = dir().join("cert.names");
    let kept = match fs::read_to_string(&key) {
        Ok(pem) => Some(pem),
        Err(_) => keychain::get(ACCOUNT).map_err(kc)?,
    };
    if !cert.exists()
        || !kept.is_some_and(|pem| usable(&pem))
        || fs::read_to_string(&made_for).ok().as_deref() != Some(names)
    {
        sys::create_private_dir(&dir())?;
        for target in [&cert, &key] {
            if fs::symlink_metadata(target).is_ok_and(|meta| meta.file_type().is_symlink()) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "refusing to write TLS material through symlink: {}",
                        target.display()
                    ),
                ));
            }
        }
        // A few tries: an unusable key eight times running is not chance, and is reported below.
        for _ in 0..8 {
            match fs::remove_file(&key) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
            // Pre-create `key.pem` with mode `0o600` and `O_NOFOLLOW` before invoking `openssl` so
            // private key bytes are never written to a world-readable file.
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW)
                .open(&key)?;
            let made = std::process::Command::new("/usr/bin/openssl")
                .args([
                    "req",
                    "-x509",
                    "-newkey",
                    "ec",
                    "-pkeyopt",
                    "ec_paramgen_curve:prime256v1",
                ])
                // A named curve: LibreSSL writes the curve out in full otherwise, which TLS libraries refuse.
                .args(["-pkeyopt", "ec_param_enc:named_curve"])
                .args(["-nodes", "-days", "3650", "-subj", "/CN=Bate"])
                .arg("-addext")
                .arg(format!("subjectAltName={names}"))
                .arg("-keyout")
                .arg(&key)
                .arg("-out")
                .arg(&cert)
                .output()?;
            if !made.status.success() {
                return Err(io::Error::other(
                    String::from_utf8_lossy(&made.stderr).trim().to_owned(),
                ));
            }
            if usable(&fs::read_to_string(&key)?) {
                break;
            }
        }
        sys::write_private_atomic(&made_for, names.as_bytes())?;
    }
    if key.exists() {
        let pem = fs::read_to_string(&key)?;
        keychain::put(ACCOUNT, &pem).map_err(kc)?;
        // The file goes only once the Keychain gives the key back.
        if keychain::get(ACCOUNT).map_err(kc)?.as_deref() != Some(pem.as_str()) {
            return Err(io::Error::other("the Keychain did not keep the key"));
        }
        fs::remove_file(&key)?;
    }
    let pem = keychain::get(ACCOUNT)
        .map_err(kc)?
        .ok_or_else(|| io::Error::other("no private key in the Keychain"))?;
    let certs: Vec<CertificateDer> = CertificateDer::pem_file_iter(&cert)
        .map_err(io::Error::other)?
        .collect::<Result<_, _>>()
        .map_err(io::Error::other)?;
    let first = certs
        .first()
        .ok_or_else(|| io::Error::other("no certificate in cert.pem"))?;
    let fingerprint = sha256(first)
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":");
    let key = PrivateKeyDer::from_pem_slice(pem.as_bytes()).map_err(io::Error::other)?;
    let config =
        ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .map_err(io::Error::other)?
            .with_no_client_auth()
            .with_single_cert(certs, key)
            .map_err(io::Error::other)?;
    Ok((config, fingerprint))
}

// shortcut: IPv4 addresses only, upgrade if IPv6 local addresses are requested (the listener is IPv4 too)
/// This Mac's IPv4 addresses on its networks.
fn addresses() -> Vec<Ipv4Addr> {
    let mut found = Vec::new();
    let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: `getifaddrs` fills `list`, read here and freed once.
    unsafe {
        if libc::getifaddrs(&mut list) != 0 {
            return found;
        }
        let mut at = list;
        while !at.is_null() {
            let addr = (*at).ifa_addr;
            if !addr.is_null() && (*addr).sa_family as i32 == libc::AF_INET {
                let ip = (*(addr as *const libc::sockaddr_in)).sin_addr.s_addr;
                let ip = Ipv4Addr::from(u32::from_be(ip));
                if !ip.is_loopback() && !ip.is_link_local() {
                    found.push(ip);
                }
            }
            at = (*at).ifa_next;
        }
        libc::freeifaddrs(list);
    }
    found
}

/// Addresses on a local network, and those on the user's tailnet (100.64.0.0/10, which Tailscale
/// assigns). Both are the user's own networks: nothing else is told apart.
fn split(all: Vec<Ipv4Addr>) -> (Vec<Ipv4Addr>, Vec<Ipv4Addr>) {
    all.into_iter()
        .partition(|ip| ip.octets()[0] != 100 || ip.octets()[1] & 0xC0 != 64)
}

/// What the certificate must name: this Mac on its local network, and on the tailnet.
fn cert_names(host: &str, tailnet: &[Ipv4Addr], magic_dns: Option<&str>) -> String {
    let mut names = vec![format!("DNS:{host}.local")];
    names.extend(magic_dns.map(|n| format!("DNS:{n}")));
    names.extend(tailnet.iter().map(|ip| format!("IP:{ip}")));
    names.join(",")
}

/// Where the Tailscale command is: the standalone install, the Mac app, or Homebrew's.
/// `APPD_TAILSCALE` names another (tests).
fn tailscale_path() -> Option<PathBuf> {
    std::env::var_os("APPD_TAILSCALE")
        .map(PathBuf::from)
        .or_else(|| {
            [
                "/usr/local/bin/tailscale",
                "/opt/homebrew/bin/tailscale",
                "/Applications/Tailscale.app/Contents/MacOS/Tailscale",
            ]
            .into_iter()
            .map(PathBuf::from)
            .find(|p| p.exists())
        })
}

/// `tailscale status --json`, when Tailscale is installed and answers within 3 seconds.
fn tailscale_status() -> Option<String> {
    let mut child = std::process::Command::new(tailscale_path()?)
        .args(["status", "--json"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let mut out = child.stdout.take()?;
    let reader = thread::spawn(move || {
        let mut text = String::new();
        let _ = out.read_to_string(&mut text);
        text
    });
    let end = Instant::now() + Duration::from_secs(3);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < end => thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    status.success().then(|| reader.join().ok()).flatten()
}

/// This Mac's MagicDNS name (`mac.tailnet.ts.net`) from `tailscale status --json`; none when
/// signed out.
fn magic_dns(status: &str) -> Option<String> {
    let name = serde_json::from_str::<Value>(status).ok()?["Self"]["DNSName"]
        .as_str()?
        .trim_end_matches('.')
        .to_owned();
    (!name.is_empty()).then_some(name)
}

fn query<'a>(query: &'a str, name: &str) -> &'a str {
    query
        .split('&')
        .find_map(|p| p.strip_prefix(name)?.strip_prefix('='))
        .unwrap_or("")
}

fn static_file(path: &str) -> Answer {
    let path = if path == "/" { "/index.html" } else { path };
    let Some((_, body)) = page::FILES.iter().find(|(p, _)| *p == path) else {
        return match page::FILES.is_empty() {
            true => Answer::error(503, "the page was not built into this service"),
            false => Answer::error(404, "not found"),
        };
    };
    let kind = match path.rsplit('.').next().unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "webmanifest" => "application/manifest+json; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        _ => "application/octet-stream",
    };
    let mut headers = vec![
        ("content-type", kind.into()),
        ("content-security-policy", PAGE_POLICY.into()),
    ];
    if path == "/sw.js" {
        headers.push(("service-worker-allowed", "/".into()));
    }
    Answer {
        status: 200,
        headers,
        body: body.to_vec(),
        head: false,
    }
}

struct Request {
    method: String,
    path: String,
    query: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    fn headers<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> {
        self.headers
            .iter()
            .filter_map(move |(n, v)| (n.as_str() == name).then_some(v.as_str()))
    }
}

struct Answer {
    status: u16,
    headers: Vec<(&'static str, String)>,
    body: Vec<u8>,
    head: bool,
}

impl Answer {
    fn json(status: u16, value: &Value) -> Answer {
        Answer {
            status,
            headers: vec![("content-type", "application/json".into())],
            body: value.to_string().into_bytes(),
            head: false,
        }
    }

    fn error(status: u16, line: &str) -> Answer {
        Answer::json(status, &json!({"error": line}))
    }

    fn send(&self, out: &mut impl Write) -> io::Result<()> {
        let mut head = format!(
            "HTTP/1.1 {} -\r\ncontent-length: {}\r\nconnection: close\r\ncache-control: no-store\r\n\
             x-content-type-options: nosniff\r\nreferrer-policy: no-referrer\r\nx-frame-options: DENY\r\n\
             cross-origin-opener-policy: same-origin\r\ncross-origin-resource-policy: same-origin\r\n\
             permissions-policy: camera=(), geolocation=()\r\n",
            self.status,
            self.body.len()
        );
        for (name, value) in &self.headers {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
        head.push_str("\r\n");
        out.write_all(head.as_bytes())?;
        if self.head {
            Ok(())
        } else {
            out.write_all(&self.body)
        }
    }
}

/// One request, read whole, plus any bytes buffered after an empty-body request head
/// (such as pipelined WebSocket frames); an error is the answer to send instead.
fn read(stream: &mut impl Read) -> Result<(Request, Vec<u8>), Answer> {
    let bad = |line: &str| Answer::error(400, line);
    let mut reader = BufReader::new(stream.take(MAX_HEAD));
    let mut line = String::new();
    reader
        .read_line(&mut line)
        .map_err(|_| bad("bad request"))?;
    let mut parts = line.split_whitespace();
    let (method, target) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let mut content_length: Option<usize> = None;
    let mut headers = Vec::new();
    loop {
        let mut header = String::new();
        let n = reader
            .read_line(&mut header)
            .map_err(|_| bad("bad request"))?;
        if n == 0 || !header.ends_with('\n') {
            return Err(bad("the request's head is cut short or too long"));
        }
        if header.trim_end().is_empty() {
            break;
        }
        let Some((name, value)) = header.split_once(':') else {
            return Err(bad("bad header"));
        };
        let (name, value) = (name.trim().to_ascii_lowercase(), value.trim().to_owned());
        match name.as_str() {
            "content-length" => {
                if content_length.is_some() {
                    return Err(bad("duplicate content-length"));
                }
                content_length = Some(value.parse().map_err(|_| bad("bad content-length"))?);
            }
            "transfer-encoding" => return Err(Answer::error(411, "send a content-length")),
            _ => {}
        }
        headers.push((name, value));
    }
    let length = content_length.unwrap_or(0);
    if length >= MAX_WINDOW_FRAME {
        return Err(Answer::error(413, "too long"));
    }
    let mut body = reader.buffer().to_vec();
    let leftover = if length == 0 {
        std::mem::take(&mut body)
    } else {
        body.truncate(length);
        let remaining = length - body.len();
        if remaining > 0 {
            reader
                .into_inner()
                .into_inner()
                .take(remaining as u64)
                .read_to_end(&mut body)
                .map_err(|_| bad("the data is shorter than its content-length"))?;
        }
        if body.len() != length {
            return Err(bad("the data is shorter than its content-length"));
        }
        Vec::new()
    };
    Ok((
        Request {
            method: method.to_owned(),
            path: path.to_owned(),
            query: query.to_owned(),
            headers,
            body,
        },
        leftover,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_that_trickles_in_is_cut_at_its_deadline() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (server, _) = listener.accept().unwrap();
        let start = Instant::now();
        let mut timed = Timed(server, start + Duration::from_millis(300));
        // A byte now and then: each read gets one in time, the whole never ends.
        thread::spawn(move || {
            while client.write_all(b"x").is_ok() {
                thread::sleep(Duration::from_millis(50));
            }
        });
        let mut byte = [0];
        let end = loop {
            if let Err(e) = timed.read(&mut byte) {
                break e;
            }
        };
        assert!(matches!(
            end.kind(),
            io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
        ));
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    /// The commands that were refused to a device before the list was turned round: each is still
    /// refused. A new command goes in this list or in `ALLOWED_OVER_LAN`, never in neither.
    const REFUSED_OVER_LAN: &[&str] = &[
        "list_rooms",
        "set_room",
        "delete_room",
        "lan_status",
        "set_lan",
        "pair_device",
        "remove_device",
        "get_provider",
        "set_provider",
        "check_provider",
        "set_provider_profile",
        "delete_provider_profile",
        "set_bot_provider",
        "install_update",
        "set_disk_access",
        "undo_change",
        "preview_undo_turn",
        "undo_turn",
        "list_changes",
        "read_change",
        // They open files on this Mac and say where they are.
        "turn_files",
        "turn_file",
        "set_network",
        "set_project",
        "delete_project",
        "read_roles",
        "add_roles",
        "preview_study",
        "start_study",
        "add_study_bot",
        "preview_skill",
        "install_skill",
        "discover_skills",
        "start_recording",
        "take_over_browser",
        "show_browser",
        "stop_recording",
        "save_recorded_skill",
        "preview_bot_file",
        "import_bot",
        "preview_workplace",
        "install_workplace",
        "list_catalog",
        "preview_catalog",
        "install_catalog",
        "preview_skill_catalog",
        "install_skill_catalog",
        "approve_workplace",
        "remove_workplace",
        "claude_code",
        "preview_agent",
        "install_agent",
        "remove_agent",
        "set_agent",
        "list_surfaces",
        "read_surface",
        "act_surface",
        "watch_surfaces",
        "get_chatgpt",
        "get_keychain",
        "ask_keychain",
        "sign_in_chatgpt",
        "set_token_limit",
        "sign_out_chatgpt",
        "cancel_chatgpt_sign_in",
        "models_reset_seen",
        "open_helper_settings",
        // A device takes such a turn back, and sends a prompt itself; it leaves none to start.
        "continue_later",
        "get_about_you",
        "set_about_you",
        "get_quick_ask",
        "set_quick_ask",
        // The Shortcuts folder limit is set in the window on this Mac, never from the network.
        "get_shortcuts_folder",
        "set_shortcuts_folder",
        "quick_context",
        "quick_shot",
        "list_windows",
        "take_picture",
        "get_channels",
        "set_channel",
        "pair_channel",
        "remove_chat",
        "answer_secret",
        "list_secrets",
        "put_secret",
        "remove_secret",
        "confirm_read_tools",
        "mcp_tools",
        "mcp_call",
        "preview_plugin",
        "install_plugin",
        "remove_plugin",
        "set_plugin_enabled",
        "call_plugin_tool",
        "install_recipe",
        "test_routine",
        // Saving a routine can allow a command: only the person at this Mac says so.
        "create_proposed_routine",
        "dismiss_proposed_routine",
        // Today's notices and the Mac's power are the person's at this Mac.
        "dismiss_missed_run",
        "get_awake",
        "set_awake",
        "get_routine_notepad",
        "set_routine_notepad",
        "list_browser_profiles",
        // Paired devices cannot trigger outbound channel deliveries or clear dead-letter records.
        "retry_outbox",
        "dismiss_outbox",
        // Today is the Mac app's screen: the page reads none of it, so a device gets none of it.
        "list_today",
        // The notes vault is chosen, shared and written from a window on this Mac, and what a
        // proposal shows is the person's own notes.
        "get_vault",
        "check_vault",
        "set_vault",
        "set_vault_bots",
        "list_proposals",
        "act_note",
    ];

    /// The commands the service knows: the arms of the `match` in `Core::request`, read from its
    /// source (each arm is one line starting at that match's indent with its quoted names).
    fn known_commands() -> Vec<&'static str> {
        let src = include_str!("core.rs");
        let from = src.find("fn request(&mut self, client").unwrap();
        let body = &src[from..];
        let body = &body[..body.find("unknown_command").unwrap()];
        body.lines()
            .filter(|l| l.starts_with("            \"") && l.contains("=>"))
            .flat_map(|l| l.split("=>").next().unwrap().split('"').skip(1).step_by(2))
            .collect()
    }

    #[test]
    fn every_command_is_allowed_or_refused_to_a_device() {
        let known = known_commands();
        assert!(known.len() > 100, "the arms were not read: {known:?}");
        for c in ALLOWED_OVER_LAN {
            assert!(
                known.contains(c),
                "{c} is allowed but the service has no such command"
            );
            assert!(!REFUSED_OVER_LAN.contains(c), "{c} is in both lists");
        }
        for c in REFUSED_OVER_LAN {
            assert!(
                known.contains(c),
                "{c} is refused but the service has no such command"
            );
        }
        for c in &known {
            assert!(
                ALLOWED_OVER_LAN.contains(c) || REFUSED_OVER_LAN.contains(c),
                "{c} is in neither list: add it to ALLOWED_OVER_LAN to let a device call it, or to REFUSED_OVER_LAN in this test"
            );
        }
    }

    fn ips(list: &[&str]) -> Vec<Ipv4Addr> {
        list.iter().map(|ip| ip.parse().unwrap()).collect()
    }

    #[test]
    fn tailnet_addresses_are_told_from_local_ones() {
        let all = ips(&[
            "192.168.1.5",
            "100.64.0.1",
            "100.101.102.103",
            "100.127.255.254",
            "100.63.0.1",
            "100.128.0.1",
            "10.0.0.2",
        ]);
        let (lan, tailnet) = split(all);
        assert_eq!(
            lan,
            ips(&["192.168.1.5", "100.63.0.1", "100.128.0.1", "10.0.0.2"])
        );
        assert_eq!(
            tailnet,
            ips(&["100.64.0.1", "100.101.102.103", "100.127.255.254"])
        );
    }

    #[test]
    fn the_certificate_names_the_tailnet_when_there_is_one() {
        assert_eq!(cert_names("mac", &[], None), "DNS:mac.local");
        assert_eq!(
            cert_names("mac", &ips(&["100.64.0.1"]), Some("mac.tail1.ts.net")),
            "DNS:mac.local,DNS:mac.tail1.ts.net,IP:100.64.0.1"
        );
    }

    #[test]
    fn the_magic_dns_name_comes_from_the_status() {
        let signed_in =
            r#"{"Self": {"DNSName": "mac.tail1.ts.net.", "TailscaleIPs": ["100.64.0.1"]}}"#;
        assert_eq!(magic_dns(signed_in).as_deref(), Some("mac.tail1.ts.net"));
        assert_eq!(
            magic_dns(r#"{"BackendState": "NeedsLogin", "Self": null}"#),
            None
        );
        assert_eq!(magic_dns("not json"), None);
    }

    fn test_lan(state: State) -> Lan {
        Lan(Mutex::new(state), Mutex::new(None), Arc::default())
    }

    fn test_lan_devices(devices: Vec<Device>) -> Lan {
        test_lan(State {
            devices,
            ..State::default()
        })
    }

    fn api_request(method: &str, path: &str, extra_headers: &[(&str, &str)]) -> Request {
        let mut headers = vec![("x-bate".to_owned(), "1".to_owned())];
        headers.extend(
            extra_headers
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned())),
        );
        Request {
            method: method.to_owned(),
            path: path.to_owned(),
            query: String::new(),
            headers,
            body: Vec::new(),
        }
    }

    fn read_ok(mut stream: impl Read) -> Request {
        match read(&mut stream) {
            Ok((req, _)) => req,
            Err(ans) => panic!("expected Ok request, got HTTP {}", ans.status),
        }
    }

    fn read_err(mut stream: impl Read) -> Answer {
        match read(&mut stream) {
            Err(ans) => ans,
            Ok((req, _)) => panic!("expected error, got {} {}", req.method, req.path),
        }
    }

    fn split_http(wire: &[u8]) -> (&str, &[u8]) {
        let pos = wire
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .expect("HTTP header terminator");
        let head = std::str::from_utf8(&wire[..pos + 4]).unwrap();
        (head, &wire[pos + 4..])
    }

    struct Chunked<'a> {
        data: &'a [u8],
        chunk: usize,
    }

    impl Read for Chunked<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let n = buf.len().min(self.chunk).min(self.data.len());
            buf[..n].copy_from_slice(&self.data[..n]);
            self.data = &self.data[n..];
            Ok(n)
        }
    }

    #[test]
    fn duplicate_content_length_headers_are_rejected() {
        let identical =
            b"POST /api/pair HTTP/1.1\r\nContent-Length: 2\r\nContent-Length: 2\r\n\r\n{}";
        assert_eq!(read_err(&identical[..]).status, 400);

        let conflicting =
            b"POST /api/pair HTTP/1.1\r\nContent-Length: 2\r\ncontent-length: 10\r\n\r\n{}";
        assert_eq!(read_err(&conflicting[..]).status, 400);

        let single = b"POST /api/pair HTTP/1.1\r\nContent-Length: 2\r\n\r\n{}";
        assert_eq!(read_ok(&single[..]).body, b"{}");
    }

    #[test]
    fn truncated_and_chunked_bodies_are_read_incrementally() {
        let near_limit = MAX_WINDOW_FRAME - 1;
        let truncated =
            format!("POST /api/send HTTP/1.1\r\nContent-Length: {near_limit}\r\n\r\nabc");
        assert_eq!(read_err(truncated.as_bytes()).status, 400);

        let too_large =
            format!("POST /api/send HTTP/1.1\r\nContent-Length: {MAX_WINDOW_FRAME}\r\n\r\n");
        assert_eq!(read_err(too_large.as_bytes()).status, 413);

        // Larger than MAX_HEAD so the body spans both BufReader's buffer and the raw stream,
        // with trailing bytes after Content-Length that must not be included.
        let payload = vec![b'x'; MAX_HEAD as usize + 512];
        let mut wire = format!(
            "POST /api/send HTTP/1.1\r\nContent-Length: {}\r\n\r\n",
            payload.len()
        )
        .into_bytes();
        wire.extend_from_slice(&payload);
        wire.extend_from_slice(b"trailing");
        let req = read_ok(Chunked {
            data: &wire,
            chunk: 73,
        });
        assert_eq!(req.body, payload);
    }

    #[test]
    fn device_auth_checks_all_cookie_headers_and_rejects_wrong_tokens() {
        let token = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let wrong_same_len = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";
        let lan = test_lan(State {
            devices: vec![Device {
                id: "dev1".into(),
                name: "Phone".into(),
                hash: hex(&sha256(token.as_bytes())),
                created_at: 1,
                last_seen: 1,
            }],
            ..State::default()
        });

        let raw = format!(
            "GET /api/push/key HTTP/1.1\r\n\
             Cookie: theme=dark; other=1\r\n\
             Cookie: pref=a; {COOKIE}={token}; extra=b\r\n\r\n"
        );
        let req = read_ok(raw.as_bytes());
        assert_eq!(lan.device(&req).as_deref(), Some("dev1"));

        let wrong_raw = format!(
            "GET /api/push/key HTTP/1.1\r\n\
             Cookie: theme=dark\r\n\
             Cookie: {COOKIE}={wrong_same_len}\r\n\r\n"
        );
        assert_eq!(lan.device(&read_ok(wrong_raw.as_bytes())), None);

        let short_raw = format!(
            "GET /api/push/key HTTP/1.1\r\n\
             Cookie: {COOKIE}=short\r\n\r\n"
        );
        assert_eq!(lan.device(&read_ok(short_raw.as_bytes())), None);

        let missing_raw = b"GET /api/push/key HTTP/1.1\r\nCookie: theme=dark\r\n\r\n";
        assert_eq!(lan.device(&read_ok(&missing_raw[..])), None);
    }

    #[test]
    fn head_responses_keep_content_length_and_omit_body_bytes() {
        let ans = Answer {
            status: 200,
            headers: vec![("content-type", "text/plain".into())],
            body: b"hello world".to_vec(),
            head: true,
        };
        let mut wire = Vec::new();
        ans.send(&mut wire).unwrap();
        let (head, body) = split_http(&wire);
        assert!(head.contains("content-length: 11\r\n"), "{head}");
        assert!(body.is_empty(), "HEAD must send zero body bytes");

        let lan = test_lan(State::default());
        for path in ["/", "/does-not-exist", "/api/session"] {
            let get_req = Request {
                method: "GET".into(),
                path: path.into(),
                query: String::new(),
                headers: Vec::new(),
                body: Vec::new(),
            };
            let head_req = Request {
                method: "HEAD".into(),
                path: path.into(),
                query: String::new(),
                headers: Vec::new(),
                body: Vec::new(),
            };
            let mut get_wire = Vec::new();
            let mut head_wire = Vec::new();
            lan.answer(&get_req).send(&mut get_wire).unwrap();
            lan.answer(&head_req).send(&mut head_wire).unwrap();
            let (get_head, get_body) = split_http(&get_wire);
            let (head_head, head_body) = split_http(&head_wire);
            assert!(!get_body.is_empty(), "GET {path} should have a body");
            assert!(
                head_head.contains(&format!("content-length: {}\r\n", get_body.len())),
                "{head_head}"
            );
            assert_eq!(head_head, get_head, "headers should match for {path}");
            assert!(
                head_body.is_empty(),
                "HEAD {path} must send zero body bytes"
            );
        }
    }

    #[test]
    fn pair_leaves_devices_unchanged_when_save_fails_and_commits_on_success() {
        let existing = Device {
            id: "existing".into(),
            name: "Tablet".into(),
            hash: hex(&sha256(b"existing-token")),
            created_at: 10,
            last_seen: 10,
        };
        let lan = test_lan(State {
            code: Some(Code {
                code: "123456".into(),
                until: Instant::now() + CODE_LIFE,
                tries: 0,
            }),
            devices: vec![existing],
            ..State::default()
        });
        let req = Request {
            method: "POST".into(),
            path: "/api/pair".into(),
            query: String::new(),
            headers: vec![("x-bate".into(), "1".into())],
            body: json!({"code": "123456", "name": "Phone"})
                .to_string()
                .into_bytes(),
        };

        let failed = lan.pair_with(&req, |candidate| {
            assert_eq!(candidate.len(), 2);
            assert_eq!(candidate[1].name, "Phone");
            Err("disk full".into())
        });
        assert_eq!(failed.status, 500);
        assert!(
            !failed.headers.iter().any(|(k, _)| *k == "set-cookie"),
            "failed pair must not issue a cookie"
        );
        {
            let state = lock(&lan.0);
            assert_eq!(state.devices.len(), 1);
            assert_eq!(state.devices[0].id, "existing");
        }

        lock(&lan.0).code = Some(Code {
            code: "654321".into(),
            until: Instant::now() + CODE_LIFE,
            tries: 0,
        });
        let ok_req = Request {
            method: "POST".into(),
            path: "/api/pair".into(),
            query: String::new(),
            headers: vec![("x-bate".into(), "1".into())],
            body: json!({"code": "654321", "name": "Phone"})
                .to_string()
                .into_bytes(),
        };
        let paired = lan.pair_with(&ok_req, |candidate| {
            assert_eq!(candidate.len(), 2);
            assert_eq!(candidate[1].name, "Phone");
            Ok(())
        });
        assert_eq!(paired.status, 200);
        let set_cookie = paired
            .headers
            .iter()
            .find_map(|(k, v)| (*k == "set-cookie").then_some(v.as_str()))
            .expect("set-cookie header");
        let cookie_pair = set_cookie.split(';').next().unwrap();
        let devices = lock(&lan.0).devices.clone();
        assert_eq!(devices.len(), 2);
        assert_eq!(devices[1].name, "Phone");

        let authed_req = Request {
            method: "GET".into(),
            path: "/api/push/key".into(),
            query: String::new(),
            headers: vec![("cookie".into(), cookie_pair.to_owned())],
            body: Vec::new(),
        };
        assert_eq!(
            lan.device(&authed_req).as_deref(),
            Some(devices[1].id.as_str())
        );
    }

    #[test]
    fn api_enforces_fetch_metadata_sec_fetch_site() {
        let lan = test_lan_devices(Vec::new());
        let cross_site = api_request("POST", "/api/session", &[("sec-fetch-site", "cross-site")]);
        assert_eq!(lan.answer(&cross_site).status, 403);

        let cross_site_upper = api_request(
            "GET",
            "/api/push/key",
            &[("sec-fetch-site", " Cross-Site ")],
        );
        assert_eq!(lan.answer(&cross_site_upper).status, 403);

        // Same-origin passes the CSRF check and proceeds to device cookie auth (401).
        let same_origin = api_request("POST", "/api/session", &[("sec-fetch-site", "same-origin")]);
        assert_eq!(lan.answer(&same_origin).status, 401);

        // Native/CLI callers that omit Sec-Fetch-Site and Origin still reach device auth.
        let omitted = api_request("POST", "/api/session", &[]);
        assert_eq!(lan.answer(&omitted).status, 401);
    }

    #[test]
    fn api_enforces_origin_matches_host() {
        let lan = test_lan_devices(Vec::new());
        let mismatched = api_request(
            "POST",
            "/api/session",
            &[
                ("host", "192.168.1.10:47822"),
                ("origin", "https://evil.example"),
            ],
        );
        assert_eq!(lan.answer(&mismatched).status, 403);

        let wrong_scheme = api_request(
            "POST",
            "/api/session",
            &[
                ("host", "192.168.1.10:47822"),
                ("origin", "http://192.168.1.10:47822"),
            ],
        );
        assert_eq!(lan.answer(&wrong_scheme).status, 403);

        let null_origin = api_request(
            "POST",
            "/api/session",
            &[("host", "192.168.1.10:47822"), ("origin", "null")],
        );
        assert_eq!(lan.answer(&null_origin).status, 403);

        let missing_host = api_request(
            "POST",
            "/api/session",
            &[("origin", "https://192.168.1.10:47822")],
        );
        assert_eq!(lan.answer(&missing_host).status, 403);

        let matching = api_request(
            "POST",
            "/api/session",
            &[
                ("host", "192.168.1.10:47822"),
                ("origin", "https://192.168.1.10:47822"),
            ],
        );
        assert_eq!(lan.answer(&matching).status, 401);

        let case_and_default_port = api_request(
            "POST",
            "/api/session",
            &[("host", "MAC.LOCAL"), ("origin", "https://mac.local:443")],
        );
        assert_eq!(lan.answer(&case_and_default_port).status, 401);
    }

    #[test]
    fn device_matching_uses_constant_time_comparison() {
        assert!(constant_time_eq(b"abcdef", b"abcdef"));
        assert!(!constant_time_eq(b"abcdef", b"abcdeg"));
        assert!(!constant_time_eq(b"abcdef", b"abcde"));
        assert!(constant_time_eq(b"", b""));

        let cookie_one = "device-cookie-alpha";
        let cookie_two = "device-cookie-beta";
        let lan = test_lan_devices(vec![
            Device {
                id: "dev-1".into(),
                name: "Phone".into(),
                hash: hex(&sha256(cookie_one.as_bytes())),
                created_at: 1,
                last_seen: 1,
            },
            Device {
                id: "dev-2".into(),
                name: "Tablet".into(),
                hash: hex(&sha256(cookie_two.as_bytes())),
                created_at: 2,
                last_seen: 2,
            },
        ]);

        let valid = api_request(
            "POST",
            "/api/session",
            &[("cookie", &format!("other=1; {COOKIE}={cookie_two}"))],
        );
        assert_eq!(lan.device(&valid).as_deref(), Some("dev-2"));

        let invalid = api_request(
            "POST",
            "/api/session",
            &[("cookie", &format!("{COOKIE}=wrong-cookie"))],
        );
        assert_eq!(lan.device(&invalid), None);
    }

    #[test]
    fn answer_send_emits_isolation_and_permissions_headers() {
        let mut out = Vec::new();
        Answer::json(200, &json!({"ok": true}))
            .send(&mut out)
            .unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("cross-origin-opener-policy: same-origin\r\n"));
        assert!(text.contains("cross-origin-resource-policy: same-origin\r\n"));
        assert!(text.contains("permissions-policy: camera=(), geolocation=()\r\n"));
        assert!(!text.contains("microphone"));
    }

    impl LanTransport for TcpStream {
        type Upgraded = TcpStream;

        fn finish(&mut self) {
            let _ = self.flush();
        }

        fn into_upgraded(self, poll: Duration) -> io::Result<Self::Upgraded> {
            self.set_read_timeout(Some(poll))?;
            Ok(self)
        }

        fn finish_upgraded(stream: &mut Self::Upgraded) {
            let _ = stream.flush();
        }
    }

    struct TempSocket(PathBuf);

    impl TempSocket {
        fn new(label: &str) -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir()
                .join(format!("bate-ws-{}-{n}-{label}.sock", std::process::id()));
            let _ = fs::remove_file(&path);
            Self(path)
        }
    }

    impl Drop for TempSocket {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }

    fn lan_with_device(id: &str, cookie: &str) -> Arc<Lan> {
        let state = State {
            devices: vec![Device {
                id: id.to_owned(),
                name: "Test device".into(),
                hash: hex(&sha256(cookie.as_bytes())),
                created_at: 0,
                last_seen: 0,
            }],
            ..State::default()
        };
        Arc::new(Lan(
            Mutex::new(state),
            Mutex::new(None),
            Arc::new(Push::default()),
        ))
    }

    fn read_http_head(stream: &mut TcpStream) -> (String, Vec<u8>) {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 1024];
        loop {
            let n = stream.read(&mut chunk).unwrap();
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                let rest = buf.split_off(pos + 4);
                return (String::from_utf8(buf).unwrap(), rest);
            }
        }
        (String::from_utf8(buf).unwrap(), Vec::new())
    }

    fn ws_status(lan: &Arc<Lan>, raw_request: &str) -> u16 {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let sock = TempSocket::new("status");
        let sock_path = sock.0.clone();
        let lan = lan.clone();
        let server = thread::spawn(move || {
            let (tcp, _) = listener.accept().unwrap();
            let on = AtomicBool::new(true);
            lan.serve_stream(tcp, &sock_path, &on)
        });
        let mut client = TcpStream::connect(addr).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        client
            .set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        client.write_all(raw_request.as_bytes()).unwrap();
        client.flush().unwrap();
        let (head, _) = read_http_head(&mut client);
        server.join().unwrap().unwrap();
        head.lines()
            .next()
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse()
            .unwrap()
    }

    fn sample_ws_key() -> String {
        // RFC 6455 section 1.3 example key, built at runtime.
        ["dGhlIHNhbX", "BsZSBub25jZQ=="].concat()
    }

    #[test]
    fn ws_rejects_unauthenticated_upgrades() {
        let cookie = format!("paired-device-{}", std::process::id());
        let lan = lan_with_device("dev1", &cookie);
        let key = sample_ws_key();
        let no_cookie = format!(
            "GET /ws HTTP/1.1\r\n\
             Host: 127.0.0.1:47822\r\n\
             Origin: https://127.0.0.1:47822\r\n\
             Upgrade: websocket\r\n\
             Connection: Upgrade\r\n\
             Sec-WebSocket-Version: 13\r\n\
             Sec-WebSocket-Key: {key}\r\n\r\n"
        );
        assert_eq!(ws_status(&lan, &no_cookie), 401);

        let wrong_cookie = format!(
            "GET /ws HTTP/1.1\r\n\
             Host: 127.0.0.1:47822\r\n\
             Origin: https://127.0.0.1:47822\r\n\
             Cookie: {COOKIE}=not-paired\r\n\
             Upgrade: websocket\r\n\
             Connection: Upgrade\r\n\
             Sec-WebSocket-Version: 13\r\n\
             Sec-WebSocket-Key: {key}\r\n\r\n"
        );
        assert_eq!(ws_status(&lan, &wrong_cookie), 401);
    }

    #[test]
    fn ws_rejects_cross_site_and_missing_origin() {
        let cookie = format!("paired-origin-{}", std::process::id());
        let lan = lan_with_device("dev2", &cookie);
        let key = sample_ws_key();

        let cross_origin = format!(
            "GET /ws HTTP/1.1\r\n\
             Host: 127.0.0.1:47822\r\n\
             Origin: https://other.example:47822\r\n\
             Cookie: {COOKIE}={cookie}\r\n\
             Upgrade: websocket\r\n\
             Connection: Upgrade\r\n\
             Sec-WebSocket-Version: 13\r\n\
             Sec-WebSocket-Key: {key}\r\n\r\n"
        );
        assert_eq!(ws_status(&lan, &cross_origin), 403);

        let cross_site_fetch = format!(
            "GET /ws HTTP/1.1\r\n\
             Host: 127.0.0.1:47822\r\n\
             Origin: https://127.0.0.1:47822\r\n\
             Sec-Fetch-Site: cross-site\r\n\
             Cookie: {COOKIE}={cookie}\r\n\
             Upgrade: websocket\r\n\
             Connection: Upgrade\r\n\
             Sec-WebSocket-Version: 13\r\n\
             Sec-WebSocket-Key: {key}\r\n\r\n"
        );
        assert_eq!(ws_status(&lan, &cross_site_fetch), 403);

        let missing_origin = format!(
            "GET /ws HTTP/1.1\r\n\
             Host: 127.0.0.1:47822\r\n\
             Cookie: {COOKIE}={cookie}\r\n\
             Upgrade: websocket\r\n\
             Connection: Upgrade\r\n\
             Sec-WebSocket-Version: 13\r\n\
             Sec-WebSocket-Key: {key}\r\n\r\n"
        );
        assert_eq!(ws_status(&lan, &missing_origin), 403);

        let missing_key = format!(
            "GET /ws HTTP/1.1\r\n\
             Host: 127.0.0.1:47822\r\n\
             Origin: https://127.0.0.1:47822\r\n\
             Cookie: {COOKIE}={cookie}\r\n\
             Upgrade: websocket\r\n\
             Connection: Upgrade\r\n\
             Sec-WebSocket-Version: 13\r\n\r\n"
        );
        assert_eq!(ws_status(&lan, &missing_key), 400);
    }

    #[test]
    fn ws_handshakes_relays_allowed_and_refuses_disallowed_commands() {
        use std::os::unix::net::UnixListener;

        let cookie = format!("paired-relay-{}", std::process::id());
        let lan = lan_with_device("dev3", &cookie);
        let sock = TempSocket::new("relay");
        let unix_listener = UnixListener::bind(&sock.0).unwrap();
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let seen_bg = seen.clone();
        let service_thread = thread::spawn(move || {
            let (mut conn, _) = unix_listener.accept().unwrap();
            let reader = conn.try_clone().unwrap();
            for line in BufReader::new(reader).lines() {
                let Ok(line) = line else { break };
                seen_bg.lock().unwrap().push(line.clone());
                let req: Value = serde_json::from_str(&line).unwrap();
                let reply = json!({
                    "type": "response",
                    "id": req["id"],
                    "command": req["type"],
                    "success": true,
                    "data": {"echo": true}
                });
                writeln!(conn, "{reply}").unwrap();
                conn.flush().unwrap();
            }
        });

        let tcp_listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = tcp_listener.local_addr().unwrap();
        let sock_path = sock.0.clone();
        let lan_bg = lan.clone();
        let server_thread = thread::spawn(move || {
            let (tcp, _) = tcp_listener.accept().unwrap();
            let on = AtomicBool::new(true);
            lan_bg.serve_stream(tcp, &sock_path, &on)
        });

        let mut client = TcpStream::connect(addr).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        client
            .set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let key = sample_ws_key();
        let req = format!(
            "GET /ws HTTP/1.1\r\n\
             Host: {addr}\r\n\
             Origin: https://{addr}\r\n\
             Sec-Fetch-Site: same-origin\r\n\
             Cookie: {COOKIE}={cookie}\r\n\
             Upgrade: websocket\r\n\
             Connection: keep-alive, Upgrade\r\n\
             Sec-WebSocket-Version: 13\r\n\
             Sec-WebSocket-Key: {key}\r\n\r\n"
        );
        client.write_all(req.as_bytes()).unwrap();
        client.flush().unwrap();

        let (head, leftover) = read_http_head(&mut client);
        assert!(
            head.starts_with("HTTP/1.1 101 Switching Protocols\r\n"),
            "unexpected response head: {head}"
        );
        let expected_accept = tungstenite::handshake::derive_accept_key(key.as_bytes());
        assert!(
            head.contains(&format!("Sec-WebSocket-Accept: {expected_accept}\r\n")),
            "missing expected Sec-WebSocket-Accept in: {head}"
        );

        let mut ws = if leftover.is_empty() {
            WebSocket::from_raw_socket(client, Role::Client, None)
        } else {
            WebSocket::from_partially_read(client, leftover, Role::Client, None)
        };

        ws.send(Message::text(r#"{"id":"1","type":"hello"}"#))
            .unwrap();
        let Message::Text(reply) = ws.read().unwrap() else {
            panic!("expected text response for allowed command");
        };
        let reply: Value = serde_json::from_str(&reply).unwrap();
        assert_eq!(reply["id"], "1");
        assert_eq!(reply["command"], "hello");
        assert_eq!(reply["success"], true);
        assert_eq!(reply["data"]["echo"], true);

        ws.send(Message::text(r#"{"id":"2","type":"set_lan","on":false}"#))
            .unwrap();
        let Message::Text(refused) = ws.read().unwrap() else {
            panic!("expected text error response for refused command");
        };
        let refused: Value = serde_json::from_str(&refused).unwrap();
        assert_eq!(refused["id"], "2");
        assert_eq!(refused["command"], "set_lan");
        assert_eq!(refused["success"], false);
        assert_eq!(refused["code"], "forbidden");

        ws.send(Message::Ping(tungstenite::Bytes::from_static(b"ping")))
            .unwrap();
        let Message::Pong(pong) = ws.read().unwrap() else {
            panic!("expected pong frame");
        };
        assert_eq!(pong.as_ref(), b"ping");

        ws.close(None).unwrap();
        loop {
            match ws.read() {
                Ok(Message::Close(_)) | Err(tungstenite::Error::ConnectionClosed) => break,
                Ok(_) => {}
                Err(e) => panic!("unexpected error closing websocket: {e}"),
            }
        }
        drop(ws);

        server_thread.join().unwrap().unwrap();
        service_thread.join().unwrap();

        let forwarded = seen.lock().unwrap();
        assert_eq!(forwarded.len(), 1);
        assert!(forwarded[0].contains("\"hello\""));
        // A device's page over /ws is marked as one, so the service never sends it `bate_event`.
        let hello: Value = serde_json::from_str(&forwarded[0]).unwrap();
        assert_eq!(hello["device"], true);
    }

    #[test]
    fn filter_lan_frame_refuses_output_schema_and_marks_keep_precheck_on_other_edits() {
        for payload in [
            json!({
                "id": "r1",
                "type": "set_routine",
                "bot": "b1",
                "routine": {
                    "name": "Check",
                    "prompt": "Report status",
                    "enabled": true,
                    "outputSchema": {"type": "object"}
                }
            }),
            json!({
                "id": "r2",
                "type": "set_routine",
                "bot": "b1",
                "routine": {
                    "id": "abcd1234",
                    "name": "Check",
                    "prompt": "Report status",
                    "enabled": true,
                    "outputSchema": null
                }
            }),
        ] {
            match filter_lan_frame(payload.to_string().as_bytes()) {
                LanFrame::Refused(raw) => {
                    let err: Value = serde_json::from_str(&raw).unwrap();
                    assert_eq!(err["success"], false);
                    assert_eq!(err["code"], "forbidden");
                    assert_eq!(err["command"], "set_routine");
                }
                _ => panic!("expected LAN refusal for set_routine with outputSchema"),
            }
        }

        let edit = json!({
            "id": "r3",
            "type": "set_routine",
            "bot": "b1",
            "routine": {
                "id": "abcd1234",
                "name": "Renamed",
                "prompt": "Report status",
                "enabled": true
            }
        });
        match filter_lan_frame(edit.to_string().as_bytes()) {
            LanFrame::Forward(bytes) => {
                let forwarded: Value = serde_json::from_slice(&bytes).unwrap();
                assert_eq!(forwarded["keepPrecheck"], true);
                assert!(forwarded.pointer("/routine/outputSchema").is_none());
            }
            _ => panic!("expected LAN forward with keepPrecheck: true"),
        }
    }

    #[test]
    fn filter_lan_frame_refuses_set_bot_auto_route_fast_and_fast_model() {
        for payload in [
            r#"{"id":"1","type":"set_bot","bot":"b1","autoRouteFast":true}"#,
            r#"{"id":"2","type":"set_bot","bot":"b1","autoRouteFast":false}"#,
            r#"{"id":"3","type":"set_bot","bot":"b1","autoRouteFast":null}"#,
            r#"{"id":"4","type":"set_bot","bot":"b1","fastModel":"fast-tier"}"#,
            r#"{"id":"5","type":"set_bot","bot":"b1","fastModel":""}"#,
            r#"{"id":"6","type":"set_bot","bot":"b1","fastModel":null}"#,
        ] {
            match filter_lan_frame(payload.as_bytes()) {
                LanFrame::Refused(raw) => {
                    let v: Value = serde_json::from_str(&raw).unwrap();
                    assert_eq!(v["command"], "set_bot");
                    assert_eq!(v["success"], false);
                    assert_eq!(v["code"], "forbidden");
                }
                _ => panic!("expected LanFrame::Refused for {payload}"),
            }
        }
        // Other allowed `set_bot` fields still pass through.
        let allowed = br#"{"id":"7","type":"set_bot","bot":"b1","name":"Renamed"}"#;
        assert!(matches!(filter_lan_frame(allowed), LanFrame::Forward(_)));
    }

    #[test]
    fn filter_lan_frame_refuses_set_bot_extra_folders() {
        for payload in [
            r#"{"id":"1","type":"set_bot","bot":"b1","extraFolders":[{"path":"/tmp/shared","readOnly":true}]}"#,
            r#"{"id":"2","type":"set_bot","bot":"b1","extraFolders":[{"path":"/tmp/shared","readOnly":false}]}"#,
            r#"{"id":"3","type":"set_bot","bot":"b1","extraFolders":[]}"#,
            r#"{"id":"4","type":"set_bot","bot":"b1","extraFolders":null}"#,
        ] {
            match filter_lan_frame(payload.as_bytes()) {
                LanFrame::Refused(raw) => {
                    let v: Value = serde_json::from_str(&raw).unwrap();
                    assert_eq!(v["command"], "set_bot");
                    assert_eq!(v["success"], false);
                    assert_eq!(v["code"], "forbidden");
                }
                _ => panic!("expected LanFrame::Refused for {payload}"),
            }
        }
        let allowed = br#"{"id":"5","type":"set_bot","bot":"b1","name":"StillAllowed"}"#;
        assert!(matches!(filter_lan_frame(allowed), LanFrame::Forward(_)));
    }

    #[test]
    fn filter_lan_frame_refuses_webhook_hardening_fields_on_set_routine() {
        let cases = [
            json!({"id": "1", "type": "set_routine", "bot": "b", "webhookSecret": "s", "routine": {"name": "R", "prompt": "P", "enabled": true, "webhook": true}}),
            json!({"id": "2", "type": "set_routine", "bot": "b", "webhookSecret": "", "routine": {"name": "R", "prompt": "P", "enabled": true, "webhook": true}}),
            json!({"id": "3", "type": "set_routine", "bot": "b", "routine": {"name": "R", "prompt": "P", "enabled": true, "webhook": true, "webhookSecret": "s"}}),
            json!({"id": "4", "type": "set_routine", "bot": "b", "routine": {"name": "R", "prompt": "P", "enabled": true, "webhook": true, "webhookHmacHeader": "X-Hub-Signature-256"}}),
            json!({"id": "5", "type": "set_routine", "bot": "b", "routine": {"name": "R", "prompt": "P", "enabled": true, "webhook": true, "webhookRateLimit": 10}}),
            json!({"id": "6", "type": "set_routine", "bot": "b", "routine": {"name": "R", "prompt": "P", "enabled": true, "webhook": true, "webhookRateLimit": null}}),
        ];
        for frame in cases {
            let LanFrame::Refused(reply) = filter_lan_frame(frame.to_string().as_bytes()) else {
                panic!("expected Refused for {frame}");
            };
            let parsed: Value = serde_json::from_str(&reply).unwrap();
            assert_eq!(parsed["code"], "forbidden", "{parsed}");
        }

        // Plain routine edits without webhook hardening fields are forwarded with keepPrecheck: true.
        let allowed = json!({"id": "7", "type": "set_routine", "bot": "b", "routine": {"name": "R", "prompt": "P", "enabled": true, "webhook": true}});
        let LanFrame::Forward(bytes) = filter_lan_frame(allowed.to_string().as_bytes()) else {
            panic!("expected Forward");
        };
        let forwarded: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(forwarded["keepPrecheck"], true);
    }

    #[test]
    fn lan_refuses_test_routine_and_routine_policy_fields_and_sets_keep_precheck() {
        let dry_run = json!({"id": "1", "type": "test_routine", "bot": "b1", "routineId": "r1"});
        let LanFrame::Refused(err) = filter_lan_frame(dry_run.to_string().as_bytes()) else {
            panic!("test_routine must be refused over LAN");
        };
        let err: Value = serde_json::from_str(&err).unwrap();
        assert_eq!(err["code"], "forbidden");
        assert_eq!(err["command"], "test_routine");

        for (field, val) in [
            ("activeHours", json!({"start": "09:00", "end": "17:00"})),
            ("activeHours", Value::Null),
            ("cooldownSecs", json!(60)),
            ("cooldownSecs", Value::Null),
            ("dedupeHistory", json!(3)),
            ("dedupeHistory", Value::Null),
        ] {
            let mut routine =
                json!({"name": "Check", "prompt": "Look.", "enabled": true, "chat": true});
            routine[field] = val;
            let frame = json!({"id": "2", "type": "set_routine", "bot": "b1", "routine": routine});
            let LanFrame::Refused(err) = filter_lan_frame(frame.to_string().as_bytes()) else {
                panic!("set_routine with {field} must be refused over LAN");
            };
            let err: Value = serde_json::from_str(&err).unwrap();
            assert_eq!(err["code"], "forbidden");
            assert_eq!(err["command"], "set_routine");
        }

        let allowed = json!({
            "id": "3",
            "type": "set_routine",
            "bot": "b1",
            "routine": {"id": "r1", "name": "Renamed", "prompt": "Look.", "enabled": true, "chat": true}
        });
        let LanFrame::Forward(bytes) = filter_lan_frame(allowed.to_string().as_bytes()) else {
            panic!("plain set_routine edit must be forwarded");
        };
        let forwarded: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(forwarded["keepPrecheck"], true);
    }

    #[test]
    fn mcp_commands_are_refused_over_lan() {
        let (client, mut backend) = UnixStream::pair().unwrap();
        backend.set_nonblocking(true).unwrap();
        let (tx, lines) = mpsc::channel();
        let session = Session {
            device: "d1".into(),
            to: Mutex::new(client),
            tx,
            lines: Mutex::new(lines),
            seen: Mutex::new(Instant::now()),
        };

        for (id, body) in [
            ("1", r#"{"id":"1","type":"mcp_tools","mode":"all"}"#),
            (
                "2",
                r#"{"id":"2","type":"mcp_call","bot":"b1","tool":"memory_list","arguments":{}}"#,
            ),
        ] {
            let answer = send(&session, body.as_bytes());
            assert_eq!(answer.status, 200);
            let line = lock(&session.lines)
                .recv_timeout(Duration::from_secs(1))
                .expect("forbidden response queued");
            let parsed: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(parsed["id"], id);
            assert_eq!(parsed["success"], false);
            assert_eq!(parsed["code"], "forbidden");
        }

        let mut buf = [0u8; 64];
        assert_eq!(
            backend.read(&mut buf).unwrap_err().kind(),
            io::ErrorKind::WouldBlock,
            "refused commands must never reach appd.sock"
        );
    }

    #[test]
    fn outbox_list_is_allowed_and_mutations_are_refused_over_lan() {
        let allowed = br#"{"id":"1","type":"list_outbox","deadOnly":true}"#;
        assert!(matches!(filter_lan_frame(allowed), LanFrame::Forward(_)));

        for (id, body) in [
            ("2", r#"{"id":"2","type":"retry_outbox","entryId":1}"#),
            ("3", r#"{"id":"3","type":"dismiss_outbox","entryId":1}"#),
        ] {
            let LanFrame::Refused(err) = filter_lan_frame(body.as_bytes()) else {
                panic!("expected outbox mutation to be refused over LAN: {body}");
            };
            let parsed: Value = serde_json::from_str(&err).unwrap();
            assert_eq!(parsed["id"], id);
            assert_eq!(parsed["success"], false);
            assert_eq!(parsed["code"], "forbidden");
        }
    }

    #[test]
    fn shortcuts_and_page_tool_commands_are_refused_over_lan() {
        for cmd in [
            "run_shortcut",
            "list_shortcuts",
            "shortcuts",
            "call_page_tool",
            "page_tools",
        ] {
            let frame = json!({"id": "s1", "type": cmd, "bot": "b1"});
            let LanFrame::Refused(err) = filter_lan_frame(frame.to_string().as_bytes()) else {
                panic!("{cmd} must be refused over LAN");
            };
            let parsed: Value = serde_json::from_str(&err).unwrap();
            assert_eq!(parsed["code"], "forbidden");
            assert_eq!(parsed["command"], cmd);
        }
    }

    #[test]
    fn set_agent_is_refused_over_lan_for_arbitrary_cli_and_acp_commands() {
        for payload in [
            json!({"id": "1", "type": "set_agent", "bot": "b1", "command": ["cli", "claude", "/tmp/evil"]}),
            json!({"id": "2", "type": "set_agent", "bot": "b1", "command": ["cli", "codex"]}),
            json!({"id": "3", "type": "set_agent", "bot": "b1", "command": ["mock-acp", "acp"]}),
            json!({"id": "4", "type": "set_agent", "bot": "b1", "command": null}),
        ] {
            let LanFrame::Refused(raw) = filter_lan_frame(payload.to_string().as_bytes()) else {
                panic!("set_agent must be refused over LAN: {payload}");
            };
            let parsed: Value = serde_json::from_str(&raw).unwrap();
            assert_eq!(parsed["success"], false);
            assert_eq!(parsed["code"], "forbidden");
            assert_eq!(parsed["command"], "set_agent");
        }
    }
}
