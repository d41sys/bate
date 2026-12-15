//! Skills: folders with a `SKILL.md` that tell a bot how to do a kind of task. Installed per
//! bot under `skills/<name>/` in its folder. The rules are in `PROTOCOL.md`.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The folder in a bot's folder that holds its skills.
pub const DIR: &str = "skills";
/// The file every skill has: a front matter with `name` and `description`, then instructions.
pub const FILE: &str = "SKILL.md";
/// Most characters of a description (the model sees every skill's description every turn).
pub const MAX_DESCRIPTION: usize = 1024;
/// Most characters of an `author`.
pub const MAX_AUTHOR: usize = 100;
/// Most characters of a `license`.
pub const MAX_LICENSE: usize = 256;
/// Most characters of a `compatibility` note.
pub const MAX_COMPATIBILITY: usize = 512;
/// Most entries in `allowed_tools`.
pub const MAX_ALLOWED_TOOLS: usize = 128;
/// Most characters of a single entry in `allowed_tools`.
pub const MAX_ALLOWED_TOOL: usize = 256;
/// Most entries in `metadata`.
pub const MAX_METADATA_ENTRIES: usize = 64;
/// Most characters of a single key or value in `metadata`.
pub const MAX_METADATA_VALUE: usize = 512;
/// Most entries in `requires.bins`.
pub const MAX_REQUIRED_BINS: usize = 32;
/// Most characters of a single entry in `requires.bins`.
pub const MAX_REQUIRED_BIN: usize = 128;
/// Most entries in `requires.connectors`.
pub const MAX_REQUIRED_CONNECTORS: usize = 32;
/// Most characters of a single entry in `requires.connectors`.
pub const MAX_REQUIRED_CONNECTOR: usize = 128;
/// Most entries in `triggers`.
pub const MAX_TRIGGERS: usize = 64;
/// Most characters of a single entry in `triggers`.
pub const MAX_TRIGGER: usize = 128;
/// Maximum allowed `max_tokens` front matter value.
pub const MAX_SKILL_TOKENS: usize = 65_536;
/// Maximum byte length of a single template variable value.
pub const MAX_TEMPLATE_VALUE: usize = 20 * 1024;
/// Maximum byte length of rendered template output.
pub const MAX_TEMPLATE_OUTPUT: usize = 256 * 1024;
/// Maximum number of distinct variables allowed in one template.
pub const MAX_TEMPLATE_VARS: usize = 64;
/// Maximum character length of a template variable name.
pub const MAX_TEMPLATE_VAR_NAME: usize = 64;
/// Maximum number of options in a `select` template variable.
pub const MAX_TEMPLATE_SELECT_OPTIONS: usize = 64;

/// Prerequisites declared by a skill in its front matter (`requires:`), or the subset
/// that is currently missing for a bot.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillRequires {
    /// Executable names expected on `PATH`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bins: Vec<String>,
    /// Enabled connector names expected on the bot.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub connectors: Vec<String>,
}

impl SkillRequires {
    pub fn is_empty(&self) -> bool {
        self.bins.is_empty() && self.connectors.is_empty()
    }
}

/// Kind and constraints of a typed prompt placeholder (`{{name | ...}}`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TemplateVarKind {
    Text,
    Default { value: String },
    Select { options: Vec<String> },
    Number,
}

/// One typed variable discovered in a prompt template.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemplateVar {
    pub name: String,
    pub kind: TemplateVarKind,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Skill {
    /// 1 to 64 of a-z, 0-9 and `-`: also the skill's folder name.
    pub name: String,
    /// When to use it, on one line.
    pub description: String,
    /// Who says they made it: a claim in the file, which nothing checks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    /// Optional license identifier or short note from front matter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    /// Optional compatibility note (required OS, tools, or environment).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compatibility: Option<String>,
    /// Optional list of tools declared by the skill (`allowed-tools`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_tools: Vec<String>,
    /// Optional arbitrary key-value metadata (`metadata:`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub metadata: BTreeMap<String, String>,
    /// Optional binary and connector prerequisites declared by the skill (`requires:`).
    #[serde(default, skip_serializing_if = "SkillRequires::is_empty")]
    pub requires: SkillRequires,
    /// Optional trigger phrases used to prioritize the skill for a prompt (`triggers:`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub triggers: Vec<String>,
    /// Optional token size hint declared by the skill (`max-tokens` / `max_tokens`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BlockStyle {
    Folded,
    Literal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Chomp {
    Clip,
    Strip,
    Keep,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct BlockHeader {
    style: BlockStyle,
    chomp: Chomp,
    explicit_indent: Option<usize>,
}

/// Reads the YAML front matter of a `SKILL.md`: the lines between a first line `---` and the next
/// `---`. Supports single-line and quoted scalars, YAML block scalars (`>`, `>-`, `>+`, `|`, `|-`,
/// `|+`), `#` comments, and optional Agent Skills metadata (`author`, `license`, `compatibility`,
/// `allowed-tools`, `metadata`).
pub fn parse(text: &str) -> Result<Skill, String> {
    let mut lines = text.lines();
    if lines.next().map(str::trim_end) != Some("---") {
        return Err(format!("{FILE} must start with a `---` line"));
    }
    let mut fm_lines = Vec::new();
    let mut closed = false;
    for line in lines {
        if line.trim_end() == "---" {
            closed = true;
            break;
        }
        fm_lines.push(line);
    }
    if !closed {
        return Err(format!(
            "the front matter of {FILE} has no closing `---` line"
        ));
    }

    let mut name: Option<String> = None;
    let mut description: Option<String> = None;
    let mut author: Option<String> = None;
    let mut license: Option<String> = None;
    let mut compatibility: Option<String> = None;
    let mut allowed_tools: Vec<String> = Vec::new();
    let mut metadata: BTreeMap<String, String> = BTreeMap::new();
    let mut requires = SkillRequires::default();
    let mut triggers: Vec<String> = Vec::new();
    let mut max_tokens: Option<usize> = None;

    let mut i = 0;
    while i < fm_lines.len() {
        let line = fm_lines[i];
        if is_blank(line) {
            i += 1;
            continue;
        }
        let ind = indent_of(line);
        let trimmed = trim_spaces(line);
        if trimmed.starts_with('#') || ind > 0 {
            i += 1;
            continue;
        }
        i += 1;
        let Some((key, rest)) = split_mapping_line(trimmed)? else {
            continue;
        };
        match key.as_str() {
            "name" => {
                name = Some(
                    read_scalar_value(rest, &fm_lines, &mut i, ind)
                        .map_err(|e| format!("`name`: {e}"))?,
                );
            }
            "description" => {
                description = Some(
                    read_scalar_value(rest, &fm_lines, &mut i, ind)
                        .map_err(|e| format!("`description`: {e}"))?,
                );
            }
            "author" => {
                author = Some(
                    read_scalar_value(rest, &fm_lines, &mut i, ind)
                        .map_err(|e| format!("`author`: {e}"))?,
                );
            }
            "license" => {
                license = Some(
                    read_scalar_value(rest, &fm_lines, &mut i, ind)
                        .map_err(|e| format!("`license`: {e}"))?,
                );
            }
            "compatibility" => {
                compatibility = Some(
                    read_scalar_value(rest, &fm_lines, &mut i, ind)
                        .map_err(|e| format!("`compatibility`: {e}"))?,
                );
            }
            "allowed-tools" | "allowed_tools" => {
                allowed_tools = parse_allowed_tools(rest, &fm_lines, &mut i, ind)?;
            }
            "metadata" => {
                metadata = parse_metadata(rest, &fm_lines, &mut i, ind)?;
            }
            "requires" => {
                requires = parse_requires(rest, &fm_lines, &mut i, ind)?;
            }
            "triggers" => {
                triggers = parse_triggers(rest, &fm_lines, &mut i, ind)?;
            }
            "max-tokens" | "max_tokens" => {
                max_tokens = Some(parse_max_tokens(rest, &fm_lines, &mut i, ind)?);
            }
            _ => {
                // Skip any indented block belonging to an unknown top-level key so nested entries
                // cannot be mistaken for top-level fields.
                i = block_line_end(&fm_lines, i, ind);
            }
        }
    }

    let name = name.ok_or_else(|| format!("{FILE} has no `name`"))?;
    let description = description.ok_or_else(|| format!("{FILE} has no `description`"))?;
    check_name(&name)?;
    let length = description.chars().count();
    // It goes into the model's instructions as one line: nothing that could pass for another.
    if description.trim().is_empty() || length > MAX_DESCRIPTION || description.contains(is_break) {
        return Err(format!(
            "`description` must be one line of 1 to {MAX_DESCRIPTION} characters"
        ));
    }
    if let Some(author) = &author {
        check_author(author)?;
    }
    if let Some(license) = &license
        && (license.trim().is_empty()
            || license.chars().count() > MAX_LICENSE
            || license.contains(is_break))
    {
        return Err(format!(
            "`license` must be one line of 1 to {MAX_LICENSE} characters"
        ));
    }
    if let Some(compatibility) = &compatibility
        && (compatibility.trim().is_empty()
            || compatibility.chars().count() > MAX_COMPATIBILITY
            || compatibility.contains(is_break))
    {
        return Err(format!(
            "`compatibility` must be one line of 1 to {MAX_COMPATIBILITY} characters"
        ));
    }
    Ok(Skill {
        name,
        description,
        author,
        license,
        compatibility,
        allowed_tools,
        metadata,
        requires,
        triggers,
        max_tokens,
    })
}

/// Trims ASCII horizontal whitespace only so bare `\r`, `\u{2028}`, `\u{2029}`, and other control
/// characters remain intact for `is_break` validation.
fn trim_spaces(s: &str) -> &str {
    s.trim_matches([' ', '\t'])
}

fn is_blank(line: &str) -> bool {
    line.bytes().all(|b| b == b' ' || b == b'\t')
}

fn indent_of(line: &str) -> usize {
    line.bytes().take_while(|&b| b == b' ').count()
}

fn strip_indent(line: &str, indent: usize) -> &str {
    let spaces = line.bytes().take(indent).take_while(|&b| b == b' ').count();
    &line[spaces..]
}

fn is_trailing_comment_or_empty(after: &str) -> bool {
    let trimmed = trim_spaces(after);
    trimmed.is_empty() || (after.starts_with([' ', '\t']) && trimmed.starts_with('#'))
}

fn strip_inline_comment(s: &str) -> &str {
    let bytes = s.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'#' && (i == 0 || bytes[i - 1] == b' ' || bytes[i - 1] == b'\t') {
            return trim_spaces(&s[..i]);
        }
    }
    trim_spaces(s)
}

fn take_hex(chars: &mut std::str::Chars<'_>, count: usize) -> Option<char> {
    let mut val = 0u32;
    for _ in 0..count {
        let digit = chars.next()?.to_digit(16)?;
        val = (val << 4) | digit;
    }
    char::from_u32(val)
}

fn parse_double_quoted(s: &str) -> Result<String, String> {
    let mut out = String::new();
    let mut chars = s[1..].chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                if !is_trailing_comment_or_empty(chars.as_str()) {
                    return Err("unexpected characters after closing `\"`".into());
                }
                return Ok(out);
            }
            '\\' => match chars.next() {
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some('/') => out.push('/'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some('0') => out.push('\0'),
                Some('a') => out.push('\u{0007}'),
                Some('b') => out.push('\u{0008}'),
                Some('v') => out.push('\u{000b}'),
                Some('f') => out.push('\u{000c}'),
                Some('e') => out.push('\u{001b}'),
                Some(' ') => out.push(' '),
                Some('N') => out.push('\u{0085}'),
                Some('_') => out.push('\u{00a0}'),
                Some('L') => out.push('\u{2028}'),
                Some('P') => out.push('\u{2029}'),
                Some('x') => {
                    let mut probe = chars.clone();
                    if let Some(ch) = take_hex(&mut probe, 2) {
                        chars = probe;
                        out.push(ch);
                    } else {
                        out.push('\\');
                        out.push('x');
                    }
                }
                Some('u') => {
                    let mut probe = chars.clone();
                    if let Some(ch) = take_hex(&mut probe, 4) {
                        chars = probe;
                        out.push(ch);
                    } else {
                        out.push('\\');
                        out.push('u');
                    }
                }
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => return Err("unterminated double-quoted string".into()),
            },
            other => out.push(other),
        }
    }
    Err("unterminated double-quoted string".into())
}

fn parse_single_quoted(s: &str) -> Result<String, String> {
    let mut out = String::new();
    let mut chars = s[1..].chars();
    while let Some(c) = chars.next() {
        if c == '\'' {
            if let Some(rest) = chars.as_str().strip_prefix('\'') {
                chars = rest.chars();
                out.push('\'');
                continue;
            }
            if !is_trailing_comment_or_empty(chars.as_str()) {
                return Err("unexpected characters after closing `'`".into());
            }
            return Ok(out);
        }
        out.push(c);
    }
    Err("unterminated single-quoted string".into())
}

fn unquote_yaml_scalar(raw: &str) -> Result<String, String> {
    let s = trim_spaces(raw);
    if s.starts_with('"') {
        parse_double_quoted(s)
    } else if s.starts_with('\'') {
        parse_single_quoted(s)
    } else {
        Ok(strip_inline_comment(s).to_owned())
    }
}

fn parse_block_header(raw: &str) -> Option<BlockHeader> {
    let s = trim_spaces(raw);
    let mut chars = s.chars();
    let style = match chars.next()? {
        '>' => BlockStyle::Folded,
        '|' => BlockStyle::Literal,
        _ => return None,
    };
    let mut chomp: Option<Chomp> = None;
    let mut explicit_indent: Option<usize> = None;
    loop {
        let rest = chars.as_str();
        let Some(c) = chars.next() else {
            break;
        };
        match c {
            '-' if chomp.is_none() => chomp = Some(Chomp::Strip),
            '+' if chomp.is_none() => chomp = Some(Chomp::Keep),
            '1'..='9' if explicit_indent.is_none() => {
                explicit_indent = Some(usize::from(c as u8 - b'0'));
            }
            ' ' | '\t' => {
                if is_trailing_comment_or_empty(rest) {
                    break;
                }
                return None;
            }
            _ => return None,
        }
    }
    Some(BlockHeader {
        style,
        chomp: chomp.unwrap_or(Chomp::Clip),
        explicit_indent,
    })
}

fn block_line_end(lines: &[&str], start: usize, key_indent: usize) -> usize {
    let mut i = start;
    while i < lines.len() && (is_blank(lines[i]) || indent_of(lines[i]) > key_indent) {
        i += 1;
    }
    i
}

fn render_block_scalar(header: BlockHeader, raw_lines: &[&str], key_indent: usize) -> String {
    let Some(last_content) = raw_lines.iter().rposition(|l| !is_blank(l)) else {
        return match header.chomp {
            Chomp::Keep => "\n".repeat(raw_lines.len()),
            Chomp::Strip | Chomp::Clip => String::new(),
        };
    };
    let content_raw = &raw_lines[..=last_content];
    let trailing_blanks = raw_lines.len() - 1 - last_content;

    let block_indent = match header.explicit_indent {
        Some(n) => key_indent + n,
        None => content_raw
            .iter()
            .copied()
            .find(|l| !is_blank(l))
            .map_or(key_indent, indent_of),
    };

    let mut out = String::new();
    match header.style {
        BlockStyle::Literal => {
            for (idx, line) in content_raw.iter().enumerate() {
                if idx > 0 {
                    out.push('\n');
                }
                if !is_blank(line) {
                    out.push_str(strip_indent(line, block_indent));
                }
            }
        }
        BlockStyle::Folded => {
            let mut prev_more_indented = false;
            let mut have_content = false;
            let mut pending_blanks = 0usize;
            for line in content_raw {
                if is_blank(line) {
                    if have_content {
                        pending_blanks += 1;
                    } else {
                        out.push('\n');
                    }
                    continue;
                }
                let stripped = strip_indent(line, block_indent);
                let more_indented = stripped.starts_with([' ', '\t']);
                if have_content {
                    if pending_blanks > 0 {
                        let newlines = if prev_more_indented || more_indented {
                            pending_blanks + 1
                        } else {
                            pending_blanks
                        };
                        for _ in 0..newlines {
                            out.push('\n');
                        }
                    } else if prev_more_indented || more_indented {
                        out.push('\n');
                    } else {
                        out.push(' ');
                    }
                }
                out.push_str(stripped);
                have_content = true;
                prev_more_indented = more_indented;
                pending_blanks = 0;
            }
        }
    }

    match header.chomp {
        Chomp::Strip => {}
        Chomp::Clip => out.push('\n'),
        Chomp::Keep => {
            out.push('\n');
            for _ in 0..trailing_blanks {
                out.push('\n');
            }
        }
    }
    out
}

fn read_scalar_value(
    raw_rest: &str,
    lines: &[&str],
    i: &mut usize,
    key_indent: usize,
) -> Result<String, String> {
    if let Some(header) = parse_block_header(raw_rest) {
        let end = block_line_end(lines, *i, key_indent);
        let mut value = render_block_scalar(header, &lines[*i..end], key_indent);
        *i = end;
        // Folded clip (`>`) is standard for wrapped single-line descriptions; drop the single
        // trailing clip newline while preserving paragraph breaks and literal/keep newlines.
        if header.style == BlockStyle::Folded
            && header.chomp == Chomp::Clip
            && value.ends_with('\n')
        {
            value.pop();
        }
        return Ok(value);
    }
    unquote_yaml_scalar(raw_rest)
}

fn split_mapping_line(trimmed: &str) -> Result<Option<(String, &str)>, String> {
    if let Some(after_open) = trimmed.strip_prefix('"') {
        let mut escaped = false;
        let mut close_idx = None;
        for (idx, c) in after_open.char_indices() {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                close_idx = Some(idx);
                break;
            }
        }
        let Some(close_idx) = close_idx else {
            return Ok(None);
        };
        let key_slice = &trimmed[..close_idx + 2];
        let after_quote = trim_spaces(&trimmed[close_idx + 2..]);
        let Some(rest) = after_quote.strip_prefix(':') else {
            return Ok(None);
        };
        if !rest.is_empty() && !rest.starts_with(|c: char| c.is_whitespace() || c.is_control()) {
            return Ok(None);
        }
        let key = parse_double_quoted(key_slice)?;
        return Ok(Some((key, rest)));
    }
    if let Some(after_open) = trimmed.strip_prefix('\'') {
        let mut close_idx = None;
        let mut chars = after_open.char_indices();
        while let Some((idx, c)) = chars.next() {
            if c == '\'' {
                if after_open[idx + 1..].starts_with('\'') {
                    chars.next();
                    continue;
                }
                close_idx = Some(idx);
                break;
            }
        }
        let Some(close_idx) = close_idx else {
            return Ok(None);
        };
        let key_slice = &trimmed[..close_idx + 2];
        let after_quote = trim_spaces(&trimmed[close_idx + 2..]);
        let Some(rest) = after_quote.strip_prefix(':') else {
            return Ok(None);
        };
        if !rest.is_empty() && !rest.starts_with(|c: char| c.is_whitespace() || c.is_control()) {
            return Ok(None);
        }
        let key = parse_single_quoted(key_slice)?;
        return Ok(Some((key, rest)));
    }
    let Some((key, rest)) = trimmed.split_once(':') else {
        return Ok(None);
    };
    if !rest.is_empty() && !rest.starts_with(|c: char| c.is_whitespace() || c.is_control()) {
        return Ok(None);
    }
    let key = trim_spaces(key);
    if key.is_empty() {
        return Ok(None);
    }
    Ok(Some((key.to_owned(), rest)))
}

fn split_flow_items(s: &str, close: char) -> Result<Vec<&str>, String> {
    let inner_start = 1;
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;
    let mut bracket_depth = 0usize;
    let mut brace_depth = 0usize;
    let mut close_idx = None;
    let mut items = Vec::new();
    let mut elem_start = inner_start;

    let mut chars = s[inner_start..].char_indices();
    while let Some((rel, c)) = chars.next() {
        let idx = inner_start + rel;
        if in_double {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_double = false;
            }
            continue;
        }
        if in_single {
            if c == '\'' {
                if s[idx + 1..].starts_with('\'') {
                    chars.next();
                } else {
                    in_single = false;
                }
            }
            continue;
        }
        match c {
            '"' => in_double = true,
            '\'' => in_single = true,
            '[' => bracket_depth += 1,
            '{' => brace_depth += 1,
            ']' if bracket_depth > 0 => bracket_depth -= 1,
            '}' if brace_depth > 0 => brace_depth -= 1,
            ',' if bracket_depth == 0 && brace_depth == 0 => {
                items.push(&s[elem_start..idx]);
                elem_start = idx + 1;
            }
            _ if c == close && bracket_depth == 0 && brace_depth == 0 => {
                items.push(&s[elem_start..idx]);
                close_idx = Some(idx);
                break;
            }
            _ => {}
        }
    }

    let Some(close_idx) = close_idx else {
        return Err(format!("unterminated flow collection (missing `{close}`)"));
    };
    if !is_trailing_comment_or_empty(&s[close_idx + 1..]) {
        return Err(format!("unexpected characters after `{close}`"));
    }
    Ok(items)
}

fn split_tool_scalar(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut start = None;
    let mut depth = 0usize;
    for (idx, c) in s.char_indices() {
        match c {
            '(' => {
                start.get_or_insert(idx);
                depth += 1;
            }
            ')' => {
                start.get_or_insert(idx);
                depth = depth.saturating_sub(1);
            }
            ' ' | '\t' | ',' if depth == 0 => {
                if let Some(st) = start.take() {
                    out.push(s[st..idx].to_owned());
                }
            }
            _ => {
                start.get_or_insert(idx);
            }
        }
    }
    if let Some(st) = start {
        out.push(s[st..].to_owned());
    }
    out
}

fn parse_allowed_tools(
    raw_rest: &str,
    lines: &[&str],
    i: &mut usize,
    key_indent: usize,
) -> Result<Vec<String>, String> {
    let trimmed = trim_spaces(raw_rest);
    let raw_items = if trimmed.is_empty() || trimmed.starts_with('#') {
        let mut items = Vec::new();
        while *i < lines.len() {
            let line = lines[*i];
            if is_blank(line) {
                *i += 1;
                continue;
            }
            let ind = indent_of(line);
            let line_trimmed = trim_spaces(line);
            if line_trimmed.starts_with('#') {
                if ind > key_indent {
                    *i += 1;
                    continue;
                }
                break;
            }
            if ind >= key_indent
                && let Some(after_dash) = line_trimmed.strip_prefix('-')
                && (after_dash.is_empty() || after_dash.starts_with([' ', '\t']))
            {
                let item_raw = trim_spaces(after_dash);
                if !item_raw.is_empty() && !item_raw.starts_with('#') {
                    let item = unquote_yaml_scalar(item_raw)
                        .map_err(|e| format!("`allowed-tools`: {e}"))?;
                    items.push(item);
                }
                *i += 1;
                continue;
            }
            break;
        }
        items
    } else if trimmed.starts_with('[') {
        let raw_elems =
            split_flow_items(trimmed, ']').map_err(|e| format!("`allowed-tools`: {e}"))?;
        let mut items = Vec::new();
        for elem in raw_elems {
            let elem = trim_spaces(elem);
            if elem.is_empty() {
                continue;
            }
            items.push(unquote_yaml_scalar(elem).map_err(|e| format!("`allowed-tools`: {e}"))?);
        }
        items
    } else {
        let scalar = read_scalar_value(raw_rest, lines, i, key_indent)
            .map_err(|e| format!("`allowed-tools`: {e}"))?;
        if scalar.contains(is_break) {
            return Err("`allowed-tools` entries must not contain line breaks".into());
        }
        split_tool_scalar(&scalar)
    };

    let mut tools = Vec::new();
    for item in raw_items {
        let tool = trim_spaces(&item);
        if tool.is_empty() {
            continue;
        }
        if tool.contains(is_break) || tool.chars().count() > MAX_ALLOWED_TOOL {
            return Err(format!(
                "`allowed-tools` entries must be one line of 1 to {MAX_ALLOWED_TOOL} characters"
            ));
        }
        let owned = tool.to_owned();
        if !tools.contains(&owned) {
            if tools.len() >= MAX_ALLOWED_TOOLS {
                return Err(format!(
                    "`allowed-tools` may have at most {MAX_ALLOWED_TOOLS} entries"
                ));
            }
            tools.push(owned);
        }
    }
    Ok(tools)
}

fn insert_metadata(
    map: &mut BTreeMap<String, String>,
    key: &str,
    value: String,
) -> Result<(), String> {
    let key = trim_spaces(key);
    if key.is_empty() || key.chars().count() > MAX_METADATA_VALUE || key.contains(is_break) {
        return Err(format!(
            "`metadata` keys must be one line of 1 to {MAX_METADATA_VALUE} characters"
        ));
    }
    if value.chars().count() > MAX_METADATA_VALUE || value.contains(is_break) {
        return Err(format!(
            "`metadata` values must be one line of at most {MAX_METADATA_VALUE} characters"
        ));
    }
    if !map.contains_key(key) && map.len() >= MAX_METADATA_ENTRIES {
        return Err(format!(
            "`metadata` may have at most {MAX_METADATA_ENTRIES} entries"
        ));
    }
    map.insert(key.to_owned(), value);
    Ok(())
}

fn parse_metadata(
    raw_rest: &str,
    lines: &[&str],
    i: &mut usize,
    key_indent: usize,
) -> Result<BTreeMap<String, String>, String> {
    let mut map = BTreeMap::new();
    let trimmed = trim_spaces(raw_rest);
    if trimmed.starts_with('{') {
        let raw_entries = split_flow_items(trimmed, '}').map_err(|e| format!("`metadata`: {e}"))?;
        for raw in raw_entries {
            let entry = trim_spaces(raw);
            if entry.is_empty() {
                continue;
            }
            let Some((k, v_rest)) =
                split_mapping_line(entry).map_err(|e| format!("`metadata`: {e}"))?
            else {
                return Err("`metadata` entries must be `key: value` pairs".into());
            };
            let value = unquote_yaml_scalar(v_rest).map_err(|e| format!("`metadata.{k}`: {e}"))?;
            insert_metadata(&mut map, &k, value)?;
        }
        return Ok(map);
    }
    if !trimmed.is_empty() && !trimmed.starts_with('#') {
        return Err("`metadata` must be a key-value map".into());
    }

    let mut map_indent: Option<usize> = None;
    while *i < lines.len() {
        let line = lines[*i];
        if is_blank(line) {
            *i += 1;
            continue;
        }
        let ind = indent_of(line);
        if ind <= key_indent {
            break;
        }
        let line_trimmed = trim_spaces(line);
        if line_trimmed.starts_with('#') {
            *i += 1;
            continue;
        }
        let expected = *map_indent.get_or_insert(ind);
        if ind > expected {
            *i += 1;
            continue;
        }
        if ind < expected {
            return Err("inconsistent indentation in `metadata`".into());
        }
        *i += 1;
        let Some((k, v_rest)) =
            split_mapping_line(line_trimmed).map_err(|e| format!("`metadata`: {e}"))?
        else {
            return Err("`metadata` entries must be `key: value` pairs".into());
        };
        let value =
            read_scalar_value(v_rest, lines, i, ind).map_err(|e| format!("`metadata.{k}`: {e}"))?;
        insert_metadata(&mut map, &k, value)?;
    }
    Ok(map)
}

fn parse_string_sequence(
    field: &str,
    raw_rest: &str,
    lines: &[&str],
    i: &mut usize,
    key_indent: usize,
    allow_block: bool,
) -> Result<Vec<String>, String> {
    let trimmed = trim_spaces(raw_rest);
    if trimmed.is_empty() || trimmed.starts_with('#') {
        if !allow_block {
            return Err(format!("`{field}` must be a list"));
        }
        let mut items = Vec::new();
        while *i < lines.len() {
            let line = lines[*i];
            if is_blank(line) {
                *i += 1;
                continue;
            }
            let ind = indent_of(line);
            let line_trimmed = trim_spaces(line);
            if line_trimmed.starts_with('#') {
                if ind > key_indent {
                    *i += 1;
                    continue;
                }
                break;
            }
            if ind >= key_indent
                && let Some(after_dash) = line_trimmed.strip_prefix('-')
                && (after_dash.is_empty() || after_dash.starts_with([' ', '\t']))
            {
                let item_raw = trim_spaces(after_dash);
                if item_raw.is_empty() || item_raw.starts_with('#') {
                    return Err(format!("`{field}` entries must not be empty"));
                }
                let item = unquote_yaml_scalar(item_raw).map_err(|e| format!("`{field}`: {e}"))?;
                items.push(item);
                *i += 1;
                continue;
            }
            break;
        }
        Ok(items)
    } else if trimmed.starts_with('[') {
        let raw_elems = split_flow_items(trimmed, ']').map_err(|e| format!("`{field}`: {e}"))?;
        if raw_elems.len() == 1 && trim_spaces(raw_elems[0]).is_empty() {
            return Ok(Vec::new());
        }
        let mut items = Vec::new();
        for (idx, elem) in raw_elems.iter().enumerate() {
            let elem = trim_spaces(elem);
            if elem.is_empty() {
                if idx + 1 == raw_elems.len() {
                    continue;
                }
                return Err(format!("`{field}` entries must not be empty"));
            }
            items.push(unquote_yaml_scalar(elem).map_err(|e| format!("`{field}`: {e}"))?);
        }
        Ok(items)
    } else {
        let scalar = if allow_block {
            read_scalar_value(raw_rest, lines, i, key_indent)
                .map_err(|e| format!("`{field}`: {e}"))?
        } else {
            unquote_yaml_scalar(raw_rest).map_err(|e| format!("`{field}`: {e}"))?
        };
        Ok(vec![scalar])
    }
}

fn validate_required_bin(bin: &str) -> Result<(), String> {
    if bin.is_empty()
        || bin.trim().is_empty()
        || bin.chars().count() > MAX_REQUIRED_BIN
        || bin.contains(is_break)
        || bin.contains('/')
        || bin.contains('\\')
        || bin.contains("..")
        || bin == "."
    {
        return Err(format!(
            "`requires.bins` entries must be 1 to {MAX_REQUIRED_BIN} characters without control characters, `/`, `\\`, or `..`"
        ));
    }
    Ok(())
}

fn validate_required_connector(conn: &str) -> Result<(), String> {
    if conn.is_empty()
        || conn.trim().is_empty()
        || conn.chars().count() > MAX_REQUIRED_CONNECTOR
        || conn.contains(is_break)
    {
        return Err(format!(
            "`requires.connectors` entries must be one line of 1 to {MAX_REQUIRED_CONNECTOR} characters"
        ));
    }
    Ok(())
}

fn collect_bounded_list(
    raw_items: Vec<String>,
    field: &str,
    max_entries: usize,
    validate: impl Fn(&str) -> Result<(), String>,
) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for item in raw_items {
        validate(&item)?;
        if !out.contains(&item) {
            if out.len() >= max_entries {
                return Err(format!("`{field}` may have at most {max_entries} entries"));
            }
            out.push(item);
        }
    }
    Ok(out)
}

fn parse_requires(
    raw_rest: &str,
    lines: &[&str],
    i: &mut usize,
    key_indent: usize,
) -> Result<SkillRequires, String> {
    let mut requires = SkillRequires::default();
    let trimmed = trim_spaces(raw_rest);
    if trimmed.starts_with('{') {
        let raw_entries = split_flow_items(trimmed, '}').map_err(|e| format!("`requires`: {e}"))?;
        for raw in raw_entries {
            let entry = trim_spaces(raw);
            if entry.is_empty() {
                continue;
            }
            let Some((k, v_rest)) =
                split_mapping_line(entry).map_err(|e| format!("`requires`: {e}"))?
            else {
                return Err("`requires` entries must be `key: value` pairs".into());
            };
            match k.as_str() {
                "bins" => {
                    let raw_items = parse_string_sequence(
                        "requires.bins",
                        v_rest,
                        lines,
                        i,
                        key_indent,
                        false,
                    )?;
                    requires.bins = collect_bounded_list(
                        raw_items,
                        "requires.bins",
                        MAX_REQUIRED_BINS,
                        validate_required_bin,
                    )?;
                }
                "connectors" => {
                    let raw_items = parse_string_sequence(
                        "requires.connectors",
                        v_rest,
                        lines,
                        i,
                        key_indent,
                        false,
                    )?;
                    requires.connectors = collect_bounded_list(
                        raw_items,
                        "requires.connectors",
                        MAX_REQUIRED_CONNECTORS,
                        validate_required_connector,
                    )?;
                }
                _ => {}
            }
        }
        return Ok(requires);
    }
    if !trimmed.is_empty() && !trimmed.starts_with('#') {
        return Err("`requires` must be a mapping with `bins` and/or `connectors`".into());
    }

    let mut map_indent: Option<usize> = None;
    while *i < lines.len() {
        let line = lines[*i];
        if is_blank(line) {
            *i += 1;
            continue;
        }
        let ind = indent_of(line);
        if ind <= key_indent {
            break;
        }
        let line_trimmed = trim_spaces(line);
        if line_trimmed.starts_with('#') {
            *i += 1;
            continue;
        }
        let expected = *map_indent.get_or_insert(ind);
        if ind > expected {
            *i += 1;
            continue;
        }
        if ind < expected {
            return Err("inconsistent indentation in `requires`".into());
        }
        *i += 1;
        let Some((k, v_rest)) =
            split_mapping_line(line_trimmed).map_err(|e| format!("`requires`: {e}"))?
        else {
            return Err("`requires` entries must be `key: value` pairs".into());
        };
        match k.as_str() {
            "bins" => {
                let raw_items =
                    parse_string_sequence("requires.bins", v_rest, lines, i, ind, true)?;
                requires.bins = collect_bounded_list(
                    raw_items,
                    "requires.bins",
                    MAX_REQUIRED_BINS,
                    validate_required_bin,
                )?;
            }
            "connectors" => {
                let raw_items =
                    parse_string_sequence("requires.connectors", v_rest, lines, i, ind, true)?;
                requires.connectors = collect_bounded_list(
                    raw_items,
                    "requires.connectors",
                    MAX_REQUIRED_CONNECTORS,
                    validate_required_connector,
                )?;
            }
            _ => {
                *i = block_line_end(lines, *i, ind);
            }
        }
    }
    Ok(requires)
}

fn parse_triggers(
    raw_rest: &str,
    lines: &[&str],
    i: &mut usize,
    key_indent: usize,
) -> Result<Vec<String>, String> {
    let raw_items = parse_string_sequence("triggers", raw_rest, lines, i, key_indent, true)?;
    collect_bounded_list(raw_items, "triggers", MAX_TRIGGERS, |trigger| {
        if trigger.trim().is_empty()
            || trigger.chars().count() > MAX_TRIGGER
            || trigger.contains(is_break)
        {
            return Err(format!(
                "`triggers` entries must be one line of 1 to {MAX_TRIGGER} characters"
            ));
        }
        Ok(())
    })
}

fn parse_max_tokens(
    raw_rest: &str,
    lines: &[&str],
    i: &mut usize,
    key_indent: usize,
) -> Result<usize, String> {
    let scalar = read_scalar_value(raw_rest, lines, i, key_indent)
        .map_err(|e| format!("`max_tokens`: {e}"))?;
    let trimmed = trim_spaces(&scalar);
    let value = trimmed
        .parse::<usize>()
        .map_err(|_| format!("`max_tokens` must be an integer from 1 to {MAX_SKILL_TOKENS}"))?;
    if value == 0 || value > MAX_SKILL_TOKENS {
        return Err(format!(
            "`max_tokens` must be an integer from 1 to {MAX_SKILL_TOKENS}"
        ));
    }
    Ok(value)
}

/// Tracks CommonMark fenced code blocks (`` ``` `` or `~~~`, 3+ characters) in a single O(N) pass.
#[derive(Clone, Copy, Debug)]
struct FenceState {
    open: Option<(u8, usize)>,
}

impl FenceState {
    fn new() -> Self {
        Self { open: None }
    }

    /// Advances over one raw line (which may end in `\n` or `\r\n`).
    /// Returns `true` when the line belongs to a fenced code block (including fence lines).
    fn step(&mut self, line: &str) -> bool {
        let content = line.strip_suffix('\n').unwrap_or(line);
        let content = content.strip_suffix('\r').unwrap_or(content);
        let leading_spaces = content.bytes().take_while(|&b| b == b' ').count();
        if let Some((fence_ch, fence_len)) = self.open {
            if leading_spaces <= 3 {
                let rest = &content[leading_spaces..];
                let count = rest.bytes().take_while(|&b| b == fence_ch).count();
                if count >= fence_len && rest[count..].bytes().all(|b| b == b' ' || b == b'\t') {
                    self.open = None;
                }
            }
            return true;
        }
        if leading_spaces <= 3 {
            let rest = &content[leading_spaces..];
            if let Some(&ch @ (b'`' | b'~')) = rest.as_bytes().first() {
                let count = rest.bytes().take_while(|&b| b == ch).count();
                if count >= 3 {
                    let info = &rest[count..];
                    if ch == b'~' || !info.as_bytes().contains(&b'`') {
                        self.open = Some((ch, count));
                        return true;
                    }
                }
            }
        }
        false
    }
}

fn check_template_var_name(name: &str) -> Result<(), String> {
    let bytes = name.as_bytes();
    let ok = (1..=MAX_TEMPLATE_VAR_NAME).contains(&bytes.len())
        && (bytes[0].is_ascii_alphabetic() || bytes[0] == b'_')
        && bytes
            .iter()
            .all(|&b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if ok {
        Ok(())
    } else {
        Err(format!(
            "invalid template variable name `{name}` (must start with a letter or `_` and use 1 to {MAX_TEMPLATE_VAR_NAME} of a-z, A-Z, 0-9, `_`, `-`)"
        ))
    }
}

/// Finds the byte offset of the matching `}}` starting at `from` (immediately after `{{`),
/// ignoring `}}` inside single- or double-quoted strings.
fn find_placeholder_end(line: &str, from: usize) -> Option<usize> {
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;
    let mut chars = line[from..].char_indices();
    while let Some((rel, c)) = chars.next() {
        let idx = from + rel;
        if in_double {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_double = false;
            }
            continue;
        }
        if in_single {
            if c == '\'' {
                if line[idx + 1..].starts_with('\'') {
                    chars.next();
                } else {
                    in_single = false;
                }
            }
            continue;
        }
        match c {
            '"' => in_double = true,
            '\'' => in_single = true,
            '}' if line[idx..].starts_with("}}") => return Some(idx),
            _ => {}
        }
    }
    None
}

fn parse_placeholder_spec(raw: &str) -> Result<TemplateVar, String> {
    let inner = raw.trim();
    if inner.is_empty() {
        return Err("empty template placeholder `{{}}`".into());
    }
    let Some((name_part, filter_part)) = inner.split_once('|') else {
        check_template_var_name(inner)?;
        return Ok(TemplateVar {
            name: inner.to_owned(),
            kind: TemplateVarKind::Text,
        });
    };
    let name = name_part.trim();
    check_template_var_name(name)?;
    let filter = filter_part.trim();
    if filter == "number" {
        return Ok(TemplateVar {
            name: name.to_owned(),
            kind: TemplateVarKind::Number,
        });
    }
    if let Some(after_default) = filter.strip_prefix("default")
        && let Some(val_raw) = after_default.trim_start().strip_prefix('=')
    {
        let val_raw = val_raw.trim();
        let value = if val_raw.starts_with('"') {
            serde_json::from_str::<String>(val_raw)
                .map_err(|e| format!("invalid default string for `{name}`: {e}"))?
        } else if val_raw.starts_with('\'') {
            parse_single_quoted(val_raw)
                .map_err(|e| format!("invalid default string for `{name}`: {e}"))?
        } else {
            return Err(format!(
                "`default` value for `{name}` must be a quoted string"
            ));
        };
        if value.len() > MAX_TEMPLATE_VALUE {
            return Err(format!(
                "default value for `{name}` exceeds maximum length of {MAX_TEMPLATE_VALUE} bytes"
            ));
        }
        return Ok(TemplateVar {
            name: name.to_owned(),
            kind: TemplateVarKind::Default { value },
        });
    }
    if let Some(after_select) = filter.strip_prefix("select")
        && let Some(after_colon) = after_select.trim_start().strip_prefix(':')
        && let Some(after_opts) = after_colon.trim_start().strip_prefix("options")
        && let Some(arr_raw) = after_opts.trim_start().strip_prefix('=')
    {
        let arr_raw = arr_raw.trim();
        let options: Vec<String> = serde_json::from_str(arr_raw)
            .map_err(|e| format!("invalid select options for `{name}`: {e}"))?;
        if options.is_empty() {
            return Err(format!(
                "`select` options for `{name}` must contain at least one option"
            ));
        }
        if options.len() > MAX_TEMPLATE_SELECT_OPTIONS {
            return Err(format!(
                "`select` options for `{name}` may have at most {MAX_TEMPLATE_SELECT_OPTIONS} entries"
            ));
        }
        for opt in &options {
            if opt.len() > MAX_TEMPLATE_VALUE {
                return Err(format!(
                    "`select` option for `{name}` exceeds maximum length of {MAX_TEMPLATE_VALUE} bytes"
                ));
            }
        }
        return Ok(TemplateVar {
            name: name.to_owned(),
            kind: TemplateVarKind::Select { options },
        });
    }
    Err(format!(
        "unsupported template filter `{filter}` for `{name}`"
    ))
}

/// Extracts typed variables (`{{name}}`, `{{name | default="x"}}`,
/// `{{name | select:options=["a","b"]}}`, `{{name | number}}`) from `template`, ignoring
/// CommonMark fenced code blocks (`` ``` `` and `~~~`). Pure Rust: zero shell/FS/network I/O.
pub fn parse_template_vars(template: &str) -> Result<Vec<TemplateVar>, String> {
    let mut vars: Vec<TemplateVar> = Vec::new();
    let mut fence = FenceState::new();
    for line in template.split_inclusive('\n') {
        if fence.step(line) {
            continue;
        }
        let mut cursor = 0;
        while let Some(rel) = line[cursor..].find("{{") {
            let start = cursor + rel + 2;
            let Some(end) = find_placeholder_end(line, start) else {
                return Err("unterminated template placeholder `{{`".into());
            };
            let var = parse_placeholder_spec(&line[start..end])?;
            if let Some(existing) = vars.iter_mut().find(|v| v.name == var.name) {
                match (&existing.kind, &var.kind) {
                    (TemplateVarKind::Text, _) => existing.kind = var.kind,
                    (_, TemplateVarKind::Text) => {}
                    (a, b) if a == b => {}
                    _ => {
                        return Err(format!(
                            "conflicting template definitions for variable `{}`",
                            var.name
                        ));
                    }
                }
            } else {
                if vars.len() >= MAX_TEMPLATE_VARS {
                    return Err(format!(
                        "template may define at most {MAX_TEMPLATE_VARS} distinct variables"
                    ));
                }
                vars.push(var);
            }
            cursor = end + 2;
        }
    }
    Ok(vars)
}

fn push_bounded(out: &mut String, chunk: &str) -> Result<(), String> {
    if out
        .len()
        .checked_add(chunk.len())
        .is_none_or(|n| n > MAX_TEMPLATE_OUTPUT)
    {
        return Err(format!(
            "rendered template exceeds maximum length of {MAX_TEMPLATE_OUTPUT} bytes"
        ));
    }
    out.push_str(chunk);
    Ok(())
}

/// Renders `template` in a single pass with `values`.
///
/// - Ignores `{{...}}` inside CommonMark fenced code blocks (`` ``` `` and `~~~`).
/// - Caps every variable value at `MAX_TEMPLATE_VALUE` (20 KiB) and total output at
///   `MAX_TEMPLATE_OUTPUT` (256 KiB).
/// - Validates `number` as finite `f64` (rejecting `NaN`/`inf`) and `select` membership strictly.
/// - Never recursively re-expands `{{...}}` inside supplied values.
pub fn render_template(
    template: &str,
    values: &BTreeMap<String, String>,
) -> Result<String, String> {
    for (k, v) in values {
        if v.len() > MAX_TEMPLATE_VALUE {
            return Err(format!(
                "template variable `{k}` exceeds maximum length of {MAX_TEMPLATE_VALUE} bytes"
            ));
        }
    }
    let vars = parse_template_vars(template)?;
    let mut resolved: BTreeMap<String, String> = BTreeMap::new();
    for var in vars {
        let value = match var.kind {
            TemplateVarKind::Text => values
                .get(&var.name)
                .ok_or_else(|| format!("missing required template variable `{}`", var.name))?
                .clone(),
            TemplateVarKind::Default { value: default } => {
                values.get(&var.name).cloned().unwrap_or(default)
            }
            TemplateVarKind::Select { options } => {
                let raw = values
                    .get(&var.name)
                    .ok_or_else(|| format!("missing required template variable `{}`", var.name))?;
                if !options.iter().any(|opt| opt == raw) {
                    return Err(format!(
                        "template variable `{}` must be one of: {}",
                        var.name,
                        options.join(", ")
                    ));
                }
                raw.clone()
            }
            TemplateVarKind::Number => {
                let raw = values
                    .get(&var.name)
                    .ok_or_else(|| format!("missing required template variable `{}`", var.name))?;
                if raw.contains(is_break) {
                    return Err(format!(
                        "template variable `{}` must be a finite number",
                        var.name
                    ));
                }
                let trimmed = raw.trim();
                let parsed = trimmed.parse::<f64>().map_err(|_| {
                    format!("template variable `{}` must be a finite number", var.name)
                })?;
                if !parsed.is_finite() {
                    return Err(format!(
                        "template variable `{}` must be a finite number",
                        var.name
                    ));
                }
                trimmed.to_owned()
            }
        };
        resolved.insert(var.name, value);
    }

    let mut out = String::with_capacity(template.len().min(MAX_TEMPLATE_OUTPUT));
    let mut fence = FenceState::new();
    for line in template.split_inclusive('\n') {
        if fence.step(line) {
            push_bounded(&mut out, line)?;
            continue;
        }
        let mut cursor = 0;
        while let Some(rel) = line[cursor..].find("{{") {
            let open = cursor + rel;
            push_bounded(&mut out, &line[cursor..open])?;
            let start = open + 2;
            let end = find_placeholder_end(line, start)
                .ok_or_else(|| "unterminated template placeholder `{{`".to_owned())?;
            let inner = line[start..end].trim();
            let name = inner.split_once('|').map_or(inner, |(n, _)| n).trim();
            let val = resolved
                .get(name)
                .ok_or_else(|| format!("unresolved template variable `{name}`"))?;
            push_bounded(&mut out, val)?;
            cursor = end + 2;
        }
        push_bounded(&mut out, &line[cursor..])?;
    }
    Ok(out)
}

/// A control character, or a line or paragraph separator: nothing that could pass for another line.
fn is_break(c: char) -> bool {
    c.is_control() || c == '\u{2028}' || c == '\u{2029}'
}

/// The rule for the `author` of a skill, a workplace or a catalog entry, whichever way it comes
/// in: one line of 1 to `MAX_AUTHOR` characters. It is shown marked as not checked.
pub fn check_author(author: &str) -> Result<(), String> {
    if author.trim().is_empty() || author.chars().count() > MAX_AUTHOR || author.contains(is_break)
    {
        return Err(format!(
            "`author` must be one line of 1 to {MAX_AUTHOR} characters"
        ));
    }
    Ok(())
}

pub fn check_name(name: &str) -> Result<(), String> {
    let ok = (1..=64).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if ok {
        Ok(())
    } else {
        Err("a skill's `name` must be 1 to 64 characters of a-z, 0-9 and -".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_front_matter_gives_name_and_description() {
        for line_break in ["\r", "\u{2028}", "\u{b}"] {
            let text = format!("---\nname: a\ndescription: b{line_break}- c (x): d\n---\n");
            assert!(parse(&text).is_err(), "{line_break:?}");
        }
        let text = "---\nname: pdf-forms\ndescription: \"Fill in PDF forms: use for any .pdf with fields.\"\nlicense: MIT\n---\n# How\nname: not-this\n";
        assert_eq!(
            parse(text),
            Ok(Skill {
                name: "pdf-forms".into(),
                description: "Fill in PDF forms: use for any .pdf with fields.".into(),
                author: None,
                license: Some("MIT".into()),
                ..Default::default()
            })
        );
        assert_eq!(
            parse("---\r\nname: a\r\ndescription: b\r\n---\r\n")
                .unwrap()
                .name,
            "a"
        );
    }

    #[test]
    fn an_author_is_one_short_line_and_is_optional() {
        let with = |author: &str| format!("---\nname: a\ndescription: b\nauthor: {author}\n---\n");
        assert_eq!(
            parse(&with("Ada L.")).unwrap().author.as_deref(),
            Some("Ada L.")
        );
        assert_eq!(
            parse(&with("\"Ada, Bo\"")).unwrap().author.as_deref(),
            Some("Ada, Bo")
        );
        assert_eq!(
            parse("---\nname: a\ndescription: b\n---\n").unwrap().author,
            None
        );
        let long = "x".repeat(MAX_AUTHOR);
        assert!(parse(&with(&long)).is_ok());
        for bad in [
            String::new(),
            long + "x",
            "Ada\rBo".into(),
            "Ada\u{2028}Bo".into(),
        ] {
            assert!(
                parse(&with(&bad)).unwrap_err().contains("author"),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn a_skill_file_without_what_is_needed_is_refused() {
        for (text, why) in [
            ("# Just text", "start with"),
            ("---\nname: a\ndescription: b\n", "closing"),
            ("---\ndescription: b\n---\n", "no `name`"),
            ("---\nname: a\n---\n", "no `description`"),
            ("---\nname: ../up\ndescription: b\n---\n", "a-z"),
            ("---\nname: Has Space\ndescription: b\n---\n", "a-z"),
            ("---\nname: a\ndescription:\n---\n", "1 to"),
        ] {
            let error = parse(text).unwrap_err();
            assert!(error.contains(why), "{text:?}: {error}");
        }
        let long = format!(
            "---\nname: a\ndescription: {}\n---\n",
            "x".repeat(MAX_DESCRIPTION + 1)
        );
        assert!(parse(&long).is_err());
    }

    #[test]
    fn folded_block_scalars_produce_single_line_descriptions() {
        let clip = "\
---
name: pdf-forms
description: >
  Fill in PDF forms.
  Use for any .pdf with fields.

author: Ada L.
---
Body.
";
        let skill = parse(clip).unwrap();
        assert_eq!(
            skill.description,
            "Fill in PDF forms. Use for any .pdf with fields."
        );
        assert_eq!(skill.author.as_deref(), Some("Ada L."));

        let strip = "\
---
name: pdf-forms
description: >- # fold and strip
  First sentence
  continues here
  and ends cleanly.
---
";
        assert_eq!(
            parse(strip).unwrap().description,
            "First sentence continues here and ends cleanly."
        );

        let explicit = "\
---
name: pdf-forms
description: >-2
  Explicit indent
  folds cleanly.
---
";
        assert_eq!(
            parse(explicit).unwrap().description,
            "Explicit indent folds cleanly."
        );

        // Paragraph breaks inside a folded description preserve `\n` and are rejected by `is_break`.
        let two_paragraphs = "\
---
name: pdf-forms
description: >-
  First paragraph.

  Second paragraph.
---
";
        assert!(parse(two_paragraphs).is_err());
    }

    #[test]
    fn literal_block_scalars_preserve_breaks_and_enforce_single_line() {
        let single_line = "\
---
name: literal-ok
description: |-
  One single literal line.
---
";
        assert_eq!(
            parse(single_line).unwrap().description,
            "One single literal line."
        );

        let multi_line = "\
---
name: literal-bad
description: |-
  Line one
  Line two
---
";
        assert!(parse(multi_line).is_err());

        // Direct chomping checks for literal and folded block scalars.
        assert_eq!(
            render_block_scalar(parse_block_header("|").unwrap(), &["  a", "  b", ""], 0),
            "a\nb\n"
        );
        assert_eq!(
            render_block_scalar(parse_block_header("|-").unwrap(), &["  a", "  b", ""], 0),
            "a\nb"
        );
        assert_eq!(
            render_block_scalar(parse_block_header("|+").unwrap(), &["  a", "  b", ""], 0),
            "a\nb\n\n"
        );
        assert_eq!(
            render_block_scalar(parse_block_header(">+").unwrap(), &["  a", "  b", ""], 0),
            "a b\n\n"
        );
        assert_eq!(
            render_block_scalar(parse_block_header(">-").unwrap(), &["  p1", "", "  p2"], 0),
            "p1\np2"
        );
        assert_eq!(
            render_block_scalar(
                parse_block_header("|-2").unwrap(),
                &["    keep-two", "  normal"],
                0
            ),
            "  keep-two\nnormal"
        );
    }

    #[test]
    fn quoted_scalars_unescape_and_preserve_interior_quotes() {
        let double = "\
---
name: quotes
description: \"Say \\\"hello\\\" \\\\ use /path\\/x\" # trailing comment
author: \"Ada \\\"Lovelace\\\"\"
---
";
        let skill = parse(double).unwrap();
        assert_eq!(skill.description, "Say \"hello\" \\ use /path/x");
        assert_eq!(skill.author.as_deref(), Some("Ada \"Lovelace\""));

        let single = r#"---
name: single-quotes
description: 'It''s a "literal" \n string with # hash' # comment
author: 'O''Brien'
---
"#;
        let skill = parse(single).unwrap();
        assert_eq!(
            skill.description,
            r#"It's a "literal" \n string with # hash"#
        );
        assert_eq!(skill.author.as_deref(), Some("O'Brien"));

        // Single-pair unquoting keeps interior double quotes inside single quotes.
        let nested = "---\nname: nested\ndescription: '\"quoted\"'\n---\n";
        assert_eq!(parse(nested).unwrap().description, "\"quoted\"");

        // Escaped control/newline characters inside double quotes are caught by `is_break`.
        for injected in [
            "---\nname: a\ndescription: \"line1\\nline2\"\n---\n",
            "---\nname: a\ndescription: \"line1\\rline2\"\n---\n",
            "---\nname: a\ndescription: \"line1\\u2028line2\"\n---\n",
            "---\nname: a\ndescription: ok\nauthor: \"Ada\\nEvil\"\n---\n",
        ] {
            assert!(parse(injected).is_err(), "{injected:?}");
        }
    }

    #[test]
    fn inline_comments_do_not_truncate_url_fragments() {
        let text = "\
---
# Top comment
name: url-skill # comment on name

description: See https://example.com/docs#section-2 for details # trailing note
license: Apache-2.0 # SPDX id
---
";
        let skill = parse(text).unwrap();
        assert_eq!(skill.name, "url-skill");
        assert_eq!(
            skill.description,
            "See https://example.com/docs#section-2 for details"
        );
        assert_eq!(skill.license.as_deref(), Some("Apache-2.0"));
    }

    #[test]
    fn agent_skills_optional_metadata_fields_parse_all_formats() {
        // Space-separated allowed-tools + nested metadata map + license + folded compatibility.
        let space_tools = "\
---
name: full-skill
description: >-
  Full Agent Skills front matter example.
author: Ada L.
license: MIT
compatibility: >
  Requires git and jq
  on macOS or Linux.
allowed-tools: Read Grep Glob Read
metadata:
  # Nested comment
  version: \"1.2.0\"
  homepage: https://example.com/skill#readme
  notes: >-
    Maintained by
    the core team
---
";
        let skill = parse(space_tools).unwrap();
        assert_eq!(skill.license.as_deref(), Some("MIT"));
        assert_eq!(
            skill.compatibility.as_deref(),
            Some("Requires git and jq on macOS or Linux.")
        );
        assert_eq!(skill.allowed_tools, ["Read", "Grep", "Glob"]);
        assert_eq!(
            skill.metadata,
            BTreeMap::from([
                (
                    "homepage".to_owned(),
                    "https://example.com/skill#readme".to_owned()
                ),
                ("notes".to_owned(), "Maintained by the core team".to_owned()),
                ("version".to_owned(), "1.2.0".to_owned()),
            ])
        );

        // Inline flow list allowed-tools.
        let flow_tools = "\
---
name: flow-tools
description: Uses inline flow list.
allowed-tools: [Read, \"Bash(git:*)\", 'Write', Read] # deduped
---
";
        assert_eq!(
            parse(flow_tools).unwrap().allowed_tools,
            ["Read", "Bash(git:*)", "Write"]
        );

        // Indented YAML block sequence allowed_tools (underscore alias).
        let block_tools = "\
---
name: block-tools
description: Uses block sequence.
allowed_tools:
  # tools list
  - Read
  - \"Bash(git status)\" # scoped bash
  - Write
---
";
        assert_eq!(
            parse(block_tools).unwrap().allowed_tools,
            ["Read", "Bash(git status)", "Write"]
        );

        // Zero-indent YAML block sequence under allowed-tools and inline flow metadata map.
        let zero_indent = "\
---
name: zero-indent
description: Compact YAML forms.
allowed-tools:
- Read
- Write
metadata: { version: \"2.0\", env: \"prod\" } # inline map
---
";
        let skill = parse(zero_indent).unwrap();
        assert_eq!(skill.allowed_tools, ["Read", "Write"]);
        assert_eq!(
            skill.metadata,
            BTreeMap::from([
                ("env".to_owned(), "prod".to_owned()),
                ("version".to_owned(), "2.0".to_owned())
            ])
        );

        // Nested keys under unknown sections must not clobber top-level fields.
        let nested_unknown = "\
---
name: real-name
description: Real description.
extra:
  name: spoofed-name
  description: spoofed-description
---
";
        let skill = parse(nested_unknown).unwrap();
        assert_eq!(skill.name, "real-name");
        assert_eq!(skill.description, "Real description.");

        // Bounds and control-character checks on optional fields.
        let too_long_license = format!(
            "---\nname: a\ndescription: b\nlicense: {}\n---\n",
            "x".repeat(MAX_LICENSE + 1)
        );
        assert!(parse(&too_long_license).is_err());

        let too_long_compat = format!(
            "---\nname: a\ndescription: b\ncompatibility: {}\n---\n",
            "x".repeat(MAX_COMPATIBILITY + 1)
        );
        assert!(parse(&too_long_compat).is_err());

        assert!(
            parse("---\nname: a\ndescription: b\nallowed-tools: [\"Read\\nEvil\"]\n---\n").is_err()
        );
        assert!(
            parse("---\nname: a\ndescription: b\nmetadata:\n  k: \"bad\\nval\"\n---\n").is_err()
        );

        // CRLF with folded multi-line description.
        let crlf_folded =
            "---\r\nname: crlf\r\ndescription: >\r\n  Line one\r\n  line two\r\n---\r\n";
        assert_eq!(parse(crlf_folded).unwrap().description, "Line one line two");
    }

    #[test]
    fn json_serialization_omits_empty_optional_fields() {
        let minimal = parse("---\nname: simple\ndescription: Minimal skill.\n---\n").unwrap();
        let json = serde_json::to_value(&minimal).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "name": "simple",
                "description": "Minimal skill."
            })
        );
        // Back-compatibility: old JSON without the new fields still deserializes cleanly.
        let decoded: Skill = serde_json::from_value(json).unwrap();
        assert_eq!(decoded, minimal);

        let rich = parse(
            "---\nname: rich\ndescription: Rich skill.\nlicense: MIT\nallowed-tools: [Read]\nmetadata:\n  v: \"1\"\n---\n",
        )
        .unwrap();
        let rich_json = serde_json::to_value(&rich).unwrap();
        assert_eq!(
            rich_json,
            serde_json::json!({
                "name": "rich",
                "description": "Rich skill.",
                "license": "MIT",
                "allowed_tools": ["Read"],
                "metadata": {"v": "1"}
            })
        );
    }

    #[test]
    fn unquoting_preserves_trailing_and_mismatched_quotes() {
        let skill =
            parse("---\nname: quote-test\ndescription: Use 'foo'\nauthor: O'Brien'\n---\nBody\n")
                .unwrap();
        assert_eq!(skill.description, "Use 'foo'");
        assert_eq!(skill.author.as_deref(), Some("O'Brien'"));

        // A quote left open is refused instead of being silently stripped.
        assert!(parse("---\nname: quote-test\ndescription: \"foo'\n---\nBody\n").is_err());
        assert!(
            parse("---\nname: quote-test\ndescription: ok\nauthor: 'bar\"\n---\nBody\n").is_err()
        );

        let matched = parse(
            "---\nname: 'quote-test'\ndescription: \"Use 'foo'\"\nauthor: 'O''Brien'\n---\nBody\n",
        )
        .unwrap();
        assert_eq!(matched.name, "quote-test");
        assert_eq!(matched.description, "Use 'foo'");
        assert_eq!(matched.author.as_deref(), Some("O'Brien"));
    }

    #[test]
    fn requires_triggers_and_max_tokens_parse_block_and_inline_formats() {
        let block = "\
---
name: deploy-app
description: Deploy a service cleanly.
requires:
  bins:
    - git
    - jq
    - git
  connectors:
    - github
    - slack
triggers:
  - deploy
  - release build
max-tokens: 2048
---
";
        let skill = parse(block).unwrap();
        assert_eq!(skill.requires.bins, ["git", "jq"]);
        assert_eq!(skill.requires.connectors, ["github", "slack"]);
        assert_eq!(skill.triggers, ["deploy", "release build"]);
        assert_eq!(skill.max_tokens, Some(2048));

        let inline = "\
---
name: deploy-inline
description: Inline syntax check.
requires: { bins: [\"rg\", 'fd'], connectors: [linear, github] }
triggers: [search, \"find files\"]
max_tokens: 4096
---
";
        let skill = parse(inline).unwrap();
        assert_eq!(skill.requires.bins, ["rg", "fd"]);
        assert_eq!(skill.requires.connectors, ["linear", "github"]);
        assert_eq!(skill.triggers, ["search", "find files"]);
        assert_eq!(skill.max_tokens, Some(4096));

        // Empty inline requires omits itself from JSON.
        let empty_req =
            parse("---\nname: empty-req\ndescription: None needed.\nrequires: {}\n---\n").unwrap();
        assert!(empty_req.requires.is_empty());
        assert_eq!(
            serde_json::to_value(&empty_req).unwrap(),
            serde_json::json!({"name": "empty-req", "description": "None needed."})
        );
    }

    #[test]
    fn requires_bins_rejects_traversal_control_chars_and_bounds() {
        for bad_bin in [
            "\"\"",
            "\"   \"",
            "\"../git\"",
            "\"foo/bar\"",
            "\"foo\\\\bar\"",
            "\"..\"",
            "\".\"",
            "\"git\\nrm\"",
            "\"git\\u0000\"",
            &format!("\"{}\"", "a".repeat(MAX_REQUIRED_BIN + 1)),
        ] {
            let block = format!(
                "---\nname: bad\ndescription: Bad bin.\nrequires:\n  bins: [{bad_bin}]\n---\n"
            );
            assert!(parse(&block).is_err(), "expected error for bin {bad_bin}");
            let inline = format!(
                "---\nname: bad\ndescription: Bad bin.\nrequires: {{ bins: [{bad_bin}] }}\n---\n"
            );
            assert!(
                parse(&inline).is_err(),
                "expected inline error for bin {bad_bin}"
            );
        }

        // Cap: 32 bins allowed, 33 rejected.
        let ok_bins: Vec<String> = (0..MAX_REQUIRED_BINS).map(|i| format!("bin{i}")).collect();
        let ok_doc = format!(
            "---\nname: ok-bins\ndescription: ok\nrequires: {{ bins: [{}] }}\n---\n",
            ok_bins.join(", ")
        );
        assert_eq!(
            parse(&ok_doc).unwrap().requires.bins.len(),
            MAX_REQUIRED_BINS
        );

        let too_many_bins: Vec<String> =
            (0..=MAX_REQUIRED_BINS).map(|i| format!("bin{i}")).collect();
        let bad_doc = format!(
            "---\nname: bad-bins\ndescription: bad\nrequires: {{ bins: [{}] }}\n---\n",
            too_many_bins.join(", ")
        );
        assert!(parse(&bad_doc).is_err());

        // Cap: 33 connectors rejected.
        let too_many_conns: Vec<String> = (0..=MAX_REQUIRED_CONNECTORS)
            .map(|i| format!("conn{i}"))
            .collect();
        let bad_conns = format!(
            "---\nname: bad-conns\ndescription: bad\nrequires: {{ connectors: [{}] }}\n---\n",
            too_many_conns.join(", ")
        );
        assert!(parse(&bad_conns).is_err());

        // Cap: 65 triggers rejected.
        let too_many_triggers: Vec<String> = (0..=MAX_TRIGGERS).map(|i| format!("t{i}")).collect();
        let bad_triggers = format!(
            "---\nname: bad-trig\ndescription: bad\ntriggers: [{}]\n---\n",
            too_many_triggers.join(", ")
        );
        assert!(parse(&bad_triggers).is_err());

        // max_tokens bounds: 0, > 65536, and non-integer rejected; 65536 accepted.
        assert!(parse("---\nname: a\ndescription: b\nmax_tokens: 0\n---\n").is_err());
        assert!(parse("---\nname: a\ndescription: b\nmax_tokens: 65537\n---\n").is_err());
        assert!(parse("---\nname: a\ndescription: b\nmax_tokens: abc\n---\n").is_err());
        assert_eq!(
            parse("---\nname: a\ndescription: b\nmax_tokens: 65536\n---\n")
                .unwrap()
                .max_tokens,
            Some(65_536)
        );
    }

    #[test]
    fn template_parses_and_renders_all_four_typed_placeholders() {
        let tpl = "Deploy {{service}} to {{env | select:options=[\"dev\",\"prod\"]}} \
                   with {{replicas | number}} replicas (note: {{note | default=\"standard rollout\"}}).";
        let vars = parse_template_vars(tpl).unwrap();
        assert_eq!(
            vars,
            vec![
                TemplateVar {
                    name: "service".into(),
                    kind: TemplateVarKind::Text,
                },
                TemplateVar {
                    name: "env".into(),
                    kind: TemplateVarKind::Select {
                        options: vec!["dev".into(), "prod".into()],
                    },
                },
                TemplateVar {
                    name: "replicas".into(),
                    kind: TemplateVarKind::Number,
                },
                TemplateVar {
                    name: "note".into(),
                    kind: TemplateVarKind::Default {
                        value: "standard rollout".into(),
                    },
                },
            ]
        );

        // Default used when omitted.
        let values = BTreeMap::from([
            ("service".into(), "billing".into()),
            ("env".into(), "prod".into()),
            ("replicas".into(), "3".into()),
        ]);
        assert_eq!(
            render_template(tpl, &values).unwrap(),
            "Deploy billing to prod with 3 replicas (note: standard rollout)."
        );

        // Explicit value overrides default; negative decimals are valid finite numbers.
        let values_override = BTreeMap::from([
            ("service".into(), "billing".into()),
            ("env".into(), "dev".into()),
            ("replicas".into(), "-2.5".into()),
            ("note".into(), "canary".into()),
        ]);
        assert_eq!(
            render_template(tpl, &values_override).unwrap(),
            "Deploy billing to dev with -2.5 replicas (note: canary)."
        );
    }

    #[test]
    fn template_ignores_fenced_code_blocks_and_handles_unclosed_fence() {
        let tpl = "\
Before {{live}}
```rust
let s = \"{{ignored_backtick}}\";
~~~
still in backtick fence {{also_ignored}}
``
still open {{still_ignored}}
```
Middle {{live}}
~~~~yaml
nested:
~~~
  val: {{ignored_tilde}}
~~~~
After `{{inline_expanded}}` and ```inline``` {{tail | default=\"done\"}}
```unclosed
{{unclosed_ignored}}
more {{ignored | bad_filter}}
";
        let vars = parse_template_vars(tpl).unwrap();
        let names: Vec<&str> = vars.iter().map(|v| v.name.as_str()).collect();
        assert_eq!(names, ["live", "inline_expanded", "tail"]);

        let values = BTreeMap::from([
            ("live".into(), "OK".into()),
            ("inline_expanded".into(), "YES".into()),
        ]);
        let rendered = render_template(tpl, &values).unwrap();
        assert!(rendered.contains("Before OK\n"));
        assert!(rendered.contains("let s = \"{{ignored_backtick}}\";"));
        assert!(rendered.contains("still in backtick fence {{also_ignored}}"));
        assert!(rendered.contains("Middle OK\n"));
        assert!(rendered.contains("  val: {{ignored_tilde}}"));
        assert!(rendered.contains("After `YES` and ```inline``` done\n"));
        assert!(rendered.contains("{{unclosed_ignored}}"));
        assert!(rendered.contains("more {{ignored | bad_filter}}"));

        // Large unclosed fence completes linearly without panic.
        let mut huge_unclosed = String::from("Hi {{x}}\n```\n");
        for _ in 0..1000 {
            huge_unclosed.push_str("{{ignored}} line\n");
        }
        let vars = parse_template_vars(&huge_unclosed).unwrap();
        assert_eq!(vars.len(), 1);
        assert_eq!(vars[0].name, "x");
    }

    #[test]
    fn template_enforces_caps_validation_and_single_pass_non_recursion() {
        // Single-pass: `{{secret}}` inside `a`'s value must never be re-expanded.
        let tpl = "A={{a}} B={{b}}";
        let values = BTreeMap::from([
            ("a".into(), "literal {{b}} here".into()),
            ("b".into(), "SHOULD_NOT_APPEAR_IN_A".into()),
        ]);
        assert_eq!(
            render_template(tpl, &values).unwrap(),
            "A=literal {{b}} here B=SHOULD_NOT_APPEAR_IN_A"
        );

        // 20 KiB value cap.
        let at_cap = "x".repeat(MAX_TEMPLATE_VALUE);
        assert!(render_template("{{v}}", &BTreeMap::from([("v".into(), at_cap)])).is_ok());
        let over_cap = "x".repeat(MAX_TEMPLATE_VALUE + 1);
        assert!(render_template("{{v}}", &BTreeMap::from([("v".into(), over_cap)])).is_err());

        // 256 KiB total output cap: 14 * 20 KiB = 280 KiB > 256 KiB.
        let chunk = "y".repeat(MAX_TEMPLATE_VALUE);
        let repeated = "{{v}}".repeat(14);
        let err = render_template(&repeated, &BTreeMap::from([("v".into(), chunk)])).unwrap_err();
        assert!(err.contains("maximum length"), "{err}");

        // Invalid number values: NaN, inf, -inf, Infinity, non-numeric, empty.
        for bad_num in [
            "NaN",
            "nan",
            "inf",
            "-inf",
            "Infinity",
            "-Infinity",
            "abc",
            "",
            "1\n2",
        ] {
            let err = render_template(
                "{{n | number}}",
                &BTreeMap::from([("n".into(), bad_num.into())]),
            )
            .unwrap_err();
            assert!(err.contains("finite number"), "{bad_num:?}: {err}");
        }

        // Strict select membership.
        let select_tpl = "{{mode | select:options=[\"fast\",\"safe\"]}}";
        assert!(
            render_template(
                select_tpl,
                &BTreeMap::from([("mode".into(), "FAST".into())])
            )
            .is_err()
        );
        assert!(
            render_template(
                select_tpl,
                &BTreeMap::from([("mode".into(), "other".into())])
            )
            .is_err()
        );
        assert_eq!(
            render_template(
                select_tpl,
                &BTreeMap::from([("mode".into(), "safe".into())])
            )
            .unwrap(),
            "safe"
        );

        // Unsupported filter (e.g. shell) is rejected.
        assert!(parse_template_vars("{{x | shell}}").is_err());
        assert!(parse_template_vars("{{unclosed").is_err());
    }
}
