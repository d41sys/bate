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

use crate::app::App;
use crate::palette::covered;
use crate::text_size;
use weft::{Command, Menu, MenuBar, MenuEntry, Standard, Strings, Tray};

/// The status item's mark. macOS draws its shape in the menu bar's own colour, so it is the letter
/// alone, not the app's icon (`window/icons/make.sh`).
const ICON: &[u8] = include_bytes!("../../window/icons/tray.png");

/// The name the system's own items (About, Hide, Quit) carry.
pub const NAME: &str = "Bate";

/// A page item: it shows the chord of `shortcut` and runs its action; off while a sheet is open.
fn item(app: &App, title: &str, shortcut: &str) -> MenuEntry<App> {
    Command::new(title)
        .shortcut(shortcut)
        .enabled(!covered(app))
        .into()
}

/// An item whose chord works with the palette open too; off while a dialog is.
fn search(app: &App) -> MenuEntry<App> {
    Command::new("Search Everything…")
        .shortcut("search")
        .enabled(!app.modal())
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
/// Bot, New Window, Close Window), Edit (the field's edits, Find…, Search
/// Everything…), View (Command Palette…, Bigger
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
                .entry(item(app, "Find…", "find"))
                .entry(search(app)),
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
    if !crate::archive::can_undo(app) {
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

/// The item in the status bar: the mark, "Bate" as its hint, Open Bate, Quick Ask, New Window, Pause All Bots and Resume All Bots with what the last of the two did, and
/// Quit.
pub fn tray(app: &App) -> Tray<App> {
    let mut tray = Tray::new().icon_png(ICON).tooltip(NAME);
    if let Some(time) = crate::meeting::running_time(app) {
        tray = tray
            .title(time)
            .tooltip("Bate is recording a meeting")
            .command(
                Command::new("Stop Recording").action(|app: &mut App, _| crate::meeting::stop(app)),
            )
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
    for says in crate::today::pause_report(app) {
        tray = tray.command(Command::new(says).enabled(false));
    }
    tray.separator().standard(Standard::Quit)
}
