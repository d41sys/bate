//! Memory: a bot's notes, the Markdown files in `memory/` in its folder. The rules are in
//! `PROTOCOL.md`.

use std::time::{SystemTime, UNIX_EPOCH};

/// The folder in a bot's folder that holds its notes.
pub const DIR: &str = "memory";

/// The folder in a project's folder that holds what Bate keeps there; the project's notes are
/// in `DIR` inside it.
pub const PROJECT: &str = ".bate";

/// Subdirectory under `memory/` holding per-domain site playbooks (`memory/sites/<host>.md`).
pub const SITES_DIR: &str = "sites";

/// Maximum body character limit accepted in note frontmatter (`limit: 1..=65536`).
pub const MAX_NOTE_LIMIT: usize = 65_536;

/// Maximum number of `paths` globs accepted in note frontmatter.
pub const MAX_PATHS: usize = 32;

/// Maximum byte length of one `paths` glob entry.
pub const MAX_PATH_GLOB_BYTES: usize = 128;

/// Maximum number of `keywords` entries accepted in note frontmatter.
pub const MAX_KEYWORDS: usize = 32;

/// Maximum byte length of one `keywords` entry.
pub const MAX_KEYWORD_BYTES: usize = 64;

/// Milliseconds in one UTC calendar day.
pub const DAY_MS: u64 = 86_400_000;

/// Whether a file name is a note's: either a plain top-level `.md` file (at most 100 bytes, no
/// `/` or control character, not starting with a dot) or a per-domain site playbook
/// `sites/<host>.md` where `<host>` is a valid lowercase hostname.
pub fn is_note_name(name: &str) -> bool {
    if let Some(rest) = name.strip_prefix("sites/") {
        let Some(host_part) = rest.strip_suffix(".md") else {
            return false;
        };
        return name.len() <= 160
            && !host_part.is_empty()
            && !host_part.contains('/')
            && crate::secrets::host(host_part).as_deref() == Some(host_part);
    }
    name.len() <= 100
        && name.len() > ".md".len()
        && name.ends_with(".md")
        && !name.starts_with('.')
        && !name.chars().any(|c| c == '/' || c.is_control())
}

/// How a memory note is scoped into a turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoteScope {
    /// Both `paths` and `keywords` were omitted: included in the base system prompt.
    AlwaysOn,
    /// At least one non-empty `paths` glob or `keywords` entry: injected lazily on match.
    Conditional,
    /// `paths` or `keywords` was explicitly set empty and neither has entries: matches nothing.
    Disabled,
}

/// Optional YAML frontmatter metadata on a memory note.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NoteMeta {
    pub pinned: bool,
    pub read_only: bool,
    pub limit: Option<usize>,
    pub expires: Option<String>,
    pub paths: Option<Vec<String>>,
    pub keywords: Option<Vec<String>>,
}

/// Result of parsing optional YAML frontmatter from a memory note.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedNote<'a> {
    pub meta: NoteMeta,
    /// Note body after frontmatter (or the entire note when no valid frontmatter is present).
    pub body: &'a str,
}

impl NoteMeta {
    /// Determines whether this note is always-on, lazily conditional, or fail-closed disabled.
    pub fn scope(&self) -> NoteScope {
        let has_paths = self.paths.as_ref().is_some_and(|v| !v.is_empty());
        let has_keywords = self.keywords.as_ref().is_some_and(|v| !v.is_empty());
        if has_paths || has_keywords {
            NoteScope::Conditional
        } else if self.paths.is_some() || self.keywords.is_some() {
            NoteScope::Disabled
        } else {
            NoteScope::AlwaysOn
        }
    }

    /// Whether this note has expired relative to `today_utc_yyyy_mm_dd` (`today > expires`).
    pub fn is_expired(&self, today_utc_yyyy_mm_dd: &str) -> bool {
        let Some(expires) = self.expires.as_deref() else {
            return false;
        };
        if !is_valid_date(today_utc_yyyy_mm_dd) || !is_valid_date(expires) {
            return false;
        }
        today_utc_yyyy_mm_dd > expires
    }

    /// Whether any keyword in `self.keywords` matches `stripped_text` (case-insensitively).
    pub fn matches_keywords(&self, stripped_text: &str) -> bool {
        let Some(keywords) = self.keywords.as_deref() else {
            return false;
        };
        if keywords.is_empty() || stripped_text.is_empty() {
            return false;
        }
        let lower = stripped_text.to_lowercase();
        keywords
            .iter()
            .any(|kw| !kw.is_empty() && lower.contains(&kw.to_lowercase()))
    }

    /// Whether any glob in `self.paths` matches the relative path `rel_path`.
    pub fn matches_path(&self, rel_path: &str) -> bool {
        let Some(paths) = self.paths.as_deref() else {
            return false;
        };
        if paths.is_empty() || rel_path.is_empty() {
            return false;
        }
        paths.iter().any(|pat| glob_match(pat, rel_path))
    }
}

/// Parses optional leading YAML frontmatter (`---\n...\n---` or `\r\n`) from a memory note.
/// Malformed YAML or malformed field values fail safe and never panic.
pub fn parse_frontmatter(text: &str) -> ParsedNote<'_> {
    let Some((header, body)) = split_frontmatter(text) else {
        return ParsedNote {
            meta: NoteMeta::default(),
            body: text,
        };
    };

    #[derive(Clone, Copy)]
    enum ListField {
        Paths,
        Keywords,
    }

    let mut meta = NoteMeta::default();
    let mut active_list: Option<ListField> = None;

    for raw_line in header.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some(field) = active_list {
            if let Some(item) = parse_block_list_item(trimmed) {
                match field {
                    ListField::Paths => push_capped(
                        meta.paths.get_or_insert_with(Vec::new),
                        item,
                        MAX_PATHS,
                        MAX_PATH_GLOB_BYTES,
                    ),
                    ListField::Keywords => push_capped(
                        meta.keywords.get_or_insert_with(Vec::new),
                        item,
                        MAX_KEYWORDS,
                        MAX_KEYWORD_BYTES,
                    ),
                }
                continue;
            }
            active_list = None;
        }
        let Some((raw_key, raw_val)) = trimmed.split_once(':') else {
            continue;
        };
        let key = raw_key.trim();
        let val = strip_inline_comment(raw_val).trim();
        match key {
            "pinned" => {
                if let Some(b) = parse_bool(val) {
                    meta.pinned = b;
                }
            }
            "read_only" => {
                if let Some(b) = parse_bool(val) {
                    meta.read_only = b;
                }
            }
            "limit" => {
                let unquoted = unquote_scalar(val);
                if let Ok(n) = unquoted.trim().parse::<usize>() {
                    meta.limit = (n > 0).then(|| n.min(MAX_NOTE_LIMIT));
                }
            }
            "expires" => {
                let unquoted = unquote_scalar(val);
                let date = unquoted.trim();
                if is_valid_date(date) {
                    meta.expires = Some(date.to_owned());
                }
            }
            "paths" => {
                if val.is_empty() {
                    meta.paths = Some(Vec::new());
                    active_list = Some(ListField::Paths);
                } else {
                    meta.paths = Some(parse_inline_list(val, MAX_PATHS, MAX_PATH_GLOB_BYTES));
                }
            }
            "keywords" => {
                if val.is_empty() {
                    meta.keywords = Some(Vec::new());
                    active_list = Some(ListField::Keywords);
                } else {
                    meta.keywords = Some(parse_inline_list(val, MAX_KEYWORDS, MAX_KEYWORD_BYTES));
                }
            }
            _ => {}
        }
    }

    ParsedNote { meta, body }
}

/// Splits leading `---\n...\n---` (or `\r\n`) frontmatter into `(header, body)`.
/// Returns `None` if no valid opening and closing fence is present.
fn split_frontmatter(text: &str) -> Option<(&str, &str)> {
    let mut rest = text;
    let first_line_end = rest.find('\n')?;
    let first_line = rest[..first_line_end].trim_end_matches('\r');
    if first_line.trim_end_matches([' ', '\t']) != "---" {
        return None;
    }
    let header_start = first_line_end + 1;
    rest = &text[header_start..];
    let mut offset = 0usize;
    for chunk in rest.split_inclusive('\n') {
        let line = chunk.trim_end_matches('\n').trim_end_matches('\r');
        if line.trim_end_matches([' ', '\t']) == "---" {
            let header = &rest[..offset];
            let body = &rest[offset + chunk.len()..];
            return Some((header, body));
        }
        offset += chunk.len();
    }
    None
}

fn parse_bool(val: &str) -> Option<bool> {
    let s = unquote_scalar(val);
    match s.trim().to_ascii_lowercase().as_str() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

/// Strips an unquoted `# comment` suffix (preceded by whitespace or at start of value).
fn strip_inline_comment(s: &str) -> &str {
    let bytes = s.as_bytes();
    let mut in_single = false;
    let mut in_double = false;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if in_double {
            if b == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if b == b'"' {
                in_double = false;
            }
        } else if in_single {
            if b == b'\'' {
                if i + 1 < bytes.len() && bytes[i + 1] == b'\'' {
                    i += 2;
                    continue;
                }
                in_single = false;
            }
        } else {
            match b {
                b'"' => in_double = true,
                b'\'' => in_single = true,
                b'#' if i == 0 || bytes[i - 1].is_ascii_whitespace() => return &s[..i],
                _ => {}
            }
        }
        i += 1;
    }
    s
}

/// Unquotes a single- or double-quoted YAML scalar, or returns trimmed text as-is.
fn unquote_scalar(raw: &str) -> String {
    let s = raw.trim();
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        let inner = &s[1..s.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                if let Some(next) = chars.next() {
                    match next {
                        'n' => out.push('\n'),
                        'r' => out.push('\r'),
                        't' => out.push('\t'),
                        '\\' => out.push('\\'),
                        '"' => out.push('"'),
                        other => {
                            out.push('\\');
                            out.push(other);
                        }
                    }
                } else {
                    out.push('\\');
                }
            } else {
                out.push(c);
            }
        }
        return out;
    }
    if s.len() >= 2 && s.starts_with('\'') && s.ends_with('\'') {
        return s[1..s.len() - 1].replace("''", "'");
    }
    s.to_owned()
}

fn parse_block_list_item(trimmed_line: &str) -> Option<String> {
    let rest = if let Some(r) = trimmed_line.strip_prefix("- ") {
        r
    } else if let Some(r) = trimmed_line.strip_prefix("-\t") {
        r
    } else {
        return None;
    };
    let clean = strip_inline_comment(rest).trim();
    let item = unquote_scalar(clean);
    let item = item.trim().to_owned();
    (!item.is_empty()).then_some(item)
}

fn parse_inline_list(val: &str, max_items: usize, max_bytes: usize) -> Vec<String> {
    let mut out = Vec::new();
    let s = val.trim();
    let Some(inner) = s.strip_prefix('[').and_then(|r| r.strip_suffix(']')) else {
        return out;
    };
    let mut current = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut chars = inner.chars().peekable();
    while let Some(c) = chars.next() {
        if in_double {
            current.push(c);
            if c == '\\' {
                if let Some(next) = chars.next() {
                    current.push(next);
                }
            } else if c == '"' {
                in_double = false;
            }
        } else if in_single {
            current.push(c);
            if c == '\'' {
                if chars.peek() == Some(&'\'') {
                    current.push(chars.next().unwrap());
                } else {
                    in_single = false;
                }
            }
        } else {
            match c {
                '"' => {
                    in_double = true;
                    current.push(c);
                }
                '\'' => {
                    in_single = true;
                    current.push(c);
                }
                ',' => {
                    let item = unquote_scalar(&current).trim().to_owned();
                    push_capped(&mut out, item, max_items, max_bytes);
                    current.clear();
                }
                _ => current.push(c),
            }
        }
    }
    if !current.trim().is_empty() {
        let item = unquote_scalar(&current).trim().to_owned();
        push_capped(&mut out, item, max_items, max_bytes);
    }
    out
}

fn push_capped(list: &mut Vec<String>, item: String, max_items: usize, max_bytes: usize) {
    if list.len() < max_items && !item.is_empty() && item.len() <= max_bytes {
        list.push(item);
    }
}

/// Removes CommonMark fenced code blocks (`` ``` `` or `~~~`) from `text` so keyword matching
/// ignores code snippets pasted into user prompts.
pub fn strip_code_fences(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut fence: Option<(u8, usize)> = None;
    for chunk in text.split_inclusive('\n') {
        let line = chunk.trim_end_matches('\n').trim_end_matches('\r');
        let leading_spaces = line.bytes().take_while(|&b| b == b' ').count();
        if leading_spaces <= 3 {
            let after_indent = &line[leading_spaces..];
            let first = after_indent.as_bytes().first().copied();
            if matches!(first, Some(b'`' | b'~')) {
                let ch = first.unwrap();
                let run = after_indent.bytes().take_while(|&b| b == ch).count();
                if run >= 3 {
                    let tail = &after_indent[run..];
                    match fence {
                        None => {
                            // Backtick fence info strings cannot contain backticks (CommonMark).
                            if ch == b'~' || !tail.contains('`') {
                                fence = Some((ch, run));
                                continue;
                            }
                        }
                        Some((fch, frun)) => {
                            if ch == fch && run >= frun && tail.trim().is_empty() {
                                fence = None;
                                continue;
                            }
                        }
                    }
                }
            }
        }
        if fence.is_none() {
            out.push_str(chunk);
        }
    }
    out
}

/// Matches a single path segment against a glob supporting `*` and `?` in bounded polynomial time
/// (no recursion, no exponential backtracking).
fn seg_match(pat: &str, text: &str) -> bool {
    let p: Vec<char> = pat.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_ti = 0usize;
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_pi = Some(pi);
            star_ti = ti;
            pi += 1;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// Matches a POSIX relative path against a glob supporting `*`, `?`, and `**` in bounded iterative
/// time (zero regex, zero recursion, zero exponential backtracking).
/// Patterns without `/` match the filename component; patterns with `/` match the full relative path.
pub fn glob_match(pattern: &str, rel_path: &str) -> bool {
    let pat = pattern.strip_prefix("./").unwrap_or(pattern);
    let rel = rel_path.trim_start_matches("./").trim_start_matches('/');
    if pat.is_empty() || rel.is_empty() {
        return false;
    }
    if !pat.contains('/') {
        let name = rel.rsplit('/').next().unwrap_or(rel);
        return seg_match(pat, name);
    }
    let p_segs: Vec<&str> = pat.split('/').filter(|s| !s.is_empty()).collect();
    let t_segs: Vec<&str> = rel.split('/').filter(|s| !s.is_empty()).collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_ti = 0usize;
    while ti < t_segs.len() {
        if pi < p_segs.len() && p_segs[pi] == "**" {
            star_pi = Some(pi);
            star_ti = ti;
            pi += 1;
        } else if pi < p_segs.len() && seg_match(p_segs[pi], t_segs[ti]) {
            pi += 1;
            ti += 1;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }
    while pi < p_segs.len() && p_segs[pi] == "**" {
        pi += 1;
    }
    pi == p_segs.len()
}

/// Validates and parses a strict `YYYY-MM-DD` calendar date.
pub fn parse_yyyy_mm_dd(s: &str) -> Option<(i32, u32, u32)> {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    if !b[0..4].iter().all(u8::is_ascii_digit)
        || !b[5..7].iter().all(u8::is_ascii_digit)
        || !b[8..10].iter().all(u8::is_ascii_digit)
    {
        return None;
    }
    let year: i32 = s[0..4].parse().ok()?;
    let month: u32 = s[5..7].parse().ok()?;
    let day: u32 = s[8..10].parse().ok()?;
    if !(1..=12).contains(&month) {
        return None;
    }
    let max_day = days_in_month(year, month);
    if !(1..=max_day).contains(&day) {
        return None;
    }
    Some((year, month, day))
}

/// Whether `s` is a valid `YYYY-MM-DD` calendar date.
pub fn is_valid_date(s: &str) -> bool {
    parse_yyyy_mm_dd(s).is_some()
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

/// Converts a validated civil date `(year, month, day)` to days since Unix epoch (1970-01-01)
/// using Howard Hinnant's civil-to-days algorithm.
pub fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let y = i64::from(year) - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = (y - era * 400) as u64;
    let m = u64::from(month);
    let d = u64::from(day);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

/// Start of UTC calendar day `YYYY-MM-DD` in Unix milliseconds (`00:00:00.000Z`).
pub fn utc_day_start_ms(date: &str) -> Option<u64> {
    let (y, m, d) = parse_yyyy_mm_dd(date)?;
    let days = days_from_civil(y, m, d);
    Some((days.max(0) as u64).saturating_mul(DAY_MS))
}

/// Exclusive end of UTC calendar day `YYYY-MM-DD` in Unix milliseconds (start of the next UTC day).
pub fn utc_next_day_start_ms(date: &str) -> Option<u64> {
    let (y, m, d) = parse_yyyy_mm_dd(date)?;
    let days = days_from_civil(y, m, d) + 1;
    Some((days.max(0) as u64).saturating_mul(DAY_MS))
}

/// Today's UTC calendar date (`YYYY-MM-DD`).
pub fn today_utc_iso() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs()) as i64;
    civil_iso_from_days(secs.div_euclid(86_400))
}

/// Formats days since Unix epoch (1970-01-01) as `YYYY-MM-DD`.
pub fn civil_iso_from_days(days_since_epoch: i64) -> String {
    let z = days_since_epoch + 719_468;
    let era = z.div_euclid(146_097);
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = y + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn site_playbooks_and_plain_notes_are_validated_without_traversal() {
        assert!(is_note_name("SOUL.md"));
        assert!(is_note_name("MEMORY.md"));
        assert!(is_note_name("sites/github.com.md"));
        assert!(is_note_name("sites/sub.example-host.io.md"));
        assert!(!is_note_name("sites/../escape.md"));
        assert!(!is_note_name("sites/a/b.md"));
        assert!(!is_note_name("sites/.md"));
        assert!(!is_note_name("sites/UPPER.COM.md"));
        assert!(!is_note_name("../SOUL.md"));
    }

    #[test]
    fn parses_all_frontmatter_fields_inline_and_block_lists_and_crlf() {
        let inline = "---\r\npinned: true\r\nread_only: true\r\nlimit: 500\r\nexpires: 2026-12-31\r\npaths: [src/**/*.rs, \"Cargo.toml\"]\r\nkeywords: [deploy, \"release notes\"]\r\n---\r\nBody line 1\r\n";
        let parsed = parse_frontmatter(inline);
        assert!(parsed.meta.pinned);
        assert!(parsed.meta.read_only);
        assert_eq!(parsed.meta.limit, Some(500));
        assert_eq!(parsed.meta.expires.as_deref(), Some("2026-12-31"));
        assert_eq!(
            parsed.meta.paths.as_deref(),
            Some(&["src/**/*.rs".to_owned(), "Cargo.toml".to_owned()][..])
        );
        assert_eq!(
            parsed.meta.keywords.as_deref(),
            Some(&["deploy".to_owned(), "release notes".to_owned()][..])
        );
        assert_eq!(parsed.meta.scope(), NoteScope::Conditional);
        assert_eq!(parsed.body, "Body line 1\r\n");

        let block = "---\npinned: false\npaths:\n  - docs/*.md\n  - 'tests/**'\nkeywords:\n  - migration\n  - schema change # comment\n---\nHello\n";
        let parsed = parse_frontmatter(block);
        assert!(!parsed.meta.pinned);
        assert_eq!(
            parsed.meta.paths.as_deref(),
            Some(&["docs/*.md".to_owned(), "tests/**".to_owned()][..])
        );
        assert_eq!(
            parsed.meta.keywords.as_deref(),
            Some(&["migration".to_owned(), "schema change".to_owned()][..])
        );
        assert_eq!(parsed.body, "Hello\n");
    }

    #[test]
    fn malformed_yaml_zero_limit_and_invalid_dates_fail_safe() {
        // No closing fence -> treated as plain body.
        let unclosed = "---\npinned: true\njust a divider\n";
        let p = parse_frontmatter(unclosed);
        assert_eq!(p.meta, NoteMeta::default());
        assert_eq!(p.body, unclosed);

        // Zero limit ignored, oversized limit clamped, bad calendar dates ignored (non-expired).
        let weird = "---\nlimit: 0\nexpires: 2026-02-30\npinned: maybe\nread_only: nope\nunknown: [1, 2]\n---\nSafe body";
        let p = parse_frontmatter(weird);
        assert_eq!(p.meta.limit, None);
        assert_eq!(p.meta.expires, None);
        assert!(!p.meta.is_expired("2099-01-01"));
        assert!(!p.meta.pinned);
        assert!(!p.meta.read_only);
        assert_eq!(p.meta.scope(), NoteScope::AlwaysOn);
        assert_eq!(p.body, "Safe body");

        let huge_limit = parse_frontmatter("---\nlimit: 999999\n---\nok");
        assert_eq!(huge_limit.meta.limit, Some(MAX_NOTE_LIMIT));

        // Leap year validation: 2024-02-29 valid, 2025-02-29 invalid, 2000-02-29 valid, 1900-02-29 invalid.
        assert!(is_valid_date("2024-02-29"));
        assert!(!is_valid_date("2025-02-29"));
        assert!(is_valid_date("2000-02-29"));
        assert!(!is_valid_date("1900-02-29"));
        assert!(!is_valid_date("2026-13-01"));
        assert!(!is_valid_date("2026-00-10"));
        assert!(!is_valid_date("2026-1-1"));
    }

    #[test]
    fn empty_paths_or_keywords_fail_closed_disabled() {
        let p1 = parse_frontmatter("---\npaths: []\n---\nsecret");
        assert_eq!(p1.meta.scope(), NoteScope::Disabled);
        assert!(!p1.meta.matches_path("src/main.rs"));

        let p2 = parse_frontmatter("---\nkeywords: []\n---\nsecret");
        assert_eq!(p2.meta.scope(), NoteScope::Disabled);
        assert!(!p2.meta.matches_keywords("anything"));

        let p3 = parse_frontmatter("---\npaths: []\nkeywords: []\n---\nsecret");
        assert_eq!(p3.meta.scope(), NoteScope::Disabled);

        let p4 = parse_frontmatter("---\npaths: []\nkeywords: [deploy]\n---\nbody");
        assert_eq!(p4.meta.scope(), NoteScope::Conditional);
        assert!(p4.meta.matches_keywords("Please DEPLOY now"));

        let p5 = parse_frontmatter("---\npinned: true\n---\nalways");
        assert_eq!(p5.meta.scope(), NoteScope::AlwaysOn);
    }

    #[test]
    fn caps_paths_and_keywords_count_and_lengths() {
        let mut yaml = String::from("---\npaths:\n");
        for i in 0..40 {
            yaml.push_str(&format!("  - dir{i}/*.rs\n"));
        }
        yaml.push_str(&format!("  - {}\n", "a".repeat(129)));
        yaml.push_str("keywords:\n");
        yaml.push_str(&format!("  - {}\n", "k".repeat(65)));
        for i in 0..40 {
            yaml.push_str(&format!("  - kw{i}\n"));
        }
        yaml.push_str("---\nbody");
        let p = parse_frontmatter(&yaml);
        assert_eq!(p.meta.paths.as_ref().unwrap().len(), MAX_PATHS);
        assert_eq!(p.meta.keywords.as_ref().unwrap().len(), MAX_KEYWORDS);
        assert_eq!(p.meta.keywords.as_ref().unwrap()[0], "kw0");
    }

    #[test]
    fn strip_code_fences_removes_backtick_and_tilde_blocks_only() {
        let prompt = "Before text\n```rust\nlet deploy = true;\n```\nMiddle `inline` ok\n~~~\nsecret keyword\n~~~\nAfter text\n";
        let stripped = strip_code_fences(prompt);
        assert!(stripped.contains("Before text"));
        assert!(stripped.contains("Middle `inline` ok"));
        assert!(stripped.contains("After text"));
        assert!(!stripped.contains("deploy"));
        assert!(!stripped.contains("secret keyword"));

        // Unclosed fence strips to EOF.
        let unclosed = "Intro\n```\ninside unclosed";
        let stripped = strip_code_fences(unclosed);
        assert_eq!(stripped, "Intro\n");
    }

    #[test]
    fn glob_match_handles_wildcards_double_star_and_adversarial_patterns_linearly() {
        assert!(glob_match("*.rs", "src/main.rs"));
        assert!(glob_match("src/**/*.rs", "src/main.rs"));
        assert!(glob_match("src/**/*.rs", "src/a/b/main.rs"));
        assert!(!glob_match("src/*.rs", "src/a/main.rs"));
        assert!(glob_match("src/auth/**", "src/auth/login.rs"));
        assert!(glob_match("docs/?.md", "docs/a.md"));
        assert!(!glob_match("docs/?.md", "docs/ab.md"));

        // Adversarial repeated stars must terminate immediately without backtracking blowup.
        let evil_pat = "a*".repeat(30) + "b";
        let evil_text = "a".repeat(60);
        assert!(!glob_match(&evil_pat, &evil_text));
        let evil_path_pat = "**/".repeat(30) + "target.rs";
        let evil_path = "x/".repeat(40) + "other.rs";
        assert!(!glob_match(&evil_path_pat, &evil_path));
    }

    #[test]
    fn date_epoch_round_trip_and_expiration_boundary() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(civil_iso_from_days(0), "1970-01-01");
        assert_eq!(utc_day_start_ms("1970-01-01"), Some(0));
        assert_eq!(utc_next_day_start_ms("1970-01-01"), Some(DAY_MS));

        for date in ["2000-02-29", "2024-02-29", "2026-12-13", "2030-01-01"] {
            let (y, m, d) = parse_yyyy_mm_dd(date).unwrap();
            assert_eq!(civil_iso_from_days(days_from_civil(y, m, d)), date);
        }

        let p = parse_frontmatter("---\nexpires: 2026-12-13\n---\nbody");
        assert!(!p.meta.is_expired("2026-12-12"));
        assert!(!p.meta.is_expired("2026-12-13"));
        assert!(p.meta.is_expired("2026-12-14"));
    }
}
