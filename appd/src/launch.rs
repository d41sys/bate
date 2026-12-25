//! Running `appd` as a launchd LaunchAgent. launchd starts it at login and
//! restarts it after a crash (`KeepAlive {SuccessfulExit: false}`), not after
//! a clean exit, and the service's parent is launchd, never the window.
//!
//! The default data root uses `~/Library/LaunchAgents/com.oursnever.bate.appd.plist`.
//! A custom `$APPD_HOME` gets its own label (suffixed with a hash of the path)
//! and keeps its plist in `<home>/run/`, so test homes never touch the real agent.

use std::ffi::{CStr, OsStr};
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::{login_item, paths, sys};

pub const BASE_LABEL: &str = "com.oursnever.bate.appd";
const ASSOCIATED_BUNDLE_ID: &str = "com.oursnever.bate";
const LAUNCH_AGENT_BUILD: &str = "launch-agent-build";
const LAUNCH_AGENT_LOCK: &str = "launch-agent.lock";
const LAUNCH_LOCK_WAIT: Duration = Duration::from_secs(30);
const APP_LOCK_WAIT: Duration = Duration::from_secs(5);
const LOCK_POLL: Duration = Duration::from_millis(50);
/// Environment the registering process passes on to the service (and so to its engines).
// `BATE_MODEL_API_KEY` is not passed, because the plist is plain text: the key is saved with
// `set_provider`, and the variable is only for a service run by hand.
const PASS_ENV: &[&str] = &[
    "APPD_HOME",
    "APPD_ENGINE",
    "APPD_CHROME",
    "PATH",
    "BATE_MODEL_BASE_URL",
    "BATE_MODEL",
    "BATE_MODEL_CONTEXT",
];

fn custom_home() -> Option<PathBuf> {
    std::env::var_os("APPD_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

pub fn label() -> String {
    label_for(custom_home().as_deref())
}

fn label_for(custom_home: Option<&Path>) -> String {
    match custom_home {
        Some(home) => format!(
            "{BASE_LABEL}.{:08x}",
            fnv1a(home.as_os_str().as_encoded_bytes())
        ),
        None => BASE_LABEL.to_owned(),
    }
}

/// The user's real home folder: `$HOME` when set and absolute, else the passwd entry for this
/// UID (`getpwuid_r`). Never falls back to `/tmp` or a relative path.
fn user_home() -> Option<PathBuf> {
    if let Some(home) = std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    {
        return Some(home);
    }
    passwd_home()
}

fn passwd_home() -> Option<PathBuf> {
    // SAFETY: `getuid` cannot fail.
    let uid = unsafe { libc::getuid() };
    let mut buf_len = 1024usize;
    loop {
        let mut pwd = std::mem::MaybeUninit::<libc::passwd>::uninit();
        let mut buf = vec![0u8; buf_len];
        let mut result = std::ptr::null_mut();
        // SAFETY: `pwd`, `buf`, and `result` are valid for the duration of the call.
        let rc = unsafe {
            libc::getpwuid_r(
                uid,
                pwd.as_mut_ptr(),
                buf.as_mut_ptr().cast(),
                buf.len(),
                &mut result,
            )
        };
        if rc == libc::ERANGE && buf_len < 65_536 {
            buf_len *= 2;
            continue;
        }
        if rc != 0 || result.is_null() {
            return None;
        }
        // SAFETY: `getpwuid_r` succeeded with non-null `result`, initializing `pwd` and `pw_dir`.
        let dir = unsafe { (*result).pw_dir };
        if dir.is_null() {
            return None;
        }
        // SAFETY: `pw_dir` is a valid NUL-terminated string inside `buf`.
        let bytes = unsafe { CStr::from_ptr(dir) }.to_bytes();
        let path = PathBuf::from(OsStr::from_bytes(bytes));
        return path.is_absolute().then_some(path);
    }
}

fn plist_path_for(custom: Option<&Path>, home: Option<&Path>) -> io::Result<PathBuf> {
    let file = format!("{}.plist", label_for(custom));
    if custom.is_some() {
        return Ok(paths::run_dir().join(file));
    }
    let user = home
        .filter(|p| p.is_absolute())
        .ok_or_else(|| io::Error::other("cannot determine user home directory"))?;
    Ok(user.join("Library/LaunchAgents").join(file))
}

fn plist_path_checked() -> io::Result<PathBuf> {
    let custom = custom_home();
    let home = user_home();
    plist_path_for(custom.as_deref(), home.as_deref())
}

pub fn plist_path() -> PathBuf {
    plist_path_checked().unwrap_or_default()
}

/// The job description for running `appd` at `appd` with data in `home`.
fn render(
    label: &str,
    appd: &Path,
    home: &Path,
    env: &[(&str, String)],
    associated_bundle: Option<&str>,
) -> String {
    let log = home.join("logs/appd.log");
    let env: String = env
        .iter()
        .map(|(k, v)| format!("    <key>{k}</key><string>{}</string>\n", xml(v)))
        .collect();
    let bundle_keys = match associated_bundle {
        Some(bundle_id) => format!(
            "  <key>AssociatedBundleIdentifiers</key><array><string>{}</string></array>\n  <key>AbandonProcessGroup</key><true/>\n",
            xml(bundle_id)
        ),
        None => String::new(),
    };
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>{label}</string>
  <key>ProgramArguments</key>
  <array><string>{program}</string></array>
  <key>EnvironmentVariables</key>
  <dict>
{env}  </dict>
  <key>WorkingDirectory</key><string>{home}</string>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key>
  <dict><key>SuccessfulExit</key><false/></dict>
  <key>ThrottleInterval</key><integer>5</integer>
{bundle_keys}  <key>StandardOutPath</key><string>{log}</string>
  <key>StandardErrorPath</key><string>{log}</string>
</dict>
</plist>
"#,
        label = xml(label),
        program = xml(&appd.to_string_lossy()),
        home = xml(&home.to_string_lossy()),
        log = xml(&log.to_string_lossy()),
    )
}

/// Whether `codesign -dv` output reports a real Apple Team ID (neither missing nor `not set`).
fn has_team_id_in_codesign(output: &str) -> bool {
    output.lines().any(|line| {
        line.trim()
            .strip_prefix("TeamIdentifier=")
            .map(str::trim)
            .is_some_and(|val| !val.is_empty() && val != "not set")
    })
}

/// Whether `app` is signed with an Apple Developer ID (`TeamIdentifier` set). Fail-closed
/// (`false`) on any error so builds without a Team ID use the user LaunchAgent path (#167).
fn bundle_has_team_id(app: &Path) -> bool {
    let child = {
        let _spawning = sys::SPAWN.lock().unwrap_or_else(|e| e.into_inner());
        Command::new("/usr/bin/codesign")
            .args(["-dv"])
            .arg(app)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
    };
    let Ok(child) = child else {
        return false;
    };
    let Ok(out) = child.wait_with_output() else {
        return false;
    };
    if !out.status.success() {
        return false;
    }
    has_team_id_in_codesign(&String::from_utf8_lossy(&out.stderr))
        || has_team_id_in_codesign(&String::from_utf8_lossy(&out.stdout))
}

fn is_bundled_default_home() -> bool {
    paths::bundle().is_some() && custom_home().is_none()
}

/// The `Bate.app` whose login item (`SMAppService`) the service is: only a bundle signed with an
/// Apple Team ID on the default data folder (macOS cannot pass `$APPD_HOME` to `SMAppService`, and
/// without a Team ID `backgroundtaskmanagementd` pins the job's LWCR to an exact `cdhash` and
/// rejects swapped bundles, #167). Debug test overrides (`$BATE_LOGIN_ITEM_ID`,
/// `$BATE_LOGIN_ITEM_FAKE`) keep exercising `SMAppService`.
fn app_service() -> Option<PathBuf> {
    if login_item::custom_id() || login_item::is_fake() {
        return paths::bundle();
    }
    paths::bundle().filter(|app| custom_home().is_none() && bundle_has_team_id(app))
}

/// `appd launch`: from a Team-ID-signed `Bate.app`, registers the app's login item
/// (`login_item.rs`); from a bundled `Bate.app` without an Apple Team ID, retires any stale
/// `SMAppService` entry and registers the user LaunchAgent in `~/Library/LaunchAgents`;
/// otherwise registers the LaunchAgent for this program.
pub fn start() -> io::Result<()> {
    match app_service() {
        Some(app) => println!("{}", login_item::start(&app)?),
        None if is_bundled_default_home() => {
            let retired_login_item = login_item::stop().unwrap_or(false);
            ensure_with(&std::env::current_exe()?, retired_login_item)?;
            println!("enabled");
        }
        None => ensure(&std::env::current_exe()?)?,
    }
    Ok(())
}

/// `appd restart`: the service of this program serves from now on, started anew. One of another
/// build that `appd launch` registered makes way, as in [`start`]. A service that another job runs
/// (a trial's, with settings of its own) is started anew by that job when it runs this very
/// program; any other is not this program's to end, and is named.
pub fn restart() -> io::Result<()> {
    let before = serving();
    if let Some(pid) = before {
        let job = job_of(pid)?;
        if job.as_deref() != Some(label().as_str()) {
            let own = fs::canonicalize(std::env::current_exe()?)?;
            if let Some(target) = job.map(|job| format!("{}/{job}", domain()))
                && program_of(&target).and_then(|p| fs::canonicalize(p).ok()) == Some(own)
            {
                return launchctl(&["kickstart", "-k", &target]);
            }
            let program = proto::desktop::pid_exe(pid).unwrap_or_default();
            return Err(io::Error::other(format!(
                "another service is running, which this app did not start: end process {pid} ({}) and try again",
                program.display()
            )));
        }
    }
    start()?;
    // `start` leaves a service alone that is this very build's.
    if before.is_some() && serving() == before {
        launchctl(&["kickstart", "-k", &service_target()])?;
    }
    Ok(())
}

/// The process that serves the data folder now, if one does.
fn serving() -> Option<i32> {
    let stream = std::os::unix::net::UnixStream::connect(paths::socket()).ok()?;
    proto::desktop::peer_pid(&stream)
}

/// The label of the user's launchd job whose process is `pid`, if one is.
fn job_of(pid: i32) -> io::Result<Option<String>> {
    Ok(job_in(&launchctl_says(&["list"])?, pid))
}

/// [`job_of`] in what `launchctl list` says: a line `pid<tab>status<tab>label` for each job.
fn job_in(list: &str, pid: i32) -> Option<String> {
    list.lines().find_map(|line| {
        let mut columns = line.split('\t');
        (columns.next()?.parse() == Ok(pid)).then_some(())?;
        columns.nth(1).map(str::to_owned)
    })
}

/// The program that the launchd job `target` runs, if it can be told.
fn program_of(target: &str) -> Option<PathBuf> {
    let says = launchctl_says(&["print", target]).ok()?;
    let program = says
        .lines()
        .find_map(|l| l.trim().strip_prefix("program = "));
    program.map(PathBuf::from)
}

/// `appd unregister`: whether there was a registration to remove, of either kind.
pub fn stop() -> io::Result<bool> {
    if app_service().is_some() {
        return login_item::stop();
    }
    if is_bundled_default_home() {
        let removed_login_item = login_item::stop().unwrap_or(false);
        let removed_agent = remove_with(removed_login_item)?;
        return Ok(removed_agent || removed_login_item);
    }
    remove()
}

fn build_of_bin(appd: &Path) -> io::Result<String> {
    let bytes = fs::read(appd)?;
    let sha = ring::digest::digest(&ring::digest::SHA256, &bytes);
    Ok(sha.as_ref().iter().map(|b| format!("{b:02x}")).collect())
}

fn build_changed(recorded: Option<&str>, current: &str) -> bool {
    recorded.map(str::trim) != Some(current)
}

fn record_build(build: &str) -> io::Result<()> {
    let run_dir = paths::run_dir();
    sys::create_private_dir(&run_dir)?;
    proto::dir::Dir::open(&run_dir)?.put(LAUNCH_AGENT_BUILD, build.as_bytes(), Some(0o600))
}

/// Registers the agent for `appd` with this process's environment and makes
/// sure it is running. A loaded agent whose plist matches is kickstarted
/// (`-k` when the `appd` binary hash changed); otherwise it is unloaded and
/// loaded again. Refuses an `appd` in a privacy-protected folder, which
/// launchd could start but never run.
pub fn ensure(appd: &Path) -> io::Result<()> {
    ensure_with(appd, false)
}

fn ensure_with(appd: &Path, retired_login_item: bool) -> io::Result<()> {
    // One spelling of the path, so `/tmp/…` and `/private/tmp/…` are the same agent.
    let appd = &fs::canonicalize(appd)?;
    if let Some(folder) = protected_folder(appd) {
        return Err(io::Error::other(format!(
            "launchd cannot run {} from ~/{folder}: macOS privacy protection blocks agents there; \
             install the app elsewhere (e.g. /Applications)",
            appd.display()
        )));
    }
    sys::create_private_dir(&paths::run_dir())?;
    let lock_path = paths::run_dir().join(LAUNCH_AGENT_LOCK);
    let Some(_launch_lock) = login_item::wait_for_lock(&lock_path, LAUNCH_LOCK_WAIT, LOCK_POLL)?
    else {
        return Err(io::Error::other(
            "another launch agent registration is still in progress; open Bate again",
        ));
    };
    let associated_bundle = is_bundled_default_home().then_some(ASSOCIATED_BUNDLE_ID);
    let pass: Vec<(&str, String)> = if associated_bundle.is_some() {
        // Match `window/bundle/com.oursnever.bate.appd.plist` so Finder, Spotlight, self-update,
        // and Terminal launches produce the exact same deterministic plist.
        vec![(
            "PATH",
            "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin".to_owned(),
        )]
    } else {
        PASS_ENV
            .iter()
            .filter_map(|k| {
                std::env::var_os(k)
                    .filter(|v| !v.is_empty())
                    .map(|v| (*k, v.to_string_lossy().into_owned()))
            })
            .collect()
    };
    let wanted = render(&label(), appd, &paths::home(), &pass, associated_bundle);
    let build = build_of_bin(appd)?;
    let path = plist_path_checked()?;
    let target = service_target();
    let loaded = launchctl(&["print", &target]).is_ok();
    if loaded
        && !retired_login_item
        && fs::read_to_string(&path).is_ok_and(|current| current == wanted)
    {
        let recorded = fs::read_to_string(paths::run_dir().join(LAUNCH_AGENT_BUILD)).ok();
        if build_changed(recorded.as_deref(), &build) {
            launchctl(&["kickstart", "-k", &target])?;
        } else {
            launchctl(&["kickstart", &target])?;
        }
        record_build(&build)?;
        return Ok(());
    }
    if loaded {
        if retired_login_item {
            let _ = launchctl(&["bootout", &target]);
        } else {
            launchctl(&["bootout", &target])?;
        }
    }
    sys::create_private_dir(&paths::logs())?;
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::other("plist path has no parent directory"))?;
    let file_name = path
        .file_name()
        .and_then(OsStr::to_str)
        .ok_or_else(|| io::Error::other("plist path has no file name"))?;
    write_plist(dir, file_name, &wanted)?;
    let domain = domain();
    let path = path.to_string_lossy();
    // `bootout` (or retiring a prior `SMAppService` login item) returns before launchd has fully
    // let go of the label and before the outgoing `appd` finishes releasing `run/appd.lock`, so
    // wait boundedly for the lock and retry `bootstrap`.
    let had_prior = loaded || retired_login_item;
    if had_prior && !login_item::wait_for_lock_free(&paths::lock(), APP_LOCK_WAIT, LOCK_POLL)? {
        sys::log!("appd.lock is still held before bootstrapping launch agent; continuing");
    }
    let mut tries = if had_prior { 0 } else { 10 };
    loop {
        match launchctl(&["bootstrap", &domain, &path]) {
            Err(_) if tries < 10 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(200));
            }
            Err(e) => return Err(e),
            Ok(()) => {
                launchctl(&["kickstart", &target])?;
                record_build(&build)?;
                return Ok(());
            }
        }
    }
}

/// Unloads the agent (stopping the service) and deletes its plist. Returns
/// whether there was anything to remove.
pub fn remove() -> io::Result<bool> {
    remove_with(false)
}

fn remove_with(retired_login_item: bool) -> io::Result<bool> {
    let target = service_target();
    let loaded = launchctl(&["print", &target]).is_ok();
    if loaded {
        if retired_login_item {
            let _ = launchctl(&["bootout", &target]);
        } else {
            launchctl(&["bootout", &target])?;
        }
    }
    let had_file = match fs::remove_file(plist_path_checked()?) {
        Ok(()) => true,
        Err(e) if e.kind() == io::ErrorKind::NotFound => false,
        Err(e) => return Err(e),
    };
    let _ = fs::remove_file(paths::run_dir().join(LAUNCH_AGENT_BUILD));
    Ok((loaded && !retired_login_item) || had_file)
}

pub fn domain() -> String {
    // SAFETY: getuid cannot fail and touches no memory.
    format!("gui/{}", unsafe { libc::getuid() })
}

fn service_target() -> String {
    format!("{}/{}", domain(), label())
}

/// The privacy-protected home folder `path` is in, if any. A process launchd
/// starts has no grant for these folders, so it cannot even load an
/// executable stored in one.
fn protected_folder(path: &Path) -> Option<&'static str> {
    let home = user_home()?;
    protected_folder_in(path, &home)
}

fn protected_folder_in(path: &Path, home: &Path) -> Option<&'static str> {
    let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let home = home.canonicalize().unwrap_or_else(|_| home.to_path_buf());
    [
        "Desktop",
        "Documents",
        "Downloads",
        "Library/Mobile Documents",
    ]
    .into_iter()
    .find(|f| path.starts_with(home.join(f)))
}

fn launchctl(args: &[&str]) -> io::Result<()> {
    launchctl_says(args).map(drop)
}

fn launchctl_says(args: &[&str]) -> io::Result<String> {
    let child = {
        let _spawning = sys::SPAWN.lock().unwrap_or_else(|e| e.into_inner());
        Command::new("/bin/launchctl")
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?
    };
    let out = child.wait_with_output()?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    let detail = String::from_utf8_lossy(if out.stderr.is_empty() {
        &out.stdout
    } else {
        &out.stderr
    });
    Err(io::Error::other(format!(
        "launchctl {}: {}",
        args[0],
        detail.trim()
    )))
}

fn xml(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\t' | '\n' | '\r' => out.push(ch),
            c if c < '\u{20}' || matches!(c, '\u{FFFE}' | '\u{FFFF}') => {}
            _ => out.push(ch),
        }
    }
    out
}

fn fnv1a(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0x811c_9dc5_u32, |h, b| {
        (h ^ u32::from(*b)).wrapping_mul(0x0100_0193)
    })
}

/// Writes the plist into `dir`, made if missing. The agents folder is the user's own, so a
/// symlinked one (as dotfiles managers make) is followed.
fn write_plist(dir: &Path, file_name: &str, plist: &str) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    // launchd refuses a plist that others can write.
    proto::dir::Dir::open(&fs::canonicalize(dir)?)?.put(file_name, plist.as_bytes(), Some(0o644))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_job_is_found_by_its_process_and_a_job_that_does_not_run_is_none() {
        let list = "PID\tStatus\tLabel\n-\t0\tcom.example.off\n412\t0\tcom.example.other\n41\t-9\tcom.example.bate\n";
        assert_eq!(job_in(list, 41).as_deref(), Some("com.example.bate"));
        assert_eq!(job_in(list, 4), None);
    }

    #[test]
    fn the_real_agent_runs_under_bates_label_with_data_in_application_support() {
        let home = proto::paths::default_home(Path::new("/Users/ada"));
        assert_eq!(
            home,
            Path::new("/Users/ada/Library/Application Support/Bate")
        );
        let plist = render(
            &label_for(None),
            Path::new("/Applications/Bate.app/Contents/MacOS/appd"),
            &home,
            &[],
            None,
        );
        assert!(plist.contains("<key>Label</key><string>com.oursnever.bate.appd</string>"));
        assert!(plist.contains(
            "<array><string>/Applications/Bate.app/Contents/MacOS/appd</string></array>"
        ));
        assert!(plist.contains("<key>WorkingDirectory</key><string>/Users/ada/Library/Application Support/Bate</string>"));
        assert!(plist.contains("<key>StandardErrorPath</key><string>/Users/ada/Library/Application Support/Bate/logs/appd.log</string>"));
        assert!(plist.contains("<key>SuccessfulExit</key><false/>"));
        assert!(!plist.contains("AssociatedBundleIdentifiers"));
        assert!(!plist.contains("AbandonProcessGroup"));
    }

    #[test]
    fn a_test_home_gets_its_own_label_and_markup_is_escaped() {
        let label = label_for(Some(Path::new("/tmp/test-home")));
        assert!(
            label.starts_with("com.oursnever.bate.appd.") && label.len() == BASE_LABEL.len() + 9
        );
        let plist = render(
            &label,
            Path::new("/Apps/R&D <x>/appd"),
            Path::new("/tmp/h"),
            &[("APPD_ENGINE", "/e&e".into())],
            None,
        );
        assert!(plist.contains("<string>/Apps/R&amp;D &lt;x&gt;/appd</string>"));
        assert!(plist.contains("<key>APPD_ENGINE</key><string>/e&amp;e</string>"));
    }

    #[test]
    fn bundled_launch_agent_plist_includes_associated_bundle_and_abandon_process_group() {
        let home = proto::paths::default_home(Path::new("/Users/ada"));
        let plist = render(
            &label_for(None),
            Path::new("/Applications/Bate.app/Contents/MacOS/appd"),
            &home,
            &[],
            Some(ASSOCIATED_BUNDLE_ID),
        );
        assert!(plist.contains(
            "<key>AssociatedBundleIdentifiers</key><array><string>com.oursnever.bate</string></array>"
        ));
        assert!(plist.contains("<key>AbandonProcessGroup</key><true/>"));
    }

    #[test]
    fn has_team_id_in_codesign_accepts_only_real_team_identifiers() {
        assert!(has_team_id_in_codesign(
            "Executable=/Applications/Bate.app/Contents/MacOS/bate-window\n\
             Identifier=com.oursnever.bate\n\
             TeamIdentifier=A1B2C3D4E5\n"
        ));
        assert!(has_team_id_in_codesign("  TeamIdentifier= 9XYZ876543 \n"));
        assert!(!has_team_id_in_codesign(
            "Executable=/Applications/Bate.app/Contents/MacOS/bate-window\n\
             Identifier=com.oursnever.bate\n\
             TeamIdentifier=not set\n"
        ));
        assert!(!has_team_id_in_codesign("TeamIdentifier= not set \n"));
        assert!(!has_team_id_in_codesign("TeamIdentifier=\n"));
        assert!(!has_team_id_in_codesign("TeamIdentifier=   \n"));
        assert!(!has_team_id_in_codesign(
            "Identifier=com.oursnever.bate\nSignature=adhoc\n"
        ));
        assert!(!has_team_id_in_codesign(""));
    }

    #[test]
    fn bundle_has_team_id_fails_closed_for_missing_or_unsigned_paths() {
        let root =
            std::env::temp_dir().join(format!("bate-launch-codesign-{}", sys::random_hex(8)));
        fs::create_dir_all(&root).unwrap();
        assert!(!bundle_has_team_id(&root.join("Missing.app")));
        assert!(!bundle_has_team_id(&root));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn build_changed_detects_missing_empty_and_differing_markers() {
        assert!(!build_changed(Some("abcdef"), "abcdef"));
        assert!(!build_changed(Some("abcdef\n"), "abcdef"));
        assert!(build_changed(Some("old123"), "new456"));
        assert!(build_changed(None, "new456"));
        assert!(build_changed(Some(""), "new456"));
    }

    #[test]
    fn build_of_bin_hashes_binary_contents_deterministically() {
        let root = std::env::temp_dir().join(format!("bate-launch-hash-{}", sys::random_hex(8)));
        fs::create_dir_all(&root).unwrap();
        let bin = root.join("appd");
        fs::write(&bin, b"build-1").unwrap();
        let h1 = build_of_bin(&bin).unwrap();
        assert_eq!(h1.len(), 64);
        assert_eq!(h1, build_of_bin(&bin).unwrap());
        fs::write(&bin, b"build-2").unwrap();
        let h2 = build_of_bin(&bin).unwrap();
        assert_eq!(h2.len(), 64);
        assert_ne!(h1, h2);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn xml_strips_illegal_control_chars_and_keeps_whitespace() {
        let input = "a\0b\x01c\x07d\x08e\tf\ng\x0bh\x0ci\rj\x1bk\x1fl\u{FFFE}m\u{FFFF}n<&>\"'";
        assert_eq!(xml(input), "abcde\tf\nghi\rjklmn&lt;&amp;&gt;&quot;&apos;");
    }

    #[test]
    fn protected_folder_matches_through_symlinked_home() {
        use std::os::unix::fs::symlink;

        let root = std::env::temp_dir().join(format!("bate-launch-test-{}", sys::random_hex(8)));
        let real_home = root.join("real-home");
        let link_home = root.join("link-home");
        let desktop = real_home.join("Desktop");
        let apps = real_home.join("Applications");
        fs::create_dir_all(&desktop).unwrap();
        fs::create_dir_all(&apps).unwrap();
        let appd_desktop = desktop.join("appd");
        let appd_apps = apps.join("appd");
        fs::write(&appd_desktop, b"").unwrap();
        fs::write(&appd_apps, b"").unwrap();
        symlink(&real_home, &link_home).unwrap();

        let canonical_desktop = fs::canonicalize(&appd_desktop).unwrap();
        let canonical_apps = fs::canonicalize(&appd_apps).unwrap();
        assert_eq!(
            protected_folder_in(&canonical_desktop, &link_home),
            Some("Desktop")
        );
        assert_eq!(protected_folder_in(&canonical_apps, &link_home), None);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn plist_is_written_through_a_symlinked_agents_folder() {
        use std::os::unix::fs::symlink;

        let root = std::env::temp_dir().join(format!("bate-launch-test-{}", sys::random_hex(8)));
        let real = root.join("dotfiles/LaunchAgents");
        let link = root.join("LaunchAgents");
        fs::create_dir_all(&real).unwrap();
        symlink(&real, &link).unwrap();

        write_plist(&link, "agent.plist", "<plist/>").unwrap();

        assert_eq!(
            fs::read_to_string(real.join("agent.plist")).unwrap(),
            "<plist/>"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn plist_path_rejects_missing_or_relative_home() {
        assert!(plist_path_for(None, None).is_err());
        assert!(plist_path_for(None, Some(Path::new(""))).is_err());
        assert!(plist_path_for(None, Some(Path::new("relative/home"))).is_err());
        assert_eq!(
            plist_path_for(None, Some(Path::new("/Users/ada"))).unwrap(),
            PathBuf::from("/Users/ada/Library/LaunchAgents/com.oursnever.bate.appd.plist")
        );
    }
}
