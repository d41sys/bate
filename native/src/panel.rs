//! The panel at the right of a chat: the pages of the open bot (Routines, Memory, Files, Channels,
//! Settings) or of the open project (Bots, Surfaces, Memory, Settings), one at a time, opened and
//! shut by one button at the end of the chat's header. Which page is shown is the window's
//! [`Screen`]: a page of a bot or a project is always beside its conversation.
//!
//! What stands beside a chat is made here too, for the changes and for a shown file: the ground,
//! the grip that resizes it, and the dim when the window is too narrow to have it beside.

use crate::app::{App, Screen};
use crate::changes;
use crate::controls::{self, Tip};
use crate::icons::Glyph;
use crate::tokens::*;
use weft::{Align, Color, Cursor, Cx, DragPhase, El, Placement, Rect, Role, Side, col, el, row};

type V = El<App>;

/// The keys of the button in the header, of the panel and of its parts.
pub const TOGGLE: &str = "panel-toggle";
pub const PANEL: &str = "panel";
pub const CLOSE: &str = "panel-close";
pub const GRIP: &str = "panel-grip";
pub const SCRIM: &str = "panel-scrim";
/// The key of the choice of pages: a page's is `{LIST}:{index}`.
pub const LIST: &str = "page-menu-list";

/// The panel's width at first: a setting's name and its control stand on one row in it.
pub const PANEL_W: f32 = 480.0;
/// The least the panel is beside a chat; in less room it floats over it.
pub const MIN_PANEL: f32 = 400.0;
/// How far the arrow keys move the edge of what stands beside a chat, in px.
const GRIP_STEP: f32 = 24.0;

const BOT: &[(&str, Screen)] = &[
    ("Routines", Screen::Routines),
    ("Memory", Screen::Memory),
    ("Files", Screen::Files),
    ("Channels", Screen::Channels),
    ("Settings", Screen::BotSettings),
];
const PROJECT: &[(&str, Screen)] = &[
    ("Bots", Screen::ProjectBots),
    ("Surfaces", Screen::Surfaces),
    ("Memory", Screen::ProjectMemory),
    ("Settings", Screen::ProjectSettings),
];

/// What the window keeps of the panel while it is shut.
#[derive(Debug, Default)]
pub struct Panel {
    /// The page it showed last, of a bot and of a project: the button opens that one again.
    bot: Option<Screen>,
    project: Option<Screen>,
    /// The width the person dragged it to, and the one it had when the drag began.
    want: Option<f32>,
    grip: Option<f32>,
    /// The window is too narrow to have the panel beside a chat, or the changes or a shown file.
    floats: bool,
    pane_floats: bool,
}

impl Panel {
    /// The window is `width` wide.
    pub fn fit(&mut self, width: f32) {
        self.floats = changes::placed_from(MIN_PANEL, PANEL_W, width).1;
        self.pane_floats = changes::placed(PANEL_W, width).1;
    }
}

/// The pages there are to show beside what the sheet shows. A room of chosen bots has none: it
/// is set in its own dialog.
fn pages(app: &App) -> Option<&'static [(&'static str, Screen)]> {
    match app.screen {
        s if s.of_bot() => app.bot().map(|_| BOT),
        s if s.of_project() => {
            let project = app.project()?;
            (!crate::rooms::is_room(&project.id)).then_some(PROJECT)
        }
        _ => None,
    }
}

/// Whether a page is open in the panel (it may lie under the changes or a shown file).
pub fn is_open(app: &App) -> bool {
    app.screen.in_panel()
}

/// The changes or a shown file are where the panel would be.
pub fn covered(app: &App) -> bool {
    app.changes.is_open() || app.projects.pane.is_open()
}

/// Something stands over the chat, not beside it: what the chat shows is not in sight.
pub fn over_chat(app: &App) -> bool {
    if covered(app) {
        app.side.pane_floats
    } else {
        app.side.floats && is_open(app)
    }
}

/// The changes and a shown file are shut: the panel is in sight, if it is open.
pub fn uncover(app: &mut App) {
    changes::close(app);
    crate::pane::close(app);
}

/// The person went to `to`: the button opens it the next time.
pub fn remember(app: &mut App, to: Screen) {
    if !to.in_panel() {
        return;
    }
    if to.of_bot() {
        app.side.bot = Some(to);
    } else {
        app.side.project = Some(to);
    }
}

/// The button in the header: it opens the page that was shown last, brings the panel out from
/// under what covers it, or shuts it.
pub fn toggle(app: &mut App) {
    if covered(app) {
        uncover(app);
        if is_open(app) {
            return;
        }
    }
    if is_open(app) {
        close(app);
    } else if app.screen.of_project() {
        app.go(app.side.project.unwrap_or(Screen::ProjectBots));
    } else {
        app.go(app.side.bot.unwrap_or(Screen::Routines));
    }
}

/// The panel is shut: the conversation has the room. False when it was not open.
pub fn close(app: &mut App) -> bool {
    if !is_open(app) {
        return false;
    }
    app.go(app.screen.conversation());
    true
}

/// The chat is to be in sight: a panel that floats over it is shut.
pub fn make_way(app: &mut App) {
    if app.side.floats {
        close(app);
    }
}

/// The button at the end of the header, filled while the panel is in sight.
pub fn button(app: &App, k: &Tokens) -> Option<V> {
    let pages = pages(app)?;
    let open = is_open(app) && !covered(app);
    let names: Vec<String> = pages.iter().map(|(name, _)| name.to_lowercase()).collect();
    let label = if open {
        "Close the panel".to_owned()
    } else {
        format!("Open the panel: {}", names.join(", "))
    };
    let b = controls::icon(k, TOGGLE, &label, Glyph::Panel, false, false)
        .expanded(open)
        .on_press(toggle);
    Some(if open { b.fill(k.bg_current) } else { b })
}

// ---- Where it is ----

fn frame(app: &App, cx: &Cx) -> Option<(f32, bool)> {
    if !is_open(app) || covered(app) {
        return None;
    }
    pages(app)?;
    let (want, window) = (app.side.want.unwrap_or(PANEL_W), cx.size().0);
    Some(changes::placed_from(MIN_PANEL, want, window))
}

/// What the panel takes of the row beside the chat; nothing when it floats or is shut.
pub fn taken(app: &App, cx: &Cx) -> f32 {
    match frame(app, cx) {
        Some((width, false)) => width + SPACE_2,
        _ => 0.0,
    }
}

/// The panel beside the chat, when it is open and the window is wide enough for it.
pub fn panel(app: &App, cx: &Cx, k: &Tokens) -> Option<V> {
    let (width, floats) = frame(app, cx)?;
    (!floats).then(|| {
        beside(
            &k.on_ground(),
            "panel-place",
            handle(k, width),
            aside(app, cx, k, width),
        )
    })
}

/// The panel over the chat, in a window too narrow to have it beside.
pub fn overlay(app: &App, cx: &Cx, k: &Tokens) -> Vec<V> {
    let Some((width, true)) = frame(app, cx) else {
        return Vec::new();
    };
    let over = Over {
        place: "panel-place",
        scrim: SCRIM,
        says: "Close the panel",
        close: CLOSE,
        shut: |app| {
            close(app);
        },
        escape: close,
    };
    float(cx, k, over, handle(k, width), aside(app, cx, k, width))
}

fn handle(k: &Tokens, width: f32) -> V {
    grip(
        k,
        GRIP,
        "Resize the panel",
        width,
        |app| &mut app.side.want,
        |app| &mut app.side.grip,
    )
}

/// The panel: on the line of the chat's header the choice of its page and the cross that shuts
/// it, and the page under them. It is on the window's ground, with its cards in the page's tone.
fn aside(app: &App, cx: &Cx, k: &Tokens, width: f32) -> V {
    let k = &k.on_ground();
    let (label, pages) = match app.screen {
        s if s.of_bot() => ("Pages of the bot", BOT),
        _ => ("Pages of the project", PROJECT),
    };
    // In less than the panel's first width the five pages of a bot are cut when all are as wide.
    let segments = if pages.len() > 4 && width < PANEL_W {
        controls::snug_segments
    } else {
        controls::segments
    };
    let choose = segments(
        k,
        weft_kit::Segmented::new(LIST, label, pages.iter().map(|&(name, _)| name))
            .selected(pages.iter().position(|&(_, s)| s == app.screen))
            .on_select(move |app: &mut App, _, at| app.go(pages[at].1)),
    );
    let head = row()
        .key("panel-head")
        .titlebar()
        .h(WINDOW_BAR_H)
        .shrink(0.0)
        .gap(SPACE_2)
        .align(Align::Center)
        .justify(weft::Justify::SpaceBetween)
        .pad_edges(weft::Edges {
            top: 0.0,
            right: SPACE_3,
            bottom: 0.0,
            left: SPACE_4 - SPACE_2,
        })
        .child(choose)
        .child(
            controls::close(k, CLOSE, "Close the panel")
                .tip("Close (Esc)")
                .on_press_with(|app: &mut App, act| {
                    close(app);
                    act.focus(TOGGLE);
                }),
        );
    let body = match (app.screen, app.bot(), app.project()) {
        (Screen::Routines, Some(bot), _) => crate::routines::body(app, cx, k, bot),
        (Screen::Memory, Some(bot), _) => crate::memory::body(app, cx, k, bot),
        (Screen::Files, Some(bot), _) => crate::files::body(app, cx, k, bot),
        (Screen::Channels, Some(bot), _) => crate::channels::body(app, cx, k, bot),
        (Screen::BotSettings, Some(bot), _) => crate::bot_settings::screen(app, cx, k, bot),
        (Screen::ProjectBots, _, Some(p)) => crate::project_bots::body(app, cx, k, p),
        (Screen::Surfaces, _, Some(p)) => crate::surfaces::body(app, cx, k, p),
        (Screen::ProjectMemory, _, Some(p)) => crate::memory::project_body(app, cx, k, p),
        (Screen::ProjectSettings, _, Some(p)) => crate::project_settings::body(app, cx, k, p),
        _ => col(),
    };
    col()
        .key(PANEL)
        .role(Role::Group)
        .label("Panel")
        .w(width)
        .h_full()
        .shrink(0.0)
        .fill(k.bg)
        // While it is written in or pressed, Escape is the panel's: a turn that runs is not stopped.
        .on_key_with(|app: &mut App, act, ev| {
            let shut = ev.key == "Escape" && close(app);
            if shut {
                act.focus(TOGGLE);
            }
            shut
        })
        .children(under_buttons(cx, width))
        .child(head)
        .child(body)
}

/// A page of the panel: a column that scrolls, one inset in from the panel's sides.
pub fn page(key: &str, content: V) -> V {
    col()
        .key(key.to_owned())
        .enter(controls::arrive())
        .grow(1.0)
        .h(0.0)
        .scroll_y()
        .pad_edges(weft::Edges {
            top: 0.0,
            right: SPACE_4,
            bottom: SPACE_4,
            left: SPACE_4 - SPACE_2,
        })
        .child(content)
        .child(crate::forms::page_end(key))
}

/// The line over a page of the panel that stays while it scrolls: what the page is, and at its
/// end what is done from it.
pub fn tools(k: &Tokens, says: &str, items: Vec<V>) -> V {
    row()
        .key("panel-tools")
        .shrink(0.0)
        .h(FIELD_H + SPACE_3)
        .gap(SPACE_2)
        .align(Align::Center)
        .pad_edges(weft::Edges {
            top: 0.0,
            right: SPACE_4,
            bottom: SPACE_3,
            left: SPACE_4 - SPACE_2,
        })
        .child(
            controls::words(says, SIZE_UI, LEADING, k.fg_muted)
                .max_lines(1)
                .w(0.0)
                .grow(1.0),
        )
        .children(items)
}

// ---- What stands beside a chat ----

/// A width of `App` that a grip reads and writes.
type Slot = fn(&mut App) -> &mut Option<f32>;

/// The strip at the start of what stands beside a chat, which resizes it when dragged (and by the
/// arrow keys): `want` is where the width goes, `start` what it was when the drag began.
pub(crate) fn grip(
    k: &Tokens,
    key: &'static str,
    label: &str,
    width: f32,
    want: Slot,
    start: Slot,
) -> V {
    let handle = col()
        .center()
        .child(crate::dots::grip(k))
        .key(key)
        .role(Role::Generic)
        .label(label)
        .w_full()
        .h_full()
        .radius(RADIUS_S)
        .hover_fill(k.bg_current)
        .cursor(Cursor::ResizeX)
        .focusable()
        .focus_ring(k.accent)
        .on_drag(move |app: &mut App, ev| match ev.phase {
            DragPhase::Start => *start(app) = Some(width),
            DragPhase::Move => {
                if let Some(from) = *start(app) {
                    *want(app) = Some(from - ev.dx);
                }
            }
            DragPhase::End => *start(app) = None,
        })
        .on_key(move |app: &mut App, ev| {
            let by = match ev.key.as_str() {
                "ArrowLeft" => GRIP_STEP,
                "ArrowRight" => -GRIP_STEP,
                _ => return false,
            };
            *want(app) = Some(width + by);
            true
        });
    col()
        .w(SPACE_2)
        .shrink(0.0)
        .pad_xy(0.0, SPACE_4)
        .child(handle)
}

/// What stands beside the chat, on its own ground: the tone parts the two, not a line.
pub(crate) fn beside(ground: &Tokens, place: &str, grip: V, aside: V) -> V {
    row()
        .key(place.to_owned())
        .enter(controls::slide())
        .exit(controls::arrive())
        .shrink(0.0)
        .fill(ground.bg)
        .child(grip)
        // A tint laid over itself would be twice as thick.
        .child(if crate::glass::seen_through(ground.bg) {
            aside.fill(weft::Color::TRANSPARENT)
        } else {
            aside
        })
}

/// What floats over the chat: its keys, how it is shut, and what Escape does in it.
pub(crate) struct Over {
    pub place: &'static str,
    pub scrim: &'static str,
    pub says: &'static str,
    pub close: &'static str,
    pub shut: fn(&mut App),
    pub escape: fn(&mut App) -> bool,
}

/// What stands beside a chat, over it, in a window too narrow to have it beside: an overlay
/// against the window's right edge, from the top to the bottom, over the scrim that dims the
/// rest. A press outside it shuts it. Both are last in the window.
pub(crate) fn float(cx: &Cx, k: &Tokens, over: Over, grip: V, aside: V) -> Vec<V> {
    let (window_w, window_h) = cx.size();
    let (shut, escape) = (over.shut, over.escape);
    // The overlay takes the press, so the scrim's own is for a key or a reader.
    let scrim = el()
        .key(over.scrim)
        .role(Role::Button)
        .label(over.says)
        .absolute()
        .left(0.0)
        .top(0.0)
        .right(0.0)
        .bottom(0.0)
        .fill(k.scrim)
        .enter(controls::arrive())
        .exit(controls::arrive())
        .on_press(shut);
    let sheet = weft::overlay()
        .key(over.place)
        .modal()
        .enter(controls::slide())
        .exit(controls::arrive())
        .anchor_rect(Rect::new(window_w, 0.0, 0.0, window_h))
        .placement(Placement::default().side(Side::Left).gap(0.0).margin(0.0))
        .initial_focus(over.close)
        .on_dismiss(shut)
        .on_key(move |app: &mut App, ev| ev.key == "Escape" && escape(app))
        .h(window_h)
        .fill(Color::TRANSPARENT)
        .child(
            row()
                .h_full()
                .fill(k.on_ground().bg)
                .child(grip)
                .child(aside),
        );
    vec![scrim, sheet]
}

/// Room for the window's own buttons over what is so wide that it reaches under them.
pub(crate) fn under_buttons(cx: &Cx, width: f32) -> Option<V> {
    let inset = cx.titlebar_inset();
    (inset.height > 0.0 && cx.size().0 - width < inset.leading)
        .then(|| el().key("pane-bar").titlebar().h(WINDOW_BAR_H).shrink(0.0))
}
