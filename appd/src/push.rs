//! Web Push (RFC 8292 VAPID + RFC 8291 `aes128gcm`) for paired Devices.
//!
//! The VAPID P-256 private key lives only in macOS Keychain (`vapid.key`); only its 65-byte
//! uncompressed public key is exposed to paired Devices. Delivery runs on a background thread so
//! `Core::run` never blocks. Secret prompts never carry bot text or secret names in payloads.

use crate::keychain;
use crate::paths;
use crate::sys::log;
use ring::aead::{AES_128_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use ring::agreement::{self, EphemeralPrivateKey, UnparsedPublicKey};
use ring::hkdf;
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const KEYCHAIN_ACCOUNT: &str = "vapid.key";
const MAX_SUBSCRIPTIONS: usize = 32;
const MAX_BODY_CHARS: usize = 120;
const RECORD_SIZE: u32 = 4096;
/// RFC 8188 §2.2 / RFC 8291 §4: a single record of size `rs = 4096` carries plaintext plus the
/// 1-byte `0x02` final-record delimiter and the 16-byte AES-128-GCM authentication tag.
const MAX_PLAINTEXT_BYTES: usize = RECORD_SIZE as usize - 1 - 16;

/// One paired device's Web Push subscription.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Subscription {
    pub device: String,
    pub endpoint: String,
    pub p256dh: String,
    pub auth: String,
}

/// Thread-safe store of active Web Push subscriptions (`lan/push.json`).
#[derive(Default)]
pub struct Push(Mutex<Vec<Subscription>>);

fn file_path() -> PathBuf {
    paths::home().join("lan").join("push.json")
}

impl Push {
    pub fn load() -> Arc<Push> {
        let list = fs::read(file_path())
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        Arc::new(Push(Mutex::new(list)))
    }

    /// Returns the base64url-encoded 65-byte uncompressed VAPID public key, generating and storing
    /// a P-256 keypair in Keychain on first use.
    pub fn public_key(&self) -> Result<String, String> {
        let pair = load_or_create_vapid_key()?;
        Ok(b64url_encode(pair.public_key().as_ref()))
    }

    pub fn subscribe(
        &self,
        device: &str,
        endpoint: &str,
        p256dh: &str,
        auth: &str,
    ) -> Result<(), String> {
        validate_subscription(endpoint, p256dh, auth)?;
        let mut list = self.0.lock().unwrap_or_else(|e| e.into_inner());
        list.retain(|s| s.endpoint != endpoint);
        if list.len() >= MAX_SUBSCRIPTIONS {
            list.remove(0);
        }
        list.push(Subscription {
            device: device.to_owned(),
            endpoint: endpoint.to_owned(),
            p256dh: p256dh.to_owned(),
            auth: auth.to_owned(),
        });
        save(&list)
    }

    pub fn unsubscribe(&self, device: &str, endpoint: Option<&str>) -> Result<(), String> {
        let mut list = self.0.lock().unwrap_or_else(|e| e.into_inner());
        match endpoint {
            Some(ep) => list.retain(|s| !(s.device == device && s.endpoint == ep)),
            None => list.retain(|s| s.device != device),
        }
        save(&list)
    }

    pub fn remove_device(&self, device: &str) {
        let mut list = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let before = list.len();
        list.retain(|s| s.device != device);
        if list.len() != before {
            let _ = save(&list);
        }
    }

    pub fn any(&self) -> bool {
        !self.0.lock().unwrap_or_else(|e| e.into_inner()).is_empty()
    }

    /// Sends a Web Push notification to every subscribed device on a background thread.
    pub fn notify(self: &Arc<Self>, payload: Value) {
        let subs: Vec<Subscription> = self.0.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if subs.is_empty() {
            return;
        }
        let this = Arc::clone(self);
        std::thread::spawn(move || {
            let Ok(pair) = load_or_create_vapid_key() else {
                return;
            };
            let plain = payload.to_string().into_bytes();
            let allow_local = allow_localhost();
            let agent = push_agent(allow_local);
            let mut expired = Vec::new();
            for sub in subs {
                if let Err(e) =
                    validate_subscription_with(&sub.endpoint, &sub.p256dh, &sub.auth, allow_local)
                {
                    log!("web push skipped for {}: {e}", sub.device);
                    continue;
                }
                match send_one(&agent, &pair, &sub, &plain) {
                    Ok(status) if status == 404 || status == 410 => {
                        expired.push((sub.device, sub.endpoint));
                    }
                    Ok(_) => {}
                    Err(e) => log!("web push failed for {}: {e}", sub.device),
                }
            }
            if !expired.is_empty() {
                let mut list = this.0.lock().unwrap_or_else(|e| e.into_inner());
                for (dev, ep) in expired {
                    list.retain(|s| !(s.device == dev && s.endpoint == ep));
                }
                let _ = save(&list);
            }
        });
    }
}

/// Safe push payload for a bot question (`Needs you`). Secret cards NEVER include bot text or
/// secret details.
pub fn payload_for_question(bot_name: &str, title: &str, is_secret: bool) -> Value {
    let who = clip(bot_name, 40);
    if is_secret {
        return json!({
            "title": "Bate",
            "body": format!("{who} needs a secret on your Mac."),
            "tag": "bate-secret",
        });
    }
    let body = clip(title.trim(), MAX_BODY_CHARS);
    json!({
        "title": format!("{who} needs you"),
        "body": if body.is_empty() { "Open Bate to answer.".to_owned() } else { body },
        "tag": "bate-ask",
    })
}

/// `what` is what became of the routine, `why` the first line of the reason.
pub fn payload_for_trouble(bot_name: &str, routine: &str, what: &str, why: &str) -> Value {
    let why = why.trim().lines().next().unwrap_or_default();
    json!({
        "title": format!("{} {what}", clip(routine, 60)),
        "body": clip(&format!("{}: {why}", clip(bot_name, 40)), MAX_BODY_CHARS),
        "tag": "bate-routine",
    })
}

/// Several things told as one, by their titles.
pub fn payload_for_several(titles: &[&str]) -> Value {
    json!({
        "title": format!("{} things to look at", titles.len()),
        "body": clip(&titles.join(", "), MAX_BODY_CHARS),
        "tag": "bate-held",
    })
}

/// Safe push payload when a routine or unattended turn finishes.
pub fn payload_for_done(bot_name: &str, summary: &str) -> Value {
    let who = clip(bot_name, 40);
    let first_line = summary
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim();
    let body = clip(first_line, MAX_BODY_CHARS);
    json!({
        "title": format!("{who} finished"),
        "body": if body.is_empty() { "A routine finished.".to_owned() } else { body },
        "tag": "bate-done",
    })
}

fn clip(s: &str, max_chars: usize) -> String {
    let clean: String = s.chars().filter(|c| !c.is_control()).collect();
    match clean.char_indices().nth(max_chars) {
        Some((end, _)) => format!("{}…", &clean[..end]),
        None => clean,
    }
}

fn allow_localhost() -> bool {
    #[cfg(debug_assertions)]
    {
        std::env::var("APPD_PUSH_ALLOW_LOCALHOST").as_deref() == Ok("1")
    }
    #[cfg(not(debug_assertions))]
    {
        false
    }
}

fn push_agent(allow_local: bool) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(10)))
        .http_status_as_error(false)
        .max_redirects(0)
        .https_only(!allow_local)
        .build()
        .new_agent()
}

fn extract_host(authority: &str) -> Result<&str, String> {
    if authority.is_empty() {
        return Err("empty endpoint host".into());
    }
    if authority.contains('@') {
        return Err("endpoint must not contain userinfo".into());
    }
    if let Some(rest) = authority.strip_prefix('[') {
        let (host, after) = rest.split_once(']').ok_or("malformed IPv6 endpoint host")?;
        if host.is_empty() {
            return Err("empty endpoint host".into());
        }
        if let Some(port) = after.strip_prefix(':') {
            if port.is_empty() || port.parse::<u16>().is_err() {
                return Err("invalid endpoint port".into());
            }
        } else if !after.is_empty() {
            return Err("malformed endpoint authority".into());
        }
        return Ok(host);
    }
    if authority.contains(']') {
        return Err("malformed endpoint host".into());
    }
    let host = match authority.split_once(':') {
        Some((h, port)) => {
            if port.is_empty() || port.parse::<u16>().is_err() {
                return Err("invalid endpoint port".into());
            }
            h
        }
        None => authority,
    };
    if host.is_empty() {
        return Err("empty endpoint host".into());
    }
    Ok(host)
}

fn is_non_public_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    a == 0
        || a == 10
        || (a == 100 && (64..=127).contains(&b))
        || a == 127
        || (a == 169 && b == 254)
        || (a == 172 && (16..=31).contains(&b))
        || (a == 192 && b == 168)
        || (a == 192 && b == 0 && c == 0)
        || (a == 198 && (b == 18 || b == 19))
        || ip.is_broadcast()
        || ip.is_multicast()
        || ip.is_documentation()
        || a >= 240
}

fn is_non_public_ipv6(ip: Ipv6Addr) -> bool {
    if ip.is_loopback() || ip.is_unspecified() || ip.is_multicast() {
        return true;
    }
    if let Some(v4) = ip.to_ipv4()
        && is_non_public_ipv4(v4)
    {
        return true;
    }
    let seg0 = ip.segments()[0];
    // fc00::/7 (ULA), fe80::/10 (link-local), fec0::/10 (deprecated site-local).
    (seg0 & 0xfe00) == 0xfc00 || (seg0 & 0xffc0) == 0xfe80 || (seg0 & 0xffc0) == 0xfec0
}

fn is_loopback_host(host: &str) -> bool {
    let norm = host.trim_end_matches('.').to_ascii_lowercase();
    if norm == "localhost" {
        return true;
    }
    if let Ok(v4) = norm.parse::<Ipv4Addr>() {
        return v4.is_loopback();
    }
    if let Ok(v6) = norm.parse::<Ipv6Addr>() {
        return v6.is_loopback() || v6.to_ipv4().is_some_and(|v4| v4.is_loopback());
    }
    false
}

fn is_forbidden_host(host: &str) -> bool {
    if host.is_empty() || host.contains('\\') || host.contains('%') {
        return true;
    }
    let norm = host.trim_end_matches('.').to_ascii_lowercase();
    if norm.is_empty() {
        return true;
    }
    if let Ok(v4) = norm.parse::<Ipv4Addr>() {
        return is_non_public_ipv4(v4);
    }
    if let Ok(v6) = norm.parse::<Ipv6Addr>() {
        return is_non_public_ipv6(v6);
    }
    if norm == "localhost"
        || norm.ends_with(".localhost")
        || norm.ends_with(".local")
        || norm.ends_with(".internal")
        || !norm.contains('.')
    {
        return true;
    }
    // Reject numeric-looking last labels (catches octal/hex/short IPv4 like 127.1 or 0177.0.0.1).
    norm.rsplit('.')
        .next()
        .is_none_or(|tld| tld.is_empty() || tld.as_bytes()[0].is_ascii_digit())
}

fn validate_subscription(endpoint: &str, p256dh: &str, auth: &str) -> Result<(), String> {
    validate_subscription_with(endpoint, p256dh, auth, allow_localhost())
}

fn validate_subscription_with(
    endpoint: &str,
    p256dh: &str,
    auth: &str,
    allow_local: bool,
) -> Result<(), String> {
    if endpoint.len() > 2048
        || endpoint.bytes().any(|b| b < 0x20 || b == 0x7f)
        || endpoint.chars().any(char::is_whitespace)
    {
        return Err("push endpoint must be a valid https URL".into());
    }
    let (is_http, rest) = if let Some(r) = endpoint.strip_prefix("https://") {
        (false, r)
    } else if let Some(r) = endpoint.strip_prefix("http://")
        && allow_local
    {
        (true, r)
    } else {
        return Err("push endpoint must be an https URL".into());
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = extract_host(authority)?;
    if is_http {
        if !is_loopback_host(host) {
            return Err("push endpoint must be an https URL".into());
        }
    } else if is_forbidden_host(host) && !(allow_local && is_loopback_host(host)) {
        return Err("push endpoint host is not allowed".into());
    }
    let pub_bytes = b64url_decode(p256dh).ok_or("invalid p256dh key")?;
    if pub_bytes.len() != 65 || pub_bytes[0] != 0x04 {
        return Err("p256dh must be a 65-byte uncompressed P-256 point".into());
    }
    let auth_bytes = b64url_decode(auth).ok_or("invalid auth secret")?;
    if auth_bytes.len() != 16 {
        return Err("auth secret must be 16 bytes".into());
    }
    Ok(())
}

fn save(list: &[Subscription]) -> Result<(), String> {
    let path = file_path();
    if let Some(parent) = path.parent() {
        crate::sys::create_private_dir(parent)
            .map_err(|e| format!("push subscriptions not saved: {e}"))?;
    }
    let bytes = serde_json::to_vec(list).map_err(|e| e.to_string())?;
    crate::sys::write_private_atomic(&path, &bytes)
        .map_err(|e| format!("push subscriptions not saved: {e}"))
}

fn load_or_create_vapid_key() -> Result<EcdsaKeyPair, String> {
    let rng = SystemRandom::new();
    if let Some(stored) = keychain::get(KEYCHAIN_ACCOUNT).map_err(|e| e.to_string())?
        && let Some(pkcs8) = b64url_decode(&stored)
        && let Ok(pair) = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &pkcs8, &rng)
    {
        return Ok(pair);
    }
    let doc = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng)
        .map_err(|_| "cannot generate VAPID key".to_owned())?;
    let encoded = b64url_encode(doc.as_ref());
    keychain::put(KEYCHAIN_ACCOUNT, &encoded).map_err(|e| e.to_string())?;
    EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, doc.as_ref(), &rng)
        .map_err(|_| "cannot parse generated VAPID key".to_owned())
}

fn endpoint_origin(endpoint: &str) -> Result<String, String> {
    let (scheme, rest) = endpoint.split_once("://").ok_or("bad endpoint URL")?;
    if scheme.is_empty() {
        return Err("bad endpoint URL".into());
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    extract_host(authority)?;
    Ok(format!("{scheme}://{authority}"))
}

/// Builds an RFC 8292 VAPID `Authorization` header (`vapid t=<jwt>, k=<pub>`).
fn vapid_auth_header(pair: &EcdsaKeyPair, endpoint: &str) -> Result<String, String> {
    let aud = endpoint_origin(endpoint)?;
    let exp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
        + 12 * 3600;
    let header = b64url_encode(br#"{"typ":"JWT","alg":"ES256"}"#);
    let claims = json!({
        "aud": aud,
        "exp": exp,
        "sub": "mailto:bate@localhost",
    })
    .to_string();
    let claims_b64 = b64url_encode(claims.as_bytes());
    let signing_input = format!("{header}.{claims_b64}");
    let rng = SystemRandom::new();
    let sig = pair
        .sign(&rng, signing_input.as_bytes())
        .map_err(|_| "VAPID signing failed".to_owned())?;
    let jwt = format!("{signing_input}.{}", b64url_encode(sig.as_ref()));
    let pub_b64 = b64url_encode(pair.public_key().as_ref());
    Ok(format!("vapid t={jwt}, k={pub_b64}"))
}

struct Len(usize);
impl hkdf::KeyType for Len {
    fn len(&self) -> usize {
        self.0
    }
}

/// Encrypts `plaintext` according to RFC 8291 (`aes128gcm` content coding).
fn encrypt_rfc8291(p256dh: &[u8], auth_secret: &[u8], plaintext: &[u8]) -> Result<Vec<u8>, String> {
    if plaintext.len() > MAX_PLAINTEXT_BYTES {
        return Err(format!(
            "push payload exceeds {MAX_PLAINTEXT_BYTES}-byte RFC 8291 record limit"
        ));
    }
    let rng = SystemRandom::new();
    let mut salt = [0u8; 16];
    rng.fill(&mut salt).map_err(|_| "rng failed")?;
    let ephemeral =
        EphemeralPrivateKey::generate(&agreement::ECDH_P256, &rng).map_err(|_| "ecdh failed")?;
    let as_pub = ephemeral
        .compute_public_key()
        .map_err(|_| "pub key failed")?;
    let as_pub_bytes = as_pub.as_ref();
    let ua_pub = UnparsedPublicKey::new(&agreement::ECDH_P256, p256dh);

    let shared = agreement::agree_ephemeral(ephemeral, &ua_pub, |secret| secret.to_vec())
        .map_err(|_| "ecdh agree failed")?;

    // PRK_key = HKDF-Extract(salt=auth_secret, IKM=ecdh_secret)
    let auth_salt = hkdf::Salt::new(hkdf::HKDF_SHA256, auth_secret);
    let prk_key = auth_salt.extract(&shared);
    let mut key_info = Vec::with_capacity(14 + p256dh.len() + as_pub_bytes.len());
    key_info.extend_from_slice(b"WebPush: info\0");
    key_info.extend_from_slice(p256dh);
    key_info.extend_from_slice(as_pub_bytes);
    let mut ikm = [0u8; 32];
    prk_key
        .expand(&[&key_info], Len(32))
        .and_then(|okm| okm.fill(&mut ikm))
        .map_err(|_| "hkdf ikm failed")?;

    // PRK = HKDF-Extract(salt=salt, IKM=ikm)
    let msg_salt = hkdf::Salt::new(hkdf::HKDF_SHA256, &salt);
    let prk = msg_salt.extract(&ikm);
    let mut cek = [0u8; 16];
    prk.expand(&[b"Content-Encoding: aes128gcm\0"], Len(16))
        .and_then(|okm| okm.fill(&mut cek))
        .map_err(|_| "hkdf cek failed")?;
    let mut nonce_bytes = [0u8; 12];
    prk.expand(&[b"Content-Encoding: nonce\0"], Len(12))
        .and_then(|okm| okm.fill(&mut nonce_bytes))
        .map_err(|_| "hkdf nonce failed")?;

    // Plaintext + RFC 8188 delimiter 0x02 (final record).
    let mut buf = Vec::with_capacity(plaintext.len() + 1 + AES_128_GCM.tag_len());
    buf.extend_from_slice(plaintext);
    buf.push(0x02);
    let key = LessSafeKey::new(UnboundKey::new(&AES_128_GCM, &cek).map_err(|_| "aead key")?);
    key.seal_in_place_append_tag(
        Nonce::assume_unique_for_key(nonce_bytes),
        Aad::empty(),
        &mut buf,
    )
    .map_err(|_| "aead seal failed")?;

    // RFC 8188 header: salt(16) || rs(4, BE=4096) || idlen(1=65) || keyid(65) || ciphertext.
    let mut out = Vec::with_capacity(16 + 4 + 1 + as_pub_bytes.len() + buf.len());
    out.extend_from_slice(&salt);
    out.extend_from_slice(&RECORD_SIZE.to_be_bytes());
    out.push(as_pub_bytes.len() as u8);
    out.extend_from_slice(as_pub_bytes);
    out.extend_from_slice(&buf);
    Ok(out)
}

fn send_one(
    agent: &ureq::Agent,
    pair: &EcdsaKeyPair,
    sub: &Subscription,
    plaintext: &[u8],
) -> Result<u16, String> {
    let p256dh = b64url_decode(&sub.p256dh).ok_or("invalid p256dh")?;
    let auth = b64url_decode(&sub.auth).ok_or("invalid auth")?;
    let body = encrypt_rfc8291(&p256dh, &auth, plaintext)?;
    let auth_header = vapid_auth_header(pair, &sub.endpoint)?;
    let resp = agent
        .post(&sub.endpoint)
        .header("TTL", "300")
        .header("Content-Encoding", "aes128gcm")
        .header("Content-Type", "application/octet-stream")
        .header("Authorization", &auth_header)
        .send(&body[..])
        .map_err(|e| e.to_string())?;
    Ok(resp.status().as_u16())
}

/// Base64url encoding without padding (RFC 4648 Section 5).
pub fn b64url_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |acc, (i, &b)| acc | (u32::from(b) << (16 - 8 * i)));
        let count = chunk.len() + 1;
        for i in 0..count {
            out.push(TABLE[((n >> (18 - 6 * i)) & 63) as usize] as char);
        }
    }
    out
}

/// Base64url decoding (accepts padded or unpadded input).
pub fn b64url_decode(input: &str) -> Option<Vec<u8>> {
    let trimmed = input.trim_end_matches('=');
    let mut out = Vec::with_capacity((trimmed.len() * 3) / 4);
    let val = |b: u8| -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'-' | b'+' => Some(62),
            b'_' | b'/' => Some(63),
            _ => None,
        }
    };
    let bytes = trimmed.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let rem = bytes.len() - i;
        if rem == 1 {
            return None;
        }
        let a = val(bytes[i])?;
        let b = val(bytes[i + 1])?;
        out.push((a << 2) | (b >> 4));
        if rem >= 3 {
            let c = val(bytes[i + 2])?;
            out.push((b << 4) | (c >> 2));
            if rem >= 4 {
                let d = val(bytes[i + 3])?;
                out.push((c << 6) | d);
            }
        }
        i += 4;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64url_round_trips() {
        for sample in [&b""[..], b"f", b"fo", b"foo", &[0u8, 255, 128, 63, 62]] {
            let enc = b64url_encode(sample);
            assert!(!enc.contains('='));
            assert_eq!(b64url_decode(&enc).as_deref(), Some(sample));
        }
    }

    #[test]
    fn secret_prompt_payload_redacts_bot_text_and_secret_names() {
        let payload =
            payload_for_question("Ada", "Type secret github_password for example.com", true);
        let text = payload.to_string();
        assert!(!text.contains("github_password"));
        assert!(!text.contains("example.com"));
        assert_eq!(payload["tag"], "bate-secret");
        assert!(payload["body"].as_str().unwrap().contains("Ada"));

        let normal = payload_for_question("Ada", "Run cargo test?", false);
        assert_eq!(normal["title"], "Ada needs you");
        assert_eq!(normal["body"], "Run cargo test?");
        assert_eq!(normal["tag"], "bate-ask");
    }

    #[test]
    fn vapid_jwt_and_rfc8291_encryption_produce_valid_frames() {
        let rng = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
        let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8.as_ref(), &rng)
            .unwrap();

        let header = vapid_auth_header(&pair, "https://push.example.net/sub/123").unwrap();
        assert!(header.starts_with("vapid t="));
        let token = header
            .strip_prefix("vapid t=")
            .unwrap()
            .split(", k=")
            .next()
            .unwrap();
        let parts: Vec<&str> = token.split('.').collect();
        assert_eq!(parts.len(), 3);
        assert_eq!(b64url_decode(parts[2]).unwrap().len(), 64);

        // Encrypt against a freshly generated UA P-256 public key + 16-byte auth secret.
        let ua_key = EphemeralPrivateKey::generate(&agreement::ECDH_P256, &rng).unwrap();
        let ua_pub = ua_key.compute_public_key().unwrap();
        let auth = [7u8; 16];
        let body = encrypt_rfc8291(ua_pub.as_ref(), &auth, br#"{"title":"Bate"}"#).unwrap();
        // Header: 16 salt + 4 rs + 1 idlen(65) + 65 pubkey = 86 bytes, plus ciphertext+tag.
        assert!(body.len() > 86 + 16);
        assert_eq!(body[20], 65);
        assert_eq!(body[21], 0x04);
    }

    #[test]
    fn subscription_validation_rejects_non_https_and_bad_keys() {
        let rng = SystemRandom::new();
        let ua_key = EphemeralPrivateKey::generate(&agreement::ECDH_P256, &rng).unwrap();
        let p256dh = b64url_encode(ua_key.compute_public_key().unwrap().as_ref());
        let auth = b64url_encode(&[1u8; 16]);

        assert!(
            validate_subscription_with("https://push.example.net/1", &p256dh, &auth, false).is_ok()
        );
        assert!(
            validate_subscription_with("http://evil.example.net/1", &p256dh, &auth, false).is_err()
        );
        assert!(
            validate_subscription_with("https://push.example.net/1", "short", &auth, false)
                .is_err()
        );
        assert!(
            validate_subscription_with("https://push.example.net/1", &p256dh, "short", false)
                .is_err()
        );

        // SSRF / non-public / userinfo / control-character rejections (CWE-918).
        for bad in [
            "https://127.0.0.1/sub",
            "https://127.0.0.1:8443/sub",
            "https://localhost/sub",
            "https://foo.localhost/sub",
            "https://printer.local/sub",
            "https://metadata.google.internal/sub",
            "https://0.0.0.0/sub",
            "https://10.0.0.1/sub",
            "https://100.64.0.1/sub",
            "https://169.254.169.254/latest/meta-data/",
            "https://172.16.0.1/sub",
            "https://192.168.1.1/sub",
            "https://[::1]/sub",
            "https://[::]/sub",
            "https://[fc00::1]/sub",
            "https://[fd12:3456::1]/sub",
            "https://[fe80::1]/sub",
            "https://[fec0::1]/sub",
            "https://[::ffff:127.0.0.1]/sub",
            "https://[::ffff:169.254.169.254]/sub",
            "https://127.1/sub",
            "https://0177.0.0.1/sub",
            "https://2130706433/sub",
            "https://user:pass@push.example.net/sub",
            "https:///sub",
            "https://:443/sub",
            "https://push.example.net/sub\r\nX-Evil: 1",
            "https://push.example.net/sub\x7f",
            "http://127.0.0.1:8080/sub",
        ] {
            assert!(
                validate_subscription_with(bad, &p256dh, &auth, false).is_err(),
                "should reject {bad}"
            );
        }

        // Debug allow_local permits loopback HTTP only, never private/non-loopback hosts.
        assert!(
            validate_subscription_with("http://127.0.0.1:9999/push", &p256dh, &auth, true).is_ok()
        );
        assert!(
            validate_subscription_with("http://169.254.169.254/push", &p256dh, &auth, true)
                .is_err()
        );
        assert!(
            validate_subscription_with("http://evil.example.net/push", &p256dh, &auth, true)
                .is_err()
        );
    }

    #[test]
    fn endpoint_origin_handles_query_fragment_and_rejects_userinfo() {
        assert_eq!(
            endpoint_origin("https://push.example.net?foo=bar").unwrap(),
            "https://push.example.net"
        );
        assert_eq!(
            endpoint_origin("https://push.example.net#frag").unwrap(),
            "https://push.example.net"
        );
        assert_eq!(
            endpoint_origin("https://push.example.net:8443/sub?a=1#b").unwrap(),
            "https://push.example.net:8443"
        );
        assert!(endpoint_origin("https://user@push.example.net/sub").is_err());
        assert!(endpoint_origin("https:///sub").is_err());
        assert!(endpoint_origin("https://:443/sub").is_err());
    }

    #[test]
    fn encrypt_rfc8291_enforces_single_record_plaintext_bound() {
        let rng = SystemRandom::new();
        let ua_key = EphemeralPrivateKey::generate(&agreement::ECDH_P256, &rng).unwrap();
        let ua_pub = ua_key.compute_public_key().unwrap();
        let auth = [7u8; 16];

        assert!(encrypt_rfc8291(ua_pub.as_ref(), &auth, &[b'a'; 4079]).is_ok());
        assert!(encrypt_rfc8291(ua_pub.as_ref(), &auth, &[b'a'; 4080]).is_err());
    }

    #[test]
    fn push_agent_blocks_redirects_and_enforces_https_only() {
        use std::io::{ErrorKind, Read, Write};
        use std::net::TcpListener;

        let rng = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
        let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8.as_ref(), &rng)
            .unwrap();
        let ua_key = EphemeralPrivateKey::generate(&agreement::ECDH_P256, &rng).unwrap();
        let p256dh = b64url_encode(ua_key.compute_public_key().unwrap().as_ref());
        let auth = b64url_encode(&[9u8; 16]);

        // Server B is the redirect target and must never receive a connection.
        let listener_b = TcpListener::bind("127.0.0.1:0").unwrap();
        listener_b.set_nonblocking(true).unwrap();
        let port_b = listener_b.local_addr().unwrap().port();

        // Server A responds with 307 Temporary Redirect to Server B.
        let listener_a = TcpListener::bind("127.0.0.1:0").unwrap();
        let port_a = listener_a.local_addr().unwrap().port();
        let server_a = std::thread::spawn(move || {
            let (mut stream, _) = listener_a.accept().unwrap();
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut req = Vec::new();
            let mut buf = [0u8; 1024];
            let mut header_end = None;
            while header_end.is_none() {
                let n = stream.read(&mut buf).unwrap();
                if n == 0 {
                    break;
                }
                req.extend_from_slice(&buf[..n]);
                header_end = req.windows(4).position(|w| w == b"\r\n\r\n").map(|p| p + 4);
            }
            if let Some(end) = header_end {
                let head = String::from_utf8_lossy(&req[..end]);
                let content_len: usize = head
                    .lines()
                    .find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        if k.eq_ignore_ascii_case("content-length") {
                            v.trim().parse().ok()
                        } else {
                            None
                        }
                    })
                    .unwrap_or(0);
                let mut have = req.len() - end;
                while have < content_len {
                    let n = stream.read(&mut buf).unwrap();
                    if n == 0 {
                        break;
                    }
                    have += n;
                }
            }
            let resp = format!(
                "HTTP/1.1 307 Temporary Redirect\r\nLocation: http://127.0.0.1:{port_b}/secret\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            stream.write_all(resp.as_bytes()).unwrap();
            let _ = stream.flush();
        });

        let sub = Subscription {
            device: "dev1".into(),
            endpoint: format!("http://127.0.0.1:{port_a}/push"),
            p256dh,
            auth,
        };

        // Outside debug localhost mode, push_agent(false) refuses plaintext HTTP outright.
        assert!(send_one(&push_agent(false), &pair, &sub, br#"{"title":"Bate"}"#).is_err());

        // With allow_local = true, push_agent(true) posts to server A and never follows the 307.
        let status = send_one(&push_agent(true), &pair, &sub, br#"{"title":"Bate"}"#).unwrap();
        assert_eq!(status, 307);
        server_a.join().unwrap();

        match listener_b.accept() {
            Err(e) if e.kind() == ErrorKind::WouldBlock => {}
            other => panic!("redirect target server B should never be hit, got: {other:?}"),
        }
    }
}
