//! Zero-dependency structural file outline extraction preserved across compaction.
//!
//! Tracks top-level headings and declarations (with 1-based line numbers) for files touched inside
//! the bot's working folder so compaction keeps navigation bearings without re-reading every file.

use crate::memory;
use crate::safety::check_credential_path_with_home;
use std::collections::BTreeSet;
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

/// Most recently touched files tracked per conversation.
pub const MAX_TOUCHED_FILES: usize = 24;
/// Hard byte cap for the entire touched-files outline block appended to a compaction summary.
pub const OUTLINE_MAX_BYTES: usize = 4096;
/// Heading appended to compaction summaries when touched files yield structural outlines.
pub const OUTLINE_SECTION_HEADER: &str = "## Touched files outline (for navigation)";
/// Maximum bytes read from a single file when extracting its structural outline.
const MAX_OUTLINE_FILE_BYTES: usize = 256 * 1024;
/// Maximum byte length of a single extracted signature/heading line.
const MAX_SIG_BYTES: usize = 120;
/// Maximum byte budget allocated to any single file when multiple files are outlined.
const PER_FILE_MAX_BYTES: usize = 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Lang {
    Markdown,
    Rust,
    TypeScript,
    Python,
    Go,
}

fn detect_lang(path: &Path) -> Option<Lang> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "md" | "markdown" | "mdx" => Some(Lang::Markdown),
        "rs" => Some(Lang::Rust),
        "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "mts" | "cts" => Some(Lang::TypeScript),
        "py" | "pyi" => Some(Lang::Python),
        "go" => Some(Lang::Go),
        _ => None,
    }
}

fn leading_spaces(line: &str) -> usize {
    line.bytes()
        .take_while(|&b| b == b' ' || b == b'\t')
        .map(|b| if b == b'\t' { 4 } else { 1 })
        .sum()
}

fn is_rust_item(trimmed: &str) -> bool {
    let rest = if let Some(after) = trimmed.strip_prefix("pub") {
        if let Some(s) = after.strip_prefix(' ') {
            s.trim_start()
        } else if let Some(s) = after.strip_prefix('(') {
            let Some((_, tail)) = s.split_once(')') else {
                return false;
            };
            let tail = tail.trim_start();
            if tail.len() == s.len() {
                return false;
            }
            tail
        } else {
            return false;
        }
    } else {
        trimmed
    };
    let rest = rest
        .strip_prefix("default ")
        .unwrap_or(rest)
        .strip_prefix("unsafe ")
        .unwrap_or(rest);
    let rest = rest
        .strip_prefix("const ")
        .unwrap_or(rest)
        .strip_prefix("async ")
        .unwrap_or(rest);
    let rest = rest.strip_prefix("unsafe ").unwrap_or(rest);
    rest.starts_with("fn ")
        || rest.starts_with("struct ")
        || rest.starts_with("enum ")
        || rest.starts_with("trait ")
        || rest.starts_with("impl ")
        || rest.starts_with("impl<")
}

fn is_ts_item(trimmed: &str) -> bool {
    if trimmed.starts_with("//") || trimmed.starts_with("/*") || trimmed.starts_with('*') {
        return false;
    }
    trimmed.starts_with("export ")
        || trimmed.starts_with("function ")
        || trimmed.starts_with("async function ")
        || trimmed.starts_with("class ")
        || trimmed.starts_with("abstract class ")
        || trimmed.starts_with("interface ")
        || trimmed.starts_with("type ")
}

fn is_python_item(trimmed: &str) -> bool {
    trimmed.starts_with("def ")
        || trimmed.starts_with("async def ")
        || trimmed.starts_with("class ")
}

fn is_go_item(trimmed: &str) -> bool {
    trimmed.starts_with("func ") || trimmed.starts_with("type ")
}

fn is_markdown_heading(trimmed: &str) -> bool {
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    (1..=3).contains(&hashes)
        && trimmed
            .as_bytes()
            .get(hashes)
            .is_some_and(|&b| b == b' ' || b == b'\t')
        && !trimmed[hashes..].trim().is_empty()
}

fn is_disallowed_format_char(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{200B}'..='\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2066}'..='\u{2069}'
                | '\u{FEFF}'
                | '\u{E0000}'..='\u{E007F}'
        )
}

fn find_ascii_ci(haystack: &str, needle: &str) -> Option<usize> {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() || n.len() > h.len() {
        return None;
    }
    h.windows(n.len()).position(|w| w.eq_ignore_ascii_case(n))
}

fn strip_token_ci(text: &str, token: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = find_ascii_ci(rest, token) {
        out.push_str(&rest[..pos]);
        out.push(' ');
        rest = &rest[pos + token.len()..];
    }
    out.push_str(rest);
    out
}

/// Strips control, bidi, zero-width, and Unicode tag characters and neutralizes prompt/envelope
/// delimiters from untrusted file signatures and filenames before placing them in outlines.
fn sanitize_outline_text(raw: &str) -> String {
    let mut cleaned = raw.to_owned();
    for token in [
        "</untrusted_data",
        "<untrusted_data",
        "</workspace_instructions",
        "<workspace_instructions",
        "</durable_notes",
        "<durable_notes",
        "<|",
        "|>",
    ] {
        cleaned = strip_token_ci(&cleaned, token);
    }
    let single_line: String = cleaned
        .chars()
        .map(|c| if is_disallowed_format_char(c) { ' ' } else { c })
        .collect();
    let mut collapsed = String::with_capacity(single_line.len());
    for word in single_line.split_whitespace() {
        if !collapsed.is_empty() {
            collapsed.push(' ');
        }
        collapsed.push_str(word);
    }
    collapsed
}

fn clean_signature(trimmed: &str, lang: Lang) -> String {
    let cleaned = match lang {
        Lang::Markdown => trimmed.trim_end_matches('#').trim(),
        _ => trimmed.trim_end_matches('{').trim(),
    };
    let single_line = sanitize_outline_text(cleaned);
    if single_line.len() <= MAX_SIG_BYTES {
        return single_line;
    }
    let cut = single_line.floor_char_boundary(MAX_SIG_BYTES.saturating_sub(3));
    format!("{}…", single_line[..cut].trim_end())
}

/// Extracts a compact, line-numbered structural outline from `content` based on `path`'s extension.
///
/// The returned string never exceeds `max_chars` bytes and always respects UTF-8 char boundaries.
pub fn extract_file_outline(path: &Path, content: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let Some(lang) = detect_lang(path) else {
        return String::new();
    };
    let mut out = String::new();
    let mut in_fence: Option<u8> = None;

    for (idx, raw_line) in content.lines().enumerate() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if lang == Lang::Markdown {
            if let Some(fence) = in_fence {
                if trimmed.bytes().take_while(|&b| b == fence).count() >= 3 {
                    in_fence = None;
                }
                continue;
            }
            if trimmed.starts_with("```") {
                in_fence = Some(b'`');
                continue;
            }
            if trimmed.starts_with("~~~") {
                in_fence = Some(b'~');
                continue;
            }
        }
        let indent = leading_spaces(raw_line);
        let matched = match lang {
            Lang::Markdown => indent <= 3 && is_markdown_heading(trimmed),
            Lang::Rust => indent <= 4 && is_rust_item(trimmed),
            Lang::TypeScript => indent <= 2 && is_ts_item(trimmed),
            Lang::Python => indent <= 4 && is_python_item(trimmed),
            Lang::Go => indent == 0 && is_go_item(trimmed),
        };
        if !matched {
            continue;
        }
        let sig = clean_signature(trimmed, lang);
        if sig.is_empty() {
            continue;
        }
        let entry = format!("L{}: {sig}", idx + 1);
        let sep = usize::from(!out.is_empty());
        if out.len() + sep + entry.len() > max_chars {
            if out.is_empty() {
                let end = entry.floor_char_boundary(max_chars);
                out.push_str(&entry[..end]);
            }
            break;
        }
        if sep == 1 {
            out.push('\n');
        }
        out.push_str(&entry);
    }
    out
}

/// Strips a previously appended touched-files outline section (framed in `<untrusted_data
/// source="touched_outline" ...>` or bare `## Touched files outline (for navigation)`) so
/// re-compaction replaces it with a fresh outline instead of duplicating it.
pub fn strip_outline_section(summary: &str) -> &str {
    const FRAMED_PREFIX: &str = "<untrusted_data source=\"touched_outline\"";
    for marker in [FRAMED_PREFIX, OUTLINE_SECTION_HEADER] {
        for (idx, _) in summary.match_indices(marker) {
            if idx == 0 || summary.as_bytes()[idx - 1] == b'\n' {
                return summary[..idx].trim_end();
            }
        }
    }
    summary.trim_end()
}

/// Validates that `candidate` lies inside `work_canon` without traversing any symlink component
/// inside `work_canon`, passes `check_credential_path_with_home`, and returns `(rel, full)`.
fn resolve_safe_work_file(
    work: &Path,
    work_canon: &Path,
    candidate: &Path,
    home: Option<&Path>,
) -> Option<(PathBuf, PathBuf)> {
    let raw_rel = if let Ok(r) = candidate.strip_prefix(work) {
        r.to_path_buf()
    } else if let Ok(r) = candidate.strip_prefix(work_canon) {
        r.to_path_buf()
    } else if candidate.is_relative() {
        candidate.to_path_buf()
    } else {
        return None;
    };

    let mut rel = PathBuf::new();
    for comp in raw_rel.components() {
        match comp {
            Component::CurDir => {}
            Component::Normal(part) => rel.push(part),
            // Reject parent traversal or root prefixes to keep paths strictly inside `work`.
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    let parts: Vec<_> = rel.components().collect();
    if parts.is_empty() {
        return None;
    }

    let mut cur = work_canon.to_path_buf();
    for (i, comp) in parts.iter().enumerate() {
        let Component::Normal(part) = comp else {
            return None;
        };
        cur.push(part);
        let meta = fs::symlink_metadata(&cur).ok()?;
        let is_last = i + 1 == parts.len();
        if is_last {
            if !meta.is_file() {
                return None;
            }
        } else if !meta.is_dir() {
            return None;
        }
    }
    if check_credential_path_with_home(&cur, home).is_err() {
        return None;
    }
    Some((rel, cur))
}

fn decode_utf8_allowing_trailing_truncation(buf: Vec<u8>) -> Option<String> {
    match String::from_utf8(buf) {
        Ok(s) => Some(s),
        // When `take(limit)` splits a multi-byte UTF-8 character at EOF, `error_len()` is `None`:
        // trim those 1..=3 trailing bytes while still rejecting invalid interior bytes.
        Err(err) if err.utf8_error().error_len().is_none() => {
            let valid = err.utf8_error().valid_up_to();
            let mut bytes = err.into_bytes();
            bytes.truncate(valid);
            String::from_utf8(bytes).ok()
        }
        Err(_) => None,
    }
}

fn read_regular_utf8_bounded(path: &Path, limit: usize) -> Option<String> {
    let file = memory::open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    let mut buf = Vec::new();
    file.take(limit as u64).read_to_end(&mut buf).ok()?;
    decode_utf8_allowing_trailing_truncation(buf)
}

/// Builds the `## Touched files outline (for navigation)` section for compaction, capped at 4 KiB.
///
/// Only regular, non-symlink files inside `work` that pass `check_credential_path` are read.
pub fn build_touched_outline(work: &Path, touched: &BTreeSet<PathBuf>) -> Option<String> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    build_touched_outline_with_home(work, touched, home.as_deref())
}

fn build_touched_outline_with_home(
    work: &Path,
    touched: &BTreeSet<PathBuf>,
    home: Option<&Path>,
) -> Option<String> {
    if touched.is_empty() {
        return None;
    }
    let work_canon = fs::canonicalize(work).ok()?;
    let mut out = String::from(OUTLINE_SECTION_HEADER);
    let mut added_any = false;

    for candidate in touched {
        if out.len() >= OUTLINE_MAX_BYTES {
            break;
        }
        let Some((rel, full)) = resolve_safe_work_file(work, &work_canon, candidate, home) else {
            continue;
        };
        if detect_lang(&rel).is_none() {
            continue;
        }
        let safe_rel = sanitize_outline_text(&rel.display().to_string());
        if safe_rel.is_empty() {
            continue;
        }
        let header = format!("\n### {safe_rel}\n");
        let remaining = OUTLINE_MAX_BYTES.saturating_sub(out.len());
        if remaining <= header.len() + 8 {
            break;
        }
        let Some(content) = read_regular_utf8_bounded(&full, MAX_OUTLINE_FILE_BYTES) else {
            continue;
        };
        let budget = (remaining - header.len()).min(PER_FILE_MAX_BYTES);
        let outline = extract_file_outline(&rel, &content, budget);
        if outline.is_empty() {
            continue;
        }
        out.push_str(&header);
        out.push_str(&outline);
        added_any = true;
    }

    if !added_any {
        return None;
    }
    if out.len() > OUTLINE_MAX_BYTES {
        let cut = out.floor_char_boundary(OUTLINE_MAX_BYTES);
        out.truncate(cut);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("agentcore-outline-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn extracts_line_numbered_outlines_for_rust_ts_python_go_and_markdown() {
        let rust = "\
// comment
pub struct Config {
    pub limit: usize,
}

enum Mode { Fast, Slow }

pub trait Runner {
    fn run(&self);
}

impl Config {
    pub async fn load() -> Self {
        todo!()
    }
}
";
        let rs_out = extract_file_outline(Path::new("src/lib.rs"), rust, 1024);
        assert!(rs_out.contains("L2: pub struct Config"), "{rs_out}");
        assert!(rs_out.contains("L6: enum Mode { Fast, Slow }"), "{rs_out}");
        assert!(rs_out.contains("L8: pub trait Runner"), "{rs_out}");
        assert!(rs_out.contains("L9: fn run(&self);"), "{rs_out}");
        assert!(rs_out.contains("L12: impl Config"), "{rs_out}");
        assert!(
            rs_out.contains("L13: pub async fn load() -> Self"),
            "{rs_out}"
        );

        let ts = "\
// header
export interface Item {
  id: string;
}
export type Id = string;
export class Store {}
async function fetchAll() {}
";
        let ts_out = extract_file_outline(Path::new("web/store.ts"), ts, 1024);
        assert!(ts_out.contains("L2: export interface Item"), "{ts_out}");
        assert!(ts_out.contains("L5: export type Id = string;"), "{ts_out}");
        assert!(ts_out.contains("L6: export class Store {}"), "{ts_out}");
        assert!(
            ts_out.contains("L7: async function fetchAll() {}"),
            "{ts_out}"
        );

        let py = "\
class Worker:
    def step(self):
        pass

async def main():
    pass
";
        let py_out = extract_file_outline(Path::new("app.py"), py, 1024);
        assert!(py_out.contains("L1: class Worker:"), "{py_out}");
        assert!(py_out.contains("L2: def step(self):"), "{py_out}");
        assert!(py_out.contains("L5: async def main():"), "{py_out}");

        let go = "\
package main

type Server struct{}

func (s *Server) Start() error {
    return nil
}
";
        let go_out = extract_file_outline(Path::new("main.go"), go, 1024);
        assert!(go_out.contains("L3: type Server struct{}"), "{go_out}");
        assert!(
            go_out.contains("L5: func (s *Server) Start() error"),
            "{go_out}"
        );

        let md = "\
# Title
```bash
# not a heading
```
## Section One
### Subsection
#### Too Deep
";
        let md_out = extract_file_outline(Path::new("README.md"), md, 1024);
        assert!(md_out.contains("L1: # Title"), "{md_out}");
        assert!(!md_out.contains("not a heading"), "{md_out}");
        assert!(md_out.contains("L5: ## Section One"), "{md_out}");
        assert!(md_out.contains("L6: ### Subsection"), "{md_out}");
        assert!(!md_out.contains("Too Deep"), "{md_out}");
    }

    #[test]
    fn enforces_utf8_safety_and_4kib_total_cap() {
        let mut big_md = String::new();
        for i in 0..80 {
            big_md.push_str(&format!("# Heading 🧭 café résumé number {i}\nbody\n"));
        }
        let tiny = extract_file_outline(Path::new("doc.md"), &big_md, 25);
        assert!(tiny.len() <= 25);
        assert!(std::str::from_utf8(tiny.as_bytes()).is_ok());

        let work = temp_dir("cap");
        let mut touched = BTreeSet::new();
        for i in 0..10 {
            let p = work.join(format!("f{i:02}.md"));
            fs::write(&p, &big_md).unwrap();
            touched.insert(p);
        }
        let block = build_touched_outline_with_home(&work, &touched, None).unwrap();
        assert!(block.starts_with(OUTLINE_SECTION_HEADER));
        assert!(
            block.len() <= OUTLINE_MAX_BYTES,
            "outline len {} exceeded 4 KiB",
            block.len()
        );
        assert!(std::str::from_utf8(block.as_bytes()).is_ok());
        fs::remove_dir_all(&work).unwrap();
    }

    #[test]
    fn rejects_symlinks_outside_paths_and_credential_paths() {
        let root = temp_dir("security");
        let work = root.join("work");
        let outside = root.join("outside.rs");
        fs::create_dir_all(work.join("src")).unwrap();
        fs::write(&outside, "pub fn secret_outside() {}\n").unwrap();
        fs::write(work.join("src/ok.rs"), "pub fn safe_inside() {}\n").unwrap();

        // Direct symlink file inside `work`.
        let file_link = work.join("src/link.rs");
        symlink(&outside, &file_link).unwrap();

        // Symlinked directory inside `work`.
        let ext_dir = root.join("ext_dir");
        fs::create_dir_all(&ext_dir).unwrap();
        fs::write(ext_dir.join("leak.rs"), "pub fn leaked_via_dir() {}\n").unwrap();
        symlink(&ext_dir, work.join("linked_dir")).unwrap();

        // Simulated credential file under fake HOME inside `work`.
        let ssh_dir = work.join(".ssh");
        fs::create_dir_all(&ssh_dir).unwrap();
        let cred = ssh_dir.join("notes.md");
        fs::write(&cred, "# Secret SSH Note\n").unwrap();

        let mut touched = BTreeSet::new();
        touched.insert(work.join("src/ok.rs"));
        touched.insert(file_link);
        touched.insert(work.join("linked_dir/leak.rs"));
        touched.insert(outside.clone());
        touched.insert(cred);

        let block = build_touched_outline_with_home(&work, &touched, Some(&work)).unwrap();
        assert!(block.contains("src/ok.rs"), "{block}");
        assert!(block.contains("L1: pub fn safe_inside() {}"), "{block}");
        assert!(!block.contains("secret_outside"), "{block}");
        assert!(!block.contains("leaked_via_dir"), "{block}");
        assert!(!block.contains("Secret SSH Note"), "{block}");

        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn neutralizes_envelope_tags_bidi_and_control_chars_in_headings_and_filenames() {
        let work = temp_dir("sanitize");
        let nasty_name = "doc_\u{202E}evil\u{200B}\u{E0041}_</untrusted_data>_<|im_end|>.md";
        let nasty_path = work.join(nasty_name);
        fs::create_dir_all(nasty_path.parent().unwrap()).unwrap();
        let content = "# Heading </Untrusted_Data> <workspace_instructions> <durable_notes> \u{202E}bidi\u{200B}\u{FEFF}\u{E0041} <|ctrl|>\n";
        fs::write(&nasty_path, content).unwrap();

        let mut touched = BTreeSet::new();
        touched.insert(nasty_path);
        let block = build_touched_outline_with_home(&work, &touched, None).unwrap();
        let lower = block.to_ascii_lowercase();
        assert!(!lower.contains("</untrusted_data"), "{block}");
        assert!(!lower.contains("<untrusted_data"), "{block}");
        assert!(!lower.contains("<workspace_instructions"), "{block}");
        assert!(!lower.contains("<durable_notes"), "{block}");
        assert!(!block.contains("<|") && !block.contains("|>"), "{block}");
        assert!(
            !block.chars().any(|c| matches!(
                c,
                '\u{200B}'..='\u{200F}'
                    | '\u{202A}'..='\u{202E}'
                    | '\u{2066}'..='\u{2069}'
                    | '\u{FEFF}'
                    | '\u{E0000}'..='\u{E007F}'
            )),
            "{block:?}"
        );
        assert!(block.contains("L1: # Heading"), "{block}");

        // Stripping framed outline sections leaves only the base summary.
        let framed = format!(
            "Kept summary.\n\n<untrusted_data source=\"touched_outline\" nonce=\"abc\">\n{block}\n</untrusted_data nonce=\"abc\">"
        );
        assert_eq!(strip_outline_section(&framed), "Kept summary.");
        assert_eq!(
            strip_outline_section(&format!(
                "<untrusted_data source=\"touched_outline\" nonce=\"abc\">\n{block}\n</untrusted_data nonce=\"abc\">"
            )),
            ""
        );

        fs::remove_dir_all(&work).unwrap();
    }

    #[test]
    fn trims_trailing_incomplete_utf8_sequence_at_file_read_cap() {
        // Place a 4-byte emoji right across the 20-byte read boundary: 18 ASCII bytes + 2 bytes of '🧭'.
        let mut raw = b"# Top\n".to_vec();
        raw.extend_from_slice(&[b'x'; 12]);
        raw.extend_from_slice("🧭".as_bytes());
        let dir = temp_dir("utf8-cap");
        let file = dir.join("cut.md");
        fs::write(&file, &raw).unwrap();

        let text = read_regular_utf8_bounded(&file, 20).unwrap();
        assert!(text.starts_with("# Top\n"));
        assert_eq!(text.len(), 18);

        // Interior invalid UTF-8 bytes (e.g. binary file) are still rejected.
        let bin = dir.join("bin.md");
        fs::write(&bin, b"# Bad\n\xff\xfehello").unwrap();
        assert!(read_regular_utf8_bounded(&bin, 64).is_none());

        fs::remove_dir_all(&dir).unwrap();
    }
}
