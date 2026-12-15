//! Read-only CLI diagnostics (`appd status` and `appd doctor`).
//!
//! Never spawns the service, modifies state, reads the Keychain, or prints any secret value.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::io::{self, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use proto::{MAX_EVENT_FRAME, MAX_WINDOW_FRAME, WINDOW_PROTOCOL, read_frame, write_frame};
use rusqlite::{Connection, OpenFlags};
use serde::Serialize;
use serde_json::{Value, json};

use crate::{desktop, paths, skills, sys};

/// Read and write timeout for probing the live service socket.
const PROBE_TIMEOUT: Duration = Duration::from_secs(2);
/// Upper bound on interleaved frames skipped while waiting for one response.
const MAX_PROBE_FRAMES: usize = 64;
/// Minimum input tokens required before evaluating prompt-cache hit rates.
const CACHE_MIN_INPUT: u64 = 20_000;
/// Percentage-point drop from prior baseline days to recent day(s) that warns.
const CACHE_DROP_PP: u64 = 25;
/// Overall cache-hit percentage below which a bot warns.
const CACHE_LOW_PCT: u64 = 20;

/// Information gathered from a live `appd` instance over its Unix socket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveStatus {
    pub pid: Option<u64>,
    pub version: Option<String>,
    pub bots: usize,
    pub running_bots: usize,
}

/// Output of `appd status [--json]`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusReport {
    pub running: bool,
    pub home: String,
    pub socket: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pid: Option<u64>,
    pub version: Option<String>,
    pub bots: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub running_bots: Option<usize>,
    pub detail: String,
}

/// Severity of one diagnostic check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CheckStatus {
    Ok,
    Warn,
    Fail,
}

/// Result of one `appd doctor` check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Check {
    pub name: &'static str,
    pub status: CheckStatus,
    pub detail: String,
}

/// Output of `appd doctor [--json]`.
#[derive(Debug, Clone, Serialize)]
pub struct DoctorReport {
    pub healthy: bool,
    pub checks: Vec<Check>,
}

/// Connects to `socket` with a bounded timeout, completes the `hello` handshake,
/// queries `list_bots` (and best-effort `get_update` for the running version),
/// and closes cleanly without spawning anything.
pub fn probe_socket(socket: &Path) -> Result<LiveStatus, String> {
    let mut writer = UnixStream::connect(socket).map_err(|e| e.to_string())?;
    writer
        .set_read_timeout(Some(PROBE_TIMEOUT))
        .map_err(|e| e.to_string())?;
    writer
        .set_write_timeout(Some(PROBE_TIMEOUT))
        .map_err(|e| e.to_string())?;
    let reader_stream = writer.try_clone().map_err(|e| e.to_string())?;
    let mut reader = BufReader::new(reader_stream);
    let mut buf = Vec::new();

    let greeting: Value = read_frame(&mut reader, MAX_EVENT_FRAME, &mut buf)
        .map_err(|e| format!("failed to read greeting: {e}"))?
        .ok_or_else(|| "socket closed before greeting".to_owned())?;
    if greeting.get("type").and_then(Value::as_str) != Some("hello") {
        return Err("unexpected greeting frame".to_owned());
    }
    let pid = greeting.get("pid").and_then(Value::as_u64);

    let _ = rpc(
        &mut writer,
        &mut reader,
        &mut buf,
        "1",
        &json!({"id": "1", "type": "hello", "protocol": WINDOW_PROTOCOL}),
    )?;

    let bots_data = rpc(
        &mut writer,
        &mut reader,
        &mut buf,
        "2",
        &json!({"id": "2", "type": "list_bots"}),
    )?;
    let bot_list = bots_data
        .get("bots")
        .and_then(Value::as_array)
        .ok_or_else(|| "missing bots list in response".to_owned())?;
    let bots = bot_list.len();
    let running_bots = bot_list
        .iter()
        .filter(|b| b.get("running").and_then(Value::as_bool) == Some(true))
        .count();

    let version = rpc(
        &mut writer,
        &mut reader,
        &mut buf,
        "3",
        &json!({"id": "3", "type": "get_update"}),
    )
    .ok()
    .and_then(|data| {
        data.get("current")
            .and_then(Value::as_str)
            .map(str::to_owned)
    });

    Ok(LiveStatus {
        pid,
        version,
        bots,
        running_bots,
    })
}

fn rpc(
    writer: &mut UnixStream,
    reader: &mut BufReader<UnixStream>,
    buf: &mut Vec<u8>,
    id: &str,
    request: &Value,
) -> Result<Value, String> {
    write_frame(writer, request, MAX_WINDOW_FRAME).map_err(|e| format!("write failed: {e}"))?;
    for _ in 0..MAX_PROBE_FRAMES {
        let Some(frame) = read_frame::<Value>(reader, MAX_EVENT_FRAME, buf)
            .map_err(|e| format!("read failed: {e}"))?
        else {
            return Err("socket closed before response".to_owned());
        };
        if frame.get("type").and_then(Value::as_str) == Some("response")
            && frame.get("id").and_then(Value::as_str) == Some(id)
        {
            if frame.get("success").and_then(Value::as_bool) == Some(true) {
                return Ok(frame.get("data").cloned().unwrap_or(Value::Null));
            }
            let err = frame
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("request failed");
            return Err(err.to_owned());
        }
    }
    Err("too many frames before response".to_owned())
}

/// Runs `appd status [--json]` and prints the result to stdout.
pub fn status(json_output: bool) -> io::Result<()> {
    let report = collect_status(&paths::home(), &paths::socket());
    write_status(&mut io::stdout().lock(), &report, json_output)
}

/// Runs `appd doctor [--json]`, prints the report to stdout, and returns
/// `Ok(true)` when zero checks failed or `Ok(false)` if any check failed.
pub fn doctor(json_output: bool) -> io::Result<bool> {
    let explicit_engine = std::env::var_os("APPD_ENGINE").is_some_and(|v| !v.is_empty());
    let path_env = std::env::var_os("PATH");
    let report = collect_doctor(
        &paths::home(),
        &paths::run_dir(),
        &paths::logs(),
        &paths::socket(),
        &paths::db(),
        &proto::engine_program(),
        !explicit_engine,
        path_env.as_deref(),
        &desktop::exe(),
    );
    write_doctor(&mut io::stdout().lock(), &report, json_output)?;
    Ok(report.healthy)
}

fn collect_status(home: &Path, socket: &Path) -> StatusReport {
    match probe_socket(socket) {
        Ok(live) => {
            let detail = format_live_detail(&live);
            StatusReport {
                running: true,
                home: home.display().to_string(),
                socket: socket.display().to_string(),
                pid: live.pid,
                version: live.version,
                bots: Some(live.bots),
                running_bots: Some(live.running_bots),
                detail,
            }
        }
        Err(why) => {
            let detail = if !home.exists() {
                "data directory does not exist yet".to_owned()
            } else if !socket.exists() {
                "socket not found".to_owned()
            } else {
                format!("socket unreachable: {why}")
            };
            StatusReport {
                running: false,
                home: home.display().to_string(),
                socket: socket.display().to_string(),
                pid: None,
                version: None,
                bots: None,
                running_bots: None,
                detail,
            }
        }
    }
}

fn format_live_detail(live: &LiveStatus) -> String {
    let mut parts = Vec::new();
    if let Some(version) = &live.version {
        parts.push(format!("version {version}"));
    }
    if let Some(pid) = live.pid {
        parts.push(format!("pid {pid}"));
    }
    let word = if live.bots == 1 { "bot" } else { "bots" };
    if live.running_bots > 0 {
        parts.push(format!(
            "{} {word}, {} active",
            live.bots, live.running_bots
        ));
    } else {
        parts.push(format!("{} {word}", live.bots));
    }
    parts.join(", ")
}

fn write_status(out: &mut impl Write, report: &StatusReport, json_output: bool) -> io::Result<()> {
    if json_output {
        let pretty = serde_json::to_string_pretty(report).map_err(io::Error::other)?;
        writeln!(out, "{pretty}")?;
    } else {
        let state = if report.running { "running" } else { "stopped" };
        writeln!(out, "status: {state} ({})", report.detail)?;
        writeln!(out, "home:   {}", report.home)?;
        writeln!(out, "socket: {}", report.socket)?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn collect_doctor(
    home: &Path,
    run: &Path,
    logs: &Path,
    socket: &Path,
    db: &Path,
    engine: &Path,
    allow_engine_path_fallback: bool,
    path_env: Option<&OsStr>,
    helper_exe: &Path,
) -> DoctorReport {
    let checks = vec![
        check_home_dir(home, run, logs),
        check_socket(socket),
        check_database(db),
        check_delivery_outbox(db),
        check_engine(engine, allow_engine_path_fallback, path_env),
        check_helper(helper_exe),
        check_logs(logs),
        check_prompt_cache(db),
        check_skills(home, db, path_env),
    ];
    let healthy = !checks.iter().any(|c| c.status == CheckStatus::Fail);
    DoctorReport { healthy, checks }
}

fn write_doctor(out: &mut impl Write, report: &DoctorReport, json_output: bool) -> io::Result<()> {
    if json_output {
        let pretty = serde_json::to_string_pretty(report).map_err(io::Error::other)?;
        writeln!(out, "{pretty}")?;
    } else {
        for check in &report.checks {
            let tag = match check.status {
                CheckStatus::Ok => "[OK]",
                CheckStatus::Warn => "[WARN]",
                CheckStatus::Fail => "[FAIL]",
            };
            writeln!(out, "{tag:<6} {}: {}", check.name, check.detail)?;
        }
    }
    Ok(())
}

fn check_private_dir(path: &Path) -> Result<u32, (CheckStatus, String)> {
    let meta = match fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Err((
                CheckStatus::Warn,
                format!("{} does not exist yet", path.display()),
            ));
        }
        Err(e) => return Err((CheckStatus::Fail, format!("{}: {e}", path.display()))),
    };
    if !meta.is_dir() {
        return Err((
            CheckStatus::Fail,
            format!("{} is not a directory", path.display()),
        ));
    }
    let mode = meta.permissions().mode() & 0o777;
    if mode & 0o077 != 0 {
        return Err((
            CheckStatus::Fail,
            format!("{} has mode {mode:04o} (expected 0700)", path.display()),
        ));
    }
    Ok(mode)
}

fn check_home_dir(home: &Path, run: &Path, logs: &Path) -> Check {
    let mode = match check_private_dir(home) {
        Ok(mode) => mode,
        Err((status, detail)) => {
            return Check {
                name: "home_dir",
                status,
                detail,
            };
        }
    };
    for sub in [run, logs] {
        if let Err((CheckStatus::Fail, detail)) = check_private_dir(sub) {
            return Check {
                name: "home_dir",
                status: CheckStatus::Fail,
                detail,
            };
        }
    }
    Check {
        name: "home_dir",
        status: CheckStatus::Ok,
        detail: format!("{} (mode {mode:04o})", home.display()),
    }
}

fn check_socket(socket: &Path) -> Check {
    let meta = match fs::metadata(socket) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Check {
                name: "socket",
                status: CheckStatus::Warn,
                detail: format!("{} not found (service stopped)", socket.display()),
            };
        }
        Err(e) => {
            return Check {
                name: "socket",
                status: CheckStatus::Fail,
                detail: format!("{}: {e}", socket.display()),
            };
        }
    };
    let mode = meta.permissions().mode() & 0o777;
    if mode & 0o077 != 0 {
        return Check {
            name: "socket",
            status: CheckStatus::Fail,
            detail: format!("{} has mode {mode:04o} (expected 0600)", socket.display()),
        };
    }
    match probe_socket(socket) {
        Ok(live) => Check {
            name: "socket",
            status: CheckStatus::Ok,
            detail: format!(
                "{} responsive (mode {mode:04o}, {})",
                socket.display(),
                format_live_detail(&live)
            ),
        },
        Err(why) => Check {
            name: "socket",
            status: CheckStatus::Warn,
            detail: format!(
                "{} present (mode {mode:04o}) but unreachable ({why})",
                socket.display()
            ),
        },
    }
}

fn check_database(db: &Path) -> Check {
    let meta = match fs::metadata(db) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Check {
                name: "database",
                status: CheckStatus::Warn,
                detail: format!("{} not created yet", db.display()),
            };
        }
        Err(e) => {
            return Check {
                name: "database",
                status: CheckStatus::Fail,
                detail: format!("{}: {e}", db.display()),
            };
        }
    };
    if !meta.is_file() {
        return Check {
            name: "database",
            status: CheckStatus::Fail,
            detail: format!("{} is not a regular file", db.display()),
        };
    }
    let mode = meta.permissions().mode() & 0o777;
    if mode & 0o077 != 0 {
        return Check {
            name: "database",
            status: CheckStatus::Fail,
            detail: format!("{} has mode {mode:04o} (expected 0600)", db.display()),
        };
    }
    match quick_check_db(db) {
        Ok(()) => Check {
            name: "database",
            status: CheckStatus::Ok,
            detail: format!(
                "{} ok (mode {mode:04o}, {} bytes)",
                db.display(),
                meta.len()
            ),
        },
        Err(why) => Check {
            name: "database",
            status: CheckStatus::Fail,
            detail: format!("{} failed quick_check: {why}", db.display()),
        },
    }
}

fn quick_check_db(db: &Path) -> Result<(), String> {
    let conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| e.to_string())?;
    conn.busy_timeout(PROBE_TIMEOUT)
        .map_err(|e| e.to_string())?;
    let mut stmt = conn
        .prepare("PRAGMA quick_check")
        .map_err(|e| e.to_string())?;
    let rows: Vec<String> = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(|e| e.to_string())?
        .collect::<rusqlite::Result<Vec<String>>>()
        .map_err(|e| e.to_string())?;
    if rows.len() == 1 && rows[0] == "ok" {
        Ok(())
    } else if rows.is_empty() {
        Err("empty result".to_owned())
    } else {
        Err(rows.into_iter().take(5).collect::<Vec<_>>().join("; "))
    }
}

/// Counts dead-lettered routine channel deliveries read-only. Never reads or prints
/// message bodies, `last_error`, or any secret material; tolerates a missing DB or table.
fn check_delivery_outbox(db: &Path) -> Check {
    if !db.exists() {
        return Check {
            name: "delivery_outbox",
            status: CheckStatus::Ok,
            detail: "no dead-lettered deliveries".to_owned(),
        };
    }
    let count = read_dead_letter_outbox_count(db).unwrap_or(0);
    if count == 0 {
        Check {
            name: "delivery_outbox",
            status: CheckStatus::Ok,
            detail: "no dead-lettered deliveries".to_owned(),
        }
    } else {
        let noun = if count == 1 { "delivery" } else { "deliveries" };
        Check {
            name: "delivery_outbox",
            status: CheckStatus::Warn,
            detail: format!("{count} dead-lettered routine {noun}"),
        }
    }
}

fn read_dead_letter_outbox_count(db: &Path) -> Option<u64> {
    let conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
    let _ = conn.busy_timeout(PROBE_TIMEOUT);
    let count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM delivery_outbox WHERE dead_lettered = 1",
            [],
            |r| r.get(0),
        )
        .ok()?;
    u64::try_from(count).ok()
}

fn is_executable_file(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

fn resolve_executable(
    program: &Path,
    allow_path_fallback: bool,
    path_env: Option<&OsStr>,
) -> Option<PathBuf> {
    let has_dir = program.components().count() > 1;
    if has_dir && is_executable_file(program) {
        return Some(program.to_path_buf());
    }
    if has_dir && !allow_path_fallback {
        return None;
    }
    let name = program.file_name()?;
    let path_env = path_env?;
    for dir in std::env::split_paths(path_env) {
        let candidate = dir.join(name);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn check_engine(program: &Path, allow_path_fallback: bool, path_env: Option<&OsStr>) -> Check {
    match resolve_executable(program, allow_path_fallback, path_env) {
        Some(found) => Check {
            name: "engine",
            status: CheckStatus::Ok,
            detail: format!("{} found", found.display()),
        },
        None => Check {
            name: "engine",
            status: CheckStatus::Warn,
            detail: format!("{} not found or not executable", program.display()),
        },
    }
}

fn check_helper(helper_exe: &Path) -> Check {
    let shown = if helper_exe.ends_with("Bate Helper.app/Contents/MacOS/bate-helper") {
        desktop::app(helper_exe)
    } else {
        helper_exe
    };
    if helper_exe.exists() {
        Check {
            name: "helper",
            status: CheckStatus::Ok,
            detail: format!("{} installed", shown.display()),
        }
    } else {
        Check {
            name: "helper",
            status: CheckStatus::Warn,
            detail: format!("{} not installed", shown.display()),
        }
    }
}

fn check_logs(logs_dir: &Path) -> Check {
    let dir_meta = match fs::metadata(logs_dir) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Check {
                name: "logs",
                status: CheckStatus::Warn,
                detail: format!("{} does not exist yet", logs_dir.display()),
            };
        }
        Err(e) => {
            return Check {
                name: "logs",
                status: CheckStatus::Fail,
                detail: format!("{}: {e}", logs_dir.display()),
            };
        }
    };
    if !dir_meta.is_dir() {
        return Check {
            name: "logs",
            status: CheckStatus::Fail,
            detail: format!("{} is not a directory", logs_dir.display()),
        };
    }
    let log_file = logs_dir.join("appd.log");
    let meta = match fs::metadata(&log_file) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Check {
                name: "logs",
                status: CheckStatus::Warn,
                detail: format!("{} not created yet", log_file.display()),
            };
        }
        Err(e) => {
            return Check {
                name: "logs",
                status: CheckStatus::Fail,
                detail: format!("{}: {e}", log_file.display()),
            };
        }
    };
    let current = meta.len();
    let total: u64 = fs::read_dir(logs_dir).map_or(current, |entries| {
        entries
            .flatten()
            .filter_map(|e| e.metadata().ok())
            .filter(|m| m.is_file())
            .map(|m| m.len())
            .sum()
    });
    let detail = if total > current {
        format!(
            "{} ({current} bytes; {total} bytes total)",
            log_file.display()
        )
    } else {
        format!("{} ({current} bytes)", log_file.display())
    };
    Check {
        name: "logs",
        status: CheckStatus::Ok,
        detail,
    }
}

fn check_prompt_cache(db: &Path) -> Check {
    let ok = |detail: String| Check {
        name: "prompt_cache",
        status: CheckStatus::Ok,
        detail,
    };
    let warn = |detail: String| Check {
        name: "prompt_cache",
        status: CheckStatus::Warn,
        detail,
    };
    if !fs::metadata(db).is_ok_and(|m| m.is_file()) {
        return ok("insufficient usage data yet".to_owned());
    }
    let conn = match Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY) {
        Ok(c) => c,
        Err(_) => return warn("could not open usage data read-only".to_owned()),
    };
    if conn.busy_timeout(PROBE_TIMEOUT).is_err() {
        return warn("could not configure usage query timeout".to_owned());
    }
    let has_usage = conn
        .prepare("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'usage'")
        .and_then(|mut s| s.exists([]))
        .unwrap_or(false);
    if !has_usage {
        return ok("insufficient usage data yet".to_owned());
    }

    let mut by_bot: BTreeMap<String, Vec<(u64, u64)>> = BTreeMap::new();
    let mut total_input: u64 = 0;
    let mut total_cached: u64 = 0;
    let query_ok = (|| -> rusqlite::Result<()> {
        let mut stmt = conn.prepare(
            "SELECT bot, day, COALESCE(SUM(input), 0), COALESCE(SUM(cached), 0) \
             FROM usage GROUP BY bot, day ORDER BY bot ASC, day ASC",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let bot: String = row.get(0)?;
            let _day: String = row.get(1)?;
            let input = row.get::<_, i64>(2)?.max(0) as u64;
            let cached = (row.get::<_, i64>(3)?.max(0) as u64).min(input);
            total_input = total_input.saturating_add(input);
            total_cached = total_cached.saturating_add(cached);
            by_bot.entry(bot).or_default().push((input, cached));
        }
        Ok(())
    })();
    if query_ok.is_err() {
        return warn("could not read usage data".to_owned());
    }
    if total_input < CACHE_MIN_INPUT {
        return ok("insufficient usage data yet".to_owned());
    }

    let pct = |cached: u64, input: u64| -> u64 {
        if input == 0 {
            0
        } else {
            cached.saturating_mul(100) / input
        }
    };

    let mut warnings = Vec::new();
    let mut evaluated_bots = 0usize;
    for (bot, days) in &by_bot {
        let bot_input: u64 = days.iter().map(|&(i, _)| i).sum();
        let bot_cached: u64 = days.iter().map(|&(_, c)| c).sum();
        if bot_input < CACHE_MIN_INPUT {
            continue;
        }
        evaluated_bots += 1;
        // Compare recent day(s) (>= CACHE_MIN_INPUT) against prior baseline days (>= CACHE_MIN_INPUT).
        let mut recent_in: u64 = 0;
        let mut recent_cached: u64 = 0;
        let mut dropped = None;
        for split in (1..days.len()).rev() {
            recent_in = recent_in.saturating_add(days[split].0);
            recent_cached = recent_cached.saturating_add(days[split].1);
            if recent_in < CACHE_MIN_INPUT {
                continue;
            }
            let base_in = bot_input.saturating_sub(recent_in);
            let base_cached = bot_cached.saturating_sub(recent_cached);
            if base_in >= CACHE_MIN_INPUT {
                let base_pct = pct(base_cached, base_in);
                let recent_pct = pct(recent_cached, recent_in);
                if base_pct.saturating_sub(recent_pct) >= CACHE_DROP_PP {
                    dropped = Some((base_pct, recent_pct));
                }
            }
            break;
        }
        if let Some((base_pct, recent_pct)) = dropped {
            warnings.push(format!(
                "bot {bot}: cache hit dropped {base_pct}% -> {recent_pct}%"
            ));
        } else {
            let overall_pct = pct(bot_cached, bot_input);
            if overall_pct < CACHE_LOW_PCT {
                warnings.push(format!("bot {bot}: low cache hit rate {overall_pct}%"));
            }
        }
    }

    if !warnings.is_empty() {
        return warn(warnings.join("; "));
    }
    let overall_pct = pct(total_cached, total_input);
    if evaluated_bots == 0 && overall_pct < CACHE_LOW_PCT {
        return warn(format!("low overall cache hit rate {overall_pct}%"));
    }
    if evaluated_bots == 0 {
        ok(format!("{overall_pct}% cache hit overall"))
    } else {
        let noun = if evaluated_bots == 1 { "bot" } else { "bots" };
        ok(format!(
            "{overall_pct}% cache hit across {evaluated_bots} {noun}"
        ))
    }
}

#[derive(Default)]
struct SkillState {
    off: HashSet<(String, String)>,
    enabled_connectors: HashMap<String, Vec<String>>,
}

/// Read-only lookup of per-bot disabled skills and enabled connector names from `app.db`.
/// Tolerates missing databases, missing tables, or unreadable files without writing anything
/// or touching the Keychain.
fn read_skill_state(db: &Path) -> SkillState {
    let mut state = SkillState::default();
    let Ok(conn) = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY) else {
        return state;
    };
    let _ = conn.busy_timeout(PROBE_TIMEOUT);
    if let Ok(mut stmt) = conn.prepare("SELECT bot, name FROM skills_off")
        && let Ok(rows) =
            stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
    {
        for pair in rows.flatten() {
            state.off.insert(pair);
        }
    }
    if let Ok(mut stmt) = conn.prepare("SELECT bot, name, connector FROM connectors")
        && let Ok(rows) = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
    {
        for (bot, name, raw) in rows.flatten() {
            if serde_json::from_str::<Value>(&raw)
                .ok()
                .and_then(|v| v.get("enabled").and_then(Value::as_bool))
                == Some(true)
            {
                state.enabled_connectors.entry(bot).or_default().push(name);
            }
        }
    }
    state
}

/// Checks enabled skills across all bots for missing binary or connector prerequisites.
/// Always read-only (`O_NOFOLLOW` plain-file reads and `SQLITE_OPEN_READ_ONLY`), never
/// returns `CheckStatus::Fail` (so `healthy` stays true), and reports only declared names.
fn check_skills(home: &Path, db: &Path, path_env: Option<&OsStr>) -> Check {
    const MAX_SHOWN: usize = 5;
    let Ok(bots_dir) = sys::Dir::open(&home.join("bots")) else {
        return Check {
            name: "skills",
            status: CheckStatus::Ok,
            detail: "0 enabled skills checked".to_owned(),
        };
    };
    let SkillState {
        off: skills_off,
        enabled_connectors,
    } = read_skill_state(db);
    let mut bot_names = bots_dir.names().unwrap_or_default();
    bot_names.sort();

    let mut checked = 0usize;
    let mut warnings: Vec<String> = Vec::new();
    for bot in bot_names {
        let Ok(bot_dir) = bots_dir.subdir(&bot, false) else {
            continue;
        };
        let Ok(skills_dir) = bot_dir.subdir(proto::skills::DIR, false) else {
            continue;
        };
        let Ok(listed) = skills::list_in(&skills_dir) else {
            continue;
        };
        let bot_conns = enabled_connectors
            .get(&bot)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        for skill in listed {
            if skills_off.contains(&(bot.clone(), skill.name.clone())) {
                continue;
            }
            checked += 1;
            let missing = skills::missing_requirements(&skill.requires, path_env, bot_conns);
            if !missing.is_empty() {
                let mut parts = Vec::new();
                if !missing.bins.is_empty() {
                    parts.push(format!("bins: {}", missing.bins.join(", ")));
                }
                if !missing.connectors.is_empty() {
                    parts.push(format!("connectors: {}", missing.connectors.join(", ")));
                }
                warnings.push(format!(
                    "{bot}/{} (missing {})",
                    skill.name,
                    parts.join("; ")
                ));
            }
        }
    }

    if warnings.is_empty() {
        let word = if checked == 1 { "skill" } else { "skills" };
        Check {
            name: "skills",
            status: CheckStatus::Ok,
            detail: format!("{checked} enabled {word} checked, all prerequisites met"),
        }
    } else {
        let shown: Vec<&str> = warnings
            .iter()
            .take(MAX_SHOWN)
            .map(String::as_str)
            .collect();
        let extra = warnings.len().saturating_sub(MAX_SHOWN);
        let summary = if extra > 0 {
            format!("{}; +{extra} more", shown.join(", "))
        } else {
            shown.join(", ")
        };
        let word = if warnings.len() == 1 {
            "skill"
        } else {
            "skills"
        };
        Check {
            name: "skills",
            status: CheckStatus::Warn,
            detail: format!(
                "{} enabled {word} missing prerequisites: {summary}",
                warnings.len()
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("appd-d-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn home_dir_permissions_check_accepts_0700_and_rejects_0755() {
        let dir = TempDir::new("home-modes");
        let missing = dir.path().join("missing");
        let run = missing.join("run");
        let logs = missing.join("logs");
        assert_eq!(
            check_home_dir(&missing, &run, &logs).status,
            CheckStatus::Warn
        );

        let home = dir.path().join("home");
        fs::create_dir(&home).unwrap();
        fs::set_permissions(&home, fs::Permissions::from_mode(0o755)).unwrap();
        let bad = check_home_dir(&home, &home.join("run"), &home.join("logs"));
        assert_eq!(bad.status, CheckStatus::Fail);
        assert!(bad.detail.contains("0755"), "{}", bad.detail);

        fs::set_permissions(&home, fs::Permissions::from_mode(0o700)).unwrap();
        let ok = check_home_dir(&home, &home.join("run"), &home.join("logs"));
        assert_eq!(ok.status, CheckStatus::Ok);
        assert!(ok.detail.contains("0700"), "{}", ok.detail);

        // An overly permissive run/ subdirectory also fails the home_dir check.
        let run_dir = home.join("run");
        fs::create_dir(&run_dir).unwrap();
        fs::set_permissions(&run_dir, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            check_home_dir(&home, &run_dir, &home.join("logs")).status,
            CheckStatus::Fail
        );
    }

    #[test]
    fn socket_permissions_check_rejects_0644_and_warns_when_stale_0600() {
        let dir = TempDir::new("sock-modes");
        let sock = dir.path().join("appd.sock");
        assert_eq!(check_socket(&sock).status, CheckStatus::Warn);

        let listener = UnixListener::bind(&sock).unwrap();
        drop(listener);

        fs::set_permissions(&sock, fs::Permissions::from_mode(0o644)).unwrap();
        let bad = check_socket(&sock);
        assert_eq!(bad.status, CheckStatus::Fail);
        assert!(bad.detail.contains("0644"), "{}", bad.detail);

        fs::set_permissions(&sock, fs::Permissions::from_mode(0o600)).unwrap();
        let stale = check_socket(&sock);
        assert_eq!(stale.status, CheckStatus::Warn);
        assert!(stale.detail.contains("0600"), "{}", stale.detail);
    }

    #[test]
    fn database_check_verifies_mode_and_quick_check() {
        let dir = TempDir::new("db-check");
        let db = dir.path().join("app.db");
        assert_eq!(check_database(&db).status, CheckStatus::Warn);

        // Healthy SQLite database with overly permissive 0644 mode fails.
        {
            let conn = Connection::open(&db).unwrap();
            conn.execute_batch("CREATE TABLE t(id INTEGER PRIMARY KEY); INSERT INTO t VALUES (1);")
                .unwrap();
        }
        fs::set_permissions(&db, fs::Permissions::from_mode(0o644)).unwrap();
        let bad_mode = check_database(&db);
        assert_eq!(bad_mode.status, CheckStatus::Fail);
        assert!(bad_mode.detail.contains("0644"), "{}", bad_mode.detail);

        // Tightening to 0600 makes quick_check succeed.
        fs::set_permissions(&db, fs::Permissions::from_mode(0o600)).unwrap();
        let ok = check_database(&db);
        assert_eq!(ok.status, CheckStatus::Ok, "{}", ok.detail);
        assert!(ok.detail.contains("0600"), "{}", ok.detail);

        // Corrupted database fails quick_check even with 0600 permissions.
        let corrupt = dir.path().join("corrupt.db");
        fs::write(&corrupt, b"not a valid sqlite database header").unwrap();
        fs::set_permissions(&corrupt, fs::Permissions::from_mode(0o600)).unwrap();
        let bad_db = check_database(&corrupt);
        assert_eq!(bad_db.status, CheckStatus::Fail);
        assert!(bad_db.detail.contains("quick_check"), "{}", bad_db.detail);
    }

    #[test]
    fn engine_helper_and_logs_checks_report_expected_states() {
        let dir = TempDir::new("misc");

        let engine = dir.path().join("agentcore");
        assert_eq!(check_engine(&engine, false, None).status, CheckStatus::Warn);
        fs::write(&engine, "#!/bin/sh\n").unwrap();
        fs::set_permissions(&engine, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(check_engine(&engine, false, None).status, CheckStatus::Warn);
        fs::set_permissions(&engine, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(check_engine(&engine, false, None).status, CheckStatus::Ok);
        // PATH lookup resolves a bare program name.
        assert_eq!(
            check_engine(Path::new("agentcore"), false, Some(dir.path().as_os_str())).status,
            CheckStatus::Ok
        );

        let helper = dir
            .path()
            .join("Bate Helper.app/Contents/MacOS/bate-helper");
        assert_eq!(check_helper(&helper).status, CheckStatus::Warn);
        fs::create_dir_all(helper.parent().unwrap()).unwrap();
        fs::write(&helper, "").unwrap();
        assert_eq!(check_helper(&helper).status, CheckStatus::Ok);

        let logs = dir.path().join("logs");
        assert_eq!(check_logs(&logs).status, CheckStatus::Warn);
        fs::create_dir(&logs).unwrap();
        assert_eq!(check_logs(&logs).status, CheckStatus::Warn);
        fs::write(logs.join("appd.log"), "hello log\n").unwrap();
        let log_ok = check_logs(&logs);
        assert_eq!(log_ok.status, CheckStatus::Ok);
        assert!(log_ok.detail.contains("10 bytes"), "{}", log_ok.detail);
    }

    #[test]
    fn json_report_formatting_produces_valid_schema() {
        let status_report = StatusReport {
            running: true,
            home: "/tmp/bate".to_owned(),
            socket: "/tmp/bate/run/appd.sock".to_owned(),
            pid: Some(42),
            version: Some("0.1.0".to_owned()),
            bots: Some(2),
            running_bots: Some(1),
            detail: "version 0.1.0, pid 42, 2 bots, 1 active".to_owned(),
        };
        let mut out = Vec::new();
        write_status(&mut out, &status_report, true).unwrap();
        let parsed: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(parsed["running"], true);
        assert_eq!(parsed["pid"], 42);
        assert_eq!(parsed["version"], "0.1.0");
        assert_eq!(parsed["bots"], 2);
        assert_eq!(parsed["runningBots"], 1);

        let doctor_report = DoctorReport {
            healthy: false,
            checks: vec![
                Check {
                    name: "home_dir",
                    status: CheckStatus::Ok,
                    detail: "/tmp/bate (mode 0700)".to_owned(),
                },
                Check {
                    name: "database",
                    status: CheckStatus::Fail,
                    detail: "bad mode".to_owned(),
                },
            ],
        };
        let mut out = Vec::new();
        write_doctor(&mut out, &doctor_report, true).unwrap();
        let parsed: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(parsed["healthy"], false);
        assert_eq!(parsed["checks"][0]["name"], "home_dir");
        assert_eq!(parsed["checks"][0]["status"], "ok");
        assert_eq!(parsed["checks"][1]["name"], "database");
        assert_eq!(parsed["checks"][1]["status"], "fail");

        let mut text = Vec::new();
        write_doctor(&mut text, &doctor_report, false).unwrap();
        let text = String::from_utf8(text).unwrap();
        assert!(text.contains("[OK]"), "{text}");
        assert!(text.contains("[FAIL]"), "{text}");
    }

    #[test]
    fn prompt_cache_check_handles_missing_db_healthy_hits_and_cross_day_drop() {
        let dir = TempDir::new("prompt-cache");
        let missing = dir.path().join("missing.db");

        // Missing DB -> Ok ("insufficient usage data yet") and never creates the file.
        let c_missing = check_prompt_cache(&missing);
        assert_eq!(c_missing.name, "prompt_cache");
        assert_eq!(c_missing.status, CheckStatus::Ok);
        assert!(
            c_missing.detail.contains("insufficient usage data"),
            "{}",
            c_missing.detail
        );
        assert!(!missing.exists(), "read-only check must not create the DB");

        // Healthy 80% cache hit across two days -> Ok.
        let healthy_db = dir.path().join("healthy.db");
        {
            let conn = Connection::open(&healthy_db).unwrap();
            conn.execute_batch(
                "CREATE TABLE usage(bot TEXT NOT NULL, day TEXT NOT NULL, conversation TEXT NOT NULL, \
                 input INTEGER NOT NULL, cached INTEGER NOT NULL, output INTEGER NOT NULL, unreported INTEGER NOT NULL); \
                 INSERT INTO usage VALUES ('bot-a', '2026-05-01', 'c1', 40000, 32000, 500, 0); \
                 INSERT INTO usage VALUES ('bot-a', '2026-05-02', 'c2', 40000, 32000, 500, 0);",
            )
            .unwrap();
        }
        let c_healthy = check_prompt_cache(&healthy_db);
        assert_eq!(c_healthy.status, CheckStatus::Ok, "{}", c_healthy.detail);
        assert!(c_healthy.detail.contains("80%"), "{}", c_healthy.detail);

        // Low overall hit rate (<20% on >=20_000 tokens) -> Warn.
        let low_db = dir.path().join("low.db");
        {
            let conn = Connection::open(&low_db).unwrap();
            conn.execute_batch(
                "CREATE TABLE usage(bot TEXT NOT NULL, day TEXT NOT NULL, conversation TEXT NOT NULL, \
                 input INTEGER NOT NULL, cached INTEGER NOT NULL, output INTEGER NOT NULL, unreported INTEGER NOT NULL); \
                 INSERT INTO usage VALUES ('bot-low', '2026-05-01', 'c1', 30000, 3000, 500, 0);",
            )
            .unwrap();
        }
        let c_low = check_prompt_cache(&low_db);
        assert_eq!(c_low.status, CheckStatus::Warn, "{}", c_low.detail);
        assert!(
            c_low.detail.contains("bot-low") && c_low.detail.contains("10%"),
            "{}",
            c_low.detail
        );

        // Cross-day drop (80% -> 10%) -> Warn, and collect_doctor stays healthy: true.
        let home = dir.path().join("home");
        let run = home.join("run");
        let logs = home.join("logs");
        fs::create_dir_all(&run).unwrap();
        fs::create_dir_all(&logs).unwrap();
        fs::set_permissions(&home, fs::Permissions::from_mode(0o700)).unwrap();
        fs::set_permissions(&run, fs::Permissions::from_mode(0o700)).unwrap();
        fs::set_permissions(&logs, fs::Permissions::from_mode(0o700)).unwrap();
        let drop_db = home.join("app.db");
        {
            let conn = Connection::open(&drop_db).unwrap();
            conn.execute_batch(
                "CREATE TABLE usage(bot TEXT NOT NULL, day TEXT NOT NULL, conversation TEXT NOT NULL, \
                 input INTEGER NOT NULL, cached INTEGER NOT NULL, output INTEGER NOT NULL, unreported INTEGER NOT NULL); \
                 INSERT INTO usage VALUES ('bot-drop', '2026-05-01', 'c1', 50000, 40000, 500, 0); \
                 INSERT INTO usage VALUES ('bot-drop', '2026-05-02', 'c2', 50000, 5000, 500, 0);",
            )
            .unwrap();
        }
        fs::set_permissions(&drop_db, fs::Permissions::from_mode(0o600)).unwrap();

        let report = collect_doctor(
            &home,
            &run,
            &logs,
            &run.join("appd.sock"),
            &drop_db,
            &dir.path().join("agentcore"),
            false,
            None,
            &dir.path().join("helper"),
        );
        assert!(
            report.healthy,
            "prompt_cache warning must not fail doctor: {:?}",
            report.checks
        );
        let cache_check = report
            .checks
            .iter()
            .find(|c| c.name == "prompt_cache")
            .expect("prompt_cache check present");
        assert_eq!(cache_check.status, CheckStatus::Warn);
        assert!(
            cache_check.detail.contains("bot-drop")
                && cache_check.detail.contains("80%")
                && cache_check.detail.contains("10%"),
            "{}",
            cache_check.detail
        );
    }

    #[test]
    fn skills_check_warns_only_for_enabled_skills_with_missing_prerequisites() {
        let dir = TempDir::new("skills-check");
        let home = dir.path().join("home");
        let db = home.join("app.db");
        let fake_bin = dir.path().join("bin");
        fs::create_dir_all(&fake_bin).unwrap();

        // Missing home/db is tolerated cleanly and reports Ok.
        let empty = check_skills(&home, &db, Some(fake_bin.as_os_str()));
        assert_eq!(empty.name, "skills");
        assert_eq!(empty.status, CheckStatus::Ok);

        // Create executable binary and one non-executable file.
        let present = fake_bin.join("present-cli");
        fs::write(&present, "#!/bin/sh\n").unwrap();
        fs::set_permissions(&present, fs::Permissions::from_mode(0o755)).unwrap();
        let non_exec = fake_bin.join("nonexec-cli");
        fs::write(&non_exec, "not runnable").unwrap();
        fs::set_permissions(&non_exec, fs::Permissions::from_mode(0o644)).unwrap();

        // Install an enabled skill requiring `present-cli`, `nonexec-cli`, and connector `github`.
        let skill_dir = home.join("bots/bot-1/skills/gated");
        fs::create_dir_all(&skill_dir).unwrap();
        fs::write(
            skill_dir.join("SKILL.md"),
            "---\nname: gated\ndescription: Needs tools.\nrequires:\n  bins: [present-cli, nonexec-cli]\n  connectors: [github]\n---\n",
        )
        .unwrap();

        // Even without app.db, check_skills reports Warn (never Fail) with missing bin & connector.
        let warn_no_db = check_skills(&home, &db, Some(fake_bin.as_os_str()));
        assert_eq!(warn_no_db.status, CheckStatus::Warn);
        assert!(
            warn_no_db.detail.contains("nonexec-cli"),
            "{}",
            warn_no_db.detail
        );
        assert!(
            warn_no_db.detail.contains("github"),
            "{}",
            warn_no_db.detail
        );
        assert!(
            !warn_no_db.detail.contains("present-cli"),
            "{}",
            warn_no_db.detail
        );
        assert!(
            !warn_no_db.detail.contains(&fake_bin.display().to_string()),
            "local PATH leaked: {}",
            warn_no_db.detail
        );

        // Create read-only app.db with `github` enabled and make `nonexec-cli` executable -> Ok!
        {
            let conn = Connection::open(&db).unwrap();
            conn.execute_batch(
                "CREATE TABLE skills_off(bot TEXT NOT NULL, name TEXT NOT NULL, PRIMARY KEY(bot, name));
                 CREATE TABLE connectors(bot TEXT NOT NULL, name TEXT NOT NULL, connector TEXT NOT NULL, PRIMARY KEY(bot, name));
                 INSERT INTO connectors(bot, name, connector) VALUES ('bot-1', 'github', '{\"name\":\"github\",\"enabled\":true,\"transport\":{\"type\":\"http\",\"url\":\"https://example.test\"}}');",
            )
            .unwrap();
        }
        fs::set_permissions(&non_exec, fs::Permissions::from_mode(0o755)).unwrap();
        let ok = check_skills(&home, &db, Some(fake_bin.as_os_str()));
        assert_eq!(ok.status, CheckStatus::Ok, "{}", ok.detail);

        // If the binary becomes missing again, disabling the skill in `skills_off` keeps check Ok.
        fs::set_permissions(&non_exec, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(
            check_skills(&home, &db, Some(fake_bin.as_os_str())).status,
            CheckStatus::Warn
        );
        {
            let conn = Connection::open(&db).unwrap();
            conn.execute(
                "INSERT INTO skills_off(bot, name) VALUES ('bot-1', 'gated')",
                [],
            )
            .unwrap();
        }
        assert_eq!(
            check_skills(&home, &db, Some(fake_bin.as_os_str())).status,
            CheckStatus::Ok
        );
    }


    #[test]
    fn delivery_outbox_check_reports_count_only_and_never_leaks_content() {
        let dir = TempDir::new("outbox-check");
        let missing = dir.path().join("missing.db");
        let check = check_delivery_outbox(&missing);
        assert_eq!(check.name, "delivery_outbox");
        assert_eq!(check.status, CheckStatus::Ok);
        assert!(
            check.detail.contains("no dead-lettered"),
            "{}",
            check.detail
        );

        // Older database without delivery_outbox table tolerates missing table cleanly.
        let legacy = dir.path().join("legacy.db");
        {
            let conn = Connection::open(&legacy).unwrap();
            conn.execute_batch("CREATE TABLE bots(id TEXT PRIMARY KEY);")
                .unwrap();
        }
        assert_eq!(check_delivery_outbox(&legacy).status, CheckStatus::Ok);

        // Database with pending (non-dead-lettered) rows stays Ok.
        let db = dir.path().join("app.db");
        let sentinel = ["dlq", "secret", "never", "emit", "8842"].join("-");
        let err_sentinel = ["err", "payload", "never", "emit", "9917"].join("-");
        {
            let conn = Connection::open(&db).unwrap();
            conn.execute_batch(
                "CREATE TABLE delivery_outbox(
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    bot TEXT NOT NULL,
                    routine_id TEXT NOT NULL,
                    kind TEXT NOT NULL,
                    chat TEXT NOT NULL,
                    text TEXT NOT NULL,
                    attempts INTEGER NOT NULL DEFAULT 0,
                    next_retry_ms INTEGER NOT NULL DEFAULT 0,
                    last_error TEXT NOT NULL DEFAULT '',
                    dead_lettered INTEGER NOT NULL DEFAULT 0,
                    created_at INTEGER NOT NULL
                );",
            )
            .unwrap();
            conn.execute(
                "INSERT INTO delivery_outbox(bot, routine_id, kind, chat, text, attempts, next_retry_ms, last_error, dead_lettered, created_at)
                 VALUES ('b1', 'r1', 'telegram', '7', ?1, 1, 999, ?2, 0, 1)",
                (&sentinel, &err_sentinel),
            )
            .unwrap();
        }
        assert_eq!(check_delivery_outbox(&db).status, CheckStatus::Ok);

        // Dead-lettered rows emit Warn with ONLY the count (zero message bodies, errors, or secrets).
        {
            let conn = Connection::open(&db).unwrap();
            conn.execute(
                "INSERT INTO delivery_outbox(bot, routine_id, kind, chat, text, attempts, next_retry_ms, last_error, dead_lettered, created_at)
                 VALUES ('b1', 'r1', 'telegram', '7', ?1, 4, 0, ?2, 1, 2)",
                (&sentinel, &err_sentinel),
            )
            .unwrap();
            conn.execute(
                "INSERT INTO delivery_outbox(bot, routine_id, kind, chat, text, attempts, next_retry_ms, last_error, dead_lettered, created_at)
                 VALUES ('b1', 'r2', 'discord', '42', ?1, 4, 0, ?2, 1, 3)",
                (&sentinel, &err_sentinel),
            )
            .unwrap();
        }
        let warn = check_delivery_outbox(&db);
        assert_eq!(warn.name, "delivery_outbox");
        assert_eq!(warn.status, CheckStatus::Warn);
        assert_eq!(warn.detail, "2 dead-lettered routine deliveries");
        assert!(!warn.detail.contains(&sentinel));
        assert!(!warn.detail.contains(&err_sentinel));
        assert!(!warn.detail.contains("b1"));
        assert!(!warn.detail.contains("telegram"));
    }
}
