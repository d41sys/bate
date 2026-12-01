//! A page's title is a button, and its menu lists the pages: `PageMenu` of `main.tsx`, which is
//! `RowMenu` given a `title` (`button.title`, `.menu.title` of `style.css`). A bot's pages are
//! Chat, Routines, Memory, Channels and Settings; a project's are Room, Bots, Surfaces, Memory and
//! Settings; Add-ons has Connectors, Skills and Workplaces.

use crate::addons::{self, Tab};
use crate::app::{App, Popover, Screen};
use crate::controls;
use crate::icons::{Glyph, sign};
use crate::tokens::*;
use weft::{Align, Cx, Edges, El, MenuItem, Role, row, text};

type V = El<App>;

/// The key of the title: the menu is put against it.
pub const TITLE: &str = "page-menu";
/// The key of the menu.
pub const LIST: &str = "page-menu-list";

/// `main > header`: the row at the sheet's start edge. The title's padding is taken back on the
/// left, so that its first sign starts on the column's edge (`.who.titled > :first-child`); not
/// when something else (a project's name) is before it.
pub fn header(title_first: bool) -> V {
    let start = if title_first {
        SPACE_5 - SPACE_2
    } else {
        SPACE_5
    };
    row()
        .key("header")
        .h(HEAD_H)
        .shrink(0.0)
        .pad_edges(Edges {
            top: 0.0,
            right: SPACE_5,
            bottom: 0.0,
            left: start,
        })
        .gap(SPACE_2)
        .align(Align::Center)
}

/// `button.title`: the face (a bot's avatar, or nothing), the title in the head's size, the page
/// when it is not the first, and a chevron. Pressed, it opens the menu of pages.
pub fn title(k: &Tokens, name: &str, face: Option<V>, page: Option<&str>) -> V {
    let label = match page {
        Some(page) => format!("{name} {page}"),
        None => name.to_owned(),
    };
    let mut b = controls::button(k, TITLE.to_owned(), &label, false)
        .role(Role::Button)
        .h(CONTROL_H)
        .shrink(1.0)
        .min_w(0.0)
        .pad_xy(SPACE_2, 0.0)
        .gap(SPACE_2)
        .hover_fill(k.bg_hover)
        .on_press(|app: &mut App| app.toggle(Popover::Pages));
    if let Some(face) = face {
        b = b.child(face);
    }
    b = b.child(
        text(name)
            .max_lines(1)
            .font_size(SIZE_HEAD)
            .letter_spacing(SIZE_HEAD * TRACKING_HEAD)
            .line_height(LEADING_HEAD)
            .weight(WEIGHT_STRONG)
            .color(k.fg)
            .shrink(1.0),
    );
    if let Some(page) = page {
        b = b.child(
            text(page)
                .max_lines(1)
                .font_size(SIZE_HEAD)
                .letter_spacing(SIZE_HEAD * TRACKING_HEAD)
                .line_height(LEADING_HEAD)
                .color(k.fg_muted)
                .shrink(1.0),
        );
    }
    b.child(sign(Glyph::ChevronDown, SIZE_SMALL, k.fg_muted).shrink(0.0))
}

/// The menu of the pages of the screen shown, when it is open: the one shown is checked.
pub fn menu(app: &App, cx: &Cx) -> Option<V> {
    let (label, items) = match app.screen {
        s if s.of_bot() => {
            let name = app.bot()?.name.as_str();
            let item = |name: &'static str, to: Screen| {
                MenuItem::new(name)
                    .checked(app.screen == to)
                    .on_press(move |app: &mut App| app.go(to))
            };
            (
                format!("Pages of {name}"),
                vec![
                    item("Chat", Screen::Chat),
                    item("Routines", Screen::Routines),
                    item("Memory", Screen::Memory),
                    item("Channels", Screen::Channels),
                    item("Settings", Screen::BotSettings),
                ],
            )
        }
        s if s.of_project() => {
            let name = app.project()?.name.as_str();
            let item = |name: &'static str, to: Screen| {
                MenuItem::new(name)
                    .checked(app.screen == to)
                    .on_press(move |app: &mut App| app.go(to))
            };
            (
                format!("Pages of {name}"),
                vec![
                    item("Room", Screen::Room),
                    item("Bots", Screen::ProjectBots),
                    item("Surfaces", Screen::Surfaces),
                    item("Memory", Screen::ProjectMemory),
                    item("Settings", Screen::ProjectSettings),
                ],
            )
        }
        Screen::Addons => {
            let items = Tab::ALL
                .iter()
                .map(|&tab| {
                    MenuItem::new(tab.name())
                        .checked(tab == app.addons.tab)
                        .on_press(move |app: &mut App| addons::show(app, tab))
                })
                .collect();
            ("Pages of Add-ons".to_owned(), items)
        }
        _ => return None,
    };
    Some(weft::menu(cx, LIST, TITLE, items, |app: &mut App| app.close_popover()).label(label))
}

/// `main > header` of a project's page: its name as the title (a button whose menu lists the
/// pages) and, past the Room, the page's name.
pub fn project_header(k: &Tokens, project: &crate::state::Project, page: Option<&str>) -> V {
    header(true).child(
        row()
            .gap(SPACE_1)
            .align(Align::Center)
            .w(0.0)
            .grow(1.0)
            .child(title(k, &project.name, None, page)),
    )
}
