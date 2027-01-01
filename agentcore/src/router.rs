//! Zero-latency, deterministic complexity router for opt-in round-0 Fast-model turns.
//!
//! Pure Rust with zero I/O or network calls: classifies whether a user prompt is simple enough
//! to try on the configured Fast model slot first, with transparent escalation to the Primary
//! model in `turn.rs` if the Fast model emits tool calls, returns empty text, or fails.

use serde_json::Value;

const MAX_FAST_CHARS: usize = 400;
const MAX_FAST_WORDS: usize = 65;
const MAX_FAST_LINES: usize = 4;
const MAX_FAST_SESSION_TOKENS: usize = 16_000;
const MEDIUM_CHARS: usize = 180;
const MEDIUM_WORDS: usize = 30;
const RECENT_TOOL_WINDOW: usize = 4;
const PRIMARY_THRESHOLD: u32 = 3;

const SUBSTR_CODE_CUES: &[&str] = &["/src/", "./", "::", "->"];
const EXTENSION_CUES: &[&str] = &[".rs", ".ts", ".tsx", ".py", ".go", ".json", ".toml", ".sql"];
const ACTION_VERBS: &[&str] = &[
    "run",
    "edit",
    "write",
    "delete",
    "create",
    "patch",
    "fix",
    "refactor",
    "debug",
    "implement",
    "build",
    "test",
    "commit",
    "deploy",
    "search",
    "find",
    "grep",
    "browse",
    "open",
    "click",
    "schedule",
    "email",
    "send",
    "calendar",
    "install",
    "migrate",
    "audit",
    "review",
    "compare",
    "analyze",
    "plan",
];
const MULTI_STEP_CUES: &[&str] = &["step 1", "1.", "\n- ", "first,", "then ", "and also"];

/// Inputs to the deterministic round-0 Fast-model router.
pub struct RouteContext<'a> {
    pub auto_route_fast: bool,
    pub primary_model: &'a str,
    pub fast_model: Option<&'a str>,
    pub prompt: &'a str,
    pub has_attachments: bool,
    pub rounds: u32,
    pub already_escalated: bool,
    pub used_fallback: bool,
    pub session_tokens: usize,
    pub recent_messages: &'a [Value],
}

/// Returns `true` when round 0 should attempt the Fast model slot before falling back to Primary.
pub fn should_use_fast(ctx: &RouteContext<'_>) -> bool {
    if !ctx.auto_route_fast {
        return false;
    }
    let Some(fast) = ctx.fast_model.filter(|m| !m.trim().is_empty()) else {
        return false;
    };
    if fast == ctx.primary_model {
        return false;
    }
    if ctx.rounds > 0 || ctx.already_escalated || ctx.used_fallback {
        return false;
    }
    let text = ctx.prompt;
    if ctx.has_attachments || text.contains("Attached:\n- ") {
        return false;
    }
    let head = text.trim_start();
    if head.starts_with("[Routine:")
        || head.starts_with("[Later note]")
        || head.starts_with("[Bate]")
    {
        return false;
    }
    if text.contains("```") {
        return false;
    }
    let chars = text.chars().count();
    let words = text.split_whitespace().count();
    let non_empty_lines = text.lines().filter(|l| !l.trim().is_empty()).count();
    if chars > MAX_FAST_CHARS || words > MAX_FAST_WORDS || non_empty_lines > MAX_FAST_LINES {
        return false;
    }
    if ctx.session_tokens > MAX_FAST_SESSION_TOKENS {
        return false;
    }
    complexity_score(text, chars, words, ctx.recent_messages) < PRIMARY_THRESHOLD
}

fn complexity_score(text: &str, chars: usize, words: usize, recent_messages: &[Value]) -> u32 {
    let lower = text.to_ascii_lowercase();
    let mut score = 0;

    if has_code_or_path_cue(&lower) {
        score += 2;
    }
    if has_url(&lower) {
        score += 2;
    }
    if has_action_verb(&lower) {
        score += 2;
    }
    if has_multi_step_structure(&lower) {
        score += 1;
    }
    if chars > MEDIUM_CHARS || words > MEDIUM_WORDS {
        score += 1;
    }
    if has_recent_tool_activity(recent_messages) {
        score += 1;
    }
    score
}

fn has_code_or_path_cue(lower: &str) -> bool {
    SUBSTR_CODE_CUES.iter().any(|cue| lower.contains(cue))
        || EXTENSION_CUES
            .iter()
            .any(|ext| has_extension_cue(lower, ext))
}

fn has_extension_cue(lower: &str, ext: &str) -> bool {
    let bytes = lower.as_bytes();
    let mut start = 0;
    while let Some(rel) = lower[start..].find(ext) {
        let end = start + rel + ext.len();
        let after_ok = bytes
            .get(end)
            .is_none_or(|b| !b.is_ascii_alphanumeric() && *b != b'_');
        if after_ok {
            return true;
        }
        start += rel + 1;
    }
    false
}

fn has_url(lower: &str) -> bool {
    lower.contains("http://") || lower.contains("https://")
}

fn has_action_verb(lower: &str) -> bool {
    lower
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .any(|word| ACTION_VERBS.contains(&word))
}

fn has_multi_step_structure(lower: &str) -> bool {
    MULTI_STEP_CUES.iter().any(|cue| lower.contains(cue))
}

fn has_recent_tool_activity(messages: &[Value]) -> bool {
    messages
        .iter()
        .rev()
        .take(RECENT_TOOL_WINDOW)
        .any(|m| m["role"] == "tool")
}
