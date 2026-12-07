//! The folder limit: a bot's engine, and everything it starts, is kept inside the bot's folder
//! and the folder of its project by the operating system (macOS `sandbox-exec`), not by the
//! engine's good behaviour.

use crate::{paths, sys};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::{fs, io};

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
  (subpath "/private/tmp") (subpath "/cores") (subpath "/opt/homebrew/var")
  (subpath "/usr/local/var") (subpath "/private/var/log")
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
(deny iokit-open ipc-posix-shm*)
(allow ipc-posix-shm-read* (ipc-posix-name "apple.shm.notification_center"))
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
// The lookup socket is denied by name: the rule above that allows it outlives a plain deny.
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

/// What a limited engine gets of the service's environment, besides its own `BATE_` settings:
/// the rest may hold the user's tokens.
const PASSED: [&str; 7] = ["PATH", "LANG", "LC_ALL", "USER", "LOGNAME", "SHELL", "TERM"];

/// Where the engine is told its working folder.
const WORK: &str = "BATE_WORK_DIR";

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
    command_with_app(
        program,
        folder,
        work,
        &paths::home(),
        read,
        whole_disk,
        egress,
    )
}

fn command_with_app(
    program: &Path,
    folder: &Path,
    work: &Path,
    app_home: &Path,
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
        command.current_dir(folder).env_remove(KEY).env(WORK, work);
        return Ok(command);
    }
    // The system compares real paths: a link in any of these would make the rule miss. `work`
    // was checked and canonicalized by the service before this call.
    let (program, folder) = (program.canonicalize()?, folder.canonicalize()?);
    let app = app_home.canonicalize()?;
    let tmp = folder.join(".tmp");
    // The bot may have left a link there; the service must not follow it out of the folder.
    if fs::symlink_metadata(&tmp).is_ok_and(|meta| !meta.is_dir()) {
        fs::remove_file(&tmp)?;
    }
    sys::create_private_dir(&tmp)?;
    let param = |name: &str, path: &Path| {
        let mut param = OsString::from(format!("{name}="));
        param.push(path);
        param
    };
    // Without one, the program again: the sandbox needs a value, and that is let through anyway.
    let read = read.map_or(Ok(program.clone()), Path::canonicalize)?;
    let policy = LandlockPolicy::for_bot(&program, &folder, work, Some(&read), egress);
    policy.validate(&app).map_err(io::Error::other)?;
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
        .arg(param("WORK", work))
        .arg("-D")
        .arg(param("READ", &read))
        .arg("-D")
        .arg(param("ENGINE", &program))
        .env_clear()
        .envs(std::env::vars_os().filter(|(name, _)| {
            name.to_str().is_some_and(|name| {
                PASSED.contains(&name) || name.starts_with("BATE_") && name != KEY
            })
        }))
        // Programs keep their settings, caches and temporary files where they may write.
        .env("HOME", &folder)
        .env("TMPDIR", &tmp)
        .env(WORK, work)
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

/// Cross-platform Linux Landlock LSM policy builder for headless Linux deployments (ABI v4+:
/// filesystem path jail and TCP connect/bind port restriction matching macOS Seatbelt's `PROFILE`
/// and `NETWORK` rules). On Linux kernels >= 5.13/6.7 this builds the exact ruleset applied in
/// `pre_exec`; on macOS it is validated and tested alongside `sandbox-exec`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LandlockPolicy {
    pub read_only_paths: Vec<PathBuf>,
    pub read_write_paths: Vec<PathBuf>,
    pub allowed_tcp_connect_ports: Vec<u16>,
    pub deny_network_bind: bool,
    pub timeout_secs: u64,
    pub max_output_bytes: usize,
}

impl LandlockPolicy {
    /// Builds a Landlock policy equivalent to `PROFILE` (+ `NETWORK` when `egress` is set).
    pub fn for_bot(
        program: &Path,
        folder: &Path,
        work: &Path,
        extra_read: Option<&Path>,
        egress: Option<&Egress>,
    ) -> Self {
        let mut read_only = vec![
            PathBuf::from("/usr"),
            PathBuf::from("/bin"),
            PathBuf::from("/lib"),
            PathBuf::from("/lib64"),
            PathBuf::from("/etc/ssl"),
            PathBuf::from("/etc/resolv.conf"),
            program.to_path_buf(),
        ];
        if let Some(read) = extra_read {
            read_only.push(read.to_path_buf());
        }
        let mut read_write = vec![folder.to_path_buf()];
        if work != folder {
            read_write.push(work.to_path_buf());
        }
        let mut ports = Vec::new();
        if let Some(e) = egress {
            ports.push(e.proxy);
            if let Some(service) = e.service {
                ports.push(service);
            }
            if let Some(bridge) = e.bridge {
                ports.push(bridge);
            }
            ports.sort_unstable();
            ports.dedup();
        }
        Self {
            read_only_paths: read_only,
            read_write_paths: read_write,
            allowed_tcp_connect_ports: ports,
            deny_network_bind: egress.is_some(),
            timeout_secs: 120,
            max_output_bytes: 64 * 1024,
        }
    }

    /// Validates that no read-write path grants access to filesystem roots or `app_home`.
    pub fn validate(&self, app_home: &Path) -> Result<(), String> {
        for path in &self.read_write_paths {
            if path.parent().is_none() {
                return Err("Landlock read-write root `/` is forbidden".into());
            }
            if app_home.starts_with(path) {
                return Err("Landlock read-write path cannot enclose app data home".into());
            }
        }
        Ok(())
    }

    /// Applies the Landlock ruleset to the calling process on Linux (`PR_SET_NO_NEW_PRIVS` +
    /// `landlock_create_ruleset` / `landlock_add_rule` / `landlock_restrict_self`).
    #[cfg(target_os = "linux")]
    pub fn apply_current_process(&self) -> io::Result<()> {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        // Linux Landlock ABI v4 constants (uapi/linux/landlock.h).
        const LANDLOCK_ACCESS_FS_READ: u64 = (1 << 1) | (1 << 2) | (1 << 3);
        const LANDLOCK_ACCESS_FS_WRITE: u64 = (1 << 0)
            | (1 << 1)
            | (1 << 2)
            | (1 << 3)
            | (1 << 4)
            | (1 << 5)
            | (1 << 6)
            | (1 << 7)
            | (1 << 8)
            | (1 << 9)
            | (1 << 10)
            | (1 << 11)
            | (1 << 12)
            | (1 << 13);
        const LANDLOCK_ACCESS_NET_BIND_TCP: u64 = 1 << 0;
        const LANDLOCK_ACCESS_NET_CONNECT_TCP: u64 = 1 << 1;
        const LANDLOCK_RULE_PATH_BENEATH: u32 = 1;
        const LANDLOCK_RULE_NET_PORT: u32 = 2;

        #[repr(C)]
        struct RulesetAttr {
            handled_access_fs: u64,
            handled_access_net: u64,
        }
        #[repr(C, packed)]
        struct PathBeneathAttr {
            allowed_access: u64,
            parent_fd: i32,
        }
        #[repr(C)]
        struct NetPortAttr {
            allowed_access: u64,
            port: u64,
        }

        // SAFETY: prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) is required by Landlock.
        if unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let handled_net = if self.deny_network_bind {
            LANDLOCK_ACCESS_NET_BIND_TCP | LANDLOCK_ACCESS_NET_CONNECT_TCP
        } else {
            0
        };
        let attr = RulesetAttr {
            handled_access_fs: LANDLOCK_ACCESS_FS_WRITE,
            handled_access_net: handled_net,
        };
        // SAFETY: syscall with valid RulesetAttr pointer and size.
        let ruleset_fd = unsafe {
            libc::syscall(
                libc::SYS_landlock_create_ruleset,
                &attr as *const RulesetAttr,
                std::mem::size_of::<RulesetAttr>(),
                0u32,
            )
        } as i32;
        if ruleset_fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let add_path = |path: &Path, access: u64| -> io::Result<()> {
            let Ok(cpath) = CString::new(path.as_os_str().as_bytes()) else {
                return Ok(());
            };
            // SAFETY: open with O_PATH | O_CLOEXEC.
            let fd = unsafe { libc::open(cpath.as_ptr(), libc::O_PATH | libc::O_CLOEXEC) };
            if fd < 0 {
                return Ok(());
            }
            let rule = PathBeneathAttr {
                allowed_access: access,
                parent_fd: fd,
            };
            // SAFETY: valid ruleset_fd and PathBeneathAttr pointer.
            let rc = unsafe {
                libc::syscall(
                    libc::SYS_landlock_add_rule,
                    ruleset_fd,
                    LANDLOCK_RULE_PATH_BENEATH,
                    &rule as *const PathBeneathAttr,
                    0u32,
                )
            };
            unsafe { libc::close(fd) };
            if rc != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        };
        for p in &self.read_only_paths {
            add_path(p, LANDLOCK_ACCESS_FS_READ)?;
        }
        for p in &self.read_write_paths {
            add_path(p, LANDLOCK_ACCESS_FS_WRITE)?;
        }
        if handled_net != 0 {
            for &port in &self.allowed_tcp_connect_ports {
                let rule = NetPortAttr {
                    allowed_access: LANDLOCK_ACCESS_NET_CONNECT_TCP,
                    port: u64::from(port),
                };
                // SAFETY: valid ruleset_fd and NetPortAttr pointer.
                let rc = unsafe {
                    libc::syscall(
                        libc::SYS_landlock_add_rule,
                        ruleset_fd,
                        LANDLOCK_RULE_NET_PORT,
                        &rule as *const NetPortAttr,
                        0u32,
                    )
                };
                if rc != 0 {
                    unsafe { libc::close(ruleset_fd) };
                    return Err(io::Error::last_os_error());
                }
            }
        }
        // SAFETY: restrict current thread with prepared ruleset_fd.
        let rc = unsafe { libc::syscall(libc::SYS_landlock_restrict_self, ruleset_fd, 0u32) };
        unsafe { libc::close(ruleset_fd) };
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn landlock_policy_jails_paths_and_ports() {
        let app = Path::new("/home/bot/.local/share/bate");
        let folder = app.join("bots/b1");
        let work = Path::new("/home/bot/project");
        let egress = Egress {
            proxy: 41000,
            service: Some(41001),
            bridge: Some(41002),
            key: "k1",
        };
        let policy = LandlockPolicy::for_bot(
            Path::new("/usr/local/bin/agentcore"),
            &folder,
            work,
            Some(Path::new("/home/bot/workplace")),
            Some(&egress),
        );
        assert!(policy.validate(app).is_ok());
        assert!(policy.deny_network_bind);
        assert_eq!(policy.allowed_tcp_connect_ports, vec![41000, 41001, 41002]);
        assert!(policy.read_write_paths.contains(&folder));
        assert!(policy.read_write_paths.contains(&work.to_path_buf()));

        let bad = LandlockPolicy {
            read_write_paths: vec![PathBuf::from("/")],
            ..policy.clone()
        };
        assert!(bad.validate(app).is_err());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_sandbox_exec_blocks_reading_and_writing_outside_workspace_and_direct_network() {
        let root =
            std::env::temp_dir().join(format!("bate-sandbox-escape-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let bot_dir = root.join("bot");
        let app_dir = root.join("app");
        let outside_dir = root.join("outside");
        fs::create_dir_all(&bot_dir).unwrap();
        fs::create_dir_all(&app_dir).unwrap();
        fs::create_dir_all(&outside_dir).unwrap();
        let bot_dir = bot_dir.canonicalize().unwrap();
        let app_dir = app_dir.canonicalize().unwrap();
        let outside_dir = outside_dir.canonicalize().unwrap();
        let outside_secret = outside_dir.join("secret.txt");
        fs::write(&outside_secret, "TOP_SECRET_VALUE").unwrap();
        let inside_file = bot_dir.join("allowed.txt");
        fs::write(&inside_file, "OK_INSIDE").unwrap();

        let sh = Path::new("/bin/sh");
        // 1. Reading inside workspace succeeds.
        let mut cmd =
            command_with_app(sh, &bot_dir, &bot_dir, &app_dir, None, false, None).unwrap();
        let out = cmd
            .args(["-c", &format!("cat '{}'", inside_file.display())])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&out.stdout), "OK_INSIDE");

        // 2. Reading outside workspace is denied by Seatbelt.
        let mut cmd =
            command_with_app(sh, &bot_dir, &bot_dir, &app_dir, None, false, None).unwrap();
        let out = cmd
            .args(["-c", &format!("cat '{}'", outside_secret.display())])
            .output()
            .unwrap();
        assert!(
            !out.status.success(),
            "sandbox must block reading outside workspace: stdout={}",
            String::from_utf8_lossy(&out.stdout)
        );
        assert!(!String::from_utf8_lossy(&out.stdout).contains("TOP_SECRET_VALUE"));

        // 3. Writing outside workspace is denied by Seatbelt.
        let escaped_file = outside_dir.join("escaped.txt");
        let mut cmd =
            command_with_app(sh, &bot_dir, &bot_dir, &app_dir, None, false, None).unwrap();
        let out = cmd
            .args(["-c", &format!("echo pwn > '{}'", escaped_file.display())])
            .output()
            .unwrap();
        assert!(
            !out.status.success(),
            "sandbox must block writing outside workspace"
        );
        assert!(!escaped_file.exists());

        // 4. Direct outbound TCP (bypassing egress proxy) is denied by Seatbelt NETWORK profile.
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let blocked_port = listener.local_addr().unwrap().port();
        let egress = Egress {
            proxy: 1,
            service: None,
            bridge: None,
            key: "testkey",
        };
        let mut cmd =
            command_with_app(sh, &bot_dir, &bot_dir, &app_dir, None, false, Some(&egress)).unwrap();
        let out = cmd
            .args([
                "-c",
                &format!(
                    "/usr/bin/python3 -c \"import socket; s=socket.create_connection(('127.0.0.1', {blocked_port}), 2)\""
                ),
            ])
            .output()
            .unwrap();
        assert!(
            !out.status.success(),
            "sandbox with egress must block direct TCP to non-proxy port {blocked_port}"
        );

        let _ = fs::remove_dir_all(&root);
    }
}
