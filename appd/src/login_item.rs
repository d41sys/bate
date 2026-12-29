//! The service as a login item of `Bate.app`, through macOS's `SMAppService`: the app carries the
//! job description in `Contents/Library/LaunchAgents/`, and macOS runs the app's own `appd` from
//! it at login and after a crash. Nothing is written to `~/Library/LaunchAgents`, so the service
//! shows in System Settings under the app's name, and replacing the app replaces the service.
//! A service run from a build folder keeps `launch.rs`.

use std::fs;
use std::io;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::{launch, paths, sys};

/// The login item's label: `launch::BASE_LABEL`, which names its job description,
/// `<label>.plist`, in `Contents/Library/LaunchAgents`. A debug build takes another from
/// `$BATE_LOGIN_ITEM_ID`, so that a trial of the real thing can use an app of its own.
fn id() -> String {
    #[cfg(debug_assertions)]
    if let Some(id) = std::env::var_os("BATE_LOGIN_ITEM_ID").filter(|i| !i.is_empty()) {
        return id.to_string_lossy().into_owned();
    }
    launch::BASE_LABEL.to_owned()
}

/// Whether `$BATE_LOGIN_ITEM_FAKE` is set (debug builds only, for tests).
pub fn is_fake() -> bool {
    #[cfg(debug_assertions)]
    {
        fake().is_some()
    }
    #[cfg(not(debug_assertions))]
    {
        false
    }
}

/// Whether `$BATE_LOGIN_ITEM_ID` names an id of its own (debug builds).
pub fn custom_id() -> bool {
    id() != launch::BASE_LABEL
}

fn plist() -> String {
    format!("{}.plist", id())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Status {
    NotRegistered,
    Enabled,
    RequiresApproval,
    NotFound,
}

impl Status {
    fn as_str(self) -> &'static str {
        match self {
            Self::NotRegistered => "not_registered",
            Self::Enabled => "enabled",
            Self::RequiresApproval => "requires_approval",
            Self::NotFound => "not_found",
        }
    }
}

/// Structured, read-only diagnostic snapshot of Bate's `SMAppService` login item and launchd job.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Diagnosis {
    pub label: String,
    pub custom_id: bool,
    pub in_applications: Option<bool>,
    pub status: &'static str,
    pub launchd_state: &'static str,
    pub marker_build: Option<String>,
    pub bundle_build: Option<String>,
    pub build_matches: Option<bool>,
    pub hint: String,
}

fn launchd_state(seen: Option<bool>) -> &'static str {
    match seen {
        Some(true) => "running",
        Some(false) => "spawn_failed",
        None => "unknown",
    }
}

fn diagnose_from(
    label: String,
    custom_id: bool,
    in_applications: Option<bool>,
    status: Status,
    seen: Option<bool>,
    marker_build: Option<String>,
    bundle_build: Option<String>,
) -> Diagnosis {
    let build_matches = marker_build
        .as_deref()
        .zip(bundle_build.as_deref())
        .map(|(marker, bundle)| marker == bundle);
    let hint = if in_applications == Some(false) {
        "Move Bate.app to /Applications or ~/Applications and open Bate again so macOS can start its login item.".to_owned()
    } else {
        match status {
            Status::RequiresApproval => {
                "Switch on Bate in System Settings > General > Login Items & Extensions, then open Bate again.".to_owned()
            }
            Status::NotFound => format!(
                "Login item plist {label}.plist was not found in Bate.app/Contents/Library/LaunchAgents; reinstall Bate.app and open it again."
            ),
            Status::NotRegistered => {
                "Login item is not registered yet; open Bate or run `appd launch` to register and start the service.".to_owned()
            }
            Status::Enabled => match (seen, build_matches) {
                (Some(false), Some(false)) => {
                    "launchd failed to start the service and the installed Bate.app build differs from the last registered build; reopen Bate or run `appd launch` to re-register.".to_owned()
                }
                (Some(false), _) => {
                    "launchd reported spawn failed for the login item; reopen Bate or run `appd launch` to re-register, or toggle Bate off and on in System Settings > General > Login Items & Extensions.".to_owned()
                }
                (_, Some(false)) => {
                    "The installed Bate.app build differs from the last registered login item marker; reopen Bate or run `appd launch` to re-register the updated build.".to_owned()
                }
                (Some(true), _) => "Login item is enabled and running.".to_owned(),
                (None, _) => {
                    "Login item is enabled; launchd state could not be confirmed (open Bate or run `appd launch` if the service is not running).".to_owned()
                }
            },
        }
    };
    Diagnosis {
        label,
        custom_id,
        in_applications,
        status: status.as_str(),
        launchd_state: launchd_state(seen),
        marker_build,
        bundle_build,
        build_matches,
        hint,
    }
}

/// Inspects the login item, launchd state, and build marker without modifying registration state
/// or opening System Settings.
pub fn diagnose(app: Option<&Path>) -> Diagnosis {
    let label = id();
    let custom_id = label != launch::BASE_LABEL;
    let in_applications = app.map(paths::in_applications);
    let status = status();
    let seen = seen();
    let marker_build = fs::read_to_string(paths::run_dir().join("login-item"))
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let bundle_build = app.and_then(|p| build_of(p).ok());
    diagnose_from(
        label,
        custom_id,
        in_applications,
        status,
        seen,
        marker_build,
        bundle_build,
    )
}

const APPROVAL: &str = "requires approval: switch on Bate in System Settings > General > Login Items & Extensions, then open Bate again";

/// How many times a registration is tried before it is called failed, how long macOS is given
/// to start the service after each, and the pause before registering again.
const TRIES: u32 = 6;
const START: Duration = Duration::from_secs(10);
const PAUSE: Duration = Duration::from_secs(3);
/// Bounded waits for `login-item.lock` (another `appd launch`) and `appd.lock` (an outgoing
/// `appd` still releasing its lock before launchd spawns the replacement).
const LOGIN_ITEM_LOCK_WAIT: Duration = Duration::from_secs(30);
const APP_LOCK_WAIT: Duration = Duration::from_secs(5);
const LOCK_POLL: Duration = Duration::from_millis(50);

/// Waits up to `timeout` for `path`'s advisory lock to become available, polling at `poll`
/// intervals. Returns `Ok(Some(file))` holding the lock once acquired, or `Ok(None)` if it
/// stayed held past `timeout`.
pub(crate) fn wait_for_lock(
    path: &Path,
    timeout: Duration,
    poll: Duration,
) -> io::Result<Option<fs::File>> {
    wait_for_lock_with(path, timeout, poll, || {})
}

fn wait_for_lock_with(
    path: &Path,
    timeout: Duration,
    poll: Duration,
    mut on_contended: impl FnMut(),
) -> io::Result<Option<fs::File>> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(lock) = sys::try_lock(path)? {
            return Ok(Some(lock));
        }
        on_contended();
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return Ok(None);
        };
        if remaining.is_zero() {
            return Ok(None);
        }
        std::thread::sleep(poll.min(remaining));
    }
}

/// Waits up to `timeout` for `path`'s advisory lock to become free (briefly taking and
/// immediately releasing it). Returns `Ok(true)` once free, `Ok(false)` on timeout.
pub(crate) fn wait_for_lock_free(
    path: &Path,
    timeout: Duration,
    poll: Duration,
) -> io::Result<bool> {
    Ok(wait_for_lock(path, timeout, poll)?.is_some())
}

/// `appd launch` from `app`: registers its service, and says where that stands: `enabled`, or
/// `requires approval: …`, in which case the pane where the user gives it opens (once). A service
/// registered for this very build is left alone.
///
/// macOS cannot start the login item of an app that changed (an update replaces the whole app)
/// until it is registered again, and goes on calling it `enabled`. On builds without an Apple
/// Team ID (both ad-hoc and self-signed `Bate Dev`, #167), `backgroundtaskmanagementd` pins the
/// job's Lightweight Code Requirement (`LWCR` in `launchctl print`) to the binary's exact
/// `cdhash`. The first registration after a change reuses that record, refuses the new program
/// its start under it ("Launch Constraint Violation", with a crash report), and has made a new
/// record by the time the registration is made again, which then takes. Taking the old job out
/// of launchd first, and waiting until it is gone, changes nothing. Nor does asking again
/// sooner: six registrations three seconds apart were all refused, and launchd's own later tries
/// of the job left behind all failed (exit 78), so the wait in `started` is part of what works.
/// So the build is remembered in `run/login-item`, a registration is followed by a look at
/// whether launchd really started the service, and it is made again if not.
pub fn start(app: &Path) -> io::Result<String> {
    if !paths::in_applications(app) {
        return Err(io::Error::other(format!(
            "macOS starts a bundle's service only from /Applications or ~/Applications; move {} there and open it again",
            app.display()
        )));
    }
    sys::create_private_dir(&paths::run_dir())?;
    // One registration at a time: the window and an update may both ask. Wait boundedly for an
    // active `appd launch` to finish so we re-check the real status instead of dropping approval
    // notes or errors while the other registration is still running.
    let login_lock = paths::run_dir().join("login-item.lock");
    let Some(_lock) = wait_for_lock(&login_lock, LOGIN_ITEM_LOCK_WAIT, LOCK_POLL)? else {
        return match status() {
            Status::Enabled if seen() != Some(false) => Ok("enabled".into()),
            Status::RequiresApproval => Ok(APPROVAL.into()),
            _ => Err(io::Error::other(
                "another login item registration is still in progress and the service is not running yet; open Bate again",
            )),
        };
    };
    let build = build_of(app)?;
    let marker = paths::run_dir().join("login-item");
    let known = fs::read_to_string(&marker).is_ok_and(|seen| seen == build);
    if known {
        match status() {
            // Enabled, yet refused its start or exited cleanly (not running): only a new
            // registration recovers it under `KeepAlive { SuccessfulExit: false }`.
            Status::Enabled if seen() != Some(false) => return Ok("enabled".into()),
            Status::Enabled => {}
            Status::RequiresApproval => return Ok(APPROVAL.into()),
            Status::NotRegistered | Status::NotFound => {}
        }
    }
    // Refresh LaunchServices's view of the replaced bundle (and its per-build CFBundleVersion)
    // before re-registering the login item (#167).
    refresh_launch_services(app);
    for _ in 0..TRIES {
        let _ = unregister();
        pause(PAUSE);
        // Wait boundedly for an exiting `appd` to release `run/appd.lock` before launchd starts
        // the replacement; otherwise the new `appd` would see the lock held and exit 0 (#167).
        if !wait_for_lock_free(&paths::lock(), APP_LOCK_WAIT, LOCK_POLL)? {
            sys::log!("appd.lock is still held before registering login item; continuing");
        }
        register()?;
        match status() {
            Status::Enabled if started() => {
                proto::dir::Dir::open(&paths::run_dir())?.put(
                    "login-item",
                    build.as_bytes(),
                    Some(0o600),
                )?;
                return Ok("enabled".into());
            }
            Status::Enabled => {}
            Status::RequiresApproval => {
                open_settings();
                proto::dir::Dir::open(&paths::run_dir())?.put(
                    "login-item",
                    build.as_bytes(),
                    Some(0o600),
                )?;
                return Ok(APPROVAL.into());
            }
            other => {
                return Err(io::Error::other(format!(
                    "macOS did not take the service ({other:?}): is {} in {}/Contents/Library/LaunchAgents?",
                    plist(),
                    app.display()
                )));
            }
        }
    }
    Err(io::Error::other(
        "macOS took the service but did not start it; open Bate again, or switch Bate off and on in System Settings > General > Login Items & Extensions",
    ))
}

/// Waits for launchd to start the service: `true` only once it is actually running.
fn started() -> bool {
    #[cfg(debug_assertions)]
    if let Some(dir) = fake() {
        return fake_started(&dir);
    }
    let deadline = Instant::now() + START;
    while Instant::now() < deadline {
        if seen() == Some(true) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    false
}

/// What launchd says of the service now: started, refused its start, or neither.
fn seen() -> Option<bool> {
    #[cfg(debug_assertions)]
    if fake().is_some() {
        return None;
    }
    let child = {
        let _spawning = sys::SPAWN.lock().unwrap_or_else(|e| e.into_inner());
        Command::new("/bin/launchctl")
            .args(["print", &format!("{}/{}", launch::domain(), id())])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?
    };
    let print = child.wait_with_output().ok()?;
    judged(&String::from_utf8_lossy(&print.stdout))
}

fn judged(print: &str) -> Option<bool> {
    if print
        .lines()
        .map(str::trim)
        .any(|line| line == "state = running")
    {
        return Some(true);
    }
    let failed_or_exited = print.contains("job state = spawn failed")
        || print.contains("OS_REASON_CODESIGNING")
        || print.contains("Launch Constraint Violation")
        || print.lines().map(str::trim).any(|line| {
            line == "last exit code = 0"
                || line == "last exit code = 78"
                || line.starts_with("last exit code = 78:")
        });
    if failed_or_exited { Some(false) } else { None }
}

fn pause(time: Duration) {
    #[cfg(debug_assertions)]
    if fake().is_some() {
        return;
    }
    std::thread::sleep(time);
}

const LSREGISTER: &str = "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister";

fn refresh_launch_services(app: &Path) {
    #[cfg(debug_assertions)]
    if fake().is_some() {
        return;
    }
    let child = {
        let _spawning = sys::SPAWN.lock().unwrap_or_else(|e| e.into_inner());
        Command::new(LSREGISTER)
            .arg("-f")
            .arg(app)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
    };
    if let Ok(mut child) = child {
        let _ = child.wait();
    }
}

/// The build of `app`: the SHA-256 of its service program.
fn build_of(app: &Path) -> io::Result<String> {
    let appd = fs::read(app.join("Contents/MacOS/appd"))?;
    let sha = ring::digest::digest(&ring::digest::SHA256, &appd);
    Ok(sha.as_ref().iter().map(|b| format!("{b:02x}")).collect())
}

/// `appd unregister` from a bundle: the service stops and is no longer started at login.
pub fn stop() -> io::Result<bool> {
    let was = status() != Status::NotRegistered;
    unregister()?;
    Ok(was)
}

/// The fake a debug build uses when `$BATE_LOGIN_ITEM_FAKE` names a folder: tests must not
/// register a real service. `status` there is its state, `needs_approval` makes `register` end
/// in approval, and `calls` records what was asked.
#[cfg(debug_assertions)]
fn fake() -> Option<std::path::PathBuf> {
    std::env::var_os("BATE_LOGIN_ITEM_FAKE").map(Into::into)
}

/// The fake's `spawn_fails` holds how many looks at the service still find it not started.
#[cfg(debug_assertions)]
fn fake_started(dir: &Path) -> bool {
    let left = fs::read_to_string(dir.join("spawn_fails"))
        .ok()
        .and_then(|n| n.trim().parse::<u32>().ok())
        .unwrap_or(0);
    let _ = fs::write(dir.join("spawn_fails"), left.saturating_sub(1).to_string());
    left == 0
}

#[cfg(debug_assertions)]
fn fake_call(dir: &Path, what: &str) {
    use std::io::Write;
    let calls = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("calls"));
    let _ = calls.and_then(|mut f| writeln!(f, "{what}"));
}

fn status() -> Status {
    #[cfg(debug_assertions)]
    if let Some(dir) = fake() {
        return match fs::read_to_string(dir.join("status")).as_deref() {
            Ok("enabled") => Status::Enabled,
            Ok("requires_approval") => Status::RequiresApproval,
            Ok("not_found") => Status::NotFound,
            _ => Status::NotRegistered,
        };
    }
    // SAFETY: the calls are plain Objective-C messages on a class and an object it returns.
    let status = unsafe { service().status() };
    match status {
        SMAppServiceStatus::Enabled => Status::Enabled,
        SMAppServiceStatus::RequiresApproval => Status::RequiresApproval,
        SMAppServiceStatus::NotFound => Status::NotFound,
        _ => Status::NotRegistered,
    }
}

fn register() -> io::Result<()> {
    #[cfg(debug_assertions)]
    if let Some(dir) = fake() {
        fake_call(&dir, "register");
        let approval = dir.join("needs_approval").exists();
        let state = if approval {
            "requires_approval"
        } else {
            "enabled"
        };
        return fs::write(dir.join("status"), state);
    }
    // An agent that `appd launch` put in ~/Library/LaunchAgents before has the same label. (Only
    // that one: `launch::remove` also boots out whatever launchd has under the label, which is
    // this login item when it is already registered.)
    if !custom_id() && launch::plist_path().exists() {
        launch::remove()?;
    }
    // SAFETY: as in `status`.
    unsafe { service().registerAndReturnError() }.map_err(|e| io::Error::other(e.to_string()))
}

fn unregister() -> io::Result<()> {
    #[cfg(debug_assertions)]
    if let Some(dir) = fake() {
        fake_call(&dir, "unregister");
        return fs::write(dir.join("status"), "not_registered");
    }
    // SAFETY: as in `status`.
    unsafe { service().unregisterAndReturnError() }.map_err(|e| io::Error::other(e.to_string()))
}

fn open_settings() {
    #[cfg(debug_assertions)]
    if let Some(dir) = fake() {
        return fake_call(&dir, "settings");
    }
    // SAFETY: as in `status`.
    unsafe { SMAppService::openSystemSettingsLoginItems() };
}

use objc2_foundation::NSString;
use objc2_service_management::{SMAppService, SMAppServiceStatus};

fn service() -> objc2::rc::Retained<SMAppService> {
    // SAFETY: a class method that takes a string.
    unsafe { SMAppService::agentServiceWithPlistName(&NSString::from_str(&plist())) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bundles_job_description_is_the_services_own() {
        let file = include_str!("../../window/bundle/com.oursnever.bate.appd.plist");
        assert!(file.contains(&format!(
            "<key>Label</key><string>{}</string>",
            launch::BASE_LABEL
        )));
        assert!(file.contains("<key>BundleProgram</key><string>Contents/MacOS/appd</string>"));
        // As in `launch.rs`: a clean exit stays stopped, any other one is restarted.
        assert!(file.contains("<dict><key>SuccessfulExit</key><false/></dict>"));
        // `appd update` starts a program that must outlive the service's exit (see `update.rs`).
        assert!(file.contains("<key>AbandonProcessGroup</key><true/>"));
        assert_eq!(plist(), format!("{}.plist", launch::BASE_LABEL));
    }

    #[test]
    fn the_bundles_info_plist_separates_the_short_version_from_the_per_build_version() {
        let info = include_str!("../../window/bundle/Info.plist");
        assert!(info.contains("<key>CFBundleShortVersionString</key><string>__VERSION__</string>"));
        assert!(info.contains("<key>CFBundleVersion</key><string>__BUILD__</string>"));
    }

    #[test]
    fn a_service_macos_refuses_to_start_is_told_from_one_that_runs_or_has_yet_to_start() {
        // The lines read, as `launchctl print` gave them during an install (#167).
        let print = |lines: [&str; 4]| lines.map(|line| format!("\t{line}\n")).concat();
        let running = [
            "state = running",
            "runs = 1",
            "last exit code = (never exited)",
            "job state = running",
        ];
        let starting = [
            "state = xpcproxy",
            "runs = 1",
            "last exit code = (never exited)",
            "job state = uninitialized",
        ];
        let killed = [
            "state = spawn scheduled",
            "runs = 1",
            "last exit reason = OS_REASON_CODESIGNING",
            "job state = spawn failed",
        ];
        let given_up = [
            "state = spawn scheduled",
            "runs = 4",
            "last exit code = 78: EX_CONFIG",
            "job state = spawn failed",
        ];
        assert_eq!(judged(&print(running)), Some(true));
        assert_eq!(judged(&print(starting)), None);
        assert_eq!(judged(&print(killed)), Some(false));
        assert_eq!(judged(&print(given_up)), Some(false));
        // No such job: taken out, or never registered.
        assert_eq!(judged("Bad request.\n"), None);
    }

    #[test]
    fn judged_requires_running_state_and_rejects_stopped_exit_zero_and_launch_failures() {
        let print = |lines: &[&str]| {
            lines
                .iter()
                .map(|line| format!("\t{line}\n"))
                .collect::<String>()
        };
        // A stopped job with `last exit code = 0` will NOT be restarted under
        // `KeepAlive { SuccessfulExit: false }`, so it must never report `Some(true)`.
        let exited_zero = print(&[
            "state = not running",
            "runs = 1",
            "last exit code = 0",
            "job state = exited",
        ]);
        assert_eq!(judged(&exited_zero), Some(false));

        // Running overrides an earlier clean exit.
        let running_after_zero = print(&[
            "state = running",
            "runs = 2",
            "last exit code = 0",
            "job state = running",
        ]);
        assert_eq!(judged(&running_after_zero), Some(true));

        // Codesigning, Launch Constraint Violation, and exit 78 all report failure even
        // without the `job state = spawn failed` line.
        assert_eq!(
            judged(&print(&[
                "state = spawn scheduled",
                "last exit reason = OS_REASON_CODESIGNING",
            ])),
            Some(false)
        );
        assert_eq!(
            judged(&print(&[
                "state = not running",
                "last exit reason = Launch Constraint Violation",
            ])),
            Some(false)
        );
        assert_eq!(
            judged(&print(&["state = not running", "last exit code = 78"])),
            Some(false)
        );
        assert_eq!(
            judged(&print(&[
                "state = spawn scheduled",
                "last exit code = 78: EX_CONFIG",
            ])),
            Some(false)
        );
    }

    #[test]
    fn wait_for_lock_succeeds_when_unlocked_or_released_and_times_out_when_held() {
        let dir = std::env::temp_dir().join(format!(
            "bate-login-item-lock-{}-{}",
            std::process::id(),
            sys::random_hex(4)
        ));
        fs::create_dir_all(&dir).unwrap();
        let lock_path = dir.join("test.lock");
        // A child another test is starting holds a copy of a lock let go here until it runs its
        // program: free is soon, not at once.
        let freed = Duration::from_secs(60);

        // Already unlocked: succeeds immediately and releases cleanly via `wait_for_lock_free`.
        assert!(wait_for_lock_free(&lock_path, Duration::ZERO, Duration::from_millis(1)).unwrap());
        assert!(wait_for_lock_free(&lock_path, freed, Duration::from_millis(1)).unwrap());

        // Held by another handle: times out cleanly without acquiring.
        let held = wait_for_lock(&lock_path, freed, Duration::from_millis(1))
            .unwrap()
            .expect("initial lock");
        assert!(
            wait_for_lock(&lock_path, Duration::ZERO, Duration::from_millis(1))
                .unwrap()
                .is_none()
        );
        assert!(!wait_for_lock_free(&lock_path, Duration::ZERO, Duration::from_millis(1)).unwrap());

        // Released from another thread once contention is observed: acquires cleanly with no
        // test-side sleep.
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let holder = std::thread::spawn(move || {
            let _ = release_rx.recv();
            drop(held);
        });
        let mut notified = false;
        let acquired = wait_for_lock_with(&lock_path, freed, Duration::from_millis(2), || {
            if !notified {
                notified = true;
                let _ = release_tx.send(());
            }
        })
        .unwrap();
        holder.join().unwrap();
        assert!(notified, "lock should have contended before release");
        assert!(acquired.is_some(), "lock should acquire once released");
        drop(acquired);
        assert!(wait_for_lock_free(&lock_path, freed, Duration::from_millis(1)).unwrap());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn diagnose_reports_healthy_enabled_service_and_serializes_to_camel_case_json() {
        let diag = diagnose_from(
            launch::BASE_LABEL.to_owned(),
            false,
            Some(true),
            Status::Enabled,
            Some(true),
            Some("abc123".to_owned()),
            Some("abc123".to_owned()),
        );
        assert_eq!(diag.label, launch::BASE_LABEL);
        assert!(!diag.custom_id);
        assert_eq!(diag.in_applications, Some(true));
        assert_eq!(diag.status, "enabled");
        assert_eq!(diag.launchd_state, "running");
        assert_eq!(diag.build_matches, Some(true));
        assert!(diag.hint.contains("enabled and running"), "{}", diag.hint);

        let json = serde_json::to_value(&diag).expect("Diagnosis serializes to JSON");
        assert_eq!(
            json,
            serde_json::json!({
                "label": launch::BASE_LABEL,
                "customId": false,
                "inApplications": true,
                "status": "enabled",
                "launchdState": "running",
                "markerBuild": "abc123",
                "bundleBuild": "abc123",
                "buildMatches": true,
                "hint": diag.hint,
            })
        );
    }

    #[test]
    fn diagnose_covers_location_approval_registration_drift_and_spawn_failures() {
        // Outside /Applications takes precedence with a move hint.
        let outside = diagnose_from(
            launch::BASE_LABEL.to_owned(),
            false,
            Some(false),
            Status::Enabled,
            Some(true),
            Some("abc".to_owned()),
            Some("abc".to_owned()),
        );
        assert_eq!(outside.in_applications, Some(false));
        assert!(outside.hint.contains("/Applications"), "{}", outside.hint);

        // RequiresApproval points the user to Login Items & Extensions.
        let approval = diagnose_from(
            launch::BASE_LABEL.to_owned(),
            false,
            Some(true),
            Status::RequiresApproval,
            None,
            None,
            Some("abc".to_owned()),
        );
        assert_eq!(approval.status, "requires_approval");
        assert_eq!(approval.launchd_state, "unknown");
        assert_eq!(approval.build_matches, None);
        assert!(
            approval.hint.contains("Login Items & Extensions"),
            "{}",
            approval.hint
        );

        // NotRegistered tells the user how to register.
        let unregistered = diagnose_from(
            launch::BASE_LABEL.to_owned(),
            false,
            Some(true),
            Status::NotRegistered,
            None,
            None,
            None,
        );
        assert_eq!(unregistered.status, "not_registered");
        assert_eq!(unregistered.launchd_state, "unknown");
        assert_eq!(unregistered.build_matches, None);
        assert!(
            unregistered.hint.contains("appd launch"),
            "{}",
            unregistered.hint
        );

        // NotFound names the missing plist under LaunchAgents.
        let missing = diagnose_from(
            "com.oursnever.bate.appd.custom".to_owned(),
            true,
            Some(true),
            Status::NotFound,
            None,
            None,
            None,
        );
        assert!(missing.custom_id);
        assert_eq!(missing.status, "not_found");
        assert!(
            missing
                .hint
                .contains("com.oursnever.bate.appd.custom.plist"),
            "{}",
            missing.hint
        );
        assert!(missing.hint.contains("LaunchAgents"), "{}", missing.hint);

        // Build drift while enabled flags build_matches == Some(false).
        let drifted = diagnose_from(
            launch::BASE_LABEL.to_owned(),
            false,
            Some(true),
            Status::Enabled,
            Some(true),
            Some("old-sha".to_owned()),
            Some("new-sha".to_owned()),
        );
        assert_eq!(drifted.status, "enabled");
        assert_eq!(drifted.launchd_state, "running");
        assert_eq!(drifted.build_matches, Some(false));
        assert!(drifted.hint.contains("differs"), "{}", drifted.hint);

        // launchd spawn_failed with matching build reports spawn_failed and remediation.
        let failed_spawn = diagnose_from(
            launch::BASE_LABEL.to_owned(),
            false,
            Some(true),
            Status::Enabled,
            judged("\tjob state = spawn failed\n"),
            Some("same".to_owned()),
            Some("same".to_owned()),
        );
        assert_eq!(failed_spawn.launchd_state, "spawn_failed");
        assert_eq!(failed_spawn.build_matches, Some(true));
        assert!(
            failed_spawn.hint.contains("spawn failed"),
            "{}",
            failed_spawn.hint
        );

        // Combined launchd spawn_failed and build drift calls out both.
        let failed_and_drifted = diagnose_from(
            launch::BASE_LABEL.to_owned(),
            false,
            None,
            Status::Enabled,
            Some(false),
            Some("old".to_owned()),
            Some("new".to_owned()),
        );
        assert_eq!(failed_and_drifted.in_applications, None);
        assert_eq!(failed_and_drifted.launchd_state, "spawn_failed");
        assert_eq!(failed_and_drifted.build_matches, Some(false));
        assert!(
            failed_and_drifted.hint.contains("failed to start")
                && failed_and_drifted.hint.contains("differs"),
            "{}",
            failed_and_drifted.hint
        );

        // Enabled with unknown launchd state gives a clear status hint.
        let unknown = diagnose_from(
            launch::BASE_LABEL.to_owned(),
            false,
            Some(true),
            Status::Enabled,
            judged("Bad request.\n"),
            Some("same".to_owned()),
            Some("same".to_owned()),
        );
        assert_eq!(unknown.status, "enabled");
        assert_eq!(unknown.launchd_state, "unknown");
        assert_eq!(unknown.build_matches, Some(true));
        assert!(unknown.hint.contains("enabled"), "{}", unknown.hint);
    }

    #[test]
    fn helper_bundle_script_enforces_hardened_runtime_atomic_staging_and_debug_only_entitlements() {
        let script = include_str!("../../helper/bundle.sh");
        let entitlements = include_str!("../../helper/dev-debug.entitlements");

        // Hardened Runtime and strict deep verification before installing.
        assert!(script.contains("--options runtime"));
        assert!(script.contains("codesign --verify --strict --deep"));
        assert!(script.contains("codesign --verify --strict"));

        // Info.plist metadata and Apple Events TCC usage description.
        assert!(script.contains("<key>CFBundleInfoDictionaryVersion</key><string>6.0</string>"));
        assert!(script.contains("<key>NSAppleEventsUsageDescription</key>"));

        // Sibling atomic staging directory with trap cleanup; verification runs before swap.
        assert!(script.contains("mktemp -d"));
        assert!(script.contains("trap 'rm -rf \"$stage\"' EXIT INT TERM"));
        let verify_pos = script
            .find("codesign --verify --strict --deep")
            .expect("verify step present");
        let swap_pos = script
            .find("mv \"$stage/Bate Helper.app\" \"$app\"")
            .expect("atomic swap present");
        assert!(
            verify_pos < swap_pos,
            "codesign --verify must run before swapping the staged bundle into $app"
        );

        // Optional keychain argument is quoted safely (no unquoted word splitting).
        assert!(script.contains("--keychain \"$SIGN_KEYCHAIN\""));
        assert!(!script.contains("${SIGN_KEYCHAIN:+--keychain"));

        // Debug entitlements are strictly gated behind BATE_DEBUG_SIGN=1.
        let debug_gate_pos = script
            .find("if [ \"${BATE_DEBUG_SIGN:-0}\" = \"1\" ]; then")
            .expect("BATE_DEBUG_SIGN gate present");
        let entitlements_flag_pos = script
            .find("--entitlements \"$root/helper/dev-debug.entitlements\"")
            .expect("debug entitlements flag present");
        assert!(
            debug_gate_pos < entitlements_flag_pos,
            "entitlements flag must be gated behind BATE_DEBUG_SIGN"
        );
        assert_eq!(
            script.matches("--entitlements").count(),
            1,
            "release signing must stay entitlement-free"
        );

        // helper/dev-debug.entitlements contains ONLY com.apple.security.get-task-allow.
        assert!(entitlements.contains("<key>com.apple.security.get-task-allow</key>"));
        assert!(entitlements.contains("<true/>"));
        assert_eq!(
            entitlements.matches("<key>").count(),
            1,
            "dev-debug.entitlements must contain only com.apple.security.get-task-allow"
        );
    }
}
