//! The folder limit: a bot's engine, and everything it starts, is kept inside the bot's folder
//! and the folder of its project by the operating system (macOS `sandbox-exec`), not by the
//! engine's good behaviour.

use crate::{paths, sys};
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Everything is allowed except what is named here. Later rules win.
/// - Writing: only inside the bot's folder and its project's folder.
/// - Reading: not the users' files, other disks, temporary files, logs, Homebrew's data, other
///   terminals' input, or the service's own data (other bots, stored connector secrets); the
///   bot's folder, project folder, engine program and the one more folder named for the run
///   (a workplace's) are let through again.
/// - No way round through another program: no Apple events, no opening apps, no launchd jobs,
///   no signals to or looks at processes outside, no drivers, no shared memory, no preferences (the preferences service writes into the
///   user's home for whoever asks: an app's startup settings are a way out), and only the
///   system services a command-line program needs to look up names and check certificates
///   (so not the keychain, the clipboard or the file index).
/// - No local sockets outside the bot's folder but the system's name lookup and log. The
///   project folder does not gain socket access. Connecting is not reading: the service's own
///   socket would take the engine for a window and lift the limit on request, and the user's
///   key agent would sign for it.
/// - The network stays open unless the command is given an `Egress`: the engine has to reach its
///   model.
// The two socket rules stay apart: a `subpath` beside `path-literal`s in one rule matches nothing.
const PROFILE: &str = r#"(version 1)
(allow default)
(deny file-write*)
(deny file-read* (subpath "/Users") (subpath "/Volumes") (subpath "/private/var/folders")
  (subpath "/private/tmp") (subpath "/private/var/tmp") (subpath "/cores")
  (subpath "/opt/homebrew/var") (subpath "/usr/local/var") (subpath "/private/var/log")
  (subpath "/private/var/db/diagnostics") (subpath (param "APP")))
(deny file-read-data (regex #"^/dev/ttys[0-9]+$"))
(allow file-read-metadata)
(allow file-read* (literal (param "ENGINE")))
(allow file-read* (subpath (param "READ")))
(allow file-read* file-write* (subpath (param "FOLDER")))
(allow file-read* file-write* (subpath (param "WORK")))
(allow file-write* (literal "/dev/null") (literal "/dev/tty") (literal "/dev/dtracehelper"))
(deny appleevent-send lsopen job-creation)
(deny user-preference*)
(deny signal process-info*)
(allow signal process-info* (target same-sandbox))
(deny iokit-open ipc-posix-shm* ipc-posix-sem* ipc-sysv*)
(allow ipc-posix-shm-read* (ipc-posix-name "apple.shm.notification_center"))
(deny mach-register)
(deny mach-lookup)
(allow mach-lookup
  (global-name "com.apple.system.opendirectoryd.libinfo")
  (global-name "com.apple.system.opendirectoryd.membership")
  (global-name "com.apple.system.notification_center")
  (global-name "com.apple.system.logger")
  (global-name "com.apple.logd")
  (global-name "com.apple.trustd.agent")
  (global-name "com.apple.trustd")
  (global-name "com.apple.SystemConfiguration.configd")
  (global-name "com.apple.SystemConfiguration.DNSConfiguration")
  (global-name "com.apple.dnssd.service")
  (global-name "com.apple.bsd.dirhelper")
  (global-name "com.apple.networkd")
  (global-name "com.apple.nehelper")
  (global-name "com.apple.symptomsd")
  (global-name "com.apple.usymptomsd"))
(deny network-outbound (remote unix-socket))
(allow network-outbound (remote unix-socket
  (path-literal "/private/var/run/mDNSResponder") (path-literal "/private/var/run/syslog")))
(allow network-outbound (remote unix-socket (subpath (param "FOLDER"))))
"#;

/// Added for a process held to its hosts: no outgoing connection but to the service's proxy (and
/// the service's own port, for an engine), and to unix sockets in its folder. Names are not looked
/// up: the proxy does it, and a name asked of the system would carry data out. No port is
/// listened on: what connects from outside could read what the process serves.
// The lookup socket and Mach DNS/network services are denied by name: the rules above that allow
// them outlive a plain deny.
const NETWORK: &str = r#"
(deny network-outbound)
(deny network-outbound (remote unix-socket (path-literal "/private/var/run/mDNSResponder")))
(allow network-outbound (remote unix-socket (path-literal "/private/var/run/syslog")))
(allow network-outbound (remote unix-socket (subpath (param "FOLDER"))))
(allow network-outbound (remote ip (string-append "localhost:" (param "PROXY"))))
(allow network-outbound (remote ip (string-append "localhost:" (param "SERVICE"))))
(allow network-outbound (remote ip (string-append "localhost:" (param "BRIDGE"))))
(deny network-inbound (local ip))
(deny network-bind (local ip))
(deny mach-lookup
  (global-name "com.apple.dnssd.service")
  (global-name "com.apple.SystemConfiguration.DNSConfiguration")
  (global-name "com.apple.networkd")
  (global-name "com.apple.nehelper"))
"#;

/// Where a limited process may connect, and how it is told to use it.
pub struct Egress<'a> {
    /// The service's proxy (`egress`).
    pub proxy: u16,
    /// The service's own port, for an engine's tools; a program has no use for it.
    pub service: Option<u16>,
    /// The bot's per-session loopback MCP bridge port, for installed ACP agents.
    pub bridge: Option<u16>,
    /// The proxy's user name for this process: the service says which hosts it may reach.
    pub key: &'a str,
}

/// The model server's key: no engine gets it in its environment. The service hands it over for
/// each model call.
const KEY: &str = "BATE_MODEL_API_KEY";

/// The release signing key: never crosses into any child process.
const UPDATE_KEY: &str = "BATE_UPDATE_KEY";

/// What a limited engine gets of the service's environment, besides `ALLOWED_BATE`:
/// the rest may hold the user's tokens.
const PASSED: [&str; 7] = ["PATH", "LANG", "LC_ALL", "USER", "LOGNAME", "SHELL", "TERM"];

/// The `BATE_*` settings an engine itself reads. Other `BATE_*` variables belong to the service
/// (signing keys, channel endpoints, internal test hooks) and must not cross into limited
/// processes.
const ALLOWED_BATE: &[&str] = &[
    "BATE_MODEL",
    "BATE_MODEL_CONTEXT",
    "BATE_MODEL_IDLE_MS",
    "BATE_MODEL_RETRY_MS",
    "BATE_CHECK_MS",
    "BATE_WEB_FETCH_ALLOW_LOCAL",
];

/// Where the engine is told its working folder.
const WORK: &str = "BATE_WORK_DIR";

/// Whether environment variable `name` may cross from the service into a limited process.
fn allowed_env(name: &str) -> bool {
    PASSED.contains(&name) || ALLOWED_BATE.contains(&name)
}

/// Creates or opens `folder/.tmp` without following symlinks and forces mode `0o700` on the
/// opened directory descriptor.
fn prepare_tmp(folder: &Path) -> io::Result<PathBuf> {
    let dir = sys::Dir::open(folder)?;
    let tmp = match dir.subdir(".tmp", true) {
        Ok(d) => d,
        Err(e) if matches!(e.raw_os_error(), Some(libc::ENOTDIR | libc::ELOOP)) => {
            // The bot may have left a file or link there; remove it without following.
            dir.remove(".tmp")?;
            dir.subdir(".tmp", true)?
        }
        Err(e) => return Err(e),
    };
    tmp.chmod(0o700)?;
    Ok(folder.join(".tmp"))
}

/// The command that starts engine `program` in `folder`, limited to it and to `work` (the
/// folder of the bot's project, or `folder` again) unless `whole_disk`. `read`: one more
/// folder it may read, which the service has checked (a workplace's). With `egress` it reaches
/// no host but through the service's proxy.
// shortcut: macOS only; elsewhere a limited bot's engine does not start. Add the system's own
// mechanism (Landlock on Linux) when the service runs there.
pub fn command(
    program: &Path,
    folder: &Path,
    work: &Path,
    read: Option<&Path>,
    whole_disk: bool,
    egress: Option<&Egress>,
) -> io::Result<Command> {
    if whole_disk {
        if egress.is_some() {
            return Err(io::Error::other(
                "the network limit is the system's: not with the whole disk",
            ));
        }
        let mut command = Command::new(program);
        command
            .current_dir(folder)
            .env_remove(KEY)
            .env_remove(UPDATE_KEY)
            .env(WORK, work);
        return Ok(command);
    }
    sandbox_command(program, folder, work, read, &paths::home(), egress)
}

fn sandbox_command(
    program: &Path,
    folder: &Path,
    work: &Path,
    read: Option<&Path>,
    app: &Path,
    egress: Option<&Egress>,
) -> io::Result<Command> {
    // The system compares real paths: a link in any of these would make the rule miss.
    let (program, folder, work) = (
        program.canonicalize()?,
        folder.canonicalize()?,
        work.canonicalize()?,
    );
    let app = app.canonicalize()?;
    let tmp = prepare_tmp(&folder)?;
    let param = |name: &str, path: &Path| {
        let mut param = OsString::from(format!("{name}="));
        param.push(path);
        param
    };
    // Without one, the program again: the sandbox needs a value, and that is let through anyway.
    let read = read.map_or(Ok(program.clone()), Path::canonicalize)?;
    let mut command = Command::new("/usr/bin/sandbox-exec");
    let profile = match egress {
        Some(_) => [PROFILE, NETWORK].concat(),
        None => PROFILE.to_owned(),
    };
    command
        .args(["-p", &profile, "-D"])
        .arg(param("FOLDER", &folder))
        .arg("-D")
        .arg(param("APP", &app))
        .arg("-D")
        .arg(param("WORK", &work))
        .arg("-D")
        .arg(param("READ", &read))
        .arg("-D")
        .arg(param("ENGINE", &program))
        .env_clear()
        .envs(std::env::vars_os().filter(|(name, _)| name.to_str().is_some_and(allowed_env)))
        // Programs keep their settings, caches and temporary files where they may write.
        .env("HOME", &folder)
        .env("TMPDIR", &tmp)
        .env(WORK, &work)
        .current_dir(&folder);
    if let Some(e) = egress {
        // Without a service port, the proxy's again: the sandbox needs a value.
        let ports = [
            ("PROXY", e.proxy),
            ("SERVICE", e.service.unwrap_or(e.proxy)),
            ("BRIDGE", e.bridge.unwrap_or(e.proxy)),
        ];
        for (name, port) in ports {
            command.arg("-D").arg(format!("{name}={port}"));
        }
        let proxy = format!("http://{}:x@127.0.0.1:{}", e.key, e.proxy);
        for name in ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"] {
            command.env(name, &proxy).env(name.to_lowercase(), &proxy);
        }
    }
    command.arg(&program);
    Ok(command)
}

/// The folder a project may have, from the path the user chose. The project's bots read and
/// write all of it, so it is not the user's home or a folder above it, and it neither holds
/// the service's own data nor lies in it (but for `projects/`, where the service makes one).
pub fn project_folder(chosen: &str) -> Result<PathBuf, String> {
    let user = std::env::var_os("HOME").map(PathBuf::from);
    let chosen = match (chosen.strip_prefix("~/"), &user) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => PathBuf::from(chosen),
    };
    if !chosen.is_absolute() {
        return Err("give the folder's full path".into());
    }
    // The real path is what the limit is set on, and what is kept.
    let folder = chosen
        .canonicalize()
        .map_err(|e| format!("{}: {e}", chosen.display()))?;
    if !folder.is_dir() {
        return Err(format!("{} is not a folder", folder.display()));
    }
    let real = |path: PathBuf| path.canonicalize().unwrap_or(path);
    match refused(&folder, user.map(real).as_deref(), &real(paths::home())) {
        Some(why) => Err(why.into()),
        None => Ok(folder),
    }
}

/// Why `folder` cannot be a project's, for a user whose home is `user` and a service whose
/// data is in `app`.
fn refused(folder: &Path, user: Option<&Path>, app: &Path) -> Option<&'static str> {
    if folder.parent().is_none() || user.is_some_and(|home| home.starts_with(folder)) {
        Some("your home folder, or a folder above it, cannot be a project's folder")
    } else if app.starts_with(folder) {
        Some("that folder holds Bate's own data")
    } else if folder.starts_with(app) && folder.parent() != Some(&app.join(paths::PROJECTS)) {
        Some("a folder inside Bate's own data cannot be a project's folder")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;
    use std::fs;
    use std::os::unix::fs::{PermissionsExt, symlink};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("bate-limit-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn join(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_project_folder_is_not_the_home_or_above_it_or_among_the_services_data() {
        let user = Path::new("/Users/u");
        let app = user.join("Library/Application Support/Bate");
        let refused = |folder: &Path| refused(folder, Some(user), &app).is_some();
        for bad in [
            Path::new("/"),
            Path::new("/Users"),
            user,
            &user.join("Library"),
            &app,
            &app.join("bots/b1"),
            &app.join("projects"),
            &app.join("projects/p1/inner"),
        ] {
            assert!(refused(bad), "{}", bad.display());
        }
        for good in [
            &user.join("code/site"),
            Path::new("/Users/other"),
            Path::new("/Volumes/disk/work"),
            &app.join("projects/p1"),
        ] {
            assert!(!refused(good), "{}", good.display());
        }
        // With no home known, the whole disk is still refused.
        assert!(super::refused(Path::new("/"), None, &app).is_some());
    }

    #[test]
    fn env_allowlist_passes_engine_settings_and_blocks_secrets_and_internals() {
        for allowed in [
            "PATH",
            "LANG",
            "LC_ALL",
            "USER",
            "LOGNAME",
            "SHELL",
            "TERM",
            "BATE_MODEL",
            "BATE_MODEL_CONTEXT",
            "BATE_MODEL_IDLE_MS",
            "BATE_MODEL_RETRY_MS",
            "BATE_CHECK_MS",
            "BATE_WEB_FETCH_ALLOW_LOCAL",
        ] {
            assert!(allowed_env(allowed), "{allowed} should be allowed");
        }
        for blocked in [
            "BATE_MODEL_API_KEY",
            "BATE_UPDATE_KEY",
            "BATE_UPDATE_PUBKEY",
            "BATE_UPDATE_FEED",
            "BATE_UPDATE_INSTALL_DIR",
            "BATE_OSASCRIPT",
            "BATE_SIGNER_LEAF",
            "BATE_GATE_BROWSER",
            "BATE_TRANSCRIBE_CMD",
            "BATE_OPENER",
            "BATE_CATALOG",
            "BATE_MODEL_BASE_URL",
            "BATE_MCP_SOCKET",
            "BATE_WORK_DIR",
            "BATE_FOO_SECRET",
            "USER_TOKEN",
        ] {
            assert!(!allowed_env(blocked), "{blocked} should be blocked");
        }
        // Even in whole-disk mode, both model and update signing keys are stripped.
        let tmp = TempDir::new("whole-disk-env");
        let cmd = command(Path::new("/bin/sh"), &tmp.0, &tmp.0, None, true, None).unwrap();
        let envs: Vec<(&OsStr, Option<&OsStr>)> = cmd.get_envs().collect();
        assert!(envs.contains(&(OsStr::new("BATE_MODEL_API_KEY"), None)));
        assert!(envs.contains(&(OsStr::new("BATE_UPDATE_KEY"), None)));
    }

    #[test]
    fn tmp_symlink_does_not_touch_outside_targets_and_work_is_canonicalized() {
        let root = TempDir::new("tmp-and-work");
        let app = root.join("app");
        let folder = root.join("bot");
        let real_work = root.join("real-work");
        let work_link = root.join("work-link");
        let outside_dir = root.join("outside-dir");
        let outside_file = root.join("outside-file");
        for dir in [&app, &folder, &real_work, &outside_dir] {
            fs::create_dir_all(dir).unwrap();
        }
        fs::set_permissions(&outside_dir, fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(outside_dir.join("keep"), "stay").unwrap();
        fs::write(&outside_file, "stay").unwrap();
        fs::set_permissions(&outside_file, fs::Permissions::from_mode(0o644)).unwrap();
        symlink(&real_work, &work_link).unwrap();

        let tmp = folder.join(".tmp");
        symlink(&outside_dir, &tmp).unwrap();
        let cmd =
            sandbox_command(Path::new("/bin/sh"), &folder, &work_link, None, &app, None).unwrap();

        // Outside directory is untouched and keeps its original mode.
        assert_eq!(
            fs::read_to_string(outside_dir.join("keep")).unwrap(),
            "stay"
        );
        assert_eq!(
            fs::metadata(&outside_dir).unwrap().permissions().mode() & 0o777,
            0o755
        );
        let tmp_meta = fs::symlink_metadata(&tmp).unwrap();
        assert!(tmp_meta.is_dir());
        assert!(!tmp_meta.file_type().is_symlink());
        assert_eq!(tmp_meta.permissions().mode() & 0o777, 0o700);

        // Symlinked `work` is canonicalized in both Seatbelt `-D WORK=` and `BATE_WORK_DIR`.
        let canonical_work = real_work.canonicalize().unwrap();
        let mut expected_arg = OsString::from("WORK=");
        expected_arg.push(&canonical_work);
        assert!(cmd.get_args().any(|a| a == expected_arg.as_os_str()));
        assert!(
            cmd.get_envs()
                .any(|(k, v)| k == OsStr::new(WORK) && v == Some(canonical_work.as_os_str()))
        );

        // Symlink to an outside file is unlinked without touching or chmodding the target.
        fs::remove_dir(&tmp).unwrap();
        symlink(&outside_file, &tmp).unwrap();
        sandbox_command(Path::new("/bin/sh"), &folder, &work_link, None, &app, None).unwrap();
        assert_eq!(fs::read_to_string(&outside_file).unwrap(), "stay");
        assert_eq!(
            fs::metadata(&outside_file).unwrap().permissions().mode() & 0o777,
            0o644
        );
        let tmp_meta = fs::symlink_metadata(&tmp).unwrap();
        assert!(tmp_meta.is_dir());
        assert!(!tmp_meta.file_type().is_symlink());
        assert_eq!(tmp_meta.permissions().mode() & 0o777, 0o700);

        // An existing real `.tmp` directory with loose permissions is tightened via `fchmod`.
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755)).unwrap();
        sandbox_command(Path::new("/bin/sh"), &folder, &work_link, None, &app, None).unwrap();
        assert_eq!(
            fs::symlink_metadata(&tmp).unwrap().permissions().mode() & 0o777,
            0o700
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn sandbox_denies_reading_private_var_tmp() {
        struct TempFile(PathBuf);
        impl Drop for TempFile {
            fn drop(&mut self) {
                let _ = fs::remove_file(&self.0);
            }
        }

        let probe = TempFile(PathBuf::from(format!(
            "/private/var/tmp/bate-limit-probe-{}",
            std::process::id()
        )));
        fs::write(&probe.0, "secret").unwrap();

        let root = TempDir::new("var-tmp");
        let (app, folder) = (root.join("app"), root.join("bot"));
        fs::create_dir_all(&app).unwrap();
        fs::create_dir_all(&folder).unwrap();
        let inside = folder.join("inside.txt");
        fs::write(&inside, "ok").unwrap();

        let mut allowed =
            sandbox_command(Path::new("/bin/cat"), &folder, &folder, None, &app, None).unwrap();
        let ok = allowed.arg(&inside).output().unwrap();
        assert!(
            ok.status.success(),
            "reading inside folder failed: {}",
            String::from_utf8_lossy(&ok.stderr)
        );
        assert_eq!(ok.stdout, b"ok");

        let mut denied =
            sandbox_command(Path::new("/bin/cat"), &folder, &folder, None, &app, None).unwrap();
        let out = denied.arg(&probe.0).output().unwrap();
        assert!(
            !out.status.success(),
            "reading /private/var/tmp should be denied"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn network_egress_denies_mach_dns_services() {
        const BOOTSTRAP_NOT_PRIVILEGED: i32 = 1100;
        const SERVICES: [&str; 4] = [
            "com.apple.dnssd.service",
            "com.apple.SystemConfiguration.DNSConfiguration",
            "com.apple.networkd",
            "com.apple.nehelper",
        ];
        const PROBE: &str = r#"
import ctypes
lib = ctypes.CDLL("/usr/lib/libSystem.B.dylib")
bp = ctypes.c_uint32.in_dll(lib, "bootstrap_port").value
lib.bootstrap_look_up.argtypes = [ctypes.c_uint32, ctypes.c_char_p, ctypes.POINTER(ctypes.c_uint32)]
lib.bootstrap_look_up.restype = ctypes.c_int
for name in [
    b"com.apple.dnssd.service",
    b"com.apple.SystemConfiguration.DNSConfiguration",
    b"com.apple.networkd",
    b"com.apple.nehelper",
]:
    port = ctypes.c_uint32(0)
    rc = lib.bootstrap_look_up(bp, name, ctypes.byref(port))
    print(name.decode(), rc)
"#;

        let root = TempDir::new("mach-dns");
        let (app, folder) = (root.join("app"), root.join("bot"));
        fs::create_dir_all(&app).unwrap();
        fs::create_dir_all(&folder).unwrap();

        let parse = |stdout: &[u8]| -> Vec<(String, i32)> {
            String::from_utf8_lossy(stdout)
                .lines()
                .map(|line| {
                    let (name, rc) = line.split_once(' ').expect("expected '<service> <rc>'");
                    (name.to_owned(), rc.parse::<i32>().expect("numeric rc"))
                })
                .collect()
        };

        // Baseline: without egress, `com.apple.dnssd.service` lookup succeeds.
        let mut open = sandbox_command(
            Path::new("/usr/bin/python3"),
            &folder,
            &folder,
            None,
            &app,
            None,
        )
        .unwrap();
        let open_out = open.args(["-c", PROBE]).output().unwrap();
        assert!(
            open_out.status.success(),
            "baseline probe failed: {}",
            String::from_utf8_lossy(&open_out.stderr)
        );
        let open_rows = parse(&open_out.stdout);
        let dnssd = open_rows
            .iter()
            .find_map(|(name, rc)| (name == "com.apple.dnssd.service").then_some(*rc));
        assert_eq!(
            dnssd,
            Some(0),
            "expected dnssd lookup allowed under PROFILE"
        );

        // With egress (`NETWORK`), all four DNS/network Mach services are denied.
        let egress = Egress {
            proxy: 1,
            service: None,
            bridge: None,
            key: "k",
        };
        let mut held = sandbox_command(
            Path::new("/usr/bin/python3"),
            &folder,
            &folder,
            None,
            &app,
            Some(&egress),
        )
        .unwrap();
        let held_out = held.args(["-c", PROBE]).output().unwrap();
        assert!(
            held_out.status.success(),
            "egress probe failed: {}",
            String::from_utf8_lossy(&held_out.stderr)
        );
        let held_rows = parse(&held_out.stdout);
        for service in SERVICES {
            let rc = held_rows
                .iter()
                .find_map(|(name, rc)| (name == service).then_some(*rc));
            assert_eq!(
                rc,
                Some(BOOTSTRAP_NOT_PRIVILEGED),
                "{service} should be denied under NETWORK"
            );
        }
    }
}
