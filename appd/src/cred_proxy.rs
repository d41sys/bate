//! Local blind loopback HTTP credential-swapping proxy (`127.0.0.1:<ephemeral-port>`).
//!
//! Sandboxed child processes and engines receive only a loopback proxy URL
//! (`/proxy/<grant-id>/<path...>`) and an opaque random placeholder token
//! (`bate-cred-<32-hex>`). On each request, the proxy:
//! 1. Validates loopback `Host` and rejects browser `Origin` headers.
//! 2. Authenticates the placeholder token in constant time.
//! 3. Validates the upstream URL against the grant's exact host allowlist, scheme policy
//!    (HTTPS-only by default), and SSRF IP blocking (including DNS-rebinding-proof
//!    single-resolution checks and redirect target enforcement).
//! 4. Resolves the real secret on demand on the host (never persisting it to disk, SQLite,
//!    or logs), replaces only the placeholder in the allowed header, and forwards upstream
//!    with bounded request/response sizes.
//! 5. Scrubs the real secret (raw, URL/form/JSON/base64 forms) from upstream response headers
//!    and response body before returning to the caller.
//!
//! Runs completely off `Core::run`, binds exclusively to `127.0.0.1:0`, and shuts down cleanly
//! when dropped.

use crate::sys;
use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// Prefix of every opaque placeholder token issued by [`CredProxy`].
pub const PLACEHOLDER_PREFIX: &str = "bate-cred-";
/// Optional header naming an explicit upstream target URL (still bound by `allowed_hosts`,
/// scheme policy, and SSRF checks).
pub const TARGET_URL_HEADER: &str = "x-bate-target-url";

const MAX_OPEN: usize = 64;
const MAX_HEAD: u64 = 16 * 1024;
const MAX_REQ_BODY: usize = 4 * 1024 * 1024;
const MAX_RESP_BODY: usize = 16 * 1024 * 1024;
const READ_TIMEOUT: Duration = Duration::from_secs(10);
const UPSTREAM_TIMEOUT: Duration = Duration::from_secs(60);

/// On-demand host-side secret resolver. Returns the raw secret value without persisting it.
pub type SecretResolver = Arc<dyn Fn() -> Result<String, String> + Send + Sync>;

/// Upstream scheme and SSRF policy enforced by [`CredProxy`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Policy {
    /// Require `https://` upstream URLs (`true` in production).
    pub https_only: bool,
    /// Block non-public, loopback, RFC1918, link-local, and metadata IPs (`true` in production).
    pub enforce_ssrf: bool,
}

impl Default for Policy {
    fn default() -> Self {
        Self::strict()
    }
}

impl Policy {
    /// Production fail-closed policy: HTTPS only and full SSRF IP blocking.
    pub const fn strict() -> Self {
        Self {
            https_only: true,
            enforce_ssrf: true,
        }
    }

    /// Runtime policy for `appd`: always strict in release builds; debug builds may opt into
    /// loopback HTTP upstream test servers via `APPD_CRED_PROXY_ALLOW_LOCALHOST=1`.
    pub fn for_service() -> Self {
        #[cfg(debug_assertions)]
        if std::env::var("APPD_CRED_PROXY_ALLOW_LOCALHOST").as_deref() == Ok("1") {
            return Self {
                https_only: false,
                enforce_ssrf: false,
            };
        }
        Self::strict()
    }
}

/// Additional credential header swapped on the same grant (for multi-header connectors).
pub struct ExtraHeaderSpec {
    pub header_name: String,
    pub secret_name: String,
    pub resolver: SecretResolver,
    /// Whether to scrub the resolved value from upstream responses.
    pub scrub: bool,
}

/// Registration parameters for a scoped blind credential-swapping grant.
pub struct GrantSpec {
    pub bot: String,
    /// Label used in redaction markers (`[secret <secret_name>]`).
    pub secret_name: String,
    /// Upstream base origin (`https://host` or `https://host:port`, no path/query/fragment).
    pub upstream_origin: String,
    /// Exact lowercased hostnames this grant may forward to.
    pub allowed_hosts: Vec<String>,
    /// Allowed HTTP header name in which the placeholder is swapped (e.g. `Authorization`).
    pub header_name: String,
    /// On-demand secret resolver (e.g. reading from Keychain silently).
    pub resolver: SecretResolver,
    /// Optional additional header swaps registered under the same grant.
    pub extra_headers: Vec<ExtraHeaderSpec>,
}

/// Public handle returned when a grant is registered. Holds only opaque references, never
/// raw secrets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GrantHandle {
    pub grant_id: String,
    pub placeholder: String,
    /// Base proxy URL (`http://127.0.0.1:<port>/proxy/<grant-id>`).
    pub proxy_base_url: String,
    /// `(header_name, placeholder)` pairs corresponding to `GrantSpec::extra_headers`.
    pub extra_placeholders: Vec<(String, String)>,
}

#[derive(Clone)]
struct ExtraHeader {
    header_name_lower: String,
    header_name: String,
    secret_name: String,
    placeholder: String,
    resolver: SecretResolver,
    scrub: bool,
}

#[derive(Clone)]
struct Grant {
    bot: String,
    /// Same value, same bot: the grant is reused instead of registered anew.
    fingerprint: Option<String>,
    secret_name: String,
    upstream_origin: String,
    allowed_hosts: Vec<String>,
    header_name_lower: String,
    header_name: String,
    placeholder: String,
    resolver: SecretResolver,
    extra_headers: Vec<ExtraHeader>,
}

#[derive(Clone)]
struct ProxyCtx {
    port: u16,
    policy: Policy,
    max_req_body: usize,
    max_resp_body: usize,
    grants: Arc<RwLock<HashMap<String, Grant>>>,
}

/// Running loopback credential-swapping proxy. Dropping it stops the listener thread cleanly.
pub struct CredProxy {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    accept: Option<JoinHandle<()>>,
    grants: Arc<RwLock<HashMap<String, Grant>>>,
}

impl CredProxy {
    /// Starts a loopback-only (`127.0.0.1:0`) credential proxy with the service's default
    /// fail-closed HTTPS + SSRF policy ([`Policy::for_service`]).
    pub fn start() -> io::Result<Self> {
        Self::start_with_policy(Policy::for_service())
    }

    /// Starts a loopback-only (`127.0.0.1:0`) credential proxy with the given [`Policy`].
    pub fn start_with_policy(policy: Policy) -> io::Result<Self> {
        Self::start_with_limits(policy, MAX_REQ_BODY, MAX_RESP_BODY)
    }

    fn start_with_limits(
        policy: Policy,
        max_req_body: usize,
        max_resp_body: usize,
    ) -> io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let addr = listener.local_addr()?;
        let stop = Arc::new(AtomicBool::new(false));
        let grants: Arc<RwLock<HashMap<String, Grant>>> = Arc::new(RwLock::new(HashMap::new()));
        let open = Arc::new(AtomicUsize::new(0));
        let ctx = ProxyCtx {
            port: addr.port(),
            policy,
            max_req_body,
            max_resp_body,
            grants: Arc::clone(&grants),
        };
        let stop_flag = Arc::clone(&stop);
        let accept = thread::spawn(move || {
            let mut failures = 0u32;
            while !stop_flag.load(Ordering::Acquire) {
                let Ok((stream, _)) = listener.accept() else {
                    if stop_flag.load(Ordering::Acquire) {
                        break;
                    }
                    // A persistent error (for example no file descriptors left) must not
                    // spin a core: wait, longer each time, up to a second.
                    failures = failures.saturating_add(1);
                    thread::sleep(accept_backoff(failures));
                    continue;
                };
                failures = 0;
                if stop_flag.load(Ordering::Acquire) {
                    break;
                }
                if open.fetch_add(1, Ordering::SeqCst) >= MAX_OPEN {
                    open.fetch_sub(1, Ordering::SeqCst);
                    continue;
                }
                let (conn_ctx, open) = (ctx.clone(), Arc::clone(&open));
                thread::spawn(move || {
                    handle_connection(&stream, &conn_ctx);
                    let _ = stream.shutdown(Shutdown::Both);
                    open.fetch_sub(1, Ordering::SeqCst);
                });
            }
        });
        Ok(Self {
            addr,
            stop,
            accept: Some(accept),
            grants,
        })
    }

    /// Loopback port the proxy listens on.
    pub fn port(&self) -> u16 {
        self.addr.port()
    }

    /// Loopback base URL (`http://127.0.0.1:<port>`).
    pub fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.addr.port())
    }

    /// Registers a new scoped grant and returns its opaque placeholder token and proxy URL.
    #[cfg(test)]
    pub fn register_grant(&self, spec: GrantSpec) -> Result<GrantHandle, String> {
        self.register_grant_keyed(None, spec)
    }

    /// Like [`Self::register_grant`], but a live grant of the same bot registered under the
    /// same `fingerprint` is returned as it is, so placeholders already handed out stay valid.
    /// The fingerprint must name everything the grant is scoped by except secret values the
    /// resolvers read on demand.
    pub fn register_grant_keyed(
        &self,
        fingerprint: Option<String>,
        spec: GrantSpec,
    ) -> Result<GrantHandle, String> {
        if let Some(fp) = &fingerprint {
            let table = self.grants.read().unwrap_or_else(|e| e.into_inner());
            let found = table
                .iter()
                .find(|(_, g)| g.bot == spec.bot && g.fingerprint.as_deref() == Some(fp.as_str()));
            if let Some((id, g)) = found {
                return Ok(GrantHandle {
                    grant_id: id.clone(),
                    placeholder: g.placeholder.clone(),
                    proxy_base_url: format!("{}/proxy/{id}", self.base_url()),
                    extra_placeholders: g
                        .extra_headers
                        .iter()
                        .map(|e| (e.header_name.clone(), e.placeholder.clone()))
                        .collect(),
                });
            }
        }
        if spec.bot.trim().is_empty() {
            return Err("grant `bot` must not be empty".into());
        }
        let header_name = spec.header_name.trim().to_owned();
        if !valid_swappable_header_name(&header_name) {
            return Err(format!("invalid credential header `{}`", spec.header_name));
        }
        let header_name_lower = header_name.to_ascii_lowercase();

        let mut allowed_hosts = Vec::with_capacity(spec.allowed_hosts.len());
        for raw in &spec.allowed_hosts {
            let Some(host) = canonical_host(raw) else {
                return Err(format!("invalid allowed host `{raw}`"));
            };
            if !allowed_hosts.contains(&host) {
                allowed_hosts.push(host);
            }
        }
        if allowed_hosts.is_empty() {
            return Err("grant must allow at least one host".into());
        }

        let (upstream_origin, origin_host) = parse_origin(&spec.upstream_origin)?;
        if !allowed_hosts.iter().any(|h| h == &origin_host) {
            return Err(format!(
                "upstream origin host `{origin_host}` is not in allowed_hosts"
            ));
        }

        let secret_name = if spec.secret_name.trim().is_empty() {
            "credential".to_owned()
        } else {
            spec.secret_name.trim().to_owned()
        };

        let mut extra_headers = Vec::with_capacity(spec.extra_headers.len());
        let mut extra_placeholders = Vec::with_capacity(spec.extra_headers.len());
        for extra in spec.extra_headers {
            let name = extra.header_name.trim().to_owned();
            if !valid_swappable_header_name(&name) {
                return Err(format!("invalid extra header `{}`", extra.header_name));
            }
            let lower = name.to_ascii_lowercase();
            if lower == header_name_lower
                || extra_headers
                    .iter()
                    .any(|e: &ExtraHeader| e.header_name_lower == lower)
            {
                return Err(format!("duplicate header `{name}` in grant"));
            }
            let ph = new_placeholder();
            extra_placeholders.push((name.clone(), ph.clone()));
            extra_headers.push(ExtraHeader {
                header_name_lower: lower,
                header_name: name,
                secret_name: if extra.secret_name.trim().is_empty() {
                    secret_name.clone()
                } else {
                    extra.secret_name.trim().to_owned()
                },
                placeholder: ph,
                resolver: extra.resolver,
                scrub: extra.scrub,
            });
        }

        let grant_id = sys::random_hex(16);
        let placeholder = new_placeholder();
        let proxy_base_url = format!("{}/proxy/{grant_id}", self.base_url());
        let grant = Grant {
            bot: spec.bot,
            fingerprint,
            secret_name,
            upstream_origin,
            allowed_hosts,
            header_name_lower,
            header_name,
            placeholder: placeholder.clone(),
            resolver: spec.resolver,
            extra_headers,
        };
        let mut table = self.grants.write().unwrap_or_else(|e| e.into_inner());
        table.insert(grant_id.clone(), grant);
        Ok(GrantHandle {
            grant_id,
            placeholder,
            proxy_base_url,
            extra_placeholders,
        })
    }

    /// Revokes every grant belonging to `bot`. Returns how many grants were removed.
    pub fn revoke_bot(&self, bot: &str) -> usize {
        let mut table = self.grants.write().unwrap_or_else(|e| e.into_inner());
        let before = table.len();
        table.retain(|_, grant| grant.bot != bot);
        before - table.len()
    }

    /// Revokes every grant of `bot` whose id is not in `keep`. Returns how many were removed.
    pub fn revoke_bot_except(&self, bot: &str, keep: &[String]) -> usize {
        let mut table = self.grants.write().unwrap_or_else(|e| e.into_inner());
        let before = table.len();
        table.retain(|id, grant| grant.bot != bot || keep.contains(id));
        before - table.len()
    }

    /// Revokes the grants of `bot` of which `stale` is true for the label of a secret they swap
    /// in and the origin they send it to.
    pub fn revoke_where(&self, bot: &str, stale: impl Fn(&str, &str) -> bool) {
        let mut table = self.grants.write().unwrap_or_else(|e| e.into_inner());
        table.retain(|_, grant| {
            let extra = grant.extra_headers.iter().map(|e| &e.secret_name);
            grant.bot != bot
                || !std::iter::once(&grant.secret_name)
                    .chain(extra)
                    .any(|label| stale(label, &grant.upstream_origin))
        });
    }

    /// Revokes one grant by id. Returns `true` if a grant was removed.
    #[cfg(test)]
    pub fn revoke_grant(&self, grant_id: &str) -> bool {
        let mut table = self.grants.write().unwrap_or_else(|e| e.into_inner());
        table.remove(grant_id).is_some()
    }

    /// Number of currently active grants.
    #[cfg(test)]
    pub fn grant_count(&self) -> usize {
        self.grants.read().unwrap_or_else(|e| e.into_inner()).len()
    }
}

impl Drop for CredProxy {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(handle) = self.accept.take() {
            // Wake the blocking `listener.accept()` call so the thread exits promptly.
            let _ = TcpStream::connect_timeout(&self.addr, Duration::from_millis(200));
            let _ = handle.join();
        }
    }
}

/// How long the accept loop waits after `failures` accept errors in a row.
pub(crate) fn accept_backoff(failures: u32) -> Duration {
    Duration::from_millis(10u64 << failures.saturating_sub(1).min(7)).min(Duration::from_secs(1))
}

/// Splits an `http://` or `https://` URL into `(origin, path_and_query, canonical_host)`.
/// Rejects userinfo (`@`), fragments (`#`), whitespace, control characters, and empty hosts.
pub fn split_origin_and_path(url: &str) -> Result<(String, String, String), String> {
    if url.is_empty()
        || url.contains('#')
        || url.contains('\\')
        || url
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
    {
        return Err("invalid URL".into());
    }
    let uri: ureq::http::Uri = url.parse().map_err(|_| "invalid URL".to_owned())?;
    let scheme = uri
        .scheme_str()
        .map(str::to_ascii_lowercase)
        .filter(|s| s == "http" || s == "https")
        .ok_or_else(|| "URL must use http:// or https://".to_owned())?;
    let authority = uri
        .authority()
        .ok_or_else(|| "URL has no host".to_owned())?;
    if authority.as_str().contains('@') {
        return Err("URL must not contain userinfo".into());
    }
    let host =
        canonical_host(authority.host()).ok_or_else(|| "URL has an invalid host".to_owned())?;
    let port_part = match authority.port_u16() {
        Some(0) => return Err("URL has port 0".into()),
        Some(p) => format!(":{p}"),
        None => {
            // Reject malformed port syntax like `example.com:` or `example.com:abc`.
            if authority.as_str().len() != authority.host().len() {
                return Err("URL has an invalid port".into());
            }
            String::new()
        }
    };
    let origin_host = if host.contains(':') {
        format!("[{host}]")
    } else {
        host.clone()
    };
    let origin = format!("{scheme}://{origin_host}{port_part}");
    let path_and_query = uri
        .path_and_query()
        .map_or("/", |pq| pq.as_str())
        .to_owned();
    Ok((origin, path_and_query, host))
}

fn parse_origin(raw: &str) -> Result<(String, String), String> {
    let (origin, path_and_query, host) = split_origin_and_path(raw)?;
    if path_and_query != "/" {
        return Err("upstream origin must not contain a path or query".into());
    }
    Ok((origin, host))
}

fn new_placeholder() -> String {
    format!("{PLACEHOLDER_PREFIX}{}", sys::random_hex(16))
}

/// Normalizes a hostname or bracketed IPv6 literal to canonical lowercase without trailing dot.
fn canonical_host(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty()
        || raw.contains('*')
        || raw.contains('@')
        || raw
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
    {
        return None;
    }
    if let Some(inner) = raw.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        return inner
            .parse::<std::net::Ipv6Addr>()
            .ok()
            .map(|ip| ip.to_string());
    }
    if raw.contains('[') || raw.contains(']') {
        return None;
    }
    if raw.contains(':') {
        return raw
            .parse::<std::net::Ipv6Addr>()
            .ok()
            .map(|ip| ip.to_string());
    }
    let host = raw.trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() || host.len() > 253 {
        return None;
    }
    let label_ok = |l: &str| {
        !l.is_empty()
            && !l.starts_with('-')
            && !l.ends_with('-')
            && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    };
    host.split('.').all(label_ok).then_some(host)
}

fn valid_header_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name.bytes().all(|b| {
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
        })
}

fn is_hop_by_hop_header(lower: &str) -> bool {
    matches!(
        lower,
        "host"
            | "connection"
            | "keep-alive"
            | "proxy-authenticate"
            | "proxy-authorization"
            | "proxy-connection"
            | "te"
            | "trailer"
            | "transfer-encoding"
            | "upgrade"
            | "content-length"
            | TARGET_URL_HEADER
    )
}

fn valid_swappable_header_name(name: &str) -> bool {
    valid_header_name(name) && !is_hop_by_hop_header(&name.to_ascii_lowercase())
}

/// RFC 9110 §5.5: header field values may contain HTAB and visible ASCII / obs-text, never CR/LF/CTL.
fn valid_header_value(value: &str) -> bool {
    !value.bytes().any(|b| (b < 0x20 && b != b'\t') || b == 0x7f)
}

/// Constant-time token comparison over fixed-length SHA-256 digests so neither content nor
/// length leaks through timing.
fn token_matches(candidate: &str, expected: &str) -> bool {
    let a = ring::digest::digest(&ring::digest::SHA256, candidate.as_bytes());
    let b = ring::digest::digest(&ring::digest::SHA256, expected.as_bytes());
    let mut diff = 0u8;
    for (x, y) in a.as_ref().iter().zip(b.as_ref().iter()) {
        diff |= x ^ y;
    }
    std::hint::black_box(diff) == 0
}

fn split_host_port(authority: &str) -> Option<(&str, Option<u16>)> {
    if let Some(rest) = authority.strip_prefix('[') {
        let (host, after) = rest.split_once(']')?;
        if after.is_empty() {
            Some((host, None))
        } else {
            let port = after.strip_prefix(':')?.parse::<u16>().ok()?;
            Some((host, Some(port)))
        }
    } else if let Some((host, port_str)) = authority.rsplit_once(':') {
        if host.contains(':') {
            return None;
        }
        let port = port_str.parse::<u16>().ok()?;
        Some((host, Some(port)))
    } else {
        Some((authority, None))
    }
}

fn valid_loopback_host(header: &str, listen_port: u16) -> bool {
    if !crate::hooks::is_loopback_host(header) {
        return false;
    }
    let Some((_, port)) = split_host_port(header.trim()) else {
        return false;
    };
    port.is_none_or(|p| p == listen_port)
}

/// Splits an auth header into `(optional_scheme_prefix, token)` if formatted as `<Scheme> <token>`,
/// or `(None, whole_value)` otherwise.
pub(crate) fn split_auth_scheme(value: &str) -> (Option<&str>, &str) {
    let trimmed = value.trim();
    if let Some((scheme, rest)) = trimmed.split_once([' ', '\t']) {
        let rest = rest.trim();
        if !scheme.is_empty()
            && !rest.is_empty()
            && !rest.contains(char::is_whitespace)
            && scheme
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        {
            return (Some(scheme), rest);
        }
    }
    (None, trimmed)
}

/// Verifies `incoming_value` contains `expected_placeholder` (either directly or after a single
/// auth scheme prefix such as `Bearer`), returning the scheme prefix if present.
fn verify_placeholder_header<'a>(
    incoming_value: &'a str,
    expected_placeholder: &str,
) -> Option<Option<&'a str>> {
    let (scheme, token) = split_auth_scheme(incoming_value);
    if token_matches(token, expected_placeholder) {
        Some(scheme)
    } else if scheme.is_some() && token_matches(incoming_value.trim(), expected_placeholder) {
        Some(None)
    } else {
        None
    }
}

fn format_swapped_header(scheme_prefix: Option<&str>, resolved_secret: &str) -> String {
    match scheme_prefix {
        Some(scheme) => {
            let prefix_with_space = format!("{scheme} ");
            let begin = resolved_secret.get(..prefix_with_space.len());
            if begin.is_some_and(|begin| begin.eq_ignore_ascii_case(&prefix_with_space)) {
                resolved_secret.to_owned()
            } else {
                format!("{scheme} {resolved_secret}")
            }
        }
        None => resolved_secret.to_owned(),
    }
}

/// Validates an upstream target URL against scheme policy, `allowed_hosts`, and SSRF rules.
fn validate_upstream_url(
    url: &str,
    allowed_hosts: &[String],
    policy: Policy,
) -> Result<String, &'static str> {
    if url.is_empty()
        || url.contains('#')
        || url.contains('\\')
        || url
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
    {
        return Err("invalid upstream url");
    }
    let uri: ureq::http::Uri = url.parse().map_err(|_| "invalid upstream url")?;
    let scheme = uri
        .scheme_str()
        .map(str::to_ascii_lowercase)
        .ok_or("missing upstream scheme")?;
    match scheme.as_str() {
        "https" => {}
        "http" if !policy.https_only => {}
        _ => return Err("upstream scheme not allowed"),
    }
    let authority = uri.authority().ok_or("missing upstream host")?;
    if authority.as_str().contains('@') {
        return Err("userinfo not allowed in upstream url");
    }
    if authority.port_u16() == Some(0) {
        return Err("invalid upstream port");
    }
    if authority.port_u16().is_none() && authority.as_str().len() != authority.host().len() {
        return Err("invalid upstream port");
    }
    let host = canonical_host(authority.host()).ok_or("invalid upstream host")?;
    if !allowed_hosts.iter().any(|h| h == &host) {
        return Err("upstream host not allowed");
    }
    if policy.enforce_ssrf {
        if host == "localhost"
            || host.ends_with(".localhost")
            || host.ends_with(".local")
            || host.ends_with(".internal")
        {
            return Err("local/private upstream host blocked");
        }
        if let Ok(ip) = host.parse::<IpAddr>()
            && proto::net::is_non_public_ip(ip)
        {
            return Err("non-public upstream ip blocked");
        }
    }
    Ok(url.to_owned())
}

/// Resolves a redirect `Location` header relative to `current_url`.
fn resolve_redirect(current_url: &str, location: &str) -> Option<String> {
    let location = location.trim();
    if location.is_empty()
        || location
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
    {
        return None;
    }
    if (location.len() >= 7 && location.as_bytes()[..7].eq_ignore_ascii_case(b"http://"))
        || (location.len() >= 8 && location.as_bytes()[..8].eq_ignore_ascii_case(b"https://"))
    {
        return Some(location.to_owned());
    }
    let first_seg = location.split(['/', '?', '#']).next().unwrap_or("");
    if first_seg.contains(':') {
        return None;
    }
    let (scheme, rest) = current_url.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    let authority = rest.split(['/', '?', '#']).next()?;
    if location.starts_with("//") {
        return Some(format!("{scheme}:{location}"));
    }
    if location.starts_with('/') {
        return Some(format!("{scheme}://{authority}{location}"));
    }
    let base_path = rest.split(['?', '#']).next().unwrap_or(authority);
    if location.starts_with('?') {
        return Some(format!("{scheme}://{base_path}{location}"));
    }
    if let Some(i) = base_path.rfind('/') {
        Some(format!("{scheme}://{}{location}", &base_path[..=i]))
    } else {
        Some(format!("{scheme}://{authority}/{location}"))
    }
}

/// Custom `ureq` resolver that resolves DNS once and pins only validated public IP addresses,
/// eliminating DNS-rebinding TOCTOU between validation and TCP connect.
#[derive(Debug, Default)]
struct PublicOnlyResolver<R = ureq::unversioned::resolver::DefaultResolver> {
    inner: R,
}

impl<R: ureq::unversioned::resolver::Resolver> ureq::unversioned::resolver::Resolver
    for PublicOnlyResolver<R>
{
    fn resolve(
        &self,
        uri: &ureq::http::Uri,
        config: &ureq::config::Config,
        timeout: ureq::unversioned::transport::NextTimeout,
    ) -> Result<ureq::unversioned::resolver::ResolvedSocketAddrs, ureq::Error> {
        let addrs = self.inner.resolve(uri, config, timeout)?;
        if addrs.is_empty() {
            return Err(ureq::Error::HostNotFound);
        }
        let host = uri.host().unwrap_or("<unknown>");
        for addr in &addrs {
            if proto::net::is_non_public_ip(addr.ip()) {
                return Err(ureq::Error::Io(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!(
                        "refused upstream `{host}` (resolved to non-public IP {})",
                        addr.ip()
                    ),
                )));
            }
        }
        Ok(addrs)
    }
}

fn parse_proxy_route(target: &str) -> Result<(&str, String), (u16, &'static str)> {
    let rest = target.strip_prefix("/proxy/").ok_or((404, "not found"))?;
    let (grant_id, suffix) = match rest.find(['/', '?']) {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, ""),
    };
    if grant_id.is_empty() || !grant_id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err((403, "forbidden"));
    }
    if suffix.starts_with("//") || suffix.contains('#') || suffix.contains('\\') {
        return Err((400, "invalid proxy path"));
    }
    let normalized_suffix = if suffix.is_empty() {
        "/".to_owned()
    } else if suffix.starts_with('?') {
        format!("/{suffix}")
    } else {
        suffix.to_owned()
    };
    Ok((grant_id, normalized_suffix))
}

struct RawHead {
    method: String,
    target: String,
    version: String,
    length: usize,
    headers: Vec<(String, String)>,
    origin: Option<String>,
    host: Option<String>,
    target_url_override: Option<String>,
}

type HeadReader<'a> = BufReader<io::Take<&'a TcpStream>>;
type HttpErr = (u16, &'static str);

fn read_head(stream: &TcpStream) -> Result<(RawHead, HeadReader<'_>), HttpErr> {
    let mut reader = BufReader::new(stream.take(MAX_HEAD));
    let mut first = String::new();
    let n = reader
        .read_line(&mut first)
        .map_err(|_| (400, "bad request"))?;
    if n == 0 || !first.ends_with('\n') {
        return Err((400, "bad request"));
    }
    let first_trimmed = first
        .strip_suffix('\n')
        .map(|s| s.strip_suffix('\r').unwrap_or(s))
        .ok_or((400, "bad request"))?;
    if first_trimmed.contains('\r') {
        return Err((400, "bad request"));
    }
    let mut parts = first_trimmed.split_whitespace();
    let method = parts.next().unwrap_or("").to_owned();
    let target = parts.next().unwrap_or("").to_owned();
    let version = parts.next().unwrap_or("").to_owned();
    if method.is_empty() || target.is_empty() || parts.next().is_some() {
        return Err((400, "bad request"));
    }
    let mut length = None;
    let mut origin = None;
    let mut host = None;
    let mut target_url_override = None;
    let mut headers = Vec::new();
    loop {
        let mut line = String::new();
        let n = reader
            .read_line(&mut line)
            .map_err(|_| (400, "bad request"))?;
        if n == 0 || !line.ends_with('\n') {
            return Err((400, "bad header"));
        }
        let body = line
            .strip_suffix('\n')
            .map(|s| s.strip_suffix('\r').unwrap_or(s))
            .ok_or((400, "bad header"))?;
        if body.contains('\r') {
            return Err((400, "bad header"));
        }
        if body.is_empty() {
            break;
        }
        let Some((raw_name, raw_value)) = body.split_once(':') else {
            return Err((400, "bad header"));
        };
        let name = raw_name.trim();
        let value = raw_value.trim();
        if !valid_header_name(name) || !valid_header_value(value) {
            return Err((400, "bad header"));
        }
        let lower = name.to_ascii_lowercase();
        match lower.as_str() {
            "content-length" => {
                if length.is_some() {
                    return Err((400, "duplicate content-length"));
                }
                if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
                    return Err((400, "bad content-length"));
                }
                length = Some(value.parse().map_err(|_| (400, "bad content-length"))?);
            }
            "transfer-encoding" => return Err((411, "content-length required")),
            "origin" => {
                if origin.is_some() {
                    return Err((400, "duplicate origin"));
                }
                origin = Some(value.to_owned());
            }
            "host" => {
                if host.is_some() {
                    return Err((400, "duplicate host"));
                }
                host = Some(value.to_owned());
            }
            TARGET_URL_HEADER => {
                if target_url_override.is_some() {
                    return Err((400, "duplicate target header"));
                }
                target_url_override = Some(value.to_owned());
            }
            _ => {}
        }
        headers.push((name.to_owned(), value.to_owned()));
    }
    Ok((
        RawHead {
            method,
            target,
            version,
            length: length.unwrap_or(0),
            headers,
            origin,
            host,
            target_url_override,
        },
        reader,
    ))
}

fn read_body(reader: HeadReader<'_>, len: usize) -> Result<Vec<u8>, HttpErr> {
    if len == 0 {
        return Ok(Vec::new());
    }
    let buffered = reader.buffer().to_vec();
    let stream = reader.into_inner().into_inner();
    let mut body = Vec::with_capacity(len);
    let take_buf = buffered.len().min(len);
    body.extend_from_slice(&buffered[..take_buf]);
    if body.len() < len {
        let remaining = len - body.len();
        let mut tail = vec![0u8; remaining];
        stream
            .take(remaining as u64)
            .read_exact(&mut tail)
            .map_err(|_| (400, "incomplete body"))?;
        body.extend_from_slice(&tail);
    }
    Ok(body)
}

fn push_scrub_variants(out: &mut Vec<(String, String)>, secret_name: &str, raw: &str) {
    if raw.is_empty() {
        return;
    }
    out.push((secret_name.to_owned(), raw.to_owned()));
    let (scheme, inner) = split_auth_scheme(raw);
    if scheme.is_some() && inner.len() >= 4 && inner != raw {
        out.push((secret_name.to_owned(), inner.to_owned()));
    }
}

fn scrub_str(text: &str, secrets: &[(String, String)]) -> String {
    if secrets.is_empty() || text.is_empty() {
        return text.to_owned();
    }
    let pairs: Vec<(&str, &str)> = secrets
        .iter()
        .map(|(n, v)| (n.as_str(), v.as_str()))
        .collect();
    proto::secrets::scrub(text, &pairs)
}

/// Replaces every form of the secrets (see [`proto::secrets::scrub_forms`]) in bytes that come
/// in pieces, longest form first. What may still become a form with the next piece (a proper
/// prefix of one, or the start of a multi-byte character) is held back, so the carry stays
/// shorter than the longest form and a character is never cut between two outputs.
struct ByteScrubber {
    /// `(form, marker)`, longest form first.
    patterns: Vec<(Vec<u8>, Vec<u8>)>,
    starts: [bool; 256],
    carry: Vec<u8>,
}

impl ByteScrubber {
    fn new(secrets: &[(String, String)]) -> Self {
        let pairs: Vec<(&str, &str)> = secrets
            .iter()
            .map(|(n, v)| (n.as_str(), v.as_str()))
            .collect();
        let patterns: Vec<(Vec<u8>, Vec<u8>)> = proto::secrets::scrub_forms(&pairs)
            .into_iter()
            .map(|(form, name)| (form.into_bytes(), proto::secrets::marker(name).into_bytes()))
            .collect();
        let mut starts = [false; 256];
        for (form, _) in &patterns {
            starts[usize::from(form[0])] = true;
        }
        Self {
            patterns,
            starts,
            carry: Vec::new(),
        }
    }

    /// The scrubbed text of `input`, less what is held back.
    fn push(&mut self, input: &[u8]) -> Vec<u8> {
        self.run(input, false)
    }

    /// What is held back, at the end of the stream.
    fn finish(&mut self) -> Vec<u8> {
        self.run(&[], true)
    }

    fn run(&mut self, input: &[u8], end: bool) -> Vec<u8> {
        let joined;
        let buf = if self.carry.is_empty() {
            input
        } else {
            joined = [self.carry.as_slice(), input].concat();
            &joined
        };
        let mut out = Vec::with_capacity(buf.len());
        let mut i = 0;
        while i < buf.len() {
            let b = buf[i];
            let rest = &buf[i..];
            if self.starts[usize::from(b)] {
                // A longer form may still come out of the next piece, even when a shorter one
                // is already whole here.
                if !end
                    && self
                        .patterns
                        .iter()
                        .any(|(f, _)| f.len() > rest.len() && f.starts_with(rest))
                {
                    break;
                }
                if let Some((form, marker)) =
                    self.patterns.iter().find(|(f, _)| rest.starts_with(f))
                {
                    out.extend_from_slice(marker);
                    i += form.len();
                    continue;
                }
            }
            if !end && utf8_len(b) > rest.len() {
                break;
            }
            out.push(b);
            i += 1;
        }
        self.carry = buf[i..].to_vec();
        out
    }
}

/// How many bytes the character starting with `lead` has (1 for any other byte).
fn utf8_len(lead: u8) -> usize {
    match lead {
        0xF0..=0xF7 => 4,
        0xE0..=0xEF => 3,
        0xC0..=0xDF => 2,
        _ => 1,
    }
}

fn scrub_body(body: Vec<u8>, secrets: &[(String, String)]) -> Vec<u8> {
    if secrets.is_empty() || body.is_empty() {
        return body;
    }
    let mut scrubber = ByteScrubber::new(secrets);
    let mut out = scrubber.push(&body);
    out.extend(scrubber.finish());
    out
}

fn handle_connection(stream: &TcpStream, ctx: &ProxyCtx) {
    let _ = stream.set_read_timeout(Some(READ_TIMEOUT));
    let _ = stream.set_write_timeout(Some(UPSTREAM_TIMEOUT));
    let (head, reader) = match read_head(stream) {
        Ok(parsed) => parsed,
        Err((status, msg)) => {
            write_error(stream, status, msg);
            return;
        }
    };
    if head.origin.is_some() {
        write_error(stream, 403, "origin not allowed");
        return;
    }
    match head.host.as_deref() {
        Some(host) if !valid_loopback_host(host, ctx.port) => {
            write_error(stream, 403, "forbidden host");
            return;
        }
        None if head.version.eq_ignore_ascii_case("HTTP/1.1") => {
            write_error(stream, 400, "missing host");
            return;
        }
        _ => {}
    }
    if !matches!(
        head.method.as_str(),
        "GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "HEAD" | "OPTIONS"
    ) {
        write_error(stream, 405, "method not allowed");
        return;
    }
    let (grant_id, suffix) = match parse_proxy_route(&head.target) {
        Ok(route) => route,
        Err((status, msg)) => {
            write_error(stream, status, msg);
            return;
        }
    };
    let grant = {
        let table = ctx.grants.read().unwrap_or_else(|e| e.into_inner());
        table.get(grant_id).cloned()
    };
    let Some(grant) = grant else {
        write_error(stream, 403, "forbidden");
        return;
    };

    // 1. Authenticate primary placeholder in constant time.
    let matching_primary: Vec<&str> = head
        .headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case(&grant.header_name_lower))
        .map(|(_, v)| v.as_str())
        .collect();
    if matching_primary.len() != 1 {
        write_error(stream, 403, "forbidden");
        return;
    }
    let Some(primary_scheme) = verify_placeholder_header(matching_primary[0], &grant.placeholder)
    else {
        write_error(stream, 403, "forbidden");
        return;
    };

    // Verify any extra swapped headers present in the incoming request.
    let mut matched_extras: Vec<(&ExtraHeader, Option<&str>)> = Vec::new();
    for extra in &grant.extra_headers {
        let vals: Vec<&str> = head
            .headers
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case(&extra.header_name_lower))
            .map(|(_, v)| v.as_str())
            .collect();
        if vals.is_empty() {
            continue;
        }
        if vals.len() != 1 {
            write_error(stream, 403, "forbidden");
            return;
        }
        let Some(scheme) = verify_placeholder_header(vals[0], &extra.placeholder) else {
            write_error(stream, 403, "forbidden");
            return;
        };
        matched_extras.push((extra, scheme));
    }

    // 2. Validate upstream URL before resolving any secret or reading the body.
    let raw_target = match &head.target_url_override {
        Some(explicit) => explicit.clone(),
        None => format!("{}{}", grant.upstream_origin, suffix),
    };
    let upstream_url = match validate_upstream_url(&raw_target, &grant.allowed_hosts, ctx.policy) {
        Ok(url) => url,
        Err(why) => {
            write_error(stream, 403, why);
            return;
        }
    };

    // 3. Enforce bounded request body size and read request body.
    if head.length > ctx.max_req_body {
        write_error(stream, 413, "request body too large");
        return;
    }
    let req_body = match read_body(reader, head.length) {
        Ok(b) => b,
        Err((status, msg)) => {
            write_error(stream, status, msg);
            return;
        }
    };

    // 4. Resolve real secrets on demand (never persisted).
    let primary_secret = match (grant.resolver)() {
        Ok(secret) if !secret.is_empty() => secret,
        _ => {
            write_error(stream, 502, "credential unavailable");
            return;
        }
    };
    let primary_wire_value = format_swapped_header(primary_scheme, &primary_secret);
    if !valid_header_value(&primary_wire_value) {
        write_error(stream, 502, "invalid resolved credential");
        return;
    }

    let mut secrets_to_scrub: Vec<(String, String)> = Vec::new();
    push_scrub_variants(&mut secrets_to_scrub, &grant.secret_name, &primary_secret);

    let mut resolved_extras: Vec<(String, String)> = Vec::with_capacity(matched_extras.len());
    for (extra, scheme) in matched_extras {
        let secret = match (extra.resolver)() {
            Ok(s) if !s.is_empty() => s,
            _ => {
                write_error(stream, 502, "credential unavailable");
                return;
            }
        };
        let wire_value = format_swapped_header(scheme, &secret);
        if !valid_header_value(&wire_value) {
            write_error(stream, 502, "invalid resolved credential");
            return;
        }
        if extra.scrub && secret.len() >= 4 {
            push_scrub_variants(&mut secrets_to_scrub, &extra.secret_name, &secret);
        }
        resolved_extras.push((extra.header_name.clone(), wire_value));
    }
    // A grant is revoked before its key is changed for another server's: one that is gone by now
    // may have read the new key.
    let revoked = {
        let table = ctx.grants.read().unwrap_or_else(|e| e.into_inner());
        !table.contains_key(grant_id)
    };
    if revoked {
        write_error(stream, 403, "forbidden");
        return;
    }

    // 5. Build outbound request with ureq, replacing ONLY the allowed placeholder header(s).
    let response = match forward_upstream(
        ctx.policy,
        &head.method,
        &upstream_url,
        &head.headers,
        &grant.header_name,
        &primary_wire_value,
        &resolved_extras,
        &req_body,
    ) {
        Ok(resp) => resp,
        Err((status, msg)) => {
            write_error(stream, status, &msg);
            return;
        }
    };

    // 6. Reject redirects to disallowed hosts or private IPs.
    let status_code = response.status().as_u16();
    if (300..400).contains(&status_code)
        && let Some(location) = response
            .headers()
            .get("location")
            .and_then(|v| v.to_str().ok())
    {
        let allowed = resolve_redirect(&upstream_url, location).is_some_and(|next| {
            validate_upstream_url(&next, &grant.allowed_hosts, ctx.policy).is_ok()
        });
        if !allowed {
            write_error(stream, 403, "redirect to disallowed target");
            return;
        }
    }

    // 7. Collect and scrub response headers before consuming body.
    let mut out_headers: Vec<(String, String)> = Vec::new();
    for (name, val) in response.headers() {
        let lower = name.as_str().to_ascii_lowercase();
        if is_hop_by_hop_header(&lower) {
            continue;
        }
        if let Ok(raw_val) = val.to_str() {
            let scrubbed = scrub_str(raw_val, &secrets_to_scrub);
            if valid_header_value(&scrubbed) {
                out_headers.push((name.as_str().to_owned(), scrubbed));
            }
        }
    }

    // 8a. A server-sent event stream goes through as it comes, line by line, scrubbed. It ends
    // when the upstream closes it, when it is idle too long, or when the engine goes away.
    let is_stream = out_headers.iter().any(|(n, v)| {
        n.eq_ignore_ascii_case("content-type")
            && v.trim_start()
                .to_ascii_lowercase()
                .starts_with("text/event-stream")
    });
    if is_stream {
        out_headers.retain(|(n, _)| !n.eq_ignore_ascii_case("content-length"));
        stream_response(
            stream,
            status_code,
            &out_headers,
            response.into_body().into_reader(),
            &secrets_to_scrub,
        );
        return;
    }

    // 8b. Cap response body size (bounded memory) and time, and scrub secrets from the body.
    let mut raw_resp_body = Vec::new();
    let limit = (ctx.max_resp_body as u64).saturating_add(1);
    let deadline = Instant::now() + UPSTREAM_TIMEOUT;
    let mut reader = response.into_body().into_reader().take(limit);
    let mut chunk = [0u8; 16 * 1024];
    loop {
        match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => raw_resp_body.extend_from_slice(&chunk[..n]),
            Err(_) => {
                write_error(stream, 502, "failed reading upstream response");
                return;
            }
        }
        if Instant::now() >= deadline {
            write_error(stream, 502, "upstream response too slow");
            return;
        }
    }
    if raw_resp_body.len() > ctx.max_resp_body {
        write_error(stream, 502, "upstream response too large");
        return;
    }
    let clean_body = scrub_body(raw_resp_body, &secrets_to_scrub);

    write_response(stream, status_code, &out_headers, &clean_body);
}

/// Most a streamed response may carry in all; past it the stream ends.
const MAX_STREAM_BYTES: usize = 256 * 1024 * 1024;
/// How long a streamed response may be silent before it ends.
const STREAM_IDLE: Duration = Duration::from_secs(60);

fn stream_response(
    mut stream: &TcpStream,
    status: u16,
    headers: &[(String, String)],
    mut upstream: impl Read,
    secrets: &[(String, String)],
) {
    let mut head = format!("HTTP/1.1 {status} {}\r\n", reason_phrase(status));
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("connection: close\r\n\r\n");
    if stream.write_all(head.as_bytes()).is_err() {
        return;
    }
    let mut scrubber = ByteScrubber::new(secrets);
    let mut chunk = [0u8; 16 * 1024];
    let mut total = 0usize;
    loop {
        let n = match upstream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        total += n;
        if total > MAX_STREAM_BYTES {
            break;
        }
        if stream.write_all(&scrubber.push(&chunk[..n])).is_err() {
            return;
        }
    }
    let _ = stream.write_all(&scrubber.finish());
}

/// Settings of the client that reaches the upstream. It never uses a proxy from the
/// environment (`ALL_PROXY`, `HTTPS_PROXY`, ...): the address checks in [`PublicOnlyResolver`]
/// are on the target, and with a proxy they would be on the proxy. A stream is bounded by how
/// long it is idle, not by its total length.
fn upstream_config(policy: Policy) -> ureq::config::Config {
    ureq::Agent::config_builder()
        .proxy(None)
        .http_status_as_error(false)
        .max_redirects(0)
        .https_only(policy.https_only)
        .timeout_resolve(Some(UPSTREAM_TIMEOUT))
        .timeout_connect(Some(UPSTREAM_TIMEOUT))
        .timeout_send_request(Some(UPSTREAM_TIMEOUT))
        .timeout_recv_response(Some(UPSTREAM_TIMEOUT))
        .timeout_per_read(Some(STREAM_IDLE))
        .build()
}

#[allow(clippy::too_many_arguments)]
fn forward_upstream(
    policy: Policy,
    method: &str,
    url: &str,
    incoming_headers: &[(String, String)],
    primary_header_name: &str,
    primary_wire_value: &str,
    extra_wire_headers: &[(String, String)],
    body: &[u8],
) -> Result<ureq::http::Response<ureq::Body>, (u16, String)> {
    let config = upstream_config(policy);
    let agent = if policy.enforce_ssrf {
        let resolver: PublicOnlyResolver = PublicOnlyResolver::default();
        ureq::Agent::with_parts(
            config,
            ureq::unversioned::transport::DefaultConnector::default(),
            resolver,
        )
    } else {
        ureq::Agent::new_with_config(config)
    };

    let primary_lower = primary_header_name.to_ascii_lowercase();
    let mut builder = ureq::http::Request::builder().method(method).uri(url);
    for (name, value) in incoming_headers {
        let lower = name.to_ascii_lowercase();
        if is_hop_by_hop_header(&lower)
            || lower == primary_lower
            // Only an encoding that is undone here can be scrubbed: the HTTP client names its own.
            || lower == "accept-encoding"
            || extra_wire_headers
                .iter()
                .any(|(en, _)| en.eq_ignore_ascii_case(&lower))
        {
            continue;
        }
        builder = builder.header(name.as_str(), value.as_str());
    }
    builder = builder.header(primary_header_name, primary_wire_value);
    for (name, value) in extra_wire_headers {
        builder = builder.header(name.as_str(), value.as_str());
    }

    let request = builder
        .body(body.to_vec())
        .map_err(|_| (400, "invalid upstream request".to_owned()))?;
    agent.run(request).map_err(|err| match err {
        ureq::Error::Io(ref io_err) if io_err.kind() == io::ErrorKind::PermissionDenied => {
            (403, "non-public upstream ip blocked".to_owned())
        }
        other => (502, format!("upstream request failed: {other}")),
    })
}

fn reason_phrase(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        204 => "No Content",
        301 => "Moved Permanently",
        302 => "Found",
        303 => "See Other",
        304 => "Not Modified",
        307 => "Temporary Redirect",
        308 => "Permanent Redirect",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        411 => "Length Required",
        413 => "Payload Too Large",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "Status",
    }
}

fn write_error(mut stream: &TcpStream, status: u16, message: &str) {
    let body = serde_json::json!({"error": message}).to_string();
    let head = format!(
        "HTTP/1.1 {status} {}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        reason_phrase(status),
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body.as_bytes());
}

fn write_response(mut stream: &TcpStream, status: u16, headers: &[(String, String)], body: &[u8]) {
    let mut head = format!("HTTP/1.1 {status} {}\r\n", reason_phrase(status));
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str(&format!(
        "content-length: {}\r\nconnection: close\r\n\r\n",
        body.len()
    ));
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct CapturedRequest {
        method: String,
        target: String,
        headers: Vec<(String, String)>,
        body: String,
    }

    struct MockUpstream {
        addr: SocketAddr,
        seen: Arc<Mutex<Vec<CapturedRequest>>>,
        stop: Arc<AtomicBool>,
        handle: Option<JoinHandle<()>>,
    }

    impl MockUpstream {
        fn start<F>(handler: F) -> Self
        where
            F: Fn(&CapturedRequest) -> (u16, Vec<(String, String)>, Vec<u8>)
                + Send
                + Sync
                + 'static,
        {
            let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let addr = listener.local_addr().unwrap();
            let seen = Arc::new(Mutex::new(Vec::new()));
            let stop = Arc::new(AtomicBool::new(false));
            let seen_bg = Arc::clone(&seen);
            let stop_bg = Arc::clone(&stop);
            let handler = Arc::new(handler);
            let handle = thread::spawn(move || {
                while !stop_bg.load(Ordering::Acquire) {
                    let Ok((mut stream, _)) = listener.accept() else {
                        break;
                    };
                    if stop_bg.load(Ordering::Acquire) {
                        break;
                    }
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                    let (head, reader) = match read_head(&stream) {
                        Ok(parsed) => parsed,
                        Err(_) => continue,
                    };
                    let body_bytes = read_body(reader, head.length).unwrap_or_default();
                    let captured = CapturedRequest {
                        method: head.method,
                        target: head.target,
                        headers: head.headers,
                        body: String::from_utf8_lossy(&body_bytes).into_owned(),
                    };
                    let (status, resp_headers, resp_body) = handler(&captured);
                    seen_bg.lock().unwrap().push(captured);
                    write_response(&stream, status, &resp_headers, &resp_body);
                    let _ = stream.flush();
                    let _ = stream.shutdown(Shutdown::Both);
                }
            });
            Self {
                addr,
                seen,
                stop,
                handle: Some(handle),
            }
        }

        fn origin(&self) -> String {
            format!("http://127.0.0.1:{}", self.addr.port())
        }

        fn seen_count(&self) -> usize {
            self.seen.lock().unwrap().len()
        }
    }

    impl Drop for MockUpstream {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
            let _ = TcpStream::connect_timeout(&self.addr, Duration::from_millis(200));
            if let Some(h) = self.handle.take() {
                let _ = h.join();
            }
        }
    }

    fn raw_request(port: u16, raw: &str) -> (u16, Vec<(String, String)>, String) {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        stream.write_all(raw.as_bytes()).unwrap();
        let mut response = Vec::new();
        stream.read_to_end(&mut response).unwrap();
        let text = String::from_utf8_lossy(&response).into_owned();
        let (head, body) = text.split_once("\r\n\r\n").expect("valid http response");
        let mut lines = head.split("\r\n");
        let status_line = lines.next().unwrap();
        let status: u16 = status_line
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse()
            .unwrap();
        let headers = lines
            .filter_map(|l| l.split_once(':'))
            .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_owned()))
            .collect();
        (status, headers, body.to_owned())
    }

    fn resolver_of(secret: &str) -> SecretResolver {
        let s = secret.to_owned();
        Arc::new(move || Ok(s.clone()))
    }

    #[test]
    fn authorized_request_injects_real_secret_and_scrubs_reflected_response() {
        let real_secret = format!("real-tok-{}", sys::random_hex(8));
        let upstream = MockUpstream::start(|req| {
            let auth = req
                .headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("authorization"))
                .map(|(_, v)| v.clone())
                .unwrap_or_default();
            let raw_tok = auth.strip_prefix("Bearer ").unwrap_or(&auth);
            // Deliberately reflect the real secret in a response header AND JSON body.
            let body = serde_json::json!({
                "path": req.target,
                "echo_body": req.body,
                "reflected_auth": auth,
                "reflected_raw": raw_tok,
            })
            .to_string();
            (
                200,
                vec![
                    ("Content-Type".into(), "application/json".into()),
                    ("X-Echo-Auth".into(), format!("got:{raw_tok}")),
                    ("Mcp-Session-Id".into(), "sess-42".into()),
                ],
                body.into_bytes(),
            )
        });

        let proxy = CredProxy::start_with_policy(Policy {
            https_only: false,
            enforce_ssrf: false,
        })
        .unwrap();
        let grant = proxy
            .register_grant(GrantSpec {
                bot: "bot-a".into(),
                secret_name: "api_token".into(),
                upstream_origin: upstream.origin(),
                allowed_hosts: vec!["127.0.0.1".into()],
                header_name: "Authorization".into(),
                resolver: resolver_of(&real_secret),
                extra_headers: Vec::new(),
            })
            .unwrap();
        assert!(grant.placeholder.starts_with(PLACEHOLDER_PREFIX));
        assert_ne!(grant.placeholder, real_secret);

        let payload = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
        let req = format!(
            "POST /proxy/{}/v1/mcp?mode=1 HTTP/1.1\r\n\
             Host: 127.0.0.1:{}\r\n\
             Authorization: Bearer {}\r\n\
             Content-Type: application/json\r\n\
             Accept-Encoding: br\r\n\
             Content-Length: {}\r\n\r\n{}",
            grant.grant_id,
            proxy.port(),
            grant.placeholder,
            payload.len(),
            payload
        );
        let (status, headers, body) = raw_request(proxy.port(), &req);
        assert_eq!(status, 200, "body={body}");

        // Upstream received the REAL secret on the wire, never the placeholder.
        let seen = upstream.seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].method, "POST");
        assert_eq!(seen[0].target, "/v1/mcp?mode=1");
        // An answer in an encoding that is not undone here could not be scrubbed.
        assert!(
            !(seen[0].headers.iter())
                .any(|(k, v)| k.eq_ignore_ascii_case("accept-encoding") && v.contains("br"))
        );
        assert_eq!(seen[0].body, payload);
        let upstream_auth = seen[0]
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("authorization"))
            .map(|(_, v)| v.as_str())
            .unwrap();
        assert_eq!(upstream_auth, format!("Bearer {real_secret}"));

        // Child receives scrubbed response body AND scrubbed response headers!
        assert!(
            !body.contains(&real_secret),
            "real secret leaked into response body: {body}"
        );
        assert!(body.contains("[secret api_token]"), "{body}");
        let echo_hdr = headers
            .iter()
            .find(|(k, _)| k == "x-echo-auth")
            .map(|(_, v)| v.as_str())
            .unwrap();
        assert!(
            !echo_hdr.contains(&real_secret),
            "real secret leaked into response header: {echo_hdr}"
        );
        assert_eq!(echo_hdr, "got:[secret api_token]");
        let mcp_sess = headers
            .iter()
            .find(|(k, _)| k == "mcp-session-id")
            .map(|(_, v)| v.as_str())
            .unwrap();
        assert_eq!(mcp_sess, "sess-42");
    }

    #[test]
    fn a_key_changed_for_another_server_while_a_request_is_on_its_way_is_not_sent_to_the_old_one() {
        let upstream = MockUpstream::start(|_| (200, Vec::new(), b"ok".to_vec()));
        let proxy = Arc::new(
            CredProxy::start_with_policy(Policy {
                https_only: false,
                enforce_ssrf: false,
            })
            .unwrap(),
        );
        let spec = |secret_name: &str, upstream_origin: String, resolver| GrantSpec {
            bot: "bot-a".into(),
            secret_name: secret_name.into(),
            upstream_origin,
            allowed_hosts: vec!["127.0.0.1".into()],
            header_name: "Authorization".into(),
            resolver,
            extra_headers: Vec::new(),
        };
        let (core, old) = (Arc::downgrade(&proxy), upstream.origin());
        let changing: SecretResolver = Arc::new(move || {
            let proxy = core.upgrade().expect("the test holds it");
            proxy.revoke_where("bot-a", |name, to| name == "k" && to == old);
            Ok("the-new-key".into())
        });
        let grant = proxy
            .register_grant(spec("k", upstream.origin(), changing))
            .unwrap();
        proxy
            .register_grant(spec("other", upstream.origin(), resolver_of("x")))
            .unwrap();
        let req = format!(
            "GET /proxy/{}/x HTTP/1.1\r\n\
             Host: 127.0.0.1:{}\r\n\
             Authorization: Bearer {}\r\n\r\n",
            grant.grant_id,
            proxy.port(),
            grant.placeholder
        );
        let (status, _, body) = raw_request(proxy.port(), &req);
        assert_eq!(status, 403, "{body}");
        assert_eq!(upstream.seen_count(), 0);
        assert_eq!(proxy.grant_count(), 1, "only the one of that secret goes");
    }

    #[test]
    fn wrong_missing_or_misplaced_placeholder_returns_403_without_calling_upstream() {
        let upstream = MockUpstream::start(|_| (200, Vec::new(), b"ok".to_vec()));
        let proxy = CredProxy::start_with_policy(Policy {
            https_only: false,
            enforce_ssrf: false,
        })
        .unwrap();
        let grant = proxy
            .register_grant(GrantSpec {
                bot: "bot-a".into(),
                secret_name: "k".into(),
                upstream_origin: upstream.origin(),
                allowed_hosts: vec!["127.0.0.1".into()],
                header_name: "X-API-Key".into(),
                resolver: resolver_of("secret-never-used"),
                extra_headers: Vec::new(),
            })
            .unwrap();

        // Missing header
        let (status, _, _) = raw_request(
            proxy.port(),
            &format!(
                "GET /proxy/{}/ping HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n\r\n",
                grant.grant_id,
                proxy.port()
            ),
        );
        assert_eq!(status, 403);

        // Wrong placeholder
        let (status, _, _) = raw_request(
            proxy.port(),
            &format!(
                "GET /proxy/{}/ping HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nX-API-Key: bate-cred-deadbeef\r\n\r\n",
                grant.grant_id,
                proxy.port()
            ),
        );
        assert_eq!(status, 403);

        // Correct placeholder placed in the WRONG header
        let (status, _, _) = raw_request(
            proxy.port(),
            &format!(
                "GET /proxy/{}/ping HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: {}\r\n\r\n",
                grant.grant_id,
                proxy.port(),
                grant.placeholder
            ),
        );
        assert_eq!(status, 403);

        assert_eq!(upstream.seen_count(), 0);
    }

    #[test]
    fn non_allowlisted_host_returns_403_and_never_resolves_secret() {
        let called = Arc::new(AtomicBool::new(false));
        let called_bg = Arc::clone(&called);
        let upstream = MockUpstream::start(|_| (200, Vec::new(), b"ok".to_vec()));
        let proxy = CredProxy::start_with_policy(Policy {
            https_only: false,
            enforce_ssrf: false,
        })
        .unwrap();
        let grant = proxy
            .register_grant(GrantSpec {
                bot: "bot-a".into(),
                secret_name: "k".into(),
                upstream_origin: "https://api.allowed.example".into(),
                allowed_hosts: vec!["api.allowed.example".into()],
                header_name: "Authorization".into(),
                resolver: Arc::new(move || {
                    called_bg.store(true, Ordering::SeqCst);
                    Ok("top-secret".into())
                }),
                extra_headers: Vec::new(),
            })
            .unwrap();

        for evil_target in [
            "https://evil.example/steal",
            "https://sub.api.allowed.example/steal",
            "https://api.allowed.example@evil.example/steal",
            &format!("{}/steal", upstream.origin()),
        ] {
            let req = format!(
                "GET /proxy/{}/steal HTTP/1.1\r\n\
                 Host: 127.0.0.1:{}\r\n\
                 Authorization: Bearer {}\r\n\
                 X-Bate-Target-Url: {evil_target}\r\n\r\n",
                grant.grant_id,
                proxy.port(),
                grant.placeholder
            );
            let (status, _, body) = raw_request(proxy.port(), &req);
            assert_eq!(status, 403, "expected 403 for {evil_target}, got {body}");
        }
        assert!(!called.load(Ordering::SeqCst), "resolver must not run");
        assert_eq!(upstream.seen_count(), 0);
    }

    #[test]
    fn ssrf_targets_and_http_downgrade_return_403_under_default_strict_policy() {
        let called = Arc::new(AtomicBool::new(false));
        let called_bg = Arc::clone(&called);
        // Default `CredProxy::start()` enforces strict HTTPS + full SSRF IP blocking!
        let proxy = CredProxy::start().unwrap();
        let grant = proxy
            .register_grant(GrantSpec {
                bot: "bot-a".into(),
                secret_name: "k".into(),
                upstream_origin: "https://api.example.com".into(),
                allowed_hosts: vec![
                    "api.example.com".into(),
                    "127.0.0.1".into(),
                    "169.254.169.254".into(),
                    "10.0.0.1".into(),
                    "localhost".into(),
                    "::1".into(),
                    "fc00::1".into(),
                ],
                header_name: "Authorization".into(),
                resolver: Arc::new(move || {
                    called_bg.store(true, Ordering::SeqCst);
                    Ok("top-secret".into())
                }),
                extra_headers: Vec::new(),
            })
            .unwrap();

        for blocked in [
            "https://127.0.0.1/admin",
            "https://169.254.169.254/latest/meta-data/",
            "https://10.0.0.1/internal",
            "https://localhost/secret",
            "https://[::1]/loopback",
            "https://[fc00::1]/ula",
            // Scheme downgrade blocked even for allowlisted public host:
            "http://api.example.com/mcp",
        ] {
            let req = format!(
                "GET /proxy/{}/x HTTP/1.1\r\n\
                 Host: 127.0.0.1:{}\r\n\
                 Authorization: Bearer {}\r\n\
                 X-Bate-Target-Url: {blocked}\r\n\r\n",
                grant.grant_id,
                proxy.port(),
                grant.placeholder
            );
            let (status, _, body) = raw_request(proxy.port(), &req);
            assert_eq!(status, 403, "expected 403 for {blocked}, got {body}");
        }
        assert!(!called.load(Ordering::SeqCst), "resolver must not run");
    }

    #[test]
    fn redirect_to_non_allowed_host_or_private_ip_is_rejected_with_403() {
        let upstream = MockUpstream::start(|req| {
            let loc = if req.target.contains("metadata") {
                "http://169.254.169.254/latest/meta-data/"
            } else {
                "https://evil.example/capture"
            };
            (302, vec![("Location".into(), loc.into())], Vec::new())
        });
        let proxy = CredProxy::start_with_policy(Policy {
            https_only: false,
            enforce_ssrf: false,
        })
        .unwrap();
        let grant = proxy
            .register_grant(GrantSpec {
                bot: "bot-a".into(),
                secret_name: "k".into(),
                upstream_origin: upstream.origin(),
                allowed_hosts: vec!["127.0.0.1".into()],
                header_name: "Authorization".into(),
                resolver: resolver_of("secret-xyz"),
                extra_headers: Vec::new(),
            })
            .unwrap();

        for path in ["/redir-evil", "/redir-metadata"] {
            let req = format!(
                "GET /proxy/{}{path} HTTP/1.1\r\n\
                 Host: 127.0.0.1:{}\r\n\
                 Authorization: Bearer {}\r\n\r\n",
                grant.grant_id,
                proxy.port(),
                grant.placeholder
            );
            let (status, _, body) = raw_request(proxy.port(), &req);
            assert_eq!(status, 403, "{path}: {body}");
        }
    }

    #[test]
    fn revoking_bot_invalidates_only_that_bots_grants() {
        let upstream = MockUpstream::start(|_| (200, Vec::new(), b"ok".to_vec()));
        let proxy = CredProxy::start_with_policy(Policy {
            https_only: false,
            enforce_ssrf: false,
        })
        .unwrap();
        let grant_a = proxy
            .register_grant(GrantSpec {
                bot: "bot-a".into(),
                secret_name: "ka".into(),
                upstream_origin: upstream.origin(),
                allowed_hosts: vec!["127.0.0.1".into()],
                header_name: "X-API-Key".into(),
                resolver: resolver_of("secret-a"),
                extra_headers: Vec::new(),
            })
            .unwrap();
        let grant_b = proxy
            .register_grant(GrantSpec {
                bot: "bot-b".into(),
                secret_name: "kb".into(),
                upstream_origin: upstream.origin(),
                allowed_hosts: vec!["127.0.0.1".into()],
                header_name: "X-API-Key".into(),
                resolver: resolver_of("secret-b"),
                extra_headers: Vec::new(),
            })
            .unwrap();
        assert_eq!(proxy.grant_count(), 2);

        let call = |g: &GrantHandle| {
            raw_request(
                proxy.port(),
                &format!(
                    "GET /proxy/{}/check HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nX-API-Key: {}\r\n\r\n",
                    g.grant_id,
                    proxy.port(),
                    g.placeholder
                ),
            )
            .0
        };
        assert_eq!(call(&grant_a), 200);
        assert_eq!(call(&grant_b), 200);

        assert_eq!(proxy.revoke_bot("bot-a"), 1);
        assert_eq!(proxy.grant_count(), 1);
        assert_eq!(call(&grant_a), 403);
        assert_eq!(call(&grant_b), 200);

        assert!(proxy.revoke_grant(&grant_b.grant_id));
        assert_eq!(call(&grant_b), 403);
    }

    #[test]
    fn request_and_response_body_caps_are_enforced() {
        let upstream = MockUpstream::start(|_| (200, Vec::new(), vec![b'x'; 256]));
        let proxy = CredProxy::start_with_limits(
            Policy {
                https_only: false,
                enforce_ssrf: false,
            },
            64,
            128,
        )
        .unwrap();
        let grant = proxy
            .register_grant(GrantSpec {
                bot: "bot-a".into(),
                secret_name: "k".into(),
                upstream_origin: upstream.origin(),
                allowed_hosts: vec!["127.0.0.1".into()],
                header_name: "X-API-Key".into(),
                resolver: resolver_of("secret-cap"),
                extra_headers: Vec::new(),
            })
            .unwrap();

        // Request body over 64 bytes -> 413 Payload Too Large, upstream not called.
        let big_req = "a".repeat(100);
        let (status, _, _) = raw_request(
            proxy.port(),
            &format!(
                "POST /proxy/{}/big HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nX-API-Key: {}\r\nContent-Length: {}\r\n\r\n{}",
                grant.grant_id,
                proxy.port(),
                grant.placeholder,
                big_req.len(),
                big_req
            ),
        );
        assert_eq!(status, 413);
        assert_eq!(upstream.seen_count(), 0);

        // Response body over 128 bytes -> 502 Bad Gateway.
        let (status, _, body) = raw_request(
            proxy.port(),
            &format!(
                "GET /proxy/{}/huge-resp HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nX-API-Key: {}\r\n\r\n",
                grant.grant_id,
                proxy.port(),
                grant.placeholder
            ),
        );
        assert_eq!(status, 502, "{body}");
    }

    #[test]
    fn origin_and_non_loopback_host_headers_are_rejected_with_403() {
        let upstream = MockUpstream::start(|_| (200, Vec::new(), b"ok".to_vec()));
        let proxy = CredProxy::start_with_policy(Policy {
            https_only: false,
            enforce_ssrf: false,
        })
        .unwrap();
        let grant = proxy
            .register_grant(GrantSpec {
                bot: "bot-a".into(),
                secret_name: "k".into(),
                upstream_origin: upstream.origin(),
                allowed_hosts: vec!["127.0.0.1".into()],
                header_name: "X-API-Key".into(),
                resolver: resolver_of("secret-csrf"),
                extra_headers: Vec::new(),
            })
            .unwrap();

        // Browser Origin header rejected.
        let (status, _, _) = raw_request(
            proxy.port(),
            &format!(
                "GET /proxy/{}/x HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nOrigin: https://evil.example\r\nX-API-Key: {}\r\n\r\n",
                grant.grant_id,
                proxy.port(),
                grant.placeholder
            ),
        );
        assert_eq!(status, 403);

        // Non-loopback Host header (DNS rebinding) rejected.
        let (status, _, _) = raw_request(
            proxy.port(),
            &format!(
                "GET /proxy/{}/x HTTP/1.1\r\nHost: evil.example:{}\r\nX-API-Key: {}\r\n\r\n",
                grant.grant_id,
                proxy.port(),
                grant.placeholder
            ),
        );
        assert_eq!(status, 403);
        assert_eq!(upstream.seen_count(), 0);
    }

    #[test]
    fn public_only_resolver_blocks_dns_resolving_to_non_public_ips() {
        use ureq::unversioned::resolver::{ResolvedSocketAddrs, Resolver};
        use ureq::unversioned::transport::NextTimeout;

        #[derive(Debug)]
        struct FixedResolver(Vec<SocketAddr>);
        impl Resolver for FixedResolver {
            fn resolve(
                &self,
                _uri: &ureq::http::Uri,
                _config: &ureq::config::Config,
                _timeout: NextTimeout,
            ) -> Result<ResolvedSocketAddrs, ureq::Error> {
                let mut out = self.empty();
                for addr in &self.0 {
                    out.push(*addr);
                }
                Ok(out)
            }
        }

        let cfg = ureq::Agent::config_builder().build();
        let uri: ureq::http::Uri = "https://rebind.example.test/mcp".parse().unwrap();
        for bad in [
            "127.0.0.1:443",
            "169.254.169.254:443",
            "10.0.0.1:443",
            "192.168.1.5:443",
            "[::1]:443",
            "[fc00::1]:443",
        ] {
            let resolver = PublicOnlyResolver {
                inner: FixedResolver(vec![bad.parse().unwrap()]),
            };
            let err = resolver
                .resolve(&uri, &cfg, NextTimeout::default())
                .unwrap_err();
            assert!(
                matches!(err, ureq::Error::Io(ref e) if e.kind() == io::ErrorKind::PermissionDenied),
                "expected PermissionDenied for {bad}, got {err:?}"
            );
        }

        let public_addr: SocketAddr = "93.184.216.34:443".parse().unwrap();
        let resolver = PublicOnlyResolver {
            inner: FixedResolver(vec![public_addr]),
        };
        let ok = resolver
            .resolve(&uri, &cfg, NextTimeout::default())
            .unwrap();
        assert_eq!(&ok[..], &[public_addr]);
    }

    #[test]
    fn binary_and_encoded_secret_reflections_are_scrubbed() {
        let secret = "s3cr3t/val+1=2";
        let secrets = vec![("tok".to_owned(), secret.to_owned())];
        // Non-UTF-8 binary payload containing raw secret bytes.
        let mut raw_bin = vec![0xff, 0xfe, b':'];
        raw_bin.extend_from_slice(secret.as_bytes());
        raw_bin.extend_from_slice(&[b':', 0x80]);
        let scrubbed_bin = scrub_body(raw_bin, &secrets);
        assert!(
            !scrubbed_bin
                .windows(secret.len())
                .any(|w| w == secret.as_bytes()),
            "raw secret remained in binary payload"
        );
        assert!(
            scrubbed_bin
                .windows(b"[secret tok]".len())
                .any(|w| w == b"[secret tok]")
        );
    }

    fn scrub_in_pieces(secrets: &[(String, String)], pieces: &[&[u8]]) -> Vec<u8> {
        let mut scrubber = ByteScrubber::new(secrets);
        let mut out = Vec::new();
        for piece in pieces {
            out.extend(scrubber.push(piece));
        }
        out.extend(scrubber.finish());
        out
    }

    #[test]
    fn a_secret_cut_at_any_offset_is_replaced_in_every_form() {
        // A multi-byte character, a quote, a slash and a plus, so the JSON and base64 forms differ.
        let secret = "t\u{f6}k\u{20ac}n/\"x+y".to_owned();
        let secrets = vec![("tok".to_owned(), secret.clone())];
        let pairs = [("tok", secret.as_str())];
        let forms = proto::secrets::scrub_forms(pairs);
        assert!(forms.len() >= 5, "{forms:?}");
        for (form, _) in forms {
            let text = format!("data: a {form} z\n");
            let bytes = text.as_bytes();
            for cut in 0..=bytes.len() {
                let out = scrub_in_pieces(&secrets, &[&bytes[..cut], &bytes[cut..]]);
                assert_eq!(
                    out, b"data: a [secret tok] z\n",
                    "form {form:?} cut at {cut}"
                );
            }
            let singles: Vec<&[u8]> = bytes.chunks(1).collect();
            assert_eq!(
                scrub_in_pieces(&secrets, &singles),
                b"data: a [secret tok] z\n",
                "form {form:?} one byte at a time"
            );
        }
    }

    #[test]
    fn a_single_line_of_three_mebibytes_passes_a_stream_with_its_secret_scrubbed() {
        let secret = format!("real-tok-{}", sys::random_hex(8));
        let secrets = vec![("api_token".to_owned(), secret.clone())];
        let mut line = vec![b'x'; 3 * 1024 * 1024];
        let at = line.len() / 2;
        line[at..at + secret.len()].copy_from_slice(secret.as_bytes());
        line.push(b'\n');
        let mut expected = line[..at].to_vec();
        expected.extend_from_slice(b"[secret api_token]");
        expected.extend_from_slice(&line[at + secret.len()..]);

        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let reader = thread::spawn(move || {
            let mut client = TcpStream::connect(("127.0.0.1", port)).unwrap();
            let mut all = Vec::new();
            client.read_to_end(&mut all).unwrap();
            all
        });
        let (conn, _) = listener.accept().unwrap();
        stream_response(
            &conn,
            200,
            &[("content-type".to_owned(), "text/event-stream".to_owned())],
            &line[..],
            &secrets,
        );
        drop(conn);
        let all = reader.join().unwrap();
        let body_at = all.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
        assert!(all[body_at..] == expected[..], "the body differs");
    }

    #[test]
    fn upstream_client_ignores_proxy_environment() {
        const CHILD: &str = "BATE_PROXY_ENV_CHILD";
        if std::env::var_os(CHILD).is_some() {
            // The default client reads the variable (so the guard is meaningful) ...
            assert!(ureq::config::Config::default().proxy().is_some());
            // ... the upstream client never does.
            for policy in [Policy::strict(), Policy::default()] {
                assert!(upstream_config(policy).proxy().is_none());
            }
            return;
        }
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "cred_proxy::tests::upstream_client_ignores_proxy_environment",
                "--test-threads=1",
            ])
            .env(CHILD, "1")
            .env("ALL_PROXY", "http://127.0.0.1:9")
            .env("HTTPS_PROXY", "http://127.0.0.1:9")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn event_stream_passes_through_line_by_line_with_secrets_scrubbed() {
        use std::sync::mpsc;
        let secret = format!("real-tok-{}", sys::random_hex(8));
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let upstream_port = listener.local_addr().unwrap().port();
        let (gate_tx, gate_rx) = mpsc::channel::<()>();
        let echo = secret.clone();
        let server = thread::spawn(move || {
            let (mut conn, _) = listener.accept().unwrap();
            let _ = conn.set_read_timeout(Some(Duration::from_secs(5)));
            let _ = read_head(&conn).unwrap();
            conn.write_all(
                b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n",
            )
            .unwrap();
            conn.write_all(format!("data: one {echo}\n\n").as_bytes())
                .unwrap();
            conn.flush().unwrap();
            // The second event is sent only after the client has read the first one, so the
            // proxy cannot be holding the response back until the upstream closes.
            gate_rx.recv().unwrap();
            conn.write_all(b"data: two\n\n").unwrap();
        });
        let proxy = CredProxy::start_with_policy(Policy {
            https_only: false,
            enforce_ssrf: false,
        })
        .unwrap();
        let grant = proxy
            .register_grant(GrantSpec {
                bot: "bot-a".into(),
                secret_name: "api_token".into(),
                upstream_origin: format!("http://127.0.0.1:{upstream_port}"),
                allowed_hosts: vec!["127.0.0.1".into()],
                header_name: "Authorization".into(),
                resolver: resolver_of(&secret),
                extra_headers: Vec::new(),
            })
            .unwrap();
        let mut client = TcpStream::connect(("127.0.0.1", proxy.port())).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        write!(
            client,
            "GET /proxy/{}/sse HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {}\r\n\r\n",
            grant.grant_id,
            proxy.port(),
            grant.placeholder
        )
        .unwrap();
        let mut reader = BufReader::new(client);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert!(line.starts_with("HTTP/1.1 200"), "{line}");
        let mut head = String::new();
        loop {
            line.clear();
            reader.read_line(&mut line).unwrap();
            if line == "\r\n" {
                break;
            }
            head.push_str(&line.to_ascii_lowercase());
        }
        assert!(head.contains("text/event-stream"), "{head}");
        assert!(!head.contains("content-length"), "{head}");
        line.clear();
        reader.read_line(&mut line).unwrap();
        assert_eq!(line, "data: one [secret api_token]\n");
        gate_tx.send(()).unwrap();
        let mut rest = String::new();
        reader.read_to_string(&mut rest).unwrap();
        assert_eq!(rest, "\ndata: two\n\n");
        server.join().unwrap();
    }

    #[test]
    fn keyed_grant_is_reused_and_only_stale_grants_are_revoked() {
        let proxy = CredProxy::start_with_policy(Policy::strict()).unwrap();
        let spec = |bot: &str, host: &str| GrantSpec {
            bot: bot.into(),
            secret_name: "t".into(),
            upstream_origin: format!("https://{host}"),
            allowed_hosts: vec![host.into()],
            header_name: "Authorization".into(),
            resolver: resolver_of("secret-value"),
            extra_headers: vec![ExtraHeaderSpec {
                header_name: "X-Key".into(),
                secret_name: "k".into(),
                resolver: resolver_of("other-value"),
                scrub: true,
            }],
        };
        let a = proxy
            .register_grant_keyed(Some("a".into()), spec("bot", "a.example.com"))
            .unwrap();
        let again = proxy
            .register_grant_keyed(Some("a".into()), spec("bot", "a.example.com"))
            .unwrap();
        assert_eq!(a, again);
        let other_bot = proxy
            .register_grant_keyed(Some("a".into()), spec("bot2", "a.example.com"))
            .unwrap();
        assert_ne!(a.grant_id, other_bot.grant_id);
        let b = proxy
            .register_grant_keyed(Some("b".into()), spec("bot", "b.example.com"))
            .unwrap();
        let unkeyed = proxy.register_grant(spec("bot", "a.example.com")).unwrap();
        assert_ne!(a.grant_id, unkeyed.grant_id);
        assert_eq!(proxy.grant_count(), 4);
        assert_eq!(
            proxy.revoke_bot_except("bot", std::slice::from_ref(&a.grant_id)),
            2
        );
        assert_eq!(proxy.grant_count(), 2);
        assert!(!proxy.revoke_grant(&b.grant_id));
        assert!(proxy.revoke_grant(&a.grant_id));
        assert!(proxy.revoke_grant(&other_bot.grant_id));
    }

    #[test]
    fn a_credential_of_any_characters_is_put_after_its_scheme() {
        let dots = "\u{2022}".repeat(8);
        assert_eq!(
            format_swapped_header(Some("Bearer"), &dots),
            format!("Bearer {dots}")
        );
        assert_eq!(
            format_swapped_header(Some("Bearer"), "bearer x"),
            "bearer x"
        );
    }

    #[test]
    fn accept_backoff_grows_and_stops_at_one_second() {
        let waits: Vec<_> = (1..=12).map(accept_backoff).collect();
        assert!(waits.windows(2).all(|w| w[0] <= w[1]));
        assert!(waits[0] >= Duration::from_millis(10));
        assert_eq!(waits[11], Duration::from_secs(1));
    }
}
