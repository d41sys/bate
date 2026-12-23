//! A page's header: its title, one line under it, what is done from there, and the pages of a
//! bot, a project or Add-ons as tabs. It sits on the same column as the page's content.

use crate::addons::{self, Tab};
use crate::app::{App, Screen};
use crate::controls;
use crate::tokens::*;
use weft::{Align, Cx, Edges, El, Role, col, row, text};

type V = El<App>;

/// The key of the title: the menu is put against it.
pub const TITLE: &str = "page-menu";
/// The key of the menu.
pub const LIST: &str = "page-menu-list";

/// The page's header: the title and the line under it on the content's own column, what is done
/// from there at its end, and the tabs under both. In a narrow window it starts with the button
/// that opens the sidebar's drawer.
pub fn header(
    app: &App,
    cx: &Cx,
    k: &Tokens,
    title: V,
    sub: Option<V>,
    trailing: Vec<V>,
    tabs: Option<V>,
) -> V {
    let mut words = col().w(0.0).grow(1.0).gap(SPACE_0).child(title);
    words = words.children(sub);
    let mut top = row().gap(SPACE_2).align(Align::Center);
    if crate::view::narrow(cx) {
        let open = app.drawer == Some(app.place());
        top = top.child(controls::kit_cx_small(k.scheme, |cx| {
            weft_kit::NavIcon::new("nav-toggle", "Open the sidebar")
                .active(open)
                .on_press(|app: &mut App, open| app.drawer = open.then(|| app.place()))
                .build(cx)
        }));
    }
    top = top.child(words).children(trailing);
    col()
        .key("header")
        .shrink(0.0)
        .align(Align::Center)
        .pad_edges(Edges {
            top: SPACE_3,
            right: SPACE_5,
            bottom: SPACE_2,
            left: SPACE_5,
        })
        .child(
            col()
                .w_full()
                .max_w(THREAD_W)
                .gap(SPACE_2)
                .child(top)
                .children(tabs),
        )
}

/// The page's name, a heading, with its face before it (a bot's).
pub fn title(k: &Tokens, name: &str, face: Option<V>) -> V {
    let mut r = row()
        .key(TITLE)
        .gap(SPACE_2)
        .min_w(0.0)
        .align(Align::Center);
    r = r.children(face);
    r.child(
        text(name)
            .role(Role::Heading)
            .max_lines(1)
            .font_size(SIZE_HEAD)
            .letter_spacing(SIZE_HEAD * TRACKING_HEAD)
            .line_height(LEADING_HEAD)
            .weight(WEIGHT_STRONG)
            .color(k.fg)
            .shrink(1.0),
    )
}

/// The one quiet line under a title.
pub fn line(k: &Tokens, words: impl Into<String>) -> V {
    text(words.into())
        .max_lines(1)
        .font_size(SIZE_SMALL)
        .line_height(LEADING)
        .color(k.fg_muted)
}

/// The pages of what is shown, as tabs: a bot's, a project's or those of Add-ons. A tab's key is
/// `{LIST}:{index}`.
pub fn tabs(app: &App, cx: &Cx, k: &Tokens) -> Option<V> {
    let (label, names, screens): (String, Vec<&str>, Vec<Screen>) = match app.screen {
        s if s.of_bot() => (
            format!("Pages of {}", app.bot()?.name),
            vec!["Chat", "Routines", "Memory", "Channels", "Settings"],
            vec![
                Screen::Chat,
                Screen::Routines,
                Screen::Memory,
                Screen::Channels,
                Screen::BotSettings,
            ],
        ),
        s if s.of_project() => (
            format!("Pages of {}", app.project()?.name),
            vec!["Room", "Bots", "Surfaces", "Memory", "Settings"],
            vec![
                Screen::Room,
                Screen::ProjectBots,
                Screen::Surfaces,
                Screen::ProjectMemory,
                Screen::ProjectSettings,
            ],
        ),
        Screen::Addons => (
            "Pages of Add-ons".to_owned(),
            Tab::ALL.iter().map(|t| t.name()).collect(),
            Vec::new(),
        ),
        _ => return None,
    };
    let selected = if app.screen == Screen::Addons {
        Tab::ALL.iter().position(|&t| t == app.addons.tab)
    } else {
        screens.iter().position(|&s| s == app.screen)
    };
    let on_select = move |app: &mut App, _: &mut weft::Act, at: usize| match screens.get(at) {
        Some(&to) => app.go(to),
        None => addons::show(app, Tab::ALL[at]),
    };
    Some(controls::kit_cx_window(k.scheme, cx.size(), |cx| {
        weft_kit::Tabs::new(LIST, label, names)
            .selected(selected.unwrap_or(0))
            .on_select(on_select)
            .build(cx)
    }))
}

/// The header of a project's page: its name, its folder and its pages.
pub fn project_header(app: &App, cx: &Cx, k: &Tokens, project: &crate::state::Project) -> V {
    header(
        app,
        cx,
        k,
        title(k, &project.name, None),
        Some(line(k, project.folder.clone())),
        Vec::new(),
        tabs(app, cx, k),
    )
}
