//! Actionable Brief Cards (`application/vnd.bate.brief+json`): pre-drafted actions that a bot
//! or routine emits for one-click Approve / Edit / Dismiss in Bate's Control Room UI.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Maximum actions on a single Brief card.
pub const MAX_ACTIONS: usize = 16;
/// Maximum length of a card title or action label.
pub const MAX_LABEL: usize = 200;
/// Maximum length of a summary or preview.
pub const MAX_PREVIEW: usize = 4096;

/// Risk classification displayed on a Brief action.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Risk {
    Low,
    #[default]
    Medium,
    High,
}

/// Maximum length of the preview the service makes from an action's tool and arguments. An
/// action with more to show than this cannot be approved: it is never cut.
pub const MAX_SHOWN: usize = 16 * 1024;

/// Status of an individual proposed action on a Brief card.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionStatus {
    #[default]
    Pending,
    /// Approved and on record; the call is out.
    Executing,
    Completed,
    /// Refused or failed before anything outside happened.
    Failed,
    /// The call may or may not have taken effect. `approved` is how cards were kept before the
    /// service recorded outcomes: that says no more than this.
    #[serde(alias = "approved")]
    Uncertain,
    Dismissed,
    /// A card from before whose owner cannot be established.
    Quarantined,
}

/// One proposed action attached to an Actionable Brief Card.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BriefAction {
    pub id: String,
    pub label: String,
    pub preview: String,
    /// Target tool name (e.g. `mail`, `browser`, `write`, or `<connector>__<tool>`).
    pub tool: String,
    #[serde(default)]
    pub arguments: Map<String, Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub editable_fields: Vec<String>,
    #[serde(default)]
    pub risk: Risk,
    #[serde(default)]
    pub status: ActionStatus,
    /// Counts the person's edits: an approval names the revision it was shown.
    #[serde(default = "first_revision")]
    pub revision: u32,
    /// The installation of the plugin the action was proposed for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_generation: Option<u64>,
}

fn first_revision() -> u32 {
    1
}

/// Full Actionable Brief Card stored and rendered natively.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BriefCard {
    pub id: String,
    pub bot: String,
    pub conversation: String,
    pub title: String,
    pub summary: String,
    pub actions: Vec<BriefAction>,
    pub at_ms: u64,
    /// The bots whose work proposed the card, nearest first: what any of them may not do, an
    /// approval of this card does not do either.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub askers: Vec<String>,
    /// The message from a bot whose work proposed the card: what an approved action of it sends
    /// goes on from that message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mail: Option<i64>,
}

/// `text` as the person is shown it: nothing in it is hidden or changes the order it reads in.
pub fn shown_text(text: &str) -> String {
    // The marks, embeddings, overrides and isolates of the bidirectional algorithm.
    let reorders = |c| matches!(c, '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    text.chars()
        .flat_map(|c| {
            let keep = c == '\n' || c == '\t' || !(c.is_control() || reorders(c));
            keep.then_some(c)
                .into_iter()
                .chain((!keep).then(|| c.escape_default()).into_iter().flatten())
        })
        // A further line of a value stands under its name, never in the place of one.
        .collect::<String>()
        .replace('\n', "\n  ")
}

/// What the person is shown of a call: the tool and every argument, whole.
pub fn shown_call(tool: &str, arguments: &Map<String, Value>) -> String {
    let mut shown = format!("Tool: {}", shown_text(tool));
    for (name, value) in arguments {
        let value = match value {
            Value::String(s) => shown_text(s),
            other => shown_text(&other.to_string()),
        };
        shown.push_str(&format!("\n{}: {value}", name.escape_default()));
    }
    shown
}

/// The label of a `memory_write` action.
pub fn note_write_label(name: &str) -> String {
    format!("Write memory note {name}")
}

/// Validates title, summary, and actions of a Brief card before emitting or storing.
pub fn validate(title: &str, summary: &str, actions: &[BriefAction]) -> Result<(), String> {
    if title.trim().is_empty() || title.chars().count() > MAX_LABEL {
        return Err(format!("`title` must be 1 to {MAX_LABEL} characters"));
    }
    if summary.trim().is_empty() || summary.chars().count() > MAX_PREVIEW {
        return Err(format!("`summary` must be 1 to {MAX_PREVIEW} characters"));
    }
    if actions.len() > MAX_ACTIONS {
        return Err(format!("at most {MAX_ACTIONS} actions per brief card"));
    }
    for (i, a) in actions.iter().enumerate() {
        if a.id.trim().is_empty() || a.id.len() > 64 {
            return Err(format!("action[{i}].id must be 1 to 64 characters"));
        }
        if a.label.trim().is_empty() || a.label.chars().count() > MAX_LABEL {
            return Err(format!(
                "action[{i}].label must be 1 to {MAX_LABEL} characters"
            ));
        }
        if a.preview.chars().count() > MAX_PREVIEW {
            return Err(format!(
                "action[{i}].preview must be at most {MAX_PREVIEW} characters"
            ));
        }
        if a.tool.trim().is_empty() || a.tool.len() > 128 {
            return Err(format!("action[{i}].tool must be 1 to 128 characters"));
        }
        if actions[..i].iter().any(|prev| prev.id == a.id) {
            return Err(format!("duplicate action id `{}`", a.id));
        }
    }
    Ok(())
}

/// What `emit_brief_card` was called with, checked: the title, the summary and the actions.
pub fn parse_card(
    args: &serde_json::Map<String, serde_json::Value>,
) -> Result<(String, String, Vec<BriefAction>), String> {
    let text = |key: &str| {
        args.get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| format!("`{key}` is required"))
    };
    let (title, summary) = (text("title")?, text("summary")?);
    let actions = args
        .get("actions")
        .cloned()
        .unwrap_or_else(|| serde_json::Value::Array(Vec::new()));
    let actions: Vec<BriefAction> =
        serde_json::from_value(actions).map_err(|e| format!("invalid `actions`: {e}"))?;
    validate(&title, &summary, &actions)?;
    Ok((title, summary, actions))
}

/// What a bot is told when its card went out with `count` proposed actions.
pub fn emitted_note(count: usize) -> String {
    format!(
        "Brief card emitted ({count} proposed action(s)). Waiting for the user to approve, edit, or dismiss."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_preview_shows_the_characters_that_would_reorder_what_is_read() {
        let arguments = serde_json::json!({"to": "a\u{202e}moc.live@b", "cc": ["\u{2067}x"]});
        let shown = shown_call("send\u{200f}", arguments.as_object().unwrap());
        assert!(
            !shown.contains(['\u{200f}', '\u{202e}', '\u{2067}']),
            "{shown:?}"
        );
        for escaped in ["\\u{202e}", "\\u{2067}", "\\u{200f}"] {
            assert!(shown.contains(escaped), "{shown:?}");
        }
    }
}
