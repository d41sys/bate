//! What the sidebar lists and where the keyboard goes in it (`nav.ts`).

use crate::state::{Bot, Project};
use serde_json::Value;

/// The sidebar's two lists, both in the bots' order: each project with its bots (by index into
/// `bots`), and the bots in no project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lists {
    pub projects: Vec<(usize, Vec<usize>)>,
    pub loose: Vec<usize>,
}

pub fn sidebar(bots: &[Bot], projects: &[Project]) -> Lists {
    Lists {
        projects: projects
            .iter()
            .enumerate()
            .map(|(p, project)| {
                let members = (0..bots.len())
                    .filter(|&b| {
                        bots[b]
                            .project
                            .as_ref()
                            .is_some_and(|bp| bp.id == project.id)
                    })
                    .collect();
                (p, members)
            })
            .collect(),
        loose: (0..bots.len())
            .filter(|&b| bots[b].project.is_none())
            .collect(),
    }
}

/// The bots in the order the sidebar shows them: each project's, then those in no project.
pub fn shown_bots<'a>(bots: &'a [Bot], projects: &[Project]) -> Vec<&'a Bot> {
    let lists = sidebar(bots, projects);
    lists
        .projects
        .iter()
        .flat_map(|(_, members)| members)
        .chain(&lists.loose)
        .map(|&b| &bots[b])
        .collect()
}

/// The bot `by` places from `from` in `list`, wrapping round; with none open, the first (or the
/// last going back).
pub fn step_bot<'a>(list: &[&'a Bot], from: Option<&str>, by: i32) -> Option<&'a Bot> {
    if list.is_empty() {
        return None;
    }
    let len = list.len() as i32;
    let at = from.and_then(|id| list.iter().position(|b| b.id == id));
    let to = match at {
        Some(at) => (at as i32 + by).rem_euclid(len),
        None if by > 0 => 0,
        None => len - 1,
    };
    Some(list[to as usize])
}

/// A key chord the window answers in the sidebar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shortcut {
    /// ⌘1 to ⌘9: the bot at that place of the sidebar, from 1.
    Bot(usize),
    PreviousBot,
    NextBot,
}

/// The chord that `key` with these modifiers is, if it is one. `key` is what the key typed.
pub fn shortcut(key: &str, cmd: bool, ctrl: bool, alt: bool, shift: bool) -> Option<Shortcut> {
    if alt {
        return None;
    }
    if cmd && !ctrl && !shift {
        return match key {
            "[" => Some(Shortcut::PreviousBot),
            "]" => Some(Shortcut::NextBot),
            _ => {
                let digit = key.chars().next().and_then(|c| c.to_digit(10))?;
                if key.len() == 1 && (1..=9).contains(&digit) {
                    Some(Shortcut::Bot(digit as usize))
                } else {
                    None
                }
            }
        };
    }
    if ctrl && !cmd && key == "Tab" {
        return Some(if shift {
            Shortcut::PreviousBot
        } else {
            Shortcut::NextBot
        });
    }
    None
}

/// The one state a row shows, the most urgent first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowState {
    Waiting,
    Paused,
    Working,
    Unread,
    Idle,
}

pub fn row_state(bot: &Bot, unread: bool) -> RowState {
    if bot.waiting {
        RowState::Waiting
    } else if bot.paused {
        RowState::Paused
    } else if bot.busy {
        RowState::Working
    } else if unread {
        RowState::Unread
    } else {
        RowState::Idle
    }
}

/// Whether a `transcript` frame is a turn of a bot ending (not stopped by the person) while its
/// conversation was not in front of the person: that bot has a reply they have not seen.
pub fn ends_unseen(frame: &Value, looking: Option<&str>) -> bool {
    let Some(bot) = frame["bot"].as_str() else {
        return false;
    };
    frame["type"] == "transcript"
        && Some(bot) != looking
        && frame["entry"]["type"] == "turn_end"
        && frame["entry"]["reason"] != "aborted"
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::BotProject;
    use serde_json::json;

    fn bot(id: &str, project: Option<&str>) -> Bot {
        Bot {
            id: id.into(),
            project: project.map(|p| BotProject {
                id: p.into(),
                name: p.into(),
            }),
            ..Bot::default()
        }
    }

    fn project(id: &str) -> Project {
        Project {
            id: id.into(),
            name: id.into(),
            ..Project::default()
        }
    }

    fn bots() -> Vec<Bot> {
        vec![
            bot("a", Some("p")),
            bot("b", None),
            bot("c", Some("p")),
            bot("d", None),
        ]
    }

    #[test]
    fn a_bot_is_listed_under_its_project_or_among_the_bots_in_none() {
        let lists = sidebar(&bots(), &[project("p"), project("empty")]);
        assert_eq!(lists.projects, [(0, vec![0, 2]), (1, vec![])]);
        assert_eq!(lists.loose, [1, 3]);
    }

    #[test]
    fn the_next_and_previous_bot_follow_the_sidebar_wrap_round_and_start_from_the_ends() {
        let all = bots();
        let list = shown_bots(&all, &[project("p")]);
        let ids = |l: &[&Bot]| l.iter().map(|b| b.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&list), ["a", "c", "b", "d"]);
        let step = |from: Option<&str>, by| step_bot(&list, from, by).map(|b| b.id.as_str());
        assert_eq!(step(Some("c"), 1), Some("b"));
        assert_eq!(step(Some("d"), 1), Some("a"));
        assert_eq!(step(Some("a"), -1), Some("d"));
        assert_eq!(step(None, 1), Some("a"));
        assert_eq!(step(None, -1), Some("d"));
        assert_eq!(step_bot(&[], None, 1), None);
    }

    #[test]
    fn each_shortcut_stands_for_one_action_and_the_other_chords_for_none() {
        let key = |k, cmd, ctrl, alt, shift| shortcut(k, cmd, ctrl, alt, shift);
        assert_eq!(
            key("[", true, false, false, false),
            Some(Shortcut::PreviousBot)
        );
        assert_eq!(key("]", true, false, false, false), Some(Shortcut::NextBot));
        assert_eq!(key("1", true, false, false, false), Some(Shortcut::Bot(1)));
        assert_eq!(key("9", true, false, false, false), Some(Shortcut::Bot(9)));
        assert_eq!(key("0", true, false, false, false), None);
        assert_eq!(key("12", true, false, false, false), None);
        assert_eq!(
            key("Tab", false, true, false, false),
            Some(Shortcut::NextBot)
        );
        assert_eq!(
            key("Tab", false, true, false, true),
            Some(Shortcut::PreviousBot)
        );
        // Not the same chord with another modifier, nor a bare key.
        assert_eq!(key("[", true, false, true, false), None);
        assert_eq!(key("]", true, false, false, true), None);
        assert_eq!(key("[", false, true, false, false), None);
        assert_eq!(key("Tab", false, false, false, false), None);
        assert_eq!(key("1", false, false, false, false), None);
    }

    #[test]
    fn a_row_shows_the_most_urgent_of_its_states() {
        let state = |waiting, paused, busy, unread| {
            let b = Bot {
                waiting,
                paused,
                busy,
                ..Bot::default()
            };
            row_state(&b, unread)
        };
        assert_eq!(state(true, false, true, true), RowState::Waiting);
        assert_eq!(state(false, true, true, true), RowState::Paused);
        assert_eq!(state(false, false, true, true), RowState::Working);
        assert_eq!(state(false, false, false, true), RowState::Unread);
        assert_eq!(state(false, false, false, false), RowState::Idle);
    }

    #[test]
    fn a_turn_that_ends_in_another_conversation_is_unread() {
        let ended = |bot: &str, reason: &str| json!({"type": "transcript", "bot": bot, "entry": {"type": "turn_end", "reason": reason}});
        assert!(ends_unseen(&ended("a", "done"), Some("b")));
        assert!(ends_unseen(&ended("a", "done"), None));
        assert!(!ends_unseen(&ended("a", "done"), Some("a")));
        assert!(!ends_unseen(&ended("a", "aborted"), Some("b")));
        let text = json!({"type": "transcript", "bot": "a", "entry": {"type": "text"}});
        assert!(!ends_unseen(&text, Some("b")));
        assert!(!ends_unseen(&json!({"type": "bots_changed"}), Some("b")));
    }
}
