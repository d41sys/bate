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

/// Status of an individual proposed action on a Brief card.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionStatus {
    #[default]
    Pending,
    Approved,
    Dismissed,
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
}

/// Validates title, summary, and actions of a Brief card before emitting or storing.
pub fn validate(title: &str, summary: &str, actions: &[BriefAction]) -> Result<(), String> {
    if title.trim().is_empty() || title.chars().count() > MAX_LABEL {
        return Err(format!(
            "`title` must be 1 to {MAX_LABEL} characters"
        ));
    }
    if summary.trim().is_empty() || summary.chars().count() > MAX_PREVIEW {
        return Err(format!(
            "`summary` must be 1 to {MAX_PREVIEW} characters"
        ));
    }
    if actions.len() > MAX_ACTIONS {
        return Err(format!("at most {MAX_ACTIONS} actions per brief card"));
    }
    for (i, a) in actions.iter().enumerate() {
        if a.id.trim().is_empty() || a.id.len() > 64 {
            return Err(format!("action[{i}].id must be 1 to 64 characters"));
        }
        if a.label.trim().is_empty() || a.label.chars().count() > MAX_LABEL {
            return Err(format!("action[{i}].label must be 1 to {MAX_LABEL} characters"));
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
