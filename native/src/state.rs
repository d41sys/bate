//! What one window shows, and how it follows the service (PROTOCOL.md, "Window ⇄ service").
//!
//! `State` holds no socket and no clock. A line from the service goes into [`State::line`], which
//! updates the state and returns the lines to send next; the person's wishes are the intent methods
//! (`open`, `send`, `stop`, `new_conversation`), which return the lines to send as well. Whoever
//! owns the [`Bridge`](crate::bridge::Bridge) sends them. Each request gets an id here, and a reply
//! is matched to what it was asked for by that id, never by order.

use crate::chat::{self, Entry, Item, Row};
use crate::conversations::Conversation;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};

/// The protocol the window speaks.
const PROTOCOL: u64 = 1;
/// How many of a conversation's newest entries `open_bot` is asked for.
const PAGE: usize = 2000;

/// A bot as the service lists it (`Bot` in PROTOCOL.md). Fields the service leaves out are empty;
/// fields this version does not know are ignored.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Bot {
    pub id: String,
    pub name: String,
    pub created_at: i64,
    pub running: bool,
    pub busy: bool,
    /// A question of it is open: it waits for the person.
    pub waiting: bool,
    pub paused: bool,
    pub whole_disk: bool,
    /// The hosts its commands may reach; `None`: any.
    pub network: Option<Vec<String>>,
    pub agent: Option<Vec<String>>,
    pub browser_taken: bool,
    pub instructions: String,
    pub step_limit: u32,
    pub web_search: bool,
    /// `off`, `own`, `model` or `bot`.
    pub check: String,
    pub check_model: String,
    pub check_bot: String,
    pub check_broken: Option<String>,
    pub avatar: String,
    /// `#rrggbb`; empty: none.
    pub color: String,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub project: Option<BotProject>,
}

/// The project a bot is in.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default)]
pub struct BotProject {
    pub id: String,
    pub name: String,
}

/// A project as the service lists it (`Project` in `types.ts`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Project {
    pub id: String,
    pub name: String,
    pub folder: String,
    /// The ids of the bots in it.
    pub bots: Vec<String>,
    pub lead: Option<String>,
    pub instructions: Option<String>,
    pub hosts: Option<Vec<String>>,
    pub connector: Option<ProjectConnector>,
    pub workplace: Option<String>,
    pub connector_error: Option<String>,
}

/// The program a project runs once for all its bots.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default)]
pub struct ProjectConnector {
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
}

/// Whether the service has taken this window's `hello`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Connection {
    /// No service has said `hello` yet, or its `hello` waits for its reply. Nothing is sent but `hello`.
    Connecting,
    /// The service took the `hello`; the window may ask.
    Connected,
}

/// The conversation the person has open. `conversation` is `None` until the service says which one
/// it is: a bot is opened at its current one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Open {
    pub bot: String,
    pub conversation: Option<String>,
}

#[derive(Debug)]
pub struct State {
    pub connection: Connection,
    pub projects: Vec<Project>,
    pub bots: Vec<Bot>,
    /// Both lists, of bots and of projects, have come since the last `hello`: until then the
    /// sidebar's order may still change.
    pub listed: bool,
    pub open: Option<Open>,
    /// What the open conversation shows, as `chat` makes it from the transcript.
    pub items: Vec<Item>,
    /// Changes whenever `items` does, so that what is made from them is made again only then.
    pub revision: u64,
    /// The open bot's conversations, as `list_conversations` gave them.
    pub conversations: Vec<Conversation>,
    /// The open conversation has a turn that runs.
    pub running: bool,
    /// Older entries than `items` come from exist.
    pub more: bool,
    /// The bots whose turn ended while their conversation was not open: a reply not yet seen.
    pub unread: HashSet<String>,
    /// The open conversation's history has come: until then an empty `items` is not "nothing said".
    pub loaded: bool,
    /// The words of the last request the service refused, or of the last answer that made no sense;
    /// cleared by a new `hello` and by `open`.
    pub error: Option<String>,

    bots_came: bool,
    projects_came: bool,
    next_id: u64,
    /// What each request that has no reply yet was for.
    asked: HashMap<u64, Asked>,
    /// The newest request of each kind that may be asked again: an older one's reply is dropped.
    latest: HashMap<Slot, u64>,
    /// The `open_bot` of `latest` has no reply yet.
    opening: bool,
    /// Entries that came while it waited, of the open bot, with their conversation.
    live: Vec<(String, Row)>,
}

#[derive(Debug)]
enum Asked {
    Hello,
    Bots,
    Projects,
    Conversations {
        bot: String,
    },
    Open,
    NewConversation {
        bot: String,
    },
    /// `prompt`, `abort`: nothing to do with the reply but keep a refusal.
    Other,
}

/// The requests whose reply replaces what the last one gave.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Slot {
    Bots,
    Projects,
    Conversations,
    Open,
}

impl Asked {
    fn slot(&self) -> Option<Slot> {
        match self {
            Asked::Bots => Some(Slot::Bots),
            Asked::Projects => Some(Slot::Projects),
            Asked::Conversations { .. } => Some(Slot::Conversations),
            Asked::Open => Some(Slot::Open),
            Asked::Hello | Asked::NewConversation { .. } | Asked::Other => None,
        }
    }
}

#[derive(Deserialize)]
struct Opened {
    conversation: String,
    history: Vec<Row>,
    #[serde(default)]
    more: bool,
}

#[derive(Deserialize)]
struct Listed {
    #[serde(default)]
    bots: Vec<Bot>,
    #[serde(default)]
    projects: Vec<Project>,
    #[serde(default)]
    conversations: Vec<Conversation>,
}

#[derive(Deserialize)]
struct Made {
    conversation: String,
}

impl Default for State {
    fn default() -> Self {
        State::new()
    }
}

impl State {
    pub fn new() -> State {
        State {
            connection: Connection::Connecting,
            projects: Vec::new(),
            bots: Vec::new(),
            open: None,
            items: Vec::new(),
            revision: 0,
            conversations: Vec::new(),
            running: false,
            more: false,
            unread: HashSet::new(),
            listed: false,
            bots_came: false,
            projects_came: false,
            loaded: false,
            error: None,
            next_id: 0,
            asked: HashMap::new(),
            latest: HashMap::new(),
            opening: false,
            live: Vec::new(),
        }
    }

    /// One line from the service: updates the state and returns the request lines to send next.
    /// A line that is not JSON, or of a type this window does not know, changes nothing.
    pub fn line(&mut self, line: &str) -> Vec<String> {
        let Ok(frame) = serde_json::from_str::<Value>(line) else {
            return Vec::new();
        };
        let bot = frame["bot"].as_str().map(str::to_owned);
        match frame["type"].as_str() {
            Some("hello") => self.service_hello(&frame),
            Some("response") => self.response(frame),
            Some("bots_changed") => vec![self.ask_bots()],
            Some("projects_changed") => vec![self.ask_bots(), self.ask_projects()],
            Some("conversations_changed") => match bot {
                Some(bot) if self.is_open(&bot) => vec![self.ask_conversations(&bot)],
                _ => Vec::new(),
            },
            Some("history_changed") => {
                // Only the conversation that is open: its entries were removed, so read it again.
                let same = self.open.as_ref().is_some_and(|open| {
                    bot.as_deref() == Some(&open.bot)
                        && open.conversation.is_some()
                        && open.conversation.as_deref() == frame["conversation"].as_str()
                });
                if same {
                    vec![self.ask_open()]
                } else {
                    Vec::new()
                }
            }
            Some("transcript") => {
                let looking = self.open.as_ref().map(|open| open.bot.as_str());
                if crate::nav::ends_unseen(&frame, looking)
                    && let Some(bot) = bot
                {
                    self.unread.insert(bot);
                }
                self.transcript(frame);
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    /// The person opens `bot`, at `conversation` or, with `None`, at the bot's current one.
    /// Asked before the service has taken the `hello`, it is remembered and asked then.
    pub fn open(&mut self, bot: &str, conversation: Option<&str>) -> Vec<String> {
        if !self.is_open(bot) {
            self.conversations.clear();
        }
        self.unread.remove(bot);
        self.open = Some(Open {
            bot: bot.to_owned(),
            conversation: conversation.map(str::to_owned),
        });
        self.items.clear();
        self.revision += 1;
        self.running = false;
        self.more = false;
        self.loaded = false;
        self.error = None;
        // A reply to an earlier open is no longer wanted, even before this one is asked.
        self.opening = false;
        self.live.clear();
        self.latest.remove(&Slot::Open);
        if self.connection != Connection::Connected {
            return Vec::new();
        }
        vec![self.ask_open(), self.ask_conversations(bot)]
    }

    /// The person sends `text` to the open conversation; `nonce` is new for each message (the
    /// service sends a nonce to the engine once).
    pub fn send(&mut self, text: &str, nonce: &str) -> Vec<String> {
        let Some(mut fields) = self.target() else {
            return Vec::new();
        };
        fields["nonce"] = json!(nonce);
        fields["text"] = json!(text);
        vec![self.request(Asked::Other, "prompt", fields)]
    }

    /// The person stops the turn that runs.
    pub fn stop(&mut self) -> Vec<String> {
        let Some(open) = self.connected_open() else {
            return Vec::new();
        };
        let fields = json!({"bot": open.bot});
        vec![self.request(Asked::Other, "abort", fields)]
    }

    /// The person starts a new conversation with the open bot; the one the service makes is opened
    /// when it answers.
    pub fn new_conversation(&mut self) -> Vec<String> {
        let Some(open) = self.connected_open() else {
            return Vec::new();
        };
        let fields = json!({"bot": open.bot});
        vec![self.request(
            Asked::NewConversation { bot: open.bot },
            "new_conversation",
            fields,
        )]
    }

    fn is_open(&self, bot: &str) -> bool {
        self.open.as_ref().is_some_and(|open| open.bot == bot)
    }

    /// The open bot, when there is one and the service can be asked; else the person is told.
    fn connected_open(&mut self) -> Option<Open> {
        let open = self.open.clone()?;
        if self.connection != Connection::Connected {
            self.error = Some("not connected to the service".to_owned());
            return None;
        }
        Some(open)
    }

    /// `bot` and `conversation` of the open conversation, as the requests that name it spell them.
    fn target(&mut self) -> Option<Value> {
        let open = self.connected_open()?;
        let mut fields = json!({"bot": open.bot});
        if let Some(conversation) = open.conversation {
            fields["conversation"] = json!(conversation);
        }
        Some(fields)
    }

    /// A request line with the next id; the id is remembered with what it is for.
    fn request(&mut self, asked: Asked, command: &str, fields: Value) -> String {
        self.next_id += 1;
        let id = self.next_id;
        if let Some(slot) = asked.slot() {
            self.latest.insert(slot, id);
        }
        self.asked.insert(id, asked);
        let mut frame = match fields {
            Value::Object(fields) => fields,
            _ => Map::new(),
        };
        frame.insert("id".to_owned(), id.into());
        frame.insert("type".to_owned(), command.into());
        Value::Object(frame).to_string()
    }

    fn ask_bots(&mut self) -> String {
        self.request(Asked::Bots, "list_bots", json!({}))
    }

    fn ask_projects(&mut self) -> String {
        self.request(Asked::Projects, "list_projects", json!({}))
    }

    fn ask_conversations(&mut self, bot: &str) -> String {
        let asked = Asked::Conversations {
            bot: bot.to_owned(),
        };
        self.request(asked, "list_conversations", json!({"bot": bot}))
    }

    /// Reads the open conversation (again); what comes meanwhile is kept for its reply.
    fn ask_open(&mut self) -> String {
        let open = self.open.clone().expect("a conversation is open");
        let mut fields = json!({"bot": open.bot, "limit": PAGE});
        if let Some(conversation) = open.conversation {
            fields["conversation"] = json!(conversation);
        }
        self.opening = true;
        self.live.clear();
        self.request(Asked::Open, "open_bot", fields)
    }

    /// The service's own `hello`, which starts every connection, the first and each one after it.
    fn service_hello(&mut self, frame: &Value) -> Vec<String> {
        if let Some(protocols) = frame["protocols"].as_array()
            && !protocols.iter().any(|p| p.as_u64() == Some(PROTOCOL))
        {
            self.error = Some("the service does not speak this window's protocol".to_owned());
            return Vec::new();
        }
        // Nothing asked on the old connection is answered on this one.
        self.connection = Connection::Connecting;
        self.asked.clear();
        self.latest.clear();
        self.opening = false;
        self.live.clear();
        self.error = None;
        vec![self.request(Asked::Hello, "hello", json!({"protocol": PROTOCOL}))]
    }

    fn response(&mut self, mut frame: Value) -> Vec<String> {
        let Some(id) = frame["id"].as_u64() else {
            return Vec::new();
        };
        let Some(asked) = self.asked.remove(&id) else {
            return Vec::new();
        };
        // A reply to a request that was asked again since says nothing of the present.
        if let Some(slot) = asked.slot()
            && self.latest.get(&slot) != Some(&id)
        {
            return Vec::new();
        }
        if matches!(asked, Asked::Open) {
            self.opening = false;
        }
        if frame["success"] != true {
            let text = frame["error"]
                .as_str()
                .unwrap_or("the service refused the request");
            self.error = Some(text.to_owned());
            self.live.clear();
            return Vec::new();
        }
        let data = frame["data"].take();
        match asked {
            Asked::Hello => {
                self.connection = Connection::Connected;
                (self.listed, self.bots_came, self.projects_came) = (false, false, false);
                let mut lines = vec![self.ask_bots(), self.ask_projects()];
                if let Some(open) = self.open.clone() {
                    lines.push(self.ask_open());
                    lines.push(self.ask_conversations(&open.bot));
                }
                lines
            }
            Asked::Bots => {
                if let Some(listed) = self.read::<Listed>("list_bots", data) {
                    self.bots = listed.bots;
                }
                self.bots_came = true;
                self.listed = self.bots_came && self.projects_came;
                Vec::new()
            }
            Asked::Projects => {
                if let Some(listed) = self.read::<Listed>("list_projects", data) {
                    self.projects = listed.projects;
                }
                self.projects_came = true;
                self.listed = self.bots_came && self.projects_came;
                Vec::new()
            }
            Asked::Conversations { bot } => {
                if self.is_open(&bot)
                    && let Some(listed) = self.read::<Listed>("list_conversations", data)
                {
                    self.conversations = listed.conversations;
                }
                Vec::new()
            }
            Asked::Open => {
                // `live` holds what came since the request; `opened` weighs it against the history.
                if let Some(opened) = self.read::<Opened>("open_bot", data) {
                    self.opened(opened);
                }
                Vec::new()
            }
            Asked::NewConversation { bot } => {
                if !self.is_open(&bot) {
                    return Vec::new();
                }
                let Some(made) = self.read::<Made>("new_conversation", data) else {
                    return Vec::new();
                };
                self.open(&bot, Some(&made.conversation))
            }
            Asked::Other => Vec::new(),
        }
    }

    /// The data of a reply, or the person's error text when it is not what the command gives.
    fn read<T: DeserializeOwned>(&mut self, command: &str, data: Value) -> Option<T> {
        match serde_json::from_value(data) {
            Ok(read) => Some(read),
            Err(e) => {
                self.error = Some(format!("the answer to {command} was not understood: {e}"));
                None
            }
        }
    }

    /// The history of the open conversation has come.
    fn opened(&mut self, opened: Opened) {
        let Opened {
            conversation,
            history,
            more,
        } = opened;
        let last = history.last().map_or(0, |row| row.seq);
        let mut rows = history;
        // What came while the reply was awaited may be in it or not.
        let live = std::mem::take(&mut self.live);
        rows.extend(
            live.into_iter()
                .filter(|(of, row)| *of == conversation && row.seq > last)
                .map(|(_, row)| row),
        );
        self.items = chat::build(&rows);
        self.revision += 1;
        self.running = rows.iter().rev().find_map(turn_runs).unwrap_or(false);
        self.more = more;
        self.loaded = true;
        if let Some(open) = &mut self.open {
            open.conversation = Some(conversation);
        }
    }

    /// An entry of a conversation: shown if it is the open one's.
    fn transcript(&mut self, frame: Value) {
        let Some(open) = &self.open else {
            return;
        };
        if frame["bot"].as_str() != Some(&open.bot) {
            return;
        }
        let Some(of) = frame["conversation"].as_str().map(str::to_owned) else {
            return;
        };
        let Ok(row) = serde_json::from_value::<Row>(frame) else {
            return;
        };
        if self.opening {
            // The conversation may not be known yet; the reply sorts it out.
            if open.conversation.as_deref().is_none_or(|open| open == of) {
                self.live.push((of, row));
            }
        } else if open.conversation.as_deref() == Some(&of) {
            if let Some(running) = turn_runs(&row) {
                self.running = running;
            }
            chat::push(&mut self.items, &row);
            self.revision += 1;
        }
    }
}

/// What an entry says of the turn: it began (`true`) or ended (`false`); `None` for any other.
fn turn_runs(row: &Row) -> Option<bool> {
    match row.entry {
        Entry::TurnStart { .. } => Some(true),
        Entry::TurnEnd { .. } => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The service's `hello` and its reply to the window's: a connected state.
    fn connected() -> State {
        let mut state = State::new();
        let sent = state.line(r#"{"type":"hello","app":"appd","protocols":[1],"pid":7}"#);
        assert_eq!(sent.len(), 1);
        let hello = request(&sent[0]);
        assert_eq!(hello["type"], "hello");
        assert_eq!(hello["protocol"], 1);
        let asked = state.line(&ok(&hello, json!({"protocol": 1})));
        assert_eq!(commands(&asked), ["list_bots", "list_projects"]);
        state
    }

    fn request(line: &str) -> Value {
        serde_json::from_str(line).unwrap()
    }

    fn commands(lines: &[String]) -> Vec<String> {
        lines
            .iter()
            .map(|line| request(line)["type"].as_str().unwrap().to_owned())
            .collect()
    }

    /// The one request of `command` among `lines`.
    fn find(lines: &[String], command: &str) -> Value {
        let mut found = lines
            .iter()
            .map(|l| request(l))
            .filter(|r| r["type"] == command);
        let one = found
            .next()
            .unwrap_or_else(|| panic!("no {command} in {lines:?}"));
        assert!(found.next().is_none(), "two {command} in {lines:?}");
        one
    }

    fn ok(request: &Value, data: Value) -> String {
        json!({"id": request["id"], "type": "response", "command": request["type"], "success": true, "data": data})
            .to_string()
    }

    fn refused(request: &Value, error: &str) -> String {
        json!({"id": request["id"], "type": "response", "command": request["type"], "success": false, "error": error, "code": "bad_request"})
            .to_string()
    }

    fn row(conversation: &str, seq: i64, entry: Value) -> String {
        json!({"type": "transcript", "bot": "b1", "conversation": conversation, "seq": seq, "at": seq * 1000, "entry": entry})
            .to_string()
    }

    fn entry(seq: i64, entry: Value) -> Value {
        json!({"seq": seq, "at": seq * 1000, "entry": entry})
    }

    fn history(conversation: &str, entries: Vec<Value>) -> Value {
        json!({"bot": {"id": "b1"}, "conversation": conversation, "history": entries, "more": false, "questions": [], "queue": []})
    }

    /// Connected, with bot `b1` open at conversation `c1` holding the prompt `hi`.
    fn opened() -> State {
        let mut state = connected();
        let sent = state.open("b1", Some("c1"));
        let open = find(&sent, "open_bot");
        let prompt = entry(1, json!({"type": "prompt", "nonce": "n0", "text": "hi"}));
        state.line(&ok(&open, history("c1", vec![prompt])));
        state
    }

    fn texts(state: &State) -> Vec<String> {
        state
            .items
            .iter()
            .map(|item| match item {
                Item::User(said) => format!("user: {}", said.text),
                Item::Reply { text, .. } => format!("reply: {text}"),
                other => other.kind().to_owned(),
            })
            .collect()
    }

    #[test]
    fn bots_and_projects_appear_after_hello() {
        let mut state = State::new();
        assert_eq!(state.connection, Connection::Connecting);
        let sent = state.line(r#"{"type":"hello","app":"appd","protocols":[1],"pid":7}"#);
        let hello = request(&sent[0]);
        assert_eq!(hello["type"], "hello");
        // Until the service takes the hello, nothing else is asked.
        assert_eq!(state.connection, Connection::Connecting);

        let asked = state.line(&ok(&hello, json!({"protocol": 1})));
        assert_eq!(state.connection, Connection::Connected);
        let bots = find(&asked, "list_bots");
        let projects = find(&asked, "list_projects");
        assert!(!state.listed);
        // The replies come in the other order, and the page's fields the window does not know are ignored.
        state.line(&ok(
            &projects,
            json!({"projects": [{"id": "p1", "name": "Work", "folder": "/w", "bots": ["b1"], "lead": "b1", "later": 1}]}),
        ));
        assert!(!state.listed, "the bots have not come");
        state.line(&ok(
            &bots,
            json!({"bots": [
                {"id": "b1", "name": "Ann", "busy": true, "project": {"id": "p1", "name": "Work"}, "newThing": 1},
                {"id": "b2", "name": "Bo", "model": "m", "network": ["a.example"], "stepLimit": 100},
            ]}),
        ));
        assert!(state.listed);
        let names: Vec<_> = state.bots.iter().map(|b| b.name.as_str()).collect();
        assert_eq!(names, ["Ann", "Bo"]);
        assert!(state.bots[0].busy);
        assert_eq!(state.bots[0].project.as_ref().unwrap().name, "Work");
        assert_eq!(state.bots[1].model.as_deref(), Some("m"));
        assert_eq!(
            state.bots[1].network.as_deref(),
            Some(&["a.example".to_owned()][..])
        );
        assert_eq!(state.bots[1].step_limit, 100);
        assert_eq!(state.projects[0].name, "Work");
        assert_eq!(state.projects[0].bots, ["b1"]);
        assert_eq!(state.projects[0].lead.as_deref(), Some("b1"));
        assert_eq!(state.error, None);
    }

    #[test]
    fn a_change_of_bots_or_projects_is_read_again() {
        let mut state = connected();
        let asked = state.line(r#"{"type":"bots_changed"}"#);
        assert_eq!(commands(&asked), ["list_bots"]);
        state.line(&ok(
            &request(&asked[0]),
            json!({"bots": [{"id": "b1", "name": "New"}]}),
        ));
        assert_eq!(state.bots[0].name, "New");

        // A project's change moves its bots too, as the page reads both.
        let asked = state.line(r#"{"type":"projects_changed"}"#);
        assert_eq!(commands(&asked), ["list_bots", "list_projects"]);
        state.line(&ok(
            &find(&asked, "list_projects"),
            json!({"projects": [{"id": "p", "name": "P"}]}),
        ));
        assert_eq!(state.projects[0].name, "P");
    }

    #[test]
    fn the_newest_list_wins_even_when_an_older_reply_comes_last() {
        let mut state = connected();
        let old = request(&state.line(r#"{"type":"bots_changed"}"#)[0]);
        let new = request(&state.line(r#"{"type":"bots_changed"}"#)[0]);
        state.line(&ok(&new, json!({"bots": [{"id": "b1", "name": "Newer"}]})));
        state.line(&ok(&old, json!({"bots": [{"id": "b1", "name": "Older"}]})));
        assert_eq!(state.bots[0].name, "Newer");
    }

    #[test]
    fn opening_a_bot_shows_its_history() {
        let mut state = connected();
        let sent = state.open("b1", None);
        assert_eq!(commands(&sent), ["open_bot", "list_conversations"]);
        assert!(!state.loaded);
        let open = find(&sent, "open_bot");
        assert_eq!(open["bot"], "b1");
        assert!(open.get("conversation").is_none());
        assert_eq!(find(&sent, "list_conversations")["bot"], "b1");

        let entries = vec![
            entry(1, json!({"type": "prompt", "nonce": "n1", "text": "hello"})),
            entry(2, json!({"type": "turn_start", "nonce": "n1"})),
            entry(3, json!({"type": "text", "delta": "Hi "})),
            entry(4, json!({"type": "text", "delta": "there"})),
            entry(5, json!({"type": "turn_end", "reason": "aborted"})),
        ];
        state.line(&ok(&open, history("c9", entries)));
        assert_eq!(texts(&state), ["user: hello", "reply: Hi there", "ended"]);
        assert!(state.loaded);
        assert!(!state.running);
        // The service says which conversation the bot's current one is.
        assert_eq!(
            state.open,
            Some(Open {
                bot: "b1".into(),
                conversation: Some("c9".into())
            })
        );

        let conversations = json!({"conversations": [
            {"id": "c9", "bot": "b1", "createdAt": 1, "touchedAt": 2, "title": "Greeting", "name": "", "pinned": false, "archived": false, "busy": false, "extra": 0}
        ], "current": "c9"});
        state.line(&ok(&find(&sent, "list_conversations"), conversations));
        assert_eq!(state.conversations[0].title, "Greeting");
    }

    #[test]
    fn a_turn_that_has_begun_and_not_ended_is_running() {
        let mut state = connected();
        let sent = state.open("b1", Some("c1"));
        let entries = vec![
            entry(1, json!({"type": "prompt", "nonce": "n1", "text": "go"})),
            entry(2, json!({"type": "turn_start", "nonce": "n1"})),
        ];
        state.line(&ok(&find(&sent, "open_bot"), history("c1", entries)));
        assert!(state.running);
        state.line(&row(
            "c1",
            3,
            json!({"type": "turn_end", "reason": "aborted"}),
        ));
        assert!(!state.running);
    }

    #[test]
    fn a_streamed_reply_appears_in_order() {
        let mut state = opened();
        let events = [
            row(
                "c1",
                2,
                json!({"type": "prompt", "nonce": "n1", "text": "tell me"}),
            ),
            row("c1", 3, json!({"type": "turn_start", "nonce": "n1"})),
        ];
        for event in &events {
            assert!(state.line(event).is_empty());
        }
        assert!(state.running);
        for (seq, delta) in [(4, "one "), (5, "two "), (6, "three")] {
            state.line(&row("c1", seq, json!({"type": "text", "delta": delta})));
            assert!(state.running);
        }
        assert_eq!(
            texts(&state),
            ["user: hi", "user: tell me", "reply: one two three"]
        );
        state.line(&row(
            "c1",
            7,
            json!({"type": "turn_end", "reason": "aborted"}),
        ));
        assert!(!state.running);
        assert_eq!(texts(&state).last().unwrap(), "ended");
    }

    #[test]
    fn an_event_of_another_conversation_or_bot_is_not_shown() {
        let mut state = opened();
        state.line(&row("c2", 2, json!({"type": "text", "delta": "elsewhere"})));
        state.line(
            &json!({"type": "transcript", "bot": "b2", "conversation": "c1", "seq": 3, "at": 3, "entry": {"type": "text", "delta": "other bot"}})
                .to_string(),
        );
        state.line(&row("c2", 4, json!({"type": "turn_start", "nonce": "x"})));
        assert_eq!(texts(&state), ["user: hi"]);
        assert!(!state.running);
        // Nor does a change of another bot's conversations ask for a list.
        assert!(
            state
                .line(r#"{"type":"conversations_changed","bot":"b2"}"#)
                .is_empty()
        );
        let asked = state.line(r#"{"type":"conversations_changed","bot":"b1"}"#);
        assert_eq!(commands(&asked), ["list_conversations"]);
    }

    #[test]
    fn two_quick_opens_end_on_the_second_even_when_the_first_reply_comes_last() {
        let mut state = connected();
        let first = state.open("b1", None);
        let second = state.open("b2", None);
        let (first, second) = (find(&first, "open_bot"), find(&second, "open_bot"));
        assert_eq!(second["bot"], "b2");

        let mut b2 = history(
            "c2",
            vec![entry(
                1,
                json!({"type": "prompt", "nonce": "n", "text": "second"}),
            )],
        );
        b2["bot"] = json!({"id": "b2"});
        state.line(&ok(&second, b2));
        state.line(&ok(
            &first,
            history(
                "c1",
                vec![entry(
                    1,
                    json!({"type": "prompt", "nonce": "m", "text": "first"}),
                )],
            ),
        ));
        assert_eq!(texts(&state), ["user: second"]);
        assert_eq!(
            state.open,
            Some(Open {
                bot: "b2".into(),
                conversation: Some("c2".into())
            })
        );

        // The same, when the stale reply is a refusal: its words are not shown either.
        let third = state.open("b1", None);
        let fourth = state.open("b2", Some("c2"));
        state.line(&refused(&find(&third, "open_bot"), "no such bot"));
        assert_eq!(state.error, None);
        state.line(&ok(&find(&fourth, "open_bot"), history("c2", vec![])));
        assert!(state.loaded);
    }

    #[test]
    fn what_came_while_the_history_was_asked_for_is_shown_once() {
        let mut state = connected();
        let sent = state.open("b1", None);
        // Before the reply the conversation is not known: entries of the bot wait.
        state.line(&row("c1", 3, json!({"type": "text", "delta": "late"})));
        state.line(&row(
            "c1",
            2,
            json!({"type": "prompt", "nonce": "n", "text": "q"}),
        ));
        state.line(&row(
            "c8",
            9,
            json!({"type": "text", "delta": "another conversation"}),
        ));
        assert!(state.items.is_empty());
        // The history already holds seq 2; seq 3 is newer than it.
        let entries = vec![entry(
            2,
            json!({"type": "prompt", "nonce": "n", "text": "q"}),
        )];
        state.line(&ok(&find(&sent, "open_bot"), history("c1", entries)));
        assert_eq!(texts(&state), ["user: q", "reply: late"]);
        state.line(&row("c1", 4, json!({"type": "text", "delta": "!"})));
        assert_eq!(texts(&state), ["user: q", "reply: late!"]);
    }

    #[test]
    fn a_change_of_history_reads_the_open_conversation_again() {
        let mut state = opened();
        assert!(
            state
                .line(r#"{"type":"history_changed","bot":"b1","conversation":"c2"}"#)
                .is_empty()
        );
        let asked = state.line(r#"{"type":"history_changed","bot":"b1","conversation":"c1"}"#);
        assert_eq!(commands(&asked), ["open_bot"]);
        let open = request(&asked[0]);
        assert_eq!(open["conversation"], "c1");
        // What is shown stays until the new history comes.
        assert_eq!(texts(&state), ["user: hi"]);
        state.line(&ok(&open, history("c1", vec![])));
        assert!(state.items.is_empty());
    }

    #[test]
    fn send_makes_the_prompt_the_service_expects() {
        let mut state = opened();
        let sent = state.send("do it", "nonce-1");
        assert_eq!(sent.len(), 1);
        let prompt = request(&sent[0]);
        assert!(prompt["id"].is_u64());
        assert_eq!(
            Value::Object({
                let mut p = prompt.as_object().unwrap().clone();
                p.remove("id");
                p
            }),
            json!({"type": "prompt", "bot": "b1", "conversation": "c1", "nonce": "nonce-1", "text": "do it"})
        );
        // Stopping names the bot, as the page does.
        let stop = request(&state.stop()[0]);
        assert_eq!(
            (stop["type"].clone(), stop["bot"].clone()),
            (json!("abort"), json!("b1"))
        );
        assert_ne!(stop["id"], prompt["id"]);
        // A reply that says it was queued changes nothing: the transcript tells the rest.
        assert!(state.line(&ok(&prompt, json!({"queued": true}))).is_empty());
        assert_eq!(state.error, None);
    }

    #[test]
    fn nothing_is_sent_with_nothing_open_or_no_service() {
        let mut state = connected();
        assert!(state.send("x", "n").is_empty());
        assert!(state.stop().is_empty());
        assert!(state.new_conversation().is_empty());
        assert_eq!(state.error, None);

        let mut state = State::new();
        // Opened before the service is there: asked once it is.
        assert!(state.open("b1", Some("c1")).is_empty());
        assert!(state.send("x", "n").is_empty());
        assert_eq!(state.error.as_deref(), Some("not connected to the service"));
        let hello = request(&state.line(r#"{"type":"hello"}"#)[0]);
        let asked = state.line(&ok(&hello, json!({})));
        assert_eq!(
            commands(&asked),
            [
                "list_bots",
                "list_projects",
                "open_bot",
                "list_conversations"
            ]
        );
        assert_eq!(state.error, None);
    }

    #[test]
    fn a_new_conversation_is_opened_when_the_service_has_made_it() {
        let mut state = opened();
        let sent = state.new_conversation();
        let made = request(&sent[0]);
        assert_eq!(
            (made["type"].clone(), made["bot"].clone()),
            (json!("new_conversation"), json!("b1"))
        );
        let asked = state.line(&ok(&made, json!({"conversation": "c2"})));
        assert_eq!(commands(&asked), ["open_bot", "list_conversations"]);
        assert_eq!(find(&asked, "open_bot")["conversation"], "c2");
        assert!(state.items.is_empty());
        assert_eq!(
            state.open.as_ref().unwrap().conversation.as_deref(),
            Some("c2")
        );

        // Another bot opened meanwhile: the new conversation is not taken from the person.
        let sent = state.new_conversation();
        state.open("b2", None);
        assert!(
            state
                .line(&ok(&request(&sent[0]), json!({"conversation": "c3"})))
                .is_empty()
        );
        assert_eq!(state.open.as_ref().unwrap().bot, "b2");
    }

    #[test]
    fn a_second_hello_asks_for_everything_again_and_opens_what_was_open() {
        let mut state = opened();
        state.line(&row("c1", 2, json!({"type": "turn_start", "nonce": "n0"})));
        assert!(state.running);
        let stale = request(&state.send("lost", "n9")[0]);

        // The service went away and came back.
        let sent = state.line(r#"{"type":"hello","app":"appd","protocols":[1],"pid":8}"#);
        assert_eq!(commands(&sent), ["hello"]);
        assert_eq!(state.connection, Connection::Connecting);
        let hello = request(&sent[0]);
        // A reply to a request of the old connection is nobody's.
        assert!(state.line(&ok(&stale, json!({}))).is_empty());

        let asked = state.line(&ok(&hello, json!({"protocol": 1})));
        assert_eq!(
            commands(&asked),
            [
                "list_bots",
                "list_projects",
                "open_bot",
                "list_conversations"
            ]
        );
        let open = find(&asked, "open_bot");
        assert_eq!(
            (open["bot"].clone(), open["conversation"].clone()),
            (json!("b1"), json!("c1"))
        );
        assert_eq!(state.connection, Connection::Connected);

        // The conversation, read again, shows what happened while the service was away.
        let entries = vec![
            entry(1, json!({"type": "prompt", "nonce": "n0", "text": "hi"})),
            entry(2, json!({"type": "turn_start", "nonce": "n0"})),
            entry(3, json!({"type": "text", "delta": "done"})),
            entry(
                4,
                json!({"type": "turn_end", "reason": "error", "error": "the engine stopped"}),
            ),
        ];
        state.line(&ok(&open, history("c1", entries)));
        assert_eq!(texts(&state), ["user: hi", "reply: done", "ended"]);
        assert!(!state.running);
    }

    #[test]
    fn a_refusal_keeps_its_text_and_a_new_hello_clears_it() {
        let mut state = opened();
        let prompt = request(&state.send("x", "n")[0]);
        state.line(&refused(&prompt, "the queue is full"));
        assert_eq!(state.error.as_deref(), Some("the queue is full"));
        // Nothing else was changed by it.
        assert_eq!(texts(&state), ["user: hi"]);

        // A refusal of the hello is kept too, and the window does not become connected.
        let sent = state.line(r#"{"type":"hello","protocols":[1]}"#);
        assert_eq!(state.error, None);
        state.line(&refused(&request(&sent[0]), "unsupported protocol"));
        assert_eq!(state.error.as_deref(), Some("unsupported protocol"));
        assert_eq!(state.connection, Connection::Connecting);

        // A refused open leaves nothing waiting for it.
        let mut state = connected();
        let sent = state.open("gone", None);
        state.line(&refused(&find(&sent, "open_bot"), "no such bot"));
        assert_eq!(state.error.as_deref(), Some("no such bot"));
        assert!(!state.loaded);
        state.line(&row("c1", 1, json!({"type": "text", "delta": "x"})));
        assert!(state.items.is_empty());
    }

    #[test]
    fn a_service_that_does_not_speak_protocol_1_is_not_answered() {
        let mut state = State::new();
        assert!(
            state
                .line(r#"{"type":"hello","app":"appd","protocols":[2]}"#)
                .is_empty()
        );
        assert!(state.error.is_some());
        assert_eq!(state.connection, Connection::Connecting);
    }

    #[test]
    fn what_makes_no_sense_changes_nothing() {
        let mut state = opened();
        let (bots, items) = (state.bots.clone(), state.items.clone());
        let lines = [
            "",
            "not json",
            "[1,2]",
            r#"{"no":"type"}"#,
            r#"{"type":"something_new","bot":"b1"}"#,
            r#"{"type":"surfaces_changed","projectId":"p"}"#,
            // A reply nobody asked for, or with no id.
            r#"{"id":999,"type":"response","command":"list_bots","success":true,"data":{"bots":[]}}"#,
            r#"{"type":"response","command":"list_bots","success":false,"error":"x"}"#,
            // A transcript event that is not an entry.
            r#"{"type":"transcript","bot":"b1","conversation":"c1","seq":"x","entry":3}"#,
        ];
        for line in lines {
            assert!(state.line(line).is_empty(), "{line}");
        }
        assert_eq!((state.bots, state.items, state.error), (bots, items, None));
    }

    #[test]
    fn an_answer_that_is_not_what_the_command_gives_is_said() {
        let mut state = connected();
        let asked = state.line(r#"{"type":"bots_changed"}"#);
        state.line(&ok(&request(&asked[0]), json!({"bots": "none"})));
        assert!(
            state
                .error
                .as_deref()
                .unwrap()
                .starts_with("the answer to list_bots was not understood")
        );
        assert!(state.bots.is_empty());
    }

    #[test]
    fn a_reply_that_ends_in_a_bot_that_is_not_open_is_unread_until_it_is_opened() {
        let mut state = opened();
        let ended = |bot: &str, reason: &str| {
            json!({"type": "transcript", "bot": bot, "conversation": "c9", "seq": 5, "at": 5000,
                "entry": {"type": "turn_end", "reason": reason}})
            .to_string()
        };
        state.line(&ended("b2", "aborted"));
        assert!(state.unread.is_empty());
        state.line(&ended("b1", "done"));
        assert!(state.unread.is_empty(), "the open bot's reply is seen");
        state.line(&ended("b2", "done"));
        assert!(state.unread.contains("b2"));
        state.open("b2", None);
        assert!(state.unread.is_empty());
    }
}
