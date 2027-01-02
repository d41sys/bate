//! Secrets a person gives a bot for one site: the value goes to the Keychain, the bot is told
//! only the name. The rules are in `PROTOCOL.md` (Secrets for a site).

use serde::{Deserialize, Serialize};
use std::borrow::Borrow;

/// Prefix for opaque blind-vault references (`vault:<name>`).
pub const VAULT_PREFIX: &str = "vault:";

/// Most characters of a name.
pub const MAX_NAME: usize = 64;
/// Most characters of a value: what one `type` action may put in a field.
pub const MAX_VALUE: usize = 10_000;
/// What replaces a value that comes back in text for the bot.
pub fn marker(name: &str) -> String {
    format!("[secret {name}]")
}

/// Formats a secret name as an opaque `vault:<name>` reference.
pub fn vault_ref(name: &str) -> String {
    format!("{VAULT_PREFIX}{name}")
}

/// Extracts and validates the secret name from an opaque `vault:<name>` reference.
/// Returns `None` unless `reference` starts with `vault:` and the suffix satisfies [`name_ok`].
pub fn parse_vault_ref(reference: &str) -> Option<&str> {
    let name = reference.strip_prefix(VAULT_PREFIX)?;
    name_ok(name).then_some(name)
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

/// True only when `url` is on the exact host `site` over `https:` (or `http:` for loopback
/// `localhost` / `127.0.0.1`). Refuses domain/subdomain mismatches, non-HTTPS external hosts,
/// and non-web schemes.
pub fn origin_allowed(site: &str, url: &str) -> bool {
    let trimmed = url.trim();
    let Some((scheme, rest)) = trimmed.split_once("://") else {
        return false;
    };
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "https" && scheme != "http" {
        return false;
    }
    let Some(url_host) = host(&format!("{scheme}://{rest}")) else {
        return false;
    };
    let Some(target_host) = host(site) else {
        return false;
    };
    if url_host != target_host {
        return false;
    }
    scheme == "https" || url_host == "localhost" || url_host == "127.0.0.1"
}

const B64_STD: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const B64_URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

fn percent_encode(value: &str, form: bool, upper: bool) -> String {
    const UPPER: &[u8; 16] = b"0123456789ABCDEF";
    const LOWER: &[u8; 16] = b"0123456789abcdef";
    let hex = if upper { UPPER } else { LOWER };
    let mut out = String::with_capacity(value.len());
    for b in value.bytes() {
        match b {
            b'*' if form => out.push('*'),
            b'~' if !form => out.push('~'),
            b' ' if form => out.push('+'),
            b'-' | b'.' | b'_' => out.push(b as char),
            b if b.is_ascii_alphanumeric() => out.push(b as char),
            b => {
                out.push('%');
                out.push(hex[(b >> 4) as usize] as char);
                out.push(hex[(b & 0x0f) as usize] as char);
            }
        }
    }
    out
}

fn json_escape_body(value: &str) -> String {
    let serialized = serde_json::to_string(value).expect("string serializes to JSON");
    serialized[1..serialized.len() - 1].to_owned()
}

fn base64_encode(input: &[u8], alphabet: &[u8; 64], pad: bool) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = u32::from(*chunk.get(1).unwrap_or(&0));
        let b2 = u32::from(*chunk.get(2).unwrap_or(&0));
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(alphabet[((triple >> 18) & 0x3f) as usize] as char);
        out.push(alphabet[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(alphabet[((triple >> 6) & 0x3f) as usize] as char);
        } else if pad {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(alphabet[(triple & 0x3f) as usize] as char);
        } else if pad {
            out.push('=');
        }
    }
    out
}

fn encoded_forms(value: &str) -> Vec<String> {
    let mut forms = Vec::with_capacity(12);
    let mut push_unique = |s: String| {
        if !s.is_empty() && !forms.contains(&s) {
            forms.push(s);
        }
    };
    push_unique(value.to_owned());
    push_unique(percent_encode(value, false, true));
    push_unique(percent_encode(value, false, false));
    push_unique(percent_encode(value, true, true));
    push_unique(percent_encode(value, true, false));

    let json_body = json_escape_body(value);
    if json_body.contains('/') {
        push_unique(json_body.replace('/', "\\/"));
    }
    push_unique(json_body);

    let bytes = value.as_bytes();
    let b64_std_pad = base64_encode(bytes, B64_STD, true);
    push_unique(percent_encode(&b64_std_pad, false, true));
    push_unique(percent_encode(&b64_std_pad, false, false));
    push_unique(b64_std_pad);
    push_unique(base64_encode(bytes, B64_URL, true));
    // Avoid 2-character unpadded base64 false positives for 1-2 byte values; 3+ bytes yield >=4 chars.
    if bytes.len() >= 3 {
        push_unique(base64_encode(bytes, B64_STD, false));
        push_unique(base64_encode(bytes, B64_URL, false));
    }
    forms
}

/// Every form a secret can take in text (raw, percent- and form-encoded, JSON-escaped, base64),
/// as `(form, secret name)`, longest first, each form once. The one list both the whole-text
/// scrubber and the streaming one match against.
pub fn scrub_forms<'a, I, T>(secrets: I) -> Vec<(String, &'a str)>
where
    I: IntoIterator<Item = T>,
    T: Borrow<(&'a str, &'a str)>,
{
    // (form, raw_len, name)
    let mut all: Vec<(String, usize, &'a str)> = Vec::new();
    for item in secrets {
        let &(name, value) = item.borrow();
        if value.is_empty() {
            continue;
        }
        for form in encoded_forms(value) {
            all.push((form, value.len(), name));
        }
    }
    all.sort_by(|a, b| {
        b.0.len()
            .cmp(&a.0.len())
            .then_with(|| a.0.cmp(&b.0))
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| a.2.cmp(b.2))
    });
    all.dedup_by(|a, b| a.0 == b.0);
    all.into_iter()
        .map(|(form, _, name)| (form, name))
        .collect()
}

/// Replaces raw, URL percent-encoded, form-encoded (`+`/`%XX`), JSON-escaped (`\"`, `\\`, `\/`),
/// and standard/URL-safe base64 encodings of all active secrets in `text`, longest-first, using
/// `[secret <name>]`.
pub fn scrub<'a, I, T>(text: &str, secrets: I) -> String
where
    I: IntoIterator<Item = T>,
    T: Borrow<(&'a str, &'a str)>,
{
    scrub_with_marker(text, secrets, marker)
}

/// Like [`scrub`], but lets callers supply a custom replacement marker for each secret name.
pub fn scrub_with_marker<'a, I, T, F>(text: &str, secrets: I, format_marker: F) -> String
where
    I: IntoIterator<Item = T>,
    T: Borrow<(&'a str, &'a str)>,
    F: Fn(&str) -> String,
{
    if text.is_empty() {
        return String::new();
    }
    replace_forms(text, &scrub_forms(secrets), format_marker)
}

/// [`scrub_with_marker`] with the forms made before, for many texts in a row.
pub fn replace_forms(
    text: &str,
    forms: &[(String, &str)],
    format_marker: impl Fn(&str) -> String,
) -> String {
    let mut claimed: Vec<bool> = Vec::new();
    let mut spans: Vec<(usize, usize, &str)> = Vec::new();
    for (form, name) in forms {
        let mut pos = 0;
        while let Some(rel) = text[pos..].find(form) {
            let start = pos + rel;
            let end = start + form.len();
            if claimed.is_empty() {
                claimed.resize(text.len(), false);
            }
            if !claimed[start..end].iter().any(|&c| c) {
                for slot in &mut claimed[start..end] {
                    *slot = true;
                }
                spans.push((start, end, *name));
                pos = end;
            } else {
                let step = text[start..].chars().next().map_or(1, char::len_utf8);
                pos = start + step;
            }
        }
    }
    if spans.is_empty() {
        return text.to_owned();
    }
    spans.sort_unstable_by_key(|s| s.0);
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    for (start, end, name) in spans {
        out.push_str(&text[cursor..start]);
        out.push_str(&format_marker(name));
        cursor = end;
    }
    out.push_str(&text[cursor..]);
    out
}

/// Recursively scrubs all object keys and string values inside a JSON value in place.
pub fn scrub_value(value: &mut serde_json::Value, secrets: &[(&str, &str)]) {
    if secrets.is_empty() {
        return;
    }
    match value {
        serde_json::Value::String(s) => {
            let clean = scrub(s, secrets);
            if clean != *s {
                *s = clean;
            }
        }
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

/// What `request_secret` asks for, checked: the secret with the host it is typed on, and why.
pub fn asked_for(
    args: &serde_json::Map<String, serde_json::Value>,
) -> Result<(Wanted, String), String> {
    let text = |key: &str| {
        args.get(key)
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .trim()
    };
    let (name, site, why) = (text("name"), text("site"), text("why"));
    if !name_ok(name) {
        return Err("`name` must be 1 to 64 letters, digits, `-`, `_` or `.`.".into());
    }
    let Some(host) = host(site) else {
        return Err(
            "`site` must be the site's host name, such as example.com, or its web address.".into(),
        );
    };
    if why.is_empty() {
        return Err("`why` must say what the secret is for: the person reads it.".into());
    }
    Ok((
        Wanted {
            name: name.to_owned(),
            site: host,
        },
        why.to_owned(),
    ))
}

/// What a bot is told when the person gave the secret: never its value.
pub fn saved_note(wanted: &Wanted) -> String {
    format!(
        "Saved. You never see the value. Use `browser_vault_fill` with `secret_ref: \"{}\"` (or the browser's `type` action with `secret: \"{}\"`); it fills the value only on {}.",
        vault_ref(&wanted.name),
        wanted.name,
        wanted.site
    )
}

/// The keys of known makers: how one starts, what it is made of besides letters and digits, the
/// fewest characters after its start, and what to call it. Every file that leaves Bate is checked
/// against this one table.
const KEY_SHAPES: &[(&str, &[u8], usize, &str)] = &[
    ("github_pat_", b"_", 16, "github token"),
    ("ghp_", b"_", 16, "github token"),
    ("gho_", b"_", 16, "github token"),
    ("ghu_", b"_", 16, "github token"),
    ("ghs_", b"_", 16, "github token"),
    ("ghr_", b"_", 16, "github token"),
    ("sk-", b"-_", 16, "api key"),
    ("sk_live_", b"", 16, "api key"),
    ("rk_live_", b"", 16, "api key"),
    ("xoxb-", b"-", 12, "api key"),
    ("xoxp-", b"-", 12, "api key"),
    ("xoxa-", b"-", 12, "api key"),
    ("xoxr-", b"-", 12, "api key"),
    ("xoxs-", b"-", 12, "api key"),
    ("xapp-", b"-", 12, "api key"),
    ("AIza", b"-_", 20, "api key"),
    ("glpat-", b"-_", 16, "api key"),
    ("npm_", b"", 20, "api key"),
    ("pypi-", b"-_", 20, "api key"),
    ("hf_", b"", 20, "api key"),
];

/// Where the key of a known maker that starts at byte `at` of `text` ends, and what to call it;
/// `None` when none starts there.
pub fn key_at(text: &[u8], at: usize) -> Option<(usize, &'static str)> {
    if at > 0 && (text[at - 1].is_ascii_alphanumeric() || text[at - 1] == b'_') {
        return None;
    }
    KEY_SHAPES
        .iter()
        .find_map(|&(start, others, fewest, kind)| {
            let rest = text[at..].strip_prefix(start.as_bytes())?;
            let long = (rest.iter())
                .take_while(|b| b.is_ascii_alphanumeric() || others.contains(b))
                .count();
            (long >= fewest).then_some((at + start.len() + long, kind))
        })
}

/// What a bot is told when the person would not give it.
pub const REFUSED: &str = "The person refused to give the secret.";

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
    fn a_key_is_found_where_a_word_starts_and_to_its_end() {
        for (start, _, fewest, kind) in KEY_SHAPES {
            let key = format!("{start}{}", "a1".repeat(fewest.div_ceil(2)));
            let text = format!("k={key}, and more");
            assert_eq!(key_at(text.as_bytes(), 2), Some((2 + key.len(), *kind)));
            let word = format!("x{key}");
            assert_eq!(key_at(word.as_bytes(), 1), None, "{start}");
            let short = format!("{start}{}", "a".repeat(fewest - 1));
            assert_eq!(key_at(short.as_bytes(), 0), None, "{start}");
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
    fn origin_allowed_refuses_domain_mismatch_and_non_https_hosts() {
        assert!(origin_allowed("example.com", "https://example.com/login"));
        assert!(origin_allowed(
            "Example.COM",
            "HTTPS://example.com:8443/auth"
        ));
        assert!(origin_allowed("127.0.0.1", "http://127.0.0.1:8080/login"));
        assert!(origin_allowed("localhost", "http://localhost:3000/login"));
        assert!(origin_allowed("localhost", "https://localhost/login"));
        // Non-HTTPS on non-loopback host is refused.
        assert!(!origin_allowed("example.com", "http://example.com/login"));
        assert!(!origin_allowed("example.com", "http://example.com:80/"));
        // Domain and subdomain mismatches are refused.
        assert!(!origin_allowed("example.com", "https://evil.com/login"));
        assert!(!origin_allowed(
            "example.com",
            "https://sub.example.com/login"
        ));
        assert!(!origin_allowed(
            "sub.example.com",
            "https://example.com/login"
        ));
        assert!(!origin_allowed("127.0.0.1", "http://localhost:8080/login"));
        assert!(!origin_allowed("localhost", "http://127.0.0.1:8080/login"));
        // Non-web schemes and bare hosts are refused.
        assert!(!origin_allowed("localhost", "file://localhost/etc/hosts"));
        assert!(!origin_allowed("example.com", "example.com/login"));
        assert!(!origin_allowed("example.com", "javascript:alert(1)"));
    }

    #[test]
    fn vault_ref_parses_valid_handles_and_rejects_malformed_ones() {
        assert_eq!(vault_ref("work-login.1"), "vault:work-login.1");
        assert_eq!(parse_vault_ref("vault:work-login.1"), Some("work-login.1"));
        assert_eq!(parse_vault_ref("vault:api_key"), Some("api_key"));
        let max_name = "a".repeat(MAX_NAME);
        assert_eq!(
            parse_vault_ref(&format!("vault:{max_name}")),
            Some(max_name.as_str())
        );
        let too_long = format!("vault:{}", "a".repeat(MAX_NAME + 1));
        for bad in [
            "",
            "work-login",
            "vault:",
            "VAULT:work-login",
            "vault:a b",
            "vault:a:b",
            "vault:vault:x",
            "vault:é",
            " vault:work-login",
            &too_long,
        ] {
            assert_eq!(parse_vault_ref(bad), None, "{bad}");
        }
    }

    #[test]
    fn scrubber_removes_raw_url_json_and_base64_forms_with_zero_leaks() {
        let token = "sk-live-secret/with+chars&99";
        let short = "sk-live";
        let b64 = base64_encode(token.as_bytes(), B64_STD, true);
        let pct_hi = percent_encode(token, false, true);
        let pct_lo = percent_encode(token, false, false);
        let payload = format!("raw={token} url1={pct_hi} url2={pct_lo} b64={b64} short={short}");
        let scrubbed = scrub(&payload, [("short", short), ("api", token)]);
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
        let dyn_b64 = base64_encode(dyn_secret.as_bytes(), B64_STD, true);
        let dyn_pct = percent_encode(&dyn_secret, false, true);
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

    #[test]
    fn scrub_redacts_raw_url_form_json_and_base64_encodings_longest_first() {
        let secret_val = r#"p a&s"s\/1?+"#;
        let url_upper = percent_encode(secret_val, false, true);
        let url_lower = percent_encode(secret_val, false, false);
        let form_upper = percent_encode(secret_val, true, true);
        let json_plain = json_escape_body(secret_val);
        let json_slash = json_plain.replace('/', "\\/");
        let b64_std_pad = base64_encode(secret_val.as_bytes(), B64_STD, true);
        let b64_std_nopad = base64_encode(secret_val.as_bytes(), B64_STD, false);
        let b64_url_pad = base64_encode(secret_val.as_bytes(), B64_URL, true);
        let b64_url_nopad = base64_encode(secret_val.as_bytes(), B64_URL, false);
        // Ensure standard and URL-safe base64 actually differ on a value with `+`/`/` bytes.
        let bin_like = ">>??>>";
        let bin_std = base64_encode(bin_like.as_bytes(), B64_STD, true);
        let bin_url = base64_encode(bin_like.as_bytes(), B64_URL, true);
        assert_ne!(bin_std, bin_url);

        let secrets = [
            ("short", "1234"),
            ("long", "123456"),
            ("shop", secret_val),
            ("bin", bin_like),
            ("word", "secret"),
            ("empty", ""),
        ];
        let payload = format!(
            "raw={secret_val} urlU={url_upper} urlL={url_lower} form={form_upper} \
             json1={json_plain} json2={json_slash} b64s={b64_std_pad} b64sn={b64_std_nopad} \
             b64u={b64_url_pad} b64un={b64_url_nopad} bins={bin_std} binu={bin_url} \
             num=123456 and 1234"
        );
        let clean = scrub(&payload, secrets);
        assert_eq!(
            clean,
            "raw=[secret shop] urlU=[secret shop] urlL=[secret shop] form=[secret shop] \
             json1=[secret shop] json2=[secret shop] b64s=[secret shop] b64sn=[secret shop] \
             b64u=[secret shop] b64un=[secret shop] bins=[secret bin] binu=[secret bin] \
             num=[secret long] and [secret short]"
        );
        // Marker text itself must not be corrupted by a secret whose value is "secret".
        assert!(!clean.contains("[[secret word]"));

        let mut obj = serde_json::json!({
            "output": format!("echo {b64_std_pad} and {json_slash}"),
            "nested": [url_upper, 42]
        });
        scrub_value(&mut obj, &[("shop", secret_val)]);
        assert_eq!(
            obj,
            serde_json::json!({
                "output": "echo [secret shop] and [secret shop]",
                "nested": ["[secret shop]", 42]
            })
        );
    }
}
