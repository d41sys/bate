//! What needs the person: the conversations that are not idle (`list_attention`), in the groups
//! the Activity screen shows, and the count the sidebar's entry says. The page's rules are
//! `window/ui/src/attention.ts`.

use crate::call_words;
use crate::chat::{Doing, Question};
use serde::Deserialize;
use serde_json::Value;

/// One conversation that is not idle.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AttentionItem {
    pub bot: String,
    pub conversation: String,
    /// The name or title; empty before the bot's first reply.
    pub title: String,
    /// When it last changed, in Unix milliseconds.
    pub at_ms: i64,
    pub busy: bool,
    pub questions: Vec<Question>,
    /// The last line of the bot's latest reply.
    pub line: String,
    /// How the turn the person has not seen ended: `done`, `limit` or `error`.
    pub ended: Option<String>,
    pub error: Option<String>,
    /// The bots a running turn works for, nearest first.
    pub asked_by: Vec<String>,
    /// The running turn's newest call.
    pub step: Option<Doing>,
    /// Its helpers at work, in the order they began.
    pub agents: Vec<Helper>,
}

/// A helper (a sub-agent) of a running turn.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default)]
pub struct Helper {
    /// Its name, which `stop_agent` takes.
    pub agent: String,
    /// The helper that started it; none for the turn itself.
    pub parent: Option<String>,
    /// What the ids of its calls begin with.
    pub calls: String,
    pub task: String,
    pub step: Option<Doing>,
    /// The person stopped it from this window, and it has not ended yet.
    #[serde(skip)]
    pub stopping: bool,
}

impl AttentionItem {
    pub fn helper(&self, agent: &str) -> Option<&Helper> {
        self.agents.iter().find(|h| h.agent == agent)
    }

    /// Whether the helper `agent` waits for the person's answer.
    pub fn asks(&self, agent: &str) -> bool {
        (self.questions.iter()).any(|q| q.agent.as_deref() == Some(agent))
    }

    /// How many helpers stand between `helper` and the turn.
    pub fn depth(&self, helper: &Helper) -> usize {
        let above = |h: &&Helper| h.parent.as_deref().and_then(|p| self.helper(p));
        std::iter::successors(above(&helper), above)
            .take(self.agents.len())
            .count()
    }

    /// Takes in one entry of the running turn's transcript, so that what is at work is right
    /// between two lists.
    pub fn take(&mut self, entry: &Value) {
        let text = |name: &str| entry[name].as_str().unwrap_or_default();
        match text("type") {
            "agent_start" => {
                if let Ok(helper) = Helper::deserialize(entry) {
                    self.agents.retain(|h| h.agent != helper.agent);
                    self.agents.push(helper);
                }
            }
            "agent_end" => self.agents.retain(|h| h.agent != text("agent")),
            "turn_start" | "turn_end" => {
                self.agents.clear();
                self.step = None;
            }
            "tool_start" => {
                let Ok(step) = Doing::deserialize(entry) else {
                    return;
                };
                let call = text("call");
                let whose = |h: &&mut Helper| !h.calls.is_empty() && call.starts_with(&h.calls);
                if let Some(helper) = self.agents.iter_mut().find(whose) {
                    helper.step = Some(step.clone());
                }
                self.step = Some(step);
            }
            _ => {}
        }
    }
}

/// "1 helper at work", "3 helpers at work"; none when there is none.
pub fn at_work(helpers: usize) -> Option<String> {
    match helpers {
        0 => None,
        1 => Some("1 helper at work".to_owned()),
        n => Some(format!("{n} helpers at work")),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Needs,
    Working,
    Done,
    Failed,
}

/// The groups, in the order the screen shows them.
pub const SECTIONS: [(Section, &str); 4] = [
    (Section::Needs, "Needs you"),
    (Section::Working, "Working"),
    (Section::Done, "Done since you last looked"),
    (Section::Failed, "Failed"),
];

/// The one group a conversation is in, the most urgent first: a question, a turn that runs, how
/// the last turn ended. None when it is idle.
pub fn section_of(item: &AttentionItem) -> Option<Section> {
    if !item.questions.is_empty() {
        Some(Section::Needs)
    } else if item.busy {
        Some(Section::Working)
    } else {
        match item.ended.as_deref() {
            Some("done") => Some(Section::Done),
            Some(_) => Some(Section::Failed),
            None => None,
        }
    }
}

/// How many conversations need the person: the sidebar's count, and the size of "Needs you".
pub fn needs_count(items: &[AttentionItem]) -> usize {
    items
        .iter()
        .filter(|i| section_of(i) == Some(Section::Needs))
        .count()
}

/// Whether `frame` may change the list: ask again after it.
pub fn changes_attention(frame: &Value) -> bool {
    match frame["type"].as_str() {
        Some("bots_changed" | "conversations_changed" | "question_closed") => true,
        Some("transcript") => {
            matches!(
                frame["entry"]["type"].as_str(),
                Some("turn_end" | "question")
            )
        }
        _ => false,
    }
}

/// Whether `item` has any pending high-risk approval question.
pub fn has_high_risk(item: &AttentionItem) -> bool {
    item.questions.iter().any(|q| q.risk.is_some())
}

/// The gravest pending high-risk category on `item`, if any: what can lose money or data goes
/// before what sends something out.
pub fn risk_category(item: &AttentionItem) -> Option<proto::risk::RiskCategory> {
    use proto::risk::RiskCategory;
    item.questions
        .iter()
        .filter_map(|q| q.risk.as_ref().map(|r| r.category))
        .min_by_key(|c| !matches!(c, RiskCategory::Payment | RiskCategory::Delete))
}

/// The groups that have a card, in order, each with its newest first. High-risk pending approvals
/// surface first within "Needs you".
pub fn grouped(items: &[AttentionItem]) -> Vec<(Section, &'static str, Vec<&AttentionItem>)> {
    let mut newest: Vec<&AttentionItem> = items.iter().collect();
    newest.sort_by_key(|i| std::cmp::Reverse(i.at_ms));
    SECTIONS
        .iter()
        .filter_map(|(section, title)| {
            let mut members: Vec<&AttentionItem> = newest
                .iter()
                .copied()
                .filter(|i| section_of(i) == Some(*section))
                .collect();
            if *section == Section::Needs {
                members.sort_by_key(|i| {
                    (
                        std::cmp::Reverse(has_high_risk(i)),
                        std::cmp::Reverse(i.at_ms),
                    )
                });
            }
            (!members.is_empty()).then_some((*section, *title, members))
        })
        .collect()
}

/// What a card says under the name: the question asks for itself, a turn that runs says what it
/// is doing, the rest give the last line or why it failed.
pub fn said(item: &AttentionItem) -> String {
    let section = section_of(item);
    if item.ended.as_deref() == Some("limit") && section == Some(Section::Failed) {
        return match item.error.as_deref().filter(|e| !e.is_empty()) {
            Some(error) => {
                let mut chars = error.chars();
                let first: String = chars
                    .next()
                    .into_iter()
                    .flat_map(char::to_uppercase)
                    .collect();
                let mut said = first + chars.as_str();
                if !said.ends_with(['.', '!', '?']) {
                    said.push('.');
                }
                said
            }
            None => "Stopped at its step limit.".to_owned(),
        };
    }
    if section == Some(Section::Failed) {
        return item
            .error
            .clone()
            .filter(|e| !e.is_empty())
            .unwrap_or_else(|| "Stopped with an error.".to_owned());
    }
    if section == Some(Section::Working)
        && let Some(now) =
            at_work(item.agents.len()).or_else(|| item.step.as_ref().map(call_words::now))
    {
        return now;
    }
    if !item.line.is_empty() {
        return item.line.clone();
    }
    if section == Some(Section::Working) {
        "Working…".to_owned()
    } else {
        "Finished.".to_owned()
    }
}

/// How long ago, short: "Just now", "5 min ago", "3 h ago", "2 days ago".
pub fn ago(ms: i64, now: i64) -> String {
    let minutes = now.saturating_sub(ms).div_euclid(60_000);
    if minutes < 1 {
        return "Just now".to_owned();
    }
    if minutes < 60 {
        return format!("{minutes} min ago");
    }
    let hours = minutes / 60;
    if hours < 24 {
        return format!("{hours} h ago");
    }
    match hours / 24 {
        1 => "1 day ago".to_owned(),
        days => format!("{days} days ago"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn item(bot: &str) -> AttentionItem {
        AttentionItem {
            bot: bot.to_owned(),
            conversation: format!("c-{bot}"),
            ..AttentionItem::default()
        }
    }

    fn asking() -> Vec<Question> {
        serde_json::from_value(
            json!([{"question": "q1", "title": "Run `ls`", "options": ["Approve", "Deny"]}]),
        )
        .unwrap()
    }

    #[test]
    fn a_conversation_is_in_the_most_urgent_group_it_belongs_to() {
        let asked = AttentionItem {
            questions: asking(),
            busy: true,
            ..item("a")
        };
        assert_eq!(section_of(&asked), Some(Section::Needs));
        let working = AttentionItem {
            busy: true,
            ..item("a")
        };
        assert_eq!(section_of(&working), Some(Section::Working));
        for (ended, section) in [
            ("done", Section::Done),
            ("limit", Section::Failed),
            ("error", Section::Failed),
        ] {
            let i = AttentionItem {
                ended: Some(ended.to_owned()),
                ..item("a")
            };
            assert_eq!(section_of(&i), Some(section), "{ended}");
        }
        assert_eq!(section_of(&item("a")), None, "an idle one is in none");
    }

    #[test]
    fn the_count_is_of_the_conversations_that_wait_for_a_person() {
        let items = [
            AttentionItem {
                questions: asking(),
                ..item("a")
            },
            AttentionItem {
                busy: true,
                ..item("b")
            },
            AttentionItem {
                questions: asking(),
                ..item("c")
            },
        ];
        assert_eq!(needs_count(&items), 2);
        assert_eq!(needs_count(&[]), 0);
    }

    #[test]
    fn groups_are_in_order_with_the_newest_first_and_the_empty_ones_left_out() {
        let items = [
            AttentionItem {
                busy: true,
                at_ms: 1,
                ..item("old")
            },
            AttentionItem {
                questions: asking(),
                at_ms: 5,
                ..item("ask")
            },
            AttentionItem {
                busy: true,
                at_ms: 9,
                ..item("new")
            },
        ];
        let groups = grouped(&items);
        let names: Vec<_> = groups.iter().map(|g| g.1).collect();
        assert_eq!(names, ["Needs you", "Working"]);
        let working: Vec<_> = groups[1].2.iter().map(|i| i.bot.as_str()).collect();
        assert_eq!(working, ["new", "old"]);
    }

    #[test]
    fn a_frame_changes_the_list_when_a_question_or_a_turn_may_have_moved() {
        for frame in [
            json!({"type": "bots_changed"}),
            json!({"type": "conversations_changed", "bot": "b1"}),
            json!({"type": "question_closed", "bot": "b1"}),
            json!({"type": "transcript", "entry": {"type": "turn_end"}}),
            json!({"type": "transcript", "entry": {"type": "question"}}),
        ] {
            assert!(changes_attention(&frame), "{frame}");
        }
        assert!(!changes_attention(
            &json!({"type": "transcript", "entry": {"type": "text"}})
        ));
        assert!(!changes_attention(&json!({"type": "queue_changed"})));
    }

    #[test]
    fn a_card_says_the_last_line_or_why_it_failed() {
        let working = AttentionItem {
            busy: true,
            ..item("a")
        };
        assert_eq!(said(&working), "Working…");
        let done = AttentionItem {
            ended: Some("done".to_owned()),
            line: "All tidy.".to_owned(),
            ..item("a")
        };
        assert_eq!(said(&done), "All tidy.");
        let bare = AttentionItem {
            ended: Some("done".to_owned()),
            ..item("a")
        };
        assert_eq!(said(&bare), "Finished.");
        let failed = AttentionItem {
            ended: Some("error".to_owned()),
            ..item("a")
        };
        assert_eq!(said(&failed), "Stopped with an error.");
        let limit = AttentionItem {
            ended: Some("limit".to_owned()),
            error: Some("stopped after 100 tool rounds".to_owned()),
            ..item("a")
        };
        assert_eq!(said(&limit), "Stopped after 100 tool rounds.");
        let limit_bare = AttentionItem {
            ended: Some("limit".to_owned()),
            ..item("a")
        };
        assert_eq!(said(&limit_bare), "Stopped at its step limit.");
    }

    #[test]
    fn a_turns_entries_keep_its_helpers_and_their_steps_up_to_date() {
        let mut item = AttentionItem {
            busy: true,
            line: "An older reply.".to_owned(),
            ..item("a")
        };
        let start = |agent: &str, parent: Value| {
            json!({"type": "agent_start", "agent": agent, "parent": parent, "call": "c1",
                "calls": format!("{agent}/"), "task": format!("task of {agent}"), "readOnly": false})
        };
        item.take(&start("agent1", Value::Null));
        item.take(&start("agent2", json!("agent1")));
        assert_eq!(said(&item), "2 helpers at work");
        assert_eq!(item.depth(&item.agents[1]), 1);
        let call = json!({"type": "tool_start", "call": "agent2/c9", "tool": "read",
            "args": {"path": "notes.md"}});
        item.take(&call);
        assert_eq!(item.agents[0].step, None, "its own calls alone");
        assert_eq!(
            item.agents[1].step.as_ref().map(call_words::now).as_deref(),
            Some("Reading notes.md")
        );
        item.take(&json!({"type": "agent_end", "agent": "agent2", "state": "stopped"}));
        item.take(&json!({"type": "agent_end", "agent": "agent1", "state": "done"}));
        assert_eq!(said(&item), "Reading notes.md");
        item.take(&json!({"type": "turn_end", "reason": "done"}));
        assert_eq!(said(&item), "An older reply.");
    }

    #[test]
    fn how_long_ago_is_said_in_minutes_hours_and_days() {
        let now = 10 * 24 * 3_600_000;
        assert_eq!(ago(now - 20_000, now), "Just now");
        assert_eq!(ago(now - 5 * 60_000, now), "5 min ago");
        assert_eq!(ago(now - 3 * 3_600_000, now), "3 h ago");
        assert_eq!(ago(now - 25 * 3_600_000, now), "1 day ago");
        assert_eq!(ago(now - 2 * 24 * 3_600_000, now), "2 days ago");
        assert_eq!(ago(now + 60_000, now), "Just now", "a clock a little ahead");
    }

    #[test]
    fn ago_handles_extreme_timestamps_without_overflow() {
        assert!(ago(i64::MIN, 0).ends_with(" days ago"));
        assert_eq!(ago(i64::MAX, i64::MIN), "Just now");
        assert!(ago(i64::MIN, i64::MAX).ends_with(" days ago"));
    }

    #[test]
    fn high_risk_questions_surface_first_in_needs_you() {
        let high_risk: Vec<Question> = serde_json::from_value(json!([{
            "question": "q-pay",
            "title": "Browser: click element 2",
            "options": ["Approve", "Deny"],
            "kind": "browser_act",
            "target": "browser_act:click",
            "risk": {
                "category": "payment",
                "action": "Click \"Place order\"",
                "target": "shop.example/checkout",
                "impact": "May charge money."
            }
        }]))
        .unwrap();
        let items = [
            AttentionItem {
                questions: asking(),
                at_ms: 20,
                ..item("regular")
            },
            AttentionItem {
                questions: high_risk,
                at_ms: 10,
                ..item("checkout")
            },
        ];
        assert!(has_high_risk(&items[1]));
        assert!(!has_high_risk(&items[0]));
        assert_eq!(
            risk_category(&items[1]),
            Some(proto::risk::RiskCategory::Payment)
        );
        let groups = grouped(&items);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].0, Section::Needs);
        let order: Vec<_> = groups[0].2.iter().map(|i| i.bot.as_str()).collect();
        assert_eq!(order, ["checkout", "regular"]);
    }
}
