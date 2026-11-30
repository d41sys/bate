//! What the window holds between two frames: the state the service's lines make, the connection,
//! and what only this window knows (what is typed, what is folded open, what is pointed at).
//!
//! Lines from the service reach the state in [`App::take_in`], which the window runs when the
//! bridge's thread has a line for it (`window::prepare` joins the two through weft's `Proxy`): a
//! window that nothing is sent to draws no frame.

use crate::attention;
use crate::bridge::Bridge;
use crate::chat::{self, Item, Shown};
use crate::nav;
use crate::state::{Bot, Connection, State};
use crate::times::{Calendar, Fixed};
use crate::zone::Zone;
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use weft::{Act, KeyEvent};
use weft_md::Markdown;

/// The key of the message box.
pub const COMPOSER: &str = "composer";
/// The key of the box the message box is in: its ring is stronger while the focus is in it.
pub const BOX: &str = "box";
/// The key of the conversation's scroller.
pub const LOG: &str = "log";
/// The key of the button that stops a turn.
pub const STOP: &str = "stop";
/// The key of the button that sends the message.
pub const SEND: &str = "send";

/// The longest text of a call's arguments or output that is drawn: a bot's output is data, and a
/// megabyte of it must not become a megabyte of laid-out text.
pub const SHOWN_CHARS: usize = 20_000;

/// What the sheet shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    /// The open bot's conversation.
    Chat,
    /// The conversations that are not idle, in groups.
    Activity,
}

/// What one window holds.
pub struct App {
    pub state: State,
    bridge: Bridge,
    pub zone: Zone,
    /// Now, in Unix milliseconds, as the times of the conversation are said against.
    pub now: i64,
    /// `now` follows the system's clock (a window), or stays as it was given (a picture).
    follow_clock: bool,
    /// What the conversation shows, folded: runs of calls are one row. Made again when `state`'s
    /// items change.
    pub shown: Vec<Shown>,
    /// The messages that are the first of their day: they say the day too.
    pub days: BTreeSet<i64>,
    made_from: u64,
    /// The Markdown of the replies that were drawn lately: one that streams adds to what is there.
    pub markdown: RefCell<Replies>,
    /// Runs and calls the person opened or folded, by the id of their first entry.
    pub runs: HashMap<i64, bool>,
    pub calls: HashMap<i64, bool>,
    /// Long messages the person opened.
    pub whole: HashMap<i64, bool>,
    /// What is typed in the message box.
    pub text: String,
    nonce_prefix: String,
    sent: u64,
    was_loaded: bool,
    /// The conversation was shown just now: its scroller goes to its end.
    pub to_end: bool,
    /// What the sheet shows.
    pub screen: Screen,
}

impl App {
    /// `want` is a bot to open as soon as the service answers; `now` is the moment the times are
    /// said against, or `None` to follow the system's clock.
    pub fn new(bridge: Bridge, zone: Zone, now: Option<i64>, want: Option<&str>) -> App {
        let started = system_ms();
        let mut app = App {
            state: State::new(),
            bridge,
            zone,
            now: now.unwrap_or(started),
            follow_clock: now.is_none(),
            shown: Vec::new(),
            days: BTreeSet::new(),
            made_from: u64::MAX,
            markdown: RefCell::new(Replies::default()),
            runs: HashMap::new(),
            calls: HashMap::new(),
            whole: HashMap::new(),
            text: String::new(),
            nonce_prefix: format!("w{}-{started:x}", std::process::id()),
            sent: 0,
            was_loaded: false,
            to_end: false,
            screen: Screen::Chat,
        };
        if let Some(bot) = want {
            app.open(bot);
        }
        app
    }

    pub fn bridge(&self) -> &Bridge {
        &self.bridge
    }

    /// Takes in every line that has come, and scrolls the conversation to its end if it was just
    /// shown.
    pub fn take_in(&mut self, act: &mut Act) {
        while let Some(line) = self.bridge.try_recv() {
            let requests = self.state.line(&line);
            self.send_all(requests);
        }
        if self.follow_clock {
            self.now = system_ms();
        }
        self.refold();
        if self.state.loaded && !self.was_loaded {
            self.to_end = true;
        }
        self.was_loaded = self.state.loaded;
        if std::mem::take(&mut self.to_end) {
            act.scroll_to_end(LOG);
        }
    }

    fn send_all(&mut self, lines: Vec<String>) {
        for line in lines {
            if let Err(e) = self.bridge.send(&line) {
                self.state.error = Some(e);
            }
        }
    }

    /// Makes `shown` and `days` again if the conversation's items changed.
    fn refold(&mut self) {
        if self.made_from == self.state.revision {
            return;
        }
        self.made_from = self.state.revision;
        self.shown = chat::fold(&self.state.items);
        self.days = chat::day_starts(&self.state.items, &self.zone);
    }

    /// The bot the person has open.
    pub fn bot(&self) -> Option<&Bot> {
        let open = self.state.open.as_ref()?;
        self.state.bots.iter().find(|b| b.id == open.bot)
    }

    /// The mark that the bot works shows under the last message, unless that is a run of calls,
    /// which says so itself.
    pub fn show_working(&self) -> bool {
        self.working() && !matches!(self.shown.last(), Some(Shown::Run { .. }))
    }

    /// The bot works: a turn runs in the conversation shown, or the service says it is busy.
    pub fn working(&self) -> bool {
        self.state.running || self.bot().is_some_and(|b| b.busy)
    }

    /// The person opens `bot`.
    pub fn open(&mut self, bot: &str) {
        let shown = std::mem::replace(&mut self.screen, Screen::Chat);
        if shown == Screen::Chat && self.state.open.as_ref().is_some_and(|o| o.bot == bot) {
            return;
        }
        if self.state.open.as_ref().is_some_and(|o| o.bot == bot) {
            // Back from another screen to the conversation that was open: it is still read.
            self.to_end = true;
            return;
        }
        let requests = self.state.open(bot, None);
        self.send_all(requests);
        self.forget_view();
        self.text.clear();
        self.refold();
        self.was_loaded = false;
    }

    /// The person opens `conversation` of `bot`: one of the open bot's in the sidebar, or one a
    /// card of Activity names.
    pub fn open_conversation(&mut self, bot: &str, conversation: &str) {
        let shown = std::mem::replace(&mut self.screen, Screen::Chat);
        let same = self
            .state
            .open
            .as_ref()
            .is_some_and(|o| o.bot == bot && o.conversation.as_deref() == Some(conversation));
        if same {
            if shown != Screen::Chat {
                self.to_end = true;
            }
            return;
        }
        let requests = self.state.open(bot, Some(conversation));
        self.send_all(requests);
        self.forget_view();
        self.text.clear();
        self.refold();
        self.was_loaded = false;
    }

    /// The person shows what needs them.
    pub fn activity(&mut self) {
        self.screen = Screen::Activity;
    }

    /// How many conversations wait for the person: the sidebar's count.
    pub fn needs(&self) -> usize {
        self.state
            .attention
            .as_deref()
            .map_or(0, attention::needs_count)
    }

    /// What the open conversation drew is no longer wanted: another is about to be shown.
    fn forget_view(&mut self) {
        self.markdown.borrow_mut().clear();
        self.runs.clear();
        self.calls.clear();
        self.whole.clear();
    }

    /// The person starts a new conversation with the open bot.
    pub fn new_conversation(&mut self) {
        self.screen = Screen::Chat;
        let requests = self.state.new_conversation();
        self.send_all(requests);
        self.forget_view();
    }

    /// The person sends what is in the message box. While the bot works the service queues the
    /// message, or, with `steer`, it goes into the turn that runs (not for an installed agent,
    /// which cannot take it). A message while a question waits denies the question: "not this,
    /// do that", and the bot reads it as a steer. True when it went.
    pub fn submit(&mut self, steer: bool) -> bool {
        let text = self.text.trim().to_owned();
        let Some(bot) = self.bot() else {
            return false;
        };
        if text.is_empty() || bot.paused || self.state.open.is_none() {
            return false;
        }
        let agent = bot.agent.as_ref().is_some_and(|a| !a.is_empty());
        let working = self.working();
        let instead = !self.state.questions.is_empty() && !agent;
        let mut requests = Vec::new();
        if instead {
            let denied: Vec<String> = self
                .state
                .questions
                .iter()
                .filter(|q| q.options.iter().any(|o| o == "Deny"))
                .map(|q| q.question.clone())
                .collect();
            for question in denied {
                requests.extend(self.state.answer(&question, "Deny"));
            }
        }
        if (steer && working && !agent) || instead {
            requests.extend(self.state.steer(&text));
        } else {
            self.sent += 1;
            let nonce = format!("{}-{}", self.nonce_prefix, self.sent);
            requests.extend(self.state.send(&text, &nonce));
        }
        if requests.is_empty() {
            return false;
        }
        self.send_all(requests);
        self.text.clear();
        self.to_end = true;
        true
    }

    /// The person answers a question of the open conversation.
    pub fn answer(&mut self, question: &str, choice: &str) {
        let requests = self.state.answer(question, choice);
        self.send_all(requests);
    }

    /// The person answers a question on a card of Activity, which may be of any conversation.
    pub fn answer_in(&mut self, bot: &str, conversation: &str, question: &str, choice: &str) {
        let requests = self.state.answer_in(bot, conversation, question, choice);
        self.send_all(requests);
    }

    /// The person takes a message out of the queue.
    pub fn remove_queued(&mut self, nonce: &str) {
        let requests = self.state.remove_queued(nonce);
        self.send_all(requests);
    }

    /// Escape denies the question that waits (the first one, when it has a Deny), else stops a
    /// bot that works. True when it did one of them.
    pub fn escape(&mut self) -> bool {
        if self.screen != Screen::Chat {
            return false;
        }
        if let Some(question) = self.state.questions.first()
            && question.options.iter().any(|o| o == "Deny")
        {
            let id = question.question.clone();
            self.answer(&id, "Deny");
            return true;
        }
        let working = self.working();
        self.stop();
        working
    }

    /// ⌘Enter allows the question that waits once: a chord, so that a stray Enter cannot approve.
    /// True when there was one to allow.
    pub fn approve(&mut self) -> bool {
        if self.screen != Screen::Chat {
            return false;
        }
        let Some(question) = self.state.questions.first() else {
            return false;
        };
        if !question.options.iter().any(|o| o == "Approve") || question.secret.is_some() {
            return false;
        }
        let id = question.question.clone();
        self.answer(&id, "Approve");
        true
    }

    /// A key pressed in the message box, before the box reads it: ⌘Enter allows the question that
    /// waits (else the box's own ⌘Enter sends), ⌥Enter puts the message into the turn that runs.
    pub fn composer_key(&mut self, act: &mut Act, ev: &KeyEvent) -> bool {
        if ev.key != "Enter" {
            return false;
        }
        let m = ev.mods;
        if m.shift || m.ctrl {
            return false;
        }
        if m.cmd && !m.alt {
            return self.approve();
        }
        if m.alt && !m.cmd {
            if self.submit(true) {
                act.scroll_to_end(LOG);
            }
            return true;
        }
        false
    }

    /// The person stops the turn that runs.
    pub fn stop(&mut self) {
        if self.working() {
            let requests = self.state.stop();
            self.send_all(requests);
        }
    }

    /// The bot `by` places from the open one in the sidebar's order, as ⌘[ and ⌘] go.
    pub fn step(&mut self, by: i32) {
        let target = {
            let list = nav::shown_bots(&self.state.bots, &self.state.projects);
            let from = self.state.open.as_ref().map(|o| o.bot.as_str());
            nav::step_bot(&list, from, by).map(|b| b.id.clone())
        };
        if let Some(id) = target {
            self.open(&id);
        }
    }

    /// The bot at place `n` (from 1) of the sidebar's order, as ⌘1 to ⌘9 go.
    pub fn nth(&mut self, n: usize) {
        let target = nav::shown_bots(&self.state.bots, &self.state.projects)
            .get(n.wrapping_sub(1))
            .map(|b| b.id.clone());
        if let Some(id) = target {
            self.open(&id);
        }
    }

    /// Whether the message `id` was written on a different day from the one before it.
    pub fn first_of_day(&self, id: i64) -> bool {
        self.days.contains(&id)
    }

    /// When a message was sent, short: the clock, with the day first for the first of a day.
    pub fn said_at(&self, item: &Item) -> Option<String> {
        let Item::User(said) = item else { return None };
        let at = said.at?;
        let clock = self.zone.clock(at);
        Some(if self.first_of_day(said.id) {
            format!("{} {clock}", crate::times::day(&self.zone, at, self.now))
        } else {
            clock
        })
    }

    pub fn connected(&self) -> bool {
        self.state.connection == Connection::Connected
    }
}

/// How many replies' Markdown are kept before the ones drawn longest ago are let go.
const REPLIES_KEPT: usize = 128;

/// The Markdown of replies by the id of their message. A conversation of thousands of messages
/// draws a screenful at a time, so only the replies drawn lately are kept; one that scrolls into
/// view again is parsed again.
#[derive(Default)]
pub struct Replies {
    kept: HashMap<i64, (u64, Markdown<App>)>,
    tick: u64,
}

impl Replies {
    /// The Markdown of reply `id`, made by `make` when there is none.
    pub fn get(&mut self, id: i64, make: impl FnOnce() -> Markdown<App>) -> &mut Markdown<App> {
        self.tick += 1;
        if !self.kept.contains_key(&id) && self.kept.len() >= 2 * REPLIES_KEPT {
            let mut ticks: Vec<u64> = self.kept.values().map(|(t, _)| *t).collect();
            ticks.sort_unstable();
            let oldest_kept = ticks[ticks.len() - REPLIES_KEPT];
            self.kept.retain(|_, (t, _)| *t >= oldest_kept);
        }
        let entry = self.kept.entry(id).or_insert_with(|| (0, make()));
        entry.0 = self.tick;
        &mut entry.1
    }

    pub fn clear(&mut self) {
        self.kept.clear();
    }

    pub fn len(&self) -> usize {
        self.kept.len()
    }

    pub fn is_empty(&self) -> bool {
        self.kept.is_empty()
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.bridge.stop();
    }
}

/// The system's clock, in Unix milliseconds.
pub fn system_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// A moment for pictures and tests, so that "Today" and the clock read the same every time.
pub fn picture_now() -> i64 {
    Fixed(0).ms(2026, 11, 30, 21, 45)
}
