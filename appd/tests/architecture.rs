//! Mechanical architecture invariants from `docs/agents/contract.md`.
//!
//! Each test guards one standing rule so regressions fail `cargo test` automatically instead of
//! relying on prose review.

use std::fs;
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("appd sits directly under the workspace root")
        .to_path_buf()
}

/// Names of dependencies declared under any `[dependencies]`, `[dev-dependencies]`,
/// `[build-dependencies]`, or target-scoped dependency table in a `Cargo.toml`.
fn cargo_dependency_names(manifest: &str) -> Vec<String> {
    let mut deps = Vec::new();
    let mut in_deps = false;
    for raw in manifest.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let header = &line[1..line.len() - 1];
            in_deps = header == "dependencies"
                || header == "dev-dependencies"
                || header == "build-dependencies"
                || header.ends_with(".dependencies")
                || header.ends_with(".dev-dependencies")
                || header.ends_with(".build-dependencies");
            continue;
        }
        if in_deps && let Some((key, _)) = line.split_once('=') {
            let name = key.trim().trim_matches('"');
            if !name.is_empty() {
                deps.push(name.to_owned());
            }
        }
    }
    deps
}

#[test]
fn core_crates_never_depend_on_an_async_runtime() {
    let root = repo_root();
    let forbidden = ["tokio", "async-std", "smol"];
    for crate_name in ["proto", "appd", "agentcore", "helper"] {
        let path = root.join(crate_name).join("Cargo.toml");
        let manifest = fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
        let deps = cargo_dependency_names(&manifest);
        for banned in forbidden {
            assert!(
                !deps.iter().any(|d| d == banned),
                "{crate_name}/Cargo.toml must not depend on `{banned}` (the service and engine stay synchronous; see docs/agents/contract.md)"
            );
        }
    }
}

#[test]
fn every_workspace_member_inherits_workspace_lints() {
    let root = repo_root();
    let root_toml = fs::read_to_string(root.join("Cargo.toml")).unwrap();
    let mut in_members = false;
    let mut members = Vec::new();
    for line in root_toml.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("members = [") {
            in_members = true;
        }
        if in_members {
            for part in trimmed.split('"').skip(1).step_by(2) {
                members.push(part.to_owned());
            }
            if trimmed.contains(']') {
                break;
            }
        }
    }
    assert!(
        members.len() >= 6,
        "expected all workspace crates in Cargo.toml, found {members:?}"
    );
    for member in members {
        let path = root.join(&member).join("Cargo.toml");
        let manifest = fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
        let has_lints_section = manifest.lines().any(|l| l.trim() == "[lints]");
        let inherits_workspace = manifest.lines().any(|l| l.trim() == "workspace = true");
        assert!(
            has_lints_section && inherits_workspace,
            "{member}/Cargo.toml must include `[lints]\\nworkspace = true` so clippy.toml rules apply across the workspace"
        );
    }
}

#[test]
fn agents_md_stays_compact_and_every_referenced_doc_exists() {
    let root = repo_root();
    let agents_path = root.join("AGENTS.md");
    let text = fs::read_to_string(&agents_path).expect("AGENTS.md must exist at the repo root");

    assert!(
        text.len() <= 4096,
        "AGENTS.md is {} bytes (limit 4096): keep it a compact map and put details in docs/agents/",
        text.len()
    );
    let lines = text.lines().count();
    assert!(
        lines <= 80,
        "AGENTS.md is {lines} lines (limit 80): keep it short and link to docs/agents/"
    );

    let mut checked = 0usize;
    for chunk in text.split('`').skip(1).step_by(2) {
        if chunk.ends_with(".md") || chunk.ends_with('/') {
            let target = root.join(chunk);
            assert!(
                target.exists(),
                "AGENTS.md references `{chunk}`, which does not exist at {}",
                target.display()
            );
            checked += 1;
        }
    }
    assert!(
        checked >= 4,
        "expected AGENTS.md to reference docs/agents/*.md and GLOSSARY.md, found only {checked}"
    );
}
