//! What Bate tells the person while they look elsewhere: a system notification when a bot asks a
//! question its chat does not show (`notice.ts`, `notifyWaiting` of the page's shell), and the
//! Dock's badge with the number of conversations that need them (`attention.ts`).
//!
//! What is said, and when, is rules over the state of the window. Saying it to the system is a
//! trait ([`Notifier`]), as the voice is, so that a test puts a [`Recorder`] in place of the Mac's
//! and nothing is posted: [`Quiet`] does nothing, [`Dock`] is macOS's own (a notification needs
//! the app to be in a bundle, and with none it posts nothing and says so).

use crate::app::{App, one_after_other};
use crate::chat::Question;
use crate::resource::Failure;
use crate::reveal::has_hidden;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use weft::Act;

/// Shell-scoped resource key for `get_notifications`, kept alive across screens.
pub const POLICY: &str = "shell:notifications";

/// Notification policy cached from the service (`get_notifications`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Policy {
    pub level: String,
    pub quiet_start: String,
    pub quiet_end: String,
    pub snooze_until_ms: u64,
    /// Of which finished turns the person is told: `never`, `long` or `always`.
    pub done: String,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            level: "approvals_only".to_owned(),
            quiet_start: "22:00".to_owned(),
            quiet_end: "08:00".to_owned(),
            snooze_until_ms: 0,
            done: "long".to_owned(),
        }
    }
}

fn parse_hhmm(s: &str) -> Option<u16> {
    let (h, m) = s.split_once(':')?;
    if h.len() != 2 || m.len() != 2 {
        return None;
    }
    let hour: u16 = h.parse().ok()?;
    let min: u16 = m.parse().ok()?;
    (hour <= 23 && min <= 59).then_some(hour * 60 + min)
}

/// True when `local_minutes` (`0..1440`) lies inside `[quiet_start, quiet_end)`.
/// Handles ranges that wrap across midnight (such as `22:00`–`08:00`).
pub fn in_quiet_hours(policy: &Policy, local_minutes: u16) -> bool {
    if policy.quiet_start.is_empty() || policy.quiet_end.is_empty() {
        return false;
    }
    let (Some(start), Some(end)) = (
        parse_hhmm(&policy.quiet_start),
        parse_hhmm(&policy.quiet_end),
    ) else {
        return false;
    };
    if start == end {
        return false;
    }
    if start < end {
        local_minutes >= start && local_minutes < end
    } else {
        local_minutes >= start || local_minutes < end
    }
}

/// Whether a macOS approval notification banner is allowed under `policy` at `now_ms` and
/// `local_minutes` (`0..1440`).
pub fn allows_approval(policy: &Policy, now_ms: i64, local_minutes: u16) -> bool {
    if policy.level == "silent" {
        return false;
    }
    let now_u64 = u64::try_from(now_ms.max(0)).unwrap_or(0);
    if policy.snooze_until_ms > now_u64 {
        return false;
    }
    !in_quiet_hours(policy, local_minutes)
}

/// What a notification says, and whether it has the buttons "Allow once" and "Deny", or Reply.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Notice {
    pub title: String,
    pub body: String,
    pub actions: bool,
    pub reply: bool,
}

/// The kinds that are asked about once and may be granted. Not here: `apple_change` (a send or
/// change in an Apple app is asked about every time, in the window), and a question with no kind
/// (the person is asked each time). A card of those opens the window.
const BUTTONS_FOR: [&str; 5] = ["read", "write", "run", "connector", "apple_read"];

/// How much of the target a notification shows, in characters.
const TARGET: usize = 160;

/// What the notification for `question` of the bot called `bot` says (`noticeFor`). Buttons only
/// for a question the notification shows whole: one of the kinds above, with both plain choices, a
/// target that is one line and is not cut, and no hidden or direction-changing character in
/// anything it shows (the notification cannot mark them, so it shows none of it). A button must
/// never allow text the person was not shown. "Always" is never offered here: it is a card's
/// choice.
pub fn notice_for(bot: &str, q: &Question) -> Notice {
    let target = q.target.as_deref().unwrap_or("");
    let asked_by = q.asked_by.iter().flatten().map(String::as_str);
    let secret_site = q.secret.as_ref().map_or("", |s| s.site.as_str());
    let secret_name = q.secret.as_ref().map_or("", |s| s.name.as_str());
    let shown = [
        bot,
        q.title.as_str(),
        target,
        q.folder.as_deref().unwrap_or(""),
        q.detail.as_deref().unwrap_or(""),
        secret_site,
        secret_name,
    ]
    .into_iter()
    .chain(asked_by);
    if has_hidden(shown) {
        return Notice {
            title: "A bot needs you".to_owned(),
            body: "Open Bate to read what it asks: some characters in it cannot be seen."
                .to_owned(),
            ..Notice::default()
        };
    }
    // A secret is typed in the card, never answered from a notification; the why is the bot's
    // text, so it stays in the window.
    if let Some(secret) = &q.secret {
        return Notice {
            title: "Needs you".to_owned(),
            body: format!(
                "{bot} asks for a secret for {}. Open Bate to give or refuse it.",
                secret.site
            ),
            ..Notice::default()
        };
    }
    let target = crate::ask::named(target);
    let flat = target.split_whitespace().collect::<Vec<_>>().join(" ");
    let cut = flat.chars().count() > TARGET;
    let shown_target = if cut {
        let head: String = flat.chars().take(TARGET).collect();
        format!("{head}… (cut: open Bate to read all of it)")
    } else {
        flat
    };
    let whole = !cut && !target.contains(['\r', '\n']) && q.title.chars().count() <= TARGET;
    let plain = |choice: &str| q.options.iter().any(|o| o == choice);
    Notice {
        title: "Needs you".to_owned(),
        body: [format!("{bot}: {}", q.title), shown_target]
            .into_iter()
            .filter(|line| !line.is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
        // A button must never allow text the notification does not show.
        actions: whole
            && q.detail.is_none()
            && q.kind.as_deref().is_some_and(|k| BUTTONS_FOR.contains(&k))
            && plain("Approve")
            && plain("Deny"),
        reply: false,
    }
}

/// A bot's id, or a conversation's, as a notification's identifier carries it: nothing else may
/// get in there.
pub fn is_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// The notification for a bot that waits for the person's answer to `question` of `conversation`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Post {
    pub bot: String,
    pub conversation: String,
    pub question: String,
    pub notice: Notice,
}

impl Post {
    /// The bot, the conversation and the question: the system keeps one notification per
    /// identifier, so a question asked twice is one banner. A button answers exactly this question
    /// of this conversation.
    pub fn identifier(&self) -> String {
        format!("{}\n{}\n{}", self.bot, self.conversation, self.question)
    }
}

/// The buttons' own identifiers.
pub const ALLOW: &str = "allow";
pub const DENY: &str = "deny";
pub const REPLY: &str = "reply";

/// What a person did with a notification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Click {
    /// The body: show the bot, at the conversation the notification is about.
    Open {
        bot: String,
        conversation: Option<String>,
    },
    /// Reply, and the words the person wrote there.
    Reply {
        bot: String,
        conversation: String,
        text: String,
    },
    /// A button: only "Approve" and "Deny", never "Always" or "Conversation".
    Answer {
        bot: String,
        conversation: String,
        question: String,
        choice: &'static str,
    },
}

impl Click {
    /// What `action` of the notification `identifier` is: a button answers, Reply sends what was
    /// `typed`, the body (or any other action) opens the bot. None when the identifier names no bot.
    pub fn of(identifier: &str, action: &str, typed: &str) -> Option<Click> {
        let mut parts = identifier.splitn(3, '\n');
        let (bot, conversation, question) = (parts.next()?, parts.next(), parts.next());
        if !is_id(bot) {
            return None;
        }
        let bot = bot.to_owned();
        let conversation = conversation.filter(|c| is_id(c)).map(str::to_owned);
        let choice = match action {
            ALLOW => "Approve",
            DENY => "Deny",
            REPLY if !typed.trim().is_empty() => {
                return Some(Click::Reply {
                    bot,
                    conversation: conversation?,
                    text: typed.trim().to_owned(),
                });
            }
            _ => return Some(Click::Open { bot, conversation }),
        };
        let question = question.filter(|q| !q.is_empty())?.to_owned();
        Some(Click::Answer {
            bot,
            conversation: conversation?,
            question,
            choice,
        })
    }
}

/// What the window asks of the system about notifications.
pub trait Notifier {
    /// Shows the notification. The first time, the system asks the person's leave; without it
    /// nothing is shown.
    fn post(&self, post: &Post) -> Result<(), String>;
    /// Bate is the app in front: the system shows no banner then, and the row's mark is the notice.
    fn frontmost(&self) -> bool;
    /// The process of the app in front, whichever it is.
    fn front_pid(&self) -> Option<i32> {
        None
    }
    /// What a click on a notification does: `on_click` is called on any thread.
    fn listen(&self, on_click: Arc<dyn Fn(Click) + Send + Sync>);
    /// Tells `on_change` when Bate comes to the front (`true`: the app became active, or a window of
    /// it became key or visible while it is) and when it stops being (`false`). Called on any
    /// thread.
    fn watch_front(&self, on_change: Arc<dyn Fn(bool) + Send + Sync>);
    /// Tells `on_away` when the person cannot see the screen any more: it is locked, the Mac or
    /// its screens go to sleep, or another user's session comes to the front. Called on any
    /// thread.
    fn watch_away(&self, _on_away: Arc<dyn Fn() + Send + Sync>) {}
}

/// Says nothing to the system: for a window nobody sits at (a picture, a script).
pub struct Quiet;

impl Notifier for Quiet {
    fn post(&self, _: &Post) -> Result<(), String> {
        Ok(())
    }

    fn frontmost(&self) -> bool {
        true
    }

    fn listen(&self, _: Arc<dyn Fn(Click) + Send + Sync>) {}

    fn watch_front(&self, _: Arc<dyn Fn(bool) + Send + Sync>) {}
}

/// Keeps what it is told instead of saying it, and lets a test click a notification. Clones share
/// what they keep, so a test holds one and gives the window the other.
/// What is told of a click on a notification.
type Handler = Arc<dyn Fn(Click) + Send + Sync>;

#[derive(Clone, Default)]
pub struct Recorder {
    posted: Arc<Mutex<Vec<Post>>>,
    front: Arc<Mutex<bool>>,
    clicked: Arc<Mutex<Option<Handler>>>,
    fronted: Arc<Mutex<Option<Fronted>>>,
    away: Arc<Mutex<Option<Away>>>,
}

/// The app in front, as a [`Recorder`] says it.
pub const FRONT_PID: i32 = 501;

/// What is told when the window comes to the front or leaves it.
type Fronted = Arc<dyn Fn(bool) + Send + Sync>;
/// What is told when the person cannot see the screen any more.
type Away = Arc<dyn Fn() + Send + Sync>;

impl Recorder {
    /// The notifications posted so far, in order.
    pub fn posts(&self) -> Vec<Post> {
        self.posted
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Whether Bate is the app in front, as far as the system says. A window that watches the
    /// front is told, as the system tells it.
    pub fn set_frontmost(&self, front: bool) {
        *self.front.lock().unwrap_or_else(|e| e.into_inner()) = front;
        let call = self
            .fronted
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(call) = call {
            call(front);
        }
    }

    /// The screen is locked.
    pub fn go_away(&self) {
        let call = self.away.lock().unwrap_or_else(|e| e.into_inner()).clone();
        call.expect("the window listens for it")();
    }

    /// The person clicks a notification (`action` is its body, or "allow" or "deny").
    pub fn click(&self, identifier: &str, action: &str) {
        self.act(identifier, action, "");
    }

    /// The person writes `text` into a notification's Reply.
    pub fn reply(&self, identifier: &str, text: &str) {
        self.act(identifier, REPLY, text);
    }

    fn act(&self, identifier: &str, action: &str, typed: &str) {
        let click = Click::of(identifier, action, typed).expect("the identifier names a bot");
        let call = self
            .clicked
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .expect("the window listens for clicks");
        call(click);
    }
}

impl Notifier for Recorder {
    fn post(&self, post: &Post) -> Result<(), String> {
        self.posted
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(post.clone());
        Ok(())
    }

    fn frontmost(&self) -> bool {
        *self.front.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn front_pid(&self) -> Option<i32> {
        Some(FRONT_PID)
    }

    fn listen(&self, on_click: Arc<dyn Fn(Click) + Send + Sync>) {
        *self.clicked.lock().unwrap_or_else(|e| e.into_inner()) = Some(on_click);
    }

    fn watch_front(&self, on_change: Fronted) {
        *self.fronted.lock().unwrap_or_else(|e| e.into_inner()) = Some(on_change);
    }

    fn watch_away(&self, on_away: Away) {
        *self.away.lock().unwrap_or_else(|e| e.into_inner()) = Some(on_away);
    }
}

/// What the window keeps of what it told the system.
#[derive(Debug, Default)]
pub struct Page {
    /// The count the Dock shows, once it has been set.
    badge: Option<usize>,
    /// The replies written in a notification that the service has not answered yet.
    sent: Vec<Reply>,
    /// Those it did not take: each goes into the message box of its conversation.
    unsent: Vec<Reply>,
    /// Those on their way into the draft of a conversation that is not open.
    saving: Vec<Reply>,
    /// The buttons pressed in a notification that the service has not answered yet.
    answers: Vec<Answer>,
}

/// What a person chose with a notification's button.
#[derive(Debug)]
struct Answer {
    /// What its outcome is kept under; none while it waits for the connection.
    key: Option<String>,
    bot: String,
    conversation: String,
    question: String,
    choice: &'static str,
}

/// What a person wrote into a notification's Reply.
#[derive(Debug)]
struct Reply {
    /// What its outcome is kept under.
    key: String,
    bot: String,
    conversation: String,
    text: String,
    /// The service does not take it into the draft: it waits here until the conversation is open.
    only_here: bool,
}

impl Page {
    /// The count the Dock's badge was last set to; none before the service said.
    pub fn badge(&self) -> Option<usize> {
        self.badge
    }
}

/// A line from the service, before the state takes it in: a question that comes for a bot whose
/// chat is not in front is posted. The service sends a question's card live only; what history
/// holds is not announced, and a question the window reads is not a line of this kind.
pub fn observe(app: &mut App, line: &str) {
    if line.contains("notice") && told(app, line) {
        return;
    }
    if !(line.contains("transcript") && line.contains("question")) {
        return;
    }
    let Ok(frame) = serde_json::from_str::<Value>(line) else {
        return;
    };
    if frame["type"] != "transcript" || frame["entry"]["type"] != "question" {
        return;
    }
    let (Some(bot), Some(conversation)) = (frame["bot"].as_str(), frame["conversation"].as_str())
    else {
        return;
    };
    let Ok(question) = serde_json::from_value::<Question>(frame["entry"].clone()) else {
        return;
    };
    // The chat in front of the person: only while this is the app in front is it read.
    let front = app.shell.notifier.frontmost() && app.chat_in_sight();
    let looking = front
        .then(|| app.state.open.as_ref().map(|o| o.bot.as_str()))
        .flatten();
    if looking == Some(bot) {
        return;
    }
    let policy = app.state.pages.value::<Policy>(POLICY).unwrap_or_default();
    let now = app.now_ms();
    if !allows_approval(&policy, now, app.zone.minutes(now)) {
        return;
    }
    let name = app
        .state
        .bots
        .iter()
        .find(|b| b.id == bot)
        .map_or("A bot", |b| b.name.as_str());
    let post = Post {
        bot: bot.to_owned(),
        conversation: conversation.to_owned(),
        question: question.question.clone(),
        notice: notice_for(name, &question),
    };
    // A refusal (no bundle, no leave) leaves the row's mark and the badge as the notice.
    let _ = app.shell.notifier.post(&post);
}

/// Posts what the service tells of on its own (a routine that failed or did not run, and what quiet
/// hours held back) while Bate is not in front. When to tell is the service's to decide. False:
/// `line` is no such notice.
fn told(app: &App, line: &str) -> bool {
    #[derive(Deserialize)]
    struct Frame {
        r#type: String,
        kind: String,
        bot: String,
        title: String,
        message: String,
        #[serde(default)]
        conversation: String,
    }
    const KINDS: [&str; 6] = [
        "done",
        "routine_failed",
        "routine_missed",
        "routine_limit",
        "question",
        "several",
    ];
    let Ok(frame) = serde_json::from_str::<Frame>(line) else {
        return false;
    };
    if frame.r#type != "notice" || !KINDS.contains(&frame.kind.as_str()) {
        return false;
    }
    if app.shell.notifier.frontmost() {
        return true;
    }
    let done = frame.kind == "done";
    let hidden = has_hidden([frame.title.as_str(), frame.message.as_str()]);
    let (title, body) = if hidden {
        let body = "Open Bate to read it: some characters in it cannot be seen.";
        let title = if done {
            "A bot is done"
        } else {
            "A bot needs you"
        };
        (title.to_owned(), body.to_owned())
    } else {
        (frame.title, frame.message)
    };
    // The routine or the question told of again takes the place of its older banner, and so does
    // the next turn of a conversation.
    let question = match done {
        true => frame.kind,
        false => format!("{}: {title}", frame.kind),
    };
    let _ = app.shell.notifier.post(&Post {
        bot: frame.bot,
        conversation: frame.conversation,
        question,
        notice: Notice {
            title,
            body,
            actions: false,
            reply: done && !hidden,
        },
    });
    true
}

/// The Dock's badge follows what waits for the person (Today's "Needs you"): set when the count changes, and once the service has said. It is the application's
/// (`Act::set_badge`), so it holds with no window open.
pub fn after_lines(app: &mut App, act: &mut Act) {
    follow_replies(app);
    follow_answers(app);
    if app.state.attention.is_none() {
        return;
    }
    let count = crate::today::waiting(app);
    if app.shell.notices.badge != Some(count) {
        app.shell.notices.badge = Some(count);
        act.set_badge(if count == 0 {
            String::new()
        } else {
            count.to_string()
        });
    }
}

/// What a request under `key` came to: none while it is on its way, else why it failed, if it did.
/// Nothing is said of one that was on its way when the connection went.
fn outcome(app: &mut App, key: &str) -> Option<Result<(), Failure>> {
    let saves = &mut app.state.pages.saves;
    if saves.busy(key) {
        return None;
    }
    let failed = saves.failure(key).cloned();
    let answered = saves.output(key).is_some();
    saves.clear(key);
    saves.forget_output(key);
    Some(match failed {
        Some(failure) => Err(failure),
        None if answered => Ok(()),
        None => Err(Failure {
            code: "unavailable".to_owned(),
            message: "the connection to the service was lost".to_owned(),
        }),
    })
}

/// What became of the replies written in notifications. One the service did not take is told, and
/// its words go to the message box of their conversation ([`words_back`]).
fn follow_replies(app: &mut App) {
    for reply in std::mem::take(&mut app.shell.notices.sent) {
        match outcome(app, &reply.key) {
            None => app.shell.notices.sent.push(reply),
            Some(Ok(())) => {}
            Some(Err(why)) => {
                let body = format!("It goes into the message box of that chat. {}", why.message);
                let of = (&*reply.bot, &*reply.conversation);
                tell_of(app, of, "reply", "may not have reached", body);
                app.shell.notices.unsent.push(reply);
            }
        }
    }
    for reply in std::mem::take(&mut app.shell.notices.saving) {
        match outcome(app, &reply.key) {
            None => app.shell.notices.saving.push(reply),
            Some(Ok(())) => {}
            Some(Err(why)) if ["no_such_bot", "no_such_conversation"].contains(&&*why.code) => {
                let body = format!("That chat was deleted. You wrote: {}", reply.text);
                let of = (&*reply.bot, &*reply.conversation);
                tell_of(app, of, "reply", "did not reach", body);
            }
            // Saved or not: twice is better than not at all.
            Some(Err(why)) if why.code == "unavailable" => app.shell.notices.unsent.push(reply),
            Some(Err(_)) => app.shell.notices.unsent.push(Reply {
                only_here: true,
                ..reply
            }),
        }
    }
    words_back(app);
}

/// The buttons pressed in notifications: each answers its question once there is a connection. One
/// that did not reach the bot is told, and not sent again: the question may have been answered.
fn follow_answers(app: &mut App) {
    for mut answer in std::mem::take(&mut app.shell.notices.answers) {
        let Some(key) = answer.key.clone() else {
            // The card of the question may have been pressed meanwhile.
            if app.state.answered(&answer.question).is_some() {
                continue;
            }
            if app.connected() {
                let key = format!("notify:{}", app.nonce());
                let fields = json!({"bot": answer.bot, "conversation": answer.conversation,
                    "question": answer.question, "choice": answer.choice});
                app.run(&key, "answer", fields, &[]);
                answer.key = Some(key);
            }
            app.shell.notices.answers.push(answer);
            continue;
        };
        match outcome(app, &key) {
            None => app.shell.notices.answers.push(answer),
            Some(Ok(())) => {}
            Some(Err(why)) => {
                let body = format!(
                    "Open the chat to see whether it still asks. {}",
                    why.message
                );
                let of = (&*answer.bot, &*answer.conversation);
                tell_of(app, of, "answer", "may not have reached", body);
            }
        }
    }
}

/// Posts that `what` the person gave in a notification did not get to the bot of `(bot,
/// conversation)`, as far as is known (`how`).
fn tell_of(app: &App, (bot, conversation): (&str, &str), what: &str, how: &str, body: String) {
    let bots = &app.state.bots;
    let name = (bots.iter().find(|b| b.id == bot)).map_or("the bot", |b| &b.name);
    let _ = app.shell.notifier.post(&Post {
        bot: bot.to_owned(),
        conversation: conversation.to_owned(),
        question: what.to_owned(),
        notice: Notice {
            title: format!("Your {what} {how} {name}"),
            body,
            ..Notice::default()
        },
    });
}

/// The replies that were not taken: into the message box of the open conversation, once it is its
/// box, and else after the draft the service keeps of theirs, so that they outlive this window.
pub fn words_back(app: &mut App) {
    for mut reply in std::mem::take(&mut app.shell.notices.unsent) {
        let open = app.state.open.as_ref();
        if open.and_then(|o| o.conversation.as_ref()) == Some(&reply.conversation) {
            if app.box_is_of_open() {
                let text = one_after_other(app.text.trim_end(), &reply.text);
                app.type_composer(&text);
            } else {
                app.shell.notices.unsent.push(reply);
            }
        } else if reply.only_here || !app.connected() {
            app.shell.notices.unsent.push(reply);
        } else {
            reply.key = format!("notify:{}", app.nonce());
            let fields = json!({"bot": reply.bot, "conversation": reply.conversation,
                "text": reply.text, "append": true});
            app.run(&reply.key, "set_draft", fields, &[]);
            app.shell.notices.saving.push(reply);
        }
    }
}

/// A click on a notification: the body shows the bot; a button answers its question.
pub fn clicked(app: &mut App, act: &mut Act, click: Click) {
    match click {
        // The body shows the bot, in a window: the application runs on with none open.
        Click::Open { bot, conversation } => {
            match conversation {
                Some(conversation) => app.open_conversation(&bot, &conversation),
                None => app.open(&bot),
            }
            follow_replies(app);
            act.show_main_window();
        }
        Click::Reply {
            bot,
            conversation,
            text,
        } => {
            let nonce = app.nonce();
            let key = format!("notify:{nonce}");
            app.run(
                &key,
                "prompt",
                json!({"bot": bot, "conversation": conversation, "nonce": nonce, "text": text}),
                &[],
            );
            app.shell.notices.sent.push(Reply {
                key,
                bot,
                conversation,
                text,
                only_here: false,
            });
            // Before the first connection it is refused at once.
            follow_replies(app);
        }
        Click::Answer {
            bot,
            conversation,
            question,
            choice,
        } => {
            app.shell.notices.answers.push(Answer {
                key: None,
                bot,
                conversation,
                question,
                choice,
            });
            follow_answers(app);
        }
    }
}

#[cfg(target_os = "macos")]
pub use system::Dock;

/// The Mac's notification centre and Dock tile.
#[cfg(target_os = "macos")]
mod system {
    use super::{ALLOW, Click, DENY, Notifier, Post, REPLY};
    use block2::{DynBlock, RcBlock};
    use objc2::rc::Retained;
    use objc2::runtime::{Bool, ProtocolObject};
    use objc2::{AllocAnyThread, DefinedClass, MainThreadMarker, define_class, msg_send, sel};
    use objc2_app_kit::{
        NSApplication, NSApplicationDidBecomeActiveNotification,
        NSApplicationDidResignActiveNotification, NSWindowDidBecomeKeyNotification,
        NSWindowDidChangeOcclusionStateNotification, NSWindowDidResignKeyNotification, NSWorkspace,
        NSWorkspaceScreensDidSleepNotification, NSWorkspaceSessionDidResignActiveNotification,
        NSWorkspaceWillSleepNotification,
    };
    use objc2_foundation::{
        NSArray, NSBundle, NSDistributedNotificationCenter, NSError, NSNotification,
        NSNotificationCenter, NSNotificationSuspensionBehavior, NSObject, NSObjectProtocol, NSSet,
        NSString,
    };
    use objc2_user_notifications::{
        UNAuthorizationOptions, UNMutableNotificationContent, UNNotificationAction,
        UNNotificationActionOptions, UNNotificationCategory, UNNotificationCategoryOptions,
        UNNotificationRequest, UNNotificationResponse, UNTextInputNotificationAction,
        UNTextInputNotificationResponse, UNUserNotificationCenter,
        UNUserNotificationCenterDelegate,
    };
    use std::ptr::NonNull;
    use std::sync::{Arc, OnceLock};

    type OnClick = Arc<dyn Fn(Click) + Send + Sync>;

    /// The category of a notification with buttons.
    const CATEGORY: &str = "bate.question";
    /// The category of one that can be answered with words.
    const DONE: &str = "bate.done";

    struct Ivars {
        on_click: OnClick,
    }

    define_class!(
        #[unsafe(super(NSObject))]
        #[ivars = Ivars]
        #[name = "BateNativeNotificationDelegate"]
        struct Delegate;

        // SAFETY: the superclass is `NSObject`, which implements the protocol.
        unsafe impl NSObjectProtocol for Delegate {}

        // SAFETY: the one method below has the selector and the argument types that the protocol
        // declares for it.
        unsafe impl UNUserNotificationCenterDelegate for Delegate {
            #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
            fn did_receive(
                &self,
                _center: &UNUserNotificationCenter,
                response: &UNNotificationResponse,
                done: &DynBlock<dyn Fn()>,
            ) {
                let id = response.notification().request().identifier().to_string();
                let action = response.actionIdentifier().to_string();
                let typed = response
                    .downcast_ref::<UNTextInputNotificationResponse>()
                    .map_or_else(String::new, |r| r.userText().to_string());
                if let Some(click) = Click::of(&id, &action, &typed) {
                    (self.ivars().on_click)(click);
                }
                done.call(());
            }
        }
    );

    type OnAway = Arc<dyn Fn() + Send + Sync>;

    define_class!(
        #[unsafe(super(NSObject))]
        #[ivars = OnAway]
        #[name = "BateNativeAwayObserver"]
        struct Away;

        impl Away {
            #[unsafe(method(away:))]
            fn away(&self, _notification: &NSNotification) {
                (self.ivars())();
            }
        }
    );

    // SAFETY: the delegate holds a closure that is `Send` and `Sync` and nothing else; the system
    // calls it from its own queue.
    unsafe impl Send for Delegate {}
    // SAFETY: as for `Send`: the closure is `Sync`, and nothing else is shared.
    unsafe impl Sync for Delegate {}

    /// The notification centre keeps its delegate weakly.
    static DELEGATE: OnceLock<Retained<Delegate>> = OnceLock::new();

    /// Only an app in a bundle has a notification centre; a bare `native` from a build folder has
    /// none, and asking for it is an exception.
    fn bundled() -> bool {
        NSBundle::mainBundle().bundleIdentifier().is_some()
    }

    /// The system's own: posts from a bundle only, and does nothing, without a crash, from a bare
    /// program. Not exercised here against the real notification centre: it needs `Bate.app` and the
    /// person's leave.
    pub struct Dock;

    impl Notifier for Dock {
        fn post(&self, post: &Post) -> Result<(), String> {
            if !bundled() {
                return Err("notifications need Bate.app".into());
            }
            let id = post.identifier();
            let (title, body) = (post.notice.title.clone(), post.notice.body.clone());
            let category = match (post.notice.actions, post.notice.reply) {
                (true, _) => Some(CATEGORY),
                (false, true) => Some(DONE),
                (false, false) => None,
            };
            let granted = RcBlock::new(move |granted: Bool, _error: *mut NSError| {
                if !granted.as_bool() {
                    return;
                }
                let content = UNMutableNotificationContent::new();
                content.setTitle(&NSString::from_str(&title));
                content.setBody(&NSString::from_str(&body));
                if let Some(category) = category {
                    content.setCategoryIdentifier(&NSString::from_str(category));
                }
                let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
                    &NSString::from_str(&id),
                    &content,
                    None,
                );
                UNUserNotificationCenter::currentNotificationCenter()
                    .addNotificationRequest_withCompletionHandler(&request, None);
            });
            UNUserNotificationCenter::currentNotificationCenter()
                .requestAuthorizationWithOptions_completionHandler(
                    UNAuthorizationOptions::Alert,
                    &granted,
                );
            Ok(())
        }

        fn frontmost(&self) -> bool {
            MainThreadMarker::new()
                .is_some_and(|main| NSApplication::sharedApplication(main).isActive())
        }

        fn front_pid(&self) -> Option<i32> {
            let app = NSWorkspace::sharedWorkspace().frontmostApplication()?;
            // SAFETY: the method takes nothing and returns a `pid_t`, which is an `i32`.
            let pid: i32 = unsafe { msg_send![&*app, processIdentifier] };
            (pid > 0).then_some(pid)
        }

        fn watch_front(&self, on_change: Arc<dyn Fn(bool) + Send + Sync>) {
            let center = NSNotificationCenter::defaultCenter();
            // A window that becomes visible again (un-minimized, uncovered) counts as coming
            // back, if Bate is in front: Quick Ask's panel has the keys over another app. The
            // center keeps each observer for the life of the program.
            // SAFETY: these are AppKit's notification names, constants of the framework.
            let kinds: [(&objc2_foundation::NSNotificationName, Option<bool>); 5] = unsafe {
                [
                    (NSApplicationDidBecomeActiveNotification, Some(true)),
                    (NSApplicationDidResignActiveNotification, Some(false)),
                    (NSWindowDidBecomeKeyNotification, None),
                    (NSWindowDidResignKeyNotification, Some(false)),
                    (NSWindowDidChangeOcclusionStateNotification, None),
                ]
            };
            for (name, front) in kinds {
                let on_change = on_change.clone();
                let block = RcBlock::new(move |_: NonNull<NSNotification>| {
                    // The other changes do not say whether Bate is in front: the app is asked.
                    let front = front.unwrap_or_else(|| {
                        MainThreadMarker::new()
                            .is_some_and(|main| NSApplication::sharedApplication(main).isActive())
                    });
                    on_change(front);
                });
                // SAFETY: `block` is a valid notification block and is kept by the center; it is
                // run on the thread that posts the notification.
                let _ = unsafe {
                    center.addObserverForName_object_queue_usingBlock(
                        Some(name),
                        None,
                        None,
                        &block,
                    )
                };
            }
        }

        fn watch_away(&self, on_away: OnAway) {
            // The workspace has a centre of its own, which keeps each observer as the other does.
            let center = NSWorkspace::sharedWorkspace().notificationCenter();
            // SAFETY: these are AppKit's notification names, constants of the framework.
            let names = unsafe {
                [
                    NSWorkspaceSessionDidResignActiveNotification,
                    NSWorkspaceWillSleepNotification,
                    NSWorkspaceScreensDidSleepNotification,
                ]
            };
            for name in names {
                let on_away = on_away.clone();
                let block = RcBlock::new(move |_: NonNull<NSNotification>| on_away());
                // SAFETY: as for the blocks of `watch_front`.
                let _ = unsafe {
                    center.addObserverForName_object_queue_usingBlock(
                        Some(name),
                        None,
                        None,
                        &block,
                    )
                };
            }
            // The lock is told to every program, by a name that no framework declares. AppKit holds
            // such notices back while another app is in front, unless they are asked for at once,
            // which takes an observer with a method.
            let this = Away::alloc().set_ivars(on_away);
            // SAFETY: as for the delegate in `listen`.
            let observer: Retained<Away> = unsafe { msg_send![super(this), init] };
            // SAFETY: `away:` is a method of the observer's that takes the notification.
            unsafe {
                NSDistributedNotificationCenter::defaultCenter()
                    .addObserver_selector_name_object_suspensionBehavior(
                        &observer,
                        sel!(away:),
                        Some(&NSString::from_str("com.apple.screenIsLocked")),
                        None,
                        NSNotificationSuspensionBehavior::DeliverImmediately,
                    );
            }
            // The centre does not keep it: it is there for the life of the program.
            let _ = Retained::into_raw(observer);
        }

        fn listen(&self, on_click: OnClick) {
            if !bundled() {
                return;
            }
            let delegate = DELEGATE.get_or_init(|| {
                let this = Delegate::alloc().set_ivars(Ivars { on_click });
                // SAFETY: `this` was allocated just above with its ivars set, and the superclass
                // is `NSObject`, whose `init` takes no argument and returns the object it is sent to.
                unsafe { msg_send![super(this), init] }
            });
            let center = UNUserNotificationCenter::currentNotificationCenter();
            center.setDelegate(Some(ProtocolObject::from_ref(&**delegate)));
            let button = |id: &str, title: &str, options| {
                UNNotificationAction::actionWithIdentifier_title_options(
                    &NSString::from_str(id),
                    &NSString::from_str(title),
                    options,
                )
            };
            let actions = NSArray::from_retained_slice(&[
                button(ALLOW, "Allow once", UNNotificationActionOptions::empty()),
                button(DENY, "Deny", UNNotificationActionOptions::Destructive),
            ]);
            let reply = UNTextInputNotificationAction::actionWithIdentifier_title_options_textInputButtonTitle_textInputPlaceholder(
                &NSString::from_str(REPLY),
                &NSString::from_str("Reply"),
                UNNotificationActionOptions::empty(),
                &NSString::from_str("Send"),
                &NSString::from_str("Next message"),
            );
            let category = |id: &str, actions: &NSArray<UNNotificationAction>| {
                UNNotificationCategory::categoryWithIdentifier_actions_intentIdentifiers_options(
                    &NSString::from_str(id),
                    actions,
                    &NSArray::new(),
                    UNNotificationCategoryOptions::empty(),
                )
            };
            center.setNotificationCategories(&NSSet::from_retained_slice(&[
                category(CATEGORY, &actions),
                category(DONE, &NSArray::from_retained_slice(&[reply.into_super()])),
            ]));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::Secret;

    fn ask(over: impl FnOnce(&mut Question)) -> Question {
        let mut q = Question {
            question: "q1".to_owned(),
            title: "Run a command?".to_owned(),
            options: ["Approve", "Conversation", "Always", "Deny"]
                .map(str::to_owned)
                .to_vec(),
            kind: Some("run".to_owned()),
            target: Some("ls -l".to_owned()),
            secret: None,
            folder: None,
            detail: None,
            asked_by: None,
            agent: None,
            risk: None,
        };
        over(&mut q);
        q
    }

    #[test]
    fn a_card_with_text_of_its_own_to_read_has_no_buttons_in_a_notification() {
        let q = ask(|q| {
            q.kind = Some("write".to_owned());
            q.detail = Some("Owes Bo 12 EUR.".to_owned());
        });
        assert!(!notice_for("A", &q).actions);
    }

    #[test]
    fn each_kind_that_is_asked_about_once_has_buttons_and_a_kind_asked_every_time_or_none_opens_the_window()
     {
        for kind in ["read", "write", "run", "connector", "apple_read"] {
            let q = ask(|q| q.kind = Some(kind.to_owned()));
            assert!(notice_for("A", &q).actions, "{kind}");
        }
        for kind in [Some("apple_change"), None, Some("something_new")] {
            let q = ask(|q| q.kind = kind.map(str::to_owned));
            assert!(!notice_for("A", &q).actions, "{kind:?}");
        }
    }

    #[test]
    fn hidden_or_direction_changing_characters_leave_out_the_buttons_and_the_text() {
        type Change = Box<dyn Fn(&mut Question)>;
        let cases: Vec<Change> = vec![
            Box::new(|q| q.target = Some("rm\u{200B} -rf x".to_owned())),
            Box::new(|q| q.title = "Run\u{202E}?".to_owned()),
            Box::new(|q| q.folder = Some("/a\u{2066}b".to_owned())),
            Box::new(|q| q.asked_by = Some(vec!["Bo\u{200D}b".to_owned()])),
        ];
        for over in cases {
            let n = notice_for("A", &ask(|q| over(q)));
            assert!(!n.actions);
            for word in ["rm", "Run", "/a", "Bo"] {
                assert!(!n.body.contains(word), "{word} in {}", n.body);
            }
        }
        assert!(!notice_for("Bo\u{200E}b", &ask(|_| {})).actions);
    }

    #[test]
    fn a_long_target_is_cut_by_characters_and_says_so_with_no_buttons_and_a_short_one_is_whole() {
        let long = notice_for("A", &ask(|q| q.target = Some("x".repeat(500))));
        let cut = format!(
            "A: Run a command?\n{}… (cut: open Bate to read all of it)",
            "x".repeat(160)
        );
        assert_eq!(long.body, cut);
        assert!(!long.actions);
        let whole = notice_for("A", &ask(|q| q.target = Some("y".repeat(160))));
        assert!(whole.body.ends_with(&"y".repeat(160)));
        assert!(whole.actions);
        // What it cannot show as it is has no buttons either: more than one line, a long title.
        assert!(!notice_for("A", &ask(|q| q.target = Some("ls\nrm -rf x".to_owned()))).actions);
        assert!(!notice_for("A", &ask(|q| q.title = "t".repeat(161))).actions);
        // A character outside the basic plane is one character, never half of one.
        let emoji = notice_for("A", &ask(|q| q.target = Some("😀".repeat(161))));
        assert!(
            emoji
                .body
                .contains(&format!("\n{}… (cut", "😀".repeat(160)))
        );
    }

    #[test]
    fn a_secret_is_asked_for_in_the_window_never_answered_from_a_notification() {
        let q = ask(|q| {
            q.secret = Some(Secret {
                name: "token".to_owned(),
                site: "example.test".to_owned(),
            })
        });
        let n = notice_for("Maple", &q);
        assert!(!n.actions);
        assert_eq!(
            n.body,
            "Maple asks for a secret for example.test. Open Bate to give or refuse it."
        );
    }

    #[test]
    fn hidden_or_direction_changing_characters_in_a_secret_leave_out_the_site_and_the_text() {
        for (name, site) in [
            ("entry", "bank\u{202E}.example"),
            ("field\u{200B}label", "example.test"),
        ] {
            let q = ask(|q| {
                q.secret = Some(Secret {
                    name: name.to_owned(),
                    site: site.to_owned(),
                });
            });
            let n = notice_for("Maple", &q);
            assert!(!n.actions);
            assert_eq!(n.title, "A bot needs you");
            for word in ["bank", "example", "field", "Maple"] {
                assert!(!n.body.contains(word), "{word} in {}", n.body);
            }
        }
    }

    #[test]
    fn a_button_answers_that_question_with_allow_once_or_deny_and_nothing_else() {
        let id = "b1\nc9\nq\nwith a line break";
        assert_eq!(
            Click::of(id, ALLOW, "words"),
            Some(Click::Answer {
                bot: "b1".to_owned(),
                conversation: "c9".to_owned(),
                question: "q\nwith a line break".to_owned(),
                choice: "Approve",
            })
        );
        assert!(matches!(
            Click::of(id, DENY, "words"),
            Some(Click::Answer { choice: "Deny", .. })
        ));
        // The body (a click), a button of the system's, and any other word open the bot.
        for action in [
            "com.apple.UNNotificationDefaultActionIdentifier",
            "Always",
            "Conversation",
            "",
        ] {
            assert_eq!(
                Click::of(id, action, "words"),
                Some(Click::Open {
                    bot: "b1".to_owned(),
                    conversation: Some("c9".to_owned()),
                }),
                "{action:?}"
            );
        }
        // Words are sent to that conversation; without any, it is opened.
        assert_eq!(
            Click::of(id, REPLY, " yes\n"),
            Some(Click::Reply {
                bot: "b1".to_owned(),
                conversation: "c9".to_owned(),
                text: "yes".to_owned(),
            })
        );
        assert!(matches!(
            Click::of(id, REPLY, " "),
            Some(Click::Open { .. })
        ));
        // An identifier that does not name a bot, a conversation and a question answers nothing.
        for bad in ["b1\nc9", "b1\nc9\n", "a'b\nc9\nq1", "b1\nc 9\nq1", ""] {
            assert_eq!(Click::of(bad, ALLOW, "words"), None, "{bad:?}");
        }
    }

    #[test]
    fn only_a_plain_id_may_be_a_bots_or_a_conversations() {
        assert!(is_id("3f9c-A_1"));
        for refused in ["", "a'b", "a b", "a\nb", "a);alert(1", &"a".repeat(65)] {
            assert!(!is_id(refused), "{refused:?}");
        }
        assert_eq!(Click::of("a'b\nq", "x", "words"), None);
        assert_eq!(Click::of("", "x", "words"), None);
    }
}
