//! Secrets a person gives a bot for one site: the value goes to the Keychain, the bot is told
//! only the name. The rules are in `PROTOCOL.md` (Secrets for a site).

use serde::{Deserialize, Serialize};

/// Most characters of a name.
pub const MAX_NAME: usize = 64;
/// Most characters of a value: what one `type` action may put in a field.
pub const MAX_VALUE: usize = 10_000;
/// What replaces a value that comes back in text for the bot.
pub fn marker(name: &str) -> String {
    format!("[secret {name}]")
}

/// Scrubs every known secret value (raw, uppercase/lowercase percent-encoded, JSON-escaped, and
/// base64-encoded for secrets >= 6 bytes) from `text`, replacing occurrences with `[secret <name>]`.
/// Longest values are scrubbed first so a shorter secret never leaves a partial tail of a longer one.
pub fn scrub(text: &str, secrets: &[(&str, &str)]) -> String {
    let mut longest_first: Vec<(&str, &str)> = secrets
        .iter()
        .copied()
        .filter(|(_, value)| !value.is_empty())
        .collect();
    longest_first.sort_by_key(|(_, value)| std::cmp::Reverse(value.len()));
    let mut out = text.to_owned();
    for (name, value) in longest_first {
        let tag = marker(name);
        out = out.replace(value, &tag);
        for encoded in [
            percent(value, true, false),
            percent(value, false, false),
            percent(value, true, true),
            percent(value, false, true),
        ] {
            if encoded != value {
                out = out.replace(&encoded, &tag);
            }
        }
        if let Ok(json_quoted) = serde_json::to_string(value) {
            let escaped = &json_quoted[1..json_quoted.len() - 1];
            if escaped != value {
                out = out.replace(escaped, &tag);
            }
        }
        if value.len() >= 6 {
            let b64 = encode_base64(value.as_bytes());
            if !b64.is_empty() {
                out = out.replace(&b64, &tag);
                let unpadded = b64.trim_end_matches('=');
                if unpadded.len() >= 8 {
                    out = out.replace(unpadded, &tag);
                }
            }
        }
    }
    out
}

/// Recursively scrubs all object keys and string values inside a JSON value in place.
pub fn scrub_value(value: &mut serde_json::Value, secrets: &[(&str, &str)]) {
    if secrets.is_empty() {
        return;
    }
    match value {
        serde_json::Value::String(s) => *s = scrub(s, secrets),
        serde_json::Value::Array(items) => {
            for item in items {
                scrub_value(item, secrets);
            }
        }
        serde_json::Value::Object(map) => {
            let entries: Vec<(String, serde_json::Value)> =
                std::mem::take(map).into_iter().collect();
            for (k, mut v) in entries {
                let clean_k = scrub(&k, secrets);
                scrub_value(&mut v, secrets);
                map.insert(clean_k, v);
            }
        }
        _ => {}
    }
}

fn percent(text: &str, upper: bool, form: bool) -> String {
    const UPPER: &[u8; 16] = b"0123456789ABCDEF";
    const LOWER: &[u8; 16] = b"0123456789abcdef";
    let hex = if upper { UPPER } else { LOWER };
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if form && byte == b' ' {
            out.push('+');
        } else if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push(hex[(byte >> 4) as usize] as char);
            out.push(hex[(byte & 0x0f) as usize] as char);
        }
    }
    out
}

fn encode_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

/// What a `question` asks for when it asks for a secret.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wanted {
    pub name: String,
    /// What the engine wrote; the service puts the host in its place before anyone sees it.
    pub site: String,
}

/// A name the bot can refer to: letters, digits, `-`, `_` and `.`.
pub fn name_ok(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// The host of a site given as a host (`example.com`) or as an http or https address, in
/// lower case, without port or path. `None` for anything else: a user name, an IP address in
/// brackets, an empty part, a character a host does not have.
// shortcut: ASCII hosts only (a name with non-ASCII letters is written in punycode, `xn--…`);
// upgrade when a person needs to paste one as it is shown.
pub fn host(site: &str) -> Option<String> {
    let site = site.trim().to_ascii_lowercase();
    let rest = match site.split_once("://") {
        Some(("http" | "https", rest)) => rest,
        Some(_) => return None,
        None => &site,
    };
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = match authority.split_once(':') {
        Some((host, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => host,
        Some(_) => return None,
        None => authority,
    };
    let label_ok = |l: &str| {
        !l.is_empty()
            && !l.starts_with('-')
            && !l.ends_with('-')
            && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    };
    (host.len() <= 253 && host.split('.').all(label_ok)).then(|| host.to_owned())
}

/// True when `requested` normalizes to a valid host matching `allowed`.
/// Both sides are normalized with [`host`]; wildcards, subdomains, and unparseable values fail
/// closed.
pub fn host_allowed(allowed: &str, requested: &str) -> bool {
    match (host(allowed), host(requested)) {
        (Some(a), Some(r)) => a == r,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_allowlist_matches_only_the_normalized_host() {
        assert!(host_allowed("api.example.com", "api.example.com"));
        assert!(host_allowed("api.example.com", "API.Example.COM"));
        assert!(host_allowed(
            "api.example.com",
            "https://api.example.com:443/v1"
        ));
        for (allowed, requested) in [
            ("api.example.com", "evil.example.com"),
            ("api.example.com", "sub.api.example.com"),
            ("api.example.com", "example.com"),
            ("*.example.com", "api.example.com"),
            ("api.example.com", ""),
            ("", "api.example.com"),
            ("api.example.com", "file:///etc/hosts"),
            ("api.example.com", "https://user@api.example.com"),
        ] {
            assert!(
                !host_allowed(allowed, requested),
                "expected deny for allowed={allowed:?} requested={requested:?}"
            );
        }
    }

    #[test]
    fn a_site_is_reduced_to_its_host_and_nothing_odd_passes() {
        for (site, want) in [
            ("Example.COM", "example.com"),
            ("https://Login.Example.com:8443/a?b#c", "login.example.com"),
            (" http://127.0.0.1:3000 ", "127.0.0.1"),
        ] {
            assert_eq!(host(site).as_deref(), Some(want), "{site}");
        }
        for bad in [
            "",
            "file:///etc/hosts",
            "ftp://example.com",
            "https://user@example.com",
            "example.com.",
            "exa mple.com",
            "-example.com",
            "https://[::1]/",
            "example.com:80a",
            "https:///x",
        ] {
            assert_eq!(host(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_name_is_plain() {
        assert!(name_ok("work-email.2"));
        for bad in ["", "a b", "a:b", "é", &"x".repeat(MAX_NAME + 1)] {
            assert!(!name_ok(bad), "{bad}");
        }
    }

    #[test]
    fn scrubber_removes_raw_url_json_and_base64_forms_with_zero_leaks() {
        let token = "sk-live-secret/with+chars&99";
        let short = "sk-live";
        let b64 = encode_base64(token.as_bytes());
        let pct_hi = percent(token, true, false);
        let pct_lo = percent(token, false, false);
        let payload = format!("raw={token} url1={pct_hi} url2={pct_lo} b64={b64} short={short}");
        let scrubbed = scrub(&payload, &[("short", short), ("api", token)]);
        assert!(!scrubbed.contains(token), "{scrubbed}");
        assert!(!scrubbed.contains(&b64), "{scrubbed}");
        assert!(!scrubbed.contains(&pct_hi), "{scrubbed}");
        assert!(!scrubbed.contains(&pct_lo), "{scrubbed}");
        assert!(!scrubbed.contains(short), "{scrubbed}");
        assert!(scrubbed.contains("[secret api]"), "{scrubbed}");
        assert!(scrubbed.contains("[secret short]"), "{scrubbed}");

        let mut val = serde_json::json!({
            "nested": [{"msg": format!("Bearer {token}"), "b64": b64}]
        });
        scrub_value(&mut val, &[("api", token)]);
        let rendered = val.to_string();
        assert!(!rendered.contains(token), "{rendered}");
        assert!(!rendered.contains(&b64), "{rendered}");
    }

    #[test]
    fn scrub_value_scrubs_secrets_in_both_object_keys_and_string_values() {
        let dyn_secret = format!("dyn-key-val-{}/with+chars&77", std::process::id());
        let dyn_b64 = encode_base64(dyn_secret.as_bytes());
        let dyn_pct = percent(&dyn_secret, true, false);
        let mut val = serde_json::json!({
            format!("hdr-{dyn_secret}"): format!("val-{dyn_secret}"),
            "nested": [{
                format!("b64-{dyn_b64}"): format!("pct-{dyn_pct}"),
                "plain": "ok"
            }]
        });
        scrub_value(&mut val, &[("svc", &dyn_secret)]);
        let rendered = val.to_string();
        assert!(!rendered.contains(&dyn_secret), "{rendered}");
        assert!(!rendered.contains(&dyn_b64), "{rendered}");
        assert!(!rendered.contains(&dyn_pct), "{rendered}");
        assert_eq!(val["hdr-[secret svc]"], "val-[secret svc]");
        assert_eq!(val["nested"][0]["b64-[secret svc]"], "pct-[secret svc]");
        assert_eq!(val["nested"][0]["plain"], "ok");
    }
}
