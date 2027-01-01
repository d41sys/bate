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
        .expect("proto sits directly under the workspace root")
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
        members.len() >= 5,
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

/// String literals inside a `const <name>: &[&str] = &[ ... ];` declaration.
fn extract_str_slice_const(source: &str, name: &str) -> Vec<String> {
    let header = format!("const {name}: &[&str]");
    let start = source
        .find(&header)
        .unwrap_or_else(|| panic!("missing `{header}` declaration"));
    let rest = &source[start + header.len()..];
    let open = rest
        .find("&[")
        .unwrap_or_else(|| panic!("missing `&[` in `{header}`"));
    let body = &rest[open + 2..];
    let close = body
        .find("];")
        .unwrap_or_else(|| panic!("missing `];` closing `{header}`"));
    let mut items = Vec::new();
    for raw in body[..close].lines() {
        let code = raw.split("//").next().unwrap_or("");
        for item in code.split('"').skip(1).step_by(2) {
            items.push(item.to_owned());
        }
    }
    items
}

fn duplicate_items(items: &[String]) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut dupes = Vec::new();
    for item in items {
        if !seen.insert(item.as_str()) {
            dupes.push(item.clone());
        }
    }
    dupes
}

/// Extracts `(table_name, full_create_statement)` pairs from `const SCHEMA: &str = "...";`
/// in `appd/src/store.rs`.
fn schema_tables(store_src: &str) -> Vec<(String, String)> {
    let marker = "const SCHEMA: &str = \"";
    let start = store_src
        .find(marker)
        .expect("appd/src/store.rs must define `const SCHEMA: &str`");
    let body = &store_src[start + marker.len()..];
    let end = body
        .find("\";")
        .expect("const SCHEMA string literal must terminate with `\";`");
    let schema = &body[..end];

    let mut tables = Vec::new();
    for raw_stmt in schema.split(';') {
        let stmt = raw_stmt.trim();
        let Some(after_create) = stmt.strip_prefix("CREATE TABLE ") else {
            continue;
        };
        let after_clause = after_create
            .trim_start()
            .strip_prefix("IF NOT EXISTS ")
            .unwrap_or(after_create)
            .trim_start();
        let name = after_clause
            .split(['(', ' ', '\t', '\n', '\r'])
            .next()
            .unwrap_or("")
            .trim();
        if !name.is_empty() {
            tables.push((name.to_owned(), stmt.to_owned()));
        }
    }
    tables
}

#[test]
fn every_per_bot_sqlite_table_is_registered_in_bot_tables() {
    let root = repo_root();
    let src = fs::read_to_string(root.join("appd/src/store.rs"))
        .expect("appd/src/store.rs must be readable");
    let bot_tables = extract_str_slice_const(&src, "BOT_TABLES");
    assert!(
        !bot_tables.is_empty(),
        "BOT_TABLES in appd/src/store.rs must not be empty"
    );
    let dupes = duplicate_items(&bot_tables);
    assert!(
        dupes.is_empty(),
        "BOT_TABLES in appd/src/store.rs has duplicate entries: {dupes:?}"
    );

    let tables = schema_tables(&src);
    assert!(
        tables.len() >= 25,
        "expected full SQLite schema in appd/src/store.rs, found only {} tables",
        tables.len()
    );

    // Tables that reference `bots(id)` in SCHEMA but are intentionally handled outside BOT_TABLES:
    // - `conversations` and `mail`: migrated and deleted explicitly by name in store.rs
    // - `file_copies` and `memory_index`: shared bot/project tables (nullable `bot`, cascade directly)
    // - `projects`: nullable `lead` pointer (`ON DELETE SET NULL`), not a per-bot table
    let explicit_apart: BTreeSet<&str> = [
        "conversations",
        "mail",
        "file_copies",
        "memory_index",
        "projects",
    ]
    .into_iter()
    .collect();
    let bot_table_set: BTreeSet<&str> = bot_tables.iter().map(String::as_str).collect();
    let mut referencing_bots = BTreeSet::new();

    for (name, stmt) in &tables {
        if stmt.contains("REFERENCES bots(id)") {
            referencing_bots.insert(name.as_str());
            assert!(
                bot_table_set.contains(name.as_str()) || explicit_apart.contains(name.as_str()),
                "table `{name}` references bots(id) in appd/src/store.rs but is missing from BOT_TABLES"
            );
        }
    }

    for name in &bot_tables {
        assert!(
            referencing_bots.contains(name.as_str()),
            "BOT_TABLES entry `{name}` has no CREATE TABLE referencing bots(id) in SCHEMA"
        );
    }
}

/// Command names matched by `Core::request` in `appd/src/core.rs`.
fn core_request_commands(core_src: &str) -> Vec<String> {
    let from = core_src
        .find("fn request(&mut self, client")
        .expect("appd/src/core.rs must define `fn request(&mut self, client`");
    let body = &core_src[from..];
    let end = body
        .find("unknown_command")
        .expect("Core::request must end with an `unknown_command` fallback");
    body[..end]
        .lines()
        .filter(|l| l.starts_with("            \"") && l.contains("=>"))
        .flat_map(|l| {
            l.split("=>")
                .next()
                .unwrap_or("")
                .split('"')
                .skip(1)
                .step_by(2)
        })
        .map(str::to_owned)
        .collect()
}

#[test]
fn every_core_request_command_is_classified_for_lan() {
    let root = repo_root();
    let core_src = fs::read_to_string(root.join("appd/src/core.rs"))
        .expect("appd/src/core.rs must be readable");
    let lan_src =
        fs::read_to_string(root.join("appd/src/lan.rs")).expect("appd/src/lan.rs must be readable");

    let commands = core_request_commands(&core_src);
    assert!(
        commands.len() > 100,
        "expected >100 commands in Core::request, found {}",
        commands.len()
    );

    let allowed = extract_str_slice_const(&lan_src, "ALLOWED_OVER_LAN");
    let refused = extract_str_slice_const(&lan_src, "REFUSED_OVER_LAN");
    assert!(
        !allowed.is_empty(),
        "ALLOWED_OVER_LAN in appd/src/lan.rs must not be empty"
    );
    assert!(
        !refused.is_empty(),
        "REFUSED_OVER_LAN in appd/src/lan.rs must not be empty"
    );

    let allowed_dupes = duplicate_items(&allowed);
    assert!(
        allowed_dupes.is_empty(),
        "ALLOWED_OVER_LAN has duplicate entries: {allowed_dupes:?}"
    );
    let refused_dupes = duplicate_items(&refused);
    assert!(
        refused_dupes.is_empty(),
        "REFUSED_OVER_LAN has duplicate entries: {refused_dupes:?}"
    );

    let allowed_set: BTreeSet<&str> = allowed.iter().map(String::as_str).collect();
    let refused_set: BTreeSet<&str> = refused.iter().map(String::as_str).collect();
    let overlap: Vec<&str> = allowed_set.intersection(&refused_set).copied().collect();
    assert!(
        overlap.is_empty(),
        "commands cannot be in both ALLOWED_OVER_LAN and REFUSED_OVER_LAN: {overlap:?}"
    );

    let known_set: BTreeSet<&str> = commands.iter().map(String::as_str).collect();
    let unclassified: Vec<&str> = known_set
        .iter()
        .copied()
        .filter(|c| !allowed_set.contains(c) && !refused_set.contains(c))
        .collect();
    assert!(
        unclassified.is_empty(),
        "Core::request commands missing from ALLOWED_OVER_LAN / REFUSED_OVER_LAN: {unclassified:?}"
    );

    let stale: Vec<&str> = allowed_set
        .union(&refused_set)
        .copied()
        .filter(|c| !known_set.contains(c))
        .collect();
    assert!(
        stale.is_empty(),
        "LAN classification lists unknown commands not in Core::request: {stale:?}"
    );
}

fn pascal_to_snake(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 4);
    for (i, ch) in name.char_indices() {
        if i > 0 && ch.is_uppercase() {
            out.push('_');
        }
        out.push(ch.to_ascii_lowercase());
    }
    out
}

/// Extracts `rename = "..."` from a `#[serde(...)]` attribute block, ignoring `rename_all`.
fn serde_variant_rename(attr: &str) -> Option<String> {
    if !attr.contains("serde(") {
        return None;
    }
    let mut rest = attr;
    while let Some(pos) = rest.find("rename") {
        let before_ok = rest[..pos]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_ascii_alphanumeric() && c != '_');
        let after = &rest[pos + "rename".len()..];
        let trimmed = after.trim_start();
        if before_ok
            && let Some(after_eq) = trimmed.strip_prefix('=')
            && let Some(after_quote) = after_eq.trim_start().strip_prefix('"')
            && let Some(end_quote) = after_quote.find('"')
        {
            return Some(after_quote[..end_quote].to_owned());
        }
        rest = after;
    }
    None
}

/// Derives wire tags for every variant of `pub enum <enum_name>` in `proto/src/lib.rs`,
/// applying explicit `#[serde(rename = "...")]` or `snake_case` conversion.
fn parse_enum_wire_tags(source: &str, enum_name: &str) -> Vec<String> {
    let marker = format!("pub enum {enum_name}");
    let pos = source
        .find(&marker)
        .unwrap_or_else(|| panic!("missing `{marker}` in proto/src/lib.rs"));
    let brace = source[pos..]
        .find('{')
        .map(|off| pos + off)
        .unwrap_or_else(|| panic!("missing opening `{{` for `{marker}`"));

    let mut depth: isize = 1;
    let mut in_attr = false;
    let mut attr_buf = String::new();
    let mut pending_rename: Option<String> = None;
    let mut tags = Vec::new();

    for raw in source[brace + 1..].lines() {
        let code = raw.split("//").next().unwrap_or("").trim();
        if code.is_empty() {
            continue;
        }
        if depth == 1 {
            if in_attr || code.starts_with("#[") {
                attr_buf.push(' ');
                attr_buf.push_str(code);
                in_attr = !code.ends_with(']');
                if !in_attr {
                    if let Some(renamed) = serde_variant_rename(&attr_buf) {
                        pending_rename = Some(renamed);
                    }
                    attr_buf.clear();
                }
                continue;
            }
            if !code.starts_with('}') {
                let ident: String = code
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                    .collect();
                if !ident.is_empty() {
                    let tag = pending_rename
                        .take()
                        .unwrap_or_else(|| pascal_to_snake(&ident));
                    tags.push(tag);
                }
            }
        }
        let opens = code.bytes().filter(|&b| b == b'{').count() as isize;
        let closes = code.bytes().filter(|&b| b == b'}').count() as isize;
        depth += opens - closes;
        if depth <= 0 {
            break;
        }
    }
    tags
}

#[test]
fn proto_op_and_event_wire_tags_are_unique_and_non_empty() {
    let root = repo_root();
    let src = fs::read_to_string(root.join("proto/src/lib.rs"))
        .expect("proto/src/lib.rs must be readable");
    for enum_name in ["Op", "Event"] {
        let tags = parse_enum_wire_tags(&src, enum_name);
        assert!(
            tags.len() >= 10,
            "expected at least 10 variants in proto::{enum_name}, found {}: {tags:?}",
            tags.len()
        );
        assert!(
            tags.iter().all(|t| !t.is_empty()),
            "proto::{enum_name} produced an empty wire tag: {tags:?}"
        );
        let dupes = duplicate_items(&tags);
        assert!(
            dupes.is_empty(),
            "proto::{enum_name} has duplicate wire tags: {dupes:?}"
        );
    }
}

fn collect_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("cannot read directory {}: {e}", dir.display()));
    for entry in entries {
        let entry = entry.unwrap_or_else(|e| panic!("cannot read entry in {}: {e}", dir.display()));
        let path = entry.path();
        if path.is_dir() {
            collect_files(&path, out);
        } else if path.is_file() {
            out.push(path);
        }
    }
}

#[test]
fn public_surfaces_name_no_other_agent_products() {
    let root = repo_root();
    let banned = [
        ["open", "claw"].concat(),
        ["zero", "claw"].concat(),
        ["nano", "claw"].concat(),
        ["pico", "claw"].concat(),
        ["hermes", " agent"].concat(),
    ];

    let mut files = Vec::new();
    for rel_dir in ["native/src", "window/ui/src", "workplaces"] {
        let dir = root.join(rel_dir);
        assert!(
            dir.is_dir(),
            "expected public surface directory `{rel_dir}` to exist"
        );
        collect_files(&dir, &mut files);
    }

    let mut scanned = 0usize;
    let mut hits = Vec::new();
    for path in files {
        if path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.ends_with(".generated.ts"))
        {
            continue;
        }
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        scanned += 1;
        for (idx, line) in text.lines().enumerate() {
            let lower = line.to_ascii_lowercase();
            for token in &banned {
                if lower.contains(token.as_str()) {
                    let rel = path.strip_prefix(&root).unwrap_or(&path);
                    hits.push(format!("{}:{}", rel.display(), idx + 1));
                }
            }
        }
    }

    assert!(
        scanned >= 50,
        "expected to scan >= 50 public surface files, scanned only {scanned}"
    );
    assert!(
        hits.is_empty(),
        "public surfaces must name no other product (see docs/agents/contract.md): {hits:?}"
    );
}

#[test]
fn clippy_banned_apis_stay_configured() {
    let root = repo_root();
    let clippy_toml = fs::read_to_string(root.join("clippy.toml"))
        .expect("clippy.toml must exist at the workspace root");
    let active_lines: String = clippy_toml
        .lines()
        .map(|l| l.split('#').next().unwrap_or(""))
        .collect::<Vec<_>>()
        .join("\n");

    assert!(
        active_lines.contains("disallowed-methods"),
        "clippy.toml must configure `disallowed-methods`"
    );
    for api in ["std::env::set_current_dir", "std::process::exit"] {
        let expected = format!("\"{api}\"");
        assert!(
            active_lines.contains(&expected),
            "clippy.toml must continue forbidding `{api}`"
        );
    }

    let root_toml = fs::read_to_string(root.join("Cargo.toml"))
        .expect("Cargo.toml must exist at the workspace root");
    let has_deny = root_toml
        .lines()
        .map(|l| l.split('#').next().unwrap_or("").trim())
        .any(|l| l == "disallowed_methods = \"deny\"");
    assert!(
        has_deny,
        "workspace Cargo.toml must keep `disallowed_methods = \"deny\"` under [workspace.lints.clippy]"
    );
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
