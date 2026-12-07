//! The network limit's service half: a proxy on a port of its own (HTTP `CONNECT` and plain
//! HTTP). A limited process is told to use it, and the sandbox (see `limit`) lets it reach
//! nothing else, so a tool that ignores the proxy settings gets its connection refused.
//!
//! Each limited process holds a key, sent as the proxy's user name. The service's thread
//! says which hosts that key may reach, so a change of the person's list takes effect on the
//! next connection.

use crate::attach::base64;
use crate::core::Msg;
use crate::hooks::Until;
use std::collections::BTreeMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Sender};
use std::thread;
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
    pub answer: Sender<Option<Vec<String>>>,
}

/// One allowed host: `host`, or `*.domain` (its subdomains, not the domain itself), with a
/// port; with none, 80 and 443.
struct Rule {
    host: String,
    wild: bool,
    port: Option<u16>,
}

fn parse(text: &str) -> Result<Rule, String> {
    let bad = || {
        format!("`{text}` is not a host: write `host`, `*.domain`, with `:port` if one port only")
    };
    let text = text.to_ascii_lowercase();
    let (name, port) = match text.rsplit_once(':') {
        Some((name, port)) => {
            let port = port.parse().ok().filter(|p| *p > 0).ok_or_else(bad)?;
            (name, Some(port))
        }
        None => (text.as_str(), None),
    };
    let (host, wild) = match name.strip_prefix("*.") {
        Some(host) => (host, true),
        None => (name, false),
    };
    // shortcut: no IPv6 address literals; add them when a workplace needs one.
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
    parse(text).map(drop)
}

/// The rule of `rules` that lets `host:port` through, if there is one.
fn permit<'a>(rules: &'a [Rule], host: &str, port: u16) -> Option<&'a Rule> {
    rules.iter().find(|r| {
        let port_ok = r.port.map_or(port == 80 || port == 443, |p| p == port);
        let host_ok = match r.wild {
            true => host.strip_suffix(&r.host).is_some_and(|rest| {
                rest.len() > 1
                    && rest.ends_with('.')
                    && !rest.starts_with('.')
                    && !rest.contains("..")
            }),
            false => host == r.host,
        };
        port_ok && host_ok
    })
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

/// Starts listening and returns the port. With `fixed`, every connection is the holder of that
/// key and needs no credentials: for a client that cannot send them (Chrome).
pub fn start(tx: Sender<Msg>, fixed: Option<String>) -> io::Result<u16> {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let port = listener.local_addr()?.port();
    static OPEN: AtomicUsize = AtomicUsize::new(0);
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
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
    Ok(port)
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
    let rules: Vec<Rule> = rules.iter().filter_map(|r| parse(r).ok()).collect();
    let connect = method.eq_ignore_ascii_case("CONNECT");
    let uri: ureq::http::Uri = target.parse().map_err(|_| bad("bad address"))?;
    let (host, port) = match connect {
        true => (uri.host(), uri.port_u16()),
        false
            if uri
                .scheme_str()
                .is_some_and(|s| s.eq_ignore_ascii_case("http")) =>
        {
            (uri.host(), uri.port_u16().or(Some(80)))
        }
        // Another scheme in a proxy request has no way through: https goes by `CONNECT`.
        false => return Err((400, "use CONNECT for https".into())),
    };
    let (Some(host), Some(port)) = (host, port) else {
        return Err(bad("the request names no host and port"));
    };
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    let Some(rule) = permit(&rules, &host, port) else {
        return Err((
            403,
            format!("Bate's network limit: {host}:{port} is not an allowed host"),
        ));
    };
    let upstream = connect_to(&host, port, rule)
        .map_err(|e| (502, format!("cannot reach {host}:{port}: {e}")))?;
    let mut to = &upstream;
    // One write for the head and what came with it (a request's start, for a plain request): a
    // host that answers as soon as it has read something never sees half a head.
    let mut first = Vec::new();
    if connect {
        let mut out = stream;
        out.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .map_err(|_| bad("gone"))?;
    } else {
        let path = uri.path_and_query().map_or("/", |p| p.as_str());
        let host_header = canonical_host_header(&host, port);
        first = format!(
            "{method} {path} HTTP/1.1\r\nhost: {host_header}\r\n{kept}connection: close\r\n\r\n"
        )
        .into_bytes();
    }
    first.extend_from_slice(reader.buffer());
    to.write_all(&first).map_err(|e| (502, e.to_string()))?;
    pipe(stream, &upstream);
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
    connect_addrs((host, port).to_socket_addrs()?, rule)
}

/// Copies both ways until the host is done; a client that is done only ends its own half.
fn pipe(client: &TcpStream, host: &TcpStream) {
    let _ = (
        client.set_read_timeout(Some(IDLE)),
        host.set_read_timeout(Some(IDLE)),
    );
    let (Ok(mut from), Ok(mut to)) = (client.try_clone(), host.try_clone()) else {
        return;
    };
    thread::spawn(move || {
        let _ = io::copy(&mut from, &mut to);
        let _ = to.shutdown(Shutdown::Write);
    });
    let _ = io::copy(&mut &*host, &mut &*client);
    let _ = host.shutdown(Shutdown::Both);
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
                    let _ = ask
                        .answer
                        .send((ask.key == "k").then(|| vec![format!("127.0.0.1:{web_port}")]));
                }
            }
        });
        let status = |key: &str, port: u16| {
            let via = ureq::Proxy::new(&format!("http://{key}:x@127.0.0.1:{proxy}")).unwrap();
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
                    let _ = ask
                        .answer
                        .send((ask.key == "fixed").then(|| vec![format!("127.0.0.1:{port}")]));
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
        assert_eq!(status(proxy, port).unwrap(), 200);
        // Not on the host that is off the list, and not through the listener that has no key.
        assert_ne!(status(proxy, port.wrapping_add(1)).ok(), Some(200));
        assert_ne!(status(other, port).ok(), Some(200));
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
                    let _ = ask
                        .answer
                        .send((ask.key == "k").then(|| vec![format!("127.0.0.1:{web_port}")]));
                }
            }
        });

        let send_raw = |req: &str| -> String {
            let mut client = TcpStream::connect(("127.0.0.1", proxy)).unwrap();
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

        for public in ["1.1.1.1", "8.8.8.8", "::ffff:8.8.8.8", "2606:4700:4700::1111"] {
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
