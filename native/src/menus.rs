//! What the application has outside its windows: the menu bar with its items and chords, and the
//! item in the status bar.
//! Both are the first window's runtime's, made from its state (weft asks for them after every
//! turn), so what is enabled follows what is open. The app runs on with no window open, and comes
//! back from the Dock or from the status item (`prepare` in `window`).
//!
//! The items that need a window (Settings, New Bot, Find, the palette) bring the first window
//! back when it was closed, then do what their chord does: they are the chords' own actions, so a
//! chord and its item cannot differ. Behind a sheet or the palette that is open, none of them does
//! anything, as the chords do not.
//!
//! # While a menu is open
//!
//! weft makes both menus again after every change of the state, and gives the system a new one
//! only when it differs from the last. It does so also while the menu is open. The open one then
//! keeps its old lines on the screen, but weft knows a line by its place alone: a press would run
//! what has come to that place since. So what the lines are made from is held from the moment a
//! menu opens until its press was taken ([`Menus`]).

use crate::app::{App, COMPOSER, Screen};
use crate::attention::{self, AttentionItem, Section};
use crate::palette::{self, covered};
use crate::{reveal, text_size, today};
use std::cell::{Cell, Ref, RefCell};
use std::sync::{Arc, Mutex, PoisonError};
use weft::{Act, Command, Menu, MenuBar, MenuEntry, Standard, Strings, Tray};

/// The status item's mark. macOS draws its shape in the menu bar's own colour, so it is the letter
/// alone, not the app's icon (`window/icons/make.sh`).
const ICON: &[u8] = include_bytes!("../../window/icons/tray.png");

/// The name the system's own items (About, Hide, Quit) carry.
pub const NAME: &str = "Bate";

/// The most conversations under each of the status item's two headings.
const MOST: usize = 5;
/// The most characters of a conversation's line: the menu is as wide as its longest.
const LINE: usize = 60;
/// How long after a menu shut its lines are still held: the system says that it shut before it
/// says which line was chosen.
#[cfg(target_os = "macos")]
const PRESS: std::time::Duration = std::time::Duration::from_millis(500);

/// What the menus were last made from, which holds while one of them is open.
#[derive(Default)]
pub struct Menus {
    pub open: Open,
    undo: Cell<bool>,
    made: RefCell<Made>,
}

/// Whether a menu of the program is open, and how many were opened so far.
#[derive(Clone, Default)]
pub struct Open(Arc<Mutex<(bool, u32)>>);

impl Open {
    fn with<R>(&self, what: impl FnOnce(&mut (bool, u32)) -> R) -> R {
        what(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn holds(&self) -> bool {
        self.with(|(open, _)| *open)
    }

    /// A menu opens. Gives its number.
    pub fn began(&self) -> u32 {
        self.with(|(open, times)| {
            *open = true;
            *times = times.wrapping_add(1);
            *times
        })
    }

    fn times(&self) -> u32 {
        self.with(|(_, times)| *times)
    }

    /// The menu of this number is done with. False when another was opened since.
    pub fn ended(&self, number: u32) -> bool {
        self.with(|(open, times)| {
            let last = *times == number;
            *open &= !last;
            last
        })
    }
}

/// What the status item's own lines say.
#[derive(Default)]
struct Made {
    /// How long the meeting that is recorded is.
    recording: Option<String>,
    /// How many things wait for the person: the Dock's number.
    waiting: usize,
    /// The number stands beside the sign.
    beside: bool,
    needs: Vec<Chat>,
    working: Vec<Chat>,
    /// Today has more than the lines here.
    more: bool,
    paused: Vec<String>,
}

/// The line of one conversation.
struct Chat {
    bot: String,
    conversation: String,
    says: String,
}

impl Made {
    fn of(app: &App) -> Made {
        let mut made = Made {
            recording: crate::meeting::running_time(app),
            beside: app.settings.menu_number,
            paused: today::pause_report(app),
            ..Made::default()
        };
        // As for the Dock, nothing is said before the service has.
        let Some(items) = app.state.attention.as_deref() else {
            return made;
        };
        made.waiting = today::waiting(app);
        for (section, _, members) in attention::grouped(items) {
            let lines = || members.iter().filter_map(|item| chat(app, item)).take(MOST);
            match section {
                Section::Needs => made.needs = lines().collect(),
                Section::Working => {
                    made.working = lines().collect();
                    made.more = members.len() > made.working.len();
                }
                Section::Done | Section::Failed => {}
            }
        }
        made.more |= made.waiting > made.needs.len();
        made
    }
}

/// `Bot: title` on one line, with what hides in it marked; none for a bot that was deleted.
fn chat(app: &App, item: &AttentionItem) -> Option<Chat> {
    let bot = app.state.bots.iter().find(|b| b.id == item.bot)?;
    let says = format!("{}: {}", bot.name, item.name());
    let says = reveal::mark_unseen(&says).unwrap_or(says);
    let mut says = says.split_whitespace().collect::<Vec<_>>().join(" ");
    if let Some((end, _)) = says.char_indices().nth(LINE) {
        says.truncate(end);
        says.push('…');
    }
    Some(Chat {
        bot: item.bot.clone(),
        conversation: item.conversation.clone(),
        says,
    })
}

fn made(app: &App) -> Ref<'_, Made> {
    let menus = &app.shell.menus;
    if !menus.open.holds() {
        *menus.made.borrow_mut() = Made::of(app);
    }
    menus.made.borrow()
}

/// A line that only says something.
fn heading(says: impl Into<String>) -> Command<App> {
    Command::new(says).enabled(false)
}

fn chat_item(chat: &Chat) -> Command<App> {
    let (bot, conversation) = (chat.bot.clone(), chat.conversation.clone());
    Command::new(&chat.says).action(move |app: &mut App, act| {
        // Deleted while the menu was open.
        if !app.state.bots.iter().any(|b| b.id == bot) {
            return show_today(app, act);
        }
        palette::close(app);
        app.open_conversation(&bot, &conversation);
        act.focus(COMPOSER);
        act.show_main_window();
    })
}

fn show_today(app: &mut App, act: &mut Act) {
    palette::close(app);
    app.go(Screen::Today);
    today::show(app, today::Tab::Now);
    act.show_main_window();
}

/// The system says when a menu of the program opens and shuts.
#[cfg(target_os = "macos")]
pub fn watch_open(app: &App) {
    use block2::RcBlock;
    use objc2_app_kit::{NSMenuDidBeginTrackingNotification, NSMenuDidEndTrackingNotification};
    use objc2_foundation::{NSNotification, NSNotificationCenter};
    use std::ptr::NonNull;

    let Some(proxy) = app.proxy().cloned() else {
        return;
    };
    let open = app.shell.menus.open.clone();
    let began = {
        let open = open.clone();
        RcBlock::new(move |_: NonNull<NSNotification>| {
            open.began();
        })
    };
    let ended = RcBlock::new(move |_: NonNull<NSNotification>| {
        let (number, open, proxy) = (open.times(), open.clone(), proxy.clone());
        std::thread::spawn(move || {
            std::thread::sleep(PRESS);
            // A busy main thread may not have taken the press by then. What is sent now comes
            // after it, but the two may be taken in one go: the second waits for the next.
            let again = proxy.clone();
            proxy.send(move |_: &mut App, _| {
                again.send(move |_: &mut App, _| {
                    open.ended(number);
                });
            });
        });
    });
    let center = NSNotificationCenter::defaultCenter();
    // SAFETY: the names are constants of the framework; the centre keeps the blocks for the life
    // of the program, and runs them on the thread that posts, which is the menus' own.
    unsafe {
        for (name, block) in [
            (NSMenuDidBeginTrackingNotification, &began),
            (NSMenuDidEndTrackingNotification, &ended),
        ] {
            let _ =
                center.addObserverForName_object_queue_usingBlock(Some(name), None, None, block);
        }
    }
}

/// A page item: it shows the chord of `shortcut` and runs its action; off while a sheet is open.
fn item(app: &App, title: &str, shortcut: &str) -> MenuEntry<App> {
    Command::new(title)
        .shortcut(shortcut)
        .enabled(!covered(app))
        .into()
}

/// The size of a chat's text, a step up or down; off at the last step.
fn text_step(app: &App, title: &str, shortcut: &str, last: usize) -> MenuEntry<App> {
    Command::new(title)
        .shortcut(shortcut)
        .enabled(!covered(app) && text_size::chosen() != last)
        .into()
}

/// The menu bar: Bate (About, Settings…, Services, Hide, Hide Others, Show All, Quit), File (New
/// Bot, New Window, Close Window), Edit (the field's edits, Find…), View (Command Palette…, Bigger
/// Text, Smaller Text, Usual Size, Enter Full Screen) and Window (Minimise, Zoom). An item that
/// shows a chord goes to the window that has the keys when that window has a shortcut for the chord
/// (a second window of the app), else to the first window (Quick Ask's panel has none).
pub fn bar(app: &App) -> MenuBar<App> {
    let strings = Strings::new();
    MenuBar::new(NAME)
        .menu(Menu::app(NAME, [item(app, "Settings…", "settings")]))
        .menu(
            Menu::new("File")
                .entry(item(app, "New Bot", "new-bot"))
                .entry(item(app, "New Window", "new-window"))
                .separator()
                .standard(Standard::CloseWindow),
        )
        .menu(
            edit(app, &strings)
                .separator()
                .entry(item(app, "Find…", "find")),
        )
        .menu(Menu::view(
            &strings,
            [
                item(app, "Command Palette…", "palette"),
                MenuEntry::Separator,
                text_step(
                    app,
                    "Bigger Text",
                    "bigger-text",
                    text_size::STEPS.len() - 1,
                ),
                text_step(app, "Smaller Text", "smaller-text", 0),
                item(app, "Usual Size", "usual-text"),
            ],
        ))
        .menu(
            Menu::new("Window")
                .standard(Standard::Minimise)
                .standard(Standard::Zoom),
        )
}

/// The Edit menu's own items. An item of the menu takes its chord also when it is disabled, as
/// the fields' Undo is with none focused, so where ⌘Z brings conversations back, that is the item.
fn edit(app: &App, strings: &Strings) -> Menu<App> {
    // An item more or less here moves the places of the status item's lines.
    let menus = &app.shell.menus;
    if !menus.open.holds() {
        menus.undo.set(crate::archive::can_undo(app));
    }
    if !menus.undo.get() {
        return Menu::edit(strings);
    }
    Menu::new(strings.get(weft::strings::key::MENU_EDIT))
        .entry(Command::new("Undo Archive").shortcut("undo-archive"))
        .standard(Standard::Redo)
        .separator()
        .standard(Standard::Cut)
        .standard(Standard::Copy)
        .standard(Standard::Paste)
        .standard(Standard::SelectAll)
}

/// The item in the status bar: the mark with how many things wait for the person, "Bate" as its
/// hint, the conversations that need them and those at work, Open Bate, Quick Ask, New Window,
/// Pause All Bots and Resume All Bots with what the last of the two did, and Quit. A line only
/// opens its conversation: nothing is approved here. While a meeting is recorded its time has the
/// number's place.
pub fn tray(app: &App) -> Tray<App> {
    let made = made(app);
    let mut tray = Tray::new().icon_png(ICON).tooltip(NAME);
    if let Some(time) = &made.recording {
        tray = tray
            .title(time)
            .tooltip("Bate is recording a meeting")
            .command(
                Command::new("Stop Recording").action(|app: &mut App, _| crate::meeting::stop(app)),
            )
            .separator();
    } else if made.beside && made.waiting > 0 {
        tray = tray.title(made.waiting.to_string());
    }
    if made.waiting > 0 {
        tray = tray.command(heading(format!("Needs You ({})", made.waiting)));
        for chat in &made.needs {
            tray = tray.command(chat_item(chat));
        }
        tray = tray.separator();
    }
    if !made.working.is_empty() {
        tray = tray.command(heading("Working"));
        for chat in &made.working {
            tray = tray.command(chat_item(chat));
        }
        tray = tray.separator();
    }
    if made.more {
        tray = tray
            .command(Command::new("Show All on Today").action(show_today))
            .separator();
    }
    tray = tray
        .command(Command::new("Open Bate").action(|_, act| act.show_main_window()))
        .command(Command::new("Quick Ask…").action(crate::quick_ask::open))
        .command(Command::new("New Window").action(crate::window::new_window))
        .separator()
        .command(
            Command::new("Pause All Bots")
                .action(|app: &mut App, _| crate::palette::pause(app, None, true)),
        )
        .command(
            Command::new("Resume All Bots")
                .action(|app: &mut App, _| crate::palette::pause(app, None, false)),
        );
    for says in &made.paused {
        tray = tray.command(heading(says));
    }
    tray.separator().standard(Standard::Quit)
}
