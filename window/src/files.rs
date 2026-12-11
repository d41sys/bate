//! `botfile://localhost/<bot>/<path>`: a file from a bot's folder, or from the folder of its
//! project, for a sandboxed frame. The
//! page shows what a bot made (HTML, diagrams, pictures) without letting it reach the service:
//! each answer carries a policy that makes it an origin of its own, with no network.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use tauri::Url;
use tauri::http::{Response, StatusCode, header};

/// Fallback CSP for refused responses. Served files carry a per-bot policy from [`policy`]
/// scoped to `botfile://localhost/<bot>/` (W3C CSP Level 3 §2.3.1), with `sandbox` without
/// `allow-same-origin` and no `connect-src` or remote source so nothing leaves the Mac.
pub const POLICY: &str = "sandbox; default-src 'none'; form-action 'none'; base-uri 'none'";

// shortcut: a file is read whole; stream it if bots make files larger than this to show.
const MAX_BYTES: u64 = 50 << 20;

fn is_valid_bot(bot: &str) -> bool {
    !bot.is_empty() && bot.bytes().all(|b| b.is_ascii_alphanumeric())
}

fn has_hidden_component(path: &Path) -> bool {
    path.components()
        .any(|p| p.as_os_str().as_encoded_bytes().starts_with(b"."))
}

/// Per-bot CSP header scoping all `botfile://` directives to `botfile://localhost/<bot>/`.
fn policy(bot: &str) -> String {
    if !is_valid_bot(bot) {
        return POLICY.to_owned();
    }
    let origin = format!("botfile://localhost/{bot}/");
    format!(
        "sandbox allow-scripts; default-src 'none'; \
         script-src 'unsafe-inline' 'unsafe-eval' {origin}; \
         style-src 'unsafe-inline' {origin}; \
         img-src {origin} data: blob:; \
         font-src {origin} data:; \
         media-src {origin} blob:; \
         form-action 'none'; base-uri 'none'"
    )
}

/// The answer to a request for `url`, from the bots under `home`.
pub fn serve(home: &Path, url: &str) -> Response<Vec<u8>> {
    serve_with_limit(home, url, MAX_BYTES)
}

fn serve_with_limit(home: &Path, url: &str, max_bytes: u64) -> Response<Vec<u8>> {
    let refuse = |status: StatusCode| {
        Response::builder()
            .status(status)
            .header(header::CONTENT_SECURITY_POLICY, POLICY)
            .body(Vec::new())
            .expect("a plain answer")
    };
    let Some((bot, file)) = locate(home, url) else {
        return refuse(StatusCode::NOT_FOUND);
    };
    let Ok(opened) = fs::File::open(&file) else {
        return refuse(StatusCode::NOT_FOUND);
    };
    match read_bounded(opened, max_bytes) {
        Ok(body) => Response::builder()
            .header(header::CONTENT_TYPE, kind(&file))
            .header(header::CONTENT_SECURITY_POLICY, policy(&bot))
            .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
            .header("X-DNS-Prefetch-Control", "off")
            .body(body)
            .expect("a plain answer"),
        Err(status) => refuse(status),
    }
}

fn read_bounded(file: fs::File, max_bytes: u64) -> Result<Vec<u8>, StatusCode> {
    let meta = file.metadata().map_err(|_| StatusCode::NOT_FOUND)?;
    if !meta.is_file() {
        return Err(StatusCode::NOT_FOUND);
    }
    if meta.len() > max_bytes {
        return Err(StatusCode::PAYLOAD_TOO_LARGE);
    }
    let mut body = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut body)
        .map_err(|_| StatusCode::NOT_FOUND)?;
    if body.len() as u64 > max_bytes {
        return Err(StatusCode::PAYLOAD_TOO_LARGE);
    }
    Ok(body)
}

/// The bot name and file `url` names, if it is inside the folder of its bot's project, or
/// inside the bot's own folder, once links are followed.
fn locate(home: &Path, url: &str) -> Option<(String, PathBuf)> {
    let url = Url::parse(url).ok()?;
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
    if !is_valid_bot(bot) {
        return None;
    }
    // Hidden files (the engine's own, such as its sessions) are not shown.
    if has_hidden_component(parts.as_path()) {
        return None;
    }
    // A bot in a project works in the project's folder, so that is looked in first. Its
    // attachments stay in its own folder and cannot be shadowed by a project file.
    let own = home.join("bots").join(bot);
    let work = home.join(proto::paths::WORK).join(bot);
    let dirs = if parts.clone().next()?.as_os_str() == "attachments" {
        [own, work]
    } else {
        [work, own]
    };
    dirs.into_iter().find_map(|dir| {
        let dir = dir.canonicalize().ok()?;
        let file = dir.join(parts.as_path()).canonicalize().ok()?;
        let rel = file.strip_prefix(&dir).ok()?;
        if rel.as_os_str().is_empty() || has_hidden_component(rel) {
            return None;
        }
        Some((bot.to_owned(), file))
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
        let home = std::env::temp_dir().join(format!("bate-files-{}", std::process::id()));
        let bot = home.join("bots").join("b1");
        fs::create_dir_all(bot.join("out")).unwrap();
        fs::create_dir_all(bot.join(".agentcore")).unwrap();
        fs::write(bot.join(".agentcore").join("s.html"), "chat").unwrap();
        fs::create_dir_all(home.join("bots").join("b2")).unwrap();
        fs::write(bot.join("out").join("chart one.html"), "<p>hi</p>").unwrap();
        fs::write(home.join("bots").join("b2").join("secret.txt"), "no").unwrap();
        fs::write(home.join("app.db"), "no").unwrap();
        std::os::unix::fs::symlink(home.join("app.db"), bot.join("db.html")).unwrap();

        let ok = serve(&home, "botfile://localhost/b1/out/chart%20one.html");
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
        assert!(!policy.contains("botfile: ") && !policy.contains("botfile:;"));

        for refused in [
            "botfile://localhost/b1/..%2fb2%2fsecret.txt",
            "botfile://localhost/b1/db.html",
            "botfile://localhost/b1/.agentcore/s.html",
            "botfile://localhost/../app.db",
            "botfile://localhost/b1/out",
            "botfile://elsewhere/b1/out/chart%20one.html",
            "tauri://localhost/b1/out/chart%20one.html",
        ] {
            let answer = serve(&home, refused);
            assert_eq!(answer.status(), StatusCode::NOT_FOUND, "{refused}");
            assert!(answer.body().is_empty(), "{refused}");
        }

        // A bot in a project: the project's files are served for it, and for no other bot.
        let project = home.join("elsewhere");
        fs::create_dir_all(&project).unwrap();
        fs::write(project.join("page.html"), "<p>project</p>").unwrap();
        std::os::unix::fs::symlink(home.join("app.db"), project.join("db.html")).unwrap();
        fs::create_dir_all(project.join("attachments")).unwrap();
        fs::write(project.join("attachments/report.txt"), "project").unwrap();
        fs::create_dir_all(bot.join("attachments")).unwrap();
        fs::write(bot.join("attachments/report.txt"), "upload").unwrap();
        fs::create_dir_all(home.join("work")).unwrap();
        std::os::unix::fs::symlink(&project, home.join("work").join("b1")).unwrap();
        let page = serve(&home, "botfile://localhost/b1/page.html");
        assert_eq!(page.body(), b"<p>project</p>");
        let own = serve(&home, "botfile://localhost/b1/out/chart%20one.html");
        assert_eq!(own.body(), b"<p>hi</p>");
        let attached = serve(&home, "botfile://localhost/b1/attachments/report.txt");
        assert_eq!(attached.body(), b"upload");
        for refused in [
            "botfile://localhost/b2/page.html",
            "botfile://localhost/b1/db.html",
        ] {
            assert_eq!(serve(&home, refused).status(), StatusCode::NOT_FOUND);
        }
        fs::remove_dir_all(&home).unwrap();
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

        for refused in [
            "botfile://localhost/b1/leak.html",
            "botfile://localhost/b1/env.txt",
            "botfile://localhost/b1/git.txt",
        ] {
            let answer = serve(&home, refused);
            assert_eq!(answer.status(), StatusCode::NOT_FOUND, "{refused}");
            assert!(answer.body().is_empty(), "{refused}");
        }

        // Per-bot CSP scoping: b2 gets botfile://localhost/b2/ and never scheme-wide `botfile:`.
        let bot2 = home.join("bots").join("b2");
        fs::create_dir_all(&bot2).unwrap();
        fs::write(bot2.join("index.html"), "<p>two</p>").unwrap();
        let resp = serve(&home, "botfile://localhost/b2/index.html");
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

    #[test]
    fn oversized_file_returns_payload_too_large() {
        let home = std::env::temp_dir().join(format!("bate-files-limit-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        let bot = home.join("bots").join("b1");
        fs::create_dir_all(&bot).unwrap();
        fs::write(bot.join("small.txt"), "0123456789abcdef").unwrap();
        fs::write(bot.join("over.txt"), "0123456789abcdef!").unwrap();

        // Exact limit passes; one byte over returns 413.
        assert_eq!(
            serve_with_limit(&home, "botfile://localhost/b1/small.txt", 16).status(),
            StatusCode::OK
        );
        let too_big = serve_with_limit(&home, "botfile://localhost/b1/over.txt", 16);
        assert_eq!(too_big.status(), StatusCode::PAYLOAD_TOO_LARGE);
        assert!(too_big.body().is_empty());

        // Sparse file exceeding MAX_BYTES returns 413 via `serve()`.
        let huge = fs::File::create(bot.join("huge.bin")).unwrap();
        huge.set_len(MAX_BYTES + 1).unwrap();
        drop(huge);
        let resp = serve(&home, "botfile://localhost/b1/huge.bin");
        assert_eq!(resp.status(), StatusCode::PAYLOAD_TOO_LARGE);
        assert!(resp.body().is_empty());

        fs::remove_dir_all(&home).unwrap();
    }
}
