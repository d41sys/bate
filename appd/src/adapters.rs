//! Adapters of installed agents that Bate fetches itself. An adapter is a Node program (an npm
//! package and every package it runs on). The list (`catalog/agents.json`) pins each tarball by
//! size and SHA-256; this module downloads those, unpacks them under `agents/<name>/node_modules`
//! and writes a one-line script `agents/.bin/<name>` that starts the adapter with the `node` the
//! person already has. No package manager and no install script is ever run.
//!
//! `agents/.bin` is the last folder of the agent `PATH` (`login_path`), so a program of the same name
//! that the person put on their own `PATH` is found first, is used, and is never touched.

use crate::catalog::{self, AdapterEntry, Package};
use crate::workplaces::Refusal;
use crate::{login_path, paths, project_server, skills, sys, workplaces};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Read};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

/// Marks a finished install: what is in the folder, written last.
const MARK: &str = "adapter.json";
/// Install scripts: what a package manager would run and this never does.
const SCRIPTS: [&str; 3] = ["preinstall", "install", "postinstall"];
/// How long `node --version` may take before its process group is killed.
const NODE_WAIT: Duration = Duration::from_secs(5);
/// The most output read from `node --version`.
const MAX_NODE_OUTPUT: u64 = 4096;

fn failed(e: impl std::fmt::Display) -> Refusal {
    ("adapter_failed", e.to_string())
}

/// Where the adapter `name` is kept.
pub fn folder(name: &str) -> PathBuf {
    paths::home().join("agents").join(name)
}

/// The folder of the scripts that start the adapters.
pub fn bin_dir() -> PathBuf {
    paths::home().join("agents/.bin")
}

/// The version of Bate's own copy of `name`, if one is installed.
pub fn installed(name: &str) -> Option<String> {
    #[derive(Deserialize)]
    struct Mark {
        version: String,
    }
    let text = fs::read_to_string(folder(name).join(MARK)).ok()?;
    serde_json::from_str::<Mark>(&text).ok().map(|m| m.version)
}

/// This Mac's processor as the list names it.
fn cpu() -> &'static str {
    match std::env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "x64",
        other => other,
    }
}

/// The packages of `entry` that this Mac gets.
fn wanted(entry: &AdapterEntry) -> Vec<&Package> {
    let cpu = cpu();
    (entry.packages.iter())
        .filter(|p| p.cpu.as_deref().is_none_or(|c| c == cpu))
        .collect()
}

/// The name the other packages ask for the one in `path` by.
fn folder_name(path: &str) -> &str {
    path.rsplit_once("node_modules/").map_or(path, |(_, n)| n)
}

/// The `node` the adapter runs on: where it is on the agent `PATH`, and its version, or what is
/// missing. Waits for the login shell the first time, and runs `node`: not for the core thread.
fn runtime(least: u32) -> Result<(PathBuf, String), String> {
    let path = login_path::get();
    let node = project_server::on_path_in(path, "node").ok_or(
        "Node.js is not installed: there is no `node` on the PATH Bate starts agents with",
    )?;
    let said = node_version(&node, path, least, NODE_WAIT)?;
    Ok((node, said))
}

fn node_version(node: &Path, path: &OsStr, least: u32, wait: Duration) -> Result<String, String> {
    let mut command = Command::new(node);
    command
        .arg("--version")
        .env("PATH", path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0);
    let mut child = {
        let _spawning = sys::SPAWN.lock().unwrap_or_else(|e| e.into_inner());
        command
            .spawn()
            .map_err(|e| format!("cannot run {}: {e}", node.display()))?
    };
    let stdout = child.stdout.take().expect("stdout is piped");
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut out = Vec::new();
        let _ = stdout.take(MAX_NODE_OUTPUT).read_to_end(&mut out);
        let _ = tx.send(out);
    });
    let deadline = Instant::now() + wait;
    let out = rx.recv_timeout(wait);
    let status = if out.is_ok() {
        loop {
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) => {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        break None;
                    }
                    thread::sleep(remaining.min(Duration::from_millis(10)));
                }
                Err(_) => break None,
            }
        }
    } else {
        None
    };
    let (out, status) = match (out, status) {
        (Ok(out), Some(status)) => (out, status),
        _ => {
            if let Ok(pgid) = libc::pid_t::try_from(child.id())
                && pgid > 0
            {
                // SAFETY: `child` has not been reaped yet, so `pgid` is still its own PGID from
                // `process_group(0)`.
                unsafe { libc::killpg(pgid, libc::SIGKILL) };
            }
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("{} did not answer in time", node.display()));
        }
    };
    if !status.success() {
        return Err(format!(
            "{} failed while checking its version ({status})",
            node.display()
        ));
    }
    let said = String::from_utf8_lossy(&out).trim().to_owned();
    let major = said
        .strip_prefix('v')
        .and_then(|v| v.split('.').next()?.parse::<u32>().ok());
    match major {
        None => Err(format!(
            "{} did not say which version of Node it is",
            node.display()
        )),
        Some(m) if m < least => Err(format!(
            "Node.js {least} or newer is needed, and {} is {said}",
            node.display()
        )),
        Some(_) => Ok(said),
    }
}

/// What installing `entry` would do, to show before anything is fetched: the listed packages for
/// this Mac, their size and hosts, the `node` it would run on (or what is missing: then the
/// install is refused). Nothing is contacted or kept.
pub fn preview(entry: &AdapterEntry) -> Value {
    let packages = wanted(entry);
    let mut hosts: Vec<String> = (packages.iter())
        .filter_map(|p| workplaces::host_of(&p.url).ok())
        .collect();
    hosts.sort();
    hosts.dedup();
    let (runtime, missing) = match runtime(entry.node) {
        Ok((path, version)) => (json!({"path": path, "version": version}), Value::Null),
        Err(why) => (Value::Null, json!(why)),
    };
    let have = installed(&entry.name);
    json!({
        "name": entry.name,
        "description": entry.description,
        "version": entry.version,
        "home": entry.home,
        "installedVersion": have,
        "update": have.as_ref().is_some_and(|v| *v != entry.version),
        "packages": packages.len(),
        "bytes": packages.iter().map(|p| p.size).sum::<u64>(),
        "hosts": hosts,
        "node": entry.node,
        "runtime": runtime,
        "missing": missing,
    })
}

/// A package's own description of itself, as far as the install looks at it.
#[derive(Deserialize)]
struct Described {
    name: String,
    version: String,
    #[serde(default)]
    scripts: std::collections::HashMap<String, Value>,
    #[serde(default)]
    dependencies: std::collections::HashMap<String, Value>,
    #[serde(default, rename = "peerDependencies")]
    peers: std::collections::HashMap<String, Value>,
    #[serde(default, rename = "peerDependenciesMeta")]
    peers_meta: std::collections::HashMap<String, Value>,
}

/// Checks the unpacked package in `at` against the list's pin: it is the one named, it has no
/// install script, and everything it needs at run time is another pinned package (`names`).
/// Optional dependencies are left out, as an install without them works.
fn check_package(pin: &Package, at: &Path, names: &HashSet<&str>) -> Result<(), Refusal> {
    let text = fs::read_to_string(at.join("package.json"))
        .map_err(|e| failed(format!("{} has no readable package.json: {e}", pin.name)))?;
    let pj: Described = serde_json::from_str(&text)
        .map_err(|e| failed(format!("the package.json of {} is not one: {e}", pin.name)))?;
    if pj.name != pin.name || pj.version != pin.version {
        return Err(failed(format!(
            "the archive holds {} {}, not the {} {} the list says",
            pj.name, pj.version, pin.name, pin.version
        )));
    }
    if let Some(script) = SCRIPTS.iter().find(|s| pj.scripts.contains_key(**s)) {
        return Err(failed(format!(
            "{} {} runs a `{script}` script when installed; Bate runs none, so it is not installed",
            pin.name, pin.version
        )));
    }
    if at.join("binding.gyp").exists() {
        return Err(failed(format!(
            "{} {} must be built when installed; Bate builds nothing, so it is not installed",
            pin.name, pin.version
        )));
    }
    let required_peers = (pj.peers.keys()).filter(|p| {
        let optional = pj.peers_meta.get(*p).and_then(|m| m.get("optional"));
        optional != Some(&Value::Bool(true))
    });
    for dependency in pj.dependencies.keys().chain(required_peers) {
        if !names.contains(dependency.as_str()) {
            return Err(failed(format!(
                "{} {} needs {dependency}, which the list does not pin",
                pin.name, pin.version
            )));
        }
    }
    Ok(())
}

/// A finished copy in the staging folder, not yet in place.
pub struct Built {
    pub name: String,
    pub version: String,
    tree: PathBuf,
    bin: String,
}

impl Built {
    /// Throws the copy away: it was not put in place.
    pub fn discard(self) {
        skills::discard(Some(self.tree));
    }
}

/// Orders packages shallowest-first so a parent folder (e.g. `node_modules/a`) is always
/// unpacked before a nested one (`node_modules/a/node_modules/b`).
fn sort_by_depth(packages: &mut [&Package]) {
    packages.sort_by_key(|p| Path::new(&p.path).components().count());
}

/// Downloads every package of `entry` for this Mac, checks each against its pin and builds the
/// adapter in a folder of the staging area. Refused, with nothing left, when `node` is missing or
/// too old, a download is not what the list pins, a package has an install script or needs a
/// package the list does not pin. Slow: on a thread of its own.
pub fn build(entry: &AdapterEntry) -> Result<Built, Refusal> {
    runtime(entry.node).map_err(|why| ("no_runtime", why))?;
    let mut packages = wanted(entry);
    sort_by_depth(&mut packages);
    let names: HashSet<&str> = packages.iter().map(|p| folder_name(&p.path)).collect();
    let tree = skills::staging().map_err(failed)?;
    let made = (|| {
        sys::create_private_dir(&tree).map_err(failed)?;
        for pin in &packages {
            catalog::pinned((&pin.url, pin.size, &pin.sha256), |unpacked| {
                // Tarballs of npm hold one folder, `package`.
                let from = unpacked.join("package");
                check_package(pin, &from, &names)?;
                let to = tree.join(&pin.path);
                fs::create_dir_all(to.parent().ok_or_else(|| failed("no parent"))?)
                    .map_err(failed)?;
                fs::rename(&from, &to).map_err(failed)
            })?;
        }
        if !fs::symlink_metadata(tree.join(&entry.bin)).is_ok_and(|m| m.is_file()) {
            return Err(failed(format!("the package has no {}", entry.bin)));
        }
        let mark = json!({"version": entry.version, "bin": entry.bin});
        fs::write(tree.join(MARK), mark.to_string()).map_err(failed)
    })();
    match made {
        Ok(()) => Ok(Built {
            name: entry.name.clone(),
            version: entry.version.clone(),
            tree,
            bin: entry.bin.clone(),
        }),
        Err(e) => {
            skills::discard(Some(tree));
            Err(e)
        }
    }
}

/// `text` as one word of a shell script.
fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

fn write_wrapper(bin_dir: &Path, name: &str, target: &Path) -> io::Result<()> {
    let script = format!(
        "#!/bin/sh\nexec node -- {} \"$@\"\n",
        quoted(&target.to_string_lossy())
    );
    proto::dir::Dir::open(bin_dir)?.put(name, script.as_bytes(), Some(0o700))
}

/// Puts the finished copy in place of the one installed (if any), and writes the script that
/// starts it. Quick: no download, only moves.
pub fn put(built: Built) -> io::Result<()> {
    let (dest, bin_dir) = (folder(&built.name), bin_dir());
    sys::create_private_dir(&bin_dir)?;
    let old = match fs::symlink_metadata(&dest) {
        Ok(_) => {
            let out = skills::staging()?;
            fs::rename(&dest, &out)?;
            Some(out)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    if let Err(e) = fs::rename(&built.tree, &dest) {
        if let Some(old) = &old {
            let _ = fs::rename(old, &dest);
        }
        skills::discard(Some(built.tree));
        return Err(e);
    }
    skills::discard(old);
    write_wrapper(&bin_dir, &built.name, &dest.join(&built.bin))
}

/// Deletes Bate's copy of `name`; false when there was none. The person's own copy on their
/// `PATH` is not touched.
pub fn remove(name: &str) -> io::Result<bool> {
    match fs::remove_file(bin_dir().join(name)) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let out = skills::staging()?;
    match fs::rename(folder(name), &out) {
        Ok(()) => {
            skills::discard(Some(out));
            Ok(true)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_one_word_of_a_script() {
        assert_eq!(quoted("/a b/c"), "'/a b/c'");
        assert_eq!(quoted("/it's"), r"'/it'\''s'");
    }

    #[test]
    fn a_package_is_asked_for_by_its_folders_name() {
        assert_eq!(folder_name("node_modules/@a/b"), "@a/b");
        assert_eq!(folder_name("node_modules/x/node_modules/y"), "y");
    }

    #[test]
    fn nested_packages_are_sorted_parent_first() {
        let pkg = |path: &str| Package {
            path: path.to_owned(),
            name: folder_name(path).to_owned(),
            version: "1.0.0".to_owned(),
            url: "https://example.com/p.tgz".to_owned(),
            size: 1,
            sha256: "0".repeat(64),
            cpu: None,
        };
        let list = [
            pkg("node_modules/a/node_modules/b/node_modules/c"),
            pkg("node_modules/a/node_modules/b"),
            pkg("node_modules/@scope/x/node_modules/y"),
            pkg("node_modules/a"),
            pkg("node_modules/@scope/x"),
        ];
        let mut refs: Vec<&Package> = list.iter().collect();
        sort_by_depth(&mut refs);
        let paths: Vec<&str> = refs.iter().map(|p| p.path.as_str()).collect();
        let pos = |p: &str| paths.iter().position(|&x| x == p).unwrap();
        assert!(pos("node_modules/a") < pos("node_modules/a/node_modules/b"));
        assert!(
            pos("node_modules/a/node_modules/b")
                < pos("node_modules/a/node_modules/b/node_modules/c")
        );
        assert!(pos("node_modules/@scope/x") < pos("node_modules/@scope/x/node_modules/y"));
    }

    #[test]
    fn node_version_rejects_nonzero_exit_and_times_out_hanging_node() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!("bate-adapter-node-{}", sys::random_hex(8)));
        fs::create_dir_all(&dir).unwrap();
        let make = |name: &str, body: &str| {
            let p = dir.join(name);
            fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
            fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
            p
        };

        let failing = make("node-fail", "echo v22.1.0\nexit 1");
        let err = node_version(
            &failing,
            OsStr::new("/usr/bin:/bin"),
            22,
            Duration::from_secs(5),
        )
        .unwrap_err();
        assert!(err.contains("failed"), "{err}");

        let hanging = make("node-hang", "/bin/sleep 60");
        let started = Instant::now();
        let err = node_version(
            &hanging,
            OsStr::new("/usr/bin:/bin"),
            22,
            Duration::from_millis(200),
        )
        .unwrap_err();
        assert!(err.contains("in time"), "{err}");
        assert!(started.elapsed() < Duration::from_secs(2));

        let good = make("node-good", "echo v22.4.0");
        assert_eq!(
            node_version(
                &good,
                OsStr::new("/usr/bin:/bin"),
                22,
                Duration::from_secs(5)
            ),
            Ok("v22.4.0".to_owned())
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_wrapper_writes_0700_script_with_double_dash_atomically() {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let dir = std::env::temp_dir().join(format!("bate-adapter-wrapper-{}", sys::random_hex(8)));
        let bin_dir = dir.join(".bin");
        fs::create_dir_all(&bin_dir).unwrap();
        let decoy = dir.join("decoy");
        fs::write(&decoy, "keep").unwrap();
        let wrapper = bin_dir.join("codex-acp");
        symlink(&decoy, &wrapper).unwrap();

        let target = Path::new("/tmp/agents/codex-acp/node_modules/pkg/index.js");
        write_wrapper(&bin_dir, "codex-acp", target).unwrap();

        let meta = fs::symlink_metadata(&wrapper).unwrap();
        assert!(meta.file_type().is_file());
        assert_eq!(meta.permissions().mode() & 0o777, 0o700);
        assert_eq!(
            fs::read_to_string(&wrapper).unwrap(),
            "#!/bin/sh\nexec node -- '/tmp/agents/codex-acp/node_modules/pkg/index.js' \"$@\"\n"
        );
        assert_eq!(fs::read_to_string(&decoy).unwrap(), "keep");

        let _ = fs::remove_dir_all(&dir);
    }
}
