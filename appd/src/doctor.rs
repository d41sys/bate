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

use proto::connectors::{Connector, Transport};
use proto::projects::Project;
use proto::routines::{Routine, RoutineRun};
use proto::{MAX_EVENT_FRAME, MAX_WINDOW_FRAME, WINDOW_PROTOCOL, read_frame, write_frame};
use rusqlite::{Connection, OpenFlags, params};
use serde::Serialize;
use serde_json::{Value, json};

use crate::{desktop, login_item, paths, skills, sys};

/// Read and write timeout for probing the live service socket.
const PROBE_TIMEOUT: Duration = Duration::from_secs(2);
/// Upper bound on interleaved frames skipped while waiting for one response.
const MAX_PROBE_FRAMES: usize = 64;
/// How long ago a stall over the limit still makes `core_loop` warn.
const STALL_WARN_WINDOW: Duration = Duration::from_secs(3600);
/// Minimum input tokens required before evaluating prompt-cache hit rates.
const CACHE_MIN_INPUT: u64 = 20_000;
/// Percentage-point drop from prior baseline days to recent day(s) that warns.
const CACHE_DROP_PP: u64 = 25;
/// Overall cache-hit percentage below which a bot warns.
const CACHE_LOW_PCT: u64 = 20;
/// Consecutive failed runs that indicate a silently stalled enabled routine.
const STALLED_ROUTINE_FAILURES: u32 = 3;
/// Upper bound on recent run history rows inspected per routine.
const MAX_ROUTINE_RUNS_SCAN: i64 = 64;
/// Upper bound on direct entries scanned in `<home>/exports`.
const MAX_EXPORTS_ENTRIES: usize = 512;
/// Maximum number of offending items listed in one doctor warning detail.
const MAX_LISTED_ISSUES: usize = 20;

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
    match greeting.get("type").and_then(Value::as_str) {
        Some("hello") => {}
        Some("refused") => return Err(crate::cli::error_of(&greeting)),
        _ => return Err("unexpected greeting frame".to_owned()),
    }
    let pid = greeting.get("pid").and_then(Value::as_u64);

    let _ = rpc(
        &mut writer,
        &mut reader,
        &mut buf,
        "1",
        &json!({"id": "1", "type": "hello", "protocol": WINDOW_PROTOCOL, "tool": true}),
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
    let custom_home = std::env::var_os("APPD_HOME").is_some_and(|v| !v.is_empty());
    let login_diag = if !custom_home || login_item::is_fake() || login_item::custom_id() {
        let bundle = paths::bundle();
        Some(login_item::diagnose(bundle.as_deref()))
    } else {
        None
    };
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
        login_diag.as_ref(),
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
    login_diag: Option<&login_item::Diagnosis>,
) -> DoctorReport {
    let checks = vec![
        check_home_dir(home, run, logs),
        check_socket(socket),
        check_core_loop(socket, logs),
        check_database(db),
        check_delivery_outbox(db),
        check_engine(engine, allow_engine_path_fallback, path_env),
        check_helper(helper_exe),
        check_login_item(login_diag),
        check_logs(logs),
        check_prompt_cache(db),
        check_skills(home, db, path_env),
        check_connectors(db, path_env),
        check_workspaces(db, home),
        check_routines(db),
        check_exports_perms(home),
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

/// What `service_health` made of the service.
enum Health {
    /// Nothing listens on the socket.
    NotRunning,
    Answered(Value),
    /// The service does not take this program, so how it does cannot be asked.
    Refused(String),
    /// Something listens, and did not answer within the probe's time.
    Silent(String),
}

fn ask_health(socket: &Path) -> Health {
    let Ok(mut writer) = UnixStream::connect(socket) else {
        return Health::NotRunning;
    };
    let silent = |why: String| Health::Silent(why);
    if let Err(e) = writer
        .set_read_timeout(Some(PROBE_TIMEOUT))
        .and_then(|()| writer.set_write_timeout(Some(PROBE_TIMEOUT)))
    {
        return silent(e.to_string());
    }
    let reader_stream = match writer.try_clone() {
        Ok(s) => s,
        Err(e) => return silent(e.to_string()),
    };
    let mut reader = BufReader::new(reader_stream);
    let mut buf = Vec::new();
    // The core sends the greeting, so a core that hangs is silent from here on.
    match read_frame::<Value>(&mut reader, MAX_EVENT_FRAME, &mut buf) {
        Ok(Some(greeting)) => {
            if greeting.get("type").and_then(Value::as_str) == Some("refused") {
                return Health::Refused(crate::cli::error_of(&greeting));
            }
        }
        Ok(None) => return silent("socket closed before greeting".to_owned()),
        Err(e) => return silent(format!("no greeting: {e}")),
    }
    let hello = json!({"id": "1", "type": "hello", "protocol": WINDOW_PROTOCOL, "tool": true});
    let health = json!({"id": "2", "type": "service_health"});
    let answer = rpc(&mut writer, &mut reader, &mut buf, "1", &hello)
        .and_then(|_| rpc(&mut writer, &mut reader, &mut buf, "2", &health));
    match answer {
        Ok(data) => Health::Answered(data),
        Err(why) => silent(why),
    }
}

/// The last line of the service log that says the core stalled.
fn last_stall_line(logs: &Path) -> Option<String> {
    let text = fs::read_to_string(logs.join("appd.log")).ok()?;
    let line = text.lines().rev().find(|l| l.contains("core: stalled"))?;
    // The line starts with its time in milliseconds.
    Some(
        line.split_once(' ')
            .map_or(line, |(_, rest)| rest)
            .to_owned(),
    )
}

fn check_core_loop(socket: &Path, logs: &Path) -> Check {
    let (status, detail) = match ask_health(socket) {
        Health::NotRunning => (CheckStatus::Ok, "service not running".to_owned()),
        Health::Refused(why) => (CheckStatus::Warn, format!("could not be checked: {why}")),
        Health::Answered(data) => {
            let ms = |key: &str| data.get(key).and_then(Value::as_u64).unwrap_or(0);
            let recent = data
                .get("lastStallAt")
                .and_then(Value::as_u64)
                .is_some_and(|at| {
                    sys::now_ms().saturating_sub(at) < STALL_WARN_WINDOW.as_millis() as u64
                });
            if recent && ms("lastStallMs") > crate::heartbeat::STALL.as_millis() as u64 {
                let inside = data
                    .get("lastStallIn")
                    .and_then(Value::as_str)
                    .unwrap_or("?");
                (
                    CheckStatus::Warn,
                    format!(
                        "core stalled for {} s in {inside} within the last hour",
                        ms("lastStallMs") / 1000
                    ),
                )
            } else {
                (CheckStatus::Ok, "core answers".to_owned())
            }
        }
        Health::Silent(why) => {
            let line =
                last_stall_line(logs).unwrap_or_else(|| "no stall line in the log".to_owned());
            (
                CheckStatus::Fail,
                format!("core does not answer within 2 s ({why}); log: {line}"),
            )
        }
    };
    Check {
        name: "core_loop",
        status,
        detail,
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

fn open_readonly_db(db: &Path) -> Result<Option<Connection>, String> {
    match fs::metadata(db) {
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    }
    let conn = Connection::open_with_flags(
        db,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| e.to_string())?;
    conn.busy_timeout(PROBE_TIMEOUT)
        .map_err(|e| e.to_string())?;
    Ok(Some(conn))
}

fn table_exists(conn: &Connection, table: &str) -> Result<bool, String> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
        [table],
        |r| r.get::<_, i64>(0),
    )
    .map(|n| n != 0)
    .map_err(|e| e.to_string())
}

fn column_exists(conn: &Connection, table: &str, column: &str) -> Result<bool, String> {
    let mut stmt = conn
        .prepare(&format!("PRAGMA table_info({table})"))
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| r.get::<_, String>(1))
        .map_err(|e| e.to_string())?;
    for name in rows {
        if name.map_err(|e| e.to_string())? == column {
            return Ok(true);
        }
    }
    Ok(false)
}

fn format_bounded_list(items: &[String]) -> String {
    if items.len() <= MAX_LISTED_ISSUES {
        items.join(", ")
    } else {
        let head = items[..MAX_LISTED_ISSUES].join(", ");
        let rest = items.len() - MAX_LISTED_ISSUES;
        format!("{head}, ... and {rest} more")
    }
}

fn quick_check_db(db: &Path) -> Result<(), String> {
    let conn = Connection::open_with_flags(
        db,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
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

/// A delivery that has waited longer than this (1 hour) raises a warning.
const OUTBOX_STALE_MS: u64 = 3_600_000;

fn check_delivery_outbox(db: &Path) -> Check {
    check_delivery_outbox_at(db, crate::sys::now_ms())
}

/// Reports dead-lettered deliveries and the waiting ones (count and age of the oldest); never
/// message text, errors or secrets.
fn check_delivery_outbox_at(db: &Path, now_ms: u64) -> Check {
    let stats = if db.exists() {
        read_outbox_stats(db).unwrap_or_default()
    } else {
        OutboxStats::default()
    };
    let mut parts = Vec::new();
    if stats.dead > 0 {
        let noun = if stats.dead == 1 {
            "delivery"
        } else {
            "deliveries"
        };
        parts.push(format!("{} dead-lettered routine {noun}", stats.dead));
    }
    let mut stale = false;
    if let Some(oldest) = stats
        .oldest_waiting_created_ms
        .filter(|_| stats.waiting > 0)
    {
        let age = now_ms.saturating_sub(oldest);
        stale = age > OUTBOX_STALE_MS;
        parts.push(format!(
            "{} waiting, oldest {}",
            stats.waiting,
            outbox_age(age)
        ));
    }
    Check {
        name: "delivery_outbox",
        status: if stats.dead > 0 || stale {
            CheckStatus::Warn
        } else {
            CheckStatus::Ok
        },
        detail: if parts.is_empty() {
            "no dead-lettered deliveries".to_owned()
        } else {
            parts.join("; ")
        },
    }
}

fn outbox_age(ms: u64) -> String {
    let secs = ms / 1000;
    match secs {
        0..=59 => format!("{secs}s"),
        60..=3599 => format!("{}m", secs / 60),
        _ => format!("{}h {}m", secs / 3600, secs % 3600 / 60),
    }
}

#[derive(Default)]
struct OutboxStats {
    dead: u64,
    waiting: u64,
    oldest_waiting_created_ms: Option<u64>,
}

fn read_outbox_stats(db: &Path) -> Option<OutboxStats> {
    let conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
    let _ = conn.busy_timeout(PROBE_TIMEOUT);
    conn.query_row(
        "SELECT COALESCE(SUM(dead_lettered = 1), 0), COALESCE(SUM(dead_lettered = 0), 0), \
         MIN(CASE WHEN dead_lettered = 0 THEN created_at END) FROM delivery_outbox",
        [],
        |r| {
            Ok(OutboxStats {
                dead: u64::try_from(r.get::<_, i64>(0)?).unwrap_or(0),
                waiting: u64::try_from(r.get::<_, i64>(1)?).unwrap_or(0),
                oldest_waiting_created_ms: r
                    .get::<_, Option<i64>>(2)?
                    .and_then(|v| u64::try_from(v).ok()),
            })
        },
    )
    .ok()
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

fn check_login_item(diag: Option<&login_item::Diagnosis>) -> Check {
    let Some(d) = diag else {
        return Check {
            name: "login_item",
            status: CheckStatus::Ok,
            detail: "skipped (custom APPD_HOME uses a per-home launchd agent)".to_owned(),
        };
    };
    let status = if d.in_applications == Some(false)
        || d.status != "enabled"
        || d.launchd_state == "spawn_failed"
        || d.build_matches == Some(false)
    {
        CheckStatus::Warn
    } else {
        CheckStatus::Ok
    };
    Check {
        name: "login_item",
        status,
        detail: format!(
            "{} (status={}, launchd={}): {}",
            d.label, d.status, d.launchd_state, d.hint
        ),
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
    let Ok(bots_dir) = proto::dir::Dir::open(&home.join("bots")) else {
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

fn is_existing_dir(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|m| m.is_dir())
}

fn check_connectors(db: &Path, path_env: Option<&OsStr>) -> Check {
    let conn = match open_readonly_db(db) {
        Ok(Some(conn)) => conn,
        Ok(None) => {
            return Check {
                name: "connectors",
                status: CheckStatus::Ok,
                detail: "database not created yet".to_owned(),
            };
        }
        Err(why) => {
            return Check {
                name: "connectors",
                status: CheckStatus::Warn,
                detail: format!("database unreadable: {why}"),
            };
        }
    };

    match inspect_connectors(&conn, path_env) {
        Ok((checked, issues)) if issues.is_empty() => {
            let detail = if checked == 0 {
                "no enabled stdio connectors".to_owned()
            } else {
                let word = if checked == 1 {
                    "connector"
                } else {
                    "connectors"
                };
                format!("{checked} enabled stdio {word} ok")
            };
            Check {
                name: "connectors",
                status: CheckStatus::Ok,
                detail,
            }
        }
        Ok((_, issues)) => Check {
            name: "connectors",
            status: CheckStatus::Warn,
            detail: format!(
                "{} connector issue(s): {}",
                issues.len(),
                format_bounded_list(&issues)
            ),
        },
        Err(why) => Check {
            name: "connectors",
            status: CheckStatus::Warn,
            detail: format!("could not inspect connectors: {why}"),
        },
    }
}

fn inspect_connectors(
    conn: &Connection,
    path_env: Option<&OsStr>,
) -> Result<(usize, Vec<String>), String> {
    let mut checked = 0usize;
    let mut issues = Vec::new();

    if table_exists(conn, "connectors")? {
        let mut stmt = conn
            .prepare("SELECT name, connector FROM connectors ORDER BY bot, name")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| e.to_string())?;
        for row in rows {
            let (row_name, raw) = row.map_err(|e| e.to_string())?;
            let Ok(connector) = serde_json::from_str::<Connector>(&raw) else {
                // Never include raw JSON or serde error details: legacy rows could hold inline secrets.
                issues.push(format!("{row_name} (malformed record)"));
                continue;
            };
            if !connector.enabled {
                continue;
            }
            if let Transport::Stdio { command, .. } = &connector.transport {
                checked += 1;
                if command.trim().is_empty() {
                    issues.push(format!("{} (<empty>)", connector.name));
                } else if resolve_executable(Path::new(command), false, path_env).is_none() {
                    // Only report connector name and binary name — never args or env.
                    issues.push(format!("{} ({command})", connector.name));
                }
            }
        }
    }

    if table_exists(conn, "projects")? {
        let mut stmt = conn
            .prepare("SELECT project FROM projects ORDER BY id")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        for row in rows {
            let raw = row.map_err(|e| e.to_string())?;
            let Ok(project) = serde_json::from_str::<Project>(&raw) else {
                continue;
            };
            if let Some(pc) = &project.connector {
                checked += 1;
                if pc.command.trim().is_empty() {
                    issues.push(format!("{} (<empty>)", pc.name));
                } else if resolve_executable(Path::new(&pc.command), false, path_env).is_none() {
                    issues.push(format!("{} ({})", pc.name, pc.command));
                }
            }
        }
    }

    Ok((checked, issues))
}

fn check_workspaces(db: &Path, home: &Path) -> Check {
    let conn = match open_readonly_db(db) {
        Ok(Some(conn)) => conn,
        Ok(None) => {
            return Check {
                name: "workspaces",
                status: CheckStatus::Ok,
                detail: "database not created yet".to_owned(),
            };
        }
        Err(why) => {
            return Check {
                name: "workspaces",
                status: CheckStatus::Warn,
                detail: format!("database unreadable: {why}"),
            };
        }
    };

    match inspect_workspaces(&conn, home) {
        Ok((checked, issues)) if issues.is_empty() => {
            let detail = if checked == 0 {
                "no bot or project folders configured".to_owned()
            } else {
                let word = if checked == 1 { "folder" } else { "folders" };
                format!("{checked} {word} ok")
            };
            Check {
                name: "workspaces",
                status: CheckStatus::Ok,
                detail,
            }
        }
        Ok((_, issues)) => Check {
            name: "workspaces",
            status: CheckStatus::Warn,
            detail: format!(
                "{} missing or non-directory folder(s): {}",
                issues.len(),
                format_bounded_list(&issues)
            ),
        },
        Err(why) => Check {
            name: "workspaces",
            status: CheckStatus::Warn,
            detail: format!("could not inspect folders: {why}"),
        },
    }
}

fn inspect_workspaces(conn: &Connection, home: &Path) -> Result<(usize, Vec<String>), String> {
    let mut checked = 0usize;
    let mut issues = Vec::new();
    let mut bots_by_project: BTreeMap<String, Vec<String>> = BTreeMap::new();

    if table_exists(conn, "bots")? {
        let has_project = column_exists(conn, "bots", "project")?;
        let query = if has_project {
            "SELECT id, name, project FROM bots ORDER BY id"
        } else {
            "SELECT id, name, NULL FROM bots ORDER BY id"
        };
        let mut stmt = conn.prepare(query).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        for row in rows {
            let (id, name, project_id) = row.map_err(|e| e.to_string())?;
            let label = if name.trim().is_empty() {
                id.clone()
            } else {
                name.trim().to_owned()
            };
            if let Some(pid) = project_id {
                bots_by_project.entry(pid).or_default().push(label.clone());
            }
            let bot_dir = home.join("bots").join(&id);
            checked += 1;
            if !is_existing_dir(&bot_dir) {
                issues.push(format!("bot {label} ({})", bot_dir.display()));
            }
        }
    }

    if table_exists(conn, "projects")? {
        let mut stmt = conn
            .prepare("SELECT id, project FROM projects ORDER BY id")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| e.to_string())?;
        for row in rows {
            let (proj_id, raw) = row.map_err(|e| e.to_string())?;
            let Ok(project) = serde_json::from_str::<Project>(&raw) else {
                issues.push(format!("project {proj_id} (malformed record)"));
                continue;
            };
            let folder = project.folder.trim();
            if folder.is_empty() {
                continue;
            }
            checked += 1;
            if !is_existing_dir(Path::new(folder)) {
                let proj_label = if project.name.trim().is_empty() {
                    proj_id.as_str()
                } else {
                    project.name.trim()
                };
                if let Some(bots) = bots_by_project.get(&proj_id)
                    && !bots.is_empty()
                {
                    issues.push(format!(
                        "project {proj_label} [{}] ({folder})",
                        bots.join(", ")
                    ));
                } else {
                    issues.push(format!("project {proj_label} ({folder})"));
                }
            }
        }
    }

    Ok((checked, issues))
}

fn check_routines(db: &Path) -> Check {
    let conn = match open_readonly_db(db) {
        Ok(Some(conn)) => conn,
        Ok(None) => {
            return Check {
                name: "routines",
                status: CheckStatus::Ok,
                detail: "database not created yet".to_owned(),
            };
        }
        Err(why) => {
            return Check {
                name: "routines",
                status: CheckStatus::Warn,
                detail: format!("database unreadable: {why}"),
            };
        }
    };

    match inspect_routines(&conn) {
        Ok((enabled, issues)) if issues.is_empty() => {
            let detail = if enabled == 0 {
                "no enabled routines".to_owned()
            } else {
                let word = if enabled == 1 { "routine" } else { "routines" };
                format!("{enabled} enabled {word} ok")
            };
            Check {
                name: "routines",
                status: CheckStatus::Ok,
                detail,
            }
        }
        Ok((_, issues)) => Check {
            name: "routines",
            status: CheckStatus::Warn,
            detail: format!(
                "{} routine issue(s): {}",
                issues.len(),
                format_bounded_list(&issues)
            ),
        },
        Err(why) => Check {
            name: "routines",
            status: CheckStatus::Warn,
            detail: format!("could not inspect routines: {why}"),
        },
    }
}

fn inspect_routines(conn: &Connection) -> Result<(usize, Vec<String>), String> {
    if !table_exists(conn, "routines")? {
        return Ok((0, Vec::new()));
    }
    let has_runs = table_exists(conn, "routine_runs")?;
    let mut stmt = conn
        .prepare("SELECT bot, id, routine FROM routines ORDER BY bot, id")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .map_err(|e| e.to_string())?;

    let mut enabled = 0usize;
    let mut issues = Vec::new();
    for row in rows {
        let (bot, id, raw) = row.map_err(|e| e.to_string())?;
        let Ok(routine) = serde_json::from_str::<Routine>(&raw) else {
            // Never include raw JSON or serde error details: rows contain prompts and may hold legacy hook tokens.
            issues.push(format!("{id} (malformed record)"));
            continue;
        };
        if !routine.enabled {
            continue;
        }
        enabled += 1;
        let mut failures = routine.backoff.as_ref().map_or(0, |b| b.failures);
        if has_runs {
            let run_failures = consecutive_routine_failures(conn, &bot, &id)?;
            failures = failures.max(run_failures);
        }
        if failures >= STALLED_ROUTINE_FAILURES {
            let label = if routine.name.trim().is_empty() {
                id.as_str()
            } else {
                routine.name.trim()
            };
            // Never include routine prompt, precheck, webhook token, or run error details.
            issues.push(format!("{label} ({failures} consecutive failures)"));
        }
    }

    Ok((enabled, issues))
}

fn consecutive_routine_failures(
    conn: &Connection,
    bot: &str,
    routine_id: &str,
) -> Result<u32, String> {
    let mut stmt = conn
        .prepare(
            "SELECT run FROM routine_runs WHERE bot = ?1 AND routine = ?2 ORDER BY seq DESC LIMIT ?3",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![bot, routine_id, MAX_ROUTINE_RUNS_SCAN], |r| {
            r.get::<_, String>(0)
        })
        .map_err(|e| e.to_string())?;
    let mut failures: u32 = 0;
    for row in rows {
        let raw = row.map_err(|e| e.to_string())?;
        let Ok(run) = serde_json::from_str::<RoutineRun>(&raw) else {
            break;
        };
        match run.failed() {
            None => continue,
            Some(true) => failures = failures.saturating_add(1),
            Some(false) => break,
        }
    }
    Ok(failures)
}

fn check_exports_perms(home: &Path) -> Check {
    let exports_dir = home.join("exports");
    let dir_meta = match fs::symlink_metadata(&exports_dir) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Check {
                name: "exports_perms",
                status: CheckStatus::Ok,
                detail: format!("{} not created yet", exports_dir.display()),
            };
        }
        Err(e) => {
            return Check {
                name: "exports_perms",
                status: CheckStatus::Warn,
                detail: format!("{}: {e}", exports_dir.display()),
            };
        }
    };
    if dir_meta.file_type().is_symlink() {
        return Check {
            name: "exports_perms",
            status: CheckStatus::Warn,
            detail: format!(
                "{} is a symlink (expected private directory)",
                exports_dir.display()
            ),
        };
    }
    if !dir_meta.is_dir() {
        return Check {
            name: "exports_perms",
            status: CheckStatus::Warn,
            detail: format!("{} is not a directory", exports_dir.display()),
        };
    }

    let dir_mode = dir_meta.permissions().mode() & 0o777;
    let mut issues = Vec::new();
    if dir_mode & 0o077 != 0 {
        issues.push(format!("exports/ ({dir_mode:04o})"));
    }

    let entries = match fs::read_dir(&exports_dir) {
        Ok(entries) => entries,
        Err(e) => {
            issues.push(format!("unreadable directory: {e}"));
            return Check {
                name: "exports_perms",
                status: CheckStatus::Warn,
                detail: format!(
                    "overly permissive or unreadable exports: {}",
                    format_bounded_list(&issues)
                ),
            };
        }
    };

    let mut checked_files = 0usize;
    let mut bad_files: Vec<(String, u32)> = Vec::new();
    let mut truncated = false;
    for (idx, entry) in entries.enumerate() {
        if idx >= MAX_EXPORTS_ENTRIES {
            truncated = true;
            break;
        }
        let Ok(entry) = entry else {
            continue;
        };
        let Ok(meta) = fs::symlink_metadata(entry.path()) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            continue;
        }
        checked_files += 1;
        let mode = meta.permissions().mode() & 0o777;
        if mode & 0o077 != 0 {
            bad_files.push((entry.file_name().to_string_lossy().into_owned(), mode));
        }
    }
    bad_files.sort();
    for (name, mode) in bad_files {
        issues.push(format!("{name} ({mode:04o})"));
    }

    if !issues.is_empty() {
        return Check {
            name: "exports_perms",
            status: CheckStatus::Warn,
            detail: format!(
                "overly permissive exports: {} (expected 0700 dir / 0600 files)",
                format_bounded_list(&issues)
            ),
        };
    }

    let suffix = if truncated {
        format!(", first {MAX_EXPORTS_ENTRIES} entries checked")
    } else {
        let word = if checked_files == 1 { "file" } else { "files" };
        format!(", {checked_files} {word}")
    };
    Check {
        name: "exports_perms",
        status: CheckStatus::Ok,
        detail: format!("{} ok (mode {dir_mode:04o}{suffix})", exports_dir.display()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proto::routines::RunOutcome;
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

    /// Leaves a socket file at `sock` with nobody behind it. A child another test is starting
    /// holds a copy of the listener until it runs its program, and so it answers until then.
    fn left_socket(sock: &Path) {
        drop(UnixListener::bind(sock).unwrap());
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        while UnixStream::connect(sock).is_ok() {
            assert!(std::time::Instant::now() < deadline, "still answered");
            std::thread::sleep(Duration::from_millis(5));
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

        left_socket(&sock);

        fs::set_permissions(&sock, fs::Permissions::from_mode(0o644)).unwrap();
        let bad = check_socket(&sock);
        assert_eq!(bad.status, CheckStatus::Fail);
        assert!(bad.detail.contains("0644"), "{}", bad.detail);

        fs::set_permissions(&sock, fs::Permissions::from_mode(0o600)).unwrap();
        let stale = check_socket(&sock);
        assert_eq!(stale.status, CheckStatus::Warn);
        assert!(stale.detail.contains("0600"), "{}", stale.detail);
    }

    /// A service on `sock` for one probe: it greets and answers `hello` and `service_health`
    /// with `health`; with `None` it takes the connection and says nothing, until the returned
    /// sender is dropped.
    fn fake_service(sock: &Path, health: Option<Value>) -> std::sync::mpsc::Sender<()> {
        let listener = UnixListener::bind(sock).unwrap();
        let (hold, held) = std::sync::mpsc::channel::<()>();
        std::thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let Some(health) = health else {
                let _ = held.recv();
                return;
            };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut buf = Vec::new();
            write_frame(
                &mut stream,
                &json!({"type": "hello", "pid": 1}),
                MAX_EVENT_FRAME,
            )
            .unwrap();
            while let Ok(Some(frame)) = read_frame::<Value>(&mut reader, MAX_WINDOW_FRAME, &mut buf)
            {
                let data = match frame["type"].as_str() {
                    Some("service_health") => health.clone(),
                    _ => json!({}),
                };
                let reply =
                    json!({"type": "response", "id": frame["id"], "success": true, "data": data});
                write_frame(&mut stream, &reply, MAX_EVENT_FRAME).unwrap();
            }
        });
        hold
    }

    #[test]
    fn core_loop_check_reports_ok_warn_fail_and_not_running() {
        let dir = TempDir::new("core-loop");
        let logs = dir.path().join("logs");
        fs::create_dir(&logs).unwrap();

        let sock = dir.path().join("none.sock");
        let off = check_core_loop(&sock, &logs);
        assert_eq!(off.status, CheckStatus::Ok);
        assert!(off.detail.contains("not running"), "{}", off.detail);
        // A socket file with nobody behind it is a service that is not running.
        left_socket(&sock);
        assert_eq!(check_core_loop(&sock, &logs).status, CheckStatus::Ok);

        let fresh = json!({"uptimeMs": 10, "lastStallMs": 0, "longestStallMs": 0});
        let sock = dir.path().join("ok.sock");
        let _hold = fake_service(&sock, Some(fresh));
        let ok = check_core_loop(&sock, &logs);
        assert_eq!(ok.status, CheckStatus::Ok, "{}", ok.detail);

        let now = sys::now_ms();
        let stalled = |at: u64| json!({"uptimeMs": 10, "lastStallMs": 9000, "longestStallMs": 9000, "lastStallAt": at, "lastStallIn": "ClientFrame list_bots"});
        let sock = dir.path().join("warn.sock");
        let _hold = fake_service(&sock, Some(stalled(now - 60_000)));
        let warn = check_core_loop(&sock, &logs);
        assert_eq!(warn.status, CheckStatus::Warn, "{}", warn.detail);
        assert!(
            warn.detail.contains("ClientFrame list_bots"),
            "{}",
            warn.detail
        );

        // A stall more than an hour ago is history.
        let sock = dir.path().join("old.sock");
        let _hold = fake_service(&sock, Some(stalled(now - 2 * 3_600_000)));
        assert_eq!(check_core_loop(&sock, &logs).status, CheckStatus::Ok);

        let line = "core: stalled for 7 s in ClientFrame set_bot";
        fs::write(
            logs.join("appd.log"),
            format!("1 started\n2 {line}\n3 later\n"),
        )
        .unwrap();
        let sock = dir.path().join("hung.sock");
        let _hold = fake_service(&sock, None);
        let hung = check_core_loop(&sock, &logs);
        assert_eq!(hung.status, CheckStatus::Fail, "{}", hung.detail);
        assert!(hung.detail.contains(line), "{}", hung.detail);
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
            None,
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
                 VALUES ('b1', 'r1', 'telegram', '7', ?1, 1, 999, ?2, 0, 1000)",
                (&sentinel, &err_sentinel),
            )
            .unwrap();
        }
        assert_eq!(
            check_delivery_outbox_at(&db, 61_000).status,
            CheckStatus::Ok
        );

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
        let warn = check_delivery_outbox_at(&db, 61_000);
        assert_eq!(warn.name, "delivery_outbox");
        assert_eq!(warn.status, CheckStatus::Warn);
        assert_eq!(
            warn.detail,
            "2 dead-lettered routine deliveries; 1 waiting, oldest 1m"
        );
        assert!(!warn.detail.contains(&sentinel));
        assert!(!warn.detail.contains(&err_sentinel));
        assert!(!warn.detail.contains("b1"));
        assert!(!warn.detail.contains("telegram"));
    }

    #[test]
    fn delivery_outbox_check_reports_waiting_count_and_oldest_age_and_warns_over_an_hour() {
        let dir = TempDir::new("outbox-waiting");
        let db = dir.path().join("app.db");
        {
            let conn = Connection::open(&db).unwrap();
            conn.execute_batch(
                "CREATE TABLE delivery_outbox(
                    id INTEGER PRIMARY KEY AUTOINCREMENT, bot TEXT NOT NULL, routine_id TEXT NOT NULL,
                    kind TEXT NOT NULL, chat TEXT NOT NULL, text TEXT NOT NULL,
                    attempts INTEGER NOT NULL DEFAULT 0, next_retry_ms INTEGER NOT NULL DEFAULT 0,
                    last_error TEXT NOT NULL DEFAULT '', dead_lettered INTEGER NOT NULL DEFAULT 0,
                    created_at INTEGER NOT NULL);
                 INSERT INTO delivery_outbox(bot, routine_id, kind, chat, text, created_at)
                 VALUES ('b', 'r', 'telegram', '7', 't', 10000000),
                        ('b', 'r', 'telegram', '7', 't', 10500000);",
            )
            .unwrap();
        }
        let ok = check_delivery_outbox_at(&db, 10_000_000 + 125_000);
        assert_eq!(ok.status, CheckStatus::Ok);
        assert_eq!(ok.detail, "2 waiting, oldest 2m");
        let warn = check_delivery_outbox_at(&db, 10_000_000 + 3_600_001 + 60_000);
        assert_eq!(warn.status, CheckStatus::Warn);
        assert_eq!(warn.detail, "2 waiting, oldest 1h 1m");
        let fine = check_delivery_outbox_at(&db, 10_000_000 + 3_600_000);
        assert_eq!(fine.status, CheckStatus::Ok);
    }

    #[test]
    fn deep_checks_pass_on_fresh_home_without_creating_db() {
        let dir = TempDir::new("fresh-deep");
        let fresh_home = dir.path().join("fresh");
        let run = fresh_home.join("run");
        let logs = fresh_home.join("logs");
        let socket = run.join("appd.sock");
        let db = fresh_home.join("app.db");
        let engine = dir.path().join("agentcore");
        fs::write(&engine, "#!/bin/sh\n").unwrap();
        fs::set_permissions(&engine, fs::Permissions::from_mode(0o755)).unwrap();

        let report = collect_doctor(
            &fresh_home,
            &run,
            &logs,
            &socket,
            &db,
            &engine,
            false,
            None,
            &dir.path().join("missing-helper"),
            None,
        );

        assert!(report.healthy, "{report:?}");
        let names: Vec<&str> = report.checks.iter().map(|c| c.name).collect();
        assert_eq!(
            names,
            [
                "home_dir",
                "socket",
                "core_loop",
                "database",
                "delivery_outbox",
                "engine",
                "helper",
                "login_item",
                "logs",
                "prompt_cache",
                "skills",
                "connectors",
                "workspaces",
                "routines",
                "exports_perms",
            ]
        );
        for name in ["connectors", "workspaces", "routines", "exports_perms"] {
            let check = report.checks.iter().find(|c| c.name == name).unwrap();
            assert_eq!(check.status, CheckStatus::Ok, "{name}: {}", check.detail);
            assert!(
                check.detail.contains("not created yet"),
                "{name}: {}",
                check.detail
            );
        }
        assert!(
            !fresh_home.exists(),
            "doctor must never create home directory"
        );
        assert!(!db.exists(), "doctor must never create app.db");
    }

    #[test]
    fn connectors_check_flags_missing_stdio_binary_without_leaking_args_or_env() {
        let dir = TempDir::new("connectors-check");
        let bin_dir = dir.path().join("bin");
        fs::create_dir(&bin_dir).unwrap();

        let good_bin = bin_dir.join("ok-mcp");
        fs::write(&good_bin, "#!/bin/sh\n").unwrap();
        fs::set_permissions(&good_bin, fs::Permissions::from_mode(0o755)).unwrap();

        let nonexec_bin = bin_dir.join("nonexec-mcp");
        fs::write(&nonexec_bin, "#!/bin/sh\n").unwrap();
        fs::set_permissions(&nonexec_bin, fs::Permissions::from_mode(0o644)).unwrap();

        let db = dir.path().join("app.db");
        let secret_arg = ["arg", "secret", "tok", "9101"].join("-");
        let secret_env = ["env", "secret", "tok", "9102"].join("-");
        let secret_hdr = ["hdr", "secret", "tok", "9103"].join("-");
        let secret_raw = ["raw", "secret", "tok", "9104"].join("-");

        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(
            "CREATE TABLE connectors(bot TEXT NOT NULL, name TEXT NOT NULL, connector TEXT NOT NULL, PRIMARY KEY(bot, name));",
        )
        .unwrap();

        let mut env_map = BTreeMap::new();
        env_map.insert("API_TOKEN".to_owned(), secret_env.clone());
        let mut hdr_map = BTreeMap::new();
        hdr_map.insert("Authorization".to_owned(), format!("Bearer {secret_hdr}"));

        let good_explicit = Connector {
            name: "good_explicit".to_owned(),
            enabled: true,
            transport: Transport::Stdio {
                command: good_bin.to_string_lossy().into_owned(),
                args: vec!["--token".to_owned(), secret_arg.clone()],
                env: env_map.clone(),
            },
            oauth: false,
            client_id: None,
            signed_in: None,
            tool_filter: None,
        };
        let good_bare = Connector {
            name: "good_bare".to_owned(),
            enabled: true,
            transport: Transport::Stdio {
                command: "ok-mcp".to_owned(),
                args: Vec::new(),
                env: BTreeMap::new(),
            },
            oauth: false,
            client_id: None,
            signed_in: None,
            tool_filter: None,
        };
        let http_conn = Connector {
            name: "remote_http".to_owned(),
            enabled: true,
            transport: Transport::Http {
                url: "https://example.invalid/mcp".to_owned(),
                headers: hdr_map,
            },
            oauth: false,
            client_id: None,
            signed_in: None,
            tool_filter: None,
        };
        let disabled_bad = Connector {
            name: "disabled_bad".to_owned(),
            enabled: false,
            transport: Transport::Stdio {
                command: "/no/such/disabled-binary".to_owned(),
                args: Vec::new(),
                env: BTreeMap::new(),
            },
            oauth: false,
            client_id: None,
            signed_in: None,
            tool_filter: None,
        };

        for c in [&good_explicit, &good_bare, &http_conn, &disabled_bad] {
            conn.execute(
                "INSERT INTO connectors(bot, name, connector) VALUES ('b1', ?1, ?2)",
                params![&c.name, serde_json::to_string(c).unwrap()],
            )
            .unwrap();
        }

        let ok = check_connectors(&db, Some(bin_dir.as_os_str()));
        assert_eq!(ok.status, CheckStatus::Ok, "{}", ok.detail);
        assert!(
            ok.detail.contains("2 enabled stdio connectors"),
            "{}",
            ok.detail
        );

        let missing_stdio = Connector {
            name: "broken_missing".to_owned(),
            enabled: true,
            transport: Transport::Stdio {
                command: "no-such-mcp-server".to_owned(),
                args: vec!["--key".to_owned(), secret_arg.clone()],
                env: env_map,
            },
            oauth: false,
            client_id: None,
            signed_in: None,
            tool_filter: None,
        };
        let nonexec_stdio = Connector {
            name: "broken_nonexec".to_owned(),
            enabled: true,
            transport: Transport::Stdio {
                command: nonexec_bin.to_string_lossy().into_owned(),
                args: Vec::new(),
                env: BTreeMap::new(),
            },
            oauth: false,
            client_id: None,
            signed_in: None,
            tool_filter: None,
        };
        for c in [&missing_stdio, &nonexec_stdio] {
            conn.execute(
                "INSERT INTO connectors(bot, name, connector) VALUES ('b1', ?1, ?2)",
                params![&c.name, serde_json::to_string(c).unwrap()],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO connectors(bot, name, connector) VALUES ('b1', 'bad_json', ?1)",
            params![format!("{{\"broken\": \"{secret_raw}\"")],
        )
        .unwrap();
        drop(conn);

        let warn = check_connectors(&db, Some(bin_dir.as_os_str()));
        assert_eq!(warn.status, CheckStatus::Warn, "{}", warn.detail);
        assert!(warn.detail.contains("broken_missing"), "{}", warn.detail);
        assert!(
            warn.detail.contains("no-such-mcp-server"),
            "{}",
            warn.detail
        );
        assert!(warn.detail.contains("broken_nonexec"), "{}", warn.detail);
        assert!(warn.detail.contains("bad_json"), "{}", warn.detail);
        assert!(!warn.detail.contains("disabled_bad"), "{}", warn.detail);
        assert!(!warn.detail.contains(&secret_arg), "{}", warn.detail);
        assert!(!warn.detail.contains(&secret_env), "{}", warn.detail);
        assert!(!warn.detail.contains(&secret_hdr), "{}", warn.detail);
        assert!(!warn.detail.contains(&secret_raw), "{}", warn.detail);
    }

    #[test]
    fn workspaces_check_flags_missing_and_non_directory_folders() {
        let dir = TempDir::new("workspaces-check");
        let home = dir.path().join("home");
        let bots_root = home.join("bots");
        fs::create_dir_all(bots_root.join("b1")).unwrap();
        let good_project_dir = dir.path().join("proj-alpha");
        fs::create_dir(&good_project_dir).unwrap();

        let db = home.join("app.db");
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(
            "CREATE TABLE projects(id TEXT PRIMARY KEY, project TEXT NOT NULL, lead TEXT);
             CREATE TABLE bots(id TEXT PRIMARY KEY, name TEXT NOT NULL, created_at INTEGER NOT NULL, project TEXT);",
        )
        .unwrap();

        let good_proj = Project {
            id: Some("p1".to_owned()),
            name: "Alpha".to_owned(),
            folder: good_project_dir.to_string_lossy().into_owned(),
            bots: Vec::new(),
            lead: None,
            instructions: String::new(),
            hosts: Vec::new(),
            connector: None,
            workplace: None,
            connector_error: None,
        };
        conn.execute(
            "INSERT INTO projects(id, project, lead) VALUES ('p1', ?1, NULL)",
            params![serde_json::to_string(&good_proj).unwrap()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO bots(id, name, created_at, project) VALUES ('b1', 'Ada', 1, 'p1')",
            [],
        )
        .unwrap();

        let ok = check_workspaces(&db, &home);
        assert_eq!(ok.status, CheckStatus::Ok, "{}", ok.detail);
        assert!(ok.detail.contains("2 folders ok"), "{}", ok.detail);

        // Bot with missing dir, bot whose path is a regular file, and projects with missing/file folders.
        let file_not_dir = bots_root.join("b3");
        fs::write(&file_not_dir, "not a dir").unwrap();
        let proj_file = dir.path().join("proj-gamma-file");
        fs::write(&proj_file, "not a dir").unwrap();
        let missing_proj_dir = dir.path().join("proj-beta-missing");

        let missing_proj = Project {
            id: Some("p2".to_owned()),
            name: "Beta".to_owned(),
            folder: missing_proj_dir.to_string_lossy().into_owned(),
            bots: Vec::new(),
            lead: None,
            instructions: String::new(),
            hosts: Vec::new(),
            connector: None,
            workplace: None,
            connector_error: None,
        };
        let file_proj = Project {
            id: Some("p3".to_owned()),
            name: "Gamma".to_owned(),
            folder: proj_file.to_string_lossy().into_owned(),
            bots: Vec::new(),
            lead: None,
            instructions: String::new(),
            hosts: Vec::new(),
            connector: None,
            workplace: None,
            connector_error: None,
        };
        conn.execute(
            "INSERT INTO projects(id, project, lead) VALUES ('p2', ?1, NULL)",
            params![serde_json::to_string(&missing_proj).unwrap()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO projects(id, project, lead) VALUES ('p3', ?1, NULL)",
            params![serde_json::to_string(&file_proj).unwrap()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO bots(id, name, created_at, project) VALUES ('b2', 'Bo', 2, 'p2')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO bots(id, name, created_at, project) VALUES ('b3', 'Cy', 3, NULL)",
            [],
        )
        .unwrap();
        drop(conn);

        let warn = check_workspaces(&db, &home);
        assert_eq!(warn.status, CheckStatus::Warn, "{}", warn.detail);
        assert!(warn.detail.contains("Bo"), "{}", warn.detail);
        assert!(warn.detail.contains("Cy"), "{}", warn.detail);
        assert!(warn.detail.contains("Beta"), "{}", warn.detail);
        assert!(warn.detail.contains("Gamma"), "{}", warn.detail);
        assert!(
            warn.detail
                .contains(&missing_proj_dir.display().to_string()),
            "{}",
            warn.detail
        );
        assert!(!warn.detail.contains("Alpha"), "{}", warn.detail);
    }

    #[test]
    fn routines_check_flags_stalled_enabled_routines_without_leaking_prompts_or_errors() {
        let dir = TempDir::new("routines-check");
        let db = dir.path().join("app.db");
        let secret_prompt = ["prompt", "secret", "val", "8801"].join("-");
        let secret_err = ["err", "secret", "val", "8802"].join("-");
        let secret_hook = ["hook", "secret", "val", "8803"].join("-");
        let secret_bad_row = ["raw", "routine", "val", "8804"].join("-");

        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(
            "CREATE TABLE routines(bot TEXT NOT NULL, id TEXT NOT NULL, routine TEXT NOT NULL, PRIMARY KEY(bot, id));
             CREATE TABLE routine_runs(seq INTEGER PRIMARY KEY AUTOINCREMENT, bot TEXT NOT NULL, routine TEXT NOT NULL, run TEXT NOT NULL);",
        )
        .unwrap();

        let make_run = |at_ms: u64, outcome: RunOutcome, err: Option<String>| RoutineRun {
            at_ms,
            outcome,
            run_id: None,
            ended_at_ms: None,
            error: err,
            reason: None,
            detail: None,
            by: None,
            tokens: None,
            structured_output: None,
            missed_count: None,
            first_missed_at_ms: None,
            diff: None,
            due_at_ms: None,
        };
        let insert_routine = |id: &str, name: &str, enabled: bool, prompt: &str| {
            let r = Routine {
                id: Some(id.to_owned()),
                name: name.to_owned(),
                prompt: prompt.to_owned(),
                enabled,
                hook_token: Some(secret_hook.clone()),
                ..Routine::default()
            };
            conn.execute(
                "INSERT INTO routines(bot, id, routine) VALUES ('b1', ?1, ?2)",
                params![id, serde_json::to_string(&r).unwrap()],
            )
            .unwrap();
        };
        let insert_run = |routine_id: &str, run: &RoutineRun| {
            conn.execute(
                "INSERT INTO routine_runs(bot, routine, run) VALUES ('b1', ?1, ?2)",
                params![routine_id, serde_json::to_string(run).unwrap()],
            )
            .unwrap();
        };

        // Below threshold (2 consecutive failures) -> OK.
        insert_routine("r_ok", "Healthy check", true, "status");
        insert_run("r_ok", &make_run(1, RunOutcome::Failed, None));
        insert_run("r_ok", &make_run(2, RunOutcome::Failed, None));

        // Previously failed 3 times, then succeeded -> OK.
        insert_routine("r_rec", "Recovered check", true, "status");
        for at in 1..=3 {
            insert_run("r_rec", &make_run(at, RunOutcome::Failed, None));
        }
        insert_run("r_rec", &make_run(4, RunOutcome::Sent, None));

        // Disabled routine with 4 consecutive failures -> OK (ignored).
        insert_routine("r_off", "Disabled check", false, "status");
        for at in 1..=4 {
            insert_run("r_off", &make_run(at, RunOutcome::Failed, None));
        }

        let ok = check_routines(&db);
        assert_eq!(ok.status, CheckStatus::Ok, "{}", ok.detail);
        assert!(ok.detail.contains("2 enabled routines ok"), "{}", ok.detail);

        // Stalled enabled routine: Sent, Failed, Skipped, Failed, Missed, Failed -> 3 consecutive failures.
        insert_routine("r_bad", "Nightly sync", true, &secret_prompt);
        insert_run("r_bad", &make_run(10, RunOutcome::Sent, None));
        insert_run(
            "r_bad",
            &make_run(20, RunOutcome::Failed, Some(secret_err.clone())),
        );
        insert_run("r_bad", &make_run(30, RunOutcome::Skipped, None));
        insert_run(
            "r_bad",
            &make_run(40, RunOutcome::Failed, Some(secret_err.clone())),
        );
        insert_run("r_bad", &make_run(50, RunOutcome::Missed, None));
        insert_run(
            "r_bad",
            &make_run(60, RunOutcome::Failed, Some(secret_err.clone())),
        );

        // Malformed row should warn without leaking raw JSON.
        conn.execute(
            "INSERT INTO routines(bot, id, routine) VALUES ('b1', 'r_malformed', ?1)",
            params![format!("{{\"prompt\":\"{secret_bad_row}\"")],
        )
        .unwrap();
        drop(conn);

        let warn = check_routines(&db);
        assert_eq!(warn.status, CheckStatus::Warn, "{}", warn.detail);
        assert!(warn.detail.contains("Nightly sync"), "{}", warn.detail);
        assert!(
            warn.detail.contains("3 consecutive failures"),
            "{}",
            warn.detail
        );
        assert!(warn.detail.contains("r_malformed"), "{}", warn.detail);
        assert!(!warn.detail.contains("Healthy check"), "{}", warn.detail);
        assert!(!warn.detail.contains("Recovered check"), "{}", warn.detail);
        assert!(!warn.detail.contains("Disabled check"), "{}", warn.detail);
        assert!(!warn.detail.contains(&secret_prompt), "{}", warn.detail);
        assert!(!warn.detail.contains(&secret_err), "{}", warn.detail);
        assert!(!warn.detail.contains(&secret_hook), "{}", warn.detail);
        assert!(!warn.detail.contains(&secret_bad_row), "{}", warn.detail);
    }

    #[test]
    fn exports_perms_check_flags_open_modes_and_ignores_symlinks() {
        let dir = TempDir::new("exports-perms");
        let home = dir.path().join("home");
        fs::create_dir(&home).unwrap();

        // Missing exports/ passes cleanly.
        let missing = check_exports_perms(&home);
        assert_eq!(missing.status, CheckStatus::Ok, "{}", missing.detail);
        assert!(
            missing.detail.contains("not created yet"),
            "{}",
            missing.detail
        );

        let exports = home.join("exports");
        fs::create_dir(&exports).unwrap();
        fs::set_permissions(&exports, fs::Permissions::from_mode(0o700)).unwrap();

        let good_file = exports.join("good.batebot");
        fs::write(&good_file, "{}").unwrap();
        fs::set_permissions(&good_file, fs::Permissions::from_mode(0o600)).unwrap();

        // Symlink inside exports/ pointing to a world-readable outside file must be ignored.
        let outside = dir.path().join("outside.txt");
        fs::write(&outside, "outside").unwrap();
        fs::set_permissions(&outside, fs::Permissions::from_mode(0o644)).unwrap();
        std::os::unix::fs::symlink(&outside, exports.join("link.md")).unwrap();

        let ok = check_exports_perms(&home);
        assert_eq!(ok.status, CheckStatus::Ok, "{}", ok.detail);
        assert!(ok.detail.contains("0700"), "{}", ok.detail);

        // A 0644 regular file inside exports/ triggers Warn with filename + octal mode.
        let open_file = exports.join("chat-export.md");
        fs::write(&open_file, "# chat").unwrap();
        fs::set_permissions(&open_file, fs::Permissions::from_mode(0o644)).unwrap();

        let warn_file = check_exports_perms(&home);
        assert_eq!(warn_file.status, CheckStatus::Warn, "{}", warn_file.detail);
        assert!(
            warn_file.detail.contains("chat-export.md"),
            "{}",
            warn_file.detail
        );
        assert!(warn_file.detail.contains("0644"), "{}", warn_file.detail);
        assert!(
            !warn_file.detail.contains("good.batebot"),
            "{}",
            warn_file.detail
        );
        assert!(
            !warn_file.detail.contains("link.md"),
            "{}",
            warn_file.detail
        );

        // Tightening file to 0600 and loosening exports/ dir to 0755 warns on the directory mode.
        fs::set_permissions(&open_file, fs::Permissions::from_mode(0o600)).unwrap();
        fs::set_permissions(&exports, fs::Permissions::from_mode(0o755)).unwrap();
        let warn_dir = check_exports_perms(&home);
        assert_eq!(warn_dir.status, CheckStatus::Warn, "{}", warn_dir.detail);
        assert!(warn_dir.detail.contains("0755"), "{}", warn_dir.detail);

        // Replacing exports/ itself with a symlink warns without following it.
        fs::remove_dir_all(&exports).unwrap();
        let target_dir = dir.path().join("real-exports");
        fs::create_dir(&target_dir).unwrap();
        fs::set_permissions(&target_dir, fs::Permissions::from_mode(0o700)).unwrap();
        std::os::unix::fs::symlink(&target_dir, &exports).unwrap();
        let warn_sym = check_exports_perms(&home);
        assert_eq!(warn_sym.status, CheckStatus::Warn, "{}", warn_sym.detail);
        assert!(warn_sym.detail.contains("symlink"), "{}", warn_sym.detail);
    }

    #[test]
    fn login_item_check_maps_diagnosis_states_and_skips_custom_home() {
        let skipped = check_login_item(None);
        assert_eq!(skipped.name, "login_item");
        assert_eq!(skipped.status, CheckStatus::Ok);
        assert!(
            skipped.detail.contains("custom APPD_HOME"),
            "{}",
            skipped.detail
        );

        let ok_diag = login_item::Diagnosis {
            label: "com.oursnever.bate.appd".into(),
            custom_id: false,
            in_applications: Some(true),
            status: "enabled",
            launchd_state: "running",
            marker_build: Some("abc".into()),
            bundle_build: Some("abc".into()),
            build_matches: Some(true),
            hint: "Login item is enabled and running.".into(),
        };
        let ok = check_login_item(Some(&ok_diag));
        assert_eq!(ok.status, CheckStatus::Ok, "{}", ok.detail);
        assert!(ok.detail.contains("status=enabled"), "{}", ok.detail);
        assert!(ok.detail.contains("launchd=running"), "{}", ok.detail);

        let mut approval_diag = ok_diag.clone();
        approval_diag.status = "requires_approval";
        approval_diag.hint = "Switch on Bate in System Settings.".into();
        let approval = check_login_item(Some(&approval_diag));
        assert_eq!(approval.status, CheckStatus::Warn, "{}", approval.detail);
        assert!(
            approval.detail.contains("System Settings"),
            "{}",
            approval.detail
        );

        let mut drift_diag = ok_diag.clone();
        drift_diag.build_matches = Some(false);
        drift_diag.hint = "Build mismatch.".into();
        let drift = check_login_item(Some(&drift_diag));
        assert_eq!(drift.status, CheckStatus::Warn, "{}", drift.detail);

        let mut outside_diag = ok_diag.clone();
        outside_diag.in_applications = Some(false);
        let outside = check_login_item(Some(&outside_diag));
        assert_eq!(outside.status, CheckStatus::Warn, "{}", outside.detail);

        let mut spawn_diag = ok_diag;
        spawn_diag.launchd_state = "spawn_failed";
        let spawn = check_login_item(Some(&spawn_diag));
        assert_eq!(spawn.status, CheckStatus::Warn, "{}", spawn.detail);
    }
}
