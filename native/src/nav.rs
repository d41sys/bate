//! What the sidebar lists and where the keyboard goes in it (`nav.ts`).

use crate::state::{Bot, Project};
use proto::fold::fold;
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

// ---- The order of the bots ----

/// The bot `by` places from `id` among the bots shown with it (its project's, or those in no
/// project).
pub fn neighbour<'a>(bots: &'a [Bot], id: &str, by: i32) -> Option<&'a Bot> {
    let bot = bots.iter().find(|b| b.id == id)?;
    let same = |b: &&Bot| b.project.as_ref().map(|p| &p.id) == bot.project.as_ref().map(|p| &p.id);
    let shown: Vec<&Bot> = bots.iter().filter(same).collect();
    let at = shown.iter().position(|b| b.id == id)? as i32;
    usize::try_from(at + by)
        .ok()
        .and_then(|i| shown.get(i).copied())
}

/// The ids of `bots` with `moved` put where `onto` is: after it going down, before it going up
/// (both are `onto`'s old place). The whole list is what `order_bots` takes.
pub fn reordered(bots: &[Bot], moved: &str, onto: &str) -> Vec<String> {
    let mut ids: Vec<String> = bots.iter().map(|b| b.id.clone()).collect();
    let (Some(from), Some(to)) = (
        ids.iter().position(|i| i == moved),
        ids.iter().position(|i| i == onto),
    ) else {
        return ids;
    };
    let id = ids.remove(from);
    ids.insert(to, id);
    ids
}

// ---- The palette (`Palette.tsx`, `recent.ts`) ----

/// How many of the lines picked last the palette lists before anything is typed.
pub const SHOWN: usize = 5;
/// The group the words found in conversations are in.
pub const IN_CONVERSATIONS: &str = "In conversations";
/// The group of the lines picked last.
pub const RECENT: &str = "Recent";
/// The group of the commands.
pub const COMMANDS: &str = "Commands";

/// The pages of a bot, in the order its title's menu lists them (`BOT_TABS`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BotPage {
    Chat,
    Routines,
    Memory,
    Channels,
    Settings,
}

impl BotPage {
    pub const ALL: [BotPage; 5] = [
        BotPage::Chat,
        BotPage::Routines,
        BotPage::Memory,
        BotPage::Channels,
        BotPage::Settings,
    ];

    pub fn name(self) -> &'static str {
        match self {
            BotPage::Chat => "Chat",
            BotPage::Routines => "Routines",
            BotPage::Memory => "Memory",
            BotPage::Channels => "Channels",
            BotPage::Settings => "Settings",
        }
    }
}

/// The pages of a project, in the order its title's menu lists them (`PROJECT_TABS`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectPage {
    Room,
    Bots,
    Surfaces,
    Memory,
    Settings,
}

impl ProjectPage {
    pub const ALL: [ProjectPage; 5] = [
        ProjectPage::Room,
        ProjectPage::Bots,
        ProjectPage::Surfaces,
        ProjectPage::Memory,
        ProjectPage::Settings,
    ];

    pub fn name(self) -> &'static str {
        match self {
            ProjectPage::Room => "Room",
            ProjectPage::Bots => "Bots",
            ProjectPage::Surfaces => "Surfaces",
            ProjectPage::Memory => "Memory",
            ProjectPage::Settings => "Settings",
        }
    }
}

/// Human-readable badge label for a bot's non-default browser profile (`"work"` -> `"Work"`),
/// or `None` for missing, empty, or `"default"` profiles.
pub fn profile_badge(profile: Option<&str>) -> Option<String> {
    let raw = profile?.trim();
    if raw.is_empty() || raw.eq_ignore_ascii_case(proto::browser::DEFAULT_PROFILE) {
        return None;
    }
    let slug = raw.to_ascii_lowercase();
    if proto::browser::is_preset(&slug) {
        return Some(proto::browser::label(&slug));
    }
    let mut chars = raw.chars();
    let first = chars.next()?;
    let mut out = String::new();
    for c in first.to_uppercase() {
        out.push(c);
    }
    out.push_str(chars.as_str());
    Some(out)
}

/// What a line of the palette does when it is chosen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Do {
    Today,
    Project(String),
    Bot(String),
    BotPage(BotPage),
    ProjectPage(ProjectPage),
    Find,
    Aside,
    NewBot,
    NewProject,
    NewWindow,
    /// Record a skill in the open bot's browser.
    Teach(String),
    /// A conversation of the open bot that expires unless it is kept.
    Temporary,
    /// What the open bot changed in its folder.
    Changes,
    /// Every bot is paused (`true`) or resumed.
    Pause(bool),
    /// Switch the active bot's browser profile (`set_bot` with `browserProfile`).
    BrowserProfile {
        bot: String,
        profile: String,
    },
    /// A page of Add-ons, by its name.
    Addons(&'static str),
    AppSettings,
    /// A section of the app's Settings, by its id.
    Section(&'static str),
    Found {
        bot: String,
        conversation: String,
        seq: i64,
    },
}

/// One line of the palette. Lines of a group sit together; `keys` is the shortcut that does the
/// same; `was` is the group a recent line came from.
#[derive(Debug, Clone, PartialEq)]
pub struct Choice {
    pub group: String,
    pub label: String,
    pub hint: Option<String>,
    pub keys: Option<&'static str>,
    pub bot: Option<Bot>,
    pub was: Option<String>,
    pub run: Do,
}

impl Choice {
    fn new(group: impl Into<String>, label: impl Into<String>, run: Do) -> Choice {
        Choice {
            group: group.into(),
            label: label.into(),
            hint: None,
            keys: None,
            bot: None,
            was: None,
            run,
        }
    }

    fn keys(mut self, keys: &'static str) -> Choice {
        self.keys = Some(keys);
        self
    }

    /// The key the line is remembered by: its own group, even when it is shown under Recent.
    pub fn key(&self) -> String {
        key_of(self.was.as_deref().unwrap_or(&self.group), &self.label)
    }
}

/// The key a palette line is remembered by.
pub fn key_of(group: &str, label: &str) -> String {
    format!("{group}\n{label}")
}

/// `key` first, then the ones before it without a repeat, at most [`SHOWN`].
pub fn remember(keys: &[String], key: &str) -> Vec<String> {
    std::iter::once(key.to_owned())
        .chain(keys.iter().filter(|k| *k != key).cloned())
        .take(SHOWN)
        .collect()
}

/// The keys kept in a file: a JSON list of strings; anything else is none.
pub fn parse_recent(text: &str) -> Vec<String> {
    serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|v| {
            v.as_array().map(|all| {
                all.iter()
                    .filter_map(|k| k.as_str().map(str::to_owned))
                    .take(SHOWN)
                    .collect()
            })
        })
        .unwrap_or_default()
}

/// What is in front of the person, which the palette's lines depend on: a bot's page, or a project's.
#[derive(Debug, Clone, Copy, Default)]
pub struct Front<'a> {
    pub bot: Option<&'a Bot>,
    pub project: Option<&'a Project>,
}

/// Every line the palette can show, in its order: projects, bots, the pages of the bot or project
/// in front, the commands and the pages of the app.
pub fn choices(bots: &[Bot], projects: &[Project], front: Front<'_>) -> Vec<Choice> {
    let mut all = Vec::new();
    for p in projects {
        all.push(Choice::new("Projects", &p.name, Do::Project(p.id.clone())));
    }
    for b in bots {
        let mut c = Choice::new("Bots", &b.name, Do::Bot(b.id.clone()));
        c.bot = Some(b.clone());
        all.push(c);
    }
    if let Some(bot) = front.bot {
        for page in BotPage::ALL {
            all.push(Choice::new(
                format!("In {}", bot.name),
                page.name(),
                Do::BotPage(page),
            ));
        }
    }
    if let Some(project) = front.project {
        for page in ProjectPage::ALL {
            all.push(Choice::new(
                format!("In {}", project.name),
                page.name(),
                Do::ProjectPage(page),
            ));
        }
    }
    if front.bot.is_some() {
        all.push(Choice::new(COMMANDS, "Find in chat", Do::Find).keys("⌘F"));
    }
    if let Some(bot) = front.bot {
        if crate::talk::aside_refused_by(bot).is_none() {
            all.push(Choice::new(COMMANDS, "Ask aside…", Do::Aside).keys("⌘J"));
        }
        // What is otherwise only in a conversation's list and the message box's `+`.
        // A second recording would drop the first, and a turn drives the same browser.
        if !bot.recording && !bot.busy {
            all.push(Choice::new(
                COMMANDS,
                format!("Teach {} a task…", bot.name),
                Do::Teach(bot.id.clone()),
            ));
        }
        all.push(Choice::new(
            COMMANDS,
            "New temporary conversation",
            Do::Temporary,
        ));
        all.push(Choice::new(
            COMMANDS,
            format!("Show what {} changed", bot.name),
            Do::Changes,
        ));
    }
    if let Some(bot) = front.bot
        && let Some(current) = bot.browser_profile.as_deref()
    {
        for &value in proto::browser::PRESET_PROFILES {
            let label = proto::browser::label(value);
            let mut c = Choice::new(
                COMMANDS,
                format!("Switch browser profile: {label}"),
                Do::BrowserProfile {
                    bot: bot.id.clone(),
                    profile: value.to_owned(),
                },
            );
            if current.eq_ignore_ascii_case(value) {
                c.hint = Some("Current profile".to_owned());
            }
            all.push(c);
        }
    }
    all.push(Choice::new(COMMANDS, "New bot", Do::NewBot).keys("⌘N"));
    all.push(Choice::new(COMMANDS, "New project", Do::NewProject));
    all.push(Choice::new(COMMANDS, "New window", Do::NewWindow).keys("⇧⌘N"));
    if bots.iter().any(|b| !b.paused) {
        all.push(Choice::new(COMMANDS, "Pause all bots", Do::Pause(true)));
    }
    if bots.iter().any(|b| b.paused) {
        all.push(Choice::new(COMMANDS, "Resume all bots", Do::Pause(false)));
    }
    for tab in ["Connectors", "Skills", "Workplaces"] {
        all.push(Choice::new(
            "Pages",
            format!("Add-ons: {tab}"),
            Do::Addons(tab),
        ));
    }
    all.push(Choice::new("Pages", "Today", Do::Today));
    all.push(Choice::new("Pages", "App settings", Do::AppSettings).keys("⌘,"));
    all.push(Choice::new(
        "Pages",
        "ChatGPT sign-in",
        Do::Section("chatgpt"),
    ));
    all.push(Choice::new(
        "Pages",
        "Claude API key",
        Do::Section("claude"),
    ));
    all.push(Choice::new("Pages", "About you", Do::Section("about")));
    all.push(Choice::new("Pages", "Devices", Do::Section("devices")));
    all.push(Choice::new("Pages", "Updates", Do::Section("updates")));
    all
}

/// A hit of the search in conversations (`search`).
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Hit {
    pub bot: String,
    pub conversation: String,
    pub seq: i64,
    pub at_ms: i64,
    /// `user` or `reply`.
    pub kind: String,
    /// Another bot wrote it: a prompt it caused.
    pub by_bot: bool,
    pub snippet: String,
}

/// The reply of `search`.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Deserialize)]
#[serde(default)]
pub struct Hits {
    pub hits: Vec<Hit>,
}

/// The words to search conversations for: what is typed, when it is at least two characters long.
pub fn search_words(query: &str) -> Option<&str> {
    let words = query.trim();
    (words.chars().count() >= 2).then_some(words)
}

/// The line for a hit: the words round the match, and where and when they were said (`when` is the
/// moment of the hit, said short).
pub fn hit_choice(hit: &Hit, bots: &[Bot], when: &str) -> Choice {
    let bot = bots.iter().find(|b| b.id == hit.bot);
    let name = bot.map_or(hit.bot.as_str(), |b| b.name.as_str());
    let who = match hit.kind.as_str() {
        _ if hit.by_bot => "another bot",
        "user" => "you",
        _ => "reply",
    };
    let mut c = Choice::new(
        IN_CONVERSATIONS,
        &hit.snippet,
        Do::Found {
            bot: hit.bot.clone(),
            conversation: hit.conversation.clone(),
            seq: hit.seq,
        },
    );
    c.hint = Some(format!("{name}, {when}, {who}"));
    c.bot = bot.cloned();
    c
}

/// The lines the palette lists. Until something is typed: the lines picked before (or, with none,
/// the commands). Then everything whose label has the words in it, and the `hits`.
pub fn shown(choices: &[Choice], recent: &[String], query: &str, hits: Vec<Choice>) -> Vec<Choice> {
    let words = fold(query.trim());
    if !words.is_empty() {
        return choices
            .iter()
            .filter(|c| fold(&c.label).contains(&words))
            .cloned()
            .chain(hits)
            .collect();
    }
    let first: Vec<Choice> = recent
        .iter()
        .filter_map(|k| choices.iter().find(|c| c.key() == *k))
        .map(|c| Choice {
            group: RECENT.to_owned(),
            was: Some(c.group.clone()),
            ..c.clone()
        })
        .collect();
    if first.is_empty() {
        choices
            .iter()
            .filter(|c| c.group == COMMANDS)
            .cloned()
            .collect()
    } else {
        first
    }
}

/// The lines in groups, as they are listed: a group is the lines of one name that follow each other
/// (each with its place in `lines`).
pub fn groups(lines: &[Choice]) -> Vec<(&str, Vec<usize>)> {
    let mut all: Vec<(&str, Vec<usize>)> = Vec::new();
    for (i, c) in lines.iter().enumerate() {
        match all.last_mut() {
            Some((name, at)) if *name == c.group => at.push(i),
            _ => all.push((&c.group, vec![i])),
        }
    }
    all
}

/// The key to remember for a chosen line: none for a word found in conversations, which is not a
/// command to come back to.
pub fn to_remember(c: &Choice) -> Option<String> {
    (c.group != IN_CONVERSATIONS).then(|| c.key())
}

// ---- A bot made from a file or a card ----

/// What `preview_bot_file` says a bot file holds (`BotFilePreview`).
#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Preview {
    pub name: String,
    pub instructions_length: u64,
    pub skills: Vec<PreviewSkill>,
    pub routines: Vec<PreviewRoutine>,
    pub notes: u64,
    pub connectors: Vec<PreviewConnector>,
    pub sha256: String,
}

#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PreviewSkill {
    pub name: String,
    pub author: Option<String>,
    pub runs_scripts: bool,
}

#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(default)]
pub struct PreviewRoutine {
    pub name: String,
    pub schedule: Option<Value>,
}

#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(default)]
pub struct PreviewConnector {
    pub name: String,
    pub address: String,
}

/// What a bot file holds, one line each, as the person is shown it before anything is made
/// (`botFileLines`).
pub fn facts(p: &Preview) -> Vec<String> {
    let list = |what: &str, items: Vec<String>| {
        let items = if items.is_empty() {
            "none".to_owned()
        } else {
            items.join(", ")
        };
        format!("{what}: {items}")
    };
    let skills = p
        .skills
        .iter()
        .map(|s| {
            let mut notes = Vec::new();
            if s.runs_scripts {
                notes.push("runs scripts".to_owned());
            }
            if let Some(author) = s.author.as_deref().filter(|a| !a.is_empty()) {
                notes.push(format!("by {author}, not checked"));
            }
            if notes.is_empty() {
                s.name.clone()
            } else {
                format!("{} ({})", s.name, notes.join("; "))
            }
        })
        .collect();
    let routines =
        p.routines
            .iter()
            .map(|r| {
                let schedule = r.schedule.as_ref().and_then(|s| {
                    serde_json::from_value::<proto::routines::Schedule>(s.clone()).ok()
                });
                let when = schedule.map_or_else(
                    || "not on a schedule".to_owned(),
                    |s| proto::routines::schedule_words(&s, None, s.timezone.as_deref()),
                );
                format!("{} ({when})", r.name)
            })
            .collect();
    let connectors = p
        .connectors
        .iter()
        .map(|c| format!("{} at {}", c.name, c.address))
        .collect();
    vec![
        if p.instructions_length > 0 {
            format!("Instructions: {} characters", p.instructions_length)
        } else {
            "Instructions: none".to_owned()
        },
        list("Skills", skills),
        list("Routines (off until you turn them on)", routines),
        format!("Notes: {}", p.notes),
        list("Connectors (off until you turn them on)", connectors),
    ]
}

/// A card of the page for a new bot (`STARTERS` of `firstRun.ts`): a name, what it is for, and its
/// sign. A press puts them in the form.
pub const CARDS: [(&str, &str, &str); 4] = [
    (
        "Researcher",
        "Finds things out and reports what it found, with where each fact came from.",
        "search",
    ),
    (
        "Writer",
        "Drafts and edits text, and asks what it needs to know before it writes.",
        "pen",
    ),
    (
        "Coder",
        "Reads and changes the code in its folder, runs the tests and says what changed.",
        "code",
    ),
    (
        "Organiser",
        "Keeps notes and lists in its folder, tidy and easy to find again.",
        "folder",
    ),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::BotProject;
    use serde_json::json;

    fn bot(id: &str, project: Option<&str>) -> Bot {
        Bot {
            id: id.into(),
            name: id.into(),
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
    fn a_hit_of_another_bots_words_is_not_said_to_be_yours() {
        let hit: Hit = serde_json::from_str(
            r#"{"bot": "b1", "kind": "user", "byBot": true, "snippet": "Count the plums."}"#,
        )
        .expect("a hit");
        let said = hit_choice(&hit, &[], "now").hint;
        assert_eq!(said.as_deref(), Some("b1, now, another bot"));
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

    fn ids(all: &[Bot]) -> Vec<&str> {
        all.iter().map(|b| b.id.as_str()).collect()
    }

    #[test]
    fn a_bot_moves_only_among_the_bots_shown_with_it() {
        let all = bots();
        let next = |id, by| neighbour(&all, id, by).map(|b| b.id.as_str());
        assert_eq!(next("a", 1), Some("c"));
        assert_eq!(next("c", -1), Some("a"));
        assert_eq!(next("b", 1), Some("d"));
        assert_eq!(next("a", -1), None);
        assert_eq!(next("d", 1), None);
        assert_eq!(next("nobody", 1), None);
    }

    #[test]
    fn moving_a_bot_puts_it_where_the_other_is() {
        let all = bots();
        let order = |moved, onto| reordered(&all, moved, onto);
        // Down: after it. Up: before it.
        assert_eq!(order("a", "c"), ["b", "c", "a", "d"]);
        assert_eq!(order("d", "b"), ["a", "d", "b", "c"]);
        assert_eq!(order("a", "a"), ids(&all));
        assert_eq!(order("a", "nobody"), ids(&all));
    }

    #[test]
    fn the_palette_lists_what_the_page_in_front_has() {
        let all = bots();
        let projects = [project("p")];
        let lines = |front| {
            choices(&all, &projects, front)
                .into_iter()
                .map(|c| format!("{}: {}", c.group, c.label))
                .collect::<Vec<_>>()
        };
        let bare = lines(Front::default());
        assert_eq!(bare[0], "Projects: p");
        assert_eq!(bare[1], "Bots: a");
        assert!(bare.contains(&"Commands: New bot".to_owned()));
        assert!(!bare.contains(&"Commands: Find in chat".to_owned()));
        assert!(bare.contains(&"Pages: Add-ons: Skills".to_owned()));
        assert!(bare.contains(&"Pages: Updates".to_owned()));
        let in_bot = lines(Front {
            bot: Some(&all[0]),
            project: None,
        });
        assert!(in_bot.contains(&"In a: Channels".to_owned()));
        assert!(in_bot.contains(&"Commands: Find in chat".to_owned()));
        let in_project = lines(Front {
            bot: None,
            project: Some(&projects[0]),
        });
        assert!(in_project.contains(&"In p: Surfaces".to_owned()));
    }

    #[test]
    fn pause_all_and_resume_all_are_offered_when_they_would_do_something() {
        let labels = |all: &[Bot]| {
            choices(all, &[], Front::default())
                .into_iter()
                .map(|c| c.label)
                .collect::<Vec<_>>()
        };
        let mut all = bots();
        let some = labels(&all);
        assert!(some.contains(&"Pause all bots".to_owned()));
        assert!(!some.contains(&"Resume all bots".to_owned()));
        all[1].paused = true;
        let both = labels(&all);
        assert!(both.contains(&"Pause all bots".to_owned()));
        assert!(both.contains(&"Resume all bots".to_owned()));
        for b in &mut all {
            b.paused = true;
        }
        let none = labels(&all);
        assert!(!none.contains(&"Pause all bots".to_owned()));
        assert!(none.contains(&"Resume all bots".to_owned()));
    }

    #[test]
    fn the_last_five_lines_picked_are_kept_newest_first_with_no_repeat() {
        let mut keys: Vec<String> = Vec::new();
        for label in ["1", "2", "3", "4", "5", "6"] {
            keys = remember(&keys, &key_of("Bots", label));
        }
        assert_eq!(keys.len(), SHOWN);
        assert_eq!(keys[0], "Bots\n6");
        assert_eq!(keys[4], "Bots\n2");
        keys = remember(&keys, "Bots\n4");
        assert_eq!(
            keys,
            ["Bots\n4", "Bots\n6", "Bots\n5", "Bots\n3", "Bots\n2"]
        );
    }

    #[test]
    fn what_the_file_holds_is_read_as_a_list_of_keys_or_not_at_all() {
        assert_eq!(parse_recent(r#"["a\nb", "c"]"#), ["a\nb", "c"]);
        assert_eq!(parse_recent(r#"["a", 3, null, "b"]"#), ["a", "b"]);
        assert_eq!(
            parse_recent(r#"["1","2","3","4","5","6","7"]"#).len(),
            SHOWN
        );
        assert!(parse_recent("{}").is_empty());
        assert!(parse_recent("not json").is_empty());
        assert!(parse_recent("").is_empty());
    }

    #[test]
    fn a_name_is_found_without_its_marks() {
        let all = [bot("Đà Nẵng", None), bot("Ca\u{300} phe\u{302}", None)];
        let lines = choices(&all, &[], Front::default());
        let found = |query: &str| -> Vec<String> {
            let shown = shown(&lines, &[], query, Vec::new());
            shown.into_iter().map(|c| c.label).collect()
        };
        for query in ["da nang", "Đà Nẵng", "DA NANG", "đà na\u{306}\u{303}ng"] {
            assert_eq!(found(query), ["Đà Nẵng"], "{query}");
        }
        assert_eq!(found("ca phe"), ["Ca\u{300} phe\u{302}"]);
        assert_eq!(found("cà phê"), ["Ca\u{300} phe\u{302}"]);
    }

    #[test]
    fn before_typing_the_palette_lists_the_lines_picked_last_else_the_commands() {
        let all = bots();
        let lines = choices(&all, &[project("p")], Front::default());
        let first = shown(&lines, &[], "  ", Vec::new());
        assert!(first.iter().all(|c| c.group == COMMANDS));
        let recent = vec![
            key_of("Bots", "c"),
            key_of("Projects", "p"),
            "gone\nx".to_owned(),
        ];
        let picked = shown(&lines, &recent, "", Vec::new());
        let said: Vec<(&str, &str, Option<&str>)> = picked
            .iter()
            .map(|c| (c.group.as_str(), c.label.as_str(), c.was.as_deref()))
            .collect();
        // A line that is gone is not listed; each is under Recent and remembers where it came from.
        assert_eq!(
            said,
            [
                ("Recent", "c", Some("Bots")),
                ("Recent", "p", Some("Projects"))
            ]
        );
        assert_eq!(picked[0].key(), key_of("Bots", "c"));
    }

    #[test]
    fn typing_lists_every_line_that_has_the_words_in_any_case_then_the_hits() {
        let mut all = bots();
        all[0].name = "Maple".into();
        all[1].name = "Quill".into();
        let lines = choices(&all, &[], Front::default());
        let hit = Hit {
            bot: "a".into(),
            conversation: "k1".into(),
            seq: 7,
            at_ms: 0,
            kind: "user".into(),
            by_bot: false,
            snippet: "a maple tree".into(),
        };
        let hits = vec![hit_choice(&hit, &all, "Today, 9:30 AM")];
        assert_eq!(hits[0].hint.as_deref(), Some("Maple, Today, 9:30 AM, you"));
        let typed = shown(&lines, &[], " MAP ", hits.clone());
        let said: Vec<&str> = typed.iter().map(|c| c.label.as_str()).collect();
        assert_eq!(said, ["Maple", "a maple tree"]);
        assert_eq!(typed[1].group, IN_CONVERSATIONS);
        assert_eq!(
            typed[1].run,
            Do::Found {
                bot: "a".into(),
                conversation: "k1".into(),
                seq: 7
            }
        );
        assert_eq!(to_remember(&typed[1]), None);
        assert_eq!(to_remember(&typed[0]), Some(key_of("Bots", "Maple")));
        assert!(shown(&lines, &[], "zzz", Vec::new()).is_empty());
    }

    #[test]
    fn the_lines_are_grouped_where_the_names_change() {
        let all = bots();
        let lines = shown(
            &choices(&all, &[project("p")], Front::default()),
            &[],
            "",
            Vec::new(),
        );
        let none = groups(&lines);
        assert_eq!(none.len(), 1);
        assert_eq!(none[0].0, COMMANDS);
        let typed = shown(
            &choices(&all, &[project("p")], Front::default()),
            &[],
            "p",
            Vec::new(),
        );
        let names: Vec<&str> = groups(&typed).iter().map(|g| g.0).collect();
        assert_eq!(names, ["Projects", "Commands", "Pages"]);
    }

    #[test]
    fn words_are_searched_in_conversations_from_two_characters() {
        assert_eq!(search_words(" a "), None);
        assert_eq!(search_words(" ab "), Some("ab"));
        assert_eq!(search_words("é"), None);
        assert_eq!(search_words("éé"), Some("éé"));
    }

    #[test]
    fn profile_badge_hides_default_and_formats_named_profiles() {
        assert_eq!(profile_badge(None), None);
        assert_eq!(profile_badge(Some("")), None);
        assert_eq!(profile_badge(Some("   ")), None);
        assert_eq!(profile_badge(Some("default")), None);
        assert_eq!(profile_badge(Some("Default")), None);
        assert_eq!(profile_badge(Some("work")), Some("Work".to_owned()));
        assert_eq!(profile_badge(Some("personal")), Some("Personal".to_owned()));
        assert_eq!(profile_badge(Some("dev")), Some("Dev".to_owned()));
        assert_eq!(
            profile_badge(Some("staging-eu")),
            Some("Staging-eu".to_owned())
        );
    }

    #[test]
    fn palette_offers_browser_profile_switches_only_when_bot_reports_profile() {
        let mut all = bots();
        let plain = choices(
            &all,
            &[],
            Front {
                bot: Some(&all[0]),
                project: None,
            },
        );
        assert!(
            !plain
                .iter()
                .any(|c| matches!(c.run, Do::BrowserProfile { .. }))
        );

        all[0].browser_profile = Some("work".to_owned());
        let with_profile = choices(
            &all,
            &[],
            Front {
                bot: Some(&all[0]),
                project: None,
            },
        );
        let profile_choices: Vec<(&str, Option<&str>, &Do)> = with_profile
            .iter()
            .filter(|c| matches!(c.run, Do::BrowserProfile { .. }))
            .map(|c| (c.label.as_str(), c.hint.as_deref(), &c.run))
            .collect();
        assert_eq!(profile_choices.len(), 4);
        assert_eq!(profile_choices[0].0, "Switch browser profile: Default");
        assert_eq!(profile_choices[0].1, None);
        assert_eq!(profile_choices[1].0, "Switch browser profile: Work");
        assert_eq!(profile_choices[1].1, Some("Current profile"));
        assert_eq!(
            profile_choices[3].2,
            &Do::BrowserProfile {
                bot: "a".to_owned(),
                profile: "dev".to_owned(),
            }
        );
    }

    #[test]
    fn bot_deserializes_optional_browser_profile_compatibly() {
        let without: Bot = serde_json::from_value(json!({"id": "b1", "name": "Maple"})).unwrap();
        assert_eq!(without.browser_profile, None);
        let with: Bot = serde_json::from_value(json!({
            "id": "b1",
            "name": "Maple",
            "browserProfile": "work"
        }))
        .unwrap();
        assert_eq!(with.browser_profile.as_deref(), Some("work"));
    }
}

#[cfg(test)]
mod file_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_bot_file_is_said_in_one_line_for_each_thing_it_holds() {
        let preview: Preview = serde_json::from_value(json!({
            "name": "Pip",
            "instructionsLength": 120,
            "skills": [
                {"name": "Tidy", "runsScripts": false},
                {"name": "Fetch", "author": "Ada", "runsScripts": true}
            ],
            "routines": [
                {"name": "Morning", "schedule": {"frequency": "daily", "interval": 1, "time": "08:00"}},
                {"name": "Loose", "schedule": null}
            ],
            "notes": 3,
            "connectors": [{"name": "Wiki", "address": "https://wiki.example"}],
            "sha256": "abc"
        }))
        .expect("a preview");
        assert_eq!(
            facts(&preview),
            [
                "Instructions: 120 characters",
                "Skills: Tidy, Fetch (runs scripts; by Ada, not checked)",
                "Routines (off until you turn them on): Morning (Every day at 08:00, this Mac's time), Loose (not on a schedule)",
                "Notes: 3",
                "Connectors (off until you turn them on): Wiki at https://wiki.example",
            ]
        );
        let empty: Preview = serde_json::from_value(json!({"name": "E"})).expect("a preview");
        assert_eq!(facts(&empty)[0], "Instructions: none");
        assert_eq!(facts(&empty)[1], "Skills: none");
    }
}
