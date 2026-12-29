//! What Bate tells the person while they look elsewhere: a system notification when a bot asks a
//! question its chat does not show (`notice.ts`, `notifyWaiting` of the page's shell), and the
//! Dock's badge with the number of conversations that need them (`attention.ts`).
//!
//! What is said, and when, is rules over the state of the window. Saying it to the system is a
//! trait ([`Notifier`]), as the voice is, so that a test puts a [`Recorder`] in place of the Mac's
//! and nothing is posted: [`Quiet`] does nothing, [`Dock`] is macOS's own (a notification needs
//! the app to be in a bundle, and with none it posts nothing and says so).

use crate::app::App;
use crate::attention::needs_count;
use crate::chat::Question;
use crate::reveal::has_hidden;
use serde::Deserialize;
use serde_json::Value;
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
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            level: "approvals_only".to_owned(),
            quiet_start: "22:00".to_owned(),
            quiet_end: "08:00".to_owned(),
            snooze_until_ms: 0,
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

/// What a notification for a waiting question says, and whether it has the buttons "Allow once"
/// and "Deny".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub title: String,
    pub body: String,
    pub actions: bool,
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
            actions: false,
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
            actions: false,
        };
    }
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

/// What a person did with a notification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Click {
    /// The body: show the bot.
    Open { bot: String },
    /// A button: only "Approve" and "Deny", never "Always" or "Conversation".
    Answer {
        bot: String,
        conversation: String,
        question: String,
        choice: &'static str,
    },
}

impl Click {
    /// What `action` of the notification `identifier` is: a button answers, the body (or any
    /// other action) opens the bot. None when the identifier names no bot.
    pub fn of(identifier: &str, action: &str) -> Option<Click> {
        let mut parts = identifier.splitn(3, '\n');
        let (bot, conversation, question) = (parts.next()?, parts.next(), parts.next());
        if !is_id(bot) {
            return None;
        }
        let choice = match action {
            ALLOW => "Approve",
            DENY => "Deny",
            _ => {
                return Some(Click::Open {
                    bot: bot.to_owned(),
                });
            }
        };
        let (conversation, question) = (conversation?, question?);
        (is_id(conversation) && !question.is_empty()).then(|| Click::Answer {
            bot: bot.to_owned(),
            conversation: conversation.to_owned(),
            question: question.to_owned(),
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
    /// What a click on a notification does: `on_click` is called on any thread.
    fn listen(&self, on_click: Arc<dyn Fn(Click) + Send + Sync>);
    /// Tells `on_change` when the window comes to the front (`true`: the app became active, the
    /// window became key or visible) and when it stops being (`false`). Called on any thread.
    fn watch_front(&self, on_change: Arc<dyn Fn(bool) + Send + Sync>);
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
}

/// What is told when the window comes to the front or leaves it.
type Fronted = Arc<dyn Fn(bool) + Send + Sync>;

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

    /// The person clicks a notification (`action` is its body, or "allow" or "deny").
    pub fn click(&self, identifier: &str, action: &str) {
        let click = Click::of(identifier, action).expect("the identifier names a bot");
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

    fn listen(&self, on_click: Arc<dyn Fn(Click) + Send + Sync>) {
        *self.clicked.lock().unwrap_or_else(|e| e.into_inner()) = Some(on_click);
    }

    fn watch_front(&self, on_change: Fronted) {
        *self.fronted.lock().unwrap_or_else(|e| e.into_inner()) = Some(on_change);
    }
}

/// What the window keeps of what it told the system.
#[derive(Debug, Default)]
pub struct Page {
    /// The count the Dock shows, once it has been set.
    badge: Option<usize>,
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
    }
    const KINDS: [&str; 4] = ["routine_failed", "routine_missed", "question", "several"];
    let Ok(frame) = serde_json::from_str::<Frame>(line) else {
        return false;
    };
    if frame.r#type != "notice" || !KINDS.contains(&frame.kind.as_str()) {
        return false;
    }
    if app.shell.notifier.frontmost() {
        return true;
    }
    let (title, body) = if has_hidden([frame.title.as_str(), frame.message.as_str()]) {
        let body = "Open Bate to read it: some characters in it cannot be seen.";
        ("A bot needs you".to_owned(), body.to_owned())
    } else {
        (frame.title, frame.message)
    };
    // The routine or the question told of again takes the place of its older banner.
    let question = format!("{}: {title}", frame.kind);
    let _ = app.shell.notifier.post(&Post {
        bot: frame.bot,
        conversation: String::new(),
        question,
        notice: Notice {
            title,
            body,
            actions: false,
        },
    });
    true
}

/// The Dock's badge follows the conversations that need the person (the Activity screen's "Needs
/// you"): set when the count changes, and once the service has said. It is the application's
/// (`Act::set_badge`), so it holds with no window open.
pub fn after_lines(app: &mut App, act: &mut Act) {
    let Some(items) = &app.state.attention else {
        return;
    };
    let count = needs_count(items);
    if app.shell.notices.badge != Some(count) {
        app.shell.notices.badge = Some(count);
        act.set_badge(if count == 0 {
            String::new()
        } else {
            count.to_string()
        });
    }
}

/// A click on a notification: the body shows the bot; a button answers its question.
pub fn clicked(app: &mut App, act: &mut Act, click: Click) {
    match click {
        // The body shows the bot, in a window: the application runs on with none open.
        Click::Open { bot } => {
            app.open(&bot);
            act.show_main_window();
        }
        Click::Answer {
            bot,
            conversation,
            question,
            choice,
        } => app.answer_in(&bot, &conversation, &question, choice),
    }
}

#[cfg(target_os = "macos")]
pub use system::Dock;

/// The Mac's notification centre and Dock tile.
#[cfg(target_os = "macos")]
mod system {
    use super::{ALLOW, Click, DENY, Notifier, Post};
    use block2::{DynBlock, RcBlock};
    use objc2::rc::Retained;
    use objc2::runtime::{Bool, ProtocolObject};
    use objc2::{AllocAnyThread, DefinedClass, MainThreadMarker, define_class, msg_send};
    use objc2_app_kit::{
        NSApplication, NSApplicationDidBecomeActiveNotification,
        NSApplicationDidResignActiveNotification, NSWindowDidBecomeKeyNotification,
        NSWindowDidChangeOcclusionStateNotification, NSWindowDidResignKeyNotification,
    };
    use objc2_foundation::{
        NSArray, NSBundle, NSError, NSNotification, NSNotificationCenter, NSObject,
        NSObjectProtocol, NSSet, NSString,
    };
    use objc2_user_notifications::{
        UNAuthorizationOptions, UNMutableNotificationContent, UNNotificationAction,
        UNNotificationActionOptions, UNNotificationCategory, UNNotificationCategoryOptions,
        UNNotificationRequest, UNNotificationResponse, UNUserNotificationCenter,
        UNUserNotificationCenterDelegate,
    };
    use std::ptr::NonNull;
    use std::sync::{Arc, OnceLock};

    type OnClick = Arc<dyn Fn(Click) + Send + Sync>;

    /// The category of a notification with buttons.
    const CATEGORY: &str = "bate.question";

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
                if let Some(click) = Click::of(&id, &action) {
                    (self.ivars().on_click)(click);
                }
                done.call(());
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
            let actions = post.notice.actions;
            let granted = RcBlock::new(move |granted: Bool, _error: *mut NSError| {
                if !granted.as_bool() {
                    return;
                }
                let content = UNMutableNotificationContent::new();
                content.setTitle(&NSString::from_str(&title));
                content.setBody(&NSString::from_str(&body));
                if actions {
                    content.setCategoryIdentifier(&NSString::from_str(CATEGORY));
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

        fn watch_front(&self, on_change: Arc<dyn Fn(bool) + Send + Sync>) {
            let center = NSNotificationCenter::defaultCenter();
            // A window that becomes visible again (un-minimized, uncovered) counts as coming
            // back; the center keeps each observer for the life of the program.
            // SAFETY: these are AppKit's notification names, constants of the framework.
            let kinds: [(&objc2_foundation::NSNotificationName, Option<bool>); 5] = unsafe {
                [
                    (NSApplicationDidBecomeActiveNotification, Some(true)),
                    (NSApplicationDidResignActiveNotification, Some(false)),
                    (NSWindowDidBecomeKeyNotification, Some(true)),
                    (NSWindowDidResignKeyNotification, Some(false)),
                    (NSWindowDidChangeOcclusionStateNotification, None),
                ]
            };
            for (name, front) in kinds {
                let on_change = on_change.clone();
                let block = RcBlock::new(move |_: NonNull<NSNotification>| {
                    // An occlusion change says only that visibility moved: the app is asked.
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
            let category =
                UNNotificationCategory::categoryWithIdentifier_actions_intentIdentifiers_options(
                    &NSString::from_str(CATEGORY),
                    &actions,
                    &NSArray::new(),
                    UNNotificationCategoryOptions::empty(),
                );
            center.setNotificationCategories(&NSSet::from_retained_slice(&[category]));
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
    fn a_question_that_may_be_granted_gets_the_two_buttons_and_names_the_bot_the_action_and_the_target()
     {
        let n = notice_for("Analyst", &ask(|_| {}));
        assert!(n.actions);
        assert_eq!(n.title, "Needs you");
        assert_eq!(n.body, "Analyst: Run a command?\nls -l");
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
    fn a_question_without_both_plain_choices_has_no_buttons() {
        let only_approve = ask(|q| q.options = vec!["Approve".to_owned()]);
        assert!(!notice_for("A", &only_approve).actions);
        let maybe = ask(|q| q.options = vec!["Deny".to_owned(), "Maybe".to_owned()]);
        assert!(!notice_for("A", &maybe).actions);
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
    fn line_breaks_in_a_target_are_shown_as_spaces() {
        let q = ask(|q| q.target = Some("to: ada\n\n  text: hi".to_owned()));
        assert_eq!(
            notice_for("A", &q).body,
            "A: Run a command?\nto: ada text: hi"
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
    fn a_click_finds_the_bot_in_the_identifier() {
        let id = Post {
            bot: "b_1-x".to_owned(),
            conversation: "c1".to_owned(),
            question: "q7".to_owned(),
            notice: notice_for("A", &ask(|_| {})),
        }
        .identifier();
        assert_eq!(
            Click::of(&id, "com.apple.UNNotificationDefaultActionIdentifier"),
            Some(Click::Open {
                bot: "b_1-x".to_owned()
            })
        );
    }

    #[test]
    fn a_button_answers_that_question_with_allow_once_or_deny_and_nothing_else() {
        let id = "b1\nc9\nq\nwith a line break";
        assert_eq!(
            Click::of(id, ALLOW),
            Some(Click::Answer {
                bot: "b1".to_owned(),
                conversation: "c9".to_owned(),
                question: "q\nwith a line break".to_owned(),
                choice: "Approve",
            })
        );
        assert!(matches!(
            Click::of(id, DENY),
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
                Click::of(id, action),
                Some(Click::Open {
                    bot: "b1".to_owned()
                }),
                "{action:?}"
            );
        }
        // An identifier that does not name a bot, a conversation and a question answers nothing.
        for bad in ["b1\nc9", "b1\nc9\n", "a'b\nc9\nq1", "b1\nc 9\nq1", ""] {
            assert_eq!(Click::of(bad, ALLOW), None, "{bad:?}");
        }
    }

    #[test]
    fn only_a_plain_id_may_be_a_bots_or_a_conversations() {
        assert!(is_id("3f9c-A_1"));
        for refused in ["", "a'b", "a b", "a\nb", "a);alert(1", &"a".repeat(65)] {
            assert!(!is_id(refused), "{refused:?}");
        }
        assert_eq!(Click::of("a'b\nq", "x"), None);
        assert_eq!(Click::of("", "x"), None);
    }

    #[test]
    fn allows_approval_obeys_silent_snooze_and_midnight_wrapping_quiet_hours() {
        let now = 1_700_000_000_000_i64;
        let default = Policy::default();
        assert_eq!(default.level, "approvals_only");
        assert_eq!(default.quiet_start, "22:00");
        assert_eq!(default.quiet_end, "08:00");
        assert_eq!(default.snooze_until_ms, 0);

        // Outside quiet hours: 21:45 (picture_now) and 08:00 are allowed.
        assert!(allows_approval(&default, now, 21 * 60 + 45));
        assert!(allows_approval(&default, now, 8 * 60));
        // Inside midnight-wrapping quiet hours: 22:00, 23:30, 00:00, 07:59 are suppressed.
        assert!(!allows_approval(&default, now, 22 * 60));
        assert!(!allows_approval(&default, now, 23 * 60 + 30));
        assert!(!allows_approval(&default, now, 0));
        assert!(!allows_approval(&default, now, 7 * 60 + 59));

        // Same-day quiet hours (13:00..14:00).
        let daytime = Policy {
            quiet_start: "13:00".to_owned(),
            quiet_end: "14:00".to_owned(),
            ..default.clone()
        };
        assert!(allows_approval(&daytime, now, 12 * 60 + 59));
        assert!(!allows_approval(&daytime, now, 13 * 60));
        assert!(allows_approval(&daytime, now, 14 * 60));

        // Empty or equal quiet hours disable quiet window.
        let no_quiet = Policy {
            quiet_start: String::new(),
            quiet_end: String::new(),
            ..default.clone()
        };
        assert!(allows_approval(&no_quiet, now, 23 * 60));
        let equal_quiet = Policy {
            quiet_start: "22:00".to_owned(),
            quiet_end: "22:00".to_owned(),
            ..default.clone()
        };
        assert!(allows_approval(&equal_quiet, now, 22 * 60));

        // Silent suppresses even outside quiet hours.
        let silent = Policy {
            level: "silent".to_owned(),
            ..no_quiet.clone()
        };
        assert!(!allows_approval(&silent, now, 12 * 60));

        // Snooze suppresses strictly while snooze_until_ms > now_ms.
        let snoozed = Policy {
            snooze_until_ms: (now + 60_000) as u64,
            ..no_quiet
        };
        assert!(!allows_approval(&snoozed, now, 12 * 60));
        assert!(!allows_approval(&snoozed, now + 59_999, 12 * 60));
        assert!(allows_approval(&snoozed, now + 60_000, 12 * 60));
    }
}
