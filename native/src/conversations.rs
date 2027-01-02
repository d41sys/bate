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
    /// A question of it is open, or a message waits in it.
    #[serde(default)]
    pub waiting: bool,
    /// Its own model and thinking effort; without, it runs on the bot's.
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    /// What that model was found to take none of.
    #[serde(default)]
    pub model_lacks: Vec<String>,
    /// The start of what was written in it and not sent. None while it is off the record.
    #[serde(default)]
    pub draft: Option<String>,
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

/// What "Archive all" takes: not what is pinned, at work or waiting, nor the one that is open.
pub fn archivable<'a>(
    all: &'a [Conversation],
    open: &'a str,
) -> impl Iterator<Item = &'a Conversation> {
    all.iter()
        .filter(move |c| !(c.archived || c.pinned || c.busy || c.waiting || c.id == open))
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
            waiting: false,
            model: None,
            effort: None,
            model_lacks: Vec::new(),
            draft: None,
        }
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
