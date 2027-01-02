//! One streaming download, shared by app updates, catalog reads and workplace installs: the bytes
//! are hashed as they arrive and written to a file (or read into memory), never more than `max`
//! of them are taken, and every redirect hop is validated against the URL policy.

use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::time::Duration;

use ring::digest::{Context, SHA256};

const MAX_URL_LEN: usize = 4096;

/// An HTTP client that validates every hop and follows at most `max_redirects` redirects.
pub struct Agent {
    inner: ureq::Agent,
    max_redirects: u32,
    /// The only hosts it asks, each with its port when that is not the usual one; empty: any.
    only: Vec<String>,
}

/// An answer, its body not read yet.
pub type Response = ureq::http::Response<ureq::Body>;

/// What a refusal says of an address that is not on the list of [`Agent::only`].
pub const ELSEWHERE: &str = "leads to a host that is not asked";

impl Agent {
    /// The same agent, which asks `hosts` and no other, also after a redirect.
    pub fn only(mut self, hosts: Vec<String>) -> Agent {
        self.only = hosts;
        self
    }

    fn may_ask(&self, url: &str) -> Result<(), String> {
        let asked = |uri: ureq::http::Uri| {
            uri.authority()
                .is_some_and(|a| self.only.iter().any(|h| a.as_str().eq_ignore_ascii_case(h)))
        };
        if self.only.is_empty() || url.parse().is_ok_and(asked) {
            Ok(())
        } else {
            Err(format!("{url:?} {ELSEWHERE}"))
        }
    }
}

#[derive(Debug)]
struct ParsedUrl {
    https: bool,
    host: String,
    loopback: bool,
}

/// An agent that follows at most `redirects` redirects and gives up after `total`.
pub fn agent(redirects: u32, total: Duration) -> Agent {
    let config = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_global(Some(total))
        .max_redirects(0)
        .build();
    Agent {
        inner: ureq::Agent::new_with_config(config),
        max_redirects: redirects,
        only: Vec::new(),
    }
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// What was downloaded.
#[derive(Debug)]
pub struct Got {
    pub sha256: String,
    pub size: u64,
}

fn is_loopback_host(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "localhost" | "[::1]")
}

fn is_valid_host(host: &str) -> bool {
    if host.is_empty() {
        return false;
    }
    if let Some(inner) = host.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        return inner.parse::<Ipv6Addr>().is_ok();
    }
    if host.contains(['[', ']']) {
        return false;
    }
    let trimmed = host.trim_end_matches('.');
    if trimmed.is_empty() || trimmed.len() > 253 {
        return false;
    }
    trimmed.split('.').all(|label| {
        let bytes = label.as_bytes();
        bytes.len() <= 63
            && bytes.first().is_some_and(u8::is_ascii_alphanumeric)
            && bytes.last().is_some_and(u8::is_ascii_alphanumeric)
            && bytes
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || *b == b'-')
    })
}

fn is_non_public_v4(v4: Ipv4Addr) -> bool {
    let [a, b, c, _] = v4.octets();
    v4.is_loopback()
        || v4.is_private()
        || v4.is_link_local()
        || v4.is_unspecified()
        || v4.is_broadcast()
        || v4.is_multicast()
        || v4.is_documentation()
        || a == 0
        || (a == 100 && (b & 0xc0) == 64)
        || (a == 192 && b == 0 && c == 0)
        || (a == 198 && (b == 18 || b == 19))
        || a >= 240
}

fn is_non_public_v6(v6: Ipv6Addr) -> bool {
    let s = v6.segments();
    let nat64_embedded =
        (s[0] == 0x0064 && s[1] == 0xff9b && s[2] == 0 && s[3] == 0 && s[4] == 0 && s[5] == 0)
            .then(|| Ipv4Addr::from((u32::from(s[6]) << 16) | u32::from(s[7])));
    v6.is_loopback()
        || v6.is_unspecified()
        || v6.is_multicast()
        || (s[0] & 0xfe00) == 0xfc00
        || (s[0] & 0xffc0) == 0xfe80
        || (s[0] & 0xffc0) == 0xfec0
        || (s[0] == 0x2001 && s[1] == 0x0db8)
        || (s[0] == 0x0100 && s[1] == 0 && s[2] == 0 && s[3] == 0)
        || (s[0] == 0x0064 && s[1] == 0xff9b && s[2] == 0x0001)
        || v6.to_ipv4().is_some_and(is_non_public_v4)
        || nat64_embedded.is_some_and(is_non_public_v4)
}

fn is_numeric_ip_label(label: &str) -> bool {
    if let Some(hex) = label
        .strip_prefix("0x")
        .or_else(|| label.strip_prefix("0X"))
    {
        !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit())
    } else {
        !label.is_empty() && label.bytes().all(|b| b.is_ascii_digit())
    }
}

fn is_private_or_local_host(host: &str) -> bool {
    if let Some(inner) = host.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        return match inner.parse::<Ipv6Addr>() {
            Ok(v6) => is_non_public_v6(v6),
            Err(_) => true,
        };
    }
    let trimmed = host.trim_end_matches('.');
    if trimmed == "localhost"
        || trimmed.ends_with(".localhost")
        || trimmed.ends_with(".local")
        || trimmed.ends_with(".internal")
    {
        return true;
    }
    if let Ok(v4) = trimmed.parse::<Ipv4Addr>() {
        return is_non_public_v4(v4);
    }
    !trimmed.is_empty() && trimmed.split('.').all(is_numeric_ip_label)
}

fn parse_url(url: &str) -> Result<ParsedUrl, String> {
    if url.is_empty() || url.len() > MAX_URL_LEN {
        return Err(format!("url must be 1 to {MAX_URL_LEN} bytes"));
    }
    if url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("url must not contain control characters or whitespace".into());
    }
    let uri: ureq::http::Uri = url
        .parse()
        .map_err(|_| format!("{url:?} is not a valid address"))?;
    let scheme = uri
        .scheme_str()
        .ok_or_else(|| format!("{url:?} has no scheme"))?;
    let https = if scheme.eq_ignore_ascii_case("https") {
        true
    } else if scheme.eq_ignore_ascii_case("http") {
        false
    } else {
        return Err(format!("{url:?} must be an https address"));
    };
    let authority = uri
        .authority()
        .ok_or_else(|| format!("{url:?} has no host"))?;
    let auth_str = authority.as_str();
    if auth_str.contains('@') {
        return Err(format!("{url:?} must not include userinfo"));
    }
    let raw_host = authority.host();
    let host = raw_host.to_ascii_lowercase();
    if !is_valid_host(&host) {
        return Err(format!("{url:?} has an invalid host"));
    }
    let Some(port_part) = auth_str.strip_prefix(raw_host) else {
        return Err(format!("{url:?} has an invalid authority"));
    };
    if !port_part.is_empty() {
        let valid_port = port_part
            .strip_prefix(':')
            .filter(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|d| d.parse::<u16>().ok())
            .is_some_and(|p| p > 0);
        if !valid_port {
            return Err(format!("{url:?} has an invalid port"));
        }
    }
    let loopback = is_loopback_host(&host);
    Ok(ParsedUrl {
        https,
        host,
        loopback,
    })
}

/// Validates a download or feed URL against `PROTOCOL.md`: `https://` with a valid host and
/// no userinfo, or `http://` only to loopback (`127.0.0.1`, `localhost`, `[::1]`).
pub fn validate_url(url: &str) -> Result<(), String> {
    let parsed = parse_url(url)?;
    if !parsed.https && !parsed.loopback {
        return Err(format!("{url:?} must be an https address"));
    }
    Ok(())
}

/// Validates a documentation or homepage URL: strictly `https://` with a valid host,
/// no userinfo, and no whitespace or control characters (fragments allowed).
pub fn validate_https_url(url: &str) -> Result<(), String> {
    if url.is_empty() || url.len() > MAX_URL_LEN {
        return Err(format!("url must be 1 to {MAX_URL_LEN} bytes"));
    }
    if url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("url must not contain control characters or whitespace".into());
    }
    let without_fragment = url.split('#').next().unwrap_or(url);
    let parsed = parse_url(without_fragment)?;
    if !parsed.https {
        return Err(format!("{url:?} must be an https address"));
    }
    Ok(())
}

fn validate_redirect_hop(
    next_url: &str,
    seen_https: bool,
    left_loopback: bool,
) -> Result<ParsedUrl, String> {
    let parsed = parse_url(next_url)?;
    if seen_https && !parsed.https {
        return Err("redirect downgraded from https to http".into());
    }
    if !parsed.https && !parsed.loopback {
        return Err(format!("{next_url:?} must be an https address"));
    }
    if left_loopback && is_private_or_local_host(&parsed.host) {
        return Err("redirect to a private or local host is not allowed".into());
    }
    Ok(parsed)
}

fn has_scheme(s: &str) -> bool {
    let Some((scheme, _)) = s.split_once(':') else {
        return false;
    };
    let mut bytes = scheme.bytes();
    bytes.next().is_some_and(|b| b.is_ascii_alphabetic())
        && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
}

fn normalize_path(path: &str) -> String {
    let trailing_slash = path.ends_with('/') || path.ends_with("/.") || path.ends_with("/..");
    let mut segments: Vec<&str> = Vec::new();
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            s => segments.push(s),
        }
    }
    let mut out = String::from("/");
    out.push_str(&segments.join("/"));
    if trailing_slash && !out.ends_with('/') {
        out.push('/');
    }
    out
}

fn resolve_location(base: &str, location: &str) -> Result<String, String> {
    if location.is_empty() || location.len() > MAX_URL_LEN {
        return Err("redirect location is empty or too long".into());
    }
    if location
        .chars()
        .any(|c| c.is_control() || c.is_whitespace())
    {
        return Err("redirect location contains invalid characters".into());
    }
    let loc = location.split('#').next().unwrap_or(location);
    if loc.is_empty() {
        return Err("redirect location has no target".into());
    }
    if has_scheme(loc) {
        return Ok(loc.to_owned());
    }
    let base_uri: ureq::http::Uri = base
        .parse()
        .map_err(|_| format!("invalid base address {base:?}"))?;
    let base_scheme = base_uri
        .scheme_str()
        .ok_or_else(|| format!("base address {base:?} has no scheme"))?
        .to_ascii_lowercase();
    let base_authority = base_uri
        .authority()
        .ok_or_else(|| format!("base address {base:?} has no authority"))?
        .as_str();
    if loc.starts_with("//") {
        return Ok(format!("{base_scheme}:{loc}"));
    }
    if loc.starts_with('?') {
        let base_path = base_uri.path();
        return Ok(format!("{base_scheme}://{base_authority}{base_path}{loc}"));
    }
    let (rel_path, query) = match loc.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (loc, None),
    };
    let merged = if rel_path.starts_with('/') {
        normalize_path(rel_path)
    } else {
        let base_path = base_uri.path();
        let dir = match base_path.rfind('/') {
            Some(i) => &base_path[..=i],
            None => "/",
        };
        normalize_path(&format!("{dir}{rel_path}"))
    };
    Ok(match query {
        Some(q) => format!("{base_scheme}://{base_authority}{merged}?{q}"),
        None => format!("{base_scheme}://{base_authority}{merged}"),
    })
}

fn get_following(agent: &Agent, url: &str) -> Result<Response, String> {
    let response = get(agent, url, None)?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("cannot download {url}: http status: {status}"));
    }
    Ok(response)
}

/// What `url` answers with, whatever its status, once the redirects are followed. `accept` is the
/// form it is asked for in.
pub fn get(agent: &Agent, url: &str, accept: Option<&str>) -> Result<Response, String> {
    let initial = parse_url(url)?;
    if !initial.https && !initial.loopback {
        return Err(format!("{url:?} must be an https address"));
    }
    let mut seen_https = initial.https;
    let mut left_loopback = !initial.loopback;
    let mut current = url.to_owned();
    let mut hops = 0u32;

    loop {
        agent.may_ask(&current)?;
        let mut request = agent.inner.get(&current);
        if let Some(accept) = accept {
            request = request.header("accept", accept);
        }
        let response = request
            .call()
            .map_err(|e| format!("cannot download {current}: {e}"))?;
        let status = response.status();
        if !status.is_redirection() {
            return Ok(response);
        }
        let followable = matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308);
        if !followable || hops >= agent.max_redirects {
            return Err(format!(
                "cannot download {url}: it answered {status}, a redirect that is not followed"
            ));
        }
        let location = response
            .headers()
            .get("location")
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| {
                format!("cannot download {url}: redirect {status} has no valid location header")
            })?;
        let next_url = resolve_location(&current, location)
            .map_err(|e| format!("cannot download {url}: {e}"))?;
        let next = validate_redirect_hop(&next_url, seen_https, left_loopback)
            .map_err(|e| format!("cannot download {url}: {e}"))?;
        seen_https |= next.https;
        left_loopback |= !next.loopback;
        current = next_url;
        hops += 1;
    }
}

/// Reads the body of `url` into memory; more than `max` bytes is an error.
pub fn to_vec(agent: &Agent, url: &str, max: u64) -> Result<Vec<u8>, String> {
    read(get_following(agent, url)?, max)
}

/// The body of `response`; more than `max` bytes is an error.
pub fn read(response: Response, max: u64) -> Result<Vec<u8>, String> {
    let too_big = || format!("the download is larger than the {max} bytes it may be");
    let mut body = response.into_body();
    if body.content_length().is_some_and(|n| n > max) {
        return Err(too_big());
    }
    let mut out = Vec::new();
    let mut buf = [0u8; 16 << 10];
    let mut reader = body.as_reader();
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("the download broke off: {e}"))?;
        if n == 0 {
            break;
        }
        if (out.len() as u64) + (n as u64) > max {
            return Err(too_big());
        }
        out.extend_from_slice(&buf[..n]);
    }
    Ok(out)
}

/// Writes the body of `url` to `path`, hashing it on the way; more than `max` bytes is an
/// error. `progress` gets the bytes so far after each piece. The caller compares the hash and
/// removes `path` when it fails: a file may be left behind on an error.
pub fn to_file(
    agent: &Agent,
    url: &str,
    max: u64,
    path: &Path,
    progress: impl FnMut(u64),
) -> Result<Got, String> {
    save(get_following(agent, url)?, max, path, progress)
}

/// [`to_file`] for an answer that is here.
pub fn save(
    response: Response,
    max: u64,
    path: &Path,
    mut progress: impl FnMut(u64),
) -> Result<Got, String> {
    let err = |what: &str, e: &dyn std::fmt::Display| format!("{what}: {e}");
    let too_big = || format!("the download is larger than the {max} bytes it may be");
    let mut body = response.into_body();
    if body.content_length().is_some_and(|n| n > max) {
        return Err(too_big());
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .map_err(|e| err("cannot write the download", &e))?;
    let (mut hash, mut buf, mut size) = (Context::new(&SHA256), [0u8; 64 << 10], 0u64);
    let mut reader = body.as_reader();
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| err("the download broke off", &e))?;
        if n == 0 {
            break;
        }
        size += n as u64;
        if size > max {
            return Err(too_big());
        }
        hash.update(&buf[..n]);
        file.write_all(&buf[..n])
            .map_err(|e| err("cannot write the download", &e))?;
        progress(size);
    }
    Ok(Got {
        sha256: hex(hash.finish().as_ref()),
        size,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    fn serve(build: impl FnOnce(&str) -> Vec<String>) -> (String, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let responses = build(&base);
        let handle = std::thread::spawn(move || {
            for resp in responses {
                let (mut stream, _) = listener.accept().unwrap();
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let mut req = [0u8; 4096];
                let mut total = 0;
                while total < req.len() {
                    let Ok(n) = stream.read(&mut req[total..]) else {
                        break;
                    };
                    if n == 0 {
                        break;
                    }
                    total += n;
                    if req[..total].windows(4).any(|w| w == b"\r\n\r\n") {
                        break;
                    }
                }
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
        });
        (base, handle)
    }

    #[test]
    fn validate_url_accepts_https_and_loopback_http_and_rejects_bad_urls() {
        for good in [
            "https://example.com/a",
            "https://github.com:443/d41sys/bate",
            "http://127.0.0.1:8080/f",
            "http://localhost:9/f",
            "http://[::1]:8080/f",
        ] {
            assert!(validate_url(good).is_ok(), "{good}");
        }
        let too_long = format!("https://example.com/{}", "a".repeat(MAX_URL_LEN));
        for bad in [
            "",
            "http://example.com/f",
            "http://127.0.0.2/f",
            "ftp://example.com/f",
            "file:///etc/passwd",
            "https://",
            "https:///a",
            "https://trusted.com@evil.com/f",
            "http://user@127.0.0.1:8080/f",
            "https://example.com/a b",
            "https://example.com/a\nb",
            "https://example.com:0/f",
            "https://example.com:/f",
            "https://example.com:99999/f",
            "https://-bad.com/f",
            "https://.com/f",
            too_long.as_str(),
        ] {
            assert!(validate_url(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn validate_https_url_rejects_http_and_malformed_urls() {
        for good in [
            "https://example.com",
            "https://github.com/d41sys/bate#readme",
            "https://docs.example.com:8443/path?a=1#top",
        ] {
            assert!(validate_https_url(good).is_ok(), "{good}");
        }
        for bad in [
            "",
            "http://127.0.0.1/docs",
            "http://example.com/docs",
            "https://",
            "https://#frag",
            "https://trusted.com@evil.com",
            "https://example.com/a b",
            "https://example.com/a\rb",
            "https://example.com:99999",
        ] {
            assert!(validate_https_url(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn redirect_validation_blocks_downgrade_and_private_targets() {
        // HTTPS -> HTTP downgrade is always blocked, even to loopback.
        for target in ["http://example.com/b", "http://127.0.0.1:8080/b"] {
            let err = validate_redirect_hop(target, true, true).unwrap_err();
            assert!(err.contains("downgraded"), "{target}: {err}");
        }

        // Non-loopback -> private/local/loopback/obfuscated targets are blocked.
        for target in [
            "https://127.0.0.1/x",
            "https://127.0.0.2/x",
            "https://localhost/x",
            "https://localhost./x",
            "https://sub.localhost/x",
            "https://printer.local/x",
            "https://metadata.google.internal/x",
            "https://10.0.0.1/x",
            "https://172.16.0.1/x",
            "https://192.168.1.1/x",
            "https://100.64.0.1/x",
            "https://169.254.169.254/latest/meta-data/",
            "https://0.0.0.0/x",
            "https://[::1]/x",
            "https://[::]/x",
            "https://[fc00::1]/x",
            "https://[fd12::1]/x",
            "https://[fe80::1]/x",
            "https://[::ffff:127.0.0.1]/x",
            "https://[::ffff:169.254.169.254]/x",
            "https://[::ffff:10.0.0.1]/x",
            "https://2130706433/x",
            "https://0x7f000001/x",
            "https://127.1/x",
            "https://0177.0.0.1/x",
        ] {
            let err = validate_redirect_hop(target, true, true).unwrap_err();
            assert!(err.contains("private or local"), "{target}: {err}");
        }

        // Public HTTPS targets succeed.
        for target in [
            "https://cdn.example.com/release.tar.gz",
            "https://1.1.1.1/release.tar.gz",
            "https://[2606:4700:4700::1111]/release.tar.gz",
        ] {
            assert!(
                validate_redirect_hop(target, true, true).is_ok(),
                "{target}"
            );
        }

        // Loopback test servers may redirect to loopback, but never to non-loopback http.
        assert!(validate_redirect_hop("http://127.0.0.1:9999/next", false, false).is_ok());
        assert!(validate_redirect_hop("http://example.com/next", false, false).is_err());
        assert!(validate_redirect_hop("https://user@cdn.example.com/x", true, true).is_err());
    }

    #[test]
    fn loopback_server_follows_redirects_and_enforces_cap_and_policy() {
        // Multi-hop relative + absolute redirect succeeds.
        let (base, handle) = serve(|base| {
            vec![
                "HTTP/1.1 302 Found\r\nLocation: /hop1\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    .into(),
                format!(
                    "HTTP/1.1 307 Temporary Redirect\r\nLocation: {base}/final\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                ),
                "HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello".into(),
            ]
        });
        let a = agent(5, Duration::from_secs(10));
        let body = to_vec(&a, &format!("{base}/start"), 64).unwrap();
        assert_eq!(body, b"hello");
        handle.join().unwrap();

        // Exceeding max_redirects returns the not-followed error.
        let (base, handle) = serve(|_| {
            vec![
                "HTTP/1.1 302 Found\r\nLocation: /hop1\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    .into(),
                "HTTP/1.1 302 Found\r\nLocation: /hop2\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    .into(),
            ]
        });
        let a = agent(1, Duration::from_secs(10));
        let err = to_vec(&a, &format!("{base}/start"), 64).unwrap_err();
        assert!(err.contains("a redirect that is not followed"), "{err}");
        handle.join().unwrap();

        // Redirect from loopback to cleartext non-loopback host is rejected before connecting.
        let (base, handle) = serve(|_| {
            vec![
                "HTTP/1.1 302 Found\r\nLocation: http://example.com/evil\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    .into(),
            ]
        });
        let a = agent(5, Duration::from_secs(10));
        let err = to_vec(&a, &format!("{base}/start"), 64).unwrap_err();
        assert!(err.contains("must be an https address"), "{err}");
        handle.join().unwrap();

        // Missing Location header fails cleanly.
        let (base, handle) = serve(|_| {
            vec!["HTTP/1.1 302 Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into()]
        });
        let err = to_vec(&a, &format!("{base}/start"), 64).unwrap_err();
        assert!(err.contains("location"), "{err}");
        handle.join().unwrap();

        // Oversized body is refused by to_vec.
        let (base, handle) = serve(|_| {
            vec![
                "HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\n0123456789"
                    .into(),
            ]
        });
        let err = to_vec(&a, &format!("{base}/big"), 5).unwrap_err();
        assert!(err.contains("larger than"), "{err}");
        handle.join().unwrap();

        // Initial non-loopback http URL is refused immediately with no network call.
        assert!(to_vec(&a, "http://example.com/file", 64).is_err());

        // `to_file` also follows valid redirects, streams bytes, and computes SHA-256.
        let (base, handle) = serve(|_| {
            vec![
                "HTTP/1.1 301 Moved Permanently\r\nLocation: /payload\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    .into(),
                "HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello".into(),
            ]
        });
        let path = std::env::temp_dir().join(format!("appd-download-test-{}", std::process::id()));
        let mut seen = 0u64;
        let got = to_file(&a, &format!("{base}/start"), 64, &path, |n| seen = n).unwrap();
        assert_eq!(got.size, 5);
        assert_eq!(seen, 5);
        assert_eq!(
            got.sha256,
            hex(ring::digest::digest(&SHA256, b"hello").as_ref())
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"hello");
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::symlink_metadata(&path)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        std::fs::remove_file(&path).unwrap();
        handle.join().unwrap();

        // `to_file` refuses writing through a symlink (`O_NOFOLLOW`) and leaves the target intact.
        let (base, handle) = serve(|_| {
            vec!["HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello".into()]
        });
        let target =
            std::env::temp_dir().join(format!("appd-download-target-{}", std::process::id()));
        let link = std::env::temp_dir().join(format!("appd-download-link-{}", std::process::id()));
        let _ = std::fs::remove_file(&link);
        std::fs::write(&target, b"keep").unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let err = to_file(&a, &format!("{base}/start"), 64, &link, |_| {}).unwrap_err();
        assert!(err.contains("cannot write the download"), "{err}");
        assert_eq!(std::fs::read(&target).unwrap(), b"keep");
        let _ = std::fs::remove_file(&link);
        let _ = std::fs::remove_file(&target);
        handle.join().unwrap();
    }
}
