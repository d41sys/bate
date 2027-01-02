//! The search page (⇧⌘F, and "See All Results" of the palette): everything that was said, and the
//! notes the bots keep, looked through with choices (whose, when, by whom, archived ones too).
//!
//! What was found stands in groups, one for each conversation, the one with the newest hit first;
//! a group shows its first few and unfolds the rest, and the last line reads the next page. One
//! light is moved by the pointer and by the arrow keys; Enter opens what it is on, at its place.
//!
//! All the page shows is kept in [`Page`], not in what a screen forgets when it is left: coming
//! back from a hit finds the words, the choices, the hits and the place in them as they were. What
//! was found is not trusted for long: it is asked for again each time the page is shown, and when
//! the service tells of a change meanwhile, without a word of it on the page. An answer that was
//! asked for before a change is not shown.

use crate::app::{App, Screen};
use crate::controls::{self, words};
use crate::conversations;
use crate::dots::Dotted;
use crate::forms::{self, Kind};
use crate::icons::Glyph;
use crate::memory::{self, SearchHit, SearchResults, Which};
use crate::nav::{self, Hit, Hits};
use crate::pages;
use crate::palette::TYPING_PAUSE;
use crate::state::{Bot, State};
use crate::tokens::*;
use crate::view::avatar;
use serde_json::{Value, json};
use std::collections::HashSet;
use weft::{Act, Align, Cx, Edges, El, Role, Shadow, col, el, list, rich, row, span, wrap_row};
use weft_kit::{CalendarLabels, DatePicker, DatePickerModel, DateValue, Segmented};

type V = El<App>;

/// The search box.
pub const INPUT: &str = "search:words";
/// The list of what was found, and the view it scrolls in.
pub const LIST: &str = "search:list";
pub const RESULTS: &str = "search:results";
/// How many were found, or that they are looked for.
pub const STATUS: &str = "search:status";
/// The choices: whose, when, by whom, archived ones too; and the days of "From and to".
pub const PLACE: &str = "search:place";
pub const TIME: &str = "search:time";
pub const WHO: &str = "search:who";
pub const ARCHIVED: &str = "search:archived";
pub const FROM: &str = "search:from";
pub const TO: &str = "search:to";
/// The button that takes the choices off when nothing was found with them.
pub const WIDEN: &str = "search:widen";
/// The button that asks again after a failure.
pub const AGAIN: &str = "search:again";
/// The button in a chat's bar that goes back to what was found.
pub const BACK: &str = "search-back";

/// The key of the request.
const ASKED: &str = "search:asked";
/// Changes come in bursts while bots work: the hits are read again this long after the first.
const SOON: f32 = 0.5;
const AGAIN_SOON: &str = "search:again-soon";
/// How many answers of one search may be dropped for a change that came after they were asked
/// for: beside busy bots it would never end.
const DROPS: u8 = 3;
/// The most hits the service gives at once.
const MOST: usize = 200;
/// How many hits are read at a time.
const PAGE: usize = 100;
/// How many notes: there is no more to read after them.
const NOTES: u64 = 200;
/// How many hits of a conversation show until the rest is asked for.
const FEW: usize = 3;
/// The longest text the service searches for, in bytes.
const MAX_WORDS: usize = 200;
const DAY: i64 = 86_400_000;
/// Where the words of a hit start: under the name of its conversation.
const INDENT: f32 = SPACE_3 + AVATAR + SPACE_2;
/// The room of the choices whose words are short.
const CHOICE_W: f32 = CONTROL_W_SHORT + SPACE_5;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Conversations,
    Notes,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Place {
    #[default]
    Anywhere,
    Bot(String),
    Project(String),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Time {
    #[default]
    Any,
    Week,
    Month,
    Year,
    /// The days of the two date fields, both included.
    Between,
}

impl Time {
    const ALL: [(Time, &str, &str); 5] = [
        (Time::Any, "any", "Any time"),
        (Time::Week, "week", "Past 7 days"),
        (Time::Month, "month", "Past 30 days"),
        (Time::Year, "year", "Past year"),
        (Time::Between, "between", "From and to"),
    ];
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Who {
    #[default]
    Anyone,
    Person,
    Bot,
}

impl Who {
    const ALL: [(Who, &str, &str); 3] = [
        (Who::Anyone, "anyone", "Anyone"),
        (Who::Person, "user", "You"),
        (Who::Bot, "reply", "A bot"),
    ];
}

/// What narrows the search. As it is at first, nothing does.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Choices {
    pub place: Place,
    pub time: Time,
    pub who: Who,
    pub no_archived: bool,
}

/// What a request is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ask {
    /// The words and the choices as they now are.
    New,
    /// The page after the hits that are shown.
    More,
    /// The hits that are shown, as they now are.
    Again,
}

/// The hits of one conversation, the newest first.
struct Group {
    bot: String,
    conversation: String,
    title: String,
    archived: bool,
    hits: Vec<Hit>,
    /// All of them show, not only the first few.
    open: bool,
}

/// A line of the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Line {
    /// The name of a conversation.
    Head(usize),
    Hit(usize, usize),
    /// Shows the other hits of a conversation.
    Rest(usize),
    Note(usize),
    /// Reads the next page.
    More,
}

pub struct Page {
    pub query: String,
    pub tab: Tab,
    pub choices: Choices,
    from: DatePickerModel,
    to: DatePickerModel,
    groups: Vec<Group>,
    notes: Vec<SearchHit>,
    lines: Vec<Line>,
    /// The request the hits answer, without its `next`.
    fields: Value,
    /// Where the next page goes on, when there is one.
    next: Option<String>,
    /// The words that were found, as [`nav::marked`] takes them.
    needles: Vec<String>,
    /// The words were typed and the pause has not ended: nothing is asked of the service yet.
    waiting: bool,
    /// A request has no answer yet, and what for.
    asking: Option<Ask>,
    /// How many changes the service had told of (`State::changes`) when the request was made, and
    /// when the one was whose hits are shown.
    asked_at: u64,
    shown_at: u64,
    /// Answers dropped in a row.
    drops: u8,
    /// The shown hits are read again soon.
    due: bool,
    /// What was read again so far, and where the next part goes on.
    read: Vec<Hit>,
    read_to: Option<String>,
    /// The conversations that were deleted in this window.
    gone: HashSet<String>,
    /// The hits are those of the words and the choices.
    answered: bool,
    /// Why the last request failed, and whether it was for the next page.
    failed: Option<(String, bool)>,
    /// The line that is lit.
    at: usize,
    pointer: controls::Moves,
    /// The first line in view, and the one to put there when the page is shown again.
    top: usize,
    put_back: Option<usize>,
    /// What is shown was opened from here: its bar has the way back.
    pub came: bool,
}

impl Default for Page {
    fn default() -> Page {
        // Set when "From and to" is chosen.
        let day = DatePickerModel::new(DateValue::new(2026, 1, 1));
        Page {
            query: String::new(),
            tab: Tab::default(),
            choices: Choices::default(),
            from: day,
            to: day,
            groups: Vec::new(),
            notes: Vec::new(),
            lines: Vec::new(),
            fields: Value::Null,
            next: None,
            needles: Vec::new(),
            waiting: false,
            asking: None,
            asked_at: 0,
            shown_at: 0,
            drops: 0,
            due: false,
            read: Vec::new(),
            read_to: None,
            gone: HashSet::new(),
            answered: false,
            failed: None,
            at: 0,
            pointer: controls::Moves::default(),
            top: 0,
            put_back: None,
            came: false,
        }
    }
}

impl Page {
    /// Words were typed, and the pause before they are searched for has not ended.
    pub fn waiting(&self) -> bool {
        self.waiting
    }

    /// The first line in view.
    pub fn top(&self) -> usize {
        self.top
    }

    /// The bot, the conversation and the number of each hit read so far, in the order shown.
    pub fn found(&self) -> Vec<(&str, &str, i64)> {
        (self.groups.iter().flat_map(|g| &g.hits))
            .map(|h| (h.bot.as_str(), h.conversation.as_str(), h.seq))
            .collect()
    }

    fn narrowed(&self) -> bool {
        match self.tab {
            Tab::Conversations => self.choices != Choices::default(),
            // The other choices are about what was said.
            Tab::Notes => self.choices.place != Place::Anywhere,
        }
    }

    fn clear(&mut self) {
        self.groups.clear();
        self.notes.clear();
        self.lines.clear();
        self.next = None;
        self.answered = false;
        self.failed = None;
        self.at = 0;
        self.top = 0;
    }

    fn key_of(&self, line: Line) -> String {
        match line {
            Line::Head(g) => format!("search-of-{}", self.groups[g].conversation),
            Line::Hit(g, h) => {
                let hit = &self.groups[g].hits[h];
                format!("search-hit-{}-{}", hit.conversation, hit.seq)
            }
            Line::Rest(g) => format!("search-rest-{}", self.groups[g].conversation),
            Line::Note(n) => {
                let note = &self.notes[n];
                let of = note.bot.as_ref().or(note.project.as_ref());
                format!("search-note-{}-{}", of.map_or("", |id| id), note.name)
            }
            Line::More => "search-more".to_owned(),
        }
    }

    /// Makes the lines again from what was found.
    fn lay_out(&mut self) {
        self.lines.clear();
        for (g, group) in self.groups.iter().enumerate() {
            self.lines.push(Line::Head(g));
            // One more line would take the place of the one hit it stands for.
            let all = group.open || group.hits.len() <= FEW + 1;
            let shown = if all { group.hits.len() } else { FEW };
            self.lines.extend((0..shown).map(|h| Line::Hit(g, h)));
            if !all {
                self.lines.push(Line::Rest(g));
            }
        }
        self.lines.extend((0..self.notes.len()).map(Line::Note));
        if self.next.is_some() {
            self.lines.push(Line::More);
        }
    }

    /// The next line from `from` on that something can be done with.
    fn first_from(&self, from: usize) -> usize {
        (from..self.lines.len())
            .find(|&i| !matches!(self.lines[i], Line::Head(_)))
            .unwrap_or(0)
    }

    /// A page of hits is put with what was read before it. The light goes from the line that read
    /// the page to the first conversation it brought.
    fn add(&mut self, hits: Vec<Hit>) {
        let before = self.groups.len();
        let read_more = self.lines.get(self.at) == Some(&Line::More);
        self.keep_place(|page| page.group(hits));
        let brought = (self.lines.iter()).position(|l| *l == Line::Head(before));
        if let Some(head) = brought.filter(|_| read_more) {
            self.at = self.first_from(head);
        }
    }

    /// Puts each hit under its conversation.
    fn group(&mut self, hits: Vec<Hit>) {
        for hit in hits {
            if self.gone.contains(&hit.conversation) {
                continue;
            }
            match (self.groups.iter_mut()).find(|g| g.conversation == hit.conversation) {
                Some(group) => group.hits.push(hit),
                None => self.groups.push(Group {
                    bot: hit.bot.clone(),
                    conversation: hit.conversation.clone(),
                    title: hit.title.clone(),
                    archived: hit.archived,
                    hits: vec![hit],
                    open: false,
                }),
            }
        }
    }

    /// The hits that are shown, as they now are, in the place of what they were.
    fn replace(&mut self, hits: Vec<Hit>) {
        self.keep_place(|page| {
            let was = std::mem::take(&mut page.groups);
            page.group(hits);
            for group in &mut page.groups {
                group.open = (was.iter()).any(|w| w.open && w.conversation == group.conversation);
            }
        });
    }

    /// Changes what was found. The light and the first line in view stay on their lines; when one
    /// of them is gone, on what stands where it was.
    fn keep_place(&mut self, change: impl FnOnce(&mut Page)) {
        let key = |page: &Page, i: usize| page.lines.get(i).map(|&line| page.key_of(line));
        let (on, top) = (key(self, self.at), key(self, self.top));
        change(self);
        self.lay_out();
        let place = |page: &Page, of: Option<String>, was: usize| {
            let found = of.and_then(|of| page.lines.iter().position(|&l| page.key_of(l) == of));
            found.unwrap_or(was.min(page.lines.len().saturating_sub(1)))
        };
        self.at = self.first_from(place(self, on, self.at));
        self.top = place(self, top, self.top);
        if self.put_back.is_some() {
            self.put_back = Some(self.top);
        }
    }

    /// A conversation was deleted here: nothing of it is shown again.
    pub fn forget(&mut self, conversation: &str) {
        if self.gone.insert(conversation.to_owned()) {
            self.keep_place(|page| page.groups.retain(|g| g.conversation != conversation));
        }
    }

    /// A note was deleted here.
    pub(crate) fn forget_note(&mut self, of: &Which, name: &str) {
        self.keep_place(|page| {
            page.notes.retain(|n| {
                let here = match of {
                    Which::Bot(id) => n.bot.as_ref() == Some(id),
                    Which::Project(id) => n.project.as_ref() == Some(id),
                };
                !here || n.name != name
            });
        });
    }

    /// What is of a bot or a project that is gone goes with it.
    fn sweep(&mut self, state: &State) {
        let bot = |id: &str| state.bots.iter().any(|b| b.id == id);
        let project = |id: &str| state.projects.iter().any(|p| p.id == id);
        let note = |n: &SearchHit| {
            n.bot.as_deref().is_none_or(bot) && n.project.as_deref().is_none_or(project)
        };
        if self.groups.iter().all(|g| bot(&g.bot)) && self.notes.iter().all(note) {
            return;
        }
        self.keep_place(|page| {
            page.groups.retain(|g| bot(&g.bot));
            page.notes.retain(note);
        });
    }

    /// How many hits are shown, with those that are folded.
    fn shown(&self) -> usize {
        self.groups.iter().map(|g| g.hits.len()).sum()
    }

    /// How many hits are read again: as many as are shown, so that the page does not grow by
    /// itself. One that shows all there is takes in what is new, up to a page.
    fn wanted(&self) -> usize {
        match self.shown() {
            n if n == 0 || self.next.is_none() => n.max(PAGE),
            n => n,
        }
    }
}

// ---- Coming and going ----

/// ⇧⌘F: the page as it was left, with its box ready. From the palette it takes the words typed
/// there. Behind a dialog it does nothing.
pub fn open(app: &mut App, act: &mut Act) {
    if app.modal() {
        return;
    }
    let typed = (app.palette.open)
        .then(|| nav::search_words(&app.palette.query).map(str::to_owned))
        .flatten();
    crate::palette::close(app);
    match typed {
        Some(words) => open_with(app, act, words),
        None => show(app, act),
    }
}

/// The page with `words` looked for everywhere, as the palette looked for them.
pub fn open_with(app: &mut App, act: &mut Act, words: String) {
    let page = &mut app.search;
    page.clear();
    page.query = words;
    page.tab = Tab::Conversations;
    page.choices = Choices::default();
    page.waiting = false;
    // Asked as the page comes up.
    page.asking = Some(Ask::New);
    if app.screen == Screen::Search {
        ask(app, Ask::New);
    }
    show(app, act);
}

/// The page as it was left.
pub fn show(app: &mut App, act: &mut Act) {
    app.show(act);
    app.go(Screen::Search);
    act.focus(INPUT);
}

/// The page is shown: a request that was on its way when it was left is made again, and else what
/// was found is read again, as anything may have been deleted since.
pub fn enter(app: &mut App) {
    let page = &mut app.search;
    page.put_back = Some(page.top);
    page.pointer = controls::Moves::default();
    // Not true until it was read again, even when something else is asked for first.
    page.shown_at = u64::MAX;
    let again = page.answered.then_some(Ask::Again);
    if let Some(what) = page.asking.or(again) {
        ask(app, what);
    }
}

// ---- Asking ----

/// The words in the box changed: once typing pauses they are searched for. An answer to what was
/// asked before is dropped.
fn typed(app: &mut App, act: &mut Act, words: &str) {
    app.search.query = words.to_owned();
    app.state.unwatch(ASKED);
    app.search.asking = None;
    app.search.waiting = nav::search_words(words).is_some();
    if app.search.waiting {
        act.after(ASKED, TYPING_PAUSE, |app: &mut App, _| {
            if app.search.waiting {
                ask(app, Ask::New);
            }
        });
    } else {
        app.search.clear();
    }
}

/// A choice was made.
fn choose(app: &mut App, change: impl FnOnce(&mut Choices)) {
    change(&mut app.search.choices);
    ask(app, Ask::New);
}

fn widen(app: &mut App) {
    choose(app, |choices| *choices = Choices::default());
}

fn turn_to(app: &mut App, tab: Tab) {
    if app.search.tab != tab {
        app.search.tab = tab;
        app.search.clear();
        ask(app, Ask::New);
    }
}

/// The first moment of `day`, `after` days later.
fn starts(app: &App, day: DateValue, after: i32) -> i64 {
    let day = day.add_days(after);
    (app.zone).local_ms(day.year, day.month.into(), day.day.into(), 0, 0)
}

/// The service is asked. Words or choices that have no answer yet go before the hits of the old
/// ones.
fn ask(app: &mut App, what: Ask) {
    let new = app.search.waiting || app.search.asking == Some(Ask::New);
    let what = if new { Ask::New } else { what };
    app.search.drops = 0;
    app.search.read.clear();
    app.search.read_to = None;
    send(app, what);
}

fn send(app: &mut App, what: Ask) {
    app.state.unwatch(ASKED);
    app.search.waiting = false;
    app.search.failed = None;
    let Some(words) = nav::search_words(&app.search.query).map(str::to_owned) else {
        app.search.asking = None;
        app.search.clear();
        return;
    };
    app.search.asking = Some(what);
    // Asked when the page is shown again.
    if app.screen != Screen::Search {
        return;
    }
    if what != Ask::More && app.search.read_to.is_none() {
        let words = words[..words.floor_char_boundary(MAX_WORDS)].trim_end();
        let fields = fields(app, words);
        app.search.fields = fields;
    }
    let page = &mut app.search;
    page.asked_at = app.state.changes;
    let mut fields = page.fields.clone();
    match what {
        Ask::New => {}
        Ask::More => fields["next"] = json!(page.next),
        Ask::Again => {
            if page.tab == Tab::Conversations {
                let rest = page.wanted().saturating_sub(page.read.len());
                fields["limit"] = json!(rest.clamp(1, MOST));
            }
            if let Some(to) = &page.read_to {
                fields["next"] = json!(to);
            }
        }
    }
    let command = match page.tab {
        Tab::Conversations => "search",
        Tab::Notes => "search_memory",
    };
    app.read_now(ASKED, command, fields);
}

fn fields(app: &mut App, words: &str) -> Value {
    let mut fields = json!({"text": words});
    // A bot or a project that is gone is no place to look in.
    let here = match &app.search.choices.place {
        Place::Anywhere => true,
        Place::Bot(id) => app.state.bots.iter().any(|b| b.id == *id),
        Place::Project(id) => app.state.projects.iter().any(|p| p.id == *id),
    };
    if !here {
        app.search.choices.place = Place::Anywhere;
    }
    let choices = &app.search.choices;
    match &choices.place {
        Place::Anywhere => {}
        Place::Bot(id) => fields["bot"] = json!(id),
        Place::Project(id) => fields["projectId"] = json!(id),
    }
    if app.search.tab == Tab::Notes {
        fields["limit"] = json!(NOTES);
        return fields;
    }
    fields["limit"] = json!(PAGE);
    fields["sentence"] = json!(true);
    let days = match choices.time {
        Time::Any | Time::Between => None,
        Time::Week => Some(7),
        Time::Month => Some(30),
        Time::Year => Some(365),
    };
    if let Some(days) = days {
        fields["since"] = json!(app.now - days * DAY);
    }
    if choices.time == Time::Between {
        // In either order: the two days and what is between them.
        let (a, b) = (app.search.from.value(), app.search.to.value());
        fields["since"] = json!(starts(app, a.min(b), 0).max(0));
        fields["until"] = json!(starts(app, a.max(b), 1).max(0));
    }
    match choices.who {
        Who::Anyone => {}
        Who::Person => fields["kind"] = json!("user"),
        Who::Bot => fields["kind"] = json!("reply"),
    }
    if choices.no_archived {
        fields["archived"] = json!(false);
    }
    fields
}

/// What the service said since the last time. Run after every line taken in.
pub fn after_lines(app: &mut App, act: &mut Act) {
    let old = app.search.shown_at != app.state.changes;
    if old && app.state.listed {
        app.search.sweep(&app.state);
    }
    if app.screen != Screen::Search {
        return;
    }
    let Some(what) = app.search.asking else {
        let page = &mut app.search;
        if old && page.answered && !page.waiting && !page.due {
            page.due = true;
            act.after(AGAIN_SOON, SOON, |app: &mut App, _| {
                let page = &mut app.search;
                page.due = false;
                if page.answered && !page.waiting && page.asking.is_none() {
                    ask(app, Ask::Again);
                }
            });
        }
        return;
    };
    if let Some(said) = app.state.pages.get(ASKED).cloned() {
        app.state.unwatch(ASKED);
        // It may have what was deleted since it was asked for.
        if app.search.asked_at != app.state.changes && app.search.drops < DROPS {
            app.search.drops += 1;
            app.search.read.clear();
            app.search.read_to = None;
            send(app, what);
            return;
        }
        answer(app, act, what, said);
    } else if let Some(why) = app.state.pages.error(ASKED).map(str::to_owned) {
        app.state.unwatch(ASKED);
        let page = &mut app.search;
        page.asking = None;
        if what != Ask::More {
            page.clear();
        }
        page.failed = Some((why, what == Ask::More));
    } else if app.connected() && !app.state.pages.awaits(ASKED) {
        // The connection it was asked on is gone.
        ask(app, what);
    }
}

fn answer(app: &mut App, act: &mut Act, what: Ask, said: Value) {
    let page = &mut app.search;
    page.asking = None;
    if what == Ask::New {
        page.clear();
        page.needles = nav::needles(page.fields["text"].as_str().unwrap_or_default());
        act.scroll_to_row(LIST, 0, Align::Start);
    }
    // Of several parts, the first is the oldest.
    if what != Ask::More && page.read_to.is_none() {
        page.shown_at = page.asked_at;
    }
    page.answered = true;
    if page.tab == Tab::Notes {
        let found: SearchResults = serde_json::from_value(said).unwrap_or_default();
        page.keep_place(|page| page.notes = found.hits);
    } else {
        let found: Hits = serde_json::from_value(said).unwrap_or_default();
        if what == Ask::Again {
            page.read.extend(found.hits);
            if found.next.is_some() && page.read.len() < page.wanted() {
                page.read_to = found.next;
                send(app, Ask::Again);
                return;
            }
            page.next = found.next;
            page.read_to = None;
            let hits = std::mem::take(&mut page.read);
            page.replace(hits);
        } else {
            page.next = found.next;
            page.add(found.hits);
        }
    }
    app.search.drops = 0;
    app.search.sweep(&app.state);
}

// ---- The list ----

/// An arrow: the light goes `by` lines on and stays in sight.
pub fn step(app: &mut App, act: &mut Act, by: i32) {
    let page = &mut app.search;
    let mut to = page.at as i32 + by;
    while let Some(Line::Head(_)) = usize::try_from(to).ok().and_then(|i| page.lines.get(i)) {
        to += by;
    }
    let Some(to) = usize::try_from(to).ok().filter(|i| *i < page.lines.len()) else {
        // Past an end: the name over the first hit comes into view.
        act.scroll_to_row(LIST, page.at.saturating_sub(1), Align::Stretch);
        return;
    };
    page.at = to;
    act.scroll_to_row(LIST, to, Align::Stretch);
}

/// Enter: what is lit opens. Words that were only just typed are searched for first.
pub fn pick_chosen(app: &mut App, act: &mut Act) {
    if app.search.waiting {
        ask(app, Ask::New);
    } else if app.search.asking != Some(Ask::New) {
        pick(app, act, app.search.at);
    }
}

fn pick(app: &mut App, act: &mut Act, i: usize) {
    let page = &mut app.search;
    let Some(&line) = page.lines.get(i) else {
        return;
    };
    page.at = i;
    match line {
        Line::Head(_) => {}
        Line::Hit(g, h) => {
            let hit = page.groups[g].hits[h].clone();
            crate::talk::reach(app, act, &hit.bot, &hit.conversation, hit.seq);
            app.search.came = true;
        }
        Line::Rest(g) => {
            // The light is then on the first of those that came out.
            page.groups[g].open = true;
            page.lay_out();
        }
        Line::Note(n) => {
            let note = page.notes[n].clone();
            memory::open_hit(app, &note);
            app.search.came = true;
        }
        Line::More => {
            if page.asking != Some(Ask::More) {
                ask(app, Ask::More);
            }
        }
    }
}

/// A key that nothing in the page took: the list has the arrows and Enter also when the focus is
/// not in the box.
pub fn key(app: &mut App, act: &mut Act, name: &str) -> bool {
    match name {
        "ArrowDown" => step(app, act, 1),
        "ArrowUp" => step(app, act, -1),
        "Enter" => pick_chosen(app, act),
        _ => return false,
    }
    true
}

// ---- Drawing ----

/// The way back to what was found, in the bar of the chat a hit opened.
pub fn back(app: &App, k: &Tokens) -> Option<V> {
    app.search.came.then(|| {
        controls::icon(
            k,
            BACK,
            "Back to the search results",
            Glyph::ChevronLeft,
            false,
            false,
        )
        .on_press_with(|app: &mut App, act| show(app, act))
    })
}

/// What goes under the header, on the page's column.
fn column(content: V) -> V {
    col()
        .align(Align::Center)
        .pad_xy(SPACE_5, 0.0)
        .child(col().w_full().max_w(THREAD_W).child(content))
}

pub fn view(app: &App, cx: &Cx, k: &Tokens) -> V {
    let page = &app.search;
    let tabs = controls::segments(
        k,
        Segmented::new(
            "search-tab",
            "What is searched",
            ["Conversations", "Memory notes"],
        )
        .selected(Some(usize::from(page.tab == Tab::Notes)))
        .on_select(|app: &mut App, _, at| {
            turn_to(app, [Tab::Conversations, Tab::Notes][at]);
        }),
    );
    let header = pages::header(
        app,
        cx,
        k,
        pages::page_title(k, "Search"),
        pages::line(k, "Across all bots."),
        vec![tabs],
        None,
    );
    let field = forms::field(app, k, INPUT, "Search", "")
        .search()
        .value(&page.query)
        .placeholder("Search for words")
        .max_len(MAX_WORDS)
        .on_change(typed)
        .on_submit(pick_chosen)
        .on_key(|app, act, ev| {
            let m = ev.mods;
            ev.key != "Enter" && !(m.alt || m.cmd || m.ctrl || m.shift) && key(app, act, &ev.key)
        })
        .build(cx);
    let asked = col()
        .gap(SPACE_2)
        // Outside what scrolls: the first line is put at the top of that.
        .pad_edges(Edges {
            bottom: SPACE_2,
            ..Edges::default()
        })
        .child(field)
        .child(choices(app, cx, k))
        .child(status(app, k));
    col()
        .key("search:page")
        .enter(controls::arrive())
        .grow(1.0)
        .h(0.0)
        .child(header)
        .child(column(asked).shrink(0.0))
        .child(results(app, k))
}

fn choices(app: &App, cx: &Cx, k: &Tokens) -> V {
    let chosen = &app.search.choices;
    let mut places = vec![(String::new(), "All bots".to_owned())];
    for p in &app.state.projects {
        places.push((format!("project:{}", p.id), format!("Project: {}", p.name)));
    }
    for b in &app.state.bots {
        places.push((format!("bot:{}", b.id), b.name.clone()));
    }
    let options: Vec<(&str, &str)> = places.iter().map(|(v, w)| (&**v, &**w)).collect();
    let current = match &chosen.place {
        Place::Anywhere => String::new(),
        Place::Bot(id) => format!("bot:{id}"),
        Place::Project(id) => format!("project:{id}"),
    };
    let place = forms::select(
        app,
        cx,
        PLACE,
        "Bot or project",
        &options,
        &current,
        |app, value| {
            let place = match value.split_once(':') {
                Some(("bot", id)) => Place::Bot(id.to_owned()),
                Some((_, id)) => Place::Project(id.to_owned()),
                None => Place::Anywhere,
            };
            choose(app, |choices| choices.place = place);
        },
    )
    .w(CHIP_W);
    let line = wrap_row().gap(SPACE_2).align(Align::Center).child(place);
    if app.search.tab == Tab::Notes {
        return line;
    }
    let times = Time::ALL.map(|(_, value, words)| (value, words));
    let time = (Time::ALL.iter()).find(|t| t.0 == chosen.time);
    let time = forms::select(
        app,
        cx,
        TIME,
        "When",
        &times,
        time.map_or("", |t| t.1),
        |app, value| {
            let Some(&(time, ..)) = Time::ALL.iter().find(|t| t.1 == value) else {
                return;
            };
            if time == Time::Between && app.search.choices.time != time {
                let day = |ms| DateValue::parse_iso(&app.zone.iso_date(ms));
                if let (Some(from), Some(to)) = (day(app.now - 30 * DAY), day(app.now)) {
                    app.search.from = DatePickerModel::new(from);
                    app.search.to = DatePickerModel::new(to);
                }
            }
            choose(app, |choices| choices.time = time);
        },
    )
    .w(CHOICE_W);
    let whose = Who::ALL.map(|(_, value, words)| (value, words));
    let who = (Who::ALL.iter()).find(|w| w.0 == chosen.who);
    let who = forms::select(
        app,
        cx,
        WHO,
        "Who wrote it",
        &whose,
        who.map_or("", |w| w.1),
        |app, value| {
            if let Some(&(who, ..)) = Who::ALL.iter().find(|w| w.1 == value) {
                choose(app, |choices| choices.who = who);
            }
        },
    )
    .w(CONTROL_W_SHORT);
    let archived = forms::switch(
        k,
        ARCHIVED,
        "Archived too",
        !chosen.no_archived,
        true,
        |app| choose(app, |choices| choices.no_archived ^= true),
    );
    let line = line.child(time).child(who).child(archived);
    let days = (chosen.time == Time::Between).then(|| {
        wrap_row()
            .key("search:days")
            .enter(controls::arrive())
            .exit(controls::arrive())
            .gap(SPACE_2)
            .align(Align::Center)
            .pad_edges(Edges {
                top: SPACE_2,
                ..Edges::default()
            })
            .child(words("From", SIZE_UI, LEADING, k.fg_muted))
            .child(day(app, cx, k, FROM, "From", &app.search.from, |app| {
                &mut app.search.from
            }))
            .child(words("to", SIZE_UI, LEADING, k.fg_muted))
            .child(day(app, cx, k, TO, "To", &app.search.to, |app| {
                &mut app.search.to
            }))
    });
    col()
        .ease_height(controls::unfold())
        .child(line)
        .children(days)
}

/// A date that is typed, or picked from a calendar.
fn day(
    app: &App,
    cx: &Cx,
    k: &Tokens,
    key: &str,
    label: &str,
    model: &DatePickerModel,
    of: fn(&mut App) -> &mut DatePickerModel,
) -> V {
    let labels = CalendarLabels::new(
        [
            "January",
            "February",
            "March",
            "April",
            "May",
            "June",
            "July",
            "August",
            "September",
            "October",
            "November",
            "December",
        ],
        ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"],
    )
    .navigation("Previous month", "Next month")
    .year_navigation("Previous year", "Next year")
    .year_page_navigation("Earlier years", "Later years")
    .calendar("Pick a day")
    .segment_names("Year", "Month", "Day");
    let mut picker = DatePicker::new(key, label, model, of)
        .labels(&labels)
        .on_change(|app: &mut App, _, _| ask(app, Ask::New));
    if let Some(today) = DateValue::parse_iso(&app.zone.iso_date(app.now)) {
        picker = picker.today(today);
    }
    // The ring of who comes by the keys goes round the whole field.
    let parts = [0, 1, 2].map(|i| format!("{key}:seg:{i}"));
    let ring = cx.focus_visible() && parts.iter().any(|part| cx.is_focused(part));
    // The kit sets the digits 8 px and the picture of the calendar 11 px in from the frame: this
    // one, of the same fill, brings both to where the words of every field start.
    row()
        .fill(k.bg_field)
        .radius(RADIUS_M)
        .pad_start(SPACE_3 - 8.0)
        .pad_end(SPACE_3 - 11.0)
        .shadows(ring.then(|| Shadow::new(0.0, 0.0, 0.0, 2.0, k.accent)))
        .child(controls::kit_field(cx, |cx| picker.build(cx)))
}

/// How many were found so far, or that they are looked for.
fn status(app: &App, k: &Tokens) -> V {
    let page = &app.search;
    let n = match page.tab {
        Tab::Conversations => page.shown(),
        Tab::Notes => page.notes.len(),
    };
    let says = if page.waiting || page.asking == Some(Ask::New) {
        "Searching…".to_owned()
    } else if !page.query.trim().is_empty() && nav::search_words(&page.query).is_none() {
        "Type two letters or more.".to_owned()
    } else if n == 0 {
        String::new()
    } else {
        let results = if n == 1 { "result" } else { "results" };
        let more = if page.next.is_some() { " so far" } else { "" };
        format!("{n} {results}{more}")
    };
    words(says, SIZE_SMALL, LEADING_SMALL, k.fg_muted)
        .key(STATUS)
        .role(Role::Status)
        .min_h(LEADING_SMALL)
        .pad_xy(SPACE_3, 0.0)
}

fn results(app: &App, k: &Tokens) -> V {
    let page = &app.search;
    let body = if let Some((why, false)) = &page.failed {
        says(
            forms::error(k, &format!("Search failed: {why}")),
            Some(again(k, Ask::New)),
        )
    } else if !page.lines.is_empty() {
        found(app)
    } else if page.waiting || page.asking == Some(Ask::New) {
        el()
    } else if page.answered {
        let nothing = format!("Nothing matches “{}”.", page.query.trim());
        let sign = match page.tab {
            Tab::Conversations => Dotted::Chat,
            Tab::Notes => Dotted::Note,
        };
        controls::empty(k, "search:nothing", sign, &nothing).children(page.narrowed().then(|| {
            forms::action(k, WIDEN, "Take the choices off", Kind::Fill, true, true).on_press(widen)
        }))
    } else {
        el()
    };
    col()
        .key(RESULTS)
        .grow(1.0)
        .h(0.0)
        .scroll_y()
        .on_scroll_with(|app: &mut App, act, _| {
            if let Some(row) = app.search.put_back.take() {
                act.scroll_to_row(LIST, row, Align::Start);
            }
        })
        .align(Align::Center)
        .pad_edges(Edges {
            top: 0.0,
            right: SPACE_5,
            bottom: SPACE_5,
            left: SPACE_5,
        })
        .child(col().w_full().max_w(THREAD_W).child(body))
}

/// Words in the middle of the page with what can be done about them.
fn says(what: V, button: Option<V>) -> V {
    col()
        .align(Align::Center)
        .gap(SPACE_3)
        .pad(SPACE_5)
        .child(what)
        .children(button)
}

fn again(k: &Tokens, what: Ask) -> V {
    forms::action(k, AGAIN, "Try again", Kind::Fill, true, true)
        .on_press(move |app: &mut App| ask(app, what))
}

fn found(app: &App) -> V {
    let page = &app.search;
    let keys: Vec<String> = page.lines.iter().map(|&l| page.key_of(l)).collect();
    list(LIST, keys.len(), move |i| keys[i].clone(), line)
        .on_rows_in_view(|app: &mut App, rows| app.search.top = rows.start)
}

/// Line `i` of the list.
fn line(app: &App, cx: &Cx, i: usize) -> V {
    let k = &Tokens::of(cx.scheme());
    let page = &app.search;
    match page.lines[i] {
        Line::Head(g) => head(app, k, &page.groups[g], i == 0),
        Line::Hit(g, h) => {
            let hit = &page.groups[g].hits[h];
            let who = match hit.kind.as_str() {
                _ if hit.by_bot => "Another bot",
                "user" => "You",
                _ => bot_of(app, &hit.bot).map_or("The bot", |b| b.name.as_str()),
            };
            let when = conversations::when(hit.at_ms, app.now, &app.zone);
            let what = col()
                .gap(SPACE_0)
                .child(marked(k, &hit.snippet, &page.needles))
                .child(small(k, &format!("{who}, {when}")));
            pressed(app, k, i, &hit.snippet, INDENT, what)
        }
        Line::Rest(g) => {
            let rest = page.groups[g].hits.len() - FEW;
            let says = format!("Show {rest} more");
            pressed(app, k, i, &says, INDENT, small(k, &says))
        }
        Line::Note(n) => {
            let note = &page.notes[n];
            let when = conversations::when(note.modified_ms, app.now, &app.zone);
            let whose = memory::hit_owner_label(app, note);
            let what = col()
                .gap(SPACE_0)
                .child(words(&note.name, SIZE_UI, LEADING, k.fg).weight(WEIGHT_STRONG))
                .child(marked(k, &note.snippet, &page.needles))
                .child(small(k, &format!("{whose}, {when}")));
            pressed(app, k, i, &note.name, SPACE_3, what)
        }
        Line::More => match &page.failed {
            Some((why, _)) => says(
                forms::error(k, &format!("Search failed: {why}")),
                Some(again(k, Ask::More)),
            ),
            None => {
                let says = match page.asking {
                    Some(Ask::More) => "Searching…",
                    _ => "More results",
                };
                let what = words(says, SIZE_UI, LEADING, k.fg);
                pressed(app, k, i, says, INDENT, what)
            }
        },
    }
}

fn bot_of<'a>(app: &'a App, id: &str) -> Option<&'a Bot> {
    app.state.bots.iter().find(|b| b.id == id)
}

fn small(k: &Tokens, says: &str) -> V {
    words(says, SIZE_SMALL, LEADING_SMALL, k.fg_muted)
}

/// The name of a conversation over its hits, with whose it is.
fn head(app: &App, k: &Tokens, group: &Group, first: bool) -> V {
    let bot = bot_of(app, &group.bot);
    let title = match group.title.as_str() {
        "" => "Untitled",
        title => title,
    };
    let name = bot.map_or(group.bot.as_str(), |b| b.name.as_str());
    row()
        .gap(SPACE_2)
        .align(Align::Center)
        .pad_edges(Edges {
            top: if first { 0.0 } else { SPACE_4 },
            right: SPACE_3,
            bottom: SPACE_1,
            left: SPACE_3,
        })
        .child(
            row()
                .size(AVATAR, AVATAR)
                .shrink(0.0)
                .children(bot.map(|b| avatar(b, AVATAR, k))),
        )
        .child(
            words(title, SIZE_UI, LEADING, k.fg)
                .role(Role::Heading)
                .weight(WEIGHT_STRONG)
                .max_lines(1)
                .min_w(0.0)
                .shrink(1.0),
        )
        .child(small(k, name).max_lines(1).shrink(0.0))
        .children((group.archived).then(|| controls::tag(k, "Archived", weft_kit::Tone::Neutral)))
}

/// A line that is lit by the pointer and the arrows, and opens.
fn pressed(app: &App, k: &Tokens, i: usize, label: &str, start: f32, what: V) -> V {
    let page = &app.search;
    let lit = page.at == i;
    col()
        .role(Role::Button)
        .label(label)
        .selected(lit)
        .pad_edges(Edges {
            top: SPACE_2,
            right: SPACE_3,
            bottom: SPACE_2,
            left: start,
        })
        .radius(RADIUS_M)
        .cursor(weft::Cursor::Pointer)
        .children(lit.then(|| controls::chosen(k, LIST, &page.key_of(page.lines[i]))))
        .child(what)
        .on_pointer_move_with(move |app: &mut App, act, _| {
            if app.search.pointer.moved(act) {
                app.search.at = i;
            }
        })
        .on_press_with(move |app: &mut App, act| pick(app, act, i))
}

/// A sentence with the words that were looked for marked in it.
fn marked(k: &Tokens, text: &str, needles: &[String]) -> V {
    let mut spans = Vec::new();
    let mut done = 0;
    for at in nav::marked(text, needles) {
        spans.push(span(&text[done..at.start]));
        spans.push(span(&text[at.clone()]).background(k.mark.with_alpha(0.32)));
        done = at.end;
    }
    spans.push(span(&text[done..]));
    rich(spans)
        .font_size(SIZE_UI)
        .line_height(LEADING)
        .color(k.fg)
}
