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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn base_ctx<'a>(prompt: &'a str, recent: &'a [Value]) -> RouteContext<'a> {
        RouteContext {
            auto_route_fast: true,
            primary_model: "primary-model",
            fast_model: Some("fast-model"),
            prompt,
            has_attachments: false,
            rounds: 0,
            already_escalated: false,
            used_fallback: false,
            session_tokens: 500,
            recent_messages: recent,
        }
    }

    #[test]
    fn greetings_and_simple_qa_route_to_fast() {
        let empty: Vec<Value> = Vec::new();
        for prompt in [
            "Hello!",
            "Good morning, how are you?",
            "What is the capital of Japan?",
            "Translate 'thank you' to Spanish.",
            "Give me a 2-sentence summary of photosynthesis.",
            "What does HTTP 418 mean?",
        ] {
            let ctx = base_ctx(prompt, &empty);
            assert!(should_use_fast(&ctx), "expected Fast for `{prompt}`");
        }
    }

    #[test]
    fn hard_bypasses_always_route_to_primary() {
        let empty: Vec<Value> = Vec::new();

        // Opt-in disabled.
        let mut ctx = base_ctx("Hello!", &empty);
        ctx.auto_route_fast = false;
        assert!(!should_use_fast(&ctx));

        // Missing, empty, or identical fast model.
        let mut ctx = base_ctx("Hello!", &empty);
        ctx.fast_model = None;
        assert!(!should_use_fast(&ctx));
        ctx.fast_model = Some("");
        assert!(!should_use_fast(&ctx));
        ctx.fast_model = Some("primary-model");
        assert!(!should_use_fast(&ctx));

        // Multi-round, already escalated, or fallback latched.
        let mut ctx = base_ctx("Hello!", &empty);
        ctx.rounds = 1;
        assert!(!should_use_fast(&ctx));

        let mut ctx = base_ctx("Hello!", &empty);
        ctx.already_escalated = true;
        assert!(!should_use_fast(&ctx));

        let mut ctx = base_ctx("Hello!", &empty);
        ctx.used_fallback = true;
        assert!(!should_use_fast(&ctx));

        // Attachments (flag or text block).
        let mut ctx = base_ctx("What is this?", &empty);
        ctx.has_attachments = true;
        assert!(!should_use_fast(&ctx));
        assert!(!should_use_fast(&base_ctx(
            "What is this?\nAttached:\n- photo.png",
            &empty
        )));

        // System/routine/later-note prefixes.
        for prefixed in [
            "[Routine: Morning Brief] Hello",
            "[Later note] Check status",
            "[Bate] Internal notice",
        ] {
            assert!(
                !should_use_fast(&base_ctx(prefixed, &empty)),
                "expected Primary for `{prefixed}`"
            );
        }

        // Code fence.
        assert!(!should_use_fast(&base_ctx(
            "Explain:\n```rust\nfn x() {}\n```",
            &empty
        )));

        // Long prompts (>400 chars, >65 words, or >4 non-empty lines).
        let over_chars = "a".repeat(401);
        assert!(!should_use_fast(&base_ctx(&over_chars, &empty)));

        let over_words = (0..66).map(|_| "word").collect::<Vec<_>>().join(" ");
        assert!(!should_use_fast(&base_ctx(&over_words, &empty)));

        let five_lines = "line 1\nline 2\nline 3\nline 4\nline 5";
        assert!(!should_use_fast(&base_ctx(five_lines, &empty)));

        // Session tokens > 16,000.
        let mut ctx = base_ctx("Hello!", &empty);
        ctx.session_tokens = 16_001;
        assert!(!should_use_fast(&ctx));
        ctx.session_tokens = 16_000;
        assert!(should_use_fast(&ctx));
    }

    #[test]
    fn weighted_scoring_routes_paths_urls_verbs_multistep_and_recent_tools_to_primary() {
        let empty: Vec<Value> = Vec::new();

        // Action verb (+2) + file path (+2) = 4 -> Primary.
        assert!(!should_use_fast(&base_ctx(
            "Edit ./src/main.rs to handle errors",
            &empty
        )));
        assert!(!should_use_fast(&base_ctx(
            "Fix Cargo.toml dependencies",
            &empty
        )));
        assert!(!should_use_fast(&base_ctx(
            "Debug std::io::Error -> String conversion",
            &empty
        )));

        // Action verb (+2) + URL (+2) = 4 -> Primary.
        assert!(!should_use_fast(&base_ctx(
            "Open https://example.com and tell me the title",
            &empty
        )));
        assert!(!should_use_fast(&base_ctx(
            "Browse http://localhost:8080",
            &empty
        )));

        // Path (+2) + URL (+2) = 4 -> Primary.
        assert!(!should_use_fast(&base_ctx(
            "Does app.json mention https://example.com?",
            &empty
        )));

        // Action verb (+2) + multi-step (+1) = 3 -> Primary.
        assert!(!should_use_fast(&base_ctx(
            "First, search the notes then summarize them",
            &empty
        )));
        assert!(!should_use_fast(&base_ctx(
            "Step 1: build the project",
            &empty
        )));
        assert!(!should_use_fast(&base_ctx(
            "Please do this:\n- audit permissions",
            &empty
        )));

        // Action verb (+2) + medium length (+1, >180 chars) = 3 -> Primary.
        let medium_action = format!(
            "Please review this brief paragraph for clarity: {}",
            "clarity matters when explaining ideas concisely ".repeat(4)
        );
        assert!(medium_action.chars().count() > 180 && medium_action.chars().count() <= 400);
        assert!(!should_use_fast(&base_ctx(&medium_action, &empty)));

        // Recent tool activity (+1) + action verb (+2) = 3 -> Primary.
        let recent_tool = vec![
            json!({"role": "assistant", "content": ""}),
            json!({"role": "tool", "tool_call_id": "c1", "content": "ok"}),
            json!({"role": "assistant", "content": "Done."}),
            json!({"role": "user", "content": "Run that again"}),
        ];
        assert!(!should_use_fast(&base_ctx("Run that again", &recent_tool)));

        // Tool older than the last 4 messages does not trigger recent tool activity.
        let old_tool = vec![
            json!({"role": "tool", "tool_call_id": "c0", "content": "old"}),
            json!({"role": "assistant", "content": "Done 1."}),
            json!({"role": "user", "content": "Thanks"}),
            json!({"role": "assistant", "content": "Welcome!"}),
            json!({"role": "user", "content": "Run a 5k? How far is it?"}),
        ];
        assert!(should_use_fast(&base_ctx(
            "Run a 5k? How far is it?",
            &old_tool
        )));
    }

    #[test]
    fn whole_word_action_verbs_and_extension_boundaries_avoid_false_positives() {
        let empty: Vec<Value> = Vec::new();
        // Substrings of words ("prefix", "credit", "planet", "pruning") are not action verbs.
        let text = "Explain what a prefix is in a planet credit system without pruning.";
        assert_eq!(
            complexity_score(
                text,
                text.chars().count(),
                text.split_whitespace().count(),
                &empty
            ),
            0
        );
        assert!(should_use_fast(&base_ctx(text, &empty)));

        // `.go` inside `.good` is not a Go file extension cue.
        assert!(!has_code_or_path_cue("looks.good to me"));
        assert!(has_code_or_path_cue("main.go:42"));
        assert!(has_code_or_path_cue("component.tsx"));
    }
}
