//! Signing in to MCP servers that use OAuth: finding the server's sign-in address, the
//! exchange of the browser's code for tokens, and their renewal. All of it talks to the
//! network, so none of it runs on the service's one thread. The tokens stay in the service:
//! the bot's engine talks to a local proxy (`hooks`), which adds them.

use crate::sys::{now_ms, random_hex};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(15);
/// Most bytes read of any answer from a sign-in server.
const MAX_ANSWER: u64 = 256 * 1024;

/// What the service keeps for a signed-in connector. Never sent to a window or an engine.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tokens {
    pub access: String,
    pub refresh: Option<String>,
    /// Unix ms after which `access` is no longer sent without renewing it first.
    pub expires_ms: Option<u64>,
    pub token_endpoint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revocation_endpoint: Option<String>,
    pub client_id: String,
    /// The MCP server's URL, which the tokens are for.
    pub resource: String,
}

/// A sign-in under way, from the address the browser is sent to until it comes back.
#[derive(Clone, Debug)]
pub struct Pending {
    pub bot: String,
    pub name: String,
    pub started_ms: u64,
    verifier: String,
    token_endpoint: String,
    revocation_endpoint: Option<String>,
    client_id: String,
    redirect: String,
    resource: String,
    issuer: String,
    require_iss: bool,
}

/// The scheme and the host (no port) of an address. None for one with a user name in it, or
/// with anything else that could make it read as another host than it goes to.
fn host(url: &str) -> Option<(&str, &str)> {
    let (scheme, rest) = url.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let odd = |c: char| c == '@' || c == '\\' || c.is_whitespace() || c.is_control();
    if authority.is_empty() || authority.contains(odd) {
        return None;
    }
    let port_ok = |tail: &str| {
        tail.is_empty()
            || tail
                .strip_prefix(':')
                .is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
    };
    let (host, tail) = if let Some(rest) = authority.strip_prefix('[') {
        let (inner, tail) = rest.split_once(']')?;
        inner.parse::<Ipv6Addr>().ok()?;
        (&authority[..inner.len() + 2], tail)
    } else {
        let (host, tail) = match authority.find(':') {
            Some(i) => (&authority[..i], &authority[i..]),
            None => (authority, ""),
        };
        if host.contains(['[', ']']) {
            return None;
        }
        (host, tail)
    };
    if host.is_empty() || !port_ok(tail) {
        return None;
    }
    matches!(scheme, "http" | "https").then_some((scheme, host))
}

fn is_local_ip(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_unspecified() || v4.octets()[0] == 0,
        IpAddr::V6(v6) => v6.is_loopback() || v6.is_unspecified(),
    }
}

/// An address on this Mac.
pub fn local(url: &str) -> bool {
    host(url).is_some_and(|(_, host)| {
        if let Some(ip) = host
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
            .and_then(|s| s.parse::<Ipv6Addr>().ok())
        {
            return is_local_ip(IpAddr::V6(ip));
        }
        let lower = host.trim_end_matches('.').to_ascii_lowercase();
        if lower == "localhost" || lower.ends_with(".localhost") {
            return true;
        }
        lower
            .parse::<Ipv4Addr>()
            .is_ok_and(|ip| is_local_ip(IpAddr::V4(ip)))
    })
}

/// An address is fit to send secrets to: `https`, or this Mac.
pub fn safe(url: &str) -> bool {
    local(url) || host(url).is_some_and(|(scheme, _)| scheme == "https")
}

/// As `safe`, for an address that the server at `url` named: a server elsewhere may not
/// point the service at this Mac.
fn fit(named: &str, url: &str) -> bool {
    safe(named) && (local(url) || !local(named))
}

/// `scheme://host[:port]` of a URL, and the path after it (no query or fragment, no trailing `/`).
fn split(url: &str) -> Option<(&str, &str)> {
    let start = url.find("://")? + 3;
    let end = url[start..]
        .find(['/', '?', '#'])
        .map_or(url.len(), |i| start + i);
    let rest = &url[end..];
    let path = if rest.starts_with('/') {
        rest.split(['?', '#']).next().unwrap_or("")
    } else {
        ""
    };
    Some((&url[..end], path.trim_end_matches('/')))
}

fn discovery_urls(issuer: &str) -> Option<(String, String)> {
    let (origin, path) = split(issuer)?;
    Some((
        format!("{origin}/.well-known/oauth-authorization-server{path}"),
        format!("{origin}{path}/.well-known/openid-configuration"),
    ))
}

fn agent() -> ureq::Agent {
    let config = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(TIMEOUT))
        // A redirect could carry a code or a token to another host.
        .max_redirects(0)
        .build();
    ureq::Agent::new_with_config(config)
}

fn json_of(response: ureq::http::Response<ureq::Body>, what: &str) -> Result<Value, String> {
    use std::io::Read;
    let status = response.status();
    let mut text = String::new();
    response
        .into_body()
        .into_reader()
        .take(MAX_ANSWER)
        .read_to_string(&mut text)
        .map_err(|e| format!("{what}: {e}"))?;
    if !status.is_success() {
        let shown = crate::log::redacted_head(&text, 300);
        return Err(format!("{what} answered {status}: {}", shown.trim()));
    }
    serde_json::from_str(&text).map_err(|e| format!("{what} sent a bad answer: {e}"))
}

fn get(url: &str) -> Result<Value, String> {
    let response = agent()
        .get(url)
        .header("Accept", "application/json")
        .call()
        .map_err(|e| format!("cannot reach {url}: {e}"))?;
    json_of(response, url)
}

/// Extracts `resource_metadata` from a Bearer challenge (RFC 9728 §5.1).
pub fn parse_www_authenticate_resource_metadata(header: &str) -> Option<String> {
    bearer_parameter(header, "resource_metadata")
}

/// The parameter `wanted` of the Bearer challenge in a `WWW-Authenticate` header.
/// Handles case-insensitive scheme and parameter names, quoted strings, and unquoted tokens.
fn bearer_parameter(header: &str, wanted: &str) -> Option<String> {
    let bytes = header.as_bytes();
    let mut i = 0;
    let mut challenge_start = true;
    let mut bearer = false;
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b',') {
            challenge_start |= bytes[i] == b',';
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let at_challenge_start = std::mem::replace(&mut challenge_start, false);
        // Skip stray quoted strings so parameters inside quotes cannot match.
        if bytes[i] == b'"' {
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                } else if bytes[i] == b'"' {
                    i += 1;
                    break;
                } else {
                    i += 1;
                }
            }
            continue;
        }
        let start = i;
        while i < bytes.len() && is_token_byte(bytes[i]) {
            i += 1;
        }
        if i == start {
            i += 1;
            continue;
        }
        let name = &header[start..i];
        let end = i;
        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            if at_challenge_start {
                bearer = name.eq_ignore_ascii_case("Bearer")
                    && i > end
                    && !matches!(bytes.get(i), None | Some(b','));
            }
            continue;
        }
        i += 1;
        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
            i += 1;
        }
        let value = if i < bytes.len() && bytes[i] == b'"' {
            i += 1;
            let mut out = Vec::new();
            let mut closed = false;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    out.push(bytes[i + 1]);
                    i += 2;
                } else if bytes[i] == b'"' {
                    i += 1;
                    closed = true;
                    break;
                } else {
                    out.push(bytes[i]);
                    i += 1;
                }
            }
            if !closed {
                return None;
            }
            String::from_utf8(out).ok()?
        } else {
            let vstart = i;
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b',' {
                i += 1;
            }
            header[vstart..i].to_owned()
        };
        if bearer && name.eq_ignore_ascii_case(wanted) && !value.is_empty() {
            return Some(value);
        }
    }
    None
}

fn is_token_byte(b: u8) -> bool {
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

/// What the `401` answer of `url` says of signing in: where its RFC 9728 metadata is, and the
/// `scope` it asks for.
fn probe(url: &str) -> (Option<String>, Option<String>) {
    let Ok(response) = agent()
        .get(url)
        .header("Accept", "application/json, text/event-stream")
        .call()
    else {
        return (None, None);
    };
    if response.status() != 401 {
        return (None, None);
    }
    let headers: Vec<&str> = (response.headers().get_all("www-authenticate").iter())
        .filter_map(|value| value.to_str().ok())
        .collect();
    (
        (headers.iter())
            .filter_map(|h| parse_www_authenticate_resource_metadata(h))
            .find(|meta_url| fit(meta_url, url)),
        headers.iter().find_map(|h| bearer_parameter(h, "scope")),
    )
}

/// The scopes to ask for: those the server's `401` names, else all that its metadata lists (the
/// Model Context Protocol's order). None when it names none, or not as scopes are written.
fn scope(asked: Option<String>, meta: Option<&Value>) -> Option<String> {
    let scope = asked.or_else(|| {
        let listed: Option<Vec<&str>> = meta?["scopes_supported"]
            .as_array()?
            .iter()
            .map(Value::as_str)
            .collect();
        Some(listed?.join(" "))
    })?;
    let written = |c: char| c.is_ascii_graphic() && c != '"' && c != '\\' || c == ' ';
    (!scope.trim().is_empty() && scope.len() <= 4000 && scope.chars().all(written)).then_some(scope)
}

/// A field that must be an address fit for secrets.
fn endpoint(meta: &Value, key: &str, url: &str) -> Result<String, String> {
    match meta[key].as_str() {
        Some(named) if fit(named, url) => Ok(named.to_owned()),
        Some(url) => Err(format!("`{key}` is not https: {url}")),
        None => Err(format!("the sign-in server names no `{key}`")),
    }
}

/// Finds where `url`'s server signs users in, registers this app there unless `client_id` is
/// given, and makes the address to open in the browser. `redirect` is where the browser is
/// to come back to.
pub fn begin(
    bot: &str,
    name: &str,
    url: &str,
    client_id: Option<&str>,
    redirect: &str,
) -> Result<(String, String, Pending), String> {
    if !safe(url) {
        return Err("signing in needs an https address".into());
    }
    let (origin, path) = split(url).ok_or("not a URL")?;
    // RFC 9728: check `401 WWW-Authenticate` for `resource_metadata` first, then well-known paths.
    let (meta_url, asked) = probe(url);
    let resource_meta = meta_url
        .and_then(|meta_url| get(&meta_url).ok())
        .or_else(|| {
            get(&format!(
                "{origin}/.well-known/oauth-protected-resource{path}"
            ))
            .ok()
        })
        .or_else(|| get(&format!("{origin}/.well-known/oauth-protected-resource")).ok());
    let scope = scope(asked, resource_meta.as_ref());
    let issuer = resource_meta
        .and_then(|meta| meta["authorization_servers"][0].as_str().map(str::to_owned))
        .unwrap_or_else(|| origin.to_owned());
    if !fit(&issuer, url) {
        return Err(format!("the sign-in server is not https: {issuer}"));
    }
    let (as_url, oidc_url) = discovery_urls(&issuer).ok_or("the sign-in server is not a URL")?;
    let meta = get(&as_url)
        .or_else(|_| get(&oidc_url))
        .map_err(|e| format!("this server does not say how to sign in: {e}"))?;
    if let Some(claimed) = meta.get("issuer")
        && claimed.as_str() != Some(issuer.as_str())
    {
        return Err(
            "the sign-in server's metadata issuer does not match the discovered issuer".into(),
        );
    }
    let authorize = endpoint(&meta, "authorization_endpoint", url)?;
    let token_endpoint = endpoint(&meta, "token_endpoint", url)?;
    let revocation_endpoint = meta["revocation_endpoint"]
        .as_str()
        .filter(|ep| fit(ep, url))
        .map(str::to_owned);
    let require_iss = meta["authorization_response_iss_parameter_supported"] == true;
    let client_id = match client_id {
        Some(id) => id.to_owned(),
        None => {
            let register = endpoint(&meta, "registration_endpoint", url).map_err(|_| {
                "this server does not register apps by itself: give the connector a `clientId`"
                    .to_owned()
            })?;
            let mut body = serde_json::json!({
                "client_name": "Bate",
                "redirect_uris": [redirect],
                "grant_types": ["authorization_code", "refresh_token"],
                "response_types": ["code"],
                "token_endpoint_auth_method": "none",
            });
            if let Some(scope) = &scope {
                body["scope"] = scope.as_str().into();
            }
            let response = agent()
                .post(&register)
                .header("Content-Type", "application/json")
                .send(body.to_string().as_bytes())
                .map_err(|e| format!("cannot reach {register}: {e}"))?;
            json_of(response, &register)?["client_id"]
                .as_str()
                .ok_or("the sign-in server gave no `client_id`")?
                .to_owned()
        }
    };
    let (state, verifier) = (random_hex(16), random_hex(32));
    let challenge = base64url(&sha256(verifier.as_bytes()));
    let mut address = authorize;
    address.push(if address.contains('?') { '&' } else { '?' });
    let mut fields = vec![
        ("response_type", "code"),
        ("client_id", &client_id),
        ("redirect_uri", redirect),
        ("state", &state),
        ("code_challenge", &challenge),
        ("code_challenge_method", "S256"),
        ("resource", url),
    ];
    if let Some(scope) = &scope {
        fields.push(("scope", scope));
    }
    address.push_str(&form(&fields));
    let pending = Pending {
        bot: bot.to_owned(),
        name: name.to_owned(),
        started_ms: now_ms(),
        verifier,
        token_endpoint,
        revocation_endpoint,
        client_id,
        redirect: redirect.to_owned(),
        resource: url.to_owned(),
        issuer,
        require_iss,
    };
    Ok((address, state, pending))
}

/// Why there are no new tokens. `refused`: the sign-in server said no, so the same request
/// will not do better later.
pub struct Failed {
    pub refused: bool,
    pub why: String,
}

/// Verifies the RFC 9207 `iss` callback parameter against the expected authorization server
/// issuer to defend against OAuth mix-up attacks.
pub fn verify_callback_iss(pending: &Pending, iss: Option<&str>) -> Result<(), String> {
    match iss {
        Some(got) if got == pending.issuer => Ok(()),
        Some(got) => Err(format!(
            "sign-in issuer mismatch: expected `{}`, got `{got}`",
            pending.issuer
        )),
        None if pending.require_iss => {
            Err("the sign-in server requires an `iss` parameter, but none was returned".into())
        }
        None => Ok(()),
    }
}

/// Trades the code the browser came back with for tokens, after verifying RFC 9207 `iss`.
pub fn finish(pending: &Pending, code: &str, iss: Option<&str>) -> Result<Tokens, String> {
    verify_callback_iss(pending, iss)?;
    let granted = grant(
        &pending.token_endpoint,
        pending.revocation_endpoint.as_deref(),
        &pending.client_id,
        &pending.resource,
        None,
        &[
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", &pending.redirect),
            ("code_verifier", &pending.verifier),
        ],
    );
    granted.map_err(|failed| failed.why)
}

/// New tokens for old, when the server gave a way to renew.
pub fn renew(old: &Tokens) -> Result<Tokens, Failed> {
    let refresh = old.refresh.as_deref().ok_or(Failed {
        refused: true,
        why: "sign in again".into(),
    })?;
    grant(
        &old.token_endpoint,
        old.revocation_endpoint.as_deref(),
        &old.client_id,
        &old.resource,
        Some(refresh),
        &[("grant_type", "refresh_token"), ("refresh_token", refresh)],
    )
}

/// Best-effort RFC 7009 token revocation against the server's `revocation_endpoint`.
pub fn revoke(tokens: &Tokens) {
    let Some(endpoint) = tokens.revocation_endpoint.as_deref() else {
        return;
    };
    if !fit(endpoint, &tokens.resource) {
        return;
    }
    let client = agent();
    let post = |token: &str, hint: &str| {
        if token.is_empty() {
            return;
        }
        let body = form(&[
            ("token", token),
            ("token_type_hint", hint),
            ("client_id", &tokens.client_id),
        ]);
        let _ = client
            .post(endpoint)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .send(body.as_bytes());
    };
    if let Some(refresh) = tokens.refresh.as_deref() {
        post(refresh, "refresh_token");
    }
    post(&tokens.access, "access_token");
}

fn expires_at(now: u64, seconds: u64) -> u64 {
    now.saturating_add(seconds.saturating_mul(1000))
}

fn grant(
    token_endpoint: &str,
    revocation_endpoint: Option<&str>,
    client_id: &str,
    resource: &str,
    old_refresh: Option<&str>,
    fields: &[(&str, &str)],
) -> Result<Tokens, Failed> {
    let mut all = fields.to_vec();
    all.extend([("client_id", client_id), ("resource", resource)]);
    let response = agent()
        .post(token_endpoint)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .header("Accept", "application/json")
        .send(form(&all).as_bytes())
        .map_err(|e| Failed {
            refused: false,
            why: format!("cannot reach {token_endpoint}: {e}"),
        })?;
    let refused = response.status().is_client_error();
    let answer = json_of(response, "the sign-in server").map_err(|why| Failed { refused, why })?;
    let access = answer["access_token"].as_str().ok_or(Failed {
        refused: true,
        why: "the sign-in server gave no access token".into(),
    })?;
    Ok(Tokens {
        access: access.to_owned(),
        // A server may keep the old one valid and send none.
        refresh: answer["refresh_token"]
            .as_str()
            .or(old_refresh)
            .map(str::to_owned),
        expires_ms: answer["expires_in"]
            .as_u64()
            .map(|seconds| expires_at(now_ms(), seconds)),
        token_endpoint: token_endpoint.to_owned(),
        revocation_endpoint: revocation_endpoint.map(str::to_owned),
        client_id: client_id.to_owned(),
        resource: resource.to_owned(),
    })
}

/// `a=b&c=d`, percent-encoded.
pub fn form(fields: &[(&str, &str)]) -> String {
    let encode = |text: &str| {
        text.bytes()
            .map(|b| match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                    (b as char).to_string()
                }
                _ => format!("%{b:02X}"),
            })
            .collect::<String>()
    };
    let pairs: Vec<String> = fields
        .iter()
        .map(|(key, value)| format!("{}={}", encode(key), encode(value)))
        .collect();
    pairs.join("&")
}

/// Undoes `form`'s encoding of one value (`+` is a space).
pub fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = bytes
            .get(i + 1..i + 3)
            .and_then(|h| std::str::from_utf8(h).ok());
        match (bytes[i], hex.and_then(|h| u8::from_str_radix(h, 16).ok())) {
            (b'%', Some(byte)) => {
                out.push(byte);
                i += 2;
            }
            (b'+', _) => out.push(b' '),
            (byte, _) => out.push(byte),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn sha256(data: &[u8]) -> [u8; 32] {
    // macOS's own (CommonCrypto, part of libSystem): no crate for one hash.
    unsafe extern "C" {
        fn CC_SHA256(data: *const u8, len: u32, out: *mut u8) -> *mut u8;
    }
    let mut out = [0; 32];
    // SAFETY: `data` is valid for `len` bytes (a verifier is 64) and `out` for the 32 written.
    unsafe { CC_SHA256(data.as_ptr(), data.len() as u32, out.as_mut_ptr()) };
    out
}

pub fn base64url(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let n = chunk
            .iter()
            .fold(0u32, |n, &byte| (n << 8) | u32::from(byte))
            << (8 * (3 - chunk.len()));
        for i in 0..=chunk.len() {
            out.push(ALPHABET[(n >> (18 - 6 * i)) as usize & 63] as char);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_challenge_is_the_verifiers_hash_as_the_standard_writes_it() {
        // RFC 7636, appendix B.
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        assert_eq!(
            base64url(&sha256(verifier.as_bytes())),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        assert_eq!(base64url(b"a"), "YQ");
        assert_eq!(base64url(b"ab"), "YWI");
        assert_eq!(base64url(b"abc"), "YWJj");
    }

    #[test]
    fn secrets_go_to_https_or_this_mac_only() {
        for ok in [
            "https://mcp.example.com/x",
            "http://127.0.0.1:9/x",
            "http://localhost/x",
            "http://[::1]/x",
            "http://[::1]:8080/x",
        ] {
            assert!(safe(ok), "{ok}");
        }
        for bad in [
            "http://mcp.example.com/x",
            "http://127.0.0.1.evil.com/x",
            "ftp://x",
            "http://localhost.evil.com",
            "http://localhost:1@192.168.1.1/x",
            "https://localhost@evil.com/x",
            "http://127.0.0.1\\@evil.com/x",
            "http://[::1/x",
            "HTTP://evil.com/x",
            "javascript://localhost/x",
        ] {
            assert!(!safe(bad), "{bad}");
        }
        // What a server elsewhere names may not be on this Mac.
        assert!(fit(
            "https://auth.example.com/x",
            "https://mcp.example.com/"
        ));
        assert!(fit("http://127.0.0.1:1/x", "http://localhost:2/mcp"));
        assert!(!fit("http://127.0.0.1:1/x", "https://mcp.example.com/"));
        assert!(!fit("https://localhost/x", "https://mcp.example.com/"));
        assert_eq!(
            split("https://a.com:8/mcp/v1/?x=1"),
            Some(("https://a.com:8", "/mcp/v1"))
        );
        assert_eq!(split("https://a.com"), Some(("https://a.com", "")));
        assert_eq!(form(&[("a b", "c&d=é")]), "a%20b=c%26d%3D%C3%A9");
        assert_eq!(decode("c%26d%3D%C3%A9+x%2"), "c&d=é x%2");
    }

    #[test]
    fn www_authenticate_parses_resource_metadata_and_guards_ssrf() {
        assert_eq!(
            parse_www_authenticate_resource_metadata(
                r#"Bearer resource_metadata="https://mcp.example.com/.well-known/oauth-protected-resource""#
            ),
            Some("https://mcp.example.com/.well-known/oauth-protected-resource".into())
        );
        assert_eq!(
            parse_www_authenticate_resource_metadata(
                r#"bearer realm="mcp", RESOURCE_METADATA="https://mcp.example.com/prm", scope="read""#
            ),
            Some("https://mcp.example.com/prm".into())
        );
        assert_eq!(
            parse_www_authenticate_resource_metadata(
                r#"Bearer resource_metadata=https://mcp.example.com/prm, realm="x""#
            ),
            Some("https://mcp.example.com/prm".into())
        );
        assert_eq!(
            parse_www_authenticate_resource_metadata(
                r#"Bearer resource_metadata = "https://mcp.example.com/prm?a=1&b=2""#
            ),
            Some("https://mcp.example.com/prm?a=1&b=2".into())
        );
        assert_eq!(
            parse_www_authenticate_resource_metadata(
                r#"Bearer realm="foo, resource_metadata=\"https://evil.example/\"", resource_metadata="https://real.example/prm""#
            ),
            Some("https://real.example/prm".into())
        );
        assert_eq!(
            parse_www_authenticate_resource_metadata(
                r#"Basic dXNlcjpwYXNz==, Bearer resource_metadata="https://mcp.example.com/prm""#
            ),
            Some("https://mcp.example.com/prm".into())
        );
        assert_eq!(
            parse_www_authenticate_resource_metadata(
                r#"Basic resource_metadata="https://other.example/prm", Bearer resource_metadata="https://mcp.example.com/prm""#
            ),
            Some("https://mcp.example.com/prm".into())
        );
        assert_eq!(
            parse_www_authenticate_resource_metadata(
                r#"Bearer realm="mcp", Basic resource_metadata="https://other.example/prm""#
            ),
            None
        );
        assert_eq!(
            parse_www_authenticate_resource_metadata(
                r#"Basic Bearer, resource_metadata="https://other.example/prm""#
            ),
            None
        );
        assert_eq!(
            parse_www_authenticate_resource_metadata(
                r#"Bearer x_resource_metadata="https://evil.example/""#
            ),
            None
        );
        assert_eq!(
            parse_www_authenticate_resource_metadata(r#"Bearer resource_metadata="""#),
            None
        );
        assert_eq!(
            parse_www_authenticate_resource_metadata(
                r#"Bearer resource_metadata="https://unterminated.example/prm"#
            ),
            None
        );
        assert_eq!(
            parse_www_authenticate_resource_metadata(r#"Bearer realm="mcp""#),
            None
        );
        // SSRF guard: a remote server may not point resource_metadata at loopback or plain HTTP.
        let evil = parse_www_authenticate_resource_metadata(
            r#"Bearer resource_metadata="http://127.0.0.1:8080/prm""#,
        )
        .unwrap();
        assert!(!fit(&evil, "https://mcp.example.com/mcp"));
        assert!(!fit(
            "http://mcp.example.com/prm",
            "https://mcp.example.com/mcp"
        ));
        assert!(fit(
            "https://auth.example.com/prm",
            "https://mcp.example.com/mcp"
        ));
    }

    #[test]
    fn the_scopes_asked_for_are_those_of_the_401_else_those_of_the_metadata() {
        let meta = serde_json::json!({"scopes_supported": ["data:read_write", "offline_access"]});
        let said = bearer_parameter(
            r#"Bearer resource_metadata="https://mcp.example.com/prm", scope="data:read""#,
            "scope",
        );
        assert_eq!(scope(said, Some(&meta)).as_deref(), Some("data:read"));
        assert_eq!(
            scope(None, Some(&meta)).as_deref(),
            Some("data:read_write offline_access")
        );
        for none in [
            serde_json::json!({}),
            serde_json::json!({"scopes_supported": []}),
            serde_json::json!({"scopes_supported": ["read", 5]}),
            serde_json::json!({"scopes_supported": ["read\nwrite"]}),
        ] {
            assert_eq!(scope(None, Some(&none)), None, "{none}");
        }
        assert_eq!(scope(None, None), None);
    }

    fn begin_with_resource_metadata(
        issuer_suffix: Option<&'static str>,
    ) -> (String, Result<(String, String, Pending), String>) {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let host = format!("127.0.0.1:{}", listener.local_addr().unwrap().port());
        let base = format!("http://{host}");
        let server_base = base.clone();
        let handle = std::thread::spawn(move || {
            for _ in 0..3 {
                let (stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(&stream);
                let mut first = String::new();
                reader.read_line(&mut first).unwrap();
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if line.trim().is_empty() {
                        break;
                    }
                }
                let path = first.split(' ').nth(1).unwrap_or("");
                let (status, extra, body) = match path {
                    "/mcp" => (
                        401,
                        format!(
                            "www-authenticate: Bearer realm=\"mcp\", resource_metadata=\"{server_base}/custom-prm\"\r\n"
                        ),
                        serde_json::json!({"error": "unauthorized"}).to_string(),
                    ),
                    "/custom-prm" => (
                        200,
                        String::new(),
                        serde_json::json!({
                            "authorization_servers": [format!("{server_base}/auth")],
                            "scopes_supported": ["notes:read", "notes:write"]
                        })
                        .to_string(),
                    ),
                    "/.well-known/oauth-authorization-server/auth" => {
                        let mut metadata = serde_json::json!({
                            "authorization_endpoint": format!("{server_base}/auth/authorize"),
                            "token_endpoint": format!("{server_base}/auth/token"),
                            "revocation_endpoint": format!("{server_base}/auth/revoke"),
                            "authorization_response_iss_parameter_supported": true,
                        });
                        if let Some(suffix) = issuer_suffix {
                            metadata["issuer"] = format!("{server_base}{suffix}").into();
                        }
                        (200, String::new(), metadata.to_string())
                    }
                    other => panic!("unexpected discovery path: {other}"),
                };
                let _ = write!(
                    &stream,
                    "HTTP/1.1 {status} -\r\ncontent-type: application/json\r\n{extra}content-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });

        let result = begin(
            "bot1",
            "notes",
            &format!("{base}/mcp"),
            Some("cid-1"),
            "http://127.0.0.1:9/oauth/callback",
        );
        handle.join().unwrap();
        (base, result)
    }

    #[test]
    fn begin_discovers_resource_metadata_from_401_www_authenticate() {
        let (base, result) = begin_with_resource_metadata(Some("/auth"));
        let (address, _state, pending) = result.unwrap();

        assert!(address.starts_with(&format!("{base}/auth/authorize?")));
        assert!(address.contains("&scope=notes"), "{address}");
        assert!(verify_callback_iss(&pending, Some(&format!("{base}/auth"))).is_ok());
        assert!(pending.require_iss);
        assert_eq!(
            pending.revocation_endpoint.as_deref(),
            Some(format!("{base}/auth/revoke").as_str())
        );
    }

    #[test]
    fn begin_rejects_mismatched_metadata_issuer() {
        let (_, result) = begin_with_resource_metadata(Some("/auth/"));
        let Err(err) = result else {
            panic!("accepted a mismatched metadata issuer");
        };
        assert!(err.contains("issuer"), "{err}");
    }

    #[test]
    fn begin_uses_discovered_issuer_when_metadata_omits_it() {
        let (base, result) = begin_with_resource_metadata(None);
        let (_, _, pending) = result.unwrap();
        assert!(verify_callback_iss(&pending, Some(&format!("{base}/auth"))).is_ok());
    }

    #[test]
    fn verify_callback_iss_enforces_rfc9207() {
        let make = |issuer: &str, require_iss: bool| Pending {
            bot: "b1".into(),
            name: "notes".into(),
            started_ms: 0,
            verifier: "v".into(),
            token_endpoint: "http://127.0.0.1:1/token".into(),
            revocation_endpoint: None,
            client_id: "cid".into(),
            redirect: "http://127.0.0.1:9/oauth/callback".into(),
            resource: "http://127.0.0.1:1/mcp".into(),
            issuer: issuer.to_owned(),
            require_iss,
        };

        let optional = make("https://auth.example.com", false);
        assert!(verify_callback_iss(&optional, Some("https://auth.example.com")).is_ok());
        assert!(verify_callback_iss(&optional, None).is_ok());
        let err = verify_callback_iss(&optional, Some("https://evil.example.com")).unwrap_err();
        assert!(err.contains("mismatch"), "{err}");
        assert!(verify_callback_iss(&optional, Some("")).is_err());

        let required = make("https://auth.example.com", true);
        assert!(verify_callback_iss(&required, Some("https://auth.example.com")).is_ok());
        let missing = verify_callback_iss(&required, None).unwrap_err();
        assert!(missing.contains("iss"), "{missing}");
        assert!(verify_callback_iss(&required, Some("https://evil.example.com")).is_err());

        // `finish` enforces `verify_callback_iss` before touching the token endpoint.
        let finish_err = finish(&required, "code-1", Some("https://evil.example.com")).unwrap_err();
        assert!(finish_err.contains("mismatch"), "{finish_err}");
    }

    #[test]
    fn revoke_posts_rfc7009_form_payloads_to_revocation_endpoint() {
        use std::io::{BufRead, BufReader, Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let host = format!("127.0.0.1:{}", listener.local_addr().unwrap().port());
        let base = format!("http://{host}");
        let handle = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for _ in 0..2 {
                let (stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(&stream);
                let mut first = String::new();
                reader.read_line(&mut first).unwrap();
                let mut length = 0usize;
                let mut content_type = String::new();
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    let lower = line.to_ascii_lowercase();
                    if let Some((_, val)) = line.split_once(':') {
                        if lower.starts_with("content-length:") {
                            length = val.trim().parse().unwrap();
                        } else if lower.starts_with("content-type:") {
                            content_type = val.trim().to_owned();
                        }
                    }
                    if line.trim().is_empty() {
                        break;
                    }
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                seen.push((
                    first.trim().to_owned(),
                    content_type,
                    String::from_utf8(body).unwrap(),
                ));
                let _ = write!(
                    &stream,
                    "HTTP/1.1 200 OK\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                );
            }
            seen
        });

        let tokens = Tokens {
            access: "acc-tok".into(),
            refresh: Some("ref-tok".into()),
            expires_ms: None,
            token_endpoint: format!("{base}/token"),
            revocation_endpoint: Some(format!("{base}/revoke")),
            client_id: "cid-1".into(),
            resource: format!("{base}/mcp"),
        };
        revoke(&tokens);
        let seen = handle.join().unwrap();
        assert_eq!(seen.len(), 2);
        assert!(seen[0].0.starts_with("POST /revoke "));
        assert_eq!(seen[0].1, "application/x-www-form-urlencoded");
        assert_eq!(
            seen[0].2,
            "token=ref-tok&token_type_hint=refresh_token&client_id=cid-1"
        );
        assert!(seen[1].0.starts_with("POST /revoke "));
        assert_eq!(seen[1].1, "application/x-www-form-urlencoded");
        assert_eq!(
            seen[1].2,
            "token=acc-tok&token_type_hint=access_token&client_id=cid-1"
        );

        // SSRF guard: remote resource must not revoke against loopback.
        let ssrf = Tokens {
            resource: "https://mcp.example.com/mcp".into(),
            revocation_endpoint: Some("http://127.0.0.1:1/revoke".into()),
            ..tokens
        };
        revoke(&ssrf);

        // Legacy tokens JSON without `revocation_endpoint` still deserializes cleanly.
        let legacy = r#"{"access":"a","refresh":null,"expires_ms":null,"token_endpoint":"https://x/t","client_id":"c","resource":"https://x/m"}"#;
        let parsed: Tokens = serde_json::from_str(legacy).unwrap();
        assert_eq!(parsed.revocation_endpoint, None);
        assert!(
            !serde_json::to_string(&parsed)
                .unwrap()
                .contains("revocation_endpoint")
        );
    }

    #[test]
    fn host_and_local_block_ssrf_and_malformed_authorities() {
        for bad in [
            "https://:443/x",
            "http://:80/x",
            "https://[::1]evil.com/x",
            "http://[::1]evil.com/x",
            "http://[::1]:abc/x",
            "http://[::1]:/x",
            "https://[]/x",
            "https://[not-ipv6]/x",
            "https://example.com:abc/x",
            "https://example.com:/x",
        ] {
            assert!(host(bad).is_none(), "{bad}");
            assert!(!safe(bad), "{bad}");
            assert!(!local(bad), "{bad}");
        }
        let remote = "https://mcp.example.com/";
        for mac in [
            "https://LOCALHOST/x",
            "https://localhost./x",
            "https://sub.localhost/x",
            "https://SUB.LOCALHOST./x",
            "https://127.0.0.2/x",
            "https://127.255.255.254:8443/x",
            "https://0.0.0.0/x",
            "https://0.1.2.3/x",
            "https://[::]/x",
            "https://[0:0:0:0:0:0:0:1]/x",
            "https://[::ffff:127.0.0.1]/x",
            "https://[::ffff:7f00:1]/x",
            "https://[::ffff:0.0.0.0]/x",
            "https://[::ffff:0.1.2.3]/x",
        ] {
            assert!(local(mac), "{mac} should be local");
            assert!(!fit(mac, remote), "{mac} must not be named by remote");
        }
        assert!(!local("https://[2001:db8::1]/x"));
        assert!(fit("https://[2001:db8::1]/x", remote));
        assert!(!local("https://notlocalhost/x"));
        assert!(fit("https://notlocalhost/x", remote));
    }

    #[test]
    fn split_and_discovery_strip_queries_fragments_and_trailing_slashes() {
        assert_eq!(split("https://a.com?x=1"), Some(("https://a.com", "")));
        assert_eq!(split("https://a.com#frag"), Some(("https://a.com", "")));
        assert_eq!(split("https://a.com?x=1/y"), Some(("https://a.com", "")));
        assert_eq!(
            split("https://a.com/v1/?x=1#frag"),
            Some(("https://a.com", "/v1"))
        );
        assert_eq!(
            discovery_urls("https://auth.example.com/"),
            Some((
                "https://auth.example.com/.well-known/oauth-authorization-server".into(),
                "https://auth.example.com/.well-known/openid-configuration".into(),
            ))
        );
        assert_eq!(
            discovery_urls("https://auth.example.com/tenant/?a=b#c"),
            Some((
                "https://auth.example.com/.well-known/oauth-authorization-server/tenant".into(),
                "https://auth.example.com/tenant/.well-known/openid-configuration".into(),
            ))
        );
    }

    #[test]
    fn huge_expires_in_saturates_without_overflow() {
        use std::io::{BufRead, BufReader, Read, Write};
        use std::net::TcpListener;

        assert_eq!(expires_at(1_000, 60), 61_000);
        assert_eq!(expires_at(1_700_000_000_000, u64::MAX), u64::MAX);
        assert_eq!(expires_at(1_700_000_000_000, u64::MAX / 1000), u64::MAX);

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(&stream);
            let mut content_len = 0usize;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap() == 0 || line.trim().is_empty() {
                    break;
                }
                if let Some((k, v)) = line.split_once(':')
                    && k.trim().eq_ignore_ascii_case("content-length")
                {
                    content_len = v.trim().parse().unwrap_or(0);
                }
            }
            let mut req_body = vec![0u8; content_len];
            let _ = reader.read_exact(&mut req_body);
            let mut out = &stream;
            let body = format!("{{\"access_token\":\"tok\",\"expires_in\":{}}}", u64::MAX);
            let _ = write!(
                out,
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
        });
        let endpoint = format!("http://127.0.0.1:{port}/token");
        let tokens = grant(&endpoint, None, "cid", "http://127.0.0.1/mcp", None, &[])
            .unwrap_or_else(|e| panic!("grant failed: {}", e.why));
        server.join().unwrap();
        assert_eq!(tokens.access, "tok");
        assert_eq!(tokens.expires_ms, Some(u64::MAX));
    }

    #[test]
    fn a_secret_in_a_refusal_of_a_server_is_not_shown_in_part() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let secret = "sk-oauth-secret-0123456789abcdef";
        crate::log::register_secret("secret:oauth:KEY", "KEY", secret);
        let body = format!("{}{secret}", "a".repeat(290));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.read(&mut [0; 4096]);
            let head = format!("HTTP/1.1 500 No\r\nContent-Length: {}\r\n", body.len());
            write!(stream, "{head}Connection: close\r\n\r\n{body}").unwrap();
        });
        let why = get(&url).unwrap_err();
        server.join().unwrap();
        crate::log::unregister_secret("secret:oauth:KEY");
        assert!(why.contains("answered 500"), "{why}");
        assert!(!why.contains("sk-oauth"), "{why}");
    }
}
