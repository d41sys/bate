//! The two headers of the sheet: the bar of a chat, and the title of any other page, on the same
//! column as the page's content.

use crate::app::App;
use crate::controls;
use crate::tokens::*;
use weft::{Align, Cx, Edges, El, Role, col, row, text};

type V = El<App>;

/// The key of the title.
pub const TITLE: &str = "page-menu";

/// The header of a chat, a bot's or a project's: one bar as high as the window's first one, with
/// who it is with at its start, and at its end what is done from there and the button of the
/// panel. In a narrow window the button that opens the sidebar's drawer starts it, after the
/// window's own buttons.
pub fn bar(app: &App, cx: &Cx, k: &Tokens, title: V, sub: Option<V>, trailing: Vec<V>) -> V {
    let narrow = crate::view::narrow(cx);
    let inset = cx.titlebar_inset();
    let start = match narrow {
        // The room of a button round its sign is part of the inset.
        true if inset.height > 0.0 => inset.leading,
        true => SPACE_4 - SPACE_2,
        // The edge the page's column has where the sheet is no wider than it.
        // The room of a button round its sign is part of it.
        false if app.search.came => SPACE_5 - SPACE_2,
        false => SPACE_5,
    };
    row()
        .key("header")
        .titlebar()
        .h(WINDOW_BAR_H)
        .shrink(0.0)
        .gap(SPACE_2)
        .align(Align::Center)
        .pad_edges(Edges {
            left: start,
            top: 0.0,
            // The last button is as far from the end as from the top.
            right: (WINDOW_BAR_H - FIELD_H) / 2.0,
            bottom: 0.0,
        })
        .children(narrow.then(|| drawer_button(app, k)))
        .children(crate::search_page::back(app, k))
        .child(
            row()
                .w(0.0)
                .grow(1.0)
                .gap(SPACE_2)
                .align(Align::Center)
                .child(title.shrink(1.0))
                .children(sub.map(|s| s.shrink(100.0).min_w(0.0))),
        )
        .children(trailing)
        .children(crate::panel::button(app, k))
}

/// The button that opens the sidebar over the page of a narrow window.
fn drawer_button(app: &App, k: &Tokens) -> V {
    let open = app.drawer;
    controls::kit_cx_small(k.scheme, |cx| {
        weft_kit::NavIcon::new("nav-toggle", "Open the sidebar")
            .active(open)
            .on_press(|app: &mut App, open| app.drawer = open)
            .build(cx)
    })
}

/// The header of any other page: its title in the large size, the line under it, and at the end
/// what is done from there. The `views` of a page that has them go under it. In a narrow window the button that opens the
/// sidebar's drawer ends the title's row, so that the title starts where the content does.
pub fn header(
    app: &App,
    cx: &Cx,
    k: &Tokens,
    title: V,
    sub: V,
    trailing: Vec<V>,
    views: Option<V>,
) -> V {
    let line = row()
        .gap(SPACE_2)
        .min_h(FIELD_H)
        .align(Align::Center)
        .child(col().gap(SPACE_0).w(0.0).grow(1.0).child(title).child(sub))
        .children(trailing);
    let mut top = row()
        .gap(SPACE_2)
        .align(Align::Start)
        .child(line.w(0.0).grow(1.0));
    if crate::view::narrow(cx) {
        // Out of the flow, so that a button higher than the title's line makes the header no higher.
        top = top
            .pad_edges(Edges {
                right: FIELD_H + SPACE_2,
                ..Edges::default()
            })
            .child(drawer_button(app, k).absolute().right(0.0).top(0.0));
    }
    col()
        .key("header")
        .titlebar()
        .shrink(0.0)
        .align(Align::Center)
        .pad_edges(Edges {
            top: SPACE_5,
            right: SPACE_5,
            // The head ends in air, so that the line under the title is read with the title and
            // not with the first row.
            bottom: SPACE_3,
            left: SPACE_5,
        })
        .child(
            col()
                .w_full()
                .max_w(THREAD_W)
                .gap(SPACE_3)
                .child(top)
                .children(views.map(|v| row().child(v))),
        )
}

/// The name of a page that is no chat: large, as it alone says where the person is.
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

/// The name in the bar of a chat, a heading, with its face before it (a bot's).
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

/// The header of a project's Room: its name and its folder.
pub fn project_header(app: &App, cx: &Cx, k: &Tokens, project: &crate::state::Project) -> V {
    bar(
        app,
        cx,
        k,
        title(k, &project.name, None),
        Some(line(k, project.folder.clone())),
        Vec::new(),
    )
}
