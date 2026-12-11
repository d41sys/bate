//! The bug-report archive: the service's logs and settings with secrets removed.
//!
//! Settings carry no connector value that can hold a secret: only the names of
//! `env` and header entries, the number of arguments, and a URL's scheme and host.
//! Logs are scrubbed of every such stored value, of what follows a word that
//! announces a secret (`token=…`, `Authorization: …`), and of PEM blocks.
//! Conversations are not included.

use crate::store::Store;
use crate::{keychain, paths, sys};
use proto::connectors::Transport;
use serde_json::{Value, json};
use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const REMOVED: &str = "[removed]";
const VAPID_KEYCHAIN_ACCOUNT: &str = "vapid.key";
/// A stored value shorter than this is not searched for in logs: it would match ordinary text.
const MIN_SECRET: usize = 4;
/// A whole argument or a piece of a URL's path shorter than this is taken for an ordinary word.
const MIN_WORD: usize = 12;
/// What follows one of these and a `:` or `=` is removed, as is the word after `bearer` and
/// after a flag that ends in one (`--api-key value`). Longer names first: the first match wins.
/// `key` also covers `api_key`, `apikey` and `secret_key`; `auth` covers `oauth`.
const NAMES: [&str; 13] = [
    "authorization",
    "credential",
    "signature",
    "password",
    "passwd",
    "cookie",
    "secret",
    "bearer",
    "token",
    "auth",
    "pwd",
    "sig",
    "key",
];
/// After these the value runs to the end of the line: it has a scheme and may have spaces.
const WHOLE_LINE: [&str; 3] = ["authorization", "auth", "cookie"];

/// What a report takes from the store: the settings it shows, and the secrets it must not.
pub fn gather(store: &Store) -> io::Result<(Value, Vec<String>)> {
    let mut secrets: Vec<String> = ["BATE_MODEL_API_KEY", crate::limit::FALLBACK_KEY]
        .into_iter()
        .filter_map(|name| std::env::var(name).ok())
        .filter(|key| !key.is_empty())
        .collect();
    if let Some((_, Some(key))) = store.provider().map_err(io::Error::other)? {
        secrets.push(key);
    }
    for profile in store.provider_profiles().map_err(io::Error::other)? {
        if profile.has_key
            && let Some(key) = store
                .provider_profile_key(&profile.id)
                .map_err(io::Error::other)?
        {
            secrets.push(key);
        }
    }
    if let Some(chatgpt) = store.chatgpt().map_err(io::Error::other)? {
        let tokens = [chatgpt.access_token, chatgpt.refresh_token];
        secrets.extend(tokens.into_iter().filter(|t| !t.is_empty()));
    }
    for (_, _, token) in store.channels().map_err(io::Error::other)? {
        secrets.push(token);
    }
    if let Some(vapid) = keychain::get(VAPID_KEYCHAIN_ACCOUNT).map_err(io::Error::other)? {
        secrets.push(vapid);
    }
    let mut bots = Vec::new();
    for bot in store.bots().map_err(io::Error::other)? {
        for (name, _, _) in store.secrets_scoped(&bot.id).map_err(io::Error::other)? {
            if let Some(value) = store
                .secret_value(&bot.id, &name)
                .map_err(io::Error::other)?
            {
                push_secret_variants(&mut secrets, value);
            }
        }
        let mut connectors = Vec::new();
        for c in store.connectors(&bot.id).map_err(io::Error::other)? {
            if let Some(tokens) = store.tokens(&bot.id, &c.name).map_err(io::Error::other)? {
                secrets.push(tokens.access);
                if let Some(refresh) = tokens.refresh {
                    secrets.push(refresh);
                }
            }
            let transport = match &c.transport {
                Transport::Stdio { command, args, env } => {
                    for value in env.values() {
                        secrets.push(value.clone());
                        secrets.extend(value.lines().map(str::to_owned));
                    }
                    for arg in args {
                        // `--key=abc`: the value alone may be logged; a short bare argument is a word.
                        match arg.split_once('=') {
                            Some((_, value)) => secrets.extend([arg.clone(), value.to_owned()]),
                            None if arg.len() >= MIN_WORD => secrets.push(arg.clone()),
                            None => {}
                        }
                    }
                    json!({"type": "stdio", "command": command, "args": args.len(),
                        "env": env.keys().collect::<Vec<_>>()})
                }
                Transport::Http { url, headers } => {
                    for value in headers.values() {
                        secrets.push(value.clone());
                        // `Bearer abc`, `sid=abc; t=x`: a part alone may be logged too.
                        secrets.extend(
                            value
                                .split([' ', '\t', ';', ',', '='])
                                .filter(|part| {
                                    !["bearer", "basic"]
                                        .contains(&part.to_ascii_lowercase().as_str())
                                })
                                .map(str::to_owned),
                        );
                    }
                    let (address, parts) = url_parts(url);
                    secrets.push(url.clone());
                    secrets.extend(parts);
                    json!({"type": "http", "url": address,
                        "headers": headers.keys().collect::<Vec<_>>()})
                }
            };
            connectors.push(json!({"name": c.name, "enabled": c.enabled, "transport": transport}));
        }
        let routines: Vec<Value> = store
            .routines(&bot.id)
            .map_err(io::Error::other)?
            .into_iter()
            .map(|r| {
                json!({"id": r.id, "enabled": r.enabled, "schedule": r.schedule,
                    "anchor": r.anchor, "nextRunMs": r.next_run_ms, "lastRun": r.last_run})
            })
            .collect();
        bots.push(json!({"id": bot.id, "createdAt": bot.created_at,
            "routines": routines, "connectors": connectors}));
    }
    let settings = json!({
        "appd": env!("CARGO_PKG_VERSION"),
        "engineProtocol": proto::PROTOCOL,
        "windowProtocol": proto::WINDOW_PROTOCOL,
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "bots": bots,
    });
    secrets.retain(|s| s.len() >= MIN_SECRET);
    // Longest first, so a secret that contains another one goes whole.
    secrets.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    secrets.dedup();
    Ok((settings, secrets))
}

/// Adds a bot site secret and its form/URI percent-encoded forms, skipping short values
/// whose encoded punctuation could match ordinary text.
fn push_secret_variants(secrets: &mut Vec<String>, value: String) {
    if value.len() < MIN_SECRET {
        return;
    }
    let form_upper = percent(&value, true, true);
    let form_lower = percent(&value, true, false);
    let uri_upper = percent(&value, false, true);
    let uri_lower = percent(&value, false, false);
    secrets.push(value);
    secrets.push(form_upper);
    secrets.push(form_lower);
    secrets.push(uri_upper);
    secrets.push(uri_lower);
}

/// `value` as a form or an address writes it: letters, digits and a few marks as they are,
/// the rest as `%XX` (or `%xx`), and a space as `+` in a form.
fn percent(value: &str, form: bool, upper: bool) -> String {
    let mut out = String::with_capacity(value.len());
    for b in value.bytes() {
        match b {
            b'*' if form => out.push('*'),
            b'~' if !form => out.push('~'),
            b' ' if form => out.push('+'),
            b'-' | b'.' | b'_' => out.push(b as char),
            b if b.is_ascii_alphanumeric() => out.push(b as char),
            b if upper => {
                let _ = write!(out, "%{b:02X}");
            }
            b => {
                let _ = write!(out, "%{b:02x}");
            }
        }
    }
    out
}

/// Writes `reports/bate-report-<now_ms>.tar.gz` under the service's home and returns its path.
/// It reads the logs and runs `tar`: not for the core's thread.
pub fn write(settings: &Value, secrets: &[String], now_ms: u64) -> io::Result<PathBuf> {
    let reports = paths::home().join("reports");
    sys::create_private_dir(&reports)?;
    let staging = reports.join(format!(".staging-{}", sys::random_hex(4)));
    let archive = reports.join(format!("bate-report-{now_ms}.tar.gz"));
    let built = build(&paths::logs(), &staging, &archive, settings, secrets);
    let _ = fs::remove_dir_all(&staging);
    built.map(|()| archive)
}

/// `scheme://host[:port]` of `url`, and the parts of the rest that may be secret: user and
/// password, query values, and long pieces of the path.
fn url_parts(url: &str) -> (String, Vec<String>) {
    let (scheme, rest) = url.split_once("://").unwrap_or(("", url));
    let (authority, tail) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    let (userinfo, host) = authority.rsplit_once('@').unwrap_or(("", authority));
    let mut parts: Vec<String> = userinfo.split(':').map(str::to_owned).collect();
    let (path, query) = tail.split_once('?').unwrap_or((tail, ""));
    parts.extend(
        path.split(['/', '#'])
            .filter(|piece| piece.len() >= MIN_WORD)
            .map(str::to_owned),
    );
    for pair in query.split(['&', '#']) {
        parts.push(pair.split_once('=').map_or(pair, |(_, v)| v).to_owned());
    }
    (format!("{scheme}://{host}"), parts)
}

fn build(
    logs: &Path,
    staging: &Path,
    archive: &Path,
    settings: &Value,
    secrets: &[String],
) -> io::Result<()> {
    fs::create_dir_all(staging.join("logs"))?;
    let pretty = serde_json::to_string_pretty(settings).map_err(io::Error::other)?;
    // Scrubbed too: a routine's last error is free text.
    fs::write(staging.join("settings.json"), scrub(&pretty, secrets))?;
    for entry in fs::read_dir(logs)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let bytes = match fs::read(entry.path()) {
            Ok(bytes) => bytes,
            // Rotated away since the folder was listed.
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        fs::write(
            staging.join("logs").join(entry.file_name()),
            scrub(&String::from_utf8_lossy(&bytes), secrets),
        )?;
    }
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(archive)?;
    let mut cmd = Command::new("/usr/bin/tar");
    // No `._` files with extended attributes.
    cmd.env("COPYFILE_DISABLE", "1")
        .args(["-czf", "-", "-C"])
        .arg(staging)
        .args(["settings.json", "logs"])
        .stdin(Stdio::null())
        .stdout(Stdio::from(file));
    let spawned = {
        let _spawning = sys::SPAWN.lock().unwrap_or_else(|e| e.into_inner());
        cmd.spawn()
    };
    drop(cmd);
    let result = spawned
        .and_then(|mut child| child.wait())
        .and_then(|status| {
            if status.success() {
                Ok(())
            } else {
                Err(io::Error::other(format!("tar: {status}")))
            }
        });
    if result.is_err() {
        let _ = fs::remove_file(archive);
    }
    result
}

/// `text` without the known `secrets`, without PEM blocks and without what follows a word that
/// announces a secret.
fn scrub(text: &str, secrets: &[String]) -> String {
    let mut text = text.to_owned();
    for secret in secrets {
        text = text.replace(secret.as_str(), REMOVED);
    }
    without_pem(&text)
        .split_inclusive('\n')
        .map(scrub_line)
        .collect()
}

/// `text` with each PEM block (`-----BEGIN …` to the end of its `-----END` line) removed.
fn without_pem(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(begin) = rest.find("-----BEGIN") {
        out.push_str(&rest[..begin]);
        out.push_str(REMOVED);
        let block = &rest[begin..];
        // A block that never ends goes to the end.
        rest = block.find("-----END").map_or("", |end| {
            let last = &block[end..];
            &last[last.find('\n').unwrap_or(last.len())..]
        });
    }
    out.push_str(rest);
    out
}

fn scrub_line(line: &str) -> String {
    // ASCII lower case keeps every byte offset.
    let lower = line.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let line_end = line.trim_end_matches(['\r', '\n']).len();
    let skip = |mut at: usize, set: &[u8]| {
        while at < line_end && set.contains(&bytes[at]) {
            at += 1;
        }
        at
    };
    let mut out = String::with_capacity(line.len());
    let (mut copied, mut i) = (0, 0);
    while i < line_end {
        let Some(name) = NAMES.iter().find(|n| lower[i..].starts_with(**n)) else {
            // To the next character, not into the middle of one.
            i += 1;
            while !lower.is_char_boundary(i) {
                i += 1;
            }
            continue;
        };
        // `--api-key value`: a flag gives its value after a space.
        let word = lower[..i].rfind([' ', '\t']).map_or(0, |n| n + 1);
        let spaced = *name == "bearer" || bytes[word] == b'-';
        i += name.len();
        // Quotes may be escaped (`\"token\":\"abc\"`).
        let after = skip(i, b"\"'\\ \t");
        let start = if after < line_end && b":=".contains(&bytes[after]) {
            skip(after + 1, b"\"'\\ \t")
        } else if spaced && after > i {
            after
        } else {
            continue;
        };
        let quote = bytes[..start]
            .last()
            .copied()
            .filter(|b| b"\"'".contains(b));
        let end = match quote {
            // To the closing quote, or the backslash that escapes it.
            Some(q) => bytes[start..line_end]
                .iter()
                .position(|b| *b == q || *b == b'\\')
                .map_or(line_end, |n| start + n),
            None if WHOLE_LINE.contains(name) => line_end,
            None => bytes[start..line_end]
                .iter()
                .position(|b| b" \t&\"'".contains(b))
                .map_or(line_end, |n| start + n),
        };
        if end > start && &line[start..end] != REMOVED {
            out.push_str(&line[copied..start]);
            out.push_str(REMOVED);
            copied = end;
        }
        i = end.max(i);
    }
    out.push_str(&line[copied..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_secrets_and_announced_ones_are_removed_and_the_rest_is_kept() {
        let secrets = ["abc-long-secret".to_owned(), "abc-long".to_owned()];
        let cases = [
            (
                "connector x: got abc-long-secret back",
                "connector x: got [removed] back",
            ),
            (
                "Authorization: Bearer eyJhbGciOi.x.y",
                "Authorization: [removed]",
            ),
            (
                "Authorization: Basic dXNlcjpwYXNz",
                "Authorization: [removed]",
            ),
            (
                "auth: token ghp_x and more\nnext line",
                "auth: [removed]\nnext line",
            ),
            ("Cookie: sid=abc; t=x", "Cookie: [removed]"),
            ("header bearer tok_123 sent", "header bearer [removed] sent"),
            (
                "GET /mcp?api_key=k1&page=2",
                "GET /mcp?api_key=[removed]&page=2",
            ),
            (
                r#"{"access_token": "t0k", "n": 1}"#,
                r#"{"access_token": "[removed]", "n": 1}"#,
            ),
            (
                r#"sent {\"token\":\"abc\"} ok"#,
                r#"sent {\"token\":\"[removed]\"} ok"#,
            ),
            (
                r#"password="correct horse battery" ok"#,
                r#"password="[removed]" ok"#,
            ),
            ("password=a,b;c next", "password=[removed] next"),
            ("token:\tabc", "token:\t[removed]"),
            ("PASSWORD = hunter2", "PASSWORD = [removed]"),
            ("client_secret='s3'", "client_secret='[removed]'"),
            (
                "ran tool --api-key sk-x --port 80",
                "ran tool --api-key [removed] --port 80",
            ),
            ("pwd=é1ñ sig=ü2 done", "pwd=[removed] sig=[removed] done"),
            (
                "key is -----BEGIN PRIVATE KEY-----\nMIIE\nxyz\n-----END PRIVATE KEY-----\nafter",
                "key is [removed]\nafter",
            ),
            // Not secrets: no `:` or `=` right after the word, and ordinary text.
            ("used 512 tokens: fine", "used 512 tokens: fine"),
            (
                "the key to the café is patience",
                "the key to the café is patience",
            ),
            ("bot 1a2b: turn ended\r\n", "bot 1a2b: turn ended\r\n"),
        ];
        for (text, expected) in cases {
            assert_eq!(scrub(text, &secrets), expected, "{text}");
        }
    }

    #[test]
    fn a_url_keeps_only_its_scheme_and_host() {
        let (address, parts) = url_parts(
            "https://user:pa55word@example.com:8443/mcp/s/0123456789abcdef/mcp?sig=q1w2&x=1#frag",
        );
        assert_eq!(address, "https://example.com:8443");
        for secret in ["user", "pa55word", "0123456789abcdef", "q1w2"] {
            assert!(parts.iter().any(|p| p == secret), "{secret} in {parts:?}");
        }
        assert!(!parts.iter().any(|p| p == "mcp"), "{parts:?}");
    }

    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    struct EnvGuard {
        _lock: std::sync::MutexGuard<'static, ()>,
        prev_keychain: Option<std::ffi::OsString>,
        prev_ask: Option<std::ffi::OsString>,
        dir: PathBuf,
    }

    impl EnvGuard {
        fn new(name: &str) -> Self {
            let lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            let dir = std::env::temp_dir().join(format!(
                "appd-report-{name}-{}-{}",
                std::process::id(),
                sys::random_hex(4)
            ));
            fs::create_dir_all(&dir).unwrap();
            let prev_keychain = std::env::var_os("APPD_KEYCHAIN");
            let prev_ask = std::env::var_os("APPD_KEYCHAIN_ASK");
            // SAFETY: `ENV_LOCK` serializes all tests in this module that touch `APPD_KEYCHAIN`
            // or `APPD_KEYCHAIN_ASK`, and no other unit test in `appd` reads those variables.
            unsafe {
                std::env::set_var("APPD_KEYCHAIN", dir.join("test.keychain"));
                std::env::remove_var("APPD_KEYCHAIN_ASK");
            }
            Self {
                _lock: lock,
                prev_keychain,
                prev_ask,
                dir,
            }
        }

        #[cfg(debug_assertions)]
        fn set_ask(&self, ask_dir: &Path) {
            // SAFETY: `self._lock` is held for the lifetime of `EnvGuard`.
            unsafe {
                std::env::set_var("APPD_KEYCHAIN_ASK", ask_dir);
            }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            // SAFETY: `self._lock` is still held until after `drop` finishes.
            unsafe {
                match &self.prev_keychain {
                    Some(v) => std::env::set_var("APPD_KEYCHAIN", v),
                    None => std::env::remove_var("APPD_KEYCHAIN"),
                }
                match &self.prev_ask {
                    Some(v) => std::env::set_var("APPD_KEYCHAIN_ASK", v),
                    None => std::env::remove_var("APPD_KEYCHAIN_ASK"),
                }
            }
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    fn http_oauth_connector(name: &str) -> proto::connectors::Connector {
        proto::connectors::Connector {
            name: name.to_owned(),
            enabled: true,
            transport: Transport::Http {
                url: "https://mcp.example.com/mcp".to_owned(),
                headers: std::collections::BTreeMap::new(),
            },
            oauth: true,
            client_id: None,
            signed_in: None,
        }
    }

    #[test]
    fn gather_and_build_scrub_bot_secrets_oauth_tokens_and_vapid_key_with_0600_archive() {
        use std::os::unix::fs::PermissionsExt;

        let env = EnvGuard::new("scrub");
        let store = Store::open(&env.dir.join("app.db")).unwrap();
        store.create_bot("b1", "Ada", 1).unwrap();

        let provider_key = format!("prov-SECRET-{}", sys::random_hex(4));
        let cgpt_access = format!("cgpt-access-SECRET-{}", sys::random_hex(4));
        let cgpt_refresh = format!("cgpt-refresh-SECRET-{}", sys::random_hex(4));
        let site_secret = format!("p@ss/w0rd SECRET+{}", sys::random_hex(4));
        let oauth_access = format!("oauth-access-SECRET-{}", sys::random_hex(4));
        let oauth_refresh = format!("oauth-refresh-SECRET-{}", sys::random_hex(4));
        let vapid_secret = format!("vapid_key_SECRET_{}", sys::random_hex(8));

        store
            .set_provider("http://127.0.0.1:1234/v1", Some(&provider_key))
            .unwrap();
        store
            .set_chatgpt(&crate::chatgpt::Saved {
                host_id: "host-1".into(),
                client_id: "client-1".into(),
                access_token: cgpt_access.clone(),
                refresh_token: cgpt_refresh.clone(),
                expires_ms: 100,
            })
            .unwrap();
        store
            .put_secret_scoped("b1", "github", "github.com", "", &site_secret)
            .unwrap();
        store
            .put_connector("b1", &http_oauth_connector("linear"))
            .unwrap();
        store.oauth_key("b1", "linear", "oauth-key-1").unwrap();
        assert!(
            store
                .set_tokens(
                    "b1",
                    "linear",
                    Some(&crate::oauth::Tokens {
                        access: oauth_access.clone(),
                        refresh: Some(oauth_refresh.clone()),
                        expires_ms: Some(999),
                        token_endpoint: "https://mcp.example.com/token".into(),
                        client_id: "cid".into(),
                        resource: "https://mcp.example.com/mcp".into(),
                    }),
                )
                .unwrap()
        );
        keychain::put(VAPID_KEYCHAIN_ACCOUNT, &vapid_secret).unwrap();

        let (mut settings, secrets) = gather(&store).unwrap();
        // Simulate free-text routine error carrying stored secrets.
        settings["lastError"] = json!(format!(
            "failed with {site_secret} {oauth_access} {vapid_secret}"
        ));

        let form_enc = percent(&site_secret, true, true);
        let uri_upper = percent(&site_secret, false, true);
        let uri_lower = percent(&site_secret, false, false);

        let logs = env.dir.join("logs");
        let staging = env.dir.join("staging");
        let archive = env.dir.join("report.tar.gz");
        fs::create_dir_all(&logs).unwrap();
        fs::write(
            logs.join("appd.log"),
            format!(
                "raw {site_secret}\n\
                 form {form_enc}\n\
                 uri {uri_upper} and {uri_lower}\n\
                 oa {oauth_access} or {oauth_refresh}\n\
                 vp {vapid_secret}\n\
                 pr {provider_key} ca {cgpt_access} cr {cgpt_refresh}\n\
                 harmless-report-marker\n"
            ),
        )
        .unwrap();

        build(&logs, &staging, &archive, &settings, &secrets).unwrap();
        let mode = fs::metadata(&archive).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);

        // Atomic create_new refuses to overwrite an existing archive and leaves it intact.
        let staging2 = env.dir.join("staging2");
        let err = build(&logs, &staging2, &archive, &settings, &secrets).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert!(archive.exists());

        let unpacked = env.dir.join("unpacked");
        fs::create_dir_all(&unpacked).unwrap();
        let status = Command::new("/usr/bin/tar")
            .arg("-xzf")
            .arg(&archive)
            .arg("-C")
            .arg(&unpacked)
            .status()
            .unwrap();
        assert!(status.success());

        let settings_text = fs::read_to_string(unpacked.join("settings.json")).unwrap();
        let log_text = fs::read_to_string(unpacked.join("logs/appd.log")).unwrap();
        for text in [&settings_text, &log_text] {
            assert!(!text.contains("SECRET"), "{text}");
            for needle in [
                provider_key.as_str(),
                cgpt_access.as_str(),
                cgpt_refresh.as_str(),
                site_secret.as_str(),
                form_enc.as_str(),
                uri_upper.as_str(),
                uri_lower.as_str(),
                oauth_access.as_str(),
                oauth_refresh.as_str(),
                vapid_secret.as_str(),
            ] {
                assert!(!text.contains(needle), "leaked {needle} in {text}");
            }
        }
        assert!(log_text.contains("harmless-report-marker"), "{log_text}");
        let parsed: Value = serde_json::from_str(&settings_text).unwrap();
        assert_eq!(parsed["bots"][0]["connectors"][0]["name"], "linear");
    }

    #[cfg(debug_assertions)]
    #[test]
    fn gather_fails_closed_when_keychain_reads_fail() {
        let env = EnvGuard::new("fail-closed");
        let store = Store::open(&env.dir.join("app.db")).unwrap();
        store.create_bot("b1", "Ada", 1).unwrap();

        store
            .set_provider(
                "http://127.0.0.1:1234/v1",
                Some(&format!("prov-{}", sys::random_hex(4))),
            )
            .unwrap();
        store
            .set_chatgpt(&crate::chatgpt::Saved {
                host_id: "h".into(),
                client_id: "c".into(),
                access_token: format!("acc-{}", sys::random_hex(4)),
                refresh_token: format!("ref-{}", sys::random_hex(4)),
                expires_ms: 1,
            })
            .unwrap();
        store
            .put_secret_scoped(
                "b1",
                "site",
                "example.com",
                "",
                &format!("sec-{}", sys::random_hex(4)),
            )
            .unwrap();
        store
            .put_connector("b1", &http_oauth_connector("mcp"))
            .unwrap();
        store.oauth_key("b1", "mcp", "k1").unwrap();
        assert!(
            store
                .set_tokens(
                    "b1",
                    "mcp",
                    Some(&crate::oauth::Tokens {
                        access: format!("oa-{}", sys::random_hex(4)),
                        refresh: Some(format!("or-{}", sys::random_hex(4))),
                        expires_ms: None,
                        token_endpoint: "https://mcp.example.com/token".into(),
                        client_id: "cid".into(),
                        resource: "https://mcp.example.com/mcp".into(),
                    }),
                )
                .unwrap()
        );
        keychain::put(
            VAPID_KEYCHAIN_ACCOUNT,
            &format!("vap-{}", sys::random_hex(8)),
        )
        .unwrap();

        let ask_dir = env.dir.join("asks");
        fs::create_dir_all(&ask_dir).unwrap();
        env.set_ask(&ask_dir);

        // Each Keychain read fails closed in turn until every account is allowed.
        for account in [
            "provider",
            "chatgpt.access",
            "chatgpt.refresh",
            VAPID_KEYCHAIN_ACCOUNT,
            "secret:b1:site",
            "oauth:b1:mcp",
        ] {
            assert!(
                gather(&store).is_err(),
                "gather should fail closed when {account} is unavailable"
            );
            fs::write(ask_dir.join(account), b"").unwrap();
        }
        assert!(gather(&store).is_ok());
    }
}
