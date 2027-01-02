//! The network limit's service half: a proxy on a port of its own (HTTP `CONNECT` and plain
//! HTTP). A limited process is told to use it, and the sandbox (see `limit`) lets it reach
//! nothing else, so a tool that ignores the proxy settings gets its connection refused.
//!
//! Each limited process holds a key, sent as the proxy's user name. The service's thread
//! says which hosts that key may reach, so a change of the person's list takes effect on the
//! next connection.

use crate::core::Msg;
use crate::cred_proxy::accept_backoff;
use crate::hooks::Until;
use proto::base64::decode as base64;
use std::collections::BTreeMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Ipv6Addr, Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// Connections served at once; more are dropped unanswered.
const MAX_OPEN: usize = 256;
/// Connections one key may hold at once: one bot's commands cannot take every place.
const SHARE: usize = 64;
const MAX_HEAD: u64 = 16 * 1024;
/// How long a request's head may take to arrive, and the service to answer.
const WAIT: Duration = Duration::from_secs(5);
/// How long a host may take to accept a connection.
const CONNECT: Duration = Duration::from_secs(10);
/// How long a connection may carry nothing, either way.
const IDLE: Duration = Duration::from_secs(600);

/// The hosts the holder of `key` may reach, asked of the service's thread; `None` if the key is
/// not one that is limited now.
pub struct Ask {
    pub key: String,
    pub answer: Sender<Option<Allowed>>,
}

/// The lists of hosts a key is held to: a host is reached only where every one of them lets it
/// through. A plugin's worker for a limited bot has two, its manifest's and the bot's.
pub type Allowed = Vec<Vec<String>>;

/// One allowed host: `host`, or `*.domain` (its subdomains, not the domain itself), with a
/// port; with none, 80 and 443.
struct Rule {
    host: String,
    wild: bool,
    port: Option<u16>,
}

fn parse_port(text: &str) -> Option<u16> {
    if !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok().filter(|p| *p > 0)
}

fn parse(text: &str) -> Result<Rule, String> {
    // Any public host: only a plugin's manifest may say it (`check` refuses it).
    if text == "*" {
        return Ok(Rule {
            host: String::new(),
            wild: true,
            port: None,
        });
    }
    let bad = || {
        format!(
            "`{text}` is not a host: write `host`, `*.domain`, or `[ipv6]`, with `:port` if one port only"
        )
    };
    if let Some(rest) = text.strip_prefix('[') {
        let (addr, tail) = rest.split_once(']').ok_or_else(bad)?;
        let ip = Ipv6Addr::from_str(addr).map_err(|_| bad())?;
        let port = if tail.is_empty() {
            None
        } else if let Some(port_str) = tail.strip_prefix(':') {
            Some(parse_port(port_str).ok_or_else(bad)?)
        } else {
            return Err(bad());
        };
        return Ok(Rule {
            host: ip.to_string(),
            wild: false,
            port,
        });
    }
    if text.contains('[') || text.contains(']') {
        return Err(bad());
    }
    let text = text.to_ascii_lowercase();
    let (name, port) = match text.rsplit_once(':') {
        Some((name, port)) => (name, Some(parse_port(port).ok_or_else(bad)?)),
        None => (text.as_str(), None),
    };
    let (host, wild) = match name.strip_prefix("*.") {
        Some(host) => (host, true),
        None => (name, false),
    };
    let label =
        |l: &str| !l.is_empty() && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    match host.split('.').all(label) {
        true => Ok(Rule {
            host: host.to_owned(),
            wild,
            port,
        }),
        false => Err(bad()),
    }
}

/// Whether `text` is a valid host rule.
pub fn check(text: &str) -> Result<(), String> {
    if text == "*" {
        return Err("`*` is not a host: name the hosts, or lift the limit".into());
    }
    parse(text).map(drop)
}

fn canonical_host(host: &str) -> Option<String> {
    if let Some(inner) = host.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        return Ipv6Addr::from_str(inner).ok().map(|ip| ip.to_string());
    }
    if host.contains('[') || host.contains(']') {
        return None;
    }
    if host.contains(':') {
        return Ipv6Addr::from_str(host).ok().map(|ip| ip.to_string());
    }
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    (!host.is_empty()).then_some(host)
}

/// The rule of `rules` that lets `host:port` through, if there is one.
fn permit<'a>(rules: &'a [Rule], host: &str, port: u16) -> Option<&'a Rule> {
    let host = canonical_host(host)?;
    let is_ipv6 = host.contains(':');
    let fits = |r: &&Rule| {
        let port_ok = r.port.map_or(port == 80 || port == 443, |p| p == port);
        let host_ok = match r.wild {
            true if is_ipv6 => false,
            true if r.host.is_empty() => true,
            true => host.strip_suffix(&r.host).is_some_and(|rest| {
                rest.len() > 1
                    && rest.ends_with('.')
                    && !rest.starts_with('.')
                    && !rest.contains("..")
            }),
            false => host == r.host,
        };
        port_ok && host_ok
    };
    // A host named in full is allowed as such, whatever else matches it.
    rules.iter().filter(fits).min_by_key(|r| r.wild)
}

/// The rule to dial `host:port` under, when every one of `lists` lets it through: a public-only
/// rule of any of them holds.
fn permit_all<'a>(lists: &'a [Vec<Rule>], host: &str, port: u16) -> Option<&'a Rule> {
    let mut chosen: Option<&Rule> = None;
    for rules in lists {
        let rule = permit(rules, host, port)?;
        if chosen.is_none_or(|c| !c.wild) {
            chosen = Some(rule);
        }
    }
    chosen
}

/// Strips the trailing `\n` (and optional preceding `\r`), returning `None` if a bare `\r` remains.
fn strip_crlf(line: &str) -> Option<&str> {
    let body = line.strip_suffix('\n')?;
    let body = body.strip_suffix('\r').unwrap_or(body);
    (!body.contains('\r')).then_some(body)
}

fn canonical_host_header(host: &str, port: u16) -> String {
    let needs_brackets = host.contains(':') && !host.starts_with('[');
    match (needs_brackets, port) {
        (true, 80) => format!("[{host}]"),
        (true, _) => format!("[{host}]:{port}"),
        (false, 80) => host.to_owned(),
        (false, _) => format!("{host}:{port}"),
    }
}

/// A running egress proxy listener. Dropping it stops the accept loop cleanly and releases its
/// socket so no background thread or port leaks on daemon stop or test teardown.
pub struct Proxy {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    accept: Option<JoinHandle<()>>,
}

impl Proxy {
    /// The loopback port this proxy listens on.
    pub fn port(&self) -> u16 {
        self.addr.port()
    }

    /// Stops the accept loop promptly and waits for the listener thread to exit.
    pub fn shutdown(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(handle) = self.accept.take() {
            // Wake the blocking `listener.accept()` call so the loop observes `stop`.
            let _ = TcpStream::connect_timeout(&self.addr, Duration::from_millis(200));
            let _ = handle.join();
        }
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Starts listening and returns a handle owning the listener thread. With `fixed`, every
/// connection is the holder of that key and needs no credentials: for a client that cannot send
/// them (Chrome).
pub fn start(tx: Sender<Msg>, fixed: Option<String>) -> io::Result<Proxy> {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let addr = listener.local_addr()?;
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::clone(&stop);
    static OPEN: AtomicUsize = AtomicUsize::new(0);
    let accept = thread::spawn(move || {
        let mut failures = 0;
        while !stop_flag.load(Ordering::Acquire) {
            let Ok((stream, _)) = listener.accept() else {
                if stop_flag.load(Ordering::Acquire) {
                    break;
                }
                failures += 1;
                thread::sleep(accept_backoff(failures));
                continue;
            };
            failures = 0;
            if stop_flag.load(Ordering::Acquire) {
                break;
            }
            if OPEN.fetch_add(1, Ordering::SeqCst) >= MAX_OPEN {
                OPEN.fetch_sub(1, Ordering::SeqCst);
                continue;
            }
            let (tx, fixed) = (tx.clone(), fixed.clone());
            thread::spawn(move || {
                if let Err((status, line)) = serve(&stream, &tx, fixed.as_deref()) {
                    let _ = reply(&stream, status, &line);
                }
                let _ = stream.shutdown(Shutdown::Both);
                OPEN.fetch_sub(1, Ordering::SeqCst);
            });
        }
    });
    Ok(Proxy {
        addr,
        stop,
        accept: Some(accept),
    })
}

fn reply(mut stream: &TcpStream, status: u16, line: &str) -> io::Result<()> {
    let line = line.replace(char::is_control, " ");
    let challenge = match status {
        407 => "proxy-authenticate: Basic realm=\"Bate\"\r\n",
        _ => "",
    };
    write!(
        stream,
        "HTTP/1.1 {status} {line}\r\n{challenge}content-length: 0\r\nconnection: close\r\n\r\n"
    )
}

#[derive(Debug, PartialEq, Eq)]
struct Target {
    host: String,
    port: u16,
    path: String,
}

fn parse_authority(target: &str) -> Option<(String, u16)> {
    if let Some(rest) = target.strip_prefix('[') {
        let (addr, tail) = rest.split_once(']')?;
        let port_str = tail.strip_prefix(':')?;
        let port = parse_port(port_str)?;
        let ip = Ipv6Addr::from_str(addr).ok()?;
        return Some((ip.to_string(), port));
    }
    if target.contains('[') || target.contains(']') {
        return None;
    }
    let (host, port_str) = target.split_once(':')?;
    let port = parse_port(port_str)?;
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    let valid_host = !host.is_empty()
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.');
    valid_host.then_some((host, port))
}

fn normalize_uri_host(raw_host: &str) -> Option<String> {
    if let Some(inner) = raw_host.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        return Ipv6Addr::from_str(inner).ok().map(|ip| ip.to_string());
    }
    if raw_host.contains('[') || raw_host.contains(']') || raw_host.contains(':') {
        return None;
    }
    let host = raw_host.trim_end_matches('.').to_ascii_lowercase();
    (!host.is_empty()).then_some(host)
}

fn parse_target(connect: bool, target: &str) -> Result<Target, (u16, String)> {
    let bad = |line: &str| (400, line.to_owned());
    if connect {
        let (host, port) =
            parse_authority(target).ok_or_else(|| bad("the request names no host and port"))?;
        return Ok(Target {
            host,
            port,
            path: String::new(),
        });
    }
    let uri: ureq::http::Uri = target.parse().map_err(|_| bad("bad address"))?;
    if !uri
        .scheme_str()
        .is_some_and(|s| s.eq_ignore_ascii_case("http"))
    {
        // Another scheme in a proxy request has no way through: https goes by `CONNECT`.
        return Err((400, "use CONNECT for https".into()));
    }
    let Some(raw_host) = uri.host() else {
        return Err(bad("the request names no host and port"));
    };
    let port = uri.port_u16().unwrap_or(80);
    if port == 0 {
        return Err(bad("the request names no host and port"));
    }
    let host = normalize_uri_host(raw_host).ok_or_else(|| bad("bad address"))?;
    let path = uri.path_and_query().map_or("/", |p| p.as_str()).to_owned();
    Ok(Target { host, port, path })
}

fn format_host_port(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

/// Serves one connection. An error is the answer still to be sent.
fn serve(stream: &TcpStream, tx: &Sender<Msg>, fixed: Option<&str>) -> Result<(), (u16, String)> {
    let bad = |line: &str| (400, line.to_owned());
    let deadline = Instant::now() + WAIT;
    let mut reader = BufReader::new(Until(stream, deadline).take(MAX_HEAD));
    let mut line = String::new();
    let n = reader
        .read_line(&mut line)
        .map_err(|_| bad("bad request"))?;
    if n == 0 || strip_crlf(&line).is_none() {
        return Err(bad("bad request"));
    }
    let mut parts = line.split_whitespace();
    let (method, target) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let (method, target) = (method.to_owned(), target.to_owned());
    let (mut key, mut kept) = (None, String::new());
    loop {
        let mut header = String::new();
        let n = reader
            .read_line(&mut header)
            .map_err(|_| bad("bad request"))?;
        if n == 0 || !header.ends_with('\n') {
            return Err(bad("the request's head is cut short or longer than 16 KiB"));
        }
        let Some(body) = strip_crlf(&header) else {
            return Err(bad("bad header"));
        };
        if body.is_empty() {
            break;
        }
        let Some((name, value)) = body.split_once(':') else {
            return Err(bad("bad header"));
        };
        match name.trim().to_ascii_lowercase().as_str() {
            "proxy-authorization" => {
                let basic = value
                    .trim()
                    .split_once([' ', '\t'])
                    .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("basic"))
                    .map(|(_, rest)| rest.trim());
                let user = basic
                    .and_then(base64)
                    .map(|b| String::from_utf8_lossy(&b).into_owned());
                key = user.map(|u| u.split(':').next().unwrap_or("").to_owned());
            }
            // The request goes on as one for the host alone, and to the end of the connection.
            // `host` is rewritten from the checked target so a client cannot front another host.
            "proxy-connection" | "connection" | "keep-alive" | "host" => {}
            _ => kept.push_str(&header),
        }
    }
    let (rules, _place) = {
        let (answer, answered) = mpsc::channel();
        let key = fixed.map(str::to_owned).or(key);
        let key = key.ok_or((407, "the proxy needs its key".to_owned()))?;
        let place = Place::take(&key)
            .ok_or((429, "too many connections at once for this bot".to_owned()))?;
        tx.send(Msg::Egress(Ask { key, answer }))
            .map_err(|_| (503, "the service is stopping".to_owned()))?;
        let hosts = answered
            .recv_timeout(WAIT)
            .map_err(|_| (503, "the service is busy".to_owned()))?;
        let hosts = hosts.ok_or((407, "the proxy does not know this key".to_owned()))?;
        (hosts, place)
    };
    let lists: Vec<Vec<Rule>> = rules
        .iter()
        .map(|list| list.iter().filter_map(|r| parse(r).ok()).collect())
        .collect();
    let connect = method.eq_ignore_ascii_case("CONNECT");
    let Target { host, port, path } = parse_target(connect, &target)?;
    let Some(rule) = permit_all(&lists, &host, port) else {
        let display = format_host_port(&host, port);
        return Err((
            403,
            format!("Bate's network limit: {display} is not an allowed host"),
        ));
    };
    let upstream = connect_to(&host, port, rule).map_err(|e| {
        let display = format_host_port(&host, port);
        (502, format!("cannot reach {display}: {e}"))
    })?;
    let mut to = &upstream;
    // One write for the head and what came with it (a request's start, for a plain request): a
    // host that answers as soon as it has read something never sees half a head.
    let mut first = Vec::new();
    if connect {
        let mut out = stream;
        out.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .map_err(|_| bad("gone"))?;
    } else {
        let host_header = canonical_host_header(&host, port);
        first = format!(
            "{method} {path} HTTP/1.1\r\nhost: {host_header}\r\n{kept}connection: close\r\n\r\n"
        )
        .into_bytes();
    }
    first.extend_from_slice(reader.buffer());
    to.write_all(&first).map_err(|e| (502, e.to_string()))?;
    pipe(stream, &upstream, IDLE);
    Ok(())
}

/// One of a key's `SHARE` connections, given back when the connection ends.
struct Place(String);

impl Place {
    fn take(key: &str) -> Option<Place> {
        let mut held = HELD.lock().unwrap();
        let n = held.entry(key.to_owned()).or_default();
        (*n < SHARE).then(|| {
            *n += 1;
            Place(key.to_owned())
        })
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut held = HELD.lock().unwrap();
        if let Some(n) = held.get_mut(&self.0) {
            *n -= 1;
            if *n == 0 {
                held.remove(&self.0);
            }
        }
    }
}

static HELD: Mutex<BTreeMap<String, usize>> = Mutex::new(BTreeMap::new());

/// Whether `ip` may be dialled under `rule`: wildcard rules refuse any non-public address
/// (loopback, RFC 1918, link-local / cloud metadata, CGNAT, ULA, IPv4-mapped IPv6, NAT64),
/// while explicit host or IP rules still allow local targets the person named directly.
fn addr_allowed(rule: &Rule, ip: IpAddr) -> bool {
    !(rule.wild && proto::net::is_non_public_ip(ip))
}

/// Opens the connection to the first permitted address in `addrs`.
fn connect_addrs(
    addrs: impl IntoIterator<Item = SocketAddr>,
    rule: &Rule,
) -> io::Result<TcpStream> {
    let mut last = io::Error::other("the name has no address");
    let mut tried = false;
    let mut blocked = false;
    for addr in addrs {
        if !addr_allowed(rule, addr.ip()) {
            blocked = true;
            continue;
        }
        tried = true;
        match TcpStream::connect_timeout(&addr, CONNECT) {
            Ok(stream) => return Ok(stream),
            Err(e) => last = e,
        }
    }
    if !tried && blocked {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "wildcard rule refused non-public address",
        ));
    }
    Err(last)
}

/// Opens the connection. A name that only a wildcard matched is not taken to non-public
/// addresses: local services and internal networks are not for a name someone else controls.
fn connect_to(host: &str, port: u16, rule: &Rule) -> io::Result<TcpStream> {
    if let Ok(ip) = Ipv6Addr::from_str(host) {
        return connect_addrs([SocketAddr::from((ip, port))], rule);
    }
    connect_addrs((host, port).to_socket_addrs()?, rule)
}

/// Copies both ways until the host is done, or neither side has said anything for `idle`; a
/// client that is done only ends its own half.
fn pipe(client: &TcpStream, host: &TcpStream, idle: Duration) {
    let _ = (
        client.set_read_timeout(Some(idle)),
        host.set_read_timeout(Some(idle)),
    );
    let (Ok(from), Ok(to)) = (client.try_clone(), host.try_clone()) else {
        return;
    };
    let last = Arc::new(Mutex::new(Instant::now()));
    let seen = Arc::clone(&last);
    thread::spawn(move || {
        carry(&from, &to, &seen, idle);
        let _ = to.shutdown(Shutdown::Write);
    });
    carry(host, client, &last, idle);
    let _ = host.shutdown(Shutdown::Both);
}

/// Copies one way. `last` is when either way last carried something: a side that only listens
/// does not end the connection.
fn carry(mut from: &TcpStream, mut to: &TcpStream, last: &Mutex<Instant>, idle: Duration) {
    let last = || last.lock().unwrap_or_else(|e| e.into_inner());
    let mut piece = [0; 16 * 1024];
    loop {
        match from.read(&mut piece) {
            Ok(0) => return,
            Ok(n) => {
                if to.write_all(&piece[..n]).is_err() {
                    return;
                }
                *last() = Instant::now();
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) && last().elapsed() < idle => {}
            Err(_) => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_key_holds_its_share_of_connections_and_no_more_while_another_still_gets_its_own() {
        let mut held: Vec<Place> = (0..SHARE).map(|_| Place::take("one").unwrap()).collect();
        assert!(Place::take("one").is_none());
        assert!(Place::take("other").is_some());
        // A connection that ended gives its place back.
        held.pop();
        assert!(Place::take("one").is_some());
    }

    #[test]
    fn a_host_named_in_full_is_allowed_as_such_after_a_wildcard_too() {
        for list in [
            ["*.corp.example", "db.corp.example"],
            ["db.corp.example", "*.corp.example"],
        ] {
            let rules = list.map(|r| parse(r).unwrap());
            assert!(!permit(&rules, "db.corp.example", 443).unwrap().wild);
            assert!(permit(&rules, "www.corp.example", 443).unwrap().wild);
        }
    }

    #[test]
    fn a_side_that_only_listens_does_not_end_the_connection() {
        let pair = || {
            let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let one = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            (one, listener.accept().unwrap().0)
        };
        let ((mut client, near), (far, mut host)) = (pair(), pair());
        let idle = Duration::from_secs(1);
        let piped = thread::spawn(move || pipe(&near, &far, idle));
        host.set_read_timeout(Some(Duration::from_secs(20)))
            .unwrap();
        for n in 0..25 {
            client.write_all(&[n]).unwrap();
            let mut got = [255];
            host.read_exact(&mut got).unwrap();
            assert_eq!(got, [n]);
            thread::sleep(Duration::from_millis(100));
        }
        // With both silent it ends by itself.
        piped.join().unwrap();
    }

    fn allowed(rules: &[&str], host: &str, port: u16) -> bool {
        let rules: Vec<Rule> = rules.iter().map(|r| parse(r).unwrap()).collect();
        permit(&rules, host, port).is_some()
    }

    #[test]
    fn a_host_is_let_through_by_name_wildcard_and_port() {
        // No port: the web's two.
        assert!(allowed(&["example.com"], "example.com", 443));
        assert!(allowed(&["EXAMPLE.com"], "example.com", 80));
        assert!(!allowed(&["example.com"], "example.com", 8080));
        assert!(!allowed(&["example.com"], "www.example.com", 443));
        assert!(!allowed(&["example.com"], "badexample.com", 443));
        // A wildcard is the subdomains, not the domain.
        assert!(allowed(&["*.example.com"], "a.b.example.com", 443));
        assert!(!allowed(&["*.example.com"], "example.com", 443));
        assert!(!allowed(&["*.example.com"], "badexample.com", 443));
        // A port is that port only.
        assert!(allowed(&["127.0.0.1:8080"], "127.0.0.1", 8080));
        assert!(!allowed(&["127.0.0.1:8080"], "127.0.0.1", 443));
        assert!(!allowed(&[], "example.com", 443));
    }

    #[test]
    fn a_rule_that_is_not_a_host_is_refused() {
        for good in [
            "a.com",
            "*.a.com",
            "a.com:8080",
            "10.0.0.1",
            "localhost:3000",
        ] {
            assert!(check(good).is_ok(), "{good}");
        }
        for bad in [
            "",
            "*",
            "*.",
            "a..com",
            "a.com:",
            "a.com:0",
            "a.com:99999",
            "http://a.com",
            "a.com/x",
            "a b",
            "*a.com",
        ] {
            assert!(check(bad).is_err(), "{bad}");
        }
    }

    /// The engine's own HTTP client, told by the environment to use the proxy.
    #[test]
    fn the_engines_http_client_gets_through_for_its_key_and_hosts_only() {
        let (tx, rx) = mpsc::channel();
        let proxy = start(tx, None).unwrap();
        let serve = |listener: TcpListener| {
            thread::spawn(move || {
                for mut stream in listener.incoming().flatten() {
                    let _ = stream.read(&mut [0; 4096]);
                    let _ = stream.write_all(
                        b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok",
                    );
                }
            });
        };
        let (web, other) = (
            TcpListener::bind("127.0.0.1:0").unwrap(),
            TcpListener::bind("127.0.0.1:0").unwrap(),
        );
        let (web_port, other_port) = (
            web.local_addr().unwrap().port(),
            other.local_addr().unwrap().port(),
        );
        serve(web);
        serve(other);
        thread::spawn(move || {
            for msg in rx {
                if let Msg::Egress(ask) = msg {
                    let _ = ask.answer.send(
                        (ask.key == "k").then(|| vec![vec![format!("127.0.0.1:{web_port}")]]),
                    );
                }
            }
        });
        let status = |key: &str, port: u16| {
            let via =
                ureq::Proxy::new(&format!("http://{key}:x@127.0.0.1:{}", proxy.port())).unwrap();
            let config = ureq::Agent::config_builder()
                .proxy(Some(via))
                .http_status_as_error(false)
                .build();
            let agent = ureq::Agent::new_with_config(config);
            agent
                .get(&format!("http://127.0.0.1:{port}/"))
                .call()
                .map(|r| r.status().as_u16())
        };
        assert_eq!(status("k", web_port).unwrap(), 200);
        // Neither is let through, whatever the client makes of the proxy's 403 and 407.
        assert_ne!(status("k", other_port).ok(), Some(200));
        assert_ne!(status("wrong", web_port).ok(), Some(200));
    }

    #[test]
    fn a_listener_with_a_fixed_key_needs_no_credentials_and_still_checks_the_hosts() {
        let (tx, rx) = mpsc::channel();
        let (proxy, other) = (
            start(tx.clone(), Some("fixed".into())).unwrap(),
            start(tx, None).unwrap(),
        );
        let web = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = web.local_addr().unwrap().port();
        thread::spawn(move || {
            for mut stream in web.incoming().flatten() {
                let _ = stream.read(&mut [0; 4096]);
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok",
                );
            }
        });
        thread::spawn(move || {
            for msg in rx {
                if let Msg::Egress(ask) = msg {
                    let _ = ask.answer.send(
                        (ask.key == "fixed").then(|| vec![vec![format!("127.0.0.1:{port}")]]),
                    );
                }
            }
        });
        let status = |proxy: u16, to: u16| {
            let via = ureq::Proxy::new(&format!("http://127.0.0.1:{proxy}")).unwrap();
            let config = ureq::Agent::config_builder()
                .proxy(Some(via))
                .http_status_as_error(false)
                .build();
            ureq::Agent::new_with_config(config)
                .get(&format!("http://127.0.0.1:{to}/"))
                .call()
                .map(|r| r.status().as_u16())
        };
        assert_eq!(status(proxy.port(), port).unwrap(), 200);
        // Not on the host that is off the list, and not through the listener that has no key.
        assert_ne!(status(proxy.port(), port.wrapping_add(1)).ok(), Some(200));
        assert_ne!(status(other.port(), port).ok(), Some(200));
    }

    #[test]
    fn bracketed_ipv6_rules_parse_match_canonically_and_reject_invalid_forms() {
        for good in [
            "[::1]",
            "[2001:db8::1]",
            "[2001:0db8:0000:0000::0001]",
            "[2001:DB8::1]:8443",
            "[::1]:8080",
            "[::ffff:127.0.0.1]:443",
        ] {
            assert!(check(good).is_ok(), "{good}");
        }

        for bad in [
            "2001:db8::1",
            "::1",
            "2001:db8::1:8443",
            "*.[::1]",
            "*.[::1]:443",
            "[::1",
            "[::1]foo",
            "[::1]:",
            "[::1]:0",
            "[::1]:abc",
            "[::1]:+80",
            "[::1]:99999",
            "[]",
            "[not-an-ip]",
            "[2001:db8::1%en0]",
        ] {
            assert!(check(bad).is_err(), "{bad}");
        }

        // Canonical IPv6 matching: leading zeros and case normalize to RFC 5952 form.
        assert!(allowed(&["[2001:0db8::1]"], "2001:db8::1", 443));
        assert!(allowed(&["[2001:0db8::1]"], "2001:db8::1", 80));
        assert!(!allowed(&["[2001:0db8::1]"], "2001:db8::1", 8443));
        assert!(allowed(&["[2001:db8::1]"], "2001:0DB8:0000::0001", 443));
        assert!(allowed(&["[2001:db8::1]:8443"], "2001:db8::1", 8443));
        assert!(!allowed(&["[2001:db8::1]:8443"], "2001:db8::1", 443));
        assert!(allowed(&["[::1]:8080"], "::1", 8080));
        assert!(allowed(&["[::1]"], "0:0:0:0:0:0:0:1", 443));
        // Wildcard DNS rules must never match IPv4-mapped IPv6 literals.
        assert!(!allowed(&["*.0.0.1"], "::ffff:127.0.0.1", 443));
    }

    #[test]
    fn connect_and_http_target_parsing_handles_bracketed_ipv6() {
        assert_eq!(
            parse_target(true, "[2001:0db8::1]:8443").unwrap(),
            Target {
                host: "2001:db8::1".to_owned(),
                port: 8443,
                path: String::new(),
            }
        );
        assert_eq!(
            parse_target(true, "[::1]:443").unwrap(),
            Target {
                host: "::1".to_owned(),
                port: 443,
                path: String::new(),
            }
        );
        assert_eq!(
            parse_target(false, "http://[2001:0db8::1]:8080/api/v1?x=1").unwrap(),
            Target {
                host: "2001:db8::1".to_owned(),
                port: 8080,
                path: "/api/v1?x=1".to_owned(),
            }
        );
        assert_eq!(
            parse_target(false, "http://[2001:db8::1]/path").unwrap(),
            Target {
                host: "2001:db8::1".to_owned(),
                port: 80,
                path: "/path".to_owned(),
            }
        );

        for bad_connect in [
            "2001:db8::1:8443",
            "2001:db8::1",
            "[2001:db8::1]",
            "[2001:db8::1]:0",
            "[2001:db8::1]:abc",
            "[::1",
            "[::1]foo:443",
            "[not-ipv6]:443",
        ] {
            assert!(parse_target(true, bad_connect).is_err(), "{bad_connect}");
        }

        for bad_http in [
            "http://2001:db8::1/path",
            "http://[::1]:0/path",
            "http://[not-ipv6]:8080/path",
            "https://[::1]/path",
        ] {
            assert!(parse_target(false, bad_http).is_err(), "{bad_http}");
        }
    }

    #[test]
    fn explicit_proxy_shutdown_is_idempotent_and_closes_the_listener() {
        let (tx, rx) = mpsc::channel();
        let mut proxy = start(tx, None).unwrap();
        let addr = SocketAddr::from(([127, 0, 0, 1], proxy.port()));
        assert!(TcpStream::connect_timeout(&addr, Duration::from_secs(1)).is_ok());
        proxy.shutdown();
        assert!(proxy.accept.is_none());
        proxy.shutdown();
        drop(proxy);
        // The thread that had the listener had the last sender too. The port itself says nothing:
        // another test may have it by now.
        assert!(matches!(
            rx.recv_timeout(Duration::from_secs(10)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ));
    }

    #[test]
    fn wildcard_rules_reject_empty_labels_and_host_headers_are_canonical() {
        assert!(allowed(&["*.example.com"], "a.example.com", 443));
        for bad in [
            ".example.com",
            "..example.com",
            "a..example.com",
            ".a.example.com",
            "a..b.example.com",
        ] {
            assert!(!allowed(&["*.example.com"], bad, 443), "{bad}");
        }
        assert_eq!(canonical_host_header("example.com", 80), "example.com");
        assert_eq!(
            canonical_host_header("example.com", 8080),
            "example.com:8080"
        );
        assert_eq!(canonical_host_header("::1", 80), "[::1]");
        assert_eq!(canonical_host_header("::1", 8080), "[::1]:8080");
        assert_eq!(canonical_host_header("[::1]", 80), "[::1]");
        assert_eq!(canonical_host_header("[::1]", 8080), "[::1]:8080");
    }

    #[test]
    fn plain_http_rewrites_host_accepts_case_insensitive_scheme_and_auth_and_rejects_bare_cr() {
        let (tx, rx) = mpsc::channel();
        let proxy = start(tx, None).unwrap();
        let web = TcpListener::bind("127.0.0.1:0").unwrap();
        let web_port = web.local_addr().unwrap().port();
        let (seen_tx, seen_rx) = mpsc::channel();
        thread::spawn(move || {
            if let Ok((stream, _)) = web.accept() {
                let mut reader = BufReader::new(&stream);
                let mut head = String::new();
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        break;
                    }
                    head.push_str(&line);
                    if line == "\r\n" || line == "\n" {
                        break;
                    }
                }
                let _ = seen_tx.send(head);
                let mut out = &stream;
                let _ = out.write_all(
                    b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok",
                );
            }
        });
        thread::spawn(move || {
            for msg in rx {
                if let Msg::Egress(ask) = msg {
                    let _ = ask.answer.send(
                        (ask.key == "k").then(|| vec![vec![format!("127.0.0.1:{web_port}")]]),
                    );
                }
            }
        });

        let send_raw = |req: &str| -> String {
            let mut client = TcpStream::connect(("127.0.0.1", proxy.port())).unwrap();
            client
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            client.write_all(req.as_bytes()).unwrap();
            let mut resp = String::new();
            client.read_to_string(&mut resp).unwrap();
            resp
        };

        // Case-insensitive HTTP:// scheme and `basic ` auth, plus spoofed Host headers stripped.
        // "azp4" is base64("k:x").
        let req = format!(
            "GET HTTP://127.0.0.1:{web_port}/hello?a=1 HTTP/1.1\r\nHost: evil.example.com\r\nhost: other.example.com\r\nProxy-Authorization: basic azp4\r\nX-Keep: yes\r\n\r\n"
        );
        let resp = send_raw(&req);
        assert!(resp.starts_with("HTTP/1.1 200 OK"), "{resp}");
        assert!(resp.ends_with("ok"), "{resp}");

        let forwarded = seen_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(
            forwarded.starts_with("GET /hello?a=1 HTTP/1.1\r\n"),
            "{forwarded}"
        );
        assert!(
            forwarded.contains(&format!("host: 127.0.0.1:{web_port}\r\n")),
            "{forwarded}"
        );
        assert!(!forwarded.contains("evil.example.com"), "{forwarded}");
        assert!(!forwarded.contains("other.example.com"), "{forwarded}");
        assert!(forwarded.contains("X-Keep: yes\r\n"), "{forwarded}");

        // Bare `\r` inside a header line is rejected with 400 Bad Request.
        let bad_req = format!(
            "GET http://127.0.0.1:{web_port}/ HTTP/1.1\r\nX-Bad: a\rb\r\nProxy-Authorization: Basic azp4\r\n\r\n"
        );
        let bad_resp = send_raw(&bad_req);
        assert!(bad_resp.starts_with("HTTP/1.1 400 "), "{bad_resp}");
    }

    #[test]
    fn wildcard_rules_block_non_public_ips_while_explicit_rules_allow_loopback() {
        use std::net::Ipv4Addr;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        thread::spawn(move || for _stream in listener.incoming().flatten() {});

        let wild = parse(&format!("*.example.com:{port}")).unwrap();
        for blocked in [
            "127.0.0.1",
            "127.0.0.2",
            "0.0.0.0",
            "0.1.2.3",
            "::1",
            "::",
            "::ffff:127.0.0.1",
            "::ffff:0.0.0.0",
            "::ffff:0.1.2.3",
            "169.254.169.254",
            "::ffff:169.254.169.254",
            "10.0.0.1",
            "192.168.1.1",
            "100.64.0.1",
            "fc00::1",
            "fe80::1",
            "64:ff9b::7f00:1",
        ] {
            let ip: IpAddr = blocked.parse().unwrap();
            assert!(!addr_allowed(&wild, ip), "wildcard should block {blocked}");
            let err = connect_addrs([SocketAddr::new(ip, port)], &wild).unwrap_err();
            assert_eq!(
                err.kind(),
                io::ErrorKind::PermissionDenied,
                "expected PermissionDenied for {blocked}, got {err:?}"
            );
        }

        for public in [
            "1.1.1.1",
            "8.8.8.8",
            "::ffff:8.8.8.8",
            "2606:4700:4700::1111",
        ] {
            let ip: IpAddr = public.parse().unwrap();
            assert!(addr_allowed(&wild, ip), "wildcard should allow {public}");
        }

        for explicit_spec in [format!("127.0.0.1:{port}"), format!("localhost:{port}")] {
            let explicit = parse(&explicit_spec).unwrap();
            let loopback = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
            assert!(addr_allowed(&explicit, loopback.ip()));
            let stream = connect_addrs([loopback], &explicit);
            assert!(
                stream.is_ok(),
                "explicit rule `{explicit_spec}` should connect to loopback: {stream:?}"
            );
        }
    }
}
