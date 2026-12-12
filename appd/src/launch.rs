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
fn render(label: &str, appd: &Path, home: &Path, env: &[(&str, String)]) -> String {
    let log = home.join("logs/appd.log");
    let env: String = env
        .iter()
        .map(|(k, v)| format!("    <key>{k}</key><string>{}</string>\n", xml(v)))
        .collect();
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
  <key>StandardOutPath</key><string>{log}</string>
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

/// The `Bate.app` whose login item the service is: only a service with the default data folder
/// can be, as macOS cannot pass the app's service `$APPD_HOME`.
fn app_service() -> Option<PathBuf> {
    paths::bundle().filter(|_| custom_home().is_none() || login_item::custom_id())
}

/// `appd launch`: from `Bate.app`, registers the app's login item (`login_item.rs`); otherwise
/// the agent for this very program in `~/Library/LaunchAgents`.
pub fn start() -> io::Result<()> {
    match app_service() {
        Some(app) => println!("{}", login_item::start(&app)?),
        None => ensure(&std::env::current_exe()?)?,
    }
    Ok(())
}

/// `appd unregister`: whether there was a registration to remove, of either kind.
pub fn stop() -> io::Result<bool> {
    match app_service() {
        Some(_) => login_item::stop(),
        None => remove(),
    }
}

/// Registers the agent for `appd` with this process's environment and makes
/// sure it is running. A loaded agent whose plist matches is only started;
/// otherwise it is unloaded and loaded again. Refuses an `appd` in a
/// privacy-protected folder, which launchd could start but never run.
pub fn ensure(appd: &Path) -> io::Result<()> {
    // One spelling of the path, so `/tmp/…` and `/private/tmp/…` are the same agent.
    let appd = &fs::canonicalize(appd)?;
    if let Some(folder) = protected_folder(appd) {
        return Err(io::Error::other(format!(
            "launchd cannot run {} from ~/{folder}: macOS privacy protection blocks agents there; \
             install the app elsewhere (e.g. /Applications)",
            appd.display()
        )));
    }
    let pass: Vec<(&str, String)> = PASS_ENV
        .iter()
        .filter_map(|k| {
            std::env::var_os(k)
                .filter(|v| !v.is_empty())
                .map(|v| (*k, v.to_string_lossy().into_owned()))
        })
        .collect();
    let wanted = render(&label(), appd, &paths::home(), &pass);
    let path = plist_path_checked()?;
    let target = service_target();
    let loaded = launchctl(&["print", &target]).is_ok();
    if loaded && fs::read_to_string(&path).is_ok_and(|current| current == wanted) {
        return launchctl(&["kickstart", &target]);
    }
    if loaded {
        launchctl(&["bootout", &target])?;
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
    // `bootout` returns before launchd has fully let go of the label, so only then
    // is a failed `bootstrap` worth retrying.
    let mut tries = if loaded { 0 } else { 10 };
    loop {
        match launchctl(&["bootstrap", &domain, &path]) {
            Err(_) if tries < 10 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(200));
            }
            Err(e) => return Err(e),
            Ok(()) => return launchctl(&["kickstart", &target]),
        }
    }
}

/// Unloads the agent (stopping the service) and deletes its plist. Returns
/// whether there was anything to remove.
pub fn remove() -> io::Result<bool> {
    let target = service_target();
    let loaded = launchctl(&["print", &target]).is_ok();
    if loaded {
        launchctl(&["bootout", &target])?;
    }
    let had_file = match fs::remove_file(plist_path_checked()?) {
        Ok(()) => true,
        Err(e) if e.kind() == io::ErrorKind::NotFound => false,
        Err(e) => return Err(e),
    };
    Ok(loaded || had_file)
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
        return Ok(());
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
    sys::Dir::open(&fs::canonicalize(dir)?)?.put(file_name, plist.as_bytes(), Some(0o644))
}

#[cfg(test)]
mod tests {
    use super::*;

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
        );
        assert!(plist.contains("<key>Label</key><string>com.oursnever.bate.appd</string>"));
        assert!(plist.contains(
            "<array><string>/Applications/Bate.app/Contents/MacOS/appd</string></array>"
        ));
        assert!(plist.contains("<key>WorkingDirectory</key><string>/Users/ada/Library/Application Support/Bate</string>"));
        assert!(plist.contains("<key>StandardErrorPath</key><string>/Users/ada/Library/Application Support/Bate/logs/appd.log</string>"));
        assert!(plist.contains("<key>SuccessfulExit</key><false/>"));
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
        );
        assert!(plist.contains("<string>/Apps/R&amp;D &lt;x&gt;/appd</string>"));
        assert!(plist.contains("<key>APPD_ENGINE</key><string>/e&amp;e</string>"));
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
