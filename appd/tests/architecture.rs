//! Mechanical architecture invariants from `docs/agents/contract.md`.
//!
//! Each test guards one standing rule so regressions fail `cargo test` automatically instead of
//! relying on prose review.

use std::collections::BTreeSet;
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

#[test]
fn core_run_never_sleeps() {
    let root = repo_root();
    let src =
        fs::read_to_string(root.join("appd/src/core.rs")).expect("appd/src/core.rs must exist");
    let start = src
        .find("    pub fn run(")
        .expect("Core::run must exist in appd/src/core.rs");
    let after_start = &src[start..];
    let mut depth = 0usize;
    let mut saw_open = false;
    let mut end = after_start.len();
    for (idx, ch) in after_start.char_indices() {
        if ch == '{' {
            depth += 1;
            saw_open = true;
        } else if ch == '}' {
            depth = depth.saturating_sub(1);
            if saw_open && depth == 0 {
                end = idx + 1;
                break;
            }
        }
    }
    assert!(
        saw_open && end < after_start.len(),
        "failed to locate Core::run body in appd/src/core.rs"
    );
    let body = &after_start[..end];
    assert!(
        body.contains("recv_timeout"),
        "expected Core::run body to contain its event-loop recv_timeout"
    );
    for line in body.lines() {
        let code = line.split("//").next().unwrap_or("");
        assert!(
            !code.contains("thread::sleep("),
            "Core::run must never call thread::sleep / std::thread::sleep on the core thread (found `{}`)",
            line.trim()
        );
    }
}

#[test]
fn allowed_over_lan_has_no_duplicates_and_contract_links_exist() {
    let root = repo_root();

    let lan_src =
        fs::read_to_string(root.join("appd/src/lan.rs")).expect("appd/src/lan.rs must exist");
    let start = lan_src
        .find("const ALLOWED_OVER_LAN:")
        .expect("ALLOWED_OVER_LAN must exist in appd/src/lan.rs");
    let after_const = &lan_src[start..];
    let slice_start = after_const
        .find("= &[")
        .expect("ALLOWED_OVER_LAN must initialize a slice");
    let after_open = &after_const[slice_start + 4..];
    let slice_end = after_open
        .find("];")
        .expect("ALLOWED_OVER_LAN slice must end with `];`");
    let body = &after_open[..slice_end];

    let mut seen = BTreeSet::new();
    for raw in body.lines() {
        let code = raw.split("//").next().unwrap_or("");
        for cmd in code.split('"').skip(1).step_by(2) {
            assert!(
                !cmd.is_empty(),
                "ALLOWED_OVER_LAN must not contain empty command names"
            );
            assert!(
                seen.insert(cmd.to_owned()),
                "duplicate command `{cmd}` in ALLOWED_OVER_LAN (appd/src/lan.rs)"
            );
        }
    }
    assert!(
        seen.len() >= 20,
        "expected ALLOWED_OVER_LAN to list allowed LAN commands, found only {}",
        seen.len()
    );

    let contract_path = root.join("docs/agents/contract.md");
    let contract = fs::read_to_string(&contract_path).expect("docs/agents/contract.md must exist");
    assert!(
        contract.len() <= 8192,
        "docs/agents/contract.md is {} bytes (limit 8192): keep it compact",
        contract.len()
    );

    let mut checked = 0usize;
    for chunk in contract.split('`').skip(1).step_by(2) {
        if chunk.contains(char::is_whitespace) || chunk.starts_with('/') {
            continue;
        }
        let is_repo_file = chunk.ends_with(".md")
            || (chunk.contains('/')
                && (chunk.ends_with(".rs") || chunk.ends_with(".mjs") || chunk.ends_with(".css")));
        if is_repo_file {
            let target = root.join(chunk);
            assert!(
                target.exists(),
                "docs/agents/contract.md references `{chunk}`, which does not exist at {}",
                target.display()
            );
            checked += 1;
        }
    }
    assert!(
        checked >= 8,
        "expected docs/agents/contract.md to reference repo files, found only {checked}"
    );
}

#[test]
fn public_ui_names_no_other_products() {
    let root = repo_root();
    let ui_dir = root.join("window/ui/src");
    let excluded = [
        "brandIcons.generated.ts",
        "brandSlugs.ts",
        "solarIcons.generated.ts",
        "solarSlugs.ts",
        "Catalog.tsx",
        "BrandIcon.tsx",
    ];
    let forbidden = [
        "openclaw", "zeroclaw", "nanoclaw", "clawdbot", "moltbot", "autogpt", "babyagi",
    ];
    let mut scanned = 0usize;
    for entry in fs::read_dir(&ui_dir).expect("window/ui/src must exist") {
        let path = entry.expect("dir entry").path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let is_ts = name.ends_with(".ts") || name.ends_with(".tsx");
        if !is_ts
            || name.ends_with(".test.ts")
            || name.ends_with(".test.tsx")
            || excluded.contains(&name)
        {
            continue;
        }
        scanned += 1;
        let text = fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
        for (idx, line) in text.lines().enumerate() {
            let lower = line.to_ascii_lowercase();
            for product in forbidden {
                assert!(
                    !lower.contains(product),
                    "{}:{} mentions forbidden third-party product `{product}` (see docs/agents/contract.md)",
                    path.display(),
                    idx + 1
                );
            }
        }
    }
    assert!(
        scanned >= 20,
        "expected to scan window/ui/src TypeScript files, scanned only {scanned}"
    );
}
