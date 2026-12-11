//! `botfile://localhost/<bot>/<path>`: a file from a bot's folder, or from the folder of its
//! project, for a sandboxed frame. The
//! page shows what a bot made (HTML, diagrams, pictures) without letting it reach the service:
//! each answer carries a policy that makes it an origin of its own, with no network.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tauri::Url;
use tauri::http::{Response, StatusCode, header};

/// Policy on refused answers: an opaque origin with no scripts and no sources.
pub const POLICY: &str = "sandbox; default-src 'none'; form-action 'none'; base-uri 'none'";

// shortcut: a file is read whole; stream it if bots make files larger than this to show.
const MAX_BYTES: u64 = 50 << 20;

/// Per-bot session nonces for `botfile://` frames: one cryptographically random 128-bit lowercase
/// hex value per bot id, cached for the shell's lifetime and checked in constant time.
#[derive(Default)]
pub struct NonceStore(Mutex<HashMap<String, String>>);

impl NonceStore {
    /// Returns the 32-character lowercase hex nonce for `bot`, generating one on first request.
    pub fn nonce_for(&self, bot: &str) -> Result<String, String> {
        if !is_bot_id(bot) {
            return Err("invalid bot id".into());
        }
        let mut nonces = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = nonces.get(bot) {
            return Ok(existing.clone());
        }
        let nonce = random_nonce()?;
        nonces.insert(bot.to_owned(), nonce.clone());
        Ok(nonce)
    }

    /// Checks `candidate` against `bot`'s issued nonce in constant time.
    pub fn verify(&self, bot: &str, candidate: &str) -> bool {
        if !is_bot_id(bot) {
            return false;
        }
        let nonces = self.0.lock().unwrap_or_else(|e| e.into_inner());
        nonces
            .get(bot)
            .is_some_and(|expected| constant_time_eq(expected.as_bytes(), candidate.as_bytes()))
    }
}

fn is_bot_id(bot: &str) -> bool {
    !bot.is_empty() && bot.bytes().all(|b| b.is_ascii_alphanumeric())
}

fn has_hidden_component(path: &Path) -> bool {
    path.components()
        .any(|p| p.as_os_str().as_encoded_bytes().starts_with(b"."))
}

fn random_nonce() -> Result<String, String> {
    let mut bytes = [0u8; 16];
    let mut rng =
        fs::File::open("/dev/urandom").map_err(|e| format!("could not open /dev/urandom: {e}"))?;
    rng.read_exact(&mut bytes)
        .map_err(|e| format!("could not read /dev/urandom: {e}"))?;
    Ok(hex_lower(&bytes))
}

fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[usize::from(b >> 4)] as char);
        out.push(HEX[usize::from(b & 0x0f)] as char);
    }
    out
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn valid_host(host: &str) -> Option<String> {
    if host.is_empty() || host.len() > 253 || !host.is_ascii() {
        return None;
    }
    if host.parse::<IpAddr>().is_ok() {
        return None;
    }
    let mut labels = 0usize;
    let mut last_label = "";
    for label in host.split('.') {
        if label.is_empty() || label.len() > 63 {
            return None;
        }
        if label.starts_with('-') || label.ends_with('-') {
            return None;
        }
        if !label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return None;
        }
        labels += 1;
        last_label = label;
    }
    if labels < 2 || last_label.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(host.to_ascii_lowercase())
}

/// Builds the Content-Security-Policy for `bot`'s frame, scoped to `botfile://localhost/<bot>/`
/// so a frame cannot load resources from another bot's origin. With no valid hosts there is no
/// `connect-src` (offline). Each valid ASCII hostname adds exact `https://<host>` origins to
/// `connect-src` and `img-src`, lowercased and deduplicated. Invalid bot IDs fail closed to
/// `POLICY`.
pub fn policy_for_bot(bot: &str, hosts: &[String]) -> String {
    if !is_bot_id(bot) {
        return POLICY.to_owned();
    }
    let own = format!("botfile://localhost/{bot}/");
    let mut seen = HashSet::new();
    let mut origins = Vec::new();
    for host in hosts {
        let Some(clean) = valid_host(host) else {
            continue;
        };
        if seen.insert(clean.clone()) {
            origins.push(format!("https://{clean}"));
        }
    }
    if origins.is_empty() {
        return format!(
            "sandbox allow-scripts; default-src 'none'; \
             script-src 'unsafe-inline' 'unsafe-eval' {own}; \
             style-src 'unsafe-inline' {own}; \
             img-src {own} data: blob:; \
             font-src {own} data:; \
             media-src {own} blob:; \
             form-action 'none'; base-uri 'none'"
        );
    }
    let allow = origins.join(" ");
    format!(
        "sandbox allow-scripts; default-src 'none'; \
         script-src 'unsafe-inline' 'unsafe-eval' {own}; \
         style-src 'unsafe-inline' {own}; \
         connect-src {allow}; \
         img-src {own} data: blob: {allow}; \
         font-src {own} data:; \
         media-src {own} blob:; \
         form-action 'none'; base-uri 'none'"
    )
}

struct ParsedRequest {
    url: Url,
    bot: String,
    rel: PathBuf,
}

fn parse_request(raw: &str) -> Option<ParsedRequest> {
    let url = Url::parse(raw).ok()?;
    if url.scheme() != "botfile" || url.host_str() != Some("localhost") {
        return None;
    }
    // A `file:` address decodes the path; parsing already took out `.` and `..`.
    let path = Url::parse(&format!("file://{}", url.path()))
        .ok()?
        .to_file_path()
        .ok()?;
    let mut parts = path.strip_prefix("/").ok()?.components();
    let bot = parts.next()?.as_os_str().to_str()?;
    if !is_bot_id(bot) {
        return None;
    }
    Some(ParsedRequest {
        url,
        bot: bot.to_owned(),
        rel: parts.as_path().to_path_buf(),
    })
}

fn refuse(status: StatusCode) -> Response<Vec<u8>> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_SECURITY_POLICY, POLICY)
        .body(Vec::new())
        .expect("a plain answer")
}

#[derive(Debug, PartialEq, Eq)]
enum ReadOutcome {
    Ok(Vec<u8>),
    TooLarge,
    NotFound,
}

fn read_bounded_bytes(reader: impl Read, max_bytes: u64) -> ReadOutcome {
    let mut body = Vec::new();
    let limit = max_bytes.saturating_add(1);
    if reader.take(limit).read_to_end(&mut body).is_err() {
        return ReadOutcome::NotFound;
    }
    if (body.len() as u64) > max_bytes {
        return ReadOutcome::TooLarge;
    }
    ReadOutcome::Ok(body)
}

fn read_bounded(path: &Path, max_bytes: u64) -> ReadOutcome {
    let Ok(file) = fs::File::open(path) else {
        return ReadOutcome::NotFound;
    };
    let Ok(meta) = file.metadata() else {
        return ReadOutcome::NotFound;
    };
    if !meta.is_file() {
        return ReadOutcome::NotFound;
    }
    if meta.len() > max_bytes {
        return ReadOutcome::TooLarge;
    }
    read_bounded_bytes(file, max_bytes)
}

fn serve_located(home: &Path, req: &ParsedRequest, policy: &str) -> Response<Vec<u8>> {
    let Some(file) = locate_file(home, req) else {
        return refuse(StatusCode::NOT_FOUND);
    };
    match read_bounded(&file, MAX_BYTES) {
        ReadOutcome::Ok(body) => Response::builder()
            .header(header::CONTENT_TYPE, kind(&file))
            .header(header::CONTENT_SECURITY_POLICY, policy)
            .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
            .header("X-DNS-Prefetch-Control", "off")
            .body(body)
            .expect("a plain answer"),
        ReadOutcome::TooLarge => refuse(StatusCode::PAYLOAD_TOO_LARGE),
        ReadOutcome::NotFound => refuse(StatusCode::NOT_FOUND),
    }
}

/// The answer to a nonce-scoped request `botfile://localhost/<bot>/<path>?nonce=<hex>` from the
/// bots under `home`, with per-bot CSP and an optional validated HTTPS host allowlist.
pub fn serve_scoped(
    home: &Path,
    url: &str,
    nonces: &NonceStore,
    allow_hosts: &[String],
) -> Response<Vec<u8>> {
    let Some(req) = parse_request(url) else {
        return refuse(StatusCode::NOT_FOUND);
    };
    let mut nonce_params = req
        .url
        .query_pairs()
        .filter_map(|(k, v)| (k == "nonce").then_some(v));
    let nonce = match (nonce_params.next(), nonce_params.next()) {
        (Some(value), None) => value,
        _ => return refuse(StatusCode::FORBIDDEN),
    };
    if !nonces.verify(&req.bot, &nonce) {
        return refuse(StatusCode::FORBIDDEN);
    }
    let policy = policy_for_bot(&req.bot, allow_hosts);
    serve_located(home, &req, &policy)
}

/// The file `req` names, if it is inside the folder of its bot's project, or inside the bot's
/// own folder, once links are followed.
fn locate_file(home: &Path, req: &ParsedRequest) -> Option<PathBuf> {
    let first = req.rel.components().next()?.as_os_str();
    // Hidden files (the engine's own, such as its sessions) are not shown.
    if has_hidden_component(&req.rel) {
        return None;
    }
    // A bot in a project works in the project's folder, so that is looked in first. Its
    // attachments stay in its own folder and cannot be shadowed by a project file.
    let own = home.join("bots").join(&req.bot);
    let work = home.join(proto::paths::WORK).join(&req.bot);
    let dirs = if first == "attachments" {
        [own, work]
    } else {
        [work, own]
    };
    dirs.into_iter().find_map(|dir| {
        let dir = dir.canonicalize().ok()?;
        let file = dir.join(&req.rel).canonicalize().ok()?;
        let rel = file.strip_prefix(&dir).ok()?;
        if rel.as_os_str().is_empty() || has_hidden_component(rel) {
            return None;
        }
        Some(file)
    })
}

fn kind(file: &Path) -> &'static str {
    let ext = file.extension().and_then(|e| e.to_str()).unwrap_or("");
    match ext.to_ascii_lowercase().as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" => "application/json",
        "pdf" => "application/pdf",
        "txt" | "md" | "csv" | "log" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_bots_own_files_are_served_and_each_with_the_sandbox() {
        let home = TempDir::new("own-files");
        let bot = home.0.join("bots").join("b1");
        fs::create_dir_all(bot.join("out")).unwrap();
        fs::create_dir_all(bot.join(".agentcore")).unwrap();
        fs::write(bot.join(".agentcore").join("s.html"), "chat").unwrap();
        fs::create_dir_all(home.0.join("bots").join("b2")).unwrap();
        fs::write(bot.join("out").join("chart one.html"), "<p>hi</p>").unwrap();
        fs::write(home.0.join("bots").join("b2").join("secret.txt"), "no").unwrap();
        fs::write(home.0.join("app.db"), "no").unwrap();
        std::os::unix::fs::symlink(home.0.join("app.db"), bot.join("db.html")).unwrap();

        let store = NonceStore::default();
        let n1 = store.nonce_for("b1").unwrap();
        let n2 = store.nonce_for("b2").unwrap();

        let ok = serve_scoped(
            &home.0,
            &format!("botfile://localhost/b1/out/chart%20one.html?nonce={n1}"),
            &store,
            &[],
        );
        assert_eq!(ok.status(), StatusCode::OK);
        assert_eq!(ok.body(), b"<p>hi</p>");
        assert_eq!(
            ok.headers()[header::CONTENT_TYPE],
            "text/html; charset=utf-8"
        );
        let policy = ok.headers()[header::CONTENT_SECURITY_POLICY]
            .to_str()
            .unwrap();
        assert!(policy.starts_with("sandbox allow-scripts;"), "{policy}");
        assert!(!policy.contains("allow-same-origin") && !policy.contains("connect-src"));
        assert!(policy.contains("botfile://localhost/b1/"), "{policy}");
        assert!(
            !policy.contains("botfile: ") && !policy.contains("botfile:;"),
            "{policy}"
        );

        for refused in [
            format!("botfile://localhost/b1/..%2fb2%2fsecret.txt?nonce={n1}"),
            format!("botfile://localhost/b1/db.html?nonce={n1}"),
            format!("botfile://localhost/b1/.agentcore/s.html?nonce={n1}"),
            format!("botfile://localhost/../app.db?nonce={n1}"),
            format!("botfile://localhost/b1/out?nonce={n1}"),
            format!("botfile://elsewhere/b1/out/chart%20one.html?nonce={n1}"),
            format!("tauri://localhost/b1/out/chart%20one.html?nonce={n1}"),
        ] {
            let answer = serve_scoped(&home.0, &refused, &store, &[]);
            assert_eq!(answer.status(), StatusCode::NOT_FOUND, "{refused}");
            assert!(answer.body().is_empty(), "{refused}");
            assert_eq!(
                answer.headers()[header::CONTENT_SECURITY_POLICY],
                POLICY,
                "{refused}"
            );
        }

        // A bot in a project: the project's files are served for it, and for no other bot.
        let project = home.0.join("elsewhere");
        fs::create_dir_all(&project).unwrap();
        fs::write(project.join("page.html"), "<p>project</p>").unwrap();
        std::os::unix::fs::symlink(home.0.join("app.db"), project.join("db.html")).unwrap();
        fs::create_dir_all(project.join("attachments")).unwrap();
        fs::write(project.join("attachments/report.txt"), "project").unwrap();
        fs::create_dir_all(bot.join("attachments")).unwrap();
        fs::write(bot.join("attachments/report.txt"), "upload").unwrap();
        fs::create_dir_all(home.0.join("work")).unwrap();
        std::os::unix::fs::symlink(&project, home.0.join("work").join("b1")).unwrap();
        let page = serve_scoped(
            &home.0,
            &format!("botfile://localhost/b1/page.html?nonce={n1}"),
            &store,
            &[],
        );
        assert_eq!(page.body(), b"<p>project</p>");
        let own = serve_scoped(
            &home.0,
            &format!("botfile://localhost/b1/out/chart%20one.html?nonce={n1}"),
            &store,
            &[],
        );
        assert_eq!(own.body(), b"<p>hi</p>");
        let attached = serve_scoped(
            &home.0,
            &format!("botfile://localhost/b1/attachments/report.txt?nonce={n1}"),
            &store,
            &[],
        );
        assert_eq!(attached.body(), b"upload");
        for refused in [
            format!("botfile://localhost/b2/page.html?nonce={n2}"),
            format!("botfile://localhost/b1/db.html?nonce={n1}"),
        ] {
            assert_eq!(
                serve_scoped(&home.0, &refused, &store, &[]).status(),
                StatusCode::NOT_FOUND
            );
        }
    }

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("bate-files-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn nonce_store_generates_caches_and_verifies_per_bot() {
        let store = NonceStore::default();
        let n1 = store.nonce_for("b1").unwrap();
        assert_eq!(n1.len(), 32);
        assert!(
            n1.bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        );
        assert_eq!(store.nonce_for("b1").unwrap(), n1);

        let n2 = store.nonce_for("b2").unwrap();
        assert_eq!(n2.len(), 32);
        assert_ne!(n1, n2);

        assert!(store.verify("b1", &n1));
        assert!(store.verify("b2", &n2));
        assert!(!store.verify("b1", &n2));
        assert!(!store.verify("b2", &n1));
        assert!(!store.verify("b1", ""));
        let mut altered = n1.clone();
        let last = if altered.ends_with('0') { '1' } else { '0' };
        altered.pop();
        altered.push(last);
        assert!(!store.verify("b1", &altered));
        assert!(!store.verify("b1", &n1[..31]));
        assert!(!store.verify("b3", &n1));

        for bad_bot in ["", "../b1", "b1/x", "b1-x", "b1.x"] {
            assert!(store.nonce_for(bad_bot).is_err(), "{bad_bot}");
            assert!(!store.verify(bad_bot, &n1), "{bad_bot}");
        }
    }

    #[test]
    fn serve_scoped_enforces_per_bot_nonces_and_opt_in_csp() {
        let home = TempDir::new("scoped");
        let b1 = home.0.join("bots").join("b1");
        let b2 = home.0.join("bots").join("b2");
        fs::create_dir_all(b1.join("out")).unwrap();
        fs::create_dir_all(&b2).unwrap();
        fs::write(b1.join("out").join("chart.html"), "<p>b1</p>").unwrap();
        fs::write(b2.join("note.txt"), "b2-only").unwrap();

        let store = NonceStore::default();
        let n1 = store.nonce_for("b1").unwrap();
        let n2 = store.nonce_for("b2").unwrap();

        let ok = serve_scoped(
            &home.0,
            &format!("botfile://localhost/b1/out/chart.html?nonce={n1}"),
            &store,
            &[],
        );
        assert_eq!(ok.status(), StatusCode::OK);
        assert_eq!(ok.body(), b"<p>b1</p>");
        let ok_policy = ok.headers()[header::CONTENT_SECURITY_POLICY]
            .to_str()
            .unwrap();
        assert_eq!(ok_policy, policy_for_bot("b1", &[]));
        assert!(ok_policy.contains("botfile://localhost/b1/"), "{ok_policy}");
        assert!(
            !ok_policy.contains("botfile: ") && !ok_policy.contains("botfile:;"),
            "{ok_policy}"
        );
        assert!(
            !ok_policy.contains("botfile://localhost/b2/"),
            "{ok_policy}"
        );
        assert_eq!(ok.headers()[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
        assert_eq!(ok.headers()["X-DNS-Prefetch-Control"], "off");

        let hosts = ["API.Example.COM".to_owned(), "cdn.example.net".to_owned()];
        let with_hosts = serve_scoped(
            &home.0,
            &format!("botfile://localhost/b1/out/chart.html?nonce={n1}"),
            &store,
            &hosts,
        );
        assert_eq!(with_hosts.status(), StatusCode::OK);
        let hosts_policy = with_hosts.headers()[header::CONTENT_SECURITY_POLICY]
            .to_str()
            .unwrap();
        assert_eq!(hosts_policy, policy_for_bot("b1", &hosts));
        assert!(
            hosts_policy.contains("botfile://localhost/b1/"),
            "{hosts_policy}"
        );
        assert!(
            !hosts_policy.contains("botfile: ") && !hosts_policy.contains("botfile:;"),
            "{hosts_policy}"
        );

        let mut wrong = n1.clone();
        let flipped = if wrong.ends_with('0') { '1' } else { '0' };
        wrong.pop();
        wrong.push(flipped);
        for forbidden in [
            "botfile://localhost/b1/out/chart.html".to_owned(),
            "botfile://localhost/b2/note.txt".to_owned(),
            format!("botfile://localhost/b1/out/chart.html?nonce={wrong}"),
            format!("botfile://localhost/b2/note.txt?nonce={n1}"),
            format!("botfile://localhost/b1/out/chart.html?nonce={n2}"),
            format!("botfile://localhost/b1/out/chart.html?nonce={n1}&nonce={n1}"),
        ] {
            let res = serve_scoped(&home.0, &forbidden, &store, &hosts);
            assert_eq!(res.status(), StatusCode::FORBIDDEN, "{forbidden}");
            assert!(res.body().is_empty(), "{forbidden}");
            assert_eq!(
                res.headers()[header::CONTENT_SECURITY_POLICY],
                POLICY,
                "{forbidden}"
            );
        }

        // Missing or wrong nonce is refused before touching the filesystem.
        let missing_home = home.0.join("does-not-exist");
        let early = serve_scoped(
            &missing_home,
            &format!("botfile://localhost/b1/out/chart.html?nonce={wrong}"),
            &store,
            &[],
        );
        assert_eq!(early.status(), StatusCode::FORBIDDEN);
        assert!(early.body().is_empty());
        assert_eq!(early.headers()[header::CONTENT_SECURITY_POLICY], POLICY);

        // Bad scheme, host, or bot id is rejected as not found with strict policy.
        for bad_url in [
            format!("botfile://elsewhere/b1/out/chart.html?nonce={n1}"),
            format!("tauri://localhost/b1/out/chart.html?nonce={n1}"),
            format!("botfile://localhost/../app.db?nonce={n1}"),
        ] {
            let res = serve_scoped(&home.0, &bad_url, &store, &hosts);
            assert_eq!(res.status(), StatusCode::NOT_FOUND, "{bad_url}");
            assert!(res.body().is_empty(), "{bad_url}");
            assert_eq!(res.headers()[header::CONTENT_SECURITY_POLICY], POLICY);
        }
    }

    #[test]
    fn policy_for_bot_validates_normalizes_and_rejects_injections() {
        for bad_bot in ["", "../b1", "b1; script-src *", "b1/x", "b1-x"] {
            assert_eq!(
                policy_for_bot(bad_bot, &["api.example.com".to_owned()]),
                POLICY,
                "{bad_bot}"
            );
        }

        let base = policy_for_bot("b1", &[]);
        assert!(base.starts_with("sandbox allow-scripts; default-src 'none';"));
        assert!(!base.contains("allow-same-origin"));
        assert!(!base.contains("connect-src"));
        assert!(base.contains("script-src 'unsafe-inline' 'unsafe-eval' botfile://localhost/b1/;"));
        assert!(base.contains("style-src 'unsafe-inline' botfile://localhost/b1/;"));
        assert!(base.contains("img-src botfile://localhost/b1/ data: blob:;"));
        assert!(base.contains("font-src botfile://localhost/b1/ data:;"));
        assert!(base.contains("media-src botfile://localhost/b1/ blob:;"));
        assert!(
            !base.contains("botfile: ") && !base.contains("botfile:;"),
            "{base}"
        );
        assert!(base.ends_with("form-action 'none'; base-uri 'none'"));

        let long_label = format!("{}.example.com", "a".repeat(64));
        let chunk = "a".repeat(60);
        let long_host = format!("{chunk}.{chunk}.{chunk}.{chunk}.{chunk}.com");
        let invalid = [
            "".to_owned(),
            "localhost".to_owned(),
            "evil.com; script-src *".to_owned(),
            "*.example.com".to_owned(),
            "http://x.com".to_owned(),
            "https://x.com".to_owned(),
            "example.com:443".to_owned(),
            "example.com/path".to_owned(),
            "127.0.0.1".to_owned(),
            "::1".to_owned(),
            "[::1]".to_owned(),
            "1.2.3.999".to_owned(),
            "-bad.example.com".to_owned(),
            "bad-.example.com".to_owned(),
            ".example.com".to_owned(),
            "example.com.".to_owned(),
            "a..b.com".to_owned(),
            " example.com".to_owned(),
            "example.com ".to_owned(),
            "example.com\r\nX-Injected: 1".to_owned(),
            "example.com\0".to_owned(),
            "evil.com'\"".to_owned(),
            long_label,
            long_host,
        ];
        assert_eq!(policy_for_bot("b1", &invalid), base);
        assert!(!policy_for_bot("b1", &invalid).contains("connect-src"));

        let mixed = [
            "API.Example.COM".to_owned(),
            "evil.com; script-src *".to_owned(),
            "api.example.com".to_owned(),
            "sub-1.data.example.org".to_owned(),
            "127.0.0.1".to_owned(),
        ];
        let policy = policy_for_bot("b1", &mixed);
        assert!(policy.starts_with("sandbox allow-scripts; default-src 'none';"));
        assert!(!policy.contains("allow-same-origin"));
        assert!(
            policy.contains("connect-src https://api.example.com https://sub-1.data.example.org;")
        );
        assert!(policy.contains(
            "img-src botfile://localhost/b1/ data: blob: https://api.example.com https://sub-1.data.example.org;"
        ));
        assert!(
            !policy.contains("botfile: ") && !policy.contains("botfile:;"),
            "{policy}"
        );
        assert!(!policy.contains("evil.com"));
        assert!(!policy.contains("127.0.0.1"));
        assert!(policy.ends_with("form-action 'none'; base-uri 'none'"));
    }

    #[test]
    fn oversized_file_is_rejected_from_single_open_handle() {
        let dir = TempDir::new("bounded");
        let small = dir.0.join("exact.txt");
        let over = dir.0.join("over.txt");
        fs::write(&small, b"12345678").unwrap();
        fs::write(&over, b"123456789").unwrap();

        assert_eq!(
            read_bounded(&small, 8),
            ReadOutcome::Ok(b"12345678".to_vec())
        );
        assert_eq!(read_bounded(&over, 8), ReadOutcome::TooLarge);
        assert_eq!(read_bounded(&dir.0, 8), ReadOutcome::NotFound);

        // Even if a file grows after metadata(), take(max_bytes + 1) bounds the read.
        assert_eq!(
            read_bounded_bytes(std::io::repeat(b'x'), 16),
            ReadOutcome::TooLarge
        );
        assert_eq!(
            read_bounded_bytes(&b"exact"[..], 5),
            ReadOutcome::Ok(b"exact".to_vec())
        );

        // End-to-end: a file exceeding MAX_BYTES is refused with 413 Payload Too Large.
        let bot = dir.0.join("bots").join("b1");
        fs::create_dir_all(&bot).unwrap();
        let huge = bot.join("huge.bin");
        let file = fs::File::create(&huge).unwrap();
        file.set_len(MAX_BYTES + 1).unwrap();

        let store = NonceStore::default();
        let n1 = store.nonce_for("b1").unwrap();
        let res = serve_scoped(
            &dir.0,
            &format!("botfile://localhost/b1/huge.bin?nonce={n1}"),
            &store,
            &[],
        );
        assert_eq!(res.status(), StatusCode::PAYLOAD_TOO_LARGE);
        assert!(res.body().is_empty());
        assert_eq!(res.headers()[header::CONTENT_SECURITY_POLICY], POLICY);
    }

    #[test]
    fn symlinks_to_hidden_files_are_refused_and_csp_is_scoped_per_bot() {
        let home = std::env::temp_dir().join(format!("bate-files-symlink-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        let bot = home.join("bots").join("b1");
        fs::create_dir_all(bot.join(".agentcore")).unwrap();
        fs::write(bot.join(".agentcore").join("secret.html"), "secret").unwrap();
        std::os::unix::fs::symlink(
            bot.join(".agentcore").join("secret.html"),
            bot.join("leak.html"),
        )
        .unwrap();

        let project = home.join("project");
        fs::create_dir_all(project.join(".git")).unwrap();
        fs::write(project.join(".env"), "API_KEY=secret").unwrap();
        fs::write(project.join(".git").join("config"), "[core]").unwrap();
        std::os::unix::fs::symlink(project.join(".env"), project.join("env.txt")).unwrap();
        std::os::unix::fs::symlink(project.join(".git").join("config"), project.join("git.txt"))
            .unwrap();
        fs::create_dir_all(home.join("work")).unwrap();
        std::os::unix::fs::symlink(&project, home.join("work").join("b1")).unwrap();

        let store = NonceStore::default();
        let n1 = store.nonce_for("b1").unwrap();
        let n2 = store.nonce_for("b2").unwrap();
        for refused in [
            format!("botfile://localhost/b1/leak.html?nonce={n1}"),
            format!("botfile://localhost/b1/env.txt?nonce={n1}"),
            format!("botfile://localhost/b1/git.txt?nonce={n1}"),
        ] {
            let answer = serve_scoped(&home, &refused, &store, &[]);
            assert_eq!(answer.status(), StatusCode::NOT_FOUND, "{refused}");
            assert!(answer.body().is_empty(), "{refused}");
        }

        // Per-bot CSP scoping: b2 gets botfile://localhost/b2/ and never scheme-wide `botfile:`.
        let bot2 = home.join("bots").join("b2");
        fs::create_dir_all(&bot2).unwrap();
        fs::write(bot2.join("index.html"), "<p>two</p>").unwrap();
        let resp = serve_scoped(
            &home,
            &format!("botfile://localhost/b2/index.html?nonce={n2}"),
            &store,
            &[],
        );
        assert_eq!(resp.status(), StatusCode::OK);
        let csp = resp.headers()[header::CONTENT_SECURITY_POLICY]
            .to_str()
            .unwrap();
        assert!(csp.contains("botfile://localhost/b2/"), "{csp}");
        assert!(!csp.contains("botfile://localhost/b1/"), "{csp}");
        assert!(
            !csp.contains("botfile: ") && !csp.contains("botfile:;"),
            "{csp}"
        );

        fs::remove_dir_all(&home).unwrap();
    }
}
