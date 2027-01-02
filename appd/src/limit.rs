//! The folder limit: a bot's engine, and everything it starts, is kept inside the bot's folder
//! and the folder of its project by the operating system (macOS `sandbox-exec`), not by the
//! engine's good behaviour.

use crate::paths;
use proto::dir::real_path;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::LazyLock;

/// Everything is allowed except what is named here. Later rules win.
/// - Writing: only inside the bot's folder and its project's folder.
/// - Reading: not the users' files, other disks, temporary files, logs, Homebrew's data, other
///   terminals' input, or the service's own data (other bots, stored connector secrets); the
///   bot's folder, project folder, engine program and the one more folder named for the run
///   (a workplace's) are let through again.
/// - No way round through another program: no Apple events, no opening apps, no launchd jobs,
///   no signals to or looks at processes outside (their numbers can be listed: the engine needs
///   that to find what its agent started, and end it), no drivers, no shared memory, no preferences (the preferences service writes into the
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
(allow file-read* (subpath (param "SPEECH")))
(allow file-read* file-write* (subpath (param "FOLDER")))
(allow file-read* file-write* (subpath (param "WORK")))
(allow file-write* (literal "/dev/null") (literal "/dev/tty") (literal "/dev/dtracehelper"))
(deny appleevent-send lsopen job-creation)
(deny user-preference*)
(deny signal process-info*)
(allow signal process-info* (target same-sandbox))
(allow process-info-listpids)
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
  (global-name "com.apple.usymptomsd")
  (global-name "com.apple.audio.AudioComponentRegistrar"))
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
(allow network-outbound (remote ip (string-append "localhost:" (param "CRED_PROXY"))))
(deny network-inbound (local ip))
(deny network-bind (local ip))
(deny mach-lookup
  (global-name "com.apple.dnssd.service")
  (global-name "com.apple.SystemConfiguration.DNSConfiguration")
  (global-name "com.apple.networkd")
  (global-name "com.apple.nehelper"))
"#;

/// Added for a program of the service that only looks at a folder a bot may write: it changes
/// nothing, connects to nothing and starts no other program, whatever it finds in the folder.
// As above, a plain deny leaves the sockets that were allowed by name: they are denied by name.
const LOOK: &str = r#"
(deny file-write* (subpath "/"))
(allow file-write* (literal "/dev/null"))
(deny network*)
(deny network-outbound (remote unix-socket (subpath (param "FOLDER"))))
(deny network-outbound (remote unix-socket
  (path-literal "/private/var/run/mDNSResponder") (path-literal "/private/var/run/syslog")))
(deny mach-lookup)
(deny process-exec*)
(allow process-exec (literal (param "ENGINE")))
"#;

/// Where a limited process may connect, and how it is told to use it.
pub struct Egress<'a> {
    /// The service's proxy (`egress`).
    pub proxy: u16,
    /// The service's own port, for an engine's tools; a program has no use for it.
    pub service: Option<u16>,
    /// The bot's per-session loopback MCP bridge port, for installed ACP agents.
    pub bridge: Option<u16>,
    /// The service's loopback blind credential-swapping proxy port, for HTTP connectors.
    pub cred_proxy: Option<u16>,
    /// The proxy's user name for this process: the service says which hosts it may reach.
    pub key: &'a str,
}

/// The model server's key: no engine gets it in its environment. The service hands it over for
/// each model call.
pub(crate) const KEY: &str = "BATE_MODEL_API_KEY";

/// The fallback model server's key: the engine reads it, nothing else the service starts may.
pub const FALLBACK_KEY: &str = "BATE_FALLBACK_API_KEY";

/// The release signing key: never crosses into any child process.
pub(crate) const UPDATE_KEY: &str = "BATE_UPDATE_KEY";

/// The `BATE_*` settings an engine itself reads. Other `BATE_*` variables belong to the service
/// (signing keys, channel endpoints, internal test hooks) and must not cross into limited
/// processes.
const ENGINE_SETTINGS: &[&str] = &[
    "BATE_MODEL",
    "BATE_MODEL_CONTEXT",
    "BATE_MODEL_IDLE_MS",
    "BATE_MODEL_RETRY_MS",
    "BATE_CHECK_MS",
    "BATE_WEB_FETCH_ALLOW_LOCAL",
    "BATE_WEB_SEARCH_SERVICE_URL",
    // Cross-provider failover, which the engine calls itself. Callers that start anything other
    // than the engine (prechecks, project servers) remove `FALLBACK_KEY` again.
    "BATE_FALLBACK_URL",
    "BATE_FALLBACK_MODEL",
    "BATE_FALLBACK_API",
    FALLBACK_KEY,
    "BATE_FALLBACK_ON",
    "BATE_FALLBACK_THRESHOLD",
    "BATE_FALLBACK_COOLDOWN_MS",
];

/// `ENGINE_SETTINGS` and every deadline's variable.
static ALLOWED_BATE: LazyLock<Vec<&str>> =
    LazyLock::new(|| [ENGINE_SETTINGS, proto::deadlines::VARS].concat());

/// Where the engine is told its working folder.
const WORK: &str = "BATE_WORK_DIR";

/// Whether environment variable `name` may cross from the service into a limited process.
fn allowed_env(name: &str) -> bool {
    if name == FALLBACK_KEY {
        return true;
    }
    !proto::safety::is_sensitive_env_name(name)
        && (proto::safety::is_base_env_name(name) || ALLOWED_BATE.contains(&name))
}

/// The speech models beside the engine `program` in the app, which its reader of recordings opens;
/// the program again where there are none.
fn speech_models(program: &Path) -> PathBuf {
    program
        .parent()
        .and_then(Path::parent)
        .map(|dir| dir.join("Resources/speech"))
        .filter(|dir| dir.is_dir())
        .unwrap_or_else(|| program.to_owned())
}

/// Creates or opens `folder/.tmp` without following symlinks and forces mode `0o700` on the
/// opened directory descriptor.
fn prepare_tmp(folder: &Path) -> io::Result<PathBuf> {
    let dir = proto::dir::Dir::open(folder)?;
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

/// Maximum number of extra host folders a single bot may mount inside its sandbox.
pub const MAX_EXTRA_FOLDERS: usize = 16;

/// An additional host folder granted to a sandboxed bot process.
/// Defaults to `read_only: true` via [`ExtraFolder::read_only`] so extra mounts cannot write
/// outside the bot's folder and project folder unless explicitly allowed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtraFolder {
    pub path: PathBuf,
    pub read_only: bool,
}

impl ExtraFolder {
    /// Creates a read-only extra folder entry.
    pub fn read_only(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            read_only: true,
        }
    }
}

/// Exact lowercase path-segment sequences corresponding to sensitive credential stores that
/// must never be mounted into a sandboxed bot process.
const SENSITIVE_SEGMENTS: &[&[&str]] = &[
    &[".ssh"],
    &["library", "keychains"],
    &[".aws"],
    &[".gnupg"],
    &[".kube"],
    &[".config", "gcloud"],
    &["etc", "shadow"],
    &["etc", "master.passwd"],
];

/// Entries of a read-write extra folder that run code later outside the sandbox (a git hook, a
/// shell or editor setting), at any depth below the folder. Writes to them stay denied. `*` stands for one or more path
/// segments, so `.git/modules/*/hooks` covers nested submodules.
const WRITE_PROTECTED: &[&[&str]] = &[
    &[".git", "hooks"],
    &[".git", "config"],
    &[".git", "commondir"],
    &[".git", "modules", "*", "hooks"],
    &[".git", "modules", "*", "config"],
    &[".envrc"],
    &[".zshrc"],
    &[".zprofile"],
    &[".bashrc"],
    &[".bash_profile"],
    &[".profile"],
    &[".vscode"],
    &[".idea"],
    &[".mcp.json"],
];

/// Credential places that stay unreadable at any depth inside an extra folder: the one-segment
/// entries of [`SENSITIVE_SEGMENTS`], plus the files that hold secrets in a project.
fn credential_names() -> impl Iterator<Item = &'static str> {
    SENSITIVE_SEGMENTS
        .iter()
        .filter_map(|segments| match segments {
            [one] => Some(*one),
            _ => None,
        })
        .chain([".netrc", ".env"])
}

/// The protected entry names `bot_info` shows for an extra folder: the credential places, and
/// for a read-write folder also the entries whose writes stay denied. Empty where the limit
/// does not enforce them (only the macOS limit does).
pub fn protected_names(read_only: bool) -> Vec<String> {
    if !cfg!(target_os = "macos") {
        return Vec::new();
    }
    let writes = WRITE_PROTECTED.iter().filter(|_| !read_only);
    writes
        .map(|segments| segments.join("/"))
        .chain(credential_names().map(str::to_owned))
        .collect()
}

/// Escapes a string for use as literal text inside a Seatbelt regular expression.
fn escape_regex(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if "\\.^$*+?()[]{}|".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Renders `(deny <op> (regex ...))` for `entry` (segments, `*` for one or more segments) below
/// `folder`, at any depth when `anywhere`.
fn deny_entry(rules: &mut String, op: &str, folder: &str, segments: &[&str], anywhere: bool) {
    let mut re = format!("^{}/", escape_regex(folder));
    if anywhere {
        re.push_str("(.*/)?");
    }
    let parts: Vec<String> = segments
        .iter()
        .map(|s| {
            if *s == "*" {
                ".+".into()
            } else {
                escape_regex(s)
            }
        })
        .collect();
    re.push_str(&parts.join("/"));
    re.push_str("(/.*)?$");
    let _ = writeln!(rules, "(deny {op} (regex \"{}\"))", escape_sbpl_string(&re));
}

/// Escapes a string for embedding inside a Seatbelt SBPL double-quoted string literal.
pub fn escape_sbpl_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            _ => out.push(ch),
        }
    }
    out
}

/// Validates an extra folder path before it is rendered into Seatbelt SBPL rules.
///
/// Rejects relative paths, non-UTF-8 paths, empty paths, control characters (including NUL, CR,
/// and LF), parent-directory (`..`) components, the filesystem root (`/`), and sensitive
/// credential directories (matched by exact path segments, case-insensitively for macOS).
pub fn validate_extra_folder(path: &Path) -> Result<String, String> {
    let raw = path
        .to_str()
        .ok_or_else(|| "extra folder path must be valid UTF-8".to_owned())?;
    if raw.is_empty() {
        return Err("extra folder path must not be empty".to_owned());
    }
    if raw.chars().any(char::is_control) {
        return Err("extra folder path must not contain control characters".to_owned());
    }
    if !path.is_absolute() {
        return Err("extra folder path must be absolute".to_owned());
    }
    let mut segments = Vec::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                return Err("extra folder path must not contain `..`".to_owned());
            }
            Component::Normal(part) => {
                let segment = part
                    .to_str()
                    .ok_or_else(|| "extra folder path must be valid UTF-8".to_owned())?;
                segments.push(segment.to_ascii_lowercase());
            }
            Component::RootDir | Component::CurDir | Component::Prefix(_) => {}
        }
    }
    if segments.is_empty() {
        return Err("extra folder path cannot be `/`".to_owned());
    }
    if matches!(
        segments.as_slice(),
        [a] if a == "users" || a == "home" || a == "root"
    ) || matches!(
        segments.as_slice(),
        [a, _] if a == "users" || a == "home"
    ) {
        return Err("extra folder path cannot be a home directory".to_owned());
    }
    for blocked in SENSITIVE_SEGMENTS {
        if segments.windows(blocked.len()).any(|window| {
            window
                .iter()
                .zip(blocked.iter())
                .all(|(a, b)| a.as_str() == *b)
        }) {
            return Err(format!(
                "extra folder path `{raw}` points into a sensitive credential directory"
            ));
        }
    }
    Ok(raw.trim_end_matches('/').to_owned())
}

/// Whether `folder` is above a known credential location (under the user's home, or the system's).
fn holds_credentials(folder: &Path, user: Option<&Path>) -> bool {
    let lower = |p: &Path| -> Vec<String> {
        p.components()
            .map(|c| c.as_os_str().to_string_lossy().to_ascii_lowercase())
            .collect()
    };
    let folder = lower(folder);
    let roots = [user, Some(Path::new("/")), Some(Path::new("/private"))];
    SENSITIVE_SEGMENTS.iter().any(|blocked| {
        roots.iter().flatten().any(|root| {
            let mut credential = lower(root);
            credential.extend(blocked.iter().map(|part| (*part).to_owned()));
            credential.starts_with(&folder)
        })
    })
}

/// Whether `folder` is the user's home or above it. The data volume, where the home is, counts:
/// `real_path` names what is on it from `/`, so its own path holds no other.
fn above_the_home(folder: &Path, user: Option<&Path>) -> bool {
    folder.parent().is_none()
        || user.is_some_and(|home| home.starts_with(folder))
        || cfg!(target_os = "macos") && Path::new("/System/Volumes/Data").starts_with(folder)
}

/// Why `folder` cannot be mounted as an extra folder, for a user whose home is `user` and a
/// service whose data is in `app`.
fn refused_extra_folder(folder: &Path, user: Option<&Path>, app: &Path) -> Option<&'static str> {
    if above_the_home(folder, user) {
        Some("your home folder, or a folder above it, cannot be mounted as an extra folder")
    } else if holds_credentials(folder, user) {
        Some("that folder holds credential folders and cannot be mounted as an extra folder")
    } else if app.starts_with(folder) {
        Some("that folder holds Bate's own data")
    } else if folder.starts_with(app) {
        Some("a folder inside Bate's own data cannot be mounted as an extra folder")
    } else {
        None
    }
}

/// Validates and canonicalizes a user-chosen extra folder path.
///
/// Expands a leading `~/`, checks the path before and after canonicalization so symlinks cannot
/// escape into sensitive directories, the user's home root, or Bate's own data directory, and
/// ensures the resolved target exists and is a directory.
pub fn resolve_extra_folder(chosen: &str) -> Result<PathBuf, String> {
    let user = std::env::var_os("HOME").map(PathBuf::from);
    resolve_extra_folder_with_homes(chosen, user.as_deref(), &paths::home())
}

fn resolve_extra_folder_with_homes(
    chosen: &str,
    user: Option<&Path>,
    app: &Path,
) -> Result<PathBuf, String> {
    if chosen.is_empty() {
        return Err("extra folder path must not be empty".to_owned());
    }
    if chosen.chars().any(char::is_control) {
        return Err("extra folder path must not contain control characters".to_owned());
    }
    if chosen == "~" {
        return Err("extra folder path cannot be a home directory".to_owned());
    }
    let expanded = if let Some(rest) = chosen.strip_prefix("~/") {
        let Some(home) = user else {
            return Err("cannot expand `~/` without HOME".to_owned());
        };
        if rest.is_empty() || rest.chars().all(|c| c == '/') {
            return Err("extra folder path cannot be a home directory".to_owned());
        }
        home.join(rest)
    } else {
        PathBuf::from(chosen)
    };
    validate_extra_folder(&expanded)?;
    let canonical = real_path(&expanded).map_err(|e| format!("{}: {e}", expanded.display()))?;
    if !canonical.is_dir() {
        return Err(format!("{} is not a folder", canonical.display()));
    }
    validate_extra_folder(&canonical)?;
    let real = |p: &Path| real_path(p).unwrap_or_else(|_| p.to_path_buf());
    let user_real = user.map(real);
    let app_real = real(app);
    if let Some(why) = refused_extra_folder(&canonical, user_real.as_deref(), &app_real) {
        return Err(why.to_owned());
    }
    Ok(canonical)
}

/// Renders escaped Seatbelt SBPL subpath allow rules for `folders`.
///
/// Every validated folder receives `(allow file-read* (subpath "..."))`. Only folders with
/// `read_only == false` also receive `(allow file-write* (subpath "..."))`; the base profile
/// starts with `(deny file-write*)`, so read-only folders cannot be written.
///
/// The denials come after every grant (the last matching rule wins, and one folder may hold
/// another): credential places inside a folder stay unreadable, and in a read-write folder the
/// entries in [`WRITE_PROTECTED`] stay unwritable, including ones made later. Neither these, nor
/// the credential places, nor a `.git` entry can be moved away.
pub fn extra_folder_rules(folders: &[ExtraFolder]) -> Result<String, String> {
    let mut rules = String::new();
    let mut validated_paths = Vec::with_capacity(folders.len());
    for folder in folders {
        let validated = validate_extra_folder(&folder.path)?;
        let escaped = escape_sbpl_string(&validated);
        let _ = writeln!(rules, "(allow file-read* (subpath \"{escaped}\"))");
        if !folder.read_only {
            let _ = writeln!(rules, "(allow file-write* (subpath \"{escaped}\"))");
        }
        validated_paths.push(validated);
    }
    for (folder, validated) in folders.iter().zip(&validated_paths) {
        for name in credential_names() {
            deny_entry(&mut rules, "file-read*", validated, &[name], true);
            if !folder.read_only {
                // Under another name it would be read.
                deny_entry(&mut rules, "file-write-unlink", validated, &[name], true);
            }
        }
        if !folder.read_only {
            // The `.git` entry itself, and not what is in it: what it leads to stays what it was.
            // So no `.git` file is written, which would name other hooks and settings, and with it
            // no worktree is made inside the folder. Removing such a file is allowed, for
            // `git worktree remove`.
            let git = format!("^{}/(.*/)?\\.git$", escape_regex(validated));
            let git = escape_sbpl_string(&git);
            let _ = writeln!(rules, "(deny file-write* (regex \"{git}\"))");
            let _ = writeln!(
                rules,
                "(allow file-write-unlink (require-all (regex \"{git}\") (vnode-type REGULAR-FILE)))"
            );
            for segments in WRITE_PROTECTED {
                deny_entry(&mut rules, "file-write*", validated, segments, true);
            }
        }
    }
    Ok(rules)
}

/// Renders escaped Seatbelt SBPL literal read-only rules for specific files (such as an
/// installed CLI binary or the `appd` executable for `appd mcp serve`). Never grants writes or
/// directory traversal (`subpath`).
pub fn extra_read_file_rules(files: &[PathBuf]) -> Result<String, String> {
    let mut rules = String::new();
    for file in files {
        let validated = validate_extra_folder(file)?;
        let escaped = escape_sbpl_string(&validated);
        let _ = writeln!(rules, "(allow file-read* (literal \"{escaped}\"))");
    }
    Ok(rules)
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
    command_with_extra_folders(program, folder, work, read, &[], whole_disk, egress)
}

/// Like [`command`], also granting validated `extra_folders` inside the Seatbelt profile.
pub fn command_with_extra_folders(
    program: &Path,
    folder: &Path,
    work: &Path,
    read: Option<&Path>,
    extra_folders: &[ExtraFolder],
    whole_disk: bool,
    egress: Option<&Egress>,
) -> io::Result<Command> {
    command_with_extra_paths(
        program,
        folder,
        work,
        read,
        extra_folders,
        &[],
        whole_disk,
        egress,
    )
}

/// Like [`command_with_extra_folders`], also granting validated single-file read-only literals
/// (`extra_read_files`, e.g., a direct-CLI binary and `appd` for `appd mcp serve`).
#[allow(clippy::too_many_arguments)]
pub fn command_with_extra_paths(
    program: &Path,
    folder: &Path,
    work: &Path,
    read: Option<&Path>,
    extra_folders: &[ExtraFolder],
    extra_read_files: &[PathBuf],
    whole_disk: bool,
    egress: Option<&Egress>,
) -> io::Result<Command> {
    command_inner(
        program,
        folder,
        work,
        &paths::home(),
        read,
        extra_folders,
        extra_read_files,
        whole_disk,
        egress,
    )
}

#[cfg(test)]
pub(crate) fn command_with_app(
    program: &Path,
    folder: &Path,
    work: &Path,
    app_home: &Path,
    read: Option<&Path>,
    whole_disk: bool,
    egress: Option<&Egress>,
) -> io::Result<Command> {
    command_inner(
        program,
        folder,
        work,
        app_home,
        read,
        &[],
        &[],
        whole_disk,
        egress,
    )
}

#[allow(clippy::too_many_arguments)]
fn command_inner(
    program: &Path,
    folder: &Path,
    work: &Path,
    app_home: &Path,
    read: Option<&Path>,
    extra_folders: &[ExtraFolder],
    extra_read_files: &[PathBuf],
    whole_disk: bool,
    egress: Option<&Egress>,
) -> io::Result<Command> {
    if whole_disk {
        if crate::vault::protected().is_some() {
            return Err(io::Error::other(
                "nothing is started with the whole disk while a notes vault is set",
            ));
        }
        if egress.is_some() {
            return Err(io::Error::other(
                "the network limit is the system's: not with the whole disk",
            ));
        }
        let mut command = Command::new(program);
        proto::safety::apply_child_env(&mut command, &ALLOWED_BATE);
        command.current_dir(folder).env(WORK, work);
        return Ok(command);
    }
    sandbox_command_with_extra(
        program,
        folder,
        work,
        read,
        extra_folders,
        extra_read_files,
        app_home,
        egress,
    )
}

#[cfg(test)]
fn sandbox_command(
    program: &Path,
    folder: &Path,
    work: &Path,
    read: Option<&Path>,
    app: &Path,
    egress: Option<&Egress>,
) -> io::Result<Command> {
    sandbox_command_with_extra(program, folder, work, read, &[], &[], app, egress)
}

#[allow(clippy::too_many_arguments)]
fn sandbox_command_with_extra(
    program: &Path,
    folder: &Path,
    work: &Path,
    read: Option<&Path>,
    extra_folders: &[ExtraFolder],
    extra_read_files: &[PathBuf],
    app: &Path,
    egress: Option<&Egress>,
) -> io::Result<Command> {
    if extra_folders.len() > MAX_EXTRA_FOLDERS {
        return Err(io::Error::other(format!(
            "at most {MAX_EXTRA_FOLDERS} extra folders per bot"
        )));
    }
    let app = real_path(app)?;
    let user_home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .map(|p| real_path(&p).unwrap_or(p));
    // Validate extra folders before and after canonicalization so symlinks cannot escape into
    // sensitive credential directories, home root, or Bate's own data, and Seatbelt sees real paths.
    let mut resolved_extra = Vec::with_capacity(extra_folders.len());
    for extra in extra_folders {
        validate_extra_folder(&extra.path).map_err(io::Error::other)?;
        let canonical = real_path(&extra.path)?;
        // The stored path was canonical when it was chosen. A different one now means a link
        // was put in its place (or in a parent): the grant was for the folder the person saw.
        if canonical != extra.path {
            return Err(io::Error::other(format!(
                "extra folder {} now resolves to {}: choose it again",
                extra.path.display(),
                canonical.display()
            )));
        }
        if !canonical.is_dir() {
            return Err(io::Error::other(format!(
                "{} is not a folder",
                canonical.display()
            )));
        }
        validate_extra_folder(&canonical).map_err(io::Error::other)?;
        if let Some(why) = refused_extra_folder(&canonical, user_home.as_deref(), &app) {
            return Err(io::Error::other(why));
        }
        let entry = if extra.read_only {
            ExtraFolder::read_only(canonical)
        } else {
            ExtraFolder {
                path: canonical,
                read_only: false,
            }
        };
        resolved_extra.push(entry);
    }
    let extra_rules = extra_folder_rules(&resolved_extra).map_err(io::Error::other)?;
    // The system compares real paths: a link in any of these would make the rule miss.
    let (program, folder, work) = (real_path(program)?, real_path(folder)?, real_path(work)?);
    let mut resolved_read_files = Vec::with_capacity(extra_read_files.len());
    for file in extra_read_files {
        validate_extra_folder(file).map_err(io::Error::other)?;
        let canonical = real_path(file)?;
        validate_extra_folder(&canonical).map_err(io::Error::other)?;
        if canonical.starts_with(&app) && !canonical.starts_with(&folder) {
            return Err(io::Error::other(
                "extra read file cannot point inside Bate's service data directory",
            ));
        }
        if !resolved_read_files.contains(&canonical) {
            resolved_read_files.push(canonical);
        }
    }
    let extra_file_rules = extra_read_file_rules(&resolved_read_files).map_err(io::Error::other)?;
    let tmp = prepare_tmp(&folder)?;
    // Without one, the program again: the sandbox needs a value, and that is let through anyway.
    let read = read.map_or(Ok(program.clone()), real_path)?;
    let mut policy = LandlockPolicy::for_bot(&program, &folder, &work, Some(&read), egress)
        .with_extra_folders(&resolved_extra);
    policy
        .read_only_paths
        .extend(resolved_read_files.iter().cloned());
    policy.validate(&app).map_err(io::Error::other)?;
    let mut command = Command::new("/usr/bin/sandbox-exec");
    // The notes vault: closed before this process's own grants, so that only a folder the
    // person added reads it, and after them, so that nothing writes it.
    let vault = crate::vault::protected();
    let (closed, kept) =
        vault.map_or_else(Default::default, |v| (v.rules_before(), v.rules_after()));
    let network = if egress.is_some() { NETWORK } else { "" };
    let profile = [
        PROFILE,
        &closed,
        &extra_rules,
        &extra_file_rules,
        &kept,
        network,
    ]
    .concat();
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
        .arg(param("SPEECH", &speech_models(&program)))
        .arg("-D")
        .arg(param("ENGINE", &program))
        .env_clear()
        .envs(std::env::vars_os().filter(|(name, _)| name.to_str().is_some_and(allowed_env)))
        // Programs keep their settings, caches and temporary files where they may write.
        .env("HOME", &folder)
        .envs(user_home.map(|home| (proto::paths::PERSON_HOME, home)))
        .env("TMPDIR", &tmp)
        .env(WORK, &work)
        .current_dir(&folder);
    if let Some(e) = egress {
        // Without a service port, the proxy's again: the sandbox needs a value.
        let ports = [
            ("PROXY", e.proxy),
            ("SERVICE", e.service.unwrap_or(e.proxy)),
            ("BRIDGE", e.bridge.unwrap_or(e.proxy)),
            ("CRED_PROXY", e.cred_proxy.unwrap_or(e.proxy)),
        ];
        for (name, port) in ports {
            command.arg("-D").arg(format!("{name}={port}"));
        }
        let proxy = format!("http://{}:x@127.0.0.1:{}", e.key, e.proxy);
        for name in proto::safety::PROXY_ENV {
            command.env(name, &proxy);
        }
    }
    command.arg(&program);
    Ok(command)
}

/// A parameter of a sandbox profile, as `sandbox-exec -D` takes it.
fn param(name: &str, path: &Path) -> OsString {
    let mut param = OsString::from(format!("{name}="));
    param.push(path);
    param
}

/// The command that starts `program` to look at `folder` (see [`LOOK`]), with an empty
/// environment. There is no way to have it without the sandbox.
pub fn look(program: &Path, folder: &Path) -> io::Result<Command> {
    let home = paths::home();
    let app = real_path(&home).unwrap_or(home);
    let (program, folder) = (real_path(program)?, real_path(folder)?);
    let mut command = Command::new("/usr/bin/sandbox-exec");
    command.env_clear().arg("-p").arg([PROFILE, LOOK].concat());
    for (name, path) in [
        ("FOLDER", &folder),
        ("WORK", &folder),
        ("APP", &app),
        ("READ", &program),
        ("SPEECH", &program),
        ("ENGINE", &program),
    ] {
        command.arg("-D").arg(param(name, path));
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
    let folder = real_path(&chosen).map_err(|e| format!("{}: {e}", chosen.display()))?;
    if !folder.is_dir() {
        return Err(format!("{} is not a folder", folder.display()));
    }
    let real = |path: PathBuf| real_path(&path).unwrap_or(path);
    match refused(&folder, user.map(real).as_deref(), &real(paths::home())) {
        Some(why) => Err(why.into()),
        None => Ok(folder),
    }
}

/// Why `folder` cannot be a project's, for a user whose home is `user` and a service whose
/// data is in `app`.
fn refused(folder: &Path, user: Option<&Path>, app: &Path) -> Option<&'static str> {
    if above_the_home(folder, user) {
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
            if let Some(cred_proxy) = e.cred_proxy {
                ports.push(cred_proxy);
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

    /// Adds validated extra host folders to the Landlock policy, whole. Landlock cannot deny
    /// below a granted folder, so the protected entries of an extra folder (see
    /// [`protected_names`]) are enforced by the macOS limit only.
    pub fn with_extra_folders(mut self, extra_folders: &[ExtraFolder]) -> Self {
        for extra in extra_folders {
            if extra.read_only {
                self.read_only_paths.push(extra.path.clone());
            } else {
                self.read_write_paths.push(extra.path.clone());
            }
        }
        self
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
            // SAFETY: `fd` was opened above and is closed once, here.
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
                    // SAFETY: `ruleset_fd` is ours and is closed once, on this error path.
                    unsafe { libc::close(ruleset_fd) };
                    return Err(io::Error::last_os_error());
                }
            }
        }
        // SAFETY: restrict current thread with prepared ruleset_fd.
        let rc = unsafe { libc::syscall(libc::SYS_landlock_restrict_self, ruleset_fd, 0u32) };
        // SAFETY: `ruleset_fd` is ours and is not used after this.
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
    fn a_program_that_looks_at_a_folder_changes_connects_to_and_starts_nothing() {
        let dir = TempDir::new("look");
        let folder = dir.join("bot");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("a"), "one\n").unwrap();
        fs::write(dir.join("other"), "two\n").unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let script = format!(
            "read l < a; echo \"$l\"; echo x > made; /usr/bin/touch touched; \
             read l < ../other && echo \"$l\"; (exec 3<>/dev/tcp/127.0.0.1/{port}) && echo in"
        );
        let out = look(Path::new("/bin/bash"), &folder)
            .unwrap()
            .args(["-c", &script])
            .current_dir(&folder)
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            "one\n",
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(!folder.join("made").exists() && !folder.join("touched").exists());
        assert!(listener.accept().is_err());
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
            cred_proxy: Some(41003),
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
        assert_eq!(
            policy.allowed_tcp_connect_ports,
            vec![41000, 41001, 41002, 41003]
        );
        assert!(policy.read_write_paths.contains(&folder));
        assert!(policy.read_write_paths.contains(&work.to_path_buf()));

        let bad = LandlockPolicy {
            read_write_paths: vec![PathBuf::from("/")],
            ..policy.clone()
        };
        assert!(bad.validate(app).is_err());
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
            "BATE_FALLBACK_URL",
            "BATE_FALLBACK_API_KEY",
        ] {
            assert!(allowed_env(allowed), "{allowed} should be allowed");
        }
        for deadline in proto::deadlines::VARS {
            assert!(allowed_env(deadline), "{deadline} should be allowed");
        }
        for blocked in [
            "BATE_MODEL_API_KEY",
            "BATE_UPDATE_KEY",
            "BATE_UPDATE_PUBKEY",
            "BATE_UPDATE_FEED",
            "BATE_UPDATE_INSTALL_DIR",
            "BATE_OSASCRIPT",
            "BATE_SHORTCUTS",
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
        // Even in whole-disk mode only the base list and the engine settings are passed.
        let tmp = TempDir::new("whole-disk-env");
        let cmd = command(Path::new("/bin/sh"), &tmp.0, &tmp.0, None, true, None).unwrap();
        let envs: Vec<(&OsStr, Option<&OsStr>)> = cmd.get_envs().collect();
        for (k, v) in &envs {
            if v.is_some() {
                assert!(
                    allowed_env(&k.to_string_lossy()) || *k == OsStr::new(WORK),
                    "whole-disk mode passed {k:?}"
                );
            }
        }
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
            cred_proxy: None,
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
            cred_proxy: None,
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

    #[test]
    fn sbpl_string_escaping_protects_quotes_and_backslashes() {
        assert_eq!(escape_sbpl_string("/Users/alice/docs"), "/Users/alice/docs");
        assert_eq!(
            escape_sbpl_string(r#"/Users/alice/my "quoted" \ folder"#),
            r#"/Users/alice/my \"quoted\" \\ folder"#
        );
    }

    #[test]
    fn extra_folder_rules_emit_read_only_and_read_write_with_escaping() {
        let ro = ExtraFolder::read_only(r#"/Users/alice/ref "docs" \ v1"#);
        let rw = ExtraFolder {
            path: PathBuf::from("/Users/alice/shared work/"),
            read_only: false,
        };

        let ro_rules = extra_folder_rules(std::slice::from_ref(&ro)).unwrap();
        assert!(ro_rules.starts_with(
            "(allow file-read* (subpath \"/Users/alice/ref \\\"docs\\\" \\\\ v1\"))\n"
        ));
        assert!(!ro_rules.contains("file-write*"));
        assert!(!ro_rules.contains("(allow file-write*"));

        let combined = extra_folder_rules(&[ro, rw]).unwrap();
        let grants = concat!(
            "(allow file-read* (subpath \"/Users/alice/ref \\\"docs\\\" \\\\ v1\"))\n",
            "(allow file-read* (subpath \"/Users/alice/shared work\"))\n",
            "(allow file-write* (subpath \"/Users/alice/shared work\"))\n",
        );
        assert!(combined.starts_with(grants), "grants come before denials");
        let denials = &combined[grants.len()..];
        // The one thing given back: a `.git` file can be removed.
        assert_eq!(denials.matches("(allow").count(), 1, "{denials}");
        // Write denials only for the read-write folder.
        // Each protected place, and the `.git` of the folder itself.
        assert_eq!(
            denials.matches("deny file-write*").count(),
            WRITE_PROTECTED.len() + 1
        );
        assert!(!denials.contains("deny file-write* (regex \"^/Users/alice/ref"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_sandbox_exec_keeps_code_running_entries_of_a_writable_folder_read_only() {
        let root = TempDir::new("extra-protected");
        let canon = root.0.canonicalize().unwrap();
        let (app, bot, rw) = (canon.join("app"), canon.join("bot"), canon.join("repo"));
        for dir in [
            &app,
            &bot,
            &rw.join(".git/hooks"),
            &rw.join(".git/modules/sub/hooks"),
            &rw.join(".ssh"),
        ] {
            fs::create_dir_all(dir).unwrap();
        }
        fs::write(rw.join(".git/config"), "[core]\n").unwrap();
        fs::write(rw.join(".ssh/id"), "KEY").unwrap();
        let extras = [ExtraFolder {
            path: rw.clone(),
            read_only: false,
        }];
        let sh = |script: &str| {
            sandbox_command_with_extra(
                Path::new("/bin/sh"),
                &bot,
                &bot,
                None,
                &extras,
                &[],
                &app,
                None,
            )
            .unwrap()
            .args(["-c", script])
            .output()
            .unwrap()
            .status
            .success()
        };
        let at = |rel: &str| rw.join(rel).display().to_string();

        assert!(sh(&format!("echo ok > '{}'", at("work.txt"))));
        assert!(sh(&format!("echo ok > '{}'", at(".git/index"))));
        assert!(!sh(&format!("echo x > '{}'", at(".git/hooks/pre-commit"))));
        assert!(!sh(&format!("echo x >> '{}'", at(".git/config"))));
        assert!(!sh(&format!(
            "echo x > '{}'",
            at(".git/modules/sub/hooks/post-merge")
        )));
        assert!(!sh(&format!("echo x > '{}'", at(".envrc"))));
        assert!(!sh(&format!("mkdir '{}'", at(".vscode"))));
        assert!(!rw.join(".git/hooks/pre-commit").exists());
        assert!(!rw.join(".envrc").exists());
        // An entry made after the start is just as protected.
        fs::remove_dir_all(rw.join(".git/hooks")).unwrap();
        assert!(!sh(&format!("mkdir -p '{}'", at(".git/hooks"))));
        fs::create_dir(rw.join(".git/hooks")).unwrap();
        assert!(!sh(&format!("echo x > '{}'", at(".git/hooks/pre-push"))));
        // Nested repositories, also ones made after the start, are protected; other writes work.
        fs::create_dir_all(rw.join("pkg/.git/hooks")).unwrap();
        assert!(!sh(&format!("echo x > '{}'", at("pkg/.git/hooks/x"))));
        assert!(!sh(&format!("echo x >> '{}'", at("pkg/.git/config"))));
        assert!(sh(&format!(
            "mkdir -p '{}' && echo ok > '{}'",
            at("later/src"),
            at("later/src/a.rs")
        )));
        assert!(!sh(&format!("mkdir -p '{}'", at("later/.git/hooks"))));
        assert!(sh(&format!("echo ok > '{}'", at("pkg/lib.rs"))));
        // What a `.git` entry leads to stays what it was.
        for script in [
            format!("mv '{}' '{}'", at(".git"), at("g")),
            format!("echo x > '{}'", at(".git/commondir")),
            format!("echo x > '{}'", at(".git/modules/sub/config")),
            format!("echo x > '{}'", at("later/.git")),
        ] {
            assert!(!sh(&script), "{script}");
        }
        // A `.git` file, as a worktree has one: nothing takes its place, and it can be removed.
        fs::create_dir_all(rw.join("wt")).unwrap();
        fs::write(rw.join("wt/.git"), "gitdir: real\n").unwrap();
        fs::write(rw.join("evil"), "gitdir: evil\n").unwrap();
        for script in [
            format!("mv -f '{}' '{}'", at("evil"), at("wt/.git")),
            format!("echo x > '{}'", at("wt/.git")),
        ] {
            assert!(!sh(&script), "{script}");
            assert_eq!(
                fs::read_to_string(rw.join("wt/.git")).unwrap(),
                "gitdir: real\n",
                "{script}"
            );
        }
        assert!(sh(&format!("rm '{}'", at("wt/.git"))));
        // Credentials inside the folder are unreadable, under another name too; the rest of the
        // work on them goes on.
        assert!(!sh(&format!("cat '{}'", at(".ssh/id"))));
        assert!(!sh(&format!("mv '{}' '{}'", at(".ssh"), at("s"))));
        assert!(rw.join(".ssh/id").exists());
        assert!(sh(&format!("echo A=1 > '{}'", at("later/.env"))));
        assert!(!sh(&format!("mv '{}' '{}'", at("later/.env"), at("e"))));
        assert!(sh(&format!("cat '{}'", at(".git/config"))));
    }

    #[test]
    fn extra_folder_validation_rejects_relative_control_root_and_credential_paths() {
        for bad in [
            "",
            "relative/docs",
            "./docs",
            "~/.ssh",
            "/",
            "///",
            "/.",
            "/Users",
            "/Users/alice",
            "/home",
            "/home/alice",
            "/root",
            "/Users/alice/../bob",
            "/Users/alice/..",
            "/Users/alice/docs\0evil",
            "/Users/alice/docs\n(allow default)",
            "/Users/alice/docs\r(allow default)",
            "/Users/alice/.ssh",
            "/Users/alice/.SSH/keys",
            "/Users/alice/Library/Keychains",
            "/Users/alice/library/keychains/login",
            "/Library/Keychains",
            "/Users/alice/.aws",
            "/Users/alice/.AWS/profiles",
            "/Users/alice/.gnupg",
            "/Users/alice/.kube",
            "/Users/alice/.config/gcloud",
            "/Users/alice/.config/GCLOUD/creds",
            "/etc/shadow",
            "/private/etc/shadow",
            "/etc/master.passwd",
            "/private/etc/master.passwd",
        ] {
            assert!(
                validate_extra_folder(Path::new(bad)).is_err(),
                "expected `{bad}` to be rejected"
            );
        }

        for good in [
            "/Users/alice/docs",
            "/Users/alice/my-ssh-notes",
            "/Users/alice/aws-sdk",
            "/Users/alice/.config/app",
            "/Users/alice/Library/Application Support/Custom",
            r#"/Users/alice/my "quoted" \ folder"#,
        ] {
            assert!(
                validate_extra_folder(Path::new(good)).is_ok(),
                "expected `{good}` to be accepted"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn extra_folder_validation_rejects_non_utf8_paths() {
        use std::os::unix::ffi::OsStrExt;

        let bad = Path::new(OsStr::from_bytes(b"/tmp/extra-\xff-dir"));
        assert!(validate_extra_folder(bad).is_err());
    }

    #[test]
    fn resolve_extra_folder_rejects_home_app_data_files_and_sensitive_symlinks() {
        let root = TempDir::new("resolve-extra");
        let fake_home = root.join("u");
        let fake_app = fake_home.join("Library/Application Support/Bate");
        let allowed = fake_home.join("docs");
        let ssh = fake_home.join(".ssh");
        let link_to_ssh = fake_home.join("innocent-link");
        let link_to_app = fake_home.join("app-link");
        let file = fake_home.join("notes.txt");
        for dir in [&fake_home, &fake_app, &allowed, &ssh] {
            fs::create_dir_all(dir).unwrap();
        }
        fs::write(&file, "hi").unwrap();
        symlink(&ssh, &link_to_ssh).unwrap();
        symlink(&fake_app, &link_to_app).unwrap();

        // The data volume holds the home folder, whatever its own path says.
        if cfg!(target_os = "macos") {
            for above in ["/System/Volumes/Data", "/System/Volumes", "/System"] {
                assert!(
                    resolve_extra_folder_with_homes(above, Some(&fake_home), &fake_app).is_err(),
                    "{above}"
                );
                assert!(
                    refused(Path::new(above), Some(&fake_home), &fake_app).is_some(),
                    "{above}"
                );
            }
        }

        // Tilde expansion resolves to canonical path.
        let resolved =
            resolve_extra_folder_with_homes("~/docs", Some(&fake_home), &fake_app).unwrap();
        assert_eq!(resolved, allowed.canonicalize().unwrap());

        // Home root, tilde, app data, enclosing Library, regular file, and symlinks are refused.
        for bad in [
            "~",
            "~/",
            "~/.ssh",
            fake_home.to_str().unwrap(),
            fake_app.to_str().unwrap(),
            fake_home.join("Library").to_str().unwrap(),
            link_to_ssh.to_str().unwrap(),
            link_to_app.to_str().unwrap(),
            file.to_str().unwrap(),
        ] {
            assert!(
                resolve_extra_folder_with_homes(bad, Some(&fake_home), &fake_app).is_err(),
                "expected `{bad}` to be refused"
            );
        }
    }

    #[test]
    fn extra_folder_above_credential_folders_is_refused() {
        let root = TempDir::new("extra-above");
        let canon = root.0.canonicalize().unwrap();
        let home = canon.join("u");
        let app = canon.join("app");
        let (ssh, gcloud, keychains) = (
            home.join(".ssh"),
            home.join(".config/gcloud"),
            home.join("Library/Keychains"),
        );
        let plain = home.join("projects");
        for dir in [&ssh, &gcloud, &keychains, &plain, &app] {
            fs::create_dir_all(dir).unwrap();
        }
        for above in [
            home.join(".config"),
            home.join("Library"),
            home.join("LIBRARY"),
        ] {
            assert!(
                refused_extra_folder(&above, Some(&home), &app).is_some(),
                "{} holds credentials",
                above.display()
            );
        }
        for above in ["/etc", "/private/etc", "/private"] {
            assert!(refused_extra_folder(Path::new(above), Some(&home), &app).is_some());
        }
        assert!(refused_extra_folder(&home.join("projects"), Some(&home), &app).is_none());
        assert!(refused_extra_folder(&home.join(".config/other"), Some(&home), &app).is_none());
        let chosen = home.join(".config");
        assert!(
            resolve_extra_folder_with_homes(chosen.to_str().unwrap(), Some(&home), &app).is_err()
        );
    }

    #[test]
    fn extra_folder_retargeted_after_it_was_chosen_is_refused_at_spawn() {
        let root = TempDir::new("extra-swap");
        let canon = root.0.canonicalize().unwrap();
        let (app, bot) = (canon.join("app"), canon.join("bot"));
        let parent = canon.join("mount");
        let chosen = parent.join("shared");
        let elsewhere = canon.join("elsewhere");
        for dir in [&app, &bot, &chosen, &elsewhere.join("shared")] {
            fs::create_dir_all(dir).unwrap();
        }
        let extras = [ExtraFolder::read_only(&chosen)];
        let spawn = |extras: &[ExtraFolder]| {
            sandbox_command_with_extra(
                Path::new("/bin/sh"),
                &bot,
                &bot,
                None,
                extras,
                &[],
                &app,
                None,
            )
        };
        assert!(spawn(&extras).is_ok());
        // The bot can write the parent: it swaps the folder for a link to another one.
        fs::rename(&parent, canon.join("moved")).unwrap();
        symlink(&elsewhere, &parent).unwrap();
        assert!(chosen.is_dir());
        let err = spawn(&extras).unwrap_err().to_string();
        assert!(err.contains("now resolves to"), "{err}");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_sandbox_exec_enforces_extra_folder_read_only_and_read_write() {
        let root = TempDir::new("extra-seatbelt");
        let canon = root.0.canonicalize().unwrap();
        let app = canon.join("app");
        let bot = canon.join("bot");
        let ro_dir = canon.join("shared-ro");
        let rw_dir = canon.join("shared-rw");
        let outside = canon.join("outside");
        let ssh_dir = canon.join(".ssh");
        let ssh_link = canon.join("link-ssh");
        for dir in [&app, &bot, &ro_dir, &rw_dir, &outside, &ssh_dir] {
            fs::create_dir_all(dir).unwrap();
        }
        symlink(&ssh_dir, &ssh_link).unwrap();
        let ro_file = ro_dir.join("ref.txt");
        let rw_file = rw_dir.join("work.txt");
        let outside_file = outside.join("secret.txt");
        fs::write(&ro_file, "RO_DATA").unwrap();
        fs::write(&rw_file, "RW_INIT").unwrap();
        fs::write(&outside_file, "OUTSIDE_SECRET").unwrap();

        let extras = vec![
            ExtraFolder::read_only(&ro_dir),
            ExtraFolder {
                path: rw_dir.clone(),
                read_only: false,
            },
        ];

        // 1. Reading RO extra folder succeeds.
        let mut cmd = sandbox_command_with_extra(
            Path::new("/bin/sh"),
            &bot,
            &bot,
            None,
            &extras,
            &[],
            &app,
            None,
        )
        .unwrap();
        let out = cmd
            .args(["-c", &format!("cat '{}'", ro_file.display())])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&out.stdout), "RO_DATA");

        // 2. Writing into RO extra folder is denied by Seatbelt.
        let ro_write = ro_dir.join("nope.txt");
        let mut cmd = sandbox_command_with_extra(
            Path::new("/bin/sh"),
            &bot,
            &bot,
            None,
            &extras,
            &[],
            &app,
            None,
        )
        .unwrap();
        let out = cmd
            .args(["-c", &format!("echo x > '{}'", ro_write.display())])
            .output()
            .unwrap();
        assert!(
            !out.status.success(),
            "write to read-only extra folder must fail"
        );
        assert!(!ro_write.exists());

        // 3. Reading and writing RW extra folder both succeed.
        let rw_out = rw_dir.join("written.txt");
        let mut cmd = sandbox_command_with_extra(
            Path::new("/bin/sh"),
            &bot,
            &bot,
            None,
            &extras,
            &[],
            &app,
            None,
        )
        .unwrap();
        let out = cmd
            .args([
                "-c",
                &format!(
                    "cat '{}' && echo OK > '{}'",
                    rw_file.display(),
                    rw_out.display()
                ),
            ])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&out.stdout), "RW_INIT");
        assert_eq!(fs::read_to_string(&rw_out).unwrap().trim(), "OK");

        // 4. Unmounted sibling outside folder remains denied.
        let mut cmd = sandbox_command_with_extra(
            Path::new("/bin/sh"),
            &bot,
            &bot,
            None,
            &extras,
            &[],
            &app,
            None,
        )
        .unwrap();
        let out = cmd
            .args(["-c", &format!("cat '{}'", outside_file.display())])
            .output()
            .unwrap();
        assert!(!out.status.success(), "outside folder must stay denied");

        // 5. Symlink pointing to `.ssh` is refused before launching sandbox-exec.
        let bad = vec![ExtraFolder::read_only(&ssh_link)];
        assert!(
            sandbox_command_with_extra(
                Path::new("/bin/sh"),
                &bot,
                &bot,
                None,
                &bad,
                &[],
                &app,
                None
            )
            .is_err()
        );
    }

    #[test]
    fn extra_read_files_emits_literal_only_and_rejects_app_home_and_credential_targets() {
        let dir = TempDir::new("extra-read-files");
        let app = dir.join("app");
        let folder = app.join("bots/b1");
        let work = dir.join("work");
        let external = dir.join("ext");
        fs::create_dir_all(&folder).unwrap();
        fs::create_dir_all(&work).unwrap();
        fs::create_dir_all(&external).unwrap();

        let prog = Path::new("/bin/sh");
        let ext_bin = external.join("tool.sh");
        fs::write(&ext_bin, "#!/bin/sh\necho ok\n").unwrap();
        fs::set_permissions(&ext_bin, fs::Permissions::from_mode(0o755)).unwrap();

        let rules = extra_read_file_rules(std::slice::from_ref(&ext_bin)).unwrap();
        assert!(rules.contains("(allow file-read* (literal \""), "{rules}");
        assert!(!rules.contains("file-write*"), "{rules}");
        assert!(!rules.contains("subpath"), "{rules}");

        // Rejects file inside app_home (outside bot folder), even via symlink.
        let secret_db = app.join("app.db");
        fs::write(&secret_db, "sqlite").unwrap();
        assert!(
            sandbox_command_with_extra(
                prog,
                &folder,
                &work,
                None,
                &[],
                std::slice::from_ref(&secret_db),
                &app,
                None,
            )
            .is_err()
        );
        let link_to_db = external.join("link-db");
        symlink(&secret_db, &link_to_db).unwrap();
        assert!(
            sandbox_command_with_extra(
                prog,
                &folder,
                &work,
                None,
                &[],
                std::slice::from_ref(&link_to_db),
                &app,
                None,
            )
            .is_err()
        );

        // Rejects credential directories.
        assert!(extra_read_file_rules(&[PathBuf::from("/Users/alice/.ssh/id_rsa")]).is_err());
        assert!(
            extra_read_file_rules(&[PathBuf::from(
                "/Users/alice/Library/Keychains/login.keychain"
            )])
            .is_err()
        );

        // Valid external executable file is allowed read-only inside Seatbelt.
        let mut cmd = sandbox_command_with_extra(
            prog,
            &folder,
            &work,
            None,
            &[],
            std::slice::from_ref(&ext_bin),
            &app,
            None,
        )
        .unwrap();
        cmd.arg(&ext_bin);
        let out = cmd.output().unwrap();
        assert!(
            out.status.success(),
            "stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "ok");
    }
}
