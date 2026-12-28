//! A page's header: its title, one line under it, what is done from there, and the pages of a
//! bot, a project or Add-ons as tabs. It sits on the same column as the page's content.

use crate::addons::{self, Tab};
use crate::app::{App, Screen};
use crate::controls;
use crate::tokens::*;
use weft::{Align, Cx, Edges, El, Role, col, el, row, text};

type V = El<App>;

/// The key of the title: the menu is put against it.
pub const TITLE: &str = "page-menu";
/// The key of the menu.
pub const LIST: &str = "page-menu-list";

/// The page is wide enough for its name, its tabs and what ends them to stand in one bar.
pub fn one_bar(app: &App, cx: &Cx) -> bool {
    // A browser profile's name stands in the bar too, and the bot's own keeps its room.
    let profile = app.screen.of_bot()
        && (app.bot())
            .is_some_and(|b| crate::nav::profile_badge(b.browser_profile.as_deref()).is_some());
    let least = BAR_W + if profile { CONTROL_W_SHORT } else { 0.0 };
    !crate::view::narrow(cx) && crate::view::page_room(app, cx) >= least
}

/// The least room of a page whose header is one bar.
const BAR_W: f32 = 800.0;

/// The line under a header with tabs, from side to side of the sheet. With a pane beside the page
/// it goes on over the grip, to the pane's own line.
fn rule(app: &App, cx: &Cx, k: &Tokens) -> V {
    let beside = crate::changes::taken(app, cx) + crate::pane::taken(app, cx) > 0.0;
    el().absolute()
        .left(0.0)
        .right(if beside { -SPACE_2 } else { 0.0 })
        .bottom(0.0)
        .h(1.0)
        .fill(k.border)
}

/// The page's header: the title, the line under it and the tabs on one left edge of the
/// content's column, and what is done from there at the end of the title's row. In a narrow
/// window the button that opens the sidebar's drawer ends the title's row, so that the title
/// still starts where the content does.
pub fn header(
    app: &App,
    cx: &Cx,
    k: &Tokens,
    title: V,
    sub: Option<V>,
    trailing: Vec<V>,
    tabs: Option<V>,
) -> V {
    if one_bar(app, cx)
        && let Some(tabs) = tabs
    {
        return row()
            .key("header")
            .titlebar()
            // As high as the bar of the window's buttons: all stand on one line.
            .h(TITLEBAR_H)
            .shrink(0.0)
            .gap(SPACE_3)
            .pad_xy(SPACE_4, 0.0)
            .align(Align::Center)
            // The open tab's line lies on it.
            .child(rule(app, cx, k))
            .child(
                row()
                    .gap(SPACE_2)
                    .min_w(0.0)
                    .align(Align::Center)
                    .child(title)
                    .children(sub.map(|s| s.shrink(100.0).min_w(0.0))),
            )
            .child(tabs.shrink(0.0).align_self(Align::End))
            .child(el().grow(1.0))
            .children(trailing);
    }
    // The words of the first tab stand this far into the strip, so the words above it do too.
    let inset = if tabs.is_some() { TAB_INSET } else { 0.0 };
    // Over tabs the line stands beside the name, so that the header is two lines and not three.
    let words = if tabs.is_some() {
        row()
            .gap(SPACE_3)
            .align(Align::Center)
            .child(title)
            .children(sub.map(|s| s.shrink(1.0).min_w(0.0)))
    } else {
        col().gap(SPACE_0).child(title).children(sub)
    };
    let ends = if tabs.is_some() { 0.0 } else { SPACE_3 };
    let words = words.w(0.0).grow(1.0).pad_edges(Edges {
        left: inset,
        top: 0.0,
        right: 0.0,
        bottom: 0.0,
    });
    let line = row()
        .gap(SPACE_2)
        // As high with a button at its end as without, so that the tabs stay where they are.
        .min_h(FIELD_H)
        .align(Align::Center)
        .child(words)
        .children(trailing);
    let mut top = row()
        .gap(SPACE_2)
        .align(Align::Start)
        .child(line.w(0.0).grow(1.0));
    if crate::view::narrow(cx) {
        let open = app.drawer;
        // Out of the flow, so that a button higher than the title's line makes the header no higher.
        let toggle = controls::kit_cx_small(k.scheme, |cx| {
            weft_kit::NavIcon::new("nav-toggle", "Open the sidebar")
                .active(open)
                .on_press(|app: &mut App, open| app.drawer = open)
                .build(cx)
        });
        top = top
            .pad_edges(Edges {
                left: 0.0,
                top: 0.0,
                right: FIELD_H + SPACE_2,
                bottom: 0.0,
            })
            .child(toggle.absolute().right(0.0).top(0.0));
    }
    // Tabs end the head with a line from side to side of the sheet, as in one bar.
    let ruled = tabs.is_some();
    col()
        .key("header")
        .titlebar()
        .shrink(0.0)
        .align(Align::Center)
        .pad_edges(Edges {
            // Over tabs the name is on the line of the sidebar's first bar.
            top: if ruled { SPACE_1 } else { SPACE_4 },
            right: SPACE_5,
            // Without tabs the head ends in air, so that the line under the title is read with
            // the title and not with the first row.
            bottom: ends,
            left: SPACE_5 - inset,
        })
        .children(ruled.then(|| rule(app, cx, k)))
        // The tabs and their line run under the drawer's button too.
        .child(
            col()
                .w_full()
                .max_w(THREAD_W + inset)
                .child(top)
                .children(tabs),
        )
}

/// How far the words of a tab stand from the start of the strip (the kit's tab: its label's
/// padding).
const TAB_INSET: f32 = SPACE_3;

/// The name of a page with no tabs: large, as it alone says where the person is.
pub fn page_title(k: &Tokens, name: &str) -> V {
    row().key(TITLE).min_w(0.0).child(
        text(name)
            .role(Role::Heading)
            .max_lines(1)
            .font_size(SIZE_DISPLAY)
            .letter_spacing(SIZE_DISPLAY * TRACKING_HEAD)
            .line_height(LEADING_DISPLAY)
            .weight(WEIGHT_STRONG)
            .color(k.fg)
            .shrink(1.0),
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
        .line_height(LEADING_SMALL)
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
