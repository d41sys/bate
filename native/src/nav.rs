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
    Files,
    Channels,
    Settings,
}

impl BotPage {
    pub const ALL: [BotPage; 6] = [
        BotPage::Chat,
        BotPage::Routines,
        BotPage::Memory,
        BotPage::Files,
        BotPage::Channels,
        BotPage::Settings,
    ];

    pub fn name(self) -> &'static str {
        match self {
            BotPage::Chat => "Chat",
            BotPage::Routines => "Routines",
            BotPage::Memory => "Memory",
            BotPage::Files => "Files",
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
    Several,
    Project(String),
    Bot(String),
    BotPage(BotPage),
    ProjectPage(ProjectPage),
    Find,
    /// The search page: with these words looked for everywhere, or as it was left.
    Search(Option<String>),
    Aside,
    NewBot,
    NewProject,
    NewWindow,
    /// The open conversation is made into a skill.
    SkillFromChat,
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
            all.push(Choice::new(
                COMMANDS,
                "Make a skill from this chat…",
                Do::SkillFromChat,
            ));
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
    all.push(Choice::new(COMMANDS, "Search everything", Do::Search(None)).keys("⇧⌘F"));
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
    all.push(Choice::new("Pages", "Ask several bots…", Do::Several));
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
    all.push(Choice::new(
        "Pages",
        "Saved prompts",
        Do::Section("prompts"),
    ));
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
    /// Its conversation is archived.
    pub archived: bool,
    /// What its conversation is called, if it has a name or a title.
    pub title: String,
    pub snippet: String,
}

/// The reply of `search`.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Deserialize)]
#[serde(default)]
pub struct Hits {
    pub hits: Vec<Hit>,
    /// What asks for the hits after these, when there are more.
    pub next: Option<String>,
}

/// The words to search conversations for: what is typed, when it is at least two characters long,
/// or one that is a word of its own.
pub fn search_words(query: &str) -> Option<&str> {
    let words = query.trim();
    let mut chars = words.chars();
    let first = chars.next()?;
    (chars.next().is_some() || is_word(first)).then_some(words)
}

/// A character that Chinese, Japanese or Korean writes a word or a syllable with.
fn is_word(c: char) -> bool {
    matches!(c,
        '\u{3040}'..='\u{30ff}'
        | '\u{3400}'..='\u{4dbf}'
        | '\u{4e00}'..='\u{9fff}'
        | '\u{ac00}'..='\u{d7a3}'
        | '\u{f900}'..='\u{faff}'
        | '\u{20000}'..='\u{3ffff}')
}

/// The words of a search that a hit has in it, as they are matched (`proto::fold`): those left
/// out (`-word`) and the days (`after:`, `before:`) are none, and a quoted phrase is one.
pub fn needles(query: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut rest = query.trim_start();
    while !rest.is_empty() {
        let (out, body) = match rest.strip_prefix('-') {
            Some(body) => (true, body),
            None => (false, rest),
        };
        let (term, after) = match body.strip_prefix('"').and_then(|b| b.split_once('"')) {
            Some(quoted) => quoted,
            None => body.split_once(char::is_whitespace).unwrap_or((body, "")),
        };
        let day = (term.split_once(':')).is_some_and(|(name, _)| {
            name.eq_ignore_ascii_case("after") || name.eq_ignore_ascii_case("before")
        });
        let term = fold(term);
        if !out && !day && !term.is_empty() {
            found.push(term);
        }
        rest = after.trim_start();
    }
    found
}

/// Where `text` has one of `needles` ([`needles`]), in order, none over another.
pub fn marked(text: &str, needles: &[String]) -> Vec<std::ops::Range<usize>> {
    // Each folded byte keeps the place of the character it came from, as its length changes.
    let mut folded = String::with_capacity(text.len());
    let mut from = Vec::with_capacity(text.len());
    for (i, c) in text.char_indices() {
        proto::fold::push(c, &mut folded);
        from.resize(folded.len(), i);
    }
    // A mark that stands apart belongs to the letter before it.
    let end_of = |at: usize| {
        let mut chars = text[at..].char_indices().skip(1);
        (chars.find(|(_, c)| !proto::fold::is_mark(*c))).map_or(text.len(), |(i, _)| at + i)
    };
    let mut places: Vec<std::ops::Range<usize>> = needles
        .iter()
        .flat_map(|n| folded.match_indices(n.as_str()))
        .map(|(at, n)| from[at]..end_of(from[at + n.len() - 1]))
        .collect();
    places.sort_by_key(|p| p.start);
    let mut apart: Vec<std::ops::Range<usize>> = Vec::new();
    for place in places {
        match apart.last_mut() {
            Some(last) if place.start < last.end => last.end = last.end.max(place.end),
            _ => apart.push(place),
        }
    }
    apart
}

/// The last line under what was found in conversations: all of it, on the page for that.
pub fn all_results(words: &str) -> Choice {
    let run = Do::Search(Some(words.to_owned()));
    Choice::new(IN_CONVERSATIONS, "See All Results", run).keys("⇧⌘F")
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
    /// How its instructions start, with what hides in them marked.
    pub instructions_preview: String,
    pub skills: Vec<PreviewSkill>,
    pub routines: Vec<PreviewRoutine>,
    pub notes: u64,
    pub connectors: Vec<PreviewConnector>,
    /// What to look at before the bot is made.
    pub warnings: Vec<String>,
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

    use serde_json::json;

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

    #[test]
    fn the_words_of_a_search_are_found_whole_however_their_marks_are_written() {
        let needles = needles("ca \"phe sua\" -tra after:2026-01-01");
        assert_eq!(needles, ["ca", "phe sua"]);
        for text in [
            "Một cà phê sữa.",
            "Một ca\u{300} phe\u{302} su\u{31b}\u{303}a.",
        ] {
            let found: Vec<&str> = (marked(text, &needles).into_iter())
                .map(|at| &text[at])
                .collect();
            assert_eq!(fold(&found.join("|")), "ca|phe sua", "{text}");
        }
    }
}
