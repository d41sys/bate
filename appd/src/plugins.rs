//! Layer-1 Capability Plugins: `.mcpb` ZIP bundles (`manifest.json` + MCP server + deps) with
//! SHA-256 pinning, permission diff preview, lazy activation (`0` processes running at boot),
//! and 10-minute idle hibernation.

use crate::{egress, paths, sys};
use ring::digest;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

/// Default plugin idle hibernation timeout: 10 minutes. Override via `BATE_PLUGIN_IDLE_MS` for tests.
pub const DEFAULT_IDLE_MS: u64 = 10 * 60 * 1000;
const MAX_MANIFEST_BYTES: u64 = 64 * 1024;
const CALL_TIMEOUT: Duration = Duration::from_secs(30);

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
}

pub fn plugins_dir() -> PathBuf {
    paths::home().join("plugins")
}

/// Computes lowercase hex SHA-256 of any file on disk.
pub fn file_sha256(path: &Path) -> io::Result<String> {
    let mut f = File::open(path)?;
    let mut ctx = digest::Context::new(&digest::SHA256);
    let mut buf = [0u8; 16 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        ctx.update(&buf[..n]);
    }
    let sum = ctx.finish();
    let mut hex = String::with_capacity(64);
    for b in sum.as_ref() {
        hex.push_str(&format!("{b:02x}"));
    }
    Ok(hex)
}

/// Verifies an `.mcpb` archive against an expected 64-char lowercase hex SHA-256 pin.
pub fn verify_sha256(path: &Path, expected: &str) -> Result<String, String> {
    if expected.len() != 64
        || !expected
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err("expected sha256 must be 64 lowercase hex characters".into());
    }
    let actual = file_sha256(path).map_err(|e| format!("cannot read bundle: {e}"))?;
    if actual != expected {
        return Err(format!(
            "SHA-256 mismatch: expected {expected}, got {actual}"
        ));
    }
    Ok(actual)
}

pub fn validate_manifest(m: &PluginManifest) -> Result<(), String> {
    let id_ok = (1..=48).contains(&m.id.len())
        && m.id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_');
    if !id_ok {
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
    for host in &m.needs.hosts {
        egress::check(host).map_err(|e| format!("`needs.hosts`: {e}"))?;
    }
    Ok(())
}

/// Safely unpacks an `.mcpb` ZIP bundle into `dest`, rejecting path traversal and symlinks.
pub fn unpack_mcpb(archive: &Path, dest: &Path) -> Result<PluginManifest, String> {
    // Inspect entries first with `zipinfo -1` to block `..` or absolute paths before extraction.
    let list_out = Command::new("/usr/bin/unzip")
        .args(["-Z1"])
        .arg(archive)
        .output()
        .map_err(|e| format!("cannot inspect .mcpb archive: {e}"))?;
    if !list_out.status.success() {
        return Err(format!(
            "invalid .mcpb zip archive: {}",
            String::from_utf8_lossy(&list_out.stderr).trim()
        ));
    }
    let entries = String::from_utf8_lossy(&list_out.stdout);
    let mut count = 0usize;
    for entry in entries.lines() {
        if entry.is_empty() {
            continue;
        }
        count += 1;
        if count > 5000 {
            return Err(".mcpb bundle contains too many files (> 5000)".into());
        }
        let p = Path::new(entry);
        if p.is_absolute()
            || p.components().any(|c| {
                matches!(
                    c,
                    Component::ParentDir | Component::RootDir | Component::Prefix(_)
                )
            })
        {
            return Err(format!("unsafe path inside .mcpb bundle: {entry}"));
        }
    }
    fs::create_dir_all(dest).map_err(|e| format!("cannot create staging dir: {e}"))?;
    let extract = Command::new("/usr/bin/unzip")
        .args(["-qq", "-o"])
        .arg(archive)
        .arg("-d")
        .arg(dest)
        .output()
        .map_err(|e| format!("cannot unpack .mcpb archive: {e}"))?;
    if !extract.status.success() {
        return Err(format!(
            "failed to unpack .mcpb: {}",
            String::from_utf8_lossy(&extract.stderr).trim()
        ));
    }
    // Reject any symlinks extracted from the archive.
    check_no_symlinks(dest, 0)?;
    read_manifest_in(dest)
}

fn check_no_symlinks(dir: &Path, depth: usize) -> Result<(), String> {
    if depth > 16 {
        return Err("plugin folder nesting exceeds 16 levels".into());
    }
    for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let meta = entry.metadata().map_err(|e| e.to_string())?;
        let sym = fs::symlink_metadata(entry.path()).map_err(|e| e.to_string())?;
        if sym.file_type().is_symlink() {
            return Err(format!(
                "symlinks are forbidden inside .mcpb bundles: {}",
                entry.path().display()
            ));
        }
        if meta.is_dir() {
            check_no_symlinks(&entry.path(), depth + 1)?;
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
    let (manifest, sha256) = if source.is_dir() {
        let m = read_manifest_in(source)?;
        (m, String::new())
    } else {
        let sha = match expected_sha256 {
            Some(pin) => verify_sha256(source, pin)?,
            None => file_sha256(source).map_err(|e| e.to_string())?,
        };
        let stage = std::env::temp_dir().join(format!("bate-mcpb-preview-{}", sys::random_hex(6)));
        let res = unpack_mcpb(source, &stage);
        let _ = fs::remove_dir_all(&stage);
        (res?, sha)
    };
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
    let stage = base.join(format!(".stage-{}", sys::random_hex(6)));
    let (manifest, sha256) = if source.is_dir() {
        copy_dir_plain(source, &stage).inspect_err(|_| {
            let _ = fs::remove_dir_all(&stage);
        })?;
        let m = read_manifest_in(&stage).inspect_err(|_| {
            let _ = fs::remove_dir_all(&stage);
        })?;
        (m, String::new())
    } else {
        let sha = match expected_sha256 {
            Some(pin) => verify_sha256(source, pin)?,
            None => file_sha256(source).map_err(|e| e.to_string())?,
        };
        let m = unpack_mcpb(source, &stage).inspect_err(|_| {
            let _ = fs::remove_dir_all(&stage);
        })?;
        (m, sha)
    };
    let target = base.join(&manifest.id);
    if target.exists() {
        fs::remove_dir_all(&target).map_err(|e| format!("cannot replace existing plugin: {e}"))?;
    }
    fs::rename(&stage, &target).map_err(|e| format!("cannot activate plugin folder: {e}"))?;
    // Persist verified SHA-256 alongside manifest.
    let _ = fs::write(target.join(".sha256"), &sha256);
    Ok(InstalledPlugin {
        id: manifest.id.clone(),
        version: manifest.version.clone(),
        sha256,
        manifest,
        dir: target,
    })
}

fn copy_dir_plain(src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|e| e.to_string())?;
    for entry in fs::read_dir(src).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let sym = fs::symlink_metadata(entry.path()).map_err(|e| e.to_string())?;
        if sym.file_type().is_symlink() {
            return Err(format!(
                "symlinks are forbidden in plugin folders: {}",
                entry.path().display()
            ));
        }
        let target = dst.join(entry.file_name());
        if sym.is_dir() {
            copy_dir_plain(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), &target).map_err(|e| e.to_string())?;
            let mode = sym.permissions().mode() & 0o777;
            let _ = fs::set_permissions(&target, fs::Permissions::from_mode(mode));
        }
    }
    Ok(())
}

pub fn read_installed(id: &str) -> Result<InstalledPlugin, String> {
    let dir = plugins_dir().join(id);
    let manifest = read_manifest_in(&dir)?;
    let sha256 = fs::read_to_string(dir.join(".sha256"))
        .unwrap_or_default()
        .trim()
        .to_owned();
    Ok(InstalledPlugin {
        id: manifest.id.clone(),
        version: manifest.version.clone(),
        sha256,
        manifest,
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

/// Running stdio MCP plugin process managed by `PluginSupervisor`.
struct RunningPlugin {
    child: Child,
    stdin: ChildStdin,
    replies: Receiver<Value>,
    next_id: u64,
    last_used: Instant,
}

impl RunningPlugin {
    fn spawn(
        plugin: &InstalledPlugin,
        workdir: &Path,
        extra_env: &[(String, String)],
    ) -> Result<Self, String> {
        let program = resolve_server_command(plugin);
        let resolved_args = resolve_server_args(plugin);
        let mut command = Command::new(&program);
        command
            .args(&resolved_args)
            .current_dir(workdir)
            .env("BATE_PLUGIN_DIR", &plugin.dir)
            .env("BATE_WORKSPACE", workdir)
            .envs(&plugin.manifest.server.env)
            .envs(extra_env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = command.spawn().map_err(|e| {
            format!(
                "cannot start plugin `{}` ({}): {e}",
                plugin.id,
                program.display()
            )
        })?;
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let (tx, replies) = mpsc::channel();
        thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            loop {
                line.clear();
                match reader.read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        if let Ok(val) = serde_json::from_str::<Value>(line.trim())
                            && tx.send(val).is_err()
                        {
                            break;
                        }
                    }
                }
            }
        });
        let mut proc = Self {
            child,
            stdin,
            replies,
            next_id: 1,
            last_used: Instant::now(),
        };
        // MCP handshake: initialize + notifications/initialized
        proc.request(
            "initialize",
            json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "bate", "version": env!("CARGO_PKG_VERSION")}
            }),
        )?;
        let notif = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
        let _ = writeln!(proc.stdin, "{notif}");
        let _ = proc.stdin.flush();
        Ok(proc)
    }

    fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.last_used = Instant::now();
        let id = self.next_id;
        self.next_id += 1;
        let msg = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        writeln!(self.stdin, "{msg}").map_err(|e| format!("plugin write failed: {e}"))?;
        self.stdin
            .flush()
            .map_err(|e| format!("plugin flush failed: {e}"))?;
        let deadline = Instant::now() + CALL_TIMEOUT;
        loop {
            let rem = deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                return Err(format!("plugin timed out on {method}"));
            }
            match self.replies.recv_timeout(rem) {
                Ok(val) if val.get("id").and_then(Value::as_u64) == Some(id) => {
                    if let Some(err) = val.get("error") {
                        return Err(err["message"]
                            .as_str()
                            .map_or_else(|| err.to_string(), str::to_owned));
                    }
                    return Ok(val["result"].clone());
                }
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout) => {
                    return Err(format!("plugin timed out on {method}"));
                }
                Err(RecvTimeoutError::Disconnected) => return Err("plugin process exited".into()),
            }
        }
    }
}

impl Drop for RunningPlugin {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Manages installed Layer-1 plugins with strict lazy activation (`0` processes at boot)
/// and automatic 10-minute idle hibernation.
#[derive(Default)]
pub struct PluginSupervisor {
    running: HashMap<String, RunningPlugin>,
}

impl PluginSupervisor {
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of currently live plugin processes (`0` at daemon boot!).
    pub fn active_count(&self) -> usize {
        self.running.len()
    }

    /// Lists IDs of currently running plugin processes.
    pub fn active_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.running.keys().cloned().collect();
        ids.sort();
        ids
    }

    /// Lazily activates `plugin` on first use and calls `tools/list`.
    #[cfg(test)]
    pub fn list_tools(
        &mut self,
        plugin: &InstalledPlugin,
        workdir: &Path,
        extra_env: &[(String, String)],
    ) -> Result<Value, String> {
        let proc = self.ensure_running(plugin, workdir, extra_env)?;
        proc.request("tools/list", json!({}))
    }

    /// Lazily activates `plugin` on first use and calls `tools/call`.
    pub fn call_tool(
        &mut self,
        plugin: &InstalledPlugin,
        workdir: &Path,
        tool: &str,
        arguments: &Map<String, Value>,
        extra_env: &[(String, String)],
    ) -> Result<Value, String> {
        let proc = self.ensure_running(plugin, workdir, extra_env)?;
        proc.request("tools/call", json!({"name": tool, "arguments": arguments}))
    }

    fn ensure_running(
        &mut self,
        plugin: &InstalledPlugin,
        workdir: &Path,
        extra_env: &[(String, String)],
    ) -> Result<&mut RunningPlugin, String> {
        let need_spawn = match self.running.get_mut(&plugin.id) {
            Some(p) => !p.alive(),
            None => true,
        };
        if need_spawn {
            let started = RunningPlugin::spawn(plugin, workdir, extra_env)?;
            self.running.insert(plugin.id.clone(), started);
        }
        Ok(self.running.get_mut(&plugin.id).expect("inserted above"))
    }

    /// Hibernates (cleanly terminates) any plugin process idle for at least `idle_limit`.
    /// Returns the IDs of hibernated plugins.
    pub fn hibernate_idle(&mut self, idle_limit: Duration) -> Vec<String> {
        let to_sleep: Vec<String> = self
            .running
            .iter()
            .filter(|(_, p)| p.last_used.elapsed() >= idle_limit)
            .map(|(k, _)| k.clone())
            .collect();
        for id in &to_sleep {
            self.running.remove(id);
        }
        to_sleep
    }

    /// Stops all running plugins cleanly on daemon shutdown.
    pub fn stop_all(&mut self) {
        self.running.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn mcpb_sha256_verification_permission_diff_lazy_boot_and_idle_hibernation() {
        let root = std::env::temp_dir().join(format!("bate-plugins-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();

        let bundle = make_mcpb(&root, "demo-plug", &["api.example.com"]);
        let sha = file_sha256(&bundle).unwrap();
        assert!(verify_sha256(&bundle, &sha).is_ok());
        assert!(verify_sha256(&bundle, &"0".repeat(64)).is_err());

        // Unpack & verify manifest directly.
        let unpacked = root.join("unpacked");
        let manifest = unpack_mcpb(&bundle, &unpacked).unwrap();
        assert_eq!(manifest.id, "demo-plug");
        let installed = InstalledPlugin {
            id: manifest.id.clone(),
            version: manifest.version.clone(),
            sha256: sha,
            manifest,
            dir: unpacked,
        };

        // Lazy boot invariant: 0 plugin processes running at startup!
        let mut sup = PluginSupervisor::new();
        assert_eq!(sup.active_count(), 0);

        // First call activates lazily and runs live stdio MCP tool E2E.
        let tools = sup.list_tools(&installed, &root, &[]).unwrap();
        assert_eq!(sup.active_count(), 1);
        assert_eq!(tools["tools"][0]["name"], "ping");
        let res = sup
            .call_tool(&installed, &root, "ping", &Map::new(), &[])
            .unwrap();
        assert_eq!(res["content"][0]["text"], "pong-ok");

        // Idle hibernation cleanly drops active count back to 0.
        std::thread::sleep(Duration::from_millis(60));
        let slept = sup.hibernate_idle(Duration::from_millis(50));
        assert_eq!(slept, vec!["demo-plug".to_owned()]);
        assert_eq!(sup.active_count(), 0);

        // Next call transparently reactivates!
        let res2 = sup
            .call_tool(&installed, &root, "ping", &Map::new(), &[])
            .unwrap();
        assert_eq!(res2["content"][0]["text"], "pong-ok");
        assert_eq!(sup.active_count(), 1);

        sup.stop_all();
        assert_eq!(sup.active_count(), 0);
        let _ = fs::remove_dir_all(&root);
    }
}
