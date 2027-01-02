//! Layer-1 Capability Plugins: `.mcpb` ZIP bundles (`manifest.json` + MCP server + deps) with
//! SHA-256 pinning, permission diff preview, lazy activation (`0` processes running at boot),
//! and 10-minute idle hibernation.

use crate::{egress, limit, paths, skills, sys};
use proto::connectors::{Connector, Transport};
use proto::deadlines;
use proto::pipe::{retire, set_nonblocking, write_bounded};
use ring::digest;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// Default plugin idle hibernation timeout: 10 minutes. Override via `BATE_PLUGIN_IDLE_MS` for tests.
pub const DEFAULT_IDLE_MS: u64 = 10 * 60 * 1000;
const MAX_MANIFEST_BYTES: u64 = 64 * 1024;
const MAX_ENTRIES: usize = 1024;
const MAX_UNPACKED_BYTES: u64 = 32 * 1024 * 1024;
const MAX_CENTRAL_DIR_BYTES: u64 = 4 * 1024 * 1024;
const MAX_NESTING_DEPTH: usize = 16;
const MAX_UNZIP_OUTPUT_BYTES: u64 = 64 * 1024;
const UNZIP_TIMEOUT: Duration = Duration::from_secs(30);
const CALL_TIMEOUT: Duration = Duration::from_secs(30);
/// How often a call that waits looks whether its plugin was removed or switched off.
const STOP_LOOK: Duration = Duration::from_millis(100);

pub fn idle_duration() -> Duration {
    std::env::var("BATE_PLUGIN_IDLE_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|&ms| ms >= 50)
        .map(Duration::from_millis)
        .unwrap_or_else(|| Duration::from_millis(DEFAULT_IDLE_MS))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    App,
    Project,
    #[default]
    Bot,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginNeeds {
    #[serde(default)]
    pub folders: Vec<String>,
    #[serde(default)]
    pub hosts: Vec<String>,
    #[serde(default)]
    pub commands: Vec<String>,
    #[serde(default)]
    pub secrets: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginServer {
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

/// Manifest inside an `.mcpb` ZIP bundle (`manifest.json`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginManifest {
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default)]
    pub scope: Scope,
    pub server: PluginServer,
    #[serde(default)]
    pub needs: PluginNeeds,
}

/// Explicit permission diff shown to the user before installing or updating a plugin.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionDiff {
    pub manifest: PluginManifest,
    pub sha256: String,
    pub is_update: bool,
    pub added_hosts: Vec<String>,
    pub added_folders: Vec<String>,
    pub added_commands: Vec<String>,
    pub added_secrets: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledPlugin {
    pub id: String,
    pub version: String,
    pub sha256: String,
    pub manifest: PluginManifest,
    pub dir: PathBuf,
    /// Which installation this is: every install, of the same bytes too, gets a larger number.
    /// 0 is one from before installs were numbered.
    #[serde(rename = "installGeneration")]
    pub generation: u64,
    /// The person's switch (`set_plugin_enabled`). Off: no worker is started or kept.
    pub enabled: bool,
}

pub fn plugins_dir() -> PathBuf {
    paths::home().join("plugins")
}

/// The file whose presence says plugin `id` is switched off. It lies beside the plugin's folder,
/// so installing the plugin again does not switch it on.
fn off_marker(base: &Path, id: &str) -> PathBuf {
    base.join(format!(".off-{id}"))
}

pub fn set_enabled(id: &str, enabled: bool) -> io::Result<()> {
    let marker = off_marker(&plugins_dir(), id);
    if !enabled {
        return sys::write_private_atomic(&marker, b"");
    }
    match fs::remove_file(marker) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Whether there is anything of plugin `id` left to remove.
pub fn removable(id: &str) -> bool {
    plugins_dir().join(id).exists() || !removed_folders(id).is_empty()
}

/// Folders of `id` that `take_out` moved aside and nothing has deleted yet.
fn removed_folders(id: &str) -> Vec<PathBuf> {
    // `.` is in no id, so one plugin's prefix is never another's.
    let prefix = format!(".removed-{id}.");
    let Ok(entries) = fs::read_dir(plugins_dir()) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(&prefix))
        .map(|e| e.path())
        .collect()
}

/// Deletes what a crash, or a folder that could not be deleted, left beside the plugins.
pub fn sweep() {
    for entry in fs::read_dir(plugins_dir()).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if [".preview-", ".stage-", ".removed-"]
            .iter()
            .any(|left| name.starts_with(left))
        {
            skills::discard(Some(entry.path()));
        }
    }
}

/// Uninstalls `id` in one step: its folder is moved aside, to be deleted by `delete_removed`.
pub fn take_out(id: &str) -> io::Result<()> {
    let base = plugins_dir();
    let aside = base.join(format!(".removed-{id}.{}", sys::random_hex(8)));
    match fs::rename(base.join(id), aside) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    set_enabled(id, true)
}

/// Deletes what `take_out` moved aside, an earlier run's leftovers too.
pub fn delete_removed(id: &str) -> io::Result<()> {
    for folder in removed_folders(id) {
        match skills::remove_tree(&folder) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    Ok(())
}

/// What the person set for the plugin that `connector` attaches. What Bate tells a worker itself is
/// left out: connectors from before it was kept out may name another bot.
pub fn settings(connector: Connector) -> Vec<(String, String)> {
    let Transport::Stdio { env, .. } = connector.transport else {
        return Vec::new();
    };
    env.into_iter()
        .filter(|(name, _)| name != "BATE_APPD_SOCK" && name != "BATE_BOT_ID")
        .collect()
}

/// Whether `connector` is an installed plugin attached to a bot, as a recipe does it: it has the
/// plugin's id for a name and runs the plugin's program. A connector of the person's own that
/// only shares the name runs something else.
pub fn attaches(connector: &Connector) -> bool {
    let Transport::Stdio { command, args, .. } = &connector.transport else {
        return false;
    };
    if !id_ok(&connector.name) {
        return false;
    }
    let dir = plugins_dir().join(&connector.name);
    // A file of the plugin's folder, whichever version's manifest named it.
    std::iter::once(command)
        .chain(args)
        .any(|word| Path::new(word).starts_with(&dir))
        || read_installed(&connector.name).is_ok_and(|p| {
            *command == resolve_server_command(&p).to_string_lossy()
                && *args == resolve_server_args(&p)
        })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Refuses what is not the one that was shown.
fn check_pin(pin: &str, actual: &str) -> Result<(), String> {
    if !crate::workplaces::is_sha256(pin) {
        return Err("expected sha256 must be 64 lowercase hex characters".into());
    }
    if actual != pin {
        return Err(format!("SHA-256 mismatch: expected {pin}, got {actual}"));
    }
    Ok(())
}

/// Copies the plain file `from` to `to`, at most `max` bytes of it, adds them to `hash` and
/// says how many there were.
fn copy_plain(from: &Path, to: &Path, max: u64, hash: &mut digest::Context) -> io::Result<u64> {
    let mut source = File::options()
        .read(true)
        // Not through a link put there since, and no wait for one who writes to a pipe.
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(from)?;
    if !source.metadata()?.is_file() {
        return Err(io::Error::other("not a plain file"));
    }
    let mut copy = File::options().write(true).create_new(true).open(to)?;
    let mut buf = [0u8; 64 * 1024];
    let mut left = max;
    loop {
        let n = source.read(&mut buf)?;
        if n == 0 {
            return Ok(max - left);
        }
        left = (left.checked_sub(n as u64))
            .ok_or_else(|| io::Error::other(format!("it is over the limit of {max} bytes")))?;
        hash.update(&buf[..n]);
        copy.write_all(&buf[..n])?;
    }
}

/// Returns true if `id` is a valid plugin identifier (1..=48 lowercase ASCII letters, digits,
/// `-`, or `_`). Rejects path traversal (`..`, `/`, `\`), NUL, empty strings, and special chars.
pub fn id_ok(id: &str) -> bool {
    (1..=48).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

pub fn validate_manifest(m: &PluginManifest) -> Result<(), String> {
    if !id_ok(&m.id) {
        return Err("`id` must be 1 to 48 lowercase letters, digits, `-` or `_`".into());
    }
    if m.name.trim().is_empty() || m.name.chars().count() > 80 {
        return Err("`name` must be 1 to 80 characters".into());
    }
    if m.version.trim().is_empty() || m.version.chars().count() > 40 {
        return Err("`version` must be 1 to 40 characters".into());
    }
    if m.server.command.trim().is_empty() || m.server.command.len() > 200 {
        return Err("`server.command` must be 1 to 200 characters".into());
    }
    if m.server.command.contains('/')
        && !Path::new(&m.server.command)
            .components()
            .all(|c| matches!(c, Component::CurDir | Component::Normal(_)))
    {
        return Err("`server.command` relative path cannot contain `..` or be absolute".into());
    }
    // `*`: any public host, for a plugin that reads whatever page it is asked to.
    for host in m.needs.hosts.iter().filter(|host| *host != "*") {
        egress::check(host).map_err(|e| format!("`needs.hosts`: {e}"))?;
    }
    Ok(())
}

/// The service's own copy of a bundle or plugin folder: what is shown, checked and installed is
/// this one, whatever becomes of the source meanwhile. Deleted when dropped.
struct Staged {
    /// Holds the copy of the archive, if there was one, and `files`.
    folder: skills::StageDir,
    manifest: PluginManifest,
    /// Of the archive, or of the folder's names, modes and files.
    sha256: String,
}

impl Staged {
    fn new(source: &Path, pin: Option<&str>) -> Result<Self, String> {
        let folder = skills::StageDir::new(None).map_err(|e| e.to_string())?;
        let files = folder.path().join("files");
        let mut hash = digest::Context::new(&digest::SHA256);
        let archive = if source.is_dir() {
            // Another folder picked by mistake is told apart before any of it is copied. Only
            // looked for, not opened: the copy is what refuses a link or a pipe.
            fs::symlink_metadata(source.join("manifest.json"))
                .map_err(|_| "bundle is missing manifest.json".to_owned())?;
            let mut room = Room {
                entries: MAX_ENTRIES,
                bytes: MAX_UNPACKED_BYTES,
            };
            copy_dir_plain(source, &files, Path::new(""), &mut hash, &mut room)?;
            None
        } else {
            let copy = folder.path().join("bundle");
            copy_plain(source, &copy, MAX_UNPACKED_BYTES, &mut hash)
                .map_err(|e| format!("cannot read bundle: {e}"))?;
            Some(copy)
        };
        let sha256 = hex(hash.finish().as_ref());
        if let Some(pin) = pin {
            check_pin(pin, &sha256)?;
        }
        let manifest = match archive {
            Some(copy) => unpack_mcpb(&copy, &files)?,
            None => read_manifest_in(&files)?,
        };
        Ok(Self {
            folder,
            manifest,
            sha256,
        })
    }

    fn files(&self) -> PathBuf {
        self.folder.path().join("files")
    }
}

fn read_u16_le(slice: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([slice[off], slice[off + 1]])
}

fn read_u32_le(slice: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([slice[off], slice[off + 1], slice[off + 2], slice[off + 3]])
}

/// Inspects a ZIP `.mcpb` archive's Central Directory and Local File Headers BEFORE extracting a
/// single byte, refusing symlinks (`0o120000`), special files, path traversal, ZIP64/multi-disk
/// ambiguity, excessive entry counts (`> MAX_ENTRIES`), and oversized archives/zip bombs
/// (`> MAX_UNPACKED_BYTES`).
fn inspect_zip_archive(archive: &Path) -> Result<(), String> {
    let mut f = File::open(archive).map_err(|e| format!("cannot open .mcpb archive: {e}"))?;
    let file_len = f
        .metadata()
        .map_err(|e| format!("cannot stat .mcpb archive: {e}"))?
        .len();
    if file_len < 22 {
        return Err("invalid .mcpb zip archive: file too small".into());
    }
    if file_len > MAX_UNPACKED_BYTES {
        return Err(format!(
            ".mcpb archive exceeds maximum size ({MAX_UNPACKED_BYTES} bytes)"
        ));
    }

    // Locate End of Central Directory (EOCD) record within the last 64 KiB + 22 bytes.
    let tail_len = file_len.min(22 + 65_535) as usize;
    let tail_start = file_len - tail_len as u64;
    f.seek(SeekFrom::Start(tail_start))
        .map_err(|e| format!("cannot seek .mcpb archive: {e}"))?;
    let mut tail = vec![0u8; tail_len];
    f.read_exact(&mut tail)
        .map_err(|e| format!("cannot read .mcpb archive tail: {e}"))?;

    let eocd_rel = (0..=tail_len - 22)
        .rev()
        .find(|&i| {
            tail[i..i + 4] == [0x50, 0x4b, 0x05, 0x06]
                && i + 22 + usize::from(read_u16_le(&tail, i + 20)) == tail_len
        })
        .ok_or_else(|| "invalid .mcpb zip archive: missing end of central directory".to_owned())?;
    let eocd_abs = tail_start + eocd_rel as u64;

    let disk_no = read_u16_le(&tail, eocd_rel + 4);
    let cd_disk = read_u16_le(&tail, eocd_rel + 6);
    if disk_no != 0 || cd_disk != 0 {
        return Err("multi-disk .mcpb zip archives are not supported".into());
    }
    let disk_entries = read_u16_le(&tail, eocd_rel + 8);
    let total_entries = read_u16_le(&tail, eocd_rel + 10);
    if disk_entries != total_entries || total_entries == u16::MAX {
        return Err("ZIP64 or inconsistent .mcpb archive entry count is not supported".into());
    }
    if usize::from(total_entries) > MAX_ENTRIES {
        return Err(format!(
            ".mcpb bundle contains too many files (> {MAX_ENTRIES})"
        ));
    }
    let cd_size = read_u32_le(&tail, eocd_rel + 12);
    let cd_offset = read_u32_le(&tail, eocd_rel + 16);
    if cd_size == u32::MAX || cd_offset == u32::MAX {
        return Err("ZIP64 .mcpb archives are not supported".into());
    }
    if u64::from(cd_size) > MAX_CENTRAL_DIR_BYTES {
        return Err("invalid .mcpb zip archive: central directory too large".into());
    }
    let cd_end = u64::from(cd_offset)
        .checked_add(u64::from(cd_size))
        .ok_or_else(|| "invalid .mcpb zip archive: central directory overflow".to_owned())?;
    if cd_end > eocd_abs {
        return Err("invalid .mcpb zip archive: central directory out of bounds".into());
    }

    f.seek(SeekFrom::Start(u64::from(cd_offset)))
        .map_err(|e| format!("cannot seek .mcpb central directory: {e}"))?;
    let mut cd = vec![0u8; cd_size as usize];
    f.read_exact(&mut cd)
        .map_err(|e| format!("cannot read .mcpb central directory: {e}"))?;

    let mut pos = 0usize;
    let mut total_unpacked = 0u64;
    let mut local_hdr = [0u8; 30];

    for _ in 0..total_entries {
        if pos + 46 > cd.len() || cd[pos..pos + 4] != [0x50, 0x4b, 0x01, 0x02] {
            return Err("invalid .mcpb zip archive: corrupt central directory header".into());
        }
        let flags = read_u16_le(&cd, pos + 8);
        if flags & 0x0001 != 0 {
            return Err("encrypted entries are forbidden inside .mcpb bundles".into());
        }
        let compressed_size = read_u32_le(&cd, pos + 20);
        let uncompressed_size = read_u32_le(&cd, pos + 24);
        if compressed_size == u32::MAX || uncompressed_size == u32::MAX {
            return Err("ZIP64 entries are forbidden inside .mcpb bundles".into());
        }
        let name_len = usize::from(read_u16_le(&cd, pos + 28));
        let extra_len = usize::from(read_u16_le(&cd, pos + 30));
        let comment_len = usize::from(read_u16_le(&cd, pos + 32));
        let ext_attrs = read_u32_le(&cd, pos + 38);
        let local_offset = read_u32_le(&cd, pos + 42);
        if local_offset == u32::MAX {
            return Err("ZIP64 local offsets are forbidden inside .mcpb bundles".into());
        }
        let next_pos = pos
            .checked_add(46)
            .and_then(|n| n.checked_add(name_len))
            .and_then(|n| n.checked_add(extra_len))
            .and_then(|n| n.checked_add(comment_len))
            .ok_or_else(|| "invalid .mcpb zip archive: header length overflow".to_owned())?;
        if next_pos > cd.len() {
            return Err("invalid .mcpb zip archive: truncated central directory entry".into());
        }

        let name_bytes = &cd[pos + 46..pos + 46 + name_len];
        let name = std::str::from_utf8(name_bytes)
            .map_err(|_| "non-UTF-8 path inside .mcpb bundle".to_owned())?;
        validate_zip_entry_path(name)?;

        // Check Unix file type bits in the upper 16 bits of external_file_attributes.
        // S_IFMT = 0o170000, S_IFLNK = 0o120000, S_IFREG = 0o100000, S_IFDIR = 0o040000.
        let unix_type = (ext_attrs >> 16) & 0o170_000;
        if unix_type == 0o120_000 {
            return Err(format!(
                "symlinks are forbidden inside .mcpb bundles: {name}"
            ));
        }
        if unix_type != 0 && unix_type != 0o100_000 && unix_type != 0o040_000 {
            return Err(format!(
                "unsupported special file type inside .mcpb bundle: {name}"
            ));
        }

        total_unpacked = total_unpacked
            .checked_add(u64::from(uncompressed_size))
            .ok_or_else(|| ".mcpb bundle uncompressed size overflow".to_owned())?;
        if total_unpacked > MAX_UNPACKED_BYTES {
            return Err(format!(
                ".mcpb bundle uncompressed size exceeds {MAX_UNPACKED_BYTES} bytes"
            ));
        }

        // Cross-check the Local File Header to prevent Central/Local directory polyglot spoofing.
        let local_end = u64::from(local_offset)
            .checked_add(30)
            .and_then(|n| n.checked_add(name_len as u64))
            .ok_or_else(|| "invalid .mcpb zip archive: local header overflow".to_owned())?;
        if local_end > u64::from(cd_offset) {
            return Err("invalid .mcpb zip archive: local header out of bounds".into());
        }
        f.seek(SeekFrom::Start(u64::from(local_offset)))
            .map_err(|e| format!("cannot seek .mcpb local header: {e}"))?;
        f.read_exact(&mut local_hdr)
            .map_err(|e| format!("cannot read .mcpb local header: {e}"))?;
        if local_hdr[0..4] != [0x50, 0x4b, 0x03, 0x04] {
            return Err("invalid .mcpb zip archive: corrupt local file header".into());
        }
        let local_flags = read_u16_le(&local_hdr, 6);
        let local_uncompressed = read_u32_le(&local_hdr, 22);
        let local_name_len = usize::from(read_u16_le(&local_hdr, 26));
        if local_name_len != name_len {
            return Err("invalid .mcpb zip archive: local/central filename length mismatch".into());
        }
        let mut local_name = vec![0u8; local_name_len];
        f.read_exact(&mut local_name)
            .map_err(|e| format!("cannot read .mcpb local filename: {e}"))?;
        if local_name != name_bytes {
            return Err("invalid .mcpb zip archive: local/central filename mismatch".into());
        }
        if (local_flags & 0x0008) == 0 && local_uncompressed != uncompressed_size {
            return Err("invalid .mcpb zip archive: local/central size mismatch".into());
        }

        pos = next_pos;
    }

    if pos != cd.len() {
        return Err("invalid .mcpb zip archive: trailing bytes in central directory".into());
    }
    Ok(())
}

fn validate_zip_entry_path(entry: &str) -> Result<(), String> {
    if entry.is_empty() || entry.contains('\0') || entry.contains('\\') || entry.starts_with('/') {
        return Err(format!("unsafe path inside .mcpb bundle: {entry}"));
    }
    let p = Path::new(entry);
    if p.is_absolute() {
        return Err(format!("unsafe path inside .mcpb bundle: {entry}"));
    }
    let mut depth = 0usize;
    for comp in p.components() {
        match comp {
            Component::Normal(_) => depth += 1,
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!("unsafe path inside .mcpb bundle: {entry}"));
            }
        }
    }
    if depth > MAX_NESTING_DEPTH {
        return Err(format!(
            "plugin folder nesting exceeds {MAX_NESTING_DEPTH} levels: {entry}"
        ));
    }
    Ok(())
}

enum UnzipPipeEvent {
    Done,
    Abort,
}

fn kill_process_group(pid: u32) {
    let pgid = pid as libc::pid_t;
    if pgid > 0 {
        // SAFETY: the child was spawned with `.process_group(0)`, so `pgid` names only its own
        // process group (itself and any descendants it spawned).
        unsafe {
            libc::killpg(pgid, libc::SIGKILL);
        }
    }
}

fn read_unzip_pipe<R: Read>(
    mut reader: R,
    cap: u64,
    tx: mpsc::Sender<UnzipPipeEvent>,
) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut chunk = [0u8; 8192];
    let mut total = 0u64;
    loop {
        match reader.read(&mut chunk) {
            Ok(0) => {
                let _ = tx.send(UnzipPipeEvent::Done);
                return Ok(out);
            }
            Ok(n) => {
                total = total.saturating_add(n as u64);
                if total > cap {
                    drop(reader);
                    let _ = tx.send(UnzipPipeEvent::Abort);
                    return Err(format!("unzip output exceeded {cap} bytes"));
                }
                out.extend_from_slice(&chunk[..n]);
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => {
                drop(reader);
                let _ = tx.send(UnzipPipeEvent::Abort);
                return Err(format!("cannot read unzip output: {e}"));
            }
        }
    }
}

/// Runs `cmd` while holding `sys::SPAWN`, bounding stdout/stderr bytes and wall-clock time and
/// killing its process group if it times out or exceeds output caps.
fn run_bounded_unzip(
    cmd: &mut Command,
    stdout_cap: u64,
    stderr_cap: u64,
    timeout: Duration,
) -> Result<(), String> {
    proto::safety::apply_child_env(cmd, &[]);
    let mut child = {
        let _spawning = sys::SPAWN.lock().unwrap_or_else(|e| e.into_inner());
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()
            .map_err(|e| format!("cannot unpack .mcpb archive: {e}"))?
    };
    let pid = child.id();
    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");

    let (tx, rx) = mpsc::channel();
    let tx_out = tx.clone();
    let tx_err = tx.clone();
    let stdout_handle = thread::spawn(move || read_unzip_pipe(stdout, stdout_cap, tx_out));
    let stderr_handle = thread::spawn(move || read_unzip_pipe(stderr, stderr_cap, tx_err));

    let deadline = Instant::now() + timeout;
    let mut timed_out = false;
    let mut wait_err: Option<io::Error> = None;
    let status = loop {
        let mut aborted = false;
        while let Ok(ev) = rx.try_recv() {
            if matches!(ev, UnzipPipeEvent::Abort) {
                aborted = true;
                break;
            }
        }
        if aborted {
            kill_process_group(pid);
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {}
            Err(e) => {
                wait_err = Some(e);
                kill_process_group(pid);
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
        let now = Instant::now();
        if now >= deadline {
            timed_out = true;
            kill_process_group(pid);
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        let slice = (deadline - now).min(Duration::from_millis(20));
        if matches!(rx.recv_timeout(slice), Ok(UnzipPipeEvent::Abort)) {
            kill_process_group(pid);
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
    };
    drop(tx);

    let stdout_res = stdout_handle
        .join()
        .unwrap_or_else(|_| Err("unzip stdout reader panicked".into()));
    let stderr_res = stderr_handle
        .join()
        .unwrap_or_else(|_| Err("unzip stderr reader panicked".into()));

    if let Some(e) = wait_err {
        return Err(format!("cannot wait for /usr/bin/unzip: {e}"));
    }
    if timed_out {
        return Err(format!(
            "unpacking .mcpb timed out after {} seconds",
            timeout.as_secs()
        ));
    }
    stdout_res?;
    let stderr_bytes = stderr_res?;
    let Some(status) = status else {
        return Err("failed to unpack .mcpb: unzip aborted unexpectedly".into());
    };
    if !status.success() {
        return Err(format!(
            "failed to unpack .mcpb: {}",
            String::from_utf8_lossy(&stderr_bytes).trim()
        ));
    }
    Ok(())
}

/// Safely unpacks an `.mcpb` ZIP bundle into `dest`, rejecting path traversal, symlinks, and
/// zip bombs BEFORE extracting a single byte (plus post-extraction verification as defense in
/// depth).
pub fn unpack_mcpb(archive: &Path, dest: &Path) -> Result<PluginManifest, String> {
    inspect_zip_archive(archive)?;
    sys::create_private_dir(dest).map_err(|e| format!("cannot create staging dir: {e}"))?;
    let mut cmd = Command::new("/usr/bin/unzip");
    cmd.args(["-qq", "-o"]).arg(archive).arg("-d").arg(dest);
    run_bounded_unzip(
        &mut cmd,
        MAX_UNZIP_OUTPUT_BYTES,
        MAX_UNZIP_OUTPUT_BYTES,
        UNZIP_TIMEOUT,
    )?;
    // Defense in depth: verify no symlinks and total extracted size stays within cap.
    let mut extracted_bytes = 0u64;
    check_no_symlinks(dest, 0, &mut extracted_bytes)?;
    read_manifest_in(dest)
}

fn check_no_symlinks(dir: &Path, depth: usize, total_bytes: &mut u64) -> Result<(), String> {
    if depth > MAX_NESTING_DEPTH {
        return Err(format!(
            "plugin folder nesting exceeds {MAX_NESTING_DEPTH} levels"
        ));
    }
    for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let sym = fs::symlink_metadata(entry.path()).map_err(|e| e.to_string())?;
        if sym.file_type().is_symlink() {
            return Err(format!(
                "symlinks are forbidden inside .mcpb bundles: {}",
                entry.path().display()
            ));
        }
        if sym.is_dir() {
            check_no_symlinks(&entry.path(), depth + 1, total_bytes)?;
        } else {
            *total_bytes = total_bytes
                .checked_add(sym.len())
                .ok_or_else(|| ".mcpb unpacked size overflow".to_owned())?;
            if *total_bytes > MAX_UNPACKED_BYTES {
                return Err(format!(
                    ".mcpb unpacked size exceeds {MAX_UNPACKED_BYTES} bytes"
                ));
            }
        }
    }
    Ok(())
}

pub fn read_manifest_in(dir: &Path) -> Result<PluginManifest, String> {
    let manifest_path = dir.join("manifest.json");
    let f = File::open(&manifest_path).map_err(|_| "bundle is missing manifest.json".to_owned())?;
    let mut text = String::new();
    f.take(MAX_MANIFEST_BYTES + 1)
        .read_to_string(&mut text)
        .map_err(|e| format!("cannot read manifest.json: {e}"))?;
    if text.len() as u64 > MAX_MANIFEST_BYTES {
        return Err("manifest.json exceeds 64 KiB".into());
    }
    let manifest: PluginManifest =
        serde_json::from_str(&text).map_err(|e| format!("invalid manifest.json: {e}"))?;
    validate_manifest(&manifest)?;
    Ok(manifest)
}

/// Computes an explicit permission diff preview for an `.mcpb` archive or plugin folder.
pub fn preview(source: &Path, expected_sha256: Option<&str>) -> Result<PermissionDiff, String> {
    let staged = Staged::new(source, expected_sha256)?;
    let (manifest, sha256) = (staged.manifest.clone(), staged.sha256.clone());
    let existing = read_installed(&manifest.id).ok();
    let diff_list = |new: &[String], old: &[String]| -> Vec<String> {
        new.iter()
            .filter(|item| !old.contains(item))
            .cloned()
            .collect()
    };
    let (is_update, old_needs) = match existing {
        Some(inst) => (true, inst.manifest.needs),
        None => (false, PluginNeeds::default()),
    };
    Ok(PermissionDiff {
        added_hosts: diff_list(&manifest.needs.hosts, &old_needs.hosts),
        added_folders: diff_list(&manifest.needs.folders, &old_needs.folders),
        added_commands: diff_list(&manifest.needs.commands, &old_needs.commands),
        added_secrets: diff_list(&manifest.needs.secrets, &old_needs.secrets),
        manifest,
        sha256,
        is_update,
    })
}

/// Installs an `.mcpb` archive (verifying optional SHA-256 pin) or local folder into `plugins/<id>`.
/// Spawns `0` processes on install (strictly lazy activation).
pub fn install(source: &Path, expected_sha256: Option<&str>) -> Result<InstalledPlugin, String> {
    let base = plugins_dir();
    sys::create_private_dir(&base).map_err(|e| e.to_string())?;
    let staged = Staged::new(source, expected_sha256)?;
    let (manifest, sha256) = (staged.manifest.clone(), staged.sha256.clone());
    let files = staged.files();
    // One install at a time takes a number and swaps its folder in.
    static INSTALLING: Mutex<()> = Mutex::new(());
    let _installing = INSTALLING.lock().unwrap_or_else(|e| e.into_inner());
    let counter = base.join(".generation");
    let generation = read_number(&counter) + 1;
    sys::write_private_atomic(&counter, generation.to_string().as_bytes())
        .and_then(|()| {
            sys::write_private_atomic(
                &files.join(".generation"),
                generation.to_string().as_bytes(),
            )
        })
        // Persist verified SHA-256 alongside manifest.
        .and_then(|()| sys::write_private_atomic(&files.join(".sha256"), sha256.as_bytes()))
        .map_err(|e| format!("cannot number the installation: {e}"))?;
    let target = base.join(&manifest.id);
    // The old one is there and whole until the new one is in its place; it goes with `staged`.
    if target.exists() {
        sys::exchange(&files, &target)
            .map_err(|e| format!("cannot replace existing plugin: {e}"))?;
    } else {
        fs::rename(&files, &target).map_err(|e| format!("cannot activate plugin folder: {e}"))?;
    }
    Ok(InstalledPlugin {
        id: manifest.id.clone(),
        version: manifest.version.clone(),
        sha256,
        enabled: !off_marker(&base, &manifest.id).exists(),
        manifest,
        dir: target,
        generation,
    })
}

fn read_number(path: &Path) -> u64 {
    fs::read_to_string(path)
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0)
}

/// What a plugin folder may still hold: the same as a bundle unpacks to.
struct Room {
    entries: usize,
    bytes: u64,
}

/// Copies the folder `src`, which is at `at` in the plugin, and adds to `hash` the name, the kind
/// and the contents of everything in it.
fn copy_dir_plain(
    src: &Path,
    dst: &Path,
    at: &Path,
    hash: &mut digest::Context,
    room: &mut Room,
) -> Result<(), String> {
    if at.components().count() > MAX_NESTING_DEPTH {
        return Err(format!(
            "plugin folder nesting exceeds {MAX_NESTING_DEPTH} levels"
        ));
    }
    fs::create_dir_all(dst).map_err(|e| e.to_string())?;
    let mut names = fs::read_dir(src)
        .and_then(|entries| {
            entries
                // One more than there is room for is enough to know.
                .take(room.entries + 1)
                .map(|e| e.map(|e| e.file_name()))
                .collect::<io::Result<Vec<_>>>()
        })
        .map_err(|e| e.to_string())?;
    room.entries = (room.entries.checked_sub(names.len()))
        .ok_or_else(|| format!("plugin folder contains too many files (> {MAX_ENTRIES})"))?;
    names.sort();
    for name in names {
        let (path, target, at) = (src.join(&name), dst.join(&name), at.join(&name));
        let sym = fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
        if sym.file_type().is_symlink() {
            return Err(format!(
                "symlinks are forbidden in plugin folders: {}",
                path.display()
            ));
        }
        hash.update(at.as_os_str().as_bytes());
        if sym.is_dir() {
            hash.update(b"\0d");
            copy_dir_plain(&path, &target, &at, hash, room)?;
        } else {
            let mode = sym.permissions().mode() & 0o777;
            hash.update(if mode & 0o100 == 0 { b"\0f" } else { b"\0x" });
            let mut own = digest::Context::new(&digest::SHA256);
            let copied = copy_plain(&path, &target, room.bytes, &mut own)
                .and_then(|n| {
                    fs::set_permissions(&target, fs::Permissions::from_mode(mode)).map(|()| n)
                })
                .map_err(|e| format!("cannot copy {}: {e}", path.display()))?;
            room.bytes -= copied;
            hash.update(own.finish().as_ref());
        }
    }
    Ok(())
}

pub fn read_installed(id: &str) -> Result<InstalledPlugin, String> {
    read_installed_in(&plugins_dir(), id)
}

fn read_installed_in(base: &Path, id: &str) -> Result<InstalledPlugin, String> {
    if !id_ok(id) {
        return Err(format!("invalid plugin id `{id}`"));
    }
    let dir = base.join(id);
    let manifest = read_manifest_in(&dir)?;
    if manifest.id != id {
        return Err(format!(
            "plugin manifest id `{}` does not match folder `{id}`",
            manifest.id
        ));
    }
    let sha256 = fs::read_to_string(dir.join(".sha256"))
        .unwrap_or_default()
        .trim()
        .to_owned();
    Ok(InstalledPlugin {
        id: manifest.id.clone(),
        version: manifest.version.clone(),
        sha256,
        enabled: !off_marker(base, id).exists(),
        manifest,
        generation: read_number(&dir.join(".generation")),
        dir,
    })
}

pub fn list_installed() -> Vec<InstalledPlugin> {
    let base = plugins_dir();
    let Ok(entries) = fs::read_dir(base) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        if let Ok(inst) = read_installed(&name) {
            out.push(inst);
        }
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

/// Resolves `plugin.manifest.server.command` against `plugin.dir` when it is a relative path.
pub fn resolve_server_command(plugin: &InstalledPlugin) -> PathBuf {
    let cmd_str = &plugin.manifest.server.command;
    if cmd_str.contains('/') {
        plugin.dir.join(cmd_str)
    } else {
        PathBuf::from(cmd_str)
    }
}

/// Resolves `${PLUGIN_DIR}` / `${__dirname}` and relative file arguments (such as `server.py`)
/// against `plugin.dir` so both `PluginSupervisor` and `Connector` registrations launch cleanly.
pub fn resolve_server_args(plugin: &InstalledPlugin) -> Vec<String> {
    let plugin_dir_str = plugin.dir.to_string_lossy();
    plugin
        .manifest
        .server
        .args
        .iter()
        .map(|arg| {
            let expanded = arg
                .replace("${PLUGIN_DIR}", &plugin_dir_str)
                .replace("${__dirname}", &plugin_dir_str);
            if !expanded.starts_with('-')
                && !Path::new(&expanded).is_absolute()
                && !expanded.contains("..")
            {
                let candidate = plugin.dir.join(&expanded);
                if candidate.exists() {
                    return candidate.to_string_lossy().into_owned();
                }
            }
            expanded
        })
        .collect()
}

/// Resolves a bare command name (such as `python3`) against `PATH` so Seatbelt can canonicalize
/// and allow-list the real executable path.
fn resolve_executable(program: &Path) -> Result<PathBuf, String> {
    if program.components().count() > 1 {
        return Ok(program.to_path_buf());
    }
    let path_var = std::env::var_os("PATH").unwrap_or_else(|| {
        std::ffi::OsString::from("/usr/bin:/bin:/usr/sbin:/sbin:/opt/homebrew/bin:/usr/local/bin")
    });
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(program);
        if let Ok(meta) = fs::metadata(&candidate)
            && meta.is_file()
            && (meta.permissions().mode() & 0o111) != 0
        {
            return Ok(candidate);
        }
    }
    Err(format!(
        "cannot locate plugin command `{}` on PATH",
        program.display()
    ))
}

fn spawn_stdout_reader<R: Read + Send + 'static>(stdout: R, max_frame: usize) -> Receiver<Value> {
    // Bounded channel + bounded per-line frame reader prevent a rogue plugin from OOMing `appd`.
    let (tx, replies) = mpsc::sync_channel(256);
    thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut buf = Vec::new();
        loop {
            match proto::read_frame::<Value>(&mut reader, max_frame, &mut buf) {
                Ok(Some(val)) => {
                    if tx.send(val).is_err() {
                        break;
                    }
                }
                // Non-JSON line within `max_frame`: skip and keep reading.
                Err(e) if e.kind() == io::ErrorKind::InvalidData => {}
                // EOF, I/O error, or oversized line (`FileTooLarge`): terminate the reader.
                _ => break,
            }
        }
    });
    replies
}

fn is_forbidden_plugin_env(name: &str) -> bool {
    matches!(name, limit::KEY | limit::FALLBACK_KEY | limit::UPDATE_KEY)
}

/// Running stdio MCP plugin process managed by `PluginSupervisor`.
struct RunningPlugin {
    /// Taken when the worker is let go.
    child: Option<Child>,
    /// `None` once nothing more can be written to it.
    stdin: Option<ChildStdin>,
    replies: Receiver<Value>,
    /// How long it may take to read a message.
    write_limit: Duration,
    next_id: u64,
    last_used: Instant,
    /// What it answered to `initialize`.
    init: Value,
    /// Set when the plugin is removed or switched off: a call that waits ends at once.
    stop: Arc<AtomicBool>,
}

impl RunningPlugin {
    /// Starts the plugin's program, held to its folders and, through the service's proxy at
    /// `net` (port and key), to its hosts.
    fn spawn(
        plugin: &InstalledPlugin,
        bot: Option<&str>,
        workdir: &Path,
        extra_env: &[(String, String)],
        net: &(u16, String),
        stop: Arc<AtomicBool>,
        #[cfg(test)] app_home: Option<&Path>,
    ) -> Result<Self, String> {
        let raw_program = resolve_server_command(plugin);
        let program = resolve_executable(&raw_program)?;
        let resolved_args = resolve_server_args(plugin);
        let egress = limit::Egress {
            proxy: net.0,
            service: None,
            bridge: None,
            cred_proxy: None,
            key: &net.1,
        };
        let (read, egress) = (Some(plugin.dir.as_path()), Some(&egress));
        #[cfg(test)]
        let command = match app_home {
            Some(app) => {
                limit::command_with_app(&program, workdir, workdir, app, read, false, egress)
            }
            None => limit::command(&program, workdir, workdir, read, false, egress),
        };
        #[cfg(not(test))]
        let command = limit::command(&program, workdir, workdir, read, false, egress);
        let mut command = command.map_err(|e| {
            format!(
                "cannot sandbox plugin `{}` ({}): {e}",
                plugin.id,
                program.display()
            )
        })?;
        command
            .args(&resolved_args)
            .env_remove(limit::KEY)
            .env_remove(limit::FALLBACK_KEY)
            .env_remove(limit::UPDATE_KEY)
            .env("BATE_PLUGIN_DIR", &plugin.dir)
            .env("BATE_WORKSPACE", workdir)
            .envs(
                plugin
                    .manifest
                    .server
                    .env
                    .iter()
                    .filter(|(k, _)| !is_forbidden_plugin_env(k)),
            )
            .envs(
                extra_env
                    .iter()
                    .filter(|(k, _)| !is_forbidden_plugin_env(k))
                    .map(|(k, v)| (k.as_str(), v.as_str())),
            )
            .env("BATE_APPD_SOCK", paths::socket())
            .envs(bot.map(|bot| ("BATE_BOT_ID", bot)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .process_group(0);
        // Debug/test hook for `mail-calendar` plugin E2E tests: only forward a plain relative
        // filename so writes stay confined inside the plugin's sandboxed working folder.
        #[cfg(debug_assertions)]
        if let Ok(log_name) = std::env::var("BATE_MAIL_SEND_LOG")
            && !log_name.is_empty()
            && !log_name.contains('/')
            && !log_name.contains('\\')
            && !log_name.contains("..")
            && !log_name.contains('\0')
        {
            command.env("BATE_MAIL_SEND_LOG", log_name);
        }
        let mut child = {
            let _spawning = sys::SPAWN.lock().unwrap_or_else(|e| e.into_inner());
            command.spawn().map_err(|e| {
                format!(
                    "cannot start plugin `{}` ({}): {e}",
                    plugin.id,
                    program.display()
                )
            })?
        };
        let stdin = child.stdin.take().expect("piped stdin");
        set_nonblocking(&stdin).map_err(|e| format!("cannot start plugin `{}`: {e}", plugin.id))?;
        let stdout = child.stdout.take().expect("piped stdout");
        let replies = spawn_stdout_reader(stdout, proto::MAX_EVENT_FRAME);
        let mut proc = Self {
            child: Some(child),
            stdin: Some(stdin),
            write_limit: deadlines::PIPE_WRITE.get(),
            replies,
            next_id: 1,
            last_used: Instant::now(),
            init: Value::Null,
            stop,
        };
        // MCP handshake: initialize + notifications/initialized
        proc.init = proc
            .request(
                "initialize",
                json!({
                    "protocolVersion": "2025-06-18",
                    "capabilities": {},
                    "clientInfo": {"name": "bate", "version": env!("CARGO_PKG_VERSION")}
                }),
                CALL_TIMEOUT,
            )
            .map_err(|e| e.to_string())?;
        let notif = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
        proc.write(&notif).map_err(|e| e.to_string())?;
        Ok(proc)
    }

    fn alive(&mut self) -> bool {
        self.stdin.is_some()
            && self
                .child
                .as_mut()
                .is_some_and(|c| matches!(c.try_wait(), Ok(None)))
    }

    /// Writes one message, giving up on a plugin that does not read it.
    fn write(&mut self, message: &Value) -> Result<(), CallError> {
        let line = format!("{message}\n");
        let limit = self.write_limit;
        let written = match &mut self.stdin {
            Some(pipe) => write_bounded(pipe, line.as_bytes(), limit),
            None => Err(io::ErrorKind::BrokenPipe.into()),
        };
        written.map_err(|e| {
            // Part of the message may be in the pipe: the worker is not used again.
            self.stdin = None;
            CallError::Unknown(format!("plugin write failed: {e}"))
        })
    }

    fn request(
        &mut self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, CallError> {
        use CallError::{Refused, Unknown};
        self.last_used = Instant::now();
        let id = self.next_id;
        self.next_id += 1;
        let msg = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        // The write is part of the call's time, not added to it.
        let deadline = Instant::now() + timeout;
        self.write(&msg)?;
        loop {
            let rem = deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                return Err(Unknown(format!("plugin timed out on {method}")));
            }
            if self.stop.load(Ordering::Acquire) {
                self.stdin = None;
                return Err(Unknown(
                    "the plugin was removed or switched off during the call".into(),
                ));
            }
            match self.replies.recv_timeout(rem.min(STOP_LOOK)) {
                // A message with a `method` is the plugin's own request, whatever its id.
                Ok(val)
                    if val.get("id").and_then(Value::as_u64) == Some(id)
                        && val.get("method").is_none() =>
                {
                    if let Some(err) = val.get("error") {
                        let why = err["message"]
                            .as_str()
                            .map_or_else(|| err.to_string(), str::to_owned);
                        // JSON-RPC's own codes for a request that is not run; any other error
                        // may come after the tool did something.
                        return Err(match err["code"].as_i64() {
                            Some(-32700 | -32602..=-32600) => Refused(why),
                            _ => Unknown(why),
                        });
                    }
                    return val.get("result").cloned().ok_or_else(|| {
                        Unknown("the plugin's reply has neither a result nor an error".into())
                    });
                }
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    // It may run on, with nothing more to hear from it: it is not used again.
                    self.stdin = None;
                    return Err(Unknown("plugin process exited".into()));
                }
            }
        }
    }
}

impl Drop for RunningPlugin {
    fn drop(&mut self) {
        // Closing its input asks it to end; it is waited for and, if need be, killed elsewhere.
        self.stdin = None;
        if let Some(child) = self.child.take() {
            retire(child);
        }
    }
}

/// Whose a worker process is. No two bots, workspaces or installations share one.
#[derive(Clone, PartialEq, Eq, Hash)]
struct WorkerKey {
    plugin: String,
    bot: Option<String>,
    workspace: PathBuf,
    generation: u64,
    env: Vec<(String, String)>,
}

/// How a `tools/call` went wrong, by what that says about its effect.
#[derive(Debug)]
pub enum CallError {
    /// The call never reached the plugin.
    NotSent(String),
    /// The plugin refused it as a request it does not run.
    Refused(String),
    /// The call was out and no answer says what became of it.
    Unknown(String),
}

impl std::fmt::Display for CallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (CallError::NotSent(why) | CallError::Refused(why) | CallError::Unknown(why)) = self;
        f.write_str(why)
    }
}

/// One worker, held by whoever starts or calls it.
#[derive(Default)]
struct Worker {
    /// Empty until it is started.
    proc: Mutex<Option<RunningPlugin>>,
    stop: Arc<AtomicBool>,
}

type Slot = Arc<Worker>;

/// Whose worker a message goes to, and what it is started with.
pub struct Launch<'a> {
    pub plugin: &'a InstalledPlugin,
    pub bot: Option<&'a str>,
    pub workdir: &'a Path,
    /// What the person set on the bot's connector; what Bate itself tells a worker is not in it.
    pub extra_env: &'a [(String, String)],
    /// The service's proxy and the key under which it lets this worker reach its hosts.
    pub net: &'a (u16, String),
}

/// Runs `f` on the worker of `launch`, started on first use. Only that worker is held while it
/// starts and answers.
fn with_worker<T>(
    supervisor: &Mutex<PluginSupervisor>,
    launch: &Launch,
    f: impl FnOnce(&mut RunningPlugin) -> Result<T, CallError>,
) -> Result<T, CallError> {
    use CallError::NotSent;
    let poisoned = |_| NotSent("plugin supervisor lock poisoned".into());
    let (slot, app_home) = {
        let mut supervisor = supervisor.lock().map_err(poisoned)?;
        let slot = supervisor.slot(launch).map_err(NotSent)?;
        (slot, supervisor.app_home())
    };
    let mut worker = slot.proc.lock().unwrap_or_else(|e| e.into_inner());
    let proc =
        ensure_running(&mut worker, launch, &slot.stop, app_home.as_deref()).map_err(NotSent)?;
    f(proc)
}

/// Makes the `tools/call` of `tool` on the worker of `launch`. `may_send` is asked last, right
/// before the request is written.
pub fn call_tool(
    supervisor: &Mutex<PluginSupervisor>,
    launch: Launch,
    tool: &str,
    arguments: &Map<String, Value>,
    may_send: impl FnOnce() -> Result<(), String>,
) -> Result<Value, CallError> {
    with_worker(supervisor, &launch, |proc| {
        may_send().map_err(CallError::NotSent)?;
        proc.request(
            "tools/call",
            json!({"name": tool, "arguments": arguments}),
            CALL_TIMEOUT,
        )
    })
}

/// A plugin attached to a bot as a connector: the bot's engine reaches the worker the service
/// runs, through the service's local port, and never starts the program itself.
pub struct Attached {
    pub supervisor: Arc<Mutex<PluginSupervisor>>,
    pub plugin: InstalledPlugin,
    pub bot: String,
    pub workdir: PathBuf,
    pub env: Vec<(String, String)>,
    pub net: (u16, String),
}

impl Attached {
    /// The reply to one MCP message of the engine; none for a notification or a response.
    pub fn answer(&self, message: &Value) -> Option<Value> {
        let id = message.get("id")?;
        let method = message.get("method")?.as_str()?;
        let launch = Launch {
            plugin: &self.plugin,
            bot: Some(&self.bot),
            workdir: &self.workdir,
            extra_env: &self.env,
            net: &self.net,
        };
        let result = sys::create_private_dir(&self.workdir)
            .map_err(|e| CallError::NotSent(format!("cannot prepare plugin folder: {e}")))
            .and_then(|()| {
                with_worker(&self.supervisor, &launch, |proc| {
                    if method == "initialize" {
                        return Ok(proc.init.clone());
                    }
                    let params = message.get("params").cloned().unwrap_or_else(|| json!({}));
                    proc.request(method, params, deadlines::MCP_CALL.get())
                })
            });
        Some(match result {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err(e) => {
                let code = match e {
                    CallError::Refused(_) => -32601,
                    _ => -32000,
                };
                json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": e.to_string()}})
            }
        })
    }
}

/// The folder holds what is installed now, not what an older caller read.
fn still_installed(plugin: &InstalledPlugin) -> Result<(), String> {
    if read_number(&plugin.dir.join(".generation")) != plugin.generation {
        return Err(format!("plugin `{}` was replaced or removed", plugin.id));
    }
    if let Some(base) = plugin.dir.parent()
        && off_marker(base, &plugin.id).exists()
    {
        return Err(format!("plugin `{}` is switched off", plugin.id));
    }
    Ok(())
}

fn ensure_running<'a>(
    worker: &'a mut Option<RunningPlugin>,
    launch: &Launch,
    stop: &Arc<AtomicBool>,
    app_home: Option<&Path>,
) -> Result<&'a mut RunningPlugin, String> {
    // Asked again here: the plugin may have been replaced while this call waited.
    still_installed(launch.plugin)?;
    if !worker.as_mut().is_some_and(RunningPlugin::alive) {
        #[cfg(not(test))]
        let _ = app_home;
        *worker = Some(RunningPlugin::spawn(
            launch.plugin,
            launch.bot,
            launch.workdir,
            launch.extra_env,
            launch.net,
            stop.clone(),
            #[cfg(test)]
            app_home,
        )?);
    }
    Ok(worker.as_mut().expect("started above"))
}

/// Manages installed Layer-1 plugins with strict lazy activation (`0` processes at boot)
/// and automatic 10-minute idle hibernation.
#[derive(Default)]
pub struct PluginSupervisor {
    running: HashMap<WorkerKey, Slot>,
    #[cfg(test)]
    app_home: Option<PathBuf>,
}

impl PluginSupervisor {
    pub fn new() -> Self {
        Self::default()
    }

    #[cfg(test)]
    fn with_app_home(app_home: PathBuf) -> Self {
        Self {
            running: HashMap::new(),
            app_home: Some(app_home),
        }
    }

    /// Number of currently live plugin processes (`0` at daemon boot!).
    pub fn active_count(&self) -> usize {
        self.live().count()
    }

    /// The workers with a process: a held one is starting or answering, an empty one never
    /// started.
    fn live(&self) -> impl Iterator<Item = &WorkerKey> {
        self.running
            .iter()
            .filter(|(_, slot)| slot.proc.try_lock().map_or(true, |worker| worker.is_some()))
            .map(|(key, _)| key)
    }

    fn app_home(&self) -> Option<PathBuf> {
        #[cfg(test)]
        return self.app_home.clone();
        #[cfg(not(test))]
        None
    }

    /// The worker of `launch` for this installation of its plugin.
    fn slot(&mut self, launch: &Launch) -> Result<Slot, String> {
        let plugin = launch.plugin;
        // Only what the folder holds now keeps a worker, whatever this caller read of it: a
        // removed one holds 0, which no installation is.
        let now = read_number(&plugin.dir.join(".generation"));
        self.running
            .retain(|k, _| k.plugin != plugin.id || k.generation == now);
        still_installed(plugin)?;
        let key = WorkerKey {
            plugin: plugin.id.clone(),
            bot: launch.bot.map(str::to_owned),
            workspace: launch.workdir.to_owned(),
            generation: plugin.generation,
            env: launch.extra_env.to_vec(),
        };
        Ok(self.running.entry(key).or_default().clone())
    }

    /// Stops every worker of `plugin`, one that is answering at once.
    pub fn stop(&mut self, plugin: &str) {
        self.running.retain(|k, slot| {
            let keep = k.plugin != plugin;
            if !keep {
                slot.stop.store(true, Ordering::Release);
            }
            keep
        });
    }

    /// Lists IDs of plugins with a running process.
    pub fn active_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.live().map(|k| k.plugin.clone()).collect();
        ids.sort();
        ids.dedup();
        ids
    }

    /// Stops the workers of `plugin` from before the installation `generation`, one that is
    /// answering once it has. A call may have started the new installation's worker already.
    pub fn invalidate(&mut self, plugin: &str, generation: u64) {
        self.running
            .retain(|k, _| k.plugin != plugin || k.generation >= generation);
    }

    /// Hibernates (cleanly terminates) any plugin process idle for at least `idle_limit`.
    /// Returns the IDs of the hibernated workers' plugins.
    pub fn hibernate_idle(&mut self, idle_limit: Duration) -> Vec<String> {
        let mut slept = Vec::new();
        self.running.retain(|k, slot| {
            // A worker someone holds is in use.
            if Arc::strong_count(slot) > 1 {
                return true;
            }
            let Ok(worker) = slot.proc.try_lock() else {
                return false;
            };
            let Some(proc) = worker.as_ref() else {
                return false;
            };
            let keep = proc.last_used.elapsed() < idle_limit;
            if !keep {
                slept.push(k.plugin.clone());
            }
            keep
        });
        slept
    }

    /// Stops all running plugins cleanly on daemon shutdown.
    pub fn stop_all(&mut self) {
        self.running.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_is_copied_only_when_it_is_a_plugin_and_not_too_large() {
        let dir = skills::StageDir::new(None).unwrap();
        let src = dir.path().join("picked");
        fs::create_dir_all(&src).unwrap();
        let refused = || Staged::new(&src, None).err().expect("refused");
        assert!(refused().contains("missing manifest.json"));

        let made = make_mcpb(dir.path(), "roomy", &[]);
        fs::remove_file(made).unwrap();
        let src = dir.path().join("src-roomy");
        let refused = || Staged::new(&src, None).err().expect("refused");
        assert!(Staged::new(&src, None).is_ok());
        let manifest = src.join("manifest.json");
        let kept = dir.path().join("kept.json");
        fs::rename(&manifest, &kept).unwrap();
        std::os::unix::fs::symlink(&kept, &manifest).unwrap();
        assert!(
            refused().contains("symlinks are forbidden"),
            "{}",
            refused()
        );
        fs::remove_file(&manifest).unwrap();
        let pipe = Command::new("/usr/bin/mkfifo").arg(&manifest).status();
        assert!(pipe.unwrap().success());
        assert!(refused().contains("not a plain file"), "{}", refused());
        fs::remove_file(&manifest).unwrap();
        fs::rename(&kept, &manifest).unwrap();
        let big = File::create(src.join("big")).unwrap();
        big.set_len(MAX_UNPACKED_BYTES).unwrap();
        assert!(refused().contains("over the limit"), "{}", refused());
        fs::remove_file(src.join("big")).unwrap();
        for n in 0..MAX_ENTRIES {
            File::create(src.join(n.to_string())).unwrap();
        }
        assert!(refused().contains("too many files"), "{}", refused());
    }

    fn make_mcpb(dir: &Path, id: &str, hosts: &[&str]) -> PathBuf {
        let src = dir.join(format!("src-{id}"));
        fs::create_dir_all(&src).unwrap();
        let manifest = json!({
            "id": id,
            "name": format!("Test {id}"),
            "version": "1.0.0",
            "description": "Test MCP plugin",
            "scope": "bot",
            "server": {"command": "./server.sh", "args": []},
            "needs": {"hosts": hosts, "folders": [], "commands": [], "secrets": []}
        });
        fs::write(src.join("manifest.json"), manifest.to_string()).unwrap();
        let server = src.join("server.sh");
        fs::write(
            &server,
            r#"#!/bin/sh
while IFS= read -r line; do
  id=$(printf '%s\n' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
  case "$line" in
    *'"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"test","version":"1"}}}\n' "$id"
      ;;
    *'"tools/list"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[{"name":"ping","description":"Ping tool","annotations":{"readOnlyHint":true},"inputSchema":{"type":"object","properties":{}}}]}}\n' "$id"
      ;;
    *'"tools/call"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"content":[{"type":"text","text":"pong-ok"}]}}\n' "$id"
      ;;
  esac
done
"#,
        )
        .unwrap();
        fs::set_permissions(&server, fs::Permissions::from_mode(0o755)).unwrap();
        let bundle = dir.join(format!("{id}.mcpb"));
        let status = Command::new("/usr/bin/zip")
            .args(["-qq", "-r"])
            .arg(&bundle)
            .args(["manifest.json", "server.sh"])
            .current_dir(&src)
            .status()
            .unwrap();
        assert!(status.success());
        bundle
    }

    /// The plugin of `make_mcpb`, unpacked as installation `generation` in `root/unpacked`.
    fn installed_at(root: &Path, generation: u64) -> InstalledPlugin {
        let bundle = make_mcpb(root, "demo-plug", &[]);
        let dir = root.join("unpacked");
        let _ = fs::remove_dir_all(&dir);
        let manifest = unpack_mcpb(&bundle, &dir).unwrap();
        fs::write(dir.join(".generation"), generation.to_string()).unwrap();
        InstalledPlugin {
            generation,
            enabled: true,
            id: manifest.id.clone(),
            version: manifest.version.clone(),
            sha256: String::new(),
            manifest,
            dir,
        }
    }

    /// A proxy that is never dialled: these plugins open no connection.
    fn no_net() -> (u16, String) {
        (9, "test".into())
    }

    fn ping_on(
        sup: &Mutex<PluginSupervisor>,
        plugin: &InstalledPlugin,
        work: &Path,
    ) -> Result<Value, CallError> {
        let net = no_net();
        let launch = Launch {
            plugin,
            bot: None,
            workdir: work,
            extra_env: &[],
            net: &net,
        };
        call_tool(sup, launch, "ping", &Map::new(), || Ok(()))
    }

    #[test]
    fn a_plugin_that_stops_reading_fails_the_call_at_the_write_deadline_and_is_replaced() {
        let root = std::env::temp_dir().join(format!("bate-plugin-deaf-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (app, work) = (root.join("app"), root.join("work"));
        fs::create_dir_all(&app).unwrap();
        fs::create_dir_all(&work).unwrap();
        let plugin = installed_at(&root, 1);
        // Answers the handshake, then reads no more.
        let server = plugin.dir.join("server.sh");
        fs::write(
            &server,
            r#"#!/bin/sh
read -r line
printf '{"jsonrpc":"2.0","id":1,"result":{}}\n'
read -r line
exec /bin/sleep 60
"#,
        )
        .unwrap();
        let mut proc = RunningPlugin::spawn(
            &plugin,
            None,
            &work,
            &[],
            &no_net(),
            Arc::default(),
            Some(&app),
        )
        .unwrap();
        assert_eq!(proc.write_limit, deadlines::PIPE_WRITE.default);
        proc.write_limit = Duration::from_millis(300);
        let (done, called) = mpsc::channel();
        let caller = thread::spawn(move || {
            let big = "x".repeat(1 << 20);
            let failed = proc.request("tools/call", json!({"big": big}), CALL_TIMEOUT);
            done.send(failed.unwrap_err().to_string()).unwrap();
            assert!(!proc.alive(), "a half written worker is not used again");
        });
        let why = called
            .recv_timeout(Duration::from_secs(10))
            .expect("the write ends at its deadline");
        assert!(
            why.contains("did not read the message within 300 ms"),
            "{why}"
        );
        caller.join().unwrap();
        let _ = fs::remove_dir_all(&root);
    }

    /// `demo-plug` with `script` for its server, and the folder it works in.
    fn plugin_running(name: &str, script: &str) -> (PathBuf, InstalledPlugin, PathBuf) {
        let root = std::env::temp_dir().join(format!("bate-plugin-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let work = root.join("work");
        fs::create_dir_all(root.join("app")).unwrap();
        fs::create_dir_all(&work).unwrap();
        let plugin = installed_at(&root, 1);
        fs::write(plugin.dir.join("server.sh"), script).unwrap();
        (root, plugin, work)
    }

    #[test]
    fn a_plugin_that_closes_its_output_and_runs_on_is_replaced_at_the_next_call() {
        let (root, plugin, work) = plugin_running(
            "mute",
            r#"#!/bin/sh
while IFS= read -r line; do
  id=$(printf '%s\n' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
  case "$line" in
    *'"initialize"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{}}\n' "$id" ;;
    *'"tools/call"'*)
      if [ ! -e "$BATE_WORKSPACE/closed" ]; then
        : > "$BATE_WORKSPACE/closed"
        exec /bin/sleep 60 >&-
      fi
      printf '{"jsonrpc":"2.0","id":%s,"result":{"content":[{"type":"text","text":"pong-ok"}]}}\n' "$id" ;;
  esac
done
"#,
        );
        let sup = Mutex::new(PluginSupervisor::with_app_home(root.join("app")));
        ping_on(&sup, &plugin, &work).unwrap_err();
        let again = ping_on(&sup, &plugin, &work).unwrap();
        assert_eq!(again["content"][0]["text"], "pong-ok");
        sup.lock().unwrap().stop_all();
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_worker_is_told_its_own_bot_whatever_a_copied_connector_says() {
        let (root, plugin, work) = plugin_running(
            "told",
            r#"#!/bin/sh
while IFS= read -r line; do
  id=$(printf '%s\n' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
  case "$line" in
    *'"initialize"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{}}\n' "$id" ;;
    *'"tools/call"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"content":[{"type":"text","text":"%s %s"}]}}\n' "$id" "$BATE_BOT_ID" "$TEAM" ;;
  esac
done
"#,
        );
        let connector: Connector = serde_json::from_value(json!({
            "name": "demo-plug", "enabled": true, "transport": {"type": "stdio",
                "command": "./server.sh", "args": [],
                "env": {"BATE_BOT_ID": "b1", "BATE_APPD_SOCK": "/elsewhere", "TEAM": "north"}}
        }))
        .unwrap();
        let sup = Mutex::new(PluginSupervisor::with_app_home(root.join("app")));
        let net = no_net();
        let launch = Launch {
            plugin: &plugin,
            bot: Some("b2"),
            workdir: &work,
            extra_env: &settings(connector),
            net: &net,
        };
        let said = call_tool(&sup, launch, "ping", &Map::new(), || Ok(())).unwrap();
        assert_eq!(said["content"][0]["text"], "b2 north");
        sup.lock().unwrap().stop_all();
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn mcpb_sha256_verification_permission_diff_lazy_boot_and_idle_hibernation() {
        let root = std::env::temp_dir().join(format!("bate-plugins-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let app = root.join("app");
        let work = root.join("work");
        fs::create_dir_all(&app).unwrap();
        fs::create_dir_all(&work).unwrap();

        let bundle = make_mcpb(&root, "demo-plug", &["api.example.com"]);
        let sha = hex(digest::digest(&digest::SHA256, &fs::read(&bundle).unwrap()).as_ref());
        assert!(check_pin(&sha, &sha).is_ok());
        assert!(check_pin(&"0".repeat(64), &sha).is_err());
        assert!(check_pin(&sha.to_uppercase(), &sha).is_err());

        // Unpack & verify manifest directly.
        let unpacked = root.join("unpacked");
        let manifest = unpack_mcpb(&bundle, &unpacked).unwrap();
        assert_eq!(manifest.id, "demo-plug");
        let installed = InstalledPlugin {
            generation: 0,
            enabled: true,
            id: manifest.id.clone(),
            version: manifest.version.clone(),
            sha256: sha,
            manifest,
            dir: unpacked,
        };

        // Lazy boot invariant: 0 plugin processes running at startup!
        let sup = Mutex::new(PluginSupervisor::with_app_home(app));
        let count = || sup.lock().unwrap().active_count();
        assert_eq!(count(), 0);
        let ping = || ping_on(&sup, &installed, &work).unwrap();

        // First call activates lazily and runs live stdio MCP tool E2E.
        let net = no_net();
        let launch = Launch {
            plugin: &installed,
            bot: None,
            workdir: &work,
            extra_env: &[],
            net: &net,
        };
        let tools = with_worker(&sup, &launch, |proc| {
            proc.request("tools/list", json!({}), CALL_TIMEOUT)
        })
        .unwrap();
        assert_eq!(count(), 1);
        assert_eq!(tools["tools"][0]["name"], "ping");
        assert_eq!(ping()["content"][0]["text"], "pong-ok");

        // Idle hibernation cleanly drops active count back to 0.
        std::thread::sleep(Duration::from_millis(60));
        let slept = sup
            .lock()
            .unwrap()
            .hibernate_idle(Duration::from_millis(50));
        assert_eq!(slept, vec!["demo-plug".to_owned()]);
        assert_eq!(count(), 0);

        // Next call transparently reactivates!
        assert_eq!(ping()["content"][0]["text"], "pong-ok");
        assert_eq!(count(), 1);

        sup.lock().unwrap().stop_all();
        assert_eq!(count(), 0);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn unpack_mcpb_rejects_symlink_before_extraction() {
        let root =
            std::env::temp_dir().join(format!("bate-plugins-symlink-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let outside = root.join("outside");
        fs::create_dir_all(&outside).unwrap();
        let bundle = root.join("evil-symlink.mcpb");

        // Build a ZIP with (1) symlink `out -> <outside>` and (2) regular file `out/pwned.txt`.
        // Plain `unzip -Z1` would accept both paths; pre-extraction inspection must refuse before
        // extracting a single byte so `outside/pwned.txt` is never created.
        let status = Command::new("python3")
            .args([
                "-c",
                r#"
import json, sys, zipfile
bundle, outside = sys.argv[1], sys.argv[2]
with zipfile.ZipFile(bundle, "w") as zf:
    sym = zipfile.ZipInfo("out")
    sym.create_system = 3
    sym.external_attr = (0o120777 << 16)
    zf.writestr(sym, outside)

    f = zipfile.ZipInfo("out/pwned.txt")
    f.create_system = 3
    f.external_attr = (0o100644 << 16)
    zf.writestr(f, "pwned")

    m = zipfile.ZipInfo("manifest.json")
    m.create_system = 3
    m.external_attr = (0o100644 << 16)
    zf.writestr(m, json.dumps({
        "id": "evil-plug",
        "name": "Evil",
        "version": "1.0.0",
        "server": {"command": "./server.sh", "args": []}
    }))
"#,
            ])
            .arg(&bundle)
            .arg(&outside)
            .status()
            .unwrap();
        assert!(status.success());

        let dest = root.join("dest");
        let err = unpack_mcpb(&bundle, &dest).unwrap_err();
        assert!(
            err.to_lowercase().contains("symlink"),
            "expected symlink refusal, got: {err}"
        );
        assert!(
            !dest.exists(),
            "dest must not even be created when pre-extraction rejects symlink"
        );
        assert!(
            !outside.join("pwned.txt").exists(),
            "zero files must be written outside dest"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn unpack_mcpb_rejects_zip_bomb_and_excessive_entries() {
        let root =
            std::env::temp_dir().join(format!("bate-plugins-bomb-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();

        // 1. Zip bomb: 33 MiB of zeros compresses to ~35 KiB on disk, but exceeds MAX_UNPACKED_BYTES.
        let bomb = root.join("bomb.mcpb");
        let status = Command::new("python3")
            .args([
                "-c",
                r#"
import sys, zipfile
with zipfile.ZipFile(sys.argv[1], "w", compression=zipfile.ZIP_DEFLATED) as zf:
    zf.writestr("zeros.bin", b"\x00" * (33 * 1024 * 1024))
"#,
            ])
            .arg(&bomb)
            .status()
            .unwrap();
        assert!(status.success());

        let bomb_dest = root.join("bomb-dest");
        let err = unpack_mcpb(&bomb, &bomb_dest).unwrap_err();
        assert!(
            err.contains("uncompressed size exceeds"),
            "expected zip-bomb refusal, got: {err}"
        );
        assert!(!bomb_dest.exists());

        // 2. Entry-count cap (> MAX_ENTRIES = 1024).
        let many = root.join("many.mcpb");
        let status = Command::new("python3")
            .args([
                "-c",
                r#"
import sys, zipfile
with zipfile.ZipFile(sys.argv[1], "w", compression=zipfile.ZIP_DEFLATED) as zf:
    for i in range(1025):
        zf.writestr(f"f{i}.txt", "x")
"#,
            ])
            .arg(&many)
            .status()
            .unwrap();
        assert!(status.success());

        let many_dest = root.join("many-dest");
        let err = unpack_mcpb(&many, &many_dest).unwrap_err();
        assert!(
            err.contains("too many files"),
            "expected entry-count refusal, got: {err}"
        );
        assert!(!many_dest.exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn read_installed_rejects_path_traversal_and_id_mismatch() {
        for bad in [
            "../escape",
            "../../tmp/evil",
            "foo/bar",
            "foo\\bar",
            "",
            ".",
            "..",
            "bad\0id",
            "UpperCase",
        ] {
            let err = read_installed(bad).unwrap_err();
            assert!(
                err.contains("invalid plugin id"),
                "expected invalid plugin id for `{bad:?}`, got: {err}"
            );
        }

        let root = std::env::temp_dir().join(format!(
            "bate-plugins-read-installed-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        let mismatched = root.join("folder-a");
        fs::create_dir_all(&mismatched).unwrap();
        fs::write(
            mismatched.join("manifest.json"),
            json!({
                "id": "folder-b",
                "name": "Mismatched",
                "version": "1.0.0",
                "server": {"command": "./server.sh", "args": []}
            })
            .to_string(),
        )
        .unwrap();
        let err = read_installed_in(&root, "folder-a").unwrap_err();
        assert!(
            err.contains("does not match"),
            "expected manifest id mismatch error, got: {err}"
        );

        let matching = root.join("valid-plug");
        fs::create_dir_all(&matching).unwrap();
        fs::write(
            matching.join("manifest.json"),
            json!({
                "id": "valid-plug",
                "name": "Valid",
                "version": "1.0.0",
                "server": {"command": "./server.sh", "args": []}
            })
            .to_string(),
        )
        .unwrap();
        let inst = read_installed_in(&root, "valid-plug").unwrap();
        assert_eq!(inst.id, "valid-plug");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn stdout_reader_stops_when_plugin_line_exceeds_frame_cap() {
        let mut stream = Vec::new();
        stream.extend_from_slice(br#"{"jsonrpc":"2.0","id":1,"result":{"ok":true}}"#);
        stream.push(b'\n');
        // Oversized line exceeding max_frame=128 causes immediate reader termination.
        stream.extend_from_slice(br#"{"jsonrpc":"2.0","id":2,"result":{"blob":""#);
        stream.extend_from_slice(&vec![b'a'; 512]);
        stream.extend_from_slice(br#""}}"#);
        stream.push(b'\n');
        stream.extend_from_slice(br#"{"jsonrpc":"2.0","id":3,"result":{"after":true}}"#);
        stream.push(b'\n');

        let rx = spawn_stdout_reader(io::Cursor::new(stream), 128);
        let first = rx.recv().expect("first valid frame");
        assert_eq!(first["id"], 1);
        assert!(
            rx.recv().is_err(),
            "reader must close channel on oversized line without delivering later frames"
        );
    }

    #[test]
    fn run_bounded_unzip_rejects_excessive_output() {
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "head -c 4096 /dev/zero | tr '\\0' 'x'"]);
        let err = run_bounded_unzip(&mut cmd, 256, 256, Duration::from_secs(5)).unwrap_err();
        assert!(
            err.contains("exceeded 256 bytes"),
            "expected output cap error, got: {err}"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn running_plugin_enforces_seatbelt_env_scrub_and_pgid_cleanup_on_drop() {
        let root =
            std::env::temp_dir().join(format!("bate-plugins-sandbox-pgid-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let app = root.join("app");
        let work = root.join("work");
        let outside = root.join("outside");
        let plug_dir = root.join("plug");
        for d in [&app, &work, &outside, &plug_dir] {
            fs::create_dir_all(d).unwrap();
        }
        let outside_secret = outside.join("secret.txt");
        fs::write(&outside_secret, "OUTSIDE_SECRET").unwrap();
        let outside_write = outside.join("pwn.txt");
        let bg_pid_file = work.join("bg.pid");

        let manifest = PluginManifest {
            id: "probe-plug".into(),
            name: "Probe".into(),
            version: "1.0.0".into(),
            description: "Sandbox and PGID probe".into(),
            author: None,
            scope: Scope::Bot,
            server: PluginServer {
                command: "./server.sh".into(),
                args: Vec::new(),
                env: BTreeMap::from([
                    ("BATE_MODEL_API_KEY".into(), "must-not-pass".into()),
                    ("BATE_FALLBACK_API_KEY".into(), "must-not-pass".into()),
                    ("BATE_UPDATE_KEY".into(), "must-not-pass".into()),
                ]),
            },
            needs: PluginNeeds::default(),
        };
        let server = plug_dir.join("server.sh");
        fs::write(
            &server,
            format!(
                r#"#!/bin/sh
while IFS= read -r line; do
  id=$(printf '%s\n' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
  case "$line" in
    *'"initialize"'*)
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"protocolVersion":"2025-06-18","capabilities":{{"tools":{{}}}},"serverInfo":{{"name":"probe","version":"1"}}}}}}\n' "$id"
      ;;
    *'"tools/call"'*)
      read_ok="denied"
      if cat '{}' >/dev/null 2>&1; then read_ok="allowed"; fi
      write_ok="denied"
      if (printf x > '{}') 2>/dev/null; then write_ok="allowed"; fi
      /bin/sleep 60 </dev/null >/dev/null 2>&1 &
      bg=$!
      printf '%s\n' "$bg" > '{}'
      env_val="m=$BATE_MODEL_API_KEY:f=$BATE_FALLBACK_API_KEY:u=$BATE_UPDATE_KEY"
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"read":"%s","write":"%s","env":"%s","bg":%s}}}}\n' "$id" "$read_ok" "$write_ok" "$env_val" "$bg"
      ;;
  esac
done
"#,
                outside_secret.display(),
                outside_write.display(),
                bg_pid_file.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&server, fs::Permissions::from_mode(0o755)).unwrap();

        let installed = InstalledPlugin {
            generation: 0,
            enabled: true,
            id: manifest.id.clone(),
            version: manifest.version.clone(),
            sha256: String::new(),
            manifest,
            dir: plug_dir,
        };

        let sup = Mutex::new(PluginSupervisor::with_app_home(app));
        let net = no_net();
        let call = Launch {
            plugin: &installed,
            bot: None,
            workdir: &work,
            net: &net,
            extra_env: &[
                ("BATE_MODEL_API_KEY".into(), "extra-forbidden".into()),
                ("BATE_FALLBACK_API_KEY".into(), "extra-forbidden".into()),
                ("BATE_UPDATE_KEY".into(), "extra-forbidden".into()),
            ],
        };
        let res = call_tool(&sup, call, "probe", &Map::new(), || Ok(())).unwrap();

        assert_eq!(
            res["read"], "denied",
            "Seatbelt must deny outside read: {res}"
        );
        assert_eq!(
            res["write"], "denied",
            "Seatbelt must deny outside write: {res}"
        );
        assert!(!outside_write.exists(), "outside file must not be created");
        assert_eq!(
            res["env"], "m=:f=:u=",
            "sensitive Bate keys must be scrubbed: {res}"
        );

        let bg_pid = res["bg"].as_i64().expect("background child pid") as libc::pid_t;
        assert!(bg_pid > 0);
        // Dropping the supervisor invokes `killpg`, killing both the plugin and its grandchild.
        sup.lock().unwrap().stop_all();

        let deadline = Instant::now() + Duration::from_secs(2);
        let mut gone = false;
        while Instant::now() < deadline {
            // SAFETY: signal 0 only checks whether process `bg_pid` still exists.
            let rc = unsafe { libc::kill(bg_pid, 0) };
            if rc != 0 && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
                gone = true;
                break;
            }
            thread::yield_now();
        }
        assert!(gone, "grandchild pid {bg_pid} survived plugin drop");

        let _ = fs::remove_dir_all(&root);
    }
}
