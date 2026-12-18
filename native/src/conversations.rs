//! How conversations are named and listed.

use crate::times::Calendar;
use serde::Deserialize;

/// A conversation as the service lists it; times are Unix milliseconds.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Conversation {
    pub id: String,
    pub bot: String,
    pub created_at: i64,
    /// When a prompt last went into it.
    pub touched_at: i64,
    /// Made after the first reply; empty before.
    pub title: String,
    /// The person's own; empty: the title shows.
    pub name: String,
    pub pinned: bool,
    pub archived: bool,
    /// Off-the-record temporary conversation that expires after idle timeout unless promoted.
    #[serde(default)]
    pub ephemeral: bool,
    /// Unix milliseconds when an idle ephemeral conversation expires; absent otherwise.
    #[serde(default)]
    pub expires_at: Option<i64>,
    /// The bot works in it now.
    pub busy: bool,
}

/// What the person sees: the name they gave, else the title the first reply made, else that it has none yet.
pub fn label(c: &Conversation) -> &str {
    [c.name.as_str(), c.title.as_str()]
        .into_iter()
        .find(|s| !s.is_empty())
        .unwrap_or("Untitled")
}

/// When, short: "Today" and the time for today, else the day, with the year when it is not this one.
pub fn when(ms: i64, now: i64, cal: &impl Calendar) -> String {
    if cal.midnight(ms) == cal.midnight(now) {
        format!("Today, {}", cal.clock(ms))
    } else {
        cal.date(ms, cal.year(ms) != cal.year(now))
    }
}

/// The list the switcher shows: archived ones only on request, and never the one that is open.
pub fn listed<'a>(all: &'a [Conversation], open: &str, archived: bool) -> Vec<&'a Conversation> {
    all.iter()
        .filter(|c| archived || !c.archived || c.id == open)
        .collect()
}

/// The sidebar's few: not archived, the pinned first, then the one used last.
pub fn recent(all: &[Conversation], few: usize) -> Vec<&Conversation> {
    let mut kept: Vec<&Conversation> = all.iter().filter(|c| !c.archived).collect();
    kept.sort_by(|a, b| {
        b.pinned
            .cmp(&a.pinned)
            .then(b.touched_at.cmp(&a.touched_at))
    });
    kept.truncate(few);
    kept
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::times::Fixed;

    fn made(id: &str) -> Conversation {
        Conversation {
            id: id.to_string(),
            bot: "b".to_string(),
            created_at: 1,
            touched_at: 1,
            title: String::new(),
            name: String::new(),
            pinned: false,
            archived: false,
            ephemeral: false,
            expires_at: None,
            busy: false,
        }
    }

    fn ids(list: Vec<&Conversation>) -> Vec<&str> {
        list.into_iter().map(|c| c.id.as_str()).collect()
    }

    #[test]
    fn a_conversation_shows_the_persons_name_else_its_title_else_that_it_has_none_yet() {
        let named = Conversation {
            name: "Mine".to_string(),
            title: "Plan".to_string(),
            ..made("a")
        };
        let titled = Conversation {
            title: "Plan".to_string(),
            ..made("a")
        };
        assert_eq!(label(&named), "Mine");
        assert_eq!(label(&titled), "Plan");
        assert_eq!(label(&made("a")), "Untitled");
    }

    #[test]
    fn a_date_is_today_and_the_time_for_today_and_the_day_for_any_other_with_the_year_only_when_it_is_not_this_one()
     {
        let cal = Fixed(-300);
        let now = cal.ms(2026, 11, 16, 15, 30);
        let today = when(cal.ms(2026, 11, 16, 9, 5), now, &cal);
        assert!(today.starts_with("Today, ") && today.contains("09:05"));
        assert!(!when(cal.ms(2026, 11, 2, 9, 5), now, &cal).contains("2026"));
        assert!(when(cal.ms(2025, 11, 2, 9, 5), now, &cal).contains("2025"));
        assert_eq!(when(cal.ms(2026, 11, 2, 9, 5), now, &cal), "2 Nov");
    }

    #[test]
    fn archived_conversations_are_hidden_until_asked_for_but_not_the_one_that_is_open() {
        let all = [
            made("a"),
            Conversation {
                archived: true,
                ..made("b")
            },
            Conversation {
                archived: true,
                ..made("c")
            },
        ];
        assert_eq!(ids(listed(&all, "a", false)), ["a"]);
        assert_eq!(ids(listed(&all, "b", false)), ["a", "b"]);
        assert_eq!(ids(listed(&all, "a", true)), ["a", "b", "c"]);
    }

    #[test]
    fn the_sidebars_few_are_the_pinned_then_the_ones_used_last_and_never_an_archived_one() {
        let all = [
            Conversation {
                touched_at: 1,
                ..made("old")
            },
            Conversation {
                touched_at: 9,
                ..made("new")
            },
            Conversation {
                touched_at: 2,
                pinned: true,
                ..made("kept")
            },
            Conversation {
                touched_at: 10,
                archived: true,
                ..made("gone")
            },
            Conversation {
                touched_at: 5,
                ..made("mid")
            },
        ];
        assert_eq!(ids(recent(&all, 3)), ["kept", "new", "mid"]);
    }

    #[test]
    fn a_conversation_is_read_from_the_services_json() {
        let c: Conversation = serde_json::from_str(r#"{"id":"a","bot":"b","createdAt":1,"touchedAt":2,"title":"T","name":"","pinned":true,"archived":false,"busy":false}"#).unwrap();
        assert_eq!(
            c,
            Conversation {
                touched_at: 2,
                title: "T".to_string(),
                pinned: true,
                ..made("a")
            }
        );
    }
}
